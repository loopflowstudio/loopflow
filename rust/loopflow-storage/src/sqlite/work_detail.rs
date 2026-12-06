//! One planning snapshot, with optional Machine-local usage evidence.

use std::path::Path;

use loopflow_model::contract::{
    Comment, MemoryNote, Setting, Work, WorkDetail, WorkList, WorkSpend,
};
use loopflow_model::durable::{MemoryId, RepositoryId};
use loopflow_model::id::{WorkId, WorkSelector};
use rusqlite::{params, Connection, Row};

use super::usage_rollups::subtree_spend;
use crate::work::ancestry::{full_lineage, select_in_scope, spend_subtree};
use crate::{StoreError, StoreResult};

pub fn work_detail(
    path: &Path,
    repo: &str,
    checkout: Option<&Path>,
    address: &str,
) -> StoreResult<Option<WorkDetail>> {
    read_work(path, repo, checkout, address, |snapshot, id| {
        let (lineage, brief) = work_lineage(snapshot, id)?;
        let work = lineage.last().cloned().ok_or(StoreError::NotFound)?;
        let mut memory = Vec::new();
        let mut settings = Vec::new();
        let mut owner_channel = "personal";
        for owner in &lineage {
            if owner.repository_id.is_some() {
                owner_channel = repo;
            }
            memory.extend(memory_in(snapshot, owner_channel, owner)?);
            settings.extend(
                super::work_records::settings_in(snapshot, owner.id.as_str())?
                    .into_iter()
                    .map(|(key, value)| Setting {
                        work_id: owner.id.clone(),
                        key,
                        value: (!value.is_null()).then_some(value),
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
        })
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
    if !path
        .try_exists()
        .map_err(|err| StoreError::InvalidData(format!("cannot find the Work registry: {err}")))?
    {
        return Ok(None);
    }
    let mut conn = super::open_unmigrated(path)?;
    let snapshot = conn.savepoint()?;
    let id = match WorkId::parse(address).ok() {
        Some(id)
            if snapshot
                .prepare_cached("SELECT 1 FROM tasks WHERE id=?1 AND repository_id IS NULL")?
                .exists([&id])? =>
        {
            Some(id)
        }
        _ => match super::repositories::repository_id_in(&snapshot, repo)? {
            Some(repository) => {
                let scope = checkout
                    .map(|root| {
                        let sql = format!("SELECT {}", super::task_work::checkout_at("?1"));
                        snapshot.query_row(&sql, [root.to_string_lossy()], |row| {
                            row.get::<_, Option<String>>(0)
                        })
                    })
                    .transpose()?
                    .flatten();
                select_in_scope(
                    &snapshot,
                    &repository,
                    &WorkSelector::parse(address),
                    scope.as_deref(),
                )?
            }
            None => None,
        },
    };
    id.map(|id| read(&snapshot, &id)).transpose()
}

/// The stable planning fields in both the full tree and repository list.
pub(super) const WORK_COLUMNS: &str =
    "w.id,w.parent_task_id,w.short_name,COALESCE(w.issue_title,w.issue_identifier,w.id)";

impl super::SqliteStore {
    /// The complete saved tree and its planning revision, read in one snapshot.
    pub fn planning_tree(&self) -> StoreResult<WorkList> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        let mut query = snapshot.prepare_cached(&format!(
            "{} SELECT {WORK_COLUMNS},
                CASE WHEN w.id=s.repository THEN s.repository END,w.remote_url
             FROM subtree s CROSS JOIN tasks w ON w.id=s.id ORDER BY s.depth,w.id",
            spend_subtree("?1"),
        ))?;
        let works = query
            .query_map([WorkId::personal_root()], work_row)?
            .collect::<Result<_, _>>()?;
        let revisions = snapshot
            .prepare_cached("SELECT domain,revision FROM store_revisions WHERE domain='planning'")?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        Ok(WorkList {
            works,
            revisions: loopflow_model::revisions::Revisions(revisions),
        })
    }
}

fn work_row(row: &Row<'_>) -> rusqlite::Result<Work> {
    Ok(Work {
        id: row.get(0)?,
        parent_id: row.get(1)?,
        short_name: row.get(2)?,
        title: row.get(3)?,
        repository_id: row.get::<_, Option<String>>(4)?.map(RepositoryId::from_raw),
        remote_url: row.get(5)?,
    })
}

fn work_lineage(conn: &Connection, id: &WorkId) -> StoreResult<(Vec<Work>, String)> {
    let mut query = conn.prepare_cached(&format!(
        "{} SELECT {WORK_COLUMNS},
              CASE WHEN w.id=l.repository THEN l.repository END,w.remote_url,
              CASE WHEN l.depth=0 THEN w.issue_description END
         FROM lineage l CROSS JOIN tasks w ON w.id=l.id ORDER BY l.depth DESC",
        full_lineage("?1"),
    ))?;
    let mut lineage = Vec::new();
    let mut brief = None;
    let mut rows = query.query([id])?;
    while let Some(row) = rows.next()? {
        lineage.push(work_row(row)?);
        brief = row.get(6)?;
    }
    Ok((lineage, brief.unwrap_or_default()))
}

fn memory_in(conn: &Connection, repo: &str, owner: &Work) -> StoreResult<Vec<MemoryNote>> {
    let mut query = conn.prepare_cached(
        "SELECT id,body FROM work_memories WHERE repo=?1 AND owner_id IS ?2
         AND retired_at IS NULL ORDER BY updated_at DESC,id",
    )?;
    // Released rows keep repository notes under a NULL owner ID.
    let stored_owner = owner.repository_id.is_none().then_some(&owner.id);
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
                created_at: comment.created_at,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(comments)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sqlite::SqliteStore;
    use loopflow_model::comment::{TaskComment, TaskCommentAuthor};
    use loopflow_model::contract::{MachineSpend, Remote, SpendCompleteness};
    use loopflow_model::durable::{MachineId, TaskId};
    use loopflow_model::plan::PlanField;
    use serde_json::{json, Value};

    const REPO: &str = "/saved/repository";

    fn fixture() -> (tempfile::TempDir, SqliteStore, WorkId) {
        let home = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&home.path().join("loopflow.db")).unwrap();
        let repository = crate::test_fixture::repository(&store, REPO);
        let root = WorkId::parse(repository.as_str()).unwrap();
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
                let tree = store.planning_tree().unwrap();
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
        store.save_work(REPO, &id, &fields, None).unwrap();
        if let Some(value) = setting {
            store
                .edit_work_settings(REPO, &id, None, |settings| {
                    settings.insert("agent".into(), value);
                    Ok(())
                })
                .unwrap();
        }
        id
    }

    fn spend(detail: &WorkDetail) -> &MachineSpend {
        let [Remote::Live { value }] = detail.spend.machines.as_slice() else {
            panic!("one answering Machine");
        };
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
                "INSERT INTO tasks(id,parent_task_id,issue_identifier,issue_title,short_name,created_at)
                 VALUES(?1,?2,'studio','Studio','studio',1)",
                params![org, personal],
            )
            .unwrap();
            conn.execute(
                "UPDATE tasks SET parent_task_id=?1,remote_url=?2 WHERE id=?3",
                params![org, remote, root],
            )
            .unwrap();
        }
        store
            .add_memory(
                super::super::plan_carriers::PERSONAL_CHANNEL,
                &org,
                "Org note",
                "fixture",
            )
            .unwrap();
        let area = create(&store, &root, "area", Some(json!("codex")));
        let leaf = create(&store, &area, "leaf", Some(Value::Null));
        let sibling = create(&store, &area, "sibling", None);
        let child = create(&store, &leaf, "child", None);
        let add_note = |owner, text| store.add_memory(REPO, owner, text, "fixture").unwrap();
        add_note(&root, "Root note");
        add_note(&area, "Area note");
        add_note(&leaf, "Leaf note");
        add_note(&sibling, "Sibling only");
        let retired = add_note(&area, "Retired note");
        store.retire_memory(REPO, retired.as_str()).unwrap();
        let comment = TaskComment {
            id: uuid::Uuid::new_v4().to_string(),
            body: "Keep the thread <!-- loopflow-session:session_fixture -->".into(),
            author: TaskCommentAuthor::Person { name: None },
            created_at: Some("2026-12-05T21:42:00Z".into()),
        };
        store
            .append_task_comment(&TaskId::from_raw(leaf.as_str()), &comment)
            .unwrap();
        let path = store.path().unwrap();
        let history = Connection::open(crate::history::history_path(&path)).unwrap();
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
        assert_eq!(
            store.work_by_id(&leaf).unwrap().unwrap().identifier,
            "area/leaf"
        );
        assert_eq!(detail.brief, "leaf's brief");
        assert_eq!(
            detail.lineage.iter().map(|w| &w.id).collect::<Vec<_>>(),
            [&personal, &org, &root, &area, &leaf]
        );
        assert_eq!(detail.lineage[0].title, "My Work");
        assert_eq!(detail.lineage[0].parent_id, None);
        assert_eq!(detail.lineage[0].repository_id, None);
        assert_eq!(detail.lineage[1].parent_id.as_ref(), Some(&personal));
        assert_eq!(detail.lineage[2].parent_id.as_ref(), Some(&org));
        assert_eq!(detail.lineage[2].remote_url.as_deref(), Some(remote));
        assert_eq!(
            detail
                .lineage
                .get(2)
                .unwrap()
                .repository_id
                .as_ref()
                .unwrap()
                .as_str(),
            root.as_str()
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
                    value: Some(json!("codex"))
                },
                Setting {
                    work_id: leaf,
                    key: "agent".into(),
                    value: None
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
        assert_eq!(measured.input_tokens, Some(24));
        assert_eq!(measured.output_tokens, Some(5));
        assert_eq!(measured.cost_usd, Some(0.25));
        assert_eq!(measured.cost_usd, store.work_cost(&detail.work.id).unwrap());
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
        let mut history = Connection::open(crate::history::history_path(&path)).unwrap();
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
        assert_eq!(spend(&detail).input_tokens, None);
        assert_eq!(spend(&detail).output_tokens, None);
        assert_eq!(spend(&detail).cost_usd, None);
        held.rollback().unwrap();
    }

    #[test]
    fn work_detail_seeks_attributed_turns_without_filtering_out_missing_cost() {
        let (_home, store, root) = fixture();
        let path = store.path().unwrap();
        let old = Connection::open(crate::history::history_path(&path)).unwrap();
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
        drop(crate::history::open_writer(&path).unwrap());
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
            plan.iter().any(
                |line| line.contains("SEARCH history.turns USING INDEX turns_work")
                    || line.contains("SEARCH turns USING INDEX turns_work")
            ),
            "{plan:?}"
        );
        let detail = work_detail(&path, REPO, None, root.as_str())
            .unwrap()
            .unwrap();
        assert_eq!(spend(&detail).input_tokens, Some(12));
        assert_eq!(spend(&detail).cost_usd, None);
    }
}
