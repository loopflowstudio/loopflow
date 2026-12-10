import asyncio
import json
import sqlite3
import subprocess
import sys
import tempfile
from contextlib import closing
from pathlib import Path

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


def test_native_desktop_reports_incompatible_lf_before_build(tmp_path, monkeypatch, capsys):
    binary, source, report = (tmp_path / name for name in ("lf", "source.db", "report.html"))
    binary.touch(mode=0o700)
    source.touch()
    monkeypatch.setenv("LOOPFLOW_TEST_LF", str(binary))
    monkeypatch.setattr(desktop_latency.platform, "system", lambda: "Darwin")
    monkeypatch.setattr(
        sys, "argv", ["desktop_latency.py", "--native", "--db", str(source), "--report", str(report)]
    )

    desktop = json.loads((desktop_latency.REPO / "tests/fixtures/dto/server_schema.json").read_text())
    stale = desktop["x-min-revision"] - 1

    def check_output(command, **_):
        if command == [binary, "--version"]:
            return "lf fixture"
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


def test_native_desktop_trials_keep_route_samples_and_incomplete_observations(tmp_path, monkeypatch):
    local, relay = tmp_path / "local.sock", tmp_path / "relay.sock"
    tried = []
    prefixes = []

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
        assert prefixes[-1].name == f"NSIRD_{trial['processName']}_"
        staging = tmp_path / f"{prefixes[-1].name}owned"
        staging.mkdir()
        tried.append((trial["socket"], trial["checkpointWork"]))
        durations = dict.fromkeys(
            desktop_latency.NATIVE_METRICS.keys() - desktop_latency.OPTIONAL_CAPTURE, 1.0
        )
        durations.update(open_echo_draw=5.0, open_echo_action=20.0)
        durations["outliner_return_draw"] = 23.0
        durations.update(
            outliner_scroll_draw=9.0,
            tui_to_chat_draw=15.0,
            chat_to_tui_draw=10.0,
            loaded_tui_to_chat_draw=23.0,
            loaded_chat_to_tui_draw=16.0,
            toggle_pty_resizes=0,
        )
        if trial["socket"] == str(relay):
            del durations["cached_tree_draw"]
            del durations["outliner_scroll_draw"]
            durations["toggle_pty_resizes"] = 1
        (directory / "result.json").write_text(
            json.dumps(
                {
                    "display": True,
                    "measurements": durations,
                }
            )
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
    assert rows["outliner_scroll_draw_local"].values == [9.0, 9.0]
    assert rows["outliner_return_draw_local"].values == [23.0, 23.0]
    assert rows["open_echo_action_local"].values == [20.0, 20.0]
    for name, ms in [
        ("tui_to_chat", 15),
        ("chat_to_tui", 10),
        ("loaded_tui_to_chat", 23),
        ("loaded_chat_to_tui", 16),
    ]:
        assert rows[f"{name}_draw_local"].values == [ms, ms]
        assert rows[f"{name}_draw_rtt_50ms"].values == [ms, ms]
    assert rows["toggle_pty_resizes_local"].values == [0, 0]
    assert rows["toggle_pty_resizes_rtt_50ms"].values == [1, 1]
    assert failures == [
        "open_echo_action_local p95 20.00 ms exceeds <16 ms.",
        "open_echo_action_rtt_50ms p95 20.00 ms exceeds <16 ms.",
        "toggle_pty_resizes_rtt_50ms observed redundant size calls.",
    ]
    capture = rows["first_compositor_capture_local"]
    assert not capture.values and capture.errors == 0
    assert "2 capture observations unavailable" in capture.detail


def test_startup_lock_holds_do_not_count_as_steady_state(tmp_path: Path) -> None:
    log = tmp_path / "lf.log"
    startup = b"WARN held the store write lock for 8s\n"
    steady = b"WARN held the store write lock for 1s\nother\n"
    log.write_bytes(startup + steady)

    assert desktop_latency._slow_write_counts(log, len(startup)) == (1, 1)
    assert desktop_latency._slow_write_counts(log, len(startup + steady)) == (2, 0)


def test_server_log_prefers_the_journal_and_writers_is_a_context_manager(tmp_path: Path) -> None:
    machine = desktop_latency.Machine(tmp_path, tmp_path / "t", tmp_path / "server.log")
    assert desktop_latency._server_log(machine) == machine.log
    journal = tmp_path / ".lf" / "logs" / "lf.log"
    journal.parent.mkdir(parents=True)
    journal.write_bytes(b"")
    assert desktop_latency._server_log(machine) == journal
    assert hasattr(desktop_latency._writers(machine, "w", {}), "__enter__")
