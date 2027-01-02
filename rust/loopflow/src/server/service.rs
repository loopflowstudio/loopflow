//! One session per connection: hello, welcome, then requests multiplexed by id
//! until the client closes. Admitted work finishes even when its answer is lost.
//! All carriers dispatch through one server after their own admission. Only
//! the private Unix socket grants local authority.
use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{ready, Poll};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result};
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{mpsc, watch, Notify, Semaphore};
use tokio::task::{AbortHandle, JoinSet};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;
use tokio_util::codec::{Framed, LinesCodec, LinesCodecError};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use super::answers::{Answer, Remembered};
use super::catalog::{self, Callers, Effect, OperationSpec, PeerContext, Replay, Runs};
use super::outbox::{Outbox, Reservation, MAX_OPEN, MAX_RETAINED, MAX_WRITES};
use super::peers::PeerPool;
use super::readiness::WorkProbe;
use super::remote::Control;
use super::subscriptions::{Member, SubscriptionOrigin, Subscriptions};
use super::ticket::{Admission, Purpose, RedeemOutcome, Tickets, UploadedRequest};
use super::wire::{
    ClientIdentity, ClientMessage, ConnectedClient, Limits, Operation, ServerMessage,
    ServerOperation, SessionAttached, SessionStarted, Status, Welcome, MAX_BULK, MAX_CONNECTIONS,
    MAX_MESSAGE, MIN_REVISION, REVISION, TICKET_LIFETIME,
};
use crate::lf::commands::read::Read;
use crate::lf::commands::write::{WriteContext, WriteResult};
use loopflow_execution::engine::{Error, ErrorCode};
use loopflow_execution::installation::server::{start_mode, StartMode, HELD};
use loopflow_execution::machine::client::PeerScope;
use loopflow_execution::store::opening::{open_read_only_validated, open_sqlite};
use loopflow_execution::transport::registry::Registry;
use loopflow_model::durable::{Machine, RepositoryId};
use loopflow_storage::sqlite::SqliteStore;

/// How long a connection has to send its first message.
const FIRST_MESSAGE: Duration = Duration::from_secs(5);
/// How long a client has to take a message before its connection ends.
const SEND: Duration = Duration::from_secs(5);
/// How long a ticketed connection has to carry its one large message.
const BULK: Duration = Duration::from_secs(120);
/// Answers waiting for one connection's socket.
const QUEUE: usize = 64;
/// Starts use the blocking pool and may themselves need it for checkout
/// setup and provider callbacks.
const MAX_SESSION_STARTS: usize = 4;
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
const SHUTDOWN_DRAIN: Duration = Duration::from_secs(5);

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
    plan: Option<super::plan_sync::Handle>,
    pub(super) loopback: Result<Arc<super::loopback::Handle>, String>,
}

/// State shared by every carrier for one running server.
pub(super) struct Server {
    mode: StartMode,
    socket: PathBuf,
    work: WorkProbe,
    instance: Arc<str>,
    executable_sha256: String,
    pub(super) identity: Identity,
    slots: Arc<Semaphore>,
    session_starts: Arc<Semaphore>,
    listed: Mutex<HashMap<String, ClientState>>,
    peers: Arc<PeerPool>,
    pub(super) tickets: Arc<Tickets>,
    subscriptions: Arc<Subscriptions>,
    hosted: Arc<super::HostedSessions>,
    pub(super) stop: CancellationToken,
    pub(super) sessions: TaskTracker,
}

impl Server {
    fn new(
        mode: StartMode,
        instance: Arc<str>,
        executable_sha256: String,
        terminals: Option<Arc<Registry>>,
        socket: PathBuf,
        work: WorkProbe,
    ) -> Arc<Self> {
        let hosted = Arc::new(super::HostedSessions {
            terminals,
            ..Default::default()
        });
        Arc::new(Self {
            mode,
            instance,
            executable_sha256,
            socket,
            work,
            subscriptions: Arc::new(Subscriptions::new(hosted.clone())),
            hosted,
            identity: Identity::default(),
            slots: Arc::new(Semaphore::new(MAX_CONNECTIONS)),
            session_starts: Arc::new(Semaphore::new(MAX_SESSION_STARTS)),
            listed: Mutex::default(),
            peers: Arc::default(),
            tickets: Arc::default(),
            stop: CancellationToken::new(),
            sessions: TaskTracker::new(),
        })
    }

    fn protocol_status(&self) -> Status {
        Status {
            revision: REVISION,
            min_revision: MIN_REVISION,
            instance: self.instance.to_string(),
            executable_sha256: self.executable_sha256.clone(),
            clients: connected(self),
        }
    }

    async fn readiness(&self) -> super::wire::Readiness {
        let work = self.work.read().await;
        super::wire::Readiness {
            status: self.protocol_status(),
            work,
        }
    }

    async fn status(&self) -> loopflow_execution::machine::client::Status {
        loopflow_execution::machine::client::Status::from_readiness(
            self.socket.clone(),
            self.readiness().await,
        )
    }

    #[cfg(test)]
    pub(super) fn fixture() -> Arc<Self> {
        Self::new(
            StartMode::Normal,
            "incarnation".into(),
            "fixture".into(),
            None,
            "machine.sock".into(),
            WorkProbe::checking(|| Ok(())),
        )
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
    server: &'a Arc<Server>,
    id: String,
    /// Another Machine connected: its operations run here.
    machine: bool,
    _permit: tokio::sync::SemaphorePermit<'a>,
    outbox: Outbox,
    open: Arc<Semaphore>,
}

impl<'a> Listed<'a> {
    fn new(
        server: &'a Arc<Server>,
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

pub(super) fn watch_reader_floor(
    path: &std::path::Path,
) -> (loopflow_storage::ReaderFloorGuard, CancellationToken) {
    let stale = CancellationToken::new();
    let signal = stale.clone();
    let guard = loopflow_storage::watch_reader_floor(path, move || signal.cancel());
    (guard, stale)
}

pub(super) async fn run(
    home: PathBuf,
    path: PathBuf,
    custom_home: bool,
    home_identity: Option<(u64, u64)>,
) -> Result<ShutdownReason> {
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let executable_sha256 =
        loopflow_execution::installation::file_sha256(&std::env::current_exe()?)?;
    // Check under the admission lock, before touching the socket or store.
    loopflow_execution::installation::authorize_server_start(&executable_sha256)?;
    loopflow_storage::instrumentation::enable_request_tracing();
    let mode = start_mode(&home)?;
    // Register before any worker can observe an upgrade, including callers
    // that turn store errors into wire messages before returning.
    let (_reader_floor, stale) = watch_reader_floor(&loopflow_execution::store::default_db_path());
    let normal = mode == StartMode::Normal;
    let observations = loopflow_execution::observe::Cache::shared();
    let _transcripts = normal.then(|| loopflow_execution::transcript::watch::watch(&observations));
    let environment = normal.then(loopflow_execution::os_process::MachineEnvironment::snapshot);
    if path.exists() {
        std::fs::remove_file(&path)?;
    }
    let listener = UnixListener::bind(&path)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    let instance: Arc<str> = uuid::Uuid::new_v4().to_string().into();
    let (remote_control, remote_requests) = mpsc::channel(8);
    let (terminals, loopback) = if let Some(environment) = environment {
        let loopback = super::loopback::Loopback::bind(&path)
            .await
            .inspect_err(|error| tracing::warn!(%error, "Browser review pages are unavailable"))
            .map_err(|error| format!("{error:#}"));
        super::maintenance::start();
        super::pr_resync::start();
        // Covers a hand-edited file, and a `config set` that ran before the store existed.
        if let Err(error) = loopflow_execution::store::copy_public_name() {
            tracing::warn!(%error, "machine.public was not copied into the store");
        }
        tokio::spawn(loopflow_execution::ops::tracker_events::watch_owned_work(
            None,
        ));
        // Held terminals keep running in their holders whether or not this server
        // can host them; without a registry their views wait for the next server.
        let terminals = Registry::open(&executable_sha256, environment)
            .inspect_err(|error| {
                tracing::error!(%instance, %error, "Held terminals are not hosted by this server");
            })
            .ok();
        (terminals, loopback)
    } else {
        (None, Err(HELD.to_owned()))
    };
    let server = Server::new(
        mode,
        instance.clone(),
        executable_sha256,
        terminals,
        path.clone(),
        WorkProbe::new(home.clone(), observations),
    );
    let plan = if normal {
        super::recovery::start(server.hosted.clone(), server.stop.clone());
        super::plan_sync::start(server.stop.clone())
            .inspect_err(
                |error| tracing::warn!(%error, "plan synchronization worker did not start"),
            )
            .ok()
    } else {
        None
    };
    let (loopback_server, loopback_handle) = match loopback {
        Ok((listener, handle)) => (Some(listener), Ok(handle)),
        Err(error) => (None, Err(error)),
    };
    let local_authority = LocalAuthority {
        remote: remote_control,
        plan: plan.clone(),
        loopback: loopback_handle,
    };
    tokio::spawn(server.identity.clone().read_until_known(move || {
        loopflow_execution::journal::request::isolate(|| {
            let machine = match mode {
                StartMode::Normal => loopflow_execution::runtime::block_on(
                    loopflow_execution::machine::connection::local_machine(),
                )?,
                StartMode::Held => {
                    let store = loopflow_execution::store::read_existing_registry()?
                        .context("Machine registry is unavailable")?;
                    loopflow_execution::store::machines::local_machine(&store.sqlite)?
                }
            };
            Ok(serde_json::to_value(machine)?)
        })
    }));
    let remote = async {
        if !normal {
            server.stop.cancelled().await;
            return Ok(());
        }
        super::remote::manage(super::mobile::configured(), remote_requests, server.clone()).await
    };
    tokio::pin!(remote);
    let client_activity = Arc::new(Notify::new());
    let lifetime = {
        let slots = server.slots.clone();
        let terminals = server.hosted.terminals.clone();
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
    tracing::info!(%instance, ?mode, socket = %path.display(), "Loopflow server ready");
    let shutdown = || {
        let deadline = tokio::time::Instant::now() + SHUTDOWN_DRAIN;
        server.stop.cancel();
        server.sessions.close();
        ShutdownReason::Terminated { deadline }
    };
    let reason = tokio::select! {
        biased;
        _ = terminate.recv() => shutdown(),
        _ = stale.cancelled() => {
            tracing::warn!("Server cannot read the upgraded store. Held terminals keep running. Run `lf install server` to start the installed build.");
            shutdown()
        },
        reason = lifetime => reason,
        result = &mut remote => {
            result?;
            ShutdownReason::ListenerEnded
        },
        result = async {
            match loopback_server {
                Some(listener) => listener.run(server.clone()).await,
                None => std::future::pending().await,
            }
        } => {
            result?;
            ShutdownReason::ListenerEnded
        },
        _ = server.peers.clone().expiring() => unreachable!("peer expiry runs until shutdown"),
        _ = server.tickets.expiring() => unreachable!("ticket expiry runs until shutdown"),
        result = local(listener, server.clone(), local_authority, client_activity) => {
            result?;
            ShutdownReason::ListenerEnded
        },
    };
    let _ = std::fs::remove_file(&path);
    match reason {
        // lf.log would recreate the removed home; stderr is already open.
        ShutdownReason::HomeRemoved => {
            eprintln!(
                "Custom-home Loopflow server exiting: its home was removed (instance {instance})"
            );
            loopflow_execution::installation::server::retire_self_if_registered();
        }
        ShutdownReason::Idle => {
            tracing::info!(%instance, "Custom-home Loopflow server exiting after idling");
        }
        ShutdownReason::Terminated { deadline } => {
            let drain = async {
                let plan = async {
                    if let Some(plan) = plan {
                        plan.finish().await;
                    }
                };
                // Keep the remote manager alive while its admitted sessions
                // drain. The local and loopback listeners were dropped above.
                let _ = tokio::join!(remote, server.sessions.wait(), plan);
            };
            if tokio::time::timeout_at(deadline, drain).await.is_err() {
                tracing::info!(%instance, "Loopflow server drain reached its deadline");
            }
        }
        ShutdownReason::ListenerEnded => {}
    }
    Ok(reason)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ShutdownReason {
    HomeRemoved,
    Idle,
    Terminated { deadline: tokio::time::Instant },
    ListenerEnded,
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
    server: &Arc<Server>,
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
    match welcome(&mut lines, server, &Admission::Local).await? {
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
                None,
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
    server: &'a Arc<Server>,
    admission: &Admission,
) -> Result<Greeting<'a>> {
    let first = tokio::time::timeout(FIRST_MESSAGE, carrier.next())
        .await
        .context("no message within five seconds")?
        .context("closed before its first message")?
        .map_err(Into::into)?;
    if server.stop.is_cancelled() {
        return Ok(Greeting::Ended);
    }
    let hello = match serde_json::from_str::<ClientMessage>(&first) {
        Ok(ClientMessage::Hello(hello)) => hello,
        Ok(ClientMessage::Attach { ticket }) if admission != &Admission::Page => {
            return Ok(Greeting::Ticket(ticket));
        }
        Ok(ClientMessage::Status) if admission != &Admission::Page => {
            send(carrier, &ServerMessage::Status(server.protocol_status())).await?;
            return Ok(Greeting::Ended);
        }
        Ok(ClientMessage::Readiness) if admission != &Admission::Page => {
            send(carrier, &ServerMessage::Readiness(server.readiness().await)).await?;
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
            send(carrier, &malformed_message(parse)).await?;
            return Ok(Greeting::Ended);
        }
    };
    let Some(revision) = super::wire::compatible_revision(hello.revision, hello.min_revision)
    else {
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
    finite: bool,
}

/// What a request or subscription asks the session to start.
enum Start {
    Request(Operation, Option<String>),
    Subscribe(Read, Option<String>),
}

impl Start {
    fn spec(&self) -> &'static OperationSpec {
        match self {
            Self::Request(operation, ..) => operation.spec(),
            Self::Subscribe(read, ..) => catalog::of(read),
        }
    }

    // Effect::Read includes Git, harness probes and writable store opens.
    // Subscriptions and operations outside this set stay off during verification.
    fn verification_read(&self) -> bool {
        match self {
            Start::Request(
                Operation::Read(query)
                | Operation::Measured(super::wire::MeasuredOperation::Read { query }),
                _,
            ) => matches!(
                query,
                Read::WorkList { .. }
                    | Read::MachinesState { .. }
                    | Read::MachineStateGet { .. }
                    | Read::MachineDoctor {}
                    | Read::WorkspaceList { .. }
                    | Read::SessionInventory {
                        finished: false,
                        ..
                    }
                    | Read::ConfigShow { .. }
                    | Read::ConfigCatalog {} // install's promoted-server probe
                    | Read::ServerStatus {}
            ),
            Start::Request(Operation::Server(ServerOperation::ServerDiagnostics {}), _) => true,
            _ => false,
        }
    }
}

/// Where a connection's operations run.
#[derive(Debug)]
enum Origin {
    /// A client on this Machine: a write for Work another Machine runs is
    /// sent there.
    Local {
        peers: Option<Arc<PeerPool>>,
        subscriptions: Arc<Subscriptions>,
    },
    /// Operations arriving from another Machine are never forwarded.
    Peer(PeerScope),
}

/// Check the carrier before applying the operation's peer requirements.
fn admit(spec: &OperationSpec, local_authority: bool, origin: &Origin) -> Result<(), Error> {
    let allowed = spec.callers;
    let local = allowed.includes(Callers::LOCAL);
    let peer = allowed.includes(Callers::PEER);
    let private = local_authority
        && match origin {
            Origin::Local { .. } => local,
            Origin::Peer(PeerScope::Resident) => peer,
            Origin::Peer(_) => false,
        };
    if !allowed.includes(Callers::CLIENT) && !private {
        let from = match (local, peer) {
            (true, true) => "the local socket or the Machine connection",
            (true, false) => "this Machine's local socket",
            _ => "the Machine connection over SSH",
        };
        return Err(Error::new(
            ErrorCode::Invalid,
            format!("{} is only admitted from {from}", spec.kind),
        ));
    }
    let Origin::Peer(scope) = origin else {
        return Ok(());
    };
    let refusal = match scope {
        _ if spec.runs == Runs::AllMachines => "An all-Machines read needs a local client",
        PeerScope::Resident => match spec.peer_context {
            PeerContext::Resident => return Ok(()),
            PeerContext::Repository => "another Machine's read must carry its repository",
            PeerContext::Sender => "another Machine's request must carry its sender",
        },
        PeerScope::Repository(_) if spec.effect != Effect::Read => "peer_read requires a read",
        PeerScope::Sender(_) if spec.effect != Effect::Write => "peer_request requires a write",
        _ => return Ok(()),
    };
    Err(Error::new(ErrorCode::Invalid, refusal))
}

/// Run a peer's read in this Machine's checkout of the sender's repository.
pub(super) fn place_peer_read(mut read: Read, repository: &RepositoryId) -> Result<Read, Error> {
    if matches!(&read, Read::MemoryList { repository: requested, .. } if requested != repository) {
        return Err(Error::new(
            ErrorCode::Invalid,
            "Memory belongs to another repository",
        ));
    }
    if let Some(work) = read.routing_work() {
        crate::lf::commands::work_route::require_peer_task(repository, work)
            .map_err(unavailable)?;
    }
    if catalog::of(&read).runs == Runs::OnWork {
        if let Some(machine) = read.pinned_machine() {
            crate::lf::commands::work_route::require_local_machine(machine).map_err(unavailable)?;
        }
    }
    if let Some(workspace) = read.workspace_id() {
        crate::lf::commands::work_route::require_peer_workspace(repository, workspace)
            .map_err(unavailable)?;
    }
    if let Read::WorkShow { work_id }
    | Read::WorkReview { work_id, .. }
    | Read::WorkReviewPage { work_id, .. }
    | Read::WorkReviewPr { work_id, .. }
    | Read::WorkLinkList { work_id } = &read
    {
        crate::lf::commands::work_route::require_peer_work(repository, work_id)
            .map_err(unavailable)?;
    }
    if let Some(directory) = read.directory_mut() {
        *directory = crate::lf::commands::work_route::repository_path(repository)
            .map_err(|error| Error::refused(&error, ErrorCode::NotFound))?;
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
    page: Option<std::sync::Weak<super::loopback::PageGrant>>,
    mut queue: mpsc::Receiver<super::outbox::Frame>,
) -> Result<()> {
    let Server {
        instance,
        tickets,
        hosted,
        subscriptions,
        stop,
        sessions,
        ..
    } = listed.server.as_ref();
    let held = listed.server.mode == StartMode::Held;
    let peers = (!held).then_some(&listed.server.peers);
    let terminals = &hosted.terminals;
    let _session = sessions.token();
    let outgoing = listed.outbox.clone();
    let open = listed.open.clone();
    let writes = Arc::new(Semaphore::new(MAX_WRITES));
    // Requests that arrived on a ticketed connection join this session's.
    let (uploads, mut uploaded) = mpsc::channel::<(UploadedRequest, Arc<Reservation>)>(QUEUE);
    // Dropping the set aborts every answer still pending; admitted blocking
    // work finishes on its worker. IDs stay reserved until final delivery.
    let mut tasks: JoinSet<()> = JoinSet::new();
    let mut inflight: HashMap<String, Inflight> = HashMap::new();
    let mut draining = false;
    loop {
        if !draining && stop.is_cancelled() {
            draining = true;
            inflight.retain(|_, entry| {
                if !entry.finite {
                    entry.task.abort();
                }
                entry.finite
            });
        }
        if draining && tasks.is_empty() {
            return Ok(());
        }
        let (message, mut uploaded_reservation) = tokio::select! {
            _ = stop.cancelled(), if !draining => continue,
            incoming = lines.next(), if !draining => {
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
                            send(lines, &malformed_message(parse)).await?;
                            return Ok(());
                        }
                    },
                }
            }
            Some((message, reservation)) = uploaded.recv(), if !draining => match message {
                Ok(message) => (message, Some(reservation)),
                Err((id, refusal)) => {
                    send(lines, &ServerMessage::error(Some(id), refusal)).await?;
                    continue;
                }
            },
            Some(frame) = queue.recv() => {
                let Some(entry) = inflight.get(&frame.id).filter(|entry| Some(entry.task.id()) == frame.task) else { continue; };
                let complete = frame.complete || (frame.response && entry.checkpoints.is_none());
                deliver_or_spill(lines, &frame.id, frame.line, &admission, tickets, frame.reservation).await?;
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
        if stop.is_cancelled() {
            continue;
        }
        let (id, start, scope) = match message {
            ClientMessage::Request {
                id,
                operation,
                idempotency_key,
            } => (
                id,
                Start::Request(operation, idempotency_key),
                PeerScope::Resident,
            ),
            ClientMessage::PeerRequest {
                id,
                operation,
                sender,
                idempotency_key,
            } => (
                id,
                Start::Request(operation, idempotency_key),
                PeerScope::Sender(sender),
            ),
            ClientMessage::PeerRead {
                id,
                operation,
                repository,
            } => (
                id,
                Start::Request(operation, None),
                PeerScope::Repository(repository),
            ),
            ClientMessage::Subscribe {
                id,
                operation,
                resume,
            } => (id, Start::Subscribe(operation, resume), PeerScope::Resident),
            ClientMessage::PeerSubscribe {
                id,
                operation,
                resume,
                repository,
            } => (
                id,
                Start::Subscribe(operation, resume),
                PeerScope::Repository(repository),
            ),
            ClientMessage::Mark { id, mark } => {
                match inflight
                    .get(&id)
                    .and_then(|entry| entry.checkpoints.as_ref())
                {
                    Some(checkpoints) => {
                        checkpoints.checkpoint(mark);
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
            ClientMessage::Hello(_)
            | ClientMessage::Status
            | ClientMessage::Readiness
            | ClientMessage::Attach { .. } => {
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
        if let Some(page) = &page {
            let allowed = matches!(&start, Start::Request(operation, _)
                if matches!(scope, PeerScope::Resident) && !listed.machine && page.upgrade().is_some_and(|grant| grant.allows(operation)));
            if !allowed {
                send(
                    lines,
                    &error(
                        Some(id),
                        ErrorCode::Invalid,
                        "Request is outside this page grant",
                    ),
                )
                .await?;
                continue;
            }
        }
        // A peer's request carries its own settings and secrets into what it
        // launches; only SSH to the private socket proves who the peer is.
        if (listed.machine && local_authority.is_none())
            || (!listed.machine && !matches!(scope, PeerScope::Resident))
        {
            let message = "Another Machine connects over SSH";
            send(lines, &error(Some(id), ErrorCode::Invalid, message)).await?;
            continue;
        }
        let spec = start.spec();
        if matches!(&start, Start::Request(_, Some(_))) && spec.replay != Replay::IdempotencyKey {
            let message = format!("{} takes no idempotency_key; send null", spec.kind);
            send(lines, &error(Some(id), ErrorCode::Invalid, message)).await?;
            continue;
        }
        if held && (listed.machine || !start.verification_read()) {
            send(lines, &error(Some(id), ErrorCode::Unavailable, HELD)).await?;
            continue;
        }
        let origin = if listed.machine {
            Origin::Peer(scope)
        } else {
            Origin::Local {
                peers: peers.cloned(),
                subscriptions: subscriptions.clone(),
            }
        };
        if let Err(refusal) = admit(spec, local_authority.is_some(), &origin) {
            send(lines, &ServerMessage::error(Some(id), refusal)).await?;
            continue;
        }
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
        let finite = !matches!(
            &start,
            Start::Subscribe(..)
                | Start::Request(Operation::Server(ServerOperation::PlanWatch { .. }), ..)
        );
        let (task, checkpoints) = match start {
            Start::Request(
                Operation::Server(operation @ ServerOperation::SessionOpen { .. }),
                _,
            ) => {
                let (request_id, outgoing, terminals, uploaded_reservation) = (
                    id.clone(),
                    outgoing.clone(),
                    terminals.clone(),
                    uploaded_reservation.take(),
                );
                // SSH peers enter through the same-user socket too.
                let local_placement =
                    local_authority.is_some() && matches!(origin, Origin::Local { .. });
                let session_starts = listed.server.session_starts.clone();
                let task = tasks.spawn(async move {
                    let Some(reservation) =
                        reserve_answer(&outgoing, uploaded_reservation, (slot, None)).await
                    else {
                        return;
                    };
                    let id = request_id.clone();
                    let (updates, mut progress) = tokio::sync::mpsc::channel(16);
                    let report = move |step: String| {
                        // Task requests can contain controls and exceed a control frame.
                        let step: String = step
                            .chars()
                            .filter(|ch| !ch.is_control())
                            .take(4096)
                            .collect();
                        let _ = updates.try_send(step);
                    };
                    let startup = reservation.clone();
                    let start = async move {
                        match place_server_operation(operation, &origin).await {
                            Err(refusal) => ServerMessage::error(Some(request_id), refusal),
                            Ok(Placement::Peer(peer)) => {
                                answered(request_id, peer.send(startup, report).await)
                            }
                            Ok(Placement::Here(ServerOperation::SessionOpen {
                                session_id: session,
                                request,
                                rows,
                                cols,
                                settings,
                                placement,
                                take_over,
                                ..
                            })) => {
                                let start = super::session_runtime::Start {
                                    session,
                                    request,
                                    rows,
                                    cols,
                                    settings,
                                    placement: placement.filter(|_| local_placement),
                                    take_over,
                                };
                                start_session(request_id, terminals, session_starts, start, report)
                                    .await
                            }
                            Ok(Placement::Here(_)) => {
                                unreachable!("only session.open reports startup")
                            }
                        }
                    };
                    tokio::pin!(start);
                    reservation.batch();
                    let message = loop {
                        tokio::select! {
                            update = progress.recv() => {
                                let Some(step) = update else { break start.await };
                                let message = ServerMessage::Progress { id: id.clone(), step };
                                if outgoing.deliver(message, reservation.clone()).await.is_err() {
                                    return;
                                }
                            }
                            answer = &mut start => break answer,
                        }
                    };
                    while let Ok(step) = progress.try_recv() {
                        let message = ServerMessage::Progress {
                            id: id.clone(),
                            step,
                        };
                        if outgoing
                            .deliver(message, reservation.clone())
                            .await
                            .is_err()
                        {
                            return;
                        }
                    }
                    let _ = outgoing.deliver(message, reservation).await;
                });
                (task, None)
            }
            Start::Request(
                Operation::Server(
                    operation @ (ServerOperation::SessionAttach { .. }
                    | ServerOperation::WorkspaceShellStart { .. }
                    | ServerOperation::WorkspaceShellAttach { .. }
                    | ServerOperation::WorkspaceShellClose { .. }),
                ),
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
                    let message = match place_server_operation(operation, &origin).await {
                        Err(refusal) => ServerMessage::error(Some(request_id), refusal),
                        Ok(Placement::Peer(peer)) => {
                            let answer = match peer.operation {
                                ServerOperation::SessionAttach { .. }
                                | ServerOperation::WorkspaceShellAttach { .. } => {
                                    peer.attach(reservation.clone(), &tickets, &admission).await
                                }
                                _ => peer.send(reservation.clone(), |_| {}).await,
                            };
                            answered(request_id, answer)
                        }
                        Ok(Placement::Here(ServerOperation::SessionAttach {
                            session_id: session,
                            terminal_id,
                            ..
                        })) => attach_here(
                            request_id,
                            session,
                            terminal_id,
                            terminals.as_deref(),
                            &tickets,
                            &admission,
                        ),
                        Ok(Placement::Here(shell)) => {
                            shell_here(request_id, shell, terminals, &tickets, &admission).await
                        }
                    };
                    let _ = outgoing.deliver(message, reservation).await;
                });
                (task, None)
            }
            Start::Request(Operation::Server(ServerOperation::RequestUpload { bytes }), _) => {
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
            Start::Request(Operation::Server(ServerOperation::PlanWatch { since }), _) => {
                let Some(plan) = local_authority
                    .as_ref()
                    .and_then(|authority| authority.plan.clone())
                else {
                    send(
                        lines,
                        &error(
                            Some(id),
                            ErrorCode::Unavailable,
                            "plan synchronization worker is unavailable",
                        ),
                    )
                    .await?;
                    continue;
                };
                let (request_id, outgoing) = (id.clone(), outgoing.clone());
                let task = tasks.spawn(async move {
                    let changed = plan.changed(since).await;
                    // An idle watch holds a request slot but no answer budget.
                    let Some(reservation) =
                        reserve_answer(&outgoing, uploaded_reservation, (slot, None)).await
                    else {
                        return;
                    };
                    let message = match changed {
                        Ok(sequence) => response(request_id, serde_json::json!(sequence)),
                        Err(failure) => ServerMessage::error(Some(request_id), failure),
                    };
                    let _ = outgoing.deliver(message, reservation).await;
                });
                (task, None)
            }
            Start::Subscribe(query, resume) => {
                let peer = match origin {
                    Origin::Peer(PeerScope::Repository(repository)) => {
                        SubscriptionOrigin::Repository(repository)
                    }
                    Origin::Peer(PeerScope::Sender(_)) => {
                        unreachable!("subscriptions never carry a sender")
                    }
                    Origin::Peer(PeerScope::Resident) => SubscriptionOrigin::ResidentPeer,
                    Origin::Local { .. } => SubscriptionOrigin::Local,
                };
                let scope = serde_json::to_vec(&(instance.as_ref(), &peer, &query))?;
                let (member, delivery) = match subscriptions.join(&id, query, peer) {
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
                (task, Some(member))
            }
            Start::Request(operation, named) => {
                let write = if spec.effect == Effect::Write {
                    let Ok(write) = writes.clone().try_acquire_owned() else {
                        send(lines, &busy(&id, "writes", MAX_WRITES)).await?;
                        continue;
                    };
                    Some(write)
                } else {
                    None
                };
                let (request_id, server, outgoing, local_authority) = (
                    id.clone(),
                    listed.server.clone(),
                    outgoing.clone(),
                    local_authority.clone(),
                );
                let uploaded_reservation = uploaded_reservation.take();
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
                        named,
                        server,
                        outgoing,
                        reservation,
                        local_authority,
                    )
                    .await;
                });
                (task, None)
            }
        };
        inflight.insert(
            id,
            Inflight {
                task,
                checkpoints,
                finite,
            },
        );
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

async fn start_session(
    id: String,
    terminals: Option<Arc<Registry>>,
    session_starts: Arc<Semaphore>,
    start: super::session_runtime::Start,
    progress: impl Fn(String) + Send + Sync + 'static,
) -> ServerMessage {
    let Some(terminals) = terminals else {
        return ServerMessage::error(Some(id), no_held_terminals());
    };
    let permit = session_starts
        .acquire_owned()
        .await
        .expect("start admission stays open");
    let result = loopflow_execution::journal::request::spawn_blocking(move || {
        let _permit = permit;
        super::session_runtime::start(&terminals, start, &progress)
    })
    .await;
    match result {
        Ok(Ok(terminal_id)) => ServerMessage::Response {
            id,
            trace_id: loopflow_model::id::TraceId::default(),
            result: serde_json::to_value(SessionStarted { terminal_id })
                .expect("a terminal ID serializes"),
            revisions: None,
        },
        Ok(Err(error)) => {
            ServerMessage::error(Some(id), Error::refused(&error, ErrorCode::Unavailable))
        }
        Err(join) => ServerMessage::error(Some(id), Error::outcome_unknown(&join.into())),
    }
}

/// The catalog has already routed the shell to its Workspace's Machine.
async fn shell_here(
    id: String,
    shell: ServerOperation,
    terminals: Option<Arc<Registry>>,
    tickets: &Tickets,
    admission: &Admission,
) -> ServerMessage {
    // What the shell here answered; an attach is answered with a ticket.
    enum Shell {
        Started(loopflow_model::id::TerminalId),
        Running(loopflow_model::id::TerminalId),
        Closed,
    }
    let answer = tokio::task::spawn_blocking(move || -> Result<Shell, Error> {
        use loopflow_execution::desktop::shells::served;
        let workspace = match &shell {
            ServerOperation::WorkspaceShellStart { workspace_id, .. }
            | ServerOperation::WorkspaceShellAttach { workspace_id, .. }
            | ServerOperation::WorkspaceShellClose { workspace_id, .. } => workspace_id,
            _ => unreachable!("only Workspace shell requests reach here"),
        };
        let checkout = loopflow_execution::ops::workspace::live(workspace).map_err(unavailable)?;
        let held = |workspace, shell_id| format!("{workspace}.{shell_id}");
        Ok(match shell {
            ServerOperation::WorkspaceShellStart {
                workspace_id,
                shell_id,
                rows,
                cols,
                bootstrap,
                command,
                ..
            } => {
                let terminals = terminals.ok_or_else(no_held_terminals)?;
                let shell = held(workspace_id, shell_id);
                Shell::Started(served::start(
                    &terminals, checkout, &shell, rows, cols, &bootstrap, &command,
                )?)
            }
            ServerOperation::WorkspaceShellAttach {
                workspace_id,
                shell_id,
                ..
            } => Shell::Running(served::running(&held(workspace_id, shell_id))?),
            ServerOperation::WorkspaceShellClose {
                workspace_id,
                shell_id,
                ..
            } => {
                served::close(&held(workspace_id, shell_id))?;
                Shell::Closed
            }
            _ => unreachable!("only Workspace shell requests reach here"),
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
        "this server hosts no held terminals; see logs/lf.log and run lf server restart",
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

fn attach_here(
    id: String,
    session: loopflow_model::id::LfSessionId,
    terminal_id: Option<loopflow_model::id::TerminalId>,
    terminals: Option<&Registry>,
    tickets: &Tickets,
    admission: &Admission,
) -> ServerMessage {
    let held = terminals
        .and_then(|terminals| terminals.session_terminal_for(&session, terminal_id.as_ref()));
    // A terminal whose holder has not answered this server yet.
    let pending =
        terminals.and_then(|terminals| terminals.pending_terminal(&session, terminal_id.as_ref()));
    match (terminal_id, held, pending) {
        (wanted, Some(held), _) if wanted.as_ref().is_none_or(|wanted| *wanted == held) => {
            let ticket = tickets.issue(admission.clone(), Purpose::Terminal(held.clone()));
            response(
                id,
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
            Some(id),
            loopflow_execution::transport::registry::waiting(&pending),
        ),
        (None, None, None) => ServerMessage::error(
            Some(id),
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
            Some(id),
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

/// A ticket here bridges to the terminal on the Machine that issued it.
fn wrap_terminal_ticket(
    tickets: &Tickets,
    admission: &Admission,
    machine: Machine,
    requested_at: SystemTime,
    issued: SessionAttached,
) -> Result<SessionAttached, Error> {
    let now = SystemTime::now();
    let local_deadline = now + TICKET_LIFETIME;
    let expires = requested_at
        .checked_add(Duration::from_millis(issued.expires_in_ms))
        .map_or(local_deadline, |upstream| upstream.min(local_deadline));
    let expires_in_ms = expires.duration_since(now).unwrap_or_default().as_millis() as u64;
    if expires_in_ms == 0 {
        return Err(ticket_expired(None));
    }
    let ticket = tickets.issue_until(
        admission.clone(),
        Purpose::RemoteTerminal {
            machine,
            ticket: issued.ticket,
            terminal_id: issued.terminal_id.clone(),
        },
        expires,
    );
    Ok(SessionAttached {
        ticket,
        terminal_id: issued.terminal_id,
        expires_in_ms,
    })
}

fn ticket_expired(ticket: Option<&str>) -> Error {
    let mut data = serde_json::json!({ "reason": "ticket_expired" });
    if let Some(ticket) = ticket {
        data["ticket"] = Value::from(ticket);
    }
    Error::new(ErrorCode::Conflict, "the attach ticket expired").with(data)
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
    expected: &loopflow_model::id::TerminalId,
    expires: SystemTime,
) -> Result<TerminalStream, Error> {
    use loopflow_execution::machine::{client::HANDSHAKE, ssh::Pipe};
    let remaining = || {
        expires
            .duration_since(SystemTime::now())
            .unwrap_or_default()
    };
    if remaining().is_zero() {
        return Err(ticket_expired(None));
    }
    let command = Pipe::command(machine).map_err(|error| unavailable_on(machine, error))?;
    let mut ssh = tokio::process::Command::from(command)
        .kill_on_drop(true)
        .spawn()
        .context("could not start ssh")
        .map_err(|error| unavailable_on(machine, error))?;
    let mut output = ssh.stdout.take().expect("piped SSH stdout");
    let mut input = ssh.stdin.take().expect("piped SSH stdin");
    let mut line =
        serde_json::to_vec(&ClientMessage::Attach { ticket }).expect("attach serializes");
    line.push(b'\n');
    let wait = remaining();
    if wait.is_zero() {
        return Err(ticket_expired(None));
    }
    let answer = tokio::time::timeout(wait.min(HANDSHAKE), async {
        input.write_all(&line).await?;
        let mut answer = Vec::new();
        for _ in 0..MAX_MESSAGE {
            match output.read_u8().await? {
                b'\n' => return anyhow::Ok(answer),
                byte => answer.push(byte),
            }
        }
        anyhow::bail!("peer bridge reply exceeds the control message limit");
    })
    .await;
    let answer = match answer {
        _ if remaining().is_zero() => return Err(ticket_expired(None)),
        Ok(Ok(answer)) => answer,
        Ok(Err(failure)) => return Err(unavailable_on(machine, failure)),
        Err(_) if wait <= HANDSHAKE => return Err(ticket_expired(None)),
        Err(_) => {
            return Err(unavailable_on(
                machine,
                anyhow::anyhow!("its server did not open the terminal bridge in time"),
            ))
        }
    };
    match serde_json::from_slice::<ServerMessage>(&answer)
        .map_err(|error| unavailable_on(machine, error.into()))?
        .accepted()?
    {
        ServerMessage::Bridged { terminal_id } if terminal_id == *expected => {
            Ok(TerminalStream::There {
                _ssh: ssh,
                stream: tokio::io::join(output, input),
            })
        }
        ServerMessage::Bridged { terminal_id } => Err(unavailable_on(
            machine,
            anyhow::anyhow!("peer bridged terminal {terminal_id}, expected {expected}"),
        )),
        _ => Err(unavailable_on(
            machine,
            anyhow::anyhow!("unexpected peer message before bridging"),
        )),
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
    let (purpose, expires) = match tickets.redeem(ticket, admission) {
        RedeemOutcome::Admitted { purpose, expires } => (purpose, expires),
        refused => {
            let error = match refused {
                RedeemOutcome::Expired => ticket_expired(Some(ticket)),
                _ => Error::new(
                    ErrorCode::NotFound,
                    "ticket is unknown, expired or was issued to another connection",
                )
                .with(serde_json::json!({ "ticket": ticket })),
            };
            send(carrier, &ServerMessage::error(None, error)).await?;
            return Ok(None);
        }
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
            ticket: upstream,
            terminal_id,
        } => match bridge_there(&machine, upstream, &terminal_id, expires).await {
            Ok(stream) => {
                send(carrier, &ServerMessage::Bridged { terminal_id }).await?;
                Ok(Some(stream))
            }
            Err(mut refusal) => {
                if refusal.code == ErrorCode::Conflict
                    && refusal
                        .data
                        .as_ref()
                        .is_some_and(|data| data["reason"] == "ticket_expired")
                {
                    refusal = ticket_expired(Some(ticket));
                } else if refusal.code == ErrorCode::NotFound {
                    if let Some(data) = refusal
                        .data
                        .as_mut()
                        .filter(|data| data.get("ticket").is_some())
                    {
                        data["ticket"] = Value::from(ticket);
                    }
                }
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
                Ok(
                    message @ (ClientMessage::Request { .. }
                    | ClientMessage::PeerRequest { .. }
                    | ClientMessage::PeerRead { .. }),
                ) => {
                    // The issuing session may have ended; its answer then has no reader.
                    let _ = requests.send((Ok(message), reservation)).await;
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
                Err(parse) => match refused_plan_version(&line) {
                    Some(refusal) => {
                        let _ = requests.send((Err(refusal), reservation)).await;
                    }
                    None => send(carrier, &malformed_message(parse)).await?,
                },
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
/// `data.kind`; a known kind names the argument or envelope field it refused.
fn refused_operation(line: &str) -> Option<(String, Error)> {
    if let Some(refusal) = refused_plan_version(line) {
        return Some(refusal);
    }
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    let kind_of = value.get("type")?.as_str()?;
    if !matches!(
        kind_of,
        "request" | "subscribe" | "peer_read" | "peer_request" | "peer_subscribe"
    ) {
        return None;
    }
    let id = value.get("id")?.as_str()?.to_owned();
    if id.is_empty() || id.len() > 128 {
        return None;
    }
    let operation = value.get("operation")?;
    let kind = operation.get("kind")?.as_str()?.to_owned();
    // A `subscription` reaches here for any kind that is not a read.
    if matches!(kind_of, "subscribe" | "peer_subscribe")
        && (serde_json::from_value::<crate::lf::commands::write::Write>(operation.clone()).is_ok()
            || serde_json::from_value::<ServerOperation>(operation.clone()).is_ok())
    {
        let refusal = Error::new(
            ErrorCode::Invalid,
            format!("{kind} is not a read, so it has no subscription; send it as a request"),
        );
        return Some((id, refusal.with(serde_json::json!({ "kind": kind }))));
    }
    let refusals = [
        serde_json::from_value::<crate::lf::commands::read::Read>(operation.clone()).err(),
        serde_json::from_value::<crate::lf::commands::write::Write>(operation.clone()).err(),
        serde_json::from_value::<ServerOperation>(operation.clone()).err(),
    ];
    // An operation that decodes leaves the envelope around it at fault.
    let known = if refusals.iter().any(Option::is_none) {
        serde_json::from_str::<ClientMessage>(line).err()
    } else {
        refusals
            .into_iter()
            .flatten()
            .find(|refusal| !refusal.to_string().starts_with("unknown variant"))
    };
    let refusal = match known {
        Some(refusal) => Error::machine(ErrorCode::Invalid, format!("{kind}: {refusal}")),
        None => Error::new(
            ErrorCode::Invalid,
            format!("this server has no operation {kind}; update the selected installation"),
        ),
    };
    Some((id, refusal.with(serde_json::json!({ "kind": kind }))))
}

/// Read only the envelope after decoding fails so even an unknown record shape
/// can get a version refusal. An upload may contain a large page of records.
fn refused_plan_version(line: &str) -> Option<(String, Error)> {
    use super::plan_sync::require_version;
    use loopflow_model::plan::PLAN_PROTOCOL_VERSION;

    #[derive(serde::Deserialize)]
    struct PlanHeader {
        kind: String,
        protocol_version: u32,
    }
    #[derive(serde::Deserialize)]
    struct RequestHeader {
        #[serde(rename = "type")]
        message_type: String,
        id: String,
        operation: PlanHeader,
    }
    let request: RequestHeader = serde_json::from_str(line).ok()?;
    if !matches!(request.message_type.as_str(), "request" | "peer_request")
        || request.id.is_empty()
        || request.id.len() > 128
    {
        return None;
    }
    let version = request.operation.protocol_version;
    let compatibility = match request.operation.kind.as_str() {
        "plan.apply" | "plan.changes" => require_version(PLAN_PROTOCOL_VERSION, version),
        "plan.replica" => require_version(version, PLAN_PROTOCOL_VERSION),
        _ => return None,
    };
    compatibility.err().map(|error| (request.id, error))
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
    idempotency_key: Option<String>,
    server: Arc<Server>,
    outgoing: Outbox,
    reservation: Arc<Reservation>,
    local_authority: Option<LocalAuthority>,
) {
    let instance = &server.instance;
    let hosted = server.hosted.clone();
    #[cfg(test)]
    let completion = tests::take_request_completion(&id);
    let write = operation.spec().effect == Effect::Write;
    let started = Instant::now();
    let trace_id = loopflow_model::id::TraceId::default();
    let measured = matches!(&operation, Operation::Measured(_));
    let answer = match operation {
        Operation::Read(Read::ServerStatus {})
        | Operation::Measured(super::wire::MeasuredOperation::Read {
            query: Read::ServerStatus {},
        }) => {
            let status = server.status().await;
            Answer::read(measured_result(measured, || {
                serde_json::to_value(status).map_err(unavailable)
            }))
        }
        Operation::Server(ServerOperation::SessionBoundary(boundary)) => {
            let local_terminals = local_authority.and_then(|_| hosted.terminals.clone());
            Answer::read(session_boundary(boundary, reservation.clone(), local_terminals).await)
        }
        operation => {
            operate(
                operation,
                origin,
                idempotency_key,
                &id,
                instance,
                &trace_id,
                reservation.clone(),
                local_authority,
                hosted,
            )
            .await
        }
    };
    tracing::debug!(request = %id, %instance, %trace_id, elapsed_ms = started.elapsed().as_millis(), ok = answer.result.is_ok(), "Server request ended");
    let message = match answer.result {
        Ok(result) => ServerMessage::Response {
            id: id.clone(),
            trace_id,
            result,
            revisions: answer.revisions,
        },
        Err(refusal) => {
            tracing::warn!(request = %id, %instance, %trace_id, code = %refusal.code, error = %refusal, "Server request failed");
            ServerMessage::written_error(Some(id.clone()), refusal, answer.revisions)
        }
    };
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

pub(super) fn measured_result<E>(
    measured: bool,
    run: impl FnOnce() -> Result<serde_json::Value, E>,
) -> Result<serde_json::Value, E> {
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
    idempotency_key: Option<String>,
    id: &str,
    instance: &str,
    trace_id: &loopflow_model::id::TraceId,
    reservation: Arc<Reservation>,
    local_authority: Option<LocalAuthority>,
    hosted: Arc<super::HostedSessions>,
) -> Answer {
    let measured = matches!(&operation, Operation::Measured(_));
    let remembered = idempotency_key.map(|key| {
        let peer = match &origin {
            Origin::Peer(PeerScope::Sender(sender)) => Some(&sender.repository),
            _ => None,
        };
        Remembered::new(key, &operation, peer)
    });
    let operation = match operation {
        Operation::Write(change)
        | Operation::Measured(super::wire::MeasuredOperation::Write { change }) => {
            let target = match telemetry(&change) {
                Ok(target) => target,
                Err(error) => return Answer::read(Err(unavailable(error))),
            };
            let (id, instance, trace_id) = (id.to_owned(), instance.to_owned(), trace_id.clone());
            return tokio::task::spawn_blocking(move || {
                let _held = reservation;
                if let Origin::Peer(PeerScope::Sender(sender)) = &origin {
                    if let Err(error) = change.check_peer_steer(sender) {
                        return Answer::read(Err(Error::written(&error)));
                    }
                }
                use crate::lf::commands::write::Write;
                use loopflow_model::contract::SteerTarget;
                let session = match &change {
                    Write::SteerSend {
                        target: SteerTarget::Session { session_id },
                        ..
                    } => Some(session_id.clone()),
                    _ => None,
                };
                let answer = effect(
                    target,
                    remembered.as_ref(),
                    &id,
                    &instance,
                    &trace_id,
                    measured,
                    |context| {
                        let steering = hosted.steering();
                        match origin {
                            Origin::Local { peers, .. } => {
                                let key = context.key;
                                change.run_with(steering, context, |machine, sender, write| {
                                    peers.as_ref().context(HELD)?.save(
                                        machine,
                                        sender,
                                        write,
                                        key.map(str::to_owned),
                                    )
                                })
                            }
                            Origin::Peer(PeerScope::Sender(sender)) => {
                                change.run_here(&sender, steering, context)
                            }
                            Origin::Peer(PeerScope::Resident) => {
                                change.run_resident(steering, context)
                            }
                            Origin::Peer(PeerScope::Repository(_)) => {
                                unreachable!("peer_read rejects writes")
                            }
                        }
                    },
                );
                if answer.result.is_ok() {
                    if let (Some(session), Some(request)) = (session, remembered) {
                        hosted.continuity.clear_sent_draft(&session, &request.key);
                    }
                }
                answer
            })
            .await
            .unwrap_or_else(|join| Answer::read(Err(Error::outcome_unknown(&join.into()))));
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
            hosted,
        )
        .await,
    )
}

enum Placement {
    Here(ServerOperation),
    Peer(Forward),
}

struct Forward {
    peers: Arc<PeerPool>,
    machine: Machine,
    repository: Option<RepositoryId>,
    operation: ServerOperation,
}

impl Forward {
    async fn send(
        self,
        reservation: Arc<Reservation>,
        mut progress: impl FnMut(String) + Send + 'static,
    ) -> Result<Value, Error> {
        tokio::task::spawn_blocking(move || {
            let _held = reservation;
            self.peers.operate(
                &self.machine,
                self.repository,
                &self.operation,
                &mut progress,
            )
        })
        .await
        .map_err(unavailable)?
        .map(|answer| answer.result)
        .map_err(unavailable)
    }

    async fn attach(
        self,
        reservation: Arc<Reservation>,
        tickets: &Tickets,
        admission: &Admission,
    ) -> Result<Value, Error> {
        let machine = self.machine.clone();
        let requested_at = SystemTime::now();
        let answer = self.send(reservation, |_| {}).await?;
        let issued = serde_json::from_value(answer).map_err(unavailable)?;
        let ticket = wrap_terminal_ticket(tickets, admission, machine, requested_at, issued)?;
        Ok(serde_json::to_value(ticket).expect("a ticket serializes"))
    }
}

/// Resolve the address once, off the connection's executor. A peer validates
/// its scope and any ownership pin here, but never follows a route onward.
async fn place_server_operation(
    mut operation: ServerOperation,
    origin: &Origin,
) -> Result<Placement, Error> {
    use crate::lf::commands::work_route;
    use loopflow_execution::machine::task::read_registry;
    use loopflow_model::contract::SteerTarget;
    use loopflow_storage::steer::SteerOwner;
    use ServerOperation::*;

    let spec = catalog::of(&operation);
    if spec.runs == Runs::Here {
        return Ok(Placement::Here(operation));
    }
    let (peers, repository) = match origin {
        Origin::Local { peers, .. } => (peers.clone(), None),
        Origin::Peer(PeerScope::Repository(repo)) => (None, Some(repo.clone())),
        Origin::Peer(PeerScope::Sender(sender)) => (None, Some(sender.repository.clone())),
        Origin::Peer(PeerScope::Resident) => (None, None),
    };
    tokio::task::spawn_blocking(move || -> anyhow::Result<Placement> {
        let local = peers.is_some();
        let resident = |machine| (machine, None);
        let owner = |work: &loopflow_model::id::WorkId| -> anyhow::Result<_> {
            let Some(route) = work_route::route_to(work, None)? else {
                return Ok(None);
            };
            let machine = work_route::owner_machine(&route.machine_id)?;
            let repository = (spec.effect == Effect::Read).then_some(route.repository_id);
            Ok(Some((machine, repository)))
        };
        let peer = match (spec.runs, &mut operation) {
            (
                Runs::OnMachine,
                WorkspaceShellStart {
                    workspace_id,
                    machine,
                    ..
                }
                | WorkspaceShellAttach {
                    workspace_id,
                    machine,
                    ..
                }
                | WorkspaceShellClose {
                    workspace_id,
                    machine,
                    ..
                },
            ) => {
                if let Some(repo) = &repository {
                    work_route::require_peer_workspace(repo, workspace_id)?;
                }
                match machine.take() {
                    Some(id) if local => work_route::explicit_peer(&id)?.map(resident),
                    _ => None,
                }
            }
            (
                Runs::OnSession,
                SessionOpen {
                    session_id,
                    work_id,
                    machine,
                    ..
                }
                | SessionAttach {
                    session_id,
                    work_id,
                    machine,
                    ..
                }
                | SessionRestart {
                    session_id,
                    work_id,
                    machine,
                    ..
                }
                | SessionImageSave {
                    session_id,
                    work_id,
                    machine,
                    ..
                },
            ) => {
                if !local {
                    return Ok(Placement::Here(operation));
                }
                let peer =
                    work_route::terminal_machine(session_id, work_id.as_ref(), machine.take())?;
                if peer.is_some() {
                    *work_id = None;
                    // A Desktop pane belongs only to the originating Machine.
                    if let SessionOpen { placement, .. } = &mut operation {
                        *placement = None;
                    }
                }
                peer.map(resident)
            }
            (
                Runs::OnPinnedWork,
                SessionDraftSet {
                    work_id, machine, ..
                }
                | SessionDraftClaim {
                    work_id, machine, ..
                }
                | SessionReadingHandoff {
                    work_id, machine, ..
                },
            ) => {
                // Leave both fields on the wire so a move in flight is caught.
                if let Some(expected) = machine {
                    if let Some(work) = work_id {
                        work_route::pinned_work_route(work, expected)?;
                    }
                    if local {
                        work_route::explicit_peer(expected)?.map(resident)
                    } else {
                        work_route::require_local_machine(expected)?;
                        None
                    }
                } else if let (true, Some(work)) = (local, work_id) {
                    owner(work)?
                } else {
                    None
                }
            }
            (
                Runs::OnMachineOrWork,
                SessionSteers {
                    work_id, machine, ..
                },
            ) => {
                if let (Some(repo), Some(work)) = (&repository, work_id.as_ref()) {
                    work_route::require_peer_task(repo, work)?;
                }
                match (local, machine.take(), work_id) {
                    (true, Some(id), _) => work_route::explicit_peer(&id)?.map(resident),
                    (true, None, Some(work)) => owner(work)?,
                    _ => None,
                }
            }
            (Runs::OnSteerTarget, SteerPreview { target, machine }) => {
                if let (Some(repo), SteerTarget::Work { work_id }) = (&repository, &*target) {
                    work_route::require_peer_work(repo, work_id)?;
                }
                match (local, machine.take(), target) {
                    (true, Some(id), _) => work_route::explicit_peer(&id)?.map(resident),
                    (true, None, SteerTarget::Work { work_id }) => {
                        let store = read_registry()?.context("Machine registry is absent")?;
                        match store.steer_owner(work_id)? {
                            Some(SteerOwner::Task(_)) => owner(work_id)?,
                            _ => None,
                        }
                    }
                    _ => None,
                }
            }
            _ => unreachable!("server operation address must match its catalog row"),
        };
        Ok(match (peers, peer) {
            (Some(peers), Some((machine, repository))) => Placement::Peer(Forward {
                peers,
                machine,
                repository,
                operation,
            }),
            _ => Placement::Here(operation),
        })
    })
    .await
    .map_err(unavailable)?
    .map_err(unavailable)
}

/// A read or a server operation; writes answer through `effect`.
async fn served(
    operation: Operation,
    origin: Origin,
    measured: bool,
    reservation: Arc<Reservation>,
    local_authority: Option<LocalAuthority>,
    hosted: Arc<super::HostedSessions>,
) -> Result<serde_json::Value, Error> {
    let operation = match operation {
        Operation::Server(operation) => match place_server_operation(operation, &origin).await? {
            Placement::Here(operation) => Operation::Server(operation),
            Placement::Peer(peer) => return peer.send(reservation, |_| {}).await,
        },
        operation => operation,
    };
    match operation {
        Operation::Server(ServerOperation::MobileStatus {}) => {
            let (reply, result) = tokio::sync::oneshot::channel();
            mobile_control(local_authority.map(|l| l.remote), Control::Status { reply }).await?;
            serde_json::to_value(result.await.map_err(unavailable)?).map_err(unavailable)
        }
        Operation::Server(ServerOperation::ServerDiagnostics {}) => {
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
                .map_err(|message| Error::machine(ErrorCode::Unavailable, message))?;
            Ok(serde_json::json!({ "configuration": configuration }))
        }
        Operation::Server(ServerOperation::PageUrl { path }) => {
            let authority = local_authority.expect("page.url is admitted on the local socket");
            let url = authority
                .loopback
                .map_err(|error| Error::machine(ErrorCode::Unavailable, error))?
                .url(&path)
                .await?;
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
                    Origin::Local { .. } | Origin::Peer(PeerScope::Resident) => query,
                    Origin::Peer(PeerScope::Repository(repository)) => {
                        place_peer_read(query, repository)?
                    }
                    Origin::Peer(PeerScope::Sender(_)) => {
                        unreachable!("reads never carry a sender")
                    }
                };
                measured_result(measured, || {
                    loopflow_execution::journal::request::isolate(|| {
                        loopflow_execution::observe::Cache::shared().read_once(|| match origin {
                            Origin::Local {
                                peers,
                                subscriptions,
                            } => {
                                let pool = peers.as_deref();
                                if let Read::MachinesState { status } = &query {
                                    super::machines::read(status.as_deref(), pool, || {
                                        subscriptions.held_local()
                                    })
                                } else {
                                    query.read_with(
                                        Some(&hosted),
                                        &|| requester.strong_count() == 0,
                                        |machine, repository, read| {
                                            pool.context(HELD)?.query(
                                                machine,
                                                repository,
                                                read,
                                                super::peers::READ_TIME,
                                            )
                                        },
                                    )
                                }
                            }
                            Origin::Peer(_) => query
                                .read_here_until(Some(&hosted), &|| requester.strong_count() == 0),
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
            | ServerOperation::SessionOpen { .. }
            | ServerOperation::WorkspaceShellStart { .. }
            | ServerOperation::WorkspaceShellAttach { .. }
            | ServerOperation::WorkspaceShellClose { .. }
            | ServerOperation::RequestUpload { .. },
        ) => {
            unreachable!("the session dispatches terminals and uploads")
        }
        Operation::Server(ServerOperation::SessionBoundary(_)) => {
            unreachable!("request dispatches boundaries")
        }
        Operation::Server(
            operation @ (ServerOperation::SessionDraftSet { .. }
            | ServerOperation::SessionDraftClaim { .. }
            | ServerOperation::SessionReadingHandoff { .. }),
        ) => loopflow_execution::journal::request::spawn_blocking(move || {
            let _held = reservation;
            continuity_operation(operation, &hosted.continuity)
        })
        .await
        .map_err(unavailable)?
        .map_err(unavailable),
        Operation::Server(ServerOperation::SessionRestart {
            session_id: session,
            agent,
            fresh_thread,
            confirm_restart,
            creation_id,
            ..
        }) => loopflow_execution::journal::request::spawn_blocking(move || {
            let _held = reservation;
            use loopflow_execution::ops::session::switch;
            let store = loopflow_execution::runtime::block_on(
                loopflow_execution::store::open_existing_store(),
            )
            .map_err(unavailable)?
            .context("Machine registry is unavailable")
            .map_err(unavailable)?;
            let store = Arc::new(store);
            let refused = |error| Error::refused(&error, ErrorCode::Unavailable);
            let result = if fresh_thread {
                loopflow_execution::runtime::block_on(switch::fresh_thread(
                    &store,
                    &session,
                    agent.as_deref(),
                    confirm_restart,
                    &creation_id,
                ))
                .map_err(refused)?
            } else {
                let agent = agent.ok_or_else(|| {
                    Error::new(ErrorCode::Invalid, "Name the agent to continue on")
                })?;
                let target = switch::parse_agent(&agent)
                    .map_err(|error| Error::refused(&error, ErrorCode::Invalid))?;
                super::session_runtime::switch_agent(
                    &store,
                    hosted.terminals.as_deref(),
                    &session,
                    &target,
                    confirm_restart,
                )
                .map_err(refused)?
            };
            serde_json::to_value(result).map_err(unavailable)
        })
        .await
        .map_err(unavailable)?,
        Operation::Server(ServerOperation::SessionImageSave {
            session_id: session,
            name,
            content_base64,
            ..
        }) => {
            with_machine_store(reservation, open_read_only_validated, move |store| {
                let result = loopflow_execution::ops::session::image::save(
                    store,
                    &session,
                    &name,
                    content_base64,
                )?;
                Ok(serde_json::to_value(result)?)
            })
            .await
        }
        Operation::Server(ServerOperation::SteerPreview { target, .. }) => {
            // Preview inserts a steer for the delivery resolver, then rolls it back.
            with_machine_store(reservation, open_sqlite, move |store| {
                let context = hosted.steering();
                Ok(serde_json::to_value(context.preview(store, &target)?)?)
            })
            .await
        }
        Operation::Server(ServerOperation::SessionSteers {
            session_id: session,
            after,
            limit,
            ..
        }) => {
            with_machine_store(reservation, open_read_only_validated, move |store| {
                let context = hosted.steering();
                Ok(serde_json::to_value(
                    context.page(store, &session, after, limit)?,
                )?)
            })
            .await
        }
        Operation::Server(ServerOperation::TrackerSync { directory, target }) => {
            loopflow_execution::journal::request::spawn_blocking(move || {
                let _held = reservation;
                loopflow_execution::ops::tracker::sync_target(&directory, target)
                    .map(serde_json::Value::from)
            })
            .await
            .map_err(unavailable)?
            .map_err(unavailable)
        }
        Operation::Server(ServerOperation::PlanSync { directory }) => {
            let plan = local_authority
                .and_then(|authority| authority.plan)
                .ok_or_else(|| {
                    unavailable(anyhow::anyhow!(
                        "plan synchronization worker is unavailable"
                    ))
                })?;
            plan.sync(directory).await.map_err(unavailable)?;
            Ok(serde_json::json!({}))
        }
        Operation::Server(ServerOperation::PlanApply(request)) => {
            with_machine_store(reservation, open_sqlite, move |store| {
                Ok(serde_json::to_value(super::plan_sync::apply_here(
                    store, &request,
                )?)?)
            })
            .await
        }
        Operation::Server(ServerOperation::PlanChanges(request)) => {
            with_machine_store(reservation, open_read_only_validated, move |store| {
                Ok(serde_json::to_value(super::plan_sync::changes_here(
                    store, &request,
                )?)?)
            })
            .await
        }
        Operation::Server(ServerOperation::PlanTracker { repository }) => {
            with_machine_store(reservation, open_read_only_validated, move |store| {
                Ok(serde_json::to_value(super::plan_sync::tracker_here(
                    store,
                    &repository,
                )?)?)
            })
            .await
        }
        Operation::Server(ServerOperation::PlanWatch { .. }) => {
            unreachable!("the session dispatches plan watches")
        }
        Operation::Server(ServerOperation::PlanReplica {
            protocol_version,
            hub,
            action,
        }) => {
            with_machine_store(reservation, open_sqlite, move |store| {
                Ok(serde_json::to_value(super::plan_sync::replica_here(
                    store,
                    protocol_version,
                    &hub,
                    action,
                )?)?)
            })
            .await
        }
        Operation::Server(ServerOperation::RepoCheckout {
            repository,
            origin: url,
        }) => {
            with_machine_store(reservation, open_sqlite, move |store| {
                loopflow_execution::repository::location::checkout_of(
                    store,
                    &repository,
                    Some(&url),
                )
                .map_err(|error| anyhow::anyhow!("{error:#}"))?;
                Ok(serde_json::json!({}))
            })
            .await
        }
        Operation::Server(
            operation @ (ServerOperation::RentalRent { .. }
            | ServerOperation::RentalPlace { .. }
            | ServerOperation::RentalRoute { .. }
            | ServerOperation::RentalEnd { .. }),
        ) => {
            let relay = matches!(origin, Origin::Local { .. });
            let open = if matches!(operation, ServerOperation::RentalRoute { .. }) {
                open_read_only_validated
            } else {
                open_sqlite
            };
            with_machine_store(reservation, open, move |store| {
                rental_on_hub(store, relay, operation)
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
            work_id,
            ..
        } => Some(
            serde_json::json!({"kind": "config.promote", "destination": destination, "key": key, "work_id": work_id}),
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
            "body",
            "message",
            "reason",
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

/// Answer a rental request when this Machine is the named hub. A request on
/// the local socket for another hub goes on over that hub's Machine connection.
fn rental_on_hub(
    store: &loopflow_execution::store::sqlite::SqliteStore,
    relay: bool,
    operation: ServerOperation,
) -> Result<serde_json::Value> {
    use crate::lf::commands::rental;

    let (ServerOperation::RentalRent { hub, .. }
    | ServerOperation::RentalPlace { hub, .. }
    | ServerOperation::RentalRoute { hub, .. }
    | ServerOperation::RentalEnd { hub, .. }) = &operation
    else {
        unreachable!("only rental operations reach the hub")
    };
    if store.saved_local_machine()?.id != *hub {
        anyhow::ensure!(relay, "rental request reached the wrong Machine");
        let target = loopflow_execution::store::machines::machine_by_id(store, hub)?
            .with_context(|| format!("rental hub {hub} is no longer registered"))?;
        let mut connection =
            loopflow_execution::machine::client::Connection::open_peer(&target, None)?;
        return if matches!(operation, ServerOperation::RentalRoute { .. }) {
            Ok(connection.query(operation)?.result)
        } else {
            connection.rental(operation)
        };
    }
    Ok(match operation {
        ServerOperation::RentalRent {
            name,
            hours,
            max_usd,
            ..
        } => serde_json::to_value(rental::rent_here(store, &name, hours, max_usd)?)?,
        ServerOperation::RentalPlace {
            repository,
            work_id: task,
            name,
            launch,
            ..
        } => serde_json::to_value(rental::place_here(&repository, &task, &name, launch)?)?,
        ServerOperation::RentalRoute {
            machine,
            public_key,
            ..
        } => serde_json::to_value(rental::route_here(store, &machine, public_key.as_deref())?)?,
        ServerOperation::RentalEnd { label, force, .. } => {
            rental::end_here(store, &label, force)?;
            serde_json::json!({})
        }
        _ => unreachable!("only rental operations reach the hub"),
    })
}

fn continuity_operation(
    operation: ServerOperation,
    continuity: &super::continuity::SessionContinuityStore,
) -> Result<serde_json::Value> {
    Ok(match operation {
        ServerOperation::SessionDraftSet {
            session_id: session,
            seat,
            draft_id,
            text,
            ..
        } => serde_json::to_value(continuity.set(session, seat, draft_id, text)?)?,
        ServerOperation::SessionDraftClaim {
            session_id: session,
            seat,
            ..
        } => serde_json::to_value(continuity.claim(session, seat)?)?,
        ServerOperation::SessionReadingHandoff {
            session_id: session,
            seat,
            last_read_key,
            draft_id,
            draft,
            expected_draft_revision,
            ..
        } => serde_json::to_value(continuity.handoff(
            session,
            seat,
            last_read_key,
            draft_id,
            draft,
            expected_draft_revision.as_deref(),
        )?)?,
        _ => unreachable!("only Session continuity operations are dispatched here"),
    })
}

/// Read or write the Machine store without opening provider or planning clients.
async fn with_machine_store<T: Send + 'static>(
    reservation: Arc<Reservation>,
    open: fn(&std::path::Path) -> loopflow_storage::StoreResult<SqliteStore>,
    answer: impl FnOnce(&SqliteStore) -> Result<T> + Send + 'static,
) -> Result<T, Error> {
    tokio::task::spawn_blocking(move || {
        let _held = reservation;
        loopflow_execution::journal::request::isolate(|| {
            let path = loopflow_execution::store::default_db_path();
            anyhow::ensure!(path.exists(), "Machine registry is absent");
            answer(&open(&path)?)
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
    let (answer, after) = with_machine_store(reservation, open_sqlite, move |store| {
        super::boundary::answer_with(store, &boundary, at_boundary.as_deref())
    })
    .await?;
    if let Some(after) = after {
        tokio::task::spawn_blocking(move || {
            loopflow_execution::journal::request::isolate(|| {
                super::boundary::after(after, terminals.as_deref())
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
fn effect(
    target: serde_json::Value,
    remembered: Option<&Remembered>,
    id: &str,
    instance: &str,
    trace_id: &loopflow_model::id::TraceId,
    measured: bool,
    run: impl FnOnce(&mut WriteContext<'_>) -> Result<WriteResult>,
) -> Answer {
    super::answers::write(remembered, measured, |context| {
        let mut diagnostics = Vec::new();
        let result = loopflow_execution::journal::request::run(trace_id, &target, || {
            loopflow_execution::journal::request::answer_first(|| {
                loopflow_execution::journal::request::diagnostics(&mut diagnostics, || run(context))
            })
        });
        for line in String::from_utf8_lossy(&diagnostics).lines() {
            tracing::info!(request = %id, %trace_id, diagnostic = line, "Server command diagnostic");
        }
        tracing::info!(request = %id, %instance, %trace_id, ok = result.is_ok(), "Server command finished");
        result.map_err(|error| Error::written(&error))
    })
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
pub(super) fn reading_checkpoint(scope: &[u8], identity: [u8; 32]) -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(scope);
    hash.update(identity);
    format!("{:x}", hash.finalize())
}

fn malformed_message(parse: serde_json::Error) -> ServerMessage {
    ServerMessage::error(None, Error::machine(ErrorCode::Invalid, parse.to_string()))
}

fn error(id: Option<String>, code: ErrorCode, sentence: impl Into<String>) -> ServerMessage {
    ServerMessage::error(id, Error::new(code, sentence))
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

    /// A subscription that needs no directory. A test that reads from it creates
    /// the store first.
    fn empty() -> Read {
        Read::MachineStateGet { status: None }
    }

    fn create_store() -> loopflow_storage::sqlite::SqliteStore {
        let path = loopflow_execution::store::database_path_from_env().unwrap();
        loopflow_execution::store::opening::open_ephemeral(&path).unwrap()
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
            Self::connect_with(server, None)
        }

        /// Another Machine's `lf`, reaching the private socket over SSH.
        fn peer(server: &Arc<Server>) -> Self {
            let authority = super::LocalAuthority {
                remote: mpsc::channel(1).0,
                plan: None,
                loopback: Err("not served".into()),
            };
            Self::connect_with(server, Some(authority))
        }

        /// `authority` is what the private socket's connections hold.
        fn connect_with(server: &Arc<Server>, authority: Option<super::LocalAuthority>) -> Self {
            let (client, socket) = UnixStream::pair().unwrap();
            let server = server.clone();
            let server = tokio::spawn(async move { connection(socket, &server, authority).await });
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
        Operation::Read(crate::lf::commands::read::Read::ConfigCatalog {})
    }

    #[test]
    fn protocol_p1_wrapper_ticket_uses_the_earlier_deadline_and_reports_expiry() {
        use super::{
            wrap_terminal_ticket, RedeemOutcome, SessionAttached, SystemTime, TICKET_LIFETIME,
        };
        use crate::server::peers::tests::machine;
        use loopflow_model::id::TerminalId;

        with_empty_home(async {
            let server = Arc::new(Server::fixture());
            let tickets = &server.tickets;
            let owner = Admission::Local;
            let issued = |expires_in_ms| SessionAttached {
                ticket: "owner-ticket".into(),
                terminal_id: TerminalId::new(),
                expires_in_ms,
            };
            let requested_at = SystemTime::now() - Duration::from_secs(10);
            let wrapped =
                wrap_terminal_ticket(tickets, &owner, machine(), requested_at, issued(30_000))
                    .unwrap();
            assert!(wrapped.expires_in_ms > 0 && wrapped.expires_in_ms <= 20_000);
            assert!(matches!(
                tickets.redeem(&wrapped.ticket, &owner),
                RedeemOutcome::Admitted { expires, .. }
                    if expires == requested_at + Duration::from_secs(30)
            ));
            let before = SystemTime::now();
            let capped =
                wrap_terminal_ticket(tickets, &owner, machine(), before, issued(u64::MAX)).unwrap();
            assert_eq!(capped.expires_in_ms, TICKET_LIFETIME.as_millis() as u64);
            assert!(matches!(
                tickets.redeem(&capped.ticket, &owner),
                RedeemOutcome::Admitted { expires, .. }
                    if expires <= SystemTime::now() + TICKET_LIFETIME
            ));
            let error = wrap_terminal_ticket(tickets, &owner, machine(), requested_at, issued(500))
                .unwrap_err();
            assert_eq!(error.code, ErrorCode::Conflict);
            assert_eq!(error.data.unwrap()["reason"], "ticket_expired");

            let ticket = tickets.issue_until(
                owner,
                Purpose::RemoteTerminal {
                    machine: machine(),
                    ticket: "owner-ticket".into(),
                    terminal_id: TerminalId::new(),
                },
                requested_at,
            );
            let mut client = Client::connect_to(&server);
            client
                .send(&ClientMessage::Attach {
                    ticket: ticket.clone(),
                })
                .await;
            assert!(matches!(
                client.receive().await,
                Some(ServerMessage::Error { code: ErrorCode::Conflict, data: Some(data), .. })
                    if data["reason"] == "ticket_expired" && data["ticket"] == ticket
            ));
            client.ended().await;
        });
    }

    #[test]
    fn protocol_p1_refuses_a_bridge_to_a_different_terminal() {
        use super::{bridge_there, SystemTime, TICKET_LIFETIME};
        use crate::server::peers::tests::{machine, ssh_script};
        use loopflow_model::id::TerminalId;

        with_empty_home(async {
            let bin = tempfile::tempdir().unwrap();
            let wrong = TerminalId::new();
            let answer =
                serde_json::to_string(&ServerMessage::Bridged { terminal_id: wrong }).unwrap();
            let _path = ssh_script(
                bin.path(),
                format!("#!/bin/sh\nIFS= read -r attach\nprintf '%s\\n' '{answer}'\n"),
            );
            let error = bridge_there(
                &machine(),
                "owner-ticket".into(),
                &TerminalId::new(),
                SystemTime::now() + TICKET_LIFETIME,
            )
            .await
            .err()
            .expect("a bridge for another terminal must not be opened");
            assert_eq!(error.code, ErrorCode::Unavailable);
            assert!(
                error
                    .machine
                    .as_deref()
                    .unwrap()
                    .contains("peer bridged terminal"),
                "{error:?}"
            );

            let _path = ssh_script(
                bin.path(),
                "#!/bin/sh\nwhile IFS= read -r ignored; do :; done\n",
            );
            let terminal = TerminalId::new();
            let error = tokio::time::timeout(
                Duration::from_secs(3),
                bridge_there(
                    &machine(),
                    "owner-ticket".into(),
                    &terminal,
                    SystemTime::now() + Duration::from_millis(100),
                ),
            )
            .await
            .expect("a stalled bridge must not outlive the wrapper ticket")
            .err()
            .expect("a stalled bridge must fail");
            assert_eq!(error.code, ErrorCode::Conflict);
            assert_eq!(error.data.unwrap()["reason"], "ticket_expired");
        });
    }

    #[test]
    fn repositories_forward_relocation_as_a_resident_write() {
        use crate::lf::commands::write::{Write, WriteContext, WriteResult};
        use loopflow_execution::engine::steer::SteerDeliveryContext;
        use loopflow_execution::machine::{client::Response, wire::MACHINE_CLIENT};
        use loopflow_execution::{repository::selection::RepositoryChange, store::machines};
        use loopflow_model::durable::{MachineId, RepositoryId};
        use loopflow_test_support::TestRepo;

        with_empty_home(async {
            let store = create_store();
            let peer = MachineId::new();
            let Some(root) = loopflow_storage::test_fixture::persistent_home() else {
                return;
            };
            let repo = TestRepo::new_in(root.path());
            let path = repo.path().canonicalize().unwrap();
            let source = root.path().join("missing");
            // A peer may retain only a locator, with no selected local ID.
            let repository = RepositoryId::new();
            assert!(store
                .locate_repository(source.to_str().unwrap(), &repository)
                .unwrap());
            std::fs::write(
                loopflow_execution::store::lf_home_dir().join("config.yaml"),
                format!(
                    "repositories: {{mode: manual, paths: [{}]}}\n",
                    source.display()
                ),
            )
            .unwrap();

            machines::add_machine(&store, &peer, "studio-ssh", "studio").unwrap();
            let mut client = Client::peer(&Server::fixture());
            client.hello_as(MACHINE_CLIENT, REVISION, REVISION).await;
            let command = Write::RepositoriesSet {
                machine: Some(peer.clone()),
                change: RepositoryChange::Relocate {
                    repository: repository.clone(),
                    path: path.clone(),
                },
            };
            // Substitute a private socket for SSH, keeping both the routing
            // decision and the receiving server's peer admission in the test.
            let answer =
                tokio::task::spawn_blocking(move || {
                    command
                        .run_with(
                            SteerDeliveryContext::Offline,
                            &mut WriteContext::default(),
                            |machine, sender, forwarded| {
                                assert_eq!(machine.id, peer);
                                assert!(sender.is_none());
                                assert!(matches!(
                                    forwarded,
                                    Write::RepositoriesSet { machine: None, .. }
                                ));
                                let reply = tokio::runtime::Handle::current().block_on(
                                    write_request(&mut client, "move", forwarded.clone()),
                                );
                                let ServerMessage::Response {
                                    trace_id,
                                    result,
                                    revisions,
                                    ..
                                } = reply
                                else {
                                    panic!("{reply:?}")
                                };
                                Ok(Response {
                                    trace_id,
                                    result,
                                    revisions,
                                })
                            },
                        )
                        .unwrap()
                })
                .await
                .unwrap();
            let WriteResult::RepositoriesSet(repositories) = answer else {
                panic!("{answer:?}")
            };
            assert_eq!(repositories.repos.len(), 1);
            assert_eq!(repositories.repos[0].path, path.to_str().unwrap());
            assert_eq!(
                store.repository_id(&repositories.repos[0].path).unwrap(),
                Some(repository.clone())
            );
            let mut local = Client::connect();
            local.hello(REVISION, REVISION).await;
            let state = request(&mut local, "restored", empty()).await;
            assert_eq!(
                state["repositories"][0]["repository_id"],
                repository.as_str()
            );
            assert_eq!(state["repositories"][0]["standing"], "current");

            std::fs::rename(&path, &source).unwrap();
            let removed = write_request(
                &mut local,
                "remove",
                Write::RepositoriesSet {
                    machine: None,
                    change: RepositoryChange::Remove { path: path.clone() },
                },
            )
            .await;
            assert!(
                matches!(removed, ServerMessage::Response { .. }),
                "{removed:?}"
            );
            let state = request(&mut local, "forgotten", empty()).await;
            assert_eq!(state["repositories"][0]["standing"], "not_selected");
            assert_eq!(
                state["repositories"][0]["sentence"],
                format!("Removed from Repositories ({}).", path.display())
            );
        });
    }

    #[test]
    fn repositories_writes_register_empty_checkouts_without_starting_work() {
        use crate::lf::commands::write::Write;
        use loopflow_execution::{
            config::files::Destination, repository::selection::RepositoryChange,
        };
        use loopflow_test_support::TestRepo;
        with_empty_home(async {
            let store = create_store();
            let discovered = TestRepo::new();
            let authored = TestRepo::new();
            authored.create_file(".lf/wave/demo/GOAL.md", "Demo");
            let root = tempfile::tempdir().unwrap();
            std::os::unix::fs::symlink(authored.path(), root.path().join("authored")).unwrap();
            std::os::unix::fs::symlink(discovered.path(), root.path().join("discovered")).unwrap();
            std::fs::write(
                loopflow_execution::store::lf_home_dir().join("config.yaml"),
                format!("repo_root: {}\n", root.path().display()),
            )
            .unwrap();
            let mut client = Client::connect();
            client.hello(REVISION, REVISION).await;
            let initial = request(&mut client, "initial", Read::RepositoriesGet {}).await;
            assert_eq!(initial["configured"], false);
            for repo in [&discovered, &authored] {
                let path = repo.path().canonicalize().unwrap();
                assert!(
                    initial["repos"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|r| r["path"] == path.to_str().unwrap()
                            && r["explicitly_added"] == false)
                );
                assert!(!path.join(".git/loopflow").exists());
            }

            let outside = TestRepo::new();
            let manual = TestRepo::new();
            for (mode, repo, change) in [
                (
                    "folder",
                    &outside,
                    Write::RepositoriesSet {
                        machine: None,
                        change: RepositoryChange::Add {
                            paths: vec![outside.path().to_owned()],
                        },
                    },
                ),
                (
                    "manual",
                    &manual,
                    Write::ConfigSet {
                        destination: Destination::PersonalGlobal {},
                        key: "repositories".into(),
                        value: format!("{{mode: manual, paths: [{}]}}", manual.path().display()),
                    },
                ),
            ] {
                let reply = write_request(&mut client, mode, change).await;
                let ServerMessage::Response { result, .. } = reply else {
                    panic!("{reply:?}")
                };
                let repositories = request(
                    &mut client,
                    &format!("read-{mode}"),
                    Read::RepositoriesGet {},
                )
                .await;
                if mode == "folder" {
                    assert_eq!(result, repositories);
                }
                assert_eq!(repositories["mode"], mode);
                let path = repo.path().canonicalize().unwrap();
                let path = path.to_str().unwrap();
                assert!(
                    repositories["repos"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|r| r["path"] == path
                            && r["explicitly_added"] == true
                            && r["error"].is_null()),
                    "{repositories}"
                );
                let id = store.repository_id(path).unwrap().unwrap();
                let work = request(
                    &mut client,
                    &format!("work-{mode}"),
                    Read::WorkList {
                        root: None,
                        depth: None,
                        include_ended: false,
                    },
                )
                .await;
                assert!(
                    work["works"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|w| w["id"] == id.as_str()
                            && w["parent_id"]
                                == loopflow_model::id::WorkId::personal_root().as_str()
                            && w["repository"].is_object()),
                    "{work}"
                );
                if mode == "folder" {
                    let path = authored.path().canonicalize().unwrap();
                    let id = store
                        .repository_id(path.to_str().unwrap())
                        .unwrap()
                        .unwrap();
                    let works = work["works"].as_array().unwrap();
                    assert!(
                        works
                            .iter()
                            .any(|w| w["id"] == id.as_str() && w["repository"].is_object()),
                        "{work}"
                    );
                    assert!(
                        works
                            .iter()
                            .any(|w| w["parent_id"] == id.as_str() && w["short_name"] == "demo"),
                        "{work}"
                    );
                }
                assert!(!discovered.path().join(".git/loopflow").exists());
                assert!(store.machine_sessions(None).unwrap().is_empty());
                assert!(store
                    .run_headers(None, None, None, None, 1)
                    .unwrap()
                    .0
                    .is_empty());
            }
        });
    }

    #[test]
    fn repository_usage_counts_both_machines_in_every_window() {
        use loopflow_model::contract::{RepositoryUsageSeries, UnixSeconds, UsageMachineStatus};
        use loopflow_model::plan::SyncScope;
        use loopflow_storage::sqlite::plan_carriers::PERSONAL_CHANNEL;

        with_empty_home(async {
            let spoke = create_store();
            let root = tempfile::tempdir().unwrap();
            let hub = loopflow_execution::store::opening::open_ephemeral(
                &root.path().join("loopflow.db"),
            )
            .unwrap();
            let peer = hub.saved_local_machine().unwrap().id;
            spoke.register_machine(&peer).unwrap();
            let repo = loopflow_storage::test_fixture::repository(&spoke, "/studio");
            for store in [&hub, &spoke] {
                store.execute_history(
                    "INSERT INTO turns(session_id,provider_thread,provider_turn,task_id,started_at)
                     VALUES('fixture','native','turn',?1,1796428800)",
                    [repo.as_str()],
                ).unwrap();
                store.refresh_local_usage_rollups().unwrap();
            }
            let scope = SyncScope::personal_root();
            spoke
                .select_carrier(PERSONAL_CHANNEL, &scope, peer.as_str())
                .unwrap();
            let page = hub
                .plan_records_since(PERSONAL_CHANNEL, &scope, 0, usize::MAX)
                .unwrap();
            assert!(spoke
                .apply_replica_page(
                    PERSONAL_CHANNEL,
                    &scope,
                    &page,
                    &Default::default(),
                    peer.as_str(),
                    None
                )
                .unwrap()
                .is_empty());

            let mut client = Client::connect();
            client.hello(REVISION, REVISION).await;
            let response = request(
                &mut client,
                "usage",
                Read::UsageRepositories {
                    as_of: UnixSeconds(1796428800),
                },
            )
            .await;
            let usage: RepositoryUsageSeries = serde_json::from_value(response).unwrap();
            let row = usage
                .repositories
                .iter()
                .find(|r| r.repository_id == repo)
                .unwrap();
            for (scale, count) in [
                (&row.series.hours_24, 24),
                (&row.series.days_7, 28),
                (&row.series.days_30, 30),
            ] {
                assert_eq!(scale.buckets.len(), count);
                assert_eq!(scale.buckets[count - 1].totals.turns, 2);
                assert_eq!(scale.totals.turns, 2);
                assert_eq!(scale.totals.cached_input_tokens, None);
                assert_eq!(scale.totals.cost_usd, None);
            }
            let machine = usage
                .machines
                .iter()
                .find(|m| m.machine_id == peer)
                .unwrap();
            assert_eq!(machine.status, UsageMachineStatus::Complete);
            assert!(machine.hourly_synced_at.is_some());
            assert_eq!(machine.daily_synced_at, None);
            assert_eq!(machine.missing_hourly_turns, 0);
        });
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
                        query: Read::ConfigCatalog {},
                    }),
                    idempotency_key: None,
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
                                loopflow_execution::config::files::Destination::PersonalRepository {
                                    repository: repo.path().to_owned(),
                                },
                            key: "agent".into(),
                            value: "codex".into(),
                        },
                    }),
                    idempotency_key: None,
                })
                .await;
            let ServerMessage::Response { result, .. } = client.receive().await.unwrap() else {
                panic!("expected the write result");
            };
            assert!(result["result"].is_object());
            assert!(result["work"]["id"].is_string());
            assert!(result["work"]["statements"].is_u64());
            assert!(
                std::fs::read_to_string(repo.path().join(".lf/config.local.yaml"))
                    .unwrap()
                    .contains("codex")
            );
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
            if let Some(work_id) = request.get("work_id") {
                expected["work_id"] = work_id.clone();
            }
            assert_eq!(super::telemetry(&change).unwrap(), expected);
        }
    }

    #[test]
    fn telemetry_keeps_authored_text_out_of_the_log() {
        let mut seen = 0;
        for raw in crate::server::schema::REQUESTS {
            let ClientMessage::Request { operation, .. } = serde_json::from_str(raw).unwrap()
            else {
                continue;
            };
            let Some(change) = operation.write() else {
                continue;
            };
            let logged = super::telemetry(change).unwrap();
            for field in ["body", "message", "reason"] {
                seen += usize::from(!serde_json::to_value(change).unwrap()[field].is_null());
                assert!(logged.get(field).is_none(), "{logged}");
            }
        }
        assert!(seen > 0, "no fixture carries authored text");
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
                plan: None,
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

    /// Every row some client may not run is sent from each kind of connection
    /// outside its callers. Admission refuses it before anything runs.
    #[test]
    fn a_restricted_operation_is_refused_outside_its_callers() {
        use crate::server::catalog::{Callers, CATALOG};
        use loopflow_execution::machine::wire::MACHINE_CLIENT;

        with_empty_home(async {
            let directory = tempfile::tempdir_in("/tmp").unwrap();
            let (remote, _remote_requests) = mpsc::channel(1);
            let (_loopback, loopback) =
                super::super::loopback::Loopback::bind(&directory.path().join("server.sock"))
                    .await
                    .unwrap();
            let authority = super::LocalAuthority {
                remote,
                plan: None,
                loopback: Ok(loopback),
            };
            let requests: Vec<serde_json::Value> = crate::server::schema::REQUESTS
                .iter()
                .map(|raw| serde_json::from_str(raw).unwrap())
                .collect();
            let sender = requests
                .iter()
                .find(|request| request["type"] == "peer_request")
                .expect("a fixture carries a sender")["sender"]
                .clone();
            // (who, private socket, connects as, sends a sender, caller it is)
            let carriers = [
                ("local socket", true, "test", false, Some(Callers::LOCAL)),
                ("SSH peer", true, MACHINE_CLIENT, false, Some(Callers::PEER)),
                ("SSH sender", true, MACHINE_CLIENT, true, None),
                ("network client", false, "test", false, None),
                ("network peer", false, MACHINE_CLIENT, false, None),
                ("network sender", false, MACHINE_CLIENT, true, None),
            ];
            for (who, private, kind, sends_sender, caller) in carriers {
                let mut client =
                    Client::connect_with(&Server::fixture(), private.then(|| authority.clone()));
                client.hello_as(kind, REVISION, MIN_REVISION).await;
                for spec in CATALOG {
                    // A network peer is refused even what any client may call.
                    if (spec.callers.includes(Callers::CLIENT)
                        && (private || kind != MACHINE_CLIENT))
                        || caller.is_some_and(|caller| spec.callers.includes(caller))
                    {
                        continue;
                    }
                    let recorded = requests
                        .iter()
                        .find(|request| request["operation"]["kind"] == spec.kind);
                    // A row any client may call is checked by its recorded request, if any.
                    if recorded.is_none() && spec.callers.includes(Callers::CLIENT) {
                        continue;
                    }
                    let mut request = recorded
                        .unwrap_or_else(|| panic!("{} has no request fixture", spec.kind))
                        .clone();
                    let frame = request.as_object_mut().expect("a request is an object");
                    if sends_sender {
                        frame.insert("type".into(), "peer_request".into());
                        frame.insert("sender".into(), sender.clone());
                    } else {
                        frame.insert("type".into(), "request".into());
                        frame.remove("sender");
                    }
                    client.send(&serde_json::from_value(request).unwrap()).await;
                    let answer = client.receive().await.unwrap();
                    let ServerMessage::Error {
                        code,
                        sentence: Some(message),
                        ..
                    } = &answer
                    else {
                        panic!("{who} ran {}: {answer:?}", spec.kind);
                    };
                    assert_eq!(*code, ErrorCode::Invalid, "{who} {}: {message}", spec.kind);
                    assert!(
                        message.contains("is only admitted from")
                            || message.contains("must carry its sender")
                            || message.contains("connects over SSH"),
                        "{who} {}: {message}",
                        spec.kind
                    );
                }
            }

            // A request relayed to its hub arrives over SSH with no sender.
            loopflow_execution::store::machines::local_machine(&home_store()).unwrap();
            let mut hub = Client::connect_with(&Server::fixture(), Some(authority));
            hub.hello_as(MACHINE_CLIENT, REVISION, MIN_REVISION).await;
            let rent = requests
                .iter()
                .find(|request| request["operation"]["kind"] == "rental.rent")
                .unwrap();
            hub.send(&serde_json::from_value(rent.clone()).unwrap())
                .await;
            let answer = hub.receive().await.unwrap();
            // Admitted, then refused by the handler: this Machine is not the
            // fixture's hub, and a peer's request is never relayed again.
            assert!(
                matches!(&answer, ServerMessage::Error { machine: Some(message), .. }
                    if message.contains("reached the wrong Machine")),
                "{answer:?}"
            );
        });
    }

    #[test]
    fn peer_frames_require_the_context_of_the_wrapped_operation() {
        use loopflow_execution::machine::wire::MACHINE_CLIENT;
        with_empty_home(async {
            let mut client = Client::peer(&Server::fixture());
            client.hello_as(MACHINE_CLIENT, REVISION, REVISION).await;
            let ClientMessage::PeerRequest {
                sender,
                operation: Operation::Write(write),
                ..
            } = serde_json::from_str(include_str!(
                "../../../loopflow-execution/tests/fixtures/dto/server/machine_request.json"
            ))
            .unwrap()
            else {
                unreachable!()
            };
            let read = Read::RepoTracker {
                directory: "/sender".into(),
            };
            for frame in [
                ClientMessage::Request {
                    id: "missing-sender".into(),
                    operation: Operation::Write(write.clone()),
                    idempotency_key: None,
                },
                ClientMessage::Request {
                    id: "missing-repository".into(),
                    operation: Operation::Read(read.clone()),
                    idempotency_key: None,
                },
                ClientMessage::Subscribe {
                    id: "missing-watch-repository".into(),
                    operation: read,
                    resume: None,
                },
                ClientMessage::PeerRead {
                    id: "write".into(),
                    operation: Operation::Write(write),
                    repository: sender.repository.clone(),
                },
                ClientMessage::PeerRequest {
                    id: "read".into(),
                    operation: catalog(),
                    sender,
                    idempotency_key: None,
                },
            ] {
                client.send(&frame).await;
                let answer = client.receive().await.unwrap();
                assert!(
                    matches!(
                        &answer,
                        ServerMessage::Error {
                            id: Some(_),
                            code: ErrorCode::Invalid,
                            ..
                        }
                    ),
                    "{answer:?}"
                );
            }
            // Explicit Machine routing sends a plain request with the pin removed.
            let runs = serde_json::from_str(include_str!(
                "../../../loopflow-execution/tests/fixtures/dto/server/run_ls.json"
            ))
            .unwrap();
            client.send(&runs).await;
            let answer = client.receive().await.unwrap();
            assert!(
                matches!(&answer, ServerMessage::Response { id, .. } if id == "run_ls"),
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
                let mut client = Client::peer(&Server::fixture());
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
    fn uploaded_peer_reads_keep_the_issuing_connections_authority_and_repository() {
        use loopflow_execution::machine::wire::MACHINE_CLIENT;
        with_empty_home(async {
            let server = Server::fixture();
            let read: ClientMessage = serde_json::from_str(include_str!(
                "../../../loopflow-execution/tests/fixtures/dto/server/peer_read.json"
            ))
            .unwrap();
            for kind in ["cli", MACHINE_CLIENT] {
                let mut client = Client::peer(&server);
                client.hello_as(kind, REVISION, REVISION).await;
                client
                    .send(&ClientMessage::Request {
                        id: "upload".into(),
                        operation: Operation::Server(ServerOperation::RequestUpload {
                            bytes: 1024,
                        }),
                        idempotency_key: None,
                    })
                    .await;
                let ticket = ticket_reply(&mut client, "upload").await;
                let mut upload = Client::redeem(&server, &ticket).await;
                upload.send(&read).await;
                upload.ended().await;
                let answer = client.receive().await.unwrap();
                let ServerMessage::Error {
                    code,
                    sentence: Some(message),
                    ..
                } = answer
                else {
                    panic!("expected a refusal for {kind}: {answer:?}")
                };
                if kind == MACHINE_CLIENT {
                    assert_eq!(code, ErrorCode::NotFound);
                    assert!(
                        message.contains("repo_30115cfb3a8ecb51494082029703a1fa"),
                        "{message}"
                    );
                } else {
                    assert_eq!(code, ErrorCode::Invalid);
                    assert!(message.contains("over SSH"), "{message}");
                }
            }
        });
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
                    id: "u".into(),
                    operation: Operation::Server(ServerOperation::RequestUpload { bytes: 200 }),
                    idempotency_key: None,
                })
                .await;
            let ticket = ticket_reply(&mut client, "u").await;
            let mut upload = Client::redeem(&shared, &ticket).await;
            upload
                .send(&ClientMessage::Request {
                    id: "r".into(),
                    operation: catalog(),
                    idempotency_key: None,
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
            assert!(matches!(
                tickets.redeem(&remote, &phone),
                super::RedeemOutcome::NotFound
            ));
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
                    id: "a".into(),
                    operation: catalog(),
                    idempotency_key: None,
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
                        idempotency_key: None,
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
                    idempotency_key: None,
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
                        idempotency_key: None,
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
            (23, 23, "client"),
            (24, 23, "client"),
            (24, 24, "client"),
            (25, 25, "client"),
        ] {
            let mut client = Client::connect();
            let ServerMessage::Error {
                id,
                code,
                sentence: Some(message),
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
    async fn work_readiness_accepts_authenticated_phones_and_refuses_review_pages() {
        let server = Server::fixture();
        for admission in [
            Admission::Page,
            Admission::Remote {
                node: "phone".into(),
                user: 1,
            },
        ] {
            let (mut client, socket) = UnixStream::pair().unwrap();
            client
                .write_all(b"{\"type\":\"readiness\"}\n")
                .await
                .unwrap();
            let mut lines = Framed::new(socket, LinesCodec::new());
            assert!(matches!(
                super::welcome(&mut lines, &server, &admission)
                    .await
                    .unwrap(),
                super::Greeting::Ended
            ));
            let mut line = String::new();
            BufReader::new(client).read_line(&mut line).await.unwrap();
            let answer = serde_json::from_str::<ServerMessage>(&line).unwrap();
            if admission == Admission::Page {
                assert!(matches!(
                    answer,
                    ServerMessage::Error {
                        code: ErrorCode::Invalid,
                        ..
                    }
                ));
            } else {
                assert!(matches!(answer, ServerMessage::Readiness(_)));
            }
        }
    }

    #[test]
    fn work_readiness_and_mobile_controls_bypass_full_pools() {
        use crate::server::wire::{MeasuredOperation, WorkReadinessState};
        use std::sync::atomic::{AtomicBool, Ordering};

        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let home = tempfile::tempdir().unwrap();
        let _home = loopflow_execution::config::environment::EnvVarGuard::set(
            "LF_HOME",
            home.path().to_str().unwrap(),
        );
        let runtime = tokio::runtime::Builder::new_current_thread()
            .max_blocking_threads(12)
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let stall = Arc::new(AtomicBool::new(false));
            let stalled = stall.clone();
            let (release, wait) = std::sync::mpsc::channel();
            let wait = Mutex::new(wait);
            let work = super::WorkProbe::checking(move || {
                if stalled.load(Ordering::Relaxed) {
                    wait.lock().unwrap().recv()?;
                }
                Ok(())
            });
            let server = Server::new(
                super::StartMode::Normal,
                "test".into(),
                "fixture".into(),
                None,
                home.path().join("machine.sock"),
                work,
            );
            let (remote, control) = mpsc::channel(4);
            let manager = tokio::spawn(crate::server::remote::manage(
                Ok(None),
                control,
                server.clone(),
            ));
            let mut client = Client::connect_with(
                &server,
                Some(super::LocalAuthority {
                    remote,
                    plan: None,
                    loopback: Err("unused".into()),
                }),
            );
            client.hello(REVISION, REVISION).await;
            let _slots = server
                .slots
                .try_acquire_many((MAX_CONNECTIONS - 1) as u32)
                .unwrap();
            let mut workers = Vec::new();
            for _ in 0..12 {
                let (entered, began) = tokio::sync::oneshot::channel();
                let (release, wait) = std::sync::mpsc::channel::<()>();
                workers.push(release);
                tokio::task::spawn_blocking(move || {
                    entered.send(()).unwrap();
                    let _ = wait.recv();
                });
                began.await.unwrap();
            }
            tokio::time::timeout(Duration::from_secs(5), async {
                let mut probe = Client::connect_to(&server);
                probe.send(&ClientMessage::Readiness).await;
                let Some(ServerMessage::Readiness(answer)) = probe.receive().await else {
                    panic!("missing readiness")
                };
                assert_eq!(answer.work.state, WorkReadinessState::Ready);
                probe.ended().await;

                stall.store(true, Ordering::Relaxed);
                for (id, operation) in [
                    ("status", Operation::Read(Read::ServerStatus {})),
                    (
                        "measured",
                        Operation::Measured(MeasuredOperation::Read {
                            query: Read::ServerStatus {},
                        }),
                    ),
                    (
                        "off",
                        Operation::Server(ServerOperation::MobileConfigure {
                            configuration: None,
                        }),
                    ),
                    ("phone", Operation::Server(ServerOperation::MobileStatus {})),
                ] {
                    client
                        .send(&ClientMessage::Request {
                            id: id.into(),
                            operation,
                            idempotency_key: None,
                        })
                        .await;
                }
                let mut answers = HashMap::new();
                for _ in 0..4 {
                    let message = client.receive().await.unwrap();
                    let ServerMessage::Response { id, result, .. } = message else {
                        panic!("{message:?}")
                    };
                    answers.insert(id, result);
                }
                assert_eq!(answers["status"]["work"]["state"], "stalled");
                assert_eq!(answers["status"]["ready"], false);
                assert_eq!(answers["measured"]["result"]["work"]["state"], "stalled");
                assert_eq!(answers["phone"]["ready"], false);
                assert_eq!(answers["off"], serde_json::json!({"configuration": null}));
            })
            .await
            .unwrap();
            release.send(()).unwrap();
            drop(workers);
            client.disconnect().await;
            server.stop.cancel();
            manager.await.unwrap().unwrap();
        });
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
                    idempotency_key: None,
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
            create_store();
            let mut first = Client::connect();
            first.hello(REVISION, REVISION).await;
            first
                .send(&ClientMessage::Subscribe {
                    id: "first".into(),
                    operation: empty(),
                    resume: None,
                })
                .await;
            assert!(matches!(
                first.receive().await.unwrap(),
                ServerMessage::Response { .. }
            ));
            let ServerMessage::Reading {
                resume: checkpoint,
                frame,
                ..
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
                operation: empty(),
                resume: Some(checkpoint.clone()),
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
            next.send(&ClientMessage::Mark {
                id: "new-id".into(),
                mark: 7,
            })
            .await;
            let ServerMessage::Reading {
                resume: confirmed,
                frame,
                ..
            } = next.receive().await.unwrap()
            else {
                panic!("expected the confirmation");
            };
            assert_eq!(frame["answers"], 7);
            assert_eq!(confirmed, checkpoint);

            for (id, resume) in [("unknown", Some("unknown".to_owned())), ("fresh", None)] {
                next.send(&ClientMessage::Subscribe {
                    id: id.into(),
                    operation: empty(),
                    resume,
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
    fn resume_checkpoint_tracks_the_read_and_server_incarnation() {
        let inventory = |headless| Read::SessionInventory {
            work_id: None,
            machine: None,
            headless,
            finished: false,
            since: None,
            after: None,
            limit: 100,
        };
        let query = inventory(false);
        let scope = |instance, query: &Read| serde_json::to_vec(&(instance, query)).unwrap();
        let original = scope("first-server", &query);
        let frame = |title, at, answers| {
            serde_json::json!({
                "body": [{"title": title, "condition": {"observed_at": at}}],
                "unavailable": null, "answers": answers,
            })
        };
        let checkpoint = |scope: &[u8], frame: &serde_json::Value| {
            let identity = loopflow_execution::read_stream::ReadingClock::Default
                .identity(frame["unavailable"].as_str(), frame.get("body"))
                .unwrap();
            super::reading_checkpoint(scope, identity)
        };
        let baseline = checkpoint(&original, &frame("first", 1, None::<u64>));
        assert_eq!(baseline, checkpoint(&original, &frame("first", 2, Some(7))));
        assert_ne!(baseline, checkpoint(&original, &frame("changed", 1, None)));
        for changed in [
            scope("restarted-server", &query),
            scope("first-server", &empty()),
            scope("first-server", &inventory(true)),
        ] {
            assert_ne!(baseline, checkpoint(&changed, &frame("first", 1, None)));
        }
    }

    #[test]
    fn cancel_ends_a_subscription_while_a_sibling_request_answers() {
        with_empty_home(async {
            create_store();
            let mut client = Client::connect();
            assert!(matches!(
                client.hello(REVISION, REVISION).await,
                ServerMessage::Welcome(_)
            ));
            // Live processes need no Machine registry: an empty activity reading.
            client
                .send(&ClientMessage::Subscribe {
                    id: "ps".into(),
                    operation: empty(),
                    resume: None,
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
                    idempotency_key: None,
                })
                .await;
            assert!(matches!(
                client.receive().await.unwrap(),
                ServerMessage::Error { id: Some(id), code: ErrorCode::Conflict, .. } if id == "ps"
            ));
            client
                .send(&ClientMessage::Mark {
                    id: "ps".into(),
                    mark: 3,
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
                    idempotency_key: None,
                })
                .await;
            // Nothing follows the cancel for `ps`; the sibling still answers.
            assert!(matches!(
                client.receive().await.unwrap(),
                ServerMessage::Response { id, result: serde_json::Value::Array(_), .. } if id == "after"
            ));
            // A cancelled subscription takes no more checkpoints.
            client
                .send(&ClientMessage::Mark {
                    id: "ps".into(),
                    mark: 5,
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
                    idempotency_key: None,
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
            .write_all(b"{\"type\":\"request\",\"id\":\"new\",\"operation\":{\"kind\":\"task.teleport\"}}\n")
            .await
            .unwrap();
            let ServerMessage::Error { id, code, data, .. } = client.receive().await.unwrap()
            else {
                panic!("expected an error")
            };
            assert_eq!(id.as_deref(), Some("new"));
            assert_eq!(code, ErrorCode::Invalid);
            assert_eq!(data.unwrap()["kind"], "task.teleport");
            // A dropped envelope field is named; the operation is not blamed.
            let line = br#"{"type":"request","id":"old","operation":{"kind":"config.catalog"},"idempotency_key":null,"select":null}
"#;
            client.writer.write_all(line).await.unwrap();
            let ServerMessage::Error {
                machine: Some(message),
                ..
            } = client.receive().await.unwrap()
            else {
                panic!("expected an error")
            };
            assert!(message.contains("unknown field `select`"), "{message}");
            client
                .send(&ClientMessage::Request {
                    id: "next".into(),
                    operation: catalog(),
                    idempotency_key: None,
                })
                .await;
            let ServerMessage::Response { id, .. } = client.receive().await.unwrap() else {
                panic!("the connection should still answer")
            };
            assert_eq!(id, "next");
        });
    }

    #[tokio::test]
    async fn an_incompatible_plan_names_the_machine_to_upgrade_before_decoding_records() {
        use loopflow_model::durable::{MachineId, RepositoryId};
        use loopflow_model::plan::PLAN_PROTOCOL_VERSION;

        let server = Server::fixture();
        let mut client = Client::connect_to(&server);
        assert!(matches!(
            client.hello(REVISION, REVISION).await,
            ServerMessage::Welcome(_)
        ));
        let repository = RepositoryId::new();
        for (version, record, upgrade) in [
            (
                2,
                serde_json::json!({ "kind": "work", "id": &repository,
                    "fields": [{ "field": "settings", "value": { "agent": "codex" } }]
                }),
                "upgrade this Machine",
            ),
            (
                PLAN_PROTOCOL_VERSION + 1,
                serde_json::json!({ "kind": "future_record", "id": "work", "fields": [] }),
                "upgrade the hub",
            ),
        ] {
            let request = serde_json::json!({
                "type": "request",
                "id": "plan",
                "idempotency_key": null,
                "operation": {
                    "kind": "plan.apply",
                    "protocol_version": version,
                    "repository": &repository,
                    "sender_machine": MachineId::new(),
                    "sender_seq": 1,
                    "records": [record]
                }
            });
            let line = format!("{request}\n");
            for upload in [false, true] {
                if upload {
                    client
                        .send(&ClientMessage::Request {
                            id: "upload".into(),
                            operation: Operation::Server(ServerOperation::RequestUpload {
                                bytes: line.len(),
                            }),
                            idempotency_key: None,
                        })
                        .await;
                    let ticket = ticket_reply(&mut client, "upload").await;
                    let mut uploaded = Client::redeem(&server, &ticket).await;
                    uploaded.writer.write_all(line.as_bytes()).await.unwrap();
                    uploaded.ended().await;
                } else {
                    client.writer.write_all(line.as_bytes()).await.unwrap();
                }
                let ServerMessage::Error {
                    id,
                    code,
                    sentence: Some(message),
                    ..
                } = client.receive().await.unwrap()
                else {
                    panic!("expected a version refusal");
                };
                assert_eq!(id.as_deref(), Some("plan"));
                assert_eq!(code, ErrorCode::Incompatible);
                assert!(message.contains(upgrade), "{message}");
            }
        }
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
                .write_all(b"{\"type\":\"subscribe\",\"id\":\"w\",\"operation\":{\"kind\":\"work.complete\",\"work_id\":\"task_11111111111111111111111111111111\",\"children\":null}}\n")
                .await
                .unwrap();
            let ServerMessage::Error {
                id,
                code,
                sentence: Some(message),
                ..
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
            sentence: Some(message),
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
                            idempotency_key: None,
                        }
                    } else {
                        ClientMessage::Subscribe {
                            id: n.to_string(),
                            operation: empty(),
                            resume: None,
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
                        operation: empty(),
                        resume: None,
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
            let line = serde_json::to_string(&ClientMessage::Mark {
                id: id.clone(),
                mark: 42,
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
            create_store();
            let mut client = Client::connect();
            client.hello(REVISION, REVISION).await;
            let pause = crate::server::pauses::pause("terminal", "terminal-delivery");
            client
                .send(&ClientMessage::Subscribe {
                    resume: None,
                    id: "terminal".into(),
                    // A Session nobody has ends its subscription with one null reading.
                    operation: Read::SessionShow {
                        session_id: "session_00000000000040008000000000000000".into(),
                        work_id: None,
                        machine: None,
                    },
                })
                .await;
            pause.entered.await.unwrap();
            client
                .send(&ClientMessage::Mark {
                    id: "terminal".into(),
                    mark: 9,
                })
                .await;
            client
                .send(&ClientMessage::Mark {
                    id: "barrier".into(),
                    mark: 1,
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
            assert!(frame["body"].is_null(), "{frame}");
            assert!(frame["answers"].is_null());
            assert!(
                matches!(client.receive().await.unwrap(), ServerMessage::Ended { id } if id == "terminal")
            );
            client
                .send(&ClientMessage::Mark {
                    id: "terminal".into(),
                    mark: 10,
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
        use loopflow_execution::machine::wire::MACHINE_CLIENT;
        use loopflow_model::durable::RepositoryId;

        with_empty_home(async {
            let lifecycle = async {
                let shared = Server::fixture();
                let repository = RepositoryId::new();
                let subscribe = ClientMessage::PeerSubscribe {
                    id: "placing".into(),
                    operation: Read::RepoTracker {
                        directory: "/sender".into(),
                    },
                    resume: None,
                    repository: repository.clone(),
                };
                let mut client = Client::peer(&shared);
                client.hello_as(MACHINE_CLIENT, REVISION, REVISION).await;
                let cancelled = crate::server::pauses::pause("placing", "placement");
                client.send(&subscribe).await;
                cancelled.entered.await.unwrap();

                client
                    .send(&ClientMessage::PeerRead {
                        id: "catalog".into(),
                        operation: catalog(),
                        repository: repository.clone(),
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
                    ServerMessage::Error { id: Some(id), code: ErrorCode::NotFound, sentence: Some(message), .. }
                        if id == "placing" && message.contains(repository.as_str())
                ));
                cancelled.release.send(()).unwrap();
                cancelled.finished.await.unwrap();

                let disconnected = crate::server::pauses::pause("placing", "placement");
                client.send(&subscribe).await;
                disconnected.entered.await.unwrap();
                client.disconnect().await;
                assert_eq!(shared.slots.available_permits(), MAX_CONNECTIONS);

                let mut retry = Client::peer(&shared);
                retry.hello_as(MACHINE_CLIENT, REVISION, REVISION).await;
                retry.send(&subscribe).await;
                assert!(matches!(
                    retry.receive().await.unwrap(),
                    ServerMessage::Error { id: Some(id), code: ErrorCode::NotFound, sentence: Some(message), .. }
                        if id == "placing" && message.contains(repository.as_str())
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
    fn machine_connections_execute_target_reads_here() {
        use loopflow_execution::machine::wire::MACHINE_CLIENT;
        use loopflow_model::durable::MachineId;
        use loopflow_model::id::SteerId;

        with_empty_home(async {
            let _store = home_store();
            let read = Read::SteerGet {
                steer_id: SteerId::new(),
                work_id: None,
                machine: Some(MachineId::new()),
            };
            let request = ClientMessage::Request {
                id: "steer".into(),
                operation: Operation::Read(read.clone()),
                idempotency_key: None,
            };
            let mut local = Client::connect();
            local.hello(REVISION, REVISION).await;
            local.send(&request).await;
            assert!(matches!(
                local.receive().await.unwrap(),
                ServerMessage::Error {
                    code: ErrorCode::Unavailable,
                    ..
                }
            ));
            local.disconnect().await;

            let mut peer = Client::peer(&Server::fixture());
            peer.hello_as(MACHINE_CLIENT, REVISION, REVISION).await;
            peer.send(&request).await;
            assert!(matches!(
                peer.receive().await.unwrap(),
                ServerMessage::Response {
                    result: serde_json::Value::Null,
                    ..
                }
            ));
            assert!(subscribe(&mut peer, "watch", read).await["unavailable"].is_null());
            peer.disconnect().await;
        });
    }

    #[test]
    fn cancellation_during_setup_and_pull_preserves_sibling_and_reused_id() {
        for stage in ["setup", "pull"] {
            with_empty_home(async {
                let mut client = Client::connect();
                client.hello(REVISION, REVISION).await;
                let pause = crate::server::pauses::pause("slow", stage);
                client
                    .send(&ClientMessage::Subscribe {
                        resume: None,
                        id: "slow".into(),
                        operation: empty(),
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
                        // Another argument, so it does not share the paused reader.
                        operation: Read::MachineStateGet {
                            status: Some(Vec::new()),
                        },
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
                    .send(&ClientMessage::Mark {
                        id: "peer".into(),
                        mark: 7,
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
                        idempotency_key: None,
                    })
                    .await;
                assert!(
                    matches!(client.receive().await.unwrap(), ServerMessage::Response { id, result: serde_json::Value::Array(_), .. } if id == "slow")
                );
                pause.release.send(()).unwrap();
                pause.finished.await.unwrap();
                client
                    .send(&ClientMessage::Mark {
                        id: "peer".into(),
                        mark: 8,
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
        use loopflow_execution::performance::stages;
        with_empty_home(async {
            let shared = Server::fixture();
            let mut first = Client::connect_to(&shared);
            let mut second = Client::connect_to(&shared);
            first.hello(REVISION, REVISION).await;
            second.hello(REVISION, REVISION).await;
            let before = stages::snapshot();
            let setup = crate::server::pauses::pause("shared", "setup");
            first
                .send(&ClientMessage::Subscribe {
                    resume: None,
                    id: "shared".into(),
                    operation: empty(),
                })
                .await;
            setup.entered.await.unwrap();
            first
                .send(&ClientMessage::Subscribe {
                    resume: None,
                    id: "same-socket".into(),
                    operation: empty(),
                })
                .await;
            second
                .send(&ClientMessage::Subscribe {
                    resume: None,
                    id: "shared".into(),
                    operation: empty(),
                })
                .await;
            for client in [&mut first, &mut second] {
                client
                    .send(&ClientMessage::Mark {
                        id: "admission-barrier".into(),
                        mark: 0,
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
            assert_eq!(stages::since(&before, "reader_setup"), 1);
            assert_eq!(stages::since(&before, "projection"), 1);
            drop(first.writer);
            first.server.await.unwrap().unwrap();
            second
                .send(&ClientMessage::Mark {
                    id: "shared".into(),
                    mark: 3,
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
        use loopflow_execution::performance::stages;
        let before = stages::snapshot();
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
            let pause = crate::server::pauses::pause("queued", "setup");
            client
                .send(&ClientMessage::Subscribe {
                    resume: None,
                    id: "queued".into(),
                    operation: empty(),
                })
                .await;
            pause.queued.await.unwrap();
            client
                .send(&ClientMessage::Cancel {
                    id: "queued".into(),
                })
                .await;
            client
                .send(&ClientMessage::Mark {
                    id: "queued".into(),
                    mark: 1,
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
        assert_eq!(
            stages::since(&before, "reader_setup"),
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

    #[test]
    fn protocol_p1_handoff_saves_draft_and_cursor_or_refuses_both() {
        use loopflow_execution::machine::wire::MACHINE_CLIENT;

        async fn send(client: &mut Client, operation: ServerOperation) -> ServerMessage {
            client
                .send(&ClientMessage::Request {
                    id: "handoff".into(),
                    operation: Operation::Server(operation),
                    idempotency_key: None,
                })
                .await;
            client.receive().await.unwrap()
        }

        use loopflow_execution::store::{machines, ownership};
        use loopflow_model::contract::{ContinuitySeat, DraftText, TranscriptItemKey};
        use loopflow_model::durable::MachineId;
        use loopflow_model::id::LfSessionId;

        with_empty_home(async {
            let store = home_store();
            let repo = loopflow_test_support::TestRepo::new();
            let repository = loopflow_execution::repository::location::ensure_repository(
                &store,
                repo.path().canonicalize().unwrap().to_str().unwrap(),
            )
            .unwrap();
            let task = store
                .create_task(&loopflow_storage::work::task::NewTask {
                    id: loopflow_model::id::WorkId::new(),
                    parent_task_id: None,
                    repository_id: repository,
                    project_id: None,
                    title: "Atomic handoff".into(),
                    description: String::new(),
                    due_date: None,
                })
                .unwrap();
            assert!(ownership::claim_task(&store, &task.id).unwrap().is_some());
            let here = store.saved_local_machine().unwrap().id;
            let next = MachineId::new();
            machines::add_machine(&store, &next, "next-ssh", "next").unwrap();
            let session = LfSessionId::from(format!("session_{}", uuid::Uuid::new_v4().simple()));
            store.test_session(
                session.as_str(),
                &loopflow_storage::session_record::new_artifact_key(),
            );
            let server = Server::fixture();
            let mut client = Client::connect_to(&server);
            client.hello(REVISION, REVISION).await;
            let continuity = &server.hosted.continuity;
            let seat = ContinuitySeat {
                id: "mac".into(),
                device: "Mac".into(),
            };
            let mut watch = continuity.subscribe(session.clone()).unwrap();
            assert_eq!(watch.borrow_and_update().machine_id.as_ref(), Some(&here));
            let handoff = |text: &str, locator: &str, revision: Option<String>| {
                ServerOperation::SessionReadingHandoff {
                    session_id: session.clone(),
                    work_id: Some(task.id.clone()),
                    seat: seat.clone(),
                    last_read_key: TranscriptItemKey {
                        source_gen: "source".into(),
                        record_locator: locator.into(),
                        part_ordinal: 0,
                    },
                    draft_id: Some("draft".into()),
                    draft: Some(DraftText(text.into())),
                    expected_draft_revision: revision,
                    machine: Some(here.clone()),
                }
            };

            let ServerMessage::Response { result: saved, .. } =
                send(&mut client, handoff("both together", "line:7", None)).await
            else {
                panic!("handoff was refused")
            };
            assert!(watch.has_changed().unwrap());
            let state = watch.borrow_and_update().clone();
            assert_eq!(saved, serde_json::to_value(&state).unwrap());
            assert_eq!(saved["draft"]["char_count"], 13);
            assert_eq!(
                saved["handoff"]["last_read_key"]["record_locator"],
                "line:7"
            );
            assert!(matches!(
                send(&mut client, handoff("replace", "line:9", None)).await,
                ServerMessage::Error {
                    code: ErrorCode::Conflict,
                    ..
                }
            ));
            assert_eq!(continuity.read(&session).unwrap(), state);
            assert!(!watch.has_changed().unwrap());

            ownership::move_claim(&store, &task.id, &next).unwrap();
            let revision = state.draft.as_ref().unwrap().revision.clone();
            let mut peer = Client::peer(&server);
            peer.hello_as(MACHINE_CLIENT, REVISION, REVISION).await;
            // A move before forwarding or in flight must refuse the same pin.
            for connection in [&mut client, &mut peer] {
                for operation in [
                    handoff("replace", "line:9", Some(revision.clone())),
                    ServerOperation::SessionDraftSet {
                        session_id: session.clone(),
                        work_id: Some(task.id.clone()),
                        seat: seat.clone(),
                        draft_id: Some("draft".into()),
                        text: DraftText("late".into()),
                        machine: Some(here.clone()),
                    },
                    ServerOperation::SessionDraftClaim {
                        session_id: session.clone(),
                        work_id: Some(task.id.clone()),
                        seat: seat.clone(),
                        machine: Some(here.clone()),
                    },
                ] {
                    let answer = send(connection, operation).await;
                    let ServerMessage::Error {
                        code,
                        data: Some(data),
                        ..
                    } = answer
                    else {
                        panic!("expected a moved conflict, got {answer:?}")
                    };
                    assert_eq!(code, ErrorCode::Conflict);
                    assert_eq!(data["reason"], "moved");
                    assert_eq!(data["machine_id"], next.as_str());
                }
            }
            assert!(!watch.has_changed().unwrap());
            assert_eq!(continuity.read(&session).unwrap(), state);
            let kept = continuity.claim(session, seat).unwrap();
            assert_eq!(kept.text.0, "both together");
        });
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
                id: loopflow_model::id::WorkId::new(),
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
                resume: None,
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
            .send(&ClientMessage::Mark {
                id: id.into(),
                mark: answers,
            })
            .await;
        loop {
            let frame = reading(client, id).await;
            if frame["answers"] == answers {
                return frame;
            }
        }
    }

    async fn read_request(client: &mut Client, id: &str, operation: Read) -> ServerMessage {
        client
            .send(&ClientMessage::Request {
                id: id.into(),
                operation: Operation::Read(operation),
                idempotency_key: None,
            })
            .await;
        loop {
            let reply = client.receive().await.unwrap();
            match &reply {
                ServerMessage::Response { id: of, .. }
                | ServerMessage::Error { id: Some(of), .. }
                    if of == id =>
                {
                    return reply
                }
                _ => {}
            }
        }
    }

    async fn request(client: &mut Client, id: &str, operation: Read) -> serde_json::Value {
        match read_request(client, id, operation).await {
            ServerMessage::Response { result, .. } => result,
            other => panic!("{id} failed: {other:?}"),
        }
    }

    #[test]
    fn a_breaking_reader_floor_signals_shutdown_on_reads_writes_and_subscriptions() {
        use crate::lf::commands::write::Write;
        use loopflow_model::contract::SteerTarget;
        use loopflow_model::id::{LfSessionId, WorkId};

        with_empty_home(async {
            let store = home_store();
            let path = loopflow_execution::store::default_db_path();
            let mut client = Client::connect();
            client.hello(REVISION, REVISION).await;
            let session_id = LfSessionId::from("session_00000000000040008000000000000000");
            store.test_session(
                session_id.as_str(),
                &loopflow_storage::session_record::new_artifact_key(),
            );
            let preview = ClientMessage::Request {
                id: "preview".into(),
                operation: Operation::Server(ServerOperation::SteerPreview {
                    target: SteerTarget::Session {
                        session_id: session_id.clone(),
                    },
                    machine: None,
                }),
                idempotency_key: None,
            };
            client.send(&preview).await;
            let reply = client.receive().await.unwrap();
            assert!(matches!(reply, ServerMessage::Response { .. }), "{reply:?}");

            store
                .conn
                .lock()
                .unwrap()
                .execute(
                    "INSERT INTO schema_migrations(version,applied_at,reader_floor)
                 VALUES ('future',unixepoch(),'future')",
                    [],
                )
                .unwrap();
            for message in [
                preview,
                ClientMessage::Request {
                    id: "steers".into(),
                    operation: Operation::Server(ServerOperation::SessionSteers {
                        session_id,
                        work_id: None,
                        after: 0,
                        limit: 10,
                        machine: None,
                    }),
                    idempotency_key: None,
                },
                ClientMessage::Request {
                    id: "write".into(),
                    operation: Operation::Write(Write::WorkLinkSync {
                        work_id: WorkId::parse("task_00000000000040008000000000000000").unwrap(),
                    }),
                    idempotency_key: Some("write".into()),
                },
                ClientMessage::Subscribe {
                    id: "plans".into(),
                    operation: Read::WorkList {
                        root: None,
                        depth: None,
                        include_ended: true,
                    },
                    resume: None,
                },
            ] {
                let (_guard, stale) = super::watch_reader_floor(&path);
                client.send(&message).await;
                tokio::time::timeout(Duration::from_secs(5), stale.cancelled())
                    .await
                    .unwrap_or_else(|_| panic!("no shutdown signal for {message:?}"));
                let reply = client.receive().await.unwrap();
                if !matches!(message, ClientMessage::Subscribe { .. }) {
                    assert!(matches!(reply, ServerMessage::Error { .. }), "{reply:?}");
                }
            }
            client.disconnect().await;
        });
    }

    #[test]
    fn a_plan_watch_refreshes_when_a_task_changes() {
        with_empty_home(async {
            let store = home_store();
            let repo = loopflow_test_support::TestRepo::new();
            let task = create_task(&store, &repo, "Subscribed");
            let mut client = Client::connect();
            client.hello(REVISION, REVISION).await;
            let plans = Read::WorkList {
                root: None,
                depth: None,
                include_ended: true,
            };
            let initial = subscribe(&mut client, "plans", plans).await;
            assert!(initial["unavailable"].is_null(), "{initial}");
            assert!(
                initial["body"].to_string().contains("Subscribed"),
                "{initial}"
            );
            assert_eq!(confirmed(&mut client, "plans", 17).await["answers"], 17);

            // A changed Task reaches the watch through the shared invalidation path.
            {
                let mut conn = store.conn.lock().unwrap();
                let tx = conn.transaction().unwrap();
                tx.execute(
                    "UPDATE tasks SET issue_title='Updated subscribed Task' WHERE id=?1",
                    [task.id.as_str()],
                )
                .unwrap();
                tx.commit().unwrap();
            }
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
    fn served_memory_requires_a_registered_repository_even_without_a_page_grant() {
        with_empty_home(async {
            use crate::lf::commands::write::Write;
            use loopflow_storage::sqlite::plan_carriers::PERSONAL_CHANNEL;

            let store = home_store();
            let repo = loopflow_test_support::TestRepo::new();
            let directory = repo.path().canonicalize().unwrap();
            let path = directory.to_str().unwrap();
            let personal = loopflow_execution::ops::work::add_memory(
                &store,
                &loopflow_model::id::WorkId::personal_root(),
                "Private",
                "fixture",
            )
            .unwrap();
            let mut client = Client::connect();
            client.hello(REVISION, REVISION).await;
            let revision = store.planning_revision().unwrap();
            let reply = write_request(
                &mut client,
                "unregistered",
                Write::MemoryAdd {
                    repository: loopflow_model::durable::RepositoryId::new(),
                    work_id: loopflow_model::id::WorkId::new(),
                    body: "First note".into(),
                },
            )
            .await;
            assert!(
                matches!(&reply, ServerMessage::Error { code: ErrorCode::NotFound, data: Some(data), .. } if data["reason"] == "checkout_missing"),
                "{reply:?}"
            );
            assert_eq!(store.repository_id(path).unwrap(), None);
            assert!(!directory.join(".git/loopflow").exists());
            assert_eq!(store.planning_revision().unwrap(), revision);

            let task = create_task(&store, &repo, "Registered");
            let revision = store.planning_revision().unwrap();
            let reply = write_request(
                &mut client,
                "personal",
                Write::MemoryRetire {
                    repository: task.repository_id,
                    id: personal.to_string(),
                },
            )
            .await;
            assert!(
                matches!(&reply, ServerMessage::Error { sentence: Some(message), .. } if message.contains("No memory entry")),
                "{reply:?}"
            );
            assert_eq!(store.planning_revision().unwrap(), revision);
            assert!(store
                .show_memory(PERSONAL_CHANNEL, personal.as_str())
                .unwrap()
                .retired_at
                .is_none());
        });
    }

    #[test]
    fn served_memory_follows_the_registered_plan_even_without_a_checkout() {
        with_empty_home(async {
            use crate::lf::commands::write::{Write, WriteContext, WriteResult};
            use loopflow_execution::engine::steer::SteerDeliveryContext;
            use loopflow_execution::machine::wire::{Selection, Sender};

            let store = home_store();
            let repo = loopflow_test_support::TestRepo::new();
            let path = repo.path().canonicalize().unwrap();
            let task = create_task(&store, &repo, "Offline");
            let sender = Sender {
                repository: task.repository_id.clone(),
                selection: Selection::origin_only().unwrap(),
                secrets: Default::default(),
            };
            drop(repo);
            assert!(!path.exists());
            let path = path.to_str().unwrap();
            let work = task.id.clone();
            let add = |repository| Write::MemoryAdd {
                repository,
                work_id: work.clone(),
                body: "Keep the plan".into(),
            };
            let change = add(task.repository_id.clone());
            let foreign = add(loopflow_model::durable::RepositoryId::new());
            let saved = tokio::task::spawn_blocking(move || {
                let forward = |write: Write| {
                    write.run_here(
                        &sender,
                        SteerDeliveryContext::Offline,
                        &mut WriteContext::default(),
                    )
                };
                let error = forward(foreign).unwrap_err();
                assert_eq!(
                    error
                        .downcast_ref::<loopflow_execution::engine::Error>()
                        .unwrap()
                        .code,
                    ErrorCode::Invalid
                );
                let WriteResult::MemoryAdd(saved) = forward(change).unwrap() else {
                    unreachable!()
                };
                saved
            })
            .await
            .unwrap();
            let query = |work_id| Read::MemoryList {
                repository: task.repository_id.clone(),
                work_id,
                local: false,
                retired: false,
            };
            let mismatch = super::place_peer_read(
                query(work.clone()),
                &loopflow_model::durable::RepositoryId::new(),
            )
            .unwrap_err();
            assert_eq!(mismatch.code, ErrorCode::Invalid);
            let mut client = Client::connect();
            client.hello(REVISION, REVISION).await;
            let list = super::place_peer_read(query(work.clone()), &task.repository_id).unwrap();
            let result = request(&mut client, "offline", list.clone()).await;
            assert_eq!(result["selected"], work.as_str());
            assert_eq!(result["entries"][0]["id"], saved.id.as_str());
            assert_eq!(result["entries"][0]["body"], "Keep the plan");

            let other = loopflow_test_support::TestRepo::new();
            let foreign = create_task(&store, &other, "Foreign");
            let owner = foreign.id.clone();
            let foreign_add = Write::MemoryAdd {
                repository: task.repository_id.clone(),
                work_id: owner.clone(),
                body: "Outside".into(),
            };
            for reply in [
                read_request(&mut client, "foreign", query(owner)).await,
                write_request(&mut client, "foreign-add", foreign_add).await,
            ] {
                assert!(
                    matches!(
                        reply,
                        ServerMessage::Error {
                            code: ErrorCode::Invalid,
                            ..
                        }
                    ),
                    "{reply:?}"
                );
            }

            assert!(store.remove_registration(path).unwrap());
            let revision = store.planning_revision().unwrap();
            for reply in [
                read_request(&mut client, "removed-read", list).await,
                write_request(&mut client, "removed", add(task.repository_id)).await,
            ] {
                assert!(
                    matches!(&reply, ServerMessage::Error { code: ErrorCode::NotFound, data: Some(data), .. } if data["reason"] == "checkout_missing"),
                    "{reply:?}"
                );
            }
            assert_eq!(store.planning_revision().unwrap(), revision);
        });
    }

    #[test]
    fn a_memory_watch_follows_served_edits_promotions_and_retirement() {
        with_empty_home(async {
            use crate::lf::commands::write::Write;

            let store = home_store();
            let repo = loopflow_test_support::TestRepo::new();
            let task = create_task(&store, &repo, "Has memory");
            let work_id = task.id.clone();
            let query = Read::MemoryList {
                repository: task.repository_id.clone(),
                work_id: work_id.clone(),
                local: false,
                retired: false,
            };
            let mut watch = Client::connect();
            watch.hello(REVISION, REVISION).await;
            let initial = subscribe(&mut watch, "notes", query.clone()).await;
            assert_eq!(
                initial["body"]["entries"],
                serde_json::json!([]),
                "{initial}"
            );
            let mut writes = Client::connect();
            writes.hello(REVISION, REVISION).await;
            let id = write_memory(
                &mut writes,
                "add",
                Write::MemoryAdd {
                    repository: task.repository_id.clone(),
                    work_id,
                    body: "Keep the receipt.".into(),
                },
            )
            .await;
            let added = reading(&mut watch, "notes").await;
            let entry = &added["body"]["entries"][0];
            assert_eq!(entry["id"], id);
            assert_eq!(entry["owner"], added["body"]["selected"]);
            assert_eq!(entry["body"], "Keep the receipt.");
            assert!(task
                .identifier
                .contains(entry["owner_name"].as_str().unwrap()));
            assert_eq!(request(&mut writes, "list", query).await, added["body"]);

            assert_eq!(
                write_memory(
                    &mut writes,
                    "edit",
                    Write::MemoryEdit {
                        repository: task.repository_id.clone(),
                        id: id.clone(),
                        body: "Receipt\n\nKeep the immutable receipt.".into(),
                    },
                )
                .await,
                id
            );
            let edited = reading(&mut watch, "notes").await;
            assert_eq!(
                edited["body"]["entries"][0]["body"],
                "Receipt\n\nKeep the immutable receipt."
            );

            assert_eq!(
                write_memory(
                    &mut writes,
                    "promote",
                    Write::MemoryPromote {
                        repository: task.repository_id.clone(),
                        id: id.clone(),
                        target: None,
                    },
                )
                .await,
                id
            );
            let promoted = reading(&mut watch, "notes").await;
            assert_eq!(promoted["body"]["entries"][0]["id"], id);
            assert_ne!(
                promoted["body"]["entries"][0]["owner"],
                promoted["body"]["selected"]
            );
            assert_eq!(
                promoted["body"]["entries"][0]["owner"],
                task.repository_id.as_str()
            );

            assert_eq!(
                write_memory(
                    &mut writes,
                    "retire",
                    Write::MemoryRetire {
                        repository: task.repository_id,
                        id: id.clone()
                    }
                )
                .await,
                id
            );
            let retired = reading(&mut watch, "notes").await;
            assert_eq!(retired["body"]["entries"], serde_json::json!([]));

            let directory = repo.path().canonicalize().unwrap();
            assert!(store
                .remove_registration(directory.to_str().unwrap())
                .unwrap());
            let removed = reading(&mut watch, "notes").await;
            assert!(removed["unavailable"].is_string(), "{removed}");
            assert!(removed["body"].is_null(), "{removed}");
        });
    }

    async fn write_request(
        client: &mut Client,
        id: &str,
        change: crate::lf::commands::write::Write,
    ) -> ServerMessage {
        client
            .send(&ClientMessage::Request {
                id: id.into(),
                operation: Operation::Write(change),
                idempotency_key: Some(format!("write-test-{id}")),
            })
            .await;
        client.receive().await.unwrap()
    }

    async fn write_memory(
        client: &mut Client,
        id: &str,
        change: crate::lf::commands::write::Write,
    ) -> String {
        match write_request(client, id, change).await {
            ServerMessage::Response {
                id: of,
                result,
                revisions,
                ..
            } if of == id => {
                assert!(revisions.unwrap().0.contains_key("planning"));
                result["id"].as_str().unwrap().to_owned()
            }
            other => panic!("expected a saved note: {other:?}"),
        }
    }

    #[test]
    fn custom_home_watcher_exits_when_home_is_removed() {
        use super::{watch_custom_home, CustomHomeSchedule, ShutdownReason};
        use loopflow_execution::store::home_identity;
        use tokio::sync::Notify;

        let home = tempfile::tempdir().unwrap();
        let home_path = home.path().to_path_buf();
        let logs = home_path.join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        // Keep a file open under `home` (matching a detached server's log) so Linux
        // cannot rely on `IN_DELETE_SELF` firing before the descriptor closes.
        let _open_log = std::fs::File::create(logs.join("server.log")).unwrap();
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
