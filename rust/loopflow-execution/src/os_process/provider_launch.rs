use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::File;
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

pub(crate) fn current_environment() -> impl Iterator<Item = (String, String)> {
    std::env::vars_os()
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
}

/// A command ready to run, including its entire environment.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderLaunch {
    pub argv: Vec<String>,
    pub cwd: PathBuf,
    #[serde(with = "environment_pairs")]
    pub env: BTreeMap<String, String>,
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
    pub(crate) fn args(&mut self, args: impl IntoIterator<Item = impl Into<String>>) -> &mut Self {
        self.argv.extend(args.into_iter().map(Into::into));
        self
    }

    pub(crate) fn env(&mut self, name: &str, value: impl AsRef<OsStr>) -> &mut Self {
        self.env
            .insert(name.into(), value.as_ref().to_string_lossy().into_owned());
        self
    }

    pub(crate) fn executable(&self) -> Option<PathBuf> {
        let path = self
            .env
            .get("PATH")
            .map(std::ffi::OsString::from)
            .or_else(|| std::env::var_os("PATH"))?;
        super::which_in(Path::new(self.argv.first()?), &path)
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
            command.stderr(open_diagnostics(&path)?);
        }
        if let Some(path) = self.lifeline {
            let writer = super::open_agent_process_lifeline(&path)?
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

pub(crate) fn open_diagnostics(path: &Path) -> Result<File> {
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true).read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(path)
        .with_context(|| format!("open provider diagnostics {}", path.display()))
}

// Holders already running before an upgrade expect name/value pairs.
mod environment_pairs {
    use std::collections::BTreeMap;

    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(
        env: &BTreeMap<String, String>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(env)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<BTreeMap<String, String>, D::Error> {
        Ok(Vec::<(String, String)>::deserialize(deserializer)?
            .into_iter()
            .collect())
    }
}
