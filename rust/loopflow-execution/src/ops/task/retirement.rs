//! The completion and landing callers share this durable retirement operation.
use std::collections::HashSet;
use std::fs::File;
use std::path::Path;

use super::{block_on_task, task_error, task_store};
use crate::error::GitError;
use crate::ops::{wt, NullProgress, OpsError, OpsResult};
use crate::store::{
    sqlite::{SqliteStore, TaskRetirement, TerminalHold, ViewerHold},
    SharedStore,
};
use crate::transport::{self, wire::CloseCause, CloseNoticeOutcome};
use loopflow_model::contract::RetirementCause;
use loopflow_model::durable::WorkStatus;
use loopflow_model::id::{TerminalId, WorkId};
use loopflow_storage::lock_file;
use loopflow_storage::work::task::{PrPhase, Task};

fn now() -> i64 {
    time::OffsetDateTime::now_utc().unix_timestamp()
}

// Completion, landing and each cleanup pass serialize against the same Task.
// A returning viewer resets the checkout deadline before the next pass.
pub fn lock(task: &WorkId) -> OpsResult<File> {
    Ok(lock_file::lock_exclusive_verified(&lock_path(
        task.as_str(),
    )?)?)
}

pub(super) fn lock_path(name: &str) -> OpsResult<std::path::PathBuf> {
    let directory = crate::store::lf_home_dir().join("workspace-locks");
    std::fs::create_dir_all(&directory)?;
    Ok(directory.join(format!("{name}.lock")))
}

/// The server refreshes live viewing evidence every ten seconds. A stopped
/// server cannot keep a completed checkout forever with its last cached boolean.
const VIEWER_OBSERVATION_GRACE: i64 = 30;

/// Sleep or a delayed recorder can age a live observation. Only a positive
/// answer renews it. The host checks again when it handles the close itself.
fn terminal_hold(
    terminal: &TerminalHold,
    now: i64,
    viewed: impl FnOnce(&TerminalId) -> anyhow::Result<bool>,
) -> ViewerHold {
    let ViewerHold::Viewed(at) = terminal.hold else {
        return terminal.hold;
    };
    let expiry = at + VIEWER_OBSERVATION_GRACE;
    if terminal.ended {
        ViewerHold::Absent(expiry)
    } else if now < expiry {
        terminal.hold
    } else if matches!(viewed(&terminal.terminal), Ok(true)) {
        ViewerHold::Viewed(now)
    } else {
        ViewerHold::Absent(expiry)
    }
}

fn viewer_hold(store: &SqliteStore, task: &WorkId, now: i64) -> OpsResult<Option<ViewerHold>> {
    let mut absent_since = None;
    for terminal in store.task_viewer_holds(task).map_err(task_error)? {
        let at = match terminal_hold(&terminal, now, transport::viewed) {
            viewed @ ViewerHold::Viewed(_) => return Ok(Some(viewed)),
            ViewerHold::Absent(at) => at,
        };
        absent_since = Some(absent_since.map_or(at, |old: i64| old.max(at)));
    }
    Ok(absent_since.map(ViewerHold::Absent))
}

pub(super) fn reconcile(store: &SqliteStore, task: &WorkId) -> OpsResult<Option<TaskRetirement>> {
    let now = now();
    let hold = viewer_hold(store, task, now)?;
    store
        .reconcile_task_retirement(task, now, hold)
        .map_err(task_error)
}

pub(super) fn retire_missing_checkout(
    store: &SqliteStore,
    intent: &TaskRetirement,
) -> OpsResult<bool> {
    if !wt::checkout_gone(Path::new(&intent.checkout))? {
        return Ok(false);
    }
    store
        .retirement_progress(intent, "retired", None)
        .map_err(task_error)?;
    Ok(true)
}

/// Task cleanup owns closure, including Tasks without a checkout and resumed
/// conversations whose checkout was already retired.
pub(super) fn close_conversations(store: &SqliteStore, task: &WorkId) -> OpsResult<()> {
    for (terminal, abandoned) in conversation_closes(store, task)? {
        let cause = if abandoned {
            CloseCause::TaskAbandoned
        } else {
            CloseCause::TaskCompleted
        };
        if viewer_refused_close(store, &terminal, cause)? && !abandoned {
            break;
        }
    }
    Ok(())
}

/// A viewer can attach between reconciliation and the host receiving the notice.
fn viewer_refused_close(
    store: &SqliteStore,
    terminal: &TerminalId,
    cause: CloseCause,
) -> OpsResult<bool> {
    match transport::close_notice(terminal, cause) {
        Ok(CloseNoticeOutcome::Viewed) => {
            store
                .record_viewer_hold(terminal, Some(ViewerHold::Viewed(now())))
                .map_err(task_error)?;
            Ok(true)
        }
        Ok(CloseNoticeOutcome::Accepted) => Ok(false),
        Err(error) => {
            tracing::warn!(%terminal, %error, "held terminal close unavailable");
            Ok(false)
        }
    }
}

/// Return whether a viewer kept a shell open. An idle shell has no Session
/// or job that would otherwise block checkout deletion.
pub(super) fn close_shells(
    store: &SqliteStore,
    task: &WorkId,
    cause: CloseCause,
) -> OpsResult<bool> {
    let mut retained = false;
    for (terminal, _) in crate::desktop::shells::hosts(store, task).map_err(task_error)? {
        if store.terminal_running(&terminal).map_err(task_error)?
            && viewer_refused_close(store, &terminal, cause)?
        {
            retained = true;
            if cause == CloseCause::TaskCompleted {
                break;
            }
        }
    }
    store
        .settle_unstarted_task_shells(task)
        .map_err(task_error)?;
    Ok(retained)
}

fn conversation_closes(store: &SqliteStore, task: &WorkId) -> OpsResult<Vec<(TerminalId, bool)>> {
    let now = now();
    let mut terminals = store.task_close_candidates(task, now).map_err(task_error)?;
    let Some((_, abandoned)) = terminals.first() else {
        return Ok(terminals);
    };
    if *abandoned {
        let holds = store.task_viewer_holds(task).map_err(task_error)?;
        terminals.retain(|(terminal, _)| {
            !holds.iter().any(|hold| {
                &hold.terminal == terminal
                    && matches!(
                        terminal_hold(hold, now, transport::viewed),
                        ViewerHold::Viewed(_)
                    )
            })
        });
    } else {
        match viewer_hold(store, task, now)? {
            Some(ViewerHold::Viewed(_)) => return Ok(Vec::new()),
            Some(ViewerHold::Absent(at))
                if at + loopflow_storage::sqlite::WORKSPACE_GRACE > now =>
            {
                return Ok(Vec::new())
            }
            _ => {}
        }
        if unsettled_work(store, task, None)?.is_some() {
            return Ok(Vec::new());
        }
    }
    Ok(terminals)
}

pub async fn schedule(store: &SharedStore, task: &Task) -> OpsResult<()> {
    if super::task_work_status(store, task).await? != WorkStatus::Done {
        return Ok(());
    }
    let _guard = lock(&task.id)?;
    reconcile(&store.sqlite, &task.id)?;
    Ok(())
}

/// One finite Machine pass. The OS scheduler owns cadence; SQLite owns progress.
pub fn run(issue: Option<&str>) -> OpsResult<()> {
    block_on_task(async {
        let store = task_store().await?;
        let tasks = match issue {
            Some(issue) => {
                vec![
                    crate::store::children::resolve_task_id(&store.sqlite, issue, None)
                        .map_err(task_error)?
                        .ok_or_else(|| task_error("Task is unknown"))?,
                ]
            }
            None => store.sqlite.pending_retirements().map_err(task_error)?,
        };
        sweep(&store, &tasks).await
    })
}

pub(super) fn record_retained(
    store: &SqliteStore,
    task: &WorkId,
    error: &OpsError,
) -> OpsResult<()> {
    let cause = match error {
        OpsError::Retained { cause, .. } => *cause,
        OpsError::Git(GitError::RunningSession { .. }) => RetirementCause::Running,
        _ => RetirementCause::Other,
    };
    store
        .record_retirement_blocker(task, cause, &error.to_string(), now())
        .map_err(task_error)
}

async fn sweep(store: &SharedStore, tasks: &[WorkId]) -> OpsResult<()> {
    let Some(_guard) = lock_file::try_lock_exclusive_verified(&lock_path("sweep")?)? else {
        return Ok(());
    };
    let mut failures = Vec::new();
    for id in tasks {
        let result = async {
            let Some(_guard) = lock_file::try_lock_exclusive_verified(&lock_path(id.as_str())?)?
            else {
                return Ok(());
            };
            if let Some(task) = store.get_task(id).await.map_err(task_error)? {
                if let Err(error) = advance(store, &task).await {
                    record_retained(&store.sqlite, id, &error)?;
                    return Err(error);
                }
            }
            Ok(())
        }
        .await;
        if let Err(error) = result {
            // Keep the failure even when another Task can finish this pass.
            tracing::warn!(task=%id,%error,"Task cleanup pending");
            failures.push(format!("{id}: {error}"));
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(task_error(failures.join("; ")))
    }
}

async fn advance(store: &SharedStore, task: &Task) -> OpsResult<()> {
    let intent = reconcile(&store.sqlite, &task.id)?;
    let Some(intent) = intent.filter(|intent| intent.phase != "retired") else {
        return close_conversations(&store.sqlite, &task.id);
    };
    // A path already gone needs no permission to delete, and there may be no
    // repo, branch or settled delivery left to consult.
    let released = retire_missing_checkout(&store.sqlite, &intent)?;
    // Completion waits for all viewers. Abandonment still closes unviewed siblings.
    if !intent.abandoned && intent.due_at.is_none() {
        return Ok(());
    }
    close_conversations(&store.sqlite, &task.id)?;
    if released {
        return Ok(());
    }
    if intent.due_at.is_none_or(|due| due > now()) || intent.retry_at.is_some_and(|at| at > now()) {
        return Ok(());
    }
    if intent.abandoned {
        return super::lifecycle::cleanup_abandoned(store, task, Some(&intent), false).await;
    }
    let checkout = Path::new(&intent.checkout);
    // A failed worktree removal can leave a gitdir pointer with no target.
    // There is then nothing to lock, but the Task's shells still need closing.
    let mutation = match super::lock_task_pr_mutation(checkout) {
        Ok(guard) => Some(guard),
        Err(OpsError::Git(error)) if wt::not_a_repository(&error) => None,
        Err(error) => return Err(error),
    };
    if let Some(reason) = unsettled_work(&store.sqlite, &task.id, Some(checkout))? {
        store
            .sqlite
            .retirement_progress(&intent, &intent.phase, Some(&reason))
            .map_err(task_error)?;
        return Ok(());
    }
    if !store
        .sqlite
        .retirement_progress(&intent, "closing", None)
        .map_err(task_error)?
    {
        return Ok(());
    }
    if close_shells(&store.sqlite, &task.id, CloseCause::TaskCompleted)? {
        return Ok(());
    }
    // A signal is not proof that all execution and shell jobs have settled.
    let blockers = crate::ops::task_execution::task_execution_blockers(&store.sqlite, &task.id)?;
    if !blockers.is_empty() {
        store
            .sqlite
            .retirement_progress(&intent, "closing", Some(&blockers.join("; ")))
            .map_err(task_error)?;
        return Ok(());
    }
    // A closed Task ends its conversations whether or not its checkout can go.
    // Check merged delivery only once execution has settled and deletion is next.
    if mutation.is_none() {
        return Err(wt::non_git_checkout(checkout));
    }
    let deletion = prepare_deletion(store, task, &intent).await?;
    if !crate::desktop::shells::jobs_settled(&store.sqlite, &task.id).map_err(task_error)? {
        return Err(OpsError::retained(
            RetirementCause::Running,
            "Shell owner ended without confirmed job cleanup; retained checkout",
        ));
    }
    // Reconcile viewing and pinned completion/placement together before deletion.
    // Reopen revokes the intent in the same write as the Task change.
    if reconcile(&store.sqlite, &task.id)?.is_none_or(|current| {
        current.completion != intent.completion
            || current.checkout != intent.checkout
            || current.branch != intent.branch
            || current.due_at.is_none_or(|due| due > now())
    }) {
        return Ok(());
    }
    crate::ops::review_evidence::retain_from_checkout(&task.id, checkout);
    wt::apply_delete(deletion, &NullProgress)?;
    store
        .sqlite
        .retirement_progress(&intent, "retired", None)
        .map_err(task_error)?;
    Ok(())
}

/// The checkout deletion merged delivery allows. Preparation keeps
/// primary/persistent and changed committed refs and lets uncommitted files go.
async fn prepare_deletion(
    store: &SharedStore,
    task: &Task,
    intent: &TaskRetirement,
) -> OpsResult<wt::BranchDeletion> {
    let checkout = Path::new(&intent.checkout);
    let retained = |detail| wt::retained_delivery(checkout, &intent.branch, detail);
    let Some(pr) = store
        .active_task_pr(&task.id)
        .await
        .map_err(task_error)?
        .filter(|pr| pr.phase() != PrPhase::Working)
    else {
        return Err(retained(
            "Work ended without a PR, so its checkout was kept. Save any work first; removal also deletes the branch.",
        ));
    };
    if pr.branch != intent.branch {
        return Err(retained(wt::CHANGED_CHECKOUT));
    }
    if pr.blocks_completion() {
        return Err(OpsError::retained(
            RetirementCause::UnsettledDelivery,
            "Checkout stays until its PR is merged or closed.",
        ));
    }
    let repo = crate::git::worktrees::main_repo_root(&super::repository_for_task(store, task)?)?;
    wt::prepare_task_retirement(
        &repo,
        &intent.branch,
        pr.head_sha().ok_or_else(|| retained(wt::INCOMPLETE_PR))?,
        checkout,
    )
}

fn unsettled_work(
    store: &SqliteStore,
    task: &WorkId,
    checkout: Option<&Path>,
) -> OpsResult<Option<String>> {
    // Work running in one of the Task's shells or conversation terminals ends
    // when that terminal does.
    let mut terminals: HashSet<_> = crate::desktop::shells::hosts(store, task)
        .map_err(task_error)?
        .into_iter()
        .map(|(terminal, _)| terminal)
        .collect();
    let mut closing = Vec::new();
    for terminal in store.task_session_terminals(task).map_err(task_error)? {
        if store
            .terminal_retention(&terminal)
            .map_err(task_error)?
            .is_some()
        {
            return Ok(Some(
                "Requested work or a pending request still holds this Task".into(),
            ));
        }
        if checkout.is_some() {
            closing.extend(store.terminal_session(&terminal).map_err(task_error)?);
        }
        terminals.insert(terminal);
    }
    let work = store.task_open_work(task).map_err(task_error)?;
    for (work, _) in crate::ops::task_execution::unresolved_work(store, &work)? {
        if !work
            .held_terminal()
            .is_some_and(|terminal| terminals.contains(terminal))
        {
            return Ok(Some(format!(
                "{} still has live or unresolved work",
                work.label()
            )));
        }
    }
    if let Some(path) = checkout {
        match crate::git::worktrees::require_no_running_session(path, &closing) {
            Err(error @ GitError::RunningSession { .. }) => return Ok(Some(error.to_string())),
            result => result?,
        }
    }
    Ok(None)
}

#[cfg(test)]
#[path = "retirement_tests.rs"]
mod tests;
