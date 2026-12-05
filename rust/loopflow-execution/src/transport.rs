//! A terminal the Machine server's holder keeps hosts an execution, including
//! its capture and native client. Viewers hold revocable input tokens, never
//! provider attachment capabilities.

mod connection;
mod held;
mod hosted;
pub mod input;
mod lifetime;
mod native;
mod output;
mod relay;
use relay::{attach_with_terminal, RelayInput, STDOUT_HOLDS_RECORD};
pub use relay::{relay, relay_over, relay_socket, ReturnCommand};
pub mod registry;
pub use output::local_directory_report;
mod snapshot;
mod stream;
use loopflow_terminal::repaint as terminal;
#[cfg(test)]
mod viewer_tests;
pub mod wire;

use std::collections::VecDeque;
use std::ffi::CStr;
use std::fs::File;
use std::io::{self, IsTerminal, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::Ordering;
use std::sync::{mpsc, Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};

use crate::harness::exit::{ExitSettlement, Settled};
use input::PendingInput;
use loopflow_model::id::{LfSessionId, TerminalId};
use loopflow_storage::sqlite::ViewerHold;
use wire::{Close, CloseReason, Decoder, Event, Incoming, Outgoing, Reply, Request, Tag};

/// The held terminal a program runs in, inherited by everything it starts.
pub(crate) const WITHIN_ENV: &str = "LF_HELD_TERMINAL";
const LIMIT: usize = 4 * 1024 * 1024;
// Short liveness timers use uptime: laptop sleep is not a silent connection.
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(10);
const HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(30);

pub const STREAM_ENV: &str = "LF_VIEWER_STREAM";

const ATTACH_TIMEOUT: Duration = Duration::from_secs(5);
// SSH connection setup and destination Session resolution precede attachment.
const COMMAND_ATTACH_TIMEOUT: Duration = Duration::from_secs(60);

/// How long a person's terminal waits for exit records before it gets the
/// provider's own exit back. A locked or refused store never holds a quit.
const SETTLE_WAIT: Duration = Duration::from_millis(800);

/// How long a server that hosted an exit stays to finish its records.
const SETTLE_LINGER: Duration = Duration::from_secs(20);

/// The exit code a provider's status reports on its own.
pub(crate) fn provider_exit_code(status: std::process::ExitStatus) -> u8 {
    use std::os::unix::process::ExitStatusExt;
    status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or(1)) as u8
}

/// A handed-off exit being recorded off the host's loop. Its records wait on
/// the store; the person's terminal waits only `SETTLE_WAIT` for them, then
/// gets the provider's own exit back, or a move already judged by the host.
struct Settling {
    settled: mpsc::Receiver<Settled>,
    since: Instant,
    fallback: Settled,
    process: String,
    /// The terminal has its exit; only the records are still being written.
    delivered: bool,
}

impl Settling {
    fn spawn(
        record: Box<ExitSettlement>,
        status: std::process::ExitStatus,
        waker: UnixStream,
        departure: Option<Settled>,
    ) -> Self {
        let process = format!(
            "lf/{}",
            record
                .attachment
                .launcher_lf_process_id
                .as_str()
                .replace('-', "")
        );
        let (sender, settled) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(crate::harness::exit::settle_exit(&record, status));
            let _ = (&waker).write_all(&[1]);
        });
        Self {
            settled,
            since: Instant::now(),
            fallback: departure.unwrap_or_else(|| Settled {
                code: provider_exit_code(status),
                moved: false,
                lines: Vec::new(),
            }),
            process,
            delivered: false,
        }
    }

    /// When the terminal stops waiting for records, while it still waits.
    fn deadline(&self) -> Option<Instant> {
        (!self.delivered).then(|| self.since + SETTLE_WAIT)
    }

    /// The settlement once its records are written, or the provider's own exit
    /// once the terminal has waited long enough for them. Delivered once.
    fn poll(&mut self) -> Option<Settled> {
        let deadline = self.deadline()?;
        let settled = match self.settled.try_recv() {
            Ok(settled) => settled,
            Err(mpsc::TryRecvError::Empty) if Instant::now() < deadline => return None,
            Err(_) => {
                tracing::warn!(process = self.process, "exit records are still being written; returning the terminal with its known outcome");
                Settled {
                    code: self.fallback.code,
                    moved: self.fallback.moved,
                    lines: std::mem::take(&mut self.fallback.lines),
                }
            }
        };
        self.delivered = true;
        Some(settled)
    }

    /// Give records still being written time to land before the host lets go.
    fn linger(self) {
        let _ = self.settled.recv_timeout(SETTLE_LINGER);
    }
}
pub fn initialize() {
    crate::os_process::detached::initialize();
    take_open_receipt();
}

/// The held terminal this process's work runs in. The holder sets it on
/// every start and descendants inherit it. Work started there holds it open.
pub fn held_in() -> Option<TerminalId> {
    std::env::var(WITHIN_ENV)
        .ok()
        .and_then(|id| TerminalId::parse(&id).ok())
}

/// Inputs that select the native client or stream driver before delegation.
#[derive(Debug, Clone, Copy)]
pub struct LaunchInput {
    pub batch: bool,
    pub interactive: bool,
    pub has_prompt: bool,
}

impl LaunchInput {
    /// Select the native client or stream driver from the invocation and terminal.
    pub fn mode(self) -> crate::harness::Mode {
        self.mode_with_tty(io::stdin().is_terminal() || io::stdout().is_terminal())
    }

    /// A direct command is a chat or batch in its caller's terminal or pipe,
    /// whatever its Task attribution; Task delivery's step is a worker.
    pub fn kind(self) -> crate::harness::LaunchKind {
        use crate::harness::{LaunchKind, Mode};

        if crate::journal::worker_step() {
            LaunchKind::Worker
        } else {
            match self.mode() {
                Mode::Interactive => LaunchKind::Chat,
                Mode::Headless => LaunchKind::Batch,
            }
        }
    }

    fn mode_with_tty(self, tty: bool) -> crate::harness::Mode {
        if !self.batch && (self.interactive || tty || !self.has_prompt) {
            crate::harness::Mode::Interactive
        } else {
            crate::harness::Mode::Headless
        }
    }
}

/// `lf task run` and `lf task auto on` leave their terminal: the Graph they start outlives the caller,
/// and `lf -b task run` waits for it. Returns whether a detached child ran the
/// command; an already detached process or a Graph step runs here.
pub fn detach_current() -> Result<bool> {
    if cfg!(test) || crate::os_process::detached::launched() || crate::journal::graph_step() {
        return Ok(false);
    }
    let mut argv: Vec<String> = std::env::args().collect();
    let cwd = admit_current(&mut argv)?;
    let code = crate::os_process::detached::run(&argv, &cwd, false, &|command| {
        // No terminal shows detached work; it claims none.
        command
            .env_remove(STREAM_ENV)
            .env_remove("LF_TERMINAL_ID")
            .env_remove("LF_TERMINAL_TTY");
    })?;
    if code != 0 {
        return Err(crate::process::CommandExit(code).into());
    }
    Ok(true)
}

/// Admit a command before its detached execution takes over.
fn admit_current(argv: &mut [String]) -> Result<PathBuf> {
    let cwd = std::env::current_dir()?;
    crate::journal::admit_process(&cwd, &std::env::args().collect::<Vec<_>>());
    crate::journal::current_lf_process_id().context(
        "Execution requires an admitted invocation; check the process ledger and caller provenance",
    )?;
    argv[0] = std::env::current_exe()?.to_string_lossy().into_owned();
    Ok(cwd)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ViewerOptions {
    pub json: bool,
    pub unfocused: bool,
}

pub(crate) fn delegates_session(id: &str) -> bool {
    !cfg!(test)
        && !crate::os_process::detached::launched()
        && session_kind(id) == crate::harness::LaunchKind::WorkSession
}

/// Chats reopen as chats; bound and primary Sessions as work sessions.
/// A relayed viewer (a Desktop pane or a
/// framed `lf --machine` stream) is no terminal a chat can own, so the holder
/// keeps what it opens.
pub(crate) fn session_kind(id: &str) -> crate::harness::LaunchKind {
    use crate::harness::LaunchKind;

    if std::env::var_os("LF_SERVER_STATUS").is_some() || std::env::var_os(STREAM_ENV).is_some() {
        return LaunchKind::WorkSession;
    }
    static GAP: LazyLock<Mutex<crate::store::RecordingGap>> = LazyLock::new(Default::default);
    let bare = crate::journal::process_ledger().and_then(|store| {
        store
            .session(id)?
            .map(|session| store.is_bare(&session))
            .transpose()
    });
    let mut gap = GAP.lock().expect("resume gap lock poisoned");
    match &bare {
        Ok(_) => gap.recovered(),
        Err(error) => gap.note("resume lifetime", error),
    }
    if matches!(bare, Ok(Some(true))) {
        LaunchKind::Chat
    } else {
        LaunchKind::WorkSession
    }
}

/// Show the last screen while the Machine opens the Session, then join it.
pub(crate) fn open_held_session(
    session: &LfSessionId,
    request: Option<&str>,
    agent: Option<&str>,
    viewer: ViewerOptions,
) -> Result<()> {
    let streaming = std::env::var_os(STREAM_ENV).is_some();
    let preview = if streaming {
        if let Some(screen) = snapshot::last_screen(session.as_str()) {
            io::stdout().write_all(&wire::frame(Tag::Snapshot, &screen))?;
        }
        None
    } else {
        ViewerTerminal::preview(Some(session.as_str()))?
    };
    let mut desktop = connection::Status::from_env();
    let mut startup = desktop
        .is_none()
        .then(|| crate::startup::Startup::new("Preparing conversation"));
    if let Some(desktop) = &mut desktop {
        desktop.preparing("Preparing conversation");
    }
    let terminal_environment = desktop.is_none() && !streaming;
    let terminal = continue_session(
        session,
        request,
        agent,
        terminal_environment,
        &mut |step, _| {
            if let Some(desktop) = &mut desktop {
                desktop.preparing(&step);
            } else if streaming {
                eprintln!("{step}");
            } else if let Some(startup) = &startup {
                startup.note(step.clone());
                startup.stage(step);
            }
        },
    );
    if let Some(startup) = &mut startup {
        startup.finish();
    }
    if let (Some(desktop), Err(error)) = (&mut desktop, &terminal) {
        desktop.ended(Some(&format!("{error:#}")));
    }
    let terminal = terminal?;
    relay_with_preview(
        &terminal,
        Some(session),
        viewer.json.then_some(session.as_str()),
        preview,
        viewer.unfocused,
    )
}

pub(crate) fn continue_session(
    session: &LfSessionId,
    request: Option<&str>,
    agent: Option<&str>,
    from_terminal: bool,
    progress: &mut dyn FnMut(String, u64),
) -> Result<TerminalId> {
    use crate::machine::wire::{ServerOperation, SessionStarted};
    let (rows, cols) = size();
    crate::harness::agent_process::require_server()?;
    let mut server = crate::machine::client::Connection::open()?;
    let answer = server
        .request_reporting(
            ServerOperation::SessionContinue {
                session: session.clone(),
                request: request.map_or_else(|| uuid::Uuid::new_v4().to_string(), str::to_owned),
                rows,
                cols,
                task: None,
                machine: None,
                agent: agent.map(str::to_owned),
                env: from_terminal.then(|| {
                    std::env::vars_os()
                        .filter_map(|(name, value)| {
                            Some((name.into_string().ok()?, value.into_string().ok()?))
                        })
                        .collect()
                }),
                placement: from_terminal
                    .then(crate::session_record::current_terminal_id)
                    .flatten(),
            },
            None,
            None,
            crate::engine::ErrorCode::OutcomeUnknown,
            None,
            progress,
        )
        .map_err(crate::machine::client::RequestError::into_error)?;
    let started: SessionStarted = serde_json::from_value(answer.result)
        .context("Loopflow server answered session.continue without a terminal")?;
    Ok(started.terminal_id)
}

pub fn directory(home: &Path) -> Result<PathBuf> {
    // Keep sockaddr_un short even with a long LF_HOME or macOS temporary path.
    let home = home.canonicalize()?;
    let digest = hex::encode(Sha256::digest(home.as_os_str().as_encoded_bytes()));
    // SAFETY: geteuid has no preconditions.
    let euid = unsafe { libc::geteuid() };
    Ok(Path::new("/tmp")
        .canonicalize()?
        .join(format!("lf-{euid}-{}", &digest[..16])))
}

pub(crate) fn private_directory() -> Result<PathBuf> {
    let dir = directory(&crate::store::lf_home_dir())?;
    match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            use std::os::unix::fs::MetadataExt;
            let metadata = std::fs::symlink_metadata(&dir)?;
            // SAFETY: geteuid has no preconditions.
            let euid = unsafe { libc::geteuid() };
            anyhow::ensure!(
                metadata.is_dir()
                    && metadata.uid() == euid
                    && metadata.permissions().mode() & 0o077 == 0,
                "Transport directory is not private"
            );
        }
        Err(e) => return Err(e.into()),
    }
    Ok(dir)
}

pub fn nonblocking(fd: RawFd) -> io::Result<()> {
    // SAFETY: fcntl operates on a borrowed live descriptor without taking ownership.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags < 0 || libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// PTYs allocated on this Machine against its limit. Every held terminal
/// takes one, as does every terminal tab; they run out before anything else.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PtyUsage {
    pub in_use: u64,
    pub max: u64,
    /// The setting that holds `max`.
    pub limit: &'static str,
}

#[cfg(target_os = "macos")]
pub fn pty_usage() -> Option<PtyUsage> {
    let mut max: libc::c_int = 0;
    let mut size = std::mem::size_of::<libc::c_int>();
    // SAFETY: the name is NUL-terminated, and `max` and `size` are live
    // locals describing one writable `c_int`.
    let read = unsafe {
        libc::sysctlbyname(
            c"kern.tty.ptmx_max".as_ptr(),
            std::ptr::from_mut(&mut max).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    let max = u64::try_from(max).ok().filter(|_| read == 0)?;
    // devfs lists a `ttysNNN` node for each PTY while it is allocated.
    let in_use = std::fs::read_dir("/dev")
        .ok()?
        .filter_map(Result::ok)
        .filter(|entry| {
            entry.file_name().to_str().is_some_and(|name| {
                name.strip_prefix("ttys")
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            })
        })
        .count() as u64;
    Some(PtyUsage {
        in_use,
        max,
        limit: "kern.tty.ptmx_max",
    })
}

#[cfg(not(target_os = "macos"))]
pub fn pty_usage() -> Option<PtyUsage> {
    let read = |path: &str| std::fs::read_to_string(path).ok()?.trim().parse().ok();
    Some(PtyUsage {
        in_use: read("/proc/sys/kernel/pty/nr")?,
        max: read("/proc/sys/kernel/pty/max")?,
        limit: "kernel.pty.max",
    })
}

/// Why a held terminal got no PTY, as its conversation's start failure
/// reads: the Machine has none left, or the OS error beside what is in use.
pub(crate) fn pty_failure(error: &io::Error, usage: Option<PtyUsage>) -> String {
    match usage {
        Some(PtyUsage { in_use, max, limit }) if in_use >= max => {
            format!("no PTY left: {in_use} in use ({limit})")
        }
        Some(PtyUsage { in_use, max, limit }) => {
            format!("cannot open a PTY: {error} ({in_use} of {max} in use, {limit})")
        }
        None => format!("cannot open a PTY: {error}"),
    }
}

pub(crate) fn terminal_pair() -> io::Result<(File, File)> {
    let mut master = -1;
    let mut slave = -1;
    let mut size = libc::winsize {
        ws_row: 24,
        ws_col: 80,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: openpty initializes both descriptors; pointers reference live storage.
    if unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &raw mut size,
        )
    } < 0
    {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: these are the descriptors just returned by openpty. Prevent the
    // executed command from inheriting the master or spare slave.
    unsafe {
        libc::fcntl(master, libc::F_SETFD, libc::FD_CLOEXEC);
        libc::fcntl(slave, libc::F_SETFD, libc::FD_CLOEXEC);
    }
    // SAFETY: successful openpty returned two newly owned descriptors.
    Ok(unsafe { (File::from_raw_fd(master), File::from_raw_fd(slave)) })
}

fn dimensions(rows: u16, cols: u16) -> (u16, u16) {
    // An unopened terminal may report zero. A held terminal needs room for
    // a wide glyph and a previous row when wrapping, even in a collapsed pane.
    (
        if rows == 0 { 24 } else { rows.clamp(2, 500) },
        if cols == 0 { 80 } else { cols.clamp(2, 500) },
    )
}

pub fn resize(fd: RawFd, rows: u16, cols: u16) -> io::Result<()> {
    let size = libc::winsize {
        ws_row: rows,
        ws_col: cols,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: ioctl borrows a valid descriptor and a correctly sized winsize.
    if unsafe { libc::ioctl(fd, libc::TIOCSWINSZ, &size) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Resize the PTY at `fd` and ask its foreground program to repaint: resizing
/// to the same dimensions sends no signal.
pub(crate) fn resize_foreground(fd: RawFd, rows: u16, cols: u16) -> io::Result<()> {
    resize(fd, rows, cols)?;
    // SAFETY: the descriptor is a PTY this process holds; only its current
    // foreground group receives the nonterminating signal.
    unsafe {
        let foreground = libc::tcgetpgrp(fd);
        if foreground > 1 {
            libc::kill(-foreground, libc::SIGWINCH);
        }
    }
    Ok(())
}

/// Whether the terminal at `fd` is raw (no line editing).
pub(crate) fn is_raw(fd: RawFd) -> bool {
    // SAFETY: tcgetattr writes into a live termios; the descriptor is borrowed.
    unsafe {
        let mut termios = std::mem::zeroed::<libc::termios>();
        libc::tcgetattr(fd, &mut termios) == 0 && termios.c_lflag & libc::ICANON == 0
    }
}

#[derive(Debug)]
struct Viewer {
    socket: UnixStream,
    /// The peer stopped reading; its frames still queued are read out until
    /// end of stream, and nothing more is written.
    draining: bool,
    decoder: Decoder,
    /// Encoded frames not yet written.
    output: VecDeque<u8>,
    /// Public identity, named to others when it sizes the terminal.
    id: String,
    /// Tags this viewer's events; a program printing the same bytes lacks it.
    nonce: String,
    attached: bool,
    /// When this view last received input or focus, on its terminal's
    /// clock; the most recent live view sizes the terminal.
    active: u64,
    /// The controls are still to be shown to this view.
    ready: bool,
    heartbeat_at: Instant,
    seq: u64,
    /// Events awaiting a sequence boundary in the stream.
    events: Vec<Vec<u8>>,
    size: (u16, u16),
    theme: Option<serde_json::Value>,
    name: Option<String>,
    leaving: bool,
    /// The PTY position this viewer's stream has reached.
    position: u64,
    /// The position an attachment asked to continue from.
    from: Option<u64>,
    /// Behind or ahead of the live stream: it receives only the PTY bytes
    /// that bring it to the live position, then the current state again.
    catching_up: bool,
    catch_up: Option<held::CatchUp>,
}

impl Viewer {
    fn new(socket: UnixStream) -> Self {
        let token = || uuid::Uuid::new_v4().simple().to_string();
        Self {
            socket,
            draining: false,
            decoder: Decoder::default(),
            output: VecDeque::new(),
            id: token()[..12].to_owned(),
            nonce: token()[..16].to_owned(),
            attached: false,
            active: 0,
            ready: false,
            heartbeat_at: Instant::now(),
            seq: 0,
            events: Vec::new(),
            size: (24, 80),
            theme: None,
            name: None,
            leaving: false,
            position: 0,
            from: None,
            catching_up: false,
            catch_up: None,
        }
    }

    fn live(&self) -> bool {
        self.attached && !self.leaving
    }

    /// An attached viewer that stopped answering for `HEARTBEAT_TIMEOUT` of
    /// uptime is gone.
    fn heartbeat_expired(&self, now: Instant) -> bool {
        self.live() && now.saturating_duration_since(self.heartbeat_at) >= HEARTBEAT_TIMEOUT
    }

    /// Append `bytes` to this viewer's stream. A view that reconnects
    /// continues from the holder's ring instead.
    fn stream(&mut self, tag: Tag, bytes: &[u8]) -> io::Result<()> {
        for chunk in bytes.chunks(wire::CHUNK) {
            if !self.draining {
                wire::encode(tag, chunk, &mut self.output);
            }
        }
        if self.output.len() > LIMIT {
            return Err(io::Error::other("Viewer fell behind"));
        }
        Ok(())
    }

    fn event(&mut self, event: Event) {
        self.seq += 1;
        self.events.push(wire::event(&self.nonce, self.seq, event));
    }

    /// Place queued events on the stream.
    /// lf's own reports and events travel outside the PTY's positions.
    fn flush_events(&mut self) -> io::Result<()> {
        for bytes in std::mem::take(&mut self.events) {
            self.stream(Tag::Aside, &bytes)?;
        }
        Ok(())
    }

    /// Tell this viewer its stream now stands at PTY byte `at`.
    fn place(&mut self, at: u64) {
        self.position = at;
        if !self.draining {
            wire::encode(Tag::Position, &wire::position(at), &mut self.output);
        }
    }

    /// Whether lf's reports and events may reach this viewer now. One
    /// catching up receives them once it reaches the live stream.
    fn current(&self) -> bool {
        self.attached && !self.catching_up
    }

    fn reply(&mut self, answers: u64, reply: Reply) {
        let json = serde_json::to_vec(&Outgoing {
            answers,
            seq: self.seq,
            reply,
        })
        .expect("replies serialize");
        wire::encode(Tag::Reply, &json, &mut self.output);
    }

    fn attached_reply(&self, owner: Option<&str>) -> Reply {
        Reply::Attached {
            viewer: self.id.clone(),
            nonce: self.nonce.clone(),
            terminal: true,
            owner: owner.map(str::to_owned),
        }
    }

    /// Write queued frames. A peer that stopped reading may still have sent
    /// input, so its connection drains instead of failing.
    fn flush(&mut self) -> io::Result<()> {
        match self.write_output() {
            Err(error) if lost(&error) => {
                tracing::debug!(%error, viewer = %self.id, "viewer stopped reading; draining its input");
                self.output.clear();
                self.draining = true;
                Ok(())
            }
            written => written,
        }
    }

    fn write_output(&mut self) -> io::Result<()> {
        if self.draining {
            self.output.clear();
            return Ok(());
        }
        while !self.output.is_empty() {
            match self.socket.write(self.output.as_slices().0) {
                Ok(0) => return Err(io::ErrorKind::BrokenPipe.into()),
                Ok(n) => {
                    self.output.drain(..n);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// Read into the frame decoder; a closed connection is `UnexpectedEof`.
    fn read(&mut self) -> io::Result<()> {
        let mut bytes = [0; 8192];
        match self.socket.read(&mut bytes) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => self.decoder.extend(&bytes[..n]),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(e),
        }
        Ok(())
    }
}

fn lost(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::UnexpectedEof
            | io::ErrorKind::BrokenPipe
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
    )
}

/// Whose size and colors the terminal takes: the live view that most recently
/// received input or focus. When it leaves, the next most recent does.
#[derive(Debug, Default)]
struct Sizing {
    owner: Option<String>,
    clock: u64,
}

impl Sizing {
    fn id(&self) -> Option<&str> {
        self.owner.as_deref()
    }

    fn held_by(&self, viewer: &Viewer) -> bool {
        self.id() == Some(&viewer.id)
    }

    fn attach(&mut self, viewer: &mut Viewer, focused: bool) {
        if focused {
            self.touch(viewer);
        } else if self.owner.is_none() {
            self.owner = Some(viewer.id.clone());
        }
    }

    /// Input or focus makes this view the owner immediately, including for the next frame.
    fn touch(&mut self, viewer: &mut Viewer) {
        self.clock += 1;
        viewer.active = self.clock;
        if !self.held_by(viewer) {
            self.owner = Some(viewer.id.clone());
        }
    }

    /// A live owner keeps the terminal until another view is used or this one leaves.
    fn settle(&mut self, viewers: &[Viewer]) {
        if viewers
            .iter()
            .any(|viewer| viewer.live() && self.held_by(viewer))
        {
            return;
        }
        self.owner = viewers
            .iter()
            .rev()
            .filter(|viewer| viewer.live())
            .max_by_key(|viewer| viewer.active)
            .map(|viewer| viewer.id.clone());
    }
}

fn drain(wake: &UnixStream) {
    let mut bytes = [0; 64];
    while matches!((&*wake).read(&mut bytes), Ok(1..)) {}
}

/// Block until one of `fds` has work or `timeout` passes.
fn wait_for_activity(fds: &mut [libc::pollfd], timeout: Option<Duration>) {
    let timeout = timeout.map_or(-1, |timeout| {
        // Round up so the last fraction of a millisecond does not spin.
        let millis = timeout.as_nanos().div_ceil(1_000_000);
        libc::c_int::try_from(millis).unwrap_or(libc::c_int::MAX)
    });
    // SAFETY: poll reads a live array of exactly fds.len() descriptors.
    unsafe {
        libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout);
    }
}

/// Only connected viewers count. A lost stream enters the ordinary absence
/// window immediately.
fn viewer_hold(viewers: &[Viewer], previous: Option<ViewerHold>, now: i64) -> Option<ViewerHold> {
    if viewers.iter().any(Viewer::live) {
        match previous {
            Some(ViewerHold::Viewed(at)) if now < at + 10 => previous,
            _ => Some(ViewerHold::Viewed(now)),
        }
    } else {
        match previous {
            Some(ViewerHold::Viewed(_)) => Some(ViewerHold::Absent(now)),
            _ => previous,
        }
    }
}

/// Ending execution releases its remaining viewers without restarting an
/// absence clock that already ran while requested work finished.
fn release_viewer_hold(terminal: &TerminalId, previous: Option<ViewerHold>) {
    let hold = viewer_hold(
        &[],
        previous,
        time::OffsetDateTime::now_utc().unix_timestamp(),
    );
    let recorded =
        crate::journal::process_ledger().and_then(|store| store.record_viewer_hold(terminal, hold));
    if let Err(error) = recorded {
        tracing::warn!(%error, %terminal, "cannot record Session viewer release; last observation expires");
    }
}

/// Send the ending event even when no more output can complete a sequence.
/// A failed viewer must not prevent the others from receiving it.
fn end_viewers(viewers: &mut [Viewer], event: Event) {
    for viewer in viewers.iter_mut().filter(|viewer| viewer.attached) {
        viewer.event(event.clone());
        let _ = viewer.flush_events();
        let _ = viewer.flush();
    }
}

/// End the protocol outside the terminal stream, then give queued output a
/// bounded chance to drain. Slow or lost connections still end with unknown EOF.
fn close_viewers(viewers: &mut [Viewer], reason: CloseReason) {
    let payload = serde_json::to_vec(&Close { reason }).expect("close reason serializes");
    for viewer in viewers.iter_mut().filter(|v| v.attached && !v.draining) {
        let _ = viewer.flush_events();
        wire::encode(Tag::Close, &payload, &mut viewer.output);
    }
    let deadline = Instant::now() + Duration::from_millis(200);
    loop {
        let mut pending = Vec::new();
        for viewer in viewers.iter_mut().filter(|v| v.attached) {
            if viewer.flush().is_err() {
                viewer.output.clear();
                viewer.draining = true;
            }
            if !viewer.output.is_empty() {
                pending.push(libc::pollfd {
                    fd: viewer.socket.as_raw_fd(),
                    events: libc::POLLOUT,
                    revents: 0,
                });
            }
        }
        if pending.is_empty() || Instant::now() >= deadline {
            break;
        }
        let timeout = deadline
            .saturating_duration_since(Instant::now())
            .as_millis() as i32;
        // SAFETY: poll borrows the live sockets for this call.
        unsafe {
            libc::poll(pending.as_mut_ptr(), pending.len() as _, timeout);
        }
    }
    for viewer in viewers.iter_mut().filter(|v| v.attached) {
        let _ = viewer.socket.shutdown(std::net::Shutdown::Both);
    }
}

/// Send reports the stream can carry now, and any directory they changed.
fn publish_reports(output: &mut output::Output, viewers: &mut Vec<Viewer>) {
    if let Some(reports) = output.take_reports() {
        viewers
            .retain_mut(|viewer| !viewer.current() || viewer.stream(Tag::Aside, &reports).is_ok());
    }
    if let Some(cwd) = output.take_changed_directory() {
        for viewer in viewers.iter_mut().filter(|viewer| viewer.attached) {
            viewer.event(Event::Directory { cwd: cwd.clone() });
        }
    }
}

/// Events enter a stream only between complete terminal sequences, so a viewer
/// feeding the raw stream to a terminal never sees one split. After the
/// execution has ended nothing more completes, so they go at once.
fn place_events(output: &output::Output, viewers: &mut Vec<Viewer>, announced: bool) {
    let ready = output.ready() || announced;
    viewers.retain_mut(|viewer| {
        // Pending events and replies consume the same bounded queue as output,
        // including while the program leaves a terminal sequence unfinished.
        if viewer.output.len() + viewer.events.iter().map(Vec::len).sum::<usize>() > LIMIT {
            return false;
        }
        !ready
            || viewer.catching_up
            || viewer.events.is_empty()
            || viewer.flush_events().and_then(|()| viewer.flush()).is_ok()
    });
}

/// Where delivered bytes stand in the PTY stream.
#[derive(Debug, Clone, Copy)]
enum Span {
    /// Exactly the PTY's output from `start` to `end`.
    Pty { start: u64, end: u64 },
    /// lf's own bytes, after which viewers stand at `through` when it is set:
    /// a native client's replacement for output it withheld, settled lines.
    Aside { through: Option<u64> },
}

/// Feed `bytes` to the retained screen and every current viewer. `answering`
/// says the screen answers the program's queries: no viewer's terminal
/// receiving this output will.
fn deliver(
    output: &mut output::Output,
    viewers: &mut Vec<Viewer>,
    pending_input: &mut PendingInput,
    stream: u8,
    bytes: &[u8],
    answering: bool,
    span: Span,
) {
    if bytes.is_empty() {
        return;
    }
    let replies = output.process(stream, bytes, answering);
    pending_input.push(&replies);
    let reports = output.take_reports();
    viewers.retain_mut(|viewer| {
        !viewer.current() || {
            let written = (|| {
                match span {
                    Span::Pty { start, end } => {
                        // Output the ring dropped before this server read it
                        // never reaches the viewer; its program is asked to
                        // repaint.
                        if viewer.position != start {
                            viewer.place(start);
                        }
                        viewer.stream(Tag::Out, bytes)?;
                        viewer.position = end;
                    }
                    Span::Aside { through } => {
                        viewer.stream(Tag::Aside, bytes)?;
                        if let Some(through) = through.filter(|through| *through != viewer.position)
                        {
                            viewer.place(through);
                        }
                    }
                }
                if let Some(reports) = &reports {
                    viewer.stream(Tag::Aside, reports)?;
                }
                viewer.flush()
            })();
            written.is_ok()
        }
    });
    place_events(output, viewers, false);
}

pub fn size() -> (u16, u16) {
    let mut size = libc::winsize {
        ws_row: 24,
        ws_col: 80,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: ioctl writes into a live winsize; failure leaves the defaults.
    unsafe {
        libc::ioctl(0, libc::TIOCGWINSZ, &mut size);
    }
    dimensions(size.ws_row, size.ws_col)
}

struct ViewerTerminal {
    state: Arc<Mutex<ViewerState>>,
}

struct ViewerState {
    // ViewerTerminal restores modes before this announces any diagnostics.
    output: crate::terminal_output::TerminalOutput,
    original: Option<libc::termios>,
    alternate: terminal::AlternateScreen,
    restored: bool,
    /// This viewer took over a caller's terminal and reported a directory.
    retire_directory: bool,
    /// The terminal reports focus to this view (DEC mode 1004), even after
    /// the agent turns its own focus reports off.
    reports_focus: bool,
}

impl ViewerState {
    /// The held terminal's output stream `stream` here: stdout's goes to
    /// stderr while stdout holds a JSON record.
    fn screen(&mut self, stream: u8) -> &mut std::fs::File {
        if stream == 2 || STDOUT_HOLDS_RECORD.load(Ordering::Relaxed) {
            &mut self.output.stderr
        } else {
            &mut self.output.stdout
        }
    }

    fn reset_display(&mut self) -> io::Result<()> {
        // Kitty keyboard state belongs to each screen; reset both when leaving.
        self.output.stdout.write_all(terminal::RESET_MODES)?;
        if self.alternate.entered {
            self.output.stdout.write_all(b"\x1b[?1049l")?;
            self.alternate.entered = false;
            self.output.stdout.write_all(terminal::RESET_MODES)?;
        }
        self.output.stdout.write_all(terminal::RESET_DRAWING)
    }

    fn restore(&mut self) {
        if self.restored {
            return;
        }
        self.restored = true;
        if self.output.stdout.is_terminal() {
            let _ = self.reset_display();
            if self.retire_directory {
                // The caller's shell owns this terminal again. An empty report
                // retires ours, so an unreported `cd` is not hidden behind it.
                let _ = self.output.stdout.write_all(b"\x1b]7;\x1b\\");
            }
        }
        if let Some(original) = self.original {
            // Discard input the viewer never forwarded, including terminal reports.
            // SAFETY: restores attributes previously read from stdin.
            unsafe { libc::tcsetattr(0, libc::TCSAFLUSH, &original) };
        }
    }
}

impl ViewerTerminal {
    fn enter() -> Result<Self> {
        let original = if io::stdin().is_terminal() {
            // SAFETY: termios is initialized by tcgetattr before it is read.
            Some(unsafe {
                let mut value = std::mem::zeroed();
                if libc::tcgetattr(0, &mut value) < 0 {
                    return Err(io::Error::last_os_error().into());
                }
                value
            })
        } else {
            None
        };
        let output = crate::terminal_output::TerminalOutput::enter()?;
        let state = Arc::new(Mutex::new(ViewerState {
            output,
            original,
            alternate: Default::default(),
            restored: false,
            retire_directory: false,
            reports_focus: false,
        }));
        let cleanup = Arc::downgrade(&state);
        crate::agent::register_interrupt_cleanup(move || {
            if let Some(state) = cleanup.upgrade() {
                state
                    .lock()
                    .expect("viewer terminal lock poisoned")
                    .restore();
            }
        });
        Ok(Self { state })
    }

    fn preview(session: Option<&str>) -> Result<Option<Self>> {
        if !io::stdout().is_terminal() {
            return Ok(None);
        }
        let Some(bytes) = session.and_then(snapshot::last_screen) else {
            return Ok(None);
        };
        let mut terminal = Self::enter()?;
        terminal.write(1, &bytes)?;
        // Keep cooked input until acknowledgement, so Ctrl+C still cancels startup.
        Ok(Some(terminal))
    }

    fn make_raw(&self) -> Result<()> {
        let state = self.state.lock().expect("viewer terminal lock poisoned");
        if let Some(mut raw) = state.original {
            // SAFETY: raw was read from stdin; only terminal attributes change.
            unsafe {
                libc::cfmakeraw(&mut raw);
                if libc::tcsetattr(0, libc::TCSANOW, &raw) < 0 {
                    return Err(io::Error::last_os_error().into());
                }
            }
        }
        Ok(())
    }

    fn retire_directory_on_restore(&self) {
        self.state
            .lock()
            .expect("viewer terminal lock poisoned")
            .retire_directory = true;
    }

    /// Ask the terminal to report focus in and out; restoring it turns that off.
    fn report_focus(&mut self) -> io::Result<()> {
        let mut state = self.state.lock().expect("viewer terminal lock poisoned");
        state.reports_focus = true;
        state.screen(1).write_all(FOCUS_ON)
    }

    fn handoff(&mut self) -> io::Result<()> {
        let mut state = self.state.lock().expect("viewer terminal lock poisoned");
        state.reset_display()?;
        // The live terminal is authoritative even when its first screen is blank.
        state.screen(1).write_all(b"\x1b[H\x1b[2J")
    }

    fn write(&mut self, stream: u8, bytes: &[u8]) -> io::Result<()> {
        // An interrupt cannot restore the terminal midway through an output write.
        let mut state = self.state.lock().expect("viewer terminal lock poisoned");
        state.alternate.observe(bytes);
        state.screen(stream).write_all(bytes)?;
        // An agent that stops its own focus reports leaves this view's on.
        if stream != 2 && state.reports_focus && contains(bytes, b"\x1b[?1004l") {
            state.screen(stream).write_all(FOCUS_ON)?;
        }
        Ok(())
    }
}
const FOCUS_ON: &[u8] = b"\x1b[?1004h";

fn contains(bytes: &[u8], needle: &[u8]) -> bool {
    bytes.windows(needle.len()).any(|window| window == needle)
}

/// Input on either side of a focus report must reach the holder in that order.
fn focus_reports(mut bytes: &[u8]) -> impl Iterator<Item = (&[u8], Option<bool>)> {
    std::iter::from_fn(move || {
        if bytes.is_empty() {
            return None;
        }
        for (at, sequence) in bytes.windows(3).enumerate() {
            if sequence == b"\x1b[I" || sequence == b"\x1b[O" {
                let input = &bytes[..at];
                bytes = &bytes[at + 3..];
                return Some((input, Some(sequence[2] == b'I')));
            }
        }
        Some((std::mem::take(&mut bytes), None))
    })
}

impl Drop for ViewerTerminal {
    fn drop(&mut self) {
        self.state
            .lock()
            .expect("viewer terminal lock poisoned")
            .restore();
    }
}

fn send(socket: &mut impl Write, request: Request) -> Result<()> {
    let bytes = serde_json::to_vec(&Incoming { id: 1, request })?;
    send_frame(socket, Tag::Request, &bytes)
}

fn send_frame(socket: &mut impl Write, tag: Tag, payload: &[u8]) -> Result<()> {
    // A write timeout reports EAGAIN on macOS, which names no cause.
    socket
        .write_all(&wire::frame(tag, payload))
        .map_err(|error| match error.kind() {
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => anyhow::anyhow!(
                "Held terminal stopped reading requests; outcome is unknown and later input was not delivered"
            ),
            _ => error.into(),
        })
}

/// This viewer's terminal device, named to others when it takes ownership.
pub(crate) fn tty_name(fd: RawFd) -> Option<String> {
    let mut name = [0; libc::PATH_MAX as usize];
    // SAFETY: ttyname_r writes a NUL-terminated name into the supplied buffer.
    (unsafe { libc::ttyname_r(fd, name.as_mut_ptr(), name.len()) } == 0).then(|| {
        // SAFETY: ttyname_r succeeded and NUL-terminated `name`.
        unsafe { CStr::from_ptr(name.as_ptr()) }
            .to_string_lossy()
            .into_owned()
    })
}

/// Attach this terminal as one more view: every view types, and other views
/// stay.
///
/// The process that resolved the connection built it with a store, a command
/// tree and often a runtime; none of that serves a relay. It carries its
/// Process receipt into the relay.
pub fn attach(id: &TerminalId, session: Option<&LfSessionId>, viewer: ViewerOptions) -> Result<()> {
    relay_with_preview(
        id,
        session,
        session.filter(|_| viewer.json).map(LfSessionId::as_str),
        None,
        viewer.unfocused,
    )
}

fn relay_with_preview(
    id: &TerminalId,
    session: Option<&LfSessionId>,
    json_session: Option<&str>,
    terminal: Option<ViewerTerminal>,
    unfocused: bool,
) -> Result<()> {
    let focused = initial_focus(unfocused);
    let mut command = relay_command(std::env::current_exe()?, id, session, focused);
    if let Some(terminal) = &terminal {
        let state = terminal
            .state
            .lock()
            .expect("viewer terminal lock poisoned");
        // Preview input is still cooked. Carry its display and original output
        // descriptors into the relay without resetting the screen across exec.
        state.output.configure_child(&mut command)?;
        command.env(
            RELAY_PREVIEW_ENV,
            if state.alternate.entered {
                "alternate"
            } else {
                "primary"
            },
        );
    }
    if let Some(session) = json_session {
        command.args([RELAY_JSON_FLAG, session]);
    }
    crate::journal::carry_across_exec(&mut command)?;
    pass_open(&mut command);
    let error = command.exec();
    tracing::warn!(%error, "cannot exec the terminal relay; relaying here");
    attach_with_terminal(id, session, terminal, &mut RelayInput::new(focused))
}

const RELAY_FOCUSED_ENV: &str = "LF_RELAY_FOCUSED";

fn initial_focus(unfocused: bool) -> bool {
    !unfocused
        && std::env::var(RELAY_FOCUSED_ENV).as_deref() != Ok("0")
        && io::stdin().is_terminal()
}

const RELAY_PREVIEW_ENV: &str = "LF_RELAY_PREVIEW";
const RELAY_COMMAND: [&str; 2] = ["session", "attach"];
const RELAY_TERMINAL_FLAG: &str = "--terminal";
const RELAY_SESSION_FLAG: &str = "--session";
const RELAY_JSON_FLAG: &str = "--session-json";

// Keep the argv readable by older installed relays during a build handoff.
fn relay_command(
    lf: PathBuf,
    terminal: &TerminalId,
    session: Option<&LfSessionId>,
    focused: bool,
) -> Command {
    let mut command = Command::new(lf);
    command
        .env(RELAY_FOCUSED_ENV, if focused { "1" } else { "0" })
        .args(RELAY_COMMAND)
        .args([RELAY_TERMINAL_FLAG, terminal.as_str()]);
    if let Some(session) = session {
        command.args([RELAY_SESSION_FLAG, session.as_str()]);
    }
    command
}

/// What a relay invocation names: `lf session attach --terminal TERMINAL
/// [--session SESSION] [--session-json SESSION]`, the exact held terminal and
/// the Session a server bridge attaches by. Recognized before command parsing.
#[derive(Debug)]
pub struct Relay {
    pub terminal: TerminalId,
    pub session: Option<LfSessionId>,
    pub json_session: Option<String>,
}

pub fn relay_args(args: &[String]) -> Option<Relay> {
    let [flag, terminal, rest @ ..] = args else {
        return None;
    };
    if flag != RELAY_TERMINAL_FLAG {
        return None;
    }
    let terminal = TerminalId::parse(terminal).ok()?;
    let mut session = None;
    let mut json_session = None;
    for pair in rest.chunks(2) {
        match pair {
            [flag, value] if flag == RELAY_SESSION_FLAG && session.is_none() => {
                session = Some(LfSessionId::from(value.as_str()));
            }
            [flag, value] if flag == RELAY_JSON_FLAG && json_session.is_none() => {
                json_session = Some(value.clone());
            }
            _ => return None,
        }
    }
    Some(Relay {
        terminal,
        session,
        json_session,
    })
}

/// Paint an ended Desktop shell's retained screen without starting execution.
pub fn shell_history(terminal: &TerminalId) -> Result<()> {
    if let Some(screen) = snapshot::last_screen(terminal.as_str()) {
        if std::env::var_os(STREAM_ENV).is_some() {
            io::stdout().write_all(&wire::frame(Tag::Snapshot, &screen))?;
        } else {
            io::stdout().write_all(&screen)?;
        }
    }
    Ok(())
}

pub const OPEN_RECEIPT_ENV: &str = "LF_OPEN_RECEIPT";

/// Where this process answers the `lf open` that started it. Only the viewer
/// and the launcher it starts hold one: it is handed on by name, so nothing
/// else lf runs can answer for the opening.
static OPEN_RECEIPT: Mutex<Option<PathBuf>> = Mutex::new(None);

fn take_open_receipt() {
    let receipt = std::env::var_os(OPEN_RECEIPT_ENV).map(PathBuf::from);
    std::env::remove_var(OPEN_RECEIPT_ENV);
    *OPEN_RECEIPT.lock().expect("open receipt lock poisoned") = receipt;
}

fn open_receipt() -> Option<PathBuf> {
    OPEN_RECEIPT
        .lock()
        .expect("open receipt lock poisoned")
        .clone()
}

/// Hand the opening to the lf this process becomes.
fn pass_open(command: &mut Command) {
    if let Some(receipt) = open_receipt() {
        command.env(OPEN_RECEIPT_ENV, receipt);
    }
}

/// Answer `lf open`: "attached", or why the opening failed. The first answer
/// stands: the launcher's own error beats its viewer's.
fn answer_open(answer: &str) {
    let Some(path) = OPEN_RECEIPT
        .lock()
        .expect("open receipt lock poisoned")
        .take()
    else {
        return;
    };
    let temporary = path.with_extension(std::process::id().to_string());
    if std::fs::write(&temporary, answer).is_ok() {
        // Fails when another process answered first.
        let _ = std::fs::hard_link(&temporary, &path);
        let _ = std::fs::remove_file(&temporary);
    }
}

/// Answer an opening this command failed without attaching, with its own
/// error. The pane waits; the receipt says why. A viewer whose conversation
/// exited leaves the answer to the launcher, or to the pane's status line.
pub fn end_open<T>(result: &Result<T>) {
    let (Err(error), Some(_)) = (result, open_receipt()) else {
        return;
    };
    let reason = format!("{error:#}");
    tracing::warn!(
        command = std::env::args().skip(1).collect::<Vec<_>>().join(" "),
        error = %reason,
        "conversation opened by lf open failed before attaching"
    );
    if error
        .downcast_ref::<crate::process::CommandExit>()
        .is_none()
    {
        answer_open(&reason);
    }
}

/// Whether a view of this execution is attached. A closed terminal leaves its
/// execution running with none, ready for the next view.
pub fn viewed(id: &TerminalId) -> Result<bool> {
    attachment(id).map(|(viewed, _)| viewed)
}

/// End a held terminal with `text` for its viewers. No decision is stored.
pub(crate) fn close_notice(id: &TerminalId, text: &str) -> Result<()> {
    let mut socket = registry::connect(id)?;
    socket.set_read_timeout(Some(Duration::from_secs(1)))?;
    socket.set_write_timeout(Some(Duration::from_secs(1)))?;
    send(&mut socket, Request::CloseNotice { text: text.into() })?;
    match receive_reply(&mut socket)? {
        Reply::Accepted => Ok(()),
        other => bail!("unexpected close notice reply {other:?}"),
    }
}

/// Whether a view is attached, and whether the native client is ready for one.
pub fn attachment(id: &TerminalId) -> Result<(bool, bool)> {
    let mut socket = registry::connect(id)?;
    socket.set_read_timeout(Some(Duration::from_secs(1)))?;
    socket.set_write_timeout(Some(Duration::from_secs(1)))?;
    send(&mut socket, Request::Controlled { ready: None })?;
    match receive_reply(&mut socket)? {
        Reply::Controlled { viewed, ready } => Ok((viewed, ready == Some(true))),
        other => bail!("unexpected transport reply {other:?}"),
    }
}

/// Read the reply on a control connection that carries no output stream.
fn receive_reply(socket: &mut UnixStream) -> Result<Reply> {
    let mut decoder = Decoder::default();
    let mut bytes = [0; 4096];
    loop {
        let n = socket.read(&mut bytes)?;
        anyhow::ensure!(n != 0, "Held terminal closed before answering");
        decoder.extend(&bytes[..n]);
        if let Some((tag, payload)) = decoder.next()? {
            anyhow::ensure!(tag == Tag::Reply, "unexpected transport frame");
            let reply: Outgoing = serde_json::from_slice(&payload)?;
            return Ok(reply.reply);
        }
    }
}

/// An exec of this launcher still answers the same opening.
pub(crate) fn carry_across_exec(command: &mut Command) {
    pass_open(command);
}

/// Print Program Status through the held PTY, outside captures and JSON.
pub fn report(state: loopflow_model::program_status::State, step: bool, progress: Option<u8>) {
    if !io::stdout().is_terminal()
        || held_in().is_none()
        || std::env::args().any(|arg| arg == "--json")
    {
        return;
    }
    let Some(process) = crate::journal::current_lf_process_id() else {
        return;
    };
    let id = format!(
        "lf/{}{}",
        process.as_str().replace('-', ""),
        if step { "/step" } else { "" }
    );
    let report = loopflow_model::program_status::Report {
        id: Some(id),
        state,
        progress,
        app: None,
        kind: None,
        title: None,
        msg: None,
    };
    let _ = io::stdout().lock().write_all(&report.encode());
}

/// Report the execution's actual return, never a viewer's disappearance.
pub fn report_exit(code: u8) {
    report(loopflow_model::program_status::State::Clear, true, None);
    report(
        if code == 0 {
            loopflow_model::program_status::State::Done
        } else if code == 130 {
            loopflow_model::program_status::State::Idle
        } else {
            loopflow_model::program_status::State::Error
        },
        false,
        None,
    );
}

#[cfg(test)]
mod open_receipt_tests {
    use std::ffi::OsStr;
    use std::process::Command;

    use super::{
        answer_open, carry_across_exec, open_receipt, take_open_receipt, OPEN_RECEIPT_ENV,
    };

    #[test]
    fn the_first_answer_to_an_opening_stands() {
        let _env = crate::journal::test_env_lock();
        let dir = tempfile::tempdir().unwrap();
        let receipt = dir.path().join("receipt");
        for answer in ["'claude' is not installed", "a later error", "attached"] {
            std::env::set_var(OPEN_RECEIPT_ENV, &receipt);
            take_open_receipt();
            answer_open(answer);
            assert!(open_receipt().is_none());
        }
        assert_eq!(
            std::fs::read_to_string(&receipt).unwrap(),
            "'claude' is not installed"
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    /// `lf install server`, a provider and its tools inherit the environment;
    /// none of them may answer for the opening.
    #[test]
    fn only_the_lf_this_one_becomes_inherits_the_opening() {
        let _env = crate::journal::test_env_lock();
        std::env::set_var(OPEN_RECEIPT_ENV, "/tmp/receipt");
        take_open_receipt();
        assert!(std::env::var_os(OPEN_RECEIPT_ENV).is_none());
        let mut next = Command::new("lf");
        carry_across_exec(&mut next);
        assert_eq!(
            next.get_envs()
                .find(|(name, _)| *name == OPEN_RECEIPT_ENV)
                .and_then(|(_, value)| value),
            Some(OsStr::new("/tmp/receipt"))
        );
        take_open_receipt();
        assert!(open_receipt().is_none());
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    use super::{focus_reports, output, place_events, wire, Event, Sizing, Viewer, LIMIT};

    /// A start that gets no PTY names the shortage, not the OS error alone.
    #[test]
    fn a_pty_failure_says_when_the_machine_has_none_left() {
        let error = std::io::Error::from_raw_os_error(libc::EAGAIN);
        let usage = |in_use| {
            Some(super::PtyUsage {
                in_use,
                max: 511,
                limit: "kern.tty.ptmx_max",
            })
        };
        assert_eq!(
            super::pty_failure(&error, usage(511)),
            "no PTY left: 511 in use (kern.tty.ptmx_max)"
        );
        let other = super::pty_failure(&error, usage(144));
        assert!(other.starts_with("cannot open a PTY: "), "{other}");
        assert!(
            other.ends_with("(144 of 511 in use, kern.tty.ptmx_max)"),
            "{other}"
        );
    }

    #[test]
    fn slow_exit_recording_keeps_an_already_observed_move() {
        let (_sender, settled) = std::sync::mpsc::channel();
        let mut settling = super::Settling {
            settled,
            since: std::time::Instant::now() - super::SETTLE_WAIT,
            fallback: crate::harness::exit::Settled {
                moved: true,
                code: 0,
                lines: vec!["This conversation moved to tmux %9".into()],
            },
            process: "test".into(),
            delivered: false,
        };
        let outcome = settling.poll().unwrap();
        assert_eq!(outcome.code, 0);
        assert!(outcome.moved);
        assert_eq!(outcome.lines, ["This conversation moved to tmux %9"]);
        assert!(settling.poll().is_none());
    }

    #[test]
    fn heartbeat_requires_thirty_seconds_of_uptime() {
        let (socket, _peer) = UnixStream::pair().unwrap();
        let mut viewer = Viewer::new(socket);
        viewer.attached = true;
        // Only uptime advances this deadline; wall time spent asleep is absent.
        assert!(!viewer.heartbeat_expired(viewer.heartbeat_at + Duration::from_secs(29)));
        assert!(viewer.heartbeat_expired(viewer.heartbeat_at + Duration::from_secs(30)));
    }

    #[test]
    fn close_is_one_final_frame_after_output_for_every_reason() {
        use super::{close_viewers, Close, CloseReason};
        use std::io::Read;
        for reason in [
            CloseReason::Replaced,
            CloseReason::Finished,
            CloseReason::Retired,
        ] {
            let (socket, mut peer) = UnixStream::pair().unwrap();
            socket.set_nonblocking(true).unwrap();
            let mut viewer = Viewer::new(socket);
            viewer.attached = true;
            // An incomplete terminal escape cannot swallow the close frame.
            viewer.stream(wire::Tag::Out, b"last\x1b]").unwrap();
            close_viewers(std::slice::from_mut(&mut viewer), reason);
            let mut bytes = Vec::new();
            peer.read_to_end(&mut bytes).unwrap();
            let mut decoder = wire::Decoder::default();
            decoder.extend(&bytes);
            assert_eq!(
                decoder.next().unwrap(),
                Some((wire::Tag::Out, b"last\x1b]".to_vec()))
            );
            let (tag, payload) = decoder.next().unwrap().unwrap();
            assert_eq!(tag, wire::Tag::Close);
            assert_eq!(
                serde_json::from_slice::<Close>(&payload).unwrap().reason,
                reason
            );
            assert!(decoder.next().unwrap().is_none());
        }
    }

    #[test]
    fn equally_inactive_views_keep_the_live_owner() {
        let (first, _first_peer) = UnixStream::pair().unwrap();
        let (second, _second_peer) = UnixStream::pair().unwrap();
        let mut viewers = vec![Viewer::new(first), Viewer::new(second)];
        let mut sizing = Sizing::default();
        viewers[0].attached = true;
        sizing.attach(&mut viewers[0], false);
        viewers[1].attached = true;
        sizing.attach(&mut viewers[1], false);
        sizing.settle(&viewers);
        assert!(sizing.held_by(&viewers[0]));
        sizing.touch(&mut viewers[1]);
        assert!(sizing.held_by(&viewers[1]));
        viewers[1].leaving = true;
        sizing.settle(&viewers);
        assert!(sizing.held_by(&viewers[0]));
        viewers[0].leaving = true;
        sizing.settle(&viewers);
        assert_eq!(sizing.id(), None);
    }

    #[test]
    fn focus_reports_split_input_in_arrival_order() {
        let parts = focus_reports(b"a\x1b[I\x1b[Ob\x1b[A").collect::<Vec<_>>();
        assert_eq!(
            parts,
            [
                (b"a".as_slice(), Some(true)),
                (b"", Some(false)),
                (b"b\x1b[A", None)
            ]
        );
    }

    #[test]
    fn pending_events_are_bounded_even_inside_an_unfinished_terminal_sequence() {
        let mut output = output::Output::new(true).unwrap();
        output.process(1, b"\x1b]unfinished", false);
        assert!(!output.ready());
        let (first, _first_peer) = UnixStream::pair().unwrap();
        let (second, _second_peer) = UnixStream::pair().unwrap();
        let mut viewers = vec![Viewer::new(first), Viewer::new(second)];
        let survivor = viewers[1].id.clone();
        for _ in 0..=LIMIT / wire::CHUNK {
            viewers[0].event(Event::Hint {
                text: "x".repeat(wire::CHUNK),
            });
        }
        place_events(&output, &mut viewers, false);
        assert_eq!(
            viewers.len(),
            1,
            "pending controls must share the viewer's queue limit"
        );
        assert_eq!(viewers[0].id, survivor);
    }
}

#[cfg(test)]
mod launch_mode_tests {
    use super::LaunchInput;
    use crate::harness::{LaunchKind, Mode};

    #[test]
    fn mode_keeps_batch_interactive_tty_and_empty_prompt_semantics() {
        for (batch, interactive, has_prompt, tty, expected) in [
            (true, false, false, false, Mode::Headless),
            (true, true, false, true, Mode::Headless),
            (false, true, true, false, Mode::Interactive),
            (false, false, true, true, Mode::Interactive),
            (false, false, true, false, Mode::Headless),
            (false, false, false, false, Mode::Interactive),
        ] {
            let input = LaunchInput {
                batch,
                interactive,
                has_prompt,
            };
            assert_eq!(input.mode_with_tty(tty), expected, "{input:?}, tty={tty}");
        }
    }

    #[test]
    fn direct_commands_keep_their_mode_and_caller() {
        for (batch, kind) in [(true, LaunchKind::Batch), (false, LaunchKind::Chat)] {
            let input = LaunchInput {
                batch,
                interactive: true,
                has_prompt: true,
            };
            assert_eq!(input.kind(), kind);
        }
    }

    #[test]
    fn inherited_task_attribution_keeps_a_direct_command_bare() {
        let _lock = crate::journal::test_env_lock();
        let _env = crate::test_ambient::EnvGuard::new();
        std::env::set_var(crate::ops::WORK_DECLARATION_ENV, "task:inherited");
        for (batch, kind) in [(false, LaunchKind::Chat), (true, LaunchKind::Batch)] {
            let input = LaunchInput {
                batch,
                interactive: true,
                has_prompt: true,
            };
            assert_eq!(input.kind(), kind);
        }
    }

    #[test]
    fn reopening_keeps_bare_attribution_and_managed_conversations() {
        use crate::session::WorkSource;
        use crate::session_record::{SessionCaptureSpec, SessionGraphMembership, SessionRecorder};

        let ledger = crate::journal::TestLedgerGuard::new();
        crate::journal::with_runtime(ledger.home(), &["lf".into(), "resume".into()], || {
            let store = crate::journal::process_ledger().unwrap();
            // Attribution selects a launch kind independently of the stored
            // surface. Resume eligibility is checked before delegation.
            for (surface, source, bound, primary, expected) in [
                ("headless", None, false, false, LaunchKind::Chat),
                ("interactive", None, false, false, LaunchKind::Chat),
                (
                    "interactive",
                    Some(WorkSource::Checkout),
                    false,
                    false,
                    LaunchKind::Chat,
                ),
                (
                    "interactive",
                    Some(WorkSource::Declared),
                    false,
                    false,
                    LaunchKind::Chat,
                ),
                (
                    "interactive",
                    Some(WorkSource::Bound),
                    true,
                    false,
                    LaunchKind::WorkSession,
                ),
                (
                    "interactive",
                    Some(WorkSource::Declared),
                    false,
                    true,
                    LaunchKind::WorkSession,
                ),
            ] {
                let capture = SessionRecorder::begin_at(
                    ledger.home(),
                    SessionCaptureSpec {
                        harness: "claude".into(),
                        model: None,
                        surface: surface.into(),
                        cwd: ledger.home().into(),
                        repo: None,
                        worktree: None,
                        skill: None,
                        subjects: vec![],
                        graph: SessionGraphMembership::Independent,
                        work: None,
                    },
                )
                .unwrap();
                let session = store
                    .session_for_artifact(&capture.artifact_key())
                    .unwrap()
                    .unwrap();
                rusqlite::Connection::open(ledger.home().join("loopflow.db"))
                    .unwrap()
                    .execute(
                        "UPDATE agent_sessions SET work_source=?2,bound_at=?3,
                         primary_scope=CASE WHEN ?4 THEN 'repository' END,repo=?5 WHERE id=?1",
                        rusqlite::params![
                            session.id,
                            source.map(|value| serde_json::to_value(value)
                                .unwrap()
                                .as_str()
                                .unwrap()
                                .to_owned()),
                            bound.then_some(1),
                            primary,
                            ledger.home().to_str().unwrap(),
                        ],
                    )
                    .unwrap();
                assert_eq!(
                    super::session_kind(&session.id),
                    expected,
                    "surface={surface}, source={source:?}, bound={bound}, primary={primary}",
                );
                // A Desktop pane or framed remote viewer has no terminal for
                // a chat to own; the holder keeps every Session it opens.
                for relay in ["LF_SERVER_STATUS", super::STREAM_ENV] {
                    std::env::set_var(relay, "1");
                    let kind = super::session_kind(&session.id);
                    std::env::remove_var(relay);
                    assert_eq!(kind, LaunchKind::WorkSession, "{relay}: source={source:?}");
                }
            }
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn reopening_with_an_unreadable_store_stays_managed() {
        let ledger = crate::journal::TestLedgerGuard::new();
        let database = ledger.home().join("unreadable.db");
        std::fs::write(&database, "not a database").unwrap();
        ledger.set_db_path(database);
        assert_eq!(
            super::session_kind("unreadable-session"),
            crate::harness::LaunchKind::WorkSession
        );
    }
}
