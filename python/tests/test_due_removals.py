"""Leaving marks become dated removals, and a dropped member stops being listed."""

import datetime as dt
import json
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))

import due_removals  # noqa: E402

MERGED = dt.datetime(2026, 11, 17, tzinfo=dt.timezone.utc)
FILES = {
    "0.10.1.001_release.sql": b"CREATE TABLE waves (id TEXT, hue TEXT);\n"
    b"CREATE TABLE pools (n TEXT);\n",
    "stop_hue.sql": b"-- leaving: waves.hue LOO-1\n-- leaving: pools LOO-2\n",
}


def _detail(*, ended=None, execution=None, owner=None) -> str:
    return json.dumps(
        {
            "work": {"ended": ended, "owner": owner},
            "execution": execution,
        }
    )


def test_a_mark_is_due_staging_days_after_its_migration_merged():
    removals = due_removals.removals(FILES, {"stop_hue.sql": MERGED})
    assert [(r.task, r.members, r.drop_after) for r in removals] == [
        ("LOO-1", ["waves.hue"], dt.date(2026, 12, 17)),
        ("LOO-2", ["pools"], dt.date(2026, 12, 17)),
    ]
    assert not removals[0].due(dt.date(2026, 12, 16))
    assert removals[0].due(dt.date(2026, 12, 17))


def test_an_unmerged_mark_is_never_due():
    (removal, _) = due_removals.removals(FILES, {})
    assert not removal.merged and not removal.due(dt.date(2030, 1, 1))


def test_a_member_the_contract_dropped_is_no_longer_listed():
    files = FILES | {"drop_pools.sql": b"-- expand: stop_hue\nDROP TABLE pools;\n"}
    removals = due_removals.removals(files, {"stop_hue.sql": MERGED})
    assert [r.task for r in removals] == ["LOO-1"]


def test_a_kept_member_is_no_longer_listed():
    files = FILES | {"keep_pools.sql": b"-- keeping: pools LOO-3\n"}
    added = {"stop_hue.sql": MERGED, "keep_pools.sql": MERGED}
    removals = due_removals.removals(files, added)
    assert [(r.task, r.members) for r in removals] == [("LOO-1", ["waves.hue"])]


def test_task_state_reads_work_show_contract(monkeypatch):
    seen: list[list[str]] = []
    cases = [
        (_detail(), "unstarted"),
        (_detail(owner={"person": "Jack", "machine_id": None}), "unstarted"),
        (_detail(execution={"status": "waiting"}), "waiting"),
        (_detail(execution={"status": "working"}), "working"),
        (_detail(owner={"person": None, "machine_id": "machine_peer"}), "claimed"),
        (_detail(ended={"at": 1700000000, "reason": "completed"}), "completed"),
        ("not json", "unknown"),
        (json.dumps({"task": {"state": "unstarted"}}), "unknown"),
    ]
    for stdout, expected in cases:

        def fake_run(cmd, **_kwargs):
            seen.append(cmd)
            return subprocess.CompletedProcess(cmd, 0, stdout=stdout, stderr="")

        monkeypatch.setattr(due_removals.subprocess, "run", fake_run)
        assert due_removals._task_state("LOO-1") == expected

    assert seen[0] == ["lf", "work", "show", "LOO-1", "--json"]

    def fake_fail(cmd, **_kwargs):
        return subprocess.CompletedProcess(cmd, 1, stdout="", stderr="not found")

    monkeypatch.setattr(due_removals.subprocess, "run", fake_fail)
    assert due_removals._task_state("LOO-1") == "unknown"


def test_start_invokes_lf_run_only_for_due_unstarted_work(monkeypatch):
    due = dt.date(2020, 1, 1)
    planned = [
        due_removals.Removal("LOO-1", ["waves.hue"], drop_after=due, merged=True),
        due_removals.Removal("LOO-2", ["pools"], drop_after=due, merged=True),
        due_removals.Removal("LOO-3", ["runs.x"], drop_after=due, merged=True),
    ]
    responses = {
        "LOO-1": _detail(),
        "LOO-2": _detail(execution={"status": "waiting"}),
        "LOO-3": _detail(owner={"person": None, "machine_id": "machine_peer"}),
    }
    calls: list[list[str]] = []

    def fake_run(cmd, **_kwargs):
        calls.append(cmd)
        if cmd[:3] == ["lf", "work", "show"]:
            return subprocess.CompletedProcess(cmd, 0, stdout=responses[cmd[3]], stderr="")
        return subprocess.CompletedProcess(cmd, 0, stdout="", stderr="")

    monkeypatch.setattr(due_removals.check_migrations, "_local_migrations", lambda: {})
    monkeypatch.setattr(due_removals.check_migrations, "_migrations_at", lambda _ref: None)
    monkeypatch.setattr(due_removals, "removals", lambda _local, _added: planned)
    monkeypatch.setattr(due_removals.subprocess, "run", fake_run)

    due_removals._list(start=True)

    assert calls == [
        ["lf", "work", "show", "LOO-1", "--json"],
        ["lf", "run", "LOO-1", "-a", "claude"],
        ["lf", "work", "show", "LOO-2", "--json"],
        ["lf", "work", "show", "LOO-3", "--json"],
    ]
