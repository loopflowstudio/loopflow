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

#[test]
fn survival_reads_selected_history_without_initializing_a_store() {
    let repo = loopflow_test_support::TestRepo::new();
    let home = tempfile::tempdir().unwrap();
    let report = |args: &[&str]| success(run(repo.path(), home.path(), args));
    repo.create_file("src/lib.rs", "fn answer() {}\n");
    repo.create_file("Cargo.lock", "excluded\n");
    repo.stage_all();
    repo.commit("Answer (#42)");
    let text = String::from_utf8(report(&["repo", "survival"])).unwrap();
    assert!(text.contains("MEDIAN BY FLOW"));
    assert!(text.contains("(no Task)"));
    assert!(text.contains("#42"));
    assert!(text.contains("1 lockfile"));

    repo.create_file("src/new.rs", "fn new() {}\n");
    repo.stage_all();
    assert!(Command::new("git")
        .current_dir(repo.path())
        .env("GIT_COMMITTER_DATE", "2090-01-01T00:00:00Z")
        .args(["commit", "-m", "Another (#43)"])
        .output()
        .unwrap()
        .status
        .success());
    let mature = String::from_utf8(report(&["repo", "survival"])).unwrap();
    assert!(mature.contains("100% (1)"));
    assert!(mature.contains("untouched (90d)"));
    let json: Value = serde_json::from_slice(&report(&[
        "repo", "survival", "--ref", "HEAD^", "--since", "7d", "--json",
    ]))
    .unwrap();
    assert_eq!(json["commits"]["pull_requests"], 1);
    assert_eq!(json["pull_requests"][0]["number"], 42);
    assert_eq!(json["by_flow"][0]["days_7"]["prs"], 0);
    let empty = report(&["repo", "survival", "--since", "2099-01-01T00:00:00Z"]);
    assert!(String::from_utf8(empty)
        .unwrap()
        .contains("No merged PRs found."));
    let non_git = run(home.path(), home.path(), &["repo", "survival"]);
    assert!(!non_git.status.success());
    assert!(String::from_utf8_lossy(&non_git.stderr).contains("not a Git repository"));
    let bad_ref = run(
        repo.path(),
        home.path(),
        &["repo", "survival", "--ref", "no-such-ref"],
    );
    assert!(!bad_ref.status.success());
    assert!(String::from_utf8_lossy(&bad_ref.stderr).contains("unknown Git ref"));
    assert!(!home.path().join(".lf/loopflow.db").exists());
}
