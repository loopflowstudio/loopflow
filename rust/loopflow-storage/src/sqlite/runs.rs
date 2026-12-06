//! The primary cursor and its stops. Attempt history does not decide whether
//! a Run holds a Workspace or which checkpoint it can answer.

use loopflow_model::contract::{CheckpointAnswer, CheckpointReplyRequest, CheckpointReplyResult};
use loopflow_model::durable::{MachineId, TaskId};
use loopflow_model::id::LfProcessId;
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};

use super::run_admission::InitialRun;
use super::task_work::{self, TaskGraphClaim, END};
use super::SqliteStore;
use crate::{StoreError, StoreResult};

pub(super) fn park_in(tx: &Transaction<'_>, task: &TaskId, payload: &str) -> StoreResult<()> {
    tx.execute(
        "INSERT INTO run_steps(run_id,started_at,stop_kind,stop_generation,stop_payload)
         SELECT run_id,updated_at,'checkpoint',1,?2 FROM standing_runs WHERE task_id=?1",
        params![task.as_str(), payload],
    )?;
    Ok(())
}

pub(super) fn close_stop_in(tx: &Connection, task: &TaskId) -> StoreResult<()> {
    tx.execute(
        "UPDATE run_steps SET ended_at=?2
         WHERE run_id=(SELECT run_id FROM standing_runs WHERE task_id=?1)
           AND stop_kind IS NOT NULL AND ended_at IS NULL",
        params![task.as_str(), crate::rows::now_unix()],
    )?;
    Ok(())
}

pub(super) fn admit_in(
    tx: &Connection,
    task: &TaskId,
    graph: &str,
    step: &str,
    replace: bool,
) -> StoreResult<bool> {
    let now = crate::rows::now_unix();
    if replace {
        close_stop_in(tx, task)?;
        tx.execute(
            "UPDATE runs SET replaced_at=?2
             WHERE task_id=?1 AND is_primary=1 AND replaced_at IS NULL",
            params![task.as_str(), now],
        )?;
    }
    Ok(tx.execute(
        "INSERT INTO runs(task_id,workspace_id,graph,step,updated_at)
         SELECT t.id, w.id, ?2, ?3, ?4 FROM tasks t
         LEFT JOIN workspaces w ON w.work_id=t.id AND w.repo_id=t.repository_id AND w.ended_at IS NULL
         WHERE t.id=?1 AND NOT EXISTS(SELECT 1 FROM standing_runs WHERE task_id=?1)",
        params![task.as_str(), graph, step, now],
    )? > 0)
}

impl SqliteStore {
    /// Commit a prepared continuation and its answer together. The caller
    /// prepares the next cursor outside the lock and starts the carrier only
    /// on Accepted. A concurrent caller sees the exact winning answer.
    pub fn answer_checkpoint(
        &self,
        reply: &CheckpointReplyRequest,
        from: &MachineId,
        next: &InitialRun,
    ) -> StoreResult<CheckpointReplyResult> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        if let CheckpointReading::Answered(answer) = checkpoint_in(&conn, reply)? {
            return Ok(CheckpointReplyResult::AlreadyAnswered { answer });
        }
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let result = answer_in(&tx, reply, from, next)?;
        if matches!(result, CheckpointReplyResult::Accepted { .. }) {
            tx.commit()?;
        }
        Ok(result)
    }

    /// Whose checkpoint this is while it waits, or the answer that ended it.
    /// `Stale` when this exact step and generation never waited here.
    pub fn checkpoint(&self, reply: &CheckpointReplyRequest) -> StoreResult<CheckpointReading> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        checkpoint_in(&conn, reply)
    }
}

#[derive(Debug)]
pub enum CheckpointReading {
    Waiting {
        task: TaskId,
        run_id: String,
        arrival: LfProcessId,
    },
    Answered(CheckpointAnswer),
}

fn stale(reply: &CheckpointReplyRequest) -> StoreError {
    StoreError::Stale(format!("Checkpoint {} no longer waits", reply.run_step_id))
}

fn checkpoint_in(
    conn: &Connection,
    reply: &CheckpointReplyRequest,
) -> StoreResult<CheckpointReading> {
    let generation = i64::try_from(reply.generation).map_err(|_| stale(reply))?;
    let Some((ended, run_id, task, arrival, answer)) = conn
        .query_row(
            "SELECT s.ended_at,s.run_id,r.task_id,json_extract(s.stop_payload,'$.id'),
                s.answered_at,s.answered_value,s.answered_from
         FROM run_steps s JOIN runs r USING(run_id)
         WHERE s.id=?1 AND s.stop_generation=?2 AND s.stop_kind='checkpoint'",
            params![reply.run_step_id.as_str(), generation],
            |row| {
                let answer = row
                    .get::<_, Option<i64>>(4)?
                    .map(|at| -> rusqlite::Result<_> {
                        Ok(CheckpointAnswer {
                            run_step_id: reply.run_step_id.clone(),
                            generation: reply.generation,
                            answered_at: at,
                            answered_value: row.get(5)?,
                            answered_from: MachineId::from_raw(row.get::<_, String>(6)?),
                        })
                    })
                    .transpose()?;
                Ok((
                    row.get::<_, Option<i64>>(0)?,
                    row.get(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<LfProcessId>>(3)?,
                    answer,
                ))
            },
        )
        .optional()?
    else {
        return Err(stale(reply));
    };
    if let Some(answer) = answer {
        return Ok(CheckpointReading::Answered(answer));
    }
    let arrival = arrival
        .filter(|_| ended.is_none())
        .ok_or_else(|| stale(reply))?;
    Ok(CheckpointReading::Waiting {
        task: TaskId::from_raw(task),
        run_id,
        arrival,
    })
}

fn answer_in(
    tx: &Transaction<'_>,
    reply: &CheckpointReplyRequest,
    from: &MachineId,
    next: &InitialRun,
) -> StoreResult<CheckpointReplyResult> {
    let (task, run_id, arrival) = match checkpoint_in(tx, reply)? {
        CheckpointReading::Answered(answer) => {
            return Ok(CheckpointReplyResult::AlreadyAnswered { answer });
        }
        CheckpointReading::Waiting {
            task,
            run_id,
            arrival,
        } => (task, run_id, arrival),
    };
    let saved = task_work::task_graph_row(tx, &task)?
        .filter(|saved| saved.run_id.as_str() == run_id && saved.run.is_none())
        .ok_or_else(|| stale(reply))?;
    let advanced = match next {
        InitialRun::Carried {
            cursor,
            id,
            started,
        } => task_work::start_run_in(
            tx,
            &task,
            TaskGraphClaim {
                graph: &saved.graph,
                step: &saved.step,
                stopped: None,
                arrival: Some(&arrival),
            },
            cursor,
            (id, started),
        )?,
        InitialRun::At(step) => {
            let advanced = task_work::set_step_in(tx, &task, step)?;
            if advanced && step == END && !super::task_pause::is_paused_in(tx, &task)? {
                super::children::request_completion_in(tx, &task, None)?;
            }
            advanced
        }
    };
    if !advanced {
        return Err(stale(reply));
    }
    let answered_at = crate::rows::now_unix();
    let written = tx.execute(
        "UPDATE run_steps SET answered_at=?2,answered_value=?3,answered_from=?4
         WHERE id=?1 AND stop_generation=?5 AND answered_at IS NULL AND ended_at IS NOT NULL",
        params![
            reply.run_step_id.as_str(),
            answered_at,
            reply.value,
            from.as_str(),
            reply.generation as i64
        ],
    )?;
    if written != 1 {
        return Err(stale(reply));
    }
    Ok(CheckpointReplyResult::Accepted {
        answer: CheckpointAnswer {
            run_step_id: reply.run_step_id.clone(),
            generation: reply.generation,
            answered_at,
            answered_value: reply.value.clone(),
            answered_from: from.clone(),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    use loopflow_model::id::{RunId, RunStepId, WorkspaceId};

    use crate::graph::{CompiledGraph, GraphPosition};
    use crate::graph_process::{ExecutionStart, GraphContinuation};
    use crate::migration_runner::{apply_before_migration, upgrade_from_migration};
    use crate::test_fixture;

    #[test]
    fn migrated_checkpoint_replies_advance_once_and_keep_quota_recovery() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("store.db");
        let task = TaskId::new();
        let run = RunId::new();
        let workspace = WorkspaceId::new();
        let arrival = LfProcessId::new();
        let old_attempt = LfProcessId::new();
        let old_step = LfProcessId::new();
        let graph = CompiledGraph {
            name: "proof".into(),
            steps: vec![],
        };
        let compiled = serde_json::to_string(&graph).unwrap();
        let conn = Connection::open(&path).unwrap();
        let slug = "single_writer_run_session_steer_move";
        apply_before_migration(
            &test_fixture::observers(),
            &test_fixture::build(),
            &conn,
            slug,
        );
        let repo = "repo_11111111111111111111111111111111";
        conn.execute(
            "INSERT INTO repository_plans(id,repo,selected) VALUES(?1,'/repo',1)",
            [repo],
        )
        .unwrap();
        conn.execute("INSERT INTO tasks(id,repository_id,issue_identifier,created_at) VALUES(?1,?2,'PROOF-1',1)",
            params![task.as_str(), repo]).unwrap();
        conn.execute(
            "INSERT INTO workspaces(id,work_id,repo_id,path) VALUES(?1,?2,?3,'/repo/proof')",
            params![workspace.as_str(), task.as_str(), repo],
        )
        .unwrap();
        let parked =
            serde_json::json!({"id":arrival,"graph_process":old_attempt,"cursor":{"index":1}})
                .to_string();
        conn.execute("INSERT INTO task_graphs(task_id,run_id,graph,step,updated_at,breakpoint) VALUES(?1,?2,?3,'review',3,?4)",
            params![task.as_str(),run.as_str(),compiled,parked]).unwrap();
        conn.execute("INSERT INTO graph_processes(lf_process_id,graph,compiled,task_id,started_at,ended_at,parked,task_carrier_id)
            VALUES(?1,'proof',?2,?3,1,3,'{\"name\":\"review\"}',?4)",
            params![old_attempt,compiled,task.as_str(),arrival]).unwrap();
        conn.execute("INSERT INTO graph_process_steps(graph_lf_process_id,lf_process_id,node,iterations,started_at,ended_at)
            VALUES(?1,?2,0,'[]',1,2)", params![old_attempt,old_step]).unwrap();
        conn.execute(
            "INSERT INTO agent_limit_recoveries(lf_process_id,provider,reason,updated_at)
            VALUES(?1,'codex','released limit',2)",
            [&old_step],
        )
        .unwrap();
        upgrade_from_migration(
            &test_fixture::observers(),
            &test_fixture::build(),
            &conn,
            slug,
        );

        let stop: String = conn
            .query_row(
                "SELECT s.id FROM run_steps s JOIN runs r USING(run_id)
             WHERE s.run_id=?1 AND s.stop_kind='checkpoint' AND s.stop_generation=1
               AND s.ended_at IS NULL AND r.workspace_id=?2",
                params![run.as_str(), workspace.as_str()],
                |row| row.get(0),
            )
            .unwrap();
        let stop = RunStepId::parse(&stop).unwrap();
        let store = test_fixture::open(&path).unwrap();
        assert!(
            !store.has_unfinished_execution().unwrap(),
            "a checkpoint is not a live process"
        );
        assert!(
            matches!(store.require_new_run(&task), Err(StoreError::Stale(message)) if message.contains(run.as_str()))
        );
        assert_eq!(
            store
                .agent_limit_recovery(&old_step)
                .unwrap()
                .unwrap()
                .reason,
            "released limit"
        );

        let reply = |generation, value: &str| CheckpointReplyRequest {
            run_step_id: stop.clone(),
            generation,
            value: value.into(),
        };
        let start = ExecutionStart::reserved(4);
        let prepare = |id: &LfProcessId| InitialRun::Carried {
            cursor: r#"{"index":2}"#.into(),
            id: id.clone(),
            started: start.clone(),
        };
        assert!(matches!(
            store.answer_checkpoint(
                &reply(2, "stale"),
                &MachineId::new(),
                &prepare(&LfProcessId::new())
            ),
            Err(StoreError::Stale(_))
        ));

        let [first, second] = [LfProcessId::new(), LfProcessId::new()];
        let [laptop, mini] = [MachineId::new(), MachineId::new()];
        let other = test_fixture::open(&path).unwrap();
        let barrier = std::sync::Barrier::new(2);
        let attempt =
            |store: &SqliteStore, value: &str, from: &MachineId, carrier: &LfProcessId| {
                barrier.wait();
                let mut result = None;
                let statements = crate::query_plans::statements(store, || {
                    result = Some(
                        store
                            .answer_checkpoint(&reply(1, value), from, &prepare(carrier))
                            .unwrap(),
                    );
                });
                (result.unwrap(), statements)
            };
        let ((left, left_sql), (right, right_sql)) = std::thread::scope(|scope| {
            let child = scope.spawn(|| attempt(&other, "revise", &mini, &second));
            (
                attempt(&store, "ship", &laptop, &first),
                child.join().unwrap(),
            )
        });
        let (answer, expected, winner, loser) = match (left, right) {
            (
                CheckpointReplyResult::Accepted { answer },
                CheckpointReplyResult::AlreadyAnswered { answer: expected },
            ) => {
                assert_eq!(
                    (answer.answered_from.clone(), answer.answered_value.as_str()),
                    (laptop, "ship")
                );
                (answer, expected, first, second)
            }
            (
                CheckpointReplyResult::AlreadyAnswered { answer: expected },
                CheckpointReplyResult::Accepted { answer },
            ) => {
                assert_eq!(
                    (answer.answered_from.clone(), answer.answered_value.as_str()),
                    (mini, "revise")
                );
                (answer, expected, second, first)
            }
            results => panic!("exactly one caller must advance: {results:?}"),
        };
        assert_eq!(answer, expected);
        let scans = crate::query_plans::growing_scans(&store, &[left_sql, right_sql].concat());
        assert!(scans.is_empty(), "{scans:#?}");
        let saved = store.task_graph_row(&task).unwrap().unwrap();
        assert_eq!(saved.run_id, run);
        assert!(saved.breakpoint.is_none());
        let (cursor, carrier) = saved.run.unwrap();
        assert_eq!((cursor.as_str(), &carrier.id), (r#"{"index":2}"#, &winner));
        crate::query_plans::assert_no_empty_writes(&store, || {
            assert_eq!(
                store
                    .answer_checkpoint(&reply(1, "replayed"), &MachineId::new(), &prepare(&loser))
                    .unwrap(),
                CheckpointReplyResult::AlreadyAnswered { answer }
            );
        });

        let record = |attempt: &LfProcessId, carrier: &LfProcessId| {
            store.record_graph(
                attempt,
                &graph,
                Some(&task),
                &start,
                None,
                None,
                None,
                Some(GraphContinuation::TaskCarrier(carrier)),
            )
        };
        assert!(matches!(
            record(&LfProcessId::new(), &loser),
            Err(StoreError::Stale(_))
        ));
        let next_attempt = LfProcessId::new();
        let next_step = LfProcessId::new();
        record(&next_attempt, &winner).unwrap();
        store
            .record_graph_step(
                &next_attempt,
                &next_step,
                &GraphPosition {
                    key: 1,
                    iterations: vec![],
                },
                &start,
            )
            .unwrap();
        store
            .record_agent_limit_recovery(&next_step, "codex", "new limit", Some(50), None)
            .unwrap();
        assert_eq!(
            store
                .agent_limit_recovery(&next_step)
                .unwrap()
                .unwrap()
                .retry_at,
            Some(50)
        );
        let linked: String = conn.query_row(
            "SELECT s.run_id FROM run_steps s JOIN run_attempts a ON a.lf_process_id=s.graph_lf_process_id
             WHERE s.lf_process_id=?1 AND s.run_id=a.run_id", [&next_step], |row| row.get(0)).unwrap();
        assert_eq!(linked, run.as_str());
        let legacy: (i64, i64, i64) = conn.query_row(
            "SELECT (SELECT count(*) FROM task_graphs WHERE breakpoint IS NOT NULL),
                    (SELECT count(*) FROM graph_processes), (SELECT count(*) FROM graph_process_steps)",
            [], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?))).unwrap();
        assert_eq!(legacy, (1, 1, 1));
        let broken_key: Option<String> = conn
            .query_row("PRAGMA foreign_key_check", [], |row| row.get(0))
            .optional()
            .unwrap();
        assert!(broken_key.is_none(), "{broken_key:?}");
    }
}
