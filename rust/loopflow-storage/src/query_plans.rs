//! Plan the statements a hot path runs the way a Machine's store runs them.
//! A fixture store is small, so a scan there is fast; on a Machine with
//! hundreds of thousands of Session events it is the slowest thing in the turn.
//! Tests trace what a path executes, then plan each statement twice:
//! unanalyzed, as a store runs before its server first measures it, and with
//! `sqlite_stat1` measured on a real store, since `ANALYZE` can steer the
//! planner off an index it would use.

use std::cell::RefCell;

use rusqlite::OptionalExtension;

use super::sqlite::SqliteStore;

/// Tables that grow with every Task, Session, turn, steer or Process.
const GROWING: &[&str] = &[
    "agent_sessions",
    "agent_limit_recoveries",
    "plan_changes",
    "processes",
    "run_attempts",
    "run_steps",
    "runs",
    "session_activity",
    "session_events",
    "session_inputs",
    "session_threads",
    "steer_delivered",
    "steers",
    "workspaces",
    "task_events",
    "work_links",
    "work_local",
    "work_moves",
    "task_ownership",
    "task_primary_sessions",
    "task_retirements",
    "task_auto",
    "task_update_readings",
    "tasks",
    "usage_daily_rollups",
    "usage_hourly_rollups",
    "work_memories",
    "work_settings",
];

/// `sqlite_stat1` as `ANALYZE` measured it on a Machine with 17,536
/// Sessions, 170,688 Processes, 283,304 Session events and 3,362 steers
/// (November 13). Indexes newer than that store's
/// schema were built and analyzed on a copy of it; `steer_delivered` is counted
/// from the rows its migration copies there.
/// `task_checkouts` retains the November 12 measurement of 838 checkouts;
/// `tasks_abandoned` counts that store's 259 abandoned Tasks, and
/// `task_checkouts_parent_pr` its 11 parent PRs;
/// `task_primary_sessions` takes the 319 primaries `tasks_primary_session` counted.
/// `task_auto` counts the 186 marks that store's 174 shipping and 12 stopped
/// Tasks backfill to.
/// `task_ownership` counts November 13's 895 entries over 880 Tasks.
/// `agent_sessions_attached` and `agent_sessions_unended_agent` count
/// November 17's 117 attached Sessions and 17 unended agents of 22,221;
/// `agent_sessions_agent_ended` takes the rest of that store's 17,171 agents.
/// `session_input_provider_thread` counts the 21,078 inputs with a resume
/// reference on November 16's store. `session_input_turn` is estimated from
/// that store's 28,791 `completed` rows over 21,601 inputs: about 19,000
/// inputs with an ended turn, rarely two per Session thread. The other
/// `session_inputs` indexes take November 13's 17,723 inputs over 17,536
/// Sessions; Task and Wave attribution are estimated at the event table's
/// 81 per Task and 201 per Wave.
/// `session_activity` counts November 18's 20,732 readings, one per Session
/// of 22,643, on a store where 37 agents had not ended.
/// The Work name indexes count 58 open names and 14 retired names after the
/// December 4 upgrade.
/// Daily rollup index statistics come from the laptop's December 5 history
/// rehearsal (12,724 buckets). Hourly statistics model 50,000 buckets
/// across the same 65 days until a v5 Machine sample is available.
/// Run statistics are from the December 6 execution-only replay of 1,023
/// saved cursors, 4,186 attempts and 33,879 executed steps. The released copy
/// predates durable breakpoint payloads; the migration test supplies a parked one.
/// `run_steps_session` counts 29,454 linked steps after applying the Session
/// backfill to a copy of the December 7 Machine store's Run steps.
/// Work memory statistics count 271 stored notes on December 6.
/// December 7's copy had three held Works, no non-null provider wait deadlines,
/// and predates `idle_stopped_at` (so `agent_sessions_dormant` is empty).
/// The frozen December 8 Atlas store had 121 open Sessions without an agent exit.
/// On a copy of the December 25 Machine store, all 2,129 Work links were
/// active and 9 repositories accounted for 39,010 plan changes.
const MEASURED: &str = "DELETE FROM sqlite_stat1 WHERE tbl IN (
         'agent_sessions','processes','session_events','session_inputs','tasks','steer_delivered',
         'steer_adapters','projects','waves',
         'repository_plans','steers','plan_changes','work_links',
         'task_retirements','task_checkouts','workspaces','task_primary_sessions','task_auto',
         'task_ownership','task_update_readings','session_activity','usage_daily_rollups','usage_hourly_rollups',
         'run_attempts','run_steps','runs','work_memories','work_local','agent_limit_recoveries');
     INSERT INTO sqlite_stat1(tbl,idx,stat) VALUES
         ('plan_changes','plan_changes_repo','39010 4335 1'),
         ('plan_changes','sqlite_autoindex_plan_changes_1','39010 7802 1'),
         ('work_links','idx_work_links_active_modality','2129 1 1'),
         ('work_links','idx_work_links_external','2129 267 1 1 1'),
         ('work_links','idx_work_links_identifier','2129 267 1'),
         ('work_links','idx_work_links_tracker_kind','2129 1 1 1 1'),
         ('work_links','idx_work_links_work','2129 1'),
         ('work_links','sqlite_autoindex_work_links_1','2129 1'),
         ('work_local','work_local','79 1'),
         ('work_local','work_local_open','79 2'),
         ('work_local','work_local_paused','3 1'),
         ('agent_limit_recoveries','sqlite_autoindex_agent_limit_recoveries_1','1446 1'),
         ('agent_limit_recoveries','agent_limit_recoveries_waiting','0 0'),
         ('run_attempts','run_attempts_carrier','0 0 0 0 0'),
         ('run_attempts','run_attempts_run','4186 1'),
         ('run_attempts','run_attempts_task','3968 5'),
         ('run_attempts','run_attempts_unended','10 2'),
         ('run_attempts','run_attempts_waiting','0 0'),
         ('run_attempts','sqlite_autoindex_run_attempts_1','4186 1'),
         ('run_steps','run_steps_graph','33879 9 1'),
         ('run_steps','run_steps_open_stops','0 0'),
         ('run_steps','run_steps_run','33879 9 1'),
         ('run_steps','run_steps_session','29454 1 1'),
         ('run_steps','run_steps_unended','10 1'),
         ('run_steps','sqlite_autoindex_run_steps_1','33879 1'),
         ('run_steps','sqlite_autoindex_run_steps_2','33879 1'),
         ('runs','runs_carrier','65 1'),
         ('runs','runs_live_primary_unplaced','1 1'),
         ('runs','runs_live_primary_workspace','250 1'),
         ('runs','runs_standing_work','1023 1'),
         ('runs','runs_work','4991 5'),
         ('runs','runs_workspace','1022 1'),
         ('runs','sqlite_autoindex_runs_1','5209 1'),
         ('usage_daily_rollups','usage_daily_rollups_machine_updated','12724 12724 196'),
         ('usage_hourly_rollups','usage_hourly_rollups_machine_updated','50000 50000 770'),
         ('usage_hourly_rollups','usage_hourly_rollups','50000 50000 32 3 2 1'),
         ('usage_hourly_rollups','usage_hourly_rollups_hour_work','50000 32 3'),
         ('usage_hourly_rollups','usage_hourly_rollups_work_hour','50000 50 3'),
         ('usage_daily_rollups','usage_daily_rollups','12724 12724 196 7 2 1'),
         ('usage_daily_rollups','usage_daily_rollups_day_skill_agent','12724 196 11 7'),
         ('usage_daily_rollups','usage_daily_rollups_work_day','12724 13 7'),
         ('agent_sessions','agent_sessions_agent_process','17171 1'),
         ('agent_sessions','agent_sessions_attached','117 1'),
         ('agent_sessions','agent_sessions_unended_agent','17 1'),
         ('agent_sessions','agent_sessions_agent_ended','17150 1'),
         ('agent_sessions','agent_sessions_dormant','0 0'),
         ('agent_sessions','agent_sessions_held_terminal','85 2'),
         ('agent_sessions','agent_sessions_primary_repository','9 1'),
         ('agent_sessions','agent_sessions_primary_wave','15 1'),
         ('agent_sessions','agent_sessions_provider_thread','16361 1'),
         ('agent_sessions','agent_sessions_transport','11691 4'),
         ('agent_sessions','agent_sessions_wave','10438 498'),
         ('agent_sessions','conversation_task_inventory','17206 34 3 1'),
         ('agent_sessions','open_sessions','644 1 1'),
         ('agent_sessions','machine_session_candidates','121 2'),
         ('agent_sessions','session_inventory','17206 401 3 2 1'),
         ('agent_sessions','session_repo_inventory','17206 101 58 1 1 1'),
         ('agent_sessions','sqlite_autoindex_agent_sessions_1','17206 1'),
         ('agent_sessions','sqlite_autoindex_agent_sessions_2','17206 1'),
         ('processes','agent_process_attachment','17979 4'),
         ('processes','agent_process_unfinished','77 1'),
         ('processes','processes_agent_session','18327 1'),
         ('processes','processes_attachment_exit','17586 1'),
         ('processes','processes_completed','170063 2 1'),
         ('processes','processes_cwd','169394 134'),
         ('processes','processes_held_terminal','135 3'),
         ('processes','processes_parent','169394 7 1 1'),
         ('processes','processes_receipt_locator','169394 1'),
         ('processes','processes_recent','169394 2 1'),
         ('processes','processes_trace','169394 81 2 1'),
         ('processes','processes_unfinished','768 2 1'),
         ('processes','processes_unrecorded_ancestry','0 0'),
         ('processes','sqlite_autoindex_processes_1','169394 1'),
         ('projects','idx_projects_wave','63 1'),
         ('projects','idx_projects_wave_updated','63 3 2'),
         ('projects','sqlite_autoindex_projects_1','63 1'),
         ('projects','sqlite_autoindex_projects_2','63 2'),
         ('repository_plans','repository_selected_plan','53 1'),
         ('repository_plans','sqlite_autoindex_repository_plans_1','53 1'),
         ('session_activity','sqlite_autoindex_session_activity_1','20732 1'),
         ('session_inputs','session_input_caller','17360 15'),
         ('session_inputs','sqlite_autoindex_session_inputs_1','17723 1'),
         ('session_inputs','session_input_provider_thread','21078 1'),
         ('session_inputs','session_input_turn','19000 2 1 1'),
         ('session_inputs','session_input_window','17723 1'),
         ('session_inputs','session_input_session','17723 1 1'),
         ('session_inputs','session_input_task','17723 81'),
         ('session_inputs','session_input_wave','17723 201'),
         ('session_inputs','session_input_process','17723 1 1'),
         ('session_events','session_event_input','20942 15 14'),
         ('session_events','session_event_receipt','278035 51 37 20 7 1'),
         ('session_events','session_events_captured_event','197461 8'),
         ('session_events','session_events_history','278035 51 1'),
         ('session_events','session_events_process','64427 4 4'),
         ('session_events','session_events_provider_session','20583 2'),
         ('session_events','session_events_task','159771 81'),
         ('session_events','session_events_turn','278035 51 37 20 1'),
         ('session_events','session_events_wave','112829 201'),
         ('session_events','session_input_membership','17340 2 1 1'),
         ('session_events','session_input_outcome_window','34882 1'),
         ('session_events','session_observation_receipt','176447 41 1'),
         ('session_events','session_process_membership','64427 10 3'),
         ('session_events','session_provider_transitions','3805 1 1'),
         ('session_events','session_turn_events','84228 45 45 3 1 1'),
         ('session_events','session_turn_window','85815 2 1 1 1 1'),
         ('steer_adapters','sqlite_autoindex_steer_adapters_1','13914 1'),
         ('steer_adapters','sqlite_autoindex_steer_adapters_2','13914 1'),
         ('steer_delivered','sqlite_autoindex_steer_delivered_1','42770 6 1'),
         ('steer_delivered','steer_delivered_steer','42770 23'),
         ('steers','sqlite_autoindex_steers_1','3349 1'),
         ('steers','sqlite_autoindex_steers_2','3349 1 1'),
         ('steers','steers_project','1 1'),
         ('steers','steers_repo','0 0'),
         ('steers','steers_session','435 3'),
         ('steers','steers_task','2913 5 1'),
         ('steers','steers_wave','0 0 0'),
         ('task_retirements','sqlite_autoindex_task_retirements_1','258 1'),
         ('task_retirements','task_retirements_unfinished','179 1'),
         ('task_update_readings','sqlite_autoindex_task_update_readings_1','1219 1'),
         ('task_checkouts','sqlite_autoindex_task_checkouts_1','838 1'),
         ('task_checkouts','task_checkouts_worktree','838 1'),
         ('task_checkouts','task_checkouts_root','838 1'),
         ('task_checkouts','task_checkouts_branch','838 2'),
         ('task_checkouts','task_checkouts_parent_pr','11 2'),
         ('task_checkouts','task_checkouts_workspace_id','838 1'),
         ('workspaces','sqlite_autoindex_workspaces_1','1363 1'),
         ('workspaces','workspaces_live_path','967 1'),
         ('workspaces','workspaces_live_root','967 1'),
         ('workspaces','workspaces_live_work_repo','967 1 1'),
         ('workspaces','workspaces_live_branch','967 2'),
         ('workspaces','workspaces_repo_branch','1363 92 2'),
         ('workspaces','workspaces_work','1363 1'),
         ('workspaces','workspaces_stack_parent','11 2'),
         ('workspaces','workspaces_parent_pr','11 2'),
         ('work_memories','work_memories_work_owner','271 68 6 5'),
         ('work_memories','work_memories_repo_id','271 68 1'),
         ('work_memories','work_memories_owner','271 68 46 6 5'),
         ('work_memories','sqlite_autoindex_work_memories_1','271 1'),
         ('task_ownership','idx_task_ownership_task','895 1'),
         ('task_ownership','sqlite_autoindex_task_ownership_1','895 1'),
         ('task_primary_sessions','sqlite_autoindex_task_primary_sessions_1','319 1'),
         ('task_auto','sqlite_autoindex_task_auto_1','186 1'),
         ('task_primary_sessions','sqlite_autoindex_task_primary_sessions_2','319 1'),
         ('tasks','idx_tasks_issue_identifier','1219 1'),
         ('tasks','idx_tasks_project','1219 20 1'),
         ('tasks','idx_tasks_repository','1219 134 22 2'),
         ('tasks','idx_tasks_updated','1219 2'),
         ('tasks','idx_tasks_worktree','1219 10'),
         ('tasks','sqlite_autoindex_tasks_1','1219 1'),
         ('tasks','sqlite_autoindex_tasks_2','1219 1'),
         ('tasks','tasks_abandoned','259 1'),
         ('tasks','tasks_abandoned_checkout','179 179'),
         ('tasks','tasks_branch','1219 10'),
         ('tasks','tasks_checkout_machine','1224 612'),
         ('tasks','tasks_checkout_root','858 401 1'),
         ('tasks','tasks_parent_pr','11 2'),
         ('tasks','tasks_primary_session','319 1'),
         ('tasks','tasks_repository_work_name','72 2 1'),
         ('tasks','tasks_retired_names_by_parent','14 4'),
         ('tasks','tasks_ship_process','168 1'),
         ('tasks','tasks_sibling_work_name','58 2 1'),
         ('waves','idx_waves_active_locator','61 2 2 1'),
         ('waves','idx_waves_parent','61 61'),
         ('waves','idx_waves_superseded_by','0 0'),
         ('waves','sqlite_autoindex_waves_1','63 1'),
         ('waves','waves_project_activation_process','15 1');
     ANALYZE sqlite_schema";

thread_local! {
    static TRACED: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
}

fn trace(event: rusqlite::trace::TraceEvent<'_>) {
    if let rusqlite::trace::TraceEvent::Profile(statement, _) = event {
        TRACED.with(|traced| {
            if let Some(traced) = traced.borrow_mut().as_mut() {
                traced.push(statement.sql().into_owned());
            }
        });
    }
}

/// Every statement `run` executes on `store`'s connection, as prepared, with
/// its parameters unbound. SQLite never folds a parameter into the plan, so
/// `?6 AND …` keeps its index where the literal `0 AND …` would plan as a scan
/// that never runs.
pub fn statements(store: &SqliteStore, run: impl FnOnce()) -> Vec<String> {
    TRACED.with(|traced| *traced.borrow_mut() = Some(Vec::new()));
    store.conn.lock().unwrap().trace_v2(
        rusqlite::trace::TraceEventCodes::SQLITE_TRACE_PROFILE,
        Some(trace),
    );
    run();
    store
        .conn
        .lock()
        .unwrap()
        .trace_v2(rusqlite::trace::TraceEventCodes::empty(), None);
    TRACED.with(|traced| traced.borrow_mut().take().unwrap())
}

/// Run `run` and return its result, failing with the call site of each write
/// transaction it ends on `store`'s connection that took the write lock and
/// changed no row: an `IMMEDIATE` transaction that only read, or an autocommit
/// write that matched nothing. Each one made every other writer on the Machine
/// wait for nothing.
#[track_caller]
pub fn assert_no_empty_writes<R>(store: &SqliteStore, run: impl FnOnce() -> R) -> R {
    let (result, found) = super::write_holds::empty_writes::record(&store.conn, run);
    assert!(
        found.is_empty(),
        "took the write lock and changed nothing:\n  {}",
        found.join("\n  ")
    );
    result
}

/// A partial index over a live subset (open Sessions, unfinished Processes)
/// stays this small because concurrency bounds it; one over history does not.
const LIVE_SUBSET_ROWS: i64 = 1_000;

fn query_plan(conn: &rusqlite::Connection, sql: &str) -> Vec<String> {
    let mut explain = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
    // Lookups planned from the schema keep their `?` placeholders.
    let unbound = vec![rusqlite::types::Null; explain.parameter_count()];
    explain
        .query_map(rusqlite::params_from_iter(unbound), |row| {
            row.get::<_, String>(3)
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap()
}

/// Each plan step of `statements` that scans a growing table, unanalyzed and
/// then measured. Walking a partial index counts as a scan once the index
/// holds `LIVE_SUBSET_ROWS` in the measured statistics. Leaves `store`
/// analyzed.
pub fn growing_scans(store: &SqliteStore, statements: &[String]) -> Vec<String> {
    let conn = store.conn.lock().unwrap();
    let plan = |stats: &'static str| {
        let mut steps = Vec::new();
        for sql in statements {
            let keyword = sql.split_whitespace().next().unwrap_or("");
            if !["SELECT", "WITH", "INSERT", "UPDATE", "DELETE", "REPLACE"]
                .contains(&keyword.to_ascii_uppercase().as_str())
            {
                continue;
            }
            // Plans name a table by its alias: `steers p` scans as `SCAN p`.
            let words: Vec<&str> = sql
                .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                .filter(|word| !word.is_empty())
                .collect();
            let mut growing: Vec<&str> = GROWING.to_vec();
            for (at, word) in words.iter().enumerate() {
                if GROWING.contains(word) {
                    let alias = match words.get(at + 1) {
                        Some(&"AS") => words.get(at + 2),
                        alias => alias,
                    };
                    growing.extend(alias);
                }
            }
            for detail in query_plan(&conn, sql) {
                let table = detail
                    .strip_prefix("SCAN ")
                    .and_then(|rest| rest.split_whitespace().next());
                if table.is_some_and(|table| growing.contains(&table)) {
                    steps.push((stats, detail, sql));
                }
            }
        }
        steps
    };
    let mut steps = plan("unanalyzed");
    conn.execute_batch("ANALYZE main").unwrap();
    conn.execute_batch(MEASURED).unwrap();
    steps.extend(plan("analyzed"));
    // An index's size is a property of the data, so both passes judge a walk
    // by the measured statistics.
    let partial_rows = |index: &str| -> Option<i64> {
        conn.query_row(
            "SELECT CAST(s.stat AS INTEGER) FROM sqlite_master m
             JOIN sqlite_stat1 s ON s.idx = m.name
             WHERE m.type = 'index' AND m.name = ?1 AND m.sql LIKE '% WHERE %'",
            [index],
            |row| row.get(0),
        )
        .optional()
        .unwrap()
    };
    steps
        .into_iter()
        .filter_map(|(stats, detail, sql)| {
            let index = detail
                .split_whitespace()
                .skip_while(|word| *word != "INDEX")
                .nth(1);
            match index.and_then(partial_rows) {
                Some(rows) if rows < LIVE_SUBSET_ROWS => None,
                Some(rows) => Some(format!(
                    "{stats}: {detail} ({rows} rows measured)\n  in {sql}"
                )),
                None => Some(format!("{stats}: {detail}\n  in {sql}")),
            }
        })
        .collect()
}

/// The lookup SQLite runs for each foreign key whose child table grows when a
/// parent row is deleted or its key changes. `EXPLAIN QUERY PLAN` never shows
/// it, so the schema supplies it.
pub fn foreign_key_lookups(store: &SqliteStore) -> Vec<String> {
    let conn = store.conn.lock().unwrap();
    let mut keys = conn
        .prepare(
            "SELECT k.\"table\", group_concat(k.\"from\" || ' = ?', ' AND ')
             FROM pragma_foreign_key_list(?1) k GROUP BY k.id ORDER BY k.id",
        )
        .unwrap();
    GROWING
        .iter()
        .flat_map(|child| {
            keys.query_map([child], |row| {
                Ok(format!(
                    "SELECT 1 FROM {child} WHERE {} -- foreign key to {}",
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(0)?,
                ))
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
        })
        .collect()
}

#[cfg(test)]
mod tests {

    use super::{
        assert_no_empty_writes, foreign_key_lookups, growing_scans, statements, GROWING, MEASURED,
    };
    use crate::sqlite::{SqliteStore, ViewerHold};
    use crate::work::task::NewTask;
    use crate::write_holds::empty_writes;

    use loopflow_model::id::WorkId;

    fn take_the_lock_for_nothing(store: &SqliteStore) {
        let mut conn = store.conn.lock().unwrap();
        let tx = conn.transaction().unwrap();
        tx.query_row("SELECT count(*) FROM probe", [], |row| row.get::<_, i64>(0))
            .unwrap();
        drop(tx);
        conn.transaction().unwrap().commit().unwrap();
        conn.execute("UPDATE probe SET x=2 WHERE x=0", []).unwrap();
    }

    #[test]
    fn a_write_that_changes_nothing_is_reported_and_a_read_is_not() {
        let home = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&home.path().join("loopflow.db")).unwrap();
        store
            .conn
            .lock()
            .unwrap()
            .execute_batch("CREATE TABLE probe(x); INSERT INTO probe VALUES (1);")
            .unwrap();

        let ((), found) = empty_writes::record(&store.conn, || take_the_lock_for_nothing(&store));
        assert_eq!(found.len(), 3, "{found:?}");
        assert!(
            found
                .iter()
                .all(|site| site.ends_with("::take_the_lock_for_nothing")),
            "{found:?}"
        );

        assert_no_empty_writes(&store, || {
            let mut conn = store.conn.lock().unwrap();
            conn.execute_batch("BEGIN DEFERRED; SELECT count(*) FROM probe; ROLLBACK;")
                .unwrap();
            let savepoint = conn.savepoint().unwrap();
            savepoint
                .query_row("SELECT count(*) FROM probe", [], |row| row.get::<_, i64>(0))
                .unwrap();
            savepoint.commit().unwrap();
            let tx = conn.transaction().unwrap();
            tx.execute("UPDATE probe SET x=2 WHERE x=1", []).unwrap();
            tx.commit().unwrap();
        });
    }

    /// A Machine's retirement sweep and its viewers' polls.
    use crate::test_fixture::retirement as fixture;

    #[test]
    fn retirement_sweeps_and_viewer_polls_plan_by_index() {
        let (_home, store, task, viewer) = fixture();
        let traced = assert_no_empty_writes(&store, || {
            statements(&store, || {
                assert!(store.pending_retirements().unwrap().contains(&task));
                let workspaces = store.live_workspace_facts(Some(&task)).unwrap();
                assert_eq!(workspaces[0].retirement.as_ref().unwrap().due_at, Some(100));
                store.task_viewer_holds(&task).unwrap();
                store.terminal_viewer_hold(&viewer).unwrap();
                store
                    .record_viewer_hold(&viewer, Some(ViewerHold::Viewed(200)))
                    .unwrap();
                store
                    .record_viewer_hold(&viewer, Some(ViewerHold::Viewed(200)))
                    .unwrap();
                store
                    .record_viewer_hold(&viewer, Some(ViewerHold::Absent(300)))
                    .unwrap();
            })
        });
        let scans = growing_scans(&store, &traced);
        assert!(scans.is_empty(), "{}", scans.join("\n"));
    }

    #[test]
    fn an_unchanged_viewer_poll_does_not_wait_for_another_write() {
        let (home, store, task, viewer) = fixture();
        store
            .record_viewer_hold(&viewer, Some(ViewerHold::Viewed(200)))
            .unwrap();
        store
            .conn
            .lock()
            .unwrap()
            .busy_timeout(std::time::Duration::from_millis(50))
            .unwrap();
        let writer = rusqlite::Connection::open(home.path().join("loopflow.db")).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        store
            .record_viewer_hold(&viewer, Some(ViewerHold::Viewed(200)))
            .unwrap();
        // A changed hold needs the write lock.
        assert!(store
            .record_viewer_hold(&viewer, Some(ViewerHold::Absent(300)))
            .is_err());
        writer.execute_batch("ROLLBACK").unwrap();
        store
            .record_viewer_hold(&viewer, Some(ViewerHold::Absent(300)))
            .unwrap();
        let due: Option<i64> = store
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT due_at FROM task_retirements WHERE task_id=?1",
                [task.as_str()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            due, None,
            "viewing reset the deadline and absence keeps it reset"
        );
    }

    #[test]
    fn session_summaries_seek_the_closest_workspace_once() {
        let (_home, store, _, _) = fixture();
        let inputs = store.session_projection_inputs(1, None).unwrap();
        let projection = crate::sqlite::sessions::SessionProjection::empty(1);
        let traced = statements(&store, || {
            store
                .projected_session_summary("viewed", &inputs, &projection)
                .unwrap()
                .unwrap();
            store
                .projected_session_summaries(
                    &crate::session::SessionFilter {
                        after: Some(String::new()),
                        limit: 20,
                        ..Default::default()
                    },
                    &inputs,
                    &projection,
                )
                .unwrap()
                .unwrap();
        });
        let queries: Vec<_> = traced
            .into_iter()
            .filter(|sql| sql.contains("WITH page AS MATERIALIZED"))
            .collect();
        assert_eq!(queries.len(), 2);
        let scans = growing_scans(&store, &queries);
        assert!(scans.is_empty(), "{}", scans.join("\n"));
        let conn = store.conn.lock().unwrap();
        for query in queries {
            let plan = super::query_plan(&conn, &query);
            for seek in [
                "workspaces_live_path (path=?)",
                "sqlite_autoindex_workspaces_1 (id=?)",
            ] {
                assert_eq!(
                    plan.iter().filter(|line| line.contains(seek)).count(),
                    1,
                    "{plan:?}"
                );
            }
        }
    }

    #[test]
    fn session_inventory_seeks_owners_before_paging() {
        let (_home, store, task, _) = crate::test_fixture::task();
        let repo = WorkId::from(task.repository_id);
        let inputs = store.session_projection_inputs(1, None).unwrap();
        let projection = crate::sqlite::sessions::SessionProjection::empty(1);
        let traced = statements(&store, || {
            for orphan in [false, true] {
                for headless in [false, true] {
                    for after in [None, Some(String::new())] {
                        let filter = crate::session::SessionFilter {
                            orphan,
                            work: (!orphan).then(|| repo.clone()),
                            headless,
                            after,
                            limit: 20,
                            ..Default::default()
                        };
                        store
                            .projected_session_summaries(&filter, &inputs, &projection)
                            .unwrap()
                            .unwrap();
                    }
                }
            }
        });
        let scans = growing_scans(&store, &traced);
        assert!(scans.is_empty(), "{}", scans.join("\n"));
    }

    #[test]
    fn machine_sessions_plan_over_candidates_and_seek_by_work() {
        let (_home, store, task, _viewer) = fixture();
        let traced = statements(&store, || {
            assert_no_empty_writes(&store, || {
                store.machine_sessions(None).unwrap();
                store.machine_sessions(Some(&task)).unwrap();
            });
        });
        let scans = growing_scans(&store, &traced);
        assert!(scans.is_empty(), "{}", scans.join("\n"));
        let conn = store.conn.lock().unwrap();
        let scoped = traced
            .iter()
            .find(|sql| sql.contains("work_id=?1"))
            .unwrap();
        assert_session_seeks(&super::query_plan(&conn, scoped));
    }

    #[test]
    fn work_review_seeks_sessions_in_the_subtree() {
        let (_home, store, task, _viewer) = fixture();
        let traced = statements(&store, || {
            store
                .work_review(None, None, task.as_str(), None, None)
                .unwrap()
                .unwrap();
        });
        let scans = growing_scans(&store, &traced);
        assert!(scans.is_empty(), "{}", scans.join("\n"));
        let conn = store.conn.lock().unwrap();
        let workspaces = traced
            .iter()
            .find(|sql| sql.contains("machine_session_candidates"))
            .unwrap();
        assert_session_seeks(&super::query_plan(&conn, workspaces));
    }

    fn assert_session_seeks(plan: &[String]) {
        for (seek, count) in [
            ("SEARCH ws USING INDEX workspaces_live_path (path=?)", 3),
            ("SEARCH s USING INDEX machine_session_candidates", 2),
        ] {
            assert_eq!(
                plan.iter().filter(|line| line.contains(seek)).count(),
                count,
                "{seek}: {plan:?}"
            );
        }
        assert!(
            plan.iter()
                .any(|line| line.contains("repository_selected_plan (repo=?)")),
            "{plan:?}"
        );
    }

    #[test]
    fn session_lookups_and_steer_reads_plan_by_index() {
        let (_home, store, task, _viewer) = fixture();
        store.test_graph("build", "/repo.task", &[("gate", None)], None);
        // A Machine's worth of Sessions, past holders and unrelated steers.
        for other in 0..20 {
            store.test_session(
                &format!("other-{other}"),
                &crate::session_record::new_artifact_key(),
            );
        }
        store
            .conn
            .lock()
            .unwrap()
            .execute_batch(
                "INSERT INTO steers(id,session_id,source,revision,author,text,created_at)
                 WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i+1 FROM n WHERE i<2999)
                 SELECT lower(hex(randomblob(16))),'other-'||(i%20),'fixture:'||i,'1',
                     '{\"kind\":\"named\",\"id\":\"Fixture author\"}','OTHER',unixepoch() FROM n;
                 INSERT INTO agent_sessions(id,title,title_source,created_at,cwd,input_published)
                 WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<10000)
                 SELECT 'past-'||i,'Past Session','human',1,'/elsewhere',1 FROM n;
                 INSERT INTO held_terminals(id,holder_build,created_at,ended_at)
                 SELECT id,'build',1,2 FROM agent_sessions WHERE id LIKE 'past-%'",
            )
            .unwrap();
        let steer = store
            .save_session_steer(
                "viewed",
                "person",
                "Look here",
                crate::steer::SteerDeliveryMode::Immediate,
            )
            .unwrap();
        let traced = assert_no_empty_writes(&store, || {
            statements(&store, || {
                assert_eq!(store.task_graphs(&task).unwrap().len(), 1);
                store
                    .sessions_for_agent_session(&loopflow_model::id::AgentSessionId::from("thread"))
                    .unwrap();
                store
                    .sessions_of_provider_threads([("codex", "thread")])
                    .unwrap();
                assert!(matches!(
                    store.resolve_history_input("missing-capture"),
                    Err(crate::StoreError::NotFound)
                ));
                store.wake_revisions().unwrap();
                store.idle_conversation_candidates(None).unwrap();
                store.open_conversation_candidates().unwrap();
                store.idle_conversation_candidates(Some("viewed")).unwrap();
                assert!(store.has_steers_to_wake("viewed", true).unwrap());
                store.session_steers("viewed", 0, 10).unwrap();
                assert!(store.session_steer_waiter("viewed").unwrap().named());
                assert_eq!(store.steer_recipients(&steer.id).unwrap().readers.len(), 1);
                assert!(store.saved_steer(&steer.id).unwrap().is_some());
                store.session_steer_source("viewed", &steer.id).unwrap();
            })
        });
        let scans = growing_scans(&store, &traced);
        assert!(scans.is_empty(), "{}", scans.join("\n"));
    }

    // Every save runs a pass: its creation check and queue read plan by index,
    // and a check that finds nothing takes no write lock.
    #[test]
    fn a_tracker_pass_reads_its_queue_by_index() {
        let (_home, store, _task, _viewer) = fixture();
        let traced = assert_no_empty_writes(&store, || {
            statements(&store, || {
                store
                    .enqueue_tracker_creations(
                        "/elsewhere",
                        crate::planning_sync::TrackerKind::Linear,
                    )
                    .unwrap();
                store.unconfirmed_tracker_actions("/elsewhere").unwrap();
                store
                    .tracker_actions_for(&crate::sqlite::tracker_actions::ActionOwner::Project(
                        loopflow_model::id::WorkId::new(),
                    ))
                    .unwrap();
            })
        });
        let scans = growing_scans(&store, &traced);
        assert!(scans.is_empty(), "{}", scans.join("\n"));
    }

    #[test]
    fn rebound_checkout_reads_by_index() {
        let (_home, store, task, _) = crate::test_fixture::task();
        store.seed_unplaced_task(&task);
        let path = store.repository_path(&task.repository_id).unwrap().unwrap();
        crate::test_fixture::rebind_repository(&store, &path);
        let traced = statements(&store, || {
            for scope in [None, Some(task.wave_id.as_ref().unwrap().as_str())] {
                assert!(store
                    .work_history_scope(&path, scope, None)
                    .unwrap()
                    .contains(Some(task.id.as_str()), None, None));
                assert!(!store
                    .work_list(
                        &path,
                        &crate::sqlite::work_tree::WorkListQuery {
                            scope,
                            ..Default::default()
                        }
                    )
                    .unwrap()
                    .is_empty());
            }
            store.open_workspace_tasks(&path, None).unwrap();
            assert!(store
                .roadmap_work(Some(&path))
                .unwrap()
                .iter()
                .any(|row| row.id == task.id));
        });
        let scans = growing_scans(&store, &traced);
        assert!(scans.is_empty(), "{}", scans.join("\n"));
    }

    #[test]
    fn a_wave_lists_tasks_and_sessions_by_index() {
        let (_home, store, task, _) = crate::test_fixture::task();
        let wave = task.wave_id.as_ref().unwrap();
        let traced = statements(&store, || {
            store.open_task_count(wave).unwrap();
            store.task_ids_in_wave(wave).unwrap();
            store
                .work_list(
                    &store.repository_path(&task.repository_id).unwrap().unwrap(),
                    &crate::sqlite::work_tree::WorkListQuery {
                        scope: Some(wave.as_str()),
                        ..Default::default()
                    },
                )
                .unwrap();
            store
                .projected_sessions(
                    &crate::session::SessionFilter {
                        wave: Some(wave.clone()),
                        ..Default::default()
                    },
                    None,
                    1,
                    "[]",
                )
                .unwrap();
        });
        // The list also names every Task once to disambiguate short IDs.
        let traced = traced
            .into_iter()
            .filter(|sql| sql.contains("p.wave_id") || sql.contains("subtree"))
            .collect::<Vec<_>>();
        let scans = growing_scans(&store, &traced);
        assert!(scans.is_empty(), "{}", scans.join("\n"));
    }

    #[test]
    fn auto_reads_and_writes_plan_by_index() {
        let (_home, store, _task, _viewer) = fixture();
        let task = WorkId::new();
        store
            .create_task(&NewTask {
                parent_task_id: None,
                id: task.clone(),
                repository_id: crate::test_fixture::repository(&store, "/repo"),
                project_id: None,
                title: "Ship".into(),
                description: String::new(),
                due_date: None,
            })
            .unwrap();
        let mark = crate::sqlite::Auto {
            state: crate::sqlite::AutoState::On,
            at: 1,
            by: crate::process::Starter::Person { name: None },
        };
        let traced = statements(&store, || {
            store.set_task_auto(&task, &mark, true).unwrap();
            store.task_auto(&task).unwrap();
            store.task_state(&task).unwrap();
        });
        let scans = growing_scans(&store, &traced);
        assert!(scans.is_empty(), "{}", scans.join("\n"));
    }

    #[test]
    fn landing_repair_reads_seek_by_checkout_and_pr() {
        let (_home, store, task, _viewer) = fixture();
        let traced = statements(&store, || {
            for task in [None, Some(&task)] {
                store
                    .task_and_checkout_open_work(task, Some(std::path::Path::new("/repo")))
                    .unwrap();
            }
            store.pr_session_repairs("repo", 1).unwrap();
            store.pr_repair_lifetimes("repo", 1).unwrap();
            store
                .repair_landing_for_caller(
                    &loopflow_model::id::LfProcessId::new(),
                    &"session".into(),
                )
                .unwrap();
        });
        let scans = growing_scans(&store, &traced);
        assert!(scans.is_empty(), "{}", scans.join("\n"));
    }

    #[test]
    fn task_workspace_selectors_resolve_by_index() {
        let (_home, store, task, _viewer) = fixture();
        let repository = store.task(&task).unwrap().unwrap().repository_id;
        let traced = statements(&store, || {
            let workspace = store
                .live_task_workspace(&task, &repository)
                .unwrap()
                .unwrap();
            assert_eq!(workspace.work_id.as_ref(), Some(&task));
            assert_eq!(store.work_repository_id(&task).unwrap(), Some(repository));
            assert_eq!(
                store.resolve_task_id(task.as_str(), None).unwrap(),
                Some(task)
            );
        });
        let scans = growing_scans(&store, &traced);
        assert!(scans.is_empty(), "{}", scans.join("\n"));
    }

    #[test]
    fn a_move_in_flight_reads_its_row_and_the_ownership_log_by_index() {
        let (_home, store, task, _viewer) = fixture();
        let mini = loopflow_model::durable::MachineId::new();
        let facts = crate::test_fixture::ownership(&store, store.task_scope(&task).unwrap());
        assert!(store
            .begin_task_move_prepared(&task, &mini, &facts)
            .unwrap()
            .is_some());
        let traced = statements(&store, || {
            assert!(store.task_is_leaving(&task).unwrap());
            store.record_move_sent(&task, "{}").unwrap();
            assert!(!store.task_is_leaving(&task).unwrap());
            let moving = store.task_move_in_flight(&task).unwrap().unwrap();
            let receipt = crate::sqlite::work_moves::ArrivalReceipt {
                move_id: moving.move_id,
                work_id: task.clone(),
                from_machine_id: store.saved_local_machine().unwrap().id,
                to_machine_id: mini.clone(),
                at: 1,
            };
            assert!(store.record_move_arrived(&receipt).unwrap());
            assert_eq!(store.task_arrival_on(&task, &mini).unwrap(), Some(receipt));
        });
        let scans = growing_scans(&store, &traced);
        assert!(scans.is_empty(), "{}", scans.join("\n"));
    }

    #[test]
    fn a_steer_read_does_not_wait_for_another_write() {
        let (home, store, _task, _viewer) = fixture();
        let steer = store
            .save_session_steer(
                "viewed",
                "person",
                "Look here",
                crate::steer::SteerDeliveryMode::Immediate,
            )
            .unwrap();
        store
            .conn
            .lock()
            .unwrap()
            .busy_timeout(std::time::Duration::from_millis(50))
            .unwrap();
        let writer = rusqlite::Connection::open(home.path().join("loopflow.db")).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        let page = store.session_steers("viewed", 0, 10).unwrap();
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.pending, 1);
        assert_eq!(
            store.session_steer_source("viewed", &steer.id).unwrap().id,
            steer.id
        );
    }

    fn planning_inputs(store: &SqliteStore, count: usize) -> [NewTask; 2] {
        let repo = crate::test_fixture::repository(store, "/repo");
        let project = crate::test_fixture::project(store, "/repo", "platform");
        let board = project.wave_id.as_str();
        let conn = store.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO work_links(id,repo_id,work_id,domain,provider,external_kind,external_id,created_at,updated_at)
             VALUES('link_project',?1,?2,'tracker','linear','project','platform',1,1)",
            rusqlite::params![repo.as_str(), board],
        ).unwrap();
        if count > 0 {
            conn.execute(
                "WITH RECURSIVE seed(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seed WHERE n<?1)
                 INSERT INTO tasks(id,repository_id,parent_task_id,planning_rank,created_at)
                 SELECT 'task_'||printf('%032x',n),?2,CASE WHEN n%2=0 THEN ?3 ELSE ?2 END,n,1 FROM seed",
                rusqlite::params![count, repo.as_str(), board],
            ).unwrap();
        }
        [None, Some(project.id)].map(|project_id| NewTask {
            id: WorkId::new(),
            repository_id: repo.clone(),
            parent_task_id: None,
            project_id,
            title: "Append".into(),
            description: String::new(),
            due_date: None,
        })
    }

    #[test]
    fn local_planning_writes_read_the_task_by_index() {
        let home = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&home.path().join("loopflow.db")).unwrap();
        let inputs = planning_inputs(&store, 0);
        let traced = statements(&store, || {
            for input in &inputs {
                store.create_task(input).unwrap();
            }
        });
        let rank = traced
            .iter()
            .find(|sql| sql.contains("MAX(planning_rank)"))
            .unwrap();
        let check_seek = || {
            let conn = store.conn.lock().unwrap();
            let plan = super::query_plan(&conn, rank);
            assert!(
                plan.iter().any(|step| step.contains(
                    "SEARCH tasks USING COVERING INDEX tasks_sync_channel_rank (sync_channel=?)"
                )),
                "{plan:?}"
            );
            let mut explain = conn.prepare(&format!("EXPLAIN {rank}")).unwrap();
            let mut rows = explain.query([inputs[0].repository_id.as_str()]).unwrap();
            while let Some(row) = rows.next().unwrap() {
                if row.get::<_, String>(1).unwrap() == "SeekLE" {
                    return;
                }
            }
            panic!("expected a seek to the last rank in the channel");
        };
        check_seek();
        let scans = growing_scans(&store, &traced);
        assert!(scans.is_empty(), "{}", scans.join("\n"));
        check_seek();
    }

    #[test]
    fn local_planning_writes_scale_on_root_and_linked_boards() {
        use crate::instrumentation::testing::{measure, observe};

        let sample = |count: usize| {
            let home = tempfile::tempdir().unwrap();
            let store = crate::test_fixture::open(&home.path().join("db")).unwrap();
            let inputs = planning_inputs(&store, count);
            {
                let conn = store.conn.lock().unwrap();
                conn.execute_batch("ANALYZE main").unwrap();
                observe(&conn);
            }
            inputs.map(|input| {
                // SQLite accumulates VM steps over the lifetime of a prepared statement.
                store.conn.lock().unwrap().flush_prepared_statement_cache();
                let (task, work) = measure(|| store.create_task(&input).unwrap());
                assert!(task.rank as usize > count);
                work
            })
        };
        for (small, large) in sample(20).into_iter().zip(sample(2000)) {
            assert!(small.vm_steps > 0);
            assert_eq!(small.statements, large.statements);
            assert!(
                large.vm_steps <= small.vm_steps * 2,
                "{small:?} -> {large:?}"
            );
        }
    }

    #[test]
    fn a_tasks_children_are_read_by_index() {
        let home = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&home.path().join("loopflow.db")).unwrap();
        let parent = loopflow_model::id::WorkId::new();
        let traced = statements(&store, || {
            assert!(store.task_children(&parent).unwrap().is_empty());
        });
        assert!(traced.iter().any(|sql| sql.contains("parent_task_id")));
        let scans = growing_scans(&store, &traced);
        assert!(scans.is_empty(), "{}", scans.join("\n"));
    }

    #[test]
    fn project_membership_seeks_ancestors_and_descendants_by_index() {
        let (_home, store, _) = crate::test_fixture::store_with_task();
        let inherited = crate::work::ancestry::inherited_project_link("?1", "?2");
        let placement = crate::work::ancestry::placement_subtree("?1", "?2");
        let scans = growing_scans(
            &store,
            &[
                format!("SELECT {inherited}"),
                format!("{placement} SELECT id FROM placement"),
            ],
        );
        assert!(scans.is_empty(), "{}", scans.join("\n"));
    }

    #[test]
    fn work_name_and_link_selectors_resolve_by_index() {
        let (_home, store, task_id) = crate::test_fixture::store_with_task();
        let task = store.task(&task_id).unwrap().expect("fixture task");
        let repo = store
            .repository_path(&task.repository_id)
            .unwrap()
            .expect("fixture repository path");
        let traced = statements(&store, || {
            let _ = store.work_at(&repo, "LOO-999999").unwrap();
            let _ = store.work_at(&repo, "platform/sync").unwrap();
            assert_eq!(
                store.select_work_anywhere(None, None, "PROBE-1").unwrap(),
                Some(task_id.clone())
            );
            assert!(store
                .select_work_anywhere(None, None, "platform/sync")
                .unwrap()
                .is_none());
            let _ = store.work_links(&task_id).unwrap();
            let _ = store.work_settings_for(&[&task_id]).unwrap();
        });
        assert!(
            traced
                .iter()
                .any(|sql| sql.contains("lower(w.short_name)=lower(?2)") && sql.contains("NOT (")),
            "expected ended-name lookup in traced SQL"
        );
        let scans = growing_scans(&store, &traced);
        assert!(scans.is_empty(), "{}", scans.join("\n"));

        // Verify the ended-name pass uses tasks_repository_work_name rather than scanning
        // every row in idx_tasks_repository on bare ticket misses like LOO-999999.
        let ended_sql = traced
            .iter()
            .find(|sql| sql.contains("lower(w.short_name)=lower(?2)") && sql.contains("NOT ("))
            .expect("ended-name lookup");
        let conn = store.conn.lock().unwrap();
        let plan: Vec<String> = conn
            .prepare(&format!("EXPLAIN QUERY PLAN {ended_sql}"))
            .unwrap()
            .query_map(rusqlite::params!["r", "LOO-999999", "r"], |row| row.get(3))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(
            plan.iter()
                .any(|step| step.contains("USING INDEX tasks_repository_work_name")),
            "ended-name lookup missed tasks_repository_work_name:\n{}",
            plan.join("\n")
        );
    }

    #[test]
    fn context_walk_reads_settings_memories_and_workspaces_by_index() {
        let (_home, store, task) = crate::test_fixture::store_with_task();
        store.add_memory(&task, "Task note", "fixture").unwrap();
        let traced = statements(&store, || {
            let walk = store
                .work_context_walk(
                    Some("/repo"),
                    &["LOO-999999", "platform/sync", "PROBE-1"],
                    None,
                )
                .unwrap();
            assert_eq!(walk.matched_selector, Some(2));
            assert_eq!(walk.memories.len(), 1);
            assert_eq!(
                walk.workspace_root.as_deref(),
                Some(std::path::Path::new("/repo.probe"))
            );
            let inspected = store
                .work_context_walk(
                    Some("/repo"),
                    &[],
                    Some(std::path::Path::new("/repo.probe")),
                )
                .unwrap();
            assert_eq!(inspected.nodes.last().unwrap().settings.id, task);
            let _ = store
                .work_context_walk(None, &["org-area", "abcd"], None)
                .unwrap();
        });
        let scans = growing_scans(&store, &traced);
        assert!(scans.is_empty(), "{}", scans.join("\n"));
    }

    #[test]
    fn hub_changes_and_unsent_fields_are_read_by_index() {
        let (_home, store, _task) = crate::test_fixture::store_with_task();
        let conn = store.conn.lock().unwrap();
        let plan = super::query_plan(
            &conn,
            "SELECT r.repo, EXISTS(SELECT 1 FROM plan_unsent u WHERE u.repo=r.repo)
             FROM repository_plans r WHERE r.selected=1",
        );
        assert!(
            plan.iter()
                .any(|step| step.contains("SEARCH u USING PRIMARY KEY (repo=?)")),
            "{plan:?}"
        );
        let plan = super::query_plan(&conn, &crate::sqlite::plan_carriers::BOOTSTRAP_RECORDS);
        assert!(
            plan.iter().any(|step| step.contains("plan_changes_repo")),
            "{plan:?}"
        );
        assert!(
            !plan.iter().any(|step| step.starts_with("SCAN ")),
            "{plan:?}"
        );
        for (sql, index) in [
            (
                "SELECT field FROM plan_unsent WHERE repo='r' AND owner_table='tasks' AND owner_id='t'",
                "PRIMARY KEY",
            ),
            (
                "SELECT DISTINCT owner_table,owner_id FROM plan_unsent WHERE repo='r'
                   AND (owner_table,owner_id)>('tasks','t') ORDER BY owner_table,owner_id",
                "PRIMARY KEY",
            ),
            (
                "SELECT COUNT(*) FROM plan_changes WHERE repo='r' AND seq>0",
                "plan_changes_repo",
            ),
            (
                "SELECT seq,owner_table,owner_id FROM plan_changes WHERE repo='r' AND seq>0 ORDER BY seq",
                "plan_changes_repo",
            ),
            (
                "SELECT seq,page FROM plan_outgoing WHERE repository_id='r' AND hub_id='h' AND page IS NOT NULL",
                "PRIMARY KEY",
            ),
            (
                "SELECT seq,not_taken FROM plan_received WHERE repository_id='r' AND sender_machine='m' AND seq>=1",
                "PRIMARY KEY",
            ),
        ] {
            let plan = super::query_plan(&conn, sql);
            assert!(
                plan.iter().all(|step| step.contains(index)) && !plan.is_empty(),
                "{sql}: {plan:?}"
            );
        }
    }

    #[test]
    fn scans_of_active_links_and_plan_changes_are_flagged() {
        let home = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&home.path().join("loopflow.db")).unwrap();
        let scans = growing_scans(
            &store,
            &[
                "SELECT work_id FROM work_links INDEXED BY idx_work_links_active_modality
                 WHERE unlinked_at IS NULL"
                    .to_owned(),
                "SELECT seq FROM plan_changes".to_owned(),
            ],
        );
        assert!(
            scans
                .iter()
                .any(|scan| scan.contains("SCAN work_links") && scan.contains(" rows measured)")),
            "{scans:?}"
        );
        assert!(
            scans.iter().any(|scan| scan.contains("SCAN plan_changes")),
            "{scans:?}"
        );
    }

    #[test]
    fn a_walk_of_a_large_partial_index_is_a_scan() {
        let home = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&home.path().join("loopflow.db")).unwrap();
        let turns = "SELECT session_id FROM session_events
             WHERE kind IN ('started','usage','completed','output')
             AND json_extract(payload,'$.cwd')='/fixture'";
        let scans = growing_scans(&store, &[turns.to_owned()]);
        assert!(
            scans
                .iter()
                .any(|scan| scan.contains("session_turn_") && scan.contains(" rows measured)")),
            "{}",
            scans.join("\n")
        );
        let live = "SELECT id FROM processes WHERE completed_at IS NULL";
        let scans = growing_scans(&store, &[live.to_owned()]);
        assert!(scans.is_empty(), "{}", scans.join("\n"));
    }

    #[test]
    fn workspace_delivery_uses_partial_indexes_with_a_large_ended_history() {
        use crate::sqlite::workspaces::{
            ATTACH_WORKSPACE_PR, RECORD_WORKSPACE_PR_COPY, RESERVE_WORKSPACE_PR, WORKSPACE_PR,
        };

        let home = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&home.path().join("loopflow.db")).unwrap();
        let repo = crate::test_fixture::repository(&store, "/repo");
        let work = loopflow_model::id::WorkId::new();
        let conn = store.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO tasks(id,repository_id,issue_identifier,created_at) VALUES (?1,?2,'PROOF-1',1)",
            rusqlite::params![work.as_str(), repo.as_str()],
        )
        .unwrap();
        conn.execute(
            "WITH RECURSIVE history(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM history WHERE n<2000)
             INSERT INTO workspaces(id,work_id,repo_id,path,branch,base_commit,slug,created_at,ended_at)
             SELECT 'ws_'||printf('%032x',n),?1,?2,'/repo/slot','branch','commit','slot',n,n
             FROM history",
            rusqlite::params![work.as_str(), repo.as_str()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO workspaces(id,work_id,repo_id,path,branch,base_commit,slug,created_at)
             VALUES ('ws_00000000000000000000000000000000',?1,?2,'/repo/slot','branch','commit','slot',2001)",
            rusqlite::params![work.as_str(), repo.as_str()],
        )
        .unwrap();
        conn.execute_batch(
            "DROP TRIGGER pull_request_placement_insert;
             DROP TRIGGER pull_request_history_no_insert;
             INSERT INTO pull_requests(id,workspace_id,task_id,sequence,slug,branch,base_commit,created_at,updated_at,historical)
             SELECT replace(id,'ws_','pr_'), id, work_id, created_at, slug, branch, base_commit, created_at, created_at, ended_at IS NOT NULL
             FROM workspaces;",
        ).unwrap();
        for analyze in [false, true] {
            if analyze {
                conn.execute_batch("ANALYZE workspaces; ANALYZE pull_requests")
                    .unwrap();
            }
            for (sql, args, index) in [
                (
                    "SELECT id FROM workspaces WHERE path=?1 AND ended_at IS NULL",
                    vec!["/repo/slot"],
                    "workspaces_live_path",
                ),
                (
                    "SELECT id FROM workspaces WHERE work_id=?1 AND repo_id=?2 AND ended_at IS NULL",
                    vec![work.as_str(), repo.as_str()],
                    "workspaces_live_work_repo",
                ),
            ] {
                let plan: String = conn
                    .query_row(&format!("EXPLAIN QUERY PLAN {sql}"), rusqlite::params_from_iter(&args), |r| r.get(3))
                    .unwrap();
                assert!(plan.starts_with("SEARCH") && plan.contains(index), "{plan}");
                let id: String = conn
                    .query_row(sql, rusqlite::params_from_iter(&args), |r| r.get(0))
                    .unwrap();
                assert_eq!(id, "ws_00000000000000000000000000000000");
            }
            for sql in [
                WORKSPACE_PR,
                RESERVE_WORKSPACE_PR,
                ATTACH_WORKSPACE_PR,
                RECORD_WORKSPACE_PR_COPY,
            ] {
                let plan = super::query_plan(&conn, sql);
                assert!(
                    plan.iter()
                        .any(|step| step.starts_with("SEARCH pull_requests")
                            && step.contains("pull_requests_current_workspace")),
                    "{plan:?}"
                );
            }
        }
        assert!(conn.execute(
            "INSERT INTO pull_requests(id,workspace_id,task_id,sequence,slug,branch,base_commit,created_at,updated_at)
             SELECT 'pr_ffffffffffffffffffffffffffffffff',id,work_id,2002,slug,branch,base_commit,1,1 FROM workspaces
             WHERE ended_at IS NULL",
            [],
        ).is_err(), "an unpublished intent already owns the Workspace");
        assert!(conn
            .execute(
                "INSERT INTO workspaces(id,work_id,repo_id,path,branch,base_commit,slug,created_at)
                 VALUES ('ws_ffffffffffffffffffffffffffffffff',?1,?2,'/repo/another','branch','commit','another',2002)",
                rusqlite::params![work.as_str(), repo.as_str()],
            )
            .is_err());
    }

    #[test]
    fn every_partial_index_on_a_growing_table_is_measured() {
        let home = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&home.path().join("loopflow.db")).unwrap();
        let conn = store.conn.lock().unwrap();
        conn.execute_batch("ANALYZE main; DELETE FROM sqlite_stat1;")
            .unwrap();
        conn.execute_batch(MEASURED).unwrap();
        let unmeasured: Vec<String> = conn
            .prepare(
                "SELECT m.tbl_name || '.' || m.name FROM sqlite_master m
                 WHERE m.type = 'index' AND m.sql LIKE '% WHERE %'
                     AND m.tbl_name IN (SELECT value FROM json_each(?1))
                     AND m.name NOT IN (SELECT idx FROM sqlite_stat1 WHERE idx IS NOT NULL)
                 ORDER BY 1",
            )
            .unwrap()
            .query_map([serde_json::to_string(GROWING).unwrap()], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert!(
            unmeasured.is_empty(),
            "copy each index's sqlite_stat1 row from a Machine store into MEASURED: {}",
            unmeasured.join(", ")
        );
    }

    #[test]
    fn every_measured_row_names_an_index() {
        // SQLite reads a row for a missing index as the table's row count, so a
        // dropped index's row makes its table look tiny to every plan.
        let home = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&home.path().join("loopflow.db")).unwrap();
        let conn = store.conn.lock().unwrap();
        conn.execute_batch("ANALYZE main; DELETE FROM sqlite_stat1;")
            .unwrap();
        conn.execute_batch(MEASURED).unwrap();
        let stale: Vec<String> = conn
            .prepare(
                "SELECT s.tbl || '.' || s.idx FROM sqlite_stat1 s
                 WHERE s.idx IS NOT NULL AND s.idx != s.tbl
                     AND NOT EXISTS (SELECT 1 FROM sqlite_master m
                                     WHERE m.type = 'index' AND m.name = s.idx)
                 ORDER BY 1",
            )
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert!(
            stale.is_empty(),
            "MEASURED names indexes the schema no longer has: {}",
            stale.join(", ")
        );
    }

    #[test]
    fn foreign_key_children_on_growing_tables_are_indexed() {
        let home = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&home.path().join("loopflow.db")).unwrap();
        let lookups = foreign_key_lookups(&store);
        assert!(lookups
            .iter()
            .any(|lookup| lookup.contains("FROM processes WHERE agent_session_id = ?")));
        let scans = growing_scans(&store, &lookups);
        assert!(scans.is_empty(), "{}", scans.join("\n"));
    }
}
