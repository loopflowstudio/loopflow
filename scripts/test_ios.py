"""Run the native iOS tests on a fresh, disposable Simulator.

    uv run python scripts/test_ios.py -only-testing:LoopflowiOSTests/SessionTerminalTests

Use --action to build and test in separate steps. Additional arguments pass
straight to xcodebuild. No personal Simulator is used.
"""

import argparse
import json
import os
import signal
import subprocess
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


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument(
        "--action", choices=("test", "build-for-testing", "test-without-building"), default="test"
    )
    options, arguments = parser.parse_known_args()
    env = {key: value for key, value in os.environ.items() if not key.startswith("LF_")}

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
    print(f"Test Simulator: {device}", flush=True)
    signal.signal(signal.SIGTERM, _terminate)
    try:
        # Xcode waits for the device to finish booting before running the tests.
        subprocess.run(["xcrun", "simctl", "boot", device], env=env, check=True)
        return subprocess.run(
            _test_command(options.action, f"platform=iOS Simulator,id={device}", arguments),
            cwd=ROOT,
            env=env,
            stdin=subprocess.DEVNULL,
        ).returncode
    finally:
        # Xcode may already have shut it down after testing.
        subprocess.run(
            ["xcrun", "simctl", "shutdown", device],
            env=env,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            check=False,
        )
        subprocess.run(["xcrun", "simctl", "delete", device], env=env, check=True)


if __name__ == "__main__":
    raise SystemExit(main())
