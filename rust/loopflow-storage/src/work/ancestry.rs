//! Resolve Work identities in a repository and walk their ancestors.

use crate::sqlite::{repositories::repository_id_in, SqliteStore};
use crate::StoreResult;
use loopflow_model::durable::{ProjectId, TaskId, WorkRef};
use loopflow_model::id::WaveId;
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
    retired: bool,
    parent: Option<WaveId>,
}

/// The selected Wave first. Retired Waves stay in the chain so their notes
/// can follow the live ancestor that now owns them.
pub(crate) fn wave_lineage(
    conn: &Connection,
    id: &WaveId,
    repo: Option<&str>,
) -> StoreResult<Vec<WaveAncestor>> {
    let mut query = conn.prepare_cached(
        "WITH RECURSIVE lineage(id,name,repo,parent,retired,depth) AS (
            SELECT id,name,repo,parent_wave_id,retired_at IS NOT NULL,0 FROM waves
            WHERE id=?1 AND (?2 IS NULL OR repo=?2)
            UNION ALL
            SELECT w.id,w.name,w.repo,w.parent_wave_id,w.retired_at IS NOT NULL,l.depth+1
            FROM lineage l JOIN waves w ON w.id=l.parent AND w.repo=l.repo
        ) SELECT id,name,repo,parent,retired FROM lineage ORDER BY depth",
    )?;
    let rows = query.query_map(params![id, repo], |row| {
        Ok(WaveAncestor {
            id: row.get(0)?,
            name: row.get(1)?,
            repo: row.get(2)?,
            parent: row.get(3)?,
            retired: row.get(4)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// SQL selecting a Wave and its Work subtree as `(id, is_task)`.
/// A Task's Project supplies its parent only when it has no parent Task.
/// `root` is a SQL parameter, never a Wave name or ID.
pub(crate) fn wave_work_subtree(root: &str) -> String {
    format!(
        "WITH RECURSIVE subtree(id,repo,is_task) AS (
            SELECT id,repo,0 FROM waves WHERE id={root}
            UNION
            SELECT w.id,parent.repo,0 FROM subtree parent
            CROSS JOIN waves w INDEXED BY idx_waves_parent ON w.parent_wave_id=parent.id
            WHERE NOT parent.is_task AND w.repo=parent.repo AND w.retired_at IS NULL
            UNION
            SELECT t.id,parent.repo,1 FROM subtree parent
            CROSS JOIN projects p ON p.wave_id=parent.id
            CROSS JOIN tasks t ON t.project_id=p.id
            CROSS JOIN repository_plans r ON r.id=t.repository_id
            WHERE NOT parent.is_task AND t.parent_task_id IS NULL AND r.repo=parent.repo
            UNION
            SELECT t.id,parent.repo,1 FROM subtree parent
            CROSS JOIN tasks t ON t.parent_task_id=parent.id
            CROSS JOIN repository_plans r ON r.id=t.repository_id
            WHERE parent.is_task AND r.repo=parent.repo
        ) SELECT id,is_task FROM subtree"
    )
}

impl<'a> WorkAncestry<'a> {
    /// Use the same checkout and SQLite snapshot for the entire reading.
    pub fn new(conn: &'a Connection, repo: &'a str) -> Self {
        Self { conn, repo }
    }

    pub fn resolve(&self, work: &WorkRef) -> StoreResult<Option<WorkRef>> {
        match work {
            WorkRef::Repository(id) => {
                let known = self
                    .conn
                    .prepare_cached("SELECT 1 FROM repository_plans WHERE id=?1 AND repo=?2")?
                    .exists(params![id.as_str(), self.repo])?;
                if known {
                    return self.repository();
                }
                Ok(None)
            }
            WorkRef::Task(id) => {
                let known = self
                    .conn
                    .prepare_cached(
                        "SELECT 1 FROM tasks t JOIN repository_plans r ON r.id=t.repository_id
                         WHERE t.id=?1 AND r.repo=?2",
                    )?
                    .exists(params![id.as_str(), self.repo])?;
                Ok(known.then(|| work.clone()))
            }
            WorkRef::Project(id) => Ok(self.project_wave(id)?.map(|_| work.clone())),
            WorkRef::Wave(id) => self.resolve_wave(id),
        }
    }

    fn repository(&self) -> StoreResult<Option<WorkRef>> {
        Ok(repository_id_in(self.conn, self.repo)?.map(WorkRef::Repository))
    }

    /// A removed Wave's notes read as its nearest surviving ancestor's.
    fn resolve_wave(&self, id: &WaveId) -> StoreResult<Option<WorkRef>> {
        let lineage = wave_lineage(self.conn, id, Some(self.repo))?;
        if let Some(wave) = lineage.iter().find(|wave| !wave.retired) {
            return Ok(Some(WorkRef::Wave(wave.id.clone())));
        }
        if lineage.last().is_some_and(|wave| wave.parent.is_none()) {
            return self.repository();
        }
        Ok(None)
    }

    fn project_wave(&self, id: &ProjectId) -> StoreResult<Option<WaveId>> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT w.id FROM projects p JOIN waves w ON w.id=p.wave_id
                 WHERE p.id=?1 AND w.repo=?2",
            )?
            .query_row(params![id.as_str(), self.repo], |row| row.get(0))
            .optional()?)
    }

    /// The resolved Work first, then parent Tasks, Project, Waves and repository.
    pub fn ancestors(&self, selected: &WorkRef) -> StoreResult<Vec<WorkRef>> {
        let (mut chain, project) = match selected {
            WorkRef::Task(id) => self.task_lineage(id)?,
            WorkRef::Project(id) => (Vec::new(), Some(id.clone())),
            WorkRef::Wave(id) => return self.with_wave_ancestors(Vec::new(), id),
            WorkRef::Repository(_) => return Ok(self.resolve(selected)?.into_iter().collect()),
        };
        if let Some(project) = project {
            if let Some(wave) = self.project_wave(&project)? {
                chain.push(WorkRef::Project(project));
                return self.with_wave_ancestors(chain, &wave);
            }
        }
        if !chain.is_empty() {
            chain.extend(self.repository()?);
        }
        Ok(chain)
    }

    /// The outermost Task supplies the Project. A child can retain a different
    /// Project in its tracker while inheriting through its parent here.
    fn task_lineage(&self, id: &TaskId) -> StoreResult<(Vec<WorkRef>, Option<ProjectId>)> {
        let mut query = self.conn.prepare_cached(
            "WITH RECURSIVE lineage(id,parent,project,depth) AS (
                SELECT t.id,t.parent_task_id,t.project_id,0
                FROM tasks t JOIN repository_plans r ON r.id=t.repository_id
                WHERE t.id=?1 AND r.repo=?2
                UNION ALL
                SELECT t.id,t.parent_task_id,t.project_id,l.depth+1
                FROM lineage l CROSS JOIN tasks t ON t.id=l.parent
                JOIN repository_plans r ON r.id=t.repository_id WHERE r.repo=?2
            ) SELECT id,project FROM lineage ORDER BY depth",
        )?;
        let mut rows = query.query(params![id.as_str(), self.repo])?;
        let mut chain = Vec::new();
        let mut project = None;
        while let Some(row) = rows.next()? {
            chain.push(WorkRef::Task(TaskId::from_raw(row.get::<_, String>(0)?)));
            project = row.get::<_, Option<String>>(1)?.map(ProjectId::from_raw);
        }
        Ok((chain, project))
    }

    fn with_wave_ancestors(
        &self,
        mut chain: Vec<WorkRef>,
        id: &WaveId,
    ) -> StoreResult<Vec<WorkRef>> {
        let waves = wave_lineage(self.conn, id, Some(self.repo))?;
        let reaches_root = waves.last().is_some_and(|wave| wave.parent.is_none());
        chain.extend(
            waves
                .into_iter()
                .filter_map(|wave| (!wave.retired).then_some(WorkRef::Wave(wave.id))),
        );
        if reaches_root || !chain.is_empty() {
            chain.extend(self.repository()?);
        }
        Ok(chain)
    }

    /// The stored owners whose notes read as `work`'s, including removed Waves.
    pub(crate) fn source_owners(&self, work: &WorkRef) -> StoreResult<Vec<WorkRef>> {
        let mut result = vec![work.clone()];
        let parent = match work {
            WorkRef::Task(_) | WorkRef::Project(_) => return Ok(result),
            WorkRef::Wave(id) => Some(id.as_str()),
            WorkRef::Repository(_) => None,
        };
        let mut query = self.conn.prepare_cached(
            "WITH RECURSIVE removed(id) AS (
                SELECT id FROM waves WHERE repo=?1 AND parent_wave_id IS ?2 AND retired_at IS NOT NULL
                UNION
                SELECT w.id FROM waves w JOIN removed r ON w.parent_wave_id=r.id
                WHERE w.repo=?1 AND w.retired_at IS NOT NULL
            ) SELECT id FROM removed",
        )?;
        let rows = query.query_map(params![self.repo, parent], |row| row.get::<_, WaveId>(0))?;
        for id in rows {
            result.push(WorkRef::Wave(id?));
        }
        Ok(result)
    }
}

impl SqliteStore {
    /// Whether `root` is `wave` itself or an ancestor in its repository.
    pub fn wave_contains(&self, root: &WaveId, wave: &WaveId) -> StoreResult<bool> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(wave_lineage(&conn, wave, None)?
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
