import asyncio
import sqlite3
import tempfile
from contextlib import closing
from pathlib import Path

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
