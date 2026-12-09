//! The `graph` namespace's run: a Graph started on its own, outside a Task.
//! `lf task run` keeps its Task spelling in [`super::task::run`]; both start
//! the run detached through [`super::launch`].

use std::path::Path;

use super::{launch, Result};
use crate::definition::DefinitionKind;

/// `graph.run`: start `lf -b [--agent <agent>] flow run <name> [message]`
/// detached and return the Process carrying it. Served runs are headless:
/// every breakpoint is passed on the default path. A Task checkout binds the
/// run to its Task as the terminal form does; nothing turns auto on.
pub fn run(
    directory: &Path,
    name: &str,
    message: Option<&str>,
    agent: Option<&str>,
) -> Result<launch::Launched> {
    launch::start(
        directory,
        &spell(DefinitionKind::Graph, name, message, agent),
    )
}

/// `lf flow run <name>` in this process: report the Process to the launcher
/// that started it detached, if one did, then run in a log of its own.
pub fn carry(name: &str) -> anyhow::Result<Option<launch::Launched>> {
    launch::carry("graph.run", format!("graph {name}"))
}

/// Arguments after launch flags. The definition name and message are literal data.
pub fn run_argv<'a>(kind: DefinitionKind, name: &'a str, message: Option<&'a str>) -> Vec<&'a str> {
    let noun = match kind {
        DefinitionKind::Graph => "flow",
        DefinitionKind::Skill => "skill",
    };
    let mut args = vec![noun, "run"];
    if name.starts_with('-') {
        args.push("--");
    }
    args.push(name);
    if let Some(message) = message {
        if !name.starts_with('-') {
            args.push("--");
        }
        args.push(message);
    }
    args
}

pub fn spell(
    kind: DefinitionKind,
    name: &str,
    message: Option<&str>,
    agent: Option<&str>,
) -> Vec<String> {
    let mut args = vec!["--batch".to_owned()];
    if let Some(agent) = agent {
        args.extend(["--agent".to_owned(), agent.to_owned()]);
    }
    args.extend(run_argv(kind, name, message).into_iter().map(str::to_owned));
    args
}

#[cfg(test)]
mod tests {
    use super::{spell, DefinitionKind};

    #[test]
    fn a_served_run_is_headless_and_names_its_kind() {
        assert_eq!(
            spell(
                DefinitionKind::Graph,
                "code",
                Some("Keep it small"),
                Some("claude")
            ),
            [
                "--batch",
                "--agent",
                "claude",
                "flow",
                "run",
                "code",
                "--",
                "Keep it small"
            ]
        );
        assert_eq!(
            spell(DefinitionKind::Skill, "--help", None, None),
            ["--batch", "skill", "run", "--", "--help"]
        );
    }
}
