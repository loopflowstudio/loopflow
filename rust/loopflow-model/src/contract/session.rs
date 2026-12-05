use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::id::{
    AgentSessionId, LfSessionId, SteerId, SteerOriginId, TerminalId, WorkId, WorkspaceId,
};
use crate::session::{SessionAvailability, SessionDelivery, SessionState};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionSnapshot {
    pub presence: SessionPresence,
    #[serde(deserialize_with = "Option::deserialize")]
    pub work_id: Option<WorkId>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub workspace_id: Option<WorkspaceId>,
    pub interactive: bool,
    #[serde(deserialize_with = "Option::deserialize")]
    pub agent_session_id: Option<AgentSessionId>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub routed_agent: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub actual_agent: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub fallback_reason: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub viewers: Option<ViewerRegistrySummary>,
    pub usage: SessionUsageSummary,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionPresence {
    pub id: LfSessionId,
    pub title: String,
    pub state: SessionState,
    #[serde(deserialize_with = "Option::deserialize")]
    pub availability: Option<SessionAvailability>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ViewerRegistrySummary {
    pub terminal_id: TerminalId,
    pub viewer_count: u32,
    /// The view currently allowed to set the terminal size, if any.
    #[serde(deserialize_with = "Option::deserialize")]
    pub size_owner: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionUsageSummary {
    #[serde(deserialize_with = "Option::deserialize")]
    pub input_tokens: Option<u64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub output_tokens: Option<u64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub cost_usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SteerRecord {
    pub id: SteerId,
    pub origin_id: SteerOriginId,
    pub target: SteerTarget,
    pub body: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub retracted_at: Option<i64>,
    pub retractable: bool,
    pub deliveries: Vec<SessionDelivery>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum SteerTarget {
    Work { work_id: WorkId },
    Session { session_id: LfSessionId },
}
