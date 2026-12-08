use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::ProviderTimestamp;
use crate::id::LfSessionId;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkProof {
    pub receipts: Vec<ProofReceipt>,
    pub availability: ProofAvailability,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum ProofAvailability {
    Available {},
    Unavailable { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProofReceipt {
    pub command: String,
    pub outcome: ProofOutcome,
    #[serde(deserialize_with = "Option::deserialize")]
    pub duration_ms: Option<u64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub at: Option<ProviderTimestamp>,
    pub session_id: LfSessionId,
    pub stale_after_edits: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ProofOutcome {
    Passed,
    Failed,
    Running,
    Unknown,
}
