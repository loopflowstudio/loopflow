use crate::store::Store;
use crate::task_graph::tests::test_merges;
use loopflow_model::durable::TaskId;
use loopflow_storage::query_plans::{growing_scans, statements};
use loopflow_storage::sqlite::tracker_actions::ActionPhase;
use loopflow_storage::sqlite::SqliteStore;
use loopflow_storage::work::task::{NewTask, Task};
use loopflow_test_support::TestRepo;

fn task(store: &SqliteStore, repo: &TestRepo) -> Task {
    store
        .create_task(&NewTask {
            parent_task_id: None,
            repository_id: crate::repository::location::ensure_repository(
                store,
                repo.path().to_str().unwrap(),
            )
            .unwrap(),
            id: TaskId::new(),
            project_id: None,
            title: "Saved task".into(),
            description: String::new(),
            due_date: None,
        })
        .unwrap()
}

#[test]
fn disconnected_planning_keeps_sent_and_retired_actions() {
    let home = tempfile::tempdir().unwrap();
    let store = Store {
        sqlite: crate::store::opening::open_ephemeral(&home.path().join("registry.db")).unwrap(),
    };
    let repo = TestRepo::new();
    let task = task(&store.sqlite, &repo);
    {
        let conn = store.sqlite.conn.lock().unwrap();
        let completed = r#"{"field":"disposition","value":{"planning_state":"completed","planning_completed":true,"planning_completed_at":null}}"#;
        for (id, phase) in [
            ("00000000-0000-4000-8000-000000000001", "sent"),
            ("00000000-0000-4000-8000-000000000002", "retired"),
            ("00000000-0000-4000-8000-000000000003", "queued"),
        ] {
            conn.execute("INSERT INTO tracker_actions(id,task_id,kind,value_json,phase,tracker,retired_at) VALUES(?1,?2,'state',?3,?4,'linear',CASE WHEN ?4='retired' THEN unixepoch() END)", rusqlite::params![id, task.id.as_str(), completed, phase]).unwrap();
        }
    }
    let open = store.sqlite.task_tracker_actions(&task.id).unwrap();
    let connected = open.status(true);
    assert!(connected
        .actions
        .iter()
        .any(|action| action.id == "00000000-0000-4000-8000-000000000003"));
    let disconnected = store.task_tracker_sync(&task.id).unwrap();
    assert_eq!(
        disconnected
            .actions
            .iter()
            .map(|action| (action.id.as_str(), action.phase))
            .collect::<Vec<_>>(),
        [
            ("00000000-0000-4000-8000-000000000001", ActionPhase::Sent),
            ("00000000-0000-4000-8000-000000000002", ActionPhase::Retired),
        ]
    );
    assert_eq!(disconnected.actions[1].change, "complete");
}

#[test]
fn planning_receipt_queries_stay_batched_across_repositories() {
    let home = tempfile::tempdir().unwrap();
    let store = crate::store::opening::open_ephemeral(&home.path().join("registry.db")).unwrap();
    let first = task(&store, &TestRepo::new());
    let second = task(&store, &TestRepo::new());
    let single = statements(&store, || {
        crate::store::ownership::task_detail_facts(&store, &[&first], test_merges).unwrap();
    });
    let multiple = statements(&store, || {
        let facts =
            crate::store::ownership::task_detail_facts(&store, &[&first, &second], test_merges)
                .unwrap();
        assert_eq!(facts.tracker_actions.len(), 2);
        assert_ne!(
            facts.tracker_actions[&first.id].repo,
            facts.tracker_actions[&second.id].repo
        );
    });
    assert_eq!(single.len(), multiple.len());
    let scans = growing_scans(&store, &multiple);
    assert!(scans.is_empty(), "{}", scans.join("\n"));
}
