use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use clap::{CommandFactory, Parser};
use loopflow::lf::navigation::normalize_args;
use loopflow::lf::{Cli, Commands};
use loopflow_execution::definition::{resolve_definition, DefinitionKind, Target};
use loopflow_execution::graph::compile_graph;
use loopflow_execution::graph::load_graph;
use loopflow_execution::graph::ConcreteStep;
use tempfile::TempDir;

fn fixture() -> TempDir {
    let repo = tempfile::tempdir().unwrap();
    fs::create_dir_all(repo.path().join(".lf/skills")).unwrap();
    fs::create_dir_all(repo.path().join(".lf/graphs")).unwrap();
    for name in ["solo", "paired", "rm", "land", "release-run"] {
        fs::write(
            repo.path().join(format!(".lf/skills/{name}.md")),
            format!("Skill {name} body."),
        )
        .unwrap();
    }
    for name in ["paired", "only-graph", "release-run", "list"] {
        fs::write(
            repo.path().join(format!(".lf/graphs/{name}.yaml")),
            "- step: solo\n",
        )
        .unwrap();
    }
    repo
}

#[test]
fn global_agent_help_and_no_agent_diagnostic() {
    let repo = fixture();
    let home = tempfile::tempdir().unwrap();
    let output = run(repo.path(), home.path(), &["help", "-a", "claude"]);
    assert!(output.status.success());
    let help = String::from_utf8(output.stdout).unwrap();
    assert_eq!(help.matches("--agent").count(), 1);
    assert!(help.contains("selects this invocation and its Flow steps; unrelated child work keeps its own preferences"));
    assert!(String::from_utf8_lossy(&output.stderr).contains("does not start an agent"));
    assert!(!home.path().join(".lf").exists());
}

#[test]
fn config_user_reports_the_forwarded_participant() {
    let repo = fixture();
    let home = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_lf"))
        .env_clear()
        .env("HOME", home.path())
        .env("LF_HOME", home.path().join(".lf"))
        .env("LF_USER_NAME", "Dustin")
        .env("PATH", home.path().join("no-tools"))
        .current_dir(repo.path())
        .args(["config", "user"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8(success(output)).unwrap(), "Dustin\n");
}

fn run(repo: &Path, home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_lf"))
        .env_clear()
        .env("HOME", home)
        .env("LF_HOME", home.join(".lf"))
        .env("NO_COLOR", "1")
        // Inspection must work without git, providers, npx, or credentials.
        .env("PATH", home.join("no-tools"))
        .current_dir(repo)
        .args(args)
        .output()
        .unwrap()
}

fn success(output: Output) -> Vec<u8> {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty(), "{output:?}");
    output.stdout
}

fn json_entries(repo: &Path, home: &Path, args: &[&str]) -> Vec<serde_json::Value> {
    serde_json::from_slice(&success(run(repo, home, args))).unwrap()
}

#[test]
fn global_json_reaches_the_same_output_from_each_flag_position() {
    let repo = fixture();
    let home = tempfile::tempdir().unwrap();
    for (leading, middle, trailing) in [
        (
            &["--json", "config", "catalog"][..],
            &["config", "--json", "catalog"][..],
            &["config", "catalog", "--json"][..],
        ),
        (
            &["--json", "help", "machine", "state"][..],
            &["help", "--json", "machine", "state"][..],
            &["help", "machine", "state", "--json"][..],
        ),
    ] {
        let read = |argv: &[&str]| -> serde_json::Value {
            serde_json::from_slice(&success(run(repo.path(), home.path(), argv))).unwrap()
        };
        let expected = read(trailing);
        assert_eq!(read(leading), expected);
        assert_eq!(read(middle), expected);
    }
}

#[test]
fn global_json_validates_the_selected_command_before_effects() {
    let repo = fixture();
    let home = tempfile::tempdir().unwrap();
    for (argv, message) in [
        (
            &["--json", "page", "show", "missing.html"][..],
            "--json is unavailable",
        ),
        (
            &["page", "show", "missing.html", "--json"][..],
            "--json is unavailable",
        ),
        (
            &["machine", "state", "--subscribe"][..],
            "--subscribe requires --json",
        ),
        (&["session", "ls", "--page"][..], "--page requires --json"),
        (
            &["--json", "session", "show", "missing", "--final"][..],
            "--final conflicts with --json",
        ),
        (
            &["session", "show", "missing", "--final", "--json"][..],
            "--final conflicts with --json",
        ),
    ] {
        let output = run(repo.path(), home.path(), argv);
        assert_eq!(output.status.code(), Some(2), "{argv:?}: {output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(message),
            "{output:?}"
        );
    }
    assert!(!home.path().join(".lf").exists());
    for argv in [
        &["lf", "--json", "machine", "state", "--subscribe"][..],
        &["lf", "machine", "state", "--subscribe", "--json"][..],
        &["lf", "--json", "session", "ls", "--page"][..],
        &["lf", "session", "ls", "--page", "--json"][..],
        &["lf", "--explain", "--json", "solo"][..],
    ] {
        assert!(
            Cli::try_parse_from(argv)
                .and_then(Cli::checked)
                .unwrap()
                .json,
            "{argv:?}"
        );
    }
}

#[test]
fn inspection_is_identical_across_spellings_and_has_no_launch_side_effects() {
    let repo = fixture();
    let home = tempfile::tempdir().unwrap();
    for forms in [
        vec![
            vec!["help", "debug"],
            vec!["debug", "--help"],
            vec!["skill", "show", "debug"],
        ],
        vec![vec!["help", "flow", "ls"], vec!["flow", "ls", "--help"]],
        vec![vec!["help", "wt", "create"], vec!["wt", "create", "--help"]],
        vec![vec!["sync", "--help"], vec!["help", "sync"]],
        vec![vec!["help", "land"], vec!["land", "--help"]],
        vec![vec!["self", "install", "--help"], vec!["install", "--help"]],
        vec![
            vec!["self", "sync-skills", "--help"],
            vec!["help", "self", "sync-skills"],
        ],
        vec![
            vec!["self", "install", "preflight", "--help"],
            vec!["install", "preflight", "--help"],
        ],
        vec![
            vec!["self", "install", "recover-switch", "--help"],
            vec!["install", "recover-switch", "--help"],
        ],
        vec![
            vec!["self", "install", "advance-switch", "--help"],
            vec!["install", "advance-switch", "--help"],
        ],
        vec![
            vec!["help", "machine", "auth", "login"],
            vec!["machine", "auth", "login", "--help"],
        ],
        vec![vec!["help", "paired"], vec!["paired", "--help"]],
    ] {
        let expected = success(run(repo.path(), home.path(), &forms[0]));
        for form in &forms[1..] {
            assert_eq!(
                success(run(repo.path(), home.path(), form)),
                expected,
                "{form:?}"
            );
        }
    }
    let unknown = run(
        repo.path(),
        home.path(),
        &["help", "machine", "absent-child"],
    );
    let unknown_flag = run(
        repo.path(),
        home.path(),
        &["machine", "absent-child", "--help"],
    );
    assert_eq!(unknown.status.code(), Some(2));
    assert_eq!(unknown_flag.status.code(), Some(2));
    assert_eq!(unknown.stderr, unknown_flag.stderr);
    let collision = success(run(repo.path(), home.path(), &["help", "release-run"]));
    let collision = String::from_utf8(collision).unwrap();
    assert!(collision.contains("graph (.lf/graphs/release-run.yaml)"));
    assert!(collision.contains("lf skill run release-run"));
    assert!(collision.contains("graph wins untyped lookup"));
    let skill = success(run(repo.path(), home.path(), &["help", "skill", "paired"]));
    assert!(String::from_utf8_lossy(&skill).contains("Skill paired body."));
    let overview = success(run(repo.path(), home.path(), &["--help"]));
    let overview = String::from_utf8(overview).unwrap();
    assert!(overview.starts_with("Usage: lf "));
    assert!(overview.contains("--machine <machine>"));
    assert!(
        !home.path().join(".lf").exists(),
        "inspection wrote runtime state"
    );
}

#[test]
fn root_help_shows_worktree_delivery_commands() {
    let repo = fixture();
    let home = tempfile::tempdir().unwrap();
    let help = String::from_utf8(success(run(repo.path(), home.path(), &["--help"]))).unwrap();
    let delivery = help
        .split_once("\nDeliver\n")
        .and_then(|(_, rest)| rest.split_once("\n\n"))
        .map(|(block, _)| block)
        .expect("root help should have a Deliver section");
    for command in ["commit", "sync", "publish", "submit", "land"] {
        assert!(
            delivery
                .lines()
                .any(|line| line.trim_start().starts_with(&format!("lf {command} "))),
            "{command} missing from {delivery}"
        );
    }
    assert!(help.contains("lf land → lf ws land"), "{help}");

    for command in ["submit", "land"] {
        let help = String::from_utf8(success(run(repo.path(), home.path(), &[command, "--help"])))
            .unwrap();
        assert!(help.contains(&format!("Usage: lf ws {command}")), "{help}");
        assert!(
            help.contains("Deliver from a worktree name or path"),
            "{help}"
        );
    }
}

#[test]
fn retired_launch_flags_are_rejected() {
    for args in [
        vec!["lf", "--max-turns", "2", "skill", "debug"],
        vec!["lf", "--no-loopflow", "skill", "debug"],
        vec!["lf", "--steers-after", "42", "flow", "run", "proof"],
    ] {
        assert!(Cli::try_parse_from(args).is_err());
    }
}

#[test]
fn run_help_shows_start_and_control_verbs_without_launching() {
    let repo = fixture();
    let home = tempfile::tempdir().unwrap();
    for args in [["run", "--help"], ["help", "run"]] {
        let help = String::from_utf8(success(run(repo.path(), home.path(), &args))).unwrap();
        assert!(help.contains("[WORK] [FLOW]"), "{help}");
        for verb in ["ls", "show", "pause", "answer"] {
            assert!(
                help.lines()
                    .any(|line| line.split_whitespace().next() == Some(verb)),
                "{help}"
            );
        }
    }
    let overview = String::from_utf8(success(run(repo.path(), home.path(), &["help"]))).unwrap();
    assert!(overview.contains("lf run <work> [flow]"), "{overview}");
    assert!(!home.path().join(".lf").exists());
}

#[test]
fn skill_help_does_not_offer_untyped_execution_when_the_graph_is_invalid() {
    let repo = fixture();
    let home = tempfile::tempdir().unwrap();
    fs::write(repo.path().join(".lf/graphs/paired.yaml"), "- [invalid\n").unwrap();

    let help = success(run(repo.path(), home.path(), &["help", "skill", "paired"]));
    let help = String::from_utf8(help).unwrap();
    assert!(help.contains("lf skill run paired [message]"), "{help}");
    assert!(
        help.contains("Untyped lookup fails: invalid graph"),
        "{help}"
    );
    assert!(!help.contains("lf run paired"), "{help}");
    assert!(!help.contains("lf paired [message]"), "{help}");
    let untyped = run(repo.path(), home.path(), &["paired", "--help"]);
    assert_eq!(untyped.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&untyped.stderr).contains("invalid graph"));
}

#[test]
fn typed_help_inspects_reserved_definitions_without_launching() {
    let repo = fixture();
    let home = tempfile::tempdir().unwrap();
    fs::write(
        repo.path().join(".lf/skills/list.md"),
        "Reserved skill body.",
    )
    .unwrap();

    let skill = success(run(repo.path(), home.path(), &["skill", "show", "list"]));
    assert_eq!(
        skill,
        success(run(
            repo.path(),
            home.path(),
            &["help", "skill", "--", "list"]
        ))
    );
    let skill = String::from_utf8(skill).unwrap();
    assert!(skill.contains("Reserved skill body."), "{skill}");
    assert!(skill.contains("lf skill run list"), "{skill}");
    let graph = success(run(
        repo.path(),
        home.path(),
        &["help", "flow", "--", "list"],
    ));
    let graph = String::from_utf8(graph).unwrap();
    assert!(graph.contains("graph (.lf/graphs/list.yaml)"), "{graph}");
    assert!(graph.contains("lf flow run list"), "{graph}");
    for args in [["help", "skill", "list"], ["skill", "list", "--help"]] {
        let output = success(run(repo.path(), home.path(), &args));
        assert!(String::from_utf8_lossy(&output).contains("lf skill ls"));
    }
    for args in [["skill", "rm"], ["flow", "paired"], ["flow", "r"]] {
        let output = run(repo.path(), home.path(), &args);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("unrecognized subcommand"));
    }
    assert!(!home.path().join(".lf").exists());
}

#[test]
fn removed_options_and_aliases_report_usage_errors_without_effects() {
    let repo = fixture();
    let home = tempfile::tempdir().unwrap();
    for args in [
        &["--as", "wave:exports"][..],
        &["--mode", "invalid"][..],
        &["--no-diff"][..],
        &["--diff-files"][..],
        &["--no-diff-files"][..],
        &["--no-chrome"][..],
        &["--diff", "invalid"][..],
        &["--chrome", "invalid"][..],
        &["task", "diff", "INF-123", "--files", "--draft"],
        &["wt", "list", "--full"],
        &["wt", "list", "--format", "json"],
        &["-M", "unused", "skill", "solo"],
        &["-C", "skill", "solo"],
    ] {
        let result = run(repo.path(), home.path(), args);
        assert_eq!(result.status.code(), Some(2), "{args:?}");
        assert!(result.stdout.is_empty(), "{args:?}");
        assert!(!result.stderr.is_empty(), "{args:?}");
    }
    assert!(
        !home.path().join(".lf").exists(),
        "invalid input wrote state"
    );
}

#[test]
fn removed_core_noun_spellings_are_unrecognized() {
    let repo = fixture();
    let home = tempfile::tempdir().unwrap();
    for args in [
        &["work", "open", "X-1"][..],
        &["work", "close", "X-1"],
        &["work", "pin", "X-1"],
        &["work", "unpin", "X-1"],
        &["work", "retire", "X-1"],
        &["work", "delete", "X-1"],
        &["work", "report", "X-1"],
        &["work", "spend", "X-1"],
        &["work", "context", "X-1"],
        &["work", "changes", "X-1"],
        &["ws", "place", "x"],
        &["ws", "switch", "x"],
        &["session", "attach", "S"],
        &["session", "new", "S"],
        &["session", "switch", "S"],
        &["session", "history", "S"],
        &["session", "retention"],
        &["session", "usage"],
    ] {
        let result = run(repo.path(), home.path(), args);
        assert_eq!(result.status.code(), Some(2), "{args:?}: {result:?}");
        assert!(result.stdout.is_empty(), "{args:?}");
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("unrecognized"),
            "{args:?}: {result:?}"
        );
    }
    assert!(!home.path().join(".lf").exists());
}

#[test]
fn skill_and_flow_catalogs_keep_same_named_definitions_separate() {
    let repo = fixture();
    let home = tempfile::tempdir().unwrap();
    let skills = json_entries(repo.path(), home.path(), &["skill", "ls", "--json"]);
    let flows = json_entries(repo.path(), home.path(), &["flow", "ls", "--json"]);
    let skill = skills
        .iter()
        .find(|row| row["name"] == "release-run")
        .unwrap();
    let flow = flows
        .iter()
        .find(|row| row["name"] == "release-run")
        .unwrap();
    assert_eq!(skill["source"], ".lf/skills/release-run.md");
    assert_eq!(skill["invocation"], "lf skill run release-run");
    assert_eq!(flow["source"], ".lf/graphs/release-run.yaml");
    assert!(skills.iter().all(|row| row["kind"] == "skill"));
    assert!(!flows.iter().any(|row| row["name"] == "solo"));
}

#[test]
fn skill_catalog_lists_literal_names_from_nested_sources() {
    let repo = fixture();
    let home = tempfile::tempdir().unwrap();
    fs::create_dir_all(repo.path().join(".lf/skills/team/nested")).unwrap();
    for name in ["team/review", "team/nested/check"] {
        fs::write(
            repo.path().join(format!(".lf/skills/{name}.md")),
            format!("Skill {name} body."),
        )
        .unwrap();
    }

    let catalog = json_entries(repo.path(), home.path(), &["skill", "ls", "--json"]);
    assert!(catalog
        .iter()
        .any(|row| row["name"] == "team/review" && row["kind"] == "skill"));
    assert!(catalog.iter().any(|row| row["name"] == "team/nested/check"));
    assert!(!catalog.iter().any(|row| row["kind"] == "namespace"));
    let text = success(run(repo.path(), home.path(), &["skill", "ls"]));
    let text = String::from_utf8(text).unwrap();
    for name in ["team/review", "team/nested/check"] {
        assert!(text.contains(&format!("lf skill run {name}")));
    }

    assert!(!home.path().join(".lf").exists());
}

#[test]
fn ambiguous_commands_never_fall_back_to_installed_definitions() {
    let repo = fixture();
    let home = tempfile::tempdir().unwrap();
    for args in [&["rm"][..], &["rm", "--help"], &["help", "rm"]] {
        let result = run(repo.path(), home.path(), args);
        assert_eq!(result.status.code(), Some(2));
        let message = String::from_utf8_lossy(&result.stderr);
        assert!(message.contains("lf worktree rm"), "{message}");
        assert!(message.contains("lf machine rm"), "{message}");
    }
    let selected = success(run(repo.path(), home.path(), &["skill", "show", "rm"]));
    assert!(String::from_utf8_lossy(&selected).contains("Skill rm body."));
    assert!(!home.path().join(".lf").exists());
}

#[test]
fn dual_kind_clients_share_selection_and_explicit_skill_steps_keep_review_metadata() {
    let repo = fixture();
    assert!(matches!(
        resolve_definition(repo.path(), "solo", None).unwrap(),
        Target::Skill(_)
    ));
    for name in ["paired", "only-graph"] {
        assert!(matches!(
            resolve_definition(repo.path(), name, None).unwrap(),
            Target::Graph(_)
        ));
        let expanded = compile_graph(&load_graph(name, repo.path()).unwrap(), repo.path()).unwrap();
        assert!(matches!(&expanded[0], ConcreteStep::Skill(step) if step.skill.name == "solo"));
    }
    assert!(matches!(
        resolve_definition(repo.path(), "paired", Some(DefinitionKind::Skill)).unwrap(),
        Target::Skill(_)
    ));
    assert!(resolve_definition(repo.path(), "solo", Some(DefinitionKind::Graph)).is_err());
    fs::write(
        repo.path().join(".lf/graphs/outer.yaml"),
        "- paired\n- graph: paired\n- interactive:\n    name: paired\n    id: review\n",
    )
    .unwrap();
    let expanded = compile_graph(&load_graph("outer", repo.path()).unwrap(), repo.path()).unwrap();
    assert_eq!(expanded.len(), 4);
    assert!(matches!(&expanded[3], ConcreteStep::Breakpoint(stop) if stop.name == "after-review"));
    assert!(matches!(&expanded[0], ConcreteStep::Skill(step) if step.skill.name == "solo"));
    assert!(matches!(&expanded[1], ConcreteStep::Skill(step) if step.skill.name == "solo"));
    assert!(
        matches!(&expanded[2], ConcreteStep::Skill(step) if step.skill.name == "paired" && !step.interactive)
    );
    fs::write(repo.path().join(".lf/graphs/paired.yaml"), "malformed: [").unwrap();
    assert!(resolve_definition(repo.path(), "paired", None)
        .unwrap_err()
        .to_string()
        .contains("invalid graph"));
    assert!(load_graph("paired", repo.path()).is_err());
    assert!(matches!(
        resolve_definition(repo.path(), "paired", Some(DefinitionKind::Skill)).unwrap(),
        Target::Skill(_)
    ));
}

#[test]
fn command_targets_compose_and_captured_operations_remain_readable() {
    let repo = fixture();
    fs::write(
        repo.path().join(".lf/graphs/commands.yaml"),
        "- cmd: land --no-wait\n",
    )
    .unwrap();
    let graph = load_graph("commands", repo.path()).unwrap();
    let steps = compile_graph(&graph, repo.path()).unwrap();
    let ConcreteStep::Command(step) = &steps[0] else {
        panic!("expected command")
    };
    assert_eq!(step.item.argv(), ["lf", "land", "--no-wait"]);
    let adapted = Target::Command(step.item.clone()).into_graph();
    assert_eq!(adapted.items, graph.items);

    let saved = serde_json::json!({"Command": {
        "item": {"command": "land", "args": ["--no-wait"]},
        "sources": ["commands"]
    }});
    let restored: ConcreteStep = serde_json::from_value(saved.clone()).unwrap();
    let ConcreteStep::Command(captured) = &restored else {
        panic!("expected saved command");
    };
    let canonical = normalize_args(captured.item.argv()).unwrap();
    assert_eq!(canonical, ["lf", "ws", "land", "--no-wait"]);
    assert_eq!(serde_json::to_value(restored).unwrap(), saved);

    fs::write(repo.path().join(".lf/graphs/commands.yaml"), "- op: land\n").unwrap();
    assert!(load_graph("commands", repo.path())
        .unwrap_err()
        .to_string()
        .contains("cmd"));
}

#[test]
fn shorthand_stops_at_leaf_and_passthrough_boundaries() {
    let normalized =
        |args: &[&str]| normalize_args(args.iter().map(|arg| arg.to_string()).collect()).unwrap();
    assert_eq!(
        normalized(&["lf", "machine", "logo"]),
        ["lf", "machine", "auth", "logout"]
    );
    assert_eq!(
        normalized(&["lf", "land", "--no-wait"]),
        ["lf", "ws", "land", "--no-wait"]
    );
    assert_eq!(
        normalized(&["lf", "task", "frobnicate", "status"]),
        ["lf", "work", "frobnicate", "status"]
    );
}

#[test]
fn help_preserves_location_without_promoting_query_filters() {
    for (args, ws) in [
        (
            vec!["lf", "--ws", "selected", "skill", "show", "--help"],
            Some("selected"),
        ),
        (
            vec![
                "lf",
                "session",
                "ls",
                "--finished",
                "--task",
                "LOO-123",
                "--help",
            ],
            None,
        ),
    ] {
        let cli = Cli::try_parse_from(
            normalize_args(args.into_iter().map(String::from).collect()).unwrap(),
        )
        .unwrap();
        assert_eq!(cli.ws.as_deref(), ws);
        assert!(cli.task.is_none());
        assert!(matches!(cli.command, Some(Commands::Help { .. })));
    }
}

#[test]
fn open_remains_a_root_command() {
    let composed = Cli::try_parse_from([
        "lf",
        "--work",
        "LOO-427",
        "open",
        "--session",
        "session-exact",
        "--json",
    ])
    .unwrap();
    assert!(
        matches!(&composed.command, Some(Commands::Open(args)) if args.selection.session.as_deref() == Some("session-exact") && composed.json)
    );
    assert!(Cli::command()
        .find_subcommand("desktop")
        .unwrap()
        .find_subcommand("open")
        .is_none());
    let saved: loopflow_execution::graph::Command =
        serde_json::from_value(serde_json::json!({"command": "open", "args": []})).unwrap();
    assert_eq!(saved.clone().current().argv(), ["lf", "open"]);
}

#[test]
fn desktop_state_uses_the_retained_reader_without_an_inspect_alias() {
    use loopflow::lf::DesktopCommand;

    for args in [
        vec!["lf", "desktop", "state", "--json"],
        vec!["lf", "desktop", "sta", "--json"],
    ] {
        let args = normalize_args(args.into_iter().map(str::to_owned).collect()).unwrap();
        let cli = Cli::try_parse_from(args).unwrap();
        assert!(matches!(
            cli.command,
            Some(Commands::Desktop {
                cmd: DesktopCommand::State {}
            })
        ));
    }
    let repo = fixture();
    let home = tempfile::tempdir().unwrap();
    let help = success(run(
        repo.path(),
        home.path(),
        &["desktop", "state", "--help"],
    ));
    assert_eq!(
        help,
        success(run(repo.path(), home.path(), &["help", "desktop", "state"]))
    );
    let retired = run(repo.path(), home.path(), &["desktop", "inspect", "--json"]);
    assert_eq!(retired.status.code(), Some(2));
    assert!(retired.stdout.is_empty());
    assert!(!home.path().join(".lf").exists());
}

#[test]
fn session_owns_recorded_reads_and_replay() {
    let parse = |args: &[&str]| {
        Cli::try_parse_from(normalize_args(args.iter().map(|s| s.to_string()).collect()).unwrap())
            .unwrap()
    };
    let cli = parse(&[
        "lf",
        "session",
        "ls",
        "--finished",
        "--work",
        "LOO-123",
        "--since",
        "24h",
        "--json",
    ]);
    let Some(Commands::Session {
        cmd: loopflow::lf::SessionCommand::List(args),
    }) = cli.command
    else {
        panic!("expected the finished Session list");
    };
    assert!(args.finished);
    assert_eq!(args.work.as_deref(), Some("LOO-123"));
    assert_eq!(args.since, "24h");
    assert!(cli.json);

    for verb in ["search", "replay"] {
        let args = ["lf", "session", verb, "exact-capture"];
        assert!(matches!(
            parse(&args).command,
            Some(Commands::Session {
                cmd: loopflow::lf::SessionCommand::Records(_)
            })
        ));
    }
    // Hidden operator tools take their full spelling.
    assert!(!matches!(
        parse(&["lf", "replay", "exact-capture"]).command,
        Some(Commands::Session { .. })
    ));
    assert!(matches!(
        parse(&["lf", "usage"]).command,
        Some(Commands::Usage(_))
    ));
    let usage = parse(&["lf", "usage", "47e58e"]);
    let Some(Commands::Usage(args)) = usage.command else {
        panic!("usage parses top-level")
    };
    assert_eq!(args.target.as_deref(), Some("47e58e"));
    assert!(Cli::command().find_subcommand("replay").is_none());
}

#[test]
fn history_help_is_passive_and_saved_commands_keep_their_evidence_selectors() {
    let repo = fixture();
    let home = tempfile::tempdir().unwrap();
    for verb in ["show", "replay"] {
        let help = success(run(repo.path(), home.path(), &["session", verb, "--help"]));
        assert_eq!(
            help,
            success(run(repo.path(), home.path(), &["help", "session", verb]))
        );
    }
    assert!(!home.path().join(".lf").exists());

    for (command, args, expected) in [
        (
            "monitor",
            vec!["show", "session-id", "--input", "capture-id"],
            vec!["show", "session-id", "--input", "capture-id"],
        ),
        (
            "monitor",
            vec!["activity", "--since", "24h"],
            vec!["ls", "--finished", "--since", "24h"],
        ),
        (
            "activity",
            vec!["--task", "LOO-123"],
            vec!["ls", "--finished", "--task", "LOO-123"],
        ),
        ("replay", vec!["capture-id"], vec!["replay", "capture-id"]),
    ] {
        let saved = serde_json::json!({"command": command, "args": args});
        let restored: loopflow_execution::graph::Command = serde_json::from_value(saved).unwrap();
        assert_eq!(restored.command, "session");
        assert_eq!(restored.args, expected.clone(), "{command} {args:?}");
    }
    let usage: loopflow_execution::graph::Command =
        serde_json::from_value(serde_json::json!({"command": "usage", "args": ["--days", "0"]}))
            .unwrap();
    assert_eq!(usage.command, "usage");
    assert_eq!(usage.args, ["--days", "0"]);
}

#[test]
fn transitive_lookup_prefers_exact_names_and_derives_unique_prefixes() {
    let tree = clap::Command::new("lf")
        .subcommand(
            clap::Command::new("task")
                .subcommand(clap::Command::new("change").subcommand(clap::Command::new("land"))),
        )
        .subcommand(clap::Command::new("repo").subcommand(clap::Command::new("change")))
        .subcommand(clap::Command::new("monitor"))
        .subcommand(clap::Command::new("landing"))
        .subcommand(clap::Command::new("__internal").hide(true))
        .subcommand(clap::Command::new("machine").subcommand(clap::Command::new("id")));
    let resolve = |name| loopflow::lf::navigation::resolve_child(&tree, name, &[]);
    assert_eq!(
        resolve("land").unwrap().unwrap(),
        ["task", "change", "land"]
    );
    assert!(resolve("change").is_err());
    assert_eq!(resolve("mon").unwrap().unwrap(), ["monitor"]);
    assert_eq!(resolve("__internal").unwrap().unwrap(), ["__internal"]);
    assert!(resolve("__int").unwrap().is_none());
    assert!(resolve("ch").is_err());
    let collision = tree.clone().subcommand(clap::Command::new("money"));
    assert!(loopflow::lf::navigation::resolve_child(&collision, "mon", &[]).is_err());
    assert_eq!(resolve("id").unwrap().unwrap(), ["machine", "id"]);
}

#[test]
fn worktree_delivery_help_rejects_retired_pr_wrappers_and_flags() {
    let repo = fixture();
    let home = tempfile::tempdir().unwrap();
    let listing =
        |args: &[&str]| String::from_utf8(success(run(repo.path(), home.path(), args))).unwrap();
    let verbs = |help: &str, verbs: &[&str], present: bool| {
        for verb in verbs {
            let listed = help.lines().any(|line| {
                line.trim_start()
                    .split_once(' ')
                    .is_some_and(|(v, _)| v == *verb)
            });
            assert_eq!(listed, present, "{verb}: {help}");
        }
    };
    let ws = listing(&["ws", "--help"]);
    verbs(&ws, &["commit", "sync", "publish", "submit", "land"], true);
    verbs(
        &ws,
        &["create", "place", "ls", "rm", "path", "prune", "switch"],
        false,
    );
    let wt = listing(&["wt", "--help"]);
    verbs(&wt, &["create", "ls", "rm", "path", "prune"], true);
    verbs(
        &wt,
        &[
            "place", "list", "switch", "delete", "commit", "sync", "publish", "submit", "land",
        ],
        false,
    );
    let land_help =
        String::from_utf8(success(run(repo.path(), home.path(), &["land", "--help"]))).unwrap();
    assert!(
        land_help.contains("Refuse uncommitted changes"),
        "{land_help}"
    );
    assert!(!land_help.contains("--local"), "{land_help}");
    for args in [
        vec!["pr"],
        vec!["pr", "publish"],
        vec!["arm"],
        vec!["land", "--wait-and-fix"],
        vec!["land", "--local"],
        vec!["publish", "--draft"],
        vec!["repo", "people"],
    ] {
        let output = run(repo.path(), home.path(), &args);
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
        assert!(output.stdout.is_empty(), "{args:?}: {output:?}");
    }
}

#[test]
fn sign_in_has_one_owner_without_predecessor_aliases() {
    let repo = fixture();
    let home = tempfile::tempdir().unwrap();
    for retired in ["auth", "identity", "id", "account"] {
        let output = run(repo.path(), home.path(), &["help", retired, "status"]);
        assert_eq!(output.status.code(), Some(2), "{retired}");
        assert!(output.stdout.is_empty());
    }
    let help = String::from_utf8(success(run(
        repo.path(),
        home.path(),
        &["machine", "auth", "ls", "--help"],
    )))
    .unwrap();
    assert!(help.contains("lf machine auth ls"));
    assert!(help.contains("--json"));
    assert!(!home.path().join(".lf").exists());
}

#[test]
fn release_skills_remain_available_after_retiring_the_command() {
    let repo = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    for args in [&["release", "check"][..], &["repo", "release", "check"][..]] {
        let output = run(repo.path(), home.path(), args);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("release"));
    }
    for skill in ["release-run", "release-notes"] {
        let help = success(run(repo.path(), home.path(), &["help", skill]));
        assert!(String::from_utf8_lossy(&help).contains("skill (builtin)"));
    }
}

#[test]
fn moved_commands_have_one_owner_and_keep_their_short_names() {
    let repo = fixture();
    let home = tempfile::tempdir().unwrap();
    let tree = Cli::command();
    for (short, path) in [
        (vec!["commit"], vec!["ws", "commit"]),
        (vec!["sync"], vec!["ws", "sync"]),
        (vec!["publish"], vec!["ws", "publish"]),
        (vec!["submit"], vec!["ws", "submit"]),
        (vec!["land"], vec!["ws", "land"]),
        (vec!["pool"], vec!["machine", "pool"]),
        (vec!["ci"], vec!["repo", "ci"]),
    ] {
        assert!(tree.find_subcommand(short[0]).is_none(), "{short:?}");
        let help = success(run(
            repo.path(),
            home.path(),
            &[path.clone(), vec!["--help"]].concat(),
        ));
        assert_eq!(
            success(run(
                repo.path(),
                home.path(),
                &[short.clone(), vec!["--help"]].concat()
            )),
            help,
            "{short:?}"
        );
        assert!(String::from_utf8_lossy(&help).contains(&format!("lf {}", path.join(" "))));
    }
    // A root command typed under another owner is not an abbreviation there.
    let misplaced = run(repo.path(), home.path(), &["session", "steer", "--help"]);
    assert_eq!(misplaced.status.code(), Some(2), "{misplaced:?}");
    assert!(!home.path().join(".lf").exists());
}

#[test]
fn installation_configuration_and_app_commands_have_distinct_owners() {
    let repo = fixture();
    let home = tempfile::tempdir().unwrap();
    for (short, owner) in [
        ("install", "self"),
        ("doctor", "machine"),
        ("user", "config"),
    ] {
        let help = success(run(repo.path(), home.path(), &[owner, short, "--help"]));
        assert_eq!(
            success(run(repo.path(), home.path(), &[short, "--help"])),
            help
        );
        assert!(String::from_utf8_lossy(&help).contains(&format!("lf {owner} {short}")));
    }
    let tree = Cli::command();
    let mut machine_commands: Vec<_> = tree
        .find_subcommand("machine")
        .unwrap()
        .get_subcommands()
        .map(|command| command.get_name())
        .collect();
    machine_commands.sort();
    assert_eq!(
        machine_commands,
        [
            "add",
            "auth",
            "cleanup",
            "credentials",
            "doctor",
            "hub",
            "id",
            "ls",
            "ondemand",
            "pool",
            "rm",
            "run",
            "runs",
            "state"
        ]
    );
    let help =
        String::from_utf8(success(run(repo.path(), home.path(), &["help", "--all"]))).unwrap();
    for path in ["self install", "machine doctor", "config user", "open"] {
        assert!(help.contains(path), "{help}");
    }
    assert!(!help.contains("screenshot"));
    assert!(!help.contains("machine desktop"));
    let update = help.lines().find(|line| line.contains("lf work update"));
    assert!(update.is_some_and(|line| line.contains("auto")), "{help}");
    success(run(repo.path(), home.path(), &["help", "open"]));
    assert!(
        !run(repo.path(), home.path(), &["desktop", "open", "--help"])
            .status
            .success()
    );
    success(run(repo.path(), home.path(), &["publish", "--help"]));
    assert!(!home.path().join(".lf").exists());
}

#[test]
fn retired_installation_and_capture_paths_do_not_resolve() {
    let repo = fixture();
    let home = tempfile::tempdir().unwrap();
    for path in [
        vec!["installation", "install"],
        vec!["machine", "install"],
        vec!["machine", "user"],
        vec!["machine", "desktop"],
        vec!["machine", "screenshot"],
        vec!["self", "screenshot"],
        vec!["screenshot"],
        vec!["__screenshot-supervisor"],
    ] {
        let mut args = vec!["help"];
        args.extend(&path);
        let output = run(repo.path(), home.path(), &args);
        assert_eq!(output.status.code(), Some(2), "{path:?}: {output:?}");
        assert!(output.stdout.is_empty());
        if Cli::command().find_subcommand(path[0]).is_some() {
            let mut args = vec!["lf"];
            args.extend(path);
            assert!(Cli::try_parse_from(args).is_err());
        }
    }
    assert!(!home.path().join(".lf").exists());
}

#[test]
fn running_provider_hook_keeps_its_released_alias() {
    // Running providers keep this Stop callback across upgrades (LOO-724).
    let tree = loopflow::lf::navigation::command_tree();
    let hook = tree.find_subcommand("__context-block").unwrap();
    assert!(hook.is_hide_set());
    assert_eq!(
        hook.get_all_aliases().collect::<Vec<_>>(),
        ["__planning-check"]
    );
}

#[test]
fn graph_help_validates_expansion_and_review_boundaries_without_effects() {
    let repo = fixture();
    let home = tempfile::tempdir().unwrap();
    let graph = repo.path().join(".lf/graphs/inspection.yaml");
    fs::write(&graph, "- interactive:\n    name: solo\n    id: review\n").unwrap();
    let output = success(run(
        repo.path(),
        home.path(),
        &["help", "flow", "inspection"],
    ));
    assert!(String::from_utf8_lossy(&output).contains("solo → breakpoint"));
    for (definition, expected) in [
        ("- graph: absent-graph\n", "absent-graph"),
        ("- step:\n    name: solo\n    human: true\n", "retired"),
        ("- interactive:\n    name: solo\n    id: review\n- interactive:\n    name: solo\n    id: review\n", "duplicate step id"),
    ] {
        fs::write(&graph, definition).unwrap();
        let output = run(repo.path(), home.path(), &["help", "flow", "inspection"]);
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains(expected), "{error}");
    }
    for args in [vec!["config", "user", "name"], vec!["pr", "status"]] {
        let output = run(repo.path(), home.path(), &args);
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
    }
    fs::write(
        repo.path().join(".lf/graphs/validate.yaml"),
        "- step: solo\n",
    )
    .unwrap();
    let output = success(run(repo.path(), home.path(), &["help", "flow", "validate"]));
    assert!(String::from_utf8_lossy(&output).contains("solo"));
    assert!(!home.path().join(".lf").exists());
}

#[test]
fn native_skill_help_and_graph_capture_keep_the_selected_source_and_declarations() {
    let repo = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let native = repo.path().join(".claude/skills/audit/SKILL.md");
    fs::create_dir_all(native.parent().unwrap()).unwrap();
    fs::write(&native, "---\ndescription: Audit a project\nagent: Explore\ncontext: fork\nallowed-tools: Read\n---\nAudit $ARGUMENTS using [rules](rules.md).\n").unwrap();
    fs::write(
        native.parent().unwrap().join("rules.md"),
        "Preserve these rules.",
    )
    .unwrap();
    let other = repo.path().join(".agents/skills/audit/SKILL.md");
    fs::create_dir_all(other.parent().unwrap()).unwrap();
    fs::write(&other, "Other source").unwrap();

    let help =
        String::from_utf8(success(run(repo.path(), home.path(), &["help", "audit"]))).unwrap();
    assert!(help.contains(".claude/skills/audit/SKILL.md"), "{help}");
    assert!(help.contains("Audit $ARGUMENTS"), "{help}");
    let entries = json_entries(repo.path(), home.path(), &["skill", "ls", "--json"]);
    let audit = entries
        .iter()
        .find(|entry| entry["name"] == "audit")
        .unwrap();
    assert_eq!(audit["source"], ".claude/skills/audit/SKILL.md");
    assert_eq!(audit["description"], "Audit a project");
    assert!(!entries.iter().any(|entry| entry["name"] == "audit/rules"));

    fs::create_dir_all(repo.path().join(".lf/graphs")).unwrap();
    fs::write(repo.path().join(".lf/graphs/check.yaml"), "- audit\n").unwrap();
    let graph = load_graph("check", repo.path()).unwrap();
    let captured = serde_json::to_string(&graph).unwrap();
    fs::remove_file(&native).unwrap();
    let retained = serde_json::from_str(&captured).unwrap();
    let compiled = compile_graph(&retained, repo.path()).unwrap();
    let ConcreteStep::Skill(step) = &compiled[0] else {
        panic!("expected skill")
    };
    assert!(
        step.skill.agent.is_none(),
        "Claude subagent must not select an lf harness"
    );
    let source = step.skill.source.as_ref().unwrap();
    assert_eq!(source.path, native);
    assert!(source
        .frontmatter
        .as_deref()
        .unwrap()
        .contains("context: fork"));
    assert_eq!(
        step.skill.content.as_deref(),
        Some("Audit $ARGUMENTS using [rules](rules.md).\n")
    );
}

#[test]
fn desktop_verbs_take_pane_paths_without_public_lifetime_tokens() {
    use loopflow::lf::commands::desktop::DesktopKey;
    use loopflow::lf::DesktopCommand;
    let literal = "héλ🙂 \\n \"$(literal)\"";
    let cli = Cli::try_parse_from(["lf", "desktop", "send", "-p", "2/shell:1", literal]).unwrap();
    assert!(matches!(cli.command, Some(Commands::Desktop {
        cmd: DesktopCommand::Send { text: Some(text), target }
    }) if text == literal && target.pane.as_deref() == Some("2/shell:1")));
    let cli = Cli::try_parse_from(["lf", "desktop", "send-key", "enter"]).unwrap();
    assert!(matches!(
        cli.command,
        Some(Commands::Desktop {
            cmd: DesktopCommand::SendKey {
                key: DesktopKey::Enter,
                ..
            }
        })
    ));
    // One shell line, as typed; no `--`.
    let cli = Cli::try_parse_from(["lf", "desktop", "run", "cargo test -p loopflow"]).unwrap();
    assert!(matches!(cli.command, Some(Commands::Desktop {
        cmd: DesktopCommand::Run { line: Some(line), .. }
    }) if line == "cargo test -p loopflow"));
    let cli =
        Cli::try_parse_from(["lf", "desktop", "do", "page", "-p", "tiles", "page=2"]).unwrap();
    assert!(matches!(cli.command, Some(Commands::Desktop {
        cmd: DesktopCommand::Do { action, args, target }
    }) if action == "page" && args == ["page=2"] && target.pane.as_deref() == Some("tiles")));
    for removed in [
        &["desktop", "text", "hello"][..],
        &["desktop", "read", "--region", "screen"],
        &["desktop", "restore"],
        &["desktop", "goto", "2"],
        &["desktop", "view", "show"],
        &["desktop", "dashboard", "pin"],
        &["desktop", "portfolio"],
        &["desktop", "zoom"],
        &["desktop", "zoom", "-b", "shell", "--on"],
        &["desktop", "zoom", "-t", "2", "--on"],
        &["desktop", "back", "-p", "shell"],
        &["desktop", "send", "--surface", "removed", "text"],
    ] {
        assert!(
            Cli::try_parse_from(std::iter::once("lf").chain(removed.iter().copied())).is_err(),
            "{removed:?}"
        );
    }
    assert!(Cli::try_parse_from(["lf", "desktop", "send-key", "arbitrary-bytes"]).is_err());
}

#[test]
fn portable_help_describes_exact_kind_selection() {
    let repo = fixture();
    let home = tempfile::tempdir().unwrap();
    fs::create_dir_all(repo.path().join(".lf/graphs/team")).unwrap();
    fs::write(repo.path().join(".lf/graphs/team/check.yaml"), "- solo\n").unwrap();
    fs::write(
        repo.path().join(".lf/skills/team-check.md"),
        "Explicit skill body",
    )
    .unwrap();
    let help =
        |args: &[&str]| String::from_utf8(success(run(repo.path(), home.path(), args))).unwrap();
    let graph = help(&["help", "team/check"]);
    assert!(graph.contains("team/check — graph"));
    assert!(graph.contains("team-check"));
    let skill = help(&["help", "team-check"]);
    assert!(skill.contains("team-check — skill"));
    assert!(!skill.contains("graph wins untyped lookup"));
    assert!(!skill.contains("Untyped lookup selects"));
    fs::write(repo.path().join(".lf/graphs/team-check.yaml"), "- solo\n").unwrap();
    assert!(help(&["help", "team-check"]).contains("team-check — graph"));
    assert!(help(&["help", "skill", "team-check"])
        .contains("Untyped lookup selects the same-named graph"));
}

#[test]
fn structured_help_describes_desktop_shell_as_private_runtime() {
    use loopflow::lf::navigation::describe_command;
    let repo = fixture();
    let home = tempfile::tempdir().unwrap();
    let output = success(run(
        repo.path(),
        home.path(),
        &["help", "desktop", "shell", "--json"],
    ));
    let runtime: serde_json::Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(runtime["definition"]["command"], "lf desktop shell");
    assert_eq!(
        runtime["definition"].get("result_schema"),
        Some(&serde_json::Value::Null)
    );
    assert!(!home.path().join(".lf").exists());
    for recursive in [false, true] {
        let desktop = describe_command(&["desktop".into()], recursive).unwrap();
        assert!(!desktop["definition"]["commands"]
            .as_array()
            .unwrap()
            .iter()
            .any(|command| command["command"] == "lf desktop shell"));
    }
}

#[test]
fn structured_help_describes_pane_creation_and_read_results_without_desktop() {
    use loopflow::lf::navigation::describe_command;
    let repo = fixture();
    let home = tempfile::tempdir().unwrap();
    let output = success(run(
        repo.path(),
        home.path(),
        &["help", "desktop", "run", "--json"],
    ));
    let shell: serde_json::Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(
        shell,
        describe_command(&["desktop".into(), "run".into()], false).unwrap()
    );
    assert!(!home.path().join(".lf").exists());
    let definition = &shell["definition"];
    let args = definition["arguments"].as_array().unwrap();
    assert!(!args.iter().any(|arg| arg["name"] == "axis"));
    assert!(definition["result_schema"]["properties"]["tab"].is_object());
    assert!(definition["result_schema"]["properties"]["target"].is_object());
    for name in ["pane", "window", "line"] {
        assert!(
            args.iter()
                .any(|arg| arg["name"] == name && arg["required"] == false),
            "{name}"
        );
    }
    assert!(!args
        .iter()
        .any(|arg| arg["name"] == "task" || arg["name"] == "block" || arg["name"] == "target"));
    assert_eq!(
        definition["result_schema"]["properties"]["destination"]["$ref"],
        "#/$defs/DesktopDestination"
    );
    let read = describe_command(&["desktop".into(), "capture".into()], false).unwrap();
    let region = read["definition"]["arguments"]
        .as_array()
        .unwrap()
        .iter()
        .find(|arg| arg["name"] == "region")
        .unwrap();
    assert_eq!(
        region["values"],
        serde_json::json!(["screen", "scrollback", "selection"])
    );
    assert!(read["definition"]["result_schema"]["$defs"]["DesktopTextResult"].is_object());
    assert!(describe_command(&["desktop".into(), "split".into()], false).is_err());
    let all = describe_command(&["desktop".into()], true).unwrap();
    assert!(all["definition"]["commands"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|command| {
            // A wait prints its subject's presentation type, which carries no schema.
            command["command"] != "lf desktop wait"
        })
        .all(|command| command["result_schema"].is_object()));
}

#[test]
fn help_lists_and_reads_embedded_guides_offline() {
    let repo = fixture();
    let home = tempfile::tempdir().unwrap();

    let index =
        String::from_utf8(success(run(repo.path(), home.path(), &["help", "--docs"]))).unwrap();
    assert!(index.contains("agent-api"), "{index}");
    assert!(index.contains("work"), "{index}");
    assert!(index.contains("sessions"), "{index}");

    let index_json: serde_json::Value = serde_json::from_slice(&success(run(
        repo.path(),
        home.path(),
        &["help", "--docs", "--json"],
    )))
    .unwrap();
    let topics: Vec<&str> = index_json
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["topic"].as_str().unwrap())
        .collect();
    assert!(topics.contains(&"agent-api"));
    assert!(topics.contains(&"work"));

    let work = String::from_utf8(success(run(
        repo.path(),
        home.path(),
        &["help", "work", "--docs"],
    )))
    .unwrap();
    let work_md = String::from_utf8(success(run(
        repo.path(),
        home.path(),
        &["help", "--docs", "work.md"],
    )))
    .unwrap();
    assert_eq!(work, work_md);
    assert!(work.starts_with("# Work\n"), "{work}");
    let command = success(run(repo.path(), home.path(), &["help", "work"]));
    assert!(String::from_utf8_lossy(&command).contains("Usage: lf work"));
    for args in [
        &["help", "work", "ls", "--docs"][..],
        &["--docs", "work.md", "help"][..],
    ] {
        let output = run(repo.path(), home.path(), args);
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
        assert!(output.stdout.is_empty());
    }

    let agent_api_json: serde_json::Value = serde_json::from_slice(&success(run(
        repo.path(),
        home.path(),
        &["help", "agent-api", "--json"],
    )))
    .unwrap();
    assert_eq!(agent_api_json["topic"], "agent-api");
    assert_eq!(agent_api_json["title"], "The Agent API");
    assert!(agent_api_json["content"]
        .as_str()
        .unwrap()
        .contains("lf -b -a codex research"));

    let unknown = run(
        repo.path(),
        home.path(),
        &["help", "--docs", "nonexistent-topic"],
    );
    assert!(!unknown.status.success());
    let stderr = String::from_utf8_lossy(&unknown.stderr);
    assert!(stderr.contains("unknown doc topic"), "{stderr}");
    assert!(stderr.contains("agent-api"), "{stderr}");

    // Embedded docs require no store, no repo config, and leave ~/.lf untouched.
    assert!(!home.path().join(".lf").exists());
}

#[test]
fn skill_and_loopflow_cli_examples_resolve_against_command_tree() {
    let workspace_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let tree = Cli::command();
    let mut tree = tree;
    tree.build();

    let extract_lf_commands = |text: &str| -> Vec<Vec<String>> {
        let mut commands = Vec::new();
        let mut in_bash = false;
        let mut push_line = |raw: &str| {
            let line = raw.split('#').next().unwrap_or(raw).trim();
            let Some(rest) = line.strip_prefix("lf ") else {
                return;
            };
            let tokens: Vec<String> = rest.split_whitespace().map(str::to_string).collect();
            if !tokens.is_empty() {
                commands.push(tokens);
            }
        };
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("```bash") {
                in_bash = true;
                continue;
            }
            if in_bash && trimmed.starts_with("```") {
                in_bash = false;
                continue;
            }
            if in_bash {
                push_line(trimmed);
                continue;
            }
            let mut rest = trimmed;
            while let Some(start) = rest.find('`') {
                let after = &rest[start + 1..];
                let Some(end) = after.find('`') else {
                    break;
                };
                push_line(&after[..end]);
                rest = &after[end + 1..];
            }
        }
        commands
    };

    let mut documents = vec![
        "skills/loopflow/SKILL.md".to_string(),
        "rust/loopflow-definitions/src/builtins/LOOPFLOW.md".to_string(),
    ];
    let mut pending = vec![workspace_root.join("rust/loopflow-definitions/src/builtins")];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|ext| ext == "md")
                && path
                    .parent()
                    .and_then(Path::file_name)
                    .is_some_and(|n| n == "skill")
            {
                let rel = path.strip_prefix(&workspace_root).unwrap();
                documents.push(rel.to_string_lossy().into_owned());
            }
        }
    }
    for rel in documents.iter().map(String::as_str) {
        let text = fs::read_to_string(workspace_root.join(rel)).unwrap();
        let invocations = extract_lf_commands(&text);
        assert!(
            !invocations.is_empty() || rel.contains("builtins/") && rel.contains("/skill/"),
            "{rel} has no lf examples"
        );
        for tokens in invocations {
            // Skip root flags before the command or skill name.
            let mut index = 0;
            while index < tokens.len() && tokens[index].starts_with('-') {
                let flag = &tokens[index];
                index += 1;
                if matches!(
                    flag.as_str(),
                    "-a" | "--agent" | "--cwd" | "--work" | "--ws"
                ) && index < tokens.len()
                {
                    index += 1;
                }
            }
            let Some(first) = tokens.get(index) else {
                continue;
            };
            if first == ":"
                || first.starts_with('<')
                || first.starts_with('[')
                || loopflow_definitions::builtins::resolve_builtin_skill(first).is_some()
                || loopflow_definitions::builtins::resolve_builtin_graph(first).is_some()
            {
                continue;
            }
            let mut path = vec![first.clone()];
            if let Some(second) = tokens.get(index + 1) {
                let looks_like_subcommand = !second.starts_with('-')
                    && !second.starts_with('<')
                    && !second.starts_with('[')
                    && !second.starts_with('\'')
                    && second != "main"
                    && second != "<<'EOF'";
                if looks_like_subcommand
                    && matches!(
                        first.as_str(),
                        "task"
                            | "pr"
                            | "session"
                            | "flow"
                            | "skill"
                            | "wave"
                            | "machine"
                            | "config"
                            | "desktop"
                    )
                {
                    path.push(second.clone());
                }
            }
            assert!(
                loopflow::lf::navigation::resolve_path(&tree, &path).is_ok(),
                "{rel}: `lf {}` does not resolve in the CLI command tree (from `{}`)",
                path.join(" "),
                tokens.join(" ")
            );
        }
    }
}

#[test]
fn nested_global_flags_have_distinct_ids() {
    fn walk(cmd: &clap::Command, path: &str, ancestor_globals: &[String]) {
        let mut own_globals = Vec::new();
        for arg in cmd.get_arguments() {
            if !arg.is_global_set() {
                continue;
            }
            let id = arg.get_id().as_str().to_string();
            assert!(
                !ancestor_globals.contains(&id),
                "subcommand `{path}` defines a global arg with id `{id}` that collides with an ancestor global flag; give the nested flag a distinct #[arg(id = ...)]"
            );
            own_globals.push(id);
        }
        let mut next = ancestor_globals.to_vec();
        next.extend(own_globals);
        for sub in cmd.get_subcommands() {
            let sub_path = format!("{path} {}", sub.get_name());
            walk(sub, &sub_path, &next);
        }
    }

    let root = Cli::command();
    let root_globals: Vec<String> = root
        .get_arguments()
        .filter(|arg| arg.is_global_set())
        .map(|arg| arg.get_id().as_str().to_string())
        .collect();
    for sub in root.get_subcommands() {
        let sub_path = format!("lf {}", sub.get_name());
        walk(sub, &sub_path, &root_globals);
    }
}

#[test]
fn public_discovery_hides_plumbing_but_its_exact_commands_still_parse() {
    let repo = fixture();
    let home = tempfile::tempdir().unwrap();
    let read = |args: &[&str]| success(run(repo.path(), home.path(), args));
    let spec: serde_json::Value =
        serde_json::from_slice(&read(&["help", "--all", "--json"])).unwrap();
    let names = |rows: &serde_json::Value, key: &str| {
        let mut names: Vec<String> = rows
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row[key].as_str().unwrap().into())
            .collect();
        names.sort();
        names
    };
    assert_eq!(
        names(&spec["root_arguments"], "name"),
        [
            "agent",
            "batch",
            "clipboard",
            "cwd",
            "docs",
            "explain",
            "interactive",
            "json",
            "machine",
            "verbose",
            "work",
            "ws",
            "yolo",
        ]
    );
    let root = spec["definition"]["commands"].as_array().unwrap();
    assert!(root.iter().all(|row| row["command"] != "lf on"));
    for owner in ["skill", "flow"] {
        let row = root
            .iter()
            .find(|row| row["command"] == format!("lf {owner}"))
            .unwrap();
        assert_eq!(
            names(&row["commands"], "command"),
            ["customize", "ls", "run", "show"].map(|verb| format!("lf {owner} {verb}"))
        );
    }

    let all = String::from_utf8(read(&["help", "--all"])).unwrap();
    for (owner, verbs) in [
        ("", &["holder", "__step"][..]),
        ("server", &["run", "connect", "describe", "receipt"]),
        ("session", &["observe-status", "send", "receive"]),
        ("machine", &["credentials"]),
    ] {
        let mut parent = vec!["lf"];
        let children = if owner.is_empty() {
            root
        } else {
            parent.push(owner);
            root.iter()
                .find(|row| row["command"] == parent.join(" "))
                .unwrap()["commands"]
                .as_array()
                .unwrap()
        };
        let help_path = if owner.is_empty() {
            vec!["--help"]
        } else {
            vec![owner, "--help"]
        };
        let help = String::from_utf8(read(&help_path)).unwrap();
        for verb in verbs {
            let path = [parent.as_slice(), &[*verb]].concat().join(" ");
            assert!(!children.iter().any(|row| row["command"] == path), "{path}");
            assert!(
                !all.lines()
                    .any(|line| line.starts_with(&format!("{path}  "))),
                "{path}"
            );
            assert!(
                !help
                    .lines()
                    .filter_map(|line| line.split_whitespace().next())
                    .any(|name| name == *verb),
                "{path}"
            );
        }
    }
    for name in ["lf list", "lf docs"] {
        assert!(!root.iter().any(|row| row["command"] == name));
    }
    let tree = loopflow::lf::navigation::command_tree();
    assert!(
        loopflow::lf::navigation::resolve_child(&tree, "holder", &[])
            .unwrap()
            .is_some()
    );
    assert!(loopflow::lf::navigation::resolve_child(&tree, "hol", &[])
        .unwrap()
        .is_none());
    let server_schema: serde_json::Value =
        serde_json::from_slice(&read(&["server", "describe", "--json"])).unwrap();
    assert!(server_schema["$defs"]["RunStep"].is_object());
    assert!(!home.path().join(".lf").exists());
}

#[test]
fn skill_show_and_customize_report_resolved_content_and_path() {
    let repo = fixture();
    let home = tempfile::tempdir().unwrap();
    let read = |args: &[&str]| -> serde_json::Value {
        serde_json::from_slice(&success(run(repo.path(), home.path(), args))).unwrap()
    };
    let shown = read(&["skill", "show", "paired", "--json"]);
    assert_eq!(shown, read(&["help", "skill", "paired", "--json"]));
    assert_eq!(
        shown,
        serde_json::from_str::<serde_json::Value>(include_str!(
            "../../../tests/fixtures/dto/cli_skill_show.json"
        ))
        .unwrap()
    );
    let customized = read(&["skill", "customize", "qa", "--json"]);
    assert!(customized["path"]
        .as_str()
        .unwrap()
        .ends_with(".lf/skills/qa.md"));
    let skill = fs::read_to_string(repo.path().join(".lf/skills/qa.md")).unwrap();
    assert!(skill.contains("extends: lf:qa"), "{skill}");
}

#[test]
fn work_diff_files_parses_through_the_task_alias_and_worktree_create_drops_handoff_flags() {
    let parse = |args: &[&str]| {
        let args = args.iter().map(|arg| arg.to_string()).collect();
        Cli::try_parse_from(normalize_args(args).unwrap())
    };
    for args in [
        ["lf", "task", "diff", "W-1", "--files"],
        ["lf", "work", "diff", "W-1", "--files"],
        ["lf", "work", "diff", "W-1", "--stat"],
    ] {
        parse(&args).unwrap_or_else(|error| panic!("{args:?}: {error}"));
    }
    for flag in ["--directive", "--design"] {
        assert!(
            parse(&["lf", "worktree", "create", "scratch", flag, "x"]).is_err(),
            "{flag}"
        );
    }
}

#[test]
fn public_help_says_work_flow_and_run_and_unique_verbs_stand_alone() {
    let repo = fixture();
    let home = tempfile::tempdir().unwrap();
    let spec: serde_json::Value = serde_json::from_slice(&success(run(
        repo.path(),
        home.path(),
        &["help", "--all", "--json"],
    )))
    .unwrap();
    let retired = regex::Regex::new(r"\b(Tasks?|Graphs?|Waves?|Dashboards?)\b").unwrap();
    let mut pending = vec![&spec["definition"]];
    let mut leaves = Vec::new();
    let mut verbs = std::collections::HashMap::<String, usize>::new();
    while let Some(command) = pending.pop() {
        let path: Vec<String> = command["command"]
            .as_str()
            .unwrap()
            .split_whitespace()
            .skip(1)
            .map(String::from)
            .collect();
        let arguments = command["arguments"].as_array().into_iter().flatten();
        for described in std::iter::once(command).chain(arguments) {
            let text = described["description"].as_str().unwrap_or_default();
            assert!(!retired.is_match(text), "lf {}: {text}", path.join(" "));
        }
        let children: Vec<_> = command["commands"]
            .as_array()
            .into_iter()
            .flatten()
            .collect();
        if let Some(verb) = path.last() {
            *verbs.entry(verb.clone()).or_default() += 1;
            if children.is_empty() {
                leaves.push(path);
            }
        }
        pending.extend(children);
    }
    let resolved = |verb: &str| {
        normalize_args(vec!["lf".into(), verb.into()])
            .unwrap_or_else(|error| panic!("lf {verb}: {error}"))[1..]
            .join(" ")
    };
    for path in &leaves {
        let verb = path.last().unwrap();
        if verbs[verb] == 1 {
            assert_eq!(resolved(verb), path.join(" "));
        }
    }
    for (verb, owner) in [
        ("ready", "ready"),
        ("attend", "work attend"),
        ("answer", "run answer"),
        ("resume", "session resume"),
        ("restart", "session restart"),
        ("prune", "worktree prune"),
        ("login", "machine auth login"),
        ("logout", "machine auth logout"),
        ("doctor", "machine doctor"),
        ("land", "ws land"),
    ] {
        assert_eq!(resolved(verb), owner);
    }
    let top: Vec<&str> = spec["definition"]["commands"]
        .as_array()
        .unwrap()
        .iter()
        .map(|command| command["command"].as_str().unwrap())
        .map(|command| command.trim_start_matches("lf "))
        .collect();
    assert_eq!(
        top,
        [
            "work", "run", "usage", "memory", "steer", "session", "open", "page", ":", "flow",
            "skill", "desktop", "ws", "worktree", "server", "ready", "machine", "repo", "config",
            "self", "help",
        ]
    );
}
