use anyhow::{ensure, Context, Result};
use std::fs;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

pub(super) fn start(home: &Path, executable: &Path, replace: bool) -> Result<()> {
    if replace {
        let socket = crate::machine::socket_path_at(home)?;
        if let Some(server) = ServerProcess::listening(&socket)? {
            server.retire()?;
        }
    }
    let logs = home.join("logs");
    fs::create_dir_all(&logs)?;
    let log = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(logs.join("server.log"))?;
    let mut command = Command::new(executable);
    crate::os_process::detached::configure(&mut command);
    for (key, _) in std::env::vars_os() {
        if key.as_encoded_bytes().starts_with(b"LF_") {
            command.env_remove(key);
        }
    }
    command
        .args(["server", "run"])
        .current_dir(home)
        .env("LF_HOME", home)
        .env("LF_BIN", executable)
        .stdout(log.try_clone()?)
        .stderr(log);
    // Close every inherited descriptor above stderr (including caller release
    // locks and worktree leases, which intentionally clear FD_CLOEXEC for work
    // children) so the long-lived daemon never holds a caller's lock open.
    let descriptors = crate::os_process::detached::inherited_descriptors();
    // SAFETY: fcntl(F_SETFD, FD_CLOEXEC) is async-signal-safe and
    // affects only the child; Rust's own exec-error pipe is already CLOEXEC.
    unsafe {
        command.pre_exec(move || {
            for fd in &descriptors {
                libc::fcntl(*fd, libc::F_SETFD, libc::FD_CLOEXEC);
            }
            Ok(())
        });
    }
    let mut child = command.spawn().context("start detached lf server run")?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// A process reached through this Machine's private socket or named by its
/// supervisor, with an exit watch installed before we ask anything to stop it.
#[derive(Debug)]
pub(super) struct ServerProcess {
    pid: libc::pid_t,
    exit: OwnedFd,
    #[cfg(target_os = "macos")]
    started_at: i64,
}

impl ServerProcess {
    pub(super) fn listening(path: &Path) -> Result<Option<Self>> {
        loop {
            let Some(pid) = socket_peer(path)? else {
                return Ok(None);
            };
            let process = Self::server(pid)?;
            // Between connect and pin, a supervisor could have respawned.
            if socket_peer(path)? == Some(pid) {
                return Ok(process);
            }
        }
    }

    pub(super) fn server(pid: libc::pid_t) -> Result<Option<Self>> {
        let Some(process) = Self::pin(pid)? else {
            return Ok(None);
        };
        let args = crate::process::OsProcess::arguments(pid as u32)?;
        if process.exited_within(Duration::ZERO)? {
            return Ok(None);
        }
        ensure!(
            args.is_some_and(|args| args.len() == 3 && args[1..] == ["server", "run"]),
            "process {pid} is not a Loopflow server"
        );
        Ok(Some(process))
    }

    pub(super) fn pid(&self) -> libc::pid_t {
        self.pid
    }

    pub(super) fn retire(&self) -> Result<()> {
        self.retire_within(Duration::from_secs(10))
    }

    fn retire_within(&self, grace: Duration) -> Result<()> {
        self.signal(libc::SIGTERM)?;
        if !self.exited_within(grace)? {
            self.signal(libc::SIGKILL)?;
            ensure!(
                self.exited_within(Duration::from_secs(2))?,
                "previous Loopflow server (PID {}) did not exit after SIGKILL",
                self.pid
            );
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    fn pin(pid: libc::pid_t) -> Result<Option<Self>> {
        ensure!(pid > 0, "invalid Loopflow server PID {pid}");
        let Some(before) = crate::process::OsProcess::observe(pid as u32)? else {
            return Ok(None);
        };
        // SAFETY: kqueue returns a new descriptor or -1.
        let exit = owned_fd(unsafe { libc::kqueue() })?;
        // SAFETY: the descriptor is live and fcntl retains no pointer.
        if unsafe { libc::fcntl(exit.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
            return Err(io::Error::last_os_error().into());
        }
        let register = libc::kevent {
            ident: pid as usize,
            filter: libc::EVFILT_PROC,
            flags: libc::EV_ADD | libc::EV_CLEAR,
            fflags: libc::NOTE_EXIT,
            data: 0,
            udata: std::ptr::null_mut(),
        };
        // SAFETY: register points to one initialized event; no output events requested.
        let result = unsafe {
            libc::kevent(
                exit.as_raw_fd(),
                &register,
                1,
                std::ptr::null_mut(),
                0,
                std::ptr::null(),
            )
        };
        if result < 0 {
            let error = io::Error::last_os_error();
            return if error.raw_os_error() == Some(libc::ESRCH) {
                Ok(None)
            } else {
                Err(error.into())
            };
        }
        if !crate::process::OsProcess::observe(pid as u32)?
            .is_some_and(|now| now.matches_start(pid as u32, before.started_at))
        {
            return Ok(None);
        }
        Ok(Some(Self {
            pid,
            exit,
            started_at: before.started_at,
        }))
    }

    #[cfg(target_os = "linux")]
    fn pin(pid: libc::pid_t) -> Result<Option<Self>> {
        ensure!(pid > 0, "invalid Loopflow server PID {pid}");
        // SAFETY: pidfd_open returns a new descriptor or -1.
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
        match owned_fd(fd as i32) {
            Ok(exit) => Ok(Some(Self { pid, exit })),
            Err(error) if error.raw_os_error() == Some(libc::ESRCH) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    #[cfg(target_os = "macos")]
    fn signal(&self, signal: libc::c_int) -> Result<()> {
        // kqueue follows the original process, not its recycled PID. Recheck
        // the birth identity and pending exit at each signal, including KILL.
        if !crate::process::OsProcess::observe(self.pid as u32)?
            .is_some_and(|now| now.matches_start(self.pid as u32, self.started_at))
            || self.exited_within(Duration::ZERO)?
        {
            return Ok(());
        }
        // SAFETY: a positive PID addresses one process, verified above.
        let result = unsafe { libc::kill(self.pid, signal) };
        signal_result(result)
    }

    #[cfg(target_os = "linux")]
    fn signal(&self, signal: libc::c_int) -> Result<()> {
        // SAFETY: the live pidfd addresses only the process pinned above.
        let result = unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                self.exit.as_raw_fd(),
                signal,
                std::ptr::null::<libc::siginfo_t>(),
                0,
            )
        };
        signal_result(result as i32)
    }

    fn exited_within(&self, budget: Duration) -> Result<bool> {
        // On macOS the exit event is consumed by kevent; cache it by keeping
        // it queued and poll the kqueue descriptor instead.
        let deadline = Instant::now() + budget;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let mut poll = libc::pollfd {
                fd: self.exit.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            let ms = remaining.as_nanos().div_ceil(1_000_000);
            // SAFETY: poll points to one live descriptor entry.
            let result = unsafe { libc::poll(&mut poll, 1, ms as libc::c_int) };
            if result == 0 {
                return Ok(false);
            }
            if result > 0 {
                ensure!(poll.revents & libc::POLLIN != 0, "server exit watch failed");
                return Ok(true);
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error.into());
            }
        }
    }
}

fn owned_fd(fd: libc::c_int) -> io::Result<OwnedFd> {
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the caller just created this descriptor and it has no other owner.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn signal_result(result: libc::c_int) -> Result<()> {
    if result < 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::ESRCH) {
            return Err(error.into());
        }
    }
    Ok(())
}

fn socket_peer(path: &Path) -> io::Result<Option<libc::pid_t>> {
    let socket = match UnixStream::connect(path) {
        Ok(socket) => socket,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound
            ) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    #[cfg(target_os = "macos")]
    let (level, name, mut credentials) = (libc::SOL_LOCAL, libc::LOCAL_PEERPID, 0);
    #[cfg(target_os = "linux")]
    let (level, name, mut credentials) = (
        libc::SOL_SOCKET,
        libc::SO_PEERCRED,
        libc::ucred {
            pid: 0,
            uid: 0,
            gid: 0,
        },
    );
    let mut size = std::mem::size_of_val(&credentials) as libc::socklen_t;
    // SAFETY: the socket and output buffers are live.
    let result = unsafe {
        libc::getsockopt(
            socket.as_raw_fd(),
            level,
            name,
            (&raw mut credentials).cast(),
            &mut size,
        )
    };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    #[cfg(target_os = "linux")]
    let credentials = credentials.pid;
    Ok(Some(credentials))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal_host::HOST_CONTEXT;
    use std::io::{BufRead, BufReader};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::process::ExitStatusExt;
    use std::process::Stdio;

    #[test]
    fn detached_server_keeps_its_execution_home_without_host_context() {
        let _environment = loopflow_test_support::env_lock().lock().unwrap();
        let _host = crate::test_ambient::EnvGuard::clear(HOST_CONTEXT);
        for name in HOST_CONTEXT {
            std::env::set_var(name, "caller");
        }
        let home = tempfile::tempdir().unwrap();
        let path = home.path().canonicalize().unwrap();
        let executable = path.join("lf");
        std::fs::write(
            &executable,
            format!(
                "#!/bin/sh\n\
                 for name in {}; do printenv \"$name\" >/dev/null && exit 1; done\n\
                 [ \"$LF_HOME\" = \"$PWD\" ] && [ \"$LF_BIN\" = \"$0\" ] && echo ready\n",
                HOST_CONTEXT.join(" ")
            ),
        )
        .unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
        start(&path, &executable, false).unwrap();

        let log = path.join("logs/server.log");
        let deadline = Instant::now() + Duration::from_secs(5);
        while !std::fs::read_to_string(&log).unwrap().contains("ready") {
            assert!(
                Instant::now() < deadline,
                "detached server did not report ready"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn retirement_waits_for_kernel_exit_even_when_sigterm_is_ignored() {
        let mut child = Command::new("/bin/sh")
            .args(["-c", "trap '' TERM; echo ready; exec sleep 60"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut ready = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut ready)
            .unwrap();
        let result = (|| -> Result<()> {
            ensure!(ready.trim() == "ready", "fixture did not start");
            let server = ServerProcess::pin(child.id() as libc::pid_t)?.unwrap();
            ensure!(
                !server.exited_within(Duration::ZERO)?,
                "fixture already exited"
            );
            server.retire_within(Duration::from_millis(50))?;
            Ok(())
        })();
        if result.is_err() {
            let _ = child.kill();
        }
        let status = child.try_wait().unwrap();
        let reaped = status.unwrap_or_else(|| {
            let _ = child.kill();
            child.wait().unwrap()
        });
        result.unwrap();
        assert!(status.is_some(), "fence returned before the kernel exit");
        assert_eq!(reaped.signal(), Some(libc::SIGKILL));
    }
}
