use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;

pub(super) fn run(repo: &Path, home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_lf"))
        .env_clear()
        .env("HOME", home)
        .env("LF_HOME", home.join(".lf"))
        .env("PATH", "/usr/bin:/bin")
        .env("NO_COLOR", "1")
        .current_dir(repo)
        .args(args)
        .output()
        .unwrap()
}

fn success(output: Output) -> Vec<u8> {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

#[test]
fn ci_remains_a_read_only_home_report_outside_a_checkout() {
    let dir = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let report: Value = serde_json::from_slice(&success(run(
        dir.path(),
        home.path(),
        &["ci", "--repo", "example/repo", "--json"],
    )))
    .unwrap();
    assert_eq!(report["repo"], "example/repo");
    assert_eq!(report["summary"]["incidents"], 0);
    assert!(report["summary"]["median_detection_seconds"].is_null());
    assert_eq!(report["incidents"], serde_json::json!([]));
    let db = rusqlite::Connection::open(home.path().join(".lf/loopflow.db")).unwrap();
    let sessions: i64 = db
        .query_row("SELECT count(*) FROM agent_sessions", [], |row| row.get(0))
        .unwrap();
    let processes: i64 = db
        .query_row("SELECT count(*) FROM processes", [], |row| row.get(0))
        .unwrap();
    assert_eq!(sessions, 0);
    // Nothing references the finished read, so its exit forgets it.
    assert_eq!(processes, 0);
}

#[test]
fn temporary_checkout_does_not_register_in_persistent_store() {
    use loopflow_test_support::TestRepo;
    use std::fs;

    let Some(home) = loopflow_storage::test_fixture::persistent_home() else {
        return;
    };
    let repo = TestRepo::new();
    for args in [
        &["repo"][..],
        &["work", "create", "Experiment"],
        &["memory", "add", "--repository", "Experiment"],
        &["worktree", "create", "experiment"],
    ] {
        let output = run(repo.path(), home.path(), args);
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{args:?} unexpectedly succeeded");
        assert!(
            error.contains("temporary checkout")
                && error.contains("LF_HOME")
                && error.contains("loopflow.db"),
            "{args:?}: {error}"
        );
    }

    let linked = repo.create_named_worktree("scratch");
    fs::write(linked.join("note.txt"), "experiment").unwrap();
    let commit = run(&linked, home.path(), &["ws", "commit", "-m", "Try it"]);
    fs::remove_dir_all(&linked).unwrap();
    success(commit);

    let db = rusqlite::Connection::open(home.path().join(".lf/loopflow.db")).unwrap();
    for query in [
        "SELECT count(*) FROM repository_plans",
        "SELECT count(*) FROM tasks WHERE issue_title <> 'My Work'",
        "SELECT count(*) FROM workspaces",
    ] {
        assert_eq!(
            db.query_row(query, [], |row| row.get::<_, i64>(0)).unwrap(),
            0,
            "{query}"
        );
    }
    let locators = repo.path().join(".git/loopflow");
    if locators.exists() {
        for machine in fs::read_dir(locators).unwrap() {
            assert!(!machine.unwrap().path().join("loopflow-repository").exists());
        }
    }

    let disposable = tempfile::tempdir().unwrap();
    success(run(repo.path(), disposable.path(), &["repo"]));
    success(run(
        repo.path(),
        disposable.path(),
        &["work", "create", "Experiment"],
    ));
}
