//! Bounded request/reply transport to an identified Machine.
use anyhow::Context;
use std::io::IsTerminal;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const REPO_ID_ENV: &str = "LF_REPO_ID";
pub const REMOTE_REPO_ENV: &str = "LF_REMOTE_REPO";
pub const EXPECTED_MACHINE_ID_ENV: &str = "LF_EXPECTED_MACHINE_ID";
/// Shell that finds `lf` in standard tool directories before lf can repair its
/// own `PATH`: non-interactive SSH skips shell profiles.
pub fn lf_remote_path() -> String {
    let dirs = crate::os_process::tool_dirs(std::path::Path::new("$HOME"));
    format!("export PATH=\"$PATH:{}\"", dirs.join(":"))
}

/// Shell that finds `lf` and npm-installed providers before lf can repair its
/// own `PATH`: non-interactive SSH skips shell profiles.
pub fn remote_path() -> String {
    format!(
        "{}; if command -v npm >/dev/null 2>&1; then PATH=\"$PATH:$(npm config get prefix 2>/dev/null)/bin\"; fi",
        lf_remote_path()
    )
}

fn build_preamble_with(path: String, cmd: &[String], extra_env: &[(&str, &str)]) -> String {
    let mut lines = vec![path];
    for (name, value) in extra_env {
        lines.push(format!("export {name}={}", sh_quote(value)));
    }
    lines.push(format!(
        "exec {}",
        cmd.iter()
            .map(|arg| sh_quote(arg))
            .collect::<Vec<_>>()
            .join(" ")
    ));
    lines.join("\n") + "\n"
}

pub fn build_preamble(cmd: &[String], extra_env: &[(&str, &str)]) -> String {
    build_preamble_with(remote_path(), cmd, extra_env)
}

fn build_lf_preamble(cmd: &[String], extra_env: &[(&str, &str)]) -> String {
    build_preamble_with(lf_remote_path(), cmd, extra_env)
}

/// POSIX single-quote escaping: wrap in `'…'`, and render any embedded single
/// quote as `'\''`. Safe for arbitrary bytes including secrets.
pub fn sh_quote(value: &str) -> String {
    let mut quoted = String::with_capacity(value.len() + 2);
    quoted.push('\'');
    for ch in value.chars() {
        if ch == '\'' {
            quoted.push_str("'\\''");
        } else {
            quoted.push(ch);
        }
    }
    quoted.push('\'');
    quoted
}

/// One bounded request through the ordinary SSH envelope, with `input` on its
/// stdin. No probes, credentials, provider launch or local fallback; callers
/// validate the request-bound reply. A request carrying input (a moved
/// conversation) may check out its branch there, so it waits longer.
pub async fn request(
    machine: &loopflow_model::durable::Machine,
    args: &[String],
    input: Option<&[u8]>,
) -> anyhow::Result<Vec<u8>> {
    request_with_env(machine, args, input, &[], false).await
}

pub async fn request_with_env(
    machine: &loopflow_model::durable::Machine,
    args: &[String],
    input: Option<&[u8]>,
    environment: &[(&str, &str)],
    forward_agent: bool,
) -> anyhow::Result<Vec<u8>> {
    let bound = std::time::Duration::from_secs(if input.is_some() { 300 } else { 20 });
    request_at(
        &machine.id,
        &machine.route,
        args,
        input,
        bound,
        environment,
        forward_agent,
    )
    .await
}

pub async fn request_at(
    machine: &loopflow_model::durable::MachineId,
    route: &str,
    args: &[String],
    input: Option<&[u8]>,
    bound: std::time::Duration,
    environment: &[(&str, &str)],
    forward_agent: bool,
) -> anyhow::Result<Vec<u8>> {
    use tokio::io::AsyncWriteExt;
    let cmd = std::iter::once("lf".to_string())
        .chain(args.iter().cloned())
        .collect::<Vec<_>>();
    let mut environment = environment.to_vec();
    environment.push((EXPECTED_MACHINE_ID_ENV, machine.as_str()));
    let preamble = build_lf_preamble(&cmd, &environment);
    let mut command = tokio::process::Command::new("ssh");
    command
        .args(crate::machine_route::bounded_ssh_args(
            route,
            forward_agent,
        )?)
        .arg(preamble)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let exchange = async {
        let mut child = command.spawn()?;
        if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
            stdin.write_all(input).await?;
        }
        child.wait_with_output().await
    };
    let output = tokio::time::timeout(bound, exchange)
        .await
        .context("Machine command unavailable: peer timed out")??;
    let said = String::from_utf8_lossy(&output.stderr);
    // SSH's own failure: no `lf` ran, and what SSH said names the check.
    if matches!(output.status.code(), Some(255) | None) {
        return Err(super::connection::transport_failure(route, said.trim()));
    }
    // `lf` ran there and refused: say where, in its own words.
    anyhow::ensure!(
        output.status.success(),
        "on {route}: {}",
        match said.trim() {
            "" => format!("lf {}", output.status),
            said => said.strip_prefix("Error: ").unwrap_or(said).to_owned(),
        }
    );
    Ok(output.stdout)
}

/// `ssh … lf server connect` on a Machine: a pipe to its server's socket.
/// The destination checks it is the Machine named here and starts its server
/// when none is running; every message after that is the protocol's.
#[derive(Debug)]
pub struct Pipe {
    machine: loopflow_model::durable::Machine,
    child: std::process::Child,
    /// What the destination printed, collected until it exits.
    said: Option<std::thread::JoinHandle<Vec<u8>>>,
}

impl Pipe {
    pub fn command(machine: &loopflow_model::durable::Machine) -> anyhow::Result<Command> {
        let args = ["lf", "server", "connect"].map(str::to_owned);
        let preamble = build_lf_preamble(&args, &[(EXPECTED_MACHINE_ID_ENV, machine.id.as_str())]);
        let mut command = Command::new("ssh");
        command
            .args(crate::machine_route::bounded_ssh_args(
                &machine.route,
                false,
            )?)
            .arg(preamble)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        Ok(command)
    }

    /// The pipe and its two ends: what the destination's server sends, and
    /// where this side writes.
    pub fn open(
        machine: &loopflow_model::durable::Machine,
    ) -> anyhow::Result<(Self, std::process::ChildStdout, UnixStream)> {
        // A socket on stdin lets a routed read bound the send as well as the answer.
        let (input, child_input) = UnixStream::pair()?;
        let mut child = Self::command(machine)?
            .stdin(Stdio::from(OwnedFd::from(child_input)))
            .stderr(Stdio::piped())
            .spawn()
            .context("could not start ssh")?;
        let output = child.stdout.take().expect("piped SSH stdout");
        let mut stderr = child.stderr.take().expect("piped SSH stderr");
        let said = std::thread::spawn(move || {
            let mut said = Vec::new();
            let _ = std::io::Read::read_to_end(&mut stderr, &mut said);
            said
        });
        Ok((
            Self {
                machine: machine.clone(),
                child,
                said: Some(said),
            },
            output,
            input,
        ))
    }

    /// Why the destination closed the pipe before answering: an `lf` too old
    /// for the entry, one that failed, or SSH's own failure, with what it
    /// said. `code` is what the failure means for the request.
    pub fn ended(
        &mut self,
        code: crate::engine::ErrorCode,
        until: Option<Instant>,
    ) -> anyhow::Error {
        use crate::engine::{Error, ErrorCode};
        let status = self.exit_status(until);
        let said = self
            .said
            .take()
            .filter(|reader| until.is_none() || reader.is_finished())
            .and_then(|said| said.join().ok())
            .unwrap_or_default();
        let said = String::from_utf8_lossy(&said);
        let said = said.trim();
        let name = self.machine.configured_label();
        let message = match status.map(|status| status.code()) {
            // Clap's usage error: this lf has no server connect.
            Ok(Some(2)) => {
                let refusal = Error::new(
                    ErrorCode::Incompatible,
                    "lf does not support server connect",
                );
                return crate::runtime::block_on(super::client::incompatible_on(
                    &self.machine,
                    refusal,
                    until,
                ))
                .into();
            }
            // SSH's own failure: no lf ran, and what SSH said names the check.
            Ok(Some(255) | None) => super::connection::connection_guidance(
                &self.machine.route,
                super::connection::transport_failure_kind(said),
            ),
            Ok(Some(0)) => format!(
                "{} closed the connection before answering",
                name.unwrap_or("Machine")
            ),
            Ok(Some(code)) => {
                let reason = format!("exited with status {code} before answering");
                match name {
                    Some(name) => format!(
                        "lf --machine {name} {reason}. Check {}.",
                        super::connection::status_command(name)
                    ),
                    None => format!("remote lf {reason}"),
                }
            }
            Err(error) => {
                let sentence = match name {
                    Some(name) => format!("ssh to {name} did not exit"),
                    None => "ssh did not exit".into(),
                };
                let detail = if said.is_empty() {
                    error.to_string()
                } else {
                    format!("{error}\n{said}")
                };
                return Error::new(code, sentence)
                    .because(detail)
                    .with(super::client::machine_error_data(&self.machine))
                    .into();
            }
        };
        let mut failure = Error::new(code, message);
        if !said.is_empty() {
            failure = failure.because(said);
        }
        failure
            .with(super::client::machine_error_data(&self.machine))
            .into()
    }

    fn exit_status(&mut self, until: Option<Instant>) -> std::io::Result<std::process::ExitStatus> {
        let Some(until) = until else {
            return self.child.wait();
        };
        loop {
            let status = self.child.try_wait()?;
            if let Some(status) =
                status.filter(|_| self.said.as_ref().is_none_or(|r| r.is_finished()))
            {
                return Ok(status);
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return status.ok_or_else(|| std::io::ErrorKind::TimedOut.into());
            }
            std::thread::sleep(left.min(Duration::from_millis(5)));
        }
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn run_ssh_io(
    dest: &str,
    forward_agent: bool,
    preamble: &str,
    reads_input: bool,
    io: &mut crate::command::CommandIo<'_>,
) -> anyhow::Result<()> {
    use std::io::Write;
    let args = ssh_argv(dest, forward_agent, preamble)?;
    let mut input = Vec::new();
    if reads_input {
        io.input.read_to_end(&mut input)?;
    }
    let mut child = Command::new(&args[0])
        .args(&args[1..])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut stdin = child.stdin.take().expect("piped SSH stdin");
    // Drain output while sending large drafts: either pipe can fill first.
    let output = std::thread::scope(|scope| {
        let sending = scope.spawn(move || stdin.write_all(&input));
        let output = child.wait_with_output()?;
        let sent = sending.join().expect("SSH input writer panicked");
        if output.status.success() {
            sent?;
        }
        Ok::<_, std::io::Error>(output)
    })?;
    io.output.write_all(&output.stdout)?;
    io.error.write_all(&output.stderr)?;
    command_result(dest, output.status.code())
}

/// Classify an ssh exit code. `255` is ssh's reserved transport-error code;
/// `None` means death by signal — both are connection-phase failures, distinct
/// from a real remote command code we must propagate.
pub fn command_result(dest: &str, code: Option<i32>) -> anyhow::Result<()> {
    match code {
        Some(0) => Ok(()),
        Some(255) | None => Err(crate::machine::connection::transport_failure(
            dest,
            "SSH transport closed; see the SSH error above",
        )),
        Some(code) => Err(crate::process::CommandExit(
            u8::try_from(code).expect("SSH command exit status fits a byte"),
        )
        .into()),
    }
}

/// Carry the script as an argument: stdin belongs to file drafts or terminal input.
pub fn ssh_argv(dest: &str, forward_agent: bool, preamble: &str) -> anyhow::Result<Vec<String>> {
    let args = crate::machine_route::bounded_ssh_args(dest, forward_agent)?;
    let mut argv = vec!["ssh".into()];
    argv.extend(args);
    argv.push(preamble.into());
    Ok(argv)
}

pub fn run_ssh(dest: &str, forward_agent: bool, preamble: &str) -> anyhow::Result<()> {
    let mut argv = ssh_argv(dest, forward_agent, preamble)?;
    if std::io::stdin().is_terminal() {
        for arg in &mut argv {
            if arg == "-T" {
                *arg = "-t".into();
            }
        }
    }
    let status = Command::new(&argv[0])
        .args(&argv[1..])
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .context("ssh did not complete")?;
    command_result(dest, status.code())
}

#[cfg(test)]
mod tests {
    use super::{build_preamble, command_result, EXPECTED_MACHINE_ID_ENV, REPO_ID_ENV};

    use loopflow_model::durable::{Machine, MachineId};
    use std::process::{Command, Stdio};
    use time::OffsetDateTime;

    fn peer(label: Option<&str>) -> Machine {
        Machine {
            id: MachineId::new(),
            route: "mini".into(),
            label: label.map(str::to_owned),
            created_at: OffsetDateTime::UNIX_EPOCH,
            observed_at: OffsetDateTime::UNIX_EPOCH,
        }
    }

    #[test]
    fn lost_write_keeps_ssh_stderr_separate_from_guidance() {
        use crate::engine::{Error, ErrorCode};

        let mut pipe = super::Pipe {
            machine: peer(Some("mini")),
            child: Command::new("/usr/bin/true").spawn().unwrap(),
            said: Some(std::thread::spawn(|| b"connection reset".to_vec())),
        };
        let error = pipe
            .ended(ErrorCode::OutcomeUnknown, None)
            .downcast::<Error>()
            .unwrap();
        assert_eq!(error.sentence.as_deref(), Some("mini closed the connection before answering. Inspect the affected work before retrying."));
        assert_eq!(error.machine.as_deref(), Some("connection reset"));
    }

    #[test]
    fn a_pipe_that_does_not_exit_only_names_configured_peers() {
        for (label, prefix) in [
            (None, "ssh did not exit: "),
            (Some("   "), "ssh did not exit: "),
            (Some("mini"), "ssh to mini did not exit: "),
        ] {
            let mut pipe = super::Pipe {
                machine: peer(label),
                // Keep stdin open until Pipe drops the child.
                child: Command::new("/bin/cat")
                    .stdin(Stdio::piped())
                    .spawn()
                    .unwrap(),
                said: None,
            };
            let error = pipe.ended(
                crate::engine::ErrorCode::Unavailable,
                Some(std::time::Instant::now()),
            );
            assert!(error.to_string().starts_with(prefix), "{error}");
        }
    }

    #[test]
    fn repository_addressed_transport_preserves_arguments_in_the_home_directory() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join(".local/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let lf = bin.join("lf");
        std::fs::write(
            &lf,
            "#!/bin/sh\nprintf '%s\\n' \"$PWD\" \"$LF_REPO_ID\" \"$@\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&lf, std::fs::Permissions::from_mode(0o755)).unwrap();
        let script = build_preamble(
            &[
                "lf".into(),
                "--work".into(),
                "task_exact".into(),
                ":".into(),
                "literal 'draft'; $(false)".into(),
            ],
            &[
                (EXPECTED_MACHINE_ID_ENV, "home_fixture"),
                (REPO_ID_ENV, "repo_exact"),
            ],
        );
        let output = std::process::Command::new("/bin/bash")
            .args(["-c", &script])
            .env_clear()
            .env("HOME", dir.path())
            .env("PATH", "/usr/bin:/bin")
            .current_dir(dir.path())
            .output()
            .unwrap();
        assert!(output.status.success());
        let text = String::from_utf8(output.stdout).unwrap();
        let lines = text.lines().collect::<Vec<_>>();
        assert_eq!(
            lines[0],
            dir.path().canonicalize().unwrap().to_str().unwrap()
        );
        assert_eq!(
            &lines[1..],
            &[
                "repo_exact",
                "--work",
                "task_exact",
                ":",
                "literal 'draft'; $(false)"
            ]
        );
    }

    #[test]
    fn ssh_args_bound_the_connection() {
        let args = crate::machine_route::bounded_ssh_args("jack@mini-heart", false).unwrap();
        // Primary hang killer: never block on an interactive prompt.
        assert!(args.iter().any(|a| a == "BatchMode=yes"));
        // Connect handshake and stalled-session bounds.
        assert!(args.iter().any(|a| a == "ConnectTimeout=10"));
        assert!(args.iter().any(|a| a == "ServerAliveInterval=10"));
        assert!(args.iter().any(|a| a == "ServerAliveCountMax=3"));
        assert_eq!(args.last().unwrap(), "jack@mini-heart");
        // Agent forwarding stays opt-in; OpenSSH parses destination ports.
        assert!(!args.iter().any(|a| a == "-A"));
        assert!(!args.iter().any(|a| a == "-p"));
    }

    #[test]
    fn ssh_args_opt_in_agent_forwarding() {
        let args = crate::machine_route::bounded_ssh_args("host", true).unwrap();
        assert_eq!(args.first().unwrap(), "-A");
    }

    #[test]
    fn pipe_command_finds_lf_without_invoking_npm() {
        let machine = peer(Some("mini"));
        let command = super::Pipe::command(&machine).unwrap();
        let script = command
            .get_args()
            .last()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert!(!script.contains("npm"), "{script}");
        assert!(script.contains("$HOME/.local/bin"), "{script}");
        assert!(script.contains("exec 'lf' 'server' 'connect'"), "{script}");
    }

    #[test]
    fn command_result_preserves_remote_exit_codes_and_reports_transport_failure() {
        assert!(command_result("mini", Some(0)).is_ok());
        for code in [Some(255), None] {
            let error = command_result("mini", code).unwrap_err();
            assert!(error
                .downcast_ref::<crate::process::CommandExit>()
                .is_none());
            assert!(error.to_string().contains("unreachable"));
            assert!(error.to_string().contains("mini"));
        }
        for code in [1, 42, 254] {
            let error = command_result("mini", Some(code)).unwrap_err();
            assert_eq!(
                error
                    .downcast_ref::<crate::process::CommandExit>()
                    .unwrap()
                    .0,
                code as u8
            );
        }
    }
}
