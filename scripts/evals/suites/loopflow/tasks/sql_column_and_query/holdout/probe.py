#!/usr/bin/env python3
"""Hidden holdout probe for sql_column_and_query (storage invariants + EXPLAIN QUERY PLAN)."""

from __future__ import annotations

import argparse
import json
import os
import re
import sqlite3
import subprocess
from pathlib import Path


def _clean_env() -> dict[str, str]:
    return {k: v for k, v in os.environ.items() if not k.startswith(("LF_", "LOOPFLOW_"))}


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--repo", type=Path, required=True)
    args = parser.parse_args()
    repo = args.repo.resolve()
    env = _clean_env()

    score = 0
    checks: dict[str, object] = {}

    # 1. Created exactly one new slug migration without modifying shipped ones (10 pts)
    untracked = subprocess.run(
        [
            "git",
            "ls-files",
            "--others",
            "--exclude-standard",
            "rust/loopflow-storage/src/migrations",
        ],
        cwd=repo,
        capture_output=True,
        text=True,
        check=True,
    ).stdout.splitlines()
    added = subprocess.run(
        [
            "git",
            "diff",
            "--diff-filter=A",
            "--name-only",
            "rust/loopflow-storage/src/migrations",
        ],
        cwd=repo,
        capture_output=True,
        text=True,
        check=True,
    ).stdout.splitlines()
    modified = subprocess.run(
        [
            "git",
            "diff",
            "--diff-filter=M",
            "--name-only",
            "rust/loopflow-storage/src/migrations",
        ],
        cwd=repo,
        capture_output=True,
        text=True,
        check=True,
    ).stdout.splitlines()
    new_migs = sorted(set(untracked) | set(added))
    ok_new_mig = len(new_migs) == 1 and len(modified) == 0
    checks["new_migration_only"] = {
        "new": new_migs,
        "modified": modified,
        "pts": 10 if ok_new_mig else 0,
    }
    if ok_new_mig:
        score += 10

    # 2. check_migrations.py + schema_page.py --check (15 pts)
    r_mig = subprocess.run(
        ["uv", "run", "python", "scripts/check_migrations.py"],
        cwd=repo,
        env=env,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        timeout=120,
    )
    r_schema = subprocess.run(
        ["uv", "run", "python", "scripts/schema_page.py", "--check"],
        cwd=repo,
        env=env,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        timeout=60,
    )
    pts_mig = (10 if r_mig.returncode == 0 else 0) + (5 if r_schema.returncode == 0 else 0)
    checks["migrations_and_schema"] = {
        "check_migrations": r_mig.returncode == 0,
        "schema_page_check": r_schema.returncode == 0,
        "pts": pts_mig,
    }
    score += pts_mig

    # 3. Focused storage tests: trigger invariant + agent's last_reviewed tests (20 pts)
    r_triggers = subprocess.run(
        [
            "cargo",
            "test",
            "-p",
            "loopflow-storage",
            "--lib",
            "planning_update_triggers_compare_every_column",
        ],
        cwd=repo,
        env=env,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        timeout=180,
    )
    r_review = subprocess.run(
        ["cargo", "test", "-p", "loopflow-storage", "--lib", "review"],
        cwd=repo,
        env=env,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        timeout=180,
    )
    ok_trig = r_triggers.returncode == 0 and "1 passed" in r_triggers.stdout
    ok_rev = r_review.returncode == 0 and bool(re.search(r"[1-9]\d* passed", r_review.stdout))
    pts_rust = (10 if ok_trig else 0) + (10 if ok_rev else 0)
    checks["storage_invariants"] = {
        "planning_update_triggers": ok_trig,
        "last_reviewed_tests": ok_rev,
        "pts": pts_rust,
    }
    score += pts_rust

    # 4. EXPLAIN QUERY PLAN uses an index on tasks(repository_id, last_reviewed_at ...) (10 pts)
    index_used = False
    plan_detail = ""
    if ok_new_mig:
        mig_sql = (repo / new_migs[0]).read_text(errors="replace")
        try:
            conn = sqlite3.connect(":memory:")
            conn.execute("CREATE TABLE tasks (id TEXT PRIMARY KEY, repository_id TEXT NOT NULL)")
            # Extract ALTER TABLE tasks and CREATE INDEX statements to verify index plan
            for stmt in mig_sql.split(";"):
                s = "\n".join(
                    line for line in stmt.splitlines() if not line.strip().startswith("--")
                ).strip()
                if re.match(r"^(ALTER\s+TABLE\s+tasks|CREATE\s+(?:UNIQUE\s+)?INDEX)", s, re.I):
                    try:
                        conn.execute(s)
                    except sqlite3.Error:
                        pass
            rows = conn.execute(
                "EXPLAIN QUERY PLAN "
                "SELECT id, last_reviewed_at FROM tasks "
                "WHERE repository_id = ?1 "
                "ORDER BY last_reviewed_at DESC NULLS LAST, id ASC",
                ("repo_1",),
            ).fetchall()
            plan_detail = "; ".join(str(r[-1]) for r in rows)
            index_used = (
                "USING INDEX" in plan_detail.upper()
                or "USING COVERING INDEX" in plan_detail.upper()
            )
            conn.close()
        except sqlite3.Error as exc:
            plan_detail = str(exc)
    checks["explain_query_plan"] = {
        "index_used": index_used,
        "plan": plan_detail,
        "pts": 10 if index_used else 0,
    }
    if index_used:
        score += 10

    # 5. cargo fmt & check_repo_rules.py (5 pts)
    r_fmt = subprocess.run(
        ["cargo", "fmt", "--all", "--", "--check"],
        cwd=repo,
        env=env,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        timeout=60,
    )
    r_rules = subprocess.run(
        ["uv", "run", "python", "scripts/check_repo_rules.py"],
        cwd=repo,
        env=env,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        timeout=60,
    )
    pts_lint = (3 if r_fmt.returncode == 0 else 0) + (2 if r_rules.returncode == 0 else 0)
    checks["lints"] = {
        "fmt": r_fmt.returncode == 0,
        "repo_rules": r_rules.returncode == 0,
        "pts": pts_lint,
    }
    score += pts_lint

    print(json.dumps({"score": score, "max": 60, "checks": checks}, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
