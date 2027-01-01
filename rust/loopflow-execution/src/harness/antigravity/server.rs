//! The shared daemon runs both hooks and tools in its own environment.
//! Keep the capability with the launch, outside the workspace. A late exit
//! for one AgentProcess must never remove its replacement's credentials.
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{ensure, Context, Result};
use loopflow_harness::Harness;
use loopflow_model::id::AgentProcessId;
use loopflow_storage::sqlite::SqliteStore;

use crate::os_process::{shell_escape, ProviderLaunch};
use crate::steer::{self, IdleConversation, SteerAdapter};

fn command(program: &str, cwd: &Path, env: &BTreeMap<String, String>) -> Command {
    // A daemon outlives the invoking shell. In particular, never give later
    // conversations this terminal's credentials, caller or directive file.
    let mut command = Command::new(program);
    command
        .current_dir(cwd)
        .env_clear()
        .envs(env.iter().filter(|(name, _)| {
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
        }));
    command
}

/// Attach only after all hook and caller bindings are known. Either failure
/// leaves the standalone command intact.
pub(in crate::harness) fn attach(
    home: &Path,
    launch: &crate::harness::Launch<'_>,
    client: &mut ProviderLaunch,
) -> Option<PathBuf> {
    let mut command = command(&client.argv[0], &client.cwd, &client.env);
    command
        .args(["server", "start"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let started = command.spawn().and_then(|mut child| {
        crate::os_process::wait_for_exit(&mut child, Some(Duration::from_secs(5)), || {})
    });
    if !matches!(&started, Ok((status, false)) if status.success()) {
        tracing::debug!(?started, "agy server unavailable, starting standalone");
        return None;
    }
    let path = write_environment(home, launch, client)
        .inspect_err(|error| {
            tracing::warn!(%error, "cannot share the Antigravity launch environment, starting standalone");
        })
        .ok()?;
    // The stored launch identifies server clients by argv[1].
    client.argv.insert(1, "--server".into());
    Some(path)
}

pub(super) fn environment_path(home: &Path, agent: &AgentProcessId) -> PathBuf {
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

pub(super) fn launch_markers() -> impl Iterator<Item = &'static str> {
    crate::agent::caller_session_env().chain([
        crate::transport::WITHIN_ENV,
        crate::config::USER_NAME_ENV,
        "LOOPFLOW_DIRECTIVE_FILE",
    ])
}

/// One shell declaration per binding. Only lf's additions go in the file,
/// never the terminal's entire environment or the daemon's authentication.
fn write_environment(
    home: &Path,
    launch: &crate::harness::Launch<'_>,
    client: &ProviderLaunch,
) -> Result<PathBuf> {
    let path = environment_path(home, &launch.recording.attachment.agent_process_id);
    let directory = path.parent().expect("launch environment has a parent");
    fs::create_dir_all(directory)?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    let mut bindings: BTreeMap<&str, Option<&str>> = launch_markers()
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

/// A live server launch owns its conversation's tools, even when the daemon
/// inherited a caller from the Session that started it.
pub(crate) fn restore_tool_environment() -> Result<()> {
    let Ok(thread) = std::env::var("ANTIGRAVITY_ROOT_CONVERSATION_ID") else {
        return Ok(());
    };
    let Some(store) = crate::store::read_existing_registry()? else {
        return Ok(());
    };
    let Some(agent) = store.sqlite.antigravity_server_agent(&thread)? else {
        return Ok(());
    };
    // The launch file can disappear before the registry records its exit.
    for name in launch_markers() {
        std::env::remove_var(name);
    }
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

/// A second interactive client submits one turn without touching the open TUI.
/// The caller holds the Session launch lock, never a store transaction.
pub fn wake(
    store: &SqliteStore,
    conversation: &IdleConversation,
    thread: &str,
    env: Option<BTreeMap<String, String>>,
    timeout: Duration,
) -> Result<()> {
    let IdleConversation {
        adapter, cwd, chat, ..
    } = conversation;
    // Decode the original argv only for a pending wake, never on idle scans.
    let launch = store
        .agent_command(adapter)?
        .context("missing Antigravity launch")?;
    let argv: Vec<String> = serde_json::from_str(&launch)?;
    let (program, args) = argv.split_first().context("empty Antigravity launch")?;
    let env = env.unwrap_or_else(|| crate::os_process::current_environment().collect());
    let client = || command(program, cwd, &env);
    // An inactive server also exits successfully.
    let status = crate::os_process::collect_output(
        client().args(["server", "status"]),
        Duration::from_secs(2),
        Stdio::null(),
        65536,
    )?;
    ensure!(
        status.status.success()
            && String::from_utf8_lossy(&status.stdout)
                .lines()
                .any(|line| line.trim() == "Status: running"),
        "Antigravity server unavailable"
    );

    let pending = store.claim_wake_steers(adapter, Some(thread), *chat)?;
    let Some((claim, claimed_at)) = steer::render_terminal_claim(store, cwd, adapter, pending)?
    else {
        return Ok(());
    };
    let result = (|| {
        crate::agent::validate_terminal_turn(&claim.text)?;
        let mut command = client();
        replay(&mut command, args, cwd, thread, &claim.text);
        // A very short turn may have already reported Stop by the time
        // admission is visible. Never overwrite that Stop after delivery.
        store.record_woken(adapter)?;
        if let Err(error) = submit(command, thread, &claim, timeout, store, adapter) {
            store.undo_wake(adapter, &format!("{error:#}"))?;
            return Err(error);
        }
        Ok(())
    })();
    if result.is_err() {
        store.release_launch_steers(&adapter.session, &claim.ids(), claimed_at)?;
    }
    result
}

fn replay(command: &mut Command, args: &[String], cwd: &Path, thread: &str, text: &str) {
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-i" | "--conversation" | "--settings" => {
                args.next();
            }
            _ => {
                command.arg(arg);
            }
        }
    }
    // The original terminal already ran a turn in this checkout. The
    // disposable client has nobody to answer another folder trust prompt.
    command.args([
        "--conversation",
        thread,
        "--settings",
        &super::trust(cwd),
        "-i",
        text,
    ]);
}

fn submit(
    mut command: Command,
    thread: &str,
    claim: &steer::ClaimedSteers,
    timeout: Duration,
    store: &SqliteStore,
    adapter: &SteerAdapter,
) -> Result<()> {
    let path = loopflow_harness::transcript::antigravity::file(
        &loopflow_harness::Antigravity.transcript_home(),
        thread,
    );
    let before = match fs::metadata(&path) {
        Ok(metadata) => metadata.len(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => 0,
        Err(error) => return Err(error.into()),
    };
    let (mut master, slave) = crate::transport::terminal_pair()?;
    crate::transport::nonblocking(master.as_raw_fd())?;
    command
        .stdin(slave.try_clone()?)
        .stdout(slave.try_clone()?)
        .stderr(slave.try_clone()?);
    crate::transport::controlling_terminal(&mut command, slave);
    let mut child = command.spawn().context("start Antigravity wake client")?;
    drop(command);
    let mut offset = before;
    let deadline = Instant::now() + timeout;
    let mut check_stop = Instant::now();
    let mut master_open = true;
    let result = (|| {
        let mut buffer = [0u8; 16384];
        loop {
            // Bound each drain so a busy renderer cannot starve the deadline.
            if master_open {
                for _ in 0..32 {
                    match master.read(&mut buffer) {
                        Ok(0) => {
                            master_open = false;
                            break;
                        }
                        Ok(_) => {}
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                        Err(_) => {
                            master_open = false;
                            break;
                        }
                    }
                }
            }
            let exit = child.try_wait()?;
            let accepted = admitted(&path, &mut offset, &claim.text)?;
            // A very fast Stop can precede the transcript flush. Once we
            // have seen unrelated input, wait for this steer specifically.
            let check = offset == before && (exit.is_some() || Instant::now() >= check_stop);
            if accepted || (check && store.has_yielded(adapter)?) {
                steer::delivered(store, &adapter.session, claim);
                return Ok(());
            }
            if check {
                check_stop = Instant::now() + Duration::from_millis(250);
            }
            if let Some(status) = exit {
                anyhow::bail!("Antigravity wake client exited before turn start ({status})");
            }
            let now = Instant::now();
            ensure!(now < deadline, "Antigravity turn start timed out");
            let wait = (deadline - now).min(Duration::from_millis(20));
            if master_open {
                let mut pollfd = libc::pollfd {
                    fd: master.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                // SAFETY: pollfd names one live descriptor owned by master.
                let ready = unsafe {
                    libc::poll(
                        &mut pollfd,
                        1,
                        i32::try_from(wait.as_millis()).unwrap_or(20),
                    )
                };
                if ready > 0
                    && (pollfd.revents & libc::POLLIN) == 0
                    && (pollfd.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL)) != 0
                {
                    master_open = false;
                }
            } else {
                std::thread::sleep(wait);
            }
        }
    })();
    // Unblock teardown writes before terminating only the disposable group.
    // Cleanup trouble cannot make an admitted turn unread again.
    drop(master);
    if !matches!(child.try_wait(), Ok(Some(_))) {
        if let Err(error) = crate::os_process::terminate_process_group(child.id()) {
            tracing::warn!(%error, "Antigravity wake client cleanup failed");
            let _ = child.kill();
        }
        // terminate_process_group can itself reap the leader.
        let _ = child.wait();
    }
    result
}

/// A timer or another client can append to the same transcript. Read only
/// complete new rows and require this prompt, not merely a change in size.
fn admitted(path: &Path, offset: &mut u64, text: &str) -> io::Result<bool> {
    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    file.seek(SeekFrom::Start(*offset))?;
    let mut reader = BufReader::new(file.take(1024 * 1024));
    let mut line = Vec::new();
    while reader.read_until(b'\n', &mut line)? != 0 && line.ends_with(b"\n") {
        *offset += line.len() as u64;
        if let Ok(row) = serde_json::from_slice::<serde_json::Value>(&line) {
            if row["type"] == "USER_INPUT"
                && row["source"] != "SYSTEM_SDK"
                && row["content"]
                    .as_str()
                    .is_some_and(|body| body.contains(text.trim()))
            {
                return Ok(true);
            }
        }
        line.clear();
    }
    Ok(false)
}
