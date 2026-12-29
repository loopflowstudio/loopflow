//! A keyed send and its instruction share one commit. The saved receipt is
//! already safe to return if the writer dies while reading delivery.
use loopflow_model::durable::{MachineId, MachineRef, RepositoryId};
use loopflow_model::id::{SteerId, WorkId};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::creation::{self, CreationIdentity};
use super::SqliteStore;
use crate::steer::{SteerDelivery, SteerReached, SteerReceipt};
use crate::{StoreError, StoreResult};

pub(super) const KIND: &str = "steer.send";

#[derive(Debug, Clone)]
pub struct SteerRequest(CreationIdentity);

#[derive(Debug, Serialize, Deserialize)]
pub struct SteerAnswer {
    pub receipt: SteerReceipt,
    pub planning: i64,
    #[serde(deserialize_with = "Option::deserialize")]
    pub comment_id: Option<String>,
}

/// The gateway retains only the address. The caller supplies the exact
/// matching body again, and the current registry supplies the SSH route.
#[derive(Debug, Serialize, Deserialize)]
pub struct SteerDispatch {
    pub destination: MachineId,
    pub repository: RepositoryId,
    #[serde(deserialize_with = "Option::deserialize")]
    pub task: Option<TaskDispatch>,
}

/// An unpinned Task uses its canonical Work ID and names its owner in the reply.
#[derive(Debug, Serialize, Deserialize)]
pub struct TaskDispatch {
    pub work: WorkId,
    #[serde(deserialize_with = "Option::deserialize")]
    pub label: Option<String>,
}

#[derive(Debug)]
pub enum SteerRecord {
    Dispatch(SteerDispatch),
    Saved(SteerAnswer),
    Complete(SteerAnswer),
}

// Public creation IDs are at most 128 bytes. Never store the raw envelope
// key, or include mutable peer settings in the operation fingerprint.
fn slot(key: &str) -> String {
    format!("{KIND}:{:x}", sha2::Sha512::digest(key))
}

impl SteerRequest {
    pub fn new(key: &str, change: &impl Serialize, peer: Option<&RepositoryId>) -> Self {
        let value = serde_json::to_value((change, peer)).expect("a steer serializes");
        let canonical = serde_json::to_vec(&value).expect("a JSON value serializes");
        Self(CreationIdentity {
            request_id: slot(key),
            kind: KIND,
            fingerprint: hex::encode(Sha256::digest(canonical)),
            run: false,
        })
    }

    pub fn fingerprint(&self) -> &str {
        &self.0.fingerprint
    }

    pub(super) fn require_new(&self, conn: &Connection) -> StoreResult<()> {
        if creation::check_creation_in(conn, &self.0)? {
            return Err(StoreError::Stale("steer already admitted".into()));
        }
        Ok(())
    }

    pub(super) fn saved(
        &self,
        conn: &Connection,
        steer_id: &SteerId,
        task: Option<(&str, &str, Option<&MachineRef>)>,
    ) -> StoreResult<()> {
        let delivery = match task.and_then(|(_, _, machine)| machine) {
            Some(machine) => SteerDelivery {
                reached: SteerReached::Here,
                runs_on: Some(machine.clone()),
                sentence: format!(
                    "Saved {steer_id} here for {}. Sync is unconfirmed.",
                    machine.name()
                ),
                sessions: Vec::new(),
            },
            None => SteerDelivery::owner(steer_id, "delivery status is unavailable", Vec::new()),
        };
        let answer = SteerAnswer {
            receipt: SteerReceipt {
                steer_id: steer_id.clone(),
                identifier: task.map(|(name, _, _)| name.to_owned()),
                delivery,
            },
            planning: super::revisions::planning_revision(conn)?,
            comment_id: task.map(|(_, id, _)| id.to_owned()),
        };
        creation::insert_in(
            conn,
            &self.0,
            None,
            None,
            None,
            "saved",
            Some(&serde_json::to_value(answer)?),
        )
    }
}

fn record_in(
    conn: &Connection,
    id: &str,
    request: Option<&SteerRequest>,
) -> StoreResult<Option<SteerRecord>> {
    let row = conn.query_row(
        "SELECT kind, fingerprint, milestone, result FROM creation_receipts WHERE request_id=?1",
        [id],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        },
    ).optional()?;
    let Some((kind, fingerprint, milestone, result)) = row else {
        return Ok(None);
    };
    if kind != KIND
        || !request.is_some_and(|request| {
            request.0.request_id == id && request.fingerprint() == fingerprint
        })
    {
        return Err(StoreError::Stale(
            "this idempotency_key already names a different change".into(),
        ));
    }
    Ok(Some(match milestone.as_str() {
        "dispatch" => SteerRecord::Dispatch(serde_json::from_str(&result)?),
        "saved" => SteerRecord::Saved(serde_json::from_str(&result)?),
        "complete" => SteerRecord::Complete(serde_json::from_str(&result)?),
        _ => return Err(StoreError::InvalidData("unrecognized steer receipt".into())),
    }))
}

impl SqliteStore {
    /// A gateway reservation alone does not prove the owning Machine saved a steer.
    pub fn is_steer_admitted(&self, key: &str) -> StoreResult<bool> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM creation_receipts
             WHERE request_id=?1 AND kind=?2 AND milestone IN ('saved','complete'))",
            params![slot(key), KIND],
            |row| row.get(0),
        )?)
    }

    /// Check even a different operation kind against a previously admitted steer.
    pub fn steer_record(
        &self,
        key: &str,
        request: Option<&SteerRequest>,
    ) -> StoreResult<Option<SteerRecord>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        record_in(&conn, &slot(key), request)
    }

    /// Compete with a local save for the same slot before sending any bytes.
    pub fn reserve_steer(
        &self,
        request: &SteerRequest,
        dispatch: &SteerDispatch,
    ) -> StoreResult<()> {
        let result = serde_json::to_value(dispatch)?;
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        request.require_new(&tx)?;
        creation::insert_in(&tx, &request.0, None, None, None, "dispatch", Some(&result))?;
        tx.commit()?;
        Ok(())
    }

    /// Freeze the first publishable answer. An interrupted writer and a
    /// recovering connection may race, but both must return the same receipt.
    pub fn complete_steer(
        &self,
        request: &SteerRequest,
        answer: SteerAnswer,
    ) -> StoreResult<SteerAnswer> {
        let identity = &request.0;
        let result = serde_json::to_string(&answer)?;
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = tx.execute(
            "UPDATE creation_receipts SET milestone='complete', result=?1, updated_at=unixepoch()
             WHERE request_id=?2 AND kind=?3 AND fingerprint=?4 AND milestone IN ('saved','dispatch')",
            params![result, identity.request_id, KIND, identity.fingerprint],
        )?;
        let winner = if changed == 1 {
            answer
        } else {
            let Some(SteerRecord::Complete(winner)) =
                record_in(&tx, &identity.request_id, Some(request))?
            else {
                return Err(StoreError::NotFound);
            };
            winner
        };
        tx.commit()?;
        Ok(winner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use loopflow_model::comment::{TaskComment, TaskCommentAuthor};
    use loopflow_model::durable::TaskId;

    #[test]
    fn a_local_save_and_peer_dispatch_compete_for_one_steer() {
        use crate::steer::{ScopeAddress, SteerDeliveryMode, SteerMessage};
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("store.db");
        let local = crate::test_fixture::open(&path).unwrap();
        let gateway = crate::test_fixture::open(&path).unwrap();
        let dispatch = SteerDispatch {
            destination: MachineId::new(),
            repository: RepositoryId::new(),
            task: None,
        };
        let session = "session_00000000000040008000000000000000";
        local.test_session(session, &crate::session_record::new_artifact_key());
        let request = SteerRequest::new("race", &session, None);
        let start = std::sync::Barrier::new(2);
        let (saved, sent) = std::thread::scope(|threads| {
            let write = threads.spawn(|| {
                start.wait();
                local.save_scope_steer(
                    ScopeAddress::Session(session),
                    "Alex",
                    SteerMessage {
                        sender_session: None,
                        text: "One instruction",
                        delivery: SteerDeliveryMode::Immediate,
                        request: Some(&request),
                    },
                )
            });
            start.wait();
            let sent = gateway.reserve_steer(&request, &dispatch);
            (write.join().unwrap(), sent)
        });
        let winner = gateway
            .steer_record("race", Some(&request))
            .unwrap()
            .unwrap();
        match (saved, sent, winner) {
            (Ok(steer), Err(StoreError::Stale(_)), SteerRecord::Saved(answer)) => {
                assert!(gateway.is_steer_admitted("race").unwrap());
                assert_eq!(answer.receipt.steer_id, steer.id)
            }
            (Err(StoreError::Stale(_)), Ok(()), SteerRecord::Dispatch(pin)) => {
                assert!(!local.is_steer_admitted("race").unwrap());
                assert_eq!(pin.destination, dispatch.destination);
                assert!(local
                    .session_steers(session, 0, 2)
                    .unwrap()
                    .items
                    .is_empty());
            }
            result => panic!("expected one winner: {result:?}"),
        }
    }

    #[test]
    fn steer_receipt_commits_with_comment_event_and_direction() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("store.db");
        let store = crate::test_fixture::open(&path).unwrap();
        let other = crate::test_fixture::open(&path).unwrap();
        let task = store
            .create_task(&crate::work::task::NewTask {
                id: TaskId::new(),
                repository_id: crate::test_fixture::repository(&store, "/repo"),
                project_id: None,
                parent_task_id: None,
                title: "Retry".into(),
                description: String::new(),
                due_date: None,
            })
            .unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        let mut comment = TaskComment {
            body: format!("Keep going\n\n<!-- loopflow-steer:{id} -->"),
            id,
            author: TaskCommentAuthor::Person {
                name: Some("Alex".into()),
            },
            created_at: Some("2026-10-29T01:00:00Z".into()),
        };
        let request = SteerRequest::new("retry", &comment.body, None);
        let counts = || {
            other
                .conn
                .lock()
                .unwrap()
                .query_row(
                    "SELECT (SELECT COUNT(*) FROM task_comments), (SELECT COUNT(*) FROM steers),
                    (SELECT COUNT(*) FROM task_events), (SELECT COUNT(*) FROM creation_receipts)",
                    [],
                    |row| {
                        Ok((
                            row.get::<_, i64>(0)?,
                            row.get::<_, i64>(1)?,
                            row.get::<_, i64>(2)?,
                            row.get::<_, i64>(3)?,
                        ))
                    },
                )
                .unwrap()
        };
        let before = counts();
        store
            .conn
            .lock()
            .unwrap()
            .execute_batch(
                "CREATE TEMP TRIGGER fail_receipt BEFORE INSERT ON creation_receipts
              BEGIN SELECT RAISE(ABORT, 'lost receipt'); END;",
            )
            .unwrap();
        let send =
            |comment: &TaskComment| store.append_comment(&task.id, comment, Some(&request), None);
        assert!(send(&comment)
            .unwrap_err()
            .to_string()
            .contains("lost receipt"));
        assert_eq!(counts(), before);
        store
            .conn
            .lock()
            .unwrap()
            .execute_batch("DROP TRIGGER fail_receipt")
            .unwrap();
        assert!(!other.is_steer_admitted("retry").unwrap());
        let id = send(&comment).unwrap().unwrap();
        assert!(other.is_steer_admitted("retry").unwrap());
        assert!(store
            .creation_receipt(&request.0.request_id)
            .unwrap()
            .is_none());
        let Some(SteerRecord::Saved(saved)) = other.steer_record("retry", Some(&request)).unwrap()
        else {
            panic!("missing save")
        };
        assert_eq!(saved.receipt.steer_id, id);
        assert_eq!(saved.planning, store.planning_revision().unwrap());
        assert_eq!(saved.comment_id.as_ref(), Some(&comment.id));
        assert_eq!(
            store
                .steer_by_source(&format!("comment:{}", comment.id), "local")
                .unwrap()
                .unwrap()
                .id,
            id
        );
        comment.id = uuid::Uuid::new_v4().to_string();
        assert!(other
            .append_comment(&task.id, &comment, Some(&request), None)
            .is_err());
        assert_eq!(
            counts(),
            (before.0 + 1, before.1 + 1, before.2 + 1, before.3 + 1)
        );
        let Some(SteerRecord::Saved(mut first)) =
            store.steer_record("retry", Some(&request)).unwrap()
        else {
            panic!("missing save")
        };
        first.receipt.delivery.sentence = "First answer".into();
        store.complete_steer(&request, first).unwrap();
        assert!(other.is_steer_admitted("retry").unwrap());
        assert!(!other.is_steer_admitted("different").unwrap());
        let winner = other.complete_steer(&request, saved).unwrap();
        assert_eq!(winner.receipt.delivery.sentence, "First answer");
    }
}
