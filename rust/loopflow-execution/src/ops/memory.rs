use std::path::Path;

use anyhow::Result;
use loopflow_model::durable::MemoryOwner;
use loopflow_model::id::LfSessionId;

use crate::store::{children::resolve_task_id, SharedStore, Store};

/// The calling Session's memory owner when the command runs in its checkout.
pub fn session_owner(
    store: &Store,
    cwd: &Path,
    caller: Option<&LfSessionId>,
) -> Result<Option<MemoryOwner>> {
    let Some(session) = caller else {
        return Ok(None);
    };
    let Some((session_cwd, owner)) = store.sqlite.session_work(session.as_str())? else {
        return Ok(None);
    };
    // Compare worktree roots, since commands can run below the launch directory.
    let same_checkout = crate::git::worktree_root(&session_cwd)
        .is_ok_and(|root| crate::git::worktree_root(cwd).is_ok_and(|checkout| checkout == root));
    Ok(same_checkout.then_some(owner))
}

pub async fn select_owner(
    store: &SharedStore,
    cwd: &Path,
    repo: &str,
    task: Option<&str>,
    wave: Option<&str>,
    caller: Option<&LfSessionId>,
) -> Result<MemoryOwner> {
    if let Some(task) = task {
        let id = resolve_task_id(&store.sqlite, task, Some(repo))?
            .ok_or_else(|| anyhow::anyhow!("Task {task} is not registered"))?;
        return Ok(MemoryOwner::Task(id));
    }
    if let Some(wave) = wave {
        let wave = super::run::resolve_wave(store, cwd, wave.trim()).await?;
        return Ok(MemoryOwner::Wave(wave.id().clone()));
    }
    if let Some(owner) = session_owner(store, cwd, caller)? {
        return Ok(owner);
    }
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
    Ok(MemoryOwner::Repository)
}

pub fn source() -> String {
    crate::journal::caller_session_id()
        .map(|session| format!("session:{session}"))
        .unwrap_or_else(|| "cli".into())
}
