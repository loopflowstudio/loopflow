"""Tests for the versioned release shell installer.

Exercise download failures, destination selection and recovery with stub tools;
no network, installed apps or production receipts are touched.
"""

from __future__ import annotations

import os
import pty
import pwd
import subprocess
from pathlib import Path

import pytest

REPO_ROOT = Path(__file__).resolve().parents[2]
RELEASE_INSTALLER = REPO_ROOT / "release" / "install.sh"


def _write_stubs(stub_dir: Path) -> None:
    """Stub curl and tar without touching the network."""
    stub_dir.mkdir(parents=True, exist_ok=True)
    curl = stub_dir / "curl"
    curl.write_text(
        r"""#!/bin/sh
out=""; prev=""; effective="0"; url=""
for a in "$@"; do
  [ "$prev" = "-o" ] && out="$a"
  [ "$prev" = "-w" ] && effective="1"
  url="$a"; prev="$a"
done
echo "$@" >> "$LFTEST_LOG"
if [ -n "$out" ] && [ "$out" != "/dev/null" ]; then
  if [ "${url##*/}" = "SHA256SUMS" ]; then
    digest=$(printf "dummy\n" | shasum -a 256 | awk '{ print $1 }')
    [ "${LFTEST_BAD_SUMS:-0}" = "1" ] && digest="wrong-digest"
    for name in lf-aarch64-apple-darwin.tar.gz lf-x86_64-apple-darwin.tar.gz \
      lf-x86_64-unknown-linux-gnu.tar.gz lf-aarch64-unknown-linux-gnu.tar.gz \
      Loopflow.dmg install.sh; do
      echo "$digest  $name" >> "$out"
    done
  else
    echo dummy > "$out"
  fi
fi
case "$url" in
  */releases\?per_page=*)
    printf '%s\n' \
      '[{"tag_name":"v9.10.0","draft":true,"prerelease":false,"published_at":null},' \
      '{"tag_name":"v9.9.10","draft":false,"prerelease":false,' \
      '"published_at":"2026-12-01T12:00:00Z"},' \
      '{"tag_name":"v9.10.0-rc.1","draft":false,"prerelease":true,' \
      '"published_at":"2026-12-02T12:00:00Z"}]' ;;
esac
if [ "$effective" = "1" ]; then
  case "$url" in
    */releases/latest)
      printf "%s" "https://github.com/loopflowstudio/loopflow/releases/tag/v9.9.9" ;;
    *) printf "%s" "https://release-assets.githubusercontent.com/asset" ;;
  esac
fi
exit ${LFTEST_CURL_RC:-0}
"""
    )
    tar = stub_dir / "tar"
    tar.write_text(
        r"""#!/bin/sh
dir=""; prev=""
for a in "$@"; do [ "$prev" = "-C" ] && dir="$a"; prev="$a"; done
if [ -n "$dir" ]; then
  cat > "$dir/lf" <<'LF'
#!/bin/sh
printf '%s\n' "$*" >> "$LFTEST_CANDIDATE_LOG"
if [ "$*" = "install preflight --json" ]; then
  uninitialized='{"candidate":{"latest_known_migration":"known"},
    "compatibility":{"kind":"ahead_pending","applied_frontier":"(uninitialized)"}}'
  printf '%s\n' "${LFTEST_PREFLIGHT_JSON:-$uninitialized}"
  exit "${LFTEST_PREFLIGHT_RC:-0}"
fi
if [ "$*" = "--version" ]; then
  printf 'lf %s\n' "${LFTEST_VERSION:-0.16.0}"
  exit 0
fi
if [ "$*" = "install recover-switch --help" ]; then
  if [ "${LFTEST_OLDER_CANDIDATE:-0}" = "1" ]; then
    echo "Usage: lf install recover-switch --switch <SWITCH>"
  else
    echo "Usage: lf install recover-switch [OPTIONS]"
  fi
  exit 0
fi
if [ "$*" = "install recover-switch" ]; then
  [ "${LFTEST_OLDER_CANDIDATE:-0}" != "1" ] || exit 2
  [ -z "${LFTEST_RECOVER_APP:-}" ] ||
    ln -sf "$LFTEST_RECOVER_APP/Contents/MacOS/lf" "$LF_INSTALL_DIR/lf"
  exit "${LFTEST_RECOVER_RC:-0}"
fi
printf '%s\n' "$*" >> "$LFTEST_PROMOTE_LOG"
[ "$*" != "install schedule" ] || exit 0
prev=""; cli=""; app=""
for arg in "$@"; do
  case "$prev" in
    --cli-target) cli="$arg" ;;
    --app-target) app="$arg" ;;
  esac
  prev="$arg"
done
if [ -n "$app" ]; then
  mkdir -p "$app/Contents/MacOS"
  cp "$0" "$app/Contents/MacOS/lf"
  chmod +x "$app/Contents/MacOS/lf"
  ln -sf "$app/Contents/MacOS/lf" "$cli"
else
  cp "$0" "$cli"
fi
exit 0
LF
fi
exit 0
"""
    )
    hdiutil = stub_dir / "hdiutil"
    hdiutil.write_text(
        r"""#!/bin/sh
if [ "$1" = "attach" ]; then
  prev=""; mount=""
  for arg in "$@"; do [ "$prev" = "-mountpoint" ] && mount="$arg"; prev="$arg"; done
  mkdir -p "$mount/Loopflow.app"
fi
exit 0
"""
    )
    codesign = stub_dir / "codesign"
    codesign.write_text("#!/bin/sh\nexit 0\n")
    spctl = stub_dir / "spctl"
    spctl.write_text("#!/bin/sh\nexit 0\n")
    uname = stub_dir / "uname"
    uname.write_text(
        r"""#!/bin/sh
case "$1" in
  -s) [ -n "${LFTEST_UNAME_SYSTEM:-}" ] && echo "$LFTEST_UNAME_SYSTEM" || /usr/bin/uname -s ;;
  -m) [ -n "${LFTEST_UNAME_ARCH:-}" ] && echo "$LFTEST_UNAME_ARCH" || /usr/bin/uname -m ;;
  *) /usr/bin/uname "$@" ;;
esac
"""
    )
    for f in (curl, tar, hdiutil, codesign, spctl, uname):
        f.chmod(0o755)


def _run(script: Path, args: list[str], env: dict[str, str]) -> subprocess.CompletedProcess:
    return subprocess.run(
        ["sh", str(script), *args],
        capture_output=True,
        text=True,
        env=env,
    )


@pytest.fixture
def installer() -> Path:
    return RELEASE_INSTALLER


@pytest.fixture
def private_env(tmp_path: Path) -> dict[str, str]:
    stub_dir = tmp_path / "stub"
    _write_stubs(stub_dir)
    return {
        "PATH": f"{stub_dir}:/usr/bin:/bin:/usr/sbin:/sbin",
        "LF_INSTALL_DIR": str(tmp_path / "dest"),
        "LFTEST_LOG": str(tmp_path / "curl.log"),
        "LFTEST_PROMOTE_LOG": str(tmp_path / "promote.log"),
        "LFTEST_CANDIDATE_LOG": str(tmp_path / "candidate.log"),
        "LF_INSTALL_CLI_ONLY": "1",
        "LF_APPLICATIONS_DIR": str(tmp_path / "Applications"),
        "HOME": str(tmp_path / "home"),
    }


@pytest.fixture
def env(private_env: dict[str, str], tmp_path: Path) -> dict[str, str]:
    # Model an unmapped account so the main path uses only the fixture HOME.
    no_passwd = tmp_path / "no-passwd"
    no_passwd.mkdir()
    fake_id = no_passwd / "id"
    fake_id.write_text("#!/bin/sh\nprintf '%s\\n' __loopflow_installer_test_unmapped_uid__\n")
    fake_id.chmod(0o755)
    return {**private_env, "PATH": f"{no_passwd}:{private_env['PATH']}"}


def test_installer_syntax_is_valid(installer: Path) -> None:
    """Malformed shell would ship a broken installer to every user."""
    result = subprocess.run(["sh", "-n", str(installer)], capture_output=True, text=True)
    assert result.returncode == 0, result.stderr


def test_removed_no_interactive_flag_fails_clearly(installer: Path, env: dict[str, str]) -> None:
    result = _run(installer, ["--no-interactive"], env)
    assert result.returncode != 0
    assert "Unknown option" in result.stderr


@pytest.mark.parametrize("args", [["0.9.9"], ["--version", "0.9.9"], ["--version=0.9.9"]])
def test_version_builds_versioned_url(
    installer: Path, env: dict[str, str], tmp_path: Path, args: list[str]
) -> None:
    result = _run(installer, args, env)
    assert result.returncode == 0, result.stderr
    assert "download/v0.9.9/" in (tmp_path / "curl.log").read_text()


def test_downloaded_candidate_owns_activation(
    installer: Path, env: dict[str, str], tmp_path: Path
) -> None:
    result = _run(installer, [], env)
    assert result.returncode == 0, result.stderr
    promote, schedule = (tmp_path / "promote.log").read_text().splitlines()
    assert promote.split() == [
        "install",
        "promote",
        "--cli-target",
        str(tmp_path / "dest/lf"),
        "--sync-skills",
    ]
    assert schedule == "install schedule"
    assert os.access(tmp_path / "dest/lf", os.X_OK)


def test_latest_release_is_pinned_before_the_archive_download(
    installer: Path, env: dict[str, str], tmp_path: Path
) -> None:
    result = _run(installer, [], env)
    assert result.returncode == 0, result.stderr
    downloads = (tmp_path / "curl.log").read_text()
    assert "/releases/latest" in downloads
    assert "/releases/download/v9.9.9/SHA256SUMS" in downloads
    assert "/releases/download/v9.9.9/lf-" in downloads
    assert "Downloading lf-" in result.stderr
    assert "--progress-bar" not in downloads


def test_terminal_shows_progress_for_both_mac_downloads(
    installer: Path, env: dict[str, str], tmp_path: Path
) -> None:
    Path(env["LF_APPLICATIONS_DIR"]).mkdir()
    master, slave = pty.openpty()
    try:
        subprocess.run(
            ["sh", str(installer), "--version", "0.9.9"],
            env={**env, "LF_INSTALL_CLI_ONLY": "0", "LFTEST_UNAME_SYSTEM": "Darwin"},
            stderr=slave,
            check=True,
        )
    finally:
        os.close(slave)
        os.close(master)
    transfers = [
        line.split()[-1].rsplit("/", 1)[-1]
        for line in (tmp_path / "curl.log").read_text().splitlines()
        if "--progress-bar" in line
    ]
    assert len(transfers) == 2
    assert transfers[0].endswith("apple-darwin.tar.gz")
    assert transfers[1] == "Loopflow.dmg"


def test_digest_mismatch_aborts_before_promotion(
    installer: Path, env: dict[str, str], tmp_path: Path
) -> None:
    result = _run(installer, [], {**env, "LFTEST_BAD_SUMS": "1"})
    assert result.returncode != 0
    assert "Digest mismatch" in result.stderr
    assert not (tmp_path / "promote.log").exists()


def test_macos_release_promotes_the_verified_app_with_the_control_plane(
    installer: Path, env: dict[str, str], tmp_path: Path
) -> None:
    applications = tmp_path / "Applications"
    applications.mkdir()
    app_env = {
        **env,
        "LF_INSTALL_CLI_ONLY": "0",
        "LF_APPLICATIONS_DIR": str(applications),
        "LFTEST_UNAME_SYSTEM": "Darwin",
        "LFTEST_UNAME_ARCH": "arm64",
    }

    result = _run(installer, [], app_env)

    assert result.returncode == 0, result.stderr
    args = (tmp_path / "promote.log").read_text().splitlines()[0].split()
    assert "--app-source" in args
    assert args[args.index("--app-target") + 1] == str(applications / "Loopflow.app")
    assert args[args.index("--legacy-app-target") + 1] == str(applications / "Concerto.app")


def test_missing_version_value_fails_clearly(installer: Path, env: dict[str, str]) -> None:
    result = _run(installer, ["--version"], env)
    assert result.returncode != 0
    assert "--version requires a value" in result.stderr
    assert "Usage:" in result.stderr


def test_unknown_flag_fails_clearly(installer: Path, env: dict[str, str]) -> None:
    result = _run(installer, ["--bogus"], env)
    assert result.returncode != 0
    assert "Unknown option" in result.stderr
    assert "Usage:" in result.stderr


def test_download_failure_aborts_without_cryptic_error(
    installer: Path, env: dict[str, str]
) -> None:
    """A failed download must abort loudly, not leak a confusing `cp` error."""
    result = _run(installer, [], {**env, "LFTEST_CURL_RC": "22"})
    assert result.returncode != 0
    assert "Download failed" in result.stderr
    assert "No such file" not in (result.stdout + result.stderr)


def test_preview_channel_installs_the_newest_release_and_records_it(
    installer: Path, env: dict[str, str], tmp_path: Path
) -> None:
    config = tmp_path / "home/.lf/config.yaml"
    config.parent.mkdir(parents=True)
    config.write_text("repo_root: /src")
    result = _run(installer, ["--channel", "preview"], env)
    assert result.returncode == 0, result.stderr
    assert "/releases/download/v9.10.0-rc.1/lf-" in (tmp_path / "curl.log").read_text()
    assert config.read_text() == "repo_root: /src\nstream: preview\n"


def test_rerun_follows_the_recorded_channel(
    installer: Path, env: dict[str, str], tmp_path: Path
) -> None:
    config = tmp_path / "home/.lf/config.yaml"
    config.parent.mkdir(parents=True)
    config.write_text("stream: preview\n")
    result = _run(installer, [], env)
    assert result.returncode == 0, result.stderr
    assert "/releases/download/v9.10.0-rc.1/" in (tmp_path / "curl.log").read_text()
    result = _run(installer, ["--channel=stable"], env)
    assert result.returncode == 0, result.stderr
    assert config.read_text() == "stream: stable\n"


def test_dev_channel_points_at_lf_install(installer: Path, env: dict[str, str]) -> None:
    result = _run(installer, ["--channel", "dev"], env)
    assert result.returncode != 0
    assert "lf install --dev" in result.stderr


def test_channel_and_version_conflict(installer: Path, env: dict[str, str]) -> None:
    result = _run(installer, ["--channel", "preview", "--version", "0.9.9"], env)
    assert result.returncode != 0
    assert "not both" in result.stderr


@pytest.mark.parametrize("cli_only", ["environment", "flag", None])
def test_existing_app_stays_in_the_update(
    installer: Path, env: dict[str, str], tmp_path: Path, cli_only: str | None
) -> None:
    applications = tmp_path / "Applications"
    (applications / "Loopflow.app").mkdir(parents=True)
    app_env = {
        **env,
        "LF_INSTALL_CLI_ONLY": "1" if cli_only == "environment" else "0",
        "LFTEST_UNAME_SYSTEM": "Darwin",
        "LFTEST_UNAME_ARCH": "arm64",
    }
    result = _run(installer, ["--cli-only"] if cli_only == "flag" else [], app_env)
    assert result.returncode == 0, result.stderr
    notice = "Loopflow.app is part of this install; updating it too"
    assert (notice in result.stdout.splitlines()) == (cli_only is not None)
    args = (tmp_path / "promote.log").read_text().splitlines()[0].split()
    assert args[args.index("--app-target") + 1] == str(applications / "Loopflow.app")
    assert "/Loopflow.dmg" in (tmp_path / "curl.log").read_text()


@pytest.mark.parametrize("cli_only", ["0", "1"])
@pytest.mark.parametrize("explicit", [False, True])
def test_custom_app_destination_survives_updates(
    installer: Path, env: dict[str, str], tmp_path: Path, cli_only: str, explicit: bool
) -> None:
    app = tmp_path / "Custom Tools/Loopflow.app"
    helper = app / "Contents/MacOS/lf"
    helper.parent.mkdir(parents=True)
    helper.write_text("old helper")
    public = tmp_path / "dest/lf"
    public.parent.mkdir()
    # Follow a relative link chain, including directories with spaces.
    public.symlink_to("next")
    (public.parent / "next").symlink_to("../Custom Tools/Loopflow.app/Contents/MacOS/lf")
    destination = tmp_path / "Other Tools" if explicit else app.parent
    destination.mkdir(exist_ok=True)
    result = _run(
        installer,
        [],
        {
            **env,
            "LF_INSTALL_CLI_ONLY": cli_only,
            "LF_APPLICATIONS_DIR": str(destination) if explicit else "",
            "LFTEST_UNAME_SYSTEM": "Darwin",
            "LFTEST_UNAME_ARCH": "arm64",
        },
    )
    assert result.returncode == 0, result.stderr
    assert public.resolve() == destination / "Loopflow.app/Contents/MacOS/lf"
    assert public.read_text() != "old helper"
    assert "warning:" not in result.stderr
    assert "/Loopflow.dmg" in (tmp_path / "curl.log").read_text()


@pytest.mark.parametrize("failure", ["LFTEST_CURL_RC", "LFTEST_PREFLIGHT_RC"])
def test_failed_custom_update_preserves_the_public_selection(
    installer: Path, env: dict[str, str], tmp_path: Path, failure: str
) -> None:
    app = tmp_path / "Custom/Loopflow.app"
    helper = app / "Contents/MacOS/lf"
    helper.parent.mkdir(parents=True)
    helper.write_text("old helper")
    public = tmp_path / "dest/lf"
    public.parent.mkdir()
    public.symlink_to(helper)
    result = _run(
        installer,
        [],
        {
            **env,
            "LF_APPLICATIONS_DIR": "",
            "LFTEST_UNAME_SYSTEM": "Darwin",
            "LFTEST_UNAME_ARCH": "arm64",
            failure: "23",
        },
    )
    assert result.returncode != 0
    assert public.resolve() == helper
    assert public.read_text() == "old helper"


def test_recovery_precedes_custom_destination_discovery(
    installer: Path, env: dict[str, str], tmp_path: Path
) -> None:
    app = tmp_path / "Recovered/Loopflow.app"
    helper = app / "Contents/MacOS/lf"
    helper.parent.mkdir(parents=True)
    helper.write_text("recovered helper")
    public = tmp_path / "dest/lf"
    public.parent.mkdir()
    public.write_text("interrupted selection")
    result = _run(
        installer,
        [],
        {
            **env,
            "LF_APPLICATIONS_DIR": "",
            "LFTEST_UNAME_SYSTEM": "Darwin",
            "LFTEST_UNAME_ARCH": "arm64",
            "LFTEST_RECOVER_APP": str(app),
        },
    )
    assert result.returncode == 0, result.stderr
    assert public.resolve() == helper
    assert helper.read_text() != "recovered helper"


def test_failed_recovery_stops_before_a_new_promotion(
    installer: Path, env: dict[str, str], tmp_path: Path
) -> None:
    result = _run(installer, [], {**env, "LFTEST_RECOVER_RC": "23"})
    assert result.returncode == 23
    assert not (tmp_path / "promote.log").exists()


def test_bootstrap_can_still_install_an_older_published_candidate(
    installer: Path, env: dict[str, str], tmp_path: Path
) -> None:
    result = _run(installer, [], {**env, "LFTEST_OLDER_CANDIDATE": "1"})
    assert result.returncode == 0, result.stderr
    assert (tmp_path / "dest/lf").is_file()
    commands = Path(env["LFTEST_CANDIDATE_LOG"]).read_text().splitlines()
    assert commands[0] == "install preflight --json"
    assert (tmp_path / "promote.log").read_text().splitlines()[-1] == "install schedule"


@pytest.mark.parametrize(
    ("home_selection", "cli_only"),
    [("alternate", True), ("explicit", True), ("alternate", False), ("inherited", True)],
)
def test_private_home_installs_without_running_the_candidate(
    installer: Path,
    private_env: dict[str, str],
    tmp_path: Path,
    home_selection: str,
    cli_only: bool,
) -> None:
    app_helper = Path(private_env["LF_APPLICATIONS_DIR"]) / "Loopflow.app/Contents/MacOS/lf"
    app_helper.parent.mkdir(parents=True)
    app_helper.write_text("existing app helper")
    entry = Path(private_env["LF_INSTALL_DIR"]) / "lf"
    entry.parent.mkdir()
    entry.symlink_to(app_helper)

    lf_home = tmp_path / ("lf-home" if home_selection == "explicit" else "home/.lf")
    args = ["--channel", "preview"]
    if cli_only:
        args.append("--cli-only")
    private_env.update(
        {
            "LF_INSTALL_CLI_ONLY": "0",
            "LFTEST_UNAME_SYSTEM": "Darwin",
            "LFTEST_UNAME_ARCH": "arm64",
        }
    )
    if home_selection == "explicit":
        private_env["LF_HOME"] = str(lf_home)
    if home_selection == "inherited":
        account_home = Path(pwd.getpwuid(os.geteuid()).pw_dir)
        private_env["LF_HOME"] = private_env["LFTEST_MAIN_HOME"] = str(account_home / ".lf")
        # A regression must fail this run before it can write live configuration.
        mkdir = tmp_path / "stub/mkdir"
        mkdir.write_text(
            '#!/bin/sh\nfor arg in "$@"; do\n'
            '  [ "$arg" != "$LFTEST_MAIN_HOME" ] || exit 91\n'
            'done\nexec /bin/mkdir "$@"\n'
        )
        mkdir.chmod(0o755)

    result = _run(installer, args, private_env)

    assert result.returncode == 0, result.stderr
    assert entry.is_file() and not entry.is_symlink()
    assert os.access(entry, os.X_OK)
    assert app_helper.read_text() == "existing app helper"
    assert (lf_home / "config.yaml").read_text() == "stream: preview\n"
    assert f"Run it with LF_HOME={lf_home}" in result.stdout
    assert "Loopflow.dmg" not in Path(private_env["LFTEST_LOG"]).read_text()
    assert not Path(private_env["LFTEST_CANDIDATE_LOG"]).exists()
    if home_selection == "explicit":
        assert not (tmp_path / "home").exists()


def test_private_lf_home_defaults_to_its_own_bin(
    installer: Path, env: dict[str, str], tmp_path: Path
) -> None:
    lf_home = tmp_path / "lf-home"
    private_env = {
        **env,
        "LF_HOME": str(lf_home),
        "LF_INSTALL_DIR": "",
    }

    result = _run(installer, [], private_env)

    assert result.returncode == 0, result.stderr
    assert (lf_home / "bin/lf").is_file()
    assert not (lf_home / "config.yaml").exists()
    assert not Path(private_env["LFTEST_CANDIDATE_LOG"]).exists()


@pytest.mark.parametrize(
    "compatibility",
    [
        '{"kind":"current","frontier":"work_memories"}',
        '{"kind":"behind","applied_frontier":"work_memories","reader_floor":"task_regressed_in"}',
    ],
)
def test_candidate_behind_the_main_store_is_refused_before_recovery(
    installer: Path, env: dict[str, str], compatibility: str
) -> None:
    result = _run(
        installer,
        ["--version", "0.16.0"],
        {
            **env,
            "LF_INSTALL_CLI_ONLY": "0",
            "LFTEST_UNAME_SYSTEM": "Darwin",
            "LFTEST_UNAME_ARCH": "arm64",
            "LFTEST_PREFLIGHT_JSON": (
                '{"candidate":{"latest_known_migration":"account_capacity_revision"},'
                f'"compatibility":{compatibility},'
                '"verdict":{"kind":"promote"}}'
            ),
        },
    )

    assert result.returncode != 0
    assert (
        "store is at work_memories, candidate knows through account_capacity_revision"
        in result.stderr
    )
    assert Path(env["LFTEST_CANDIDATE_LOG"]).read_text() == "install preflight --json\n"
    assert "Loopflow.dmg" not in Path(env["LFTEST_LOG"]).read_text()
    assert not (Path(env["LF_INSTALL_DIR"]) / "lf").exists()


@pytest.mark.parametrize("candidate", ["0.16.9", "0.16.10", "0.16.11"])
def test_replacement_at_the_same_frontier_names_both_builds(
    installer: Path, env: dict[str, str], candidate: str
) -> None:
    entry = Path(env["LF_INSTALL_DIR"]) / "lf"
    entry.parent.mkdir()
    entry.write_text("#!/bin/sh\nprintf '%s\\n' 'lf 0.16.10+abc (build abc on v0.16.0)'\n")
    entry.chmod(0o755)

    result = _run(
        installer,
        ["--version", candidate],
        {
            **env,
            "LFTEST_UNAME_SYSTEM": "Linux",
            "LFTEST_UNAME_ARCH": "aarch64",
            "LFTEST_VERSION": candidate,
            "LFTEST_PREFLIGHT_JSON": (
                '{"candidate":{"latest_known_migration":"work_memories"},'
                '"compatibility":{"kind":"current","frontier":"work_memories"},'
                '"verdict":{"kind":"promote"}}'
            ),
        },
    )

    assert result.returncode == 0, result.stderr
    assert f"replacing 0.16.10+abc (build abc on v0.16.0) with {candidate}" in result.stdout
    assert entry.read_text().startswith("#!/bin/sh\nprintf '%s\\n' \"$*\"")


@pytest.mark.parametrize("args", [["--hold"], []])
def test_hold_reaches_the_downloaded_candidate_before_recovery(
    args: list[str], installer: Path, env: dict[str, str], tmp_path: Path
) -> None:
    if not args:
        env["LF_INSTALL_HOLD"] = "1"
    # Only run a fixture copy with fake downloads, CLI and supervisor commands.
    script = tmp_path / "installer"
    script.write_bytes(installer.read_bytes())
    result = _run(script, ["--version", "9.9.9", *args], env)
    assert result.returncode == 0, result.stderr
    calls = (tmp_path / "candidate.log").read_text().splitlines()
    assert "install recover-switch" not in calls
    assert [call for call in calls if call.startswith("install promote")] == [
        f"install promote --cli-target {tmp_path}/dest/lf --hold --sync-skills"
    ]


@pytest.mark.parametrize("system", ["Darwin", "Linux"])
def test_cutover_uses_the_staged_candidate_and_matching_server(
    system: str, env: dict[str, str], tmp_path: Path
) -> None:
    import hashlib

    runbook = (REPO_ROOT / "docs/dev/cutover-verification.md").read_text()
    step = runbook.split("## 2. Install under a hold")[1].split("```bash\n")[1].split("```")[0]
    target = Path(env["HOME"]) / ".local/bin/lf"
    target.parent.mkdir(parents=True)
    target.write_text("#!/bin/sh\nexit 64\n")  # The old CLI must never choose the build.
    target.chmod(0o755)
    app = tmp_path / "Staged App/Loopflow.app"
    helper = app / "Contents/MacOS/lf"
    helper.parent.mkdir(parents=True)
    helper.write_text('#!/bin/sh\ntest "$*" = "machine doctor"\n')
    helper.chmod(0o755)
    candidate = tmp_path / "Staged CLI"
    candidate.write_text(
        """#!/bin/sh
set -eu
case "$*" in
    'server describe --json') echo '{"x-revision":1234}' ;;
    'machine doctor') exit 0 ;;
    'install promote '*)
        printf '%s\\n' "$@" > "$LFTEST_PROMOTE_LOG"
        mkdir -p "$HOME/.lf"
        touch "$HOME/.lf/verification-hold"
        if [ "$(uname -s)" = Darwin ]; then
            cp "$CANDIDATE_APP/Contents/MacOS/lf" "$CLI_TARGET"
        else
            cp "$0" "$CLI_TARGET"
        fi ;;
    *) exit 65 ;;
esac
"""
    )
    candidate.chmod(0o755)
    destination = tmp_path / "Applications/Loopflow.app"
    env.update(
        LFTEST_UNAME_SYSTEM=system,
        PATH=f"{target.parent}:{env['PATH']}",
        CANDIDATE=str(candidate),
        CLI_TARGET=str(target),
        CANDIDATE_APP=str(app),
        APP_TARGET=str(destination),
    )
    script = tmp_path / "cutover"
    script.write_text(step + '\nprintf "%s %s" "$revision" "$digest"\n')
    result = subprocess.run(["bash", str(script)], capture_output=True, text=True, env=env)
    assert result.returncode == 0, result.stderr
    args = ["install", "promote", "--hold", "--cli-target", str(target), "--sync-skills"]
    if system == "Darwin":
        args.extend(["--app-source", str(app), "--app-target", str(destination)])
    assert (tmp_path / "promote.log").read_text().splitlines() == args
    assert result.stdout == f"1234 {hashlib.sha256(target.read_bytes()).hexdigest()}"
