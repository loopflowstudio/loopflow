use std::fs;
use std::path::Path;

use rusqlite::Connection;
use tempfile::TempDir;

use crate::repo_commands::run;

const SOURCE: &str = "repo_019a4f2c110070008000000000000002";
const TARGET: &str = "repo_0199a2f1000070008000000000000001";
const WORK: &str = "task_019a4f2c110070008000000000000003";
const PEER: &[&str] = &["--peer-db", "peer.db"];

fn copies() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (name, channel) in [("copy.db", SOURCE), ("peer.db", TARGET)] {
        let path = dir.path().join(name);
        drop(loopflow_storage::test_fixture::open(&path).unwrap());
        Connection::open(path).unwrap().execute_batch(&format!(
            "INSERT INTO repository_plans(id,repo,selected) VALUES('{channel}','/private-checkout',1);
             INSERT INTO waves(id,name,repo,created_at) VALUES('wave','name','/private-checkout',1);
             INSERT INTO projects(id,wave_id,created_at) VALUES('proj_019a4f2c110070008000000000000005','wave',1);
             INSERT INTO tasks(id,repository_id,issue_identifier,issue_title,short_name,created_at,project_id)
             VALUES('{WORK}','{channel}','internal','private-title','shared',1,'proj_019a4f2c110070008000000000000005');"
        )).unwrap();
    }
    Connection::open(dir.path().join("copy.db"))
        .unwrap()
        .execute(
            "INSERT INTO repository_plans(id,repo,selected) VALUES(?1,'/private-checkout',0)",
            [TARGET],
        )
        .unwrap();
    dir
}

fn reconcile(dir: &Path, db: &str, extra: &[&str], success: bool) -> String {
    let mut args = vec![
        "repo",
        "reconcile",
        "--db",
        db,
        "--from",
        SOURCE,
        "--to",
        TARGET,
    ];
    args.extend_from_slice(extra);
    let output = run(dir, dir, &args);
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.status.success(), success, "{text}");
    for private in [
        "private-title",
        "/private-checkout",
        WORK,
        db,
        "peer.db",
        "rollback.db",
    ] {
        assert!(!text.contains(private), "{text}");
    }
    text
}

fn channel(path: &Path) -> String {
    Connection::open(path)
        .unwrap()
        .query_row(
            "SELECT sync_channel FROM tasks WHERE id=?1",
            [WORK],
            |row| row.get(0),
        )
        .unwrap()
}

#[test]
fn preview_repair_and_repeat_without_initializing_a_machine() {
    let dir = copies();
    let dir = dir.path();
    let db = dir.join("copy.db");
    let backup = dir.join("copy.db.pre-reconcile");
    let before = fs::read(&db).unwrap();
    let peer = fs::read(dir.join("peer.db")).unwrap();
    let preview = reconcile(dir, "copy.db", &["--peer-db", "peer.db", "--dry-run"], true);
    assert!(preview.contains("peer_shared_work (1 shared, 0 local-only)"));
    assert!(preview.contains("would move: 1 tasks"));
    assert_eq!(fs::read(&db).unwrap(), before);
    assert!(!backup.exists());

    let report = reconcile(dir, "copy.db", PEER, true);
    assert!(report.contains("reconciled:") && report.contains("published: 1 plan_changes"));
    assert_eq!(channel(&db), TARGET);
    assert_eq!(channel(&backup), SOURCE);
    let after = fs::read(&db).unwrap();
    assert!(reconcile(dir, "copy.db", &[], true).contains("already reconciled"));
    assert_eq!(fs::read(&db).unwrap(), after);
    assert_eq!(fs::read(dir.join("peer.db")).unwrap(), peer);
    assert!(!dir.join(".lf/loopflow.db").exists());
    // A rollback of this closed copy restores the original channel.
    fs::copy(backup, &db).unwrap();
    assert_eq!(channel(&db), SOURCE);
}

#[test]
fn a_matching_project_and_checkout_do_not_replace_shared_work() {
    let dir = copies();
    let dir = dir.path();
    Connection::open(dir.join("peer.db"))
        .unwrap()
        .execute(
            "UPDATE tasks SET id='task_019a4f2c110070008000000000000004' WHERE id=?1",
            [WORK],
        )
        .unwrap();
    let before = fs::read(dir.join("copy.db")).unwrap();
    for extra in [&[][..], PEER] {
        let error = reconcile(dir, "copy.db", extra, false);
        assert!(
            error.contains("--peer-db") && error.contains("shared non-root Work IDs"),
            "{error}"
        );
    }
    assert_eq!(fs::read(dir.join("copy.db")).unwrap(), before);
    assert!(!dir.join("copy.db.pre-reconcile").exists());
}

#[test]
fn refuses_own_store_collisions_and_overwriting_a_backup() {
    let dir = copies();
    let dir = dir.path();
    fs::create_dir_all(dir.join(".lf")).unwrap();
    let own = dir.join(".lf/loopflow.db");
    fs::write(&own, "not a database").unwrap();
    assert!(reconcile(dir, ".lf/loopflow.db", PEER, false).contains("reconcile a copy"));
    assert_eq!(fs::read(&own).unwrap(), b"not a database");

    let backup = dir.join("rollback.db");
    fs::write(&backup, "prior rollback").unwrap();
    let error = reconcile(
        dir,
        "copy.db",
        &["--peer-db", "peer.db", "--backup", "rollback.db"],
        false,
    );
    assert!(error.contains("unused --backup"));
    assert_eq!(fs::read(backup).unwrap(), b"prior rollback");
    let db = dir.join("copy.db");
    Connection::open(&db)
        .unwrap()
        .execute(
            "INSERT INTO tasks(id,repository_id,issue_identifier,short_name,created_at)
         VALUES('task_019a4f2c110070008000000000000006',?1,'collision','shared',1)",
            [TARGET],
        )
        .unwrap();
    let error = reconcile(dir, "copy.db", PEER, false);
    assert!(error.contains("active sibling name"), "{error}");
    assert_eq!(channel(&db), SOURCE);
    assert!(!dir.join("copy.db.pre-reconcile").exists());
}

#[test]
fn repair_never_routes_to_a_machine_or_runs_as_a_preview_of_work_selection() {
    let dir = copies();
    let dir = dir.path();
    for (flags, message) in [
        (&["--machine", "elsewhere"][..], "cannot use --machine"),
        (&["--explain"][..], "--dry-run"),
        (&["--json"][..], "--json"),
    ] {
        let mut args = flags.to_vec();
        args.extend([
            "repo",
            "reconcile",
            "--db",
            "copy.db",
            "--from",
            SOURCE,
            "--to",
            TARGET,
        ]);
        args.extend_from_slice(PEER);
        let output = run(dir, dir, &args);
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success() && error.contains(message),
            "{error}"
        );
    }
    assert_eq!(channel(&dir.join("copy.db")), SOURCE);
    assert!(!dir.join(".lf/loopflow.db").exists());
}
