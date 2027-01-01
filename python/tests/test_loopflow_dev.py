import importlib.util
import plistlib
import subprocess
import sys
from pathlib import Path

import pytest

SCRIPT = Path(__file__).resolve().parents[2] / "scripts" / "loopflow-dev.py"
SPEC = importlib.util.spec_from_file_location("loopflow_dev", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
loopflow_dev = importlib.util.module_from_spec(SPEC)
sys.path.insert(0, str(SCRIPT.parent))
try:
    SPEC.loader.exec_module(loopflow_dev)
finally:
    sys.path.pop(0)


@pytest.mark.parametrize("debug", [False, True])
def test_run_opens_the_machine(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str], debug: bool
) -> None:
    repo = tmp_path / "checkout"
    repo.mkdir()
    receipt = tmp_path / "open.txt"
    opener = tmp_path / "open"
    opener.write_text(
        "#!/bin/sh\n"
        f'{{ /usr/bin/env | /usr/bin/grep "^LF_" ; /usr/bin/printf "%s\\n" "$@"; }} > "{receipt}"\n'
    )
    opener.chmod(0o755)
    monkeypatch.setenv("PATH", f"{tmp_path}:/usr/bin:/bin")
    monkeypatch.setenv("LF_BIN", "/unrelated/lf")
    monkeypatch.setenv("LF_HOME", "/private/machine")
    monkeypatch.setenv("LF_CAPTURE_KEY", "enclosing-agent")
    monkeypatch.setattr(loopflow_dev, "LOOPFLOW_STREAM_LOG", tmp_path / "stream.log")
    swift = tmp_path / "swift"
    swift.write_text('#!/bin/sh\n[ "$*" = build ]\n')
    swift.chmod(0o755)
    monkeypatch.setattr(loopflow_dev, "_stop_loopflow_app", lambda _: None)
    monkeypatch.setattr(loopflow_dev, "_install_dev_app", lambda: None)

    assert loopflow_dev.cmd_run(repo=repo, debug=debug) == 0
    assert "Opening the Machine." in capsys.readouterr().out
    args = receipt.read_text().splitlines()
    assert not any(arg.startswith("LF_") for arg in args)
    assert args[-6:] == [
        "--env",
        f"LOOPFLOW_DEV_WAVE_REPO={repo}",
        str(loopflow_dev.DEV_APP),
        "--args",
        "--repo",
        str(repo),
    ]
    assert ("-W" in args) == debug


def test_dev_app_runs_under_its_own_executable_name(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    swift = tmp_path / "swift"
    (swift / ".build/debug").mkdir(parents=True)
    (swift / ".build/debug/LoopflowMac").write_bytes(b"fresh")
    fonts = Path("LoopflowSwift_LoopflowDesign.bundle/Fonts")
    font_source = Path(__file__).resolve().parents[2] / "swift/LoopflowDesign/Fonts"
    bundled_fonts = swift / ".build/debug" / fonts
    bundled_fonts.mkdir(parents=True)
    faces = ["OldStandard-Regular.ttf", "AtkinsonHyperlegibleNext-Regular.ttf"]
    for face in faces:
        (bundled_fonts / face).write_bytes((font_source / face).read_bytes())
    (swift / "LoopflowMac").mkdir()
    (swift / "LoopflowMac/AppIcon.icns").write_bytes(b"icon")
    with (swift / "LoopflowMac/Info.plist").open("wb") as file:
        plistlib.dump(
            {"CFBundleExecutable": "Loopflow", "CFBundleIdentifier": "com.loopflow.mac"}, file
        )
    app = tmp_path / "Loopflow Dev.app"
    macos = app / "Contents/MacOS"
    macos.mkdir(parents=True)
    for stale in ("Loopflow", "LoopflowMac", "lf"):
        (macos / stale).write_bytes(b"stale")

    agents = app / "Contents/Library/LaunchAgents"
    agents.mkdir(parents=True)
    (agents / "server.plist").touch()

    def run(command: list[str], **kwargs: object) -> subprocess.CompletedProcess:
        assert "cargo" not in command
        return subprocess.CompletedProcess(command, 0)

    monkeypatch.setattr(loopflow_dev, "SWIFT_DIR", swift)
    monkeypatch.setattr(loopflow_dev, "DEV_APP", app)
    monkeypatch.setattr(loopflow_dev, "run", run)
    monkeypatch.setattr(loopflow_dev, "_ensure_dev_signing_identity", lambda: "identity")
    # Sparkle embedding needs a real Mach-O build; test_app_bundle covers it.
    monkeypatch.setattr(sys.modules["app_bundle"], "_embed_frameworks", lambda *_: None)
    loopflow_dev._install_dev_app()

    info = plistlib.loads((app / "Contents/Info.plist").read_bytes())
    assert info["CFBundleExecutable"] == "Loopflow Dev"
    assert info["CFBundleIdentifier"] == "com.loopflow.mac.dev"
    assert not agents.exists()
    assert sorted(path.name for path in macos.iterdir()) == ["Loopflow Dev"]
    assert (macos / "Loopflow Dev").read_bytes() == b"fresh"
    for face in faces:
        installed = app / "Contents/Resources" / fonts / face
        assert installed.read_bytes() == (font_source / face).read_bytes()
    # The release app is untouched: its plist still names `Loopflow`.
    source = plistlib.loads((swift / "LoopflowMac/Info.plist").read_bytes())
    assert source["CFBundleExecutable"] == "Loopflow"


@pytest.mark.parametrize(
    ("already_headless", "skip_build"), [(False, False), (True, False), (True, True)]
)
def test_screenshots_runs_only_the_fixture_capture(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, already_headless: bool, skip_build: bool
) -> None:
    output = tmp_path / "shots"
    monkeypatch.setenv("LF_HOME", "/live/machine")
    monkeypatch.setenv("LF_BIN", "/live/lf")
    monkeypatch.setenv("LOOPFLOW_NETWORK_ISOLATED", "1")
    monkeypatch.delenv("LOOPFLOW_DESKTOP_ISOLATED", raising=False)
    if already_headless:
        monkeypatch.setenv("LOOPFLOW_DESKTOP_ISOLATED", "1")

    commands = []

    def run(
        command: list[str], *, cwd: Path, env: dict[str, str], stdin: int
    ) -> subprocess.CompletedProcess:
        commands.append(command)
        assert cwd == loopflow_dev.REPO_ROOT
        assert stdin == subprocess.DEVNULL
        assert not any(name.startswith("LF_") for name in env)
        if command[:2] != ["swift", "build"]:
            assert env["LOOPFLOW_SNAPSHOT_THEMES"] == "Terracotta"
            staging = Path(env["LOOPFLOW_SNAPSHOT_OUTPUT_DIR"])
            (staging / "fixture.png").write_bytes(b"fixture")
            (staging / "manifest.json").write_text('["fixture.png"]')
        return subprocess.CompletedProcess(command, 0)

    monkeypatch.setattr(loopflow_dev.subprocess, "run", run)
    args = ["loopflow-dev.py", "screenshots", "--output", str(output), "--themes", "Terracotta"]
    if skip_build:
        args.append("--skip-build")
    monkeypatch.setattr(sys, "argv", args)

    assert loopflow_dev.main() == 0
    assert sorted(path.name for path in output.iterdir()) == ["fixture.png", "manifest.json"]
    if skip_build:
        assert len(commands) == 1
    else:
        assert commands[0][:3] == ["swift", "build", "--build-tests"]
        assert ("--disable-sandbox" in commands[0]) == already_headless
    capture = commands[-1]
    if already_headless:
        assert capture[:2] == ["swift", "test"]
    else:
        assert capture[1:5] == [
            str(loopflow_dev.REPO_ROOT / "scripts/test_network.py"),
            "--desktop",
            "swift",
            "test",
        ]
    assert "--disable-sandbox" in capture
    assert capture[-1] == "OffscreenSnapshotHarnessTests/captureRequestedSnapshots"


@pytest.fixture
def catalog(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> Path:
    monkeypatch.setattr(loopflow_dev, "REPO_ROOT", tmp_path)
    monkeypatch.setattr(
        sys, "argv", ["loopflow-dev.py", "screenshots", "--catalog", "--skip-build"]
    )
    monkeypatch.setenv("PATH", str(tmp_path))
    monkeypatch.delenv("LF_BIN", raising=False)
    (tmp_path / "lf").symlink_to(sys.executable)
    output = tmp_path / ".lf/scratch/screenshots/catalog"
    output.mkdir(parents=True)
    (output / "index.html").write_text("previous catalog")
    monkeypatch.chdir(output)
    return output


@pytest.mark.parametrize("build_status", [0, 7])
def test_catalog_builds_at_final_path(
    catalog: Path,
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    build_status: int,
) -> None:
    index = catalog / "index.html"
    page = catalog / "index.page.html"
    lf = tmp_path / "lf"
    if build_status:
        lf = catalog / "custom-lf"
        lf.symlink_to(sys.executable)
        monkeypatch.setenv("LF_BIN", "./custom-lf")

    def run(
        command: list[str],
        *,
        cwd: Path,
        env: dict[str, str] | None = None,
        stdin: int | None = None,
    ) -> subprocess.CompletedProcess:
        assert cwd == tmp_path
        if command[1:3] == ["page", "build"]:
            assert command == [str(lf), "page", "build", str(page), "--no-retain"]
            assert env is None  # Inherit Work context for the stamp.
            assert not index.exists()
            assert page.is_file()
            assert (catalog / "work.png").read_bytes() == b"fixture"
            assert (catalog / "manifest.json").is_file()
            if build_status == 0:
                index.write_text("compiled")
            return subprocess.CompletedProcess(command, build_status)

        assert command[-1] == "DesignCatalogSnapshotTests/captureRequestedCatalog"
        assert env is not None
        staging = Path(env["LOOPFLOW_SNAPSHOT_OUTPUT_DIR"])
        (staging / "work.png").write_bytes(b"fixture")
        (staging / "manifest.json").write_text(
            '[{"file":"work.png", "group":"Work windows", "surface":"work-healthy", '
            '"theme":"Theme & ink", "density":"comfortable", "width":1800, "height":1440}]'
        )
        return subprocess.CompletedProcess(command, 0)

    monkeypatch.setattr(loopflow_dev.subprocess, "run", run)
    assert loopflow_dev.main() == build_status
    source = page.read_text()
    assert source.startswith("<h1>Loopflow Design Catalog</h1>")
    assert '<lf-component name="capture-grid">' in source
    assert '<img src="work.png" alt="Theme &amp; ink · Comfortable">' in source
    assert "Theme &amp; ink · Comfortable · 900×720" in source
    assert "<a " not in source
    if build_status:
        assert not index.exists()
    else:
        assert index.read_text() == "compiled"


def test_invalid_manifest_preserves_catalog(
    catalog: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    def run(
        command: list[str], *, env: dict[str, str], **kwargs: object
    ) -> subprocess.CompletedProcess:
        staging = Path(env["LOOPFLOW_SNAPSHOT_OUTPUT_DIR"])
        (staging / "work.png").write_bytes(b"fixture")
        (staging / "manifest.json").write_text('[{"file":"stale.png"}]')
        return subprocess.CompletedProcess(command, 0)

    monkeypatch.setattr(loopflow_dev.subprocess, "run", run)
    assert loopflow_dev.main() == 1
    assert "manifest does not match" in capsys.readouterr().err
    index = catalog / "index.html"
    assert list(catalog.iterdir()) == [index]
    assert index.read_text() == "previous catalog"


@pytest.mark.parametrize(
    ("directory", "error"),
    [(".lf/scratch-other", ".lf/scratch/"), (".lf/scratch/catalog", "LF_BIN")],
)
def test_catalog_rejects_invalid_setup_before_swift(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
    directory: str,
    error: str,
) -> None:
    monkeypatch.setattr(loopflow_dev, "REPO_ROOT", tmp_path)
    monkeypatch.setenv("PATH", str(tmp_path))
    monkeypatch.delenv("LF_BIN", raising=False)
    output = tmp_path / directory

    assert loopflow_dev.cmd_screenshots(output=output, catalog=True) == 1
    assert error in capsys.readouterr().err
    assert not output.exists()


@pytest.mark.parametrize("empty_png", [False, True])
def test_screenshots_rejects_missing_or_empty_fresh_output(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, empty_png: bool
) -> None:
    previous = tmp_path / "fixture.png"
    previous.write_bytes(b"previous capture")

    def run(
        command: list[str], *, cwd: Path, env: dict[str, str], stdin: int
    ) -> subprocess.CompletedProcess:
        staging = Path(env["LOOPFLOW_SNAPSHOT_OUTPUT_DIR"])
        (staging / "manifest.json").write_text('["fixture.png"]')
        if empty_png:
            (staging / previous.name).touch()
        return subprocess.CompletedProcess(command, 0)

    monkeypatch.setattr(loopflow_dev.subprocess, "run", run)

    assert loopflow_dev.cmd_screenshots(output=tmp_path, skip_build=True) == 1
    assert list(tmp_path.iterdir()) == [previous]
    assert previous.read_bytes() == b"previous capture"
