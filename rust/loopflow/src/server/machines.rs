//! All-Machines reads ask each peer only for its own execution.
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use loopflow_execution::machine::client::Connection;
use loopflow_execution::{observe, store};
use loopflow_model::contract::Remote;
use loopflow_model::durable::{Machine, MachineRef};
use serde_json::Value;
use tokio::sync::{watch, Notify};
use tokio_util::task::AbortOnDropHandle;

use super::peers::{PeerPool, PeerSubscription, MACHINE_READ_TIME};
use super::wire::ServerMessage;
use crate::lf::commands::read::Read;

pub(super) const RECONNECT: Duration = Duration::from_secs(5);

pub(super) fn roster() -> Result<Vec<Machine>> {
    let store = store::read_existing_registry()?.context("Machine registry is unavailable")?;
    let _snapshot = store.sqlite.read_snapshot()?;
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
    Ok(peers.into_values().collect())
}

pub(crate) fn read_offline(source: Read) -> Result<Value> {
    observe::Cache::shared().read_once(|| read(source, &PeerPool::default(), HashMap::new))
}

pub(super) fn read(
    source: Read,
    pool: &PeerPool,
    held: impl FnOnce() -> HashMap<String, Value>,
) -> Result<Value> {
    let peers = roster()?;
    let (local, answers) = std::thread::scope(|scope| {
        let source = &source;
        let reads = peers
            .iter()
            .map(|machine| {
                scope.spawn(move || {
                    pool.query_resident(machine, source)
                        .and_then(|response| peer_body(machine, response.result))
                })
            })
            .collect::<Vec<_>>();
        let local = source.clone().read()?;
        let answers = reads
            .into_iter()
            .map(|read| read.join().expect("Machine read worker panicked"))
            .collect::<Vec<_>>();
        anyhow::Ok((local, answers))
    })?;
    let mut cached = if answers.iter().any(Result::is_err) {
        held()
    } else {
        HashMap::new()
    };
    let mut readings = vec![Remote::Live { value: local }];
    readings.extend(peers.iter().zip(answers).map(|(machine, answer)| {
        let reading = match answer {
            Ok(value) => Remote::Live { value },
            Err(error) => cached
                .remove(machine.id.as_str())
                .map_or_else(|| unreachable(machine, error.to_string()), cached_reading),
        };
        named(machine, reading)
    }));
    Ok(serde_json::to_value(readings)?)
}

fn peer_body(machine: &Machine, body: Value) -> Result<Value> {
    anyhow::ensure!(
        body["machine"]["id"].as_str() == Some(machine.id.as_str()) && body["observed_at"].is_i64(),
        "Invalid reading from Machine {}",
        machine.id,
    );
    Ok(body)
}

fn unreachable(machine: &Machine, reason: String) -> Remote<Value> {
    let observed_at = machine.observed_at.unix_timestamp();
    Remote::Unreachable {
        machine: MachineRef {
            id: Some(machine.id.clone()),
            label: machine.label.clone(),
        },
        last_seen_at: (observed_at > 0).then_some(observed_at),
        reason,
    }
}

fn cached_reading(value: Value) -> Remote<Value> {
    Remote::Cached {
        at: value["observed_at"]
            .as_i64()
            .expect("checked peer observation time"),
        value,
    }
}

fn named(machine: &Machine, mut reading: Remote<Value>) -> Remote<Value> {
    match &mut reading {
        Remote::Live { value } | Remote::Cached { value, .. } => {
            value["machine"]["label"] = Value::from(machine.label.clone());
        }
        Remote::Unreachable { reason, .. } => return unreachable(machine, std::mem::take(reason)),
        _ => {}
    }
    reading
}

pub(super) struct PeerWatch {
    machine: Machine,
    outcome: watch::Receiver<Option<Remote<Value>>>,
    _task: AbortOnDropHandle<()>,
}

impl PeerWatch {
    pub fn reconcile(
        peers: &mut BTreeMap<String, Self>,
        roster: Vec<Machine>,
        source: &Read,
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
                        Some(Remote::Live { value } | Remote::Cached { value, .. }) => {
                            Some(value.clone())
                        }
                        _ => None,
                    });
                    Self::start(machine, source.clone(), wake.clone(), held)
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

    pub fn reading(&mut self) -> Remote<Value> {
        let reading = self
            .outcome
            .borrow_and_update()
            .clone()
            .unwrap_or_else(|| unreachable(&self.machine, "Connecting…".into()));
        named(&self.machine, reading)
    }

    fn start(machine: Machine, source: Read, wake: Arc<Notify>, held: Option<Value>) -> Self {
        let (send, outcome) = watch::channel(held.map(cached_reading));
        let remote = machine.clone();
        let task = tokio::spawn(async move {
            loop {
                let mut publish = |reading| {
                    send.send_replace(Some(Remote::Live { value: reading }));
                    wake.notify_one();
                };
                let reason = follow(&remote, source.clone(), &mut publish)
                    .await
                    .expect_err("peer stream ends with its reason")
                    .to_string();
                if send.send_if_modified(|outcome| {
                    let next = match outcome {
                        Some(Remote::Live { value }) => cached_reading(value.take()),
                        Some(Remote::Cached { .. }) => return false,
                        Some(Remote::Unreachable { reason: before, .. }) if before == &reason => {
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

async fn follow(
    machine: &Machine,
    source: Read,
    publish: &mut (impl FnMut(Value) + Send),
) -> Result<()> {
    let (mut peer, first) = tokio::time::timeout(MACHINE_READ_TIME, async {
        let mut peer = PeerSubscription::open(machine, None, source, None).await?;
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

async fn next_reading(peer: &mut PeerSubscription, machine: &Machine) -> Result<Value> {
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
            peer_body(machine, frame["body"].take())
        }
        ServerMessage::Ended { .. } => anyhow::bail!("Peer ended the subscription"),
        _ => anyhow::bail!("Unexpected message on Machine subscription"),
    }
}
