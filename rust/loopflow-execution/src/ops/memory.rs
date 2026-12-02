use std::path::Path;

use anyhow::Result;
use loopflow_model::durable::{MemoryOwner, WorkRef};
use loopflow_storage::sqlite::work_memories::MemoryList;

use crate::store::{children::resolve_task_id, SharedStore};

pub async fn select_owner(
    store: &SharedStore,
    cwd: &Path,
    task: Option<&str>,
    wave: Option<&str>,
    repository: bool,
) -> Result<MemoryOwner> {
    let repo = crate::repository::discover(cwd)?.to_string();
    if let Some(task) = task {
        let id = resolve_task_id(&store.sqlite, task, Some(&repo))?
            .ok_or_else(|| anyhow::anyhow!("Task {task} is not registered"))?;
        return Ok(MemoryOwner::Task(id));
    }
    if let Some(wave) = wave {
        let binding = super::resolve_work_binding(store, cwd, &format!("wave:{wave}")).await?;
        if let WorkRef::Wave(id) = binding.work {
            return Ok(MemoryOwner::Wave(id));
        }
    }
    if !repository {
        if let Some(selected) = super::run::select_execution_work(store, cwd).await? {
            if let Some(task) = selected.task {
                return Ok(MemoryOwner::Task(task.id));
            }
            if let Some(wave) = selected.wave {
                return Ok(MemoryOwner::Wave(wave.id().clone()));
            }
        }
        if let Some(wave) = crate::work::wave::context::resolve_ambient_wave_name() {
            let locator = crate::work::wave::discover(cwd, &wave)?;
            if let Some(wave) = store.sqlite.get_wave_at(&locator)? {
                return Ok(MemoryOwner::Wave(wave.id().clone()));
            }
        }
    }
    Ok(MemoryOwner::Repository)
}

pub fn source() -> String {
    std::env::var(crate::steer::STEER_SESSION_ENV)
        .map(|session| format!("session:{session}"))
        .unwrap_or_else(|_| "cli".into())
}

/// Read using a launch's saved identity, without opening a store for writing.
pub fn for_context(cwd: &Path, task: Option<&str>, wave: Option<&str>) -> Result<MemoryList> {
    let Some(store) = crate::store::read_existing_registry()? else {
        return Ok(MemoryList::empty());
    };
    let Some(_) = crate::repo::discover_repo_root(cwd)? else {
        return Ok(MemoryList::empty());
    };
    let repo = crate::repository::discover(cwd)?.to_string();
    let owner = if let Some(id) = task
        .map(|task| resolve_task_id(&store.sqlite, task, Some(&repo)))
        .transpose()?
        .flatten()
    {
        MemoryOwner::Task(id)
    } else if let Some(wave) = wave {
        let locator = crate::work::wave::discover(cwd, wave)?;
        store
            .sqlite
            .get_wave_at(&locator)?
            .map(|wave| MemoryOwner::Wave(wave.id().clone()))
            .unwrap_or(MemoryOwner::Repository)
    } else {
        MemoryOwner::Repository
    };
    Ok(store.sqlite.context_memory(&repo, &owner)?)
}
