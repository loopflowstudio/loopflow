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

pub(crate) fn edit_settings<T>(
    clear: Option<&str>,
    owner: impl FnOnce(&SqliteStore) -> anyhow::Result<(String, loopflow_model::id::WorkId)>,
    edit: impl FnOnce(&mut std::collections::BTreeMap<String, serde_json::Value>) -> anyhow::Result<T>,
) -> anyhow::Result<(loopflow_model::id::WorkId, T)> {
    let store = crate::store::open_sqlite(&crate::store::lf_home_dir().join("loopflow.db"))?;
    let (channel, id) = owner(&store)?;
    let result = store.edit_work_settings(&channel, &id, clear, |values| {
        edit(values).map_err(|error| crate::store::StoreError::InvalidData(error.to_string()))
    })?;
    Ok((id, result))
}
