use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{HumanStopPayload, MachineWire, RunPosition, SessionPresence, WorkspaceRecord};
use crate::durable::MachineRef;
use crate::id::WorkId;

/// One Machine's execution side of the planning/execution join. Subscription
/// frames own revisions; readers wrap this body in MachineReading when needed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExecutionOverlay {
    #[serde(deserialize_with = "MachineWire::deserialize")]
    pub machine: MachineRef,
    pub observed_at: i64,
    pub works: Vec<WorkExecutionOverlay>,
    pub unbound_workspaces: Vec<WorkspaceRecord>,
    pub unbound_sessions: Vec<SessionPresence>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkExecutionOverlay {
    pub work_id: WorkId,
    #[serde(deserialize_with = "Option::deserialize")]
    pub primary_run: Option<RunPosition>,
    pub open_stops: Vec<HumanStopPayload>,
    pub workspaces: Vec<WorkspaceRecord>,
    pub sessions: Vec<SessionPresence>,
    pub sentence: String,
}
