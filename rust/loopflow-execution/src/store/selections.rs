//! Conversation activity shared by roadmap rows in a repository.
use crate::store::session_projection::Reading;
use crate::store::StoreResult;
use loopflow_model::durable::RepositoryId;
use loopflow_storage::sqlite::selections::TaskActivity;
use loopflow_storage::sqlite::SqliteStore;

pub fn task_activity(store: &SqliteStore, repository: &RepositoryId) -> StoreResult<TaskActivity> {
    loop {
        let reading = Reading::acquire(store, loopflow_storage::rows::now_unix(), None)?;
        if let Some(activity) =
            store.projected_task_activity(repository, &reading.inputs, &reading.values)?
        {
            return Ok(activity);
        }
    }
}
