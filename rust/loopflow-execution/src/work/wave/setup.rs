//! A Wave's effective setup, including the source of each setting.
//! Defaults follow Work ancestry and Machine overrides use local settings.
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::config::ConfigSource;

/// One effective setting; `value` is absent when nothing chooses one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SetupValue {
    pub value: Option<String>,
    pub source: ConfigSource,
    pub scope: Option<crate::config::settings::SettingScope>,
    pub locator: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WaveSetup {
    pub graph: SetupValue,
    /// `on` when the Wave's Tasks turn auto on as they take up their Graph.
    pub auto: SetupValue,
    pub agent: SetupValue,
    /// Agent by skill name, for every skill some layer names.
    pub skill_agents: BTreeMap<String, SetupValue>,
    /// Where the Wave's new Tasks run.
    pub tasks_machine: SetupValue,
    /// Where the Wave's Session runs.
    pub session_machine: SetupValue,
}
