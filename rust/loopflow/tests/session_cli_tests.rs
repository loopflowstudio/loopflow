use crate::support::{self, prepare_conversation, record_native, CALLER};
use loopflow_execution::process::attachment;
use loopflow_execution::work::task::{GithubPr, PrPublication, TaskPr, TaskPrId};
use loopflow_model::id::WorkId;

use std::process::{Command, Output};

fn command(home: &std::path::Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_lf"));
    for (name, _) in std::env::vars_os() {
        let key = name.to_string_lossy();
        if key.starts_with("LF_") || key.starts_with("LOOPFLOW_") {
            command.env_remove(name);
        }
    }
    command
        .args(args)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .env("LF_HOME", home)
        .env("LF_BIN", env!("CARGO_BIN_EXE_lf"))
        .env_remove("LF_CAPTURE_KEY")
        .env_remove("LF_RUN_DIR")
        .env_remove("LF_TRACE_ID")
        .env_remove("LF_PROCESS_ID")
        .env_remove("LF_GRAPH_ID")
        .env_remove("LF_WAVE_ID")
        .env_remove("LF_TERMINAL_ID")
        .env_remove("LF_TERMINAL_TTY")
        .env("RUST_LOG", "off");
    command
}

#[cfg(unix)]
fn install_codex_fixture(home: &std::path::Path, thread: Option<&str>) {
    crate::support::install_native_codex(&home.join("bin"));
    if let Some(thread) = thread {
        std::fs::write(home.join("native-thread"), thread).unwrap();
        std::fs::write(
            home.join("native-turns.json"),
            r#"[{"id":"previous","status":"completed","items":[]}]"#,
        )
        .unwrap();
    }
}

fn run(home: &std::path::Path, args: &[&str]) -> Output {
    command(home, args).output().unwrap()
}

#[test]
fn session_cli_uses_one_truthful_resolution_contract() {
    let home = tempfile::tempdir().unwrap();
    let help = run(home.path(), &["session", "--help"]);
    assert!(help.status.success());
    let help = String::from_utf8_lossy(&help.stdout);
    assert!(!help
        .lines()
        .any(|line| line.trim_start().starts_with("ask ")));
    for args in [&["ask", "Help"][..], &["session", "ask", "Help"]] {
        assert!(!run(home.path(), args).status.success());
    }
    assert!(!help.contains("advance"));
    assert!(!help.contains("iterate"));
    assert!(!help.contains("complete"));
    assert!(!help.contains("ready"));
    for verb in ["resume", "ls", "restart"] {
        assert!(
            help.lines()
                .any(|line| line.trim_start().starts_with(&format!("{verb} "))),
            "{help}"
        );
    }
    for alias in ["attach", "list", "new", "switch", "move"] {
        assert!(
            !help
                .lines()
                .any(|line| line.trim_start().starts_with(&format!("{alias} "))),
            "{help}"
        );
    }
    assert!(help.contains("restart"));
    assert!(!help.contains("connect"));
    assert!(!help.contains("accept"));
    assert!(!help.contains("decline"));
    assert!(!help.contains("send-back"));

    for flag in ["--resume", "--events", "--transcript"] {
        let removed = run(home.path(), &["session", "show", "historical-input", flag]);
        assert_eq!(removed.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&removed.stderr)
            .contains(&format!("unexpected argument '{flag}'")));
    }

    for args in [
        &["session", "ready", "Feedback"][..],
        &["session", "complete", "missing-session"],
        &["session", "stop-client", "missing-input"],
        &["session", "serve-graph"],
        &["session", "ensure"],
        &["session", "connect", "missing-session"],
        &["session", "serve", "--", "/bin/cat"],
    ] {
        let output = run(home.path(), args);
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("unrecognized subcommand"));
    }
    // The explicit terminal marker still selects the legacy relay path.
    let output = run(
        home.path(),
        &["session", "resume", "--terminal", "not-a-terminal-id"],
    );
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr)
        .contains("lf session resume names `--terminal TERMINAL_ID`"));
    let output = run(
        home.path(),
        &[
            "session",
            "resume",
            "missing-session",
            "--prepare",
            "--json",
        ],
    );
    assert!(!output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stderr).trim(),
        "Error: Session missing-session was not found"
    );
}

#[test]
fn session_restart_prints_the_active_agent_receipt_before_the_skip_marker() {
    let home = tempfile::tempdir().unwrap();
    let repo = loopflow_test_support::TestRepo::new();
    let (id, ..) = prepare_conversation(home.path(), repo.path(), "claude", "Docs cleanup");
    let output = run(
        home.path(),
        &[
            "session", "restart", "--on", "claude", "-a", "claude", "--all",
        ],
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!("{id}  Docs cleanup: Already on Claude (skipped)\n")
    );
}

#[test]
fn session_restart_on_a_harness_moves_only_that_harness() {
    let home = tempfile::tempdir().unwrap();
    let repo = loopflow_test_support::TestRepo::new();
    let (target, ..) = prepare_conversation(home.path(), repo.path(), "claude", "Switch me");
    let (other, ..) = prepare_conversation(home.path(), repo.path(), "opencode", "Leave me alone");

    let invoke = |args: &[&str]| -> serde_json::Value {
        let output = command(home.path(), args)
            .current_dir(repo.path())
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    };
    let switched = invoke(&[
        "session", "restart", "--on", "claude", "-a", "codex", "--all", "--json",
    ]);
    assert_eq!(switched["moved"][0]["id"], target, "{switched}");
    assert_eq!(switched["pending"], serde_json::json!([]));
    assert_eq!(switched["skipped"], serde_json::json!([]));
    let card = |id: &str| invoke(&["session", "show", id, "--json"]);
    assert_eq!(card(&target)["session"]["provider"], "codex");
    assert_eq!(card(&other)["session"]["provider"], "opencode");
    assert_eq!(switched["moved"].as_array().unwrap().len(), 1, "{switched}");
}

#[cfg(unix)]
#[test]
fn development_session_handoff_keeps_its_binary_and_home() {
    use std::os::unix::fs::PermissionsExt;

    if loopflow::build_info::provenance().is_release() {
        return; // This fixture exercises an uninstalled development binary.
    }
    let home = tempfile::tempdir().unwrap();
    let bin = home.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let other = bin.join("lf");
    std::fs::write(&other, "#!/bin/sh\necho wrong-Machine >&2\nexit 91\n").unwrap();
    std::fs::set_permissions(&other, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::join_paths([bin, "/usr/bin".into(), "/bin".into()]).unwrap();
    let (id, ..) = prepare_conversation(
        home.path(),
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")),
        "codex",
        "Keep this development review",
    );
    let command = |binary: &str| {
        let mut command = Command::new(binary);
        command
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .env("PATH", &path)
            .env("LF_HOME", home.path())
            .env("RUST_LOG", "off");
        for name in [
            "LF_BIN",
            "CARGO_BIN_EXE_lf",
            "LF_CAPTURE_KEY",
            "LF_RUN_DIR",
            "LF_TRACE_ID",
            "LF_PROCESS_ID",
            "LF_GRAPH_ID",
        ] {
            command.env_remove(name);
        }
        command
    };
    let prepared = command(env!("CARGO_BIN_EXE_lf"))
        .args(["session", "resume", &id, "--prepare", "--json"])
        .output()
        .unwrap();
    assert!(
        prepared.status.success(),
        "{}",
        String::from_utf8_lossy(&prepared.stderr)
    );
    let output = command(env!("CARGO_BIN_EXE_lf"))
        .args(["session", "ls", "--json", "--all"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let listed: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let argv = listed[0]["open_argv"].as_array().unwrap();
    let other_home = tempfile::tempdir().unwrap();
    let reopened = command(argv[0].as_str().unwrap())
        .args(argv[1..].iter().map(|arg| arg.as_str().unwrap()))
        .env("LF_HOME", other_home.path())
        .arg("--prepare")
        .arg("--json")
        .output()
        .unwrap();
    assert!(
        reopened.status.success(),
        "{}",
        String::from_utf8_lossy(&reopened.stderr)
    );
    let reopened: serde_json::Value = serde_json::from_slice(&reopened.stdout).unwrap();
    assert_eq!(reopened["id"], id);
    assert!(!other_home.path().join("loopflow.db").exists());
}

#[test]
fn prepared_conversation_keeps_captured_input_without_a_run_before_provider_start() {
    let home = tempfile::tempdir().unwrap();
    let (id, run_id, dir) = prepare_conversation(
        home.path(),
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")),
        "codex",
        "Do not launch",
    );
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["artifact_key"], run_id.as_str());
    assert_eq!(manifest["caller_artifact_key"], CALLER);
    let opened = run(
        home.path(),
        &["session", "resume", &id, "--prepare", "--json"],
    );
    assert!(
        opened.status.success(),
        "{}",
        String::from_utf8_lossy(&opened.stderr)
    );
    let opened: serde_json::Value = serde_json::from_slice(&opened.stdout).unwrap();
    assert!(opened.get("run_id").is_none());
    assert_eq!(opened["state"], "unknown");
    assert!(dir.join("prepared").exists());
    assert!(!dir.join("provider-clients").exists());
    assert!(!dir.join("terminal.json").exists());
    let inspected = run(
        home.path(),
        &["session", "show", &id, "--history", "--json"],
    );
    assert!(
        inspected.status.success(),
        "{}",
        String::from_utf8_lossy(&inspected.stderr)
    );
    let inspected: serde_json::Value = serde_json::from_slice(&inspected.stdout).unwrap();
    assert_eq!(inspected["artifact_key"], run_id.as_str());
    assert_eq!(inspected["caller_artifact_key"], CALLER);
    assert!(inspected["recorded_outcome"].is_null());
    let listed = run(home.path(), &["session", "show", &id, "--json"]);
    assert!(
        listed.status.success(),
        "{}",
        String::from_utf8_lossy(&listed.stderr)
    );
    let listed: serde_json::Value = serde_json::from_slice(&listed.stdout).unwrap();
    assert!(listed["session"].get("run_id").is_none());
    assert!(!dir.join("events.jsonl").exists());
    let db = rusqlite::Connection::open(home.path().join("loopflow.db")).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM runs", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM session_inputs WHERE session_id=?1",
            [&id],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
}

#[cfg(unix)]
#[test]
fn boundary_launch_and_resume_remain_openable_while_provider_waits() {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    for resume in [true, false] {
        let home = tempfile::tempdir().unwrap();
        let (id, run_id, dir) =
            prepare_conversation(home.path(), home.path(), "opencode", "Local proof");
        let (id, run_id) = (id.as_str(), run_id.as_str());
        // Old live Runs must survive the history reader's seven-day window.
        let mut manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join("manifest.json")).unwrap()).unwrap();
        manifest["created_at"] = serde_json::json!("2020-01-01T00:00:00Z");
        std::fs::write(dir.join("manifest.json"), manifest.to_string()).unwrap();

        // The native history belongs to this isolated fixture. The executable below
        // stands in for the provider; both opens exercise the real CLI and locks.
        if resume {
            let db = rusqlite::Connection::open(home.path().join("loopflow.db")).unwrap();
            db.execute(
                "UPDATE agent_sessions SET provider_thread='ses_resume-proof' WHERE id=?1",
                [id],
            )
            .unwrap();
            db.execute(
                "UPDATE session_inputs SET provider_thread='ses_resume-proof',provider_account=NULL
                 WHERE session_id=?1 AND receipt_key=?2",
                [id, run_id],
            )
            .unwrap();
            std::fs::remove_file(dir.join("manifest.json")).unwrap();
        }
        std::fs::write(
            home.path().join("native-sessions.json"),
            r#"{"ses_resume-proof":[]}"#,
        )
        .unwrap();
        std::fs::write(
            home.path().join("native-locations.json"),
            serde_json::json!({"ses_resume-proof": home.path()}).to_string(),
        )
        .unwrap();
        let bin = home.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let provider = bin.join("opencode");
        std::fs::write(
            &provider,
            include_str!("../../loopflow-execution/tests/support/opencode_cli.py")
                .replace("__WAIT__", "True"),
        )
        .unwrap();
        std::fs::set_permissions(&provider, std::fs::Permissions::from_mode(0o755)).unwrap();
        let evidence = home.path().join("resumed");
        let mut first = command(home.path(), &["session", "resume", id])
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    bin.display(),
                    std::env::var("PATH").unwrap_or_default()
                ),
            )
            .env("LF_RESUME_PROOF", &evidence)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // An upper bound: a debug `lf` on a busy machine launches slowly.
        let deadline = Instant::now() + Duration::from_secs(180);
        while !evidence.exists() && Instant::now() < deadline && first.try_wait().unwrap().is_none()
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        if !evidence.exists() {
            let _ = first.kill();
            let output = first.wait_with_output().unwrap();
            panic!(
                "fixture provider did not start: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        let selector = id;
        // Drain metadata independently of process exit: a captured prompt can
        // exceed the OS pipe buffer while the provider is deliberately waiting.
        let metadata_stdout = home.path().join("metadata-stdout");
        let metadata_stderr = home.path().join("metadata-stderr");
        let mut second = command(
            home.path(),
            &["session", "resume", selector, "--prepare", "--json"],
        )
        .stdout(Stdio::from(
            std::fs::File::create(&metadata_stdout).unwrap(),
        ))
        .stderr(Stdio::from(
            std::fs::File::create(&metadata_stderr).unwrap(),
        ))
        .spawn()
        .unwrap();
        // The provider waits on stdin indefinitely, so a slow machine cannot pass by accident.
        let deadline = Instant::now() + Duration::from_secs(60);
        while second.try_wait().unwrap().is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        let blocked = second.try_wait().unwrap().is_none();
        if blocked {
            second.kill().unwrap();
        }
        let mut reopened = second.wait_with_output().unwrap();
        reopened.stdout = std::fs::read(metadata_stdout).unwrap();
        reopened.stderr = std::fs::read(metadata_stderr).unwrap();
        let active = run(home.path(), &["session", "show", id, "--json"]);
        // Release the owned provider before asserting, including on the failure path.
        first.stdin.take().unwrap().write_all(b"done\n").unwrap();
        let first = first.wait_with_output().unwrap();
        assert!(first.status.success(), "{:?}", first);
        assert!(
            !blocked,
            "Session metadata open waited for the provider (resume={resume}) to exit: {reopened:?}"
        );
        assert!(reopened.status.success(), "{:?}", reopened);
        let reopened: serde_json::Value = serde_json::from_slice(&reopened.stdout).unwrap();
        assert!(reopened.get("run_id").is_none());
        let selected: String = rusqlite::Connection::open(home.path().join("loopflow.db")).unwrap()
            .query_row("SELECT receipt_key FROM session_inputs WHERE seq=(SELECT current_capture FROM agent_sessions WHERE id=?1)", [id], |row| row.get(0)).unwrap();
        assert_eq!(std::fs::read_to_string(evidence).unwrap(), selected);
        let caller: loopflow_execution::process::AgentCaller =
            serde_json::from_slice(&std::fs::read(home.path().join("resumed.caller")).unwrap())
                .unwrap();
        assert_eq!(caller.session_id, id);
        let recorded: (Option<loopflow_model::id::AgentProcessId>, String) = rusqlite::Connection::open(home.path().join("loopflow.db"))
            .unwrap()
            .query_row(
                "SELECT p.id,p.parent_lf_process_id FROM agent_sessions s JOIN processes p ON p.id=s.agent_process_id WHERE s.id=?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(
            (
                caller.agent_process_id,
                caller.origin_lf_process_id.to_string()
            ),
            recorded
        );

        assert_eq!(reopened["state"], "active");
        let state = |output: std::process::Output| {
            assert!(output.status.success(), "{output:?}");
            let rows: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
            rows["session"]["state"].clone()
        };
        assert_eq!(state(active), "active");
        let ended = run(home.path(), &["session", "show", id, "--json"]);
        assert_ne!(state(ended), "active");
        if !resume {
            let manifest: serde_json::Value =
                serde_json::from_slice(&std::fs::read(dir.join("manifest.json")).unwrap()).unwrap();
            assert_eq!(manifest["artifact_key"], run_id);
            assert!(manifest["context"].is_object());
            assert!(!dir.join("prepared").exists());
            let database = rusqlite::Connection::open(home.path().join("loopflow.db")).unwrap();
            let completed_at: Option<i64> = database
                .query_row(
                    "SELECT completed_at FROM agent_sessions WHERE id = ?1",
                    [id],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(completed_at.is_some(), "the exited orphan is retired");
        }
    }
}

#[cfg(unix)]
#[test]
fn a_headless_steer_preserves_a_held_owners_capture_on_both_harnesses() {
    use std::os::unix::fs::PermissionsExt;

    for harness in ["claude", "codex"] {
        let home = tempfile::tempdir().unwrap();
        let cwd = home.path().join("work");
        let bin = home.path().join("bin");
        std::fs::create_dir(&cwd).unwrap();
        std::fs::create_dir(&bin).unwrap();
        let provider = bin.join(harness);
        std::fs::write(
            &provider,
            "#!/bin/sh\nif [ \"$1\" = --version ]; then echo fixture; exit 0; fi\necho unexpected-provider-launch >&2\nexit 97\n",
        ).unwrap();
        std::fs::set_permissions(&provider, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (id, input, dir) =
            prepare_conversation(home.path(), &cwd, harness, "Preserve this draft");
        let manifest = std::fs::read(dir.join("manifest.json")).unwrap();
        let store =
            loopflow_execution::store::open_sqlite(&home.path().join("loopflow.db")).unwrap();
        let process = loopflow_model::id::LfProcessId::new();
        rusqlite::Connection::open(home.path().join("loopflow.db"))
            .unwrap()
            .execute(
                "INSERT INTO processes(id,trace_id,started_at) VALUES(?1,'fixture',1)",
                [process.as_str()],
            )
            .unwrap();
        let attachment = attachment::claim_session_attachment(&store, &id, None, &process).unwrap();
        let before = store.session(&id).unwrap().unwrap();
        let history = store.session_history(&id, 0, 0).unwrap();
        let mut paths = vec![bin];
        paths.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        let output = command(
            home.path(),
            &["--batch", "steer", &id, "another instruction"],
        )
        .current_dir(&cwd)
        .env("PATH", std::env::join_paths(paths).unwrap())
        .env("HOME", home.path())
        .output()
        .unwrap();
        assert!(!output.status.success());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            error.contains("already has an attached LfProcess"),
            "{harness}: {error}"
        );
        assert!(!error.contains("unexpected-provider-launch"), "{error}");
        assert_eq!(store.session(&id).unwrap().unwrap(), before);
        assert_eq!(store.session_attachment(&id).unwrap(), Some(attachment));
        assert_eq!(store.session_history(&id, 0, 0).unwrap(), history);
        assert_eq!(std::fs::read(dir.join("manifest.json")).unwrap(), manifest);
        assert!(dir.join("prepared").exists());
        assert_eq!(
            store.session(&id).unwrap().unwrap().artifact_key.as_ref(),
            Some(&input)
        );
    }
}

#[cfg(unix)]
fn saved_claude_thread(home: &std::path::Path, id: &str, input: &str) {
    support::record_native(home, id, input, "fixture-native");
    let dir = home.join(".claude/projects/fixture");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("fixture-native.jsonl"), "").unwrap();
}

/// A stand-in `claude` in `bin` that answers one resumed turn and writes its
/// cwd, arguments, caller, hook context and input beside `LF_TEST_RESUME_PROOF`.
#[cfg(unix)]
fn claude_resume_probe(bin: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;

    std::fs::create_dir(bin).unwrap();
    let provider = bin.join("claude");
    std::fs::write(
        &provider,
        r#"#!/bin/sh
set -eu
if [ "${1:-}" = --version ]; then exit 0; fi
pwd -P > "$LF_TEST_RESUME_PROOF.cwd"
printf '%s\n' "$@" > "$LF_TEST_RESUME_PROOF.args"
printf '%s\n' "$LF_AGENT_CALLER" > "$LF_TEST_RESUME_PROOF.caller"
python3 - "$@" <<'PYTHON'
import json, os, pathlib, subprocess, sys
args = sys.argv[1:]
settings = json.loads(pathlib.Path(args[args.index("--settings") + 1]).read_text())
hook = settings["hooks"]["SessionStart"][0]["hooks"][0]["command"]
event = {"session_id": args[args.index("--resume") + 1], "hook_event_name": "SessionStart", "source": "resume"}
block = json.loads(subprocess.check_output(hook, shell=True, input=json.dumps(event).encode()))["hookSpecificOutput"]["additionalContext"]
pathlib.Path(os.environ["LF_TEST_RESUME_PROOF"] + ".context").write_text(block)
PYTHON
python3 -c '
import json, os, pathlib, sys
message = json.loads(sys.stdin.readline())
pathlib.Path(os.environ["LF_TEST_RESUME_PROOF"] + ".input").write_text(message["message"]["content"][0]["text"])
message["session_id"] = "fixture-native"
print(json.dumps(message), flush=True)
print(json.dumps({"type":"system","subtype":"init","session_id":"fixture-native"}), flush=True)
print(json.dumps({"type":"result","uuid":"continued","session_id":"fixture-native","subtype":"success","result":"continued"}), flush=True)
for line in sys.stdin:
    pass
'
"#,
    )
    .unwrap();
    std::fs::set_permissions(&provider, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// What `lf` prints when run in `repo`, by the conversation `caller` when one is named.
fn lf_in(
    home: &std::path::Path,
    repo: &std::path::Path,
    args: &[&str],
    caller: Option<&str>,
) -> String {
    let mut command = command(home, args);
    command.current_dir(repo).env("HOME", home);
    if let Some(caller) = caller {
        command.env("LF_AGENT_CALLER", caller);
    }
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn json(text: String) -> serde_json::Value {
    serde_json::from_str(&text).unwrap()
}

#[test]
fn explicit_parent_shows_under_parent_and_update_reparents_without_cycles() {
    let home = tempfile::tempdir().unwrap();
    let repo = loopflow_test_support::TestRepo::new();
    let lf = |args: &[&str], caller: Option<&str>| lf_in(home.path(), repo.path(), args, caller);
    let parent = json(lf(
        &["task", "create", "--title", "Retry requests", "--json"],
        None,
    ));
    let parent_id = parent["task"]["id"].as_str().unwrap().to_owned();
    let parent_name = parent["task"]["identifier"].as_str().unwrap().to_owned();
    assert!(parent["task"]["parent_id"]
        .as_str()
        .unwrap()
        .starts_with("repo_"));

    // Even inside the parent Task's conversation, plain `lf task create` stays top-level.
    let (session, _, _) = prepare_conversation(home.path(), repo.path(), "claude", "Parent");
    let database = rusqlite::Connection::open(home.path().join("loopflow.db")).unwrap();
    let launcher = loopflow_model::id::LfProcessId::new();
    database
        .execute(
            "INSERT INTO processes(id,trace_id,started_at) VALUES(?1,'fixture',1)",
            [&launcher],
        )
        .unwrap();
    database
        .execute(
            "UPDATE agent_sessions SET task_id=?2 WHERE id=?1",
            [&session, &parent_id],
        )
        .unwrap();
    let store = loopflow_execution::store::open_sqlite(&home.path().join("loopflow.db")).unwrap();
    let attachment =
        attachment::claim_session_attachment(&store, &session, None, &launcher).unwrap();
    let caller = serde_json::to_string(&attachment.caller(session.clone().into(), None)).unwrap();

    let apart = json(lf(
        &["task", "create", "--title", "Unrelated", "--json"],
        Some(&caller),
    ));
    assert_eq!(apart["task"]["parent_id"], parent["task"]["parent_id"]);
    assert_eq!(apart["parent"]["id"], apart["task"]["parent_id"]);
    let apart_name = apart["task"]["identifier"].as_str().unwrap().to_owned();

    // Explicit `--parent` links the new Task under the parent.
    let child = json(lf(
        &[
            "task",
            "create",
            "--title",
            "Retry budget per host",
            "--parent",
            &parent_name,
            "--json",
        ],
        Some(&caller),
    ));
    assert_eq!(child["task"]["parent_id"], parent_id);
    // The receipt names the parent Task as a list would show it.
    assert_eq!(child["parent"]["identifier"], parent_name);
    assert_eq!(child["parent"]["status"], "unstarted");
    assert_eq!(parent["parent"]["id"], parent["task"]["parent_id"]);
    let child_name = child["task"]["identifier"].as_str().unwrap().to_owned();

    // Without `--json` the receipt says where the child went.
    let receipt = lf(
        &[
            "task",
            "create",
            "--title",
            "Log each retry",
            "--parent",
            &parent_name,
        ],
        Some(&caller),
    );
    assert!(
        receipt.ends_with(&format!("\n  parent: {parent_name}\n")),
        "{receipt}"
    );

    // `lf task update --parent` adopts an existing Task, refuses cycles, and clears with `none`.
    lf(
        &["task", "update", &apart_name, "--parent", &parent_name],
        None,
    );
    let adopted = json(lf(&["task", "status", &apart_name, "--json"], None));
    assert_eq!(adopted["parent"]["identifier"], parent_name);

    let mut cycle = command(
        home.path(),
        &["task", "update", &parent_name, "--parent", &apart_name],
    );
    cycle.current_dir(repo.path()).env("HOME", home.path());
    let cycle = cycle.output().unwrap();
    assert!(!cycle.status.success());
    let stderr = String::from_utf8_lossy(&cycle.stderr);
    assert!(
        stderr.contains("invalid data: Work cannot be its own ancestor"),
        "{stderr}"
    );

    lf(&["task", "update", &apart_name, "--parent", "none"], None);
    let cleared = json(lf(&["task", "status", &apart_name, "--json"], None));
    assert_eq!(cleared["parent"]["id"], cleared["task"]["parent_id"]);

    // The released Desktop pane and legacy status carry the same family keys.
    let shown = json(lf(&["task", "pane", &parent_name, "--json"], None));
    assert_eq!(shown["parent"]["id"], shown["row"]["task"]["parent_id"]);
    assert_eq!(shown["children"][0]["identifier"], child_name);
    let shown = json(lf(&["task", "pane", &child_name, "--json"], None));
    assert_eq!(shown["parent"]["identifier"], parent_name);
    assert_eq!(shown["children"], serde_json::json!([]));

    let status = json(lf(&["task", "status", &parent_name, "--json"], None));
    assert_eq!(status["parent"]["id"], status["task"]["parent_id"]);
    let children = status["children"].as_array().unwrap();
    assert_eq!(children.len(), 2, "{children:?}");
    assert_eq!(children[0]["identifier"], child_name);
    assert_eq!(children[0]["lifecycle"], "unstarted");
    let status = json(lf(&["task", "status", &child_name, "--json"], None));
    // The same row the creation receipt carried, wherever a parent is read.
    assert_eq!(status["parent"]["identifier"], parent_name);
    assert_eq!(status["parent"]["id"], parent_id);
    assert_eq!(status["task"]["parent_id"], parent_id);
    assert_eq!(status["children"], serde_json::json!([]));

    let shown = lf(&["work", "ls", "--work", &parent_name], None);
    // The first line names the repository; the selected subtree follows.
    let mut lines = shown.lines().skip(1);
    assert!(
        lines
            .next()
            .is_some_and(|line| line.starts_with(&parent_name)),
        "{shown}"
    );
    assert!(
        lines.any(|line| line.starts_with(&format!("  {child_name}"))
            && line.ends_with("Retry budget per host")),
        "{shown}"
    );
}

#[test]
fn a_merged_parent_stays_open_until_it_is_completed_with_its_children() {
    let home = tempfile::tempdir().unwrap();
    let repo = loopflow_test_support::TestRepo::new();
    support::set_fixture_github_origin(&repo);
    let _env = support::EnvGuard::new(&[("gh", support::OPEN_GITHUB_PRS)]);
    let lf = |args: &[&str]| lf_in(home.path(), repo.path(), args, None);
    let refused = |args: &[&str]| {
        let output = command(home.path(), args)
            .current_dir(repo.path())
            .env("HOME", home.path())
            .output()
            .unwrap();
        assert!(!output.status.success(), "{args:?} succeeded");
        String::from_utf8(output.stderr).unwrap()
    };
    let file = |title: &str, parent: Option<&str>| {
        let mut args = vec!["task", "create", "--title", title, "--json"];
        args.extend(parent.into_iter().flat_map(|parent| ["--parent", parent]));
        let task = json(lf(&args))["task"].clone();
        (
            task["id"].as_str().unwrap().to_owned(),
            task["identifier"].as_str().unwrap().to_owned(),
        )
    };
    let (parent_id, parent) = file("Retry requests", None);
    let (landed_id, landed) = file("Retry budget per host", Some(&parent));
    let (reviewing_id, reviewing) = file("Log each retry", Some(&parent));
    let (_, unstarted) = file("Document the budget", Some(&parent));
    let (_, unstarted_child) = file("Translate the budget docs", Some(&unstarted));
    // The landed child has follow-ups of its own.
    let (_, grandchild) = file("Tune the budget", Some(&landed));
    let (kept_id, kept) = file("Budget dashboards", Some(&landed));

    let path = home.path().join("loopflow.db");
    let database = rusqlite::Connection::open(&path).unwrap();
    let store = loopflow_execution::store::open_sqlite(&path).unwrap();
    let publish = |task: &str, number: u32, merged: bool| {
        let branch = format!("pr-{number}");
        database
            .execute(
                "INSERT INTO workspaces(work_id,path,branch,base_commit,slug,repo_id)
                 SELECT id,?2,?3,'base',?3,repository_id FROM tasks WHERE id=?1",
                rusqlite::params![task, home.path().join(&branch).to_str(), branch],
            )
            .unwrap();
        let at = time::OffsetDateTime::UNIX_EPOCH;
        store
            .insert_task_pr(&TaskPr {
                id: TaskPrId::new(),
                task_id: WorkId::parse(task).unwrap(),
                sequence: 1,
                slug: branch.clone(),
                branch,
                base_commit: "base".into(),
                parent_pr_id: None,
                publication: Some(PrPublication {
                    requested_at: at,
                    presentation: None,
                    github: Some(GithubPr {
                        number,
                        url: format!("https://example.test/pr/{number}"),
                        head_sha: None,
                    }),
                    merge: None,
                }),
                merge_commit: merged.then(|| "abc123".into()),
                abandoned_at: None,
                created_at: at,
                updated_at: at,
                ci_observation: None,
                github_observation: None,
                linear_attachment_id: None,
                linear_comment_id: None,
                linear_link_error: None,
            })
            .unwrap();
    };
    publish(&parent_id, 1979, true);
    publish(&landed_id, 1980, true);
    publish(&reviewing_id, 1981, false);
    publish(&kept_id, 1982, false);

    // Merged with children open: it says so, and nothing asks to complete it.
    let status = json(lf(&["task", "status", &parent, "--json"]));
    assert_eq!(status["pr"]["phase"], "merged");
    assert_eq!(status["reason"], "Merged · 3 children open");
    assert!(status["next"].is_null(), "{}", status["task"]);
    assert_ne!(status["lifecycle"], "done");
    assert_eq!(status["children"][0]["parent_id"], parent_id);
    let listed = lf(&["task", "list"]);
    let line = |listed: &str, start: String| listed.lines().any(|line| line.starts_with(&start));
    assert!(line(&listed, format!("  {reviewing} ·")), "{listed}");

    // Bare completion refuses, writes nothing, and shows the whole open tree.
    let refusal = refused(&["task", "complete", &parent]);
    assert!(
        refusal.contains(&format!(
            "{parent} has 3 open children; say what happens to them:"
        )),
        "{refusal}"
    );
    // Each row is the indented identifier, title and standing, in aligned columns.
    let row = |indent: &str, id: &str, title: &str, standing: &str| {
        let line = refusal
            .lines()
            .find(|line| line.starts_with(&format!("{indent}{id} ")))
            .unwrap_or_else(|| panic!("no row for {id}: {refusal}"));
        let fields: Vec<&str> = line
            .split("  ")
            .map(str::trim)
            .filter(|f| !f.is_empty())
            .collect();
        assert_eq!(fields, [id, title, standing], "{refusal}");
        line.len() - standing.len()
    };
    let column = row("  ", &landed, "Retry budget per host", "#1980 merged");
    assert_eq!(
        row("    ", &grandchild, "Tune the budget", "unstarted"),
        column
    );
    assert_eq!(
        row("    ", &kept, "Budget dashboards", "#1982 open"),
        column
    );
    assert_eq!(
        row("  ", &unstarted, "Document the budget", "unstarted"),
        column
    );
    assert!(
        refusal.contains(&format!(
            "lf work complete {parent} --children rehome    # direct children move to the repository root"
        )),
        "{refusal}"
    );
    assert!(
        refusal.contains(&format!("lf work complete {parent} --children abandon")),
        "{refusal}"
    );
    let status = json(lf(&["task", "status", &parent, "--json"]));
    assert_ne!(status["lifecycle"], "done");
    let written: (Option<i64>, i64) = database
        .query_row(
            "SELECT (SELECT completion_request FROM work_local WHERE work_id=?1),
                    (SELECT COUNT(*) FROM task_events WHERE task_id=?1
                         AND json_extract(kind_json,'$.kind') LIKE '%complet%')",
            [&parent_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(written, (None, 0));

    // A child that becomes done settles its own children by the same rule.
    let completed = json(lf(&[
        "task",
        "complete",
        &parent,
        "--children",
        "abandon",
        "--json",
    ]));
    assert_eq!(completed["identifier"], parent);
    let outcomes = |children: &serde_json::Value| {
        children
            .as_array()
            .unwrap()
            .iter()
            .map(|child| {
                (
                    child["task"]["identifier"].as_str().unwrap().to_owned(),
                    child["outcome"].as_str().unwrap().to_owned(),
                    child["task"]["lifecycle"].as_str().unwrap().to_owned(),
                )
            })
            .collect::<Vec<_>>()
    };
    let children = outcomes(&completed["children"]);
    assert_eq!(children[0], (landed.clone(), "done".into(), "done".into()));
    let abandoned: Vec<_> = children[1..]
        .iter()
        .map(|(id, outcome, state)| {
            assert_eq!(outcome, "abandoned");
            assert_eq!(state, "abandoned");
            id.as_str()
        })
        .collect();
    assert!(abandoned.contains(&unstarted.as_str()), "{children:?}");
    assert!(abandoned.contains(&reviewing.as_str()), "{children:?}");

    let grandchildren = outcomes(&completed["children"][0]["children"]);
    assert_eq!(grandchildren.len(), 2, "{grandchildren:?}");
    for (_, outcome, state) in &grandchildren {
        assert_eq!(outcome, "abandoned");
        assert_eq!(state, "abandoned");
    }
    let grandchild_ids: Vec<_> = grandchildren.iter().map(|(id, _, _)| id.as_str()).collect();
    assert!(grandchild_ids.contains(&grandchild.as_str()));
    assert!(grandchild_ids.contains(&kept.as_str()));

    // An abandoned child also settles its own open descendants.
    let unstarted_row = completed["children"]
        .as_array()
        .unwrap()
        .iter()
        .find(|child| child["task"]["identifier"] == unstarted)
        .unwrap();
    assert_eq!(
        outcomes(&unstarted_row["children"]),
        [(
            unstarted_child.clone(),
            "abandoned".into(),
            "abandoned".into()
        )]
    );
    let state = |task: &str| json(lf(&["task", "status", task, "--json"]))["lifecycle"].clone();
    assert_eq!(state(&parent), "done");
    assert_eq!(state(&landed), "done");
    assert_eq!(state(&unstarted), "abandoned");
    assert_eq!(state(&reviewing), "abandoned");
    assert_eq!(state(&grandchild), "abandoned");
    assert_eq!(state(&kept), "abandoned");
    assert_eq!(state(&unstarted_child), "abandoned");

    // The unclaimed parent and child return to unstarted planning on reopen.
    let reopened = json(lf(&["task", "reopen", &parent, "--json"]));
    assert_eq!(reopened["state"], "unstarted");
    assert_eq!(
        json(lf(&["task", "status", &parent, "--json"]))["pr"]["phase"],
        "merged"
    );
    let reopened = json(lf(&["task", "reopen", &reviewing, "--json"]));
    assert_eq!(reopened["state"], "unstarted");
    assert_ne!(state(&reviewing), "abandoned");

    // A Task with no PR whose Graph reached `end` stands the same way.
    let (planned_id, planned) = file("Plan the cache", None);
    let (_, follow_up) = file("Cache responses per host", Some(&planned));
    database
        .execute(
            "INSERT INTO runs(task_id,graph,step,updated_at) VALUES(?1,?2,'end',1)",
            rusqlite::params![
                planned_id,
                serde_json::json!({"name": "code", "steps": []}).to_string()
            ],
        )
        .unwrap();
    lf(&["task", "claim", &planned]);
    let status = json(lf(&["task", "status", &planned, "--json"]));
    assert_eq!(status["reason"], "Finished · 1 child open");
    assert!(status["next"].is_null(), "{}", status["task"]);
    lf(&["task", "abandon", &follow_up]);
    let status = json(lf(&["task", "status", &planned, "--json"]));
    assert_eq!(status["reason"], "Finished; complete the Task");
    assert_eq!(status["next"], format!("lf work complete {planned}"));
    lf(&["task", "complete", &planned]);
    assert_eq!(state(&planned), "done");

    // In text, each child's own children are indented under it.
    let (second_id, second) = file("Cache responses", None);
    let (merged_id, merged) = file("Cache per host", Some(&second));
    let (_, idle) = file("Document the cache", Some(&merged));
    publish(&second_id, 1990, true);
    publish(&merged_id, 1991, true);
    assert_eq!(
        lf(&["task", "complete", &second, "--children", "abandon"]),
        format!(
            "{second} done\n  {merged} done: #1991 merged\n    {idle} abandoned: no merged PR\n"
        )
    );

    // Rehoming moves direct open children up to the nearest open ancestor,
    // skipping a closed one; their own children come along.
    let (top_id, top) = file("Rate limits", None);
    let (closed_id, closed) = file("Rate limit design", Some(&top));
    let (_, middle) = file("Per-host limits", Some(&closed));
    let (moved_id, moved) = file("Limit config", Some(&middle));
    let (_, finished) = file("Previous limit", Some(&middle));
    lf(&["task", "complete", &finished]);
    let (_, under_moved) = file("Limit config docs", Some(&moved));
    database
        .execute(
            "UPDATE tasks SET planning_state='completed' WHERE id=?1",
            [&closed_id],
        )
        .unwrap();
    database
        .execute(
            "UPDATE tasks SET external_issue_id=?2 WHERE id=?1",
            rusqlite::params![moved_id, uuid::Uuid::new_v4().to_string()],
        )
        .unwrap();
    assert_eq!(
        lf(&["task", "complete", &middle, "--children", "rehome"]),
        format!("{middle} done\n  {moved} moved up to {top}\n")
    );
    let status = json(lf(&["task", "status", &moved, "--json"]));
    assert_eq!(status["parent"]["identifier"], top);
    assert_eq!(status["children"][0]["identifier"], under_moved);
    assert_eq!(state(&moved), "unstarted");

    assert_eq!(
        json(lf(&["task", "status", &finished, "--json"]))["parent"]["identifier"],
        middle
    );
    let queued_parent: String = database
        .query_row(
            "SELECT json_extract(value_json,'$.value') FROM tracker_actions
         WHERE task_id=?1 AND subject='task_parent' AND phase='queued'",
            [&moved_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(queued_parent, top_id);

    // An unmerged PR blocks completion before any prompt about children.
    // Supplying a choice still refuses and leaves no pending request.
    let (unmerged_id, unmerged) = file("Limit headers", None);
    let (_, waiting) = file("Limit header docs", Some(&unmerged));
    publish(&unmerged_id, 1995, false);
    for children in [
        &[][..],
        &["--children", "rehome"],
        &["--children", "abandon"],
    ] {
        let mut args = vec!["task", "complete", unmerged.as_str()];
        args.extend_from_slice(children);
        let refusal = refused(&args);
        assert!(
            refusal.contains("cannot complete: its pull request has not merged"),
            "{refusal}"
        );
        assert!(!refusal.contains("--children"), "{refusal}");
    }
    let request: Option<i64> = database
        .query_row(
            "SELECT (SELECT completion_request FROM work_local WHERE work_id=?1)",
            [&unmerged_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(request, None);
    assert_eq!(state(&waiting), "unstarted");

    // A deleted Task breaks the visible chain even with an open ancestor above it.
    let (deleted_id, deleted) = file("Obsolete design", Some(&top));
    let (_, lone) = file("Burst limits", Some(&deleted));
    let (_, freed) = file("Burst config", Some(&lone));
    database
        .execute(
            "UPDATE tasks SET planning_deleted_at=1 WHERE id=?1",
            [&deleted_id],
        )
        .unwrap();
    assert!(refused(&["task", "complete", &lone])
        .contains("direct children move to the repository root"));
    let completed = json(lf(&[
        "task",
        "complete",
        &lone,
        "--children",
        "rehome",
        "--json",
    ]));
    assert_eq!(completed["children"][0]["outcome"], "rehomed");
    let freed = json(lf(&["task", "status", &freed, "--json"]));
    assert_eq!(
        completed["children"][0]["task"]["parent_id"],
        freed["task"]["parent_id"],
    );
    assert_eq!(
        freed["parent"]["parent_id"],
        WorkId::personal_root().as_str()
    );
    assert_eq!(freed["parent"]["id"], freed["task"]["parent_id"]);
}

#[cfg(unix)]
#[test]
fn a_closed_tasks_conversation_resumes_in_the_main_checkout() {
    let home = tempfile::tempdir().unwrap();
    let repo = loopflow_test_support::TestRepo::new();
    let bin = home.path().join("bin");
    claude_resume_probe(&bin);
    // The Task is done and its checkout was retired with the conversation's directory.
    let retired = home.path().join("retired-checkout");
    let (id, input, _) = prepare_conversation(home.path(), &retired, "claude", "Original input");
    saved_claude_thread(home.path(), &id, &input);
    let store = loopflow_execution::store::open_sqlite(&home.path().join("loopflow.db")).unwrap();
    let repository = loopflow_execution::repository::location::ensure_repository(
        &store,
        repo.path().to_str().unwrap(),
    )
    .unwrap();
    let database = rusqlite::Connection::open(home.path().join("loopflow.db")).unwrap();
    database
        .execute(
            "INSERT INTO tasks(id,repository_id,issue_identifier,issue_title,issue_description,created_at,updated_at,planning_state,planning_completed_at)
             VALUES('task_00000000000000000000000000000001',?1,'INF-1','Closed work','',1,1,'completed','2026-11-03T00:00:00Z')",
            [repository.as_str()],
        )
        .unwrap();
    database
        .execute_batch(&format!(
            "UPDATE agent_sessions SET task_id='task_00000000000000000000000000000001' WHERE id='{id}';
             INSERT INTO task_primary_sessions(task_id,session_id) VALUES('task_00000000000000000000000000000001','{id}');"
        ))
        .unwrap();
    let path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    )))
    .unwrap();
    let output = command(home.path(), &["-b", "steer", &id, "Where are you?"])
        .current_dir(home.path())
        .env("PATH", path)
        .env("HOME", home.path())
        .env("LF_TEST_RESUME_PROOF", home.path().join("proof"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let main = repo.path().canonicalize().unwrap();
    assert_eq!(
        std::fs::read_to_string(home.path().join("proof.cwd"))
            .unwrap()
            .trim(),
        main.to_str().unwrap()
    );
    let args = std::fs::read_to_string(home.path().join("proof.args")).unwrap();
    assert!(args.contains("--resume\nfixture-native\n"), "{args}");
    let after = store.session(&id).unwrap().unwrap();
    assert_eq!(after.cwd.canonicalize().unwrap(), main);
    assert_eq!(
        after.task_id.as_ref().map(ToString::to_string).as_deref(),
        Some("task_00000000000000000000000000000001")
    );
}

#[cfg(unix)]
#[test]
fn a_headless_steer_reads_the_saved_workspace_and_names_its_caller() {
    let home = tempfile::tempdir().unwrap();
    let saved = home.path().join("saved");
    let caller = home.path().join("caller");
    let bin = home.path().join("bin");
    for (path, marker) in [(&saved, "SAVED_CONTEXT"), (&caller, "CALLER_CONTEXT")] {
        std::fs::create_dir_all(path.join(".lf/scratch")).unwrap();
        std::fs::write(path.join(".lf/scratch/context.md"), marker).unwrap();
    }
    claude_resume_probe(&bin);
    let (id, input, dir) = prepare_conversation(home.path(), &saved, "claude", "Original input");
    saved_claude_thread(home.path(), &id, &input);
    let database = rusqlite::Connection::open(home.path().join("loopflow.db")).unwrap();
    database
        .execute(
            "UPDATE agent_sessions SET skill='missing-original-skill' WHERE id=?1",
            [&id],
        )
        .unwrap();
    let original = std::fs::read(dir.join("manifest.json")).unwrap();
    let store = loopflow_execution::store::open_sqlite(&home.path().join("loopflow.db")).unwrap();
    let wave = loopflow_execution::work::wave::Wave::new(
        loopflow_model::id::WaveId::new(),
        "caller-wave".into(),
        caller.to_str().unwrap().into(),
    );
    loopflow_execution::work::wave::bootstrap::upsert_wave(&store, &wave).unwrap();
    std::fs::create_dir_all(saved.join(".lf/wave/caller-wave")).unwrap();
    std::fs::write(
        saved.join(".lf/wave/caller-wave/GOAL.md"),
        "CALLER_WAVE_CONTEXT",
    )
    .unwrap();
    let before = store.session(&id).unwrap().unwrap();
    let history = store.session_history(&id, 0, 0).unwrap();
    let path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    )))
    .unwrap();
    // A steer saved while the Session was stopped is read in the next turn.
    let earlier = command(home.path(), &["steer", &id, "Earlier direction"])
        .current_dir(&caller)
        .env("HOME", home.path())
        .output()
        .unwrap();
    assert!(earlier.status.success(), "{earlier:?}");
    let output = command(home.path(), &["-b", "steer", &id, "Continue here"])
        .current_dir(&caller)
        .env("PATH", path)
        .env("HOME", home.path())
        .env("LF_TEST_RESUME_PROOF", home.path().join("proof"))
        // A calling agent's Wave must not supply a different conversation's context.
        .env("LF_WAVE_ID", wave.id().as_str())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let sent = std::fs::read_to_string(home.path().join("proof.context")).unwrap();
    assert!(sent.contains("SAVED_CONTEXT"), "{sent}");
    let sent_input = std::fs::read_to_string(home.path().join("proof.input")).unwrap();
    assert!(sent_input.contains("Continue here"), "{sent_input}");
    assert!(
        sent_input.contains("Earlier direction")
            && sent_input.find("Earlier direction") < sent_input.find("Continue here"),
        "{sent_input}"
    );
    assert_eq!(store.session_steers(&id, 0, 32).unwrap().pending, 0);
    assert!(!sent.contains("CALLER_CONTEXT"), "{sent}");
    assert!(!sent.contains("CALLER_WAVE_CONTEXT"), "{sent}");
    assert!(!sent.contains("missing-original-skill"), "{sent}");
    assert_eq!(
        std::fs::read_to_string(home.path().join("proof.cwd"))
            .unwrap()
            .trim(),
        saved.canonicalize().unwrap().to_str().unwrap()
    );
    let args = std::fs::read_to_string(home.path().join("proof.args")).unwrap();
    assert!(args.contains("--resume\nfixture-native\n"), "{args}");
    let after = store.session(&id).unwrap().unwrap();
    assert_eq!(after.cwd, before.cwd);
    assert_eq!(after.skill, before.skill);
    assert_eq!(after.task_id, before.task_id);
    assert_eq!(after.wave_id, before.wave_id);
    assert_ne!(after.artifact_key.as_ref(), Some(&input));
    assert_eq!(std::fs::read(dir.join("manifest.json")).unwrap(), original);
    assert!(store
        .session_history(&id, 0, 0)
        .unwrap()
        .starts_with(&history));
    let manifest: serde_json::Value = serde_json::from_slice(
        &std::fs::read(
            home.path()
                .join("runs")
                .join(&after.artifact_key.as_deref().unwrap()[..2])
                .join(after.artifact_key.as_ref().unwrap())
                .join("manifest.json"),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(
        manifest["cwd"],
        saved.canonicalize().unwrap().to_str().unwrap()
    );
    let agent_caller: loopflow_execution::process::AgentCaller =
        serde_json::from_slice(&std::fs::read(home.path().join("proof.caller")).unwrap()).unwrap();
    assert_eq!(agent_caller.session_id, id);
}

#[test]
fn available_lists_only_conversations_ready_for_input() {
    struct Child(std::process::Child);
    impl Drop for Child {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let provider = Child(
        Command::new("/bin/cat")
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let started = time::OffsetDateTime::now_utc().unix_timestamp();
    let home = tempfile::tempdir().unwrap();
    let cwd = home.path().join("work");
    std::fs::create_dir(&cwd).unwrap();
    let (working, _, _) = prepare_conversation(home.path(), &cwd, "codex", "Working");
    let (asked, _, _) = prepare_conversation(home.path(), &cwd, "codex", "Asked");
    let db = rusqlite::Connection::open(home.path().join("loopflow.db")).unwrap();
    let store = loopflow_execution::store::open_sqlite(&home.path().join("loopflow.db")).unwrap();
    let parent = loopflow_model::id::LfProcessId::new();
    db.execute(
        "INSERT INTO processes(id,trace_id,started_at) VALUES(?1,'fixture',1)",
        [&parent],
    )
    .unwrap();
    for (id, pending) in [(&working, 0), (&asked, 1)] {
        let attachment = attachment::claim_session_attachment(&store, id, None, &parent).unwrap();
        db.execute(
            "UPDATE processes SET pid=?2,os_started_at=?3 WHERE id=?1",
            rusqlite::params![attachment.agent_process_id, provider.0.id(), started],
        )
        .unwrap();
        db.execute(
            "INSERT INTO session_activity(session_id,attachment_token,agent_process_id,observed_at,open_tools,pending_input,yielded)
             SELECT s.id,p.attachment_token,p.id,unixepoch(),1,?2,0 FROM agent_sessions s JOIN processes p ON p.id=s.agent_process_id WHERE s.id=?1",
            rusqlite::params![id, pending],
        )
        .unwrap();
    }
    let list = |flag: &str| run(home.path(), &["session", "list", "--all", "--json", flag]);
    let available = list("--available");
    assert!(available.status.success(), "{available:?}");
    let available: Vec<serde_json::Value> = serde_json::from_slice(&available.stdout).unwrap();
    assert_eq!(available.len(), 1);
    assert_eq!(available[0]["id"], asked.as_str());
    assert_eq!(available[0]["availability"], "available");
    assert!(listed(home.path(), &working)["availability"].is_null());
    assert!(!list("--needs-me").status.success());
}

fn listed(home: &std::path::Path, id: &str) -> serde_json::Value {
    let output = run(home, &["session", "show", id, "--json"]);
    assert!(output.status.success(), "{output:?}");
    let card: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    card["session"].clone()
}

fn rename(home: &std::path::Path, args: &[&str]) -> serde_json::Value {
    let output = run(
        home,
        &[&["session", "rename"][..], args, &["--json"]].concat(),
    );
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn session_names_are_shared_and_human_names_win() {
    let home = tempfile::tempdir().unwrap();
    let (id, _run_id, dir) = prepare_conversation(
        home.path(),
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")),
        "codex",
        "Which release target?",
    );
    let id = id.as_str();
    let seeded = listed(home.path(), id);
    assert_eq!(seeded["title"], "Which release target?");
    assert_eq!(seeded["title_source"], "generated");

    let suggested = rename(home.path(), &[id, "Release", "target", "--suggest"]);
    assert_eq!(suggested["title"], "Release target");
    assert_eq!(suggested["title_source"], "generated");
    let named = rename(home.path(), &[id, "Launch notes"]);
    assert_eq!(named["title"], "Launch notes");
    assert_eq!(named["title_source"], "human");
    assert!(named.get("run_id").is_none());

    let later = run(
        home.path(),
        &["session", "rename", id, "Better guess", "--suggest"],
    );
    assert!(later.status.success(), "{later:?}");
    assert!(String::from_utf8_lossy(&later.stdout).contains("keeps its human-assigned name"));
    let blank = run(home.path(), &["session", "rename", id, "  "]);
    assert!(!blank.status.success());
    let missing = run(home.path(), &["session", "rename", "missing-session", "x"]);
    assert_eq!(
        String::from_utf8_lossy(&missing.stderr).trim(),
        "Error: Session missing-session was not found"
    );

    let readback = listed(home.path(), id);
    assert_eq!(readback["title"], "Launch notes");
    assert_eq!(readback["title_source"], "human");
    let reopened = run(
        home.path(),
        &["session", "resume", id, "--prepare", "--json"],
    );
    let reopened: serde_json::Value = serde_json::from_slice(&reopened.stdout).unwrap();
    assert_eq!(reopened["title"], "Launch notes");
    // Naming touches only the Session row, never capture or provider state.
    assert!(!dir.join("session-name.json").exists());
    assert!(!dir.join("provider-clients").exists());
    assert!(!dir.join("events.jsonl").exists());
    assert!(dir.join("prepared").exists());
}

#[cfg(unix)]
#[test]
fn terminal_titles_follow_session_rename_and_reconnect_without_provider_accounts() {
    use std::fs;
    use std::io::Read;
    use std::os::fd::FromRawFd;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    for (provider, host, bound) in [
        ("claude", "absent", true),
        ("codex", "absent", true),
        ("claude", "absent", false),
        ("claude", "missing", false),
        ("codex", "failure", false),
        ("claude", "timeout", false),
    ] {
        let home = tempfile::tempdir().unwrap();
        let _server =
            loopflow_test_support::MachineServer::start(env!("CARGO_BIN_EXE_lf"), home.path());
        let bin = home.path().join("bin");
        fs::create_dir(&bin).unwrap();
        let repo = loopflow_test_support::TestRepo::new();
        repo.create_file(
            "AGENTS.md",
            "# Loopflow operating guide\nFollow the repository instructions.",
        );
        let task = bound.then(|| {
            support::register_task_with_pr(
                home.path(),
                &repo.path().canonicalize().unwrap(),
                "main",
                &repo.head_sha(),
            )
        });
        let title = |name: &str| match &task {
            Some(task) => format!("{} {name}", task.task.identifier),
            None => name.to_string(),
        };
        let mut id = String::new();
        let native = uuid::Uuid::new_v4().to_string();
        let transcript = if provider == "codex" {
            home.path()
                .join("codex/sessions/2026/01/01")
                .join(format!("rollout-{native}.jsonl"))
        } else {
            home.path()
                .join("claude/projects/test")
                .join(format!("{native}.jsonl"))
        };
        fs::create_dir_all(transcript.parent().unwrap()).unwrap();
        fs::write(
            transcript,
            serde_json::json!({"cwd": repo.path()}).to_string(),
        )
        .unwrap();
        let isolated_command = |args: &[&str]| {
            let mut command = Command::new(env!("CARGO_BIN_EXE_lf"));
            command
                .env_clear()
                .args(args)
                .current_dir(repo.path())
                .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
                .env("LF_HOME", home.path())
                .env("LF_BIN", env!("CARGO_BIN_EXE_lf"))
                .env("RUST_LOG", "off")
                .env("HOME", home.path())
                .env("CLAUDE_CONFIG_DIR", home.path().join("claude"))
                .env("CODEX_HOME", home.path().join("codex"));
            command
        };
        let inspect = |args: &[&str]| {
            let output = isolated_command(args).output().unwrap();
            assert!(output.status.success(), "{provider}/{host}: {output:?}");
            serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
        };
        let write_script = |name: &str, script: &str| {
            let path = bin.join(name);
            fs::write(&path, script).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        };
        write_script(
            provider,
            r#"#!/bin/sh
if [ "$1" = --dangerously-bypass-hook-trust ] && [ "$2" = --model ]; then
    echo "error: a value is required for '--model <MODEL>' but none was supplied" >&2
    exit 2
fi
printf '%s\n' "$@" > "$LF_HOME/args"
printf '%s' "${CLAUDE_CODE_DISABLE_TERMINAL_TITLE-}" > "$LF_HOME/title-disabled"
touch "$LF_HOME/ready"
while [ ! -f "$LF_HOME/release" ]; do sleep 0.02; done
printf 'latest agent message: done\n'
"#,
        );
        if provider == "codex" {
            install_codex_fixture(home.path(), None);
        }
        write_script(
            "cmux",
            r#"#!/bin/sh
case "$TITLE_HOST" in timeout) exec /bin/sleep 10;; esac
exit 2
"#,
        );
        if host == "missing" {
            fs::remove_file(bin.join("cmux")).unwrap();
        }

        for name in ["Plan store migration", "Release notes"] {
            let first = id.is_empty();
            let expected = title(name);
            let mut master = -1;
            let mut slave = -1;
            // SAFETY: valid output pointers, null selects default PTY settings.
            let rc = unsafe {
                libc::openpty(
                    &mut master,
                    &mut slave,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            assert_eq!(rc, 0);
            // SAFETY: openpty returned two independently owned descriptors.
            let mut master = unsafe { fs::File::from_raw_fd(master) };
            // SAFETY: the fresh slave descriptor is owned only by this File.
            let slave = unsafe { fs::File::from_raw_fd(slave) };
            let mut launch = if first {
                isolated_command(&[
                    "-i",
                    "--agent",
                    provider,
                    ":",
                    "Plan store migration for archived tasks",
                ])
            } else {
                isolated_command(&["session", "resume", &id])
            };
            launch
                .env("TITLE_HOST", host)
                .stdin(Stdio::piped())
                .stdout(Stdio::from(slave.try_clone().unwrap()))
                .stderr(Stdio::from(slave));
            if host != "absent" {
                launch
                    .env("CMUX_WORKSPACE_ID", "fixture-workspace")
                    .env("CMUX_SURFACE_ID", "fixture-surface");
            }
            let _ = fs::remove_file(home.path().join("ready"));
            let _ = fs::remove_file(home.path().join("release"));
            let mut child = launch.spawn().unwrap();
            drop(launch);
            let output_reader = std::thread::spawn(move || {
                let mut output = Vec::new();
                // Linux reports EIO when the last PTY slave closes; retain bytes.
                let _ = master.read_to_end(&mut output);
                String::from_utf8_lossy(&output).into_owned()
            });
            let deadline = Instant::now() + Duration::from_secs(30);
            while !home.path().join("ready").exists()
                && Instant::now() < deadline
                && child.try_wait().unwrap().is_none()
            {
                std::thread::sleep(Duration::from_millis(20));
            }
            let started = home.path().join("ready").exists();
            if !started {
                let _ = child.kill();
                let _ = child.wait();
                panic!(
                    "{provider}/{host} failed to start: {}",
                    output_reader.join().unwrap()
                );
            }
            if first {
                let listed = inspect(&["session", "ls", "--all", "--json"]);
                assert_eq!(listed.as_array().unwrap().len(), 1, "{listed}");
                id = listed[0]["id"].as_str().unwrap().to_string();
                assert_eq!(listed[0]["title"], title(name));
                if let Some(task) = &task {
                    assert!(
                        listed[0]["task_ids"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|id| id == task.task.id.as_str()),
                        "{listed}"
                    );
                }
            }
            let args = fs::read_to_string(home.path().join("args")).unwrap();
            if provider == "claude" {
                assert!(args.contains(&format!("--name\n{expected}\n")), "{args}");
                assert_eq!(
                    fs::read_to_string(home.path().join("title-disabled")).unwrap(),
                    ""
                );
            } else {
                assert!(args.contains("tui.terminal_title=[]"), "{args}");
            }
            if first {
                let renamed = inspect(&["session", "rename", &id, "Release notes", "--json"]);
                assert_eq!(renamed["title"], "Release notes");
            } else {
                assert!(
                    args.lines().any(|arg| matches!(arg, "resume" | "--resume")),
                    "{args}"
                );
            }
            // Claude's stand-in skips its start hook. Codex already reported its thread.
            if first && provider == "claude" {
                let store =
                    loopflow_execution::store::open_sqlite(&home.path().join("loopflow.db"))
                        .unwrap();
                let input = store.session(&id).unwrap().unwrap().artifact_key.unwrap();
                record_native(home.path(), &id, &input, &native);
            }
            fs::write(home.path().join("release"), "done").unwrap();
            let result = child.wait_with_output().unwrap();
            let terminal = output_reader.join().unwrap();
            assert!(result.status.success(), "{provider}/{host}: {terminal}");
            assert!(
                terminal.contains(&format!("\x1b]0;{expected}\x07")),
                "{terminal:?}"
            );
            assert!(
                terminal.contains("latest agent message: done"),
                "{terminal}"
            );
            let card = inspect(&["session", "show", &id, "--json"]);
            assert_eq!(card["session"]["title"], "Release notes");
        }
    }
}

#[cfg(unix)]
#[test]
fn session_names_survive_capture_replacement() {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let home = tempfile::tempdir().unwrap();
    let (id, first_run, first_dir) = prepare_conversation(
        home.path(),
        home.path(),
        "opencode",
        "Which release target?",
    );
    let id = id.as_str();

    // Capture keys and history prefixes cannot select a conversation mutation.
    for selector in [first_run.as_str(), &first_run[..12]] {
        let rejected = run(
            home.path(),
            &["session", "rename", selector, "Wrong target"],
        );
        assert!(!rejected.status.success(), "{rejected:?}");
        assert!(String::from_utf8_lossy(&rejected.stderr).contains("was not found"));
    }
    assert_eq!(listed(home.path(), id)["title"], "Which release target?");
    let suggested = rename(home.path(), &[id, "Release target", "--suggest"]);
    assert_eq!(suggested["id"], id);
    assert_eq!(suggested["title"], "Release target");
    let named = rename(home.path(), &[id, "Launch notes"]);
    assert_eq!(named["title_source"], "human");

    // A consumed launch that never produced provider history is replaced by a
    // new capture on the next open. The human name belongs to the Session.
    std::fs::remove_file(first_dir.join("prepared")).unwrap();
    let bin = home.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let provider = bin.join("opencode");
    std::fs::write(
        &provider,
        include_str!("../../loopflow-execution/tests/support/opencode_cli.py")
            .replace("__WAIT__", "True"),
    )
    .unwrap();
    std::fs::set_permissions(&provider, std::fs::Permissions::from_mode(0o755)).unwrap();
    let evidence = home.path().join("resume-proof");
    let mut opened = command(home.path(), &["session", "resume", id])
        .env(
            "PATH",
            format!(
                "{}:{}",
                bin.display(),
                std::env::var("PATH").unwrap_or_default()
            ),
        )
        .env("LF_RESUME_PROOF", &evidence)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // An upper bound: a debug `lf` on a busy machine launches slowly.
    // The shell creates the file before writing the id, so wait for the id.
    let deadline = Instant::now() + Duration::from_secs(180);
    let written = || std::fs::read_to_string(&evidence).unwrap_or_default();
    while written().is_empty() && Instant::now() < deadline && opened.try_wait().unwrap().is_none()
    {
        std::thread::sleep(Duration::from_millis(20));
    }
    let started = evidence.exists();
    // Leave the provider waiting while the agent-facing rename runs inside it.
    let replacement = written();
    let inside = command(
        home.path(),
        &[
            "session",
            "rename",
            id,
            "Better guess",
            "--suggest",
            "--json",
        ],
    )
    .env("LF_CAPTURE_KEY", &replacement)
    .output()
    .unwrap();
    let _ = opened
        .stdin
        .take()
        .map(|mut stdin| stdin.write_all(b"done\n"));
    let opened = opened.wait_with_output().unwrap();
    assert!(started, "fixture provider did not start: {opened:?}");
    assert!(opened.status.success(), "{opened:?}");
    let prompt = std::fs::read_to_string(evidence.with_extension("args")).unwrap();
    assert!(prompt.contains("Which release target?"));
    assert!(!prompt.contains("The originating Loopflow Run is blocked"));
    assert_ne!(replacement, first_run);

    assert!(inside.status.success(), "{inside:?}");
    let inside: serde_json::Value = serde_json::from_slice(&inside.stdout).unwrap();
    assert_eq!(inside["id"], id);
    assert!(inside.get("run_id").is_none());
    assert_eq!(inside["title"], "Launch notes");
    assert_eq!(inside["title_source"], "human");

    let readback = listed(home.path(), id);
    assert!(readback.get("run_id").is_none());
    assert_eq!(readback["title"], "Launch notes");
    assert_eq!(readback["title_source"], "human");
    // A capture never appears as a second conversation.
    let count: i64 = rusqlite::Connection::open(home.path().join("loopflow.db"))
        .unwrap()
        .query_row("SELECT count(*) FROM agent_sessions", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 1);
    assert_eq!(readback["state"], "closed", "the exited orphan is retired");

    assert!(!home
        .path()
        .join("human-sessions")
        .join(format!("{id}.json"))
        .exists());
}

#[test]
fn session_inventory_pages_are_explicit_bounded_and_complete() {
    let home = tempfile::tempdir().unwrap();
    let output = run(
        home.path(),
        &["session", "ls", "--page", "--json", "--all", "--limit", "1"],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let page: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(page["entries"], serde_json::json!([]));
    assert!(page["next"].is_null());
    for args in [
        &["session", "list", "--page"][..],
        &["session", "list", "--page", "--json", "--limit", "0"],
        &["session", "list", "--page", "--json", "--offset", "1"],
        &["session", "list", "--json", "--after", "old"],
    ] {
        assert!(
            !run(home.path(), args).status.success(),
            "accepted {args:?}"
        );
    }
}

#[test]
fn session_subscription_headless_filter_excludes_completed_conversations() {
    use std::io::Write;
    use std::process::Stdio;

    let home = tempfile::tempdir().unwrap();
    let database = home.path().join("loopflow.db");
    let _store = tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(loopflow_execution::store::open_ephemeral_store(
            &loopflow_execution::store::StorageConfig::sqlite(database.clone()),
        ))
        .unwrap();
    let db = rusqlite::Connection::open(database).unwrap();
    for (id, interactive, completed) in [
        ("interactive", true, None),
        ("headless", false, None),
        ("closed", true, Some(2)),
        ("closed-headless", false, Some(2)),
    ] {
        db.execute("INSERT INTO agent_sessions(id,title,title_source,created_at,input_published,interactive,completed_at,cwd)
            VALUES(?1,?1,'human',1,0,?2,?3,?4)",
            rusqlite::params![id, interactive, completed, home.path().to_str().unwrap()]).unwrap();
    }
    for headless in [false, true] {
        let mut child = command(
            home.path(),
            &[
                "session",
                "list",
                "--all",
                "--no-raw",
                "--json",
                "--subscribe",
            ],
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
        let request = serde_json::json!({"id":1,"args":{"repo":null,"task":null,"search":null,"headless":headless}});
        writeln!(child.stdin.take().unwrap(), "{request}").unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{output:?}");
        let frame = String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .find(|frame| frame["answers"] == 1)
            .unwrap();
        assert!(frame["unavailable"].is_null(), "{frame}");
        let ids = frame["body"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["id"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            ids,
            if headless {
                vec!["headless", "interactive"]
            } else {
                vec!["interactive"]
            }
        );
    }
}

#[test]
fn resume_shorthand_help_and_empty_worktree() {
    let home = tempfile::tempdir().unwrap();
    for args in [&["resume", "--help"][..], &["session", "resume", "--help"]] {
        let output = run(home.path(), args);
        assert!(output.status.success(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains("[TARGET]"));
        assert!(String::from_utf8_lossy(&output.stdout).contains("--work"));
    }
    for args in [&["resume"][..], &["session", "resume"]] {
        let output = command(home.path(), args)
            .current_dir(home.path())
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("not a git work tree"),
            "{output:?}"
        );
    }
}

#[cfg(unix)]
#[test]
fn terminal_first_launch_and_failed_startup_reopen_the_same_conversation() {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    let (id, _, _) = prepare_conversation(home.path(), home.path(), "opencode", "Retained request");
    let bin = home.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let provider = bin.join("opencode");
    // Removing the fixture executable must never fall through to a real provider.
    let path = std::env::join_paths([bin, "/usr/bin".into(), "/bin".into()]).unwrap();
    let open = |args: &[&str]| {
        command(home.path(), args)
            .current_dir(home.path())
            .env("PATH", &path)
            .env("HOME", home.path())
            .output()
            .unwrap()
    };
    let write_provider = |body: &str| {
        std::fs::write(&provider, body).unwrap();
        std::fs::set_permissions(&provider, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    // OpenCode fails at startup. Retry must still reach the provider in the
    // same Session.
    write_provider("#!/bin/sh\nexit 3\n");
    let first = open(&["session", "resume", &id]);
    assert!(!first.status.success());
    write_provider(
        &include_str!("../../loopflow-execution/tests/support/opencode_cli.py")
            .replace("__WAIT__", "False"),
    );
    let retry = open(&["session", "resume", &id]);
    assert!(retry.status.success(), "{retry:?}");

    // Discovery finds an executable, but its absent interpreter prevents spawn.
    write_provider(&format!(
        "#!{}\n",
        home.path().join("missing-interpreter").display()
    ));
    let failed = open(&["session", "resume", &id]);
    assert!(!failed.status.success());
    write_provider(
        &include_str!("../../loopflow-execution/tests/support/opencode_cli.py")
            .replace("__WAIT__", "False"),
    );
    for _ in 0..2 {
        let result = open(&["session", "resume", &id]);
        assert!(result.status.success(), "{result:?}");
    }
    let store = loopflow_execution::store::open_sqlite(&home.path().join("loopflow.db")).unwrap();
    let session = store.session(&id).unwrap().unwrap();
    assert_eq!(session.id.as_str(), id);
    // Failed and exited starts are retained as their own AgentProcess records.
    let db = rusqlite::Connection::open(home.path().join("loopflow.db")).unwrap();
    for (state, minimum) in [("spawn_failed", 1), ("exited", 1)] {
        let recorded: i64 = db
            .query_row(
                "SELECT count(*) FROM processes
                 WHERE kind='agent' AND agent_session_id=?1 AND spawn_state=?2",
                [id.as_str(), state],
                |row| row.get(0),
            )
            .unwrap();
        assert!(recorded >= minimum, "{state}: {recorded}");
    }
    // Every start continues the one native conversation lf named.
    let native: Option<String> = db
        .query_row(
            "SELECT max(provider_thread) FROM session_inputs
             WHERE session_id=?1",
            [id.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    let count: i64 = db
        .query_row("SELECT count(*) FROM agent_sessions", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 1);
    assert!(native.is_some_and(|id| id.starts_with("ses_")));
}

#[cfg(unix)]
#[test]
fn provider_switch_without_transcript_seeds_from_the_original_request() {
    let home = tempfile::tempdir().unwrap();
    let (id, input, _) =
        prepare_conversation(home.path(), home.path(), "claude", "Keep this conversation");
    let native = uuid::Uuid::new_v4().to_string();
    record_native(home.path(), &id, &input, &native);
    let store = loopflow_execution::store::open_sqlite(&home.path().join("loopflow.db")).unwrap();
    let before = store.session(&id).unwrap().unwrap();
    let history = store.session_history(&id, 0, 1000).unwrap();
    let connect = |prepare: bool| {
        let mut args = vec!["session", "resume", &id, "--agent", "codex"];
        if prepare {
            args.extend(["--prepare", "--json"]);
        }
        command(home.path(), &args)
            .env("CLAUDE_CONFIG_DIR", home.path().join("claude"))
            .env("CODEX_HOME", home.path().join("codex"))
            .env(
                "PATH",
                format!("{}/bin:/usr/bin:/bin", home.path().display()),
            )
            .output()
            .unwrap()
    };
    let prepared = connect(true);
    assert!(!prepared.status.success());
    let error = String::from_utf8_lossy(&prepared.stderr);
    assert!(
        error.contains("transcript") && error.contains("was not found"),
        "{error}"
    );
    let retained = store.session(&id).unwrap().unwrap();
    assert_eq!(retained.artifact_key.as_ref(), Some(&input));
    assert_eq!(retained.provider, before.provider);
    assert_eq!(
        store.session_history(&id, 0, 1000).unwrap().len(),
        history.len()
    );
    install_codex_fixture(home.path(), None);
    let recovered = connect(false);
    assert!(
        recovered.status.success(),
        "{}",
        String::from_utf8_lossy(&recovered.stderr)
    );
    let continued = store.session(&id).unwrap().unwrap();
    assert_eq!(continued.id.as_str(), id);
    assert_eq!(continued.title, before.title);
    assert_eq!(continued.provider.as_deref(), Some("codex"));
    assert!(continued
        .request
        .unwrap()
        .contains("Keep this conversation"));
    assert!(store.session_history(&id, 0, 1000).unwrap().len() > history.len());
}

/// A Claude conversation with a saved native thread and transcript.
fn claude_conversation_with_transcript(home: &std::path::Path) -> (String, String) {
    let (id, input, _) = prepare_conversation(home, home, "claude", "Keep this conversation");
    let native = uuid::Uuid::new_v4().to_string();
    record_native(home, &id, &input, &native);
    let transcripts = home.join("claude/projects/fixture");
    std::fs::create_dir_all(&transcripts).unwrap();
    std::fs::write(
        transcripts.join(format!("{native}.jsonl")),
        r#"{"type":"user","userType":"external","message":{"content":"Keep the original request"}}"#,
    )
    .unwrap();
    (id, input)
}

fn prepared(home: &std::path::Path, args: &[&str]) -> serde_json::Value {
    let output = command(home, args)
        .env("CLAUDE_CONFIG_DIR", home.join("claude"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[cfg(unix)]
#[test]
fn session_new_restarts_the_same_conversation_on_a_seeded_thread() {
    let home = tempfile::tempdir().unwrap();
    let (id, input) = claude_conversation_with_transcript(home.path());
    let record = prepared(
        home.path(),
        &["session", "restart", &id, "--prepare", "--json"],
    );
    assert_eq!(record["id"], id.as_str());
    let argv = record["open_argv"].as_array().unwrap();
    assert_eq!(argv[argv.len() - 3..], ["session", "resume", id.as_str()]);
    let store = loopflow_execution::store::open_sqlite(&home.path().join("loopflow.db")).unwrap();
    let restarted = store.session(&id).unwrap().unwrap();
    assert_eq!(restarted.title, "Keep this conversation");
    assert_eq!(restarted.provider.as_deref(), Some("claude"));
    assert_ne!(restarted.artifact_key.as_ref(), Some(&input));
    assert!(restarted
        .request
        .unwrap()
        .contains("Keep the original request"));
    // The old input stays in the conversation with the thread it resumed.
    let thread: Option<String> = store
        .conn
        .lock()
        .unwrap()
        .query_row(
            "SELECT provider_thread FROM session_inputs
             WHERE session_id=?1 AND receipt_key=?2",
            [id.as_str(), input.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert!(thread.is_some());
}

#[cfg(unix)]
#[test]
fn resume_fork_continues_in_a_new_conversation_and_leaves_the_original() {
    let home = tempfile::tempdir().unwrap();
    let (id, input) = claude_conversation_with_transcript(home.path());
    let forked = prepared(
        home.path(),
        &["session", "resume", &id, "--fork", "--prepare", "--json"],
    );
    let fork = forked["id"].as_str().unwrap();
    assert_ne!(fork, id);
    let argv = forked["open_argv"].as_array().unwrap();
    assert_eq!(argv[argv.len() - 3..], ["session", "resume", fork]);
    let store = loopflow_execution::store::open_sqlite(&home.path().join("loopflow.db")).unwrap();
    let original = store.session(&id).unwrap().unwrap();
    assert_eq!(original.artifact_key.as_ref(), Some(&input));
    assert!(original.completed_at.is_none());
    let fork = store.session(fork).unwrap().unwrap();
    assert_eq!(fork.provider.as_deref(), Some("claude"));
    assert_eq!(fork.cwd, original.cwd);
    assert!(fork.request.unwrap().contains("Keep the original request"));
}

#[cfg(unix)]
#[test]
fn provider_switch_stops_startup_output_before_codex_opens() {
    use std::fs;
    use std::io::Read;
    use std::os::fd::FromRawFd;
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let home = tempfile::tempdir().unwrap();
    let (id, input, _) = prepare_conversation(
        home.path(),
        home.path(),
        "claude",
        "Continue this conversation",
    );
    let native = uuid::Uuid::new_v4().to_string();
    record_native(home.path(), &id, &input, &native);
    let transcripts = home.path().join("claude/projects/fixture");
    fs::create_dir_all(&transcripts).unwrap();
    fs::write(
        transcripts.join(format!("{native}.jsonl")),
        r#"{"type":"user","userType":"external","message":{"content":"Keep the original request"}}"#,
    )
    .unwrap();
    install_codex_fixture(home.path(), None);
    let provider = home.path().join("bin/codex");
    let script = fs::read_to_string(&provider).unwrap().replace(
        "#!/bin/sh\n",
        "#!/bin/sh\ncase \" $* \" in *' app-server '*) ;; *) printf 'NATIVE_TERMINAL_READY\\n' >&2; sleep 1;; esac\n",
    );
    fs::write(&provider, script).unwrap();

    let mut master = -1;
    let mut slave = -1;
    // SAFETY: valid output pointers; null selects default PTY settings.
    let rc = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    assert_eq!(rc, 0);
    // SAFETY: openpty returned independently owned descriptors.
    let mut master = unsafe { fs::File::from_raw_fd(master) };
    // SAFETY: the fresh slave descriptor is owned only by this File.
    let slave = unsafe { fs::File::from_raw_fd(slave) };
    let mut launch = command(home.path(), &["session", "resume", &id, "-a", "codex"]);
    launch
        .process_group(0)
        .env_clear()
        .current_dir(home.path())
        .env("HOME", home.path())
        .env("LF_HOME", home.path())
        .env("LF_BIN", env!("CARGO_BIN_EXE_lf"))
        .env("CLAUDE_CONFIG_DIR", home.path().join("claude"))
        .env("CODEX_HOME", home.path().join("codex"))
        .env(
            "PATH",
            format!("{}/bin:/usr/bin:/bin", home.path().display()),
        )
        .env("TERM", "xterm-256color")
        .env("RUST_LOG", "off")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(slave));
    let mut child = launch.spawn().unwrap();
    drop(launch);
    let reader = std::thread::spawn(move || {
        let mut output = Vec::new();
        // Linux reports EIO when the last slave closes; retain the captured bytes.
        let _ = master.read_to_end(&mut output);
        String::from_utf8_lossy(&output).into_owned()
    });
    let deadline = Instant::now() + Duration::from_secs(30);
    while child.try_wait().unwrap().is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    if child.try_wait().unwrap().is_none() {
        // SAFETY: only this fixture's newly created process group is signaled.
        unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
    }
    let status = child.wait().unwrap();
    let terminal = reader.join().unwrap();
    assert!(status.success(), "{terminal:?}");
    let (_, native_output) = terminal.split_once("NATIVE_TERMINAL_READY").unwrap();
    assert!(
        !native_output.contains("Preparing conversation") && !native_output.contains("\x1b[2K"),
        "launcher wrote into the native terminal: {native_output:?}"
    );
    assert!(fs::read_to_string(
        home.path()
            .join("runs")
            .join(&input[4..6])
            .join(input)
            .join("conversation.md")
    )
    .unwrap()
    .contains("Keep the original request"));
}

#[cfg(unix)]
#[test]
fn resume_admits_native_claude_and_codex_ids_and_keeps_their_identity() {
    use std::os::unix::fs::PermissionsExt;
    for provider in ["claude", "codex"] {
        let home = tempfile::tempdir().unwrap();
        let native = home.path().join(provider);
        let id = uuid::Uuid::new_v4().to_string();
        let transcript = if provider == "codex" {
            native
                .join("sessions/2026/10/04")
                .join(format!("rollout-2026-10-04T00-00-00-{id}.jsonl"))
        } else {
            native.join("projects/test").join(format!("{id}.jsonl"))
        };
        std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
        std::fs::write(
            &transcript,
            serde_json::json!({"cwd":home.path()}).to_string(),
        )
        .unwrap();
        let bin = home.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let executable = bin.join(provider);
        std::fs::write(
            &executable,
            "#!/bin/sh\nif [ \"$1\" = --version ]; then exit 0; fi\nprintf '%s\\n' \"$@\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
        if provider == "codex" {
            install_codex_fixture(home.path(), Some(&id));
        }
        let path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        )))
        .unwrap();
        let resume = |args: &[&str]| {
            command(home.path(), args)
                .current_dir(home.path())
                .env("PATH", &path)
                .env("CODEX_HOME", home.path().join("codex"))
                .env("CLAUDE_CONFIG_DIR", home.path().join("claude"))
                .output()
                .unwrap()
        };
        for args in [
            vec!["resume", id.as_str()],
            vec!["session", "resume", id.as_str()],
        ] {
            let output = resume(&args);
            assert!(output.status.success(), "{provider}: {output:?}");
            assert!(String::from_utf8_lossy(&output.stdout).contains(&id));
        }
        let db = rusqlite::Connection::open(home.path().join("loopflow.db")).unwrap();
        let count: i64 = db
            .query_row(
                "SELECT count(DISTINCT session_id) FROM session_inputs WHERE provider_thread=?1",
                [&id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);
        // The same UUID in both providers must remain ambiguous, with no admission.
        let ambiguous = uuid::Uuid::new_v4().to_string();
        for relative in [
            format!("claude/projects/test/{ambiguous}.jsonl"),
            format!("codex/sessions/2026/10/04/rollout-time-{ambiguous}.jsonl"),
        ] {
            let file = home.path().join(relative);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "{}").unwrap();
        }
        let output = resume(&["resume", &ambiguous]);
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("ambiguous"),
            "{output:?}"
        );
        let count: i64 = db
            .query_row("SELECT count(*) FROM agent_sessions", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 1);
    }
}

#[cfg(unix)]
#[test]
fn program_status_cli_observes_available_without_completing_work() {
    use std::io::{BufRead, BufReader, Write};
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    struct Child(std::process::Child);
    impl Drop for Child {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let home = tempfile::tempdir().unwrap();
    let (id, _, _) = prepare_conversation(home.path(), home.path(), "sleep", "Status fixture");
    let mut provider = Child(Command::new("/bin/sleep").arg("60").spawn().unwrap());
    let now = time::OffsetDateTime::now_utc();
    let store = loopflow_execution::store::open_sqlite(&home.path().join("loopflow.db")).unwrap();
    let lf_process_id = loopflow_model::id::LfProcessId::new();
    let conn = rusqlite::Connection::open(home.path().join("loopflow.db")).unwrap();
    conn.execute(
        "INSERT INTO processes(id,trace_id,started_at) VALUES(?1,'00000000-0000-0000-0000-000000000001',1)",
        [&lf_process_id],
    )
    .unwrap();
    let attachment =
        attachment::claim_session_attachment(&store, &id, None, &lf_process_id).unwrap();
    conn.execute(
        "UPDATE processes SET pid=?2,os_started_at=?3 WHERE id=?1",
        rusqlite::params![
            attachment.agent_process_id,
            provider.0.id(),
            now.unix_timestamp()
        ],
    )
    .unwrap();
    conn.execute(
        "UPDATE processes SET terminal_id='fixture-pane' WHERE id=?1",
        [&lf_process_id],
    )
    .unwrap();
    let mut subscription = Child(
        command(
            home.path(),
            &["session", "ls", "--all", "--json", "--subscribe"],
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap(),
    );
    let stdout = subscription.0.stdout.take().unwrap();
    let (sender, frames) = std::sync::mpsc::channel::<serde_json::Value>();
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            if sender
                .send(serde_json::from_str(&line.unwrap()).unwrap())
                .is_err()
            {
                break;
            }
        }
    });
    let watch_for = |state: Option<&str>| {
        let until = Instant::now() + Duration::from_secs(10);
        let mut last = None;
        loop {
            let frame = frames
                .recv_timeout(until.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|error| {
                    panic!("subscription missed {state:?}: {error}; last: {last:?}")
                });
            assert!(frame["unavailable"].is_null(), "{frame}");
            if let Some(item) = frame["body"].as_array().unwrap().iter().find(|item| {
                item["id"] == id
                    && item["program_status"]["seen"] == true
                    && item["program_status"]["records"][0]["state"].as_str() == state
            }) {
                return item.clone();
            }
            last = Some(frame);
        }
    };
    // Each snapshot is its own command, as Desktop sends each one to the server.
    let agent_process = attachment.agent_process_id.to_string();
    let observe = |stream: &str, sequence: i64, records: &serde_json::Value| {
        let mut observer = command(
            home.path(),
            &[
                "session",
                "observe-status",
                &id,
                "--terminal",
                "fixture-pane",
                "--agent-process",
                &agent_process,
                "--stream",
                stream,
                "--sequence",
                &sequence.to_string(),
            ],
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
        let mut input = observer.stdin.take().unwrap();
        input.write_all(records.to_string().as_bytes()).unwrap();
        drop(input);
        observer.wait_with_output().unwrap()
    };
    let records = |state: &str| {
        serde_json::json!({"seen":true,"records":[{
        "state":state,"id":"worker","kind":if state=="blocked" { Some("question") } else { None },
        "progress":null,"app":"fixture","title":null,"msg":"Use **literal** text?"}]})
    };
    let read_session = || {
        let output = run(home.path(), &["session", "ls", "--json", "--all"]);
        assert!(output.status.success(), "{output:?}");
        let items: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        items
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == id)
            .unwrap()
            .clone()
    };
    let first = observe("pane-1", 1, &records("blocked"));
    assert!(first.status.success(), "{first:?}");
    let item = watch_for(Some("blocked"));
    assert_eq!(item["availability"], "available");
    assert_eq!(
        item["program_status"]["records"][0]["msg"],
        "Use **literal** text?"
    );
    let page = run(
        home.path(),
        &[
            "session",
            "list",
            "--json",
            "--all",
            "--available",
            "--page",
            "--limit",
            "1",
        ],
    );
    let page: serde_json::Value = serde_json::from_slice(&page.stdout).unwrap();
    assert_eq!(page["entries"][0]["id"], id);
    let mut sequence = 1;
    for state in ["working", "idle", "done", "blocked", "working"] {
        sequence += 1;
        assert!(observe("pane-1", sequence, &records(state))
            .status
            .success());
        let item = watch_for(Some(state));
        // A finished interactive turn waits for its person, like idle.
        if state == "working" {
            assert!(item["availability"].is_null(), "{state}: {item}");
        } else {
            assert_eq!(item["availability"], "available", "{state}: {item}");
        }
    }
    sequence += 1;
    let empty = serde_json::json!({"seen":true,"records":[]});
    assert!(observe("pane-1", sequence, &empty).status.success());
    assert_eq!(
        watch_for(None)["program_status"]["records"],
        serde_json::json!([])
    );
    sequence += 1;
    assert!(observe("pane-1", sequence, &records("done"))
        .status
        .success());
    watch_for(Some("done"));
    drop(subscription.0.stdin.take());
    assert!(subscription.0.wait().unwrap().success());
    reader.join().unwrap();
    assert!(store.session(&id).unwrap().unwrap().completed_at.is_none());
    assert!(store
        .lf_process(&lf_process_id)
        .unwrap()
        .unwrap()
        .completed_at
        .is_none());
    let mut invalid = records("blocked");
    invalid["records"][0]["msg"] = serde_json::json!("bad\ncontrol");
    assert!(!observe("pane-1", sequence + 1, &invalid).status.success());
    // A snapshot that arrives late never replaces a newer one.
    let late = observe("pane-1", sequence - 1, &records("working"));
    assert!(!late.status.success());
    assert!(String::from_utf8_lossy(&late.stderr).contains("Program Status stream replaced"));
    assert_eq!(
        read_session()["program_status"]["records"][0]["state"],
        "done"
    );
    // A second observer of the same provider replaces the first.
    assert!(observe("pane-2", 1, &records("idle")).status.success());
    assert!(!observe("pane-1", sequence + 2, &records("working"))
        .status
        .success());
    assert_eq!(
        read_session()["program_status"]["records"][0]["state"],
        "idle"
    );
    provider.0.kill().unwrap();
    provider.0.wait().unwrap();
    let ended = read_session();
    assert_eq!(ended["state"], "closed");
    assert!(ended["program_status"].is_null());
    assert!(ended["availability"].is_null());
    let attachment = store.session_attachment(&id).unwrap();
    // A Session runs one agent: the killed provider's exit lands first.
    store
        .record_agent_process_exit(&id, attachment.as_ref().unwrap(), true)
        .unwrap();
    attachment::claim_session_attachment(&store, &id, attachment.as_ref(), &lf_process_id).unwrap();
    let stale = observe("pane-3", 1, &records("idle"));
    assert!(!stale.status.success());
    assert!(String::from_utf8_lossy(&stale.stderr).contains("Session provider changed"));
    let item = read_session();
    assert!(item["program_status"].is_null());
    assert!(item["availability"].is_null());
}

#[test]
fn instruction_inspection_reports_recorded_reasons_and_missing_evidence() {
    let home = tempfile::tempdir().unwrap();
    let (id, _, dir) = prepare_conversation(
        home.path(),
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")),
        "codex",
        "Do not launch",
    );
    let path = dir.join("context.json");
    let mut artifact = serde_json::json!({
        "context": {"system": null, "task": {"assets": []}, "decisions": []}
    });
    artifact["context"]["decisions"] = serde_json::json!([
        {
            "position": 0, "kind": "operating_instructions", "scope": "global",
            "label": "work", "source_path": null, "decision": "excluded",
            "reason": "no Task or Wave association", "original_bytes": null,
            "original_tokens": null, "asset_position": null
        },
        {
            "position": 1, "kind": "memory", "scope": "repo",
            "label": "memory", "source_path": null, "decision": "included",
            "reason": "captured memory", "original_bytes": null,
            "original_tokens": null, "asset_position": null
        }
    ]);
    std::fs::write(&path, serde_json::to_vec(&artifact).unwrap()).unwrap();
    let args = ["session", "show", &id, "--instructions"];
    let output = run(home.path(), &args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("excluded  work — no Task or Wave association"));
    assert!(!text.contains("captured memory"));
    let output = run(
        home.path(),
        &["session", "show", &id, "--instructions", "--json"],
    );
    assert!(output.status.success());
    let decisions: Vec<loopflow_execution::trace::ContextDecision> =
        serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(decisions.len(), 1);
    assert_eq!(decisions[0].reason, "no Task or Wave association");
    assert!(!run(
        home.path(),
        &["session", "show", &id, "--instructions", "--context"]
    )
    .status
    .success());
    std::fs::remove_file(path).unwrap();
    let output = run(home.path(), &args);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Instruction evidence unavailable"));
}

#[test]
fn retired_hooks_never_block_their_provider() {
    let home = tempfile::tempdir().unwrap();
    // A removed callback, and a removed value of one that remains.
    for args in [
        &["__session-title", "claude"][..],
        &["__context-block", "--moment", "task-updates"],
    ] {
        let output = command(home.path(), args)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        // Claude treats exit 2 at Stop as "keep working", so each exits 0.
        assert!(output.status.success(), "{args:?}: {output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("restart the Session"));
    }
}

/// Starts `lf` as a terminal's foreground job, as a login shell would, and
/// returns the terminal's other end with the launch.
#[cfg(unix)]
fn spawn_in_terminal(
    home: &std::path::Path,
    cwd: &std::path::Path,
    bin: &std::path::Path,
    args: &[&str],
) -> (std::fs::File, std::process::Child) {
    let mut launch = Command::new(env!("CARGO_BIN_EXE_lf"));
    launch
        .env_clear()
        .args(args)
        .current_dir(cwd)
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .env("LF_HOME", home)
        .env("LF_BIN", env!("CARGO_BIN_EXE_lf"))
        .env("RUST_LOG", "off")
        .env("HOME", home)
        .env("CLAUDE_CONFIG_DIR", home.join("claude"));
    crate::support::spawn_in_terminal(&mut launch)
}

/// Writes a stand-in `claude` that runs `body` after answering `--version`.
#[cfg(unix)]
fn bare_claude(bin: &std::path::Path, body: &str) {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    fs::create_dir_all(bin).unwrap();
    let provider = bin.join("claude");
    fs::write(
        &provider,
        format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then echo \"2.1.0 (Claude Code)\"; exit 0; fi\n{body}"
        ),
    )
    .unwrap();
    fs::set_permissions(&provider, fs::Permissions::from_mode(0o755)).unwrap();
}

/// A closed terminal hangs up a bare launch and its provider together; lf
/// still records the provider's exit.
#[cfg(unix)]
#[test]
fn a_closed_terminal_finishes_a_bare_launchs_agent() {
    use std::io::Read;
    use std::os::fd::AsRawFd;
    use std::time::{Duration, Instant};

    let home = tempfile::tempdir().unwrap();
    let bin = home.path().join("bin");
    let repo = loopflow_test_support::TestRepo::new();
    bare_claude(
        &bin,
        "touch \"$LF_HOME/ready\"\nwhile :; do sleep 0.02; done\n",
    );

    let (mut master, mut child) = spawn_in_terminal(
        home.path(),
        repo.path(),
        &bin,
        &["-a", "claude", ":", "Wait for the terminal"],
    );
    // SAFETY: fcntl only changes this fixture's own descriptor.
    unsafe { libc::fcntl(master.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) };
    let mut output = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !home.path().join("ready").exists()
        && Instant::now() < deadline
        && child.try_wait().unwrap().is_none()
    {
        let mut chunk = [0; 4096];
        if let Ok(read) = master.read(&mut chunk) {
            output.extend_from_slice(&chunk[..read]);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        home.path().join("ready").exists(),
        "provider never started: {}",
        String::from_utf8_lossy(&output)
    );

    drop(master);
    let deadline = Instant::now() + Duration::from_secs(30);
    while child.try_wait().unwrap().is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    if child.try_wait().unwrap().is_none() {
        // SAFETY: only this fixture's own session leader is signaled.
        unsafe { libc::kill(child.id() as i32, libc::SIGKILL) };
        panic!("lf outlived its closed terminal");
    }

    let db = rusqlite::Connection::open(home.path().join("loopflow.db")).unwrap();
    let (agents, open): (i64, i64) = db
        .query_row(
            "SELECT count(*), count(*) FILTER (WHERE completed_at IS NULL)
             FROM processes WHERE kind='agent'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!((agents, open), (1, 0), "agent rows (all, unfinished)");
}

/// A bare provider hung up exits lf as it would exit the shell alone: 129,
/// whether lf started the conversation or reopened it.
#[cfg(unix)]
#[test]
fn a_hung_up_bare_provider_exits_lf_with_its_own_status() {
    use std::io::Read;

    let home = tempfile::tempdir().unwrap();
    let bin = home.path().join("bin");
    let repo = loopflow_test_support::TestRepo::new();
    bare_claude(&bin, "kill -HUP $$\n");

    let run = |args: &[&str]| {
        let (mut master, mut child) = spawn_in_terminal(home.path(), repo.path(), &bin, args);
        let mut output = Vec::new();
        // The terminal reports EIO once lf and its provider have closed it.
        let _ = master.read_to_end(&mut output);
        (
            child.wait().unwrap().code(),
            String::from_utf8_lossy(&output).into_owned(),
        )
    };
    // A hang-up ends the conversation as the person meant it: the record
    // says completed even though the shell sees the provider's status.
    let ended = || -> (String, bool) {
        rusqlite::Connection::open(home.path().join("loopflow.db"))
            .unwrap()
            .query_row(
                "SELECT id, completed_at IS NOT NULL FROM agent_sessions",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
    };
    let (fresh, output) = run(&["-a", "claude", ":", "Hang up"]);
    assert_eq!(fresh, Some(129), "fresh launch: {output}");
    let (id, completed) = ended();
    assert!(completed, "fresh launch recorded a failure: {output}");
    let (resumed, output) = run(&["session", "resume", &id]);
    assert_eq!(resumed, Some(129), "resume: {output}");
    assert!(ended().1, "resume recorded a failure: {output}");
}

#[test]
fn live_session_reports_missing_checkout() {
    let home = tempfile::tempdir().unwrap();
    let repo = loopflow_test_support::TestRepo::new();
    let lf = |args: &[&str]| lf_in(home.path(), repo.path(), args, None);
    let task = json(lf(&["task", "create", "--title", "Check paths", "--json"]));
    let task_id = task["task"]["id"].as_str().unwrap();
    let db = rusqlite::Connection::open(home.path().join("loopflow.db")).unwrap();
    let pid = std::process::id();
    let started = loopflow_execution::process::os_process::process_started_at(pid)
        .unwrap()
        .unwrap();
    for (name, owner) in [("standalone", None), ("bound", Some(task_id))] {
        let path = repo.create_named_worktree(name).canonicalize().unwrap();
        let (id, ..) = prepare_conversation(home.path(), &path, "claude", name);
        if let Some(task) = owner {
            db.execute(
                "INSERT INTO workspaces(work_id,path,branch,base_commit,slug,repo_id)
                        SELECT id,?2,'bound','base','bound',repository_id FROM tasks WHERE id=?1",
                rusqlite::params![task, path.to_str()],
            )
            .unwrap();
        }
        db.execute(
            "UPDATE agent_sessions SET task_id=?2, agent_process_id=?5, attachment_token=?5,
                   agent_started_at=unixepoch(),agent_pid=?3,agent_os_started_at=?4 WHERE id=?1",
            rusqlite::params![
                id,
                owner,
                pid,
                started,
                loopflow_model::id::AgentProcessId::new()
            ],
        )
        .unwrap();
        let card = || json(lf(&["session", "show", &id, "--json"]))["session"].clone();
        assert_eq!(card()["status_line"], "running");
        std::fs::remove_dir_all(&path).unwrap();
        let shown = lf(&["session", "show", &id]);
        assert!(
            shown.contains(&format!(
                "ws: {} (unavailable: Checkout is missing on disk)",
                path.display()
            )),
            "{shown}"
        );
        assert!(
            shown.contains("status: running · checkout missing"),
            "{shown}"
        );
        assert!(lf(&["session", "ls", "--all"]).contains("running · checkout missing"));
        let rows = json(lf(&["session", "ls", "--all", "--json"]));
        let row = rows
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == id)
            .unwrap();
        for session in [&card(), row] {
            assert_eq!(session["status_line"], "running · checkout missing");
            assert_eq!(
                session["workspace"]["unavailable"],
                "Checkout is missing on disk"
            );
            assert_eq!(session["workspace"]["task_id"], serde_json::json!(owner));
        }
        if let Some(task) = owner {
            db.execute(
                "INSERT INTO task_primary_sessions(task_id,session_id) VALUES(?1,?2)",
                [task, &id],
            )
            .unwrap();
            let status = lf(&["task", "status", task]);
            assert!(
                status.contains("Conversation: running · checkout missing"),
                "{status}"
            );
        }
    }
}

#[test]
fn missing_checkout_leaves_closed_session_list_unchanged() {
    let home = tempfile::tempdir().unwrap();
    let repo = loopflow_test_support::TestRepo::new();
    let path = repo
        .create_named_worktree("retired")
        .canonicalize()
        .unwrap();
    let (id, ..) = prepare_conversation(home.path(), &path, "claude", "Retired");
    let db = rusqlite::Connection::open(home.path().join("loopflow.db")).unwrap();
    db.execute(
        "UPDATE agent_sessions SET agent_process_id=?2, agent_started_at=1 WHERE id=?1",
        rusqlite::params![id, loopflow_model::id::AgentProcessId::new()],
    )
    .unwrap();
    db.execute(
        "UPDATE agent_sessions SET idle_stopped_at=2, agent_ended_at=2, agent_exit_code=0 WHERE id=?1",
        [&id],
    )
    .unwrap();
    let list = || {
        lf_in(
            home.path(),
            repo.path(),
            &["session", "ls", "--all", "--no-raw"],
            None,
        )
    };
    let before = list();
    assert!(before.contains(&format!("{id}  closed")), "{before}");
    assert!(!before.contains("lf resume"), "{before}");
    std::fs::remove_dir_all(path).unwrap();
    assert_eq!(list(), before);
}
