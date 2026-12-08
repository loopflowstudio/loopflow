//! The transport parses only its own options. The addressed CLI owns the rest.

use clap::{CommandFactory, Parser};

use super::parse_remote_command;
use crate::lf::{Cli, OnArgs};
use loopflow_execution::machine::connection::transport_failure;

fn invoke(args: &[&str]) -> Result<Option<OnArgs>, clap::Error> {
    let argv = std::iter::once("lf")
        .chain(args.iter().copied())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    OnArgs::parse_argv(&argv)
}

#[test]
fn machine_dispatch_preserves_the_command_payload() {
    for payload in [
        &["--work", "remote-only-task", "implement"][..],
        &["--ws", "remote-only-worktree", "status"],
        &["--help"],
        &["--version"],
        &["task", "move", "LOO-12", "--machine", "mini", "--json"],
        &["repo", "ci", "--repo", "owner/checkout", "--json"],
        &[
            "-i",
            "--browser",
            "on",
            "-a",
            "claude",
            ":",
            "--",
            "--forward-agent",
        ],
    ] {
        let args = [
            "on",
            "worker",
            "--forward-agent",
            "--repo",
            "other checkout",
        ]
        .into_iter()
        .chain(payload.iter().copied())
        .collect::<Vec<_>>();
        let on = invoke(&args).unwrap().unwrap();
        assert_eq!(on.machine, "worker");
        assert!(on.forward_agent);
        assert_eq!(on.repo.as_deref(), Some("other checkout"));
        assert_eq!(on.argv, payload, "{args:?}");
    }
}

#[test]
fn machine_dispatch_requires_a_machine_and_payload() {
    assert!(invoke(&["status"]).unwrap().is_none());
    assert!(invoke(&["task", "move", "LOO-12", "--machine", "mini"])
        .unwrap()
        .is_none());
    assert!(invoke(&["on"]).is_err());
    assert!(invoke(&["on", "mini"]).is_err());
    assert!(
        !invoke(&["on", "mini", "status"])
            .unwrap()
            .unwrap()
            .forward_agent
    );
    assert_eq!(
        invoke(&["on", "--help"]).unwrap_err().kind(),
        clap::error::ErrorKind::DisplayHelp
    );
    let error = parse_remote_command(&["lf".into(), "status".into()])
        .unwrap_err()
        .to_string();
    assert!(error.contains("remote `lf` is implicit"), "{error}");
}

#[test]
fn machine_dispatch_exposes_exactly_the_public_root_flags() {
    let command = Cli::command();
    command.clone().debug_assert();
    let mut flags = command
        .get_arguments()
        .filter_map(|arg| arg.get_long())
        .collect::<Vec<_>>();
    flags.sort_unstable();
    assert_eq!(
        flags,
        [
            "agent",
            "batch",
            "browser",
            "clipboard",
            "cwd",
            "docs",
            "explain",
            "interactive",
            "json",
            "verbose",
            "work",
            "ws",
            "yolo",
        ]
    );
    for flag in [
        "--machine",
        "--repo-id",
        "--task",
        "--wave",
        "--wt",
        "--repo",
        "--setting",
        "--context",
        "--diff",
        "--chrome",
        "--forward-agent",
    ] {
        let error = Cli::try_parse_from(["lf", flag, "x", "help"]).unwrap_err();
        assert_eq!(error.exit_code(), 2, "{flag}");
    }
}

#[test]
fn ssh_failures_name_their_recovery() {
    for (diagnostic, category) in [
        ("Permission denied (publickey).", "needs-sign-in"),
        (
            "No ED25519 host key is known for mini and you have requested strict checking.\nHost key verification failed.",
            "host-key unknown",
        ),
        (
            "WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!\nHost key verification failed.",
            "host-key changed",
        ),
        ("connect to host mini port 22: Connection refused", "unreachable"),
        ("", "unreachable"),
    ] {
        let error = transport_failure("mini", diagnostic).to_string();
        assert!(error.contains(category), "{error}");
        assert!(error.contains("ssh -o ControlPath=none -- 'mini'"), "{error}");
        assert!(error.contains(diagnostic), "{error}");
    }
}
