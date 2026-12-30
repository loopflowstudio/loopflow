//! Blocking client for the server protocol: the readiness probe, one
//! connection with requests by id, and the ticketed connections that carry a
//! terminal's bytes or one message over the control limit. A connection
//! reaches this Machine's server on its socket and another Machine's over SSH.
use std::cell::Cell;
use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

use super::connection::{probe_machine, repair_commands, status_command};
use super::wire::{
    ClientIdentity, ConnectedClient, Hello, Readiness, Sender, ServerMessage, ServerOperation,
    SessionAttached, SessionBoundary, Welcome, WorkReadiness, WorkReadinessState, MAX_BULK,
    MAX_MESSAGE, MIN_REVISION, REVISION,
};
use crate::engine::{Error, ErrorCode};
use loopflow_model::durable::{Machine, RepositoryId};
use loopflow_model::id::LfSessionId;

type ClientMessage = super::wire::ClientMessage;

/// How long the server has to answer `status`, `hello`, `session.attach` or
/// a ticket. A session's later waits are unbounded unless the caller sets its
/// own limit.
pub const HANDSHAKE: Duration = Duration::from_secs(10);
/// The default limit for an answer from another Machine.
pub const ANSWER: Duration = Duration::from_secs(120);

/// `lf server status`: protocol compatibility and Work readiness.
#[derive(Debug, serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
pub struct Status {
    pub socket: PathBuf,
    pub ready: bool,
    /// A server accepted the connection, whatever it answered.
    pub listening: bool,
    pub work: WorkReadiness,
    pub instance: Option<String>,
    /// The newest protocol revision the server speaks.
    pub revision: Option<u32>,
    /// The server's own executable; `lf install server` replaces a server
    /// whose executable is not the selected installation's.
    pub executable_sha256: Option<String>,
    /// Every welcomed connection still open; empty when no server answered.
    pub clients: Vec<ConnectedClient>,
    pub error: Option<String>,
}

pub fn status() -> Result<Status> {
    Ok(status_at(&super::socket_path()?))
}

const UNKNOWN_WORK: WorkReadiness = WorkReadiness {
    state: WorkReadinessState::Unknown,
    error: None,
};

pub fn status_at(path: &Path) -> Status {
    let mut listening = false;
    match probe(path, &mut listening) {
        Ok(answer) => Status::from_readiness(path.to_owned(), answer),
        Err(error) => Status {
            socket: path.to_owned(),
            ready: false,
            listening,
            work: UNKNOWN_WORK,
            instance: None,
            revision: None,
            executable_sha256: None,
            clients: Vec::new(),
            error: Some(error.to_string()),
        },
    }
}

fn probe(path: &Path, listening: &mut bool) -> Result<Readiness> {
    for request in [ClientMessage::Readiness, ClientMessage::Status] {
        *listening = false;
        let stream = connect(path)?;
        *listening = true;
        stream.set_read_timeout(Some(HANDSHAKE))?;
        let mut socket = Socket::new(Stream::Local(stream), 64 * 1024);
        let legacy = matches!(request, ClientMessage::Status);
        let reply = match socket.send(&request).and_then(|()| socket.receive()) {
            Ok(reply) => reply,
            // Closing with unread bytes can look like a reset instead of EOF.
            Err(error) if resets(&error) => None,
            Err(error) if timed_out(&error) => {
                return Err(Error::new(
                    ErrorCode::Unavailable,
                    stalled(error, "answer the readiness request", HANDSHAKE).to_string(),
                )
                .with(serde_json::json!({"reason":"work_stalled"}))
                .into())
            }
            Err(error) => return Err(error),
        };
        match reply {
            Some(ServerMessage::Readiness(answer)) if !legacy => return Ok(answer),
            Some(ServerMessage::Status(status)) => {
                return Ok(Readiness {
                    status,
                    work: UNKNOWN_WORK,
                })
            }
            None => continue,
            Some(ServerMessage::Error {
                code: ErrorCode::Invalid,
                ..
            }) if !legacy => continue,
            Some(message) => {
                message.accepted()?;
                anyhow::bail!("Server did not answer the readiness request")
            }
        }
    }
    Err(Error::new(ErrorCode::Incompatible, OLDER_PROTOCOL).into())
}

/// Keep the refusal typed until launch has decided whether setup can help.
pub(crate) fn open_for_work(path: &Path) -> Result<Connection, Error> {
    let mut listening = false;
    let answer = probe(path, &mut listening).map_err(|e| launch_refusal(e, listening))?;
    if let Some(error) = readiness_error(&answer) {
        return Err(error);
    }
    Connection::open_at(path).map_err(|e| launch_refusal(e, true))
}

fn launch_refusal(error: anyhow::Error, listening: bool) -> Error {
    let stopped = !listening || service_is_stopped(&error);
    let mut error = error
        .downcast::<Error>()
        .unwrap_or_else(|error| Error::machine(ErrorCode::Unavailable, format!("{error:#}")));
    let reason = match error.code {
        ErrorCode::Busy => "server_busy",
        ErrorCode::Incompatible => "server_incompatible",
        _ if stopped => {
            error.machine = Some(error.to_string());
            error.sentence = Some(
                "Loopflow server is not running. Run lf install server, then lf server status."
                    .into(),
            );
            "server_not_running"
        }
        _ if error.data.is_some() => return error,
        _ => "work_unavailable",
    };
    let data = error.data.get_or_insert_with(|| serde_json::json!({}));
    if let Some(fields) = data.as_object_mut() {
        fields.insert("reason".into(), reason.into());
    }
    error
}

fn readiness_error(Readiness { status, work }: &Readiness) -> Option<Error> {
    if super::wire::compatible_revision(status.revision, status.min_revision).is_none() {
        return Some(
            incompatible_server(status.revision, status.min_revision)
                .with(serde_json::json!({"reason":"server_incompatible"})),
        );
    }
    let (cause, reason) = match work.state {
        WorkReadinessState::Ready | WorkReadinessState::Unknown => return None,
        WorkReadinessState::Stalled => ("stalled", "work_stalled"),
        WorkReadinessState::Unavailable => ("unavailable", "work_unavailable"),
    };
    let mut error = Error::new(
        ErrorCode::Unavailable,
        format!("Loopflow server is reachable, but Work is {cause}."),
    );
    error.machine = work.error.clone();
    Some(error.with(serde_json::json!({"reason":reason})))
}

impl Status {
    pub fn from_readiness(socket: PathBuf, answer: Readiness) -> Self {
        let error = readiness_error(&answer).map(|error| error.to_string());
        let Readiness { status, work } = answer;
        Self {
            socket,
            ready: error.is_none(),
            listening: true,
            work,
            instance: Some(status.instance),
            revision: Some(status.revision),
            executable_sha256: Some(status.executable_sha256),
            clients: status.clients,
            error,
        }
    }
}

fn incompatible_server(revision: u32, min_revision: u32) -> Error {
    Error::new(
        ErrorCode::Incompatible,
        format!(
            "Loopflow server speaks protocol revisions {min_revision}–{revision}; this build speaks {MIN_REVISION}–{REVISION}; update the selected installation"
        ),
    )
}

/// Check a server's advertised range and the revision it selected.
fn require_compatible(welcome: &Welcome) -> Result<(), Error> {
    if super::wire::compatible_revision(welcome.server_revision, welcome.min_revision)
        != Some(welcome.revision)
    {
        return Err(incompatible_server(
            welcome.server_revision,
            welcome.min_revision,
        ));
    }
    Ok(())
}

pub fn service_is_stopped(error: &anyhow::Error) -> bool {
    error
        .root_cause()
        .downcast_ref::<io::Error>()
        .is_some_and(|io| {
            matches!(
                io.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            )
        })
}

fn resets(error: &anyhow::Error) -> bool {
    error
        .root_cause()
        .downcast_ref::<std::io::Error>()
        .is_some_and(|error| {
            matches!(
                error.kind(),
                std::io::ErrorKind::UnexpectedEof
                    | std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::BrokenPipe
            )
        })
}

/// A revision-1 server reads `{"ty` as an absurd frame length and closes.
const OLDER_PROTOCOL: &str = "Loopflow server closed the connection without answering; it may speak an older protocol; update the selected installation";

/// What a request returned, and the trace that correlates its diagnostics.
#[derive(Debug, Clone, PartialEq)]
pub struct Response {
    pub trace_id: loopflow_model::id::TraceId,
    pub result: serde_json::Value,
    /// The owning Machine's planning revision after a write. Absent for reads.
    pub revisions: Option<loopflow_model::revisions::Revisions>,
}

/// A peer's answer can be a refusal on a healthy connection. Losing the
/// connection before an answer is a separate decision for a caller that retries.
#[derive(Debug, thiserror::Error)]
pub enum RequestError {
    #[error(transparent)]
    Refused(Error),
    #[error(transparent)]
    Disconnected(anyhow::Error),
    #[error(transparent)]
    Failed(anyhow::Error),
}

impl RequestError {
    pub fn into_error(self) -> anyhow::Error {
        match self {
            Self::Refused(error) => error.into(),
            Self::Disconnected(error) | Self::Failed(error) => error,
        }
    }
}

impl From<anyhow::Error> for RequestError {
    fn from(error: anyhow::Error) -> Self {
        if resets(&error) {
            Self::Disconnected(error)
        } else {
            Self::Failed(error)
        }
    }
}

/// What carries a connection's bytes to a server.
#[derive(Debug, Clone)]
enum Carrier {
    /// This Machine's server, at its socket.
    Socket(PathBuf),
    /// Another Machine's server through its SSH entry.
    Ssh(Machine),
}

impl Carrier {
    /// A fresh connection that reads at most `capacity` bytes ahead.
    fn open(&self, capacity: usize) -> Result<Socket> {
        let stream = match self {
            Self::Socket(path) => Stream::Local(connect(path)?),
            Self::Ssh(machine) => {
                let (pipe, output, input) = super::ssh::Pipe::open(machine)?;
                Stream::Ssh {
                    pipe,
                    input,
                    output,
                    deadline: Cell::new(None),
                }
            }
        };
        Ok(Socket::new(stream, capacity))
    }
}

/// What accompanies a request across the SSH connection.
#[derive(Debug, Clone)]
pub enum PeerScope {
    Resident,
    Repository(RepositoryId),
    Sender(Box<Sender>),
}

impl PeerScope {
    pub fn read(repository: Option<RepositoryId>) -> Self {
        repository.map_or(Self::Resident, Self::Repository)
    }

    pub fn write(sender: Option<Sender>) -> Self {
        sender.map_or(Self::Resident, |sender| Self::Sender(Box::new(sender)))
    }
}

/// One connection: hello and welcome once, then requests, subscriptions and
/// cancels by id for its lifetime.
#[derive(Debug)]
pub struct Connection {
    socket: Socket,
    welcome: Welcome,
    /// Messages received while waiting for another id's answer.
    pending: VecDeque<ServerMessage>,
    /// Where ticketed connections for bulk messages open.
    carrier: Carrier,
    /// CLI connections may use the same sender for their lifetime.
    sender: Option<Sender>,
}

impl Connection {
    /// A ticket for a running Session, addressed by Task or Machine when
    /// its record lives on a peer.
    pub fn session_ticket(
        &mut self,
        session: &LfSessionId,
        terminal_id: Option<loopflow_model::id::TerminalId>,
        work: Option<&loopflow_model::id::WorkId>,
        machine: Option<&loopflow_model::durable::MachineId>,
    ) -> Result<SessionAttached> {
        let answer = self.query(ServerOperation::SessionAttach {
            session_id: session.clone(),
            terminal_id,
            work_id: work.cloned(),
            machine: machine.cloned(),
        })?;
        serde_json::from_value(answer.result)
            .context("Loopflow server answered session.attach without a ticket")
    }

    /// The selected Machine's server.
    pub fn open() -> Result<Self> {
        Self::open_at(&super::socket_path()?)
    }

    pub fn open_at(path: &Path) -> Result<Self> {
        let carrier = Carrier::Socket(path.to_path_buf());
        let connection = Self::start(carrier, identity("cli", "lf"), HANDSHAKE)?;
        connection.set_read_timeout(None)?;
        Ok(connection)
    }

    /// `machine`'s server, over SSH. Its `lf server connect` starts the
    /// server when none is running. Every operation sent here runs there,
    /// with what `sender` says this `lf` runs with.
    ///
    /// The welcome has at most [`HANDSHAKE`] and what is left of `until`.
    pub fn open_on(machine: &Machine, sender: Sender, until: Option<Instant>) -> Result<Self> {
        let mut connection = Self::open_peer(machine, until)?;
        connection.sender = Some(sender);
        Ok(connection)
    }

    /// An SSH connection shared by requests that each name their sender.
    pub fn open_peer(machine: &Machine, until: Option<Instant>) -> Result<Self> {
        Self::open_peer_named(machine, "lf", until)
    }

    /// Give a held Machine connection a name in `lf server status`.
    pub fn open_peer_named(machine: &Machine, name: &str, until: Option<Instant>) -> Result<Self> {
        let connection = Self::start(
            Carrier::Ssh(machine.clone()),
            identity(super::wire::MACHINE_CLIENT, name),
            left(until).min(HANDSHAKE),
        )
        .map_err(|error| unavailable_on(machine, error))?;
        verify_welcome(machine, connection.welcome())?;
        connection.set_read_timeout(None)?;
        Ok(connection)
    }

    /// Hello and welcome within `within`, which stays set until the caller
    /// has what it opened the connection for.
    fn start(carrier: Carrier, client: ClientIdentity, within: Duration) -> Result<Self> {
        let until = Some(Instant::now() + within);
        let mut socket = carrier.open(64 * 1024)?;
        socket.set_read_timeout(Some(within))?;
        let hello = socket.send(&ClientMessage::Hello(Hello {
            revision: REVISION,
            min_revision: MIN_REVISION,
            client,
        }));
        // A destination that exits before reading, as SSH does when it cannot
        // connect, closes the pipe under the hello: its exit says why.
        if let Err(error) = hello {
            return Err(match resets(&error) {
                true => socket.ended(OLDER_PROTOCOL, ErrorCode::Unavailable),
                false => error,
            });
        }
        // A peer on another revision may refuse hello in a shape we cannot decode.
        let answer = match socket.receive() {
            Ok(answer) => answer.map(accept_welcome).transpose(),
            Err(error) if error.is::<serde_json::Error>() => Err(unreadable_hello()),
            Err(error) => {
                return Err(match &carrier {
                    Carrier::Ssh(machine) => {
                        unanswered(error, machine, within, ErrorCode::Unavailable)
                    }
                    Carrier::Socket(_) => stalled(error, "welcome the connection", within),
                })
            }
        }
        .map_err(|error| match &carrier {
            Carrier::Ssh(machine) if error.code == ErrorCode::Incompatible => {
                crate::runtime::block_on(incompatible_on(machine, error, until))
            }
            _ => error,
        })?;
        match answer {
            Some(welcome) => Ok(Self {
                socket,
                welcome,
                pending: VecDeque::new(),
                carrier,
                sender: None,
            }),
            None => Err(socket.ended(OLDER_PROTOCOL, ErrorCode::Unavailable)),
        }
    }

    pub fn welcome(&self) -> &Welcome {
        &self.welcome
    }

    /// How long a wait for the server may last; none by default.
    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> Result<()> {
        self.socket.set_read_timeout(timeout)
    }

    /// Send a request without waiting; its answer arrives through
    /// [`Self::request`] or [`Self::reading`]. A request over the control limit
    /// travels on a ticketed connection and is answered here like any other.
    pub fn send(&mut self, operation: impl serde::Serialize) -> Result<String> {
        self.send_until(operation, None)
    }

    /// Send one operation with a deadline for writing its bytes.
    pub fn send_until(
        &mut self,
        operation: impl serde::Serialize,
        until: Option<Instant>,
    ) -> Result<String> {
        self.send_as(
            operation,
            PeerScope::write(self.sender.clone()),
            None,
            until,
        )
        .map_err(RequestError::into_error)
    }

    fn send_as(
        &mut self,
        operation: impl serde::Serialize,
        scope: PeerScope,
        idempotency_key: Option<String>,
        until: Option<Instant>,
    ) -> Result<String, RequestError> {
        let id = uuid::Uuid::new_v4().to_string();
        let operation = serde_json::to_value(operation).map_err(anyhow::Error::from)?;
        let message = match scope {
            PeerScope::Resident => ClientMessage::Request {
                id: id.clone(),
                operation,
                idempotency_key,
            },
            PeerScope::Repository(repository) => ClientMessage::PeerRead {
                id: id.clone(),
                operation,
                repository,
            },
            PeerScope::Sender(sender) => ClientMessage::PeerRequest {
                id: id.clone(),
                operation,
                sender,
                idempotency_key,
            },
        };
        let line = Socket::line(&message)?;
        if line.len() <= MAX_MESSAGE {
            self.socket.write(&line, until)?;
        } else {
            self.upload(line, until)?;
        }
        Ok(id)
    }

    fn upload(&mut self, line: String, until: Option<Instant>) -> Result<(), RequestError> {
        if line.len() > MAX_BULK {
            return Err(RequestError::Failed(anyhow::anyhow!(
                "Server request exceeds {MAX_BULK} bytes"
            )));
        }
        let ticket = self
            .request_as(
                ServerOperation::RequestUpload { bytes: line.len() },
                PeerScope::Resident,
                None,
                ErrorCode::Unavailable,
                until,
            )?
            .result;
        let ticket = ticket["ticket"]
            .as_str()
            .context("Server did not issue an upload ticket")?;
        let mut socket = redeem(&self.carrier, ticket, until)?;
        socket.write(&line, until)?;
        if matches!(self.carrier, Carrier::Ssh(_)) {
            // The SSH child may still be forwarding the final bytes in its
            // stdin pipe. The peer closes the ticket once it has the request.
            if let Some(message) = socket.receive()? {
                message.accepted().map_err(RequestError::Refused)?;
                return Err(RequestError::Failed(anyhow::anyhow!(
                    "Unexpected reply on upload connection"
                )));
            }
        }
        Ok(())
    }

    /// Read one bulk message using a ticket from the named Machine.
    pub fn fetch_peer(
        machine: &Machine,
        ticket: &str,
        until: Option<Instant>,
    ) -> Result<ServerMessage> {
        let within = left(until);
        Self::fetch_from(&Carrier::Ssh(machine.clone()), ticket, until).map_err(|error| {
            unavailable_on(
                machine,
                unanswered(error, machine, within, ErrorCode::Unavailable),
            )
        })
    }

    fn fetch_from(
        carrier: &Carrier,
        ticket: &str,
        until: Option<Instant>,
    ) -> Result<ServerMessage> {
        let mut socket = redeem(carrier, ticket, until)?;
        let mut line = Vec::new();
        (&mut socket.reader)
            .take(MAX_BULK as u64 + 1)
            .read_until(b'\n', &mut line)?;
        anyhow::ensure!(
            line.len() <= MAX_BULK && line.ends_with(b"\n"),
            "Loopflow server did not deliver the bulk message"
        );
        Ok(serde_json::from_slice(&line)?)
    }

    /// One request and its answer; other ids' messages wait in `pending`.
    pub fn request(&mut self, operation: impl serde::Serialize) -> Result<Response> {
        self.request_until(operation, None)
    }

    /// One request under the caller's ID, so a repeat can recover its answer.
    #[cfg(feature = "test-support")]
    pub fn request_with_key(
        &mut self,
        operation: impl serde::Serialize,
        idempotency_key: &str,
    ) -> Result<Response> {
        self.request_as(
            operation,
            PeerScope::write(self.sender.clone()),
            Some(idempotency_key.into()),
            ErrorCode::OutcomeUnknown,
            None,
        )
        .map_err(RequestError::into_error)
    }

    /// A request with the caller's deadline for the SSH exchange.
    pub fn request_until(
        &mut self,
        operation: impl serde::Serialize,
        until: Option<Instant>,
    ) -> Result<Response> {
        self.request_as(
            operation,
            PeerScope::write(self.sender.clone()),
            None,
            ErrorCode::OutcomeUnknown,
            until,
        )
        .map_err(RequestError::into_error)
    }

    /// Rental bootstrap can take minutes. Wait for the hub's answer while SSH
    /// is connected so an accepted rental request is never retried as a read.
    pub fn rental<T: serde::de::DeserializeOwned>(
        &mut self,
        operation: ServerOperation,
    ) -> Result<T> {
        let answer = match self.request_on(
            operation,
            PeerScope::Resident,
            None,
            ErrorCode::OutcomeUnknown,
            None,
            &mut |_| {},
        ) {
            Ok(answer) => answer,
            Err(RequestError::Refused(error)) => return Err(error.into()),
            Err(error) => return Err(Error::outcome_unknown(&error.into_error()).into()),
        };
        serde_json::from_value(answer.result)
            .context("decode the hub's rental answer")
            .map_err(|error| Error::outcome_unknown(&error).into())
    }

    /// A read has no effect to recover if the Machine loses the connection.
    pub fn query(&mut self, operation: impl serde::Serialize) -> Result<Response> {
        self.query_until(operation, None)
    }

    /// A read with the caller's deadline for the SSH exchange.
    pub fn query_until(
        &mut self,
        operation: impl serde::Serialize,
        until: Option<Instant>,
    ) -> Result<Response> {
        self.query_in(self.repository(), operation, until)
    }

    fn repository(&self) -> Option<RepositoryId> {
        self.sender.as_ref().map(|sender| sender.repository.clone())
    }

    /// A forwarded read needs only the repository selected by its route.
    pub fn query_in(
        &mut self,
        repository: Option<RepositoryId>,
        operation: impl serde::Serialize,
        until: Option<Instant>,
    ) -> Result<Response> {
        self.request_as(
            operation,
            PeerScope::read(repository),
            None,
            ErrorCode::Unavailable,
            until,
        )
        .map_err(RequestError::into_error)
    }

    /// A request ID names a repeatable write. `disconnected` is the outcome if
    /// no reply arrives. Over SSH, `until` bounds this exchange, including bulk
    /// transfers, to at most [`ANSWER`].
    pub fn request_as(
        &mut self,
        operation: impl serde::Serialize,
        scope: PeerScope,
        idempotency_key: Option<String>,
        disconnected: ErrorCode,
        until: Option<Instant>,
    ) -> Result<Response, RequestError> {
        self.request_reporting(
            operation,
            scope,
            idempotency_key,
            disconnected,
            until,
            &mut |_| {},
        )
    }

    /// Deliver updates for this request as they arrive, before its final answer.
    pub fn request_reporting(
        &mut self,
        operation: impl serde::Serialize,
        scope: PeerScope,
        idempotency_key: Option<String>,
        disconnected: ErrorCode,
        until: Option<Instant>,
        progress: &mut dyn FnMut(String),
    ) -> Result<Response, RequestError> {
        let answer_deadline = Instant::now() + ANSWER;
        let until = match self.carrier {
            Carrier::Ssh(_) => Some(until.unwrap_or(answer_deadline).min(answer_deadline)),
            Carrier::Socket(_) => until,
        };
        self.request_on(
            operation,
            scope,
            idempotency_key,
            disconnected,
            until,
            progress,
        )
    }

    fn request_on(
        &mut self,
        operation: impl serde::Serialize,
        scope: PeerScope,
        idempotency_key: Option<String>,
        disconnected: ErrorCode,
        until: Option<Instant>,
        progress: &mut dyn FnMut(String),
    ) -> Result<Response, RequestError> {
        let within = left(until);
        let sent = self.send_as(operation, scope, idempotency_key, until);
        if matches!(self.carrier, Carrier::Ssh(_)) {
            self.set_read_timeout(until.map(|until| left(Some(until))))?;
        }
        let exchange = sent.and_then(|id| loop {
            let reply = self.wait(disconnected, until, |message| {
                answers(message, &id)
                    || matches!(message, ServerMessage::Progress { id: of, .. } if of == &id)
            })?;
            match reply {
                ServerMessage::Progress { step, .. } => progress(step),
                answer => break Ok(answer),
            }
        });
        let answer = match &self.carrier {
            Carrier::Socket(_) => exchange?,
            Carrier::Ssh(machine) => {
                self.set_read_timeout(None)?;
                let name_failure = |error| match disconnected {
                    ErrorCode::Unavailable => {
                        unavailable_on(machine, unanswered(error, machine, within, disconnected))
                    }
                    code => unanswered(error, machine, within, code),
                };
                exchange.map_err(|failure| match failure {
                    RequestError::Disconnected(error) => {
                        let error = if disconnected == ErrorCode::OutcomeUnknown {
                            Error::refused(&error, ErrorCode::OutcomeUnknown).into()
                        } else {
                            name_failure(error)
                        };
                        RequestError::Disconnected(error)
                    }
                    RequestError::Failed(error) => RequestError::Failed(name_failure(error)),
                    refusal => refusal,
                })?
            }
        };
        match answer {
            ServerMessage::Response {
                trace_id,
                result,
                revisions,
                ..
            } => Ok(Response {
                trace_id,
                result,
                revisions,
            }),
            ServerMessage::Error {
                id,
                code,
                sentence,
                machine,
                data,
                ..
            } => {
                let error = Error::from_wire(code, sentence, machine, data)
                    .map_err(|error| RequestError::Failed(error.into()))?;
                Err(if id.is_some() {
                    RequestError::Refused(error)
                } else {
                    RequestError::Failed(error.into())
                })
            }
            other => Err(RequestError::Failed(anyhow::anyhow!(
                "unexpected server message: {other:?}"
            ))),
        }
    }

    /// Start a subscription and return its id once the server confirms it.
    pub fn subscribe(&mut self, operation: impl serde::Serialize) -> Result<String> {
        let id = uuid::Uuid::new_v4().to_string();
        self.socket.send(&ClientMessage::watch(
            id.clone(),
            serde_json::to_value(operation)?,
            self.repository(),
            None,
        ))?;
        match self
            .wait(ErrorCode::Unavailable, None, |message| {
                answers(message, &id)
            })
            .map_err(RequestError::into_error)?
            .accepted()?
        {
            ServerMessage::Response { .. } => Ok(id),
            other => anyhow::bail!("unexpected server message: {other:?}"),
        }
    }

    /// The next frame in connection order, including typed events. Track event
    /// sequences before routing by ID; reconnect with fresh subscriptions on a gap.
    pub fn receive(&mut self) -> Result<Option<ServerMessage>> {
        match self.pending.pop_front() {
            Some(message) => Ok(Some(message)),
            None => self.socket.receive(),
        }
    }

    /// Duplicate the input descriptor for a readiness watcher. Only the
    /// connection may read from it.
    pub fn receive_descriptor(&self) -> io::Result<OwnedFd> {
        self.socket.reader.get_ref().as_fd().try_clone_to_owned()
    }

    /// Read an available frame, bounding the rest of a partial frame by
    /// `until`. An idle connection is distinct from one that has closed.
    pub fn receive_ready(&mut self, until: Instant) -> Result<Option<ServerMessage>> {
        if self.pending.is_empty() && !self.socket.readable()? {
            return Ok(None);
        }
        self.set_read_timeout(Some(left(Some(until))))?;
        let message = self.receive();
        self.set_read_timeout(None)?;
        Ok(Some(
            message?.context("Loopflow server closed the connection")?,
        ))
    }

    /// The next reading of subscription `id`, or `None` once it ended after
    /// its last; an error for it ends the subscription.
    pub fn reading(&mut self, id: &str) -> Result<Option<serde_json::Value>> {
        let message = self
            .wait(ErrorCode::Unavailable, None, |message| {
                matches!(message,
                    ServerMessage::Reading { id: of, .. }
                    | ServerMessage::Ended { id: of } if of == id
                ) || answers(message, id)
            })
            .map_err(RequestError::into_error)?;
        match message.accepted()? {
            ServerMessage::Reading { frame, .. } => Ok(Some(frame)),
            ServerMessage::Ended { .. } => Ok(None),
            other => anyhow::bail!("unexpected server message: {other:?}"),
        }
    }

    /// Ask subscription `id` for a reading whose `answers` is `checkpoint`.
    pub fn checkpoint(&mut self, id: &str, checkpoint: u64) -> Result<()> {
        self.socket.send(&ClientMessage::Mark {
            id: id.into(),
            mark: checkpoint,
        })
    }

    /// The first matching frame, including a refusal from the peer.
    fn wait(
        &mut self,
        disconnected: ErrorCode,
        until: Option<Instant>,
        mut matches: impl FnMut(&ServerMessage) -> bool,
    ) -> Result<ServerMessage, RequestError> {
        if let Some(index) = self.pending.iter().position(&mut matches) {
            return Ok(self
                .pending
                .remove(index)
                .expect("position names a pending message"));
        }
        loop {
            let Some(mut message) = self.socket.receive()? else {
                return Err(RequestError::Disconnected(self.socket.ended(
                    "Loopflow server closed the connection before answering",
                    disconnected,
                )));
            };
            if let ServerMessage::Bulk { ticket, .. } = &message {
                message = Self::fetch_from(&self.carrier, ticket, until)?;
            }
            if matches(&message) {
                return Ok(message);
            }
            self.pending.push_back(message);
        }
    }
}

pub fn identity(kind: &str, name: &str) -> ClientIdentity {
    ClientIdentity {
        kind: kind.into(),
        platform: std::env::consts::OS.into(),
        name: name.into(),
        version: crate::build_identity::version().into(),
    }
}

/// A hook gives the server two seconds to record the boundary before the turn continues.
pub fn report_boundary(boundary: SessionBoundary) -> Result<()> {
    ask(
        &super::socket_path()?,
        identity("hook", "lf __context-block"),
        ServerOperation::SessionBoundary(boundary),
        Duration::from_secs(2),
    )?;
    Ok(())
}

/// Connect, exchange `hello` and wait for one answer under a shared deadline.
pub fn ask(
    path: &Path,
    client: ClientIdentity,
    operation: impl serde::Serialize,
    within: Duration,
) -> Result<Response> {
    let deadline = std::time::Instant::now() + within;
    let mut connection = Connection::start(Carrier::Socket(path.to_path_buf()), client, within)?;
    let left = deadline.saturating_duration_since(std::time::Instant::now());
    anyhow::ensure!(
        !left.is_zero(),
        "Loopflow server did not answer within {}s",
        within.as_secs()
    );
    connection.set_read_timeout(Some(left))?;
    connection
        .request(operation)
        .map_err(|error| stalled(error, "answer", within))
}

/// A response or error for `id`, or an error for the whole connection.
fn answers(message: &ServerMessage, id: &str) -> bool {
    match message {
        ServerMessage::Response { id: of, .. } => of == id,
        ServerMessage::Error { id: of, .. } => of.as_deref().is_none_or(|of| of == id),
        _ => false,
    }
}

/// Two connections: a client asks `session.attach` for a ticket, and a fresh
/// one presents it. After `bridged`, that stream speaks the viewer protocol
/// with the Session's held terminal; until then it reads one byte at a time,
/// so no terminal byte is left in a buffer.
pub fn attach(path: &Path, session: &LfSessionId) -> Result<UnixStream> {
    let carrier = Carrier::Socket(path.to_path_buf());
    let mut connection = Connection::start(carrier, identity("cli", "lf"), HANDSHAKE)?;
    let issued = connection
        .session_ticket(session, None, None, None)
        .map_err(|error| stalled(error, "issue the attach ticket", HANDSHAKE))?;
    redeem_terminal(path, issued)
}

/// Open a single-use terminal ticket at the server that issued it.
pub fn redeem_terminal(path: &Path, issued: SessionAttached) -> Result<UnixStream> {
    let carrier = Carrier::Socket(path.to_path_buf());
    let mut socket = carrier.open(1)?;
    socket.set_read_timeout(Some(HANDSHAKE))?;
    socket.send(&ClientMessage::Attach {
        ticket: issued.ticket,
    })?;
    match socket
        .receive()
        .map_err(|error| stalled(error, "open the terminal bridge", HANDSHAKE))?
        .map(ServerMessage::accepted)
        .transpose()?
    {
        Some(ServerMessage::Bridged { .. }) => {}
        Some(other) => anyhow::bail!("unexpected server message: {other:?}"),
        None => anyhow::bail!("Loopflow server closed the connection before bridging"),
    }
    // Reading one byte at a time left nothing of the terminal's in a buffer.
    let Stream::Local(stream) = socket.reader.into_inner() else {
        unreachable!("a local carrier ends in a socket")
    };
    stream.set_read_timeout(None)?;
    Ok(stream)
}

/// How long another Machine's server has to answer for a caller that stops
/// waiting at `until`. Never zero, which a read takes as no limit.
fn left(until: Option<Instant>) -> Duration {
    until.map_or(ANSWER, |until| {
        until
            .saturating_duration_since(Instant::now())
            .clamp(Duration::from_millis(1), ANSWER)
    })
}

pub fn unreadable_hello() -> Error {
    Error::new(
        ErrorCode::Incompatible,
        "Cannot read the server's handshake. Update the older installation.",
    )
}

/// Read the peer's welcome or preserve its typed refusal.
pub fn accept_welcome(message: ServerMessage) -> Result<Welcome, Error> {
    match message.accepted()? {
        ServerMessage::Welcome(welcome) => {
            require_compatible(&welcome)?;
            Ok(welcome)
        }
        other => Err(Error::new(
            ErrorCode::Unavailable,
            "Server did not welcome the connection.",
        )
        .because(format!("{other:?}"))),
    }
}

/// Add repair directions at the peer that refused the handshake, before the
/// error can be relayed through another Machine. Keep its wire code and data.
pub async fn incompatible_on(
    machine: &Machine,
    mut refusal: Error,
    until: Option<Instant>,
) -> Error {
    if refusal.code != ErrorCode::Incompatible {
        return refusal;
    }
    let within = until.map_or(HANDSHAKE, |until| {
        until
            .saturating_duration_since(Instant::now())
            .min(HANDSHAKE)
    });
    let version = if within.is_zero() {
        None
    } else {
        tokio::time::timeout(within, probe_machine(machine, false, true))
            .await
            .ok()
            .and_then(Result::ok)
            .map(|probe| probe.version)
    };
    let name = machine.configured_label();
    let version = version.as_deref();
    let local_first = refusal
        .data
        .as_ref()
        .and_then(|data| data["update"].as_str())
        == Some("client");
    let prefix = match (name, version) {
        (_, Some(version)) => format!("{} runs lf {version}: ", name.unwrap_or("Machine")),
        (Some(name), None) => format!("{name}: "),
        (None, None) => String::new(),
    };
    let commands = repair_commands(name, version, local_first);
    let sentence = refusal
        .sentence
        .as_deref()
        .unwrap_or("The protocol revisions are incompatible.");
    refusal.sentence = Some(format!("{prefix}{sentence}\n{commands}"));
    refusal
}

/// Require the peer identity before sending any operations.
pub fn verify_welcome(machine: &Machine, welcome: &Welcome) -> Result<()> {
    if welcome
        .machine
        .as_ref()
        .and_then(|value| value["id"].as_str())
        == Some(machine.id.as_str())
    {
        return Ok(());
    }
    let message = match machine.configured_label() {
        Some(name) => format!(
            "{name} is unavailable: the peer welcome did not identify Machine {}",
            machine.id
        ),
        None => format!("The peer welcome did not identify Machine {}", machine.id),
    };
    let mut data = machine_error_data(machine);
    data["identity_mismatch"] = true.into();
    Err(Error::new(ErrorCode::Unavailable, message)
        .with(data)
        .into())
}

pub(super) fn machine_error_data(machine: &Machine) -> serde_json::Value {
    serde_json::json!({
        "resource": "machine",
        "machine_id": machine.id,
        "machine_label": machine.configured_label(),
        "machine_name": machine.name(),
    })
}

pub fn wrong_machine(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<Error>()
        .and_then(|error| error.data.as_ref())
        .is_some_and(|data| data["identity_mismatch"] == true)
}

/// Name the unreachable Machine while retaining a peer's typed refusal.
pub fn unavailable_on(machine: &Machine, error: anyhow::Error) -> anyhow::Error {
    let mut refusal = Error::refused(&error, ErrorCode::Unavailable);
    if refusal.code != ErrorCode::Unavailable || refusal.data.is_some() {
        return error;
    }
    if let Some(name) = machine.configured_label() {
        let check = status_command(name);
        refusal = Error::new(
            refusal.code,
            format!("{name} is unavailable. Check {check}."),
        )
        .because(refusal.to_string());
    }
    refusal.with(machine_error_data(machine)).into()
}

fn unanswered(
    error: anyhow::Error,
    machine: &Machine,
    within: Duration,
    code: ErrorCode,
) -> anyhow::Error {
    if !timed_out(&error) {
        return error;
    }
    let seconds = within.as_secs_f64().ceil();
    let message = match machine.configured_label() {
        Some(name) => anyhow::anyhow!(
            "{name} did not answer within {seconds}s; check {}",
            status_command(name)
        ),
        None => anyhow::anyhow!("Machine did not answer within {seconds}s"),
    };
    match code {
        ErrorCode::OutcomeUnknown => Error::outcome_unknown(&message),
        code => Error::new(code, message.to_string()),
    }
    .with(machine_error_data(machine))
    .into()
}

fn timed_out(error: &anyhow::Error) -> bool {
    matches!(
        error
            .root_cause()
            .downcast_ref::<std::io::Error>()
            .map(std::io::Error::kind),
        Some(std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut)
    )
}

/// A wait that `within` cut short, named for the answer it waited for.
fn stalled(error: anyhow::Error, answer: &str, within: Duration) -> anyhow::Error {
    if !timed_out(&error) {
        return error;
    }
    anyhow::anyhow!(
        "Loopflow server did not {answer} within {}s; check lf server status",
        within.as_secs()
    )
}

fn connect(path: &Path) -> Result<UnixStream> {
    let stream = UnixStream::connect(path).context(
        "Loopflow server unavailable; check lf server status and the selected installation",
    )?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    Ok(stream)
}

/// Newline-delimited JSON messages over one carrier's byte streams.
#[derive(Debug)]
struct Socket {
    reader: BufReader<Stream>,
}

#[derive(Debug)]
enum Stream {
    Local(UnixStream),
    Ssh {
        pipe: super::ssh::Pipe,
        input: UnixStream,
        output: std::process::ChildStdout,
        deadline: Cell<Option<Instant>>,
    },
}

impl AsFd for Stream {
    fn as_fd(&self) -> BorrowedFd<'_> {
        match self {
            Self::Local(stream) => stream.as_fd(),
            Self::Ssh { output, .. } => output.as_fd(),
        }
    }
}

impl Read for Stream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Local(stream) => stream.read(buffer),
            Self::Ssh {
                output, deadline, ..
            } => read_pipe(output, deadline.get(), buffer),
        }
    }
}

// SSH stdout is a pipe. Wait for bytes against the same deadline across partial reads.
fn read_pipe(
    pipe: &mut (impl Read + AsRawFd),
    deadline: Option<Instant>,
    buffer: &mut [u8],
) -> io::Result<usize> {
    if let Some(until) = deadline {
        let mut fd = libc::pollfd {
            fd: pipe.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        loop {
            let millis = remaining(until)?.as_millis().clamp(1, i32::MAX as u128) as i32;
            // SAFETY: fd describes the borrowed pipe and the array has one entry.
            match unsafe { libc::poll(&mut fd, 1, millis) } {
                -1 => return Err(io::Error::last_os_error()),
                0 => continue,
                _ => break,
            }
        }
    }
    pipe.read(buffer)
}

impl Socket {
    fn new(stream: Stream, capacity: usize) -> Self {
        Self {
            reader: BufReader::with_capacity(capacity, stream),
        }
    }

    fn set_read_timeout(&self, timeout: Option<Duration>) -> Result<()> {
        match self.reader.get_ref() {
            Stream::Local(stream) => stream.set_read_timeout(timeout)?,
            Stream::Ssh { deadline, .. } => {
                deadline.set(timeout.map(|timeout| Instant::now() + timeout))
            }
        }
        Ok(())
    }

    fn readable(&self) -> io::Result<bool> {
        if !self.reader.buffer().is_empty() {
            return Ok(true);
        }
        let mut fd = libc::pollfd {
            fd: self.reader.get_ref().as_fd().as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: fd describes a descriptor owned by the reader during this call.
        match unsafe { libc::poll(&mut fd, 1, 0) } {
            -1 => Err(io::Error::last_os_error()),
            ready => Ok(ready != 0),
        }
    }

    /// Why the server closed before answering: SSH says, the socket cannot.
    fn ended(&mut self, local: &str, code: ErrorCode) -> anyhow::Error {
        match self.reader.get_mut() {
            Stream::Ssh { pipe, deadline, .. } => pipe.ended(code, deadline.get()),
            Stream::Local(_) => anyhow::anyhow!("{local}"),
        }
    }

    fn send(&mut self, message: &ClientMessage) -> Result<()> {
        let line = Self::line(message)?;
        anyhow::ensure!(
            line.len() <= MAX_MESSAGE,
            "Server request exceeds {MAX_MESSAGE} bytes"
        );
        self.write(&line, None)
    }

    fn line(message: &ClientMessage) -> Result<String> {
        let mut line = serde_json::to_string(message)?;
        line.push('\n');
        Ok(line)
    }

    fn write(&mut self, line: &str, until: Option<Instant>) -> Result<()> {
        let mut bytes = line.as_bytes();
        match (self.reader.get_mut(), until) {
            (Stream::Local(stream), _) => stream.write_all(bytes)?,
            (Stream::Ssh { input, .. }, None) => {
                set_pipe_write_timeout(input, None)?;
                input.write_all(bytes)?;
            }
            (Stream::Ssh { input, .. }, Some(until)) => {
                while !bytes.is_empty() {
                    set_pipe_write_timeout(input, Some(remaining(until)?))?;
                    match input.write(bytes) {
                        Ok(0) => {
                            return Err(std::io::Error::from(std::io::ErrorKind::WriteZero).into())
                        }
                        Ok(written) => bytes = &bytes[written..],
                        Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(error) => return Err(error.into()),
                    }
                }
            }
        }
        Ok(())
    }

    /// The next message; `None` once the server closed after a whole message.
    fn receive(&mut self) -> Result<Option<ServerMessage>> {
        let mut line = Vec::new();
        (&mut self.reader)
            .take(MAX_MESSAGE as u64 + 1)
            .read_until(b'\n', &mut line)?;
        if line.is_empty() {
            return Ok(None);
        }
        anyhow::ensure!(
            line.len() <= MAX_MESSAGE,
            "Server message exceeds {MAX_MESSAGE} bytes"
        );
        if !line.ends_with(b"\n") {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "Loopflow server closed the connection mid-message",
            )
            .into());
        }
        Ok(Some(serde_json::from_slice(&line)?))
    }
}

fn set_pipe_write_timeout(input: &UnixStream, timeout: Option<Duration>) -> std::io::Result<()> {
    input.set_write_timeout(timeout).map_err(|error| {
        // macOS returns EINVAL when the other end of the socket pair closed.
        if error.raw_os_error() == Some(libc::EINVAL) {
            std::io::ErrorKind::BrokenPipe.into()
        } else {
            error
        }
    })
}

fn remaining(until: Instant) -> std::io::Result<Duration> {
    let left = until.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(std::io::ErrorKind::TimedOut.into());
    }
    Ok(left)
}

/// An admitted bulk connection. Its reader keeps any prefetched body bytes.
fn redeem(carrier: &Carrier, ticket: &str, until: Option<Instant>) -> Result<Socket> {
    let mut socket = carrier.open(64 * 1024)?;
    let handshake = left(until).min(HANDSHAKE);
    socket.set_read_timeout(Some(handshake))?;
    socket.send(&ClientMessage::Attach {
        ticket: ticket.into(),
    })?;
    let answer = socket.receive().map_err(|error| match carrier {
        Carrier::Socket(_) => stalled(error, "admit the ticket", handshake),
        Carrier::Ssh(machine) => unanswered(error, machine, handshake, ErrorCode::Unavailable),
    })?;
    match answer.map(ServerMessage::accepted).transpose()? {
        Some(ServerMessage::Admitted) => {}
        Some(other) => anyhow::bail!("Server did not admit the ticket: {other:?}"),
        None => {
            return Err(socket.ended(
                "Loopflow server closed the connection before admitting the ticket",
                ErrorCode::Unavailable,
            ))
        }
    }
    socket.set_read_timeout(Some(left(until)))?;
    Ok(socket)
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    use std::time::{Duration, Instant};

    use super::{ask, attach, Connection, Stream, HANDSHAKE};
    use crate::machine::wire::{
        Limits, ServerMessage, Welcome, MAX_CONNECTIONS, MAX_MESSAGE, MIN_REVISION, REVISION,
    };
    use loopflow_model::id::LfSessionId;

    fn welcome_fixture() -> Welcome {
        let ServerMessage::Welcome(welcome) =
            serde_json::from_str(include_str!("../../tests/fixtures/dto/server/welcome.json"))
                .unwrap()
        else {
            panic!("expected welcome");
        };
        welcome
    }

    #[test]
    fn peer_refusals_keep_both_parts_and_reject_empty_frames() {
        let raw = include_str!("../../tests/fixtures/dto/server/error_outcome_unknown.json");
        let mut frame: serde_json::Value = serde_json::from_str(raw).unwrap();
        let error = serde_json::from_value::<ServerMessage>(frame.clone())
            .unwrap()
            .accepted()
            .unwrap_err();
        assert_eq!(error.to_string(), "The request may have gone through. Inspect the affected work before retrying. database is locked");
        frame["sentence"] = serde_json::Value::Null;
        let error = serde_json::from_value::<ServerMessage>(frame.clone())
            .unwrap()
            .accepted()
            .unwrap_err();
        assert_eq!(error.to_string(), "database is locked");
        frame["machine"] = serde_json::Value::Null;
        let error = serde_json::from_value::<ServerMessage>(frame)
            .unwrap()
            .accepted()
            .unwrap_err();
        assert_eq!(error.code, super::ErrorCode::Unavailable);
    }

    #[test]
    fn peer_errors_keep_identity_in_data_and_only_offer_checks_for_real_keys() {
        use crate::engine::{Error, ErrorCode};
        use loopflow_model::durable::{Machine, MachineId};
        use time::OffsetDateTime;

        let welcome = welcome_fixture();
        let mut peer = Machine {
            id: MachineId::new(),
            label: None,
            route: "mini".into(),
            created_at: OffsetDateTime::UNIX_EPOCH,
            observed_at: OffsetDateTime::UNIX_EPOCH,
        };
        for (key, expected_label) in [("  ", None), (" Mini ", Some(" Mini "))] {
            peer.label = Some(key.into());
            let timeout = super::unanswered(
                std::io::Error::from(std::io::ErrorKind::TimedOut).into(),
                &peer,
                Duration::from_secs(3),
                ErrorCode::Unavailable,
            );
            let unavailable = super::unavailable_on(&peer, timeout);
            let mismatch = super::verify_welcome(&peer, &welcome).unwrap_err();
            assert!(super::wrong_machine(&mismatch));
            let refusal = crate::runtime::block_on(super::incompatible_on(
                &peer,
                Error::new(ErrorCode::Incompatible, "too old"),
                Some(Instant::now()),
            ));
            if expected_label.is_some() {
                assert_eq!(
                    unavailable.to_string(),
                    " Mini  did not answer within 3s; check lf machine ls --check ' Mini '"
                );
                assert!(mismatch.to_string().starts_with(" Mini  is unavailable:"));
                assert!(refusal
                    .sentence
                    .unwrap()
                    .contains("lf machine update ' Mini '"));
            } else {
                assert_eq!(unavailable.to_string(), "Machine did not answer within 3s");
                assert_eq!(
                    mismatch.to_string(),
                    format!("The peer welcome did not identify Machine {}", peer.id)
                );
                assert_eq!(
                    refusal.sentence.unwrap(),
                    "too old\n  Update this Machine: lf install"
                );
            }
            for error in [unavailable, mismatch] {
                let data = error.downcast::<Error>().unwrap().data.unwrap();
                assert_eq!(data["machine_id"], peer.id.as_str());
                assert_eq!(data["machine_label"].as_str(), expected_label);
                assert_eq!(
                    data["machine_name"],
                    expected_label.unwrap_or(peer.id.as_str())
                );
            }
        }
    }

    #[test]
    fn a_pipe_that_stays_silent_past_its_bound_times_out_and_keeps_what_arrived() {
        let (mut reader, mut writer) = std::io::pipe().unwrap();
        writer.write_all(b"answer").unwrap();
        let mut buffer = [0; 3];
        let until = Some(Instant::now() + HANDSHAKE);
        assert_eq!(
            super::read_pipe(&mut reader, until, &mut buffer).unwrap(),
            3
        );
        assert_eq!(&buffer, b"ans");
        let expired = super::read_pipe(&mut reader, Some(Instant::now()), &mut buffer).unwrap_err();
        assert!(super::timed_out(&expired.into()));
        assert_eq!(
            super::read_pipe(&mut reader, until, &mut buffer).unwrap(),
            3
        );
        assert_eq!(&buffer, b"wer");

        let until = Some(Instant::now() + Duration::from_millis(50));
        let silent = super::read_pipe(&mut reader, until, &mut buffer).unwrap_err();
        assert!(super::timed_out(&silent.into()));
        drop(writer);
        assert_eq!(super::read_pipe(&mut reader, None, &mut buffer).unwrap(), 0);
    }

    #[test]
    fn work_readiness_launch_refusals_keep_the_cause() {
        use super::ErrorCode::{Busy, Incompatible, Unavailable};
        let home = tempfile::tempdir_in("/tmp").unwrap();
        let path = home.path().join("machine.sock");
        let missing = super::open_for_work(&path).unwrap_err();
        assert_eq!(missing.code, Unavailable);
        assert_eq!(missing.data.unwrap()["reason"], "server_not_running");
        for (state, revision, code, reason) in [
            ("ready", REVISION - 1, Incompatible, "server_incompatible"),
            ("ready", REVISION, Busy, "server_busy"),
            ("stalled", REVISION, Unavailable, "work_stalled"),
            ("unavailable", REVISION, Unavailable, "work_unavailable"),
        ] {
            let listener = UnixListener::bind(&path).unwrap();
            let server = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                BufReader::new(&stream)
                    .read_line(&mut String::new())
                    .unwrap();
                let mut answer: serde_json::Value = serde_json::from_str(include_str!(
                    "../../tests/fixtures/dto/server/readiness.json"
                ))
                .unwrap();
                answer["revision"] = revision.into();
                answer["min_revision"] = revision.into();
                answer["work"]["state"] = state.into();
                if state == "unavailable" {
                    answer["work"]["error"] = "database is locked".into();
                }
                writeln!(stream, "{answer}").unwrap();
                if code == Busy {
                    let (mut stream, _) = listener.accept().unwrap();
                    BufReader::new(&stream)
                        .read_line(&mut String::new())
                        .unwrap();
                    let reply = super::ServerMessage::error(
                        None,
                        super::Error::new(Busy, "at capacity")
                            .with(serde_json::json!({"max_connections":64})),
                    );
                    writeln!(stream, "{}", serde_json::to_string(&reply).unwrap()).unwrap();
                }
            });
            let error = super::open_for_work(&path).unwrap_err();
            server.join().unwrap();
            std::fs::remove_file(&path).unwrap();
            assert_eq!(error.code, code);
            if state == "unavailable" {
                assert_eq!(error.machine.as_deref(), Some("database is locked"));
                assert_eq!(
                    error.sentence.as_deref(),
                    Some("Loopflow server is reachable, but Work is unavailable.")
                );
            }
            let data = error.data.unwrap();
            assert_eq!(data["reason"], reason);
            if code == Busy {
                assert_eq!(data["max_connections"], 64);
            }
        }
    }

    #[test]
    fn work_readiness_legacy_status_is_unknown_and_keeps_the_responders_identity() {
        let home = tempfile::tempdir_in("/tmp").unwrap();
        let path = home.path().join("machine.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            for kind in ["readiness", "status"] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                assert_eq!(
                    serde_json::from_str::<serde_json::Value>(&line).unwrap()["type"],
                    kind
                );
                if kind == "status" {
                    let mut status: serde_json::Value = serde_json::from_str(include_str!(
                        "../../tests/fixtures/dto/server/status.json"
                    ))
                    .unwrap();
                    status["revision"] = (REVISION - 1).into();
                    status["min_revision"] = (MIN_REVISION - 1).into();
                    writeln!(stream, "{status}").unwrap();
                }
            }
        });
        let answer = super::status_at(&path);
        server.join().unwrap();
        assert!(answer.listening && !answer.ready);
        assert_eq!(answer.work.state, super::WorkReadinessState::Unknown);
        assert_eq!(answer.instance.as_deref(), Some("server-1"));
        assert_eq!(answer.revision, Some(REVISION - 1));
    }

    #[test]
    fn an_earlier_server_cannot_negotiate_the_current_wire_cut() {
        let mut welcome = welcome_fixture();
        super::require_compatible(&welcome).unwrap();
        welcome.revision = 25;
        welcome.server_revision = 25;
        welcome.min_revision = 25;
        let error = super::require_compatible(&welcome).unwrap_err();
        assert_eq!(error.code, super::ErrorCode::Incompatible,);
    }

    /// A server that accepts one connection and answers nothing until the
    /// client gives up; `welcome` first when `after_hello`.
    fn silent_server(after_hello: bool) -> (tempfile::TempDir, std::path::PathBuf) {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("server.sock");
        let listener = UnixListener::bind(&path).unwrap();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            if after_hello {
                reader.read_line(&mut line).unwrap();
                let welcome = ServerMessage::Welcome(Welcome {
                    client_id: "fixture-client".into(),
                    revision: REVISION,
                    server_revision: REVISION,
                    min_revision: MIN_REVISION,
                    instance: "fixture".into(),
                    build: "test".into(),
                    executable_sha256: "f".repeat(64),
                    machine: None,
                    // A peer advertises its own admission limits.
                    limits: Limits {
                        max_message: MAX_MESSAGE,
                        max_connections: MAX_CONNECTIONS,
                        max_open: 256,
                        max_retained_bytes: 64 * 1024 * 1024,
                    },
                });
                let mut text = serde_json::to_string(&welcome).unwrap();
                text.push('\n');
                stream.write_all(text.as_bytes()).unwrap();
            }
            // Hold the connection open until the client closes it.
            while reader.read_line(&mut line).unwrap() > 0 {}
        });
        (home, path)
    }

    fn within_bound(started: Instant) {
        let elapsed = started.elapsed();
        assert!(elapsed >= HANDSHAKE, "gave up early after {elapsed:?}");
        assert!(elapsed < HANDSHAKE * 2, "waited {elapsed:?}");
    }

    #[test]
    fn open_gives_up_on_a_server_that_never_welcomes() {
        let (_home, path) = silent_server(false);
        let started = Instant::now();
        let error = Connection::open_at(&path).expect_err("open stalled");
        within_bound(started);
        assert_eq!(
            error.to_string(),
            "Loopflow server did not welcome the connection within 10s; check lf server status"
        );
    }

    #[test]
    fn attach_gives_up_on_a_server_that_never_issues_a_ticket() {
        let (_home, path) = silent_server(true);
        let started = Instant::now();
        let error = attach(&path, &LfSessionId::from("session")).expect_err("attach stalled");
        within_bound(started);
        assert_eq!(
            error.to_string(),
            "Loopflow server did not issue the attach ticket within 10s; check lf server status"
        );
    }

    fn boundary() -> crate::machine::wire::ServerOperation {
        crate::machine::wire::ServerOperation::SessionBoundary(
            crate::machine::wire::SessionBoundary {
                moment: crate::machine::wire::BoundaryMoment::Tool,
                delivery: "/nonexistent/delivery.json".into(),
                adapter: None,
                callback: serde_json::json!({}),
                gap: None,
                printed: Vec::new(),
                inbox: None,
            },
        )
    }

    #[test]
    fn ask_gives_up_on_a_slow_server_within_its_one_deadline() {
        let within = std::time::Duration::from_millis(300);
        for welcomes in [false, true] {
            let (_home, path) = silent_server(welcomes);
            let started = Instant::now();
            let error = ask(&path, super::identity("cli", "lf"), boundary(), within)
                .expect_err("server stalled");
            let elapsed = started.elapsed();
            assert!(elapsed >= within, "gave up early after {elapsed:?}");
            assert!(elapsed < within * 3, "waited {elapsed:?}");
            assert!(error.to_string().contains("did not"), "{error:#}");
        }
    }

    #[test]
    fn ask_with_no_server_fails_at_once() {
        let home = tempfile::tempdir().unwrap();
        let started = Instant::now();
        let error = ask(
            &home.path().join("machine.sock"),
            super::identity("cli", "lf"),
            boundary(),
            std::time::Duration::from_secs(2),
        )
        .expect_err("no server");
        assert!(started.elapsed() < std::time::Duration::from_millis(500));
        assert!(error.to_string().contains("Loopflow server unavailable"));
    }

    #[test]
    fn a_welcomed_session_reads_without_a_bound() {
        let (_home, path) = silent_server(true);
        let connection = Connection::open_at(&path).unwrap();
        let Stream::Local(stream) = connection.socket.reader.get_ref() else {
            panic!("a local connection ends in a socket")
        };
        assert_eq!(stream.read_timeout().unwrap(), None);
    }
}
