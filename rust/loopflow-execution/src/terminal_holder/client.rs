//! The server's side of a holder connection, and how a holder is started.

use std::fs::OpenOptions;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};

use super::wire::{self, Answer, ChildIdentity, Decoder, Exit, Held, Request, Start};
use super::Place;
use crate::os_process::service::Service;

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
    pub fn start(&mut self, start: Start) -> Result<ChildIdentity> {
        match self.request(&Request::Start(start))? {
            Answer::Started(child) => Ok(child),
            Answer::Error { message } => bail!("Holder could not start: {message}"),
            other => bail!("Holder answered start with {other:?}"),
        }
    }

    /// Observe the selected child's exit. Keep this connection until the
    /// replacement starts so the holder keeps the PTY.
    pub fn end(&mut self, terminal: &str, pid: u32) -> Result<Option<Exit>> {
        self.socket
            .get_ref()
            .set_read_timeout(Some(super::END_GRACE + Duration::from_secs(5)))?;
        match self.request(&Request::End {
            terminal: terminal.to_owned(),
            pid,
        })? {
            Answer::Ended { exit } => Ok(Some(exit)),
            Answer::Skipped => Ok(None),
            Answer::Error { message } => bail!("Holder could not end child: {message}"),
            other => bail!("Holder answered end with {other:?}"),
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

/// A bare copy of the installed build can start its holder inside the app.
fn holder_executable() -> io::Result<PathBuf> {
    #[cfg(test)]
    if let Some(executable) = HOLDER_EXECUTABLE.with_borrow(Clone::clone) {
        return Ok(executable);
    }
    let current = std::env::current_exe()?;
    #[cfg(target_os = "macos")]
    if !crate::installation::is_app_helper(&current) {
        if let Some(helper) = crate::installation::installed_cli()
            .ok()
            .filter(|path| matching_helper(path, &current))
        {
            return Ok(helper);
        }
    }
    Ok(current)
}

#[cfg(target_os = "macos")]
fn matching_helper(candidate: &Path, current: &Path) -> bool {
    crate::installation::is_app_helper(candidate)
        && crate::installation::same_build(candidate, current)
}

/// Sample a fresh holder even when no session is running.
#[cfg(target_os = "macos")]
pub(crate) fn probe_file_access() -> Result<loopflow_model::contract::FileAccess> {
    let executable = holder_executable()?;
    let (stdout, out) = io::pipe()?;
    let (stderr, err) = io::pipe()?;
    crate::observe::record_spawn();
    let child = Service::FileAccess.spawn(&executable, out.into(), err.into())?;
    let output =
        crate::os_process::collect_pipes(child, stdout, stderr, Duration::from_secs(3), 64 * 1024)?;
    if !output.status.success() {
        bail!("lf holder file-access exited with {}", output.status);
    }
    Ok(serde_json::from_slice(&output.stdout)?)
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
    let (output, ready) = io::pipe()?;
    Service::Holder
        .spawn(executable, ready.into(), log.into())
        .context("Start lf holder run")?
        .reap();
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

    #[cfg(target_os = "macos")]
    #[test]
    fn only_a_live_helper_of_this_build_can_replace_a_bare_holder() {
        let dir = tempfile::tempdir().unwrap();
        let current = dir.path().join("lf");
        let helper = dir.path().join("Test.app/Contents/MacOS/lf");
        std::fs::create_dir_all(helper.parent().unwrap()).unwrap();
        std::fs::write(&current, b"first").unwrap();
        std::fs::copy(&current, &helper).unwrap();
        assert!(!super::matching_helper(&current, &current));
        assert!(super::matching_helper(&helper, &current));
        std::fs::write(&helper, b"other").unwrap();
        assert!(!super::matching_helper(&helper, &current));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn holder_responsibility_across_server_exit() {
        use crate::file_access::responsible_pid;
        use std::{env, fs, process};

        // Run the launcher in a separate process so we can observe its surviving
        // holder from here after the launcher has exited.
        if let Some(helper) = env::var_os("TEST_HOLDER_LAUNCHER") {
            let helper = std::path::Path::new(&helper);
            let pid: u32 = spawn(helper).unwrap().unwrap().parse().unwrap();
            let before = responsible_pid(pid).unwrap();
            let parent = responsible_pid(process::id()).unwrap();
            fs::write(
                helper.with_extension("json"),
                serde_json::to_vec(&[pid, before, parent]).unwrap(),
            )
            .unwrap();
            return;
        }

        for bundled in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let helper = dir.path().join(if bundled {
                "Test.app/Contents/MacOS/lf"
            } else {
                "lf"
            });
            fs::create_dir_all(helper.parent().unwrap()).unwrap();
            fs::write(
                &helper,
                "#!/bin/sh\n[ \"$*\" = 'holder run' ] || exit 1\necho $$ $$\nexec /bin/sleep 10\n",
            )
            .unwrap();
            fs::set_permissions(&helper, fs::Permissions::from_mode(0o755)).unwrap();
            let status = process::Command::new(env::current_exe().unwrap())
                .args(["--exact", std::thread::current().name().unwrap()])
                .env("TEST_HOLDER_LAUNCHER", &helper)
                .status()
                .unwrap();
            assert!(status.success());
            let [pid, before, parent]: [u32; 3] =
                serde_json::from_slice(&fs::read(helper.with_extension("json")).unwrap()).unwrap();
            let after = responsible_pid(pid);
            // SAFETY: the fixture reported its own pid and sleeps until stopped.
            unsafe {
                libc::kill(pid as libc::pid_t, libc::SIGKILL);
            }
            if bundled {
                assert_eq!(before, pid);
                assert_eq!(after, Some(pid));
            } else {
                assert_ne!(parent, pid);
                assert_eq!(before, parent);
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn file_access_refreshes_on_return_and_failed_probes_are_unknown() {
        use crate::file_access::read;
        use loopflow_model::contract::{FileAccess, FileAccessSubject};

        let cache = std::sync::Arc::new(crate::observe::Cache::default());
        let dir = tempfile::tempdir().unwrap();
        let executable = dir.path().join("Test.app/Contents/MacOS/lf");
        std::fs::create_dir_all(executable.parent().unwrap()).unwrap();
        super::HOLDER_EXECUTABLE.set(Some(executable.clone()));
        let cases: Vec<FileAccess> = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/dto/contract_file_access.json"
        ))
        .unwrap();
        std::fs::write(
            &executable,
            format!(
                "#!/bin/sh\n[ \"$*\" = 'holder file-access' ] || exit 1\necho '{}'\n",
                serde_json::to_string(&cases[0]).unwrap()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
        cache.read_once(|| {
            assert_eq!(read().as_ref(), Some(&cases[0]));
            std::fs::remove_file(&executable).unwrap();
            assert_eq!(read().as_ref(), Some(&cases[0]));
        });
        assert_eq!(
            cache.read_once(read).unwrap().subject,
            FileAccessSubject::Unknown
        );
        super::HOLDER_EXECUTABLE.set(None);
    }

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
