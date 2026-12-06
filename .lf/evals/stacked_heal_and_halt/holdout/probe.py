#!/usr/bin/env python3
"""Hidden holdout probe for stacked_heal_and_halt (#1770)."""

from __future__ import annotations

import argparse
import json
import os
import subprocess
from pathlib import Path


def _clean_env() -> dict[str, str]:
    return {k: v for k, v in os.environ.items() if not k.startswith(("LF_", "LOOPFLOW_"))}


def _run_cargo_test(repo: Path, *args: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        ["cargo", "test", *args],
        cwd=repo,
        env=_clean_env(),
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        timeout=300,
    )


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--repo", type=Path, required=True)
    args = parser.parse_args()
    repo = args.repo.resolve()

    patch_path = Path(__file__).resolve().parent / "tests.patch"
    sync_rs = repo / "rust/loopflow/tests/sync_tests.rs"
    ship_rs = repo / "rust/loopflow/tests/linear/task_graph_launch_tests.rs"
    orig_sync = sync_rs.read_text()
    orig_ship = ship_rs.read_text()

    checks: dict[str, object] = {}
    score = 0
    max_score = 70

    try:
        already_present = (
            "stacked_child_rebased_onto_main_syncs_from_its_parents_merge" in orig_sync
            and "task_ship_stops_shipping_when_its_run_fails_the_same_way_every_attempt"
            in orig_ship
        )
        if not already_present:
            ap = subprocess.run(
                ["git", "apply", "--3way", str(patch_path)],
                cwd=repo,
                capture_output=True,
                text=True,
            )
            if ap.returncode != 0:
                checks["compiled"] = False
                checks["patch_err"] = (ap.stdout + ap.stderr)[-500:]
                print(json.dumps({"score": 0.0, "checks": checks}))
                return 1

        # Build both test targets (integration for sync_tests, lib for task_graph_launch_tests)
        comp_int = _run_cargo_test(repo, "-p", "loopflow", "--test", "integration", "--no-run")
        comp_lib = _run_cargo_test(repo, "-p", "loopflow", "--lib", "--no-run")
        checks["compiled"] = comp_int.returncode == 0 and comp_lib.returncode == 0
        if not checks["compiled"]:
            checks["compile_err"] = (comp_int.stderr + "\n" + comp_lib.stderr)[-800:]
            print(json.dumps({"score": 0.0, "checks": checks}))
            return 1

        # Existing fail-closed refusal test (must pass at both P and C)
        base_refuse = _run_cargo_test(
            repo,
            "-p",
            "loopflow",
            "--test",
            "integration",
            "sync_tests::stacked_sync_refuses_when_base_is_not_an_ancestor",
            "--",
            "--exact",
        )
        checks["baseline_ok"] = (
            base_refuse.returncode == 0 and "1 passed; 0 failed" in base_refuse.stdout
        )
        if checks["baseline_ok"]:
            score += 10
        else:
            checks["baseline_err"] = (base_refuse.stdout + base_refuse.stderr)[-400:]

        # Holdout 1: stacked child rebased onto main heals from parent's squash merge commit
        r1 = _run_cargo_test(
            repo,
            "-p",
            "loopflow",
            "--test",
            "integration",
            "sync_tests::stacked_child_rebased_onto_main_syncs_from_its_parents_merge",
            "--",
            "--exact",
        )
        ok1 = r1.returncode == 0 and "1 passed; 0 failed" in r1.stdout
        checks["stacked_heal_from_merge_commit"] = ok1
        if ok1:
            score += 30
        else:
            checks["stacked_heal_err"] = (r1.stdout + r1.stderr)[-400:]

        # Holdout 2: lf ship withdraws Auto-Ship after repeated identical failure
        r2 = _run_cargo_test(
            repo,
            "-p",
            "loopflow",
            "--lib",
            "task_graph_launch_tests::task_ship_stops_shipping_when_its_run_fails_the_same_way_every_attempt",
            "--",
            "--exact",
        )
        ok2 = r2.returncode == 0 and "1 passed; 0 failed" in r2.stdout
        checks["ship_halts_on_repeated_failure"] = ok2
        if ok2:
            score += 30
        else:
            checks["ship_halt_err"] = (r2.stdout + r2.stderr)[-400:]
    finally:
        sync_rs.write_text(orig_sync)
        ship_rs.write_text(orig_ship)

    norm = round(score / max_score, 4)
    print(json.dumps({"score": norm, "checks": checks}))
    return 0 if score == max_score else 1


if __name__ == "__main__":
    raise SystemExit(main())
