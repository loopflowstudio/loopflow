//! One planning snapshot, with optional Machine-local usage evidence.

use std::{collections::HashMap, path::Path};

use loopflow_model::contract::{
    ChatBinding, Comment, ConfigValue, DocBinding, MemoryNote, ProviderTimestamp, Repository,
    Setting, TrackerBinding, UnixSeconds, Work, WorkDetail, WorkEnd, WorkEndReason, WorkKind,
    WorkOwner, WorkSpend,
};
use loopflow_model::durable::{MachineId, MemoryId, TaskOwner};
use loopflow_model::id::WorkId;
use rusqlite::{params, Connection, Row};
use serde::de::value::{Error as ValueError, StrDeserializer};
use serde::Deserialize;

use super::revisions::planning_revision;
use super::task_ownership;
use super::usage_rollups::subtree_spend;
use super::work_tree::WorkLink;
use crate::work::ancestry::full_lineage;
use crate::{StoreError, StoreResult};

impl super::SqliteStore {
    /// Use a fresh connection so a missing or locked history file remains
    /// unavailable, even if a pooled connection still has it attached.
    pub fn open_work_reader(
        path: &Path,
        token_key: crate::token_crypto::TokenKeySource,
    ) -> StoreResult<Option<Self>> {
        if !registry_exists(path)? {
            return Ok(None);
        }
        Ok(Some(Self::with_history(
            super::open_unmigrated(path)?,
            token_key,
            Some(path),
        )))
    }

    pub fn work_detail(
        &self,
        repo: Option<&str>,
        checkout: Option<&Path>,
        address: &str,
    ) -> StoreResult<Option<WorkDetail>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        let Some(id) = super::work_tree::select_anywhere(&snapshot, repo, checkout, address)?
        else {
            return Ok(None);
        };
        let path = snapshot.path().map(Path::new).ok_or(StoreError::NotFound)?;
        let detail = detail_in(&snapshot, path, &id)?;
        Ok(Some(detail))
    }
}

fn detail_in(snapshot: &Connection, path: &Path, id: &WorkId) -> StoreResult<WorkDetail> {
    let (lineage, brief) = work_lineage(snapshot, id)?;
    let work = lineage.last().cloned().ok_or(StoreError::NotFound)?;
    let mut memory = Vec::new();
    let mut settings = Vec::new();
    let mut owner_channel = super::plan_carriers::PERSONAL_CHANNEL.to_owned();
    for owner in &lineage {
        if owner.is_repository() {
            owner_channel = super::plan_carriers::owner_repo(snapshot, "tasks", owner.id.as_str())?
                .ok_or(StoreError::NotFound)?;
        }
        memory.extend(memory_in(snapshot, &owner_channel, owner)?);
        settings.extend(
            super::work_records::settings_in(snapshot, owner.id.as_str())?
                .into_iter()
                .map(|(key, value)| Setting {
                    work_id: owner.id.clone(),
                    key,
                    value: if value.is_null() {
                        ConfigValue::Cleared
                    } else {
                        ConfigValue::Set { value }
                    },
                }),
        );
    }
    Ok(WorkDetail {
        work,
        lineage,
        brief,
        memory,
        settings,
        comments: comments_in(snapshot, id)?,
        spend: WorkSpend {
            machines: subtree_spend(snapshot, path, id)?,
        },
        execution: None,
    })
}

pub fn work_spend(
    path: &Path,
    repo: &str,
    checkout: Option<&Path>,
    address: &str,
) -> StoreResult<Option<WorkSpend>> {
    read_work(path, repo, checkout, address, |snapshot, id| {
        Ok(WorkSpend {
            machines: subtree_spend(snapshot, path, id)?,
        })
    })
}

/// Never attach a placeholder or initialize history. A read must see a missing
/// history file as missing, even when a pooled connection has an old attachment.
fn read_work<T>(
    path: &Path,
    repo: &str,
    checkout: Option<&Path>,
    address: &str,
    read: impl FnOnce(&Connection, &WorkId) -> StoreResult<T>,
) -> StoreResult<Option<T>> {
    if !registry_exists(path)? {
        return Ok(None);
    }
    let mut conn = super::open_unmigrated(path)?;
    let snapshot = conn.savepoint()?;
    let repo = (!repo.is_empty()).then_some(repo);
    let id = super::work_tree::select_anywhere(&snapshot, repo, checkout, address)?;
    id.map(|id| read(&snapshot, &id)).transpose()
}

pub(super) fn registry_exists(path: &Path) -> StoreResult<bool> {
    path.try_exists()
        .map_err(|err| StoreError::InvalidData(format!("cannot find the Work registry: {err}")))
}

/// The stable planning fields in both the full tree and repository list.
pub(super) const WORK_COLUMNS: &str =
    "w.id,w.parent_task_id,w.short_name,COALESCE(w.issue_title,w.short_name,w.issue_identifier)";

pub(super) fn work_kind_sql(alias: &str) -> String {
    format!(
        "CASE WHEN {alias}.id='{}' THEN 'personal_root'
              WHEN {alias}.id IS {alias}.sync_channel THEN 'repository'
              WHEN {alias}.short_name IS NOT NULL AND {alias}.external_issue_id IS NULL THEN 'area'
              ELSE 'task' END",
        WorkId::PERSONAL_ROOT_ID
    )
}

// A retirement from the tracker is an abandonment when no explicit end is stored.
const WORK_FACETS: &str = "w.remote_url,
    CASE
        WHEN w.superseded_by_id IS NOT NULL THEN 'superseded'
        WHEN w.abandoned_at IS NOT NULL THEN 'abandoned'
        WHEN w.planning_completed_at IS NOT NULL THEN 'completed'
        WHEN w.planning_deleted_at IS NOT NULL THEN 'abandoned'
    END,
    COALESCE(w.abandoned_at,unixepoch(w.planning_completed_at),w.planning_deleted_at,
             w.updated_at,w.created_at),
    w.planning_rank";

pub(super) const WORK_OPEN: &str = "w.abandoned_at IS NULL AND w.planning_completed_at IS NULL
    AND w.planning_deleted_at IS NULL AND w.superseded_by_id IS NULL";

/// Saved inputs for the answering Machine's route, from the same snapshot as the rows.
#[derive(Debug)]
pub struct WorkRouteInputs {
    pub local_machine: MachineId,
    pub placements: HashMap<WorkId, StoreResult<super::scope_defaults::PlacementScope>>,
    pub readings: HashMap<WorkId, task_ownership::Reading>,
}

#[derive(Debug)]
pub struct PlanningTree {
    pub works: Vec<Work>,
    pub revisions: super::Revisions,
    pub route_inputs: WorkRouteInputs,
}

impl super::SqliteStore {
    /// A bounded subtree and its planning revision, read in one snapshot.
    pub fn planning_tree(
        &self,
        root: Option<&WorkId>,
        depth: Option<u32>,
        include_ended: bool,
    ) -> StoreResult<PlanningTree> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        let mut query = snapshot.prepare_cached(&format!(
            "WITH RECURSIVE subtree(id,depth,walk) AS (
                SELECT w.id,0,?3 OR ({WORK_OPEN}) FROM tasks w WHERE w.id=?1
                UNION ALL
                SELECT w.id,s.depth+1,1 FROM subtree s
                CROSS JOIN tasks w ON w.parent_task_id=s.id
                WHERE s.depth<?2 AND s.walk AND (?3 OR ({WORK_OPEN}))
             )
             SELECT {WORK_COLUMNS},{kind},{WORK_FACETS},NULL
             FROM subtree s CROSS JOIN tasks w ON w.id=s.id
             ORDER BY s.depth,w.planning_rank,w.id",
            kind = work_kind_sql("w"),
        ))?;
        let entities = query
            .query_and_then(
                params![
                    root.cloned().unwrap_or_else(WorkId::personal_root),
                    depth.unwrap_or(64).min(64),
                    include_ended
                ],
                |row| WorkEntity::read(&snapshot, row),
            )?
            .collect::<Result<_, _>>()?;
        let mut route_inputs = WorkRouteInputs {
            local_machine: task_ownership::local_machine_in(&snapshot)?,
            placements: HashMap::new(),
            readings: HashMap::new(),
        };
        let works = project_works(&snapshot, entities, Some(&mut route_inputs))?;
        Ok(PlanningTree {
            works,
            route_inputs,
            revisions: super::Revisions::planning(planning_revision(&snapshot)?),
        })
    }
}

struct WorkEntity {
    kind: WorkKind,
    id: WorkId,
    parent_id: Option<WorkId>,
    short_name: Option<String>,
    title: String,
    repository: Option<Repository>,
    ended: Option<WorkEnd>,
    rank: u32,
    brief: Option<String>,
}

impl WorkEntity {
    fn read(conn: &Connection, row: &Row<'_>) -> StoreResult<Self> {
        let id: WorkId = row.get(0)?;
        let raw = row
            .get_ref(4)?
            .as_str()
            .map_err(|e| StoreError::InvalidData(e.to_string()))?;
        let kind = WorkKind::deserialize(StrDeserializer::<ValueError>::new(raw))
            .map_err(|error| StoreError::InvalidData(error.to_string()))?;
        let remote_url = row.get(5)?;
        let at = row.get(7)?;
        let ended = row.get::<_, Option<String>>(6)?.map(|reason| WorkEnd {
            at: UnixSeconds(at),
            reason: match reason.as_str() {
                "superseded" => WorkEndReason::Superseded,
                "completed" => WorkEndReason::Completed,
                _ => WorkEndReason::Abandoned,
            },
        });
        Ok(Self {
            title: match row.get(3)? {
                Some(title) => title,
                None => super::children::shorten_task_label(conn, &id, None)?,
            },
            id,
            parent_id: row.get(1)?,
            short_name: row.get(2)?,
            kind,
            repository: (kind == WorkKind::Repository).then_some(Repository { remote_url }),
            ended,
            rank: row.get(8)?,
            brief: row.get(9)?,
        })
    }
}

fn project_work(entity: WorkEntity, links: Vec<WorkLink>, owner: Option<TaskOwner>) -> Work {
    let mut work = Work {
        id: entity.id,
        kind: entity.kind,
        parent_id: entity.parent_id,
        short_name: entity.short_name,
        title: entity.title,
        repository: entity.repository,
        tracker: None,
        doc: None,
        chat: None,
        ended: entity.ended,
        rank: entity.rank,
        owner: owner.map(|owner| WorkOwner {
            person: owner.person,
            person_key: owner.person_key,
            person_id: owner.person_id,
            machine_id: owner.machine.id,
        }),
    };
    for WorkLink {
        domain,
        provider,
        kind,
        external_id,
        identifier,
        url,
        ..
    } in links
    {
        match domain.as_str() {
            "tracker" => {
                work.tracker = Some(TrackerBinding {
                    provider,
                    kind,
                    external_id,
                    identifier,
                    url,
                })
            }
            "docs" => {
                work.doc = Some(DocBinding {
                    provider,
                    kind,
                    external_id,
                    url,
                })
            }
            "chat" => {
                work.chat = Some(ChatBinding {
                    provider,
                    kind,
                    external_id,
                    url,
                })
            }
            _ => {}
        }
    }
    work
}

pub(super) fn works_by_ids(
    conn: &Connection,
    ids: &std::collections::HashSet<WorkId>,
) -> StoreResult<HashMap<WorkId, Work>> {
    let mut query = conn.prepare_cached(&format!(
        "SELECT {WORK_COLUMNS},{kind},{WORK_FACETS},NULL
         FROM json_each(?1) selected CROSS JOIN tasks w ON w.id=selected.value",
        kind = work_kind_sql("w"),
    ))?;
    let ids = super::children::ids_json(ids.iter().map(WorkId::as_str));
    let entities = query
        .query_and_then([ids], |row| WorkEntity::read(conn, row))?
        .collect::<Result<_, _>>()?;
    Ok(project_works(conn, entities, None)?
        .into_iter()
        .map(|w| (w.id.clone(), w))
        .collect())
}

fn project_works(
    conn: &Connection,
    entities: Vec<WorkEntity>,
    mut routes: Option<&mut WorkRouteInputs>,
) -> StoreResult<Vec<Work>> {
    let Some(root) = entities.first() else {
        return Ok(Vec::new());
    };
    let ids = super::children::ids_json(entities.iter().map(|entity| entity.id.as_str()));
    let mut links = direct_modalities(conn, &ids)?;
    let logs = task_ownership::logs_in(conn, &ids)?;
    if let Some(inputs) = &mut routes {
        inputs.placements =
            super::scope_defaults::tree_placements_in(conn, &root.id, &ids, &inputs.local_machine)?;
    }
    Ok(entities
        .into_iter()
        .map(|entity| {
            let links = links.remove(&entity.id).unwrap_or_default();
            let owner = logs.get(&entity.id).and_then(|log| {
                let Some(inputs) = &mut routes else {
                    return task_ownership::planning_owner(log);
                };
                let reading = task_ownership::read_log(log, &inputs.local_machine);
                let shared = reading.shared.clone();
                inputs.readings.insert(entity.id.clone(), reading);
                shared
            });
            project_work(entity, links, owner)
        })
        .collect())
}

fn direct_modalities(conn: &Connection, ids: &str) -> StoreResult<HashMap<WorkId, Vec<WorkLink>>> {
    let mut query = conn.prepare_cached(
        "WITH modalities AS (
             SELECT l.work_id,l.domain,l.provider,l.external_kind,l.external_id,
                    l.external_identifier,l.external_url,
                    row_number() OVER (
                        PARTITION BY l.work_id,l.domain ORDER BY l.created_at DESC,l.id DESC
                    ) AS newest
             FROM json_each(?1) selected CROSS JOIN work_links l ON l.work_id=selected.value
             WHERE l.unlinked_at IS NULL AND l.domain IN ('tracker','docs','chat')
         )
         SELECT work_id,domain,provider,external_kind,external_id,external_identifier,external_url
         FROM modalities WHERE newest=1",
    )?;
    let mut links = HashMap::<_, Vec<_>>::new();
    for link in query.query_map([ids], WorkLink::read)? {
        let link = link?;
        links.entry(link.work_id.clone()).or_default().push(link);
    }
    Ok(links)
}

fn work_lineage(conn: &Connection, id: &WorkId) -> StoreResult<(Vec<Work>, String)> {
    let mut query = conn.prepare_cached(&format!(
        "{} SELECT {WORK_COLUMNS},{kind},{WORK_FACETS},
              CASE WHEN l.depth=0 THEN w.issue_description END
         FROM lineage l CROSS JOIN tasks w ON w.id=l.id ORDER BY l.depth DESC",
        full_lineage("?1"),
        kind = work_kind_sql("w"),
    ))?;
    let mut entities = query
        .query_and_then([id], |row| WorkEntity::read(conn, row))?
        .collect::<Result<Vec<_>, _>>()?;
    let brief = entities
        .last_mut()
        .and_then(|work| work.brief.take())
        .unwrap_or_default();
    Ok((project_works(conn, entities, None)?, brief))
}

fn memory_in(conn: &Connection, repo: &str, owner: &Work) -> StoreResult<Vec<MemoryNote>> {
    let mut query = conn.prepare_cached(
        "SELECT id,body FROM work_memories WHERE repo=?1 AND owner_id IS ?2
         AND retired_at IS NULL ORDER BY updated_at DESC,id",
    )?;
    // Released rows keep repository notes under a NULL owner ID.
    let stored_owner = (!owner.is_repository()).then_some(&owner.id);
    let notes = query
        .query_map(params![repo, stored_owner], |row| {
            Ok(MemoryNote {
                id: MemoryId::from_raw(row.get::<_, String>(0)?),
                work_id: owner.id.clone(),
                body: row.get(1)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(notes)
}

fn comments_in(conn: &Connection, id: &WorkId) -> StoreResult<Vec<Comment>> {
    let mut query = conn.prepare_cached(
        "SELECT id,body,author,created_at FROM task_comments WHERE task_id=?1
         ORDER BY created_at,id",
    )?;
    let comments = query
        .query_map([id], |row| {
            let comment = super::task_comments::read_comment(row)?;
            Ok(Comment {
                id: comment.id,
                work_id: id.clone(),
                body: comment.body,
                author: comment.author,
                created_at: comment.created_at.map(ProviderTimestamp),
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(comments)
}

#[cfg(test)]
mod tests {
    fn work_detail(
        path: &Path,
        repo: &str,
        checkout: Option<&Path>,
        address: &str,
    ) -> crate::StoreResult<Option<WorkDetail>> {
        SqliteStore::open_work_reader(path, || unreachable!("planning cannot read credentials"))?
            .expect("fixture registry exists")
            .work_detail(Some(repo), checkout, address)
    }

    use super::*;
    use crate::sqlite::SqliteStore;
    use loopflow_model::comment::{TaskComment, TaskCommentAuthor};
    use loopflow_model::contract::{MachineSpend, SpendCompleteness};
    use loopflow_model::durable::MachineId;
    use loopflow_model::plan::PlanField;
    use serde_json::{json, Value};

    const REPO: &str = "/saved/repository";

    fn fixture() -> (tempfile::TempDir, SqliteStore, WorkId) {
        let home = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&home.path().join("loopflow.db")).unwrap();
        let repository = crate::test_fixture::repository(&store, REPO);
        let root = WorkId::from(&repository);
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "INSERT OR IGNORE INTO machines(id,is_local,created_at,observed_at)
                 VALUES(?1,1,1,1)",
                [MachineId::new().as_str()],
            )
            .unwrap();
        (home, store, root)
    }

    #[test]
    fn personal_tree_and_sync_status_seek_their_records() {
        use crate::query_plans::{assert_no_empty_writes, growing_scans, statements};

        let (_home, store, repo) = fixture();
        let peer = MachineId::new();
        store
            .select_carrier(
                REPO,
                &store.plan_scope(REPO).unwrap().unwrap(),
                peer.as_str(),
            )
            .unwrap();
        let traced = statements(&store, || {
            assert_no_empty_writes(&store, || {
                let tree = store.planning_tree(None, None, false).unwrap();
                assert_eq!(tree.works[0].id, WorkId::personal_root());
                assert_eq!(tree.works[1].id, repo);
                assert!(tree.revisions.0.contains_key("planning"));
                assert_eq!(store.sync_status().unwrap().channels.len(), 2);
            });
        });
        let scans = growing_scans(&store, &traced);
        assert!(scans.is_empty(), "{}", scans.join("\n"));
    }

    fn create(store: &SqliteStore, parent: &WorkId, name: &str, setting: Option<Value>) -> WorkId {
        let id = WorkId::new();
        let fields = vec![
            PlanField::Parent(Some(parent.clone())),
            PlanField::ShortName(Some(name.into())),
            PlanField::Title(Some(name.into())),
            PlanField::Description(Some(format!("{name}'s brief"))),
        ];
        store.save_work(&id, &fields, None).unwrap();
        if let Some(value) = setting {
            store
                .edit_work_settings(&id, None, |settings| {
                    settings.insert("agent".into(), value);
                    Ok(())
                })
                .unwrap();
        }
        id
    }

    #[test]
    fn work_kind_drives_order_and_usage_even_when_the_latest_link_is_a_project() {
        let (_home, store, repo) = fixture();
        let area = create(&store, &repo, "local", None);
        let issue = create(&store, &repo, "issue", None);
        let task = create(&store, &repo, "unnamed", None);
        {
            let conn = store.conn.lock().unwrap();
            conn.execute("UPDATE tasks SET short_name=NULL WHERE id=?1", [&task])
                .unwrap();
            conn.execute(
                "UPDATE tasks SET external_issue_id='ticket' WHERE id=?1",
                [&issue],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO work_links(id,repo_id,work_id,domain,provider,external_kind,external_id,created_at,updated_at)
                 VALUES('issue',?1,?2,'tracker','linear','issue','ticket',1,1),
                       ('project',?1,?2,'tracker','linear','project','project',2,2)",
                params![repo, issue],
            ).unwrap();
            let members =
                crate::sqlite::planning_order::members_in(&conn, repo.as_str(), None).unwrap();
            assert_eq!(members.len(), 2);
            assert!(members.iter().any(|id| id == issue.as_str()));
            assert!(members.iter().any(|id| id == task.as_str()));
            conn.execute(
                "INSERT INTO usage_hourly_rollups(machine_id,hour,work_id,skill,agent,turn_count,
                 priced_turns,metered_turns,input_tokens,cached_input_tokens,cache_write_tokens,
                 output_tokens,reasoning_tokens,cost_usd,updated_at)
                 SELECT m.id,'2026-12-05T00:00:00Z',t.id,'','',1,1,1,0,0,0,0,0,1,17
                 FROM machines m CROSS JOIN tasks t WHERE m.is_local=1",
                [],
            )
            .unwrap();
        }
        let tree = store.planning_tree(None, None, false).unwrap();
        let work = |id: &WorkId| tree.works.iter().find(|w| &w.id == id).unwrap();
        assert_eq!(work(&area).kind, WorkKind::Area);
        assert_eq!(work(&task).kind, WorkKind::Task);
        assert_eq!(work(&issue).kind, WorkKind::Task);
        assert_eq!(work(&issue).tracker.as_ref().unwrap().kind, "project");
        let day = time::Date::from_calendar_date(2026, time::Month::December, 5).unwrap();
        let report = crate::sqlite::usage_rollups::usage_report(
            &store.path().unwrap(),
            None,
            day,
            day.next_day().unwrap(),
        )
        .unwrap();
        assert_eq!(report.work_count, 2);
        assert_eq!(report.top_works.len(), 2);
        assert!(report
            .top_works
            .iter()
            .all(|w| w.work_id == issue || w.work_id == task));
    }

    #[test]
    fn scoped_tree_and_detail_share_direct_modalities_and_lifecycle() {
        use crate::query_plans::{growing_scans, statements};

        let (_home, store, repo) = fixture();
        let area = create(&store, &repo, "area", None);
        let later = create(&store, &area, "later", None);
        let leaf = create(&store, &area, "leaf", None);
        let ended = create(&store, &area, "ended", None);
        let descendant = create(&store, &ended, "descendant", None);
        {
            let conn = store.conn.lock().unwrap();
            conn.execute("UPDATE tasks SET planning_rank=2 WHERE id=?1", [&later])
                .unwrap();
            conn.execute("UPDATE tasks SET abandoned_at=7 WHERE id=?1", [&ended])
                .unwrap();
            // A released writer can still leave multiple active links in one modality.
            conn.execute(
                "INSERT INTO work_links(id,repo_id,work_id,domain,provider,external_kind,external_id,
                                        external_identifier,created_at,updated_at)
                 VALUES('link_new',?1,?2,'tracker','linear','issue','new','LOO-12',4,4),
                       ('link_old',?1,?2,'tracker','asana','task','old',NULL,3,3),
                       ('link_doc',?1,?2,'docs','notion','page','guide',NULL,2,2),
                       ('link_chat',?1,?3,'chat','slack','thread','chat',NULL,1,1)",
                params![repo, leaf, area],
            ).unwrap();
        }
        let mut claimant = crate::test_fixture::ownership(&store, store.task_scope(&leaf).unwrap());
        claimant.person.name = Some("Maya".into());
        assert!(store
            .claim_task_prepared(&leaf, &claimant)
            .unwrap()
            .flatten()
            .is_some());

        let traced = statements(&store, || {
            let tree = store.planning_tree(Some(&area), Some(1), false).unwrap();
            assert_eq!(
                tree.works.iter().map(|work| &work.id).collect::<Vec<_>>(),
                [&area, &leaf, &later],
            );
            let work = &tree.works[1];
            assert_eq!(
                work.tracker.as_ref().unwrap().identifier.as_deref(),
                Some("LOO-12")
            );
            assert_eq!(work.doc.as_ref().unwrap().external_id, "guide");
            assert_eq!(work.owner.as_ref().unwrap().person.as_deref(), Some("Maya"));
            assert!(work.chat.is_none());
            let detail = work_detail(&store.path().unwrap(), REPO, None, leaf.as_str())
                .unwrap()
                .unwrap();
            assert_eq!(&detail.work, work);
            let conn = store.conn.lock().unwrap();
            let (lineage, _) = work_lineage(&conn, &leaf).unwrap();
            assert_eq!(lineage.last(), Some(work));
        });
        let scans = growing_scans(&store, &traced);
        assert!(scans.is_empty(), "{}", scans.join("\n"));

        let included = store.planning_tree(Some(&area), None, true).unwrap();
        let ended_work = included.works.iter().find(|work| work.id == ended).unwrap();
        assert_eq!(
            ended_work.ended,
            Some(WorkEnd {
                at: UnixSeconds(7),
                reason: WorkEndReason::Abandoned
            })
        );
        assert!(included.works.iter().any(|work| work.id == descendant));
        let pruned = store.planning_tree(Some(&area), None, false).unwrap();
        assert!(!pruned.works.iter().any(|work| work.id == descendant));
        let explicit = store.planning_tree(Some(&ended), None, false).unwrap();
        assert_eq!(explicit.works.as_slice(), std::slice::from_ref(ended_work));
        let root_only = store.planning_tree(Some(&area), Some(0), true).unwrap();
        assert_eq!(root_only.works.len(), 1);
    }

    fn spend(detail: &WorkDetail) -> &MachineSpend {
        let [value] = detail.spend.machines.as_slice() else {
            panic!("one answering Machine");
        };
        assert_eq!(value.synced_at, None);
        value
    }

    #[test]
    fn personal_root_work_detail_preserves_planning_ancestry_and_measured_usage() {
        let (_home, store, root) = fixture();
        let personal = WorkId::personal_root();
        let org = WorkId::new();
        let remote = "https://example.com/org/repository.git";
        {
            let conn = store.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO tasks(id,parent_task_id,issue_title,short_name,created_at)
                 VALUES(?1,?2,'Studio','studio',1)",
                params![org, personal],
            )
            .unwrap();
            conn.execute(
                "UPDATE tasks SET parent_task_id=?1,remote_url=?2 WHERE id=?3",
                params![org, remote, root],
            )
            .unwrap();
        }
        store.add_memory(&org, "Org note", "fixture").unwrap();
        let area = create(&store, &root, "area", Some(json!("codex")));
        let leaf = create(&store, &area, "leaf", Some(Value::Null));
        let sibling = create(&store, &area, "sibling", None);
        let child = create(&store, &leaf, "child", None);
        let add_note = |owner, text| store.add_memory(owner, text, "fixture").unwrap();
        add_note(&root, "Root note");
        add_note(&area, "Area note");
        add_note(&leaf, "Leaf note");
        add_note(&sibling, "Sibling only");
        let retired = add_note(&area, "Retired note");
        store.retire_memory(&retired).unwrap();
        let comment = TaskComment {
            id: uuid::Uuid::new_v4().to_string(),
            body: "Keep the thread <!-- loopflow-session:session_fixture -->".into(),
            author: TaskCommentAuthor::Person { name: None },
            created_at: Some("2026-12-05T21:42:00Z".into()),
        };
        store.append_task_comment(&leaf, &comment).unwrap();
        let path = store.path().unwrap();
        let history = crate::history::fixture_writer(&path);
        for (turn, task, input, output, cost) in [
            ("leaf", &leaf, 20, Some(5), Some(0.25)),
            ("child", &child, 4, None, None),
            ("sibling", &sibling, 900, Some(90), Some(100.0)),
        ] {
            history
                .execute(
                    "INSERT INTO turns(session_id,provider_thread,provider_turn,task_id,started_at,
                                       usage_final,usage_partial,input_tokens,output_tokens,cost_usd)
                     VALUES('fixture','thread',?1,?2,1,1,0,?3,?4,?5)",
                    params![turn, task, input, output, cost],
                )
                .unwrap();
        }
        let detail = work_detail(&path, REPO, None, "area/leaf")
            .unwrap()
            .unwrap();
        for (id, label) in [
            (&personal, "My Work"),
            (&root, "repository"),
            (&area, "area"),
        ] {
            assert_eq!(store.work_by_id(id).unwrap().unwrap().identifier, label);
        }
        assert_eq!(
            store
                .conn
                .lock()
                .unwrap()
                .query_row("SELECT count(issue_identifier) FROM tasks", [], |row| row
                    .get::<_, i64>(
                    0
                ))
                .unwrap(),
            0
        );
        assert_eq!(
            store.work_by_id(&leaf).unwrap().unwrap().identifier,
            "area/leaf"
        );
        assert_eq!(detail.brief, "leaf's brief");
        assert_eq!(
            detail.lineage.iter().map(|w| &w.id).collect::<Vec<_>>(),
            [&personal, &org, &root, &area, &leaf]
        );
        use WorkKind::{Area, PersonalRoot, Repository};
        assert_eq!(
            detail.lineage.iter().map(|w| w.kind).collect::<Vec<_>>(),
            [PersonalRoot, Area, Repository, Area, Area]
        );
        assert_eq!(detail.lineage[0].title, "My Work");
        assert_eq!(detail.lineage[0].parent_id, None);
        assert_eq!(detail.lineage[0].repository, None);
        assert_eq!(detail.lineage[1].parent_id.as_ref(), Some(&personal));
        assert_eq!(detail.lineage[2].parent_id.as_ref(), Some(&org));
        assert_eq!(
            detail.lineage[2]
                .repository
                .as_ref()
                .unwrap()
                .remote_url
                .as_deref(),
            Some(remote)
        );
        assert_eq!(detail.lineage.last(), Some(&detail.work));
        assert_eq!(
            detail
                .memory
                .iter()
                .map(|m| (&m.work_id, m.body.as_str()))
                .collect::<Vec<_>>(),
            [
                (&org, "Org note"),
                (&root, "Root note"),
                (&area, "Area note"),
                (&leaf, "Leaf note")
            ]
        );
        assert_eq!(
            detail.settings,
            [
                Setting {
                    work_id: area,
                    key: "agent".into(),
                    value: ConfigValue::Set {
                        value: json!("codex")
                    }
                },
                Setting {
                    work_id: leaf,
                    key: "agent".into(),
                    value: ConfigValue::Cleared
                },
            ]
        );
        assert_eq!(detail.comments.len(), 1);
        assert_eq!(detail.comments[0].id, comment.id);
        assert_eq!(
            detail.comments[0].author,
            TaskCommentAuthor::Session {
                session_id: "session_fixture".into(),
                requester: None,
            }
        );
        let measured = spend(&detail);
        assert_eq!(measured.completeness, SpendCompleteness::Partial);
        assert_eq!(measured.usage.input_tokens, Some(24));
        assert_eq!(measured.usage.output_tokens, Some(5));
        assert_eq!(measured.usage.cost_usd, Some(0.25));
        assert_eq!(
            measured.usage.cost_usd,
            store.work_cost(&detail.work.id).unwrap()
        );
        let sibling = work_detail(&path, REPO, None, sibling.as_str())
            .unwrap()
            .unwrap();
        assert_eq!(spend(&sibling).completeness, SpendCompleteness::Complete);
    }

    #[test]
    fn work_detail_answers_when_history_is_exclusively_locked() {
        let (_home, store, root) = fixture();
        let path = store.path().unwrap();
        drop(store);
        let mut history = crate::history::fixture_writer(&path);
        // WAL writers don't prevent reads. An exclusive rollback-journal lock does.
        history
            .execute_batch("PRAGMA journal_mode=DELETE;")
            .unwrap();
        let held = history
            .transaction_with_behavior(rusqlite::TransactionBehavior::Exclusive)
            .unwrap();
        let detail = work_detail(&path, REPO, None, root.as_str())
            .unwrap()
            .unwrap();
        assert_eq!(detail.work.id, root);
        assert_eq!(spend(&detail).completeness, SpendCompleteness::Unavailable);
        assert_eq!(spend(&detail).usage.input_tokens, None);
        assert_eq!(spend(&detail).usage.output_tokens, None);
        assert_eq!(spend(&detail).usage.cost_usd, None);
        held.rollback().unwrap();
    }

    #[test]
    fn work_detail_seeks_attributed_turns_without_filtering_out_missing_cost() {
        let (_home, store, root) = fixture();
        let path = store.path().unwrap();
        let old = crate::history::fixture_writer(&path);
        old.execute_batch(
            "DROP INDEX turns_work;
             CREATE INDEX turns_work_cost ON turns(COALESCE(task_id,wave_id,repository))
               WHERE cost_usd IS NOT NULL;
             PRAGMA user_version=3;",
        )
        .unwrap();
        old.execute(
            "INSERT INTO turns(session_id,provider_thread,provider_turn,task_id,input_tokens)
             VALUES('fixture','thread','before-upgrade',?1,12)",
            [&root],
        )
        .unwrap();
        drop(old);
        drop(crate::history::fixture_writer(&path));
        let mut conn = super::super::open_unmigrated(&path).unwrap();
        let snapshot = conn.savepoint().unwrap();
        crate::history::attach_existing(&snapshot, &path).unwrap();
        let plan = snapshot
            .prepare(&format!(
                "EXPLAIN QUERY PLAN {}",
                super::super::usage_rollups::live_spend_sql()
            ))
            .unwrap()
            .query_map([&root], |row| row.get::<_, String>(3))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert!(
            plan.iter().any(|line| {
                line.starts_with("SEARCH ") && line.contains(" USING INDEX turns_work ")
            }),
            "{plan:?}"
        );
        let detail = work_detail(&path, REPO, None, root.as_str())
            .unwrap()
            .unwrap();
        assert_eq!(spend(&detail).usage.input_tokens, Some(12));
        assert_eq!(spend(&detail).usage.cost_usd, None);
    }
}
