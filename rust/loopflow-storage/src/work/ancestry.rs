//! Resolve portable Work owners and walk the selected Work's ancestors.

use crate::StoreResult;
use loopflow_model::durable::{MemoryOwner, TaskId};
use loopflow_model::id::WaveId;
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashSet;

pub(crate) struct WorkAncestry<'a> {
    conn: &'a Connection,
    repo: &'a str,
}

struct WaveRegistration {
    name: String,
    retired: bool,
    destination: Option<WaveId>,
    parent: Option<WaveId>,
}

impl<'a> WorkAncestry<'a> {
    pub(crate) fn new(conn: &'a Connection, repo: &'a str) -> Self {
        Self { conn, repo }
    }

    fn wave(&self, id: &WaveId) -> StoreResult<Option<WaveRegistration>> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT retired_at IS NOT NULL,retired_into,parent_wave_id,name
             FROM waves WHERE id=?1 AND repo=?2",
            )?
            .query_row(params![id, self.repo], |row| {
                Ok(WaveRegistration {
                    retired: row.get(0)?,
                    destination: row.get(1)?,
                    parent: row.get(2)?,
                    name: row.get(3)?,
                })
            })
            .optional()?)
    }

    pub(crate) fn wave_address(&self, id: &WaveId) -> StoreResult<Option<String>> {
        let mut parts = Vec::new();
        let mut seen = HashSet::new();
        let mut current = id.clone();
        while seen.insert(current.clone()) {
            let Some(wave) = self.wave(&current)? else {
                return Ok(None);
            };
            parts.push(wave.name);
            let Some(parent) = wave.parent else {
                parts.reverse();
                return Ok(Some(parts.join("/")));
            };
            current = parent;
        }
        Ok(None)
    }

    pub(crate) fn resolve(&self, owner: &MemoryOwner) -> StoreResult<Option<MemoryOwner>> {
        match owner {
            MemoryOwner::Repository => Ok(Some(MemoryOwner::Repository)),
            MemoryOwner::Task(id) => {
                if self.task(id)?.is_some() {
                    return Ok(Some(owner.clone()));
                }
                let task = self
                    .conn
                    .prepare_cached(
                        "SELECT t.id FROM task_issue_links link
                     JOIN tasks t ON t.external_issue_id=link.issue_id
                     JOIN repository_plans r ON r.id=t.repository_id AND r.repo=link.repo
                     JOIN task_issue_links bound ON bound.id=t.id AND bound.tracker=link.tracker
                     WHERE link.id=?1 AND link.repo=?2",
                    )?
                    .query_row(params![id.as_str(), self.repo], |row| {
                        row.get::<_, String>(0)
                    })
                    .optional()?;
                Ok(task.map(|id| MemoryOwner::Task(TaskId::from_raw(id))))
            }
            MemoryOwner::Wave(id) => self.resolve_wave(id.clone()),
        }
    }

    fn resolve_wave(&self, mut next: WaveId) -> StoreResult<Option<MemoryOwner>> {
        let mut visited = HashSet::new();
        while visited.insert(next.clone()) {
            let Some(wave) = self.wave(&next)? else {
                return Ok(None);
            };
            if !wave.retired {
                return Ok(Some(MemoryOwner::Wave(next)));
            }
            match wave.destination {
                Some(parent) => next = parent,
                None => return Ok(Some(MemoryOwner::Repository)),
            }
        }
        Ok(None)
    }

    fn task(&self, id: &TaskId) -> StoreResult<Option<(Option<TaskId>, Option<WaveId>)>> {
        Ok(self.conn.prepare_cached(
            "SELECT t.parent_task_id,p.wave_id FROM tasks t JOIN repository_plans r ON r.id=t.repository_id
             LEFT JOIN projects p ON p.id=t.project_id WHERE t.id=?1 AND r.repo=?2",
        )?.query_row(params![id.as_str(), self.repo], |row| {
            Ok((row.get::<_, Option<String>>(0)?.map(TaskId::from_raw), row.get(1)?))
        }).optional()?)
    }

    pub(crate) fn ancestors(&self, selected: &MemoryOwner) -> StoreResult<Vec<MemoryOwner>> {
        let mut chain = Vec::new();
        let mut seen = HashSet::new();
        let mut current = self.resolve(selected)?;
        let mut selected_wave = None;
        while let Some(owner) = current.filter(|owner| seen.insert(owner.clone())) {
            current = self.next(&owner, &mut selected_wave)?;
            chain.push(owner);
        }
        if !seen.contains(&MemoryOwner::Repository) {
            chain.push(MemoryOwner::Repository);
        }
        Ok(chain)
    }

    pub(crate) fn parent(&self, owner: &MemoryOwner) -> StoreResult<Option<MemoryOwner>> {
        if *owner == MemoryOwner::Repository {
            return Ok(None);
        }
        let parent = self
            .next(owner, &mut None)?
            .filter(|parent| parent != owner);
        Ok(Some(parent.unwrap_or(MemoryOwner::Repository)))
    }

    fn next(
        &self,
        owner: &MemoryOwner,
        selected_wave: &mut Option<WaveId>,
    ) -> StoreResult<Option<MemoryOwner>> {
        let next = match owner {
            MemoryOwner::Task(id) => {
                let (parent, wave) = self.task(id)?.unwrap_or((None, None));
                if selected_wave.is_none() {
                    *selected_wave = wave;
                }
                parent
                    .map(MemoryOwner::Task)
                    .or_else(|| selected_wave.take().map(MemoryOwner::Wave))
            }
            MemoryOwner::Wave(id) => self
                .wave(id)?
                .and_then(|wave| wave.parent)
                .map(MemoryOwner::Wave),
            MemoryOwner::Repository => None,
        };
        match next {
            Some(next) => self.resolve(&next),
            None => Ok(None),
        }
    }

    pub(crate) fn source_owners(&self, owner: &MemoryOwner) -> StoreResult<Vec<MemoryOwner>> {
        let mut result = vec![owner.clone()];
        match owner {
            MemoryOwner::Task(task) => {
                let mut query = self.conn.prepare_cached(
                    "SELECT other.id FROM task_issue_links link
                     JOIN tasks task ON task.id=link.id AND task.external_issue_id=link.issue_id
                     JOIN task_issue_links other ON other.repo=link.repo AND other.tracker=link.tracker
                         AND other.issue_id=link.issue_id AND other.id<>link.id
                     LEFT JOIN tasks held ON held.id=other.id
                     LEFT JOIN repository_plans r ON r.id=held.repository_id AND r.repo=link.repo
                     WHERE link.id=?1 AND link.repo=?2 AND r.id IS NULL",
                )?;
                let rows = query.query_map(params![task.as_str(), self.repo], |row| {
                    row.get::<_, String>(0)
                })?;
                for id in rows {
                    result.push(MemoryOwner::Task(TaskId::from_raw(id?)));
                }
            }
            MemoryOwner::Repository | MemoryOwner::Wave(_) => {
                let destination = match owner {
                    MemoryOwner::Wave(id) => Some(id.as_str()),
                    _ => None,
                };
                let mut query = self.conn.prepare_cached(
                    "WITH RECURSIVE arrivals(id) AS (
                        SELECT id FROM waves WHERE repo=?1 AND retired_into IS ?2 AND retired_at IS NOT NULL
                        UNION
                        SELECT w.id FROM waves w JOIN arrivals a ON w.retired_into=a.id
                        WHERE w.repo=?1 AND w.retired_at IS NOT NULL
                    ) SELECT id FROM arrivals",
                )?;
                let rows = query.query_map(params![self.repo, destination], |row| {
                    row.get::<_, WaveId>(0)
                })?;
                for id in rows {
                    result.push(MemoryOwner::Wave(id?));
                }
            }
        }
        Ok(result)
    }

    pub(crate) fn unresolved_reason(owner: &MemoryOwner) -> String {
        match owner {
            MemoryOwner::Wave(id) => format!("Wave {id} awaits registration"),
            MemoryOwner::Task(id) => format!("Task {id} awaits its issue link or local issue"),
            MemoryOwner::Repository => String::new(),
        }
    }
}
