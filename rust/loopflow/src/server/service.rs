//! One session per connection: hello, welcome, then requests multiplexed by id
//! until the client closes. Admitted work finishes even when its answer is lost.
//! All carriers dispatch through one server after their own admission. Only
//! the private Unix socket grants local authority.
use std::collections::HashMap;
use std::fs::OpenOptions;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{ready, Poll};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result};
use fs2::FileExt;
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{mpsc, watch, Notify, Semaphore};
use tokio::task::{AbortHandle, JoinSet};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;
use tokio_util::codec::{Framed, LinesCodec, LinesCodecError};

use super::answers::{Answer, Remembered};
use super::outbox::{Outbox, Reservation, MAX_OPEN, MAX_RETAINED, MAX_WRITES};
use super::peers::PeerPool;
use super::remote::Control;
use super::subscriptions::{Member, Subscriptions};
use super::ticket::{Admission, Purpose, Tickets};
use super::wire::{
    ClientIdentity, ClientMessage, ConnectedClient, Hello, Limits, Operation, Sender,
    ServerMessage, ServerOperation, SessionAttached, SessionStarted, Status, Welcome, MAX_BULK,
    MAX_CONNECTIONS, MAX_MESSAGE, MIN_REVISION, REVISION, TICKET_LIFETIME,
};
use crate::lf::commands::read::Read;
use loopflow_execution::engine::{Error, ErrorCode};
use loopflow_execution::terminal_holder::wire::Launch;
use loopflow_execution::transport::registry::{Registry, Start as TerminalStart};
use loopflow_model::durable::RepositoryId;

/// How long a connection has to send its first message.
const FIRST_MESSAGE: Duration = Duration::from_secs(5);
/// How long a client has to take a message before its connection ends.
const SEND: Duration = Duration::from_secs(5);
/// How long a ticketed connection has to carry its one large message.
const BULK: Duration = Duration::from_secs(120);
/// Answers waiting for one connection's socket.
const QUEUE: usize = 64;
/// How long the listener rests after `accept` fails, as it does out of descriptors.
const ACCEPT_RETRY: Duration = Duration::from_millis(100);
/// How often a custom-home server checks that its home still exists and whether it is idle.
const CUSTOM_HOME_CHECK: Duration = Duration::from_secs(2);
/// How long a custom-home server stays up with no clients, no held terminals,
/// and no unfinished Graphs or agents.
const CUSTOM_HOME_IDLE: Duration = Duration::from_secs(10 * 60);
/// How often an otherwise-idle custom-home server checks SQLite for unfinished
/// Graphs or agents.
const CUSTOM_HOME_EXECUTION_CHECK: Duration = Duration::from_secs(30);

type Lines = Framed<UnixStream, LinesCodec>;

/// A connection as its carrier delimits it: one protocol message per item.
pub(super) trait Carrier:
    Stream<Item = Result<String, <Self as Carrier>::Failure>>
    + Sink<String, Error = <Self as Carrier>::Failure>
    + Unpin
    + Send
{
    type Failure: Into<anyhow::Error> + Send + 'static;
}

impl Carrier for Lines {
    type Failure = LinesCodecError;
}

/// Protocol messages as WebSocket text frames. Binary frames belong to a
/// bridged terminal and are refused here; the carrier answers pings itself.
pub(super) struct Messages<S>(pub(super) WebSocketStream<S>);

impl<S: AsyncRead + AsyncWrite + Unpin + Send> Stream for Messages<S> {
    type Item = Result<String>;

    fn poll_next(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> Poll<Option<Self::Item>> {
        loop {
            let Some(message) = ready!(self.0.poll_next_unpin(cx)) else {
                return Poll::Ready(None);
            };
            return Poll::Ready(match message {
                Ok(Message::Text(text)) => Some(Ok(text.to_string())),
                Ok(Message::Close(_)) => None,
                Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_)) => continue,
                Ok(Message::Binary(_)) => Some(Err(anyhow::anyhow!(
                    "the control connection carries text messages"
                ))),
                Err(error) => Some(Err(error.into())),
            });
        }
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin + Send> Sink<String> for Messages<S> {
    type Error = anyhow::Error;

    fn poll_ready(mut self: Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> Poll<Result<()>> {
        self.0.poll_ready_unpin(cx).map_err(Into::into)
    }

    fn start_send(mut self: Pin<&mut Self>, item: String) -> Result<()> {
        Ok(self.0.start_send_unpin(Message::Text(item.into()))?)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> Poll<Result<()>> {
        self.0.poll_flush_unpin(cx).map_err(Into::into)
    }

    fn poll_close(mut self: Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> Poll<Result<()>> {
        self.0.poll_close_unpin(cx).map_err(Into::into)
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin + Send> Carrier for Messages<S> {
    type Failure = anyhow::Error;
}

/// Capabilities reserved for the same-user local Unix socket: mobile setup and
/// loopback capability URL minting. Absent on Tailscale and loopback carriers.
#[derive(Clone)]
pub(super) struct LocalAuthority {
    pub(super) remote: mpsc::Sender<Control>,
    pub(super) loopback: Result<Arc<super::loopback::Handle>, String>,
}

/// State shared by every carrier for one running server.
pub(super) struct Server {
    instance: Arc<str>,
    executable_sha256: String,
    pub(super) identity: Identity,
    slots: Arc<Semaphore>,
    listed: Mutex<HashMap<String, ClientState>>,
    peers: Arc<PeerPool>,
    pub(super) tickets: Arc<Tickets>,
    subscriptions: Arc<Subscriptions>,
    terminals: Option<Arc<Registry>>,
}

impl Server {
    fn new(
        instance: Arc<str>,
        executable_sha256: String,
        terminals: Option<Arc<Registry>>,
    ) -> Arc<Self> {
        Arc::new(Self {
            instance,
            executable_sha256,
            terminals,
            identity: Identity::default(),
            slots: Arc::new(Semaphore::new(MAX_CONNECTIONS)),
            listed: Mutex::default(),
            peers: Arc::default(),
            tickets: Arc::default(),
            subscriptions: Arc::default(),
        })
    }

    #[cfg(test)]
    pub(super) fn fixture() -> Arc<Self> {
        Self::new("incarnation".into(), "fixture".into(), None)
    }
}

/// The Machine identity held after the first successful read.
#[derive(Clone)]
pub(super) struct Identity {
    held: watch::Sender<Result<Value, String>>,
    retry: Arc<Notify>,
}

impl Default for Identity {
    fn default() -> Self {
        Self {
            held: watch::channel(Err("This Machine has not read its identity yet".into())).0,
            retry: Arc::default(),
        }
    }
}

impl Identity {
    fn current(&self) -> Option<Value> {
        let machine = self.held.borrow().as_ref().ok().cloned();
        if machine.is_none() {
            self.retry.notify_one();
        }
        machine
    }

    pub(super) async fn wait_until_known(&self) {
        self.held
            .subscribe()
            .wait_for(Result::is_ok)
            .await
            .expect("this identity holds its sender");
    }

    pub(super) fn read_error(&self) -> Option<String> {
        self.held.borrow().as_ref().err().cloned()
    }

    pub(super) async fn read_until_known(
        self,
        read: impl Fn() -> Result<Value> + Send + Sync + 'static,
    ) {
        let read = Arc::new(read);
        loop {
            let read = read.clone();
            let result = tokio::task::spawn_blocking(move || read())
                .await
                .map_err(anyhow::Error::from)
                .and_then(|result| result);
            match result {
                Ok(machine) => {
                    let _ = self.held.send_replace(Ok(machine));
                    return;
                }
                Err(error) => {
                    let message = format!("{error:#}");
                    let previous = self.held.send_replace(Err(message.clone()));
                    if previous.as_ref().err() != Some(&message) {
                        tracing::warn!(error = %message, "Machine identity unavailable");
                    }
                }
            }
            self.retry.notified().await;
        }
    }
}

struct ClientState {
    row: ConnectedClient,
    outbox: Outbox,
    open: Arc<Semaphore>,
}

/// A welcomed connection's row, removed when the connection ends.
pub(super) struct Listed<'a> {
    server: &'a Server,
    id: String,
    /// Another Machine connected: its operations run here.
    machine: bool,
    _permit: tokio::sync::SemaphorePermit<'a>,
    outbox: Outbox,
    open: Arc<Semaphore>,
}

impl<'a> Listed<'a> {
    fn new(
        server: &'a Server,
        id: String,
        client: ClientIdentity,
        permit: tokio::sync::SemaphorePermit<'a>,
        outbox: Outbox,
    ) -> Self {
        let open = Arc::new(Semaphore::new(MAX_OPEN));
        let machine = client.kind == loopflow_execution::machine::wire::MACHINE_CLIENT;
        let connected_at = time::OffsetDateTime::now_utc()
            .format(&time::format_description::well_known::Rfc3339)
            .expect("the current time formats as RFC 3339");
        lock(&server.listed).insert(
            id.clone(),
            ClientState {
                row: ConnectedClient {
                    id: id.clone(),
                    client,
                    connected_at,
                    requests: 0,
                    open: 0,
                    retained_bytes: 0,
                },
                outbox: outbox.clone(),
                open: open.clone(),
            },
        );
        Self {
            server,
            id,
            machine,
            _permit: permit,
            outbox,
            open,
        }
    }

    fn requested(&self) {
        if let Some(row) = lock(&self.server.listed).get_mut(&self.id) {
            row.row.requests += 1;
        }
    }
}

impl Drop for Listed<'_> {
    fn drop(&mut self) {
        lock(&self.server.listed).remove(&self.id);
    }
}

pub(super) fn lock<T>(shared: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// Oldest connection first.
fn connected(server: &Server) -> Vec<ConnectedClient> {
    let mut rows: Vec<_> = lock(&server.listed)
        .values()
        .map(|state| {
            let mut row = state.row.clone();
            row.open = MAX_OPEN - state.open.available_permits();
            row.retained_bytes = state.outbox.retained();
            row
        })
        .collect();
    rows.sort_by(|a, b| (&a.connected_at, &a.id).cmp(&(&b.connected_at, &b.id)));
    rows
}

pub(super) async fn run() -> Result<()> {
    let home = loopflow_execution::store::lf_home_dir();
    let custom_home = loopflow_execution::store::custom_home_selected();
    let home_identity = loopflow_execution::store::home_identity(&home);
    if custom_home && loopflow_execution::store::home_removed(&home, home_identity) {
        loopflow_execution::installation::server::retire_self_if_registered();
        tracing::info!(home = %home.display(), "Custom home is gone; server exiting");
        return Ok(());
    }
    loopflow_storage::instrumentation::enable_request_tracing();
    let observations = loopflow_execution::observe::Cache::shared();
    let _transcripts = loopflow_execution::transcript::watch::watch(&observations);
    let path = super::socket_path()?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(path.with_extension("lock"))?;
    lock.try_lock_exclusive()
        .context("Loopflow server is already running")?;
    if path.exists() {
        std::fs::remove_file(&path)?;
    }
    let listener = UnixListener::bind(&path)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    let executable_sha256 = loopflow_execution::installation::ArtifactIdentity::capture(
        loopflow_execution::installation::ArtifactRole::Cli,
        &std::env::current_exe()?,
    )?
    .sha256;
    let instance: Arc<str> = uuid::Uuid::new_v4().to_string().into();
    let (remote_control, remote_requests) = mpsc::channel(8);
    let (loopback_server, loopback_handle) = match super::loopback::Loopback::bind(&path).await {
        Ok((server, handle)) => (Some(server), Ok(handle)),
        Err(error) => {
            tracing::warn!(%error, "Browser review pages are unavailable");
            (None, Err(format!("{error:#}")))
        }
    };
    super::maintenance::start();
    tokio::spawn(loopflow_execution::ops::tracker_events::watch_owned_work(
        None,
    ));
    // Held terminals keep running in their holders whether or not this server
    // can host them; without a registry their views wait for the next server.
    let terminals = match Registry::open(&executable_sha256) {
        Ok(terminals) => Some(terminals),
        Err(error) => {
            tracing::error!(%instance, %error, "Held terminals are not hosted by this server");
            None
        }
    };
    super::recovery::start(terminals.clone());
    let local_authority = LocalAuthority {
        remote: remote_control,
        loopback: loopback_handle,
    };
    let server = Server::new(instance.clone(), executable_sha256, terminals);
    tokio::spawn(server.identity.clone().read_until_known(|| {
        loopflow_execution::journal::request::isolate(|| Read::MachineSelf.read())
    }));
    let remote =
        super::remote::manage(super::mobile::configured(), remote_requests, server.clone());
    let loopback = loopback_server.map(|listener| listener.run(server.clone()));
    let client_activity = Arc::new(Notify::new());
    let lifetime = {
        let slots = server.slots.clone();
        let terminals = server.terminals.clone();
        let activity = client_activity.clone();
        async move {
            if custom_home {
                watch_custom_home(
                    home,
                    home_identity,
                    slots,
                    terminals,
                    activity,
                    CustomHomeSchedule {
                        check_every: CUSTOM_HOME_CHECK,
                        idle_timeout: CUSTOM_HOME_IDLE,
                        execution_check_every: CUSTOM_HOME_EXECUTION_CHECK,
                    },
                    store_has_unfinished_execution,
                )
                .await
            } else {
                std::future::pending::<ShutdownReason>().await
            }
        }
    };
    tracing::info!(%instance, socket = %path.display(), "Loopflow server ready");
    tokio::select! {
        result = remote => result,
        result = async {
            match loopback {
                Some(server) => server.await,
                None => std::future::pending().await,
            }
        } => result,
        _ = server.peers.clone().expiring() => unreachable!("peer expiry runs until shutdown"),
        _ = server.tickets.expiring() => unreachable!("ticket expiry runs until shutdown"),
        reason = lifetime => {
            let _ = std::fs::remove_file(&path);
            match reason {
                // lf.log would recreate the removed home; stderr is already open.
                ShutdownReason::HomeRemoved => {
                    eprintln!("Custom-home Loopflow server exiting: its home was removed (instance {instance})");
                    loopflow_execution::installation::server::retire_self_if_registered();
                }
                ShutdownReason::Idle => {
                    tracing::info!(%instance, "Custom-home Loopflow server exiting after idling");
                }
            }
            Ok(())
        }
        result = local(listener, server.clone(), local_authority, client_activity) => result,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShutdownReason {
    HomeRemoved,
    Idle,
}

fn store_has_unfinished_execution(home: &std::path::Path) -> bool {
    let db = home.join("loopflow.db");
    if !db.exists() {
        return false;
    }
    loopflow_execution::store::opening::open_read_only_validated(&db)
        .ok()
        .and_then(|store| store.has_unfinished_execution().ok())
        .unwrap_or(false)
}

#[derive(Debug, Clone, Copy)]
struct CustomHomeSchedule {
    check_every: Duration,
    idle_timeout: Duration,
    execution_check_every: Duration,
}

async fn watch_custom_home(
    home: std::path::PathBuf,
    initial_identity: Option<(u64, u64)>,
    slots: Arc<Semaphore>,
    terminals: Option<Arc<Registry>>,
    client_activity: Arc<Notify>,
    schedule: CustomHomeSchedule,
    has_unfinished_execution: impl Fn(&std::path::Path) -> bool + Send + Sync + 'static,
) -> ShutdownReason {
    let has_unfinished_execution = Arc::new(has_unfinished_execution);
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let home_watcher = loopflow_execution::store::HomeRemovalWatcher::new(&home)
        .ok()
        .and_then(|watcher| {
            tokio::io::unix::AsyncFd::with_interest(watcher, tokio::io::Interest::READABLE).ok()
        });
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let home_watcher: Option<()> = None;

    // When the server last had nothing to serve. Store writes alone are not
    // work: the owner poll records its own checks every 30 s.
    let mut idle: Option<SystemTime> = None;
    let mut store_busy = false;

    loop {
        if loopflow_execution::store::home_removed(&home, initial_identity) {
            return ShutdownReason::HomeRemoved;
        }

        let has_clients = slots.available_permits() < MAX_CONNECTIONS;
        let has_terminals = terminals
            .as_deref()
            .is_some_and(Registry::has_active_terminals);
        let wait = if has_clients || has_terminals {
            idle = None;
            store_busy = false;
            // With the kernel watch active and client connect/disconnect notifying
            // `client_activity`, an active server with clients needs no timer at all.
            has_terminals.then_some(schedule.execution_check_every)
        } else {
            let now = SystemTime::now();
            let elapsed = idle
                .and_then(|since| now.duration_since(since).ok())
                .unwrap_or_default();
            // Query SQLite only on idle entry, while execution was busy, or at
            // the idle deadline — never on a periodic timer while truly idle.
            if idle.is_none() || store_busy || elapsed >= schedule.idle_timeout {
                let check = has_unfinished_execution.clone();
                let check_home = home.clone();
                store_busy = tokio::task::spawn_blocking(move || check(&check_home))
                    .await
                    .unwrap_or(false);
                if store_busy {
                    idle = None;
                    Some(schedule.execution_check_every)
                } else if idle.is_some() && elapsed >= schedule.idle_timeout {
                    return ShutdownReason::Idle;
                } else {
                    let since = *idle.get_or_insert(now);
                    Some(
                        schedule
                            .idle_timeout
                            .saturating_sub(now.duration_since(since).unwrap_or_default()),
                    )
                }
            } else {
                Some(schedule.idle_timeout.saturating_sub(elapsed))
            }
        };
        let wait = if home_watcher.is_some() {
            wait
        } else {
            Some(wait.map_or(schedule.check_every, |d| d.min(schedule.check_every)))
        };

        let wait_home = async {
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            if let Some(watcher) = &home_watcher {
                if let Ok(mut guard) = watcher.readable().await {
                    watcher.get_ref().drain();
                    guard.clear_ready();
                    return;
                }
            }
            std::future::pending::<()>().await;
        };
        let wait_timer = async {
            match wait {
                Some(duration) => tokio::time::sleep(duration).await,
                None => std::future::pending::<()>().await,
            }
        };
        tokio::select! {
            _ = wait_home => {}
            _ = client_activity.notified() => {}
            _ = wait_timer => {}
        }
    }
}

struct NotifyOnDrop(Arc<Notify>);

impl Drop for NotifyOnDrop {
    fn drop(&mut self) {
        self.0.notify_one();
    }
}

async fn local(
    listener: UnixListener,
    server: Arc<Server>,
    local_authority: LocalAuthority,
    client_activity: Arc<Notify>,
) -> Result<()> {
    loop {
        let (socket, _) = match listener.accept().await {
            Ok(accepted) => accepted,
            Err(error) => {
                tracing::warn!(%error, "Server accept failed; retrying");
                tokio::time::sleep(ACCEPT_RETRY).await;
                continue;
            }
        };
        // Unix admission is deliberately unavailable to remote proxies.
        let credentials = match socket.peer_cred() {
            Ok(credentials) => credentials,
            Err(error) => {
                // A caller can disappear between accept and credential lookup
                // (ENOTCONN on macOS). Only its connection has ended.
                tracing::debug!(%error, "Server caller disconnected before admission");
                continue;
            }
        };
        // SAFETY: geteuid has no preconditions.
        if credentials.uid() != unsafe { libc::geteuid() } {
            continue;
        }
        let server = server.clone();
        let local_authority = local_authority.clone();
        let activity = client_activity.clone();
        activity.notify_one();
        tokio::spawn(async move {
            let _notify = NotifyOnDrop(activity);
            if let Err(error) = connection(socket, &server, Some(local_authority)).await {
                tracing::warn!(instance = %server.instance, %error, "Server connection ended");
            }
        });
    }
}

/// Local connections may configure mobile access and mint loopback page URLs;
/// `local_authority` is absent on remote and loopback carriers.
async fn connection(
    mut socket: UnixStream,
    server: &Server,
    local_authority: Option<LocalAuthority>,
) -> Result<()> {
    loopflow_storage::instrumentation::enable_request_tracing();
    let first = tokio::time::timeout(FIRST_MESSAGE, socket.read_u8())
        .await
        .context("no message within five seconds")??;
    // A revision-1 request begins with its four-byte length; JSON begins with
    // `{`. Delete this branch with revision 1.
    if first < 0x20 {
        return refuse_revision_one(socket, &server.instance).await;
    }
    // A ticketed connection may carry one bulk message; the control limit is
    // enforced per message in `session`.
    let mut lines = Framed::new(socket, LinesCodec::new_with_max_length(MAX_BULK));
    lines.read_buffer_mut().extend_from_slice(&[first]);
    match welcome(&mut lines, server).await? {
        Greeting::Ended => {
            let mut socket = lines.into_inner();
            let _ = socket.shutdown().await;
            drain(&mut socket).await;
            Ok(())
        }
        Greeting::Session(listed, queue) => {
            session(
                &mut lines,
                &listed,
                local_authority,
                Admission::Local,
                queue,
            )
            .await
        }
        Greeting::Ticket(ticket) => {
            match ticketed(&mut lines, &ticket, &Admission::Local, &server.tickets).await? {
                None => Ok(()),
                Some(destination) => bridge(lines, destination).await,
            }
        }
    }
}

/// What a connection's first message made it.
pub(super) enum Greeting<'a> {
    /// `welcome` was sent; the session follows for this listed client.
    Session(Listed<'a>, mpsc::Receiver<super::outbox::Frame>),
    /// A ticket to redeem; `admitted` or an error follows.
    Ticket(String),
    /// The connection's last message was sent.
    Ended,
}

/// Answer a connection's first message: `welcome` and the session's client row,
/// a ticket to redeem, or the last message after a `status` probe or a refusal.
pub(super) async fn welcome<'a, C: Carrier>(
    carrier: &mut C,
    server: &'a Server,
) -> Result<Greeting<'a>> {
    let first = tokio::time::timeout(FIRST_MESSAGE, carrier.next())
        .await
        .context("no message within five seconds")?
        .context("closed before its first message")?
        .map_err(Into::into)?;
    let hello = match serde_json::from_str::<ClientMessage>(&first) {
        Ok(ClientMessage::Hello(hello)) => hello,
        Ok(ClientMessage::Attach { ticket }) => return Ok(Greeting::Ticket(ticket)),
        Ok(ClientMessage::Status) => {
            send(
                carrier,
                &ServerMessage::Status(Status {
                    revision: REVISION,
                    min_revision: MIN_REVISION,
                    instance: server.instance.to_string(),
                    executable_sha256: server.executable_sha256.clone(),
                    clients: connected(server),
                }),
            )
            .await?;
            return Ok(Greeting::Ended);
        }
        Ok(_) => {
            send(
                carrier,
                &error(None, ErrorCode::Invalid, "the first message must be hello"),
            )
            .await?;
            return Ok(Greeting::Ended);
        }
        Err(parse) => {
            send(carrier, &error(None, ErrorCode::Invalid, parse.to_string())).await?;
            return Ok(Greeting::Ended);
        }
    };
    let Some(revision) = negotiate(&hello) else {
        let side = if hello.min_revision > REVISION {
            "selected installation"
        } else {
            "client"
        };
        send(
            carrier,
            &ServerMessage::error(None, Error::new(
                ErrorCode::Incompatible,
                format!(
                    "Server speaks protocol revisions {MIN_REVISION}–{REVISION}; the client speaks {}–{}; update the {side}",
                    hello.min_revision, hello.revision
                ),
            )
            .with(serde_json::json!({
                "server": { "revision": REVISION, "min_revision": MIN_REVISION },
                "update": if hello.min_revision > REVISION { "server" } else { "client" },
            }))
            ),
        )
        .await?;
        return Ok(Greeting::Ended);
    };
    let Ok(permit) = server.slots.try_acquire() else {
        send(
            carrier,
            &ServerMessage::error(
                None,
                Error::new(
                    ErrorCode::Busy,
                    format!("Server has {MAX_CONNECTIONS} connections; retry shortly"),
                )
                .with(serde_json::json!({ "max_connections": MAX_CONNECTIONS })),
            ),
        )
        .await?;
        return Ok(Greeting::Ended);
    };
    let id = uuid::Uuid::new_v4().to_string();
    send(
        carrier,
        &ServerMessage::Welcome(Welcome {
            client_id: id.clone(),
            revision,
            server_revision: REVISION,
            min_revision: MIN_REVISION,
            instance: server.instance.to_string(),
            build: crate::build_info::BUILD_VERSION.to_owned(),
            executable_sha256: server.executable_sha256.clone(),
            machine: server.identity.current(),
            limits: Limits {
                max_message: MAX_MESSAGE,
                max_connections: MAX_CONNECTIONS,
                max_open: MAX_OPEN,
                max_retained_bytes: MAX_RETAINED,
            },
        }),
    )
    .await?;
    let (outbox, queue) = Outbox::new();
    let listed = Listed::new(server, id, hello.client, permit, outbox);
    tracing::debug!(instance = %server.instance, client = %listed.id, revision, "Server connection welcomed");
    Ok(Greeting::Session(listed, queue))
}

/// The newest revision both sides speak.
fn negotiate(hello: &Hello) -> Option<u32> {
    let revision = REVISION.min(hello.revision);
    (revision >= MIN_REVISION && revision >= hello.min_revision).then_some(revision)
}

/// A revision-1 client sent a four-byte length. Answer in its framing, with the
/// incarnation its readiness check reports, so installation replaces it.
/// Delete with revision 1.
async fn refuse_revision_one(mut socket: UnixStream, instance: &str) -> Result<()> {
    let body = serde_json::to_vec(&serde_json::json!({
        "id": "",
        "instance": instance,
        "result": {
            "kind": "error",
            "code": "incompatible",
            "message": format!("Server protocol revision {REVISION} required; update the client or service"),
        },
    }))?;
    tokio::time::timeout(SEND, async {
        socket.write_u32(body.len() as u32).await?;
        socket.write_all(&body).await?;
        socket.shutdown().await
    })
    .await??;
    drain(&mut socket).await;
    Ok(())
}

/// A request's task and, for a subscription, where its checkpoints go.
struct Inflight {
    task: AbortHandle,
    checkpoints: Option<Member>,
}

/// What a request or subscription asks the session to start.
enum Start {
    Request(Operation, Option<Vec<String>>, Option<String>),
    Subscribe(Read, Option<Vec<String>>, Option<String>),
}

impl Start {
    /// A request for a Session's held terminal, which runs wherever it arrives.
    fn names_a_terminal(&self) -> bool {
        matches!(
            self,
            Self::Request(
                Operation::Server(
                    ServerOperation::SessionAttach { .. } | ServerOperation::SessionContinue { .. }
                ),
                None,
                _
            )
        )
    }
}

/// Where a connection's operations run.
#[derive(Debug, Clone)]
enum Origin {
    /// A client on this Machine: a write for Work another Machine runs is
    /// sent there.
    Local(Arc<PeerPool>),
    /// Another Machine's `lf`: every operation runs here and is never sent
    /// on, in this Machine's checkout of the sender's repository.
    Machine(Box<Sender>),
}

/// Run a peer's read in this Machine's checkout of the sender's repository.
pub(super) fn place_peer_read(mut read: Read, repository: &RepositoryId) -> Result<Read, Error> {
    if let Some(issue) = read.workspace_task_mut() {
        *issue = crate::lf::commands::work_route::peer_task_id(repository, issue)
            .map_err(unavailable)?;
    }
    if let Some(directory) = read.directory_mut() {
        *directory = crate::lf::commands::work_route::repository_path(repository)
            .map_err(|error| Error::new(ErrorCode::NotFound, format!("{error:#}")))?;
    }
    Ok(read)
}

/// Requests until the client closes. Terminal bytes and messages over the
/// control limit never travel here: `session.attach` and `request.upload`
/// answer with tickets for connections of their own.
pub(super) async fn session<C: Carrier>(
    lines: &mut C,
    listed: &Listed<'_>,
    local_authority: Option<LocalAuthority>,
    admission: Admission,
    mut queue: mpsc::Receiver<super::outbox::Frame>,
) -> Result<()> {
    let Server {
        instance,
        tickets,
        terminals,
        subscriptions,
        ..
    } = listed.server;
    let outgoing = listed.outbox.clone();
    let open = listed.open.clone();
    let writes = Arc::new(Semaphore::new(MAX_WRITES));
    let mut event_seq = 0u64;
    // Requests that arrived on a ticketed connection join this session's.
    let (uploads, mut uploaded) = mpsc::channel::<(ClientMessage, Arc<Reservation>)>(QUEUE);
    // Dropping the set aborts every answer still pending; admitted blocking
    // work finishes on its worker. IDs stay reserved until final delivery.
    let mut tasks: JoinSet<()> = JoinSet::new();
    let mut inflight: HashMap<String, Inflight> = HashMap::new();
    loop {
        let (message, mut uploaded_reservation) = tokio::select! {
            incoming = lines.next() => {
                let Some(line) = incoming else { return Ok(()) };
                let line = line.map_err(Into::into)?;
                if line.len() > MAX_MESSAGE {
                    // A null-id error is the connection's last message.
                    send(lines, &ServerMessage::error(None, Error::new(ErrorCode::Invalid, format!(
                        "message exceeds {MAX_MESSAGE} bytes; request an upload ticket for it"
                    )).with(serde_json::json!({ "max_message": MAX_MESSAGE })))).await?;
                    return Ok(());
                }
                match serde_json::from_str::<ClientMessage>(&line) {
                    Ok(message) => (message, None),
                    Err(parse) => match refused_operation(&line) {
                        // A well-formed request this build cannot run fails alone,
                        // so a newer client keeps its other requests and subscriptions.
                        Some((id, refusal)) => {
                            send(lines, &ServerMessage::error(Some(id), refusal)).await?;
                            continue;
                        }
                        None => {
                            // A null-id error is the connection's last message.
                            send(lines, &error(None, ErrorCode::Invalid, parse.to_string())).await?;
                            return Ok(());
                        }
                    },
                }
            }
            Some((message, reservation)) = uploaded.recv() => (message, Some(reservation)),
            Some(frame) = queue.recv() => {
                let Some(entry) = inflight.get(&frame.id).filter(|entry| Some(entry.task.id()) == frame.task) else { continue; };
                let complete = frame.complete || (frame.response && entry.checkpoints.is_none());
                let line = frame.payload.into_line(&mut event_seq)?;
                deliver_or_spill(lines, &frame.id, line, &admission, tickets, frame.reservation).await?;
                let _ = frame.delivered.send(());
                if complete { inflight.remove(&frame.id); }
                continue;
            },
            Some(finished) = tasks.join_next() => {
                if let Err(join) = finished {
                    if !join.is_cancelled() {
                        tracing::warn!(%instance, %join, "Server request task failed");
                    }
                }
                continue;
            }
        };
        let (id, start, sender) = match message {
            ClientMessage::Request {
                id,
                operation,
                select,
                sender,
                request_id,
            } => (id, Start::Request(operation, select, request_id), sender),
            ClientMessage::Subscribe {
                id,
                operation,
                select,
                resume,
                sender,
            } => (id, Start::Subscribe(operation, select, resume), sender),
            ClientMessage::Checkpoint { id, checkpoint } => {
                match inflight
                    .get(&id)
                    .and_then(|entry| entry.checkpoints.as_ref())
                {
                    Some(checkpoints) => {
                        checkpoints.checkpoint(checkpoint);
                    }
                    None => {
                        send(
                            lines,
                            &ServerMessage::error(
                                Some(id.clone()),
                                Error::new(ErrorCode::NotFound, "no live subscription has this ID")
                                    .with(serde_json::json!({ "id": id })),
                            ),
                        )
                        .await?
                    }
                }
                continue;
            }
            ClientMessage::Cancel { id } => {
                // An answered request has nothing left to forget.
                if let Some(entry) = inflight.remove(&id) {
                    entry.task.abort();
                }
                continue;
            }
            ClientMessage::Hello(_) | ClientMessage::Status | ClientMessage::Attach { .. } => {
                send(
                    lines,
                    &error(None, ErrorCode::Invalid, "hello was already exchanged"),
                )
                .await?;
                return Ok(());
            }
        };
        listed.requested();
        if id.is_empty() || id.len() > 128 {
            send(
                lines,
                &error(
                    Some(id),
                    ErrorCode::Invalid,
                    "request ID must contain 1–128 bytes",
                ),
            )
            .await?;
            continue;
        }
        let origin = match (listed.machine, sender) {
            (true, Some(sender)) => Some(Origin::Machine(Box::new(sender))),
            // A held terminal is named by its Session; it needs no repository.
            (true, None) if start.names_a_terminal() => None,
            (true, None) => {
                send(
                    lines,
                    &error(
                        Some(id),
                        ErrorCode::Invalid,
                        "another Machine's request must carry its sender",
                    ),
                )
                .await?;
                continue;
            }
            (false, _) => Some(Origin::Local(listed.server.peers.clone())),
        };
        // Where a local client's terminal request is sent on; never a peer's.
        let peers = match &origin {
            Some(Origin::Local(peers)) => Some(peers.clone()),
            _ => None,
        };
        if inflight.contains_key(&id) {
            send(
                lines,
                &ServerMessage::error(
                    Some(id.clone()),
                    Error::new(ErrorCode::Conflict, "request ID is still unanswered")
                        .with(serde_json::json!({ "id": id })),
                ),
            )
            .await?;
            continue;
        }
        if inflight.len() >= MAX_OPEN {
            send(lines, &busy(&id, "open", MAX_OPEN)).await?;
            continue;
        }
        let Ok(slot) = open.clone().try_acquire_owned() else {
            send(lines, &busy(&id, "open", MAX_OPEN)).await?;
            continue;
        };
        let entry = match start {
            Start::Request(ref operation, Some(_), _)
                if !matches!(operation, Operation::Read(_)) =>
            {
                send(
                    lines,
                    &error(Some(id), ErrorCode::Invalid, "select applies to reads"),
                )
                .await?;
                continue;
            }
            Start::Request(
                Operation::Server(ServerOperation::SessionStart {
                    session,
                    request,
                    argv,
                    cwd,
                    env,
                    rows,
                    cols,
                    placement,
                }),
                None,
                _,
            ) => {
                let start = TerminalStart {
                    session,
                    request,
                    launch: Launch {
                        argv,
                        cwd,
                        env,
                        placement,
                    },
                    rows,
                    cols,
                };
                let (request_id, outgoing, terminals, uploaded_reservation) = (
                    id.clone(),
                    outgoing.clone(),
                    terminals.clone(),
                    uploaded_reservation.take(),
                );
                let task = tasks.spawn(async move {
                    let Some(reservation) =
                        reserve_answer(&outgoing, uploaded_reservation, (slot, None)).await
                    else {
                        return;
                    };
                    let message = start_held(request_id, terminals, Ok(start)).await;
                    let _ = outgoing.deliver(message, reservation).await;
                });
                Inflight {
                    task,
                    checkpoints: None,
                }
            }
            Start::Request(
                Operation::Server(ServerOperation::SessionContinue {
                    session,
                    request,
                    rows,
                    cols,
                    task,
                    machine,
                    agent,
                }),
                None,
                _,
            ) => {
                let (request_id, outgoing, terminals, uploaded_reservation) = (
                    id.clone(),
                    outgoing.clone(),
                    terminals.clone(),
                    uploaded_reservation.take(),
                );
                let task = tasks.spawn(async move {
                    let Some(reservation) =
                        reserve_answer(&outgoing, uploaded_reservation, (slot, None)).await
                    else {
                        return;
                    };
                    let message = match terminal_machine(peers.is_some(), &session, task, machine)
                        .await
                    {
                        Err(refusal) => ServerMessage::error(Some(request_id), refusal),
                        Ok(Some(machine)) => {
                            let peers = peers.expect("only a local client's request is sent on");
                            let operation = ServerOperation::SessionContinue {
                                session,
                                request: request.clone(),
                                rows,
                                cols,
                                task: None,
                                machine: None,
                                agent,
                            };
                            // Repeating `request` starts nothing, so a lost pipe retries once.
                            answered(
                                request_id,
                                ask_there(peers, machine, None, operation, Some(request)).await,
                            )
                        }
                        Ok(None) => {
                            let start = tokio::task::spawn_blocking(move || {
                                continuing(session, request, rows, cols, agent)
                            })
                            .await
                            .map_err(unavailable)
                            .and_then(|start| start);
                            start_held(request_id, terminals, start).await
                        }
                    };
                    let _ = outgoing.deliver(message, reservation).await;
                });
                Inflight {
                    task,
                    checkpoints: None,
                }
            }
            Start::Request(
                Operation::Server(ServerOperation::SessionAttach {
                    session,
                    terminal_id,
                    task,
                    machine,
                }),
                None,
                _,
            ) => {
                let (request_id, outgoing, terminals, tickets, admission, uploaded_reservation) = (
                    id.clone(),
                    outgoing.clone(),
                    terminals.clone(),
                    tickets.clone(),
                    admission.clone(),
                    uploaded_reservation.take(),
                );
                let task = tasks.spawn(async move {
                    let Some(reservation) =
                        reserve_answer(&outgoing, uploaded_reservation, (slot, None)).await
                    else {
                        return;
                    };
                    let message = match terminal_machine(peers.is_some(), &session, task, machine)
                        .await
                    {
                        Err(refusal) => ServerMessage::error(Some(request_id), refusal),
                        Ok(Some(machine)) => {
                            let peers = peers.expect("only a local client's request is sent on");
                            let operation = ServerOperation::SessionAttach {
                                session,
                                terminal_id,
                                task: None,
                                machine: None,
                            };
                            attach_there(
                                request_id, peers, machine, None, operation, &tickets, &admission,
                            )
                            .await
                        }
                        Ok(None) => {
                            let held = terminals.as_ref().and_then(|terminals| {
                                terminals.session_terminal_for(&session, terminal_id.as_ref())
                            });
                            // A terminal whose holder has not answered this server yet.
                            let pending = terminals.as_ref().and_then(|terminals| {
                                terminals.pending_terminal(&session, terminal_id.as_ref())
                            });
                            match (terminal_id, held, pending) {
                                (wanted, Some(held), _)
                                    if wanted.as_ref().is_none_or(|wanted| *wanted == held) =>
                                {
                                    let ticket = tickets
                                        .issue(admission.clone(), Purpose::Terminal(held.clone()));
                                    response(
                                        request_id,
                                        serde_json::to_value(SessionAttached {
                                            ticket,
                                            terminal_id: held,
                                            expires_in_ms: TICKET_LIFETIME.as_millis() as u64,
                                        })
                                        .expect("a ticket serializes"),
                                    )
                                }
                                // Nothing ended; asking again later attaches.
                                (_, _, Some(pending)) => ServerMessage::error(
                                    Some(request_id),
                                    loopflow_execution::transport::registry::waiting(&pending),
                                ),
                                (None, None, None) => ServerMessage::error(
                                    Some(request_id),
                                    Error::new(
                                        ErrorCode::NotFound,
                                        format!(
                                            "Session {} has no running terminal; nothing was started",
                                            session.as_str()
                                        ),
                                    )
                                    .with(serde_json::json!({ "session": session })),
                                ),
                                (wanted, current, None) => ServerMessage::error(
                                    Some(request_id),
                                    Error::new(
                                        ErrorCode::NotFound,
                                        "terminal has ended; nothing was started and no input replayed",
                                    )
                                    .with(serde_json::json!({
                                        "terminal_id": wanted,
                                        "current_terminal_id": current
                                    })),
                                ),
                            }
                        }
                    };
                    let _ = outgoing.deliver(message, reservation).await;
                });
                Inflight {
                    task,
                    checkpoints: None,
                }
            }
            Start::Request(
                Operation::Server(
                    shell @ (ServerOperation::TaskShellStart { .. }
                    | ServerOperation::TaskShellAttach { .. }
                    | ServerOperation::TaskShellClose { .. }),
                ),
                None,
                _,
            ) => {
                let origin = origin.expect("a Task shell request carries its sender");
                let (request_id, outgoing, terminals, tickets, admission, uploaded_reservation) = (
                    id.clone(),
                    outgoing.clone(),
                    terminals.clone(),
                    tickets.clone(),
                    admission.clone(),
                    uploaded_reservation.take(),
                );
                let task = tasks.spawn(async move {
                    let Some(reservation) =
                        reserve_answer(&outgoing, uploaded_reservation, (slot, None)).await
                    else {
                        return;
                    };
                    let message =
                        task_shell(request_id, shell, origin, terminals, &tickets, &admission)
                            .await;
                    let _ = outgoing.deliver(message, reservation).await;
                });
                Inflight {
                    task,
                    checkpoints: None,
                }
            }
            Start::Request(
                Operation::Server(ServerOperation::RequestUpload { bytes }),
                None,
                _,
            ) => {
                if bytes > MAX_BULK {
                    send(
                        lines,
                        &ServerMessage::error(
                            Some(id),
                            Error::new(
                                ErrorCode::Invalid,
                                format!("an uploaded request carries at most {MAX_BULK} bytes"),
                            )
                            .with(serde_json::json!({ "max_bulk": MAX_BULK })),
                        ),
                    )
                    .await?;
                    continue;
                }
                let Some(reservation) = outgoing.reserve() else {
                    send(lines, &busy(&id, "retained_bytes", MAX_RETAINED)).await?;
                    continue;
                };
                let ticket = tickets.issue(
                    admission.clone(),
                    Purpose::Upload {
                        requests: uploads.clone(),
                        bytes,
                        reservation,
                    },
                );
                send(lines, &ticket_response(id, ticket)).await?;
                continue;
            }
            Start::Subscribe(query, select, resume) => {
                let peer = match origin.expect("only terminal requests run without an origin") {
                    Origin::Machine(sender) => Some(sender.repository),
                    Origin::Local(_) => None,
                };
                let scope = serde_json::to_vec(&(instance.as_ref(), &peer, &query, &select))?;
                let (member, delivery) = match subscriptions.join(&id, query, select, peer) {
                    Ok(joined) => joined,
                    Err(failure) => {
                        send(lines, &ServerMessage::error(Some(id), unavailable(failure))).await?;
                        continue;
                    }
                };
                let (delivery_id, output) = (id.clone(), outgoing.clone());
                let task = tasks.spawn(async move {
                    let _slot = slot;
                    delivery.run(delivery_id, output, scope, resume).await;
                });
                Inflight {
                    task,
                    checkpoints: Some(member),
                }
            }
            Start::Request(operation, select, named) => {
                let origin = origin.expect("only terminal requests run without an origin");
                let write = if operation.is_write() {
                    let Ok(write) = writes.clone().try_acquire_owned() else {
                        send(lines, &busy(&id, "writes", MAX_WRITES)).await?;
                        continue;
                    };
                    Some(write)
                } else {
                    None
                };
                let (request_id, instance, outgoing, local_authority) = (
                    id.clone(),
                    instance.clone(),
                    outgoing.clone(),
                    local_authority.clone(),
                );
                let uploaded_reservation = uploaded_reservation.take();
                let terminals = terminals.clone();
                let task = tasks.spawn(async move {
                    let Some(reservation) =
                        reserve_answer(&outgoing, uploaded_reservation, (slot, write)).await
                    else {
                        return;
                    };
                    request(
                        request_id,
                        operation,
                        origin,
                        select,
                        named,
                        instance,
                        outgoing,
                        reservation,
                        local_authority,
                        terminals,
                    )
                    .await;
                });
                Inflight {
                    task,
                    checkpoints: None,
                }
            }
        };
        inflight.insert(id, entry);
    }
}

/// Keep admission bounded while waiting for producer headroom. Cancellation
/// before capacity is available performs no work.
async fn reserve_answer(
    outgoing: &Outbox,
    uploaded: Option<Arc<Reservation>>,
    slots: (
        tokio::sync::OwnedSemaphorePermit,
        Option<tokio::sync::OwnedSemaphorePermit>,
    ),
) -> Option<Arc<Reservation>> {
    let reservation = match uploaded {
        Some(reservation) => reservation,
        None => outgoing.wait().await.ok()?,
    };
    reservation.hold(slots);
    Some(reservation)
}

/// Start a held terminal and answer `{terminal_id}`. Starting a holder can
/// take seconds; nothing else on this connection waits on it.
async fn start_held(
    id: String,
    terminals: Option<Arc<Registry>>,
    start: Result<TerminalStart, Error>,
) -> ServerMessage {
    let Some(terminals) = terminals else {
        return ServerMessage::error(Some(id), no_held_terminals());
    };
    let start = match start {
        Ok(start) => start,
        Err(refusal) => return ServerMessage::error(Some(id), refusal),
    };
    match tokio::task::spawn_blocking(move || terminals.start(start)).await {
        Ok(Ok(terminal_id)) => ServerMessage::Response {
            id,
            trace_id: loopflow_model::id::TraceId::default(),
            result: serde_json::to_value(SessionStarted { terminal_id })
                .expect("a terminal ID serializes"),
            revisions: None,
        },
        // The child may be running: the caller repeats the same request to
        // learn which.
        Ok(Err(failure)) => ServerMessage::error(
            Some(id),
            Error::new(ErrorCode::OutcomeUnknown, format!("{failure:#}")),
        ),
        Err(join) => ServerMessage::error(
            Some(id),
            Error::new(ErrorCode::OutcomeUnknown, join.to_string()),
        ),
    }
}

/// What `session.continue` starts: `lf session resume` of exactly this
/// Session, from its directory or its repository's main checkout, with this
/// server's environment and its own `LF_HOME` and `LF_BIN`.
pub(super) fn continuing(
    session: loopflow_model::id::LfSessionId,
    request: String,
    rows: u16,
    cols: u16,
    agent: Option<String>,
) -> Result<TerminalStart, Error> {
    let launch = resume_launch(&session, agent, None)?;
    Ok(TerminalStart {
        session: Some(session),
        request,
        launch,
        rows,
        cols,
    })
}

/// Only server-initiated recovery forwards its request ID to the child.
/// The resume uses it to count automatic starts separately from a person's.
pub(super) fn recovery_launch(
    session: &loopflow_model::id::LfSessionId,
    request: &str,
) -> anyhow::Result<Launch> {
    resume_launch(session, None, Some(request))
        .map_err(|error| anyhow::anyhow!("{}", error.message))
}

fn resume_launch(
    session: &loopflow_model::id::LfSessionId,
    agent: Option<String>,
    recovery_request: Option<&str>,
) -> Result<Launch, Error> {
    let registry = loopflow_execution::store::read_existing_registry()
        .map_err(unavailable)?
        .ok_or_else(|| {
            Error::new(ErrorCode::Unavailable, "Machine registry is unavailable")
                .with(serde_json::json!({ "resource": "machine_registry" }))
        })?;
    let record = registry
        .sqlite
        .session(session.as_str())
        .map_err(unavailable)?
        .ok_or_else(|| {
            Error::new(ErrorCode::NotFound, "Session is unavailable")
                .with(serde_json::json!({ "session": session }))
        })?;
    if let Some(reason) =
        loopflow_execution::ops::human_session::run_refusal(&registry.sqlite, &record)
            .map_err(unavailable)?
    {
        return Err(Error::new(ErrorCode::Conflict, reason));
    }
    let cwd = if record.cwd.is_dir() {
        record.cwd
    } else {
        // The exact Session's resume can only relocate it after the holder
        // starts lf in a directory that still exists.
        loopflow_execution::ops::human_session::primary::replacement_directory(
            &registry.sqlite,
            &record,
        )
        .map_err(unavailable)?
        .unwrap_or(record.cwd)
    };
    let (lf_bin, env) = held_env()?;
    let mut argv = vec![lf_bin.to_string_lossy().into_owned()];
    if let Some(agent) = agent {
        argv.extend(["--agent".into(), agent]);
    }
    argv.extend(["session".into(), "resume".into()]);
    if let Some(request) = recovery_request {
        argv.extend(["--request-id".into(), request.into()]);
    }
    argv.extend(["--".into(), session.to_string()]);
    Ok(Launch {
        argv,
        cwd,
        env,
        placement: None,
    })
}

/// A held child's environment: this server's, with its own `LF_HOME` and
/// `LF_BIN`, and that `lf`. The child, not the service's launcher, owns what
/// it starts.
fn held_env() -> Result<(std::path::PathBuf, Vec<(String, String)>), Error> {
    let context = loopflow_execution::os_process::execution_context().map_err(unavailable)?;
    let mut env: Vec<(String, String)> = std::env::vars()
        .filter(|(name, _)| !name.starts_with("LF_"))
        .collect();
    env.push((
        "LF_HOME".into(),
        context.lf_home.to_string_lossy().into_owned(),
    ));
    env.push((
        "LF_BIN".into(),
        context.lf_bin.to_string_lossy().into_owned(),
    ));
    Ok((context.lf_bin, env))
}

/// The Task a shell request names. Another Machine's request names it as
/// that repository knows it here.
fn shell_issue(shell: &mut ServerOperation) -> &mut String {
    match shell {
        ServerOperation::TaskShellStart { issue, .. }
        | ServerOperation::TaskShellAttach { issue, .. }
        | ServerOperation::TaskShellClose { issue, .. } => issue,
        _ => unreachable!("only Task shell requests name a shell"),
    }
}

/// A Task shell request, here or on the Machine that runs the Task.
async fn task_shell(
    id: String,
    mut shell: ServerOperation,
    origin: Origin,
    terminals: Option<Arc<Registry>>,
    tickets: &Tickets,
    admission: &Admission,
) -> ServerMessage {
    let issue = shell_issue(&mut shell).clone();
    let started_on = match &mut shell {
        ServerOperation::TaskShellClose { machine, .. } => machine.take(),
        _ => None,
    };
    let placing = origin.clone();
    let placed = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
        use loopflow_execution::machine::task::{remote_task, task_on};
        Ok(match placing {
            Origin::Machine(sender) => (
                crate::lf::commands::work_route::peer_task_id(&sender.repository, &issue)?,
                None,
            ),
            Origin::Local(_) => {
                let route = match &started_on {
                    Some(machine) => task_on(&issue, machine)?,
                    None => remote_task(&issue, None)?,
                };
                match route {
                    Some(route) => {
                        let peer = crate::lf::commands::read::peer_of(&route)?;
                        (route.peer_selector, Some(peer))
                    }
                    None => (issue, None),
                }
            }
        })
    })
    .await
    .map_err(unavailable)
    .and_then(|placed| placed.map_err(unavailable));
    let (task, there) = match placed {
        Ok(placed) => placed,
        Err(refusal) => return ServerMessage::error(Some(id), refusal),
    };
    *shell_issue(&mut shell) = task;
    if let Some((machine, sender)) = there {
        let Origin::Local(peers) = origin else {
            unreachable!("only a local client's request is sent on")
        };
        if matches!(shell, ServerOperation::TaskShellAttach { .. }) {
            return attach_there(id, peers, machine, Some(sender), shell, tickets, admission).await;
        }
        // A start repeats by its `shell_id`, so a lost pipe retries once.
        let repeat = match &shell {
            ServerOperation::TaskShellStart { shell_id, .. } => Some(format!("shell-{shell_id}")),
            _ => None,
        };
        return answered(
            id,
            ask_there(peers, machine, Some(sender), shell, repeat).await,
        );
    }
    // What the shell here answered; an attach is answered with a ticket.
    enum Shell {
        Started(loopflow_model::id::TerminalId),
        Running(loopflow_model::id::TerminalId),
        Closed,
    }
    let answer = tokio::task::spawn_blocking(move || -> Result<Shell, Error> {
        use loopflow_execution::desktop::shells::served;
        Ok(match shell {
            ServerOperation::TaskShellStart {
                issue,
                shell_id,
                rows,
                cols,
                bootstrap,
                command,
            } => {
                let terminals = terminals.ok_or_else(no_held_terminals)?;
                let (_, env) = held_env()?;
                Shell::Started(served::start(
                    &terminals, &issue, &shell_id, rows, cols, &bootstrap, &command, env,
                )?)
            }
            ServerOperation::TaskShellAttach { shell_id, .. } => {
                Shell::Running(served::running(&shell_id)?)
            }
            ServerOperation::TaskShellClose { shell_id, .. } => {
                served::close(&shell_id)?;
                Shell::Closed
            }
            _ => unreachable!("only Task shell requests reach here"),
        })
    })
    .await
    .map_err(unavailable)
    .and_then(|answer| answer);
    let result = match answer {
        Ok(Shell::Started(terminal_id)) => serde_json::to_value(SessionStarted { terminal_id }),
        Ok(Shell::Running(terminal_id)) => serde_json::to_value(SessionAttached {
            ticket: tickets.issue(admission.clone(), Purpose::Terminal(terminal_id.clone())),
            terminal_id,
            expires_in_ms: TICKET_LIFETIME.as_millis() as u64,
        }),
        Ok(Shell::Closed) => Ok(serde_json::json!({})),
        Err(refusal) => return ServerMessage::error(Some(id), refusal),
    };
    response(id, result.expect("a shell answer serializes"))
}

fn no_held_terminals() -> Error {
    Error::new(
        ErrorCode::Unavailable,
        "this server hosts no held terminals; see logs/lf.log and restart it with lf server restart",
    )
    .with(serde_json::json!({ "resource": "held_terminals" }))
}

/// `{ticket}`: single use, bound to this connection's admission, expiring in
/// [`TICKET_LIFETIME`].
fn ticket_response(id: String, ticket: String) -> ServerMessage {
    ServerMessage::Response {
        id,
        trace_id: loopflow_model::id::TraceId::default(),
        result: serde_json::json!({ "ticket": ticket }),
        revisions: None,
    }
}

fn response(id: String, result: serde_json::Value) -> ServerMessage {
    ServerMessage::Response {
        id,
        trace_id: loopflow_model::id::TraceId::default(),
        result,
        revisions: None,
    }
}

fn answered(id: String, answer: Result<serde_json::Value, Error>) -> ServerMessage {
    match answer {
        Ok(result) => response(id, result),
        Err(refusal) => ServerMessage::error(Some(id), refusal),
    }
}

/// The remote terminal operation’s answer from `machine`.
async fn ask_there(
    peers: Arc<PeerPool>,
    machine: loopflow_model::durable::Machine,
    sender: Option<Sender>,
    operation: ServerOperation,
    request_id: Option<String>,
) -> Result<serde_json::Value, Error> {
    tokio::task::spawn_blocking(move || peers.terminal(&machine, sender, &operation, request_id))
        .await
        .map_err(unavailable)?
        .map(|answer| answer.result)
        .map_err(unavailable)
}

/// The other Machine that runs `session`'s terminal, for a local client: the
/// Task's owner when the client names one, else the Machine it names, else
/// where this Machine's records say the Session went. A peer's request runs here.
async fn terminal_machine(
    local: bool,
    session: &loopflow_model::id::LfSessionId,
    task: Option<String>,
    machine: Option<loopflow_model::durable::MachineId>,
) -> Result<Option<loopflow_model::durable::Machine>, Error> {
    if !local {
        return Ok(None);
    }
    let session = session.clone();
    tokio::task::spawn_blocking(move || {
        crate::lf::commands::work_route::terminal_machine(&session, task.as_deref(), machine)
    })
    .await
    .map_err(unavailable)?
    .map_err(unavailable)
}

/// Attach on `machine` and answer with a ticket here that bridges to it.
async fn attach_there(
    id: String,
    peers: Arc<PeerPool>,
    machine: loopflow_model::durable::Machine,
    sender: Option<Sender>,
    operation: ServerOperation,
    tickets: &Tickets,
    admission: &Admission,
) -> ServerMessage {
    let answer = ask_there(peers, machine.clone(), sender, operation, None)
        .await
        .and_then(|result| serde_json::from_value::<SessionAttached>(result).map_err(unavailable));
    let issued = match answer {
        Ok(issued) => issued,
        Err(refusal) => return ServerMessage::error(Some(id), refusal),
    };
    let ticket = tickets.issue(
        admission.clone(),
        Purpose::RemoteTerminal {
            machine,
            ticket: issued.ticket,
            terminal_id: issued.terminal_id.clone(),
        },
    );
    response(
        id,
        serde_json::to_value(SessionAttached {
            ticket,
            terminal_id: issued.terminal_id,
            expires_in_ms: issued.expires_in_ms,
        })
        .expect("a ticket serializes"),
    )
}

/// A ticketed connection's held terminal: here, or another Machine's through
/// `lf server connect` there. Dropping it ends the bridge and that SSH process.
pub(super) enum TerminalStream {
    Here(UnixStream),
    There {
        _ssh: tokio::process::Child,
        stream: tokio::io::Join<tokio::process::ChildStdout, tokio::process::ChildStdin>,
    },
}

/// Present `ticket` to `machine`'s server and wait for its bridge. Read one
/// byte at a time so no terminal byte stays in a buffer here.
async fn bridge_there(
    machine: &loopflow_model::durable::Machine,
    ticket: String,
) -> Result<Result<TerminalStream, Error>> {
    let mut ssh =
        tokio::process::Command::from(loopflow_execution::machine::ssh::Pipe::command(machine)?)
            .kill_on_drop(true)
            .spawn()
            .context("could not start ssh")?;
    let mut output = ssh.stdout.take().expect("piped SSH stdout");
    let mut input = ssh.stdin.take().expect("piped SSH stdin");
    let mut line = serde_json::to_vec(&ClientMessage::Attach { ticket })?;
    line.push(b'\n');
    let answer = tokio::time::timeout(loopflow_execution::machine::client::HANDSHAKE, async {
        input.write_all(&line).await?;
        let mut answer = Vec::new();
        loop {
            match output.read_u8().await? {
                b'\n' => return std::io::Result::Ok(answer),
                byte => answer.push(byte),
            }
        }
    })
    .await;
    let answer = match answer {
        Ok(Ok(answer)) => answer,
        Ok(Err(failure)) => return Ok(Err(unavailable_on(machine, anyhow::Error::from(failure)))),
        Err(_) => {
            return Ok(Err(unavailable_on(
                machine,
                anyhow::anyhow!("its server did not open the terminal bridge in time"),
            )))
        }
    };
    match serde_json::from_slice::<ServerMessage>(&answer)? {
        ServerMessage::Bridged { .. } => Ok(Ok(TerminalStream::There {
            _ssh: ssh,
            stream: tokio::io::join(output, input),
        })),
        ServerMessage::Error {
            code,
            message,
            data,
            ..
        } => Ok(Err(Error {
            code,
            message,
            data,
        })),
        other => anyhow::bail!("unexpected peer message before bridging: {other:?}"),
    }
}

fn unavailable_on(machine: &loopflow_model::durable::Machine, failure: anyhow::Error) -> Error {
    unavailable(loopflow_execution::machine::client::unavailable_on(
        machine, failure,
    ))
}

/// Redeem a ticketed connection's ticket. A terminal ticket returns the held
/// terminal to bridge to once `admitted` was sent; the other purposes complete here.
pub(super) async fn ticketed<C: Carrier>(
    carrier: &mut C,
    ticket: &str,
    admission: &Admission,
    tickets: &Tickets,
) -> Result<Option<TerminalStream>> {
    let Some(purpose) = tickets.redeem(ticket, admission) else {
        send(
            carrier,
            &ServerMessage::error(
                None,
                Error::new(
                    ErrorCode::NotFound,
                    "ticket is unknown, expired or was issued to another connection",
                )
                .with(serde_json::json!({ "ticket": ticket })),
            ),
        )
        .await?;
        return Ok(None);
    };
    match purpose {
        Purpose::Terminal(terminal) => {
            let mut destination =
                UnixStream::connect(loopflow_execution::transport::registry::entrance()?).await?;
            destination
                .write_all(&loopflow_execution::transport::registry::named(&terminal))
                .await?;
            // The entrance says whether the viewer protocol follows; a
            // terminal that ended or whose holder has not answered since the
            // ticket is refused by name.
            let mut answer = Vec::new();
            tokio::time::timeout(FIRST_MESSAGE, async {
                loop {
                    match destination.read_u8().await? {
                        b'\n' => return std::io::Result::Ok(()),
                        byte => answer.push(byte),
                    }
                }
            })
            .await
            .context("held terminal entrance did not answer")??;
            if let Some(refusal) =
                loopflow_execution::transport::registry::refusal(&answer, &terminal)?
            {
                send(carrier, &ServerMessage::error(None, refusal)).await?;
                return Ok(None);
            }
            send(
                carrier,
                &ServerMessage::Bridged {
                    terminal_id: terminal,
                },
            )
            .await?;
            Ok(Some(TerminalStream::Here(destination)))
        }
        Purpose::RemoteTerminal {
            machine,
            ticket,
            terminal_id,
        } => match bridge_there(&machine, ticket).await? {
            Ok(stream) => {
                send(carrier, &ServerMessage::Bridged { terminal_id }).await?;
                Ok(Some(stream))
            }
            Err(refusal) => {
                send(carrier, &ServerMessage::error(None, refusal)).await?;
                Ok(None)
            }
        },
        Purpose::Download {
            message,
            reservation,
        } => {
            send(carrier, &ServerMessage::Admitted).await?;
            tokio::time::timeout(BULK, carrier.send(message))
                .await
                .context("client did not take the bulk message in time")?
                .map_err(Into::into)?;
            drop(reservation);
            Ok(None)
        }
        Purpose::Upload {
            requests,
            bytes,
            reservation,
        } => {
            send(carrier, &ServerMessage::Admitted).await?;
            let line = tokio::time::timeout(BULK, carrier.next())
                .await
                .context("no uploaded request in time")?
                .context("closed before its uploaded request")?
                .map_err(Into::into)?;
            anyhow::ensure!(
                line.len() <= bytes,
                "uploaded request exceeds its reserved size"
            );
            match serde_json::from_str::<ClientMessage>(&line) {
                Ok(message @ ClientMessage::Request { .. }) => {
                    // The issuing session may have ended; its answer then has no reader.
                    let _ = requests.send((message, reservation)).await;
                }
                Ok(_) => {
                    send(
                        carrier,
                        &error(
                            None,
                            ErrorCode::Invalid,
                            "an upload connection carries one request",
                        ),
                    )
                    .await?;
                }
                Err(parse) => {
                    send(carrier, &error(None, ErrorCode::Invalid, parse.to_string())).await?
                }
            }
            Ok(None)
        }
    }
}

/// Large snapshots use a separate connection; keep their memory charged until delivered.
async fn deliver_or_spill<C: Carrier>(
    carrier: &mut C,
    id: &str,
    text: String,
    admission: &Admission,
    tickets: &Tickets,
    reservation: Arc<Reservation>,
) -> Result<()> {
    if text.len() <= MAX_MESSAGE {
        return send_line(carrier, text).await;
    }
    anyhow::ensure!(text.len() <= MAX_BULK, "answer exceeds max_bulk");
    let bytes = text.len();
    let ticket = tickets.issue(
        admission.clone(),
        Purpose::Download {
            message: text,
            reservation,
        },
    );
    send(
        carrier,
        &ServerMessage::Bulk {
            id: id.into(),
            ticket,
            bytes,
        },
    )
    .await
}

/// A `request` or `subscription` whose envelope parses but whose operation this
/// build does not accept: its id and why. An unknown kind is `invalid` with
/// `data.kind`; a known kind names the argument it refused.
fn refused_operation(line: &str) -> Option<(String, Error)> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    let kind_of = value.get("type")?.as_str()?;
    if !matches!(kind_of, "request" | "subscribe") {
        return None;
    }
    let id = value.get("id")?.as_str()?.to_owned();
    if id.is_empty() || id.len() > 128 {
        return None;
    }
    let operation = value.get("operation")?;
    let kind = operation.get("kind")?.as_str()?.to_owned();
    // A `subscription` reaches here for any kind that is not a read.
    if kind_of == "subscribe"
        && (serde_json::from_value::<crate::lf::commands::write::Write>(operation.clone()).is_ok()
            || serde_json::from_value::<ServerOperation>(operation.clone()).is_ok())
    {
        let refusal = Error::new(
            ErrorCode::Invalid,
            format!("`{kind}` is not a read, so it has no subscription; send it as a request"),
        );
        return Some((id, refusal.with(serde_json::json!({ "kind": kind }))));
    }
    let refusals = [
        serde_json::from_value::<crate::lf::commands::read::Read>(operation.clone()).err(),
        serde_json::from_value::<crate::lf::commands::write::Write>(operation.clone()).err(),
        serde_json::from_value::<ServerOperation>(operation.clone()).err(),
    ];
    let known = refusals
        .iter()
        .flatten()
        .find(|refusal| !refusal.to_string().starts_with("unknown variant"));
    let refusal = match known {
        Some(refusal) => Error::new(ErrorCode::Invalid, format!("{kind}: {refusal}")),
        None => Error::new(
            ErrorCode::Invalid,
            format!("this server has no operation `{kind}`; update the selected installation"),
        ),
    };
    Some((id, refusal.with(serde_json::json!({ "kind": kind }))))
}

/// Hand the connection to the owner protocol. Tokio uses bounded copy buffers;
/// closing either side releases the owner claim, and no service state can
/// restore it on another connection.
async fn bridge(lines: Lines, terminal: TerminalStream) -> Result<()> {
    match terminal {
        TerminalStream::Here(destination) => copy(lines, destination).await,
        TerminalStream::There { _ssh, stream } => copy(lines, stream).await,
    }
}

async fn copy(
    lines: Lines,
    mut destination: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
) -> Result<()> {
    let parts = lines.into_parts();
    let mut socket = parts.io;
    // Owner-protocol bytes the client pipelined behind its ticket.
    if !parts.read_buf.is_empty() {
        destination.write_all(&parts.read_buf).await?;
    }
    if let Err(error) = tokio::io::copy_bidirectional(&mut socket, &mut destination).await {
        // Once bridged, a JSON error would corrupt the owner stream: just close.
        tracing::debug!(%error, "Server owner bridge disconnected");
    }
    Ok(())
}

/// A read that failed without naming a code depends on something unavailable.
pub(super) fn unavailable(error: impl Into<anyhow::Error>) -> Error {
    Error::refused(&error.into(), ErrorCode::Unavailable)
}

#[allow(clippy::too_many_arguments)]
async fn request(
    id: String,
    operation: Operation,
    origin: Origin,
    select: Option<Vec<String>>,
    request_id: Option<String>,
    instance: Arc<str>,
    outgoing: Outbox,
    reservation: Arc<Reservation>,
    local_authority: Option<LocalAuthority>,
    terminals: Option<Arc<Registry>>,
) {
    #[cfg(test)]
    let completion = tests::take_request_completion(&id);
    let write = operation.is_write();
    let send_memory = matches!(&operation, Operation::Write(change) if change.changes_memory());
    let read_memory = matches!(
        &operation,
        Operation::Read(
            Read::MemoryList { .. } | Read::MemorySearch { .. } | Read::MemoryShow { .. }
        )
    );
    let mut operation = operation;
    // Local requests can prompt a plan exchange for their checkout.
    let planned = matches!(origin, Origin::Local(_))
        .then(|| operation.directory())
        .flatten();
    let started = Instant::now();
    let trace_id = loopflow_model::id::TraceId::default();
    let answer = match operation {
        Operation::Server(ServerOperation::SessionBoundary(boundary)) => {
            let local_terminals = local_authority.and(terminals);
            Answer::read(session_boundary(boundary, reservation.clone(), local_terminals).await)
        }
        operation => {
            operate(
                operation,
                origin,
                request_id,
                &id,
                &instance,
                &trace_id,
                reservation.clone(),
                local_authority,
                terminals,
            )
            .await
        }
    };
    tracing::debug!(request = %id, %instance, %trace_id, elapsed_ms = started.elapsed().as_millis(), ok = answer.result.is_ok(), "Server request ended");
    let message = match answer.result {
        Ok(result) => ServerMessage::Response {
            id: id.clone(),
            trace_id,
            result: match &select {
                Some(paths) => loopflow_execution::engine::select::select(&result, paths),
                None => result,
            },
            revisions: answer.revisions,
        },
        Err(refusal) => {
            tracing::warn!(request = %id, %instance, %trace_id, code = %refusal.code, error = %refusal.message, "Server request failed");
            ServerMessage::written_error(Some(id.clone()), refusal, answer.revisions)
        }
    };
    if let Some(directory) = planned {
        if read_memory {
            loopflow_execution::ops::plan_carriers::after_memory_read(&directory);
        } else if send_memory {
            if matches!(message, ServerMessage::Response { .. }) {
                loopflow_execution::ops::plan_carriers::after_memory_save(directory);
            }
        } else {
            loopflow_execution::ops::plan_carriers::after_command(directory);
        }
    }
    // A closed connection drops the answer; the effect stands.
    if let Err(failure) = outgoing.deliver(message, reservation).await {
        let _ = deliver(
            &outgoing,
            ServerMessage::error(
                Some(id.clone()),
                Error::new(
                    if write {
                        ErrorCode::OutcomeUnknown
                    } else {
                        ErrorCode::Busy
                    },
                    failure.to_string(),
                )
                .with(serde_json::json!({"limit":"retained_bytes"})),
            ),
        )
        .await;
    }
    #[cfg(test)]
    if let Some(completion) = completion {
        let _ = completion.await;
    }
}

fn measured_result(
    measured: bool,
    run: impl FnOnce() -> Result<serde_json::Value>,
) -> Result<serde_json::Value> {
    if !measured {
        return run();
    }
    let (result, work) = loopflow_storage::instrumentation::capture(run);
    result.map(|result| serde_json::json!({ "result": result, "work": work.receipt() }))
}

#[allow(clippy::too_many_arguments)]
async fn operate(
    operation: Operation,
    origin: Origin,
    request_id: Option<String>,
    id: &str,
    instance: &str,
    trace_id: &loopflow_model::id::TraceId,
    reservation: Arc<Reservation>,
    local_authority: Option<LocalAuthority>,
    terminals: Option<Arc<Registry>>,
) -> Answer {
    let measured = matches!(&operation, Operation::Measured(_));
    let remembered = request_id
        .clone()
        .filter(|_| operation.is_write())
        .map(|request_id| Remembered::new(request_id, &operation));
    let operation = match operation {
        Operation::Write(change)
        | Operation::Measured(super::wire::MeasuredOperation::Write { change }) => {
            let target = match telemetry(&change) {
                Ok(target) => target,
                Err(error) => return Answer::read(Err(unavailable(error))),
            };
            return effect(
                target,
                remembered,
                id,
                instance,
                trace_id,
                measured,
                move || {
                    let _held = reservation;
                    use loopflow_execution::engine::steer::SteerDeliveryContext;
                    let steering = SteerDeliveryContext::Server(terminals.as_deref());
                    Ok(serde_json::to_value(match origin {
                        Origin::Local(peers) => change
                            .run_with(steering, |machine, sender, write| {
                                peers.save(machine, sender, write, request_id)
                            })?,
                        Origin::Machine(sender) => change.run_here(&sender, steering)?,
                    })?)
                },
            )
            .await;
        }
        operation => operation,
    };
    Answer::read(
        served(
            operation,
            origin,
            measured,
            reservation,
            local_authority,
            terminals,
        )
        .await,
    )
}

/// A read or a server operation; writes answer through `effect`.
async fn served(
    operation: Operation,
    origin: Origin,
    measured: bool,
    reservation: Arc<Reservation>,
    local_authority: Option<LocalAuthority>,
    terminals: Option<Arc<Registry>>,
) -> Result<serde_json::Value, Error> {
    match operation {
        Operation::Server(ServerOperation::MobileStatus) => {
            let (reply, result) = tokio::sync::oneshot::channel();
            mobile_control(local_authority.map(|l| l.remote), Control::Status { reply }).await?;
            serde_json::to_value(result.await.map_err(unavailable)?).map_err(unavailable)
        }
        Operation::Server(ServerOperation::ServerDiagnostics) => {
            let diagnostics = super::wire::ServerDiagnostics {
                threads: loopflow_execution::process::OsProcess::current_thread_count(),
                store_opens: loopflow_storage::instrumentation::opened_connections(),
                spawns: loopflow_execution::observe::spawns(),
                held_facts: loopflow_execution::observe::current_held_facts(),
            };
            serde_json::to_value(diagnostics).map_err(unavailable)
        }
        Operation::Server(ServerOperation::MobileConfigure { configuration }) => {
            let (reply, result) = tokio::sync::oneshot::channel();
            mobile_control(
                local_authority.map(|l| l.remote),
                Control::Configure {
                    configuration,
                    reply,
                },
            )
            .await?;
            let configuration = result
                .await
                .map_err(unavailable)?
                .map_err(|message| Error::new(ErrorCode::Unavailable, message))?;
            Ok(serde_json::json!({ "configuration": configuration }))
        }
        Operation::Server(ServerOperation::PageUrl { path }) => {
            let Some(authority) = local_authority else {
                return Err(Error::new(
                    ErrorCode::Invalid,
                    "Page URLs are only minted on the Machine itself",
                ));
            };
            let url = authority
                .loopback
                .map_err(|error| Error::new(ErrorCode::Unavailable, error))?
                .url(&path)?;
            serde_json::to_value(super::wire::PageUrl { url }).map_err(unavailable)
        }

        Operation::Read(query)
        | Operation::Measured(super::wire::MeasuredOperation::Read { query }) => {
            // The blocking worker can outlive this request after a cancel or disconnect.
            let request = Arc::new(());
            let requester = Arc::downgrade(&request);
            tokio::task::spawn_blocking(move || {
                let _held = reservation;
                let query = match &origin {
                    Origin::Local(_) => query,
                    Origin::Machine(sender) => place_peer_read(query, &sender.repository)?,
                };
                measured_result(measured, || {
                    loopflow_execution::journal::request::isolate(|| {
                        loopflow_execution::observe::Cache::shared().read_once(|| match origin {
                            Origin::Local(peers) => query.read_with(
                                &|| requester.strong_count() == 0,
                                |machine, sender, read| peers.query(machine, sender, read),
                            ),
                            Origin::Machine(_) => {
                                query.read_here_until(&|| requester.strong_count() == 0)
                            }
                        })
                    })
                })
            })
            .await
            .map_err(unavailable)?
            .map_err(unavailable)
        }
        Operation::Server(
            ServerOperation::SessionAttach { .. }
            | ServerOperation::SessionStart { .. }
            | ServerOperation::SessionContinue { .. }
            | ServerOperation::TaskShellStart { .. }
            | ServerOperation::TaskShellAttach { .. }
            | ServerOperation::TaskShellClose { .. }
            | ServerOperation::RequestUpload { .. },
        ) => {
            unreachable!("the session dispatches terminals and uploads")
        }
        Operation::Server(ServerOperation::SessionBoundary(_)) => {
            unreachable!("request dispatches boundaries")
        }
        Operation::Server(ServerOperation::SteerDelivery { steer }) => {
            with_machine_store(reservation, move |store| {
                use loopflow_execution::engine::steer::SteerDeliveryContext;
                let context = SteerDeliveryContext::Server(terminals.as_deref());
                Ok(serde_json::to_value(context.read(store, &steer)?)?)
            })
            .await
        }
        Operation::Server(ServerOperation::SessionSteers {
            session,
            after,
            limit,
        }) => {
            with_machine_store(reservation, move |store| {
                use loopflow_execution::engine::steer::SteerDeliveryContext;
                let context = SteerDeliveryContext::Server(terminals.as_deref());
                Ok(serde_json::to_value(
                    context.page(store, &session, after, limit)?,
                )?)
            })
            .await
        }
        Operation::Server(ServerOperation::PlanApply {
            repository,
            records,
        }) => {
            with_machine_store(reservation, move |store| {
                Ok(serde_json::to_value(
                    loopflow_execution::ops::plan_hub::apply_here(store, &repository, &records)?,
                )?)
            })
            .await
        }
        Operation::Server(ServerOperation::PlanChanges { repository, since }) => {
            with_machine_store(reservation, move |store| {
                Ok(serde_json::to_value(
                    loopflow_execution::ops::plan_hub::changes_here(store, &repository, since)?,
                )?)
            })
            .await
        }
        Operation::Write(_) | Operation::Measured(super::wire::MeasuredOperation::Write { .. }) => {
            unreachable!("operate answers writes")
        }
    }
}

/// A write as request telemetry records it: setting values and authored text
/// stay out.
fn telemetry(change: &crate::lf::commands::write::Write) -> anyhow::Result<serde_json::Value> {
    use crate::lf::commands::write::Write;

    // Checked writes also carry previous values, and a move review includes
    // file patches. Record only the setting address for these operations.
    let address = match change {
        Write::ConfigEdit {
            destination, key, ..
        } => {
            Some(serde_json::json!({"kind": "config.edit", "destination": destination, "key": key}))
        }
        Write::ConfigPreview {
            destination, key, ..
        } => Some(
            serde_json::json!({"kind": "config.preview", "destination": destination, "key": key}),
        ),
        Write::ConfigPromote {
            destination,
            key,
            wave,
            ..
        } => Some(
            serde_json::json!({"kind": "config.promote", "destination": destination, "key": key, "wave": wave}),
        ),
        _ => None,
    };
    if let Some(address) = address {
        return Ok(address);
    }
    let mut target = serde_json::to_value(change)?;
    if let Some(fields) = target.as_object_mut() {
        for field in [
            "content",
            "request",
            "title",
            "notes",
            "plan",
            "layout",
            "slots",
            "expression",
            "value",
        ] {
            fields.remove(field);
        }
    }
    Ok(target)
}

/// Mobile setup belongs to the Machine's own user: the private socket only.
async fn mobile_control(
    remote_control: Option<mpsc::Sender<Control>>,
    request: Control,
) -> Result<(), Error> {
    let Some(control) = remote_control else {
        return Err(Error::new(
            ErrorCode::Invalid,
            "Mobile access is configured on the Machine itself",
        ));
    };
    control
        .send(request)
        .await
        .map_err(|_| Error::new(ErrorCode::Unavailable, "mobile listener is not running"))?;
    Ok(())
}

/// Read or write the Machine store without opening provider or planning clients.
async fn with_machine_store(
    reservation: Arc<Reservation>,
    answer: impl FnOnce(&loopflow_execution::store::sqlite::SqliteStore) -> Result<serde_json::Value>
        + Send
        + 'static,
) -> Result<serde_json::Value, Error> {
    tokio::task::spawn_blocking(move || {
        let _held = reservation;
        loopflow_execution::journal::request::isolate(|| {
            let path = loopflow_execution::store::default_db_path();
            anyhow::ensure!(path.exists(), "Machine registry is absent");
            answer(&loopflow_execution::store::open_sqlite(&path)?)
        })
    })
    .await
    .map_err(unavailable)?
    .map_err(unavailable)
}

/// Record a hook's boundary and answer its steers. A `stop`'s planning refresh
/// and pending move start before the answer and never delay it; a closed
/// connection does not cancel them.
async fn session_boundary(
    boundary: super::wire::SessionBoundary,
    reservation: Arc<Reservation>,
    terminals: Option<Arc<Registry>>,
) -> Result<serde_json::Value, Error> {
    let at_boundary = terminals.clone();
    let (answer, after) = tokio::task::spawn_blocking(move || {
        let _held = reservation;
        loopflow_execution::journal::request::isolate(|| {
            let path = loopflow_execution::store::default_db_path();
            anyhow::ensure!(path.exists(), "Machine registry is absent");
            let store = loopflow_execution::store::open_sqlite(&path)?;
            super::boundary::answer_with(&store, &boundary, at_boundary.as_deref())
        })
    })
    .await
    .map_err(unavailable)?
    .map_err(unavailable)?;
    if let Some(after) = after {
        tokio::task::spawn_blocking(move || {
            loopflow_execution::journal::request::isolate(|| {
                super::boundary::after(after, terminals)
            })
        });
    }
    serde_json::to_value(answer).map_err(unavailable)
}

/// Run a write on a request worker under `trace_id` and answer once it has
/// committed: planning sync and other work the write hands to
/// `journal::request::after_reply` starts after it returns. Once admitted,
/// disconnection releases the client; the effect finishes, and a repeat under
/// its request ID gets this answer. Diagnostics the shared functions print go
/// to the request's log.
async fn effect(
    target: serde_json::Value,
    remembered: Option<Remembered>,
    id: &str,
    instance: &str,
    trace_id: &loopflow_model::id::TraceId,
    measured: bool,
    run: impl FnOnce() -> Result<serde_json::Value> + Send + 'static,
) -> Answer {
    let (id, instance, trace_id) = (id.to_owned(), instance.to_owned(), trace_id.clone());
    tokio::task::spawn_blocking(move || {
        super::answers::write(remembered, || {
            let mut diagnostics = Vec::new();
            let result = measured_result(measured, || {
                loopflow_execution::journal::request::run(&trace_id, &target, || {
                    loopflow_execution::journal::request::answer_first(|| {
                        loopflow_execution::journal::request::diagnostics(&mut diagnostics, run)
                    })
                })
            });
            for line in String::from_utf8_lossy(&diagnostics).lines() {
                tracing::info!(request = %id, %trace_id, diagnostic = line, "Server command diagnostic");
            }
            tracing::info!(request = %id, %instance, %trace_id, ok = result.is_ok(), "Server command finished");
            result.map_err(|error| {
                match crate::lf::commands::desktop::DesktopError::refusal(&error) {
                    Some(code) => Error::new(code, format!("{error:#}")),
                    None => Error::written(&error),
                }
            })
        })
    })
    .await
    .unwrap_or_else(|join| Answer::read(Err(Error::outcome_unknown(&join.into()))))
}

fn busy(id: &str, limit: &str, max: usize) -> ServerMessage {
    ServerMessage::error(
        Some(id.into()),
        Error::new(ErrorCode::Busy, "server capacity reached; retry shortly")
            .with(serde_json::json!({ "limit": limit, "max": max })),
    )
}

/// A checkpoint identifies the selected reading in this server incarnation.
/// Recomputing it needs no retained payloads or disconnected subscriptions.
pub(super) fn reading_checkpoint(scope: &[u8], frame: &serde_json::Value) -> Result<String> {
    use sha2::{Digest, Sha256};
    let reading = loopflow_execution::read_stream::identity(
        frame["unavailable"].as_str(),
        frame.get("body"),
    )?;
    let mut hash = Sha256::new();
    hash.update(scope);
    hash.update(reading);
    Ok(format!("{:x}", hash.finalize()))
}

fn error(id: Option<String>, code: ErrorCode, message: impl Into<String>) -> ServerMessage {
    ServerMessage::error(id, Error::new(code, message))
}

fn line(message: &ServerMessage) -> String {
    // `serde_json` never emits a raw newline inside a message.
    serde_json::to_string(message).expect("server messages serialize")
}

pub(super) async fn deliver(outgoing: &Outbox, message: ServerMessage) -> Result<()> {
    outgoing.deliver(message, outgoing.wait().await?).await
}

async fn send<C: Carrier>(carrier: &mut C, message: &ServerMessage) -> Result<()> {
    let line = line(message);
    anyhow::ensure!(
        line.len() <= MAX_MESSAGE,
        "Server message exceeds {MAX_MESSAGE} bytes"
    );
    send_line(carrier, line).await
}

async fn send_line<C: Carrier>(carrier: &mut C, line: String) -> Result<()> {
    tokio::time::timeout(SEND, carrier.send(line))
        .await
        .context("client did not take a message within five seconds")?
        .map_err(Into::into)?;
    Ok(())
}

async fn drain(socket: &mut UnixStream) {
    let mut rest = [0; 4096];
    let _ = tokio::time::timeout(Duration::from_millis(250), async {
        while socket.read(&mut rest).await? > 0 {}
        std::io::Result::Ok(())
    })
    .await;
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{Arc, LazyLock, Mutex};
    use std::time::Duration;

    use super::{connection, deliver_or_spill, local, Server};
    use crate::lf::commands::read::Read;
    use crate::server::ticket::{Admission, Purpose};
    use crate::server::wire::MAX_CONNECTIONS;
    use crate::server::wire::{
        ClientIdentity, ClientMessage, Hello, Operation, ServerMessage, ServerOperation, MAX_BULK,
        MAX_MESSAGE, MIN_REVISION, REVISION,
    };
    use loopflow_execution::engine::ErrorCode;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    use tokio::net::{UnixListener, UnixStream};
    use tokio::sync::{mpsc, Semaphore};
    use tokio_util::codec::{Framed, LinesCodec};

    /// A subscription that needs no directory and reads an empty home.
    fn history() -> Read {
        Read::SessionHistory(crate::lf::commands::activity::HistoryWindow {
            since: "7d".into(),
            limit: 50,
            wave: None,
            project: None,
            task: None,
        })
    }

    // Hold a worker after it queues its response, before the JoinSet can reap it.
    static REQUEST_COMPLETIONS: LazyLock<
        Mutex<HashMap<String, tokio::sync::oneshot::Receiver<()>>>,
    > = LazyLock::new(|| Mutex::new(HashMap::new()));

    pub(super) fn take_request_completion(id: &str) -> Option<tokio::sync::oneshot::Receiver<()>> {
        REQUEST_COMPLETIONS.lock().unwrap().remove(id)
    }

    struct Client {
        reader: BufReader<tokio::net::unix::OwnedReadHalf>,
        writer: tokio::net::unix::OwnedWriteHalf,
        server: tokio::task::JoinHandle<anyhow::Result<()>>,
    }

    impl Client {
        /// A connection to a session with a private, uninitialized Machine.
        fn connect() -> Self {
            Self::connect_to(&Server::fixture())
        }

        fn connect_to(server: &Arc<Server>) -> Self {
            let (client, socket) = UnixStream::pair().unwrap();
            let server = server.clone();
            let server = tokio::spawn(async move { connection(socket, &server, None).await });
            let (read, writer) = client.into_split();
            Self {
                reader: BufReader::new(read),
                writer,
                server,
            }
        }

        async fn send(&mut self, message: &ClientMessage) {
            let mut line = serde_json::to_string(message).unwrap();
            line.push('\n');
            self.writer.write_all(line.as_bytes()).await.unwrap();
        }

        async fn hello(&mut self, revision: u32, min_revision: u32) -> ServerMessage {
            self.hello_as("test", revision, min_revision).await
        }

        async fn hello_as(
            &mut self,
            kind: &str,
            revision: u32,
            min_revision: u32,
        ) -> ServerMessage {
            self.send(&ClientMessage::Hello(Hello {
                revision,
                min_revision,
                client: ClientIdentity {
                    kind: kind.into(),
                    platform: "test".into(),
                    name: "fixture".into(),
                    version: "0".into(),
                },
            }))
            .await;
            self.receive().await.unwrap()
        }

        async fn receive(&mut self) -> Option<ServerMessage> {
            let mut line = String::new();
            let n = self.reader.read_line(&mut line).await.unwrap();
            (n > 0).then(|| serde_json::from_str(&line).unwrap())
        }

        async fn disconnect(self) {
            drop((self.writer, self.reader));
            self.server.await.unwrap().unwrap();
        }

        async fn ended(mut self) {
            assert!(self.receive().await.is_none(), "connection stayed open");
            self.server.await.unwrap().unwrap();
        }

        /// Present a ticket on a fresh connection and read `admitted`.
        async fn redeem(server: &Arc<Server>, ticket: &str) -> Self {
            let mut connection = Self::connect_to(server);
            connection
                .send(&ClientMessage::Attach {
                    ticket: ticket.into(),
                })
                .await;
            assert!(
                matches!(
                    connection.receive().await,
                    Some(ServerMessage::Admitted | ServerMessage::Bridged { .. })
                ),
                "ticket was not admitted"
            );
            connection
        }
    }

    async fn ticket_reply(client: &mut Client, id: &str) -> String {
        let ServerMessage::Response { id: of, result, .. } = client.receive().await.unwrap() else {
            panic!("expected a ticket for {id}")
        };
        assert_eq!(of, id);
        result["ticket"]
            .as_str()
            .expect("a ticket string")
            .to_owned()
    }

    fn catalog() -> Operation {
        Operation::Read(crate::lf::commands::read::Read::ConfigCatalog)
    }

    #[test]
    fn measured_read_returns_the_ordinary_result_and_a_request_work_receipt() {
        with_empty_home(async {
            let mut client = Client::connect();
            client.hello(REVISION, REVISION).await;
            client
                .send(&ClientMessage::Request {
                    id: "measured".into(),
                    operation: Operation::Measured(crate::server::wire::MeasuredOperation::Read {
                        query: Read::ConfigCatalog,
                    }),
                    select: None,
                    sender: None,
                    request_id: None,
                })
                .await;
            let ServerMessage::Response { result, .. } = client.receive().await.unwrap() else {
                panic!("expected a reading");
            };
            assert!(!result["result"].as_array().unwrap().is_empty());
            assert!(result["work"]["statements"].is_u64());
            assert!(result["work"]["rows"].is_u64());
        });
    }

    #[test]
    fn measured_write_executes_the_command_and_returns_its_receipt() {
        with_empty_home(async {
            let repo = loopflow_test_support::TestRepo::new();
            let mut client = Client::connect();
            client.hello(REVISION, REVISION).await;
            client
                .send(&ClientMessage::Request {
                    id: "measured-write".into(),
                    operation: Operation::Measured(crate::server::wire::MeasuredOperation::Write {
                        change: crate::lf::commands::write::Write::ConfigSet {
                            destination:
                                loopflow_execution::config::files::Destination::SharedRepository {
                                    repository: repo.path().to_owned(),
                                },
                            key: "agent".into(),
                            value: "codex".into(),
                        },
                    }),
                    select: None,
                    sender: None,
                    request_id: None,
                })
                .await;
            let ServerMessage::Response { result, .. } = client.receive().await.unwrap() else {
                panic!("expected the write result");
            };
            assert!(result["result"].is_object());
            assert!(result["work"]["id"].is_string());
            assert!(result["work"]["statements"].is_u64());
            assert!(std::fs::read_to_string(repo.path().join(".lf/config.yaml"))
                .unwrap()
                .contains("codex"));
        });
    }

    #[test]
    fn checked_config_requests_record_only_the_setting_address() {
        use crate::lf::commands::write::Write;
        use serde_json::{from_str, from_value, json, Value};

        let fixture: Value = from_str(include_str!(
            "../../../../tests/fixtures/dto/configuration_scope.json"
        ))
        .unwrap();
        for name in ["write", "preview", "promote"] {
            let request = &fixture[name];
            let change: Write = from_value(request.clone()).unwrap();
            let mut expected = json!({
                "kind": request["kind"],
                "destination": request["destination"],
                "key": request["key"],
            });
            if let Some(wave) = request.get("wave") {
                expected["wave"] = wave.clone();
            }
            assert_eq!(super::telemetry(&change).unwrap(), expected);
        }
    }

    /// Serialize the tests that read an empty Machine registry through env.
    fn with_empty_home(body: impl std::future::Future<Output = ()>) {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let home = tempfile::tempdir().unwrap();
        let _home = loopflow_execution::config::environment::EnvVarGuard::set(
            "LF_HOME",
            home.path().to_str().unwrap(),
        );
        // block_on is synchronous, so the env guard never spans an await point.
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(body);
    }

    #[tokio::test]
    async fn a_client_that_closes_before_accept_leaves_the_server_listening() {
        let directory = tempfile::tempdir_in("/tmp").unwrap();
        let path = directory.path().join("server.sock");
        let listener = UnixListener::bind(&path).unwrap();
        // Queue and close the first client before the accept loop can run.
        drop(UnixStream::connect(&path).await.unwrap());
        let mut probe = UnixStream::connect(&path).await.unwrap();
        let (remote_control, _remote_requests) = mpsc::channel(1);
        let (_loopback, loopback_handle) =
            super::super::loopback::Loopback::bind(&path).await.unwrap();
        let serving = local(
            listener,
            Server::fixture(),
            super::LocalAuthority {
                remote: remote_control,
                loopback: Ok(loopback_handle),
            },
            Arc::new(tokio::sync::Notify::new()),
        );
        let status = async {
            probe.write_all(b"{\"type\":\"status\"}\n").await.unwrap();
            let mut line = String::new();
            BufReader::new(probe).read_line(&mut line).await.unwrap();
            serde_json::from_str::<ServerMessage>(&line).unwrap()
        };
        tokio::select! {
            result = serving => panic!("server stopped listening: {result:?}"),
            result = tokio::time::timeout(Duration::from_secs(5), status) => {
                assert!(matches!(result.unwrap(), ServerMessage::Status(_)));
            }
        }
    }

    #[test]
    fn a_machine_request_without_its_sender_is_invalid() {
        with_empty_home(async {
            let mut client = Client::connect();
            client
                .hello_as(
                    loopflow_execution::machine::wire::MACHINE_CLIENT,
                    REVISION,
                    REVISION,
                )
                .await;
            client
                .send(&ClientMessage::Request {
                    id: "bare".into(),
                    operation: catalog(),
                    select: None,
                    sender: None,
                    request_id: None,
                })
                .await;
            let answer = client.receive().await.unwrap();
            assert!(
                matches!(&answer, ServerMessage::Error { id: Some(id), code: ErrorCode::Invalid, .. } if id == "bare"),
                "{answer:?}"
            );
        });
    }

    #[test]
    fn a_machine_request_writes_its_secrets_nowhere_in_lf_log() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let home = tempfile::tempdir().unwrap();
        let _home = loopflow_execution::config::environment::EnvVarGuard::set(
            "LF_HOME",
            home.path().to_str().unwrap(),
        );
        // lf's own writer and format; a current-thread runtime keeps every
        // async event on the thread this subscriber covers.
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(|| loopflow_execution::diagnostic_log::DiagnosticLog)
            .event_format(loopflow_execution::diagnostic_log::IdentifiedLines)
            .finish();
        let _logging = tracing::subscriber::set_default(subscriber);
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let mut client = Client::connect();
                client
                    .hello_as(
                        loopflow_execution::machine::wire::MACHINE_CLIENT,
                        REVISION,
                        REVISION,
                    )
                    .await;
                let request = include_str!(
                    "../../../loopflow-execution/tests/fixtures/dto/server/machine_request.json"
                );
                assert!(request.contains("sk-fixture"));
                client
                    .writer
                    .write_all(request.trim_end().as_bytes())
                    .await
                    .unwrap();
                client.writer.write_all(b"\n").await.unwrap();
                // The fixture's repository has no checkout here, so the hold fails and is logged.
                let answer = client.receive().await.unwrap();
                assert!(
                    matches!(&answer, ServerMessage::Error { id: Some(id), .. } if id == "auto-1"),
                    "{answer:?}"
                );
            });
        let log = std::fs::read_to_string(loopflow_execution::diagnostic_log::log_path()).unwrap();
        assert!(log.contains("request=auto-1"), "{log}");
        assert!(!log.contains("sk-fixture"), "{log}");
    }

    #[test]
    fn tickets_carry_uploaded_requests_and_large_answers_off_the_control_connection() {
        with_empty_home(async {
            let shared = Server::fixture();
            let tickets = &shared.tickets;
            let mut client = Client::connect_to(&shared);
            client.hello(REVISION, REVISION).await;
            // A request over the control limit travels on its own connection and
            // is answered on the control connection under its own id.
            client
                .send(&ClientMessage::Request {
                    select: None,
                    id: "u".into(),
                    operation: Operation::Server(ServerOperation::RequestUpload { bytes: 200 }),
                    sender: None,
                    request_id: None,
                })
                .await;
            let ticket = ticket_reply(&mut client, "u").await;
            let mut upload = Client::redeem(&shared, &ticket).await;
            upload
                .send(&ClientMessage::Request {
                    select: None,
                    id: "r".into(),
                    operation: catalog(),
                    sender: None,
                    request_id: None,
                })
                .await;
            let ServerMessage::Response { id, result, .. } = client.receive().await.unwrap() else {
                panic!("expected the uploaded request's answer")
            };
            assert_eq!(id, "r");
            assert!(result.is_array(), "the catalog is its value");
            upload.ended().await;
            // A ticket is single use.
            let mut again = Client::connect_to(&shared);
            again.send(&ClientMessage::Attach { ticket }).await;
            assert!(matches!(
                again.receive().await.unwrap(),
                ServerMessage::Error {
                    id: None,
                    code: ErrorCode::NotFound,
                    ..
                }
            ));
            again.ended().await;
            // An answer over the control limit arrives as a ticket for one message.
            let (reader, server) = UnixStream::pair().unwrap();
            let mut carrier = Framed::new(server, LinesCodec::new_with_max_length(MAX_BULK));
            let value = serde_json::Value::String("x".repeat(2 * MAX_MESSAGE));
            deliver_or_spill(
                &mut carrier,
                "big",
                serde_json::to_string(&ServerMessage::Response {
                    id: "big".into(),
                    trace_id: loopflow_model::id::TraceId::default(),
                    result: value.clone(),
                    revisions: None,
                })
                .unwrap(),
                &Admission::Local,
                tickets,
                super::Outbox::new().0.reserve().unwrap(),
            )
            .await
            .unwrap();
            let mut line = String::new();
            BufReader::new(reader).read_line(&mut line).await.unwrap();
            assert!(line.len() <= MAX_MESSAGE);
            let ServerMessage::Bulk { id, ticket, bytes } = serde_json::from_str(&line).unwrap()
            else {
                panic!("expected a bulk ticket: {line}")
            };
            assert_eq!(id, "big");
            assert!(bytes > MAX_MESSAGE);
            let mut fetch = Client::redeem(&shared, &ticket).await;
            let ServerMessage::Response {
                id,
                result: fetched,
                ..
            } = fetch.receive().await.unwrap()
            else {
                panic!("expected the spilled answer")
            };
            assert_eq!(id, "big");
            assert_eq!(fetched, value);
            fetch.ended().await;
            // A ticket is a connection's first message, not a session request.
            client
                .send(&ClientMessage::Attach {
                    ticket: "late".into(),
                })
                .await;
            assert!(matches!(
                client.receive().await.unwrap(),
                ServerMessage::Error { id: None, .. }
            ));
            client.ended().await;
        });
    }

    /// Stand in for the held-terminal entrance: take one named connection
    /// and answer it `answer`.
    async fn entrance_answers(
        listener: &tokio::net::UnixListener,
        answer: &str,
    ) -> tokio::net::UnixStream {
        let (mut held, _) = listener.accept().await.unwrap();
        let mut named = Vec::new();
        while !named.ends_with(b"\n") {
            named.push(held.read_u8().await.unwrap());
        }
        held.write_all(
            format!(
                "{{\"answer\":\"{answer}\",\"revision\":{}}}\n",
                loopflow_execution::transport::registry::REVISION
            )
            .as_bytes(),
        )
        .await
        .unwrap();
        held
    }

    #[test]
    fn attach_ticket_bridges_a_second_connection_to_the_held_terminal() {
        with_empty_home(async {
            let shared = Server::fixture();
            let tickets = &shared.tickets;
            let terminal = loopflow_model::id::TerminalId::new();
            let listener = Arc::new(
                tokio::net::UnixListener::bind(
                    loopflow_execution::transport::registry::entrance().unwrap(),
                )
                .unwrap(),
            );
            let mut client = Client::connect_to(&shared);
            client.hello(REVISION, REVISION).await;
            let ticket = tickets.issue(Admission::Local, Purpose::Terminal(terminal.clone()));
            let entrance = tokio::spawn({
                let listener = listener.clone();
                async move { entrance_answers(&listener, "hosted").await }
            });
            let held_terminal = Client::redeem(&shared, &ticket).await;
            let mut held = entrance.await.unwrap();
            // Replaying the ticket, or presenting a phone's here, opens nothing
            // and spends it.
            let phone = Admission::Remote {
                node: "phone".into(),
                user: 1,
            };
            let remote = tickets.issue(phone.clone(), Purpose::Terminal(terminal.clone()));
            for presented in [ticket, remote.clone()] {
                let mut refused = Client::connect_to(&shared);
                refused
                    .send(&ClientMessage::Attach { ticket: presented })
                    .await;
                assert!(matches!(
                    refused.receive().await.unwrap(),
                    ServerMessage::Error {
                        id: None,
                        code: ErrorCode::NotFound,
                        ..
                    }
                ));
                refused.ended().await;
            }
            assert!(tickets.redeem(&remote, &phone).is_none());
            let Client {
                mut reader,
                mut writer,
                server,
            } = held_terminal;
            writer.write_all(b"\x12\x00\x00\x00\x02hi").await.unwrap();
            let mut input = [0u8; 7];
            held.read_exact(&mut input).await.unwrap();
            assert_eq!(&input, b"\x12\x00\x00\x00\x02hi");
            held.write_all(b"screen").await.unwrap();
            let mut screen = [0u8; 6];
            reader.read_exact(&mut screen).await.unwrap();
            assert_eq!(&screen, b"screen");
            drop(held);
            drop(writer);
            let mut rest = Vec::new();
            reader.read_to_end(&mut rest).await.unwrap();
            assert!(rest.is_empty());
            server.await.unwrap().unwrap();
            // The control connection is unchanged by the terminal it ticketed.
            client
                .send(&ClientMessage::Request {
                    select: None,
                    id: "a".into(),
                    operation: catalog(),
                    sender: None,
                    request_id: None,
                })
                .await;
            assert!(matches!(
                client.receive().await.unwrap(),
                ServerMessage::Response { id, .. } if id == "a"
            ));
            // A bridge takes no client slot: more bridges than the server
            // admits clients, and a client still gets in.
            let mut bridges = Vec::new();
            for _ in 0..MAX_CONNECTIONS + 8 {
                let ticket = tickets.issue(Admission::Local, Purpose::Terminal(terminal.clone()));
                let mut bridge = Client::connect_to(&shared);
                let entrance = tokio::spawn({
                    let listener = listener.clone();
                    async move { entrance_answers(&listener, "hosted").await }
                });
                bridge.send(&ClientMessage::Attach { ticket }).await;
                assert!(matches!(
                    bridge.receive().await.unwrap(),
                    ServerMessage::Bridged { terminal_id } if terminal_id == terminal
                ));
                bridges.push((bridge, entrance.await.unwrap()));
            }
            let mut desktop = Client::connect_to(&shared);
            assert!(matches!(
                desktop.hello(REVISION, REVISION).await,
                ServerMessage::Welcome(_)
            ));
            drop(bridges);
            // An attach without a ticket is refused before any bridge.
            let mut malformed = Client::connect_to(&shared);
            malformed
                .writer
                .write_all(b"{\"type\":\"attach\"}\n")
                .await
                .unwrap();
            assert!(matches!(
                malformed.receive().await.unwrap(),
                ServerMessage::Error {
                    id: None,
                    code: ErrorCode::Invalid,
                    ..
                }
            ));
            malformed.ended().await;
            // A terminal that ended between ticket and redemption fails by name.
            let ticket = tickets.issue(Admission::Local, Purpose::Terminal(terminal));
            let mut late = Client::connect_to(&shared);
            let entrance = tokio::spawn({
                let listener = listener.clone();
                async move { entrance_answers(&listener, "ended").await }
            });
            late.send(&ClientMessage::Attach { ticket }).await;
            let ServerMessage::Error {
                id: None,
                code: ErrorCode::NotFound,
                data,
                ..
            } = late.receive().await.unwrap()
            else {
                panic!("expected the terminal to have ended")
            };
            assert!(data.unwrap()["terminal_id"].is_string());
            drop(entrance.await.unwrap());
            late.ended().await;
            drop(client.writer);
            client.server.await.unwrap().unwrap();
        });
    }

    #[test]
    fn hello_negotiates_and_requests_answer_by_id_in_either_order() {
        with_empty_home(async {
            let mut client = Client::connect();
            let ServerMessage::Welcome(welcome) = client.hello(REVISION + 1, REVISION).await else {
                panic!("expected welcome");
            };
            assert_eq!(welcome.revision, REVISION);
            assert_eq!(welcome.instance, "incarnation");
            assert_eq!(welcome.executable_sha256, "fixture");
            assert_eq!(welcome.limits.max_message, MAX_MESSAGE);
            assert!(welcome.machine.is_none(), "no Machine registry exists");
            for id in ["a", "b"] {
                client
                    .send(&ClientMessage::Request {
                        id: id.into(),
                        operation: catalog(),
                        select: None,
                        sender: None,
                        request_id: None,
                    })
                    .await;
            }
            let mut answered = Vec::new();
            for _ in 0..2 {
                let ServerMessage::Response { id, result, .. } = client.receive().await.unwrap()
                else {
                    panic!("expected a result")
                };
                assert!(result.is_array(), "the catalog is its value");
                answered.push(id);
            }
            answered.sort();
            assert_eq!(answered, ["a", "b"]);
            // A duplicate unanswered ID is refused; an answered one may be reused.
            client
                .send(&ClientMessage::Request {
                    id: "a".into(),
                    operation: catalog(),
                    select: None,
                    sender: None,
                    request_id: None,
                })
                .await;
            let response = client.receive().await.unwrap();
            assert!(
                matches!(&response, ServerMessage::Response { id, .. } if id == "a"),
                "{response:?}"
            );
            drop(client.writer);
            client.server.await.unwrap().unwrap();
        });
    }

    #[tokio::test]
    async fn greetings_and_disconnects_continue_while_identity_is_blocked() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::sync::oneshot;

        let machine = serde_json::json!({"id": "home_fixture"});
        let (started, reading) = oneshot::channel();
        let (release, blocked) = std::sync::mpsc::channel::<()>();
        let pause = Mutex::new(Some((started, blocked)));
        let reads = Arc::new(AtomicUsize::new(0));
        let shared = Server::fixture();
        let identity = &shared.identity;
        let keeper = tokio::spawn(identity.clone().read_until_known({
            let reads = reads.clone();
            let machine = machine.clone();
            move || {
                reads.fetch_add(1, Ordering::Relaxed);
                if let Some((started, blocked)) = pause.lock().unwrap().take() {
                    started.send(()).unwrap();
                    blocked.recv()?;
                }
                Ok(machine.clone())
            }
        }));

        tokio::time::timeout(Duration::from_secs(5), async {
            reading.await.unwrap();
            for _ in 0..MAX_CONNECTIONS + 8 {
                let mut client = Client::connect_to(&shared);
                let ServerMessage::Welcome(welcome) = client.hello(REVISION, REVISION).await else {
                    panic!("expected welcome while identity was blocked");
                };
                assert!(welcome.machine.is_none());
                client.disconnect().await;
            }
            assert!(status(&shared).await.is_empty());
            assert_eq!(shared.slots.available_permits(), MAX_CONNECTIONS);
            assert_eq!(reads.load(Ordering::Relaxed), 1);

            release.send(()).unwrap();
            identity.wait_until_known().await;
            let mut client = Client::connect_to(&shared);
            let ServerMessage::Welcome(welcome) = client.hello(REVISION, REVISION).await else {
                panic!("expected welcome after identity recovered");
            };
            assert_eq!(welcome.machine, Some(machine));
            keeper.await.unwrap();
            assert_eq!(reads.load(Ordering::Relaxed), 1);
        })
        .await
        .expect("greetings must keep working and the identity reader must finish on success");
    }

    #[tokio::test]
    async fn a_hello_retries_a_failed_machine_identity_read() {
        use std::sync::atomic::{AtomicBool, Ordering};

        let shared = Server::fixture();
        let identity = &shared.identity;
        let mut reading = identity.held.subscribe();
        let first = AtomicBool::new(true);
        let machine = serde_json::json!({"id": "home_fixture"});
        let keeper = tokio::spawn(identity.clone().read_until_known({
            let machine = machine.clone();
            move || {
                if first.swap(false, Ordering::Relaxed) {
                    anyhow::bail!("Machine registry unavailable");
                }
                Ok(machine.clone())
            }
        }));

        tokio::time::timeout(Duration::from_secs(5), async {
            reading.changed().await.unwrap();
            assert_eq!(
                identity.read_error().as_deref(),
                Some("Machine registry unavailable")
            );
            let ServerMessage::Welcome(welcome) =
                Client::connect_to(&shared).hello(REVISION, REVISION).await
            else {
                panic!("expected welcome after the failed read");
            };
            assert!(welcome.machine.is_none());
            keeper.await.unwrap();
            let ServerMessage::Welcome(welcome) =
                Client::connect_to(&shared).hello(REVISION, REVISION).await
            else {
                panic!("expected welcome after the retry");
            };
            assert_eq!(welcome.machine, Some(machine));
        })
        .await
        .expect("a hello should retry the failed Machine identity read");
    }

    #[tokio::test]
    async fn a_failed_welcome_returns_its_slot_without_listing_a_client() {
        let (mut client, server) = UnixStream::pair().unwrap();
        // Fill the outgoing buffer so the welcome cannot reach the client.
        server.writable().await.unwrap();
        let junk = [0; 4096];
        loop {
            match server.try_write(&junk) {
                Ok(n) => assert!(n > 0),
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(error) => panic!("could not fill the socket buffer: {error}"),
            }
        }
        let hello = serde_json::json!({
            "type": "hello", "revision": REVISION, "min_revision": MIN_REVISION,
            "client": {"kind": "test", "name": "test", "platform": "test", "version": "0"}
        });
        client
            .write_all(format!("{hello}\n").as_bytes())
            .await
            .unwrap();
        let shared = Server::fixture();
        let greeting = tokio::spawn({
            let shared = shared.clone();
            async move { connection(server, &shared, None).await }
        });
        tokio::time::timeout(Duration::from_secs(2), async {
            while shared.slots.available_permits() == MAX_CONNECTIONS {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the greeting should reserve a slot before sending");
        assert!(status(&shared).await.is_empty());
        drop(client);
        assert!(greeting.await.unwrap().is_err());
        assert!(status(&shared).await.is_empty());
        assert_eq!(shared.slots.available_permits(), MAX_CONNECTIONS);
    }

    #[test]
    fn answered_request_id_can_be_reused_before_its_worker_returns() {
        with_empty_home(async {
            let mut client = Client::connect();
            assert!(matches!(
                client.hello(REVISION, REVISION).await,
                ServerMessage::Welcome(_)
            ));
            let (release, completion) = tokio::sync::oneshot::channel();
            REQUEST_COMPLETIONS
                .lock()
                .unwrap()
                .insert("held-completion".into(), completion);
            for _ in 0..2 {
                client
                    .send(&ClientMessage::Request {
                        id: "held-completion".into(),
                        operation: catalog(),
                        select: None,
                        sender: None,
                        request_id: None,
                    })
                    .await;
                let response = client.receive().await.unwrap();
                assert!(
                    matches!(&response, ServerMessage::Response {
                        id, result: serde_json::Value::Array(_), ..
                    } if id == "held-completion"),
                    "{response:?}"
                );
            }
            drop(release);
            drop(client.writer);
            client.server.await.unwrap().unwrap();
        });
    }

    #[tokio::test]
    async fn oldest_supported_revision_is_welcomed() {
        let mut client = Client::connect();
        let ServerMessage::Welcome(welcome) = client.hello(MIN_REVISION, MIN_REVISION).await else {
            panic!("expected welcome");
        };
        assert_eq!(welcome.revision, MIN_REVISION);
        drop(client.writer);
        client.server.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn no_common_revision_names_the_side_to_update_then_closes() {
        for (revision, min_revision, side) in [
            (REVISION + 1, REVISION + 1, "selected installation"),
            (MIN_REVISION - 1, MIN_REVISION - 1, "client"),
        ] {
            let mut client = Client::connect();
            let ServerMessage::Error {
                id,
                code,
                message,
                data,
                ..
            } = client.hello(revision, min_revision).await
            else {
                panic!("expected an error")
            };
            assert_eq!(id, None);
            assert_eq!(code, ErrorCode::Incompatible);
            let update = if side == "client" { "client" } else { "server" };
            assert_eq!(data.unwrap()["update"], update);
            assert!(
                message.ends_with(&format!("update the {side}")),
                "{message}"
            );
            client.ended().await;
        }
    }

    #[tokio::test]
    async fn revision_one_frame_gets_a_revision_one_refusal() {
        let (mut client, server) = UnixStream::pair().unwrap();
        let server =
            tokio::spawn(async move { connection(server, &Server::fixture(), None).await });
        let request = br#"{"version":1,"id":"old","operation":{"kind":"status"}}"#;
        client.write_u32(request.len() as u32).await.unwrap();
        client.write_all(request).await.unwrap();
        let length = client.read_u32().await.unwrap() as usize;
        let mut body = vec![0; length];
        client.read_exact(&mut body).await.unwrap();
        let reply: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(reply["instance"], "incarnation");
        assert_eq!(reply["result"]["kind"], "error");
        assert_eq!(reply["result"]["code"], "incompatible");
        assert_eq!(client.read(&mut [0]).await.unwrap(), 0);
        server.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn status_probe_answers_without_hello_then_closes() {
        let mut client = Client::connect();
        client.send(&ClientMessage::Status).await;
        let ServerMessage::Status(status) = client.receive().await.unwrap() else {
            panic!("expected status")
        };
        assert_eq!(status.revision, REVISION);
        assert_eq!(status.instance, "incarnation");
        assert_eq!(status.executable_sha256, "fixture");
        client.ended().await;
    }

    async fn status(server: &Arc<Server>) -> Vec<crate::server::wire::ConnectedClient> {
        let mut probe = Client::connect_to(server);
        probe.send(&ClientMessage::Status).await;
        let Some(ServerMessage::Status(status)) = probe.receive().await else {
            panic!("expected status")
        };
        probe.ended().await;
        status.clients
    }

    #[test]
    fn status_lists_welcomed_clients_until_they_close() {
        with_empty_home(async {
            let shared = Server::fixture();
            let mut desktop = Client::connect_to(&shared);
            let ServerMessage::Welcome(welcome) = desktop.hello(REVISION, REVISION).await else {
                panic!("expected welcome");
            };
            desktop
                .send(&ClientMessage::Request {
                    id: "a".into(),
                    operation: catalog(),
                    select: None,
                    sender: None,
                    request_id: None,
                })
                .await;
            desktop.receive().await.unwrap();
            let listed = status(&shared).await;
            assert_eq!(listed.len(), 1, "{listed:?}");
            assert_eq!(listed[0].id, welcome.client_id);
            assert_eq!(listed[0].client.name, "fixture");
            assert_eq!(listed[0].requests, 1);
            drop(desktop.writer);
            desktop.server.await.unwrap().unwrap();
            assert!(status(&shared).await.is_empty());
        });
    }

    #[test]
    fn reconnect_resumes_an_unchanged_watch_without_a_complete_reading() {
        with_empty_home(async {
            let mut first = Client::connect();
            first.hello(REVISION, REVISION).await;
            first
                .send(&ClientMessage::Subscribe {
                    id: "first".into(),
                    operation: history(),
                    select: None,
                    resume: None,
                    sender: None,
                })
                .await;
            assert!(matches!(
                first.receive().await.unwrap(),
                ServerMessage::Response { .. }
            ));
            let ServerMessage::Reading {
                checkpoint, frame, ..
            } = first.receive().await.unwrap()
            else {
                panic!("expected the baseline");
            };
            assert!(frame["unavailable"].is_null());
            // Lose the actual socket while its watch is live.
            first.disconnect().await;

            let mut next = Client::connect();
            next.hello(REVISION, REVISION).await;
            next.send(&ClientMessage::Subscribe {
                id: "new-id".into(),
                operation: history(),
                select: None,
                resume: Some(checkpoint.clone()),
                sender: None,
            })
            .await;
            assert!(matches!(
                next.receive().await.unwrap(),
                ServerMessage::Response { .. }
            ));
            assert!(
                tokio::time::timeout(Duration::from_millis(300), next.receive())
                    .await
                    .is_err(),
                "an unchanged watch must not resend its baseline"
            );
            // It is still live and answers an explicit confirmation, unchanged or not.
            next.send(&ClientMessage::Checkpoint {
                id: "new-id".into(),
                checkpoint: 7,
            })
            .await;
            let ServerMessage::Reading {
                checkpoint: confirmed,
                frame,
                ..
            } = next.receive().await.unwrap()
            else {
                panic!("expected the confirmation");
            };
            assert_eq!(frame["answers"], 7);
            assert_eq!(confirmed, checkpoint);

            for (id, resume, select) in [
                ("unknown", Some("unknown".to_owned()), None),
                ("fresh", None, None),
                (
                    "changed-selection",
                    Some(checkpoint),
                    Some(vec!["absent".into()]),
                ),
            ] {
                next.send(&ClientMessage::Subscribe {
                    id: id.into(),
                    operation: history(),
                    select,
                    resume,
                    sender: None,
                })
                .await;
                assert!(matches!(
                    next.receive().await.unwrap(),
                    ServerMessage::Response { .. }
                ));
                assert!(
                    matches!(next.receive().await.unwrap(), ServerMessage::Reading { id: of, .. } if of == id)
                );
            }
        });
    }

    #[test]
    fn resume_checkpoint_tracks_the_read_selection_and_server_incarnation() {
        let query = Read::SessionList {
            directory: "/repo".into(),
            headless: false,
            after: None,
            limit: None,
            task: None,
        };
        let scope = |instance, query: &Read, select: Option<Vec<&str>>| {
            serde_json::to_vec(&(instance, query, select)).unwrap()
        };
        let original = scope("first-server", &query, None);
        let frame = |title, at, answers| {
            serde_json::json!({
                "body": [{"title": title, "condition": {"observed_at": at}}],
                "unavailable": null, "answers": answers,
            })
        };
        let baseline =
            super::reading_checkpoint(&original, &frame("first", 1, None::<u64>)).unwrap();
        assert_eq!(
            baseline,
            super::reading_checkpoint(&original, &frame("first", 2, Some(7))).unwrap()
        );
        assert_ne!(
            baseline,
            super::reading_checkpoint(&original, &frame("changed", 1, None)).unwrap()
        );
        for changed in [
            scope("restarted-server", &query, None),
            scope("first-server", &history(), None),
            scope(
                "first-server",
                &Read::SessionList {
                    directory: "/another".into(),
                    headless: false,
                    after: None,
                    limit: None,
                    task: None,
                },
                None,
            ),
            scope("first-server", &query, Some(vec!["title"])),
        ] {
            assert_ne!(
                baseline,
                super::reading_checkpoint(&changed, &frame("first", 1, None)).unwrap()
            );
        }
    }

    #[test]
    fn cancel_ends_a_subscription_while_a_sibling_request_answers() {
        with_empty_home(async {
            let mut client = Client::connect();
            assert!(matches!(
                client.hello(REVISION, REVISION).await,
                ServerMessage::Welcome(_)
            ));
            // Live processes need no Machine registry: an empty activity reading.
            client
                .send(&ClientMessage::Subscribe {
                    id: "ps".into(),
                    operation: history(),
                    resume: None,
                    select: None,
                    sender: None,
                })
                .await;
            assert!(matches!(
                client.receive().await.unwrap(),
                ServerMessage::Response { id, result: serde_json::Value::Null, .. } if id == "ps"
            ));
            let ServerMessage::Reading { id, frame, .. } = client.receive().await.unwrap() else {
                panic!("expected the first reading")
            };
            assert_eq!(id, "ps");
            assert!(frame["unavailable"].is_null(), "{frame}");
            let work: loopflow_storage::instrumentation::SqlReceipt =
                serde_json::from_value(frame["work"].clone()).unwrap();
            assert!(!work.id.is_empty());
            // Its acknowledgement does not release a subscription's ID.
            client
                .send(&ClientMessage::Request {
                    id: "ps".into(),
                    operation: catalog(),
                    select: None,
                    sender: None,
                    request_id: None,
                })
                .await;
            assert!(matches!(
                client.receive().await.unwrap(),
                ServerMessage::Error { id: Some(id), code: ErrorCode::Conflict, .. } if id == "ps"
            ));
            client
                .send(&ClientMessage::Checkpoint {
                    id: "ps".into(),
                    checkpoint: 3,
                })
                .await;
            let ServerMessage::Reading { frame, .. } = client.receive().await.unwrap() else {
                panic!("expected the checkpoint's reading")
            };
            assert_eq!(frame["answers"], 3);
            client
                .send(&ClientMessage::Cancel { id: "ps".into() })
                .await;
            client
                .send(&ClientMessage::Request {
                    id: "after".into(),
                    operation: catalog(),
                    select: None,
                    sender: None,
                    request_id: None,
                })
                .await;
            // Nothing follows the cancel for `ps`; the sibling still answers.
            assert!(matches!(
                client.receive().await.unwrap(),
                ServerMessage::Response { id, result: serde_json::Value::Array(_), .. } if id == "after"
            ));
            // A cancelled subscription takes no more checkpoints.
            client
                .send(&ClientMessage::Checkpoint {
                    id: "ps".into(),
                    checkpoint: 5,
                })
                .await;
            assert!(matches!(
                client.receive().await.unwrap(),
                ServerMessage::Error { id: Some(id), code: ErrorCode::NotFound, .. } if id == "ps"
            ));
            client
                .send(&ClientMessage::Request {
                    id: "ps".into(),
                    operation: catalog(),
                    select: None,
                    sender: None,
                    request_id: None,
                })
                .await;
            assert!(matches!(
                client.receive().await.unwrap(),
                ServerMessage::Response { id, result: serde_json::Value::Array(_), .. } if id == "ps"
            ));
            drop(client.writer);
            client.server.await.unwrap().unwrap();
        });
    }

    #[tokio::test]
    async fn a_malformed_line_after_hello_gets_a_null_id_error_then_eof() {
        let mut client = Client::connect();
        assert!(matches!(
            client.hello(REVISION, REVISION).await,
            ServerMessage::Welcome(_)
        ));
        client.writer.write_all(b"not json\n").await.unwrap();
        let ServerMessage::Error { id, code, .. } = client.receive().await.unwrap() else {
            panic!("expected an error")
        };
        assert_eq!(id, None);
        assert_eq!(code, ErrorCode::Invalid);
        client.ended().await;
    }

    #[test]
    fn an_unknown_operation_fails_alone_and_the_connection_stays() {
        with_empty_home(async {
            let mut client = Client::connect();
            assert!(matches!(
                client.hello(REVISION, REVISION).await,
                ServerMessage::Welcome(_)
            ));
            client
            .writer
            .write_all(b"{\"type\":\"request\",\"id\":\"new\",\"operation\":{\"kind\":\"task.teleport\"},\"sender\":null}\n")
            .await
            .unwrap();
            let ServerMessage::Error { id, code, data, .. } = client.receive().await.unwrap()
            else {
                panic!("expected an error")
            };
            assert_eq!(id.as_deref(), Some("new"));
            assert_eq!(code, ErrorCode::Invalid);
            assert_eq!(data.unwrap()["kind"], "task.teleport");
            client
                .send(&ClientMessage::Request {
                    id: "next".into(),
                    operation: catalog(),
                    select: None,
                    sender: None,
                    request_id: None,
                })
                .await;
            let ServerMessage::Response { id, .. } = client.receive().await.unwrap() else {
                panic!("the connection should still answer")
            };
            assert_eq!(id, "next");
        });
    }

    #[test]
    fn select_keeps_only_the_named_paths_of_a_reads_answer() {
        with_empty_home(async {
            let mut client = Client::connect();
            assert!(matches!(
                client.hello(REVISION, REVISION).await,
                ServerMessage::Welcome(_)
            ));
            client
                .send(&ClientMessage::Request {
                    id: "keys".into(),
                    operation: catalog(),
                    select: Some(vec!["key".into()]),
                    sender: None,
                    request_id: None,
                })
                .await;
            let ServerMessage::Response { result, .. } = client.receive().await.unwrap() else {
                panic!("expected the catalog")
            };
            let entries = result.as_array().expect("the catalog is a list");
            assert!(!entries.is_empty());
            for entry in entries {
                let fields: Vec<&String> = entry.as_object().unwrap().keys().collect();
                assert_eq!(fields, ["key"], "{entry}");
            }
            client
                .send(&ClientMessage::Subscribe {
                    id: "ps".into(),
                    operation: history(),
                    resume: None,
                    select: Some(vec!["absent".into()]),
                    sender: None,
                })
                .await;
            assert!(matches!(
                client.receive().await.unwrap(),
                ServerMessage::Response { id, .. } if id == "ps"
            ));
            let ServerMessage::Reading { frame, .. } = client.receive().await.unwrap() else {
                panic!("expected the first reading")
            };
            assert_eq!(frame["body"], serde_json::json!({}), "{frame}");
            // A write has no answer to select from.
            client
                .writer
                .write_all(b"{\"type\":\"request\",\"id\":\"w\",\"operation\":{\"kind\":\"task.complete\",\"directory\":\"/r\",\"issue\":\"A-1\",\"children\":null},\"select\":[\"x\"],\"sender\":null,\"request_id\":null}\n")
                .await
                .unwrap();
            let ServerMessage::Error {
                id, code, message, ..
            } = client.receive().await.unwrap()
            else {
                panic!("expected a refusal")
            };
            assert_eq!(id.as_deref(), Some("w"));
            assert_eq!(code, ErrorCode::Invalid);
            assert_eq!(message, "select applies to reads");
        });
    }

    #[test]
    fn subscribing_to_a_write_says_it_has_no_subscription() {
        with_empty_home(async {
            let mut client = Client::connect();
            assert!(matches!(
                client.hello(REVISION, REVISION).await,
                ServerMessage::Welcome(_)
            ));
            client
                .writer
                .write_all(b"{\"type\":\"subscribe\",\"id\":\"w\",\"operation\":{\"kind\":\"task.complete\",\"directory\":\"/r\",\"issue\":\"A-1\",\"children\":null},\"sender\":null}\n")
                .await
                .unwrap();
            let ServerMessage::Error {
                id, code, message, ..
            } = client.receive().await.unwrap()
            else {
                panic!("expected an error")
            };
            assert_eq!(id.as_deref(), Some("w"));
            assert_eq!(code, ErrorCode::Invalid);
            assert!(message.contains("no subscription"), "{message}");
        });
    }

    #[tokio::test]
    async fn an_unknown_ticket_is_refused_before_any_bridge() {
        let mut client = Client::connect();
        client
            .send(&ClientMessage::Attach {
                ticket: "Qk9nM3hLcjJwVnc5YVptRQ".into(),
            })
            .await;
        let ServerMessage::Error { id, code, .. } = client.receive().await.unwrap() else {
            panic!("expected a refusal");
        };
        assert_eq!(id, None);
        assert_eq!(code, ErrorCode::NotFound);
        client.ended().await;
    }

    #[tokio::test]
    async fn an_overlong_control_line_names_the_upload_ticket_then_closes() {
        let mut client = Client::connect();
        assert!(matches!(
            client.hello(REVISION, REVISION).await,
            ServerMessage::Welcome(_)
        ));
        let mut line = vec![b'x'; MAX_MESSAGE + 1];
        line.push(b'\n');
        client.writer.write_all(&line).await.unwrap();
        let ServerMessage::Error {
            id: None,
            code: ErrorCode::Invalid,
            message,
            data,
            ..
        } = client.receive().await.unwrap()
        else {
            panic!("expected the control limit")
        };
        assert!(message.contains("upload ticket"), "{message}");
        assert_eq!(data.unwrap()["max_message"], MAX_MESSAGE);
        client.ended().await;
    }

    #[test]
    fn typed_events_share_connection_order_survive_selection_and_stop_on_cancel() {
        with_empty_home(async {
            use loopflow_model::durable::{Author, WorkRef};
            use loopflow_storage::work::task::TaskId;
            let path = loopflow_execution::store::database_path_from_env().unwrap();
            let store = loopflow_execution::store::opening::open_ephemeral(&path).unwrap();
            rusqlite::Connection::open(&path)
                .unwrap()
                .execute_batch(include_str!(
                    "../../../loopflow-execution/tests/fixtures/saved_selection_work.sql"
                ))
                .unwrap();
            rusqlite::Connection::open(&path)
                .unwrap()
                .execute_batch(
                    "UPDATE tasks SET project_id=NULL;
                 INSERT OR IGNORE INTO machines(id,is_local,created_at,observed_at)
                 VALUES('home_11111111111111111111111111111111',1,1,1);",
                )
                .unwrap();
            let task = TaskId::parse("task_11111111111111111111111111111111").unwrap();
            let work = WorkRef::Task(task);
            store
                .save_steer(&work, &Author::User, "historical")
                .unwrap();
            let mut client = Client::connect();
            client.hello(REVISION, REVISION).await;
            for id in ["a", "b"] {
                client
                    .send(&ClientMessage::Subscribe {
                        id: id.into(),
                        operation: Read::TaskWait {
                            issue: "FIX-1".into(),
                            until: loopflow_execution::ops::task::TaskWaitUntil::Terminal,
                        },
                        select: Some(vec!["reached".into()]),
                        resume: None,
                        sender: None,
                    })
                    .await;
                assert!(matches!(
                    client.receive().await.unwrap(),
                    ServerMessage::Response { .. }
                ));
                let ServerMessage::Reading { frame, .. } = client.receive().await.unwrap() else {
                    panic!("missing baseline")
                };
                assert_eq!(
                    frame["body"],
                    serde_json::json!({"reached":false}),
                    "{frame}"
                );
            }
            store
                .save_steer(&work, &Author::User, "first occurrence")
                .unwrap();
            for id in ["a", "b"] {
                client
                    .send(&ClientMessage::Checkpoint {
                        id: id.into(),
                        checkpoint: 1,
                    })
                    .await;
            }
            let mut ids = Vec::new();
            while ids.len() < 2 {
                let message = tokio::time::timeout(Duration::from_secs(10), client.receive())
                    .await
                    .unwrap()
                    .unwrap();
                match message {
                    ServerMessage::Event {
                        id,
                        seq,
                        event: crate::server::wire::SubscriptionEvent::TaskSteer { steer, .. },
                    } => {
                        assert_eq!(seq, ids.len() as u64 + 1);
                        assert_eq!(steer.text, "first occurrence");
                        ids.push(id);
                    }
                    ServerMessage::Reading { .. } => {}
                    other => panic!("unexpected {other:?}"),
                }
            }
            ids.sort();
            assert_eq!(ids, ["a", "b"]);
            client.send(&ClientMessage::Cancel { id: "a".into() }).await;
            client
                .send(&ClientMessage::Checkpoint {
                    id: "a".into(),
                    checkpoint: 2,
                })
                .await;
            loop {
                match client.receive().await.unwrap() {
                    ServerMessage::Error {
                        id: Some(id),
                        code: ErrorCode::NotFound,
                        ..
                    } if id == "a" => break,
                    ServerMessage::Reading { .. } => {}
                    other => panic!("unexpected {other:?}"),
                }
            }
            store
                .save_steer(&work, &Author::User, "after cancellation")
                .unwrap();
            client
                .send(&ClientMessage::Checkpoint {
                    id: "b".into(),
                    checkpoint: 2,
                })
                .await;
            loop {
                match tokio::time::timeout(Duration::from_secs(10), client.receive())
                    .await
                    .unwrap()
                    .unwrap()
                {
                    ServerMessage::Event { id, seq, .. } => {
                        assert_eq!(id, "b");
                        assert_eq!(seq, 3);
                        break;
                    }
                    ServerMessage::Reading { .. } => {}
                    other => panic!("unexpected {other:?}"),
                }
            }
            client.send(&ClientMessage::Cancel { id: "b".into() }).await;
            client
                .send(&ClientMessage::Request {
                    id: "sibling".into(),
                    operation: catalog(),
                    select: None,
                    sender: None,
                    request_id: None,
                })
                .await;
            assert!(
                matches!(client.receive().await.unwrap(), ServerMessage::Response { id, .. } if id == "sibling")
            );
            drop(client.writer);
            client.server.await.unwrap().unwrap();
        });
    }

    #[test]
    fn flooded_requests_and_subscriptions_refuse_by_id_and_recover_checkpoints() {
        with_empty_home(async {
            let shared = Server::fixture();
            let mut client = Client::connect_to(&shared);
            assert!(matches!(
                client.hello(REVISION, REVISION).await,
                ServerMessage::Welcome(_)
            ));
            let writer = tokio::spawn(async move {
                for n in 0..1300 {
                    let message = if n < 1000 {
                        ClientMessage::Request {
                            id: n.to_string(),
                            operation: catalog(),
                            select: None,
                            sender: None,
                            request_id: None,
                        }
                    } else {
                        ClientMessage::Subscribe {
                            id: n.to_string(),
                            operation: history(),
                            select: None,
                            resume: None,
                            sender: None,
                        }
                    };
                    let mut line = serde_json::to_vec(&message).unwrap();
                    line.push(b'\n');
                    client.writer.write_all(&line).await.unwrap();
                }
                client.writer
            });
            let mut answered = std::collections::HashSet::new();
            let mut subscription = None;
            let mut refused = 0;
            while answered.len() < 1300 {
                for reading in super::connected(&shared) {
                    assert!(reading.open <= super::MAX_OPEN);
                    assert!(reading.retained_bytes <= super::MAX_RETAINED);
                }
                let mut line = String::new();
                tokio::time::timeout(Duration::from_secs(10), client.reader.read_line(&mut line))
                    .await
                    .unwrap()
                    .unwrap();
                match serde_json::from_str::<ServerMessage>(&line).unwrap() {
                    ServerMessage::Response { id, result, .. } => {
                        if result.is_null() {
                            subscription = Some(id.clone());
                        }
                        assert!(answered.insert(id));
                    }
                    ServerMessage::Error {
                        id: Some(id),
                        code,
                        data,
                        ..
                    } => {
                        assert_eq!(code, ErrorCode::Busy);
                        assert!(matches!(
                            data.unwrap()["limit"].as_str(),
                            Some("open" | "retained_bytes")
                        ));
                        refused += 1;
                        assert!(answered.insert(id));
                    }
                    ServerMessage::Reading { .. } => {}
                    message => panic!("unexpected {message:?}"),
                }
            }
            assert!(refused > 0);
            let mut writer = writer.await.unwrap();
            // Requests still in flight can fill every slot while the flood's
            // subscriptions arrive; with none admitted, every slot is free now.
            let id = match subscription {
                Some(id) => id,
                None => {
                    let line = serde_json::to_string(&ClientMessage::Subscribe {
                        id: "after".into(),
                        operation: history(),
                        select: None,
                        resume: None,
                        sender: None,
                    })
                    .unwrap()
                        + "\n";
                    writer.write_all(line.as_bytes()).await.unwrap();
                    loop {
                        let mut line = String::new();
                        tokio::time::timeout(
                            Duration::from_secs(10),
                            client.reader.read_line(&mut line),
                        )
                        .await
                        .unwrap()
                        .unwrap();
                        if let ServerMessage::Response { id, result, .. } =
                            serde_json::from_str(&line).unwrap()
                        {
                            assert_eq!(id, "after");
                            assert!(result.is_null());
                            break id;
                        }
                    }
                }
            };
            let line = serde_json::to_string(&ClientMessage::Checkpoint {
                id: id.clone(),
                checkpoint: 42,
            })
            .unwrap()
                + "\n";
            writer.write_all(line.as_bytes()).await.unwrap();
            loop {
                let mut line = String::new();
                tokio::time::timeout(Duration::from_secs(10), client.reader.read_line(&mut line))
                    .await
                    .unwrap()
                    .unwrap();
                if let ServerMessage::Reading {
                    id: actual, frame, ..
                } = serde_json::from_str(&line).unwrap()
                {
                    if actual == id && frame["answers"] == 42 {
                        break;
                    }
                }
            }
            drop(writer);
            client.server.await.unwrap().unwrap();
        });
    }

    #[test]
    fn late_checkpoint_preserves_terminal_reading_and_end() {
        with_empty_home(async {
            let path =
                std::path::PathBuf::from(std::env::var_os("LF_HOME").unwrap()).join("loopflow.db");
            let store = loopflow_execution::store::opening::open_ephemeral(&path).unwrap();
            let repo = loopflow_test_support::TestRepo::new();
            let task = loopflow_model::durable::TaskId::new();
            store
                .create_task(&loopflow_storage::work::task::NewTask {
                    parent_task_id: None,
                    repository_id: loopflow_execution::repository::location::ensure_repository(
                        &store,
                        repo.path().to_str().unwrap(),
                    )
                    .unwrap(),
                    id: task.clone(),
                    project_id: None,
                    title: "Completed wait".into(),
                    description: String::new(),
                    due_date: None,
                })
                .unwrap();
            store
                .conn
                .lock()
                .unwrap()
                .execute(
                    "UPDATE tasks SET planning_state='completed' WHERE id=?1",
                    [task.as_str()],
                )
                .unwrap();
            let mut client = Client::connect();
            client.hello(REVISION, REVISION).await;
            let pause = super::subscription_measurement::pause("terminal", "terminal-delivery");
            client
                .send(&ClientMessage::Subscribe {
                    resume: None,
                    id: "terminal".into(),
                    operation: Read::TaskWait {
                        issue: task.to_string(),
                        until: loopflow_execution::ops::task::TaskWaitUntil::Terminal,
                    },
                    select: None,
                    sender: None,
                })
                .await;
            pause.entered.await.unwrap();
            client
                .send(&ClientMessage::Checkpoint {
                    id: "terminal".into(),
                    checkpoint: 9,
                })
                .await;
            client
                .send(&ClientMessage::Checkpoint {
                    id: "barrier".into(),
                    checkpoint: 1,
                })
                .await;
            let barrier = client.receive().await.unwrap();
            pause.release.send(()).unwrap();
            assert!(
                matches!(barrier, ServerMessage::Error { id: Some(id), code: ErrorCode::NotFound, .. } if id == "barrier")
            );
            assert!(
                matches!(client.receive().await.unwrap(), ServerMessage::Response { id, .. } if id == "terminal")
            );
            let ServerMessage::Reading { id, frame, .. } = client.receive().await.unwrap() else {
                panic!("final reading was lost")
            };
            assert_eq!(id, "terminal");
            assert_eq!(frame["body"]["reached"], true);
            assert!(frame["answers"].is_null());
            assert!(
                matches!(client.receive().await.unwrap(), ServerMessage::Ended { id } if id == "terminal")
            );
            client
                .send(&ClientMessage::Checkpoint {
                    id: "terminal".into(),
                    checkpoint: 10,
                })
                .await;
            assert!(
                matches!(client.receive().await.unwrap(), ServerMessage::Error { id: Some(id), code: ErrorCode::NotFound, .. } if id == "terminal")
            );
            client.disconnect().await;
        });
    }

    #[test]
    fn a_stalled_peer_subscription_releases_its_id_and_connection() {
        use loopflow_execution::config::remote::Profile;
        use loopflow_execution::machine::wire::{Selection, Sender, MACHINE_CLIENT};
        use loopflow_model::durable::RepositoryId;

        with_empty_home(async {
            let lifecycle = async {
                let shared = Server::fixture();
                let sender = Sender {
                    repository: RepositoryId::new(),
                    selection: Selection {
                        profile: Profile {
                            origin: "fixture".into(),
                            revision: 0,
                            repository: None,
                            global_path: "/sender/.lf/config.yaml".into(),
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
                };
                let subscribe = ClientMessage::Subscribe {
                    id: "placing".into(),
                    operation: Read::RepoTracker {
                        directory: "/sender".into(),
                    },
                    select: None,
                    resume: None,
                    sender: Some(sender.clone()),
                };
                let mut client = Client::connect_to(&shared);
                client.hello_as(MACHINE_CLIENT, REVISION, REVISION).await;
                let cancelled = super::subscription_measurement::pause("placing", "placement");
                client.send(&subscribe).await;
                cancelled.entered.await.unwrap();

                client
                    .send(&ClientMessage::Request {
                        id: "catalog".into(),
                        operation: catalog(),
                        select: None,
                        sender: Some(sender.clone()),
                        request_id: None,
                    })
                    .await;
                assert!(matches!(
                    client.receive().await.unwrap(),
                    ServerMessage::Response { id, .. } if id == "catalog"
                ));

                client
                    .send(&ClientMessage::Cancel {
                        id: "placing".into(),
                    })
                    .await;
                client.send(&subscribe).await;
                assert!(matches!(
                    client.receive().await.unwrap(),
                    ServerMessage::Error { id: Some(id), code: ErrorCode::NotFound, message, .. }
                        if id == "placing" && message.contains(sender.repository.as_str())
                ));
                cancelled.release.send(()).unwrap();
                cancelled.finished.await.unwrap();

                let disconnected = super::subscription_measurement::pause("placing", "placement");
                client.send(&subscribe).await;
                disconnected.entered.await.unwrap();
                client.disconnect().await;
                assert_eq!(shared.slots.available_permits(), MAX_CONNECTIONS);

                let mut retry = Client::connect_to(&shared);
                retry.hello_as(MACHINE_CLIENT, REVISION, REVISION).await;
                retry.send(&subscribe).await;
                assert!(matches!(
                    retry.receive().await.unwrap(),
                    ServerMessage::Error { id: Some(id), code: ErrorCode::NotFound, message, .. }
                        if id == "placing" && message.contains(sender.repository.as_str())
                ));
                disconnected.release.send(()).unwrap();
                disconnected.finished.await.unwrap();
                drop(retry.writer);
                retry.server.await.unwrap().unwrap();
            };
            tokio::time::timeout(Duration::from_secs(10), lifecycle)
                .await
                .expect("requests, cancellation and EOF proceed before placement resumes");
        });
    }

    #[test]
    fn cancellation_during_setup_and_pull_preserves_sibling_and_reused_id() {
        for stage in ["setup", "pull"] {
            with_empty_home(async {
                let mut client = Client::connect();
                client.hello(REVISION, REVISION).await;
                let pause = super::subscription_measurement::pause("slow", stage);
                client
                    .send(&ClientMessage::Subscribe {
                        resume: None,
                        id: "slow".into(),
                        operation: history(),
                        select: None,
                        sender: None,
                    })
                    .await;
                pause.queued.await.unwrap();
                pause.entered.await.unwrap();
                if stage == "pull" {
                    assert!(
                        matches!(client.receive().await.unwrap(), ServerMessage::Response { id, .. } if id == "slow")
                    );
                }
                client
                    .send(&ClientMessage::Subscribe {
                        resume: None,
                        id: "peer".into(),
                        operation: history(),
                        select: Some(vec!["id".into()]),
                        sender: None,
                    })
                    .await;
                assert!(
                    matches!(client.receive().await.unwrap(), ServerMessage::Response { id, .. } if id == "peer")
                );
                assert!(
                    matches!(client.receive().await.unwrap(), ServerMessage::Reading { id, .. } if id == "peer")
                );
                client
                    .send(&ClientMessage::Cancel { id: "slow".into() })
                    .await;
                client
                    .send(&ClientMessage::Checkpoint {
                        id: "peer".into(),
                        checkpoint: 7,
                    })
                    .await;
                let ServerMessage::Reading { id, frame, .. } = client.receive().await.unwrap()
                else {
                    panic!("sibling did not answer")
                };
                assert_eq!(id, "peer");
                assert_eq!(frame["answers"], 7);
                client
                    .send(&ClientMessage::Request {
                        id: "slow".into(),
                        operation: catalog(),
                        select: None,
                        sender: None,
                        request_id: None,
                    })
                    .await;
                assert!(
                    matches!(client.receive().await.unwrap(), ServerMessage::Response { id, result: serde_json::Value::Array(_), .. } if id == "slow")
                );
                pause.release.send(()).unwrap();
                pause.finished.await.unwrap();
                client
                    .send(&ClientMessage::Checkpoint {
                        id: "peer".into(),
                        checkpoint: 8,
                    })
                    .await;
                let ServerMessage::Reading { id, frame, .. } = client.receive().await.unwrap()
                else {
                    panic!("old work escaped cancellation")
                };
                assert_eq!(id, "peer");
                assert_eq!(frame["answers"], 8);
                client.disconnect().await;
            });
        }
    }

    #[test]
    fn identical_subscriptions_share_one_reader_across_connections() {
        use loopflow_execution::performance::subscription_measurement as meter;
        with_empty_home(async {
            let shared = Server::fixture();
            let mut first = Client::connect_to(&shared);
            let mut second = Client::connect_to(&shared);
            first.hello(REVISION, REVISION).await;
            second.hello(REVISION, REVISION).await;
            meter::ENABLED.store(true, std::sync::atomic::Ordering::Relaxed);
            let before = meter::snapshot();
            let setup = super::subscription_measurement::pause("shared", "setup");
            first
                .send(&ClientMessage::Subscribe {
                    resume: None,
                    id: "shared".into(),
                    operation: history(),
                    select: None,
                    sender: None,
                })
                .await;
            setup.entered.await.unwrap();
            first
                .send(&ClientMessage::Subscribe {
                    resume: None,
                    id: "same-socket".into(),
                    operation: history(),
                    select: None,
                    sender: None,
                })
                .await;
            second
                .send(&ClientMessage::Subscribe {
                    resume: None,
                    id: "shared".into(),
                    operation: history(),
                    select: None,
                    sender: None,
                })
                .await;
            for client in [&mut first, &mut second] {
                client
                    .send(&ClientMessage::Checkpoint {
                        id: "admission-barrier".into(),
                        checkpoint: 0,
                    })
                    .await;
                assert!(matches!(
                    client.receive().await.unwrap(),
                    ServerMessage::Error {
                        code: ErrorCode::NotFound,
                        ..
                    }
                ));
            }
            setup.release.send(()).unwrap();
            let mut bodies = Vec::new();
            for (client, count) in [(&mut first, 4), (&mut second, 2)] {
                for _ in 0..count {
                    match client.receive().await.unwrap() {
                        ServerMessage::Response { .. } => {}
                        ServerMessage::Reading { frame, .. } => bodies.push(frame),
                        message => panic!("unexpected {message:?}"),
                    }
                }
            }
            assert_eq!(bodies.len(), 3);
            assert!(bodies.iter().all(|body| *body == bodies[0]));
            let work = meter::snapshot().since(before);
            meter::ENABLED.store(false, std::sync::atomic::Ordering::Relaxed);
            assert_eq!(work.stages.get("runtime_build").map_or(0, |c| c.count), 0);
            assert_eq!(work.stages["reader_setup"].count, 1);
            assert_eq!(work.stages["projection"].count, 1);
            drop(first.writer);
            first.server.await.unwrap().unwrap();
            second
                .send(&ClientMessage::Checkpoint {
                    id: "shared".into(),
                    checkpoint: 3,
                })
                .await;
            let ServerMessage::Reading { frame, .. } = second.receive().await.unwrap() else {
                panic!("sibling lost its reader")
            };
            assert_eq!(frame["answers"], 3);
            drop(second.writer);
            second.server.await.unwrap().unwrap();
        });
    }

    #[test]
    fn queued_subscription_cancellation_skips_construction() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let home = tempfile::tempdir().unwrap();
        let _home = loopflow_execution::config::environment::EnvVarGuard::set(
            "LF_HOME",
            home.path().to_str().unwrap(),
        );
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .max_blocking_threads(2)
            .enable_all()
            .build()
            .unwrap();
        use loopflow_execution::performance::subscription_measurement as meter;
        meter::ENABLED.store(true, std::sync::atomic::Ordering::Relaxed);
        let before = meter::snapshot();
        runtime.block_on(async {
            let mut client = Client::connect();
            client.hello(REVISION, REVISION).await;
            let mut workers = Vec::new();
            let mut releases = Vec::new();
            for _ in 0..2 {
                let (entered, began) = tokio::sync::oneshot::channel();
                let (release, wait) = std::sync::mpsc::channel();
                releases.push(release);
                workers.push(tokio::task::spawn_blocking(move || {
                    entered.send(()).unwrap();
                    wait.recv_timeout(Duration::from_secs(30)).unwrap();
                }));
                began.await.unwrap();
            }
            let pause = super::subscription_measurement::pause("queued", "setup");
            client
                .send(&ClientMessage::Subscribe {
                    resume: None,
                    id: "queued".into(),
                    operation: history(),
                    select: None,
                    sender: None,
                })
                .await;
            pause.queued.await.unwrap();
            client
                .send(&ClientMessage::Cancel {
                    id: "queued".into(),
                })
                .await;
            client
                .send(&ClientMessage::Checkpoint {
                    id: "queued".into(),
                    checkpoint: 1,
                })
                .await;
            assert!(matches!(
                client.receive().await.unwrap(),
                ServerMessage::Error {
                    code: ErrorCode::NotFound,
                    ..
                }
            ));
            // Wake the canceled job if it runs, then drain everything before the assertion.
            let _ = pause.release.send(());
            for release in releases {
                release.send(()).unwrap();
            }
            for worker in workers {
                worker.await.unwrap();
            }
            let _entered = pause.entered.await;
            pause.finished.await.unwrap();
            client.disconnect().await;
        });
        drop(runtime);
        let work = meter::snapshot().since(before);
        meter::ENABLED.store(false, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(
            work.stages
                .get("reader_setup")
                .map_or(0, |count| count.count),
            0,
            "canceled queued subscription constructed a reader"
        );
    }

    #[tokio::test]
    async fn an_overlong_line_ends_the_connection() {
        let mut client = Client::connect();
        assert!(matches!(
            client.hello(REVISION, REVISION).await,
            ServerMessage::Welcome(_)
        ));
        let chunk = vec![b'x'; 1024 * 1024];
        let writer = tokio::spawn(async move {
            let mut writer = client.writer;
            for _ in 0..=MAX_BULK / chunk.len() {
                if writer.write_all(&chunk).await.is_err() {
                    return;
                }
            }
        });
        let mut rest = Vec::new();
        client.reader.read_to_end(&mut rest).await.unwrap();
        assert!(rest.is_empty());
        writer.await.unwrap();
        assert!(client.server.await.unwrap().is_err());
    }

    // ---- Work subscriptions over the test's Machine store ----

    /// The Machine store under the test's `LF_HOME`.
    fn home_store() -> loopflow_storage::sqlite::SqliteStore {
        loopflow_execution::store::opening::open_ephemeral(
            &loopflow_execution::store::lf_home_dir().join("loopflow.db"),
        )
        .unwrap()
    }

    /// A started (owned) Task in `repo`, so `state:open` selects it.
    fn create_task(
        store: &loopflow_storage::sqlite::SqliteStore,
        repo: &loopflow_test_support::TestRepo,
        title: &str,
    ) -> loopflow_storage::work::task::Task {
        let path = repo.path().canonicalize().unwrap();
        let task = store
            .create_task(&loopflow_storage::work::task::NewTask {
                parent_task_id: None,
                repository_id: loopflow_execution::repository::location::ensure_repository(
                    store,
                    path.to_str().unwrap(),
                )
                .unwrap(),
                id: loopflow_model::durable::TaskId::new(),
                project_id: None,
                title: title.into(),
                description: String::new(),
                due_date: None,
            })
            .unwrap();
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO task_ownership(id,task_id,kind,person,machine_id,at,ordered_at,writer_machine_id,written_here)
                 VALUES(?1,?2,'recorded',NULL,NULL,1,1000,(SELECT id FROM machines WHERE is_local=1),1)",
                [
                    format!("own_{}", uuid::Uuid::new_v4().simple()),
                    task.id.to_string(),
                ],
            )
            .unwrap();
        task
    }

    /// Subscribe as `id` and answer its first reading.
    async fn subscribe(client: &mut Client, id: &str, operation: Read) -> serde_json::Value {
        client
            .send(&ClientMessage::Subscribe {
                id: id.into(),
                operation,
                select: None,
                resume: None,
                sender: None,
            })
            .await;
        assert!(matches!(
            client.receive().await.unwrap(),
            ServerMessage::Response { id: of, .. } if of == id
        ));
        reading(client, id).await
    }

    /// The next reading of `id`, within ten seconds.
    async fn reading(client: &mut Client, id: &str) -> serde_json::Value {
        loop {
            let message = tokio::time::timeout(Duration::from_secs(10), client.receive())
                .await
                .expect("a reading within ten seconds")
                .unwrap();
            if let ServerMessage::Reading { id: of, frame, .. } = message {
                if of == id {
                    return frame;
                }
            }
        }
    }

    /// The reading answering checkpoint `answers`.
    async fn confirmed(client: &mut Client, id: &str, answers: u64) -> serde_json::Value {
        client
            .send(&ClientMessage::Checkpoint {
                id: id.into(),
                checkpoint: answers,
            })
            .await;
        loop {
            let frame = reading(client, id).await;
            if frame["answers"] == answers {
                return frame;
            }
        }
    }

    async fn request(client: &mut Client, id: &str, operation: Read) -> serde_json::Value {
        client
            .send(&ClientMessage::Request {
                id: id.into(),
                operation: Operation::Read(operation),
                select: None,
                sender: None,
                request_id: None,
            })
            .await;
        loop {
            match client.receive().await.unwrap() {
                ServerMessage::Response { id: of, result, .. } if of == id => return result,
                ServerMessage::Error {
                    id: Some(of),
                    message,
                    ..
                } if of == id => {
                    panic!("{id} failed: {message}")
                }
                _ => {}
            }
        }
    }

    /// `session.continue` resumes exactly its Session in the Session's
    /// directory; the registry starts it once per request
    /// (`registry_tests::a_held_terminal_outlives_the_server_that_started_it`).
    #[test]
    fn continuing_a_session_resumes_exactly_it_and_a_missing_one_is_refused() {
        with_empty_home(async {
            // Only the launch request is built; no CLI is executed.
            let binary = std::env::current_exe().unwrap();
            let _binary = loopflow_execution::config::environment::EnvVarGuard::set(
                "LF_BIN",
                binary.to_str().unwrap(),
            );
            let store = home_store();
            let session = store.test_session(
                "continued",
                &loopflow_execution::session_record::new_artifact_key(),
            );
            let id = session.id.clone();
            let start = tokio::task::spawn_blocking(move || {
                super::continuing(id, "phone-continue".into(), 40, 60, None)
            })
            .await
            .unwrap()
            .unwrap();
            let launch = start.launch;
            assert_eq!(std::path::Path::new(&launch.argv[0]), binary);
            assert_eq!(
                launch.argv[1..],
                ["session", "resume", "--", session.id.as_str()]
            );
            assert_eq!(launch.cwd, session.cwd);
            assert_eq!(start.session.as_ref(), Some(&session.id));
            assert_eq!(
                (start.request.as_str(), start.rows, start.cols),
                ("phone-continue", 40, 60)
            );
            assert!(launch.env.iter().any(|(name, value)| name == "LF_HOME"
                && std::path::Path::new(value) == loopflow_execution::store::lf_home_dir()));
            assert!(launch
                .env
                .iter()
                .any(|(name, value)| name == "LF_BIN" && std::path::Path::new(value) == binary));

            let missing = tokio::task::spawn_blocking(|| {
                super::continuing(
                    loopflow_model::id::LfSessionId::from(
                        "session_00000000000040008000000000000099",
                    ),
                    "phone-continue".into(),
                    40,
                    60,
                    None,
                )
            })
            .await
            .unwrap()
            .unwrap_err();
            assert_eq!(missing.code, ErrorCode::NotFound);
            assert_eq!(missing.message, "Session is unavailable");
        });
    }

    #[test]
    fn a_plan_watch_refreshes_and_a_task_view_resolves_its_primary_session() {
        with_empty_home(async {
            let store = home_store();
            let repo = loopflow_test_support::TestRepo::new();
            let task = create_task(&store, &repo, "Subscribed");
            let session = store.test_session(
                "primary",
                &loopflow_execution::session_record::new_artifact_key(),
            );
            let mut client = Client::connect();
            client.hello(REVISION, REVISION).await;
            let plans = Read::PlanList {
                directory: "/".into(),
                wave: None,
                task: None,
                all: true,
            };
            let initial = subscribe(&mut client, "plans", plans).await;
            assert!(initial["unavailable"].is_null(), "{initial}");
            assert!(
                initial["body"].to_string().contains("Subscribed"),
                "{initial}"
            );
            assert_eq!(confirmed(&mut client, "plans", 17).await["answers"], 17);

            // A changed Task reaches the watch through the shared invalidation
            // path, and a read on the same connection resolves its primary Session.
            {
                let mut conn = store.conn.lock().unwrap();
                let tx = conn.transaction().unwrap();
                tx.execute(
                    "UPDATE tasks SET issue_title='Updated subscribed Task' WHERE id=?1",
                    [task.id.as_str()],
                )
                .unwrap();
                tx.execute(
                    "UPDATE agent_sessions SET task_id=?1,wave_id=(SELECT p.wave_id FROM tasks t LEFT JOIN projects p ON p.id=t.project_id WHERE t.id=?1) WHERE id=?2",
                    [task.id.as_str(), session.id.as_str()],
                )
                .unwrap();
                tx.execute(
                    "INSERT OR REPLACE INTO task_primary_sessions(task_id,session_id) VALUES(?1,?2)",
                    [task.id.as_str(), session.id.as_str()],
                )
                .unwrap();
                tx.commit().unwrap();
            }
            let view = request(
                &mut client,
                "view",
                Read::DesktopViewGet {
                    directory: repo.path().to_path_buf(),
                    expression: Some(format!("task:{}", task.identifier)),
                },
            )
            .await;
            assert_eq!(
                view["contents"][0]["primary_session"],
                session.id.as_str(),
                "{view}"
            );
            let changed = confirmed(&mut client, "plans", 18).await;
            assert!(
                changed["body"]
                    .to_string()
                    .contains("Updated subscribed Task"),
                "{changed}"
            );
        });
    }

    #[test]
    fn an_open_memory_watch_discovers_the_first_note_on_the_next_check() {
        with_empty_home(async {
            use crate::lf::commands::memory::{ListArgs, Target};
            use loopflow_execution::ops::plan_git;
            use loopflow_model::durable::MemoryOwner;
            use loopflow_storage::sqlite::plan_carriers::Carrier;
            use loopflow_storage::work::edit::MemoryText;

            let primary = loopflow_test_support::TestRepo::new();
            let lab = tempfile::tempdir().unwrap();
            let clone = lab.path().join("follower");
            let output = std::process::Command::new("git")
                .args(["clone", "-q"])
                .arg(primary.bare_path())
                .arg(&clone)
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            let directory = clone.canonicalize().unwrap();
            let repo = directory.to_str().unwrap();
            let store = home_store();
            plan_git::exchange(&store, repo, None).unwrap();
            assert!(!store.has_active_plan(repo).unwrap());
            let output = std::process::Command::new("git")
                .current_dir(&directory)
                .args(["config", "remote.origin.pushurl"])
                .arg(lab.path().join("unavailable.git"))
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");

            let sender =
                loopflow_execution::store::opening::open_ephemeral(&lab.path().join("primary.db"))
                    .unwrap();
            let path = primary.path().canonicalize().unwrap();
            let path = path.to_str().unwrap();
            loopflow_execution::repository::location::ensure_repository(&sender, path).unwrap();

            let mut watch = Client::connect();
            watch.hello(REVISION, REVISION).await;
            let initial = subscribe(
                &mut watch,
                "notes",
                Read::MemoryList {
                    directory: directory.clone(),
                    args: ListArgs {
                        target: Target::Repository,
                        local: false,
                        retired: false,
                    },
                },
            )
            .await;
            assert_eq!(initial["body"]["entries"], serde_json::json!([]));
            tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    if store
                        .plan_carrier(repo, Carrier::Git)
                        .unwrap()
                        .is_some_and(|held| {
                            held.inbound_attempted_at.is_some() && held.inbound_checked_at.is_some()
                        })
                    {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap();
            assert!(!store.has_active_plan(repo).unwrap());

            let note = sender
                .add_memory(
                    path,
                    &MemoryOwner::Repository,
                    MemoryText {
                        title: None,
                        body: "The repository's first note.".into(),
                    },
                    "test",
                )
                .unwrap()
                .id;
            plan_git::exchange(&sender, path, None).unwrap();
            let frame = tokio::time::timeout(Duration::from_secs(75), async {
                loop {
                    let message = watch.receive().await.unwrap();
                    if let ServerMessage::Reading { frame, .. } = message {
                        if !frame["body"]["plan"]["git"]["error"].is_null() {
                            break frame;
                        }
                    }
                }
            })
            .await
            .expect("an open watch checks again on the next minute");
            assert_eq!(frame["body"]["entries"][0]["id"], note.as_str());
            assert_eq!(frame["body"]["plan"]["git"]["unsent"], 1, "{frame}");
            assert_eq!(frame["body"]["incoming_notices"], serde_json::json!([]));
            assert!(store.has_active_plan(repo).unwrap());
        });
    }

    #[test]
    fn served_search_and_show_report_the_incoming_gap_on_empty_answers() {
        with_empty_home(async {
            use crate::lf::commands::memory::{ListArgs, Target};
            use loopflow_execution::ops::plan_git;
            use loopflow_storage::sqlite::plan_carriers::Carrier;

            let store = home_store();
            let repo = loopflow_test_support::TestRepo::new();
            let directory = repo.path().canonicalize().unwrap();
            let path = directory.to_str().unwrap();
            plan_git::exchange(&store, path, None).unwrap();
            // A failed automatic check is still inside its retry window.
            std::fs::rename(repo.bare_path(), repo.bare_path().with_extension("away")).unwrap();
            let attempted = time::OffsetDateTime::now_utc().unix_timestamp();
            store
                .begin_incoming_check(path, Carrier::Git, Some(attempted))
                .unwrap();
            store
                .settle_incoming_check(
                    path,
                    Carrier::Git,
                    Some("remote unavailable"),
                    attempted * 1_000,
                    attempted,
                )
                .unwrap();

            let mut client = Client::connect();
            client.hello(REVISION, REVISION).await;
            let list = request(
                &mut client,
                "list",
                Read::MemoryList {
                    directory: directory.clone(),
                    args: ListArgs {
                        target: Target::Repository,
                        local: false,
                        retired: false,
                    },
                },
            )
            .await;
            let search = request(
                &mut client,
                "search",
                Read::MemorySearch {
                    directory: directory.clone(),
                    target: Target::Ambient,
                    text: "carried note".into(),
                    retired: false,
                },
            )
            .await;
            let show = request(
                &mut client,
                "show",
                Read::MemoryShow {
                    directory,
                    id: "mem_missing".into(),
                },
            )
            .await;
            let incoming = &list["incoming_notices"];
            assert!(
                incoming.to_string().contains("Local notes may be stale."),
                "{list}"
            );
            assert_eq!(search["entries"], serde_json::json!([]));
            assert_eq!(&search["incoming_notices"], incoming);
            assert!(show.get("id").is_none(), "{show}");
            assert_eq!(&show["incoming_notices"], incoming);
        });
    }

    #[test]
    fn a_served_graph_list_leaves_a_refused_git_push_on_its_retry_schedule() {
        use loopflow_storage::sqlite::plan_carriers::Carrier;
        use std::fs;
        use std::os::unix::fs::PermissionsExt;

        let origin = loopflow_test_support::TestRepo::new();
        let hook = origin.bare_path().join("hooks/pre-receive");
        fs::write(
            &hook,
            "#!/bin/sh\necho push >> \"$(dirname \"$0\")/pushes\"\nexit 1\n",
        )
        .unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        let pushes = || fs::read_to_string(hook.with_file_name("pushes")).unwrap();
        with_empty_home(async {
            use crate::lf::commands::memory::{ListArgs, Target};
            use loopflow_model::durable::MemoryOwner;
            use loopflow_storage::work::edit::MemoryText;

            let directory = origin.path().canonicalize().unwrap();
            let repo = directory.to_str().unwrap();
            let store = home_store();
            loopflow_execution::repository::location::ensure_repository(&store, repo).unwrap();
            store
                .add_memory(
                    repo,
                    &MemoryOwner::Repository,
                    MemoryText {
                        title: None,
                        body: "Waiting for push access.".into(),
                    },
                    "test",
                )
                .unwrap();

            let mut client = Client::connect();
            client.hello(REVISION, REVISION).await;
            request(
                &mut client,
                "memory",
                Read::MemoryList {
                    directory: directory.clone(),
                    args: ListArgs {
                        target: Target::Repository,
                        local: false,
                        retired: false,
                    },
                },
            )
            .await;
            tokio::time::timeout(Duration::from_secs(10), async {
                while !store
                    .plan_carrier(repo, Carrier::Git)
                    .unwrap()
                    .is_some_and(|carrier| carrier.publication_error.is_some())
                {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .expect("the Memory poll should record the refused push");
            assert_eq!(pushes(), "push\n");

            // Let the next incoming check be due independently of publication.
            store
                .conn
                .lock()
                .unwrap()
                .execute(
                    "UPDATE plan_carriers SET inbound_attempted_at=inbound_attempted_at-60
                     WHERE repo=?1 AND carrier='git'",
                    [repo],
                )
                .unwrap();
            request(&mut client, "graphs", Read::GraphList { directory }).await;
        });
        // Dropping the fixture runtime drains the served command's blocking turn.
        assert_eq!(pushes(), "push\n");
    }

    #[test]
    fn a_served_memory_save_skips_a_healthy_fetch_and_recovers_held_transports() {
        with_empty_home(async {
            use crate::lf::commands::memory::Target;
            use crate::lf::commands::write::Write;
            use loopflow_execution::ops::plan_git;
            use loopflow_storage::sqlite::plan_carriers::{Carrier, CurrentPlan};
            use std::fs;
            use std::os::unix::fs::PermissionsExt;
            use std::process::Command;

            let origin = loopflow_test_support::TestRepo::new();
            let writer = home_store();
            let directory = origin.path().canonicalize().unwrap();
            let repo = directory.to_str().unwrap();
            let lab = tempfile::tempdir().unwrap();
            let clone = lab.path().join("follower");
            let output = Command::new("git")
                .args(["clone", "-q"])
                .arg(origin.bare_path())
                .arg(&clone)
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            let clone = clone.canonicalize().unwrap();
            let follower =
                loopflow_execution::store::opening::open_ephemeral(&lab.path().join("follower.db"))
                    .unwrap();
            plan_git::exchange(&writer, repo, None).unwrap();
            plan_git::exchange(&follower, clone.to_str().unwrap(), None).unwrap();

            for transport in ["upload-pack", "receive-pack"] {
                let gate = lab.path().join(transport);
                fs::write(
                    &gate,
                    r#"#!/bin/sh
touch "$0.entered"
while [ ! -f "$0.release" ]; do
    [ -f "$0" ] || exit 1
    sleep 0.02
done
exec git "${0##*/}" "$@"
"#,
                )
                .unwrap();
                fs::set_permissions(&gate, fs::Permissions::from_mode(0o755)).unwrap();
                let output = Command::new("git")
                    .current_dir(&directory)
                    .args([
                        "config",
                        &format!("remote.origin.{}", transport.replace('-', "")),
                    ])
                    .arg(&gate)
                    .output()
                    .unwrap();
                assert!(output.status.success(), "{output:?}");
            }
            let carrier = || writer.plan_carrier(repo, Carrier::Git).unwrap().unwrap();
            let mut client = Client::connect();
            client.hello(REVISION, REVISION).await;
            let add = |body: &str| Write::MemoryAdd {
                directory: directory.clone(),
                target: Target::Repository,
                title: None,
                body: body.into(),
            };
            let first = write_memory(&mut client, "first", add("Saved while push is held")).await;
            tokio::time::timeout(Duration::from_secs(15), async {
                while carrier().publication_error.is_none() {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .expect("the served push should settle at its deadline");
            assert!(lab.path().join("receive-pack.entered").exists());
            assert!(!lab.path().join("upload-pack.entered").exists());
            let held = carrier();
            assert!(held.inbound_error.is_none());
            assert_eq!(
                writer
                    .plan_unsent(repo, held.sent_seq, held.scope, 0)
                    .unwrap()
                    .count,
                1
            );
            fs::write(lab.path().join("receive-pack.release"), "").unwrap();

            request(
                &mut client,
                "plans",
                Read::PlanList {
                    directory: directory.clone(),
                    wave: None,
                    task: None,
                    all: true,
                },
            )
            .await;
            tokio::time::timeout(Duration::from_secs(15), async {
                while carrier().inbound_checked_at.is_some() {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                while !lab.path().join("upload-pack.entered").exists() {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .expect("the automatic exchange should start its fetch");
            let second =
                write_memory(&mut client, "second", add("Saved while fetch is held")).await;
            tokio::time::timeout(Duration::from_secs(15), async {
                while carrier().inbound_error.is_none() {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .expect("the automatic fetch should settle at its deadline");
            fs::write(lab.path().join("upload-pack.release"), "").unwrap();

            plan_git::exchange(&writer, repo, None).unwrap();
            plan_git::exchange(&follower, clone.to_str().unwrap(), None).unwrap();
            for (id, body) in [
                (first, "Saved while push is held"),
                (second, "Saved while fetch is held"),
            ] {
                let entry = follower
                    .show_memory(
                        clone.to_str().unwrap(),
                        id.id.as_str(),
                        &CurrentPlan::default(),
                    )
                    .unwrap()
                    .notes
                    .unwrap();
                assert_eq!(entry.body, body);
            }
        });
    }

    #[test]
    fn a_memory_watch_follows_served_edits_promotions_and_retirement() {
        with_empty_home(async {
            use crate::lf::commands::memory::{ListArgs, PromotionDestination, Target};
            use crate::lf::commands::write::Write;
            use loopflow_model::durable::{MemoryOwner, TaskId};
            use loopflow_storage::work::task::NewTask;

            let store = home_store();
            let repo = loopflow_test_support::TestRepo::new();
            let directory = repo.path().canonicalize().unwrap();
            let parent = create_task(&store, &repo, "Has memory");
            let task = store
                .create_task(&NewTask {
                    id: TaskId::new(),
                    repository_id: parent.repository_id.clone(),
                    project_id: None,
                    parent_task_id: Some(parent.id.clone()),
                    due_date: None,
                    title: "Inherits memory".into(),
                    description: String::new(),
                })
                .unwrap();
            let task_owner = MemoryOwner::Task(task.id.clone());
            let parent_owner = MemoryOwner::Task(parent.id.clone());
            let query = Read::MemoryList {
                directory: directory.clone(),
                args: ListArgs {
                    target: Target::Task(task.id.to_string()),
                    local: false,
                    retired: false,
                },
            };
            let mut watch = Client::connect();
            watch.hello(REVISION, REVISION).await;
            let initial = subscribe(&mut watch, "notes", query.clone()).await;
            assert_eq!(
                initial["body"]["entries"],
                serde_json::json!([]),
                "{initial}"
            );
            assert_eq!(
                initial["body"]["owner"],
                serde_json::to_value(&task_owner).unwrap()
            );
            assert_eq!(initial["body"]["owners"][task.id.as_str()], task.identifier);
            let mut writes = Client::connect();
            writes.hello(REVISION, REVISION).await;
            let saved = write_memory(
                &mut writes,
                "add",
                Write::MemoryAdd {
                    directory: directory.clone(),
                    target: Target::Task(parent.id.to_string()),
                    title: None,
                    body: "Keep the receipt.".into(),
                },
            )
            .await;
            assert_eq!(saved.owner, parent_owner);
            let id = saved.id.to_string();
            let added = confirmed(&mut watch, "notes", 1).await;
            let entry = &added["body"]["entries"][0];
            assert_eq!(entry["id"], id);
            assert_eq!(entry["relation"], "inherited");
            assert_eq!(entry["body"], "Keep the receipt.");
            assert_eq!(
                entry["promote_to"],
                serde_json::to_value(MemoryOwner::Repository).unwrap()
            );
            assert_eq!(
                added["body"]["owners"][parent.id.as_str()],
                parent.identifier
            );
            assert_eq!(
                request(&mut writes, "list", query).await["entries"],
                added["body"]["entries"]
            );

            assert_eq!(
                write_memory(
                    &mut writes,
                    "edit",
                    Write::MemoryEdit {
                        directory: directory.clone(),
                        id: id.clone(),
                        title: Some("Receipt".into()),
                        body: "Keep the immutable receipt.".into(),
                    },
                )
                .await,
                saved
            );
            let edited = confirmed(&mut watch, "notes", 2).await;
            assert_eq!(edited["body"]["entries"][0]["title"], "Receipt");
            assert_eq!(
                edited["body"]["entries"][0]["body"],
                "Keep the immutable receipt."
            );

            assert_eq!(
                write_memory(
                    &mut writes,
                    "promote",
                    Write::MemoryPromote {
                        directory: directory.clone(),
                        id: id.clone(),
                        destination: PromotionDestination::Repository,
                    },
                )
                .await
                .owner,
                MemoryOwner::Repository
            );
            let promoted = confirmed(&mut watch, "notes", 3).await;
            assert_eq!(promoted["body"]["entries"][0]["id"], id);
            assert_eq!(promoted["body"]["entries"][0]["relation"], "inherited");
            assert!(promoted["body"]["entries"][0]["promote_to"].is_null());
            assert_eq!(
                promoted["body"]["entries"][0]["owner"]["owner_kind"],
                "repository"
            );

            assert_eq!(
                write_memory(
                    &mut writes,
                    "retire",
                    Write::MemoryRetire {
                        directory,
                        id: id.clone()
                    }
                )
                .await
                .owner,
                MemoryOwner::Repository
            );
            let retired = confirmed(&mut watch, "notes", 4).await;
            assert_eq!(retired["body"]["entries"], serde_json::json!([]));
        });
    }

    async fn write_memory(
        client: &mut Client,
        id: &str,
        change: crate::lf::commands::write::Write,
    ) -> loopflow_storage::sqlite::work_memories::MemorySaved {
        client
            .send(&ClientMessage::Request {
                id: id.into(),
                operation: Operation::Write(change),
                select: None,
                sender: None,
                request_id: Some(format!("memory-test-{id}")),
            })
            .await;
        match client.receive().await.unwrap() {
            ServerMessage::Response {
                id: of,
                result,
                revisions,
                ..
            } if of == id => {
                assert!(revisions.unwrap().0.contains_key("planning"));
                serde_json::from_value(result).unwrap()
            }
            other => panic!("expected a saved note: {other:?}"),
        }
    }

    #[test]
    fn a_task_watch_follows_renames_and_the_portfolio_across_repositories() {
        with_empty_home(async {
            use loopflow_execution::portfolio::PortfolioCommand;
            // Portfolio changes run their own runtime.
            let change = |command: PortfolioCommand| async move {
                tokio::task::spawn_blocking(move || {
                    loopflow_execution::portfolio::change(
                        &command,
                        &loopflow_execution::store::lf_home_dir(),
                    )
                })
                .await
                .unwrap()
                .unwrap();
            };
            let store = home_store();
            let (first, second) = (
                loopflow_test_support::TestRepo::new(),
                loopflow_test_support::TestRepo::new(),
            );
            change(PortfolioCommand::Manual).await;
            change(PortfolioCommand::Add {
                paths: vec![first.path().to_path_buf()],
            })
            .await;
            let task = create_task(&store, &first, "Watched");
            let query = Read::ViewSelect {
                expression: Some("kind:task state:open".into()),
            };
            let contents = |frame: &serde_json::Value| -> Vec<serde_json::Value> {
                frame["body"]
                    .as_array()
                    .unwrap_or_else(|| panic!("expected a complete Task reading: {frame}"))
                    .iter()
                    .flat_map(|plan| plan["contents"].as_array().unwrap().clone())
                    .collect()
            };
            let mut watch = Client::connect();
            watch.hello(REVISION, REVISION).await;
            let initial = subscribe(&mut watch, "tasks", query.clone()).await;
            assert_eq!(contents(&initial).len(), 1, "{initial}");

            store
                .conn
                .lock()
                .unwrap()
                .execute(
                    "UPDATE tasks SET issue_title='Renamed on Desktop' WHERE id=?1",
                    [task.id.as_str()],
                )
                .unwrap();
            assert_eq!(
                contents(&reading(&mut watch, "tasks").await)[0]["title"],
                "Renamed on Desktop"
            );

            // A Task outside the portfolio is absent, as from Desktop's sidebar.
            create_task(&store, &second, "Elsewhere");
            assert_eq!(contents(&confirmed(&mut watch, "tasks", 11).await).len(), 1);
            change(PortfolioCommand::Add {
                paths: vec![second.path().to_path_buf()],
            })
            .await;
            while contents(&reading(&mut watch, "tasks").await).len() != 2 {}
            assert_eq!(contents(&confirmed(&mut watch, "tasks", 12).await).len(), 2);

            // The one-shot read shares the subscription's query and projection.
            let mut once = Client::connect();
            once.hello(REVISION, REVISION).await;
            let plans = request(&mut once, "once", query).await;
            assert_eq!(plans.as_array().unwrap().len(), 2, "{plans}");
        });
    }

    #[test]
    fn custom_home_watcher_exits_when_home_is_removed() {
        use super::{watch_custom_home, CustomHomeSchedule, ShutdownReason};
        use loopflow_execution::store::home_identity;
        use tokio::sync::Notify;

        let home = tempfile::tempdir().unwrap();
        let home_path = home.path().to_path_buf();
        let initial = home_identity(&home_path);
        let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
        let _connected_client = slots.clone().try_acquire_owned().unwrap();
        let activity = Arc::new(Notify::new());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let reason = runtime.block_on(async move {
            let watcher = tokio::spawn(watch_custom_home(
                home_path,
                initial,
                slots,
                None,
                activity,
                CustomHomeSchedule {
                    check_every: Duration::from_secs(60),
                    idle_timeout: Duration::from_secs(60),
                    execution_check_every: Duration::from_secs(60),
                },
                |_| true,
            ));
            tokio::time::sleep(Duration::from_millis(60)).await;
            assert!(!watcher.is_finished());
            drop(home);
            // Kernel home-removal watch exits well before the 60 s fallback timer.
            tokio::time::timeout(Duration::from_secs(2), watcher)
                .await
                .expect("watcher should exit when home is removed")
                .unwrap()
        });
        assert_eq!(reason, ShutdownReason::HomeRemoved);
    }

    #[test]
    fn custom_home_watcher_exits_idle_while_the_store_keeps_being_written() {
        use super::{watch_custom_home, CustomHomeSchedule, ShutdownReason};
        use loopflow_execution::store::home_identity;
        use tokio::sync::Notify;

        let home = tempfile::tempdir().unwrap();
        let home_path = home.path().to_path_buf();
        let initial = home_identity(&home_path);
        let wal = home_path.join("loopflow.db-wal");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let reason = runtime.block_on(async move {
            let watcher = tokio::spawn(watch_custom_home(
                home_path,
                initial,
                Arc::new(Semaphore::new(MAX_CONNECTIONS)),
                None,
                Arc::new(Notify::new()),
                CustomHomeSchedule {
                    check_every: Duration::from_millis(15),
                    idle_timeout: Duration::from_millis(120),
                    execution_check_every: Duration::from_millis(15),
                },
                |_| false,
            ));
            // The owner poll's scope checks write the store with no work running.
            let writes = tokio::spawn(async move {
                let mut wal_len = 0;
                loop {
                    wal_len = wal_len % 7 + 1;
                    std::fs::write(&wal, vec![0; wal_len]).unwrap();
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            });
            let reason = tokio::time::timeout(Duration::from_secs(2), watcher)
                .await
                .expect("store writes alone must not keep the server")
                .unwrap();
            writes.abort();
            reason
        });
        assert_eq!(reason, ShutdownReason::Idle);
    }

    #[test]
    fn custom_home_watcher_waits_for_clients_and_unfinished_execution_before_idle_exit() {
        use super::{watch_custom_home, CustomHomeSchedule, ShutdownReason};
        use loopflow_execution::store::home_identity;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use tokio::sync::Notify;

        let home = tempfile::tempdir().unwrap();
        let home_path = home.path().to_path_buf();
        let initial = home_identity(&home_path);
        let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
        let client = slots.clone().try_acquire_owned().unwrap();
        let activity = Arc::new(Notify::new());
        let busy = Arc::new(AtomicBool::new(true));
        let busy_check = busy.clone();
        let checks = Arc::new(AtomicUsize::new(0));
        let checks_count = checks.clone();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let reason = runtime.block_on(async move {
            let watcher = tokio::spawn(watch_custom_home(
                home_path,
                initial,
                slots,
                None,
                activity.clone(),
                CustomHomeSchedule {
                    check_every: Duration::from_millis(15),
                    idle_timeout: Duration::from_millis(120),
                    execution_check_every: Duration::from_millis(15),
                },
                move |_| {
                    checks_count.fetch_add(1, Ordering::Relaxed);
                    busy_check.load(Ordering::Relaxed)
                },
            ));
            // Connected client keeps the server alive past idle_timeout without polling the store.
            tokio::time::sleep(Duration::from_millis(160)).await;
            assert!(!watcher.is_finished());
            assert_eq!(checks.load(Ordering::Relaxed), 0);
            drop(client);
            activity.notify_one();
            // Unfinished Graph or agent keeps the server alive past idle_timeout.
            tokio::time::sleep(Duration::from_millis(160)).await;
            assert!(!watcher.is_finished());
            busy.store(false, Ordering::Relaxed);
            // Wait until the watcher observes idle, then verify it does NOT poll repeatedly while idle.
            tokio::time::sleep(Duration::from_millis(30)).await;
            let checks_at_idle = checks.load(Ordering::Relaxed);
            let reason = tokio::time::timeout(Duration::from_secs(2), watcher)
                .await
                .expect("watcher should exit once idle")
                .unwrap();
            assert!(
                checks.load(Ordering::Relaxed) <= checks_at_idle + 2,
                "idle watcher should only confirm store at deadline, not poll every tick"
            );
            reason
        });
        assert_eq!(reason, ShutdownReason::Idle);
    }
}

#[cfg(test)]
#[path = "subscription_measurement.rs"]
pub(super) mod subscription_measurement;
