#!/usr/bin/env python3
"""Check host load, prepare terminal feedback, snapshot SQLite, and summarize CLI receipts."""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
import platform
import re
import signal
import sqlite3
import subprocess
import time
from contextlib import closing
from datetime import datetime, timezone
from pathlib import Path
from types import FrameType
from typing import TextIO

REPO = Path(__file__).resolve().parent.parent
BUILD_COMMAND = [
    "swift",
    "build",
    "--package-path",
    "swift",
    "--build-tests",
    "-Xswiftc",
    "-gnone",
    "--jobs",
    "4",
]
# Optimized comparisons retain testing support for the @testable imports.
OPTIMIZED_FLAGS = ["-c", "release", "-Xswiftc", "-enable-testing"]


def _sources() -> str:
    paths = subprocess.check_output(
        [
            "git",
            "ls-files",
            "-cz",
            "--others",
            "--exclude-standard",
            "--",
            "swift",
            "tests/fixtures/dto",
            "scripts/desktop_performance.py",
            "scripts/desktop-performance.sb",
        ],
        cwd=REPO,
    ).split(b"\0")
    digest = hashlib.sha256()
    for name in sorted(set(paths) - {b""}):
        path = REPO / os.fsdecode(name)
        digest.update(name + b"\0")
        digest.update(path.read_bytes() if path.is_file() else b"<deleted>")
    return digest.hexdigest()


def _write(path: Path, value: object) -> None:
    path.write_text(json.dumps(value, indent=2, sort_keys=True) + "\n", encoding="utf-8")


def _read_events(path: Path) -> tuple[list[dict], list[str]]:
    events = []
    errors = []
    if not path.exists():
        return events, ["Missing CLI receipt."]
    for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        try:
            events.append(json.loads(line))
        except json.JSONDecodeError:
            errors.append(f"Incomplete journal record at line {number}.")
    return events, errors


def _cli_volume(directory: Path) -> dict:
    processes = []
    errors = []
    counters = ("connections", "statements", "rows")
    for path in sorted(directory.glob("lf-*.jsonl")):
        events, malformed = _read_events(path)
        errors.extend(f"{path.name}: {error}" for error in malformed)
        valid = []
        for event in events:
            if (
                not isinstance(event, dict)
                or event.get("event") not in {"start", "sample", "end"}
                or any(type(event.get(key)) is not int or event[key] < 0 for key in counters)
                or not isinstance(event.get("pid"), int)
                or any(
                    not isinstance(event.get(key), (int, float)) or not math.isfinite(event[key])
                    for key in ("time", "elapsed_ms")
                )
            ):
                errors.append(f"{path.name}: invalid volume record")
                break
            if valid and (
                event["pid"] != valid[0]["pid"]
                or event["event"] == "start"
                or valid[-1]["event"] == "end"
                or event["elapsed_ms"] < valid[-1]["elapsed_ms"]
                or any(event[key] < valid[-1][key] for key in counters)
            ):
                errors.append(f"{path.name}: inconsistent volume sequence")
                break
            valid.append(event)
        if not valid or valid[0]["event"] != "start":
            errors.append(f"{path.name}: missing process start")
            continue
        processes.append(
            {
                "receipt": path.name,
                "pid": valid[0]["pid"],
                "complete": not malformed
                and len(valid) == len(events)
                and valid[-1]["event"] == "end",
                "samples": valid,
            }
        )
    complete = bool(processes) and not errors and all(p["complete"] for p in processes)
    return {
        "status": "complete" if complete else "partial" if processes or errors else "unmeasured",
        "processes_started": len(processes) if processes else None,
        "processes_ended": sum(p["complete"] for p in processes) if processes else None,
        "observed_totals": {
            key: sum(p["samples"][-1][key] for p in processes) if processes else None
            for key in counters
        },
        "sql_profile_ms": sum(p["samples"][-1]["sql_ms"] for p in processes)
        if processes
        and all(
            isinstance(p["samples"][-1].get("sql_ms"), (int, float))
            and math.isfinite(p["samples"][-1]["sql_ms"])
            for p in processes
        )
        else None,
        "processes": processes,
        "errors": errors,
        "limits": [
            "Only instrumented lf processes; excludes Git, providers and other executables",
            "SQLite statement starts (including PRAGMAs, writes and triggers), not only SELECTs",
            "Rows emitted by SQLite, not underlying rows scanned; main store connections only",
            "Cumulative one-second samples; missing end means counts are lower bounds",
            "Counters and a writer add overhead; use the same instrumentation in both builds",
        ],
    }


def _stop(process: subprocess.Popen) -> None:
    # Every caller creates an owned process group. Its leader can exit while
    # descendants still hold pipes or write receipts, so poll() cannot settle it.
    try:
        os.killpg(process.pid, signal.SIGTERM)
    except ProcessLookupError:
        pass
    try:
        process.wait(timeout=5)
    except subprocess.TimeoutExpired:
        pass
    try:
        os.killpg(process.pid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    process.wait()


def _backup_database(source: Path, destination: Path) -> None:
    with (
        closing(sqlite3.connect(source.resolve().as_uri() + "?mode=ro", uri=True)) as source_db,
        closing(sqlite3.connect(destination)) as target,
    ):
        source_db.backup(target)
    destination.chmod(0o600)


def _snapshot(source: Path, output: Path) -> None:
    output.mkdir(parents=True, exist_ok=False, mode=0o700)
    database = output / "loopflow.db"
    _backup_database(source, database)
    with sqlite3.connect(database) as target:
        tables = [
            row[0] for row in target.execute("SELECT name FROM sqlite_master WHERE type='table'")
        ]
        counts = {
            name: target.execute(
                'SELECT count(*) FROM "' + name.replace('"', '""') + '"'
            ).fetchone()[0]
            for name in tables
        }
    with database.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    _write(
        output / "snapshot.json",
        {
            "captured_at": datetime.now(timezone.utc).isoformat(),
            "sha256": digest,
            "counts": counts,
        },
    )


def _test_command(
    test_filter: str, environment: dict[str, str], optimized: bool = False
) -> list[str]:
    swift = Path(subprocess.check_output(["xcrun", "--find", "swift"], text=True).strip())
    platform_path = Path(
        subprocess.check_output(
            ["xcrun", "--sdk", "macosx", "--show-sdk-platform-path"], text=True
        ).strip()
    )
    developer = platform_path / "Developer"
    environment["DYLD_FRAMEWORK_PATH"] = ":".join(
        str(developer / "Library" / name) for name in ["Frameworks", "PrivateFrameworks"]
    )
    environment["DYLD_LIBRARY_PATH"] = str(developer / "usr/lib")
    command = [
        str(swift.parent.parent / "libexec/swift/pm/swiftpm-testing-helper"),
        "--test-bundle-path",
        str(
            REPO
            / f"swift/.build/{'release' if optimized else 'debug'}/LoopflowSwiftPackageTests.xctest"
            / "Contents/MacOS/LoopflowSwiftPackageTests"
        ),
        "--testing-library",
        "swift-testing",
        "--filter",
        test_filter,
    ]
    return command


def _transport_directory(lf_home: Path) -> Path:
    """Where lf puts Session transport sockets for `lf_home` (transport::directory)."""
    digest = hashlib.sha256(os.fsencode(lf_home.resolve())).hexdigest()[:16]
    directory = Path("/tmp").resolve() / f"lf-{os.geteuid()}-{digest}"
    directory.mkdir(mode=0o700, exist_ok=True)
    return directory


def _native_command(
    test_filter: str,
    environment: dict[str, str],
    output: Path,
    optimized: bool = False,
    *,
    transport: Path | None = None,
    atomic_temp_prefix: Path | None = None,
) -> list[str]:
    command = _test_command(test_filter, environment, optimized)
    app_home = output / "app-home"
    app_home.mkdir(exist_ok=True)
    environment.update(HOME=str(app_home), TMPDIR=str(app_home))
    parameters = {
        "HOME": str(output),
        "CODE": str(REPO),
        "HELPER": command[0],
        "TRANSPORT": str(transport or app_home),
    }
    policy = REPO / "scripts/desktop-performance.sb"
    if atomic_temp_prefix:
        prefix = re.escape(str(atomic_temp_prefix))
        policy_text = policy.read_text()
        policy = output / "native-policy.sb"
        policy.write_text(
            policy_text
            + f'\n(allow file-read-data file-write* (regex #"^{prefix}[A-Za-z0-9]+(/|$)"))\n'
        )
    sandbox = ["/usr/bin/sandbox-exec"]
    for name, value in parameters.items():
        sandbox += ["-D", f"{name}={Path(value).resolve()}"]
    # sandbox-exec is SIP-protected and strips DYLD_* from its environment.
    # Set only the test framework paths after crossing that boundary.
    loader = [
        f"{name}={environment[name]}" for name in ("DYLD_FRAMEWORK_PATH", "DYLD_LIBRARY_PATH")
    ]
    return sandbox + [
        "-f",
        str(policy),
        "/usr/bin/env",
        *loader,
        *command,
    ]


def _run_process(
    command: list[str],
    environment: dict[str, str],
    log: TextIO,
    timeout: float,
) -> tuple[int, str | None]:
    interrupted = False

    def _terminate(signum: int, frame: FrameType | None) -> None:
        nonlocal interrupted
        interrupted = True

    previous = signal.signal(signal.SIGTERM, _terminate)
    try:
        process = subprocess.Popen(
            command,
            cwd=REPO,
            env=environment,
            stdout=log,
            stderr=subprocess.STDOUT,
            start_new_session=True,
        )
        deadline = time.monotonic() + timeout
        outcome = None
        try:
            while not interrupted:
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    outcome = "timeout"
                    break
                try:
                    process.wait(timeout=min(remaining, 0.1))
                    break
                except subprocess.TimeoutExpired:
                    pass
        except KeyboardInterrupt:
            interrupted = True
        except BaseException:
            _stop(process)
            raise
        if interrupted:
            outcome = "interrupted"
        if outcome:
            _stop(process)
        return process.returncode, outcome
    finally:
        signal.signal(signal.SIGTERM, previous)


def _terminal_feedback(output: Path, baseline: Path | None, mounted: bool) -> int:
    output.mkdir(parents=True, exist_ok=False)
    # No provider transcript or account is needed for the contained renderer fixture.
    lines = ["\x1b[2J\x1b[Hterminal feedback", "error alpha", "error 界 e\u0301"]
    for index in range(16):
        lines.append(f"\x1b[38;5;{index}mANSI {index:02d} error\x1b[0m")
    lines += [
        "\x1b[38;2;68;34;34mdark red\x1b[0m \x1b[38;2;34;68;34mdark green\x1b[0m",
        "\x1b[2mfaint error\x1b[0m \x1b[7minverse\x1b[0m \x1b[8mconcealed\x1b[0m",
        "\x1b]133;A\x07$ \x1b]133;B\x07false\r\n\x1b]133;C\x07failed output\r\n\x1b]133;D;1\x07",
        "\x1b]133;A\x07$ \x1b]133;B\x07",
        "feedback-ready",
    ]
    payload = ("\r\n".join(lines) + "\r\n").encode()
    fixture_input = output / "terminal-feedback.ansi"
    fixture_input.write_bytes(payload)
    metadata = {
        "source": _sources(),
        "artifact_manifest_sha256": hashlib.sha256(
            (REPO / "swift/Package.swift").read_bytes()
        ).hexdigest(),
        "input_sha256": hashlib.sha256(payload).hexdigest(),
        "configuration": "isolated default Ghostty configuration; minimum-contrast=3",
        "viewport_points": [800, 480],
        "visible_panes": 1,
        "font_points": 13,
        "scenarios": ["idle", "typing", "copy", "find", "retained-return"],
        "build": "release with testing enabled",
        "mounted": mounted,
        "presented_pixels": "unmeasured; action_to_draw_call_ms is a diagnostic only",
        "gpu_time": "unmeasured; collect with native Instruments for demo",
        "status": "fixture prepared",
    }
    if baseline:
        prior = json.loads((baseline / "terminal-feedback.json").read_text())
        metadata["baseline"] = str(baseline.resolve())
        metadata["comparable_fixture"] = all(
            prior.get(key) == metadata[key]
            for key in (
                "input_sha256",
                "configuration",
                "viewport_points",
                "visible_panes",
                "font_points",
                "build",
            )
        )
    result = 0
    if mounted:
        with (output / "native.log").open("w") as log:
            result, failure = _run_process(
                BUILD_COMMAND + OPTIMIZED_FLAGS, os.environ.copy(), log, timeout=600
            )
            if not result and not failure:
                environment = {"PATH": os.environ.get("PATH", "/usr/bin:/bin")}
                environment.update(
                    LOOPFLOW_NATIVE_TESTS="1",
                    LOOPFLOW_TERMINAL_FEEDBACK_INPUT=str(fixture_input),
                    LOOPFLOW_TERMINAL_FEEDBACK_OUTPUT=str(output / "observations.json"),
                )
                command = _native_command(
                    "TerminalFeedbackTests", environment, output, optimized=True
                )
                result, failure = _run_process(
                    ["/usr/bin/time", "-l", *command], environment, log, timeout=120
                )
            metadata["status"] = "failed" if result or failure else "native diagnostics complete"
            metadata["failure"] = failure
            result = 1 if result or failure else 0
    _write(output / "terminal-feedback.json", metadata)
    print(output / "terminal-feedback.json")
    return result


def _host_load(processes: str) -> dict:
    # ps reports 100% per core. Keep executable names, never command arguments.
    rows = []
    for line in processes.splitlines():
        fields = line.strip().split(maxsplit=1)
        if len(fields) != 2:
            continue
        try:
            cpu = float(fields[0])
        except ValueError:
            continue
        if math.isfinite(cpu) and cpu >= 0:
            rows.append((cpu, Path(fields[1]).name))
    return {
        "cpu_percent": round(sum(cpu for cpu, _ in rows), 2),
        "top": [
            {"cpu_percent": cpu, "executable": name} for cpu, name in sorted(rows, reverse=True)[:8]
        ],
    }


def _preflight(output: Path, seconds: int = 60) -> int:
    """Observe this host before a trial; never interrupt unrelated processes."""
    output.mkdir(parents=True, exist_ok=False)
    rows = []
    reason = None
    for _ in range(seconds):
        try:
            processes = subprocess.check_output(["ps", "-A", "-o", "pcpu=,comm="], text=True)
        except (OSError, subprocess.SubprocessError):
            reason = "Host CPU observation unavailable; no trial started"
            break
        load = _host_load(processes)
        load.update(time=datetime.now(timezone.utc).isoformat(), load_average=os.getloadavg())
        rows.append(load)
        if load["cpu_percent"] > 10:
            reason = (
                "Background process CPU exceeds 0.1 core; "
                "trial rejected without stopping other work"
            )
            break
        if len(rows) < seconds:
            time.sleep(1)
    if seconds < 60 and reason is None:
        reason = "Diagnostic sample only; fewer than 60 quiet samples"
    native = None
    if reason is None:
        # These APIs only inspect access; neither requests a permission dialog.
        probe_command = [
            "xcrun",
            "swift",
            "-e",
            "import AppKit; import CoreGraphics; import ApplicationServices; "
            r'print("display=\(NSScreen.screens.count) '
            r'capture=\(CGPreflightScreenCaptureAccess()) input=\(AXIsProcessTrusted())")',
        ]
        probe_log = output / "native-probe.log"
        try:
            with probe_log.open("w") as log:
                code, outcome = _run_process(probe_command, os.environ.copy(), log, timeout=60)
            capabilities = probe_log.read_text().strip()
            native = {"exit_code": code, "outcome": outcome, "capabilities": capabilities}
            if code or outcome or "display=0" in capabilities or "display=" not in capabilities:
                reason = "Native display preflight unavailable; no permissions requested"
        except OSError as error:
            native = {"exit_code": None, "reason": str(error)}
            reason = "Native capability probe unavailable; no permissions requested"
    report = {
        "schema": 1,
        "host": platform.node(),
        "os": platform.platform(),
        "logical_cpus": os.cpu_count(),
        "samples": rows,
        "native": native,
        "status": "rejected" if reason else "ready",
        "reason": reason,
        "quiet_threshold_cpu_percent": 10,
        "limits": [
            "ps CPU is a recent average, not a frame-time measurement",
            "Thermal state, swap and whole-trial background load still need capture",
            "Capture/input trust applies to the probe identity; the signed app may differ",
            "Mounted controls and owned-window bitmap capture need no external "
            "HID/screen-capture access",
        ],
    }
    _write(output / "preflight.json", report)
    print(output / "preflight.json")
    return 1 if reason else 0


def main() -> int:
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    commands = parser.add_subparsers(dest="command", required=True)
    preflight = commands.add_parser(
        "preflight", help="Observe load and native access on this host; never stops other work"
    )
    preflight.add_argument("--output", type=Path, required=True)
    preflight.add_argument("--seconds", type=int, default=60)
    feedback = commands.add_parser(
        "terminal-feedback",
        help="Prepare paired terminal fixtures and optional contained native diagnostics",
    )
    feedback.add_argument("--output", type=Path, required=True)
    feedback.add_argument("--baseline", type=Path)
    feedback.add_argument("--mounted", action="store_true")
    snapshot_command = commands.add_parser("snapshot", help="Consistent private SQLite backup")
    snapshot_command.add_argument("--database", type=Path, required=True)
    snapshot_command.add_argument("--output", type=Path, required=True)
    volume = commands.add_parser(
        "volume", help="Summarize instrumented CLI receipts; launches nothing"
    )
    volume.add_argument("directory", type=Path)
    args = parser.parse_args()
    if args.command == "preflight":
        if args.seconds < 1:
            parser.error("--seconds must be positive")
        return _preflight(args.output.resolve(), args.seconds)
    if args.command == "terminal-feedback":
        return _terminal_feedback(args.output.resolve(), args.baseline, args.mounted)
    if args.command == "snapshot":
        _snapshot(args.database, args.output)
        print(args.output / "snapshot.json")
        return 0
    result = _cli_volume(args.directory)
    print(json.dumps(result, indent=2))
    return 0 if result["status"] == "complete" else 1


if __name__ == "__main__":
    raise SystemExit(main())
