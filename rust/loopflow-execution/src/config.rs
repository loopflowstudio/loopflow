//! Configuration loading for loopflow.
//!
//! Resolves committed defaults, personal settings, and declarations on Work
//! and its ancestors. See `settings` for precedence and provenance.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::error::LoadError;
use crate::work_context::WorkContextWalk;
use loopflow_harness::HarnessKind;
use loopflow_model::contract::AgentOrder;
use loopflow_storage::sqlite::WorkSettings;

pub mod catalog;
mod definitions;
pub mod environment;
pub mod files;
pub mod keys;
pub mod migrate;
pub mod placement;
pub mod reader;
pub mod remote;
pub mod settings;
use settings::Position;

/// Request participant carried across foreground launches, including SSH.
/// Only a non-empty value overrides personal configuration and Git.
pub const USER_NAME_ENV: &str = "LF_USER_NAME";

#[derive(schemars::JsonSchema, Debug, Clone, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct UserConfig {
    pub name: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CodexServiceTier {
    #[serde(alias = "standard")]
    Default,
    #[serde(alias = "fast")]
    Priority,
}

impl CodexServiceTier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Priority => "priority",
        }
    }
}

/// Resolve a display name from personal Loopflow configuration or Git's
/// user.name in `directory`.
fn load_user_name(directory: &Path) -> Result<Option<String>, LoadError> {
    // Naming a participant must work even when the planning store cannot be
    // read, including commands that repair or deliberately bypass the store.
    let settings = resolved(None, None).or_else(|error| {
        tracing::debug!(%error, "resolving participant from the personal file");
        resolved_global_file()
    })?;
    if let Some(name) = settings
        .config
        .user
        .name
        .as_deref()
        .and_then(loopflow_model::person::normalize_name)
    {
        return Ok(Some(name));
    }
    let Some(output) = Command::new("git")
        .arg("-C")
        .arg(directory)
        .args(["config", "--get", "user.name"])
        .output()
        .ok()
        .filter(|output| output.status.success())
    else {
        return Ok(None);
    };
    Ok(std::str::from_utf8(&output.stdout)
        .ok()
        .and_then(loopflow_model::person::normalize_name))
}

/// A boolean this Machine sets for itself in `config.yaml` under `home`, such
/// as `logs.linear_requests`; never read from a repository. Absent, unreadable
/// or not a boolean is off.
pub(crate) fn machine_flag(home: &Path, path: &[&str]) -> bool {
    let Ok(Some(file)) = load_yaml_file(&home.join("config.yaml")) else {
        return false;
    };
    let mut value = &file.value;
    for key in path {
        match value.get(*key) {
            Some(child) => value = child,
            None => return false,
        }
    }
    value.as_bool().unwrap_or(false)
}

/// Resolve a direct invocation's participant before execution moves Machines.
pub fn participant_name() -> Result<Option<String>, LoadError> {
    participant_name_in(Path::new("."))
}

/// The participant as `lf` would name them running in `directory`: an app
/// resolves a repository's Git name from that repository, not where it stands.
pub fn participant_name_in(directory: &Path) -> Result<Option<String>, LoadError> {
    load_user_name(directory)
}

/// Your stable person key: Git's `user.email` in `repo` (your global one when
/// the checkout is absent here), lowercased. Names are display only; a
/// committed file can name a person by this key.
pub fn participant_email(repo: &Path) -> Option<String> {
    let mut command = Command::new("git");
    if repo.is_dir() {
        command.arg("-C").arg(repo);
    }
    let output = command
        .args(["config", "--get", "user.email"])
        .output()
        .ok()
        .filter(|output| output.status.success())?;
    let email = std::str::from_utf8(&output.stdout).ok()?.trim();
    (!email.is_empty()).then(|| email.to_lowercase())
}

/// An explicit invocation-wide choice; definitions and defaults never set it.
pub const YOLO_OVERRIDE_ENV: &str = "LF_YOLO_OVERRIDE";
pub const CHROME_OVERRIDE_ENV: &str = "LF_CHROME_OVERRIDE";

pub const AGENT_OVERRIDE_ENV: &str = "LF_AGENT_OVERRIDE";

pub fn agent_override() -> Option<String> {
    settings::explicit_agent().ok().flatten()
}

/// How a recorded conversation continues under the invocation's agent choice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resume {
    /// The same provider resumes its native history with this model.
    Native(Option<String>),
    /// Another provider starts fresh from a log of the native history.
    Import { agent: String },
}

pub(crate) fn resume_choice(provider: &str, model: Option<&str>, selected: Option<&str>) -> Resume {
    let Some(agent) = selected.map(str::to_owned) else {
        return Resume::Native(model.map(str::to_owned));
    };
    let (selected, model) = parse_agent(&agent);
    if selected == provider {
        Resume::Native(model)
    } else {
        Resume::Import { agent }
    }
}

/// Select automatically only when exactly one supported harness is installed.
pub fn default_agent() -> Option<&'static str> {
    #[cfg(test)]
    let is_installed = |agent: HarnessKind| agent == HarnessKind::Codex;
    #[cfg(not(test))]
    let is_installed = |kind: HarnessKind| cached_harness_installed(kind);
    installed_agent(is_installed)
}

#[cfg(not(test))]
fn cached_harness_installed(kind: HarnessKind) -> bool {
    use std::collections::HashMap;
    use std::ffi::OsString;
    use std::sync::{LazyLock, Mutex};

    type HarnessPathCache = HashMap<(Option<OsString>, HarnessKind), bool>;
    static CACHE: LazyLock<Mutex<HarnessPathCache>> = LazyLock::new(Mutex::default);
    let key = (std::env::var_os("PATH"), kind);
    if let Some(&installed) = CACHE.lock().expect("harness PATH cache").get(&key) {
        return installed;
    }
    let installed = crate::harness::launcher(kind).installed();
    CACHE
        .lock()
        .expect("harness PATH cache")
        .insert(key, installed);
    installed
}

fn installed_agent(is_installed: impl Fn(HarnessKind) -> bool) -> Option<&'static str> {
    let mut installed = HarnessKind::ALL
        .into_iter()
        .filter(|agent| is_installed(*agent))
        .map(HarnessKind::as_str);
    let only = installed.next()?;
    installed.next().is_none().then_some(only)
}

pub(crate) fn select_agent(agent: Option<&str>) -> Result<&str, LoadError> {
    match agent {
        Some(agent) => Ok(agent),
        None => default_agent().ok_or(LoadError::AgentSelection),
    }
}

/// Authority is independent of the declaration's scope and target.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ConfigSource {
    Builtin,
    Repository,
    Personal,
    Environment,
    CommandLine,
}

impl ConfigSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Builtin => "builtin",
            Self::Repository => "repository",
            Self::Personal => "personal",
            Self::Environment => "environment",
            Self::CommandLine => "command_line",
        }
    }
}

/// Summary configuration for a specific path.
#[derive(schemars::JsonSchema, Debug, Clone, Serialize, Deserialize)]
pub struct SummaryConfig {
    pub path: String,
    #[serde(default)]
    pub tokens: Option<usize>,
    #[serde(default)]
    pub agent: Option<String>,
}

/// Interactive session launch configuration.
#[derive(schemars::JsonSchema, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct SessionConfig {
    /// Machine-local terminal application used to present detached sessions.
    #[serde(default)]
    pub terminal: Option<String>,
    pub idle_shutdown_seconds: u64,
    pub max_resident: Option<usize>,
    // Remove in task_c118380f31f14d07ba28669499efa395 after LOO-823 ships:
    // released lf still reads this shared config key. It no longer has an effect.
    #[serde(default, rename = "end_detached_after", skip_serializing)]
    #[schemars(skip)]
    _end_detached_after: Option<String>,
}

const IDLE_SHUTDOWN_SECONDS: u64 = 1800;

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            terminal: None,
            idle_shutdown_seconds: IDLE_SHUTDOWN_SECONDS,
            max_resident: None,
            _end_detached_after: None,
        }
    }
}

/// Parse `30`, `10s`, `5m`, `1h` or `2d`; a bare number is seconds.
pub fn parse_duration(value: &str) -> anyhow::Result<std::time::Duration> {
    let value = value.trim();
    let (number, multiplier) = match value.char_indices().last() {
        Some((at, 's')) => (&value[..at], 1),
        Some((at, 'm')) => (&value[..at], 60),
        Some((at, 'h')) => (&value[..at], 60 * 60),
        Some((at, 'd')) => (&value[..at], 24 * 60 * 60),
        _ => (value, 1),
    };
    let amount: u64 = number.parse().map_err(|_| {
        anyhow::anyhow!("invalid duration {value:?}; use seconds, 10s, 5m, 1h, or 2d")
    })?;
    Ok(std::time::Duration::from_secs(
        amount.saturating_mul(multiplier),
    ))
}

/// `auto: on`: each Task turns auto on as it takes up its Graph, unless
/// someone set it first. It has no other value; leave it out for none.
#[derive(schemars::JsonSchema, Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AutoDefault {
    On,
}

/// Repository merge policy; GitHub's allowed methods remain authoritative.
#[derive(schemars::JsonSchema, Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum MergeMethod {
    Merge,
    Squash,
    Rebase,
}

/// The repository's tracker. Without one the plan is in Loopflow's store,
/// on this Machine's hub when it has one. Every tracker names the team that
/// owns the repository's Tasks.
#[derive(schemars::JsonSchema, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(try_from = "RawTrackerConfig", into = "RawTrackerConfig")]
pub enum TrackerConfig {
    /// The ID of the repository's Linear Team.
    Linear { team: Option<String> },
    /// The Asana team's gid or URL. Tasks live in the team project named
    /// after the repository; Wave Projects are Asana projects in the team.
    Asana { team: String },
    /// `provider: git`, which the released `lf` still writes and reads: no
    /// tracker here. LOO-973 removes it once that release is gone.
    ReleasedGit,
}

#[derive(schemars::JsonSchema, Clone, Serialize, Deserialize)]
// Released shape until LOO-784 writes canonical spellings.
#[serde(tag = "provider", rename_all = "snake_case", deny_unknown_fields)]
#[schemars(!tag)]
enum RawTrackerConfig {
    /// Read as no tracker; its keys are accepted and ignored.
    Git {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remote: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shared: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        personal: bool,
    },
    /// The ID of the repository's Linear Team.
    Linear {
        #[serde(
            default,
            deserialize_with = "loopflow_model::id::deserialize_uuid_option"
        )]
        team: Option<String>,
    },
    /// The Asana team's gid or URL. Tasks live in the team project named
    /// after the repository; Wave Projects are Asana projects in the team.
    Asana { team: String },
}

impl From<RawTrackerConfig> for TrackerConfig {
    fn from(raw: RawTrackerConfig) -> Self {
        match raw {
            RawTrackerConfig::Git { .. } => Self::ReleasedGit,
            RawTrackerConfig::Linear { team } => Self::Linear { team },
            RawTrackerConfig::Asana { team } => Self::Asana { team },
        }
    }
}

impl From<TrackerConfig> for RawTrackerConfig {
    fn from(config: TrackerConfig) -> Self {
        match config {
            TrackerConfig::ReleasedGit => Self::Git {
                remote: None,
                shared: None,
                personal: false,
            },
            TrackerConfig::Linear { team } => Self::Linear { team },
            TrackerConfig::Asana { team } => Self::Asana { team },
        }
    }
}

impl Config {
    /// Resolve each occurrence with its worker settings before launching any harness.
    pub fn require_agents(&self, skills: &[&crate::graph::Skill]) -> Result<(), LoadError> {
        for skill in skills {
            settings::resolve(self, Some(skill))?
                .config
                .resolve_agents()?;
        }
        Ok(())
    }

    /// Linear or Asana; `None` when the plan is in Loopflow's store.
    pub fn planning_transport(&self) -> Option<TrackerConfig> {
        self.planning
            .clone()
            .filter(|tracker| *tracker != TrackerConfig::ReleasedGit)
    }
}

pub use catalog::{Config, ContextConfig, ForwardConfig};

#[derive(schemars::JsonSchema, Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AutomationConfig {
    pub retries: u32,
}

impl Default for AutomationConfig {
    fn default() -> Self {
        Self { retries: 1 }
    }
}

#[derive(schemars::JsonSchema, Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogConfig {
    #[serde(default)]
    pub linear_requests: bool,
}

impl Config {
    /// Select the first authored agent or, absent preferences, the sole installed harness.
    ///
    /// # Errors
    /// Returns `AgentSelection` when no preference resolves and installation is ambiguous or absent.
    pub fn agent(&self) -> Result<&str, LoadError> {
        select_agent(
            self.agent
                .as_deref()
                .or(self.default_agent.as_deref())
                .or_else(|| self.agents.first().map(String::as_str)),
        )
    }

    /// What Loopflow tries, in order: an `agent` choice alone, else
    /// `default_agent` followed by the rest of `agents`. A `default_agent`
    /// the list lacks is added in front for this context only. Entries are
    /// `harness[:model]` as written; a bare harness is its own entry.
    pub(crate) fn agent_entries(&self) -> Vec<String> {
        if let Some(agent) = &self.agent {
            return vec![agent.clone()];
        }
        self.default_agent
            .iter()
            .chain(
                self.agents
                    .iter()
                    .filter(|entry| Some(*entry) != self.default_agent.as_ref()),
            )
            .cloned()
            .collect()
    }

    /// Inspect the launch order without treating an unselected harness as invalid config.
    pub fn agent_order(&self) -> Result<Option<AgentOrder>, LoadError> {
        let (first, rest) = match self.resolve_agents() {
            Ok(agents) => agents,
            Err(LoadError::AgentSelection) => return Ok(None),
            Err(error) => return Err(error),
        };
        Ok(Some(AgentOrder {
            order: std::iter::once(first)
                .chain(rest)
                .map(|agent| agent.to_string())
                .collect(),
            pinned: self.agent.is_some(),
        }))
    }

    /// Resolve launch choices before provider effects, including configured models.
    pub fn resolve_agents(&self) -> Result<(Agent, Vec<Agent>), LoadError> {
        let mut entries = self.agent_entries();
        if entries.is_empty() {
            entries.push(self.agent()?.to_owned());
        }
        let implicit_ladder = self.agent.is_none() && self.agents.is_empty();
        let mut order: Vec<Agent> = Vec::new();
        for entry in entries {
            let mut start = Agent::parse(&entry)?;
            let harness = start.harness;
            let bare = start.model.is_none();
            let ladder = if bare || implicit_ladder {
                harness.harness().model_rungs()
            } else {
                &[]
            };
            // Bare Claude continues below the last Claude choice, even across providers.
            if bare && !ladder.is_empty() {
                start = match order.iter().rev().find(|a| a.harness == harness) {
                    Some(previous) => previous.clone(),
                    None => start.with_configured_model(self),
                };
            }
            let lower = match start.model.as_deref() {
                None => 1,
                Some(model) => ladder
                    .iter()
                    .position(|&name| name == model)
                    .map_or(ladder.len(), |index| index + 1),
            };
            let fallbacks = ladder.iter().skip(lower).map(|&model| Agent {
                harness,
                model: Some(model.to_owned()),
            });
            for choice in std::iter::once(start).chain(fallbacks) {
                if !order.contains(&choice) {
                    order.push(choice);
                }
            }
        }
        Ok((order.remove(0), order))
    }
}

/// The entries of a comma-separated agent list, such as `claude,codex`.
pub(crate) fn agent_list(value: &str) -> impl Iterator<Item = &str> {
    value
        .split(',')
        .map(str::trim)
        .filter(|agent| !agent.is_empty())
}

/// A selected harness and its provider model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agent {
    pub harness: HarnessKind,
    pub model: Option<String>,
}

impl Agent {
    pub fn parse(value: &str) -> Result<Self, LoadError> {
        let (name, model) = parse_agent(value);
        let harness =
            HarnessKind::parse(&name).ok_or_else(|| LoadError::InvalidAgent(value.to_owned()))?;
        Ok(Self { harness, model })
    }

    pub fn with_configured_model(mut self, config: &Config) -> Self {
        if self.harness == HarnessKind::Claude && self.model.is_none() {
            self.model = config.claude.model.clone();
        }
        self
    }
}

impl std::fmt::Display for Agent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.harness.as_str())?;
        if let Some(model) = &self.model {
            write!(f, ":{model}")?;
        }
        Ok(())
    }
}

/// Parse agent string like 'claude:opus' into (harness, model). An empty
/// model (`claude:`) leaves the choice to the provider.
pub fn parse_agent(agent: &str) -> (String, Option<String>) {
    match agent.split_once(':') {
        Some((harness, model)) => (
            harness.to_string(),
            Some(model.trim())
                .filter(|model| !model.is_empty())
                .map(str::to_string),
        ),
        None => (agent.to_string(), None),
    }
}

struct PersonalFile {
    value: serde_yaml_ng::Value,
    skipped_tracker: bool,
}

/// Load YAML file, returning None if not present or empty.
fn load_yaml_file(path: &Path) -> Result<Option<PersonalFile>, LoadError> {
    let content = match crate::observe::read_to_string(path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if content.trim().is_empty() {
        return Ok(None);
    }
    let (mapping, skipped_tracker) = reader::parse_preferences(&content, path);
    let mut value = serde_yaml_ng::Value::Mapping(mapping);
    normalize_preferences(&mut value);
    Ok(Some(PersonalFile {
        value,
        skipped_tracker,
    }))
}

/// Repository YAML is authored in Git. Report malformed syntax and duplicate
/// keys at their source instead of recovering a partial document.
fn load_repository_yaml(path: &Path) -> Result<Option<serde_yaml_ng::Value>, LoadError> {
    let text = files::read_text(path).map_err(|error| LoadError::Io(error.to_string()))?;
    if text.trim().is_empty() {
        return Ok(None);
    }
    let mut value = files::parse_document(&text, path)
        .map_err(|error| LoadError::InvalidSetting(format!("{}: {error}", path.display())))?;
    normalize_preferences(&mut value);
    Ok(Some(value))
}

/// Fold scope and target aliases before expanding their legacy context fields.
pub(crate) fn normalize_preferences(value: &mut serde_yaml_ng::Value) {
    keys::fold(value);
    normalize_context(value);
}

/// Temporary reader for preferences shared with the released flat format.
/// Task 807ef7 removes this after installed readers migrate.
pub(crate) fn normalize_context(value: &mut serde_yaml_ng::Value) {
    use serde_yaml_ng::{Mapping, Value};
    let Some(map) = value.as_mapping_mut() else {
        return;
    };
    let mut context = match map.remove("context") {
        Some(Value::Mapping(context)) => context,
        Some(Value::Sequence(paths)) => {
            let mut docs = map
                .remove("docs")
                .unwrap_or_else(|| Value::Sequence(vec![]));
            if let Some(docs) = docs.as_sequence_mut() {
                docs.extend(paths);
            }
            Mapping::from_iter([("docs".into(), docs)])
        }
        Some(other) => {
            map.insert("context".into(), other);
            return;
        }
        None => Mapping::new(),
    };
    for &(old, new) in keys::CONTEXT_ALIASES {
        if let Some(value) = map.remove(old) {
            context.entry(new.into()).or_insert(value);
        }
    }
    // Released lf wrote scratch size targets here; they selected nothing and
    // are gone. A file that still sets them loads without them.
    if let Some(budgets) = context.get_mut("budgets").and_then(Value::as_mapping_mut) {
        for retired in ["scratch_tokens", "scratch_bytes"] {
            budgets.remove(retired);
        }
    }
    if !context.is_empty() {
        map.insert("context".into(), context.into());
    }
    for name in ["skills", "waves", "repos"] {
        if let Some(targets) = map.get_mut(name).and_then(Value::as_mapping_mut) {
            for value in targets.values_mut() {
                normalize_context(value);
            }
        }
    }
    if let Some(graphs) = map.get_mut("graphs").and_then(Value::as_mapping_mut) {
        for graph in graphs.values_mut() {
            if let Some(steps) = graph.get_mut("steps").and_then(Value::as_mapping_mut) {
                for value in steps.values_mut() {
                    normalize_context(value);
                }
            }
        }
    }
}

/// Load config, merging global (~/.lf/config.yaml) with repo (.lf/config.yaml).
pub fn load_config(repo_root: Option<&Path>) -> Result<Option<Config>, LoadError> {
    load_wave_config(repo_root, None)
}

/// Current policy for a recorded Session, including its Work's settings.
pub(crate) fn for_session(
    store: &loopflow_storage::sqlite::SqliteStore,
    session: &crate::session::LfSession,
) -> anyhow::Result<Arc<settings::ResolvedSettings>> {
    let wave = session
        .wave_id
        .as_ref()
        .map(|id| store.get_wave(id))
        .transpose()?
        .flatten();
    let work = session
        .task_id
        .as_ref()
        .map(|id| id.as_str())
        .or_else(|| wave.as_ref().map(|wave| wave.slug()));
    Ok(resolved(Some(&session.cwd), work)?)
}

/// Load config for work in a Wave, including each ancestor's settings.
/// With no Wave this is [`load_config`].
pub fn load_wave_config(
    repo_root: Option<&Path>,
    wave: Option<&str>,
) -> Result<Option<Config>, LoadError> {
    Ok(Some(resolved(repo_root, wave)?.config.clone()))
}

/// Settings for work in a checkout and Wave. Served readings share one value
/// until a file it came from changes; a bare command resolves for itself.
pub fn resolved(
    repo_root: Option<&Path>,
    wave: Option<&str>,
) -> Result<Arc<settings::ResolvedSettings>, LoadError> {
    resolved_with(repo_root, repo_root, wave, &settings::outside()?)
}

/// [`resolved`] for a Task: checked-in files come from its checkout, your own
/// file from its repository, which is there before the checkout and after it.
pub fn resolved_for_task(
    checkout: &Path,
    repository: &Path,
    wave: Option<&str>,
) -> Result<Arc<settings::ResolvedSettings>, LoadError> {
    resolved_with(
        Some(checkout),
        Some(repository),
        wave,
        &settings::outside()?,
    )
}

/// [`resolved`] inside a computation whose key already holds `outside`.
/// `repository` is the checkout your settings file is found from.
pub(crate) fn resolved_with(
    repo_root: Option<&Path>,
    repository: Option<&Path>,
    wave: Option<&str>,
    outside: &settings::Outside,
) -> Result<Arc<settings::ResolvedSettings>, LoadError> {
    let key = crate::observe::Derived::Settings {
        checkout: repo_root.map(Path::to_owned),
        repository: repository.map(Path::to_owned),
        wave: wave.map(str::to_owned),
        outside: outside.clone(),
    };
    outside.shared(key, || {
        let layers = FileLayers::for_checkout(repo_root, repository, wave, outside)?;
        layers.resolve(None, outside).map(Arc::new)
    })
}

fn selected_wave(
    repo_root: Option<&Path>,
    wave: Option<&str>,
) -> Result<Option<String>, LoadError> {
    match (repo_root, wave) {
        (Some(repo), Some(wave)) => files::wave_name(repo, wave)
            .map(Some)
            .map_err(|error| LoadError::InvalidGraph(error.to_string())),
        (_, wave) => Ok(wave.map(str::to_owned)),
    }
}

/// The repository's tracker, resolved once per bounded planning hook.
pub fn load_planning_transport(repo_root: &Path) -> Result<Option<TrackerConfig>, LoadError> {
    let settings = resolved(Some(repo_root), None)?;
    if settings.invalid_tracker {
        return Err(LoadError::InvalidSetting(
            "invalid repository tracker settings".into(),
        ));
    }
    Ok(settings.config.planning_transport())
}

/// A position's declarations with their authoring provenance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigDeclarations {
    pub source: ConfigSource,
    pub scope: settings::SettingScope,
    pub(crate) position: Position,
    pub(crate) skipped_tracker: bool,
    pub path: PathBuf,
    pub value: serde_yaml_ng::Value,
}

/// Collect authored declarations from an inspection checkout and an already
/// selected Work. The tracked file comes from the checkout, the private file
/// belongs to the canonical repository.
pub(crate) fn context_config_layers(
    checkout: &Path,
    walk: &WorkContextWalk,
    home: &Path,
) -> Result<Vec<ConfigDeclarations>, LoadError> {
    layers_for_work(
        Some(checkout),
        walk.repository_path.as_deref().or(Some(checkout)),
        None,
        home,
        remote::incoming_text().as_deref(),
        walk.settings_lineage(),
    )
    .map(|layers| layers.declarations)
}

pub(crate) struct FileLayers {
    pub(crate) declarations: Vec<ConfigDeclarations>,
    pub(crate) ignored_private_file: Option<files::IgnoredPrivateFile>,
}

impl FileLayers {
    pub(crate) fn for_checkout(
        checkout: Option<&Path>,
        repository: Option<&Path>,
        wave: Option<&str>,
        outside: &settings::Outside,
    ) -> Result<Self, LoadError> {
        file_layers(
            checkout,
            repository,
            wave,
            &outside.home,
            outside.remote.as_deref(),
        )
    }

    pub(crate) fn for_work(
        checkout: Option<&Path>,
        repository: Option<&Path>,
        work: &[WorkSettings],
        outside: &settings::Outside,
    ) -> Result<Self, LoadError> {
        layers_for_work(
            checkout,
            repository,
            None,
            &outside.home,
            outside.remote.as_deref(),
            work.iter(),
        )
    }

    fn resolve(
        self,
        skill: Option<&crate::graph::Skill>,
        outside: &settings::Outside,
    ) -> Result<settings::ResolvedSettings, LoadError> {
        let mut resolved = settings::resolve_with(&self.declarations, skill, outside)?;
        resolved.ignored_private_file = self.ignored_private_file;
        Ok(resolved)
    }
}

/// Committed defaults, Work declarations, and personal files.
fn file_layers(
    repo_root: Option<&Path>,
    repository: Option<&Path>,
    wave: Option<&str>,
    home: &Path,
    remote: Option<&str>,
) -> Result<FileLayers, LoadError> {
    let mut selectors = Vec::new();
    if let Some(wave) = wave {
        selectors.push(wave);
        // A released child can still use private settings keyed to a registered
        // parent. Look up that parent in the same snapshot, only on a miss.
        if let Some(prefixes) = loopflow_storage::work::wave::wave_path_prefixes(wave) {
            selectors.extend(prefixes.rev().skip(1));
        }
    }
    let walk = WorkContextWalk::load(repository.or(repo_root), &selectors, home)?;
    let fallback = if walk.stored.matched_selector == Some(0) {
        None
    } else {
        selected_wave(repo_root, wave)?.map(|path| LegacyWave {
            path,
            registered_depth: walk
                .stored
                .matched_selector
                .map_or(0, |index| selectors[index].split('/').count()),
        })
    };
    layers_for_work(
        repo_root,
        repository,
        fallback,
        home,
        remote,
        walk.settings_lineage(),
    )
}

/// Resolve one known Work using the settings already read for the planning pane.
pub fn resolved_with_work_settings(
    checkout: Option<&Path>,
    repository: Option<&Path>,
    work: &[WorkSettings],
    skill: Option<&crate::graph::Skill>,
) -> Result<settings::ResolvedSettings, LoadError> {
    let outside = settings::outside()?;
    FileLayers::for_work(checkout, repository, work, &outside)?.resolve(skill, &outside)
}

struct LegacyWave {
    path: String,
    registered_depth: usize,
}

fn layers_for_work<'a>(
    repo_root: Option<&Path>,
    repository: Option<&Path>,
    fallback: Option<LegacyWave>,
    home: &Path,
    remote: Option<&str>,
    work: impl Iterator<Item = &'a WorkSettings>,
) -> Result<FileLayers, LoadError> {
    use serde_yaml_ng::Value;
    use settings::SettingScope;

    let mut layers = Vec::new();
    let work = work.collect::<Vec<_>>();
    let repo_index = work.iter().position(|item| item.is_repository());
    let repo_id = repo_index.and_then(|index| work[index].repository_id.clone());
    let repo_work = repo_index.map_or(&[][..], |index| &work[index..]);
    let named: Vec<_> = repo_work
        .iter()
        .copied()
        .skip(1)
        .filter(|item| item.short_name.is_some())
        .collect();
    let names = named
        .iter()
        .filter_map(|item| item.short_name.as_deref())
        .collect::<Vec<_>>()
        .join("/");
    let wave = fallback
        .as_ref()
        .map(|legacy| legacy.path.as_str())
        .or_else(|| (!names.is_empty()).then_some(names.as_str()));
    if let Some(repo_root) = repo_root {
        let path = repo_root.join(".lf/config.yaml");
        layers.push(ConfigDeclarations {
            skipped_tracker: false,
            source: ConfigSource::Repository,
            scope: SettingScope::Repository,
            position: Position::RepoGit(0, repo_id.clone()),
            value: load_repository_yaml(&path)?.unwrap_or(Value::Null),
            path,
        });
        if let Some(wave) = wave {
            for (depth, name) in wave_paths(wave)?.enumerate() {
                // task_ee98b54cfeb64fe1bff4d6812a9bc41a removes the file fallback.
                if fallback.is_none() && named.get(depth).is_some_and(|item| item.legacy_imported) {
                    continue;
                }
                if let Some((path, value)) =
                    crate::work::wave::config::read_wave_layer(repo_root, name)
                        .map_err(|error| LoadError::InvalidGraph(error.to_string()))?
                {
                    layers.push(ConfigDeclarations {
                        skipped_tracker: false,
                        source: ConfigSource::Repository,
                        scope: SettingScope::Work,
                        position: Position::RepoGit(depth + 1, repo_id.clone()),
                        path,
                        value,
                    });
                }
            }
        }
    }
    // A legacy child uses registered parents only for private file keys.
    let private = if let Some(legacy) = &fallback {
        let stored = &named[named.len().saturating_sub(legacy.registered_depth)..];
        repository.map_or(PrivateWaves::Lineage(&[]), |checkout| {
            PrivateWaves::Legacy(checkout, &legacy.path, stored)
        })
    } else if remote.is_some() {
        PrivateWaves::Lineage(&named)
    } else {
        // Local files can also carry declarations keyed to unnamed Work.
        PrivateWaves::Lineage(repo_work.get(1..).unwrap_or_default())
    };
    let work = match (repo_index, &fallback) {
        (Some(index), Some(_)) => &work[..=index],
        _ => work.as_slice(),
    };
    for (index, item) in work.iter().enumerate() {
        let (scope, position) = match repo_index {
            _ if item.id.as_str() == loopflow_model::id::WorkId::PERSONAL_ROOT_ID => {
                if remote.is_some() {
                    // The forwarded profile carries the origin's Personal Global.
                    continue;
                }
                (SettingScope::Global, Position::PersonalGlobal)
            }
            Some(repo) if index >= repo => (
                if index == repo {
                    SettingScope::Repository
                } else {
                    SettingScope::Work
                },
                Position::Work(index - repo, Some(item.id.clone())),
            ),
            _ => (
                SettingScope::Work,
                Position::OrgArea(index, item.id.clone()),
            ),
        };
        let mut value = serde_yaml_ng::to_value(&item.values)
            .map_err(|error| LoadError::InvalidSetting(error.to_string()))?;
        files::overlay(&mut value, &settings::cleared_preferences(&item.cleared));
        layers.push(ConfigDeclarations {
            skipped_tracker: false,
            source: ConfigSource::Personal,
            scope,
            position,
            path: settings::work_locator(&item.id),
            value,
        });
    }
    let personal = personal_file_layers(
        repository,
        private,
        home,
        remote,
        repo_index.map_or(&[], |index| &work[index..]),
    )?;
    layers.extend(personal.declarations);
    Ok(FileLayers {
        declarations: layers,
        ..personal
    })
}

fn wave_paths(wave: &str) -> Result<impl Iterator<Item = &str>, LoadError> {
    loopflow_storage::work::wave::wave_path_prefixes(wave)
        .ok_or_else(|| LoadError::InvalidGraph(format!("invalid Wave path {wave:?}")))
}

#[derive(Clone, Copy)]
enum PrivateWaves<'a> {
    Lineage(&'a [&'a WorkSettings]),
    Legacy(&'a Path, &'a str, &'a [&'a WorkSettings]),
}

/// A checkout's private file and a forwarded profile use the same repository
/// and Wave positions. Released Waves can still be addressed by name.
fn private_repository_layers(
    path: &Path,
    mut file: PersonalFile,
    repository: Option<&loopflow_model::id::WorkId>,
    selection: PrivateWaves<'_>,
) -> Result<Vec<ConfigDeclarations>, LoadError> {
    use settings::SettingScope;

    let waves = file
        .value
        .as_mapping_mut()
        .and_then(|map| map.remove("waves"));
    let mut layers = vec![ConfigDeclarations {
        skipped_tracker: file.skipped_tracker,
        source: ConfigSource::Personal,
        scope: SettingScope::Repository,
        position: repository.map_or(Position::Work(0, None), |id| {
            Position::LocalWork(0, id.clone())
        }),
        path: path.to_owned(),
        value: file.value,
    }];
    let Some(waves) = waves else {
        return Ok(layers);
    };
    let mut add = |depth, id: &str| {
        if let Some(value) = waves.get(id) {
            layers.push(ConfigDeclarations {
                skipped_tracker: false,
                source: ConfigSource::Personal,
                scope: SettingScope::Work,
                position: id.parse().map_or(Position::Work(depth, None), |id| {
                    Position::LocalWork(depth, id)
                }),
                path: format!("{}#waves.{id}", path.display()).into(),
                value: value.clone(),
            });
        }
    };
    match selection {
        PrivateWaves::Legacy(repo, wave, stored) => {
            for (depth, name) in wave_paths(wave)?.enumerate() {
                if let Some(work) = stored.get(depth) {
                    add(depth + 1, work.id.as_str());
                } else if let Some(id) = files::legacy_wave_key(repo, name)
                    .map_err(|error| LoadError::InvalidGraph(error.to_string()))?
                {
                    add(depth + 1, &id);
                }
            }
        }
        PrivateWaves::Lineage(works) => {
            for (depth, work) in works.iter().enumerate() {
                add(depth + 1, work.id.as_str());
            }
        }
    }
    Ok(layers)
}

fn personal_file_layers(
    repo_root: Option<&Path>,
    selection: PrivateWaves<'_>,
    home: &Path,
    remote: Option<&str>,
    work: &[&WorkSettings],
) -> Result<FileLayers, LoadError> {
    let local = repo_root
        .map(|repo| {
            // A worktree that does not exist yet changes where its private file lives.
            crate::observe::exists(&repo.join(".git"));
            let private = files::private_file(repo)
                .map_err(|error| LoadError::InvalidGraph(error.to_string()))?;
            let file = private.load()?;
            Ok::<_, LoadError>((private, file))
        })
        .transpose()?;
    let ignored_private_file = local
        .as_ref()
        .and_then(|(private, _)| private.ignored.clone());
    // Export happens on writes. Until the checkout can receive the file,
    // the staging rows are fallbacks at that same owner, not a synced layer.
    let mut layers = Vec::new();
    for (depth, item) in work
        .iter()
        .enumerate()
        .filter(|(_, item)| !item.local.is_empty())
    {
        let mut value = serde_yaml_ng::Value::Mapping(Default::default());
        for (key, staged) in &item.local {
            let typed = keys::typed_key(key);
            let parts: Vec<_> = typed.split('.').collect();
            if local
                .as_ref()
                .and_then(|(_, file)| {
                    let work = (!item.is_repository()).then_some(&item.id);
                    let owner = files::local_slot(&file.as_ref()?.value, work)?;
                    parts.iter().try_fold(owner, |node, key| node.get(*key))
                })
                .is_none()
            {
                settings::insert(
                    &mut value,
                    &parts,
                    serde_yaml_ng::to_value(staged)
                        .map_err(|error| LoadError::InvalidSetting(error.to_string()))?,
                );
            }
        }
        layers.push(ConfigDeclarations {
            skipped_tracker: false,
            source: ConfigSource::Personal,
            scope: if depth == 0 {
                settings::SettingScope::Repository
            } else {
                settings::SettingScope::Work
            },
            position: Position::LocalWork(depth, item.id.clone()),
            path: PathBuf::from("local_work_settings").join(item.id.as_str()),
            value,
        });
    }
    let repository = work.first().map(|work| &work.id);
    if let Some(profile) = remote {
        layers.extend(
            remote::layers(
                profile,
                home,
                repo_root.zip(local.as_ref().map(|(private, _)| private)),
                selection,
                repository,
            )
            .map_err(|error| LoadError::InvalidGraph(error.to_string()))?,
        );
        return Ok(FileLayers {
            declarations: layers,
            ignored_private_file,
        });
    }
    let path = home.join("config.yaml");
    if let Some(file) = load_yaml_file(&path)? {
        layers.push(ConfigDeclarations {
            skipped_tracker: file.skipped_tracker,
            source: ConfigSource::Personal,
            scope: settings::SettingScope::Global,
            position: Position::PersonalGlobal,
            path,
            value: file.value,
        });
    }
    if let Some((private, Some(file))) = local {
        layers.extend(private_repository_layers(
            &private.path,
            file,
            repository,
            selection,
        )?);
    }
    Ok(FileLayers {
        declarations: layers,
        ignored_private_file,
    })
}

/// The released name of `graph:`; LOO-637 removes it.
const GRAPH_ALIAS: &str = "workflow";

/// Keys a Wave's `config.yaml` may set: every `Config` key a repository may
/// share with its Waves.
pub fn wave_config_keys() -> BTreeSet<String> {
    catalog::DEFINITIONS
        .iter()
        .filter(|definition| {
            definition.applies(
                ConfigSource::Repository,
                settings::SettingScope::Work,
                false,
            )
        })
        .map(|definition| definition.key.to_owned())
        .chain(["skills".into(), "graphs".into()])
        .collect()
}

/// A standalone launch reads authored settings without Work or file migration.
pub fn resolved_standalone(
    directory: &Path,
    skill: Option<&crate::graph::Skill>,
) -> Result<settings::ResolvedSettings, LoadError> {
    let outside = settings::outside()?;
    let mut layers = global_file_layers(&outside)?;
    let private = files::private_file_without_migration(directory);
    if let Some(file) = private.load()? {
        layers.declarations.extend(private_repository_layers(
            &private.path,
            file,
            None,
            PrivateWaves::Lineage(&[]),
        )?);
    }
    layers.ignored_private_file = private.ignored;
    layers.resolve(skill, &outside)
}

fn global_file_layers(outside: &settings::Outside) -> Result<FileLayers, LoadError> {
    personal_file_layers(
        None,
        PrivateWaves::Lineage(&[]),
        &outside.home,
        outside.remote.as_deref(),
        &[],
    )
}

/// The legacy Desktop global file editor remains usable before planning opens.
pub(crate) fn resolved_global_file() -> Result<Arc<settings::ResolvedSettings>, LoadError> {
    let outside = settings::outside()?;
    global_file_layers(&outside)?
        .resolve(None, &outside)
        .map(Arc::new)
}

/// Repository lookup belongs to the selected Machine, never repository config.
pub fn repository_root() -> Result<Option<PathBuf>, LoadError> {
    Ok(resolved_global_file()?.config.repo_root.clone())
}

pub(crate) fn global_config_path() -> PathBuf {
    crate::store::lf_home_dir().join("config.yaml")
}

/// Load only the repository-owned config, without inheriting user-global values.
///
/// Linear Team bindings use this path; personal transport defaults do not assign
/// a repository to a Team.
pub fn load_repo_config(repo_root: &Path) -> Result<Option<Config>, LoadError> {
    let path = repo_root.join(".lf/config.yaml");
    let Some(mut value) = load_repository_yaml(&path)? else {
        return Ok(None);
    };
    settings::filter_file_preferences(
        &mut value,
        &path,
        ConfigSource::Repository,
        settings::SettingScope::Repository,
    );
    serde_yaml_ng::from_value(value)
        .map(Some)
        .map_err(|error| LoadError::InvalidGraph(format!("Config validation error: {error}")))
}

/// Get config or default if no config files exist.
pub fn load_config_or_default(repo_root: Option<&Path>) -> Config {
    load_config(repo_root).ok().flatten().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    #[test]
    fn config_explain_preserves_local_work_source_after_export() {
        use super::settings::resolve_layers;
        use loopflow_model::contract::{ConfigLayer, ConfigLayerSource, ConfigValue};
        use loopflow_model::durable::RepositoryId;
        use loopflow_model::id::WorkId;

        let home = tempfile::tempdir().unwrap();
        let repo = loopflow_test_support::TestRepo::new();
        let repository = RepositoryId::new();
        let repo_id = WorkId::from(&repository);
        let mut item = super::WorkSettings {
            id: repo_id.clone(),
            repository_id: Some(repository),
            short_name: None,
            values: Default::default(),
            cleared: Vec::new(),
            local: [("chrome".to_owned(), serde_json::json!(false))].into(),
            legacy_imported: false,
        };
        let read = |work: &super::WorkSettings| {
            let layers = super::personal_file_layers(
                Some(repo.path()),
                super::PrivateWaves::Lineage(&[]),
                home.path(),
                None,
                &[work],
            )
            .unwrap();
            resolve_layers(&layers.declarations, None)
                .unwrap()
                .explain("chrome", None)
                .unwrap()
        };
        let source = ConfigLayerSource::LocalWorkSetting { work_id: repo_id };
        let declared = ConfigLayer {
            source,
            value: ConfigValue::Set {
                value: serde_json::json!(false),
            },
        };
        let staged = read(&item);
        assert_eq!(staged.value, Some(serde_json::json!(false)));
        assert!(staged.layers.contains(&declared));

        repo.create_file(super::files::PRIVATE_FILE, "chrome: false\n");
        item.local.clear();
        assert_eq!(read(&item), staged);
    }

    #[test]
    fn nested_wave_settings_inherit_and_use_depth_across_keys() {
        use super::settings::{resolve_layers, SettingScope};
        use loopflow_model::id::WaveId;

        let repo = loopflow_test_support::TestRepo::new();
        let path = repo.path();
        let home = tempfile::tempdir().unwrap();
        let parent = WaveId::new();
        let child = WaveId::new();
        repo.create_file(
            ".lf/wave/platform/config.yaml",
            &format!("id: {parent}\ngraph: review\nyolo: true\n"),
        );
        repo.create_file(
            ".lf/wave/platform/sync/config.yaml",
            &format!("id: {child}\nyolo: false\n"),
        );
        repo.create_file(".lf/wave/platform/sync/retry/config.yaml", "");
        repo.create_file(".lf/wave/platform/other/config.yaml", "agent: agy\n");
        let preferences = super::files::private_file(path).unwrap().path;
        std::fs::write(
            preferences,
            format!(
                "waves:\n  {parent}:\n    agents: [claude, codex]\n    machine: {{capacity: on-demand}}\n  {child}:\n    default_agent: codex\n    machine: {{tasks: mini}}\n"
            ),
        )
        .unwrap();

        let name = "platform/sync/retry";
        let layers =
            super::file_layers(Some(path), Some(path), Some(name), home.path(), None).unwrap();
        let resolved = resolve_layers(&layers.declarations, None).unwrap();
        assert_eq!(resolved.config.machine.tasks.as_deref(), Some("mini"));
        assert_eq!(resolved.config.machine.capacity, None);
        assert_eq!(resolved.config.agent_entries()[0].as_str(), "codex");
        let source = resolved.settings["agent"].selected().unwrap();
        assert_eq!(source.scope, SettingScope::Work);
        assert!(source.locator.ends_with(&format!("#waves.{child}")));
        assert_eq!(resolved.config.graph.as_deref(), Some("review"));
        assert_eq!(resolved.settings["yolo"].value.as_bool(), Some(false));
        assert_eq!(
            crate::work::wave::config::wave_graph(path, name)
                .unwrap()
                .as_deref(),
            Some("review")
        );
        assert!(!home.path().join("loopflow.db").exists());
    }

    #[test]
    fn an_unregistered_legacy_child_uses_registered_private_wave_keys() {
        use loopflow_model::plan::PlanField;
        use serde_json::json;

        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let repo = loopflow_test_support::TestRepo::new();
        let checkout = repo.path().canonicalize().unwrap();
        let channel = checkout.to_str().unwrap();
        let home = tempfile::tempdir().unwrap();
        let store =
            crate::store::opening::open_ephemeral(&home.path().join("loopflow.db")).unwrap();
        let repository = crate::repository::location::ensure_repository(&store, channel).unwrap();
        let root = (&repository).into();
        let area = crate::ops::work::create(
            &store,
            &[
                PlanField::Parent(Some(root)),
                PlanField::ShortName(Some("platform".into())),
            ],
        )
        .unwrap()
        .id;
        store
            .edit_work_settings(&area, None, |values| {
                values.insert("yolo".into(), json!(false));
                Ok(())
            })
            .unwrap();
        let private = format!("waves:\n  {area}: {{chrome: true}}\n");
        repo.create_file(".lf/config.local.yaml", &private);
        repo.create_file(".lf/wave/platform/sync/config.yaml", "graph: review\n");

        let resolve = |selector| {
            let layers = super::file_layers(
                Some(&checkout),
                Some(&checkout),
                Some(selector),
                home.path(),
                None,
            )
            .unwrap();
            settings::resolve_layers(&layers.declarations, None).unwrap()
        };
        let legacy = resolve("platform/sync");
        assert_eq!(legacy.config.graph.as_deref(), Some("review"));
        assert_eq!(legacy.config.chrome, Some(true));
        assert!(legacy.config.yolo);
        assert!(!resolve("platform").config.yolo);
        assert!(store.work_at(channel, "platform/sync").unwrap().is_none());
        assert_eq!(
            std::fs::read_to_string(checkout.join(".lf/config.local.yaml")).unwrap(),
            private
        );
    }

    #[test]
    fn private_wave_reads_skip_malformed_entries_but_validate_authored_identity() {
        let repo = tempfile::tempdir().unwrap();
        let path = repo.path().join(".lf/config.local.yaml");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let read = |wave| {
            let document = super::PersonalFile {
                value: serde_yaml_ng::from_str("waves: {}\n").unwrap(),
                skipped_tracker: false,
            };
            super::private_repository_layers(
                &path,
                document,
                None,
                super::PrivateWaves::Legacy(repo.path(), wave, &[]),
            )
        };
        assert_eq!(read("missing").unwrap().len(), 1);
        let wave = repo.path().join(".lf/wave/broken");
        std::fs::create_dir_all(&wave).unwrap();
        std::fs::write(wave.join("config.yaml"), "id: [invalid\n").unwrap();
        assert_eq!(read("broken").unwrap().len(), 1);
        std::fs::write(wave.join("config.yaml"), "id: invalid\n").unwrap();
        assert!(read("broken").is_err());
    }

    #[test]
    fn resume_stays_native_until_the_provider_changes() {
        use super::Resume;
        assert_eq!(
            super::resume_choice("claude", Some("haiku"), None),
            Resume::Native(Some("haiku".into()))
        );
        assert_eq!(
            super::resume_choice("claude", Some("haiku"), Some("claude:opus")),
            Resume::Native(Some("opus".into()))
        );
        assert_eq!(
            super::resume_choice("codex", None, Some("claude:opus")),
            Resume::Import {
                agent: "claude:opus".into()
            }
        );
    }

    use super::*;

    #[test]
    fn default_agent_is_the_one_installed() {
        assert_eq!(
            installed_agent(|agent| agent == HarnessKind::Claude),
            Some("claude")
        );
        assert_eq!(installed_agent(|_| true), None);
        assert_eq!(installed_agent(|_| false), None);
    }

    #[test]
    fn launch_agents_resolve_skill_and_occurrence_settings() {
        let repo = tempfile::tempdir().unwrap();
        let graph = crate::task_graph::CapturedGraph::compile_inline(
            "- step: {name: implement, agent: codex}\n",
            repo.path(),
        )
        .unwrap();
        let skills = crate::task_graph::reachable_skills(&graph.steps, &Default::default());
        let mut skill = crate::graph::Skill::named("review");
        skill.agent = Some("claude".into());
        Config::default()
            .require_agents(&[&skill, skills[0]])
            .unwrap();
        skill.agent = Some("unknown:model".into());
        let error = Config::default()
            .require_agents(&[skills[0], &skill])
            .unwrap_err();
        assert_eq!(
            crate::engine::Error::preflight(error).code,
            crate::engine::ErrorCode::Invalid
        );
    }

    #[test]
    fn resolved_choices_keep_configured_models_and_fallback_order() {
        let fable = "claude:fable";
        for (pin, preferred, agents, model, expected) in [
            (
                None,
                Some(fable),
                "",
                None,
                "claude:fable claude:opus claude:sonnet claude:haiku",
            ),
            (
                None,
                Some("claude:opus"),
                "",
                None,
                "claude:opus claude:sonnet claude:haiku",
            ),
            (None, Some("claude:custom"), "", None, "claude:custom"),
            (
                None,
                Some(fable),
                "claude:fable agy:m codex:m",
                None,
                "claude:fable agy:m codex:m",
            ),
            (
                None,
                Some(fable),
                "claude:fable claude:opus codex",
                None,
                "claude:fable claude:opus codex",
            ),
            (None, None, "claude:opus", None, "claude:opus"),
            (
                None,
                None,
                "claude codex",
                None,
                "claude claude:opus claude:sonnet claude:haiku codex",
            ),
            (
                None,
                Some(fable),
                "claude codex",
                None,
                "claude:fable claude:opus claude:sonnet claude:haiku codex",
            ),
            (
                None,
                Some(fable),
                "codex claude",
                None,
                "claude:fable codex claude:opus claude:sonnet claude:haiku",
            ),
            (
                Some(fable),
                Some("codex"),
                "claude codex",
                None,
                "claude:fable",
            ),
            (
                Some("claude"),
                None,
                "",
                None,
                "claude claude:opus claude:sonnet claude:haiku",
            ),
            (
                Some("claude"),
                None,
                "",
                Some("sonnet"),
                "claude:sonnet claude:haiku",
            ),
            (
                None,
                None,
                "codex claude pi:x",
                Some("sonnet"),
                "codex claude:sonnet claude:haiku pi:x",
            ),
        ] {
            let mut config = Config {
                agent: pin.map(str::to_owned),
                default_agent: preferred.map(str::to_owned),
                agents: agents.split_whitespace().map(str::to_owned).collect(),
                ..Config::default()
            };
            config.claude.model = model.map(str::to_owned);
            let actual = config.agent_order().unwrap().unwrap();
            assert_eq!(actual.order.join(" "), expected);
            assert_eq!(actual.pinned, pin.is_some());
        }
        let config = Config {
            agent: Some("unknown:model".into()),
            ..Config::default()
        };
        assert!(matches!(
            config.agent_order(),
            Err(LoadError::InvalidAgent(_))
        ));
    }

    // ==========================================================================
    // parse_agent tests
    // ==========================================================================

    #[test]
    fn parse_agent_with_model() {
        let (harness, model) = parse_agent("claude:opus");
        assert_eq!(harness, "claude");
        assert_eq!(model, Some("opus".to_string()));
    }

    #[test]
    fn parse_agent_with_complex_model() {
        let (harness, model) = parse_agent("opencode:moonshotai/kimi-k2");
        assert_eq!(harness, "opencode");
        assert_eq!(model, Some("moonshotai/kimi-k2".to_string()));
    }

    #[test]
    fn bare_harnesses_defer_model_selection_to_the_provider() {
        for harness in HarnessKind::ALL.map(HarnessKind::as_str) {
            assert_eq!(parse_agent(harness), (harness.to_string(), None));
        }
    }

    #[test]
    fn an_empty_model_defers_to_the_provider() {
        assert_eq!(parse_agent("claude:"), ("claude".to_string(), None));
        assert_eq!(Agent::parse("codex: ").unwrap().to_string(), "codex");
    }

    #[test]
    fn parse_agent_opencode_with_model() {
        let (harness, model) = parse_agent("opencode:anthropic/claude-sonnet");
        assert_eq!(harness, "opencode");
        assert_eq!(model, Some("anthropic/claude-sonnet".to_string()));
    }

    #[test]
    fn parse_agent_unknown_harness() {
        let (harness, model) = parse_agent("unknown");
        assert_eq!(harness, "unknown");
        assert_eq!(model, None);
    }

    #[test]
    fn parse_agent_unknown_with_model() {
        let (harness, model) = parse_agent("custom:model-v2");
        assert_eq!(harness, "custom");
        assert_eq!(model, Some("model-v2".to_string()));
    }

    #[test]
    fn repo_config_reads_the_released_linear_team() {
        let team = "3871bed0-8c95-4077-ab72-728327d615b3";
        let temp = tempfile::tempdir().expect("create temp dir");
        std::fs::create_dir_all(temp.path().join(".lf")).expect("create .lf dir");
        std::fs::write(
            temp.path().join(".lf/config.yaml"),
            format!("planning:\n  provider: linear\nlinear:\n  team: {team}\n"),
        )
        .expect("write config");
        let config = load_repo_config(temp.path()).unwrap().unwrap();
        assert_eq!(
            config.planning_transport(),
            Some(TrackerConfig::Linear {
                team: Some(team.to_string())
            })
        );
    }

    #[test]
    fn config_parses_planning_team() {
        let yaml = "planning:\n  provider: asana\n  team: \"9876543210\"\n";
        let config: Config = serde_yaml_ng::from_str(yaml).expect("parse config");
        assert_eq!(
            config.planning_transport(),
            Some(TrackerConfig::Asana {
                team: "9876543210".to_string(),
            })
        );
    }

    // ==========================================================================
    // Default config tests
    // ==========================================================================

    #[test]
    fn default_config_values() {
        let config = Config::default();
        assert!(config.agent.is_none());
        assert_eq!(config.agent().unwrap(), "codex");
        assert!(config.supported_harnesses.is_empty());
        assert!(config.yolo);
        assert!(config.context.docs.is_empty());
        assert!(!config.context.diff_files);
        assert!(!config.context.diff);
        assert_eq!(config.chrome, Some(true));
        assert!(!config.pr);
        assert_eq!(config.land, crate::config::catalog::LandMethod::Gh);
        assert!(config.context.exclude.is_empty());
    }

    #[test]
    fn default_session_config() {
        let session = SessionConfig::default();
        assert!(session.terminal.is_none());
    }

    // ==========================================================================
    // YAML parsing tests
    // ==========================================================================

    #[test]
    fn config_from_yaml_basic() {
        let yaml = r#"
agent: codex:o3
yolo: true
chrome: true
"#;
        let config: Config = serde_yaml_ng::from_str(yaml).expect("parse config");
        assert_eq!(config.agent.as_deref(), Some("codex:o3"));
        assert_eq!(config.agent().unwrap(), "codex:o3");
        assert!(config.yolo);
        assert_eq!(config.chrome, Some(true));
    }

    #[test]
    fn default_agent_leads_the_agents_order_and_a_choice_pins_one() {
        let order = |yaml: &str| {
            let config: Config = serde_yaml_ng::from_str(yaml).expect("parse config");
            (config.agent().unwrap().to_owned(), config.agent_entries())
        };
        assert_eq!(
            order("agents: [claude:opus, codex, claude:fable]"),
            (
                "claude:opus".into(),
                vec!["claude:opus".into(), "codex".into(), "claude:fable".into()]
            )
        );
        // An entry the list has moves up; one it lacks is added in front.
        assert_eq!(
            order("agents: [claude:opus, codex, claude:fable]\ndefault_agent: claude:fable").1,
            ["claude:fable", "claude:opus", "codex"]
        );
        assert_eq!(
            order("agents: [claude, codex]\ndefault_agent: codex:sol").1,
            ["codex:sol", "claude", "codex"]
        );
        assert_eq!(order("default_agent: claude").1, ["claude"]);
        let pinned: Config =
            serde_yaml_ng::from_str("agents: [claude, codex]\ndefault_agent: codex\nagent: pi")
                .unwrap();
        assert_eq!(pinned.agent_entries(), ["pi"]);
    }

    #[test]
    fn config_from_yaml_supported_harnesses() {
        let yaml = r#"
supported_harnesses:
  - claude
  - codex
"#;
        let config: Config = serde_yaml_ng::from_str(yaml).expect("parse config");
        assert_eq!(config.supported_harnesses, vec!["claude", "codex"]);
    }

    #[test]
    fn config_from_yaml_context_as_list() {
        let yaml = r#"
context:
  docs:
    - src/
    - tests/
"#;
        let config: Config = serde_yaml_ng::from_str(yaml).expect("parse config");
        assert_eq!(config.context.docs, vec!["src/", "tests/"]);
    }

    #[test]
    fn config_from_yaml_docs_as_list() {
        let yaml = r#"
context:
  docs:
    - README.md
    - docs/
"#;
        let config: Config = serde_yaml_ng::from_str(yaml).expect("parse config");
        assert_eq!(config.context.docs, vec!["README.md", "docs/"]);
    }

    #[test]
    fn config_from_yaml_exclude_as_list() {
        let yaml = r#"
context:
  exclude:
    - "*.log"
    - build/
    - node_modules/
"#;
        let config: Config = serde_yaml_ng::from_str(yaml).expect("parse config");
        assert_eq!(
            config.context.exclude,
            vec!["*.log", "build/", "node_modules/"]
        );
    }

    #[test]
    fn config_from_yaml_session_terminal() {
        let yaml = r#"
session:
  terminal: Ghostty
"#;
        let config: Config = serde_yaml_ng::from_str(yaml).expect("parse config");
        assert_eq!(config.session.terminal.as_deref(), Some("Ghostty"));
    }

    #[test]
    fn obsolete_detached_limit_is_readable_but_not_written() {
        for value in ["2m", "off"] {
            let config: super::SessionConfig = serde_yaml_ng::from_str(&format!(
                "terminal: Ghostty\nend_detached_after: {value}\n"
            ))
            .unwrap();
            assert_eq!(config.terminal.as_deref(), Some("Ghostty"));
            assert!(!serde_yaml_ng::to_string(&config)
                .unwrap()
                .contains("end_detached_after"));
        }
    }

    #[test]
    fn config_from_yaml_summaries() {
        let yaml = r#"
summaries:
  - path: src/
    tokens: 5000
    agent: claude
  - path: tests/
"#;
        let config: Config = serde_yaml_ng::from_str(yaml).expect("parse config");
        assert_eq!(config.summaries.len(), 2);
        assert_eq!(config.summaries[0].path, "src/");
        assert_eq!(config.summaries[0].tokens, Some(5000));
        assert_eq!(config.summaries[0].agent.as_deref(), Some("claude"));
        assert_eq!(config.summaries[1].path, "tests/");
        assert_eq!(config.summaries[1].agent, None);
    }

    // ==========================================================================
    // Invalid YAML tests
    // ==========================================================================

    #[test]
    fn config_from_yaml_invalid_type() {
        let yaml = "summary_tokens: not_a_number\n";
        let result: Result<Config, _> = serde_yaml_ng::from_str(yaml);
        assert!(result.is_err());
    }

    #[test]
    fn config_from_yaml_invalid_syntax() {
        let yaml = "foo: [invalid\n";
        let result: Result<Config, _> = serde_yaml_ng::from_str(yaml);
        assert!(result.is_err());
    }

    // ==========================================================================
    // Config merge tests
    // ==========================================================================

    #[test]
    fn skill_settings_merge_per_skill_and_a_wave_layer_ignores_repository_keys() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let home = tempfile::tempdir().unwrap();
        let _home =
            crate::config::environment::EnvVarGuard::set("LF_HOME", home.path().to_str().unwrap());
        let repo = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(repo.path().join(".lf/wave/infra")).unwrap();
        std::fs::write(
            repo.path().join(".lf/config.yaml"),
            "agent: codex\nskills:\n  implement: {agent: codex:o3}\n  design: {agent: claude}\n",
        )
        .unwrap();
        let wave = repo.path().join(".lf/wave/infra/config.yaml");
        std::fs::write(&wave, "skills:\n  implement: {agent: claude:opus}\n").unwrap();
        let config = load_wave_config(Some(repo.path()), Some("infra"))
            .unwrap()
            .unwrap();
        assert_eq!(config.agent.as_deref(), Some("codex"));
        assert_eq!(
            super::settings::resolve(&config, Some(&crate::graph::Skill::named("implement")))
                .unwrap()
                .config
                .agent()
                .unwrap(),
            "claude:opus"
        );
        assert_eq!(
            super::settings::resolve(&config, Some(&crate::graph::Skill::named("design")))
                .unwrap()
                .config
                .agent()
                .unwrap(),
            "claude"
        );
        std::fs::write(&wave, "workflow: review\n").unwrap();
        assert_eq!(
            load_wave_config(Some(repo.path()), Some("infra"))
                .unwrap()
                .unwrap()
                .graph
                .as_deref(),
            Some("review")
        );
        std::fs::write(&wave, "planning: {provider: git}\n").unwrap();
        assert!(load_wave_config(Some(repo.path()), Some("infra")).is_ok());
        std::fs::write(&wave, "agnet: claude\n").unwrap();
        assert_eq!(
            load_wave_config(Some(repo.path()), Some("infra"))
                .unwrap()
                .unwrap()
                .agent()
                .unwrap(),
            "codex"
        );
        assert!(load_config(Some(repo.path())).is_ok());
        let repo_config = repo.path().join(".lf/config.yaml");
        std::fs::write(&repo_config, "session: {terminal: ghostty}\n").unwrap();
        assert!(load_config(Some(repo.path()))
            .unwrap()
            .unwrap()
            .session
            .terminal
            .is_none());
    }

    #[test]
    fn load_yaml_file_empty_returns_none() {
        let temp = tempfile::tempdir().expect("create temp dir");
        let config_path = temp.path().join("config.yaml");
        std::fs::write(&config_path, "").expect("write empty config");

        let result = load_yaml_file(&config_path);
        assert!(result.is_ok());
        assert!(result.unwrap().is_none());
    }

    #[test]
    fn load_yaml_file_whitespace_only_returns_none() {
        let temp = tempfile::tempdir().expect("create temp dir");
        let config_path = temp.path().join("config.yaml");
        std::fs::write(&config_path, "   \n\n  ").expect("write whitespace");

        let result = load_yaml_file(&config_path);
        assert!(result.is_ok());
        assert!(result.unwrap().is_none());
    }

    #[test]
    fn load_yaml_file_missing_returns_none() {
        let temp = tempfile::tempdir().expect("create temp dir");
        let config_path = temp.path().join("nonexistent.yaml");

        let result = load_yaml_file(&config_path);
        assert!(result.is_ok());
        assert!(result.unwrap().is_none());
    }

    #[test]
    fn load_yaml_file_valid_content() {
        let temp = tempfile::tempdir().expect("create temp dir");
        let config_path = temp.path().join("config.yaml");
        std::fs::write(&config_path, "agent: codex\n").expect("write config");

        let result = load_yaml_file(&config_path);
        assert!(result.is_ok());
        let value = result.unwrap().expect("should have value");
        assert!(value.value.is_mapping());
    }

    #[test]
    fn load_config_basic() {
        let _home = crate::journal::TestLedgerGuard::new();
        let temp = tempfile::tempdir().expect("create temp dir");
        let config_dir = temp.path().join(".lf");
        std::fs::create_dir_all(&config_dir).expect("create .lf dir");
        std::fs::write(config_dir.join("config.yaml"), "agent: codex\nyolo: true\n")
            .expect("write config");

        let result = load_config(Some(temp.path()));
        assert!(result.is_ok());
        let config = result.unwrap().expect("config should exist");
        assert_eq!(config.agent.as_deref(), Some("codex"));
        assert!(config.yolo);
    }

    #[test]
    fn load_config_or_default_exists() {
        let _home = crate::journal::TestLedgerGuard::new();
        let temp = tempfile::tempdir().expect("create temp dir");
        let config_dir = temp.path().join(".lf");
        std::fs::create_dir_all(&config_dir).expect("create .lf dir");
        std::fs::write(config_dir.join("config.yaml"), "agent: codex\n").expect("write config");

        let config = load_config_or_default(Some(temp.path()));
        assert_eq!(config.agent.as_deref(), Some("codex"));
    }
}

#[cfg(test)]
mod planning_config_tests {
    use super::{Config, TrackerConfig};

    #[test]
    fn a_released_git_tracker_reads_as_no_tracker() {
        let config: Config =
            serde_yaml_ng::from_str("planning: {provider: linear, team: team}").unwrap();
        assert_eq!(
            config.planning_transport(),
            Some(TrackerConfig::Linear {
                team: Some("team".into())
            })
        );
        assert_eq!(Config::default().planning_transport(), None);
        for released in [
            "planning:\n  provider: git\n",
            "planning:\n  provider: git\n  personal: true\n",
            "planning:\n  provider: git\n  remote: upstream\n  shared: team\n",
        ] {
            let config: Config = serde_yaml_ng::from_str(released).unwrap();
            assert_eq!(config.planning_transport(), None, "{released}");
        }
        assert!(serde_yaml_ng::from_str::<Config>(
            "planning:\n  provider: linear\n  shared: employees\n"
        )
        .is_err());
    }
}
