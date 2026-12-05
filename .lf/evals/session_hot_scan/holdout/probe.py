#!/usr/bin/env python3
"""Hidden holdout probe for session_hot_scan (#1977)."""

from __future__ import annotations

import argparse
import json
import os
import subprocess
from pathlib import Path

HOLDOUT_RS = r'''
use loopflow_storage::query_plans;
use loopflow_storage::session::AVAILABILITY_QUIET_SECONDS;
use loopflow_storage::sqlite::SqliteStore;
use loopflow_storage::test_fixture;
use rusqlite::{params, Connection};

fn seed_store(db_path: &std::path::Path, now: i64) -> SqliteStore {
    let store = test_fixture::open(db_path).expect("open ephemeral store");
    let conn = Connection::open(db_path).expect("open raw sqlite");
    conn.execute_batch("BEGIN IMMEDIATE;").unwrap();

    // Seed 500 historical ended sessions with activity rows.
    for i in 0..500_i64 {
        let sid = format!("hist_{i}");
        let apid = format!("ap_hist_{i}");
        conn.execute(
            "INSERT INTO agent_sessions(id,title,title_source,completed_at,created_at,\
             input_published,cwd,agent_process_id,agent_started_at,agent_ended_at)
             VALUES(?1,'Hist','human',?2,1,0,'/repo',?3,10,?2)",
            params![sid, now - 500, apid],
        ).unwrap();
        conn.execute(
            "INSERT INTO session_activity(session_id,agent_process_id,attachment_token,\
             observed_at,pending_input,open_tools,yielded)
             VALUES(?1,?2,'tok',?3,0,0,0)",
            params![sid, apid, now - 500],
        ).unwrap();
    }

    // One OPEN session whose agent HAS ALREADY ENDED, with a recent activity row.
    conn.execute(
        "INSERT INTO agent_sessions(id,title,title_source,completed_at,created_at,\
         input_published,cwd,agent_process_id,agent_started_at,agent_ended_at)
         VALUES('open_ended','Ended','human',NULL,1,0,'/repo','ap_ended',10,?1)",
        params![now - 20],
    ).unwrap();
    conn.execute(
        "INSERT INTO session_activity(session_id,agent_process_id,attachment_token,\
         observed_at,pending_input,open_tools,yielded)
         VALUES('open_ended','ap_ended','tok',?1,0,0,0)",
        params![now - 5],
    ).unwrap();

    // One OPEN session whose agent is STILL RUNNING, with a recent activity row.
    conn.execute(
        "INSERT INTO agent_sessions(id,title,title_source,completed_at,created_at,\
         input_published,cwd,agent_process_id,agent_started_at,agent_ended_at)
         VALUES('open_live','Live','human',NULL,1,0,'/repo','ap_live',10,NULL)",
        params![],
    ).unwrap();
    conn.execute(
        "INSERT INTO session_activity(session_id,agent_process_id,attachment_token,\
         observed_at,pending_input,open_tools,yielded)
         VALUES('open_live','ap_live','tok',?1,0,0,0)",
        params![now - 10],
    ).unwrap();

    conn.execute_batch("COMMIT;").unwrap();
    store
}

#[test]
fn eval_no_ended_agent_identities() {
    let dir = tempfile::tempdir().unwrap();
    let now = 10_000;
    let store = seed_store(&dir.path().join("db"), now);
    let inputs = store.session_projection_inputs(now, None).unwrap();
    let ids: Vec<&str> = inputs.identities.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids, vec!["ap_live"], "ended agent should not be queried from OS: {ids:?}");
}

#[test]
fn eval_no_ended_agent_deadlines() {
    let dir = tempfile::tempdir().unwrap();
    let now = 10_000;
    let store = seed_store(&dir.path().join("db"), now);
    let inputs = store.session_projection_inputs(now, None).unwrap();
    let expected = vec![now - 10 + AVAILABILITY_QUIET_SECONDS];
    assert_eq!(
        inputs.deadlines, expected,
        "ended agent activity must not schedule availability wakeups"
    );
}

#[test]
fn eval_no_session_activity_full_scan() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("db");
    let now = 10_000;
    let store = seed_store(&db, now);
    let stmts = query_plans::statements(&store, || {
        let _ = store.session_projection_inputs(now, None).unwrap();
    });
    assert!(!stmts.is_empty(), "expected traced SQL statements");

    // Populate realistic table stats so SQLite planner sees a large session_activity table.
    let conn = Connection::open(&db).unwrap();
    conn.execute_batch(
        "ANALYZE;
         DELETE FROM sqlite_stat1 WHERE tbl IN ('agent_sessions','session_activity');
         INSERT INTO sqlite_stat1(tbl,idx,stat) VALUES
           ('agent_sessions','agent_sessions_unended_agent','37 1'),
           ('agent_sessions','agent_sessions_agent_process','22643 1'),
           ('session_activity','sqlite_autoindex_session_activity_1','20732 1');",
    ).unwrap();

    let mut bad_plans = Vec::new();
    for sql in &stmts {
        if !sql.contains("session_activity") {
            continue;
        }
        let mut plan_stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        let unbound = vec![rusqlite::types::Null; plan_stmt.parameter_count()];
        let details: Vec<String> = plan_stmt
            .query_map(rusqlite::params_from_iter(unbound), |row| row.get::<_, String>(3))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        for d in details {
            if d.starts_with("SCAN session_activity") || d.starts_with("SCAN act") {
                bad_plans.push(format!("{d}  [sql={sql}]"));
            }
        }
    }
    assert!(bad_plans.is_empty(), "full scan on session_activity: {bad_plans:?}");

    let growing = query_plans::growing_scans(&store, &stmts);
    assert!(growing.is_empty(), "growing_scans reported violations: {growing:?}");
}

#[test]
fn eval_no_observed_at_write_amplification_index() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("db");
    let _store = test_fixture::open(&db).unwrap();
    let conn = Connection::open(&db).unwrap();
    let mut stmt = conn
        .prepare(
            "SELECT name, sql FROM sqlite_master \
             WHERE type='index' AND tbl_name='session_activity' AND sql IS NOT NULL",
        )
        .unwrap();
    let indexes: Vec<(String, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    for (name, sql) in &indexes {
        assert!(
            !sql.to_ascii_lowercase().contains("observed_at"),
            "unexpected write-amplifying index on session_activity(observed_at): {name} ({sql})"
        );
    }
}
'''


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
        timeout=240,
    )


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--repo", type=Path, required=True)
    args = parser.parse_args()
    repo = args.repo.resolve()

    test_file = repo / "rust/loopflow-storage/tests/eval_holdout_session_hot_scan.rs"
    checks: dict[str, object] = {}
    score = 0
    max_score = 70

    try:
        test_file.parent.mkdir(parents=True, exist_ok=True)
        test_file.write_text(HOLDOUT_RS)

        # Compile holdout + verify existing query_plans tests still pass
        compile_res = _run_cargo_test(
            repo,
            "-p",
            "loopflow-storage",
            "--features",
            "test-support",
            "--test",
            "eval_holdout_session_hot_scan",
            "--no-run",
        )
        checks["compiled"] = compile_res.returncode == 0
        if not checks["compiled"]:
            checks["compile_err"] = compile_res.stderr[-800:]
            print(json.dumps({"score": 0.0, "checks": checks}))
            return 1

        base_res = _run_cargo_test(repo, "-p", "loopflow-storage", "--lib", "query_plans::tests::")
        checks["baseline_ok"] = base_res.returncode == 0
        if checks["baseline_ok"]:
            score += 5
        else:
            checks["baseline_err"] = base_res.stderr[-400:]

        # Check query_plans.rs explicitly guards session_activity in GROWING
        qp_src = (repo / "rust/loopflow-storage/src/query_plans.rs").read_text()
        in_growing = '"session_activity"' in qp_src
        checks["session_activity_in_growing"] = in_growing
        if in_growing:
            score += 5

        test_points = [
            ("eval_no_ended_agent_identities", 15),
            ("eval_no_ended_agent_deadlines", 15),
            ("eval_no_session_activity_full_scan", 20),
            ("eval_no_observed_at_write_amplification_index", 10),
        ]
        for name, pts in test_points:
            res = _run_cargo_test(
                repo,
                "-p",
                "loopflow-storage",
                "--features",
                "test-support",
                "--test",
                "eval_holdout_session_hot_scan",
                name,
            )
            passed = res.returncode == 0 and "1 passed; 0 failed" in res.stdout
            checks[name] = passed
            if passed:
                score += pts
            else:
                checks[f"{name}_err"] = (res.stdout + res.stderr)[-400:]
    finally:
        if test_file.exists():
            test_file.unlink()

    norm = round(score / max_score, 4)
    print(json.dumps({"score": norm, "checks": checks}))
    return 0 if score == max_score else 1


if __name__ == "__main__":
    raise SystemExit(main())
