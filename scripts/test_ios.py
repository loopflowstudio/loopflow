"""Run the native iOS tests on a fresh, disposable Simulator.

    uv run python scripts/test_ios.py -only-testing:LoopflowiOSTests/SessionTerminalTests
    uv run python scripts/test_ios.py --screenshots -only-testing:LoopflowiOSTests/SessionChatTests

Use a new or empty directory for each screenshot run. Use --action to
build and test in separate steps. In CI,
prepare-simulator prints the booted device's ID. Pass it to
test-without-building with --simulator and delete it after the test step. Other
arguments go to xcodebuild.
"""

import argparse
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_SCREENSHOTS_DIR = Path(".lf/scratch/screenshots/ios")
_XCRESULT_SUFFIX = re.compile(
    r"_\d+_[0-9A-Fa-f]{8}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{12}$"
)


def _device(runtimes: list[dict]) -> tuple[str, str]:
    available = sorted(
        (
            runtime
            for runtime in runtimes
            if runtime.get("isAvailable") and ".iOS-" in runtime["identifier"]
        ),
        key=lambda runtime: tuple(int(part) for part in runtime["version"].split(".")),
        reverse=True,
    )
    for runtime in available:
        for device in runtime["supportedDeviceTypes"]:
            if device["productFamily"] == "iPhone":
                return runtime["identifier"], device["identifier"]
    raise RuntimeError("Install an iOS Simulator runtime in Xcode Settings → Components")


def _terminate(signum: int, _frame: object) -> None:
    raise SystemExit(128 + signum)


def _test_command(action: str, destination: str, arguments: list[str]) -> list[str]:
    return [
        "xcodebuild",
        action,
        "-project",
        "swift/LoopflowMobile.xcodeproj",
        "-scheme",
        "LoopflowiOS",
        "-destination",
        destination,
        "-derivedDataPath",
        "swift/.build/ios",
        "-skipPackagePluginValidation",
        "-parallel-testing-enabled",
        "NO",
        "-jobs",
        "4",
        # Swift packages also need to match GhosttyKit's arm64 Simulator slice.
        "ARCHS=arm64",
        "CODE_SIGNING_ALLOWED=YES",
        "CODE_SIGN_IDENTITY=-",
        *arguments,
    ]


def _delete_device(device: str, env: dict[str, str]) -> None:
    subprocess.run(
        ["xcrun", "simctl", "shutdown", device],
        env=env,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        check=False,
    )
    subprocess.run(["xcrun", "simctl", "delete", device], env=env, check=True)


def _boot_device(env: dict[str, str]) -> str:
    result = subprocess.run(
        ["xcrun", "simctl", "list", "runtimes", "--json"],
        stdout=subprocess.PIPE,
        text=True,
        env=env,
        check=True,
    )
    runtime, kind = _device(json.loads(result.stdout)["runtimes"])
    result = subprocess.run(
        ["xcrun", "simctl", "create", "Loopflow iOS tests", kind, runtime],
        stdout=subprocess.PIPE,
        text=True,
        env=env,
        check=True,
    )
    device = result.stdout.strip()
    try:
        subprocess.run(
            ["xcrun", "simctl", "bootstatus", device, "-b"], stdout=sys.stderr, env=env, check=True
        )
    except (subprocess.CalledProcessError, KeyboardInterrupt, SystemExit):
        _delete_device(device, env)
        raise
    return device


def _screenshot_name(suggested: str, fallback: str) -> str:
    stem = _XCRESULT_SUFFIX.sub("", Path(suggested or fallback).stem)
    stem = re.sub(r"[\s/]+", "-", stem).strip("-")
    if not stem:
        stem = Path(fallback).stem
    return f"{stem}.png"


def _export_screenshots(result_bundle: Path, output: Path, env: dict[str, str]) -> int:
    export_dir = result_bundle.parent / "export"
    export = subprocess.run(
        [
            "xcrun",
            "xcresulttool",
            "export",
            "attachments",
            "--path",
            str(result_bundle),
            "--output-path",
            str(export_dir),
        ],
        cwd=ROOT,
        env=env,
    )
    if export.returncode:
        return export.returncode
    manifest = export_dir / "manifest.json"
    entries = json.loads(manifest.read_text(encoding="utf-8")) if manifest.is_file() else []
    selected: list[tuple[Path, str]] = []
    used: set[str] = set()
    for entry in entries:
        for attachment in entry.get("attachments", []):
            exported = attachment.get("exportedFileName", "")
            if not exported.lower().endswith(".png"):
                continue
            source = export_dir / exported
            if not source.is_file() or source.stat().st_size == 0:
                continue
            name = _screenshot_name(attachment.get("suggestedHumanReadableName", ""), exported)
            candidate = name
            index = 2
            while candidate in used:
                candidate = f"{Path(name).stem}-{index}.png"
                index += 1
            used.add(candidate)
            selected.append((source, candidate))

    if not selected:
        print("iOS screenshot run produced no PNG attachments.", file=sys.stderr)
        return 1

    output.mkdir(parents=True, exist_ok=True)
    written: list[Path] = []
    for source, name in selected:
        destination = output / name
        shutil.copy2(source, destination)
        written.append(destination)
    for path in sorted(written):
        print(path, flush=True)
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument(
        "--action",
        choices=("test", "build-for-testing", "prepare-simulator", "test-without-building"),
        default="test",
    )
    parser.add_argument(
        "--simulator", help="Run prebuilt tests on the disposable device from prepare-simulator"
    )
    parser.add_argument(
        "--screenshots",
        action="store_true",
        help="Export PNG test attachments",
    )
    parser.add_argument(
        "--output",
        type=Path,
        metavar="DIR",
        help=f"New or empty directory for --screenshots (default: {DEFAULT_SCREENSHOTS_DIR})",
    )
    options, arguments = parser.parse_known_args()
    if options.output is not None and not options.screenshots:
        parser.error("--output requires --screenshots")
    output = None
    if options.screenshots:
        if options.action not in ("test", "test-without-building"):
            parser.error("--screenshots requires a test action")
        if any(
            arg == "-resultBundlePath" or arg.startswith("-resultBundlePath=") for arg in arguments
        ):
            parser.error("--screenshots manages -resultBundlePath")
        requested = (options.output or ROOT / DEFAULT_SCREENSHOTS_DIR).expanduser()
        output = requested.resolve()
        if requested.is_symlink() or output.exists():
            if not output.is_dir() or any(output.iterdir()):
                parser.error(f"--output {requested} must be a new or empty directory")

    env = {key: value for key, value in os.environ.items() if not key.startswith("LF_")}
    if output is not None:
        env["TEST_RUNNER_LOOPFLOW_TEST_SCREENSHOTS"] = "1"
    signal.signal(signal.SIGTERM, _terminate)

    if options.action == "prepare-simulator":
        print(_boot_device(env), flush=True)
        return 0

    if options.action != "test-without-building":
        # The project links the GhosttyKit archive Package.swift pins.
        subprocess.run(["swift", "package", "resolve"], cwd=ROOT / "swift", env=env, check=True)
        subprocess.run(
            ["xcodegen", "generate", "--spec", "swift/ios.yml"], cwd=ROOT, env=env, check=True
        )
    if options.action == "build-for-testing":
        return subprocess.run(
            _test_command(options.action, "generic/platform=iOS Simulator", arguments),
            cwd=ROOT,
            env=env,
            stdin=subprocess.DEVNULL,
        ).returncode

    device = options.simulator or _boot_device(env)
    print(f"Test Simulator: {device}", flush=True)
    try:
        if output is None:
            return subprocess.run(
                _test_command(options.action, f"platform=iOS Simulator,id={device}", arguments),
                cwd=ROOT,
                env=env,
                stdin=subprocess.DEVNULL,
            ).returncode

        with tempfile.TemporaryDirectory(prefix="loopflow-ios-screens-") as directory:
            bundle = Path(directory) / "screens.xcresult"
            result = subprocess.run(
                _test_command(
                    options.action,
                    f"platform=iOS Simulator,id={device}",
                    [*arguments, "-resultBundlePath", str(bundle)],
                ),
                cwd=ROOT,
                env=env,
                stdin=subprocess.DEVNULL,
            )
            # A failed capture leaves its last frame in the result bundle.
            if result.returncode and not bundle.exists():
                return result.returncode
            export_status = _export_screenshots(bundle, output, env)
            return result.returncode or export_status
    finally:
        if not options.simulator:
            _delete_device(device, env)


if __name__ == "__main__":
    raise SystemExit(main())
