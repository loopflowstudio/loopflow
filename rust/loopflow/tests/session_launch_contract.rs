//! Public launch and continuation contract, with providers recording their real process inputs.
#![cfg(unix)]
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use loopflow_test_support::{MachineServer, TestRepo};
use serde_json::Value;

/// A Claude stand-in that counts its dispatches and reports a `rejected`
/// rate limit before each result; `refused` also fails the turn.
fn rate_limited_fixture(refused: bool) -> Fixture {
    let fixture = Fixture::new("claude:opus");
    let provider = fixture.home.path().join("bin/claude");
    let mut source = fs::read_to_string(&provider).unwrap().replace(
        "    message = json.loads(sys.stdin.readline())",
        "    with open(os.environ['HOME']+'/dispatches', 'a') as out:\n        out.write((args[args.index('--model')+1] if '--model' in args else 'claude') + '\\n')\n    message = json.loads(sys.stdin.readline())",
    ).replace(
        "    print(json.dumps({'type':'result'",
        "    print(json.dumps({'type':'rate_limit_event','rate_limit_info':{'status':'rejected','rate_limit_type':'five_hour'}}), flush=True)\n    print(json.dumps({'type':'result'",
    );
    if refused {
        source = source.replace(
            "'subtype':'success','result':'done'",
            "'subtype':'error_during_execution','is_error':True,'result':\"You've hit your limit.\\nResets 3pm (America/Los_Angeles).\"",
        );
    }
    fs::write(provider, source).unwrap();
    fixture
}

impl Fixture {
    fn record_codex_turn(&self) {
        let script = support::codex_app_server_script("done", "")
            .replace(
                "read -r thread_start",
                "read -r thread_start\nprintf '%s' \"$thread_start\" > \"$HOME/received.json\"",
            )
            .replace(
                "read -r turn_start",
                "read -r turn_start\nprintf '%s' \"$turn_start\" > \"$HOME/turn.json\"",
            );
        fs::write(self.home.path().join("bin/codex"), script).unwrap();
    }

    fn dispatches(&self) -> String {
        fs::read_to_string(self.home.path().join("dispatches")).unwrap()
    }
}

#[test]
fn a_graph_step_refused_on_its_pinned_agent_shows_the_message_and_waits() {
    let fixture = rate_limited_fixture(true);
    fixture.repo.create_file(".lf/skills/probe.md", "probe");
    fixture
        .repo
        .create_file(".lf/graphs/refusal-probe.yaml", "- probe\n");
    // The real waits are minutes long: read until the wait is announced, then
    // stop the run. Its schedule and final stop are unit-tested.
    let mut child = fixture
        .command()
        .args(["-b", "-a", "claude:opus", "flow", "run", "refusal-probe"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .unwrap();
    let stderr = std::io::BufReader::new(child.stderr.take().unwrap());
    let (lines, announced) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        use std::io::BufRead;
        for line in stderr.lines().map_while(Result::ok) {
            if lines.send(line).is_err() {
                return;
            }
        }
    });
    let mut stderr = String::new();
    while !stderr.contains("before trying again") {
        let line = announced
            .recv_timeout(std::time::Duration::from_secs(60))
            .unwrap_or_else(|_| panic!("no usage-limit wait was announced: {stderr}"));
        stderr.push_str(&line);
        stderr.push('\n');
    }
    // The Graph and its step share the process group started above.
    let group = i32::try_from(child.id()).unwrap();
    Command::new("/bin/kill")
        .args(["-TERM", "--", &format!("-{group}")])
        .status()
        .unwrap();
    child.wait().unwrap();

    assert!(stderr.contains("You've hit your limit."), "{stderr}");
    assert!(
        stderr.contains("Resets 3pm (America/Los_Angeles)."),
        "{stderr}"
    );
    assert!(stderr.contains("Waiting until "), "{stderr}");
    // It waits before a second dispatch, never instead of the first.
    assert_eq!(fixture.dispatches(), "opus\n");
}

#[test]
fn exhausted_advice_respects_pin_session_and_unpinned_order() {
    let fixture = rate_limited_fixture(true);
    fixture.run(&["-i", ":", "create history"]);
    let session = fixture.session();
    let configure = |agents: &str| {
        fixture.repo.create_file(
            ".lf/config.yaml",
            &format!("agents: [{agents}]\ndiff: false\ndiff_files: false\npaste: false\n"),
        );
    };
    let refused = |args: &[&str], models: &str| {
        fs::write(fixture.home.path().join("dispatches"), "").unwrap();
        let output = fixture.command().arg("-b").args(args).output().unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(1), "{stderr}");
        assert!(stderr.contains("You've hit your limit."), "{stderr}");
        assert!(!stderr.contains("Waiting until "), "{stderr}");
        assert_eq!(fixture.dispatches(), models, "{stderr}");
        stderr
    };
    configure("codex:gpt-6.2-sol, codex:gpt-6.2-astra, claude:haiku");
    for (pin, models, expected) in [
        (
            "claude",
            "claude\nopus\nsonnet\nhaiku\n",
            "pinned provider `claude` after claude, claude:opus, claude:sonnet, claude:haiku",
        ),
        (
            "claude:opus",
            "opus\n",
            "Pinned to `claude:opus` with no fallback",
        ),
    ] {
        let stderr = refused(&["-a", pin, ":", "Continue"], models);
        assert!(stderr.contains(expected), "{stderr}");
        assert!(stderr.contains("`-a codex`"), "{stderr}");
        assert!(stderr.contains("remove the `-a`/`agent` pin"), "{stderr}");
        assert!(!stderr.contains("add another agent"), "{stderr}");
    }

    let stderr = refused(&["steer", &session, "Continue"], "opus\n");
    assert!(
        stderr.contains("This Session does not fall back through `agents`"),
        "{stderr}"
    );
    assert!(
        stderr.contains(&format!("lf session restart {session} -a codex")),
        "{stderr}"
    );
    assert!(!stderr.contains("add another agent"), "{stderr}");

    for (agents, models) in [
        // The same models as the bare pin above, chosen through preferences.
        ("claude", "claude\nopus\nsonnet\nhaiku\n"),
        ("claude:opus", "opus\n"),
    ] {
        configure(agents);
        let stderr = refused(&[":", "Continue"], models);
        assert!(stderr.contains("add another agent to `agents`"), "{stderr}");
        assert!(
            !stderr.contains("Pinned to") && !stderr.contains("pinned provider"),
            "{stderr}"
        );
    }
}

#[test]
fn a_turn_the_provider_finishes_succeeds_despite_a_rejected_rate_limit_event() {
    let fixture = rate_limited_fixture(false);
    let output = fixture
        .command()
        .args(["-b", "-a", "claude:opus", ":", "say done"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    success(&output);
    assert_eq!(fixture.dispatches(), "opus\n");
}

struct Fixture {
    /// Task and Wave launches start their agent only once it answers.
    server: Option<MachineServer>,
    repo: TestRepo,
    home: tempfile::TempDir,
}

impl Fixture {
    fn new(provider: &str) -> Self {
        let home = tempfile::tempdir().unwrap();
        let machine = home.path().join("machine");
        support::seed_store(&machine);
        let repo = TestRepo::new();
        fs::create_dir(home.path().join("bin")).unwrap();
        repo.create_file(
            ".lf/config.yaml",
            &format!("agent: {provider}\ndiff: false\ndiff_files: false\npaste: false\n"),
        );
        for harness in ["claude", "codex", "opencode", "agy"] {
            let script = home.path().join("bin").join(harness);
            let source = match harness {
                "opencode" => include_str!("../../loopflow-execution/tests/support/opencode_cli.py")
                    .replace("__WAIT__", "False"),
                "agy" => include_str!("../../loopflow-execution/tests/support/agy_cli.py").into(),
                _ => r#"#!/usr/bin/python3
import json, os, sys, runpy
from pathlib import Path
args = sys.argv[1:]
if '--version' in args:
    print('fixture'); sys.exit(0)
if '--dangerously-bypass-hook-trust' in args:
    sys.exit(2)
# The launch's login probe; `HOME/signed-out` models a Machine with no login
# of its own, which a forwarded Claude setup token signs in for the run.
signed_out = os.path.exists(os.environ['HOME']+'/signed-out') and not os.environ.get('CLAUDE_CODE_OAUTH_TOKEN')
if args[:2] == ['auth', 'status']:
    print(json.dumps({'loggedIn': not signed_out})); sys.exit(1 if signed_out else 0)
if args[:2] == ['login', 'status']:
    print('Not logged in' if signed_out else 'Logged in using ChatGPT'); sys.exit(1 if signed_out else 0)
record = {'args': args, 'cwd': os.getcwd(), 'opencode': os.environ.get('OPENCODE_CONFIG_CONTENT'), 'participant': os.environ.get('LF_USER_NAME'), 'account': os.environ.get('LF_PROVIDER_ACCOUNT_ID'), 'codex_home': os.environ.get('CODEX_HOME'), 'forwarded': os.environ.get('DEPLOY_TOKEN')}
if os.path.basename(sys.argv[0]) in ('claude','codex'):
    provider = os.path.basename(sys.argv[0])
    native = os.environ['CLAUDE_CONFIG_DIR' if provider == 'claude' else 'CODEX_HOME']
    auth = native + ('/.credentials.json' if provider == 'claude' else '/auth.json')
    record['native_auth'] = json.load(open(auth)) if os.path.isfile(auth) else None

if '--append-system-prompt-file' in args:
    record['context'] = open(args[args.index('--append-system-prompt-file')+1]).read()
stream = '--input-format' in args
failure = Path.home() / 'fail-start'
if failure.exists():
    mode = failure.read_text()
    failure.unlink()
    if mode == 'hook':
        import subprocess
        settings = json.loads(Path(args[args.index('--settings')+1]).read_text())
        hook = settings['hooks']['SessionStart'][0]['hooks'][0]['command']
        event = dict(session_id=args[args.index('--session-id')+1], hook_event_name='SessionStart', source='startup')
        subprocess.run(hook, shell=True, input=json.dumps(event).encode(), check=True)
    sys.exit('abandoned launch')
if stream:
    message = json.loads(sys.stdin.readline())
    record['input'] = message
elif os.path.basename(sys.argv[0]) == 'claude':
    if '--session-id' in args:
        project = Path(native) / 'projects' / 'fixture'
        project.mkdir(parents=True, exist_ok=True)
        (project / (args[args.index('--session-id')+1] + '.jsonl')).write_text('{}\n')
    # Resume opens history with no seed; a held terminal keeps stdin open.
    record['input'] = '' if '--resume' in args else sys.stdin.read()
with open(os.environ['HOME']+'/received.json.tmp', 'w') as out:
    json.dump(record, out)
os.replace(os.environ['HOME']+'/received.json.tmp', os.environ['HOME']+'/received.json')
if stream:
    token = args[args.index('--resume')+1] if '--resume' in args else os.urandom(16).hex()
    project = Path(native) / 'projects' / 'fixture'
    project.mkdir(parents=True, exist_ok=True)
    transcript = project / (token + '.jsonl')
    if '--resume' in args and not transcript.exists():
        sys.exit('No conversation found')
    transcript.write_text('{}\n')
    print(json.dumps({'type':'system','subtype':'init','session_id':token}), flush=True)
    message['session_id'] = token
    print(json.dumps(message), flush=True)
    print(json.dumps({'type':'result','session_id':token,'subtype':'success','result':'done'}), flush=True)
elif os.path.basename(sys.argv[0]) == 'codex':
    sys.path.insert(0, SUPPORT_DIRECTORY)
    runpy.run_path(SUPPORT_DIRECTORY+'/native_codex.py', run_name='__main__')
"#.replace("SUPPORT_DIRECTORY", &serde_json::to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../loopflow-execution/tests/support")).unwrap())
            };
            fs::write(&script, source).unwrap();
            fs::set_permissions(script, fs::Permissions::from_mode(0o755)).unwrap();
        }
        Self {
            server: Some(MachineServer::start_with_env(
                env!("CARGO_BIN_EXE_lf"),
                &machine,
                &fixture_path(home.path()),
                &[
                    ("HOME", home.path().as_os_str()),
                    ("CLAUDE_CONFIG_DIR", home.path().join(".claude").as_os_str()),
                    ("CODEX_HOME", home.path().join(".codex").as_os_str()),
                ],
            )),
            repo,
            home,
        }
    }

    fn command(&self) -> Command {
        self.command_at(Path::new(env!("CARGO_BIN_EXE_lf")))
    }

    fn command_at(&self, entry: &Path) -> Command {
        let mut command = Command::new(entry);
        command
            .env_clear()
            .env("HOME", self.home.path())
            .env("PATH", fixture_path(self.home.path()))
            .env("LF_HOME", self.home.path().join("machine"))
            .env("LF_BIN", entry)
            .env("CLAUDE_CONFIG_DIR", self.home.path().join(".claude"))
            .env("CODEX_HOME", self.home.path().join(".codex"))
            .env("LF_USER_NAME", "Session Fixture")
            .stdin(Stdio::null())
            .current_dir(self.repo.path());
        command
    }

    fn workspace_id(&self, path: &Path) -> String {
        let output = self
            .command()
            .args(["wt", "ls", "--json"])
            .output()
            .unwrap();
        success(&output);
        let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
        reply["workspaces"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["path"] == path.to_str().unwrap())
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    fn run(&self, args: &[&str]) -> Value {
        let output = self.command().args(args).output().unwrap();
        success(&output);
        self.received()
    }

    fn received(&self) -> Value {
        let mut received: Value =
            serde_json::from_slice(&fs::read(self.home.path().join("received.json")).unwrap())
                .unwrap();
        let machine = self.home.path().join("machine");
        if let Ok(params) = fs::read(machine.join("native-config.json")) {
            received["params"] = serde_json::from_slice(&params).unwrap();
            received["server"] = serde_json::from_slice(
                &fs::read(machine.join("native-server-config.json")).unwrap(),
            )
            .unwrap();
            received["turns"] =
                serde_json::from_slice(&fs::read(machine.join("native-turns.json")).unwrap())
                    .unwrap();
            received["token"] = fs::read_to_string(machine.join("native-thread"))
                .unwrap()
                .into();
        }
        received
    }

    fn session(&self) -> String {
        let db = rusqlite::Connection::open(self.home.path().join("machine/loopflow.db")).unwrap();
        db.query_row(
            "SELECT id FROM agent_sessions ORDER BY created_at DESC LIMIT 1",
            [],
            |row| row.get(0),
        )
        .unwrap()
    }

    fn create_wave(&self) {
        let store =
            loopflow_execution::store::open_sqlite(&self.home.path().join("machine/loopflow.db"))
                .unwrap();
        loopflow_execution::work::wave::bootstrap::upsert_wave(
            &store,
            &loopflow_execution::work::wave::Wave::new(
                loopflow_model::id::WaveId::new(),
                "fixture".into(),
                loopflow_execution::repository::discover(self.repo.path())
                    .unwrap()
                    .to_string(),
            ),
        )
        .unwrap();
    }

    fn settings(&self, provider: &str, yolo: bool, chrome: bool) {
        self.repo.create_file(".lf/config.yaml", &format!("agent: {provider}\nyolo: {yolo}\nchrome: {chrome}\ndiff: false\ndiff_files: false\npaste: false\n"));
    }
}

fn fixture_path(home: &Path) -> String {
    format!("{}:/usr/bin:/bin", home.join("bin").display())
}

/// Each OpenCode launch's private stderr log, found where it is retained.
fn files_named(dir: &Path, file: &str) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(files_named(&path, file));
        } else if path.file_name().is_some_and(|name| name == file) {
            found.push(path);
        }
    }
    found
}

/// The Machine's store, with Session history attached as `history` and turns as `usage`.
fn machine_db(home: &Path) -> rusqlite::Connection {
    let store = home.join("machine/loopflow.db");
    let db = rusqlite::Connection::open(&store).unwrap();
    db.execute(
        "ATTACH ?1 AS history",
        [loopflow_storage::history::history_path(&store)
            .to_string_lossy()
            .as_ref()],
    )
    .unwrap();
    db.execute(
        "ATTACH ?1 AS usage",
        [loopflow_storage::history::history_path(&store)
            .to_string_lossy()
            .as_ref()],
    )
    .unwrap();
    db
}

fn success(output: &Output) {
    assert!(
        output.status.success(),
        "{}\n{}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
fn args(value: &Value) -> Vec<&str> {
    value["args"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect()
}
fn pair(value: &Value, flag: &str, expected: &str) {
    assert!(
        args(value).windows(2).any(|p| p == [flag, expected]),
        "{value}"
    );
}
fn bypass(value: &Value, provider: &str, enabled: bool) {
    match provider {
        "claude" => assert_eq!(
            args(value).contains(&"--dangerously-skip-permissions"),
            enabled,
            "{value}"
        ),
        "codex" => {
            if enabled {
                assert_eq!(value["params"]["sandbox"], "danger-full-access", "{value}");
            } else {
                assert!(value["params"].get("sandbox").is_none(), "{value}");
            }
            assert_eq!(
                value["params"]["approvalPolicy"],
                // Unset leaves the person's own Codex configuration in charge.
                if enabled {
                    Value::from("never")
                } else {
                    Value::Null
                },
                "{value}"
            );
            assert!(!args(value).contains(&"--dangerously-bypass-approvals-and-sandbox"));
        }
        "opencode" => {
            let config = &value["server"];
            assert_eq!(
                config["permissions"][0]["effect"].as_str() == Some("allow"),
                enabled,
                "{value}"
            );
        }
        _ => unreachable!(),
    }
}

#[test]
fn opencode_diagnostics_stay_off_the_terminal_on_launch_and_resume() {
    let fixture = Fixture::new("opencode");
    fs::write(
        fixture.home.path().join("bin/opencode"),
        include_str!("../../loopflow-execution/tests/support/opencode_cli.py").replace("__WAIT__", "False")
            .replace("    _record_launch()\n    if False:", r#"    _record_launch()
    mode = 'resume' if (HOME / 'opened').exists() else 'launch'
    (HOME / 'opened').touch()
    os.write(1, b'native composer\n')
    for attempt in range(3):
        os.write(2, f'level=ERROR message="stream error" mode={mode} attempt={attempt} error="Model access is disabled"\n'.encode())
    subprocess.run(['/bin/sh', '-c', 'printf "background diagnostic\\n" >&2'], check=True)
    os.write(2, b'non-UTF8: \xff\x1b[2Junterminated')
    if False:"#),
    )
    .unwrap();

    let first = fixture
        .command()
        .args(["-i", ":", "launch"])
        .output()
        .unwrap();
    let session = fixture.session();
    let resumed = fixture
        .command()
        .args(["session", "resume", &session])
        .output()
        .unwrap();
    for (output, mode) in [(&first, "launch"), (&resumed, "resume")] {
        success(output);
        assert_eq!(output.stdout, b"native composer\n");
        let stderr = String::from_utf8(output.stderr.clone()).unwrap();
        assert!(!stderr.contains("stream error"), "{stderr}");
        assert!(!stderr.contains("background diagnostic"), "{stderr}");
        assert!(!stderr.contains("diagnostics:"), "{stderr}");
        let logs = files_named(fixture.home.path(), "opencode.stderr.log");
        assert_eq!(logs.len(), 1, "{logs:?}");
        let path = &logs[0];
        let log = fs::read(path).unwrap();
        let text = String::from_utf8_lossy(&log);
        for attempt in 0..3 {
            assert!(
                text.contains(&format!("mode={mode} attempt={attempt}")),
                "{text}"
            );
        }
        assert!(text.contains("Model access is disabled"));
        assert!(text.contains("background diagnostic"));
        assert!(log.ends_with(b"non-UTF8: \xff\x1b[2Junterminated"));
        assert_eq!(
            fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    assert_eq!(fixture.session(), session);
}

#[test]
fn opencode_startup_failure_reports_its_exit_and_keeps_diagnostics() {
    let fixture = Fixture::new("opencode");
    fs::write(
        fixture.home.path().join("bin/opencode"),
        "#!/bin/sh\nprintf 'startup failure without a session\\n' >&2\nexit 23\n",
    )
    .unwrap();
    let output = fixture
        .command()
        .args(["-i", ":", "launch"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("opencode exited with 23."), "{stderr}");
    assert_eq!(fixture.threads(&fixture.session()).0, None);
    let logs = files_named(fixture.home.path(), "opencode.stderr.log");
    assert_eq!(logs.len(), 1, "{logs:?}");
    assert_eq!(
        fs::read(&logs[0]).unwrap(),
        b"startup failure without a session\n"
    );
}

#[test]
fn terminal_launch_and_resume_use_current_policy_and_preserve_native_identity() {
    for provider in ["claude", "codex", "opencode"] {
        let fixture = Fixture::new(provider);
        fs::write(
            fixture.home.path().join("machine/config.yaml"),
            "user:\n  name: Session Fixture\n",
        )
        .unwrap();
        fixture.settings(provider, true, true);
        if provider != "opencode" {
            let native = fixture.home.path().join(format!(".{provider}"));
            fs::create_dir_all(&native).unwrap();
            let file = if provider == "claude" {
                ".credentials.json"
            } else {
                "auth.json"
            };
            fs::write(native.join(file), br#"{"fixture_login":"A"}"#).unwrap();
            let machine = fixture.home.path().join("machine");
            let saved = machine.join(format!("accounts/{provider}/retired"));
            fs::create_dir_all(&saved).unwrap();
            fs::write(saved.join(file), br#"{"fixture_login":"B"}"#).unwrap();
            rusqlite::Connection::open(machine.join("loopflow.db")).unwrap().execute(
                "INSERT INTO provider_accounts(provider,account_id,home,credential_state,cooldown_until,created_at,updated_at) VALUES(?1,'retired',?2,'missing',4000000000,1,1)",
                rusqlite::params![provider,saved.to_str().unwrap()]).unwrap();
        }
        let session = (provider == "codex").then(|| {
            crate::support::prepare_native_conversation(
                &fixture.home.path().join("machine/loopflow.db"),
                fixture.repo.path(),
                "codex",
                None,
                "--- keep spaces and 雪",
            )
        });
        let launch = match &session {
            Some(session) => vec!["-i", "resume", session],
            None => vec!["-i", ":", "--", "--- keep spaces and 雪"],
        };
        let first = fixture.run(&launch);
        bypass(&first, provider, true);
        if provider != "opencode" {
            assert_eq!(first["native_auth"]["fixture_login"], "A");
        }
        assert_eq!(
            Path::new(first["cwd"].as_str().unwrap())
                .canonicalize()
                .unwrap(),
            fixture.repo.path().canonicalize().unwrap()
        );
        match provider {
            "claude" => assert!(first["input"]
                .as_str()
                .unwrap()
                .contains("--- keep spaces and 雪")),
            "codex" => assert!(first["turns"][0]
                .to_string()
                .contains("--- keep spaces and 雪")),
            _ => assert!(args(&first)
                .iter()
                .any(|arg| arg.contains("--- keep spaces and 雪"))),
        }
        assert_eq!(first["participant"], "Session Fixture");
        let token = if provider == "claude" {
            let a = args(&first);
            a[a.iter().position(|a| *a == "--session-id").unwrap() + 1].to_string()
        } else if provider == "opencode" {
            args(&first)[args(&first)
                .iter()
                .position(|arg| *arg == "--session")
                .unwrap()
                + 1]
            .to_owned()
        } else {
            first["token"].as_str().unwrap().to_string()
        };
        if provider == "claude" {
            assert!(args(&first).contains(&"--chrome"));
        }
        let session = fixture.session();
        let current_model = if provider == "opencode" {
            "opencode/current-model"
        } else {
            "current-model"
        };
        fixture.settings(&format!("{provider}:{current_model}"), false, false);
        let resumed = fixture.run(&["session", "resume", &session]);
        bypass(&resumed, provider, false);
        if provider != "opencode" {
            assert_eq!(resumed["native_auth"]["fixture_login"], "A");
            assert!(resumed["account"].is_null());
        }
        assert!(args(&resumed).contains(&token.as_str()));
        assert!(!args(&resumed)
            .iter()
            .any(|arg| arg.contains("--- keep spaces")));
        assert!(!args(&resumed).contains(&"--session-id"));
        if provider == "codex" {
            assert_eq!(resumed["params"]["model"], "current-model");
            assert_eq!(resumed["turns"].as_array().unwrap().len(), 2);
            assert!(!resumed["turns"][1].to_string().contains("--- keep spaces"));
        } else if provider == "opencode" {
            assert!(!args(&resumed).contains(&"--model"));
        } else {
            pair(&resumed, "--model", "current-model");
        }
        if provider == "claude" {
            assert!(args(&resumed).contains(&"--no-chrome"));
            assert_eq!(first["context"], resumed["context"]);
        }
        assert_eq!(fixture.session(), session);
    }
}

#[test]
fn headless_launch_and_graph_keep_current_options() {
    let fixture = Fixture::new("claude:sonnet");
    fixture
        .repo
        .create_file(".lf/skills/probe.md", "INITIAL_SKILL_ONLY");
    fixture.settings("claude:sonnet", true, true);
    fixture.repo.stage_all();
    fixture.repo.commit("Define the probe skill");
    fixture.create_wave();
    let first = fixture.run(&["-b", "--work", "fixture", "probe", "first turn"]);
    pair(&first, "--input-format", "stream-json");
    assert!(first["input"].to_string().contains("INITIAL_SKILL_ONLY"));
    fixture.settings("claude:haiku", false, true);
    fixture
        .repo
        .create_file(".lf/graphs/launch-probe.yaml", "- probe\n");
    fixture.repo.stage_all();
    fixture.repo.commit("Define the probe Graph");
    let flowed = fixture.run(&["--verbose", "--yolo", "flow", "run", "launch-probe"]);
    bypass(&flowed, "claude", true);
    assert!(args(&flowed).contains(&"--chrome"));
}

#[test]
fn retired_root_context_preview_does_not_start_a_provider() {
    let fixture = Fixture::new("claude");
    let output = fixture
        .command()
        .args(["--context", ":", "preview"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(!fixture.home.path().join("received.json").exists());
}

#[test]
fn captured_step_sends_frozen_input_and_schema_to_the_headless_provider() {
    let fixture = Fixture::new("claude:sonnet");
    let source = ".claude/skills/probe/SKILL.md";
    fixture.repo.create_file(source, "CATALOG_BODY");
    fixture.repo.stage_all();
    fixture.repo.commit("Define the current catalog skill");
    let capture = fixture.home.path().join("skill input.json");
    fs::write(
        &capture,
        serde_json::to_vec(&serde_json::json!({
            "skill": {
                "name": "probe",
                "content": "CAPTURED_BODY",
                "source": {"dialect": "claude", "path": fixture.repo.path().join(source)},
            },
            "arguments": "CAPTURED_ARGUMENTS",
        }))
        .unwrap(),
    )
    .unwrap();
    let received = fixture.run(&[
        "__step",
        "--skill-input",
        capture.to_str().unwrap(),
        "--output-schema",
        r#"{"type":"object"}"#,
        "--",
        "-b",
        "skill",
        "run",
        "probe",
    ]);
    let plugin = args(&received)
        .windows(2)
        .find(|pair| pair[0] == "--plugin-dir")
        .expect("the frozen native skill is materialized as a plugin")[1];
    let body = fs::read_to_string(Path::new(plugin).join("skills/invoke/SKILL.md")).unwrap();
    assert!(body.contains("CAPTURED_BODY"), "{body}");
    assert!(!body.contains("CATALOG_BODY"), "{body}");
    assert!(received["input"].to_string().contains("CAPTURED_ARGUMENTS"));
    pair(&received, "--input-format", "stream-json");
    pair(&received, "--json-schema", r#"{"type":"object"}"#);
    bypass(&received, "claude", true);
}

#[test]
fn invalid_captured_step_does_not_start_a_provider() {
    let fixture = Fixture::new("claude");
    fixture.repo.create_file(".lf/skills/probe.md", "probe");
    let missing = fixture.home.path().join("missing.json");
    for (flags, error) in [
        (["--skill-input", missing.to_str().unwrap()], "No such file"),
        (["--output-schema", "{"], "invalid value"),
    ] {
        let output = fixture
            .command()
            .arg("__step")
            .args(flags)
            .args(["--", "-b", "skill", "run", "probe"])
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(error),
            "{output:?}"
        );
        assert!(!fixture.home.path().join("received.json").exists());
    }
    let output = fixture
        .command()
        .args([
            "__step",
            "--output-schema",
            "{}",
            "--",
            "-i",
            "skill",
            "run",
            "probe",
        ])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("require a headless Run"));
    assert!(!fixture.home.path().join("received.json").exists());

    fixture.run(&["-i", ":", "create history"]);
    let session = fixture.session();
    fs::remove_file(fixture.home.path().join("received.json")).unwrap();
    let output = fixture
        .command()
        .args([
            "__step",
            "--output-schema",
            "{}",
            "--",
            "session",
            "resume",
            &session,
        ])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("lf -b steer"));
    assert!(!fixture.home.path().join("received.json").exists());
    assert_eq!(fixture.session(), session);
}

#[test]
fn machine_dispatch_resolves_destination_policy_and_forwards_launch_and_resume_overrides() {
    let local = Fixture::new("codex:local-model");
    let remote = Fixture::new("claude:remote-model");
    local.settings("codex:local-model", true, true);
    let remote_auth = remote.home.path().join(".claude");
    fs::create_dir_all(&remote_auth).unwrap();
    fs::write(
        remote_auth.join(".credentials.json"),
        br#"{"fixture_login":"remote-A"}"#,
    )
    .unwrap();

    remote.settings("claude:remote-model", false, false);
    let remote_bin = remote.home.path().join(".local/bin");
    fs::create_dir_all(&remote_bin).unwrap();
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_lf"), remote_bin.join("lf")).unwrap();
    for provider in ["claude", "codex", "opencode"] {
        std::os::unix::fs::symlink(
            remote.home.path().join("bin").join(provider),
            remote_bin.join(provider),
        )
        .unwrap();
    }
    let environment = serde_json::json!({
        "HOME": remote.home.path(),
        "LF_HOME": remote.home.path().join("machine"),
        "LF_BIN": env!("CARGO_BIN_EXE_lf"),
        "PATH": format!("{}:/usr/bin:/bin", remote.home.path().join("bin").display()),
        "CLAUDE_CONFIG_DIR": remote.home.path().join(".claude"),
        "CODEX_HOME": remote.home.path().join(".codex"),
    });
    let ssh = local.home.path().join("bin/ssh");
    fs::write(
        &ssh,
        format!(
            "#!/usr/bin/python3\nimport os, sys\nassert 'credentials' not in sys.argv[-1], 'unexpected credential transfer'\nos.chdir({cwd})\nos.execve('/bin/bash', ['bash', '-c', sys.argv[-1]], {environment})\n",
            cwd = serde_json::to_string(remote.repo.path()).unwrap(),
        ),
    )
    .unwrap();
    fs::set_permissions(ssh, fs::Permissions::from_mode(0o755)).unwrap();
    success(
        &local
            .command()
            .args(["machine", "add", "fixture"])
            .output()
            .unwrap(),
    );
    let dispatch = |arguments: &[&str]| {
        success(
            &local
                .command()
                .args(["--machine", "fixture", "--cwd"])
                .arg(remote.repo.path())
                .args(arguments)
                .output()
                .unwrap(),
        );
        assert!(!local.home.path().join("received.json").exists());
        remote.received()
    };
    let first = dispatch(&["-i", ":", "destination defaults"]);
    bypass(&first, "claude", false);
    assert_eq!(first["native_auth"]["fixture_login"], "remote-A");
    pair(&first, "--model", "remote-model");
    assert!(args(&first).contains(&"--no-chrome"));
    assert_eq!(
        Path::new(first["cwd"].as_str().unwrap())
            .canonicalize()
            .unwrap(),
        remote.repo.path().canonicalize().unwrap()
    );
    let arguments = args(&first);
    let native = arguments[arguments
        .iter()
        .position(|arg| *arg == "--session-id")
        .unwrap()
        + 1];
    let session = remote.session();
    let resumed = dispatch(&["session", "resume", &session]);
    bypass(&resumed, "claude", false);
    assert_eq!(resumed["native_auth"]["fixture_login"], "remote-A");
    pair(&resumed, "--resume", native);
    pair(&resumed, "--model", "remote-model");
    assert!(args(&resumed).contains(&"--no-chrome"));
    let explicit = dispatch(&[
        "--yolo",
        "-a",
        "claude:haiku",
        "session",
        "resume",
        &session,
    ]);
    bypass(&explicit, "claude", true);
    pair(&explicit, "--resume", native);
    pair(&explicit, "--model", "haiku");
    assert!(args(&explicit).contains(&"--no-chrome"));
    assert_eq!(remote.session(), session);
}

/// `remote` as the Machine `fixture` of `local`, behind a stand-in `ssh` that
/// logs its argv; returns the log.
fn remote_machine(local: &Fixture, remote: &Fixture) -> std::path::PathBuf {
    let remote_bin = remote.home.path().join(".local/bin");
    fs::create_dir_all(&remote_bin).unwrap();
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_lf"), remote_bin.join("lf")).unwrap();
    let environment = serde_json::json!({
        "HOME": remote.home.path(),
        "LF_HOME": remote.home.path().join("machine"),
        "LF_BIN": env!("CARGO_BIN_EXE_lf"),
        "PATH": format!("{}:/usr/bin:/bin", remote.home.path().join("bin").display()),
        "CLAUDE_CONFIG_DIR": remote.home.path().join(".claude"),
        "CODEX_HOME": remote.home.path().join(".codex"),
    });
    let argv_log = local.home.path().join("ssh-argv");
    let ssh = local.home.path().join("bin/ssh");
    fs::write(
        &ssh,
        format!(
            "#!/usr/bin/python3\nimport json, os, sys\nopen({log}, 'a').write(json.dumps(sys.argv) + '\\n')\nos.chdir({cwd})\nos.execve('/bin/bash', ['bash', '-c', sys.argv[-1]], {environment})\n",
            log = serde_json::to_string(&argv_log).unwrap(),
            cwd = serde_json::to_string(remote.repo.path()).unwrap(),
        ),
    )
    .unwrap();
    fs::set_permissions(ssh, fs::Permissions::from_mode(0o755)).unwrap();
    success(
        &local
            .command()
            .args(["machine", "add", "fixture"])
            .output()
            .unwrap(),
    );
    argv_log
}

/// Per-run secrets `forward` names reach a remote launch by name only: never
/// in argv, logs or either store.
#[test]
fn forwarded_secrets_reach_a_remote_launch_only_by_name() {
    const TOKEN: &str = "fixture-deploy-token-secret";
    const AUTH: &str = r#"{"refresh_token":"fixture-auth-json-secret"}"#;
    let local = Fixture::new("claude:opus");
    let remote = Fixture::new("claude:opus");
    fs::write(
        local.home.path().join("machine/config.yaml"),
        "forward:\n  env: [DEPLOY_TOKEN]\n  files: [~/.config/deploy/auth.json]\n",
    )
    .unwrap();
    fs::create_dir_all(local.home.path().join(".config/deploy")).unwrap();
    fs::write(local.home.path().join(".config/deploy/auth.json"), AUTH).unwrap();
    let argv_log = remote_machine(&local, &remote);
    let launch = |token: Option<&str>| {
        let mut command = local.command();
        if let Some(token) = token {
            command.env("DEPLOY_TOKEN", token);
        }
        command
            .args(["--machine", "fixture", "-b", ":", "say done"])
            .output()
            .unwrap()
    };

    // An environment file a failed launch never read is swept by the next delivery.
    let stale = remote.home.path().join(".lf/forward/unread");
    fs::create_dir_all(stale.parent().unwrap()).unwrap();
    fs::write(&stale, "export DEPLOY_TOKEN=old\n").unwrap();
    fs::File::options()
        .write(true)
        .open(&stale)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(3600))
        .unwrap();
    let output = launch(Some(TOKEN));
    success(&output);
    assert_eq!(remote.received()["forwarded"], TOKEN);
    let copied = remote.home.path().join(".config/deploy/auth.json");
    assert_eq!(fs::read_to_string(&copied).unwrap(), AUTH);
    assert_eq!(
        fs::metadata(&copied).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        fs::metadata(copied.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    // The forwarded environment's transient file is gone once the launch read it.
    assert_eq!(
        fs::read_dir(remote.home.path().join(".lf/forward"))
            .unwrap()
            .count(),
        0
    );
    let mut seen = vec![
        fs::read(&argv_log).unwrap(),
        output.stdout.clone(),
        output.stderr.clone(),
    ];
    for fixture in [&local, &remote] {
        for file in files_named(&fixture.home.path().join("machine"), "loopflow.db")
            .into_iter()
            .chain(files_named(
                &fixture.home.path().join("machine"),
                "loopflow.db-wal",
            ))
            .chain(files_named(&fixture.home.path().join("machine"), "lf.log"))
        {
            seen.push(fs::read(file).unwrap());
        }
    }
    for bytes in &seen {
        let text = String::from_utf8_lossy(bytes);
        assert!(!text.contains(TOKEN), "a forwarded value leaked: {text}");
        assert!(
            !text.contains("fixture-auth-json-secret"),
            "a file leaked: {text}"
        );
    }

    // A destination already holding the same file says nothing about it.
    let output = launch(Some(TOKEN));
    success(&output);
    assert!(
        !String::from_utf8_lossy(&output.stderr).contains("keeps its own"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    // A destination with its own login keeps it.
    fs::write(&copied, "destination login").unwrap();
    let output = launch(Some(TOKEN));
    success(&output);
    assert_eq!(fs::read_to_string(&copied).unwrap(), "destination login");
    assert!(String::from_utf8_lossy(&output.stderr)
        .contains("keeps its own ~/.config/deploy/auth.json"));

    // A named value this Machine cannot supply stops before anything reaches SSH.
    fs::remove_file(&argv_log).unwrap();
    let output = launch(None);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("forward.env names DEPLOY_TOKEN"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!argv_log.exists());

    // A command that launches no agent carries nothing, so it needs no value.
    let output = local
        .command()
        .args(["--machine", "fixture", "machine", "id", "--json"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains("forward.env"), "{stderr}");
    assert!(argv_log.exists(), "{stderr}");
}

/// A Machine whose client reports no login refuses the launch before any agent
/// starts, naming the command that signs it in where the person reads it.
#[test]
fn a_signed_out_machine_refuses_the_launch_with_the_command_that_signs_it_in() {
    let local = Fixture::new("codex");
    let remote = Fixture::new("codex");
    remote_machine(&local, &remote);
    fs::write(remote.home.path().join("signed-out"), "").unwrap();
    let output = local
        .command()
        .args(["--machine", "fixture", "-b", "-a", "codex", ":", "say done"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(
        stderr.contains("fixture has no Codex login; run `lf machine auth login codex fixture`"),
        "{stderr}"
    );
    assert!(!remote.home.path().join("received.json").exists());

    // Claude on another Machine is the forwarded token; with it, the launch goes ahead.
    let config = local.home.path().join("machine/config.yaml");
    let registered = fs::read_to_string(&config).unwrap();
    fs::write(
        &config,
        format!("{registered}forward:\n  env: [CLAUDE_CODE_OAUTH_TOKEN]\n"),
    )
    .unwrap();
    let claude = |token: &str| {
        local
            .command()
            .env("CLAUDE_CODE_OAUTH_TOKEN", token)
            .args([
                "--machine",
                "fixture",
                "-b",
                "-a",
                "claude",
                ":",
                "say done",
            ])
            .output()
            .unwrap()
    };
    // Named but with no value here, Claude reads signed out there.
    let output = claude("");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(
        stderr.contains(
            "fixture has no Claude login; launch where CLAUDE_CODE_OAUTH_TOKEN has a value \
             (`doppler secrets set CLAUDE_CODE_OAUTH_TOKEN`, or run under `doppler run`) \
             and `forward.env` names it (`lf set --global forward.env`)"
        ),
        "{stderr}"
    );
    assert!(!remote.home.path().join("received.json").exists());
    success(&claude("fixture-setup-token"));
    fs::remove_file(remote.home.path().join("received.json")).unwrap();

    // A missing Claude token is Claude's login, so Codex launches still run.
    fs::remove_file(remote.home.path().join("signed-out")).unwrap();
    success(
        &local
            .command()
            .env("CLAUDE_CODE_OAUTH_TOKEN", "")
            .args(["--machine", "fixture", "-b", "-a", "codex", ":", "say done"])
            .output()
            .unwrap(),
    );
    fs::write(&config, registered).unwrap();

    // Here, the same check names this Machine's own sign-in.
    fs::write(local.home.path().join("signed-out"), "").unwrap();
    let output = local
        .command()
        .args(["-b", "-a", "codex", ":", "say done"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(
        stderr.contains("This Machine has no Codex login; run `lf machine auth login codex`"),
        "{stderr}"
    );
    assert!(!local.home.path().join("received.json").exists());

    // Signed in, the launch goes ahead.
    fs::remove_file(local.home.path().join("signed-out")).unwrap();
    success(
        &local
            .command()
            .args(["-b", "-a", "codex", ":", "say done"])
            .output()
            .unwrap(),
    );
}

#[path = "support/mod.rs"]
mod support;

#[test]
fn task_conversation_preparation_is_passive_and_connect_uses_shared_launch_settings() {
    let fixture = Fixture::new("claude:sonnet");
    let _env = support::EnvGuard::with_lf_home(&[], &fixture.home.path().join("machine"));
    fixture.settings("claude:sonnet", true, true);
    let base = String::from_utf8(
        Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(fixture.repo.path())
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let registered = support::register_task_without_pr(
        &fixture.home.path().join("machine"),
        fixture.repo.path(),
        "main",
        base.trim(),
    );
    let unrelated = TestRepo::new();
    let output = fixture
        .command()
        .current_dir(unrelated.path())
        .args([
            "session",
            "resume",
            "--task",
            registered.task.id.as_str(),
            "--prepare",
            "--json",
        ])
        .output()
        .unwrap();
    success(&output);
    let prepared: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(!fixture.home.path().join("received.json").exists());
    let id = prepared["id"].as_str().unwrap();
    let preview = fixture
        .command()
        .args(["session", "resume", id, "--prepare", "--json"])
        .output()
        .unwrap();
    success(&preview);
    assert!(!fixture.home.path().join("received.json").exists());
    // A newer conversation in the same checkout must not displace the primary.
    fixture.run(&["-i", ":", "another conversation"]);
    let explicit = fixture
        .command()
        .current_dir(unrelated.path())
        .args([
            "--work",
            registered.task.id.as_str(),
            "resume",
            "--prepare",
            "--json",
        ])
        .output()
        .unwrap();
    success(&explicit);
    assert_eq!(
        serde_json::from_slice::<Value>(&explicit.stdout).unwrap()["id"],
        id
    );
    fixture.repo.create_file(
        ".lf/config.yaml",
        "agents: [claude:sonnet, codex]\nyolo: true\nchrome: true\ndiff: false\ndiff_files: false\npaste: false\n",
    );
    let first = fixture.run(&["resume"]);
    bypass(&first, "claude", true);
    assert!(args(&first).contains(&"--chrome"));
    let native = args(&first)[args(&first)
        .iter()
        .position(|a| *a == "--session-id")
        .unwrap()
        + 1]
    .to_owned();
    fixture.settings("claude:haiku", false, false);
    let resumed = fixture.run(&["resume"]);
    bypass(&resumed, "claude", false);
    pair(&resumed, "--resume", &native);
    pair(&resumed, "--model", "sonnet");
    assert!(args(&resumed).contains(&"--no-chrome"));
}

#[test]
fn a_reopened_antigravity_task_hears_repository_direction_once() {
    let fixture = Fixture::new("agy");
    let home = fixture.home.path();
    let machine = home.join("machine");
    let _env = support::EnvGuard::with_lf_home(&[], &machine);
    let task = support::register_task_without_pr(
        &machine,
        fixture.repo.path(),
        "main",
        &fixture.repo.head_sha(),
    );
    let resume = ["resume", "--task", task.task.id.as_str()];
    let heard = || -> Vec<Value> {
        serde_json::from_slice(&fs::read(home.join("tui-heard.json")).unwrap()).unwrap()
    };
    fixture.run(&resume);
    let first = heard();
    assert_eq!(first.len(), 1);
    let session = fixture.session();

    let repo = fixture.command().arg("repo").output().unwrap();
    success(&repo);
    let repo = String::from_utf8(repo.stdout).unwrap();
    success(
        &fixture
            .command()
            .args(["--work", repo.trim(), "steer", "REOPEN_DIRECTION"])
            .output()
            .unwrap(),
    );
    let resumed = fixture.run(&resume);
    pair(
        &resumed,
        "--conversation",
        first[0]["conversation"].as_str().unwrap(),
    );
    let turns = heard();
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0]["conversation"], first[0]["conversation"]);
    assert!(resumed["input"]
        .as_str()
        .unwrap()
        .contains("REOPEN_DIRECTION"));
    assert!(!turns[0]["context"]
        .as_str()
        .unwrap()
        .contains("REOPEN_DIRECTION"));
    assert_eq!(turns[0]["inline"], serde_json::json!([]));

    let page = fixture
        .command()
        .args(["session", "steers", &session, "--json"])
        .output()
        .unwrap();
    success(&page);
    let page: Value = serde_json::from_slice(&page.stdout).unwrap();
    assert_eq!(page["pending"], 0);
    assert!(page["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["steer"]["text"] == "REOPEN_DIRECTION" && row["delivered_at"].is_number()));

    // A PR comment produces a Task update when read, with no direct steer
    // to start a turn for it.
    let store = loopflow_execution::store::open_sqlite(&machine.join("loopflow.db")).unwrap();
    store
        .append_task_comment(
            &task.task.id,
            &loopflow_model::comment::TaskComment {
                id: "00000000-0000-4000-8000-000000000001".into(),
                body: "PR: https://example.test/pr/21".into(),
                author: loopflow_model::comment::TaskCommentAuthor::Person {
                    name: Some("Reviewer".into()),
                },
                created_at: Some("2026-11-25T03:00:00Z".into()),
            },
        )
        .unwrap();
    let update = fixture.run(&resume);
    let input = update["input"].as_str().unwrap();
    assert!(input.contains("example.test/pr/21"), "{input}");
    assert!(!input.contains("REOPEN_DIRECTION"), "{input}");
    let updates = heard();
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0]["inline"], serde_json::json!([]));

    let quiet = fixture.run(&resume);
    assert!(!args(&quiet).contains(&"-i"));
    assert!(heard().is_empty());
}

#[test]
fn an_unviewed_antigravity_task_conversation_takes_its_steer_in_the_same_terminal() {
    use std::time::{Duration, Instant};

    let fixture = Fixture::new("agy");
    let home = fixture.home.path();
    fs::write(home.join("tui-hold"), "").unwrap();
    let machine = home.join("machine");
    let task = support::register_task_without_pr(
        &machine,
        fixture.repo.path(),
        "main",
        &fixture.repo.head_sha(),
    );
    success(
        &fixture
            .command()
            .args(["task", "checkout", task.task.id.as_str(), "-a", "agy"])
            .output()
            .unwrap(),
    );

    let db = rusqlite::Connection::open(machine.join("loopflow.db")).unwrap();
    let (primary, agent): (String, Option<String>) = db
        .query_row(
            "SELECT s.id,s.agent_process_id
             FROM task_primary_sessions p JOIN agent_sessions s ON s.id=p.session_id
             WHERE p.task_id=?1",
            [task.task.id.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert!(agent.is_none(), "checkout leaves the conversation unopened");
    // A Session-addressed steer opens it without attaching a viewer.
    success(
        &fixture
            .command()
            .args(["steer", &primary, "First turn"])
            .output()
            .unwrap(),
    );
    let activity = || -> Option<(String, u32, String, Option<String>, bool)> {
        db.query_row(
            "SELECT s.id,s.agent_pid,s.held_terminal_id,s.provider_thread,a.yielded
             FROM agent_sessions s JOIN session_activity a
               ON s.id=a.session_id AND s.agent_process_id=a.agent_process_id
             WHERE s.id=(SELECT session_id FROM task_primary_sessions WHERE task_id=?1)
                AND s.agent_ended_at IS NULL AND s.agent_pid IS NOT NULL",
            [task.task.id.as_str()],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .ok()
    };
    let wait = |mut check: Box<dyn FnMut() -> bool>, message: &str| {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !check() {
            assert!(Instant::now() < deadline, "{message}: {:?}", activity());
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    wait(
        Box::new(|| home.join("tui-ready").exists() && activity().is_some_and(|row| row.4)),
        "initial work session is idle",
    );
    let (session, pid, terminal, thread, _) = activity().unwrap();
    let initial_thread = thread.unwrap();
    let title = "Antigravity checkout";
    success(
        &fixture
            .command()
            .args(["session", "rename", &session, title])
            .output()
            .unwrap(),
    );
    success(
        &fixture
            .command()
            .args(["work", "attend", task.task.id.as_str()])
            .output()
            .unwrap(),
    );
    let receipt = fixture
        .command()
        .args([
            "steer",
            task.task.id.as_str(),
            "Wake with PELICAN",
            "--json",
        ])
        .output()
        .unwrap();
    success(&receipt);
    let receipt: Value = serde_json::from_slice(&receipt.stdout).unwrap();
    assert_eq!(receipt["delivery"]["sessions"][0]["session"], session);
    assert!(
        receipt["delivery"]["sentence"]
            .as_str()
            .unwrap()
            .contains(&format!("Task conversation {title:?} ")),
        "{receipt}"
    );
    wait(
        Box::new(|| activity().is_some_and(|row| row.1 != pid && row.3.is_some() && row.4)),
        "replacement reached the end of its first turn",
    );
    let (same_session, new_pid, same_terminal, thread, _) = activity().unwrap();
    let _ = Command::new("/bin/kill")
        .args(["-TERM", &new_pid.to_string()])
        .status();
    assert_eq!(same_session, session);
    assert_eq!(same_terminal, terminal);
    let received = fixture.received();
    let input = received["input"].as_str().unwrap();
    pair(&received, "-i", input);
    assert!(input.contains("Wake with PELICAN"), "{input}");
    pair(&received, "--conversation", &initial_thread);

    let thread = thread.unwrap();
    assert_eq!(thread, initial_thread);
    let log = loopflow_harness::transcript::antigravity::file(
        &home.join(".gemini/antigravity-cli"),
        &thread,
    );
    let transcript = fs::read_to_string(log).unwrap();
    assert_eq!(
        transcript
            .lines()
            .filter(|line| line.contains("USER_INPUT") && line.contains("Wake with PELICAN"))
            .count(),
        1
    );
    let page = fixture
        .command()
        .args(["session", "steers", &session, "--json"])
        .output()
        .unwrap();
    success(&page);
    let page: Value = serde_json::from_slice(&page.stdout).unwrap();
    assert!(
        page["items"].as_array().unwrap().iter().any(|row| {
            row["steer"]["id"] == receipt["steer_id"] && row["delivered_at"].is_number()
        }),
        "the printed receipt identifies the delivered Task steer: {receipt}, {page}"
    );
}

fn wait_for_agy_turn(home: &Path, count: usize, expected: &str) -> Value {
    use std::time::{Duration, Instant};

    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Ok(bytes) = fs::read(home.join("tui-heard.json")) {
            let mut turns: Vec<Value> = serde_json::from_slice(&bytes).unwrap();
            if turns.len() >= count {
                assert_eq!(turns.len(), count);
                let turn = turns.pop().unwrap();
                assert!(
                    turn["prompt"].as_str().unwrap().contains(expected),
                    "{turn}"
                );
                assert_eq!(turn["inline"], serde_json::json!([]));
                return turn;
            }
        }
        assert!(
            Instant::now() < deadline,
            "missing turn {count} with {expected}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn antigravity_server_wakes_a_direct_work_session_after_opening_steers() {
    use loopflow_execution::os_process::detached;
    use loopflow_execution::store::ProcessIdentityEvidence;
    use std::io::Write;
    use std::time::{Duration, Instant};

    let fixture = Fixture::new("agy");
    let home = fixture.home.path();
    let machine = home.join("machine");
    let task = support::register_task_without_pr(
        &machine,
        fixture.repo.path(),
        "main",
        &fixture.repo.head_sha(),
    );
    let store = &task.store.sqlite;
    let work = task.task.id.as_str();
    let run = |args: &[&str]| {
        let output = fixture.command().args(args).output().unwrap();
        success(&output);
        String::from_utf8(output.stdout).unwrap()
    };
    fs::write(home.join("agy-server-mode"), "").unwrap();
    let resume = ["resume", "--task", work];
    fixture.run(&resume);
    let session = fixture.session();
    let old: Value =
        serde_json::from_slice(&fs::read(home.join("tui-heard.json")).unwrap()).unwrap();
    let thread = old[0]["conversation"].as_str().unwrap();
    fs::remove_file(home.join("tui-heard.json")).unwrap();
    // Repository direction waits while this Task conversation is closed.
    let repo = run(&["repo"]);
    run(&["--work", repo.trim(), "steer", "OPENING_DIRECTION"]);
    fs::write(home.join("tui-hold"), "").unwrap();
    fs::write(home.join("agy-timer"), "").unwrap();

    // A launcher-owned resume runs the WorkSession directly, without a holder.
    let (reader, mut input) = std::io::pipe().unwrap();
    let mut command = fixture.command();
    command.args(resume).stdout(Stdio::null());
    let launched = detached::spawn(command, &|command| {
        command.stdin(reader.try_clone().unwrap());
    })
    .unwrap()
    .acknowledged()
    .unwrap();
    let opening = wait_for_agy_turn(home, 1, "OPENING_DIRECTION");
    assert_eq!(opening["conversation"], thread);
    assert_eq!(args(&fixture.received())[0], "--server");
    let db = rusqlite::Connection::open(&task.database).unwrap();
    let live_pid = || {
        let reader = store.session_steer_waiter(&session).unwrap();
        assert!(reader.chat && reader.idle, "{reader:?}");
        let candidates = store.idle_conversation_candidates(Some(&session)).unwrap();
        let [live] = candidates.as_slice() else {
            panic!("expected one direct conversation")
        };
        assert!(live.endpoints.held_terminal.is_none());
        assert!(live.endpoints.socket.is_some());
        live.identity.unwrap().0
    };
    let pid = live_pid();
    fs::write(home.join("agy-check-wake"), "").unwrap();
    run(&["work", "attend", work]);

    // The daemon was started inside another Session. Its tool must still
    // exclude the live conversation from its own Task direction.
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_lf"), home.join("bin/lf")).unwrap();
    let foreign = serde_json::json!({
        "session_id": "daemon-starter",
        "agent_process_id": loopflow_model::id::AgentProcessId::new(),
        "origin_exec_id": loopflow_model::id::LfProcessId::new(),
    });
    fs::write(
        home.join("tool.sh"),
        format!(
            r#"export LF_AGENT_CALLER='{foreign}'
LF_HOME="$HOME/machine" lf steer {work} FROM_TOOL --json > "$HOME/tool-receipt.json""#
        ),
    )
    .unwrap();
    run(&["steer", &session, "PELICAN"]);
    let check = |count, expected| {
        let turn = wait_for_agy_turn(home, count, expected);
        assert_eq!(turn["conversation"], thread);
        assert_eq!(live_pid(), pid);
        assert_eq!(store.session_steers(&session, 0, 16).unwrap().pending, 0);
    };
    check(2, "PELICAN");
    fs::remove_file(home.join("tool.sh")).unwrap();
    let receipt: Value =
        serde_json::from_slice(&fs::read(home.join("tool-receipt.json")).unwrap()).unwrap();
    let sender: String = db
        .query_one(
            "SELECT sender_session_id FROM steers WHERE id=?1",
            [receipt["steer_id"].as_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap_or_else(|error| panic!("{error}: {receipt}"));
    assert_eq!(sender, session);
    run(&["steer", work, "TASK_DIRECTION"]);
    check(3, "TASK_DIRECTION");

    let child = store
        .create_task(&loopflow_storage::work::task::NewTask {
            id: loopflow_model::id::WorkId::new(),
            parent_task_id: Some(task.task.id.clone()),
            repository_id: task.task.repository_id.clone(),
            project_id: None,
            title: "Follow-up".into(),
            description: String::new(),
            due_date: None,
        })
        .unwrap();
    store
        .abandon(
            &loopflow_model::durable::WorkRef::Task(child.id),
            "superseded",
        )
        .unwrap();
    check(4, "was abandoned");
    writeln!(input, "/exit").unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while launched.evidence() != ProcessIdentityEvidence::Dead {
        assert!(Instant::now() < deadline, "direct WorkSession did not exit");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn antigravity_server_keeps_the_chat_open_after_a_typed_initial_prompt() {
    antigravity_chat_wake(ChatWakeExit::Server);
}

#[test]
fn an_idle_antigravity_chat_takes_its_named_steer_in_the_same_invocation() {
    antigravity_chat_wake(ChatWakeExit::Signal);
}

#[test]
fn an_antigravity_chat_that_ignores_sigterm_is_replaced_and_can_quit() {
    antigravity_chat_wake(ChatWakeExit::Wedged);
}

#[test]
fn an_antigravity_chat_that_exits_143_after_sigterm_is_replaced() {
    antigravity_chat_wake(ChatWakeExit::Status143);
}

#[test]
fn ctrl_c_ends_an_antigravity_chat_with_an_armed_wake() {
    antigravity_chat_wake(ChatWakeExit::Interrupted);
}

#[test]
fn antigravity_chat_wake_reexecs_upgraded_lf_after_reader_floor_upgrade() {
    antigravity_chat_wake(ChatWakeExit::Upgrade);
}

#[test]
fn antigravity_chat_wake_keeps_its_provider_when_the_installed_build_is_stale() {
    antigravity_chat_wake(ChatWakeExit::Stale);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChatWakeExit {
    Server,
    Upgrade,
    Stale,
    Signal,
    Status143,
    Interrupted,
    Wedged,
}

const RESUMER_EXIT: i32 = 42;

fn antigravity_chat_wake(exit: ChatWakeExit) {
    use loopflow_execution::process::os_process::OsProcess;
    use std::io::{Read, Write};
    use std::os::fd::AsRawFd;
    use std::time::{Duration, Instant};

    let mut fixture = Fixture::new("agy");
    let home = fixture.home.path();
    let machine = home.join("machine");
    fs::write(home.join("tui-hold"), "").unwrap();
    let term_action = match exit {
        ChatWakeExit::Server => {
            fs::write(home.join("agy-server-mode"), "").unwrap();
            None
        }
        ChatWakeExit::Signal | ChatWakeExit::Upgrade | ChatWakeExit::Stale => None,
        ChatWakeExit::Status143 => Some("exit-143"),
        ChatWakeExit::Interrupted => Some("wait-for-interrupt"),
        ChatWakeExit::Wedged => Some("ignore"),
    };
    if let Some(action) = term_action {
        fs::write(home.join("tui-term-once"), action).unwrap();
    }
    let entry = home.join("bin/lf");
    let upgrade = matches!(exit, ChatWakeExit::Upgrade | ChatWakeExit::Stale);
    let mut command = if upgrade {
        // The app helper keeps its path across promotion.
        fs::copy(env!("CARGO_BIN_EXE_lf"), &entry).unwrap();
        fixture.command_at(&entry)
    } else {
        fixture.command()
    };
    command.args(["-i", ":", "First turn"]);
    let (mut input, mut chat, mut terminal): (Box<dyn Write>, _, _) =
        if exit == ChatWakeExit::Wedged {
            let mut chat = command
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            (Box::new(chat.stdin.take().unwrap()), chat, None)
        } else {
            let (terminal, chat) = support::spawn_in_terminal(&mut command);
            // SAFETY: only this fixture's PTY master is changed.
            let rc = unsafe { libc::fcntl(terminal.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) };
            assert_eq!(rc, 0);
            (
                Box::new(terminal.try_clone().unwrap()),
                chat,
                Some(terminal),
            )
        };
    drop(command);
    let db = rusqlite::Connection::open(machine.join("loopflow.db")).unwrap();
    let idle = || -> Option<(String, u32, Option<String>, String)> {
        db.query_row(
            "SELECT s.id,s.agent_pid,s.provider_thread,s.attached_lf_process_id
             FROM agent_sessions s JOIN session_activity a
               ON a.session_id=s.id AND a.agent_process_id=s.agent_process_id
             WHERE s.held_terminal_id IS NULL AND s.agent_ended_at IS NULL
               AND s.agent_socket IS NOT NULL AND a.yielded=1 AND a.open_tools=0",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .ok()
    };
    let wait = |previous: Option<u32>| {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(failure) = db
                .query_row(
                    "SELECT start_failure FROM agent_sessions WHERE agent_pid=?1",
                    [previous],
                    |row| row.get::<_, Option<String>>(0),
                )
                .ok()
                .flatten()
            {
                panic!("the armed chat wake reported a failure: {failure}");
            }
            if let Some(row) = idle().filter(|row| Some(row.1) != previous) {
                if fs::read_to_string(home.join("tui-ready"))
                    .is_ok_and(|text| text.parse::<u32>().ok() == Some(row.1))
                {
                    break row;
                }
            }
            assert!(
                Instant::now() < deadline,
                "chat did not reach idle after {previous:?}: {:?}",
                idle()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let (session, pid, thread, invocation) = wait(None);
    let thread = thread.expect("the first turn selected a conversation");
    let initial_input = fixture.received()["input"].clone();
    if exit == ChatWakeExit::Server {
        assert_eq!(args(&fixture.received())[0], "--server");
        fs::write(home.join("agy-check-wake"), "").unwrap();
        fs::remove_file(home.join("agy-server-mode")).unwrap();
        let saved = fixture
            .command()
            .args(["steer", &session, "Queued while offline"])
            .output()
            .unwrap();
        success(&saved);
        // The Machine watcher can attempt the wake after lf steer returns.
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let page = fixture
                .command()
                .args(["session", "steers", &session])
                .output()
                .unwrap();
            success(&page);
            let text = String::from_utf8(page.stdout).unwrap();
            if text.contains(
                "1 pending (could not start for the steer (Antigravity server unavailable))",
            ) {
                break;
            }
            assert!(Instant::now() < deadline, "{text}");
            std::thread::sleep(Duration::from_millis(50));
        }
        // The next steer prompts an immediate retry of both messages.
        fs::write(home.join("agy-server-mode"), "").unwrap();
    }
    if exit == ChatWakeExit::Wedged {
        assert!(OsProcess::group(pid).unwrap().iter().any(|p| p.ppid == pid));
    }
    let mut wait_for_exit = |mut chat: std::process::Child, action| {
        let deadline = Instant::now() + Duration::from_secs(5);
        while chat.try_wait().unwrap().is_none() {
            if let Some(terminal) = terminal.as_mut() {
                // macOS drains terminal output as a process exits.
                let _ = terminal.read(&mut [0; 4096]);
            }
            assert!(Instant::now() < deadline, "{action} did not end the chat");
            std::thread::sleep(Duration::from_millis(20));
        }
        chat.wait_with_output().unwrap()
    };
    let mut command = fixture.command();
    command.args(["steer", &session, "Wake with PELICAN"]);
    let mut steer = || success(&command.output().unwrap());
    if upgrade {
        steer_across_upgrade(&mut fixture.server, &db, &session, &entry, exit, steer);
    } else {
        steer();
    }
    if exit == ChatWakeExit::Upgrade {
        let output = wait_for_exit(chat, "reader-floor handoff");
        assert_eq!(output.status.code(), Some(RESUMER_EXIT));
        assert!(OsProcess::read(pid).unwrap().is_none());
        return;
    }
    if exit == ChatWakeExit::Stale {
        assert_eq!(idle().unwrap().1, pid);
        assert!(OsProcess::read(pid).unwrap().is_some());
        writeln!(input, "/exit").unwrap();
        success(&wait_for_exit(chat, "/exit"));
        return;
    }
    if exit == ChatWakeExit::Interrupted {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !home.join("tui-term-seen").exists() {
            assert!(Instant::now() < deadline, "the wake never sent SIGTERM");
            std::thread::sleep(Duration::from_millis(20));
        }
        input.write_all(&[3]).unwrap();
        let output = wait_for_exit(chat, "Ctrl+C");
        assert_eq!(output.status.code(), Some(130));
        assert_eq!(fixture.received()["input"], initial_input);
        assert!(idle().is_none(), "Ctrl+C settles the original chat");
        return;
    }
    let (same_session, _, wake_thread, same_invocation) = if exit == ChatWakeExit::Server {
        wait_for_agy_turn(home, 2, "Wake with PELICAN");
        let live = idle().unwrap();
        assert_eq!(live.1, pid);
        live
    } else {
        wait(Some(pid))
    };
    if exit == ChatWakeExit::Wedged {
        let survivors = OsProcess::group(pid).unwrap();
        for process in &survivors {
            // SAFETY: only a remaining process in this fixture's own group is signaled.
            unsafe { libc::kill(process.pid as i32, libc::SIGKILL) };
        }
        assert!(survivors.is_empty(), "chat wake left {survivors:?}");
    }
    assert_eq!(same_session, session);
    assert_eq!(same_invocation, invocation);
    assert!(chat.try_wait().unwrap().is_none());
    let wake_thread = wake_thread.unwrap();
    assert_eq!(wake_thread, thread);
    let receipt = fixture.received();
    let opening = receipt["input"].as_str().unwrap();
    assert!(opening.contains("Wake with PELICAN"), "{opening}");
    if exit == ChatWakeExit::Server {
        assert!(opening.contains("Queued while offline"), "{opening}");
    }
    assert!(!opening.contains("Read the waiting steers"));
    let log = loopflow_harness::transcript::antigravity::file(
        &home.join(".gemini/antigravity-cli"),
        &wake_thread,
    );
    let transcript = fs::read_to_string(log).unwrap();
    assert_eq!(
        transcript
            .lines()
            .filter(|line| { line.contains("USER_INPUT") && line.contains("Wake with PELICAN") })
            .count(),
        1
    );
    let page = fixture
        .command()
        .args(["session", "steers", &session, "--json"])
        .output()
        .unwrap();
    success(&page);
    let page: Value = serde_json::from_slice(&page.stdout).unwrap();
    assert_eq!(page["pending"], 0);
    assert!(page["waiting"].is_null());
    assert!(page["items"].as_array().unwrap().iter().any(|item| {
        item["steer"]["text"] == "Wake with PELICAN" && item["delivered_at"].is_number()
    }));
    writeln!(input, "/exit").unwrap();
    success(&wait_for_exit(chat, "/exit"));
    assert!(idle().is_none(), "quitting settles the replacement");
}

// Capture the wake request, then stop the old server before raising the floor,
// as installation does.
fn steer_across_upgrade(
    server: &mut Option<MachineServer>,
    db: &rusqlite::Connection,
    session: &str,
    entry: &Path,
    exit: ChatWakeExit,
    steer: impl FnOnce(),
) {
    use std::io::Read;
    use std::os::fd::AsRawFd;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::time::Duration;

    let socket: String = db
        .query_row(
            "SELECT agent_socket FROM agent_sessions WHERE id=?1",
            [session],
            |row| row.get(0),
        )
        .unwrap();
    let proxy = Path::new(&socket).with_file_name("p");
    let listener = UnixListener::bind(&proxy).unwrap();
    db.execute(
        "UPDATE agent_sessions SET agent_socket=?2 WHERE id=?1",
        rusqlite::params![session, proxy.to_str().unwrap()],
    )
    .unwrap();
    steer();
    let mut poll = libc::pollfd {
        fd: listener.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: one live descriptor and one writable pollfd.
    let ready = unsafe { libc::poll(&mut poll, 1, 10000) };
    assert_eq!(ready, 1, "server never requested a wake");
    let (request, _) = listener.accept().unwrap();
    drop(server.take());
    drop(request);
    if exit == ChatWakeExit::Upgrade {
        install_chat_resumer(entry, session);
    }
    db.execute(
        "INSERT INTO schema_migrations(version,applied_at,reader_floor)
         VALUES ('future',unixepoch(),'future')",
        [],
    )
    .unwrap();
    let mut wake = UnixStream::connect(socket).unwrap();
    wake.shutdown(std::net::Shutdown::Write).unwrap();
    wake.set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut reply = String::new();
    wake.read_to_string(&mut reply).unwrap();
    if exit == ChatWakeExit::Upgrade {
        assert_eq!(reply, "cycling\n");
    } else {
        assert_eq!(reply, "");
        assert!(db
            .query_row(
                "SELECT start_failure IS NULL AND NOT EXISTS(
                     SELECT 1 FROM steer_delivered WHERE session_id=?1
                 ) FROM agent_sessions WHERE id=?1",
                [session],
                |row| row.get::<_, bool>(0),
            )
            .unwrap());
        db.execute("DELETE FROM schema_migrations WHERE version='future'", [])
            .unwrap();
    }
}

fn install_chat_resumer(entry: &Path, session: &str) {
    // The upgraded executable receives the original process and unread steer.
    // The other wake cases exercise the provider's next turn.
    let staged = entry.with_extension("new");
    let script = format!(
        r#"#!/usr/bin/python3
import os, sqlite3, sys
if sys.argv[1:] == ['--version']:
    print('lf 99.0.0+future')
    sys.exit(0)
assert sys.argv[1:] == ['session', 'resume', {session}]
db = sqlite3.connect(os.environ['LF_HOME'] + '/loopflow.db')
active = db.execute('''SELECT agent_ended_at IS NULL AND attached_pid=? AND start_failure IS NULL
                       FROM agent_sessions WHERE id=?''', (os.getpid(), {session}))
assert active.fetchone() == (1,)
assert not db.execute('SELECT 1 FROM steer_delivered WHERE session_id=?', ({session},)).fetchone()
sys.exit({RESUMER_EXIT})
"#,
        session = serde_json::to_string(session).unwrap(),
    );
    fs::write(&staged, script).unwrap();
    fs::set_permissions(&staged, fs::Permissions::from_mode(0o755)).unwrap();
    fs::rename(staged, entry).unwrap();
}

#[test]
fn another_agent_resumes_a_failed_codex_bootstrap_on_its_own_input() {
    let fixture = Fixture::new("codex");
    let machine = fixture.home.path().join("machine");
    fixture.create_wave();
    // The app-server fails before opening the native conversation.
    fs::write(machine.join("fail-server"), "").unwrap();
    let failed = fixture
        .command()
        .args([
            "-i",
            "--work",
            "fixture",
            ":",
            "Preserve this initial request",
        ])
        .output()
        .unwrap();
    assert!(!failed.status.success());
    let session = fixture.session();
    fs::remove_file(machine.join("fail-server")).unwrap();
    let resumed = fixture.run(&["-a", "claude", "session", "resume", &session]);
    // A fresh Claude input, not the reopened Codex bootstrap.
    assert!(args(&resumed).contains(&"--session-id"), "{resumed}");
    let provider: String = rusqlite::Connection::open(machine.join("loopflow.db"))
        .unwrap()
        .query_row(
            "SELECT provider FROM agent_sessions WHERE id=?1",
            [&session],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(provider, "claude");
    assert_eq!(fixture.session(), session);
}

#[test]
fn linked_worktree_metadata_is_accessible_on_launch_and_resume() {
    for provider in ["claude", "codex"] {
        let fixture = Fixture::new(provider);
        fixture.repo.stage_all();
        fixture.repo.commit("fixture config");
        let worktree = fixture.home.path().join("work tree with spaces");
        success(
            &Command::new("git")
                .args(["worktree", "add", "-b", "fixture"])
                .arg(&worktree)
                .current_dir(fixture.repo.path())
                .output()
                .unwrap(),
        );
        let prepared = (provider == "codex").then(|| {
            crate::support::prepare_native_conversation(
                &fixture.home.path().join("machine/loopflow.db"),
                &worktree,
                "codex",
                None,
                "--- literal prompt",
            )
        });
        let launch = match &prepared {
            Some(session) => vec!["-i", "resume", session],
            None => vec!["-i", ":", "--", "--- literal prompt"],
        };
        success(
            &fixture
                .command()
                .current_dir(&worktree)
                .args(&launch)
                .output()
                .unwrap(),
        );
        let first = fixture.received();
        // Input stays outside argv, including a prompt that looks like an option.
        assert!(!args(&first)
            .iter()
            .any(|arg| arg.contains("--- literal prompt")));
        if provider == "claude" {
            assert_eq!(args(&first).last(), Some(&"--"));
            assert!(first["input"]
                .as_str()
                .unwrap()
                .contains("--- literal prompt"));
        } else {
            assert!(first["turns"][0].to_string().contains("--- literal prompt"));
        }
        let session = fixture.session();
        let resumed = fixture.run(&["session", "resume", &session]);
        for received in [first, resumed] {
            let arguments = args(&received);
            let root = if provider == "codex" {
                received["server"]["sandbox_workspace_write.writable_roots"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(Value::as_str)
                    .find(|root| {
                        Path::new(root).canonicalize().ok()
                            == fixture.repo.path().canonicalize().ok()
                    })
                    .unwrap()
            } else {
                arguments[arguments
                    .iter()
                    .position(|arg| *arg == "--add-dir")
                    .unwrap()
                    + 1]
            };
            assert_eq!(
                Path::new(root).canonicalize().unwrap(),
                fixture.repo.path().canonicalize().unwrap()
            );
            assert_eq!(
                Path::new(received["cwd"].as_str().unwrap())
                    .canonicalize()
                    .unwrap(),
                worktree.canonicalize().unwrap()
            );
        }
    }
}

#[test]
fn codex_headless_start_receives_current_policy_on_the_wire() {
    let fixture = Fixture::new("codex:first-model");
    fixture.create_wave();
    let script = support::codex_app_server_script("done", "").replace(
        "read -r thread_start",
        "read -r thread_start\nprintf '%s' \"$thread_start\" > \"$HOME/received.json\"",
    );
    fs::write(fixture.home.path().join("bin/codex"), script).unwrap();
    fixture.settings("codex:first-model", true, false);
    let first = fixture.run(&["-b", "--work", "fixture", ":", "first turn"]);
    assert_eq!(first["method"], "thread/start");
    assert_eq!(first["params"]["model"], "first-model");
    assert_eq!(first["params"]["sandbox"], "danger-full-access");
    assert_eq!(first["params"]["approvalPolicy"], "never");
    assert!(first["params"]["developerInstructions"]
        .as_str()
        .unwrap()
        .contains("<lf:user>"));
}

#[test]
fn live_taskless_provider_switch_preserves_identity_and_accepts_terminal_input() {
    let fixture = Fixture::new("claude");
    let script = fixture.home.path().join("bin/claude");
    let source = fs::read_to_string(&script).unwrap().replace(
        "if stream:\n    token =",
        "if not stream:\n    import time\n    while True: time.sleep(0.1)\nif stream:\n    token =",
    );
    fs::write(script, source).unwrap();
    let mut first = fixture
        .command()
        .args(["-i", ":", "original request"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !fixture.home.path().join("received.json").exists() {
        assert!(
            first.try_wait().unwrap().is_none(),
            "first launch ended early"
        );
        if std::time::Instant::now() >= deadline {
            let _ = first.kill();
            first.wait().unwrap();
            panic!("Claude fixture never started");
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let received = fixture.received();
    let native = args(&received)[args(&received)
        .iter()
        .position(|arg| *arg == "--session-id")
        .unwrap()
        + 1];
    let session = fixture.session();
    let transcript = fixture
        .home
        .path()
        .join(format!(".claude/projects/fixture/{native}.jsonl"));
    fs::create_dir_all(transcript.parent().unwrap()).unwrap();
    fs::write(
        &transcript,
        serde_json::json!({
            "type": "user", "userType": "external",
            "message": {"content": "Preserve the original design"}
        })
        .to_string(),
    )
    .unwrap();
    let machine = fixture.home.path().join("machine");
    let store = loopflow_execution::store::open_sqlite(&machine.join("loopflow.db")).unwrap();
    let before = store.session(&session).unwrap().unwrap();
    assert!(before.completed_at.is_none());
    assert!(before.task_id.is_none() && before.wave_id.is_none());
    let switched = fixture
        .command()
        .args(["-i", "resume", &session, "--take-over", "-a", "codex"])
        .output()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while first.try_wait().unwrap().is_none() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let _ = first.kill();
    first.wait().unwrap();
    success(&switched);
    // The new Codex conversation takes its predecessor's history as input.
    let imported = fixture.received();
    assert!(
        imported["turns"][0]
            .to_string()
            .contains("Preserve the original design"),
        "{imported}"
    );
    assert_eq!(fixture.session(), session);
    let after = store.session(&session).unwrap().unwrap();
    assert_eq!(after.title, before.title);
    assert_eq!(after.provider.as_deref(), Some("codex"));
    assert_ne!(after.captured, before.captured);
    assert_eq!(
        store
            .session_for_artifact(before.artifact_key.as_deref().unwrap())
            .unwrap()
            .unwrap()
            .id,
        after.id
    );
}

#[test]
fn resume_switches_a_bound_agy_conversation_to_claude_in_its_original_worktree() {
    let fixture = Fixture::new("agy");
    let agy = fixture.home.path().join("bin/agy");
    fs::write(
        &agy,
        format!(
            "{}\nsys.stdin.readline()\n",
            include_str!("../../loopflow-execution/tests/support/agy_cli.py")
        ),
    )
    .unwrap();
    fs::set_permissions(agy, fs::Permissions::from_mode(0o755)).unwrap();
    let origin = fixture
        .repo
        .create_named_worktree("research")
        .canonicalize()
        .unwrap();
    let delivery = fixture.repo.create_named_worktree("delivery");
    let created = fixture
        .command()
        .args([
            "task",
            "create",
            "--title",
            "Delivery",
            "--worktree",
            delivery.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    success(&created);
    let created: Value = serde_json::from_slice(&created.stdout).unwrap();
    let task = created["task"]["id"].as_str().unwrap();
    let mut first = fixture
        .command()
        .current_dir(&origin)
        .args(["-i", "-a", "agy", ":", "Keep the draft here"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !fixture.home.path().join("tui-heard.json").exists() {
        assert!(
            first.try_wait().unwrap().is_none(),
            "agy exited before its first turn"
        );
        assert!(
            std::time::Instant::now() < deadline,
            "agy did not finish its first turn"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let id = fixture.session();
    let bound = fixture
        .command()
        .args(["session", "bind", &id, "--task", task])
        .output()
        .unwrap();
    success(&bound);

    let switched = fixture
        .command()
        .current_dir(&origin)
        .args(["resume", "--take-over", "-a", "claude:fable"])
        .output()
        .unwrap();
    drop(first.stdin.take());
    first.wait().unwrap();
    success(&switched);
    let received = fixture.received();
    assert_eq!(received["cwd"], origin.to_str().unwrap());
    let prompt = received["input"].as_str().unwrap();
    assert!(prompt.contains("Keep the draft here"), "{prompt}");
    assert!(prompt.contains("## assistant\n\nanswer to:"), "{prompt}");
    let card = fixture
        .command()
        .args(["session", "show", &id, "--json"])
        .output()
        .unwrap();
    success(&card);
    let card: Value = serde_json::from_slice(&card.stdout).unwrap();
    assert_eq!(card["session"]["provider"], "claude");
    assert_eq!(card["session"]["task_ids"], serde_json::json!([task]));
}

#[test]
fn provider_switch_imports_session_history_with_current_policy() {
    let fixture = Fixture::new("claude");
    fixture.create_wave();
    let first = fixture.run(&["-i", "--work", "fixture", ":", "original request"]);
    let native = args(&first)[args(&first)
        .iter()
        .position(|arg| *arg == "--session-id")
        .unwrap()
        + 1]
    .to_owned();
    let session = fixture.session();
    let transcript = fixture
        .home
        .path()
        .join(format!(".claude/projects/fixture/{native}.jsonl"));
    fs::create_dir_all(transcript.parent().unwrap()).unwrap();
    fs::write(
        &transcript,
        serde_json::json!({
            "type": "user", "userType": "external",
            "message": {"content": "Preserve the original design"}
        })
        .to_string(),
    )
    .unwrap();
    fixture.record_codex_turn();
    fixture.settings("claude", true, false);
    let imported = fixture.run(&[
        "-b",
        "-a",
        "codex:new-model",
        "steer",
        &session,
        "Continue the design",
    ]);
    assert_eq!(imported["method"], "thread/start");
    assert!(imported["params"]["threadId"].is_null());
    assert_eq!(imported["params"]["model"], "new-model");
    assert_eq!(imported["params"]["sandbox"], "danger-full-access");
    assert_eq!(imported["params"]["approvalPolicy"], "never");
    let turn = fs::read_to_string(fixture.home.path().join("turn.json")).unwrap();
    assert!(turn.contains("Preserve the original design"), "{turn}");
    assert!(turn.contains("Continue the design"), "{turn}");
    assert_eq!(fixture.session(), session);
}

#[test]
fn opencode_headless_start_selects_the_model_and_permissions() {
    for managed in [false, true] {
        let fixture = Fixture::new("opencode:opencode/first-model");
        if managed {
            fixture.create_wave();
        }
        let script = include_str!("../../loopflow-execution/tests/support/opencode_cli.py")
            .replace("__WAIT__", "False");
        fs::write(fixture.home.path().join("bin/opencode"), script).unwrap();
        fixture.settings("opencode:opencode/first-model", true, false);
        let first = fixture.run(if managed {
            &["-b", "--work", "fixture", ":", "first turn"]
        } else {
            &["-b", ":", "first turn"]
        });
        assert_eq!(
            serde_json::from_slice::<Value>(
                &fs::read(fixture.home.path().join("native-model.json")).unwrap()
            )
            .unwrap()["id"],
            "first-model"
        );
        assert_eq!(first["server"]["permissions"][0]["effect"], "allow");
        let plugin = first["server"]["plugins"][0]
            .as_str()
            .unwrap()
            .strip_prefix("file://")
            .unwrap();
        let source = fs::read_to_string(Path::new(plugin).join("index.js")).unwrap();
        let mut lines = source.lines();
        let spec: Value = serde_json::from_str(
            lines
                .next()
                .unwrap()
                .strip_prefix("const spec = ")
                .unwrap()
                .trim_end_matches(';'),
        )
        .unwrap();
        let delivery: String = serde_json::from_str(
            lines
                .next()
                .unwrap()
                .strip_prefix("const delivery = ")
                .unwrap()
                .trim_end_matches(';'),
        )
        .unwrap();
        let session = fixture.session();
        assert!(!spec["instructions"].as_str().unwrap().contains(&session));
        for moment in ["start", "compact"] {
            let output = fixture
                .command()
                .args([
                    "__context-block",
                    "--delivery",
                    &delivery,
                    "--moment",
                    moment,
                ])
                .output()
                .unwrap();
            success(&output);
            let context: Value = serde_json::from_slice(&output.stdout).unwrap();
            let text = context["hookSpecificOutput"]["additionalContext"]
                .as_str()
                .unwrap();
            assert!(
                text.starts_with(&format!("This Session: {session}\n")),
                "{text}"
            );
            assert!(!text.contains("This Session's Task:"));
        }
    }
}

#[test]
fn native_resume_survives_missing_optional_capture_payload() {
    let fixture = Fixture::new("claude");
    let first = fixture.run(&["-i", ":", "hello"]);
    let native = args(&first)[args(&first)
        .iter()
        .position(|arg| *arg == "--session-id")
        .unwrap()
        + 1]
    .to_owned();
    let session = fixture.session();
    // Remove the optional on-disk prompt material, leaving durable native identity intact.
    let runs = fixture.home.path().join("machine/runs");
    for prefix in fs::read_dir(runs).unwrap() {
        for capture in fs::read_dir(prefix.unwrap().path()).unwrap() {
            let manifest = capture.unwrap().path().join("manifest.json");
            if manifest.is_file() {
                fs::remove_file(manifest).unwrap();
            }
        }
    }
    fixture.settings("claude:haiku", true, false);
    let resumed = fixture.run(&["session", "resume", &session]);
    pair(&resumed, "--resume", &native);
    pair(&resumed, "--model", "haiku");
    bypass(&resumed, "claude", true);
    assert!(!args(&resumed).contains(&"--append-system-prompt-file"));
}

#[test]
fn wave_targets_prepare_reuse_and_open_in_the_selected_checkout_in_both_formats() {
    let fixture = Fixture::new("claude:sonnet");
    fixture.repo.stage_all();
    fixture.repo.commit("provider settings");
    fixture.create_wave();
    let other = TestRepo::new();
    let store =
        loopflow_execution::store::open_sqlite(&fixture.home.path().join("machine/loopflow.db"))
            .unwrap();
    let wave = store.list_waves(None).unwrap().into_iter().next().unwrap();
    let wave_id = wave.id().as_str();
    let alias = fixture
        .command()
        .current_dir(other.path())
        .args(["resume", "--wave", wave_id, "--prepare"])
        .output()
        .unwrap();
    success(&alias);
    let first = fixture
        .command()
        .current_dir(other.path())
        .args(["resume", "--wave", wave_id, "--prepare", "--json"])
        .output()
        .unwrap();
    success(&first);
    let prepared: Value = serde_json::from_slice(&first.stdout).unwrap();
    let id = prepared["id"].as_str().unwrap();
    let saved = store.session(id).unwrap().unwrap();
    fs::create_dir(saved.cwd.join("nested")).unwrap();
    let contextual = fixture
        .command()
        .current_dir(saved.cwd.join("nested"))
        .args(["resume", "--prepare", "--json"])
        .output()
        .unwrap();
    success(&contextual);
    assert_eq!(
        serde_json::from_slice::<Value>(&contextual.stdout).unwrap()["id"],
        id
    );
    let again = fixture
        .command()
        .args(["--work", wave_id, "session", "resume", "--prepare"])
        .output()
        .unwrap();
    success(&again);
    assert!(String::from_utf8(again.stdout).unwrap().contains(id));
    let explicit = fixture
        .command()
        .args(["session", "resume", id, "--prepare", "--json"])
        .output()
        .unwrap();
    success(&explicit);
    assert_eq!(
        serde_json::from_slice::<Value>(&explicit.stdout).unwrap()["id"],
        id
    );
    assert!(!fixture.home.path().join("received.json").exists());
    fs::create_dir_all(saved.cwd.join(".lf")).unwrap();
    fs::write(saved.cwd.join(".lf/config.yaml"), "agent: claude:haiku\nyolo: true\nchrome: true\npaste: false\ndiff: false\ndiff_files: false\n").unwrap();
    // Preparation captures no input; the first launch does and later ones reuse it.
    assert!(saved.artifact_key.is_none());
    let mut launched = None;
    for argv in [
        vec!["session", "resume", "--wave", wave_id],
        vec!["resume", "--wave", wave_id, "--json"],
        vec!["--work", wave_id, "resume"],
        vec!["resume", id],
    ] {
        success(
            &fixture
                .command()
                .current_dir(other.path())
                .args(argv)
                .output()
                .unwrap(),
        );
        let received = fixture.received();
        assert_eq!(
            Path::new(received["cwd"].as_str().unwrap())
                .canonicalize()
                .unwrap(),
            saved.cwd.canonicalize().unwrap()
        );
        bypass(&received, "claude", true);
        assert!(args(&received).contains(&"--chrome"));
        pair(&received, "--model", "sonnet");
        let key = store.session(id).unwrap().unwrap().artifact_key;
        assert!(key.is_some());
        assert_eq!(&key, launched.get_or_insert_with(|| key.clone()));
    }
    let previous = fixture.received();
    let native = args(&previous)
        .windows(2)
        .find(|pair| pair[0] == "--resume")
        .unwrap()[1]
        .to_owned();
    let continued = fixture.run(&["-b", "steer", id, "next Wave turn"]);
    pair(&continued, "--resume", &native);
    pair(&continued, "--model", "sonnet");
    assert!(continued["input"].to_string().contains("next Wave turn"));
    // The prepared command always opens without permission to stop another client.
    let prepared = fixture
        .command()
        .args(["resume", id, "--prepare", "--json"])
        .output()
        .unwrap();
    success(&prepared);
    let prepared: Value = serde_json::from_slice(&prepared.stdout).unwrap();
    assert_eq!(prepared["id"], id);
    let argv = prepared["open_argv"].as_array().unwrap();
    assert_eq!(argv[argv.len() - 3..], ["session", "resume", id]);
}

#[test]
fn held_named_work_starts_with_its_own_scope() {
    let fixture = Fixture::new("claude:sonnet");
    fixture.repo.stage_all();
    fixture.repo.commit("provider settings");
    let run = |args: &[&str]| -> Value {
        let output = fixture.command().args(args).output().unwrap();
        success(&output);
        serde_json::from_slice(&output.stdout).unwrap()
    };
    run(&["work", "create", "--name", "platform", "--json"]);
    let child = run(&[
        "work",
        "create",
        "Review sync",
        "--parent",
        "platform",
        "--json",
    ]);
    run(&[
        "work",
        "update",
        child["task"]["id"].as_str().unwrap(),
        "--name",
        "sync",
        "--json",
    ]);
    let prepared = run(&["resume", "--work", "platform/sync", "--prepare", "--json"]);
    let session = prepared["id"].as_str().unwrap();
    let work = prepared["work"].as_str().unwrap();
    let cwd = Path::new(prepared["cwd"].as_str().unwrap());
    assert!(cwd.starts_with(
        fixture
            .home
            .path()
            .canonicalize()
            .unwrap()
            .join("machine/workspaces")
    ));
    assert!(fixture.workspace_id(cwd).starts_with("ws_"));

    fixture.run(&["resume", "--work", "platform/sync"]);

    let home = fixture.home.path().join("machine");
    let store = loopflow_execution::store::open_sqlite(&home.join("loopflow.db")).unwrap();
    let saved = store.session(session).unwrap().unwrap();
    let capture =
        loopflow_execution::session_record::record_dir(&home, saved.input_key().unwrap()).unwrap();
    let manifest = loopflow_execution::session_record::read_manifest(&capture).unwrap();
    assert_eq!(manifest.cwd, saved.cwd);
    let scope = manifest.process.unwrap().conversation_context.unwrap().wave;
    assert_eq!(scope.as_deref(), Some(work));
}

#[test]
fn repository_session_adopts_a_legacy_checkout_and_recovers_its_commits() {
    let fixture = Fixture::new("claude:sonnet");
    let repo = &fixture.repo;
    let branch = "jack/repo";
    let main = repo.path().canonicalize().unwrap();
    let legacy = fixture.home.path().canonicalize().unwrap().join(format!(
        "{}.repo",
        main.file_name().unwrap().to_str().unwrap()
    ));

    let git = |cwd: &Path, args: &[&str]| {
        let output = Command::new("git")
            .current_dir(cwd)
            .args(args)
            .output()
            .unwrap();
        success(&output);
    };
    git(
        repo.path(),
        &[
            "worktree",
            "add",
            "-b",
            branch,
            legacy.to_str().unwrap(),
            "main",
        ],
    );
    fs::write(legacy.join("memory.md"), "unpublished").unwrap();
    git(&legacy, &["add", "memory.md"]);
    git(&legacy, &["commit", "-m", "Repository notes"]);
    let prepare = || {
        let output = fixture
            .command()
            .args(["resume", "--prepare", "--json"])
            .output()
            .unwrap();
        success(&output);
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    let previous = prepare();
    assert_eq!(previous["cwd"], legacy.to_str().unwrap());
    let workspace = fixture.workspace_id(&legacy);
    assert!(workspace.starts_with("ws_"));
    fs::remove_dir_all(&legacy).unwrap();
    let resumed = prepare();
    let restored = Path::new(resumed["cwd"].as_str().unwrap());
    assert_eq!(resumed["id"], previous["id"]);
    assert!(restored.starts_with(
        fixture
            .home
            .path()
            .canonicalize()
            .unwrap()
            .join("machine/workspaces")
    ));
    assert_ne!(fixture.workspace_id(restored), workspace);
    assert_eq!(
        fs::read_to_string(restored.join("memory.md")).unwrap(),
        "unpublished"
    );
}

#[test]
fn contextual_resume_uses_scope_and_recovers_unassociated_checkouts() {
    let fixture = Fixture::new("claude:sonnet");
    fixture.repo.create_file(
        ".lf/skills/repo/session.md",
        "Repository conversation override\n",
    );
    fixture.repo.stage_all();
    fixture.repo.commit("provider settings");
    let linked = fixture.repo.create_named_worktree("unassociated");
    let prepare = |cwd: &Path, args: &[&str]| -> Value {
        let output = fixture
            .command()
            .current_dir(cwd)
            .args(args)
            .args(["--prepare", "--json"])
            .output()
            .unwrap();
        success(&output);
        serde_json::from_slice(&output.stdout).unwrap()
    };
    let first = prepare(fixture.repo.path(), &["resume"]);
    let store =
        loopflow_execution::store::open_sqlite(&fixture.home.path().join("machine/loopflow.db"))
            .unwrap();
    assert_eq!(
        store
            .session(first["id"].as_str().unwrap())
            .unwrap()
            .unwrap()
            .skill
            .as_deref(),
        Some("repo/session")
    );
    let id = first["id"].as_str().unwrap();
    let saved = Path::new(first["cwd"].as_str().unwrap());
    assert!(saved.starts_with(
        fixture
            .home
            .path()
            .canonicalize()
            .unwrap()
            .join("machine/workspaces")
    ));
    let workspace = fixture.workspace_id(saved);
    assert!(workspace.starts_with("ws_"));
    fs::create_dir(saved.join("nested")).unwrap();
    let alias = fixture.home.path().join("alias");
    std::os::unix::fs::symlink(saved.join("nested"), &alias).unwrap();
    for cwd in [fixture.repo.path(), saved, &saved.join("nested"), &alias] {
        for command in [vec!["resume"], vec!["session", "resume"]] {
            assert_eq!(prepare(cwd, &command)["id"], id);
        }
    }
    assert_eq!(fixture.workspace_id(saved), workspace);
    let db = rusqlite::Connection::open(fixture.home.path().join("machine/loopflow.db")).unwrap();
    let count = || {
        db.query_row("SELECT count(*) FROM agent_sessions", [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap()
    };
    // A same-name repository under the configured lookup root must not steal
    // the recovery command printed for this unrelated linked checkout.
    let other = TestRepo::new();
    let lookup_root = fixture.home.path().join("src");
    fs::create_dir_all(&lookup_root).unwrap();
    std::os::unix::fs::symlink(
        other.path(),
        lookup_root.join(fixture.repo.path().file_name().unwrap()),
    )
    .unwrap();
    let before = count();
    {
        let verb = "resume";
        let output = fixture
            .command()
            .current_dir(&linked)
            .args([verb, "--prepare"])
            .output()
            .unwrap();
        assert!(!output.status.success());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains("This worktree has no associated work conversation"));
        assert_eq!(count(), before);
        let recovery = error
            .lines()
            .map(str::trim)
            .find(|line| line.starts_with("lf session resume --repository "))
            .unwrap()
            .split("  ")
            .next()
            .unwrap();
        let argv = shlex::split(recovery).unwrap();
        let args: Vec<&str> = argv.iter().skip(1).map(String::as_str).collect();
        assert_eq!(prepare(&linked, &args)["id"], id);
        assert_eq!(prepare(&linked, &[verb, id])["id"], id);
    }
    // An unassociated checkout continues the conversation last opened there.
    success(
        &fixture
            .command()
            .current_dir(&linked)
            .args(["-i", ":", "local conversation"])
            .output()
            .unwrap(),
    );
    let local = count();
    // A terminal conversation stays unfinished after its client exits; the
    // stub provider completes it.
    let conversation: String = db
        .query_row(
            "UPDATE agent_sessions SET completed_at=NULL WHERE cwd=?1 RETURNING id",
            [linked.canonicalize().unwrap().to_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(prepare(&linked, &["resume"])["id"], conversation);
    assert_eq!(count(), local);
    let before = local;
    let explanation = fixture
        .command()
        .args(["--explain", "--json", "resume"])
        .output()
        .unwrap();
    success(&explanation);
    let explanation: Value = serde_json::from_slice(&explanation.stdout).unwrap();
    assert_eq!(explanation["resolution"]["session"]["value"], id);
    assert_eq!(count(), before);
    assert_eq!(prepare(&linked, &["resume", id])["id"], id);
    // Beside a Task or Wave flag, the id still selects the Session.
    for argv in [
        vec!["resume", id, "--work", "fixture"],
        vec!["--work", "missing", "resume", id],
    ] {
        success(&fixture.command().args(argv).output().unwrap());
        assert_eq!(count(), before);
    }
}

impl Fixture {
    fn prepare_request(&self, provider: &str) -> String {
        self.create_wave();
        support::prepare_native_conversation(
            &self.home.path().join("machine/loopflow.db"),
            self.repo.path(),
            provider,
            None,
            "original request",
        )
    }

    fn threads(&self, id: &str) -> (Option<String>, Option<String>) {
        machine_db(self.home.path())
            .query_row(
                "SELECT c.provider_thread, s.provider_thread FROM agent_sessions s
                 JOIN session_inputs c ON c.seq=s.current_capture WHERE s.id=?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
    }

    fn assert_opening(&self, id: &str, label: &str) {
        let output = self
            .command()
            .args(["session", "list", "--all", "--json"])
            .output()
            .unwrap();
        success(&output);
        let rows: Value = serde_json::from_slice(&output.stdout).unwrap();
        let row = rows
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == id)
            .unwrap_or_else(|| panic!("{id} {label} {rows}"));
        assert_eq!(row["action"]["label"], label, "{row}");
    }

    fn fail_claude_start(&self, argv: &[&str], hook: bool) {
        fs::write(
            self.home.path().join("fail-start"),
            if hook { "hook" } else { "exit" },
        )
        .unwrap();
        let output = self.command().args(argv).output().unwrap();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("abandoned launch"),
            "{output:?}"
        );
    }
}

#[test]
fn a_headless_turn_on_an_unsaved_conversation_starts_then_resumes() {
    let fixture = Fixture::new("claude");
    let id = fixture.prepare_request("claude");
    fixture.fail_claude_start(&["-a", "claude", "resume", &id], false);
    assert_eq!(fixture.threads(&id), (None, None));
    for hook in [false, true] {
        fixture.fail_claude_start(&["-a", "claude", "resume", &id], hook);
        let (saved, selected) = fixture.threads(&id);
        assert_eq!(saved, None);
        assert_eq!(selected.is_some(), hook);
    }
    fixture.assert_opening(&id, "Try again");
    let first = fixture.run(&["-b", "steer", &id, "say ok"]);
    assert!(!args(&first).contains(&"--resume"));
    let thread = fixture.threads(&id).0.unwrap();
    fs::write(fixture.home.path().join("fail-start"), "exit").unwrap();
    let failed = fixture
        .command()
        .args(["-b", "steer", &id, "fail before init"])
        .output()
        .unwrap();
    assert!(!failed.status.success());
    assert!(!fixture.home.path().join("fail-start").exists());
    assert_eq!(fixture.threads(&id).0.as_ref(), Some(&thread));
    fixture.assert_opening(&id, "Open here");
    let again = fixture.run(&["-b", "steer", &id, "again"]);
    pair(&again, "--resume", &thread);
}

#[test]
fn a_headless_turn_on_an_unsaved_conversation_can_switch_or_recover_missing_history() {
    for (source, target, stale) in [
        ("claude", "codex", false),
        ("claude", "claude", true),
        ("claude", "codex", true),
        ("codex", "codex", true),
        ("codex", "claude", true),
    ] {
        let fixture = Fixture::new(source);
        let id = fixture.prepare_request(source);
        fixture.record_codex_turn();
        if source == "codex" {
            // Expire an actual saved rollout, including its provider-side history.
            fixture.run(&["-b", "steer", &id, "first turn"]);
            assert!(fixture.threads(&id).0.is_some());
            let home = fixture.home.path().join(".codex");
            fs::rename(home.join("sessions"), home.join("expired")).unwrap();
        } else {
            fixture.fail_claude_start(&["-i", "resume", &id], false);
        }
        if stale && source == "claude" {
            // Before LOO-1008 a failed launch left its assigned UUID in both columns.
            let db = machine_db(fixture.home.path());
            let missing = "11111111-1111-4111-8111-111111111111";
            db.execute(
                "UPDATE agent_sessions SET provider_thread=?1 WHERE id=?2",
                [missing, &id],
            )
            .unwrap();
            db.execute(
                "UPDATE session_inputs SET provider_thread=?1
                 WHERE seq=(SELECT current_capture FROM agent_sessions WHERE id=?2)",
                [missing, &id],
            )
            .unwrap();
        }
        let launch = fixture.run(&["-b", "-a", target, "steer", &id, "continue here"]);
        let input = if target == "codex" {
            assert_eq!(launch["method"], "thread/start");
            fs::read_to_string(fixture.home.path().join("turn.json")).unwrap()
        } else {
            assert!(!args(&launch).contains(&"--resume"));
            launch["input"].to_string()
        };
        let (_, rest) = input
            .split_once("original request")
            .unwrap_or_else(|| panic!("{source} to {target} stale={stale} {input}"));
        assert!(rest.contains("continue here"), "{input}");
    }
}

#[test]
fn provider_rejected_resume_keeps_the_selected_conversation() {
    let fixture = Fixture::new("claude:sonnet");
    fixture.run(&["-i", ":", "existing history"]);
    let id = fixture.session();
    let store =
        loopflow_execution::store::open_sqlite(&fixture.home.path().join("machine/loopflow.db"))
            .unwrap();
    let saved = store.session(&id).unwrap().unwrap();
    let received = fixture.received();
    let native = args(&received)
        .windows(2)
        .find(|pair| pair[0] == "--session-id")
        .unwrap()[1]
        .to_owned();
    fs::write(
        fixture.home.path().join("bin/claude"),
        r#"#!/bin/sh
if [ "$1" = --version ]; then exit 0; fi
printf '%s\n' "$@" > "$HOME/failed_args"
echo 'Native history is missing' >&2
exit 3
"#,
    )
    .unwrap();
    for argv in [vec!["resume", &id], vec!["session", "resume", &id]] {
        let result = fixture.command().args(argv).output().unwrap();
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("Native history is missing"));
        let current = store.session(&id).unwrap().unwrap();
        assert_eq!(current.artifact_key, saved.artifact_key);
        let attempted = fs::read_to_string(fixture.home.path().join("failed_args")).unwrap();
        assert!(attempted
            .lines()
            .collect::<Vec<_>>()
            .windows(2)
            .any(|pair| pair == ["--resume", native.as_str()]));
        let db =
            rusqlite::Connection::open(fixture.home.path().join("machine/loopflow.db")).unwrap();
        assert_eq!(
            db.query_row("SELECT count(*) FROM agent_sessions", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            1
        );
    }
}

#[test]
fn headless_step_keeps_prompt_context_in_the_store_without_a_stream_file() {
    let fixture = Fixture::new("claude:sonnet");
    let script = fixture.home.path().join("bin/claude");
    fs::write(
        &script,
        r#"#!/usr/bin/python3 -I
import json, sys
if '--version' in sys.argv:
    print('fixture'); sys.exit(0)
message = json.loads(sys.stdin.readline())
def say(line): print(json.dumps(line), flush=True)
say({'type': 'system', 'subtype': 'init', 'session_id': 'context-fixture'})
say({**message, 'session_id': 'context-fixture'})
for id, fresh in [('m1', 900), ('m2', 4000)]:
    usage = {'input_tokens': fresh, 'cache_read_input_tokens': 100, 'output_tokens': 5}
    say({'type': 'assistant', 'session_id': 'context-fixture', 'message': {'id': id,
        'role': 'assistant', 'content': [{'type': 'text', 'text': 'done'}], 'usage': usage}})
say({'type': 'result', 'session_id': 'context-fixture', 'subtype': 'success', 'result': 'done'})
"#,
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    fixture.repo.create_file(".lf/skills/probe.md", "Probe.");
    fixture.repo.stage_all();
    fixture.repo.commit("Define the probe skill");

    success(
        &fixture
            .command()
            .args(["-b", "probe", "measure"])
            .output()
            .unwrap(),
    );

    let machine = fixture.home.path().join("machine");
    assert_eq!(files_named(&machine.join("runs"), "manifest.json").len(), 1);
    assert!(files_named(&machine.join("runs"), "events.jsonl").is_empty());
    let output = fixture
        .command()
        .args(["usage", "--context", "--json"])
        .output()
        .unwrap();
    success(&output);
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let step = &report["steps"][0];
    assert_eq!(step["first_request_tokens"], 1000, "{report}");
    assert_eq!(step["peak_request_tokens"], 4100, "{report}");
}

fn pi_fixture() -> Fixture {
    let fixture = Fixture::new("pi:fixture/model");
    let script = fixture.home.path().join("bin/pi");
    fs::write(
        &script,
        format!(
            r#"#!/usr/bin/python3 -I
import os
from pathlib import Path
home = Path.home()
os.environ['PI_FIXTURE_RECORD'] = str(home / 'received.json')
if (home / 'crash-pi').exists():
    os.environ['PI_FIXTURE_CRASH'] = '1'
{}
"#,
            include_str!("../../loopflow-execution/src/harness/testdata/pi_rpc.py")
        ),
    )
    .unwrap();
    fs::set_permissions(script, fs::Permissions::from_mode(0o755)).unwrap();
    fixture
}

#[test]
fn pi_public_headless_skill_delivers_context() {
    for managed in [false, true] {
        let fixture = pi_fixture();
        if managed {
            fixture.create_wave();
        }
        fixture.repo.create_file(
            ".lf/skills/pi-proof.md",
            &format!(
                "Preserve this Pi skill and its exact arguments. LARGE_START{}LARGE_END",
                "雪<&>".repeat(20_000)
            ),
        );
        fixture
            .repo
            .create_file(".lf/scratch/pi-context.md", "Pi context sentinel.");
        // Pi keeps its conversation under its own home; the stand-in writes
        // it in the checkout, which is no edit of the skill's.
        fixture
            .repo
            .create_file(".gitignore", "pi-conversation.jsonl\n");
        fixture.repo.stage_all();
        fixture.repo.commit("Define the Pi skill and its context");
        let output = fixture
            .command()
            .args(if managed {
                vec![
                    "-b",
                    "--work",
                    "fixture",
                    "skill",
                    "run",
                    "pi-proof",
                    "Unicode 雪 stays intact",
                ]
            } else {
                vec!["-b", "skill", "run", "pi-proof", "Unicode 雪 stays intact"]
            })
            .output()
            .unwrap();
        success(&output);
        let received = fixture.received();
        assert!(received["input"]
            .as_str()
            .unwrap()
            .contains("Preserve this Pi skill"));
        assert!(received["input"]
            .as_str()
            .unwrap()
            .contains("Unicode 雪 stays intact"));
        assert!(received["input"]
            .as_str()
            .unwrap()
            .contains(&format!("LARGE_START{}LARGE_END", "雪<&>".repeat(20_000))));
        assert!(received["context"]
            .as_str()
            .unwrap()
            .contains("Pi context sentinel"));
        assert!(received["context"]
            .as_str()
            .unwrap()
            .starts_with(&format!("This Session: {}\n", fixture.session())));
        assert!(!received["system"]
            .as_str()
            .unwrap()
            .contains("This Session:"));
        assert_eq!(received["caller"]["session_id"], fixture.session());
        assert_eq!(received["lf_bin"], env!("CARGO_BIN_EXE_lf"));
    }
}

#[test]
fn pi_native_callbacks_retain_identity_final_output_and_usage() {
    let fixture = pi_fixture();
    // Pi's callbacks carry provider context only for a managed launch.
    fixture.create_wave();
    let prepared = crate::support::prepare_native_conversation(
        &fixture.home.path().join("machine/loopflow.db"),
        fixture.repo.path(),
        "pi",
        None,
        "Native Pi input",
    );
    let output = fixture
        .command()
        .args(["-i", "resume", &prepared])
        .output()
        .unwrap();
    success(&output);
    let session = fixture.session();
    let db = machine_db(fixture.home.path());
    let (provider, thread): (String, String) = db
        .query_row(
            "SELECT provider,provider_thread FROM agent_sessions WHERE id=?1",
            [&session],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(provider, "pi");
    assert_eq!(
        thread,
        fixture
            .repo
            .path()
            .canonicalize()
            .unwrap()
            .join("pi-conversation.jsonl")
            .display()
            .to_string()
    );
    assert_eq!(pi_final_answer(&fixture, &session), "native answer");
    let tokens: i64 = db.query_row("SELECT total_input_tokens FROM history.turns WHERE session_id=?1 AND usage_at IS NOT NULL ORDER BY id DESC LIMIT 1", [&session], |row| row.get(0)).unwrap();
    assert_eq!(tokens, 26);
    let receipts: i64 = db
        .query_row(
            "SELECT count(*) FROM history.turns WHERE session_id=?1 AND usage_at IS NOT NULL",
            [&session],
            |row| row.get(0),
        )
        .unwrap();
    // The turn's three native receipts merge into one turn's usage.
    assert_eq!(receipts, 1);
    let received = fixture.received();
    assert!(args(&received).contains(&"--extension"));
    assert!(received["input"]
        .as_str()
        .unwrap()
        .contains("Native Pi input"));
}

#[test]
fn pi_native_crash_keeps_the_paid_step_and_interrupts_the_turn() {
    let fixture = pi_fixture();
    fs::write(fixture.home.path().join("crash-pi"), "").unwrap();
    fixture.create_wave();
    let prepared = crate::support::prepare_native_conversation(
        &fixture.home.path().join("machine/loopflow.db"),
        fixture.repo.path(),
        "pi",
        None,
        "Crash after a paid model step",
    );
    let output = fixture
        .command()
        .args(["-i", "resume", &prepared])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let session = fixture.session();
    let db = machine_db(fixture.home.path());
    let (count, tokens): (i64, i64) = db.query_row(
        "SELECT count(*), total_input_tokens FROM history.turns WHERE session_id=?1 AND usage_at IS NOT NULL",
        [&session], |row| Ok((row.get(0)?, row.get(1)?))).unwrap();
    assert_eq!((count, tokens), (1, 13));
    // The exit read closes the turn the transcript left open.
    let statuses: Vec<String> = db
        .prepare("SELECT status FROM history.turns WHERE session_id=?1 AND ended_at IS NOT NULL")
        .unwrap()
        .query_map([&session], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(statuses, ["interrupted"]);
}

#[test]
fn pi_unsaved_start_allows_a_headless_turn_but_a_deleted_file_refuses_it() {
    for managed in [false, true] {
        let fixture = pi_fixture();
        let id = if managed {
            let id = fixture.prepare_request("pi");
            fs::write(fixture.home.path().join("machine/empty-pi"), "exit").unwrap();
            let failed = fixture
                .command()
                .args(["-i", "resume", &id])
                .output()
                .unwrap();
            assert!(!failed.status.success());
            assert!(fixture.threads(&id).1.is_some());
            id
        } else {
            let provider = fixture.home.path().join("bin/pi");
            let original = fs::read(&provider).unwrap();
            fs::write(&provider, "#!/bin/sh\nexit 9\n").unwrap();
            let failed = fixture
                .command()
                .args(["-i", ":", "Initial input"])
                .output()
                .unwrap();
            assert!(!failed.status.success());
            fs::write(&provider, original).unwrap();
            fixture.session()
        };
        assert_eq!(fixture.threads(&id).0, None);
        let launch = fixture.run(&["-b", "steer", &id, "continue here"]);
        assert!(!args(&launch).contains(&"--session"));
        let saved = fixture.threads(&id).0.unwrap();
        fs::remove_file(saved).unwrap();
        let failed = fixture
            .command()
            .args(["-b", "steer", &id, "again"])
            .output()
            .unwrap();
        assert!(!failed.status.success());
        let stderr = String::from_utf8_lossy(&failed.stderr);
        assert!(
            stderr.contains("Pi conversation file is missing"),
            "{stderr}"
        );
    }
}

#[test]
fn pi_native_failed_start_reopens_without_replacing_the_loopflow_session() {
    let fixture = pi_fixture();
    let id = fixture.prepare_request("pi");
    fs::write(fixture.home.path().join("machine/empty-pi"), "kill-holder").unwrap();
    let failed = fixture
        .command()
        .args(["-i", "resume", &id])
        .output()
        .unwrap();
    assert!(!failed.status.success(), "{failed:?}");
    assert!(
        fixture.home.path().join("machine/holder-killed").exists(),
        "{failed:?}"
    );
    let (saved, selected) = fixture.threads(&id);
    assert_eq!(saved, None);
    assert!(selected.unwrap().ends_with("abandoned.jsonl"));
    let resumed = fixture
        .command()
        .args(["-i", "resume", &id])
        .output()
        .unwrap();
    success(&resumed);
    assert_eq!(fixture.session(), id);
    let db = machine_db(fixture.home.path());
    let sessions: i64 = db
        .query_row(
            "SELECT count(*) FROM agent_sessions WHERE provider='pi'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(sessions, 1);
    assert_eq!(pi_final_answer(&fixture, &id), "native answer");
}

/// What `lf session show --final` prints for a Session, read from Pi's file.
fn pi_final_answer(fixture: &Fixture, session: &str) -> String {
    let output = fixture
        .command()
        .args(["session", "show", session, "--final"])
        .output()
        .unwrap();
    success(&output);
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

#[test]
fn native_auth_owns_launches_with_a_populated_catalog() {
    for provider in ["claude", "codex"] {
        for task_owned in [false, true] {
            let fixture = Fixture::new(provider);
            let machine = fixture.home.path().join("machine");
            let _env = support::EnvGuard::with_lf_home(&[], &machine);
            let native = fixture.home.path().join(format!(".{provider}"));
            fs::create_dir_all(&native).unwrap();
            let credential = if provider == "claude" {
                ".credentials.json"
            } else {
                "auth.json"
            };
            let login = native.join(credential);
            let bytes = br#"{"fixture_login":"A"}"#;
            fs::write(&login, bytes).unwrap();
            let saved = machine.join(format!("accounts/{provider}/saved"));
            fs::create_dir_all(&saved).unwrap();
            fs::write(saved.join(credential), br#"{"fixture_login":"B"}"#).unwrap();
            let db = rusqlite::Connection::open(machine.join("loopflow.db")).unwrap();
            db.execute("INSERT INTO provider_accounts(provider,account_id,home,credential_state,utilization_percent,cooldown_until,cooldown_reason,created_at,updated_at) VALUES(?1,'saved',?2,'missing',100,4000000000,'fixture',1,1)",
                rusqlite::params![provider, saved.to_str().unwrap()]).unwrap();
            // Released preferences stay readable but have no launch authority.
            fs::write(machine.join("config.yaml"), format!("account: {{{provider}: [saved]}}\naccounts: {{{provider}: {{saved: {{login_email: saved@example.com}}}}}}\n")).unwrap();
            let executable = fixture.home.path().join("bin").join(provider);
            let source = if provider == "claude" {
                let original = fs::read_to_string(&executable).unwrap();
                original.replace(
                    "args = sys.argv[1:]",
                    r#"args = sys.argv[1:]
if '--version' not in args:
    assert os.environ['CLAUDE_CONFIG_DIR'] == os.environ['HOME']+'/.claude'
    assert 'LF_PROVIDER_ACCOUNT_ID' not in os.environ
    try:
        auth = json.load(open(os.environ['CLAUDE_CONFIG_DIR']+'/.credentials.json'))
    except FileNotFoundError:
        sys.stdin.readline()
        print('native login required', file=sys.stderr); sys.exit(34)
    # An exported API key never reaches Claude: it bills the native login.
    assert 'ANTHROPIC_API_KEY' not in os.environ
    with open(os.environ['HOME']+'/auth-seen.json','w') as out: json.dump(auth,out)
"#,
                )
            } else {
                support::codex_app_server_script(
                    "done",
                    r#"
[ "$CODEX_HOME" = "$HOME/.codex" ] || exit 35
[ -z "$LF_PROVIDER_ACCOUNT_ID" ] || exit 36
[ -z "${OPENAI_API_KEY+set}" ] || exit 37
if [ ! -f "$CODEX_HOME/auth.json" ]; then
    # A socket close would model a transport failure, not a rejected login.
    read -r initialize
    printf 'initialize\n' >> "$HOME/signed-out-launches"
    echo '{"jsonrpc":"2.0","id":1,"error":{"code":-32000,"message":"native login required"}}'
    exit 0
fi
cp "$CODEX_HOME/auth.json" "$HOME/auth-seen.json"
"#,
                )
            };
            let source = if provider == "claude" {
                source.replace("    message['session_id'] = token", "    print(json.dumps({'type':'rate_limit_event','rate_limit_info':{'status':'allowed_warning','utilization':1.0}}), flush=True)\n    message['session_id'] = token")
            } else {
                source.replace("read -r turn_start", "read -r turn_start\necho '{\"method\":\"account/rateLimits/updated\",\"params\":{\"rateLimits\":{\"primary\":{\"usedPercent\":100,\"windowDurationMins\":300}}}}'")
            };
            fs::write(&executable, source).unwrap();
            let task = task_owned.then(|| {
                let base = Command::new("git")
                    .args(["rev-parse", "HEAD"])
                    .current_dir(fixture.repo.path())
                    .output()
                    .unwrap();
                support::register_task_without_pr(
                    &machine,
                    fixture.repo.path(),
                    "main",
                    String::from_utf8(base.stdout).unwrap().trim(),
                )
                .task
            });
            let mut command = fixture.command();
            command.arg("-b").env(
                if provider == "claude" {
                    "ANTHROPIC_API_KEY"
                } else {
                    "OPENAI_API_KEY"
                },
                "fixture-native-api-key",
            );
            if let Some(task) = &task {
                command.args(["--work", task.id.as_str()]);
            }
            success(&command.args([":", "finish the fixture"]).output().unwrap());
            let session = fixture.session();
            let thread = || {
                db.query_row(
                    "SELECT provider_thread FROM agent_sessions WHERE id=?1",
                    [&session],
                    |row| row.get::<_, String>(0),
                )
                .unwrap()
            };
            assert!(!thread().is_empty());
            let seen: Value = serde_json::from_slice(
                &fs::read(fixture.home.path().join("auth-seen.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(seen["fixture_login"], "A");
            assert_eq!(fs::read(&login).unwrap(), bytes);
            assert_eq!(
                fs::read(saved.join(credential)).unwrap(),
                br#"{"fixture_login":"B"}"#
            );
            let state: (String, i64, Option<i64>) = db.query_row("SELECT credential_state,cooldown_until,last_selected_at FROM provider_accounts WHERE provider=?1 AND account_id='saved'", [provider], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?))).unwrap();
            assert_eq!(state, ("missing".into(), 4000000000, None));
            let claims: i64 = db
                .query_row(
                    "SELECT COUNT(*) FROM provider_session_accounts",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(claims, 0);
            // Removing the native login reaches the provider's own error, despite B.
            fs::remove_file(&login).unwrap();
            let failed = fixture
                .command()
                .args(["-b", ":", "try without login"])
                .output()
                .unwrap();
            assert!(!failed.status.success());
            assert!(
                String::from_utf8_lossy(&failed.stderr).contains("native login required"),
                "{provider}, Task={task_owned}: {}",
                String::from_utf8_lossy(&failed.stderr)
            );
            if provider == "codex" {
                assert_eq!(
                    fs::read_to_string(fixture.home.path().join("signed-out-launches")).unwrap(),
                    "initialize\n"
                );
            }
        }
    }
}
