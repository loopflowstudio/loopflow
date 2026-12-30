//! Control connections to other Machines. Reads and saves borrow an idle pipe.
//! A subscription owns its pipe until it ends or the Task moves.
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use futures_util::StreamExt;
use loopflow_execution::engine::ErrorCode;
use loopflow_execution::machine::client::{self, Connection, PeerScope, RequestError, Response};
use loopflow_execution::machine::ssh::Pipe;
use loopflow_execution::machine::wire::Sender;
use loopflow_model::durable::{Machine, MachineId, RepositoryId};
use tokio::io::AsyncWriteExt;
use tokio::process::{Child, ChildStdout};
use tokio_util::codec::{FramedRead, LinesCodec};

use super::catalog::{self, Effect, PeerPipe, Replay};
use super::service::lock;
use super::wire::{
    ClientMessage, Hello, ServerMessage, ServerOperation, MACHINE_CLIENT, MAX_MESSAGE,
    MIN_REVISION, REVISION,
};
use crate::lf::commands::{read::Read, write::Write};

const MAX_IDLE: usize = 4;
const IDLE_TIME: Duration = Duration::from_secs(60);
// Leave time for the local server to reply before the app's 60s read deadline.
pub(super) const READ_TIME: Duration = Duration::from_secs(45);
pub(super) const MACHINE_READ_TIME: Duration = Duration::from_secs(3);

#[derive(Debug, Default)]
pub(super) struct PeerPool {
    peers: Mutex<HashMap<MachineId, Peer>>,
}

#[derive(Debug)]
struct Peer {
    route: String,
    idle: Arc<Mutex<Vec<Idle>>>,
}

#[derive(Debug)]
struct Idle {
    since: Instant,
    connection: Connection,
}

enum Exchange {
    Read(Duration),
    Write { repeatable: bool },
}

impl PeerPool {
    pub fn query(
        &self,
        machine: &Machine,
        repository: Option<RepositoryId>,
        read: &impl serde::Serialize,
        timeout: Duration,
    ) -> Result<Response> {
        self.request(
            machine,
            PeerScope::read(repository),
            read,
            None,
            Exchange::Read(timeout),
            &mut |_| {},
        )
    }

    pub fn operate(
        &self,
        machine: &Machine,
        repository: Option<RepositoryId>,
        operation: &ServerOperation,
        progress: &mut dyn FnMut(String),
    ) -> Result<Response> {
        use ServerOperation::*;
        // Attach only fetches a ticket. Starts repeat by request or shell ID.
        if catalog::of(operation).effect == Effect::Read
            || matches!(
                operation,
                SessionAttach { .. } | WorkspaceShellAttach { .. }
            )
        {
            return self.query(machine, repository, operation, READ_TIME);
        }
        let repeatable = matches!(operation, SessionOpen { .. } | WorkspaceShellStart { .. });
        self.request(
            machine,
            PeerScope::Resident,
            operation,
            None,
            Exchange::Write { repeatable },
            progress,
        )
    }

    pub fn save(
        &self,
        machine: &Machine,
        sender: Option<Sender>,
        change: &Write,
        idempotency_key: Option<String>,
    ) -> Result<Response> {
        // The welcome verifies identity, not durable steer support. A lost
        // reply needs an explicit retry unless the operation itself is safe.
        let repeatable = match catalog::of(change).replay {
            Replay::Body => true,
            Replay::IdempotencyKey => {
                idempotency_key.is_some() && matches!(change, Write::WorkAttend { .. })
            }
            Replay::Never => false,
        };
        self.request(
            machine,
            PeerScope::write(sender),
            change,
            idempotency_key,
            Exchange::Write { repeatable },
            &mut |_| {},
        )
    }

    fn request(
        &self,
        machine: &Machine,
        scope: PeerScope,
        operation: &impl serde::Serialize,
        idempotency_key: Option<String>,
        exchange: Exchange,
        progress: &mut dyn FnMut(String),
    ) -> Result<Response> {
        let (until, disconnected) = match exchange {
            Exchange::Read(timeout) => (Some(Instant::now() + timeout), ErrorCode::Unavailable),
            Exchange::Write { .. } => (None, ErrorCode::OutcomeUnknown),
        };
        // An idle pipe can outlive the peer. Establish reachability now,
        // and never retry after losing the answer on this connection.
        if catalog::of(operation).pipe == PeerPipe::Fresh {
            return Connection::open_peer(machine, until)?
                .request_reporting(
                    operation,
                    scope,
                    idempotency_key,
                    disconnected,
                    until,
                    progress,
                )
                .map_err(RequestError::into_error);
        }
        let mut peers = lock(&self.peers);
        let old = if peers
            .get(&machine.id)
            .is_some_and(|peer| peer.route != machine.route)
        {
            peers.remove(&machine.id)
        } else {
            None
        };
        let peer = peers.entry(machine.id.clone()).or_insert_with(|| Peer {
            route: machine.route.clone(),
            idle: Arc::default(),
        });
        let idle = peer.idle.clone();
        drop(peers);
        drop(old);

        let mut connections = lock(&idle);
        let expired = take_expired(&mut connections);
        let warm = connections.pop();
        drop(connections);
        drop(expired);

        let mut send = |connection: &mut Connection| {
            connection.request_reporting(
                operation,
                scope.clone(),
                idempotency_key.clone(),
                disconnected,
                until,
                progress,
            )
        };
        let reused = warm.is_some();
        let mut connection = match warm {
            Some(warm) => warm.connection,
            None => Connection::open_peer(machine, until)?,
        };
        let mut answer = send(&mut connection);
        let retry = match exchange {
            Exchange::Read(_) => reused,
            Exchange::Write { repeatable } => repeatable,
        };
        if retry && matches!(answer, Err(RequestError::Disconnected(_))) {
            drop(connection);
            connection = match Connection::open_peer(machine, until) {
                Ok(fresh) => fresh,
                Err(_) if disconnected == ErrorCode::OutcomeUnknown => {
                    return answer.map_err(RequestError::into_error)
                }
                Err(error) => return Err(error),
            };
            answer = send(&mut connection);
        }
        if matches!(answer, Ok(_) | Err(RequestError::Refused(_))) {
            let mut connections = lock(&idle);
            if connections.len() < MAX_IDLE {
                connections.push(Idle {
                    since: Instant::now(),
                    connection,
                });
            }
        }
        answer.map_err(RequestError::into_error)
    }

    fn prune(&self) {
        let mut expired = Vec::new();
        lock(&self.peers).retain(|_, peer| {
            let mut idle = lock(&peer.idle);
            expired.extend(take_expired(&mut idle));
            !idle.is_empty() || Arc::strong_count(&peer.idle) > 1
        });
        // Dropping a pipe reaps its SSH process, outside both locks.
        drop(expired);
    }

    pub async fn expiring(self: Arc<Self>) {
        loop {
            tokio::time::sleep(Duration::from_secs(30)).await;
            let pool = self.clone();
            tokio::task::spawn_blocking(move || pool.prune())
                .await
                .expect("peer cleanup finished");
        }
    }
}

fn take_expired(idle: &mut Vec<Idle>) -> Vec<Idle> {
    let expired = idle.partition_point(|entry| entry.since.elapsed() >= IDLE_TIME);
    idle.drain(..expired).collect()
}

/// A dedicated subscription pipe. Dropping it cancels a pending read or handshake.
pub(super) struct PeerSubscription {
    child: Child,
    output: FramedRead<ChildStdout, LinesCodec>,
}

impl PeerSubscription {
    pub async fn open(
        machine: &Machine,
        repository: Option<RepositoryId>,
        read: Read,
    ) -> Result<Self> {
        let connect = async {
            let mut child = tokio::process::Command::from(Pipe::command(machine)?)
                .kill_on_drop(true)
                .spawn()?;
            let output = FramedRead::new(
                child.stdout.take().expect("piped SSH stdout"),
                LinesCodec::new_with_max_length(MAX_MESSAGE),
            );
            let mut peer = Self { child, output };
            peer.send(ClientMessage::Hello(Hello {
                revision: REVISION,
                min_revision: MIN_REVISION,
                client: client::identity(MACHINE_CLIENT, "lf"),
            }))
            .await?;
            let welcome = match peer.next_message().await {
                Ok(message) => client::accept_welcome(message),
                Err(error) if error.is::<serde_json::Error>() => Err(client::unreadable_hello()),
                Err(error) => return Err(error),
            };
            anyhow::Ok((peer, welcome))
        };
        let subscribe = async {
            let (mut peer, welcome) = tokio::time::timeout(client::HANDSHAKE, connect)
                .await
                .map_err(|_| {
                    anyhow::anyhow!(
                        "its server did not send a welcome within {}s",
                        client::HANDSHAKE.as_secs()
                    )
                })??;
            let welcome = match welcome {
                Ok(welcome) => welcome,
                Err(error) => {
                    return Err(client::incompatible_on(machine, error, None).await.into())
                }
            };
            client::verify_welcome(machine, &welcome)?;
            peer.send(ClientMessage::watch("task".into(), read, repository, None))
                .await?;
            anyhow::ensure!(
                matches!(peer.receive().await?, ServerMessage::Response { .. }),
                "expected subscription acknowledgement"
            );
            Ok(peer)
        };
        tokio::time::timeout(READ_TIME, subscribe)
            .await
            .map_err(|_| {
                anyhow::anyhow!(
                    "its server did not open the watch within {}s",
                    READ_TIME.as_secs()
                )
            })
            .and_then(|peer| peer)
            .map_err(|error| client::unavailable_on(machine, error))
    }

    async fn send(&mut self, message: ClientMessage) -> Result<()> {
        let mut line = serde_json::to_vec(&message)?;
        line.push(b'\n');
        anyhow::ensure!(
            line.len() <= MAX_MESSAGE,
            "subscription exceeds peer message limit"
        );
        self.child
            .stdin
            .as_mut()
            .expect("piped SSH stdin")
            .write_all(&line)
            .await?;
        Ok(())
    }

    pub async fn checkpoint(&mut self, checkpoint: u64) -> Result<()> {
        self.send(ClientMessage::Mark {
            id: "task".into(),
            mark: checkpoint,
        })
        .await
    }

    pub async fn receive(&mut self) -> Result<ServerMessage> {
        Ok(self.next_message().await?.accepted()?)
    }

    async fn next_message(&mut self) -> Result<ServerMessage> {
        let line = self
            .output
            .next()
            .await
            .context("peer closed the subscription")??;
        Ok(serde_json::from_str(&line)?)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::{client, PeerPool, PeerSubscription, READ_TIME};
    use crate::lf::commands::{read::Read, write::Write};
    use crate::server::wire::{
        ClientMessage, Limits, Sender, ServerMessage, ServerOperation, Welcome, MIN_REVISION,
        REVISION,
    };
    use loopflow_execution::config::environment::EnvVarGuard;
    use loopflow_execution::engine::{Error, ErrorCode};
    use loopflow_model::durable::{Machine, MachineId, RepositoryId};
    use loopflow_model::id::TraceId;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::time::Duration;

    pub(in crate::server) fn peer_script(
        bin: &Path,
        identity: Option<&MachineId>,
        after_welcome: &str,
    ) -> EnvVarGuard {
        let welcome = ServerMessage::Welcome(Welcome {
            client_id: "fixture".into(),
            revision: REVISION,
            server_revision: REVISION,
            min_revision: MIN_REVISION,
            instance: "fixture".into(),
            build: "fixture".into(),
            executable_sha256: "fixture".into(),
            machine: identity.map(|id| serde_json::json!({"id":id})),
            limits: Limits {
                max_message: 1024 * 1024,
                max_connections: 64,
                max_open: 16,
                max_retained_bytes: 64 * 1024 * 1024,
            },
        });
        ssh_script(
            bin,
            format!(
                r#"#!/bin/sh
IFS= read -r hello
printf '%s\n' '{}'
{after_welcome}
"#,
                serde_json::to_string(&welcome).unwrap(),
            ),
        )
    }

    pub(in crate::server) fn ssh_script(bin: &Path, script: impl AsRef<[u8]>) -> EnvVarGuard {
        let ssh = bin.join("ssh");
        std::fs::write(&ssh, script).unwrap();
        std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
        EnvVarGuard::set("PATH", bin.to_str().unwrap())
    }

    pub(in crate::server) fn machine() -> Machine {
        Machine {
            id: MachineId::new(),
            route: "mini".into(),
            label: Some("Fixture Mini".into()),
            created_at: time::OffsetDateTime::UNIX_EPOCH,
            observed_at: time::OffsetDateTime::UNIX_EPOCH,
        }
    }

    fn sender() -> Sender {
        let ClientMessage::PeerRequest { sender, .. } = serde_json::from_str(include_str!(
            "../../../loopflow-execution/tests/fixtures/dto/server/machine_request.json"
        ))
        .unwrap() else {
            panic!("expected a peer write")
        };
        *sender
    }

    fn read() -> Read {
        Read::WorkChanges {
            work_id: loopflow_model::id::WorkId::new(),
            machine: None,
            base: "HEAD".into(),
            head: None,
        }
    }

    fn unavailable_peer(error: anyhow::Error) -> String {
        let error = error.downcast::<Error>().unwrap();
        assert_eq!(error.code, ErrorCode::Unavailable);
        assert_eq!(
            error.data.as_ref().expect("Machine diagnosis")["machine_name"],
            "Fixture Mini"
        );
        error.to_string()
    }

    fn assert_read_timeout(error: anyhow::Error) {
        let message = unavailable_peer(error);
        let seconds: u64 = message
            .strip_prefix("Fixture Mini did not answer within ")
            .and_then(|message| message.split_once("s;"))
            .unwrap_or_else(|| panic!("expected a named timeout, got {message}"))
            .0
            .parse()
            .unwrap();
        assert!((1..=READ_TIME.as_secs()).contains(&seconds) && seconds < 60);
    }

    #[test]
    fn older_hello_refusal_names_the_peer_build_and_repairs_on_both_ssh_paths() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let peer = machine();
        let _path = ssh_script(
            bin.path(),
            format!(
                r#"#!/bin/sh
case "$*" in
  *--version*) echo 'lf 0.17.0'; echo '{}'; exit 0 ;;
esac
IFS= read -r hello
echo '{{"type":"error","id":null,"code":"incompatible","message":"protocol 63","data":null,"revisions":null}}'
"#,
                peer.id
            ),
        );

        let direct = client::Connection::open_peer(&peer, None).unwrap_err();
        let watch =
            loopflow_execution::runtime::block_on(PeerSubscription::open(&peer, None, read()))
                .err()
                .expect("cannot subscribe across protocol revisions");
        for error in [direct, watch] {
            let refusal = error.downcast::<Error>().unwrap();
            assert_eq!(refusal.code, ErrorCode::Incompatible);
            assert!(refusal.machine.is_none());
            let sentence = refusal.sentence.unwrap();
            assert!(
                sentence.contains("Fixture Mini runs lf 0.17.0"),
                "{sentence}"
            );
            assert!(
                sentence.contains("lf machine update 'Fixture Mini'"),
                "{sentence}"
            );
            assert!(
                sentence.contains("lf install --version 0.17.0"),
                "{sentence}"
            );
        }
    }

    #[test]
    fn protocol_p1_rejects_wrong_identity_on_direct_pooled_and_subscription_peers() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let machine = machine();
        let wrong_id = MachineId::new();
        let read = Read::MachineStateGet { status: None };
        for identity in [None, Some(&wrong_id)] {
            let _path = peer_script(
                bin.path(),
                identity,
                "while IFS= read -r ignored; do :; done",
            );
            // A CLI connection with a sender also checks the peer identity.
            let direct = client::Connection::open_on(&machine, sender(), None)
                .map(drop)
                .expect_err("a direct control must not dispatch to this peer");
            assert!(client::wrong_machine(&direct), "{direct:#}");
            let pooled = PeerPool::default()
                .query(&machine, None, &read, READ_TIME)
                .unwrap_err();
            assert!(client::wrong_machine(&pooled), "{pooled:#}");
            assert!(unavailable_peer(pooled).contains("did not identify Machine"));
            let subscription = loopflow_execution::runtime::block_on(PeerSubscription::open(
                &machine,
                None,
                read.clone(),
            ))
            .err()
            .expect("an unverified welcome must be rejected");
            assert!(client::wrong_machine(&subscription), "{subscription:#}");
            assert!(unavailable_peer(subscription).contains("did not identify Machine"));
        }
    }

    fn recording_peer(bin: &Path, machine: &Machine) -> EnvVarGuard {
        let response = ServerMessage::Response {
            id: "%s".into(),
            trace_id: TraceId::new(),
            result: serde_json::json!("%s"),
            revisions: None,
        };
        peer_script(
            bin,
            Some(&machine.id),
            &format!(
                r#"while IFS= read -r first; do
printf '%s\n' "$first" >> "{}"
id=${{first#*\"id\":\"}}
id=${{id%%\"*}}
printf '{}\n' "$id" "$$"
done"#,
                bin.join("frames").display(),
                serde_json::to_string(&response).unwrap()
            ),
        )
    }

    #[test]
    fn a_connection_with_a_write_sender_forwards_only_the_repository_on_reads() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let machine = machine();
        let _path = recording_peer(bin.path(), &machine);
        let sender = sender();
        let repository = sender.repository.clone();
        let mut connection = client::Connection::open_on(&machine, sender, None).unwrap();
        connection.query(read()).unwrap();
        connection.subscribe(read()).unwrap();
        let captured = std::fs::read_to_string(bin.path().join("frames")).unwrap();
        let frames: Vec<serde_json::Value> = captured
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(frames.len(), 2);
        for (frame, kind) in frames.iter().zip(["peer_read", "peer_subscribe"]) {
            assert_eq!(frame["type"], kind);
            assert_eq!(frame["repository"], repository.as_str());
            assert!(frame.get("sender").is_none());
            assert!(frame.get("idempotency_key").is_none());
        }
    }

    fn write_fixture(kind: &str) -> Write {
        crate::server::schema::REQUESTS
            .iter()
            .find_map(|raw| {
                let mut frame: serde_json::Value = serde_json::from_str(raw).unwrap();
                (frame["operation"]["kind"] == kind)
                    .then(|| serde_json::from_value(frame["operation"].take()).unwrap())
            })
            .unwrap_or_else(|| panic!("missing {kind} fixture"))
    }

    #[test]
    fn controls_bypass_the_idle_pipe_while_attendance_reuses_it() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let machine = machine();
        let _path = recording_peer(bin.path(), &machine);
        let pool = PeerPool::default();
        let pipe = |change: &Write| {
            pool.save(&machine, Some(sender()), change, None)
                .unwrap()
                .result
        };
        let attend = write_fixture("work.attend");
        let warm = pipe(&attend);
        for kind in [
            "run.admit",
            "run.answer",
            "run.pause",
            "run.continue",
            "work.claim",
            "work.unassign",
            "work.auto",
        ] {
            let mut change = write_fixture(kind);
            assert_ne!(pipe(&change), warm, "{kind}");
            if let Write::WorkAuto { auto, .. } = &mut change {
                *auto = !*auto;
                assert_ne!(pipe(&change), warm, "{kind} toggled");
            }
        }
        assert_eq!(pipe(&attend), warm);
    }

    #[test]
    fn a_lost_pooled_reply_only_repeats_a_durable_write_once() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let machine = machine();
        let attempts = bin.path().join("attempts");
        let _path = peer_script(
            bin.path(),
            Some(&machine.id),
            &format!(
                r#"IFS= read -r request && echo sent >> "{}""#,
                attempts.display()
            ),
        );
        let pool = PeerPool::default();
        for (kind, key, count) in [
            ("work.attend", None, 1),
            ("work.attend", Some("attend"), 2),
            ("session.rename", Some("rename"), 1),
            ("workspace.file.save", None, 2),
            ("steer.send", Some("steer"), 1),
            ("steer.send", None, 1),
        ] {
            std::fs::write(&attempts, "").unwrap();
            let error = pool
                .save(
                    &machine,
                    Some(sender()),
                    &write_fixture(kind),
                    key.map(str::to_owned),
                )
                .unwrap_err()
                .downcast::<Error>()
                .unwrap();
            assert_eq!(error.code, ErrorCode::OutcomeUnknown, "{kind}");
            assert_eq!(
                std::fs::read_to_string(&attempts).unwrap().lines().count(),
                count,
                "{kind}"
            );
        }
    }

    #[test]
    fn a_lost_fresh_write_answer_is_never_retried() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let machine = machine();
        let attempts = bin.path().join("attempts");
        let _path = peer_script(
            bin.path(),
            Some(&machine.id),
            &format!(
                r#"IFS= read -r request && echo sent >> "{}""#,
                attempts.display()
            ),
        );
        let error = PeerPool::default()
            .save(
                &machine,
                Some(sender()),
                &write_fixture("run.pause"),
                Some("pause-1".into()),
            )
            .unwrap_err()
            .downcast::<Error>()
            .unwrap();
        assert_eq!(error.code, ErrorCode::OutcomeUnknown);
        assert_eq!(std::fs::read_to_string(attempts).unwrap(), "sent\n");
    }

    #[test]
    fn a_stalled_routed_read_names_its_machine_before_the_client_deadline() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let response = ServerMessage::Response {
            id: "%s".into(),
            trace_id: TraceId::new(),
            result: serde_json::json!("first read"),
            revisions: None,
        };
        // Answer once, then consume requests without replying on the warm pipe.
        let machine = machine();
        let _path = peer_script(
            bin.path(),
            Some(&machine.id),
            &format!(
                r#"IFS= read -r first
id=${{first#*\"id\":\"}}
id=${{id%%\"*}}
printf '{}\n' "$id"
while IFS= read -r ignored; do :; done"#,
                serde_json::to_string(&response).unwrap(),
            ),
        );
        let repository = RepositoryId::new();
        let pool = PeerPool::default();
        let first = pool
            .query(&machine, Some(repository.clone()), &read(), READ_TIME)
            .unwrap();
        assert_eq!(first.result, "first read");
        assert_read_timeout(
            pool.query(&machine, Some(repository), &read(), READ_TIME)
                .expect_err("the peer ignored the second request"),
        );
    }

    #[test]
    fn a_stalled_attach_names_its_machine_before_the_client_deadline() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let machine = machine();
        let _path = peer_script(
            bin.path(),
            Some(&machine.id),
            "while IFS= read -r ignored; do :; done",
        );
        let attach = ServerOperation::SessionAttach {
            session_id: "session_fixture".into(),
            terminal_id: None,
            work_id: None,
            machine: None,
        };
        assert_read_timeout(
            PeerPool::default()
                .operate(&machine, None, &attach, &mut |_| {})
                .expect_err("the peer ignored the attach"),
        );
    }

    #[test]
    fn a_stalled_watch_open_names_its_machine_before_the_client_deadline() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let machine = machine();
        let _path = peer_script(
            bin.path(),
            Some(&machine.id),
            "while IFS= read -r ignored; do :; done",
        );
        let error = loopflow_execution::runtime::block_on(async {
            tokio::time::timeout(
                Duration::from_secs(60),
                PeerSubscription::open(&machine, Some(RepositoryId::new()), read()),
            )
            .await
            .expect("the server diagnoses the missing acknowledgement before the client gives up")
            .err()
            .expect("the peer ignored the subscribe request")
        });
        let message = unavailable_peer(error);
        assert!(READ_TIME < Duration::from_secs(60));
        assert!(
            message.contains(&format!(
                "did not open the watch within {}s",
                READ_TIME.as_secs()
            )),
            "{message}"
        );
    }

    #[test]
    fn a_watch_whose_peer_never_welcomes_names_the_machine_and_handshake() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let _path = ssh_script(
            bin.path(),
            "#!/bin/sh\nwhile IFS= read -r ignored; do :; done\n",
        );
        let machine = machine();
        let error = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .start_paused(true)
            .build()
            .unwrap()
            .block_on(PeerSubscription::open(
                &machine,
                Some(RepositoryId::new()),
                read(),
            ))
            .err()
            .expect("the peer never sent a welcome");
        let refusal = error.downcast::<Error>().unwrap();
        assert_eq!(refusal.code, ErrorCode::Unavailable);
        assert_eq!(
            refusal.sentence.as_deref(),
            Some("Fixture Mini is unavailable. Check lf machine ls --check 'Fixture Mini'.")
        );
        assert_eq!(
            refusal.machine.as_deref(),
            Some("its server did not send a welcome within 10s")
        );
    }

    #[test]
    fn a_shell_close_whose_reply_is_lost_reports_an_unknown_outcome() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let machine = machine();
        let _path = peer_script(bin.path(), Some(&machine.id), "IFS= read -r close");
        let close = ServerOperation::WorkspaceShellClose {
            workspace_id: loopflow_model::id::WorkspaceId::new(),
            machine: None,
            shell_id: "fixture-shell".into(),
        };
        let error = PeerPool::default()
            .operate(&machine, None, &close, &mut |_| {})
            .expect_err("the peer closed the pipe after receiving the close")
            .downcast::<Error>()
            .unwrap();
        assert_eq!(error.code, ErrorCode::OutcomeUnknown);
    }
}
