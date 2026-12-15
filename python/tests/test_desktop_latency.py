import asyncio
import json
import sqlite3
import subprocess
import sys
import tempfile
from contextlib import closing
from html import unescape
from pathlib import Path

import pytest
from benchmarks import desktop_latency
from benchmarks.desktop_latency import _relay
from desktop_performance import _backup_database


def test_desktop_backup_copies_committed_wal_rows_without_touching_source(tmp_path: Path) -> None:
    source = tmp_path / "source.db"
    target = tmp_path / "copy.db"
    with closing(sqlite3.connect(source)) as live:
        live.execute("PRAGMA journal_mode=WAL")
        live.execute("PRAGMA wal_autocheckpoint=0")
        live.execute("CREATE TABLE retained (id INTEGER PRIMARY KEY)")
        live.execute("INSERT INTO retained VALUES (1)")
        live.commit()
        assert source.with_suffix(".db-wal").stat().st_size > 0
        live.execute("INSERT INTO retained VALUES (2)")
        _backup_database(source, target)

        with closing(sqlite3.connect(target)) as copy, copy:
            assert copy.execute("SELECT id FROM retained").fetchall() == [(1,)]
            copy.execute("DELETE FROM retained")
        assert live.execute("SELECT id FROM retained").fetchall() == [(1,), (2,)]


def test_desktop_relay_preserves_large_bidirectional_payloads() -> None:
    async def exercise(root: Path) -> None:
        request = b"work.tree\n"
        answer = b"desktop" * 192_000

        async def respond(reader, writer):
            try:
                assert await reader.readexactly(len(request)) == request
                writer.write(answer)
                await writer.drain()
            finally:
                writer.close()
                await writer.wait_closed()

        async with await asyncio.start_unix_server(respond, root / "upstream"):
            async with _relay(root / "relay", root / "upstream", rtt_ms=20):
                reader, writer = await asyncio.open_unix_connection(root / "relay")
                try:
                    writer.write(request)
                    await writer.drain()
                    assert await asyncio.wait_for(reader.read(), timeout=5) == answer
                finally:
                    writer.close()
                    await writer.wait_closed()
        assert not (root / "relay").exists()

    with tempfile.TemporaryDirectory(dir="/tmp", prefix="lf-desktop-test-") as directory:
        asyncio.run(exercise(Path(directory)))


@pytest.mark.parametrize("flags", [[], ["--native"]])
def test_desktop_latency_requires_explicit_db(tmp_path, monkeypatch, capsys, flags):
    monkeypatch.setenv("HOME", str(tmp_path))
    monkeypatch.setattr(sys, "argv", ["desktop_latency.py", *flags])

    with pytest.raises(SystemExit) as error:
        desktop_latency.main()

    assert error.value.code == 2
    assert "--db" in capsys.readouterr().err.splitlines()[-1]


def _benchmark_cli(tmp_path, monkeypatch, *flags):
    binary, source, report = (tmp_path / name for name in ("lf", "private.db", "report.html"))
    binary.touch(mode=0o700)
    source.touch()
    monkeypatch.setenv("LOOPFLOW_TEST_LF", str(binary))
    monkeypatch.setattr(desktop_latency.platform, "system", lambda: "Darwin")
    monkeypatch.setattr(desktop_latency.platform, "mac_ver", lambda: ("26.0", (), ""))
    monkeypatch.setattr(
        sys, "argv", ["desktop_latency.py", *flags, "--db", str(source), "--report", str(report)]
    )
    return binary, report


def test_native_desktop_reports_incompatible_lf_before_build(tmp_path, monkeypatch, capsys):
    binary, report = _benchmark_cli(tmp_path, monkeypatch, "--native")
    desktop = json.loads(
        (desktop_latency.REPO / "tests/fixtures/dto/server_schema.json").read_text()
    )
    stale = desktop["x-min-revision"] - 1

    def check_output(command, **_):
        if command == [binary, "--version"]:
            return "lf fixture"
        if command[0] in ("git", "swift"):
            return "version"
        assert command == [binary, "server", "describe", "--json"]
        return json.dumps({"x-min-revision": stale, "x-revision": stale}).encode()

    def unexpected(*_, **__):
        raise AssertionError("an incompatible pair must not build or start the benchmark")

    monkeypatch.setattr(desktop_latency.subprocess, "check_output", check_output)
    monkeypatch.setattr(desktop_latency.subprocess, "run", unexpected)
    monkeypatch.setattr(desktop_latency, "_run", unexpected)

    assert desktop_latency.main() == 1
    diagnostic = f"selected lf serves {stale}–{stale}. Use a matching lf with LOOPFLOW_TEST_LF."
    assert diagnostic in capsys.readouterr().out
    assert diagnostic in report.read_text()


def test_native_desktop_trials_keep_route_samples_and_incomplete_observations(
    tmp_path, monkeypatch
):
    local, relay = tmp_path / "local.sock", tmp_path / "relay.sock"
    tried = []
    prefixes = []
    toggles = {
        "tui_to_chat_draw": 15,
        "chat_to_tui_draw": 10,
        "loaded_tui_to_chat_draw": 23,
        "loaded_chat_to_tui_draw": 16,
    }

    def command(_filter, _env, _output, *, optimized, transport, atomic_temp_prefix):
        assert optimized
        assert transport == tmp_path
        prefixes.append(atomic_temp_prefix)
        return ["test-helper"]

    def run(command, *, env, **_):
        directory = Path(env["LF_DESKTOP_MEASUREMENT"])
        trial = json.loads((directory / "trial.json").read_text())
        snapshot = json.loads((directory / "desktop-snapshot.json").read_text())
        assert trial["cachedWorks"] == len(snapshot["work"]["works"])
        assert trial["terminalCount"] == 6
        assert not any("capture" in key.lower() for key in trial)
        assert prefixes[-1].name == f"NSIRD_{trial['processName']}_"
        staging = tmp_path / f"{prefixes[-1].name}owned"
        staging.mkdir()
        tried.append((trial["socket"], trial["checkpointWork"]))
        durations = dict.fromkeys(desktop_latency.NATIVE_METRICS, 1.0) | toggles
        durations.update(open_echo_action=20.0, outliner_return_draw=23.0, toggle_pty_resizes=0)
        if trial["socket"] == str(relay):
            del durations["cached_tree_draw"]
            if len(tried) == 2:
                durations["outliner_scroll_draw"] = False
            durations["toggle_pty_resizes"] = 1
        (directory / "result.json").write_text(
            json.dumps({"display": True, "measurements": durations})
        )
        return subprocess.CompletedProcess(command, 0)

    monkeypatch.setattr(desktop_latency, "_native_command", command)
    monkeypatch.setattr(desktop_latency, "_foundation_temporary_items", lambda: tmp_path)
    monkeypatch.setattr(
        desktop_latency,
        "_prepare_native_inputs",
        lambda _, count: ("session", list(map(str, range(count)))),
    )
    monkeypatch.setattr(desktop_latency.subprocess, "run", run)
    rows = {}
    failures = desktop_latency._measure_native(
        tmp_path,
        desktop_latency.Machine(tmp_path, tmp_path, tmp_path / "server.log"),
        "machine",
        {"local": local, "rtt_50ms": relay},
        "owned",
        {"works": [{}]},
        [],
        2,
        rows,
    )
    assert tried == [(str(local), "0"), (str(relay), "1"), (str(relay), "2"), (str(local), "3")]
    assert len(set(prefixes)) == 4
    assert not list(tmp_path.glob("NSIRD_*"))
    assert set(rows) == {
        f"{name}_{route}"
        for name in desktop_latency.NATIVE_METRICS
        for route in ("local", "rtt_50ms")
    }
    assert rows["cached_tree_draw_local"].values == [1.0, 1.0]
    missing = rows["cached_tree_draw_rtt_50ms"]
    assert not missing.values and missing.errors == 2
    assert missing.columns()[:3] == ["unavailable"] * 3
    assert rows["outliner_scroll_draw_rtt_50ms"].values == [1.0]
    assert rows["outliner_return_draw_local"].values == [23.0, 23.0]
    for name, ms in toggles.items():
        for route in ("local", "rtt_50ms"):
            assert rows[f"{name}_{route}"].values == [ms, ms]
    assert rows["toggle_pty_resizes_local"].values == [0, 0]
    assert rows["toggle_pty_resizes_rtt_50ms"].values == [1, 1]
    assert failures == [
        "open_echo_action_local p95 20.00 ms exceeds <16 ms.",
        "cached_tree_draw_rtt_50ms has 0 of 2 samples.",
        "open_echo_action_rtt_50ms p95 20.00 ms exceeds <16 ms.",
        "outliner_scroll_draw_rtt_50ms has 1 of 2 samples.",
        "toggle_pty_resizes_rtt_50ms observed redundant size calls.",
    ]
    assert "first_compositor_capture_local" not in rows


def test_every_native_budget_has_a_measurement():
    budgets = json.loads(desktop_latency.BUDGETS_PATH.read_text())
    assert budgets["desktop_native"].keys() <= desktop_latency.NATIVE_METRICS.keys()


def test_server_rows_show_which_limits_failed():
    rows = {}
    quiet = dict(cpu_percent=12, threads=28, spawns=45, store_opens=4, elapsed_s=35, frames=2)
    writes = dict(cpu_percent=5, threads=27, spawns=1, store_opens=2, elapsed_s=10, frames=19)
    assert desktop_latency._server_samples({"quiet": quiet, "db_writes": writes}, rows) == [
        "quiet: threads 28 >= 28",
        "quiet: store_opens 4 > 2",
        "db_writes: spawns 1 > 0",
    ]
    assert {name for name, row in rows.items() if "exceeds ceiling" in row.columns()} == {
        "server_threads_quiet",
        "server_store_opens_quiet",
        "server_spawns_db_writes",
    }
    assert "within ceiling, misses target" in rows["server_cpu_quiet"].columns()
    assert "meets target" in rows["server_cpu_db_writes"].columns()
    quiet.update(threads=27, store_opens=2)
    assert desktop_latency._server_samples({"quiet": quiet}, rows) == [
        "desktop_server: missing db_writes phase."
    ]
    for name, row in rows.items():
        if name.endswith("_db_writes"):
            assert row.errors == 1 and not row.values


def test_report_compares_the_same_samples_to_distinct_limits(tmp_path, capsys):
    report = tmp_path / "report.html"
    metrics = desktop_latency.NATIVE_METRICS
    sample = desktop_latency.Samples
    rows = {
        "open_echo_action_local": sample(metrics["open_echo_action"], [16], ceiling=16),
        "steer_echo_action_local": sample(metrics["steer_echo_action"], [0.3]),
        "open_echo_draw_local": sample(metrics["open_echo_draw"], [20], ceiling=700),
        "palette_query_draw_local": sample(metrics["palette_query_draw"], [16.7]),
        "checkpoint_ack_local": sample(metrics["checkpoint_ack"], [65]),
        "toggle_pty_resizes_local": sample(metrics["toggle_pty_resizes"], [0]),
    }
    reading = dict(cpu_percent=1, threads=27, spawns=0, store_opens=2, elapsed_s=35, frames=2)
    assert not desktop_latency._server_samples({"quiet": reading, "db_writes": reading}, rows)
    desktop_latency._report(report, "fixture", rows, [])
    output = capsys.readouterr().out
    for text in [output, unescape(report.read_text())]:
        assert "#2164 ceiling" in text and "fb32aa target" in text
        echo, rest = text.split("Drawn frames")
        draws, rest = rest.split("Server & SQLite phases")
        server, rest = rest.split("Receipts & counts")
        receipts, unavailable = rest.split("Unavailable observations")
        assert "UI echo" in echo and "open_echo_action_local" in echo and "exceeds ceiling" in echo
        assert "steer_echo_action_local" in echo and "meets target" in echo
        assert "open_echo_draw_local" in draws and "within ceiling, misses target" in draws
        assert "palette_query_draw_local" in draws and draws.count("misses target") == 2
        assert "source" in echo and "copied store" in echo and "synthetic Session" in echo
        assert "≤1 %" in server and "meets target" in server
        assert "checkpoint_ack_local" in receipts and "synthetic single-checkpoint Flow" in receipts
        assert "toggle_pty_resizes_local" in receipts and "meets target" in receipts
        assert all(name in unavailable for name in desktop_latency.UNAVAILABLE)
        assert "screen capture disabled" in unavailable
        assert all(text.count(name) == 1 for name in rows)


def test_server_only_report_disclaims_native_responsiveness(tmp_path, monkeypatch, capsys):
    _, report = _benchmark_cli(tmp_path, monkeypatch)
    monkeypatch.setattr(desktop_latency.subprocess, "check_output", lambda *a, **kw: "fixture")

    async def server_only(*_):
        return []

    monkeypatch.setattr(desktop_latency, "_run", server_only)
    assert desktop_latency.main() == 0
    for text in (report.read_text(), capsys.readouterr().out):
        assert "Native responsiveness not measured" in text
        assert "macOS 26.0" in text and "head fixture" in text
        assert "private.db" not in text
        assert "--db $DB" in text


def test_startup_lock_holds_do_not_count_as_steady_state(tmp_path: Path) -> None:
    log = tmp_path / "lf.log"
    startup = b"WARN held the store write lock for 8s\n"
    steady = b"WARN held the store write lock for 1s\nother\n"
    log.write_bytes(startup + steady)

    assert desktop_latency._slow_write_counts(log, len(startup)) == (1, 1)
    assert desktop_latency._slow_write_counts(log, len(startup + steady)) == (2, 0)


def test_server_log_prefers_the_journal(tmp_path: Path) -> None:
    machine = desktop_latency.Machine(tmp_path, tmp_path / "t", tmp_path / "server.log")
    assert desktop_latency._server_log(machine) == machine.log
    journal = tmp_path / ".lf" / "logs" / "lf.log"
    journal.parent.mkdir(parents=True)
    journal.write_bytes(b"")
    assert desktop_latency._server_log(machine) == journal


def test_writer_load_leaves_no_chat_pane_on_the_native_composer_work(tmp_path):
    machine = desktop_latency.Machine(tmp_path, tmp_path, tmp_path / "server.log")
    machine.database.parent.mkdir()
    with closing(sqlite3.connect(machine.database)) as db:
        db.execute(
            "CREATE TABLE agent_sessions(id TEXT PRIMARY KEY, title, title_source, created_at, "
            "cwd, input_published, task_id, work_source)"
        )
        db.execute("INSERT INTO agent_sessions(id) VALUES ('existing')")
        db.commit()
        with desktop_latency._writers(machine, "owned", {}):
            assert db.execute(
                "SELECT count(*) FROM agent_sessions WHERE task_id='owned'"
            ).fetchone() == (6,)
        assert db.execute("SELECT id FROM agent_sessions").fetchall() == [("existing",)]


def test_unavailable_display_accounts_for_every_unstarted_route(tmp_path, monkeypatch):
    attempts = []

    def no_display(command, *, env, **_):
        directory = Path(env["LF_DESKTOP_MEASUREMENT"])
        attempts.append(directory)
        (directory / "result.json").write_text('{"display":false,"measurements":{}}')
        return subprocess.CompletedProcess(command, 0)

    monkeypatch.setattr(desktop_latency, "_foundation_temporary_items", lambda: tmp_path)
    monkeypatch.setattr(desktop_latency, "_native_command", lambda *a, **kw: ["helper"])
    monkeypatch.setattr(
        desktop_latency, "_prepare_native_inputs", lambda _, count: ("session", ["work"] * count)
    )
    monkeypatch.setattr(desktop_latency.subprocess, "run", no_display)
    samples = {}
    failures = desktop_latency._measure_native(
        tmp_path,
        desktop_latency.Machine(tmp_path, tmp_path, tmp_path / "server.log"),
        "machine",
        {"local": tmp_path / "local.sock", "rtt_50ms": tmp_path / "relay.sock"},
        "owned",
        {"works": [{}]},
        [],
        2,
        samples,
    )
    assert len(attempts) == 1
    assert len(samples) == 2 * len(desktop_latency.NATIVE_METRICS)
    for name, row in samples.items():
        assert row.errors == 2
        assert f"{name} has 0 of 2 samples." in failures
