//! A served write answers with its result or error and the planning revision
//! a Work reading must reach. Retrying a request ID returns the first answer
//! without running the write again.

use std::collections::HashSet;
use std::sync::{Condvar, LazyLock, Mutex};

use crate::lf::commands::write::{Write, WriteContext, WriteKey};
use loopflow_execution::engine::{Error, ErrorCode};
use loopflow_execution::store::sqlite::SqliteStore;
use loopflow_storage::sqlite::command_answers::CommandAnswer;
use loopflow_storage::sqlite::steer_receipts::{SteerAnswer, SteerRecord, SteerRequest};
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
    pub key: WriteKey,
    fingerprint: String,
}

impl Remembered {
    pub fn new(key: String, operation: &impl serde::Serialize) -> Self {
        use sha2::{Digest, Sha256};
        let operation = serde_json::to_vec(operation).expect("an operation serializes");
        Self {
            key: WriteKey {
                raw: key,
                steer: None,
            },
            fingerprint: format!("{:x}", Sha256::digest(operation)),
        }
    }

    pub fn bind(
        mut self,
        change: &Write,
        peer: Option<&loopflow_model::durable::RepositoryId>,
    ) -> Self {
        if matches!(change, Write::SteerSend { .. }) {
            self.key.steer = Some(SteerRequest::new(&self.key.raw, change, peer));
        }
        self
    }

    // Keep the outer operation hash to distinguish measured and plain
    // answers. Refusals have no durable save but still belong to one origin.
    fn cache_fingerprint(&self) -> String {
        match &self.key.steer {
            Some(request) => format!("{}:{}", request.fingerprint(), self.fingerprint),
            None => self.fingerprint.clone(),
        }
    }

    fn record(&self, store: &SqliteStore) -> Result<Option<SteerRecord>, Error> {
        store
            .steer_record(&self.key.raw, self.key.steer.as_ref())
            .map_err(|error| match error {
                loopflow_storage::StoreError::Stale(_) => conflict(),
                _ => Error::outcome_unknown(&error.into()),
            })
    }

    fn finish(
        &self,
        store: &SqliteStore,
        record: SteerRecord,
        result: Option<serde_json::Value>,
        owner: Option<&Revisions>,
    ) -> Result<SteerAnswer, Error> {
        let receipt = result
            .map(serde_json::from_value::<loopflow_storage::steer::SteerReceipt>)
            .transpose()
            .map_err(|error| Error::outcome_unknown(&error.into()))?;
        let saved = match record {
            SteerRecord::Complete(answer) => return Ok(answer),
            SteerRecord::Dispatch(_) => SteerAnswer {
                receipt: receipt.ok_or_else(unconfirmed)?,
                planning: owner
                    .and_then(|revisions| revisions.0.get(Revisions::PLANNING))
                    .copied()
                    .ok_or_else(unconfirmed)?,
                comment_id: None,
            },
            SteerRecord::Saved(mut saved) => {
                if let Some(receipt) = receipt {
                    if saved.receipt.steer_id != receipt.steer_id {
                        return Err(unconfirmed());
                    }
                    saved.receipt = receipt;
                }
                saved
            }
        };
        let request = self
            .key
            .steer
            .as_ref()
            .expect("a matching steer record has an identity");
        store
            .complete_steer(request, saved)
            .map_err(|error| Error::outcome_unknown(&error.into()))
    }
}

fn unconfirmed() -> Error {
    Error::new(
        ErrorCode::OutcomeUnknown,
        "cannot confirm the steer receipt",
    )
}

fn conflict() -> Error {
    Error::new(
        ErrorCode::Invalid,
        "this idempotency_key already names a different change",
    )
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
    remembered: Option<&Remembered>,
    measured: bool,
    run: impl FnOnce(&mut WriteContext<'_>) -> Result<serde_json::Value, Error>,
) -> Answer {
    let _running = remembered.map(|remembered| Running::claim(&remembered.key.raw));
    let store = match open() {
        Ok(store) => store,
        Err(error) if remembered.is_some() => return Answer::read(Err(error)),
        Err(_) => None,
    };
    let mut cacheable = true;
    let previous = if let (Some(remembered), Some(store)) = (remembered, &store) {
        let record = match remembered.record(store) {
            Ok(record) => record,
            Err(error) => return Answer::read(Err(error)),
        };
        match store.command_answer(&remembered.key.raw) {
            Ok(Some(stored)) => {
                // A pre-upgrade answer has only the operation hash. Peer
                // permissions have already been checked on this request.
                let legacy = record.is_none() && stored.fingerprint == remembered.fingerprint;
                let compatible = legacy || stored.fingerprint == remembered.cache_fingerprint();
                let saved = matches!(
                    record,
                    Some(SteerRecord::Saved(_) | SteerRecord::Complete(_))
                );
                if !saved && !compatible {
                    return Answer::read(Err(conflict()));
                }
                if compatible && (!saved || stored.outcome.is_ok()) {
                    return Answer {
                        result: stored.outcome.map_err(|error| {
                            serde_json::from_value(error)
                                .unwrap_or_else(|error| Error::outcome_unknown(&error.into()))
                        }),
                        revisions: stored.revisions.and_then(Revisions::into_fence),
                    };
                }
                // The saved steer already matched the change and origin.
                // Rebuild the requested shape below. Replace a stale refusal,
                // but keep a successful answer in its original form.
                cacheable = stored.outcome.is_err();
            }
            Err(error) if record.is_none() => {
                return Answer::read(Err(Error::outcome_unknown(&error.into())))
            }
            _ => {}
        }
        record
    } else {
        None
    };
    let planning = |store: &SqliteStore| {
        store
            .planning_revision()
            .inspect_err(|error| tracing::warn!(%error, "cannot read planning revision for write"))
            .ok()
    };
    let before = store.as_ref().and_then(planning);
    let mut context = WriteContext {
        key: remembered.map(|answer| &answer.key),
        store,
        ..Default::default()
    };
    let result = super::service::measured_result(measured, || {
        let (remembered, record, receipt) = match (remembered, previous) {
            (
                Some(remembered),
                Some(record @ (SteerRecord::Saved(_) | SteerRecord::Complete(_))),
            ) => (remembered, record, None),
            (_, pending) => {
                if let Some(SteerRecord::Dispatch(dispatch)) = pending {
                    context.dispatch = Some(dispatch);
                }
                let result = run(&mut context);
                // A write can create the store it ran against.
                if context.store.is_none() {
                    context.store = open().ok().flatten();
                }
                let Some(remembered) = remembered.filter(|answer| answer.key.steer.is_some())
                else {
                    return result;
                };
                if matches!(&result, Err(error) if error.code == ErrorCode::OutcomeUnknown) {
                    return result;
                }
                let Some(store) = &context.store else {
                    return Err(unconfirmed());
                };
                // Another process can have won admission between the initial
                // lookup and the local transaction. Adopt its answer.
                let Some(record) = remembered
                    .record(store)
                    .inspect_err(|_| cacheable = false)?
                else {
                    return Err(result.err().unwrap_or_else(unconfirmed));
                };
                if matches!(record, SteerRecord::Dispatch(_)) {
                    // Another process reserved the route before our local save.
                    // Only the connection that sent the request can report a refusal.
                    if context.dispatch.is_none() {
                        return Err(unconfirmed());
                    }
                    if result.is_err() {
                        return result;
                    }
                }
                (remembered, record, result.ok())
            }
        };
        let saved = remembered.finish(
            context
                .store
                .as_ref()
                .expect("a store supplied the receipt"),
            record,
            receipt,
            context.owner.as_ref(),
        )?;
        context.owner = Some(Revisions::planning(saved.planning));
        Ok(serde_json::to_value(saved.receipt).expect("a steer receipt serializes"))
    });
    let store = context.store;
    let revisions = match context.owner {
        Some(revisions) => revisions.into_fence(),
        None if context.dispatch.is_some() => None,
        None => store
            .as_ref()
            .and_then(planning)
            .filter(|after| result.is_ok() || Some(*after) > before)
            .map(Revisions::planning),
    };
    let answer = Answer { result, revisions };
    if !cacheable || matches!(&answer.result, Err(error) if error.code == ErrorCode::OutcomeUnknown)
    {
        return answer;
    }
    if let (Some(remembered), Some(store)) = (remembered, &store) {
        let stored = CommandAnswer {
            fingerprint: remembered.cache_fingerprint(),
            outcome: answer
                .result
                .clone()
                .map_err(|error| serde_json::to_value(error).expect("an error serializes")),
            revisions: answer.revisions.clone(),
        };
        if let Err(error) = store.record_command_answer(&remembered.key.raw, &stored) {
            tracing::warn!(%error, "answer was not cached");
        }
    }
    answer
}

fn open() -> Result<Option<SqliteStore>, Error> {
    let path = loopflow_execution::store::default_db_path();
    if !path
        .try_exists()
        .map_err(|error| Error::outcome_unknown(&error.into()))?
    {
        return Ok(None);
    }
    loopflow_execution::store::open_sqlite(&path)
        .inspect_err(|error| tracing::warn!(%error, "store unavailable to answer a write"))
        .map(Some)
        .map_err(|error| Error::outcome_unknown(&error.into()))
}

#[cfg(test)]
mod tests {
    use super::{write, Remembered, Revisions, SqliteStore};
    use loopflow_execution::engine::{Error, ErrorCode};
    use loopflow_execution::journal::TestLedgerGuard;
    use loopflow_execution::ops::machine_state::machine_state;
    use loopflow_execution::ops::{run, task};
    use loopflow_execution::store::{default_db_path, opening::open_ephemeral};
    use loopflow_model::id::WorkId;
    use serde_json::{json, Value};

    fn store() -> (TestLedgerGuard, SqliteStore) {
        let ledger = TestLedgerGuard::new();
        let store = open_ephemeral(&default_db_path()).unwrap();
        (ledger, store)
    }

    #[test]
    fn a_repeated_idempotency_key_returns_the_first_answer_without_running_again() {
        let _fixture = store();
        let request = || Some(Remembered::new("r".into(), &"work.complete"));
        let first = write(request().as_ref(), false, |_| Ok(json!("done")));
        let again = write(request().as_ref(), false, |_| panic!("a repeat never runs"));
        assert_eq!(first.result.unwrap(), again.result.unwrap());
        assert_eq!(first.revisions, again.revisions);
        let fresh = write(None, false, |_| Ok(json!("fresh")));
        assert_eq!(fresh.result.unwrap(), json!("fresh"));
    }

    #[test]
    fn a_different_change_under_a_key_is_invalid() {
        let _fixture = store();
        write(
            Some(&Remembered::new("r".into(), &"work.complete")),
            false,
            |_| Ok(Value::Null),
        );
        let refused = write(
            Some(&Remembered::new("r".into(), &"work.abandon")),
            false,
            |_| panic!("a mismatched repeat never runs"),
        );
        assert_eq!(refused.result.unwrap_err().code, ErrorCode::Invalid);
    }

    #[test]
    fn a_success_that_changed_nothing_names_the_current_planning_revision() {
        let (_home, other) = store();
        let current = other.planning_revision().unwrap();
        let answer = write(None, false, |_| {
            advance_other_domains(&other);
            Ok(Value::Null)
        });
        assert_eq!(answer.revisions, Some(Revisions::planning(current)));
    }

    // Commit inside the write window on a different connection, including history.db.
    fn advance_other_domains(store: &SqliteStore) {
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE store_revisions SET revision=revision+1 WHERE domain <> 'planning'",
                [],
            )
            .unwrap();
        store
            .execute_history("UPDATE history_revision SET revision=revision+1", [])
            .unwrap();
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
        let before = other.revisions().unwrap();
        let answer = write(None, false, |_| {
            advance_other_domains(&other);
            other.set_work_attended(&work, true, None).unwrap();
            Ok(Value::Null)
        });
        let after = other.revisions().unwrap();
        assert!(after.sessions > before.sessions);
        assert!(after.history > before.history);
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
            let answer = write(None, false, |_| {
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
                moved.then(|| Revisions::planning(other.planning_revision().unwrap()))
            );
        }
    }

    #[test]
    fn a_repeat_keeps_only_the_owners_planning_revision() {
        let (_home, other) = store();
        let request = || Some(Remembered::new("forwarded".into(), &"work.attend"));
        let first = write(request().as_ref(), false, |context| {
            context.owner =
                Some(serde_json::from_value(json!({"planning": 81, "sessions": 42})).unwrap());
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
        let again = write(request().as_ref(), false, |_| {
            panic!("a repeat never reaches the owner")
        });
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
        let before = other.planning_revision().unwrap();
        let interrupt = write(None, false, |_| {
            Ok(json!(run::pause(&work, &run, true).unwrap()))
        });
        assert_eq!(interrupt.revisions, Some(Revisions::planning(before)));
        let pause = write(None, false, |_| {
            advance_other_domains(&other);
            Ok(json!(run::pause(&work, &run, false).unwrap()))
        });
        assert!(other.is_task_held(task).unwrap());
        let held = other.planning_revision().unwrap();
        assert!(held > before);
        assert_eq!(pause.revisions, Some(Revisions::planning(held)));
        assert_eq!(
            machine_state(&other).unwrap().read_at,
            pause.revisions.unwrap()
        );

        // The same admission as run.continue, with this test as the carrier.
        loopflow_execution::journal::with_runtime(
            repo.path(),
            &["lf".into(), "run".into()],
            || {
                let resumed = write(None, false, |_| {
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
                let after = other.planning_revision()?;
                assert!(after > held);
                assert_eq!(resumed.revisions, Some(Revisions::planning(after)));
                assert_eq!(machine_state(&other)?.read_at, resumed.revisions.unwrap());
                Ok(())
            },
        )
        .unwrap();
    }
}

#[cfg(test)]
mod gap {
    use super::*;
    use crate::lf::commands::write::Write;
    use loopflow_execution::engine::steer::SteerDeliveryContext;
    use loopflow_execution::journal::TestLedgerGuard;
    use loopflow_execution::store::{default_db_path, opening::open_ephemeral};
    use loopflow_model::contract::SteerTarget;

    #[test]
    fn steer_refusals_are_scoped_and_unreadable_receipts_never_reexecute() {
        let _ledger = TestLedgerGuard::new();
        let store = open_ephemeral(&default_db_path()).unwrap();
        let change = Write::SteerSend {
            target: SteerTarget::Session {
                session_id: "session_00000000000040008000000000000000".into(),
            },
            body: "keep this private".into(),
            delivery: loopflow_storage::steer::SteerDeliveryMode::AfterTurn,
            work_id: None,
            machine: None,
        };
        let key = |peer| Remembered::new("retry".into(), &change).bind(&change, peer);
        let request = key(None);
        let refusal = write(Some(&request), false, |_| {
            Err(Error::new(ErrorCode::NotFound, "missing"))
        });
        assert_eq!(refusal.result.unwrap_err().code, ErrorCode::NotFound);
        let peer = loopflow_model::durable::RepositoryId::new();
        let mismatch = write(Some(&key(Some(&peer))), false, |_| {
            panic!("cannot change origin")
        });
        assert_eq!(mismatch.result.unwrap_err().code, ErrorCode::Invalid);
        let repeat = write(Some(&request), false, |_| panic!("refusal was cached"));
        assert_eq!(repeat.result.unwrap_err().code, ErrorCode::NotFound);

        store
            .conn
            .lock()
            .unwrap()
            .execute("DELETE FROM command_answers", [])
            .unwrap();
        store.test_session(
            "session_00000000000040008000000000000000",
            &loopflow_storage::session_record::new_artifact_key(),
        );
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE agent_sessions SET interactive=0, skill='implement'",
                [],
            )
            .unwrap();
        let saved = write(Some(&request), false, |_| {
            let receipt = change
                .run_with(
                    SteerDeliveryContext::Offline,
                    &mut WriteContext {
                        key: Some(&request.key),
                        ..Default::default()
                    },
                    |_, _, _| panic!("local only"),
                )
                .unwrap();
            Ok(serde_json::json!(receipt))
        });
        saved.result.unwrap();
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE creation_receipts SET result='{}' WHERE kind='steer.send'",
                [],
            )
            .unwrap();
        let broken = write(Some(&request), false, |_| {
            panic!("corruption cannot admit a new send")
        });
        assert_eq!(broken.result.unwrap_err().code, ErrorCode::OutcomeUnknown);
    }

    #[test]
    fn steer_retry_after_answer_loss() {
        let _ledger = TestLedgerGuard::new();
        let store = open_ephemeral(&default_db_path()).unwrap();
        let session = "session_00000000000040008000000000000000";
        store.test_session(
            session,
            &loopflow_storage::session_record::new_artifact_key(),
        );
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE agent_sessions SET interactive=0,skill='implement'",
                [],
            )
            .unwrap();
        let change = Write::SteerSend {
            target: SteerTarget::Session {
                session_id: session.into(),
            },
            body: "one instruction".into(),
            delivery: loopflow_storage::steer::SteerDeliveryMode::Immediate,
            work_id: None,
            machine: None,
        };
        let remembered = Remembered::new("gap".into(), &change).bind(&change, None);
        let send = |key| {
            serde_json::to_value(
                change
                    .run_with(
                        SteerDeliveryContext::Offline,
                        &mut WriteContext {
                            key: Some(key),
                            ..Default::default()
                        },
                        |_, _, _| panic!("local only"),
                    )
                    .unwrap(),
            )
            .unwrap()
        };
        let count = || {
            store
                .conn
                .lock()
                .unwrap()
                .query_row(
                    "SELECT count(*) FROM steers WHERE session_id=?1",
                    [session],
                    |row| row.get::<_, i64>(0),
                )
                .unwrap()
        };

        let mut original = None;
        let lost = write(Some(&remembered), false, |_| {
            let receipt = send(&remembered.key);
            let record = remembered.record(&store)?.unwrap();
            original = Some(remembered.finish(&store, record, Some(receipt), None)?);
            Err(Error::new(
                ErrorCode::OutcomeUnknown,
                "interrupted before command_answers",
            ))
        });
        assert_eq!(lost.result.unwrap_err().code, ErrorCode::OutcomeUnknown);
        assert!(store.command_answer("gap").unwrap().is_none());
        assert_eq!(count(), 1);
        let original = original.unwrap();
        let again = write(Some(&remembered), false, |_| {
            panic!("a saved command never runs twice")
        });
        assert_eq!(again.result.unwrap(), serde_json::json!(original.receipt));
        assert_eq!(
            again.revisions,
            Some(Revisions::planning(original.planning))
        );
        assert_eq!(count(), 1);

        // The earlier gap, after the instruction commits but before delivery
        // can be confirmed. Two sends with identical text have distinct keys.
        let early = Remembered::new("early".into(), &change).bind(&change, None);
        let mut committed = None;
        let lost = write(Some(&early), false, |_| {
            committed = Some(send(&early.key));
            Err(Error::new(
                ErrorCode::OutcomeUnknown,
                "interrupted after save",
            ))
        });
        assert_eq!(lost.result.unwrap_err().code, ErrorCode::OutcomeUnknown);
        assert!(store.command_answer("early").unwrap().is_none());
        let retry = write(Some(&early), false, |_| panic!("cannot repeat delivery"))
            .result
            .unwrap();
        assert_eq!(retry["steer_id"], committed.unwrap()["steer_id"]);
        assert_ne!(retry["steer_id"], original.receipt.steer_id.to_string());
        assert!(retry["delivery"]["sentence"]
            .as_str()
            .unwrap()
            .contains("unavailable"));
        assert_eq!(count(), 2);
    }
}
