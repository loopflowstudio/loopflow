import asyncio
import json
import sqlite3
import subprocess
import sys
import tempfile
from contextlib import closing
from pathlib import Path

from benchmarks import atlas_latency
from benchmarks.atlas_latency import _relay
from desktop_performance import _backup_database


def test_atlas_backup_copies_committed_wal_rows_without_touching_source(tmp_path: Path) -> None:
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


def test_atlas_relay_preserves_large_bidirectional_payloads() -> None:
    async def exercise(root: Path) -> None:
        request = b"work.tree\n"
        answer = b"atlas" * 192_000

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

    with tempfile.TemporaryDirectory(dir="/tmp", prefix="lf-atlas-test-") as directory:
        asyncio.run(exercise(Path(directory)))


def test_native_atlas_reports_incompatible_lf_before_build(tmp_path, monkeypatch, capsys):
    binary, source, report = (tmp_path / name for name in ("lf", "source.db", "report.html"))
    binary.touch(mode=0o700)
    source.touch()
    monkeypatch.setenv("LOOPFLOW_TEST_LF", str(binary))
    monkeypatch.setattr(atlas_latency.platform, "system", lambda: "Darwin")
    monkeypatch.setattr(
        sys, "argv", ["atlas_latency.py", "--native", "--db", str(source), "--report", str(report)]
    )

    desktop = json.loads((atlas_latency.REPO / "tests/fixtures/dto/server_schema.json").read_text())
    stale = desktop["x-min-revision"] - 1

    def check_output(command, **_):
        if command == [binary, "--version"]:
            return "lf fixture"
        assert command == [binary, "server", "describe", "--json"]
        return json.dumps({"x-min-revision": stale, "x-revision": stale}).encode()

    def unexpected(*_, **__):
        raise AssertionError("an incompatible pair must not build or start the benchmark")

    monkeypatch.setattr(atlas_latency.subprocess, "check_output", check_output)
    monkeypatch.setattr(atlas_latency.subprocess, "run", unexpected)
    monkeypatch.setattr(atlas_latency, "_run", unexpected)

    assert atlas_latency.main() == 1
    diagnostic = f"selected lf serves {stale}–{stale}. Use a matching lf with LOOPFLOW_TEST_LF."
    assert diagnostic in capsys.readouterr().out
    assert diagnostic in report.read_text()


def test_native_atlas_trials_keep_route_samples_and_incomplete_observations(tmp_path, monkeypatch):
    local, relay = tmp_path / "local.sock", tmp_path / "relay.sock"
    tried = []
    prefixes = []

    def command(_filter, _env, _output, *, optimized, transport, atomic_temp_prefix):
        assert optimized
        assert transport == tmp_path
        prefixes.append(atomic_temp_prefix)
        return ["test-helper"]

    def run(command, *, env, **_):
        directory = Path(env["LF_ATLAS_MEASUREMENT"])
        trial = json.loads((directory / "trial.json").read_text())
        snapshot = json.loads((directory / "atlas-snapshot.json").read_text())
        assert trial["cachedWorks"] == len(snapshot["work"]["works"])
        assert trial["terminalCount"] == 6
        assert prefixes[-1].name == f"NSIRD_{trial['processName']}_"
        staging = tmp_path / f"{prefixes[-1].name}owned"
        staging.mkdir()
        tried.append((trial["socket"], trial["checkpointWork"]))
        durations = dict.fromkeys(
            atlas_latency.NATIVE_METRICS.keys() - atlas_latency.OPTIONAL_CAPTURE, 1.0
        )
        durations.update(open_echo_draw=31.0, open_echo_action=2.0, open_echo_layout_drain=29.0)
        durations["outliner_return_draw"] = 23.0
        durations.update(
            outliner_scroll_draw=9.0,
            outliner_scroll_action=2.0,
            outliner_scroll_layout_display=3.0,
            outliner_scroll_content_layout=2.0,
            outliner_scroll_window_layout=0.25,
            outliner_scroll_window_display=0.75,
            outliner_scroll_run_loop=4.0,
            outliner_scroll_run_requests=0,
            outliner_scroll_run_cache_hits=2,
            outliner_scroll_run_in_flight_joins=1,
        )
        durations.update(
            tui_to_chat_draw=15.0,
            tui_to_chat_action=1.0,
            tui_to_chat_layout_display=11.0,
            tui_to_chat_content_layout=9.0,
            tui_to_chat_run_loop=3.0,
            chat_to_tui_draw=10.0,
            chat_to_tui_action=2.0,
            chat_to_tui_layout_display=6.0,
            chat_to_tui_run_loop=2.0,
            loaded_tui_to_chat_draw=23.0,
            loaded_tui_to_chat_action=1.0,
            loaded_tui_to_chat_layout_display=19.0,
            loaded_tui_to_chat_content_layout=17.0,
            loaded_tui_to_chat_run_loop=3.0,
            loaded_chat_to_tui_draw=16.0,
            loaded_chat_to_tui_action=2.0,
            loaded_chat_to_tui_layout_display=12.0,
            loaded_chat_to_tui_run_loop=2.0,
            toggle_pty_resizes=0,
        )
        if trial["socket"] == str(relay):
            del durations["cached_host_attach"]
            del durations["outliner_scroll_draw"]
            del durations["outliner_scroll_run_requests"]
            del durations["open_echo_layout_drain"]
            del durations["tui_to_chat_layout_display"]
            del durations["loaded_tui_to_chat_content_layout"]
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

    monkeypatch.setattr(atlas_latency, "_native_command", command)
    monkeypatch.setattr(atlas_latency, "_foundation_temporary_items", lambda: tmp_path)
    monkeypatch.setattr(
        atlas_latency,
        "_prepare_native_inputs",
        lambda _, count: ("session", list(map(str, range(count)))),
    )
    monkeypatch.setattr(atlas_latency.subprocess, "run", run)
    rows = {}
    failures = atlas_latency._measure_native(
        tmp_path,
        atlas_latency.Machine(tmp_path, tmp_path, tmp_path / "server.log"),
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
    assert rows["cached_tree_draw_rtt_50ms"].values == [1.0, 1.0]
    attachment = rows["cached_host_attach_rtt_50ms"]
    assert not attachment.values and attachment.errors == 2
    phases = {
        "draw": 9.0,
        "action": 2.0,
        "layout_display": 3.0,
        "content_layout": 2.0,
        "window_layout": 0.25,
        "window_display": 0.75,
        "run_loop": 4.0,
    }
    for phase, ms in phases.items():
        assert rows[f"outliner_scroll_{phase}_local"].values == [ms, ms]
    for activity, calls in [("requests", 0), ("cache_hits", 2), ("in_flight_joins", 1)]:
        row = rows[f"outliner_scroll_run_{activity}_local"]
        assert row.unit == "calls" and row.values == [calls, calls] and row.errors == 0
    requests = rows["outliner_scroll_run_requests_rtt_50ms"]
    assert not requests.values and requests.errors == 2
    missing = rows["outliner_scroll_draw_rtt_50ms"]
    assert missing.errors == 2
    assert missing.columns()[:3] == ["unavailable"] * 3
    assert rows["open_echo_draw_local"].values == [31.0, 31.0]
    assert rows["outliner_return_draw_local"].values == [23.0, 23.0]
    assert rows["open_echo_action_local"].values == [2.0, 2.0]
    assert rows["open_echo_layout_drain_local"].values == [29.0, 29.0]
    drain = rows["open_echo_layout_drain_rtt_50ms"]
    assert not drain.values and drain.errors == 2
    toggle_phases = ("draw", "action", "layout_display", "run_loop")
    for direction, expected in [
        ("tui_to_chat", (15, 1, 11, 3)),
        ("chat_to_tui", (10, 2, 6, 2)),
        ("loaded_tui_to_chat", (23, 1, 19, 3)),
        ("loaded_chat_to_tui", (16, 2, 12, 2)),
    ]:
        for phase, ms in zip(toggle_phases, expected, strict=True):
            assert rows[f"{direction}_{phase}_local"].values == [ms, ms]
    layout = rows["tui_to_chat_layout_display_rtt_50ms"]
    assert not layout.values and layout.errors == 2
    assert rows["tui_to_chat_draw_rtt_50ms"].values == [15, 15]
    assert rows["tui_to_chat_content_layout_rtt_50ms"].values == [9, 9]
    assert rows["loaded_tui_to_chat_content_layout_local"].values == [17, 17]
    missing_content_layout = rows["loaded_tui_to_chat_content_layout_rtt_50ms"]
    assert not missing_content_layout.values and missing_content_layout.errors == 2
    assert rows["loaded_tui_to_chat_draw_rtt_50ms"].values == [23, 23]
    assert rows["toggle_pty_resizes_local"].values == [0, 0]
    assert rows["toggle_pty_resizes_rtt_50ms"].values == [1, 1]
    assert failures == [
        "open_echo_draw_local p95 31.00 ms exceeds <16 ms.",
        "open_echo_draw_rtt_50ms p95 31.00 ms exceeds <16 ms.",
        "toggle_pty_resizes_rtt_50ms observed redundant size calls.",
    ]
    capture = rows["first_compositor_capture_local"]
    assert not capture.values and capture.errors == 0
    assert "2 capture observations unavailable" in capture.detail
