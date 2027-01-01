use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::UnixSeconds;
use crate::durable::MachineId;
use crate::id::WorkId;

/// The reader's knowledge of one Machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "MachineReading_{T}")]
pub struct MachineReading<T> {
    pub machine: MachineId,
    #[serde(deserialize_with = "Option::deserialize")]
    pub label: Option<String>,
    pub reading: MachineReadingValue<T>,
}

impl<T> MachineReading<T> {
    pub fn trimmed_label(&self) -> Option<&str> {
        self.label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    pub fn display_name(&self) -> &str {
        self.trimmed_label().unwrap_or("another Machine")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[schemars(rename = "MachineReadingValue_{T}")]
#[non_exhaustive]
pub enum MachineReadingValue<T> {
    Live {
        value: T,
    },
    Cached {
        at: UnixSeconds,
        value: T,
    },
    Unreachable {
        #[serde(deserialize_with = "Option::deserialize")]
        last_seen_at: Option<UnixSeconds>,
        reason: String,
    },
}

impl<T> MachineReadingValue<T> {
    pub fn held(&self) -> Option<&T> {
        match self {
            Self::Live { value } | Self::Cached { value, .. } => Some(value),
            Self::Unreachable { .. } => None,
        }
    }
}

/// Launch order including model fallbacks, before provider availability checks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AgentOrder {
    pub order: Vec<String>,
    pub pinned: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum SkillRoute {
    Resolved {
        agent_order: AgentOrder,
        #[serde(deserialize_with = "Option::deserialize")]
        source: Option<ConfigLayerSource>,
    },
    Unselected,
    Invalid {
        error: String,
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
    LocalWorkSetting { work_id: WorkId },
    RepoFile { work_id: WorkId },
    PersonalRoot,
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
    Repository { work_id: WorkId },
    PersonalRoot { work_id: WorkId },
}
