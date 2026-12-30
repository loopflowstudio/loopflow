//! The selected lf entry owns service setup. Only the default Machine (`~/.lf`)
//! is registered with launchd or systemd; custom `LF_HOME` servers run as
//! detached processes and exit when idle or when their home is removed.
use crate::machine::client::{status_at, Status};
use crate::machine::wire::WorkReadinessState;
use anyhow::{Context, Result};
use fs2::FileExt;
use sha2::{Digest, Sha256};
use std::fs;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

mod detached;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux::SupervisorJob;

const HOLD: &str = "verification-hold";
pub const HELD: &str =
    "This Machine is held for store verification. Run `lf server resume` to start it.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartMode {
    Normal,
    Held,
}

/// Presence alone holds the Machine, even if the timestamp is unreadable.
pub fn start_mode(home: &Path) -> Result<StartMode> {
    match fs::symlink_metadata(home.join(HOLD)) {
        Ok(_) => Ok(StartMode::Held),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(StartMode::Normal),
        Err(error) => Err(error).context("check Machine verification hold"),
    }
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct Hold {
    held_at: String,
}

pub fn held_since(home: &Path) -> Result<Option<String>> {
    if start_mode(home)? == StartMode::Normal {
        return Ok(None);
    }
    let hold: Hold = serde_json::from_slice(&fs::read(home.join(HOLD))?)?;
    Ok(Some(hold.held_at))
}

/// Change mode with registration and direct starts excluded. A server can
/// own admission before its socket is listening, or while draining after unlink.
pub fn set_start_mode(mode: StartMode) -> Result<()> {
    delegate_selected()?;
    let home = crate::store::lf_home_dir();
    fs::create_dir_all(&home)?;
    let mut fence = EpochFence::lock(&home)?;
    let start = match (start_mode(&home)?, mode) {
        (StartMode::Held, StartMode::Held) => return Ok(()),
        (StartMode::Normal, StartMode::Held) => {
            let running = fence.was_running()?;
            fence.hold()?;
            running
        }
        (StartMode::Held, StartMode::Normal) => {
            fence.stop_server()?;
            fs::remove_file(home.join(HOLD))?;
            super::sync_directory(&home)?;
            true
        }
        (StartMode::Normal, StartMode::Normal) => true,
    };
    if start {
        drop(fence.admission.take());
        start_locked(&fence.home, &fence.socket, false)?;
    }
    Ok(())
}

pub fn ensure() -> Result<Status> {
    start(false)
}

pub fn restart() -> Result<Status> {
    start(true)
}

fn start(restart: bool) -> Result<Status> {
    let home = crate::store::lf_home_dir();
    fs::create_dir_all(&home).with_context(|| format!("create Machine home {}", home.display()))?;
    let home = home.canonicalize()?;
    let socket = crate::machine::socket_path_at(&home)?;
    let _lock = install_lock(&socket)?;
    start_locked(&home, &socket, restart)
}

fn start_locked(home: &Path, socket: &Path, restart: bool) -> Result<Status> {
    let selected = super::file_sha256(&std::env::current_exe()?)?;
    super::authorize_server_start(&selected)?;
    let probe = || status_at(socket);
    let before = if restart {
        probe()
    } else {
        let status = confirm_stall(&selected, probe)?;
        if readiness(&status, &selected, Target::Selected(None)).is_ok() {
            return Ok(status);
        }
        status
    };
    let executable = crate::os_process::resolve_lf_binary()?;
    register(home, &executable, restart || before.listening)?;
    wait_until_ready(
        socket,
        &selected,
        Target::Selected(before.instance.as_deref()),
    )
}

// Each probe waits a full window, even when joining a wedged check.
fn confirm_stall(selected: &str, mut probe: impl FnMut() -> Status) -> Result<Status> {
    let mut previous = None;
    for attempt in 0..3 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(250));
        }
        let status = probe();
        if !status.listening || status.executable_sha256.as_deref() != Some(selected) {
            return Ok(status);
        }
        match status.work.state {
            WorkReadinessState::Ready | WorkReadinessState::Unknown => return Ok(status),
            WorkReadinessState::Unavailable => {
                let detail = status
                    .work
                    .error
                    .as_deref()
                    .unwrap_or("Work is unavailable");
                anyhow::bail!("{detail}")
            }
            WorkReadinessState::Stalled => {
                anyhow::ensure!(status.instance.is_some(), "stalled server has no instance");
                if status.instance == previous {
                    return Ok(status);
                }
                previous = status.instance;
            }
        }
    }
    anyhow::bail!("Loopflow server instance changed repeatedly while confirming stalled Work")
}

#[derive(Clone, Copy)]
enum Target<'a> {
    Selected(Option<&'a str>),
    Prior,
}

fn readiness<'a>(status: &'a Status, sha256: &str, target: Target<'_>) -> Result<(), &'a str> {
    if !status.listening {
        return Err("server is not listening");
    }
    if status.executable_sha256.as_deref() != Some(sha256) {
        return Err("another executable still answers");
    }
    // A verified rollback can predate both our protocol and the Work probe.
    if let Target::Selected(prior_instance) = target {
        if prior_instance.is_some() && status.instance.as_deref() == prior_instance {
            return Err("previous server instance still answers");
        }
        if !status.ready || status.work.state != WorkReadinessState::Ready {
            return Err(status.error.as_deref().unwrap_or("server is not ready"));
        }
    } else if matches!(
        status.work.state,
        WorkReadinessState::Stalled | WorkReadinessState::Unavailable
    ) {
        return Err(status.work.error.as_deref().unwrap_or("Work is not ready"));
    }
    Ok(())
}

fn wait_until_ready(socket: &Path, sha256: &str, target: Target<'_>) -> Result<Status> {
    // The server does not listen until its login-shell probe finishes.
    let startup = crate::os_process::SHELL_DEADLINE + Duration::from_secs(10);
    let deadline = Instant::now() + startup;
    loop {
        let status = status_at(socket);
        let Err(reason) = readiness(&status, sha256, target) else {
            return Ok(status);
        };
        if Instant::now() >= deadline {
            let message = format!(
                "Loopflow server did not start within {}s",
                startup.as_secs()
            );
            // A socket that never listened has no reason beyond the wait.
            if status.listening {
                anyhow::bail!("{message}: {reason}");
            }
            anyhow::bail!("{message}");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn open_lock(path: &Path) -> io::Result<fs::File> {
    fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(path)
}

fn install_lock(socket: &Path) -> Result<fs::File> {
    let lock = open_lock(&socket.with_extension("install-lock"))?;
    lock.lock_exclusive()?;
    Ok(lock)
}

/// The released flock still gates admission. A separate kernel owner lock
/// makes the serving PID discoverable even after the socket is gone. macOS
/// does not allow both kinds of lock on the same inode.
#[derive(Debug)]
pub struct Admission {
    _owner: fs::File,
    _admission: fs::File,
}

pub fn admit(socket: &Path) -> Result<Admission> {
    let admission = open_lock(&socket.with_extension("lock"))?;
    admission
        .try_lock_exclusive()
        .context("Loopflow server is already running")?;
    let owner = open_lock(&socket.with_extension("owner-lock"))?;
    owner_lock(&owner, libc::F_SETLK).context("record the Machine server lock owner")?;
    Ok(Admission {
        _owner: owner,
        _admission: admission,
    })
}

fn owner_lock(lock: &fs::File, operation: libc::c_int) -> io::Result<Option<libc::pid_t>> {
    let mut record = libc::flock {
        l_type: libc::F_WRLCK as _,
        l_whence: libc::SEEK_SET as _,
        l_start: 0,
        l_len: 1,
        l_pid: 0,
    };
    // SAFETY: the fd is live and both commands take an initialized flock.
    if unsafe { libc::fcntl(lock.as_raw_fd(), operation, &mut record) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((record.l_pid > 0).then_some(record.l_pid))
}

fn serving_process(socket: &Path) -> Result<Option<detached::ServerProcess>> {
    let owner = open_lock(&socket.with_extension("owner-lock"))?;
    if let Some(pid) = owner_lock(&owner, libc::F_GETLK)? {
        let process = detached::ServerProcess::server(pid)?;
        if owner_lock(&owner, libc::F_GETLK)? == Some(pid) {
            return Ok(process);
        }
    }
    detached::ServerProcess::listening(socket)
}

/// Serializes service registration while recording and applying a promotion's
/// fence. Keep this through selection commit so neither a registrar nor direct
/// server startup can admit the prior executable against the advanced store.
#[derive(Debug)]
pub struct EpochFence {
    home: PathBuf,
    socket: PathBuf,
    #[cfg(target_os = "macos")]
    default_machine: bool,
    prior_server: Option<detached::ServerProcess>,
    admission: Option<fs::File>,
    _install: fs::File,
}

impl EpochFence {
    pub fn lock(home: &Path) -> Result<Self> {
        let home = home.canonicalize()?;
        let socket = crate::machine::socket_path_at(&home)?;
        let install = install_lock(&socket)?;
        let prior_server = serving_process(&socket)?;
        #[cfg(target_os = "macos")]
        let default_machine = crate::store::same_database_file(
            &home.join("loopflow.db"),
            &crate::store::production_database_path(),
        )?;
        Ok(Self {
            home,
            socket,
            #[cfg(target_os = "macos")]
            default_machine,
            prior_server,
            admission: None,
            _install: install,
        })
    }

    pub fn was_running(&self) -> Result<bool> {
        Ok(self.prior_server.is_some() || !self.running_supervisors()?.is_empty())
    }

    /// Drain an existing normal server, then keep every subsequent start held.
    /// A promotion keeps this fence until the candidate owns the store.
    pub fn hold(&mut self) -> Result<()> {
        self.stop_server()?;
        if start_mode(&self.home)? == StartMode::Held {
            return Ok(());
        }
        let held_at = time::OffsetDateTime::now_utc()
            .format(&time::format_description::well_known::Rfc3339)?;
        let mut bytes = serde_json::to_vec(&Hold { held_at })?;
        bytes.push(b'\n');
        crate::config::files::atomic_write(&self.home.join(HOLD), &bytes)
    }

    /// Stop supervised and detached servers, then hold admission until selection commits.
    pub fn stop_server(&mut self) -> Result<()> {
        if self.admission.is_some() {
            return Ok(());
        }
        let admission = open_lock(&self.socket.with_extension("lock"))?;
        let mut processes: Vec<_> = self.prior_server.take().into_iter().collect();
        processes.extend(serving_process(&self.socket)?);
        let jobs = self.running_supervisors()?;
        for job in &jobs {
            if let Some(pid) = job.pid {
                if !processes.iter().any(|process| process.pid() == pid) {
                    processes.extend(detached::ServerProcess::server(pid)?);
                }
            }
        }
        for job in &jobs {
            job.stop()?;
        }
        for process in processes {
            process.retire()?;
        }
        #[cfg(target_os = "linux")]
        for job in &jobs {
            job.wait_stopped()?;
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match admission.try_lock_exclusive() {
                Ok(()) => break,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(error.into()),
            }
            if let Some(server) = serving_process(&self.socket)? {
                server.retire()?;
            }
            anyhow::ensure!(
                Instant::now() < deadline,
                "previous Loopflow server did not release the Machine lock"
            );
            std::thread::sleep(Duration::from_millis(25));
        }
        match fs::remove_file(&self.socket) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        self.admission = Some(admission);
        Ok(())
    }

    /// Call only after clearing the receipt and proving its store did not advance.
    pub fn resume_prior(mut self, prior: &super::ArtifactIdentity) -> Result<()> {
        prior.verify()?;
        drop(self.admission.take());
        #[cfg(target_os = "linux")]
        if linux::restore_enablement(&self.home, true)? {
            wait_until_ready(&self.socket, &prior.sha256, Target::Prior)?;
            return Ok(());
        }
        let before = status_at(&self.socket);
        if readiness(&before, &prior.sha256, Target::Prior).is_ok() {
            return Ok(());
        }
        // A released macOS installer cannot restore an unloaded but still
        // approved SMAppService. Resume the verified prior executable directly.
        detached::start(&self.home, &prior.path, false)?;
        wait_until_ready(&self.socket, &prior.sha256, Target::Prior)?;
        Ok(())
    }

    fn running_supervisors(&self) -> Result<Vec<SupervisorJob>> {
        #[cfg(target_os = "macos")]
        return running_supervisors(&self.home, self.default_machine);
        #[cfg(target_os = "linux")]
        Ok(linux::supervisor_jobs(&self.home)?
            .into_iter()
            .filter(SupervisorJob::was_running)
            .collect())
    }
}

fn label(home: &Path, namespace: &str) -> String {
    let digest = hex::encode(Sha256::digest(home.as_os_str().as_encoded_bytes()));
    format!("com.loopflow.{namespace}.{}", &digest[..16])
}

#[cfg(any(target_os = "macos", test))]
fn is_legacy_custom_label(name: &str) -> bool {
    ["com.loopflow.server.", "com.loopflow.machine."]
        .iter()
        .any(|prefix| {
            name.strip_prefix(prefix).is_some_and(|suffix| {
                suffix.len() == 16 && suffix.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
        })
}

fn register(home: &Path, executable: &Path, replace: bool) -> Result<()> {
    if crate::store::custom_home_selected() {
        retire_legacy_custom_home(home)?;
        return detached::start(home, executable, replace);
    }
    #[cfg(target_os = "macos")]
    return register_bundled();
    #[cfg(target_os = "linux")]
    {
        linux::restore_enablement(home, false)?;
        linux::register_default(home, executable, replace)
    }
}

#[cfg(target_os = "macos")]
struct SupervisorJob {
    target: String,
    pid: Option<libc::pid_t>,
}

#[cfg(target_os = "macos")]
impl SupervisorJob {
    fn stop(&self) -> Result<()> {
        let output = Command::new("/bin/launchctl")
            .args(["bootout", &self.target])
            .output()
            .context("boot out Loopflow server launch agent")?;
        if !output.status.success() && launchd_job(self.target.clone())?.is_some() {
            anyhow::bail!(
                "Server supervisor: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
fn launchd_job(target: String) -> Result<Option<SupervisorJob>> {
    let output = Command::new("/bin/launchctl")
        .args(["print", &target])
        .output()
        .context("inspect Loopflow server launch agent")?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        if error.contains("Could not find service") || error.contains("Could not find domain") {
            return Ok(None);
        }
        anyhow::bail!("Server supervisor: {}", error.trim());
    }
    let pid = String::from_utf8_lossy(&output.stdout)
        .lines()
        .find_map(|line| line.trim().strip_prefix("pid = "))
        .map(str::parse)
        .transpose()?;
    Ok(Some(SupervisorJob { target, pid }))
}

#[cfg(target_os = "macos")]
fn running_supervisors(home: &Path, default_machine: bool) -> Result<Vec<SupervisorJob>> {
    // SAFETY: geteuid has no preconditions.
    let domain = format!("gui/{}", unsafe { libc::geteuid() });
    let mut jobs = Vec::new();
    for namespace in ["server", "machine"] {
        let custom = format!("{domain}/{}", label(home, namespace));
        jobs.extend(launchd_job(custom)?);
        if default_machine {
            jobs.extend(launchd_job(format!("{domain}/com.loopflow.{namespace}"))?);
        }
    }
    Ok(jobs)
}

/// Boot out any legacy hashed launchd job left for `home` by an earlier `lf`
/// and remove its stale plist files.
#[cfg(target_os = "macos")]
fn retire_legacy_custom_home(home: &Path) -> Result<()> {
    // SAFETY: geteuid has no preconditions.
    let domain = format!("gui/{}", unsafe { libc::geteuid() });
    for namespace in ["server", "machine"] {
        let target = format!("{domain}/{}", label(home, namespace));
        if let Some(job) = launchd_job(target)? {
            job.stop()?;
        }
    }
    for plist in ["server.plist", "machine-service.plist"] {
        let path = home.join(plist);
        if path.exists() {
            let _ = fs::remove_file(path);
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn retire_legacy_custom_home(home: &Path) -> Result<()> {
    linux::retire_legacy_custom_home(home)
}

/// When a server supervised under a legacy custom-home job discovers its home
/// directory has been removed, boot out its own label so the OS stops
/// crash-looping it. Never touches the default `com.loopflow.server` job.
#[cfg(target_os = "macos")]
pub fn retire_self_if_registered() {
    let Ok(name) = std::env::var("XPC_SERVICE_NAME") else {
        return;
    };
    if !is_legacy_custom_label(&name) {
        return;
    }
    // SAFETY: geteuid has no preconditions.
    let target = format!("gui/{}/{name}", unsafe { libc::geteuid() });
    let _ = Command::new("/bin/launchctl")
        .args(["bootout", &target])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

#[cfg(target_os = "linux")]
pub fn retire_self_if_registered() {
    linux::retire_self_if_registered();
}

#[cfg(target_os = "macos")]
fn register_bundled() -> Result<()> {
    // A booted-out job can still report Enabled. Re-register the approved job
    // whenever ensure finds that the selected server is not ready.
    use std::ffi::CStr;
    unsafe extern "C" {
        fn lf_server_register(
            plist_name: *const std::ffi::c_char,
            legacy_plist: *const std::ffi::c_char,
            replace: bool,
            error: *mut std::ffi::c_char,
            capacity: usize,
        ) -> i32;
    }
    let mut error = [0 as std::ffi::c_char; 1024];
    // SAFETY: the native function writes at most capacity bytes and NUL terminates.
    let result = unsafe {
        lf_server_register(
            c"com.loopflow.server.plist".as_ptr(),
            c"com.loopflow.machine.plist".as_ptr(),
            true,
            error.as_mut_ptr(),
            error.len(),
        )
    };
    // SAFETY: the buffer is initialized to NUL and the native function preserves termination.
    let message = unsafe { CStr::from_ptr(error.as_ptr()) }.to_string_lossy();
    anyhow::ensure!(result == 0, "{message}");
    Ok(())
}

#[cfg(target_os = "linux")]
fn checked(command: &mut Command) -> Result<()> {
    let output = command.output().context("start Server supervisor")?;
    anyhow::ensure!(
        output.status.success(),
        "Server supervisor: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

/// Default-Machine server registration always belongs to the promoted CLI.
/// An explicit experimental Machine keeps its selected source executable.
pub fn delegate_selected() -> Result<()> {
    use std::os::unix::process::CommandExt;
    if crate::store::custom_home_selected() {
        return Ok(());
    }
    let selected = crate::installation::installed_cli().context(
        "Loopflow server needs an installed lf; source experiments select an explicit LF_HOME",
    )?;
    if selected == fs::canonicalize(std::env::current_exe()?)? {
        return Ok(());
    }
    Err(Command::new(selected)
        .args(std::env::args_os().skip(1))
        .exec())
    .context("start the selected installation's Loopflow server")
}

pub(crate) fn readiness_command() -> Result<std::process::Command> {
    let mut command = std::process::Command::new(crate::os_process::resolve_lf_binary()?);
    command
        .args(["install", "server"])
        .stdin(std::process::Stdio::null());
    Ok(command)
}

#[cfg(test)]
mod tests {
    use super::{is_legacy_custom_label, label, open_lock, EpochFence, Status};
    use fs2::FileExt;
    use std::io::ErrorKind;
    use std::path::Path;

    use super::{Target::*, WorkReadinessState::*};

    fn healthy() -> Status {
        Status {
            socket: "machine.sock".into(),
            ready: true,
            listening: true,
            work: crate::machine::wire::WorkReadiness {
                state: Ready,
                error: None,
            },
            instance: Some("old".into()),
            revision: None,
            executable_sha256: Some("selected".into()),
            clients: vec![],
            error: None,
        }
    }

    #[test]
    fn restart_waits_for_a_new_instance_of_the_selected_build() {
        let status = healthy();
        assert_eq!(
            super::readiness(&status, "selected", Selected(None)),
            Ok(())
        );
        assert_eq!(
            super::readiness(&status, "selected", Selected(Some("old"))),
            Err("previous server instance still answers")
        );
        assert_eq!(
            super::readiness(&status, "other", Selected(Some("earlier"))),
            Err("another executable still answers")
        );
        assert_eq!(
            super::readiness(&status, "selected", Selected(Some("earlier"))),
            Ok(())
        );
    }

    #[test]
    fn only_rollback_accepts_a_verified_older_responder() {
        let mut status = healthy();
        status.work.state = Unknown;
        assert!(super::readiness(&status, "selected", Selected(None)).is_err());
        status.ready = false;
        status.error = Some("incompatible protocol".into());
        assert!(super::readiness(&status, "selected", Prior).is_ok());
        assert!(super::readiness(&status, "other", Prior).is_err());
        for state in [Stalled, Unavailable] {
            status.work.state = state;
            assert!(super::readiness(&status, "selected", Prior).is_err());
        }
    }

    #[test]
    fn recovery_requires_consecutive_timeouts_on_one_instance() {
        let check = |answers: &[(&str, super::WorkReadinessState)]| {
            let mut answers = answers.iter();
            super::confirm_stall("selected", || {
                let &(instance, state) = answers.next().unwrap();
                let mut status = healthy();
                status.instance = Some(instance.into());
                status.ready = state == Ready;
                status.work.state = state;
                status.work.error = (state == Unavailable).then(|| "reader floor".into());
                status
            })
        };
        assert!(check(&[("a", Stalled), ("a", Ready)]).unwrap().ready);
        assert_eq!(
            check(&[("a", Stalled), ("b", Stalled), ("b", Stalled)])
                .unwrap()
                .instance
                .as_deref(),
            Some("b")
        );
        assert!(check(&[("a", Stalled), ("b", Stalled), ("c", Stalled)]).is_err());
        assert_eq!(
            check(&[("a", Stalled), ("a", Unavailable)])
                .unwrap_err()
                .to_string(),
            "reader floor"
        );
    }

    #[test]
    fn legacy_custom_label_matches_only_hashed_labels() {
        let server = label(Path::new("/tmp/custom-home"), "server");
        let machine = label(Path::new("/tmp/custom-home"), "machine");
        assert!(is_legacy_custom_label(&server));
        assert!(is_legacy_custom_label(&machine));
        assert!(!is_legacy_custom_label("com.loopflow.server"));
        assert!(!is_legacy_custom_label("com.loopflow.machine"));
        assert!(!is_legacy_custom_label(
            "com.loopflow.server-proof.3faef379736c4f0b9c9d5cb626fa8810"
        ));
        assert!(!is_legacy_custom_label("com.loopflow.server.short"));
        assert!(!is_legacy_custom_label(
            "com.loopflow.server.zzzzzzzzzzzzzzzz"
        ));
    }

    #[test]
    fn epoch_fence_holds_registration_and_admission_until_released() {
        let home = tempfile::tempdir().unwrap();
        let mut fence = EpochFence::lock(home.path()).unwrap();
        assert!(!fence.was_running().unwrap());
        let install = open_lock(&fence.socket.with_extension("install-lock")).unwrap();
        let admission = open_lock(&fence.socket.with_extension("lock")).unwrap();
        assert_eq!(
            install.try_lock_exclusive().unwrap_err().kind(),
            ErrorKind::WouldBlock
        );
        admission.try_lock_exclusive().unwrap();
        FileExt::unlock(&admission).unwrap();
        drop(std::os::unix::net::UnixListener::bind(&fence.socket).unwrap());
        fence.stop_server().unwrap();
        assert!(!fence.socket.exists());
        assert_eq!(
            admission.try_lock_exclusive().unwrap_err().kind(),
            ErrorKind::WouldBlock
        );
        drop(fence);
        install.try_lock_exclusive().unwrap();
        admission.try_lock_exclusive().unwrap();
    }
}
