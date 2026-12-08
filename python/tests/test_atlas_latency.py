import asyncio
import json
import sqlite3
import subprocess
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


def test_native_atlas_trials_keep_route_samples_and_incomplete_observations(tmp_path, monkeypatch):
    local, relay = tmp_path / "local.sock", tmp_path / "relay.sock"
    tried = []
    prefixes = []

    def command(_filter, _env, _output, *, transport, atomic_temp_prefix):
        assert transport == tmp_path
        prefixes.append(atomic_temp_prefix)
        return ["test-helper"]

    def run(command, *, env, **_):
        directory = Path(env["LF_ATLAS_MEASUREMENT"])
        trial = json.loads((directory / "trial.json").read_text())
        snapshot = json.loads((directory / "atlas-snapshot.json").read_text())
        assert trial["cachedWorks"] == len(snapshot["work"]["works"])
        assert prefixes[-1].name == f"NSIRD_{trial['processName']}_"
        staging = tmp_path / f"{prefixes[-1].name}owned"
        staging.mkdir()
        tried.append(trial["socket"])
        durations = dict.fromkeys(atlas_latency.NATIVE_DRAW_METRICS, 1.0)
        if trial["socket"] == str(relay):
            del durations["outliner_scroll_draw"]
        (directory / "result.json").write_text(
            json.dumps(
                {
                    "display": True,
                    "milliseconds": durations,
                }
            )
        )
        return subprocess.CompletedProcess(command, 0)

    monkeypatch.setattr(atlas_latency, "_native_command", command)
    monkeypatch.setattr(atlas_latency, "_foundation_temporary_items", lambda: tmp_path)
    monkeypatch.setattr(atlas_latency.subprocess, "run", run)
    rows = {}
    atlas_latency._measure_native(
        tmp_path, {"local": local, "rtt_50ms": relay}, "owned", {"works": [{}]}, [], 2, rows
    )
    assert tried == [str(local), str(relay), str(relay), str(local)]
    assert len(set(prefixes)) == 4
    assert not list(tmp_path.glob("NSIRD_*"))
    assert rows["outliner_scroll_draw_local"].values == [1.0, 1.0]
    missing = rows["outliner_scroll_draw_rtt_50ms"]
    assert missing.errors == 2
    assert missing.columns()[:3] == ["unavailable"] * 3
