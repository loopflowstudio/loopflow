use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::id::LfSessionId;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SessionSwitchOutcome {
    #[default]
    AlreadyActive,
    SwitchedLive,
    AfterTurn,
    UpdatedForNextStart,
    Restarted,
}

impl SessionSwitchOutcome {
    pub fn receipt(self, target: &impl std::fmt::Display) -> String {
        match self {
            Self::AlreadyActive => format!("already on {target}"),
            Self::SwitchedLive => "switched live, same process".to_owned(),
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
    #[serde(default)]
    pub outcome: SessionSwitchOutcome,
    #[serde(default)]
    pub harness: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub model: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub receipt: Option<String>,
}
