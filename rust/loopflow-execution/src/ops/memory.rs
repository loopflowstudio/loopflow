use std::path::Path;

use anyhow::Result;
use loopflow_model::durable::{RepositoryId, WorkRef};
use loopflow_storage::sqlite::work_memories::MemoryEntry;

use crate::store::{children::resolve_task_id, SharedStore};

pub async fn select_owner(
    store: &SharedStore,
    cwd: &Path,
    repo: &str,
    repository: RepositoryId,
    task: Option<&str>,
    wave: Option<&str>,
) -> Result<WorkRef> {
    if let Some(task) = task {
        let id = resolve_task_id(&store.sqlite, task, Some(repo))?
            .ok_or_else(|| anyhow::anyhow!("Task {task} is not registered"))?;
        return Ok(WorkRef::Task(id));
    }
    if let Some(wave) = wave {
        let wave = super::run::resolve_wave(store, cwd, wave.trim()).await?;
        return Ok(WorkRef::Wave(wave.id().clone()));
    }
    if let Some(selected) = super::run::select_execution_work(store, cwd).await? {
        if let Some(task) = selected.task {
            return Ok(WorkRef::Task(task.id));
        }
        if let Some(wave) = selected.wave {
            return Ok(WorkRef::Wave(wave.id().clone()));
        }
    }
    if let Some(wave) = crate::work::wave::context::resolve_ambient_wave_name() {
        let locator = crate::work::wave::discover(cwd, &wave)?;
        if let Some(wave) = store.sqlite.get_wave_at(&locator)? {
            return Ok(WorkRef::Wave(wave.id().clone()));
        }
    }
    Ok(WorkRef::Repository(repository))
}

pub fn source() -> String {
    std::env::var(crate::steer::STEER_SESSION_ENV)
        .map(|session| format!("session:{session}"))
        .unwrap_or_else(|_| "cli".into())
}

/// Read using a launch's saved identity, without opening a store for writing.
pub fn for_context(cwd: &Path, task: Option<&str>, wave: Option<&str>) -> Result<Vec<MemoryEntry>> {
    let Some(store) = crate::store::read_existing_registry()? else {
        return Ok(Vec::new());
    };
    let Some(_) = crate::repo::discover_repo_root(cwd)? else {
        return Ok(Vec::new());
    };
    let repo = crate::repository::discover(cwd)?.to_string();
    let Some(repository) = store.sqlite.repository_id(&repo)? else {
        return Ok(Vec::new());
    };
    let repository = WorkRef::Repository(repository);
    let owner = if let Some(id) = task
        .map(|task| resolve_task_id(&store.sqlite, task, Some(&repo)))
        .transpose()?
        .flatten()
    {
        WorkRef::Task(id)
    } else if let Some(wave) = wave {
        let locator = crate::work::wave::discover(cwd, wave)?;
        store
            .sqlite
            .get_wave_at(&locator)?
            .map(|wave| WorkRef::Wave(wave.id().clone()))
            .unwrap_or(repository)
    } else {
        repository
    };
    Ok(store.sqlite.context_memory(&repo, &owner)?)
}
