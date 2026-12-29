//! Put the driving build on an SSH host. The candidate owns promotion there.

use std::fs::File;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{anyhow, bail, ensure, Context, Result};
use loopflow_execution::installation::file_sha256;
use loopflow_execution::machine::connection::verify_identity;
use loopflow_execution::machine::ssh::{lf_remote_path, sh_quote};
use loopflow_model::durable::MachineId;

use super::published::{checked, matching_package, require_revision};

#[derive(Debug)]
pub(in crate::lf::commands) struct RemoteInstall {
    id: MachineId,
    pub version: String,
    target: RemoteTarget,
}

#[derive(Debug)]
struct RemoteTarget {
    os: &'static str,
    arch: &'static str,
    cli: String,
    app: Option<String>,
}

impl RemoteInstall {
    pub(in crate::lf::commands) fn probe(
        ssh: Command,
        expected: &MachineId,
        private: bool,
    ) -> Result<Self> {
        let script = format!("{}\n{PROBE}", lf_remote_path());
        let output = run_ssh(
            ssh,
            &script,
            Stdio::null(),
            private,
            Duration::from_secs(20),
        )?;
        let fields: Vec<_> = std::str::from_utf8(&output)?
            .split_terminator('\0')
            .collect();
        let [id, version, os, arch, cli, app] = fields[..] else {
            bail!("remote did not return its installation details");
        };
        let id = MachineId::parse(id)
            .map_err(|_| anyhow!("remote did not return its Machine identity"))?;
        verify_identity(expected, &id)?;
        let version = loopflow_execution::build_identity::parse_version(version)
            .context("remote did not return its lf version")?;
        Ok(Self {
            id,
            version: version.to_owned(),
            target: RemoteTarget::parse(os, arch, cli, app)?,
        })
    }

    pub(in crate::lf::commands) fn update(&self, ssh: Command, private: bool) -> Result<()> {
        self.target.install(ssh, Some(&self.id), private)
    }
}

impl RemoteTarget {
    fn parse(os: &str, arch: &str, cli: &str, app: &str) -> Result<Self> {
        let os = match os {
            "Darwin" => "macos",
            "Linux" => "linux",
            _ => bail!("remote must run macOS or Linux"),
        };
        let arch = match arch {
            "arm64" | "aarch64" => "aarch64",
            "x86_64" => "x86_64",
            _ => bail!("remote must run on arm64 or x86_64"),
        };
        let app = (!app.is_empty()).then_some(app);
        for path in std::iter::once(cli).chain(app) {
            ensure!(
                Path::new(path).is_absolute() && !path.contains(['\0', '\n', '\r']),
                "remote install paths must be absolute and on one line"
            );
        }
        Ok(Self {
            os,
            arch,
            cli: cli.to_owned(),
            app: app.map(str::to_owned),
        })
    }

    fn install(&self, ssh: Command, expected: Option<&MachineId>, private: bool) -> Result<()> {
        let directory = tempfile::tempdir()?;
        let cli = matching_package(self.os, self.arch, self.app.is_some(), directory.path())?;
        let payload = if self.app.is_some() {
            checked(Command::new("tar").current_dir(directory.path()).args([
                "-cf",
                "payload.tar",
                "lf",
                "Loopflow.dmg",
            ]))?;
            directory.path().join("payload.tar")
        } else {
            cli
        };
        promote_remote(ssh, &payload, Some(self), expected, private)
    }
}

// Another add may have installed lf while the confirmation prompt was open.
const BARE_PROBE: &str = r#"set -e
if command -v lf >/dev/null 2>&1; then
    printf 'present\000'
    exit 0
fi
os=$(uname -s)
arch=$(uname -m)
app=
if [ "$os" = Darwin ]; then
    apps=${LF_APPLICATIONS_DIR:-/Applications}
    if [ ! -d "$apps" ] || [ ! -w "$apps" ]; then
        echo "Cannot install Loopflow.app in $apps" >&2
        exit 1
    fi
    app="$apps/Loopflow.app"
fi
printf '%s\000' "$os" "$arch" "$HOME/.local/bin/lf" "$app"
"#;

fn bare_target(output: &[u8]) -> Result<Option<RemoteTarget>> {
    let fields: Vec<_> = std::str::from_utf8(output)?
        .split_terminator('\0')
        .collect();
    match fields[..] {
        ["present"] => Ok(None),
        [os, arch, cli, app] => RemoteTarget::parse(os, arch, cli, app).map(Some),
        _ => bail!("remote did not return its installation target"),
    }
}

pub(in crate::lf::commands) fn install_bare(ssh: impl Fn() -> Command, label: &str) -> Result<()> {
    let script = format!("{}\n{BARE_PROBE}", lf_remote_path());
    let output = run_ssh(
        ssh(),
        &script,
        Stdio::null(),
        false,
        Duration::from_secs(20),
    )?;
    let Some(target) = bare_target(&output)? else {
        return Ok(());
    };
    target.install(ssh(), None, false)?;
    let schedule = format!("{} install schedule", sh_quote(&target.cli));
    if let Err(error) = run_ssh(
        ssh(),
        &schedule,
        Stdio::null(),
        false,
        Duration::from_secs(20),
    ) {
        eprintln!("warning: could not schedule updates ({error}). Retry with `lf --machine {label} install schedule`");
    }
    Ok(())
}

// Keep the public CLI entry. Resolving a symlink is only for finding its app,
// never for choosing which path promotion replaces.
const PROBE: &str = r#"set -e
cli=$(command -v lf) || { echo 'lf is not installed' >&2; exit 127; }
id=$("$cli" machine id)
version=$("$cli" --version)
os=$(uname -s)
arch=$(uname -m)
app=
if [ "$os" = Darwin ]; then
    entry=$(realpath "$cli")
    case "$entry" in
        */Loopflow.app/Contents/MacOS/lf) app=${entry%/Contents/MacOS/lf} ;;
        *)
            candidate="${LF_APPLICATIONS_DIR:-/Applications}/Loopflow.app"
            if [ -d "$candidate" ]; then app=$candidate; fi
            ;;
    esac
fi
printf '%s\000' "$id" "$version" "$os" "$arch" "$cli" "$app"
"#;

/// A new rental has no Machine ID yet. Its server must serve this exact binary.
pub(in crate::lf::commands) fn bootstrap_rental(
    ssh: Command,
    arch: &str,
    private: bool,
) -> Result<String> {
    let directory = tempfile::tempdir()?;
    let cli = matching_package("linux", arch, false, directory.path())?;
    let digest = file_sha256(&cli)?;
    promote_remote(ssh, &cli, None, None, private)?;
    Ok(digest)
}

fn promote_remote(
    ssh: Command,
    payload: &Path,
    remote: Option<&RemoteTarget>,
    expected: Option<&MachineId>,
    private: bool,
) -> Result<()> {
    let revision = crate::build_info::source_revision();
    let script = promotion_script(remote, expected, crate::build_info::BUILD_VERSION, revision);
    let output = run_remote(ssh, &script, Stdio::from(File::open(payload)?), private)?;
    serde_json::from_slice::<super::BinaryPreflight>(&output)
        .context("read the installed remote build's identity")
        .and_then(|installed| require_revision(&installed.candidate.source_revision, revision))
        .map_err(|error| {
            if private {
                anyhow!("could not verify the installed remote build's identity")
            } else {
                error
            }
        })
}

pub(in crate::lf::commands) fn run_remote(
    ssh: Command,
    script: &str,
    input: Stdio,
    private: bool,
) -> Result<Vec<u8>> {
    run_ssh(ssh, script, input, private, Duration::from_secs(300))
}

fn run_ssh(
    mut ssh: Command,
    script: &str,
    input: Stdio,
    private: bool,
    timeout: Duration,
) -> Result<Vec<u8>> {
    ssh.arg(script).stdin(input);
    let output = loopflow_execution::runtime::block_on(async {
        tokio::time::timeout(
            timeout,
            tokio::process::Command::from(ssh)
                .kill_on_drop(true)
                .output(),
        )
        .await
    })
    .with_context(|| {
        format!(
            "SSH command did not finish within {} seconds",
            timeout.as_secs()
        )
    })?
    .context("could not run ssh")?;
    // Daytona puts a lease token in the destination. Neither the command nor
    // its stdout/stderr can go in diagnostics for a private route.
    ensure!(output.status.code() != Some(255), "SSH connection failed");
    if !output.status.success() {
        if private {
            bail!("remote command failed ({})", output.status);
        }
        bail!(
            "remote command failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(output.stdout)
}

fn promotion_script(
    remote: Option<&RemoteTarget>,
    expected: Option<&MachineId>,
    version: &str,
    revision: &str,
) -> String {
    let (cli, app) = match remote {
        Some(remote) => (sh_quote(&remote.cli), remote.app.as_deref().unwrap_or("")),
        None => (r#""$HOME/.local/bin/lf""#.into(), ""),
    };
    format!(
        "cli_target={cli}\napp_target={}\nexpected_machine={}\nversion={}\nrevision={}\n{PROMOTE}",
        sh_quote(app),
        sh_quote(expected.map_or("", MachineId::as_str)),
        sh_quote(version),
        sh_quote(revision),
    )
}

const PROMOTE: &str = r#"set -e
check_machine() {
    [ -n "$expected_machine" ] || return 0
    actual=$("$cli_target" machine id) || return 1
    if [ "$actual" != "$expected_machine" ]; then
        echo 'remote Machine identity changed' >&2
        return 1
    fi
}
check_machine
dir=$(mktemp -d)
mounted=
cleanup() {
    if [ -n "$mounted" ]; then
        /usr/bin/hdiutil detach -quiet "$dir/mount" || return
    fi
    rm -rf "$dir"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

check_build() {
    observed=$("$1" --version)
    case "$observed" in
        "lf $version"|"lf $version ("*")") ;;
        *) echo "Expected lf $version, found $observed" >&2; return 1 ;;
    esac
    # Preflight gives build identity even when it refuses the store. The
    # candidate's promote command owns the actual compatibility decision.
    preview=$("$1" install preflight --json) || [ -n "$preview" ]
}
check_package() {
    check_build "$1"
    actual=$(printf '%s\n' "$preview" | sed -n 's/.*"source_revision"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p')
    if [ "$actual" != "$revision" ]; then
        echo "Package reports revision $actual, expected $revision" >&2
        return 1
    fi
}

if [ -n "$app_target" ]; then
    tar -xf - -C "$dir" lf Loopflow.dmg
else
    cat > "$dir/lf"
fi
chmod 755 "$dir/lf"
check_package "$dir/lf"
set -- install promote --cli-target "$cli_target" --sync-skills
if [ -n "$app_target" ]; then
    /usr/bin/hdiutil verify "$dir/Loopflow.dmg" >&2
    mkdir "$dir/mount"
    /usr/bin/hdiutil attach -nobrowse -readonly -mountpoint "$dir/mount" "$dir/Loopflow.dmg" >&2
    mounted=1
    app="$dir/mount/Loopflow.app"
    /usr/bin/codesign --verify --deep --strict "$app"
    /usr/sbin/spctl --assess --type execute "$app"
    set -- "$@" --app-source "$app" --app-target "$app_target" \
        --legacy-app-target "${app_target%/*}/Concerto.app"
fi
if [ -n "$expected_machine" ]; then
    LF_EXPECTED_MACHINE_ID=$expected_machine "$dir/lf" "$@" >&2
else
    "$dir/lf" "$@" >&2
fi
check_machine
check_build "$cli_target"
printf '%s\n' "$preview"
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bare_probe_selects_the_destination_and_rechecks_for_lf() {
        use std::os::unix::fs::symlink;

        let home = tempfile::tempdir().unwrap();
        let root = home.path();
        let apps = root.join("My Apps");
        let probe = |os: &str| -> Result<Option<RemoteTarget>> {
            let mut shell = Command::new("/bin/sh");
            shell
                .arg("-c")
                .env("HOME", root)
                .env("PATH", root)
                .env("LF_APPLICATIONS_DIR", &apps)
                .env("OS", os);
            let script = format!(
                r#"uname() {{ case "$1" in -s) echo "$OS";; -m) echo arm64;; esac; }}
{BARE_PROBE}"#
            );
            bare_target(&run_remote(shell, &script, Stdio::null(), false)?)
        };

        let linux = probe("Linux").unwrap().unwrap();
        assert_eq!((linux.os, linux.arch), ("linux", "aarch64"));
        assert_eq!(Path::new(&linux.cli), root.join(".local/bin/lf"));
        assert!(linux.app.is_none());
        assert!(probe("SunOS").is_err());

        let error = probe("Darwin").unwrap_err();
        assert!(
            error.to_string().contains(apps.to_str().unwrap()),
            "{error}"
        );
        std::fs::create_dir(&apps).unwrap();
        let mac = probe("Darwin").unwrap().unwrap();
        assert_eq!(mac.os, "macos");
        assert_eq!(
            Path::new(mac.app.as_ref().unwrap()),
            apps.join("Loopflow.app")
        );

        symlink("/bin/sh", root.join("lf")).unwrap();
        assert!(probe("SunOS").unwrap().is_none());
    }

    #[test]
    fn remote_probe_preserves_the_public_entry_to_an_app_helper() {
        use std::fs;
        use std::os::unix::fs::{symlink, PermissionsExt};

        let home = tempfile::tempdir().unwrap();
        let root = home.path().canonicalize().unwrap();
        let bin = root.join(".local/bin");
        let app = root.join("Tools' Folder/Loopflow.app");
        let helper = app.join("Contents/MacOS/lf");
        let entry = bin.join("lf");
        let id = MachineId::new();
        fs::create_dir_all(helper.parent().unwrap()).unwrap();
        fs::create_dir_all(&bin).unwrap();
        fs::write(
            &helper,
            format!(
                "#!/bin/sh\ncase \"$*\" in\n 'machine id') echo '{id}' ;;\n --version) echo 'lf 0.17.0 (build label)' ;;\n *) exit 2 ;;\nesac\n"
            ),
        )
        .unwrap();
        fs::set_permissions(&helper, fs::Permissions::from_mode(0o700)).unwrap();
        symlink(&helper, &entry).unwrap();
        let uname = bin.join("uname");
        fs::write(
            &uname,
            "#!/bin/sh\ncase \"$1\" in -s) echo Darwin ;; -m) echo arm64 ;; esac\n",
        )
        .unwrap();
        fs::set_permissions(&uname, fs::Permissions::from_mode(0o700)).unwrap();
        let mut shell = Command::new("/bin/sh");
        shell
            .arg("-c")
            .env("HOME", &root)
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()));
        let remote = RemoteInstall::probe(shell, &id, false).unwrap();
        assert_eq!((remote.target.os, remote.target.arch), ("macos", "aarch64"));
        assert_eq!(remote.version, "0.17.0");
        assert_eq!(Path::new(&remote.target.cli), entry);
        assert_eq!(
            remote.target.app.as_deref().map(Path::new),
            Some(app.as_path())
        );
    }

    #[test]
    fn remote_promotion_checks_the_candidate_before_replacing_the_cli() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("lf's entry");
        let id = MachineId::new();
        let previous = format!("#!/bin/sh\necho '{id}'\n");
        std::fs::write(&target, &previous).unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o700)).unwrap();
        let run = |expected: Option<&MachineId>, revision: &str, refusal: bool| {
            use std::io::{Seek, Write};
            let remote = RemoteTarget {
                os: "linux",
                arch: "x86_64",
                cli: target.to_str().unwrap().into(),
                app: None,
            };
            let script = promotion_script(Some(&remote), expected, "0.17.0+123456789", "wanted");
            let mut input = tempfile::tempfile().unwrap();
            let promote = if refusal {
                "echo 'store is ahead' >&2; exit 1"
            } else {
                "cp \"$0\" \"$4\" && chmod 755 \"$4\" && echo 'promotion output is not the receipt'"
            };
            let expected_id = expected.map_or("", MachineId::as_str);
            let preflight_exit = u8::from(refusal);
            write!(
                input,
                r#"#!/bin/sh
case "$*" in
    --version) echo 'lf 0.17.0+123456789 (build 123456789)' ;;
    'machine id') echo '{id}' ;;
    'install preflight --json') echo '{{"candidate":{{"source_revision":"{revision}"}}}}'; exit {preflight_exit} ;;
    'install promote --cli-target '*) [ "$LF_EXPECTED_MACHINE_ID" = '{expected_id}' ] || exit 2; {promote} ;;
    *) exit 2 ;;
esac
"#
            )
            .unwrap();
            input.rewind().unwrap();
            let mut shell = Command::new("/bin/sh");
            shell.arg("-c").env("PATH", "/usr/bin:/bin");
            run_remote(shell, &script, Stdio::from(input), false)
        };

        let error = run(Some(&MachineId::new()), "wanted", false)
            .unwrap_err()
            .to_string();
        assert!(error.contains("remote Machine identity changed"), "{error}");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), previous);
        let error = run(Some(&id), "stale", false).unwrap_err().to_string();
        assert!(error.contains("revision stale, expected wanted"), "{error}");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), previous);
        let error = run(Some(&id), "wanted", true).unwrap_err().to_string();
        assert!(error.contains("store is ahead"), "{error}");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), previous);

        let receipt: serde_json::Value =
            serde_json::from_slice(&run(Some(&id), "wanted", false).unwrap()).unwrap();
        assert_eq!(receipt["candidate"]["source_revision"], "wanted");
        assert_ne!(std::fs::read_to_string(&target).unwrap(), previous);
        std::fs::remove_file(&target).unwrap();
        let bare: serde_json::Value =
            serde_json::from_slice(&run(None, "wanted", false).unwrap()).unwrap();
        assert_eq!(bare, receipt);
        assert!(target.exists());
    }

    #[test]
    fn private_promotion_hides_ssh_diagnostics() {
        let mut shell = Command::new("/bin/sh");
        shell.arg("-c");
        let error = run_remote(
            shell,
            "echo 'rental-lease-token' >&2; exit 1",
            Stdio::null(),
            true,
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("remote command failed"), "{error}");
        assert!(!error.contains("rental-lease-token"), "{error}");
    }
}
