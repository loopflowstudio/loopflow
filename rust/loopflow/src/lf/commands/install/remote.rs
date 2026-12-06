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

use super::published::{matching_package, require_revision};

#[derive(Debug)]
pub(in crate::lf::commands) struct RemoteInstall {
    id: MachineId,
    pub version: String,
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
        let mut fields = std::str::from_utf8(&output)?.split_terminator('\0');
        let [id, version, os, arch, cli, app] = std::array::from_fn(|_| fields.next());
        let [Some(id), Some(version), Some(os), Some(arch), Some(cli), Some(app)] =
            [id, version, os, arch, cli, app]
        else {
            bail!("remote did not return its installation details");
        };
        ensure!(
            fields.next().is_none(),
            "unexpected remote installation details"
        );
        let id = MachineId::parse(id)
            .map_err(|_| anyhow!("remote did not return its Machine identity"))?;
        verify_identity(expected, id.clone())?;
        let version = version
            .strip_prefix("lf ")
            .and_then(|line| line.split_whitespace().next())
            .context("remote did not return its lf version")?;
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
        let app = (!app.is_empty()).then(|| app.to_owned());
        Ok(Self {
            id,
            version: version.to_owned(),
            os,
            arch,
            cli: cli.to_owned(),
            app,
        })
    }
}

#[derive(Debug)]
pub(in crate::lf::commands) enum RemoteTarget<'a> {
    RentalBootstrap { arch: &'a str },
    Registered(&'a RemoteInstall),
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

/// Return the digest of the transferred CLI for rental server readiness.
pub(in crate::lf::commands) fn install_matching_remote(
    ssh: Command,
    target: RemoteTarget<'_>,
    private: bool,
) -> Result<String> {
    let (os, arch, cli, app, id) = match target {
        RemoteTarget::RentalBootstrap { arch } => ("linux", arch, None, None, None),
        RemoteTarget::Registered(remote) => (
            remote.os,
            remote.arch,
            Some(remote.cli.as_str()),
            remote.app.as_deref(),
            Some(&remote.id),
        ),
    };
    let script = promotion_script(
        cli,
        app,
        id,
        crate::build_info::BUILD_VERSION,
        crate::build_info::source_revision(),
    )?;
    let temporary = tempfile::tempdir()?;
    let package = matching_package(os, arch, app.is_some(), temporary.path())?;
    let digest = file_sha256(&package.cli)?;
    // Stream from disk instead of buffering a CLI or a DMG in the driver.
    let payload = if package.dmg.is_some() {
        let archive = temporary.path().join("payload.tar");
        let status = Command::new("tar")
            .current_dir(temporary.path())
            .arg("-cf")
            .arg(&archive)
            .args(["lf", "Loopflow.dmg"])
            .status()
            .context("pack remote installation")?;
        ensure!(
            status.success(),
            "could not pack remote installation ({status})"
        );
        archive
    } else {
        package.cli
    };
    let output = run_remote(ssh, &script, Stdio::from(File::open(payload)?), private)?;
    let verify = || {
        let installed: super::BinaryPreflight = serde_json::from_slice(&output)
            .context("read the installed remote build's identity")?;
        require_revision(
            &installed.candidate.source_revision,
            crate::build_info::source_revision(),
        )
    };
    verify().map_err(|error| {
        if private {
            anyhow!("could not verify the installed remote build's identity")
        } else {
            error
        }
    })?;
    Ok(digest)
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

fn validate_paths(cli_target: Option<&str>, app_target: Option<&str>) -> Result<()> {
    for path in cli_target.into_iter().chain(app_target) {
        ensure!(
            Path::new(path).is_absolute() && !path.contains(['\0', '\n', '\r']),
            "remote install paths must be absolute and on one line"
        );
    }
    Ok(())
}

fn promotion_script(
    cli_target: Option<&str>,
    app_target: Option<&str>,
    machine: Option<&MachineId>,
    version: &str,
    revision: &str,
) -> Result<String> {
    validate_paths(cli_target, app_target)?;
    Ok(format!(
        "cli_target={}\napp_target={}\nexpected_machine={}\nversion={}\nrevision={}\n{PROMOTE}",
        cli_target.map_or_else(|| "\"$HOME/.local/bin/lf\"".into(), sh_quote),
        sh_quote(app_target.unwrap_or_default()),
        sh_quote(machine.map_or("", MachineId::as_str)),
        sh_quote(version),
        sh_quote(revision),
    ))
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
        assert_eq!((remote.os, remote.arch), ("macos", "aarch64"));
        assert_eq!(remote.version, "0.17.0");
        assert_eq!(Path::new(&remote.cli), entry);
        assert_eq!(remote.app.as_deref().map(Path::new), Some(app.as_path()));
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
        let run = |expected: &MachineId, revision: &str, refusal: bool| {
            use std::io::{Seek, Write};
            let script = promotion_script(
                target.to_str(),
                None,
                Some(expected),
                "0.17.0+123456789",
                "wanted",
            )
            .unwrap();
            let mut input = tempfile::tempfile().unwrap();
            let promote = if refusal {
                "echo 'store is ahead' >&2; exit 1"
            } else {
                "cp \"$0\" \"$4\" && chmod 755 \"$4\" && echo 'promotion output is not the receipt'"
            };
            let preflight_exit = u8::from(refusal);
            write!(
                input,
                r#"#!/bin/sh
case "$*" in
    --version) echo 'lf 0.17.0+123456789 (build 123456789)' ;;
    'machine id') echo '{id}' ;;
    'install preflight --json') echo '{{"candidate":{{"source_revision":"{revision}"}}}}'; exit {preflight_exit} ;;
    'install promote --cli-target '*) [ "$LF_EXPECTED_MACHINE_ID" = '{id}' ] || exit 2; {promote} ;;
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

        let error = run(&MachineId::new(), "wanted", false)
            .unwrap_err()
            .to_string();
        assert!(error.contains("remote Machine identity changed"), "{error}");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), previous);
        let error = run(&id, "stale", false).unwrap_err().to_string();
        assert!(error.contains("revision stale, expected wanted"), "{error}");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), previous);
        let error = run(&id, "wanted", true).unwrap_err().to_string();
        assert!(error.contains("store is ahead"), "{error}");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), previous);

        let receipt: serde_json::Value =
            serde_json::from_slice(&run(&id, "wanted", false).unwrap()).unwrap();
        assert_eq!(receipt["candidate"]["source_revision"], "wanted");
        assert_ne!(std::fs::read_to_string(&target).unwrap(), previous);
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
