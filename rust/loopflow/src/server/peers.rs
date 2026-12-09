//! Control connections to other Machines. Reads and saves borrow an idle pipe.
//! A subscription owns its pipe until it ends or the Task moves.
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use futures_util::StreamExt;
use loopflow_execution::engine::{Error, ErrorCode};
use loopflow_execution::machine::client::{self, Connection, RequestError, Response};
use loopflow_execution::machine::ssh::Pipe;
use loopflow_execution::machine::wire::Sender;
use loopflow_model::durable::{Machine, MachineId};
use tokio::io::AsyncWriteExt;
use tokio::process::{Child, ChildStdout};
use tokio_util::codec::{FramedRead, LinesCodec};

use super::service::lock;
use super::wire::{
    ClientMessage, Hello, ServerMessage, ServerOperation, Welcome, MACHINE_CLIENT, MAX_MESSAGE,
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

impl PeerPool {
    pub fn query(
        &self,
        machine: &Machine,
        sender: Sender,
        read: &impl serde::Serialize,
    ) -> Result<Response> {
        self.request(
            machine,
            Some(sender),
            read,
            None,
            Some(READ_TIME),
            &mut |_| {},
        )
    }

    pub fn query_resident(
        &self,
        machine: &Machine,
        read: &impl serde::Serialize,
        timeout: Duration,
    ) -> Result<Response> {
        self.request(machine, None, read, None, Some(timeout), &mut |_| {})
    }

    /// Attach reads a ticket. A mutation may have taken effect even when its
    /// answer is lost, so never replay it on a new pipe without a request ID.
    pub fn operate(
        &self,
        machine: &Machine,
        sender: Option<Sender>,
        operation: &ServerOperation,
        request_id: Option<String>,
        progress: &mut dyn FnMut(String),
    ) -> Result<Response> {
        let read_time = match operation {
            ServerOperation::SessionAttach { .. } | ServerOperation::TaskShellAttach { .. } => {
                Some(READ_TIME)
            }
            _ => None,
        };
        self.request(machine, sender, operation, request_id, read_time, progress)
    }

    pub fn save(
        &self,
        machine: &Machine,
        sender: Option<Sender>,
        change: &Write,
        request_id: Option<String>,
    ) -> Result<Response> {
        if matches!(change, Write::CheckpointReply { .. }) {
            // Establish reachability before sending a reply. An idle read pipe
            // can outlive the peer that supplied a cached checkpoint.
            let mut connection = Connection::open_on(
                machine,
                sender.expect("a forwarded checkpoint carries its repository"),
                None,
            )?;
            verify_welcome(machine, connection.welcome())?;
            return connection
                .request_as(change, None, request_id, ErrorCode::OutcomeUnknown, None)
                .map_err(RequestError::into_error);
        }
        self.request(machine, sender, change, request_id, None, &mut |_| {})
    }

    fn request(
        &self,
        machine: &Machine,
        sender: Option<Sender>,
        operation: &impl serde::Serialize,
        request_id: Option<String>,
        read_time: Option<Duration>,
        progress: &mut dyn FnMut(String),
    ) -> Result<Response> {
        let until = read_time.map(|time| Instant::now() + time);
        let disconnected = if read_time.is_some() {
            ErrorCode::Unavailable
        } else {
            ErrorCode::OutcomeUnknown
        };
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
                sender.clone(),
                request_id.clone(),
                disconnected,
                until,
                progress,
            )
        };
        let reused = warm.is_some();
        let mut connection = match warm {
            Some(warm) => warm.connection,
            None => open_verified(machine, until)?,
        };
        let mut answer = send(&mut connection);
        let retry = request_id.is_some() || (reused && disconnected == ErrorCode::Unavailable);
        if retry && matches!(answer, Err(RequestError::Disconnected(_))) {
            drop(connection);
            connection = match open_verified(machine, until) {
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

fn open_verified(machine: &Machine, until: Option<Instant>) -> Result<Connection> {
    let connection = Connection::open_peer(machine, until)?;
    verify_welcome(machine, connection.welcome())?;
    Ok(connection)
}

fn verify_welcome(machine: &Machine, welcome: &Welcome) -> Result<()> {
    if welcome
        .machine
        .as_ref()
        .and_then(|value| value["id"].as_str())
        == Some(machine.id.as_str())
    {
        return Ok(());
    }
    Err(Error::new(
        ErrorCode::Unavailable,
        format!(
            "{} is unavailable: the peer welcome did not identify Machine {}",
            machine.name(),
            machine.id
        ),
    )
    .with(serde_json::json!({
        "resource": "machine",
        "machine_id": machine.id,
        "machine_label": machine.label,
        "machine_name": machine.name(),
        "identity_mismatch": true,
    }))
    .into())
}

pub(super) fn wrong_machine(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<Error>()
        .and_then(|error| error.data.as_ref())
        .is_some_and(|data| data["identity_mismatch"] == true)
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
        sender: Option<Sender>,
        read: Read,
        select: Option<Vec<String>>,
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
            let ServerMessage::Welcome(welcome) = peer.receive().await? else {
                anyhow::bail!("expected peer welcome");
            };
            client::require_compatible(&welcome)?;
            verify_welcome(machine, &welcome)?;
            anyhow::Ok(peer)
        };
        let subscribe = async {
            let mut peer = tokio::time::timeout(client::HANDSHAKE, connect)
                .await
                .map_err(|_| {
                    anyhow::anyhow!(
                        "its server did not send a welcome within {}s",
                        client::HANDSHAKE.as_secs()
                    )
                })??;
            peer.send(ClientMessage::Subscribe {
                id: "task".into(),
                operation: read,
                select,
                resume: None,
                sender,
            })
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
        let line = self
            .output
            .next()
            .await
            .context("peer closed the subscription")??;
        match serde_json::from_str(&line)? {
            ServerMessage::Error {
                code,
                message,
                data,
                ..
            } => Err(loopflow_execution::engine::Error {
                code,
                message,
                data,
            }
            .into()),
            message => Ok(message),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{PeerPool, PeerSubscription, READ_TIME};
    use crate::lf::commands::read::Read;
    use crate::server::wire::{
        Limits, Selection, Sender, ServerMessage, ServerOperation, Welcome, MIN_REVISION, REVISION,
    };
    use loopflow_execution::config::{environment::EnvVarGuard, remote::Profile};
    use loopflow_execution::engine::{Error, ErrorCode};
    use loopflow_model::durable::{Machine, MachineId, RepositoryId};
    use loopflow_model::id::TraceId;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::time::Duration;

    fn peer_script(bin: &Path, identity: Option<&MachineId>, after_welcome: &str) -> EnvVarGuard {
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

    fn ssh_script(bin: &Path, script: impl AsRef<[u8]>) -> EnvVarGuard {
        let ssh = bin.join("ssh");
        std::fs::write(&ssh, script).unwrap();
        std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
        EnvVarGuard::set("PATH", bin.to_str().unwrap())
    }

    fn machine() -> Machine {
        Machine {
            id: MachineId::new(),
            route: "mini".into(),
            label: Some("Fixture Mini".into()),
            created_at: time::OffsetDateTime::UNIX_EPOCH,
            observed_at: time::OffsetDateTime::UNIX_EPOCH,
        }
    }

    fn sender(bin: &Path) -> Sender {
        Sender {
            repository: RepositoryId::new(),
            selection: Selection {
                profile: Profile {
                    origin: "fixture".into(),
                    revision: 0,
                    repository: None,
                    global_path: bin.join("config.yaml"),
                    global: Default::default(),
                    repository_path: None,
                    repository_values: Default::default(),
                    definitions: Vec::new(),
                },
                participant: None,
                agent: None,
                settings: None,
                source: None,
            },
            secrets: Default::default(),
        }
    }

    fn read() -> Read {
        Read::TaskChanges {
            issue: "task_fixture".into(),
            base: "HEAD".into(),
            head: None,
        }
    }

    fn unavailable_peer(error: anyhow::Error) -> String {
        let error = error.downcast::<Error>().unwrap();
        assert_eq!(error.code, ErrorCode::Unavailable);
        assert_eq!(
            error.data.expect("Machine diagnosis")["machine_name"],
            "Fixture Mini"
        );
        error.message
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
    fn a_welcome_without_the_registered_identity_cannot_supply_a_machine_reading() {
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
            let pooled = PeerPool::default()
                .query_resident(&machine, &read, READ_TIME)
                .unwrap_err();
            assert!(super::wrong_machine(&pooled), "{pooled:#}");
            assert!(unavailable_peer(pooled).contains("did not identify Machine"));
            let subscription = loopflow_execution::runtime::block_on(PeerSubscription::open(
                &machine,
                None,
                read.clone(),
                None,
            ))
            .err()
            .expect("an unverified welcome must be rejected");
            assert!(super::wrong_machine(&subscription), "{subscription:#}");
            assert!(unavailable_peer(subscription).contains("did not identify Machine"));
        }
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
        let sender = sender(bin.path());
        let pool = PeerPool::default();
        let first = pool.query(&machine, sender.clone(), &read()).unwrap();
        assert_eq!(first.result, "first read");
        assert_read_timeout(
            pool.query(&machine, sender, &read())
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
            session: "session_fixture".into(),
            terminal_id: None,
            work: None,
            machine: None,
        };
        assert_read_timeout(
            PeerPool::default()
                .operate(&machine, None, &attach, None, &mut |_| {})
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
                PeerSubscription::open(&machine, Some(sender(bin.path())), read(), None),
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
                Some(sender(bin.path())),
                read(),
                None,
            ))
            .err()
            .expect("the peer never sent a welcome");
        let message = unavailable_peer(error);
        assert!(
            message.contains(
                "Fixture Mini is unavailable: its server did not send a welcome within 10s"
            ),
            "{message}"
        );
    }

    #[test]
    fn a_shell_close_whose_reply_is_lost_reports_an_unknown_outcome() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let machine = machine();
        let _path = peer_script(bin.path(), Some(&machine.id), "IFS= read -r close");
        let close = ServerOperation::TaskShellClose {
            issue: "task_fixture".into(),
            shell_id: "fixture-shell".into(),
            machine: None,
        };
        let error = PeerPool::default()
            .operate(
                &machine,
                Some(sender(bin.path())),
                &close,
                None,
                &mut |_| {},
            )
            .expect_err("the peer closed the pipe after receiving the close")
            .downcast::<Error>()
            .unwrap();
        assert_eq!(error.code, ErrorCode::OutcomeUnknown);
    }
}
