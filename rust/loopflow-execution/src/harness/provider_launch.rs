use anyhow::{Context, Result};
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

use super::Launch;
use crate::steer::ClaimedSteers;

/// The caller's launch location and environment, alongside Machine-owned state.
pub struct LaunchContext {
    pub env: BTreeMap<OsString, OsString>,
    pub cwd: PathBuf,
    pub home: PathBuf,
    pub steers: Option<ClaimedSteers>,
}

impl LaunchContext {
    pub fn current(launch: &Launch<'_>) -> Result<Self> {
        Ok(Self {
            env: std::env::vars_os().collect(),
            cwd: launch
                .config
                .cwd
                .clone()
                .map(Ok)
                .unwrap_or_else(std::env::current_dir)?,
            home: crate::store::lf_home_dir(),
            steers: launch
                .config
                .env
                .get(crate::steer::WAKE_STEERS_ENV)
                .map(|encoded| serde_json::from_str(encoded))
                .transpose()?,
        })
    }
}

impl std::fmt::Debug for LaunchContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LaunchContext")
            .field("cwd", &self.cwd)
            .field("home", &self.home)
            .finish_non_exhaustive()
    }
}

/// An interactive provider ready to run, including its entire environment.
pub struct ProviderLaunch {
    pub argv: Vec<OsString>,
    pub cwd: PathBuf,
    pub env: BTreeMap<OsString, OsString>,
    pub stdin: Option<PathBuf>,
    pub stderr: Option<PathBuf>,
    pub lifeline: Option<PathBuf>,
}

impl std::fmt::Debug for ProviderLaunch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProviderLaunch")
            .field("program", &self.argv.first())
            .field("cwd", &self.cwd)
            .finish_non_exhaustive()
    }
}

impl ProviderLaunch {
    pub(super) fn new(launch: &Launch<'_>, context: &LaunchContext) -> Self {
        let cwd = context.cwd.clone();
        super::common::prepare_scratch(&cwd);
        let mut env = context.env.clone();
        for name in crate::agent::caller_session_env().chain(["LOOPFLOW_DIRECTIVE_FILE"]) {
            env.remove(OsStr::new(name));
        }
        env.insert("PWD".into(), cwd.as_os_str().into());
        env.extend(
            launch
                .config
                .env
                .iter()
                .map(|(key, value)| (key.into(), value.into())),
        );
        crate::provider_auth::configure_provider_env(
            launch.harness.kind(),
            &launch.recording.store,
            &mut env,
        );
        env.remove(OsStr::new(crate::context_block::CONTEXT_DELIVERY_ENV));
        env.remove(OsStr::new(crate::steer::WAKE_STEERS_ENV));
        Self {
            argv: vec![launch.harness.kind().as_str().into()],
            cwd,
            env,
            stdin: None,
            stderr: None,
            lifeline: None,
        }
    }

    pub(super) fn args(
        &mut self,
        args: impl IntoIterator<Item = impl Into<OsString>>,
    ) -> &mut Self {
        self.argv.extend(args.into_iter().map(Into::into));
        self
    }

    pub(super) fn env(&mut self, name: &str, value: impl Into<OsString>) -> &mut Self {
        self.env.insert(name.into(), value.into());
        self
    }

    pub fn into_command(self) -> Result<Command> {
        let mut argv = self.argv.into_iter();
        let program = argv.next().context("provider launch has no program")?;
        let mut command = Command::new(program);
        command
            .args(argv)
            .current_dir(self.cwd)
            .env_clear()
            .envs(self.env);
        if let Some(path) = self.stdin {
            command.stdin(
                File::open(&path)
                    .with_context(|| format!("open provider input {}", path.display()))?,
            );
        }
        if let Some(path) = self.stderr {
            command.stderr(super::common::open_diagnostics(&path)?);
        }
        if let Some(path) = self.lifeline {
            let writer = crate::os_process::open_agent_process_lifeline(&path)?
                .with_context(|| format!("provider lifeline {} disappeared", path.display()))?;
            // SAFETY: the closure owns the fd. Only the child clears CLOEXEC,
            // so an unrelated spawn cannot inherit the provider's writer.
            unsafe {
                command.pre_exec(move || {
                    if libc::fcntl(writer.as_raw_fd(), libc::F_SETFD, 0) == -1 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }
        Ok(command)
    }
}
