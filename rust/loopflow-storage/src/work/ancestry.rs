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

/// SQL selecting the given Wave and each live descendant, by the parent index.
/// `root` is a SQL parameter, never a Wave name or ID.
pub(crate) fn wave_subtree(root: &str) -> String {
    format!(
        "WITH RECURSIVE subtree(id,repo) AS (
            SELECT id,repo FROM waves WHERE id={root}
            UNION ALL
            SELECT w.id,w.repo FROM subtree parent JOIN waves w ON w.parent_wave_id=parent.id
            WHERE w.repo=parent.repo AND w.retired_at IS NULL
        ) SELECT id FROM subtree"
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
