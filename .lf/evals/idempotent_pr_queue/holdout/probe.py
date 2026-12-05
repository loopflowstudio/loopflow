#!/usr/bin/env python3
"""Hidden holdout probe for idempotent_pr_queue (#2004)."""

from __future__ import annotations

import argparse
import json
import os
import subprocess
from pathlib import Path

HOLDOUT_RS = r'''
use loopflow_model::durable::TaskId;
use loopflow_storage::sqlite::tracker_actions::{ActionOwner, Resolution};
use loopflow_storage::sqlite::SqliteStore;
use loopflow_storage::test_fixture;
use loopflow_storage::work::task::NewTask;
use rusqlite::{params, Connection};

fn setup() -> (tempfile::TempDir, SqliteStore, TaskId) {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("db");
    let store = test_fixture::open(&db).unwrap();
    let repo_id = test_fixture::repository(&store, "/repo");
    let task_id = TaskId::new();
    store
        .create_task(&NewTask {
            repository_id: repo_id,
            id: task_id.clone(),
            project_id: None,
            title: "Holdout task".into(),
            description: String::new(),
            due_date: None,
        })
        .unwrap();
    let conn = Connection::open(&db).unwrap();
    conn.execute(
        "UPDATE tasks SET external_issue_id=?2 WHERE id=?1",
        params![task_id.as_str(), "ext-123"],
    )
    .unwrap();
    (dir, store, task_id)
}

#[test]
fn eval_dedupes_queued_and_confirmed_same_state() {
    const URL: &str = "https://github.com/acme/repo/pull/42";
    let (_dir, store, task) = setup();
    let first = store
        .enqueue_pr_link(&task, URL, 42, "Open", None)
        .unwrap()
        .expect("should enqueue");
    let second = store
        .enqueue_pr_link(&task, URL, 42, "Open", None)
        .unwrap()
        .expect("should reuse queued");
    assert_eq!(first, second, "duplicate queued Open must reuse action");

    store
        .resolve_tracker_action(
            &first,
            &Resolution::Confirmed {
                revision: None,
                remote_id: Some("att-42".into()),
            },
        )
        .unwrap();

    let after_confirm = store
        .enqueue_pr_link(&task, URL, 42, "Open", None)
        .unwrap()
        .expect("should reuse confirmed");
    assert_eq!(first, after_confirm, "duplicate confirmed Open must reuse action");
    assert!(
        store.unconfirmed_tracker_actions("/repo").unwrap().is_empty(),
        "no new unconfirmed action should be queued"
    );
}

#[test]
fn eval_queues_on_state_transition() {
    const URL: &str = "https://github.com/acme/repo/pull/42";
    let (_dir, store, task) = setup();
    let open = store.enqueue_pr_link(&task, URL, 42, "Open", None).unwrap().unwrap();
    store
        .resolve_tracker_action(
            &open,
            &Resolution::Confirmed {
                revision: None,
                remote_id: Some("att-42".into()),
            },
        )
        .unwrap();
    let merged = store.enqueue_pr_link(&task, URL, 42, "Merged", None).unwrap().unwrap();
    assert_ne!(open, merged, "Open -> Merged must queue a fresh link action");
    let merged_again = store.enqueue_pr_link(&task, URL, 42, "Merged", None).unwrap().unwrap();
    assert_eq!(merged, merged_again, "repeat Merged must reuse action");
    let all = store.tracker_actions_for(&ActionOwner::Task(task)).unwrap();
    assert_eq!(all.len(), 2);
}

#[test]
fn eval_requeues_after_failure() {
    const URL: &str = "https://github.com/acme/repo/pull/99";
    let (_dir, store, task) = setup();
    let first = store.enqueue_pr_link(&task, URL, 99, "Open", None).unwrap().unwrap();
    store
        .resolve_tracker_action(
            &first,
            &Resolution::Retire {
                reason: "transient 502".into(),
            },
        )
        .unwrap();
    let retried = store.enqueue_pr_link(&task, URL, 99, "Open", None).unwrap().unwrap();
    assert_ne!(first, retried, "failed link action must be re-queued on next attach");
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

    test_file = repo / "rust/loopflow-storage/tests/eval_holdout_idempotent_pr_queue.rs"
    checks: dict[str, object] = {}
    score = 0
    max_score = 70

    try:
        test_file.parent.mkdir(parents=True, exist_ok=True)
        test_file.write_text(HOLDOUT_RS)

        compile_res = _run_cargo_test(
            repo,
            "-p",
            "loopflow-storage",
            "--features",
            "test-support",
            "--test",
            "eval_holdout_idempotent_pr_queue",
            "--no-run",
        )
        checks["compiled"] = compile_res.returncode == 0
        if not checks["compiled"]:
            checks["compile_err"] = compile_res.stderr[-800:]
            print(json.dumps({"score": 0.0, "checks": checks}))
            return 1

        base_res = _run_cargo_test(
            repo, "-p", "loopflow-storage", "--lib", "sqlite::tracker_actions::tests::"
        )
        checks["baseline_ok"] = base_res.returncode == 0
        if checks["baseline_ok"]:
            score += 5
        else:
            checks["baseline_err"] = base_res.stderr[-400:]

        for name, pts in [
            ("eval_dedupes_queued_and_confirmed_same_state", 25),
            ("eval_queues_on_state_transition", 15),
            ("eval_requeues_after_failure", 10),
        ]:
            res = _run_cargo_test(
                repo,
                "-p",
                "loopflow-storage",
                "--features",
                "test-support",
                "--test",
                "eval_holdout_idempotent_pr_queue",
                name,
            )
            passed = res.returncode == 0 and "1 passed; 0 failed" in res.stdout
            checks[name] = passed
            if passed:
                score += pts
            else:
                checks[f"{name}_err"] = (res.stdout + res.stderr)[-400:]

        # Structural check: caller-side `linked_open` flag must be deleted (single owner).
        task_rs = (repo / "rust/loopflow-execution/src/ops/task.rs").read_text()
        delivery_rs = (repo / "rust/loopflow-execution/src/ops/task/delivery.rs").read_text()
        caller_flag_removed = "linked_open" not in task_rs and "linked_open" not in delivery_rs
        checks["caller_flag_removed"] = caller_flag_removed
        if caller_flag_removed:
            score += 15
    finally:
        if test_file.exists():
            test_file.unlink()

    norm = round(score / max_score, 4)
    print(json.dumps({"score": norm, "checks": checks}))
    return 0 if score == max_score else 1


if __name__ == "__main__":
    raise SystemExit(main())
