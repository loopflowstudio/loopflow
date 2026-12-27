use std::path::Path;

use loopflow_model::durable::TaskId;
use loopflow_model::plan::PlanField;
use rusqlite::{params, Connection};
use serde_json::json;

use super::{apply_before_migration, apply_sqlite_preview, apply_sqlite_with_backup};
use crate::planning_sync::TrackerKind;
use crate::sqlite::tracker_actions::{ActionOwner, ActionPhase};
use crate::sqlite::SqliteStore;
use crate::test_fixture::{build, exchange, key, observers};

const V1: &str = "unify_work_tree";
const V2: &str = "personal_root_key_settings_usage_rollups";
const V3: &str = "usage_routing";
const REPOSITORY: &str = "repo_11111111111111111111111111111111";
const TASK: &str = "task_11111111111111111111111111111111";

fn sender_before(cut: &str) -> (tempfile::TempDir, Connection) {
    let dir = tempfile::tempdir().unwrap();
    let mut conn = Connection::open(dir.path().join("sender.db")).unwrap();
    let tx = conn.transaction().unwrap();
    apply_before_migration(&observers(), &build(), &tx, cut);
    tx.execute(
        "INSERT INTO repository_plans(id,repo,selected) VALUES(?1,'/repo',1)",
        [REPOSITORY],
    )
    .unwrap();
    tx.execute(
        "INSERT INTO tasks(id,repository_id,external_issue_id,issue_identifier,issue_title,created_at,updated_at,planning_state)
         VALUES(?1,?2,'fake-issue','PROOF-1','A',1,1,'unstarted')",
        [TASK, REPOSITORY],
    ).unwrap();
    if cut != V1 {
        tx.execute(
            "INSERT INTO work_links(id,repo_id,work_id,domain,provider,external_kind,external_id,external_identifier,created_at,updated_at)
             VALUES('link_'||?1,?2,?1,'tracker','linear','issue','fake-issue','PROOF-1',1,1)",
            [TASK, REPOSITORY],
        ).unwrap();
    }
    tx.commit().unwrap();
    (dir, conn)
}

fn pair_with_hub(conn: &Connection) {
    conn.execute_batch(
        "INSERT INTO plan_carriers(repo,carrier,peer,seen_seq,bootstrapped)
         VALUES('/repo','hub','hub',1,1)",
    )
    .unwrap();
}

fn mark_unsent(conn: &Connection, id: &str, field: &str) {
    conn.execute(
        "INSERT INTO plan_unsent(repo,owner_table,owner_id,field) VALUES('/repo','tasks',?1,?2)",
        [id, field],
    )
    .unwrap();
}

fn freeze(conn: &Connection, kind: &str, id: &str, field: &str, value: serde_json::Value) {
    mark_unsent(conn, id, field);
    let page = json!({
        "records": [{"kind":kind, "id":id, "fields":[{"field":field, "value":value}]}],
        "next": null
    });
    conn.execute(
        "INSERT INTO plan_outgoing(repository_id,hub_id,seq,page) VALUES(?1,'hub',2,?2)",
        params![REPOSITORY, page.to_string()],
    )
    .unwrap();
}

fn copy_store(source: &Connection) -> Connection {
    let mut copy = Connection::open_in_memory().unwrap();
    rusqlite::backup::Backup::new(source, &mut copy)
        .unwrap()
        .run_to_completion(128, std::time::Duration::ZERO, None)
        .unwrap();
    copy
}

fn assert_refused(conn: &Connection, detail: &str) -> String {
    conn.execute_batch("PRAGMA journal_mode = WAL").unwrap();
    let path = Path::new(conn.path().unwrap());
    // In a Git checkout, lf repo tracker resolves the repository before migrating.
    let registry = SqliteStore::open_read_only(path, key).unwrap();
    assert_eq!(
        registry.repository_id("/repo").unwrap().unwrap().as_str(),
        REPOSITORY
    );
    // A second connection observes any commit, including a partial shadow repair.
    let reader = registry.conn.lock().unwrap();
    let version = || {
        reader
            .pragma_query_value(None, "data_version", |row| row.get::<_, i64>(0))
            .unwrap()
    };
    let before = version();
    let error = apply_sqlite_preview(&build(), conn, &observers())
        .unwrap_err()
        .to_string();
    assert!(conn.is_autocommit());
    assert_eq!(version(), before);
    let actual = apply_sqlite_with_backup(&build(), conn, path, &observers()).unwrap_err();
    assert_eq!(actual.to_string(), error);
    assert!(conn.is_autocommit());
    assert_eq!(version(), before);
    assert!(
        error.contains(&format!("repository {REPOSITORY}, hub hub, {detail}")),
        "{error}"
    );
    error
}

#[test]
fn lost_reply_blocks_preview_and_promotion_even_after_a_clean_preview() {
    for (cut, kind, field) in [(V1, "task", "task_title"), (V2, "work", "title")] {
        let (_dir, conn) = sender_before(cut);
        apply_sqlite_preview(&build(), &copy_store(&conn), &observers()).unwrap();
        let hub = hub_after_lost_reply(&conn, "A", json!([]));
        let refused = hub_after_lost_reply(
            &conn,
            "earlier",
            json!([{"kind":kind,"id":TASK,"reason":"conflict"}]),
        );
        pair_with_hub(&conn);
        freeze(&conn, kind, TASK, field, json!("A"));
        let message = assert_refused(&conn, "sequence 2");
        assert!(
            message.contains("lf task sync")
                && message.contains("lf work sync")
                && message.contains("nothing unsent"),
            "{message}"
        );

        // After the old reply arrives, only newer or refused fields stay unsent.
        conn.execute_batch("UPDATE plan_outgoing SET page=NULL")
            .unwrap();
        let newer = copy_store(&conn);
        newer
            .execute("UPDATE tasks SET issue_title='C' WHERE id=?1", [TASK])
            .unwrap();
        reconnect_twice(newer, copy_store(&hub), "A", Some("C"));

        reconnect_twice(copy_store(&conn), refused, "earlier", Some("A"));

        // A was accepted and nothing else changed locally. Only B should arrive.
        conn.execute_batch("DELETE FROM plan_unsent").unwrap();
        reconnect_twice(conn, hub, "A", None);
    }
}

#[test]
fn newer_settings_and_unreadable_disconnected_upload_survive_refusal() {
    let (_dir, conn) = sender_before(V2);
    conn.execute_batch(
        "INSERT INTO plan_outgoing(repository_id,hub_id,seq,page)
         VALUES('repo_22222222222222222222222222222222','previous-hub',17,'private broken payload')",
    ).unwrap();
    freeze(
        &conn,
        "work",
        REPOSITORY,
        "settings",
        json!({"yolo":true,"skills":{"implement":{"agent":"codex"}}}),
    );
    conn.execute(
        r#"INSERT INTO work_settings(work_id,key,value_json,updated_at)
        VALUES(?1,'skills','{"implement":{"agent":"pi","chrome":true}}',5)"#,
        [REPOSITORY],
    )
    .unwrap();
    let error = assert_refused(&conn, "sequence 2");
    assert!(
        error.find(REPOSITORY).unwrap() < error.find("previous-hub, sequence 17").unwrap(),
        "{error}"
    );
    assert!(
        !error.contains("private") && !error.contains("codex"),
        "{error}"
    );
}

#[test]
fn refusal_rolls_back_a_repairable_shadow_and_newer_local_edit() {
    let (_dir, conn) = sender_before(V1);
    pair_with_hub(&conn);
    freeze(&conn, "task", TASK, "task_title", json!("A"));
    conn.execute("UPDATE tasks SET issue_title='C' WHERE id=?1", [TASK])
        .unwrap();
    conn.execute(
        "INSERT INTO tasks(id,repository_id,issue_identifier,issue_title,created_at)
         VALUES(?1,?1,?1,'Imported repository',1)",
        [REPOSITORY],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO plan_changes(repo,owner_table,owner_id) VALUES('/repo','tasks',?1)",
        [REPOSITORY],
    )
    .unwrap();
    assert_refused(&conn, "sequence 2");
}

#[test]
fn paired_settings_must_sync_even_after_the_old_page_was_acknowledged() {
    let (_dir, sender) = sender_before(V2);
    sender
        .execute(
            r#"INSERT INTO work_settings(work_id,key,value_json,updated_at)
               VALUES(?1,'agent','"codex"',1)"#,
            [TASK],
        )
        .unwrap();
    let hub = copy_store(&sender);
    mark_unsent(&sender, TASK, "settings");

    // Without a Hub carrier, the local edit can migrate to an individual key.
    let local = upgrade(copy_store(&sender));
    let task = TaskId::from_raw(TASK);
    let agent = |store: &SqliteStore| {
        let settings = store.work_settings_for(&[&task]).unwrap();
        settings[&task].last().unwrap().values.get("agent").cloned()
    };
    assert_eq!(agent(&local), Some(json!("codex")));

    // A normal edit can hide a removal too, even before the first upload.
    pair_with_hub(&sender);
    let error = assert_refused(&sender, "unsent settings");
    assert!(
        error.contains("lf work sync") && !error.contains("codex"),
        "{error}"
    );

    // The Hub accepted agent=codex. Removing it while waiting for the reply
    // left just the dirty map and a reserved sequence on the sender.
    sender
        .execute("DELETE FROM work_settings WHERE work_id=?1", [TASK])
        .unwrap();
    sender
        .execute(
            "INSERT INTO plan_outgoing(repository_id,hub_id,seq) VALUES(?1,'hub',2)",
            [REPOSITORY],
        )
        .unwrap();
    let error = assert_refused(&sender, "unsent settings");
    assert!(!error.contains("sequence 2"), "{error}");

    // The next v2 exchange delivered the empty map and acknowledged it.
    hub.execute("DELETE FROM work_settings WHERE work_id=?1", [TASK])
        .unwrap();
    sender
        .execute_batch("DELETE FROM plan_unsent; UPDATE plan_outgoing SET seq=3")
        .unwrap();
    let sender = upgrade(sender);
    let hub = upgrade(hub);
    for _ in 0..2 {
        exchange(&sender, "/repo", &hub, "/repo");
        assert_eq!(sender.plan_unsent("/repo", "hub", 0).unwrap().count, 0);
        assert_eq!(agent(&sender), None);
        assert_eq!(agent(&hub), None);
    }
}

#[test]
fn compatible_upgrade_keeps_the_frozen_sequence_and_value() {
    let (_dir, conn) = sender_before(V3);
    pair_with_hub(&conn);
    freeze(&conn, "work", TASK, "title", json!("A"));
    conn.execute("UPDATE tasks SET issue_title='C' WHERE id=?1", [TASK])
        .unwrap();
    let store = upgrade(conn);
    let scope = store.plan_scope("/repo").unwrap().unwrap();
    let (request, _) = store
        .stage_plan_upload("/repo", &scope, "hub", None, usize::MAX)
        .unwrap()
        .unwrap();
    assert_eq!(request.sender_seq, 2);
    assert_eq!(
        request.records[0].fields,
        [PlanField::Title(Some("A".into()))]
    );
}

// The Hub answered sequence 2, lost the reply and saved B.
fn hub_after_lost_reply(
    sender: &Connection,
    first_title: &str,
    not_taken: serde_json::Value,
) -> Connection {
    let hub = copy_store(sender);
    hub.execute(
        "INSERT INTO plan_received(repository_id,sender_machine,seq,not_taken)
         SELECT ?1,id,2,?2 FROM machines WHERE is_local=1",
        params![REPOSITORY, not_taken.to_string()],
    )
    .unwrap();
    hub.execute(
        "UPDATE machines SET id='home_22222222222222222222222222222222' WHERE is_local=1",
        [],
    )
    .unwrap();
    hub.execute("UPDATE tasks SET issue_title='B' WHERE id=?1", [TASK])
        .unwrap();
    hub.execute(
        "INSERT INTO plan_changes(seq,repo,owner_table,owner_id) VALUES(3,'/repo','tasks',?1)",
        [TASK],
    )
    .unwrap();
    hub.execute(
        r#"INSERT INTO tracker_actions(id,task_id,subject,kind,value_json,phase,tracker) VALUES
        ('first',?1,'task_title','field',json_object('field','task_title','value',?2),'retired','linear'),
        ('second',?1,'task_title','field','{"field":"task_title","value":"B"}','queued','linear')"#,
        params![TASK, first_title],
    )
    .unwrap();
    hub
}

fn upgrade(conn: Connection) -> SqliteStore {
    super::apply_sqlite(&build(), &conn, &observers()).unwrap();
    SqliteStore::from_fixture_connection(conn, key)
}

fn reconnect_twice(sender: Connection, hub: Connection, first_title: &str, pending: Option<&str>) {
    let task = TaskId::from_raw(TASK);
    let sender = upgrade(sender);
    let hub = upgrade(hub);
    let scope = sender.plan_scope("/repo").unwrap().unwrap();
    let machine = sender.saved_local_machine().unwrap().id;
    let receipt = || {
        hub.conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT seq FROM plan_received WHERE repository_id=?1 AND sender_machine=?2",
                [REPOSITORY, machine.as_str()],
                |row| row.get::<_, i64>(0),
            )
            .unwrap()
    };
    let actions = || {
        hub.tracker_actions_for(&ActionOwner::Task(task.clone()))
            .unwrap()
    };
    let original = actions();
    assert_eq!(receipt(), 2);
    assert_eq!(original.len(), 2);
    assert_eq!(original[0].id, "first");
    assert_eq!(original[0].phase, ActionPhase::Retired);
    assert_eq!(original[0].value["value"], first_title);
    assert_eq!(original[1].id, "second");
    assert_eq!(original[1].phase, ActionPhase::Queued);
    assert_eq!(original[1].value["value"], "B");

    assert!(sender.plan_carrier("/repo").unwrap().unwrap().may_upload());
    let stage = || {
        sender
            .stage_plan_upload("/repo", &scope, "hub", None, usize::MAX)
            .unwrap()
    };
    let (saved, expected, sequence) = if let Some(title) = pending {
        let (request, _) = stage().unwrap();
        assert_eq!(request.sender_seq, 3);
        assert_eq!(
            request.records[0].fields,
            [PlanField::Title(Some(title.into()))]
        );
        let skipped = hub
            .receive_plan_upload(
                "/repo",
                &request,
                &Default::default(),
                Some(TrackerKind::Linear),
            )
            .unwrap();
        assert!(skipped.is_empty());
        sender
            .acknowledge_plan_upload("/repo", &scope, "hub", 3, &skipped)
            .unwrap();
        let updated = actions();
        assert_eq!(updated.len(), 3);
        assert_eq!(updated[1].phase, ActionPhase::Retired);
        assert_eq!(updated[2].phase, ActionPhase::Queued);
        assert_eq!(updated[2].value["value"], title);
        (updated, title, 3)
    } else {
        (original, "B", 2)
    };
    for _ in 0..2 {
        assert!(stage().is_none());
        exchange(&sender, "/repo", &hub, "/repo");
        assert_eq!(receipt(), sequence);
        assert_eq!(actions(), saved);
        assert_eq!(sender.plan_unsent("/repo", "hub", 0).unwrap().count, 0);
        for db in [&sender, &hub] {
            assert_eq!(db.task(&task).unwrap().unwrap().title, expected);
        }
        let cursor = sender
            .plan_carrier("/repo")
            .unwrap()
            .unwrap()
            .seen_seq
            .unwrap();
        assert!(hub
            .plan_records_since("/repo", &scope, cursor, usize::MAX)
            .unwrap()
            .records
            .is_empty());
    }
}

#[test]
fn frozen_publication_retries_on_its_sequence_then_ships_known_review_facts() {
    for lost_reply in [false, true] {
        let (_dir, conn) = sender_before("work_follows_and_pr_merged_at");
        let pr = |number| json!({"number":number,"url":format!("https://github.com/a/b/pull/{number}"),"phase":"merged"});
        let hub = hub_after_lost_reply(&conn, "A", json!([]));
        if lost_reply {
            hub.execute(
                "UPDATE tasks SET planning_pull_request=?2 WHERE id=?1",
                params![TASK, pr(2).to_string()],
            )
            .unwrap();
        } else {
            hub.execute("DELETE FROM plan_received", []).unwrap();
            conn.execute("INSERT INTO pull_requests(id,task_id,sequence,slug,branch,base_commit,publication_requested_at,github_number,github_url,merge_commit,merged_at,created_at,updated_at)
                VALUES('pr_11111111111111111111111111111111',?1,1,'pr','branch','base',1,1,'https://github.com/a/b/pull/1','merged',123,1,1)",[TASK]).unwrap();
        }
        conn.execute(
            "UPDATE tasks SET planning_pull_request=?2 WHERE id=?1",
            params![TASK, pr(1).to_string()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO work_follow_ups(work_id,follows_work_id,kind,created_at)
            VALUES(?1,'task_33333333333333333333333333333333','follow_up',1),(?1,?2,'revert',2)",
            params![TASK, REPOSITORY],
        )
        .unwrap();
        pair_with_hub(&conn);
        freeze(&conn, "work", TASK, "pull_request", pr(1));
        let sender = upgrade(conn);
        let hub = upgrade(hub);
        let scope = sender.plan_scope("/repo").unwrap().unwrap();
        let (page, _) = sender
            .stage_plan_upload("/repo", &scope, "hub", None, usize::MAX)
            .unwrap()
            .unwrap();
        assert_eq!(page.sender_seq, 2);
        assert!(
            matches!(&page.records[0].fields[..], [PlanField::PullRequest(pr)] if pr.number==1 && pr.merged_at.is_none())
        );
        exchange(&sender, "/repo", &hub, "/repo");
        exchange(&sender, "/repo", &hub, "/repo");
        for store in [&sender, &hub] {
            let conn = store.conn.lock().unwrap();
            let (number,time,links): (u32, Option<i64>, String) = conn.query_row(
                "SELECT json_extract(planning_pull_request,'$.number'),json_extract(planning_pull_request,'$.merged_at'),
                    (SELECT group_concat(kind) FROM work_follow_ups WHERE work_id=?1) FROM tasks WHERE id=?1",
                [TASK],|r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
            assert_eq!(links, "revert");
            assert_eq!(
                (number, time),
                if lost_reply {
                    (2, None)
                } else {
                    (1, Some(123))
                }
            );
        }
    }
}
