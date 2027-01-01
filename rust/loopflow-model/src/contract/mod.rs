//! Target client DTOs. A type may change until its first producer serves it.

mod file_access;
mod harness_models;
mod machine_state;
mod run;
mod session;
mod session_continuity;
mod session_image;
mod session_live_tail;
mod session_switch;
mod session_transcript;
mod session_turn_diffs;
mod system;
mod time;
mod usage;
mod work;
mod work_proof;
mod work_review;
mod workspace;

pub use crate::delivery::{QueuedCompletion, QueuedCompletionStatus};
pub use file_access::{FileAccess, FileAccessSubject, FullDiskAccess};
pub use harness_models::{
    HarnessCatalog, HarnessDetail, HarnessModel, HarnessModelOption, ModelSwitchCapability,
};
pub use machine_state::{
    DiskCondition, DiskNotice, FleetState, MachineState, ProviderLimit, RegistrationStanding,
    RepositoryRegistration, SetAside, WorkAgent, WorkAttendance, WorkAutoChange, WorkExecution,
    WorkExecutionStatus,
};
pub use run::{
    Checkpoint, CheckpointAnswer, CheckpointOption, CheckpointOutcome, CheckpointParty,
    CheckpointReplyRequest, CheckpointReplyResult, ExternalWait, FlowSelector, FlowSource,
    ListedRun, Run, RunAdmitRequest, RunAdmitResult, RunList, RunState, RunStatus, RunStep,
    RunStepState, Stop,
};
pub use session::{Session, SessionStatus, Steer, SteerTarget, Viewers};
pub use session_continuity::{
    ContinuitySeat, DraftText, SessionContinuity, SessionDraft, SessionDraftClaim,
    SessionReadingHandoff,
};
pub use session_image::{ImageBase64, SessionImageSaved};
pub use session_live_tail::SessionLiveTail;
pub use session_switch::{SessionSwitchOutcome, SessionSwitchResult};
pub use session_transcript::{
    SessionTranscriptPage, TranscriptContent, TranscriptConversation, TranscriptItem,
    TranscriptItemChunk, TranscriptItemContent, TranscriptItemKey, TranscriptRequestSource,
    TranscriptRetention, TranscriptRetentionPolicy, TranscriptSession, TranscriptText,
    TranscriptToolEffect, TranscriptToolSubject, TranscriptToolSubjectKind, TranscriptTurn,
    TranscriptTurnFact, TranscriptTurnProvenance, TranscriptTurnState, TranscriptWindow,
};
pub use session_turn_diffs::{
    ChangedLines, SessionTurnDiff, SessionTurnFile, SessionTurnPatch, TurnSide,
};
pub use system::{
    AgentOrder, ConfigExplain, ConfigLayer, ConfigLayerSource, ConfigValue, MachineReading,
    MachineReadingValue, SkillRoute, SyncChannelStatus, SyncScope, SyncStatus,
};
pub use time::{ProviderTimestamp, UnixMillis, UnixSeconds};
pub use usage::{
    RepositoryUsage, RepositoryUsageSeries, SkillUsage, TokenUsage, UsageBucket, UsageBucketTotals,
    UsageMachineAttribution, UsageMachineStatus, UsageMultiScale, UsageReport, UsageScaleSeries,
    WorkUsage,
};
pub use work::{
    ChatBinding, Comment, CompletionParent, CompletionPreview, DocBinding, MachineSpend,
    MemoryNote, Repository, Setting, SpendCompleteness, TrackerBinding, Work, WorkDetail, WorkEnd,
    WorkEndReason, WorkEnding, WorkKind, WorkList, WorkOwner, WorkSpend,
};
pub use work_proof::{ProofAvailability, ProofOutcome, ProofReceipt, WorkProof};
pub use work_review::{
    FollowUp, FollowUpKind, LandedPr, LandedRow, PrBody, RetainedPageRow, RetainedReviewPage,
    ReviewPageRow, WorkFollows, WorkReview,
};
pub use workspace::{
    CiIncident, Landing, PullRequest, RetirementCause, Workspace, WorkspaceList,
    WorkspaceRetirement,
};

#[cfg(test)]
mod tests;
