//! A Task's auto setting. `lf work update <WORK> --auto on|off` sets it, and
//! `auto: on` in configuration turns it on as a Task takes up
//! its Graph. Auto is a setting on the Task, one `task_auto` row, held before
//! and after it takes up a Graph. The run reads it at each breakpoint,
//! passing on the default path while it is on, and at each step that merges,
//! waiting there until the current off mark has been reviewed.

use crate::ops::error::OpsResult;
use loopflow_storage::process::{ConfigLayer, Starter};
use loopflow_storage::sqlite::{Auto, AutoState};
use loopflow_storage::work::task::Task;

use super::{block_on_task, task_error, task_store, SharedStore};

/// Who started a run: the Session whose agent started it, with the person
/// named as in `repo`.
pub fn starter(
    sqlite: &loopflow_storage::sqlite::SqliteStore,
    repo: &std::path::Path,
    session: Option<&loopflow_model::id::LfSessionId>,
) -> crate::store::StoreResult<crate::process::Starter> {
    let person = crate::config::participant_name_in(repo).ok().flatten();
    sqlite.starter(session, person.as_deref())
}

/// Why a Task run waits at its merging `step` while auto is off, and what
/// lands it. The run prints it as it stops; `lf task status` reads it after.
pub fn landing_wait(step: &str, off: &Auto, issue: &str, review: Option<&str>) -> String {
    let mut message = format!(
        "Waiting at {step}: auto is off ({}). Run `lf work update {issue} --auto on` then `lf run {issue}`.",
        off.by
    );
    if let Some(review) = review {
        message.push_str(&format!(
            " Or use `lf run {issue} --from {review}` to review and continue."
        ));
    }
    message
}

/// Who is asking: the caller's Session, with the person named as in the
/// Task's repository.
pub(in crate::ops) fn caller(store: &SharedStore, task: &Task) -> OpsResult<Starter> {
    let repo = super::repository_for_task(store, task)?;
    starter(
        &store.sqlite,
        &repo,
        crate::journal::caller_session_id().as_ref(),
    )
    .map_err(task_error)
}

/// Save `state` as the Task's mark, set by `by`; with `unset_only`, a standing
/// mark stays. Returns whether auto was on before.
fn set(
    store: &SharedStore,
    task: &Task,
    state: AutoState,
    by: Starter,
    unset_only: bool,
) -> OpsResult<bool> {
    let mark = Auto {
        state,
        at: loopflow_storage::rows::now_unix(),
        by,
    };
    let before = store
        .sqlite
        .set_task_auto(&task.id, &mark, unset_only)
        .map_err(task_error)?;
    Ok(before.is_some_and(|before| before.state == AutoState::On))
}

/// Turn auto on, lifting an off, and save `reason` as a comment on the Task.
/// Starts nothing. `None` when there is no matching Work.
pub fn on(issue: &str, reason: Option<&str>) -> OpsResult<Option<Task>> {
    Ok(mark_on(issue, reason)?.map(|(_, task)| task))
}

fn mark_on(issue: &str, reason: Option<&str>) -> OpsResult<Option<(SharedStore, Task)>> {
    block_on_task(async {
        let store = task_store().await?;
        let Some(task) = store.get_task_by_issue(issue).await.map_err(task_error)? else {
            return Ok(None);
        };
        super::check_execution_ownership(&store, &task)?;
        set(&store, &task, AutoState::On, caller(&store, &task)?, false)?;
        if let Some(reason) = reason.map(str::trim).filter(|reason| !reason.is_empty()) {
            super::append_task_comment_async(&store, &task, reason, true).await?;
        }
        Ok(Some((store, task)))
    })
}

/// Turn auto on and report whether to start a Run. Missing Work returns None.
pub fn on_before_run(issue: &str) -> OpsResult<Option<bool>> {
    let Some((store, mut task)) = mark_on(issue, None)? else {
        return Ok(None);
    };
    let primary =
        crate::store::task_work::task_graph_row(&store.sqlite, &task.id).map_err(task_error)?;
    if let Some(row) = primary {
        // The carrier owns the Run even before its Graph registers.
        if let Some((_, carrier)) = row.run {
            return Ok(Some(!crate::store::task_work::carrier_may_run(&carrier)));
        }
        if row.pause.is_none() && row.step == crate::task_graph::END {
            block_on_task(super::settle_pending_completion(&store, &mut task))?;
            return Ok(Some(false));
        }
    }
    Ok(Some(true))
}

/// A Task that just took up a Graph turns auto on when its configuration says
/// `auto: on` and nobody has set it.
pub(super) fn configured_mark(
    resolved: &crate::config::settings::ResolvedSettings,
) -> Option<Auto> {
    if resolved.config.auto != Some(crate::config::AutoDefault::On) {
        return None;
    }
    let layer = match resolved.settings["auto"].selected() {
        Some(chosen) if chosen.scope == crate::config::settings::SettingScope::Work => {
            ConfigLayer::Wave
        }
        Some(chosen) if chosen.source == crate::config::ConfigSource::Repository => {
            ConfigLayer::Repository
        }
        _ => ConfigLayer::Personal,
    };
    Some(Auto {
        state: AutoState::On,
        at: loopflow_storage::rows::now_unix(),
        by: Starter::Config { layer },
    })
}

/// `lf work update <WORK> --auto off`: turn auto off and take back any merge request
/// Loopflow armed on GitHub. The Run needs a checkpoint review before merging.
/// `reason` is saved as a comment on the Task. Returns its display identifier
/// and whether auto was on, or `None` when there is no matching Work.
pub fn off(issue: &str, reason: Option<&str>) -> OpsResult<Option<(String, bool)>> {
    let turned = block_on_task(async {
        let store = task_store().await?;
        let Some(task) = store.get_task_by_issue(issue).await.map_err(task_error)? else {
            return Ok(None);
        };
        let was_on = set(&store, &task, AutoState::Off, caller(&store, &task)?, false)?;
        if let Some(reason) = reason.map(str::trim).filter(|reason| !reason.is_empty()) {
            super::append_task_comment_async(&store, &task, reason, false).await?;
        }
        Ok(Some((task, was_on)))
    })?;
    let Some((task, was_on)) = turned else {
        return Ok(None);
    };
    // A run with no breakpoint ahead arms a merge without a mark, so
    // the request is taken back whether or not auto was on.
    if let Ok(worktree) = task.worktree() {
        super::clear_task_pr_merge_before_head_mutation(worktree, true)?;
    }
    Ok(Some((task.identifier, was_on)))
}
