//! The Machine server's held terminals. One thread hosts every terminal a
//! holder keeps: it reads their output from the holders, keeps their screens,
//! serves their viewers and settles their exits. Nothing here is a process;
//! what it knows is rebuilt from the holders, the per-terminal files and the
//! store whenever a server starts.
//!
//! Every viewer enters through one socket and names its terminal on the first line.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use tokio::sync::{oneshot, watch};

use crate::engine::Error;
use crate::harness::native_session::HeldProvider;
use crate::os_process::MachineEnvironment;
use crate::terminal_holder::client::Client;
use crate::terminal_holder::wire::{self, Held};
use crate::terminal_holder::Place;
use loopflow_model::contract::Viewers;
use loopflow_model::id::{LfSessionId, TerminalId};
use loopflow_model::program_status::Records;
use loopflow_storage::sqlite::ViewerHold;

use super::held::Source;
use super::hosted::{Hosted, Pass, Watchers};
pub use super::live_tail::ObservedScreen;
use super::live_tail::ScreenSender;
use super::{dimensions, drain, wait_for_activity, STREAM_ENV, WITHIN_ENV};

/// How long a connection has to name its terminal.
pub(super) const ARRIVAL: Duration = Duration::from_secs(5);
/// How long the narrowed size stands before a rebuilt screen's size returns.
const NUDGE: Duration = Duration::from_millis(400);
/// How often an exit the store could not record is offered again.
const SETTLE_RETRY: Duration = Duration::from_secs(2);
/// How long a holder has to answer while a server starts. One that does not is
/// asked again off the server's loop, with the holder client's own patience.
const STARTUP_ANSWER: Duration = Duration::from_secs(1);
/// The longest pause between asks of a holder that has not answered.
const PENDING_RETRY: Duration = Duration::from_secs(5);
/// Whether the relay can replace an idle child in place.
#[derive(Debug, PartialEq, Eq)]
pub enum CycleReadiness {
    Ready,
    Draft,
    Unavailable,
}

struct CycleTarget {
    place: Place,
    pid: u32,
    input: CycleReadiness,
}

/// The ended child is settled. Keeping its holder connection open keeps the PTY.
#[derive(Debug)]
pub struct KeptTerminal {
    terminal: TerminalId,
    place: Place,
    client: Client,
}

/// How long a caller waits for the relay to inspect an idle prompt.
const REGISTRY_REPLY_TIMEOUT: Duration = Duration::from_secs(2);

/// What the server writes beside a terminal before asking its holder to start
/// it, so that another server instance can host the same child.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Meta {
    #[serde(deserialize_with = "Option::deserialize")]
    session: Option<LfSessionId>,
    /// Identifies the start; repeating it answers this terminal.
    request: String,
    #[serde(default)]
    direct: bool,
}

impl Meta {
    fn path(place: &Place, terminal: &TerminalId) -> PathBuf {
        place.terminal(terminal.as_str()).join("meta.json")
    }

    fn read(place: &Place, terminal: &TerminalId) -> Option<Self> {
        let bytes = std::fs::read(Self::path(place, terminal)).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    fn write(&self, place: &Place, terminal: &TerminalId) -> Result<()> {
        let path = Self::path(place, terminal);
        std::fs::create_dir_all(path.parent().expect("meta has a directory"))?;
        let draft = path.with_extension("json.draft");
        std::fs::write(&draft, serde_json::to_vec(self)?)?;
        std::fs::rename(draft, path)?;
        Ok(())
    }
}

/// Which holder start owns the prepared exit record. Older receipts carry
/// the exit alone.
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct ProviderReceipt {
    #[serde(default)]
    request: Option<String>,
    #[serde(flatten)]
    pub(super) exit: crate::harness::exit::ExitSettlement,
    #[serde(default, skip_serializing)]
    capture: Option<LegacyExitRecord>,
}

/// Pre-direct-launch receipts nested the capture key in the launcher's
/// recording state. Held native providers do not start a recorder attempt.
/// LOO-1265 removes this reader after those holders drain.
#[derive(Debug, Deserialize)]
struct LegacyExitRecord {
    key: String,
}

impl ProviderReceipt {
    pub(super) fn read(file: &Path) -> Option<Self> {
        let mut receipt: Self = super::hosted::read_kept(file)?;
        if let Some(legacy) = receipt.capture.take() {
            receipt.exit.capture_key.get_or_insert(legacy.key);
        }
        Some(receipt)
    }
}

/// A managed launch: the command to run in a holder's PTY.
#[derive(Debug, Clone)]
pub struct Start {
    pub session: Option<LfSessionId>,
    pub request: String,
    pub launch: wire::Launch,
    pub rows: u16,
    pub cols: u16,
}

/// The revision of the viewer protocol following the answer. The first exchange stays fixed,
/// so either side of an install reads the other's revision.
// Revision 4: every view types; attach carries no input claim.
pub const REVISION: u32 = 4;

/// Where connections to held terminals enter the server.
pub fn entrance() -> Result<PathBuf> {
    Ok(super::private_directory()?.join("held.sock"))
}

/// A connection speaking the viewer protocol with `terminal`. It fails when no
/// server is running, which says nothing about the terminal's agent; a server
/// that does not host the terminal answers `not_found`.
pub fn connect(terminal: &TerminalId) -> Result<UnixStream> {
    let mut socket = UnixStream::connect(entrance()?)
        .context("Loopflow server is not running; run lf server status")?;
    socket.set_read_timeout(Some(ARRIVAL))?;
    socket.write_all(&named(terminal))?;
    let mut line = Vec::new();
    loop {
        let mut byte = [0];
        match socket.read(&mut byte) {
            Ok(0) => anyhow::bail!("Loopflow server closed the connection; run lf server status"),
            Ok(_) if byte[0] == b'\n' => break,
            Ok(_) if line.len() < 128 => line.push(byte[0]),
            Ok(_) => anyhow::bail!("Loopflow server answered a terminal connection with noise"),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => {
                return Err(e).context("Loopflow server did not answer; run lf server status")
            }
        }
    }
    let answer: Answer = serde_json::from_slice(&line)?;
    if answer.revision != REVISION {
        return Err(OtherRevision {
            server: answer.revision,
        }
        .into());
    }
    match answer.answer {
        Answered::Hosted => {}
        // Not an engine error: the relay keeps trying, as for a lost server.
        Answered::Waiting => anyhow::bail!(waiting(terminal).message),
        Answered::Ended => return Err(ended(terminal).into()),
    }
    socket.set_read_timeout(None)?;
    Ok(socket)
}

/// The refusal in the entrance's answer `line`, for a client of the server
/// protocol; none when the viewer protocol follows.
pub fn refusal(line: &[u8], terminal: &TerminalId) -> Result<Option<crate::engine::Error>> {
    let answer: Answer = serde_json::from_slice(line)?;
    // The server bridging this connection is the server answering it.
    anyhow::ensure!(
        answer.revision == REVISION,
        "held terminal entrance answered revision {}",
        answer.revision
    );
    Ok(match answer.answer {
        Answered::Hosted => None,
        Answered::Waiting => Some(waiting(terminal)),
        Answered::Ended => Some(ended(terminal)),
    })
}

/// The answer while the server waits for a holder or rebuilds its terminal.
pub fn waiting(terminal: &TerminalId) -> crate::engine::Error {
    crate::engine::Error::new(
        crate::engine::ErrorCode::Unavailable,
        format!("terminal {terminal} is still being recovered; its agent keeps running"),
    )
    .with(serde_json::json!({ "resource": "holder", "terminal_id": terminal, "retry": true }))
}

/// The refusal for a terminal no server hosts: its agent exited, or it never
/// started. Attaching never starts one. An exit the store recorded carries its
/// code as `exit_code` and its Session's `provider`.
pub fn ended(terminal: &TerminalId) -> crate::engine::Error {
    let exit = crate::journal::process_ledger()
        .and_then(|store| store.terminal_exit(terminal))
        .ok()
        .flatten();
    let message = match &exit {
        Some((code, _)) => format!("the agent in terminal {terminal} exited with {code}"),
        None => {
            format!("terminal {terminal} is not running; nothing was started and no input replayed")
        }
    };
    let (code, provider) = exit.unzip();
    crate::engine::Error::new(crate::engine::ErrorCode::NotFound, message).with(
        serde_json::json!({ "terminal_id": terminal, "exit_code": code, "provider": provider.flatten() }),
    )
}

/// A server of another build answered the entrance: what follows its answer
/// is not this build's to read.
#[derive(Debug, thiserror::Error)]
#[error("Loopflow server speaks held-terminal revision {server}; this lf speaks {REVISION}")]
pub(crate) struct OtherRevision {
    pub server: u32,
}

/// The entrance's answer line: the answer and the server's revision.
#[derive(Serialize, Deserialize)]
struct Answer {
    answer: Answered,
    revision: u32,
}

/// What the entrance answers a named connection before the viewer protocol.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Answered {
    /// The viewer protocol follows.
    Hosted,
    /// The server is still recovering this terminal; ask again.
    Waiting,
    /// No live or pending holder could hold it.
    Ended,
}

/// The first line of a connection through the entrance.
pub fn named(terminal: &TerminalId) -> Vec<u8> {
    wire::line(&Named {
        terminal: terminal.clone(),
        revision: REVISION,
    })
}

#[derive(Serialize, Deserialize)]
struct Named {
    terminal: TerminalId,
    /// The sender's revision of what follows the answer.
    revision: u32,
}

struct Entry {
    hosted: Hosted,
    child: Source,
    place: Place,
    /// A screen rebuilt from the ring asks its program to repaint.
    nudge: Nudge,
    /// The Program Status last handed to the store.
    reported: Option<Records>,
}

/// Both steps read the terminal's size when they act: a view that takes the
/// size meanwhile is what the program is narrowed from and returned to.
enum Nudge {
    Idle,
    Pending,
    Narrowed { restore_at: Instant },
}

impl Nudge {
    fn resize(&mut self, replaying: bool, cols: u16, now: Instant) -> Option<u16> {
        match *self {
            Self::Pending if !replaying => {
                *self = Self::Narrowed {
                    restore_at: now + NUDGE,
                };
                Some(cols.saturating_sub(1).max(2))
            }
            Self::Narrowed { restore_at } if now >= restore_at => {
                *self = Self::Idle;
                Some(cols)
            }
            _ => None,
        }
    }

    fn deadline(&self) -> Option<Instant> {
        match *self {
            Self::Narrowed { restore_at } => Some(restore_at),
            _ => None,
        }
    }
}

/// SQLite and file settlement work dispatched off the held-terminals relay loop
/// onto the `held-status` worker thread.
pub(super) enum StoreWork {
    ProgramStatus(TerminalId, Records),
    EndShellJobs {
        terminal: TerminalId,
        pid: u32,
    },
    LeaveSnapshot {
        terminal: TerminalId,
        bytes: Vec<u8>,
    },
    ReleaseViewerHold {
        terminal: TerminalId,
        previous: Option<ViewerHold>,
    },
    Settle(Unsettled),
}

enum Command {
    Add(TerminalId, Box<Entry>),
    /// A pending holder answered, or is gone: what it held is hosted or settled.
    Resolved {
        place: Place,
        entries: Vec<(TerminalId, Entry)>,
        unsettled: Vec<Unsettled>,
    },
    ResetDraft(TerminalId, Option<u32>, Instant),
    CycleTarget(TerminalId, Option<u32>, mpsc::Sender<Option<CycleTarget>>),
    ClaimIdle {
        terminal: TerminalId,
        pid: Option<u32>,
        idle_before: Option<i64>,
        reply: mpsc::Sender<Option<Entry>>,
    },
    Viewers(TerminalId, mpsc::Sender<Option<Viewers>>),
    ObserveViewers(
        LfSessionId,
        oneshot::Sender<watch::Receiver<Option<Viewers>>>,
    ),
    ObserveSession(LfSessionId, UnixStream, oneshot::Sender<ScreenWatch>),
    /// Worker finished a settlement attempt; `retry` is `Some` when SQLite was
    /// unavailable and the exit must be retried later.
    Settled {
        terminal: TerminalId,
        retry: Option<Unsettled>,
        done: Option<mpsc::Sender<()>>,
    },
    /// The server is going; its terminals stay with their holders. A real
    /// server's exit is enough; fixtures replace one within a process.
    #[cfg(any(test, feature = "test-support"))]
    Stop,
}

/// An ended terminal whose exit the store has not recorded yet. Its
/// directory is the receipt and stays until it has.
pub(super) struct Unsettled {
    terminal: TerminalId,
    place: Place,
    outcome: TerminalExit,
    retry_at: Instant,
}

enum TerminalExit {
    Provider(Option<u8>),
    Idle,
}

impl Unsettled {
    fn new(terminal: TerminalId, place: Place, outcome: TerminalExit) -> Self {
        Self {
            terminal,
            place,
            outcome,
            retry_at: Instant::now(),
        }
    }

    fn settled(mut self, done: Option<mpsc::Sender<()>>) -> Command {
        Command::Settled {
            terminal: self.terminal.clone(),
            retry: (!self.settle()).then_some(self),
            done,
        }
    }

    /// Record an ended terminal, then drop its ring and its directory. The
    /// directory is the receipt: it goes only once the store has the exit, so a
    /// store outage leaves it for the next attempt. Whether it is settled.
    fn settle(&mut self) -> bool {
        if let Err(error) = self.record() {
            tracing::warn!(%error, terminal = %self.terminal, "terminal exit not recorded; keeping its receipt");
            self.retry_at = Instant::now() + SETTLE_RETRY;
            return false;
        }
        if let Ok(mut client) = Client::connect(&self.place) {
            let _ = client.forget(self.terminal.as_str());
        }
        remove_receipt(&self.place.terminal(self.terminal.as_str()));
        true
    }

    fn record(&self) -> Result<()> {
        use std::os::unix::process::ExitStatusExt;
        let file = exit_record_file(&self.place, &self.terminal);
        let receipt = ProviderReceipt::read(&file);
        match self.outcome {
            TerminalExit::Idle => {
                let receipt = receipt.context("idle exit receipt is missing")?;
                let store = crate::journal::process_ledger()?;
                crate::harness::exit::settle_idle_exit(&store, &receipt.exit, &self.terminal)
            }
            TerminalExit::Provider(code) => {
                if let Some(receipt) = receipt {
                    // An end nobody saw reads as killed.
                    let status = code.map_or(libc::SIGKILL, |code| i32::from(code) << 8);
                    crate::harness::exit::settle_exit(
                        &receipt.exit,
                        std::process::ExitStatus::from_raw(status),
                    );
                    super::hosted::remove_kept(&file);
                }
                Ok(crate::journal::process_ledger()?.end_terminal(&self.terminal, code)?)
            }
        }
    }

    /// A terminal that ended with nobody watching: its holder's record says
    /// how, else the outcome is unknown.
    fn recorded(place: &Place, terminal: TerminalId) -> Self {
        let code = crate::terminal_holder::recorded_exit(place, terminal.as_str())
            .ok()
            .flatten()
            .map(|exit| exit.status());
        Self::new(terminal, place.clone(), TerminalExit::Provider(code))
    }
}

/// A holder that keeps its lock and did not answer at startup: alive and slow,
/// or stopped. Its terminals are neither hosted nor ended; their views wait
/// until it answers, or until its lock is free and it is gone.
#[derive(Debug, Clone)]
struct Pending {
    place: Place,
    terminals: Vec<TerminalId>,
}

/// What a holder's listing gives a server: running terminals to host, ended
/// ones to settle, and every terminal it named.
struct TakenUp {
    entries: Vec<(TerminalId, Entry)>,
    unsettled: Vec<Unsettled>,
    known: Vec<TerminalId>,
}

#[derive(Debug)]
pub struct Registry {
    build: String,
    environment: MachineEnvironment,
    place: Place,
    commands: Mutex<mpsc::Sender<Command>>,
    waker: UnixStream,
    /// One lifetime and title worker for every held terminal.
    watchers: Watchers,
    /// Starts by request identity, so a repeated request starts nothing.
    started: Mutex<HashMap<(Option<LfSessionId>, String), TerminalId>>,
    /// The terminals hosted now and the Session each was started for.
    live: Live,
    /// The holders that have not answered this server yet.
    pending: PendingHolders,
    #[cfg(any(test, feature = "test-support"))]
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

type Live = Arc<Mutex<HashMap<TerminalId, Option<LfSessionId>>>>;
type PendingHolders = Arc<Mutex<Vec<Pending>>>;

/// A passive subscription to the hosted screen for a Session. Dropping the
/// subscription wakes the relay even when no terminal is printing.
#[derive(Debug)]
pub struct ScreenWatch {
    receiver: Option<watch::Receiver<Option<Arc<ObservedScreen>>>>,
    waker: UnixStream,
}

impl ScreenWatch {
    pub fn snapshot(&mut self) -> Option<Arc<ObservedScreen>> {
        self.receiver().borrow_and_update().clone()
    }

    pub async fn changed(&mut self) -> Result<(), watch::error::RecvError> {
        self.receiver().changed().await
    }

    fn receiver(&mut self) -> &mut watch::Receiver<Option<Arc<ObservedScreen>>> {
        self.receiver.as_mut().expect("screen watch is still alive")
    }
}

impl Drop for ScreenWatch {
    fn drop(&mut self) {
        drop(self.receiver.take());
        let _ = (&self.waker).write_all(&[1]);
    }
}

struct SessionObservation {
    sender: ScreenSender,
    terminal: Option<TerminalId>,
}

impl SessionObservation {
    fn bind(&mut self, terminal: Option<TerminalId>, terminals: &mut HashMap<TerminalId, Entry>) {
        if self.terminal == terminal {
            return;
        }
        if let Some(previous) = self.terminal.as_ref().and_then(|id| terminals.get_mut(id)) {
            previous.hosted.stop_observing_screen();
        }
        if let Some(next) = terminal.as_ref().and_then(|id| terminals.get_mut(id)) {
            next.hosted.observe_screen(self.sender.clone(), &next.child);
        }
        self.terminal = terminal;
    }
}

impl std::fmt::Debug for Command {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Add(terminal, _) => write!(f, "Add({terminal})"),
            Self::Resolved { place, .. } => write!(f, "Resolved({})", place.socket.display()),
            Self::ResetDraft(terminal, _, _) => write!(f, "ResetDraft({terminal})"),
            Self::CycleTarget(terminal, _, _) => write!(f, "CycleTarget({terminal})"),
            Self::ClaimIdle { .. } => f.write_str("ClaimIdle"),
            Self::Viewers(terminal, _) => write!(f, "Viewers({terminal})"),
            Self::ObserveViewers(session, _) => write!(f, "ObserveViewers({session})"),
            Self::ObserveSession(session, _, _) => write!(f, "ObserveSession({session})"),
            Self::Settled { terminal, .. } => write!(f, "Settled({terminal})"),
            #[cfg(any(test, feature = "test-support"))]
            Self::Stop => f.write_str("Stop"),
        }
    }
}

impl Registry {
    /// Bind the entrance, take up every terminal the holders already keep, and
    /// host them on one thread. `build` is this executable's SHA-256.
    ///
    /// The caller holds the server's lock: only one registry serves a Machine.
    pub fn open(build: &str, environment: MachineEnvironment) -> Result<Arc<Self>> {
        let path = entrance()?;
        match std::fs::remove_file(&path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
        let listener = UnixListener::bind(&path)
            .with_context(|| format!("Bind held terminal entrance {}", path.display()))?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        listener.set_nonblocking(true)?;
        let (wake, waker) = UnixStream::pair()?;
        wake.set_nonblocking(true)?;
        waker.set_nonblocking(true)?;
        let (commands, received) = mpsc::channel();
        let worker_commands = commands.clone();
        let worker_waker = waker.try_clone()?;
        let registry = Arc::new(Self {
            build: build.to_owned(),
            environment,
            place: Place::of(build)?,
            commands: Mutex::new(commands),
            waker,
            watchers: Watchers::spawn(),
            started: Mutex::new(HashMap::new()),
            live: Live::default(),
            pending: PendingHolders::default(),
            #[cfg(any(test, feature = "test-support"))]
            thread: Mutex::new(None),
        });
        let mut unsettled = Vec::new();
        let (entries, pending) = registry.adopt(&mut unsettled);
        // Ends found at startup are recorded before anyone reads the store
        // through this registry: the recovery pass would otherwise reap the
        // dead agent first, and its end would read as a move, not a death.
        unsettled.retain_mut(|exit| !exit.settle());
        *registry.pending.lock().expect("registry lock poisoned") = pending.clone();
        for holder in pending {
            let registry = registry.clone();
            spawn_with_ledger("held-pending", move || registry.retry(holder))?;
        }
        let (pending, live) = (registry.pending.clone(), registry.live.clone());
        let _thread = spawn_with_ledger("held-terminals", move || {
            run(
                listener,
                wake,
                received,
                worker_commands,
                worker_waker,
                entries,
                pending,
                unsettled,
                live,
            )
        })?;
        #[cfg(any(test, feature = "test-support"))]
        {
            *registry.thread.lock().expect("registry lock poisoned") = Some(_thread);
        }
        Ok(registry)
    }

    /// Stop hosting. Every terminal stays with its holder for the next server.
    #[cfg(any(test, feature = "test-support"))]
    pub fn close(&self) {
        let _ = self.send(Command::Stop);
        if let Some(thread) = self.thread.lock().expect("registry lock poisoned").take() {
            let _ = thread.join();
        }
    }

    /// The running terminal started for `session`.
    pub fn session_terminal(&self, session: &LfSessionId) -> Option<TerminalId> {
        self.session_terminal_for(session, None)
    }

    /// The running terminal started for `session`: `wanted` when it is still
    /// running for `session`, else any running terminal for `session`.
    pub fn session_terminal_for(
        &self,
        session: &LfSessionId,
        wanted: Option<&TerminalId>,
    ) -> Option<TerminalId> {
        let live = self.live.lock().expect("registry lock poisoned");
        if let Some(wanted) = wanted {
            if live.get(wanted).and_then(Option::as_ref) == Some(session) {
                return Some(wanted.clone());
            }
        }
        live.iter()
            .find(|(_, held)| held.as_ref() == Some(session))
            .map(|(terminal, _)| terminal.clone())
    }

    /// Who is watching `session`'s running terminal; none when it has none here.
    pub fn viewers(&self, session: &LfSessionId) -> Result<Option<Viewers>> {
        let Some(terminal) = self.session_terminal(session) else {
            return Ok(None);
        };
        let (reply, viewers) = mpsc::channel();
        self.send(Command::Viewers(terminal, reply))?;
        viewers
            .recv_timeout(REGISTRY_REPLY_TIMEOUT)
            .context("held terminal did not answer the viewer check")
    }

    /// Wake Session reads when views attach, detach, or take the terminal size.
    pub async fn observe_viewers(
        &self,
        session: &LfSessionId,
    ) -> Result<watch::Receiver<Option<Viewers>>> {
        let (reply, observed) = oneshot::channel();
        self.send(Command::ObserveViewers(session.clone(), reply))?;
        Ok(tokio::time::timeout(REGISTRY_REPLY_TIMEOUT, observed)
            .await
            .context("held terminal did not answer the viewer observation")??)
    }

    /// Read the Session's hosted screen without a terminal viewer.
    pub async fn observe_session(&self, session: &LfSessionId) -> Result<ScreenWatch> {
        let (reply, observed) = oneshot::channel();
        self.send(Command::ObserveSession(
            session.clone(),
            self.waker.try_clone()?,
            reply,
        ))?;
        Ok(tokio::time::timeout(REGISTRY_REPLY_TIMEOUT, observed)
            .await
            .context("held terminal did not answer the screen observation")??)
    }

    /// A provider turn began or ended. Earlier input belongs to that turn.
    pub fn reset_draft(&self, terminal: &TerminalId, pid: Option<u32>, at: Instant) -> Result<()> {
        self.send(Command::ResetDraft(terminal.clone(), pid, at))
    }

    /// Can the holder end this child without dropping a draft?
    pub fn cycle_readiness(&self, terminal: &TerminalId, pid: u32) -> Result<CycleReadiness> {
        Ok(self
            .cycle_target(terminal, Some(pid))?
            .map_or(CycleReadiness::Unavailable, |target| target.input))
    }

    fn cycle_target(&self, terminal: &TerminalId, pid: Option<u32>) -> Result<Option<CycleTarget>> {
        let (reply, target) = mpsc::channel();
        self.send(Command::CycleTarget(terminal.clone(), pid, reply))?;
        target
            .recv_timeout(REGISTRY_REPLY_TIMEOUT)
            .context("held terminal did not answer the cycle check")
    }

    /// Wait for an actual exit, then settle the old attachment before the
    /// caller can prepare a replacement. The current viewer remains attached.
    pub fn end_for_wake(&self, terminal: &TerminalId, pid: u32) -> Result<Option<KeptTerminal>> {
        self.end_child(terminal, self.cycle_target(terminal, Some(pid))?)
    }

    /// An in-memory inventory, bounded by what this Machine actually hosts.
    pub fn hosted_session_terminals(&self) -> Vec<TerminalId> {
        self.live
            .lock()
            .expect("registry lock poisoned")
            .iter()
            .filter(|(_, session)| session.is_some())
            .map(|(terminal, _)| terminal.clone())
            .collect()
    }

    /// Park the current provider without cycling its terminal. The caller
    /// holds the Session launch lock and has rechecked persisted activity.
    pub fn end_for_idle(
        &self,
        target: &loopflow_storage::sqlite::session_idle::ResidentSession,
        idle_before: Option<i64>,
    ) -> Result<bool> {
        let terminal = &target.terminal;
        let (reply, claim) = mpsc::channel();
        self.send(Command::ClaimIdle {
            terminal: terminal.clone(),
            pid: target.attached_pid,
            idle_before,
            reply,
        })?;
        let Some(entry) = claim
            .recv_timeout(REGISTRY_REPLY_TIMEOUT)
            .context("held terminal did not answer the idle check")?
        else {
            return Ok(false);
        };
        let ended = (|| {
            let receipt = ProviderReceipt::read(&exit_record_file(&entry.place, terminal))
                .context("held provider has no exit receipt")?;
            let store = crate::journal::process_ledger()?;
            if receipt.exit.session != target.session.as_str()
                || receipt.exit.attachment.agent_process_id != target.agent
                || store.session_attachment(&receipt.exit.session)?.as_ref()
                    != Some(&receipt.exit.attachment)
            {
                return Ok(false);
            }
            Ok::<_, anyhow::Error>(
                Client::connect(&entry.place)?
                    .end(terminal.as_str(), entry.child.pid())?
                    .is_some(),
            )
        })();
        if !matches!(ended, Ok(true)) {
            // Back on the relay, the existing reader can observe a natural
            // exit or continue serving the child if the holder refused End.
            self.send(Command::Add(terminal.clone(), Box::new(entry)))?;
            return ended;
        }

        let exit = Unsettled::new(terminal.clone(), entry.place, TerminalExit::Idle);
        let (ack, done) = mpsc::channel();
        self.send(exit.settled(Some(ack)))?;
        done.recv_timeout(REGISTRY_REPLY_TIMEOUT)
            .context("held terminal did not acknowledge the idle stop")?;
        Ok(true)
    }

    /// A confirmed switch owns the Session launch lock. The holder names its
    /// foreground child, which can be a client of a separate provider process.
    pub fn end_for_switch(
        &self,
        terminal: &TerminalId,
        before_end: impl FnOnce() -> Result<()>,
    ) -> Result<KeptTerminal> {
        let target = self.cycle_target(terminal, None)?;
        match target.as_ref().map(|target| &target.input) {
            Some(CycleReadiness::Ready) => before_end()?,
            Some(CycleReadiness::Draft) => {
                anyhow::bail!("The terminal has a draft. Submit it before switching agents.")
            }
            _ => anyhow::bail!("The previous terminal could not be replaced"),
        }
        self.end_child(terminal, target)?
            .context("The previous terminal could not be replaced")
    }

    fn end_child(
        &self,
        terminal: &TerminalId,
        target: Option<CycleTarget>,
    ) -> Result<Option<KeptTerminal>> {
        let Some(CycleTarget {
            place,
            pid,
            input: CycleReadiness::Ready,
        }) = target
        else {
            return Ok(None);
        };
        let mut client = Client::connect(&place)?;
        let Some(exit) = client.end(terminal.as_str(), pid)? else {
            return Ok(None);
        };
        let file = exit_record_file(&place, terminal);
        let record = ProviderReceipt::read(&file).context("ended provider has no exit receipt")?;
        let status = super::held::Ended::Exited(exit).status();
        crate::harness::exit::settle_exit(&record.exit, status);
        let store = crate::journal::process_ledger()?;
        anyhow::ensure!(
            store.session_attachment(&record.exit.session)?.as_ref()
                != Some(&record.exit.attachment),
            "ended provider still holds its Session attachment"
        );
        super::hosted::remove_kept(&file);
        Ok(Some(KeptTerminal {
            terminal: terminal.clone(),
            place,
            client,
        }))
    }

    /// The terminal a holder that has not answered yet may be running for
    /// `session`: `wanted` when that holder keeps it, else the one started for
    /// the Session.
    pub fn pending_terminal(
        &self,
        session: &LfSessionId,
        wanted: Option<&TerminalId>,
    ) -> Option<TerminalId> {
        let pending = self.pending.lock().expect("registry lock poisoned");
        let mut kept = pending.iter().flat_map(|holder| {
            holder
                .terminals
                .iter()
                .map(move |terminal| (&holder.place, terminal))
        });
        match wanted {
            Some(wanted) => kept.find(|(_, terminal)| *terminal == wanted),
            None => kept.find(|(place, terminal)| {
                Meta::read(place, terminal)
                    .and_then(|meta| meta.session)
                    .as_ref()
                    == Some(session)
            }),
        }
        .map(|(_, terminal)| terminal.clone())
    }

    /// A terminal already kept for this Session, including a holder still
    /// answering this server's startup inventory.
    pub fn held_terminal(&self, session: &LfSessionId) -> Option<TerminalId> {
        self.pending_terminal(session, None)
            .or_else(|| self.session_terminal(session))
    }

    /// Whether any terminal is currently hosted or waiting on a pending holder.
    pub fn has_active_terminals(&self) -> bool {
        !self.live.lock().expect("registry lock poisoned").is_empty()
            || !self
                .pending
                .lock()
                .expect("registry lock poisoned")
                .is_empty()
    }

    /// Start `start`'s command in this build's holder and host it. Repeating a
    /// request answers the terminal it already started.
    pub fn start(&self, start: Start) -> Result<TerminalId> {
        let mut started = self.started.lock().expect("registry lock poisoned");
        let key = (start.session.clone(), start.request.clone());
        if let Some(terminal) = started.get(&key) {
            return Ok(terminal.clone());
        }
        let terminal = TerminalId::new();
        let meta = Meta {
            session: start.session.clone(),
            request: start.request.clone(),
            direct: false,
        };
        meta.write(&self.place, &terminal)?;
        crate::journal::process_ledger()?.create_terminal(&terminal, &self.build)?;
        let request = held_start(
            &terminal,
            &meta.request,
            start.launch,
            start.rows,
            start.cols,
        );
        if let Err(error) = self.launch_terminal(&terminal, &meta, request, None) {
            if !Error::is_outcome_unknown(&error) {
                remove_receipt(&self.place.terminal(terminal.as_str()));
                let _ = crate::journal::process_ledger()
                    .and_then(|store| store.end_terminal(&terminal, None));
            }
            return Err(error);
        }
        started.insert(key, terminal.clone());
        Ok(terminal)
    }

    /// Prepare a Session in its terminal's receipt directory, then hand the
    /// attachment to the holder's child before serving the terminal.
    #[allow(clippy::too_many_arguments)]
    pub fn start_session(
        &self,
        session: &LfSessionId,
        mut kept: Option<KeptTerminal>,
        request: String,
        rows: u16,
        cols: u16,
        placement: Option<String>,
        prepare: impl FnOnce(&TerminalId, &Path) -> Result<HeldProvider>,
    ) -> Result<TerminalId> {
        let terminal = kept
            .as_ref()
            .map_or_else(TerminalId::new, |kept| kept.terminal.clone());
        let place = kept.as_ref().map_or(&self.place, |kept| &kept.place);
        let directory = place.terminal(terminal.as_str());
        let meta = Meta {
            session: Some(session.clone()),
            request: request.clone(),
            direct: true,
        };
        let store = crate::journal::process_ledger()?;
        if kept.is_none() {
            meta.write(place, &terminal)?;
        }
        let replacing = kept.is_some();
        let discard = || {
            if replacing {
                super::hosted::remove_kept(&directory.join(super::hosted::EXIT_RECORD));
            } else {
                remove_receipt(&directory);
                let _ = store.end_terminal(&terminal, None);
            }
        };
        let prepare = || -> Result<_> {
            if !replacing {
                store.create_terminal(&terminal, &self.build)?;
            }
            prepare(&terminal, &directory)
        };
        let mut provider = prepare().inspect_err(|_| discard())?;
        let launched = (|| {
            keep_provider(&directory, &request, &provider)?;
            let launch = wire::Launch {
                command: std::mem::take(&mut provider.client.launch),
                placement,
            };
            let request = held_start(&terminal, &request, launch, rows, cols);
            if let Some(kept) = &mut kept {
                // End keeps this PTY on its connection until the replacement starts.
                let child = start_child(&kept.place, &mut kept.client, request)?;
                record_opened(&provider, &terminal, child);
                Ok(())
            } else {
                self.launch_terminal(&terminal, &meta, request, Some(&provider))
            }
        })();
        if let Err(error) = launched {
            // Recovery needs the receipts if the holder may have started the child.
            if !Error::is_outcome_unknown(&error) {
                provider.failed();
                discard();
            }
            return Err(error);
        }
        self.started
            .lock()
            .expect("registry lock poisoned")
            .insert((Some(session.clone()), request), terminal.clone());
        Ok(terminal)
    }

    pub fn started_session(&self, session: &LfSessionId, request: &str) -> Option<TerminalId> {
        self.started
            .lock()
            .expect("registry lock poisoned")
            .get(&(Some(session.clone()), request.to_owned()))
            .cloned()
    }

    fn launch_terminal(
        &self,
        terminal: &TerminalId,
        meta: &Meta,
        request: wire::Start,
        provider: Option<&HeldProvider>,
    ) -> Result<()> {
        let mut client = Client::ensure(&self.place, &self.build)?;
        let holder = client.hello()?;
        let child = start_child(&self.place, &mut client, request)?;
        if let Some(provider) = provider {
            record_opened(provider, terminal, child);
        }
        let host = || {
            let entry = Entry::new(self, &self.place, terminal, child.pid, 0, holder.revision)?;
            self.live
                .lock()
                .expect("registry lock poisoned")
                .insert(terminal.clone(), meta.session.clone());
            self.send(Command::Add(terminal.clone(), Box::new(entry)))
        };
        host().map_err(|error| crate::engine::Error::outcome_unknown(&error).into())
    }

    fn send(&self, command: Command) -> Result<()> {
        self.commands
            .lock()
            .expect("registry lock poisoned")
            .send(command)
            .ok()
            .context("held terminal loop has stopped")?;
        let _ = (&self.waker).write_all(&[1]);
        Ok(())
    }

    /// Take up what the holders keep: running terminals are hosted again under
    /// their ids, and exits that happened with no server running are settled.
    /// A holder that keeps its lock and does not answer is pending, never given up.
    fn adopt(&self, unsettled: &mut Vec<Unsettled>) -> (Vec<(TerminalId, Entry)>, Vec<Pending>) {
        let mut entries = Vec::new();
        let mut pending = Vec::new();
        let mut known = Vec::new();
        for place in holders() {
            let taken = Client::connect_within(&place, STARTUP_ANSWER)
                .map_err(anyhow::Error::from)
                .and_then(|client| self.take_up(&place, client));
            match taken {
                Ok(taken) => {
                    entries.extend(taken.entries);
                    unsettled.extend(taken.unsettled);
                    known.extend(taken.known);
                }
                // Gone; the store's running terminals below settle what it held.
                Err(_) if !place.claimed() => {}
                Err(error) => {
                    tracing::warn!(%error, socket = %place.socket.display(), "holder did not answer at startup; retrying");
                    let terminals = kept(&place);
                    known.extend(terminals.iter().cloned());
                    pending.push(Pending { place, terminals });
                }
            }
        }
        // A Machine with no store recorded nothing, and starting a server
        // creates none.
        if !crate::journal::ledger_exists() {
            return (entries, pending);
        }
        // A terminal the store still calls running whose holder is gone.
        let recorded = crate::journal::process_ledger()
            .and_then(|store| store.running_terminals())
            .unwrap_or_default();
        for (terminal, build) in recorded {
            if known.contains(&terminal) {
                continue;
            }
            let Ok(place) = Place::of(&build) else {
                continue;
            };
            if let Some(holder) = pending.iter_mut().find(|holder| holder.place == place) {
                holder.terminals.push(terminal);
                continue;
            }
            if place.claimed() && !Meta::read(&place, &terminal).is_some_and(|meta| meta.direct) {
                // A launcher from an older build could be establishing its own record.
                continue;
            }
            unsettled.push(Unsettled::recorded(&place, terminal));
        }
        (entries, pending)
    }

    /// Take up what the holder at `place` lists.
    fn take_up(&self, place: &Place, mut client: Client) -> Result<TakenUp> {
        let holder = client.hello()?;
        let listed = client.list()?;
        let mut taken = TakenUp {
            entries: Vec::new(),
            unsettled: Vec::new(),
            known: Vec::new(),
        };
        for held in listed {
            let Ok(terminal) = TerminalId::parse(&held.terminal) else {
                continue;
            };
            taken.known.push(terminal.clone());
            if let Some(exit) = &held.exit {
                let receipt = ProviderReceipt::read(&exit_record_file(place, &terminal));
                // If the server stopped during wake preparation, the exit
                // in inventory belongs to the old child. Settle preparation
                // as lost, even when that old child exited cleanly.
                let code = receipt
                    .and_then(|receipt| receipt.request)
                    .is_none_or(|request| request == held.request)
                    .then(|| exit.status());
                taken.unsettled.push(Unsettled::new(
                    terminal,
                    place.clone(),
                    TerminalExit::Provider(code),
                ));
                continue;
            }
            match self.readopt(place, &terminal, &held, holder.revision) {
                Ok(entry) => taken.entries.push((terminal, entry)),
                Err(error) => {
                    tracing::warn!(%error, %terminal, "held terminal could not be hosted again")
                }
            }
        }
        Ok(taken)
    }

    /// Ask a pending holder again, waiting longer each time, until it answers
    /// and is taken up as at startup, or has let go of its lock and is gone.
    fn retry(&self, holder: Pending) {
        let mut wait = Duration::from_millis(200);
        loop {
            std::thread::sleep(wait);
            let (entries, unsettled) = match Client::connect(&holder.place) {
                Err(_) if holder.place.claimed() => {
                    wait = (wait * 2).min(PENDING_RETRY);
                    continue;
                }
                Err(_) => {
                    // Gone: what it held ended with nobody watching.
                    let unsettled = holder
                        .terminals
                        .iter()
                        .map(|terminal| Unsettled::recorded(&holder.place, terminal.clone()))
                        .collect();
                    (Vec::new(), unsettled)
                }
                Ok(client) => match self.take_up(&holder.place, client) {
                    Ok(mut taken) => {
                        for terminal in &holder.terminals {
                            if !taken.known.contains(terminal)
                                && Meta::read(&holder.place, terminal)
                                    .is_some_and(|meta| meta.direct)
                            {
                                taken
                                    .unsettled
                                    .push(Unsettled::recorded(&holder.place, terminal.clone()));
                            }
                        }
                        (taken.entries, taken.unsettled)
                    }
                    Err(error) => {
                        tracing::debug!(%error, socket = %holder.place.socket.display(), "holder still not answering");
                        wait = (wait * 2).min(PENDING_RETRY);
                        continue;
                    }
                },
            };
            // A stopped loop has nothing left to tell.
            let _ = self.send(Command::Resolved {
                place: holder.place,
                entries,
                unsettled,
            });
            return;
        }
    }

    fn readopt(
        &self,
        place: &Place,
        terminal: &TerminalId,
        held: &Held,
        revision: u32,
    ) -> Result<Entry> {
        let meta = Meta::read(place, terminal)
            .with_context(|| format!("terminal {terminal} has no readable meta.json"))?;
        if meta.direct {
            if let Some(record) = ProviderReceipt::read(&exit_record_file(place, terminal)) {
                if let Err(error) = crate::journal::process_ledger()
                    .map_err(anyhow::Error::from)
                    .and_then(|store| record_child(&store, &record.exit, held.child))
                {
                    tracing::warn!(%error, %terminal, "could not recover held provider identity");
                }
            }
        }
        self.started.lock().expect("registry lock poisoned").insert(
            (meta.session.clone(), meta.request.clone()),
            terminal.clone(),
        );
        self.live
            .lock()
            .expect("registry lock poisoned")
            .insert(terminal.clone(), meta.session.clone());
        let mut entry = Entry::new(
            self,
            place,
            terminal,
            held.child.pid,
            held.ring_start,
            revision,
        )?;
        entry
            .hosted
            .take_up(held.rows, held.cols, held.ring_start, held.written);
        // The screen is rebuilt from the ring, then the program repaints what
        // the ring no longer holds of the visible screen.
        entry.nudge = Nudge::Pending;
        Ok(entry)
    }
}

fn keep_provider(directory: &Path, request: &str, provider: &HeldProvider) -> Result<()> {
    super::hosted::write_kept(
        &directory.join(super::hosted::EXIT_RECORD),
        &ProviderReceipt {
            request: Some(request.to_owned()),
            exit: provider.exit.clone(),
            capture: None,
        },
    )?;
    super::hosted::write_kept(
        &directory.join(super::hosted::NATIVE_CLIENT),
        &super::hosted::NativeStarted {
            exit: provider.leave.clone(),
            detach: provider.detach.clone(),
        },
    )?;
    if !provider.exit.client {
        let mut command = std::process::Command::new(&provider.client.launch.argv[0]);
        command.args(&provider.client.launch.argv[1..]);
        let exit = &provider.exit;
        provider
            .store
            .with_session_attachment(&exit.session, &exit.attachment, || {
                provider.store.record_agent_process_launch(
                    &exit.session,
                    &exit.attachment,
                    &command,
                    true,
                )
            })?;
    }
    Ok(())
}

/// An unanswered start may have started the child. Reconcile it with the inventory.
fn start_child(
    place: &Place,
    client: &mut Client,
    request: wire::Start,
) -> Result<wire::ChildIdentity> {
    let (terminal, id) = (request.terminal.clone(), request.request.clone());
    match client.start(request) {
        Ok(child) => Ok(child),
        Err(error) => match Client::connect(place)
            .map_err(anyhow::Error::from)
            .and_then(|mut client| client.list())
        {
            Ok(listed) => listed
                .into_iter()
                .find(|held| held.terminal == terminal && held.request == id)
                .map(|held| held.child)
                .ok_or(error),
            Err(_) => Err(
                crate::engine::Error::outcome_unknown(&error.context(format!(
                    "terminal {terminal} may have started; its holder is not answering"
                )))
                .into(),
            ),
        },
    }
}

fn record_opened(provider: &HeldProvider, terminal: &TerminalId, child: wire::ChildIdentity) {
    if let Err(error) = record_child(&provider.store, &provider.exit, child) {
        tracing::warn!(%error, %terminal, "could not record held provider identity");
    }
    let now = time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000;
    if let Err(error) = provider
        .store
        .record_session_opened(&provider.exit.session, now as i64)
    {
        tracing::warn!(%error, %terminal, "could not record Session opening");
    }
}

fn record_child(
    store: &loopflow_storage::sqlite::SqliteStore,
    exit: &crate::harness::exit::ExitSettlement,
    child: wire::ChildIdentity,
) -> Result<()> {
    let birth = child
        .started_at
        .context("holder did not report the child's birth time")?;
    store.record_attachment_holder(
        &exit.session,
        &exit.attachment,
        child.pid,
        birth,
        !exit.client,
    )?;
    Ok(())
}

impl Registry {
    /// Base environment for a terminal prepared by this Machine.
    pub fn machine_environment(
        &self,
        machine: &loopflow_storage::child::ChildExecutionContext,
    ) -> BTreeMap<String, String> {
        let mut env = self.environment.to_variables();
        env.insert("LF_HOME".into(), machine.lf_home.display().to_string());
        env.insert("LF_BIN".into(), machine.lf_bin.display().to_string());
        held_environment(&mut env);
        env
    }
}

fn held_environment(env: &mut BTreeMap<String, String>) {
    for name in crate::terminal_host::HOST_CONTEXT.iter().copied().chain([
        WITHIN_ENV,
        STREAM_ENV,
        "LF_TERMINAL_ID",
        "LF_TERMINAL_TTY",
        "LF_SERVER",
        "LF_SERVER_STATUS",
        super::RELAY_FOCUSED_ENV,
    ]) {
        env.remove(name);
    }
    for (name, default) in [("TERM", "xterm-256color"), ("COLORTERM", "truecolor")] {
        let value = env.entry(name.into()).or_default();
        if value.is_empty() {
            *value = default.into();
        }
    }
    env.insert("TERM_PROGRAM".into(), "ghostty".into());
    // Pi in a Session or Shell can have a remote viewer even without SSH.
    env.entry("PI_CLIPBOARD_OSC52".into())
        .or_insert_with(|| "1".into());
}

fn held_start(
    terminal: &TerminalId,
    request: &str,
    mut launch: wire::Launch,
    rows: u16,
    cols: u16,
) -> wire::Start {
    held_environment(&mut launch.command.env);
    launch
        .command
        .env
        .insert(WITHIN_ENV.into(), terminal.to_string());
    let (rows, cols) = dimensions(rows, cols);
    wire::Start {
        terminal: terminal.to_string(),
        request: request.to_owned(),
        launch,
        rows,
        cols,
    }
}

/// Every holder socket in this Machine's private directory, by its place.
fn holders() -> Vec<Place> {
    let Ok(private) = super::private_directory() else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(&private) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let short = name.strip_prefix("holder-")?.strip_suffix(".sock")?;
            Place::of(short).ok()
        })
        .collect()
}

/// The terminals whose directories `place` keeps.
fn kept(place: &Place) -> Vec<TerminalId> {
    let Ok(entries) = std::fs::read_dir(&place.state) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| TerminalId::parse(entry.file_name().to_str()?).ok())
        .collect()
}

/// A named thread that records into its spawner's store: fixtures pin a test
/// ledger per thread.
fn spawn_with_ledger(
    name: &str,
    work: impl FnOnce() + Send + 'static,
) -> io::Result<std::thread::JoinHandle<()>> {
    #[cfg(any(test, feature = "test-support"))]
    let ledger = crate::journal::test_ledger_path();
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            #[cfg(any(test, feature = "test-support"))]
            if let Some(ledger) = ledger {
                return crate::journal::with_test_ledger(ledger, work);
            }
            work()
        })
}

/// Handle every SQLite and filesystem side effect for held terminals off the
/// relay loop: a locked store delays status/settlement recording, never
/// keystrokes or PTY output. Only the newest Program Status per terminal is
/// written when bursts queue up.
fn run_store_worker(
    work: mpsc::Receiver<StoreWork>,
    commands: mpsc::Sender<Command>,
    waker: UnixStream,
) {
    let mut gap = crate::store::RecordingGap::default();
    let mut sequences: HashMap<TerminalId, i64> = HashMap::new();
    let notify = |cmd: Command| {
        if commands.send(cmd).is_ok() {
            let _ = (&waker).write_all(&[1]);
        }
    };
    while let Ok(first) = work.recv() {
        let mut newest_status: HashMap<TerminalId, Records> = HashMap::new();
        let mut actions: Vec<StoreWork> = Vec::new();
        for item in std::iter::once(first).chain(work.try_iter()) {
            match item {
                StoreWork::ProgramStatus(terminal, records) => {
                    newest_status.insert(terminal, records);
                }
                other => actions.push(other),
            }
        }
        for (terminal, records) in newest_status {
            let sequence = sequences.entry(terminal.clone()).or_default();
            *sequence += 1;
            let recorded = crate::journal::process_ledger()
                .and_then(|store| store.record_held_program_status(&terminal, *sequence, &records));
            match recorded {
                Ok(_) => gap.recovered(),
                Err(error) => gap.note("held terminal program status", &format!("{error:#}")),
            }
        }
        for action in actions {
            match action {
                StoreWork::ProgramStatus(..) => unreachable!("separated above"),
                StoreWork::EndShellJobs { terminal, pid } => {
                    let is_shell = crate::journal::process_ledger()
                        .and_then(|store| store.is_shell_terminal(&terminal))
                        .unwrap_or(false);
                    if is_shell {
                        let _ = spawn_with_ledger("shell-jobs", move || {
                            let settled = crate::os_process::terminate_shell_jobs(pid)
                                .map_err(anyhow::Error::from)
                                .and_then(|()| {
                                    Ok(crate::journal::process_ledger()?
                                        .settle_shell_jobs(&terminal)?)
                                });
                            if let Err(error) = settled {
                                tracing::error!(
                                    %terminal,
                                    %error,
                                    "Shell job cleanup remains pending"
                                );
                            }
                        });
                    }
                }
                StoreWork::LeaveSnapshot { terminal, bytes } => {
                    super::snapshot::write_encoded(&terminal, bytes);
                }
                StoreWork::ReleaseViewerHold { terminal, previous } => {
                    super::release_viewer_hold(&terminal, previous);
                }
                StoreWork::Settle(exit) => notify(exit.settled(None)),
            }
        }
    }
}

/// A connection that has not named its terminal yet.
struct Arriving {
    socket: UnixStream,
    line: Vec<u8>,
    since: Instant,
}

impl Arriving {
    /// The terminal named, once the whole line is here. Read a byte at a
    /// time: what follows the line belongs to the terminal's host.
    fn named(&mut self) -> io::Result<Option<Named>> {
        loop {
            let mut byte = [0];
            match self.socket.read(&mut byte) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(_) if byte[0] == b'\n' => {
                    return Ok(Some(serde_json::from_slice(&self.line)?));
                }
                Ok(_) if self.line.len() >= 128 => return Err(io::ErrorKind::InvalidData.into()),
                Ok(_) => self.line.push(byte[0]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(None),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run(
    listener: UnixListener,
    wake: UnixStream,
    commands: mpsc::Receiver<Command>,
    worker_commands: mpsc::Sender<Command>,
    worker_waker: UnixStream,
    adopted: Vec<(TerminalId, Entry)>,
    pending: PendingHolders,
    mut unsettled: Vec<Unsettled>,
    live: Live,
) {
    let (worker, work_rx) = mpsc::channel();
    if let Err(error) = spawn_with_ledger("held-status", move || {
        run_store_worker(work_rx, worker_commands, worker_waker)
    }) {
        tracing::warn!(%error, "held terminals' store worker did not start");
    }
    let mut terminals: HashMap<TerminalId, Entry> = adopted.into_iter().collect();
    let mut observations: HashMap<LfSessionId, SessionObservation> = HashMap::new();
    let mut viewer_observations = HashMap::<LfSessionId, watch::Sender<Option<Viewers>>>::new();
    let mut settling: HashSet<TerminalId> = HashSet::new();
    let mut arriving: Vec<Arriving> = Vec::new();
    loop {
        while let Ok((socket, _)) = listener.accept() {
            if socket.set_nonblocking(true).is_ok() {
                arriving.push(Arriving {
                    socket,
                    line: Vec::new(),
                    since: Instant::now(),
                });
            }
        }
        drain(&wake);
        let mut cycle_checks = Vec::new();
        let mut idle_checks = Vec::new();
        for command in commands.try_iter() {
            match command {
                Command::Add(terminal, entry) => {
                    settling.remove(&terminal);
                    terminals.insert(terminal.clone(), *entry);
                    if !observations.is_empty() {
                        let session = live
                            .lock()
                            .expect("registry lock poisoned")
                            .get(&terminal)
                            .cloned()
                            .flatten();
                        if let Some(observer) =
                            session.as_ref().and_then(|id| observations.get_mut(id))
                        {
                            observer.bind(Some(terminal), &mut terminals);
                        }
                    }
                }
                Command::Resolved {
                    place,
                    entries,
                    unsettled: ended,
                } => {
                    pending
                        .lock()
                        .expect("registry lock poisoned")
                        .retain(|holder| holder.place != place);
                    for (terminal, entry) in entries {
                        terminals.insert(terminal.clone(), entry);
                        if !observations.is_empty() {
                            let session = live
                                .lock()
                                .expect("registry lock poisoned")
                                .get(&terminal)
                                .cloned()
                                .flatten();
                            if let Some(observer) = session
                                .as_ref()
                                .and_then(|id| observations.get_mut(id))
                                .filter(|observer| observer.terminal.is_none())
                            {
                                observer.bind(Some(terminal), &mut terminals);
                            }
                        }
                    }
                    unsettled.extend(ended);
                }
                Command::ResetDraft(terminal, pid, at) => {
                    if let Some(entry) = terminals
                        .get_mut(&terminal)
                        .filter(|entry| pid.is_none_or(|pid| entry.child.owns(pid)))
                    {
                        entry.hosted.reset_draft(at);
                    }
                }
                Command::CycleTarget(terminal, pid, reply) => {
                    cycle_checks.push((terminal, pid, reply));
                }
                Command::ClaimIdle {
                    terminal,
                    pid,
                    idle_before,
                    reply,
                } => idle_checks.push((terminal, pid, idle_before, reply)),
                Command::Viewers(terminal, reply) => {
                    let _ =
                        reply.send(terminals.get(&terminal).map(|entry| entry.hosted.viewers()));
                }
                Command::ObserveViewers(session, reply) => {
                    let sender = viewer_observations
                        .entry(session)
                        .or_insert_with(|| watch::channel(None).0);
                    let _ = reply.send(sender.subscribe());
                }
                Command::ObserveSession(session, waker, reply) => {
                    let observer = observations.entry(session.clone()).or_insert_with(|| {
                        let (sender, _) = watch::channel(None);
                        SessionObservation {
                            sender,
                            terminal: None,
                        }
                    });
                    let receiver = observer.sender.subscribe();
                    if observer.terminal.is_none() {
                        let terminal = live
                            .lock()
                            .expect("registry lock poisoned")
                            .iter()
                            .find(|(terminal, held)| {
                                held.as_ref() == Some(&session)
                                    && terminals
                                        .get(*terminal)
                                        .is_some_and(|entry| !entry.child.drained())
                            })
                            .map(|(terminal, _)| terminal.clone());
                        observer.bind(terminal, &mut terminals);
                    }
                    let _ = reply.send(ScreenWatch {
                        receiver: Some(receiver),
                        waker,
                    });
                }
                Command::Settled {
                    terminal,
                    retry,
                    done,
                } => {
                    settling.remove(&terminal);
                    if let Some(exit) = retry {
                        unsettled.push(exit);
                    } else {
                        // Idle stops reserve their placement until the exit commits.
                        live.lock()
                            .expect("registry lock poisoned")
                            .remove(&terminal);
                    }
                    if let Some(done) = done {
                        let _ = done.send(());
                    }
                }
                #[cfg(any(test, feature = "test-support"))]
                Command::Stop => return,
            }
        }
        observations.retain(|_, observer| {
            if observer.sender.is_closed() {
                observer.bind(None, &mut terminals);
                return false;
            }
            true
        });
        // Dispatch due exit settlements off-loop onto the store worker; keep
        // each terminal in `settling` so attaching views wait for its exit code.
        let now = Instant::now();
        let mut deferred = Vec::new();
        for exit in unsettled.drain(..) {
            if exit.retry_at <= now && !settling.contains(&exit.terminal) {
                settling.insert(exit.terminal.clone());
                let _ = worker.send(StoreWork::Settle(exit));
            } else {
                deferred.push(exit);
            }
        }
        unsettled = deferred;
        let mut waiting = Vec::new();
        for mut connection in arriving.drain(..) {
            match connection.named() {
                Ok(Some(Named { terminal, revision })) => {
                    // A terminal neither hosted here, settling its exit, nor
                    // kept by a pending holder has ended or was never started.
                    let entry = terminals.get_mut(&terminal);
                    let answer = match &entry {
                        Some(entry) if entry.hosted.replaying() || entry.hosted.retiring() => {
                            Answered::Waiting
                        }
                        Some(_) => Answered::Hosted,
                        None if settling.contains(&terminal)
                            || unsettled.iter().any(|exit| exit.terminal == terminal)
                            || pending
                                .lock()
                                .expect("registry lock poisoned")
                                .iter()
                                .any(|holder| holder.terminals.contains(&terminal)) =>
                        {
                            Answered::Waiting
                        }
                        None => Answered::Ended,
                    };
                    let admit = matches!(answer, Answered::Hosted) && revision == REVISION;
                    let answer = wire::line(&Answer {
                        answer,
                        revision: REVISION,
                    });
                    // A few bytes into an empty socket buffer.
                    if (&connection.socket).write_all(&answer).is_err() {
                        continue;
                    }
                    // Another build reads the revision and goes its own way.
                    if let Some(entry) = entry.filter(|_| admit) {
                        entry.hosted.admit(connection.socket);
                    }
                }
                Ok(None) if connection.since.elapsed() < ARRIVAL => waiting.push(connection),
                Ok(None) | Err(_) => {}
            }
        }
        arriving = waiting;
        let mut ended = Vec::new();
        for (terminal, entry) in &mut terminals {
            // One terminal's failure is never another's.
            let pass = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let pass = entry.hosted.pass(&mut entry.child, &worker);
                // Reading the last replay bytes can leave no descriptor ready.
                // Start the repaint before waiting for another event.
                entry.nudge();
                entry.report(terminal, &worker);
                pass
            }));
            match pass {
                Ok(Ok(Pass::Continue)) => {}
                Ok(Ok(Pass::Ended(code, settling))) => {
                    // Exit records still being written finish off this loop.
                    if let Some(settling) = settling {
                        std::thread::spawn(move || settling.linger());
                    }
                    let code = (!entry.child.outcome_unknown()).then_some(code);
                    ended.push((terminal.clone(), code));
                }
                Ok(Err(error)) => {
                    tracing::warn!(%error, %terminal, "held terminal pass failed; continuing")
                }
                Err(_) => {
                    tracing::error!(%terminal, "held terminal host panicked; its agent keeps running in the holder");
                    ended.push((terminal.clone(), None));
                }
            }
        }
        // Inspect the draft after relaying the viewer input already waiting.
        for (terminal, pid, reply) in cycle_checks {
            let target = terminals
                .get(&terminal)
                .filter(|entry| entry.can_end(pid))
                .map(|entry| CycleTarget {
                    place: entry.place.clone(),
                    pid: entry.child.pid(),
                    input: entry.hosted.cycle_readiness(),
                });
            let _ = reply.send(target);
        }
        for (terminal, code) in ended {
            let session = live
                .lock()
                .expect("registry lock poisoned")
                .remove(&terminal)
                .flatten();
            if let Some(observer) = session
                .as_ref()
                .and_then(|id| observations.get_mut(id))
                .filter(|observer| observer.terminal.as_ref() == Some(&terminal))
            {
                observer.bind(None, &mut terminals);
            }
            let Some(entry) = terminals.remove(&terminal) else {
                continue;
            };
            if !entry.child.drained() {
                // The host is gone, not the child; a later server takes it up.
                continue;
            }
            unsettled.push(Unsettled::new(
                terminal,
                entry.place,
                TerminalExit::Provider(code),
            ));
        }
        // Name and admit viewers and consume their buffered input before
        // handing off a child. Once removed, even a late viewer sees Waiting.
        for (terminal, pid, idle_before, reply) in idle_checks {
            let eligible = terminals
                .get(&terminal)
                .is_some_and(|entry| entry.can_end(pid) && entry.hosted.ready_to_park(idle_before));
            if !eligible {
                let _ = reply.send(None);
                continue;
            }
            let entry = terminals
                .remove(&terminal)
                .expect("eligible hosted terminal");
            entry.hosted.leave_on_worker(&worker);
            if let Err(mpsc::SendError(Some(entry))) = reply.send(Some(entry)) {
                terminals.insert(terminal, entry);
                continue;
            }
            settling.insert(terminal.clone());
            // Keep the Session's placement discoverable until settlement
            // commits so no wake can launch beside its retiring process.
            for observer in observations.values_mut() {
                if observer.terminal.as_ref() == Some(&terminal) {
                    observer.bind(None, &mut terminals);
                }
            }
        }
        if !viewer_observations.is_empty() {
            let live = live.lock().expect("registry lock poisoned");
            viewer_observations.retain(|session, sender| {
                if sender.is_closed() {
                    return false;
                }
                let current = live.iter().find_map(|(terminal, held)| {
                    if held.as_ref() == Some(session) {
                        terminals.get(terminal).map(|entry| entry.hosted.viewers())
                    } else {
                        None
                    }
                });
                sender.send_if_modified(|previous| {
                    if *previous == current {
                        return false;
                    }
                    *previous = current;
                    true
                });
                true
            });
        }
        let mut fds = vec![
            libc::pollfd {
                fd: listener.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: wake.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        for connection in &arriving {
            fds.push(libc::pollfd {
                fd: connection.socket.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            });
        }
        let mut deadline = unsettled.iter().map(|exit| exit.retry_at).min();
        for entry in terminals.values() {
            entry.hosted.poll(&entry.child, &mut fds);
            deadline = deadline
                .into_iter()
                .chain(entry.hosted.deadline(&entry.child))
                .chain(entry.nudge.deadline())
                .min();
        }
        if !arriving.is_empty() {
            deadline = deadline
                .into_iter()
                .chain(Some(Instant::now() + ARRIVAL))
                .min();
        }
        wait_for_activity(
            &mut fds,
            deadline.map(|at| at.saturating_duration_since(Instant::now())),
        );
    }
}

impl Entry {
    fn can_end(&self, pid: Option<u32>) -> bool {
        self.child.supports_end()
            && !self.child.drained()
            && pid.is_none_or(|pid| self.child.pid() == pid)
    }

    /// Host `terminal`, whose child is `pid`, reading its output from byte `at`.
    fn new(
        registry: &Registry,
        place: &Place,
        terminal: &TerminalId,
        pid: u32,
        at: u64,
        revision: u32,
    ) -> Result<Self> {
        let hosted = Hosted::new(
            terminal.clone(),
            place.terminal(terminal.as_str()),
            registry.waker.try_clone()?,
            &registry.watchers,
        )?;
        Ok(Self {
            hosted,
            child: Source::new(place.clone(), terminal.clone(), pid, at, revision),
            place: place.clone(),
            nudge: Nudge::Idle,
            reported: None,
        })
    }

    /// Hand the store the terminal's Program Status when it changed: the
    /// server records output and acknowledgements from typing, including
    /// an empty set of records after the last result is dismissed.
    fn report(&mut self, terminal: &TerminalId, worker: &mpsc::Sender<StoreWork>) {
        let records = self.hosted.program_status();
        if !records.seen || self.reported.as_ref() == Some(records) {
            return;
        }
        self.reported = Some(records.clone());
        let _ = worker.send(StoreWork::ProgramStatus(terminal.clone(), records.clone()));
    }

    /// Ask a program whose screen was rebuilt from the ring to repaint: one
    /// column narrower, then back.
    fn nudge(&mut self) {
        let source = &mut self.child;
        // Output the ring dropped before it was read is missing from the
        // screen; the program is asked to draw it again.
        let gap = source.take_gap().is_some();
        let redraw = self.hosted.take_redraw();
        if (gap || redraw) && matches!(self.nudge, Nudge::Idle) {
            self.nudge = Nudge::Pending;
        }
        let (rows, cols) = self.hosted.size();
        if let Some(cols) = self
            .nudge
            .resize(self.hosted.replaying(), cols, Instant::now())
        {
            source.resize(rows, cols);
        }
    }
}

/// Where a held terminal keeps the exit record its launcher handed off.
fn exit_record_file(place: &Place, terminal: &TerminalId) -> PathBuf {
    place
        .terminal(terminal.as_str())
        .join(super::hosted::EXIT_RECORD)
}

fn remove_receipt(directory: &Path) {
    if let Err(error) = std::fs::remove_dir_all(directory) {
        if error.kind() != io::ErrorKind::NotFound {
            tracing::warn!(%error, directory = %directory.display(), "terminal receipt not removed");
        }
    }
}

#[cfg(test)]
#[path = "registry_tests.rs"]
mod tests;
