use std::path::Path;

use anyhow::Result;
use loopflow_model::durable::RepositoryId;
use loopflow_model::id::WorkId;

use crate::engine::{Error, ErrorCode};
use crate::store::SharedStore;

pub async fn select_owner(
    store: &SharedStore,
    cwd: &Path,
    repo: &str,
    repository: RepositoryId,
    task: Option<&str>,
    wave: Option<&str>,
) -> Result<WorkId> {
    if let Some(address) = task.or(wave) {
        return store
            .sqlite
            .work_at(repo, address)?
            .map(|work| work.id)
            .ok_or_else(|| {
                Error::new(
                    ErrorCode::NotFound,
                    format!("Work {address:?} is not registered"),
                )
                .into()
            });
    }
    if let Some(selected) = super::run::select_execution_work(store, cwd).await? {
        if let Some(task) = selected.task {
            return Ok(WorkId::parse(task.id.as_str())?);
        }
        if let Some(wave) = selected.wave {
            return Ok(WorkId::parse(wave.id().as_str())?);
        }
    }
    if let Some(wave) = crate::work::wave::context::resolve_ambient_wave_name() {
        let locator = crate::work::wave::discover(cwd, &wave)?;
        if let Some(wave) = store.sqlite.get_wave_at(&locator)? {
            return Ok(WorkId::parse(wave.id().as_str())?);
        }
    }
    Ok(WorkId::parse(repository.as_str())?)
}

pub fn source() -> String {
    std::env::var(crate::steer::STEER_SESSION_ENV)
        .map(|session| format!("session:{session}"))
        .unwrap_or_else(|_| "cli".into())
}
