use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{ConfigValue, ProviderTimestamp, TokenUsage, UnixSeconds, WorkExecution};
use crate::comment::TaskCommentAuthor;
use crate::durable::{MachineId, MemoryId};
use crate::id::WorkId;
use crate::revisions::Revisions;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkList {
    pub works: Vec<Work>,
    /// Default Attend route per Work, falling back to the answering Machine.
    /// An unresolved route has no entry. Routes can change independently of planning.
    pub routes: BTreeMap<WorkId, MachineId>,
    pub revisions: Revisions,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkKind {
    PersonalRoot,
    Repository,
    Area,
    Task,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Work {
    pub kind: WorkKind,
    pub id: WorkId,
    #[serde(deserialize_with = "Option::deserialize")]
    pub parent_id: Option<WorkId>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub short_name: Option<String>,
    pub title: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub repository: Option<Repository>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub tracker: Option<TrackerBinding>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub doc: Option<DocBinding>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub chat: Option<ChatBinding>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub ended: Option<WorkEnd>,
    pub rank: u32,
    #[serde(deserialize_with = "Option::deserialize")]
    pub owner: Option<WorkOwner>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkEnding {
    Complete,
    Abandon,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CompletionPreview {
    /// Selected parents whose children need a choice, in request order. Only completion skips parents with a recorded unmerged PR.
    pub parents: Vec<CompletionParent>,
    /// Unselected open descendants to echo in the completion choice.
    pub descendants: Vec<WorkId>,
    pub all_merged: bool,
    pub open_grandchildren: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CompletionParent {
    pub work: Work,
    pub children: Vec<Work>,
    /// Nearest open ancestor outside the selection, or null for top level.
    #[serde(deserialize_with = "Option::deserialize")]
    pub destination: Option<Work>,
}

impl Work {
    pub fn is_repository(&self) -> bool {
        self.kind == WorkKind::Repository
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Repository {
    #[serde(deserialize_with = "Option::deserialize")]
    pub remote_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TrackerBinding {
    pub provider: String,
    pub kind: String,
    pub external_id: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub identifier: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DocBinding {
    pub provider: String,
    pub kind: String,
    pub external_id: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChatBinding {
    pub provider: String,
    pub kind: String,
    pub external_id: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkEnd {
    pub at: UnixSeconds,
    pub reason: WorkEndReason,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkOwner {
    #[serde(deserialize_with = "Option::deserialize")]
    pub person: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub person_key: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub person_id: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub machine_id: Option<MachineId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkEndReason {
    Completed,
    Abandoned,
    Superseded,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkDetail {
    pub work: Work,
    /// From the root through `work`, inclusive.
    pub lineage: Vec<Work>,
    pub brief: String,
    pub memory: Vec<MemoryNote>,
    pub settings: Vec<Setting>,
    pub comments: Vec<Comment>,
    pub spend: WorkSpend,
    /// Execution as recorded by the answering Machine, not a peer reading.
    #[serde(deserialize_with = "Option::deserialize")]
    pub execution: Option<WorkExecution>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MemoryNote {
    pub id: MemoryId,
    /// The ancestor that owns the note (or this Work itself).
    pub work_id: WorkId,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Setting {
    pub work_id: WorkId,
    pub key: String,
    pub value: ConfigValue,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Comment {
    pub id: String,
    pub work_id: WorkId,
    pub body: String,
    #[serde(deserialize_with = "CommentAuthorWire::deserialize")]
    pub author: TaskCommentAuthor,
    #[serde(deserialize_with = "Option::deserialize")]
    pub created_at: Option<ProviderTimestamp>,
}

/// As with MachineRef, the released decoder still reads historical rows.
#[derive(Deserialize)]
#[serde(
    remote = "TaskCommentAuthor",
    tag = "kind",
    rename_all = "snake_case",
    deny_unknown_fields
)]
enum CommentAuthorWire {
    Person {
        #[serde(deserialize_with = "Option::deserialize")]
        name: Option<String>,
    },
    Integration,
    Session {
        session_id: String,
        #[serde(deserialize_with = "Option::deserialize")]
        requester: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkSpend {
    pub machines: Vec<MachineSpend>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MachineSpend {
    pub machine_id: MachineId,
    pub completeness: SpendCompleteness,
    #[serde(deserialize_with = "Option::deserialize")]
    pub synced_at: Option<UnixSeconds>,
    pub usage: TokenUsage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SpendCompleteness {
    Complete,
    Partial,
    Unavailable,
}
