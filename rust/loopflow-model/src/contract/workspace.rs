use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::UnixSeconds;
use crate::delivery::{PrLandingState, PrPhase};
use crate::id::{LandingId, PullRequestId, RunId, WorkId, WorkspaceId};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceList {
    pub workspaces: Vec<Workspace>,
}

/// What kept an ended Work's checkout on this Machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
#[serde(rename_all = "snake_case")]
pub enum RetirementCause {
    Viewed,
    Running,
    UncommittedChanges,
    UnsettledDelivery,
    UnreadablePr,
    Persistent,
    Other,
}

impl RetirementCause {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Viewed => "viewed",
            Self::Running => "running",
            Self::UncommittedChanges => "uncommitted_changes",
            Self::UnsettledDelivery => "unsettled_delivery",
            Self::UnreadablePr => "unreadable_pr",
            Self::Persistent => "persistent",
            Self::Other => "other",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceRetirement {
    #[serde(deserialize_with = "Option::deserialize")]
    pub cause: Option<RetirementCause>,
    pub needs_person: bool,
    pub sentence: String,
}

/// Machine-owned Git slot. A stack points at Work and a branch, never at a
/// Workspace ID on another Machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Workspace {
    pub id: WorkspaceId,
    #[serde(deserialize_with = "Option::deserialize")]
    pub work_id: Option<WorkId>,
    pub repository: WorkId,
    pub path: String,
    pub branch: String,
    pub base_commit: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub stack_parent_work_id: Option<WorkId>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub stack_parent_branch: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub pull_request: Option<PullRequest>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub landing: Option<Landing>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub ci_incident: Option<CiIncident>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub primary_run_id: Option<RunId>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub ended_at: Option<UnixSeconds>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub retirement: Option<WorkspaceRetirement>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PullRequest {
    pub id: PullRequestId,
    pub phase: PrPhase,
    /// A reservation has an ID before GitHub assigns either of these.
    #[serde(deserialize_with = "Option::deserialize")]
    pub number: Option<u32>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub url: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub head_sha: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Landing {
    pub id: LandingId,
    pub generation: u64,
    pub state: PrLandingState,
    pub requested_head_sha: String,
    pub sentence: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CiIncident {
    pub identity: String,
    pub landing_id: LandingId,
    pub landing_generation: u64,
    pub failed_head_sha: String,
    pub failing_checks: Vec<String>,
}
