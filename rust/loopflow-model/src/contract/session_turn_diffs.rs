//! Checkout changes observed between two turn-boundary captures.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{TranscriptItemKey, UnixSeconds};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionTurnDiff {
    #[serde(deserialize_with = "Option::deserialize")]
    pub before_oid: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub after_oid: Option<String>,
    pub recorded_at: UnixSeconds,
    pub files: u64,
    pub added: u64,
    pub removed: u64,
    #[serde(deserialize_with = "Option::deserialize")]
    pub missed_reason: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub turn: Option<TranscriptItemKey>,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChangedLines {
    pub added: u64,
    pub removed: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionTurnPatch {
    pub patch: String,
    pub binary: bool,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionTurnFile {
    pub path: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub old_path: Option<String>,
    /// Binary files have no line counts.
    #[serde(deserialize_with = "Option::deserialize")]
    pub lines: Option<ChangedLines>,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TurnSide {
    Before,
    After,
}
