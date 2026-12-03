//! SSH destinations are OpenSSH inputs, including config aliases and URIs.
use std::fs::{self, DirBuilder};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};

use anyhow::{ensure, Context, Result};
use loopflow_model::durable::{Machine, MachineId};
use sha2::{Digest, Sha256};

pub(crate) const SSH_CONNECT_TIMEOUT_SECS: u32 = 10;
const RENTAL_ALIAS: &str = "lf-rental-";

pub fn bounded_ssh_args(dest: &str, forward_agent: bool) -> std::io::Result<Vec<String>> {
    let directory = control_directory(forward_agent)?;
    let mut args = vec![
        if forward_agent { "-A" } else { "-a" }.into(),
        "-x".into(),
        "-T".into(),
        "-o".into(),
        "ControlMaster=auto".into(),
        "-o".into(),
        "ControlPersist=60".into(),
        "-o".into(),
        format!("ControlPath={}/%C", directory.display()),
        "-o".into(),
        "BatchMode=yes".into(),
        "-o".into(),
        "StrictHostKeyChecking=yes".into(),
        "-o".into(),
        format!("ConnectTimeout={SSH_CONNECT_TIMEOUT_SECS}"),
        "-o".into(),
        "ServerAliveInterval=10".into(),
        "-o".into(),
        "ServerAliveCountMax=3".into(),
    ];
    if dest.strip_prefix(RENTAL_ALIAS).is_some_and(|digest| {
        digest.len() == 32 && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
    }) {
        let config = control_directory(false)?.join(dest);
        // A direct master for this endpoint did not authenticate with these pins.
        args.splice(0..0, ["-o".into(), "ControlPath=none".into()]);
        args.extend(["-F".into(), config.to_string_lossy().into_owned()]);
    }
    args.extend(["--".into(), dest.into()]);
    Ok(args)
}

fn control_directory(forward_agent: bool) -> std::io::Result<PathBuf> {
    // Keep sun_path short even for custom data directories. The per-store directory
    // belongs only to this OS user; OpenSSH supplies the host/port/user socket key.
    let home = crate::store::lf_home_dir();
    let mut namespace = Sha256::new();
    namespace.update(home.as_os_str().as_encoded_bytes());
    if forward_agent {
        namespace.update(b"agent");
        namespace.update(
            std::env::var_os("SSH_AUTH_SOCK")
                .unwrap_or_default()
                .as_encoded_bytes(),
        );
    }
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    let directory = std::path::PathBuf::from(format!(
        "/tmp/lf-ssh-{uid}-{}",
        &hex::encode(namespace.finalize())[..16]
    ));
    match DirBuilder::new().mode(0o700).create(&directory) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    let metadata = fs::symlink_metadata(&directory)?;
    if !metadata.is_dir() || metadata.uid() != uid || metadata.mode() & 0o077 != 0 {
        return Err(std::io::Error::other(format!(
            "SSH control directory {} must be owned by this user with mode 0700",
            directory.display()
        )));
    }
    Ok(directory)
}

/// The endpoint supplied by the rental provider, in its OpenSSH URI.
pub struct RentalEndpoint<'a> {
    host: &'a str,
    port: u16,
    user: &'a str,
}

impl<'a> RentalEndpoint<'a> {
    pub fn parse(route: &'a str) -> Result<Self> {
        let (user, address) = route
            .strip_prefix("ssh://")
            .and_then(|uri| uri.split_once('@'))
            .context("invalid rental SSH destination")?;
        let (host, port) = match address.strip_prefix('[') {
            Some(ip) => ip.split_once(']').and_then(|(host, suffix)| {
                (suffix.is_empty() || suffix.starts_with(':'))
                    .then_some((host, suffix.trim_start_matches(':')))
            }),
            None => Some(address.split_once(':').unwrap_or((address, ""))),
        }
        .context("invalid rental SSH address")?;
        let port = if port.is_empty() {
            22
        } else {
            port.parse::<u16>()
                .ok()
                .filter(|port| *port != 0)
                .context("invalid rental SSH port")?
        };
        ensure!(
            ssh_word(user, b"_-") && ssh_word(host, b"_.:-"),
            "invalid rental SSH destination"
        );
        Ok(Self { host, port, user })
    }

    pub fn known_host(&self) -> String {
        if self.port == 22 {
            self.host.to_owned()
        } else {
            format!("[{}]:{}", self.host, self.port)
        }
    }
}

fn ssh_word(value: &str, punctuation: &[u8]) -> bool {
    !value.is_empty()
        && !value.starts_with('-')
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || punctuation.contains(&byte))
}

/// A single OpenSSH public key, without options or a trailing comment.
pub fn public_key_fields(line: &str) -> Option<(&str, &str)> {
    let mut words = line.split_ascii_whitespace();
    let kind = words.next()?;
    let key = words.next()?;
    let supported = ["ssh-", "ecdsa-", "sk-"]
        .iter()
        .any(|prefix| kind.starts_with(prefix));
    (supported
        && ssh_word(kind, b"-@._")
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"+/=".contains(&byte)))
    .then_some((kind, key))
}

/// Make the hub's rental a normal OpenSSH alias. The generated config also
/// applies strict host checks to OpenSSH's jump process.
pub fn pin_rental(
    hub: &Machine,
    id: &MachineId,
    route: &str,
    host_keys: &[String],
    lease_token: bool,
) -> Result<String> {
    let endpoint = RentalEndpoint::parse(route)?;
    ensure!(
        ssh_word(&hub.route, b"_-.:@/[]"),
        "invalid hub SSH jump destination"
    );
    let mut digest = Sha256::new();
    for part in [hub.route.as_str(), id.as_str(), route] {
        digest.update(part);
        digest.update([0]);
    }
    for key in host_keys {
        digest.update(key);
        digest.update([0]);
    }
    let alias = format!("{RENTAL_ALIAS}{}", &hex::encode(digest.finalize())[..32]);
    let mut known_hosts = String::new();
    for key in host_keys {
        let (kind, key) = public_key_fields(key).context("invalid rental SSH host key")?;
        known_hosts.push_str(&format!("{alias} {kind} {key}\n"));
    }
    ensure!(
        !known_hosts.is_empty(),
        "the hub has no trusted rental SSH host key"
    );
    let directory = control_directory(false)?;
    let pins = directory.join(format!("{alias}.keys"));
    save_private(&pins, &known_hosts)?;
    // The gateway authenticates the lease in User. OpenSSH can quote it in
    // authentication failures, so let callers report the alias instead.
    let log = if lease_token {
        "  LogLevel QUIET\n"
    } else {
        ""
    };
    let config = format!(
        "Host {alias}\n  HostName {}\n  User {}\n  Port {}\n  ProxyJump {}\n  HostKeyAlias {alias}\n  UserKnownHostsFile {}\n  GlobalKnownHostsFile none\n  KnownHostsCommand none\n  CheckHostIP no\n  UpdateHostKeys no\n{log}\
         Host *\n  BatchMode yes\n  StrictHostKeyChecking yes\n  ConnectTimeout {SSH_CONNECT_TIMEOUT_SECS}\n  ForwardAgent no\n  ForwardX11 no\n  Include ~/.ssh/config\n  Include /etc/ssh/ssh_config\n",
        endpoint.host, endpoint.user, endpoint.port, hub.route, pins.display()
    );
    save_private(&directory.join(&alias), &config)?;
    Ok(alias)
}

fn save_private(path: &Path, contents: &str) -> Result<()> {
    let parent = path.parent().expect("SSH file has a directory");
    let mut staged = tempfile::NamedTempFile::new_in(parent)?;
    staged.write_all(contents.as_bytes())?;
    staged.persist(path)?;
    Ok(())
}
