//! Resolve Work identities in a repository and walk their ancestors.

use crate::sqlite::{repositories::repository_id_in, SqliteStore};
use crate::StoreResult;
use loopflow_model::durable::RepositoryId;
use loopflow_model::id::{WaveId, WorkId, WorkSelector};
use rusqlite::{params, Connection, OptionalExtension};

#[derive(Debug)]
pub struct WorkAncestry<'a> {
    conn: &'a Connection,
    repo: &'a str,
}

#[derive(Debug)]
pub(crate) struct WaveAncestor {
    pub id: WaveId,
    pub name: String,
    pub repo: String,
}

const LINEAGE: &str = "WITH RECURSIVE lineage(id,parent,repository,depth) AS (
    SELECT id,parent_task_id,repository_id,0 FROM tasks WHERE id={start}
    UNION ALL
    SELECT t.id,t.parent_task_id,t.repository_id,ancestor.depth+1
    FROM lineage ancestor CROSS JOIN tasks t ON t.id=ancestor.parent AND t.repository_id=ancestor.repository
)";

pub(crate) fn lineage(start: &str) -> String {
    LINEAGE.replace("{start}", start)
}

/// All descendants, including ended Work whose records still belong here.
pub(crate) fn subtree(root: &str) -> String {
    format!(
        "WITH RECURSIVE subtree(id,repository,depth,parent) AS (
            SELECT id,repository_id,0,parent_task_id FROM tasks WHERE id={root}
            UNION ALL
            SELECT t.id,t.repository_id,b.depth+1,t.parent_task_id FROM subtree b
            CROSS JOIN tasks t ON t.parent_task_id=b.id WHERE t.repository_id=b.repository
        )"
    )
}

/// Resolve Work in this repository, preferring open Work at a matching name.
pub(crate) fn select_in(
    conn: &Connection,
    repository: &RepositoryId,
    selector: &WorkSelector<'_>,
) -> StoreResult<Option<WorkId>> {
    select_in_scope(conn, repository, selector, None)
}

pub(crate) fn select_in_scope(
    conn: &Connection,
    repository: &RepositoryId,
    selector: &WorkSelector<'_>,
    scope: Option<&str>,
) -> StoreResult<Option<WorkId>> {
    let repository = repository.as_str();
    let scope = scope.unwrap_or(repository);
    if let Some(id) = select_exact(conn, repository, selector.id())? {
        return Ok(Some(id));
    }
    if let Some(address) = selector.name_address() {
        let matches = named_matches(conn, repository, address, scope)?;
        match matches.as_slice() {
            [(id, _)] => return Ok(Some(id.clone())),
            [] => {}
            _ => {
                let mut choices = Vec::with_capacity(matches.len());
                for (id, path) in &matches {
                    // Unnamed ancestors can make paths coincide, and a path can
                    // also resolve closer to the current scope.
                    let candidate = WorkSelector::parse(path);
                    let resolves = if path.eq_ignore_ascii_case(address) {
                        false
                    } else if let Some(exact) = select_exact(conn, repository, candidate.id())? {
                        exact == *id
                    } else if let Some(path) = candidate.name_address() {
                        matches!(named_matches(conn, repository, path, scope)?.as_slice(),
                            [(selected, _)] if selected == id)
                    } else {
                        false
                    };
                    choices.push(if resolves {
                        format!("{path} ({id})")
                    } else {
                        id.to_string()
                    });
                }
                return Err(crate::StoreError::InvalidData(format!(
                    "Work {address:?} is ambiguous: {}",
                    choices.join(", ")
                )));
            }
        }
    }
    for (column, value) in [
        ("external_identifier", &selector.external_identifier),
        ("external_id", &selector.external_id),
    ] {
        let mut links = conn.prepare_cached(&format!(
            "SELECT DISTINCT work_id FROM work_links
             WHERE repo_id=?1 AND {column}=?2 AND domain='tracker' AND unlinked_at IS NULL LIMIT 2"
        ))?;
        let matches = links
            .query_map(params![repository, value], |row| row.get(0))?
            .collect::<Result<Vec<WorkId>, _>>()?;
        match matches.as_slice() {
            [id] => return Ok(Some(id.clone())),
            [] => {}
            _ => {
                return Err(crate::StoreError::InvalidData(format!(
                    "Work {value:?} is ambiguous; use its ID"
                )))
            }
        }
    }
    let identifier = conn
        .prepare_cached(
            "SELECT id FROM tasks WHERE repository_id=?1 AND issue_identifier=?2 LIMIT 2",
        )?
        .query_map(params![repository, selector.external_identifier], |row| {
            row.get(0)
        })?
        .collect::<Result<Vec<WorkId>, _>>()?;
    if let [id] = identifier.as_slice() {
        return Ok(Some(id.clone()));
    }
    let Some(prefix) = &selector.local_prefix else {
        return Ok(None);
    };
    let mut ids = conn.prepare_cached(
        "SELECT id FROM tasks WHERE repository_id=?1 AND (
            (id>=?2 AND id<?2||'~') OR (id>='task_'||?3 AND id<'task_'||?3||'~')
         ) LIMIT 2",
    )?;
    let matches = ids
        .query_map(params![repository, selector.uuid_prefix(), prefix], |row| {
            row.get(0)
        })?
        .collect::<Result<Vec<WorkId>, _>>()?;
    match matches.as_slice() {
        [id] => Ok(Some(id.clone())),
        [] => Ok(None),
        _ => Err(crate::StoreError::InvalidData(format!(
            "Work {:?} is ambiguous; use its ID",
            selector.id()
        ))),
    }
}

fn select_exact(conn: &Connection, repository: &str, id: &str) -> StoreResult<Option<WorkId>> {
    Ok(conn
        .prepare_cached("SELECT id FROM tasks WHERE id=?1 AND repository_id=?2")?
        .query_row(params![id, repository], |row| row.get(0))
        .optional()?)
}

fn named_matches(
    conn: &Connection,
    repository: &str,
    address: &str,
    scope: &str,
) -> StoreResult<Vec<(WorkId, String)>> {
    let leaf = address
        .rsplit('/')
        .next()
        .expect("a Work name has a segment");
    let scope_lineage = lineage("?4");
    let path = work_path("n.id");
    // Keep ordinary selection on the partial name index. Only scan this
    // repository's ended rows when no open name matches the full address.
    for condition in [
        "abandoned_at IS NULL AND planning_completed_at IS NULL AND planning_deleted_at IS NULL",
        "(abandoned_at IS NOT NULL OR planning_completed_at IS NOT NULL OR planning_deleted_at IS NOT NULL)",
    ] {
        let mut names = conn.prepare_cached(&format!(
            "{scope_lineage}, names(id,parent,path,direct) AS (
                SELECT id,parent_task_id,short_name,1 FROM tasks
                WHERE repository_id=?1 AND short_name IS NOT NULL AND lower(short_name)=lower(?2)
                  AND {condition}
                UNION ALL
                SELECT n.id,t.parent_task_id,coalesce(t.short_name || '/', '') || n.path,0
                FROM names n CROSS JOIN tasks t ON t.id=n.parent
             ), matches AS (
                SELECT n.id,min(COALESCE(s.depth,2147483647)) AS distance
                FROM names n LEFT JOIN lineage s ON s.id=n.parent AND s.repository=?1
                WHERE (s.id IS NOT NULL AND lower(n.path)=lower(?3)
                       AND (n.direct OR instr(?3,'/')>0))
                   OR (n.parent IS NULL AND (instr(?3,'/')=0 OR lower(n.path)=lower(?3)))
                GROUP BY n.id
             ), ranked AS (
                SELECT id,dense_rank() OVER (ORDER BY distance) AS preference FROM matches
             ) SELECT n.id,{path} AS path FROM ranked n WHERE preference=1 ORDER BY path,n.id",
        ))?;
        let matches = names
            .query_map(params![repository, leaf, address, scope], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        if !matches.is_empty() {
            return Ok(matches);
        }
    }
    Ok(Vec::new())
}

/// Path through the named ancestors, including any ended ancestor.
pub(crate) fn work_path(id: &str) -> String {
    format!(
        "({} SELECT group_concat(short_name, '/') FROM (
             SELECT w.short_name FROM lineage l CROSS JOIN tasks w ON w.id=l.id
             WHERE w.short_name IS NOT NULL ORDER BY l.depth DESC))",
        lineage(id),
    )
}

pub(crate) fn nearest_area(start: &str) -> String {
    format!(
        "({} SELECT w.id FROM lineage l CROSS JOIN tasks w ON w.id=l.id
          WHERE w.short_name IS NOT NULL ORDER BY l.depth LIMIT 1)",
        lineage(start),
    )
}

/// The released Task DTO can only name areas that also have a Wave row.
pub(crate) fn nearest_released_wave(start: &str) -> String {
    format!(
        "({} SELECT w.id FROM lineage l CROSS JOIN waves w ON w.id=l.id
          CROSS JOIN tasks t ON t.id=w.id WHERE t.short_name IS NOT NULL
          ORDER BY l.depth LIMIT 1)",
        lineage(start),
    )
}

pub(crate) fn nearest_project_link(start: &str, provider: &str) -> String {
    format!(
        "({} SELECT l.id FROM lineage a CROSS JOIN work_links l ON l.work_id=a.id
          WHERE l.domain='tracker' AND l.external_kind='project' AND l.unlinked_at IS NULL
            AND ({provider} IS NULL OR l.provider={provider})
          ORDER BY a.depth,l.provider LIMIT 1)",
        lineage(start),
    )
}

/// Members of a linked Project, or of an area's own local board before it
/// links. A nested link for that tracker starts a separate Project.
pub(crate) fn placement_subtree(root: &str, provider: &str) -> String {
    format!(
        "WITH RECURSIVE placement(id,repository_id) AS (
             SELECT id,repository_id FROM tasks WHERE id={root}
             UNION ALL
             SELECT child.id,child.repository_id FROM placement parent
             CROSS JOIN tasks child ON child.parent_task_id=parent.id
             WHERE child.repository_id=parent.repository_id
               AND CASE WHEN {provider} IS NULL THEN child.short_name IS NULL
                   ELSE NOT EXISTS(SELECT 1 FROM work_links l WHERE l.work_id=child.id
                       AND l.domain='tracker' AND l.external_kind='project'
                       AND l.provider={provider} AND l.unlinked_at IS NULL) END
         )"
    )
}

/// The selected Wave first, followed by the named ancestors that supply defaults.
pub(crate) fn wave_lineage(conn: &Connection, id: &WaveId) -> StoreResult<Vec<WaveAncestor>> {
    let mut query = conn.prepare_cached(&format!(
        "{}
         SELECT t.id,t.short_name,r.repo
         FROM lineage l CROSS JOIN tasks t ON t.id=l.id
         JOIN repository_plans r ON r.id=l.repository
         JOIN waves w ON w.id=t.id
         WHERE t.short_name IS NOT NULL ORDER BY l.depth",
        lineage("?1"),
    ))?;
    let rows = query.query_map([id], |row| {
        Ok(WaveAncestor {
            id: row.get(0)?,
            name: row.get(1)?,
            repo: row.get(2)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// SQL selecting a Wave and its Work subtree as `(id, is_task)`.
/// `root` is a SQL parameter, never a Wave name or ID.
pub(crate) fn wave_work_subtree(root: &str) -> String {
    format!(
        "WITH RECURSIVE subtree(id,repository_id,is_task) AS (
            SELECT id,repository_id,short_name IS NULL FROM tasks WHERE id={root}
            UNION
            SELECT t.id,t.repository_id,t.short_name IS NULL FROM subtree branch
            CROSS JOIN tasks t ON t.parent_task_id=branch.id
            WHERE t.repository_id=branch.repository_id
              AND (t.short_name IS NULL OR t.abandoned_at IS NULL)
        ) SELECT id,is_task FROM subtree"
    )
}

impl<'a> WorkAncestry<'a> {
    /// Use the same checkout and SQLite snapshot for the entire reading.
    pub fn new(conn: &'a Connection, repo: &'a str) -> Self {
        Self { conn, repo }
    }

    pub fn resolve(&self, work: &WorkId) -> StoreResult<Option<WorkId>> {
        Ok(self.ancestors(work)?.into_iter().next())
    }

    /// The selected node first, followed by the ancestors of its Work row.
    pub fn ancestors(&self, selected: &WorkId) -> StoreResult<Vec<WorkId>> {
        let root;
        let id = if selected.is_repository() {
            // Memory requested through a retained locator follows the selected root.
            let known = self
                .conn
                .prepare_cached("SELECT 1 FROM repository_plans WHERE id=?1 AND repo=?2")?
                .exists(params![selected, self.repo])?;
            if !known {
                return Ok(Vec::new());
            }
            let Some(id) = repository_id_in(self.conn, self.repo)? else {
                return Ok(Vec::new());
            };
            root = id;
            root.as_str()
        } else {
            selected.as_str()
        };
        let mut query = self.conn.prepare_cached(&format!(
            "{}
             SELECT t.id FROM lineage l CROSS JOIN tasks t ON t.id=l.id
             JOIN repository_plans r ON r.id=l.repository
             WHERE r.repo=?2 AND (t.short_name IS NULL OR t.abandoned_at IS NULL)
             ORDER BY l.depth",
            lineage("?1"),
        ))?;
        let rows = query.query_map(params![id, self.repo], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

impl SqliteStore {
    /// Whether `root` is `wave` itself or an ancestor in its repository.
    pub fn wave_contains(&self, root: &WaveId, wave: &WaveId) -> StoreResult<bool> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(wave_lineage(&conn, wave)?
            .iter()
            .any(|wave| &wave.id == root))
    }

    pub fn resolve_work(&self, repo: &str, work: &WorkId) -> StoreResult<Option<WorkId>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        WorkAncestry::new(&snapshot, repo).resolve(work)
    }

    pub fn work_ancestors(&self, repo: &str, work: &WorkId) -> StoreResult<Vec<WorkId>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        WorkAncestry::new(&snapshot, repo).ancestors(work)
    }
}

#[cfg(test)]
mod tests {
    use crate::session::{PrimaryScope, SessionFilter};
    use crate::test_fixture;
    use crate::work::task::NewTask;
    use loopflow_model::durable::TaskId;
    use loopflow_model::id::WorkId;
    use loopflow_model::plan::PlanField;

    #[test]
    fn bare_work_names_prefer_direct_children_and_ambiguity_offers_usable_addresses() {
        let dir = tempfile::tempdir().unwrap();
        let store = test_fixture::open(&dir.path().join("store.db")).unwrap();
        let repo = "/repo";
        let root = WorkId::parse(test_fixture::repository(&store, repo).as_str()).unwrap();
        let file = |parent: &WorkId, name: Option<&str>| {
            let id = WorkId::new();
            store
                .save_work(
                    repo,
                    &id,
                    &[
                        PlanField::Parent(Some(parent.clone())),
                        PlanField::ShortName(name.map(str::to_owned)),
                        PlanField::Title(Some(name.unwrap_or("Unnamed parent").into())),
                    ],
                    None,
                )
                .unwrap();
            id
        };
        let platform = file(&root, Some("platform"));
        let nested = file(&platform, Some("sync"));
        let unnamed = file(&root, None);
        let hidden = file(&unnamed, Some("sync"));
        let top = file(&root, Some("sync"));
        let select = |address| store.work_at(repo, address).unwrap().unwrap().id;

        assert_eq!(select("SYNC"), top);
        assert_eq!(select("platform/sync"), nested);
        let scope = TaskId::from_raw(platform.as_str());
        assert_eq!(
            store
                .work_at_from(repo, "sync", Some(&scope))
                .unwrap()
                .unwrap()
                .id,
            nested
        );

        store
            .save_work(repo, &top, &[PlanField::ShortName(None)], None)
            .unwrap();
        let error = store.work_at(repo, "sync").unwrap_err().to_string();
        assert!(
            error.ends_with(&format!("platform/sync ({nested}), {hidden}")),
            "{error}"
        );
        assert_eq!(select("platform/sync"), nested);
        assert_eq!(select(hidden.as_str()), hidden);

        let unnamed = file(&platform, None);
        let duplicate = file(&unnamed, Some("sync"));
        let error = store.work_at(repo, "sync").unwrap_err().to_string();
        assert!(!error.contains("platform/sync"), "{error}");
        assert!(
            error.contains(nested.as_str()) && error.contains(duplicate.as_str()),
            "{error}"
        );
        assert_eq!(select(nested.as_str()), nested);
        assert_eq!(select(duplicate.as_str()), duplicate);
    }

    #[test]
    fn wave_reads_follow_parent_tasks_across_tracker_projects() {
        let dir = tempfile::tempdir().unwrap();
        let store = test_fixture::open(&dir.path().join("store.db")).unwrap();
        let repository = test_fixture::repository(&store, "/repo");
        let platform = test_fixture::project(&store, "/repo", "platform");
        let runtime = test_fixture::project(&store, "/repo", "runtime");
        let file = |title: &str, project, parent_task_id| {
            store
                .create_task(&NewTask {
                    id: TaskId::new(),
                    repository_id: repository.clone(),
                    project_id: project,
                    parent_task_id,
                    due_date: None,
                    title: title.into(),
                    description: String::new(),
                })
                .unwrap()
                .id
        };
        let parent = file("Parent", Some(platform.id), None);
        let child = file("Child", Some(runtime.id), Some(parent.clone()));
        let grandchild = file("Grandchild", None, Some(child.clone()));
        let session = test_fixture::unpublished_conversation(
            Some(child.clone()),
            Some(runtime.wave_id.clone()),
            1,
        );
        let session = store.create_session_prepared(session, None).unwrap();
        let primary = store
            .ensure_primary_session(
                &PrimaryScope::Named(
                    loopflow_model::id::WorkId::parse(runtime.wave_id.as_str()).unwrap(),
                ),
                test_fixture::unpublished_conversation(None, Some(runtime.wave_id.clone()), 2),
                None,
                None,
            )
            .unwrap();
        let sessions = |wave| {
            store
                .projected_sessions(
                    &SessionFilter {
                        wave: Some(wave),
                        headless: true,
                        ..Default::default()
                    },
                    None,
                    3,
                    "[]",
                )
                .unwrap()
                .unwrap()
                .into_iter()
                .map(|session| session.id)
                .collect::<Vec<_>>()
        };

        assert_eq!(
            store.task_ids_in_wave(&platform.wave_id).unwrap(),
            [parent, child, grandchild].into_iter().collect()
        );
        assert_eq!(store.open_task_count(&platform.wave_id).unwrap(), 3);
        assert_eq!(store.open_task_count(&runtime.wave_id).unwrap(), 0);
        assert_eq!(sessions(platform.wave_id), [session.id]);
        assert_eq!(sessions(runtime.wave_id), [primary.id]);
    }
}
