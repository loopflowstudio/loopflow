//! What each native client (Claude Code, Codex, OpenCode, Pi, Antigravity)
//! writes.
//!
//! Nothing here opens Loopflow's store, starts a process or reads the process
//! table; `loopflow-execution` does that with what these modules decode.

mod antigravity;
pub mod antigravity_decode;
mod claude;
pub mod claude_decode;
mod codex;
pub mod codex_decode;
pub mod fact;
mod lf_tag;
mod opencode;
pub mod opencode_decode;
mod pi;
pub mod pi_decode;
mod redact;
pub use redact::sanitize_error_message;
pub mod transcript;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::Result;
use loopflow_model::contract::HarnessModel;
pub use loopflow_model::contract::ModelSwitchCapability;
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HarnessKind {
    Codex,
    Claude,
    OpenCode,
    Pi,
    Antigravity,
}

impl HarnessKind {
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "codex" => Some(Self::Codex),
            "claude" => Some(Self::Claude),
            "opencode" => Some(Self::OpenCode),
            "pi" => Some(Self::Pi),
            "agy" => Some(Self::Antigravity),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::OpenCode => "opencode",
            Self::Pi => "pi",
            Self::Antigravity => "agy",
        }
    }

    pub const ALL: [Self; 5] = [
        Self::Claude,
        Self::Codex,
        Self::OpenCode,
        Self::Pi,
        Self::Antigravity,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Claude => "Claude",
            Self::Codex => "Codex",
            Self::Antigravity => "Antigravity",
            Self::OpenCode => "OpenCode",
            Self::Pi => "Pi",
        }
    }

    pub fn named_model(self, model: Option<&str>) -> HarnessModel {
        format_model(self.as_str(), self.display_name(), model)
    }

    /// What this client writes and where; launching it is execution's
    /// `harness::launcher`.
    pub fn harness(self) -> &'static dyn Harness {
        match self {
            Self::Claude => &Claude,
            Self::Codex => &Codex,
            Self::OpenCode => &OpenCode,
            Self::Pi => &Pi,
            Self::Antigravity => &Antigravity,
        }
    }
}

/// Preserve unknown provider IDs in recorded Sessions.
pub fn named_model(harness: &str, model: Option<&str>) -> Option<HarnessModel> {
    let harness = harness.trim();
    if harness.is_empty() {
        return None;
    }
    let name = HarnessKind::parse(harness)
        .map(HarnessKind::display_name)
        .unwrap_or(harness);
    Some(format_model(harness, name, model))
}

fn format_model(harness: &str, name: &str, model: Option<&str>) -> HarnessModel {
    let model = model.map(str::trim).filter(|id| !id.is_empty());
    HarnessModel {
        harness: harness.to_owned(),
        model: model.map(str::to_owned),
        harness_label: name.to_owned(),
        label: match model {
            Some(id) => format!("{name} · {id}"),
            None => name.to_owned(),
        },
    }
}

#[derive(Debug)]
pub struct Claude;

#[derive(Debug)]
pub struct Codex;

#[derive(Debug)]
pub struct OpenCode;

#[derive(Debug)]
pub struct Pi;

#[derive(Debug)]
pub struct Antigravity;

/// Whether `command` runs the program named `program`, at any path.
fn command_program(command: &str, program: &str) -> bool {
    command.split_whitespace().any(|part| {
        Path::new(part)
            .file_name()
            .is_some_and(|name| name == program)
    })
}

/// What a native client declares about itself: the commands that are it,
/// where it keeps transcripts and for how long, its model names and sign-in.
pub trait Harness: Sync + std::fmt::Debug {
    fn kind(&self) -> HarnessKind;
    fn model_switch_capability(&self) -> ModelSwitchCapability {
        ModelSwitchCapability::RestartRequired
    }
    /// Whether `command` is this client serving a headless conversation.
    fn recognizes_driver(&self, command: &str) -> bool;
    /// Markers a new conversation must clear from a parent provider's shell.
    fn caller_session_env(&self) -> &'static [&'static str];
    fn title_args(&self, _name: &str) -> Vec<String> {
        Vec::new()
    }
    fn model_rungs(&self) -> &'static [&'static str] {
        &[]
    }
    fn sign_in_advice(&self) -> &'static str;
    fn provider_env(&self) -> &'static [&'static str] {
        &[]
    }
    fn api_key_env(&self) -> &'static [&'static str] {
        &[]
    }
    fn validate_model(&self, _model: &str) -> Result<()> {
        Ok(())
    }

    /// Where the client keeps its conversations on this Machine.
    fn transcript_home(&self) -> PathBuf;
    /// The conversation a transcript file name holds.
    fn transcript_id<'a>(&self, _name: &'a str) -> Option<&'a str> {
        None
    }
    /// The directory under a home holding transcripts, and how deep they are.
    fn transcript_root(&self, home: &Path) -> (PathBuf, usize) {
        (home.join("projects"), 1)
    }
    fn transcript_watch_store(&self, _home: &Path) -> Option<PathBuf> {
        None
    }
    fn direct_transcript(&self, _home: &Path, _cwd: &Path, _id: &str) -> Option<PathBuf> {
        None
    }
    fn transcript_siblings(&self) -> bool {
        false
    }
    fn expiry_policy(&self, _home: Option<&Path>) -> transcript::ExpiryPolicy {
        transcript::ExpiryPolicy::Kept
    }
    fn transcript_markers(&self) -> &'static [&'static [u8]] {
        &transcript::live::MARKERS
    }
    /// When a person last typed into each wanted conversation, in Unix
    /// milliseconds.
    fn human_input_times(&self, _home: &Path, _wanted: &BTreeSet<&str>) -> BTreeMap<String, i64> {
        BTreeMap::new()
    }
    fn transcript_completion_detail(&self, _turn: &transcript::Turn, detail: &mut Value) {
        detail["error"] = Value::Null;
    }
}

/// `variable` when set and not empty, else `default` under the person's home.
fn home_from_env(variable: &str, default: &str) -> PathBuf {
    std::env::var_os(variable)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(default))
}

#[cfg(test)]
mod tests {
    use super::{HarnessKind, ModelSwitchCapability};

    #[test]
    fn named_model_uses_the_recorded_id_or_just_the_harness_name() {
        for kind in HarnessKind::ALL {
            let default = kind.named_model(None);
            assert_eq!(default.harness, kind.as_str());
            assert_eq!(default.harness_label, kind.display_name());
            assert_eq!(default.label, kind.display_name());
            assert_eq!(default.model, None);
            assert_eq!(super::named_model(kind.as_str(), Some("  ")), Some(default));

            let agent = kind.named_model(Some("vendor/model"));
            assert_eq!(
                agent.label,
                format!("{} · vendor/model", kind.display_name())
            );
            assert_eq!(agent.model.as_deref(), Some("vendor/model"));
            assert_eq!(
                super::named_model(&format!(" {} ", kind.as_str()), Some(" vendor/model ")),
                Some(agent)
            );
        }
        assert_eq!(super::named_model(" ", Some("model")), None);
        let unknown = super::named_model(" other ", Some("x")).unwrap();
        assert_eq!(unknown.harness, "other");
        assert_eq!(unknown.label, "other · x");
    }

    #[test]
    fn model_switch_capability_matches_each_native_client() {
        for kind in HarnessKind::ALL {
            let expected = match kind {
                HarnessKind::OpenCode | HarnessKind::Pi => ModelSwitchCapability::LiveModelSwitch,
                HarnessKind::Claude | HarnessKind::Codex | HarnessKind::Antigravity => {
                    ModelSwitchCapability::RestartRequired
                }
            };
            assert_eq!(
                kind.harness().model_switch_capability(),
                expected,
                "{kind:?}"
            );
        }
    }

    #[test]
    fn parsing_normalizes_case_and_whitespace() {
        assert_eq!(
            HarnessKind::parse(" claUDe ").map(HarnessKind::as_str),
            Some("claude")
        );
        assert_eq!(
            HarnessKind::parse(" CODEX").map(HarnessKind::as_str),
            Some("codex")
        );
        assert_eq!(
            HarnessKind::parse("OpenCode").map(HarnessKind::as_str),
            Some("opencode")
        );
        assert_eq!(
            HarnessKind::parse(" AGY").map(HarnessKind::as_str),
            Some("agy")
        );
        assert_eq!(HarnessKind::parse("antigravity"), None);
        assert_eq!(
            HarnessKind::parse("lfharness").map(HarnessKind::as_str),
            None
        );
    }
}
