//! Resolve Work identities in a repository and walk their ancestors.

use crate::sqlite::{repositories::repository_id_in, SqliteStore};
use crate::StoreResult;
use loopflow_model::durable::{ProjectId, RepositoryId, TaskId, WorkRef};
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

/// Resolve a Work inside the selected repository. Only open Work claims a
/// name; identity and tracker links remain usable after a Work ends.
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
    let exact = conn
        .prepare_cached("SELECT id FROM tasks WHERE id=?1 AND repository_id=?2")?
        .query_row(params![selector.id(), repository], |row| row.get(0))
        .optional()?;
    if exact.is_some() {
        return Ok(exact);
    }
    if let Some(address) = selector.name_address() {
        let leaf = address
            .rsplit('/')
            .next()
            .expect("a Work name has a segment");
        let scope_lineage = lineage("?4");
        let path = work_path("n.id");
        let mut names = conn.prepare_cached(&format!(
            "{scope_lineage}, names(id,parent,path) AS (
                SELECT id,parent_task_id,short_name
                FROM tasks
                WHERE repository_id=?1 AND short_name IS NOT NULL AND lower(short_name)=lower(?2)
                  AND abandoned_at IS NULL AND planning_completed_at IS NULL AND planning_deleted_at IS NULL
                UNION ALL
                SELECT n.id,t.parent_task_id,coalesce(t.short_name || '/', '') || n.path
                FROM names n CROSS JOIN tasks t ON t.id=n.parent
             ), matches AS (
                SELECT n.id,min(COALESCE(s.depth,2147483647)) AS distance
                FROM names n LEFT JOIN lineage s ON s.id=n.parent AND s.repository=?1
                WHERE (s.id IS NOT NULL AND lower(n.path)=lower(?3))
                   OR (n.parent IS NULL AND (instr(?3,'/')=0 OR lower(n.path)=lower(?3)))
                GROUP BY n.id
             ), ranked AS (
                SELECT *, dense_rank() OVER (ORDER BY distance) AS preference FROM matches
             ) SELECT n.id,{path} AS path FROM ranked n WHERE preference=1 ORDER BY path,n.id",
        ))?;
        let matches = names
            .query_map(params![repository, leaf, address, scope], |row| {
                Ok((row.get::<_, WorkId>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        match matches.as_slice() {
            [(id, _)] => return Ok(Some(id.clone())),
            [] => {}
            _ => {
                return Err(crate::StoreError::InvalidData(format!(
                    "Work {address:?} is ambiguous: {}",
                    matches
                        .iter()
                        .map(|(_, path)| path.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                )))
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
    // UUIDs contain a separator after eight digits. Accept compact prefixes too.
    let uuid_prefix = if prefix.len() > 8 {
        [8, 4, 4, 4, 12]
            .into_iter()
            .scan(prefix.as_str(), |remaining, len| {
                if remaining.is_empty() {
                    return None;
                }
                let (part, rest) = remaining.split_at(remaining.len().min(len));
                *remaining = rest;
                Some(part)
            })
            .collect::<Vec<_>>()
            .join("-")
    } else {
        prefix.clone()
    };
    let matches = ids
        .query_map(params![repository, uuid_prefix, prefix], |row| row.get(0))?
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

// WorkRef is still the shape of the released CLI, Desktop, and Hub v1.
// Derive it from the Work row when one is present.
fn work_ref(id: String, root: bool, named: bool) -> StoreResult<WorkRef> {
    if root {
        Ok(WorkRef::Repository(RepositoryId::from_raw(id)))
    } else if let Some(wave) = named.then(|| WaveId::parse(&id).ok()).flatten() {
        Ok(WorkRef::Wave(wave))
    } else {
        Ok(WorkRef::Task(TaskId::from_raw(id)))
    }
}

pub(crate) fn memory_owner_ref(
    conn: &Connection,
    owner_id: Option<String>,
    repository: Option<&RepositoryId>,
) -> StoreResult<WorkRef> {
    let Some(id) = owner_id else {
        return repository
            .cloned()
            .map(WorkRef::Repository)
            .ok_or_else(|| crate::StoreError::InvalidData("missing memory owner id".into()));
    };
    let role = conn
        .prepare_cached("SELECT id=repository_id,short_name IS NOT NULL FROM tasks WHERE id=?1")?
        .query_row([&id], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?;
    if let Some((root, named)) = role {
        return work_ref(id, root, named);
    }
    // Hub v1 can deliver a note before its owner. Its legacy Project IDs
    // and Wave IDs can still be resolved after the rest of the page arrives.
    if id.starts_with("proj_") {
        Ok(WorkRef::Project(ProjectId::from_raw(id)))
    } else if let Ok(id) = WaveId::parse(&id) {
        Ok(WorkRef::Wave(id))
    } else {
        Ok(WorkRef::Task(TaskId::from_raw(id)))
    }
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

    pub fn resolve(&self, work: &WorkRef) -> StoreResult<Option<WorkRef>> {
        Ok(self.ancestors(work)?.into_iter().next())
    }

    /// The selected node first, followed by the ancestors of its Work row.
    pub fn ancestors(&self, selected: &WorkRef) -> StoreResult<Vec<WorkRef>> {
        let id = match selected {
            // Released commands can select a repository locator. Unscoped
            // memory follows the selected repository at that checkout.
            WorkRef::Repository(id) => {
                let known = self
                    .conn
                    .prepare_cached("SELECT 1 FROM repository_plans WHERE id=?1 AND repo=?2")?
                    .exists(params![id.as_str(), self.repo])?;
                if !known {
                    return Ok(Vec::new());
                }
                let Some(id) = repository_id_in(self.conn, self.repo)? else {
                    return Ok(Vec::new());
                };
                id.to_string()
            }
            // Existing callers can still hold a Project ID (including a v1
            // memory record). Its Work owns the Project's former scope.
            WorkRef::Project(id) => {
                let wave = self
                    .conn
                    .prepare_cached("SELECT wave_id FROM projects WHERE id=?1")?
                    .query_row([id.as_str()], |row| row.get::<_, String>(0))
                    .optional()?;
                let Some(wave) = wave else {
                    return Ok(Vec::new());
                };
                wave
            }
            _ => selected.id().to_owned(),
        };
        let mut query = self.conn.prepare_cached(&format!(
            "{}
             SELECT t.id,t.id=t.repository_id,t.short_name
             FROM lineage l CROSS JOIN tasks t ON t.id=l.id
             JOIN repository_plans r ON r.id=l.repository
             WHERE r.repo=?2 AND (t.short_name IS NULL OR t.abandoned_at IS NULL)
             ORDER BY l.depth",
            lineage("?1"),
        ))?;
        let mut rows = query.query(params![id, self.repo])?;
        let mut chain = Vec::new();
        while let Some(row) = rows.next()? {
            let id = row.get::<_, String>(0)?;
            let root = row.get::<_, bool>(1)?;
            let named = row.get::<_, Option<String>>(2)?.is_some();
            chain.push(work_ref(id, root, named)?);
        }
        Ok(chain)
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

    pub fn resolve_work(&self, repo: &str, work: &WorkRef) -> StoreResult<Option<WorkRef>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        WorkAncestry::new(&snapshot, repo).resolve(work)
    }

    pub fn work_ancestors(&self, repo: &str, work: &WorkRef) -> StoreResult<Vec<WorkRef>> {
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
                &PrimaryScope::Wave(runtime.wave_id.clone()),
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
