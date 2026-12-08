//! Target client DTOs. A type may change until its first producer serves it.

mod harness_models;
mod machine_state;
mod ready;
mod run;
mod session;
mod session_continuity;
mod session_switch;
mod session_transcript;
mod system;
mod usage;
mod work;
mod workspace;

pub use harness_models::ModelSwitchCapability;
pub use machine_state::{MachineState, WorkState};
pub use ready::{ReadyItem, ReadyItemKind, ReadyList};
pub use run::{
    Checkpoint, CheckpointAnswer, CheckpointOption, CheckpointParty, CheckpointReplyRequest,
    CheckpointReplyResult, FlowSource, ListedRun, Run, RunAdmitRequest, RunAdmitResult, RunList,
    RunState, RunStatus, RunStep, RunStepState,
};
pub use session::{Session, SessionStatus, Steer, SteerTarget, Usage, Viewers};
pub use session_continuity::{
    ContinuitySeat, DraftText, SessionContinuity, SessionDraft, SessionDraftClaim,
    SessionReadingHandoff,
};
pub use session_switch::{SessionSwitchOutcome, SessionSwitchResult};
pub use session_transcript::{
    SessionTranscriptPage, TranscriptContent, TranscriptConversation, TranscriptItem,
    TranscriptItemChunk, TranscriptItemContent, TranscriptItemKey, TranscriptRequestSource,
    TranscriptRetention, TranscriptRetentionPolicy, TranscriptSession, TranscriptText,
    TranscriptToolEffect, TranscriptToolSubject, TranscriptToolSubjectKind, TranscriptTurn,
    TranscriptTurnFact, TranscriptTurnState, TranscriptUsage, TranscriptWindow,
};
pub use system::{
    ConfigExplain, ConfigLayer, ConfigLayerSource, ConfigValue, Remote, SyncChannelStatus,
    SyncScope, SyncStatus,
};
pub use usage::{SkillUsage, TaskSpend, UsageReport};
pub use work::{
    Comment, MachineSpend, MemoryNote, Setting, SpendCompleteness, Work, WorkDetail, WorkList,
    WorkSpend,
};
pub use workspace::{CiIncident, Landing, PullRequest, Workspace, WorkspaceList};

use serde::Deserialize;

use crate::durable::{MachineId, MachineRef};

/// Target reads require the full Machine reference. Keep the released decoder
/// for reads of older receipts, which also accepted omitted keys.
#[derive(Deserialize)]
#[serde(remote = "MachineRef", deny_unknown_fields)]
struct MachineWire {
    #[serde(deserialize_with = "Option::deserialize")]
    id: Option<MachineId>,
    #[serde(deserialize_with = "Option::deserialize")]
    label: Option<String>,
}

#[cfg(test)]
mod tests;
