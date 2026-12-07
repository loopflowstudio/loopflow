use std::path::Path;

use serde_json::Value;

use loopflow_execution::config::catalog::{definition, Category};
use loopflow_execution::output::{column_width, truncate, Colors};

use super::setting::{self, DestinationArgs};
use crate::lf::ConfigCommand;
use loopflow_execution::engine::config::{self, SettingEdit};

mod matrix;
pub use matrix::{matrix, MatrixOptions};

pub fn declaration(
    command: &ConfigCommand,
    repo: &Path,
    wave: Option<&str>,
    work: Option<&str>,
) -> anyhow::Result<()> {
    let (key, options, edit, json): (&str, DestinationArgs, Option<SettingEdit<'_>>, bool) =
        match command {
            ConfigCommand::Get {
                key,
                destination,
                json,
            } => (key, *destination, Some(SettingEdit::Get), *json),
            ConfigCommand::Set {
                key,
                value,
                destination,
                json,
            } => (key, *destination, Some(SettingEdit::Set(value)), *json),
            ConfigCommand::Unset {
                key,
                destination,
                json,
            } => (key, *destination, Some(SettingEdit::Unset), *json),
            ConfigCommand::Explain {
                key,
                destination,
                json,
            } => (key, *destination, None, *json),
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
    let in_repo = loopflow_execution::repo::discover_repo_root(repo)?.is_some();
    let global = options.global;
    let Some(edit) = edit else {
        let destination = if global {
            Destination::PersonalGlobal {}
        } else if let Some(address) = work {
            let id = config::select_work(repo, address)?;
            Destination::PersonalWave {
                repository: repo.to_owned(),
                wave: id.to_string(),
            }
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
        let explained = config::explain(&destination, key)?;
        return print_explanation(&explained, json);
    };
    let saved = if global || options.shared || (address.is_none() && (options.local || !in_repo)) {
        let destination = if global {
            Destination::PersonalGlobal {}
        } else {
            options.destination(repo, wave)?
        };
        config::destination_declaration(&destination, key, edit)?
    } else {
        if let (Some(address), SettingEdit::Set(_) | SettingEdit::Unset) = (address, edit) {
            config::import_work_settings(repo, address)?;
        }
        config::work_declaration(repo, address, options.local, key, edit)?
    };
    match edit {
        SettingEdit::Get => setting::print_declared(&saved, key, json),
        SettingEdit::Set(value) => setting::print_saved(&saved, key, Some(value), json),
        SettingEdit::Unset => setting::print_saved(&saved, key, None, json),
    }
}

fn print_explanation(
    explained: &loopflow_model::contract::ConfigExplain,
    json: bool,
) -> anyhow::Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(explained)?);
    } else {
        print!("{}", render_explanation(explained));
    }
    Ok(())
}

fn render_explanation(explained: &loopflow_model::contract::ConfigExplain) -> String {
    use loopflow_model::contract::{ConfigLayerSource, ConfigValue};
    let effective = explained
        .value
        .as_ref()
        .map_or_else(|| "unset".into(), display_value);
    let mut out = format!("{} = {effective}\n", explained.key);
    let host_local = definition(&explained.key).is_some_and(|definition| {
        definition.portability == loopflow_execution::config::catalog::Portability::HostLocal
    });
    for layer in &explained.layers {
        let source = match &layer.source {
            ConfigLayerSource::Invocation => "Invocation".into(),
            ConfigLayerSource::WorkSetting { work_id } => format!("Work {work_id}"),
            ConfigLayerSource::RepoGitConfig { .. } => ".lf/config.yaml".into(),
            ConfigLayerSource::PersonalGlobal { .. } if host_local => "~/.lf/config.yaml".into(),
            ConfigLayerSource::PersonalGlobal { .. } => "My Work".into(),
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
    /// Emit complete structured output, including defaults and candidates
    #[arg(long, conflicts_with_all = ["all", "explain"])]
    pub json: bool,
}

pub fn retained(replace: bool, keep: bool) -> anyhow::Result<()> {
    println!(
        "{}",
        serde_json::to_string_pretty(&loopflow_execution::config::remote::inspect(replace, keep)?)?
    );
    Ok(())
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
    wave: Option<&str>,
    work: Option<&str>,
    skill: Option<&str>,
    graph: Option<&str>,
    step: Option<&str>,
    options: &ShowOptions,
) -> anyhow::Result<()> {
    let work = work
        .map(|address| config::select_work(repo, address))
        .transpose()?;
    let wave = work.as_ref().map(|id| id.as_str()).or(wave);
    let output = loopflow_execution::engine::config::inspect(repo, wave, skill, graph, step)?;
    if options.json {
        println!("{}", serde_json::to_string_pretty(&output)?);
    } else {
        let output: Vec<Value> = output
            .iter()
            .map(serde_json::to_value)
            .collect::<Result<_, _>>()?;
        print!("{}", render(&output, repo, options, &Colors::new()));
    }
    Ok(())
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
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
fn agent_order(agent: &Value, agents: &Value) -> String {
    let first = display_value(&agent["value"]);
    let pinned = agent["candidates"]
        .as_array()
        .and_then(|candidates| candidates.last())
        .is_some_and(|candidate| candidate["key"] == "agent");
    let rest = agents
        .as_array()
        .filter(|_| !pinned)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|entry| *entry != first);
    std::iter::once(first.as_str())
        .chain(rest)
        .collect::<Vec<_>>()
        .join(", then ")
}

fn category(key: &str) -> Category {
    definition(key)
        .expect("inspected settings come from the catalogue")
        .category
}

fn target(candidate: &Value) -> String {
    let target = &candidate["target"];
    match text(&target["kind"]) {
        "skill" => format!("skill {}", text(&target["name"])),
        "graph_occurrence" => format!(
            "{}/{}",
            text(&target["graph"]),
            target["id"].as_str().unwrap_or("unnamed step")
        ),
        _ => String::new(),
    }
}

fn source(candidate: &Value) -> String {
    let owner =
        if loopflow_execution::config::settings::is_work_locator(text(&candidate["locator"])) {
            "Synced Work"
        } else {
            match (text(&candidate["source"]), text(&candidate["scope"])) {
                ("personal", "global") => "Personal global",
                ("personal", "repository") => "Personal project",
                ("personal", "wave") => "Personal Wave",
                ("repository", "wave") => "Shared Wave",
                ("repository", _) => "Shared project",
                ("command_line", _) => "Command line",
                ("environment", _) => "Environment",
                ("builtin", _) if candidate["key"] == "default_agent" => "Only installed harness",
                ("builtin", _) => "Built-in",
                (other, _) => other,
            }
        };
    let target = target(candidate);
    if target.is_empty() {
        owner.to_owned()
    } else {
        format!("{owner} · {target}")
    }
}

fn contributes(candidate: &Value) -> bool {
    matches!(
        text(&candidate["reason"]),
        "selected" | "contributes" | "clears earlier contributions"
    )
}

fn effective_source(candidates: &[Value]) -> String {
    let mut sources = Vec::new();
    for candidate in candidates.iter().filter(|c| contributes(c)) {
        let label = source(candidate);
        if !sources.contains(&label) {
            sources.push(label);
        }
    }
    if sources.is_empty() {
        if candidates
            .iter()
            .any(|c| text(&c["reason"]).starts_with("inactive:"))
        {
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

fn render(output: &[Value], repo: &Path, options: &ShowOptions, colors: &Colors) -> String {
    let mut out = String::new();
    for item in output {
        let skill = item["skill"].as_str().unwrap_or("Configuration");
        let occurrence = &item["occurrence"];
        let title = match occurrence["graph"].as_str() {
            Some(graph) => match occurrence["id"].as_str() {
                Some(id) => format!("{graph} / {id} · {skill}"),
                None => format!("{graph} / {skill}"),
            },
            None => skill.to_owned(),
        };
        out.push_str(&format!("\n{}{}{}\n\n", colors.bold, title, colors.reset));
        let Some(settings) = item["settings"].as_object() else {
            continue;
        };
        let mut visible: Vec<_> = settings
            .iter()
            .filter(|(key, _)| !FOLDED_INTO_AGENT.contains(&key.as_str()))
            .filter(|(key, setting)| {
                options.all
                    || key.as_str() == "agent"
                    || setting["candidates"].as_array().is_some_and(|candidates| {
                        candidates.iter().any(|c| c["source"] != "builtin")
                    })
            })
            .collect();
        visible.sort_by_key(|(key, _)| (category(key), key.as_str()));
        let rows: Vec<_> = visible
            .iter()
            .map(|(key, setting)| {
                let candidates = setting["candidates"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                (
                    key.as_str(),
                    if key.as_str() == "agent" && setting["value"].is_null() {
                        "Not selected".into()
                    } else if key.as_str() == "agent" {
                        agent_order(setting, &settings["agents"]["value"])
                    } else {
                        truncate(&display_value(&setting["value"]), 36)
                    },
                    effective_source(candidates),
                )
            })
            .collect();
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
            .is_some_and(|agent| agent["value"].is_null())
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
                    display_value(&setting["value"])
                ));
                if let Some(candidates) = setting["candidates"].as_array() {
                    for candidate in candidates.iter().rev() {
                        let reason = text(&candidate["reason"]);
                        let color = if contributes(candidate) {
                            colors.green
                        } else {
                            colors.dim
                        };
                        out.push_str(&format!(
                            "    {color}{reason}{}\n      {} = {} · {}\n      {}{}{}\n",
                            colors.reset,
                            text(&candidate["key"]),
                            display_value(&candidate["value"]),
                            source(candidate),
                            colors.dim,
                            short_path(text(&candidate["locator"]), repo),
                            colors.reset
                        ));
                    }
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
    out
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
