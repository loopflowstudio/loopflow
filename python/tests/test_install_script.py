"""Tests for scripts/install.py."""

from __future__ import annotations

import importlib.util
import platform
import plistlib
import shutil
import subprocess
import sys
from pathlib import Path

import pytest

SCRIPTS_DIR = Path(__file__).resolve().parents[2] / "scripts"
SCRIPT_PATH = SCRIPTS_DIR / "install.py"
MODULE_NAME = "_install_script_module"
spec = importlib.util.spec_from_file_location(MODULE_NAME, SCRIPT_PATH)
if spec is None or spec.loader is None:
    raise RuntimeError(f"failed to load module spec from {SCRIPT_PATH}")
install = importlib.util.module_from_spec(spec)
sys.path.insert(0, str(SCRIPTS_DIR))
try:
    sys.modules[MODULE_NAME] = install
    spec.loader.exec_module(install)
finally:
    sys.path.pop(0)


# --- Fixtures ---


def _write_fake_macho(path: Path, content: bytes = b"fake-macho") -> None:
    path.write_bytes(content)
    path.chmod(0o755)


def _stage_build_artifacts(root: Path) -> None:
    swift_rel = root / "swift" / ".build" / "release"
    (swift_rel / "Sparkle.framework" / "Versions" / "B").mkdir(parents=True)
    _write_fake_macho(swift_rel / "Sparkle.framework" / "Versions" / "B" / "Sparkle")
    _write_fake_macho(swift_rel / "LoopflowMac")
    fonts = swift_rel / "LoopflowSwift_LoopflowDesign.bundle/Fonts"
    fonts.mkdir(parents=True)
    (fonts / "Lato-Regular.ttf").write_bytes(b"font")

    swift_loopflow = root / "swift" / "LoopflowMac"
    swift_loopflow.mkdir(parents=True)
    (swift_loopflow / "Info.plist").write_bytes(
        plistlib.dumps({"CFBundleExecutable": "Loopflow", "CFBundleName": "Loopflow"})
    )
    (swift_loopflow / "AppIcon.icns").write_bytes(b"icns-fake")
    shutil.copytree(SCRIPTS_DIR.parent / "swift/LaunchAgents", root / "swift/LaunchAgents")

    cargo_rel = root / "target" / "release"
    cargo_rel.mkdir(parents=True)
    _write_fake_macho(cargo_rel / "lf")


def _make_spec(root: Path) -> install.BundleSpec:
    spec = install.default_bundle_spec(root=root)
    spec.info_plist.parent.mkdir(parents=True, exist_ok=True)
    if not spec.info_plist.exists():
        spec.info_plist.write_bytes(plistlib.dumps({"CFBundleExecutable": "Loopflow"}))
    return spec


def _stage_bundle(spec: install.BundleSpec, binaries: tuple[str, ...]) -> None:
    spec.macos_dir.mkdir(parents=True)
    spec.resources_dir.mkdir(parents=True)
    for name in binaries:
        _write_fake_macho(spec.macos_dir / name)
    (spec.contents_dir / spec.info_plist.name).write_text("<plist/>")
    for resource in spec.resources:
        (spec.resources_dir / resource.name).write_bytes(b"x")


def _patch_subprocess(
    monkeypatch: pytest.MonkeyPatch,
    *,
    archs: list[str] | None = None,
    codesign_rc: int = 0,
    codesign_verify_rc: int = 0,
) -> None:
    """Fake out lipo, codesign and the Mach-O tools (no rpath libraries to resolve)."""
    arch_list = archs if archs is not None else [platform.machine()]

    real_run = subprocess.run

    def fake_run(cmd, *args, **kwargs):
        if cmd and cmd[0] == "lipo" and cmd[1:2] == ["-archs"]:
            return subprocess.CompletedProcess(cmd, 0, stdout=" ".join(arch_list), stderr="")
        if cmd and cmd[0] == "codesign":
            if "--verify" in cmd:
                return subprocess.CompletedProcess(cmd, codesign_verify_rc, stdout="", stderr="")
            return subprocess.CompletedProcess(cmd, codesign_rc, stdout="", stderr="")
        if cmd and cmd[0] in ("otool", "install_name_tool"):
            return subprocess.CompletedProcess(cmd, 0, stdout=f"{cmd[-1]}:\n", stderr="")
        if cmd and cmd[0] == "security" and cmd[1:2] == ["find-identity"]:
            # No signing identity available → ad-hoc signing (the CI/test path).
            return subprocess.CompletedProcess(cmd, 0, stdout="", stderr="")
        return real_run(cmd, *args, **kwargs)

    monkeypatch.setattr(install.subprocess, "run", fake_run)
    monkeypatch.setattr(install, "_run_or_raise", lambda *args, **kwargs: None)


# --- Tests ---


def test_install_loopflow_bundles_the_control_plane_helpers(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    root = tmp_path / "repo"
    _stage_build_artifacts(root)
    _patch_subprocess(monkeypatch)

    spec = _make_spec(root)
    install._install_loopflow(spec, "9.9.9")

    assert (spec.macos_dir / "Loopflow").exists()
    assert (spec.macos_dir / "lf").exists()
    assert not (spec.macos_dir / "lfd").exists()
    assert (spec.contents_dir / "Frameworks" / "Sparkle.framework" / "Versions" / "B").is_dir()
    service = plistlib.loads(
        (spec.contents_dir / "Library/LaunchAgents/com.loopflow.server.plist").read_bytes()
    )
    assert (spec.app_path / service["BundleProgram"]).is_file()
    assert service["ProgramArguments"] == ["lf", "server", "run"]
    shutil.rmtree(spec.swift_build_dir)
    assert (
        spec.resources_dir / "LoopflowSwift_LoopflowDesign.bundle/Fonts/Lato-Regular.ttf"
    ).read_bytes() == b"font"

    stamped = plistlib.loads((spec.contents_dir / "Info.plist").read_bytes())
    assert stamped["CFBundleShortVersionString"] == "9.9.9"
    assert stamped["CFBundleVersion"] == "9009009999"


def test_verify_bundle_rejects_missing_aux_executable(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    spec = _make_spec(tmp_path / "repo")
    _stage_bundle(spec, binaries=("Loopflow",))
    _patch_subprocess(monkeypatch)

    with pytest.raises(install.StageError, match="missing:.*lf"):
        install._verify_bundle_layout(spec)


def test_verify_bundle_rejects_wrong_architecture(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    spec = _make_spec(tmp_path / "repo")
    _stage_bundle(spec, binaries=("Loopflow", "lf"))
    _patch_subprocess(monkeypatch, archs=["sparc64"])

    with pytest.raises(install.StageError, match="built for sparc64"):
        install._verify_bundle_layout(spec)


def test_verify_bundle_rejects_non_macho(monkeypatch: pytest.MonkeyPatch, tmp_path: Path) -> None:
    spec = _make_spec(tmp_path / "repo")
    _stage_bundle(spec, binaries=("Loopflow", "lf"))
    _patch_subprocess(monkeypatch, archs=[])  # lipo fails -> not Mach-O

    with pytest.raises(install.StageError, match="not a Mach-O"):
        install._verify_bundle_layout(spec)


def test_install_loopflow_fails_when_codesign_verify_fails(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    """Signing smoke skill: if `codesign --verify` rejects the bundle,
    _install_loopflow must raise instead of silently proceeding.
    """
    root = tmp_path / "repo"
    _stage_build_artifacts(root)
    _patch_subprocess(monkeypatch, codesign_verify_rc=1)

    with pytest.raises(install.StageError, match="codesign --verify failed"):
        install._install_loopflow(_make_spec(root), "9.9.9")


def test_stage_binaries_errors_on_missing_cargo_output(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    """Silent-skip regression: if cargo didn't produce lf, staging into
    local-bin/ must refuse to claim success.
    """
    monkeypatch.setattr(install, "ROOT", tmp_path / "repo")
    (tmp_path / "repo" / "target" / "release").mkdir(parents=True)

    with pytest.raises(install.StageError, match="expected build artifact missing"):
        install._stage_binaries(tmp_path / "local-bin")


def test_source_builds_are_always_development(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setenv("LOOPFLOW_BUILD_PROVENANCE", "release")

    env = install._development_build_env()

    assert env["LOOPFLOW_BUILD_PROVENANCE"] == "development"


def test_local_dry_run_has_no_production_activation_path(
    monkeypatch: pytest.MonkeyPatch,
    tmp_path: Path,
    capsys: pytest.CaptureFixture[str],
) -> None:
    root = tmp_path / "repo"
    bundle_spec = _make_spec(root)
    monkeypatch.setattr(install, "ROOT", root)
    monkeypatch.setattr(install, "LOCAL_BIN", root / "local-bin")
    monkeypatch.setattr(install, "default_bundle_spec", lambda: bundle_spec)
    monkeypatch.setattr(install, "read_release_version", lambda _root: "9.9.9")
    # The app plan only prints on macOS; pin the host so Linux CI checks it too.
    monkeypatch.setattr(install.platform, "system", lambda: "Darwin")

    install.local(dry_run=True, skip=[])

    output = capsys.readouterr().out
    assert "build under local-bin" in output
    assert str(root / "local-bin" / "app.noindex") in output
    assert "promote" not in output.lower()
