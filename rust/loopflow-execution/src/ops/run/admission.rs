//! Admit a primary Run, then realize its durable reservation outside SQLite.

use std::fs::File;
use std::path::Path;

use anyhow::{Context, Result};
use loopflow_model::contract::{FlowSelector, RunAdmitRequest, RunAdmitResult, RunState};
use loopflow_model::id::WorkId;
use loopflow_storage::graph_process::{GraphLaunch, RunOwner};
use loopflow_storage::sqlite::creation::{CreationReceipt, RecoveryDisposition};
use loopflow_storage::sqlite::run_admission::{
    InitialRun, PreparedRunAdmission, PrimaryRun, RunAdmissionIds, KIND,
};
use loopflow_storage::sqlite::{Auto, SqliteStore};
use loopflow_storage::work::task::Task;

use crate::engine::{creation, Error, ErrorCode};
use crate::journal;
use crate::ops::task::{self, definitions::DefinitionRoot, pause, TaskProcessOptions};
use crate::ops::workspace::{self, CheckoutSource};
use crate::store::task_work::decode_row;

/// A primary Run and the launch this process owes it, if any.
#[derive(Debug)]
pub struct Admission {
    store: crate::store::SharedStore,
    request: String,
    ids: RunAdmissionIds,
    pub task: Task,
    /// Label and interrupt cursor when this process must start the Graph.
    pub start: Option<(String, i64)>,
    pub(in crate::ops) newly_ended: bool,
    // Keep retries out until checkout restoration and launch reporting finish.
    _request_lock: Option<File>,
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

fn launch(
    graph: &crate::task_graph::CapturedGraph,
    repo: &Path,
    cwd: &Path,
) -> Result<GraphLaunch> {
    let (id, started) = journal::current_lf_process_id()
        .zip(journal::current_execution_start())
        .context("a Run requires a registered Process")?;
    let compiled = crate::graph::compiled::compile(&graph.name, &graph.steps);
    journal::mark_run_owner(RunOwner::GraphRun);
    Ok(GraphLaunch {
        id,
        started,
        compiled,
        repo: Some(repo.display().to_string()),
        cwd: Some(cwd.display().to_string()),
        held_terminal: crate::transport::held_in(),
    })
}

/// Resolve the same target before launch and under its creation lock.
/// Without the checkout we cannot verify the fingerprint of a saved request.
pub(crate) fn admission_target(
    sqlite: &SqliteStore,
    request: &RunAdmitRequest,
) -> Result<(
    Task,
    crate::repository::CanonicalRepo,
    Option<CreationReceipt>,
)> {
    let request_id = &request.creation_id;
    let work_id = &request.work_id;
    let receipt = sqlite.creation_receipt(request_id)?;
    if receipt.as_ref().is_some_and(|r| r.kind != KIND) {
        return Err(Error::conflict(format!(
            "creation request {request_id} has different content"
        ))
        .into());
    }
    let saved = sqlite.task(work_id)?;
    let task = match (saved, receipt.as_ref()) {
        (Some(task), _) => task,
        (None, Some(receipt)) if receipt.disposition == RecoveryDisposition::Inspect => {
            return Err(Error::unconfirmed(&receipt.explanation).into());
        }
        (None, Some(_)) => {
            return Err(Error::conflict(format!(
                "creation request {request_id} has different content"
            ))
            .into())
        }
        (None, None) => {
            return Err(
                Error::new(ErrorCode::NotFound, format!("Work {work_id} was not found")).into(),
            );
        }
    };
    let checkout = crate::repository::location::require_checkout(sqlite, &task.repository_id)
        .map_err(|error| match &receipt {
            Some(receipt) => Error::unconfirmed(&receipt.explanation).into(),
            None => error,
        })?;
    Ok((task, checkout, receipt))
}

/// Admit a Run for retained Work, or recover the one this exact request committed.
/// Unlike the legacy continue command, admission never advances a primary Run.
pub(in crate::ops) async fn admit(
    store: &crate::store::SharedStore,
    request: &RunAdmitRequest,
    merges: fn(&[String]) -> bool,
) -> Result<Admission> {
    let RunAdmitRequest {
        creation_id: request_id,
        flow,
        from,
        agent,
        approve,
        ..
    } = request;
    let (graph, yaml) = match flow {
        Some(FlowSelector::Named { name }) => (Some(name), None),
        Some(FlowSelector::Inline { yaml }) => (None, Some(yaml)),
        None => (None, None),
        Some(_) => return Err(Error::new(ErrorCode::Invalid, "Unsupported Flow selector").into()),
    };
    creation::validate_id(request_id)?;
    let lock = creation::lock(request_id)?;
    let sqlite = &store.sqlite;
    let (task, checkout, receipt) = admission_target(sqlite, request)?;
    let repo = checkout.as_path();
    // Keep the stored fingerprint of admissions made before the wire shape changed.
    let identity = creation::identity(
        KIND,
        request_id,
        &(repo, &task.id, graph, yaml, from, agent, approve),
        true,
    )?;

    let admitted = |task, ids, start: Option<_>, newly_ended| {
        let request_lock = start.is_some().then_some(lock);
        Admission {
            store: store.clone(),
            request: request_id.clone(),
            ids,
            task,
            start,
            newly_ended,
            _request_lock: request_lock,
        }
    };
    if let Some(receipt) = &receipt {
        sqlite.check_creation(&identity)?;
        match receipt.disposition {
            RecoveryDisposition::Complete => {
                return Ok(admitted(task, receipt_ids(receipt)?, None, false));
            }
            RecoveryDisposition::Continue => {}
            _ => return Err(Error::unconfirmed(&receipt.explanation).into()),
        }
    } else {
        // Report a primary Run even when its Work is paused or its Graph is gone.
        // Admission checks again inside the transaction.
        sqlite.require_new_run(&task.id)?;
    }

    let _launch = pause::admit_launch(sqlite, &task.id)?;
    let (task, ids, running, newly_ended, revision) = if let Some(receipt) = &receipt {
        let ids = receipt_ids(receipt)?;
        let running = recover(sqlite, repo, &task, &ids)?;
        (task, ids, running, false, None)
    } else {
        let opts = TaskProcessOptions::default();
        let ownership = task::validate_task_target(store, repo, &task, &opts, false).await?;
        let placement = if task.worktree.is_none() {
            Some(
                crate::ops::workspace::prepare_new_checkout(store, repo, &task, &opts, None)
                    .await?,
            )
        } else {
            None
        };
        let revision =
            workspace::checkout_commit(store, repo, &task, placement.as_ref(), false).await?;
        let definitions =
            DefinitionRoot::for_task(repo, &task, placement.as_ref(), revision.as_deref())?;
        let flow = yaml
            .map(|yaml| definitions.compile_inline(yaml))
            .transpose()
            .map_err(|error| Error::machine(ErrorCode::Invalid, error.to_string()))?;
        let selection = task::select_task_run_at(
            store,
            &task,
            || Ok(definitions),
            &TaskProcessOptions {
                graph: graph.cloned(),
                flow,
                from: from.clone(),
                ..opts.clone()
            },
            merges,
            None,
            None,
        )
        .map_err(|error| Error::refused(&error.into(), ErrorCode::Invalid))?;
        let configured = selection.graph.configured_auto();
        let saved_auto = sqlite.task_auto(&task.id)?;
        let auto = saved_auto.as_ref().or(configured.as_ref());
        let initial = initial_run(&selection, auto, merges, repo, &task, placement.as_ref())?;
        validate_agents(
            &selection,
            &initial,
            repo,
            &task,
            placement.as_ref(),
            revision.as_deref(),
        )?;
        let saved_graph = serde_json::to_string(selection.graph.graph())?;
        let ids = sqlite.admit_workspace_and_run(PreparedRunAdmission {
            task: &task.id,
            primary: PrimaryRun::Refuse(&identity),
            ownership: &ownership,
            placement: placement
                .as_ref()
                .map(|p| (p.plan.worktree_path.as_path(), p.pr(&task.id))),
            graph: &saved_graph,
            initial: &initial,
            expected_auto: saved_auto.as_ref().map(|mark| mark.state),
            auto: configured.as_ref().map(|mark| (mark, true)),
        })?;
        let task = sqlite
            .task(&task.id)?
            .context("Work removed after admission")?;
        (
            task,
            ids,
            matches!(initial, InitialRun::Attempt { .. }),
            selection.start.is_none(),
            revision,
        )
    };
    if receipt.as_ref().is_none_or(|r| r.milestone == "admitted") {
        workspace::restore_task_checkout(
            store,
            &task,
            CheckoutSource::prepared(revision.as_deref()),
            false,
        )
        .await?;
        sqlite.advance_creation(request_id, "placed", None)?;
    }
    let start = if running {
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
        Some((
            label,
            sqlite
                .latest_task_event(&task.id)?
                .map_or(0, |event| event.id),
        ))
    } else {
        sqlite.advance_creation(request_id, "complete", None)?;
        None
    };
    Ok(admitted(task, ids, start, newly_ended))
}

fn receipt_ids(receipt: &CreationReceipt) -> Result<RunAdmissionIds> {
    let ids = receipt
        .result
        .as_ref()
        .context("Run admission receipt has no IDs")?;
    Ok(serde_json::from_value(ids.clone())?)
}

fn recover(sqlite: &SqliteStore, repo: &Path, task: &Task, ids: &RunAdmissionIds) -> Result<bool> {
    let current = sqlite
        .admitted_workspace(&task.id, ids)?
        .ok_or_else(replaced)?;
    let loopflow_storage::sqlite::runs::RunPosition::Primary(primary) = &current.run.position
    else {
        return Err(replaced().into());
    };
    if current.workspace.workspace.ended_at.is_some() {
        return Err(replaced().into());
    }
    // A receipt identifies the Run. Only a dead attempt that never started a
    // step needs reattachment. All other retries report the current state.
    let Some(old) = &primary.latest_attempt else {
        return Ok(false);
    };
    if crate::process::os_process::run_evidence(&primary.open_processes)
        != crate::store::ProcessIdentityEvidence::Dead
        || sqlite.attempt_started_steps(&old.id)?
    {
        return Ok(false);
    }
    let ownership = crate::store::ownership::acquire(sqlite, sqlite.task_scope(&task.id)?)?;
    let graph = serde_json::from_str(&primary.graph)?;
    let attempt = launch(&graph, repo, task.worktree()?)?;
    if !sqlite.reattach_admitted_run(&task.id, &ids.run_id, &old.id, &attempt, &ownership)? {
        return Err(replaced().into());
    }
    Ok(true)
}

fn replaced() -> Error {
    Error::unconfirmed("The admitted Workspace or Run was removed or replaced")
}

fn project(
    sqlite: &SqliteStore,
    request: &str,
    task: &WorkId,
    ids: &RunAdmissionIds,
) -> Result<RunAdmitResult> {
    let saved = sqlite.admitted_workspace(task, ids)?.ok_or_else(replaced)?;
    let (state, sentence) = super::read::reading(&saved.run)?;
    let (state, sentence) =
        if saved.workspace.workspace.ended_at.is_some() && state != RunState::Ended {
            (RunState::Ended, "The admitted Workspace retired.".into())
        } else {
            (state, sentence)
        };
    Ok(RunAdmitResult {
        creation_id: request.to_owned(),
        work_id: task.clone(),
        workspace: crate::ops::workspace::project(saved.workspace)?,
        run_id: ids.run_id.clone(),
        state,
        sentence,
    })
}

/// The state, sentence and current step of the Work’s primary Run.
pub(in crate::ops) fn primary_state(
    primary: &loopflow_storage::sqlite::task_work::SavedTaskGraphRow,
) -> Result<(RunState, String, Option<String>)> {
    let graph = decode_row(primary.clone())?;
    let latest_attempt = primary.latest_attempt.as_ref();
    if let Some((cursor, _)) = &graph.run {
        let at = graph
            .graph
            .step_name_of(cursor)
            .unwrap_or_else(|| graph.step.clone());
        use crate::store::ProcessIdentityEvidence::{Dead, Live, Unknown};
        let (state, sentence) = match graph.evidence {
            Dead => super::read::stopped(&graph.graph.name, Some(&at), latest_attempt),
            Unknown => (
                RunState::Running,
                format!(
                    "Cannot confirm whether {at} on {} is still running.",
                    graph.graph.name
                ),
            ),
            Live => (
                RunState::Running,
                format!("Running {at} on {}.", graph.graph.name),
            ),
        };
        return Ok((state, sentence, Some(at)));
    }
    if graph.step == crate::task_graph::END {
        return Ok((
            RunState::Ended,
            format!("Reached the end of {}.", graph.graph.name),
            None,
        ));
    }
    let (state, sentence) = if graph.breakpoint.is_some() || primary.external_wait {
        (
            RunState::Waiting,
            format!("Waiting at {} on {}.", graph.step, graph.graph.name),
        )
    } else {
        (
            RunState::Interrupted,
            format!("{} stopped at {}.", graph.graph.name, graph.step),
        )
    };
    Ok((state, sentence, Some(graph.step)))
}

pub(super) fn validate_agents(
    selection: &task::TaskRunSelection,
    initial: &InitialRun,
    repo: &Path,
    task: &Task,
    placement: Option<&workspace::TaskPlacement>,
    revision: Option<&str>,
) -> Result<(), Error> {
    let (InitialRun::Attempt { .. }, Some(start)) = (initial, &selection.start) else {
        return Ok(());
    };
    let skills = crate::task_graph::reachable_skills(&selection.graph.graph().steps, &start.place);
    if skills.is_empty() {
        return Ok(());
    }
    let settings = match &selection.graph {
        task::SelectedGraph::TakeUp(_, settings) => settings.clone(),
        task::SelectedGraph::Continue(_) => {
            let definitions = DefinitionRoot::for_task(repo, task, placement, revision)
                .map_err(Error::preflight)?;
            crate::config::resolved_for_task(definitions.path(), repo, Some(task.id.as_str()))
                .map_err(Error::preflight)?
        }
    };
    settings
        .config
        .require_agents(&skills)
        .map_err(Error::preflight)
}

pub(super) fn initial_run(
    selection: &task::TaskRunSelection,
    auto: Option<&Auto>,
    merges: fn(&[String]) -> bool,
    repo: &Path,
    task: &Task,
    placement: Option<&workspace::TaskPlacement>,
) -> Result<InitialRun> {
    let Some(start) = &selection.start else {
        return Ok(InitialRun::At(crate::task_graph::END.into()));
    };
    let graph = selection.graph.graph();
    if start.cursor.stops_at_landing(auto) {
        if let Some(step) = graph.landing_at(&start.place, merges) {
            return Ok(InitialRun::At(step));
        }
    }
    let cwd = match placement {
        Some(placement) => &placement.plan.worktree_path,
        None => task.worktree()?,
    };
    Ok(InitialRun::Attempt {
        cursor: serde_json::to_string(&start.cursor)?,
        launch: Box::new(launch(graph, repo, cwd)?),
    })
}
