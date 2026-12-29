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
            Self::AlreadyActive => format!("Already on {target}"),
            Self::SwitchedLive => format!("Switched to {target}, same process"),
            Self::AfterTurn => format!("Continues on {target} after its turn"),
            Self::UpdatedForNextStart => format!("Continues on {target} at its next open"),
            Self::Restarted => format!("Restarted on {target}, transcript kept"),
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

#[cfg(test)]
mod tests {
    use super::*;
    use SessionSwitchOutcome::*;

    #[test]
    fn receipts_with_a_default_model() {
        assert_eq!(AlreadyActive.receipt("Claude"), "Already on Claude");
        assert_eq!(SwitchedLive.receipt("Pi"), "Switched to Pi, same process");
        assert_eq!(
            Restarted.receipt("Claude"),
            "Restarted on Claude, transcript kept"
        );
        assert_eq!(
            AfterTurn.receipt("Claude"),
            "Continues on Claude after its turn"
        );
        assert_eq!(
            UpdatedForNextStart.receipt("Claude"),
            "Continues on Claude at its next open"
        );
    }

    #[test]
    fn receipt_uses_the_agent_label_when_present() {
        let id = LfSessionId::from("session");
        let agent = HarnessModel {
            harness: "pi".into(),
            harness_label: "Pi".into(),
            model: Some("anthropic/sonnet".into()),
            label: "Pi · anthropic/sonnet".into(),
        };
        assert_eq!(
            SwitchedLive.result(&id, Some(agent)).receipt.as_deref(),
            Some("Switched to Pi · anthropic/sonnet, same process")
        );
        assert_eq!(UpdatedForNextStart.result(&id, None).receipt, None);
    }
}
