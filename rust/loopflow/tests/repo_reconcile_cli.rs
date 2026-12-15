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
             INSERT INTO tasks(id,repository_id,issue_identifier,issue_title,short_name,created_at)
             VALUES('{WORK}','{channel}','internal','private-title','shared',1);"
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
fn missing_proof_explains_which_peer_to_supply() {
    let dir = copies();
    let dir = dir.path();
    Connection::open(dir.join("peer.db"))
        .unwrap()
        .execute("DELETE FROM tasks WHERE id=?1", [WORK])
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

fn local_machine(db: &Path) -> String {
    Connection::open(db)
        .unwrap()
        .query_row("SELECT id FROM machines WHERE is_local=1", [], |r| r.get(0))
        .unwrap()
}

fn reoffer(dir: &Path, extra: &[&str], success: bool) -> String {
    let mut args = vec![
        "--peer-db",
        "copy.db",
        "--reoffer-spoke-fields",
        "copy.db.pre-reconcile",
    ];
    args.extend_from_slice(extra);
    reconcile(dir, "peer.db", &args, success)
}

#[test]
fn spoke_recovery_requires_the_original_mapping_and_current_hub_and_can_be_undone() {
    let dir = copies();
    let dir = dir.path();
    let hub = dir.join("copy.db");
    let spoke = dir.join("peer.db");
    let id = "task_019a4f2c110070008000000000000007";
    let hub_id = local_machine(&hub);
    for path in [&hub, &spoke] {
        Connection::open(path)
            .unwrap()
            .execute_batch(&format!(
                "INSERT INTO tasks(id,repository_id,issue_identifier,created_at)
             VALUES('{id}','{TARGET}','child',1);
             INSERT INTO repository_plans(id,repo,selected)
             VALUES('repo_019a4f2c110070008000000000000008','/other',1);
             INSERT INTO tasks(id,repository_id,issue_identifier,created_at)
             VALUES('unrelated','repo_019a4f2c110070008000000000000008','other',1);"
            ))
            .unwrap();
    }
    let edit = |sql: &str| {
        Connection::open(&spoke)
            .unwrap()
            .execute_batch(sql)
            .unwrap()
    };
    edit(&format!(
        "INSERT INTO plan_carriers(repo,carrier,peer,seen_seq,bootstrapped)
         VALUES('/private-checkout','hub','wrong',0,1);
         UPDATE tasks SET abandoned_at=51,abandon_reason='private-title' WHERE id IN ('{id}','unrelated');"
    ));
    reconcile(dir, "copy.db", PEER, true);
    let backup = dir.join("peer.db.pre-reconcile");
    let run = |success| reoffer(dir, &[], success);
    assert!(run(false).contains("canonical spoke"));
    edit(&format!("UPDATE plan_carriers SET peer='{hub_id}'; UPDATE tasks SET parent_task_id='{WORK}' WHERE id='{id}'"));
    assert!(run(false).contains("unconfirmed parent"));
    edit(&format!(
        "UPDATE tasks SET parent_task_id='{TARGET}' WHERE id='{id}'"
    ));
    let set_reason = |value: &str| {
        Connection::open(&hub)
            .unwrap()
            .execute(
                "UPDATE tasks SET abandon_reason=nullif(?1,'') WHERE id=?2",
                [value, id],
            )
            .unwrap()
    };
    set_reason("hub edit");
    assert!(run(false).contains("conflicting end"));
    set_reason("");
    assert!(!backup.exists());
    let before = fs::read(&spoke).unwrap();
    let peers = [&hub, &dir.join("copy.db.pre-reconcile")];
    let snapshot = || peers.map(|p| fs::read(p).unwrap());
    let original = snapshot();
    assert!(reoffer(dir, &["--dry-run"], true)
        .contains("would queue: 0 parent_id, 1 ended_at, 1 end_reason"));
    assert_eq!(fs::read(&spoke).unwrap(), before);
    assert!(!backup.exists());
    assert!(run(true).contains("queued: 0 parent_id, 1 ended_at, 1 end_reason"));
    let after = fs::read(&spoke).unwrap();
    assert!(run(true).contains("queued: 0 parent_id, 0 ended_at, 0 end_reason"));
    assert_eq!(fs::read(&spoke).unwrap(), after);
    assert_eq!(snapshot(), original);
    let count = || {
        Connection::open(&spoke)
            .unwrap()
            .query_row(
                "SELECT count(*) FROM plan_unsent WHERE owner_id=?1",
                [id],
                |r| r.get::<_, i64>(0),
            )
            .unwrap()
    };
    assert_eq!(count(), 2);
    fs::copy(backup, &spoke).unwrap();
    assert_eq!(count(), 0);
}

#[test]
fn moved_cancellation_requires_the_exact_work_and_unchanged_delivery_evidence() {
    let dir = copies();
    let dir = dir.path();
    let hub = dir.join("copy.db");
    let spoke = dir.join("peer.db");
    let hub_id = local_machine(&hub);
    let sender = local_machine(&spoke);
    Connection::open(&hub)
        .unwrap()
        .execute_batch(&format!(
            "UPDATE tasks SET planning_state='planned' WHERE id='{WORK}';
         INSERT INTO plan_received VALUES('{TARGET}','{sender}',7,'[]');"
        ))
        .unwrap();
    Connection::open(&spoke).unwrap().execute_batch(&format!(
        "INSERT INTO plan_carriers(repo,carrier,peer,seen_seq,bootstrapped)
         VALUES('/private-checkout','hub','{hub_id}',0,1);
         UPDATE tasks SET planning_state='canceled',abandoned_at=51,abandon_reason='private-title' WHERE id='{WORK}';"
    )).unwrap();
    reconcile(dir, "copy.db", PEER, true);
    let confirm = "--confirm-spoke-cancellation";
    let other = "task_019a4f2c110070008000000000000007";
    assert!(reoffer(dir, &[], false).contains(confirm));
    assert!(reoffer(dir, &[confirm, other], false).contains(confirm));
    let run = |success| reoffer(dir, &[confirm, WORK], success);
    let receipt = |seq| {
        Connection::open(&hub)
            .unwrap()
            .execute("UPDATE plan_received SET seq=?1", [seq])
            .unwrap()
    };
    receipt(8);
    assert!(run(false).contains("before exchanging"));
    assert!(!dir.join("peer.db.pre-reconcile").exists());
    receipt(7);
    assert!(run(true).contains("1 ended_at, 1 end_reason, 1 status"));
    assert!(run(true).contains("0 ended_at, 0 end_reason, 0 status"));
    let db = Connection::open(&spoke).unwrap();
    let fields = db
        .prepare("SELECT field FROM plan_unsent WHERE owner_id=?1 ORDER BY field")
        .unwrap()
        .query_map([WORK], |r| r.get::<_, String>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(fields, ["end_reason", "ended_at", "status"]);
}

#[test]
fn retaining_both_timestamps_requires_matching_completions_and_an_explicit_id() {
    let dir = copies();
    let dir = dir.path();
    let hub = dir.join("copy.db");
    let spoke = dir.join("peer.db");
    let id = "task_019a4f2c110070008000000000000007";
    let machine = local_machine(&hub);
    for db in [&hub, &spoke] {
        Connection::open(db).unwrap().execute(
            "INSERT INTO tasks(id,repository_id,issue_identifier,created_at,planning_state,planning_completed_at)
             VALUES(?1,?2,'idle',1,'completed','2024-01-01T00:00:00Z')",
            [id,TARGET],
        ).unwrap();
    }
    Connection::open(&spoke)
        .unwrap()
        .execute_batch(&format!(
            "INSERT INTO plan_carriers(repo,carrier,peer,seen_seq,bootstrapped)
         VALUES('/private-checkout','hub','{machine}',0,1);
         UPDATE tasks SET abandoned_at=51,abandon_reason='private-title' WHERE id='{id}';"
        ))
        .unwrap();
    reconcile(dir, "copy.db", PEER, true);
    assert!(reoffer(dir, &[], false).contains("conflicting end"));
    assert!(!dir.join("peer.db.pre-reconcile").exists());
    fs::rename(dir.join("copy.db.pre-reconcile"), &hub).unwrap();
    let args = ["--peer-db", "peer.db", "--preserve-spoke-abandonment", id];
    let completion = |time: &str| {
        Connection::open(&hub)
            .unwrap()
            .execute(
                "UPDATE tasks SET planning_completed_at=?1 WHERE id=?2",
                [time, id],
            )
            .unwrap();
    };
    completion("2024-01-02T00:00:00Z");
    assert!(reconcile(dir, "copy.db", &args, false).contains("identical completion"));
    completion("2024-01-01T00:00:00Z");
    assert!(reconcile(dir, "copy.db", &args, true).contains("abandonments alongside completion: 1"));
    assert!(reoffer(dir, &[], true).contains("0 ended_at, 0 end_reason"));
    assert!(Connection::open(&hub)
        .unwrap()
        .prepare(
            "SELECT 1 FROM tasks WHERE id=?1 AND abandoned_at=51 AND abandon_reason='private-title'
         AND planning_completed_at='2024-01-01T00:00:00Z'"
        )
        .unwrap()
        .exists([id])
        .unwrap());
}
