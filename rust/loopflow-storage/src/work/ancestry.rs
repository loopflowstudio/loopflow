//! Resolve Work identities in a repository and walk their ancestors.

use crate::sqlite::{repositories::repository_id_in, SqliteStore};
use crate::StoreResult;
use loopflow_model::durable::{ProjectId, TaskId, WorkRef};
use loopflow_model::id::WaveId;
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashSet;

#[derive(Debug)]
pub struct WorkAncestry<'a> {
    conn: &'a Connection,
    repo: &'a str,
}

struct WaveRegistration {
    retired: bool,
    parent: Option<WaveId>,
}

impl<'a> WorkAncestry<'a> {
    /// Use the same checkout and SQLite snapshot for the entire reading.
    pub fn new(conn: &'a Connection, repo: &'a str) -> Self {
        Self { conn, repo }
    }

    fn wave(&self, id: &WaveId) -> StoreResult<Option<WaveRegistration>> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT retired_at IS NOT NULL,parent_wave_id FROM waves WHERE id=?1 AND repo=?2",
            )?
            .query_row(params![id, self.repo], |row| {
                Ok(WaveRegistration {
                    retired: row.get(0)?,
                    parent: row.get(1)?,
                })
            })
            .optional()?)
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
            WorkRef::Task(id) => Ok(self.task(id)?.map(|_| work.clone())),
            WorkRef::Project(id) => Ok(self.project_wave(id)?.map(|_| work.clone())),
            WorkRef::Wave(id) => self.resolve_wave(id.clone()),
        }
    }

    fn repository(&self) -> StoreResult<Option<WorkRef>> {
        Ok(repository_id_in(self.conn, self.repo)?.map(WorkRef::Repository))
    }

    /// A removed Wave's notes read as its nearest surviving ancestor's.
    fn resolve_wave(&self, mut next: WaveId) -> StoreResult<Option<WorkRef>> {
        let mut visited = HashSet::new();
        while visited.insert(next.clone()) {
            let Some(wave) = self.wave(&next)? else {
                return Ok(None);
            };
            if !wave.retired {
                return Ok(Some(WorkRef::Wave(next)));
            }
            match wave.parent {
                Some(parent) => next = parent,
                None => return self.repository(),
            }
        }
        Ok(None)
    }

    fn task(&self, id: &TaskId) -> StoreResult<Option<(Option<TaskId>, Option<ProjectId>)>> {
        Ok(self.conn.prepare_cached(
            "SELECT t.parent_task_id,t.project_id FROM tasks t JOIN repository_plans r ON r.id=t.repository_id
             WHERE t.id=?1 AND r.repo=?2",
        )?.query_row(params![id.as_str(), self.repo], |row| {
            Ok((
                row.get::<_, Option<String>>(0)?.map(TaskId::from_raw),
                row.get::<_, Option<String>>(1)?.map(ProjectId::from_raw),
            ))
        }).optional()?)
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
        let mut chain = Vec::new();
        let mut seen = HashSet::new();
        let mut current = self.resolve(selected)?;
        let mut selected_project = None;
        while let Some(work) = current.filter(|work| seen.insert(work.clone())) {
            current = match &work {
                WorkRef::Task(id) => {
                    let (parent, project) = self.task(id)?.unwrap_or_default();
                    selected_project = selected_project.or(project);
                    parent
                        .map(WorkRef::Task)
                        .or_else(|| selected_project.take().map(WorkRef::Project))
                }
                WorkRef::Project(id) => self.project_wave(id)?.map(WorkRef::Wave),
                WorkRef::Wave(id) => self
                    .wave(id)?
                    .and_then(|wave| wave.parent)
                    .map(WorkRef::Wave),
                WorkRef::Repository(_) => None,
            }
            .map(|work| self.resolve(&work))
            .transpose()?
            .flatten();
            chain.push(work);
        }
        if chain
            .last()
            .is_some_and(|work| !matches!(work, WorkRef::Repository(_)))
        {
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
