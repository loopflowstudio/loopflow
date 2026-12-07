use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::system::Remote;
use crate::comment::TaskCommentAuthor;
use crate::durable::{MachineId, MemoryId, RepositoryId};
use crate::id::WorkId;
use crate::revisions::Revisions;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkList {
    pub works: Vec<Work>,
    pub revisions: Revisions,
}

/// Planning only. A Workspace or Run can make a node a Task in a client
/// without changing the node itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Work {
    pub id: WorkId,
    #[serde(deserialize_with = "Option::deserialize")]
    pub parent_id: Option<WorkId>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub short_name: Option<String>,
    pub title: String,
    /// Present only when this Work is the Repository itself, not on its descendants.
    #[serde(deserialize_with = "Option::deserialize")]
    pub repository_id: Option<RepositoryId>,
    /// Optional remote metadata, including on Repository Work.
    #[serde(deserialize_with = "Option::deserialize")]
    pub remote_url: Option<String>,
}

impl Work {
    pub fn is_repository(&self) -> bool {
        self.repository_id.is_some()
    }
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
    /// A null entry is a clearing tombstone at this node, not an absent entry.
    #[serde(deserialize_with = "Option::deserialize")]
    pub value: Option<Value>,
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
    pub created_at: Option<String>,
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
    pub machines: Vec<Remote<MachineSpend>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MachineSpend {
    pub machine_id: MachineId,
    pub completeness: SpendCompleteness,
    #[serde(deserialize_with = "Option::deserialize")]
    pub cost_usd: Option<f64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub input_tokens: Option<u64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub output_tokens: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SpendCompleteness {
    Complete,
    Partial,
    Unavailable,
}
