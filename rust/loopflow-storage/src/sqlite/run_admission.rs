//! Machine-local Workspace and Run admission. Git placement and launch are
//! the caller's responsibility, on either side of the commit.

use std::path::Path;

use loopflow_model::durable::TaskId;
use loopflow_model::id::{LfProcessId, RunId, WorkspaceId};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};

use super::creation::{self, CreationIdentity};
use super::task_ownership::OwnershipFacts;
use super::task_work::{self, END, START};
use super::{Auto, SqliteStore};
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
pub enum InitialRun<'a> {
    At(&'a str),
    Carried {
        cursor: &'a str,
        id: &'a LfProcessId,
        started: &'a ExecutionStart,
    },
}

#[derive(Debug)]
pub struct PreparedRunAdmission<'a> {
    pub task: &'a TaskId,
    pub identity: &'a CreationIdentity,
    pub ownership: &'a OwnershipFacts,
    /// Path, Workspace slug and initial PR evidence, if a reservation is needed.
    pub placement: Option<(&'a Path, &'a str, &'a TaskPr)>,
    pub graph: &'a str,
    pub initial: InitialRun<'a>,
    /// Configured auto default, applied only if a person hasn't set a mark.
    pub auto_default: Option<&'a Auto>,
}

pub(super) fn ids_in(conn: &Connection, task: &str) -> StoreResult<Option<RunAdmissionIds>> {
    Ok(conn
        .query_row(
            "SELECT c.workspace_id,g.run_id FROM tasks t
         JOIN task_checkouts c ON c.task_id=t.id JOIN task_graphs g ON g.task_id=t.id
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

impl SqliteStore {
    /// Reserve a Workspace, take up a new Run and record the receipt in one
    /// write. Replays recover the original IDs even if the Run was replaced.
    /// Read the receipt disposition before continuing any post-commit work.
    pub fn admit_workspace_and_run(
        &self,
        input: PreparedRunAdmission<'_>,
    ) -> StoreResult<RunAdmissionIds> {
        let PreparedRunAdmission {
            task,
            identity,
            ownership,
            placement,
            graph,
            initial,
            auto_default,
        } = input;
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        if let Some(ids) = replay_in(&conn, identity)? {
            return Ok(ids);
        }
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(ids) = replay_in(&tx, identity)? {
            return Ok(ids);
        }
        let run: Option<String> = tx
            .query_row(
                "SELECT run_id FROM task_graphs WHERE task_id=?1",
                [task.as_str()],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(run) = run {
            return Err(StoreError::Stale(format!(
                "Run {run} already stands on this Work. Use `lf work run {task}` to continue."
            )));
        }
        super::durable::require_task_launch_in(&tx, task)?;
        if !ownership.matches_task_in(&tx, task)? {
            return Err(StoreError::Stale(
                "Work moved while preparing admission".into(),
            ));
        }
        let placed: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM task_checkouts WHERE task_id=?1)",
            [task.as_str()],
            |row| row.get(0),
        )?;
        if placed {
            super::task_ownership::claim_in(&tx, task, ownership)?;
        } else {
            let (path, slug, pr) = placement.ok_or(StoreError::NotFound)?;
            super::children::place_task_in(&tx, task, path, slug, pr, ownership)?;
        }

        let step = match initial {
            InitialRun::At(step) => step,
            InitialRun::Carried { .. } => START,
        };
        task_work::admit_run_in(&tx, task, graph, step, false)?;
        if let InitialRun::Carried {
            cursor,
            id,
            started,
        } = initial
        {
            task_work::start_run_in(&tx, task, (START, None), cursor, (id, started))?;
        } else if step == END {
            super::children::request_completion_in(&tx, task, None)?;
        }
        if let Some(mark) = auto_default {
            task_work::set_task_auto_in(&tx, task, mark, true)?;
        }
        let ids = ids_in(&tx, task.as_str())?.ok_or(StoreError::NotFound)?;
        creation::insert_in(
            &tx,
            identity,
            Some(task.as_str()),
            None,
            None,
            "admitted",
            Some(&serde_json::to_value(&ids)?),
        )?;
        tx.commit()?;
        Ok(ids)
    }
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
        let prepared = |initial| PreparedRunAdmission {
            task: &task.id,
            identity: &original,
            ownership: &me,
            placement: Some((&path, "probe", &pr)),
            graph: GRAPH,
            initial,
            auto_default: None,
        };
        let carrier = LfProcessId::new();
        let started = ExecutionStart::reserved(100);

        // This fails after both checkout reservation and Graph insertion.
        let failed = store.admit_workspace_and_run(prepared(InitialRun::Carried {
            cursor: "invalid JSON",
            id: &carrier,
            started: &started,
        }));
        assert!(matches!(failed, Err(StoreError::Sqlite(_))));
        assert!(store.task_checkout(&task.id).unwrap().is_none());
        assert!(store.task_graph_row(&task.id).unwrap().is_none());
        assert!(store.creation_receipt("original").unwrap().is_none());

        let mut ids = None;
        let traced = assert_no_empty_writes(&store, || {
            statements(&store, || {
                ids = Some(
                    store
                        .admit_workspace_and_run(prepared(InitialRun::At("review")))
                        .unwrap(),
                );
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
            assert_no_empty_writes(&store, || store
                .admit_workspace_and_run(prepared(InitialRun::At("review"))))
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
                identity: rejected,
                ..prepared(InitialRun::At("elsewhere"))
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
    fn run_admission_serializes_two_requests_on_an_existing_workspace() {
        let (home, store, task) = fixture::store_with_task();
        let me = fixture::ownership(&store, store.task_scope(&task).unwrap());
        let original_workspace: String = store
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT workspace_id FROM task_checkouts WHERE task_id=?1",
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
                identity: &identity(request),
                ownership: &me,
                placement: None,
                graph: GRAPH,
                initial: InitialRun::Carried {
                    cursor: r#"{"index":0}"#,
                    id: &carrier,
                    started: &ExecutionStart::reserved(100),
                },
                auto_default: None,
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
}
