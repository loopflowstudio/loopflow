//! All-Machines reads ask each peer only for its own execution.
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result};
use loopflow_execution::machine::client::Connection;
use loopflow_execution::machine_records::{peer_reading, save_peer_reading};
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
    use loopflow_execution::installation::server::{start_mode, StartMode};
    let pool = (start_mode(&store::lf_home_dir())? == StartMode::Normal).then(PeerPool::default);
    observe::Cache::shared().read_once(|| read(status, pool.as_ref(), || None))
}

pub(super) fn read(
    status: Option<&[WorkExecutionStatus]>,
    pool: Option<&PeerPool>,
    held_local: impl FnOnce() -> Option<MachineState>,
) -> Result<Value> {
    let Roster { local, peers } = roster()?;
    let read_local = || {
        let state = loopflow_execution::ops::machine_state::machine();
        named(&local, resolve(&local, state, held_local))
    };
    let Some(pool) = pool else {
        let peers = peers.iter().map(|peer| {
            named(
                peer,
                unreachable(peer, "held for store verification".to_owned()),
            )
        });
        return assemble(std::iter::once(read_local()).chain(peers).collect(), status);
    };
    let readings = std::thread::scope(|scope| {
        let reads = peers
            .iter()
            .map(|peer| scope.spawn(move || read_peer(pool, peer)))
            .collect::<Vec<_>>();
        std::iter::once(read_local())
            .chain(
                reads
                    .into_iter()
                    .map(|read| read.join().expect("Machine read worker panicked")),
            )
            .collect()
    });
    assemble(readings, status)
}

fn read_peer(pool: &PeerPool, machine: &Machine) -> MachineReading<MachineState> {
    let source = Read::MachineStateGet { status: None };
    let answer = pool
        .query(machine, None, &source, MACHINE_READ_TIME)
        .and_then(|response| Ok(serde_json::from_value(response.result)?));
    let home = store::lf_home_dir();
    if let Ok(state) = &answer {
        save_peer_reading(&home, &machine.id, state);
    }
    let reading = resolve(machine, answer, || peer_reading(&home, &machine.id));
    named(machine, reading)
}

pub(super) fn assemble(
    machines: Vec<MachineReading<MachineState>>,
    status: Option<&[WorkExecutionStatus]>,
) -> Result<Value> {
    let set_aside = set_aside::fold(&machines, |works| {
        let Some(store) = store::read_existing_registry()? else {
            return Ok(HashSet::new());
        };
        store.sqlite.repository_ancestors(works)
    })?;
    let mut fleet = FleetState {
        machines,
        set_aside,
    };
    if let Some(status) = status {
        fleet.filter(status);
    }
    Ok(serde_json::to_value(fleet)?)
}

pub(super) fn resolve(
    machine: &Machine,
    answer: Result<MachineState>,
    cached: impl FnOnce() -> Option<MachineState>,
) -> MachineReadingValue<MachineState> {
    match answer {
        Ok(value) => MachineReadingValue::Live { value },
        Err(error) if wrong_machine(&error) => {
            unreachable(machine, "Peer did not identify the expected Machine".into())
        }
        Err(error) => {
            cached().map_or_else(|| unreachable(machine, error.to_string()), cached_reading)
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

pub(super) fn named<T>(machine: &Machine, reading: MachineReadingValue<T>) -> MachineReading<T> {
    MachineReading {
        machine: machine.id.clone(),
        label: store::machines::display_label(machine),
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

struct PeerReport {
    reading: MachineReadingValue<MachineState>,
    attempted: bool,
    live_at: Option<SystemTime>,
    pending: Option<u64>,
}

impl PeerReport {
    fn accepts(&self, answers: Option<u64>) -> bool {
        self.pending.is_none() || answers == self.pending
    }
}

impl PeerWatch {
    pub async fn reconcile(
        peers: &mut BTreeMap<String, Self>,
        roster: Vec<Machine>,
        wake: &Arc<Notify>,
    ) -> Result<bool> {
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
                    let previous = match old {
                        Some(old) => old.outcome.borrow().reading.held().cloned(),
                        None => {
                            let id = machine.id.clone();
                            tokio::task::spawn_blocking(move || {
                                peer_reading(&store::lf_home_dir(), &id)
                            })
                            .await?
                        }
                    };
                    Self::start(machine, wake.clone(), previous)
                }
            };
            peers.insert(peer.machine.id.to_string(), peer);
        }
        Ok(changed || !previous.is_empty())
    }

    pub fn connected_or_failed(&self) -> bool {
        self.outcome.borrow().attempted
    }

    pub fn changed(&self) -> bool {
        self.outcome.has_changed().unwrap_or(false)
    }

    pub fn reading(&mut self) -> MachineReading<MachineState> {
        named(
            &self.machine,
            self.outcome.borrow_and_update().reading.clone(),
        )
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
                if let MachineReadingValue::Live { value } = &report.reading {
                    report.reading = cached_reading(value.clone());
                }
                true
            });
        }
    }

    fn start(machine: Machine, wake: Arc<Notify>, previous: Option<MachineState>) -> Self {
        let (report, outcome) = watch::channel(PeerReport {
            reading: previous
                .map(cached_reading)
                .unwrap_or_else(|| unreachable(&machine, "Connecting…".into())),
            attempted: false,
            live_at: None,
            pending: None,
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
                    let next = resolve(&remote, Err(error), || report.reading.held().cloned());
                    let changed = report.pending.take().is_some()
                        || !report.attempted
                        || report.reading != next;
                    report.attempted = true;
                    report.live_at = None;
                    report.reading = next;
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
    let publish = async |(state, answers): (MachineState, Option<u64>)| {
        let unchanged = {
            let current = report.borrow();
            if !current.accepts(answers) {
                return Ok(());
            }
            current.reading.held() == Some(&state)
        };
        let state = if unchanged {
            state
        } else {
            let id = machine.id.clone();
            tokio::task::spawn_blocking(move || {
                save_peer_reading(&store::lf_home_dir(), &id, &state);
                state
            })
            .await?
        };
        // A freshness mark may have arrived while the write was in flight.
        if report.send_if_modified(|report| {
            if !report.accepts(answers) {
                return false;
            }
            report.attempted = true;
            report.pending = None;
            report.live_at = Some(SystemTime::now());
            report.reading = MachineReadingValue::Live { value: state };
            true
        }) {
            wake.notify_one();
        }
        anyhow::Ok(())
    };
    publish(first).await?;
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
        publish(decode_reading(message, machine).await?).await?;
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
    use crate::server::peers::tests::{machine, peer_script, ssh_script};
    use loopflow_execution::config::environment::EnvVarGuard;
    use loopflow_execution::machine_records::{copies_home, peer_reading, save_peer_reading};
    use loopflow_model::contract::MachineReadingValue;
    use std::sync::Arc;
    use std::time::{Duration, SystemTime};
    use tokio::sync::Notify;

    #[test]
    fn peer_readings_only_publish_nonblank_labels() {
        let mut peer = machine();
        for (label, expected) in [
            (None, None),
            (Some("  "), None),
            (Some(" Mini "), Some("Mini")),
        ] {
            peer.label = label.map(str::to_owned);
            let row = super::named(&peer, MachineReadingValue::Live { value: () });
            assert_eq!(row.label.as_deref(), expected);
        }
    }

    #[test]
    fn unnamed_peer_failures_keep_the_diagnosis_without_a_machine_target() {
        use loopflow_execution::engine::{Error, ErrorCode};
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let home = tempfile::tempdir().unwrap();
        let _home = EnvVarGuard::set("LF_HOME", home.path().to_str().unwrap());
        let mut peer = machine();
        let refusal = super::ServerMessage::error(
            None,
            Error::new(ErrorCode::Incompatible, "protocol mismatch"),
        );
        let reply = format!("echo '{}'", serde_json::to_string(&refusal).unwrap());
        for (label, action, expected) in [
            (None, "exit 0", "Machine closed the connection before answering"),
            (Some(""), "exit 1", "remote lf exited with status 1 before answering"),
            (
                Some("   "),
                "echo failed >&2; exit 101",
                "remote lf exited with status 101 before answering; the destination said: failed",
            ),
            (
                None,
                "exit 2",
                "Machine runs lf 0.17.0: lf does not support `server connect`\n  Install its build here: lf install --version 0.17.0",
            ),
            (
                Some("   "),
                reply.as_str(),
                "Machine runs lf 0.17.0: protocol mismatch\n  Install its build here: lf install --version 0.17.0",
            ),
        ] {
            peer.label = label.map(str::to_owned);
            let _path = ssh_script(home.path(), format!(r#"#!/bin/sh
case "$*" in
  *--version*) echo 'lf 0.17.0'; echo '{}'; exit 0 ;;
esac
IFS= read -r hello
{action}
"#, peer.id));
            let row = super::read_peer(&super::PeerPool::default(), &peer);
            let MachineReadingValue::Unreachable { reason, .. } = row.reading else {
                panic!("expected unreachable peer");
            };
            assert_eq!(row.label, None);
            assert_eq!(reason, expected);
        }
    }

    #[test]
    fn cold_watch_wakes_on_failure_and_rejects_a_different_machine() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let home = tempfile::tempdir().unwrap();
        let _home = EnvVarGuard::set("LF_HOME", home.path().to_str().unwrap());
        let peer = machine();
        let state = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/dto/contract_machine_state.json"
        ))
        .unwrap();
        save_peer_reading(home.path(), &peer.id, &state);
        loopflow_execution::runtime::block_on(async {
            for identity in [peer.id.clone(), machine().id] {
                let _path = peer_script(home.path(), Some(&identity), "exit 1");
                let wake = Arc::new(Notify::new());
                let mut peers = std::collections::BTreeMap::new();
                PeerWatch::reconcile(&mut peers, vec![peer.clone()], &wake)
                    .await
                    .unwrap();
                let watch = peers.values_mut().next().unwrap();
                tokio::time::timeout(Duration::from_secs(3), wake.notified())
                    .await
                    .unwrap();
                assert!(watch.connected_or_failed());
                if identity == peer.id {
                    assert_eq!(
                        watch.reading().reading,
                        super::cached_reading(state.clone())
                    );
                } else {
                    assert!(matches!(
                        watch.reading().reading,
                        MachineReadingValue::Unreachable { reason, .. }
                            if reason == "Peer did not identify the expected Machine"
                    ));
                }
            }
        });
    }

    #[test]
    fn protocol_p1_idle_peer_answers_a_mark_but_unconfirmed_readings_stay_cached() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let _home = EnvVarGuard::set("LF_HOME", bin.path().to_str().unwrap());
        let machine = machine();
        let dir = copies_home(bin.path(), &machine.id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("reading.json"), b"{").unwrap();
        assert!(peer_reading(bin.path(), &machine.id).is_none());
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
            let mut peer = PeerWatch::start(machine.clone(), wake.clone(), None);
            tokio::time::timeout(Duration::from_secs(3), async {
                while !peer.connected_or_failed() {
                    wake.notified().await;
                }
            })
            .await
            .unwrap();
            assert_eq!(
                peer_reading(bin.path(), &machine.id).unwrap().observed_at.0,
                42
            );
            let age = |peer: &PeerWatch| {
                peer.report.send_modify(|report| {
                    assert!(
                        matches!(report.reading, MachineReadingValue::Live { .. }),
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
