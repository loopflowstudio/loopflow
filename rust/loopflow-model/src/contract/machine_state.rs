use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{Checkpoint, MachineWire, RunStatus, SessionStatus, Workspace};
use crate::durable::MachineRef;
use crate::id::WorkId;

/// One Machine's execution side of the planning/execution join. Subscription
/// frames own revisions; readers wrap this body in Remote when needed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MachineState {
    #[serde(deserialize_with = "MachineWire::deserialize")]
    pub machine: MachineRef,
    pub observed_at: i64,
    pub works: Vec<WorkState>,
    pub unbound_workspaces: Vec<Workspace>,
    pub unbound_sessions: Vec<SessionStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkState {
    pub work_id: WorkId,
    /// Set on the Machine running the Work. Its checkpoints address the person while open.
    pub open: bool,
    #[serde(deserialize_with = "Option::deserialize")]
    pub primary_run: Option<RunStatus>,
    pub checkpoints: Vec<Checkpoint>,
    pub workspaces: Vec<Workspace>,
    pub sessions: Vec<SessionStatus>,
    pub sentence: String,
}
