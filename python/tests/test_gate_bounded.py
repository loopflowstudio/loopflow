"""The full local gate is bounded and honest.

No phase can hang the gate indefinitely, a timeout is reported as a named
actionable failure, the required UI host gate never runs under --all, and a
simulated runner-bootstrap failure names the missing capability.
"""

import importlib.util
import json
import sys
import time
from pathlib import Path
from types import SimpleNamespace

import pytest

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/test.py"

_spec = importlib.util.spec_from_file_location("gate_test_runner", SCRIPT)
assert _spec is not None and _spec.loader is not None
gate = importlib.util.module_from_spec(_spec)
sys.modules["gate_test_runner"] = gate
_spec.loader.exec_module(gate)
_run_resource_check = gate._run_resource_check

_resource_spec = importlib.util.spec_from_file_location(
    "gate_resource_envelope", ROOT / "scripts/resource_envelope.py"
)
assert _resource_spec is not None and _resource_spec.loader is not None
resources = importlib.util.module_from_spec(_resource_spec)
sys.modules[_resource_spec.name] = resources
_resource_spec.loader.exec_module(resources)


def _resource_report() -> dict[str, object]:
    snapshot = {
        "ok": True,
        "filesystem": "/fixture",
        "total_disk_bytes": 1_000_000,
        "free_disk_bytes": 900_000,
        "minimum_free_disk_bytes": 100_000,
        "max_parallel_jobs": 4,
        "process_nice": 10,
        "sources": [
            {
                "id": "build:fixture",
                "kind": "build",
                "owner": "fixture",
                "root": str(ROOT),
                "paths": [str(ROOT / "target")],
                "bytes": 0,
                "budget_bytes": 1_000_000,
                "disposable": True,
                "active": True,
                "action": "none",
            }
        ],
        "issues": [],
        "warnings": [],
    }
    return {
        "schema": 1,
        "ok": True,
        "policy_path": "scripts/performance-budgets.json",
        "before": snapshot,
        "after": snapshot,
        "recovery": [],
    }


def test_healthy_resource_preflight_keeps_sibling_warning_visible() -> None:
    report = _resource_report()
    report["after"]["warnings"] = ["landing (/repo.landing) is over its cleanup threshold"]
    message = gate._resource_summary(report, "preflight")
    assert "Resource preflight: PASS" in message
    assert "warning: landing (/repo.landing)" in message


@pytest.mark.parametrize("ok", [True, False])
def test_resource_summary_exposes_failed_cleanup_and_capacity_status(ok: bool) -> None:
    report = _resource_report()
    report["ok"] = ok
    report["recovery"] = [
        {
            "source": "cache:uv",
            "owner": "uv",
            "removed_bytes": 0,
            "removed_paths": [],
            "status": "failed",
            "detail": "cache is not writable",
        }
    ]

    message = gate._resource_summary(report, "preflight")

    assert f"Resource preflight: {'PASS' if ok else 'FAIL'}" in message
    assert "cache:uv" in message
    assert "failed: cache is not writable" in message


@pytest.fixture(autouse=True)
def _bounded_resource_fixture(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(gate, "_run_resource_check", lambda _recover: (_resource_report(), None))
    monkeypatch.setattr(
        gate,
        "_free_disk_bytes",
        lambda: int(gate.RESOURCE_ENVELOPE["minimum_free_disk_bytes"]) + 1,
    )


def _cmd(argv: list[str], label: str) -> "gate.Command":
    return gate.Command(argv=argv, cwd=ROOT, label=label)


def _plan(*commands: "gate.Command") -> "gate.Plan":
    suite = gate.Suite(
        name="probe",
        slow=False,
        trigger_desc="test fixture",
        match=lambda _changed: True,
        build=lambda _changed: list(commands),
    )
    return gate.Plan(suite=suite, run=True, reason="test fixture", commands=list(commands))


def _fail_write(_path: Path, _record: dict[str, object]) -> None:
    raise OSError("read-only fixture")


def test_hanging_phase_is_killed_at_its_budget(tmp_path, monkeypatch):
    # A phase that would sleep far past its budget must be killed promptly.
    monkeypatch.setitem(gate.PHASE_BUDGETS, "hang-probe", 1)
    started = time.monotonic()
    outcome = gate._run_command(_cmd(["sleep", "60"], "hang-probe"), tmp_path, "probe")
    elapsed = time.monotonic() - started

    assert outcome.status == "timed_out"
    assert outcome.over_budget is True
    assert outcome.failure is not None
    assert "VERIFICATION BUDGET" in outcome.failure and "hang-probe" in outcome.failure
    assert outcome.failure_kind == "verification_budget"
    # Killed near its 1s budget plus the SIGTERM->SIGKILL grace, nowhere near 60s.
    assert elapsed < 20, f"phase took {elapsed:.1f}s; the budget did not bound it"


def test_child_process_dies_with_the_group(tmp_path, monkeypatch):
    # A phase that backgrounds a long sleeper must not leave the sleeper alive:
    # the group-kill reaps children too. The marker file would be written only
    # if the child outlived the kill.
    monkeypatch.setitem(gate.PHASE_BUDGETS, "group-probe", 1)
    marker = tmp_path / "child-survived"
    script = f"sleep 30 && touch {marker} & wait"
    gate._run_command(_cmd(["bash", "-c", script], "group-probe"), tmp_path, "probe")
    time.sleep(3)
    assert not marker.exists(), "backgrounded child outlived the group-kill"


def test_disk_floor_stops_the_phase_before_exhaustion(tmp_path, monkeypatch):
    envelope = dict(gate.RESOURCE_ENVELOPE)
    envelope.update(
        {
            "minimum_free_disk_bytes": 100,
            "sample_interval_seconds": 0.05,
        }
    )
    samples = iter([101, 99])
    monkeypatch.setattr(gate, "RESOURCE_ENVELOPE", envelope)
    monkeypatch.setattr(gate, "_free_disk_bytes", lambda: next(samples, 99))

    outcome = gate._run_command(_cmd(["sleep", "60"], "disk-probe"), tmp_path, "probe")

    assert outcome.status == "resource_exhausted"
    assert outcome.failure_kind == "resource_pressure"
    assert outcome.failure is not None and "Product result: unproven" in outcome.failure
    assert "NEXT ACTION" in outcome.failure


def test_sustained_syspolicyd_cpu_is_host_pressure_not_a_red_test(tmp_path, monkeypatch):
    envelope = dict(gate.RESOURCE_ENVELOPE)
    envelope.update(
        {
            "minimum_free_disk_bytes": 0,
            "sample_interval_seconds": 0.05,
            "host_security_cpu_percent": 200.0,
            "host_security_samples": 2,
        }
    )
    monkeypatch.setattr(gate, "RESOURCE_ENVELOPE", envelope)
    monkeypatch.setattr(gate, "_host_security_pressure", lambda: ("syspolicyd", 350.0))

    outcome = gate._run_command(_cmd(["sleep", "60"], "host-probe"), tmp_path, "probe")

    assert outcome.status == "host_pressure"
    assert outcome.failure_kind == "host_security_pressure"
    assert outcome.failure is not None and "syspolicyd" in outcome.failure
    assert "Product result: unproven" in outcome.failure


def test_failing_phase_reports_actionable_failure(tmp_path):
    outcome = gate._run_command(_cmd(["bash", "-c", "exit 3"], "red-probe"), tmp_path, "probe")
    assert outcome.status == "failed"
    assert outcome.failure is not None
    assert "PRODUCT FAILURE" in outcome.failure and "red-probe" in outcome.failure
    assert "exit 3" in outcome.failure
    assert outcome.failure_kind == "product"


@pytest.mark.parametrize("security_pressure", [True, False])
def test_security_pressure_stops_later_suites_but_product_failure_does_not(
    tmp_path, monkeypatch, capsys, security_pressure
):
    evidence_root = tmp_path / "evidence"
    marker = tmp_path / "later-suite-ran"
    monkeypatch.setattr(gate, "_gate_evidence_root", lambda: evidence_root)
    monkeypatch.setattr(gate, "_run_artifact_root", lambda: tmp_path / "artifacts")
    monkeypatch.setattr(gate, "_tree_fingerprint", lambda: "tree")
    monkeypatch.setattr(
        gate,
        "RESOURCE_ENVELOPE",
        dict(gate.RESOURCE_ENVELOPE, sample_interval_seconds=0.05, host_security_samples=2),
    )
    pressure = ("syspolicyd", 350.0) if security_pressure else None
    monkeypatch.setattr(gate, "_host_security_pressure", lambda: pressure)
    first = _plan(_cmd(["sleep", "60"] if security_pressure else ["false"], "first"))
    later = _plan(_cmd(["touch", str(marker)], "later"))
    later.suite.name = "later"

    assert gate.run_plans([first, later]) == 1

    record = json.loads(next((evidence_root / "changed").glob("*.json")).read_text())
    assert [phase["status"] for phase in record["phases"]] == (
        ["host_pressure", "not_run"] if security_pressure else ["failed", "passed"]
    )
    assert marker.exists() is not security_pressure
    assert "later/later" in capsys.readouterr().out


def test_passing_phase_returns_measured_outcome(tmp_path):
    outcome = gate._run_command(_cmd(["bash", "-c", "exit 0"], "ok-probe"), tmp_path, "probe")
    assert outcome.status == "passed"
    assert outcome.elapsed_s >= 0
    assert outcome.budget_s == gate.DEFAULT_BUDGET_S
    assert outcome.failure is None
    assert outcome.cpu_s is not None
    assert outcome.minimum_free_disk_bytes is not None


def test_phase_runs_at_the_policy_niceness(tmp_path):
    outcome = gate._run_command(
        _cmd(["sh", "-c", "ps -o ni= -p $$"], "nice-probe"),
        tmp_path,
        "probe",
    )

    assert outcome.status == "passed"
    assert int((tmp_path / "nice-probe.log").read_text().strip()) >= int(
        gate.RESOURCE_ENVELOPE["process_nice"]
    )


def test_missing_tool_is_named_not_a_traceback(tmp_path):
    outcome = gate._run_command(
        _cmd(["definitely-not-a-real-binary-xyz"], "tool-probe"), tmp_path, "probe"
    )
    assert outcome.status == "missing_tool"
    assert outcome.failure is not None
    assert "MISSING TOOL" in outcome.failure


def test_gate_evidence_uses_the_git_common_directory():
    common_dir = Path(
        gate.subprocess.run(
            ["git", "rev-parse", "--path-format=absolute", "--git-common-dir"],
            cwd=ROOT,
            check=True,
            capture_output=True,
            text=True,
        ).stdout.strip()
    )
    assert gate._gate_evidence_root() == common_dir / "loopflow" / "pre-land" / "runs"
    assert ROOT / ".lf" / "tmp" not in gate._gate_evidence_root().parents


def test_run_persists_every_selected_phase_and_skips_after_failure(tmp_path, monkeypatch, capsys):
    evidence_root = tmp_path / "common-evidence"
    marker = tmp_path / "later-phase-ran"
    monkeypatch.setattr(gate, "_gate_evidence_root", lambda: evidence_root)
    monkeypatch.setattr(gate, "_tree_fingerprint", lambda: "tree")
    monkeypatch.setattr(gate, "_run_artifact_root", lambda: tmp_path / "artifacts")
    plan = _plan(
        _cmd(["bash", "-c", "exit 3"], "first"),
        _cmd(["bash", "-c", f"touch {marker}"], "second"),
    )

    assert gate.run_plans([plan], kind="changed") == 1

    records = list((evidence_root / "changed").glob("*.json"))
    assert len(records) == 1
    record = json.loads(records[0].read_text())
    assert record["status"] == "failed"
    assert [phase["status"] for phase in record["phases"]] == ["failed", "not_run"]
    assert all("budget_s" in phase and "elapsed_s" in phase for phase in record["phases"])
    assert not marker.exists()
    summary = capsys.readouterr().out
    assert "probe/first" in summary
    assert "probe/second" in summary
    assert "not run / 900s budget" in summary


def test_initial_checkpoint_is_running_with_every_phase_not_run(tmp_path, monkeypatch):
    evidence_root = tmp_path / "evidence"
    monkeypatch.setattr(gate, "_gate_evidence_root", lambda: evidence_root)
    plan = _plan(_cmd(["true"], "first"), _cmd(["true"], "second"))

    recorder = gate._start_recorder("full", [plan], "tree", gate._plan_fingerprint([plan]))

    assert recorder is not None
    record = json.loads(recorder.path.read_text())
    assert record["status"] == "running"
    assert record["finished_at"] is None
    assert [phase["status"] for phase in record["phases"]] == ["not_run", "not_run"]
    assert not list(recorder.path.parent.glob("*.tmp"))


def test_measurement_failure_does_not_replace_the_test_result(tmp_path, monkeypatch, capsys):
    marker = tmp_path / "phase-ran"
    monkeypatch.setattr(gate, "_gate_evidence_root", lambda: tmp_path / "evidence")
    monkeypatch.setattr(gate, "_run_artifact_root", lambda: tmp_path / "artifacts")
    monkeypatch.setattr(gate, "_tree_fingerprint", lambda: "tree")
    monkeypatch.setattr(gate, "_write_run_record", _fail_write)

    result = gate.run_plans(
        [_plan(_cmd(["bash", "-c", f"touch {marker}"], "probe"))],
        kind="full",
    )

    assert result == 0
    assert marker.exists()
    assert capsys.readouterr().err.count("MEASUREMENT WARNING") == 1


def test_changed_measurement_warning_preserves_a_failing_result(tmp_path, monkeypatch, capsys):
    monkeypatch.setattr(gate, "_gate_evidence_root", lambda: tmp_path / "evidence")
    monkeypatch.setattr(gate, "_run_artifact_root", lambda: tmp_path / "artifacts")
    monkeypatch.setattr(gate, "_tree_fingerprint", lambda: "tree")
    monkeypatch.setattr(gate, "_write_run_record", _fail_write)

    result = gate.run_plans(
        [_plan(_cmd(["bash", "-c", "exit 7"], "probe"))],
        kind="changed",
    )

    assert result == 1
    assert capsys.readouterr().err.count("MEASUREMENT WARNING") == 1


def test_resource_preflight_blocks_before_product_commands(tmp_path, monkeypatch, capsys):
    evidence_root = tmp_path / "evidence"
    marker = tmp_path / "product-ran"
    report = _resource_report()
    report["ok"] = False
    after = report["after"]
    assert isinstance(after, dict)
    after["ok"] = False
    after["issues"] = [
        {
            "code": "disk:free",
            "owner": "fixture host",
            "detail": "16 GiB free / 32 GiB reserve",
            "action": "recover fixture builds",
            "recoverable": True,
        }
    ]
    monkeypatch.setattr(gate, "_gate_evidence_root", lambda: evidence_root)
    monkeypatch.setattr(gate, "_tree_fingerprint", lambda: "tree")
    monkeypatch.setattr(
        gate,
        "_run_resource_check",
        lambda _recover: (
            report,
            "RESOURCE PRESSURE: disk:free (fixture host)\nNEXT ACTION: recover fixture builds",
        ),
    )

    result = gate.run_plans(
        [_plan(_cmd(["bash", "-c", f"touch {marker}"], "probe"))],
        kind="full",
    )

    assert result == 1
    assert not marker.exists()
    record = json.loads(next((evidence_root / "full").glob("*.json")).read_text())
    assert record["status"] == "resource_blocked"
    assert all(phase["status"] == "not_run" for phase in record["phases"])
    output = capsys.readouterr().out
    assert "product suites not run" in output
    assert "NEXT ACTION" in output


def test_verification_above_reserve_continues_when_build_owner_is_unavailable(
    tmp_path, monkeypatch, capsys
):
    monkeypatch.setattr(
        resources, "_lock_recovery", lambda: (tmp_path / "recovery.lock").open("a+")
    )
    repo, sibling = tmp_path / "current", tmp_path / "inactive"
    for root in (repo, sibling):
        (root / "target").mkdir(parents=True)
        (root / "target/artifact").write_text("warm build")
    marker = tmp_path / "product-ran"
    monkeypatch.setenv("LF_BIN", str(tmp_path / "unavailable-lf"))
    monkeypatch.setenv("LF_HOME", str(tmp_path / "home"))
    monkeypatch.setenv("UV_CACHE_DIR", str(tmp_path / "uv"))
    monkeypatch.setenv("CARGO_HOME", str(tmp_path / "cargo"))
    monkeypatch.setattr(
        resources,
        "_discover_worktrees",
        lambda _: (
            [resources.Worktree(repo, "current"), resources.Worktree(sibling, "idle")],
            None,
        ),
    )
    monkeypatch.setattr(resources, "_running_cwds", lambda: ({repo}, None))
    measure = resources._allocated_bytes
    monkeypatch.setattr(
        resources,
        "_allocated_bytes",
        lambda path: 25 * 2**30 if path.name == "target" and path.exists() else measure(path),
    )

    def _free():
        return int(62.5 * 2**30)

    monkeypatch.setattr(
        resources.shutil, "disk_usage", lambda _: SimpleNamespace(total=1024 * 2**30, free=_free())
    )
    policy = resources.load_policy()

    def _check(recover: bool):
        report = resources.inspect_resources(repo, policy, recover)
        return report.as_record(), None if report.ok else "resource pressure"

    monkeypatch.setattr(gate, "_run_resource_check", _check)
    monkeypatch.setattr(gate, "_free_disk_bytes", _free)
    monkeypatch.setattr(gate, "_gate_evidence_root", lambda: tmp_path / "evidence")
    monkeypatch.setattr(gate, "_run_artifact_root", lambda: tmp_path / "artifacts")
    monkeypatch.setattr(gate, "_tree_fingerprint", lambda: "tree")

    result = gate.run_plans([_plan(_cmd(["touch", str(marker)], "probe"))])

    assert result == 0
    assert marker.exists()
    assert (repo / "target/artifact").read_text() == "warm build"
    output = capsys.readouterr().out
    record = json.loads(next((tmp_path / "evidence/changed").glob("*.json")).read_text())
    assert (sibling / "target/artifact").read_text() == "warm build"
    assert "64.0 GiB cleanup target" in output
    assert "build output retained" in output
    assert record["resources"]["recovery"][0]["status"] == "retained"
    assert record["resources"]["recovery"][0]["removed_bytes"] == 0


def test_identical_tree_and_plan_reuse_a_passing_run(tmp_path, monkeypatch, capsys):
    evidence_root = tmp_path / "evidence"
    marker = tmp_path / "ran"
    monkeypatch.setattr(gate, "_gate_evidence_root", lambda: evidence_root)
    monkeypatch.setattr(gate, "_run_artifact_root", lambda: tmp_path / "artifacts")
    monkeypatch.setattr(gate, "_tree_fingerprint", lambda: "same-tree")
    plan = _plan(_cmd(["bash", "-c", f"test ! -e {marker} && touch {marker}"], "probe"))

    assert gate.run_plans([plan], reuse_passing=True) == 0
    capsys.readouterr()
    monkeypatch.setattr(
        gate, "_run_resource_check", lambda _: (None, "RESOURCE MEASUREMENT FAILED: unavailable")
    )
    assert gate.run_plans([plan], reuse_passing=True) == 0

    assert marker.exists()
    output = capsys.readouterr().out
    assert "Result: REUSED" in output
    assert "Resource preflight" not in output
    assert len(list((evidence_root / "changed").glob("*.json"))) == 1

    changed = _plan(_cmd(["touch", str(tmp_path / "changed-command-ran")], "probe"))
    assert gate.run_plans([changed], reuse_passing=True) == 1
    assert not (tmp_path / "changed-command-ran").exists()
    assert "RESOURCE MEASUREMENT FAILED" in capsys.readouterr().out


def test_empty_plan_needs_no_host_measurement_or_proof_receipt(tmp_path, monkeypatch, capsys):
    monkeypatch.setattr(gate, "_gate_evidence_root", lambda: tmp_path / "evidence")
    monkeypatch.setattr(gate, "_run_artifact_root", lambda: tmp_path / "artifacts")
    monkeypatch.setattr(
        gate, "_run_resource_check", lambda _: (None, "RESOURCE MEASUREMENT FAILED: unavailable")
    )

    def _unreadable_tree():
        raise OSError("cannot read checkout")

    monkeypatch.setattr(gate, "_tree_fingerprint", _unreadable_tree)

    assert gate.run_plans([]) == 0
    output = capsys.readouterr()
    assert "No suites ran" in output.out
    assert "Resource" not in output.out
    assert not output.err
    assert not list(tmp_path.iterdir())


def test_command_plan_change_invalidates_passing_evidence(tmp_path, monkeypatch):
    evidence_root = tmp_path / "evidence"
    marker = tmp_path / "ran"
    monkeypatch.setattr(gate, "_gate_evidence_root", lambda: evidence_root)
    monkeypatch.setattr(gate, "_run_artifact_root", lambda: tmp_path / "artifacts")
    monkeypatch.setattr(gate, "_tree_fingerprint", lambda: "same-tree")
    first = _plan(_cmd(["bash", "-c", 'printf a >> "$1"', "_", str(marker)], "probe"))
    second = _plan(_cmd(["bash", "-c", 'printf b >> "$1"', "_", str(marker)], "probe"))

    assert gate.run_plans([first], reuse_passing=True) == 0
    assert gate.run_plans([second], reuse_passing=True) == 0

    assert marker.read_text() == "ab"


def test_failing_evidence_is_never_reused(tmp_path, monkeypatch, capsys):
    evidence_root = tmp_path / "evidence"
    marker = tmp_path / "first-attempt"
    monkeypatch.setattr(gate, "_gate_evidence_root", lambda: evidence_root)
    monkeypatch.setattr(gate, "_run_artifact_root", lambda: tmp_path / "artifacts")
    monkeypatch.setattr(gate, "_tree_fingerprint", lambda: "same-tree")
    command = [
        "bash",
        "-c",
        'if test -e "$1"; then exit 0; else touch "$1"; exit 1; fi',
        "_",
        str(marker),
    ]
    plan = _plan(_cmd(command, "probe"))

    assert gate.run_plans([plan], reuse_passing=True) == 1
    capsys.readouterr()
    assert gate.run_plans([plan], reuse_passing=True) == 0

    assert "Result: REUSED" not in capsys.readouterr().out


def test_tree_content_change_invalidates_passing_evidence(tmp_path, monkeypatch):
    evidence_root = tmp_path / "evidence"
    marker = tmp_path / "ran"
    fingerprints = iter(["tree-a", "tree-b"])
    monkeypatch.setattr(gate, "_gate_evidence_root", lambda: evidence_root)
    monkeypatch.setattr(gate, "_run_artifact_root", lambda: tmp_path / "artifacts")
    monkeypatch.setattr(gate, "_tree_fingerprint", lambda: next(fingerprints))
    plan = _plan(_cmd(["bash", "-c", f"printf x >> {marker}"], "probe"))

    assert gate.run_plans([plan], reuse_passing=True) == 0
    assert gate.run_plans([plan], reuse_passing=True) == 0

    assert marker.read_text() == "xx"


def test_tree_fingerprint_tracks_content_not_git_staging_state(tmp_path, monkeypatch):
    repo = tmp_path / "repo"
    repo.mkdir()
    gate.subprocess.run(["git", "init", "-q"], cwd=repo, check=True)
    gate.subprocess.run(["git", "config", "user.email", "test@example.com"], cwd=repo, check=True)
    gate.subprocess.run(["git", "config", "user.name", "Test"], cwd=repo, check=True)
    tracked = repo / "tracked.txt"
    tracked.write_text("one\n")
    gate.subprocess.run(["git", "add", "tracked.txt"], cwd=repo, check=True)
    gate.subprocess.run(["git", "commit", "-qm", "base"], cwd=repo, check=True)
    monkeypatch.setattr(gate, "REPO_ROOT", repo)

    clean = gate._tree_fingerprint()
    tracked.write_text("two\n")
    unstaged = gate._tree_fingerprint()
    gate.subprocess.run(["git", "add", "tracked.txt"], cwd=repo, check=True)
    staged = gate._tree_fingerprint()
    gate.subprocess.run(["git", "commit", "-qm", "same content"], cwd=repo, check=True)
    committed = gate._tree_fingerprint()
    (repo / "untracked.txt").write_text("extra\n")
    untracked = gate._tree_fingerprint()

    assert clean != unstaged
    assert unstaged == staged == committed
    assert committed != untracked


def test_persisted_schema_contains_only_operational_facts():
    run = gate.GateRun(
        run_id="20260717T120000Z-1-abcdef12",
        kind="full",
        branch="test/branch",
        head="0123456789abcdef",
        worktree="/repo",
        tree_fingerprint="tree-fingerprint",
        plan_fingerprint="plan-fingerprint",
        started_at="2026-07-17T12:00:00Z",
        finished_at="2026-07-17T12:01:00Z",
        status="passed",
        phases=[gate.PhaseOutcome("python", "python", 600, 12.5, "passed", False)],
    )
    record = run.as_record()

    assert set(record) == {
        "schema",
        "run_id",
        "kind",
        "branch",
        "head",
        "worktree",
        "tree_fingerprint",
        "plan_fingerprint",
        "started_at",
        "finished_at",
        "status",
        "phases",
        "resources",
    }
    assert set(record["phases"][0]) == {
        "suite",
        "phase",
        "budget_s",
        "elapsed_s",
        "status",
        "over_budget",
        "failure_kind",
        "cpu_s",
        "minimum_free_disk_bytes",
    }
    forbidden = {"argv", "output", "environment", "prompt", "diff"}
    assert forbidden.isdisjoint(json.dumps(record).lower().split('"'))


def test_full_and_host_gates_reject_reuse():
    for args in (["--all", "--reuse-passing"], ["--ui-host", "--reuse-passing"]):
        try:
            gate._parse_args(args)
        except SystemExit as exc:
            assert exc.code == 2
        else:
            raise AssertionError(f"reuse unexpectedly accepted for {args}")


def test_deleted_python_test_falls_back_to_the_full_suite():
    command = next(
        c for c in gate._python_commands(["python/tests/test_removed.py"]) if c.label == "python"
    )

    assert command.argv[-5:] == ["uv", "run", "--no-sync", "pytest", "python/tests/"]


def test_mechanical_cleanup_checks_need_no_cli_build(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(gate.platform, "system", lambda: "Darwin")
    commands = gate._python_commands(["python/tests/test_disk_cleanup.py"])
    assert [command.label for command in commands] == ["python-dependencies", "python"]
    refresh = gate._python_commands(["python/tests/test_checkout_refresh.py"])
    labels = [command.label for command in refresh]
    assert labels.index("python-cli") < labels.index("python")


def test_python_verifier_change_runs_the_full_python_suite():
    changed = ["scripts/resource_envelope.py", "python/tests/test_resource_envelope.py"]

    plan = next(
        item
        for item in gate.build_plan(changed=changed, run_all=False, forced=set())
        if item.suite.name == "python"
    )

    assert plan.run is True
    assert next(c for c in plan.commands if c.label == "python").argv[-5:] == [
        "uv",
        "run",
        "--no-sync",
        "pytest",
        "python/tests/",
    ]


def test_changed_gate_always_runs_architecture_check():
    plan = next(
        item
        for item in gate.build_plan(changed=["docs/waves.md"], run_all=False, forced=set())
        if item.suite.name == "architecture"
    )

    assert plan.run is True
    assert plan.commands[0].argv == [
        "uv",
        "run",
        "python",
        "scripts/check_architecture.py",
    ]


@pytest.mark.parametrize(
    "path",
    [
        "swift/LoopflowiOS/MobileClient.swift",
        "swift/LoopflowMobile/RemoteMobileClient.swift",
        "swift/Loopflow/Services/ServerProtocol.swift",
        "tests/fixtures/dto/server/welcome.json",
    ],
)
def test_mobile_and_shared_protocol_changes_run_native_ios_tests(path):
    plans = gate.build_plan(changed=[path], run_all=False, forced=set())
    ios = next(plan for plan in plans if plan.suite.name == "ios")
    assert ios.run
    assert ios.commands[0].argv == ["uv", "run", "python", "scripts/test_ios.py"]


def test_all_never_runs_the_optional_host_diagnostic():
    plans = gate.build_plan(changed=[], run_all=True, forced=set())
    ui = next(p for p in plans if p.suite.name == "ui-host")
    assert ui.run is False
    assert "optional display diagnostic" in ui.reason


def test_build_and_test_commands_share_the_four_worker_budget():
    jobs = str(gate.MAX_PARALLEL_JOBS)
    rust = gate._rust_commands([])
    clippy = next(command for command in rust if command.label == "clippy")
    tests = next(command for command in rust if command.label == "rust")
    swift = gate._swift_commands([])
    loopflow = gate._loopflow_commands([])

    assert clippy.argv[clippy.argv.index("--jobs") + 1] == jobs
    assert jobs in tests.argv
    cli = next(command for command in rust if command.label == "rust-cli")
    assert cli.argv[cli.argv.index("--jobs") + 1] == jobs
    assert any(argument.startswith("LOOPFLOW_TEST_LF=") for argument in tests.argv)
    for command in (command for command in swift if command.label in {"swift-cli", "swift"}):
        assert command.argv[command.argv.index("--jobs") + 1] == jobs
    xcodebuild = next(command for command in loopflow if command.label == "xcodebuild")
    assert xcodebuild.argv[xcodebuild.argv.index("-jobs") + 1] == jobs


def test_rust_filter_runs_only_matching_tests_then_clippy():
    plans = gate.build_plan(
        changed=["rust/loopflow/src/lib.rs"],
        run_all=False,
        forced=set(),
        rust_tests="test(prompt::)",
    )
    rust = next(plan for plan in plans if plan.suite.name == "rust")
    labels = [command.label for command in rust.commands]
    tests = next(command.argv for command in rust.commands if command.label == "rust")

    assert labels[-1] == "clippy"
    assert labels.index("rust") < labels.index("clippy")
    assert "--all" not in tests
    assert "--workspace" in tests
    assert any("test(prompt::)" in argument for argument in tests)


def test_ui_host_runs_only_when_named():
    plans = gate.build_plan(changed=[], run_all=False, forced={"ui-host"})
    ui = next(p for p in plans if p.suite.name == "ui-host")
    assert ui.run is True


def test_simulated_bootstrap_failure_names_capability_and_action(monkeypatch):
    monkeypatch.setenv("LF_UI_HOST_SIMULATE_NO_PERMISSION", "1")
    gap = gate._ui_host_precheck()
    assert gap is not None
    assert "MISSING CAPABILITY" in gap
    assert "NEXT ACTION" in gap
    assert "UI_HOST_GATE.md" in gap


def test_ui_host_classify_recognises_a_runner_bootstrap_failure():
    log = "... Test runner never began executing tests after launching.\n"
    refined = gate._ui_host_classify(log)
    assert refined is not None and "MISSING CAPABILITY" in refined


def test_ui_host_classify_keeps_a_genuine_assertion_failure_raw():
    log = "XCTAssertEqual failed: ('a') is not equal to ('b')\n"
    assert gate._ui_host_classify(log) is None


def test_ui_host_classify_recognises_a_hung_control_session():
    # macOS 26 / Xcode 26 denial signature: the runner launches but hangs before
    # connecting, so LoopflowUITests never executes. Observed on the real host
    # (exit 65, ~710s hang). Must classify as a capability gap, not a red test.
    log = (
        "Timed out after 120.0s while initiating control session with daemon.\n"
        "Testing failed:\n"
        "\tLoopflowUITests-Runner (37114) encountered an error "
        "(The test runner hung before establishing connection.)\n"
        "** TEST FAILED **\n"
    )
    refined = gate._ui_host_classify(log)
    assert refined is not None and "MISSING CAPABILITY" in refined


def test_ui_host_result_bundle_is_per_run_not_a_fixed_path():
    # xcodebuild test exits 64 rather than overwrite an existing -resultBundlePath,
    # so a fixed path made the second --ui-host run onward die before launching a
    # test. The bundle must live under this run's pid-scoped artifact dir.
    cmds = gate._ui_host_commands([])
    test_cmd = next(c for c in cmds if c.label == "ui-host")
    idx = test_cmd.argv.index("-resultBundlePath")
    bundle = Path(test_cmd.argv[idx + 1])
    assert bundle.parent.parent == gate._run_artifact_root()
    assert bundle != ROOT / gate.XCODE_DERIVED_DATA / "ui-host.xcresult"
    assert str(gate._run_artifact_root()).endswith(f"run-{gate.os.getpid()}")


def test_loopflow_compiles_without_launching_hosted_ui():
    commands = gate._loopflow_commands([])
    xcodebuild = next(command for command in commands if command.label == "xcodebuild")
    assert "build-for-testing" in xcodebuild.argv
    assert not {"test", "test-without-building"}.intersection(xcodebuild.argv)


def test_machine_lock_is_exclusive_and_names_the_holder(tmp_path, monkeypatch):
    # Two acquisitions must conflict (even in one process — flock is per open
    # file description), and the loser gets an actionable message, not a queue.
    monkeypatch.setattr(gate, "_MACHINE_LOCK_DIR", tmp_path)

    first, first_msg = gate._acquire_machine_lock("probe")
    assert first is not None and first_msg is None

    second, second_msg = gate._acquire_machine_lock("probe")
    assert second is None
    assert second_msg is not None
    assert "MACHINE LOCK HELD" in second_msg
    assert str(gate.os.getpid()) in second_msg  # holder pid is named

    first.close()  # releasing frees the lock for the next run
    third, third_msg = gate._acquire_machine_lock("probe")
    assert third is not None and third_msg is None
    third.close()


def test_ui_host_leak_is_named_with_the_repair(monkeypatch):
    # Automation Mode still enabled after the settle window is a leak: the
    # failure must name the state and the exact repair (killall testmanagerd +
    # a clean rerun), because SIP blocks every other escape.
    monkeypatch.setattr(gate.platform, "system", lambda: "Darwin")
    monkeypatch.setattr(gate, "_automation_mode_enabled", lambda: True)
    monkeypatch.setattr(gate, "_AUTOMATION_SETTLE_S", 0)

    leak = gate._ui_host_postcheck()

    assert leak is not None
    assert "AUTOMATION MODE LEAKED" in leak
    assert "killall testmanagerd" in leak
    assert "UI_HOST_GATE.md" in leak


def test_ui_host_postcheck_is_quiet_when_the_mode_released(monkeypatch):
    monkeypatch.setattr(gate.platform, "system", lambda: "Darwin")
    monkeypatch.setattr(gate, "_automation_mode_enabled", lambda: False)
    assert gate._ui_host_postcheck() is None


def test_suite_postcheck_fails_a_passing_run(tmp_path, monkeypatch, capsys):
    # A suite whose commands all pass but whose postcheck reports leaked
    # machine state must fail — a green gate that wedged the host is a lie.
    monkeypatch.setattr(gate, "_gate_evidence_root", lambda: tmp_path / "evidence")
    monkeypatch.setattr(gate, "_run_artifact_root", lambda: tmp_path / "artifacts")
    monkeypatch.setattr(gate, "_tree_fingerprint", lambda: "tree")
    command = _cmd(["bash", "-c", "exit 0"], "probe")
    suite = gate.Suite(
        name="probe",
        slow=False,
        trigger_desc="test fixture",
        match=lambda _changed: True,
        build=lambda _changed: [command],
        postcheck=lambda: "AUTOMATION MODE LEAKED: fixture",
    )
    plan = gate.Plan(suite=suite, run=True, reason="test fixture", commands=[command])

    assert gate.run_plans([plan], kind="changed") == 1
    assert "AUTOMATION MODE LEAKED: fixture" in capsys.readouterr().out


def test_ui_host_suite_serializes_and_checks_machine_state():
    ui = next(s for s in gate.SUITES if s.name == "ui-host")
    assert ui.machine_lock == "ui-host"
    assert ui.postcheck is gate._ui_host_postcheck


@pytest.mark.parametrize(
    "path",
    [
        "swift/LoopflowMac/Views/WorkSurfaceView.swift",
        "scripts/loopflow-dev.py",
        "rust/loopflow/build.rs",
        "rust/loopflow-execution/build.rs",
        "rust/loopflow-terminal/build.rs",
        "rust/loopflow-terminal/ghostty-vt.json",
        "rust/loopflow-terminal/ghostty-vt-patches/0004-vt-darwin-runtime.patch",
    ],
)
def test_desktop_changes_select_headless_checks_without_host_automation(path: str) -> None:
    plans = gate.build_plan(changed=[path], run_all=False, forced=set())
    selected = {plan.suite.name: plan for plan in plans if plan.run}
    assert "swift" in selected
    assert "ui-host" not in selected
    commands = selected["swift"].commands
    assert any(command.argv[0] == "scripts/test_desktop.sh" for command in commands)
    assert not any("scripts/prove_wave_surface_states.sh" in command.argv for command in commands)
    # The slower Xcode compile remains explicit, but must recognize these inputs.
    assert next(s for s in gate.SUITES if s.name == "loopflow").match([path])


@pytest.mark.parametrize(
    ("path", "suites"),
    [
        ("rust/loopflow-storage/src/sqlite/sessions.rs", {"swift", "e2e"}),
        ("rust/loopflow-storage/src/copy.rs", {"e2e"}),
        ("rust/loopflow-execution/src/store/sessions.rs", {"e2e"}),
        ("rust/loopflow-execution/src/git/worktrees.rs", {"e2e"}),
    ],
)
def test_relocated_storage_keeps_its_boundary_checks(path: str, suites: set[str]) -> None:
    assert (ROOT / path).is_file()
    selected = {suite.name for suite in gate.SUITES if suite.match([path])}
    assert suites <= selected


def test_recovery_has_time_beyond_read_only_inventory(tmp_path, monkeypatch):
    script = tmp_path / "resources.py"
    script.write_text("import time; time.sleep(0.2); print('{\"ok\":true}')")
    monkeypatch.setattr(gate, "RESOURCE_SCRIPT", script)
    monkeypatch.setattr(gate, "RESOURCE_READ_TIMEOUT", 0.05)
    monkeypatch.setattr(gate, "RESOURCE_RECOVERY_TIMEOUT", 2)
    report, failure = _run_resource_check(True)
    assert report == {"ok": True}
    assert failure is None
    report, failure = _run_resource_check(False)
    assert report is None
    assert "timed out" in failure


def test_resource_timeout_stops_its_cleanup_child(tmp_path, monkeypatch):
    marker = tmp_path / "orphan"
    script = tmp_path / "resources.py"
    child = f"import time; from pathlib import Path; time.sleep(1); Path({str(marker)!r}).touch()"
    script.write_text(
        f"import subprocess, sys, time; subprocess.Popen([sys.executable, '-c', {child!r}]); "
        "time.sleep(20)"
    )
    monkeypatch.setattr(gate, "RESOURCE_SCRIPT", script)
    monkeypatch.setattr(gate, "RESOURCE_RECOVERY_TIMEOUT", 0.3)
    report, failure = _run_resource_check(True)
    assert report is None
    assert "timed out" in failure
    time.sleep(1.2)
    assert not marker.exists()


@pytest.mark.parametrize("failure", [None, "command", "postflight"])
def test_disposable_artifacts_keep_the_gate_outcome(tmp_path, monkeypatch, failure):
    artifacts = tmp_path / "artifacts"
    monkeypatch.setattr(gate, "_gate_evidence_root", lambda: tmp_path / "evidence")
    monkeypatch.setattr(gate, "_run_artifact_root", lambda: artifacts)
    monkeypatch.setattr(gate, "_tree_fingerprint", lambda: "tree")

    def resources(recover):
        report = _resource_report()
        if not recover and failure == "postflight":
            report["ok"] = False
            return report, "resource breach"
        return report, None

    monkeypatch.setattr(gate, "_run_resource_check", resources)
    plan = _plan(_cmd(["bash", "-c", "exit 1" if failure == "command" else "true"], "probe"))
    assert gate.run_plans([plan]) == (1 if failure else 0)
    assert json.loads((artifacts / ".cleanup-evidence.json").read_text()) == {
        "outcome": "failed" if failure else "passed"
    }
