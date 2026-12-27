//! Admit a primary Run, then realize its durable reservation outside SQLite.

use std::fs::File;
use std::path::Path;

use anyhow::{Context, Result};
use loopflow_model::contract::{FlowSelector, RunAdmitRequest, RunAdmitResult, RunState};
use loopflow_model::durable::TaskId;
use loopflow_model::id::{LfProcessId, WorkId};
use loopflow_storage::graph_process::{ExecutionStart, RunOwner};
use loopflow_storage::sqlite::creation::{CreationReceipt, RecoveryDisposition};
use loopflow_storage::sqlite::run_admission::{
    AdmissionCarrier, InitialRun, PreparedRunAdmission, PrimaryRun, RunAdmissionIds, KIND,
};
use loopflow_storage::sqlite::{Auto, SqliteStore};
use loopflow_storage::work::task::Task;

use crate::engine::{creation, Error, ErrorCode};
use crate::journal;
use crate::ops::task::{self, definitions::DefinitionRoot, pause, TaskProcessOptions};
use crate::ops::workspace::{self, CheckoutSource};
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
    pub(in crate::ops) newly_ended: bool,
    // Keep retries out until registration or until this process stops trying.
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

fn carrier() -> Result<(LfProcessId, ExecutionStart)> {
    let carrier = journal::current_lf_process_id()
        .zip(journal::current_execution_start())
        .context("a Run requires a registered Process")?;
    journal::mark_run_owner(RunOwner::TaskCarrier);
    Ok(carrier)
}

/// Resolve the same target before launching a carrier and under its creation lock.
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
    let saved = sqlite.task(&TaskId::from_raw(work_id.as_str()))?;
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
        (None, None) => {
            return Err(
                Error::new(ErrorCode::NotFound, format!("Work {work_id} was not found")).into(),
            );
        }
    };
    let checkout = crate::repository::location::require_checkout(sqlite, &task.repository_id)
        .map_err(|error| match &receipt {
            Some(receipt) => Error::new(ErrorCode::OutcomeUnknown, &receipt.explanation).into(),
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
            _ => return Err(Error::new(ErrorCode::OutcomeUnknown, &receipt.explanation).into()),
        }
    } else {
        // Report a primary Run even when its Work is paused or its Graph is gone.
        // Admission checks again inside the transaction.
        sqlite.require_new_run(&task.id)?;
    }

    let _launch = pause::admit_launch(sqlite, &task.id)?;
    let (task, ids, running, newly_ended, revision) = if let Some(receipt) = &receipt {
        let ids = receipt_ids(receipt)?;
        let running = recover(sqlite, receipt, &task, &ids)?;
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
            .map_err(|error| Error::new(ErrorCode::Invalid, error.to_string()))?;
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
        let initial = initial_run(&selection, auto, merges)?;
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
            matches!(initial, InitialRun::Carried { .. }),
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
    let loopflow_storage::sqlite::runs::RunPosition::Primary(primary) = &current.run.position
    else {
        return Err(replaced().into());
    };
    if current.workspace.workspace.ended_at.is_some() {
        return Err(replaced().into());
    }
    let (_, old) = primary
        .saved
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
    let ownership = crate::store::ownership::acquire(sqlite, sqlite.task_scope(&task.id)?)?;
    let (id, begun) = carrier()?;
    if !sqlite.reattach_admitted_run(
        &task.id,
        &receipt.creation_id,
        &ids.run_id,
        &old.id,
        (&id, &begun),
        &ownership,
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
    let (state, sentence) = super::read::reading(&saved.run)?;
    let (state, sentence) =
        if saved.workspace.workspace.ended_at.is_some() && state != RunState::Ended {
            (RunState::Ended, "The admitted Workspace retired.".into())
        } else {
            (state, sentence)
        };
    Ok(RunAdmitResult {
        creation_id: request.to_owned(),
        work_id: WorkId::parse(task.as_str())?,
        workspace: crate::ops::workspace::project(saved.workspace)?,
        run_id: ids.run_id.clone(),
        state,
        sentence,
    })
}

/// The state, sentence and current step of the Work’s primary Run.
pub(in crate::ops) fn primary_state(
    primary: &loopflow_storage::sqlite::runs::PrimaryPosition,
) -> Result<(RunState, String, Option<String>)> {
    let graph = decode_row(primary.saved.clone())?;
    let latest_attempt = primary.latest_attempt.as_ref();
    if let Some((cursor, carrier)) = &graph.run {
        let at = graph
            .graph
            .step_name_of(cursor)
            .unwrap_or_else(|| graph.step.clone());
        use crate::store::ProcessIdentityEvidence::{Dead, Live, Unknown};
        let (state, sentence) =
            match crate::process::os_process::run_evidence(latest_attempt, &primary.steps) {
                Dead if !carrier_may_run(carrier) => {
                    super::read::stopped(&graph.graph.name, Some(&at), latest_attempt)
                }
                Unknown if !carrier_may_run(carrier) => (
                    RunState::Running,
                    format!(
                        "Cannot confirm whether {at} on {} is still running.",
                        graph.graph.name
                    ),
                ),
                Live | Dead | Unknown => (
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
    let (state, sentence) =
        if graph.breakpoint.is_some() || graph.released_wait.is_some() || primary.external_wait {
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
    let (InitialRun::Carried { .. }, Some(start)) = (initial, &selection.start) else {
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
    let (id, started) = carrier()?;
    Ok(InitialRun::Carried {
        cursor: serde_json::to_string(&start.cursor)?,
        id,
        started,
    })
}
