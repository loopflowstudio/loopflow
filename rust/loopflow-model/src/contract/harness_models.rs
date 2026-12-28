use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ModelSwitchCapability {
    LiveModelSwitch,
    RestartRequired,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HarnessModel {
    pub harness: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub model: Option<String>,
    pub harness_label: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HarnessModelOption {
    pub id: String,
    pub monospace: bool,
    pub is_default: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HarnessDetail {
    pub harness: String,
    pub label: String,
    pub installed: bool,
    pub model_switch: ModelSwitchCapability,
    pub models: Vec<HarnessModelOption>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub models_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HarnessCatalog {
    pub harnesses: Vec<HarnessDetail>,
    pub observed_at: i64,
}
