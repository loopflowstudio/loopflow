use anyhow::{Context, Result};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::{checked, detached, label};

#[derive(Debug)]
pub(super) struct SupervisorJob {
    name: String,
    directory: PathBuf,
    has_manager: bool,
    pub(super) pid: Option<libc::pid_t>,
    active: bool,
}

impl SupervisorJob {
    fn enabled_link(&self) -> PathBuf {
        self.directory.join("default.target.wants").join(&self.name)
    }

    fn parked_link(&self) -> PathBuf {
        self.directory.join(format!("{}.lf-fenced", self.name))
    }

    fn enabled(&self) -> bool {
        self.enabled_link().exists()
            && self
                .directory
                .join(&self.name)
                .canonicalize()
                .is_ok_and(|path| path != Path::new("/dev/null"))
    }

    pub(super) fn was_running(&self) -> bool {
        self.pid.is_some()
            || self.active
            || self.enabled()
            || self.parked_link().symlink_metadata().is_ok()
    }

    pub(super) fn stop(&self) -> Result<()> {
        if self.enabled() {
            // Move our enablement link out of systemd's wants directory. The
            // link itself records whose enablement to restore after a crash.
            // Disabled and masked units have no enablement to restore.
            let enabled = self.enabled_link();
            fs::rename(&enabled, self.parked_link())?;
            fs::File::open(&self.directory)?.sync_all()?;
            fs::File::open(
                enabled
                    .parent()
                    .expect("enablement link has a wants directory"),
            )?
            .sync_all()?;
        }
        if self.has_manager {
            checked(Command::new("systemctl").args(["--user", "daemon-reload"]))?;
            checked(Command::new("systemctl").args(["--user", "stop", "--no-block", &self.name]))?;
        }
        Ok(())
    }

    pub(super) fn wait_stopped(&self) -> Result<()> {
        if self.has_manager {
            // The pinned processes have exited. Wait for systemd to finish
            // the stop job too, including a start that raced the PID sample.
            checked(Command::new("systemctl").args(["--user", "stop", &self.name]))?;
        }
        Ok(())
    }

    fn restore(&self) -> Result<bool> {
        if self.parked_link().symlink_metadata().is_err() {
            return Ok(false);
        }
        if self.directory.join(&self.name).canonicalize()? == Path::new("/dev/null") {
            fs::remove_file(self.parked_link())?;
            return Ok(false);
        }
        fs::rename(self.parked_link(), self.enabled_link())?;
        Ok(true)
    }
}

pub(super) fn supervisor_jobs(home: &Path) -> Result<Vec<SupervisorJob>> {
    let directory = crate::installation::account_home()?.join(".config/systemd/user");
    let units = ["server", "machine"]
        .into_iter()
        .map(|namespace| format!("{}.service", label(home, namespace)))
        .filter(|name| directory.join(name).symlink_metadata().is_ok())
        .collect::<Vec<_>>();
    if units.is_empty() {
        return Ok(Vec::new());
    }
    let has_manager = user_manager()?;
    units
        .into_iter()
        .map(|name| {
            let mut job = SupervisorJob {
                name,
                directory: directory.clone(),
                has_manager,
                pid: None,
                active: false,
            };
            if has_manager {
                let output = Command::new("systemctl")
                    .args([
                        "--user",
                        "show",
                        "--property=MainPID,ActiveState",
                        &job.name,
                    ])
                    .env("LC_ALL", "C")
                    .output()
                    .context("inspect Loopflow systemd unit")?;
                anyhow::ensure!(
                    output.status.success(),
                    "Server supervisor: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                );
                for line in String::from_utf8_lossy(&output.stdout).lines() {
                    if let Some(pid) = line.strip_prefix("MainPID=") {
                        let pid: libc::pid_t = pid.parse()?;
                        job.pid = (pid > 0).then_some(pid);
                    }
                    if let Some(state) = line.strip_prefix("ActiveState=") {
                        job.active = matches!(state, "active" | "activating" | "reloading");
                    }
                }
            }
            Ok(job)
        })
        .collect()
}

/// Restore only enablement taken by promotion, never a person's disabled unit.
pub(super) fn restore_enablement(home: &Path, start: bool) -> Result<bool> {
    let mut started = false;
    for job in supervisor_jobs(home)? {
        if job.restore()? && job.has_manager {
            checked(Command::new("systemctl").args(["--user", "daemon-reload"]))?;
            if start {
                checked(Command::new("systemctl").args(["--user", "start", &job.name]))?;
                started = true;
            }
        }
    }
    Ok(started)
}

pub(super) fn user_manager() -> Result<bool> {
    let result = Command::new("systemctl")
        .args(["--user", "show", "--property=Version", "--value"])
        .env("LC_ALL", "C")
        .output();
    let output = match result {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        result => result.context("probe systemd user manager")?,
    };
    if output.status.success() {
        return Ok(true);
    }
    let error = String::from_utf8_lossy(&output.stderr);
    if error.contains("Failed to connect to")
        && [
            "No medium found",
            "No such file or directory",
            "Connection refused",
            "Host is down",
            "not set",
            "not defined",
        ]
        .iter()
        .any(|reason| error.contains(reason))
    {
        return Ok(false);
    }
    anyhow::bail!("systemd user manager: {}", error.trim())
}

pub(super) fn register_default(home: &Path, executable: &Path, replace: bool) -> Result<()> {
    let directory = crate::installation::account_home()?.join(".config/systemd/user");
    let unit = format!("{}.service", label(home, "server"));
    let legacy = format!("{}.service", label(home, "machine"));
    if !user_manager()? {
        // Our units install into default.target.wants. A missing bus cannot
        // answer is-enabled, but its enablement and mask are still on disk.
        for name in [&unit, &legacy] {
            let path = directory.join(name);
            if path.symlink_metadata().is_ok() {
                anyhow::ensure!(
                    directory.join("default.target.wants").join(name).exists()
                        && path.canonicalize()? != Path::new("/dev/null"),
                    "Loopflow server is disabled; enable {name} with systemctl --user"
                );
            }
        }
        return detached::start(home, executable, replace);
    }
    fs::create_dir_all(&directory)?;
    // An existing disabled or masked unit is a person's choice, not first use.
    for name in [&unit, &legacy] {
        if directory.join(name).symlink_metadata().is_ok() {
            let enabled = Command::new("systemctl")
                .args(["--user", "is-enabled", name])
                .output()?;
            anyhow::ensure!(
                enabled.status.success(),
                "Loopflow server is disabled; enable {name} with systemctl --user"
            );
        }
    }
    if directory.join(&legacy).exists() {
        checked(Command::new("systemctl").args(["--user", "disable", "--now", &legacy]))?;
        fs::remove_file(directory.join(&legacy))?;
    }
    let quote = |value: &str| {
        format!(
            "\"{}\"",
            value
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('\n', "\\n")
                .replace('\r', "\\r")
                .replace('%', "%%")
        )
    };
    let executable_argument = quote(&executable.display().to_string().replace('$', "$$"));
    let home_environment = quote(&format!("LF_HOME={}", home.display()));
    let binary_environment = quote(&format!("LF_BIN={}", executable.display()));
    fs::write(
        directory.join(&unit),
        format!(
            "[Unit]\nDescription=Loopflow server\n[Service]\nExecStart={executable_argument} server run\nEnvironment={home_environment}\nEnvironment={binary_environment}\nRestart=on-failure\nKillMode=process\n[Install]\nWantedBy=default.target\n"
        ),
    )?;
    checked(Command::new("systemctl").args(["--user", "daemon-reload"]))?;
    checked(Command::new("systemctl").args(["--user", "enable", "--now", &unit]))?;
    if replace {
        checked(Command::new("systemctl").args(["--user", "restart", &unit]))?;
    }
    Ok(())
}

/// Retire any legacy custom-home systemd unit left by an older `lf`.
pub(super) fn retire_legacy_custom_home(home: &Path) -> Result<()> {
    let Ok(account_home) = crate::installation::account_home() else {
        return Ok(());
    };
    let directory = account_home.join(".config/systemd/user");
    let units = [
        format!("{}.service", label(home, "server")),
        format!("{}.service", label(home, "machine")),
    ];
    let present: Vec<&String> = units
        .iter()
        .filter(|name| directory.join(name).symlink_metadata().is_ok())
        .collect();
    if present.is_empty() {
        return Ok(());
    }
    let has_manager = user_manager().unwrap_or(false);
    for name in present {
        if has_manager {
            let _ = Command::new("systemctl")
                .args(["--user", "disable", "--now", name])
                .output();
        }
        let _ = fs::remove_file(directory.join(name));
        let _ = fs::remove_file(directory.join(format!("{name}.lf-fenced")));
    }
    if has_manager {
        let _ = Command::new("systemctl")
            .args(["--user", "daemon-reload"])
            .output();
    }
    Ok(())
}

pub(super) fn retire_self_if_registered() {
    if std::env::var_os("INVOCATION_ID").is_none() {
        return;
    }
    let home = crate::store::lf_home_dir();
    let _ = retire_legacy_custom_home(&home);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn fencing_preserves_the_difference_between_parked_disabled_and_masked_units() {
        let temp = tempfile::tempdir().unwrap();
        let job = SupervisorJob {
            name: "loopflow.test.service".into(),
            directory: temp.path().into(),
            has_manager: false,
            pid: None,
            active: false,
        };
        let unit = job.directory.join(&job.name);
        let enabled = job.enabled_link();
        fs::create_dir(enabled.parent().unwrap()).unwrap();
        fs::File::create(&unit).unwrap();
        assert!(!job.was_running());
        job.stop().unwrap();
        assert!(
            !job.restore().unwrap(),
            "the disabled unit was not ours to enable"
        );

        symlink(&unit, &enabled).unwrap();
        assert!(job.was_running());
        job.stop().unwrap();
        assert!(!enabled.exists());
        assert!(job.restore().unwrap());
        assert_eq!(fs::read_link(&enabled).unwrap(), unit);

        job.stop().unwrap();
        fs::remove_file(&unit).unwrap();
        symlink("/dev/null", &unit).unwrap();
        assert!(!job.restore().unwrap());
        assert!(!enabled.exists(), "the masked unit must remain masked");
    }
}
