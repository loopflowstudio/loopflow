//! Command ownership, shorthand, and read-only inspection share Clap metadata.
use loopflow_execution::error::LoadError;
use loopflow_execution::skills::listing::{
    definition_invocation, definition_source, format_written_steps,
};
use std::path::Path;
use std::sync::LazyLock;

use anyhow::Result;
use clap::{Command, CommandFactory};

use crate::lf::{Cli, Commands, FlowCommand, GraphCommand, SkillCommand};
use loopflow_execution::definition::{resolve_definition, DefinitionKind, Target};

static COMMAND_TREE: LazyLock<Command> = LazyLock::new(|| {
    // Building the full Clap tree takes substantial stack in debug builds.
    // The first caller can be deep in a Work projection, so build it once on
    // a fresh stack and share the same tree with every caller.
    std::thread::spawn(|| {
        let mut command = Cli::command();
        command.build();
        command
    })
    .join()
    .expect("initialize CLI command tree")
});

pub fn command_tree() -> Command {
    COMMAND_TREE.clone()
}

fn descendants(
    command: &Command,
    name: &str,
    prefix: &[String],
    matches: &mut Vec<Vec<String>>,
    abbreviated: bool,
) {
    for child in command
        .get_subcommands()
        .filter(|child| !child.is_hide_set())
    {
        let mut path = prefix.to_vec();
        path.push(child.get_name().to_string());
        if child.get_name() == name || (abbreviated && child.get_name().starts_with(name)) {
            matches.push(path.clone());
        }
        descendants(child, name, &path, matches, abbreviated);
    }
}

pub fn resolve_child(
    command: &Command,
    name: &str,
    prefix: &[String],
) -> Result<Option<Vec<String>>, clap::Error> {
    // Hidden callbacks are still exact commands; they never become shortcuts.
    if let Some(child) = command.find_subcommand(name) {
        // Released Task aliases still name their owner in the compatibility table.
        let owner = if child.get_name() == "work" && name == "task" {
            name
        } else {
            child.get_name()
        };
        return Ok(Some(vec![owner.to_owned()]));
    }
    // Run also has a Work positional. Only exact verbs take precedence over
    // Work names, so `lf run a` does not turn into `lf run answer`. Skill and
    // Flow owners likewise require the verb before a definition name.
    if matches!(prefix, [owner] if matches!(owner.as_str(), "run" | "skill" | "flow")) {
        return Ok(None);
    }
    // The retired PR group would otherwise abbreviate commands such as prune.
    if prefix.is_empty() && name == "pr" {
        return Ok(None);
    }
    // An old spelling is not an abbreviation of its neighbor: `session steer`
    // moved to `lf steer`; it never meant `session steers`.
    let old: Vec<String> = prefix.iter().cloned().chain([name.to_string()]).collect();
    if super::aliases::find(&old, &[]).is_some_and(|moved| moved.words.is_empty()) {
        return Ok(None);
    }
    let mut matches = Vec::new();
    if prefix.is_empty() {
        let owner = match name {
            "resume" => Some("session"),
            // Sync also names Task and Wave planning commands.
            "sync" | "publish" => Some("ws"),
            "checkout" => Some("work"),
            // `lf set` and `lf unset` stay the everyday spelling of `config set|unset`.
            "set" | "unset" => Some("config"),
            _ => None,
        };
        if let Some(owner) = owner.and_then(|name| command.find_subcommand(name)) {
            let child = owner
                .find_subcommand(name)
                .expect("reserved shortcut exists");
            return Ok(Some(vec![owner.get_name().into(), child.get_name().into()]));
        }
    }
    descendants(command, name, &[], &mut matches, false);
    // Exact descendant names win over abbreviations, just as exact owners do.
    if matches.is_empty() {
        descendants(command, name, &[], &mut matches, true);
    }
    match matches.len() {
        0 => Ok(None),
        1 => Ok(matches.pop()),
        _ => {
            let choices = matches
                .iter()
                .map(|path| {
                    format!(
                        "  lf {}",
                        prefix
                            .iter()
                            .chain(path)
                            .cloned()
                            .collect::<Vec<_>>()
                            .join(" ")
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            Err(clap::Error::raw(
                clap::error::ErrorKind::InvalidSubcommand,
                format!("ambiguous command '{name}'; use its owner:\n{choices}\n"),
            ))
        }
    }
}

fn flag<'a>(command: &'a Command, value: &str) -> Option<&'a clap::Arg> {
    let value = value.split('=').next().unwrap_or(value);
    command.get_arguments().find(|arg| {
        if let Some(long) = value.strip_prefix("--") {
            arg.get_long() == Some(long)
                || arg
                    .get_all_aliases()
                    .is_some_and(|aliases| aliases.contains(&long))
        } else if let Some(short) = value.strip_prefix('-').and_then(|v| v.chars().next()) {
            arg.get_short() == Some(short)
        } else {
            false
        }
    })
}

fn descendant_flag<'a>(command: &'a Command, value: &str) -> Option<&'a clap::Arg> {
    flag(command, value).or_else(|| {
        command
            .get_subcommands()
            .find_map(|child| descendant_flag(child, value))
    })
}

fn takes_separate_value(tree: &Command, current: &Command, value: &str, boundary: bool) -> bool {
    if value.contains('=') || (!value.starts_with("--") && value.len() > 2) {
        return false;
    }
    flag(current, value)
        .or_else(|| flag(tree, value))
        .or_else(|| {
            (!boundary)
                .then(|| descendant_flag(current, value))
                .flatten()
        })
        .is_some_and(|arg| arg.get_action().takes_values())
}

/// Split the root `--machine MACHINE` transport from the command it addresses.
/// A command that names its own `--machine` (`lf work move`) keeps it. The
/// target owns every other flag and the command's placement.
pub fn machine_invocation(args: &[String]) -> Result<Option<(String, Vec<String>)>, clap::Error> {
    let tree = &*COMMAND_TREE;
    let mut current = tree;
    let mut path = Vec::new();
    let mut boundary = false;
    let mut machine = None;
    let mut remote = Vec::new();
    let mut index = 1;
    while index < args.len() {
        let value = &args[index];
        if value == "--" {
            remote.extend_from_slice(&args[index..]);
            break;
        }
        if value.starts_with('-') {
            let name = value.split('=').next().expect("split has a first item");
            let transport =
                name == "--machine" && (path.is_empty() || flag(current, name).is_none());
            let start = index;
            if takes_separate_value(tree, current, value, boundary) && index + 1 < args.len() {
                index += 1;
            }
            let tokens = &args[start..=index];
            if transport {
                let selected = match tokens {
                    [one] => one.strip_prefix("--machine=").map(str::to_owned),
                    [_, value] => Some(value.clone()),
                    _ => None,
                };
                let selected = selected.filter(|value| !value.is_empty()).ok_or_else(|| {
                    clap::Error::raw(
                        clap::error::ErrorKind::InvalidValue,
                        "--machine needs a saved Machine label or ID\n",
                    )
                })?;
                machine = Some(selected);
            } else {
                remote.extend_from_slice(tokens);
            }
        } else {
            if !boundary {
                if let Some(expansion) = resolve_child(current, value, &path).ok().flatten() {
                    for owner in &expansion {
                        current = current
                            .find_subcommand(owner)
                            .expect("resolved child exists");
                    }
                    remote.extend(expansion.clone());
                    path.extend(expansion);
                    index += 1;
                    continue;
                } else {
                    boundary = true;
                }
            }
            remote.push(value.clone());
        }
        index += 1;
    }
    // Open always presents on the caller. Its Machine selects the Session.
    if path.first().is_some_and(|command| command == "open") {
        return Ok(None);
    }
    Ok(machine.map(|machine| (machine, remote)))
}

/// Expand command owners and route help before execution or account selection.
pub fn normalize_args(args: Vec<String>) -> Result<Vec<String>, clap::Error> {
    if args.len() < 2 {
        return Ok(args);
    }
    let tree = &*COMMAND_TREE;
    let mut current = tree;
    let mut path = Vec::new();
    let mut output = vec![args[0].clone()];
    // Where each word of `path` sits in `output`.
    let mut positions = Vec::new();
    let mut location = Vec::new();
    let mut index = 1;
    let mut boundary = false;
    // Whether `path` ends in a word the tree does not know.
    let mut unknown = false;
    let mut help = false;
    while index < args.len() {
        let value = &args[index];
        if value == "--" {
            // Preserve a definition escape in help's positional path after
            // Clap consumes its own option delimiter.
            if current.get_name() == "help"
                && output
                    .last()
                    .is_some_and(|owner| matches!(owner.as_str(), "skill" | "flow" | "graph"))
            {
                output.push("--".to_string());
            }
            output.extend_from_slice(&args[index..]);
            break;
        }
        if value == "--help" || value == "-h" {
            help = true;
            index += 1;
            continue;
        }
        if value.starts_with('-') {
            let output_start = output.len();
            let selects_location = matches!(value.split('=').next(), Some("--ws"))
                && (path.is_empty() || flag(current, value).is_none());
            output.push(value.clone());
            if takes_separate_value(tree, current, value, boundary) && index + 1 < args.len() {
                index += 1;
                output.push(args[index].clone());
            }
            if selects_location {
                location.extend_from_slice(&output[output_start..]);
            }
            index += 1;
            continue;
        }
        if !boundary {
            if let Some(expansion) = resolve_child(current, value, &path)? {
                for owner in &expansion {
                    current = current
                        .find_subcommand(owner)
                        .expect("resolved child exists");
                }
                positions.extend(output.len()..output.len() + expansion.len());
                output.extend(expansion.clone());
                path.extend(expansion);
                if current.get_subcommands().next().is_none()
                    && !current.is_allow_external_subcommands_set()
                {
                    boundary = true;
                }
            } else {
                // Keep unknown owner children in help requests too: they must
                // fail identically instead of becoming the owner's help page.
                positions.push(output.len());
                path.push(value.clone());
                output.push(value.clone());
                boundary = true;
                unknown = true;
            }
        } else {
            output.push(value.clone());
        }
        index += 1;
    }
    if let Some(start) = positions.first().copied() {
        // An old spelling is the resolved path, or that path less the unknown
        // word after it: `desktop view <expression> --plan` names `--plan`
        // after the expression the tree could not resolve.
        let splits = if unknown {
            vec![path.len(), path.len() - 1]
        } else {
            vec![path.len()]
        };
        for split in splits {
            let kept = &positions[..split];
            let rest: Vec<String> = (start..output.len())
                .filter(|index| !kept.contains(index))
                .map(|index| output[index].clone())
                .collect();
            let Some(entry) = super::aliases::find(&path[..split], &rest) else {
                continue;
            };
            let mut moved = output[..start].to_vec();
            moved.extend(entry.canonical.iter().map(|word| word.to_string()));
            let mut dropped = entry.words.to_vec();
            for (index, word) in output.iter().enumerate().skip(start) {
                if kept.contains(&index) {
                    continue;
                }
                if let Some(at) = dropped.iter().position(|old| old == word) {
                    dropped.remove(at);
                    continue;
                }
                moved.push(word.clone());
            }
            if help {
                moved.push("--help".into());
            }
            return normalize_args(moved);
        }
    }
    if help {
        let mut request = vec![args[0].clone()];
        request.extend(location);
        request.push("help".to_string());
        request.extend(path);
        Ok(request)
    } else {
        Ok(output)
    }
}

pub fn inspect(cli: &Cli) -> Option<Result<()>> {
    let json = cli.json;
    let command = cli.command.as_ref()?;
    if matches!(command,
        Commands::Graph { cmd: GraphCommand::List { inventory, .. } } if inventory.runs
    ) {
        return None;
    }
    if !matches!(
        command,
        Commands::Help { .. }
            | Commands::Flow {
                cmd: FlowCommand::List {}
                    | FlowCommand::Show { .. }
                    | FlowCommand::Customize { .. }
            }
            | Commands::Graph {
                cmd: GraphCommand::List { .. } | GraphCommand::Show { .. }
            }
            | Commands::Skill {
                cmd: SkillCommand::List {}
                    | SkillCommand::Show { .. }
                    | SkillCommand::Customize { .. }
            }
    ) {
        return None;
    }
    Some((|| {
        if let Commands::Help {
            path, docs: true, ..
        } = command
        {
            return crate::lf::commands::docs::show(path.first().map(String::as_str), json);
        }
        let cwd = std::env::current_dir()?;
        let repo =
            loopflow_execution::repo::discover_repo_root(&cwd)?.unwrap_or_else(|| cwd.clone());
        match command {
            Commands::Help { path, all, .. } => show_help(path, &repo, *all, json)?,
            Commands::Flow {
                cmd: FlowCommand::List {},
            } => crate::lf::commands::graph::list(&repo, json)?,
            Commands::Flow {
                cmd: FlowCommand::Show { name },
            } => crate::lf::commands::graph::show(name, &repo, json)?,
            Commands::Graph {
                cmd: GraphCommand::List { inventory },
            } => {
                anyhow::ensure!(
                    inventory.is_empty(),
                    "filters over Graphs that ran require --runs"
                );
                crate::lf::commands::graph::list(&repo, json)?;
            }
            Commands::Graph {
                cmd: GraphCommand::Show { name },
            } => {
                // A name no authored Graph has may be a run's id.
                if matches!(
                    loopflow_execution::graph::load_authored_graph(name, &repo),
                    Err(loopflow_execution::error::LoadError::GraphNotFound(_))
                ) && crate::lf::commands::graph_inventory::show_run(name, json)?
                {
                    return Ok(());
                }
                crate::lf::commands::graph::show(name, &repo, json)?;
            }
            Commands::Flow {
                cmd: FlowCommand::Customize { .. },
            } => {
                crate::lf::commands::mutation::run(
                    cli,
                    &std::env::args().collect::<Vec<_>>(),
                    &cwd,
                    &mut loopflow_execution::command::CommandIo {
                        input: &mut std::io::stdin(),
                        output: &mut std::io::stdout(),
                        error: &mut std::io::stderr(),
                    },
                )?;
            }
            Commands::Skill {
                cmd: SkillCommand::List {},
            } => crate::lf::commands::list::show_skills(&repo, json)?,
            Commands::Skill {
                cmd: SkillCommand::Show { name },
            } => {
                let target = resolve_definition(&repo, name, Some(DefinitionKind::Skill))?;
                print!("{}", definition_help(&COMMAND_TREE, &repo, target, json)?);
            }
            Commands::Skill {
                cmd: SkillCommand::Customize { name, full },
            } => {
                let path = loopflow_execution::skills::customize(name, &repo, *full)?;
                if json {
                    println!("{}", serde_json::json!({ "path": path }));
                } else {
                    println!("{}", path.display());
                }
            }
            _ => unreachable!("inspection command selected above"),
        }
        Ok(())
    })())
}

pub fn resolve_path<'a>(tree: &'a Command, path: &[String]) -> Result<(&'a Command, Vec<String>)> {
    let mut current = tree;
    let mut canonical: Vec<String> = Vec::new();
    for (index, name) in path.iter().enumerate() {
        let Some(expansion) = resolve_child(current, name, &canonical)? else {
            // `lf help <old path>` explains the command it moved to: the old
            // spelling is the canonical path so far plus the words after it.
            for split in index..=path.len() {
                let old = [canonical.as_slice(), &path[index..split]].concat();
                let Some(entry) = super::aliases::find(&old, &path[split..]) else {
                    continue;
                };
                let mut words: Vec<String> = entry
                    .canonical
                    .iter()
                    .map(|word| word.to_string())
                    .collect();
                let mut dropped = entry.words.to_vec();
                for word in &path[split..] {
                    match dropped.iter().position(|old| old == word) {
                        Some(at) => {
                            dropped.remove(at);
                        }
                        None => words.push(word.clone()),
                    }
                }
                return resolve_path(tree, &words);
            }
            return Err(clap::Error::raw(
                clap::error::ErrorKind::InvalidSubcommand,
                format!(
                    "unknown command: lf {}",
                    [canonical.as_slice(), std::slice::from_ref(name)]
                        .concat()
                        .join(" ")
                ),
            )
            .into());
        };
        for owner in &expansion {
            current = current
                .find_subcommand(owner)
                .expect("resolved child exists");
        }
        canonical.extend(expansion);
    }
    Ok((current, canonical))
}

/// Installed syntax only. Runtime support and legal actions remain observations
/// from Desktop/Work; this read opens neither a store nor a native application.
pub fn describe_command(path: &[String], recursive: bool) -> Result<serde_json::Value> {
    fn describe(command: &Command, canonical: &[String], recursive: bool) -> serde_json::Value {
        let arguments = command.get_arguments().filter(|arg| {
            !arg.is_hide_set() && !matches!(arg.get_action(), clap::ArgAction::Help | clap::ArgAction::Version)
        }).map(|arg| {
            let arity = arg.get_num_args().unwrap_or_else(|| clap::builder::ValueRange::new(usize::from(arg.get_action().takes_values())));
            serde_json::json!({
                "name": arg.get_id().as_str(),
                "long": arg.get_long(),
                "short": arg.get_short().map(|ch| ch.to_string()),
                "position": arg.get_index(),
                "required": arg.is_required_set(),
                "global": arg.is_global_set(),
                "description": arg.get_help().map(ToString::to_string),
                "min_values": arity.min_values(),
                "max_values": (arity.max_values() != usize::MAX).then_some(arity.max_values()),
                "defaults": arg.get_default_values().iter().map(|value| value.to_string_lossy()).collect::<Vec<_>>(),
                "values": arg.get_value_parser().possible_values().map(|values| values.filter(|v| !v.is_hide_set()).map(|v| v.get_name().to_string()).collect::<Vec<_>>()),
                "conflicts": command.get_arg_conflicts_with(arg).iter().map(|a| a.get_id().as_str()).collect::<Vec<_>>(),
            })
        }).collect::<Vec<_>>();
        let children = command.get_subcommands().filter(|child| !child.is_hide_set()).map(|child| {
            let mut path = canonical.to_vec();
            path.push(child.get_name().into());
            if recursive { describe(child, &path, true) } else {
                serde_json::json!({"command": format!("lf {}", path.join(" ")), "description": child.get_about().map(ToString::to_string)})
            }
        }).collect::<Vec<_>>();
        serde_json::json!({
            "command": std::iter::once("lf").chain(canonical.iter().map(String::as_str)).collect::<Vec<_>>().join(" "),
            "description": command.get_about().map(ToString::to_string),
            "usage": command.clone().render_usage().to_string(),
            "arguments": arguments,
            "commands": children,
            "result_schema": crate::lf::commands::desktop::result_schema(canonical),
        })
    }
    let tree = command_tree();
    let (command, canonical) = resolve_path(&tree, path)?;
    Ok(serde_json::json!({
        "version": crate::build_info::BUILD_VERSION,
        "scope": "installed_cli",
        "definition": describe(command, &canonical, recursive),
        "root_arguments": describe(&tree, &[], false)["arguments"],
    }))
}

fn show_help(path: &[String], repo: &Path, all: bool, json: bool) -> Result<()> {
    let tree = &*COMMAND_TREE;
    let typed = match path {
        [owner, name] => Some((owner, name, false)),
        [owner, delimiter, name] if delimiter == "--" => Some((owner, name, true)),
        _ => None,
    };
    if let Some((owner, name, escaped)) = typed {
        let kind = match owner.as_str() {
            "skill" => Some(DefinitionKind::Skill),
            "flow" | "graph" => Some(DefinitionKind::Graph),
            _ => None,
        };
        if let Some(kind) = kind {
            let command = tree
                .find_subcommand(owner)
                .expect("definition collection exists");
            if escaped || resolve_child(command, name, &path[..1])?.is_none() {
                let target = resolve_definition(repo, name, Some(kind))?;
                print!("{}", definition_help(tree, repo, target, json)?);
                return Ok(());
            }
        }
    }
    if let [name] = path {
        if resolve_child(tree, name, &[])?.is_none() {
            match resolve_definition(repo, name, None) {
                Ok(target) => {
                    print!("{}", definition_help(tree, repo, target, json)?);
                    return Ok(());
                }
                Err(LoadError::TargetNotFound(_))
                    if loopflow_definitions::builtins::get_builtin_doc(name).is_some() =>
                {
                    return crate::lf::commands::docs::show(Some(name), json);
                }
                Err(error) => return Err(error.into()),
            }
        }
    }
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&describe_command(path, all)?)?
        );
    } else {
        print!("{}", render_command_help(tree, path, all)?);
    }
    Ok(())
}

fn render_command_help(tree: &Command, path: &[String], all: bool) -> Result<String> {
    if path.is_empty() {
        if all {
            let mut output = String::from("Usage: lf <command> | <name> [message]\n\n");
            render_tree(tree, &[], &mut output);
            return Ok(output);
        }
        let names = tree
            .get_subcommands()
            .filter(|cmd| !cmd.is_hide_set())
            .map(Command::get_name)
            .collect::<Vec<_>>();
        let mut output = String::from(concat!(
            "Usage: lf <name> [message] | <command>\n\n",
            "Run\n",
            "  lf pursue [message]        build a change through to a published PR\n",
            "  lf run <work> [flow]       start or continue a Work's Run\n",
            "  lf skill run <name>        run a Skill explicitly\n",
            "  lf flow run <name>         run a Flow in this checkout\n\n",
            "Deliver\n",
            "  lf commit                  commit changes and push\n",
            "  lf sync                    merge the stack parent or default branch\n",
            "  lf publish                 create or update a ready PR\n",
            "  lf submit                  sync and publish for a person to merge\n",
            "  lf land                    sync, repair failing CI, and wait for merge\n\n",
            "Discover\n",
            "  lf help <path>             explain a command, Skill, Flow, or guide\n",
            "  lf help --all              show the complete public command tree\n",
            "  lf help --docs             list embedded guides\n",
            "  lf skill ls | lf flow ls   list available Skills or Flows\n\n",
            "Commands\n",
        ));
        for row in names.chunks(5) {
            output.push_str(&format!(
                "  {}\n",
                row.iter()
                    .map(|name| format!("{name:<14}"))
                    .collect::<String>()
                    .trim_end()
            ));
        }
        output.push_str("\nSelect: --work <selector>, --ws <name>, --cwd <path>\nTarget a Machine: lf --machine <machine> <cmd…> (forward.agent in config forwards the SSH agent)\nAgent selection: -a, --agent <harness[:model]> selects this invocation and its Graph steps; unrelated child work keeps its own preferences\n");
        output.push_str("\nOmit owners when a command is unique: lf land → lf ws land.\nCommands take precedence over bare Skill and Flow names.\n");
        return Ok(output);
    }
    let (command, canonical) = resolve_path(tree, path)?;
    let mut command = command
        .clone()
        .bin_name(format!("lf {}", canonical.join(" ")));
    Ok(command.render_help().to_string())
}

fn render_tree(command: &Command, prefix: &[String], output: &mut String) {
    for child in command.get_subcommands().filter(|cmd| !cmd.is_hide_set()) {
        let mut path = prefix.to_vec();
        path.push(child.get_name().to_string());
        output.push_str(&format!(
            "lf {}  {}\n",
            path.join(" "),
            child
                .get_about()
                .map(ToString::to_string)
                .unwrap_or_default()
                .lines()
                .next()
                .unwrap_or_default()
        ));
        render_tree(child, &path, output);
    }
}

/// `lf skill show` / `lf flow show`: one definition, resolved.
#[derive(Debug, serde::Serialize, schemars::JsonSchema)]
pub struct Definition {
    pub name: String,
    pub kind: String,
    pub source: String,
    pub description: String,
    pub invocation: String,
}

/// `skill.show`: the Skill `name` resolves to in `repo`.
pub fn show_skill(repo: &Path, name: &str) -> Result<Definition> {
    definition(
        repo,
        resolve_definition(repo, name, Some(DefinitionKind::Skill))?,
    )
}

fn definition(repo: &Path, target: Target) -> Result<Definition> {
    let (name, kind, description, source) = match &target {
        Target::Breakpoint(_) | Target::Command(_) | Target::Xor(_) | Target::Loop(_) => {
            anyhow::bail!("not a named Skill or Flow")
        }
        Target::Skill(skill) => (
            skill.name.as_str(),
            DefinitionKind::Skill,
            skill.content.clone().unwrap_or_default(),
            skill.source.as_ref().map(|source| source.path.clone()),
        ),
        Target::Graph(graph) => {
            loopflow_execution::graph::compile_graph(graph, repo)?;
            let description = format_written_steps(&graph.items);
            (
                graph.name.as_str(),
                DefinitionKind::Graph,
                description,
                loopflow_execution::graph::find_graph_source_path(&graph.name, repo)?,
            )
        }
    };
    Ok(Definition {
        name: name.to_owned(),
        kind: kind.as_str().to_owned(),
        source: definition_source(repo, source.as_deref()),
        description,
        invocation: definition_invocation(name, kind),
    })
}

fn definition_help(tree: &Command, repo: &Path, target: Target, json: bool) -> Result<String> {
    let kind = match &target {
        Target::Graph(_) => DefinitionKind::Graph,
        _ => DefinitionKind::Skill,
    };
    let shown = definition(repo, target)?;
    if json {
        return Ok(format!("{}\n", serde_json::to_string_pretty(&shown)?));
    }
    let Definition {
        name,
        kind: label,
        source,
        description,
        invocation,
    } = &shown;
    let mut output =
        format!("{name} — {label} ({source})\n{description}\n\n  {invocation} [message]\n");
    match (kind, resolve_definition(repo, name, None)) {
        (_, Err(error)) => {
            output.push_str(&format!("\nUntyped lookup fails: {error}\n"));
        }
        (DefinitionKind::Skill, Ok(Target::Graph(_))) => {
            output.push_str("\nUntyped lookup selects the same-named graph.\n");
        }
        _ => {
            if matches!(resolve_child(tree, name, &[]), Ok(None)) {
                output.push_str(&format!("  lf {name} [message]\n"));
            }
        }
    }
    if kind == DefinitionKind::Graph {
        match resolve_definition(repo, name, Some(DefinitionKind::Skill)) {
            Ok(Target::Skill(skill)) => output.push_str(&format!(
                "\nAlso available: skill {} (graph wins untyped lookup for {name})\n  {} [message]\n",
                skill.name,
                definition_invocation(&skill.name, DefinitionKind::Skill)
            )),
            Ok(_) => unreachable!("typed skill lookup returns a skill"),
            Err(loopflow_execution::error::LoadError::SkillNotFound(_)) => {}
            Err(error) => output.push_str(&format!("\nSame-named skill unavailable: {error}\n")),
        }
    }
    Ok(output)
}

/// Whether the actual argv names a command that can merge a PR.
pub fn command_merges(argv: &[String]) -> bool {
    normalize_args(argv.to_vec())
        .and_then(|args| COMMAND_TREE.clone().try_get_matches_from(args))
        .is_ok_and(|matches| {
            matches
                .subcommand_matches("ws")
                .and_then(|ws| ws.subcommand_name())
                == Some("land")
        })
}

#[cfg(test)]
mod landing_tests {
    use super::command_merges;
    use loopflow_execution::task_graph::CapturedGraph;
    use loopflow_storage::sqlite::AutoState;

    fn write(repo: &std::path::Path, path: &str, content: &str) {
        let path = repo.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }
    #[test]
    fn a_step_that_merges_is_a_landing_step_however_it_is_spelled() {
        let repo = tempfile::tempdir().unwrap();
        write(
            repo.path(),
            ".lf/graphs/landings.yaml",
            "- cmd: publish\n- cmd: land\n- cmd: land --no-wait\n",
        );
        let graph = CapturedGraph::load("landings", repo.path())
            .unwrap()
            .unwrap();
        assert!(graph.landing_step("publish", command_merges).is_none());
        for step in ["land", "land --no-wait"] {
            assert!(graph.landing_step(step, command_merges).is_some(), "{step}");
        }
        let deliver = CapturedGraph::load("deliver", repo.path())
            .unwrap()
            .unwrap();
        assert!(deliver.landing_step("land", command_merges).is_some());
    }

    #[test]
    fn captured_delivery_steps_still_resume_after_upgrade() {
        use loopflow_execution::store::migrations::{
            apply_before_migration, upgrade_from_migration,
        };

        let conn = rusqlite::Connection::open_in_memory().unwrap();
        let released = "0.15.0.001_release";
        apply_before_migration(&conn, released);
        conn.execute_batch(include_str!(
            "../../../loopflow-storage/tests/fixtures/migrations/waiting_land_released.sql"
        ))
        .unwrap();
        let prose: String = conn
            .query_row(
                "SELECT graph FROM task_graphs WHERE task_id='task_landing_prose'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        upgrade_from_migration(&conn, released);

        let saved = |task: &str| -> (String, String) {
            conn.query_row(
                "SELECT graph, step FROM primary_runs WHERE task_id=?1",
                [task],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
        };
        let (graph, step) = saved("task_landing");
        assert_eq!(step, "land");
        let graph: CapturedGraph = serde_json::from_str(&graph).unwrap();
        assert!(graph.landing_step(&step, command_merges).is_some());

        let (graph, step) = saved("task_landing_args");
        assert_eq!(step, "land --title Ship --body Body");
        let graph: CapturedGraph = serde_json::from_str(&graph).unwrap();
        let loopflow_execution::graph::ConcreteStep::Command(steer) = &graph.steps[0] else {
            panic!("expected the captured steer command");
        };
        assert_eq!(
            steer.item.argv(),
            ["lf", "steer", "LAND-1", "--", "--wait-and-fix"]
        );
        for step in [step.as_str(), "land -a claude"] {
            assert!(graph.landing_step(step, command_merges).is_some(), "{step}");
        }

        assert_eq!(saved("task_landing_prose").0, prose);

        let (graph, step) = saved("task_publish");
        assert_eq!(step, "review-and-publish");
        let graph: CapturedGraph = serde_json::from_str(&graph).unwrap();
        assert!(graph.find(&step).is_some());
        let loopflow_execution::graph::ConcreteStep::Skill(publish) = &graph.steps[0] else {
            panic!("expected a captured publishing skill");
        };
        assert_eq!(
            publish.skill.content.as_deref(),
            Some("Keep the captured prompt.")
        );
        let loopflow_execution::graph::ConcreteStep::Xor(branch) = &graph.steps[1] else {
            panic!("expected an XOR branch");
        };
        let loopflow_execution::graph::ConcreteStep::Skill(review) =
            &branch.paths["review.pr"].steps[0]
        else {
            panic!("expected a nested publishing skill");
        };
        assert_eq!(review.skill.name, "review-and-publish");
        assert_eq!(review.interactive_step(), Some("publication-review"));

        let (graph, step) = saved("task_delivery_prompts");
        assert_eq!(step, "gate");
        let graph: CapturedGraph = serde_json::from_str(&graph).unwrap();
        assert!(graph.find(&step).is_some());
        let [loopflow_execution::graph::ConcreteStep::Skill(gate), loopflow_execution::graph::ConcreteStep::Xor(branch), loopflow_execution::graph::ConcreteStep::Command(steer)] =
            graph.steps.as_slice()
        else {
            panic!("expected the captured gate, router, and command");
        };
        assert_eq!(
            gate.skill.content.as_deref(),
            Some(concat!(
                "Run `lf publish --title \"Ready\"` and read `gh pr checks`.\n",
                "Avoid `lf submit` and `lf land --no-wait`.\n",
                "Open the review page with `gh pr view --web` only when requested."
            ))
        );
        assert_eq!(
            branch.router.content.as_deref(),
            Some("Use `lf publish`, then `lf land` to wait or `lf land --no-wait` to arm.")
        );
        assert_eq!(
            steer.item.argv(),
            ["lf", "steer", "LAND-5", "--", "lf pr publish"]
        );
    }

    #[test]
    fn shipping_checks_the_selected_path_up_to_its_landing() {
        let repo = tempfile::tempdir().unwrap();
        write(repo.path(), ".lf/graphs/ship.yaml",
            "- xor:\n    paths:\n      direct:\n        description: Land now\n        graph: deliver\n      review:\n        description: Review first\n        steps:\n          - interactive: demo\n- interactive: research\n");
        let graph = CapturedGraph::load("ship", repo.path()).unwrap().unwrap();
        assert!(!graph.ships_before_review("start", None, None, command_merges));
        for (step, expected) in [("reflect", true), ("demo", false), ("research", false)] {
            let cursor = graph.find(step).unwrap().cursor();
            assert_eq!(
                graph.ships_before_review("start", Some(&cursor), None, command_merges),
                expected,
                "{step}"
            );
        }
    }

    #[test]
    fn turning_auto_off_keeps_a_running_task_active_until_it_passes_land() {
        let repo = tempfile::tempdir().unwrap();
        write(
            repo.path(),
            ".lf/graphs/post-land.yaml",
            "- reflect\n- cmd: land\n- qa\n",
        );
        let graph = CapturedGraph::load("post-land", repo.path())
            .unwrap()
            .unwrap();
        let off = Some(AutoState::Off);
        for (step, ships) in [("reflect", false), ("land", false), ("qa", true)] {
            let cursor = graph.find(step).unwrap().cursor();
            assert_eq!(
                graph.ships_before_review("start", Some(&cursor), off, command_merges),
                ships,
                "{step}"
            );
        }
        assert!(!graph.ships_before_review("land", None, off, command_merges));
        assert!(graph.ships_before_review("end", None, off, command_merges));
    }

    #[test]
    fn only_graphs_that_land_ship_after_the_last_review() {
        let repo = tempfile::tempdir().unwrap();
        for (name, expected) in [
            ("code", true),
            ("feature", true),
            ("research", false),
            ("pursue", false),
        ] {
            let graph = CapturedGraph::load(name, repo.path()).unwrap().unwrap();
            assert_eq!(
                graph.ships_before_review("end", None, None, command_merges),
                expected,
                "{name}"
            );
            if expected {
                for step in ["deliver", "land"] {
                    let cursor = graph.find(step).unwrap().cursor();
                    assert!(
                        graph.ships_before_review("start", Some(&cursor), None, command_merges),
                        "{name}: {step}"
                    );
                }
            } else {
                assert!(
                    !graph.ships_before_review("start", None, None, command_merges),
                    "{name}"
                );
            }
        }
    }

    #[test]
    fn landing_semantics_keep_shortcuts_flags_and_explicit_definition_kinds() {
        for (words, merges) in [
            ("lf land --no-wait", true),
            ("lf ws land --strict", true),
            ("lf land --local", false),
            ("lf task pr land", false),
            ("lf pr arm", false),
            ("lf --batch land", true),
            ("lf land --batch", false),
            ("lf skill run land", false),
            ("lf skill run pr-land", false),
            ("lf publish", false),
        ] {
            let argv = shlex::split(words).unwrap();
            assert_eq!(command_merges(&argv), merges, "{words}");
        }
    }
}
