//! Work planning on the answering Machine, independent of Git and trackers.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use crate::engine::{Error, ErrorCode};
use loopflow_model::comment::TaskComment;
use loopflow_model::contract::{
    CompletionPreview, LandedPr, PrBody, RetainedPageRow, RetainedReviewPage, ReviewPageRow,
    SyncStatus, UnixSeconds, WorkAttendance, WorkDetail, WorkEnding, WorkExecution,
    WorkExecutionStatus, WorkList, WorkReview, WorkSpend,
};
use loopflow_model::durable::{MemoryId, RepositoryId};
use loopflow_model::id::WorkId;
use loopflow_model::plan::PlanField;
use loopflow_storage::execution::{TaskSection, TaskState};
use loopflow_storage::planning_sync::TrackerKind;
use loopflow_storage::sqlite::repositories::RepositoryRegistration;
use loopflow_storage::sqlite::work_memories::{MemoryLookup, MemoryRepository};
use loopflow_storage::sqlite::work_tree::{ListedWork, WorkListQuery, WorkRow};
use loopflow_storage::sqlite::SqliteStore;
use loopflow_storage::work::task::{Task, TaskUpdate};
use loopflow_storage::StoreResult;

pub fn review(
    repo: Option<&Path>,
    checkout: Option<&Path>,
    address: &str,
    limit: Option<u32>,
    after: Option<&WorkId>,
) -> anyhow::Result<Option<WorkReview>> {
    let Some(store) = work_reader()? else {
        return Ok(None);
    };
    let repo = repo.map(Path::to_string_lossy);
    let Some((mut review, workspaces)) =
        store.work_review(repo.as_deref(), checkout, address, limit, after)?
    else {
        return Ok(None);
    };
    let bound: HashSet<_> = workspaces
        .iter()
        .filter(|workspace| workspace.bound)
        .map(|workspace| &workspace.work_id)
        .collect();
    let home = crate::store::lf_home_dir();
    for row in &mut review.landed {
        if bound.contains(&row.work_id) {
            continue;
        }
        let root = super::review_evidence::work_dir(&home, row.work_id.as_str())?;
        row.pages = crate::observe::scratch_pages(&root)?
            .into_iter()
            .map(|page| RetainedPageRow {
                path: page.path,
                title: page.title,
                modified_at: UnixSeconds(page.modified),
            })
            .collect();
        row.pages.sort_by(|a, b| {
            b.modified_at
                .cmp(&a.modified_at)
                .then_with(|| a.path.cmp(&b.path))
        });
    }
    for workspace in workspaces {
        for page in crate::observe::scratch_pages(&workspace.path)? {
            review.pages.push(ReviewPageRow {
                work_id: workspace.work_id.clone(),
                work_title: workspace.title.clone(),
                workspace_id: workspace.workspace_id.clone(),
                workspace_branch: workspace.branch.clone(),
                path: page.path,
                title: page.title,
                modified_at: UnixSeconds(page.modified),
            });
        }
    }
    review.pages.sort_by(|a, b| {
        b.modified_at
            .cmp(&a.modified_at)
            .then_with(|| a.workspace_id.as_str().cmp(b.workspace_id.as_str()))
            .then_with(|| a.path.cmp(&b.path))
    });
    Ok(Some(review))
}

pub fn review_page(work_id: WorkId, path: &str) -> anyhow::Result<RetainedReviewPage> {
    let root = super::review_evidence::work_dir(&crate::store::lf_home_dir(), work_id.as_str())?;
    let (html, modified) =
        crate::observe::retained_page(&root, Path::new(path)).map_err(|error| {
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            {
                return anyhow::Error::from(Error::new(
                    ErrorCode::NotFound,
                    format!("Review page {path} was not found for Work {work_id}"),
                ));
            }
            error
        })?;
    Ok(RetainedReviewPage {
        work_id,
        path: path.to_owned(),
        html,
        modified_at: UnixSeconds(modified.duration_since(std::time::UNIX_EPOCH)?.as_secs() as i64),
    })
}

pub fn review_pr(
    repo: Option<&Path>,
    checkout: Option<&Path>,
    address: &str,
) -> anyhow::Result<Option<LandedPr>> {
    let Some(store) = work_reader()? else {
        return Ok(None);
    };
    let repo = repo.map(Path::to_string_lossy);
    let Some((number, url, mut pr)) = store.landed_pr(repo.as_deref(), checkout, address)? else {
        return Ok(None);
    };
    if matches!(pr.body, PrBody::Empty) {
        if let Err(reason) = super::pr::observe_landed_pr_by_url(&url, number, &mut pr) {
            pr.body = PrBody::Unavailable { reason };
        }
    }
    Ok(Some(pr))
}

pub fn detail(
    repo: Option<&Path>,
    checkout: Option<&Path>,
    address: &str,
) -> anyhow::Result<Option<WorkDetail>> {
    let Some(store) = work_reader()? else {
        return Ok(None);
    };
    let _snapshot = store.read_snapshot()?;
    let repo = repo.map(Path::to_string_lossy);
    let Some(mut detail) = store.work_detail(repo.as_deref(), checkout, address)? else {
        return Ok(None);
    };
    if detail.lineage.iter().any(|work| work.is_repository())
        && (match detail
            .work
            .owner
            .as_ref()
            .and_then(|owner| owner.machine_id.as_ref())
        {
            Some(owner) => *owner == store.saved_local_machine()?.id,
            None => true,
        })
    {
        detail.execution = super::machine_state::observed_execution(&store, &detail.work.id)?;
    }
    Ok(Some(detail))
}

/// Local state printed alongside the Work detail in `lf work show`.
pub fn local_status(
    id: &WorkId,
) -> anyhow::Result<(Option<loopflow_storage::sqlite::Auto>, Option<String>)> {
    let Some(store) = work_reader()? else {
        return Ok((None, None));
    };
    let _snapshot = store.read_snapshot()?;
    let auto = store.task_auto(id)?;
    let Some((_, error)) = store.task_completion_pending(id)? else {
        return Ok((auto, None));
    };
    let pending = super::task::completion_pending_text(
        &store.work_label(id)?,
        store.active_task_pr(id)?.as_ref(),
        error.as_deref(),
    );
    Ok((auto, Some(pending)))
}

fn work_reader() -> anyhow::Result<Option<SqliteStore>> {
    let path = crate::store::database_path_from_env()?;
    Ok(SqliteStore::open_work_reader(
        &path,
        crate::store::token_key::encryption_key,
    )?)
}

pub fn select(
    repo: Option<&Path>,
    checkout: Option<&Path>,
    address: &str,
) -> anyhow::Result<Option<WorkId>> {
    let Some(store) = work_reader()? else {
        return Ok(None);
    };
    let repo = repo.map(Path::to_string_lossy);
    Ok(store.select_work_anywhere(repo.as_deref(), checkout, address)?)
}

pub fn remote_owner(id: &loopflow_model::durable::MachineId) -> anyhow::Result<Option<String>> {
    let Some(store) = work_reader()? else {
        return Ok(None);
    };
    if store.saved_local_machine()?.id == *id {
        return Ok(None);
    }
    Ok(Some(
        crate::store::machines::machine_by_id(&store, id)?
            .and_then(|machine| machine.label)
            .unwrap_or_else(|| id.to_string()),
    ))
}

pub fn spend(
    repo: Option<&Path>,
    checkout: Option<&Path>,
    address: &str,
) -> anyhow::Result<Option<WorkSpend>> {
    let path = crate::store::database_path_from_env()?;
    Ok(loopflow_storage::sqlite::work_detail::work_spend(
        &path,
        &repo.map(Path::to_string_lossy).unwrap_or_default(),
        checkout,
        address,
    )?)
}

pub fn repository_usage_series(
    as_of: loopflow_model::contract::UnixSeconds,
) -> anyhow::Result<loopflow_model::contract::RepositoryUsageSeries> {
    let path = crate::store::database_path_from_env()?;
    Ok(loopflow_storage::sqlite::usage_rollups::repository_usage_series(&path, as_of)?)
}

pub fn usage_report(
    scope: Option<&WorkId>,
    from: time::Date,
    before: time::Date,
) -> anyhow::Result<loopflow_model::contract::UsageReport> {
    let path = crate::store::database_path_from_env()?;
    if !path.try_exists()? {
        return Ok(loopflow_model::contract::UsageReport::empty());
    }
    Ok(loopflow_storage::sqlite::usage_rollups::usage_report(
        &path, scope, from, before,
    )?)
}

fn open_existing_validated() -> anyhow::Result<Option<SqliteStore>> {
    let path = crate::store::database_path_from_env()?;
    if !path.try_exists()? {
        return Ok(None);
    }
    Ok(Some(crate::store::opening::open_read_only_validated(
        &path,
    )?))
}

pub fn completion_preview(
    work_ids: &[WorkId],
    ending: WorkEnding,
) -> anyhow::Result<CompletionPreview> {
    match open_existing_validated()? {
        Some(store) => Ok(store.completion_preview(work_ids, ending)?),
        None => Ok(CompletionPreview {
            parents: Vec::new(),
            descendants: Vec::new(),
            all_merged: false,
            open_grandchildren: false,
        }),
    }
}

pub fn tree(
    root: Option<&WorkId>,
    depth: Option<u32>,
    include_ended: bool,
) -> anyhow::Result<WorkList> {
    tree_in(
        open_existing_validated()?.as_ref(),
        root,
        depth,
        include_ended,
    )
}

pub fn tree_in(
    store: Option<&SqliteStore>,
    root: Option<&WorkId>,
    depth: Option<u32>,
    include_ended: bool,
) -> anyhow::Result<WorkList> {
    match store {
        Some(store) => Ok(store.planning_tree(root, depth, include_ended)?),
        None => Ok(WorkList {
            works: Vec::new(),
            revisions: Default::default(),
        }),
    }
}

pub const INVENTORY_STATES: [&str; 7] = [
    WorkExecutionStatus::Waiting.label(),
    WorkExecutionStatus::Working.label(),
    WorkExecutionStatus::Stopped.label(),
    WorkExecutionStatus::Idle.label(),
    TaskState::Unstarted.label(),
    TaskState::Done.label(),
    TaskState::Abandoned.label(),
];

#[derive(Debug)]
pub struct InventoryRow {
    pub planning: ListedWork,
    pub execution: Option<WorkExecution>,
    pub lifecycle: Option<&'static str>,
    pub word: Option<&'static str>,
    pub section: TaskSection,
    pub moving: Option<String>,
}

pub fn inventory(repo: &str, query: &WorkListQuery<'_>) -> anyhow::Result<Vec<InventoryRow>> {
    let Some(store) = open_existing_validated()? else {
        return Ok(Vec::new());
    };
    let _snapshot = store.read_snapshot()?;
    inventory_in(&store, repo, query)
}

/// The repository plan and only this Machine's currently observed execution.
/// The subscriber already holds the snapshot across the two reads.
pub fn inventory_in(
    store: &SqliteStore,
    repo: &str,
    query: &WorkListQuery<'_>,
) -> anyhow::Result<Vec<InventoryRow>> {
    let rows = store.work_list(repo, query)?;
    let mut states = if query.closed || rows.is_empty() {
        HashMap::new()
    } else {
        super::machine_state::activity(store)?
            .works
            .into_iter()
            .map(|state| (state.work_id.clone(), state))
            .collect()
    };
    let names = if rows.iter().any(|row| row.runs_on.is_some()) {
        crate::store::ownership::machine_names(store)?
    } else {
        HashMap::new()
    };
    let mut inventory = Vec::with_capacity(rows.len());
    for mut planning in rows {
        let execution = states.remove(&planning.work.id);
        let remote = planning.runs_on.is_some();
        let local = if planning.held {
            Some((WorkExecutionStatus::Stopped, false))
        } else {
            execution
                .as_ref()
                .filter(|state| {
                    !state.workspaces.is_empty()
                        || !state.sessions.is_empty()
                        || state.primary_run.is_some()
                        || !state.checkpoints.is_empty()
                })
                .map(|state| (state.status, state.failed))
        };
        let (lifecycle, word) = match (planning.closed, remote, local) {
            (Some(TaskState::Done), _, _) => (Some(TaskState::Done.label()), Some("Done")),
            (Some(TaskState::Abandoned), _, _) => {
                (Some(TaskState::Abandoned.label()), Some("Abandoned"))
            }
            (_, true, _) => (None, None),
            (_, _, Some((status, failed))) => (Some(status.label()), status.word(failed)),
            _ => (Some(TaskState::Unstarted.label()), Some("Unstarted")),
        };
        if query.state.is_some_and(|state| lifecycle != Some(state)) {
            continue;
        }
        let section = match TaskSection::of(
            planning.closed.unwrap_or(if local.is_some() {
                TaskState::Idle
            } else {
                TaskState::Unstarted
            }),
            planning.owner.is_some(),
            remote,
            planning.held,
        ) {
            TaskSection::Backlog if planning.work.short_name.is_some() => TaskSection::Area,
            section => section,
        };
        let moving = if let Some(runs_on) = &mut planning.runs_on {
            if let Some(label) = runs_on.machine.id.as_ref().and_then(|id| names.get(id)) {
                runs_on.machine.label = Some(label.clone());
            }
            super::task_ownership::move_line(store, &planning.work.id)?
        } else {
            None
        };
        inventory.push(InventoryRow {
            planning,
            execution,
            lifecycle,
            word,
            section,
            moving,
        });
    }
    Ok(inventory)
}

pub fn sync_status() -> anyhow::Result<SyncStatus> {
    match open_existing_validated()? {
        Some(store) => Ok(store.sync_status()?),
        None => Ok(SyncStatus {
            channels: Vec::new(),
        }),
    }
}

pub fn create(store: &SqliteStore, fields: &[PlanField]) -> StoreResult<WorkRow> {
    store.save_work(&WorkId::new(), fields, None)
}

pub fn update(
    store: &SqliteStore,
    id: &WorkId,
    fields: &[PlanField],
    tracker: Option<TrackerKind>,
    rank: Option<u32>,
) -> StoreResult<WorkRow> {
    store.update_work(id, fields, tracker, rank)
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

/// Set whether a person here attends `id`, once per `key`.
pub fn set_attended(
    store: &SqliteStore,
    id: &WorkId,
    attended: bool,
    key: Option<&str>,
) -> anyhow::Result<WorkAttendance> {
    if !store.set_work_attended(id, attended, key)? {
        return Err(Error::new(
            ErrorCode::Invalid,
            "this idempotency_key already names a different change",
        )
        .into());
    }
    Ok(WorkAttendance {
        machine_id: store.saved_local_machine()?.id,
        execution: super::machine_state::execution(store, id)?,
    })
}

pub fn edit_task(
    store: &SqliteStore,
    id: &WorkId,
    revision: u64,
    patch: &TaskUpdate,
) -> StoreResult<Task> {
    store.edit_task(id, revision, patch)
}

pub(super) fn append_comment(
    store: &SqliteStore,
    id: &WorkId,
    comment: &TaskComment,
    request: Option<&loopflow_storage::sqlite::steer_receipts::SteerRequest>,
    fallback: Option<&loopflow_model::durable::MachineRef>,
) -> StoreResult<Option<loopflow_model::id::SteerId>> {
    store.append_comment(id, comment, request, fallback)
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

pub fn add_memory(
    store: &SqliteStore,
    owner: &WorkId,
    text: &str,
    source: &str,
) -> StoreResult<MemoryId> {
    store.add_memory(owner, text, source)
}

pub fn add_repository_memory(
    store: &SqliteStore,
    repository: MemoryRepository<'_>,
    owner: &WorkId,
    text: &str,
    source: &str,
) -> StoreResult<MemoryId> {
    store.add_memory_in(Some(repository), owner, text, source)
}

pub fn edit_memory(store: &SqliteStore, id: MemoryLookup<'_>, text: &str) -> StoreResult<MemoryId> {
    store.edit_memory(id, text)
}

pub fn retire_memory(store: &SqliteStore, id: MemoryLookup<'_>) -> StoreResult<MemoryId> {
    store.retire_memory(id)
}

pub fn promote_memory(
    store: &SqliteStore,
    id: MemoryLookup<'_>,
    destination: Option<&WorkId>,
) -> StoreResult<MemoryId> {
    store.promote_memory(id, destination)
}

pub fn refresh_local_usage_rollups(store: &SqliteStore) -> anyhow::Result<()> {
    Ok(store.refresh_local_usage_rollups()?)
}

pub fn edit_settings<'a, T>(
    store: &SqliteStore,
    id: &WorkId,
    clear: impl IntoIterator<Item = &'a str>,
    edit: impl FnOnce(&mut BTreeMap<String, serde_json::Value>) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    Ok(store.edit_work_settings(id, clear, |values| {
        edit(values).map_err(|error| crate::store::StoreError::InvalidData(error.to_string()))
    })?)
}
