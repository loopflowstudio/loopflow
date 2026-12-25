use std::path::Path;

use serde_json::Value;

use loopflow_execution::config::catalog::{definition, Category};
use loopflow_execution::config::settings::{EffectiveSetting, SettingCandidate, SettingTarget};
use loopflow_execution::config::ConfigSource;
use loopflow_execution::output::{column_width, truncate, Colors};

use super::setting::{self, DestinationArgs};
use crate::lf::{Cli, ConfigCommand};
use loopflow_execution::engine::config::{self, SettingEdit};

mod matrix;
pub use matrix::{matrix, MatrixOptions};

pub fn declaration(
    command: &ConfigCommand,
    repo: &Path,
    wave: Option<&str>,
    work: Option<&str>,
    json: bool,
) -> anyhow::Result<()> {
    let (key, options, edit): (&str, DestinationArgs, Option<SettingEdit<'_>>) = match command {
        ConfigCommand::Get { key, destination } => (key, *destination, Some(SettingEdit::Get)),
        ConfigCommand::Set {
            key,
            value,
            destination,
        } => (key, *destination, Some(SettingEdit::Set(value))),
        ConfigCommand::Unset { key, destination } => (key, *destination, Some(SettingEdit::Unset)),
        ConfigCommand::Explain { key, destination } => (key, *destination, None),
        _ => unreachable!("config declaration command"),
    };
    let address = work.or(wave);
    anyhow::ensure!(
        address.is_none_or(|address| !address.trim().is_empty()),
        "Work selector cannot be empty"
    );
    anyhow::ensure!(
        address.is_none() || !(options.global || options.shared),
        "--global and --shared select files at repository or global scope"
    );
    use loopflow_execution::config::files::Destination;
    let global = options.global;
    let Some(edit) = edit else {
        if let Some(address) = work {
            return print_explanation(config::explain_work(repo, address, key)?, json);
        }
        let destination = if global {
            Destination::PersonalGlobal {}
        } else if let Some(wave) = wave {
            Destination::PersonalWave {
                repository: repo.to_owned(),
                wave: wave.to_owned(),
            }
        } else {
            Destination::PersonalRepository {
                repository: repo.to_owned(),
            }
        };
        let explained = config::explain_with_context(&destination, key)?;
        return print_explanation(explained, json);
    };
    let saved = if global
        || options.shared
        || (address.is_none()
            && (options.local || loopflow_execution::repo::discover_repo_root(repo)?.is_none()))
    {
        let destination = if global {
            Destination::PersonalGlobal {}
        } else {
            options.destination(repo, wave)?
        };
        config::destination_declaration(&destination, key, edit)?
    } else {
        config::work_declaration(repo, address, options.local, key, edit)?
    };
    setting::print_declaration(&saved, repo, key, edit, json)
}

fn print_explanation(explained: config::Explanation, json: bool) -> anyhow::Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(&explained.setting)?);
    } else {
        if let Some(id) = explained.missing_checkout {
            eprintln!(
                "repository {} has no checkout on this Machine",
                config::work_label(&id)
            );
        }
        if let Some(file) = explained.ignored_private_file {
            eprintln!("{}", notice(&file));
        }
        print!("{}", render_explanation(&explained.setting));
    }
    Ok(())
}

fn notice(file: &loopflow_execution::config::files::IgnoredPrivateFile) -> String {
    format!("Notice: {}", matrix::safe(&file.message))
}

fn render_explanation(explained: &loopflow_model::contract::ConfigExplain) -> String {
    use loopflow_model::contract::{ConfigLayerSource, ConfigValue};
    let effective = explained
        .value
        .as_ref()
        .map_or_else(|| "unset".into(), display_value);
    let mut out = format!("{} = {effective}\n", explained.key);
    let host_local = loopflow_execution::config::settings::preference_path(&explained.key)
        .ok()
        .and_then(|path| definition(&path.join(".")))
        .is_some_and(|definition| {
            definition.portability == loopflow_execution::config::catalog::Portability::HostLocal
        });
    for layer in &explained.layers {
        let source = match &layer.source {
            ConfigLayerSource::Invocation => "Invocation".into(),
            ConfigLayerSource::WorkSetting { work_id } => config::work_label(work_id),
            ConfigLayerSource::LocalWorkSetting { work_id } => {
                format!("{} (local)", config::work_label(work_id))
            }
            ConfigLayerSource::RepoFile { .. } => ".lf/config.yaml".into(),
            ConfigLayerSource::PersonalRoot if host_local => "~/.lf/config.yaml".into(),
            ConfigLayerSource::PersonalRoot => "My Work".into(),
            ConfigLayerSource::Builtin => "Built-in".into(),
            _ => continue,
        };
        let value = match &layer.value {
            ConfigValue::Inherited => "inherited".into(),
            ConfigValue::Cleared => "cleared · inherits below".into(),
            ConfigValue::Set { value } => display_value(value),
            _ => continue,
        };
        out.push_str(&format!("  {source}  {value}\n"));
    }
    out
}

#[derive(Debug, clap::Args)]
pub struct ShowOptions {
    /// Include settings supplied only by built-in defaults
    #[arg(long)]
    pub all: bool,
    /// Show every candidate, its source, and how it applies
    #[arg(long)]
    pub explain: bool,
}

pub fn print_user(json: bool) -> anyhow::Result<()> {
    let name = loopflow_execution::config::participant_name()?;
    if json {
        println!("{}", serde_json::to_string(&name)?);
    } else if let Some(name) = name {
        println!("{name}");
    }
    Ok(())
}

pub fn show(
    repo: &std::path::Path,
    cli: &Cli,
    skill: Option<&str>,
    graph: Option<&str>,
    step: Option<&str>,
    options: &ShowOptions,
) -> anyhow::Result<()> {
    let work = cli
        .work
        .as_deref()
        .map(|address| config::select_checkout_work(repo, address))
        .transpose()?;
    let wave = work.as_ref().map(|id| id.as_str()).or(cli.wave.as_deref());
    let output = loopflow_execution::engine::config::inspect(repo, wave, skill, graph, step)?;
    if cli.json {
        println!("{}", serde_json::to_string_pretty(&output)?);
    } else {
        if let Some(file) = output
            .first()
            .and_then(|item| item.ignored_private_file.as_ref())
        {
            println!("{}", notice(file));
        }
        print!("{}", render(&output, repo, options, &Colors::new())?);
    }
    Ok(())
}

fn setting_value(value: &serde_yaml_ng::Value) -> serde_json::Result<String> {
    Ok(display_value(&serde_json::to_value(value)?))
}

fn display_value(value: &Value) -> String {
    match value.as_str() {
        Some(value) if !value.chars().any(char::is_control) => value.to_owned(),
        _ => value.to_string(),
    }
}

/// Settings shown as part of the `agent` row rather than on their own.
const FOLDED_INTO_AGENT: [&str; 2] = ["default_agent", "agents"];

/// Everything a step would try: the selected agent, then the rest of `agents`
/// unless an `agent` choice pins it.
fn agent_order(
    agent: &EffectiveSetting,
    agents: Option<&EffectiveSetting>,
) -> serde_json::Result<String> {
    let first = setting_value(&agent.value)?;
    let pinned = agent
        .candidates
        .last()
        .is_some_and(|candidate| candidate.key == "agent");
    let rest = agents
        .and_then(|agents| agents.value.as_sequence())
        .filter(|_| !pinned)
        .into_iter()
        .flatten()
        .filter_map(serde_yaml_ng::Value::as_str)
        .filter(|entry| *entry != first);
    Ok(std::iter::once(first.as_str())
        .chain(rest)
        .collect::<Vec<_>>()
        .join(", then "))
}

fn category(key: &str) -> Category {
    definition(key)
        .expect("inspected settings come from the catalogue")
        .category
}

fn source(candidate: &SettingCandidate) -> String {
    let owner = candidate.origin();
    match &candidate.target {
        SettingTarget::General => owner.to_owned(),
        SettingTarget::Skill { name } => format!("{owner} · skill {name}"),
        SettingTarget::GraphOccurrence { graph, id } => {
            format!(
                "{owner} · {graph}/{}",
                id.as_deref().unwrap_or("unnamed step")
            )
        }
    }
}

fn contributes(candidate: &SettingCandidate) -> bool {
    matches!(
        candidate.reason.as_str(),
        "selected" | "contributes" | "clears earlier contributions"
    )
}

fn effective_source(candidates: &[SettingCandidate]) -> String {
    let mut sources = Vec::new();
    for candidate in candidates.iter().filter(|c| contributes(c)) {
        let label = source(candidate);
        if !sources.contains(&label) {
            sources.push(label);
        }
    }
    if sources.is_empty() {
        if candidates.iter().any(|c| c.reason.starts_with("inactive:")) {
            "Inactive".into()
        } else {
            "Not selected".into()
        }
    } else {
        sources.join(" + ")
    }
}

fn short_path(locator: &str, repo: &Path) -> String {
    let path = Path::new(locator);
    // The locator may use a canonical spelling, e.g. /private/var on macOS.
    let repo = repo.canonicalize().unwrap_or_else(|_| repo.to_owned());
    if let Ok(relative) = path.strip_prefix(&repo) {
        return relative.display().to_string();
    }
    if let Ok(relative) = path.strip_prefix(loopflow_execution::store::lf_home_dir()) {
        return format!("$LF_HOME/{}", relative.display());
    }
    if let Some(home) = dirs::home_dir() {
        if let Ok(relative) = path.strip_prefix(home) {
            return format!("~/{}", relative.display());
        }
    }
    locator.to_owned()
}

fn render(
    output: &[config::Inspection],
    repo: &Path,
    options: &ShowOptions,
    colors: &Colors,
) -> serde_json::Result<String> {
    let mut out = String::new();
    for item in output {
        let skill = item.skill.as_deref().unwrap_or("Configuration");
        let title = match &item.occurrence {
            Some(occurrence) => match &occurrence.id {
                Some(id) => format!("{} / {id} · {skill}", occurrence.graph),
                None => format!("{} / {skill}", occurrence.graph),
            },
            None => skill.to_owned(),
        };
        out.push_str(&format!("\n{}{}{}\n\n", colors.bold, title, colors.reset));
        let settings = &item.settings;
        let mut visible: Vec<_> = settings
            .iter()
            .filter(|(key, _)| !FOLDED_INTO_AGENT.contains(&key.as_str()))
            .filter(|(key, setting)| {
                options.all
                    || key.as_str() == "agent"
                    || setting
                        .candidates
                        .iter()
                        .any(|c| c.source != ConfigSource::Builtin)
            })
            .collect();
        visible.sort_by_key(|(key, _)| (category(key), key.as_str()));
        let mut rows = Vec::with_capacity(visible.len());
        for (key, setting) in &visible {
            let value = match key.as_str() {
                "agent" if setting.value.is_null() => "Not selected".into(),
                "agent" => agent_order(setting, settings.get("agents"))?,
                _ => truncate(&setting_value(&setting.value)?, 36),
            };
            rows.push((key.as_str(), value, effective_source(&setting.candidates)));
        }
        let key_width = column_width("SETTING", rows.iter().map(|row| row.0));
        let value_width = column_width("VALUE", rows.iter().map(|row| &row.1));
        let mut previous_category = None;
        for (key, value, from) in &rows {
            let category = category(key);
            if previous_category != Some(category) {
                if previous_category.is_some() {
                    out.push('\n');
                }
                out.push_str(&format!(
                    "  {}{}{}\n",
                    colors.bold,
                    category.title(),
                    colors.reset
                ));
                out.push_str(&format!(
                    "  {}{:<key_width$}  {:<value_width$}  FROM{}\n",
                    colors.dim, "SETTING", "VALUE", colors.reset
                ));
                previous_category = Some(category);
            }
            out.push_str(&format!(
                "  {}{key:<key_width$}{}  {}{value:<value_width$}{}  {from}\n",
                colors.cyan, colors.reset, colors.green, colors.reset
            ));
        }
        let hidden = settings.len()
            - FOLDED_INTO_AGENT
                .iter()
                .filter(|key| settings.contains_key(**key))
                .count()
            - visible.len();
        if settings
            .get("agent")
            .is_some_and(|agent| agent.value.is_null())
        {
            out.push_str(&format!(
                "\n  {}\n",
                loopflow_execution::error::LoadError::AgentSelection
            ));
        }
        if hidden > 0 {
            out.push_str(&format!(
                "\n  {}{hidden} built-in settings hidden · --all to include them{}\n",
                colors.dim, colors.reset
            ));
        }
        if options.explain {
            for (key, setting) in &visible {
                out.push_str(&format!(
                    "\n  {}{key}{} = {}\n",
                    colors.bold,
                    colors.reset,
                    setting_value(&setting.value)?
                ));
                for candidate in setting.candidates.iter().rev() {
                    let reason = &candidate.reason;
                    let color = if contributes(candidate) {
                        colors.green
                    } else {
                        colors.dim
                    };
                    out.push_str(&format!(
                        "    {color}{reason}{}\n      {} = {} · {}\n      {}{}{}\n",
                        colors.reset,
                        candidate.key,
                        setting_value(&candidate.value)?,
                        source(candidate),
                        colors.dim,
                        short_path(&candidate.locator, repo),
                        colors.reset
                    ));
                }
            }
        } else {
            out.push_str(&format!(
                "  {}--explain shows sources and why each value won{}\n",
                colors.dim, colors.reset
            ));
        }
        out.push('\n');
    }
    Ok(out)
}

/// The catalogue is available before a store or provider is installed.
pub fn catalog(json: bool) -> anyhow::Result<()> {
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&loopflow_execution::config::catalog::definitions())?
        );
    } else {
        let mut previous_category = None;
        for definition in loopflow_execution::config::catalog::definitions() {
            if previous_category != Some(definition.category) {
                println!("\n{}\n", definition.category.title());
                previous_category = Some(definition.category);
            }
            let shorthands = definition.shorthands();
            println!(
                "{}{}: {}{}",
                definition.canonical_key(),
                if shorthands.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", shorthands.join(", "))
                },
                definition.description,
                if definition.lifecycle == loopflow_execution::config::catalog::Lifecycle::Inactive
                {
                    " (inactive)"
                } else {
                    ""
                }
            );
            println!(
                "  {:?} · {:?} · {:?}",
                definition.applicability, definition.combination, definition.portability
            );
        }
    }
    Ok(())
}
