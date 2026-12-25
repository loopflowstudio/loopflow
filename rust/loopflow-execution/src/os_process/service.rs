//! Long-lived lf services and the short-lived probe of a new holder.
//! All three start in a new session with only their standard streams open.

use std::io;
use std::os::fd::OwnedFd;
use std::path::Path;
use std::process::{Child, Command, ExitStatus};

use super::detached;

#[derive(Debug)]
pub(crate) enum Service<'a> {
    Holder,
    #[cfg(target_os = "macos")]
    FileAccess,
    Server {
        home: &'a Path,
    },
}

impl Service<'_> {
    pub(crate) fn spawn(
        self,
        executable: &Path,
        stdout: OwnedFd,
        stderr: OwnedFd,
    ) -> io::Result<Spawned> {
        let mut command = Command::new(executable);
        // Materialize one environment for both Command and posix_spawn.
        command
            .env_clear()
            .envs(std::env::vars_os().filter(|(key, _)| {
                !matches!(self, Self::Server { .. }) || !key.as_encoded_bytes().starts_with(b"LF_")
            }));
        crate::terminal_host::remove_host_context(&mut command);
        match self {
            Self::Holder => command.args(["holder", "run"]),
            #[cfg(target_os = "macos")]
            Self::FileAccess => command.args(["holder", "file-access"]),
            Self::Server { home } => command
                .args(["server", "run"])
                .current_dir(home)
                .env("LF_HOME", home)
                .env("LF_BIN", executable),
        };

        #[cfg(target_os = "macos")]
        if crate::installation::is_app_helper(executable) {
            if let Some(child) = macos::spawn(&command, &stdout, &stderr)? {
                return Ok(child);
            }
        }

        // Bare executables keep their launcher's grants.
        detached::configure(&mut command);
        command
            .stdout(stdout)
            .stderr(stderr)
            .spawn()
            .map(Spawned::Command)
    }
}

/// posix_spawn returns a pid that std cannot turn into a Child. Keep exactly
/// one owner of the wait in either case.
#[derive(Debug)]
pub(crate) enum Spawned {
    Command(Child),
    #[cfg(target_os = "macos")]
    App(libc::pid_t),
}

impl Spawned {
    pub(crate) fn id(&self) -> u32 {
        match self {
            Self::Command(child) => child.id(),
            #[cfg(target_os = "macos")]
            Self::App(pid) => *pid as u32,
        }
    }

    pub(super) fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        match self {
            Self::Command(child) => child.try_wait(),
            #[cfg(target_os = "macos")]
            Self::App(pid) => macos::wait(*pid, libc::WNOHANG),
        }
    }

    pub(crate) fn reap(mut self) {
        std::thread::spawn(move || match &mut self {
            Self::Command(child) => {
                let _ = child.wait();
            }
            #[cfg(target_os = "macos")]
            Self::App(pid) => {
                let _ = macos::wait(*pid, 0);
            }
        });
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use std::ffi::CString;
    use std::fs::File;
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::process::ExitStatusExt;
    use std::ptr;

    unsafe extern "C" {
        fn lf_spawn_service(
            pid: *mut libc::pid_t,
            argv: *const *const libc::c_char,
            envp: *const *const libc::c_char,
            cwd: *const libc::c_char,
            stdio: *const libc::c_int,
        ) -> libc::c_int;
    }

    fn pointers(strings: &[CString]) -> Vec<*const libc::c_char> {
        strings
            .iter()
            .map(|s| s.as_ptr())
            .chain([ptr::null()])
            .collect()
    }

    pub(super) fn spawn(
        command: &Command,
        stdout: &OwnedFd,
        stderr: &OwnedFd,
    ) -> io::Result<Option<Spawned>> {
        let args = std::iter::once(command.get_program())
            .chain(command.get_args())
            .map(|arg| CString::new(arg.as_bytes()))
            .collect::<Result<Vec<_>, _>>()?;
        let env = command
            .get_envs()
            .filter_map(|(key, value)| Some((key, value?)))
            .map(|(key, value)| {
                let mut pair = key.to_owned();
                pair.push("=");
                pair.push(value);
                CString::new(pair.as_bytes())
            })
            .collect::<Result<Vec<_>, _>>()?;
        let cwd = command
            .get_current_dir()
            .map(|dir| CString::new(dir.as_os_str().as_bytes()))
            .transpose()?;
        let stdin = File::open("/dev/null")?;
        let stdio = [stdin.as_raw_fd(), stdout.as_raw_fd(), stderr.as_raw_fd()];
        let mut pid = 0;
        // SAFETY: both pointer arrays are null terminated. The strings and
        // three owned descriptors stay live until posix_spawn returns.
        let error = unsafe {
            lf_spawn_service(
                &mut pid,
                pointers(&args).as_ptr(),
                pointers(&env).as_ptr(),
                cwd.as_ref().map_or(ptr::null(), |path| path.as_ptr()),
                stdio.as_ptr(),
            )
        };
        if error != 0 {
            return Err(io::Error::from_raw_os_error(error));
        }
        Ok((pid != 0).then_some(Spawned::App(pid)))
    }

    pub(super) fn wait(pid: libc::pid_t, flags: libc::c_int) -> io::Result<Option<ExitStatus>> {
        let mut status = 0;
        loop {
            // SAFETY: wait for this owned child only, with a live status buffer.
            match unsafe { libc::waitpid(pid, &mut status, flags) } {
                0 => return Ok(None),
                -1 => {
                    let error = io::Error::last_os_error();
                    if error.kind() != io::ErrorKind::Interrupted {
                        return Err(error);
                    }
                }
                _ => return Ok(Some(ExitStatus::from_raw(status))),
            }
        }
    }
}
