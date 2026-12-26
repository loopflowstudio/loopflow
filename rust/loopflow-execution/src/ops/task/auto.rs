//! A Task's auto setting. `lf work update <WORK> --auto on|off` sets it, and
//! `auto: on` in configuration turns it on as a Task takes up
//! its Graph. Auto is a setting on the Task, one `task_auto` row, held before
//! and after it takes up a Graph. The run reads it at each breakpoint,
//! passing on the default path while it is on, and at each step that merges,
//! waiting there until the current off mark has been reviewed.

use crate::durable::GraphProcessFilter;
use crate::ops::error::OpsResult;
use crate::session::GraphProcessSummaryState;
use loopflow_model::id::LfProcessId;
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

/// What the Task's run is already doing, when turning auto on calls for no new one.
#[derive(Debug)]
pub enum Settled {
    Running {
        task: Task,
        run: String,
        merges: bool,
        graph_process: LfProcessId,
    },
    Ended(Task),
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

/// Turn auto on for a Task that is about to be run, and say when its run needs
/// no starting: it is live and carries on, or it already reached `end`. A plain
/// `run` refuses both. `None` when there is no matching Work.
pub fn on_before_run(
    issue: &str,
    merges: fn(&[String]) -> bool,
) -> OpsResult<Option<Option<Settled>>> {
    let Some((store, mut task)) = mark_on(issue, None)? else {
        return Ok(None);
    };
    block_on_task(async {
        let row = || -> OpsResult<_> {
            store
                .sqlite
                .task_graph_row(&task.id)
                .map_err(task_error)?
                .map(crate::store::task_work::decode_row)
                .transpose()
                .map_err(task_error)
        };
        let mut primary = row()?;
        if let Some((primary_row, (cursor, carrier))) = primary.as_ref().and_then(|primary| {
            let run = primary.run.as_ref()?;
            crate::store::task_work::carrier_may_run(&run.1).then_some((primary, run))
        }) {
            if let Some(graph_process) = running_graph(&store, &task, &carrier.id).await? {
                let place = primary_row.graph.place_of(cursor);
                let at = place
                    .as_ref()
                    .map(|place| primary_row.graph.step_name(place));
                let run = format!(
                    "{} at {}",
                    primary_row.graph.name,
                    at.as_deref().unwrap_or(&primary_row.step)
                );
                let merges = place
                    .is_some_and(|place| primary_row.graph.reaches_landing(&place, true, merges));
                return Ok(Some(Some(Settled::Running {
                    task,
                    run,
                    merges,
                    graph_process,
                })));
            }
            // The carrier can stop while this waits for its registration.
            primary = row()?;
        }
        if primary.is_some_and(|row| {
            row.run.is_none() && row.pause.is_none() && row.step == crate::task_graph::END
        }) {
            super::settle_pending_completion(&store, &mut task).await?;
            return Ok(Some(Some(Settled::Ended(task))));
        }
        Ok(Some(None))
    })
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

/// How long turning auto on waits for a run that just set out to register its Graph.
const GRAPH_REGISTERS: std::time::Duration = std::time::Duration::from_secs(30);

/// The Graph process of the run `carrier` carries, waiting for one that just
/// set out to register it. `None` once the carrier is gone or the Task left
/// its run.
pub(in crate::ops) async fn running_graph(
    store: &SharedStore,
    task: &Task,
    carrier: &LfProcessId,
) -> OpsResult<Option<LfProcessId>> {
    let filter = GraphProcessFilter {
        task_id: Some(task.id.clone()),
        state: Some(GraphProcessSummaryState::Current),
        ..GraphProcessFilter::default()
    };
    let started = std::time::Instant::now();
    loop {
        let page = store
            .graph_inventory(&filter, None, std::num::NonZeroU32::MIN)
            .await
            .map_err(task_error)?;
        if let Some(entry) = page.entries.into_iter().next() {
            return LfProcessId::parse(&entry.summary.id)
                .map(Some)
                .map_err(task_error);
        }
        let carried = crate::store::task_work::task_graph_row(&store.sqlite, &task.id)
            .map_err(task_error)?
            .and_then(|row| row.run)
            .is_some_and(|(_, now)| {
                &now.id == carrier && crate::store::task_work::carrier_may_run(&now)
            });
        if !carried || started.elapsed() > GRAPH_REGISTERS {
            return Ok(None);
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

/// `lf work update <WORK> --auto off`: turn auto off and take back any merge request
/// Loopflow armed on GitHub. Nothing is killed: the run carries on to its next
/// breakpoint or merging step and waits there, until auto is on again.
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
