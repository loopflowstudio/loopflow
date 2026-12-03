//! The server's side of a holder connection, and how a holder is started.

use std::fs::OpenOptions;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};

use super::wire::{self, Answer, Decoder, Held, Launch, Request, Start};
use super::Place;

/// How long one request waits for its answer line.
const ANSWER: Duration = Duration::from_secs(10);
/// How long a started holder has to accept its first connection.
const STARTUP: Duration = Duration::from_secs(20);

/// A holder as its `hello` describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Welcome {
    pub revision: u32,
    pub build: String,
    pub pid: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CycleOutcome {
    Started(u32),
    Pending,
    Skipped,
}

/// One request connection to a holder.
#[derive(Debug)]
pub struct Client {
    socket: BufReader<UnixStream>,
}

impl Client {
    /// Connect to the holder at `place`. A refusal or a missing socket says no
    /// holder is listening there; it says nothing about agents.
    pub fn connect(place: &Place) -> io::Result<Self> {
        Self::connect_within(place, ANSWER)
    }

    /// Connect, giving each request `answer` to be answered: an event loop
    /// serving many terminals cannot wait long on one holder.
    pub fn connect_within(place: &Place, answer: Duration) -> io::Result<Self> {
        let socket = UnixStream::connect(&place.socket)?;
        socket.set_read_timeout(Some(answer))?;
        socket.set_write_timeout(Some(answer))?;
        Ok(Self {
            socket: BufReader::new(socket),
        })
    }

    /// The holder of `build` at `place`, started first when none is listening.
    /// Starting is idempotent: a holder that is alive keeps its lock and its
    /// socket.
    pub fn ensure(place: &Place, build: &str) -> Result<Self> {
        if let Ok(client) = Self::connect(place) {
            return Ok(client);
        }
        let executable = holder_executable()?;
        // The executable was replaced since this process started: its holder
        // binds another build's place, and nobody will bind this one.
        if let Some(started) = spawn(&executable)?.filter(|started| started != build) {
            // Twelve digits, as the socket and state directory are named.
            let short = |build: &str| build.get(..12).unwrap_or(build).to_owned();
            bail!(
                "The executable at {} is now build {}; this server is build {} and has been \
                 replaced since it started. Run `lf install server` to restart it",
                executable.display(),
                short(&started),
                short(build)
            );
        }
        let deadline = Instant::now() + STARTUP;
        loop {
            match Self::connect(place) {
                Ok(client) => return Ok(client),
                Err(error) if Instant::now() >= deadline => {
                    return Err(error).with_context(|| {
                        format!("Holder at {} is not answering", place.socket.display())
                    })
                }
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    }

    pub fn request(&mut self, request: &Request) -> Result<Answer> {
        self.socket.get_mut().write_all(&wire::line(request))?;
        let mut line = String::new();
        self.socket
            .read_line(&mut line)
            .context("Holder did not answer; the request's outcome is unknown")?;
        anyhow::ensure!(
            !line.is_empty(),
            "Holder closed the connection; the request's outcome is unknown"
        );
        Ok(serde_json::from_str(&line)?)
    }

    pub fn hello(&mut self) -> Result<Welcome> {
        match self.request(&Request::Hello {
            revision: wire::REVISION,
        })? {
            Answer::Welcome {
                revision,
                build,
                pid,
            } => Ok(Welcome {
                revision,
                build,
                pid,
            }),
            Answer::Incompatible { revision } => {
                bail!("Holder speaks revision {revision}, newer than this lf; run lf install")
            }
            other => bail!("Holder answered hello with {other:?}"),
        }
    }

    pub fn list(&mut self) -> Result<Vec<Held>> {
        match self.request(&Request::List)? {
            Answer::Terminals { terminals } => Ok(terminals),
            other => bail!("Holder answered list with {other:?}"),
        }
    }

    /// Start a child, or learn the pid of the one this request already started.
    pub fn start(&mut self, start: Start) -> Result<u32> {
        match self.request(&Request::Start(start))? {
            Answer::Started { pid } => Ok(pid),
            Answer::Error { message } => bail!("Holder could not start: {message}"),
            other => bail!("Holder answered start with {other:?}"),
        }
    }

    pub fn cycle_state(mut self, terminal: &str, pid: u32) -> Result<wire::CycleState> {
        match self.request(&Request::CycleState {
            terminal: terminal.to_owned(),
            pid,
        })? {
            Answer::CycleState { state } => Ok(state),
            other => bail!("Holder answered cycle state with {other:?}"),
        }
    }

    /// Replace the child the caller selected while keeping the PTY.
    pub fn cycle(mut self, terminal: &str, pid: u32, launch: Launch) -> Result<CycleOutcome> {
        self.socket
            .get_ref()
            .set_read_timeout(Some(super::CYCLE_GRACE + Duration::from_secs(2)))?;
        match self.request(&Request::Cycle {
            terminal: terminal.to_owned(),
            pid,
            launch,
        })? {
            Answer::Started { pid } => Ok(CycleOutcome::Started(pid)),
            Answer::CyclePending => Ok(CycleOutcome::Pending),
            Answer::CycleSkipped => Ok(CycleOutcome::Skipped),
            Answer::Error { message } => bail!("Holder could not cycle: {message}"),
            other => bail!("Holder answered cycle with {other:?}"),
        }
    }

    pub fn forget(&mut self, terminal: &str) -> Result<()> {
        self.done(Request::Forget {
            terminal: terminal.to_owned(),
        })
    }

    fn done(&mut self, request: Request) -> Result<()> {
        match self.request(&request)? {
            Answer::Done => Ok(()),
            Answer::Error { message } => bail!("{message}"),
            other => bail!("Holder answered with {other:?}"),
        }
    }

    /// Turn this connection into `terminal`'s output from byte `from`.
    pub fn read(mut self, terminal: &str, from: u64) -> Result<Output> {
        match self.request(&Request::Read {
            terminal: terminal.to_owned(),
            from,
        })? {
            Answer::Reading => {}
            Answer::Error { message } => bail!("{message}"),
            other => bail!("Holder answered read with {other:?}"),
        }
        let mut decoder = Decoder::default();
        decoder.extend(self.socket.buffer());
        let socket = self.socket.into_inner();
        // macOS refuses socket options once the holder has sent an ended
        // terminal's last frames and closed; those frames are still readable.
        let _ = socket.set_read_timeout(None);
        Ok(Output { socket, decoder })
    }

    /// Turn this connection into `terminal`'s input.
    pub fn write(mut self, terminal: &str) -> Result<UnixStream> {
        match self.request(&Request::Write {
            terminal: terminal.to_owned(),
        })? {
            Answer::Writing => {}
            Answer::Error { message } => bail!("{message}"),
            other => bail!("Holder answered write with {other:?}"),
        }
        let socket = self.socket.into_inner();
        let _ = socket.set_write_timeout(None);
        Ok(socket)
    }
}

/// One terminal's output stream.
#[derive(Debug)]
pub struct Output {
    pub socket: UnixStream,
    pub decoder: Decoder,
}

#[cfg(any(test, feature = "test-support"))]
impl Output {
    /// The next frame, waiting for it. End of stream without an exit frame is
    /// a lost connection, not an exit.
    pub fn frame(&mut self) -> io::Result<super::wire::Frame> {
        use std::io::Read;
        loop {
            if let Some(frame) = self.decoder.frame()? {
                return Ok(frame);
            }
            let mut bytes = [0; 16384];
            match self.socket.read(&mut bytes)? {
                0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                n => self.decoder.extend(&bytes[..n]),
            }
        }
    }
}

#[cfg(test)]
thread_local! {
    /// A test's stand-in for the executable its holder is started from.
    pub(super) static HOLDER_EXECUTABLE: std::cell::RefCell<Option<PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

/// The executable a holder is started from: this process's own.
fn holder_executable() -> io::Result<PathBuf> {
    #[cfg(test)]
    if let Some(executable) = HOLDER_EXECUTABLE.with_borrow(Clone::clone) {
        return Ok(executable);
    }
    std::env::current_exe()
}

/// Start a holder from `executable` in its own session, so that stopping or
/// replacing the server's service leaves it running, and wait until it is
/// listening or has found another holder of its build already there. Returns
/// the build its ready line names; a holder that found the lock taken says
/// nothing.
fn spawn(executable: &Path) -> Result<Option<String>> {
    let logs = crate::store::lf_home_dir().join("logs");
    std::fs::create_dir_all(&logs)?;
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(logs.join("holder.log"))
        .with_context(|| format!("Cannot open holder log in {}", logs.display()))?;
    let mut command = Command::new(executable);
    crate::terminal_host::remove_host_context(&mut command);
    command
        .args(["holder", "run"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(log);
    // SAFETY: only an async-signal-safe syscall is used between fork and exec.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command.spawn().context("Start lf holder run")?;
    let output = child.stdout.take().expect("ready pipe configured");
    // Reap it when it exits.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    // `<pid> <build>`, or end of file from a holder that found the lock taken.
    let mut line = String::new();
    BufReader::new(output).read_line(&mut line)?;
    Ok(line.split_whitespace().nth(1).map(str::to_owned))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::spawn;
    use crate::terminal_host::HOST_CONTEXT;

    #[test]
    fn holder_starts_without_host_context() {
        let ledger = crate::journal::TestLedgerGuard::new();
        let _host = crate::test_ambient::EnvGuard::clear(HOST_CONTEXT);
        for name in HOST_CONTEXT {
            std::env::set_var(name, "caller");
        }
        let executable = ledger.home().join("lf");
        std::fs::write(
            &executable,
            format!(
                "#!/bin/sh\n\
                 for name in {}; do printenv \"$name\" >/dev/null && exit 1; done\n\
                 printf '%s fixture-build\\n' \"$$\"\n",
                HOST_CONTEXT.join(" ")
            ),
        )
        .unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            spawn(&executable).unwrap().as_deref(),
            Some("fixture-build")
        );
    }
}
