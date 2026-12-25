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

impl FileAccess {
    const SETTINGS: &str =
        "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_AllFiles";

    pub fn new(subject: FileAccessSubject, full_disk: FullDiskAccess) -> Self {
        let sentence = match &subject {
            FileAccessSubject::App { name, .. } => match full_disk {
                FullDiskAccess::Granted => format!("macOS lists agents as {name}. Full Disk Access is on."),
                FullDiskAccess::NotGranted => format!("macOS asks before agents open Desktop, Documents, or Downloads, and lists them as {name}. Full Disk Access is off."),
                FullDiskAccess::Unknown => format!("macOS attributes agents to {name}, but Full Disk Access could not be verified."),
            },
            FileAccessSubject::Binary { path } => format!("Agents run as {path}. macOS lists this binary separately from Loopflow and does not prompt for folder access."),
            FileAccessSubject::Unknown => "Could not determine which application macOS attributes agents to.".into(),
        };
        let app = matches!(subject, FileAccessSubject::App { .. });
        Self {
            subject,
            full_disk,
            sentence,
            warning: !app || full_disk == FullDiskAccess::Unknown,
            settings_url: app.then(|| Self::SETTINGS.to_owned()),
        }
    }
}
