//! Typed preferences, preserving source authority until an invocation is selected.
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use loopflow_model::contract::{
    ConfigExplain, ConfigLayer, ConfigLayerSource, ConfigValue, SkillRoute,
};
use loopflow_model::durable::RepositoryId;
use loopflow_model::id::WorkId;
use serde::{Deserialize, Serialize};
use serde_yaml_ng::Value;

use super::{Config, ConfigDeclarations, ConfigSource};
use crate::error::LoadError;
use crate::graph::Skill;

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SettingScope {
    Global,
    Repository,
    #[serde(alias = "wave")]
    Work,
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SettingTarget {
    General,
    Skill { name: String },
    GraphOccurrence { graph: String, id: Option<String> },
}

/// A Graph occurrence retains its defining graph through composition and capture.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct OccurrenceSettings {
    pub graph: String,
    pub id: Option<String>,
    pub source: ConfigSource,
    pub path: Option<PathBuf>,
    pub address: Option<String>,
    #[schemars(with = "serde_json::Value")]
    pub values: Value,
}

impl OccurrenceSettings {
    pub fn address(&self) -> Option<String> {
        self.id
            .as_deref()
            .map(|id| crate::graph::occurrence_address(Some(id), ""))
            .or_else(|| self.address.clone())
    }

    pub(crate) fn capture_values(
        settings: &Value,
        action_style: Option<String>,
    ) -> Result<Value, LoadError> {
        let mut values = metadata(settings)?;
        if let Some(style) = action_style {
            values.insert("action_style".into(), Value::String(style));
        }
        Ok(serde_yaml_ng::to_value(values).expect("settings serialize"))
    }

    pub fn action_style(&self) -> Option<&str> {
        self.values.get("action_style").and_then(Value::as_str)
    }

    pub(crate) fn from_values(
        graph: &str,
        id: Option<&str>,
        source: ConfigSource,
        values: Value,
    ) -> Self {
        Self {
            graph: graph.into(),
            id: id.map(str::to_owned),
            source,
            path: None,
            address: None,
            values,
        }
    }
}

/// Position in the Work tree is independent of who authored a declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Position {
    Builtin,
    PersonalGlobal,
    OrgArea(usize, WorkId),
    RepoGit(usize, Option<RepositoryId>),
    Work(usize, Option<WorkId>),
    LocalWork(usize, WorkId),
    Invocation,
}

impl Position {
    pub(crate) fn file(source: ConfigSource, scope: SettingScope, depth: usize) -> Self {
        match (source, scope) {
            (ConfigSource::Builtin, _) => Self::Builtin,
            (ConfigSource::CommandLine | ConfigSource::Environment, _) => Self::Invocation,
            (ConfigSource::Repository, scope) => Self::RepoGit(
                if scope == SettingScope::Work {
                    depth + 1
                } else {
                    0
                },
                None,
            ),
            (_, SettingScope::Global) => Self::PersonalGlobal,
            (_, SettingScope::Repository) => Self::Work(0, None),
            (_, SettingScope::Work) => Self::Work(depth + 1, None),
        }
    }

    fn rank(&self) -> (u8, usize) {
        match self {
            Self::Builtin => (0, 0),
            Self::PersonalGlobal => (1, 0),
            Self::OrgArea(depth, _) => (2, *depth),
            Self::RepoGit(depth, _) => (3, *depth),
            Self::Work(depth, _) | Self::LocalWork(depth, _) => (4, *depth),
            Self::Invocation => (5, 0),
        }
    }

    fn layer_source(&self) -> Option<ConfigLayerSource> {
        Some(match self {
            Self::Builtin => ConfigLayerSource::Builtin,
            Self::PersonalGlobal => ConfigLayerSource::PersonalRoot,
            Self::OrgArea(_, id) | Self::Work(_, Some(id)) => ConfigLayerSource::WorkSetting {
                work_id: id.clone(),
            },
            Self::LocalWork(_, id) => ConfigLayerSource::LocalWorkSetting {
                work_id: id.clone(),
            },
            Self::RepoGit(_, Some(id)) => ConfigLayerSource::RepoFile {
                work_id: WorkId::from(id),
            },
            Self::Invocation => ConfigLayerSource::Invocation,
            Self::RepoGit(_, None) | Self::Work(_, None) => return None,
        })
    }
}

/// All candidates are ordered from lowest to highest authority.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SettingCandidate {
    /// Authored key; agent and default_agent retain their choice strength.
    pub key: String,
    pub locator: String,
    pub reason: String,
    pub source: ConfigSource,
    pub scope: SettingScope,
    pub target: SettingTarget,
    #[schemars(with = "serde_json::Value")]
    pub value: Value,
}

impl SettingCandidate {
    pub fn origin(&self) -> &'static str {
        if is_work_locator(&self.locator) {
            return "Synced Work";
        }
        match (self.source, self.scope) {
            (ConfigSource::Builtin, _) if self.key == "default_agent" => "Only installed harness",
            (ConfigSource::Builtin, _) => "Built-in",
            (ConfigSource::Personal, SettingScope::Global) => "Personal global",
            (ConfigSource::Personal, SettingScope::Repository) => "Personal project",
            (ConfigSource::Personal, SettingScope::Work) => "Personal Wave",
            (ConfigSource::Repository, SettingScope::Work) => "Shared Wave",
            (ConfigSource::Repository, SettingScope::Global | SettingScope::Repository) => {
                "Shared project"
            }
            (ConfigSource::Environment, _) => "Environment",
            (ConfigSource::CommandLine, _) => "Command line",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct EffectiveSetting {
    #[schemars(with = "serde_json::Value")]
    pub value: Value,
    pub candidates: Vec<SettingCandidate>,
}

impl EffectiveSetting {
    pub fn selected(&self) -> Option<&SettingCandidate> {
        self.candidates
            .iter()
            .find(|candidate| candidate.reason == "selected")
    }
}

#[derive(Debug)]
pub struct ResolvedSettings {
    pub ignored_private_file: Option<super::files::IgnoredPrivateFile>,
    pub config: Config,
    pub settings: BTreeMap<String, EffectiveSetting>,
    pub(super) invalid_tracker: bool,
}

impl ResolvedSettings {
    /// The selected candidate can be a pin below a more local preference.
    pub(crate) fn skill_route(&self) -> Result<SkillRoute, LoadError> {
        let Some(agent_order) = self.config.agent_order()? else {
            return Ok(SkillRoute::Unselected);
        };
        let source = self.settings["agent"]
            .selected()
            .and_then(|candidate| self.candidate_layer_source(candidate));
        Ok(SkillRoute::Resolved {
            agent_order,
            source,
        })
    }

    fn candidate_layer_source(&self, candidate: &SettingCandidate) -> Option<ConfigLayerSource> {
        let layers = self.config.setting_layers.as_deref().unwrap_or_default();
        if let Some(layer) = layers
            .iter()
            .find(|layer| layer.path.to_string_lossy() == candidate.locator)
        {
            return layer.position.layer_source();
        }
        // A Skill definition has its own locator, outside the config files.
        if candidate.source == ConfigSource::Repository {
            return layers.iter().find_map(|layer| match &layer.position {
                Position::RepoGit(_, Some(_)) => layer.position.layer_source(),
                _ => None,
            });
        }
        Position::file(candidate.source, candidate.scope, 0).layer_source()
    }

    /// Project the launch's effective value and candidates onto the stable
    /// wire layers. Released file fallbacks share the position of their owner.
    pub(crate) fn explain(
        &self,
        key: &str,
        skill: Option<&Skill>,
    ) -> Result<ConfigExplain, LoadError> {
        // Selection combines agent preferences, but a clear names the requested key.
        let path: Vec<_> = key.split('.').collect();
        let key = if key == "default_agent" { "agent" } else { key };
        let setting = self.settings.get(key);
        let value =
            |value: &Value| serde_json::to_value(value).map_err(|error| invalid(error.to_string()));
        let layers = self.config.setting_layers.as_deref().unwrap_or_default();
        let mut wire = vec![Position::Builtin, Position::PersonalGlobal];
        wire.extend(layers.iter().map(|layer| layer.position.clone()));
        wire.push(Position::Invocation);
        wire.sort_by_key(Position::rank);
        let mut chain = Vec::<ConfigLayer>::new();
        for source in wire.iter().rev().filter_map(Position::layer_source) {
            if !chain.iter().any(|layer| layer.source == source) {
                chain.push(ConfigLayer {
                    source,
                    value: ConfigValue::Inherited,
                });
            }
        }
        for candidate in setting.into_iter().flat_map(|setting| &setting.candidates) {
            if let Some(layer) = self
                .candidate_layer_source(candidate)
                .and_then(|source| chain.iter_mut().find(|layer| layer.source == source))
            {
                let candidate_value = if key == "agent" && candidate.key == "agents" {
                    candidate.value.as_sequence().and_then(|list| list.first())
                } else {
                    Some(&candidate.value)
                };
                if let Some(candidate_value) = candidate_value {
                    layer.value = ConfigValue::Set {
                        value: value(candidate_value)?,
                    };
                }
            }
        }
        for layer in layers.iter().filter(|layer| is_work_locator(&layer.path)) {
            let Some(wire) = layer.position.layer_source().and_then(|source| {
                chain
                    .iter_mut()
                    .find(|wire| wire.source == source && wire.value == ConfigValue::Inherited)
            }) else {
                continue;
            };
            let mut document = layer.value.clone();
            super::normalize_preferences(&mut document);
            if targets(&document, skill).into_iter().any(|(_, value)| {
                path.iter()
                    .try_fold(value, |value, part| value.get(*part))
                    .is_some_and(Value::is_null)
            }) {
                wire.value = ConfigValue::Cleared;
            }
        }
        Ok(ConfigExplain {
            key: key.to_owned(),
            value: setting
                .filter(|setting| !setting.value.is_null())
                .map(|setting| value(&setting.value))
                .transpose()?,
            layers: chain,
        })
    }
}

fn invalid(message: impl Into<String>) -> LoadError {
    LoadError::InvalidSetting(message.into())
}

pub(crate) fn work_locator(id: &loopflow_model::id::WorkId) -> std::path::PathBuf {
    std::path::Path::new("work_settings").join(id.as_str())
}

pub fn locator_work(path: &std::path::Path) -> Option<loopflow_model::id::WorkId> {
    loopflow_model::id::WorkId::parse(path.strip_prefix("work_settings").ok()?.to_str()?).ok()
}

pub fn is_work_locator(locator: impl AsRef<std::path::Path>) -> bool {
    locator.as_ref().starts_with("work_settings")
}

pub fn validate_scope(
    key: &str,
    layer: ConfigSource,
    scope: SettingScope,
) -> Result<(), LoadError> {
    let key = &super::keys::typed_key(key);
    let preference = preference_path(key)?;
    let definition = super::catalog::definition(&preference.join(".")).expect("validated key");
    if !definition.applies(layer, scope, preference.len() != key.split('.').count()) {
        return Err(invalid(format!("{key} does not apply at {layer:?}/{scope:?}; inspect `lf config catalog` for supported destinations")));
    }
    Ok(())
}

/// Return the preference path after its optional skill/occurrence selector;
/// `key` may use any spelling `config::keys` accepts.
pub fn preference_path(key: &str) -> Result<Vec<String>, LoadError> {
    let typed = super::keys::typed_key(key);
    let parts: Vec<_> = typed.split('.').collect();
    preference_parts(&parts).map(|path| path.iter().map(|part| (*part).to_owned()).collect())
}

pub(crate) fn preference_parts<'a, 'b>(parts: &'a [&'b str]) -> Result<&'a [&'b str], LoadError> {
    let key = parts.join(".");
    if parts.iter().any(|part| part.is_empty()) {
        return Err(invalid(format!("invalid setting key {key}")));
    }
    let path = match parts {
        ["skills", _, rest @ ..] if !rest.is_empty() => rest,
        ["graphs", _, "steps", _, rest @ ..] if !rest.is_empty() => rest,
        ["skills" | "graphs", ..] => {
            return Err(invalid(
                "name a setting under skills.<name> or graphs.<name>.steps.<id>",
            ))
        }
        _ => parts,
    };
    let definition = super::catalog::definition(&path.join("."))
        .ok_or_else(|| invalid(format!("unknown setting {key}")))?;
    if !definition.accepts(path)
        || (path.len() != parts.len()
            && definition.applicability != super::catalog::Applicability::Launch)
    {
        return Err(invalid(format!("unknown or ineligible setting {key}")));
    }
    Ok(path)
}

/// CLI and file values use the same YAML types as configuration files.
pub fn parse_value(key: &str, text: &str) -> Result<Value, LoadError> {
    let path = preference_path(key)?;
    let path: Vec<&str> = path.iter().map(String::as_str).collect();
    let mut value: Value =
        serde_yaml_ng::from_str(text).map_err(|error| invalid(error.to_string()))?;
    if path[0] == "agents" {
        _list_agents(&mut value);
    }
    validate_value(&path, &value)?;
    Ok(value)
}

/// `agents: claude,codex` is the list `[claude, codex]`.
fn _list_agents(value: &mut Value) {
    if let Some(list) = value.as_str() {
        *value = Value::Sequence(super::agent_list(list).map(Value::from).collect());
    }
}

#[cfg(test)]
static CONFIG_DESERIALIZATIONS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn deserialize_config_for_validation(value: Value, context: &str) -> Result<Config, LoadError> {
    #[cfg(test)]
    CONFIG_DESERIALIZATIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    serde_yaml_ng::from_value::<Config>(value)
        .map_err(|error| invalid(format!("{context}: {error}")))
}

fn validate_parsed_config(
    parsed: &Config,
    check_context: bool,
    check_graph: Option<&str>,
) -> Result<(), LoadError> {
    if let Some(model) = &parsed.claude.model {
        if model.trim().is_empty() {
            return Err(invalid(
                "claude.model needs a model name, such as opus or fable",
            ));
        }
    }
    if let Some(stream) = parsed.stream.as_deref() {
        if !["stable", "preview", "dev"].contains(&stream) {
            return Err(invalid("stream must be stable, preview or dev"));
        }
    }
    if parsed.machine.tasks.is_some() && parsed.machine.capacity.is_some() {
        return Err(invalid(
            "choose machine.tasks or machine.capacity in one declaration",
        ));
    }
    if parsed.machine.jobs == Some(0) {
        return Err(invalid("machine.jobs must be a positive integer"));
    }
    if parsed
        .machine
        .public
        .as_deref()
        .is_some_and(|name| name.trim().is_empty())
    {
        return Err(invalid(
            "machine.public needs a name; unset it to stay private",
        ));
    }
    for (provider, approver) in &parsed.approvers {
        provider
            .parse::<crate::provider_auth::Provider>()
            .map_err(|error| invalid(error.to_string()))?;
        let (crate::config::placement::Approver::Chrome { chrome: value }
        | crate::config::placement::Approver::Command { command: value }) = approver;
        if value.trim().is_empty() {
            return Err(invalid(format!("approvers.{provider} cannot be empty")));
        }
    }
    for (name, template) in &parsed.ondemands {
        if name.trim().is_empty() || name.trim() != name || parsed.pools.contains_key(name) {
            return Err(invalid(
                "pools and on-demands require distinct nonempty names",
            ));
        }
        if !template.hours.is_finite()
            || template.hours <= 0.0
            || template.hours > loopflow_storage::rental::MAX_HOURS
        {
            return Err(invalid("rental hours must be positive and at most 24"));
        }
        template
            .provider
            .offer(&template.hardware)
            .map_err(invalid)?;
    }
    if check_context {
        crate::prompt::context_budget::ContextBudgets::resolve(parsed)
            .map_err(|error| invalid(error.to_string()))?;
    }
    if let Some(graph) = check_graph {
        crate::task_graph::validate_graph_name(graph)
            .map_err(|error| invalid(error.to_string()))?;
    }
    Ok(())
}

fn validate_agent_entry(key: &str, value: &Value) -> Result<(), LoadError> {
    if ["agent", "default_agent"].contains(&key) {
        let agent = value
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| invalid("agent needs harness[:model]"))?;
        // The retired `default_agent: claude,codex` spelling still reads
        // until LOO-875 removes it.
        if key == "default_agent" {
            for entry in super::agent_list(agent) {
                validate_agent_policy(entry)?;
            }
        } else {
            validate_agent_policy(agent)?;
        }
    }
    Ok(())
}

fn validate_agents_list(normalized: &mut Value) -> Result<(), LoadError> {
    _list_agents(normalized);
    let entries = normalized
        .as_sequence()
        .ok_or_else(|| invalid("agents needs a list, such as claude,codex"))?;
    for entry in entries {
        validate_agent_policy(
            entry
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| invalid("agents entries need harness[:model]"))?,
        )?;
    }
    Ok(())
}

/// Overlay every non-selector setting in `map` onto `catalog::defaults()` once,
/// deserialize `Config` once, and check all post-parse invariants.
fn validate_mapping_once(map: &serde_yaml_ng::Mapping) -> Result<(), LoadError> {
    let mut check: Option<Value> = None;
    let mut has_context = false;
    let mut graph_value: Option<String> = None;
    for (key, value) in map {
        let Some(key) = key.as_str() else {
            return Err(invalid("setting names must be strings"));
        };
        if matches!(key, "skills" | "graphs") || value.is_null() {
            continue;
        }
        validate_agent_entry(key, value)?;
        let mut normalized = value.clone();
        if key == "agents" {
            validate_agents_list(&mut normalized)?;
        }
        if key == "context" {
            has_context = true;
        }
        if key == "graph" {
            let graph = normalized
                .as_str()
                .ok_or_else(|| invalid("graph: expected a string"))?;
            graph_value = Some(graph.to_owned());
        }
        let target = check.get_or_insert_with(super::catalog::defaults);
        insert(target, &[key], normalized);
    }
    let Some(check) = check else {
        return Ok(());
    };
    let parsed = deserialize_config_for_validation(check, "settings")?;
    validate_parsed_config(&parsed, has_context, graph_value.as_deref())
}

pub(crate) fn validate_value(path: &[&str], value: &Value) -> Result<(), LoadError> {
    if value.is_null() {
        // YAML deserializes null into an empty mapping too. Use JSON's strict
        // null here so only a nullable field can retain the declaration.
        let mut check = Value::Mapping(Default::default());
        insert(&mut check, path, Value::Null);
        return serde_json::from_value::<Config>(
            serde_json::to_value(check).expect("string keys and null"),
        )
        .map(|_| ())
        .map_err(|error| invalid(format!("{}: {error}", path.join("."))));
    }
    validate_agent_entry(path[0], value)?;
    let mut normalized = value.clone();
    if path[0] == "agents" {
        validate_agents_list(&mut normalized)?;
    }
    let mut check = super::catalog::defaults();
    insert(&mut check, path, normalized);
    let parsed = deserialize_config_for_validation(check, &path.join("."))?;
    let graph = (path[0] == "graph").then(|| value.as_str().expect("validated graph string"));
    validate_parsed_config(&parsed, path[0] == "context", graph)
}

fn validate_agent_policy(agent: &str) -> Result<(), LoadError> {
    let (harness, variant) = super::parse_agent(agent);
    let kind = loopflow_harness::HarnessKind::parse(&harness).ok_or_else(|| {
        invalid(format!(
            "unsupported agent harness '{harness}': use 'claude', 'codex', 'opencode', 'pi', or 'agy'"
        ))
    })?;
    if let Some(model) = variant {
        kind.harness()
            .validate_model(&model)
            .map_err(|error| invalid(error.to_string()))?;
    }
    Ok(())
}

pub fn insert(root: &mut Value, path: &[&str], value: Value) {
    let Some((key, rest)) = path.split_first() else {
        *root = value;
        return;
    };
    if !root.is_mapping() {
        *root = Value::Mapping(Default::default());
    }
    let map = root.as_mapping_mut().expect("mapping initialized");
    insert(
        map.entry(Value::String((*key).into()))
            .or_insert(Value::Null),
        rest,
        value,
    );
}

/// Clear paths use the same typed layout as the preferences they suppress.
pub(crate) fn cleared_preferences(cleared: &[String]) -> Value {
    let mut document = Value::Mapping(Default::default());
    // Storage returns keys in order. Insert parents last so they cover their children.
    for key in cleared.iter().rev() {
        let key = super::keys::typed_key(key);
        insert(
            &mut document,
            &key.split('.').collect::<Vec<_>>(),
            Value::Null,
        );
    }
    document
}

pub fn metadata(value: &Value) -> Result<BTreeMap<String, Value>, LoadError> {
    let mut value = value.clone();
    super::normalize_context(&mut value);
    if let Some(docs) = value
        .get_mut("context")
        .and_then(|context| context.get_mut("docs"))
    {
        if docs.is_string() {
            *docs = Value::Sequence(vec![docs.clone()]);
        }
    }
    let mut settings = BTreeMap::new();
    for key in super::catalog::DEFINITIONS
        .iter()
        .filter(|definition| definition.applicability == super::catalog::Applicability::Launch)
        .map(|definition| definition.key)
    {
        if let Some(value) = value.get(key).filter(|v| !v.is_null()) {
            let value = value.clone();
            validate_value(&[key], &value)?;
            settings.insert(key.into(), value);
        }
    }
    Ok(settings)
}

// Validate every authored candidate, even when another source shadows it.
pub(crate) fn validate_preferences(
    value: &Value,
    targeted: bool,
    strict: bool,
) -> Result<(), LoadError> {
    let mut normalized = value.clone();
    super::normalize_context(&mut normalized);
    let value = &normalized;
    let Some(map) = value.as_mapping() else {
        if value.is_null() && !strict {
            return Ok(());
        }
        return Err(invalid("settings must be a mapping"));
    };
    let mut to_validate = serde_yaml_ng::Mapping::new();
    for (key, value) in map {
        let key = key
            .as_str()
            .ok_or_else(|| invalid("setting names must be strings"))?;
        let key = if !targeted && key == super::GRAPH_ALIAS {
            "graph"
        } else {
            key
        };
        if key == "skill_agents" {
            return Err(invalid(format!(
                "{key} is retired; use skill.<name>.agent or agent"
            )));
        }
        if !targeted && (key == "skills" || key == "graphs") {
            let targets = value
                .as_mapping()
                .ok_or_else(|| invalid(format!("{key} must be a mapping")))?;
            for (_, target) in targets {
                if key == "skills" {
                    validate_preferences(target, true, true)?;
                } else {
                    let graph = target
                        .as_mapping()
                        .ok_or_else(|| invalid("graph settings must contain steps"))?;
                    if graph.len() != 1 || !graph.contains_key("steps") {
                        return Err(invalid("graph settings must contain only steps"));
                    }
                    let steps = target["steps"]
                        .as_mapping()
                        .ok_or_else(|| invalid("steps must be a mapping"))?;
                    for (_, step) in steps {
                        validate_preferences(step, true, true)?;
                    }
                }
            }
        } else if super::catalog::definition(key).is_some_and(|definition| {
            !targeted || definition.applicability == super::catalog::Applicability::Launch
        }) {
            if !value.is_null() {
                to_validate.insert(Value::String(key.to_owned()), value.clone());
            }
        } else if strict || targeted {
            return Err(invalid(format!("unknown or ineligible setting {key}")));
        } else {
            tracing::warn!(key, "unknown LF configuration key");
        }
    }
    if let Err(err) = validate_mapping_once(&to_validate) {
        // Fall back to per-key validation so error messages name the failing key.
        for (key, value) in &to_validate {
            if let Some(key) = key.as_str() {
                validate_value(&[key], value)?;
            }
        }
        return Err(err);
    }
    Ok(())
}

pub fn definition_source(path: Option<&std::path::Path>) -> ConfigSource {
    let Some(path) = path else {
        return ConfigSource::Builtin;
    };
    if path.starts_with(crate::store::lf_home_dir())
        || dirs::home_dir().is_some_and(|home| {
            [".lf", ".agents", ".claude", ".codex"]
                .iter()
                .any(|dir| path.starts_with(home.join(dir)))
        })
    {
        ConfigSource::Personal
    } else {
        ConfigSource::Repository
    }
}

pub(super) fn skill_values(skill: &Skill) -> Value {
    let mut values = serde_yaml_ng::to_value(&skill.settings).expect("settings serialize");
    if let Some(agent) = &skill.agent {
        insert(&mut values, &["agent"], agent.clone().into());
    }
    if let Some(docs) = &skill.docs {
        insert(
            &mut values,
            &["docs"],
            serde_yaml_ng::to_value(docs).expect("docs serialize"),
        );
    }
    super::normalize_context(&mut values);
    values
}

fn leaves(value: &Value, path: &mut Vec<String>, result: &mut Vec<(Vec<String>, Value)>) {
    if value.is_null() {
        return;
    }
    if super::catalog::definition(&path.join(".")).is_some_and(|definition| {
        definition.key.split('.').count() == path.len()
            && definition.combination == super::catalog::Combination::Replace
    }) {
        result.push((path.clone(), value.clone()));
    } else if let Some(map) = value.as_mapping() {
        for (key, value) in map {
            if let Some(key) = key.as_str() {
                path.push(key.into());
                leaves(value, path, result);
                path.pop();
            }
        }
    } else {
        result.push((path.clone(), value.clone()));
    }
}

/// Keep usable preferences. Report a malformed tracker separately so a Hub
/// cannot mistake recovery for a decision to sync without a tracker.
pub(crate) fn filter_file_preferences(
    value: &mut Value,
    file: &std::path::Path,
    source: ConfigSource,
    scope: SettingScope,
) -> bool {
    if !value.is_mapping() && !value.is_null() {
        super::reader::warn(file, None, "skipping settings that are not a mapping");
        *value = Value::Mapping(Default::default());
    }
    super::normalize_preferences(value);
    let planning = value.get("planning").cloned();
    _filter_file_structure(value, &mut Vec::new(), file, source, scope);
    let Some(root) = value.as_mapping_mut() else {
        return false;
    };
    // Structure filtering removes clears and out-of-scope declarations.
    let planning = planning.filter(|_| root.contains_key("planning"));
    _validate_or_filter_block(root, Vec::new(), file);
    let invalid_tracker = planning.is_some_and(|declaration| {
        root.get("planning") != Some(&declaration)
            && serde_yaml_ng::from_value::<super::TrackerConfig>(declaration).is_err()
    });
    if let Some(skills) = root.get_mut("skills").and_then(Value::as_mapping_mut) {
        for (skill_key, target) in skills.iter_mut() {
            if let (Some(skill_name), Some(skill_map)) =
                (skill_key.as_str(), target.as_mapping_mut())
            {
                _validate_or_filter_block(
                    skill_map,
                    vec!["skills".to_owned(), skill_name.to_owned()],
                    file,
                );
            }
        }
    }
    if let Some(graphs) = root.get_mut("graphs").and_then(Value::as_mapping_mut) {
        for (graph_key, graph_value) in graphs.iter_mut() {
            let Some(graph_name) = graph_key.as_str() else {
                continue;
            };
            let Some(steps) = graph_value
                .as_mapping_mut()
                .and_then(|g| g.get_mut("steps"))
                .and_then(Value::as_mapping_mut)
            else {
                continue;
            };
            for (step_key, step_value) in steps.iter_mut() {
                if let (Some(step_name), Some(step_map)) =
                    (step_key.as_str(), step_value.as_mapping_mut())
                {
                    _validate_or_filter_block(
                        step_map,
                        vec![
                            "graphs".to_owned(),
                            graph_name.to_owned(),
                            "steps".to_owned(),
                            step_name.to_owned(),
                        ],
                        file,
                    );
                }
            }
        }
    }
    invalid_tracker
}

/// Account routing preferences the released lf still reads from personal
/// files. This lf ignores them without a warning; LOO-919 deletes this list.
const RETIRED_SETTINGS: &[&[&str]] = &[&["account"], &["accounts"]];

fn _filter_file_structure(
    value: &mut Value,
    path: &mut Vec<String>,
    file: &std::path::Path,
    source: ConfigSource,
    scope: SettingScope,
) {
    let Some(map) = value.as_mapping_mut() else {
        return;
    };
    map.retain(|key, value| {
        let Some(key) = key.as_str() else {
            super::reader::warn_setting(file, path, "setting names must be strings");
            return false;
        };
        path.push(key.to_owned());
        let parts: Vec<_> = path.iter().map(String::as_str).collect();
        let selector = matches!(
            parts.as_slice(),
            ["skills"]
                | ["skills", _]
                | ["graphs"]
                | ["graphs", _]
                | ["graphs", _, "steps"]
                | ["graphs", _, "steps", _]
        );
        let graph_selector = matches!(parts.as_slice(), ["graphs", _]);
        let preference = match parts.as_slice() {
            ["skills", _, preference @ ..] | ["graphs", _, "steps", _, preference @ ..] => {
                preference
            }
            parts => parts,
        };
        let preference: Vec<String> = preference.iter().map(|part| (*part).to_owned()).collect();
        let definition = super::catalog::definition(&preference.join("."));
        let known = selector
            || definition.is_some_and(|definition| {
                definition.accepts(&preference.iter().map(String::as_str).collect::<Vec<_>>())
            });
        if known && !selector && value.is_null() {
            path.pop();
            return false;
        }
        if !known && RETIRED_SETTINGS.contains(&parts.as_slice()) {
            path.pop();
            return false;
        }
        let mut reason = (!known).then_some("unknown setting");
        if known {
            _filter_file_structure(value, path, file, source, scope);
            // Work stores leaves only. Removing a clear can empty its parents.
            if is_work_locator(file) && value.as_mapping().is_some_and(|map| map.is_empty()) {
                path.pop();
                return false;
            }
            if selector {
                if !value.is_mapping() {
                    reason = Some("settings must be a mapping");
                } else if graph_selector && value.get("steps").is_none() {
                    reason = Some("Graph settings need a steps mapping");
                }
            } else {
                let preference: Vec<_> = preference.iter().map(String::as_str).collect();
                if definition.is_some_and(|definition| definition.key == preference.join("."))
                    && validate_scope(&path.join("."), source, scope).is_err()
                {
                    reason = Some("setting does not apply here");
                }
            }
        }
        if let Some(reason) = reason {
            super::reader::warn_setting(file, path, reason);
        }
        path.pop();
        reason.is_none()
    });
}

/// Validate a block in one deserialization, falling back to per-leaf filtering
/// only on error to pinpoint and drop offending keys while keeping neighbours.
fn _validate_or_filter_block(
    map: &mut serde_yaml_ng::Mapping,
    mut prefix: Vec<String>,
    file: &std::path::Path,
) {
    if validate_mapping_once(map).is_err() {
        _filter_invalid_leaves(map, &mut prefix, &mut Vec::new(), file);
    }
}

fn _filter_invalid_leaves(
    map: &mut serde_yaml_ng::Mapping,
    full_path: &mut Vec<String>,
    preference: &mut Vec<String>,
    file: &std::path::Path,
) {
    map.retain(|key, value| {
        let Some(key) = key.as_str() else {
            return false;
        };
        if preference.is_empty() && matches!(key, "skills" | "graphs") {
            return true;
        }
        full_path.push(key.to_owned());
        preference.push(key.to_owned());
        if let Some(child) = value.as_mapping_mut() {
            _filter_invalid_leaves(child, full_path, preference, file);
        }
        let key_path = preference.join(".");
        let definition = super::catalog::definition(&key_path);
        let keep = if definition.is_some_and(|definition| definition.key == key_path) {
            let parts: Vec<_> = preference.iter().map(String::as_str).collect();
            if validate_value(&parts, value).is_err() {
                super::reader::warn_setting(file, full_path, "invalid value");
                false
            } else {
                true
            }
        } else {
            true
        };
        preference.pop();
        full_path.pop();
        keep
    });
}

/// What to write instead of the retired `default_agent: claude,codex`, when
/// `value` is that spelling. LOO-875 deletes this with the spelling.
pub fn old_default_agent_warning(value: &str) -> Option<String> {
    let entries: Vec<&str> = super::agent_list(value).collect();
    let first = entries.first().filter(|_| value.contains(','))?;
    Some(format!(
        "default_agent: {value} is the old spelling; write agents: [{}] and default_agent: {first}",
        entries.join(", ")
    ))
}

/// Read the retired `default_agent: claude,codex` as `agents: [claude, codex]`
/// with `default_agent: claude`, and say where to write the replacement.
/// LOO-875 deletes this once `agents` has shipped.
fn _split_agent_list(values: &mut serde_yaml_ng::Mapping, locator: &str) {
    let Some(list) = values
        .get("default_agent")
        .and_then(Value::as_str)
        .map(str::to_owned)
    else {
        return;
    };
    let Some(warning) = old_default_agent_warning(&list) else {
        return;
    };
    // One read resolves a file several times; say it once per file.
    static WARNED: std::sync::Mutex<BTreeSet<String>> = std::sync::Mutex::new(BTreeSet::new());
    if WARNED
        .lock()
        .expect("warned files lock")
        .insert(locator.to_owned())
    {
        super::reader::warn(std::path::Path::new(locator), None, &warning);
    }
    let entries: Vec<Value> = super::agent_list(&list).map(Value::from).collect();
    values.insert("default_agent".into(), entries[0].clone());
    if !values.contains_key("agents") {
        values.insert("agents".into(), Value::Sequence(entries));
    }
}

/// What settings resolution reads that is not a file. It is the argument of
/// [`resolve_with`] and part of a shared value's key, so the key cannot drift
/// from what the resolution read.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Outside {
    environment: Value,
    invocation: Value,
    sole_harness: Option<&'static str>,
    pub(super) home: PathBuf,
    pub(super) remote: Option<String>,
}

impl Outside {
    /// `compute`'s result, shared by served readings under `key`. A
    /// `--setting` override belongs to the command that carries it, so with
    /// one the value is computed here and never shared.
    pub(crate) fn shared<T: Clone + Send + Sync + 'static>(
        &self,
        key: crate::observe::Derived,
        compute: impl FnOnce() -> T,
    ) -> T {
        if !self.invocation.is_null() {
            return compute();
        }
        (*crate::observe::derived(key, compute)).clone()
    }
}

pub fn outside() -> Result<Outside, LoadError> {
    Ok(Outside {
        environment: environment()?,
        invocation: invocation_values(),
        sole_harness: super::default_agent(),
        home: crate::store::lf_home_dir(),
        remote: super::remote::incoming_text(),
    })
}

/// Resolve agent choices before fallbacks. Within each key, position beats target.
pub fn resolve_layers(
    layers: &[ConfigDeclarations],
    skill: Option<&Skill>,
) -> Result<ResolvedSettings, LoadError> {
    resolve_with(layers, skill, &outside()?)
}

fn targets<'a>(value: &'a Value, skill: Option<&Skill>) -> Vec<(SettingTarget, &'a Value)> {
    let mut targets = vec![(SettingTarget::General, value)];
    if let Some(skill) = skill {
        let portable = loopflow_definitions::name::portable_name(&skill.name);
        if let Some(value) = value
            .get("skills")
            .and_then(|skills| skills.get(&skill.name).or_else(|| skills.get(&portable)))
        {
            targets.push((
                SettingTarget::Skill {
                    name: skill.name.clone(),
                },
                value,
            ));
        }
        if let Some(occurrence) = &skill.occurrence {
            if let Some(step) = occurrence.id.as_ref().and_then(|id| {
                value
                    .get("graphs")?
                    .get(&occurrence.graph)?
                    .get("steps")?
                    .get(id)
            }) {
                targets.push((
                    SettingTarget::GraphOccurrence {
                        graph: occurrence.graph.clone(),
                        id: occurrence.id.clone(),
                    },
                    step,
                ));
            }
        }
    }
    targets
}

pub(crate) fn resolve_with(
    layers: &[ConfigDeclarations],
    skill: Option<&Skill>,
    outside: &Outside,
) -> Result<ResolvedSettings, LoadError> {
    // Each block shares provenance; specificity orders blocks within a position.
    let mut candidates = Vec::new();
    let mut defaults = serde_yaml_ng::to_value(Config::default()).expect("Config serializes");
    if let Some(agent) = outside.sole_harness {
        insert(&mut defaults, &["default_agent"], agent.into());
    }
    insert(
        &mut defaults,
        &["graph"],
        crate::ops::task::DEFAULT_TASK_GRAPH.into(),
    );
    for key in crate::prompt::context_budget::BudgetKey::ALL {
        insert(
            &mut defaults,
            &["context", "budgets", key.name()],
            key.default_limit().into(),
        );
    }
    candidates.push((
        Position::Builtin,
        SettingCandidate {
            key: String::new(),
            reason: String::new(),
            source: ConfigSource::Builtin,
            scope: SettingScope::Global,
            locator: "builtin".into(),
            target: SettingTarget::General,
            value: defaults,
        },
        false,
    ));
    if let Some(skill) = skill {
        candidates.extend(
            super::definitions::candidates(skill)
                .map_err(|error| invalid(error.to_string()))?
                .into_iter()
                .map(|candidate| {
                    (
                        Position::file(candidate.source, candidate.scope, 0),
                        candidate,
                        false,
                    )
                }),
        );
    }
    let invocation = [
        ConfigDeclarations {
            skipped_tracker: false,
            source: ConfigSource::Environment,
            scope: SettingScope::Global,
            position: Position::Invocation,
            path: "environment".into(),
            value: outside.environment.clone(),
        },
        ConfigDeclarations {
            skipped_tracker: false,
            source: ConfigSource::CommandLine,
            scope: SettingScope::Global,
            position: Position::Invocation,
            path: "CLI".into(),
            value: outside.invocation.clone(),
        },
    ];
    // The personal file supplies only leaves My Work has neither set nor cleared.
    let global = layers
        .iter()
        .find(|layer| layer.position == Position::PersonalGlobal && is_work_locator(&layer.path));
    for layer in layers.iter().chain(&invocation) {
        let mut layer = layer.clone();
        let file_filtered = matches!(
            layer.source,
            ConfigSource::Personal | ConfigSource::Repository
        );
        if let Some(global) = global.filter(|global| {
            layer.position == Position::PersonalGlobal && global.path != layer.path
        }) {
            let mut stored = global.value.clone();
            for document in [&mut layer.value, &mut stored] {
                super::normalize_preferences(document);
                if let Some(machine) = document.get_mut("machine") {
                    super::placement::expand_shorthand(machine)
                        .map_err(|error| invalid(error.to_string()))?;
                }
            }
            if stored.get("planning").is_some() {
                layer.skipped_tracker = false;
            }
            super::files::remove_leaves(&mut layer.value, &stored);
        }
        if file_filtered {
            layer.skipped_tracker |=
                filter_file_preferences(&mut layer.value, &layer.path, layer.source, layer.scope);
        } else {
            super::normalize_preferences(&mut layer.value);
            if layer.value.is_null() {
                continue;
            }
            validate_preferences(&layer.value, false, true)
                .map_err(|error| invalid(format!("{}: {error}", layer.path.display())))?;
            if let Some(values) = layer.value.as_mapping() {
                for key in values.keys().filter_map(Value::as_str) {
                    if !["skills", "graphs"].contains(&key) && preference_path(key).is_ok() {
                        validate_scope(key, layer.source, layer.scope).map_err(|error| {
                            invalid(format!("{}: {error}", layer.path.display()))
                        })?;
                    }
                }
            }
        }
        for (target, value) in targets(&layer.value, skill) {
            candidates.push((
                layer.position.clone(),
                SettingCandidate {
                    key: String::new(),
                    reason: String::new(),
                    source: layer.source,
                    scope: layer.scope,
                    locator: layer.path.display().to_string(),
                    target,
                    value: value.clone(),
                },
                layer.skipped_tracker,
            ));
        }
    }
    let priority = |position: &Position, candidate: &SettingCandidate| {
        (
            position.rank(),
            if *position == Position::Invocation {
                candidate.source
            } else {
                ConfigSource::Builtin
            },
            candidate.target.clone(),
            candidate.source,
            // The personal file only fills gaps. Explicit checkout
            // overrides still win over the matching position in the store.
            (*position == Position::PersonalGlobal) == is_work_locator(&candidate.locator),
        )
    };
    candidates.sort_by_key(|(position, candidate, _)| priority(position, candidate));
    let mut explanations: BTreeMap<String, EffectiveSetting> = BTreeMap::new();
    let mut ranks = BTreeMap::new();
    let mut merged = Value::Mapping(Default::default());
    let mut invalid_tracker = false;
    for (position, mut candidate, skipped_tracker) in candidates {
        // A higher declaration replaces the entire tracker, including any error.
        if candidate.target == SettingTarget::General
            && (skipped_tracker || candidate.value.get("planning").is_some())
        {
            invalid_tracker = skipped_tracker;
        }
        let mut values = std::mem::replace(&mut candidate.value, Value::Null);
        if let Some(map) = values.as_mapping_mut() {
            if let Some(value) = map.get_mut("machine") {
                super::placement::expand_shorthand(value)
                    .map_err(|error| invalid(error.to_string()))?;
            }
            map.retain(|key, _| {
                key.as_str().is_some_and(|key| {
                    !["skills", "graphs", "repos", "waves"].contains(&key)
                        && super::catalog::definition(key).is_some()
                })
            });
            if let Some(agents) = map.get_mut("agents") {
                _list_agents(agents);
            }
            _split_agent_list(map, &candidate.locator);
        }
        let mut flat = Vec::new();
        leaves(&values, &mut Vec::new(), &mut flat);
        for (path, value) in flat {
            let key = path.join(".");
            ranks.insert(key.clone(), priority(&position, &candidate));
            let entry = explanations
                .entry(key.clone())
                .or_insert_with(|| EffectiveSetting {
                    value: Value::Null,
                    candidates: Vec::new(),
                });
            entry.candidates.push(SettingCandidate {
                key: key.clone(),
                value: value.clone(),
                locator: if key == "default_agent" && candidate.source == ConfigSource::Builtin {
                    "PATH (only installed harness)".into()
                } else {
                    candidate.locator.clone()
                },
                ..candidate.clone()
            });
            entry.value = if super::catalog::definition(&key).is_some_and(|definition| {
                definition.combination == super::catalog::Combination::AppendReset
            }) {
                match (std::mem::replace(&mut entry.value, Value::Null), value) {
                    (Value::Sequence(mut old), Value::Sequence(new)) if !new.is_empty() => {
                        old.extend(new);
                        Value::Sequence(old)
                    }
                    (_, value) => value,
                }
            } else {
                value
            };
            // Keep literal map keys; dotted display names cannot reconstruct an address.
            insert(
                &mut merged,
                &path.iter().map(String::as_str).collect::<Vec<_>>(),
                entry.value.clone(),
            );
        }
    }
    // A Tasks destination and a capacity select the same placement. The same
    // precedence used for all declarations selects which one applies.
    if let (Some(machine), Some(capacity)) =
        (ranks.get("machine.tasks"), ranks.get("machine.capacity"))
    {
        let removed = if machine > capacity {
            "machine.capacity"
        } else {
            "machine.tasks"
        };
        explanations
            .get_mut(removed)
            .expect("matched placement")
            .value = Value::Null;
        insert(
            &mut merged,
            &removed.split('.').collect::<Vec<_>>(),
            Value::Null,
        );
    }
    // Execution and inspection share the final values, including list resets.
    let mut config: Config =
        serde_yaml_ng::from_value(merged).map_err(|error| invalid(error.to_string()))?;
    config.setting_layers = Some(layers.to_vec());
    for (key, setting) in &explanations {
        if let Some(key) = key.strip_prefix("context.budgets.") {
            let key = serde_yaml_ng::from_value(Value::String(key.into()))
                .map_err(|error| invalid(error.to_string()))?;
            if let Some(winner) = setting.candidates.last() {
                config.context_budget_sources.insert(
                    key,
                    if winner.source == ConfigSource::Builtin {
                        "default".into()
                    } else {
                        winner.locator.clone()
                    },
                );
            }
        }
    }
    // `default_agent` leads only a list that ranks no higher than it by
    // Work position and target: a higher `agents` is the whole order.
    // The sole installed harness ranks below every authored list.
    let outranked = !config.agents.is_empty() && ranks.get("default_agent") < ranks.get("agents");
    if outranked {
        config.default_agent = None;
    }
    // Config keeps the three authored keys distinct. Inspection's effective
    // agent includes them all: the list lowest, then every fallback, then
    // every explicit choice.
    let mut agent = EffectiveSetting {
        value: config
            .agent_entries()
            .next()
            .map_or(Value::Null, Value::from),
        candidates: Vec::new(),
    };
    for key in ["agents", "default_agent", "agent"] {
        agent.candidates.extend(
            explanations
                .get(key)
                .into_iter()
                .flat_map(|setting| &setting.candidates)
                .filter(|candidate| {
                    candidate.source != ConfigSource::Builtin
                        || (key == "default_agent" && config.default_agent.is_some())
                })
                .cloned(),
        );
    }
    explanations.insert("agent".into(), agent);
    for (key, setting) in &mut explanations {
        let append = super::catalog::definition(key).is_some_and(|definition| {
            definition.combination == super::catalog::Combination::AppendReset
        });
        let reset = setting
            .candidates
            .iter()
            .rposition(|candidate| candidate.value.as_sequence().is_some_and(Vec::is_empty));
        let last = setting.candidates.len().saturating_sub(1);
        let list = setting
            .candidates
            .iter()
            .rposition(|candidate| candidate.key == "agents")
            .filter(|_| !config.agents.is_empty());
        for (index, candidate) in setting.candidates.iter_mut().enumerate() {
            candidate.reason = if super::catalog::definition(key).is_some_and(|definition| {
                definition.lifecycle == super::catalog::Lifecycle::Inactive
            }) {
                "inactive: parsed but no runtime consumer"
            } else if append && reset.is_none_or(|reset| index >= reset) {
                if candidate.value.as_sequence().is_some_and(Vec::is_empty) {
                    "clears earlier contributions"
                } else {
                    "contributes"
                }
            } else if key == "agent" && Some(index) == list {
                // The list in force; it selects when no default_agent leads it.
                if config.agent.is_some() {
                    "unused: an agent choice pins one provider"
                } else if config.default_agent.is_none() {
                    "selected"
                } else {
                    "contributes"
                }
            } else if key == "agent" && candidate.key == "default_agent" && outranked {
                "unused: a higher agents list is the whole order"
            } else if index == last && !setting.value.is_null() {
                "selected"
            } else if key == "agent" && candidate.key == "default_agent" && config.agent.is_some() {
                "fallback: an applicable agent choice wins"
            } else if append {
                "cleared by a higher declaration"
            } else {
                "overridden by a higher declaration"
            }
            .into();
        }
    }
    Ok(ResolvedSettings {
        ignored_private_file: None,
        config,
        settings: explanations,
        invalid_tracker,
    })
}

pub fn resolve(config: &Config, skill: Option<&Skill>) -> Result<ResolvedSettings, LoadError> {
    fn differs(value: &mut Value, defaults: &Value, path: &str) -> bool {
        if value == defaults {
            return false;
        }
        if super::catalog::definition(path)
            .is_none_or(|definition| definition.combination == super::catalog::Combination::Merge)
        {
            if let Some(map) = value.as_mapping_mut() {
                map.retain(|key, value| {
                    let name = key.as_str().expect("configuration keys are strings");
                    let child = if path.is_empty() {
                        name.to_owned()
                    } else {
                        format!("{path}.{name}")
                    };
                    differs(value, defaults.get(key).unwrap_or(&Value::Null), &child)
                });
                return !map.is_empty();
            }
        }
        true
    }

    if let Some(layers) = &config.setting_layers {
        return resolve_layers(layers, skill);
    }
    let mut value = serde_yaml_ng::to_value(config).expect("Config serializes");
    let defaults = serde_yaml_ng::to_value(Config::default()).expect("Config serializes");
    if !differs(&mut value, &defaults, "") {
        value = Value::Mapping(Default::default());
    }
    resolve_layers(
        &[ConfigDeclarations {
            skipped_tracker: false,
            source: ConfigSource::Repository,
            scope: SettingScope::Repository,
            position: Position::RepoGit(0, None),
            path: PathBuf::from("configuration"),
            value,
        }],
        skill,
    )
}

thread_local! {
    static INVOCATION: std::cell::RefCell<Value> = const { std::cell::RefCell::new(Value::Null) };
}

#[derive(Debug)]
pub struct InvocationSettings(Value);
impl Drop for InvocationSettings {
    fn drop(&mut self) {
        INVOCATION
            .with(|current| *current.borrow_mut() = std::mem::replace(&mut self.0, Value::Null));
    }
}

pub(crate) fn replace_invocation(value: Value) -> InvocationSettings {
    InvocationSettings(INVOCATION.with(|current| current.replace(value)))
}

pub fn select_invocation(value: Value) -> InvocationSettings {
    fn overlay(current: &mut Value, value: Value) {
        if let Value::Mapping(values) = value {
            if !current.is_mapping() {
                *current = Value::Mapping(Default::default());
            }
            let current = current.as_mapping_mut().expect("mapping initialized");
            for (key, value) in values {
                overlay(current.entry(key).or_insert(Value::Null), value);
            }
        } else if !value.is_null() {
            *current = value;
        }
    }
    InvocationSettings(INVOCATION.with(|current| {
        let previous = current.borrow().clone();
        overlay(&mut current.borrow_mut(), value);
        previous
    }))
}

pub(crate) fn invocation_values() -> Value {
    INVOCATION.with(|current| current.borrow().clone())
}

/// The explicit invocation settings, without environment or file layers.
pub fn invocation_yaml() -> Result<Option<String>, serde_yaml_ng::Error> {
    INVOCATION.with(|current| {
        let values = current.borrow();
        if values.as_mapping().is_none_or(|mapping| mapping.is_empty()) {
            return Ok(None);
        }
        serde_yaml_ng::to_string(&*values).map(Some)
    })
}

pub(super) fn explicit_agent() -> Result<Option<String>, LoadError> {
    let cli = invocation_values();
    let env = environment()?;
    Ok(cli
        .get("agent")
        .or_else(|| env.get("agent"))
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned))
}

/// A separately launched helper resolves its own agent. Other invocation
/// settings (for example `yolo`) still reach its process.
pub fn independent_agent(command: &mut std::process::Command) -> Result<(), LoadError> {
    command.env_remove(super::AGENT_OVERRIDE_ENV);
    if let Ok(text) = std::env::var("LF_SETTINGS") {
        let mut values: Value =
            serde_yaml_ng::from_str(&text).map_err(|e| invalid(format!("LF_SETTINGS: {e}")))?;
        if let Some(map) = values.as_mapping_mut() {
            map.remove("agent");
        }
        command.env(
            "LF_SETTINGS",
            serde_yaml_ng::to_string(&values).expect("settings serialize"),
        );
    }
    Ok(())
}

fn environment() -> Result<Value, LoadError> {
    if crate::journal::request::active() {
        return Ok(Value::Mapping(Default::default()));
    }
    let mut values = Value::Mapping(Default::default());
    if let Ok(text) = std::env::var("LF_SETTINGS") {
        values = serde_yaml_ng::from_str(&text)
            .map_err(|error| invalid(format!("LF_SETTINGS: {error}")))?;
        if !values.is_mapping() {
            return Err(invalid("LF_SETTINGS must be a mapping"));
        }
    }
    match std::env::var(super::USER_NAME_ENV) {
        Ok(name) => {
            if let Some(name) = loopflow_model::person::normalize_name(&name) {
                insert(&mut values, &["user", "name"], name.into());
            }
        }
        Err(std::env::VarError::NotPresent) => {}
        Err(error) => {
            return Err(invalid(format!(
                "Invalid {}: {error}",
                super::USER_NAME_ENV
            )))
        }
    }
    if let Ok(agent) = std::env::var(super::AGENT_OVERRIDE_ENV) {
        if !agent.is_empty() {
            insert(&mut values, &["agent"], agent.into());
        }
    }
    for (name, key) in [
        (super::YOLO_OVERRIDE_ENV, "yolo"),
        (super::CHROME_OVERRIDE_ENV, "chrome"),
    ] {
        if let Ok(value) = std::env::var(name) {
            let value = match value.as_str() {
                "1" | "true" | "on" => true,
                "0" | "false" | "off" => false,
                _ => return Err(invalid(format!("{name} must be on or off"))),
            };
            insert(&mut values, &[key], value.into());
        }
    }
    validate_preferences(&values, false, true)?;
    Ok(values)
}

#[cfg(test)]
mod tests {
    use super::{
        resolve_layers, select_invocation, ConfigDeclarations, ConfigSource, OccurrenceSettings,
        SettingScope,
    };
    use crate::config::CodexServiceTier;
    use crate::graph::Skill;
    use serde_yaml_ng::Value;

    #[test]
    fn candidate_origin_names_the_layer_that_supplied_a_setting() {
        use SettingScope::{Global, Repository, Work};
        let mut candidate = super::SettingCandidate {
            key: "graph".into(),
            locator: "config.yaml".into(),
            reason: "selected".into(),
            source: ConfigSource::Builtin,
            scope: Global,
            target: super::SettingTarget::General,
            value: Value::String("code".into()),
        };
        for (source, labels) in [
            (ConfigSource::Builtin, ["Built-in"; 3]),
            (
                ConfigSource::Personal,
                ["Personal global", "Personal project", "Personal Wave"],
            ),
            (
                ConfigSource::Repository,
                ["Shared project", "Shared project", "Shared Wave"],
            ),
            (ConfigSource::Environment, ["Environment"; 3]),
            (ConfigSource::CommandLine, ["Command line"; 3]),
        ] {
            candidate.source = source;
            for (scope, label) in [Global, Repository, Work].into_iter().zip(labels) {
                candidate.scope = scope;
                assert_eq!(candidate.origin(), label, "{source:?} {scope:?}");
            }
        }
        candidate.source = ConfigSource::Personal;
        candidate.locator = "work_settings/apps".into();
        assert_eq!(candidate.origin(), "Synced Work");

        candidate.source = ConfigSource::Builtin;
        candidate.scope = Global;
        candidate.locator = "builtin".into();
        candidate.key = "default_agent".into();
        assert_eq!(candidate.origin(), "Only installed harness");
    }

    fn layer(kind: ConfigSource, scope: SettingScope, text: &str) -> ConfigDeclarations {
        ConfigDeclarations {
            skipped_tracker: false,
            position: super::Position::file(kind, scope, 0),
            source: kind,
            scope,
            path: format!("{kind:?}/{scope:?}").into(),
            value: serde_yaml_ng::from_str(text).unwrap(),
        }
    }

    #[test]
    fn skill_route_tracks_the_deciding_pin_or_list() {
        use super::{work_locator, ConfigLayerSource, Position, RepositoryId, WorkId};
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let repository = RepositoryId::new();
        let task = WorkId::new();
        let mut repo = layer(
            ConfigSource::Repository,
            SettingScope::Repository,
            "skills: {implement: {agent: pi}, review: {default_agent: codex}}",
        );
        repo.position = Position::RepoGit(0, Some(repository.clone()));
        let mut work = layer(
            ConfigSource::Personal,
            SettingScope::Work,
            "skills: {implement: {default_agent: codex}, review: {agents: [pi, agy]}}",
        );
        work.path = work_locator(&task);
        work.position = Position::Work(1, Some(task.clone()));
        let layers = [repo, work];
        let route = |name: &str| {
            let resolved = resolve_layers(&layers, Some(&Skill::named(name))).unwrap();
            let super::SkillRoute::Resolved {
                agent_order,
                source,
            } = resolved.skill_route().unwrap()
            else {
                panic!("expected a route for {name}");
            };
            (agent_order, source)
        };
        let (pinned, source) = route("implement");
        assert!(pinned.pinned);
        assert_eq!(pinned.order, ["pi"]);
        assert_eq!(
            source,
            Some(ConfigLayerSource::RepoFile {
                work_id: WorkId::from(&repository)
            })
        );

        let (preferred, source) = route("review");
        assert!(!preferred.pinned);
        assert_eq!(preferred.order, ["pi", "agy"]);
        assert_eq!(
            source,
            Some(ConfigLayerSource::WorkSetting { work_id: task })
        );
    }

    #[test]
    fn agents_orders_what_a_fallback_moves_through() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let order = |layers: &[ConfigDeclarations], skill: Option<&Skill>| {
            resolve_layers(layers, skill)
                .unwrap()
                .config
                .agent_entries()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        let personal = layer(
            ConfigSource::Personal,
            SettingScope::Global,
            "agents: [codex, claude]\nskills: {implement: {default_agent: claude}}",
        );
        // The list outranks the sole installed harness.
        assert_eq!(
            order(std::slice::from_ref(&personal), None),
            ["codex", "claude"]
        );
        let implement = Skill::named("implement");
        assert_eq!(
            order(std::slice::from_ref(&personal), Some(&implement)),
            ["claude", "codex"]
        );
        // A narrower list replaces the wider one whole; precedence is unchanged.
        let repo = layer(
            ConfigSource::Repository,
            SettingScope::Repository,
            "agents: [pi]",
        );
        assert_eq!(order(&[personal.clone(), repo], None), ["pi"]);
        let wave = layer(
            ConfigSource::Personal,
            SettingScope::Work,
            "agents: [claude]",
        );
        assert_eq!(order(&[personal.clone(), wave], None), ["claude"]);
        // A default_agent leads only a list that ranks no higher than it.
        let fallback = layer(
            ConfigSource::Personal,
            SettingScope::Global,
            "agents: [claude, codex]\ndefault_agent: claude\nskills: {review: {agents: [codex]}, compress: {default_agent: codex}}",
        );
        assert_eq!(
            order(std::slice::from_ref(&fallback), None),
            ["claude", "codex"]
        );
        assert_eq!(
            order(
                std::slice::from_ref(&fallback),
                Some(&Skill::named("compress"))
            ),
            ["codex", "claude"]
        );
        let review = Skill::named("review");
        let narrowed = resolve_layers(std::slice::from_ref(&fallback), Some(&review)).unwrap();
        assert_eq!(
            narrowed.config.agent_entries().collect::<Vec<_>>(),
            ["codex"]
        );
        assert_eq!(narrowed.settings["agent"].value.as_str(), Some("codex"));
        let reasons = |resolved: &super::ResolvedSettings| -> Vec<(String, String)> {
            resolved.settings["agent"]
                .candidates
                .iter()
                .map(|candidate| (candidate.key.clone(), candidate.reason.clone()))
                .collect()
        };
        assert!(reasons(&narrowed).contains(&(
            "default_agent".into(),
            "unused: a higher agents list is the whole order".into()
        )));
        assert!(reasons(&narrowed).contains(&("agents".into(), "selected".into())));
        let codex_wave = layer(
            ConfigSource::Personal,
            SettingScope::Work,
            "agents: [codex]",
        );
        assert_eq!(order(&[fallback, codex_wave], None), ["codex"]);
        let pinned = layer(
            ConfigSource::Repository,
            SettingScope::Repository,
            "agent: pi",
        );
        let resolved = resolve_layers(&[personal, pinned], None).unwrap();
        assert_eq!(resolved.config.agent_entries().collect::<Vec<_>>(), ["pi"]);
        let reasons: Vec<_> = resolved.settings["agent"]
            .candidates
            .iter()
            .map(|candidate| (candidate.key.as_str(), candidate.reason.as_str()))
            .collect();
        assert_eq!(
            reasons,
            [
                ("agents", "unused: an agent choice pins one provider"),
                ("agent", "selected")
            ]
        );
    }

    #[test]
    fn the_comma_spelling_of_default_agent_reads_as_agents() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let old = layer(
            ConfigSource::Personal,
            SettingScope::Global,
            "default_agent: 'codex, claude:opus'",
        );
        let resolved = resolve_layers(&[old], None).unwrap();
        assert_eq!(resolved.config.default_agent.as_deref(), Some("codex"));
        assert_eq!(resolved.config.agents, ["codex", "claude:opus"]);
        assert_eq!(resolved.settings["agent"].value.as_str(), Some("codex"));
        assert_eq!(
            resolved.settings["agent"].selected().unwrap().key,
            "default_agent"
        );
    }

    #[test]
    fn a_comma_string_is_the_agents_list() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let saved = super::parse_value("agents", "claude:opus, codex").unwrap();
        assert_eq!(
            saved,
            serde_yaml_ng::from_str::<Value>("[claude:opus, codex]").unwrap()
        );
        assert!(super::parse_value("skill.review.agents", "codex").is_ok());
        assert!(super::parse_value("agents", "claude,not a harness").is_err());
        let file = layer(
            ConfigSource::Personal,
            SettingScope::Global,
            "agents: codex,claude\nskills: {implement: {agents: claude}}",
        );
        assert!(super::validate_preferences(&file.value, false, true).is_ok());
        let order = |skill: Option<&Skill>| {
            resolve_layers(std::slice::from_ref(&file), skill)
                .unwrap()
                .config
                .agent_entries()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        assert_eq!(order(None), ["codex", "claude"]);
        assert_eq!(order(Some(&Skill::named("implement"))), ["claude"]);
    }

    #[test]
    fn saving_the_comma_spelling_of_default_agent_names_the_replacement() {
        assert_eq!(
            super::old_default_agent_warning("claude,codex").unwrap(),
            "default_agent: claude,codex is the old spelling; write agents: [claude, codex] and default_agent: claude"
        );
        assert_eq!(super::old_default_agent_warning("claude"), None);
    }

    fn occurrence() -> Skill {
        let mut skill = Skill::named("implement");
        skill.occurrence = Some(Box::new(OccurrenceSettings {
            graph: "release".into(),
            id: Some("write-code".into()),
            source: ConfigSource::Repository,
            path: None,
            address: None,
            values: Value::Null,
        }));
        skill
    }

    #[test]
    fn file_reads_ignore_unknown_preferences_without_losing_known_neighbors() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let values = "default_agent: codex\nworkflow: review\nfuture: {enabled: true}\nclaude: {model: opus, future: true}\ncontext: {docs: [README.md], future: true}\nskills: {implement: {agent: 'claude:fable', future: true}}\ngraphs: {release: {steps: {write-code: {yolo: true, future: true}}}}";
        for source in [ConfigSource::Personal, ConfigSource::Repository] {
            let declaration = layer(source, SettingScope::Global, values);
            let resolved =
                resolve_layers(std::slice::from_ref(&declaration), Some(&occurrence())).unwrap();
            assert_eq!(resolved.config.agent().unwrap(), "claude:fable");
            assert_eq!(resolved.config.graph.as_deref(), Some("review"));
            assert_eq!(resolved.config.claude.model.as_deref(), Some("opus"));
            assert_eq!(resolved.config.context.docs, ["README.md"]);
            assert!(resolved.config.yolo);
            assert!(resolved.settings.keys().all(|key| !key.contains("future")));
            assert!(declaration.value.get("future").is_some());
        }
        for values in [
            "yolo: perhaps\nfuture: true",
            "claude: {model: [], future: true}",
            "context: {diff: perhaps, docs: [README.md]}",
            "yolo: null\nclaude: {model: null}",
            "context.docs: [README.md]\nscratch.backup: true",
        ] {
            let resolved = resolve_layers(
                &[layer(ConfigSource::Personal, SettingScope::Global, values)],
                None,
            )
            .unwrap();
            // An unreadable `yolo` falls to the default, which is on.
            assert!(resolved.config.yolo);
            assert!(resolved.config.claude.model.is_none());
            if values.starts_with("context:") {
                assert_eq!(resolved.config.context.docs, ["README.md"]);
            }
        }
        assert!(resolve_layers(
            &[layer(
                ConfigSource::CommandLine,
                SettingScope::Global,
                "future: true"
            )],
            None,
        )
        .is_err());
    }

    #[test]
    fn explicit_null_requires_a_nullable_declaration() {
        for key in ["chrome", "codex.service_tier", "merge_method", "agent"] {
            assert_eq!(super::parse_value(key, "null").unwrap(), Value::Null);
        }
        for key in ["yolo", "land", "context.diff", "agents", "machines", "logs"] {
            assert!(super::parse_value(key, "null").is_err(), "{key}");
        }
    }

    #[test]
    fn claude_model_uses_normal_precedence_without_selecting_a_harness() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let layers = [
            layer(
                ConfigSource::Repository,
                SettingScope::Repository,
                "claude: {model: sonnet}",
            ),
            layer(
                ConfigSource::Personal,
                SettingScope::Global,
                "default_agent: codex\nclaude: {model: opus}",
            ),
        ];
        let resolved = resolve_layers(&layers, None).unwrap();
        assert_eq!(resolved.config.agent().unwrap(), "codex");
        assert_eq!(resolved.config.claude.model.as_deref(), Some("sonnet"));
        assert_eq!(
            resolved.settings["claude.model"].value.as_str(),
            Some("sonnet")
        );
        let mut skill = Skill::named("kickoff");
        skill.agent = Some("claude:fable".into());
        assert_eq!(
            resolve_layers(&layers, Some(&skill))
                .unwrap()
                .config
                .agent()
                .unwrap(),
            "claude:fable"
        );
        assert!(super::parse_value("claude.model", "null").is_ok());
        for invalid in ["''", "' '", "{}"] {
            assert!(
                super::parse_value("claude.model", invalid).is_err(),
                "{invalid}"
            );
        }
    }

    #[test]
    fn codex_service_tier_is_optional_and_typed() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        assert_eq!(
            resolve_layers(&[], None).unwrap().config.codex.service_tier,
            None
        );
        for (value, expected) in [
            ("default", CodexServiceTier::Default),
            ("standard", CodexServiceTier::Default),
            ("priority", CodexServiceTier::Priority),
            ("fast", CodexServiceTier::Priority),
        ] {
            assert!(super::parse_value("codex.service_tier", value).is_ok());
            let resolved = resolve_layers(
                &[layer(
                    ConfigSource::Personal,
                    SettingScope::Global,
                    &format!("codex: {{service_tier: {value}}}"),
                )],
                None,
            )
            .unwrap();
            assert_eq!(resolved.config.codex.service_tier, Some(expected));
        }
        assert!(super::parse_value("codex.service_tier", "null").is_ok());
        for value in ["slow", "true", "42"] {
            assert!(super::parse_value("codex.service_tier", value).is_err());
        }
    }

    #[test]
    fn codex_service_tier_uses_normal_precedence() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let layers = [
            layer(
                ConfigSource::Repository,
                SettingScope::Repository,
                "codex: {service_tier: priority}",
            ),
            layer(
                ConfigSource::Personal,
                SettingScope::Global,
                "codex: {service_tier: standard}",
            ),
            layer(
                ConfigSource::Personal,
                SettingScope::Repository,
                "codex: {service_tier: default}",
            ),
        ];
        for (count, expected) in [
            (1, CodexServiceTier::Priority),
            (2, CodexServiceTier::Priority),
            (3, CodexServiceTier::Default),
        ] {
            assert_eq!(
                resolve_layers(&layers[..count], None)
                    .unwrap()
                    .config
                    .codex
                    .service_tier,
                Some(expected)
            );
        }
        let _environment = crate::config::environment::EnvVarGuard::set(
            "LF_SETTINGS",
            "codex: {service_tier: default}",
        );
        assert_eq!(
            resolve_layers(&layers, None)
                .unwrap()
                .config
                .codex
                .service_tier,
            Some(CodexServiceTier::Default)
        );
        let _cli =
            select_invocation(serde_yaml_ng::from_str("codex: {service_tier: fast}").unwrap());
        assert_eq!(
            resolve_layers(&layers, None)
                .unwrap()
                .config
                .codex
                .service_tier,
            Some(CodexServiceTier::Priority)
        );
    }

    #[test]
    fn choices_precede_fallbacks_before_position_and_target() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let mut skill = occurrence();
        skill.occurrence.as_mut().unwrap().values =
            serde_yaml_ng::from_str("agent: claude:occurrence").unwrap();
        for (key, expected) in [
            ("agent", "claude:occurrence"),
            ("default_agent", "claude:occurrence"),
        ] {
            let personal = layer(
                ConfigSource::Personal,
                SettingScope::Global,
                &format!("skills: {{implement: {{{key}: codex}}}}"),
            );
            let resolved = resolve_layers(&[personal], Some(&skill)).unwrap();
            assert_eq!(resolved.config.agent().unwrap(), expected);
            assert_eq!(resolved.settings["agent"].value.as_str(), Some(expected));
            assert_eq!(
                resolved.settings["agent"].candidates.last().unwrap().key,
                "agent"
            );
        }
        skill.occurrence.as_mut().unwrap().values = Value::Null;
        let personal = layer(
            ConfigSource::Personal,
            SettingScope::Global,
            "skills: {implement: {default_agent: codex}}",
        );
        let repo = layer(
            ConfigSource::Repository,
            SettingScope::Repository,
            "agent: claude",
        );
        assert_eq!(
            resolve_layers(&[personal.clone(), repo], Some(&skill))
                .unwrap()
                .config
                .agent()
                .unwrap(),
            "claude"
        );
        let repo = layer(
            ConfigSource::Repository,
            SettingScope::Repository,
            "graphs: {release: {steps: {write-code: {default_agent: claude}}}}",
        );
        let resolved = resolve_layers(&[personal, repo], Some(&skill)).unwrap();
        assert_eq!(resolved.config.agent().unwrap(), "claude");
        assert!(resolved.config.agent.is_none());
        assert_eq!(
            resolved.settings["agent"].candidates.last().unwrap().key,
            "default_agent"
        );
    }

    #[test]
    fn my_work_inherits_only_file_keys_it_has_neither_set_nor_cleared() {
        use loopflow_model::contract::ConfigValue;
        use loopflow_model::id::WorkId;
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let file = layer(
            ConfigSource::Personal,
            SettingScope::Global,
            "agent: claude\nagents: [claude, pi]\nchrome: true",
        );
        let mut my_work = layer(
            ConfigSource::Personal,
            SettingScope::Global,
            "agent: null\ndefault_agent: codex",
        );
        my_work.path = super::work_locator(&WorkId::personal_root());
        let resolved = resolve_layers(&[file.clone(), my_work.clone()], None).unwrap();
        assert_eq!(
            resolved.config.agent_entries().collect::<Vec<_>>(),
            ["codex", "claude", "pi"]
        );
        assert_eq!(resolved.config.chrome, Some(true));

        my_work.value = serde_yaml_ng::from_str("yolo: null").unwrap();
        let fallback = layer(ConfigSource::Personal, SettingScope::Global, "yolo: false");
        let resolved = resolve_layers(&[fallback, my_work], None).unwrap();
        assert!(resolved.config.yolo);
        assert_eq!(
            resolved.explain("yolo", None).unwrap().layers[1].value,
            ConfigValue::Cleared
        );
    }

    #[test]
    fn my_work_can_clear_a_malformed_global_tracker() {
        use crate::config::{environment::EnvVarGuard, resolved_with_work_settings};
        use loopflow_model::id::WorkId;
        use loopflow_storage::sqlite::WorkSettings;

        let _lock = loopflow_test_support::env_lock().lock().unwrap();
        let home = tempfile::tempdir().unwrap();
        let _home = EnvVarGuard::set("LF_HOME", home.path().to_str().unwrap());
        std::fs::write(home.path().join("config.yaml"), "planning: [broken").unwrap();
        let resolve = |work| resolved_with_work_settings(None, None, work, None).unwrap();
        assert!(resolve(&[]).invalid_tracker);
        let cleared = resolve(&[WorkSettings {
            id: WorkId::personal_root(),
            repository_id: None,
            short_name: None,
            values: Default::default(),
            cleared: vec!["planning".into()],
            local: Default::default(),
            legacy_imported: false,
        }]);
        assert!(!cleared.invalid_tracker);
        assert_eq!(cleared.config.planning_transport(), None);
    }

    #[test]
    fn personal_defaults_yield_to_org_repository_work_and_invocation_in_order() {
        use crate::config::{environment::EnvVarGuard, resolved_with_work_settings};
        use loopflow_model::{durable::RepositoryId, id::WorkId};
        use loopflow_storage::sqlite::WorkSettings;

        let _lock = loopflow_test_support::env_lock().lock().unwrap();
        let home = tempfile::tempdir().unwrap();
        let _home = EnvVarGuard::set("LF_HOME", home.path().to_str().unwrap());
        let repo = loopflow_test_support::TestRepo::new();
        let checkout = Some(repo.path());
        let tokens = |work: &[WorkSettings]| {
            resolved_with_work_settings(checkout, checkout, work, None)
                .unwrap()
                .config
                .summary_tokens
        };
        let stored = |id, repository_id, count: usize| WorkSettings {
            id,
            repository_id,
            short_name: None,
            values: [("summary_tokens".into(), count.into())].into(),
            cleared: vec![],
            local: Default::default(),
            legacy_imported: false,
        };
        let repository = RepositoryId::new();
        let work = [
            stored(WorkId::personal_root(), None, 2),
            stored(WorkId::new(), None, 3),
            stored(WorkId::from(&repository), Some(repository), 5),
        ];
        assert_eq!(tokens(&[]), crate::config::Config::default().summary_tokens);
        std::fs::write(home.path().join("config.yaml"), "summary_tokens: 1").unwrap();
        assert_eq!(tokens(&[]), 1);
        assert_eq!(tokens(&work[..1]), 2);
        assert_eq!(tokens(&work[..2]), 3);
        repo.create_file(".lf/config.yaml", "summary_tokens: 4");
        assert_eq!(tokens(&work[..2]), 4);
        assert_eq!(tokens(&work), 5);
        repo.create_file(".lf/config.local.yaml", "summary_tokens: 6");
        assert_eq!(tokens(&work), 6);
        let _environment = EnvVarGuard::set("LF_SETTINGS", "summary_tokens: 7");
        assert_eq!(tokens(&work), 7);
        let _cli = select_invocation(serde_yaml_ng::from_str("summary_tokens: 8").unwrap());
        assert_eq!(tokens(&work), 8);
    }

    #[test]
    fn fallback_sources_keep_cli_environment_file_scope_and_target_order() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let layers = [
            layer(ConfigSource::Personal, SettingScope::Global,
                "graphs: {release: {steps: {write-code: {default_agent: claude:personal}}}}"),
            layer(ConfigSource::Personal, SettingScope::Global, "default_agent: codex:global"),
            layer(ConfigSource::Personal, SettingScope::Repository, "default_agent: codex:repo"),
            layer(ConfigSource::Personal, SettingScope::Work,
                "default_agent: codex:wave\nskills: {implement: {default_agent: codex:skill}}\ngraphs: {release: {steps: {write-code: {default_agent: codex:step}}}}"),
        ];
        for (count, expected) in [
            (1, "claude:personal"),
            (2, "claude:personal"),
            (3, "codex:repo"),
            (4, "codex:step"),
        ] {
            assert_eq!(
                resolve_layers(&layers[..count], Some(&occurrence()))
                    .unwrap()
                    .config
                    .agent()
                    .unwrap(),
                expected
            );
        }
        let _environment = crate::config::environment::EnvVarGuard::set(
            "LF_SETTINGS",
            "default_agent: claude:environment",
        );
        assert_eq!(
            resolve_layers(&layers, Some(&occurrence()))
                .unwrap()
                .config
                .agent()
                .unwrap(),
            "claude:environment"
        );
        let _cli = select_invocation(serde_yaml_ng::from_str("default_agent: codex:cli").unwrap());
        assert_eq!(
            resolve_layers(&layers, Some(&occurrence()))
                .unwrap()
                .config
                .agent()
                .unwrap(),
            "codex:cli"
        );
        let mut skill = occurrence();
        skill.agent = Some("claude:choice".into());
        assert_eq!(
            resolve_layers(&layers, Some(&skill))
                .unwrap()
                .config
                .agent()
                .unwrap(),
            "claude:choice"
        );
        let _force = select_invocation(serde_yaml_ng::from_str("agent: codex:forced").unwrap());
        assert_eq!(
            resolve_layers(&layers, Some(&skill))
                .unwrap()
                .config
                .agent()
                .unwrap(),
            "codex:forced"
        );
    }

    #[test]
    fn captured_defaults_keep_fallback_meaning_and_explicit_empty_docs() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let captured = r#"{"name":"implement","default_agent":"codex","docs":[]}"#;
        let skill: Skill = serde_json::from_str(captured).unwrap();
        assert!(skill.agent.is_none());
        let saved = serde_json::to_value(&skill).unwrap();
        assert_eq!(saved["default_agent"], "codex");
        let resolved = resolve_layers(
            &[layer(
                ConfigSource::Repository,
                SettingScope::Repository,
                "agent: claude\ndocs: [repo.md]",
            )],
            Some(&skill),
        )
        .unwrap();
        assert_eq!(resolved.config.agent().unwrap(), "claude");
        assert_eq!(skill.docs, Some(vec![]));
        assert_eq!(
            resolve_layers(&[], Some(&skill))
                .unwrap()
                .config
                .agent()
                .unwrap(),
            "codex"
        );
    }

    #[test]
    fn captured_docs_preserve_omission_reset_and_addition() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        for (declaration, expected) in [
            ("", vec!["inherited.md"]),
            (",\"docs\":[]", vec![]),
            (",\"docs\":[\"skill.md\"]", vec!["inherited.md", "skill.md"]),
            (
                ",\"docs\":[\"skill.md\"],\"context\":[\"extra.md\"]",
                vec!["inherited.md", "skill.md", "extra.md"],
            ),
        ] {
            let skill: Skill = serde_json::from_str(&format!(
                "{{\"name\":\"implement\",\"default_agent\":\"codex\"{declaration}}}"
            ))
            .unwrap();
            let saved = serde_json::to_string(&skill).unwrap();
            assert_eq!(serde_json::from_str::<Skill>(&saved).unwrap(), skill);
            assert_eq!(skill.docs.is_none(), declaration.is_empty());
            assert!(!skill.settings.contains_key("docs"));
            let resolved = resolve_layers(
                &[layer(
                    ConfigSource::Builtin,
                    SettingScope::Global,
                    "docs: [inherited.md]",
                )],
                Some(&skill),
            )
            .unwrap();
            assert_eq!(resolved.config.context.docs, expected);
        }
    }

    #[test]
    fn loaded_defaults_remain_builtin_when_selecting_a_skill() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let general = resolve_layers(&[], None).unwrap();
        let mut skill = Skill::named("kickoff");
        skill.agent = Some("claude".into());
        let selected = super::resolve(&general.config, Some(&skill)).unwrap();
        assert_eq!(selected.config.agent().unwrap(), "claude");
        assert_eq!(
            selected.settings["agent"].candidates.last().unwrap().source,
            ConfigSource::Builtin
        );
    }

    #[test]
    fn files_ignore_ineligible_settings_but_keep_applicable_ones() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        {
            let source = ConfigSource::Personal;
            assert!(resolve_layers(
                &[layer(
                    source,
                    SettingScope::Repository,
                    "session: {terminal: ghostty}"
                )],
                None,
            )
            .unwrap()
            .config
            .session
            .terminal
            .is_none());
            assert!(resolve_layers(
                &[layer(
                    source,
                    SettingScope::Work,
                    "planning: {provider: git}"
                )],
                None,
            )
            .is_ok());
            assert!(resolve_layers(
                &[layer(
                    source,
                    SettingScope::Global,
                    "session: {terminal: ghostty}"
                )],
                None,
            )
            .is_ok());
        }
    }

    #[test]
    fn work_position_precedes_target_for_each_preference() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let skill = occurrence();
        let layers = vec![
            layer(ConfigSource::Repository, SettingScope::Work, "agent: claude\nyolo: true"),
            layer(ConfigSource::Personal, SettingScope::Global, "agent: claude\nskills: {implement: {agent: codex, chrome: true}}\ngraphs: {release: {steps: {write-code: {agent: claude:sonnet, chrome: false}}}}"),
            layer(ConfigSource::Personal, SettingScope::Repository, "agent: codex\nyolo: false"),
        ];
        let resolved = resolve_layers(&layers, Some(&skill)).unwrap();
        assert_eq!(resolved.config.agent().unwrap(), "codex");
        assert!(!resolved.config.yolo);
        assert_eq!(resolved.config.chrome, Some(false));
        let source = resolved.settings["agent"].candidates.last().unwrap();
        assert_eq!(source.locator, "Personal/Repository");
        assert_eq!(source.target, super::SettingTarget::General);
        let revealed = resolve_layers(&layers[..2], Some(&skill)).unwrap();
        assert_eq!(revealed.config.agent().unwrap(), "claude");
        assert!(revealed.config.yolo);
    }
    #[test]
    fn cli_overrides_environment_without_exporting_the_selection() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let _guard = crate::config::environment::EnvVarGuard::set(
            crate::config::AGENT_OVERRIDE_ENV,
            "claude",
        );
        let _cli = select_invocation(serde_yaml_ng::from_str("agent: codex\nyolo: false").unwrap());
        let resolved = resolve_layers(&[], Some(&occurrence())).unwrap();
        assert_eq!(resolved.config.agent().unwrap(), "codex");
        let _nested = select_invocation(serde_yaml_ng::from_str("{}").unwrap());
        assert_eq!(
            resolve_layers(&[], None).unwrap().config.agent().unwrap(),
            "codex"
        );
        {
            let _nested =
                select_invocation(serde_yaml_ng::from_str("agent: claude:sonnet").unwrap());
            let selected = resolve_layers(&[], None).unwrap();
            assert_eq!(selected.config.agent().unwrap(), "claude:sonnet");
            assert!(!selected.config.yolo);
        }
        assert_eq!(
            resolve_layers(&[], None).unwrap().config.agent().unwrap(),
            "codex"
        );
        assert_eq!(
            resolved.settings["agent"]
                .candidates
                .last()
                .unwrap()
                .locator,
            "CLI"
        );
        assert_eq!(
            std::env::var(crate::config::AGENT_OVERRIDE_ENV).unwrap(),
            "claude"
        );
    }
    #[test]
    fn empty_lists_reset_additive_values_and_maps_merge_by_key() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let resolved = resolve_layers(
            &[
                layer(
                    ConfigSource::Repository,
                    SettingScope::Repository,
                    "docs: [a.md]\ncontext_budgets: {memory_tokens: 100, memory_bytes: 200}",
                ),
                layer(
                    ConfigSource::Personal,
                    SettingScope::Global,
                    "docs: [b.md]\ncontext_budgets: {memory_tokens: 50}",
                ),
            ],
            None,
        )
        .unwrap();
        assert_eq!(resolved.config.context.docs, ["b.md", "a.md"]);
        assert_eq!(
            resolved.settings["context.budgets.memory_tokens"].value,
            Value::from(100)
        );
        assert_eq!(
            resolved.settings["context.budgets.memory_bytes"].value,
            Value::from(200)
        );
        let mut layers = resolved.config.setting_layers.unwrap();
        layers.push(layer(
            ConfigSource::Personal,
            SettingScope::Repository,
            "docs: []",
        ));
        assert!(resolve_layers(&layers, None)
            .unwrap()
            .config
            .context
            .docs
            .is_empty());
    }
    #[test]
    fn diff_hidden_adds_every_layer_and_diff_groups_take_the_nearest_list_whole() {
        use super::super::catalog::{DiffGroup, DiffPathGroup, DiffRestGroup};
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let builtin = resolve_layers(&[], None).unwrap().config;
        assert!(builtin.diff_hidden.is_empty());
        let titles = |groups: &[DiffGroup]| -> Vec<String> {
            groups
                .iter()
                .map(|group| match group {
                    DiffGroup::Paths(group) => group.title.clone(),
                    DiffGroup::Rest(group) => format!("rest: {:?}", group.rest),
                })
                .collect()
        };
        assert_eq!(
            titles(&builtin.diff_groups),
            [
                "Docs",
                "Data model",
                "rest: Some(\"Everything else\")",
                "Tests",
                "Generated and lock files"
            ]
        );

        let resolved = resolve_layers(
            &[
                layer(
                    ConfigSource::Repository,
                    SettingScope::Repository,
                    "diff_hidden: [vendor/]\ndiff_groups: [{title: Model, paths: [model/]}, {rest: null}]",
                ),
                layer(
                    ConfigSource::Personal,
                    SettingScope::Repository,
                    "diff_hidden: [tests/]\ndiff_groups: [{rest: Rest}, {title: Mine, paths: [\"*.rs\"]}]",
                ),
            ],
            None,
        )
        .unwrap()
        .config;
        assert_eq!(resolved.diff_hidden, ["vendor/", "tests/"]);
        assert_eq!(
            resolved.diff_groups,
            [
                DiffGroup::Rest(DiffRestGroup {
                    rest: Some("Rest".into())
                }),
                DiffGroup::Paths(DiffPathGroup {
                    title: "Mine".into(),
                    paths: vec!["*.rs".into()]
                }),
            ]
        );
        assert!(super::parse_value("diff_groups", "[{rest: null}]").is_ok());
        assert!(super::parse_value("diff_groups", "[{}]").is_err());
        assert!(super::parse_value("diff_groups", "[{title: A, paths: [a/], rest: x}]").is_err());
    }
    #[test]
    fn typed_values_reject_unknown_keys_and_wrong_types() {
        for (key, value) in [
            ("graphs.release.steps.write-code.yolo", "false"),
            ("skills.implement.context.docs", "[]"),
            ("graphs.release.steps.write-code.default_agent", "codex"),
            ("automation.retries", "3"),
            ("planning", "{provider: git, shared: main}"),
        ] {
            assert!(super::parse_value(key, value).is_ok(), "{key}");
        }
        for (key, value) in [
            ("skills.implement.planning", "{}"),
            ("yolo", "perhaps"),
            ("agent", "Explore"),
            ("default_agent", "Explore"),
            ("missing", "false"),
            ("release.targets.cli.verify", "[cargo test]"),
            ("context.budgets.memory_tokens", "0"),
            ("session", "{unknown: true}"),
        ] {
            assert!(super::parse_value(key, value).is_err(), "{key}");
        }
    }
    #[test]
    fn composed_occurrences_keep_their_settings_and_match_launch_preparation() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let home = tempfile::tempdir().unwrap();
        let _home =
            crate::config::environment::EnvVarGuard::set("LF_HOME", home.path().to_str().unwrap());
        let repo = loopflow_test_support::TestRepo::new();
        repo.create_file(
            ".lf/skills/probe.md",
            "---\nagent: claude\nchrome: true\n---\nProbe.",
        );
        repo.create_file(
            ".lf/graphs/release.yaml",
            "- step: {name: probe, id: write-code}\n- step: {name: probe, id: check-code}\n",
        );
        repo.create_file(
            ".lf/graphs/outer.yaml",
            "- graph: release\n- graph: release\n",
        );
        std::fs::write(crate::config::files::private_file(repo.path()).unwrap().path, "skills: {probe: {agent: codex, chrome: true}}\ngraphs: {release: {steps: {write-code: {agent: claude:sonnet, chrome: false}}}}\n").unwrap();
        let config = crate::config::load_config(Some(repo.path()))
            .unwrap()
            .unwrap();
        let graph = crate::graph::load_authored_graph("outer", repo.path()).unwrap();
        let steps = crate::graph::compile_graph(&graph, repo.path()).unwrap();
        assert_eq!(steps.len(), 4);
        for (index, step) in steps.iter().enumerate() {
            let crate::graph::ConcreteStep::Skill(step) = step else {
                panic!("agent step")
            };
            let expected = if index % 2 == 0 {
                "claude:sonnet"
            } else {
                "codex"
            };
            let skill = step.skill.resolved().unwrap();
            let inspected = super::resolve(&config, Some(&skill)).unwrap();
            assert_eq!(inspected.config.agent().unwrap(), expected);
            let prepared = crate::prompt::process::preview_process_prompt(
                &config,
                crate::prompt::process::ProcessPromptInput {
                    repo_root: repo.path().to_owned(),
                    resolved_skill: Some(skill),
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(prepared.config.agent.to_string(), expected);
            assert_eq!(prepared.config.chrome, Some(index % 2 != 0));
        }
        repo.create_file(
            ".lf/graphs/invalid.yaml",
            "- step: {name: probe, id: same}\n- step: {name: probe, id: same}\n",
        );
        let invalid = crate::graph::load_authored_graph("invalid", repo.path()).unwrap();
        assert!(crate::graph::compile_graph(&invalid, repo.path()).is_err());
    }

    #[test]
    fn bare_graph_references_keep_skill_defaults_at_their_own_source() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let home = tempfile::tempdir().unwrap();
        let _home =
            crate::config::environment::EnvVarGuard::set("LF_HOME", home.path().to_str().unwrap());
        let repo = loopflow_test_support::TestRepo::new();
        repo.create_file(".lf/config.yaml", "agent: codex\n");
        repo.create_file(".lf/graphs/probe.yaml", "- ci-fix\n- step: ci-fix\n");
        let config = crate::config::load_config(Some(repo.path()))
            .unwrap()
            .unwrap();
        let graph = crate::graph::load_authored_graph("probe", repo.path()).unwrap();
        for step in crate::graph::compile_graph(&graph, repo.path()).unwrap() {
            let crate::graph::ConcreteStep::Skill(step) = step else {
                panic!("agent step")
            };
            let resolved = super::resolve(&config, Some(&step.skill.resolved().unwrap())).unwrap();
            assert_eq!(resolved.config.agent().unwrap(), "codex");
            assert_eq!(
                resolved.settings["context.diff_files"]
                    .candidates
                    .last()
                    .unwrap()
                    .target,
                super::SettingTarget::Skill {
                    name: "ci-fix".into()
                }
            );
            assert_eq!(
                resolved.settings["agent"].candidates.last().unwrap().source,
                ConfigSource::Repository
            );
        }
    }

    #[test]
    fn valid_file_validates_with_one_config_deserialization() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let mut value: Value = serde_yaml_ng::from_str(
            "agent: claude\n\
             yolo: false\n\
             chrome: true\n\
             stream: dev\n\
             merge_method: squash\n\
             branch_names: {schema: '{name}'}\n",
        )
        .unwrap();
        let before = super::CONFIG_DESERIALIZATIONS.load(std::sync::atomic::Ordering::Relaxed);
        super::filter_file_preferences(
            &mut value,
            std::path::Path::new("config.yaml"),
            ConfigSource::Personal,
            SettingScope::Global,
        );
        let after = super::CONFIG_DESERIALIZATIONS.load(std::sync::atomic::Ordering::Relaxed);
        assert_eq!(
            after - before,
            1,
            "a valid file with 6 keys must deserialize Config exactly once"
        );
        assert_eq!(value["agent"], Value::from("claude"));
        assert_eq!(value["stream"], Value::from("dev"));
    }

    #[test]
    fn invalid_stream_or_agent_is_dropped_while_keeping_valid_neighbours() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let mut value: Value = serde_yaml_ng::from_str(
            "agent: claude\n\
             stream: bogus\n\
             unknown_key: 123\n\
             yolo: false\n",
        )
        .unwrap();
        super::filter_file_preferences(
            &mut value,
            std::path::Path::new("config.yaml"),
            ConfigSource::Personal,
            SettingScope::Global,
        );
        assert_eq!(value["agent"], Value::from("claude"));
        assert_eq!(value["yolo"], Value::from(false));
        assert!(value.get("stream").is_none());
        assert!(value.get("unknown_key").is_none());

        let mut bad_agent: Value = serde_yaml_ng::from_str(
            "agent: nonexistent_harness\n\
             yolo: false\n",
        )
        .unwrap();
        super::filter_file_preferences(
            &mut bad_agent,
            std::path::Path::new("config.yaml"),
            ConfigSource::Personal,
            SettingScope::Global,
        );
        assert!(bad_agent.get("agent").is_none());
        assert_eq!(bad_agent["yolo"], Value::from(false));
    }
}
