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
