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


def _workflow(name: str) -> dict:
    path = ROOT / ".github/workflows" / f"{name}.yml"
    return yaml.load(path.read_text(), Loader=yaml.BaseLoader)


def test_main_packages_build_every_green_main_commit_without_deploying():
    main = _workflow("main-packages")
    workflow = _workflow("package-build")

    assert main["name"] == "Packages (main)"
    assert main["on"]["workflow_run"]["workflows"] == ["CI"]
    assert main["on"]["workflow_run"]["branches"] == ["main"]
    assert set(main["jobs"]) == {"packages"}
    packages = main["jobs"]["packages"]
    assert packages["uses"] == "./.github/workflows/package-build.yml"
    assert "workflow_run.conclusion == 'success'" in packages["if"]
    assert "head_sha" in packages["with"]["revision"]
    assert workflow["name"] == "Package build"
    assert set(workflow["on"]) == {"workflow_call"}
    assert workflow["on"]["workflow_call"]["inputs"] == {
        "release_tag": {"required": "false", "type": "string"},
        "revision": {"required": "true", "type": "string"},
    }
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
    assert "cargo build --release --locked" in commands
    assert "tar czf" in commands
    assert "package-smoke/lf --version" in commands
    assert "package-smoke/lf --help" in commands
    assert "package-smoke/lf skill ls" in commands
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

    acceptance = workflow["jobs"]["acceptance"]
    assert acceptance["if"] == "inputs.release_tag == ''"
    acceptance_commands = "\n".join(step.get("run", "") for step in acceptance["steps"])
    assert "cargo test --locked" in acceptance_commands
    assert "agent::tests::a_revoked_login_skips_its_providers_models_and_says_to_sign_in" in (
        acceptance_commands
    )


def test_package_cargo_commands_use_the_checked_in_lockfile() -> None:
    for job in _workflow("package-build")["jobs"].values():
        for step in job["steps"]:
            for line in step.get("run", "").splitlines():
                if line.lstrip().startswith("cargo "):
                    assert "--locked" in line.partition(" -- ")[0].split(), line


def test_shared_app_build_bundles_the_native_package_and_uses_the_planned_revision():
    workflow = _workflow("package-build")
    desktop = workflow["jobs"]["desktop-app"]

    assert desktop["needs"] == "native-packages"
    assert desktop["environment"]["name"] == "signing"
    assert desktop["steps"][0]["with"] == {
        "ref": "${{ inputs.revision }}",
        "fetch-depth": "0",
        "persist-credentials": "false",
    }
    downloads = [
        step["with"]
        for step in desktop["steps"]
        if step.get("uses", "").startswith("actions/download-artifact@")
    ]
    assert downloads == [{"name": "lf-aarch64-apple-darwin", "path": "package"}]
    commands = "\n".join(step.get("run", "") for step in desktop["steps"])
    assert 'LF_RELEASE_BINARY="$PWD/package/lf" uv run --locked' in commands
    assert "xcrun stapler validate swift/dist/Loopflow.dmg" in commands
    assert any(step.get("with", {}).get("name") == "Loopflow-dmg" for step in desktop["steps"])


def test_release_workflow_builds_and_publishes_the_planned_commit():
    release = _workflow("release")
    assert set(release["on"]) == {"workflow_dispatch"}
    assert set(release["on"]["workflow_dispatch"]["inputs"]) == {
        "candidate",
        "ref",
        "promote",
        "final",
    }
    assert " ".join(release["run-name"].split()) == (
        "${{ inputs.promote != '' && format('Promote {0}', inputs.promote) || "
        "inputs.final != '' && format('Cut {0} final', inputs.final) || "
        "format('Cut {0} candidate', inputs.candidate) }}"
    )
    assert release["permissions"] == {}
    assert release["concurrency"] == {"group": "release", "cancel-in-progress": "false"}

    jobs = release["jobs"]
    assert set(jobs) == {"plan", "build", "publish", "website"}
    assert jobs["plan"]["if"] == "github.ref == 'refs/heads/main'"
    assert jobs["plan"]["permissions"] == {"actions": "read", "contents": "read"}
    planner = next(step for step in jobs["plan"]["steps"] if step.get("id") == "plan")
    assert planner["env"]["RELEASE_REF"] == "${{ inputs.ref }}"
    assert planner["env"]["FINAL"] == "${{ inputs.final }}"
    assert jobs["build"]["needs"] == "plan"
    assert jobs["build"]["uses"] == "./.github/workflows/package-build.yml"
    assert jobs["build"]["permissions"] == {"contents": "read"}
    packages = _workflow("package-build")
    secrets = packages["on"]["workflow_call"]["secrets"]
    assert jobs["build"]["secrets"] == {name: f"${{{{ secrets.{name} }}}}" for name in secrets}
    assert jobs["build"]["with"] == {
        "release_tag": "${{ needs.plan.outputs.tag }}",
        "revision": "${{ needs.plan.outputs.commit }}",
    }
    assert jobs["publish"]["needs"] == ["plan", "build"]
    assert jobs["publish"]["environment"]["name"] == "release"
    assert jobs["publish"]["permissions"] == {"contents": "write"}
    steps = jobs["publish"]["steps"]
    commands = "\n".join(step.get("run", "") for step in steps)
    assert commands.index("ci_release.py stage") < commands.index("ci_release.py publish")
    assert commands.index("ci_release.py publish") < commands.index("ci_release.py verify")
    stage = next(step for step in steps if "ci_release.py stage" in step.get("run", ""))
    assert stage["env"] == {"GH_TOKEN": "${{ github.token }}"}


def test_website_deploy_uses_the_tag_supplied_by_both_triggers():
    release = _workflow("release")
    website = _workflow("website-deploy")
    assert set(website["on"]) == {"workflow_call", "workflow_dispatch"}
    assert website["on"]["workflow_call"]["inputs"] == {
        "tag": {"required": "true", "type": "string"},
        "only_if_latest": {"type": "boolean", "default": "false"},
    }
    dispatch_inputs = website["on"]["workflow_dispatch"]["inputs"]
    assert set(dispatch_inputs) == {"tag"}
    assert dispatch_inputs["tag"]["required"] == "true"
    assert dispatch_inputs["tag"]["type"] == "string"
    caller = release["jobs"]["website"]
    assert caller["needs"] == ["plan", "publish"]
    assert caller["if"] == "${{ !contains(needs.plan.outputs.tag, '-rc.') }}"
    assert caller["uses"] == "./.github/workflows/website-deploy.yml"
    assert caller["with"] == {"tag": "${{ needs.plan.outputs.tag }}", "only_if_latest": "true"}
    assert caller["secrets"] == {"FLY_API_TOKEN": "${{ secrets.FLY_API_TOKEN }}"}
    job = website["jobs"]["deploy"]
    assert job["if"] == "github.ref == 'refs/heads/main'"
    assert job["environment"]["name"] == "website"
    assert job["steps"][1]["with"]["ref"] == "refs/tags/${{ inputs.tag }}"
    assert job["steps"][2]["run"] == "git -C site-source merge-base --is-ancestor HEAD origin/main"
    assert job["steps"][-2]["env"]["TAG"] == "${{ inputs.tag }}"
    assert job["steps"][-1]["env"]["TAG"] == "${{ inputs.tag }}"
    assert job["steps"][-2]["env"]["ONLY_IF_LATEST"] == "${{ inputs.only_if_latest }}"
    assert job["steps"][-1]["if"] == "steps.cli.outputs.ready == 'true'"


def test_telemetry_bootstrap_has_no_release_credentials():
    config = yaml.safe_load((ROOT / ".lf/config.yaml").read_text())
    assert "crons" not in config
    assert "release" not in config
    assert not (ROOT / ".lf/graphs/release-run.yaml").exists()
    assert not (ROOT / "scripts/publish_release.py").exists()

    bootstrap = (ROOT / "scripts/bootstrap-cron-host.sh").read_text()
    for old_path in ("loopflow-release-publisher", "release-run", "doppler", "DOPPLER_TOKEN"):
        assert old_path not in bootstrap


LOCAL_MACHINE = "home_local"


def _executable(path: Path, body: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("#!/bin/sh\n" + body)
    path.chmod(path.stat().st_mode | stat.S_IXUSR)


def _cron_host(
    tmp_path: Path,
    wave_machine: str | None,
    system: str = "Linux",
) -> tuple[Path, dict]:
    """A main checkout and HOME with an installed lf gate and fake host tools."""
    root = tmp_path.resolve()
    repo = root / "loopflow"
    repo.mkdir()
    subprocess.run(["git", "init", "-q"], cwd=repo, check=True)
    (repo / "scripts").mkdir()
    shutil.copy(ROOT / "scripts/bootstrap-cron-host.sh", repo / "scripts")

    home = root / "home"
    home.mkdir()
    (home / "machine-tasks.json").write_text(json.dumps({"value": wave_machine}))
    _executable(
        home / ".lf-machine/install/gates/1/lf",
        f"""case "$*" in
  --version) echo lf fixture ;;
  "machine id") echo {LOCAL_MACHINE} ;;
  "--work infrastructure config explain machine.tasks --json") cat "$HOME/machine-tasks.json" ;;
  "--work infrastructure -b run standalone telemetry-daily") echo "$@" >> "$HOME/ran" ;;
  *) echo "unexpected lf arguments: $*" >&2; exit 2 ;;
esac
""",
    )
    # A development build earlier on PATH, in a directory with a space.
    tools = root / "Loopflow Dev.app/bin"
    _executable(tools / "lf", "exit 1\n")
    _executable(tools / "claude", "exit 0\n")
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
    assert (home / "ran").read_text() == "--work infrastructure -b run standalone telemetry-daily\n"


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
    assert (home / "ran").read_text() == "--work infrastructure -b run standalone telemetry-daily\n"


def test_cron_bootstrap_loads_no_macos_agent_until_the_wave_leaves_crontab(tmp_path):
    repo, env = _cron_host(tmp_path, wave_machine=None, system="Darwin")
    home = Path(env["HOME"])
    wrapper = repo / ".lf/cron/infrastructure.telemetry-daily.sh"
    _executable(wrapper, "echo still scheduled by cron\n")
    original = wrapper.read_bytes()
    # macOS refused, or a permission prompt went unanswered and was stopped.
    crontab = Path(env["PATH"].split(":")[0]) / "crontab"
    crontab.write_text(crontab.read_text().replace('else table="$(cat)";', "else exit 1;"))

    result = _bootstrap(repo, env)

    assert result.returncode != 0
    assert "loopflow:infrastructure:telemetry-daily" in (home / "crontab").read_text()
    assert not (home / "launchctl").exists()
    assert not list((home / "Library/LaunchAgents").glob("*.plist"))
    assert wrapper.read_bytes() == original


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
    repo, env = _cron_host(tmp_path, wave_machine=LOCAL_MACHINE)

    result = _bootstrap(repo, env)

    assert result.returncode == 0, result.stdout + result.stderr
    assert "is placed on this Machine" in result.stdout


def test_cron_bootstrap_leaves_the_crontab_alone_for_a_wave_placed_elsewhere(tmp_path):
    repo, env = _cron_host(tmp_path, wave_machine="home_mini")
    before = (Path(env["HOME"]) / "crontab").read_text()

    result = _bootstrap(repo, env)

    assert result.returncode == 1
    assert "placed on Machine home_mini" in result.stderr
    assert (Path(env["HOME"]) / "crontab").read_text() == before


def test_cron_bootstrap_does_not_treat_a_bad_config_read_as_unset(tmp_path):
    repo, env = _cron_host(tmp_path, wave_machine=None)
    home = Path(env["HOME"])
    before = (home / "crontab").read_bytes()
    (home / "machine-tasks.json").write_text("{}")

    result = _bootstrap(repo, env)

    assert result.returncode != 0
    assert "expected a Machine ID or null" in result.stderr
    assert (home / "crontab").read_bytes() == before
    assert not (repo / ".lf/cron").exists()


def test_loopflow_ui_gate_keeps_mac_test_runners_signed():
    ci = (ROOT / ".github/workflows/macos.yml").read_text()
    ci_build = (ROOT / "scripts/build_xcode_ci.py").read_text()
    test_script = (ROOT / "scripts/test.py").read_text()

    for text in (ci, ci_build, test_script):
        assert "CODE_SIGNING_ALLOWED=NO" not in text
        assert "CODE_SIGNING_REQUIRED=NO" not in text

    assert "uv run python scripts/build_xcode_ci.py" in ci
    assert '"CODE_SIGN_IDENTITY=-"' in ci_build
    assert '"CODE_SIGN_IDENTITY=-"' in test_script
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
