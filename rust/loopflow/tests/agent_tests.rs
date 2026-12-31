mod support;

use std::collections::BTreeMap;
use std::fs;
use std::process::Command;
use std::time::Duration;

use loopflow_execution::agent::{
    run_agent, AgentConfig, AgentFailure, AgentFallbacks, ProcessConfig,
};
use loopflow_execution::config::Agent;
use loopflow_execution::error::CoreError;
use loopflow_execution::harness::LaunchKind;
use support::EnvGuard;
use tempfile::TempDir;

const HEADLESS: LaunchKind = LaunchKind::Batch;

fn claude_script(body: &str) -> String {
    r#"#!/usr/bin/python3
import json, os, sys, time
if sys.argv[1:3] == ['auth', 'status']:
    print(json.dumps({'loggedIn': True}))
    sys.exit(0)
if '--version' in sys.argv:
    print('fixture')
    sys.exit(0)
message = json.loads(sys.stdin.readline())
message['session_id'] = 'fixture-thread'
print(json.dumps(message), flush=True)
print(json.dumps({'type': 'system', 'subtype': 'init', 'session_id': 'fixture-thread'}), flush=True)
text = ''
failed = False
__BODY__
print(json.dumps({'type': 'assistant', 'message': {'content': [{'type': 'text', 'text': text}]}}), flush=True)
print(json.dumps({'type': 'result', 'uuid': 'fixture-result', 'session_id': 'fixture-thread', 'subtype': 'error_during_execution' if failed else 'success', 'is_error': failed, 'result': text}), flush=True)
for line in sys.stdin:
    pass
"#.replace("__BODY__", body)
}

fn base_launch() -> AgentConfig {
    AgentConfig {
        task_prompt: "prompt".to_string(),
        yolo: true,
        ..AgentConfig::new(Agent::parse("claude").unwrap())
    }
}

fn base_process() -> ProcessConfig {
    ProcessConfig {
        stream: false,
        ..Default::default()
    }
}

#[test]
fn claude_batch_reads_large_context_without_argv_limits() {
    let _env = EnvGuard::new(&[("claude", &claude_script(
        "open(os.environ['LF_TEST_INPUT'], 'w').write(message['message']['content'][0]['text'])\ntext = 'received'"
    ))]);
    let directory = TempDir::new().expect("input directory");
    let path = directory.path().join("input");
    let prompt = "Preserve the entire context — including newlines.\n".repeat(30_000);
    let launch = AgentConfig {
        task_prompt: prompt.clone(),
        env: BTreeMap::from([("LF_TEST_INPUT".into(), path.display().to_string())]),
        ..base_launch()
    };
    for stream in [false, true] {
        let process = ProcessConfig {
            stream,
            ..base_process()
        };
        let result = run_agent(&launch, &process, HEADLESS).expect("large context launch");
        assert_eq!(result.exit_code, 0);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), prompt);
    }
}

#[test]
fn library_launch_records_each_provider_under_its_invocation() {
    let _env = EnvGuard::new(&[("claude", &claude_script("text = str(os.getpid())"))]);
    let directory = TempDir::new().unwrap();
    let launch = AgentConfig {
        cwd: Some(directory.path().to_path_buf()),
        ..base_launch()
    };
    for _ in 0..2 {
        let result = run_agent(&launch, &base_process(), HEADLESS).unwrap();
        assert_eq!(result.exit_code, 0);
        let pid: u32 = result
            .stdout
            .trim()
            .parse()
            .unwrap_or_else(|error| panic!("{error}: fixture output {:?}", result.stdout));
        let store = loopflow_execution::store::open_sqlite(
            &loopflow_execution::store::database_path_from_env().unwrap(),
        )
        .unwrap();
        let rows = store.processes_since(0).unwrap();
        let agent = rows
            .iter()
            .filter_map(loopflow_execution::process::ProcessEntry::as_agent)
            .find(|row| row.pid == Some(pid))
            .unwrap();
        assert!(agent.os_started_at.is_some());
        assert!(agent.completed_at.is_some());
        assert!(agent.parent_lf_process_id.is_some());
        assert!(agent.agent_session_id.is_some());
    }
    let store = loopflow_execution::store::open_sqlite(
        &loopflow_execution::store::database_path_from_env().unwrap(),
    )
    .unwrap();
    // Each provider's row is the one a released reader joins; lf records
    // no row of its own.
    let rows = store.processes_since(0).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows.iter()
            .filter_map(loopflow_execution::process::ProcessEntry::as_agent)
            .count(),
        2
    );
}

#[test]
fn library_launch_reuses_the_enclosing_invocation() {
    let _env = EnvGuard::new(&[("claude", &claude_script("text = 'done'"))]);
    let directory = TempDir::new().unwrap();
    let launch = AgentConfig {
        cwd: Some(directory.path().to_path_buf()),
        ..base_launch()
    };
    loopflow_execution::journal::with_runtime(directory.path(), &["fixture".into()], || {
        for _ in 0..2 {
            let result = run_agent(&launch, &base_process(), HEADLESS)?;
            assert_eq!(result.exit_code, 0);
        }
        let store = loopflow_execution::store::open_sqlite(
            &loopflow_execution::store::database_path_from_env()?,
        )?;
        let rows = store.processes_since(0)?;
        let invocation = loopflow_execution::journal::current_lf_process_id().unwrap();
        let agents = rows
            .iter()
            .filter_map(loopflow_execution::process::ProcessEntry::as_agent)
            .collect::<Vec<_>>();
        assert_eq!(agents.len(), 2);
        for agent in agents {
            assert_eq!(agent.parent_lf_process_id.as_ref(), Some(&invocation));
            assert!(agent.completed_at.is_some());
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn launch_returns_exit_code() {
    let _env = EnvGuard::new(&[("claude", &claude_script("text = 'done'"))]);
    let result = run_agent(&base_launch(), &base_process(), HEADLESS).expect("launch");
    assert_eq!(result.exit_code, 0);
}

#[test]
fn launch_captures_stdout() {
    let _env = EnvGuard::new(&[("claude", &claude_script("text = 'hello'"))]);
    let result = run_agent(&base_launch(), &base_process(), HEADLESS).expect("launch");
    assert!(result.stdout.contains("hello"));
}

#[test]
fn launch_captures_stderr() {
    let _env = EnvGuard::new(&[(
        "claude",
        &claude_script("text = 'fixture error'; failed = True"),
    )]);
    let result = run_agent(&base_launch(), &base_process(), HEADLESS).expect("launch");
    assert!(result.stderr.contains("error"));
}

#[test]
fn model_unavailable_result_falls_through_or_stops_without_spending_quota() {
    let ordered = AgentFallbacks::Configured(vec![Agent::parse("claude:opus").unwrap()]);
    for (case, waits_out_refusals, fallbacks, expected_launches, stop) in [
        ("fallback", true, ordered.clone(), "fable\nopus\n", false),
        (
            "pinned",
            true,
            AgentFallbacks::Pinned(vec![]),
            "fable\n",
            true,
        ),
        ("exhausted", true, ordered.clone(), "fable\nopus\n", true),
        // A command outside a Graph step moves the same way.
        ("command", false, ordered, "fable\nopus\n", false),
    ] {
        let home = TempDir::new().unwrap();
        let script = claude_script(
            r#"model = sys.argv[sys.argv.index('--model') + 1]
with open(os.environ['LF_TEST_LAUNCHES'], 'a') as launches:
    launches.write(model + '\n')
failed = model == 'fable' or os.environ['LF_TEST_CASE'] == 'exhausted'
text = 'Fable 5 is currently unavailable. Switch to another model.' if failed else 'finished on ' + model"#,
        );
        let _env = EnvGuard::with_lf_home(&[("claude", &script)], home.path());
        let _directory = support::InDirectory::enter(home.path());
        let launches = home.path().join("launches");
        let launch = AgentConfig {
            agent: Agent::parse("claude:fable").unwrap(),
            fallbacks,
            cwd: Some(home.path().to_path_buf()),
            env: BTreeMap::from([
                ("LF_TEST_LAUNCHES".into(), launches.display().to_string()),
                ("LF_TEST_CASE".into(), case.into()),
            ]),
            ..base_launch()
        };
        let process = ProcessConfig {
            waits_out_refusals,
            ..base_process()
        };
        let result = run_agent(&launch, &process, HEADLESS).unwrap();
        assert_eq!(
            std::fs::read_to_string(launches).unwrap(),
            expected_launches
        );
        if stop {
            assert_ne!(result.exit_code, 0);
            assert_eq!(result.failure, Some(AgentFailure::ModelUnavailable));
            assert_eq!(
                result.stderr.contains("Pinned to"),
                case == "pinned",
                "{}",
                result.stderr
            );
        } else {
            assert_eq!(result.exit_code, 0, "{}", result.stderr);
            assert_eq!(result.stdout, "finished on opus");
            let database = loopflow_execution::store::database_path_from_env().unwrap();
            let history_path = loopflow_storage::history::history_path(&database);
            let history = rusqlite::Connection::open_with_flags(
                &history_path,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )
            .unwrap();
            let rows = history
                .prepare("SELECT routed_agent,fallback_reason FROM turns ORDER BY id")
                .unwrap()
                .query_map([], |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                    ))
                })
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap();
            assert_eq!(
                rows,
                [
                    (Some("claude:fable".into()), None),
                    (
                        Some("claude:fable".into()),
                        Some("provider_model_unavailable".into())
                    ),
                ]
            );
            let session: String = history
                .query_row("SELECT session_id FROM turns LIMIT 1", [], |row| row.get(0))
                .unwrap();
            drop(history);
            let store = loopflow_execution::store::open_sqlite(&database).unwrap();
            assert_eq!(
                store.session(&session).unwrap().unwrap().model.as_deref(),
                Some("opus")
            );
            std::fs::remove_file(history_path).unwrap();
            let view = loopflow_execution::ops::session::session_get(&store, &session, None)
                .unwrap()
                .unwrap();
            assert_eq!(view.routed_agent.as_deref(), Some("claude:fable"));
            assert_eq!(view.actual_agent.as_deref(), Some("claude:opus"));
            assert_eq!(
                view.fallback_reason.as_deref(),
                Some("provider_model_unavailable")
            );
        }
    }
}

#[test]
fn fable_exhaustion_falls_back_to_opus_for_preferred_skills_and_stops_for_pins() {
    const LIMIT: &str = "You've reached your Fable limit. Switch to another model to continue.";
    const EVENT: &str = "seven_day_fable";
    const CREDITS: &str = "Fable 5 requires usage credits. Switch to another model to continue.";
    let claude = support::claude_stand_in(&claude_script(
        r#"model = sys.argv[sys.argv.index('--model') + 1]
with open(os.path.join(os.environ['LF_HOME'], 'launches'), 'a') as launches:
    launches.write(model + '\n')
failed = model == 'fable'
text = os.environ['LF_TEST_REFUSAL'] if failed else 'finished on ' + model
if text == 'seven_day_fable':
    print(json.dumps({'type':'rate_limit_event', 'rate_limit_info':{'status':'rejected', 'rate_limit_type':text}}), flush=True)
    text = 'Rejected'
if not failed:
    keep_claude_turn(message, text, model=model)"#,
    ));
    let codex = support::codex_app_server_script(
        "finished on codex",
        r#"echo codex >> "$LF_HOME/launches""#,
    );
    let repo = loopflow_test_support::TestRepo::new();
    for skill in ["kickoff", "concept-review"] {
        repo.create_file(
            &format!(".lf/flows/run-{skill}.yaml"),
            &format!("- {skill}\n"),
        );
    }
    repo.stage_all();
    repo.commit("Exercise preferred skills in single-step flows");

    let check = |skill: &str, args: &[&str], config: &str, refusal: &str, next: Option<&str>| {
        let home = TempDir::new().unwrap();
        support::seed_store(home.path());
        let _env = EnvGuard::with_lf_home(&[("claude", &claude), ("codex", &codex)], home.path());
        fs::write(
            home.path().join("config.yaml"),
            format!("skill:\n  {skill}:\n    {config}\n"),
        )
        .unwrap();
        let run = |args: &[&str]| {
            Command::new(loopflow_test_support::lf_binary())
                .current_dir(repo.path())
                .env("LF_TEST_REFUSAL", refusal)
                .args(args)
                .output()
                .unwrap()
        };
        let output = run(args);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let context = format!("{args:?} {config} {refusal}\n{stdout}\n{stderr}");
        assert_eq!(output.status.success(), next.is_some(), "{context}");
        assert!(!stderr.contains("Waiting until"), "{context}");
        let launches = fs::read_to_string(home.path().join("launches")).unwrap();
        let Some(next) = next else {
            assert_eq!(launches, "fable\n", "{context}");
            assert!(
                stderr.contains("Pinned to `claude:fable` with no fallback"),
                "{context}"
            );
            return;
        };
        assert_eq!(launches, format!("fable\n{next}\n"), "{context}");
        assert!(stdout.contains(&format!("finished on {next}")), "{context}");
        let reason = match refusal {
            CREDITS => "provider_model_unavailable",
            _ => "provider_model_usage_limit",
        };
        let history = rusqlite::Connection::open(home.path().join("history.db")).unwrap();
        let (session, provider, model, routed, fallback) = history
            .query_row(
                "SELECT session_id, provider, model, routed_agent, fallback_reason
                 FROM turns ORDER BY id DESC LIMIT 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(routed, "claude:fable", "{context}");
        assert_eq!(fallback, reason, "{context}");
        if next == "codex" {
            assert_eq!(provider, "codex");
            return;
        }
        assert_eq!(provider, "claude");
        assert_eq!(model.as_deref(), Some("opus"), "{context}");
        assert!(stderr.contains("continuing on claude:opus"), "{context}");
        if refusal == LIMIT {
            assert!(
                stderr.contains(&format!("claude:fable: model usage limit (claude_result: {LIMIT}); continuing on claude:opus")),
                "{context}"
            );
        }
        let store =
            loopflow_execution::store::open_sqlite(&home.path().join("loopflow.db")).unwrap();
        let view = loopflow_execution::ops::session::session_get(&store, &session, None)
            .unwrap()
            .unwrap();
        assert_eq!(view.routed_agent.as_deref(), Some("claude:fable"));
        assert_eq!(view.actual_agent.as_deref(), Some("claude:opus"));
        assert_eq!(view.fallback_reason.as_deref(), Some(reason));
        let shown = run(&["session", "show", &session]);
        let text = String::from_utf8_lossy(&shown.stdout);
        assert!(
            shown.status.success()
                && text.contains(&format!(
                    "agent: claude:opus\nfallback: from claude:fable ({reason})"
                )),
            "{shown:?}"
        );
    };

    let prefer = "default_agent: claude:fable";
    for skill in ["kickoff", "concept-review"] {
        let flow = format!("run-{skill}");
        let batch = ["-b", skill];
        let step = ["flow", "run", &flow, "--batch"];
        for config in [prefer, &format!("{prefer}\nagents: [claude, codex]")] {
            check(skill, &batch, config, LIMIT, Some("opus"));
            check(skill, &step, config, EVENT, Some("opus"));
        }
    }
    let step = ["flow", "run", "run-concept-review", "--batch"];
    for (agents, next) in [
        ("claude:fable, claude:opus, codex", "opus"),
        ("claude:fable, codex", "codex"),
    ] {
        check(
            "concept-review",
            &step,
            &format!("{prefer}\n    agents: [{agents}]"),
            LIMIT,
            Some(next),
        );
    }
    let batch = ["-b", "kickoff"];
    check("kickoff", &batch, prefer, CREDITS, Some("opus"));
    check("kickoff", &batch, "agent: claude:fable", LIMIT, None);
    check(
        "kickoff",
        &["-b", "-a", "claude:fable", "kickoff"],
        prefer,
        EVENT,
        None,
    );
}

const PI_RPC: &str = concat!(
    "#!/usr/bin/python3 -I\n",
    include_str!("../../loopflow-execution/src/harness/testdata/pi_rpc.py")
);

fn pi_attempts(home: &std::path::Path) -> Vec<(String, String, bool)> {
    fs::read_to_string(home.join("pi-launches"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn pi_resumed_by_id_keeps_the_resolved_file_on_prompt_rejection() {
    let home = TempDir::new().unwrap();
    support::seed_store(home.path());
    let _env = EnvGuard::with_lf_home(&[("pi", PI_RPC)], home.path());
    let _directory = support::InDirectory::enter(home.path());
    let _pi = support::ambient::EnvGuard::clear(&["PI_CODING_AGENT_DIR"]);
    std::env::set_var("PI_CODING_AGENT_DIR", home.path());
    let id = "cac985ee-d62a-4ce9-abba-f3e66d053410";
    let project = home.path().join("sessions/--repo--");
    fs::create_dir_all(&project).unwrap();
    let file = project.join(format!("2026-11-17T07-26-34-224Z_{id}.jsonl"));
    fs::write(&file, format!("{{\"type\":\"session\",\"id\":\"{id}\"}}\n")).unwrap();
    fs::write("pi-launches", "").unwrap();
    fs::write(
        "pi-turn-0.jsonl",
        r#"{"type":"response","success":false,"error":"No API key found for anthropic."}"#,
    )
    .unwrap();
    let launch = AgentConfig {
        agent: Agent::parse("pi:anthropic/first").unwrap(),
        fallbacks: AgentFallbacks::Configured(vec![Agent::parse("pi:openai/good").unwrap()]),
        resume_token: Some(id.into()),
        cwd: Some(home.path().to_owned()),
        ..base_launch()
    };
    let result = run_agent(&launch, &base_process(), HEADLESS).unwrap();
    assert_eq!(result.exit_code, 0, "{}", result.stderr);
    assert_eq!(
        result.agent_session,
        Some(file.display().to_string().into())
    );
    let attempts = pi_attempts(home.path());
    assert_eq!(attempts.len(), 2);
    assert_eq!(attempts[1].0, "openai/good");
}

#[test]
fn pi_refusals_replay_the_original_task_and_record_the_move() {
    for (model, trace, next, reason) in [
        (
            "anthropic/first",
            include_str!("../../loopflow-harness/src/testdata/pi_usage_limit.jsonl"),
            "claude:fable",
            "provider_usage_limit",
        ),
        (
            "google/first",
            include_str!("../../loopflow-harness/src/testdata/pi_auth_error.jsonl"),
            "pi:openai/good",
            "provider_credential_invalidated",
        ),
        (
            "anthropic/first",
            r#"{"type":"response","success":false,"error":"No API key found for anthropic."}"#,
            "pi:openai/good",
            "provider_credential_invalidated",
        ),
        (
            "openai/bad",
            include_str!("../../loopflow-harness/src/testdata/pi_model_not_found.jsonl"),
            "pi:openai/good",
            "provider_model_unavailable",
        ),
        (
            "unknown-model",
            "",
            "pi:openai/good",
            "provider_model_unavailable",
        ),
    ] {
        let home = TempDir::new().unwrap();
        support::seed_store(home.path());
        let claude = claude_script("text = 'finished on Claude'");
        let _env = EnvGuard::with_lf_home(&[("pi", PI_RPC), ("claude", &claude)], home.path());
        let _directory = support::InDirectory::enter(home.path());
        fs::write("pi-launches", "").unwrap();
        if !trace.is_empty() {
            fs::write("pi-turn-0.jsonl", trace).unwrap();
        }
        let mut agents = vec![];
        if reason == "provider_credential_invalidated" {
            let upstream = model.split_once('/').unwrap().0;
            agents.push(Agent::parse(&format!("pi:{upstream}/skip")).unwrap());
        }
        agents.push(Agent::parse(next).unwrap());
        let launch = AgentConfig {
            agent: Agent::parse(&format!("pi:{model}")).unwrap(),
            fallbacks: AgentFallbacks::Configured(agents),
            cwd: Some(home.path().to_owned()),
            ..base_launch()
        };
        // Commands take the same route without the Graph's minute-long refusal waits.
        let result = run_agent(&launch, &base_process(), HEADLESS).unwrap();
        assert_eq!(result.exit_code, 0, "{model}: {}", result.stderr);
        if next == "claude:fable" {
            assert_eq!(result.stdout, "finished on Claude");
        } else {
            assert_eq!(result.stdout, "answer 1: prompt");
            assert_eq!(
                pi_attempts(home.path()).last().unwrap(),
                &("openai/good".into(), "prompt".into(), false)
            );
        }
        let history = rusqlite::Connection::open("history.db").unwrap();
        let route: (String, String) = history
            .query_row(
                "SELECT routed_agent, fallback_reason FROM turns ORDER BY id DESC LIMIT 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(route, (format!("pi:{model}"), reason.into()));
    }
}

#[test]
fn pi_answer_prose_and_unclassified_errors_never_move() {
    for (trace, expected) in [
        (
            include_str!("../../loopflow-harness/src/testdata/pi_prose_not_error.jsonl"),
            None,
        ),
        (
            r#"{"type":"message_end","message":{"role":"assistant","content":[],"stopReason":"error","errorMessage":"content_filter"}}
{"type":"agent_settled","aborted":false}"#,
            Some("content_filter"),
        ),
        (
            r#"{"type":"extension_error","error":"503 Service Unavailable"}"#,
            Some("503 Service Unavailable"),
        ),
    ] {
        let home = TempDir::new().unwrap();
        support::seed_store(home.path());
        let _env = EnvGuard::with_lf_home(&[("pi", PI_RPC)], home.path());
        let _directory = support::InDirectory::enter(home.path());
        fs::write("pi-launches", "").unwrap();
        fs::write("pi-turn-0.jsonl", trace).unwrap();
        let launch = AgentConfig {
            agent: Agent::parse("pi:fixture/first").unwrap(),
            fallbacks: AgentFallbacks::Configured(vec![Agent::parse("pi:fixture/second").unwrap()]),
            cwd: Some(home.path().to_owned()),
            ..base_launch()
        };
        let result = run_agent(&launch, &base_process(), HEADLESS).unwrap();
        assert_eq!(pi_attempts(home.path()).len(), 1);
        assert_eq!(result.failure, None);
        if let Some(error) = expected {
            assert_ne!(result.exit_code, 0);
            assert!(result.stderr.contains(error), "{}", result.stderr);
        } else {
            assert_eq!(result.exit_code, 0);
            assert_eq!(
                result.stdout,
                "You've hit your usage limit or 503 Service Unavailable"
            );
        }
    }
}

#[test]
fn pi_graph_records_a_missing_key_without_waiting() {
    let missing =
        r#"{"type":"response","success":false,"error":"No API key found for anthropic."}"#;
    check_pi_graph(&[missing], "provider_credential_invalidated");
}

#[test]
fn pi_graph_retries_transient_failures_then_moves_without_a_refusal() {
    let overloaded =
        include_str!("../../loopflow-harness/src/testdata/pi_transient_retry_exhausted.jsonl");
    let unavailable = r#"{"type":"message_end","message":{"role":"assistant","content":[],"stopReason":"error","errorMessage":"OpenAI API error (503): Service Unavailable"}}
{"type":"agent_settled","aborted":false}"#;
    check_pi_graph(
        &[overloaded, unavailable, "", overloaded, ""],
        "provider_transport",
    );
}

fn check_pi_graph(traces: &[&str], expected_reason: &str) {
    let home = TempDir::new().unwrap();
    support::seed_store(home.path());
    let claude = claude_script("text = 'finished on Claude'");
    let _env = EnvGuard::with_lf_home(&[("pi", PI_RPC), ("claude", &claude)], home.path());
    let repo = loopflow_test_support::TestRepo::new();
    repo.create_file(".lf/graphs/recover.yaml", "- recover-turn\n");
    repo.create_file(".lf/skills/recover-turn.md", "Finish the fixture turn.\n");
    repo.stage_all();
    repo.commit("Define Pi recovery Graph");
    fs::write(
        home.path().join("config.yaml"),
        "agents: [pi:anthropic/first, claude:fable]\n",
    )
    .unwrap();
    fs::write(home.path().join("pi-launches"), "").unwrap();
    for (index, trace) in traces.iter().enumerate() {
        fs::write(home.path().join(format!("pi-turn-{index}.jsonl")), trace).unwrap();
    }
    let output = Command::new(loopflow_test_support::lf_binary())
        .current_dir(repo.path())
        .args(["flow", "run", "recover", "--batch"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success() && stdout.contains("finished on Claude"),
        "{stdout}\n{stderr}"
    );
    let attempts = pi_attempts(home.path());
    assert_eq!(attempts.len(), traces.len());
    assert!(!attempts[0].1.is_empty() && !attempts[0].2);
    assert!(
        attempts.iter().all(|attempt| attempt == &attempts[0]),
        "{attempts:?}"
    );
    let history = rusqlite::Connection::open(home.path().join("history.db")).unwrap();
    let reason: String = history
        .query_row(
            "SELECT fallback_reason FROM turns ORDER BY id DESC LIMIT 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(reason, expected_reason);
    let db = rusqlite::Connection::open(home.path().join("loopflow.db")).unwrap();
    let mut query = db
        .prepare("SELECT reason, retry_at FROM agent_limit_recoveries WHERE provider='pi'")
        .unwrap();
    let mut rows = query.query([]).unwrap();
    if expected_reason == "provider_transport" {
        assert!(
            stderr.contains("provider transport after 4 retries"),
            "{stderr}"
        );
        assert!(rows.next().unwrap().is_none());
    } else {
        let row = rows.next().unwrap().expect("missing Pi refusal");
        let movement: String = row.get(0).unwrap();
        assert!(
            movement.contains("No API key found") && movement.ends_with("claude:fable"),
            "{movement}"
        );
        assert_eq!(row.get::<_, Option<i64>>(1).unwrap(), None);
    }
}

#[test]
fn codex_usage_limit_requires_a_provider_signal_before_moving() {
    // Codex's refusal from LOO-974. The apostrophe in the message is U+2019.
    const REFUSAL: &str = r#"{"message":"You\u2019ve hit your usage limit. Upgrade to Pro (https://chatgpt.com/explore/pro), visit https://chatgpt.com/settings/usage to purchase more credits or try again at 3:36 PM.","codexErrorInfo":"usageLimitExceeded","additionalDetails":null,"misalignment":null}"#;
    const UNTYPED: &str = r#"{"message":"quota exceeded","codexErrorInfo":null}"#;
    const UNAUTHORIZED: &str = r#"{"message":"stream disconnected before completion: HTTP 401","codexErrorInfo":{"responseStreamDisconnected":{"httpStatusCode":401}}}"#;
    for (error, used, moves) in [
        (REFUSAL, 2, true),
        (UNTYPED, 100, true),
        (UNTYPED, 2, false),
        (UNAUTHORIZED, 100, false),
    ] {
        let codex = support::codex_socket_script(
            &r#"#!/bin/sh
read -r initialize
echo '{"jsonrpc":"2.0","id":1,"result":{}}'
read -r initialized
read -r thread_start
echo '{"jsonrpc":"2.0","id":2,"result":{"thread":{"id":"0197f00d-aaaa-7000-8000-000000000001"}}}'
read -r turn_start
echo '{"jsonrpc":"2.0","id":3,"result":{"turn":{"id":"turn"}}}'
echo '{"jsonrpc":"2.0","method":"turn/started","params":{"threadId":"0197f00d-aaaa-7000-8000-000000000001","turn":{"id":"turn","status":"inProgress"}}}'
echo '{"jsonrpc":"2.0","method":"account/rateLimits/updated","params":{"rateLimits":{"primary":{"usedPercent":__USED__}}}}'
echo '{"jsonrpc":"2.0","method":"error","params":{"threadId":"0197f00d-aaaa-7000-8000-000000000001","turnId":"turn","error":__ERROR__,"willRetry":false}}'
echo '{"jsonrpc":"2.0","method":"turn/completed","params":{"threadId":"0197f00d-aaaa-7000-8000-000000000001","turn":{"id":"turn","status":"failed","error":__ERROR__}}}'
if [ -n "$LF_TEST_CODEX_STDIO" ]; then exit 0; fi
while read -r line; do :; done
"#
            .replace("__ERROR__", error)
            .replace("__USED__", &used.to_string()),
        );
        let home = TempDir::new().unwrap();
        let claude = claude_script("text = 'finished on claude'");
        let _env = EnvGuard::with_lf_home(&[("codex", &codex), ("claude", &claude)], home.path());
        let _directory = support::InDirectory::enter(home.path());
        let launch = AgentConfig {
            agent: Agent::parse("codex:gpt-6.2-astra").unwrap(),
            fallbacks: AgentFallbacks::Configured(vec![Agent::parse("claude:fable").unwrap()]),
            cwd: Some(home.path().to_path_buf()),
            ..base_launch()
        };
        let process = ProcessConfig {
            waits_out_refusals: false,
            ..base_process()
        };
        let result = run_agent(&launch, &process, HEADLESS).unwrap();
        if moves {
            assert_eq!(result.exit_code, 0, "{}", result.stderr);
            assert_eq!(result.stdout, "finished on claude");
        } else {
            assert_ne!(
                result.exit_code, 0,
                "unexpected fallback: {}",
                result.stdout
            );
            assert_eq!(result.failure, None, "{}", result.stderr);
            assert!(result.stderr.contains(if used == 100 {
                "HTTP 401"
            } else {
                "quota exceeded"
            }));
        }
    }
}

#[test]
fn codex_startup_retries_disconnected_initialize() {
    check_codex_startup("initialize", "disconnect");
}

#[test]
fn codex_startup_retries_disconnected_thread_start() {
    check_codex_startup("thread/start", "disconnect");
}

#[test]
fn codex_startup_retries_disconnected_thread_resume() {
    check_codex_startup("thread/resume", "disconnect");
}

#[test]
fn codex_startup_stops_after_initialize_rejection() {
    check_codex_startup("initialize", "reject");
}

#[test]
fn codex_startup_stops_after_thread_start_rejection() {
    check_codex_startup("thread/start", "reject");
}

#[test]
fn codex_startup_stops_after_thread_resume_rejection() {
    check_codex_startup("thread/resume", "reject");
}

fn check_codex_startup(method: &str, failure: &str) {
    const THREAD: &str = "0197f00d-aaaa-7000-8000-000000000001";
    let codex = support::codex_socket_script(
        &r#"#!/bin/sh
# Fail the selected RPC once and verify its app-server is gone on retry.
startup_rpc() {
    echo "$1" >> "$LF_HOME/startup-requests"
    if [ "$1" != "$LF_TEST_RPC" ]; then return; fi
    if [ -e "$LF_HOME/failed-pid" ]; then
        if kill -0 "$(cat "$LF_HOME/failed-pid")" 2>/dev/null; then
            echo '{"jsonrpc":"2.0","id":'"$2"',"error":{"message":"previous app-server still alive"}}'
            exit 1
        fi
        return
    fi
    echo "$PPID" > "$LF_HOME/failed-pid"
    case "$LF_TEST_FAILURE" in
        disconnect) exit 0 ;;
        reject) echo '{"jsonrpc":"2.0","id":'"$2"',"error":{"code":-32600,"message":"stream disconnected after invalid arguments, token=fixture-credential"}}' ;;
    esac
    while read -r line; do :; done
    exit 0
}
read -r initialize
startup_rpc initialize 1
echo '{"jsonrpc":"2.0","id":1,"result":{}}'
read -r initialized
read -r thread_request
case "$thread_request" in
    *'"method":"thread/resume"'*)
        case "$thread_request" in
            *'"threadId":"__THREAD__"'*) method=thread/resume ;;
            *) exit 1 ;;
        esac ;;
    *'"method":"thread/start"'*) method=thread/start ;;
    *) exit 1 ;;
esac
startup_rpc "$method" 2
echo '{"jsonrpc":"2.0","id":2,"result":{"thread":{"id":"__THREAD__"}}}'
read -r turn_start
echo '{"jsonrpc":"2.0","id":3,"result":{"turn":{"id":"turn"}}}'
echo '{"jsonrpc":"2.0","method":"turn/started","params":{"threadId":"__THREAD__","turn":{"id":"turn","status":"inProgress"}}}'
if [ "$method" = thread/start ] && [ "$LF_TEST_RPC" = thread/resume ]; then
    # An interrupted turn makes the next attempt resume an admitted thread.
    exit 0
fi
echo '{"jsonrpc":"2.0","method":"item/agentMessage/delta","params":{"threadId":"__THREAD__","turnId":"turn","itemId":"message","delta":"finished on Codex"}}'
echo '{"jsonrpc":"2.0","method":"turn/completed","params":{"threadId":"__THREAD__","turn":{"id":"turn","status":"completed"}}}'
while read -r line; do :; done
"#
        .replace("__THREAD__", THREAD),
    );
    let claude = claude_script("text = 'unexpected fallback'");
    let home = TempDir::new().unwrap();
    support::seed_store(home.path());
    let _env = EnvGuard::with_lf_home(&[("codex", &codex), ("claude", &claude)], home.path());
    let _directory = support::InDirectory::enter(home.path());
    let launch = AgentConfig {
        agent: Agent::parse("codex").unwrap(),
        fallbacks: AgentFallbacks::Configured(vec![Agent::parse("claude").unwrap()]),
        cwd: Some(home.path().to_path_buf()),
        env: BTreeMap::from([
            ("LF_TEST_RPC".into(), method.into()),
            ("LF_TEST_FAILURE".into(), failure.into()),
        ]),
        ..base_launch()
    };
    let result = run_agent(&launch, &base_process(), HEADLESS);
    let mut expected_requests = match method {
        "initialize" => vec!["initialize"],
        "thread/start" => vec!["initialize", "thread/start"],
        "thread/resume" => vec!["initialize", "thread/start", "initialize", "thread/resume"],
        _ => unreachable!(),
    };
    if failure == "reject" {
        let expected = format!(
            "codex {method} rejected: stream disconnected after invalid arguments, token=[redacted]"
        );
        assert!(
            matches!(&result, Err(CoreError::ExecutionFailed(message)) if message == &expected),
            "{method} {failure}: {result:?}"
        );
    } else {
        let result = result.unwrap_or_else(|error| panic!("{method} {failure}: {error}"));
        assert_eq!(result.exit_code, 0, "{method} {failure}: {}", result.stderr);
        assert_eq!(result.stdout, "finished on Codex");
        expected_requests.extend([
            "initialize",
            if method == "thread/resume" {
                method
            } else {
                "thread/start"
            },
        ]);
    }
    assert_eq!(
        fs::read_to_string(home.path().join("startup-requests"))
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        expected_requests,
        "{method} {failure}"
    );
}

#[test]
fn codex_graph_recovers_from_codex_disconnect_without_recording_a_usage_refusal() {
    check_codex_graph_recovery(
        "recovers",
        1,
        "finished on Codex",
        "codex_disconnected: codex app-server disconnected",
        None,
    );
}

#[test]
fn codex_graph_persistent_disconnect_moves_after_retries_without_recording_a_usage_refusal() {
    check_codex_graph_recovery(
        "persistent",
        4,
        "finished on Claude",
        "provider_transport: stream disconnected before completion",
        Some("provider transport after 4 retries"),
    );
}

fn check_codex_graph_recovery(
    case: &str,
    retries: usize,
    answer: &str,
    evidence: &str,
    move_line: Option<&str>,
) {
    let codex = support::codex_socket_script(
        r#"#!/bin/sh
read -r initialize
echo '{"jsonrpc":"2.0","id":1,"result":{}}'
read -r initialized
read -r thread_request
case "$thread_request" in
    *'"thread/start"'*) method=start ;;
    *'"thread/resume"'*) method=resume ;;
    *) exit 1 ;;
esac
echo '{"jsonrpc":"2.0","id":2,"result":{"thread":{"id":"0197f00d-aaaa-7000-8000-000000000001"}}}'
read -r turn_start
printf 'codex %s\n' "$method" >> "$LF_HOME/launches"
turn=$(awk 'END {print NR}' "$LF_HOME/launches")
printf '{"jsonrpc":"2.0","id":3,"result":{"turn":{"id":"%s"}}}\n' "$turn"
printf '{"jsonrpc":"2.0","method":"turn/started","params":{"threadId":"0197f00d-aaaa-7000-8000-000000000001","turn":{"id":"%s","status":"inProgress"}}}\n' "$turn"
if [ -e "$LF_HOME/persistent" ]; then
    # The last server disappears without completing its turn. No later Codex
    # resume will settle it once the Graph moves to Claude.
    if [ "$turn" = 5 ]; then exit 0; fi
    printf '{"jsonrpc":"2.0","method":"turn/completed","params":{"threadId":"0197f00d-aaaa-7000-8000-000000000001","turn":{"id":"%s","status":"failed","error":{"message":"stream disconnected before completion","codexErrorInfo":{"responseStreamDisconnected":{"httpStatusCode":null}}}}}}\n' "$turn"
elif [ "$method" = start ]; then
    exit 0
else
    printf '{"jsonrpc":"2.0","method":"item/agentMessage/delta","params":{"threadId":"0197f00d-aaaa-7000-8000-000000000001","turnId":"%s","itemId":"message","delta":"finished on Codex"}}\n' "$turn"
    printf '{"jsonrpc":"2.0","method":"turn/completed","params":{"threadId":"0197f00d-aaaa-7000-8000-000000000001","turn":{"id":"%s","status":"completed"}}}\n' "$turn"
fi
while read -r line; do :; done
"#,
    );
    let claude = claude_script(
        "with open(os.path.join(os.environ['LF_HOME'], 'launches'), 'a') as launches:\n    launches.write('claude\\n')\ntext = 'finished on Claude'",
    );
    let home = TempDir::new().unwrap();
    support::seed_store(home.path());
    let _env = EnvGuard::with_lf_home(&[("codex", &codex), ("claude", &claude)], home.path());
    let repo = loopflow_test_support::TestRepo::new();
    repo.create_file(".lf/graphs/recover.yaml", "- recover-turn\n");
    repo.create_file(".lf/skills/recover-turn.md", "Finish the fixture turn.\n");
    repo.stage_all();
    repo.commit("Define the recovery fixture Graph");
    fs::write(
        home.path().join("config.yaml"),
        "agents: [codex:gpt-6.2-astra, claude:fable]\n",
    )
    .unwrap();
    fs::write(home.path().join(case), "").unwrap();

    let output = Command::new(loopflow_test_support::lf_binary())
        .current_dir(repo.path())
        .args(["flow", "run", "recover", "--batch"])
        .env_remove("RUST_LOG")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{case}: {stdout}\n{stderr}");
    assert!(stdout.contains(answer), "{case}: {stdout}\n{stderr}");
    let move_evidence = "codex_disconnected: codex app-server disconnected";
    let mut launches = format!("codex start\n{}", "codex resume\n".repeat(retries));
    if let Some(move_line) = move_line {
        launches.push_str("claude\n");
        assert!(
            stderr.contains(&format!(
                "codex:gpt-6.2-astra: {move_line} ({move_evidence}); continuing on claude:fable"
            )),
            "{stderr}"
        );
    } else {
        assert!(!stderr.contains("continuing on"), "{stderr}");
    }
    assert_eq!(
        fs::read_to_string(home.path().join("launches")).unwrap(),
        launches
    );
    assert!(!stderr.contains("provider usage limit"), "{stderr}");

    let log = fs::read_to_string(home.path().join("logs/lf.log")).unwrap();
    let retry_lines = log
        .lines()
        .filter(|line| line.contains("retrying the same agent"));
    let mut attempts = 0;
    for line in retry_lines {
        assert!(line.contains("agent=codex:gpt-6.2-astra"), "{line}");
        assert!(
            line.contains("failure=provider transport") && line.contains(evidence),
            "{line}"
        );
        attempts += 1;
    }
    assert_eq!(attempts, retries, "{log}");
    if move_line.is_some() {
        let moved = log
            .lines()
            .find(|line| line.contains("moving to the next agent"));
        assert!(
            moved.is_some_and(|line| {
                line.contains(move_evidence) && line.contains("next=claude:fable")
            }),
            "{log}"
        );
    }
    if case == "persistent" {
        let history = rusqlite::Connection::open(home.path().join("history.db")).unwrap();
        let status: Option<String> = history
            .query_row(
                "SELECT status FROM turns WHERE provider = 'codex' AND provider_turn = '5'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(status.as_deref(), Some("interrupted"));
    }
    let store = loopflow_execution::store::open_sqlite(&home.path().join("loopflow.db")).unwrap();
    let refusal = store.unanswered_refusal("codex").unwrap();
    assert!(refusal.is_none(), "{refusal:?}");
}

#[test]
fn launch_scopes_process_environment_to_child() {
    let _env = EnvGuard::new(&[(
        "claude",
        &claude_script("text = os.environ['LF_TEST_SCOPED_ENV']"),
    )]);
    let launch = AgentConfig {
        env: BTreeMap::from([("LF_TEST_SCOPED_ENV".to_string(), "owned".to_string())]),
        ..base_launch()
    };

    let result =
        run_agent(&launch, &base_process(), HEADLESS).expect("launch with scoped environment");

    assert_eq!(result.stdout, "owned");
}

#[test]
fn launch_nonzero_exit() {
    let _env = EnvGuard::new(&[("claude", &claude_script("sys.exit(7)"))]);
    let result = run_agent(&base_launch(), &base_process(), HEADLESS).expect("launch");
    assert_ne!(result.exit_code, 0);
}

#[test]
fn launch_missing_binary_returns_error() {
    let _env = EnvGuard::new_isolated(&[]);
    let result = run_agent(&base_launch(), &base_process(), HEADLESS);
    assert!(matches!(
        result,
        Err(CoreError::IoError(_)) | Err(CoreError::ExecutionFailed(_))
    ));
}

#[test]
fn launch_with_cwd() {
    let _env = EnvGuard::new(&[("claude", &claude_script("text = os.getcwd()"))]);
    let cwd = TempDir::new().expect("cwd");
    let mut launch = base_launch();
    launch.cwd = Some(cwd.path().to_path_buf());
    let result = run_agent(&launch, &base_process(), HEADLESS).expect("launch");
    assert!(result.stdout.contains(&cwd.path().display().to_string()));
}

#[test]
fn launch_streaming_mode() {
    let _env = EnvGuard::new(&[("claude", &claude_script("text = 'first\\nsecond'"))]);
    let process = ProcessConfig {
        stream: true,
        ..Default::default()
    };
    let result = run_agent(&base_launch(), &process, HEADLESS).expect("launch");
    assert!(result.stdout.contains("first"));
    assert!(result.stdout.contains("second"));
}

#[test]
fn launch_batch_times_out() {
    let _env = EnvGuard::new(&[("claude", &claude_script("time.sleep(2); text = 'late'"))]);
    let process = ProcessConfig {
        stream: false,
        timeout: Some(Duration::from_millis(100)),
        ..Default::default()
    };

    let result = run_agent(&base_launch(), &process, HEADLESS);
    assert!(
        matches!(result, Err(CoreError::ExecutionFailed(ref message)) if message.contains("timed out")),
        "expected timeout error, got: {result:?}"
    );
}

#[test]
fn launch_streaming_times_out() {
    let _env = EnvGuard::new(&[("claude", &claude_script("time.sleep(2); text = 'late'"))]);
    let process = ProcessConfig {
        stream: true,
        timeout: Some(Duration::from_millis(100)),
        ..Default::default()
    };

    let result = run_agent(&base_launch(), &process, HEADLESS);
    assert!(
        matches!(result, Err(CoreError::ExecutionFailed(ref message)) if message.contains("timed out")),
        "expected timeout error, got: {result:?}"
    );
}
