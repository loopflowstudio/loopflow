//! The holder: one process per build that keeps the PTYs and agent children of
//! managed Sessions while Machine servers come and go. It starts a child on a
//! PTY, keeps the newest output of each in a ring, takes input and resizes, and
//! reports exits. It opens no store and knows nothing about Sessions; the
//! server keeps the emulator, the views and every record.

pub mod client;
pub mod wire;

use std::collections::{BTreeMap, VecDeque};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use fs2::FileExt;

use crate::transport::input::Paste;
use wire::{Answer, ChildIdentity, Cycle, Exit, Gap, Held, Launch, Request, Start, Tag};

fn json(tag: Tag, value: &impl serde::Serialize, into: &mut VecDeque<u8>) {
    let payload = serde_json::to_vec(value).expect("holder frames serialize");
    wire::encode(tag, &payload, into);
}

/// Raw output kept per PTY.
const RING: usize = 2 * 1024 * 1024;
/// Input accepted ahead of a child that is not reading.
const INPUT: usize = 1024 * 1024;
/// Frames queued for one reader before the ring is read again.
const READER_QUEUE: usize = 4 * wire::CHUNK;
/// Grace for the old provider to release the PTY on a wake.
pub(crate) const END_GRACE: Duration = Duration::from_secs(20);
/// How long a holder with no running child waits for a start.
#[cfg(not(any(test, feature = "test-support")))]
const IDLE: Duration = Duration::from_secs(60);
/// How often a holder checks that its Machine home still exists.
#[cfg(not(test))]
const HOME_CHECK: Duration = Duration::from_secs(2);
#[cfg(test)]
const HOME_CHECK: Duration = Duration::from_millis(100);
#[cfg(any(test, feature = "test-support"))]
thread_local! {
    /// A fixture's holder thread chooses how long it idles; two seconds suits
    /// the tests of leaving, and is too short for a slow store beside it.
    pub(crate) static TEST_IDLE: std::cell::Cell<Duration> =
        const { std::cell::Cell::new(Duration::from_secs(if cfg!(test) { 2 } else { 60 })) };
}

#[cfg(any(test, feature = "test-support"))]
pub const TEST_BUILD: &str = "feedfacefeedfacefeedfacefeedfacefeedfacefeedfacefeedfacefeedface";

/// Serve a holder under the test's pinned LF_HOME until the check returns or panics.
#[cfg(any(test, feature = "test-support"))]
pub fn with_test_holder(check: impl FnOnce(&Place)) {
    let place = &Place::of(TEST_BUILD).unwrap();
    std::thread::scope(|threads| {
        // Dropping the watched directory stops the holder before the scope joins.
        let watched = tempfile::tempdir().unwrap();
        let path = watched.path().to_owned();
        let (ready, listening) = mpsc::channel();
        threads.spawn(move || {
            TEST_IDLE.set(Duration::from_secs(60));
            serve_for_home(place, TEST_BUILD, Some(&path), || ready.send(()).unwrap()).unwrap();
        });
        listening.recv_timeout(Duration::from_secs(5)).unwrap();
        check(place);
    });
}

/// Where one build's holder lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub socket: PathBuf,
    /// Held exclusively for the holder's life; only its holder touches `socket`.
    pub lock: PathBuf,
    /// `<terminal>/` directories: the holder writes `exit.json`, the server the rest.
    pub state: PathBuf,
}

impl Place {
    /// The place of the holder built from the executable hashing to `build`,
    /// a SHA-256 or its first twelve digits.
    pub fn of(build: &str) -> Result<Self> {
        let short = build.get(..12).context("holder build is a SHA-256")?;
        let private = crate::transport::private_directory()?;
        Ok(Self {
            socket: private.join(format!("holder-{short}.sock")),
            lock: private.join(format!("holder-{short}.lock")),
            state: crate::store::lf_home_dir().join("holders").join(short),
        })
    }

    pub fn terminal(&self, terminal: &str) -> PathBuf {
        self.state.join(terminal)
    }

    /// Whether a live holder has this place. A holder that is stopped, or whose
    /// unaccepted connections fill its socket's queue, refuses connections
    /// like a dead one; only the lock tells them apart.
    pub fn claimed(&self) -> bool {
        std::fs::File::open(&self.lock).is_ok_and(|lock| {
            let held = lock.try_lock_exclusive().is_err();
            if !held {
                let _ = fs2::FileExt::unlock(&lock);
            }
            held
        })
    }
}

/// SHA-256 of the running executable: what a holder is keyed by.
pub fn build() -> Result<String> {
    crate::installation::file_sha256(&std::env::current_exe()?.canonicalize()?)
}

/// What became of a `serve` call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Served {
    /// Another holder of this build is alive; nothing was touched.
    AlreadyHeld,
    /// This holder ran until its last child was gone.
    Finished,
}

/// `lf holder run`: hold this build's PTYs until the last child is gone or the
/// Machine home is removed.
pub fn run() -> Result<()> {
    let build = build()?;
    let home = crate::store::lf_home_dir();
    serve_for_home(&Place::of(&build)?, &build, Some(&home), || {
        // The one line the starting server waits for: what it started.
        let _ = writeln!(io::stdout(), "{} {build}", std::process::id());
        let _ = io::stdout().flush();
    })?;
    Ok(())
}

struct Terminal {
    request: String,
    child: ChildIdentity,
    rows: u16,
    cols: u16,
    /// Closed only when the terminal ends.
    master: Option<File>,
    slave: Option<String>,
    /// The slave side reported end of file before the child's wait returned.
    drained: bool,
    ring: VecDeque<u8>,
    written: u64,
    /// Positions where the PTY turned raw or cooked; the first entry is the
    /// state at or before the ring's start.
    modes: VecDeque<(u64, bool)>,
    /// The PTY's modes before the child ran.
    cooked: Option<libc::termios>,
    input: VecDeque<u8>,
    input_paste: Paste,
    ending: Option<Ending>,
    kept: bool,
    cycle: Option<Cycle>,
    retiring: bool,
    exit: Option<Exit>,
}

struct Ending {
    reply: mpsc::Sender<Answer>,
    kill_at: Option<Instant>,
}

/// The PTY's attributes, when it still answers.
fn attributes(fd: RawFd) -> Option<libc::termios> {
    // SAFETY: tcgetattr writes into a live termios; the descriptor is borrowed.
    unsafe {
        let mut termios = std::mem::zeroed::<libc::termios>();
        (libc::tcgetattr(fd, &mut termios) == 0).then_some(termios)
    }
}

impl Terminal {
    fn release(&mut self) {
        self.kept = false;
        if self.exit.is_some() {
            self.master = None;
            self.input.clear();
        }
    }

    /// Whether the PTY was raw for the byte at `at`, and where that changes.
    fn mode(&self, at: u64) -> (bool, Option<u64>) {
        let index = self
            .modes
            .iter()
            .rposition(|(from, _)| *from <= at)
            .unwrap_or(0);
        (
            self.modes[index].1,
            self.modes.get(index + 1).map(|(from, _)| *from),
        )
    }

    fn ring_start(&self) -> u64 {
        self.written - self.ring.len() as u64
    }

    fn push(&mut self, bytes: &[u8], raw: bool) {
        if self.modes.back().is_some_and(|(_, last)| *last != raw) {
            self.modes.push_back((self.written, raw));
        }
        self.written += bytes.len() as u64;
        self.ring.extend(bytes);
        let over = self.ring.len().saturating_sub(RING);
        self.ring.drain(..over);
        let start = self.ring_start();
        while self.modes.get(1).is_some_and(|(from, _)| *from <= start) {
            self.modes.pop_front();
        }
    }

    /// Up to `limit` bytes from position `at`, which the ring holds.
    fn slice(&self, at: u64, limit: usize) -> Vec<u8> {
        let start = (at - self.ring_start()) as usize;
        let end = self.ring.len().min(start + limit);
        self.ring.range(start..end).copied().collect()
    }

    /// Read what the child has written, at most `passes` buffers of it.
    fn drain(&mut self, passes: usize) {
        let mut bytes = [0; 16384];
        for _ in 0..passes {
            let Some(master) = self.master.as_mut() else {
                return;
            };
            match master.read(&mut bytes) {
                Ok(0) => {
                    self.drained = true;
                    return;
                }
                Ok(n) => {
                    let raw = crate::transport::is_raw(master.as_raw_fd());
                    self.push(&bytes[..n], raw);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                // Linux reports a closed slave as EIO.
                Err(_) => {
                    self.drained = true;
                    return;
                }
            }
        }
    }

    fn forward_input(&mut self) {
        if self.ending.is_some() || self.kept {
            return;
        }
        let Some(master) = self.master.as_mut() else {
            self.input.clear();
            return;
        };
        while !self.input.is_empty() {
            match master.write(self.input.as_slices().0) {
                Ok(0) => return,
                Ok(n) => {
                    self.input.drain(..n);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return,
            }
        }
    }

    fn held(&self, terminal: &str) -> Held {
        Held {
            terminal: terminal.to_owned(),
            request: self.request.clone(),
            child: self.child,
            rows: self.rows,
            cols: self.cols,
            written: self.written,
            ring_start: self.ring_start(),
            exit: self.exit.clone(),
        }
    }
}

enum Mode {
    Requests,
    Reader {
        terminal: String,
        at: u64,
        /// The mode last sent on this stream.
        raw: Option<bool>,
        cycle: Option<u32>,
    },
    Writer {
        terminal: String,
    },
    Ending(mpsc::Receiver<Answer>),
}

struct Connection {
    socket: UnixStream,
    received: Vec<u8>,
    output: VecDeque<u8>,
    mode: Mode,
    kept: Option<(String, u32)>,
    /// Close once `output` is written.
    closing: bool,
    closed: bool,
}

impl Connection {
    fn read(&mut self) {
        let mut bytes = [0; 16384];
        match self.socket.read(&mut bytes) {
            Ok(0) => self.closed = true,
            Ok(n) => self.received.extend_from_slice(&bytes[..n]),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            Err(_) => self.closed = true,
        }
    }

    fn flush(&mut self) {
        while !self.output.is_empty() {
            match self.socket.write(self.output.as_slices().0) {
                Ok(0) => {
                    self.closed = true;
                    return;
                }
                Ok(n) => {
                    self.output.drain(..n);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => {
                    self.closed = true;
                    return;
                }
            }
        }
        if self.closing {
            self.closed = true;
        }
    }
}

struct Holder<'a> {
    place: &'a Place,
    build: &'a str,
    terminals: BTreeMap<String, Terminal>,
    exits: mpsc::Sender<(String, u32, ExitStatus)>,
    waker: UnixStream,
}

/// Claim this build's socket and hold PTYs until the last child and reader are
/// gone and no start arrives for `IDLE`. `ready` runs once the socket accepts connections.
pub fn serve(place: &Place, build: &str, ready: impl FnOnce()) -> Result<Served> {
    serve_for_home(place, build, None, ready)
}

/// Like [`serve`], also exiting and closing every PTY (delivering SIGHUP to
/// children) once `home` is definitively removed (not found or replaced by a
/// new inode). Never triggers on transient I/O errors.
fn serve_for_home(
    place: &Place,
    build: &str,
    home: Option<&Path>,
    ready: impl FnOnce(),
) -> Result<Served> {
    let initial_home = home.and_then(crate::store::home_identity);
    if home.is_some_and(|dir| crate::store::home_removed(dir, initial_home)) {
        return Ok(Served::Finished);
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let home_watcher = home.and_then(|dir| crate::store::HomeRemovalWatcher::new(dir).ok());
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let home_watcher: Option<()> = None;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(&place.lock)
        .with_context(|| format!("Open holder lock {}", place.lock.display()))?;
    // The kernel releases this lock when the process dies, however it dies. A
    // holder too starved to answer still holds it, so nothing takes its socket.
    if lock.try_lock_exclusive().is_err() {
        return Ok(Served::AlreadyHeld);
    }
    // Only the lock's holder unlinks: whatever is at this path is a dead holder's.
    match std::fs::remove_file(&place.socket) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
        _ => {}
    }
    let listener = UnixListener::bind(&place.socket)
        .with_context(|| format!("Bind holder socket {}", place.socket.display()))?;
    std::fs::set_permissions(&place.socket, std::fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    let (wake, waker) = UnixStream::pair()?;
    wake.set_nonblocking(true)?;
    waker.set_nonblocking(true)?;
    let (exits, exited) = mpsc::channel();
    let mut holder = Holder {
        place,
        build,
        terminals: BTreeMap::new(),
        exits,
        waker,
    };
    ready();
    #[cfg(any(test, feature = "test-support"))]
    #[allow(non_snake_case)]
    let IDLE = TEST_IDLE.get();
    let mut connections: Vec<Connection> = Vec::new();
    let mut idle_since = Some(Instant::now());
    // When the kernel home-removal watch is active, poll sleeps with no timer
    // while children run; fall back to HOME_CHECK only if the watch failed.
    let mut next_home_check = home
        .filter(|_| home_watcher.is_none())
        .map(|_| Instant::now() + HOME_CHECK);
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let home_watch_fd = home_watcher.as_ref().map(AsRawFd::as_raw_fd);
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let home_watch_fd: Option<RawFd> = None;
    loop {
        let now = Instant::now();
        let idle_timeout = idle_since.map(|since| (since + IDLE).saturating_duration_since(now));
        let home_timeout = next_home_check.map(|due| due.saturating_duration_since(now));
        let timeout = holder
            .terminals
            .values()
            .filter_map(|terminal| terminal.ending.as_ref())
            .filter_map(|ending| ending.kill_at)
            .map(|deadline| deadline.saturating_duration_since(now))
            .chain(idle_timeout)
            .chain(home_timeout)
            .min();
        let ready = poll(
            &listener,
            &wake,
            home_watch_fd,
            &connections,
            &holder.terminals,
            timeout,
        );
        if ready.listener {
            while let Ok((socket, _)) = listener.accept() {
                if socket.set_nonblocking(true).is_ok() {
                    connections.push(Connection {
                        socket,
                        received: Vec::new(),
                        output: VecDeque::new(),
                        mode: Mode::Requests,
                        kept: None,
                        closing: false,
                        closed: false,
                    });
                }
            }
        }
        // Output first: a child never waits on a server, a reader or a request.
        for terminal in holder.terminals.values_mut() {
            if ready.readable.contains(&terminal_fd(terminal)) {
                terminal.drain(16);
            }
        }
        if ready.wake {
            let mut bytes = [0; 64];
            while matches!((&wake).read(&mut bytes), Ok(1..)) {}
        }
        while let Ok((terminal, pid, status)) = exited.try_recv() {
            holder.finish(&terminal, pid, status);
        }
        let now = Instant::now();
        for terminal in holder.terminals.values_mut() {
            if let Some(ending) = terminal
                .ending
                .as_mut()
                .filter(|end| end.kill_at.is_some_and(|at| at <= now))
            {
                crate::os_process::kill_process_group(terminal.child.pid);
                ending.kill_at = None;
            }
        }
        for connection in &mut connections {
            if ready.readable.contains(&connection.socket.as_raw_fd()) {
                connection.read();
            }
            holder.advance(connection);
            if connection.closed {
                holder.disconnect(connection);
            }
        }
        for terminal in holder.terminals.values_mut() {
            terminal.forward_input();
        }
        for connection in &mut connections {
            holder.feed(connection);
            connection.flush();
        }
        connections.retain_mut(|connection| {
            if connection.closed {
                holder.disconnect(connection);
            }
            !connection.closed
        });
        let check_home = if ready.home_watch {
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            if let Some(watcher) = &home_watcher {
                watcher.drain();
            }
            true
        } else {
            next_home_check.is_some_and(|due| Instant::now() >= due)
        };
        if check_home {
            if let Some(home) = home {
                if crate::store::home_removed(home, initial_home) {
                    // Closing each master PTY hangs up its foreground process group (SIGHUP).
                    for terminal in holder.terminals.values_mut() {
                        terminal.master = None;
                        terminal.input.clear();
                    }
                    let _ = std::fs::remove_file(&place.socket);
                    return Ok(Served::Finished);
                }
                if next_home_check.is_some() {
                    next_home_check = Some(Instant::now() + HOME_CHECK);
                }
            }
        }
        // A reader still on its way to an exit keeps the holder too.
        let running = holder
            .terminals
            .values()
            .any(|terminal| terminal.exit.is_none() || terminal.kept)
            || connections
                .iter()
                .any(|connection| matches!(connection.mode, Mode::Reader { .. }));
        idle_since = match (running, idle_since) {
            (true, _) => None,
            (false, None) => Some(Instant::now()),
            (false, since) => since,
        };
        if idle_since.is_some_and(|since| since.elapsed() >= IDLE) {
            let _ = std::fs::remove_file(&place.socket);
            return Ok(Served::Finished);
        }
    }
}

fn terminal_fd(terminal: &Terminal) -> RawFd {
    terminal.master.as_ref().map_or(-1, AsRawFd::as_raw_fd)
}

impl Holder<'_> {
    fn disconnect(&mut self, connection: &mut Connection) {
        if let Some((name, pid)) = connection.kept.take() {
            if let Some(held) = self
                .terminals
                .get_mut(&name)
                .filter(|held| held.child.pid == pid)
            {
                held.release();
            }
        }
        if let Mode::Writer { terminal } = &connection.mode {
            if let Some(held) = self.terminals.get_mut(terminal) {
                held.input.extend(held.input_paste.finish());
            }
            connection.mode = Mode::Requests;
        }
    }

    /// Act on what a connection has sent.
    fn advance(&mut self, connection: &mut Connection) {
        loop {
            match &connection.mode {
                // A reader sends nothing; whatever arrives is dropped.
                Mode::Reader { .. } | Mode::Ending(_) => {
                    connection.received.clear();
                    return;
                }
                Mode::Writer { terminal } => {
                    let Some(held) = self
                        .terminals
                        .get_mut(terminal)
                        .filter(|held| held.master.is_some())
                    else {
                        connection.closed = true;
                        return;
                    };
                    held.input_paste.observe(&connection.received);
                    held.input.extend(connection.received.drain(..));
                    return;
                }
                Mode::Requests => {}
            }
            let Some(end) = connection.received.iter().position(|byte| *byte == b'\n') else {
                if connection.received.len() > wire::MAX_LINE {
                    connection.closed = true;
                }
                return;
            };
            let line: Vec<u8> = connection.received.drain(..=end).collect();
            let answer = match serde_json::from_slice::<Request>(&line[..end]) {
                Ok(request) => self.answer(request, &mut connection.mode, &mut connection.kept),
                Err(error) => Some(Answer::Error {
                    message: format!("unreadable request: {error}"),
                }),
            };
            if let Some(answer) = answer {
                connection.output.extend(wire::line(&answer));
            }
        }
    }

    fn answer(
        &mut self,
        request: Request,
        mode: &mut Mode,
        kept: &mut Option<(String, u32)>,
    ) -> Option<Answer> {
        let unknown = |terminal: &str| Answer::Error {
            message: format!("holder does not hold terminal {terminal}"),
        };
        Some(match request {
            Request::Hello { revision } if revision < wire::REVISION => Answer::Incompatible {
                revision: wire::REVISION,
            },
            Request::Hello { .. } => Answer::Welcome {
                revision: wire::REVISION,
                build: self.build.to_owned(),
                pid: std::process::id(),
            },
            Request::List => Answer::Terminals {
                terminals: self
                    .terminals
                    .iter()
                    .map(|(name, terminal)| terminal.held(name))
                    .collect(),
            },
            Request::Child { terminal } => match self.terminals.get(&terminal) {
                Some(held) => Answer::Child {
                    pid: held.child.pid,
                },
                None => unknown(&terminal),
            },
            Request::Start(start) => match self.start(start) {
                Ok(child) => Answer::Started(child),
                Err(error) => Answer::Error {
                    message: format!("{error:#}"),
                },
            },
            Request::End { terminal, pid } if kept.is_none() => match self.end(&terminal, pid) {
                Ok(Some(reply)) => {
                    *kept = Some((terminal, pid));
                    *mode = Mode::Ending(reply);
                    return None;
                }
                Ok(None) => Answer::Skipped,
                Err(error) => Answer::Error {
                    message: format!("{error:#}"),
                },
            },
            Request::End { .. } => Answer::Skipped,
            Request::Retire { terminal } => match self.terminals.get_mut(&terminal) {
                None => unknown(&terminal),
                Some(held) => {
                    held.release();
                    if held.exit.is_none() {
                        held.retiring = true;
                        crate::os_process::kill_process_group(held.child.pid);
                    }
                    Answer::Done
                }
            },
            Request::Read { terminal, from } => match self.terminals.get(&terminal) {
                None => unknown(&terminal),
                // A position this PTY never reached belongs to another terminal.
                Some(held) if from > held.written => Answer::Error {
                    message: format!(
                        "terminal {terminal} has written {} bytes; cannot read from {from}",
                        held.written
                    ),
                },
                Some(_) => {
                    *mode = Mode::Reader {
                        terminal,
                        at: from,
                        raw: None,
                        cycle: None,
                    };
                    Answer::Reading
                }
            },
            Request::Write { terminal } => match self.terminals.get(&terminal) {
                None => unknown(&terminal),
                Some(_) => {
                    *mode = Mode::Writer { terminal };
                    Answer::Writing
                }
            },
            Request::Resize {
                terminal,
                rows,
                cols,
            } => match self.terminals.get_mut(&terminal) {
                None => unknown(&terminal),
                Some(held) => {
                    held.rows = rows;
                    held.cols = cols;
                    if let Some(master) = &held.master {
                        let _ = crate::transport::resize_foreground(master.as_raw_fd(), rows, cols);
                    }
                    Answer::Done
                }
            },
            Request::Restore { terminal } => match self.terminals.get(&terminal) {
                None => unknown(&terminal),
                Some(held) => {
                    if let (Some(master), Some(cooked)) = (&held.master, &held.cooked) {
                        // SAFETY: restores attributes read from this PTY before its child ran.
                        unsafe {
                            libc::tcsetattr(master.as_raw_fd(), libc::TCSANOW, cooked);
                        }
                    }
                    Answer::Done
                }
            },
            Request::Forget { terminal } => match self.terminals.get(&terminal) {
                None => Answer::Done,
                Some(held) if held.exit.is_none() => Answer::Error {
                    message: format!("terminal {terminal} is still running"),
                },
                Some(_) => {
                    self.terminals.remove(&terminal);
                    Answer::Done
                }
            },
        })
    }

    fn start(&mut self, start: Start) -> Result<ChildIdentity> {
        anyhow::ensure!(
            !start.terminal.is_empty()
                && start.terminal.len() <= 64
                && start
                    .terminal
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'),
            "terminal id {:?} is not a plain name",
            start.terminal
        );
        if let Some(held) = self.terminals.get_mut(&start.terminal) {
            if held.request == start.request {
                return Ok(held.child);
            }
            anyhow::ensure!(
                held.kept,
                "terminal {} is not kept for a start",
                start.terminal
            );
            let previous = held
                .exit
                .clone()
                .context("the previous child has not exited")?;
            let slave = reopen_slave(held)?;
            // A live replacement must never leave the previous child's exit
            // receipt behind for a subsequent adoption.
            let receipt = self.place.terminal(&start.terminal).join("exit.json");
            if let Err(error) = std::fs::remove_file(&receipt) {
                if error.kind() != io::ErrorKind::NotFound {
                    return Err(error).context("remove previous child exit");
                }
            }
            let child = match spawn(
                &start.terminal,
                start.launch,
                slave,
                &self.exits,
                &self.waker,
            ) {
                Ok(child) => child,
                Err(error) => {
                    let _ = record_exit(&self.place.terminal(&start.terminal), &previous);
                    return Err(error);
                }
            };
            held.child = child;
            held.request = start.request;
            held.exit = None;
            held.kept = false;
            held.drained = false;
            held.cycle = Some(Cycle {
                previous,
                pid: child.pid,
            });
            return Ok(child);
        }
        let (master, slave) = crate::transport::terminal_pair().map_err(|error| {
            anyhow::anyhow!(crate::transport::pty_failure(
                &error,
                crate::transport::pty_usage()
            ))
        })?;
        crate::transport::resize(master.as_raw_fd(), start.rows, start.cols)?;
        crate::transport::nonblocking(master.as_raw_fd())?;
        let cooked = attributes(master.as_raw_fd());
        let slave_name = crate::transport::tty_name(slave.as_raw_fd());
        let child = spawn(
            &start.terminal,
            start.launch,
            slave,
            &self.exits,
            &self.waker,
        )?;
        self.terminals.insert(
            start.terminal,
            Terminal {
                request: start.request,
                child,
                rows: start.rows,
                cols: start.cols,
                master: Some(master),
                slave: slave_name,
                drained: false,
                ring: VecDeque::new(),
                written: 0,
                modes: VecDeque::from([(0, false)]),
                cooked,
                input: VecDeque::new(),
                input_paste: Paste::default(),
                ending: None,
                kept: false,
                cycle: None,
                retiring: false,
                exit: None,
            },
        );
        Ok(child)
    }

    fn end(&mut self, name: &str, pid: u32) -> Result<Option<mpsc::Receiver<Answer>>> {
        let Some(terminal) = self.terminals.get_mut(name).filter(|terminal| {
            terminal.exit.is_none()
                && !terminal.retiring
                && terminal.child.pid == pid
                && terminal.ending.is_none()
                && terminal.input.is_empty()
                && !terminal.input_paste.is_open()
        }) else {
            return Ok(None);
        };
        anyhow::ensure!(
            terminal.slave.is_some(),
            "terminal has no slave device name"
        );
        // SAFETY: this PID is the terminal's own session leader, checked above.
        if unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) } < 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(libc::ESRCH) {
                return Ok(None);
            }
            return Err(error).context("end child for wake");
        }
        let (reply, answer) = mpsc::channel();
        terminal.kept = true;
        terminal.ending = Some(Ending {
            reply,
            kill_at: Some(Instant::now() + END_GRACE),
        });
        Ok(Some(answer))
    }

    /// Record a child's exit: its last output, then `exit.json`, then readers.
    fn finish(&mut self, name: &str, pid: u32, status: ExitStatus) {
        let Some(terminal) = self
            .terminals
            .get_mut(name)
            .filter(|terminal| terminal.child.pid == pid)
        else {
            return;
        };
        terminal.drain(RING / 16384 + 1);
        let exit = Exit {
            // Retire is an intentional end, even when the server that asked
            // for it is gone by the time another one takes up this receipt.
            code: if terminal.retiring {
                Some(0)
            } else {
                status.code()
            },
            signal: status.signal().filter(|_| !terminal.retiring),
            at: time::OffsetDateTime::now_utc().unix_timestamp(),
            written: terminal.written,
        };
        if !terminal.kept {
            // Closing the master hangs up whatever the child left on the PTY.
            terminal.master = None;
            terminal.input.clear();
        }
        if let Err(error) = record_exit(&self.place.terminal(name), &exit) {
            eprintln!("lf holder: cannot write exit of terminal {name}: {error:#}");
        }
        if let Some(ending) = terminal.ending.take() {
            let _ = ending.reply.send(Answer::Ended { exit: exit.clone() });
        }
        terminal.exit = Some(exit);
    }

    /// Queue a reader's next frames from its terminal's ring.
    fn feed(&self, connection: &mut Connection) {
        if let Mode::Ending(reply) = &connection.mode {
            if let Ok(answer) = reply.try_recv() {
                connection.output.extend(wire::line(&answer));
                connection.mode = Mode::Requests;
            }
            return;
        }
        let Mode::Reader {
            terminal,
            at,
            raw,
            cycle,
        } = &mut connection.mode
        else {
            return;
        };
        if connection.closing {
            return;
        }
        let Some(held) = self.terminals.get(terminal.as_str()) else {
            connection.closed = true;
            return;
        };
        if let Some(current) = held
            .cycle
            .as_ref()
            .filter(|current| *cycle != Some(current.pid))
        {
            json(Tag::Cycle, current, &mut connection.output);
            *cycle = Some(current.pid);
        }
        if *at < held.ring_start() {
            let gap = Gap {
                ring_start: held.ring_start(),
            };
            json(Tag::Gap, &gap, &mut connection.output);
            *at = gap.ring_start;
        }
        while *at < held.written && connection.output.len() < READER_QUEUE {
            let (mode, until) = held.mode(*at);
            if *raw != Some(mode) {
                json(Tag::Mode, &wire::Mode { raw: mode }, &mut connection.output);
                *raw = Some(mode);
            }
            let limit = until.map_or(wire::CHUNK, |until| wire::CHUNK.min((until - *at) as usize));
            let chunk = held.slice(*at, limit);
            wire::encode(Tag::Out, &chunk, &mut connection.output);
            *at += chunk.len() as u64;
        }
        if let Some(exit) = held
            .exit
            .as_ref()
            .filter(|_| !held.kept && *at == held.written)
        {
            json(Tag::Exit, exit, &mut connection.output);
            connection.closing = true;
        }
    }
}

fn reopen_slave(terminal: &Terminal) -> Result<File> {
    // macOS revokes the old slave at the session leader's exit. Open the
    // device again while the master keeps the PTY allocated.
    let path = terminal
        .slave
        .as_ref()
        .context("terminal has no slave device name")?;
    let slave = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOCTTY)
        .open(path)
        .context("reopen PTY slave")?;
    // SAFETY: slave is an open PTY; cooked was read from it before the first launch.
    unsafe {
        if let Some(cooked) = &terminal.cooked {
            if libc::tcsetattr(slave.as_raw_fd(), libc::TCSANOW, cooked) < 0 {
                return Err(io::Error::last_os_error()).context("restore PTY modes");
            }
        }
        if libc::tcflush(slave.as_raw_fd(), libc::TCIFLUSH) < 0 {
            return Err(io::Error::last_os_error()).context("flush old PTY input");
        }
    }
    crate::transport::resize(slave.as_raw_fd(), terminal.rows, terminal.cols)?;
    Ok(slave)
}

fn spawn(
    terminal: &str,
    launch: Launch,
    slave: File,
    exits: &mpsc::Sender<(String, u32, ExitStatus)>,
    waker: &UnixStream,
) -> Result<ChildIdentity> {
    let exits = exits.clone();
    let waker = waker.try_clone()?;
    let name = terminal.to_owned();
    let terminal_stdin = launch.command.stdin.is_none();
    let terminal_stderr = launch.command.stderr.is_none();
    let mut command = launch.command.into_command()?;
    if let Some(placement) = launch.placement {
        if let Some(tty) = crate::transport::tty_name(slave.as_raw_fd()) {
            command
                .env("LF_TERMINAL_ID", placement)
                .env("LF_TERMINAL_TTY", tty);
        }
    }
    if terminal_stdin {
        command.stdin(slave.try_clone()?);
    }
    command.stdout(slave.try_clone()?);
    if terminal_stderr {
        command.stderr(slave.try_clone()?);
    }
    // SAFETY: these syscalls only affect the child. Keep the slave descriptor
    // open until exec so it can become the controlling tty even with file stdin.
    unsafe {
        command.pre_exec(move || {
            // A detached holder may inherit SIGHUP = SIG_IGN.
            libc::signal(libc::SIGHUP, libc::SIG_DFL);
            if libc::setsid() < 0 || libc::ioctl(slave.as_raw_fd(), libc::TIOCSCTTY as _, 0) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command
        .spawn()
        .with_context(|| format!("start {}", command.get_program().to_string_lossy()))?;
    // The master must see the child's end even if nobody is watching.
    drop(command);
    let pid = child.id();
    let identity = ChildIdentity {
        pid,
        started_at: crate::process::os_process::process_started_at(pid)
            .ok()
            .flatten(),
    };
    std::thread::spawn(move || {
        if let Ok(status) = child.wait() {
            let _ = exits.send((name, pid, status));
            let _ = (&waker).write_all(&[1]);
        }
    });
    Ok(identity)
}

/// Write `exit.json` whole or not at all.
fn record_exit(directory: &Path, exit: &Exit) -> Result<()> {
    std::fs::create_dir_all(directory)?;
    let partial = directory.join("exit.json.partial");
    std::fs::write(&partial, serde_json::to_vec(exit)?)?;
    std::fs::rename(partial, directory.join("exit.json"))?;
    Ok(())
}

/// The exit a holder recorded for `terminal`, if its child has ended.
pub fn recorded_exit(place: &Place, terminal: &str) -> Result<Option<Exit>> {
    match std::fs::read(place.terminal(terminal).join("exit.json")) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

struct Ready {
    listener: bool,
    wake: bool,
    home_watch: bool,
    readable: Vec<RawFd>,
}

fn poll(
    listener: &UnixListener,
    wake: &UnixStream,
    home_watch: Option<RawFd>,
    connections: &[Connection],
    terminals: &BTreeMap<String, Terminal>,
    timeout: Option<Duration>,
) -> Ready {
    let pollfd = |fd: RawFd, events: libc::c_short| libc::pollfd {
        fd,
        events,
        revents: 0,
    };
    let mut fds = vec![
        pollfd(listener.as_raw_fd(), libc::POLLIN),
        pollfd(wake.as_raw_fd(), libc::POLLIN),
    ];
    let home_watch_index = home_watch.map(|fd| {
        let idx = fds.len();
        fds.push(pollfd(fd, libc::POLLIN));
        idx
    });
    let dynamic_start = fds.len();
    for connection in connections {
        let mut events = 0;
        // A writer ahead of its child waits; everything else is read at once.
        let full = matches!(&connection.mode, Mode::Writer { terminal }
            if terminals.get(terminal).is_some_and(|held| held.input.len() >= INPUT));
        if !full {
            events |= libc::POLLIN;
        }
        // A reader with ring left to send waits on its socket, not the child.
        let behind = matches!(&connection.mode, Mode::Reader { terminal, at, .. }
            if !connection.closing
                && terminals.get(terminal).is_some_and(|held| *at < held.written || (!held.kept && held.exit.is_some())));
        if !connection.output.is_empty() || behind {
            events |= libc::POLLOUT;
        }
        fds.push(pollfd(connection.socket.as_raw_fd(), events));
    }
    for terminal in terminals.values() {
        let Some(master) = &terminal.master else {
            continue;
        };
        let mut events = 0;
        if !terminal.drained {
            events |= libc::POLLIN;
        }
        if !terminal.input.is_empty() && !terminal.kept && terminal.ending.is_none() {
            events |= libc::POLLOUT;
        }
        if events != 0 {
            fds.push(pollfd(master.as_raw_fd(), events));
        }
    }
    let timeout = timeout.map_or(-1, |timeout| {
        libc::c_int::try_from(timeout.as_nanos().div_ceil(1_000_000)).unwrap_or(libc::c_int::MAX)
    });
    // SAFETY: poll reads a live array of exactly fds.len() descriptors.
    unsafe {
        libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout);
    }
    Ready {
        listener: fds[0].revents != 0,
        wake: fds[1].revents != 0,
        home_watch: home_watch_index.is_some_and(|idx| fds[idx].revents != 0),
        readable: fds[dynamic_start..]
            .iter()
            .filter(|fd| fd.revents & !libc::POLLOUT != 0)
            .map(|fd| fd.fd)
            .collect(),
    }
}

#[cfg(test)]
mod tests;
