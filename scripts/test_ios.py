"""Run the native iOS tests on a fresh, disposable Simulator.

    uv run python scripts/test_ios.py -only-testing:LoopflowiOSTests/SessionTerminalTests

Use --action to build and test in separate steps. In CI, prepare-simulator
prints the booted device's ID. Pass it to test-without-building with
--simulator and delete it after the test step. Other arguments go to xcodebuild.
"""

import argparse
import json
import os
import signal
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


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
    options, arguments = parser.parse_known_args()
    env = {key: value for key, value in os.environ.items() if not key.startswith("LF_")}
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
        return subprocess.run(
            _test_command(options.action, f"platform=iOS Simulator,id={device}", arguments),
            cwd=ROOT,
            env=env,
            stdin=subprocess.DEVNULL,
        ).returncode
    finally:
        if not options.simulator:
            _delete_device(device, env)


if __name__ == "__main__":
    raise SystemExit(main())
