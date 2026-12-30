//! Receipts outlive their resources: deleting work never makes an identity reusable.
use loopflow_model::durable::{MachineId, RepositoryId, TaskId};
use loopflow_model::id::WorkId;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::SqliteStore;
use crate::{StoreError, StoreResult};

pub const WORK_CREATE_KIND: &str = "work.create";

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct CreationReceipt {
    pub disposition: RecoveryDisposition,
    pub explanation: String,
    pub run: bool,
    pub creation_id: String,
    pub kind: String,
    pub milestone: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub task_id: Option<WorkId>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub session_id: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub artifact_key: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub result: Option<serde_json::Value>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub launch: Option<serde_json::Value>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum RecoveryDisposition {
    Complete,
    Continue,
    Inspect,
}

#[derive(Debug, Clone)]
pub struct CreationIdentity {
    pub request_id: String,
    pub kind: &'static str,
    pub fingerprint: String,
    pub run: bool,
}

/// A gateway's address for a forwarded creation, not evidence of admission.
#[derive(Debug)]
pub struct CreationDispatch {
    pub fingerprint: String,
    pub destination: MachineId,
    pub repository: RepositoryId,
    pub task: TaskId,
}

/// The filing identity and optional link committed with either a filed or started Task.
#[derive(Debug, Clone)]
pub struct TaskFiling {
    pub identity: CreationIdentity,
    pub follows: Option<loopflow_model::contract::WorkFollows>,
}

#[derive(Debug, Clone)]
pub struct TaskCreationRecord {
    pub filing: TaskFiling,
    /// A started creation's Graph and conversation commit with the Task, so
    /// no reading shows it unstarted; its receipt is `admitted`, never `filed`.
    pub admission: Option<TaskAdmission>,
}

#[derive(Debug, Clone)]
pub struct TaskAdmission {
    /// The serialized Graph to take up at its first step; `None` keeps the
    /// one an adopted Task already has.
    pub graph: Option<String>,
    /// The conversation made primary when the Task has none: new, or one of
    /// the Task's own.
    pub session: crate::session::LfSession,
    pub caller: Option<loopflow_model::id::LfProcessId>,
}

pub(crate) fn insert_in(
    conn: &Connection,
    identity: &CreationIdentity,
    task_id: Option<&str>,
    session_id: Option<&str>,
    artifact_key: Option<&str>,
    milestone: &str,
    result: Option<&serde_json::Value>,
) -> StoreResult<()> {
    let now = crate::rows::now_unix();
    conn.execute("INSERT INTO creation_receipts
        (request_id,kind,fingerprint,task_id,session_id,artifact_key,milestone,result,created_at,updated_at,run)
        VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?9,?10)", params![identity.request_id, identity.kind,
        identity.fingerprint, task_id, session_id, artifact_key, milestone,
        result.map(serde_json::to_string).transpose()?, now, identity.run])?;
    Ok(())
}

impl SqliteStore {
    pub fn begin_thread_creation(
        &self,
        identity: &CreationIdentity,
        session: &str,
        artifact: &str,
    ) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        insert_in(
            &conn,
            identity,
            None,
            Some(session),
            Some(artifact),
            "stopping",
            None,
        )
    }

    pub fn creation_receipt(&self, id: &str) -> StoreResult<Option<CreationReceipt>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let conn = conn.savepoint()?;
        let row = conn.query_row("SELECT request_id,kind,milestone,task_id,session_id,artifact_key,result,launch,created_at,updated_at,run
            FROM creation_receipts WHERE request_id=?1 AND kind<>?2", params![id, super::steer_receipts::KIND], |row| {
            Ok((CreationReceipt {
                disposition: RecoveryDisposition::Inspect, explanation: String::new(), run: row.get(10)?,
                creation_id: row.get(0)?, kind: row.get(1)?, milestone: row.get(2)?,
                task_id: row.get(3)?, session_id: row.get(4)?, artifact_key: row.get(5)?,
                result: None, launch: None, created_at: row.get(8)?, updated_at: row.get(9)?,
            }, row.get::<_,Option<String>>(6)?, row.get::<_,Option<String>>(7)?))
        }).optional()?;
        row.map(|(mut receipt, result, launch)| {
            receipt.result = result.map(|text| serde_json::from_str(&text)).transpose()?;
            if receipt.kind == WORK_CREATE_KIND {
                if let Some(result) = &mut receipt.result {
                    for (stored, wire) in TASK_RECEIPT_FIELDS {
                        rename_task_field(result, stored, wire);
                    }
                }
            }
            receipt.launch = launch.map(|text| serde_json::from_str(&text)).transpose()?;
            let (disposition, explanation) = recovery_in(&conn, &receipt)?;
            receipt.disposition = disposition;
            receipt.explanation = explanation.into();
            Ok(receipt)
        })
        .transpose()
    }

    pub fn creation_dispatch(&self, id: &str) -> StoreResult<Option<CreationDispatch>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(conn
            .query_row(
                "SELECT fingerprint,destination_machine_id,repository_id,task_id
             FROM creation_dispatches WHERE request_id=?1",
                [id],
                |row| {
                    Ok(CreationDispatch {
                        fingerprint: row.get(0)?,
                        destination: MachineId::from_raw(row.get::<_, String>(1)?),
                        repository: RepositoryId::from_raw(row.get::<_, String>(2)?),
                        task: TaskId::from_raw(row.get::<_, String>(3)?),
                    })
                },
            )
            .optional()?)
    }

    pub fn record_creation_dispatch(
        &self,
        id: &str,
        dispatch: &CreationDispatch,
    ) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "INSERT INTO creation_dispatches
             (request_id,fingerprint,destination_machine_id,repository_id,task_id)
             VALUES (?1,?2,?3,?4,?5)",
            params![
                id,
                dispatch.fingerprint,
                dispatch.destination.as_str(),
                dispatch.repository.as_str(),
                dispatch.task.as_str()
            ],
        )?;
        Ok(())
    }

    pub fn check_creation(&self, identity: &CreationIdentity) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        check_creation_in(&conn, identity)?;
        Ok(())
    }

    pub fn advance_creation(
        &self,
        id: &str,
        milestone: &str,
        result: Option<&serde_json::Value>,
    ) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        if conn.execute("UPDATE creation_receipts SET milestone=?2,result=COALESCE(?3,result),updated_at=?4 WHERE request_id=?1",
            params![id,milestone,result.map(serde_json::to_string).transpose()?,crate::rows::now_unix()])? != 1 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    /// `-b` creation's launch reported by its carrier.
    pub fn record_creation_launch(&self, id: &str, result: &serde_json::Value) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute("UPDATE creation_receipts SET milestone='started',launch=?2,updated_at=?3 WHERE request_id=?1 AND milestone='run_requested'",
            params![id,serde_json::to_string(result)?,crate::rows::now_unix()])?;
        Ok(())
    }
}

/// Whether the identity is already recorded. Different content under the
/// same request ID is a conflict, even after its resources have gone.
pub(super) fn check_creation_in(
    conn: &Connection,
    identity: &CreationIdentity,
) -> StoreResult<bool> {
    let row = conn
        .query_row(
            "SELECT kind,fingerprint FROM creation_receipts WHERE request_id=?1",
            [&identity.request_id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()?;
    match row {
        Some((kind, fingerprint))
            if kind != identity.kind || fingerprint != identity.fingerprint =>
        {
            Err(StoreError::Stale(format!(
                "creation request {} has different content",
                identity.request_id
            )))
        }
        row => Ok(row.is_some()),
    }
}

// Read the receipt and the current resource in the same snapshot. The handler
// reads this projection again under its request lock before continuing.
fn recovery_in(
    conn: &Connection,
    receipt: &CreationReceipt,
) -> StoreResult<(RecoveryDisposition, &'static str)> {
    use RecoveryDisposition::{Complete, Continue, Inspect};
    match receipt.kind.as_str() {
        super::run_admission::KIND => {
            use super::run_admission::{ids_in, RunAdmissionIds};
            let recorded: Option<RunAdmissionIds> = receipt
                .result
                .as_ref()
                .map(RunAdmissionIds::deserialize)
                .transpose()?;
            let (Some(task), Some(recorded)) =
                (receipt.task_id.as_ref().map(WorkId::as_str), recorded)
            else {
                return Ok((Inspect, "Run admission is missing its recorded IDs"));
            };
            // A completed receipt names historical rows directly. A pending
            // admission still needs the current slot to resume its carrier.
            if receipt.milestone == "complete" {
                let exists: bool = conn.query_row(
                    "SELECT EXISTS(
                        SELECT 1 FROM workspaces w JOIN runs r ON r.run_id=?2
                        WHERE w.id=?1 AND w.work_id=?3 AND r.task_id=?3
                    )",
                    params![
                        recorded.workspace_id.as_str(),
                        recorded.run_id.as_str(),
                        task
                    ],
                    |row| row.get(0),
                )?;
                return Ok(if exists {
                    (Complete, "Run admitted")
                } else {
                    (Inspect, "The admitted Workspace or Run was removed")
                });
            }
            if ids_in(conn, task)?.as_ref() != Some(&recorded) {
                return Ok((
                    Inspect,
                    "The admitted Workspace or Run was removed or replaced",
                ));
            }
            if let Some(launch) = &receipt.launch {
                let carrier = super::run_admission::AdmissionCarrier::deserialize(launch)?;
                let still_carried: bool = conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM primary_runs WHERE task_id=?1 AND lf_process_id=?2)",
                    params![task, carrier.carrier_id],
                    |row| row.get(0),
                )?;
                if !still_carried
                    && !super::run_admission::registered_in(
                        conn,
                        &loopflow_model::durable::TaskId::from_raw(task),
                        &carrier.carrier_id,
                    )?
                {
                    return Ok((
                        Inspect,
                        "The admitted carrier changed before registration could be confirmed",
                    ));
                }
            }
            Ok(match receipt.milestone.as_str() {
                "admitted" | "placed" => (Continue, "Run admitted; startup pending"),
                _ => (Inspect, "Run admission needs inspection"),
            })
        }
        WORK_CREATE_KIND => {
            let exists: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM tasks WHERE id=?1 AND planning_deleted_at IS NULL)",
                [&receipt.task_id],
                |row| row.get(0),
            )?;
            if !exists {
                return Ok((Inspect, "The created Task was removed"));
            }
            Ok(match receipt.milestone.as_str() {
                "filed" if receipt.run => (Continue, "Task created; start pending"),
                "filed" => (Complete, "Task created"),
                "run_requested" => (Inspect, "Task created; start unconfirmed"),
                "started"
                    if receipt
                        .result
                        .as_ref()
                        .and_then(|value| value["milestone"].as_str())
                        != Some("started") =>
                {
                    (Continue, "Task started; conversation pending")
                }
                "started" | "admitted" => (Complete, "Task created"),
                _ => (Inspect, "Task creation needs inspection"),
            })
        }
        "session.new" => {
            let session = receipt
                .session_id
                .as_deref()
                .map(|id| super::sessions::session_in(conn, id))
                .transpose()?
                .flatten();
            let Some(session) = session else {
                return Ok((Inspect, "The conversation was removed"));
            };
            if receipt.milestone == "stopping" {
                return Ok((Inspect, "Conversation change unconfirmed"));
            }
            if receipt.milestone != "admitted" {
                return Ok((Inspect, "Conversation change needs inspection"));
            }
            if receipt.result.is_some() {
                return Ok((Complete, "Conversation changed"));
            }
            if session.artifact_key != receipt.artifact_key {
                return Ok((Inspect, "Newer conversation input replaced this change"));
            }
            Ok((Continue, "Conversation change awaiting publication"))
        }
        _ => Ok((Inspect, "Creation needs inspection")),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TaskCreateReceipt {
    pub task: crate::work::task::Task,
    pub graph: Option<String>,
    pub session_id: Option<loopflow_model::id::LfSessionId>,
    pub milestone: String,
}

// The released CLI shares the receipt store and replays its original Task snapshot.
const TASK_RECEIPT_FIELDS: [(&str, &str); 3] = [
    ("linear_id", "tracker_id"),
    ("pm_snapshot_synced_at", "tracker_synced_at"),
    ("pm_writeback", "tracker_writeback"),
];

impl TaskCreateReceipt {
    pub fn stored_result(&self) -> serde_json::Result<serde_json::Value> {
        let mut result = serde_json::to_value(self)?;
        for (stored, wire) in TASK_RECEIPT_FIELDS {
            rename_task_field(&mut result, wire, stored);
        }
        Ok(result)
    }
}

fn rename_task_field(result: &mut serde_json::Value, from: &str, to: &str) {
    if let Some(task) = result
        .get_mut("task")
        .and_then(serde_json::Value::as_object_mut)
    {
        if let Some(value) = task.remove(from) {
            task.insert(to.into(), value);
        }
    }
}
