mod captured;
pub use captured::CapturedSkill;
pub mod compiled;
pub mod instructions;
pub mod output;
pub mod runner;
pub mod transitions;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_yaml_ng::Value;

use crate::config::settings::OccurrenceSettings;
use crate::definition::{DefinitionKind, Target};
use crate::error::LoadError;
use crate::skills::catalog::{SkillCatalog, SkillOrigin};
use loopflow_definitions::name::resolve_name;

/// Wrap a launch in the private CLI grammar for captured input and structured output.
pub fn step_command(
    skill_input: Option<&Path>,
    output_schema: Option<&serde_json::Value>,
    command: impl IntoIterator<Item = String>,
) -> Vec<String> {
    let mut argv = vec!["__step".to_owned()];
    if let Some(path) = skill_input {
        argv.extend(["--skill-input".into(), path.to_string_lossy().into_owned()]);
    }
    if let Some(schema) = output_schema {
        argv.extend(["--output-schema".into(), schema.to_string()]);
    }
    argv.push("--".into());
    argv.extend(command);
    argv
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Skill {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<SkillOrigin>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub occurrence: Option<Box<OccurrenceSettings>>,
    #[serde(default, flatten)]
    pub settings: BTreeMap<String, Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action_style: Option<String>,
    /// Omitted docs inherit; an explicit empty list resets lower-priority docs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub docs: Option<Vec<String>>,
    pub content: String,
}

impl Skill {
    pub fn source_text(&self) -> String {
        let body = &self.content;
        match self
            .source
            .as_ref()
            .and_then(|source| source.frontmatter.as_ref())
        {
            Some(frontmatter) => format!("---{frontmatter}---\n{body}"),
            None => body.to_string(),
        }
    }

    /// Which text this is: the SHA-256 of the resolved source, so runs of one
    /// skill group by the version they ran.
    pub fn version(&self) -> String {
        use sha2::{Digest, Sha256};
        hex::encode(Sha256::digest(self.source_text()))
    }

    pub(crate) fn apply_occurrence_style(&mut self) {
        if let Some(style) = self
            .occurrence
            .as_deref()
            .and_then(OccurrenceSettings::action_style)
        {
            self.action_style = Some(style.to_owned());
        }
    }

    #[cfg(test)]
    pub fn named(name: &str) -> Self {
        Self {
            name: name.to_string(),
            source: None,
            agent: None,
            occurrence: None,
            settings: BTreeMap::new(),
            action_style: None,
            docs: None,
            content: String::new(),
        }
    }
}

fn validate_step_settings(id: Option<&str>) -> Result<(), LoadError> {
    if id.is_some_and(|id| id.trim().is_empty()) {
        return Err(LoadError::InvalidGraph(
            "step id cannot be empty".to_string(),
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillReference {
    pub name: String,
    pub occurrence: Option<Box<OccurrenceSettings>>,
    values: Value,
}

impl SkillReference {
    fn named(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            occurrence: None,
            values: Value::Mapping(Default::default()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepTarget {
    Breakpoint(Option<String>),
    Command(Command),
    Skill(SkillReference),
    Graph(GraphDefinition),
    Xor(XorDef),
    Loop(Vec<Step>),
}

/// An authored occurrence. Its index addresses settings in the original YAML.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub target: StepTarget,
    pub id: Option<String>,
    /// The released `interactive: <skill>` spelling, which compiles as
    /// `<skill>` followed by a breakpoint.
    pub interactive: bool,
}

impl Step {
    pub fn new(target: StepTarget) -> Self {
        Self {
            target,
            id: None,
            interactive: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Command {
    pub command: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
}

// Authored and saved invocations outlive CLI spellings. Both take the current
// operation owner, keeping their arguments and topology, so a fresh Graph and a
// retained Graph record the same step.
impl<'de> Deserialize<'de> for Command {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct SavedCommand {
            command: String,
            #[serde(default)]
            args: Vec<String>,
        }
        let saved = SavedCommand::deserialize(deserializer)?;
        Ok(Self {
            command: saved.command,
            args: saved.args,
        }
        .current())
    }
}

impl Command {
    /// This command under the spelling the CLI accepts today.
    pub fn current(mut self) -> Self {
        if self.command == "rebase" {
            self.command = "sync".into();
        }
        if self.command == "task"
            && self
                .args
                .first()
                .is_some_and(|name| matches!(name.as_str(), "wt" | "sync" | "commit"))
        {
            self.command = self.args.remove(0);
        }
        // `lf repo` dissolved; its commands keep their names under new owners.
        if self.command == "repo" && !self.args.is_empty() {
            self.command = self.args.remove(0);
        }
        // Captured commands keep their arguments, but use the current owner.
        if self.command == "monitor"
            && self
                .args
                .first()
                .is_some_and(|name| matches!(name.as_str(), "show" | "usage" | "activity"))
        {
            if self.args.first().is_some_and(|name| name == "usage") {
                self.command = self.args.remove(0);
            } else {
                self.command = "history".into();
                if self.args.first().is_some_and(|name| name == "activity") {
                    self.args.remove(0);
                }
            }
        } else if self.command == "activity" {
            self.command = "history".into();
        }
        // Finished history lives on `lf session`: the feed is `ls --finished`.
        if matches!(self.command.as_str(), "history" | "activity") {
            let named = self.args.first().is_some_and(|name| {
                matches!(name.as_str(), "show" | "search" | "replay" | "export")
            });
            if !named {
                self.args
                    .splice(0..0, ["ls".to_owned(), "--finished".to_owned()]);
            }
            self.command = "session".into();
        }
        let owner = match self.command.as_str() {
            "doctor" => Some("machine"),
            "install" => Some("self"),
            "replay" => Some("session"),
            "ci" | "tokens" => Some("repo"),
            _ => None,
        };
        if let Some(owner) = owner {
            self.args.insert(0, self.command);
            self.command = owner.into();
        }
        self
    }

    pub fn argv(&self) -> Vec<String> {
        std::iter::once("lf".to_string())
            .chain(std::iter::once(self.command.clone()))
            .chain(self.args.iter().cloned())
            .collect()
    }

    pub fn display_name(&self) -> String {
        if self.args.is_empty() {
            self.command.clone()
        } else {
            format!("{} {}", self.command, self.args.join(" "))
        }
    }
}

impl std::fmt::Display for Command {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "cmd: {}", self.display_name())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XorDef {
    /// Optional router skill. If set, this skill runs first and writes the
    /// verdict. Path descriptions are appended to the skill's prompt as routing
    /// instructions. If absent, a generic routing agent is used.
    pub router: Option<String>,
    pub paths: HashMap<String, XorPath>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XorPath {
    pub steps: Vec<Step>,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphDefinition {
    pub name: String,
    /// One line saying what running the Graph gets you; `description:` beside `steps:`.
    pub description: Option<String>,
    pub items: Vec<Step>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConcreteSkill {
    pub skill: CapturedSkill,
    pub id: Option<String>,
    /// A deciding occurrence returns this many steps back in its own body.
    pub returns: Option<usize>,
    pub sources: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConcreteXor {
    pub router: CapturedSkill,
    /// Node numbers and routing prompts visit alternatives in name order.
    pub paths: BTreeMap<String, ConcretePath>,
    pub sources: Vec<String>,
}

/// A captured branch body; unresolved authored paths cannot decode as this type.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConcretePath {
    pub description: String,
    pub steps: Vec<ConcreteStep>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConcreteCommand {
    pub item: Command,
    pub sources: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Breakpoint {
    pub name: String,
    pub sources: Vec<String>,
    /// Distance back to the start of the loop reviewed here.
    pub returns: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum ConcreteStep {
    Breakpoint(Breakpoint),
    Skill(ConcreteSkill),
    Command(ConcreteCommand),
    Xor(ConcreteXor),
}

impl ConcreteStep {
    pub(crate) fn sources(&self) -> &[String] {
        match self {
            Self::Skill(skill) => &skill.sources,
            Self::Command(command) => &command.sources,
            Self::Xor(branch) => &branch.sources,
            Self::Breakpoint(stop) => &stop.sources,
        }
    }
}

/// Preorder occurrences, including each XOR alternative in name order.
pub(crate) fn occurrences(steps: &[ConcreteStep]) -> impl Iterator<Item = &ConcreteStep> {
    let mut body = steps;
    let mut remaining = Vec::new();
    std::iter::from_fn(move || loop {
        if let Some((step, tail)) = body.split_first() {
            body = tail;
            if let ConcreteStep::Xor(branch) = step {
                for path in branch.paths.values().rev() {
                    remaining.push(body);
                    body = &path.steps;
                }
            }
            return Some(step);
        }
        body = remaining.pop()?;
    })
}

/// Resolved template composition. Flattening is the sole execution expansion.
#[derive(Debug, Serialize)]
pub(crate) enum ResolvedGraphItem {
    Breakpoint(Breakpoint),
    Skill(ConcreteSkill),
    Command(ConcreteCommand),
    Group {
        name: String,
        items: Vec<ResolvedGraphItem>,
    },
    Xor {
        router: CapturedSkill,
        paths: BTreeMap<String, ResolvedGraphPath>,
        sources: Vec<String>,
    },
}

#[derive(Debug, Serialize)]
pub(crate) struct ResolvedGraphPath {
    pub description: String,
    pub items: Vec<ResolvedGraphItem>,
}

/// Composed groups share their parent's cursor. An XOR occupies one position
/// in that body, regardless of the lengths of its alternatives.
fn body_len(items: &[ResolvedGraphItem]) -> usize {
    items
        .iter()
        .map(|item| match item {
            ResolvedGraphItem::Group { items, .. } => body_len(items),
            _ => 1,
        })
        .sum()
}

pub(crate) fn flatten_resolved(items: Vec<ResolvedGraphItem>) -> Vec<ConcreteStep> {
    let mut steps = Vec::new();
    for item in items {
        let step = match item {
            ResolvedGraphItem::Breakpoint(stop) => ConcreteStep::Breakpoint(stop),
            ResolvedGraphItem::Skill(skill) => ConcreteStep::Skill(skill),
            ResolvedGraphItem::Command(op) => ConcreteStep::Command(op),
            ResolvedGraphItem::Group { items, .. } => {
                steps.extend(flatten_resolved(items));
                continue;
            }
            ResolvedGraphItem::Xor {
                router,
                paths,
                sources,
            } => {
                let paths = paths
                    .into_iter()
                    .map(|(name, path)| {
                        (
                            name,
                            ConcretePath {
                                description: path.description,
                                steps: flatten_resolved(path.items),
                            },
                        )
                    })
                    .collect();
                ConcreteStep::Xor(ConcreteXor {
                    router,
                    paths,
                    sources,
                })
            }
        };
        steps.push(step);
    }
    steps
}

pub fn load_graph(name: &str, repo: &Path) -> Result<GraphDefinition, LoadError> {
    let catalog = SkillCatalog::discover(Some(repo))?;
    let mut loader = DefinitionLoader::new(Some(repo), &catalog);
    let (kind, name) = loader.select(name)?;
    match kind {
        DefinitionKind::Graph => loader.load_graph(&name),
        DefinitionKind::Skill => Ok(GraphDefinition {
            items: vec![Step::new(StepTarget::Skill(SkillReference::named(&name)))],
            name,
            description: None,
        }),
    }
}

pub(crate) const FLOW_DIRECTORY: &str = ".lf/flows";
// Step 6 (LOO-1279) removes this together with the legacy YAML spellings.
pub(crate) const LEGACY_FLOW_DIRECTORY: &str = ".lf/graphs";

/// Released lf only reads the old directory. Until it moves, both versions
/// must resolve exactly the same repository definitions.
pub fn flow_directory(repo: &Path) -> &'static str {
    if crate::observe::is_dir(&repo.join(LEGACY_FLOW_DIRECTORY)) {
        LEGACY_FLOW_DIRECTORY
    } else {
        FLOW_DIRECTORY
    }
}

/// Copy a builtin Flow only when the repository has no local definition.
pub fn customize(name: &str, repo: &Path) -> Result<PathBuf, LoadError> {
    if flow_directory(repo) == LEGACY_FLOW_DIRECTORY {
        return Err(LoadError::InvalidGraph(
            "before customizing a Flow, run `git mv .lf/graphs .lf/flows`".into(),
        ));
    }
    if let Some((_, path)) = select_graph_source(name, graph_sources_in(repo)?)? {
        return Ok(path);
    }
    let name = loopflow_definitions::builtins::resolve_builtin_graph(name)
        .ok_or_else(|| LoadError::GraphNotFound(name.to_string()))?;
    let content = loopflow_definitions::builtins::get_builtin_graph(name)
        .ok_or_else(|| LoadError::GraphNotFound(name.to_string()))?;
    let path = repo.join(FLOW_DIRECTORY).join(format!("{name}.yaml"));
    std::fs::create_dir_all(path.parent().expect("definition has a parent"))?;
    std::fs::write(&path, content)?;
    Ok(path)
}

pub fn available_graph_names(repo: &Path) -> Result<Vec<String>, LoadError> {
    let mut names: Vec<String> = loopflow_definitions::builtins::builtin_graph_names()
        .into_iter()
        .map(ToOwned::to_owned)
        .collect();
    names.extend(graph_sources(repo)?.into_keys());
    names.sort();
    names.dedup();
    Ok(names)
}

pub(crate) fn repo_graph_names(repo: &Path) -> Result<Vec<String>, LoadError> {
    Ok(graph_sources_in(repo)?.into_keys().collect())
}

/// The name an ephemeral Flow's Run shows; it is never looked up.
pub const EPHEMERAL_FLOW: &str = "ephemeral";

/// Parse Graph YAML written inline, resolving its skills in `repo`.
pub fn parse_inline_graph(content: &str, repo: &Path) -> Result<GraphDefinition, LoadError> {
    let catalog = SkillCatalog::discover(Some(repo))?;
    DefinitionLoader::new(Some(repo), &catalog).parse_inline_graph(content)
}

/// Load an authored graph without adapting a skill into a graph.
pub fn load_authored_graph(name: &str, repo: &Path) -> Result<GraphDefinition, LoadError> {
    let catalog = SkillCatalog::discover(Some(repo))?;
    DefinitionLoader::new(Some(repo), &catalog).load_graph(name)
}

/// Retains the current composition path while resolving nested definitions.
#[derive(Debug)]
pub(crate) struct DefinitionLoader<'a> {
    repo: Option<&'a Path>,
    catalog: &'a SkillCatalog,
    sources: Vec<String>,
}

impl<'a> DefinitionLoader<'a> {
    pub fn new(repo: Option<&'a Path>, catalog: &'a SkillCatalog) -> Self {
        Self {
            repo,
            catalog,
            sources: Vec::new(),
        }
    }

    pub fn resolve(
        &mut self,
        name: &str,
        kind: Option<DefinitionKind>,
    ) -> Result<Target, LoadError> {
        let (kind, name) = match kind {
            Some(kind) => (kind, name.to_owned()),
            None => self.select(name)?,
        };
        match kind {
            DefinitionKind::Skill => self.catalog.load_skill(&name).map(Target::Skill),
            DefinitionKind::Graph => self.load_graph(&name).map(Target::Graph),
        }
    }

    fn resolve_step(&mut self, name: &str) -> Result<StepTarget, LoadError> {
        let (kind, name) = self.select(name)?;
        match kind {
            DefinitionKind::Graph => self.load_graph(&name).map(StepTarget::Graph),
            DefinitionKind::Skill => Ok(StepTarget::Skill(SkillReference::named(&name))),
        }
    }

    fn select(&self, name: &str) -> Result<(DefinitionKind, String), LoadError> {
        let catalog = self.catalog;
        let graphs = match self.repo {
            Some(repo) => available_graph_names(repo)?,
            None => loopflow_definitions::builtins::builtin_graph_names()
                .into_iter()
                .map(str::to_string)
                .collect(),
        };
        let names = graphs
            .iter()
            .map(String::as_str)
            .chain(catalog.entries().map(|source| source.name.as_str()));
        if let Some(selected) = resolve_name(name, names).map_err(|names| {
            LoadError::InvalidGraph(format!(
                "ambiguous definition {name:?}: {}",
                names.join(", ")
            ))
        })? {
            // Kind precedence applies only after selecting the literal identity.
            let kind = if graphs.iter().any(|name| name == selected) {
                DefinitionKind::Graph
            } else {
                DefinitionKind::Skill
            };
            return Ok((kind, selected.to_owned()));
        }
        if let Some(graph) = loopflow_definitions::builtins::resolve_builtin_graph(name) {
            return Ok((DefinitionKind::Graph, graph.to_owned()));
        }
        catalog
            .resolve(name)?
            .map(|source| (DefinitionKind::Skill, source.name.clone()))
            .ok_or_else(|| LoadError::TargetNotFound(name.to_owned()))
    }

    pub fn load_graph(&mut self, name: &str) -> Result<GraphDefinition, LoadError> {
        let (name, content, source, source_path) = match self
            .repo
            .map(|repo| resolve_graph_source(name, repo))
            .transpose()?
            .flatten()
        {
            Some((key, path)) => (
                key,
                crate::observe::read_to_string(&path)?,
                crate::config::settings::definition_source(Some(&path)),
                Some(path),
            ),
            None => {
                let key = loopflow_definitions::builtins::resolve_builtin_graph(name)
                    .ok_or_else(|| LoadError::GraphNotFound(name.to_string()))?;
                let content = loopflow_definitions::builtins::get_builtin_graph(key)
                    .expect("resolved builtin graph exists");
                (
                    key.to_string(),
                    content.to_string(),
                    crate::config::ConfigSource::Builtin,
                    None,
                )
            }
        };
        self.parse_graph(name, &content, source, source_path)
    }

    /// An ephemeral Flow: Graph YAML written inline rather than found by name.
    pub fn parse_inline_graph(&mut self, content: &str) -> Result<GraphDefinition, LoadError> {
        self.parse_graph(
            EPHEMERAL_FLOW.to_owned(),
            content,
            crate::config::ConfigSource::CommandLine,
            None,
        )
    }

    fn parse_graph(
        &mut self,
        name: String,
        content: &str,
        source: crate::config::ConfigSource,
        source_path: Option<PathBuf>,
    ) -> Result<GraphDefinition, LoadError> {
        let value: Value = serde_yaml_ng::from_str(content)
            .map_err(|err| LoadError::InvalidGraph(err.to_string()))?;
        let description = graph_description(&value)
            .map_err(|error| LoadError::InvalidGraph(format!("{name}: {error}")))?;
        validate_graph_nesting(&self.sources, &name)?;
        self.sources.push(name.clone());
        let items = parse_graph_items(&value, self);
        self.sources.pop();
        // The outer definition exists. A missing child must not trigger
        // top-level fallback to a same-named local or cached skill.
        let mut items =
            items.map_err(|error| LoadError::InvalidGraph(format!("{name}: {error}")))?;
        fn retain_origin(
            steps: &mut [Step],
            graph: &str,
            layer: crate::config::ConfigSource,
            source_path: Option<&Path>,
            prefix: &str,
        ) {
            for (index, step) in steps.iter_mut().enumerate() {
                let position = format!("{prefix}/{index}");
                match &mut step.target {
                    StepTarget::Skill(skill) => {
                        let mut occurrence = OccurrenceSettings::from_values(
                            graph,
                            step.id.as_deref(),
                            layer,
                            std::mem::take(&mut skill.values),
                        );
                        occurrence.path = source_path.map(Path::to_path_buf);
                        occurrence.address =
                            Some(occurrence_address(step.id.as_deref(), &position));
                        skill.occurrence = Some(Box::new(occurrence));
                    }
                    StepTarget::Loop(block) => {
                        retain_origin(block, graph, layer, source_path, &position);
                    }
                    StepTarget::Xor(branch) => {
                        for (name, path) in &mut branch.paths {
                            retain_origin(
                                &mut path.steps,
                                graph,
                                layer,
                                source_path,
                                &format!(
                                    "{position}/{}",
                                    name.replace('~', "~0").replace('/', "~1")
                                ),
                            );
                        }
                    }
                    _ => {}
                }
            }
        }
        retain_origin(&mut items, &name, source, source_path.as_deref(), "");
        Ok(GraphDefinition {
            name,
            description,
            items,
        })
    }
}

pub fn compile_graph(graph: &GraphDefinition, repo: &Path) -> Result<Vec<ConcreteStep>, LoadError> {
    resolve_graph(graph, repo).map(flatten_resolved)
}

pub(crate) fn compile_graph_with_catalog(
    graph: &GraphDefinition,
    catalog: &SkillCatalog,
) -> Result<Vec<ConcreteStep>, LoadError> {
    resolve_graph_with_catalog(graph, catalog).map(flatten_resolved)
}

pub(crate) fn resolve_graph(
    graph: &GraphDefinition,
    repo: &Path,
) -> Result<Vec<ResolvedGraphItem>, LoadError> {
    let catalog = SkillCatalog::discover(Some(repo))?;
    resolve_graph_with_catalog(graph, &catalog)
}

fn resolve_graph_with_catalog(
    graph: &GraphDefinition,
    catalog: &SkillCatalog,
) -> Result<Vec<ResolvedGraphItem>, LoadError> {
    let mut resolved = compile_with_sources(graph, catalog, &[])?;
    name_breakpoints(&mut resolved)?;
    Ok(resolved)
}

// Assign addresses in execution order, including composed groups. Branch bodies
// have their own predecessor; navigation names are unique across the capture.
fn name_breakpoints(items: &mut [ResolvedGraphItem]) -> Result<(), LoadError> {
    fn reserve(items: &[ResolvedGraphItem], used: &mut HashSet<String>, named: &mut Vec<String>) {
        for item in items {
            match item {
                ResolvedGraphItem::Skill(skill) => {
                    used.insert(skill.skill.name().to_owned());
                    used.extend(skill.id.iter().cloned());
                }
                ResolvedGraphItem::Command(op) => {
                    used.insert(op.item.command.clone());
                    used.insert(op.item.display_name());
                }
                ResolvedGraphItem::Group { name, items } => {
                    used.insert(name.clone());
                    reserve(items, used, named);
                }
                ResolvedGraphItem::Xor { router, paths, .. } => {
                    used.insert(router.name().to_owned());
                    for path in paths.values() {
                        reserve(&path.items, used, named);
                    }
                }
                ResolvedGraphItem::Breakpoint(stop) => {
                    if !stop.name.is_empty() {
                        named.push(stop.name.clone());
                    }
                }
            }
        }
    }
    fn assign(
        items: &mut [ResolvedGraphItem],
        previous: &mut Option<String>,
        used: &mut HashSet<String>,
    ) {
        for item in items {
            let label = match item {
                ResolvedGraphItem::Group { items, .. } => {
                    assign(items, previous, used);
                    continue;
                }
                ResolvedGraphItem::Breakpoint(stop) => {
                    if stop.name.is_empty() {
                        stop.name = breakpoint_name(previous.as_deref(), used);
                    }
                    stop.name.clone()
                }
                ResolvedGraphItem::Skill(skill) => {
                    skill.id.as_deref().unwrap_or(skill.skill.name()).to_owned()
                }
                ResolvedGraphItem::Command(op) => op.item.display_name(),
                ResolvedGraphItem::Xor { paths, router, .. } => {
                    for path in paths.values_mut() {
                        assign(&mut path.items, &mut None, used);
                    }
                    router.name().to_owned()
                }
            };
            *previous = Some(label);
        }
    }
    // Reserve all authored names before a generated name can take one.
    let mut used = HashSet::from(["start".to_owned(), "end".to_owned()]);
    let mut named = Vec::new();
    reserve(items, &mut used, &mut named);
    for name in named {
        if used.contains(&name) {
            return Err(LoadError::InvalidGraph(format!(
                "ambiguous breakpoint name {name:?}"
            )));
        }
        used.insert(name);
    }
    assign(items, &mut None, &mut used);
    Ok(())
}

fn breakpoint_name(previous: Option<&str>, used: &mut HashSet<String>) -> String {
    // A command label ("land --wait-and-fix") becomes one shell word.
    let base = previous.map_or_else(
        || "breakpoint".into(),
        |name| {
            let words: Vec<&str> = name
                .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.'))
                .filter(|word| !word.is_empty())
                .collect();
            format!("after-{}", words.join("-"))
        },
    );
    let mut candidate = base.clone();
    let mut suffix = 2;
    while !used.insert(candidate.clone()) {
        candidate = format!("{base}#{suffix}");
        suffix += 1;
    }
    candidate
}

/// Index of the step a deciding skill or breakpoint returns to.
pub fn return_target(steps: &[ConcreteStep], index: usize) -> Option<usize> {
    let distance = match steps.get(index)? {
        ConcreteStep::Skill(skill) => skill.returns?,
        ConcreteStep::Breakpoint(stop) => stop.returns?,
        _ => return None,
    };
    index.checked_sub(distance).filter(|target| *target < index)
}

/// The occurrence that applies this worker's decision. A trailing loop
/// breakpoint retains the verdict until the review continues.
pub fn decision_edge(steps: &[ConcreteStep], index: usize) -> Option<usize> {
    let ConcreteStep::Skill(skill) = steps.get(index)? else {
        return None;
    };
    if skill.returns.is_some() {
        Some(index)
    } else {
        matches!(steps.get(index + 1), Some(ConcreteStep::Breakpoint(stop)) if stop.returns.is_some())
            .then_some(index + 1)
    }
}

pub fn load_skill(name: &str, repo: &Path) -> Result<Skill, LoadError> {
    SkillCatalog::discover(Some(repo))?.load_skill(name)
}

pub(crate) fn graph_sources_in(repo: &Path) -> Result<BTreeMap<String, PathBuf>, LoadError> {
    let root = repo.join(flow_directory(repo));
    let mut sources = BTreeMap::<String, PathBuf>::new();
    if !crate::observe::is_dir(&root) {
        return Ok(sources);
    }
    let mut pending: Vec<_> = crate::observe::read_dir(&root)?.into_iter().rev().collect();
    while let Some(path) = pending.pop() {
        let path = path.as_path();
        if crate::observe::is_dir(path) && !crate::observe::is_symlink(path) {
            pending.extend(crate::observe::read_dir(path)?.into_iter().rev());
            continue;
        }
        if !crate::observe::is_file(path)
            || !path
                .extension()
                .is_some_and(|ext| ext == "yaml" || ext == "yml")
        {
            continue;
        }
        let name = path
            .strip_prefix(&root)
            .expect("source under root")
            .with_extension("")
            .to_string_lossy()
            .replace(std::path::MAIN_SEPARATOR, "/");
        if let Some(previous) = sources.get(&name) {
            if fs::canonicalize(previous)? == fs::canonicalize(path)? {
                continue;
            }
            return Err(LoadError::InvalidGraph(format!(
                "ambiguous graph {name:?}: {} and {}",
                previous.display(),
                path.display()
            )));
        }
        sources.insert(name, path.to_path_buf());
    }
    Ok(sources)
}

fn graph_sources(repo: &Path) -> Result<BTreeMap<String, PathBuf>, LoadError> {
    let mut sources = graph_sources_in(repo)?;
    if let Some(home) = dirs::home_dir() {
        for (name, path) in graph_sources_in(&home)? {
            sources.entry(name).or_insert(path);
        }
    }
    Ok(sources)
}

/// Named occurrences survive topology changes; unnamed metadata belongs to its authored position.
pub(crate) fn occurrence_address(id: Option<&str>, position: &str) -> String {
    id.map_or_else(|| format!("position:{position}"), |id| format!("id:{id}"))
}

/// Visit only authored LF occurrence mappings, never composed definitions or instruction bodies.
pub(crate) fn visit_preferences(
    value: &mut Value,
    prefix: &str,
    visit: &mut impl FnMut(&str, &mut Value) -> Result<(), LoadError>,
) -> Result<(), LoadError> {
    let value = if value.is_mapping() {
        value
            .get_mut("steps")
            .ok_or_else(|| LoadError::InvalidGraph("graph root must be a list".into()))?
    } else {
        value
    };
    let items = value
        .as_sequence_mut()
        .ok_or_else(|| LoadError::InvalidGraph("graph root must be a list".into()))?;
    for (index, item) in items.iter_mut().enumerate() {
        let position = format!("{prefix}/{index}");
        for key in ["step", "interactive"] {
            if let Some(value) = item.get_mut(key).filter(|value| value.is_mapping()) {
                let address =
                    occurrence_address(value.get("id").and_then(Value::as_str), &position);
                visit(&address, value)?;
            }
        }
        // Inline skill mappings are also allowed inside xor path steps.
        if item.get("name").is_some() {
            let address = occurrence_address(item.get("id").and_then(Value::as_str), &position);
            visit(&address, item)?;
        }
        if let Some(block) = item.get_mut("loop").filter(|block| block.is_sequence()) {
            visit_preferences(block, &position, visit)?;
        }
        if let Some(paths) = item
            .get_mut("xor")
            .and_then(|xor| xor.get_mut("paths"))
            .and_then(Value::as_mapping_mut)
        {
            for (name, path) in paths {
                if let Some(steps) = path.get_mut("steps") {
                    let name = name
                        .as_str()
                        .ok_or_else(|| LoadError::InvalidGraph("path name must be text".into()))?;
                    visit_preferences(
                        steps,
                        &format!("{position}/{}", name.replace('~', "~0").replace('/', "~1")),
                        visit,
                    )?;
                }
            }
        }
    }
    Ok(())
}

pub fn find_graph_source_path(name: &str, repo: &Path) -> Result<Option<PathBuf>, LoadError> {
    Ok(resolve_graph_source(name, repo)?.map(|(_, path)| path))
}

fn resolve_graph_source(name: &str, repo: &Path) -> Result<Option<(String, PathBuf)>, LoadError> {
    select_graph_source(name, graph_sources(repo)?)
}

fn select_graph_source(
    name: &str,
    mut sources: BTreeMap<String, PathBuf>,
) -> Result<Option<(String, PathBuf)>, LoadError> {
    let names = sources
        .keys()
        .map(String::as_str)
        .chain(loopflow_definitions::builtins::builtin_graph_names());
    let selected = resolve_name(name, names)
        .map_err(|names| {
            LoadError::InvalidGraph(format!("ambiguous graph {name:?}: {}", names.join(", ")))
        })?
        .map(str::to_string)
        .or_else(|| {
            loopflow_definitions::builtins::resolve_builtin_graph(name).map(str::to_string)
        });
    Ok(selected.and_then(|name| sources.remove_entry(&name)))
}

// -----------------------------------------------------------------------------
// YAML parsing helpers
// -----------------------------------------------------------------------------

fn key(s: &str) -> Value {
    Value::String(s.to_string())
}

/// A Graph file is a bare list of steps, or `steps:` with an optional `description:`.
fn graph_description(value: &Value) -> Result<Option<String>, LoadError> {
    let Value::Mapping(map) = value else {
        return Ok(None);
    };
    match map.get(key("description")) {
        None => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.trim().to_string())),
        Some(_) => Err(LoadError::InvalidGraph(
            "description must be one line of text".to_string(),
        )),
    }
}

fn parse_graph_items(
    value: &Value,
    loader: &mut DefinitionLoader<'_>,
) -> Result<Vec<Step>, LoadError> {
    match value {
        Value::Sequence(seq) => seq
            .iter()
            .map(|item| parse_graph_item(item, loader))
            .collect(),
        Value::Mapping(map) => {
            if let Some(skills) = map.get(key("steps")) {
                return parse_graph_items(skills, loader);
            }
            Err(LoadError::InvalidGraph(
                "graph root must be a list".to_string(),
            ))
        }
        _ => Err(LoadError::InvalidGraph(
            "graph root must be a list".to_string(),
        )),
    }
}

fn parse_graph_item(value: &Value, loader: &mut DefinitionLoader<'_>) -> Result<Step, LoadError> {
    match value {
        Value::String(name) if is_stop(name) => Ok(Step::new(StepTarget::Breakpoint(None))),
        Value::String(name) => Ok(Step::new(loader.resolve_step(name)?)),
        Value::Mapping(map) => parse_graph_mapping(map, loader),
        _ => Err(LoadError::InvalidGraph(
            "graph item must be string or mapping".to_string(),
        )),
    }
}

fn parse_graph_mapping(
    map: &serde_yaml_ng::Mapping,
    loader: &mut DefinitionLoader<'_>,
) -> Result<Step, LoadError> {
    if let Some(stop) = stop_key(map) {
        return parse_breakpoint(map, stop);
    }
    if let Some(body) = map.get(key("loop")) {
        loop_block(map, body)?;
        return Ok(Step::new(StepTarget::Loop(parse_graph_items(
            body, loader,
        )?)));
    }
    if let Some(skill_value) = map.get(key("step")) {
        if map.len() != 1 {
            return Err(LoadError::InvalidGraph(
                "step metadata belongs inside the step mapping".to_string(),
            ));
        }
        return parse_skill_value(skill_value, false);
    }
    if let Some(skill_value) = map.get(key("interactive")) {
        if map.len() != 1 {
            return Err(LoadError::InvalidGraph(
                "step metadata belongs inside the interactive mapping: `interactive: {name, id, agent}`"
                    .to_string(),
            ));
        }
        return parse_skill_value(skill_value, true);
    }
    if map.contains_key(key("human")) {
        return Err(LoadError::InvalidGraph(
            "`human:` is retired; put `- checkpoint` after the step".to_string(),
        ));
    }
    if map.contains_key(key("id")) {
        return Err(LoadError::InvalidGraph(
            "occurrence metadata are valid only on skill nodes".to_string(),
        ));
    }
    if let Some(name) = flow_reference(map)? {
        if map.len() != 1 {
            return Err(LoadError::InvalidGraph(
                "a flow reference must be the only key in its step".into(),
            ));
        }
        return Ok(Step::new(loader.resolve_step(name)?));
    }
    if let Some(command_value) = map.get(key("cmd")) {
        return parse_command_value(command_value);
    }
    if let Some(xor_value) = map.get(key("xor")) {
        return parse_xor_value(xor_value, loader);
    }
    Err(LoadError::InvalidGraph(
        "flow item mapping must include step, checkpoint, loop, cmd, flow, xor, or interactive"
            .to_string(),
    ))
}

/// `checkpoint` and its older spelling `breakpoint` both stop a Run for a reply.
const STOP_KEYWORDS: [&str; 2] = ["checkpoint", "breakpoint"];

fn is_stop(name: &str) -> bool {
    STOP_KEYWORDS.contains(&name)
}

fn stop_key(map: &serde_yaml_ng::Mapping) -> Option<&'static str> {
    STOP_KEYWORDS
        .into_iter()
        .find(|stop| map.contains_key(key(stop)))
}

fn parse_breakpoint(map: &serde_yaml_ng::Mapping, stop: &str) -> Result<Step, LoadError> {
    let name = map.get(key(stop)).and_then(Value::as_str).map(str::trim);
    match name {
        Some(name) if !name.is_empty() && map.len() == 1 => {
            Ok(Step::new(StepTarget::Breakpoint(Some(name.into()))))
        }
        _ => Err(LoadError::InvalidGraph(format!(
            "write `{stop}` or `{stop}: <name>`"
        ))),
    }
}

fn parse_command_value(value: &Value) -> Result<Step, LoadError> {
    let raw = value
        .as_str()
        .ok_or_else(|| LoadError::InvalidGraph("cmd value must be string".into()))?;
    let mut parts = raw.split_whitespace();
    let command = parts
        .next()
        .ok_or_else(|| LoadError::InvalidGraph("cmd value must include a command".into()))?
        .to_string();
    let args = parts.map(ToString::to_string).collect();

    Ok(Step::new(StepTarget::Command(
        Command { command, args }.current(),
    )))
}

/// A `loop:` item is a block: a list of steps and nothing beside it.
fn loop_block(map: &serde_yaml_ng::Mapping, body: &Value) -> Result<(), LoadError> {
    if !body.is_sequence() {
        return Err(LoadError::InvalidGraph(
            "`loop: <step>` is retired; write a `loop:` block of the steps to repeat, whose last step decides whether it runs again"
                .to_string(),
        ));
    }
    if map.len() != 1 {
        return Err(LoadError::InvalidGraph(
            "a loop block takes only its steps; its last step decides".to_string(),
        ));
    }
    Ok(())
}

/// Launch settings are selected from the same mapping by the settings catalog.
#[derive(Debug, Deserialize)]
struct SkillMapping {
    name: String,
    id: Option<String>,
    action_style: Option<String>,
}

fn parse_skill_value(value: &Value, interactive: bool) -> Result<Step, LoadError> {
    match value {
        Value::String(name) => Ok(Step {
            interactive,
            ..Step::new(StepTarget::Skill(SkillReference::named(name)))
        }),
        Value::Mapping(map) => {
            if map.contains_key(key("repeat")) {
                return Err(LoadError::InvalidGraph(
                    "step repeat is retired; put the work in a `loop:` block whose last step decides".to_string(),
                ));
            }
            if map.contains_key(key("human")) {
                return Err(LoadError::InvalidGraph(
                    "`human:` is retired; put `- breakpoint` after the step".to_string(),
                ));
            }
            if map.contains_key(key("interactive")) {
                return Err(LoadError::InvalidGraph(
                    "put `- checkpoint` after the step to review its result".to_string(),
                ));
            }
            let step: SkillMapping = serde_yaml_ng::from_value(value.clone()).map_err(|error| {
                LoadError::InvalidGraph(format!("invalid step mapping: {error}"))
            })?;
            validate_step_settings(step.id.as_deref())?;
            Ok(Step {
                target: StepTarget::Skill(SkillReference {
                    name: step.name,
                    occurrence: None,
                    values: OccurrenceSettings::capture_values(value, step.action_style)?,
                }),
                id: step.id,
                interactive,
            })
        }
        _ => Err(LoadError::InvalidGraph(
            "step value must be string or mapping".to_string(),
        )),
    }
}

fn parse_xor_value(value: &Value, loader: &mut DefinitionLoader<'_>) -> Result<Step, LoadError> {
    let map = value
        .as_mapping()
        .ok_or_else(|| LoadError::InvalidGraph("xor must be mapping".to_string()))?;
    Ok(Step::new(StepTarget::Xor(parse_xor_def(map, loader)?)))
}

fn parse_xor_def(
    map: &serde_yaml_ng::Mapping,
    loader: &mut DefinitionLoader<'_>,
) -> Result<XorDef, LoadError> {
    let paths_value = map
        .get(key("paths"))
        .ok_or_else(|| LoadError::InvalidGraph("xor must have paths".into()))?;
    let paths_map = paths_value
        .as_mapping()
        .ok_or_else(|| LoadError::InvalidGraph("xor paths must be mapping".into()))?;

    if paths_map.is_empty() {
        return Err(LoadError::InvalidGraph(
            "xor must have at least one path".into(),
        ));
    }

    let mut paths = HashMap::new();
    for (path_key, path_value) in paths_map {
        let key_str = path_key
            .as_str()
            .ok_or_else(|| LoadError::InvalidGraph("xor path key must be string".into()))?;
        let path_map = path_value.as_mapping().ok_or_else(|| {
            LoadError::InvalidGraph(format!("xor path '{key_str}' must be mapping"))
        })?;

        let flow = flow_reference(path_map)?;
        let skill = parse_optional_string(path_map, "skill");
        let skills = parse_xor_path_skills(path_map, key_str)?;

        let target_count = usize::from(flow.is_some())
            + usize::from(skill.is_some())
            + usize::from(!skills.is_empty());
        if target_count > 1 {
            return Err(LoadError::InvalidGraph(format!(
                "xor path '{key_str}' cannot have more than one of flow, skill, or steps"
            )));
        }

        let description = parse_optional_string(path_map, "description").ok_or_else(|| {
            LoadError::InvalidGraph(format!("xor path '{key_str}' must have description"))
        })?;

        let steps = if let Some(name) = flow {
            vec![Step::new(loader.resolve_step(name)?)]
        } else if let Some(name) = skill {
            vec![Step::new(StepTarget::Skill(SkillReference::named(&name)))]
        } else {
            skills
        };
        paths.insert(key_str.to_string(), XorPath { steps, description });
    }

    let router = parse_optional_string(map, "router");

    Ok(XorDef { router, paths })
}

pub fn build_xor_routing_suffix(xor_def: &ConcreteXor) -> String {
    let mut suffix = String::from(
        "## Routing\n\nAfter completing your analysis, choose one of these paths:\n\n",
    );
    for (key, path) in &xor_def.paths {
        suffix.push_str(&format!("- **{key}**: {}\n", path.description));
    }
    suffix.push_str("\nReturn the declared JSON object with `path` set to one listed key.\n");
    suffix
}

fn compile_branch(
    branch_def: &XorDef,
    catalog: &SkillCatalog,
    sources: &[String],
) -> Result<ResolvedGraphItem, LoadError> {
    let router = catalog.capture_skill(branch_def.router.as_deref().unwrap_or("xor-route"))?;
    let paths = branch_def
        .paths
        .iter()
        .map(|(name, path)| {
            Ok((
                name.clone(),
                ResolvedGraphPath {
                    description: path.description.clone(),
                    items: compile_steps(&path.steps, catalog, sources)?,
                },
            ))
        })
        .collect::<Result<_, LoadError>>()?;
    Ok(ResolvedGraphItem::Xor {
        router,
        paths,
        sources: sources.to_vec(),
    })
}

fn parse_xor_path_skills(
    map: &serde_yaml_ng::Mapping,
    path_name: &str,
) -> Result<Vec<Step>, LoadError> {
    match map.get(key("steps")) {
        Some(value) => parse_path_steps(value, path_name),
        None => Ok(Vec::new()),
    }
}

fn parse_path_steps(value: &Value, path_name: &str) -> Result<Vec<Step>, LoadError> {
    let Value::Sequence(items) = value else {
        return Err(LoadError::InvalidGraph(format!(
            "xor path '{path_name}' skills must be a list"
        )));
    };

    items
        .iter()
        .map(|item| match item {
            Value::String(name) if is_stop(name) => Ok(Step::new(StepTarget::Breakpoint(None))),
            Value::String(_) => parse_skill_value(item, false),
            Value::Mapping(skill_map) => {
                if let Some(stop) = stop_key(skill_map) {
                    return parse_breakpoint(skill_map, stop);
                }
                if let Some(body) = skill_map.get(key("loop")) {
                    loop_block(skill_map, body)?;
                    return Ok(Step::new(StepTarget::Loop(parse_path_steps(
                        body, path_name,
                    )?)));
                }
                if let Some(skill_value) = skill_map.get(key("step")) {
                    return parse_skill_value(skill_value, false);
                }
                if let Some(skill_value) = skill_map.get(key("interactive")) {
                    return parse_skill_value(skill_value, true);
                }
                parse_skill_value(item, false)
            }
            _ => Err(LoadError::InvalidGraph(format!(
                "xor path '{path_name}' skills must contain only skill items"
            ))),
        })
        .collect()
}

fn flow_reference(map: &serde_yaml_ng::Mapping) -> Result<Option<&str>, LoadError> {
    match (map.get(key("flow")), map.get(key("graph"))) {
        (None, None) => Ok(None),
        (Some(value), None) | (None, Some(value)) => value
            .as_str()
            .map(Some)
            .ok_or_else(|| LoadError::InvalidGraph("flow reference must be a string".into())),
        (Some(_), Some(_)) => Err(LoadError::InvalidGraph(
            "write one flow reference, not both `flow:` and `graph:`".into(),
        )),
    }
}

fn parse_optional_string(map: &serde_yaml_ng::Mapping, field: &str) -> Option<String> {
    map.get(key(field))
        .and_then(|value| value.as_str())
        .map(ToString::to_string)
}

fn validate_graph_nesting(sources: &[String], name: &str) -> Result<(), LoadError> {
    if sources.iter().any(|parent| parent == name) {
        return Err(LoadError::InvalidGraph(format!(
            "graph cycle detected: {} -> {name}",
            sources.join(" ")
        )));
    }
    if sources.len() > 5 {
        return Err(LoadError::InvalidGraph(
            "graph nesting exceeds max depth 5".into(),
        ));
    }
    Ok(())
}

fn compile_with_sources(
    graph: &GraphDefinition,
    catalog: &SkillCatalog,
    sources: &[String],
) -> Result<Vec<ResolvedGraphItem>, LoadError> {
    validate_graph_nesting(sources, &graph.name)?;
    fn validate_ids(
        steps: &[Step],
        ids: &mut HashSet<String>,
        name: &str,
    ) -> Result<(), LoadError> {
        for step in steps {
            if let Some(id) = &step.id {
                if !ids.insert(id.clone()) {
                    return Err(LoadError::InvalidGraph(format!(
                        "duplicate step id {id} in {name}"
                    )));
                }
            }
            match &step.target {
                StepTarget::Xor(branch) => {
                    for path in branch.paths.values() {
                        validate_ids(&path.steps, ids, name)?;
                    }
                }
                StepTarget::Loop(block) => validate_ids(block, ids, name)?,
                _ => {}
            }
        }
        Ok(())
    }
    validate_ids(&graph.items, &mut HashSet::new(), &graph.name)?;
    let mut sources = sources.to_vec();
    sources.push(graph.name.clone());
    compile_steps(&graph.items, catalog, &sources)
}

fn compile_steps(
    steps: &[Step],
    catalog: &SkillCatalog,
    sources: &[String],
) -> Result<Vec<ResolvedGraphItem>, LoadError> {
    let mut items = Vec::new();
    for step in steps {
        if !matches!(step.target, StepTarget::Skill(_)) && (step.id.is_some() || step.interactive) {
            return Err(LoadError::InvalidGraph(
                "occurrence metadata are valid only on skill nodes".into(),
            ));
        }
        match &step.target {
            StepTarget::Breakpoint(name) => items.push(ResolvedGraphItem::Breakpoint(Breakpoint {
                name: name.clone().unwrap_or_default(),
                sources: sources.to_vec(),
                returns: None,
            })),
            StepTarget::Command(command) => {
                items.push(ResolvedGraphItem::Command(ConcreteCommand {
                    item: command.clone(),
                    sources: sources.to_vec(),
                }))
            }
            StepTarget::Graph(graph) => {
                items.push(ResolvedGraphItem::Group {
                    name: graph.name.clone(),
                    items: compile_with_sources(graph, catalog, sources)?,
                });
            }
            StepTarget::Skill(skill) => {
                items.push(ResolvedGraphItem::Skill(ConcreteSkill {
                    skill: {
                        let mut captured = catalog.capture_skill(&skill.name)?;
                        *captured.occurrence_mut() = Some(match &skill.occurrence {
                            Some(occurrence) => occurrence.clone(),
                            None => {
                                let graph = sources.last().expect("compiling a defining graph");
                                let source = catalog
                                    .repo
                                    .as_deref()
                                    .map(|repo| find_graph_source_path(graph, repo))
                                    .transpose()?
                                    .flatten();
                                Box::new(OccurrenceSettings::from_values(
                                    graph,
                                    step.id.as_deref(),
                                    crate::config::settings::definition_source(source.as_deref()),
                                    skill.values.clone(),
                                ))
                            }
                        });
                        captured
                    },
                    id: step.id.clone(),
                    returns: None,
                    sources: sources.to_vec(),
                }));
                // Expand after capturing settings at their original YAML indices.
                if step.interactive {
                    items.push(ResolvedGraphItem::Breakpoint(Breakpoint {
                        name: String::new(),
                        sources: sources.to_vec(),
                        returns: None,
                    }));
                }
            }
            StepTarget::Xor(branch) => items.push(compile_branch(branch, catalog, sources)?),
            StepTarget::Loop(block) => {
                let mut body = compile_steps(block, catalog, sources)?;
                let back = body_len(&body).saturating_sub(1);
                let reviews_skill = matches!(body.as_slice(), [.., ResolvedGraphItem::Skill(skill), ResolvedGraphItem::Breakpoint(_)] if skill.returns.is_none());
                match body.last_mut() {
                    Some(ResolvedGraphItem::Breakpoint(stop)) if reviews_skill => {
                        stop.returns = Some(back);
                    }
                    Some(ResolvedGraphItem::Skill(decider)) if back > 0 => {
                        decider.returns = Some(back);
                    }
                    _ => {
                        return Err(LoadError::InvalidGraph(
                            "a loop's last step decides whether to run it again: end the block with a skill, after the work it repeats".into(),
                        ))
                    }
                }
                items.extend(body);
            }
        }
    }
    Ok(items)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::fs;

    use serde_yaml_ng::Value;

    use super::{
        build_xor_routing_suffix, compile_branch, compile_graph, load_graph, load_skill,
        ConcreteStep, DefinitionLoader, GraphDefinition, Step, XorDef, XorPath,
    };
    use super::{CapturedSkill, SkillReference, StepTarget};
    use crate::error::LoadError;
    use tempfile::TempDir;

    #[test]
    fn canonical_worker_ignores_the_retired_false_flag() {
        let worker: super::ConcreteSkill = serde_json::from_value(serde_json::json!({
            "skill":{"name":"demo"}, "interactive":false, "sources":[]
        }))
        .unwrap();
        assert_eq!(worker.skill.name(), "demo");
        assert!(serde_json::to_value(worker)
            .unwrap()
            .get("interactive")
            .is_none());
    }

    fn parse_graph_items(value: &Value) -> Result<Vec<Step>, LoadError> {
        let tmp = TempDir::new().unwrap();
        fs::create_dir_all(tmp.path().join(".lf/graphs")).unwrap();
        for name in ["qa-fix", "deploy", "build"] {
            fs::write(
                tmp.path().join(format!(".lf/graphs/{name}.yaml")),
                "- step: implement\n",
            )
            .unwrap();
        }
        super::parse_graph_items(
            value,
            &mut DefinitionLoader::new(
                Some(tmp.path()),
                &super::SkillCatalog::discover(Some(tmp.path())).unwrap(),
            ),
        )
    }

    #[test]
    fn every_builtin_graph_has_a_description() {
        let repo = TempDir::new().unwrap();
        for name in crate::builtins::builtin_graph_names() {
            let graph = load_graph(name, repo.path()).unwrap();
            let description = graph.description.unwrap_or_default();
            assert!(
                !description.is_empty() && !description.contains('\n'),
                "{name} needs a one-line description"
            );
        }
    }

    #[test]
    fn a_graph_file_reads_its_description_beside_its_steps() {
        let repo = TempDir::new().unwrap();
        let graphs = repo.path().join(".lf/graphs");
        fs::create_dir_all(&graphs).unwrap();
        fs::write(
            graphs.join("ship-api.yaml"),
            "description: Build the endpoint, then deliver.\nsteps:\n- implement\n- interactive: demo\n",
        )
        .unwrap();
        fs::write(graphs.join("bare.yaml"), "- implement\n").unwrap();
        fs::write(
            graphs.join("odd.yaml"),
            "description: [a]\nsteps: [implement]\n",
        )
        .unwrap();

        let described = load_graph("ship-api", repo.path()).unwrap();
        assert_eq!(
            described.description.as_deref(),
            Some("Build the endpoint, then deliver.")
        );
        assert_eq!(described.items.len(), 2);
        assert!(described.items[1].interactive);
        assert_eq!(load_graph("bare", repo.path()).unwrap().description, None);
        let error = load_graph("odd", repo.path()).unwrap_err().to_string();
        assert!(error.contains("description must be one line"), "{error}");
    }

    #[test]
    fn portable_graph_names_coexist_and_alias_cycles_fail() {
        let repo = TempDir::new().unwrap();
        let graphs = repo.path().join(".lf/flows/team");
        fs::create_dir_all(&graphs).unwrap();
        fs::write(graphs.join("ship.yaml"), "- implement\n").unwrap();
        for name in ["team/ship", "team-ship"] {
            assert_eq!(
                super::load_authored_graph(name, repo.path()).unwrap().name,
                "team/ship"
            );
            assert_eq!(
                super::customize(name, repo.path()).unwrap(),
                graphs.join("ship.yaml")
            );
        }
        fs::write(graphs.join("ship.yaml"), "- graph: team-ship\n").unwrap();
        assert!(super::load_authored_graph("team/ship", repo.path())
            .unwrap_err()
            .to_string()
            .contains("cycle detected"));
        fs::write(repo.path().join(".lf/flows/team-ship.yml"), "- qa\n").unwrap();
        let graph = super::load_authored_graph("team/ship", repo.path()).unwrap();
        assert_eq!(graph.name, "team/ship");
        let steps = compile_graph(&graph, repo.path()).unwrap();
        assert!(matches!(&steps[..], [ConcreteStep::Skill(skill)] if skill.skill.name() == "qa"));
        assert_eq!(
            super::load_authored_graph("team-ship", repo.path())
                .unwrap()
                .name,
            "team-ship"
        );
        assert_eq!(
            super::customize("team-ship", repo.path()).unwrap(),
            repo.path().join(".lf/flows/team-ship.yml")
        );
    }

    #[test]
    fn portable_repository_graph_only_overrides_identical_builtin_name() {
        let repo = TempDir::new().unwrap();
        let path = repo.path().join(".lf/flows/task/design.yaml");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "- cmd: sync\n").unwrap();
        assert_eq!(
            super::load_authored_graph("task/design", repo.path())
                .unwrap()
                .name,
            "task/design"
        );
        assert_eq!(
            super::load_authored_graph("task-design", repo.path())
                .unwrap()
                .name,
            "task-design"
        );
        assert_eq!(
            super::find_graph_source_path("task-design", repo.path()).unwrap(),
            None
        );
        let dashed = repo.path().join(".lf/flows/task-design.yaml");
        fs::write(&dashed, "- cmd: sync\n").unwrap();
        assert_eq!(
            super::customize("task-design", repo.path()).unwrap(),
            dashed
        );
    }

    #[test]
    fn portable_graph_fallback_reports_only_real_ambiguity() {
        let repo = TempDir::new().unwrap();
        for name in ["a/b-c", "a-b/c"] {
            let path = repo.path().join(format!(".lf/graphs/{name}.yaml"));
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "- implement\n").unwrap();
            assert_eq!(
                super::load_authored_graph(name, repo.path()).unwrap().name,
                name
            );
        }
        let error = super::load_authored_graph("a-b-c", repo.path())
            .unwrap_err()
            .to_string();
        assert!(error.contains("a/b-c") && error.contains("a-b/c"));
    }

    #[test]
    fn portable_untyped_lookup_prefers_exact_names_before_kind() {
        let repo = TempDir::new().unwrap();
        fs::create_dir_all(repo.path().join(".lf/graphs/team")).unwrap();
        fs::create_dir_all(repo.path().join(".lf/skills/team")).unwrap();
        let path = repo.path().join(".lf/graphs/team/work.yaml");
        fs::write(&path, "- implement\n").unwrap();
        fs::write(repo.path().join(".lf/skills/team-work.md"), "Dash skill").unwrap();
        assert_eq!(
            load_graph("team/work", repo.path()).unwrap().name,
            "team/work"
        );
        assert_eq!(
            load_skill("team/work", repo.path()).unwrap().name,
            "team-work"
        );
        assert!(matches!(
            crate::definition::resolve_definition(repo.path(), "team-work", None).unwrap(),
            super::Target::Skill(_)
        ));
        fs::write(repo.path().join(".lf/skills/team/work.md"), "Slash skill").unwrap();
        assert!(matches!(
            crate::definition::resolve_definition(repo.path(), "team/work", None).unwrap(),
            super::Target::Graph(_)
        ));
        fs::write(&path, "broken: [").unwrap();
        assert!(load_graph("team/work", repo.path()).is_err());
        assert!(matches!(
            crate::definition::resolve_definition(repo.path(), "team-work", None).unwrap(),
            super::Target::Skill(_)
        ));
    }

    #[test]
    fn load_skill_finds_repo_local_skill() {
        let tmp = TempDir::new().unwrap();
        let skills_dir = tmp.path().join(".lf/skills");
        fs::create_dir_all(&skills_dir).unwrap();
        fs::write(skills_dir.join("myskill.md"), "# My Skill\nDo the thing.").unwrap();

        let skill = load_skill("myskill", tmp.path()).unwrap();
        assert_eq!(skill.name, "myskill");
        assert!(skill.content.contains("Do the thing"));
    }

    #[test]
    fn interactive_items_are_steps_named_by_their_skill_or_id() {
        let tmp = TempDir::new().unwrap();
        let graphs = tmp.path().join(".lf/graphs");
        fs::create_dir_all(&graphs).unwrap();
        fs::write(
            graphs.join("review.yaml"),
            "- interactive: explore\n- interactive: {name: demo, id: final-demo, agent: codex}\n",
        )
        .unwrap();
        let graph = load_graph("review", tmp.path()).unwrap();
        let StepTarget::Skill(demo) = &graph.items[1].target else {
            panic!("demo is a skill step");
        };
        assert_eq!(
            demo.occurrence.as_ref().unwrap().values["agent"].as_str(),
            Some("codex")
        );
        let items = compile_graph(&graph, tmp.path()).unwrap();
        let steps: Vec<_> = items
            .iter()
            .filter_map(|item| match item {
                ConcreteStep::Breakpoint(stop) => Some(stop.name.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(steps, ["after-explore", "after-final-demo"]);
        let ConcreteStep::Skill(demo) = &items[2] else {
            panic!("demo compiles to a skill step");
        };
        assert_eq!(
            demo.skill.occurrence().unwrap().values["agent"].as_str(),
            Some("codex")
        );

        fs::write(
            graphs.join("retired.yaml"),
            "- step:\n    name: explore\n    human: true\n",
        )
        .unwrap();
        let error = load_graph("retired", tmp.path()).unwrap_err();
        assert!(error.to_string().contains("retired"), "{error}");
        fs::write(graphs.join("item.yaml"), "- human: explore\n").unwrap();
        let error = load_graph("item", tmp.path()).unwrap_err();
        assert!(error.to_string().contains("- checkpoint"), "{error}");
    }

    #[test]
    fn loop_blocks_return_to_their_first_step() {
        let tmp = TempDir::new().unwrap();
        let graphs = tmp.path().join(".lf/graphs");
        fs::create_dir_all(&graphs).unwrap();
        let compile = |body: &str| {
            fs::write(graphs.join("loop-proof.yaml"), body).unwrap();
            load_graph("loop-proof", tmp.path()).and_then(|graph| compile_graph(&graph, tmp.path()))
        };
        let edges = |steps: &[ConcreteStep]| -> Vec<(String, usize)> {
            steps
                .iter()
                .filter_map(|step| match step {
                    ConcreteStep::Skill(skill) => {
                        Some((skill.skill.name().to_owned(), skill.returns?))
                    }
                    _ => None,
                })
                .collect()
        };
        let pursue = compile_graph(&load_graph("pursue", tmp.path()).unwrap(), tmp.path()).unwrap();
        assert_eq!(
            edges(&pursue),
            [
                ("implement".to_string(), 1),
                ("concept-review".to_string(), 2)
            ]
        );

        // A block's last step returns to its first; nesting needs no names.
        let nested = compile(
            "- kickoff\n- loop:\n    - loop:\n        - implement\n        - cmd: sync\n        - realign\n    - qa\n    - concept-review\n- review-and-publish\n",
        )
        .unwrap();
        assert_eq!(
            edges(&nested),
            [
                ("realign".to_string(), 2),
                ("concept-review".to_string(), 4)
            ]
        );
        fs::write(
            graphs.join("routed.yaml"),
            "- implement\n- xor:\n    paths:\n      check:\n        description: Check the work\n        steps: [qa, demo]\n",
        )
        .unwrap();
        let composed =
            compile("- kickoff\n- loop:\n    - graph: routed\n    - realign\n    - breakpoint\n")
                .unwrap();
        assert_eq!(super::return_target(&composed, 4), Some(1));

        for body in [
            "- loop:\n    - implement\n",
            "- loop:\n    - implement\n    - cmd: sync\n",
        ] {
            let error = compile(body).unwrap_err().to_string();
            assert!(error.contains("last step decides"), "{body}: {error}");
        }

        // The released `loop: <step>` after the work names its replacement.
        for (body, expected) in [
            ("- implement\n- loop: implement\n", "write a `loop:` block"),
            (
                "- implement\n- loop: implement\n  step: gate\n",
                "write a `loop:` block",
            ),
            (
                "- loop:\n    - implement\n    - gate\n  step: gate\n",
                "takes only its steps",
            ),
            (
                "- implement\n- step: {name: gate, repeat: {from: implement}}\n",
                "repeat is retired",
            ),
        ] {
            let error = compile(body).unwrap_err().to_string();
            assert!(error.contains(expected), "{error}");
        }
    }

    #[test]
    fn step_settings_inside_a_loop_block_have_addresses() {
        let mut document: Value = serde_yaml_ng::from_str(
            "- loop:\n    - step: {name: implement, agent: codex}\n    - loop:\n        - step: {name: qa, id: check}\n        - gate\n    - gate\n",
        )
        .unwrap();
        let mut seen = Vec::new();
        super::visit_preferences(&mut document, "", &mut |address, _| {
            seen.push(address.to_string());
            Ok(())
        })
        .unwrap();
        assert_eq!(seen, ["position:/0/0", "id:check"]);
    }

    #[test]
    fn graph_steps_ignore_retired_skill_capabilities() {
        let tmp = TempDir::new().unwrap();
        let graphs = tmp.path().join(".lf/graphs");
        fs::create_dir_all(&graphs).unwrap();
        fs::write(
            graphs.join("fake-implementation.yaml"),
            "- step:\n    name: design\n    capabilities: [task_implementation]\n",
        )
        .unwrap();

        let graph = load_graph("fake-implementation", tmp.path()).expect("load graph");
        let steps = compile_graph(&graph, tmp.path()).expect("compile graph");

        assert!(matches!(
            &steps[0],
            ConcreteStep::Skill(skill) if skill.skill.name() == "design"
        ));
    }

    #[test]
    fn nested_expansion_preserves_stage_identity() {
        let tmp = TempDir::new().unwrap();
        let graphs = tmp.path().join(".lf/graphs");
        fs::create_dir_all(&graphs).unwrap();
        fs::write(
            graphs.join("inner.yaml"),
            "- step:\n    id: revise\n    name: implement\n- interactive:\n    id: review_kickoff\n    name: explore\n",
        )
        .unwrap();
        fs::write(graphs.join("outer.yaml"), "- graph: inner\n").unwrap();

        let graph = load_graph("outer", tmp.path()).unwrap();
        let items = compile_graph(&graph, tmp.path()).unwrap();
        let ConcreteStep::Skill(step) = &items[1] else {
            panic!("nested review node must compile to a skill")
        };
        assert_eq!(step.id.as_deref(), Some("review_kickoff"));
        assert_eq!(step.sources, vec!["outer", "inner"]);
    }

    #[test]
    fn checkpoint_stops_like_breakpoint() {
        let tmp = TempDir::new().unwrap();
        let graphs = tmp.path().join(".lf/graphs");
        fs::create_dir_all(&graphs).unwrap();
        fs::write(
            graphs.join("review.yaml"),
            "- explore\n- checkpoint: review\n- explore\n- checkpoint\n",
        )
        .unwrap();
        let graph = load_graph("review", tmp.path()).unwrap();
        let steps = compile_graph(&graph, tmp.path()).unwrap();
        assert_eq!(
            crate::task_graph::WorkflowOutline::of(&steps, |_| None).breakpoints,
            ["review", "after-explore"]
        );
    }

    #[test]
    fn unnamed_breakpoints_leave_later_authored_names_available() {
        let tmp = TempDir::new().unwrap();
        let graphs = tmp.path().join(".lf/graphs");
        fs::create_dir_all(&graphs).unwrap();
        let compile = |body| {
            fs::write(graphs.join("review.yaml"), body).unwrap();
            let graph = load_graph("review", tmp.path())?;
            compile_graph(&graph, tmp.path())
        };
        let steps = compile("- breakpoint\n- explore\n").unwrap();
        assert_eq!(
            crate::task_graph::WorkflowOutline::of(&steps, |_| None).breakpoints,
            ["breakpoint"]
        );
        let steps = compile("- explore\n- breakpoint\n- breakpoint: after-explore\n").unwrap();
        assert_eq!(
            crate::task_graph::WorkflowOutline::of(&steps, |_| None).breakpoints,
            ["after-explore#2", "after-explore"]
        );
        // `--from` takes the name as one shell word.
        let steps = compile("- cmd: land --wait-and-fix\n- breakpoint\n").unwrap();
        assert_eq!(
            crate::task_graph::WorkflowOutline::of(&steps, |_| None).breakpoints,
            ["after-land-wait-and-fix"]
        );
        for body in [
            "- breakpoint: explore\n- explore\n",
            "- breakpoint: ready\n- breakpoint: ready\n",
        ] {
            assert!(compile(body)
                .unwrap_err()
                .to_string()
                .contains("ambiguous breakpoint name"));
        }
    }

    #[test]
    fn only_breakpoint_is_recognized_as_a_breakpoint_mapping() {
        for source in ["- wait: review", "- break: review"] {
            let value = serde_yaml_ng::from_str(source).unwrap();
            assert!(matches!(
                parse_graph_items(&value),
                Err(LoadError::InvalidGraph(_))
            ));
        }
    }

    #[test]
    fn compiled_occurrence_ids_are_unique_and_skill_only() {
        let tmp = TempDir::new().unwrap();
        let graphs = tmp.path().join(".lf/graphs");
        fs::create_dir_all(&graphs).unwrap();
        fs::write(
            graphs.join("inner.yaml"),
            "- interactive:\n    id: review_kickoff\n    name: explore\n",
        )
        .unwrap();
        fs::write(
            graphs.join("duplicate.yaml"),
            "- graph: inner\n- graph: inner\n",
        )
        .unwrap();
        let duplicate = load_graph("duplicate", tmp.path()).unwrap();
        let steps = compile_graph(&duplicate, tmp.path()).unwrap();
        let captured = crate::task_graph::CapturedGraph {
            name: "duplicate".into(),
            steps,
            ephemeral: false,
            leaves_work_open: false,
        };
        assert_eq!(
            captured
                .find("after-review_kickoff")
                .unwrap()
                .cursor()
                .index,
            1
        );
        assert_eq!(
            captured
                .find("after-review_kickoff#2")
                .unwrap()
                .cursor()
                .index,
            3
        );
        let (ConcreteStep::Skill(first), ConcreteStep::Skill(second)) =
            (&captured.steps[0], &captured.steps[2])
        else {
            panic!("two review workers")
        };
        assert_eq!(first.skill.occurrence(), second.skill.occurrence());
        fs::write(
            graphs.join("duplicate.yaml"),
            "- step: {name: explore, id: same}\n- step: {name: demo, id: same}\n",
        )
        .unwrap();
        let duplicate = load_graph("duplicate", tmp.path()).unwrap();
        assert!(compile_graph(&duplicate, tmp.path())
            .unwrap_err()
            .to_string()
            .contains("duplicate step id"));

        fs::write(graphs.join("invalid.yaml"), "- cmd: sync\n  id: review\n").unwrap();
        assert!(load_graph("invalid", tmp.path())
            .unwrap_err()
            .to_string()
            .contains("valid only on skill nodes"));
    }

    #[test]
    fn load_skill_rejects_legacy_colon_form() {
        let tmp = TempDir::new().unwrap();
        let skills_dir = tmp.path().join(".lf/skills/gstack");
        fs::create_dir_all(&skills_dir).unwrap();
        fs::write(
            skills_dir.join("office-hours.md"),
            "---\ninteractive: false\n---\n# Office Hours\nDo the thing.\n",
        )
        .unwrap();

        // The colon form is no longer accepted; users must use `/`.
        let err = load_skill("gstack:office-hours", tmp.path()).unwrap_err();
        assert!(matches!(err, LoadError::SkillNotFound(_)));
    }

    #[test]
    fn load_skill_finds_namespaced_skill_with_slash() {
        let tmp = TempDir::new().unwrap();
        let skills_dir = tmp.path().join(".lf/skills/gstack");
        fs::create_dir_all(&skills_dir).unwrap();
        fs::write(
            skills_dir.join("office-hours.md"),
            "---\ninteractive: false\n---\n# Office Hours\nDo the thing.\n",
        )
        .unwrap();

        let skill = load_skill("gstack/office-hours", tmp.path()).unwrap();
        assert_eq!(skill.name, "gstack/office-hours");
        assert!(skill.content.contains("Do the thing"));
    }

    #[test]
    fn load_skill_finds_builtin_skill() {
        // Builtin skills like "unbreak", "implement" should be available everywhere
        let tmp = TempDir::new().unwrap();

        let result = load_skill("unbreak", tmp.path());
        assert!(
            result.is_ok(),
            "builtin 'unbreak' skill should be found: {:?}",
            result.err()
        );
    }

    #[test]
    fn load_skill_finds_all_builtins() {
        let tmp = TempDir::new().unwrap();
        for name in loopflow_definitions::builtins::builtin_skill_names() {
            let result = load_skill(name, tmp.path());
            assert!(
                result.is_ok(),
                "builtin '{}' skill should be found: {:?}",
                name,
                result.err()
            );
        }
    }

    #[test]
    fn load_skill_parses_frontmatter_agent() {
        let tmp = TempDir::new().unwrap();
        let skills_dir = tmp.path().join(".lf/skills");
        fs::create_dir_all(&skills_dir).unwrap();
        fs::write(
            skills_dir.join("fast.md"),
            r#"---
agent: claude:haiku
---
# Fast Skill
Do it quickly.
"#,
        )
        .unwrap();

        let skill = load_skill("fast", tmp.path()).unwrap();
        assert_eq!(skill.agent, Some("claude:haiku".to_string()));
    }

    #[test]
    fn load_skill_parses_bare_model_policy() {
        let tmp = TempDir::new().unwrap();
        let skills_dir = tmp.path().join(".lf/skills");
        fs::create_dir_all(&skills_dir).unwrap();
        fs::write(
            skills_dir.join("fast.md"),
            r#"---
agent: codex:o3
---
# Fast Skill
Do it quickly.
"#,
        )
        .unwrap();

        let skill = load_skill("fast", tmp.path()).unwrap();
        assert_eq!(skill.agent, Some("codex:o3".to_string()));
    }

    #[test]
    fn load_skill_ignores_retired_frontmatter_interactive() {
        let tmp = TempDir::new().unwrap();
        let skills_dir = tmp.path().join(".lf/skills");
        fs::create_dir_all(&skills_dir).unwrap();
        fs::write(
            skills_dir.join("design.md"),
            r#"---
interactive: true
---
# Design Skill
Design the feature.
"#,
        )
        .unwrap();

        let skill = load_skill("design", tmp.path()).unwrap();
        assert_eq!(skill.name, "design");
        assert!(skill.content.contains("Design the feature."));
    }

    #[test]
    fn load_skill_ignores_retired_capabilities_frontmatter() {
        let tmp = TempDir::new().unwrap();
        let skills_dir = tmp.path().join(".lf/skills");
        fs::create_dir_all(&skills_dir).unwrap();
        fs::write(
            skills_dir.join("design.md"),
            r#"---
action_style: exploratory
capabilities: [task_implementation]
---
# Design Skill
Design the feature.
"#,
        )
        .unwrap();

        let skill = load_skill("design", tmp.path()).unwrap();
        assert_eq!(skill.action_style.as_deref(), Some("exploratory"));
        assert!(skill.content.contains("Design the feature."));
    }

    #[test]
    fn load_skill_not_found_error_message() {
        let tmp = TempDir::new().unwrap();

        let result = load_skill("nonexistent", tmp.path());
        assert!(result.is_err());

        let err = result.unwrap_err();
        assert!(err.to_string().contains("nonexistent"));
        assert!(err.to_string().contains("not found"));
    }

    #[test]
    fn load_graph_finds_builtin_graph() {
        let tmp = TempDir::new().unwrap();
        let result = load_graph("pursue", tmp.path());
        assert!(
            result.is_ok(),
            "builtin 'pursue' graph should be found: {:?}",
            result.err()
        );
    }

    #[test]
    fn load_skill_falls_back_to_agent_skills() {
        let tmp = TempDir::new().unwrap();
        let skill_dir = tmp.path().join(".agents/skills/my-tool");
        fs::create_dir_all(&skill_dir).unwrap();
        fs::write(
            skill_dir.join("SKILL.md"),
            "---\nname: my-tool\n---\nDo the thing.",
        )
        .unwrap();

        let skill = load_skill("my-tool", tmp.path()).unwrap();
        assert_eq!(skill.name, "my-tool");
        assert!(skill.content.contains("Do the thing."));
    }

    #[test]
    fn incident_repairs_investigates_and_plans_without_expanding_delivery() {
        let tmp = TempDir::new().unwrap();
        let steps =
            compile_graph(&load_graph("incident", tmp.path()).unwrap(), tmp.path()).unwrap();
        let names: Vec<_> = steps
            .iter()
            .map(|step| match step {
                ConcreteStep::Skill(step) => step.skill.name(),
                _ => panic!("incident should contain only repair, analysis and planning"),
            })
            .collect();
        assert_eq!(names, ["unbreak", "5whys", "launch-plan"]);
    }

    #[test]
    fn vsm_operation_captures_five_functions_without_a_loop() {
        let tmp = TempDir::new().unwrap();
        let steps =
            compile_graph(&load_graph("vsm-operate", tmp.path()).unwrap(), tmp.path()).unwrap();
        let names: Vec<_> = steps
            .iter()
            .map(|step| {
                let ConcreteStep::Skill(step) = step else {
                    panic!("VSM should contain only its five skills");
                };
                assert_eq!(step.sources, ["vsm-operate"]);
                assert!(step.returns.is_none());
                assert!(matches!(step.skill, CapturedSkill::Builtin { .. }));
                let content = step.skill.resolved().unwrap().content;
                assert!(content.contains("lf work list --named --json"));
                assert!(content.contains("LF_GRAPH_ID"));
                step.skill.name()
            })
            .collect();
        assert_eq!(names, ["s1", "s2", "s3", "s4", "s5"]);
    }

    #[test]
    fn captured_source_needs_a_body_or_frozen_content() {
        let mut value = serde_json::json!({
            "name": "qa",
            "source": { "path": "qa.md", "dialect": "loopflow", "frontmatter": "extends: lf:qa" }
        });
        assert!(serde_json::from_value::<CapturedSkill>(value.clone()).is_err());
        value["content"] = "".into();
        let frozen: CapturedSkill = serde_json::from_value(value).unwrap();
        assert_eq!(frozen.resolved().unwrap().content, "");
    }

    #[test]
    fn bare_steps_select_at_parse_and_read_the_file_at_capture() {
        let tmp = TempDir::new().unwrap();
        let repo = tmp.path();
        let error =
            parse_graph_items(&serde_yaml_ng::from_str("- missing-92137").unwrap()).unwrap_err();
        assert!(matches!(error, LoadError::TargetNotFound(name) if name == "missing-92137"));
        fs::create_dir_all(repo.join(".lf/skills")).unwrap();
        fs::create_dir_all(repo.join(".lf/flows")).unwrap();
        fs::write(repo.join(".lf/flows/check.yaml"), "- malformed").unwrap();
        fs::write(
            repo.join(".lf/skills/malformed.md"),
            "---\nagent: [\n---\nBody",
        )
        .unwrap();
        let graph = load_graph("check", repo).unwrap();
        let error = compile_graph(&graph, repo).unwrap_err();
        assert!(matches!(error, LoadError::InvalidSkill(_)));
        assert_eq!(
            error.to_string(),
            load_skill("malformed", repo).unwrap_err().to_string()
        );
        assert!(matches!(
            super::parse_inline_graph("- step: {name: qa, action_style: [x]}", repo),
            Err(LoadError::InvalidGraph(_))
        ));
    }

    #[test]
    fn shortcut_graph_captures_the_same_skill_as_direct_execution() {
        let tmp = TempDir::new().unwrap();
        let repo = tmp.path();
        fs::create_dir_all(repo.join(".lf/skills")).unwrap();
        for override_file in [false, true] {
            if override_file {
                fs::write(repo.join(".lf/skills/repo-operate.md"), "Local operation").unwrap();
            }
            let super::Target::Skill(mut expected) =
                crate::definition::resolve_definition(repo, "operate", None).unwrap()
            else {
                panic!("expected a skill")
            };
            let graph = load_graph("operate", repo).unwrap();
            let steps = compile_graph(&graph, repo).unwrap();
            let [ConcreteStep::Skill(step)] = steps.as_slice() else {
                panic!("expected one step")
            };
            assert_eq!(step.skill.name(), "repo-operate");
            assert_eq!(expected.source.is_some(), override_file);
            expected.occurrence = step.skill.occurrence().cloned().map(Box::new);
            assert_eq!(step.skill.resolved().unwrap(), expected);
        }
    }

    #[test]
    fn captured_bindings_survive_checkout_changes() {
        let tmp = TempDir::new().unwrap();
        let repo = tmp.path();
        let skills = repo.join(".lf/skills");
        fs::create_dir_all(&skills).unwrap();
        fs::write(skills.join("custom.md"), "Original").unwrap();
        let graph = super::parse_inline_graph(
            "- implement\n- step: {name: implement, id: write, action_style: exploratory}\n- step: {name: custom, action_style: deliberate}\n",
            repo,
        ).unwrap();
        let steps = compile_graph(&graph, repo).unwrap();
        let json = serde_json::to_string(&steps).unwrap();
        let steps: Vec<ConcreteStep> = serde_json::from_str(&json).unwrap();
        let [ConcreteStep::Skill(bare), ConcreteStep::Skill(mapped), ConcreteStep::Skill(file)] =
            steps.as_slice()
        else {
            panic!("expected three skills")
        };
        let mut expected = load_skill("implement", repo).unwrap();
        fs::write(skills.join("implement.md"), "Shadow").unwrap();
        fs::write(skills.join("custom.md"), "Edited").unwrap();

        assert_eq!(
            serde_json::to_value(&bare.skill).unwrap(),
            serde_json::json!({
                "name": "implement", "occurrence": bare.skill.occurrence(),
            })
        );
        expected.occurrence = bare.skill.occurrence().cloned().map(Box::new);
        assert_eq!(bare.skill.resolved().unwrap(), expected);
        let occurrence = mapped.skill.occurrence().unwrap();
        assert_eq!(occurrence.values["action_style"], "exploratory");
        assert_eq!(
            serde_json::to_value(&mapped.skill).unwrap(),
            serde_json::json!({
                "name": "implement", "occurrence": occurrence,
            })
        );
        expected.occurrence = Some(Box::new(occurrence.clone()));
        expected.action_style = Some("exploratory".into());
        assert_eq!(mapped.skill.resolved().unwrap(), expected);
        let resolved = file.skill.resolved().unwrap();
        assert_eq!(resolved.content, "Original");
        assert_eq!(resolved.action_style.as_deref(), Some("deliberate"));
    }

    #[test]
    fn captured_extensions_freeze_only_the_direct_addendum() {
        let tmp = TempDir::new().unwrap();
        let repo = tmp.path();
        let skills = repo.join(".lf/skills");
        fs::create_dir_all(&skills).unwrap();
        for (name, parent) in [
            ("qa", "builtin"),
            ("implement", "implement"),
            ("check", "lf:qa"),
            ("probe", "unbreak"),
            ("chain", "qa"),
        ] {
            fs::write(
                skills.join(format!("{name}.md")),
                format!("---\nextends: {parent}\nagent: codex\ndocs: []\n---\nAdd {name}\n"),
            )
            .unwrap();
        }
        let graph = super::parse_inline_graph(
            "- qa\n- implement\n- step: {name: check, action_style: exploratory}\n- probe\n- chain\n",
            repo,
        ).unwrap();
        let steps = compile_graph(&graph, repo).unwrap();
        let steps: Vec<ConcreteStep> =
            serde_json::from_value(serde_json::to_value(steps).unwrap()).unwrap();
        let captured = steps
            .iter()
            .map(|step| {
                let ConcreteStep::Skill(step) = step else {
                    panic!("expected skill")
                };
                (&step.skill, load_skill(step.skill.name(), repo).unwrap())
            })
            .collect::<Vec<_>>();
        fs::remove_dir_all(skills).unwrap();
        for (skill, mut expected) in captured {
            let stored = serde_json::to_value(skill).unwrap();
            if skill.name() == "chain" {
                assert!(stored["content"].is_string());
                assert!(stored["source"].get("body").is_none());
            } else {
                assert!(stored.get("content").is_none());
                assert_eq!(stored["source"]["body"], format!("Add {}\n", skill.name()));
                let parent = match skill.name() {
                    "probe" => "unbreak",
                    "implement" => "implement",
                    _ => "qa",
                };
                assert!(stored["source"]["frontmatter"]
                    .as_str()
                    .unwrap()
                    .contains(&format!("extends: lf:{parent}")));
            }
            expected.occurrence = skill.occurrence().cloned().map(Box::new);
            if skill.name() == "check" {
                expected.action_style = Some("exploratory".into());
            }
            let resolved = skill.resolved().unwrap();
            assert_eq!(resolved.version(), expected.version());
            assert_eq!(resolved, expected);
            // Older captures keep the complete merged text even without an addendum.
            let frozen: CapturedSkill =
                serde_json::from_value(serde_json::to_value(&expected).unwrap()).unwrap();
            assert_eq!(frozen.resolved().unwrap(), expected);
        }
    }

    #[test]
    fn load_graph_compiles_all_builtin_graphs() {
        let tmp = TempDir::new().unwrap();
        for name in loopflow_definitions::builtins::builtin_graph_names() {
            let graph = load_graph(name, tmp.path());
            assert!(
                graph.is_ok(),
                "builtin graph '{}' should load: {:?}",
                name,
                graph.err()
            );
            let graph = graph.unwrap();
            let compiled = compile_graph(&graph, tmp.path());
            assert!(
                compiled.is_ok(),
                "builtin graph '{}' should compile: {:?}",
                name,
                compiled.err()
            );
            assert_captured(&compiled.unwrap());
        }

        fn assert_captured(items: &[ConcreteStep]) {
            for item in items {
                match item {
                    ConcreteStep::Skill(skill) => assert!(
                        matches!(skill.skill, CapturedSkill::Builtin { .. })
                            && !skill.skill.resolved().unwrap().content.is_empty(),
                        "missing captured skill {}",
                        skill.skill.name(),
                    ),
                    ConcreteStep::Breakpoint(stop) => assert!(!stop.name.is_empty()),
                    ConcreteStep::Command(op) => assert!(!op.item.command.is_empty()),
                    ConcreteStep::Xor(branch) => {
                        assert!(matches!(branch.router, CapturedSkill::Builtin { .. }));
                        assert!(!branch.router.resolved().unwrap().content.is_empty());
                        for path in branch.paths.values() {
                            assert_captured(&path.steps);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn retired_and_step_is_rejected() {
        let yaml = r#"
- and:
    branches:
      - step: implement
      - step: review
"#;
        let value: Value = serde_yaml_ng::from_str(yaml).unwrap();
        let error = parse_graph_items(&value).expect_err("and steps are retired");
        assert!(error.to_string().contains(
            "flow item mapping must include step, checkpoint, loop, cmd, flow, xor, or interactive"
        ));
    }

    #[test]
    fn unimplemented_or_step_is_rejected() {
        let yaml = r#"
- or:
    paths:
      fix:
        step: implement
        description: "Fix it"
"#;
        let value: Value = serde_yaml_ng::from_str(yaml).unwrap();
        let error = parse_graph_items(&value).expect_err("or steps are not supported");
        assert!(error.to_string().contains(
            "flow item mapping must include step, checkpoint, loop, cmd, flow, xor, or interactive"
        ));
    }

    #[test]
    fn generic_loop_step_is_rejected() {
        let yaml = r#"
- loop:
    steps: [implement]
    exit:
      paths:
        done:
          description: "Done"
"#;
        let value: Value = serde_yaml_ng::from_str(yaml).unwrap();
        let error = parse_graph_items(&value).expect_err("generic loops are retired");
        assert!(error.to_string().contains("write a `loop:` block"));
    }

    #[test]
    fn parse_command_mapping_accepts_command_and_args() {
        let yaml = r#"
- cmd: land --no-wait
"#;
        let value: Value = serde_yaml_ng::from_str(yaml).unwrap();
        let items = parse_graph_items(&value).unwrap();
        assert_eq!(items.len(), 1);

        match &items[0] {
            Step {
                target: StepTarget::Command(item),
                ..
            } => {
                assert_eq!(item.command, "land");
                assert_eq!(item.args, vec!["--no-wait"]);
            }
            other => panic!("expected command item, got {other:?}"),
        }
    }

    #[test]
    fn parse_xor_with_graph_paths() {
        let yaml = r#"
- qa
- triage
- xor:
    paths:
      fix:
        graph: qa-fix
        description: "Blocking issues found, fix before deploy"
      deploy:
        graph: deploy
        description: "Clean enough to ship"
"#;
        let value: Value = serde_yaml_ng::from_str(yaml).unwrap();
        let items = parse_graph_items(&value).unwrap();
        assert_eq!(items.len(), 3);

        match &items[2] {
            Step {
                target: StepTarget::Xor(branch),
                ..
            } => {
                assert_eq!(branch.paths.len(), 2);
                let fix = &branch.paths["fix"];
                assert!(
                    matches!(&fix.steps[0].target, StepTarget::Graph(graph) if graph.name == "qa-fix")
                );
                assert_eq!(fix.description, "Blocking issues found, fix before deploy");
                let deploy = &branch.paths["deploy"];
                assert!(
                    matches!(&deploy.steps[0].target, StepTarget::Graph(graph) if graph.name == "deploy")
                );
                assert_eq!(deploy.description, "Clean enough to ship");
            }
            other => panic!("expected Xor, got {other:?}"),
        }
    }

    #[test]
    fn parse_xor_with_skill_path() {
        let yaml = r#"
- xor:
    paths:
      skip:
        skill: gate
        description: "Just run gate"
      full:
        graph: build
        description: "Full build"
"#;
        let value: Value = serde_yaml_ng::from_str(yaml).unwrap();
        let items = parse_graph_items(&value).unwrap();
        assert_eq!(items.len(), 1);

        match &items[0] {
            Step {
                target: StepTarget::Xor(branch),
                ..
            } => {
                let skip = &branch.paths["skip"];
                assert_eq!(
                    skip.steps,
                    vec![Step::new(StepTarget::Skill(SkillReference::named("gate")))]
                );
                let full = &branch.paths["full"];
                assert!(
                    matches!(&full.steps[0].target, StepTarget::Graph(graph) if graph.name == "build")
                );
            }
            other => panic!("expected Xor, got {other:?}"),
        }
    }

    #[test]
    fn parse_xor_rejects_both_graph_and_skill() {
        let yaml = r#"
- xor:
    paths:
      bad:
        graph: build
        skill: gate
        description: "invalid"
"#;
        let value: Value = serde_yaml_ng::from_str(yaml).unwrap();
        let result = parse_graph_items(&value);
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("graph") && err.contains("skill"),
            "expected error about both graph and skill, got: {err}"
        );
    }

    #[test]
    fn parse_xor_allows_silence_path() {
        let yaml = r#"
- xor:
    paths:
      silence:
        description: "no action needed"
"#;
        let value: Value = serde_yaml_ng::from_str(yaml).unwrap();
        let result = parse_graph_items(&value);
        assert!(
            result.is_ok(),
            "path with only description should be valid (silence path)"
        );
    }

    #[test]
    fn parse_xor_rejects_missing_description() {
        let yaml = r#"
- xor:
    paths:
      bad:
        graph: build
"#;
        let value: Value = serde_yaml_ng::from_str(yaml).unwrap();
        let result = parse_graph_items(&value);
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("description"),
            "expected error about missing description, got: {err}"
        );
    }

    #[test]
    fn parse_xor_accepts_inline_skills() {
        let yaml = r#"
- xor:
    paths:
      tune:
        description: "Adjust the chord"
        steps:
          - implement
          - review
"#;
        let value: Value = serde_yaml_ng::from_str(yaml).unwrap();
        let items = parse_graph_items(&value).unwrap();

        let Step {
            target: StepTarget::Xor(xor_def),
            ..
        } = &items[0]
        else {
            panic!("expected xor item");
        };
        let tune = &xor_def.paths["tune"];
        assert_eq!(tune.steps.len(), 2);
        assert_eq!(
            tune.steps[0],
            Step::new(StepTarget::Skill(SkillReference::named("implement")))
        );
        assert_eq!(
            tune.steps[1],
            Step::new(StepTarget::Skill(SkillReference::named("review")))
        );
    }

    #[test]
    fn parse_xor_rejects_multiple_targets() {
        let yaml = r#"
- xor:
    paths:
      bad:
        description: "invalid"
        skill: implement
        steps:
          - review
"#;
        let value: Value = serde_yaml_ng::from_str(yaml).unwrap();
        let err = parse_graph_items(&value).unwrap_err().to_string();
        assert!(err.contains("flow, skill, or steps"));
    }

    #[test]
    fn loaded_names_and_inline_targets_capture_the_same_branch_behavior() {
        let tmp = TempDir::new().unwrap();
        fs::create_dir_all(tmp.path().join(".lf/graphs")).unwrap();
        fs::create_dir_all(tmp.path().join(".lf/skills")).unwrap();
        fs::write(tmp.path().join(".lf/skills/work.md"), "Captured work").unwrap();
        fs::write(
            tmp.path().join(".lf/graphs/inner.yaml"),
            "- interactive:\n    name: work\n    id: review\n- cmd: land --no-wait\n",
        )
        .unwrap();
        fs::write(tmp.path().join(".lf/graphs/outer.yaml"),
            "- xor:\n    paths:\n      proceed:\n        graph: inner\n        description: Review and deliver\n").unwrap();
        let mut outer = load_graph("outer", tmp.path()).unwrap();
        let named = compile_graph(&outer, tmp.path()).unwrap();
        let inner = load_graph("inner", tmp.path()).unwrap();
        fs::remove_dir_all(tmp.path().join(".lf/graphs")).unwrap();
        assert_eq!(compile_graph(&outer, tmp.path()).unwrap(), named);
        let Step {
            target: StepTarget::Xor(branch),
            ..
        } = &mut outer.items[0]
        else {
            panic!("YAML xor must compose a Target")
        };
        branch.paths.get_mut("proceed").unwrap().steps = vec![Step::new(StepTarget::Graph(inner))];
        assert_eq!(compile_graph(&outer, tmp.path()).unwrap(), named);
        let ConcreteStep::Xor(branch) = &named[0] else {
            panic!("captured branch")
        };
        let ConcreteStep::Skill(review) = &branch.paths["proceed"].steps[0] else {
            panic!("review")
        };
        assert_eq!(review.id.as_deref(), Some("review"));
        assert!(
            matches!(&branch.paths["proceed"].steps[1], ConcreteStep::Breakpoint(stop) if stop.name == "after-review")
        );
        assert_eq!(review.skill.resolved().unwrap().content, "Captured work");
        assert_eq!(review.sources, ["outer", "inner"]);
        let ConcreteStep::Command(command) = &branch.paths["proceed"].steps[2] else {
            panic!("command")
        };
        assert_eq!(command.item.argv(), ["lf", "land", "--no-wait"]);
    }

    #[test]
    fn compile_xor_keeps_concrete_xor() {
        let tmp = TempDir::new().unwrap();
        let graph = GraphDefinition {
            name: "test-or".to_string(),
            description: None,
            items: vec![
                Step::new(StepTarget::Skill(SkillReference::named("qa"))),
                Step::new(StepTarget::Xor(XorDef {
                    router: None,
                    paths: {
                        let mut m = HashMap::new();
                        m.insert(
                            "fix".to_string(),
                            XorPath {
                                steps: vec![Step::new(StepTarget::Graph(
                                    load_graph("pursue", tmp.path()).unwrap(),
                                ))],
                                description: "Fix it".to_string(),
                            },
                        );
                        m
                    },
                })),
            ],
        };

        let items = compile_graph(&graph, tmp.path()).unwrap();
        assert_eq!(items.len(), 2);
        assert!(matches!(&items[0], ConcreteStep::Skill(_)));
        assert!(matches!(&items[1], ConcreteStep::Xor(_)));

        if let ConcreteStep::Xor(branch) = &items[1] {
            assert_eq!(branch.paths.len(), 1);
            assert_eq!(branch.paths["fix"].description, "Fix it");
        }
    }

    #[test]
    fn build_xor_routing_suffix_sorts_paths() {
        let tmp = TempDir::new().unwrap();
        let branch = compile_branch(
            &XorDef {
                router: None,
                paths: HashMap::from([
                    (
                        "zeta".to_string(),
                        XorPath {
                            steps: Vec::new(),
                            description: "Last".to_string(),
                        },
                    ),
                    (
                        "alpha".to_string(),
                        XorPath {
                            steps: Vec::new(),
                            description: "First".to_string(),
                        },
                    ),
                ]),
            },
            &super::SkillCatalog::discover(Some(tmp.path())).unwrap(),
            &[],
        )
        .unwrap();
        let ConcreteStep::Xor(branch) = super::flatten_resolved(vec![branch]).remove(0) else {
            panic!("expected XOR");
        };
        let suffix = build_xor_routing_suffix(&branch);
        assert!(suffix.find("**alpha**").unwrap() < suffix.find("**zeta**").unwrap());
        assert!(suffix.contains("declared JSON object"));
        assert_eq!(branch.router, CapturedSkill::builtin("xor-route"));
        assert!(branch
            .router
            .resolved()
            .unwrap()
            .content
            .contains("declared JSON object"));
        assert!(branch.paths.values().all(|path| path.steps.is_empty()));
    }

    #[test]
    fn xor_snapshot_preserves_all_routes_and_skills_after_source_deletion() {
        let tmp = TempDir::new().unwrap();
        let graphs = tmp.path().join(".lf/graphs");
        let skills = tmp.path().join(".lf/skills");
        fs::create_dir_all(&graphs).unwrap();
        fs::create_dir_all(&skills).unwrap();
        for (name, content) in [
            ("pin-router", "---\nagent: codex\n---\nOriginal router"),
            ("pin-chosen", "Original chosen"),
            ("pin-other", "Original other"),
        ] {
            fs::write(skills.join(format!("{name}.md")), content).unwrap();
        }
        fs::write(
            graphs.join("pin-root.yaml"),
            r#"
- xor:
    router: pin-router
    paths:
      chosen:
        description: Chosen description
        skill: pin-chosen
      unchosen:
        description: Unchosen description
        graph: pin-inner
"#,
        )
        .unwrap();
        fs::write(
            graphs.join("pin-inner.yaml"),
            r#"
- xor:
    router: pin-router
    paths:
      nested:
        description: Nested description
        steps:
          - loop:
              - step:
                  name: pin-other
                  id: nested-work
                  agent: claude
              - pin-other
          - interactive:
              name: pin-other
              id: nested-stage
      quiet:
        description: Nothing to do
"#,
        )
        .unwrap();
        let graph = load_graph("pin-root", tmp.path()).unwrap();
        let pinned = compile_graph(&graph, tmp.path()).unwrap();
        let saved = serde_json::to_string(&pinned).unwrap();

        fs::write(skills.join("pin-router.md"), "Changed router").unwrap();
        fs::write(skills.join("pin-other.md"), "Changed other").unwrap();
        let changed = compile_graph(&graph, tmp.path()).unwrap();
        assert_ne!(changed, pinned);
        fs::remove_dir_all(tmp.path().join(".lf")).unwrap();
        let restored: Vec<ConcreteStep> = serde_json::from_str(&saved).unwrap();
        assert_eq!(restored, pinned);
        let ConcreteStep::Xor(root) = &restored[0] else {
            panic!("root router")
        };
        assert_eq!(root.router.resolved().unwrap().content, "Original router");
        assert_eq!(
            root.router.resolved().unwrap().agent.as_deref(),
            Some("codex")
        );
        let ConcreteStep::Skill(chosen) = &root.paths["chosen"].steps[0] else {
            panic!("chosen skill")
        };
        assert_eq!(chosen.skill.resolved().unwrap().content, "Original chosen");
        let ConcreteStep::Xor(inner) = &root.paths["unchosen"].steps[0] else {
            panic!("unchosen router")
        };
        assert_eq!(inner.router, root.router);
        assert!(inner.paths["quiet"].steps.is_empty());
        let ConcreteStep::Skill(other) = &inner.paths["nested"].steps[0] else {
            panic!("nested skill")
        };
        assert_eq!(other.skill.resolved().unwrap().content, "Original other");
        assert_eq!(
            other.skill.occurrence().unwrap().values["agent"].as_str(),
            Some("claude")
        );
        assert_eq!(other.sources, ["pin-root", "pin-inner"]);
        assert!(build_xor_routing_suffix(inner).contains("Nested description"));
    }

    #[test]
    fn xor_expansion_rejects_cycles_and_excessive_depth() {
        let tmp = TempDir::new().unwrap();
        let graphs = tmp.path().join(".lf/graphs");
        fs::create_dir_all(&graphs).unwrap();
        fs::write(graphs.join("pin-cycle.yaml"), "- xor:\n    paths:\n      branch:\n        description: Recursive\n        graph: pin-child\n").unwrap();
        for child in ["- graph: pin-cycle\n", "- pin-cycle\n", "- xor:\n    paths:\n      again:\n        description: Recursive\n        graph: pin-cycle\n"] {
            fs::write(graphs.join("pin-child.yaml"), child).unwrap();
            let error = load_graph("pin-cycle", tmp.path()).unwrap_err().to_string();
            assert!(error.contains("cycle detected"), "{error}");
        }
        for index in 0..7 {
            let next = index + 1;
            fs::write(graphs.join(format!("deep-{index}.yaml")), format!("- xor:\n    paths:\n      deeper:\n        description: Deeper\n        graph: deep-{next}\n")).unwrap();
        }
        fs::write(graphs.join("deep-7.yaml"), "- implement\n").unwrap();
        let deepest = load_graph("deep-2", tmp.path()).unwrap();
        compile_graph(&deepest, tmp.path()).unwrap();
        for (name, expected) in [("deep-1", "max depth"), ("deep-2", "cycle detected")] {
            let composed = GraphDefinition {
                name: name.into(),
                description: None,
                items: vec![Step::new(StepTarget::Graph(deepest.clone()))],
            };
            let error = compile_graph(&composed, tmp.path())
                .unwrap_err()
                .to_string();
            assert!(error.contains(expected), "{error}");
        }
        let error = load_graph("deep-0", tmp.path()).unwrap_err().to_string();
        assert!(error.contains("max depth"), "{error}");
    }

    #[test]
    fn xor_expansion_validates_nested_edges_and_stage_ids() {
        let tmp = TempDir::new().unwrap();
        let graphs = tmp.path().join(".lf/graphs");
        fs::create_dir_all(&graphs).unwrap();
        fs::write(graphs.join("pin-validation.yaml"), "- step:\n    name: implement\n    id: outside\n- xor:\n    paths:\n      nested:\n        description: Nested\n        graph: pin-invalid\n").unwrap();
        for (body, expected) in [
            ("- xor:\n    paths:\n      inline:\n        description: Invalid edge\n        steps:\n          - loop:\n              - implement\n", "last step decides"),
            ("- xor:\n    paths:\n      inline:\n        description: Invalid gate\n        steps:\n          - step:\n              name: demo\n              human: true\n", "retired"),
        ] {
            fs::write(graphs.join("pin-invalid.yaml"), body).unwrap();
            let error = load_graph("pin-validation", tmp.path())
                .and_then(|graph| compile_graph(&graph, tmp.path())).unwrap_err().to_string();
            assert!(error.contains(expected), "{error}");
        }
    }

    #[test]
    fn xor_expansion_rejects_missing_content_in_unchosen_paths() {
        let tmp = TempDir::new().unwrap();
        for target in [
            "skill: pin-missing-skill-23952",
            "steps: [pin-missing-skill-23952]",
            "graph: pin-missing-graph-23952",
        ] {
            let value: Value = serde_yaml_ng::from_str(&format!("- xor:\n    paths:\n      empty:\n        description: Empty\n      missing:\n        description: Missing\n        {target}\n")).unwrap();
            let result = super::parse_graph_items(
                &value,
                &mut DefinitionLoader::new(
                    Some(tmp.path()),
                    &super::SkillCatalog::discover(Some(tmp.path())).unwrap(),
                ),
            )
            .and_then(|items| {
                compile_graph(
                    &GraphDefinition {
                        name: "pin-missing".into(),
                        description: None,
                        items,
                    },
                    tmp.path(),
                )
            });
            assert!(result.unwrap_err().to_string().contains("not found"));
        }
    }

    #[test]
    fn deliver_graph_reflects_then_lands_and_waits() {
        let tmp = TempDir::new().unwrap();
        let graph = load_graph("deliver", tmp.path()).unwrap();
        let items = compile_graph(&graph, tmp.path()).unwrap();
        assert_eq!(items.len(), 2);
        assert!(
            matches!(&items[1], ConcreteStep::Command(command) if command.item.display_name() == "land")
        );
        assert!(load_graph("deploy", tmp.path()).is_err());
        assert!(load_graph("ship", tmp.path()).is_err());
        assert!(load_graph("queue", tmp.path()).is_err());
    }
}
