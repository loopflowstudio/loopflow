//! Saved configuration addresses and nearest-first scope chains.
use super::SqliteStore;
use crate::{StoreError, StoreResult};
use loopflow_model::durable::{DefaultScope, MachineId, ProjectId, RepositoryId};
use loopflow_model::id::{WaveId, WorkId};
use rusqlite::{Connection, OptionalExtension};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeAddress {
    pub scope: DefaultScope,
    pub name: String,
    pub repo: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacementScope {
    pub local_machine: MachineId,
    pub person_id: Option<String>,
    pub chain: Vec<ScopeAddress>,
    pub work_machines: Vec<WorkMachine>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkMachine {
    pub id: WorkId,
    pub repository_id: Option<RepositoryId>,
    pub depth: usize,
    pub value: Option<serde_json::Value>,
}

fn apply_machine_setting(
    machine: &mut Option<serde_json::Value>,
    key: &str,
    json: &str,
) -> StoreResult<()> {
    let value = serde_json::from_str(json)?;
    if let Some(path) = key.strip_prefix("machine.") {
        super::work_records::insert_leaf(machine.get_or_insert_default(), path, value);
    } else {
        *machine = Some(value);
    }
    Ok(())
}

fn work_machines_in(conn: &Connection, id: Option<&str>) -> StoreResult<Vec<WorkMachine>> {
    let id = id.unwrap_or(WorkId::PERSONAL_ROOT_ID);
    let mut query = conn.prepare_cached(&format!(
        "{}, placements AS (
            SELECT l.id, row_number() OVER (ORDER BY l.depth DESC) AS depth,
                   t.short_name, l.repository
            FROM lineage l CROSS JOIN tasks t ON t.id=l.id
         )
         SELECT p.id,p.depth,s.key,s.value_json,CASE WHEN p.id=p.repository THEN p.repository END
         FROM placements p
         LEFT JOIN work_settings s ON s.work_id=p.id AND s.key>='machine' AND s.key<'machine/'
             AND (s.key='machine' OR s.key GLOB 'machine.*')
         WHERE s.value_json IS NOT NULL OR p.short_name IS NOT NULL OR p.repository=p.id OR p.repository IS NULL
         ORDER BY p.depth,s.key",
        crate::work::ancestry::full_lineage("?1"),
    ))?;
    let mut rows = query.query([id])?;
    let mut machines: Vec<WorkMachine> = Vec::new();
    while let Some(row) = rows.next()? {
        let id: WorkId = row.get(0)?;
        if machines.last().is_none_or(|item| item.id != id) {
            machines.push(WorkMachine {
                id,
                depth: row.get::<_, u32>(1)? as usize,
                value: None,
                repository_id: row.get(4)?,
            });
        }
        if let Some(key) = row.get::<_, Option<String>>(2)? {
            let work = machines.last_mut().expect("the declaration has an owner");
            apply_machine_setting(&mut work.value, &key, &row.get::<_, String>(3)?)?;
        }
    }
    Ok(machines)
}

pub(crate) fn address_in(conn: &Connection, scope: &DefaultScope) -> StoreResult<ScopeAddress> {
    let (repo, name) = match scope {
        DefaultScope::Repository(id) => conn.query_row(
            "SELECT repo,'' FROM repository_plans WHERE id=?1",
            [id.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?,
        DefaultScope::Wave(id) => conn.query_row(
            "SELECT repo,name FROM waves WHERE id=?1",
            [id.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?,
    };
    Ok(ScopeAddress {
        scope: scope.clone(),
        name,
        repo,
    })
}

fn scope_in(
    conn: &Connection,
    wave: Option<WaveId>,
    repository: Option<RepositoryId>,
    settings_work: Option<&str>,
) -> StoreResult<PlacementScope> {
    let (local, person_id): (String, Option<String>) = conn.query_row(
        "SELECT id,person_id FROM machines WHERE is_local=1",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let mut chain = Vec::new();
    let work_machines = work_machines_in(
        conn,
        settings_work
            .or(wave.as_ref().map(WaveId::as_str))
            .or(repository.as_ref().map(RepositoryId::as_str)),
    )?;
    if let Some(id) = wave {
        let waves = crate::work::ancestry::wave_lineage(conn, &id)?;
        if waves.is_empty() {
            return Err(StoreError::NotFound);
        }
        chain.extend(waves.into_iter().map(|wave| ScopeAddress {
            scope: DefaultScope::Wave(wave.id),
            name: wave.name,
            repo: wave.repo,
        }));
    }
    if let Some(repository) = repository {
        chain.push(address_in(conn, &DefaultScope::Repository(repository))?);
    }
    Ok(PlacementScope {
        local_machine: MachineId::from_raw(local),
        person_id,
        chain,
        work_machines,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskScope {
    pub repository: RepositoryId,
    pub project: Option<ProjectId>,
    pub placement: PlacementScope,
}

fn new_task_scope_in(
    conn: &Connection,
    repository: &RepositoryId,
    project: Option<&ProjectId>,
    settings_work: Option<&str>,
) -> StoreResult<TaskScope> {
    let wave = project
        .map(|project| {
            conn.query_row(
                "SELECT wave_id FROM projects WHERE id=?1",
                [project],
                |row| row.get(0),
            )
        })
        .transpose()?;
    filing_scope_in(conn, repository, project, wave, settings_work)
}

fn filing_scope_in(
    conn: &Connection,
    repository: &RepositoryId,
    project: Option<&ProjectId>,
    wave: Option<WaveId>,
    settings_work: Option<&str>,
) -> StoreResult<TaskScope> {
    Ok(TaskScope {
        repository: repository.clone(),
        project: project.cloned(),
        placement: scope_in(conn, wave, Some(repository.clone()), settings_work)?,
    })
}

pub(super) fn promotion_scope_in(
    conn: &Connection,
    task: &crate::work::task::NewTask,
    wave: Option<&WaveId>,
) -> StoreResult<TaskScope> {
    let parent = task.parent_task_id.as_ref().map(WorkId::as_str);
    match wave {
        Some(wave) => filing_scope_in(conn, &task.repository_id, None, Some(wave.clone()), parent),
        None => new_task_scope_in(conn, &task.repository_id, task.project_id.as_ref(), parent),
    }
}

pub(crate) fn task_scope_in(conn: &Connection, task: &WorkId) -> StoreResult<TaskScope> {
    let (repository, project): (RepositoryId, Option<ProjectId>) = conn
        .query_row(
            "SELECT repository_id,project_id FROM tasks WHERE id=?1",
            [task.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .ok_or(StoreError::NotFound)?;
    new_task_scope_in(conn, &repository, project.as_ref(), Some(task.as_str()))
}

impl SqliteStore {
    pub fn task_scope(&self, task: &WorkId) -> StoreResult<TaskScope> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        task_scope_in(&snapshot, task)
    }

    pub fn new_task_scope(
        &self,
        repository: &RepositoryId,
        project: Option<&ProjectId>,
    ) -> StoreResult<TaskScope> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        new_task_scope_in(&snapshot, repository, project, None)
    }

    pub fn promotion_scope(
        &self,
        task: &crate::work::task::NewTask,
        wave: Option<&WaveId>,
    ) -> StoreResult<TaskScope> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        promotion_scope_in(&snapshot, task, wave)
    }

    pub fn placement_scope(
        &self,
        wave: Option<&WaveId>,
        repository: Option<&RepositoryId>,
    ) -> StoreResult<PlacementScope> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        let repository = match (wave, repository) {
            (_, Some(repository)) => Some(repository.clone()),
            (Some(wave), None) => snapshot.query_row(
                "SELECT r.id FROM waves w JOIN repository_plans r ON r.repo=w.repo AND r.selected=1 WHERE w.id=?1",
                [wave.as_str()], |row| row.get(0),
            ).optional()?,
            _ => None,
        };
        scope_in(&snapshot, wave.cloned(), repository, None)
    }

    pub fn work_placement_scope(&self, work: &WorkId) -> StoreResult<PlacementScope> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        let (repository, wave) = snapshot
            .prepare_cached(&format!(
                "SELECT repository_id, {} FROM tasks WHERE id=?1",
                crate::work::ancestry::nearest_released_wave("?1"),
            ))?
            .query_row([work], |row| Ok((row.get(0)?, row.get(1)?)))?;
        scope_in(&snapshot, wave, repository, Some(work.as_str()))
    }

    pub fn scope_address(&self, scope: &DefaultScope) -> StoreResult<ScopeAddress> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        address_in(&conn, scope)
    }

    /// Direct declarations only. Inherited defaults belong under their declaring scope.
    pub fn scope_placements(&self) -> StoreResult<Vec<(ScopeAddress, Option<serde_json::Value>)>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut query = conn.prepare_cached(
            "WITH scopes(id,repo,name,wave) AS (
                SELECT id,repo,repo,0 FROM repository_plans WHERE selected=1
                UNION ALL
                SELECT id,repo,slug,1 FROM wave_addresses WHERE retired_at IS NULL
             )
             SELECT p.id,p.repo,p.name,p.wave,s.key,s.value_json FROM scopes p
             LEFT JOIN work_settings s ON s.work_id=p.id AND s.key>='machine' AND s.key<'machine/'
                AND (s.key='machine' OR s.key GLOB 'machine.*') AND s.cleared_at IS NULL
             ORDER BY p.wave,p.id,s.key",
        )?;
        let mut rows = query.query([])?;
        let mut out = Vec::new();
        let mut previous = None;
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            if previous.as_ref() != Some(&id) {
                let scope = if row.get::<_, bool>(3)? {
                    DefaultScope::Wave(row.get(0)?)
                } else {
                    DefaultScope::Repository(row.get(0)?)
                };
                out.push((
                    ScopeAddress {
                        scope,
                        repo: row.get(1)?,
                        name: row.get(2)?,
                    },
                    None,
                ));
                previous = Some(id);
            }
            if let Some(key) = row.get::<_, Option<String>>(4)? {
                let (_, machine) = out.last_mut().expect("the declaration has a scope");
                apply_machine_setting(machine, &key, &row.get::<_, String>(5)?)?;
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::WorkId;

    #[test]
    fn personal_root_has_no_repository_placement() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("store.db")).unwrap();
        let root = WorkId::personal_root();
        let scope = store.work_placement_scope(&root).unwrap();
        assert!(scope.chain.is_empty());
        assert_eq!(scope.work_machines[0].id, root);
        assert_eq!(scope.work_machines[0].repository_id, None);
    }
}
