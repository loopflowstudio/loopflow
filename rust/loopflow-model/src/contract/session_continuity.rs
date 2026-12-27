use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{TranscriptItemKey, UnixMillis};
use crate::durable::MachineId;
use crate::id::LfSessionId;

/// One install, independently of its connection to the owning Machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ContinuitySeat {
    pub id: String,
    pub device: String,
}

/// The public metadata for a draft. The text never travels on a subscription.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionDraft {
    /// Stable across edits and claims. The sending seat uses this as its steer key.
    pub id: String,
    pub holder: ContinuitySeat,
    pub char_count: u32,
    /// Unix time in milliseconds.
    pub updated_at: UnixMillis,
    /// Opaque identity of this saved draft at this holder.
    pub revision: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionReadingHandoff {
    pub from: ContinuitySeat,
    pub last_read_key: TranscriptItemKey,
    /// Unix time in milliseconds.
    pub handed_off_at: UnixMillis,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionContinuity {
    pub session_id: LfSessionId,
    #[serde(deserialize_with = "Option::deserialize")]
    pub machine_id: Option<MachineId>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub draft: Option<SessionDraft>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub handoff: Option<SessionReadingHandoff>,
    /// The outgoing draft revision from the most recent ownership transfer.
    #[serde(deserialize_with = "Option::deserialize")]
    pub claimed_draft_revision: Option<String>,
}

/// The private text accepted by a save and returned only by a claim.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct DraftText(pub String);

impl std::fmt::Debug for DraftText {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("DraftText([redacted])")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionDraftClaim {
    pub text: DraftText,
    pub continuity: SessionContinuity,
}
