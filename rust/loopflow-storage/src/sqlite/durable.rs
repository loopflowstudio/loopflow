use crate::steer::Steer;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use time::OffsetDateTime;

use crate::child::ChildRef;
use crate::execution::{AbandonReceipt, TaskState};
use crate::rows::now_unix;
use crate::work::task::TaskEventKind;
use crate::{StoreError, StoreResult};
use loopflow_model::durable::{MachineId, WorkRef, WorkStatus};
use loopflow_model::id::{WaveId, WorkId};

use super::SqliteStore;

impl SqliteStore {
    /// An explicit run can take up a settled hold.
    pub fn require_task_run(&self, task: &WorkId) -> StoreResult<()> {
        let mut connection = self.conn.lock().expect("store mutex poisoned");
        let conn = connection.savepoint()?;
        super::task_pause::require_settled_in(&conn, task)?;
        require_task_ready_in(&conn, task)
    }

    pub fn task_issue_identifier(&self, external_issue_id: &str) -> StoreResult<Option<String>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let conn = conn.savepoint()?;
        let id = conn
            .query_row(
                "SELECT id FROM tasks WHERE external_issue_id=?1",
                [external_issue_id],
                |row| row.get::<_, WorkId>(0),
            )
            .optional()?;
        id.map(|id| super::children::short_task_id(&conn, &id))
            .transpose()
            .map(Option::flatten)
    }

    /// The name teammates see for this Machine, when it is public.
    pub fn local_public_name(&self) -> StoreResult<Option<String>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        local_public_name_in(&conn)
    }

    /// Make this Machine public under `name`, or private again with `None`.
    pub fn set_local_public_name(&self, name: Option<&str>) -> StoreResult<()> {
        let name = name.map(str::trim);
        if name == Some("") {
            return Err(StoreError::InvalidData(
                "a public Machine name cannot be empty".into(),
            ));
        }
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "UPDATE machines SET public_name=?1 WHERE is_local=1 AND public_name IS NOT ?1",
            [name],
        )?;
        Ok(())
    }

    pub fn register_machine(&self, machine_id: &MachineId) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "INSERT INTO machines(id,is_local,created_at,observed_at) VALUES(?1,0,?2,?2)
             ON CONFLICT(id) DO UPDATE SET observed_at=excluded.observed_at",
            params![machine_id.as_str(), now_unix()],
        )?;
        Ok(())
    }

    pub fn saved_machine(&self, machine_id: &MachineId) -> StoreResult<Option<SavedMachine>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        map_machine_by_id(&conn, machine_id)
    }

    pub fn saved_machines(&self) -> StoreResult<Vec<SavedMachine>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut query = conn.prepare_cached(
            "SELECT id,is_local,created_at,observed_at FROM machines ORDER BY id",
        )?;
        let rows = query
            .query_map([], |row| {
                Ok(SavedMachine {
                    id: MachineId::from_raw(row.get::<_, String>(0)?),
                    local: row.get(1)?,
                    created_at: row.get(2)?,
                    observed_at: row.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn saved_local_machine(&self) -> StoreResult<SavedMachine> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        map_local_machine(&conn)
    }

    pub fn abandon(&self, work: &WorkRef, reason: &str) -> StoreResult<AbandonReceipt> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let receipt = abandon_in(&tx, work, reason)?;
        tx.commit()?;
        Ok(receipt)
    }

    pub fn work_status(&self, work: &WorkRef) -> StoreResult<WorkStatus> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        work_status_in(&conn, work)
    }

    pub fn task_state(&self, task: &WorkId) -> StoreResult<TaskState> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        task_state_in(&conn, task)
    }

    pub fn work_for_child(&self, target: &ChildRef) -> StoreResult<WorkRef> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        work_for_child_in(&conn, target)
    }

    pub fn task_steers(&self, task_id: &WorkId) -> StoreResult<Vec<Steer>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut query = conn.prepare(&format!(
            "SELECT {} FROM steers p WHERE task_id=?1 ORDER BY seq",
            super::steers::COLUMNS
        ))?;
        let steers = query
            .query_map([task_id.as_str()], super::steers::read_steer)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(steers)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn save_steer(
        &self,
        work: &WorkRef,
        author: &loopflow_model::durable::Author,
        text: &str,
    ) -> StoreResult<Steer> {
        use crate::steer::{SteerDeliveryMode, SteerMessage, SteerOwner};

        let WorkRef::Task(task) = work else {
            return Err(StoreError::InvalidData(
                "only Tasks take test steers".into(),
            ));
        };
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction()?;
        let steer = SteerOwner::Task(task.clone()).save(
            &tx,
            &uuid::Uuid::new_v4().to_string(),
            "1",
            author,
            SteerMessage::unkeyed(text, SteerDeliveryMode::Immediate),
        )?;
        tx.commit()?;
        Ok(steer)
    }

    /// Append a Task interrupt. A live run ends its current turn when it sees
    /// an interrupt newer than its launch cursor.
    pub fn append_interrupt(&self, task: &WorkId) -> StoreResult<i64> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        require_ready_work(&tx, &WorkRef::Task(task.clone()))?;
        let id = super::children::insert_task_event_in(&tx, task, &TaskEventKind::Interrupt)?.id;
        tx.commit()?;
        Ok(id)
    }

    /// Pause stops Graphs. An explicit interrupt also reaches standalone Task turns.
    pub fn task_graph_stopped_since(&self, task: &WorkId, cursor: i64) -> StoreResult<bool> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM task_events WHERE task_id=?1 AND id>?2
             AND json_extract(kind_json, '$.kind') IN ('interrupt','paused'))",
            params![task.as_str(), cursor],
            |row| row.get(0),
        )?)
    }

    /// The id of the newest interrupt request on the Task, or 0 when there is
    /// none. A run stamps this at launch and re-reads it; a higher value means a
    /// new interrupt to act on.
    pub fn latest_interrupt_id(&self, task: &WorkId) -> StoreResult<i64> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.query_row(
            "SELECT COALESCE(MAX(id), 0) FROM task_events
             WHERE task_id=?1 AND json_extract(kind_json, '$.kind')='interrupt'",
            [task.as_str()],
            |row| row.get(0),
        )
        .map_err(StoreError::from)
    }
}

pub(super) fn local_public_name_in(conn: &Connection) -> StoreResult<Option<String>> {
    conn.query_row(
        "SELECT public_name FROM machines WHERE is_local=1",
        [],
        |row| row.get(0),
    )
    .map_err(Into::into)
}

/// The saved Machine identity and observation times; routes and labels are configuration.
#[derive(Debug, Clone)]
pub struct SavedMachine {
    pub id: MachineId,
    pub local: bool,
    pub created_at: i64,
    pub observed_at: i64,
}

pub(super) fn map_local_machine(conn: &Connection) -> StoreResult<SavedMachine> {
    let id: String = conn.query_row("SELECT id FROM machines WHERE is_local=1", [], |row| {
        row.get(0)
    })?;
    map_machine_by_id(conn, &MachineId::from_raw(id))?.ok_or(StoreError::NotFound)
}

pub(super) fn map_machine_by_id(
    conn: &Connection,
    machine_id: &MachineId,
) -> StoreResult<Option<SavedMachine>> {
    Ok(conn
        .query_row(
            "SELECT is_local,created_at,observed_at FROM machines WHERE id=?1",
            [machine_id.as_str()],
            |row| {
                Ok(SavedMachine {
                    id: machine_id.clone(),
                    local: row.get(0)?,
                    created_at: row.get(1)?,
                    observed_at: row.get(2)?,
                })
            },
        )
        .optional()?)
}

/// Completion and abandonment are durable. An open Task's state follows
/// what it is doing: a Graph attempt or launched step remains open. The auto setting says whether a run passes
/// breakpoints; state never reads it.
/// A Task with neither a checkout nor a Graph taken up is unstarted; creation
/// admits a Graph before setup makes the checkout.
pub(crate) fn task_state_sql(t: &str) -> String {
    format!(
        "CASE WHEN {t}.abandoned_at IS NOT NULL THEN 'abandoned' \
         WHEN {done} THEN 'done' \
         WHEN EXISTS(SELECT 1 FROM work_local p WHERE p.work_id={t}.id AND p.paused_at IS NOT NULL) THEN 'idle' \
         WHEN EXISTS({open_graphs}) \
         THEN 'moving' \
         WHEN EXISTS(SELECT 1 FROM primary_runs tg WHERE tg.task_id={t}.id \
             AND tg.lf_process_id IS NULL AND tg.step NOT IN ('start','end')) THEN 'active' \
         WHEN NOT EXISTS(SELECT 1 FROM workspaces c WHERE c.work_id={t}.id AND c.ended_at IS NULL) \
             AND NOT EXISTS(SELECT 1 FROM primary_runs tg WHERE tg.task_id={t}.id) THEN 'unstarted' \
         ELSE 'idle' END",
        done = ended_as_done(t),
        open_graphs = super::task_work::task_open_graph_pairs(&format!("{t}.id")),
    )
}

/// SQL: Task row `t` is neither done nor abandoned.
pub(crate) fn task_open_sql(t: &str) -> String {
    format!("({t}.abandoned_at IS NULL AND NOT ({}))", ended_as_done(t))
}

// A Project's tracker status can finish independently of its named Work.
fn ended_as_done(t: &str) -> String {
    format!(
        "{t}.planning_state IS 'completed' AND ({t}.short_name IS NULL
         OR {t}.external_issue_id IS NOT NULL OR {t}.planning_completed_at IS NOT NULL)"
    )
}

pub(super) fn abandon_in(
    conn: &Connection,
    work: &WorkRef,
    reason: &str,
) -> StoreResult<AbandonReceipt> {
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(StoreError::InvalidData(
            "abandon reason cannot be empty".to_string(),
        ));
    }
    let now = now_unix();
    let abandoned = match work {
        WorkRef::Task(task) => abandon_task_in(conn, task, reason, now)?,
        _ => {
            let (table, id) = work_table(work)?;
            conn.execute(
                &format!(
                    "UPDATE {table} SET work_state='abandoned', work_terminal_at=?2
                     WHERE id=?1 AND work_state='ready'"
                ),
                params![id, now],
            )? == 1
        }
    };
    let (at, reason) = if abandoned {
        (now, reason.to_owned())
    } else {
        let not_ready =
            || StoreError::InvalidAuthority(format!("{} {} is not ready", work.kind(), work.id()));
        let WorkRef::Task(task) = work else {
            return Err(not_ready());
        };
        let (at, saved): (i64, Option<String>) = conn.query_row(
            "SELECT abandoned_at,abandon_reason FROM tasks WHERE id=?1 AND abandoned_at IS NOT NULL",
            [task.as_str()], |row| Ok((row.get(0)?, row.get(1)?)),
        ).optional()?.ok_or_else(not_ready)?;
        // A repeat repairs migrated cancellations that predate their state.
        super::task_state::decide_in(conn, task, "canceled")?;
        (at, saved.unwrap_or_else(|| reason.to_owned()))
    };
    Ok(AbandonReceipt {
        work: work.clone(),
        reason,
        abandoned_at: OffsetDateTime::from_unix_timestamp(at).map_err(invalid_durable)?,
    })
}

/// Abandon an open Task at `at`. `false` when it is already done or abandoned.
pub(super) fn abandon_task_in(
    conn: &Connection,
    task: &WorkId,
    reason: &str,
    at: i64,
) -> StoreResult<bool> {
    let abandoned = conn.execute(
        &format!(
            "UPDATE tasks AS t SET abandoned_at=?2,abandon_reason=?3 WHERE t.id=?1 AND {}",
            task_open_sql("t")
        ),
        params![task.as_str(), at, reason],
    )? == 1;
    if abandoned {
        super::task_pause::clear_in(conn, task)?;
        super::work_local::clear_completion_in(conn, task)?;
        super::task_state::decide_in(conn, task, "canceled")?;
        super::plan_carriers::record_change(
            conn,
            "tasks",
            task.as_str(),
            &["end_reason"],
            super::planning_write::WriteOrigin::Local,
            false,
        )?;
        super::task_summaries::write_in(conn, task, super::task_summaries::TaskEnd::Abandoned)?;
    }
    Ok(abandoned)
}

pub(crate) fn task_state_in(conn: &Connection, task: &WorkId) -> StoreResult<TaskState> {
    let state: String = conn.query_row(
        &format!("SELECT {} FROM tasks t WHERE t.id=?1", task_state_sql("t")),
        [task.as_str()],
        |row| row.get(0),
    )?;
    TaskState::parse(&state)
        .ok_or_else(|| StoreError::InvalidData(format!("invalid Task state {state:?}")))
}

pub(crate) fn work_status_in(conn: &Connection, work: &WorkRef) -> StoreResult<WorkStatus> {
    if let WorkRef::Task(task) = work {
        return Ok(task_state_in(conn, task)?.work_status());
    }
    let (table, id) = work_table(work)?;
    let state: String = conn.query_row(
        &format!("SELECT work_state FROM {table} WHERE id=?1"),
        [id],
        |row| row.get(0),
    )?;
    match state.as_str() {
        "ready" => Ok(WorkStatus::Ready),
        "done" => Ok(WorkStatus::Done),
        "abandoned" => Ok(WorkStatus::Abandoned),
        other => Err(StoreError::InvalidData(format!(
            "invalid {} Work state {other:?}",
            work.kind()
        ))),
    }
}

pub(super) fn require_task_launch_in(conn: &Connection, task_id: &WorkId) -> StoreResult<()> {
    super::task_pause::require_unpaused_in(conn, task_id)?;
    require_task_ready_in(conn, task_id)
}

fn require_task_ready_in(conn: &Connection, task_id: &WorkId) -> StoreResult<()> {
    let task = super::children::task_on(conn, task_id)?.ok_or(StoreError::NotFound)?;
    super::children::require_task_planning(conn, &task)?;
    require_ready_work(conn, &WorkRef::Task(task_id.clone()))
}

pub(super) fn require_ready_work(conn: &Connection, work: &WorkRef) -> StoreResult<()> {
    match work_status_in(conn, work)? {
        WorkStatus::Ready => Ok(()),
        status => Err(StoreError::InvalidAuthority(format!(
            "{} {} is {status}",
            work.kind(),
            work.id()
        ))),
    }
}

fn work_table(work: &WorkRef) -> StoreResult<(&'static str, &str)> {
    Ok(match work {
        WorkRef::Repository(_) => {
            return Err(StoreError::InvalidAuthority(
                "A repository has no Work lifecycle".into(),
            ))
        }
        WorkRef::Wave(id) => ("waves", id.as_str()),
        WorkRef::Project(id) => ("projects", id.as_str()),
        WorkRef::Task(id) => ("tasks", id.as_str()),
    })
}

pub(super) fn task_wave_in(conn: &Connection, task: &WorkId) -> StoreResult<Option<WaveId>> {
    let wave: Option<String> = conn
        .prepare_cached(
            "SELECT COALESCE(wave_id,legacy_wave_id) FROM work_released_waves WHERE work_id=?1",
        )?
        .query_row([task.as_str()], |row| row.get(0))
        .optional()?
        .ok_or_else(|| invalid_durable(format!("Task {task} does not exist")))?;
    wave.map(|wave| WaveId::parse(&wave).map_err(invalid_durable))
        .transpose()
}

fn invalid_durable(error: impl std::fmt::Display) -> StoreError {
    StoreError::InvalidData(error.to_string())
}

pub(crate) fn work_for_child_in(conn: &Connection, target: &ChildRef) -> StoreResult<WorkRef> {
    match target {
        ChildRef::Project(project_id) => {
            conn.query_row(
                "SELECT 1 FROM projects WHERE id=?1",
                [project_id.as_str()],
                |_| Ok(()),
            )?;
            Ok(WorkRef::Project(project_id.clone()))
        }
        ChildRef::Task(task_id) => {
            conn.query_row(
                "SELECT 1 FROM tasks WHERE id=?1",
                [task_id.as_str()],
                |_| Ok(()),
            )?;
            Ok(WorkRef::Task(task_id.clone()))
        }
    }
}

#[cfg(test)]
mod durable_store_tests {
    use crate::test_fixture::{conversation, store_with_task, unpublished_conversation, wave};

    use std::sync::{Arc, Barrier};
    use std::thread;

    use super::super::sessions::{reserve_session_in, session_in};

    use loopflow_model::id::{WaveId, WorkId};

    use crate::work::task::TaskEventKind;
    use crate::work::wave::Wave;

    #[test]
    fn abandon_clears_the_request_and_error_and_refuses_requeueing() {
        let (_dir, store, task) = store_with_task();
        let request = store.request_task_completion(&task, None).unwrap().unwrap();
        store
            .set_completion_error(&task, request, Some("Merge required"))
            .unwrap();

        store
            .abandon(&super::WorkRef::Task(task.clone()), "Canceled")
            .unwrap();
        assert_eq!(store.task_completion_pending(&task).unwrap(), None);
        assert_eq!(store.request_task_completion(&task, None).unwrap(), None);
        let cleared: bool = store
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT completion_request IS NULL AND completion_error IS NULL
                 FROM work_local WHERE work_id=?1",
                [task.as_str()],
                |row| row.get(0),
            )
            .unwrap();
        assert!(cleared);
    }

    #[test]
    fn abandon_without_a_request_creates_no_local_row() {
        let (_dir, store, task) = store_with_task();
        crate::query_plans::assert_no_empty_writes(&store, || {
            store
                .abandon(&super::WorkRef::Task(task.clone()), "Canceled")
                .unwrap();
        });
        let present: bool = store
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM work_local WHERE work_id=?1)",
                [task.as_str()],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!present);
    }

    #[test]
    fn local_public_name_only_updates_the_row_when_it_changes() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("loopflow.db")).unwrap();
        let changes = || store.conn.lock().unwrap().total_changes();

        for (name, equivalent) in [(Some("host"), Some(" host ")), (None, None)] {
            store.set_local_public_name(name).unwrap();
            assert_eq!(store.local_public_name().unwrap().as_deref(), name);

            let before = changes();
            store.set_local_public_name(equivalent).unwrap();
            assert_eq!(changes(), before);
        }
    }

    #[test]
    fn task_events_reject_missing_tasks_without_returning_a_previous_event() {
        let (_dir, store, task) = store_with_task();
        let kind = TaskEventKind::Progress {
            summary: "work retained".into(),
        };
        let event = store.append_task_event(&task, &kind).unwrap();
        assert_eq!(event.task_id, task);
        assert_eq!(event.kind, kind);
        assert!(matches!(
            store.append_task_event(&WorkId::new(), &kind),
            Err(crate::StoreError::NotFound)
        ));
        assert_eq!(store.task_events_after(&task, 0).unwrap(), vec![event]);
    }

    #[test]
    fn session_admission_infers_ancestors_and_rejects_conflicts_atomically() {
        let (_dir, store, task_id) = store_with_task();
        let task = store.task(&task_id).unwrap().unwrap();
        let mut conn = store.conn.lock().unwrap();
        let other_wave = WaveId::new();
        conn.execute(
            "INSERT INTO waves(id,name,repo,created_at) VALUES(?1,'other','/repo',1)",
            [other_wave.as_str()],
        )
        .unwrap();
        let other_task = WorkId::new();
        conn.execute("INSERT INTO tasks(id,repository_id,project_id,external_issue_id,issue_identifier,created_at)
            SELECT ?1,repository_id,project_id,?1,?1,1 FROM tasks WHERE id=?2",
            rusqlite::params![other_task.as_str(), task_id.as_str()]).unwrap();
        conn.execute(
            "INSERT INTO workspaces(work_id,path,repo_id) VALUES(?1,'/repo.other',(SELECT repository_id FROM tasks WHERE id=?1))",
            [other_task.as_str()],
        )
        .unwrap();
        for (invocation, task_input, wave_input, expected_task, expected_wave) in [
            (None, None, None, None, None),
            (
                None,
                None,
                Some(other_wave.clone()),
                None,
                Some(other_wave.clone()),
            ),
            (
                None,
                Some(task_id.clone()),
                None,
                Some(task_id.clone()),
                Some(task.wave_id.clone().unwrap()),
            ),
            (
                None,
                Some(task_id.clone()),
                Some(task.wave_id.clone().unwrap()),
                Some(task_id.clone()),
                Some(task.wave_id.clone().unwrap()),
            ),
        ] {
            let tx = conn
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .unwrap();
            let saved = super::super::sessions::reserve_session_in(
                &tx,
                conversation(invocation, task_input, wave_input),
                None,
            )
            .unwrap();
            assert_eq!(saved.task_id, expected_task);
            assert_eq!(saved.wave_id, expected_wave);
            tx.commit().unwrap();
            let read = super::super::sessions::session_in(&conn, &saved.id)
                .unwrap()
                .unwrap();
            assert_eq!(read, saved);
        }
        let run_count: i64 = conn
            .query_row("SELECT count(*) FROM agent_sessions", [], |row| row.get(0))
            .unwrap();
        for (invocation, task_input, wave_input) in [
            (None, Some(task_id.clone()), Some(other_wave.clone())),
            (None, Some(other_task), Some(other_wave.clone())),
            (None, Some(WorkId::new()), None),
            (None, None, Some(WaveId::new())),
        ] {
            let mut requested = conversation(invocation, task_input, wave_input);
            requested.id = "failed-conversation".into();
            {
                let tx = conn
                    .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                    .unwrap();
                assert!(super::super::sessions::reserve_session_in(&tx, requested, None).is_err());
            }
            assert_eq!(
                conn.query_row("SELECT count(*) FROM agent_sessions", [], |row| row
                    .get::<_, i64>(0))
                    .unwrap(),
                run_count
            );
            assert_eq!(
                conn.query_row(
                    "SELECT count(*) FROM agent_sessions WHERE id='failed-conversation'",
                    [],
                    |row| row.get::<_, i64>(0)
                )
                .unwrap(),
                0
            );
        }
    }

    #[test]
    fn session_reservation_serializes_with_work_reparenting() {
        let (dir, store, task_id) = store_with_task();
        let task = store.task(&task_id).unwrap().unwrap();
        let other_wave = WaveId::new();
        wave(
            &store,
            &Wave::new(other_wave.clone(), "other".into(), "/repo".into()),
        );
        let mut conn = store.conn.lock().unwrap();
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .unwrap();
        let barrier = Arc::new(Barrier::new(2));
        let writer_barrier = barrier.clone();
        let work = task_id.clone();
        let destination = other_wave.clone();
        let db = dir.path().join("loopflow.db");
        let writer = thread::spawn(move || {
            let conn = rusqlite::Connection::open(db).unwrap();
            conn.busy_timeout(super::super::SQLITE_WRITE_BUSY_TIMEOUT)
                .unwrap();
            conn.execute_batch("PRAGMA foreign_keys=ON").unwrap();
            writer_barrier.wait();
            conn.execute(
                "UPDATE tasks SET parent_task_id=?1 WHERE id=?2",
                rusqlite::params![destination.as_str(), work.as_str()],
            )
        });
        barrier.wait();
        let input = unpublished_conversation(Some(task_id), None, 100);
        let saved = reserve_session_in(&tx, input, None).unwrap();
        tx.commit().unwrap();
        assert_eq!(writer.join().unwrap().unwrap(), 1);
        assert_eq!(saved.wave_id, task.wave_id);
        let moved = session_in(&conn, &saved.id).unwrap().unwrap();
        assert_eq!(
            moved,
            crate::session::LfSession {
                wave_id: Some(other_wave),
                ..saved
            }
        );
    }

    #[test]
    fn session_assignment_rejects_reassignment_atomically() {
        let (_dir, store, task_id) = store_with_task();
        let task = store.task(&task_id).unwrap().unwrap();
        let mut conn = store.conn.lock().unwrap();
        let bound_task = WorkId::new();
        let losing_task = WorkId::new();
        for id in [&bound_task, &losing_task] {
            conn.execute("INSERT INTO repository_plans(id,repo,selected) SELECT 'repo_'||lower(hex(randomblob(16))),w.repo,1 FROM waves w WHERE NOT EXISTS(SELECT 1 FROM repository_plans r WHERE r.repo=w.repo AND r.selected=1) GROUP BY w.repo", []).unwrap();
            conn.execute("INSERT INTO tasks(repository_id,id,project_id,external_issue_id,issue_identifier,created_at)
                VALUES((SELECT r.id FROM projects p JOIN waves w ON w.id=p.wave_id JOIN repository_plans r ON r.repo=w.repo AND r.selected=1 WHERE p.id=?2),?1,?2,?1,?1,1)",
                rusqlite::params![id.as_str(), task.project_id.as_ref().unwrap().as_str()]).unwrap();
        }
        // A done Task is still a valid assignment target.
        conn.execute(
            "UPDATE tasks SET planning_state='completed' WHERE id=?1",
            [bound_task.as_str()],
        )
        .unwrap();
        let other_wave = WaveId::new();
        conn.execute(
            "INSERT INTO waves(id,name,repo,created_at) VALUES(?1,'other','/repo',1)",
            [other_wave.as_str()],
        )
        .unwrap();
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .unwrap();
        let reserved = reserve_session_in(
            &tx,
            unpublished_conversation(Some(task_id.clone()), None, 1),
            None,
        )
        .unwrap();
        let orphan =
            reserve_session_in(&tx, unpublished_conversation(None, None, 2), None).unwrap();
        let wave_only = reserve_session_in(
            &tx,
            unpublished_conversation(None, Some(task.wave_id.clone().unwrap()), 3),
            None,
        )
        .unwrap();
        let conflicting = reserve_session_in(
            &tx,
            unpublished_conversation(None, Some(other_wave.clone()), 4),
            None,
        )
        .unwrap();
        tx.commit().unwrap();
        let session_task = |conn: &rusqlite::Connection, id: &str| -> Option<String> {
            conn.query_row(
                "SELECT task_id FROM agent_sessions WHERE id=?1",
                [id],
                |row| row.get(0),
            )
            .unwrap()
        };
        conn.execute(
            "UPDATE agent_sessions SET task_id=?2,wave_id=?3,bound_at=100 WHERE id=?1",
            rusqlite::params![
                orphan.id.as_str(),
                bound_task.as_str(),
                task.wave_id.as_ref().unwrap().as_str()
            ],
        )
        .unwrap();
        conn.execute(
            "UPDATE agent_sessions SET task_id=?2,bound_at=100 WHERE id=?1",
            rusqlite::params![wave_only.id.as_str(), bound_task.as_str()],
        )
        .unwrap();
        for (id, new_task, new_wave) in [
            (
                &orphan.id,
                Some(losing_task.as_str()),
                Some(task.wave_id.as_ref().unwrap().as_str()),
            ),
            (
                &orphan.id,
                None,
                Some(task.wave_id.as_ref().unwrap().as_str()),
            ),
            (
                &conflicting.id,
                Some(losing_task.as_str()),
                Some(task.wave_id.as_ref().unwrap().as_str()),
            ),
            (&conflicting.id, None, None),
        ] {
            assert!(conn
                .execute(
                    "UPDATE agent_sessions SET task_id=?2,wave_id=?3 WHERE id=?1",
                    rusqlite::params![id.as_str(), new_task, new_wave]
                )
                .is_err());
            assert_eq!(
                session_task(&conn, orphan.id.as_str()).as_deref(),
                Some(bound_task.as_str())
            );
            assert_eq!(session_task(&conn, conflicting.id.as_str()), None);
        }
        assert!(conn
            .execute(
                "DELETE FROM agent_sessions WHERE id=?1",
                [reserved.id.as_str()]
            )
            .is_err());
        // Assignment claims nothing.
        assert_eq!(
            conn.query_row(
                "SELECT count(*) FROM task_ownership WHERE task_id IN (?1,?2)",
                [bound_task.as_str(), losing_task.as_str()],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
    }
}
