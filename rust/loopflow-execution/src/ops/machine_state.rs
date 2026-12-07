//! This Machine's execution readings, derived from its store in one snapshot
//! and never kept as a separate queue.

use std::collections::{BTreeMap, HashMap};

use loopflow_model::contract::{
    CheckpointParty, MachineState, ReadyItem, ReadyItemKind, ReadyList, RunState, RunStatus,
    SessionStatus, WorkState,
};
use loopflow_model::durable::{MachineRef, TaskId};
use loopflow_model::id::WorkId;
use loopflow_model::session::SessionState;
use loopflow_storage::sqlite::machine_state::WorkFacts;
use loopflow_storage::sqlite::SqliteStore;

use crate::store::task_work::decode_row;

/// This Machine's Works, Workspaces and Sessions, from its store.
pub fn machine() -> anyhow::Result<MachineState> {
    machine_state(&local_store()?)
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

fn machine_ref(store: &SqliteStore) -> anyhow::Result<MachineRef> {
    let machine = crate::store::machines::local_machine(store)?;
    Ok(MachineRef {
        id: Some(machine.id),
        label: machine.label,
    })
}

/// Every Work with a live primary Run, a live Workspace, a live Session or
/// a person's open view here. A closed Session is history, not state.
pub fn machine_state(store: &SqliteStore) -> anyhow::Result<MachineState> {
    let machine = machine_ref(store)?;
    let observed_at = loopflow_storage::rows::now_unix();
    let filter = crate::session::SessionFilter {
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
            work_state(
                work,
                checkpoints.remove(&key).unwrap_or_default(),
                sessions.remove(&Some(key)).unwrap_or_default(),
            )
        })
        .collect::<anyhow::Result<_>>()?;
    Ok(MachineState {
        machine,
        observed_at,
        works,
        unbound_workspaces: facts
            .unbound_workspaces
            .into_iter()
            .map(super::workspace::project)
            .collect::<anyhow::Result<_>>()?,
        unbound_sessions,
    })
}

fn work_state(
    facts: WorkFacts,
    checkpoints: Vec<loopflow_model::contract::Checkpoint>,
    sessions: Vec<SessionStatus>,
) -> anyhow::Result<WorkState> {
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
        (Some((_, sentence)), _) => sentence.clone(),
        (None, Some(workspace)) => format!("Checked out at {}.", workspace.path),
        (None, None) if !sessions.is_empty() => "A Session is running for it here.".into(),
        (None, None) => "Open here with nothing running.".into(),
    };
    Ok(WorkState {
        work_id: WorkId::parse(facts.work.as_str())?,
        open: facts.open,
        primary_run: primary_run.map(|(status, _)| status),
        checkpoints,
        workspaces,
        sessions,
        sentence,
    })
}

/// What waits for the person on this Machine, from its store.
pub fn ready() -> anyhow::Result<ReadyList> {
    ready_list(&local_store()?)
}

/// What waits for the person here. A checkpoint addressed to an open
/// parent's Session stays with that Session and off this list.
pub fn ready_list(store: &SqliteStore) -> anyhow::Result<ReadyList> {
    let machine = machine_ref(store)?;
    let items = store
        .waiting_checkpoints()?
        .into_iter()
        .filter(|waiting| waiting.checkpoint.addressee == CheckpointParty::Person)
        .map(|waiting| {
            let checkpoint = waiting.checkpoint;
            Ok(ReadyItem {
                key: format!(
                    "checkpoint:{}:{}",
                    checkpoint.stop_id, checkpoint.generation
                ),
                work_id: Some(WorkId::parse(waiting.work.as_str())?),
                sentence: format!("{} is waiting for your answer.", checkpoint.question),
                kind: ReadyItemKind::Checkpoint { checkpoint },
            })
        })
        .collect::<anyhow::Result<_>>()?;
    Ok(ReadyList {
        machine,
        observed_at: loopflow_storage::rows::now_unix(),
        items,
    })
}
