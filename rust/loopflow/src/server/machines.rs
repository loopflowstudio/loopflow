//! All-Machines reads ask each peer only for its own execution.
use std::cell::LazyCell;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result};
use loopflow_execution::machine::client::Connection;
use loopflow_execution::{observe, set_aside, store};
use loopflow_model::contract::{
    FleetState, MachineReading, MachineReadingValue, MachineState, UnixSeconds, WorkExecutionStatus,
};
use loopflow_model::durable::Machine;
use serde_json::Value;
use tokio::sync::{watch, Notify};
use tokio_util::task::AbortOnDropHandle;

use loopflow_execution::machine::client::wrong_machine;

use super::peers::{PeerPool, PeerSubscription, MACHINE_READ_TIME};
use super::wire::ServerMessage;
use crate::lf::commands::read::Read;

pub(super) const RECONNECT: Duration = Duration::from_secs(5);
const FRESHNESS: Duration = Duration::from_secs(5);
const MARK_WAIT: Duration = Duration::from_secs(2);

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
                    pool.query(machine, None, source, MACHINE_READ_TIME)
                        .and_then(|response| Ok(serde_json::from_value(response.result)?))
                })
            })
            .collect::<Vec<_>>();
        let local = loopflow_execution::ops::machine_state::machine();
        let answers = reads
            .into_iter()
            .map(|read| read.join().expect("Machine read worker panicked"))
            .collect::<Vec<_>>();
        (local, answers)
    });
    let mut cached = LazyCell::new(held);
    let readings = std::iter::once(&local)
        .chain(&peers)
        .zip(std::iter::once(state).chain(answers))
        .map(|(machine, answer)| {
            named(
                machine,
                resolve(machine, answer, || cached.remove(machine.id.as_str())),
            )
        })
        .collect::<Vec<_>>();
    Ok(serde_json::to_value(assemble(readings, status)?)?)
}

pub(super) fn assemble(
    mut machines: Vec<MachineReading<MachineState>>,
    status: Option<&[WorkExecutionStatus]>,
) -> Result<FleetState> {
    let set_aside = set_aside::fold(&machines, |works| {
        let Some(store) = store::read_existing_registry()? else {
            return Ok(HashMap::new());
        };
        store.sqlite.repository_ancestors(works)
    })?;
    filter(&mut machines, status);
    Ok(FleetState {
        machines,
        set_aside,
    })
}

pub(super) fn resolve(
    machine: &Machine,
    answer: Result<MachineState>,
    cached: impl FnOnce() -> Option<MachineState>,
) -> MachineReadingValue<MachineState> {
    match answer {
        Ok(value) => MachineReadingValue::Live { value },
        Err(error) if wrong_machine(&error) => unreachable(machine, error.to_string()),
        Err(error) => {
            cached().map_or_else(|| unreachable(machine, error.to_string()), cached_reading)
        }
    }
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

fn unreachable(machine: &Machine, reason: String) -> MachineReadingValue<MachineState> {
    let observed_at = machine.observed_at.unix_timestamp();
    MachineReadingValue::Unreachable {
        last_seen_at: (observed_at > 0).then_some(UnixSeconds(observed_at)),
        reason,
    }
}

fn cached_reading(value: MachineState) -> MachineReadingValue<MachineState> {
    MachineReadingValue::Cached {
        at: value.observed_at,
        value,
    }
}

pub(super) fn held(reading: &MachineReadingValue<MachineState>) -> Option<MachineState> {
    match reading {
        MachineReadingValue::Live { value } | MachineReadingValue::Cached { value, .. } => {
            Some(value.clone())
        }
        _ => None,
    }
}

pub(super) fn named<T>(machine: &Machine, reading: MachineReadingValue<T>) -> MachineReading<T> {
    let label = machine
        .label
        .as_ref()
        .filter(|s| !s.trim().is_empty())
        .cloned()
        .or_else(|| {
            machine
                .is_local()
                .then(store::ownership::local_label)
                .filter(|s| !s.trim().is_empty())
        })
        .unwrap_or_else(|| machine.id.to_string());
    MachineReading {
        machine: machine.id.clone(),
        label,
        reading,
    }
}

pub(super) struct PeerWatch {
    machine: Machine,
    outcome: watch::Receiver<PeerReport>,
    report: watch::Sender<PeerReport>,
    mark: Arc<Notify>,
    _task: AbortOnDropHandle<()>,
}

#[derive(Default)]
struct PeerReport {
    reading: Option<MachineReadingValue<MachineState>>,
    live_at: Option<SystemTime>,
    pending: Option<u64>,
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
                    let held =
                        old.and_then(|old| old.outcome.borrow().reading.as_ref().and_then(held));
                    Self::start(machine, wake.clone(), held)
                }
            };
            peers.insert(peer.machine.id.to_string(), peer);
        }
        changed || !previous.is_empty()
    }

    pub fn connected_or_failed(&self) -> bool {
        self.outcome.borrow().reading.is_some()
    }

    pub fn changed(&self) -> bool {
        self.outcome.has_changed().unwrap_or(false)
    }

    pub fn reading(&mut self) -> MachineReading<MachineState> {
        let reading = self
            .outcome
            .borrow_and_update()
            .reading
            .clone()
            .unwrap_or_else(|| unreachable(&self.machine, "Connecting…".into()));
        named(&self.machine, reading)
    }

    /// Wait on this peer's report without consuming the fleet producer's wake.
    pub async fn confirm(&self, generation: u64) {
        let requested = self.report.send_if_modified(|report| {
            let stale = report
                .live_at
                .is_some_and(|at| at.elapsed().map_or(true, |age| age >= FRESHNESS));
            if !stale || report.pending.is_some() {
                return false;
            }
            report.pending = Some(generation);
            true
        });
        if !requested {
            return;
        }
        self.mark.notify_one();
        let mut receiver = self.outcome.clone();
        let confirmed = receiver.wait_for(|report| report.pending != Some(generation));
        if tokio::time::timeout(MARK_WAIT, confirmed).await.is_err() {
            self.report.send_if_modified(|report| {
                if report.pending != Some(generation) {
                    return false;
                }
                // A late answer to the pending mark can still restore Live.
                report.live_at = None;
                report.reading = report.reading.as_ref().and_then(held).map(cached_reading);
                true
            });
        }
    }

    fn start(machine: Machine, wake: Arc<Notify>, previous: Option<MachineState>) -> Self {
        let (report, outcome) = watch::channel(PeerReport {
            reading: previous.map(cached_reading),
            ..PeerReport::default()
        });
        let mark = Arc::new(Notify::new());
        let remote = machine.clone();
        let send = report.clone();
        let changed = mark.clone();
        let task = tokio::spawn(async move {
            loop {
                let error = follow(&remote, &send, &changed, &wake)
                    .await
                    .expect_err("peer stream ends with its reason");
                if send.send_if_modified(|report| {
                    let next = resolve(&remote, Err(error), || {
                        report.reading.as_ref().and_then(held)
                    });
                    let changed =
                        report.pending.take().is_some() || report.reading.as_ref() != Some(&next);
                    report.live_at = None;
                    report.reading = Some(next);
                    changed
                }) {
                    wake.notify_one();
                }
                tokio::time::sleep(RECONNECT).await;
            }
        });
        Self {
            machine,
            outcome,
            report,
            mark,
            _task: AbortOnDropHandle::new(task),
        }
    }
}

async fn follow(
    machine: &Machine,
    report: &watch::Sender<PeerReport>,
    mark: &Notify,
    wake: &Notify,
) -> Result<()> {
    let (mut peer, first) = tokio::time::timeout(MACHINE_READ_TIME, async {
        let mut peer =
            PeerSubscription::open(machine, None, Read::MachineStateGet { status: None }).await?;
        let first = decode_reading(peer.receive().await?, machine).await?;
        Ok::<_, anyhow::Error>((peer, first))
    })
    .await
    .context("No Machine reading within 3s")??;
    let publish = |(state, answers)| {
        if report.send_if_modified(|report| {
            if report.pending.is_some() && answers != report.pending {
                return false;
            }
            report.pending = None;
            report.live_at = Some(SystemTime::now());
            report.reading = Some(MachineReadingValue::Live { value: state });
            true
        }) {
            wake.notify_one();
        }
    };
    publish(first);
    let mut asked = None;
    loop {
        let pending = report.borrow().pending;
        if let Some(generation) = pending.filter(|pending| Some(*pending) != asked) {
            tokio::time::timeout(MARK_WAIT, peer.checkpoint(generation))
                .await
                .context("peer did not take the freshness mark")??;
            asked = Some(generation);
        }
        let message = tokio::select! {
            _ = mark.notified() => continue,
            message = peer.receive() => message?,
        };
        // Don't cancel a bulk fetch when a mark arrives. The bounded producer
        // wait can still publish the last confirmed reading as Cached.
        publish(decode_reading(message, machine).await?);
    }
}

async fn decode_reading(
    message: ServerMessage,
    machine: &Machine,
) -> Result<(MachineState, Option<u64>)> {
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
            Ok((
                serde_json::from_value(frame["body"].take())?,
                frame["answers"].as_u64(),
            ))
        }
        ServerMessage::Ended { .. } => anyhow::bail!("Peer ended the subscription"),
        _ => anyhow::bail!("Unexpected message on Machine subscription"),
    }
}

#[cfg(test)]
mod tests {
    use super::{PeerWatch, FRESHNESS};
    use crate::server::peers::tests::{machine, peer_script};
    use loopflow_model::contract::MachineReadingValue;
    use std::sync::Arc;
    use std::time::{Duration, SystemTime};
    use tokio::sync::Notify;

    #[test]
    fn protocol_p1_idle_peer_answers_a_mark_but_unconfirmed_readings_stay_cached() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let machine = machine();
        let _path = peer_script(
            bin.path(),
            Some(&machine.id),
            r#"IFS= read -r subscribe
printf '%s\n' '{"type":"response","id":"task","trace_id":"00000000-0000-0000-0000-000000000001","result":null,"revisions":null}'
reading() {
    printf '{"type":"reading","id":"task","resume":"idle","frame":{"answers":%s,"unavailable":null,"body":{"observed_at":42,"read_at":{"planning":4},"works":[],"unbound_workspaces":[],"repositories":[],"unbound_sessions":[],"provider_limits":[],"disk":null}}}\n' "$1"
}
reading null
while IFS= read -r mark; do
    case "$mark" in
        *'"mark":5'*) reading 5 ;;
        *'"mark":6'*) reading null ;;
    esac
done"#,
        );
        loopflow_execution::runtime::block_on(async {
            let wake = Arc::new(Notify::new());
            let mut peer = PeerWatch::start(machine, wake.clone(), None);
            tokio::time::timeout(Duration::from_secs(3), async {
                while !peer.connected_or_failed() {
                    wake.notified().await;
                }
            })
            .await
            .unwrap();
            let age = |peer: &PeerWatch| {
                peer.report.send_modify(|report| {
                    assert!(
                        matches!(report.reading, Some(MachineReadingValue::Live { .. })),
                        "expected a live peer, got {:?}",
                        report.reading
                    );
                    report.live_at = Some(SystemTime::now() - FRESHNESS);
                });
            };
            age(&peer);
            peer.confirm(5).await;
            assert!(matches!(
                peer.reading().reading,
                MachineReadingValue::Live { .. }
            ));
            age(&peer);
            // A local update shares the producer wake with roster changes and newer marks.
            wake.notify_one();
            tokio::time::timeout(Duration::from_secs(3), peer.confirm(6))
                .await
                .unwrap();
            assert!(matches!(
                peer.reading().reading,
                MachineReadingValue::Cached { value, .. } if value.observed_at.0 == 42
            ));
            use futures_util::FutureExt;
            assert!(
                wake.notified().now_or_never().is_some(),
                "the local update must still wake the producer"
            );
        });
    }
}
