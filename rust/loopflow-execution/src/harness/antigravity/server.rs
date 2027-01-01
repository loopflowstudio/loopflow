//! The shared daemon runs both hooks and tools in its own environment.
//! Keep the capability with the launch, outside the workspace. A late exit
//! for one AgentProcess must never remove its replacement's credentials.
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{ensure, Context, Result};
use loopflow_model::id::AgentProcessId;

use crate::os_process::{shell_escape, ProviderLaunch};

pub(super) fn start(client: &ProviderLaunch) -> bool {
    // A daemon outlives the invoking shell. In particular, never give later
    // conversations this terminal's credentials, caller or directive file.
    let mut command = Command::new(&client.argv[0]);
    command
        .args(["server", "start"])
        .current_dir(&client.cwd)
        .env_clear()
        .envs(client.env.iter().filter(|(name, _)| {
            matches!(
                name.as_str(),
                "HOME"
                    | "PATH"
                    | "USER"
                    | "LOGNAME"
                    | "SHELL"
                    | "TMPDIR"
                    | "LANG"
                    | "TERM"
                    | "XDG_CONFIG_HOME"
                    | "XDG_DATA_HOME"
                    | "XDG_RUNTIME_DIR"
                    | "XDG_CACHE_HOME"
            ) || name.starts_with("LC_")
        }))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let started = command.spawn().and_then(|mut child| {
        crate::os_process::wait_for_exit(&mut child, Some(Duration::from_secs(5)), || {})
    });
    match started {
        Ok((status, false)) if status.success() => true,
        result => {
            tracing::debug!(?result, "agy server unavailable, starting standalone");
            false
        }
    }
}

pub(in crate::harness) fn environment_path(home: &Path, agent: &AgentProcessId) -> PathBuf {
    home.join("context-deliveries")
        .join(format!("agy-{agent}.env"))
}

pub(in crate::harness) fn remove_environment(home: &Path, agent: &AgentProcessId) {
    if let Err(error) = fs::remove_file(environment_path(home, agent)) {
        if error.kind() != std::io::ErrorKind::NotFound {
            tracing::warn!(%error, %agent, "could not remove Antigravity launch environment");
        }
    }
}

/// One shell declaration per binding. Only lf's additions go in the file,
/// never the terminal's entire environment or the daemon's authentication.
pub(in crate::harness) fn write_environment(
    home: &Path,
    launch: &crate::harness::Launch<'_>,
    client: &ProviderLaunch,
) -> Result<PathBuf> {
    let path = environment_path(home, &launch.recording.attachment.agent_process_id);
    let directory = path.parent().expect("launch environment has a parent");
    fs::create_dir_all(directory)?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    let mut bindings: BTreeMap<&str, Option<&str>> = crate::agent::caller_session_env()
        .chain([
            crate::transport::WITHIN_ENV,
            crate::config::USER_NAME_ENV,
            "LOOPFLOW_DIRECTIVE_FILE",
        ])
        .map(|name| (name, client.env.get(name).map(String::as_str)))
        .collect();
    for key in launch.config.env.keys() {
        bindings.insert(key, client.env.get(key).map(String::as_str));
    }
    let home = home.to_string_lossy();
    bindings.insert("LF_HOME", Some(&home));
    for (key, value) in bindings {
        ensure!(valid_name(key), "invalid launch environment name");
        match value {
            Some(value) => writeln!(file, "export {key}={}", shell_escape(value))?,
            None => writeln!(file, "unset {key}")?,
        }
    }
    file.persist(&path)?;
    Ok(path)
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && !name.as_bytes()[0].is_ascii_digit()
        && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

/// Before CLI admission, a tool in the daemon has only Antigravity's root
/// conversation ID. A nested launch already carrying its own caller wins.
pub(crate) fn restore_tool_environment() -> Result<()> {
    if std::env::var_os(crate::process::AGENT_CALLER_ENV).is_some() {
        return Ok(());
    }
    let Ok(thread) = std::env::var("ANTIGRAVITY_ROOT_CONVERSATION_ID") else {
        return Ok(());
    };
    let Some(store) = crate::store::read_existing_registry()? else {
        return Ok(());
    };
    let Some(agent) = store.sqlite.antigravity_server_agent(&thread)? else {
        return Ok(());
    };
    // Parse the same declarations as hook.sh without running a shell.
    let source = fs::read_to_string(environment_path(&crate::store::lf_home_dir(), &agent))?;
    let words = shlex::split(&source).context("invalid Antigravity environment")?;
    let mut bindings = Vec::new();
    for pair in words.chunks(2) {
        let (key, value) = match pair {
            [verb, word] if verb == "unset" => (word.as_str(), None),
            [verb, word] if verb == "export" => {
                let (key, value) = word
                    .split_once('=')
                    .context("missing environment assignment")?;
                (key, Some(value))
            }
            _ => anyhow::bail!("invalid Antigravity binding"),
        };
        ensure!(
            valid_name(key) && !value.is_some_and(|v| v.contains('\0')),
            "invalid Antigravity binding"
        );
        bindings.push((key, value));
    }
    for (key, value) in bindings {
        match value {
            Some(value) => std::env::set_var(key, value),
            None => std::env::remove_var(key),
        }
    }
    Ok(())
}
