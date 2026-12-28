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
    fn receipts_use_the_agent_label_verbatim() {
        let id = LfSessionId::from("session");
        for (outcome, harness, explicit, default) in [
            (
                AlreadyActive,
                "Claude",
                "Already on Claude · sonnet",
                "Already on Claude",
            ),
            (
                SwitchedLive,
                "Pi",
                "Switched to Pi · sonnet, same process",
                "Switched to Pi, same process",
            ),
            (
                Restarted,
                "Claude",
                "Restarted on Claude · sonnet, transcript kept",
                "Restarted on Claude, transcript kept",
            ),
            (
                AfterTurn,
                "Claude",
                "Continues on Claude · sonnet after its turn",
                "Continues on Claude after its turn",
            ),
            (
                UpdatedForNextStart,
                "Claude",
                "Continues on Claude · sonnet at its next open",
                "Continues on Claude at its next open",
            ),
        ] {
            for (model, label, expected) in [
                (
                    Some("sonnet".into()),
                    format!("{harness} · sonnet"),
                    explicit,
                ),
                (None, harness.to_owned(), default),
            ] {
                let agent = HarnessModel {
                    harness: harness.to_lowercase(),
                    harness_label: harness.into(),
                    model,
                    label,
                };
                assert_eq!(
                    outcome.result(&id, Some(agent)).receipt.as_deref(),
                    Some(expected)
                );
            }
            assert_eq!(outcome.result(&id, None).receipt, None);
        }
    }
}
