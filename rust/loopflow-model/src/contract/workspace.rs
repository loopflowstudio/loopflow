use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::delivery::{PrLandingState, PrPhase};
use crate::durable::RepositoryId;
use crate::id::{LandingId, PullRequestId, RunId, WorkId, WorkspaceId};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceListResponse {
    pub workspaces: Vec<WorkspaceRecord>,
}

/// Machine-owned Git slot. A stack points at Work and a branch, never at a
/// Workspace ID on another Machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceRecord {
    pub id: WorkspaceId,
    #[serde(deserialize_with = "Option::deserialize")]
    pub work_id: Option<WorkId>,
    pub repository_id: RepositoryId,
    pub path: String,
    pub branch: String,
    pub base_commit: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub stack_parent_work_id: Option<WorkId>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub stack_parent_branch: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub pull_request: Option<PullRequestSummary>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub landing: Option<LandingSummary>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub ci_incident: Option<CiIncidentSummary>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub primary_run_id: Option<RunId>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub ended_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PullRequestSummary {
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
pub struct LandingSummary {
    pub id: LandingId,
    pub generation: u64,
    pub state: PrLandingState,
    pub requested_head_sha: String,
    pub sentence: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CiIncidentSummary {
    pub identity: String,
    pub landing_id: LandingId,
    pub landing_generation: u64,
    pub failed_head_sha: String,
    pub failing_checks: Vec<String>,
}
