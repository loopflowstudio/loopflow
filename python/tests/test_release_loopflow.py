from __future__ import annotations

import importlib.util
import json
import plistlib
import shlex
import shutil
import subprocess
import sys
from pathlib import Path

import pytest

SCRIPTS_DIR = Path(__file__).resolve().parents[2] / "scripts"
SCRIPT_PATH = SCRIPTS_DIR / "release-loopflow.py"
MODULE_NAME = "_release_loopflow_script_module"
spec = importlib.util.spec_from_file_location(MODULE_NAME, SCRIPT_PATH)
if spec is None or spec.loader is None:
    raise RuntimeError(f"failed to load module spec from {SCRIPT_PATH}")
release_loopflow = importlib.util.module_from_spec(spec)
sys.path.insert(0, str(SCRIPTS_DIR))
try:
    sys.modules[MODULE_NAME] = release_loopflow
    spec.loader.exec_module(release_loopflow)
finally:
    sys.path.pop(0)
check_desktop_launch = sys.modules["check_desktop_launch"]


def test_release_bundle_carries_the_cli(monkeypatch: pytest.MonkeyPatch, tmp_path: Path) -> None:
    release_dir = tmp_path / "release"
    release_dir.mkdir()
    for name in ("lf",):
        (release_dir / name).write_bytes(f"release-{name}".encode())
    app_macos_dir = tmp_path / "Loopflow.app/Contents/MacOS"
    app_macos_dir.mkdir(parents=True)
    monkeypatch.setenv("LF_RELEASE_BINARY", str(release_dir / "lf"))

    release_loopflow._copy_bundled_tools(app_macos_dir)

    assert (app_macos_dir / "lf").read_bytes() == b"release-lf"
    assert not (app_macos_dir / "lfd").exists()
    agent = plistlib.loads(
        (app_macos_dir.parent / "Library/LaunchAgents/com.loopflow.server.plist").read_bytes()
    )
    assert agent["BundleProgram"] == "Contents/MacOS/lf"
    assert agent["ProgramArguments"] == ["lf", "server", "run"]
    legacy = plistlib.loads(
        (app_macos_dir.parent / "Library/LaunchAgents/com.loopflow.machine.plist").read_bytes()
    )
    assert legacy["Label"] == "com.loopflow.machine"
    assert legacy["ProgramArguments"] == ["lf", "machine", "service", "run"]


def test_local_release_stops_if_locked_cli_build_fails(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    def fail_build(cmd: list[str], **kwargs: object) -> subprocess.CompletedProcess:
        assert cmd == ["cargo", "build", "--release", "--locked", "--bin", "lf"]
        return subprocess.CompletedProcess(cmd, 1)

    monkeypatch.delenv("LF_RELEASE_BINARY", raising=False)
    monkeypatch.setattr(release_loopflow.subprocess, "run", fail_build)

    with pytest.raises(RuntimeError, match="Failed to build bundled control binaries"):
        release_loopflow._copy_bundled_tools(tmp_path / "Contents/MacOS")


def _write_test_app(app_path: Path, script: str) -> None:
    app_macos_dir = app_path / "Contents" / "MacOS"
    app_macos_dir.mkdir(parents=True)
    with (app_path / "Contents" / "Info.plist").open("wb") as file:
        plistlib.dump(
            {"CFBundleExecutable": "Loopflow", "CFBundleIdentifier": "com.loopflow.mac"}, file
        )
    executable = app_macos_dir / "Loopflow"
    executable.write_text("#!/bin/sh\nset -eu\n" + script)
    executable.chmod(0o755)


@pytest.fixture
def unsigned_check(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(release_loopflow, "_codesign_app", lambda *args, **kwargs: 0)


def _check(app_path: Path, build_dir: Path) -> None:
    release_loopflow._verify_app_resource_self_containment(
        app_path, build_dir, "Developer ID Application: Test", Path("Loopflow.entitlements")
    )


def test_resource_check_launches_a_copy_under_its_own_bundle_id(
    tmp_path: Path, unsigned_check: None
) -> None:
    build_dir = tmp_path / "build"
    (build_dir / "LoopflowSwift_LoopflowDesign.bundle").mkdir(parents=True)
    app_path = tmp_path / "Loopflow.app"
    observed = tmp_path / "launched-Info.plist"
    _write_test_app(
        app_path,
        f'cp "$(dirname "$0")/../Info.plist" {shlex.quote(str(observed))}\n'
        'printf snapshot > "$LOOPFLOW_UI_TEST_SNAPSHOT_PATH"\n',
    )

    _check(app_path, build_dir)

    launched = plistlib.loads(observed.read_bytes())
    shipped = plistlib.loads((app_path / "Contents" / "Info.plist").read_bytes())
    assert launched["CFBundleIdentifier"] == "com.loopflow.mac.release-check"
    assert shipped["CFBundleIdentifier"] == "com.loopflow.mac"


def test_resource_check_hides_then_restores_build_resources(
    tmp_path: Path, unsigned_check: None
) -> None:
    build_dir = tmp_path / "build"
    build_bundle = build_dir / "LoopflowSwift_LoopflowDesign.bundle"
    build_bundle.mkdir(parents=True)
    app_path = tmp_path / "Loopflow.app"
    quoted_bundle = shlex.quote(str(build_bundle))
    _write_test_app(
        app_path,
        f'test ! -e {quoted_bundle}\nprintf snapshot > "$LOOPFLOW_UI_TEST_SNAPSHOT_PATH"\n',
    )

    _check(app_path, build_dir)

    assert build_bundle.is_dir()


def test_resource_check_rejects_a_build_dependent_app(tmp_path: Path, unsigned_check: None) -> None:
    build_dir = tmp_path / "build"
    build_bundle = build_dir / "LoopflowSwift_LoopflowDesign.bundle"
    build_bundle.mkdir(parents=True)
    app_path = tmp_path / "Loopflow.app"
    quoted_bundle = shlex.quote(str(build_bundle))
    _write_test_app(
        app_path,
        f'test -e {quoted_bundle}\nprintf snapshot > "$LOOPFLOW_UI_TEST_SNAPSHOT_PATH"\n',
    )

    with pytest.raises(RuntimeError, match="App exited 1 from -ui-test-mode"):
        _check(app_path, build_dir)

    assert build_bundle.is_dir()


def test_resource_check_requires_a_rendered_snapshot(tmp_path: Path, unsigned_check: None) -> None:
    build_dir = tmp_path / "build"
    build_bundle = build_dir / "LoopflowSwift_LoopflowDesign.bundle"
    build_bundle.mkdir(parents=True)
    app_path = tmp_path / "Loopflow.app"
    _write_test_app(app_path, "exit 0\n")

    with pytest.raises(RuntimeError, match="without writing its -ui-test-mode snapshot"):
        _check(app_path, build_dir)

    assert build_bundle.is_dir()


def test_resource_check_reports_a_hung_app(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path, unsigned_check: None
) -> None:
    build_dir = tmp_path / "build"
    (build_dir / "LoopflowSwift_LoopflowDesign.bundle").mkdir(parents=True)
    app_path = tmp_path / "Loopflow.app"
    _write_test_app(app_path, "echo window opened\nsleep 60 &\nwait\n")
    monkeypatch.setattr(check_desktop_launch, "LAUNCH_TIMEOUT", 1)

    with pytest.raises(RuntimeError, match="did not exit within 1s") as failure:
        _check(app_path, build_dir)

    assert "window opened" in str(failure.value)
    assert (build_dir / "LoopflowSwift_LoopflowDesign.bundle").is_dir()


def test_packaging_command_reports_timeout(
    monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    def time_out(cmd: list[str], **kwargs: object) -> None:
        raise subprocess.TimeoutExpired(cmd, kwargs["timeout"])

    monkeypatch.setattr(release_loopflow.subprocess, "run", time_out)

    with pytest.raises(RuntimeError, match="command timed out after 7s"):
        release_loopflow.run(["slow-command"], timeout=7)

    output = capsys.readouterr().out
    assert "$ slow-command" in output
    assert "Timed out after 7s" in output


def test_notarization_without_credentials_fails_clearly(
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
    tmp_path: Path,
) -> None:
    for name in ("NOTARY_KEY", "NOTARY_KEY_ID", "NOTARY_ISSUER"):
        monkeypatch.delenv(name, raising=False)

    assert release_loopflow._notarize_dmg(tmp_path / "Loopflow.dmg") == 1
    assert "Missing notarization credentials" in capsys.readouterr().out


@pytest.mark.parametrize("failure", ["wait", "staple"])
def test_notarization_retry_reuses_submission_after_checkout_cleanup(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path, failure: str
) -> None:
    checkout = tmp_path / "checkout"
    dmg = checkout / "swift/dist/Loopflow.dmg"
    dmg.parent.mkdir(parents=True)
    dmg.write_bytes(b"signed candidate")
    retained = tmp_path / "retained"
    monkeypatch.setattr(release_loopflow, "SWIFT_DIR", checkout / "swift")
    monkeypatch.setenv("LF_RELEASE_NOTARIZATION_DIR", str(retained))
    for name in ("NOTARY_KEY", "NOTARY_KEY_ID", "NOTARY_ISSUER"):
        monkeypatch.setenv(name, "fixture")
    submissions: list[bytes] = []
    failed = False

    def capture(cmd: list[str], **kwargs: object) -> subprocess.CompletedProcess[str]:
        nonlocal failed
        if cmd[0] == "git":
            return subprocess.CompletedProcess(cmd, 0, "source-commit\n", "")
        if cmd[2] == "submit":
            submissions.append(Path(cmd[3]).read_bytes())
            return subprocess.CompletedProcess(cmd, 0, '{"id":"submission-1"}', "")
        assert cmd[2:4] == ["wait", "submission-1"]
        if failure == "wait" and not failed:
            failed = True
            raise RuntimeError("wait timed out")
        return subprocess.CompletedProcess(cmd, 0, '{"status":"Accepted"}', "")

    def run(cmd: list[str], **kwargs: object) -> subprocess.CompletedProcess[str]:
        nonlocal failed
        assert cmd[:3] == ["xcrun", "stapler", "staple"]
        assert Path(cmd[3]).read_bytes() == b"signed candidate"
        Path(cmd[3]).write_bytes(b"stapled candidate")
        if failure == "staple" and not failed:
            failed = True
            raise RuntimeError("stapling interrupted")
        return subprocess.CompletedProcess(cmd, 0, "", "")

    monkeypatch.setattr(release_loopflow, "run_capture", capture)
    monkeypatch.setattr(release_loopflow, "run", run)
    with pytest.raises(RuntimeError):
        release_loopflow._notarize_dmg(dmg)
    shutil.rmtree(checkout)
    assert release_loopflow.release() == 0
    assert submissions == [b"signed candidate"]
    assert dmg.read_bytes() == b"stapled candidate"
    assert (retained / "Loopflow.dmg").read_bytes() == b"signed candidate"


AGREEMENT_403 = (
    "Error: HTTP status code: 403. A required agreement is missing or has expired. "
    "This request requires an in-effect agreement that has not been signed or has expired."
)
UNAUTHENTICATED_401 = (
    "Error: HTTP status code: 401. Unauthenticated. "
    "Ensure that all authentication arguments are correct."
)


@pytest.mark.parametrize(
    ("step", "stderr", "message"),
    [
        (
            "submit",
            f"\n{AGREEMENT_403}\n",
            f"Notarization upload failed: {AGREEMENT_403[:-1]}; "
            "inspect Apple history before retrying",
        ),
        (
            "wait",
            UNAUTHENTICATED_401,
            f"Notarization submission-1 wait failed: {UNAUTHENTICATED_401[:-1]}; "
            "retry resumes the retained submission",
        ),
        (
            "submit",
            "",
            "Notarization upload failed; inspect Apple history before retrying",
        ),
    ],
)
def test_notarytool_failure_names_apples_message(
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
    tmp_path: Path,
    step: str,
    stderr: str,
    message: str,
) -> None:
    dmg = tmp_path / "Loopflow.dmg"
    dmg.write_bytes(b"signed candidate")
    monkeypatch.setenv("LF_RELEASE_NOTARIZATION_DIR", str(tmp_path / "retained"))
    for name in ("NOTARY_KEY", "NOTARY_KEY_ID", "NOTARY_ISSUER"):
        monkeypatch.setenv(name, "fixture")

    def capture(cmd: list[str], **kwargs: object) -> subprocess.CompletedProcess[str]:
        if cmd[0] == "git":
            return subprocess.CompletedProcess(cmd, 0, "source-commit\n", "")
        if cmd[2] == step:
            return subprocess.CompletedProcess(cmd, 1, "", stderr)
        return subprocess.CompletedProcess(cmd, 0, '{"id":"submission-1"}', "")

    monkeypatch.setattr(release_loopflow, "run_capture", capture)
    with pytest.raises(RuntimeError) as failure:
        release_loopflow._notarize_dmg(dmg)

    assert str(failure.value) == message
    if stderr:
        assert stderr.strip() in capsys.readouterr().out


@pytest.mark.parametrize("changed", ["artifact", "source", "unknown"])
def test_notarization_does_not_resubmit_uncertain_or_changed_artifacts(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path, changed: str
) -> None:
    retained = tmp_path / "retained"
    retained.mkdir()
    (retained / "Loopflow.dmg").write_bytes(b"signed candidate")
    (retained / "submission.json").write_text(
        json.dumps(
            {
                "source_commit": "different" if changed == "source" else "source",
                "sha256": "wrong"
                if changed == "artifact"
                else release_loopflow.hashlib.sha256(b"signed candidate").hexdigest(),
                "submission_id": None if changed == "unknown" else "submission-1",
            }
        )
    )
    monkeypatch.setenv("LF_RELEASE_NOTARIZATION_DIR", str(retained))
    for name in ("NOTARY_KEY", "NOTARY_KEY_ID", "NOTARY_ISSUER"):
        monkeypatch.setenv(name, "fixture")

    def capture(cmd: list[str], **kwargs: object) -> subprocess.CompletedProcess[str]:
        assert cmd[0] == "git", "uncertain artifact must not be submitted"
        return subprocess.CompletedProcess(cmd, 0, "source", "")

    monkeypatch.setattr(release_loopflow, "run_capture", capture)
    with pytest.raises(RuntimeError, match="changed|different source|outcome unknown"):
        release_loopflow._notarize_dmg(tmp_path / "checkout/Loopflow.dmg")


def test_only_release_packaging_carries_the_installed_bundle_id(tmp_path: Path) -> None:
    swift = SCRIPTS_DIR.parent / "swift"
    source = swift / "LoopflowMac/Info.plist"
    xcode_ids = [
        line.split(":", 1)[1].strip()
        for line in (swift / "project.yml").read_text().splitlines()
        if line.strip().startswith("PRODUCT_BUNDLE_IDENTIFIER: com.loopflow.mac")
    ]
    assert xcode_ids == ["com.loopflow.mac.dev"]
    assert plistlib.loads(source.read_bytes())["CFBundleIdentifier"] == "com.loopflow.mac.dev"

    packaged = tmp_path / "Info.plist"
    shutil.copy(source, packaged)
    release_loopflow.stamp_release_bundle_id(packaged)
    assert plistlib.loads(packaged.read_bytes())["CFBundleIdentifier"] == "com.loopflow.mac"
