use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::UnixSeconds;
use crate::id::{
    AgentSessionId, LfSessionId, RunId, RunStepId, SteerId, SteerOriginId, TerminalId, WorkId,
    WorkspaceId,
};
use crate::session::{SessionAvailability, SessionDelivery, SessionState};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Session {
    pub status: SessionStatus,
    #[serde(deserialize_with = "Option::deserialize")]
    pub work_id: Option<WorkId>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub workspace_id: Option<WorkspaceId>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub run_id: Option<RunId>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub run_step_id: Option<RunStepId>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub ended_at: Option<UnixSeconds>,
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
    pub viewers: Option<Viewers>,
    pub usage: Usage,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionStatus {
    pub id: LfSessionId,
    pub title: String,
    pub state: SessionState,
    #[serde(deserialize_with = "Option::deserialize")]
    pub availability: Option<SessionAvailability>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Viewers {
    pub terminal_id: TerminalId,
    pub viewer_count: u32,
    /// The view currently allowed to set the terminal size, if any.
    #[serde(deserialize_with = "Option::deserialize")]
    pub size_owner: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Usage {
    #[serde(deserialize_with = "Option::deserialize")]
    pub input_tokens: Option<u64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub output_tokens: Option<u64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub cost_usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Steer {
    pub id: SteerId,
    pub origin_id: SteerOriginId,
    /// Repository-scoped steers can be saved before the repository has a Work.
    #[serde(deserialize_with = "Option::deserialize")]
    pub target: Option<SteerTarget>,
    pub body: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub retracted_at: Option<i64>,
    pub retractable: bool,
    pub sentence: String,
    #[serde(deserialize_with = "strict_deliveries")]
    pub deliveries: Vec<SessionDelivery>,
}

fn strict_deliveries<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<SessionDelivery>, D::Error> {
    // Keep the released SessionDelivery decoder tolerant of old receipts.
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct DeliveryFields {
        session: LfSessionId,
        sentence: String,
    }

    Ok(Vec::<DeliveryFields>::deserialize(deserializer)?
        .into_iter()
        .map(|DeliveryFields { session, sentence }| SessionDelivery { session, sentence })
        .collect())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum SteerTarget {
    Work { work_id: WorkId },
    Session { session_id: LfSessionId },
}
