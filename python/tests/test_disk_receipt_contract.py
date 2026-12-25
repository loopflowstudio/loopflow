"""The receipt fields `lf machine doctor` reads stay what the cleaner writes."""

import json
import sys
from pathlib import Path

import disk_cleanup as cleanup
import pytest

pytestmark = pytest.mark.skipif(sys.platform != "darwin", reason="macOS maintenance script")

FIXTURE = Path(__file__).resolve().parents[2] / "tests/fixtures/disk_cleanup_receipt.json"


def test_receipt_carries_the_fields_lf_reads(tmp_path: Path, monkeypatch) -> None:
    home = tmp_path / "home"
    (home / ".local/bin").mkdir(parents=True)
    monkeypatch.setenv("HOME", str(home))
    monkeypatch.setenv("LF_HOME", str(home / ".lf"))
    monkeypatch.setenv("LOOPFLOW_SRC", str(home / "src"))
    monkeypatch.setenv("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
    monkeypatch.setattr(cleanup, "_temporary_roots", lambda: {tmp_path / "temp"})
    runner = cleanup.Cleaner(True, 1800)
    monkeypatch.setattr(
        runner, "_activity", lambda: cleanup.Activity({}, (), frozenset())
    )
    runner.run()
    written = json.loads(runner.log.with_suffix(".json").read_text())
    expected = json.loads(FIXTURE.read_text())
    for key, value in expected.items():
        assert key in written, f"receipt lost {key}; update disk.rs and the fixture"
        assert type(written[key]) in (type(value), int if isinstance(value, float) else type(value))
