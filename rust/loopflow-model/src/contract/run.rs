use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{UnixSeconds, Workspace};
use crate::durable::MachineId;
use crate::id::{LfSessionId, RunId, RunStepId, StopId, WorkId, WorkspaceId};

/// Start a new primary Run. Repeating the exact request recovers its IDs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RunAdmitRequest {
    /// Durable admission identity. A socket request leaves its envelope idempotency_key null.
    pub creation_id: String,
    pub work_id: WorkId,
    #[serde(deserialize_with = "Option::deserialize")]
    pub machine: Option<MachineId>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub flow: Option<FlowSelector>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub from: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub agent: Option<String>,
    pub approve: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum FlowSelector {
    Named {
        name: String,
    },
    /// YAML frozen into this Run alone.
    Inline {
        yaml: String,
    },
}

/// Admission identity with the current reading of its Run, not a replayed snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RunAdmitResult {
    pub creation_id: String,
    pub work_id: WorkId,
    pub workspace: Workspace,
    pub run_id: RunId,
    pub state: RunState,
    pub sentence: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Run {
    pub status: RunStatus,
    #[serde(deserialize_with = "Option::deserialize")]
    pub work_id: Option<WorkId>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub workspace_id: Option<WorkspaceId>,
    pub is_primary: bool,
    pub flow: FlowSource,
    pub steps: Vec<RunStep>,
    pub sentence: String,
}

/// A bounded inventory of Runs, with no step history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RunList {
    pub entries: Vec<ListedRun>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub next: Option<RunId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListedRun {
    pub run_id: RunId,
    pub state: RunState,
    pub sentence: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RunStatus {
    pub id: RunId,
    pub state: RunState,
    #[serde(deserialize_with = "Option::deserialize")]
    pub current_step_id: Option<RunStepId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum RunState {
    Running,
    Waiting,
    Ended,
    Failed,
    Interrupted,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum FlowSource {
    Named { name: String },
    Ephemeral { compiled: Value },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RunStep {
    pub id: RunStepId,
    pub execution_ordinal: u64,
    pub name: String,
    pub state: RunStepState,
    #[serde(deserialize_with = "Option::deserialize")]
    pub session_id: Option<LfSessionId>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub exit_code: Option<i32>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub error: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub stop: Option<Stop>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum Stop {
    Checkpoint(Box<Checkpoint>),
    ExternalWait(ExternalWait),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExternalWait {
    pub run_step_id: RunStepId,
    pub run_id: RunId,
    #[serde(deserialize_with = "Option::deserialize")]
    pub work_id: Option<WorkId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum RunStepState {
    Running,
    Waiting,
    Succeeded,
    Failed,
    Interrupted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Checkpoint {
    pub stop_id: StopId,
    pub run_step_id: RunStepId,
    pub run_id: RunId,
    #[serde(deserialize_with = "Option::deserialize")]
    pub work_id: Option<WorkId>,
    pub generation: u64,
    pub question: String,
    pub options: Vec<CheckpointOption>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub page_path: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub answer: Option<CheckpointAnswer>,
    pub addressee: CheckpointParty,
}

/// Who a checkpoint is for or who answered it. A waiting checkpoint's
/// addressee is derived at read time from whether its Work is open and which
/// open ancestor has a Session here; only the answerer is stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum CheckpointParty {
    Person,
    Session { session_id: LfSessionId },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CheckpointOption {
    pub value: String,
    pub label: String,
}

/// Answer and advance a waiting step once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CheckpointReplyRequest {
    pub run_step_id: RunStepId,
    /// The stop the caller saw; `null` answers whichever one waits now.
    #[serde(deserialize_with = "Option::deserialize")]
    pub generation: Option<u64>,
    pub value: String,
    /// Reply text delivered to the next step and saved on the Work.
    #[serde(deserialize_with = "Option::deserialize")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum CheckpointReplyResult {
    Accepted { answer: CheckpointAnswer },
    AlreadyAnswered { answer: CheckpointAnswer },
}

/// Readback of an exact checkpoint generation, independent of who tried to answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum CheckpointOutcome {
    Waiting,
    Answered { answer: CheckpointAnswer },
    Stale,
    NotFound,
}

/// The winning answer, also returned to a second device that lost the race.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CheckpointAnswer {
    pub run_step_id: RunStepId,
    pub generation: u64,
    pub answered_at: UnixSeconds,
    pub answered_value: String,
    pub answered_from: MachineId,
    pub answered_by: CheckpointParty,
}
