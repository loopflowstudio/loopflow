//! Put the driving build on an SSH host. The candidate owns promotion there.

use std::fs::File;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{anyhow, bail, ensure, Context, Result};
use loopflow_execution::installation::file_sha256;
use loopflow_execution::machine::ssh::sh_quote;

use super::published::{matching_package, require_revision};

/// Return the digest of the transferred CLI for rental server readiness.
pub(in crate::lf::commands) fn install_matching_remote(
    ssh: Command,
    (os, arch): (&str, &str),
    cli_target: Option<&str>,
    app_target: Option<&str>,
    private: bool,
) -> Result<String> {
    let script = promotion_script(
        cli_target,
        app_target,
        crate::build_info::BUILD_VERSION,
        crate::build_info::source_revision(),
    )?;
    let temporary = tempfile::tempdir()?;
    let package = matching_package(os, arch, app_target.is_some(), temporary.path())?;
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
    mut ssh: Command,
    script: &str,
    input: Stdio,
    private: bool,
) -> Result<Vec<u8>> {
    ssh.arg(script).stdin(input);
    let output = loopflow_execution::runtime::block_on(async {
        tokio::time::timeout(
            Duration::from_secs(300),
            tokio::process::Command::from(ssh)
                .kill_on_drop(true)
                .output(),
        )
        .await
    })
    .context("SSH command did not finish within 300 seconds")?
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
    cli_target: Option<&str>,
    app_target: Option<&str>,
    version: &str,
    revision: &str,
) -> Result<String> {
    for path in cli_target.into_iter().chain(app_target) {
        ensure!(
            Path::new(path).is_absolute() && !path.contains(['\0', '\n', '\r']),
            "remote install paths must be absolute and on one line"
        );
    }
    Ok(format!(
        "cli_target={}\napp_target={}\nversion={}\nrevision={}\n{PROMOTE}",
        cli_target.map_or_else(|| "\"$HOME/.local/bin/lf\"".into(), sh_quote),
        sh_quote(app_target.unwrap_or_default()),
        sh_quote(version),
        sh_quote(revision),
    ))
}

const PROMOTE: &str = r#"set -e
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
    if ! preview=$("$1" install preflight --json); then
        printf '%s\n' "$preview" >&2
        return 1
    fi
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
"$dir/lf" "$@" >&2
check_build "$cli_target"
printf '%s\n' "$preview"
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_promotion_checks_the_candidate_before_replacing_the_cli() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("lf's entry");
        std::fs::write(&target, "previous build").unwrap();
        let script = promotion_script(target.to_str(), None, "0.17.0+123456789", "wanted").unwrap();
        let run = |revision: &str, refusal: bool| {
            use std::io::{Seek, Write};
            let mut input = tempfile::tempfile().unwrap();
            let promote = if refusal {
                "echo 'store is ahead' >&2; exit 1"
            } else {
                "cp \"$0\" \"$4\" && chmod 755 \"$4\" && echo 'promotion output is not the receipt'"
            };
            write!(
                input,
                r#"#!/bin/sh
case "$*" in
    --version) echo 'lf 0.17.0+123456789 (build 123456789)' ;;
    'install preflight --json') echo '{{"candidate":{{"source_revision":"{revision}"}}}}' ;;
    'install promote --cli-target '*) {promote} ;;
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

        let error = run("stale", false).unwrap_err().to_string();
        assert!(error.contains("revision stale, expected wanted"), "{error}");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "previous build");
        let error = run("wanted", true).unwrap_err().to_string();
        assert!(error.contains("store is ahead"), "{error}");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "previous build");

        let receipt: serde_json::Value =
            serde_json::from_slice(&run("wanted", false).unwrap()).unwrap();
        assert_eq!(receipt["candidate"]["source_revision"], "wanted");
        assert_ne!(std::fs::read_to_string(&target).unwrap(), "previous build");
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
