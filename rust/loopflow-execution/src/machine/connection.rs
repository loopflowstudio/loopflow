use crate::machine::ssh::lf_remote_path;
use crate::store::Store;
use anyhow::{anyhow, Context};
use loopflow_model::durable::{Machine, MachineId};
use std::process::Stdio;
use std::time::Duration;
// Public installer, identical to the first-install command in README.md.
pub const INSTALL_COMMAND: &str = "curl -fsSL https://github.com/loopflowstudio/loopflow/releases/latest/download/install.sh | sh";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    NeedsSignIn,
    HostKeyUnknown,
    HostKeyChanged,
    Unreachable,
    MissingLf,
}

#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct ConnectionFailure {
    pub kind: FailureKind,
    message: String,
}

pub(crate) fn connection_failure(target: &str, kind: FailureKind, detail: &str) -> anyhow::Error {
    let ssh = format!(
        "ssh -o ControlPath=none -- {}",
        crate::machine::ssh::sh_quote(target)
    );
    let guidance = match kind {
        FailureKind::NeedsSignIn => format!("needs-sign-in: run `{ssh}` to set up SSH key access, then retry"),
        FailureKind::HostKeyUnknown => format!("host-key unknown: run `{ssh}` and verify the host fingerprint before accepting it"),
        FailureKind::HostKeyChanged => format!("host-key changed: run `{ssh}` to inspect the conflict; verify the new fingerprint with the machine owner before repairing the known_hosts entry SSH identifies"),
        FailureKind::Unreachable => format!("unreachable: run `{ssh}` to check the address, network and SSH service"),
        FailureKind::MissingLf => format!("no lf on the remote: run `{}`", install_command(target)),
    };
    ConnectionFailure {
        kind,
        message: format!(
            "machine {target:?}: {guidance}{}",
            if detail.is_empty() {
                String::new()
            } else {
                format!("; {detail}")
            }
        ),
    }
    .into()
}

pub fn transport_failure(target: &str, detail: &str) -> anyhow::Error {
    connection_failure(target, transport_failure_kind(detail), detail)
}

fn transport_failure_kind(detail: &str) -> FailureKind {
    let lower = detail.to_ascii_lowercase();
    if lower.contains("remote host identification has changed")
        || lower.contains("offending")
        || lower.contains("host key has changed")
    {
        FailureKind::HostKeyChanged
    } else if lower.contains("host key verification failed")
        || lower.contains("no matching host key is known")
        || lower.contains("no ") && lower.contains("host key is known")
    {
        FailureKind::HostKeyUnknown
    } else if lower.contains("permission denied")
        || lower.contains("authentication failed")
        || lower.contains("too many authentication failures")
        || lower.contains("sign_and_send_pubkey")
    {
        FailureKind::NeedsSignIn
    } else {
        FailureKind::Unreachable
    }
}

pub fn install_command(target: &str) -> String {
    format!(
        "ssh -- {} {}",
        crate::machine::ssh::sh_quote(target),
        crate::machine::ssh::sh_quote(crate::machine::connection::INSTALL_COMMAND)
    )
}
pub async fn find_machine(store: &Store, selector: &str) -> anyhow::Result<Machine> {
    store
        .machines()
        .await?
        .into_iter()
        .find(|machine| {
            machine.label.as_deref() == Some(selector) || machine.id.as_str() == selector
        })
        .ok_or_else(|| not_added(selector))
}

/// `selector` in this Machine's registry; a home with no registry has added none.
pub async fn find_registered_machine(selector: &str) -> anyhow::Result<Machine> {
    match crate::store::read_existing_registry()? {
        Some(store) => find_machine(&store, selector).await,
        None => Err(not_added(selector)),
    }
}

fn not_added(selector: &str) -> anyhow::Error {
    anyhow!("machine {selector:?} is not added; run `lf machine add {selector}` first")
}

#[derive(Debug)]
pub struct Probe {
    pub id: anyhow::Result<MachineId>,
    pub version: String,
}

pub async fn probe(target: &str, forward_agent: bool) -> anyhow::Result<Probe> {
    probe_as(target, forward_agent, None, false).await
}

pub async fn probe_machine(
    machine: &Machine,
    forward_agent: bool,
    private: bool,
) -> anyhow::Result<Probe> {
    probe_as(
        &machine.route,
        forward_agent,
        Some(&machine.name()),
        private,
    )
    .await
}

async fn probe_as(
    target: &str,
    forward_agent: bool,
    label: Option<&str>,
    private: bool,
) -> anyhow::Result<Probe> {
    if target.is_empty() || target.contains('\0') {
        return Err(anyhow!("SSH destination cannot be empty or contain NUL"));
    }
    let name = label.unwrap_or(target);
    let diagnostic_target = if private { name } else { target };
    let command = format!(
        "{}; command -v lf >/dev/null 2>&1 || {{ echo lf-not-installed; exit 127; }}; lf --version && lf machine id",
        lf_remote_path()
    );
    let mut child = tokio::process::Command::new("ssh");
    child
        .env("LC_ALL", "C")
        .args(crate::machine_route::bounded_ssh_args(
            target,
            forward_agent,
        )?)
        .arg(command)
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(20), child.output())
        .await
        .map_err(|_| {
            connection_failure(
                diagnostic_target,
                FailureKind::Unreachable,
                "did not answer within 20 seconds",
            )
        })?
        .context("could not run ssh")?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    let detail = if private { "" } else { stderr.trim() };
    if output.status.code() == Some(255) || output.status.code().is_none() {
        return Err(connection_failure(
            diagnostic_target,
            transport_failure_kind(&stderr),
            detail,
        ));
    }
    let text = String::from_utf8(output.stdout)?;
    let mut lines = text.lines();
    // `lf --version` prints the build version, then a label such as
    // `(build 3f3153d95 on v0.15.3)`; only the version compares.
    let version = lines
        .next()
        .and_then(|line| line.strip_prefix("lf "))
        .and_then(|line| line.split_whitespace().next());
    if text.trim() == "lf-not-installed" && output.status.code() == Some(127) {
        return Err(connection_failure(
            diagnostic_target,
            FailureKind::MissingLf,
            detail.trim(),
        ));
    }
    let update = || label.map_or_else(|| ssh_update_command(target), update_command);
    let version = version
        .ok_or_else(|| {
            anyhow!(
                "machine {name:?} did not return its lf version: {}; update with `{}`",
                detail,
                update()
            )
        })?
        .to_string();
    let id = if output.status.success() {
        MachineId::parse(lines.next().unwrap_or_default())
            .map_err(|error| anyhow!("machine {name:?} did not return its identity: {error}"))
    } else {
        Err(anyhow!(
            "machine {name:?} identity probe failed: {}; update with `{}`",
            detail,
            update()
        ))
    };
    Ok(Probe { id, version })
}

pub fn report_version(name: &str, remote: &str) {
    let local = crate::build_identity::version();
    if remote == local {
        return;
    }
    eprintln!(
        "lf versions differ: remote {remote}, local {local}.\n{}",
        repair_commands(name, Some(remote), false)
    );
}

pub(crate) fn repair_commands(name: &str, version: Option<&str>, local_first: bool) -> String {
    let remote = update_command(name);
    let (verb, action) = match version.and_then(pinned_install_command) {
        Some(command) => ("install", format!("{name}'s build here: {command}")),
        None => ("update", "this Machine: lf install".to_owned()),
    };
    if local_first {
        let first = if verb == "install" {
            "Install"
        } else {
            "Update"
        };
        format!("  {first} {action}\n  Or update {name}: {remote}")
    } else {
        format!("  Update {name}: {remote}\n  Or {verb} {action}")
    }
}

pub fn pinned_install_command(version: &str) -> Option<String> {
    let (tag, revision) = match version.split_once('+') {
        Some((tag, revision)) => (tag, Some(revision)),
        None => (version, None),
    };
    crate::build_identity::release_tag(tag)?;
    match revision {
        Some(sha) => {
            crate::build_identity::revision_pin(sha).then(|| format!("lf install --revision {sha}"))
        }
        None => Some(format!("lf install --version {tag}")),
    }
}

pub fn update_command(name: &str) -> String {
    machine_command("update", name)
}

pub(crate) fn status_command(name: &str) -> String {
    machine_command("status", name)
}

fn machine_command(verb: &str, name: &str) -> String {
    let separator = if name.starts_with('-') { " --" } else { "" };
    let label =
        shlex::try_quote(name).unwrap_or_else(|_| crate::machine::ssh::sh_quote(name).into());
    format!("lf machine {verb}{separator} {label}")
}

fn ssh_update_command(target: &str) -> String {
    format!(
        "ssh -- {} {}",
        crate::machine::ssh::sh_quote(target),
        crate::machine::ssh::sh_quote(&format!("{}; lf install", lf_remote_path()))
    )
}

pub async fn resolve_target(
    target: &str,
    forward_agent: bool,
) -> anyhow::Result<loopflow_model::durable::Machine> {
    let store = crate::store::open_existing_store()
        .await?
        .ok_or_else(|| anyhow!("machine commands need an initialized local store"))?;
    let machine = find_machine(&store, target).await?;
    if machine.id == crate::store::machines::local_machine(&store.sqlite)?.id {
        return Ok(machine);
    }
    let private = store.sqlite.rental_for_machine(&machine.id)?.is_some();
    verify_target_as(&machine, forward_agent, private).await?;
    Ok(machine)
}

/// Verify the identity of a Machine whose route came from its owner.
pub async fn verify_target(machine: &Machine, forward_agent: bool) -> anyhow::Result<()> {
    verify_target_as(machine, forward_agent, true).await
}

async fn verify_target_as(
    machine: &Machine,
    forward_agent: bool,
    private: bool,
) -> anyhow::Result<()> {
    let probe = probe_machine(machine, forward_agent, private).await?;
    verify_identity(&machine.id, probe.id?)?;
    report_version(&machine.name(), &probe.version);
    Ok(())
}

pub fn verify_identity(expected: &MachineId, reached: MachineId) -> anyhow::Result<()> {
    anyhow::ensure!(
        reached == *expected,
        "remote machine identity changed: expected {expected}, reached {reached}; remove and add the connection again"
    );
    Ok(())
}

/// This Machine's durable identity.
pub async fn local_machine() -> anyhow::Result<Machine> {
    let store = crate::store::open_existing_store()
        .await?
        .ok_or_else(|| anyhow!("machine commands need an initialized local store"))?;
    Ok(store.local_machine().await?)
}

#[cfg(test)]
mod tests {
    use super::{pinned_install_command, ssh_update_command, update_command};

    #[test]
    fn repair_installs_the_exact_release_or_revision_when_known() {
        for (version, pin) in [
            ("0.17.0+e7966415a", "--revision e7966415a"),
            ("0.17.0", "--version 0.17.0"),
            ("0.17.0-rc.2", "--version 0.17.0-rc.2"),
        ] {
            assert_eq!(
                pinned_install_command(version),
                Some(format!("lf install {pin}"))
            );
        }
        for version in [
            "unknown",
            "0.17.0+abcdef012.dirty",
            "0.17.0;bad",
            "0.17.0+bad",
        ] {
            assert_eq!(pinned_install_command(version), None, "{version}");
        }
    }

    #[test]
    fn repair_uses_the_machine_name_or_supplies_a_path_to_raw_ssh() {
        assert_eq!(update_command("mini"), "lf machine update mini");
        assert_eq!(
            shlex::split(&update_command("-Jack's mini")).unwrap(),
            ["lf", "machine", "update", "--", "-Jack's mini"]
        );
        let ssh = shlex::split(&ssh_update_command("jack@mini")).unwrap();
        assert_eq!(ssh[..3], ["ssh", "--", "jack@mini"]);
        assert_eq!(ssh[3], format!("{}; lf install", super::lf_remote_path()));
    }
}
