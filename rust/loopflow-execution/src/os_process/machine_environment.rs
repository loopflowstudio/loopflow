use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{ensure, Context, Result};

use super::{collect_output, current_environment, tool_path};

pub(crate) const SHELL_DEADLINE: Duration = Duration::from_secs(15);
const SHELL_OUTPUT_LIMIT: u64 = 4 * 1024 * 1024;

/// The Machine's terminal environment, sampled once before serving opens.
#[derive(Default)]
pub struct MachineEnvironment(BTreeMap<String, String>);

impl std::fmt::Debug for MachineEnvironment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MachineEnvironment").finish_non_exhaustive()
    }
}

impl MachineEnvironment {
    pub fn snapshot() -> Self {
        let inherited: BTreeMap<_, _> = current_environment().collect();
        let snapshot = dirs::home_dir().and_then(|home| {
            let shell = login_shell(&inherited, &home)?;
            match read_login_environment(&shell, &home, SHELL_DEADLINE) {
                Ok(mut env) => {
                    env.entry("SHELL".into())
                        .or_insert_with(|| shell.to_string_lossy().into_owned());
                    let path = env
                        .get("PATH")
                        .filter(|path| !path.is_empty())
                        .or_else(|| inherited.get("PATH"))
                        .map_or("/usr/bin:/bin", String::as_str);
                    env.insert("PATH".into(), tool_path(path, &home));
                    Some(env)
                }
                Err(error) => {
                    // Probe failures contain no shell output or environment values.
                    tracing::warn!(%error, "Using inherited environment for held terminals");
                    None
                }
            }
        });
        let mut env = snapshot.unwrap_or(inherited);
        env.retain(|name, _| !name.starts_with("LF_") && name != "TERM" && name != "COLORTERM");
        Self(env)
    }

    pub(crate) fn to_variables(&self) -> BTreeMap<String, String> {
        self.0.clone()
    }
}

fn login_shell(inherited: &BTreeMap<String, String>, home: &Path) -> Option<PathBuf> {
    if let Some(shell) = inherited.get("SHELL").filter(|shell| !shell.is_empty()) {
        return Path::new(shell).is_absolute().then(|| shell.into());
    }
    // A disposable HOME without an explicit shell must not load the OS
    // account's shell profiles. Supervisors may omit SHELL on the real home.
    if crate::installation::account_home().ok()?.as_path() != home {
        return None;
    }
    crate::installation::account_shell().ok()
}

fn read_login_environment(
    shell: &Path,
    home: &Path,
    deadline: Duration,
) -> Result<BTreeMap<String, String>> {
    let marker = format!("lf-env-{}", uuid::Uuid::new_v4());
    let emit = format!("/usr/bin/printf '\\000%s\\000' {marker}");
    let mut command = Command::new(shell);
    command
        .args(["-ilc", &format!("{emit} && /usr/bin/env -0 && {emit}")])
        .current_dir(home);
    for (name, _) in std::env::vars_os() {
        if name.as_encoded_bytes().starts_with(b"LF_") {
            command.env_remove(name);
        }
    }
    let output = collect_output(&mut command, deadline, Stdio::null(), SHELL_OUTPUT_LIMIT)
        .context("read the Machine login shell environment")?;
    ensure!(
        output.status.success(),
        "Machine login shell did not exit successfully"
    );
    parse_environment(&output.stdout, marker.as_bytes()).context("incomplete login environment")
}

fn parse_environment(stdout: &[u8], marker: &[u8]) -> Option<BTreeMap<String, String>> {
    let mut fields = stdout
        .split(|&byte| byte == 0)
        .skip_while(|field| *field != marker);
    fields.next()?;
    let mut env = BTreeMap::new();
    for field in fields {
        if field == marker {
            return Some(env);
        }
        // Held launches are strings on the holder wire. Keep the other
        // variables when a value cannot be represented there.
        if let Ok(field) = std::str::from_utf8(field) {
            if let Some((name, value)) = field.split_once('=').filter(|(name, _)| !name.is_empty())
            {
                env.insert(name.to_owned(), value.to_owned());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn shell(home: &Path, script: &str) -> PathBuf {
        let path = home.join("shell");
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    #[test]
    fn rejects_missing_markers_or_a_failed_shell_even_with_complete_output() {
        let home = tempfile::tempdir().unwrap();
        assert!(parse_environment(b"noise\0marker\0FOO=partial\0", b"marker").is_none());
        let shell = shell(home.path(), "eval \"$2\"; exit 1");
        let error = read_login_environment(&shell, home.path(), SHELL_DEADLINE).unwrap_err();
        assert_eq!(
            error.to_string(),
            "Machine login shell did not exit successfully",
            "{error:#}"
        );
    }

    #[test]
    fn bounds_both_shell_exit_and_output() {
        let home = tempfile::tempdir().unwrap();
        for script in ["exec /bin/sleep 30", "eval \"$2\"; /bin/sleep 30 & exit 0"] {
            let shell = shell(home.path(), script);
            let error = read_login_environment(&shell, home.path(), Duration::from_millis(100))
                .unwrap_err();
            assert_eq!(
                error.downcast_ref::<io::Error>().unwrap().kind(),
                io::ErrorKind::TimedOut,
                "{script}"
            );
        }
    }
}
