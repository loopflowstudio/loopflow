use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::UnixSeconds;
use crate::id::{WorkId, WorkspaceId};
use crate::plan::PublishedPullRequest;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkReview {
    pub pages: Vec<ReviewPageRow>,
    pub landed: Vec<LandedRow>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub landed_next: Option<WorkId>,
    pub follow_ups: Vec<FollowUp>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReviewPageRow {
    pub work_id: WorkId,
    pub work_title: String,
    pub workspace_id: WorkspaceId,
    pub workspace_branch: String,
    pub path: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub title: Option<String>,
    pub modified_at: UnixSeconds,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LandedRow {
    pub work_id: WorkId,
    pub repository_id: WorkId,
    #[serde(deserialize_with = "Option::deserialize")]
    pub parent_id: Option<WorkId>,
    pub number: u32,
    pub url: String,
    pub title: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub brief: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub body: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub merge_commit: Option<String>,
    pub open: bool,
    pub landed_at: UnixSeconds,
    pub pages: Vec<RetainedPageRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RetainedPageRow {
    pub path: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub title: Option<String>,
    pub modified_at: UnixSeconds,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RetainedReviewPage {
    pub work_id: WorkId,
    pub path: String,
    pub html: String,
    pub modified_at: UnixSeconds,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LandedPr {
    pub title: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub merge_commit: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub merged_at: Option<UnixSeconds>,
    pub body: PrBody,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum PrBody {
    Available { text: String },
    Empty,
    Unavailable { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FollowUp {
    pub follows: WorkId,
    pub work_id: WorkId,
    pub title: String,
    pub kind: FollowUpKind,
    #[serde(deserialize_with = "Option::deserialize")]
    pub pull_request: Option<PublishedPullRequest>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum FollowUpKind {
    FollowUp,
    Revert,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkFollows {
    pub work_id: WorkId,
    pub kind: FollowUpKind,
}
