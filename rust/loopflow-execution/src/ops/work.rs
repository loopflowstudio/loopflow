//! Read Work planning on the answering Machine, without following its Run.

use loopflow_model::contract::WorkDetail;
use loopflow_storage::address::CanonicalRepo;
use loopflow_storage::sqlite::SqliteStore;

pub fn detail(repo: &CanonicalRepo, address: &str) -> anyhow::Result<Option<WorkDetail>> {
    let path = crate::store::database_path_from_env()?;
    Ok(loopflow_storage::sqlite::work_detail::work_detail(
        &path,
        &repo.to_string(),
        address,
    )?)
}

pub fn refresh_local_usage_rollups(store: &SqliteStore) -> anyhow::Result<()> {
    Ok(store.refresh_local_usage_rollups()?)
}
