//! A served write answers with its result or error and the planning revision
//! a Work reading must reach. Retrying a request ID returns the first answer
//! without running the write again.

use std::collections::HashSet;
use std::sync::{Condvar, LazyLock, Mutex};

use loopflow_execution::engine::{Error, ErrorCode};
use loopflow_execution::store::sqlite::SqliteStore;
use loopflow_storage::sqlite::command_answers::CommandAnswer;
use loopflow_storage::sqlite::Revisions;

/// One request's answer as the server sends it.
#[derive(Debug, Clone)]
pub(super) struct Answer {
    pub result: Result<serde_json::Value, Error>,
    /// The planning revision after a write. Absent for reads, server operations
    /// and refusals during which planning did not advance.
    pub revisions: Option<Revisions>,
}

impl Answer {
    pub fn read(result: Result<serde_json::Value, Error>) -> Self {
        Self {
            result,
            revisions: None,
        }
    }
}

/// A write named by its client: the request ID and the operation it names.
#[derive(Debug)]
pub(super) struct Remembered {
    pub key: String,
    pub fingerprint: String,
}

impl Remembered {
    pub fn new(key: String, operation: &impl serde::Serialize) -> Self {
        use sha2::{Digest, Sha256};
        let operation = serde_json::to_vec(operation).expect("an operation serializes");
        Self {
            key,
            fingerprint: format!("{:x}", Sha256::digest(operation)),
        }
    }
}

/// Request IDs whose write is running, so a repeat waits for the first answer.
static RUNNING: LazyLock<(Mutex<HashSet<String>>, Condvar)> = LazyLock::new(Default::default);

struct Running(String);

impl Running {
    fn claim(key: &str) -> Self {
        let (running, finished) = &*RUNNING;
        let mut running = running.lock().expect("running idempotency keys");
        while running.contains(key) {
            running = finished.wait(running).expect("running idempotency keys");
        }
        running.insert(key.to_owned());
        Self(key.to_owned())
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let (running, finished) = &*RUNNING;
        running
            .lock()
            .expect("running idempotency keys")
            .remove(&self.0);
        finished.notify_all();
    }
}

/// A forwarded write supplies the owner's revisions in place of local ones.
/// A repeat returns the remembered answer without running again.
/// A new answer is remembered unless its outcome is unknown.
pub(super) fn write(
    remembered: Option<Remembered>,
    run: impl FnOnce(&mut Option<Revisions>) -> Result<serde_json::Value, Error>,
) -> Answer {
    let _running = remembered
        .as_ref()
        .map(|remembered| Running::claim(&remembered.key));
    let store = open();
    if let (Some(remembered), Some(store)) = (&remembered, &store) {
        match store.command_answer(&remembered.key) {
            Ok(Some(stored)) if stored.fingerprint == remembered.fingerprint => {
                return Answer {
                    result: stored.outcome.map_err(|error| {
                        serde_json::from_value(error).expect("a remembered error decodes")
                    }),
                    revisions: stored.revisions.and_then(Revisions::into_fence),
                };
            }
            Ok(Some(_)) => {
                return Answer::read(Err(Error::new(
                    ErrorCode::Invalid,
                    "this idempotency_key already names a different change",
                )
                .with(serde_json::json!({ "idempotency_key": remembered.key }))))
            }
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(%error, "remembered answers are unreadable; running the write")
            }
        }
    }
    let planning = |store: &SqliteStore| {
        store
            .planning_revision()
            .inspect_err(|error| tracing::warn!(%error, "cannot read planning revision for write"))
            .ok()
    };
    let before = store.as_ref().and_then(planning);
    let mut owner = None;
    let result = run(&mut owner);
    // A write can create the store it ran against.
    let store = store.or_else(open);
    let revisions = match owner {
        Some(revisions) => revisions.into_fence(),
        None => store
            .as_ref()
            .and_then(planning)
            .filter(|after| result.is_ok() || Some(*after) > before)
            .map(Revisions::planning),
    };
    let answer = Answer { result, revisions };
    let unknown = matches!(&answer.result, Err(error) if error.code == ErrorCode::OutcomeUnknown);
    if let (Some(remembered), Some(store), false) = (remembered, &store, unknown) {
        let stored = CommandAnswer {
            fingerprint: remembered.fingerprint,
            outcome: answer
                .result
                .clone()
                .map_err(|error| serde_json::to_value(error).expect("an error serializes")),
            revisions: answer.revisions.clone(),
        };
        if let Err(error) = store.record_command_answer(&remembered.key, &stored) {
            tracing::warn!(idempotency_key = %remembered.key, %error, "answer was not remembered; a repeat runs again");
        }
    }
    answer
}

fn open() -> Option<SqliteStore> {
    let path = loopflow_execution::store::default_db_path();
    if !path.exists() {
        return None;
    }
    loopflow_execution::store::open_sqlite(&path)
        .inspect_err(|error| tracing::warn!(%error, "store unavailable to answer a write"))
        .ok()
}

#[cfg(test)]
mod tests {
    use super::{write, Remembered, Revisions, SqliteStore};
    use loopflow_execution::engine::{Error, ErrorCode};
    use loopflow_execution::journal::TestLedgerGuard;
    use loopflow_execution::ops::machine_state::machine_state;
    use loopflow_execution::ops::{run, task};
    use loopflow_model::id::WorkId;
    use serde_json::{json, Value};
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn store() -> (TestLedgerGuard, SqliteStore) {
        let ledger = TestLedgerGuard::new();
        let store =
            loopflow_execution::store::opening::open_ephemeral(&ledger.home().join("loopflow.db"))
                .unwrap();
        (ledger, store)
    }

    #[test]
    fn a_repeated_idempotency_key_returns_the_first_answer_without_running_again() {
        let _fixture = store();
        let runs = AtomicUsize::new(0);
        let run = |_: &mut Option<Revisions>| {
            runs.fetch_add(1, Ordering::SeqCst);
            Ok(json!({ "run": runs.load(Ordering::SeqCst) }))
        };
        let operation = json!({"kind": "task.complete", "issue": "LOO-1"});
        let first = write(Some(Remembered::new("r".into(), &operation)), run);
        let again = write(Some(Remembered::new("r".into(), &operation)), run);
        assert_eq!(runs.load(Ordering::SeqCst), 1);
        assert_eq!(first.result.unwrap(), again.result.unwrap());
        assert_eq!(first.revisions, again.revisions);
        // A write without a request ID always runs.
        write(None, run);
        assert_eq!(runs.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_different_change_under_a_key_is_invalid() {
        let _fixture = store();
        let complete = json!({"kind": "task.complete", "issue": "LOO-1"});
        let abandon = json!({"kind": "task.abandon", "issue": "LOO-1"});
        write(Some(Remembered::new("r".into(), &complete)), |_| {
            Ok(Value::Null)
        });
        let refused = write(Some(Remembered::new("r".into(), &abandon)), |_| {
            panic!("a mismatched repeat never runs")
        });
        assert_eq!(refused.result.unwrap_err().code, ErrorCode::Invalid);
    }

    #[test]
    fn a_success_that_changed_nothing_names_the_current_planning_revision() {
        let (_home, other) = store();
        let current = other.revisions().unwrap().planning;
        let answer = write(None, |_| {
            advance_other_domains(&other);
            Ok(Value::Null)
        });
        assert_eq!(answer.revisions, Some(Revisions::planning(current)));
    }

    // Commit inside the write window on a different connection, including history.db.
    fn advance_other_domains(store: &SqliteStore) {
        let conn = store.conn.lock().unwrap();
        assert_eq!(
            conn.execute(
                "UPDATE store_revisions SET revision=revision+1 WHERE domain <> 'planning'",
                [],
            )
            .unwrap(),
            6
        );
        drop(conn);
        assert_eq!(
            store
                .execute_history("UPDATE history_revision SET revision=revision+1", [])
                .unwrap(),
            1
        );
    }

    #[test]
    fn an_answer_names_only_what_its_readings_carry() {
        let (_home, other) = store();
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../loopflow-execution/tests/fixtures/dto/server/work_attended.json"
        ))
        .unwrap();
        let task = other
            .create_task(&loopflow_storage::work::task::NewTask {
                id: loopflow_model::durable::TaskId::new(),
                repository_id: loopflow_storage::test_fixture::repository(&other, "/repo"),
                project_id: None,
                title: "Attend".into(),
                description: String::new(),
                parent_task_id: None,
                due_date: None,
            })
            .unwrap();
        let work = WorkId::parse(task.id.as_str()).unwrap();
        let planning = fixture["revisions"]["planning"].as_i64().unwrap();
        other
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE store_revisions SET revision=?1 WHERE domain='planning'",
                [planning - 1],
            )
            .unwrap();
        let answer = write(None, |_| {
            advance_other_domains(&other);
            other.set_work_attended(&work, true, None).unwrap();
            Ok(Value::Null)
        });
        let answered = answer.revisions.unwrap();
        assert_eq!(json!(answered), fixture["revisions"]);
        let machine = machine_state(&other).unwrap();
        assert!(machine
            .works
            .iter()
            .any(|row| row.work_id == work && row.attended));
        assert_eq!(machine.read_at, answered);
        assert_eq!(
            other.planning_tree(None, None, false).unwrap().revisions,
            answered
        );
    }

    #[test]
    fn a_refusal_waits_only_if_planning_advanced() {
        let (_home, other) = store();
        for moved in [false, true] {
            let answer = write(None, |_| {
                advance_other_domains(&other);
                if moved {
                    other.conn.lock().unwrap().execute(
                        "UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'", [],
                    ).unwrap();
                }
                Err(Error::new(ErrorCode::Conflict, "its PR #12 is open"))
            });
            assert_eq!(
                answer.revisions,
                moved.then(|| Revisions::planning(other.revisions().unwrap().planning))
            );
        }
    }

    #[test]
    fn a_repeat_keeps_only_the_owners_planning_revision() {
        let (_home, other) = store();
        let request = || Some(Remembered::new("forwarded".into(), &"work.attend"));
        let first = write(request(), |owner| {
            *owner = Some(serde_json::from_value(json!({"planning": 81, "sessions": 42})).unwrap());
            Ok(Value::Null)
        });
        assert_eq!(first.revisions, Some(Revisions::planning(81)));
        let mut saved = other.command_answer("forwarded").unwrap().unwrap();
        assert_eq!(saved.revisions, first.revisions);
        // A repeat can also find a row saved by the previous build.
        saved
            .revisions
            .as_mut()
            .unwrap()
            .0
            .insert("history".into(), 9);
        other.record_command_answer("forwarded", &saved).unwrap();
        let again = write(request(), |_| panic!("a repeat never reaches the owner"));
        assert_eq!(again.revisions, first.revisions);
    }

    #[test]
    fn pause_and_continue_advance_planning_before_answering() {
        let (ledger, other) = store();
        let repo = loopflow_test_support::TestRepo::new();
        let registered = loopflow_execution::test_support::register_task_without_pr(
            ledger.home(),
            repo.path(),
            "main",
            &repo.head_sha(),
        );
        let task = &registered.task.id;
        let work = WorkId::parse(task.as_str()).unwrap();
        let graph = loopflow_execution::task_graph::CapturedGraph::compile_inline(
            "- checkpoint: review\n",
            repo.path(),
        )
        .unwrap();
        other
            .take_up_task_graph(task, &serde_json::to_string(&graph).unwrap())
            .unwrap();
        let run = other.task_graph_row(task).unwrap().unwrap().run_id;

        // With no live carrier an interrupt has nothing to stop.
        let interrupt = write(None, |_| Ok(json!(run::pause(&work, &run, true).unwrap())));
        let before = other.revisions().unwrap().planning;
        assert_eq!(interrupt.revisions, Some(Revisions::planning(before)));
        let pause = write(None, |_| {
            advance_other_domains(&other);
            Ok(json!(run::pause(&work, &run, false).unwrap()))
        });
        assert!(other.is_task_held(task).unwrap());
        let held = other.revisions().unwrap().planning;
        assert!(held > before);
        assert_eq!(pause.revisions, Some(Revisions::planning(held)));

        // The same admission as run.continue, with this test as the carrier.
        loopflow_execution::journal::with_runtime(
            repo.path(),
            &["lf".into(), "run".into()],
            || {
                let before = other.revisions()?.planning;
                let resumed = write(None, |_| {
                    advance_other_domains(&other);
                    task::task_place(
                        repo.path(),
                        work.as_str(),
                        task::TaskProcessOptions {
                            from_last_fetch: true,
                            ..Default::default()
                        },
                        task::TaskRunMode::Stop,
                        |_| false,
                    )
                    .unwrap();
                    Ok(Value::Null)
                });
                assert!(!other.is_task_held(task)?);
                let after = other.revisions()?.planning;
                assert!(after > before);
                assert_eq!(resumed.revisions, Some(Revisions::planning(after)));
                assert_eq!(machine_state(&other)?.read_at, resumed.revisions.unwrap());
                Ok(())
            },
        )
        .unwrap();
    }
}
