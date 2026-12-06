//! Read Work planning on the answering Machine, without following its Run.

use loopflow_model::contract::WorkDetail;
use loopflow_storage::address::CanonicalRepo;

pub fn detail(repo: &CanonicalRepo, address: &str) -> anyhow::Result<Option<WorkDetail>> {
    let path = crate::store::database_path_from_env()?;
    Ok(loopflow_storage::sqlite::work_detail::work_detail(
        &path,
        &repo.to_string(),
        address,
    )?)
}
