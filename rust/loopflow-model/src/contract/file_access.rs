use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The responsible process macOS uses for a held agent's file access.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum FileAccessSubject {
    App { name: String, bundle_path: String },
    Binary { path: String },
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum FullDiskAccess {
    Granted,
    NotGranted,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileAccess {
    pub subject: FileAccessSubject,
    pub full_disk: FullDiskAccess,
    pub sentence: String,
    pub warning: bool,
    #[serde(deserialize_with = "Option::deserialize")]
    pub settings_url: Option<String>,
}
