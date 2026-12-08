use serde::{Deserialize, Serialize};

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ModelSwitchCapability {
    LiveModelSwitch,
    #[default]
    RestartRequired,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HarnessModelOption {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub monospace: bool,
    #[serde(default)]
    pub is_default: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HarnessCatalogEntry {
    #[serde(default)]
    pub harness: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub installed: bool,
    #[serde(default)]
    pub model_switch: ModelSwitchCapability,
    #[serde(default)]
    pub models: Vec<HarnessModelOption>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub models_error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct HarnessCatalog {
    pub harnesses: Vec<HarnessCatalogEntry>,
    pub observed_at: i64,
}
