//! This Machine's execution readings, derived from its store in one snapshot
//! and never kept as a separate queue.

use std::collections::{BTreeMap, HashMap};

use loopflow_model::contract::{
    CheckpointParty, MachineState, ProviderLimit, RunState, RunStatus, SessionStatus,
    WorkExecution, WorkExecutionStatus,
};
use loopflow_model::delivery::PrLandingState;
use loopflow_model::durable::TaskId;
use loopflow_model::id::WorkId;
use loopflow_model::session::SessionState;
use loopflow_storage::sqlite::machine_state::WorkFacts;
use loopflow_storage::sqlite::SqliteStore;

use crate::store::task_work::decode_row;

/// This Machine's Works, Workspaces and Sessions, from its store.
pub fn machine() -> anyhow::Result<MachineState> {
    let store = local_store()?;
    let _snapshot = store.read_snapshot()?;
    machine_state(&store)
}

/// How a person names each of `works` here: its path, else its short ID.
pub fn work_labels<'a>(
    works: impl IntoIterator<Item = &'a WorkId>,
) -> anyhow::Result<HashMap<WorkId, String>> {
    let store = local_store()?;
    works
        .into_iter()
        .map(|work| {
            let label = store.work_label(&TaskId::from_raw(work.as_str()))?;
            Ok((work.clone(), label))
        })
        .collect()
}

pub(super) fn local_store() -> anyhow::Result<SqliteStore> {
    let path = crate::store::database_path_from_env()?;
    Ok(crate::store::opening::open_read_only_validated(&path)?)
}

/// Every Work with a live primary Run, a live Workspace, a live Session or
/// a person's open view here. A closed Session is history, not state.
pub fn machine_state(store: &SqliteStore) -> anyhow::Result<MachineState> {
    let observed_at = loopflow_storage::rows::now_unix();
    let mut sessions = sessions(store, None, observed_at)?;
    let unbound_sessions = sessions.remove(&None).unwrap_or_default();
    let also = sessions
        .keys()
        .flatten()
        .map(|work| TaskId::from_raw(work.clone()))
        .collect::<Vec<_>>();
    let facts = store.machine_facts(&also)?;
    let mut checkpoints: BTreeMap<String, Vec<_>> = BTreeMap::new();
    for waiting in facts.checkpoints {
        checkpoints
            .entry(waiting.work.as_str().to_owned())
            .or_default()
            .push(waiting.checkpoint);
    }
    let works = facts
        .works
        .into_iter()
        .map(|work| {
            let key = work.work.as_str().to_owned();
            work_execution(
                work,
                checkpoints.remove(&key).unwrap_or_default(),
                sessions.remove(&Some(key)).unwrap_or_default(),
            )
        })
        .collect::<anyhow::Result<_>>()?;
    Ok(MachineState {
        observed_at,
        works,
        unbound_workspaces: facts
            .unbound_workspaces
            .into_iter()
            .map(super::workspace::project)
            .collect::<anyhow::Result<_>>()?,
        unbound_sessions,
        provider_limits: facts
            .provider_waits
            .into_iter()
            .filter(|wait| !crate::observe::deadline(wait.retry_at))
            .map(|wait| ProviderLimit {
                sentence: format!(
                    "{}: {}. Retrying at {}.",
                    wait.provider,
                    wait.reason.trim_end_matches('.'),
                    crate::output::format_time(wait.retry_at)
                ),
                provider: wait.provider,
                reason: wait.reason,
                retry_at: wait.retry_at,
            })
            .collect(),
    })
}

pub(super) fn execution(store: &SqliteStore, work: &WorkId) -> anyhow::Result<WorkExecution> {
    let _snapshot = store.read_snapshot()?;
    let task = TaskId::from_raw(work.as_str());
    let (facts, checkpoints) = store.work_execution_facts(task)?;
    let mut sessions = sessions(store, Some(work), loopflow_storage::rows::now_unix())?;
    work_execution(
        facts,
        checkpoints,
        sessions.remove(&Some(work.to_string())).unwrap_or_default(),
    )
}

fn sessions(
    store: &SqliteStore,
    work: Option<&WorkId>,
    observed_at: i64,
) -> anyhow::Result<BTreeMap<Option<String>, Vec<SessionStatus>>> {
    let filter = crate::session::SessionFilter {
        bound_work: work.cloned(),
        headless: true,
        raw: false,
        limit: 0,
        ..Default::default()
    };
    let mut sessions: BTreeMap<Option<String>, Vec<SessionStatus>> = BTreeMap::new();
    for summary in crate::store::session_projection::session_summaries(store, &filter, observed_at)?
    {
        let state = super::session::session_state(&summary);
        if state == SessionState::Closed {
            continue;
        }
        let work = summary
            .task_id
            .as_ref()
            .map(|task| task.as_str().to_owned())
            .or_else(|| {
                summary
                    .wave_id
                    .as_ref()
                    .map(|wave| wave.as_str().to_owned())
            });
        sessions.entry(work).or_default().push(SessionStatus {
            availability: super::session::session_availability(&summary),
            id: summary.id,
            title: summary.title,
            state,
        });
    }
    Ok(sessions)
}

fn work_execution(
    facts: WorkFacts,
    checkpoints: Vec<loopflow_model::contract::Checkpoint>,
    sessions: Vec<SessionStatus>,
) -> anyhow::Result<WorkExecution> {
    let primary_run = facts
        .standing
        .map(|(id, standing)| -> anyhow::Result<_> {
            let row = decode_row(standing.saved)?;
            let (state, sentence) =
                super::run::standing_state(&row, standing.latest_attempt.as_ref());
            let current_step_id = facts
                .current_step
                .filter(|(_, stop)| *stop || state == RunState::Running)
                .map(|(step, _)| step);
            Ok((
                RunStatus {
                    id,
                    state,
                    current_step_id,
                },
                sentence,
            ))
        })
        .transpose()?;
    let workspaces = facts
        .workspaces
        .into_iter()
        .map(super::workspace::project)
        .collect::<anyhow::Result<Vec<_>>>()?;
    let sentence = match (&primary_run, workspaces.first()) {
        _ if facts.held => "Held here.".into(),
        (Some((_, sentence)), _) => sentence.clone(),
        (None, Some(workspace)) => format!("Checked out at {}.", workspace.path),
        (None, None) if !sessions.is_empty() => "A Session is here.".into(),
        (None, None) if facts.open => "Watching here with nothing running.".into(),
        (None, None) => "Idle here.".into(),
    };
    let status = if facts.held {
        WorkExecutionStatus::Held
    } else if checkpoints
        .iter()
        .any(|checkpoint| checkpoint.addressee == CheckpointParty::Person)
        || workspaces.iter().any(|workspace| {
            workspace
                .landing
                .as_ref()
                .is_some_and(|landing| landing.state == PrLandingState::Blocked)
        })
    {
        WorkExecutionStatus::Ready
    } else {
        match primary_run.as_ref().map(|(run, _)| run.state) {
            Some(RunState::Running) => WorkExecutionStatus::Running,
            Some(RunState::Waiting) => WorkExecutionStatus::Waiting,
            _ => WorkExecutionStatus::Idle,
        }
    };
    Ok(WorkExecution {
        work_id: WorkId::parse(facts.work.as_str())?,
        watching: facts.open,
        status,
        primary_run: primary_run.map(|(status, _)| status),
        checkpoints,
        workspaces,
        sessions,
        sentence,
    })
}
