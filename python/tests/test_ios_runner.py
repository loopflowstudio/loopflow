import json
import subprocess
import sys
from pathlib import Path

import pytest

from scripts import test_ios


def _runtime(version: str, available: bool = True) -> dict:
    return {
        "identifier": f"com.apple.CoreSimulator.SimRuntime.iOS-{version}",
        "version": version.replace("-", "."),
        "isAvailable": available,
        "supportedDeviceTypes": [
            {"identifier": "tablet", "productFamily": "iPad"},
            {"identifier": f"phone-{version}", "productFamily": "iPhone"},
        ],
    }


def test_selects_an_iphone_supported_by_the_latest_installed_runtime():
    runtime, device = test_ios._device(
        [
            _runtime("26-1"),
            _runtime("27-0", available=False),
            _runtime("26-2"),
        ]
    )
    assert runtime.endswith("iOS-26-2")
    assert device == "phone-26-2"


def test_missing_runtime_explains_where_to_install_it():
    with pytest.raises(RuntimeError, match="Xcode Settings"):
        test_ios._device([])


def test_failed_native_test_removes_only_its_disposable_device(monkeypatch):
    devices = {"personal-phone"}
    monkeypatch.setenv("LF_HOME", "/personal/loopflow")
    monkeypatch.setattr(sys, "argv", ["test_ios.py"])
    monkeypatch.setattr(test_ios.signal, "signal", lambda *_args: None)

    def run(command, **options):
        assert "LF_HOME" not in options["env"]
        assert command[0] in {"swift", "xcodegen", "xcrun", "xcodebuild"}
        output = ""
        if command[0] == "xcodebuild":
            assert devices == {"personal-phone", "test-phone"}
            return subprocess.CompletedProcess(command, 65)
        if command[:4] == ["xcrun", "simctl", "list", "runtimes"]:
            output = json.dumps({"runtimes": [_runtime("26-2")]})
        elif command[:3] == ["xcrun", "simctl", "create"]:
            devices.add("test-phone")
            output = "test-phone\n"
        elif command[:3] == ["xcrun", "simctl", "delete"]:
            devices.remove(command[-1])
        return subprocess.CompletedProcess(command, 0, stdout=output)

    monkeypatch.setattr(test_ios.subprocess, "run", run)
    assert test_ios.main() == 65
    assert devices == {"personal-phone"}


@pytest.mark.parametrize(
    "test_status, destination", [(0, "default"), (0, "empty"), (65, "missing")]
)
def test_screenshots_exports_normalized_pngs_and_cleans_up(
    monkeypatch, tmp_path, capsys, test_status, destination
):
    monkeypatch.setattr(test_ios, "ROOT", tmp_path)
    argv = ["test_ios.py", "--screenshots"]
    if destination == "default":
        output_dir = tmp_path / ".lf/scratch/screenshots/ios"
        output_dir.parent.mkdir(parents=True)
        (output_dir.parent / "desktop.png").touch()
    else:
        output_dir = tmp_path / "screenshots"
        if destination == "empty":
            output_dir.mkdir()
        argv.extend(["--output", str(output_dir)])
    argv.append("-only-testing:LoopflowiOSTests/SessionChatTests/testSample")
    monkeypatch.setattr(sys, "argv", argv)
    bundle_paths: list[Path] = []
    monkeypatch.setattr(test_ios.signal, "signal", lambda *_args: None)

    def run(command, **options):
        output = ""
        if command[:4] == ["xcrun", "simctl", "list", "runtimes"]:
            output = json.dumps({"runtimes": [_runtime("26-2")]})
        elif command[:3] == ["xcrun", "simctl", "create"]:
            output = "test-phone\n"
        elif command[0] == "xcodebuild":
            bundle = Path(command[command.index("-resultBundlePath") + 1])
            bundle_paths.append(bundle)
            bundle.mkdir()
            return subprocess.CompletedProcess(command, test_status)
        elif command[:4] == ["xcrun", "xcresulttool", "export", "attachments"]:
            export_dir = Path(command[command.index("--output-path") + 1])
            export_dir.mkdir(parents=True)
            (export_dir / "AAA.png").write_bytes(b"png-light")
            (export_dir / "BBB.png").write_bytes(b"png-dup")
            (export_dir / "CCC.txt").write_bytes(b"ignore-me")
            (export_dir / "manifest.json").write_text(
                json.dumps(
                    [
                        {
                            "attachments": [
                                {
                                    "exportedFileName": "AAA.png",
                                    "suggestedHumanReadableName": (
                                        "offline-chat-Loopflow Light_0_"
                                        "984CF722-F5AF-4257-9607-0AACCDA26858.png"
                                    ),
                                },
                                {
                                    "exportedFileName": "BBB.png",
                                    "suggestedHumanReadableName": (
                                        "offline-chat-Loopflow Light_1_"
                                        "40CF7032-7D33-4756-AC63-E1E17C1CD0B2.png"
                                    ),
                                },
                                {
                                    "exportedFileName": "CCC.txt",
                                    "suggestedHumanReadableName": "notes.txt",
                                },
                            ]
                        }
                    ]
                ),
                encoding="utf-8",
            )
        return subprocess.CompletedProcess(command, 0, stdout=output)

    monkeypatch.setattr(test_ios.subprocess, "run", run)
    assert test_ios.main() == test_status
    assert (output_dir / "offline-chat-Loopflow-Light.png").read_bytes() == b"png-light"
    assert (output_dir / "offline-chat-Loopflow-Light-2.png").read_bytes() == b"png-dup"
    assert not (output_dir / "notes.txt").exists()
    assert len(bundle_paths) == 1 and not bundle_paths[0].parent.exists()
    printed = capsys.readouterr().out.splitlines()
    assert str(output_dir / "offline-chat-Loopflow-Light.png") in printed


def test_screenshots_fails_when_run_produces_no_pngs(monkeypatch, tmp_path, capsys):
    output_dir = tmp_path / "screenshots"
    monkeypatch.setattr(sys, "argv", ["test_ios.py", "--screenshots", "--output", str(output_dir)])
    monkeypatch.setattr(test_ios.signal, "signal", lambda *_args: None)

    def run(command, **options):
        output = ""
        if command[:4] == ["xcrun", "simctl", "list", "runtimes"]:
            output = json.dumps({"runtimes": [_runtime("26-2")]})
        elif command[:3] == ["xcrun", "simctl", "create"]:
            output = "test-phone\n"
        elif command[:4] == ["xcrun", "xcresulttool", "export", "attachments"]:
            export_dir = Path(command[command.index("--output-path") + 1])
            export_dir.mkdir(parents=True)
            (export_dir / "manifest.json").write_text("[]", encoding="utf-8")
        return subprocess.CompletedProcess(command, 0, stdout=output)

    monkeypatch.setattr(test_ios.subprocess, "run", run)
    assert test_ios.main() == 1
    assert "no PNG attachments" in capsys.readouterr().err
    assert not output_dir.exists()


@pytest.mark.parametrize("path", ["shots", "shots/stale.png", "missing/../shots"])
def test_screenshots_rejects_used_output_before_build(monkeypatch, tmp_path, capsys, path):
    stale = tmp_path / "shots/stale.png"
    stale.parent.mkdir()
    stale.write_bytes(b"previous capture")
    output = tmp_path / path
    monkeypatch.setattr(sys, "argv", ["test_ios.py", "--screenshots", "--output", str(output)])
    monkeypatch.setattr(test_ios.signal, "signal", lambda *_args: None)

    def unexpected_run(command, **options):
        pytest.fail(f"Started {command} with an invalid output path")

    monkeypatch.setattr(test_ios.subprocess, "run", unexpected_run)
    with pytest.raises(SystemExit) as exc:
        test_ios.main()
    assert exc.value.code == 2
    assert str(output) in capsys.readouterr().err
    assert stale.read_bytes() == b"previous capture"


@pytest.mark.parametrize(
    "argv",
    [
        ["test_ios.py", "--output", "/tmp/shots"],
        ["test_ios.py", "--screenshots", "--action", "build-for-testing"],
        ["test_ios.py", "--screenshots", "-resultBundlePath", "/tmp/a.xcresult"],
    ],
)
def test_screenshots_rejects_invalid_flag_combinations(monkeypatch, argv):
    monkeypatch.setattr(sys, "argv", argv)
    with pytest.raises(SystemExit) as exc:
        test_ios.main()
    assert exc.value.code == 2
