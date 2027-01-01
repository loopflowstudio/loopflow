//! Terminal viewer holds and one checkout cleanup intent pinned to Task closure.
use rusqlite::{params, Connection, OptionalExtension};

use super::SqliteStore;
use crate::{StoreError, StoreResult};

use loopflow_model::contract::RetirementCause;
use loopflow_model::id::{TerminalId, WorkId};

pub const WORKSPACE_GRACE: i64 = 15 * 60;
const VIEWED: &str = "Retained by an open Task terminal viewer";

/// What a held terminal's host knows about its viewers, recorded on the terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewerHold {
    /// A connected viewer, observed at this wall-clock second.
    Viewed(i64),
    /// The last connected viewer left or disconnected at this wall-clock second.
    Absent(i64),
}

impl ViewerHold {
    fn parse(hold: &str, at: i64) -> StoreResult<Self> {
        match hold {
            "viewed" => Ok(Self::Viewed(at)),
            "absent" => Ok(Self::Absent(at)),
            other => Err(StoreError::InvalidData(format!(
                "Unknown viewer hold {other}"
            ))),
        }
    }

    fn at(self) -> i64 {
        match self {
            Self::Viewed(at) | Self::Absent(at) => at,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Viewed(_) => "viewed",
            Self::Absent(_) => "absent",
        }
    }
}

/// One held terminal's dated viewing evidence, retained after it ends.
#[derive(Debug)]
pub struct TerminalHold {
    pub terminal: TerminalId,
    pub hold: ViewerHold,
    pub ended: bool,
}

#[derive(Debug, Clone)]
pub struct TaskRetirement {
    pub task_id: WorkId,
    pub completion: String,
    pub checkout: String,
    pub branch: String,
    pub due_at: Option<i64>,
    pub phase: String,
    pub retry_at: Option<i64>,
    pub abandoned: bool,
}

impl SqliteStore {
    /// Completion and each newly launched held terminal receive the same
    /// viewing grace.
    pub fn task_close_candidates(
        &self,
        task: &WorkId,
        now: i64,
    ) -> StoreResult<Vec<(TerminalId, bool)>> {
        let due = |viewed: &str| {
            format!(
                "(tw.abandoned_at IS NOT NULL OR (tw.planning_state='completed'
                 AND (CASE WHEN tw.planning_completed_at IS NULL THEN tw.updated_at
                     ELSE unixepoch(tw.planning_completed_at) END)+?3<=?2
                 AND {viewed}+?3<=?2
                 AND NOT EXISTS({open_graphs})))",
                open_graphs = super::task_work::task_open_graph_pairs("tw.id"),
            )
        };
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut query = conn.prepare(&format!(
            "SELECT DISTINCT t.id,tw.abandoned_at IS NOT NULL FROM tasks tw
             JOIN agent_sessions s ON ({members})
             JOIN held_terminals t ON t.id=s.held_terminal_id
             WHERE tw.id=?1 AND s.interactive=1 AND s.completed_at IS NULL AND t.ended_at IS NULL
               AND {terminal_due}",
            members = super::task_work::session_in_task("s", "tw.id"),
            terminal_due = due("COALESCE(t.viewer_hold_at,t.created_at)"),
        ))?;
        let terminals = query
            .query_map(params![task.as_str(), now, super::WORKSPACE_GRACE], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(terminals)
    }

    /// Last observation before a server takes up a running terminal.
    pub fn terminal_viewer_hold(&self, terminal: &TerminalId) -> StoreResult<Option<ViewerHold>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.query_row(
            "SELECT viewer_hold,viewer_hold_at FROM held_terminals WHERE id=?1 AND viewer_hold IS NOT NULL",
            [terminal],
            |r| Ok((r.get::<_, String>(0)?, r.get(1)?)),
        )
        .optional()?
        .map(|(hold, at)| ViewerHold::parse(&hold, at))
        .transpose()
    }

    /// Record one observation for both Session activity and checkout retention.
    /// Renewed viewing resets checkout cleanup in this same transaction.
    pub fn record_viewer_hold(
        &self,
        terminal: &TerminalId,
        hold: Option<ViewerHold>,
    ) -> StoreResult<()> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        // Viewers report on every poll and nearly every report repeats the
        // last one: read first and take no write lock when nothing changes.
        if !viewer_hold_changes(&conn, terminal, hold)?
            && viewer_retirements(&conn, terminal, hold)?.is_empty()
        {
            return Ok(());
        }
        let tx = conn.transaction()?;
        if viewer_hold_changes(&tx, terminal, hold)? {
            tx.execute(
                "UPDATE held_terminals SET viewer_hold=?2,viewer_hold_at=?3,viewed=?4 WHERE id=?1",
                params![
                    terminal,
                    hold.map(ViewerHold::as_str),
                    hold.map(ViewerHold::at),
                    matches!(hold, Some(ViewerHold::Viewed(_))),
                ],
            )?;
        }
        let viewed = matches!(hold, Some(ViewerHold::Viewed(_)));
        for task in viewer_retirements(&tx, terminal, hold)? {
            hold_retirement(&tx, &task, viewed)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Both Task Sessions and Workspace shells can hold the checkout.
    pub fn task_viewer_holds(&self, task: &WorkId) -> StoreResult<Vec<TerminalHold>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut query = conn.prepare(&format!(
            "SELECT t.id,t.viewer_hold,t.ended_at IS NOT NULL,t.viewer_hold_at FROM held_terminals t
             WHERE t.viewer_hold IS NOT NULL
               AND t.id IN (SELECT s.held_terminal_id FROM agent_sessions s WHERE {sessions}
                            UNION ALL SELECT terminal_id FROM desktop_shells
                            WHERE task_id=?1 AND terminal_id IS NOT NULL)
             ORDER BY 1",
            sessions = super::task_work::session_in_task("s", "?1")
        ))?;
        let rows = query.query_map([task.as_str()], |r| {
            Ok((
                r.get::<_, TerminalId>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, bool>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })?;
        rows.map(|row| {
            let (terminal, hold, ended, at) = row?;
            let hold = ViewerHold::parse(&hold, at)?;
            Ok(TerminalHold {
                terminal,
                hold,
                ended,
            })
        })
        .collect()
    }

    pub fn pending_retirements(&self) -> StoreResult<Vec<WorkId>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        // Start from the few live held terminals, then probe their Tasks by key:
        // joining every Task to every Session took half a second at 1,200
        // Tasks and 16,000 Sessions.
        let mut query = conn.prepare(&format!(
            "WITH hosted AS MATERIALIZED (
                 SELECT s.task_id,s.primary_scope FROM held_terminals t
                     CROSS JOIN agent_sessions s ON s.held_terminal_id=t.id
                     WHERE t.ended_at IS NULL AND s.completed_at IS NULL AND s.interactive=1)
             SELECT task_id FROM task_retirements WHERE phase!='retired'
             UNION SELECT f.id FROM workspaces c INDEXED BY workspaces_live
               CROSS JOIN finished_tasks f ON f.id=c.work_id AND f.repository_id=c.repo_id
               WHERE c.ended_at IS NULL AND c.work_id IS NOT NULL
               AND NOT EXISTS(SELECT 1 FROM task_retirements WHERE task_id=f.id)
             UNION SELECT tw.id FROM hosted h CROSS JOIN tasks tw ON {members}
               WHERE tw.planning_state='completed' OR tw.abandoned_at IS NOT NULL
             ORDER BY 1",
            members = super::task_work::session_in_task("h", "tw.id"),
        ))?;
        let tasks = query
            .query_map([], |r| r.get::<_, WorkId>(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(tasks)
    }

    pub fn fail_retirement(&self, task: &WorkId, now: i64, reason: &str) -> StoreResult<()> {
        self.conn.lock().expect("store mutex poisoned").execute(
            "UPDATE task_retirements SET cause='other',reason=?3,retry_at=?2+MIN(3600,60*(1 << MIN(failures,6))),failures=failures+1
             WHERE task_id=?1 AND phase!='retired' AND due_at IS NOT NULL",
            params![task.as_str(), now, reason])?;
        Ok(())
    }

    /// Known holds can be rechecked immediately and interrupt a failure streak.
    pub fn hold_retained(
        &self,
        task: &WorkId,
        cause: RetirementCause,
        reason: &str,
    ) -> StoreResult<()> {
        self.conn.lock().expect("store mutex poisoned").execute(
            "UPDATE task_retirements SET cause=?2,reason=?3,retry_at=NULL,failures=0
             WHERE task_id=?1 AND phase!='retired' AND due_at IS NOT NULL",
            params![task.as_str(), cause.as_str(), reason],
        )?;
        Ok(())
    }

    /// Viewing clears the deadline; absence starts one fifteen-minute interval
    /// that later work completion does not restart. Only abandonment skips grace.
    pub fn reconcile_task_retirement(
        &self,
        task: &WorkId,
        now: i64,
        hold: Option<ViewerHold>,
    ) -> StoreResult<Option<TaskRetirement>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction()?;
        let Some(abandoned) = tx
            .query_row(
                "SELECT abandoned_at IS NOT NULL FROM finished_tasks WHERE id=?1",
                [task.as_str()],
                |r| r.get::<_, bool>(0),
            )
            .optional()?
        else {
            return Ok(None);
        };
        let grace = if abandoned { 0 } else { WORKSPACE_GRACE };
        tx.execute(
            "INSERT INTO task_retirements(task_id,completion,checkout,branch,due_at,phase)
            SELECT t.id,COALESCE('abandoned:'||t.abandoned_at, 'deleted:'||t.planning_deleted_at,
                t.planning_completed_at, 'completed:'||COALESCE(t.updated_at,t.created_at)),
                c.path,c.branch,?2+?3,'waiting' FROM tasks t
            JOIN workspaces c ON c.work_id=t.id AND c.repo_id=t.repository_id AND c.ended_at IS NULL
            WHERE t.id=?1
            ON CONFLICT(task_id) DO NOTHING",
            params![task.as_str(), now, grace],
        )?;
        match hold {
            Some(ViewerHold::Viewed(_)) => hold_retirement(&tx, task, true)?,
            absent => {
                let absent_since = absent.map(ViewerHold::at);
                // A viewer can reconnect and leave between cleanup passes,
                // including after checkout cleanup began. Reset its deadline too.
                let renewed: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM task_retirements WHERE task_id=?1
                     AND phase!='retired' AND due_at<?2+?3)",
                    params![task.as_str(), absent_since, grace],
                    |row| row.get(0),
                )?;
                if renewed {
                    hold_retirement(&tx, task, false)?;
                }
                tx.execute(
                    "UPDATE task_retirements SET due_at=?2+?3,cause=NULL,reason=NULL
                     WHERE task_id=?1 AND phase='waiting' AND due_at IS NULL",
                    params![task.as_str(), absent_since.unwrap_or(now), grace],
                )?;
            }
        }
        tx.commit()?;
        drop(conn);
        self.task_retirement(task)
    }

    pub fn task_retirement(&self, task: &WorkId) -> StoreResult<Option<TaskRetirement>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(conn
            .query_row(
                "SELECT r.task_id,r.completion,r.checkout,r.branch,r.due_at,r.phase,r.retry_at,
                        t.abandoned_at IS NOT NULL
                 FROM task_retirements r JOIN tasks t ON t.id=r.task_id WHERE r.task_id=?1",
                [task.as_str()],
                |r| {
                    Ok(TaskRetirement {
                        task_id: r.get(0)?,
                        completion: r.get(1)?,
                        checkout: r.get(2)?,
                        branch: r.get(3)?,
                        due_at: r.get(4)?,
                        phase: r.get(5)?,
                        retry_at: r.get(6)?,
                        abandoned: r.get(7)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn retirement_progress(
        &self,
        intent: &TaskRetirement,
        phase: &str,
        hold: Option<(RetirementCause, &str)>,
    ) -> StoreResult<bool> {
        // A deadline authorizes cleanup, but cannot hold a path already gone.
        Ok(self.conn.lock().expect("store mutex poisoned").execute(
            "UPDATE task_retirements SET phase=?5,cause=?6,reason=?7,
               failures=CASE WHEN ?6 IS NULL AND ?5!='retired' THEN failures ELSE 0 END,
               retry_at=NULL
             WHERE task_id=?1 AND completion=?2 AND checkout=?3 AND branch=?4
               AND phase!='retired' AND (due_at IS NOT NULL OR ?5='retired')",
            params![
                intent.task_id.as_str(),
                intent.completion,
                intent.checkout,
                intent.branch,
                phase,
                hold.map(|(cause, _)| cause.as_str()),
                hold.map(|(_, reason)| reason)
            ],
        )? == 1)
    }
}

fn viewer_hold_changes(
    conn: &Connection,
    terminal: &TerminalId,
    hold: Option<ViewerHold>,
) -> StoreResult<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM held_terminals WHERE id=?1
         AND (viewer_hold IS NOT ?2 OR viewer_hold_at IS NOT ?3 OR viewed IS NOT ?4))",
        params![
            terminal,
            hold.map(ViewerHold::as_str),
            hold.map(ViewerHold::at),
            matches!(hold, Some(ViewerHold::Viewed(_))),
        ],
        |row| row.get(0),
    )?)
}

/// The retirements this terminal holds that still need their deadlines reset.
fn viewer_retirements(
    conn: &Connection,
    terminal: &TerminalId,
    hold: Option<ViewerHold>,
) -> StoreResult<Vec<WorkId>> {
    // A return and departure can both reach the recorder between polls.
    let (absent_since, reason) = match hold {
        Some(ViewerHold::Viewed(_)) => (None, Some(VIEWED)),
        Some(ViewerHold::Absent(at)) => (Some(at), None),
        None => return Ok(Vec::new()),
    };
    let mut query = conn.prepare(&format!(
        "SELECT h.task_id FROM task_retirements h
         WHERE h.task_id IN (
             SELECT s.task_id FROM agent_sessions s WHERE s.held_terminal_id=?1 AND {}
             UNION ALL SELECT task_id FROM desktop_shells WHERE terminal_id=?1)
         AND h.phase!='retired' AND (?2 IS NULL OR h.due_at < ?2+?3)
         AND (h.due_at IS NOT NULL OR h.phase!='waiting' OR h.reason IS NOT ?4
              OR h.retry_at IS NOT NULL OR h.failures!=0)
         ORDER BY h.task_id",
        super::task_work::counts_for_task("s")
    ))?;
    let tasks = query
        .query_map(
            params![terminal, absent_since, WORKSPACE_GRACE, reason],
            |r| r.get::<_, WorkId>(0),
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(tasks)
}

// A returning viewer resets checkout cleanup, including its retry deadline.
fn hold_retirement(conn: &Connection, task: &WorkId, viewed: bool) -> StoreResult<()> {
    conn.execute(
        "UPDATE task_retirements SET due_at=NULL,phase='waiting',reason=?2,cause=?3,retry_at=NULL,failures=0
         WHERE task_id=?1 AND phase!='retired'
           AND (due_at IS NOT NULL OR phase!='waiting' OR reason IS NOT ?2
                OR retry_at IS NOT NULL OR failures!=0)",
        params![task.as_str(), viewed.then_some(VIEWED), viewed.then_some(RetirementCause::Viewed.as_str())],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{SqliteStore, TerminalId, ViewerHold, WorkId, WORKSPACE_GRACE};
    use rusqlite::params;

    #[test]
    fn upgrade_preserves_viewers_and_marks_unknown_failures_for_recheck() {
        use crate::migration_runner::fixtures::{apply_before_migration, apply_migration_section};
        use crate::test_fixture::{build, observers};
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        apply_before_migration(&observers(), &build(), &conn, "retirement_cause");
        conn.execute_batch(
            "PRAGMA foreign_keys=OFF;
            INSERT INTO task_retirements(task_id,completion,checkout,branch,phase,reason)
            VALUES ('scheduled','done','/a','a','waiting',NULL),
                   ('viewed','done','/b','b','waiting','Retained by an open Task terminal viewer'),
                   ('failed','done','/c','c','closing','offline');",
        )
        .unwrap();
        apply_migration_section(&conn, "retirement_cause");
        let causes: String = conn.query_row(
            "SELECT group_concat(coalesce(cause,'-'),',' ORDER BY task_id) FROM task_retirements",
            [], |row| row.get(0)).unwrap();
        assert_eq!(causes, "other,-,viewed");
        assert!(conn
            .execute("UPDATE task_retirements SET cause='invalid'", [])
            .is_err());
    }

    fn fixture() -> (tempfile::TempDir, SqliteStore, WorkId) {
        let home = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&home.path().join("loopflow.db")).unwrap();
        let repo = crate::test_fixture::repository(&store, "/repo");
        let task = WorkId::new();
        store.conn.lock().unwrap().execute_batch(&format!("INSERT INTO tasks(id,repository_id,issue_identifier,issue_title,issue_description,created_at,updated_at,planning_state,planning_completed_at) VALUES('{task}','{repo}','SHELL-1','Retire checkout','',1,1,'completed','completion-1');
            INSERT INTO workspaces(work_id,path,branch,repo_id) VALUES('{task}','/repo.task','task',(SELECT repository_id FROM tasks WHERE id='{task}'));", task=task.as_str(), repo=repo.as_str())).unwrap();
        (home, store, task)
    }

    fn terminal(store: &SqliteStore) -> TerminalId {
        let terminal = TerminalId::new();
        store.create_terminal(&terminal, "build").unwrap();
        terminal
    }

    fn session_terminal(store: &SqliteStore, task: &WorkId, session: &str) -> TerminalId {
        let terminal = terminal(store);
        store.test_session(session, &crate::session_record::new_artifact_key());
        store.conn.lock().unwrap().execute("UPDATE agent_sessions SET task_id=?1,interactive=1,held_terminal_id=?2 WHERE id=?3", params![task.as_str(),terminal,session]).unwrap();
        terminal
    }

    #[test]
    fn open_attempts_and_surviving_steps_hold_only_their_own_task() {
        use crate::execution::TaskState;
        let (_home, store, task) = fixture();
        let terminal = session_terminal(&store, &task, "review");
        let claim = loopflow_model::id::LfProcessId::new();
        let child = loopflow_model::id::LfProcessId::new();
        let now = crate::rows::now_unix() + WORKSPACE_GRACE + 1;
        let candidates = || store.task_close_candidates(&task, now).unwrap();
        let write = |sql: &str| store.conn.lock().unwrap().execute_batch(sql).unwrap();
        write(&format!(
            "UPDATE tasks SET planning_state='started',planning_completed_at=NULL WHERE id='{task}';
             INSERT INTO runs(run_id,task_id,graph,step,updated_at,lf_process_id,run_start)
             VALUES('run','{task}','{{}}','start',1,'{claim}','{{}}');
             INSERT INTO run_attempts(lf_process_id,run_id,graph,compiled,task_id,started_at,pid)
             VALUES('{child}','run','code','{{}}','{task}',1,123);"
        ));
        assert_eq!(store.task_state(&task).unwrap(), TaskState::Moving);
        assert!(matches!(store.task_open_work(&task).unwrap().as_slice(),
            [super::super::task_work::OpenWork::Graph{run,..}] if run.id == child));
        let primary = store.task_graph_row(&task).unwrap().unwrap();
        assert!(primary.latest_attempt.is_none());
        assert_eq!(primary.open_processes.len(), 1);
        assert_eq!(primary.open_processes[0].id, child);
        write(&format!("UPDATE tasks SET planning_state='completed',planning_completed_at='2020-01-01' WHERE id='{task}'"));
        assert!(candidates().is_empty());
        write(&format!("INSERT INTO run_steps(run_id,graph_lf_process_id,lf_process_id,node,iterations,started_at,pid)
               VALUES('run','{child}','step',0,'[]',1,124);
               UPDATE run_attempts SET ended_at=2,pid=NULL WHERE lf_process_id='{child}';"));
        assert!(store.has_unfinished_execution().unwrap());
        assert!(candidates().is_empty());
        write("UPDATE run_steps SET ended_at=3,pid=NULL WHERE lf_process_id='step';");
        assert!(!store.has_unfinished_execution().unwrap());
        write(
            "INSERT INTO run_attempts(lf_process_id,graph,compiled,started_at,pid)
               VALUES('unrelated','code','{}',4,125);",
        );
        assert_eq!(candidates(), [(terminal, false)]);
    }

    fn held(store: &SqliteStore, task: &WorkId) -> Vec<(ViewerHold, bool)> {
        store
            .task_viewer_holds(task)
            .unwrap()
            .into_iter()
            .map(|h| (h.hold, h.ended))
            .collect()
    }

    fn diagnostics(store: &SqliteStore, task: &WorkId) -> (Option<String>, u32) {
        store
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT reason,failures FROM task_retirements WHERE task_id=?1",
                [task.as_str()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
    }

    #[test]
    fn returning_viewers_reset_retirement_and_retry_without_a_sweep() {
        for shell in [false, true] {
            for hold in [ViewerHold::Viewed(1200), ViewerHold::Absent(1201)] {
                let (_home, store, task) = fixture();
                let viewer = if shell {
                    let shell = terminal(&store);
                    store
                        .create_desktop_shell("shell", Some(&task), "/repo.task", None)
                        .unwrap();
                    store.bind_desktop_shell("shell", &shell).unwrap();
                    shell
                } else {
                    session_terminal(&store, &task, "passive")
                };
                let intent = store
                    .reconcile_task_retirement(&task, 100, None)
                    .unwrap()
                    .unwrap();
                store.retirement_progress(&intent, "closing", None).unwrap();
                store
                    .fail_retirement(&task, 1100, "owner not settled")
                    .unwrap();
                // The recorder may see only the departure after a brief return.
                store.record_viewer_hold(&viewer, Some(hold)).unwrap();
                assert_eq!(held(&store, &task), vec![(hold, false)]);
                let viewed: bool = store
                    .conn
                    .lock()
                    .unwrap()
                    .query_row(
                        "SELECT viewed FROM held_terminals WHERE id=?1",
                        [&viewer],
                        |r| r.get(0),
                    )
                    .unwrap();
                assert_eq!(viewed, matches!(hold, ViewerHold::Viewed(_)));
                let returned = store.task_retirement(&task).unwrap().unwrap();
                assert_eq!(returned.phase, "waiting");
                assert_eq!(
                    (
                        returned.due_at,
                        returned.retry_at,
                        diagnostics(&store, &task).1
                    ),
                    (None, None, 0)
                );
                store
                    .record_viewer_hold(&viewer, Some(ViewerHold::Absent(1201)))
                    .unwrap();
                assert_eq!(
                    store.task_retirement(&task).unwrap().unwrap().phase,
                    "waiting"
                );
                // Only now does a later pass date the new deadline from departure.
                let next = store
                    .reconcile_task_retirement(&task, 1500, Some(ViewerHold::Absent(1201)))
                    .unwrap()
                    .unwrap();
                assert_eq!(next.due_at, Some(1201 + WORKSPACE_GRACE));
            }
        }
    }

    #[test]
    fn abandoned_checkout_remains_pending_after_its_last_conversation_ends() {
        let (_home, store, task) = fixture();
        let owner = session_terminal(&store, &task, "abandoned");
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE tasks SET planning_state='started',abandoned_at=1 WHERE id=?1",
                [task.as_str()],
            )
            .unwrap();
        assert!(store.pending_retirements().unwrap().contains(&task));
        store
            .conn
            .lock()
            .unwrap()
            .execute("UPDATE held_terminals SET ended_at=1 WHERE id=?1", [&owner])
            .unwrap();
        assert!(store.pending_retirements().unwrap().contains(&task));
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE tasks SET abandoned_at=NULL WHERE id=?1",
                [task.as_str()],
            )
            .unwrap();
        assert!(!store.pending_retirements().unwrap().contains(&task));
    }

    #[test]
    fn upstream_status_alone_does_not_retire_open_work() {
        let (_home, store, task) = fixture();
        for state in [
            "short_name='area', planning_completed_at=NULL",
            "planning_state='canceled', external_issue_id='issue'",
        ] {
            store
                .conn
                .lock()
                .unwrap()
                .execute(
                    &format!("UPDATE tasks SET {state} WHERE id=?1"),
                    [task.as_str()],
                )
                .unwrap();
            assert!(store.pending_retirements().unwrap().is_empty());
            assert!(store
                .reconcile_task_retirement(&task, 100, None)
                .unwrap()
                .is_none());
            assert!(store.task_checkout(&task).unwrap().is_some());
        }
    }

    #[test]
    fn deleting_a_completed_task_replaces_its_delayed_intent() {
        let (_home, store, task) = fixture();
        let completed = store
            .reconcile_task_retirement(&task, 100, None)
            .unwrap()
            .unwrap();
        assert_eq!(completed.due_at, Some(100 + WORKSPACE_GRACE));
        store.delete_task(&task).unwrap();
        let deleted = store
            .reconcile_task_retirement(&task, 101, None)
            .unwrap()
            .unwrap();
        assert_eq!(deleted.due_at, Some(101 + WORKSPACE_GRACE));
        assert!(!deleted.abandoned);
        assert!(!store
            .retirement_progress(&completed, "retired", None)
            .unwrap());
        assert!(store.task_checkout(&task).unwrap().is_some());
    }

    #[test]
    fn viewer_evidence_records_absence_and_follows_current_session_terminals() {
        let (_home, store, task) = fixture();
        let first = session_terminal(&store, &task, "first");
        let second = session_terminal(&store, &task, "second");
        let unrelated = terminal(&store);
        store
            .record_viewer_hold(&unrelated, Some(ViewerHold::Viewed(100)))
            .unwrap();
        assert!(held(&store, &task).is_empty());
        store
            .record_viewer_hold(&first, Some(ViewerHold::Viewed(100)))
            .unwrap();
        store
            .record_viewer_hold(&second, Some(ViewerHold::Viewed(100)))
            .unwrap();
        assert_eq!(held(&store, &task).len(), 2);
        // One viewer's exit leaves the other Session's viewer holding.
        store.record_viewer_hold(&first, None).unwrap();
        assert_eq!(held(&store, &task), vec![(ViewerHold::Viewed(100), false)]);
        // An ended terminal retains its dated evidence; it cannot hold indefinitely.
        let conn = store.conn.lock().unwrap();
        conn.execute(
            "UPDATE held_terminals SET ended_at=1 WHERE id=?1",
            [&second],
        )
        .unwrap();
        drop(conn);
        assert_eq!(held(&store, &task), vec![(ViewerHold::Viewed(100), true)]);
        store
            .record_viewer_hold(&second, Some(ViewerHold::Absent(110)))
            .unwrap();
        assert_eq!(held(&store, &task), vec![(ViewerHold::Absent(110), true)]);
        // A replacement terminal speaks for the Session; the old one no longer does.
        let replacement = terminal(&store);
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE agent_sessions SET held_terminal_id=?1 WHERE id='second'",
                [&replacement],
            )
            .unwrap();
        assert!(held(&store, &task).is_empty());
    }

    #[test]
    fn a_viewer_heartbeat_wakes_no_subscription() {
        let (_home, store, task) = fixture();
        let viewer = session_terminal(&store, &task, "viewed");
        let processes = || store.revisions().unwrap().processes;
        let before = processes();
        store
            .record_viewer_hold(&viewer, Some(ViewerHold::Viewed(100)))
            .unwrap();
        assert_eq!(processes(), before + 1, "a viewer arriving is a change");
        for beat in 1..=10 {
            store
                .record_viewer_hold(&viewer, Some(ViewerHold::Viewed(100 + 10 * beat)))
                .unwrap();
        }
        assert_eq!(processes(), before + 1, "heartbeats are reading times");
        store
            .record_viewer_hold(&viewer, Some(ViewerHold::Absent(300)))
            .unwrap();
        assert_eq!(processes(), before + 2, "a viewer leaving is a change");
        store.record_viewer_hold(&viewer, None).unwrap();
        assert_eq!(processes(), before + 3, "an exited holder is a change");
        // Every other column still counts, so a column added later must be
        // named in the trigger.
        let conn = store.conn.lock().unwrap();
        let trigger: String = conn
            .query_row(
                "SELECT sql FROM sqlite_master WHERE name='store_revision_held_terminals_update'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let columns: Vec<String> = conn
            .prepare("SELECT name FROM pragma_table_info('held_terminals')")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        for column in columns {
            assert!(
                trigger.contains(&format!("NEW.{column} IS")),
                "held_terminals.{column} missing from its trigger"
            );
        }
    }

    #[test]
    fn viewer_holds_do_not_scan_session_history_for_every_retirement() {
        let (_home, store, task) = fixture();
        let viewer = session_terminal(&store, &task, "viewed");
        store.reconcile_task_retirement(&task, 100, None).unwrap();
        let repo = crate::test_fixture::repository(&store, "/repo");
        for n in 0..32 {
            let other = WorkId::new();
            let conn = store.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO tasks(id,repository_id,issue_identifier,created_at,planning_state,planning_completed_at)
                 VALUES(?1,?2,?3,1,'completed','completion-1')",
                params![other.as_str(), repo.as_str(), format!("OTHER-{n}")],
            ).unwrap();
            conn.execute(
                "INSERT INTO workspaces(work_id,path,branch,repo_id) VALUES(?1,?2,?3,(SELECT repository_id FROM tasks WHERE id=?1))",
                params![
                    other.as_str(),
                    format!("/repo.other-{n}"),
                    format!("OTHER-{n}")
                ],
            )
            .unwrap();
            drop(conn);
            store.reconcile_task_retirement(&other, 100, None).unwrap();
            session_terminal(&store, &other, &format!("other-{n}"));
        }
        crate::instrumentation::testing::observe(&store.conn.lock().unwrap());
        let (result, work) = crate::instrumentation::testing::measure(|| {
            store.record_viewer_hold(&viewer, Some(ViewerHold::Viewed(1200)))
        });
        result.unwrap();
        assert_eq!(store.task_retirement(&task).unwrap().unwrap().due_at, None);
        assert!(
            work.vm_steps < 50_000,
            "viewer hold holds the write lock: {work:?}"
        );
    }

    #[test]
    fn workspace_retirement_holds_cancel_deadlines_and_work_does_not_restart_them() {
        let (_home, store, task) = fixture();
        let held = store
            .reconcile_task_retirement(&task, 100, Some(ViewerHold::Viewed(100)))
            .unwrap()
            .unwrap();
        assert_eq!(held.due_at, None);
        let left = store
            .reconcile_task_retirement(&task, 110, None)
            .unwrap()
            .unwrap();
        assert_eq!(left.due_at, Some(110 + WORKSPACE_GRACE));
        // Another cleanup pass does not restart the absence grace.
        assert_eq!(
            store
                .reconcile_task_retirement(&task, 230, None)
                .unwrap()
                .unwrap()
                .due_at,
            left.due_at
        );
        let returned = store
            .reconcile_task_retirement(&task, 900, Some(ViewerHold::Viewed(900)))
            .unwrap()
            .unwrap();
        assert_eq!(returned.due_at, None);
        assert!(diagnostics(&store, &task)
            .0
            .unwrap()
            .contains("open Task terminal viewer"));
        assert_eq!(
            store
                .reconcile_task_retirement(&task, 920, None)
                .unwrap()
                .unwrap()
                .due_at,
            Some(920 + WORKSPACE_GRACE)
        );
    }

    #[test]
    fn disconnect_deadline_uses_observed_absence_not_later_cleanup_or_agent_exit() {
        let (_home, store, task) = fixture();
        store
            .reconcile_task_retirement(&task, 100, Some(ViewerHold::Viewed(100)))
            .unwrap();
        let lost = store
            .reconcile_task_retirement(&task, 400, Some(ViewerHold::Absent(110)))
            .unwrap()
            .unwrap();
        assert_eq!(lost.due_at, Some(1010));
        let ended = store
            .reconcile_task_retirement(&task, 900, Some(ViewerHold::Absent(110)))
            .unwrap()
            .unwrap();
        assert_eq!(ended.due_at, lost.due_at);
        // A short reconnect may begin and end between cleanup passes,
        // after retirement has already entered closing.
        store.retirement_progress(&lost, "closing", None).unwrap();
        let returned = store
            .reconcile_task_retirement(&task, 1310, Some(ViewerHold::Absent(1300)))
            .unwrap()
            .unwrap();
        assert_eq!(returned.due_at, Some(2200));
        assert_eq!(returned.phase, "waiting");
        store
            .reconcile_task_retirement(&task, 1950, Some(ViewerHold::Viewed(1950)))
            .unwrap();
        assert_eq!(
            store
                .reconcile_task_retirement(&task, 2050, Some(ViewerHold::Absent(2000)))
                .unwrap()
                .unwrap()
                .due_at,
            Some(2900)
        );
    }

    #[test]
    fn retry_backoff_is_bounded_and_returning_viewer_revokes_it() {
        let (_home, store, task) = fixture();
        let initial = store
            .reconcile_task_retirement(&task, 100, None)
            .unwrap()
            .unwrap();
        for (attempt, seconds) in [60, 120, 240, 480, 960, 1920, 3600, 3600]
            .into_iter()
            .enumerate()
        {
            store.fail_retirement(&task, 2000, "offline").unwrap();
            let failed = store
                .reconcile_task_retirement(&task, 2000, None)
                .unwrap()
                .unwrap();
            assert_eq!(failed.retry_at, Some(2000 + seconds));
            let (reason, failures) = diagnostics(&store, &task);
            assert_eq!(failures as usize, attempt + 1);
            assert_eq!(failed.due_at, initial.due_at);
            assert_eq!(reason.as_deref(), Some("offline"));
        }
        let returned = store
            .reconcile_task_retirement(&task, 2100, Some(ViewerHold::Viewed(2100)))
            .unwrap()
            .unwrap();
        assert_eq!(returned.retry_at, None);
        assert_eq!(diagnostics(&store, &task).1, 0);
        assert_eq!(returned.due_at, None);
    }

    #[test]
    fn workspace_retirement_reopen_and_checkout_replacement_revoke_queued_work() {
        let (_home, store, task) = fixture();
        let old = store
            .reconcile_task_retirement(&task, 100, None)
            .unwrap()
            .unwrap();
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE tasks SET planning_state='started' WHERE id=?1",
                [task.as_str()],
            )
            .unwrap();
        assert!(!store.retirement_progress(&old, "closing", None).unwrap());
        assert!(store
            .reconcile_task_retirement(&task, 200, None)
            .unwrap()
            .is_none());
        store.conn.lock().unwrap().execute("UPDATE tasks SET planning_state='completed',planning_completed_at='completion-2' WHERE id=?1", [task.as_str()]).unwrap();
        let next = store
            .reconcile_task_retirement(&task, 300, None)
            .unwrap()
            .unwrap();
        assert_eq!(next.due_at, Some(1200));
        assert!(!store.retirement_progress(&old, "retired", None).unwrap());
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE workspaces SET path='/repo.new' WHERE work_id=?1",
                [task.as_str()],
            )
            .unwrap();
        assert!(!store.retirement_progress(&next, "closing", None).unwrap());
        let current = store
            .reconcile_task_retirement(&task, 400, None)
            .unwrap()
            .unwrap();
        assert!(store.task_checkout(&task).unwrap().is_some());
        assert!(store
            .retirement_progress(&current, "retired", None)
            .unwrap());
        assert!(store.task_checkout(&task).unwrap().is_none());
        let history = store
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT path, ended_at IS NOT NULL FROM workspaces WHERE work_id=?1",
                [task.as_str()],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?)),
            )
            .unwrap();
        assert_eq!(history, ("/repo.new".into(), true));
    }
}
