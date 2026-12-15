//! The old sender cannot tell a lost reply from an upload the Hub never saw.
use loopflow_model::durable::TaskId;
use loopflow_model::plan::PlanField;
use rusqlite::{params, Connection};
use serde_json::json;

use super::{apply_before_migration, apply_sqlite_preview, apply_sqlite_with_backup};
use crate::planning_sync::TrackerKind;
use crate::sqlite::tracker_actions::{ActionOwner, ActionPhase};
use crate::sqlite::SqliteStore;
use crate::test_fixture::{build, observers};

const V1: &str = "unify_work_tree";
const V2: &str = "personal_root_key_settings_usage_rollups";
const V3: &str = "usage_routing";
const REPOSITORY: &str = "repo_11111111111111111111111111111111";
const TASK: &str = "task_11111111111111111111111111111111";

fn seed(conn: &Connection, cut: &str) {
    let tx = conn.unchecked_transaction().unwrap();
    apply_before_migration(&observers(), &build(), conn, cut);
    tx.commit().unwrap();
    conn.execute(
        "INSERT INTO repository_plans(id,repo,selected) VALUES(?1,'/repo',1)",
        [REPOSITORY],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO tasks(id,repository_id,external_issue_id,issue_identifier,issue_title,created_at,updated_at,planning_state)
         VALUES(?1,?2,'fake-issue','PROOF-1','A',1,1,'unstarted')",
        [TASK, REPOSITORY],
    ).unwrap();
    if cut != V1 {
        conn.execute(
            "INSERT INTO work_links(id,repo_id,work_id,domain,provider,external_kind,external_id,external_identifier,created_at,updated_at)
             VALUES('link_'||?1,?2,?1,'tracker','linear','issue','fake-issue','PROOF-1',1,1)",
            [TASK, REPOSITORY],
        ).unwrap();
    }
}

fn stage(conn: &Connection, cut: &str) {
    let (kind, field) = if cut == V1 {
        ("task", "task_title")
    } else {
        ("work", "title")
    };
    let page = json!({
        "records": [{"kind":kind, "id":TASK, "fields":[{"field":field, "value":"A"}]}],
        "next": null
    });
    conn.execute(
        "INSERT INTO plan_unsent(repo,owner_table,owner_id,field) VALUES('/repo','tasks',?1,?2)",
        [TASK, field],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO plan_outgoing(repository_id,hub_id,seq,page) VALUES(?1,'hub',2,?2)",
        params![REPOSITORY, page.to_string()],
    )
    .unwrap();
    conn.execute_batch(
        "INSERT INTO plan_carriers(repo,carrier,peer,seen_seq,bootstrapped)
         VALUES('/repo','hub','hub',1,1)",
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

fn snapshot(conn: &Connection) -> Vec<Vec<Vec<rusqlite::types::Value>>> {
    [
        "schema_migrations",
        "tasks",
        "plan_changes",
        "plan_carriers",
        "plan_unsent",
        "plan_outgoing",
        "plan_received",
        "tracker_actions",
        "work_settings",
    ]
    .into_iter()
    .filter(|table| conn.table_exists(None, *table).unwrap())
    .map(|table| {
        let mut query = conn.prepare(&format!("SELECT * FROM {table}")).unwrap();
        let columns = query.column_count();
        query
            .query_map([], |row| {
                (0..columns).map(|column| row.get(column)).collect()
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    })
    .collect()
}

fn assert_refused(conn: &Connection) -> String {
    let before = snapshot(conn);
    let copy = copy_store(conn);
    let error = apply_sqlite_preview(&build(), &copy, &observers())
        .unwrap_err()
        .to_string();
    assert_eq!(snapshot(&copy), before);
    let actual = apply_sqlite_with_backup(
        &build(),
        conn,
        std::path::Path::new(conn.path().unwrap()),
        &observers(),
    )
    .unwrap_err();
    assert_eq!(actual.to_string(), error);
    assert_eq!(snapshot(conn), before);
    assert!(
        error.contains(&format!("repository {REPOSITORY}, hub hub, sequence 2")),
        "{error}"
    );
    error
}

#[test]
fn lost_reply_blocks_preview_and_promotion_even_after_a_clean_preview() {
    for cut in [V1, V2] {
        let dir = tempfile::tempdir().unwrap();
        let conn = Connection::open(dir.path().join("sender.db")).unwrap();
        seed(&conn, cut);
        apply_sqlite_preview(&build(), &copy_store(&conn), &observers()).unwrap();
        let hub = hub_after_lost_reply(&conn);
        stage(&conn, cut);
        let message = assert_refused(&conn);
        assert!(
            message.contains("lf task sync")
                && message.contains("lf work sync")
                && message.contains("nothing unsent"),
            "{message}"
        );

        // Also exercise the state after an old acknowledgement left a newer
        // or refused field behind. Both cases still owe the Hub one edit.
        check_pending_title(copy_store(&conn), copy_store(&hub), cut);

        // The old build acknowledged A. B is still waiting in the Hub changefeed.
        conn.execute_batch("UPDATE plan_outgoing SET page=NULL; DELETE FROM plan_unsent;")
            .unwrap();
        reconnect_twice(conn, hub, None);
    }
}

#[test]
fn newer_settings_and_unreadable_disconnected_upload_survive_refusal() {
    let dir = tempfile::tempdir().unwrap();
    let conn = Connection::open(dir.path().join("sender.db")).unwrap();
    seed(&conn, V2);
    conn.execute_batch(
        "INSERT INTO plan_outgoing(repository_id,hub_id,seq,page)
         VALUES('repo_22222222222222222222222222222222','previous-hub',17,'private broken payload')",
    ).unwrap();
    conn.execute(
        r#"INSERT INTO plan_received(repository_id,sender_machine,seq,not_taken) VALUES(?1,'other',7,
           '[{"kind":"work","id":"repo_11111111111111111111111111111111","reason":"conflict"}]')"#,
        [REPOSITORY],
    ).unwrap();
    let page = json!({"records":[{"kind":"work","id":REPOSITORY,"fields":[
        {"field":"settings","value":{"yolo":true,"skills":{"implement":{"agent":"codex"}}}}
    ]}],"next":null});
    conn.execute(
        "INSERT INTO plan_outgoing(repository_id,hub_id,seq,page) VALUES(?1,'hub',2,?2)",
        params![REPOSITORY, page.to_string()],
    )
    .unwrap();
    conn.execute(
        r#"INSERT INTO work_settings(work_id,key,value_json,updated_at)
        VALUES(?1,'skills','{"implement":{"agent":"pi","chrome":true}}',5)"#,
        [REPOSITORY],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO plan_unsent(repo,owner_table,owner_id,field) VALUES('/repo','tasks',?1,'settings')",
        [REPOSITORY],
    ).unwrap();
    let error = assert_refused(&conn);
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
    let dir = tempfile::tempdir().unwrap();
    let conn = Connection::open(dir.path().join("sender.db")).unwrap();
    seed(&conn, V1);
    stage(&conn, V1);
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
    assert_refused(&conn);
}

#[test]
fn compatible_upgrade_keeps_the_frozen_sequence_and_value() {
    let conn = Connection::open_in_memory().unwrap();
    seed(&conn, V3);
    stage(&conn, V3);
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

// Snapshot after the Hub applied sequence 2, lost the reply and saved B.
fn hub_after_lost_reply(sender: &Connection) -> Connection {
    let hub = copy_store(sender);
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
    let machine: String = sender
        .query_row("SELECT id FROM machines WHERE is_local=1", [], |r| r.get(0))
        .unwrap();
    hub.execute(
        "INSERT INTO plan_received(repository_id,sender_machine,seq,not_taken) VALUES(?1,?2,2,'[]')",
        [REPOSITORY, &machine],
    ).unwrap();
    hub.execute(
        r#"INSERT INTO tracker_actions(id,task_id,subject,kind,value_json,phase,tracker) VALUES
        ('first',?1,'task_title','field','{"field":"task_title","value":"A"}','retired','linear'),
        ('second',?1,'task_title','field','{"field":"task_title","value":"B"}','queued','linear')"#,
        [TASK],
    )
    .unwrap();
    hub
}

fn upgrade(conn: Connection) -> SqliteStore {
    super::apply_sqlite(&build(), &conn, &observers()).unwrap();
    SqliteStore::from_fixture_connection(conn, crate::test_fixture::key)
}

fn reconnect_twice(sender: Connection, hub: Connection, pending: Option<&str>) {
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
    assert_eq!(
        original[0].value["value"],
        if pending == Some("A") { "earlier" } else { "A" }
    );
    assert_eq!(original[1].id, "second");
    assert_eq!(original[1].phase, ActionPhase::Queued);
    assert_eq!(original[1].value["value"], "B");

    assert!(sender.plan_carrier("/repo").unwrap().unwrap().may_upload());
    let stage = || {
        sender
            .stage_plan_upload("/repo", &scope, "hub", None, usize::MAX)
            .unwrap()
    };
    if let Some(title) = pending {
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
    }
    let saved = actions();
    let expected = pending.unwrap_or("B");
    for _ in 0..2 {
        assert!(stage().is_none());
        crate::test_fixture::exchange(&sender, "/repo", &hub, "/repo");
        assert_eq!(receipt(), if pending.is_some() { 3 } else { 2 });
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

fn check_pending_title(sender: Connection, hub: Connection, cut: &str) {
    sender
        .execute_batch("UPDATE plan_outgoing SET page=NULL")
        .unwrap();
    if cut == V1 {
        sender
            .execute("UPDATE tasks SET issue_title='C' WHERE id=?1", [TASK])
            .unwrap();
        reconnect_twice(sender, hub, Some("C"));
    } else {
        // Sequence 2 refused A. Only an earlier title and B reached the tracker queue.
        hub.execute_batch(
            "UPDATE tracker_actions SET value_json=json_set(value_json,'$.value','earlier')
             WHERE id='first'",
        )
        .unwrap();
        hub.execute(
            "UPDATE plan_received SET not_taken=json_array(
                json_object('kind','work','id',?1,'reason','conflict'))",
            [TASK],
        )
        .unwrap();
        reconnect_twice(sender, hub, Some("A"));
    }
}
