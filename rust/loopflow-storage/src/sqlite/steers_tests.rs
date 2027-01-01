use crate::test_fixture::{
    capture_as_graph_step, native_steer as native_fixture, steer as fixture,
};
use rusqlite::{params, OptionalExtension};

use super::{save_in, SqliteStore};
use crate::execution::TaskState;
use crate::steer::{
    NativeBoundary, Steer, SteerAdapter, SteerDeliveryMode, SteerMessage, SteerRetraction,
};
use crate::StoreError;
use loopflow_model::durable::Author;
use loopflow_model::id::LfProcessId;

/// Claim the conversation's next unread steers and stamp them as printed.
fn read(store: &SqliteStore, adapter: &SteerAdapter, thread: &str) -> Vec<Steer> {
    let (steers, _) = store.claim_session_steers(adapter, thread).unwrap();
    let ids: Vec<_> = steers.iter().map(|steer| steer.id.clone()).collect();
    store
        .deliver_session_steers(&adapter.session, &ids)
        .unwrap();
    steers
}

const TASK: &str = "task_00000000000040008000000000000001";
const CLEAR: NativeBoundary<'static> = NativeBoundary::Select { source: "clear" };

#[test]
fn work_replies_follow_ownership_and_keep_only_current_replies() {
    let (home, store, _) = fixture();
    crate::test_fixture::start_steer_session(&store, "parent");
    let conn = store.conn.lock().unwrap();
    let task_id = super::WorkId::new();
    let wave = super::WorkId::new();
    conn.execute_batch(&format!(
        "INSERT INTO repository_plans(id,repo,selected) VALUES('repo_00000000000040008000000000000001','/repo',1);
         INSERT INTO waves(id,name,repo,created_at) VALUES('{wave}','Review','/repo',1);
         INSERT INTO projects(id,wave_id,created_at) VALUES('project','{wave}',1);
         INSERT INTO tasks(id,repository_id,project_id,issue_identifier,created_at)
         VALUES('{task_id}','repo_00000000000040008000000000000001','project','T-1',1);
         UPDATE agent_sessions SET wave_id='{wave}', task_id=CASE WHEN id='session' THEN '{task_id}' END;"
    )).unwrap();
    let save = |owner, source: &str, text: &str| {
        save_in(
            &conn,
            owner,
            source,
            text,
            &Author::Named("Author".into()),
            SteerMessage::unkeyed(text, SteerDeliveryMode::Immediate),
        )
        .unwrap()
    };
    let task = ("task", task_id.as_str());
    save(task, "comment", "before edit");
    save(("session", "session"), "chat", "task chat");
    save(("wave", wave.as_str()), "direct", "wave reply");
    save(("session", "parent"), "parent", "wave chat");
    save(task, "comment", "after edit");
    save(task, "withdrawn", "retracted");
    conn.execute(
        "UPDATE steers SET retracted_at=1 WHERE source='withdrawn'",
        [],
    )
    .unwrap();
    for source in [
        "update:",
        "notice:",
        "breakpoint:",
        "task-definition:",
        "ownership:",
        "checkpoint:",
        "ci-fix:",
    ] {
        save(task, source, "generated");
    }
    let comment = |id: &str, body: &str, kind: &str, millis: u32| {
        conn.execute(
            "INSERT INTO task_comments(id,task_id,body,author,created_at)
             VALUES(?1,?2,?3,json_object('kind',?4),?5)",
            params![
                id,
                task_id,
                body,
                kind,
                format!("2020-01-01T00:00:00.{millis}Z")
            ],
        )
        .unwrap();
    };
    let before = "first\n<!-- loopflow-breakpoint:a -->";
    let after = "last\n<!-- loopflow-breakpoint:b -->";
    comment("b", after, "session", 300);
    comment("a", before, "person", 100);
    comment("middle", "middle", "person", 200);
    save(task, "comment:middle", "middle");
    comment("bot", after, "integration", 400);
    comment(
        "progress",
        &format!("{after}\n<!-- loopflow-progress:x -->"),
        "session",
        500,
    );
    comment("quoted", before, "person", 600);
    save(task, "comment:quoted", before);
    conn.execute(
        "UPDATE steers SET retracted_at=1 WHERE source='comment:quoted'",
        [],
    )
    .unwrap();
    let db = home.path().join("store.db");
    assert_eq!(
        super::read_work_replies_at(&db, &task_id).unwrap(),
        [before, "middle", after, "task chat", "after edit"]
    );
    assert_eq!(
        super::read_work_replies_at(&db, &wave).unwrap(),
        ["wave reply", "wave chat"]
    );
}

/// The retention of a held terminal after `setup` changes its store.
fn retention_after(
    setup: impl FnOnce(&rusqlite::Connection, &loopflow_model::id::TerminalId),
) -> Option<crate::sqlite::sessions::TerminalRetention> {
    let (_home, store, _adapter, terminal) = native_fixture();
    {
        let conn = store.conn.lock().unwrap();
        setup(&conn, &terminal);
    }
    store.terminal_retention(&terminal).unwrap()
}

/// An idle terminal holds nothing; a Graph in it, a captured Graph step,
/// a headless run or a finished Session each name what holds it.
#[test]
fn terminal_retention_names_the_graph_run_or_absence_that_holds_an_idle_terminal() {
    use crate::sqlite::sessions::TerminalRetention::{HeadlessRun, NoOpenSession, RunningGraph};
    assert_eq!(retention_after(|_, _| {}), None);
    assert_eq!(
        retention_after(|conn, terminal| {
            conn.execute(
                "INSERT INTO run_attempts(lf_process_id,graph,compiled,held_terminal_id,started_at)
                 VALUES(?1,'fixture','{}',?2,1)",
                params![LfProcessId::new(), terminal],
            )
            .unwrap();
        }),
        Some(RunningGraph)
    );
    // The Session's current capture comes from a step of a Graph it doesn't own.
    assert_eq!(
        retention_after(|conn, _| capture_as_graph_step(conn, "session")),
        Some(RunningGraph)
    );
    let run = retention_after(|conn, _| {
        conn.execute("UPDATE agent_sessions SET interactive=0", [])
            .unwrap();
    });
    assert_eq!(run, Some(HeadlessRun));
    let completed = retention_after(|conn, _| {
        conn.execute("UPDATE agent_sessions SET completed_at=1", [])
            .unwrap();
    });
    assert_eq!(completed, Some(NoOpenSession));
}

/// Interactive Codex: lf spawned its app-server, so the AgentProcess is not a
/// native terminal, but a person's client takes the turns and only its hooks
/// see them end. A headless run reports through lf's own stream instead.
#[test]
fn a_conversation_on_an_app_server_records_its_turns_from_hooks() {
    let (_home, store, adapter) = fixture();
    let interactive = |value: bool| {
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE agent_sessions SET interactive=?1 WHERE id='session'",
                [value],
            )
            .unwrap();
    };
    interactive(false);
    let yielded = |store: &SqliteStore| -> Option<bool> {
        store
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT yielded FROM session_activity WHERE session_id='session'",
                [],
                |row| row.get(0),
            )
            .optional()
            .unwrap()
    };
    store
        .record_native_turn(&adapter, "native", true, Some(0))
        .unwrap();
    assert_eq!(yielded(&store), None, "headless: lf's stream reports");
    interactive(true);
    let attempts = |store: &SqliteStore| -> (u32, Option<i64>) {
        store
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT starts_since_turn,last_started_at FROM agent_sessions WHERE id='session'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
    };
    store
        .conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE agent_sessions SET starts_since_turn=3,last_started_at=7 WHERE id='session'",
            [],
        )
        .unwrap();
    store
        .record_native_turn(&adapter, "native", false, None)
        .unwrap();
    assert_eq!(yielded(&store), Some(false));
    assert_eq!(
        attempts(&store),
        (3, Some(7)),
        "a started turn has not finished"
    );
    store
        .record_native_turn(&adapter, "native", true, Some(0))
        .unwrap();
    assert_eq!(
        yielded(&store),
        Some(true),
        "idle, so the server can wake it"
    );
    assert_eq!(
        attempts(&store),
        (0, None),
        "a finished turn resets recovery; its next death starts at once"
    );

    store
        .record_wake_failure(&adapter, "the holder timed out")
        .unwrap();
    let failure = || store.session_steer_waiter("session").unwrap().start_failure;
    store
        .record_native_turn(&adapter, "native", false, None)
        .unwrap();
    assert_eq!(failure().as_deref(), Some("the holder timed out"));
    store
        .record_native_turn(&adapter, "native", true, Some(0))
        .unwrap();
    assert_eq!(failure(), None);
}

#[test]
fn saving_a_steer_wakes_tool_hooks() {
    let (home, store, _) = fixture();
    let marker = crate::steer_markers::session_marker(home.path(), "session");
    assert!(!marker.exists());
    store
        .save_session_steer(
            "session",
            "Named author",
            "Change direction",
            SteerDeliveryMode::Immediate,
        )
        .unwrap();
    assert!(marker.exists(), "a saved steer must reach gated tool hooks");
    assert!(
        !crate::steer_markers::latest_marker(home.path()).exists(),
        "one Session's steer starts lf in no other conversation"
    );
}

#[test]
fn a_read_steer_is_not_replayed() {
    let (_home, store, adapter) = fixture();
    let steer = store
        .save_session_steer(
            "session",
            "Named author",
            "Change direction",
            SteerDeliveryMode::Immediate,
        )
        .unwrap();
    assert_eq!(
        read(&store, &adapter, "native"),
        std::slice::from_ref(&steer)
    );
    let page = store.session_steers("session", 0, 32).unwrap();
    assert!(page.items[0].delivered_at.is_some());
    assert_eq!(page.pending, 0);
    assert!(read(&store, &adapter, "native").is_empty());
}

/// A hook fires mid-turn: an after-turn steer waits for the turn to end and
/// reaches the conversation through its idle wake.
#[test]
fn an_after_turn_steer_waits_for_the_turn_to_end() {
    let (_home, store, adapter) = fixture();
    store
        .record_native_turn(&adapter, "native", false, None)
        .unwrap();
    let held = store
        .save_session_steer(
            "session",
            "Author",
            "After this turn",
            SteerDeliveryMode::AfterTurn,
        )
        .unwrap();
    let now = store
        .save_session_steer(
            "session",
            "Author",
            "Right now",
            SteerDeliveryMode::Immediate,
        )
        .unwrap();
    assert_eq!(read(&store, &adapter, "native"), [now]);
    let (woken, _, _) = store
        .claim_wake_steers(&adapter, Some("native"), true)
        .unwrap();
    assert!(woken.is_empty(), "the turn is still running");
    store
        .record_native_turn(&adapter, "native", true, Some(0))
        .unwrap();
    let (woken, remaining, _) = store
        .claim_wake_steers(&adapter, Some("native"), true)
        .unwrap();
    assert_eq!((woken, remaining), (vec![held], 0));
}

/// Retraction withdraws a steer nobody claimed; once a Session has claimed
/// it, the steer stands, and the store refuses to claim a withdrawn one.
#[test]
fn a_steer_retracts_only_before_any_session_claims_it() {
    let (_home, store, adapter) = fixture();
    let withdrawn = store
        .save_session_steer(
            "session",
            "Author",
            "Never mind",
            SteerDeliveryMode::Immediate,
        )
        .unwrap();
    let kept = store
        .save_session_steer(
            "session",
            "Author",
            "Keep this",
            SteerDeliveryMode::Immediate,
        )
        .unwrap();
    let Some(SteerRetraction::Retracted { at }) = store.retract_steer(&withdrawn.id).unwrap()
    else {
        panic!("an unclaimed steer retracts");
    };
    assert_eq!(
        store.retract_steer(&withdrawn.id).unwrap(),
        Some(SteerRetraction::AlreadyRetracted { at })
    );
    assert_eq!(
        read(&store, &adapter, "native").as_slice(),
        std::slice::from_ref(&kept)
    );
    assert_eq!(
        store.retract_steer(&kept.id).unwrap(),
        Some(SteerRetraction::Claimed)
    );
    let page = store.session_steers("session", 0, 32).unwrap();
    assert_eq!((page.items.len(), page.pending), (1, 0));
    assert_eq!(
        store
            .retract_steer(&loopflow_model::id::SteerId::new())
            .unwrap(),
        None
    );
    let claim = store.conn.lock().unwrap().execute(
        "INSERT INTO steer_delivered(session_id,steer_id,claimed_at) VALUES('session',?1,1)",
        [&withdrawn.id],
    );
    assert!(claim.is_err(), "a retracted steer is never claimed");
}

/// A foreground turn takes its own steer with every earlier unread one, and
/// its hooks find nothing left to print.
#[test]
fn a_turn_takes_its_steer_with_the_unread_ones_before_it() {
    let (_home, store, adapter) = fixture();
    let earlier = store
        .save_session_steer("session", "Author", "First", SteerDeliveryMode::Immediate)
        .unwrap();
    let taken = store
        .take_session_steers("session", "Graph", "Second")
        .unwrap();
    assert_eq!(taken[0], earlier);
    assert_eq!(
        taken
            .iter()
            .map(|steer| steer.text.as_str())
            .collect::<Vec<_>>(),
        ["First", "Second"]
    );
    let page = store.session_steers("session", 0, 32).unwrap();
    assert_eq!(page.pending, 0);
    assert!(page.items.iter().all(|row| row.delivered_at.is_some()));
    assert!(read(&store, &adapter, "native").is_empty());
}

/// A hook that claims and never prints: the claim hides the steer from a hook
/// beside it, then lapses, and the steer is claimed again.
#[test]
fn an_unprinted_claim_hides_the_steer_then_lapses() {
    let (_home, store, adapter) = fixture();
    let steer = store
        .save_session_steer(
            "session",
            "Author",
            "Direction",
            SteerDeliveryMode::Immediate,
        )
        .unwrap();
    let (claimed, remaining) = store.claim_session_steers(&adapter, "native").unwrap();
    assert_eq!(
        (claimed.as_slice(), remaining),
        ([steer.clone()].as_slice(), 0)
    );
    assert!(store
        .claim_session_steers(&adapter, "native")
        .unwrap()
        .0
        .is_empty());
    let page = store.session_steers("session", 0, 32).unwrap();
    assert_eq!((page.pending, page.items[0].delivered_at), (1, None));
    assert!(store.session_steer_waiter("session").unwrap().claimed);
    store
        .conn
        .lock()
        .unwrap()
        .execute("UPDATE steer_delivered SET claimed_at=claimed_at-60", [])
        .unwrap();
    assert_eq!(store.session_steers("session", 0, 32).unwrap().pending, 1);
    assert!(!store.session_steer_waiter("session").unwrap().claimed);
    assert_eq!(
        read(&store, &adapter, "native"),
        std::slice::from_ref(&steer)
    );
}

#[test]
fn claims_take_bounded_pages_oldest_first() {
    let (_home, store, adapter) = fixture();
    for n in 0..20 {
        store
            .save_session_steer(
                "session",
                "Author",
                &format!("Direction {n}"),
                SteerDeliveryMode::Immediate,
            )
            .unwrap();
    }
    let (first, remaining) = store.claim_session_steers(&adapter, "native").unwrap();
    assert_eq!((first.len(), remaining), (8, 12));
    let (second, remaining) = store.claim_session_steers(&adapter, "native").unwrap();
    assert_eq!((second.len(), remaining), (8, 4));
    assert!(second[0].sequence > first[7].sequence);
    let page = store.session_steers("session", 0, 3).unwrap();
    assert_eq!(page.items.len(), 3);
    let next = store
        .session_steers("session", page.next_after.unwrap(), 3)
        .unwrap();
    assert!(next.items[0].steer.sequence > page.items[2].steer.sequence);
}

#[test]
fn source_revisions_supersede_unread_ones_and_keep_complete_sources() {
    let (_home, store, adapter) = fixture();
    let publish = |revision: &str, body: &str| {
        save_in(
            &store.conn.lock().unwrap(),
            ("session", "session"),
            "comment:immutable-id",
            revision,
            &Author::Named("Author".into()),
            SteerMessage::unkeyed(body, SteerDeliveryMode::Immediate),
        )
        .unwrap()
    };
    let old = publish("local", "Original");
    assert_eq!(old, publish("local", "Original"));
    let edited = publish("edited", "Correction");
    let page = store.session_steers("session", 0, 32).unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].steer, edited);
    assert_eq!(
        read(&store, &adapter, "native"),
        std::slice::from_ref(&edited)
    );
    // A correction to a steer already read is a new steer to read.
    let latest = publish("latest", &"界".repeat(20_000));
    let page = store.session_steers("session", 0, 32).unwrap();
    assert_eq!(page.items.len(), 2);
    assert!(page.items[0].delivered_at.is_some());
    assert_eq!(
        (page.items[1].steer.id.clone(), page.pending),
        (latest.id.clone(), 1)
    );
    assert_eq!(
        store
            .session_steer_source("session", &latest.id)
            .unwrap()
            .text,
        latest.text
    );
}

#[test]
fn scopes_graph_downward_and_each_session_reads_for_itself() {
    let (_home, store, adapter) = fixture();
    for name in ["peer", "sibling", "parent", "taskless"] {
        store.test_session(name, &crate::session_record::new_artifact_key());
    }
    use loopflow_model::id::WorkId;
    use loopflow_model::plan::PlanField;

    const REPOSITORY: &str = "repo_00000000000040008000000000000001";
    store
        .conn
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO repository_plans(id,repo,selected) VALUES(?1,'/repo',1)",
            [REPOSITORY],
        )
        .unwrap();
    let root = WorkId::new();
    let middle = WorkId::new();
    let child = WorkId::new();
    for (id, parent, name) in [
        (&root, WorkId::parse(REPOSITORY).unwrap(), Some("root")),
        (&middle, root.clone(), None),
        (&child, middle.clone(), Some("child")),
    ] {
        store
            .save_work(
                id,
                &[
                    PlanField::Parent(Some(parent)),
                    PlanField::ShortName(name.map(str::to_owned)),
                    PlanField::Title(Some(name.unwrap_or("Deliver the changes").into())),
                ],
                None,
            )
            .unwrap();
    }
    {
        let conn = store.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO tasks(repository_id,id,parent_task_id,issue_identifier,created_at)
             VALUES(?1,'task',?2,'T-1',1),(?1,'sibling-task',?2,'T-2',1)",
            params![REPOSITORY, child],
        )
        .unwrap();
        conn.execute_batch(
            "INSERT INTO workspaces(work_id,path,repo_id) VALUES('task','/task',(SELECT repository_id FROM tasks WHERE id='task')),('sibling-task','/sibling',(SELECT repository_id FROM tasks WHERE id='sibling-task'));
             UPDATE agent_sessions SET repo='/repo',cwd='/';
             UPDATE agent_sessions SET task_id=CASE id WHEN 'sibling' THEN 'sibling-task' ELSE 'task' END
             WHERE id IN ('session','peer','sibling');",
        ).unwrap();
        conn.execute(
            "UPDATE agent_sessions SET wave_id=?1 WHERE id='parent'",
            [&root],
        )
        .unwrap();
        save_in(
            &conn,
            ("repository", "/repo"),
            "repo",
            "1",
            &Author::Named("Author".into()),
            SteerMessage::unkeyed("Repository direction", SteerDeliveryMode::Immediate),
        )
        .unwrap();
        save_in(
            &conn,
            ("wave", root.as_str()),
            "wave",
            "1",
            &Author::Named("Author".into()),
            SteerMessage::unkeyed("Parent direction", SteerDeliveryMode::Immediate),
        )
        .unwrap();
        save_in(
            &conn,
            ("task", "task"),
            "task",
            "1",
            &Author::Named("Author".into()),
            SteerMessage::unkeyed("Task direction", SteerDeliveryMode::Immediate),
        )
        .unwrap();
    }
    store
        .save_session_steer(
            "session",
            "Author",
            "Direct direction",
            SteerDeliveryMode::Immediate,
        )
        .unwrap();
    for (session, count) in [
        ("session", 4),
        ("peer", 3),
        ("sibling", 2),
        ("parent", 2),
        ("taskless", 1),
    ] {
        assert_eq!(store.session_steers(session, 0, 32).unwrap().pending, count);
    }
    assert_eq!(read(&store, &adapter, "native").len(), 4);
    // Its directory changing later moves no Session to another Task.
    store
        .conn
        .lock()
        .unwrap()
        .execute_batch("UPDATE agent_sessions SET cwd='/sibling' WHERE id='peer'")
        .unwrap();
    assert_eq!(store.session_steers("peer", 0, 32).unwrap().pending, 3);
    assert_eq!(store.session_steers("session", 0, 32).unwrap().pending, 0);
    store
        .conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE tasks SET parent_task_id=?1 WHERE id='sibling-task'",
            [REPOSITORY],
        )
        .unwrap();
    assert_eq!(store.session_steers("sibling", 0, 32).unwrap().pending, 1);
}

#[test]
fn a_session_anywhere_inside_a_task_checkout_gets_its_steers() {
    let (home, store, _adapter) = fixture();
    let work = home.path().join("work");
    for dir in ["task/.git", "task/rust/src", "task-other/.git"] {
        std::fs::create_dir_all(work.join(dir)).unwrap();
    }
    for checkout in ["task", "task-other"] {
        std::fs::write(
            work.join(checkout).join(".git/HEAD"),
            "ref: refs/heads/main\n",
        )
        .unwrap();
    }
    store
        .conn
        .lock()
        .unwrap()
        .execute_batch(&format!(
            "INSERT INTO repository_plans(id,repo,selected) VALUES('repo_00000000000040008000000000000001','/repo',1);
            INSERT INTO tasks(repository_id,id,issue_identifier,created_at)
            VALUES('repo_00000000000040008000000000000001','{TASK}','T-1',1);
            INSERT INTO workspaces(work_id,path,repo_id) VALUES('{TASK}','{}',(SELECT repository_id FROM tasks WHERE id='{TASK}'));",
            work.join("task").display()
        ))
        .unwrap();
    save_in(
        &store.conn.lock().unwrap(),
        ("task", TASK),
        "task",
        "1",
        &Author::Named("Author".into()),
        SteerMessage::unkeyed("Task direction", SteerDeliveryMode::Immediate),
    )
    .unwrap();
    // A Session that names no Task opens in the checkout holding its directory.
    let pending = |cwd: &str| {
        let mut session = crate::test_fixture::unpublished_conversation(None, None, 1);
        session.cwd = work.join(cwd);
        let session = store.create_session_prepared(session, None).unwrap();
        store
            .session_steers(session.id.as_str(), 0, 32)
            .unwrap()
            .pending
    };
    assert_eq!(pending("task/rust/src/"), 1);
    assert_eq!(pending("task"), 1);
    assert_eq!(pending("task-other"), 0);
    assert_eq!(pending(""), 0);
}

#[test]
fn a_new_task_session_skips_steers_an_earlier_session_read() {
    let (_home, store, adapter) = fixture();
    let save = |source: &str, text: &str| {
        let conn = store.conn.lock().unwrap();
        save_in(
            &conn,
            ("task", "task"),
            source,
            "1",
            &Author::Named("Author".into()),
            SteerMessage::unkeyed(text, SteerDeliveryMode::Immediate),
        )
        .unwrap();
    };
    store
        .conn
        .lock()
        .unwrap()
        .execute_batch(
            "INSERT INTO repository_plans(id,repo,selected) VALUES('repo_00000000000040008000000000000001','/repo',1);
            INSERT INTO tasks(repository_id,id,issue_identifier,created_at)
            VALUES('repo_00000000000040008000000000000001','task','T-1',1);
            INSERT INTO workspaces(work_id,path,repo_id) VALUES('task','/task',(SELECT repository_id FROM tasks WHERE id='task'));
            UPDATE agent_sessions SET task_id='task';",
        )
        .unwrap();
    save("read", "Already read");
    assert_eq!(read(&store, &adapter, "native").len(), 1);
    // Pending for no Session when the next one starts.
    save("unread", "Never read");
    store.test_session("next", &crate::session_record::new_artifact_key());
    store
        .conn
        .lock()
        .unwrap()
        .execute_batch(
            "UPDATE steers SET created_at=unixepoch()-10;
            UPDATE agent_sessions SET task_id='task',created_at=unixepoch()-5 WHERE id='next';",
        )
        .unwrap();
    let texts = |page: crate::steer::SessionSteerPage| {
        page.items
            .into_iter()
            .map(|item| item.steer.text)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        texts(store.session_steers("next", 0, 32).unwrap()),
        ["Never read"]
    );
    save("later", "Saved after it started");
    let page = store.session_steers("next", 0, 32).unwrap();
    assert_eq!(page.pending, 2);
    assert_eq!(texts(page), ["Never read", "Saved after it started"]);
}

#[test]
fn migration_preserves_task_steers_interrupts_and_planning_receipts() {
    use crate::migration_runner::{apply_before_migration, migration_section_sql};
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    apply_before_migration(
        &crate::test_fixture::observers(),
        &crate::test_fixture::build(),
        &conn,
        "session_steers",
    );
    conn.execute_batch(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/migrations/session_steers_released.sql"
    )))
    .unwrap();
    conn.execute_batch(&migration_section_sql("session_steers"))
        .unwrap();
    let body: String = conn
        .query_row(
            "SELECT p.text FROM task_events e JOIN steers p
        ON p.id=json_extract(e.kind_json,'$.steer_id') WHERE e.id=11",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(body, "Historical 界 direction");
    let receipt: String = conn
        .query_row(
            "SELECT comment_id FROM task_linear_ingested_comments",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(receipt, "comment@revision");
    let interruption: String = conn
        .query_row("SELECT kind_json FROM task_events WHERE id=12", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(interruption, r#"{"kind":"interrupt"}"#);
}

fn selections(store: &SqliteStore) -> Vec<(Option<String>, String, String)> {
    store
        .conn
        .lock()
        .unwrap()
        .prepare(
            "SELECT json_extract(payload,'$.transition.from_provider_session'),json_extract(payload,'$.transition.to_provider_session'),
             json_extract(payload,'$.source') FROM history.session_history
             WHERE json_extract(payload,'$.type')='provider_transition' ORDER BY seq",
        )
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

#[test]
fn a_cleared_conversation_becomes_the_selection_and_receives_steers() {
    let (_home, store, adapter) = fixture();
    store
        .save_session_steer(
            "session",
            "Named author",
            "After clear",
            SteerDeliveryMode::Immediate,
        )
        .unwrap();
    store
        .with_provider_context(&adapter, "cleared", CLEAR, || Ok(()))
        .unwrap();
    assert_eq!(
        store.session_thread("session").unwrap().unwrap().as_str(),
        "cleared"
    );
    assert_eq!(
        selections(&store).last().unwrap(),
        &(Some("native".into()), "cleared".into(), "clear".into())
    );
    assert_eq!(read(&store, &adapter, "cleared").len(), 1);
    assert!(store.session_steers("session", 0, 32).unwrap().items[0]
        .delivered_at
        .is_some());
}

#[test]
fn a_cleared_conversation_replaces_saved_history_on_its_first_turn() {
    let (_home, store, adapter) = fixture();
    let session = store.session("session").unwrap().unwrap();
    let input = session.artifact_key.clone().unwrap();
    let account = crate::ProviderAccountId::parse("work").unwrap();
    store
        .retain_session_observation(
            &session,
            &crate::session_record::provider_session_observation(
                &session,
                &input,
                &"native".into(),
                Some(account.clone()),
            ),
        )
        .unwrap();
    store
        .with_provider_context(&adapter, "cleared", CLEAR, || Ok(()))
        .unwrap();
    assert_eq!(
        store
            .input_provider_session(&input)
            .unwrap()
            .unwrap()
            .agent_session
            .as_str(),
        "native"
    );
    store
        .with_provider_context(&adapter, "cleared", NativeBoundary::SavedTurn, || Ok(()))
        .unwrap();
    let resumed = store.input_provider_session(&input).unwrap().unwrap();
    assert_eq!(resumed.agent_session.as_str(), "cleared");
    assert_eq!(resumed.account_id, Some(account));
}

#[test]
fn turns_follow_conversation_changes_without_a_provider_start() {
    let (_home, store, adapter) = fixture();
    let input = store
        .session("session")
        .unwrap()
        .unwrap()
        .artifact_key
        .unwrap();
    for (boundary, from, to) in [
        (NativeBoundary::Turn, "native", "compacted"),
        (NativeBoundary::SavedTurn, "compacted", "resumed"),
    ] {
        store
            .with_provider_context(&adapter, to, boundary, || Ok(()))
            .unwrap();
        assert_eq!(
            store.session_thread("session").unwrap().unwrap().as_str(),
            to
        );
        assert_eq!(
            selections(&store).last().unwrap(),
            &(Some(from.into()), to.into(), "observed".into())
        );
        let saved = store.input_provider_session(&input).unwrap();
        assert_eq!(
            saved.as_ref().map(|s| s.agent_session.as_str()),
            (boundary == NativeBoundary::SavedTurn).then_some(to)
        );
    }
}

#[test]
fn startup_selects_a_live_thread_but_only_a_turn_saves_it() {
    let (_home, store, adapter) = fixture();
    let session = store.session("session").unwrap().unwrap();
    let input = session.artifact_key.unwrap();
    assert!(store.input_provider_session(&input).unwrap().is_none());
    store
        .with_provider_context(
            &adapter,
            "reported",
            NativeBoundary::Select { source: "startup" },
            || Ok(()),
        )
        .unwrap();
    assert!(store.input_provider_session(&input).unwrap().is_none());
    store
        .with_provider_context(&adapter, "reported", NativeBoundary::SavedTurn, || Ok(()))
        .unwrap();
    let resumed = store.input_provider_session(&input).unwrap().unwrap();
    assert_eq!(resumed.agent_session.as_str(), "reported");
}

#[test]
fn activation_never_moves_an_existing_selection() {
    let (_home, store, adapter) = fixture();
    let subagent = store.with_provider_context(
        &adapter,
        "subagent",
        NativeBoundary::Activate {
            source: "OpenCodeMessagesTransform",
        },
        || Ok(()),
    );
    assert!(matches!(subagent, Err(StoreError::InvalidAuthority(_))));
    assert_eq!(
        store.session_thread("session").unwrap().unwrap().as_str(),
        "native"
    );
}

#[test]
fn dropping_the_adapter_thread_keeps_capabilities() {
    use crate::migration_runner::{apply_before_migration, migration_section_sql};
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    apply_before_migration(
        &crate::test_fixture::observers(),
        &crate::test_fixture::build(),
        &conn,
        "drop_steer_adapter_thread",
    );
    conn.execute_batch(
        "INSERT INTO processes(id,trace_id,started_at) VALUES('agent','fixture',1);
         INSERT INTO steer_adapters(agent_process_id,capability,provider_thread,created_at,activated_at)
         VALUES('agent','capability','native',1,2);",
    )
    .unwrap();
    conn.execute_batch(&migration_section_sql("drop_steer_adapter_thread"))
        .unwrap();
    let kept: (String, i64) = conn
        .query_row(
            "SELECT capability,activated_at FROM steer_adapters WHERE agent_process_id='agent'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(kept, ("capability".into(), 2));
}

#[test]
fn a_hook_check_after_the_marker_waits_for_the_steer_commit() {
    let (home, store, adapter) = fixture();
    let mut writer = rusqlite::Connection::open(home.path().join("store.db")).unwrap();
    let tx = writer
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    save_in(
        &tx,
        ("session", "session"),
        "marker-order",
        "1",
        &Author::Named("writer".into()),
        SteerMessage::unkeyed("keep this", SteerDeliveryMode::Immediate),
    )
    .unwrap();
    assert!(crate::steer_markers::session_marker(home.path(), "session").exists());
    store
        .conn
        .lock()
        .unwrap()
        .busy_timeout(std::time::Duration::ZERO)
        .unwrap();
    assert!(
        matches!(store.claim_session_steers(&adapter, "native"), Err(StoreError::Sqlite(error))
        if error.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy))
    );
    tx.commit().unwrap();
    assert_eq!(read(&store, &adapter, "native")[0].text, "keep this");
}

/// A Task with `primary` as its conversation and `worker` as another of its
/// interactive Sessions, both in its checkout.
fn task_with_primary(store: &SqliteStore, primary: &str, worker: &str) {
    for session in [primary, worker] {
        store.test_session(session, &crate::session_record::new_artifact_key());
    }
    store
        .conn
        .lock()
        .unwrap()
        .execute_batch(&format!(
            "INSERT INTO repository_plans(id,repo,selected) VALUES('repo_00000000000040008000000000000001','/repo',1);
            INSERT INTO tasks(repository_id,id,issue_identifier,created_at)
            VALUES('repo_00000000000040008000000000000001','{TASK}','T-1',1);
            INSERT INTO workspaces(work_id,path,repo_id) VALUES('{TASK}','/task',(SELECT repository_id FROM tasks WHERE id='{TASK}'));
            INSERT INTO task_primary_sessions(task_id,session_id) VALUES('{TASK}','{primary}');
            INSERT INTO work_local(work_id,open_at) VALUES('{TASK}',1);
            UPDATE agent_sessions SET cwd='/task',task_id='{TASK}',interactive=1 WHERE id IN ('{primary}','{worker}');"
        ))
        .unwrap();
}

fn woken(store: &SqliteStore) -> Vec<(String, bool)> {
    store
        .read_steer_wakes()
        .unwrap()
        .into_iter()
        .map(|wake| (wake.session, wake.identity.is_some()))
        .collect()
}

#[test]
fn a_task_steer_skips_its_sender_without_claiming_or_waking_it() {
    use crate::steer::ScopeAddress;
    let (_home, store, _) = fixture();
    let worker = crate::test_fixture::start_steer_session(&store, "worker");
    task_with_primary(&store, "primary", "worker");
    let sender = "primary".into();
    let message = SteerMessage {
        sender_session: Some(&sender),
        ..SteerMessage::unkeyed("Review this", SteerDeliveryMode::Immediate)
    };
    let steer = save_in(
        &store.conn.lock().unwrap(),
        ("task", TASK),
        "comment:1",
        "local",
        &Author::User,
        message,
    )
    .unwrap();
    let readers = store.steer_recipients(&steer.id).unwrap().readers;
    assert_eq!(
        readers
            .iter()
            .map(|r| r.session.as_str())
            .collect::<Vec<_>>(),
        ["worker"]
    );
    assert!(!store.has_undelivered_steers("primary").unwrap());
    assert_eq!(store.session_steers("primary", 0, 32).unwrap().pending, 0);
    assert!(!store.has_steers_to_wake("primary", false).unwrap());
    assert!(store.take_steers_to_start("primary").unwrap().is_empty());
    assert!(woken(&store).iter().all(|(id, _)| id != "primary"));
    assert!(store.has_undelivered_steers(&worker.session).unwrap());
    assert!(matches!(
        store.retract_steer(&steer.id).unwrap(),
        Some(SteerRetraction::Retracted { .. })
    ));

    let direct = store
        .save_scope_steer(ScopeAddress::Session("primary"), "Author", message)
        .unwrap();
    assert_eq!(store.take_steers_to_start("primary").unwrap(), [direct]);
}

#[test]
fn a_child_notice_names_dormant_task_and_wave_conductors() {
    let (_home, store, _) = fixture();

    use loopflow_model::id::WorkId;
    let [parent, child] = [WorkId::new(), WorkId::new()];
    for session in ["parent", "wave", "secondary", "child"] {
        crate::test_fixture::start_steer_session(&store, session);
    }
    let save = |owner, source| {
        save_in(
            &store.conn.lock().unwrap(),
            ("task", owner),
            source,
            "1",
            &Author::Named("Loopflow".into()),
            SteerMessage::unkeyed(source, SteerDeliveryMode::Immediate),
        )
        .unwrap()
    };
    store
        .conn
        .lock()
        .unwrap()
        .execute_batch(&format!(
            "INSERT INTO repository_plans(id,repo,selected) VALUES('repo_00000000000040008000000000000001','/repo',1);
         INSERT INTO tasks(id,repository_id,issue_identifier,created_at)
            VALUES('{parent}','repo_00000000000040008000000000000001','T-1',1);
         INSERT INTO tasks(id,repository_id,parent_task_id,issue_identifier,created_at)
            SELECT '{child}',repository_id,id,'T-2',2 FROM tasks WHERE id='{parent}';
         INSERT INTO task_primary_sessions(task_id,session_id) VALUES('{parent}','parent'),('{child}','child');
         INSERT INTO work_local(work_id,open_at) VALUES('{parent}',1);
         UPDATE agent_sessions SET task_id='{parent}' WHERE id IN ('parent','wave','secondary');
         UPDATE agent_sessions SET primary_scope='wave' WHERE id='wave';
         UPDATE agent_sessions SET task_id='{child}' WHERE id='child';
         UPDATE agent_sessions SET agent_pid=NULL,agent_os_started_at=NULL,
            agent_ended_at=2,idle_stopped_at=2 WHERE id IN ('parent','wave','secondary','child');",
        ))
        .unwrap();
    let passive = save(parent.as_str(), "update:-:parent-progress");
    assert!(woken(&store).is_empty());
    let notice = save(child.as_str(), "notice:child:settled");
    let reads = crate::query_plans::statements(&store, || {
        assert_eq!(store.dormant_conducted_tasks().unwrap(), [(child, None),]);
        let mut starts = woken(&store);
        starts.sort();
        assert_eq!(starts, [("parent".into(), false), ("wave".into(), false)]);
    });
    let scans = crate::query_plans::growing_scans(&store, &reads);
    // The only inventory walk is over the partial index of currently dormant Sessions.
    assert!(
        scans
            .iter()
            .all(|scan| scan.contains("USING INDEX agent_sessions_dormant")),
        "{scans:#?}"
    );
    assert_eq!(
        store
            .steer_recipients(&notice.id)
            .unwrap()
            .readers
            .into_iter()
            .map(|reader| (reader.session, reader.task_conversation))
            .collect::<Vec<_>>(),
        [("parent".into(), true), ("wave".into(), true)]
    );
    assert!(store.take_steers_to_start("child").unwrap().is_empty());
    assert!(store.take_steers_to_start("secondary").unwrap().is_empty());
    assert_eq!(
        store.take_steers_to_start("parent").unwrap(),
        [passive, notice.clone()]
    );
    assert_eq!(store.take_steers_to_start("wave").unwrap(), [notice]);
    assert!(woken(&store).is_empty());
}

#[test]
fn a_child_notice_leaves_closed_and_auto_parents_asleep() {
    use loopflow_model::id::WorkId;
    for (open, auto) in [(false, false), (true, true)] {
        let (_home, store, _) = fixture();
        let [parent, child] = [WorkId::new(), WorkId::new()];
        for session in ["parent", "child"] {
            crate::test_fixture::start_steer_session(&store, session);
        }
        let mut sql = format!(
            "INSERT INTO repository_plans(id,repo,selected) VALUES('repo_00000000000040008000000000000001','/repo',1);
             INSERT INTO tasks(id,repository_id,issue_identifier,created_at)
                VALUES('{parent}','repo_00000000000040008000000000000001','T-1',1);
             INSERT INTO tasks(id,repository_id,parent_task_id,issue_identifier,created_at)
                SELECT '{child}',repository_id,id,'T-2',2 FROM tasks WHERE id='{parent}';
             INSERT INTO task_primary_sessions(task_id,session_id) VALUES('{parent}','parent'),('{child}','child');
             UPDATE agent_sessions SET task_id='{parent}' WHERE id='parent';
             UPDATE agent_sessions SET task_id='{child}' WHERE id='child';
             UPDATE agent_sessions SET agent_pid=NULL,agent_os_started_at=NULL,
                agent_ended_at=2,idle_stopped_at=2 WHERE id IN ('parent','child');"
        );
        if open {
            sql += &format!("INSERT INTO work_local(work_id,open_at) VALUES('{parent}',1);");
        }
        if auto {
            sql += &format!(
                "INSERT INTO task_auto(task_id,state,set_at,set_by)
                 VALUES('{parent}','on',1,'{{\"kind\":\"person\"}}');"
            );
        }
        store.conn.lock().unwrap().execute_batch(&sql).unwrap();
        save_in(
            &store.conn.lock().unwrap(),
            ("task", child.as_str()),
            "notice:child:settled",
            "1",
            &Author::Named("Loopflow".into()),
            SteerMessage::unkeyed("settled", SteerDeliveryMode::Immediate),
        )
        .unwrap();
        assert!(woken(&store).is_empty(), "open={open} auto={auto}");
        assert!(
            store.dormant_conducted_tasks().unwrap().is_empty(),
            "open={open} auto={auto}"
        );
    }
}

#[test]
fn a_passive_update_needs_an_actionable_steer_to_wake_work_sessions() {
    let (_home, store, adapter) = fixture();
    let session = &adapter.session;
    task_with_primary(&store, session, "worker");
    store
        .record_native_turn(&adapter, "native", true, Some(0))
        .unwrap();
    let save = |source, revision, body| {
        save_in(
            &store.conn.lock().unwrap(),
            ("task", TASK),
            source,
            revision,
            &Author::Named("Fixture".into()),
            SteerMessage::unkeyed(body, SteerDeliveryMode::Immediate),
        )
        .unwrap()
    };
    save("update:-:result", "1", "Previous result");
    let update = save("update:-:result", "2", "Latest result");

    let reads = crate::query_plans::statements(&store, || {
        assert!(store.has_undelivered_steers(session).unwrap());
        assert!(!store.has_steers_to_wake(session, false).unwrap());
    });
    let scans = crate::query_plans::growing_scans(&store, &reads);
    assert!(scans.is_empty(), "{}", scans.join("\n"));
    assert!(store
        .claim_wake_steers(&adapter, Some("native"), false)
        .unwrap()
        .0
        .is_empty());
    assert!(store
        .claim_launch_steers(&adapter, true)
        .unwrap()
        .0
        .is_empty());
    assert_eq!(store.session_steers(session, 0, 8).unwrap().pending, 1);

    let direction = save("task", "1", "Review the result");
    assert!(store.has_steers_to_wake(session, false).unwrap());
    let (steers, remaining, _) = store.claim_launch_steers(&adapter, true).unwrap();
    assert_eq!((steers, remaining), (vec![direction, update], 0));
}

#[test]
fn work_steer_preview_matches_wave_and_repository_delivery() {
    use loopflow_model::{
        contract::SteerTarget,
        id::{WaveId, WorkId},
    };

    let (_home, store, adapter) = fixture();
    let wave = WaveId::new();
    let repo = crate::address::CanonicalRepo::from_canonical_path("/repo".into());
    crate::test_fixture::wave(
        &store,
        &crate::work::wave::Wave::new(wave.clone(), "parent".into(), repo.to_string()),
    );
    let child = WorkId::new();
    let repo_work = {
        let conn = store.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO tasks(id,repository_id,parent_task_id,issue_identifier,created_at)
             SELECT ?1,repository_id,id,'T-1',1 FROM tasks WHERE id=?2",
            params![child.as_str(), wave],
        )
        .unwrap();
        conn.execute(
            "UPDATE agent_sessions SET task_id=?1,wave_id=?2,repo='/repo' WHERE id='session'",
            params![child.as_str(), wave],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO task_auto(task_id,state,set_at,set_by)
             VALUES(?1,'on',1,'{\"kind\":\"person\"}')",
            [child.as_str()],
        )
        .unwrap();
        conn.query_row(
            "SELECT id FROM repository_plans WHERE repo='/repo' AND selected=1",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap()
    };
    let unrelated = crate::test_fixture::start_steer_session(&store, "unrelated");
    assert!(matches!(
        store.steer_owner(&child).unwrap(),
        Some(crate::steer::SteerOwner::Task(task)) if task == child
    ));

    for work in [wave.to_string(), repo_work] {
        let work_id = WorkId::parse(&work).unwrap();
        assert!(!matches!(
            store.steer_owner(&work_id).unwrap(),
            Some(crate::steer::SteerOwner::Task(_)) | None
        ));
        let target = SteerTarget::Work { work_id };
        let preview = store.preview_steer_recipients(&target).unwrap().unwrap();
        assert!(preview.task.is_none());
        assert!(!store.has_undelivered_steers("session").unwrap());
        let steer = if work == wave.as_str() {
            store.save_wave_steer(&wave, "Author", "Direction", SteerDeliveryMode::Immediate)
        } else {
            store.save_repository_steer(&repo, "Author", "Direction", SteerDeliveryMode::Immediate)
        }
        .unwrap();
        let ids = |recipients: crate::steer::SteerRecipients| {
            recipients
                .readers
                .into_iter()
                .map(|reader| reader.session)
                .collect::<Vec<_>>()
        };
        let expected = ids(preview);
        assert_eq!(expected, ["session"]);
        assert_eq!(ids(store.steer_recipients(&steer.id).unwrap()), expected);
        assert!(store.has_steers_to_wake("session", false).unwrap());
        assert!(!store.has_steers_to_wake("session", true).unwrap());
        assert!(read(&store, &unrelated, "native-unrelated").is_empty());
        assert_eq!(read(&store, &adapter, "native"), [steer]);
    }
}

#[test]
fn named_work_direction_wakes_only_the_live_primary_for_that_work() {
    let (_home, store, _) = fixture();
    let parent = super::WorkId::new();
    let nested = super::WorkId::new();
    crate::test_fixture::start_steer_session(&store, "nested");
    store.conn.lock().unwrap().execute_batch(&format!(
        "INSERT INTO repository_plans(id,repo,selected) VALUES('repo_00000000000040008000000000000001','/repo',1);
         INSERT INTO tasks(id,repository_id,issue_identifier,created_at)
            VALUES('{parent}','repo_00000000000040008000000000000001','T-1',1);
         INSERT INTO tasks(id,repository_id,parent_task_id,issue_identifier,created_at)
            SELECT '{nested}',repository_id,id,'T-2',2 FROM tasks WHERE id='{parent}';
         INSERT INTO work_local(work_id,open_at) VALUES('{parent}',1);
         UPDATE agent_sessions SET primary_scope='wave',task_id=CASE id WHEN 'nested' THEN '{nested}' ELSE '{parent}' END;"
    )).unwrap();
    let save = |revision| {
        save_in(
            &store.conn.lock().unwrap(),
            ("task", parent.as_str()),
            "direction",
            revision,
            &Author::User,
            SteerMessage::unkeyed("Plan first", SteerDeliveryMode::Immediate),
        )
        .unwrap()
    };
    save("1");
    assert!(store.has_steers_to_wake("session", true).unwrap());
    assert!(!store.has_steers_to_wake("nested", true).unwrap());
    store
        .conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE agent_sessions SET agent_ended_at=unixepoch() WHERE id='session'",
            [],
        )
        .unwrap();
    save("2");
    assert!(!store.has_steers_to_wake("session", true).unwrap());
    assert!(woken(&store).is_empty());
}

/// The server reads each steer once: one naming a Session wakes it, a Task's
/// wakes only its primary conversation, and a Task update, a Wave's or a
/// read one wakes no one.
#[test]
fn each_steer_wakes_the_session_it_names_once() {
    let (_home, store, _adapter) = fixture();
    task_with_primary(&store, "primary", "worker");
    assert!(woken(&store).is_empty(), "nothing saved yet");
    store
        .save_session_steer("worker", "Author", "Direct", SteerDeliveryMode::Immediate)
        .unwrap();
    store
        .save_session_steer("worker", "Author", "Again", SteerDeliveryMode::Immediate)
        .unwrap();
    {
        let conn = store.conn.lock().unwrap();
        save_in(
            &conn,
            ("task", TASK),
            "task",
            "1",
            &Author::Named("Author".into()),
            SteerMessage::unkeyed("Task direction", SteerDeliveryMode::Immediate),
        )
        .unwrap();
        save_in(
            &conn,
            ("task", TASK),
            "update:-:pr",
            "1",
            &Author::Named("Loopflow".into()),
            SteerMessage::unkeyed("Task update", SteerDeliveryMode::Immediate),
        )
        .unwrap();
    }
    let taken = store
        .take_session_steers("primary", "Author", "Read in its own turn")
        .unwrap();
    assert_eq!(taken.last().unwrap().text, "Read in its own turn");
    // `primary` read the Task's steer in that turn: nothing wakes it.
    assert_eq!(
        woken(&store),
        [("worker".to_string(), false), ("worker".to_string(), false)]
    );
    assert!(woken(&store).is_empty(), "each steer is read once");
    // A running Session is named with its AgentProcess, for the caller to see.
    store
        .save_session_steer("session", "Author", "Running", SteerDeliveryMode::Immediate)
        .unwrap();
    store
        .conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE agent_sessions SET interactive=1 WHERE id='session'",
            [],
        )
        .unwrap();
    assert_eq!(woken(&store), [("session".to_string(), true)]);
    {
        let conn = store.conn.lock().unwrap();
        save_in(
            &conn,
            ("task", TASK),
            "task-2",
            "1",
            &Author::Named("Author".into()),
            SteerMessage::unkeyed("Task direction", SteerDeliveryMode::Immediate),
        )
        .unwrap();
    }
    assert_eq!(woken(&store), [("primary".to_string(), false)]);
}

#[test]
fn an_unopened_primary_leaves_task_direction_to_a_live_run() {
    let (_home, store, _adapter) = fixture();
    task_with_primary(&store, "primary", "worker");
    let exec = |sql: &str| store.conn.lock().unwrap().execute_batch(sql).unwrap();
    exec(&format!(
        "INSERT INTO run_attempts(lf_process_id,graph,compiled,task_id,started_at)
         VALUES('fixture-run','fixture','{{}}','{TASK}',1);",
    ));
    let direction = |source| {
        save_in(
            &store.conn.lock().unwrap(),
            ("task", TASK),
            source,
            "1",
            &Author::Named("Author".into()),
            SteerMessage::unkeyed(source, SteerDeliveryMode::Immediate),
        )
        .unwrap()
    };
    let during = direction("While the Run is live");
    let queued = |steer: &Steer| store.steer_recipients(&steer.id).unwrap().readers[0].queued_start;
    let traced = crate::query_plans::statements(&store, || {
        assert_eq!(queued(&during), None);
        assert_eq!(
            store.session_steer_waiter("primary").unwrap().queued_start,
            None
        );
        assert!(woken(&store).is_empty());
    });
    assert_eq!(
        crate::query_plans::growing_scans(&store, &traced),
        Vec::<String>::new()
    );

    let direct = store
        .save_session_steer(
            "primary",
            "Author",
            "Open now",
            SteerDeliveryMode::Immediate,
        )
        .unwrap();
    assert_eq!(queued(&direct), Some(true));
    assert_eq!(
        store.session_steer_waiter("primary").unwrap().queued_start,
        Some(true)
    );
    assert_eq!(woken(&store), [("primary".to_string(), false)]);

    exec("UPDATE run_attempts SET ended_at=2 WHERE lf_process_id='fixture-run';");
    assert!(woken(&store).is_empty(), "ending the Run is not a steer");
    assert_eq!(
        queued(&during),
        Some(false),
        "the watcher already considered this steer"
    );
    let after = direction("After the Run ended");
    assert_eq!(queued(&after), Some(true));
    assert_eq!(woken(&store), [("primary".to_string(), false)]);
    assert_eq!(
        store.take_steers_to_start("primary").unwrap(),
        [during, direct, after],
        "all three stay unread for the opening"
    );
}

#[test]
fn unwatched_and_auto_steers_wait_for_a_boundary_or_explicit_open() {
    const PARENT: &str = "task_00000000000040008000000000000002";
    let (_home, store, adapter) = fixture();
    task_with_primary(&store, &adapter.session, "worker");
    store.test_session("parent", &crate::session_record::new_artifact_key());
    let exec = |sql: &str| store.conn.lock().unwrap().execute_batch(sql).unwrap();
    exec(&format!(
        "INSERT INTO tasks(id,issue_identifier,created_at) VALUES('{PARENT}','T-2',1);
         UPDATE tasks SET parent_task_id='{PARENT}' WHERE id='{TASK}';
         INSERT INTO task_primary_sessions(task_id,session_id) VALUES('{PARENT}','parent');
         UPDATE agent_sessions SET interactive=1 WHERE id='parent';
         UPDATE agent_sessions SET interactive=0 WHERE id='worker';
         UPDATE work_local SET open_at=NULL WHERE work_id='{TASK}';",
    ));
    let direction = |source| {
        save_in(
            &store.conn.lock().unwrap(),
            ("task", TASK),
            source,
            "1",
            &Author::Named("Author".into()),
            SteerMessage::unkeyed(source, SteerDeliveryMode::Immediate),
        )
        .unwrap()
    };
    let check = |direction: Steer| {
        let session = &adapter.session;
        let traced = crate::query_plans::statements(&store, || {
            let readers = store.steer_recipients(&direction.id).unwrap().readers;
            assert_eq!(readers.len(), 1, "the parent doesn't read child directions");
            assert!(readers[0].queued_start.is_none() && !readers[0].can_wake);
            let waiter = store.session_steer_waiter(session).unwrap();
            assert!(waiter.queued_start.is_none() && !waiter.can_wake);
            assert!(store.has_undelivered_steers(session).unwrap());
            assert!(store.has_undelivered_steers("worker").unwrap());
            assert!(!store.has_steers_to_wake(session, false).unwrap());
            assert!(woken(&store).is_empty());
        });
        let scans = crate::query_plans::growing_scans(&store, &traced);
        assert!(scans.is_empty(), "{scans:#?}");
    };

    check(direction("Closed standalone"));
    exec(&format!(
        "INSERT INTO work_local(work_id,open_at) VALUES('{PARENT}',1);"
    ));
    check(direction("Closed child"));
    exec(&format!(
        "UPDATE work_local SET open_at=1 WHERE work_id='{TASK}';
         INSERT INTO task_auto(task_id,state,set_at,set_by)
         VALUES('{TASK}','on',1,'{{\"kind\":\"person\"}}');",
    ));
    check(direction("On auto"));

    store
        .save_session_steer(
            &adapter.session,
            "Author",
            "Open now",
            SteerDeliveryMode::Immediate,
        )
        .unwrap();
    assert!(store.has_steers_to_wake(&adapter.session, true).unwrap());
    assert_eq!(woken(&store), [(adapter.session, true)]);
}

/// The server starts a Session only for a steer its start would take: not a
/// Task steer a later revision replaced, nor one another Session read before
/// the primary conversation began.
#[test]
fn a_steer_its_start_would_not_take_starts_nothing() {
    let (_home, store, _adapter) = fixture();
    task_with_primary(&store, "primary", "worker");
    {
        let conn = store.conn.lock().unwrap();
        for (source, revision, text) in [
            ("task", "1", "First"),
            ("task", "2", "Replaced"),
            ("shared", "1", "Read"),
        ] {
            save_in(
                &conn,
                ("task", TASK),
                source,
                revision,
                &Author::Named("Author".into()),
                SteerMessage::unkeyed(text, SteerDeliveryMode::Immediate),
            )
            .unwrap();
        }
        conn.execute_batch(
            "INSERT INTO steer_delivered(session_id,steer_id,claimed_at,delivered_at)
               SELECT 'worker',id,1,1 FROM steers WHERE source='shared';
             INSERT INTO steer_delivered(session_id,steer_id,claimed_at,delivered_at)
               SELECT 'primary',id,1,1 FROM steers WHERE source='task' AND revision='2';
             UPDATE agent_sessions SET created_at=(SELECT MAX(created_at)+1 FROM steers)
               WHERE id='primary';",
        )
        .unwrap();
    }
    assert!(store.take_steers_to_start("primary").unwrap().is_empty());
    assert!(woken(&store).is_empty());
}

/// A conversation starting again takes its unread steers as its first input
/// only when one names it.
#[test]
fn a_starting_conversation_takes_its_steers_when_one_names_it() {
    let (_home, store, _adapter) = fixture();
    task_with_primary(&store, "primary", "worker");
    {
        let conn = store.conn.lock().unwrap();
        save_in(
            &conn,
            ("task", TASK),
            "task",
            "1",
            &Author::Named("Author".into()),
            SteerMessage::unkeyed("Task direction", SteerDeliveryMode::Immediate),
        )
        .unwrap();
    }
    assert!(
        store.take_steers_to_start("worker").unwrap().is_empty(),
        "a Task steer names only the primary conversation"
    );
    assert_eq!(store.session_steers("worker", 0, 32).unwrap().pending, 1);
    store
        .save_session_steer("worker", "Author", "Direct", SteerDeliveryMode::Immediate)
        .unwrap();
    let texts = |steers: Vec<Steer>| {
        steers
            .into_iter()
            .map(|steer| steer.text)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        texts(store.take_steers_to_start("worker").unwrap()),
        ["Task direction", "Direct"]
    );
    assert_eq!(store.session_steers("worker", 0, 32).unwrap().pending, 0);
    assert_eq!(
        texts(store.take_steers_to_start("primary").unwrap()),
        ["Task direction"]
    );
    assert!(store.take_steers_to_start("primary").unwrap().is_empty());
}

/// A Task steer the Task's conversation read when it started is still the
/// next worker's to read, and the reverse: each kind reads its own copy.
/// A later conversation starts past what a conversation already read.
#[test]
fn a_task_steer_the_conversation_read_still_reaches_the_next_worker() {
    let (_home, store, _adapter) = fixture();
    task_with_primary(&store, "primary", "worker");
    {
        let conn = store.conn.lock().unwrap();
        save_in(
            &conn,
            ("task", TASK),
            "task",
            "1",
            &Author::Named("Author".into()),
            SteerMessage::unkeyed("USE_THE_FIXTURE", SteerDeliveryMode::Immediate),
        )
        .unwrap();
    }
    assert_eq!(store.take_steers_to_start("primary").unwrap().len(), 1);
    for (session, interactive) in [("next-worker", 0), ("next-conversation", 1)] {
        store.test_session(session, &crate::session_record::new_artifact_key());
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE agent_sessions SET cwd='/task',task_id=?3,interactive=?2,
                 created_at=(SELECT MAX(created_at)+1 FROM steers) WHERE id=?1",
                params![session, interactive, TASK],
            )
            .unwrap();
    }
    assert_eq!(
        store.session_steers("next-worker", 0, 32).unwrap().pending,
        1
    );
    assert_eq!(
        store
            .session_steers("next-conversation", 0, 32)
            .unwrap()
            .pending,
        0
    );
}

/// The server's reading and a starting conversation's check scan no growing
/// table, and a start that nothing names takes no write lock.
#[test]
fn reading_steers_for_starts_scans_nothing_growing() {
    let (_home, store, _adapter) = fixture();
    task_with_primary(&store, "primary", "worker");
    store
        .save_session_steer("worker", "Author", "Direct", SteerDeliveryMode::Immediate)
        .unwrap();
    crate::query_plans::assert_no_empty_writes(&store, || {
        store.take_steers_to_start("primary").unwrap()
    });
    let traced = crate::query_plans::statements(&store, || {
        store.read_steer_wakes().unwrap();
        store.take_steers_to_start("primary").unwrap();
        store.take_steers_to_start("worker").unwrap();
    });
    assert_eq!(
        crate::query_plans::growing_scans(&store, &traced),
        Vec::<String>::new()
    );
}

/// Breakpoint steers arrive only for the Task's open primary conversation,
/// survive arrival before primary creation, stay delivered after quit, wake
/// once per visit, and never scan growing tables in either candidate or
/// eligibility queries.
#[test]
fn breakpoint_arrival_scoping_lifecycle_and_query_plans() {
    let (_home, store, _adapter) = fixture();
    let task = loopflow_model::id::WorkId::new();
    {
        let conn = store.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO repository_plans(id,repo,selected) VALUES('repo_00000000000040008000000000000001','/repo',1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tasks(repository_id,id,issue_identifier,created_at)
             VALUES('repo_00000000000040008000000000000001',?1,'BRK-1',1)",
            [task.as_str()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO workspaces(work_id,repo_id,path)
             SELECT id,repository_id,'/brk' FROM tasks WHERE id=?1",
            [task.as_str()],
        )
        .unwrap();
    }
    store
        .take_up_task_graph(&task, r#"{"name":"feature","steps":[]}"#)
        .unwrap();

    let park = |step, text| crate::test_fixture::park_breakpoint(&store, &task, step, text);

    // 1. Arrival before primary creation.
    let first = park("after-explore", "First visit: scratch/explore.html");
    assert!(woken(&store).is_empty(), "no primary exists yet");

    // Create primary, sibling interactive conversation, and non-interactive worker.
    for (id, interactive) in [("primary", 1), ("sibling", 1), ("worker", 0)] {
        store.test_session(id, &crate::session_record::new_artifact_key());
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE agent_sessions SET cwd='/brk',task_id=?2,interactive=?3,
                 created_at=unixepoch()+10 WHERE id=?1",
                params![id, task.as_str(), interactive],
            )
            .unwrap();
    }
    store.choose_task_primary(&task, "primary").unwrap();

    // Sibling and worker never see the breakpoint steer; they still see their own.
    store
        .save_session_steer(
            "sibling",
            "Author",
            "Sibling only",
            SteerDeliveryMode::Immediate,
        )
        .unwrap();
    store
        .save_session_steer(
            "worker",
            "Author",
            "Worker only",
            SteerDeliveryMode::Immediate,
        )
        .unwrap();
    assert_eq!(store.session_steers("sibling", 0, 32).unwrap().pending, 1);
    assert_eq!(store.session_steers("worker", 0, 32).unwrap().pending, 1);
    assert_eq!(
        store.session_steers("sibling", 0, 32).unwrap().items[0]
            .steer
            .text,
        "Sibling only"
    );
    assert_eq!(
        store.session_steers("worker", 0, 32).unwrap().items[0]
            .steer
            .text,
        "Worker only"
    );
    // Only interactive sibling's own direct steer wakes it; neither worker nor primary wakes.
    assert_eq!(woken(&store), [("sibling".to_string(), false)]);

    // Simultaneous manual reopen: first starter takes the pre-primary arrival, second gets none.
    let taken = store.take_steers_to_start("primary").unwrap();
    assert_eq!(taken.len(), 1);
    assert_eq!(taken[0].revision, first.as_str());
    assert!(store.take_steers_to_start("primary").unwrap().is_empty());

    // Delivered arrival stays delivered after primary quits.
    store
        .conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE agent_sessions SET agent_ended_at=unixepoch(),agent_pid=NULL,agent_os_started_at=NULL WHERE id='primary'",
            [],
        )
        .unwrap();
    assert!(woken(&store).is_empty());
    assert!(store.take_steers_to_start("primary").unwrap().is_empty());

    // A command finishing during a pause can park a new review. The stopped
    // primary stays quiet and takes the review when explicitly reopened.
    let pause = || {
        store
            .begin_task_pause(
                &task,
                &crate::process::Starter::Person { name: None },
                vec![],
            )
            .unwrap();
        store.settle_task_pause(&task, true).unwrap();
    };
    pause();
    let second = park("after-explore", "Second visit: updated explore");
    let reads = crate::query_plans::statements(&store, || {
        assert!(store.has_undelivered_steers("primary").unwrap());
        assert!(!store.has_steers_to_wake("primary", true).unwrap());
        assert!(woken(&store).is_empty());
    });
    assert_eq!(
        crate::query_plans::growing_scans(&store, &reads),
        Vec::<String>::new()
    );
    let taken = store.take_steers_to_start("primary").unwrap();
    assert_eq!(taken.len(), 1);
    assert_eq!(taken[0].revision, second.as_str());
    // Continue claims and clears the hold and arrival together.
    assert!(store.end_task_graph(&task, None, Some(&second)).unwrap());
    assert!(!store.is_task_held(&task).unwrap());
    assert!(woken(&store).is_empty());
    assert!(store.take_steers_to_start("primary").unwrap().is_empty());
}

/// A Task steer's receipt says which reader runs a Graph step and which is
/// the Task conversation, and that the Task's next step takes it until a
/// worker has read it.
#[test]
fn a_task_steer_receipt_reads_its_primary_and_worker_without_scanning_history() {
    let (_home, store, _adapter) = fixture();
    crate::test_fixture::start_steer_session(&store, "worker");
    task_with_primary(&store, "primary", "worker");
    {
        let conn = store.conn.lock().unwrap();
        capture_as_graph_step(&conn, "worker");
        conn.execute_batch(&format!(
            "UPDATE agent_sessions SET interactive=0,skill='implement',title='T-1 implement'
               WHERE id='worker';
             UPDATE agent_sessions SET title='T-1 conversation' WHERE id='primary';
             INSERT INTO runs(task_id,graph,step,updated_at)
               VALUES('{TASK}','{{\"name\":\"code\",\"steps\":[]}}','start',1);",
        ))
        .unwrap();
    }
    let steer = save_in(
        &store.conn.lock().unwrap(),
        ("task", TASK),
        "task",
        "1",
        &Author::Named("Author".into()),
        SteerMessage::unkeyed("Keep the API small", SteerDeliveryMode::Immediate),
    )
    .unwrap();
    let traced = crate::query_plans::statements(&store, || {
        let recipients = store.steer_recipients(&steer.id).unwrap();
        assert_eq!(
            recipients
                .readers
                .iter()
                .map(|reader| (
                    reader.session.as_str(),
                    reader.addressed,
                    reader.task_conversation,
                    reader.skill.as_deref(),
                    reader.graph_step,
                    reader.title.as_str(),
                ))
                .collect::<Vec<_>>(),
            [
                ("primary", false, true, None, false, "T-1 conversation"),
                (
                    "worker",
                    false,
                    false,
                    Some("implement"),
                    true,
                    "T-1 implement"
                ),
            ]
        );
        let task = recipients.task.unwrap();
        assert_eq!(
            (
                task.identifier.as_str(),
                task.state,
                task.next_graph.as_deref()
            ),
            ("T-1", TaskState::Moving, Some("code"))
        );
        store.idle_conversation_candidates(Some("worker")).unwrap();
    });
    assert_eq!(
        crate::query_plans::growing_scans(&store, &traced),
        Vec::<String>::new(),
    );
    store
        .conn
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO steer_delivered(session_id,steer_id,claimed_at,delivered_at) VALUES('worker',?1,1,1)",
            [&steer.id],
        )
        .unwrap();
    let task = store.steer_recipients(&steer.id).unwrap().task.unwrap();
    assert_eq!(task.next_graph, None);
}

mod moves {
    use super::{fixture, read, save_in, woken, SqliteStore};
    use crate::steer::{Steer, SteerDeliveryMode, SteerMessage};
    use crate::test_fixture::{bind_repository, start_steer_session, wave};
    use crate::work::wave::Wave;
    use loopflow_model::durable::{Author, RepositoryId};
    use loopflow_model::id::{WaveId, WorkId};
    use rusqlite::params;
    use SteerDeliveryMode::{AfterTurn, Immediate};

    #[derive(Default)]
    struct Tree {
        repo: RepositoryId,
        root: WaveId,
        parent: WaveId,
        child: WorkId,
        sibling: WorkId,
    }

    impl Tree {
        fn seed(&self, store: &SqliteStore, path: &str) {
            bind_repository(store, path, &self.repo);
            for (id, name) in [(&self.root, "billing"), (&self.parent, "invoices")] {
                wave(store, &Wave::new(id.clone(), name.into(), path.into()));
            }
            let conn = store.conn.lock().unwrap();
            conn.execute(
                "UPDATE tasks SET parent_task_id=?1 WHERE id=?2",
                params![self.root, self.parent],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO tasks(repository_id,id,parent_task_id,issue_identifier,created_at)
                 VALUES(?1,?2,?4,'T-1',1),(?1,?3,?4,'T-2',1)",
                params![
                    self.repo.as_str(),
                    self.child.as_str(),
                    self.sibling.as_str(),
                    self.parent
                ],
            )
            .unwrap();
            conn.execute(
                "UPDATE agent_sessions SET task_id=?1,repo=?2 WHERE id='session'",
                params![self.child.as_str(), path],
            )
            .unwrap();
        }

        fn worker_reads(&self, store: &SqliteStore, name: &str, task: &WorkId) -> Vec<Steer> {
            let adapter = start_steer_session(store, name);
            store
                .conn
                .lock()
                .unwrap()
                .execute(
                    "UPDATE agent_sessions SET task_id=?1,interactive=0,created_at=unixepoch()+10,
                     repo=(SELECT repo FROM repository_plans WHERE id=?2) WHERE id=?3",
                    params![task.as_str(), self.repo.as_str(), name],
                )
                .unwrap();
            read(store, &adapter, &format!("native-{name}"))
        }
    }

    #[test]
    fn a_linear_steer_skips_its_sender_even_after_a_move() {
        use crate::planning::{TrackerComment, TrackerEvent};
        let tree = Tree::default();
        let (_home, source, sender) = fixture();
        let (_remote, target, moved) = fixture();
        tree.seed(&source, "/local");
        tree.seed(&target, "/mini");
        let event = TrackerEvent {
            revision: "1".into(),
            title: "T-1".into(),
            description: String::new(),
            comments: vec![TrackerComment {
                id: uuid::Uuid::new_v4().to_string(),
                created_at: None,
                revision: Some("1".into()),
                body: "Review this <!-- loopflow-steer:requester --> <!-- loopflow-session:session -->".into(),
                author_id: Some("requester".into()),
                author_name: Some("Author".into()),
            }],
        };
        source
            .apply_tracker_event_prepared(
                &tree.child,
                &event,
                time::OffsetDateTime::now_utc(),
                None,
                &Default::default(),
            )
            .unwrap();
        assert!(read(&source, &sender, "native").is_empty());
        let pending = source.pending_task_steers(&tree.child).unwrap();
        assert_eq!(pending.len(), 1);
        let packet = serde_json::to_string(&pending).unwrap();
        let incoming: Vec<crate::steer::PendingSteer> = serde_json::from_str(&packet).unwrap();
        target
            .place_moved_task_steers(&tree.child, &incoming)
            .unwrap();
        assert!(read(&target, &moved, "native").is_empty());
        let received = tree.worker_reads(&target, "worker", &tree.child);
        assert_eq!(received.len(), 1);
        assert!(received[0].text.contains("Review this"));
    }

    #[test]
    fn a_move_carries_unread_ancestor_direction() {
        let tree = Tree::default();
        let (_home, source, adapter) = fixture();
        let (_remote, target, reader) = fixture();
        tree.seed(&source, "/local");
        tree.seed(&target, "/mini");
        let save = |owner, source_id, revision, delivery| {
            save_in(
                &source.conn.lock().unwrap(),
                owner,
                source_id,
                revision,
                &Author::Named("Author".into()),
                SteerMessage::unkeyed(&format!("{source_id} v{revision}"), delivery),
            )
            .unwrap();
        };
        let root = ("wave", tree.root.as_str());
        let task = ("task", tree.child.as_str());
        save(task, "read", "1", Immediate);
        assert_eq!(read(&source, &adapter, "native").len(), 1);
        for id in ["update:x", "notice:x", "breakpoint:x"] {
            save(task, id, "1", Immediate);
        }
        save(("repository", "/elsewhere"), "other-repo", "1", Immediate);
        save(root, "billing", "1", Immediate);
        save(root, "billing", "2", Immediate);
        save(("wave", tree.parent.as_str()), "parent", "1", Immediate);
        save(("repository", "/local"), "repo", "1", Immediate);
        save(task, "direct", "1", AfterTurn);

        let pending = source.pending_task_steers(&tree.child).unwrap();
        assert_eq!(
            pending
                .iter()
                .map(|s| (
                    s.work_id.as_str(),
                    s.source.as_str(),
                    s.revision.as_str(),
                    s.delivery
                ))
                .collect::<Vec<_>>(),
            [
                (tree.root.as_str(), "billing", "2", Immediate),
                (tree.parent.as_str(), "parent", "1", Immediate),
                (tree.repo.as_str(), "repo", "1", Immediate),
                (tree.child.as_str(), "direct", "1", AfterTurn),
            ]
        );

        let traced = crate::query_plans::statements(&target, || {
            for _ in 0..2 {
                target
                    .place_moved_task_steers(&tree.child, &pending)
                    .unwrap();
            }
            let back = target.pending_task_steers(&tree.child).unwrap();
            assert_eq!(back, pending);
            source.place_moved_task_steers(&tree.child, &back).unwrap();
            assert_eq!(source.pending_task_steers(&tree.child).unwrap(), pending);
            assert_eq!(target.session_steers("session", 0, 32).unwrap().pending, 4);
            assert!(woken(&target).is_empty());
            assert!(!target.has_steers_to_wake("session", true).unwrap());
            let delivered = read(&target, &reader, "native");
            assert_eq!(
                delivered
                    .iter()
                    .map(|s| s.text.as_str())
                    .collect::<Vec<_>>(),
                ["billing v2", "parent v1", "repo v1"]
            );
            assert!(read(&target, &reader, "native").is_empty());
            let (later, _, _) = target.claim_launch_steers(&reader, false).unwrap();
            assert_eq!(later.len(), 1);
            assert_eq!(later[0].text, "direct v1");
        });
        assert_eq!(
            crate::query_plans::growing_scans(&target, &traced),
            Vec::<String>::new()
        );
        let events: i64 = target
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM task_events WHERE task_id=?1
             AND json_extract(kind_json,'$.kind')='steer'",
                [tree.child.as_str()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(events, 1);
    }

    #[test]
    fn a_siblings_read_leaves_each_existing_task_its_own_copy() {
        let tree = Tree::default();
        let (_home, source, _) = fixture();
        let (_remote, target, _) = fixture();
        tree.seed(&source, "/local");
        tree.seed(&target, "/mini");
        let direction = source
            .save_wave_steer(&tree.root, "Author", "invoices first", Immediate)
            .unwrap();
        assert_eq!(
            tree.worker_reads(&source, "sibling", &tree.sibling),
            [direction]
        );
        assert!(source
            .pending_task_steers(&tree.sibling)
            .unwrap()
            .is_empty());
        let pending = source.pending_task_steers(&tree.child).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(tree.worker_reads(&source, "child", &tree.child).len(), 1);
        assert!(tree.worker_reads(&source, "next", &tree.child).is_empty());

        target
            .place_moved_task_steers(&tree.child, &pending)
            .unwrap();
        assert_eq!(tree.worker_reads(&target, "first", &tree.child).len(), 1);
        target
            .place_moved_task_steers(&tree.sibling, &pending)
            .unwrap();
        assert_eq!(tree.worker_reads(&target, "second", &tree.sibling).len(), 1);
        let late = WorkId::new();
        target
            .conn
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO tasks(repository_id,id,parent_task_id,issue_identifier,created_at)
                 VALUES(?1,?2,?3,'T-3',unixepoch()+5)",
                params![tree.repo.as_str(), late.as_str(), tree.parent],
            )
            .unwrap();
        assert!(tree.worker_reads(&target, "late", &late).is_empty());
        assert!(target.pending_task_steers(&late).unwrap().is_empty());
    }

    #[test]
    fn a_move_skips_missing_and_unrelated_owners_without_widening_scope() {
        let tree = Tree::default();
        let (_home, store, _) = fixture();
        tree.seed(&store, "/local");
        store
            .save_wave_steer(&tree.parent, "Author", "valid parent", Immediate)
            .unwrap();
        store
            .save_wave_steer(&tree.root, "Author", "invoices first", Immediate)
            .unwrap();
        let mut pending = store.pending_task_steers(&tree.child).unwrap();
        let (_remote, target, _) = fixture();
        tree.seed(&target, "/mini");
        target
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE tasks SET parent_task_id=NULL WHERE id=?1",
                [&tree.parent],
            )
            .unwrap();
        let other = crate::test_fixture::repository(&target, "/other");
        for id in [WorkId::new(), tree.sibling.clone(), WorkId::from(&other)] {
            let mut forged = pending[0].clone();
            forged.source = id.to_string();
            forged.work_id = id;
            pending.push(forged);
        }
        target
            .place_moved_task_steers(&tree.child, &pending)
            .unwrap();
        let (valid, skipped) = pending.split_first().unwrap();
        assert_eq!(
            target.pending_task_steers(&tree.child).unwrap(),
            std::slice::from_ref(valid)
        );
        for steer in skipped {
            assert!(target
                .steer_by_source(&steer.source, &steer.revision)
                .unwrap()
                .is_none());
        }
        assert!(woken(&target).is_empty());
    }
}
