use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{Checkpoint, Landing, MachineWire};
use crate::durable::MachineRef;
use crate::id::{WorkId, WorkspaceId};

/// Flow-driven readiness derived from this Machine's evidence, never a
/// separately stored queue. Driven by Run checkpoints, blocked landings, and
/// account quota limits — never Session turn completions (those stay on
/// `SessionStatus`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadyList {
    #[serde(deserialize_with = "MachineWire::deserialize")]
    pub machine: MachineRef,
    pub observed_at: i64,
    pub items: Vec<ReadyItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadyItem {
    /// Stable for the target's lifetime and generation. Quota keys are
    /// account-scoped so readers can fold the same limit across Machines.
    pub key: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub work_id: Option<WorkId>,
    pub kind: ReadyItemKind,
    pub sentence: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum ReadyItemKind {
    Checkpoint {
        checkpoint: Checkpoint,
    },
    LandingBlocked {
        workspace_id: WorkspaceId,
        landing: Landing,
    },
    QuotaLimit {
        account_id: String,
        limit: String,
        #[serde(deserialize_with = "Option::deserialize")]
        resets_at: Option<i64>,
    },
}
