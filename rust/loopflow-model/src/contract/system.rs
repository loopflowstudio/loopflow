use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::MachineWire;
use crate::durable::{MachineRef, RepositoryId};
use crate::id::WorkId;

/// The reader's knowledge of one Machine, never a statement by that Machine
/// about its own availability.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum Remote<T> {
    Live {
        value: T,
    },
    Cached {
        at: i64,
        value: T,
    },
    Unreachable {
        #[serde(deserialize_with = "MachineWire::deserialize")]
        machine: MachineRef,
        #[serde(deserialize_with = "Option::deserialize")]
        last_seen_at: Option<i64>,
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConfigExplain {
    pub key: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub value: Option<Value>,
    /// Ordered highest to lowest: invocation, leaf-to-Repo Work declarations,
    /// Git config at the Repo, enclosing Org Areas, My Work, then builtin.
    pub layers: Vec<ConfigLayer>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "ConfigExplainLayer")]
pub struct ConfigLayer {
    pub source: ConfigLayerSource,
    pub value: ConfigValue,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum ConfigLayerSource {
    Invocation,
    WorkSetting { work_id: WorkId },
    RepoGitConfig { repository_id: RepositoryId },
    PersonalGlobal { work_id: WorkId },
    Builtin,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum ConfigValue {
    Inherited,
    Cleared,
    Set { value: Value },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SyncStatus {
    pub channels: Vec<SyncChannelStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SyncChannelStatus {
    pub scope: SyncScope,
    pub pending_unsent: u64,
    #[serde(deserialize_with = "Option::deserialize")]
    pub in_flight_sequence: Option<u64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub degraded_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum SyncScope {
    Repository { repository_id: RepositoryId },
    PersonalRoot { work_id: WorkId },
}
