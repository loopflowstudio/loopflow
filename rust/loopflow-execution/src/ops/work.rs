//! Work planning on the answering Machine, independent of Git and trackers.

use std::path::Path;

use loopflow_model::comment::TaskComment;
use loopflow_model::contract::{SyncStatus, WorkDetail, WorkList};
use loopflow_model::durable::{MemoryId, RepositoryId, TaskId};
use loopflow_model::id::WorkId;
use loopflow_model::plan::PlanField;
use loopflow_storage::planning_sync::TrackerKind;
use loopflow_storage::sqlite::children::WorkRetirement;
use loopflow_storage::sqlite::repositories::RepositoryRegistration;
use loopflow_storage::sqlite::work_tree::WorkRow;
use loopflow_storage::sqlite::SqliteStore;
use loopflow_storage::work::task::{Task, TaskUpdate};
use loopflow_storage::StoreResult;

pub fn detail(repo: Option<&Path>, address: &str) -> anyhow::Result<Option<WorkDetail>> {
    let path = crate::store::database_path_from_env()?;
    Ok(loopflow_storage::sqlite::work_detail::work_detail(
        &path,
        &repo.map(Path::to_string_lossy).unwrap_or_default(),
        address,
    )?)
}

pub fn list() -> anyhow::Result<WorkList> {
    match crate::store::read_existing_registry()? {
        Some(store) => Ok(store.sqlite.planning_tree()?),
        None => Ok(WorkList {
            works: Vec::new(),
            revisions: Default::default(),
        }),
    }
}

pub fn sync_status() -> anyhow::Result<SyncStatus> {
    match crate::store::read_existing_registry()? {
        Some(store) => Ok(store.sqlite.sync_status()?),
        None => Ok(SyncStatus {
            channels: Vec::new(),
        }),
    }
}

pub fn create(store: &SqliteStore, channel: &str, fields: &[PlanField]) -> StoreResult<WorkRow> {
    store.save_work(channel, &WorkId::new(), fields, None)
}

pub fn update(
    store: &SqliteStore,
    channel: &str,
    id: &WorkId,
    fields: &[PlanField],
    tracker: Option<TrackerKind>,
    rank: Option<u32>,
) -> StoreResult<WorkRow> {
    store.update_work(channel, id, fields, tracker, rank)
}

pub fn register_repository(
    store: &SqliteStore,
    repo: &str,
    registration: &RepositoryRegistration,
    id: &RepositoryId,
    bind: bool,
    remote: Option<&str>,
) -> StoreResult<bool> {
    store.register_repository(repo, registration, id, bind, remote)
}

pub fn pin(store: &SqliteStore, id: &WorkId, pinned: bool) -> StoreResult<()> {
    store.set_work_pin(id, pinned)
}

pub fn retire(store: &SqliteStore, id: &WorkId, reason: &str) -> StoreResult<WorkRetirement> {
    store.retire_work(id, reason)
}

pub fn edit_task(
    store: &SqliteStore,
    id: &TaskId,
    revision: u64,
    patch: &TaskUpdate,
) -> StoreResult<Task> {
    store.edit_task(id, revision, patch)
}

pub fn append_comment(store: &SqliteStore, id: &TaskId, comment: &TaskComment) -> StoreResult<()> {
    store.append_task_comment(id, comment)
}

pub(super) fn link_project(
    store: &SqliteStore,
    work: &WorkId,
    project: &loopflow_storage::planning::TrackerProject,
    observed_at: i64,
    tracker: TrackerKind,
    existing: bool,
) -> StoreResult<()> {
    loopflow_storage::sqlite::linear_events::link_work_project(
        store,
        work,
        project,
        observed_at,
        tracker,
        existing,
    )
}

pub(super) fn unlink_project(
    store: &SqliteStore,
    work: &WorkId,
    tracker: TrackerKind,
) -> StoreResult<()> {
    loopflow_storage::sqlite::linear_events::unlink_work_project(store, work, tracker)
}

#[derive(Debug)]
pub enum MemoryEdit<'a> {
    Add {
        owner: &'a WorkId,
        text: &'a str,
        source: &'a str,
    },
    Edit {
        id: &'a str,
        text: &'a str,
    },
    Retire {
        id: &'a str,
    },
    Promote {
        id: &'a str,
        destination: Option<&'a WorkId>,
    },
}

pub fn edit_memory(
    store: &SqliteStore,
    channel: &str,
    edit: MemoryEdit<'_>,
) -> StoreResult<MemoryId> {
    match edit {
        MemoryEdit::Add {
            owner,
            text,
            source,
        } => store.add_memory(channel, owner, text, source),
        MemoryEdit::Edit { id, text } => store.edit_memory(channel, id, text),
        MemoryEdit::Retire { id } => store.retire_memory(channel, id),
        MemoryEdit::Promote { id, destination } => store.promote_memory(channel, id, destination),
    }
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
    let result = edit_settings_on(&store, &channel, &id, clear, edit)?;
    Ok((id, result))
}

pub fn edit_settings_on<T>(
    store: &SqliteStore,
    channel: &str,
    id: &WorkId,
    clear: Option<&str>,
    edit: impl FnOnce(&mut std::collections::BTreeMap<String, serde_json::Value>) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    Ok(store.edit_work_settings(channel, id, clear, |values| {
        edit(values).map_err(|error| crate::store::StoreError::InvalidData(error.to_string()))
    })?)
}
