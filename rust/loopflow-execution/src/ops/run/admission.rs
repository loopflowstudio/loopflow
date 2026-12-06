//! Admit a primary Run, then realize its durable reservation outside SQLite.

use std::fs::File;
use std::path::Path;

use anyhow::{Context, Result};
use loopflow_model::contract::{RunAdmitRequest, RunAdmitResult, RunState};
use loopflow_model::durable::TaskId;
use loopflow_model::id::{LfProcessId, WorkId};
use loopflow_storage::graph_process::{Execution, ExecutionResult, ExecutionStart, RunOwner};
use loopflow_storage::sqlite::creation::{CreationReceipt, RecoveryDisposition};
use loopflow_storage::sqlite::run_admission::{
    AdmissionCarrier, InitialRun, PreparedRunAdmission, RunAdmissionIds, StandingRun, KIND,
};
use loopflow_storage::sqlite::{AutoState, SqliteStore};
use loopflow_storage::work::task::Task;

use crate::engine::{creation, Error, ErrorCode};
use crate::journal;
use crate::ops::task::{self, auto, pause, TaskProcessOptions};
use crate::store::task_work::{carrier_may_run, decode_row};

/// The CLI process carries a newly admitted Run until its Graph registers.
#[derive(Debug)]
pub struct Admission {
    store: crate::store::SharedStore,
    request: String,
    ids: RunAdmissionIds,
    pub task: Task,
    /// Label and interrupt cursor when this process must start the Graph.
    pub start: Option<(String, i64)>,
    // Keep retries out until registration or until this process stops trying.
    _request_lock: File,
}

impl Admission {
    pub fn registered(&self) -> Result<RunAdmitResult> {
        self.store
            .sqlite
            .advance_creation(&self.request, "complete", None)?;
        self.answer()
    }

    pub fn answer(&self) -> Result<RunAdmitResult> {
        project(&self.store.sqlite, &self.request, &self.task.id, &self.ids)
    }
}

pub(super) fn carrier() -> Result<(LfProcessId, ExecutionStart)> {
    let carrier = journal::current_lf_process_id()
        .zip(journal::current_execution_start())
        .context("a Run requires a registered Process")?;
    journal::mark_run_owner(RunOwner::TaskCarrier);
    Ok(carrier)
}

/// Start a new primary Run, or recover the one this exact request committed.
/// Unlike the legacy continue command, admission never advances a standing Run.
pub fn admit(request: &RunAdmitRequest, merges: fn(&[String]) -> bool) -> Result<Admission> {
    crate::runtime::block_on(admit_async(request, merges))
}

async fn admit_async(
    request: &RunAdmitRequest,
    merges: fn(&[String]) -> bool,
) -> Result<Admission> {
    let RunAdmitRequest {
        directory,
        request_id,
        work,
        graph,
        from,
        agent,
        approve,
    } = request;
    creation::validate_id(request_id)?;
    let lock = creation::lock(request_id)?;
    let store = task::task_store().await?;
    let repo = crate::git::worktrees::main_repo_root(Path::new(directory))?.canonicalize()?;
    let sqlite = &store.sqlite;
    let receipt = sqlite.creation_receipt(request_id)?;
    if receipt.as_ref().is_some_and(|r| r.kind != KIND) {
        return Err(Error::conflict(format!(
            "creation request {request_id} has different content"
        ))
        .into());
    }
    let saved = crate::ops::planning_sync::find_task(&store, &repo.to_string_lossy(), work)?;
    let task = match (saved, receipt.as_ref()) {
        (Some(task), _) => task,
        (None, Some(receipt)) if receipt.disposition == RecoveryDisposition::Inspect => {
            return Err(Error::new(ErrorCode::OutcomeUnknown, &receipt.explanation).into());
        }
        (None, Some(_)) => {
            return Err(Error::conflict(format!(
                "creation request {request_id} has different content"
            ))
            .into())
        }
        (None, None) => task::resolve_task_preparation(&store, &repo, work).await?.0,
    };
    let identity = creation::identity(
        KIND,
        request_id,
        &(&repo, &task.id, graph, from, agent, approve),
        true,
    )?;

    if let Some(receipt) = &receipt {
        sqlite.check_creation(&identity)?;
        if receipt.disposition == RecoveryDisposition::Inspect {
            return Err(Error::new(ErrorCode::OutcomeUnknown, &receipt.explanation).into());
        }
    }
    let ids: RunAdmissionIds;
    let mut start = None;
    let task = if receipt
        .as_ref()
        .is_some_and(|r| r.disposition == RecoveryDisposition::Complete)
    {
        ids = receipt_ids(receipt.as_ref().expect("complete receipt"))?;
        task
    } else {
        // The transaction checks this again. An already standing Run is
        // reported even when its Work is paused or the requested Graph is gone.
        if receipt.is_none() {
            sqlite.require_new_run(&task.id)?;
        }
        let admission = pause::admit_launch(sqlite, &task.id)?;
        let running;
        let mut ended = false;
        let task = if let Some(receipt) = &receipt {
            ids = receipt_ids(receipt)?;
            running = recover(sqlite, receipt, &task, &ids)?;
            task
        } else {
            let ownership = crate::store::ownership::acquire(sqlite, sqlite.task_scope(&task.id)?)?;
            let opts = TaskProcessOptions::default();
            task::validate_task_target(&store, &repo, &task, &opts, false).await?;
            let placement = if task.worktree.is_none() {
                Some(
                    crate::ops::workspace::prepare_new_checkout(&store, &repo, &task, &opts, None)
                        .await?,
                )
            } else {
                None
            };
            let checkout = task
                .worktree
                .as_deref()
                .filter(|path| path.join(".git").is_file())
                .unwrap_or(&repo);
            let selection = task::select_task_run(
                &store,
                &task,
                checkout,
                graph.as_deref(),
                from.as_deref(),
                false,
                merges,
            )
            .map_err(|error| Error::refused(&error.into(), ErrorCode::Invalid))?;
            let configured = auto::configured_mark(&store, &task)?;
            let saved_auto = sqlite.task_auto(&task.id)?;
            let auto = saved_auto
                .as_ref()
                .or(configured.as_ref())
                .map(|mark| mark.state);
            let stop = match &selection.start {
                None => {
                    ended = true;
                    Some(crate::task_graph::END.to_owned())
                }
                Some(start) => stop_at(&selection.graph, start, *approve, auto, merges),
            };
            let saved_graph = serde_json::to_string(&selection.graph)?;
            let pr = placement.as_ref().map(|placement| placement.pr(&task.id));
            let (cursor, process);
            let initial = if let Some(step) = &stop {
                InitialRun::At(step)
            } else {
                cursor = serde_json::to_string(
                    &selection
                        .start
                        .as_ref()
                        .expect("a Run with work remaining")
                        .cursor,
                )?;
                process = carrier()?;
                InitialRun::Carried {
                    cursor: &cursor,
                    id: &process.0,
                    started: &process.1,
                }
            };
            ids = sqlite.admit_workspace_and_run(PreparedRunAdmission {
                task: &task.id,
                standing: StandingRun::Refuse(&identity),
                ownership: &ownership,
                placement: placement.as_ref().zip(pr.as_ref()).map(|(p, pr)| {
                    (
                        p.plan.worktree_path.as_path(),
                        p.workspace_slug.as_str(),
                        pr,
                    )
                }),
                graph: &saved_graph,
                initial,
                expected_auto: saved_auto.as_ref().map(|mark| mark.state),
                auto: configured.as_ref().map(|mark| (mark, true)),
            })?;
            running = stop.is_none();
            sqlite
                .task(&task.id)?
                .context("Work removed after admission")?
        };
        if receipt.as_ref().is_none_or(|r| r.milestone == "admitted") {
            crate::ops::workspace::restore_task_checkout(&store, &task, None, false).await?;
            sqlite.advance_creation(request_id, "placed", None)?;
        }
        if running {
            let row = crate::store::task_work::task_graph_row(sqlite, &task.id)?
                .context("Run removed after admission")?;
            let at = row
                .run
                .as_ref()
                .and_then(|(cursor, _)| row.graph.step_name_of(cursor));
            let label = format!(
                "{} from {}",
                row.graph.name,
                at.as_deref().unwrap_or(&row.step)
            );
            start = Some((
                label,
                sqlite
                    .latest_task_event(&task.id)?
                    .map_or(0, |event| event.id),
            ));
        } else {
            sqlite.advance_creation(request_id, "complete", None)?;
        }
        drop(admission);
        if ended {
            task::settle_pending_completion(&store, &mut task.clone()).await?;
        }
        task
    };
    Ok(Admission {
        store,
        request: request_id.clone(),
        ids,
        task,
        start,
        _request_lock: lock,
    })
}

fn receipt_ids(receipt: &CreationReceipt) -> Result<RunAdmissionIds> {
    let ids = receipt
        .result
        .as_ref()
        .context("Run admission receipt has no IDs")?;
    Ok(serde_json::from_value(ids.clone())?)
}

fn recover(
    sqlite: &SqliteStore,
    receipt: &CreationReceipt,
    task: &Task,
    ids: &RunAdmissionIds,
) -> Result<bool> {
    let current = sqlite
        .admitted_workspace(&task.id, ids)?
        .ok_or_else(replaced)?;
    let Some(recorded) = receipt.launch.as_ref() else {
        return Ok(false);
    };
    let original: AdmissionCarrier = serde_json::from_value(recorded.clone())?;
    if sqlite.admission_carrier_registered(&task.id, &original.carrier_id)? {
        return Ok(false);
    }
    let (_, old) = current
        .graph
        .run
        .as_ref()
        .filter(|(_, run)| run.id == original.carrier_id)
        .ok_or_else(|| {
            Error::new(
                ErrorCode::OutcomeUnknown,
                "The admitted carrier changed before registration could be confirmed",
            )
        })?;
    if carrier_may_run(old) {
        return Err(Error::new(
            ErrorCode::Busy,
            "The admitted carrier has not registered its Graph yet",
        )
        .into());
    }
    let (id, begun) = carrier()?;
    if !sqlite.reattach_admitted_run(
        &task.id,
        &receipt.request_id,
        &ids.run_id,
        &old.id,
        (&id, &begun),
    )? {
        return Err(replaced().into());
    }
    Ok(true)
}

fn replaced() -> Error {
    Error::new(
        ErrorCode::OutcomeUnknown,
        "The admitted Workspace or Run was removed or replaced",
    )
}

fn project(
    sqlite: &SqliteStore,
    request: &str,
    task: &TaskId,
    ids: &RunAdmissionIds,
) -> Result<RunAdmitResult> {
    let saved = sqlite.admitted_workspace(task, ids)?.ok_or_else(replaced)?;
    let graph = decode_row(saved.graph.clone())?;
    let (state, sentence) = if let Some((cursor, carrier)) = &graph.run {
        let at = graph
            .graph
            .step_name_of(cursor)
            .unwrap_or_else(|| graph.step.clone());
        let attempt_alive = saved.latest_attempt.as_ref().is_some_and(|attempt| {
            crate::process::RecordedProcess::from(attempt).evidence()
                == crate::store::ProcessIdentityEvidence::Live
        });
        if carrier_may_run(carrier) || attempt_alive {
            (
                RunState::Running,
                format!("Running {at} on {}.", graph.graph.name),
            )
        } else if saved.latest_attempt.as_ref().map(Execution::result)
            == Some(ExecutionResult::Failed)
        {
            (
                RunState::Failed,
                format!("{} failed at {at}.", graph.graph.name),
            )
        } else {
            (
                RunState::Interrupted,
                format!("{} stopped at {at}.", graph.graph.name),
            )
        }
    } else if graph.step == crate::task_graph::END {
        (
            RunState::Ended,
            format!("Reached the end of {}.", graph.graph.name),
        )
    } else {
        (
            RunState::Waiting,
            format!("Waiting at {} on {}.", graph.step, graph.graph.name),
        )
    };
    Ok(RunAdmitResult {
        request_id: request.to_owned(),
        work_id: WorkId::parse(task.as_str())?,
        workspace: crate::ops::workspace::project(saved)?,
        run_id: ids.run_id.clone(),
        state,
        sentence,
    })
}

pub(super) fn stop_at(
    graph: &crate::task_graph::CapturedGraph,
    start: &task::RunStart,
    through: bool,
    auto: Option<AutoState>,
    merges: fn(&[String]) -> bool,
) -> Option<String> {
    graph
        .interactive_at(&start.place)
        .filter(|_| !through && auto != Some(AutoState::On))
        .map(str::to_owned)
        .or_else(|| {
            (auto == Some(AutoState::Off))
                .then(|| graph.landing_at(&start.place, merges))
                .flatten()
        })
}
