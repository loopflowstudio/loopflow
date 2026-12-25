use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::id::LfSessionId;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionLiveTail {
    pub session_id: LfSessionId,
    /// Null without a running turn on a held terminal. Empty while waiting for new rows.
    #[serde(deserialize_with = "Option::deserialize")]
    pub lines: Option<Vec<String>>,
    /// Digest of the bounded canonical running turn these lines follow.
    #[serde(deserialize_with = "Option::deserialize")]
    pub transcript_anchor: Option<String>,
}
