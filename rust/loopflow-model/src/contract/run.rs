use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::durable::MachineId;
use crate::id::{LfSessionId, RunId, RunStepId, StopId, WorkId, WorkspaceId};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RunRecord {
    pub position: RunPosition,
    #[serde(deserialize_with = "Option::deserialize")]
    pub work_id: Option<WorkId>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub workspace_id: Option<WorkspaceId>,
    pub is_primary: bool,
    pub flow: FlowSource,
    pub steps: Vec<RunStepRecord>,
    pub sentence: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RunPosition {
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
pub struct RunStepRecord {
    pub id: RunStepId,
    pub execution_ordinal: u64,
    pub name: String,
    pub state: RunStepState,
    #[serde(deserialize_with = "Option::deserialize")]
    pub session_id: Option<LfSessionId>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub stop: Option<HumanStopPayload>,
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
pub struct HumanStopPayload {
    pub stop_id: StopId,
    pub run_step_id: RunStepId,
    pub generation: u64,
    pub question: String,
    pub options: Vec<HumanStopOption>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub page_path: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub answered_at: Option<i64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub answered_value: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub answered_from: Option<MachineId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HumanStopOption {
    pub value: String,
    pub label: String,
}

/// Answer and advance only if this exact step and generation still wait.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RunAnswerRequest {
    pub run_step_id: RunStepId,
    pub generation: u64,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum RunAnswerResponse {
    Accepted { answer: RunAnswer },
    AlreadyAnswered { answer: RunAnswer },
}

/// The winning answer, also returned to a second device that lost the race.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RunAnswer {
    pub run_step_id: RunStepId,
    pub generation: u64,
    pub answered_at: i64,
    pub answered_value: String,
    pub answered_from: MachineId,
}
