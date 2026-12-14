from __future__ import annotations

import hashlib
import json
import os
import signal
import sqlite3
import subprocess
import sys
import time
from pathlib import Path

import pytest

from scripts import desktop_performance as performance


@pytest.mark.parametrize("leader_exited", [False, True])
def test_cleanup_closes_descendant_pipes_even_after_leader_exit(leader_exited: bool) -> None:
    child = (
        "import signal, time; signal.signal(signal.SIGTERM, signal.SIG_IGN); "
        "print('ready', flush=True); time.sleep(60)"
    )
    leader = (
        "import subprocess, sys, time; "
        f"subprocess.Popen([sys.executable, '-c', {child!r}]); "
        f"time.sleep({0 if leader_exited else 60})"
    )
    process = subprocess.Popen(
        [sys.executable, "-c", leader],
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        start_new_session=True,
    )
    try:
        assert process.stdout.readline() == "ready\n"
        if leader_exited:
            assert process.wait(timeout=5) == 0
        performance._stop(process)
        # EOF requires the surviving descendant to close its inherited pipes.
        assert process.communicate(timeout=5) == ("", "")
    except BaseException:
        try:
            os.killpg(process.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        process.wait()
        raise


@pytest.mark.parametrize("termination", ["signal", "timeout"])
def test_interruption_stops_owned_benchmark_and_returns_outcome(
    tmp_path: Path, termination: str
) -> None:
    ready = tmp_path / "ready"
    child = (
        "import os, time; from pathlib import Path; "
        f"staged = Path({str(ready)!r} + '.tmp'); staged.write_text(str(os.getpid())); "
        f"staged.rename({str(ready)!r}); time.sleep(60)"
    )
    script = (
        "import json, os, sys; from scripts import desktop_performance as p; "
        f"result = p._run_process([sys.executable, '-c', {child!r}], "
        f"os.environ.copy(), sys.stderr, {2 if termination == 'timeout' else 30}); "
        "print(json.dumps(result))"
    )
    runner = subprocess.Popen(
        [sys.executable, "-c", script],
        cwd=performance.REPO,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    child_pid = None
    try:
        deadline = time.monotonic() + 10
        while not ready.exists() and time.monotonic() < deadline:
            time.sleep(0.01)
        assert ready.exists(), "Owned benchmark did not start"
        child_pid = int(ready.read_text())
        if termination == "signal":
            runner.send_signal(signal.SIGTERM)
        stdout, stderr = runner.communicate(timeout=10)
        assert runner.returncode == 0, stderr
        code, outcome = json.loads(stdout)
        assert code != 0
        assert outcome == ("interrupted" if termination == "signal" else "timeout")
        with pytest.raises(ProcessLookupError):
            os.kill(child_pid, 0)
    finally:
        if runner.poll() is None:
            runner.kill()
            runner.wait()
        if child_pid is not None:
            try:
                os.killpg(child_pid, signal.SIGKILL)
            except ProcessLookupError:
                pass


def test_snapshot_preserves_committed_wal_history_without_mutating_source(tmp_path: Path) -> None:
    source = tmp_path / "live.db"
    with sqlite3.connect(source) as database:
        database.execute("PRAGMA journal_mode=WAL")
        database.execute("CREATE TABLE history(id INTEGER PRIMARY KEY, text TEXT)")
        database.executemany(
            "INSERT INTO history(text) VALUES (?)", [(f"event {i}",) for i in range(1000)]
        )
        database.commit()
        output = tmp_path / "snapshot"
        performance._snapshot(source, output)
        database.execute("INSERT INTO history(text) VALUES ('later')")
        database.commit()
        with sqlite3.connect(output / "loopflow.db") as copy:
            assert copy.execute("SELECT count(*) FROM history").fetchone()[0] == 1000
            assert (
                copy.execute("SELECT text FROM history WHERE id=1000").fetchone()[0] == "event 999"
            )
        assert database.execute("SELECT count(*) FROM history").fetchone()[0] == 1001
    manifest = json.loads((output / "snapshot.json").read_text())
    assert manifest["counts"]["history"] == 1000
    assert manifest["sha256"] == hashlib.sha256((output / "loopflow.db").read_bytes()).hexdigest()
    assert (output.stat().st_mode & 0o777) == 0o700


def test_terminal_feedback_prepares_comparable_inputs_without_a_display(tmp_path: Path) -> None:
    baseline = tmp_path / "before"
    candidate = tmp_path / "after"
    for output, prior in ((baseline, None), (candidate, baseline)):
        subprocess.run(
            [
                sys.executable,
                str(performance.REPO / "scripts/desktop_performance.py"),
                "terminal-feedback",
                "--output",
                str(output),
                *(["--baseline", str(prior)] if prior else []),
            ],
            check=True,
        )
    feedback = json.loads((candidate / "terminal-feedback.json").read_text())
    payload = (candidate / "terminal-feedback.ansi").read_bytes()
    assert feedback["comparable_fixture"]
    assert feedback["input_sha256"] == hashlib.sha256(payload).hexdigest()
    assert feedback["status"] == "fixture prepared"
    assert not (candidate / "observations.json").exists()


def test_cli_volume_keeps_partial_counts_and_missing_measurements(tmp_path: Path) -> None:
    assert performance._cli_volume(tmp_path)["observed_totals"]["statements"] is None
    start = {
        "event": "start",
        "pid": 7,
        "time": 10,
        "elapsed_ms": 0,
        "connections": 0,
        "statements": 0,
        "rows": 0,
    }
    sample = {
        **start,
        "event": "sample",
        "time": 11,
        "elapsed_ms": 1000,
        "connections": 2,
        "statements": 12,
        "rows": 41,
    }
    path = tmp_path / "lf-7-owned.jsonl"
    path.write_text("\n".join(json.dumps(e) for e in [start, sample]) + '\n{"event":')
    partial = performance._cli_volume(tmp_path)
    assert partial["status"] == "partial"
    assert partial["processes_ended"] == 0
    assert partial["observed_totals"]["statements"] == 12
    assert partial["errors"]
    path.write_text("\n".join(json.dumps(e) for e in [start, sample, {**sample, "event": "end"}]))
    complete = performance._cli_volume(tmp_path)
    assert complete["status"] == "complete"
    assert complete["processes_started"] == complete["processes_ended"] == 1
    assert complete["observed_totals"]["statements"] == 12  # cumulative, not 24


@pytest.mark.parametrize("change", [{"statements": 1}, {"pid": 8}, {"elapsed_ms": -1}])
def test_cli_volume_rejects_counter_reset_or_identity_change(tmp_path: Path, change: dict) -> None:
    start = {
        "event": "start",
        "pid": 7,
        "time": 10,
        "elapsed_ms": 0,
        "connections": 1,
        "statements": 12,
        "rows": 41,
    }
    end = {**start, "event": "end", **change}
    (tmp_path / "lf-7-owned.jsonl").write_text("\n".join(json.dumps(e) for e in [start, end]))
    result = performance._cli_volume(tmp_path)
    assert result["status"] == "partial"
    assert result["errors"]
    assert result["processes_ended"] == 0


def test_host_load_reports_cores_without_retaining_process_arguments() -> None:
    load = performance._host_load(
        "100.0 /usr/bin/python3\n"
        " 7.5 /Applications/Example App.app/Contents/MacOS/Example App\n"
        "not-a-number /usr/bin/no\nnan /usr/bin/no\n"
    )
    assert load["cpu_percent"] == 107.5
    assert load["top"] == [
        {"cpu_percent": 100.0, "executable": "python3"},
        {"cpu_percent": 7.5, "executable": "Example App"},
    ]


def test_preflight_retains_contamination_and_does_not_launch_native_probe(
    tmp_path, monkeypatch
) -> None:
    monkeypatch.setattr(
        performance.subprocess, "check_output", lambda *args, **kwargs: "125.0 /usr/bin/python3\n"
    )
    monkeypatch.setattr(performance.platform, "platform", lambda: "fixture")
    result = performance._preflight(tmp_path / "trial")
    report = json.loads((tmp_path / "trial/preflight.json").read_text())
    assert result == 1
    assert report["status"] == "rejected"
    assert report["samples"][0]["cpu_percent"] == 125
    assert report["native"] is None


def test_cli_volume_separates_sql_profile_time_from_process_wall_time(tmp_path: Path) -> None:
    base = dict(
        event="start", pid=1, time=1, elapsed_ms=0, connections=0, statements=0, rows=0, sql_ms=0
    )
    end = dict(
        base, event="end", time=2, elapsed_ms=1000, connections=1, statements=10, rows=1, sql_ms=12
    )
    (tmp_path / "lf-1.jsonl").write_text(json.dumps(base) + "\n" + json.dumps(end) + "\n")
    report = performance._cli_volume(tmp_path)
    assert report["sql_profile_ms"] == 12
    del base["sql_ms"]
    del end["sql_ms"]
    (tmp_path / "lf-1.jsonl").write_text(json.dumps(base) + "\n" + json.dumps(end) + "\n")
    assert performance._cli_volume(tmp_path)["sql_profile_ms"] is None


def test_missing_host_observation_retains_a_rejected_report(tmp_path, monkeypatch) -> None:
    def unavailable(*args, **kwargs):
        raise FileNotFoundError("ps")

    monkeypatch.setattr(performance.subprocess, "check_output", unavailable)
    assert performance._preflight(tmp_path / "trial") == 1
    report = json.loads((tmp_path / "trial/preflight.json").read_text())
    assert report["status"] == "rejected"
    assert report["samples"] == []
    assert report["native"] is None


def test_short_quiet_sample_cannot_qualify_a_host(tmp_path, monkeypatch) -> None:
    monkeypatch.setattr(performance.subprocess, "check_output", lambda *a, **k: "0.0 fixture\n")
    assert performance._preflight(tmp_path / "trial", seconds=1) == 1
    report = json.loads((tmp_path / "trial/preflight.json").read_text())
    assert report["status"] == "rejected"
    assert "fewer than 60" in report["reason"]
    assert report["native"] is None
