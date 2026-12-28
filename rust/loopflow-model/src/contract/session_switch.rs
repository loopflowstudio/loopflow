use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::HarnessModel;
use crate::id::LfSessionId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SessionSwitchOutcome {
    AlreadyActive,
    SwitchedLive,
    AfterTurn,
    UpdatedForNextStart,
    Restarted,
}

impl SessionSwitchOutcome {
    pub fn result(self, id: &LfSessionId, agent: Option<HarnessModel>) -> SessionSwitchResult {
        SessionSwitchResult {
            session_id: id.clone(),
            outcome: self,
            receipt: agent.as_ref().map(|agent| self.receipt(&agent.label)),
            agent,
        }
    }

    fn receipt(self, target: &str) -> String {
        match self {
            Self::AlreadyActive => format!("already on {target}"),
            Self::SwitchedLive => format!("switched live to {target}, same process"),
            Self::AfterTurn => format!("continues on {target} after its turn"),
            Self::UpdatedForNextStart => format!("continues on {target} at its next open"),
            Self::Restarted => format!("restarted on {target}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionSwitchResult {
    pub session_id: LfSessionId,
    pub outcome: SessionSwitchOutcome,
    #[serde(deserialize_with = "Option::deserialize")]
    pub agent: Option<HarnessModel>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub receipt: Option<String>,
}
