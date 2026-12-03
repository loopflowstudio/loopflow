import json
import os
import plistlib
import shutil
import stat
import subprocess
import sys
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[2]


def test_main_packages_build_every_green_main_commit_without_deploying():
    main = yaml.load(
        (ROOT / ".github/workflows/main-packages.yml").read_text(), Loader=yaml.BaseLoader
    )
    workflow = yaml.load(
        (ROOT / ".github/workflows/package-build.yml").read_text(), Loader=yaml.BaseLoader
    )

    assert main["name"] == "Packages (main)"
    assert main["on"]["workflow_run"]["workflows"] == ["CI"]
    assert main["on"]["workflow_run"]["branches"] == ["main"]
    packages = main["jobs"]["packages"]
    assert packages["uses"] == "./.github/workflows/package-build.yml"
    assert "workflow_run.conclusion == 'success'" in packages["if"]
    assert "head_sha" in packages["with"]["revision"]
    assert workflow["name"] == "Package build"
    assert set(workflow["on"]) == {"workflow_call"}
    assert "inputs.release_tag" in workflow["env"]["LOOPFLOW_BUILD_PROVENANCE"]
    assert "development" in workflow["env"]["LOOPFLOW_BUILD_PROVENANCE"]
    checkout = workflow["jobs"]["native-packages"]["steps"][0]
    assert checkout["with"]["fetch-depth"] == "0"
    assert workflow["env"]["LOOPFLOW_RELEASE_TAG"] == "${{ inputs.release_tag }}"

    native = workflow["jobs"]["native-packages"]
    assert "needs" not in native
    targets = {entry["target"] for entry in native["strategy"]["matrix"]["include"]}
    assert targets == {
        "aarch64-apple-darwin",
        "x86_64-apple-darwin",
        "x86_64-unknown-linux-gnu",
        "aarch64-unknown-linux-gnu",
    }

    commands = "\n".join(step.get("run", "") for step in native["steps"])
    assert "cargo build --release" in commands
    assert "tar czf" in commands
    assert "package-smoke/lf --version" in commands
    assert "package-smoke/lf --help" in commands
    assert "package-smoke/lf list" in commands
    assert 'test "$(package-smoke/lf --version)" = "lf ${expected}"' in commands

    forbidden = [
        "gh release",
        "R2_",
        "aws s3",
        "cloudflarestorage.com",
        "git push",
        "gh workflow run",
    ]
    assert not any(term in commands for term in forbidden)

    acceptance = workflow["jobs"]["release-acceptance"]
    acceptance_commands = "\n".join(step.get("run", "") for step in acceptance["steps"])
    assert "release_acceptance_recovers_from_a_revoked_selected_account" in acceptance_commands


def test_release_workflow_builds_and_publishes_the_planned_commit():
    release = yaml.load(
        (ROOT / ".github/workflows/release.yml").read_text(), Loader=yaml.BaseLoader
    )
    assert set(release["on"]) == {"workflow_dispatch"}
    assert set(release["on"]["workflow_dispatch"]["inputs"]) == {"candidate", "promote"}
    assert release["permissions"] == {}
    assert release["concurrency"] == {"group": "release", "cancel-in-progress": "false"}

    jobs = release["jobs"]
    assert jobs["plan"]["if"] == "github.ref == 'refs/heads/main'"
    assert jobs["test"]["needs"] == "plan"
    assert jobs["build"]["needs"] == ["plan", "test"]
    assert jobs["build"]["with"] == {
        "release_tag": "${{ needs.plan.outputs.tag }}",
        "revision": "${{ needs.plan.outputs.commit }}",
        "run_acceptance": "false",
    }
    assert jobs["sign"]["needs"] == ["plan", "build"]
    assert jobs["sign"]["environment"]["name"] == "signing"
    assert jobs["sign"]["steps"][0]["with"]["ref"] == "${{ needs.plan.outputs.commit }}"
    assert jobs["sign"]["env"]["LOOPFLOW_RELEASE_TAG"] == "${{ needs.plan.outputs.tag }}"
    assert jobs["publish"]["needs"] == ["plan", "sign"]
    assert jobs["publish"]["environment"]["name"] == "release"
    assert jobs["publish"]["permissions"] == {"contents": "write"}
    assert all(
        job["permissions"] == {"contents": "read"}
        for name, job in jobs.items()
        if name != "publish"
    )
    steps = jobs["publish"]["steps"]
    commands = "\n".join(step.get("run", "") for step in steps)
    assert commands.index("ci_release.py stage") < commands.index("ci_release.py publish")
    assert commands.index("ci_release.py publish") < commands.index("ci_release.py verify")
    stage = next(step for step in steps if "ci_release.py stage" in step.get("run", ""))
    assert stage["env"] == {"GH_TOKEN": "${{ github.token }}"}


def test_release_checks_a_candidate_after_another_migration_merges(tmp_path):
    release = yaml.load(
        (ROOT / ".github/workflows/release.yml").read_text(), Loader=yaml.BaseLoader
    )
    checks = next(
        step["run"]
        for step in release["jobs"]["test"]["steps"]
        if step.get("name") == "Check migrations and third-party inventory"
    )

    def git(*args):
        return subprocess.check_output(
            ["git", "-c", "user.name=Test", "-c", "user.email=test@example.com", *args],
            cwd=tmp_path,
            text=True,
        ).strip()

    migrations = tmp_path / "rust/loopflow-storage/src/migrations"
    migrations.mkdir(parents=True)
    scripts = tmp_path / "scripts"
    scripts.mkdir()
    shutil.copyfile(ROOT / "scripts/check_migrations.py", scripts / "check_migrations.py")
    (scripts / "third_party.py").write_text("pass\n")
    (tmp_path / "pyproject.toml").write_text('[project]\nname = "fixture"\nversion = "0.0.0"\n')
    subprocess.run(["uv", "lock", "--offline"], cwd=tmp_path, check=True, capture_output=True)
    git("init", "-q", "-b", "main")
    (migrations / "first.sql").write_text("CREATE TABLE first(id INTEGER PRIMARY KEY);\n")
    git("add", ".")
    git("commit", "-qm", "candidate")
    candidate = git("rev-parse", "HEAD")
    (migrations / "second.sql").write_text("CREATE TABLE second(id INTEGER PRIMARY KEY);\n")
    git("add", ".")
    git("commit", "-qm", "new migration on main")
    git("update-ref", "refs/remotes/origin/main", "HEAD")
    git("checkout", "--detach", candidate)

    result = subprocess.run(
        ["bash", "-ec", checks], cwd=tmp_path, text=True, capture_output=True, check=True
    )

    assert "no unmerged migration" in result.stdout


def test_website_deploy_waits_for_a_successful_promotion():
    release = yaml.load(
        (ROOT / ".github/workflows/release.yml").read_text(), Loader=yaml.BaseLoader
    )
    website = yaml.load(
        (ROOT / ".github/workflows/website-deploy.yml").read_text(), Loader=yaml.BaseLoader
    )
    assert website["on"]["workflow_run"] == {
        "workflows": [release["name"]],
        "types": ["completed"],
        "branches": ["main"],
    }
    job = website["jobs"]["deploy"]
    assert "github.ref == 'refs/heads/main'" in job["if"]
    assert "github.event.workflow_run.conclusion == 'success'" in job["if"]
    assert "github.event.workflow_run.display_title == 'Promote release'" in job["if"]
    assert "inputs.promote != '' && 'Promote release'" in release["run-name"]
    assert job["environment"]["name"] == "website"
    assert job["steps"][2]["with"]["ref"] == "refs/tags/${{ steps.latest.outputs.tag }}"
    assert job["steps"][3]["run"] == "git -C site-source merge-base --is-ancestor HEAD origin/main"


def test_telemetry_bootstrap_has_no_release_credentials():
    config = yaml.safe_load((ROOT / ".lf/config.yaml").read_text())
    assert "crons" not in config
    assert "publisher" not in config["release"]["targets"]["default"]
    assert not (ROOT / ".lf/graphs/release-run.yaml").exists()
    assert not (ROOT / "scripts/publish_release.py").exists()

    bootstrap = (ROOT / "scripts/bootstrap-cron-host.sh").read_text()
    for old_path in ("loopflow-release-publisher", "release-run", "doppler", "DOPPLER_TOKEN"):
        assert old_path not in bootstrap


LOCAL_MACHINE = "home_local"
HOST_TOOLS = ("claude",)


def _executable(path: Path, body: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("#!/bin/sh\n" + body)
    path.chmod(path.stat().st_mode | stat.S_IXUSR)


def _cron_host(
    tmp_path: Path, wave_machine: dict | None, system: str = "Linux"
) -> tuple[Path, dict]:
    """A main checkout and HOME with an installed lf gate and fake host tools."""
    root = tmp_path.resolve()
    repo = root / "loopflow"
    repo.mkdir()
    subprocess.run(["git", "init", "-q"], cwd=repo, check=True)
    (repo / "scripts").mkdir()
    shutil.copy(ROOT / "scripts/bootstrap-cron-host.sh", repo / "scripts")

    home = root / "home"
    status = {"wave": {"name": "infrastructure", "machine": wave_machine}}
    (home / "wave-status.json").parent.mkdir(parents=True)
    (home / "wave-status.json").write_text(json.dumps(status))
    _executable(
        home / ".lf-machine/install/gates/1/lf",
        f"""case "$1 $2" in
  "machine id") echo {LOCAL_MACHINE} ;;
  "wave status") cat "$HOME/wave-status.json" ;;
  "--wave infrastructure") echo "$@" >> "$HOME/ran" ;;
esac
""",
    )
    # A development build earlier on PATH, in a directory with a space.
    tools = root / "Loopflow Dev.app/bin"
    _executable(tools / "lf", "exit 1\n")
    for tool in HOST_TOOLS:
        _executable(tools / tool, "exit 0\n")
    _executable(tools / "uname", f"echo {system}\n")
    _executable(
        tools / "crontab",
        # Like crontab, read the whole table before replacing it.
        'if [ "$1" = -l ]; then cat "$HOME/crontab"; '
        'else table="$(cat)"; printf "%s\\n" "$table" > "$HOME/crontab"; fi\n',
    )
    # A gui domain: kickstart runs the job's program as launchd would and
    # print reports how it exited.
    _executable(
        tools / "launchctl",
        """echo "$*" >> "$HOME/launchctl"
case "$1" in
  bootstrap) cp "$3" "$HOME/loaded-${3##*/}" ;;
  kickstart)
    label="${3##*/}"
    program="$(grep -o '<string>[^<]*\\.sh</string>' "$HOME/loaded-$label.plist" |
      sed 's/<[^>]*>//g')"
    /bin/sh "$program"; echo "$?" > "$HOME/exit-$label" ;;
  print)
    label="${2##*/}"
    [ -e "$HOME/loaded-$label.plist" ] || exit 113
    if [ -e "$HOME/exit-$label" ]; then
      printf '\\tstate = not running\\n\\tlast exit code = %s\\n' "$(cat "$HOME/exit-$label")"
    else
      printf '\\tstate = not running\\n\\tlast exit code = (never exited)\\n'
    fi ;;
esac
""",
    )
    for tool in ("jq", "git"):
        os.symlink(shutil.which(tool), tools / tool)
    (home / "crontab").write_text(
        "*/5 * * * * unrelated-job\n"
        "0 9 * * * /bin/sh old.sh # loopflow:infrastructure:telemetry-daily\n"
        "0 10 * * * /bin/sh old.sh # loopflow:infrastructure:release-run\n"
    )

    env = {
        "HOME": str(home),
        # A host PATH longer than the 999 bytes cron reads of a command, in
        # components under NAME_MAX: glibc's execvp stops at ENAMETOOLONG.
        "PATH": f"{tools}:{root.joinpath(*['p' * 250] * 6)}:/usr/bin:/bin",
        "LF_HOME": str(home / ".lf"),
        "TMPDIR": str(root),
    }
    return repo, env


def _bootstrap(repo: Path, env: dict) -> subprocess.CompletedProcess:
    return subprocess.run(
        ["bash", "scripts/bootstrap-cron-host.sh", "infrastructure"],
        cwd=repo,
        env=env,
        capture_output=True,
        text=True,
    )


def test_cron_bootstrap_installs_jobs_for_a_wave_running_on_its_local_default(tmp_path):
    repo, env = _cron_host(tmp_path, wave_machine=None)

    result = _bootstrap(repo, env)

    assert result.returncode == 0, result.stdout + result.stderr
    assert "no Machine default; it runs on this Machine" in result.stdout
    home = Path(env["HOME"])
    crontab = (home / "crontab").read_text().splitlines()
    assert crontab[0] == "*/5 * * * * unrelated-job"
    jobs = {line.split("# loopflow:infrastructure:")[1]: line for line in crontab[1:]}
    assert len(jobs) == 1
    assert jobs["telemetry-daily"].startswith("0 9 * * * ")

    # cron hands sh the first 999 bytes of the command; it runs the wrapper,
    # which runs the installed gate, not PATH's lf.
    (home / "ran").unlink()
    command = jobs["telemetry-daily"].split(" ", 5)[5][:999]
    assert command.startswith("/bin/sh ")
    subprocess.run(["/bin/sh", "-c", command], env={}, check=True)
    assert (home / "ran").read_text() == "--wave infrastructure --batch graph telemetry-daily\n"


def test_cron_bootstrap_schedules_macos_jobs_in_the_login_session(tmp_path):
    repo, env = _cron_host(tmp_path, wave_machine=None, system="Darwin")

    result = _bootstrap(repo, env)

    assert result.returncode == 0, result.stdout + result.stderr
    home = Path(env["HOME"])
    # cron's lines for the Wave give way; unrelated entries stay.
    assert (home / "crontab").read_text() == "*/5 * * * * unrelated-job\n"
    agents = home / "Library/LaunchAgents"
    (plist,) = agents.glob("*.plist")
    assert plist.name == "loopflow.cron.infrastructure.telemetry-daily.plist"
    schedule = plistlib.loads(plist.read_bytes())
    assert schedule["StartCalendarInterval"] == {"Hour": 9, "Minute": 0}
    assert schedule["ProgramArguments"] == [
        "/bin/sh",
        str(repo / ".lf/cron/infrastructure.telemetry-daily.sh"),
    ]
    uid = os.getuid()
    calls = (home / "launchctl").read_text()
    assert f"bootstrap gui/{uid} " in calls
    # The bootstrap's telemetry run went through launchd, not the shell.
    assert f"kickstart -k gui/{uid}/loopflow.cron.infrastructure.telemetry-daily" in calls
    assert (home / "ran").read_text() == "--wave infrastructure --batch graph telemetry-daily\n"


def test_cron_bootstrap_loads_no_macos_agent_until_the_wave_leaves_crontab(tmp_path):
    repo, env = _cron_host(tmp_path, wave_machine=None, system="Darwin")
    home = Path(env["HOME"])
    # macOS refused, or a permission prompt went unanswered and was stopped.
    crontab = Path(env["PATH"].split(":")[0]) / "crontab"
    crontab.write_text(crontab.read_text().replace('else table="$(cat)";', "else exit 1;"))

    result = _bootstrap(repo, env)

    assert result.returncode != 0
    assert "loopflow:infrastructure:telemetry-daily" in (home / "crontab").read_text()
    assert not (home / "launchctl").exists()
    assert not list((home / "Library/LaunchAgents").glob("*.plist"))


def test_cron_bootstrap_fails_a_red_launchd_telemetry_run(tmp_path):
    repo, env = _cron_host(tmp_path, wave_machine=None, system="Darwin")
    gate = Path(env["HOME"]) / ".lf-machine/install/gates/1/lf"
    gate.write_text(gate.read_text().replace('>> "$HOME/ran" ;;', '>> "$HOME/ran"; exit 3 ;;'))

    result = _bootstrap(repo, env)

    assert result.returncode == 1
    assert "the telemetry run is red" in result.stderr


def test_cron_bootstrap_refuses_a_line_cron_would_truncate(tmp_path):
    # A checkout path near macOS's 1,024-byte limit leaves no room in the line.
    deep = tmp_path.resolve()
    while len(str(deep / "loopflow")) < 930:
        deep /= "d" * min(200, 930 - len(str(deep / "loopflow")))
    deep.mkdir(parents=True)
    repo, env = _cron_host(deep, wave_machine=None)
    before = (Path(env["HOME"]) / "crontab").read_text()

    result = _bootstrap(repo, env)

    assert result.returncode == 1
    assert "cron runs only the first 999" in result.stderr
    assert (Path(env["HOME"]) / "crontab").read_text() == before


def test_cron_bootstrap_accepts_a_wave_placed_on_this_machine(tmp_path):
    repo, env = _cron_host(tmp_path, wave_machine={"id": LOCAL_MACHINE, "route": "local"})

    result = _bootstrap(repo, env)

    assert result.returncode == 0, result.stdout + result.stderr
    assert "is placed on this Machine" in result.stdout


def test_cron_bootstrap_leaves_the_crontab_alone_for_a_wave_placed_elsewhere(tmp_path):
    repo, env = _cron_host(tmp_path, wave_machine={"id": "home_mini", "route": "mini"})
    before = (Path(env["HOME"]) / "crontab").read_text()

    result = _bootstrap(repo, env)

    assert result.returncode == 1
    assert "placed on Machine home_mini" in result.stderr
    assert (Path(env["HOME"]) / "crontab").read_text() == before


def test_release_installer_uses_the_promotion_boundary_to_activate_the_binary():
    installer = (ROOT / "release/install.sh").read_text()

    assert '"$src" install promote \\' in installer
    assert '--cli-target "$dst"' in installer
    assert 'mv -f "$tmp" "$dst"' not in installer


def test_loopflow_ui_gate_keeps_mac_test_runners_signed():
    ci = (ROOT / ".github/workflows/macos.yml").read_text()
    ci_build = (ROOT / "scripts/build_xcode_ci.py").read_text()
    test_script = (ROOT / "scripts/test.py").read_text()
    screenshot_script = (ROOT / "scripts/generate_screenshots.py").read_text()

    for text in (ci, ci_build, test_script, screenshot_script):
        assert "CODE_SIGNING_ALLOWED=NO" not in text
        assert "CODE_SIGNING_REQUIRED=NO" not in text

    assert "uv run python scripts/build_xcode_ci.py" in ci
    assert '"CODE_SIGN_IDENTITY=-"' in ci_build
    assert '"CODE_SIGN_IDENTITY=-"' in test_script
    assert '"CODE_SIGN_IDENTITY=-"' in screenshot_script
    assert "-disableAutomaticPackageResolution" in ci_build


def test_changed_aware_runner_includes_ci_static_checks():
    result = subprocess.run(
        [
            sys.executable,
            str(ROOT / "scripts/test.py"),
            "--list",
            "--rust",
            "--swift",
            "--base",
            "HEAD",
        ],
        cwd=ROOT,
        check=True,
        text=True,
        capture_output=True,
    )

    assert "cargo fmt --all -- --check" in result.stdout
    assert "cargo clippy --all-targets --jobs 4 -- -D warnings" in result.stdout
    assert "LOOPFLOW_TEST_LF=" in result.stdout
    assert "nextest run --all" in result.stdout or "test --all" in result.stdout
    assert "uv run python scripts/check_swift_multiplatform_boundaries.py" in result.stdout

    full = subprocess.run(
        [
            sys.executable,
            str(ROOT / "scripts/test.py"),
            "--list",
            "--all",
            "--base",
            "HEAD",
        ],
        cwd=ROOT,
        check=True,
        text=True,
        capture_output=True,
    )
    assert "scripts/test_network.py uv run --no-sync pytest python/tests/" in full.stdout
    assert "python/tests/test_release_automation.py" not in full.stdout.split("Plan:", 1)[1]
