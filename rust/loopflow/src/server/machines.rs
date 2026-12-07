//! All-Machines reads ask each peer only for its own execution.
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use loopflow_execution::machine::client::Connection;
use loopflow_execution::{observe, store};
use loopflow_model::contract::{
    MachineReading, MachineReadingValue, MachineState, WorkExecutionStatus,
};
use loopflow_model::durable::Machine;
use serde_json::Value;
use tokio::sync::{watch, Notify};
use tokio_util::task::AbortOnDropHandle;

use super::peers::{wrong_machine, PeerPool, PeerSubscription, MACHINE_READ_TIME};
use super::wire::ServerMessage;
use crate::lf::commands::read::Read;

pub(super) const RECONNECT: Duration = Duration::from_secs(5);

pub(super) struct Roster {
    pub local: Machine,
    pub peers: Vec<Machine>,
}

pub(super) fn roster() -> Result<Roster> {
    let store = store::read_existing_registry()?.context("Machine registry is unavailable")?;
    let _snapshot = store.sqlite.read_snapshot()?;
    let local = store::machines::local_machine(&store.sqlite)?;
    let mut peers = BTreeMap::new();
    for machine in store::machines::machines(&store.sqlite)? {
        if machine.is_local()
            || machine.route.trim().is_empty()
            || peers.contains_key(machine.id.as_str())
            || store
                .sqlite
                .rental_for_machine(&machine.id)?
                .is_some_and(|rental| !rental.state.is_live())
        {
            continue;
        }
        peers.insert(machine.id.to_string(), machine);
    }
    Ok(Roster {
        local,
        peers: peers.into_values().collect(),
    })
}

pub(crate) fn read_offline(status: Option<&[WorkExecutionStatus]>) -> Result<Value> {
    observe::Cache::shared().read_once(|| read(status, &PeerPool::default(), HashMap::new))
}

pub(super) fn read(
    status: Option<&[WorkExecutionStatus]>,
    pool: &PeerPool,
    held: impl FnOnce() -> HashMap<String, MachineState>,
) -> Result<Value> {
    let Roster { local, peers } = roster()?;
    let source = Read::MachineStateGet { status: None };
    let (state, answers) = std::thread::scope(|scope| {
        let source = &source;
        let reads = peers
            .iter()
            .map(|machine| {
                scope.spawn(move || {
                    pool.query_resident(machine, source)
                        .and_then(|response| Ok(serde_json::from_value(response.result)?))
                })
            })
            .collect::<Vec<_>>();
        let local = loopflow_execution::ops::machine_state::machine()?;
        let answers = reads
            .into_iter()
            .map(|read| read.join().expect("Machine read worker panicked"))
            .collect::<Vec<_>>();
        anyhow::Ok((local, answers))
    })?;
    let mut cached = if answers
        .iter()
        .any(|answer| answer.as_ref().is_err_and(|error| !wrong_machine(error)))
    {
        held()
    } else {
        HashMap::new()
    };
    let mut readings = vec![local_reading(&local, state)];
    readings.extend(peers.iter().zip(answers).map(|(machine, answer)| {
        let reading = match answer {
            Ok(value) => MachineReadingValue::Live { value },
            Err(error) if wrong_machine(&error) => unreachable(machine, error.to_string()),
            Err(error) => cached
                .remove(machine.id.as_str())
                .map_or_else(|| unreachable(machine, error.to_string()), cached_reading),
        };
        named(machine, reading)
    }));
    filter(&mut readings, status);
    Ok(serde_json::to_value(readings)?)
}

pub(super) fn filter(
    readings: &mut [MachineReading<MachineState>],
    status: Option<&[WorkExecutionStatus]>,
) {
    if let Some(status) = status {
        for reading in readings {
            if let MachineReadingValue::Live { value } | MachineReadingValue::Cached { value, .. } =
                &mut reading.reading
            {
                value.filter(status);
            }
        }
    }
}

pub(super) fn local_reading(
    machine: &Machine,
    value: MachineState,
) -> MachineReading<MachineState> {
    let mut reading = named(machine, MachineReadingValue::Live { value });
    if machine
        .label
        .as_deref()
        .is_none_or(|label| label.trim().is_empty())
    {
        let host = store::ownership::local_label();
        if !host.trim().is_empty() {
            reading.label = host;
        }
    }
    reading
}

fn unreachable(machine: &Machine, reason: String) -> MachineReadingValue<MachineState> {
    let observed_at = machine.observed_at.unix_timestamp();
    MachineReadingValue::Unreachable {
        last_seen_at: (observed_at > 0).then_some(observed_at),
        reason,
    }
}

fn cached_reading(value: MachineState) -> MachineReadingValue<MachineState> {
    MachineReadingValue::Cached {
        at: value.observed_at,
        value,
    }
}

fn named(
    machine: &Machine,
    reading: MachineReadingValue<MachineState>,
) -> MachineReading<MachineState> {
    let label = machine
        .label
        .clone()
        .filter(|label| !label.trim().is_empty())
        .unwrap_or_else(|| machine.id.to_string());
    MachineReading {
        machine: machine.id.clone(),
        label,
        reading,
    }
}

pub(super) struct PeerWatch {
    machine: Machine,
    outcome: watch::Receiver<Option<MachineReadingValue<MachineState>>>,
    _task: AbortOnDropHandle<()>,
}

impl PeerWatch {
    pub fn reconcile(
        peers: &mut BTreeMap<String, Self>,
        roster: Vec<Machine>,
        wake: &Arc<Notify>,
    ) -> bool {
        let mut previous = std::mem::take(peers);
        let mut changed = false;
        for machine in roster {
            let old = previous.remove(machine.id.as_str());
            let peer = match old {
                Some(mut peer) if peer.machine.route == machine.route => {
                    changed |= peer.machine != machine;
                    peer.machine = machine;
                    peer
                }
                old => {
                    changed = true;
                    let held = old.and_then(|old| match old.outcome.borrow().as_ref() {
                        Some(
                            MachineReadingValue::Live { value }
                            | MachineReadingValue::Cached { value, .. },
                        ) => Some(value.clone()),
                        _ => None,
                    });
                    Self::start(machine, wake.clone(), held)
                }
            };
            peers.insert(peer.machine.id.to_string(), peer);
        }
        changed || !previous.is_empty()
    }

    pub fn connected_or_failed(&self) -> bool {
        self.outcome.borrow().is_some()
    }

    pub fn changed(&self) -> bool {
        self.outcome.has_changed().unwrap_or(false)
    }

    pub fn reading(&mut self) -> MachineReading<MachineState> {
        let reading = self
            .outcome
            .borrow_and_update()
            .clone()
            .unwrap_or_else(|| unreachable(&self.machine, "Connecting…".into()));
        named(&self.machine, reading)
    }

    fn start(machine: Machine, wake: Arc<Notify>, held: Option<MachineState>) -> Self {
        let (send, outcome) = watch::channel(held.map(cached_reading));
        let remote = machine.clone();
        let task = tokio::spawn(async move {
            loop {
                let mut publish = |reading| {
                    send.send_replace(Some(MachineReadingValue::Live { value: reading }));
                    wake.notify_one();
                };
                let error = follow(&remote, &mut publish)
                    .await
                    .expect_err("peer stream ends with its reason");
                let mismatch = wrong_machine(&error);
                let reason = error.to_string();
                if send.send_if_modified(|outcome| {
                    let next = match outcome {
                        Some(MachineReadingValue::Live { value }) if !mismatch => {
                            cached_reading(value.clone())
                        }
                        Some(MachineReadingValue::Cached { .. }) if !mismatch => return false,
                        Some(MachineReadingValue::Unreachable { reason: before, .. })
                            if before == &reason =>
                        {
                            return false;
                        }
                        _ => unreachable(&remote, reason),
                    };
                    *outcome = Some(next);
                    true
                }) {
                    wake.notify_one();
                }
                tokio::time::sleep(RECONNECT).await;
            }
        });
        Self {
            machine,
            outcome,
            _task: AbortOnDropHandle::new(task),
        }
    }
}

async fn follow(machine: &Machine, publish: &mut (impl FnMut(MachineState) + Send)) -> Result<()> {
    let (mut peer, first) = tokio::time::timeout(MACHINE_READ_TIME, async {
        let mut peer =
            PeerSubscription::open(machine, None, Read::MachineStateGet { status: None }, None)
                .await?;
        let first = next_reading(&mut peer, machine).await?;
        Ok::<_, anyhow::Error>((peer, first))
    })
    .await
    .context("No Machine reading within 3s")??;
    publish(first);
    loop {
        publish(next_reading(&mut peer, machine).await?);
    }
}

async fn next_reading(peer: &mut PeerSubscription, machine: &Machine) -> Result<MachineState> {
    let message = peer.receive().await?;
    let message = match message {
        ServerMessage::Bulk { ticket, .. } => {
            let machine = machine.clone();
            tokio::task::spawn_blocking(move || {
                Connection::fetch_peer(&machine, &ticket, Some(Instant::now() + MACHINE_READ_TIME))
            })
            .await??
        }
        message => message,
    };
    match message {
        ServerMessage::Reading { mut frame, .. } => {
            if let Some(reason) = frame["unavailable"].as_str() {
                anyhow::bail!("{reason}");
            }
            Ok(serde_json::from_value(frame["body"].take())?)
        }
        ServerMessage::Ended { .. } => anyhow::bail!("Peer ended the subscription"),
        _ => anyhow::bail!("Unexpected message on Machine subscription"),
    }
}
