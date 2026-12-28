//! Bounded provider transcript pages. Item keys identify rendered items;
//! cursors are opaque and only meaningful to the Machine that minted them.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{HarnessModel, ModelSwitchCapability, ProviderTimestamp, TokenUsage, UnixSeconds};
use crate::chat::types::Lifecycle;
use crate::id::{AgentSessionId, LfSessionId};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionTranscriptPage {
    pub session_id: LfSessionId,
    pub session: TranscriptSession,
    #[serde(deserialize_with = "Option::deserialize")]
    pub conversation: Option<TranscriptConversation>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TranscriptSession {
    pub interactive: bool,
    pub title: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub skill: Option<String>,
    /// Recorded Session completion, else the agent's recorded exit.
    #[serde(deserialize_with = "Option::deserialize")]
    pub ended_at: Option<UnixSeconds>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub agent: Option<HarnessModel>,
    /// What a running interactive agent can do with a same-harness model pick.
    #[serde(deserialize_with = "Option::deserialize")]
    pub model_switch: Option<ModelSwitchCapability>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TranscriptConversation {
    #[serde(deserialize_with = "Option::deserialize")]
    pub harness: Option<String>,
    pub agent_session_id: AgentSessionId,
    pub retention: TranscriptRetention,
    pub window: TranscriptWindow,
    pub content: TranscriptContent,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum TranscriptContent {
    Read {
        turns: Vec<TranscriptTurn>,
    },
    FactsOnly {
        reason: String,
        facts: Vec<TranscriptTurnFact>,
    },
    Unreadable {
        reason: String,
        facts: Vec<TranscriptTurnFact>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TranscriptTurnFact {
    pub turn: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub started_at: Option<UnixSeconds>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub settled_at: Option<UnixSeconds>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub status: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TranscriptRetention {
    #[serde(deserialize_with = "Option::deserialize")]
    pub path: Option<String>,
    pub policy: TranscriptRetentionPolicy,
    #[serde(deserialize_with = "Option::deserialize")]
    pub expires_after: Option<UnixSeconds>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum TranscriptRetentionPolicy {
    Kept {},
    ClaudeCleanup {
        days: u32,
        #[serde(deserialize_with = "Option::deserialize")]
        settings: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TranscriptWindow {
    pub source_gen: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub older: Option<String>,
    pub trailing_partial: bool,
    #[serde(deserialize_with = "Option::deserialize")]
    pub source_bytes: Option<u64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub last_written_at: Option<UnixSeconds>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TranscriptTurn {
    #[serde(deserialize_with = "Option::deserialize")]
    pub key: Option<TranscriptItemKey>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub id: Option<String>,
    pub state: TranscriptTurnState,
    #[serde(deserialize_with = "Option::deserialize")]
    pub started_at: Option<ProviderTimestamp>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub ended_at: Option<ProviderTimestamp>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub model: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub usage: Option<TokenUsage>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub provenance: Option<TranscriptTurnProvenance>,
    pub items: Vec<TranscriptItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum TranscriptTurnProvenance {
    Continued {},
    Retried { step: String, reason: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum TranscriptTurnState {
    Running,
    Ended,
    Interrupted,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TranscriptItemKey {
    pub source_gen: String,
    pub record_locator: String,
    pub part_ordinal: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TranscriptItem {
    pub key: TranscriptItemKey,
    #[serde(deserialize_with = "Option::deserialize")]
    pub native_id: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub at: Option<ProviderTimestamp>,
    pub content: TranscriptItemContent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum TranscriptItemContent {
    Request {
        from: TranscriptRequestSource,
        body: TranscriptText,
    },
    Message {
        #[serde(deserialize_with = "Option::deserialize")]
        phase: Option<String>,
        body: TranscriptText,
    },
    Thought {
        body: TranscriptText,
    },
    Tool {
        name: String,
        status: Lifecycle,
        #[serde(deserialize_with = "Option::deserialize")]
        subject: Option<TranscriptToolSubject>,
        #[serde(deserialize_with = "Option::deserialize")]
        working_directory: Option<String>,
        #[serde(deserialize_with = "Option::deserialize")]
        input: Option<TranscriptText>,
        #[serde(deserialize_with = "Option::deserialize")]
        output: Option<TranscriptText>,
        effect: TranscriptToolEffect,
        /// Null while the tool runs or when the harness recorded no usable timing.
        #[serde(deserialize_with = "Option::deserialize")]
        duration_ms: Option<u64>,
        /// The shell process's recorded exit code, when the harness supplies one.
        #[serde(deserialize_with = "Option::deserialize")]
        exit_code: Option<i64>,
    },
    OmittedRecord {
        reason: String,
        source_bytes: u64,
    },
}

/// What a tool did to the world, decided once by the Machine so every client
/// folds and filters tools the same way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum TranscriptToolEffect {
    Reads,
    Runs,
    Edits,
    Other,
}

/// One entity from the tool's input, not a claim about its output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TranscriptToolSubject {
    pub kind: TranscriptToolSubjectKind,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum TranscriptToolSubjectKind {
    File,
    Command,
    Query,
    Url,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum TranscriptRequestSource {
    Person,
    Injected,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TranscriptText {
    pub text: String,
    pub total_bytes: u64,
    #[serde(deserialize_with = "Option::deserialize")]
    pub more: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TranscriptItemChunk {
    pub offset: u64,
    pub text: String,
    pub total_bytes: u64,
    #[serde(deserialize_with = "Option::deserialize")]
    pub more: Option<String>,
}
