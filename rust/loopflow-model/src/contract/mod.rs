//! Target client DTOs. A type may change until its first producer serves it.

mod attention;
mod overlay;
mod run;
mod session;
mod system;
mod work;
mod workspace;

pub use attention::{AttentionItem, AttentionItemKind, AttentionList};
pub use overlay::{ExecutionOverlay, WorkExecutionOverlay};
pub use run::{
    FlowSource, HumanStopOption, HumanStopPayload, RunAnswer, RunAnswerRequest, RunAnswerResponse,
    RunPosition, RunRecord, RunState, RunStepRecord, RunStepState,
};
pub use session::{
    SessionPresence, SessionSnapshot, SessionUsageSummary, SteerRecord, SteerTarget,
    ViewerRegistrySummary,
};
pub use system::{
    ConfigExplainResponse, ConfigLayer, ConfigLayerSource, ConfigLayerValue, MachineReading,
    SyncChannelStatus, SyncScope, SyncStatusResponse,
};
pub use work::{
    MachineSpend, SpendCompleteness, WorkCommentItem, WorkDetailResponse, WorkListResponse,
    WorkMemoryItem, WorkNode, WorkSettingEntry, WorkSpendBreakdown,
};
pub use workspace::{
    CiIncidentSummary, LandingSummary, PullRequestSummary, WorkspaceListResponse, WorkspaceRecord,
};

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
