pub mod adoption;
pub mod limit_recovery;
pub use adoption::TaskAdoptionOptions;
pub mod remote;
pub use remote::TASK_SOURCE_ENV;
mod workspace;
pub use workspace::{TaskFilesRevision, TaskFilesWatch, TaskScratchFile};
mod planning_explain;
pub use planning_explain::{
    explain_task_planning, TaskPlanningAction, TaskPlanningExplanation, TaskPlanningRequest,
};
mod checkout_explain;
pub use checkout_explain::{
    explain_task_checkout, TaskCheckoutAction, TaskCheckoutBehavior, TaskCheckoutExplanation,
};
pub(super) mod definitions;
mod explain;
pub use explain::{explain_task_run, TaskRunAction, TaskRunExplanation};
mod directory;
mod find;
mod grep;
mod symbols;
pub use find::{task_find, TaskFileInventory};
pub use grep::{task_grep, TaskGrepHit, TaskGrepResults};
pub use symbols::{task_symbols, TaskSymbol, TaskSymbols};
mod handoff;
mod lifecycle;
#[cfg(test)]
mod lifecycle_tests;
#[cfg(test)]
pub(super) mod provider_admission;
pub mod retirement;
pub use lifecycle::{notice_retained_task, task_abandon, task_repository, AbandonOutcome};
pub(super) mod delivery;
use delivery::{
    authority_store, missing_task_registry, reconcile_task_pr_observation, resolve_managed_task,
    resolve_upstream_base, ManagedTask,
};
pub use delivery::{
    clear_task_pr_merge_before_head_mutation, fetch_task_refs, lock_task_pr_mutation,
    reconcile_checkout_pr, reconcile_task_pr, require_task_pr_range_nonempty, settle_task_landing,
    task_diff_base, TaskPrContext,
};
pub(super) mod snapshot;
pub use snapshot::task_workspace_context;
pub use snapshot::{
    checkout_file_diff, task_changes, task_diff, task_file, task_snapshot, MAX_BINARY_DATA_BYTES,
    MAX_FILE_BYTES,
};
use snapshot::{
    file_snapshot, git_output, read_task_snapshot, resolve_file_base, validate_task_relative_path,
};
pub mod auto;
mod file_save;
pub mod pause;
pub mod run_recovery;
pub(super) mod unassign;
pub use directory::{task_files, TaskDirectory, TaskFileEntry, TaskFileKind};
pub use file_save::{task_save, TaskFileRecovery, TaskFileSave};

use loopflow_model::comment::TaskComments;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[cfg(test)]
use super::workspace::prepare_task_placement;
use super::workspace::{
    checkout_commit, plan_task_placement, prepare_new_checkout, prepare_placement,
    restore_task_checkout, CheckoutSource, TaskPlacement,
};
use crate::durable::TaskState;
use crate::git::worktrees::WorktreeSegment;
use crate::git::{merge_base, ref_exists, rev_parse};
use crate::ops::error::{OpsError, OpsResult};
use crate::ops::task_actions::TaskActionModel;
use crate::store::{open_existing_store, SharedStore, Store};
use crate::work::wave::Wave;
use loopflow_model::contract::RunAdmitRequest;
use loopflow_model::durable::WorkStatus;
use loopflow_model::id::WorkId;
use loopflow_storage::child::ChildRef;
use loopflow_storage::sqlite::tracker_actions::ActionOwner;
use loopflow_storage::sqlite::{SqliteStore, TaskCheckout};
use loopflow_storage::work::task::{
    Observation, PrMergeMode, PrPhase, Task, TaskEventKind, TaskPr, TaskPrId,
};
use time::format_description::well_known::Rfc3339;

/// What `lf task wait --until` waits for.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum TaskWaitUntil {
    /// It waits at a breakpoint, its Graph reached `end`, or it finished first.
    Breakpoint,
    /// Its PR is open, or it finished first.
    #[serde(rename = "submitted")]
    Open,
    /// It is done or abandoned.
    Terminal,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TaskProcessOptions {
    pub wave: Option<String>,
    pub reason: Option<String>,
    pub name: Option<String>,
    pub graph: Option<String>,
    /// An ephemeral Flow taken up in place of any saved or named Graph.
    pub flow: Option<crate::task_graph::CapturedGraph>,
    /// The step `lf work run --from` starts the Task's Graph at.
    pub from: Option<String>,
    pub at_arrival: Option<loopflow_model::id::LfProcessId>,
    pub decision: Option<crate::graph::transitions::GraphDecision>,
    pub stack_on: Option<String>,
    pub directive: Option<String>,
    /// An existing branch the Task takes as its own, with the checkout that has it.
    pub branch: Option<String>,
    /// Place a new branch from the refs the last fetch left, without the
    /// network: the caller exchanges planning and the assignee afterwards.
    pub from_last_fetch: bool,
    /// A new branch starts at this commit rather than at the base's tip.
    pub start_at: Option<String>,
}

impl TaskProcessOptions {
    pub(super) fn checkout_branch(
        &self,
        repo: &Path,
        store: &SqliteStore,
        task: &Task,
        source: Option<&remote::TaskSource>,
    ) -> OpsResult<Option<String>> {
        if let Some(branch) = self.branch.as_ref().or(source.map(|source| &source.branch)) {
            return Ok(Some(branch.clone()));
        }
        if self.name.is_some() {
            return Ok(None);
        }
        let branch = store.task_issue_branch(&task.id).map_err(task_error)?;
        Ok(branch
            .released
            .or_else(|| {
                branch
                    .lookup
                    .filter(|_| !self.from_last_fetch)
                    .and_then(|number| super::pr::open_pr_head(repo, number))
            })
            .or(branch.suggested))
    }

    pub(super) fn validate_directive(&self, existing: Option<&Task>) -> OpsResult<()> {
        if let Some(text) = &self.directive {
            if text.trim().is_empty() {
                return Err(task_error("directive cannot be empty"));
            }
            if let Some(task) = existing {
                return Err(task_error(format!(
                    "Task {} already exists; use `lf steer {} <new-direction>`",
                    task.identifier, task.identifier
                )));
            }
        }
        Ok(())
    }

    fn validate_workspace_name(&self, task: &Task) -> OpsResult<()> {
        if let Some(name) = &self.name {
            let requested = WorktreeSegment::parse(name).map_err(task_error)?;
            if task.worktree.is_some() && requested.as_str() != task.workspace_slug {
                return Err(task_error(format!(
                    "Task {} already uses workspace name {:?}",
                    task.identifier, task.workspace_slug
                )));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default)]
pub struct TaskCheckoutOptions {
    pub wave: Option<String>,
    pub name: Option<String>,
    pub stack_on: Option<String>,
    pub directive: Option<String>,
    pub design: Option<PathBuf>,
    pub recover_from: Option<String>,
    pub start_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskCreateInput {
    pub title: String,
    pub report: String,
}

#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct TaskControlResult {
    pub issue_id: String,
    pub task_id: String,
    pub receipt: super::child::WorkControlReceipt,
    pub observation: Observation,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct TaskSnapshot {
    pub machine_id: Option<loopflow_model::durable::MachineId>,
    pub issue_id: Option<String>,
    pub issue_identifier: String,
    pub task_id: String,
    pub external_project_id: Option<String>,
    pub project: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub tracker_synced_at: Option<i64>,
    pub tracker_writeback: loopflow_storage::work::task::LinearWritebackState,
    pub wave: Option<String>,
    #[serde(rename = "repo_id")]
    pub repository_id: String,
    /// Completion and abandonment are independent of the Task's Graph position.
    pub status: TaskState,
    /// A durable completion request awaiting settlement.
    pub completion_pending: Option<String>,
    pub execution: crate::ops::task_execution::TaskExecutionSnapshot,
    pub work: crate::task_work::TaskWork,
    pub worktree: Option<String>,
    pub workspace_slug: String,
    pub branch: Option<String>,
    pub base_commit: Option<String>,
    pub provider: Option<String>,
    pub pr: Option<TaskPr>,
    pub latest_event: Option<loopflow_storage::work::task::TaskEvent>,
    #[schemars(with = "String")]
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: time::OffsetDateTime,
    #[schemars(with = "String")]
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: time::OffsetDateTime,
    /// Freshness of the PR state against GitHub as of this read. `Degraded`
    /// means a bounded remote read failed and the PR fields are cached, not
    /// freshly confirmed.
    pub observation: Observation,
    pub actions: TaskActionModel,
    /// Who started the Task's latest Graph.
    pub started_by: Option<crate::process::Starter>,
    /// The Task's auto setting: on, off, and who set it when;
    /// `null` when nobody has.
    #[serde(deserialize_with = "Option::deserialize")]
    pub auto: Option<loopflow_storage::sqlite::Auto>,
    /// The Task this one is stacked on.
    #[serde(deserialize_with = "Option::deserialize")]
    pub stack_parent: Option<TaskStackParent>,
}

/// The Task a stacked Task builds on, as people name it.
#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct TaskStackParent {
    pub identifier: String,
    pub branch: String,
    /// `None` until the parent opens its PR.
    #[serde(deserialize_with = "Option::deserialize")]
    pub pr_number: Option<u64>,
}

#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct TaskChangedFile {
    pub path: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub old_path: Option<String>,
    pub committed: bool,
    pub staged: bool,
    pub unstaged: bool,
    pub untracked: bool,
    /// Runs of changed lines in the file's patch, each the Diff's stop: a run
    /// ends at an unchanged line, a hunk's end, or a removal after additions.
    pub changes: u64,
    /// Text lines in the patch; absent for an untracked file beyond the reader's size limit.
    #[serde(deserialize_with = "Option::deserialize")]
    pub lines: Option<ChangedLines>,
}

#[derive(
    Debug, Copy, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct ChangedLines {
    pub added: u64,
    pub removed: u64,
}

/// One commit in a Task's comparison. A Graph step's commits share the subject
/// prefix `lf <step>:`.
#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct TaskCommit {
    pub sha: String,
    /// The commit's first parent: a step starting here compares against it.
    pub parent: String,
    pub subject: String,
}

#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct TaskChangesSnapshot {
    pub identifier: String,
    pub work_id: WorkId,
    pub base_commit: String,
    pub head_commit: String,
    /// The commits on head's first-parent line since base, oldest first,
    /// without merges.
    pub commits: Vec<TaskCommit>,
    pub files: Vec<TaskChangedFile>,
    pub scratch: Vec<String>,
    pub scratch_truncated: bool,
}

#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct TaskDiffSnapshot {
    pub identifier: String,
    pub work_id: WorkId,
    pub base_commit: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub head_commit: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub path: Option<String>,
    pub patch: String,
    pub binary: bool,
    pub truncated: bool,
}

#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum TaskFileState {
    Text,
    Binary,
    UnsupportedEncoding,
    Truncated,
    Missing,
}

#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct TaskFileSnapshot {
    pub recoveries: Vec<TaskFileRecovery>,
    pub issue_identifier: String,
    pub task_id: String,
    pub path: String,
    pub content: Option<String>,
    /// A `binary` file's bytes, base64, up to `MAX_BINARY_DATA_BYTES`.
    pub data: Option<String>,
    pub state: TaskFileState,
    pub revision: Option<String>,
    pub read_only_reason: Option<String>,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Copy)]
struct TaskWorkspace<'a> {
    issue_identifier: &'a str,
    task_id: &'a loopflow_storage::work::task::TaskId,
    worktree: &'a Path,
}

impl<'a> From<&'a TaskCheckout> for TaskWorkspace<'a> {
    fn from(checkout: &'a TaskCheckout) -> Self {
        Self {
            issue_identifier: &checkout.issue_identifier,
            task_id: &checkout.task_id,
            worktree: &checkout.worktree,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct TaskComparison<'a> {
    checkout: TaskWorkspace<'a>,
    base_commit: &'a str,
    head_commit: Option<&'a str>,
}

impl<'a> TaskComparison<'a> {
    fn work_id(&self) -> OpsResult<WorkId> {
        WorkId::parse(self.checkout.task_id.as_str()).map_err(task_error)
    }

    fn new(task: &'a Task) -> OpsResult<Self> {
        Ok(Self {
            checkout: TaskWorkspace {
                issue_identifier: &task.identifier,
                task_id: &task.id,
                worktree: task.worktree()?,
            },
            base_commit: &task.base_commit,
            head_commit: None,
        })
    }
}

// File access reads recorded checkout location without reconciling PR or execution state.
pub fn file_store() -> OpsResult<SqliteStore> {
    #[cfg(any(test, feature = "test-support"))]
    let test_path = super::linear::LINEAR_TEST_CONTEXT
        .try_with(|context| context.path.clone())
        .ok();
    #[cfg(not(any(test, feature = "test-support")))]
    let test_path: Option<std::path::PathBuf> = None;
    let path = match test_path {
        Some(path) => path,
        None => {
            let crate::store::StorageConfig::Sqlite { path } =
                crate::store::storage_config_from_env().map_err(|error| {
                    task_error(format!("cannot resolve Task registry: {error}"))
                })?;
            path
        }
    };
    SqliteStore::open_read_only(&path, crate::store::token_key::encryption_key)
        .map_err(|error| task_error(format!("cannot read Task registry: {error}")))
}

fn workspace_checkout(
    record: &loopflow_storage::sqlite::workspaces::WorkspaceRecord,
) -> OpsResult<TaskCheckout> {
    let task_id = super::workspace::file_owner(record)?;
    Ok(TaskCheckout {
        issue_identifier: file_store()?.work_label(task_id).map_err(task_error)?,
        task_id: task_id.clone(),
        worktree: record.path.clone(),
    })
}

pub fn file_context(store: &SqliteStore, issue: &str) -> OpsResult<TaskCheckout> {
    let task_id = crate::store::children::resolve_task_id(store, issue, None)
        .map_err(task_error)?
        .ok_or_else(|| task_error(format!("no Task exists for {issue:?}")))?;
    let checkout = store
        .task_checkout(&task_id)
        .map_err(|error| task_error(format!("cannot read Task checkout: {error}")))?
        .ok_or_else(|| {
            crate::engine::Error::new(
                crate::engine::ErrorCode::NotFound,
                format!("Task {issue} is not started"),
            )
            .with(serde_json::json!({"reason":"not_started", "task_id":task_id}))
        })?;
    Ok(checkout)
}

fn comparison_context(issue: &str, base: &str) -> OpsResult<(TaskCheckout, String)> {
    let store = file_store()?;
    let checkout = file_context(&store, issue)?;
    let task = store
        .task(&checkout.task_id)
        .map_err(|error| task_error(format!("failed to read Task comparison base: {error}")))?
        .ok_or_else(|| task_error("Task no longer exists"))?;
    let base = resolve_file_base(&checkout.worktree, &task.base_commit, base)?;
    Ok((checkout, base))
}

fn check_execution_ownership(
    store: &SharedStore,
    task: &Task,
) -> OpsResult<loopflow_storage::sqlite::task_ownership::OwnershipFacts> {
    crate::store::ownership::check_execution_ownership(&store.sqlite, &task.id)
        .map_err(ownership_error)
}

fn ownership_error(error: crate::store::StoreError) -> OpsError {
    match error {
        crate::store::StoreError::TaskHeld { .. } => {
            crate::engine::Error::written(&error.into()).into()
        }
        other => task_error(other),
    }
}

pub(super) fn task_error(message: impl std::fmt::Display) -> OpsError {
    OpsError::Message(message.to_string())
}

pub(super) fn block_on_task<T>(
    future: impl std::future::Future<Output = OpsResult<T>>,
) -> OpsResult<T> {
    crate::runtime::block_on(future)
}

async fn existing_task_store() -> OpsResult<Option<SharedStore>> {
    #[cfg(any(test, feature = "test-support"))]
    if let Ok(store) = super::linear::LINEAR_TEST_CONTEXT.try_with(|context| context.store.clone())
    {
        return Ok(Some(store));
    }
    Ok(open_existing_store()
        .await
        .map_err(task_error)?
        .map(Arc::new))
}

pub(super) async fn task_store() -> OpsResult<SharedStore> {
    existing_task_store()
        .await?
        .ok_or_else(|| task_error("no Loopflow registry on this machine; run `lf doctor`"))
}

/// Where a stack parent's current PR stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StackParentPr {
    Open,
    Merged,
    /// Closed without merging, and the parent Task has no PR after it.
    Closed {
        number: Option<u64>,
    },
}

/// Durable placement for a Task checkout forked from another Task's PR.
#[derive(Debug, Clone)]
pub struct StackedSync {
    /// The recorded base, or the parent's merge commit once HEAD holds it.
    pub fork_base: String,
    pub child: Task,
    /// The parent Task's identifier.
    pub parent_identifier: String,
    /// The parent's PR branch, kept after it merges.
    pub parent_branch: String,
    /// The row the parent resolves to now; differs from the child's recorded
    /// `parent_pr_id` when the recorded PR closed and the parent reopened.
    pub parent_pr: TaskPrId,
    pub parent: StackParentPr,
}

impl StackedSync {
    /// The parent branch to build on while its PR is open, `None` once it
    /// merged. A parent that closed with no PR to follow is an error naming
    /// both ways out.
    pub fn live_parent_branch(&self, default_branch: &str) -> OpsResult<Option<&str>> {
        match &self.parent {
            StackParentPr::Open => Ok(Some(&self.parent_branch)),
            StackParentPr::Merged => Ok(None),
            StackParentPr::Closed { number } => {
                let parent = &self.parent_identifier;
                let pr = number.map_or("PR".to_string(), |number| format!("PR #{number}"));
                Err(task_error(format!(
                    "stack parent {parent}'s {pr} closed without merging; `lf sync {parent}` restacks this Task on its branch, `lf sync {default_branch}` detaches it"
                )))
            }
        }
    }
}

/// Resolve a Task's current cross-Task stack from durable ids, consulting
/// GitHub because an out-of-band parent merge can precede registry reconcile.
/// A worktree that is not a Task worktree yields `None`; a Task worktree whose
/// registry is missing/inaccessible/incompatible is refused with an actionable
/// authority error, so a stacked sync never silently degrades to generic.
pub fn task_stack(worktree: &Path) -> OpsResult<Option<StackedSync>> {
    let managed = block_on_task(resolve_managed_task(worktree))?;
    task_stack_for(worktree, &managed)
}

pub(super) fn task_stack_for(
    worktree: &Path,
    managed: &ManagedTask,
) -> OpsResult<Option<StackedSync>> {
    block_on_task(async move {
        let ManagedTask::Managed { store, task } = managed.reload().await? else {
            return Ok(None);
        };
        let Some(parent_id) = task.parent_pr_id.clone() else {
            return Ok(None);
        };
        let recorded = store
            .get_task_pr(&parent_id)
            .await
            .map_err(task_error)?
            .ok_or_else(|| task_error(format!("stack parent {parent_id} is missing")))?;
        let mut parent_task = store
            .get_task(&recorded.task_id)
            .await
            .map_err(task_error)?
            .ok_or_else(|| task_error("stack parent Task is missing"))?;
        // Reuse the parent's persisted PR number and observation cache. Stack
        // resolution used to enumerate every PR on the branch independently,
        // bypassing both the Task cache and outage-tolerant reconcile.
        reconcile_task_pr(&store, &mut parent_task).await?;
        let parent =
            crate::store::run_sqlite(&store.sqlite, move |db| db.current_parent_pr(&parent_id))
                .await
                .map_err(task_error)?
                .ok_or_else(|| task_error("stack parent disappeared"))?;
        let state = if parent.merge_commit.is_some() {
            StackParentPr::Merged
        } else if parent.abandoned_at.is_some() {
            StackParentPr::Closed {
                number: parent.github().map(|github| u64::from(github.number)),
            }
        } else {
            StackParentPr::Open
        };
        // A child rebased onto the default branch after its parent landed holds
        // the parent's work through the merge commit, not the recorded parent
        // tip. That commit is its base now; one missing both is refused later.
        let fork_base = match parent.merge_commit.as_deref() {
            Some(merge) if contains_commit(worktree, merge)? => merge.to_string(),
            // A closed parent's branch may be gone; its consumers refuse first.
            _ if !matches!(state, StackParentPr::Closed { .. })
                && !crate::git::commit_exists(worktree, &task.base_commit)? =>
            {
                // Recover from shared Git history without changing placement on
                // a read. The owned sync records its verified target on success.
                crate::git::merge_base(worktree, "HEAD", &format!("origin/{}", parent.branch))?
            }
            _ => task.base_commit.clone(),
        };
        Ok(Some(StackedSync {
            fork_base,
            child: *task,
            parent_identifier: parent_task.identifier,
            parent_branch: parent.branch,
            parent_pr: parent.id,
            parent: state,
        }))
    })
}

/// The identifier of another open Task that `target` names, by identifier or
/// by branch: one neither finished nor abandoned whose PR has not merged.
/// Outside a Task's checkout there is no other Task to name.
pub fn open_task_named(worktree: &Path, target: &str) -> OpsResult<Option<String>> {
    block_on_task(async move {
        let ManagedTask::Managed { store, task: own } = resolve_managed_task(worktree).await?
        else {
            return Ok(None);
        };
        let named = match store.get_task_by_issue(target).await.map_err(task_error)? {
            Some(task) => Some(task),
            None => store.get_task_by_branch(target).await.map_err(task_error)?,
        };
        let Some(task) = named.filter(|task| task.id != own.id) else {
            return Ok(None);
        };
        let state = store.task_state(&task.id).await.map_err(task_error)?;
        if matches!(state, TaskState::Done | TaskState::Abandoned) {
            return Ok(None);
        }
        let merged = store
            .active_task_pr(&task.id)
            .await
            .map_err(task_error)?
            .is_some_and(|pr| pr.phase() == PrPhase::Merged);
        Ok((!merged).then_some(task.identifier))
    })
}

fn contains_commit(worktree: &Path, commit: &str) -> OpsResult<bool> {
    Ok(crate::git::commit_exists(worktree, commit)?
        && crate::git::is_ancestor(worktree, commit, "HEAD")?)
}

/// Return a stacked child only after its parent has merged. Landing before that
/// would silently drop a dependency that is not present on the default branch.
pub(super) fn stack_for_landing(
    worktree: &Path,
    managed: &ManagedTask,
) -> OpsResult<Option<StackedSync>> {
    let stacked = task_stack_for(worktree, managed)?;
    if let Some(stacked) = &stacked {
        let default = crate::git::get_default_branch(worktree)?;
        if let Some(parent) = stacked.live_parent_branch(&default)? {
            return Err(task_error(format!(
                "Task PR is stacked on {parent}, which has not merged; land the parent first"
            )));
        }
    }
    Ok(stacked)
}

/// Persist the exact base reached by a successful deterministic sync, with the
/// parent PR it followed. Clear the parent link after landing or an explicitly
/// requested default-branch sync.
/// Refuses with an actionable authority error if the registry is not usable, so
/// a post-sync base is never silently dropped — the sync already pushed, so
/// the operator must know the durable record did not advance with it.
pub(super) fn record_stack_sync(
    stacked: &StackedSync,
    new_base: &str,
    clear_parent: bool,
    store: &SharedStore,
) -> OpsResult<()> {
    let task_id = stacked.child.id.clone();
    let new_base = new_base.to_string();
    block_on_task(async move {
        if clear_parent {
            if let Some(pr) = store.active_task_pr(&task_id).await.map_err(task_error)? {
                if let Some(github) = pr.github() {
                    let worktree = stacked.child.worktree()?;
                    crate::ops::pr::retarget_pr(
                        worktree,
                        u64::from(github.number),
                        &crate::git::get_default_branch(worktree)?,
                    )?;
                }
            }
        }
        // The immutable event log preserves the audit trail — the child's
        // `PrStarted` (parent base) and the parent's `PrMerged` remain — so the
        // sync only repoints the mutable row to the post-merge truth.
        let parent_pr = (!clear_parent).then_some(&stacked.parent_pr);
        store
            .sync_task_placement(
                &task_id,
                &new_base,
                parent_pr,
                time::OffsetDateTime::now_utc(),
            )
            .await
            .map_err(task_error)?;
        Ok(())
    })
}

async fn owning_wave(store: &SharedStore, task: &Task) -> OpsResult<Option<Wave>> {
    let Some(id) = &task.wave_id else {
        return Ok(None);
    };
    store
        .get_wave(id)
        .await
        .map_err(task_error)?
        .map(Some)
        .ok_or_else(|| task_error(format!("owning Wave {id} is not registered")))
}

pub fn repository_for_task(store: &Store, task: &Task) -> OpsResult<PathBuf> {
    store
        .sqlite
        .repository_path(&task.repository_id)
        .map_err(task_error)?
        .map(PathBuf::from)
        .ok_or_else(|| task_error(format!("Task {} repository is unavailable", task.id)))
}

/// Where a Task's conversations work: its checkout, or the repository's main
/// checkout once the Task is closed and that checkout is retired.
pub(crate) async fn task_directory(store: &Store, task: &Task) -> OpsResult<PathBuf> {
    if task.worktree.as_ref().is_some_and(|path| path.is_dir())
        || task_work_status(store, task).await? == WorkStatus::Ready
    {
        return Ok(task.worktree()?.clone());
    }
    Ok(crate::git::worktrees::main_repo_root(
        &repository_for_task(store, task)?,
    )?)
}

pub(crate) async fn task_work_status(store: &Store, task: &Task) -> OpsResult<WorkStatus> {
    let work = store
        .work_for_child(&ChildRef::Task(task.id.clone()))
        .await
        .map_err(task_error)?;
    store.work_status(&work).await.map_err(task_error)
}

/// What `lf work run` set out to do once the Task was placed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskRunStart {
    /// A run of the Task's Graph from this step; the caller starts it as
    /// `lf --work ISSUE flow run`. With `merges`, the run may merge the PR:
    /// Auto is on, or no breakpoint lies ahead, and nobody turned auto off.
    Run {
        step: String,
        merges: bool,
        interrupt_cursor: i64,
    },
    Waiting(String),
    /// A person asked for auto while the Task's run was live: auto is on, and
    /// that run carries on.
    Live {
        run: String,
        merges: bool,
        graph_process: loopflow_model::id::LfProcessId,
    },
    /// Nothing remained: the Task reached `end`.
    Ended,
}

/// Import an unknown Work before admission. A receipt needs recovery, not planning refresh.
pub fn admit_task_run(
    request: &RunAdmitRequest,
    merges: fn(&[String]) -> bool,
) -> anyhow::Result<super::run::Admission> {
    crate::runtime::block_on(async {
        crate::engine::creation::validate_id(&request.creation_id)?;
        let store = task_store().await?;
        let admission = super::run::admit(&store, request, merges).await?;
        if admission.newly_ended {
            settle_pending_completion(&store, &mut admission.task.clone()).await?;
        }
        Ok(admission)
    })
}

/// The Work `selector` names in `directory`'s repository, for a caller that
/// then addresses it by ID. A Task this Machine has not saved is fetched from
/// the repository's tracker.
pub fn admission_work(
    directory: &Path,
    selector: &str,
) -> anyhow::Result<loopflow_model::id::WorkId> {
    crate::runtime::block_on(async {
        let store = task_store().await?;
        let repo = crate::git::worktrees::main_repo_root(directory)?.canonicalize()?;
        let task = match super::planning_sync::find_task(&store, &repo.to_string_lossy(), selector)?
        {
            Some(task) => task,
            None => fetch_from_tracker(&repo, selector, super::linear::LinearRefresh::Auto).await?,
        };
        Ok(loopflow_model::id::WorkId::parse(task.id.as_str())?)
    })
}

pub use super::run::checkpoint::CONTINUE;

/// `run.answer`: answer the exact waiting step and generation once.
pub fn reply_checkpoint(
    request: &loopflow_model::contract::CheckpointReplyRequest,
    work: Option<&loopflow_model::id::WorkId>,
    from: Option<loopflow_model::durable::MachineId>,
    by: Option<&loopflow_model::id::LfSessionId>,
    merges: fn(&[String]) -> bool,
) -> anyhow::Result<super::run::checkpoint::CheckpointReply> {
    crate::runtime::block_on(async {
        let store = task_store().await?;
        super::run::checkpoint::reply(&store, request, work, from, by, merges).await
    })
}

/// Place the Task, record `reason` as a steer, and select where the run begins.
/// Agent selection belongs to this execution only. A Task keeps the
/// graph it took up; naming another takes that one up, and a Task with none
/// takes up its Wave's, its repository's, or `code`.
pub fn task_place(
    repo: &Path,
    issue: &str,
    options: TaskProcessOptions,
    mode: TaskRunMode,
    merges: fn(&[String]) -> bool,
) -> OpsResult<(Task, TaskRunStart)> {
    options.validate_directive(None)?;
    let source = remote::source_for_task(issue)?;
    block_on_task(async {
        let store = task_store().await?;
        if let Some(source) = &source {
            source.require_pushed(repo)?;
        }
        let main = crate::git::worktrees::main_repo_root(repo)?;
        let (task, fetched) = resolve_task_preparation(&store, &main, issue).await?;
        let _admission = if std::env::var_os(crate::ops::graph_process::TASK_RECOVERY_RUN_ENV)
            .as_deref()
            == Some(std::ffi::OsStr::new(task.id.as_str()))
        {
            pause::admit_launch(&store.sqlite, &task.id)?
        } else {
            pause::admit_run(&store.sqlite, &task)?
        };
        let ownership = validate_task_target(&store, &main, &task, &options, fetched).await?;
        let had_checkout = task
            .worktree
            .as_ref()
            .is_some_and(|path| path.join(".git").exists());
        let placement = if task.worktree.is_none() {
            Some(prepare_new_checkout(&store, &main, &task, &options, source.as_ref()).await?)
        } else {
            None
        };
        let fetch = placement.is_none() && !options.from_last_fetch;
        let revision = checkout_commit(&store, &main, &task, placement.as_ref(), fetch).await?;
        let (mut task, start, arrival) = super::run::continue_run(
            &store,
            &main,
            task,
            &ownership,
            placement.as_ref(),
            revision.as_deref(),
            &options,
            mode,
            merges,
        )
        .await?;
        if placement.is_some() {
            if let Some(direction) = options.directive.as_deref().map(str::trim) {
                append_task_comment(&store, &task, direction, true)?;
            }
            if !options.from_last_fetch {
                let repository = repository_for_task(&store, &task)?;
                super::task_ownership::assert_assignee(
                    &store.sqlite,
                    &repository,
                    &task.id,
                    super::planning_sync::save_deadline(),
                )
                .await;
            }
        } else if let Some(parent) = options.stack_on.as_deref() {
            let stacked = stack_existing_task(&store, &main, &task, parent).await?;
            eprintln!(
                "{stacked}\nRun `lf sync` in {} to merge it.",
                task.worktree()?.display()
            );
        }
        restore_task_checkout(
            &store,
            &task,
            CheckoutSource::prepared(revision.as_deref()),
            fetch,
        )
        .await?;
        if let Some(source) = &source {
            source.require_checkout(&task)?;
            remote::install_launch_scratch(task.worktree()?, had_checkout)?;
        }
        if let Some(reason) = options
            .reason
            .as_deref()
            .map(str::trim)
            .filter(|reason| !reason.is_empty())
        {
            if let Some(arrival) = arrival {
                append_breakpoint_reply_comment(&store, &task, reason, &arrival)?;
            } else {
                append_task_comment(&store, &task, reason, true)?;
            }
        }
        if start == TaskRunStart::Ended {
            settle_pending_completion(&store, &mut task).await?;
        }
        Ok((task, start))
    })
}

/// Whether a Task run stops at breakpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskRunMode {
    /// Present the finished work in the Task conversation.
    Stop,
    /// Continue through each review with the worker’s decision (`-b`).
    Headless,
}

impl TaskRunMode {
    pub(super) fn runs_through(self) -> bool {
        self == Self::Headless
    }

    fn next_stop<'a>(
        self,
        graph: &'a crate::task_graph::CapturedGraph,
        place: &crate::task_graph::Place,
    ) -> Option<&'a str> {
        match self {
            Self::Headless => None,
            Self::Stop => graph.next_breakpoint(place),
        }
    }
}

/// Where `lf work run` begins, chosen the same way for launch and
/// explanation without writing anything.
#[derive(Debug)]
pub(super) struct TaskRunSelection {
    pub(super) graph: SelectedGraph,
    /// Where the run begins; `None` when nothing remains before `end`.
    pub(super) start: Option<RunStart>,
}

#[derive(Debug)]
pub(super) enum SelectedGraph {
    TakeUp(
        crate::task_graph::CapturedGraph,
        Arc<crate::config::settings::ResolvedSettings>,
    ),
    Continue(Box<crate::store::task_work::TaskGraphRow>),
}

impl SelectedGraph {
    pub(super) fn configured_auto(&self) -> Option<loopflow_storage::sqlite::Auto> {
        match self {
            Self::TakeUp(_, settings) => auto::configured_mark(settings),
            Self::Continue(_) => None,
        }
    }

    pub(super) fn graph(&self) -> &crate::task_graph::CapturedGraph {
        match self {
            Self::TakeUp(graph, _) => graph,
            Self::Continue(row) => &row.graph,
        }
    }
}

/// Where a Task run sets out: the step, and the cursor the Graph starts from.
/// A stopped run's cursor keeps its loop passes, verdicts and routes.
#[derive(Debug)]
pub(super) struct RunStart {
    pub(super) place: crate::task_graph::Place,
    pub(super) cursor: crate::graph::runner::ExecutionCursor,
}

impl From<crate::task_graph::Place> for RunStart {
    fn from(place: crate::task_graph::Place) -> Self {
        Self {
            cursor: place.cursor(),
            place,
        }
    }
}

/// Load `name` from `repo`, or name the graphs it could have been;
/// `source` prefixes the error with which setting chose it.
pub fn load_graph(
    name: &str,
    source: &str,
    repo: &Path,
) -> OpsResult<crate::task_graph::CapturedGraph> {
    crate::task_graph::CapturedGraph::load(name, repo)
        .map_err(task_error)?
        .ok_or_else(|| {
            let available = crate::graph::available_graph_names(repo)
                .map(|names| names.join(", "))
                .unwrap_or_default();
            task_error(format!(
                "{source}{} Available: {available}",
                crate::task_graph::missing_graph(name, repo)
            ))
        })
}

/// The graph a Task takes up when nothing else selects one.
pub const DEFAULT_TASK_GRAPH: &str = "code";

pub(super) fn select_task_run<'a>(
    store: &SharedStore,
    task: &Task,
    definitions: impl FnOnce() -> OpsResult<definitions::DefinitionRoot<'a>>,
    options: &TaskProcessOptions,
    merges: fn(&[String]) -> bool,
) -> OpsResult<TaskRunSelection> {
    let saved =
        crate::store::task_work::task_graph_row(&store.sqlite, &task.id).map_err(task_error)?;
    select_task_run_at(store, task, definitions, options, merges, saved, None)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn select_task_run_at<'a>(
    store: &SharedStore,
    task: &Task,
    definitions: impl FnOnce() -> OpsResult<definitions::DefinitionRoot<'a>>,
    options: &TaskProcessOptions,
    merges: fn(&[String]) -> bool,
    current: Option<crate::store::task_work::TaskGraphRow>,
    answerer: Option<loopflow_model::contract::CheckpointParty>,
) -> OpsResult<TaskRunSelection> {
    use crate::task_graph::{END, START};
    let issue = &task.identifier;
    let requested = options.graph.as_deref();
    let from = options.from.as_deref();
    if let Some(row) = current.as_ref() {
        if row
            .run
            .as_ref()
            .is_some_and(|(_, carrier)| crate::store::task_work::carrier_may_run(carrier))
        {
            return Err(task_error(format!(
                "Task {issue} is running graph {} from {}; read `lf work show {issue}`, or `lf run pause {issue} --stop` to stop it",
                row.graph.name, row.step
            )));
        }
    }
    let row = current.filter(|row| {
        options.flow.is_none() && requested.is_none_or(|name| row.graph.name == name)
    });
    let selected = match row {
        Some(row) => SelectedGraph::Continue(Box::new(row)),
        None => {
            let definitions = definitions()?;
            let repo = repository_for_task(store, task)?;
            let config = || {
                crate::config::resolved_for_task(definitions.path(), &repo, Some(task.id.as_str()))
            };
            let (graph, resolved) = match (&options.flow, requested) {
                (Some(flow), _) => (flow.clone(), None),
                (None, Some(name)) => (definitions.load(name, "")?, None),
                (None, None) => {
                    let resolved = config()?;
                    (definitions.load_default(&resolved)?, Some(resolved))
                }
            };
            let resolved = resolved.map_or_else(config, Ok)?;
            SelectedGraph::TakeUp(graph.for_admission(merges), resolved)
        }
    };
    let (graph, row) = match &selected {
        SelectedGraph::Continue(row) => (&row.graph, Some(row.as_ref())),
        SelectedGraph::TakeUp(graph, _) => (graph, None),
    };
    let step = row.map_or(START, |row| row.step.as_str());
    let parked = row.and_then(|row| row.breakpoint.as_ref());
    if let Some(expected) = &options.at_arrival {
        if parked.is_none_or(|arrival| arrival.id != *expected) {
            return Err(task_error(format!(
                "Task {issue} is now at {step} in {}; that review has ended",
                graph.name
            )));
        }
    }
    if options.decision.is_some() && (parked.is_none() || from.is_some()) {
        return Err(task_error(
            "choose a loop decision at the current breakpoint",
        ));
    }
    // A Graph that was running in the checkout before the Task adopted it.
    if let Some(execution) =
        crate::ops::task_execution::open_graph_execution(&store.sqlite, &task.id)
            .map_err(task_error)?
    {
        return Err(task_error(execution.reason));
    }
    let reason = options
        .reason
        .as_deref()
        .filter(|text| !text.trim().is_empty());
    let start = match (from, row.and_then(|row| row.run.as_ref()), parked) {
        (Some(name), _, _) => {
            let place = graph.find(name).ok_or_else(|| task_error(format!(
                "graph {} has no step {name:?}. Steps: {}",
                graph.name, graph.describe_steps()
            )))?;
            let mut start = RunStart::from(place);
            if parked.is_some() {
                start.cursor.leaf_mut().progress.handoff = reason.map(str::to_owned);
            }
            Some(start)
        }
        // A run that stopped starts again at the step it stopped at, with the
        // passes and routes it had: the steps before it are done.
        (None, Some((cursor, _)), _) => {
            let mut cursor = cursor.clone();
            // Released checkpoints may stand at the end of a selected XOR body.
            if cursor.child.is_some() && graph.place_of(&cursor).is_none() {
                cursor = cursor.after_step(&graph.steps).map_err(task_error)?;
            }
            match graph.place_of(&cursor) {
                Some(place) => Some(RunStart { place, cursor }),
                None if cursor.index == graph.steps.len() && cursor.child.is_none() => None,
                None => return Err(task_error("saved cursor is outside its captured graph")),
            }
        }
        (None, None, Some(arrival)) => {
            use loopflow_model::contract::CheckpointParty;
            let off = row.and_then(|row| row.auto.as_ref()).filter(|mark| mark.state == loopflow_storage::sqlite::AutoState::Off);
            let reviewed = match (off, answerer) {
                (Some(mark), Some(by)) if by == CheckpointParty::Person || by == store.sqlite.checkpoint_addressee(&task.id).map_err(task_error)? => Some(mark.at),
                _ => None,
            };
            continue_from_breakpoint(graph, arrival, options, reason, reviewed)?
        }
        (None, None, None) if step == START => graph.find(START).map(RunStart::from),
        (None, None, None) if step == END => {
            return Err(task_error(format!(
                "Task {issue} is at the end of graph {}; `lf run {issue} --from <step>` runs part of it again, `lf run {issue} <graph>` takes up another. Steps: {}",
                graph.name,
                graph.describe_steps()
            )))
        }
        (None, None, None) => {
            let pending = row.and_then(|row| row.released_wait.as_ref());
            let place = pending.and_then(|cursor| graph.place_of(cursor))
                .or_else(|| graph.landing_step(step, merges)).ok_or_else(|| task_error(format!(
                    "Task {issue} is at {step:?}, which graph {} no longer names; `lf run {issue} --from <step>` chooses where to go on. Steps: {}",
                    graph.name, graph.describe_steps()
                )))?;
            Some(place.into())
        }
    };
    Ok(TaskRunSelection {
        graph: selected,
        start,
    })
}

fn continue_from_breakpoint(
    graph: &crate::task_graph::CapturedGraph,
    arrival: &crate::store::task_work::BreakpointArrival,
    options: &TaskProcessOptions,
    reason: Option<&str>,
    reviewed: Option<i64>,
) -> OpsResult<Option<RunStart>> {
    let cursor = arrival
        .cursor
        .clone()
        .continue_from_breakpoint(&graph.steps, options.decision, reason, reviewed)
        .map_err(task_error)?;
    Ok(graph
        .place_of(&cursor)
        .map(|place| RunStart { place, cursor }))
}

/// The run this process carried ended; settle a completion its arrival at
/// `end` requested. A failed request is retried alone with `lf task complete`.
pub fn task_run_finished(task: &Task) -> OpsResult<()> {
    block_on_task(async {
        let store = task_store().await?;
        settle_pending_completion(&store, &mut task.clone()).await
    })
}

async fn settle_pending_completion(store: &SharedStore, task: &mut Task) -> OpsResult<()> {
    if let Some((request, _)) = store
        .sqlite
        .task_completion_pending(&task.id)
        .map_err(task_error)?
    {
        settle_completion(store, task, request).await?;
    }
    Ok(())
}

pub fn task_checkout(repo: &Path, issue: &str, options: TaskCheckoutOptions) -> OpsResult<Task> {
    let design = options
        .design
        .as_deref()
        .map(|path| handoff::read_design(repo, path))
        .transpose()?;
    let task = prepare_task(
        repo,
        issue,
        TaskProcessOptions {
            wave: options.wave,
            name: options.name,
            stack_on: options.stack_on,
            directive: options.directive,
            start_at: options.start_at,
            ..Default::default()
        },
        options.recover_from.as_deref(),
        remote::source_for_task(issue)?,
    )?;
    if let Some(design) = design {
        handoff::write_design(&task, &design)?;
    }
    Ok(task)
}

/// Check out a Task created here with its conversation, as that conversation's
/// setup: no fetch and no planning call, so a new branch checks out from local
/// refs, in the ready checkout when one is waiting. Its creation fetches and
/// exchanges planning after answering.
pub fn admitted_checkout(repo: &Path, issue: &str) -> OpsResult<Task> {
    prepare_task(
        repo,
        issue,
        TaskProcessOptions {
            from_last_fetch: true,
            ..Default::default()
        },
        None,
        None,
    )
}

/// A moved Task checkout staged on disk before its atomic arrival commit.
#[derive(Debug)]
pub(crate) struct StagedMovedCheckout {
    pub(crate) worktree: PathBuf,
    placement: Option<(String, loopflow_storage::work::task::TaskPr)>,
}

impl StagedMovedCheckout {
    pub(crate) fn is_new_placement(&self) -> bool {
        self.placement.is_some()
    }

    pub(crate) fn commit(&self) -> loopflow_storage::sqlite::work_moves::MovedCheckoutCommit<'_> {
        match &self.placement {
            Some((workspace_slug, pr)) => {
                loopflow_storage::sqlite::work_moves::MovedCheckoutCommit::Place {
                    worktree: &self.worktree,
                    workspace_slug,
                    pr,
                }
            }
            None => loopflow_storage::sqlite::work_moves::MovedCheckoutCommit::Restored,
        }
    }
}

/// Validate and stage a moved Task's git worktree on disk without mutating
/// ownership or `workspaces` in SQLite. Safe to retry after a later staging
/// failure (such as a blocked transcript directory).
pub(crate) async fn stage_moved_task_checkout(
    store: &SharedStore,
    main: &Path,
    task: &Task,
    source: &remote::TaskSource,
) -> OpsResult<StagedMovedCheckout> {
    source.require_pushed(main)?;
    if crate::repository::discover(&repository_for_task(store, task)?).map_err(task_error)?
        != crate::repository::discover(main).map_err(task_error)?
    {
        return Err(crate::engine::Error::conflict("Task belongs to another repository").into());
    }
    validate_task_preparation(store, task).await?;
    let (worktree, placement) =
        super::workspace::stage_moved_task_checkout(store, main, task, source).await?;
    Ok(StagedMovedCheckout {
        worktree,
        placement,
    })
}

fn task_not_found(issue: &str) -> OpsError {
    task_error(format!("Task {issue:?} not found"))
}

/// Fetch a Task this Machine has not saved from the repository's tracker.
/// The fetch imports the record once; the stored Task owns every later read
/// and write, including while the tracker is unavailable.
pub(crate) async fn fetch_from_tracker(
    repo: &Path,
    issue: &str,
    refresh: super::linear::LinearRefresh,
) -> OpsResult<Task> {
    match crate::config::load_config(Some(repo))
        .map_err(task_error)?
        .unwrap_or_default()
        .planning_transport()
    {
        Some(crate::config::TrackerConfig::Linear { .. }) => {
            super::linear::fetch_task(repo, issue, refresh).await
        }
        Some(crate::config::TrackerConfig::Asana { .. }) => Err(task_error(format!(
            "Task {issue:?} not saved on this Machine; Asana Tasks are not fetched yet"
        ))),
        _ => Err(task_not_found(issue)),
    }
}

/// `source` is the branch and commit another Machine pushed for this Task.
fn prepare_task(
    repo: &Path,
    issue: &str,
    options: TaskProcessOptions,
    recover_from: Option<&str>,
    source: Option<remote::TaskSource>,
) -> OpsResult<Task> {
    options.validate_directive(None)?;
    block_on_task(async {
        let store = task_store().await?;
        if let Some(source) = &source {
            source.require_pushed(repo)?;
        }
        let main = crate::git::worktrees::main_repo_root(repo).map_err(task_error)?;
        let (task, fetched) = resolve_task_preparation(&store, &main, issue).await?;
        validate_task_target(&store, &main, &task, &options, fetched).await?;
        if recover_from.is_some() && task.worktree.is_none() {
            return Err(task_error(
                "Recovery needs the Task's recorded checkout and branch",
            ));
        }
        let already_placed = task
            .worktree
            .as_ref()
            .is_some_and(|path| path.join(".git").exists());
        let task = if task.worktree.is_none() {
            let placement =
                prepare_new_checkout(&store, &main, &task, &options, source.as_ref()).await?;
            if let Some(graph) = options.graph.as_deref() {
                let revision =
                    checkout_commit(&store, &main, &task, Some(&placement), false).await?;
                definitions::DefinitionRoot::for_task(
                    &main,
                    &task,
                    Some(&placement),
                    revision.as_deref(),
                )?
                .load(graph, "")?;
            }
            let task = place_prepared_task(&store, &task.id, placement, &options).await?;
            // The checkout claimed the Task; Linear learns who took it.
            if !options.from_last_fetch {
                let repository = repository_for_task(&store, &task)?;
                super::task_ownership::assert_assignee(
                    &store.sqlite,
                    &repository,
                    &task.id,
                    super::planning_sync::save_deadline(),
                )
                .await;
            }
            task
        } else {
            if let Some(parent) = options.stack_on.as_deref() {
                let stacked = stack_existing_task(&store, &main, &task, parent).await?;
                eprintln!(
                    "{stacked}\nRun `lf sync` in {} to merge it.",
                    task.worktree()?.display()
                );
            }
            let source = recover_from.map_or(CheckoutSource::Recorded, CheckoutSource::Recovery);
            restore_task_checkout(&store, &task, source, !options.from_last_fetch).await?;
            task
        };
        if let Some(source) = &source {
            source.require_checkout(&task)?;
            remote::install_launch_scratch(task.worktree()?, already_placed)?;
        }
        Ok(task)
    })
}

async fn resolve_task_preparation(
    store: &Store,
    repo: &Path,
    issue: &str,
) -> OpsResult<(Task, bool)> {
    match super::planning_sync::find_task(store, &repo.to_string_lossy(), issue)? {
        Some(task) => Ok((task, false)),
        None => Ok((
            fetch_from_tracker(repo, issue, super::linear::LinearRefresh::Auto).await?,
            true,
        )),
    }
}

pub(super) async fn validate_task_target(
    store: &SharedStore,
    main: &Path,
    task: &Task,
    options: &TaskProcessOptions,
    fetched: bool,
) -> OpsResult<loopflow_storage::sqlite::task_ownership::OwnershipFacts> {
    let ownership = check_execution_ownership(store, task)?;
    let destination = store
        .task_execution_route(&task.id)
        .await
        .map_err(task_error)?;
    if destination.machine_id != store.local_machine().await.map_err(task_error)?.id {
        return Err(crate::engine::Error::conflict(format!(
            "Task {} is owned on Machine {}; launch it through `lf --work {}` so the command reaches its owner",
            task.identifier, destination.machine_id, task.id,
        )).into());
    }
    let wave = owning_wave(store, task).await?;
    if crate::repository::discover(&repository_for_task(store, task)?).map_err(task_error)?
        != crate::repository::discover(main).map_err(task_error)?
    {
        return Err(crate::engine::Error::conflict("Task belongs to another repository").into());
    }
    if options
        .wave
        .as_deref()
        .is_some_and(|expected| Some(expected) != wave.as_ref().map(Wave::slug))
    {
        return Err(task_error(format!(
            "requested Wave does not own Task {}",
            task.identifier
        )));
    }
    validate_task_preparation(store, task).await?;
    options.validate_directive((!fetched).then_some(task))?;
    options.validate_workspace_name(task)?;
    Ok(ownership)
}

async fn validate_task_preparation(store: &SharedStore, task: &Task) -> OpsResult<()> {
    validate_preparation_status(task, task_work_status(store, task).await?)?;
    store
        .sqlite
        .validate_task_planning(task)
        .map_err(task_error)?;
    Ok(())
}

fn validate_preparation_status(task: &Task, status: WorkStatus) -> OpsResult<()> {
    match status {
        WorkStatus::Done => Err(task_error(format!(
            "Work {} is done; `lf work reopen {}` reopens planning without moving its Graph",
            task.identifier, task.identifier
        ))),
        WorkStatus::Abandoned => Err(task_error(format!(
            "Work {} is abandoned; `lf work reopen {}` reopens it without moving its Graph",
            task.identifier, task.identifier
        ))),
        WorkStatus::Ready => Ok(()),
    }
}

/// Stack the Task checked out at `worktree` on the open Task `parent`, moving
/// its PR's base, and say so. Merging the parent is the caller's sync.
pub(super) fn stack_task(
    worktree: &Path,
    parent: &str,
    managed: &ManagedTask,
) -> OpsResult<String> {
    block_on_task(async move {
        let ManagedTask::Managed { store, task } = managed.reload().await? else {
            return Err(task_error(
                "only a Task's checkout can stack on another Task",
            ));
        };
        let main = crate::git::worktrees::main_repo_root(worktree).map_err(task_error)?;
        stack_existing_task(&store, &main, &task, parent).await
    })
}

/// Record `requested` as the Task's parent and retarget its open PR there.
/// Returns the line that reports both.
async fn stack_existing_task(
    store: &SharedStore,
    main_repo: &Path,
    task: &Task,
    requested: &str,
) -> OpsResult<String> {
    fetch_task_refs(main_repo)?;
    let (parent, parent_label, note) =
        record_stack_parent(store, main_repo, task, requested).await?;
    let _mutation = lock_task_pr_mutation(task.worktree()?)?;
    let base_commit = if task
        .parent_pr_id
        .as_ref()
        .is_some_and(|id| id != &parent.id)
    {
        // The old parent's fork makes its inherited files look deleted on the
        // new parent. Compare from shared history so those files stay child work.
        let (_, upstream) = resolve_upstream_base(main_repo, &parent.branch)?;
        merge_base(task.worktree()?, "HEAD", &upstream).map_err(task_error)?
    } else {
        task.base_commit.clone()
    };
    store
        .stack_task_placement(task, &parent.id, &base_commit)
        .await
        .map_err(|error| task_error(error.to_string()))?;
    let mut line = format!("Stacked {} on {parent_label}", task.identifier);
    if let Some(note) = note {
        line.push_str(&format!("; {note}"));
    }
    let open_pr = store
        .active_task_pr(&task.id)
        .await
        .map_err(task_error)?
        .filter(|pr| pr.phase() == PrPhase::Open)
        .and_then(|pr| pr.github().map(|github| u64::from(github.number)));
    if let Some(number) = open_pr {
        crate::ops::pr::retarget_pr(task.worktree()?, number, &parent.branch).map_err(
            |error| {
                task_error(format!(
                    "{line}, but PR #{number} still targets its old base ({error}); run `gh pr edit {number} --base {}`",
                    parent.branch
                ))
            },
        )?;
        line.push_str(&format!("; PR #{number} now targets {}", parent.branch));
    }
    Ok(line)
}

/// The Task a stacked Task names, with the PR record it already has.
#[derive(Debug)]
struct StackParent {
    task: Task,
    pr: Option<TaskPr>,
}

impl StackParent {
    fn branch(&self) -> &str {
        self.pr
            .as_ref()
            .map_or(self.task.branch.as_str(), |pr| pr.branch.as_str())
    }

    /// A published branch carries review and merge requests.
    fn is_published(&self) -> bool {
        self.pr.as_ref().is_some_and(|pr| pr.publication.is_some())
    }

    /// GitHub has a PR for the branch that the store last saw open.
    fn has_open_pr(&self) -> bool {
        self.pr
            .as_ref()
            .is_some_and(|pr| pr.phase() == PrPhase::Open)
    }
}

/// One rule for every stack: the parent is a Task with a placed branch.
/// Reads only; [`record_stack_parent`] pushes its branch and records its PR.
async fn select_stack_parent(
    store: &SharedStore,
    task: &Task,
    requested: &str,
) -> OpsResult<StackParent> {
    let parent_task = store
        .get_task_by_issue(requested)
        .await
        .map_err(|error| task_error(format!("failed to read stack parent Task: {error}")))?
        .ok_or_else(|| {
            task_error(format!(
                "stack parent {requested:?} has no Task; create it with `lf task create`"
            ))
        })?;
    if parent_task.id == task.id {
        return Err(task_error("a Task cannot stack on itself"));
    }
    // Retrying retains its historical PR identity unless that PR closed without merging.
    if let Some(id) = &task.parent_pr_id {
        if let Some(pr) = store.get_task_pr(id).await.map_err(task_error)? {
            if pr.task_id == parent_task.id && pr.phase() != PrPhase::Abandoned {
                return Ok(StackParent {
                    task: parent_task,
                    pr: Some(pr),
                });
            }
        }
    }
    let pr = match store
        .active_task_pr(&parent_task.id)
        .await
        .map_err(|error| task_error(format!("failed to read stack parent PR: {error}")))?
    {
        Some(pr) if pr.phase() == PrPhase::Merged => {
            return Err(task_error(format!(
                "stack parent {requested} already merged; place this Task without --stack-on"
            )))
        }
        // A closed PR is spent: the placed branch decides, as for a parent that never published.
        Some(pr) if pr.phase() == PrPhase::Abandoned => None,
        pr => pr,
    };
    if pr.is_none() && (parent_task.worktree.is_none() || parent_task.branch.is_empty()) {
        return Err(task_error(format!(
            "stack parent {requested} has no placed branch; run `lf checkout {requested}` first"
        )));
    }
    Ok(StackParent {
        task: parent_task,
        pr,
    })
}

/// Select the parent, push its branch when origin lacks it (or an unpublished one is behind), then
/// return its PR record, recording an unpublished one when the parent has none.
/// The note says what stacking pushed, or which local commits the child leaves out.
pub(super) async fn record_stack_parent(
    store: &SharedStore,
    main_repo: &Path,
    task: &Task,
    requested: &str,
) -> OpsResult<(TaskPr, String, Option<String>)> {
    let mut parent = select_stack_parent(store, task, requested).await?;
    if parent.has_open_pr()
        && crate::git::has_origin(main_repo)?
        && !ref_exists(
            main_repo,
            &format!("refs/remotes/origin/{}", parent.branch()),
        )?
    {
        // A deleted branch may mean GitHub landed or closed the PR since our last read.
        // Reconciliation owns its mutation lock; release it before the push's lock.
        reconcile_task_pr_observation(
            store,
            &mut parent.task,
            crate::ops::pr::PrReadFreshness::Fresh,
        )
        .await?;
        parent = select_stack_parent(store, task, requested).await?;
    }
    // A retry keeps its historical parent identity for sync.
    // Its branch may already be deleted and must not be republished.
    if parent.pr.as_ref().is_some_and(TaskPr::is_settled) {
        return Ok((
            parent.pr.expect("settled parent has a PR record"),
            parent.task.identifier,
            None,
        ));
    }
    let state = stack_parent_branch(main_repo, &parent)?;
    let mut revoked = None;
    if state == StackParentBranch::Behind {
        // Only a published branch carries a merge request. Under the commit fence's
        // lock, a branch head other than the requested one revokes the request before
        // origin sees it. The push exposes the branch, so uncommitted edits keep it.
        // Callers read the parent's id and branch, never its merge request.
        let branch = parent.branch();
        let _mutation = if parent.is_published() {
            let mutation = lock_task_pr_mutation(parent.task.worktree()?)?;
            let head = rev_parse(main_repo, &format!("refs/heads/{branch}"))?;
            let stored = store
                .active_task_pr(&parent.task.id)
                .await
                .map_err(task_error)?;
            revoked = stale_merge_request(stored.as_ref(), &head);
            if revoked.is_some() {
                let checkout = parent.task.worktree()?;
                delivery::clear_task_pr_merge(store, &parent.task, checkout, true).await?;
            }
            Some(mutation)
        } else {
            None
        };
        git_output(main_repo, &["push", "--set-upstream", "origin", branch]).map_err(|error| {
            task_error(format!(
                "failed to push stack parent {}'s branch {branch} to origin: {error}",
                parent.task.identifier
            ))
        })?;
    }
    let note = state.note(&parent, "pushed").map(|pushed| match revoked {
        // Stacking changed another Task's merge request; say so where the person stacking looks.
        Some(request) => format!(
            "{} and {pushed}",
            request.note(&parent, "turned off", "withdrew")
        ),
        None => pushed,
    });
    if let Some(pr) = parent.pr {
        return Ok((pr, parent.task.identifier, note));
    }
    let pr = delivery::next_task_pr(store, &parent.task)?;
    if let Err(error) = store.insert_task_pr(&pr).await {
        // Another child may have recorded the parent first; stack on that row.
        let active = store
            .active_task_pr(&parent.task.id)
            .await
            .map_err(task_error)?
            .filter(|active| !active.is_settled())
            .ok_or_else(|| task_error(format!("failed to record stack parent PR: {error}")))?;
        return Ok((active, parent.task.identifier, note));
    }
    Ok((pr, parent.task.identifier, note))
}

/// A parent's merge request recorded for a head other than its branch's.
#[derive(Debug, Clone, Copy)]
struct StaleMergeRequest {
    number: u32,
    mode: PrMergeMode,
}

fn stale_merge_request(pr: Option<&TaskPr>, head: &str) -> Option<StaleMergeRequest> {
    let pr = pr?;
    let merge = pr.publication.as_ref()?.merge.as_ref()?;
    (merge.head_sha != head).then_some(StaleMergeRequest {
        number: pr.github()?.number,
        mode: merge.mode,
    })
}

impl StaleMergeRequest {
    /// `auto` and `user` are the verbs for each mode: done at execution, pending in a preview.
    fn note(&self, parent: &StackParent, auto: &str, user: &str) -> String {
        let request = match self.mode {
            PrMergeMode::Auto => format!("{auto} Auto"),
            PrMergeMode::User => format!("{user} the merge request"),
        };
        format!(
            "{request} on {}'s PR #{}, whose branch is no longer at the requested head,",
            parent.task.identifier, self.number
        )
    }
}

/// How the parent's local branch relates to origin's, from refs already fetched.
#[derive(Debug, PartialEq, Eq)]
enum StackParentBranch {
    /// Origin has every local commit, or there is no origin to push to.
    Current,
    /// Origin lacks the branch or is behind an unpublished one; stacking pushes it.
    Behind,
    /// A published or diverged branch stays untouched; the child uses origin's version.
    LeftOut { left_out: usize },
}

impl StackParentBranch {
    /// What stacking changes or leaves out; nothing when origin is current.
    /// `pushes` is the verb for the push: done at execution, pending in a preview.
    fn note(&self, parent: &StackParent, pushes: &str) -> Option<String> {
        let (identifier, branch) = (&parent.task.identifier, parent.branch());
        match self {
            Self::Current => None,
            Self::Behind => Some(format!(
                "{pushes} {identifier}'s branch {branch} to origin"
            )),
            Self::LeftOut { left_out } => Some(format!(
                "this Task bases on origin/{branch} and leaves out {left_out} local {identifier} commit{} not on origin; run `lf commit` in {identifier}'s checkout to include them",
                if *left_out == 1 { "" } else { "s" }
            )),
        }
    }
}

/// Errors when the branch is neither local nor on origin.
fn stack_parent_branch(main_repo: &Path, parent: &StackParent) -> OpsResult<StackParentBranch> {
    if !crate::git::has_origin(main_repo)? {
        return Ok(StackParentBranch::Current);
    }
    let branch = parent.branch();
    let local = format!("refs/heads/{branch}");
    let remote = format!("refs/remotes/origin/{branch}");
    match (
        ref_exists(main_repo, &local)?,
        ref_exists(main_repo, &remote)?,
    ) {
        (false, false) => {
            return Err(task_error(format!(
                "stack parent {}'s branch {branch} is neither local nor on origin",
                parent.task.identifier
            )))
        }
        (false, true) => return Ok(StackParentBranch::Current),
        (true, false) => return Ok(StackParentBranch::Behind),
        (true, true) => {}
    }
    // "<origin-only> <local-only>" commit counts.
    let counts = git_output(
        main_repo,
        &[
            "rev-list",
            "--left-right",
            "--count",
            &format!("{remote}...{local}"),
        ],
    )?;
    let counts: Vec<usize> = counts
        .split_whitespace()
        .map(str::parse)
        .collect::<Result<_, _>>()
        .map_err(task_error)?;
    Ok(match counts[..] {
        [_, 0] => StackParentBranch::Current,
        [0, _] if !parent.is_published() => StackParentBranch::Behind,
        [_, left_out] => StackParentBranch::LeftOut { left_out },
        _ => return Err(task_error(format!("unexpected rev-list counts {counts:?}"))),
    })
}

async fn place_prepared_task(
    store: &SharedStore,
    task_id: &loopflow_model::durable::TaskId,
    prepared: TaskPlacement,
    options: &TaskProcessOptions,
) -> OpsResult<Task> {
    let (mut task, acquisition) = loop {
        let task = store
            .get_task(task_id)
            .await
            .map_err(task_error)?
            .ok_or_else(|| task_error("Task is unavailable"))?;
        let acquisition = match &task.wave_id {
            Some(wave) => Some(super::planning_sync::lock_wave_planning(wave).await?),
            None => None,
        };
        let current = store
            .get_task(task_id)
            .await
            .map_err(task_error)?
            .ok_or_else(|| task_error("Task is unavailable"))?;
        // Refiling may have finished before this guard was acquired. Continue
        // under the current owner rather than carrying the previous Wave's lock.
        if current.wave_id == task.wave_id {
            break (current, acquisition);
        }
    };
    if matches!(
        task_work_status(store, &task).await?,
        WorkStatus::Done | WorkStatus::Abandoned
    ) {
        return Err(task_error(format!(
            "Task {} is terminal; inspect its retained history",
            task.identifier
        )));
    }
    if task.worktree.is_some() {
        restore_task_checkout(store, &task, CheckoutSource::Recorded, false).await?;
        return Ok(task);
    }
    let pr = prepared.pr(task_id);

    task = store
        .place_task(
            &task.id,
            &prepared.plan.worktree_path,
            &prepared.workspace_slug,
            &pr,
            acquisition,
        )
        .await
        .map_err(ownership_error)?;
    if let Some(direction) = options.directive.as_deref().map(str::trim) {
        append_task_comment(store, &task, direction, true)?;
    }
    // A competing reservation may have won. Restore its persisted placement
    // using the branch and scratch refs already available to placement.
    let source = if task.worktree.as_ref() == Some(&prepared.plan.worktree_path)
        && task.branch == prepared.plan.branch
    {
        CheckoutSource::Prepared(&prepared.checkout_rev)
    } else {
        CheckoutSource::Recorded
    };
    if let Err(error) = restore_task_checkout(store, &task, source, false).await {
        if let Err(event_error) = store
            .append_task_event(
                &task.id,
                &TaskEventKind::Failed {
                    error: error.to_string(),
                    resumable: true,
                },
            )
            .await
        {
            tracing::warn!(task = %task.id, %event_error, "checkout failed after placement committed; failure event did not persist");
        }
        return Err(error);
    }
    Ok(task)
}

pub(crate) async fn select_task_creation_wave(
    store: &Store,
    repo: &Path,
    wave: Option<&str>,
) -> OpsResult<Option<Wave>> {
    let Some(wave) = wave else {
        return Ok(None);
    };
    crate::work::wave::context::resolve_managed_wave(Some(store), Some(repo), Some(wave), None)
        .await
        .map(Some)
        .map_err(task_error)
}

pub fn task_create(
    repo: &Path,
    wave: Option<&str>,
    title: Option<String>,
    report: Option<String>,
    adoption: TaskAdoptionOptions,
    parent: Option<String>,
    receipt: Option<loopflow_storage::sqlite::creation::CreationIdentity>,
) -> OpsResult<Task> {
    let main = crate::git::worktrees::main_repo_root(repo).map_err(task_error)?;
    block_on_task(async {
        let store = Arc::new(super::planning_sync::planning_store().await?);
        let receipt = receipt.map(|identity| Receipt {
            identity,
            admit: None,
        });
        let task = file_task_in(
            &store, repo, &main, wave, title, report, adoption, parent, receipt,
        )
        .await?;
        super::planning_sync::sync_after_save(
            &store,
            &main.to_string_lossy(),
            Some(&ActionOwner::Task(task.id.clone())),
        )
        .await;
        store
            .get_task(&task.id)
            .await
            .map_err(task_error)?
            .ok_or_else(|| task_error("Created Task is missing"))
    })
}

/// File the Task with its Graph and primary conversation in one transaction,
/// from retained planning and with no network. Planning exchange follows the
/// answer (`sync_admitted`); the conversation makes the checkout.
#[allow(clippy::too_many_arguments)]
pub fn admit_task(
    repo: &Path,
    wave: Option<&str>,
    title: Option<String>,
    request: Option<String>,
    adoption: TaskAdoptionOptions,
    parent: Option<String>,
    graph: Option<crate::task_graph::CapturedGraph>,
    receipt: loopflow_storage::sqlite::creation::CreationIdentity,
    merges: fn(&[String]) -> bool,
) -> OpsResult<Task> {
    let main = crate::git::worktrees::main_repo_root(repo).map_err(task_error)?;
    block_on_task(async {
        let store = Arc::new(super::planning_sync::planning_store().await?);
        let admit = Admit {
            graph,
            merges,
            request: request.clone(),
        };
        let receipt = Receipt {
            identity: receipt,
            admit: Some(admit),
        };
        file_task_in(
            &store,
            repo,
            &main,
            wave,
            title,
            request,
            adoption,
            parent,
            Some(receipt),
        )
        .await
    })
}

/// Planning exchange and the assignee check for a Task filed by `admit_task`
/// and claimed here. Failures are logged; the Task and its conversation stand.
pub(crate) fn sync_admitted(main: &Path, task: &loopflow_model::durable::TaskId) {
    let synced = block_on_task(async {
        let store = Arc::new(super::planning_sync::planning_store().await?);
        super::task_ownership::sync_claim(&store, main, task).await;
        // The next Task's base and ready checkout start from this fetch.
        if let Err(error) = crate::git::integration_base(main)
            .and_then(|base| crate::git::fetch_tracking_ref(main, &base))
        {
            tracing::warn!(%error, "default branch fetch after creation failed");
        }
        Ok(())
    });
    if let Err(error) = synced {
        tracing::warn!(%task, %error, "planning sync after creation failed");
    }
}

/// A creation's receipt, and for a started one what its admission commits.
struct Receipt {
    identity: loopflow_storage::sqlite::creation::CreationIdentity,
    admit: Option<Admit>,
}

struct Admit {
    merges: fn(&[String]) -> bool,
    graph: Option<crate::task_graph::CapturedGraph>,
    request: Option<String>,
}

/// The receipt a creation commits with its Task, and for a started one the
/// Graph and conversation: `existing` is an adopted Task, else the new Task
/// `id` in `wave`.
#[allow(clippy::too_many_arguments)]
async fn creation_record(
    store: &SharedStore,
    main: &Path,
    existing: Option<&Task>,
    id: &loopflow_model::durable::TaskId,
    title: &str,
    wave: Option<&str>,
    source: &adoption::Source,
    receipt: Option<Receipt>,
) -> OpsResult<Option<loopflow_storage::sqlite::creation::TaskCreationRecord>> {
    let Some(Receipt { identity, admit }) = receipt else {
        return Ok(None);
    };
    let Some(admit) = admit else {
        return Ok(Some(
            loopflow_storage::sqlite::creation::TaskCreationRecord {
                identity,
                admission: None,
            },
        ));
    };
    let taken = match existing {
        Some(task) => crate::store::task_work::task_graph_row(&store.sqlite, &task.id)
            .map_err(task_error)?
            .is_some(),
        None => false,
    };
    let graph = match (taken, admit.graph) {
        (true, _) => None,
        (false, Some(graph)) => Some(graph),
        (false, None) => {
            let scope = existing.map(|task| task.id.as_str()).or(wave);
            let resolved = crate::config::resolved(Some(main), scope).map_err(task_error)?;
            Some(definitions::DefinitionRoot::Checkout(main).load_default(&resolved)?)
        }
    };
    let chosen = match (source.conversation(store, id)?, existing) {
        (Some(session), _) => Some(session),
        (None, Some(task)) => crate::ops::session::primary::task_conversation(store, &task.id)
            .await
            .map_err(|error| task_error(format!("{error:#}")))?,
        (None, None) => None,
    };
    let session = match chosen {
        Some(session) => session,
        None => {
            let mut session = crate::session::LfSession {
                task_id: Some(id.clone()),
                work_source: Some(crate::session::WorkSource::Declared),
                request: admit.request,
                ..crate::session::conversation(main, "task/session", title.to_string(), wave)?
            };
            crate::store::sessions::discover_session_repo(&mut session).map_err(task_error)?;
            session
        }
    };
    let admission = loopflow_storage::sqlite::creation::TaskAdmission {
        graph: graph
            .map(|graph| serde_json::to_string(&graph.for_admission(admit.merges)))
            .transpose()
            .map_err(task_error)?,
        session,
        caller: crate::journal::current_lf_process_id(),
    };
    Ok(Some(
        loopflow_storage::sqlite::creation::TaskCreationRecord {
            identity,
            admission: Some(admission),
        },
    ))
}

#[allow(clippy::too_many_arguments)]
async fn file_task_in(
    store: &SharedStore,
    repo: &Path,
    main: &Path,
    wave: Option<&str>,
    title: Option<String>,
    report: Option<String>,
    adoption: TaskAdoptionOptions,
    parent: Option<String>,
    receipt: Option<Receipt>,
) -> OpsResult<Task> {
    let input = resolve_task_create_input(title.as_deref(), report.as_deref())?;
    let source = adoption::resolve_source(store, repo, &adoption).await?;
    let parent_named = parent.is_some();
    let parent = match parent.as_deref() {
        None | Some("none") => None,
        Some(named) => {
            let selected = store
                .sqlite
                .work_at(&main.to_string_lossy(), named)
                .map_err(task_error)?;
            match selected {
                Some(work) => Some(
                    store
                        .get_task(&loopflow_model::durable::TaskId::from_raw(
                            work.id.to_string(),
                        ))
                        .await
                        .map_err(task_error)?
                        .ok_or_else(|| task_error("parent Work is missing"))?,
                ),
                None => Some(resolve_parent_task(store, named).await?),
            }
        }
    };
    if let Some(task) = source.task.as_ref() {
        if parent_named && task.parent_task_id.as_ref() != parent.as_ref().map(|p| &p.id) {
            return Err(task_error(format!(
                "{} already exists; use `lf work update {} --parent <parent|none>` to change its parent",
                task.identifier, task.identifier
            )));
        }
        if let Some(selected) = select_task_creation_wave(store, main, wave).await? {
            if task.wave_id.as_ref() != Some(selected.id()) {
                return Err(task_error(format!(
                    "{} already belongs to different planning; file separate Work without --session or --worktree",
                    task.identifier,
                )));
            }
        }
        let receipt = creation_record(
            store,
            main,
            Some(task),
            &task.id,
            &task.title,
            None,
            &source,
            receipt,
        )
        .await?;
        let id = task.id.clone();
        let task = adoption::save(store, main, id, None, source, None, receipt).await?;
        return store
            .get_task(&task.id)
            .await
            .map_err(task_error)?
            .ok_or_else(|| task_error("Promoted Task is missing"));
    }
    if let Some(name) = wave {
        let locator = crate::work::wave::discover(main, name).map_err(task_error)?;
        if store
            .get_wave_at(&locator)
            .await
            .map_err(task_error)?
            .is_none()
        {
            let _lifecycle = super::wave_lifecycle::recovery::lock_async(main).await?;
            super::wave_lifecycle::add_local(store, main, name, None).await?;
        }
    }
    let repository_id =
        crate::repository::location::ensure_repository(&store.sqlite, &main.to_string_lossy())
            .map_err(task_error)?;
    let parent_wave = parent
        .as_ref()
        .filter(|parent| parent.repository_id == repository_id)
        .and_then(|parent| parent.wave_id.as_ref());
    let selected = match (wave, parent_wave) {
        (None, Some(id)) => store.get_wave(id).await.map_err(task_error)?,
        _ => select_task_creation_wave(store, main, wave).await?,
    };
    let wave_slug = selected.as_ref().map(|wave| wave.slug().to_string());
    let acquisition = match &selected {
        Some(wave) => Some(super::planning_sync::lock_wave_planning(wave.id()).await?),
        None => None,
    };
    let creation = loopflow_storage::work::task::NewTask {
        due_date: None,
        id: loopflow_model::durable::TaskId::new(),
        repository_id,
        project_id: None,
        parent_task_id: parent.map(|parent| parent.id),
        title: input.title,
        description: input.report,
    };
    let receipt = creation_record(
        store,
        main,
        None,
        &creation.id,
        &creation.title,
        wave_slug.as_deref(),
        &source,
        receipt,
    )
    .await?;
    let task = adoption::save(
        store,
        main,
        creation.id.clone(),
        Some((creation, selected.map(|wave| wave.id().clone()))),
        source,
        acquisition,
        receipt,
    )
    .await?;
    store
        .get_task(&task.id)
        .await
        .map_err(task_error)?
        .ok_or_else(|| task_error("Created Task is missing"))
}

pub(crate) async fn resolve_parent_task(store: &SharedStore, named: &str) -> OpsResult<Task> {
    let unknown = || task_error(format!("--parent names an unknown Work: {named}"));
    let id = crate::store::children::resolve_task_id(&store.sqlite, named, None)
        .map_err(task_error)?
        .ok_or_else(unknown)?;
    store
        .get_task(&id)
        .await
        .map_err(task_error)?
        .ok_or_else(unknown)
}

pub fn resolve_task_create_input(
    explicit_title: Option<&str>,
    piped_report: Option<&str>,
) -> OpsResult<TaskCreateInput> {
    let report = piped_report
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let title = explicit_title
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let title =
        match (title, report) {
            (Some(title), _) => title.to_string(),
            (None, Some(report)) => {
                let first_line = report
                    .lines()
                    .map(str::trim)
                    .find(|line| !line.is_empty())
                    .expect("non-empty report has a meaningful line");
                truncate_task_title(first_line, 100)
            }
            (None, None) => return Err(invalid(
                "Work needs a title or piped text. Use `lf work create --title <title>` or `pbpaste | lf work create`.",
            )),
        };
    let report = report
        .filter(|report| explicit_title.is_some() || *report != title)
        .unwrap_or_default()
        .to_string();
    Ok(TaskCreateInput { title, report })
}

fn truncate_task_title(value: &str, max_chars: usize) -> String {
    if value.chars().count() <= max_chars {
        return value.to_string();
    }
    let mut title = value.chars().take(max_chars - 1).collect::<String>();
    title.push('…');
    title
}

/// Current launch preferences at the Task checkout, with no saved Task agent.
/// Your own settings are found from `repository`, so they hold for a Task
/// whose checkout is gone.
pub fn resolve_task_agent(
    worktree: &Path,
    repository: &Path,
    wave: Option<&str>,
) -> OpsResult<crate::config::Agent> {
    let shared = crate::config::resolved_for_task(worktree, repository, wave)?;
    Ok(crate::config::Agent::parse(shared.config.agent()?)?)
}

fn task_configuration_refusal(task: &Task, repository: &Path) -> Option<String> {
    let worktree = task.worktree.as_deref()?;
    // Each Graph step can select its own agent.
    match resolve_task_agent(worktree, repository, Some(task.id.as_str())) {
        Ok(_) | Err(OpsError::Load(crate::error::LoadError::AgentSelection)) => None,
        Err(error) => Some(error.to_string()),
    }
}

/// A non-resumable failure in the latest event prevents a new start.
pub fn task_event_process_refusal(
    event: Option<&loopflow_storage::work::task::TaskEvent>,
) -> Option<&str> {
    match event.map(|event| &event.kind) {
        Some(TaskEventKind::Failed {
            error,
            resumable: false,
        }) => Some(error),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskWorktreeBlocker {
    pub initializing: bool,
    pub reason: String,
}

const TASK_WORKTREE_INITIALIZATION_GRACE: time::Duration = time::Duration::minutes(5);

pub(crate) async fn task_worktree_blocker(
    store: &SharedStore,
    task: &Task,
) -> OpsResult<Option<TaskWorktreeBlocker>> {
    if task.worktree.is_none() {
        return Ok(None);
    }
    let event = store
        .latest_task_event(&task.id)
        .await
        .map_err(|error| task_error(format!("failed to read Task worktree state: {error}")))?;
    task_worktree_blocker_after(task, event.as_ref())
}

/// `task_worktree_blocker` for a Task whose latest event is already read.
pub fn task_worktree_blocker_after(
    task: &Task,
    latest: Option<&loopflow_storage::work::task::TaskEvent>,
) -> OpsResult<Option<TaskWorktreeBlocker>> {
    if task.worktree.is_none() {
        return Ok(None);
    }
    if let Some(event) = latest {
        if let TaskEventKind::WorktreeInitializing { branch, path, .. }
        | TaskEventKind::CheckoutInitializing { branch, path, .. } = &event.kind
        {
            let initializing = event.created_at + TASK_WORKTREE_INITIALIZATION_GRACE
                > time::OffsetDateTime::now_utc();
            let reason = if initializing {
                format!(
                    "Task {} is initializing worktree {path} on branch {branch:?}; no body is expected until placement completes",
                    task.identifier
                )
            } else {
                format!(
                    "Task {} worktree initialization did not complete at {path} on branch {branch:?}; finish or restore that exact path before `lf run {}`; Task identity and PR history are unchanged",
                    task.identifier, task.identifier
                )
            };
            return Ok(Some(TaskWorktreeBlocker {
                initializing,
                reason,
            }));
        }
    }
    if task.worktree()?.exists() {
        return Ok(None);
    }
    let branch = format!(" on branch {:?}", task.branch);
    Ok(Some(TaskWorktreeBlocker {
        initializing: false,
        reason: format!(
            "Task {} worktree {} is missing; restore that exact path{branch} before `lf run {}`; Task identity and PR history are unchanged",
            task.identifier,
            task.worktree()?.display(),
            task.identifier,
        ),
    }))
}

/// The Task whose checkout is the Git worktree holding `dir`. A worktree
/// nested inside another Task's checkout has no owner until a Task adopts it.
pub(crate) async fn checkout_owner(store: &SharedStore, dir: &Path) -> OpsResult<Option<Task>> {
    match store.sqlite.task_checkout_owner(dir).map_err(task_error)? {
        Some(id) => store.get_task(&id).await.map_err(task_error),
        None => Ok(None),
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct TaskStatus {
    pub sync: Option<loopflow_storage::planning_sync::TrackerSync>,
    pub task: Option<Task>,
    pub tracker_state: crate::store::TrackerState,
    #[serde(rename = "plan_error")]
    pub planning_error: Option<String>,
    #[serde(rename = "plan_stale")]
    pub planning_stale: bool,
    pub execution: Option<TaskSnapshot>,
    pub ownership: Option<loopflow_model::durable::TaskOwnership>,
    /// Its Sessions, Graphs and Workflow; `null` for an unregistered Task.
    pub overview: Option<crate::task_work::TaskOverview>,
    /// `graph.run.get` for each of `overview`'s Graphs, in order.
    pub graph_processes: Vec<crate::durable::GraphProcessDetail>,
    pub comments: Option<loopflow_model::comment::TaskComments>,
}

pub fn task_status(
    repo: &Path,
    issue: Option<&str>,
    merges: fn(&[String]) -> bool,
) -> OpsResult<TaskStatus> {
    if issue.is_some_and(|issue| issue.trim().is_empty()) {
        return Err(task_error("Work selector cannot be empty"));
    }
    block_on_task(async {
        let store = task_store().await?;
        super::tracker_events::sync_repository(&store, &repo.to_string_lossy()).await;
        let mut task = match issue {
            Some(issue) => match repository_root_work(&store.sqlite, repo, issue)? {
                Some(root) => Some(root),
                None => super::planning_sync::find_task(&store, &repo.to_string_lossy(), issue)?,
            },
            None => Some(
                checkout_owner(&store, repo)
                    .await?
                    .ok_or_else(|| task_error("this checkout has no Work"))?,
            ),
        };
        if issue.is_none() {
            if let Some(task) = &task {
                if store.sqlite.task_deleted(task).map_err(task_error)? {
                    return Err(task_error("this checkout's Work was deleted. Use its Work identifier to read its history."));
                }
            }
        }
        let inspection = if task.is_none()
            && crate::ops::tracker::local_tracker(&store.sqlite, repo)
                == Some(loopflow_storage::planning_sync::TrackerKind::Linear)
        {
            let selector = issue.ok_or_else(|| task_error("this checkout has no Work"))?;
            let read = super::linear::inspect_task_planning_async(
                repo,
                selector,
                super::linear::LinearRefresh::Auto,
            )
            .await?;
            task = super::planning_sync::find_task(&store, &repo.to_string_lossy(), selector)?;
            Some(read)
        } else {
            None
        };
        let planning_error = inspection
            .as_ref()
            .and_then(|read| read.refresh_error.clone());
        let mut result = match (task, inspection) {
            (Some(task), _) => registered_task_status(&store, task, merges).await?,
            (None, inspection) => {
                let mut result = TaskStatus {
                    sync: None,
                    task: None,
                    tracker_state: crate::store::TrackerState {
                        state: crate::store::PlanningState::Unavailable,
                        synced_at: None,
                    },
                    planning_error: None,
                    planning_stale: false,
                    execution: None,
                    ownership: None,
                    overview: None,
                    graph_processes: Vec::new(),
                    comments: None,
                };
                if let Some(read) = inspection {
                    // An unmapped issue can still supply tracker state.
                    result.tracker_state.state = read.issue_state.state;
                    result.tracker_state.synced_at = read.issue_state.observed_at;
                }
                result
            }
        };
        if planning_error.is_some() {
            result.planning_error = planning_error;
            if result.tracker_state.state == crate::store::PlanningState::Available {
                result.tracker_state.state = crate::store::PlanningState::Unavailable;
            }
        }
        result.planning_stale = planning_stale(&result);
        Ok(result)
    })
}

/// `lf task status <id> --watch`: what the store records for `selector` now,
/// without the planning exchange the one-shot read starts first.
pub async fn read_task_status(
    store: &SharedStore,
    repo: &Path,
    selector: &str,
    merges: fn(&[String]) -> bool,
) -> OpsResult<TaskStatus> {
    registered_task_status(
        store,
        registered_task(&store.sqlite, repo, selector)?,
        merges,
    )
    .await
}

pub fn registered_task(store: &SqliteStore, repo: &Path, selector: &str) -> OpsResult<Task> {
    if let Some(root) = repository_root_work(store, repo, selector)? {
        return Ok(root);
    }
    crate::store::children::resolve_task_id(store, selector, Some(&repo.to_string_lossy()))
        .and_then(|id| id.map(|id| store.task(&id)).transpose())
        .map_err(task_error)?
        .flatten()
        .ok_or_else(|| {
            crate::engine::Error::new(
                crate::engine::ErrorCode::NotFound,
                format!("Work {selector:?} is not registered"),
            )
            .with(serde_json::json!({ "task": selector }))
            .into()
        })
}

pub fn repository_root_work(
    store: &SqliteStore,
    repo: &Path,
    selector: &str,
) -> OpsResult<Option<Task>> {
    let Ok(id) = selector.parse::<loopflow_model::durable::RepositoryId>() else {
        return Ok(None);
    };
    let canonical = crate::repository::discover(repo).map_err(task_error)?;
    let root = store
        .repository_id(&canonical.to_string())
        .map_err(task_error)?;
    // This selector is scoped to the checkout's selected plan.
    if root.as_ref() != Some(&id) {
        return Ok(None);
    }
    Ok(store
        .task(&loopflow_model::durable::TaskId::from_raw(id.as_str()))
        .map_err(task_error)?
        .filter(|task| task.id.as_str() == task.repository_id.as_str()))
}

pub async fn registered_task_status(
    store: &SharedStore,
    mut task: Task,
    merges: fn(&[String]) -> bool,
) -> OpsResult<TaskStatus> {
    let tracker_state = store
        .sqlite
        .task_tracker_state(&task.id)
        .map_err(task_error)?;
    let (overview, graph_processes) =
        crate::store::task_work::task_overview(&store.sqlite, &task.id, merges)
            .map_err(task_error)?;
    let ownership =
        crate::store::ownership::task_ownership(&store.sqlite, &task.id).map_err(task_error)?;
    let local = store.local_machine().await.map_err(task_error)?.id;
    if ownership.owner_elsewhere(&local).is_some() {
        task.worktree = None;
    }
    let mut result = TaskStatus {
        sync: Some(store.task_tracker_sync(&task.id).map_err(task_error)?),
        tracker_state,
        planning_error: None,
        planning_stale: false,
        execution: Some(snapshot::snapshot_here(store, task.clone(), local, merges).await?),
        ownership: Some(ownership),
        overview: Some(overview),
        graph_processes,
        comments: Some(store.task_comments(&task.id).map_err(task_error)?),
        task: Some(task),
    };
    result.planning_stale = planning_stale(&result);
    Ok(result)
}

fn planning_stale(status: &TaskStatus) -> bool {
    status.tracker_state.state != crate::store::PlanningState::Available
        || status
            .tracker_state
            .synced_at
            .is_some_and(|at| crate::observe::deadline(at + super::linear::LINEAR_SOFT_STALE_SECS))
}

/// Sessions copied here from rented Machines this Task ran on.
pub fn task_copied_sessions(
    task: &loopflow_model::durable::TaskId,
) -> OpsResult<Vec<crate::machine_records::CopiedSession>> {
    block_on_task(async {
        let store = task_store().await?;
        crate::store::machines::copied_sessions(&store.sqlite, Some(task), None, None)
            .map_err(task_error)
    })
}

#[derive(Debug)]
pub struct TaskCompletion {
    pub task: Task,
    /// The address it had while open; ending frees its name.
    pub label: String,
    pub children: Vec<loopflow_storage::sqlite::children::ChildCompletion>,
    /// Where rehomed children moved; `None` when they became top-level.
    pub rehomed_to: Option<Task>,
}

/// Complete the Task without moving its Graph. Open children need a policy;
/// every refusal writes nothing. A leaf whose PR has not merged keeps a
/// pending request that completes it once the merge is seen.
pub fn task_complete(
    repo: &Path,
    issue: &str,
    note: Option<&str>,
    children: Option<loopflow_storage::sqlite::children::ChildPolicy>,
) -> OpsResult<TaskCompletion> {
    use loopflow_storage::sqlite::children::ChildPolicy;

    block_on_task(async {
        let (store, mut task) = resolve_saved_task(repo, None, issue).await?;
        let label = store.sqlite.work_label(&task.id).map_err(task_error)?;
        let done = |task| TaskCompletion {
            task,
            label: label.clone(),
            children: Vec::new(),
            rehomed_to: None,
        };
        match task_work_status(&store, &task).await? {
            WorkStatus::Done => return Ok(done(task)),
            WorkStatus::Abandoned => {
                return Err(refused(format!(
                    "{label} is abandoned; `lf work reopen {label}` before completing it"
                )))
            }
            WorkStatus::Ready => {}
        }
        let open = store
            .sqlite
            .open_task_child_count(&task.id)
            .map_err(task_error)?;
        if open > 0 && children.is_none() {
            return Err(refused(open_children_refusal(&store, &task)?));
        }
        // A manual merge may have landed since the last status read.
        let mut pr = store.active_task_pr(&task.id).await.map_err(task_error)?;
        let mut refusal = None;
        if pr
            .as_ref()
            .is_some_and(|pr| pr.publication.is_some() && pr.phase() != PrPhase::Merged)
        {
            pr = reconcile_task_pr_observation(
                &store,
                &mut task,
                crate::ops::pr::PrReadFreshness::Fresh,
            )
            .await?;
            if let Observation::Degraded { reason, .. } = &task.observation {
                refusal = Some(reason.clone());
            }
        }
        if let Some(refusal) = refusal.or_else(|| completion_refusal(pr.as_ref(), &label)) {
            if open > 0 || children.is_some() {
                return Err(refused(refusal));
            }
            // A leaf waits for its merge, as a Graph's `end` does.
            if let Some(request) = store
                .sqlite
                .request_task_completion(&task.id, note)
                .map_err(task_error)?
            {
                store
                    .sqlite
                    .fail_task_completion(&task.id, request, &refusal)
                    .map_err(task_error)?;
            }
            return Err(task_error(refusal));
        }
        if open > 0 && children == Some(ChildPolicy::Abandon) {
            if let Some(refusal) = live_abandon_refusal(&store, &task)? {
                return Err(refused(refusal));
            }
        }
        let completion = store
            .sqlite
            .complete_task_now(&task, note, children)
            .map_err(completion_error)?;
        task = store
            .get_task(&task.id)
            .await
            .map_err(task_error)?
            .ok_or_else(|| task_error("completed Task is missing"))?;
        settle_children(&store, &completion.children).await;
        finish_completion(&store, &task).await?;
        Ok(TaskCompletion {
            task,
            label,
            children: completion.children,
            rehomed_to: completion.rehomed_to,
        })
    })
}

/// Input refused before anything was written.
fn invalid(message: &str) -> OpsError {
    OpsError::Refused(crate::engine::Error::new(
        crate::engine::ErrorCode::Invalid,
        message,
    ))
}

/// A completion refusal: nothing was written, so a served client may retry.
fn refused(message: impl Into<String>) -> OpsError {
    OpsError::Refused(crate::engine::Error::conflict(message))
}

fn completion_error(error: loopflow_storage::StoreError) -> OpsError {
    use loopflow_storage::StoreError;
    match error {
        StoreError::InvalidData(reason) | StoreError::InvalidAuthority(reason) => refused(reason),
        other => task_error(other),
    }
}

/// Why bare completion refuses: the open tree, then both choices.
fn open_children_refusal(store: &SharedStore, task: &Task) -> OpsResult<String> {
    use loopflow_storage::sqlite::children::OpenDescendant;

    /// One row per descendant: indented identifier, title, standing.
    fn rows(
        store: &SqliteStore,
        descendants: &[OpenDescendant],
        depth: usize,
        into: &mut Vec<[String; 3]>,
    ) -> OpsResult<()> {
        for descendant in descendants {
            let pr = descendant.pr.as_ref().and_then(|pr| {
                pr.github()
                    .map(|github| format!("#{} {}", github.number, pr.phase().as_str()))
            });
            let step = descendant.step.as_ref().map(|step| format!("at {step}"));
            let running = (descendant.state == TaskState::Moving).then_some("running");
            let standing = pr
                .as_deref()
                .into_iter()
                .chain(running)
                .chain(step.as_deref())
                .collect::<Vec<_>>()
                .join(", ");
            into.push([
                format!(
                    "{}{}",
                    "  ".repeat(depth),
                    store.work_label(&descendant.task.id).map_err(task_error)?
                ),
                descendant.task.title.clone(),
                if standing.is_empty() {
                    descendant.state.label().to_string()
                } else {
                    standing
                },
            ]);
            rows(store, &descendant.children, depth + 1, into)?;
        }
        Ok(())
    }
    let descendants = store
        .sqlite
        .open_descendants(&task.id)
        .map_err(task_error)?;
    let destination = store
        .sqlite
        .rehome_destination(&task.id)
        .map_err(task_error)?;
    let id = store.sqlite.work_label(&task.id).map_err(task_error)?;
    let open = descendants.len();
    let mut text = vec![format!(
        "{} has {open} open {}; say what happens to {}:",
        id,
        if open == 1 { "child" } else { "children" },
        if open == 1 { "it" } else { "them" },
    )];
    let mut tree = Vec::new();
    rows(&store.sqlite, &descendants, 1, &mut tree)?;
    let width = |column: usize| {
        tree.iter()
            .map(|row| row[column].chars().count())
            .max()
            .unwrap_or(0)
    };
    let (lead, title) = (width(0), width(1));
    text.extend(
        tree.iter()
            .map(|[id, name, standing]| format!("{id:<lead$}  {name:<title$}  {standing}")),
    );
    let rehome = match destination {
        Some(destination) => format!(
            "direct children move up to {} and stay open",
            store
                .sqlite
                .work_label(&destination.id)
                .map_err(task_error)?
        ),
        None => "direct children move to the repository root".to_string(),
    };
    text.push(format!(
        "  lf work complete {id} --children rehome    # {rehome}"
    ));
    text.push(format!(
        "  lf work complete {id} --children abandon   # merged descendants done, the rest abandoned"
    ));
    Ok(text.join("\n"))
}

/// Why `--children abandon` refuses: any descendant it would abandon with live
/// work. A conversation idle in its held terminal is not live; abandoning closes it.
fn live_abandon_refusal(store: &SharedStore, task: &Task) -> OpsResult<Option<String>> {
    use loopflow_storage::sqlite::children::OpenDescendant;

    fn walk(
        store: &SharedStore,
        descendants: &[OpenDescendant],
        into: &mut Vec<(String, String)>,
    ) -> OpsResult<()> {
        for descendant in descendants {
            let merged = descendant
                .pr
                .as_ref()
                .is_some_and(|pr| pr.phase() == PrPhase::Merged);
            if !merged {
                let work = store
                    .sqlite
                    .task_open_work(&descendant.task.id)
                    .map_err(task_error)?;
                for (work, _) in crate::ops::task_execution::unresolved_work(&store.sqlite, &work)?
                {
                    let idle = match work.held_terminal() {
                        Some(terminal) => store
                            .sqlite
                            .terminal_retention(terminal)
                            .map_err(task_error)?
                            .is_none(),
                        None => false,
                    };
                    if !idle {
                        into.push((
                            store
                                .sqlite
                                .work_label(&descendant.task.id)
                                .map_err(task_error)?,
                            work.label(),
                        ));
                    }
                }
            }
            walk(store, &descendant.children, into)?;
        }
        Ok(())
    }
    let descendants = store
        .sqlite
        .open_descendants(&task.id)
        .map_err(task_error)?;
    let mut blocked = Vec::new();
    walk(store, &descendants, &mut blocked)?;
    if blocked.is_empty() {
        return Ok(None);
    }
    let mut running: Vec<&str> = blocked.iter().map(|(id, _)| id.as_str()).collect();
    // `walk` emits all blockers for one descendant consecutively.
    running.dedup();
    let interrupt = running
        .iter()
        .map(|id| format!("`lf work interrupt {id}`"))
        .collect::<Vec<_>>()
        .join(", ");
    let lines = blocked
        .iter()
        .map(|(id, work)| format!("  {id} is running: {work}"));
    Ok(Some(
        std::iter::once(format!(
            "{} {} still running; stop with {interrupt} or use --children rehome:",
            running.join(", "),
            if running.len() == 1 { "is" } else { "are" },
        ))
        .chain(lines)
        .collect::<Vec<_>>()
        .join("\n"),
    ))
}

/// Follow-ups for children a completion settled. Each child is already
/// settled; a failed follow-up is reported and retried by later passes.
async fn settle_children(
    store: &SharedStore,
    children: &[loopflow_storage::sqlite::children::ChildCompletion],
) {
    use loopflow_storage::sqlite::children::ChildOutcome;

    let mut settled = children.iter().collect::<Vec<_>>();
    while let Some(child) = settled.pop() {
        settled.extend(&child.children);
        let result = match child.outcome {
            ChildOutcome::Done => retirement::schedule(store, &child.task).await,
            ChildOutcome::Rehomed => continue,
            ChildOutcome::Abandoned => lifecycle::finish_abandon(store, &child.task, false).await,
        };
        if let Err(error) = result {
            crate::journal::request::diagnostic(format_args!(
                "{} was settled; follow-up failed: {error}",
                child.task.identifier
            ));
        }
    }
}

pub fn task_reopen(issue: &str, note: Option<&str>) -> OpsResult<Task> {
    block_on_task(async {
        let store = task_store().await?;
        let unavailable = || task_error(format!("Task {issue} is unavailable"));
        let id = store
            .sqlite
            .resolve_task_id(issue, None)
            .map_err(task_error)?
            .ok_or_else(unavailable)?;
        let _retirement = retirement::lock(&id)?;
        let task = store
            .get_task(&id)
            .await
            .map_err(task_error)?
            .ok_or_else(unavailable)?;
        let repo = repository_for_task(&store, &task)?;
        let task = store
            .sqlite
            .reopen_task(&task.id, note)
            .map_err(task_error)?;
        super::planning_sync::sync_after_save(
            &store,
            &repo.to_string_lossy(),
            Some(&ActionOwner::Task(task.id.clone())),
        )
        .await;
        Ok(task)
    })
}

/// Prepare the Task's conversation beside work that does not open it here:
/// `lf run` and `lf work checkout`. This records the
/// conversation for a later opening. Best-effort.
pub fn prepare_conversation_beside(task: &Task) {
    let prepared = block_on_task(async {
        let store = task_store().await?;
        let worktree = task.worktree().map_err(task_error)?.clone();
        crate::ops::session::primary::ensure_task(&store, &worktree, task.id.as_str(), None)
            .await
            .map_err(task_error)?;
        Ok(())
    });
    if let Err(error) = prepared {
        tracing::warn!(task = %task.identifier, %error, "Task conversation was not prepared");
    }
}

/// Exchange a repository's plan and report the number of unsent records.
pub fn sync_plan(repo: &Path) -> OpsResult<String> {
    block_on_task(async move {
        let Some(store) = open_existing_store().await.map_err(task_error)? else {
            return Ok("nothing unsent".to_owned());
        };
        let repo = crate::repository::discover(repo).map_err(task_error)?;
        sync_hub_plan(&store, repo.as_path())?;
        carrier_status(&store, &repo.to_string())
    })
}

fn sync_hub_plan(store: &Store, repo: &Path) -> OpsResult<()> {
    super::plan_hub::sync(&store.sqlite, repo).map_err(|error| task_error(format!("{error:#}")))
}

/// `lf work link sync` on the hub: exchange the Task with its tracker now. Linear
/// and Asana look for every sent action and resend what the tracker lacks.
pub fn task_sync(repo: &Path, issue: &str) -> OpsResult<String> {
    block_on_task(async move {
        let repository = crate::repository::discover(repo).map_err(task_error)?;
        let root = repository.as_path();
        let Some(store) = existing_task_store().await? else {
            let tracker = super::tracker::configured_tracker(root)
                .map_err(task_error)?
                .ok_or_else(|| task_not_found(issue))?;
            let provider = tracker.as_str().parse().map_err(task_error)?;
            return Err(super::linear::missing_credential(provider));
        };

        let repo = root.to_string_lossy();
        let lookup = || store.sqlite.work_at(&repo, issue).map_err(task_error);
        let work = match lookup()? {
            Some(work) => work,
            None => {
                fetch_from_tracker(root, issue, super::linear::LinearRefresh::Force).await?;
                lookup()?.ok_or_else(|| task_not_found(issue))?
            }
        };
        let Some(tracker) = super::tracker::local_tracker(&store.sqlite, root) else {
            return Ok(format!("{}: nothing unsent", work.identifier));
        };
        let id = work.id;
        let task = store
            .sqlite
            .task(&loopflow_model::durable::TaskId::from_raw(id.as_str()))
            .map_err(task_error)?
            .ok_or_else(|| task_error("Task is missing"))?;
        let owns_project = store
            .sqlite
            .work_project(&id, tracker)
            .map_err(task_error)?
            .is_some();
        let area = task.tracker_id.is_none() && work.short_name.is_some();
        if owns_project || area {
            super::tracker_events::refresh_repository(
                &store,
                &repo,
                super::tracker::drain::Scope::First(&ActionOwner::Project(id.clone())),
            )
            .await;
            if owns_project && tracker == loopflow_storage::planning_sync::TrackerKind::Linear {
                super::linear::refresh_work_inventory(&store, &repo, id).await?;
            }
            if area {
                return Ok(format!("{}: refreshed planning", task.identifier));
            }
        } else if tracker == loopflow_storage::planning_sync::TrackerKind::Linear {
            // A held issue can need a new assignee write even with an empty queue.
            let (local, ownership) = store
                .sqlite
                .saved_task_ownership(&task.id)
                .map_err(task_error)?;
            if ownership
                .owner
                .is_some_and(|holder| holder.machine.id == Some(local))
            {
                super::tracker_events::try_check_scope(&store, &repo, 0).await;
            }
        }
        sync_tracked_task(&store, &repo, &task, tracker).await
    })
}

async fn sync_tracked_task(
    store: &Store,
    repo: &str,
    task: &Task,
    tracker: loopflow_storage::planning_sync::TrackerKind,
) -> OpsResult<String> {
    let project = store
        .sqlite
        .inherited_project(&task.id, tracker)
        .map_err(task_error)?
        .map(ActionOwner::Project);
    let owner = ActionOwner::Task(task.id.clone());
    for owner in project.iter().chain([&owner]) {
        super::tracker::drain::drain_repository(
            store,
            repo,
            super::tracker::drain::Scope::Only(owner),
            None,
        )
        .await?;
    }
    let saved = store
        .get_task(&task.id)
        .await
        .map_err(task_error)?
        .ok_or_else(|| task_error("Task is missing"))?;
    if saved.tracker_id.is_none() {
        let sync = store.task_tracker_sync(&saved.id).map_err(task_error)?;
        let reason = sync
            .actions
            .iter()
            .find_map(|action| action.error.as_deref())
            .map(|error| format!(": {error}"))
            .unwrap_or_default();
        return Err(task_error(format!(
            "Task publication to {} remains pending{reason}",
            tracker.display_name()
        )));
    }
    synced(store, &task.id).await
}

/// What `lf work link sync` prints once the exchange ran: each open action and recent retirement, else
/// that the Task is in sync.
async fn synced(store: &Store, task: &loopflow_storage::work::task::TaskId) -> OpsResult<String> {
    let saved = store
        .get_task(task)
        .await
        .map_err(task_error)?
        .ok_or_else(|| task_error("Task is missing"))?;
    let open = store.task_tracker_sync(task).map_err(task_error)?.lines();
    Ok(if open.is_empty() {
        format!("{}: nothing open", saved.identifier)
    } else {
        format!("{}: {}", saved.identifier, open.join("\n"))
    })
}

/// What the hub has yet to take of the repository’s plan.
fn carrier_status(store: &Store, repo: &str) -> OpsResult<String> {
    let hub = super::plan_hub::hub(&store.sqlite).map_err(task_error)?;
    let count = if hub.is_local() {
        0
    } else {
        store
            .sqlite
            .plan_unsent(repo, hub.id.as_str(), 0)
            .map_err(task_error)?
            .count
    };
    Ok(if count == 0 {
        "nothing unsent".to_owned()
    } else {
        format!("hub, {count} unsent")
    })
}

pub fn completion_pending(store: &SharedStore, task: &Task) -> OpsResult<Option<String>> {
    Ok(store
        .sqlite
        .task_completion_pending(&task.id)
        .map_err(task_error)?
        .map(|(_, reason)| completion_pending_text(task, &reason)))
}

/// How a pending completion request reads, with its retry.
pub fn completion_pending_text(task: &Task, reason: &str) -> String {
    format!(
        "Completion pending: {reason}. Retry: lf task complete {}",
        task.identifier
    )
}

async fn settle_completion(store: &SharedStore, task: &mut Task, request: i64) -> OpsResult<()> {
    use loopflow_storage::sqlite::children::CompletionSettlement;

    let result = async {
        if task_work_status(store, task).await? == WorkStatus::Abandoned {
            return Err(task_error("An abandoned Task cannot be completed"));
        }
        reconcile_task_pr_observation(store, task, crate::ops::pr::PrReadFreshness::Cached).await?;
        if let Some(refusal) = task_completion_refusal(store, task).await? {
            return Err(task_error(refusal));
        }
        match store
            .complete_task(task, request)
            .await
            .map_err(task_error)?
        {
            CompletionSettlement::Settled => {}
            CompletionSettlement::WaitingForChildren => return Ok(()),
            CompletionSettlement::Superseded => {
                return Err(task_error(
                    "Completion request was superseded by newer Task status",
                ));
            }
        }
        *task = store
            .get_task(&task.id)
            .await
            .map_err(task_error)?
            .ok_or_else(|| task_error("completed Task is missing"))?;
        finish_completion(store, task).await
    }
    .await;
    if let Err(error) = &result {
        store
            .sqlite
            .fail_task_completion(&task.id, request, &error.to_string())
            .map_err(task_error)?;
    }
    result
}

async fn sync_completion(store: &SharedStore, task: &Task) -> OpsResult<()> {
    let repo = repository_for_task(store, task)?;
    super::planning_sync::sync_after_save(
        store,
        &repo.to_string_lossy(),
        Some(&ActionOwner::Task(task.id.clone())),
    )
    .await;
    Ok(())
}

async fn finish_completion(store: &SharedStore, task: &Task) -> OpsResult<()> {
    sync_completion(store, task).await?;
    // Cleanup retains live work and unpublished artifacts independently of status.
    retirement::schedule(store, task).await
}

// ---------------------------------------------------------------------------
// Completion requires the Task's recorded PR to be merged. Follow-up comments
// are ordinary Work and do not supply completion or cleanup authority.
// ---------------------------------------------------------------------------

pub fn completion_refusal(pr: Option<&TaskPr>, identifier: &str) -> Option<String> {
    pr.filter(|pr| pr.phase() != PrPhase::Merged).map(|_| {
        format!("Task {identifier} cannot complete: its pull request has not merged; merge it or abandon the Task")
    })
}

pub(crate) async fn task_completion_refusal(
    store: &SharedStore,
    task: &Task,
) -> OpsResult<Option<String>> {
    let pr = store.active_task_pr(&task.id).await.map_err(task_error)?;
    Ok(completion_refusal(pr.as_ref(), &task.identifier))
}

pub(crate) async fn reconcile_task_completion(
    store: &SharedStore,
    task: &mut Task,
) -> OpsResult<()> {
    match task_work_status(store, task).await? {
        WorkStatus::Done => {
            return Ok(());
        }
        WorkStatus::Abandoned => return Ok(()),
        WorkStatus::Ready => {}
    }
    if let Some((request, _)) = store
        .sqlite
        .task_completion_pending(&task.id)
        .map_err(task_error)?
    {
        settle_completion(store, task, request).await?;
    }

    Ok(())
}

#[derive(Debug, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct TaskEdit {
    pub id: String,
    pub sync: loopflow_storage::planning_sync::TrackerSync,
}

pub(crate) fn validate_task_edit_input(
    update: &loopflow_storage::work::task::TaskUpdate,
    parent: Option<&str>,
) -> OpsResult<()> {
    if *update == loopflow_storage::work::task::TaskUpdate::default() && parent.is_none() {
        return Err(invalid(
            "an update needs a title, notes, rank, assignee or parent",
        ));
    }
    if update
        .title
        .as_deref()
        .is_some_and(|title| title.trim().is_empty())
    {
        return Err(task_error("Task title cannot be empty"));
    }
    Ok(())
}

pub(crate) async fn resolve_parent_update(
    store: &SharedStore,
    parent: Option<&str>,
) -> OpsResult<Option<Option<loopflow_model::durable::TaskId>>> {
    match parent {
        None => Ok(None),
        Some("none") => Ok(Some(None)),
        Some(named) => resolve_parent_task(store, named)
            .await
            .map(|task| Some(Some(task.id))),
    }
}

pub fn task_edit(
    repo: &Path,
    issue: &str,
    wave: Option<&str>,
    mut update: loopflow_storage::work::task::TaskUpdate,
    parent: Option<&str>,
) -> OpsResult<TaskEdit> {
    validate_task_edit_input(&update, parent)?;
    block_on_task(async {
        let (store, task) = resolve_saved_task(repo, wave, issue).await?;
        if update.parent.is_none() {
            update.parent = resolve_parent_update(&store, parent).await?;
        }
        let edited = store
            .edit_task(&task.id, task.revision, &update)
            .await
            .map_err(task_error)?;
        super::planning_sync::sync_after_save(
            &store,
            &repository_for_task(&store, &task)?.to_string_lossy(),
            Some(&ActionOwner::Task(task.id.clone())),
        )
        .await;
        Ok(TaskEdit {
            id: edited.id.to_string(),
            sync: store.task_tracker_sync(&edited.id).map_err(task_error)?,
        })
    })
}

pub fn task_comment(
    repo: &Path,
    issue: &str,
    wave: Option<&str>,
    message: Option<&str>,
    steer: bool,
) -> OpsResult<loopflow_model::comment::TaskComments> {
    block_on_task(task_comment_async(repo, wave, issue, message, steer))
}

pub fn validate_task_comment_input(message: &str) -> OpsResult<()> {
    if message.trim().is_empty() {
        return Err(task_error("Task comment cannot be empty"));
    }
    Ok(())
}

pub fn append_task_comment(
    store: &Store,
    task: &Task,
    message: &str,
    steer: bool,
) -> OpsResult<String> {
    let delivery = steer.then_some(loopflow_storage::steer::SteerDeliveryMode::Immediate);
    let kind = delivery.map_or(CommentKind::Progress, CommentKind::Steer);
    append_task_comment_inner(store, task, message, kind)
}

enum CommentKind<'a> {
    Progress,
    Steer(loopflow_storage::steer::SteerDeliveryMode),
    Breakpoint(&'a loopflow_model::id::LfProcessId),
}

fn append_breakpoint_reply_comment(
    store: &Store,
    task: &Task,
    message: &str,
    arrival: &loopflow_model::id::LfProcessId,
) -> OpsResult<String> {
    append_task_comment_inner(store, task, message, CommentKind::Breakpoint(arrival))
}

fn append_task_comment_inner(
    store: &Store,
    task: &Task,
    message: &str,
    kind: CommentKind<'_>,
) -> OpsResult<String> {
    let comment = authored_comment(message, kind, || {
        crate::config::participant_name().map_err(task_error)
    })?;
    super::work::append_comment(&store.sqlite, &task.id, &comment, None, None)
        .map_err(task_error)?;
    Ok(comment.id)
}

pub(crate) fn append_direction(
    store: &Store,
    task: &Task,
    message: loopflow_storage::steer::SteerMessage<'_>,
    participant: Option<String>,
    fallback: Option<&loopflow_model::durable::MachineRef>,
) -> anyhow::Result<(String, loopflow_model::id::SteerId)> {
    let comment = authored_comment(message.text, CommentKind::Steer(message.delivery), || {
        Ok(participant)
    })?;
    let id =
        super::work::append_comment(&store.sqlite, &task.id, &comment, message.request, fallback)?
            .ok_or_else(|| {
                crate::engine::Error::new(
                    crate::engine::ErrorCode::OutcomeUnknown,
                    format!("comment {} derived no steer", comment.id),
                )
            })?;
    Ok((comment.id, id))
}

fn authored_comment(
    message: &str,
    kind: CommentKind<'_>,
    participant: impl FnOnce() -> OpsResult<Option<String>>,
) -> OpsResult<loopflow_model::comment::TaskComment> {
    validate_task_comment_input(message)?;
    let id = uuid::Uuid::new_v4().to_string();
    let provenance = if matches!(kind, CommentKind::Progress) {
        crate::session_record::inherited_capture_key()
            .map_err(task_error)?
            .or_else(|| crate::journal::agent_caller().map(|caller| caller.session_id.into()))
    } else {
        None
    };
    let (body, author) = if let Some(provenance) = provenance {
        (
            format!(
                "{}\n\n<!-- loopflow-progress:{provenance}:{id} -->",
                message.trim()
            ),
            loopflow_model::comment::TaskCommentAuthor::Integration,
        )
    } else {
        let name = participant()?;
        let requester = name
            .as_ref()
            .map(|name| {
                format!(
                    "\n\n<!-- loopflow-requester:{} -->",
                    serde_json::to_string(name)
                        .expect("name is serializable")
                        .replace('<', "\\u003c")
                        .replace('>', "\\u003e")
                )
            })
            .unwrap_or_default();
        // An agent's steer is its Session's, written for the person.
        let session = crate::journal::agent_caller().map(|caller| caller.session_id.to_string());
        let marker = session
            .as_ref()
            .map(|session| {
                format!(
                    "\n\n{}{session} -->",
                    loopflow_model::comment::SESSION_MARKER
                )
            })
            .unwrap_or_default();
        let author = match session {
            Some(session_id) => loopflow_model::comment::TaskCommentAuthor::Session {
                session_id,
                requester: name,
            },
            None => loopflow_model::comment::TaskCommentAuthor::Person { name },
        };
        let suffix = match kind {
            CommentKind::Breakpoint(arrival) => format!("<!-- loopflow-breakpoint:{arrival} -->"),
            CommentKind::Steer(loopflow_storage::steer::SteerDeliveryMode::AfterTurn) => format!(
                "{}\n<!-- loopflow-steer:{id} -->",
                loopflow_model::comment::AFTER_TURN_MARKER
            ),
            CommentKind::Progress | CommentKind::Steer(_) => {
                format!("<!-- loopflow-steer:{id} -->")
            }
        };
        (
            format!("{}{requester}{marker}\n\n{suffix}", message.trim()),
            author,
        )
    };
    Ok(loopflow_model::comment::TaskComment {
        id,
        body,
        author,
        created_at: Some(
            time::OffsetDateTime::now_utc()
                .format(&Rfc3339)
                .map_err(task_error)?,
        ),
    })
}

/// Stop the Task's live execution and its scheduled automation. The request is
/// a durable interrupt on the Work, recorded only when something live can act
/// on it: a running Graph stops before its next step and ends an agent turn at
/// once, and its Task run starts nothing again.
pub fn task_interrupt(issue: &str) -> OpsResult<TaskControlResult> {
    let issue = issue.to_string();
    block_on_task(async move {
        let store = task_store().await?;
        let task = store
            .get_task_by_issue(&issue)
            .await
            .map_err(|error| task_error(format!("failed to resolve task: {error}")))?
            .ok_or_else(|| task_error(format!("no Task exists for {issue:?}")))?;
        let work = loopflow_model::durable::WorkRef::Task(task.id.clone());
        let receipt = match live_execution(&store.sqlite, &task)? {
            Some(target) => {
                store.append_interrupt(&task.id).await.map_err(task_error)?;
                super::child::WorkControlReceipt::Interrupt { work, target }
            }
            None => super::child::WorkControlReceipt::NoLiveRun { work },
        };
        Ok(TaskControlResult {
            issue_id: task.identifier.clone(),
            task_id: task.id.to_string(),
            receipt,
            observation: task.observation.clone(),
        })
    })
}

/// What an interrupt would reach now, as the receipt's text: the Task's latest
/// Graph while its own process lives, otherwise another open Process in its
/// work, such as a Task run between Graph attempts or a Task Session. Unknown
/// liveness counts as live.
fn live_execution(store: &SqliteStore, task: &Task) -> OpsResult<Option<String>> {
    use crate::ops::task_execution::TaskExecutionState;
    use crate::store::ProcessIdentityEvidence;
    let graph = store
        .latest_task_graph(&task.id)
        .map_err(task_error)?
        .filter(|graph| {
            crate::process::RecordedProcess::from(&graph.run).evidence()
                != ProcessIdentityEvidence::Dead
        });
    if let Some(graph) = graph {
        let execution = crate::ops::task_execution::task_execution(
            store,
            task,
            store.is_task_held(&task.id).map_err(task_error)?,
            Some(&graph),
        )
        .map_err(task_error)?;
        let step = execution.step.unwrap_or_default();
        let position = match execution.state {
            TaskExecutionState::Running
            | TaskExecutionState::Stalled
            | TaskExecutionState::Waiting => Some(format!("at {step}")),
            TaskExecutionState::Starting => Some(format!("between steps after {step}")),
            TaskExecutionState::Unknown => Some(format!("at {step} (liveness unknown)")),
            TaskExecutionState::Idle | TaskExecutionState::Blocked => None,
        };
        if let Some(position) = position {
            return Ok(Some(format!("stopped Graph {} {position}", graph.name)));
        }
    }
    let work = store.task_open_work(&task.id).map_err(task_error)?;
    let open = crate::ops::task_execution::unresolved_work(store, &work)?;
    Ok(open.first().map(|(work, evidence)| {
        let unknown = match evidence {
            ProcessIdentityEvidence::Unknown => " (liveness unknown)",
            _ => "",
        };
        format!(
            "interrupt recorded for {}{unknown}; a Task run or a `--task` Session stops on it",
            work.label()
        )
    }))
}

/// [`task_wait_reading`] in the Machine's store.
pub fn task_wait_now(
    issue: &str,
    until: TaskWaitUntil,
    merges: fn(&[String]) -> bool,
) -> OpsResult<Option<(TaskSnapshot, bool)>> {
    block_on_task(async {
        let store = task_store().await?;
        task_wait_reading(&store, issue, until, merges).await
    })
}

/// Poll only the wait condition; construct the full status once on return.
pub fn task_wait(
    issue: &str,
    until: TaskWaitUntil,
    timeout: Option<std::time::Duration>,
    merges: fn(&[String]) -> bool,
) -> OpsResult<Option<(TaskSnapshot, bool)>> {
    block_on_task(async {
        let store = task_store().await?;
        let started = std::time::Instant::now();
        loop {
            let Some((task, reached)) = task_wait_condition(&store, issue, until).await? else {
                return Ok(None);
            };
            if reached || timeout.is_some_and(|limit| started.elapsed() >= limit) {
                return Ok(Some((
                    read_task_snapshot(&store, task, merges).await?,
                    reached,
                )));
            }
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
    })
}

/// The Task `issue` names as it stands in `store`, and whether it has reached
/// `until`; `None` when no Task has that name.
pub async fn task_wait_reading(
    store: &SharedStore,
    issue: &str,
    until: TaskWaitUntil,
    merges: fn(&[String]) -> bool,
) -> OpsResult<Option<(TaskSnapshot, bool)>> {
    let Some((task, reached)) = task_wait_condition(store, issue, until).await? else {
        return Ok(None);
    };
    Ok(Some((
        read_task_snapshot(store, task, merges).await?,
        reached,
    )))
}

async fn task_wait_condition(
    store: &SharedStore,
    issue: &str,
    until: TaskWaitUntil,
) -> OpsResult<Option<(Task, bool)>> {
    let Some(task) = store.get_task_by_issue(issue).await.map_err(task_error)? else {
        return Ok(None);
    };
    let finished = matches!(
        task_work_status(store, &task).await?,
        WorkStatus::Done | WorkStatus::Abandoned
    );
    let reached = match until {
        TaskWaitUntil::Breakpoint => {
            finished
                || store
                    .sqlite
                    .task_graph_row(&task.id)
                    .map_err(task_error)?
                    .is_some_and(|row| {
                        row.breakpoint.is_some()
                            || (row.run.is_none() && row.step == crate::task_graph::END)
                    })
        }
        TaskWaitUntil::Open => {
            finished
                || store
                    .active_task_pr(&task.id)
                    .await
                    .ok()
                    .flatten()
                    .is_some_and(|pr| pr.phase() == PrPhase::Open)
        }
        TaskWaitUntil::Terminal => finished,
    };
    Ok(Some((task, reached)))
}

/// Read the saved Task thread or save a comment without allocating execution state.
pub(crate) async fn task_comment_async(
    repo: &Path,
    wave: Option<&str>,
    issue: &str,
    message: Option<&str>,
    steer: bool,
) -> OpsResult<TaskComments> {
    let (store, task) = resolve_saved_task(repo, wave, issue).await?;
    if let Some(message) = message {
        append_task_comment_async(&store, &task, message, steer).await?;
    }
    let refresh_error = if message.is_none() && task.tracker_id.is_some() {
        match tokio::time::timeout(
            std::time::Duration::from_secs(5),
            super::tracker_events::refresh_task_comments(&store, &task),
        )
        .await
        {
            Ok(Ok(())) => None,
            Ok(Err(error)) => Some(error.to_string()),
            Err(_) => Some("Comment refresh timed out; showing saved comments".into()),
        }
    } else {
        None
    };
    let mut thread = store
        .task_comments(&task.id)
        .map_err(|error| OpsError::Message(error.to_string()))?;
    thread.refresh_error = refresh_error;
    Ok(thread)
}

pub(crate) async fn append_task_comment_async(
    store: &Store,
    task: &Task,
    message: &str,
    steer: bool,
) -> OpsResult<String> {
    let id = append_task_comment(store, task, message, steer)?;
    super::planning_sync::sync_after_save(
        store,
        &repository_for_task(store, task)?.to_string_lossy(),
        Some(&ActionOwner::Task(task.id.clone())),
    )
    .await;
    Ok(id)
}

pub async fn resolve_saved_task(
    repo: &Path,
    wave: Option<&str>,
    issue: &str,
) -> OpsResult<(SharedStore, Task)> {
    let store = Arc::new(super::planning_sync::planning_store().await?);
    let canonical =
        crate::repository::discover(repo).map_err(|error| OpsError::Message(error.to_string()))?;
    let task = super::planning_sync::find_task(&store, &canonical.to_string(), issue)?;
    let task = match task {
        Some(task) => task,
        None => fetch_from_tracker(repo, issue, super::linear::LinearRefresh::Force).await?,
    };
    validate_saved_task_scope(&store, repo, wave, &task).await?;
    Ok((store, task))
}

pub(crate) async fn validate_saved_task_scope(
    store: &Store,
    repo: &Path,
    wave: Option<&str>,
    task: &Task,
) -> OpsResult<()> {
    let canonical = crate::repository::discover(repo).map_err(task_error)?;
    let task_repo = repository_for_task(store, task)?;
    if crate::repository::discover(&task_repo).map_err(task_error)? != canonical {
        return Err(task_error("Task belongs to another repository"));
    }
    let expected_wave = match wave {
        Some(selector) => Some(
            crate::work::wave::context::resolve_managed_wave(
                Some(store),
                Some(repo),
                Some(selector),
                None,
            )
            .await
            .map_err(|error| OpsError::Message(error.to_string()))?,
        ),
        None => None,
    };
    if expected_wave
        .as_ref()
        .is_some_and(|expected| Some(expected.id()) != task.wave_id.as_ref())
    {
        return Err(task_error(format!(
            "requested Wave does not own Task {}",
            task.identifier
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
