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
    retired: bool,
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

    pub(crate) fn resolve(&self, owner: &MemoryOwner) -> StoreResult<Option<MemoryOwner>> {
        match owner {
            MemoryOwner::Repository => Ok(Some(MemoryOwner::Repository)),
            // Tracker-imported Tasks share their ID on every Machine.
            MemoryOwner::Task(id) => Ok(self.task(id)?.map(|_| owner.clone())),
            MemoryOwner::Wave(id) => self.resolve_wave(id.clone()),
        }
    }

    /// A removed Wave's notes read as its nearest surviving ancestor's.
    fn resolve_wave(&self, mut next: WaveId) -> StoreResult<Option<MemoryOwner>> {
        let mut visited = HashSet::new();
        while visited.insert(next.clone()) {
            let Some(wave) = self.wave(&next)? else {
                return Ok(None);
            };
            if !wave.retired {
                return Ok(Some(MemoryOwner::Wave(next)));
            }
            match wave.parent {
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
            current = match &owner {
                MemoryOwner::Task(id) => {
                    let (parent, wave) = self.task(id)?.unwrap_or((None, None));
                    selected_wave = selected_wave.or(wave);
                    parent
                        .map(MemoryOwner::Task)
                        .or_else(|| selected_wave.take().map(MemoryOwner::Wave))
                }
                MemoryOwner::Wave(id) => self
                    .wave(id)?
                    .and_then(|wave| wave.parent)
                    .map(MemoryOwner::Wave),
                MemoryOwner::Repository => None,
            }
            .map(|owner| self.resolve(&owner))
            .transpose()?
            .flatten();
            chain.push(owner);
        }
        if !seen.contains(&MemoryOwner::Repository) {
            chain.push(MemoryOwner::Repository);
        }
        Ok(chain)
    }

    /// The stored owners whose notes read as `owner`'s: itself and, for a
    /// Wave or the repository, every removed Wave beneath it.
    pub(crate) fn source_owners(&self, owner: &MemoryOwner) -> StoreResult<Vec<MemoryOwner>> {
        let mut result = vec![owner.clone()];
        let parent = match owner {
            MemoryOwner::Task(_) => return Ok(result),
            MemoryOwner::Wave(id) => Some(id.as_str()),
            MemoryOwner::Repository => None,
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
            result.push(MemoryOwner::Wave(id?));
        }
        Ok(result)
    }
}
