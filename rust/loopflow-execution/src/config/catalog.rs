//! The executable catalogue of LF preferences. Native provider settings and live
//! Work records belong to their domain owners, not this namespace.
use crate::prompt::context_budget::BudgetKey;
use serde::{Deserialize, Serialize};
use serde_yaml_ng::Value;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use super::settings::SettingScope;
use super::{
    placement, AutomationConfig, ConfigDeclarations, ConfigSource, LogConfig, MergeMethod,
    SessionConfig, SummaryConfig, TrackerConfig, UserConfig,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Applicability {
    Launch,
    General,
    Repository,
    Personal,
    PersonalScoped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Combination {
    Replace,
    AppendReset,
    Merge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Portability {
    Portable,
    HostLocal,
    ReferencedAssets,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Lifecycle {
    NextRead,
    NextLaunch,
    DomainAction,
    Inactive,
}

/// Display order and feature ownership, independent of settings precedence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, schemars::JsonSchema)]
pub enum Category {
    #[serde(rename = "Agents and context")]
    Agents,
    Machines,
    Accounts,
    Desktop,
    Planning,
    Release,
    Loopflow,
}

impl Category {
    pub fn title(self) -> &'static str {
        match self {
            Self::Agents => "Agents and context",
            Self::Machines => "Machines",
            Self::Accounts => "Accounts",
            Self::Desktop => "Desktop",
            Self::Planning => "Planning",
            Self::Release => "Release",
            Self::Loopflow => "Loopflow",
        }
    }
}

/// One typed setting. `key` is its typed path, the layout `Config` and the
/// files resolve; the wire and `lf config catalog` show its canonical key on
/// its primitive and the shorthands `config::keys` accepts for it.
#[derive(Debug)]
pub struct Definition {
    pub key: &'static str,
    pub category: Category,
    pub schema: fn() -> schemars::Schema,
    pub default: &'static str,
    pub applicability: Applicability,
    pub combination: Combination,
    pub portability: Portability,
    pub lifecycle: Lifecycle,
    pub description: &'static str,
    /// What an unset value means when the catalogue default is null and
    /// something outside the files decides (`~/src`, Git's user.name).
    pub unset: Option<&'static str>,
}

/// What one [`Definition`] prints: its serialization and its schema.
#[derive(Serialize, schemars::JsonSchema)]
struct DefinitionRow {
    key: String,
    shorthands: Vec<String>,
    category: Category,
    schema: schemars::Schema,
    default: &'static str,
    applicability: Applicability,
    combination: Combination,
    portability: Portability,
    lifecycle: Lifecycle,
    description: &'static str,
    unset: Option<&'static str>,
}

impl Serialize for Definition {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        DefinitionRow {
            key: self.canonical_key(),
            shorthands: self.shorthands(),
            category: self.category,
            schema: (self.schema)(),
            default: self.default,
            applicability: self.applicability,
            combination: self.combination,
            portability: self.portability,
            lifecycle: self.lifecycle,
            description: self.description,
            unset: self.unset,
        }
        .serialize(serializer)
    }
}

impl schemars::JsonSchema for Definition {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Definition".into()
    }
    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        DefinitionRow::json_schema(generator)
    }
}

impl Definition {
    pub fn canonical_key(&self) -> String {
        super::keys::canonical_key(self.key)
    }

    pub fn shorthands(&self) -> Vec<String> {
        super::keys::shorthands(self.key)
    }

    pub fn applies(&self, layer: ConfigSource, scope: SettingScope, targeted: bool) -> bool {
        (!targeted || self.applicability == Applicability::Launch)
            && match self.applicability {
                Applicability::Personal => {
                    scope == SettingScope::Global && !matches!(layer, ConfigSource::Repository)
                }
                Applicability::PersonalScoped => !matches!(layer, ConfigSource::Repository),
                Applicability::Repository => scope != SettingScope::Work,
                _ => true,
            }
    }

    pub fn accepts(&self, path: &[&str]) -> bool {
        // A dotted YAML key (`scratch.backup: true`) is one path part shorter
        // than the setting it spells; it is not a known structure.
        let Some(fields) = path.get(self.key.split('.').count()..) else {
            return false;
        };
        if fields.is_empty() {
            return true;
        }
        let schema = (self.schema)().to_value();
        if self.key == "planning" {
            // Validation here receives the released, internally tagged path.
            return fields == ["provider"]
                || ["linear", "asana", "git"]
                    .iter()
                    .any(|tag| schema_path(&schema, &schema, &[&[*tag][..], fields].concat()));
        }
        schema_path(&schema, &schema, fields)
    }
}

pub(crate) fn tracker_field(fields: &[&str]) -> bool {
    let schema = schemars::schema_for!(TrackerConfig).to_value();
    schema_path(&schema, &schema, fields)
}

fn schema_path(root: &serde_json::Value, node: &serde_json::Value, path: &[&str]) -> bool {
    if path.is_empty() {
        return true;
    }
    if let Some(reference) = node.get("$ref").and_then(serde_json::Value::as_str) {
        return reference
            .strip_prefix('#')
            .and_then(|reference| root.pointer(reference))
            .is_some_and(|node| schema_path(root, node, path));
    }
    if let Some(child) = node
        .get("properties")
        .and_then(|properties| properties.get(path[0]))
    {
        return schema_path(root, child, &path[1..]);
    }
    if let Some(child) = node
        .get("additionalProperties")
        .filter(|value| value.is_object())
    {
        return schema_path(root, child, &path[1..]);
    }
    ["anyOf", "oneOf", "allOf"].iter().any(|key| {
        node.get(key)
            .and_then(serde_json::Value::as_array)
            .is_some_and(|variants| {
                variants
                    .iter()
                    .any(|variant| schema_path(root, variant, path))
            })
    })
}

macro_rules! definitions {
    (@unset) => { None };
    (@unset $unset:literal) => { Some($unset) };
    ($(#[$struct_attribute:meta])* $name:ident, $table:ident, $prefix:literal, {$( $(#[$extra_attribute:meta])* $extra:ident: $extra_type:ty = $extra_default:expr;)*}; $( $(#[$attribute:meta])* $key:ident: $ty:ty = $default:literal, $scope:ident, $combine:ident, $portable:ident, $lifecycle:ident, $category:ident, $description:literal $(, unset $unset:literal)?;)*) => {
        /// Typed effective preferences. Authored declarations retain omission separately.
        #[derive(Debug, Clone, Serialize, Deserialize)]
        #[serde(default, deny_unknown_fields)]
        $(#[$struct_attribute])*
        pub struct $name {
            $( $(#[$attribute])* pub $key: $ty,)*
            $( $(#[$extra_attribute])* pub $extra: $extra_type,)*
        }
        impl Default for $name {
            fn default() -> Self {
                Self {
                    $($key: serde_yaml_ng::from_str::<$ty>($default).expect("typed catalogue default"),)*
                    $($extra: $extra_default,)*
                }
            }
        }
        pub static $table: &[Definition] = &[$(Definition {
            key: concat!($prefix, stringify!($key)), schema: || schemars::schema_for!($ty), default: $default,
            category: Category::$category,
            applicability: Applicability::$scope, combination: Combination::$combine,
            portability: Portability::$portable, lifecycle: Lifecycle::$lifecycle, description: $description,
            unset: definitions!(@unset $($unset)?),
        }),*];
    };
}

definitions! {
    #[derive(schemars::JsonSchema)]
    ContextConfig, CONTEXT_DEFINITIONS, "context.", {};
    docs: Vec<String> = "[]", Launch, AppendReset, ReferencedAssets, NextLaunch, Agents, "Additional documentation; [] clears earlier contributions";
    exclude: Vec<String> = "[]", Launch, AppendReset, Portable, NextLaunch, Agents, "Exclude matching context paths";
    diff: bool = "false", Launch, Replace, Portable, NextLaunch, Agents, "Include the branch diff";
    diff_files: bool = "false", Launch, Replace, Portable, NextLaunch, Agents, "Include full requested file contents";
    paste: bool = "false", Launch, Replace, HostLocal, NextLaunch, Agents, "Include this host's clipboard";
    budgets: BTreeMap<BudgetKey, usize> = "{}", Launch, Merge, Portable, NextRead, Agents, "Positive context size targets";
}

definitions! {
    #[derive(schemars::JsonSchema)]
    ClaudeConfig, CLAUDE_DEFINITIONS, "claude.", {};
    model: Option<String> = "null", Launch, Replace, Portable, NextLaunch, Agents, "Starting model for bare claude; explicit harness:model selections win, and unset inherits Claude configuration", unset "Claude's own setting";
}

definitions! {
    #[derive(schemars::JsonSchema)]
    CodexConfig, CODEX_DEFINITIONS, "codex.", {};
    service_tier: Option<super::CodexServiceTier> = "null", Launch, Replace, Portable, NextLaunch, Agents, "Codex launch tier: default (standard) or priority (fast); unset inherits provider configuration", unset "Codex's own setting";
}

definitions! {
    #[derive(schemars::JsonSchema)]
    ForwardConfig, FORWARD_DEFINITIONS, "forward.", {};
    env: Vec<String> = "[]", Personal, AppendReset, HostLocal, NextLaunch, Machines, "Environment variables a remote launch carries from this Machine's environment or Doppler; lf does not interpret them";
    files: Vec<String> = "[]", Personal, AppendReset, HostLocal, NextLaunch, Machines, "Home-relative files a remote launch copies to the same path when the destination has none";
    agent: Vec<String> = "[]", Personal, AppendReset, HostLocal, NextLaunch, Machines, "Saved Machines (label or ID) that `lf --machine` reaches with this Machine's SSH agent forwarded";
}

definitions! {
    #[derive(schemars::JsonSchema)]
    ScratchConfig, SCRATCH_DEFINITIONS, "scratch.", {};
    backup: bool = "false", PersonalScoped, Replace, HostLocal, DomainAction, Loopflow, "Back up untracked checkout notes to origin when Loopflow pushes the branch";
}

/// One heading of a Task's Diff: the files a path pattern matches, or the
/// files no group matches (`- rest: Everything else`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum DiffGroup {
    Paths(DiffPathGroup),
    Rest(DiffRestGroup),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DiffPathGroup {
    pub title: String,
    /// Matched against `/` + the file's path, ignoring case: contained
    /// anywhere, or at the end when the pattern starts with `*`.
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DiffRestGroup {
    /// The heading; `- rest:` alone takes Desktop's.
    #[serde(deserialize_with = "Option::deserialize")]
    pub rest: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum LandMethod {
    Gh,
    Local,
}

definitions! {
    Config, DEFINITIONS, "", {
        skills: BTreeMap<String, Value> = BTreeMap::new();
        graphs: BTreeMap<String, Value> = BTreeMap::new();
        #[serde(skip)] setting_layers: Option<Vec<ConfigDeclarations>> = None;
        #[serde(skip)] context_budget_sources: BTreeMap<BudgetKey, String> = BTreeMap::new();
    };
    agent: Option<String> = "null", Launch, Replace, Portable, NextLaunch, Agents, "Harness[:model] choice; every choice precedes every fallback", unset "Use starting preference";
    default_agent: Option<String> = "null", Launch, Replace, Portable, NextLaunch, Agents, "Harness[:model] tried first when no applicable agent choice exists; the rest of agents stays behind it", unset "First in fallback order";
    agents: Vec<String> = "[]", Launch, Replace, Portable, NextLaunch, Agents, "Ordered harness[:model] entries Loopflow may pick; headless work refused by a usage limit moves to the next";
    context: ContextConfig = "{}", Launch, Merge, Portable, NextLaunch, Agents, "Files and other inputs supplied to the agent";
    yolo: bool = "true", Launch, Replace, Portable, NextLaunch, Agents, "Agents act without asking permission; false keeps the vendor's own prompts in conversations you attend. Unattended runs never ask. Pi keeps its own tool policy";
    chrome: Option<bool> = "true", Launch, Replace, HostLocal, NextLaunch, Agents, "Claude Chrome integration; on by default, false turns it off; Codex, OpenCode, Pi and Antigravity have no equivalent";
    codex: CodexConfig = "{}", Launch, Merge, Portable, NextLaunch, Agents, "Codex launch preferences; omitted values inherit provider configuration";
    claude: ClaudeConfig = "{}", Launch, Merge, Portable, NextLaunch, Agents, "Claude launch preferences; omitted values inherit provider configuration";
    isolate: bool = "false", Launch, Replace, Portable, Inactive, Agents, "Ignored: every launch runs in the provider's shared home; kept readable for the released lf until Task e1f359";
    summaries: Vec<SummaryConfig> = "[]", Launch, AppendReset, ReferencedAssets, Inactive, Agents, "Parsed summary requests; no runtime consumer";
    summary_tokens: usize = "5000", Launch, Replace, Portable, Inactive, Agents, "Parsed summary budget; no runtime consumer";
    #[serde(alias = "workflow")]
    graph: Option<String> = "null", General, Replace, Portable, NextLaunch, Agents, "Graph new Tasks take up";
    auto: Option<super::AutoDefault> = "null", General, Replace, Portable, NextLaunch, Agents, "on: a Task turns auto on as it takes up its Graph, unless someone set it first", unset "Off";
    supported_harnesses: Vec<String> = "[]", General, AppendReset, Portable, NextRead, Agents, "Harnesses offered by model selection";
    rollover_tokens: u64 = "150000", General, Replace, Portable, NextRead, Agents, "Minimum peak request size for a cold Session to start a fresh thread; 0 disables rollover";
    rollover_idle_seconds: u64 = "1800", General, Replace, Portable, NextRead, Agents, "Minimum seconds idle before a large Session thread is eligible for rollover";
    automation: AutomationConfig = "{retries: 1}", General, Merge, Portable, NextRead, Agents, "Automatic retry count";
    pools: BTreeMap<String, placement::PoolDeclaration> = "{}", Personal, Merge, HostLocal, NextLaunch, Machines, "Local pools accepting new work; held work stays";
    forward: ForwardConfig = "{}", Personal, Merge, HostLocal, NextLaunch, Machines, "What a remote launch carries from this Machine";
    ondemands: BTreeMap<String, placement::OnDemandDeclaration> = "{}", Personal, Replace, HostLocal, NextLaunch, Machines, "Local rental templates and admission limits; active rentals keep their admitted budget";
    machine: placement::Placement = "{}", PersonalScoped, Merge, Portable, NextLaunch, Machines, "Preferred durable Machine IDs or local capacity; existing Task assignments survive";
    machines: BTreeMap<String, placement::MachineDeclaration> = "{}", Personal, Merge, Portable, NextRead, Machines, "Aliases for durable Machine identities";
    connections: HashMap<loopflow_model::durable::MachineId, String> = "{}", Personal, Merge, HostLocal, NextRead, Machines, "This host's connection address for each durable Machine ID";
    hub: Option<loopflow_model::durable::MachineId> = "null", Personal, Replace, HostLocal, NextRead, Machines, "The Machine that orders this Machine's plan. Unset uses this Machine as its own hub.", unset "This Machine";
    approvers: BTreeMap<String, placement::Approver> = "{}", Personal, Merge, HostLocal, DomainAction, Accounts, "Where `lf machine auth login` sends each provider's approval page: a Chrome profile or a command; unset opens the default browser";
    repo_root: Option<PathBuf> = "null", Personal, Replace, HostLocal, NextRead, Desktop, "Local repository discovery directory", unset "~/src";
    workspaces_dir: Option<PathBuf> = "null", Personal, Replace, HostLocal, NextRead, Desktop, "Directory for new managed worktrees", unset "~/.lf/workspaces";
    theme: Option<String> = "null", Personal, Replace, ReferencedAssets, NextRead, Desktop, "Appearance theme or light:name,dark:name pair";
    repositories: Option<crate::repository::selection::Selection> = "null", Personal, Replace, HostLocal, NextRead, Desktop, "Repository selection";
    diff_hidden: Vec<String> = "[]", Repository, AppendReset, Portable, NextRead, Desktop, "Path patterns a Task's Diff leaves out; every layer adds, [] clears lower ones";
    diff_groups: Vec<DiffGroup> = r#"[{title: Docs, paths: ["*.md", "*.mdx", "*.rst", "*.txt", "*.adoc", /docs/]}, {title: Data model, paths: [/migrations/, "*.sql", schema, /models/, "*.proto", dto]}, {rest: Everything else}, {title: Tests, paths: [/test/, tests/, /__tests__/, /spec/, /fixtures/, /test_, _test., .test., .spec., tests.]}, {title: Generated and lock files, paths: ["*.lock", "*.snap", "*.pbxproj", "-lock.json", .lock.json, .min., /generated/, /__generated__/, /__snapshots__/, /vendor/]}]"#, Repository, Replace, Portable, NextRead, Desktop, "Ordered headings for a Task's Diff; a file goes to the first group a path pattern matches, and to rest when none does";
    planning: Option<TrackerConfig> = "null", Repository, Replace, Portable, DomainAction, Planning, "Repository tracker and its settings";
    land: LandMethod = "gh", Repository, Replace, Portable, DomainAction, Release, "Landing strategy: gh or local";
    merge_method: Option<MergeMethod> = "null", Repository, Replace, Portable, DomainAction, Release, "Preferred allowed merge method", unset "Squash when GitHub allows it";
    pr: bool = "false", Repository, Replace, Portable, DomainAction, Release, "Create a pull request after pushing";
    scratch: ScratchConfig = "{}", PersonalScoped, Merge, HostLocal, DomainAction, Loopflow, "Checkout working notes";
    user: UserConfig = "{}", Personal, Merge, Portable, NextRead, Loopflow, "Display name; never an ownership credential", unset "Git's user.name";
    session: SessionConfig = "{}", Personal, Merge, HostLocal, NextRead, Loopflow, "Terminal and idle Session lifetime";
    stream: Option<String> = "null", Personal, Replace, HostLocal, DomainAction, Loopflow, "This Machine’s installation release stream", unset "stable";
    history: HistoryConfig = "{}", Personal, Merge, HostLocal, NextRead, Loopflow, "Loopflow history on this Machine";
    logs: LogConfig = "{linear_requests: false}", Personal, Merge, HostLocal, NextRead, Loopflow, "Local diagnostic logging";
}

pub static MACHINE_DEFINITIONS: &[Definition] = &[
    Definition {
        key: "machine.tasks",
        schema: || schemars::schema_for!(Option<String>),
        default: "null",
        category: Category::Machines,
        applicability: Applicability::PersonalScoped,
        combination: Combination::Replace,
        portability: Portability::Portable,
        lifecycle: Lifecycle::NextLaunch,
        description: "Preferred durable Machine ID for new Tasks",
        unset: None,
    },
    Definition {
        key: "machine.session",
        schema: || schemars::schema_for!(Option<String>),
        default: "null",
        category: Category::Machines,
        applicability: Applicability::PersonalScoped,
        combination: Combination::Replace,
        portability: Portability::Portable,
        lifecycle: Lifecycle::NextLaunch,
        description: "Preferred durable Machine ID for new Sessions",
        unset: None,
    },
    Definition {
        key: "machine.capacity",
        schema: || schemars::schema_for!(Option<String>),
        default: "null",
        category: Category::Machines,
        applicability: Applicability::PersonalScoped,
        combination: Combination::Replace,
        portability: Portability::Portable,
        lifecycle: Lifecycle::NextLaunch,
        description: "Preferred local pool or on-demand capacity name for new Tasks",
        unset: None,
    },
    Definition {
        key: "machine.jobs",
        schema: || schemars::schema_for!(Option<usize>),
        default: "null",
        category: Category::Machines,
        applicability: Applicability::Personal,
        combination: Combination::Replace,
        portability: Portability::HostLocal,
        lifecycle: Lifecycle::NextLaunch,
        description:
            "Build job cap per Graph step on this Machine; unset divides cores across running steps",
        unset: Some("Automatic"),
    },
    Definition {
        key: "machine.public",
        schema: || schemars::schema_for!(Option<String>),
        default: "null",
        category: Category::Machines,
        applicability: Applicability::Personal,
        combination: Combination::Replace,
        portability: Portability::HostLocal,
        lifecycle: Lifecycle::NextRead,
        description:
            "Name teammates see on this Machine's ownership entries; unset keeps it private",
        unset: Some("Private"),
    },
];

#[derive(schemars::JsonSchema, Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HistoryConfig {
    pub retention_days: u32,
}

impl Default for HistoryConfig {
    fn default() -> Self {
        Self {
            retention_days: loopflow_storage::sqlite::retention::DEFAULT_HISTORY_DAYS,
        }
    }
}

static HISTORY_DEFINITIONS: &[Definition] = &[Definition {
    key: "history.retention_days",
    schema: || schemars::schema_for!(u32),
    default: "90",
    category: Category::Loopflow,
    applicability: Applicability::Personal,
    combination: Combination::Replace,
    portability: Portability::HostLocal,
    lifecycle: Lifecycle::NextRead,
    description: "Days to keep Loopflow's own history and captures. Zero keeps them forever. Turns are permanent.",
    unset: None,
}];

static SESSION_DEFINITIONS: &[Definition] = &[
    Definition {
        key: "session.idle_shutdown_seconds",
        schema: || schemars::schema_for!(u64),
        default: "1800",
        category: Category::Loopflow,
        applicability: Applicability::Personal,
        combination: Combination::Replace,
        portability: Portability::HostLocal,
        lifecycle: Lifecycle::NextRead,
        description: "Seconds before an unviewed idle managed Session stops; 0 disables",
        unset: None,
    },
    Definition {
        key: "session.max_resident",
        schema: || schemars::schema_for!(Option<usize>),
        default: "null",
        category: Category::Loopflow,
        applicability: Applicability::Personal,
        combination: Combination::Replace,
        portability: Portability::HostLocal,
        lifecycle: Lifecycle::NextRead,
        description: "Maximum resident managed Sessions, stopping oldest idle Sessions first",
        unset: Some("Uncapped"),
    },
];

fn all_definitions() -> impl Iterator<Item = &'static Definition> {
    DEFINITIONS
        .iter()
        .chain(CONTEXT_DEFINITIONS)
        .chain(FORWARD_DEFINITIONS)
        .chain(CODEX_DEFINITIONS)
        .chain(CLAUDE_DEFINITIONS)
        .chain(MACHINE_DEFINITIONS)
        .chain(SCRATCH_DEFINITIONS)
        .chain(HISTORY_DEFINITIONS)
        .chain(SESSION_DEFINITIONS)
}

pub(super) fn has_child_settings(key: &str) -> bool {
    all_definitions().any(|child| {
        child
            .key
            .strip_prefix(key)
            .is_some_and(|rest| rest.starts_with('.'))
    })
}

/// The definition owning `key`, in any spelling `config::keys` accepts.
pub fn definition(key: &str) -> Option<&'static Definition> {
    let key = &super::keys::typed_key(key);
    all_definitions()
        .filter(|definition| {
            key == definition.key
                || key
                    .strip_prefix(definition.key)
                    .is_some_and(|rest| rest.starts_with('.'))
        })
        .max_by_key(|definition| definition.key.len())
}

/// Every setting at its built-in default. Validation asks for this once per
/// value it checks, so the tree is parsed from the catalogue once per process.
pub fn defaults() -> Value {
    static DEFAULTS: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
    DEFAULTS
        .get_or_init(|| {
            let mut values = Value::Mapping(Default::default());
            for definition in all_definitions() {
                super::settings::insert(
                    &mut values,
                    &definition.key.split('.').collect::<Vec<_>>(),
                    serde_yaml_ng::from_str(definition.default)
                        .expect("catalogue default is valid YAML"),
                );
            }
            values
        })
        .clone()
}

/// Full paths and their own policies, grouped for CLI and Desktop browsing.
pub fn definitions() -> Vec<&'static Definition> {
    let mut definitions: Vec<_> = all_definitions().collect();
    definitions.sort_by_key(|definition| definition.category);
    definitions
}

#[cfg(test)]
mod tests {
    use super::{definitions, Portability};

    #[test]
    fn host_local_setting_predicate_matches_catalog_portability() {
        for definition in definitions() {
            let expected = definition.portability == Portability::HostLocal;
            let canonical = definition.canonical_key();
            for key in std::iter::once(definition.key.to_owned())
                .chain(std::iter::once(canonical))
                .chain(definition.shorthands())
            {
                assert_eq!(
                    loopflow_model::plan::host_local_setting(&key),
                    expected,
                    "host_local_setting({key:?}) disagrees with catalog {:?}",
                    definition.portability
                );
                for scoped in [
                    format!("skills.implement.{key}"),
                    format!("graphs.code.steps.review.{key}"),
                ] {
                    assert_eq!(
                        loopflow_model::plan::host_local_setting(&scoped),
                        expected,
                        "host_local_setting({scoped:?}) disagrees with catalog {:?}",
                        definition.portability
                    );
                }
            }
        }
    }
}
