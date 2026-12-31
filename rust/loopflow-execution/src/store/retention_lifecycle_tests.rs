use crate::store::retention::prune;
use loopflow_storage::execution::TaskState;
use loopflow_storage::graph_process::ExecutionResult;
use rusqlite::{params, Connection};

/// A pid that held a process a moment ago and holds none now.
fn exited_pid() -> u32 {
    let mut child = std::process::Command::new("true").spawn().unwrap();
    child.wait().unwrap();
    child.id()
}

#[test]
fn a_killed_runner_ends_unknown_and_its_task_stops_moving() {
    let (_home, store, task) = loopflow_storage::test_fixture::store_with_task();
    let path = store.path().unwrap();
    let conn = Connection::open(&path).unwrap();
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    crate::process::os_process::set_test_machine_booted_at(Some(now - 3_600));
    let own = std::process::id();
    let own_start = crate::process::os_process::process_started_at(own)
        .unwrap()
        .unwrap();
    let dead = exited_pid();
    let run = |id: &str, pid: Option<u32>, os: Option<i64>, at: i64| {
        conn.execute(
            "INSERT INTO run_attempts(lf_process_id,graph,compiled,task_id,started_at,pid,os_started_at)
             VALUES(?1,'code','{}',?2,?3,?4,?5)",
            params![id, task.as_str(), at, pid, os],
        )
        .unwrap();
    };
    let killed = "00000000-0000-4000-8000-000000000001";
    let live = "00000000-0000-4000-8000-000000000002";
    let before_boot = "00000000-0000-4000-8000-000000000003";
    conn.execute(
        "INSERT INTO runs(run_id,task_id,graph,step,run_start,lf_process_id,updated_at)
         VALUES('primary',?1,'{\"name\":\"test\",\"steps\":[]}','start','{\"index\":0}',?2,1)",
        params![task.as_str(), killed],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO run_attempts(run_id,lf_process_id,graph,compiled,task_id,started_at,pid,os_started_at)
         VALUES('primary',?1,'test','{}',?2,?3,?4,?3)",
        params![killed, task.as_str(), now - 5, dead],
    ).unwrap();
    let died = || crate::ops::task::run_recovery::died_run(&store, &task).unwrap();
    // Recorded state waits for retention. Observed state already sees the death.
    assert_eq!(store.task_state(&task).unwrap(), TaskState::Moving);
    assert_eq!(died().unwrap().at, None);
    let state = || {
        crate::ops::machine_state::execution(&store, &task)
            .unwrap()
            .primary_run
            .unwrap()
            .state
    };
    assert_eq!(state(), loopflow_model::contract::RunState::Interrupted);

    run(before_boot, None, None, now - 7_200);
    run(live, Some(own), Some(own_start), now);
    assert_eq!(
        prune(&path, now, super::retention::HistoryRetention::Forever)
            .unwrap()
            .ended_owners,
        2
    );

    let result = |id: &str| {
        conn.query_row(
            "SELECT ended_at,exit_code,error,pid FROM run_attempts WHERE lf_process_id=?1",
            [id],
            |row| {
                Ok((
                    row.get::<_, Option<i64>>(0)?,
                    ExecutionResult::of(
                        row.get(0)?,
                        row.get(1)?,
                        row.get::<_, Option<String>>(2)?.as_deref(),
                    ),
                    row.get::<_, Option<u32>>(3)?,
                ))
            },
        )
        .unwrap()
    };
    assert_eq!(result(killed), (Some(now), ExecutionResult::Unknown, None));
    // A restart bounds when it ended.
    assert_eq!(
        result(before_boot),
        (Some(now - 3_600), ExecutionResult::Unknown, None)
    );
    assert_eq!(result(live), (None, ExecutionResult::Running, Some(own)));
    assert!(died().is_none(), "other live work prevents recovery");
    conn.execute("DELETE FROM run_attempts WHERE lf_process_id=?1", [live])
        .unwrap();
    assert_eq!(store.task_state(&task).unwrap(), TaskState::Idle);
    let death = died().unwrap();
    assert_eq!(death.attempt.as_str(), killed);
    assert_eq!(death.at, Some(now));
    // A later standalone success does not resolve the primary crash.
    conn.execute(
        "INSERT INTO run_attempts(lf_process_id,task_id,graph,compiled,started_at,ended_at,exit_code)
         VALUES(?1,?2,'other',?3,?4,?4,0)",
        params![live, task.as_str(), r#"{"name":"other","steps":[]}"#, now],
    ).unwrap();
    let latest = store.latest_task_graph(&task).unwrap().unwrap();
    assert_eq!(latest.id().as_str(), live);
    let snapshot = crate::ops::task_execution::task_execution(
        &store,
        &store.task(&task).unwrap().unwrap(),
        false,
        Some(&latest),
    )
    .unwrap();
    assert!(snapshot.died.is_some());
    assert_eq!(state(), loopflow_model::contract::RunState::Interrupted);
}

#[test]
fn recovery_leaves_exits_to_spawners_until_the_whole_run_dies() {
    let (_home, store, task) = loopflow_storage::test_fixture::store_with_task();
    let path = store.path().unwrap();
    let conn = Connection::open(&path).unwrap();
    let now = loopflow_storage::rows::now_unix();
    let dead = exited_pid();
    let live = std::process::id();
    let start = crate::process::os_process::process_started_at(live)
        .unwrap()
        .unwrap();
    let settle = || super::retention::settle_dead_runs(&path, now).unwrap();

    store.test_session("session", &crate::session_record::new_artifact_key());
    conn.execute(
        "UPDATE agent_sessions SET agent_process_id='agent',attachment_token='token',
         agent_started_at=1,agent_pid=?1,agent_spawn_state='spawn_requested' WHERE id='session'",
        [dead],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO runs(run_id,task_id,graph,step,run_start,lf_process_id,updated_at)
         VALUES('run',?1,'{}','start','{}','child',1)",
        [task.as_str()],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO run_attempts(run_id,lf_process_id,graph,compiled,started_at,pid,os_started_at)
         VALUES('run','child','code','{}',?1,?2,?1),
               ('run','live','code','{}',?1,?3,?4)",
        params![now, dead, live, start],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO run_steps(run_id,graph_lf_process_id,lf_process_id,node,iterations,started_at,pid,os_started_at)
         VALUES('run','child','killed',0,'[]',?1,?2,?1),
               ('run','child','reserved',1,'[]',?1,NULL,NULL),
               ('run','child','survivor',2,'[]',?1,?3,?4),
               ('run','live','pending',0,'[]',?1,NULL,NULL),
               ('run','live','exited',1,'[]',?1,?2,NULL)",
        params![now, dead, live, start],
    ).unwrap();

    assert_eq!(settle(), 3);
    let mut remaining: Vec<_> = store
        .running_owners()
        .unwrap()
        .into_iter()
        .map(|o| o.id)
        .collect();
    remaining.sort();
    assert_eq!(
        remaining,
        ["agent", "exited", "live", "pending", "survivor"]
    );
    assert_eq!(settle(), 0);
}

#[tokio::test]
async fn a_dead_attempt_reads_stopped_beside_its_replacement_before_recovery() {
    use loopflow_model::id::LfProcessId;
    use loopflow_storage::graph_process::ExecutionStart;
    use loopflow_storage::session::GraphProcessSummaryState::{Current, Stopped};

    let (_home, sqlite, task) = loopflow_storage::test_fixture::store_with_task();
    let killed = LfProcessId::new();
    let replacement = LfProcessId::new();
    for (id, pid) in [(&killed, exited_pid()), (&replacement, std::process::id())] {
        sqlite
            .record_graph(
                id,
                &loopflow_storage::graph::CompiledGraph {
                    name: "proof".into(),
                    steps: vec![],
                },
                Some(&task),
                &ExecutionStart {
                    started_at: time::OffsetDateTime::now_utc().unix_timestamp(),
                    pid: Some(pid),
                    os_started_at: None,
                    caller_session: None,
                },
                None,
                None,
                None,
                None,
            )
            .unwrap();
    }
    let work = super::task_work::task_work(&sqlite, &task, |_| false).unwrap();
    let (overview, details) = super::task_work::task_overview(&sqlite, &task, |_| false).unwrap();
    let store = super::Store::from_sqlite_for_test(sqlite);
    let detail = store.graph_detail(killed.as_str()).await.unwrap().unwrap();
    assert_eq!(detail.entry.ended_at, None);
    assert_eq!(detail.entry.summary.state, Stopped);
    assert_eq!(details[0].entry, detail.entry);
    assert_eq!(overview.graph_processes, work.graph_processes);
    assert_eq!(work.graph_processes[0], detail.entry);
    assert_eq!(work.graph_processes[1].summary.state, Current);
}
