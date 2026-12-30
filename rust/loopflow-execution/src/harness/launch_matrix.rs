//! Launch contracts exercised through the real native runner and stream loop.
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use crate::agent::{AgentConfig, ProcessConfig};
use crate::harness::provider_launch::LaunchContext;
use crate::harness::LaunchKind;
use crate::harness::{Launch, Mode, Recording, Start};
use crate::process::LfProcessRuntime;
use crate::session_record::{SessionCaptureSpec, SessionGraphMembership, SessionRecorder};
use crate::terminal_host::HOST_CONTEXT;
use loopflow_harness::HarnessKind;

fn executable(path: &Path, source: &str) {
    std::fs::write(path, source).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// The value the matrix gives every caller-session marker in its own
/// environment, as if `lf` ran from another conversation's shell.
const CALLER: &str = "caller";

fn providers(home: &Path) {
    let bin = home.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let caller_session =
        serde_json::to_string(&crate::agent::caller_session_env().collect::<Vec<_>>()).unwrap();
    let host_context = serde_json::to_string(HOST_CONTEXT).unwrap();
    let record = format!(
        r#"
import json, os, sys, uuid
from pathlib import Path
with (Path(os.environ["LF_HOME"]) / "matrix-argv.jsonl").open("a") as log:
    log.write(json.dumps({{
        "args": sys.argv[1:],
        "managed": "LF_PROVIDER_CONTEXT" in os.environ,
        "delivery": "LF_CONTEXT_DELIVERY" in os.environ,
        "opencode": os.environ.get("OPENCODE_CONFIG_CONTENT"),
        "inherited": [name for name in {caller_session} if os.environ.get(name) == "{CALLER}"],
        "host": [name for name in {host_context} if name in os.environ],
        "config_dir": os.environ.get("CLAUDE_CONFIG_DIR"),
        "cwd": os.getcwd(),
        "fixture": os.environ.get("LF_FIXTURE_LAUNCH"),
        "ambient": os.environ.get("LF_FIXTURE_AMBIENT"),
    }}) + "\n")
"#
    );
    executable(
        &bin.join("claude"),
        &format!(
            r#"#!/usr/bin/python3
{record}
if "--version" in sys.argv: print("fixture"); sys.exit(0)
if "-p" not in sys.argv:
    thread = sys.argv[sys.argv.index("--session-id") + 1]
    project = Path(os.environ.get("CLAUDE_CONFIG_DIR", Path.home() / ".claude")) / "projects/fixture"
    project.mkdir(parents=True, exist_ok=True)
    (project / (thread + ".jsonl")).touch()
    (Path(os.environ["LF_HOME"]) / "matrix-stdin").write_text(sys.stdin.read())
    sys.exit(0)
thread = "matrix-" + uuid.uuid4().hex
for line in sys.stdin:
    json.loads(line)
    print(json.dumps({{"type":"system","subtype":"init","session_id":thread}}), flush=True)
    print(json.dumps({{"type":"result","subtype":"success","result":"matrix answer"}}), flush=True)
"#
        ),
    );
    std::fs::write(
        bin.join("codex_socket.py"),
        include_str!("../../tests/support/codex_socket.py"),
    )
    .unwrap();
    executable(
        &bin.join("codex"),
        &format!(
            "#!/usr/bin/python3\n{record}\n{}",
            include_str!("../../tests/support/native_codex.py")
                .replace("from __future__ import annotations", "")
        ),
    );
    executable(
        &bin.join("opencode"),
        &format!(
            "#!/usr/bin/python3\n{record}\n{}",
            include_str!("../../tests/support/opencode_cli.py").replace("__WAIT__", "False").replace("if \"run\" not in sys.argv:\n    _record_launch()", "if \"run\" not in sys.argv:\n    print('native diagnostic', file=sys.stderr)\n    _record_launch()")
        ),
    );
    // The RPC fixture also reports native conversations in reporting launches.
    executable(
        &bin.join("pi"),
        &format!(
            r#"#!/usr/bin/python3
{record}
if "--mode" not in sys.argv and "LF_PROVIDER_CONTEXT" not in os.environ:
    thread = sys.argv[sys.argv.index("--session-id") + 1]
    project = Path(os.environ.get("PI_CODING_AGENT_DIR", Path.home() / ".pi/agent")) / "sessions/fixture"
    project.mkdir(parents=True, exist_ok=True)
    (project / ("fixture_" + thread + ".jsonl")).touch()
    sys.exit(0)
{}
"#,
            include_str!("testdata/pi_rpc.py")
        ),
    );
    executable(
        &bin.join("agy"),
        &format!(
            "#!/usr/bin/python3\n{record}\n{}",
            include_str!("../../tests/support/agy_cli.py")
        ),
    );
}

#[test]
fn holder_launches_every_prepared_provider_in_the_supplied_environment() {
    let ledger = crate::journal::TestLedgerGuard::new();
    let home = ledger.home().canonicalize().unwrap();
    providers(&home);
    let _env = crate::test_ambient::EnvGuard::clear(&[
        "HOME",
        "CLAUDE_CONFIG_DIR",
        "CODEX_HOME",
        "PATH",
        "LF_BIN",
        "LF_FIXTURE_AMBIENT",
    ]);
    std::env::set_var("HOME", &home);
    std::env::set_var("LF_BIN", "/usr/bin/false");
    std::env::set_var("PATH", "/usr/bin:/bin");
    std::env::set_var("LF_FIXTURE_AMBIENT", "ambient");
    let binary = loopflow_test_support::lf_binary();
    let _machine = loopflow_test_support::MachineServer::start(binary, &home);
    let checkout = tempfile::tempdir_in(&home).unwrap();
    let cwd = checkout.path();
    crate::git::git_stdout(cwd, &["init", "-q"]).unwrap();
    let context = LaunchContext {
        env: [
            ("HOME".into(), home.to_str().unwrap().to_owned()),
            ("LF_HOME".into(), home.to_str().unwrap().to_owned()),
            ("LF_BIN".into(), binary.into()),
            (
                "PATH".into(),
                std::env::join_paths([home.join("bin"), "/usr/bin".into(), "/bin".into()])
                    .unwrap()
                    .into_string()
                    .unwrap(),
            ),
            ("LF_FIXTURE_LAUNCH".into(), "supplied".into()),
        ]
        .into(),
        cwd: cwd.to_owned(),
        home: home.clone(),
        input_directory: None,
        steers: None,
    };
    crate::terminal_holder::with_test_holder(|place| {
        check_prepared_providers(&home, cwd, &context, place)
    });
}

fn check_prepared_providers(
    home: &Path,
    cwd: &Path,
    context: &LaunchContext,
    place: &crate::terminal_holder::Place,
) {
    use crate::process::os_process::OsProcess;
    use crate::process::AttachmentHolder;
    use crate::terminal_holder::{client::Client, wire};
    use loopflow_model::id::TerminalId;
    use loopflow_storage::sqlite::SessionCaller;
    use std::time::Duration;

    let store = crate::store::open_sqlite(&home.join("loopflow.db")).unwrap();
    for kind in HarnessKind::ALL {
        let result = (|| -> anyhow::Result<()> {
            let capture = SessionRecorder::begin_at(
                home,
                SessionCaptureSpec {
                    harness: kind.as_str().into(),
                    model: None,
                    surface: "tui".into(),
                    cwd: cwd.into(),
                    repo: None,
                    worktree: None,
                    skill: None,
                    subjects: vec![],
                    graph: SessionGraphMembership::Independent,
                    work: None,
                },
            )
            .map(LfProcessRuntime::new)?;
            let key = capture.artifact_key();
            let session = store.session_for_artifact(&key)?.unwrap();
            store.rename_session_prepared(
                &session.id,
                "Holder matrix",
                crate::session::TitleSource::Human,
                &SessionCaller {
                    agent: None,
                    capture_key: Some(key.clone()),
                },
            )?;
            let session = store.session(&session.id)?.unwrap();
            let terminal = TerminalId::new();
            store.create_terminal(&terminal, "fixture")?;
            let config = AgentConfig {
                agent: crate::config::Agent::parse(kind.as_str())?,
                cwd: Some(cwd.into()),
                // Larger than an individual exec argument's limit.
                task_prompt: if kind == HarnessKind::Claude {
                    "opening input\n".repeat(30_000)
                } else {
                    "say hi".into()
                },
                system_prompt: "These instructions belong to the supplied checkout.".into(),
                conversation_context: (kind == HarnessKind::Pi).then(|| {
                    crate::context_block::ContextDelivery {
                        capture_key: None,
                        identity: None,
                        repository: None,
                        repo: cwd.into(),
                        home: home.into(),
                        wave: None,
                        skill_file: None,
                        submitted_docs: None,
                        references: vec![],
                    }
                }),
                env: capture.environment(),
                ..Default::default()
            };
            let observed = home.join("matrix-argv.jsonl");
            std::fs::write(&observed, "")?;
            let provider = super::native_session::prepare_held_provider(
                &store,
                &session,
                &terminal,
                config.clone(),
                None,
                Some(&key),
                context,
            )?;
            let prepared = provider.client;
            let recording = provider.exit;
            assert_eq!(
                store.input_provider_session(&key)?.is_some(),
                kind == HarnessKind::Codex,
                "{kind:?}: only the remote Codex server has already saved a thread"
            );
            assert!(store
                .lf_process(&recording.attachment.launcher_lf_process_id)?
                .is_none());
            let before_start = store
                .agent_state(&recording.attachment.agent_process_id)?
                .expect("the launcher has claimed an attachment");
            let launcher = OsProcess::read(std::process::id())?.expect("launcher is running");
            let holder = before_start
                .holder
                .expect("launch has an attachment holder");
            // Linux derives birth time from ps's rounded elapsed seconds.
            assert!(
                holder
                    .pid
                    .zip(holder.os_started_at)
                    .is_some_and(|(pid, birth)| launcher.matches_start(pid, birth)),
                "{kind:?}: {holder:?} does not identify the launcher"
            );
            let app_server = prepared.remote.as_ref().map(|_| {
                before_start
                    .pid
                    .zip(before_start.os_started_at)
                    .expect("remote server identity")
            });
            let child = Client::connect(place)?.start(wire::Start {
                request: terminal.to_string(),
                terminal: terminal.to_string(),
                launch: wire::Launch {
                    command: prepared.launch,
                    placement: None,
                },
                rows: 24,
                cols: 80,
            })?;
            drop(prepared.input);
            drop(prepared.lifeline);
            let birth = child
                .started_at
                .expect("holder records child before reaping");
            store.record_attachment_holder(
                &recording.session,
                &recording.attachment,
                child.pid,
                birth,
                app_server.is_none(),
            )?;
            assert!(store.begin_agent_settlement(&before_start)?.is_none());
            let agent = store
                .agent_state(&recording.attachment.agent_process_id)?
                .unwrap();
            assert_eq!(
                agent.holder,
                Some(AttachmentHolder {
                    pid: Some(child.pid),
                    os_started_at: Some(birth)
                }),
                "{kind:?}"
            );
            assert_eq!(
                agent.pid.zip(agent.os_started_at),
                Some(app_server.unwrap_or((child.pid, birth))),
                "{kind:?}"
            );
            assert_eq!(app_server.is_some(), kind == HarnessKind::Codex);
            if let Some((pid, _)) = app_server {
                assert_ne!(pid, child.pid);
            }
            let mut reader = Client::connect(place)?.read(terminal.as_str(), 0)?;
            let _ = reader
                .socket
                .set_read_timeout(Some(Duration::from_secs(10)));
            let mut output = Vec::new();
            let status = loop {
                match reader.frame()? {
                    wire::Frame::Out(bytes) => output.extend(bytes),
                    wire::Frame::Exit(exit) => break exit.status(),
                    _ => {}
                }
            };
            anyhow::ensure!(
                status == 0,
                "{kind:?}: {}",
                String::from_utf8_lossy(&output)
            );
            Client::connect(place)?.forget(terminal.as_str())?;
            let records = std::fs::read_to_string(&observed)?;
            assert!(!records.is_empty(), "{kind:?} did not start a fixture");
            if kind == HarnessKind::Codex {
                assert!(records.contains("\"app-server\"") && records.contains("\"--remote\""));
                let params: serde_json::Value =
                    serde_json::from_slice(&std::fs::read(home.join("native-config.json"))?)?;
                assert_eq!(params["cwd"], cwd.to_str().unwrap());
            }
            for record in records.lines() {
                let observed: serde_json::Value = serde_json::from_str(record)?;
                assert_eq!(observed["fixture"], "supplied", "{kind:?}");
                assert!(observed["ambient"].is_null(), "{kind:?}");
                assert_eq!(observed["cwd"], cwd.to_str().unwrap(), "{kind:?}");
                let args = observed["args"].as_array().unwrap();
                let title_args = match kind {
                    HarnessKind::Claude => Some(("--name", "Holder matrix")),
                    HarnessKind::Codex if args.iter().any(|arg| arg == "--remote") => {
                        Some(("-c", "tui.terminal_title=[]"))
                    }
                    _ => None,
                };
                if let Some((flag, value)) = title_args {
                    assert!(
                        args.windows(2)
                            .any(|pair| pair[0] == flag && pair[1] == value),
                        "{args:?}"
                    );
                }
            }
            if kind == HarnessKind::Claude {
                assert_eq!(
                    std::fs::read_to_string(home.join("matrix-stdin"))?,
                    config.task_prompt
                );
            }
            if kind == HarnessKind::Antigravity {
                let record: serde_json::Value =
                    serde_json::from_str(records.lines().next().unwrap())?;
                let args = record["args"].as_array().unwrap();
                let instructions = args
                    .windows(2)
                    .find(|pair| pair[0] == "--add-dir")
                    .and_then(|pair| pair[1].as_str())
                    .unwrap();
                assert!(Path::new(instructions).starts_with(cwd));
            }
            if kind == HarnessKind::OpenCode {
                let record: serde_json::Value =
                    serde_json::from_str(records.lines().next().unwrap())?;
                let settings: serde_json::Value =
                    serde_json::from_str(record["opencode"].as_str().unwrap())?;
                let instructions = Path::new(settings["instructions"][0].as_str().unwrap());
                assert!(instructions.starts_with(cwd));
                assert!(std::fs::read_to_string(
                    capture.artifact_dir().join("opencode.stderr.log")
                )?
                .contains("native diagnostic"));
            }
            crate::process::finish_session_attachment(
                &store,
                &recording.session,
                &recording.attachment,
                "completed",
            )?;
            assert!(matches!(
                store.record_attachment_holder(
                    &recording.session,
                    &recording.attachment,
                    child.pid,
                    birth,
                    false
                ),
                Err(crate::store::StoreError::InvalidAuthority(_))
            ));
            capture.finish("completed")?;
            Ok(())
        })();
        result.unwrap_or_else(|error| panic!("{kind:?}: {error:#}"));
    }
}

#[test]
fn every_harness_runs_all_four_launch_kinds() {
    let ledger = crate::journal::TestLedgerGuard::new();
    let _ambient = crate::test_ambient::EnvGuard::new();
    let home = ledger.home();
    providers(home);
    let binary = loopflow_test_support::lf_binary();
    let _environment = crate::test_ambient::EnvGuard::clear(&[
        "LF_BIN",
        "PATH",
        "CODEX_HOME",
        "OPENCODE_CONFIG_CONTENT",
        "CLAUDE_CONFIG_DIR",
    ]);
    std::env::set_var("LF_BIN", binary);
    std::env::set_var(
        "PATH",
        format!("{}:/usr/bin:/bin", home.join("bin").display()),
    );
    let _server = loopflow_test_support::MachineServer::start(binary, home);
    // From here the test runs as if inside a Claude Code or Codex shell: their
    // markers must not reach a provider, while a person's own setting does.
    // lf's markers stay unset: this process is lf and reads them itself.
    let provider_markers: Vec<&str> = crate::agent::caller_session_env()
        .filter(|name| !name.starts_with("LF_"))
        .collect();
    let _caller = crate::test_ambient::EnvGuard::clear(&provider_markers);
    let _host = crate::test_ambient::EnvGuard::clear(HOST_CONTEXT);
    for name in provider_markers.iter().chain(HOST_CONTEXT) {
        std::env::set_var(name, CALLER);
    }
    let config_dir = home.join("claude-config");
    std::env::set_var("CLAUDE_CONFIG_DIR", &config_dir);

    for harness in HarnessKind::ALL {
        for yolo in [true, false] {
            for (kind, mode, reports) in [
                (LaunchKind::Chat, Mode::Interactive, true),
                (LaunchKind::Batch, Mode::Headless, false),
                (LaunchKind::WorkSession, Mode::Interactive, true),
                (LaunchKind::Worker, Mode::Headless, true),
            ] {
                assert_eq!(kind.mode(), mode, "{kind:?}");
                let row = format!("{harness:?} {kind:?} yolo {yolo}");
                let directory = tempfile::tempdir_in(home).unwrap();
                let cwd = directory.path();
                crate::git::git_stdout(cwd, &["init", "-q"]).unwrap();
                crate::journal::with_runtime(home, &["lf".into(), "matrix".into()], || {
                    let capture = SessionRecorder::begin_at(
                        home,
                        SessionCaptureSpec {
                            harness: harness.as_str().into(),
                            model: None,
                            surface: if mode == Mode::Interactive {
                                "tui"
                            } else {
                                "headless"
                            }
                            .into(),
                            cwd: cwd.into(),
                            repo: None,
                            worktree: None,
                            skill: None,
                            subjects: vec![],
                            graph: SessionGraphMembership::Independent,
                            work: None,
                        },
                    )
                    .map(LfProcessRuntime::new)?;
                    capture.claim_session_attachment()?;
                    let recording = Recording::from_runtime(&capture)?;
                    let mut config = AgentConfig {
                        agent: crate::config::Agent::parse(harness.as_str()).unwrap(),
                        cwd: Some(cwd.into()),
                        system_prompt: "fixed instructions".into(),
                        chrome: Some(true),
                        yolo,
                        task_prompt: "say hi".into(),
                        conversation_context: Some(crate::context_block::ContextDelivery {
                            capture_key: None,
                            identity: None,
                            repository: None,
                            repo: home.into(),
                            home: home.into(),
                            wave: None,
                            skill_file: None,
                            submitted_docs: None,
                            references: vec![],
                        }),
                        env: capture.environment(),
                        ..crate::agent::AgentConfig::default()
                    };
                    config.env.insert("LF_BIN".into(), binary.into());
                    if mode == Mode::Headless {
                        config.env.insert("REX_CLIENT".into(), CALLER.into());
                    }
                    let launch = Launch {
                        config: &config,
                        harness: crate::harness::launcher(harness),
                        kind,
                        recording: &recording,
                        start: Start::New,
                        context_file: None,
                    };
                    let before = std::fs::read_to_string(home.join("matrix-argv.jsonl"))
                        .unwrap_or_default()
                        .lines()
                        .count();
                    let thread = match mode {
                        Mode::Interactive => {
                            let outcome = super::native_session::run(&launch, config.cwd.as_deref().unwrap(), None, Some(&capture))?;
                            anyhow::ensure!(!outcome.failed(), "{row}: {:?}", outcome.status);
                            if harness == HarnessKind::OpenCode {
                                let log = std::fs::read_to_string(
                                    capture.artifact_dir().join("opencode.stderr.log"),
                                )?;
                                anyhow::ensure!(
                                    log.contains("native diagnostic"),
                                    "{row}: native diagnostics left their log"
                                );
                            }
                            crate::session_record::read_provider_session(&capture.artifact_dir())?
                                .map(|session| session.agent_session)
                        }
                        Mode::Headless => {
                            let outcome = super::drive::run(
                                &launch,
                                &ProcessConfig {
                                    runtime: Some(capture.clone()),
                                    timeout: Some(std::time::Duration::from_secs(20)),
                                    ..Default::default()
                                },
                            )?;
                            anyhow::ensure!(outcome.exit_code == 0, "{row}: {}", outcome.stderr);
                            outcome.agent_session
                        }
                    };
                    anyhow::ensure!(thread.is_some(), "{row}: no recorded provider thread");
                    let session = crate::ops::session::session_get(
                        &recording.store,
                        &recording.session,
                        None,
                    )?.expect("launched Session is recorded");
                    assert_eq!(session.routed_agent.as_deref(), Some(harness.as_str()), "{row}");
                    assert_eq!(session.actual_agent.as_deref(), Some(harness.as_str()), "{row}");
                    assert_eq!(session.fallback_reason, None, "{row}");
                    anyhow::ensure!(
                        crate::git::git_stdout(cwd, &["check-ignore", ".lf/scratch/plan.md"])?.trim()
                            == ".lf/scratch/plan.md",
                        "{row}: scratch notes must stay out of Git"
                    );
                    let recorded = std::fs::read_to_string(home.join("matrix-argv.jsonl"))?;
                    let commands: Vec<serde_json::Value> = recorded
                        .lines()
                        .skip(before)
                        .map(serde_json::from_str)
                        .collect::<Result<_, _>>()?;
                    anyhow::ensure!(!commands.is_empty(), "{row}: provider did not run");
                    let command_with = |name: &str| {
                        commands.iter().find(|command| {
                            command["args"]
                                .as_array()
                                .is_some_and(|args| args.iter().any(|arg| arg == name))
                        })
                    };
                    let flag = |name: &str| command_with(name).is_some();
                    anyhow::ensure!(
                        flag("--chrome") == (harness == HarnessKind::Claude),
                        "{row}: Chrome flag ownership"
                    );
                    // `yolo: false` keeps the vendor's prompts only when someone
                    // is there to answer them.
                    if !matches!(harness, HarnessKind::Claude | HarnessKind::Antigravity) {
                        anyhow::ensure!(
                            !flag("--dangerously-skip-permissions"),
                            "{row}: unexpected permission flag"
                        );
                    }
                    let skips = match harness {
                        HarnessKind::Claude | HarnessKind::Antigravity => {
                            Some(flag("--dangerously-skip-permissions"))
                        }
                        HarnessKind::Codex => {
                            anyhow::ensure!(
                                flag("--remote") == (mode == Mode::Interactive),
                                "{row}: Codex's terminal joins its app-server directly"
                            );
                            anyhow::ensure!(
                                command_with("--listen").is_some_and(|command| command["delivery"] == true),
                                "{row}: Codex hooks need the app-server's launch delivery"
                            );
                            let config_path = home.join("native-config.json");
                            let params: serde_json::Value =
                                serde_json::from_slice(&std::fs::read(&config_path)?)?;
                            let _ = std::fs::remove_file(&config_path);
                            let full_access = params["sandbox"] == "danger-full-access";
                            let never_ask = params["approvalPolicy"] == "never";
                            anyhow::ensure!(
                                full_access == never_ask,
                                "{row}: Codex sandbox and approvals"
                            );
                            Some(never_ask)
                        }
                        HarnessKind::OpenCode => {
                            let settings = commands
                                .iter()
                                .find_map(|c| c["opencode"].as_str())
                                .ok_or_else(|| anyhow::anyhow!("{row}: no OpenCode settings"))?;
                            let settings: serde_json::Value = serde_json::from_str(settings)?;
                            Some(
                                settings["permissions"]
                                    == serde_json::json!([{"action":"*", "resource":"*", "effect":"allow"}]),
                            )
                        }
                        // Pi has no permission mode; a headless launch drives its RPC client.
                        HarnessKind::Pi => {
                            anyhow::ensure!(
                                flag("rpc") == (mode == Mode::Headless),
                                "{row}: Pi RPC ownership"
                            );
                            None
                        }
                    };
                    if let Some(skips) = skips {
                        anyhow::ensure!(
                            skips == (yolo || mode == Mode::Headless),
                            "{row}: permission mode"
                        );
                    }
                    if harness == HarnessKind::OpenCode {
                        // A conversation is OpenCode itself; a headless turn is one run.
                        anyhow::ensure!(
                            commands.len() == 1 && flag("--standalone") && flag("--session"),
                            "{row}: one private OpenCode on the named conversation"
                        );
                        anyhow::ensure!(
                            !flag("serve") && !flag("--server"),
                            "{row}: OpenCode started a server"
                        );
                        anyhow::ensure!(
                            flag("run") == (mode == Mode::Headless)
                                && flag("--auto") == (mode == Mode::Headless),
                            "{row}: OpenCode run ownership"
                        );
                    }
                    let in_pane = mode == Mode::Interactive;
                    let expected = if in_pane { HOST_CONTEXT } else { &[] };
                    for command in &commands {
                        anyhow::ensure!(
                            command["host"] == serde_json::json!(expected),
                            "{row}: wrong terminal-host context: {command}"
                        );
                        anyhow::ensure!(
                            command["inherited"].as_array().is_some_and(Vec::is_empty),
                            "{row}: provider inherited the caller's session: {command}"
                        );
                        anyhow::ensure!(
                            command["config_dir"] == config_dir.to_string_lossy().as_ref(),
                            "{row}: CLAUDE_CONFIG_DIR did not pass through: {command}"
                        );
                    }
                    let managed = commands.iter().any(|command| command["managed"] == true);
                    anyhow::ensure!(
                        managed == reports,
                        "{row}: wrong hook ownership: {commands:?}"
                    );
                    println!(
                        "{row}: waited; thread={thread:?}; argv/hooks={commands}",
                        commands = serde_json::to_string(&commands)?
                    );
                    capture.finish("completed")?;
                    Ok(())
                })
                .unwrap_or_else(|error| panic!("{row}: {error:#}"));
            }
        }
    }
}

#[test]
fn bare_codex_records_and_resumes_an_empty_chat_without_hooks() -> anyhow::Result<()> {
    use super::native_session::{launch_session, resume_session};

    let ledger = crate::journal::TestLedgerGuard::new();
    let _ambient = crate::test_ambient::EnvGuard::new();
    let home = ledger.home();
    providers(home);
    let binary = loopflow_test_support::lf_binary();
    let _environment = crate::test_ambient::EnvGuard::clear(&["LF_BIN", "PATH", "CODEX_HOME"]);
    std::env::set_var("LF_BIN", binary);
    std::env::set_var("CODEX_HOME", home.join(".codex"));
    std::env::set_var(
        "PATH",
        format!("{}:/usr/bin:/bin", home.join("bin").display()),
    );
    std::fs::write(home.join("empty-chat"), "")?;
    let cwd = tempfile::tempdir_in(home)?;
    crate::git::git_stdout(cwd.path(), &["init", "-q"])?;
    let config = AgentConfig {
        agent: crate::config::Agent::parse("codex")?,
        cwd: Some(cwd.path().into()),
        ..AgentConfig::default()
    };
    let outcome = launch_session(config, LaunchKind::Chat, Start::New, None, None, None)?;
    anyhow::ensure!(!outcome.failed(), "{:?}", outcome.status);
    let input = std::fs::read_to_string(home.join("launched"))?;
    let input = input.trim();
    let store = crate::store::open_sqlite(&home.join("loopflow.db"))?;
    let session = store.session_for_artifact(input)?.unwrap();
    let thread = store.session_thread(&session.id)?.unwrap();
    assert_eq!(
        store.input_provider_session(input)?.unwrap().agent_session,
        thread
    );
    resume_session(input, Some(&thread), None, LaunchKind::Chat)?;
    assert!(!home.join("native-turns.json").exists());
    let config: serde_json::Value =
        serde_json::from_slice(&std::fs::read(home.join("native-config.json"))?)?;
    assert_eq!(config["threadId"], thread.as_str());
    for line in std::fs::read_to_string(home.join("matrix-argv.jsonl"))?.lines() {
        let command: serde_json::Value = serde_json::from_str(line)?;
        assert_eq!(command["delivery"], false);
        let args = command["args"].as_array().unwrap();
        assert!(!args
            .iter()
            .any(|arg| arg.as_str().unwrap().starts_with("hooks=")));
        if args.iter().any(|arg| arg == "--remote") {
            assert_eq!(args.last().unwrap(), thread.as_str());
        }
    }
    Ok(())
}

#[test]
fn held_codex_with_a_saved_empty_thread_sends_its_first_prompt() {
    let ledger = crate::journal::TestLedgerGuard::new();
    let _ambient = crate::test_ambient::EnvGuard::new();
    let home = ledger.home();
    providers(home);
    let binary = loopflow_test_support::lf_binary();
    let _environment = crate::test_ambient::EnvGuard::clear(&["LF_BIN", "PATH", "CODEX_HOME"]);
    std::env::set_var("LF_BIN", binary);
    std::env::set_var(
        "PATH",
        format!("{}:/usr/bin:/bin", home.join("bin").display()),
    );
    let _server = loopflow_test_support::MachineServer::start(binary, home);
    std::fs::write(home.join("native-thread"), "saved-empty-thread").unwrap();
    crate::journal::with_runtime(
        home,
        &["lf".into(), "resume".into()],
        || -> anyhow::Result<()> {
            let capture = SessionRecorder::begin_at(
                home,
                SessionCaptureSpec {
                    harness: "codex".into(),
                    model: None,
                    surface: "tui".into(),
                    cwd: home.into(),
                    repo: None,
                    worktree: None,
                    skill: None,
                    subjects: vec![],
                    graph: SessionGraphMembership::Independent,
                    work: None,
                },
            )
            .map(LfProcessRuntime::new)?;
            capture.claim_session_attachment()?;
            let recording = Recording::from_runtime(&capture)?;
            let thread = "saved-empty-thread".into();
            crate::session_record::write_provider_session(&capture.artifact_dir(), &thread, None)?;
            let config = AgentConfig {
                agent: crate::config::Agent::parse("codex").unwrap(),
                cwd: Some(home.into()),
                task_prompt: "First prompt on the saved thread".into(),
                env: capture.environment(),
                ..crate::agent::AgentConfig::default()
            };
            let launch = Launch {
                harness: crate::harness::launcher(HarnessKind::Codex),
                config: &config,
                kind: LaunchKind::WorkSession,
                recording: &recording,
                start: Start::Resume { thread: &thread },
                context_file: None,
            };
            let outcome = super::native_session::run(
                &launch,
                config.cwd.as_deref().unwrap(),
                None,
                Some(&capture),
            )?;
            anyhow::ensure!(!outcome.failed(), "{:?}", outcome.status);
            let turns: serde_json::Value =
                serde_json::from_slice(&std::fs::read(home.join("native-turns.json"))?)?;
            assert_eq!(
                turns[0]["items"][0]["content"][0]["text"], config.task_prompt,
                "the first prompt must reach the saved thread"
            );
            assert_eq!(
                recording.store.session_thread(&recording.session)?,
                Some("saved-empty-thread".into())
            );
            capture.finish("completed")?;
            Ok(())
        },
    )
    .unwrap();
}

/// `/new` in the terminal continues the same `agy` under another
/// conversation: that one gets the context block, and it is the one the
/// Session keeps and the next launch reopens.
#[test]
fn antigravity_follows_the_conversation_a_person_switches_to() {
    let ledger = crate::journal::TestLedgerGuard::new();
    let _ambient = crate::test_ambient::EnvGuard::new();
    let home = ledger.home();
    providers(home);
    let binary = loopflow_test_support::lf_binary();
    let _environment = crate::test_ambient::EnvGuard::clear(&["LF_BIN", "PATH"]);
    std::env::set_var("LF_BIN", binary);
    std::env::set_var(
        "PATH",
        format!("{}:/usr/bin:/bin", home.join("bin").display()),
    );
    let _server = loopflow_test_support::MachineServer::start(binary, home);
    let directory = tempfile::tempdir_in(home).unwrap();
    let cwd = directory.path();
    crate::journal::with_runtime(
        home,
        &["lf".into(), "matrix".into()],
        || -> anyhow::Result<()> {
            let capture = SessionRecorder::begin_at(
                home,
                SessionCaptureSpec {
                    harness: "agy".into(),
                    model: None,
                    surface: "tui".into(),
                    cwd: cwd.into(),
                    repo: None,
                    worktree: None,
                    skill: None,
                    subjects: vec![],
                    graph: SessionGraphMembership::Independent,
                    work: None,
                },
            )
            .map(LfProcessRuntime::new)?;
            capture.claim_session_attachment()?;
            let recording = Recording::from_runtime(&capture)?;
            let mut config = AgentConfig {
                agent: crate::config::Agent::parse("agy").unwrap(),
                cwd: Some(cwd.into()),
                task_prompt: "say hi".into(),
                conversation_context: Some(crate::context_block::ContextDelivery {
                    capture_key: None,
                    identity: None,
                    repository: None,
                    repo: home.into(),
                    home: home.into(),
                    wave: None,
                    skill_file: None,
                    submitted_docs: None,
                    references: vec![],
                }),
                env: capture.environment(),
                ..crate::agent::AgentConfig::default()
            };
            config.env.insert("LF_BIN".into(), binary.into());
            let launch = Launch {
                config: &config,
                harness: crate::harness::launcher(HarnessKind::Antigravity),
                kind: LaunchKind::WorkSession,
                recording: &recording,
                start: Start::New,
                context_file: None,
            };
            std::fs::write(home.join("tui-new"), "a second thought")?;
            let outcome = super::native_session::run(
                &launch,
                config.cwd.as_deref().unwrap(),
                None,
                Some(&capture),
            )?;
            anyhow::ensure!(!outcome.failed(), "{:?}", outcome.status);
            let heard: serde_json::Value =
                serde_json::from_slice(&std::fs::read(home.join("tui-heard.json"))?)?;
            let second = heard[1]["conversation"].as_str().unwrap();
            assert_ne!(heard[0]["conversation"], heard[1]["conversation"]);
            for turn in [&heard[0], &heard[1]] {
                assert!(
                    turn["context"]
                        .as_str()
                        .is_some_and(|text| !text.is_empty()),
                    "each conversation starts with the context block: {heard}"
                );
            }
            assert_eq!(
                crate::session_record::read_provider_session(&capture.artifact_dir())?
                    .map(|session| session.agent_session),
                Some(second.into())
            );
            // `lf resume` reopens the thread the Session keeps.
            let kept = recording.store.session_thread(&recording.session)?;
            assert_eq!(kept, Some(second.into()));
            let reopened = launch.harness.open(
                &Launch {
                    start: Start::from_thread(kept.as_ref()),
                    ..launch
                },
                &LaunchContext::current(cwd),
            )?;
            let args: Vec<_> = reopened
                .launch
                .argv
                .iter()
                .skip(1)
                .map(String::as_str)
                .collect();
            let named = args.iter().position(|arg| *arg == "--conversation");
            assert_eq!(named.map(|at| args[at + 1]), Some(second), "{args:?}");
            capture.finish("completed")?;
            Ok(())
        },
    )
    .unwrap();
}

#[test]
fn native_limits_and_schemas_require_a_headless_run() {
    let home = tempfile::tempdir().unwrap();
    let recording = super::admit_for_test(home.path());
    for harness in HarnessKind::ALL {
        for (max_turns, output_schema) in [
            (Some(7), None),
            (None, Some(serde_json::json!({"type":"object"}))),
        ] {
            let config = AgentConfig {
                agent: crate::config::Agent::parse(harness.as_str()).unwrap(),
                max_turns,
                output_schema,
                ..crate::agent::AgentConfig::default()
            };
            let launch = Launch {
                config: &config,
                harness: crate::harness::launcher(harness),
                kind: LaunchKind::Batch,
                recording: &recording,
                start: Start::New,
                context_file: None,
            };
            let error = crate::harness::launcher(harness)
                .open(&launch, &LaunchContext::current(home.path()))
                .unwrap_err();
            assert!(
                error.to_string().contains("require a headless Run"),
                "{harness:?}: {error}"
            );
        }
    }
}
