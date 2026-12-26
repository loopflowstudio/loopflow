//! Machine-local Workspace and Run admission. Git placement and launch are
//! the caller's responsibility, on either side of the commit.

use std::path::Path;

use loopflow_model::durable::{MachineId, TaskId};
use loopflow_model::id::{LfProcessId, LfSessionId, RunId, RunStepId, WorkspaceId};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};

use super::creation::{self, CreationIdentity};
use super::task_ownership::OwnershipFacts;
use super::task_work::{self, END, START};
use super::{Auto, AutoState, SqliteStore};
use crate::graph_process::ExecutionStart;
use crate::work::task::TaskPr;
use crate::{StoreError, StoreResult};

pub const KIND: &str = "run.admit";

/// The result of the commit, not a snapshot of the Workspace or Run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunAdmissionIds {
    pub workspace_id: WorkspaceId,
    pub run_id: RunId,
}

#[derive(Debug)]
pub enum InitialRun {
    At(String),
    Carried {
        cursor: String,
        id: LfProcessId,
        started: ExecutionStart,
    },
}

#[derive(Debug, Clone, Copy)]
pub enum PrimaryRun<'a> {
    Refuse(&'a CreationIdentity),
    Continue {
        expected: Option<&'a task_work::SavedTaskGraphRow>,
        replace: bool,
        converted: bool,
        arrival: Option<&'a LfProcessId>,
        /// Recorded on the checkpoint `arrival` parked at, if continuing
        /// answers it.
        answer: Option<ArrivalAnswer<'a>>,
    },
}

/// Who continued a parked checkpoint, and with what.
#[derive(Debug, Clone, Copy)]
pub struct ArrivalAnswer<'a> {
    pub value: &'a str,
    pub from: &'a MachineId,
    pub by: Option<&'a LfSessionId>,
}

#[derive(Debug)]
pub struct PreparedRunAdmission<'a> {
    pub task: &'a TaskId,
    pub primary: PrimaryRun<'a>,
    pub ownership: &'a OwnershipFacts,
    /// Path and initial PR evidence, if a reservation is needed.
    pub placement: Option<(&'a Path, TaskPr)>,
    pub graph: &'a str,
    pub initial: &'a InitialRun,
    /// Auto state read when choosing which steps this Run meets.
    pub expected_auto: Option<AutoState>,
    /// A configured default (only when unset), or explicit auto on.
    pub auto: Option<(&'a Auto, bool)>,
}

pub(super) fn ids_in(conn: &Connection, task: &str) -> StoreResult<Option<RunAdmissionIds>> {
    Ok(conn
        .query_row(
            "SELECT c.id,g.run_id FROM tasks t
         JOIN workspaces c ON c.work_id=t.id AND c.repo_id=t.repository_id AND c.ended_at IS NULL
         JOIN primary_runs g ON g.task_id=t.id AND g.workspace_id=c.id
         WHERE t.id=?1 AND t.planning_deleted_at IS NULL",
            [task],
            |row| {
                Ok(RunAdmissionIds {
                    workspace_id: WorkspaceId::from_raw(row.get::<_, String>(0)?),
                    run_id: RunId::from_raw(row.get::<_, String>(1)?),
                })
            },
        )
        .optional()?)
}

fn replay_in(
    conn: &Connection,
    identity: &CreationIdentity,
) -> StoreResult<Option<RunAdmissionIds>> {
    if !creation::check_creation_in(conn, identity)? {
        return Ok(None);
    }
    let result: String = conn.query_row(
        "SELECT result FROM creation_receipts WHERE request_id=?1",
        [&identity.request_id],
        |row| row.get(0),
    )?;
    Ok(Some(serde_json::from_str(&result)?))
}

/// Registration has to belong to this carrier, not merely to the same Work.
pub(super) fn registered_in(
    conn: &Connection,
    task: &TaskId,
    carrier: &LfProcessId,
) -> StoreResult<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM run_attempts WHERE task_carrier_id=?1 AND task_id=?2)",
        params![carrier, task.as_str()],
        |row| row.get(0),
    )?)
}

#[derive(Debug, Deserialize, Serialize)]
pub struct AdmissionCarrier {
    pub carrier_id: LfProcessId,
}

#[derive(Debug)]
pub struct AdmittedWorkspace {
    pub workspace: super::machine_state::WorkspaceFacts,
    pub run: super::runs::RunHeader,
}

impl SqliteStore {
    pub fn require_new_run(&self, task: &TaskId) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        require_new_run_in(&conn, task)
    }

    /// The live answer's identity, saved position, and PR facts in one snapshot.
    pub fn admitted_workspace(
        &self,
        task_id: &TaskId,
        expected: &RunAdmissionIds,
    ) -> StoreResult<Option<AdmittedWorkspace>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let conn = conn.savepoint()?;
        let Some(workspace) = super::workspaces::workspace_in(&conn, &expected.workspace_id)?
            .filter(|workspace| workspace.work_id.as_ref() == Some(task_id))
        else {
            return Ok(None);
        };
        let Some(run) = super::runs::run_header_in(&conn, &expected.run_id)?
            .filter(|run| run.work.as_ref() == Some(task_id))
        else {
            return Ok(None);
        };
        let workspace = super::machine_state::workspace_facts_in(&conn, vec![workspace])?
            .pop()
            .expect("one reading for the admitted Workspace");
        Ok(Some(AdmittedWorkspace { workspace, run }))
    }

    /// Reserve a Workspace, take up a new Run and record the receipt in one
    /// write. Replays recover the original IDs even if the Run was replaced.
    /// Read the receipt disposition before continuing any post-commit work.
    pub fn admit_workspace_and_run(
        &self,
        input: PreparedRunAdmission<'_>,
    ) -> StoreResult<RunAdmissionIds> {
        let PreparedRunAdmission {
            task,
            primary,
            ownership,
            placement,
            graph,
            initial,
            expected_auto,
            auto,
        } = input;
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        if let PrimaryRun::Refuse(identity) = primary {
            if let Some(ids) = replay_in(&conn, identity)? {
                return Ok(ids);
            }
        }
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (receipt, existing) = match primary {
            PrimaryRun::Refuse(identity) => {
                if let Some(ids) = replay_in(&tx, identity)? {
                    return Ok(ids);
                }
                require_new_run_in(&tx, task)?;
                (Some(identity), None)
            }
            PrimaryRun::Continue {
                expected, replace, ..
            } => {
                let current = task_work::task_graph_row(&tx, task)?;
                if current.as_ref() != expected {
                    return Err(StoreError::Stale(
                        "The Work's Run changed while preparing admission".into(),
                    ));
                }
                (None, current.filter(|_| !replace))
            }
        };
        if task_work::auto_in(&tx, task)?.map(|auto| auto.state) != expected_auto {
            return Err(StoreError::Stale(
                "The Work's auto setting changed while preparing admission".into(),
            ));
        }
        if matches!(primary, PrimaryRun::Continue { .. }) {
            super::task_pause::clear_in(&tx, task)?;
        }
        super::durable::require_task_launch_in(&tx, task)?;
        if !ownership.matches_task_in(&tx, task)? {
            return Err(StoreError::Stale(
                "Work moved while preparing admission".into(),
            ));
        }
        let placed: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM workspaces WHERE work_id=?1 AND ended_at IS NULL)",
            [task.as_str()],
            |row| row.get(0),
        )?;
        if placed {
            super::task_ownership::claim_in(&tx, task, ownership, false)?;
        } else {
            let (path, pr) = placement.ok_or(StoreError::NotFound)?;
            super::children::place_task_in(&tx, task, path, &pr.slug, &pr, ownership)?;
        }

        let initial_step = match initial {
            InitialRun::At(step) => step,
            InitialRun::Carried { .. } => START,
        };
        if let Some(current) = &existing {
            tx.execute(
                "UPDATE runs SET workspace_id=w.id
                 FROM workspaces w
                 WHERE w.work_id=?1 AND w.ended_at IS NULL
                   AND runs.run_id=?2 AND runs.workspace_id IS NOT w.id",
                params![task.as_str(), current.run_id.as_str()],
            )?;
        } else {
            super::runs::admit_in(
                &tx,
                task,
                graph,
                initial_step,
                matches!(
                    primary,
                    PrimaryRun::Refuse(_) | PrimaryRun::Continue { replace: true, .. }
                ),
            )?;
        }
        let (arrival, answer) = match primary {
            PrimaryRun::Continue {
                arrival, answer, ..
            } => (arrival, answer),
            PrimaryRun::Refuse(_) => (None, None),
        };
        // Reopening preserves the arrival payload. Capture the open step
        // before the cursor moves and closes it.
        let checkpoint = if let Some((arrival, answer)) = arrival.zip(answer) {
            let (step, generation) = tx
                .query_row(
                    "SELECT id,stop_generation FROM run_steps
                     WHERE run_id=(SELECT run_id FROM primary_runs WHERE task_id=?1)
                       AND stop_kind='checkpoint' AND ended_at IS NULL
                       AND json_extract(stop_payload,'$.id')=?2",
                    params![task.as_str(), arrival.as_str()],
                    |row| Ok((RunStepId::from_raw(row.get::<_, String>(0)?), row.get(1)?)),
                )
                .optional()?
                .ok_or_else(|| StoreError::Stale("The checkpoint no longer waits".into()))?;
            Some((step, generation, answer))
        } else {
            None
        };
        match initial {
            InitialRun::At(step) => {
                if existing.is_some() {
                    task_work::set_step_in(&tx, task, step)?;
                }
                if step == END {
                    super::runs::complete_work_at_end(&tx, task)?;
                }
            }
            InitialRun::Carried {
                cursor,
                id,
                started,
            } => {
                let from = task_work::TaskGraphClaim {
                    graph: existing.as_ref().map_or(graph, |row| row.graph.as_str()),
                    step: existing.as_ref().map_or(START, |row| row.step.as_str()),
                    stopped: existing
                        .as_ref()
                        .and_then(|row| row.run.as_ref())
                        .map(|(_, carrier)| &carrier.id),
                    arrival,
                };
                if !task_work::start_run_in(&tx, task, from, cursor, (id, started))? {
                    return Err(StoreError::Stale(
                        "The Work's Run changed while setting out".into(),
                    ));
                }
            }
        }
        if let Some((step, generation, answer)) = checkpoint {
            super::runs::record_answer_in(&tx, &step, generation, answer)?;
        }
        if matches!(
            primary,
            PrimaryRun::Continue {
                converted: true,
                ..
            }
        ) {
            task_work::rewrite_capture_in(&tx, task, graph)?;
        }
        if let Some((mark, unset_only)) = auto {
            task_work::set_task_auto_in(&tx, task, mark, unset_only)?;
        }
        let ids = ids_in(&tx, task.as_str())?.ok_or(StoreError::NotFound)?;
        if let Some(identity) = receipt {
            creation::insert_in(
                &tx,
                identity,
                Some(task.as_str()),
                None,
                None,
                "admitted",
                Some(&serde_json::to_value(&ids)?),
            )?;
            if let InitialRun::Carried { id, .. } = initial {
                set_carrier_in(&tx, &identity.request_id, id)?;
            }
        }
        tx.commit()?;
        Ok(ids)
    }

    pub fn admission_carrier_registered(
        &self,
        task: &TaskId,
        carrier: &LfProcessId,
    ) -> StoreResult<bool> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        registered_in(&conn, task, carrier)
    }

    /// The caller observed the original carrier dead outside SQL. A Graph
    /// registering on its behalf and this reattachment cannot both win.
    pub fn reattach_admitted_run(
        &self,
        task: &TaskId,
        request: &str,
        run: &RunId,
        old: &LfProcessId,
        (new, started): (&LfProcessId, &ExecutionStart),
        ownership: &OwnershipFacts,
    ) -> StoreResult<bool> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if registered_in(&tx, task, old)? {
            return Ok(false);
        }
        super::task_ownership::check_execution_in(&tx, task, ownership)?;
        let changed = tx.execute(
            "UPDATE runs SET lf_process_id=?4,run_pid=?5,run_os_started_at=?6,run_died_at=NULL,updated_at=?7
             WHERE task_id=?1 AND run_id=?2 AND lf_process_id=?3 AND replaced_at IS NULL",
            params![task.as_str(), run.as_str(), old, new, started.pid, started.os_started_at, crate::rows::now_unix()],
        )? != 0;
        if changed {
            set_carrier_in(&tx, request, new)?;
        }
        tx.commit()?;
        Ok(changed)
    }
}

fn require_new_run_in(conn: &Connection, task: &TaskId) -> StoreResult<()> {
    let run: Option<String> = conn
        .query_row(
            "SELECT run_id FROM primary_runs WHERE task_id=?1 AND ended_at IS NULL",
            [task.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(run) = run {
        return Err(StoreError::Stale(format!(
            "Run {run} already stands on this Work. Use `lf run {task}` to continue."
        )));
    }
    Ok(())
}

fn set_carrier_in(conn: &Connection, request: &str, carrier: &LfProcessId) -> StoreResult<()> {
    conn.execute(
        "UPDATE creation_receipts SET launch=?2 WHERE request_id=?1",
        params![
            request,
            serde_json::to_string(&AdmissionCarrier {
                carrier_id: carrier.clone()
            })?
        ],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query_plans::{assert_no_empty_writes, growing_scans, statements};
    use crate::sqlite::creation::RecoveryDisposition;
    use crate::test_fixture as fixture;

    const GRAPH: &str = r#"{"name":"proof","steps":[]}"#;

    fn identity(id: &str) -> CreationIdentity {
        CreationIdentity {
            request_id: id.to_owned(),
            kind: KIND,
            fingerprint: "proof".into(),
            run: true,
        }
    }

    #[test]
    fn run_admission_commits_once_and_recovers_an_unrealized_workspace() {
        let (home, store, task, pr) = fixture::task();
        let path = home.path().join("not-yet-created");
        let task = store
            .create_task(&crate::work::task::NewTask {
                id: task.id,
                repository_id: task.repository_id,
                project_id: None,
                parent_task_id: None,
                title: task.title,
                description: task.description,
                due_date: None,
            })
            .unwrap();
        let me = fixture::ownership(&store, store.task_scope(&task.id).unwrap());
        let original = identity("original");
        let carrier = LfProcessId::new();
        let started = ExecutionStart::reserved(100);

        let invalid = InitialRun::Carried {
            cursor: "invalid JSON".into(),
            id: carrier,
            started,
        };
        let review = InitialRun::At("review".into());
        let elsewhere = InitialRun::At("elsewhere".into());
        let prepared = |initial| PreparedRunAdmission {
            task: &task.id,
            primary: PrimaryRun::Refuse(&original),
            ownership: &me,
            placement: Some((&path, pr.clone())),
            graph: GRAPH,
            initial,
            expected_auto: None,
            auto: None,
        };
        // This fails after both checkout reservation and Graph insertion.
        let failed = store.admit_workspace_and_run(prepared(&invalid));
        assert!(matches!(failed, Err(StoreError::Sqlite(_))));
        assert!(store.task_checkout(&task.id).unwrap().is_none());
        assert!(store.task_graph_row(&task.id).unwrap().is_none());
        assert!(store.creation_receipt("original").unwrap().is_none());

        let mut ids = None;
        let traced = assert_no_empty_writes(&store, || {
            statements(&store, || {
                ids = Some(store.admit_workspace_and_run(prepared(&review)).unwrap());
            })
        });
        assert_eq!(
            traced
                .iter()
                .filter(|sql| sql.trim() == "BEGIN IMMEDIATE")
                .count(),
            1,
            "{traced:?}"
        );
        assert_eq!(
            traced.iter().filter(|sql| sql.trim() == "COMMIT").count(),
            1
        );
        let scans = growing_scans(&store, &traced);
        assert!(scans.is_empty(), "{scans:#?}");
        let ids = ids.unwrap();
        assert!(!path.exists(), "the commit must not create the worktree");
        drop(store);

        let store = fixture::open(&home.path().join("loopflow.db")).unwrap();
        let receipt = store.creation_receipt("original").unwrap().unwrap();
        assert_eq!(receipt.disposition, RecoveryDisposition::Continue);
        assert_eq!(receipt.result, Some(serde_json::to_value(&ids).unwrap()));
        assert_eq!(
            assert_no_empty_writes(&store, || store.admit_workspace_and_run(prepared(&review)))
                .unwrap(),
            ids
        );
        let checkout = store.task(&task.id).unwrap().unwrap();
        assert_eq!(checkout.worktree.as_deref(), Some(path.as_path()));
        assert_eq!(checkout.branch, pr.branch);
        assert_eq!(checkout.base_commit, pr.base_commit);

        let mut changed = original.clone();
        changed.fingerprint = "changed".into();
        for rejected in [&changed, &identity("fresh")] {
            let result = store.admit_workspace_and_run(PreparedRunAdmission {
                primary: PrimaryRun::Refuse(rejected),
                ..prepared(&elsewhere)
            });
            let Err(StoreError::Stale(message)) = result else {
                panic!("{result:?}")
            };
            if rejected.request_id == "fresh" {
                assert!(message.contains(ids.run_id.as_str()), "{message}");
            } else {
                assert!(message.contains("different content"), "{message}");
            }
        }
        assert_eq!(
            store.task_graph_row(&task.id).unwrap().unwrap().step,
            "review"
        );
        assert!(store.creation_receipt("fresh").unwrap().is_none());
        store.advance_creation("original", "placed", None).unwrap();
        assert_eq!(
            store
                .creation_receipt("original")
                .unwrap()
                .unwrap()
                .disposition,
            RecoveryDisposition::Continue
        );
        store
            .advance_creation("original", "complete", None)
            .unwrap();
        assert_eq!(
            store
                .creation_receipt("original")
                .unwrap()
                .unwrap()
                .disposition,
            RecoveryDisposition::Complete
        );
        store
            .take_up_task_graph(&task.id, r#"{"name":"other","steps":[]}"#)
            .unwrap();
        let traced = statements(&store, || {
            assert_eq!(
                store
                    .creation_receipt("original")
                    .unwrap()
                    .unwrap()
                    .disposition,
                RecoveryDisposition::Complete
            );
        });
        let scans = growing_scans(&store, &traced);
        assert!(scans.is_empty(), "{scans:#?}");
        store.advance_creation("original", "placed", None).unwrap();
        assert_eq!(
            store
                .creation_receipt("original")
                .unwrap()
                .unwrap()
                .disposition,
            RecoveryDisposition::Inspect
        );
    }

    #[test]
    fn run_admission_requires_explicit_takeover_even_on_the_same_machine() {
        let (_home, store, task) = fixture::store_with_task();
        let mut me = fixture::ownership(&store, store.task_scope(&task).unwrap());
        me.person.id = None;
        me.person.key = None;
        assert!(matches!(
            store.check_execution_ownership(&task, &me),
            Err(StoreError::TaskHeld { .. })
        ));
        me.person.name = Some("Grace".into());
        me.person.key = Some("grace@example.com".into());
        let admit = || {
            store.admit_workspace_and_run(PreparedRunAdmission {
                task: &task,
                primary: PrimaryRun::Refuse(&identity("takeover")),
                ownership: &me,
                placement: None,
                graph: GRAPH,
                initial: &InitialRun::At("review".into()),
                expected_auto: None,
                auto: None,
            })
        };
        let refusal = admit().unwrap_err();
        assert!(refusal
            .to_string()
            .contains("PROBE-1 is held by Fixture on "));
        assert!(refusal.to_string().contains("lf work claim PROBE-1"));
        assert_eq!(store.saved_task_ownership(&task).unwrap().1.log.len(), 1);
        assert!(store.task_graph_row(&task).unwrap().is_none());
        assert!(store.creation_receipt("takeover").unwrap().is_none());

        let claim = store
            .claim_task_prepared(&task, &me)
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(claim.person_key, me.person.key);
        admit().unwrap();
        assert_eq!(store.saved_task_ownership(&task).unwrap().1.log.len(), 2);
        assert!(store.creation_receipt("takeover").unwrap().is_some());
    }

    #[test]
    fn run_admission_serializes_two_requests_on_an_existing_workspace() {
        let (home, store, task) = fixture::store_with_task();
        let me = fixture::ownership(&store, store.task_scope(&task).unwrap());
        let original_workspace: String = store
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT id FROM workspaces WHERE work_id=?1 AND ended_at IS NULL",
                [task.as_str()],
                |row| row.get(0),
            )
            .unwrap();
        let other = fixture::open(&home.path().join("loopflow.db")).unwrap();
        let barrier = std::sync::Barrier::new(2);
        let launch = |store: &SqliteStore, request, carrier: LfProcessId| {
            barrier.wait();
            store.admit_workspace_and_run(PreparedRunAdmission {
                task: &task,
                primary: PrimaryRun::Refuse(&identity(request)),
                ownership: &me,
                placement: None,
                graph: GRAPH,
                initial: &InitialRun::Carried {
                    cursor: r#"{"index":0}"#.into(),
                    id: carrier,
                    started: ExecutionStart::reserved(100),
                },
                expected_auto: None,
                auto: None,
            })
        };
        let carriers = [LfProcessId::new(), LfProcessId::new()];
        let results = std::thread::scope(|scope| {
            let one = scope.spawn(|| launch(&store, "first", carriers[0].clone()));
            let two = launch(&other, "second", carriers[1].clone());
            [one.join().unwrap(), two]
        });
        let winner = results.iter().position(Result::is_ok).unwrap();
        let ids = results[winner].as_ref().unwrap();
        assert!(
            matches!(&results[1 - winner], Err(StoreError::Stale(message)) if message.contains(ids.run_id.as_str()))
        );
        assert_eq!(ids.workspace_id.as_str(), original_workspace);
        let row = store.task_graph_row(&task).unwrap().unwrap();
        let (cursor, carrier) = row.run.unwrap();
        assert_eq!(carrier.id, carriers[winner]);
        assert_eq!(cursor, r#"{"index":0}"#);
        assert_eq!(
            ids_in(&store.conn.lock().unwrap(), task.as_str())
                .unwrap()
                .as_ref(),
            Some(ids)
        );
        let receipts = ["first", "second"].map(|id| store.creation_receipt(id).unwrap().is_some());
        assert!(receipts[winner] && !receipts[1 - winner]);
    }

    #[test]
    fn run_admission_reuses_the_slot_of_an_ended_run_without_erasing_it() {
        let (_home, store, task) = fixture::store_with_task();
        let ownership = fixture::ownership(&store, store.task_scope(&task).unwrap());
        let request = |identity, step: &str| {
            store.admit_workspace_and_run(PreparedRunAdmission {
                task: &task,
                primary: PrimaryRun::Refuse(identity),
                ownership: &ownership,
                placement: None,
                graph: GRAPH,
                initial: &InitialRun::At(step.into()),
                expected_auto: None,
                auto: None,
            })
        };
        let first = identity("first");
        let old = request(&first, END).unwrap();
        let second = identity("second");
        let new = request(&second, START).unwrap();
        assert_eq!(old.workspace_id, new.workspace_id);
        assert_ne!(old.run_id, new.run_id);
        assert_eq!(request(&first, END).unwrap(), old);
        assert!(
            matches!(store.require_new_run(&task), Err(StoreError::Stale(message)) if message.contains(new.run_id.as_str()))
        );
        let answer = store.admitted_workspace(&task, &old).unwrap().unwrap();
        assert!(matches!(
            answer.run.position,
            super::super::runs::RunPosition::Replaced(_)
        ));
        assert_eq!(answer.workspace.workspace.ended_at, None);
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE workspaces SET ended_at=42 WHERE id=?1",
                [old.workspace_id.as_str()],
            )
            .unwrap();
        let answer = store.admitted_workspace(&task, &old).unwrap().unwrap();
        assert!(matches!(
            answer.run.position,
            super::super::runs::RunPosition::Replaced(_)
        ));
        assert_eq!(answer.workspace.workspace.ended_at, Some(42));
    }

    #[test]
    fn continuing_reopened_work_only_answers_the_restored_step() {
        use crate::sqlite::runs::{admit_in, park_in, CheckpointReading};

        let (_home, store, task) = fixture::store_with_task();
        let arrival = LfProcessId::new();
        {
            let mut conn = store.conn.lock().unwrap();
            let tx = conn.transaction().unwrap();
            admit_in(&tx, &task, GRAPH, "review", false).unwrap();
            park_in(&tx, &task, &serde_json::json!({"id": arrival}).to_string()).unwrap();
            tx.commit().unwrap();
        }
        let waiting = || store.waiting_checkpoints().unwrap().pop().unwrap();
        let closed = waiting();
        store
            .abandon(
                &loopflow_model::durable::WorkRef::Task(task.clone()),
                "done",
            )
            .unwrap();
        store.reopen_task(&task, None).unwrap();
        let restored = waiting();
        let expected = store.task_graph_row(&task).unwrap().unwrap();
        let ownership = fixture::ownership(&store, store.task_scope(&task).unwrap());
        let from = MachineId::new();
        let traced = statements(&store, || {
            store
                .admit_workspace_and_run(PreparedRunAdmission {
                    task: &task,
                    primary: PrimaryRun::Continue {
                        expected: Some(&expected),
                        replace: false,
                        converted: false,
                        arrival: Some(&arrival),
                        answer: Some(ArrivalAnswer {
                            value: "advance",
                            from: &from,
                            by: None,
                        }),
                    },
                    ownership: &ownership,
                    placement: None,
                    graph: GRAPH,
                    initial: &InitialRun::At("next".into()),
                    expected_auto: None,
                    auto: None,
                })
                .unwrap();
        });
        let scans = growing_scans(&store, &traced);
        assert!(scans.is_empty(), "{scans:#?}");
        assert!(matches!(
            store.checkpoint(&closed.run_step_id, Some(1), None),
            Err(StoreError::Stale(_))
        ));
        let CheckpointReading::Answered(answer) = store
            .checkpoint(&restored.run_step_id, Some(2), None)
            .unwrap()
        else {
            panic!("restored checkpoint still waiting");
        };
        assert_eq!(answer.answered_value, "advance");
        assert_eq!(answer.answered_from, from);
    }

    #[test]
    fn run_admission_consumes_a_held_breakpoint_once() {
        let (_home, store, task) = fixture::store_with_task();
        let ownership = fixture::ownership(&store, store.task_scope(&task).unwrap());
        let carrier = LfProcessId::new();
        let start = ExecutionStart::reserved(1);
        let first = store
            .admit_workspace_and_run(PreparedRunAdmission {
                task: &task,
                primary: PrimaryRun::Refuse(&identity("first")),
                ownership: &ownership,
                placement: None,
                graph: GRAPH,
                initial: &InitialRun::Carried {
                    cursor: r#"{"index":0}"#.into(),
                    id: carrier.clone(),
                    started: start.clone(),
                },
                expected_auto: None,
                auto: None,
            })
            .unwrap();
        let graph = crate::graph::CompiledGraph {
            name: "proof".into(),
            steps: vec![],
        };
        let before = LfProcessId::new();
        let register = |id: &LfProcessId, carrier: &LfProcessId| {
            store.record_graph(
                id,
                &graph,
                Some(&task),
                &start,
                None,
                None,
                None,
                Some(crate::graph_process::GraphContinuation::TaskCarrier(
                    carrier,
                )),
            )
        };
        register(&before, &carrier).unwrap();
        store.park_graph(&before, "{}").unwrap();
        store
            .begin_task_pause(
                &task,
                &crate::process::Starter::Person { name: None },
                vec![],
            )
            .unwrap();
        let parked = serde_json::json!({"id":carrier, "graph_process":before}).to_string();
        store
            .arrive_task_graph(
                &task,
                &carrier,
                "review",
                Some((&parked, "Read the review")),
            )
            .unwrap();
        store.settle_task_pause(&task, false).unwrap();
        let expected = store.task_graph_row(&task).unwrap().unwrap();
        let successor = LfProcessId::new();
        let continuation = InitialRun::Carried {
            cursor: r#"{"index":2}"#.into(),
            id: successor.clone(),
            started: start.clone(),
        };
        let admit = |initial| {
            store.admit_workspace_and_run(PreparedRunAdmission {
                task: &task,
                primary: PrimaryRun::Continue {
                    expected: Some(&expected),
                    replace: false,
                    converted: false,
                    arrival: Some(&carrier),
                    answer: None,
                },
                ownership: &ownership,
                placement: None,
                graph: GRAPH,
                initial,
                expected_auto: None,
                auto: None,
            })
        };
        assert_eq!(admit(&continuation).unwrap(), first);
        assert!(matches!(admit(&continuation), Err(StoreError::Stale(_))));
        assert!(!store.is_task_held(&task).unwrap());
        assert!(store
            .task_graph_row(&task)
            .unwrap()
            .unwrap()
            .breakpoint
            .is_none());
        assert!(matches!(
            register(&LfProcessId::new(), &carrier),
            Err(StoreError::Stale(_))
        ));
        let after = LfProcessId::new();
        register(&after, &successor).unwrap();
        let conn = store.conn.lock().unwrap();
        let continued_by: LfProcessId = conn
            .query_row(
                "SELECT continued_by FROM run_attempts WHERE lf_process_id=?1",
                [&before],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(continued_by, after);
    }

    #[test]
    fn run_admission_fences_registration_without_process_trace() {
        let (home, store, mut task, pr) = fixture::task();
        task.worktree = Some(home.path().join("checkout"));
        task.workspace_slug = "checkout".into();
        store.seed_task(&task, &pr, None).unwrap();
        let me = fixture::ownership(&store, store.task_scope(&task.id).unwrap());
        let launch = identity("reattach");
        let old = LfProcessId::new();
        let new = LfProcessId::new();
        let start = ExecutionStart::reserved(1);
        let ids = store
            .admit_workspace_and_run(PreparedRunAdmission {
                task: &task.id,
                primary: PrimaryRun::Refuse(&launch),
                ownership: &me,
                placement: None,
                graph: GRAPH,
                initial: &InitialRun::Carried {
                    cursor: r#"{"index":0}"#.into(),
                    id: old.clone(),
                    started: start.clone(),
                },
                expected_auto: None,
                auto: None,
            })
            .unwrap();
        let attach = |old, new, ownership| {
            store.reattach_admitted_run(
                &task.id,
                &launch.request_id,
                &ids.run_id,
                old,
                (new, &start),
                ownership,
            )
        };
        let mut teammate = fixture::ownership(&store, store.task_scope(&task.id).unwrap());
        teammate.person.id = None;
        teammate.person.key = Some("grace@example.com".into());
        assert!(matches!(
            attach(&old, &new, &teammate),
            Err(StoreError::TaskHeld { .. })
        ));
        assert!(attach(&old, &new, &me).unwrap());
        let record = |attempt, carrier| {
            store.record_graph(
                attempt,
                &crate::graph::CompiledGraph {
                    name: "proof".into(),
                    steps: vec![],
                },
                Some(&task.id),
                &start,
                None,
                None,
                None,
                Some(crate::graph_process::GraphContinuation::TaskCarrier(
                    carrier,
                )),
            )
        };
        let attempt = LfProcessId::new();
        assert!(matches!(record(&attempt, &old), Err(StoreError::Stale(_))));
        assert!(!store.graph_run_recorded(&attempt).unwrap());
        record(&attempt, &new).unwrap();
        assert!(store.admission_carrier_registered(&task.id, &new).unwrap());
        assert!(
            !attach(&new, &old, &me).unwrap(),
            "registration is durable without a Process row"
        );
        let traced = statements(&store, || {
            let live = store.admitted_workspace(&task.id, &ids).unwrap().unwrap();
            assert_eq!(live.workspace.workspace.id, ids.workspace_id);
            assert_eq!(live.run.run_id, ids.run_id);
            let super::super::runs::RunPosition::Primary(primary) = live.run.position else {
                panic!("admitted Run should be the primary");
            };
            assert_eq!(
                primary.latest_attempt.as_ref().map(|run| &run.id),
                Some(&attempt)
            );
        });
        let scans = growing_scans(&store, &traced);
        assert!(scans.is_empty(), "{scans:#?}");
    }
}
