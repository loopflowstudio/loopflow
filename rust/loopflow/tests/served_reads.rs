//! Native client operations through the real server match the CLI.

mod isolated_lf;
mod support;

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::time::Duration;

use isolated_lf::{isolated_lf, isolated_read as read, Server};
use loopflow_test_support::TestRepo;
use serde_json::Value;
use support::{register_task_with_pr, EnvGuard};

#[cfg(target_os = "linux")]
#[test]
fn container_connects_share_one_server_and_restart_it_after_exit() {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::process::{Command, Stdio};

    let home = tempfile::tempdir().unwrap();
    let machine = home.path().join("machine");
    let write_tool = |name: &str, script: &str| {
        let path = home.path().join(name);
        fs::write(&path, script).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    };
    write_tool(
        "systemctl",
        "#!/bin/sh\necho 'Failed to connect to user scope bus: No medium found' >&2\nexit 1\n",
    );
    let binary = env!("CARGO_BIN_EXE_lf");
    let launcher = write_tool("launch", &format!(
        "#!/bin/sh\n[ \"$*\" != \"server run\" ] || echo $$ >> \"$LF_HOME/starts\"\nexec '{binary}' \"$@\"\n"
    ));
    let lf = || {
        let mut command = Command::new(binary);
        command
            .env_clear()
            .env("HOME", home.path())
            .env("LF_HOME", &machine)
            .env("LF_BIN", &launcher)
            .env("PATH", format!("{}:/usr/bin:/bin", home.path().display()))
            .current_dir(home.path());
        command
    };
    // A first server waits out first-open migrations before it answers, which
    // a debug build can take longer than the readiness deadline to finish.
    let migrated = lf()
        .args(["desktop", "portfolio", "--json"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        migrated.status.success(),
        "{}",
        String::from_utf8_lossy(&migrated.stderr)
    );
    let connect = || {
        let mut child = lf()
            .args(["server", "connect"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"{\"type\":\"status\"}\n")
            .unwrap();
        child
    };
    let instance = |child: std::process::Child| {
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let status: Value = serde_json::from_slice(&output.stdout).unwrap();
        status["instance"].as_str().unwrap().to_owned()
    };
    // Each PID comes from this home's own launcher. Clean up on assertion failure too.
    struct Starts(std::path::PathBuf);
    impl Starts {
        fn stop(&self) -> usize {
            let Ok(recorded) = fs::read_to_string(&self.0) else {
                return 0;
            };
            fs::remove_file(&self.0).unwrap();
            for pid in recorded.lines() {
                let _ = Command::new("/bin/kill").args(["-TERM", pid]).status();
            }
            recorded.lines().count()
        }
    }
    impl Drop for Starts {
        fn drop(&mut self) {
            self.stop();
        }
    }
    let starts = Starts(machine.join("starts"));
    let first = connect();
    let second = connect();
    let initial = instance(first);
    assert_eq!(instance(second), initial);
    assert_eq!(starts.stop(), 1);
    let directory = loopflow_execution::transport::directory(&machine).unwrap();
    let lock = fs::File::open(directory.join("machine.lock")).unwrap();
    fs2::FileExt::lock_exclusive(&lock).unwrap();
    drop(lock);
    assert_ne!(instance(connect()), initial);
    assert_eq!(starts.stop(), 1);
    assert!(machine.join("logs/server.log").is_file());
}

#[test]
fn a_dev_rental_keeps_its_stream_and_receives_the_callers_skill_routes() {
    use loopflow_execution::config::remote;

    let repo = TestRepo::new();
    let caller = tempfile::tempdir().unwrap();
    let profile = {
        let _env = EnvGuard::with_home(&[], Some(caller.path()));
        std::env::set_var("LF_HOME", caller.path());
        fs::write(
            caller.path().join("config.yaml"),
            "stream: stable\n\
             forward: {env: [TEST_TOKEN]}\n\
             default_agent: codex:general\n\
             skills: {probe: {agents: [codex:small]}}\n\
             yolo: true\n",
        )
        .unwrap();
        remote::outgoing(None, "caller").unwrap()
    };
    assert!(profile.global.get("stream").is_none());
    assert!(profile.global.get("forward").is_none());
    repo.create_file(".lf/skills/probe.md", "Probe.");

    for (local, conflict) in [
        ("", false),
        ("skill: {probe: {agents: [codex:small]}}\n", false),
        ("yolo: false\ntheme: Linen\n", true),
    ] {
        let home = tempfile::tempdir().unwrap();
        let _env = EnvGuard::with_home(&[], Some(home.path()));
        std::env::set_var("LF_HOME", home.path().canonicalize().unwrap());
        let file = home.path().join("config.yaml");
        fs::write(&file, format!("stream: dev\n{local}")).unwrap();
        let _server = Server::start(repo.path(), home.path());
        let assert_saved = |model: &str| {
            let show = read(
                repo.path(),
                home.path(),
                &["config", "show", "--skill", "probe", "--json"],
                None,
            );
            let shown: Value = serde_json::from_str(&show).unwrap();
            assert_eq!(shown[0]["settings"]["agent"]["value"], model);
            let general = read(repo.path(), home.path(), &["config", "show"], None);
            assert!(general.contains("codex:general"), "{general}");
            let records: Value = serde_json::from_str(&read(
                repo.path(),
                home.path(),
                &["config", "retained"],
                None,
            ))
            .unwrap();
            let receipt = &records[0]["receipt"];
            assert_eq!(receipt["applied"]["skills"]["probe"]["agents"][0], model);
            assert_eq!(
                receipt["status"],
                if conflict { "conflict" } else { "retained" }
            );
            let saved: serde_yaml_ng::Value =
                serde_yaml_ng::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
            assert_eq!(saved["stream"], "dev");
            assert_eq!(saved["yolo"], !conflict);
            if conflict {
                assert_eq!(saved["theme"], "Linen");
            }
        };
        let mut profile = profile.clone();
        let initial = serde_json::to_string(&profile).unwrap();
        read(
            repo.path(),
            home.path(),
            &["install", "server", "--profile-stdin"],
            Some(&initial),
        );
        assert_saved("codex:small");

        profile.global["skills"]["probe"]["agents"][0] = "codex:updated".into();
        profile.revision += 1;
        {
            let input = serde_json::to_string(&profile).unwrap();
            let _profile = loopflow_execution::config::environment::EnvVarGuard::set(
                remote::PROFILE_ENV,
                &input,
            );
            remote::receive(Some(repo.path())).unwrap();
        }
        assert_saved("codex:updated");
    }
}

#[test]
fn configuration_readiness_recognizes_an_older_server_for_replacement() {
    use std::io::Read;
    use std::os::unix::net::UnixListener;

    let home = tempfile::tempdir().unwrap();
    let _env = EnvGuard::with_home(&[], Some(home.path()));
    std::env::set_var("LF_HOME", home.path().canonicalize().unwrap());
    let listener = UnixListener::bind(loopflow::server::socket_path().unwrap()).unwrap();
    // A revision-1 listener reads the probe's first bytes as an absurd frame
    // length and closes without answering.
    let older = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut header = [0; 4];
        socket.read_exact(&mut header).unwrap();
        assert_eq!(&header, b"{\"ty");
    });
    let status = loopflow_execution::machine::client::status().unwrap();
    older.join().unwrap();
    assert!(!status.ready);
    assert!(status.listening);
    assert!(status.instance.is_none());
    assert!(status.revision.is_none());
    assert!(status.error.unwrap().contains("older protocol"));
    assert!(!home.path().join("loopflow.db").exists());
}

#[test]
fn describe_prints_the_protocol_with_no_server_and_no_store() {
    let home = tempfile::tempdir().unwrap();
    let repo = TestRepo::new();
    let described: Value = serde_json::from_str(&read(
        repo.path(),
        home.path(),
        &["server", "describe", "--json"],
        None,
    ))
    .unwrap();
    assert_eq!(described, loopflow::server::schema::describe());
    let summary = read(repo.path(), home.path(), &["server", "describe"], None);
    assert!(summary.starts_with("Server protocol revision"), "{summary}");
    assert!(!home.path().join("loopflow.db").exists());
}

#[test]
fn session_transcript_cli_and_server_keep_live_keys_and_read_cut_text() {
    use std::io::Write;

    use loopflow::lf::commands::read::Read;
    use loopflow::server::wire::Operation;
    use loopflow_execution::engine::{Error, ErrorCode};
    use loopflow_execution::machine::client::Connection;
    use serde_json::json;

    let home = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let _env = EnvGuard::with_home(&[], Some(home.path()));
    std::env::set_var("LF_HOME", home.path());
    let repo = TestRepo::new();
    let id = "session_00000000000040008000000000000000";
    let native = "0199a213-81c0-7800-8aa1-bbab2a035a53";
    let db = home.path().join("loopflow.db");
    let store = loopflow_execution::store::open_sqlite(&db).unwrap();
    let mut session = store.test_session(id, &loopflow_storage::session_record::new_artifact_key());
    let expected = session.captured;
    session.provider = Some("claude".into());
    session.artifact_key = Some(loopflow_storage::session_record::new_artifact_key());
    let capture = store
        .replace_session_input_prepared(expected, session, None, None)
        .unwrap()
        .captured
        .unwrap();
    store
        .execute_history(
            "INSERT INTO turns(session_id,provider_thread,provider_turn,started_at,captured_event)
         VALUES(?1,?2,'claude-turn',1,?3)",
            rusqlite::params![id, native, capture],
        )
        .unwrap();
    let ledger = rusqlite::Connection::open(&db).unwrap();
    ledger.execute(
        "UPDATE agent_sessions SET provider='claude', provider_thread=?1, agent_exit_code=0 WHERE id=?2",
        [native, id],
    ).unwrap();

    let path = home
        .path()
        .join(format!(".claude/projects/-fixture/{native}.jsonl"));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut source = fs::File::create(&path).unwrap();
    writeln!(source, "{}", json!({"type":"user","userType":"external","uuid":"u","message":{"content":"opening request"}})).unwrap();
    for i in 0..70 {
        writeln!(source, "{}", json!({"type":"assistant","uuid":format!("a{i}"),"message":{"id":format!("m{i}"),"content":[{"type":"text","text":format!("progress {i}")}]}})).unwrap();
    }
    writeln!(source, "{}", json!({"type":"assistant","uuid":"tool","message":{"content":[{"type":"tool_use","id":"call","name":"read","input":{"path":"file"}}]}})).unwrap();
    let output = "🦊€\t".repeat(18_000);
    let result = json!({"type":"user","uuid":"r","message":{"content":[{"type":"tool_result","tool_use_id":"call","content":output}]}});
    write!(source, "{result}").unwrap();

    let _server = Server::start(repo.path(), home.path());
    let mut connection = Connection::open().unwrap();
    connection
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let tail = Read::SessionTranscript {
        session_id: id.into(),
        work_id: None,
        before: None,
        machine: None,
    };
    let compare = |query: Read| {
        let argv = query.argv().unwrap();
        let argv = argv.iter().map(String::as_str).collect::<Vec<_>>();
        let printed = read(repo.path(), home.path(), &argv, None);
        assert!(printed.trim_end().len() <= 262_144);
        let served = server_read(query);
        assert_eq!(serde_json::from_str::<Value>(&printed).unwrap(), served);
        served
    };
    let initial = compare(tail.clone());
    assert_eq!(initial["conversation"]["content"]["kind"], "read");
    assert_eq!(initial["conversation"]["window"]["trailing_partial"], true);
    let tool = |page: &Value| {
        page["conversation"]["content"]["turns"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|turn| turn["items"].as_array().unwrap())
            .find(|item| item["content"]["kind"] == "tool")
            .unwrap()
            .clone()
    };
    let pending = tool(&initial);
    assert_eq!(pending["content"]["status"], "running");
    assert!(pending["content"]["output"].is_null());
    let before = initial["conversation"]["window"]["older"].as_str().unwrap();
    let older = Read::SessionTranscript {
        session_id: id.into(),
        work_id: None,
        before: Some(before.into()),
        machine: None,
    };
    assert_eq!(
        compare(older.clone())["conversation"]["content"]["turns"][0]["items"][0]["content"]
            ["body"]["text"],
        "opening request"
    );
    assert!(read(
        repo.path(),
        home.path(),
        &["session", "transcript", id],
        None
    )
    .contains("--before"));

    let subscription = connection.subscribe(tail.clone()).unwrap();
    assert_eq!(
        connection.reading(&subscription).unwrap().unwrap()["body"],
        initial
    );
    struct ChildStream(std::process::Child);
    impl Drop for ChildStream {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let mut cli = ChildStream(isolated_lf(
        repo.path(),
        home.path(),
        &["session", "transcript", id, "--json", "--subscribe"],
    ));
    let stdout = cli.0.stdout.take().unwrap();
    let (frames, receive) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            if frames.send(line).is_err() {
                break;
            }
        }
    });
    let cli_body = || {
        let line = receive
            .recv_timeout(Duration::from_secs(10))
            .unwrap()
            .unwrap();
        let frame: Value = serde_json::from_str(&line).unwrap();
        assert!(frame["unavailable"].is_null(), "{frame}");
        frame["body"].clone()
    };
    assert_eq!(cli_body(), initial);
    writeln!(source).unwrap();
    let updated = connection.reading(&subscription).unwrap().unwrap()["body"].clone();
    assert_eq!(cli_body(), updated);
    assert_eq!(updated["conversation"]["window"]["trailing_partial"], false);
    let resolved = tool(&updated);
    assert_eq!(resolved["key"], pending["key"]);
    assert_eq!(resolved["content"]["status"], "completed");
    let preview = &resolved["content"]["output"];
    assert_eq!(preview["total_bytes"], output.len());
    let mut assembled = preview["text"].as_str().unwrap().to_owned();
    let mut token = preview["more"].as_str().unwrap().to_owned();
    let chunk_read = Read::SessionTranscriptChunk {
        session_id: id.into(),
        work_id: None,
        more: token.clone(),
        machine: None,
    };
    let first_chunk = compare(chunk_read.clone());
    assert_eq!(
        read(
            repo.path(),
            home.path(),
            &["session", "transcript", id, "--more", &token],
            None
        ),
        first_chunk["text"].as_str().unwrap()
    );
    let mut chunk = first_chunk;
    loop {
        assert_eq!(chunk["offset"], assembled.len());
        assert_eq!(chunk["total_bytes"], output.len());
        assembled.push_str(chunk["text"].as_str().unwrap());
        let Some(more) = chunk["more"].as_str() else {
            break;
        };
        token = more.to_owned();
        chunk = compare(Read::SessionTranscriptChunk {
            session_id: id.into(),
            work_id: None,
            more: token.clone(),
            machine: None,
        });
    }
    assert_eq!(assembled, output);

    let pi = home.path().join("next.jsonl");
    fs::write(&pi, "{\"type\":\"message\",\"id\":\"next\",\"parentId\":null,\"message\":{\"role\":\"user\",\"content\":\"next thread\"}}\n").unwrap();
    ledger
        .execute(
            "UPDATE agent_sessions SET provider='pi', provider_thread=?1 WHERE id=?2",
            [pi.to_str().unwrap(), id],
        )
        .unwrap();
    let cutover = connection.reading(&subscription).unwrap().unwrap()["body"].clone();
    assert_eq!(cli_body(), cutover);
    assert_eq!(
        cutover["conversation"]["agent_session_id"],
        pi.to_str().unwrap()
    );
    assert_ne!(
        cutover["conversation"]["window"]["source_gen"],
        updated["conversation"]["window"]["source_gen"]
    );
    drop(cli);
    reader.join().unwrap();

    let earlier = compare(Read::SessionTranscript {
        session_id: id.into(),
        work_id: None,
        machine: None,
        before: Some(
            cutover["conversation"]["window"]["older"]
                .as_str()
                .unwrap()
                .into(),
        ),
    });
    assert_eq!(earlier["conversation"], updated["conversation"]);
    assert_eq!(earlier["session"], cutover["session"]);
    let replacement = path.with_extension("replacement");
    fs::write(&replacement, b"{}\n").unwrap();
    fs::rename(replacement, path).unwrap();
    let expired = connection
        .request(Operation::Read(older.clone()))
        .unwrap_err()
        .downcast::<Error>()
        .unwrap();
    assert_eq!(
        (expired.code, expired.message.as_str()),
        (ErrorCode::Invalid, "cursor_expired")
    );

    for query in [older, chunk_read] {
        let mut argv = query.argv().unwrap();
        argv.push("--subscribe".into());
        let cli = isolated_lf(repo.path(), home.path(), &argv)
            .wait_with_output()
            .unwrap();
        assert!(!cli.status.success());
        assert!(String::from_utf8_lossy(&cli.stderr).contains("cannot be used with"));
        let error = connection
            .subscribe(query)
            .unwrap_err()
            .downcast::<Error>()
            .unwrap();
        assert_eq!(error.code, ErrorCode::Invalid);
    }
    let missing = Read::SessionTranscript {
        session_id: "missing".into(),
        work_id: None,
        before: None,
        machine: None,
    };
    let error = connection
        .request(Operation::Read(missing.clone()))
        .unwrap_err()
        .downcast::<Error>()
        .unwrap();
    assert_eq!(error.code, ErrorCode::NotFound);
    assert_eq!(error.data, Some(json!({"id":"missing"})));
    let error = connection
        .subscribe(missing)
        .unwrap_err()
        .downcast::<Error>()
        .unwrap();
    assert_eq!(error.code, ErrorCode::NotFound);
    let error = connection
        .request(Operation::Read(Read::SessionTranscript {
            session_id: id.into(),
            work_id: None,
            before: Some("bad token".into()),
            machine: None,
        }))
        .unwrap_err()
        .downcast::<Error>()
        .unwrap();
    assert_eq!(error.code, ErrorCode::Invalid);
    assert_eq!(error.message, "cursor_expired");
}

#[test]
fn session_transcript_tracks_the_effective_agent_and_its_model_socket() {
    use std::os::unix::net::UnixListener;

    use loopflow::lf::commands::read::Read;
    use loopflow::server::wire::ServerOperation;
    use loopflow_execution::machine::client::Connection;
    use loopflow_execution::process::{attachment, os_process};
    use loopflow_storage::session::TurnRoute;
    use serde_json::json;

    let home = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let _env = EnvGuard::with_home(&[], Some(home.path()));
    std::env::set_var("LF_HOME", home.path());
    let repo = TestRepo::new();
    let store = loopflow_execution::store::open_sqlite(&home.path().join("loopflow.db")).unwrap();
    let id = "session_00000000000040008000000000000000";
    store.test_session(id, &loopflow_storage::session_record::new_artifact_key());
    let server = Server::start(repo.path(), home.path());
    let mut client = Connection::open().unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let query = Read::SessionTranscript {
        session_id: id.into(),
        work_id: None,
        before: None,
        machine: None,
    };
    let subscription = client.subscribe(query).unwrap();
    let read_session = |client: &mut Connection, stage: &str| {
        let frame = client
            .reading(&subscription)
            .unwrap_or_else(|error| panic!("{stage}: {error:#}"))
            .unwrap();
        assert!(frame["unavailable"].is_null(), "{stage}: {frame}");
        frame["body"]["session"].clone()
    };
    assert!(read_session(&mut client, "before any agent")["harness"].is_null());

    let queued = client
        .request(ServerOperation::SessionSwitch {
            session: id.into(),
            work: None,
            machine: None,
            agent: "claude:sonnet".into(),
            confirm_restart: false,
        })
        .unwrap();
    assert_eq!(queued.result["outcome"], "updated_for_next_start");
    let stopped = read_session(&mut client, "queued for next open");
    assert_eq!(stopped["harness"], "claude");
    assert_eq!(stopped["model"], "sonnet");
    assert!(stopped["model_switch"].is_null());

    let attachment =
        attachment::claim_session_attachment(&store, id, None, &store.test_lf_process()).unwrap();
    store
        .record_session_agent(
            id,
            &attachment,
            "pi",
            Some("openai/old"),
            &TurnRoute {
                agent: "pi:openai/old".into(),
                fallback_reason: None,
            },
        )
        .unwrap();
    let thread = home.path().join("native.jsonl");
    store
        .record_session_connection(id, &attachment, "unused", &thread.to_str().unwrap().into())
        .unwrap();
    let pid = std::process::id();
    let started_at = os_process::process_started_at(pid).unwrap().unwrap();
    store
        .record_agent_process_identity(id, &attachment, pid, started_at)
        .unwrap();
    let mut running = read_session(&mut client, "agent started");
    while running["model_switch"].is_null() {
        running = read_session(&mut client, "agent started");
    }
    assert_eq!(running["harness"], "pi");
    assert_eq!(running["model"], "openai/old");
    assert_eq!(running["model_switch"], "restart_required");

    let socket = server
        .socket
        .with_file_name(format!("model-{}.sock", attachment.agent_process_id));
    let listener = UnixListener::bind(&socket).unwrap();
    let live = read_session(&mut client, "model socket appeared");
    assert_eq!(live["model_switch"], "live_model_switch");
    assert_eq!(live["model"], "openai/old");
    drop(listener);
    fs::remove_file(socket).unwrap();
    assert_eq!(
        read_session(&mut client, "model socket removed")["model_switch"],
        json!("restart_required")
    );
}

#[test]
fn headless_session_transcript_and_steering_follow_the_recorded_end() {
    use loopflow::lf::commands::{read::Read, write::Write};
    use loopflow::server::wire::ServerOperation;
    use loopflow_execution::engine::steer::SteerReceipt;
    use loopflow_execution::engine::{Error, ErrorCode};
    use loopflow_execution::machine::client::Connection;
    use loopflow_model::contract::SteerTarget;

    let home = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let _env = EnvGuard::with_home(&[], Some(home.path()));
    std::env::set_var("LF_HOME", home.path());
    let repo = TestRepo::new();
    let database = home.path().join("loopflow.db");
    let store = loopflow_execution::store::open_sqlite(&database).unwrap();
    let session = "session_00000000000040008000000000000000";
    store.test_session(
        session,
        &loopflow_storage::session_record::new_artifact_key(),
    );

    // Keep pickup in the test's hands. The server must not reopen this worker.
    let ledger = rusqlite::Connection::open(&database).unwrap();
    ledger
        .execute(
            "UPDATE agent_sessions SET interactive=0, skill='implement' WHERE id=?1",
            [session],
        )
        .unwrap();

    let _server = Server::start(repo.path(), home.path());
    let mut connection = Connection::open().unwrap();
    connection
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let transcript = connection
        .subscribe(Read::SessionTranscript {
            session_id: session.into(),
            work_id: None,
            before: None,
            machine: None,
        })
        .unwrap();
    let running = connection.reading(&transcript).unwrap().unwrap()["body"].clone();
    assert_eq!(
        running["session"],
        serde_json::json!({"interactive": false, "title": "Retained", "skill": "implement", "ended_at": null,
                           "harness": null, "model": null, "model_switch": null})
    );
    assert!(running["conversation"].is_null());
    let write = |message: &str| Write::SteerSend {
        target: SteerTarget::Session {
            session_id: session.into(),
        },
        body: message.into(),
        delivery: loopflow_storage::steer::SteerDeliveryMode::Immediate,
        work_id: None,
        machine: None,
    };
    let preview = connection
        .query(ServerOperation::SteerPreview {
            target: SteerTarget::Session {
                session_id: session.into(),
            },
            machine: None,
        })
        .unwrap()
        .result;
    let receipt: SteerReceipt = serde_json::from_value(
        connection
            .request(write("Keep it readable"))
            .unwrap()
            .result,
    )
    .unwrap();
    let query = Read::SteerGet {
        steer_id: receipt.steer_id.clone(),
        work_id: None,
        machine: None,
    };
    assert!(server_read(Read::SteerGet {
        steer_id: "11111111-1111-4111-8111-111111111111".parse().unwrap(),
        work_id: None,
        machine: None
    })
    .is_null());
    let saved = server_read(query.clone());
    assert_eq!(saved["id"], receipt.steer_id.to_string());
    assert_eq!(saved["body"], "Keep it readable");
    assert_eq!(saved["deliveries"], preview["sessions"]);
    assert_eq!(
        saved["deliveries"],
        serde_json::json!(receipt.delivery.sessions)
    );
    assert_eq!(saved["sentence"], receipt.delivery.sentence);
    assert_eq!(
        saved["sentence"],
        format!(
            "Saved {} · {}",
            receipt.steer_id,
            preview["summary"].as_str().unwrap()
        )
    );
    let id = connection.subscribe(query.clone()).unwrap();
    let initial = connection.reading(&id).unwrap().unwrap();
    assert_eq!(initial["body"], saved);
    let revisions = store.revisions().unwrap();
    store
        .deliver_session_steers(session, std::slice::from_ref(&receipt.steer_id))
        .unwrap();
    assert_eq!(store.revisions().unwrap(), revisions);

    let received = connection.reading(&id).unwrap().unwrap();
    let reader = &received["body"]["deliveries"][0];
    assert_eq!(reader["session"], session);
    let sentence = reader["sentence"].as_str().unwrap();
    assert!(sentence.ends_with("already received it"), "{received}");
    assert_eq!(
        received["body"]["sentence"],
        format!("Saved {} · {sentence}", receipt.steer_id)
    );
    assert_eq!(connection.query(query).unwrap().result, received["body"]);

    let repository = loopflow_execution::repository::discover(repo.path()).unwrap();
    let repository_steer = store
        .save_repository_steer(
            &repository,
            "Author",
            "Hold the release",
            loopflow_storage::steer::SteerDeliveryMode::Immediate,
        )
        .unwrap();
    let retraction = connection
        .subscribe(Read::SteerGet {
            steer_id: repository_steer.id.clone(),
            work_id: None,
            machine: None,
        })
        .unwrap();
    let saved = connection.reading(&retraction).unwrap().unwrap();
    assert_eq!(saved["body"]["body"], "Hold the release");
    assert_eq!(saved["body"]["target"], Value::Null);
    connection
        .request(Write::SteerRetract {
            steer_id: repository_steer.id.clone(),
            work_id: None,
            machine: None,
        })
        .unwrap();
    let retracted = connection.reading(&retraction).unwrap().unwrap();
    assert_eq!(retracted["body"]["retractable"], false);
    assert_eq!(
        retracted["body"]["sentence"],
        format!("Retracted {}.", repository_steer.id)
    );

    // There is no new provider output and no Session completion yet. The
    // agent's recorded exit must still wake Chat and stop direct steers.
    ledger
        .execute(
            "UPDATE agent_sessions SET agent_ended_at=42 WHERE id=?1",
            [session],
        )
        .unwrap();
    let ended = connection.reading(&transcript).unwrap().unwrap()["body"].clone();
    let mut expected = running;
    expected["session"]["ended_at"] = 42.into();
    assert_eq!(ended, expected);
    let rejected = connection.request(write("Too late")).unwrap_err();
    let error = rejected.downcast_ref::<Error>().unwrap();
    assert_eq!(error.code, ErrorCode::Invalid);
    assert_eq!(
        error.message,
        format!("Session {session} has ended and reads no more steers")
    );
    assert_eq!(store.session_steers(session, 0, 10).unwrap().items.len(), 1);
    assert!(read(
        repo.path(),
        home.path(),
        &["session", "transcript", session],
        None
    )
    .starts_with("implement · Retained · Headless · Ended\n"));

    ledger
        .execute(
            "UPDATE agent_sessions SET completed_at=43 WHERE id=?1",
            [session],
        )
        .unwrap();
    expected["session"]["ended_at"] = 43.into();
    assert_eq!(
        connection.reading(&transcript).unwrap().unwrap()["body"],
        expected
    );
}

#[test]
fn session_turn_diff_endpoints_open_in_task_diff() {
    use loopflow::lf::commands::read::Read;
    use loopflow_execution::git::turn_snapshots::{self, Boundary};
    use loopflow_execution::machine::client::Connection;
    use loopflow_model::contract::SessionTurnDiff;

    let home = tempfile::tempdir().unwrap();
    let _env = EnvGuard::with_home(&[], Some(home.path()));
    std::env::set_var("LF_HOME", home.path().canonicalize().unwrap());
    let repo = TestRepo::new();
    let cwd = repo.path().canonicalize().unwrap();
    repo.create_file("source.txt", "before\n");
    repo.stage_all();
    repo.commit("Snapshot base");
    let registered = support::register_task_without_pr(home.path(), &cwd, "main", &repo.head_sha());
    let store = loopflow_execution::store::open_sqlite(&home.path().join("loopflow.db")).unwrap();
    let session = store.test_session(
        "session_checkout_diffs",
        &loopflow_storage::session_record::new_artifact_key(),
    );
    store.relocate_session(session.id.as_str(), &cwd).unwrap();
    turn_snapshots::record(&store, &cwd, session.id.clone(), Boundary::Start, None);
    repo.create_file("source.txt", "after\n");
    repo.create_file("new.txt", "new\n");
    turn_snapshots::record(&store, &cwd, session.id.clone(), Boundary::End, None);
    drop(store);

    let _server = Server::start(&cwd, home.path());
    let mut client = Connection::open().unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let request = Read::SessionTurnDiffs {
        session_id: session.id,
        work_id: Some(loopflow_model::id::WorkId::parse(registered.task.id.as_str()).unwrap()),
        machine: None,
    };
    let diffs: Vec<SessionTurnDiff> =
        serde_json::from_value(client.query(&request).unwrap().result).unwrap();
    let [diff] = diffs.as_slice() else {
        panic!("expected one diff: {diffs:?}")
    };
    assert_eq!((diff.files, diff.added, diff.removed), (2, 2, 1));
    let patch = client
        .query(&Read::TaskDiff {
            base: diff.before_oid.clone().unwrap(),
            head: diff.after_oid.clone(),
            issue: "INF-123".into(),
            path: None,
            draft: None,
        })
        .unwrap()
        .result;
    let body = patch["patch"].as_str().unwrap();
    assert!(body.contains("-before\n+after\n"));
    assert!(body.contains("+++ b/new.txt\n"));
}

#[test]
fn session_live_tail_tracks_canonical_flushes_on_either_side_of_a_repaint() {
    use std::io::{Read as _, Write};

    use loopflow::lf::commands::read::Read;
    use loopflow_execution::engine::{Error, ErrorCode};
    use loopflow_execution::machine::client::Connection;
    use loopflow_execution::terminal_holder::wire::Launch;
    use loopflow_execution::transport::registry::{self, Registry, Start};
    use loopflow_execution::transport::wire::{self, Incoming, Request, Tag};
    use loopflow_harness::HarnessKind;
    use loopflow_model::id::LfSessionId;
    use serde_json::json;
    use sha2::{Digest, Sha256};

    let home = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let _env = EnvGuard::with_home(&[], Some(home.path()));
    std::env::set_var("LF_HOME", home.path());
    let repo = TestRepo::new();
    let session = LfSessionId::from("session_00000000000040008000000000000001");
    let native = "0199a213-81c0-7800-8a8b-bbab2a035a53";
    let db = home.path().join("loopflow.db");
    let store = loopflow_execution::store::open_sqlite(&db).unwrap();
    store.test_session(
        session.as_str(),
        &loopflow_storage::session_record::new_artifact_key(),
    );
    let ledger = rusqlite::Connection::open(&db).unwrap();
    ledger
        .execute(
            "UPDATE agent_sessions SET provider='claude', provider_thread=?1 WHERE id=?2",
            [native, session.as_str()],
        )
        .unwrap();

    let path = home
        .path()
        .join(format!(".claude/projects/-fixture/{native}.jsonl"));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let append = |record: Value| {
        let mut source = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .unwrap();
        writeln!(source, "{record}").unwrap();
    };
    append(json!({"type":"system","subtype":"init"}));
    let fifo = home.path().join("screen");
    assert!(std::process::Command::new("/usr/bin/mkfifo")
        .arg(&fifo)
        .status()
        .unwrap()
        .success());
    struct Holder(std::process::Child);
    impl Drop for Holder {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let mut holder = Holder(isolated_lf(repo.path(), home.path(), &["holder", "run"]));
    let mut ready = String::new();
    BufReader::new(holder.0.stdout.take().unwrap())
        .read_line(&mut ready)
        .unwrap();
    let build = ready
        .split_whitespace()
        .nth(1)
        .expect("holder reports its build");
    let registry = Registry::open(build, Default::default()).unwrap();
    let terminal = registry
        .start(Start {
            session: Some(session.clone()),
            request: "live-tail-test".into(),
            launch: Launch {
                command: loopflow_execution::os_process::ProviderLaunch {
                    argv: vec![
                        "/bin/sh".into(),
                        "-c".into(),
                        r#"stty raw -echo
printf 'Working (1s)\r\ncomposer\r\nfooter'
while IFS= read -r frame; do printf '\033[2J\033[H%b' "$frame"; done < "$1""#
                            .into(),
                        "screen".into(),
                        fifo.to_string_lossy().into_owned(),
                    ],
                    cwd: home.path().to_owned(),
                    env: [("PATH".into(), "/usr/bin:/bin".into())].into(),
                    ..Default::default()
                },
                placement: None,
            },
            rows: 24,
            cols: 80,
        })
        .unwrap();
    let mut screen = fs::OpenOptions::new().write(true).open(&fifo).unwrap();
    registry.close();

    let _server = Server::start(repo.path(), home.path());
    let connect = || {
        let connection = Connection::open().unwrap();
        connection
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        connection
    };
    let mut mac = connect();
    let mut phone = connect();
    let query = Read::SessionLiveTail {
        session_id: session.clone(),
        work_id: None,
        machine: None,
    };
    let mac_id = mac.subscribe(&query).unwrap();
    let phone_id = phone.subscribe(&query).unwrap();
    let reading = |client: &mut Connection, id: &str, expected: &Value| {
        let frame = client
            .reading(id)
            .unwrap_or_else(|error| panic!("expected {expected} from {id}: {error:#}"))
            .unwrap();
        assert!(frame["unavailable"].is_null(), "{frame}");
        assert_eq!(frame["body"]["session_id"], session.as_str());
        frame["body"].clone()
    };
    let mut both = |expected: Value| {
        let reading_on_mac = reading(&mut mac, &mac_id, &expected);
        assert_eq!(reading_on_mac["lines"], expected);
        assert_eq!(reading(&mut phone, &phone_id, &expected), reading_on_mac);
        reading_on_mac["transcript_anchor"].clone()
    };
    assert!(both(Value::Null).is_null());
    let unbound = Read::SessionLiveTail {
        session_id: LfSessionId::from("session_unknown_live_tail"),
        work_id: None,
        machine: None,
    };
    let mut one_shot = connect();
    let missing = one_shot.query(unbound).unwrap_err();
    assert_eq!(
        missing.downcast::<Error>().unwrap().code,
        ErrorCode::NotFound
    );
    let transcript = Read::SessionTranscript {
        session_id: session.clone(),
        work_id: None,
        before: None,
        machine: None,
    };
    let mut canonical_client = connect();
    let mut canonical = || {
        let page = canonical_client.query(&transcript).unwrap().result;
        let mut turn = page["conversation"]["content"]["turns"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()
            .clone();
        turn.sort_all_objects();
        let anchor = format!("{:x}", Sha256::digest(serde_json::to_vec(&turn).unwrap()));
        let text = turn["items"]
            .as_array()
            .and_then(|items| items.last())
            .map(|item| item["content"]["body"]["text"].clone())
            .unwrap_or(Value::Null);
        (Value::String(anchor), text)
    };

    append(
        json!({"type":"user","userType":"external","uuid":"u","message":{"content":"show the timing"}}),
    );
    let before = both(json!([]));
    assert_eq!(before, canonical().0);
    let mut paint = |rows: &str| {
        writeln!(screen, r"Working (2s)\r\n{rows}\r\ncomposer\r\nfooter").unwrap();
    };
    let flush = |id: &str, body: &str| {
        append(
            json!({"type":"assistant","uuid":id,"message":{"id":id,"content":[{"type":"text","text":body}]}}),
        );
    };

    // Screen first. The published prose disappears at the canonical advance.
    paint("• The first block is here");
    assert_eq!(both(json!(["• The first block is here"])), before);
    assert_eq!(
        connect().query(&query).unwrap().result["lines"],
        json!(["• The first block is here"])
    );
    flush("first", "The first block is here");
    let after_first = both(json!([]));
    assert_eq!(
        canonical(),
        (after_first.clone(), json!("The first block is here"))
    );
    assert_ne!(after_first, before);
    paint(r"• The first block is here\r\n• Running a tool");
    assert_eq!(both(json!(["• Running a tool"])), after_first);

    // Disk first. The next screen brings the committed block in wrapped rows
    // together with fresh output, so taking the whole repaint as a baseline
    // would hide the fresh row along with the duplicate.
    flush(
        "second",
        "This block is on disk before it reaches the screen",
    );
    let after_second = both(json!([]));
    assert_ne!(after_second, after_first);
    assert_eq!(
        canonical(),
        (
            after_second.clone(),
            json!("This block is on disk before it reaches the screen")
        )
    );
    paint(
        r"• The first block is here\r\n• This block is on disk\r\n  before it reaches the screen\r\n• A tool finished",
    );
    assert_eq!(both(json!(["• A tool finished"])), after_second);

    // Attaching a TUI viewer changes the grid while both Chat watches stay live.
    let mut viewer = registry::connect(&terminal).unwrap();
    viewer
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let attach = Incoming {
        id: 1,
        request: Request::Attach {
            rows: 34,
            cols: 63,
            focused: Some(true),
            name: Some("TUI".into()),
            from: Some(0),
        },
    };
    viewer
        .write_all(&wire::frame(
            Tag::Request,
            &serde_json::to_vec(&attach).unwrap(),
        ))
        .unwrap();
    assert_eq!(both(json!([])), after_second);
    let mut witness = connect();
    let witness_id = witness.subscribe(&query).unwrap();
    assert_eq!(
        reading(&mut witness, &witness_id, &json!([]))["lines"],
        json!([])
    );
    let mut checkpoint = 0;
    for captured in [
        include_str!("fixtures/live_tail/claude_resize.json"),
        include_str!("fixtures/live_tail/codex_resize.json"),
    ] {
        let capture: Value = serde_json::from_str(captured).unwrap();
        for phase in ["resized", "repaint", "later"] {
            checkpoint += 1;
            let rows = capture[phase]["rows"].as_array().unwrap();
            let rows: Vec<_> = rows.iter().map(|row| row.as_str().unwrap()).collect();
            let marker = format!("live-tail-repaint-{checkpoint}");
            paint(&format!(r"{}\033]0;{marker}\007", rows.join(r"\r\n")));
            // The marker travels in PTY output and leaves the screen text alone.
            let mut output = Vec::new();
            while !output
                .windows(marker.len())
                .any(|bytes| bytes == marker.as_bytes())
            {
                let mut header = [0; 5];
                viewer.read_exact(&mut header).unwrap();
                let size = u32::from_be_bytes(header[1..].try_into().unwrap()) as usize;
                let mut payload = vec![0; size];
                viewer.read_exact(&mut payload).unwrap();
                if header[0] == Tag::Out as u8 {
                    output.extend(payload);
                }
            }
            witness.checkpoint(&witness_id, checkpoint).unwrap();
            loop {
                let frame = witness.reading(&witness_id).unwrap().unwrap();
                assert_eq!(frame["body"]["lines"], json!([]), "{phase}");
                assert_eq!(frame["body"]["transcript_anchor"], after_second, "{phase}");
                if frame["answers"] == checkpoint {
                    break;
                }
            }
        }
    }
    // A checkpoint can run before the observer's trailing coalesced snapshot.
    // Keep watching the settled grid for an unsolicited repaint frame.
    witness
        .set_read_timeout(Some(Duration::from_millis(250)))
        .unwrap();
    let quiet = witness.reading(&witness_id).unwrap_err();
    assert!(
        quiet.chain().any(|error| {
            error.downcast_ref::<std::io::Error>().is_some_and(|io| {
                matches!(
                    io.kind(),
                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                )
            })
        }),
        "{quiet:#}"
    );
    drop(witness);
    drop(viewer);
    flush("third", "Canonical output after the resize");
    let after_resize = both(json!([]));
    assert_ne!(after_resize, after_second);
    assert_eq!(after_resize, canonical().0);
    paint("• New output after the resize");
    assert_eq!(both(json!(["• New output after the resize"])), after_resize);

    ledger
        .execute(
            "UPDATE agent_sessions SET interactive=0 WHERE id=?1",
            [session.as_str()],
        )
        .unwrap();
    both(Value::Null);
    ledger
        .execute(
            "UPDATE agent_sessions SET interactive=1 WHERE id=?1",
            [session.as_str()],
        )
        .unwrap();
    both(json!([]));
    append(
        json!({"type":"assistant","uuid":"end","message":{"id":"end","stop_reason":"end_turn","content":[{"type":"text","text":"Finished"}]}}),
    );
    both(Value::Null);
    append(
        json!({"type":"user","userType":"external","uuid":"next","message":{"content":"start another turn"}}),
    );
    both(json!([]));
    paint("• Preview before leaving");
    both(json!(["• Preview before leaving"]));
    drop(mac);
    drop(phone);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while one_shot.query(&query).unwrap().result["lines"] != json!([]) {
        assert!(
            std::time::Instant::now() < deadline,
            "the preview was retained after both clients left"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut rejoined = connect();
    let id = rejoined.subscribe(&query).unwrap();
    assert_eq!(reading(&mut rejoined, &id, &json!([]))["lines"], json!([]));
    let write_rows = |path: &Path, rows: &[Value]| {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut file = fs::File::create(path).unwrap();
        for row in rows {
            writeln!(file, "{row}").unwrap();
        }
    };
    for harness in HarnessKind::ALL {
        let name = harness.as_str();
        let thread = match harness {
            HarnessKind::Claude => native.to_owned(),
            HarnessKind::Codex => {
                let path = home.path().join(format!(
                    ".codex/sessions/2026/12/07/rollout-2026-12-07T12-00-00-{native}.jsonl"
                ));
                write_rows(
                    &path,
                    &[
                        json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"test"}}),
                        json!({"type":"response_item","payload":{"type":"message","role":"user","content":"go"}}),
                    ],
                );
                native.to_owned()
            }
            HarnessKind::Antigravity => {
                let dir = home.path().join(".gemini/antigravity-cli");
                let path = loopflow_harness::transcript::antigravity::file(&dir, native);
                write_rows(
                    &path,
                    &[json!({"type":"USER_INPUT","step_index":1,"content":"go"})],
                );
                native.to_owned()
            }
            HarnessKind::OpenCode => {
                let dir = home.path().join(".local/share/opencode");
                fs::create_dir_all(&dir).unwrap();
                let db = rusqlite::Connection::open(dir.join("opencode.db")).unwrap();
                db.execute_batch(
                    "CREATE TABLE session_message(id TEXT PRIMARY KEY, session_id TEXT NOT NULL,
                        type TEXT NOT NULL, seq INTEGER NOT NULL, time_updated INTEGER NOT NULL, data TEXT NOT NULL);
                     CREATE UNIQUE INDEX session_message_session_seq_idx ON session_message(session_id, seq);",
                ).unwrap();
                db.execute(
                    "INSERT INTO session_message VALUES('user','thread','user',0,1000,?1)",
                    [json!({"text":"go","time":{"created":1000}}).to_string()],
                )
                .unwrap();
                "thread".to_owned()
            }
            HarnessKind::Pi => {
                let path = home.path().join("pi.jsonl");
                write_rows(
                    &path,
                    &[
                        json!({"type":"message","id":"u","parentId":null,"message":{"role":"user","content":"go"}}),
                    ],
                );
                path.to_string_lossy().into_owned()
            }
        };
        ledger.execute(
            "UPDATE agent_sessions SET provider=?1,provider_thread=?2,interactive=0 WHERE id=?3",
            [name, thread.as_str(), session.as_str()],
        ).unwrap();
        let idle = reading(&mut rejoined, &id, &Value::Null);
        assert!(idle["lines"].is_null() && idle["transcript_anchor"].is_null());
        ledger
            .execute(
                "UPDATE agent_sessions SET interactive=1 WHERE id=?1",
                [session.as_str()],
            )
            .unwrap();
        let running = reading(&mut rejoined, &id, &json!([]));
        assert_eq!(running["lines"], json!([]), "{name}");
        assert_eq!(running["transcript_anchor"], canonical().0, "{name}");
        let row = format!("• {name} output");
        paint(&row);
        let expected = json!([row]);
        assert_eq!(reading(&mut rejoined, &id, &expected)["lines"], expected);
    }
    drop(screen);
    let ended = reading(&mut rejoined, &id, &Value::Null);
    assert!(ended["lines"].is_null() && ended["transcript_anchor"].is_null());
}

#[test]
fn session_continuity_transfers_only_on_claim_and_leaves_no_durable_answer() {
    use loopflow::lf::commands::read::Read;
    use loopflow::server::wire::ServerOperation;
    use loopflow_execution::engine::{Error, ErrorCode};
    use loopflow_execution::machine::client::Connection;
    use loopflow_model::contract::{ContinuitySeat, DraftText, TranscriptItemKey};
    use loopflow_model::id::LfSessionId;
    use serde_json::json;

    let home = tempfile::tempdir().unwrap();
    let _env = EnvGuard::with_home(&[], Some(home.path()));
    std::env::set_var("LF_HOME", home.path());
    let repo = TestRepo::new();
    let database = home.path().join("loopflow.db");
    let store = loopflow_execution::store::open_sqlite(&database).unwrap();
    let session = LfSessionId::from("session_00000000000040008000000000000000");
    store.test_session(
        session.as_str(),
        &loopflow_storage::session_record::new_artifact_key(),
    );
    rusqlite::Connection::open(&database)
        .unwrap()
        .execute(
            "UPDATE agent_sessions SET interactive=0 WHERE id=?1",
            [session.as_str()],
        )
        .unwrap();

    let server = Server::start(repo.path(), home.path());
    let connect = || {
        let client = Connection::open().unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        client
    };
    let mut mac = connect();
    let mut phone = connect();
    let query = Read::SessionContinuity {
        session_id: session.clone(),
        work_id: None,
        machine: None,
    };
    let stream = phone.subscribe(query.clone()).unwrap();
    let mac_stream = mac.subscribe(query.clone()).unwrap();
    let reading =
        |client: &mut Connection, id: &str| client.reading(id).unwrap().unwrap()["body"].clone();
    let empty = json!({"session_id": session, "machine_id": store.saved_local_machine().unwrap().id, "draft": null, "handoff": null, "claimed_draft_revision": null});
    assert_eq!(reading(&mut phone, &stream), empty);
    assert_eq!(reading(&mut mac, &mac_stream), empty);
    assert_eq!(mac.query(&query).unwrap().result, empty);
    let revisions = store.revisions().unwrap();

    let mac_seat = ContinuitySeat {
        id: "mac".into(),
        device: "Mac".into(),
    };
    let phone_seat = ContinuitySeat {
        id: "phone".into(),
        device: "iPhone".into(),
    };
    let set = |seat: &ContinuitySeat, text: &str| ServerOperation::SessionDraftSet {
        session_id: session.clone(),
        work_id: None,
        seat: seat.clone(),
        text: DraftText(text.into()),
        machine: None,
    };
    let claim = |seat: &ContinuitySeat| ServerOperation::SessionDraftClaim {
        session_id: session.clone(),
        work_id: None,
        seat: seat.clone(),
        machine: None,
    };
    let error = |result: anyhow::Result<_>| result.unwrap_err().downcast::<Error>().unwrap().code;
    let text = "Open 🦊";
    // A key would store the answer, so the server refuses one on a draft.
    assert_eq!(
        error(mac.request_with_key(set(&mac_seat, text), "not-a-durable-write")),
        ErrorCode::Invalid
    );
    let saved = mac.request(set(&mac_seat, text)).unwrap().result;
    let seen = reading(&mut phone, &stream);
    assert_eq!(seen, saved);
    assert_eq!(seen["draft"]["char_count"], 6);
    assert!(!seen.to_string().contains(text));
    assert_eq!(
        reading(&mut mac, &mac_stream)["draft"]["holder"],
        json!(mac_seat)
    );
    assert_eq!(
        error(phone.request(set(&phone_seat, ""))),
        ErrorCode::Conflict
    );
    assert_eq!(
        error(mac.request(set(&mac_seat, &"é".repeat(32_769)))),
        ErrorCode::Invalid
    );

    let anchor = TranscriptItemKey {
        source_gen: "gen".into(),
        record_locator: "line:8".into(),
        part_ordinal: 2,
    };
    let handoff = |session: LfSessionId| ServerOperation::SessionReadingHandoff {
        session_id: session,
        work_id: None,
        seat: mac_seat.clone(),
        last_read_key: anchor.clone(),
        draft: None,
        expected_draft_revision: None,
        machine: None,
    };
    let stamped = mac.request(handoff(session.clone())).unwrap().result;
    assert_eq!(reading(&mut phone, &stream), stamped);
    assert_eq!(reading(&mut mac, &mac_stream), stamped);
    assert_eq!(stamped["handoff"]["last_read_key"], json!(anchor));
    assert_eq!(stamped["draft"], saved["draft"]);

    let claimed = phone.request(claim(&phone_seat)).unwrap().result;
    assert_eq!(claimed["text"], text);
    assert_eq!(claimed["continuity"]["handoff"], stamped["handoff"]);
    assert_eq!(
        claimed["continuity"]["claimed_draft_revision"],
        saved["draft"]["revision"]
    );
    assert_eq!(
        reading(&mut mac, &mac_stream)["draft"]["holder"],
        json!(phone_seat)
    );
    assert_eq!(reading(&mut phone, &stream), claimed["continuity"]);
    assert_eq!(phone.request(claim(&phone_seat)).unwrap().result, claimed);
    assert_eq!(
        error(mac.request(set(&mac_seat, "late save"))),
        ErrorCode::Conflict
    );
    let cleared = phone.request(set(&phone_seat, "")).unwrap().result;
    assert!(cleared["draft"].is_null());
    assert_eq!(
        cleared["claimed_draft_revision"],
        saved["draft"]["revision"]
    );
    let reopened = mac.subscribe(&query).unwrap();
    assert_eq!(reading(&mut mac, &reopened), cleared);
    assert_eq!(
        error(phone.request(claim(&phone_seat))),
        ErrorCode::NotFound
    );

    let unknown = LfSessionId::from("session_00000000000040008000000000000001");
    let missing = Read::SessionContinuity {
        session_id: unknown.clone(),
        work_id: None,
        machine: None,
    };
    assert_eq!(error(mac.query(&missing)), ErrorCode::NotFound);
    assert_eq!(
        mac.subscribe(missing)
            .unwrap_err()
            .downcast::<Error>()
            .unwrap()
            .code,
        ErrorCode::NotFound
    );
    assert_eq!(error(mac.request(handoff(unknown))), ErrorCode::NotFound);
    assert_eq!(store.revisions().unwrap(), revisions);
    assert!(store
        .command_answer("not-a-durable-write")
        .unwrap()
        .is_none());

    drop(phone);
    drop(mac);
    drop(server);
    let _restarted = Server::start(repo.path(), home.path());
    let mut mac = connect();
    assert_eq!(mac.query(&query).unwrap().result, empty);
    assert_eq!(
        mac.request(set(&mac_seat, text)).unwrap().result["draft"]["holder"],
        json!(mac_seat)
    );
}

#[test]
fn work_scoped_config_reads_match_their_cli_fallbacks() {
    use loopflow::lf::commands::read::Read;
    use loopflow_execution::engine::config::ScopeTarget;

    let home = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let _env = EnvGuard::with_home(&[], Some(home.path()));
    std::env::set_var("LF_HOME", home.path());
    let repo = TestRepo::new();
    let directory = repo.path().canonicalize().unwrap();
    repo.create_file(".lf/config.yaml", "agent: claude\n");
    repo.create_file(".lf/wave/release/config.yaml", "agent: codex\n");
    let store = loopflow_execution::store::open_sqlite(&home.path().join("loopflow.db")).unwrap();
    let wave = loopflow_execution::work::wave::bootstrap::ensure_wave(
        &store,
        directory.to_str().unwrap(),
        "release",
    )
    .unwrap();
    drop(store);
    let work_id =
        loopflow_execution::engine::config::select_checkout_work(&directory, "release").unwrap();

    for wave in [wave.to_string(), "release".into()] {
        let settings = Read::ConfigSettings {
            directory: directory.clone(),
            wave: Some(wave.clone()),
            skill: None,
            flow: None,
            step: None,
        };
        let scope = Read::ConfigScope {
            target: ScopeTarget::General,
            directory: Some(directory.clone()),
            work_id: Some(work_id.clone()),
        };
        for query in [settings, scope] {
            let argv = query.argv().unwrap();
            let argv = argv.iter().map(String::as_str).collect::<Vec<_>>();
            let printed: Value =
                serde_json::from_str(&read(repo.path(), home.path(), &argv, None)).unwrap();
            let served = query.read().unwrap();
            let settings = if served.is_array() {
                &served[0]
            } else {
                &served
            };
            assert_eq!(settings["settings"]["agent"]["value"], "codex", "{argv:?}");
            assert_eq!(printed, served, "{argv:?}");
        }
    }
}

#[test]
fn definitions_memory_budget_and_work_settings_are_served_by_id() {
    use loopflow::lf::commands::read::Read;
    use loopflow::lf::commands::write::Write;
    use loopflow_execution::config::files::Destination;

    let home = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let _env = EnvGuard::with_home(&[], Some(home.path()));
    std::env::set_var("LF_HOME", home.path());
    let repo = TestRepo::new();
    let directory = repo.path().canonicalize().unwrap();
    repo.create_file(".lf/wave/release/config.yaml", "agent: codex\n");
    let store = loopflow_execution::store::open_sqlite(&home.path().join("loopflow.db")).unwrap();
    let wave = loopflow_execution::work::wave::bootstrap::ensure_wave(
        &store,
        directory.to_str().unwrap(),
        "release",
    )
    .unwrap();
    drop(store);
    let work_id = loopflow_model::id::WorkId::parse(&wave.to_string()).unwrap();
    let _server = Server::start(repo.path(), home.path());

    for query in [
        Read::SkillShow {
            directory: directory.clone(),
            name: "debug".into(),
        },
        Read::FlowList {
            directory: directory.clone(),
        },
        Read::FlowShow {
            directory: directory.clone(),
            name: "code".into(),
        },
        Read::ConfigShow {
            directory: directory.clone(),
            skill: None,
            flow: None,
            step: None,
        },
        Read::MemoryBudget {
            directory: directory.clone(),
            work_id: Some(work_id.clone()),
        },
    ] {
        let argv = query.argv().unwrap();
        let argv = argv.iter().map(String::as_str).collect::<Vec<_>>();
        let printed: Value =
            serde_json::from_str(&read(repo.path(), home.path(), &argv, None)).unwrap();
        assert_eq!(server_read(query), printed, "{argv:?}");
    }
    assert_eq!(server_read(Read::ServerStatus {})["listening"], true);

    for change in [
        Write::SkillCustomize {
            directory: directory.clone(),
            name: "debug".into(),
            full: false,
        },
        Write::FlowCustomize {
            directory: directory.clone(),
            name: "code".into(),
        },
    ] {
        let path = server_write(change)["path"].as_str().unwrap().to_owned();
        assert!(Path::new(&path).is_file(), "{path}");
    }

    let destination = Destination::Work { work_id };
    let key = "skill.debug.agent".to_owned();
    let explain = || {
        server_read(Read::ConfigExplain {
            destination: destination.clone(),
            key: key.clone(),
        })
    };
    server_write(Write::ConfigSet {
        destination: destination.clone(),
        key: key.clone(),
        value: "claude".into(),
    });
    assert_eq!(explain()["value"], "claude");
    server_write(Write::ConfigUnset {
        destination: destination.clone(),
        key: key.clone(),
    });
    assert_ne!(explain()["value"], "claude");
}

#[test]
fn configuration_edits_use_the_server_without_work_processes() {
    use loopflow::lf::commands::read::Read;
    use loopflow::lf::commands::write::Write;
    use loopflow::server::wire::{Operation, ServerOperation};
    use loopflow_execution::config::files::Destination;

    let home = tempfile::tempdir().unwrap();
    let _env = EnvGuard::with_home(&[], Some(home.path()));
    std::env::set_var("LF_HOME", home.path().canonicalize().unwrap());
    let repo = TestRepo::new();
    let database = home.path().join("loopflow.db");
    // Seed corruption before SQLite opens it: a live WAL can restore pages
    // over a later overwrite of just the main database file.
    fs::write(&database, "unreadable Work registry").unwrap();
    let before = fs::read(&database).unwrap();
    fs::write(
        home.path().join("mobile.yaml"),
        "enabled: true\nendpoint: https://fixture.tail.ts.net:8443\nowner: {node: node1, user: 1}\n",
    )
    .unwrap();
    let _server = Server::start(repo.path(), home.path());
    let status: Value =
        serde_json::from_str(&read(repo.path(), home.path(), &["server", "status"], None)).unwrap();
    assert_eq!(status["ready"], true, "{status}");
    let mut connection = loopflow_execution::machine::client::Connection::open().unwrap();
    assert!(
        connection.welcome().machine.is_none(),
        "an unreadable registry leaves the Machine unknown, not the connection refused"
    );
    let mut request = |operation| {
        connection
            .request(operation)
            .map(|response| response.result)
            .map_err(|error| {
                error
                    .downcast::<loopflow_execution::engine::Error>()
                    .unwrap()
            })
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let mobile = request(Operation::Server(ServerOperation::MobileStatus {})).unwrap();
        assert_eq!(mobile["configuration"]["enabled"], true);
        assert_eq!(mobile["ready"], false);
        if mobile["error"]
            .as_str()
            .is_some_and(|error| error.contains("not a database"))
        {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "{mobile}");
        std::thread::sleep(Duration::from_millis(10));
    }
    let catalog = request(Operation::Read(Read::ConfigCatalog {})).unwrap();
    assert!(catalog
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["key"] == "theme"));
    fs::write(
        home.path().join("config.yaml"),
        "# retained\ntheme: Linen\n",
    )
    .unwrap();
    let declaration = |value: &str| {
        Operation::Write(Write::ConfigSet {
            destination: Destination::PersonalGlobal {},
            key: "chrome".into(),
            value: value.into(),
        })
    };
    assert_eq!(request(declaration("true")).unwrap()["value"], true);
    let saved = fs::read_to_string(home.path().join("config.yaml")).unwrap();
    assert!(saved.contains("# retained"));
    assert!(saved.contains("chrome: true"));
    let refused = request(Operation::Write(Write::ConfigSet {
        destination: Destination::SharedRepository {
            repository: repo.path().to_owned(),
        },
        key: "user.name".into(),
        value: "Wrong scope".into(),
    }))
    .unwrap_err();
    assert!(refused.message.contains("read-only"), "{refused:?}");
    assert!(!repo.path().join(".lf/config.yaml").exists());
    let theme = request(Operation::Write(Write::ConfigTheme { value: None })).unwrap();
    let id = connection
        .subscribe(Read::ConfigScope {
            target: loopflow_execution::engine::config::ScopeTarget::General,
            directory: None,
            work_id: None,
        })
        .unwrap();
    let frame = connection.reading(&id).unwrap().unwrap();
    assert_eq!(
        frame["body"]["settings"]["context.diff"]["value"], false,
        "{frame}"
    );
    assert!(frame["read_at"].is_null());
    assert_eq!(theme["value"], "Linen");
    assert_eq!(fs::read(&database).unwrap(), before);
}

#[test]
fn working_task_drop_keeps_its_side_after_another_window_reorders() {
    use loopflow::lf::commands::read::Read;
    use loopflow::lf::commands::write::Write;
    use loopflow_storage::work::selection::{DropSide, ViewPlan};

    let home = tempfile::tempdir().unwrap();
    let _env = EnvGuard::with_home(&[], Some(home.path()));
    std::env::set_var("LF_HOME", home.path().canonicalize().unwrap());
    let repo = TestRepo::new();
    let _server = Server::start(repo.path(), home.path());
    for name in ["first", "second", "third"] {
        let checkout = home.path().join(name);
        assert!(std::process::Command::new("git")
            .current_dir(repo.path())
            .args(["worktree", "add", "-q"])
            .arg(&checkout)
            .status()
            .unwrap()
            .success());
        read(
            repo.path(),
            home.path(),
            &[
                "task",
                "create",
                "--worktree",
                checkout.to_str().unwrap(),
                "--title",
                name,
                "--json",
            ],
            None,
        );
    }
    let working = || {
        let plan = server_read(Read::DesktopViewGet {
            directory: repo.path().to_owned(),
            expression: Some("kind:task state:working".into()),
        });
        serde_json::from_value::<ViewPlan>(plan)
            .unwrap()
            .resolution
            .task_ids()
    };
    let [a, b, c]: [String; 3] = working().try_into().unwrap();
    let move_tile = |member: &str, target: &str, side| Write::DesktopDashboardMove {
        directory: repo.path().to_owned(),
        board: "working-tasks".into(),
        member: format!("task:{member}"),
        destination: format!("task:{target}"),
        side,
    };

    // One window still shows A, B, C while another moves A to C's slot.
    assert_eq!(
        server_write(move_tile(&a, &c, None)),
        serde_json::json!([b, c, a])
    );
    for (change, expected) in [
        (move_tile(&b, &a, Some(DropSide::Before)), [&c, &b, &a]),
        (move_tile(&a, &c, Some(DropSide::After)), [&c, &a, &b]),
    ] {
        let args = spelled(&change);
        let expected = expected.map(String::as_str);
        assert_eq!(server_write(change), serde_json::json!(expected));
        assert_eq!(working(), expected);

        // Repeating a relative move through the one-shot CLI leaves it on that side.
        let cli = read(
            repo.path(),
            home.path(),
            &args.iter().map(String::as_str).collect::<Vec<_>>(),
            None,
        );
        assert_eq!(serde_json::from_str::<Vec<String>>(&cli).unwrap(), expected);
        assert_eq!(working(), expected);
    }

    // A drop onto a Task that has left Working is refused by name, and the
    // client hears that nothing happened.
    let gone = "task_00000000000000000000000000000000";
    let refused = loopflow_execution::machine::client::Connection::open()
        .unwrap()
        .request(loopflow::server::wire::Operation::Write(move_tile(
            &b,
            gone,
            Some(DropSide::Before),
        )))
        .unwrap_err()
        .downcast::<loopflow_execution::engine::Error>()
        .unwrap();
    assert_eq!(
        (refused.code, refused.message.as_str()),
        (
            loopflow_execution::engine::ErrorCode::NotFound,
            "task_00000000000000000000000000000000 is not a Working Task here; nothing changed."
        )
    );
    assert_eq!(working(), [c.as_str(), a.as_str(), b.as_str()]);

    // A saved board can move the same Tasks without changing their shared order.
    server_write(Write::DesktopDashboardQuery {
        directory: repo.path().to_owned(),
        id: "board".into(),
        expression: "kind:task state:working".into(),
        revision: None,
    });
    let board = server_write(Write::DesktopDashboardMove {
        directory: repo.path().to_owned(),
        board: "query:board".into(),
        member: format!("task:{b}"),
        destination: format!("task:{c}"),
        side: None,
    });
    let board: loopflow_storage::work::selection::Dashboard =
        serde_json::from_value(board).unwrap();
    let order: Vec<_> = board
        .arrangement
        .order
        .iter()
        .map(|tile| &tile.work.id)
        .collect();
    assert_eq!(order, [&b, &c, &a]);
    assert_eq!(working(), [&c, &a, &b].map(String::as_str));
}

#[test]
fn served_binding_keeps_the_conversation_in_its_directory() {
    use loopflow::lf::commands::write::Write;

    let home = tempfile::tempdir().unwrap();
    let _env = EnvGuard::with_home(&[], Some(home.path()));
    std::env::set_var("LF_HOME", home.path().canonicalize().unwrap());
    let repo = TestRepo::new();
    repo.create_file(".lf/config.yaml", "default_agent: codex\n");
    repo.stage_all();
    repo.commit("Binding fixture");
    let destination = repo
        .create_named_worktree("delivery")
        .canonicalize()
        .unwrap();
    let task: Value = serde_json::from_str::<serde_json::Value>(&read(
        repo.path(),
        home.path(),
        &[
            "task",
            "create",
            "--worktree",
            destination.to_str().unwrap(),
            "--title",
            "Delivery",
            "--json",
        ],
        None,
    ))
    .unwrap()["task"]
        .clone();
    let session: Value = serde_json::from_str(&read(
        repo.path(),
        home.path(),
        &["session", "resume", "--prepare", "--json"],
        None,
    ))
    .unwrap();
    assert_ne!(session["cwd"], destination.to_str().unwrap());
    let _server = Server::start(repo.path(), home.path());
    let before = processes(&home.path().join("loopflow.db"));
    let bound = server_write(Write::SessionBind {
        session_id: session["id"].as_str().unwrap().into(),
        work_id: None,
        machine: None,
        task: task["id"].as_str().unwrap().into(),
        preview: false,
    });
    assert_eq!(bound["id"], session["id"]);
    assert_eq!(bound["cwd"], session["cwd"]);
    assert_eq!(bound["primary_scope"], "task");
    assert_eq!(processes(&home.path().join("loopflow.db")), before);
}

#[test]
fn served_session_adoption_matches_cli_without_new_execution() {
    use loopflow::lf::commands::write::Write;
    use loopflow::server::wire::Operation;

    let home = tempfile::tempdir().unwrap();
    let _env = EnvGuard::with_home(&[], Some(home.path()));
    std::env::set_var("LF_HOME", home.path().canonicalize().unwrap());
    let host = TestRepo::new();
    let server = Server::start(host.path(), home.path());
    let database = home.path().join("loopflow.db");
    // Exercise both initial creation and repeat adoption through each carrier.
    for served_first in [true, false] {
        let repo = TestRepo::new();
        repo.create_file(".lf/config.yaml", "default_agent: codex\n");
        repo.stage_all();
        repo.commit("Adoption fixture");
        let session: Value = serde_json::from_str(&read(
            repo.path(),
            home.path(),
            &["session", "resume", "--prepare", "--json"],
            None,
        ))
        .unwrap();
        let id = session["id"].as_str().unwrap();
        let alias = tempfile::tempdir().unwrap();
        let checkout = alias.path().join("checkout");
        std::os::unix::fs::symlink(repo.path(), &checkout).unwrap();
        let change = Write::TaskCreate {
            directory: checkout,
            session: Some(id.into()),
            title: Some("Keep the conversation".into()),
            request_id: format!("adoption-{served_first}"),
            request: None,
            wave: None,
            parent: None,
            graph: None,
            run: false,
        };
        let cli = || {
            let args = spelled(&change);
            let args: Vec<_> = args.iter().map(String::as_str).collect();
            let output = read(repo.path(), home.path(), &args, None);
            serde_json::from_str::<Value>(&output).unwrap()
        };
        let served = |change| {
            let before = processes(&database);
            let answer = loopflow_execution::machine::client::Connection::open()
                .unwrap()
                .request(Operation::Write(change));
            assert_eq!(processes(&database), before, "request fabricated execution");
            answer
        };
        let adopt = || {
            let answer = served(change.clone()).unwrap();
            let log = fs::read_to_string(home.path().join("logs/lf.log")).unwrap();
            assert!(log
                .lines()
                .any(|line| line.contains(answer.trace_id.as_str())
                    && line.contains("request finished")
                    && line.contains(id)
                    && line.contains(&format!("pid={}", server.child.id()))));
            answer.result
        };
        let (cli, mut answer) = if served_first {
            let served = adopt();
            (cli(), served)
        } else {
            let cli = cli();
            (cli, adopt())
        };
        let row = answer.as_object_mut().unwrap().remove("row").unwrap();
        assert_eq!(row["task"]["id"], answer["task"]["id"]);
        // The served envelope retains the released evidence keys for Desktop.
        // The CLI flattens the same evidence beside the saved Work.
        let mut common = cli.clone();
        let fields = common.as_object_mut().unwrap();
        assert_eq!(fields.remove("runtime").unwrap(), row["runtime"]);
        for (served, current) in [
            ("state", "lifecycle"),
            ("graph", "position"),
            ("reason", "reason"),
            ("next", "next"),
            ("pr", "pr"),
            ("runs_on", "runs_on"),
        ] {
            let evidence = answer["task"]
                .as_object_mut()
                .unwrap()
                .remove(served)
                .unwrap();
            assert_eq!(evidence, fields.remove(current).unwrap(), "{current}");
            answer["parent"]
                .as_object_mut()
                .unwrap()
                .remove(served)
                .unwrap();
        }
        assert_eq!(
            without_clock(without_revision(answer)),
            without_clock(without_revision(common))
        );
        let first = &cli["task"];
        assert_eq!(first["title"], "Keep the conversation");
        assert_eq!(first["parent_id"], row["task"]["repo_id"]);
        assert!(
            cli["worktree"].is_null(),
            "repository conversation must not adopt the shared checkout"
        );
        let bound: Value = serde_json::from_str(&read(
            repo.path(),
            home.path(),
            &["session", "resume", id, "--prepare", "--json"],
            None,
        ))
        .unwrap();
        assert_eq!(bound["id"], session["id"]);
        assert_eq!(bound["cwd"], session["cwd"]);
        assert_eq!(bound["agent_process_id"], session["agent_process_id"]);
        assert_eq!(bound["primary_scope"], "task");
        assert_eq!(bound["work"], first["id"]);
        assert_eq!(bound["task_ids"], serde_json::json!([first["id"]]));
        let connection = rusqlite::Connection::open(&database).unwrap();
        let owner: String = connection
            .query_row(
                "SELECT person_key FROM task_ownership WHERE task_id=?1",
                [first["id"].as_str().unwrap()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            owner, "test@test.com",
            "claim must use the Task repository identity"
        );
        let task_count: i64 = connection
            .query_row("SELECT count(*) FROM tasks", [], |row| row.get(0))
            .unwrap();
        // A failed request has its own trace, changes no Task and launches nothing.
        let refused = served(Write::TaskCreate {
            directory: repo.path().to_owned(),
            session: Some(id.into()),
            title: Some(" ".into()),
            request_id: "bad-adoption".into(),
            request: None,
            wave: None,
            parent: None,
            graph: None,
            run: false,
        })
        .unwrap_err()
        .downcast::<loopflow_execution::engine::Error>()
        .unwrap();
        assert!(!refused.message.is_empty());
        assert_eq!(
            connection
                .query_row("SELECT count(*) FROM tasks", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            task_count
        );
        assert_eq!(
            connection
                .query_row("SELECT count(*) FROM primary_runs", [], |row| row
                    .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
}

/// A client that knows only what `lf server describe --json` prints, as a
/// phone or a headless agent client would: raw JSON lines, no Rust types.
/// Everything it sends and every line it receives match the description, and
/// each answer matches its operation's declared result.
#[test]
fn a_client_built_from_the_description_alone_speaks_the_protocol() {
    use std::io::Write as _;
    use std::os::unix::net::UnixStream;

    let home = tempfile::tempdir().unwrap();
    let _env = EnvGuard::with_home(&[], Some(home.path()));
    std::env::set_var("LF_HOME", home.path().canonicalize().unwrap());
    let repo = TestRepo::new();
    let schema: Value = serde_json::from_str(&read(
        repo.path(),
        home.path(),
        &["server", "describe", "--json"],
        None,
    ))
    .unwrap();
    let definition = |name: &str| {
        let mut root = serde_json::json!({ "$ref": format!("#/$defs/{name}") });
        root["$defs"] = schema["$defs"].clone();
        jsonschema::draft202012::new(&root).unwrap()
    };
    let (client, server) = (definition("ClientMessage"), definition("ServerMessage"));
    let declared = |kind: &str| {
        let arm = ["Read", "Write", "ServerOperation"]
            .iter()
            .flat_map(|group| schema["$defs"][*group]["oneOf"].as_array().unwrap())
            .find(|arm| arm["properties"]["kind"]["const"] == kind)
            .unwrap_or_else(|| panic!("{kind} is not described"));
        let mut result = arm["x-result"].clone();
        result["$defs"] = schema["$defs"].clone();
        jsonschema::draft202012::new(&result).unwrap()
    };
    let conforms = |validator: &jsonschema::Validator, value: &Value| {
        let failed: Vec<_> = validator
            .iter_errors(value)
            .map(|e| e.to_string())
            .collect();
        assert!(failed.is_empty(), "{value}: {failed:#?}");
    };

    let _server = Server::start(repo.path(), home.path());
    let socket = UnixStream::connect(loopflow::server::socket_path().unwrap()).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    let mut lines = BufReader::new(socket.try_clone().unwrap()).lines();
    let mut writer = socket;
    // `described` is false for retired operations the description omits.
    let mut write = |message: Value, described: bool| {
        if described {
            conforms(&client, &message);
        }
        writeln!(writer, "{message}").unwrap();
    };
    let mut receive = || -> Option<Value> {
        let line = lines.next()?.unwrap();
        let message: Value = serde_json::from_str(&line).unwrap();
        conforms(&server, &message);
        Some(message)
    };

    let revision = schema["x-revision"].clone();
    write(
        serde_json::json!({"type": "hello", "revision": revision, "min_revision": revision,
        "client": {"kind": "phone", "platform": "ios", "name": "described", "version": "0"}}),
        true,
    );
    assert_eq!(receive().unwrap()["type"], "welcome");

    write(
        serde_json::json!({"type": "request", "id": "catalog", "operation": {"kind": "config.catalog"}, "idempotency_key": null}),
        true,
    );
    let answer = receive().unwrap();
    assert_eq!(
        (&answer["type"], &answer["id"]),
        (&"response".into(), &"catalog".into())
    );
    conforms(&declared("config.catalog"), &answer["result"]);

    write(
        serde_json::json!({"type": "subscribe", "id": "history", "operation": {"kind": "session.history", "since": "7d", "limit": 50, "wave": null, "project": null, "task": null}, "resume": null}),
        true,
    );
    let mut subscribed = false;
    let mut answered = false;
    while !(subscribed && answered) {
        let message = receive().unwrap();
        assert_eq!(message["id"], "history", "{message}");
        match message["type"].as_str().unwrap() {
            "response" => {
                assert!(message["result"].is_null());
                subscribed = true;
                write(
                    serde_json::json!({"type": "mark", "id": "history", "mark": 1}),
                    true,
                );
            }
            "reading" => {
                conforms(&declared("session.history"), &message["frame"]["body"]);
                answered |= message["frame"]["answers"] == 1;
            }
            other => panic!("unexpected {other}: {message}"),
        }
    }
    write(serde_json::json!({"type": "cancel", "id": "history"}), true);

    for kind in [
        "pr.abandon",
        "pr.arm",
        "pr.checks",
        "pr.land",
        "pr.open",
        "pr.publish",
        "pr.reconcile",
        "pr.request_review",
        "pr.reviews",
        "pr.submit",
        "repo.people",
    ] {
        assert!(["Read", "Write", "ServerOperation"]
            .iter()
            .flat_map(|group| schema["$defs"][*group]["oneOf"].as_array().unwrap())
            .all(|arm| arm["properties"]["kind"]["const"] != kind));
        write(
            serde_json::json!({"type": "request", "id": kind, "operation": {"kind": kind}, "idempotency_key": null}),
            false,
        );
        let refused = loop {
            let message = receive().unwrap();
            if message["id"] == kind {
                break message;
            }
            assert_eq!(message["id"], "history");
        };
        assert_eq!(refused["type"], "error");
        assert_eq!(refused["code"], "invalid");
        assert_eq!(refused["data"]["kind"], kind);
    }
    write(
        serde_json::json!({"type": "request", "id": "after", "operation": {"kind": "session.history", "since": "7d", "limit": 50, "wave": null, "project": null, "task": null}, "idempotency_key": null}),
        true,
    );
    let after = loop {
        let message = receive().unwrap();
        if message["id"] == "after" {
            break message;
        }
    };
    assert_eq!(after["type"], "response", "{after}");
    conforms(&declared("session.history"), &after["result"]);
}

#[test]
fn observed_git_changes_reach_subscriptions_and_requests_on_the_same_connection() {
    use loopflow::lf::commands::read::Read;
    use loopflow::server::wire::Operation;

    let home = tempfile::tempdir().unwrap();
    let _env = EnvGuard::with_home(&[], Some(home.path()));
    std::env::set_var("LF_HOME", home.path().canonicalize().unwrap());
    let repo = TestRepo::new();
    repo.create_file("edit.txt", "before\n");
    repo.stage_all();
    repo.commit("Comparison base");
    register_task_with_pr(home.path(), repo.path(), "main", &repo.head_sha());
    let _server = Server::start(repo.path(), home.path());
    let mut connection = loopflow_execution::machine::client::Connection::open().unwrap();
    let pane = || Read::TaskGet {
        directory: repo.path().to_owned(),
        issue: "INF-123".into(),
    };
    let id = connection.subscribe(pane()).unwrap();
    let frame = connection.reading(&id).unwrap().unwrap();
    assert!(frame["unavailable"].is_null(), "{frame}");
    assert_eq!(
        frame["body"]["row"]["condition"]["local_progress"]["dirty"], false,
        "{frame}"
    );
    let changes = || {
        Operation::Read(Read::TaskChanges {
            issue: "INF-123".into(),
            base: "parent".into(),
            head: None,
        })
    };
    let before = connection.request(changes()).unwrap().result;
    assert!(before["files"].as_array().unwrap().is_empty(), "{before}");
    repo.create_file("edit.txt", "after\n");
    repo.create_file("new.txt", "new\n");
    // External edits wake the dependent view without a store commit. One-shot
    // requests then read the same observation, rather than bypassing it.
    let changed = connection.reading(&id).unwrap().unwrap();
    assert_eq!(
        changed["body"]["row"]["condition"]["local_progress"]["dirty"], true,
        "{changed}"
    );
    let detail = connection.request(Operation::Read(pane())).unwrap().result;
    assert_eq!(
        detail["row"]["condition"]["local_progress"]["dirty"], true,
        "{detail}"
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let after = loop {
        let after = connection.request(changes()).unwrap().result;
        if after["files"].as_array().unwrap().len() == 2 {
            break after;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "Git changes were not observed: {after}"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    let files = after["files"].as_array().unwrap();
    assert!(
        files
            .iter()
            .any(|file| file["path"] == "edit.txt" && file["unstaged"] == true),
        "{after}"
    );
    assert!(
        files
            .iter()
            .any(|file| file["path"] == "new.txt" && file["untracked"] == true),
        "{after}"
    );
}

#[test]
fn screen_reads_are_compact_passive_and_match_cli() {
    use loopflow::lf::commands::read::Read;
    use loopflow::server::wire::Operation;

    let home = tempfile::tempdir().unwrap();
    let _env = EnvGuard::with_home(&[], Some(home.path()));
    std::env::set_var("LF_HOME", home.path().canonicalize().unwrap());
    let repo = TestRepo::new();
    // A served reply schedules an independent plan exchange when a carrier exists.
    loopflow_execution::git::git_stdout(repo.path(), &["remote", "remove", "origin"]).unwrap();
    repo.create_file(".lf/config.yaml", "default_agent: claude\n");
    let directory = repo.path().canonicalize().unwrap();
    let mut registered = register_task_with_pr(home.path(), &directory, "main", &repo.head_sha());
    let store = loopflow_execution::store::open_sqlite(&home.path().join("loopflow.db")).unwrap();
    store
        .create_task(&loopflow_execution::work::task::NewTask {
            parent_task_id: None,
            id: loopflow_execution::durable::TaskId::new(),
            repository_id: registered.task.repository_id.clone(),
            project_id: None,
            title: "Outside the Wave".into(),
            description: String::new(),
            due_date: None,
        })
        .unwrap();
    let session = loopflow_execution::store::sessions::create_session(
        &store,
        loopflow_execution::session::LfSession {
            captured: None,
            id: "session_11111111111141118111111111111111".into(),
            artifact_key: None,
            caller_artifact_key: None,
            input_published: false,
            cwd: directory.clone(),
            skill: None,
            provider: None,
            model: None,
            node: None,
            iterations: None,
            task_id: None,
            wave_id: None,
            graph_lf_process_id: None,
            work_source: None,
            bound_at: None,
            interactive: true,
            repo: Some(directory.display().to_string()),
            title: "Recorded conversation".into(),
            title_source: loopflow_execution::session::TitleSource::Generated,
            request: None,
            completed_at: None,
            created_at: 1,
        },
        None,
    )
    .unwrap();
    let _server = Server::start(&directory, home.path());
    let mut connection = loopflow_execution::machine::client::Connection::open().unwrap();
    let board = Read::PlanBoard {
        directory: directory.clone(),
        wave: None,
        task: Some("INF-123".into()),
        all: false,
    };
    let detail = Read::TaskDetail {
        directory: directory.clone(),
        issue: "INF-123".into(),
    };
    let card = Read::SessionCard {
        id: session.id.to_string(),
    };
    let database = home.path().join("loopflow.db");
    let before = changes(&database);
    for operation in [&board, &detail, &card] {
        let served = connection
            .request(Operation::Read(operation.clone()))
            .unwrap()
            .result;
        let argv = operation.argv().unwrap();
        let printed: Value = serde_json::from_str(&read(
            &directory,
            home.path(),
            &argv.iter().map(String::as_str).collect::<Vec<_>>(),
            None,
        ))
        .unwrap();
        let kind = serde_json::to_value(operation).unwrap()["kind"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_declared_result(&kind, &served);
        assert_eq!(without_clock(served), without_clock(printed));
    }
    let compact = board.read().unwrap();
    let full = Read::PlanList {
        directory: directory.clone(),
        wave: None,
        task: Some("INF-123".into()),
        all: false,
    }
    .read()
    .unwrap();
    assert_eq!(
        compact["tasks"]["items"][0]["identifier"], "INF-123",
        "{compact}"
    );
    assert_eq!(
        compact["tasks"]["items"][0]["section"],
        full["tasks"]["items"][0]["section"]
    );
    assert!(
        serde_json::to_vec(&compact).unwrap().len() < serde_json::to_vec(&full).unwrap().len() / 2
    );
    let whole_board = Read::PlanBoard {
        directory: directory.clone(),
        wave: None,
        task: None,
        all: false,
    }
    .read()
    .unwrap();
    assert_eq!(whole_board["tasks"]["items"].as_array().unwrap().len(), 2);
    let wave_board = Read::PlanBoard {
        directory: directory.clone(),
        wave: Some("task-pr-tests".into()),
        task: None,
        all: false,
    }
    .read()
    .unwrap();
    assert_eq!(wave_board["tasks"]["items"].as_array().unwrap().len(), 1);
    assert_eq!(wave_board["tasks"]["items"][0]["identifier"], "INF-123");
    let detail = detail.read().unwrap();
    assert_eq!(detail["task"]["identifier"], "INF-123");
    let addressed = Read::TaskDetail {
        directory: "/".into(),
        issue: registered.task.id.to_string(),
    }
    .read()
    .unwrap();
    assert_eq!(addressed["task"]["id"], registered.task.id.as_str());
    assert!(detail["pr"].is_object());
    assert!(detail["checks"].is_null());
    assert!(detail["current_session"].is_null());
    let plain = read(
        &directory,
        home.path(),
        &["session", "show", session.id.as_str()],
        None,
    );
    assert!(
        plain.starts_with(&format!("{} · unknown · ", session.id)),
        "{plain}"
    );
    assert!(plain.contains("lf session transcript"), "{plain}");
    assert!(plain.contains("lf session steers"), "{plain}");
    let card = card.read().unwrap();
    assert_eq!(card["liveness"], "unknown");
    assert!(card["last_line"].is_null());
    assert!(card["control_holder"].is_null());
    for missing in [
        Read::TaskDetail {
            directory,
            issue: "missing".into(),
        },
        Read::SessionCard {
            id: "session_00000000000040008000000000000000".into(),
        },
    ] {
        let error = missing.read().unwrap_err();
        assert_eq!(
            error
                .downcast_ref::<loopflow_execution::engine::Error>()
                .unwrap()
                .code,
            loopflow_execution::engine::ErrorCode::NotFound
        );
    }
    assert_eq!(changes(&database), before, "screen reads changed Work");

    // The detail names the recorded primary and observed PR checks.
    let conn = rusqlite::Connection::open(&database).unwrap();
    loopflow_execution::store::sessions::bind_session(
        &store,
        session.id.as_str(),
        session.captured,
        &registered.task.id,
    )
    .unwrap();
    conn.execute(
        "INSERT OR REPLACE INTO task_primary_sessions(task_id,session_id) VALUES(?2,?1)",
        rusqlite::params![session.id.as_str(), registered.task.id.as_str()],
    )
    .unwrap();
    conn.execute(
        "UPDATE agent_sessions SET task_id=?2,wave_id=(SELECT p.wave_id FROM tasks t LEFT JOIN projects p ON p.id=t.project_id WHERE t.id=?2) WHERE id=?1",
        rusqlite::params![session.id.as_str(), registered.task.id.as_str()],
    )
    .unwrap();
    registered.pr.ci_observation = Some(loopflow_execution::work::task::CiObservation {
        head_sha: "head-with-failure".into(),
        state: loopflow_execution::work::task::CiState::Failing,
        failing_checks: vec![loopflow_execution::work::task::CiCheck {
            name: "rust-test".into(),
            url: None,
        }],
        observed_at: time::OffsetDateTime::UNIX_EPOCH,
    });
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(registered.store.update_task_pr(&registered.pr))
        .unwrap();
    let populated = Read::TaskDetail {
        directory: repo.path().into(),
        issue: "INF-123".into(),
    }
    .read()
    .unwrap();
    assert_eq!(populated["current_session"]["id"], session.id.as_str());
    assert_eq!(populated["checks"]["head_sha"], "head-with-failure");
    assert_eq!(
        populated["checks"]["failing_checks"][0]["name"],
        "rust-test"
    );
}

#[test]
fn find_reaches_beyond_the_initial_page_on_the_checkout_machine() {
    use loopflow::lf::commands::read::Read;
    use std::os::unix::fs::symlink;

    let home = tempfile::tempdir().unwrap();
    let _env = EnvGuard::with_home(&[], Some(home.path()));
    std::env::set_var("LF_HOME", home.path().canonicalize().unwrap());
    let repo = TestRepo::new();
    repo.create_file("ignored/tracked", "");
    repo.create_file("deleted", "");
    repo.stage_all();
    repo.commit("Tracked before ignore rules");
    support::register_task_without_pr(home.path(), repo.path(), "main", &repo.head_sha());
    repo.create_file(".gitignore", ".lf/scratch/\nignored/\n");
    repo.create_file("ignored/build", "");
    repo.create_file(".lf/scratch/notes.md", "");
    repo.create_file(".lf/scratch/page.HTML", "");
    let stamp = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(123);
    for name in [".lf/scratch/notes.md", ".lf/scratch/page.HTML"] {
        fs::File::open(repo.path().join(name))
            .unwrap()
            .set_modified(stamp)
            .unwrap();
    }
    repo.create_file("z/nested/Reader.swift", "struct Reader {}");
    fs::remove_file(repo.path().join("deleted")).unwrap();
    fs::write(home.path().join("outside.txt"), "outside checkout").unwrap();
    symlink(home.path().join("outside.txt"), repo.path().join("outside")).unwrap();
    symlink("z/nested/Reader.swift", repo.path().join("linked")).unwrap();

    let cli = |query: &[&str]| -> Value {
        let mut args = vec!["task", "find", "INF-123", "--json"];
        args.extend_from_slice(query);
        serde_json::from_str(&read(repo.path(), home.path(), &args, None)).unwrap()
    };
    let inventory = cli(&[]);
    assert_eq!(inventory["truncated"], false);
    assert_eq!(inventory["latest_scratch_page"], ".lf/scratch/notes.md");
    assert_eq!(
        inventory["scratch"],
        serde_json::json!([".lf/scratch/notes.md", ".lf/scratch/page.HTML"])
    );
    let paths = inventory["paths"].as_array().unwrap();
    for path in [
        "z/nested/Reader.swift",
        "ignored/tracked",
        "linked",
        ".lf/scratch/notes.md",
    ] {
        assert!(paths.contains(&Value::from(path)));
    }
    for path in ["deleted", "outside", "ignored/build"] {
        assert!(!paths.contains(&Value::from(path)));
    }
    fs::File::open(repo.path().join(".lf/scratch/page.HTML"))
        .unwrap()
        .set_modified(stamp + Duration::from_secs(1))
        .unwrap();
    for i in 0..2_100 {
        repo.create_file(&format!("src/file-{i:04}"), "");
    }
    let page = cli(&[]);
    assert_eq!(page["paths"].as_array().unwrap().len(), 2_000);
    assert_eq!(page["truncated"], true);
    assert_eq!(page["latest_scratch_page"], ".lf/scratch/page.HTML");
    let _server = Server::start(repo.path(), home.path());
    let found = server_read(Read::TaskFind {
        issue: "INF-123".into(),
        query: Some("nstrdr".into()),
        limit: None,
    });
    assert_eq!(found, cli(&["--", "nstrdr"]));
    assert_eq!(found["paths"], serde_json::json!(["z/nested/Reader.swift"]));
    assert_eq!(found["truncated"], false);
    let limited = cli(&["--limit", "3", "file"]);
    assert_eq!(limited["paths"].as_array().unwrap().len(), 3);
    assert_eq!(limited["truncated"], true);
}

#[test]
fn server_operations_match_their_lf_commands() {
    use loopflow::lf::commands::activity::HistoryWindow;
    use loopflow::lf::commands::read::Read;
    use loopflow::lf::commands::write::Write;

    // CLI and server print the config and store paths, including the home spelling.
    let home = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let _env = EnvGuard::with_home(&[], Some(home.path()));
    std::env::set_var("LF_HOME", home.path());
    let repo = TestRepo::new();
    repo.create_file(".lf/config.yaml", "default_agent: codex\n");
    repo.create_file("edit.txt", "before\n");
    repo.stage_all();
    repo.commit("Comparison base");
    let base = repo.head_sha();
    repo.create_branch("served-reads");
    // Under the path Git names, as `lf` registers it: the server's owned check
    // and `lf` then carry one plan, not one per spelling of the temp directory.
    let canonical = repo.path().canonicalize().unwrap();
    let placed = register_task_with_pr(home.path(), &canonical, "served-reads", &base);
    repo.create_file("edit.txt", "working\n");
    let graph = support::record_graph(home.path(), repo.path(), "code", "implement", "succeeded");
    let task_diff = |path: Option<&str>, draft: Option<&str>| Read::TaskDiff {
        head: None,
        issue: "INF-123".into(),
        path: path.map(str::to_owned),
        base: "parent".into(),
        draft: draft.map(str::to_owned),
    };
    // Registration is a write: `lf` owns it, as at Desktop's workspace opening.
    let repository: Value = serde_json::from_str(&read(
        repo.path(),
        home.path(),
        &["config", "repository", "--json"],
        None,
    ))
    .unwrap();
    // Prepared, not started: a Session a bind preview can name.
    let session: Value = serde_json::from_str(&read(
        repo.path(),
        home.path(),
        &["session", "resume", "--prepare", "--json"],
        None,
    ))
    .unwrap();
    // One recorded capture, so its history reads the same both ways. Mark the
    // conversation quit so the server's recovery pass leaves it alone while
    // reads and writes are compared.
    let conn = rusqlite::Connection::open(home.path().join("loopflow.db")).unwrap();
    loopflow_storage::sqlite::sessions::test_capture(
        &conn,
        session["id"].as_str().unwrap(),
        &loopflow_storage::session_record::new_artifact_key(),
    );
    conn.execute(
        "UPDATE agent_sessions SET agent_exit_code = 0 WHERE id = ?1",
        [session["id"].as_str().unwrap()],
    )
    .unwrap();
    // Unpublished, so it can complete: `lf task complete` waits on a PR's merge.
    let unpublished: Value = serde_json::from_str::<serde_json::Value>(&read(
        repo.path(),
        home.path(),
        &[
            "task",
            "create",
            "--no-wave",
            "--title",
            "Served writes",
            "--json",
        ],
        None,
    ))
    .unwrap()["task"]
        .clone();
    let task_id = unpublished["id"].as_str().unwrap().to_owned();
    let unpublished = unpublished["identifier"].as_str().unwrap().to_owned();
    // Unpublished too: abandoning it touches no PR, so needs no GitHub.
    let abandoned: Value = serde_json::from_str::<serde_json::Value>(&read(
        repo.path(),
        home.path(),
        &[
            "task",
            "create",
            "--no-wave",
            "--title",
            "Abandoned in the app",
            "--json",
        ],
        None,
    ))
    .unwrap()["task"]
        .clone();
    let abandoned = abandoned["identifier"].as_str().unwrap().to_owned();
    let folder = repo.path().file_name().unwrap().to_str().unwrap();
    // Planning status also serves a Work folder without Git.
    let work_folder = home.path().join("folder");
    fs::create_dir_all(&work_folder).unwrap();
    let history = || {
        Read::SessionHistory(HistoryWindow {
            since: "7d".into(),
            limit: 50,
            wave: None,
            project: None,
            task: Some("INF-123".into()),
        })
    };
    let all_plans = || Read::PlanList {
        directory: "/".into(),
        wave: None,
        task: None,
        all: true,
    };
    let sessions = |headless| Read::SessionList {
        directory: repo.path().to_owned(),
        headless,
        after: None,
        limit: None,
        task: None,
    };
    let task_pane = || Read::TaskGet {
        directory: repo.path().to_owned(),
        issue: "INF-123".into(),
    };
    let plans = || Read::DesktopViewList {
        directory: repo.path().to_owned(),
    };
    let memory = || Read::MemoryList {
        directory: repo.path().to_owned(),
        args: loopflow::lf::commands::memory::ListArgs {
            target: loopflow::lf::commands::memory::Target::Task("INF-123".into()),
            local: false,
            retired: false,
        },
    };
    let scoped_tree = || Read::WorkList {
        root: Some(serde_json::from_value(repository["id"].clone()).unwrap()),
        depth: Some(1),
        include_ended: true,
    };
    // A new Read fails to compile here until it is compared too.
    let (reads, subscriptions) = match task_diff(None, None) {
        // The transcript's stateful CLI comparison is above.
        Read::SessionTranscript { .. } | Read::SessionTranscriptChunk { .. } => unreachable!(),
        Read::SessionHistoryGet { .. }
        | Read::SessionShow { .. }
        | Read::CreationGet { .. }
        | Read::CheckpointGet { .. }
        | Read::DesktopViewList { .. }
        | Read::ViewSelect { .. }
        | Read::SessionList { .. }
        | Read::TaskGet { .. }
        | Read::WorkShow { .. }
        | Read::WorkList { .. }
        | Read::SyncStatus
        | Read::TaskStatus { .. }
        | Read::TaskDetail { .. }
        | Read::PlanBoard { .. }
        | Read::SessionCard { .. }
        | Read::TaskChanges { .. }
        | Read::TaskDiff { .. }
        | Read::TaskFile { .. }
        | Read::TaskFind { .. }
        | Read::TaskGrep { .. }
        | Read::TaskSymbols { .. }
        | Read::TaskFiles { .. }
        | Read::TaskFilesWatch { .. }
        | Read::MachineSelf
        // The step 4 demo compares a served Run with the store it reads.
        | Read::RunShow { .. }
        // The step 4 demo reads machine.state; Sessions carry live process evidence.
        | Read::MachineStateGet { .. }
        | Read::MachinesState { .. }
        | Read::WorkspaceList { .. }
        // Each is a `task.*` read once its Workspace resolves.
        | Read::WorkspaceFile { .. }
        | Read::WorkspaceFiles { .. }
        | Read::WorkspaceFind { .. }
        | Read::WorkspaceGrep { .. }
        | Read::WorkspaceSymbols { .. }
        | Read::WorkspaceFilesWatch { .. }
        | Read::DesktopPortfolio
        | Read::ConfigSettings { .. }
        | Read::ConfigScope { .. }
        | Read::ConfigCatalog {}
        | Read::ConfigGet { .. }
        | Read::ConfigExplain { .. }
        | Read::DesktopLayout { .. }
        | Read::ConfigShow { .. }
        | Read::SkillShow { .. }
        | Read::FlowList { .. }
        | Read::FlowShow { .. }
        | Read::MemoryBudget { .. }
        | Read::ServerStatus {}
        | Read::DesktopViewGet { .. }
        | Read::TaskRuns { .. }
        | Read::GraphRunGet { .. }
        | Read::SessionUsage { .. }
        | Read::TaskContext { .. }
        | Read::TaskList { .. }
        | Read::MachineList {}
        | Read::MachineStatus { .. }
        | Read::SessionHistory(_)
        | Read::PlanList { .. }
        | Read::RepoTracker { .. }
        | Read::MemoryList { .. }
        | Read::WorkLinkResolve { .. }
        | Read::WorkChanges { .. }
        | Read::WorkDiff { .. }
        | Read::WorkLinkList { .. }
        | Read::RunList { .. }
        | Read::SessionInventory { .. }
        | Read::RepoPath { .. }
        | Read::SessionRetention
        | Read::MachineDoctor {}
        | Read::RepoCi { .. }
        | Read::TaskWait { .. } => (
            [
                plans(),
                memory(),
                sessions(true),
                task_pane(),
                Read::WorkspaceList {
                    work_id: None,
                    machine: None,
                },
                Read::SyncStatus,
                Read::WorkShow {
                    work_id: served_task(home.path()),
                },
                Read::TaskStatus {
                    directory: repo.path().to_owned(),
                    issue: "INF-123".into(),
                },
                Read::TaskDetail {
                    directory: repo.path().to_owned(),
                    issue: "INF-123".into(),
                },
                Read::PlanBoard {
                    directory: repo.path().to_owned(),
                    wave: None,
                    task: None,
                    all: false,
                },
                Read::SessionCard {
                    id: session["id"].as_str().unwrap().into(),
                },
                Read::TaskChanges {
                    head: None,
                    issue: "INF-123".into(),
                    base: "parent".into(),
                },
                task_diff(None, None),
                task_diff(Some("edit.txt"), None),
                task_diff(Some("edit.txt"), Some("draft\n")),
                Read::TaskFile {
                    issue: "INF-123".into(),
                    path: "edit.txt".into(),
                    at: None,
                    max_bytes: None,
                },
                Read::TaskFile {
                    issue: "INF-123".into(),
                    path: "edit.txt".into(),
                    at: Some("parent".into()),
                    max_bytes: Some(2),
                },
                Read::TaskSymbols {
                    issue: "INF-123".into(),
                    name: "edit".into(),
                    path: Some("edit.txt".into()),
                },
                Read::TaskGrep {
                    issue: "INF-123".into(),
                    query: "edit".into(),
                    whole_word: true,
                },
                Read::TaskFind {
                    issue: "INF-123".into(),
                    query: Some("edt".into()),
                    limit: None,
                },
                Read::TaskFiles {
                    issue: "INF-123".into(),
                    path: String::new(),
                    cursor: None,
                    show_ignored: false,
                },
                Read::MachineSelf,
                Read::MachinesState { status: Some(vec![loopflow_model::contract::WorkExecutionStatus::Ready]) },
                Read::DesktopPortfolio,
                Read::ConfigSettings {
                    directory: repo.path().to_owned(),
                    wave: None,
                    skill: Some("implement".into()),
                    flow: None,
                    step: None,
                },
                Read::ConfigScope {
                    target: loopflow_execution::engine::config::ScopeTarget::General,
                    directory: Some(repo.path().to_owned()),
                    work_id: None,
                },
                Read::ConfigCatalog {},
                Read::ConfigGet {
                    destination: loopflow_execution::config::files::Destination::SharedRepository {
                        repository: repo.path().to_owned(),
                    },
                    key: "agent".into(),
                },
                Read::ConfigExplain {
                    destination:
                        loopflow_execution::config::files::Destination::PersonalRepository {
                            repository: repo.path().to_owned(),
                        },
                    key: "agent".into(),
                },
                Read::FlowList {
                    directory: repo.path().to_owned(),
                },
                Read::DesktopViewGet {
                    directory: repo.path().to_owned(),
                    expression: None,
                },
                Read::DesktopViewGet {
                    directory: repo.path().to_owned(),
                    expression: Some("state:backlog".into()),
                },
                Read::TaskRuns {
                    directory: repo.path().to_owned(),
                    task: "INF-123".into(),
                    after: None,
                },
                Read::SessionHistoryGet {
                    id: session["id"].as_str().unwrap().into(),
                },
                Read::CreationGet {
                    creation_id: "absent-creation".into(),
                    work_id: None,
                    machine: None,
                },
                Read::GraphRunGet { id: graph },
                Read::SessionUsage {
                    days: 0,
                    wave: None,
                    project: None,
                    task: Some("INF-123".into()),
                },
                Read::SessionUsage {
                    days: 30,
                    wave: Some("task-pr-tests".into()),
                    project: None,
                    task: None,
                },
                Read::TaskContext {
                    task: "INF-123".into(),
                },
                Read::TaskList {
                    directory: repo.path().to_owned(),
                    wave: "task-pr-tests".into(),
                    after: None,
                    closed: true,
                },
                Read::MachineList {},
                history(),
                all_plans(),
                Read::PlanList {
                    directory: repo.path().to_owned(),
                    wave: None,
                    task: Some("INF-123".into()),
                    all: false,
                },
                Read::RepoTracker {
                    directory: repo.path().to_owned(),
                },
                Read::WorkLinkResolve {
                    directory: "/".into(),
                    url: format!("loopflow://{folder}/task/INF-123?path=edit.txt&line=1"),
                },
                Read::RepoPath {
                    id: serde_json::from_value(repository["id"].clone()).unwrap(),
                },
                Read::SessionList {
                    directory: repo.path().to_owned(),
                    headless: true,
                    after: None,
                    limit: Some(100),
                    task: None,
                },
                Read::SessionList {
                    directory: repo.path().to_owned(),
                    headless: false,
                    after: None,
                    limit: Some(100),
                    task: Some("INF-123".into()),
                },
                Read::SessionRetention,
                Read::MachineDoctor {},
                // An absolute window: a relative one is measured from each run's now.
                Read::RepoCi {
                    since: "2026-01-01T00:00:00Z".into(),
                    wave: None,
                    repo: None,
                },
                Read::TaskWait {
                    issue: "INF-123".into(),
                    until: loopflow_execution::ops::task::TaskWaitUntil::Terminal,
                },
            ],
            [
                history(),
                all_plans(),
                Read::ViewSelect {
                    expression: Some("kind:task state:open".into()),
                },
                plans(),
                memory(),
                sessions(false),
                sessions(true),
                Read::RepoTracker {
                    directory: work_folder,
                },
                task_pane(),
                Read::TaskStatus {
                    directory: repo.path().to_owned(),
                    issue: "INF-123".into(),
                },
            ],
        ),
        Read::SteerGet { .. } => unreachable!("steer.get is exercised over the wire"),
        Read::UsageReport { .. } => unreachable!("the Work sync fixture reads usage over the wire"),
        Read::SessionContinuity { .. } | Read::SessionLiveTail { .. } | Read::SessionTurnDiffs { .. } => {
            unreachable!("ephemeral Session state is exercised over the wire")
        }
        Read::WorkProof { .. } => unreachable!("proof receipts are read from the checkout over the wire"),
        Read::HarnessCatalog { .. } => unreachable!("the Machine fixture reads the catalog over the wire"),
        Read::SkillList { .. } | Read::WaveList | Read::WavePlan { .. } | Read::WaveGraph { .. } => {
            unreachable!("Desktop-only reads are exercised over the wire below")
        }
    };
    let server = Server::start(repo.path(), home.path());
    let database = home.path().join("loopflow.db");
    // A server read changes no Work.
    let unchanged = |argv: &[&str], serve: &mut dyn FnMut()| {
        let before = changes(&database);
        serve();
        assert_eq!(changes(&database), before, "{argv:?} wrote");
    };
    let directory = repo.path().to_owned();
    let named = "task-pr-tests".to_owned();
    let before = changes(&database);
    assert!(server_read(Read::WaveList)
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["name"] == named));
    assert_eq!(
        server_read(Read::WavePlan {
            directory: directory.clone(),
            wave: named.clone(),
        })["wave"]["name"],
        named
    );
    for wave in [Some(named.clone()), None] {
        assert_eq!(
            server_read(Read::WaveGraph {
                directory: directory.clone(),
                wave: wave.clone(),
            })["wave"],
            serde_json::json!(wave)
        );
    }
    let tree = scoped_tree();
    assert!(tree.argv().is_none(), "work.ls is server-only");
    let saved = server_read(tree.clone());
    assert_eq!(saved["works"][0]["id"], repository["id"]);
    let mut connection = loopflow_execution::machine::client::Connection::open().unwrap();
    let subscription = connection.subscribe(tree).unwrap();
    let frame = connection
        .reading(&subscription)
        .unwrap()
        .expect("a saved tree");
    assert_eq!(frame["body"], saved, "{frame}");
    let catalog = Read::SkillList {
        directory: directory.clone(),
        path: vec!["graph".into()],
    };
    assert!(catalog.argv().is_none());
    assert!(server_read(catalog)
        .as_array()
        .unwrap()
        .iter()
        .any(|row| { row["name"] == "feature" && row["invocation"] == "lf flow run feature" }));
    assert_eq!(changes(&database), before, "Desktop reads changed Work");
    for query in reads {
        let owned = query.argv().unwrap();
        let argv: Vec<&str> = owned.iter().map(String::as_str).collect();
        let printed = read(repo.path(), home.path(), &argv, query.input());
        let mut served = Value::Null;
        unchanged(&argv, &mut || served = server_read(query.clone()));
        let Ok(mut printed) = serde_json::from_str::<Value>(&printed) else {
            // History is rendered text, including its final newline. A path's
            // CLI newline is only its output delimiter.
            let text = if matches!(query, Read::SessionHistoryGet { .. }) {
                printed
            } else {
                printed.trim().into()
            };
            assert_eq!(served, Value::String(text), "{argv:?}");
            continue;
        };
        if matches!(query, Read::MachineDoctor {}) {
            // The CLI and server read the Machine's PTY usage at different times.
            for report in [&mut served, &mut printed] {
                let ptys = report["checks"]
                    .as_array_mut()
                    .unwrap()
                    .iter_mut()
                    .find(|check| check["name"] == "ptys")
                    .expect("machine doctor reports PTY usage");
                *ptys = serde_json::json!({"name": "ptys"});
            }
        }
        assert_eq!(without_clock(served), without_clock(printed), "{argv:?}");
    }
    for served in subscriptions {
        let mut argv = served.argv().unwrap();
        argv.push("--subscribe".into());
        let mut frame = Value::Null;
        let words: Vec<&str> = argv.iter().map(String::as_str).collect();
        unchanged(&words, &mut || {
            let mut connection = loopflow_execution::machine::client::Connection::open().unwrap();
            let id = connection.subscribe(served.clone()).unwrap();
            frame = connection.reading(&id).unwrap().expect("a reading");
        });
        let mut served = frame;
        assert!(served["unavailable"].is_null(), "{argv:?}: {served}");
        let work: loopflow_storage::instrumentation::SqlReceipt =
            serde_json::from_value(served["work"].take()).unwrap();
        assert!(!work.id.is_empty());
        let printed = first_frame(repo.path(), home.path(), &argv);
        assert_eq!(without_clock(served), without_clock(printed), "{argv:?}");
    }

    let directory = repo.path().to_owned();
    let file_revision = || {
        let file = Read::TaskFile {
            issue: "INF-123".into(),
            path: "edit.txt".into(),
            at: None,
            max_bytes: None,
        }
        .read()
        .unwrap();
        file["revision"].as_str().unwrap().to_owned()
    };
    let save = |revision: String| Write::TaskSave {
        directory: directory.clone(),
        issue: "INF-123".into(),
        path: "edit.txt".into(),
        revision,
        content: "saved\n".repeat(12_000),
    };
    let session = session["id"].as_str().unwrap().to_owned();
    // What a write changed, as the app reads it.
    let effect = |issue: &str| {
        without_clock(
            Read::PlanList {
                directory: directory.clone(),
                wave: None,
                task: Some(issue.into()),
                all: false,
            }
            .read()
            .unwrap(),
        )
    };
    // A saved record as the app reads it, and the revision a write names.
    let layout = |work: &str| -> Value {
        Read::DesktopLayout {
            directory: directory.clone(),
            work: work.into(),
        }
        .read()
        .unwrap()
    };
    let revision = |work: &str| layout(work)["revision"].as_i64().unwrap();
    let dashboard = || without_revision(layout("query:served"));
    // A new Write fails to compile here until it is compared too.
    let (writes, arrangement) = match (Write::TaskReopen {
        directory: directory.clone(),
        issue: "INF-123".into(),
    }) {
        // Memory creates a fresh ID and promotion moves it up one edge.
        // a_memory_watch_follows_served_edits_promotions_and_retirement follows the same note.
        Write::MemoryAdd { .. }
        | Write::MemoryEdit { .. }
        | Write::MemoryPromote { .. }
        | Write::MemoryRetire { .. }
        // Creation has its own two-order comparison in served_session_adoption_matches_cli_without_new_execution.
        | Write::TaskCreate { .. }
        | Write::TaskComplete { .. }
        | Write::TaskReopen { .. }
        | Write::TaskAbandon { .. }
        | Write::TaskUpdate { .. }
        | Write::TaskClaim { .. }
        | Write::TaskUnassign { .. }
        | Write::WorkAuto { .. }
        | Write::TaskAutoOff { .. }
        | Write::TaskMove { .. }
        // Each shares its task twin's function; protocol_v2_gateway_runs_work_by_id runs them.
        | Write::WorkCreate { .. }
        | Write::WorkComplete { .. }
        | Write::WorkReopen { .. }
        | Write::WorkAbandon { .. }
        | Write::WorkUpdate { .. }
        | Write::WorkClaim { .. }
        | Write::WorkUnassign { .. }
        | Write::WorkMove { .. }
        | Write::WorkLinkAdd { .. }
        | Write::WorkLinkRm { .. }
        | Write::WorkLinkSync { .. }
        | Write::RunPause { .. }
        | Write::RunContinue { .. }
        | Write::WorkspaceCommit { .. }
        | Write::WorkspaceSync { .. }
        | Write::WorkspaceFileSave { .. }
        // Starting a run or a ship starts Processes; the Task Graph launch tests
        // cover parking at a breakpoint, and comments differ by their saved IDs.
        | Write::TaskRun { .. }
        // The same body ID is compared across adapters in work_admission_vertical_slice.
        | Write::RunAdmit(_)
        | Write::TaskAutoOn { .. }
        | Write::TaskPause { .. }
        | Write::TaskInterrupt { .. }
        | Write::TaskSave { .. }
        | Write::SteerSend { .. }
        // Retracting answers from the steer row; sqlite::steers pins it.
        | Write::SteerRetract { .. }
        // step4_single_writer_e2e answers a migrated checkpoint and races two replies.
        | Write::RunAnswer { .. }
        // Opening answers from work_local; sqlite::work_local pins it.
        | Write::WorkAttend { .. }
        | Write::SessionRename { .. }
        // Forking a turn files a Work with fresh IDs; turn_fork's own test covers its checkout.
        | Write::SessionTurnFork { .. }
        | Write::SessionBind { .. }
        // program_status_cli_observes_available_without_completing_work drives its spelling.
        | Write::SessionStatus { .. }
        | Write::SessionResume { .. }
        | Write::SessionNew { .. }
        | Write::SessionMove { .. }
        | Write::WaveCreate { .. }
        | Write::WaveRename { .. }
        | Write::WaveRemove { .. }
        | Write::WaveMachine { .. }
        | Write::WaveSync { .. }
        // Connecting and reteaming reach Linear; served_planning_binding_matches_cli
        // compares their spelling.
        | Write::WavePlanConnect { .. }
        | Write::WavePlanReteam { .. }
        // Task sync exchanges with the tracker; its spelling is below.
        | Write::TaskSync { .. }
        | Write::FlowCustomize { .. }
        | Write::SkillCustomize { .. }
        // Committing, syncing and creating worktrees change the
        // repository and its remote; their spellings are compared below.
        | Write::CheckoutCreate { .. }
        | Write::FlowRun { .. }
        | Write::SkillRun { .. }
        | Write::DesktopPortfolioSet { .. }
        | Write::DesktopDashboardQuery { .. }
        | Write::DesktopDashboardPin { .. }
        | Write::DesktopDashboardUnpin { .. }
        | Write::DesktopDashboardRename { .. }
        | Write::DesktopDashboardHide { .. }
        | Write::DesktopDashboardShow { .. }
        | Write::DesktopDashboardSlots { .. }
        | Write::DesktopDashboardMove { .. }
        // configuration_edits_use_the_server_without_work_processes covers settings.
        | Write::ConfigSet { .. }
        | Write::ConfigPromote { .. }
        | Write::ConfigPreview { .. }
        | Write::ConfigEdit { .. }
        | Write::ConfigUnset { .. }
        | Write::ConfigTheme { .. } => (
            [
                Write::TaskUpdate {
                    directory: directory.clone(),
                    issue: "INF-123".into(),
                    notes: Some("Served from the app".into()),
                    rank: Some(1),
                },
                Write::TaskMove {
                    machine: None,
                    directory: directory.clone(),
                    issue: "INF-123".into(),
                    wave: None,
                },
                Write::SessionRename {
                    session_id: loopflow_model::id::LfSessionId::from(session.as_str()),
                    work_id: None,
                    machine: None,
                    name: "Served name".into(),
                },
                Write::SessionBind {
                    session_id: loopflow_model::id::LfSessionId::from(session.as_str()),
                    work_id: None,
                    machine: None,
                    task: "INF-123".into(),
                    preview: false,
                },
                // The repository's conversation, one Session and its fresh
                // thread: prepared, never started.
                Write::SessionResume {
                    directory: directory.clone(),
                    id: None,
                    task: None,
                    wave: None,
                    agent: None,
                },
                Write::SessionResume {
                    directory: directory.clone(),
                    id: Some(session.clone()),
                    task: None,
                    wave: None,
                    agent: None,
                },
                Write::SessionNew {
                    request_id: "new-thread-parity".into(),
                    directory: directory.clone(),
                    id: session.clone(),
                    task: None,
                    agent: None,
                },
                // No fixture Session uses Pi, so this selection moves nothing.
                Write::SessionMove {
                    directory: directory.clone(),
                    on: Some("pi".into()),
                    agent: "codex".into(),
                },
                Write::TaskComplete {
                    directory: directory.clone(),
                    issue: unpublished.clone(),
                    children: None,
                },
                Write::TaskReopen {
                    directory: directory.clone(),
                    issue: unpublished.clone(),
                },
                Write::TaskAbandon {
                    directory: directory.clone(),
                    issue: abandoned.clone(),
                },
            ],
            // Each names the revision its last write left, so it is built again
            // before `lf` repeats it.
            [
                // The fixture's Working Tasks hold no Task; the shared order
                // moves through the same tile writer as a Dashboard's.
                Box::new(|| Write::DesktopDashboardMove {
                    directory: directory.clone(),
                    board: "query:served".into(),
                    member: format!("task:{task_id}"),
                    destination: format!("task:{task_id}"),
                    side: None,
                }) as Box<dyn Fn() -> Write>,
                Box::new(|| Write::DesktopDashboardPin {
                    directory: directory.clone(),
                    id: "served".into(),
                    revision: revision("query:served"),
                }),
                Box::new(|| Write::DesktopDashboardRename {
                    directory: directory.clone(),
                    id: "served".into(),
                    name: "Served board".into(),
                    revision: revision("query:served"),
                }),
                // A hidden tile is no longer one to hide: show it before each hide.
                Box::new(|| {
                    let _ = loopflow_execution::machine::client::Connection::open().and_then(|mut c| {
                        c.request(loopflow::server::wire::Operation::Write(
                            Write::DesktopDashboardShow {
                                directory: directory.clone(),
                                id: "served".into(),
                                member: format!("task:{task_id}"),
                            },
                        ))
                    });
                    Write::DesktopDashboardHide {
                        directory: directory.clone(),
                        id: "served".into(),
                        member: format!("task:{task_id}"),
                    }
                }),
                Box::new(|| Write::DesktopDashboardSlots {
                    directory: directory.clone(),
                    id: "served".into(),
                    revision: revision("query:served"),
                    slots: "null".into(),
                }),
                Box::new(|| Write::DesktopDashboardQuery {
                    directory: directory.clone(),
                    id: "served".into(),
                    expression: "state:backlog".into(),
                    revision: Some(revision("query:served")),
                }),
            ],
        ),
    };
    // Compare the saved Work after a served write and its CLI equivalent.
    // Edit receipts share the Work ID. The other receipts match in full.
    let compare = |served: Write, again: &dyn Fn() -> Write, effect: &dyn Fn() -> Value| {
        let argv = spelled(&served);
        let edit_receipt = matches!(
            &served,
            Write::TaskUpdate { .. } | Write::TaskMove { machine: None, .. }
        );
        let abandon_receipt = matches!(&served, Write::TaskAbandon { .. });
        let before = processes(&database);
        let written = server_write(served);
        assert_eq!(
            processes(&database),
            before,
            "served write fabricated a Process: {argv:?}"
        );
        // Nothing it started outlives it: no provider, no child of the app.
        assert_eq!(children().trim(), server.child.id().to_string(), "{argv:?}");
        let effected = effect();
        let again = again();
        let args = spelled(&again);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let printed = read(repo.path(), home.path(), &args, again.input());
        assert_eq!(effect(), effected, "{argv:?}");
        let printed: Value = serde_json::from_str(&printed)
            .unwrap_or_else(|error| panic!("{argv:?} printed no JSON ({error}): {printed}"));
        if abandon_receipt {
            // The wire answers the identifier; the CLI prints the whole Work row.
            assert_eq!(written, printed["task"]["identifier"], "{argv:?}");
        } else if edit_receipt {
            assert!(written["id"].is_string(), "{written}");
            assert_eq!(written["id"], printed["task"]["id"], "{argv:?}");
        } else {
            assert_eq!(
                without_times(without_save_time(without_clock(written))),
                without_times(without_save_time(without_clock(printed))),
                "{argv:?}"
            );
        }
    };
    for write in writes {
        let issue = match &write {
            Write::TaskComplete { issue, .. }
            | Write::TaskReopen { issue, .. }
            | Write::TaskAbandon { issue, .. } => issue.clone(),
            _ => "INF-123".to_owned(),
        };
        compare(write.clone(), &|| write.clone(), &|| effect(&issue));
    }
    // A save names the revision it replaces, which the first save changed.
    compare(save(file_revision()), &|| save(file_revision()), &|| {
        effect("INF-123")
    });
    // Claiming and unassigning leave the same owner, which each prints from the
    // store. Every claim appends to the ownership log, so the log itself differs.
    for claimed in [true, false] {
        let (directory, issue) = (directory.clone(), "INF-123".to_owned());
        let ownership = if claimed {
            Write::TaskClaim { directory, issue }
        } else {
            Write::TaskUnassign { directory, issue }
        };
        let before = processes(&database);
        let written = server_write(ownership.clone());
        assert_eq!(
            processes(&database),
            before,
            "served ownership fabricated a Process"
        );
        let args = spelled(&ownership);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let printed: Value =
            serde_json::from_str(&read(repo.path(), home.path(), &args, None)).unwrap();
        assert_eq!(written["owner"], printed["owner"], "{args:?}");
        assert_eq!(written["owner"].is_null(), !claimed, "{written}");
    }
    // No run is live, so an interrupt reaches nothing, in the app as through `lf`.
    let interrupt = Write::TaskInterrupt {
        directory: directory.clone(),
        issue: "INF-123".into(),
    };
    compare(interrupt.clone(), &|| interrupt.clone(), &|| {
        effect("INF-123")
    });
    // A Task steer also makes the server start the Task's quit
    // primary conversation (`session_steers` covers that), so this Task has none.
    rusqlite::Connection::open(&database)
        .unwrap()
        .execute("DELETE FROM task_primary_sessions", [])
        .unwrap();
    let task: String = rusqlite::Connection::open(&database)
        .unwrap()
        .query_row(
            "SELECT id FROM tasks WHERE issue_identifier='INF-123'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let saved = Write::SteerSend {
        target: loopflow_model::contract::SteerTarget::Work {
            work_id: loopflow_model::id::WorkId::parse(&task).unwrap(),
        },
        body: "served true".to_owned(),
        delivery: loopflow_storage::steer::SteerDeliveryMode::Immediate,
        work_id: None,
        machine: None,
    };
    let before = processes(&database);
    let written = server_write(saved);
    assert_eq!(
        processes(&database),
        before,
        "served comment fabricated a Process"
    );
    // `steer.send` names no checkout; `lf steer` runs in one.
    let printed: Value = serde_json::from_str(&read(
        repo.path(),
        home.path(),
        &["steer", "INF-123", "served true", "--json"],
        None,
    ))
    .unwrap();
    for receipt in [&written, &printed] {
        assert_eq!(receipt["identifier"], "INF-123");
        assert_eq!(receipt["delivery"]["reached"], "owner");
        assert!(receipt["delivery"]["runs_on"].is_null());
        assert!(receipt.get("comments").is_none());
    }
    let reader = |r: &Value| {
        r["delivery"]["sentence"]
            .as_str()
            .unwrap()
            .replace(r["steer_id"].as_str().unwrap(), "<id>")
    };
    assert_eq!(reader(&written), reader(&printed));
    // `steer.send` queues a Task's steer, and addresses a repository by its
    // Work ID alone.
    let ids = |sql: &str| -> String {
        rusqlite::Connection::open(&database)
            .unwrap()
            .query_row(sql, [], |row| row.get(0))
            .unwrap()
    };
    for work in [
        ids("SELECT id FROM tasks WHERE issue_identifier='INF-123'"),
        ids("SELECT id FROM repository_plans WHERE selected=1"),
    ] {
        let receipt = server_write(Write::SteerSend {
            target: loopflow_model::contract::SteerTarget::Work {
                work_id: loopflow_model::id::WorkId::parse(&work).unwrap(),
            },
            body: "After this turn".into(),
            delivery: loopflow_storage::steer::SteerDeliveryMode::AfterTurn,
            work_id: None,
            machine: None,
        });
        let steer = receipt["steer_id"].as_str().unwrap();
        assert_eq!(
            ids(&format!(
                "SELECT delivery_mode FROM steers WHERE id='{steer}'"
            )),
            "after_turn"
        );
    }
    let stop = Write::TaskAutoOff {
        directory: directory.clone(),
        issue: placed.task.id.to_string(),
        reason: None,
    };
    let stopped = || {
        Read::TaskGet {
            directory: directory.clone(),
            issue: "INF-123".into(),
        }
        .read()
        .unwrap()["execution"]["auto"]["by"]
            .clone()
    };
    // Auto is the Task's setting: this Task has taken up no Graph and keeps
    // the off, served or through `lf`.
    compare(stop.clone(), &|| stop.clone(), &stopped);
    assert!(!stopped().is_null(), "a Task with no Graph lost its off");
    // Why auto went off is a comment on the Task.
    server_write(Write::TaskAutoOff {
        directory: directory.clone(),
        issue: "INF-123".into(),
        reason: Some("waiting on the design".into()),
    });
    let pane = Read::TaskGet {
        directory: directory.clone(),
        issue: "INF-123".into(),
    }
    .read()
    .unwrap();
    assert!(
        pane["comments"]["comments"]
            .as_array()
            .unwrap()
            .iter()
            .any(|comment| comment["body"]
                .as_str()
                .is_some_and(|body| body.starts_with("waiting on the design"))),
        "{}",
        pane["comments"]
    );

    // Which repositories the app shows, as the app reads them.
    let portfolio = || without_clock(Read::DesktopPortfolio.read().unwrap());
    let manual = Write::DesktopPortfolioSet {
        change: loopflow_execution::portfolio::PortfolioCommand::Manual,
    };
    compare(manual.clone(), &|| manual.clone(), &portfolio);
    // A customized Graph is the builtin's copy in the repository.
    let customized = || {
        Value::from(fs::read_to_string(repo.path().join(".lf/flows/code.yaml")).unwrap_or_default())
    };
    let customize = Write::FlowCustomize {
        directory: directory.clone(),
        name: "code".into(),
    };
    // `lf` writes its own copy, not the app's.
    let recustomize = || {
        fs::remove_file(repo.path().join(".lf/flows/code.yaml")).unwrap();
        customize.clone()
    };
    compare(customize.clone(), &recustomize, &customized);
    // A bind preview names the Task a bind would assign and assigns nothing.
    let bind_preview = Write::SessionBind {
        session_id: loopflow_model::id::LfSessionId::from(session.as_str()),
        work_id: None,
        machine: None,
        task: "INF-123".into(),
        preview: true,
    };
    compare(bind_preview.clone(), &|| bind_preview.clone(), &|| {
        effect("INF-123")
    });
    // Arrangement persists without a Process, in the app as through `lf`.
    let create = Write::DesktopDashboardQuery {
        directory: directory.clone(),
        id: "served".into(),
        expression: format!("task:{task_id}"),
        revision: None,
    };
    let created = server_write(create);
    assert_eq!(layout("query:served")["id"], "served", "{created}");
    for write in arrangement {
        compare(write(), &*write, &dashboard);
    }
    // A refused write names its code and changes nothing; the CLI refuses
    // the same spelling. The default diagnostic log includes the request
    // trace, target, outcome and real server PID.
    use loopflow::server::wire::Operation;
    use loopflow_execution::engine::ErrorCode;
    let failure = Write::SessionRename {
        session_id: loopflow_model::id::LfSessionId::from(session.as_str()),
        work_id: None,
        machine: None,
        name: " ".into(),
    };
    let refused = loopflow_execution::machine::client::Connection::open()
        .unwrap()
        .request(Operation::Write(failure.clone()))
        .unwrap_err()
        .downcast::<loopflow_execution::engine::Error>()
        .unwrap();
    assert_eq!(refused.code, ErrorCode::Invalid, "{refused:?}");
    let cli = isolated_lf(repo.path(), home.path(), &spelled(&failure))
        .wait_with_output()
        .unwrap();
    assert_ne!(cli.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&cli.stderr).contains(&refused.message));
    let log = fs::read_to_string(home.path().join("logs/lf.log")).unwrap();
    assert!(log.lines().any(|line| line.contains("request finished")
        && line.contains("code=1")
        && line.contains(&session)
        && line.contains(&format!("pid={}", server.child.id()))));

    // Concurrent edits name distinct durable Sessions and never create an OS
    // Process per request. Each returned trace resolves to only its own target.
    let other_repo = TestRepo::new();
    other_repo.create_file(".lf/config.yaml", "default_agent: codex\n");
    let other: Value = serde_json::from_str(&read(
        other_repo.path(),
        home.path(),
        &["session", "resume", "--prepare", "--json"],
        None,
    ))
    .unwrap();
    let other = other["id"].as_str().unwrap().to_owned();
    let before = processes(&database);
    let traces = std::thread::scope(|threads| {
        let requests: Vec<_> = [(&session, "First request"), (&other, "Second request")]
            .into_iter()
            .map(|(id, name)| {
                let change = Write::SessionRename {
                    session_id: loopflow_model::id::LfSessionId::from(id.as_str()),
                    work_id: None,
                    machine: None,
                    name: name.into(),
                };
                threads.spawn(move || {
                    let loopflow_execution::machine::client::Response {
                        trace_id,
                        result: saved,
                        revisions: _,
                    } = loopflow_execution::machine::client::Connection::open()
                        .unwrap()
                        .request(Operation::Write(change))
                        .unwrap();
                    assert_eq!(saved["id"], *id);
                    assert_eq!(saved["title"], name);
                    (trace_id, id.clone())
                })
            })
            .collect();
        requests
            .into_iter()
            .map(|request| request.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(processes(&database), before);
    assert_ne!(traces[0].0, traces[1].0);
    let log = fs::read_to_string(home.path().join("logs/lf.log")).unwrap();
    for (trace, target) in &traces {
        let lines: Vec<_> = log
            .lines()
            .filter(|line| line.contains(trace.as_str()))
            .collect();
        assert!(lines
            .iter()
            .any(|line| line.contains("request started") && line.contains(target)));
        assert!(lines
            .iter()
            .any(|line| line.contains("request finished") && line.contains("code=0")));
    }

    // A provider transcript without a usable cwd adopts the request's directory,
    // even when another request prepares a conversation in a different repository.
    let before = processes(&database);
    std::thread::scope(|threads| {
        let requests: Vec<_> = [("codex", repo.path()), ("claude", other_repo.path())]
            .into_iter()
            .map(|(provider, directory)| {
                let id = uuid::Uuid::new_v4().to_string();
                let transcript = if provider == "codex" {
                    home.path().join(format!(
                        ".codex/sessions/2026/11/04/rollout-time-{id}.jsonl"
                    ))
                } else {
                    home.path()
                        .join(format!(".claude/projects/test/{id}.jsonl"))
                };
                fs::create_dir_all(transcript.parent().unwrap()).unwrap();
                fs::write(transcript, "{}\n").unwrap();
                threads.spawn(move || {
                    let saved = server_write(Write::SessionResume {
                        directory: directory.to_owned(),
                        id: Some(id),
                        task: None,
                        wave: None,
                        agent: None,
                    });
                    assert_eq!(
                        Path::new(saved["cwd"].as_str().unwrap())
                            .canonicalize()
                            .unwrap(),
                        directory.canonicalize().unwrap()
                    );
                    assert_eq!(saved["provider"], provider);
                })
            })
            .collect();
        for request in requests {
            request.join().unwrap();
        }
    });
    assert_eq!(processes(&database), before);

    // An admitted request survives a lost reply. Never resend it: inspect the
    // persisted result after dropping the connection while the write is held.
    let lock = rusqlite::Connection::open(&database).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    let mut connection = loopflow_execution::machine::client::Connection::open().unwrap();
    connection
        .send(Operation::Write(Write::SessionRename {
            session_id: loopflow_model::id::LfSessionId::from(other.as_str()),
            work_id: None,
            machine: None,
            name: "After disconnect".into(),
        }))
        .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let log = fs::read_to_string(home.path().join("logs/lf.log")).unwrap();
        if log
            .lines()
            .any(|line| line.contains("request started") && line.contains("After disconnect"))
        {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "write was not admitted: {log}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(connection);
    lock.execute_batch("ROLLBACK").unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let name: String = lock
            .query_row(
                "SELECT title FROM agent_sessions WHERE id=?1",
                [&other],
                |row| row.get(0),
            )
            .unwrap();
        if name == "After disconnect" {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "admitted write did not finish: {}",
            fs::read_to_string(home.path().join("logs/lf.log")).unwrap()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    // Last, since the detached run's Processes finish on their own clock:
    // `task.run` starts `lf task run` detached and answers what it reports.
    // This fixture's Task has no launchable planning, so the run it started
    // reports the refusal `lf task run` prints, and nothing ran.
    let run = Write::TaskRun {
        directory: directory.clone(),
        issue: "INF-123".into(),
        request: loopflow_execution::engine::task::TaskRunRequest {
            graph: None,
            from: Some("demo".into()),
            agent: None,
            approve: false,
            at_arrival: None,
            decision: None,
            reason: None,
        },
    };
    let refused = loopflow_execution::machine::client::Connection::open()
        .unwrap()
        .request(loopflow::server::wire::Operation::Write(run))
        .unwrap_err()
        .downcast::<loopflow_execution::engine::Error>()
        .unwrap();
    assert!(
        refused
            .message
            .contains("Task planning has invalid ownership"),
        "{refused:?}"
    );
}

/// The processes this test started that are still running.
fn children() -> String {
    let output = std::process::Command::new("pgrep")
        .args(["-P", &std::process::id().to_string()])
        .output()
        .unwrap();
    String::from_utf8(output.stdout).unwrap()
}

/// A saved record without its revision, which each save advances.
fn without_revision(mut value: Value) -> Value {
    if let Some(fields) = value.as_object_mut() {
        fields.remove("revision");
    }
    value
}

/// Each Work domain's revision and the Processes recorded.
fn changes(database: &Path) -> Vec<(String, i64)> {
    rusqlite::Connection::open(database)
        .unwrap()
        .prepare("SELECT domain, revision FROM store_revisions ORDER BY domain")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// A save without its recoveries' directories, which each save names by its time.
fn without_save_time(mut value: Value) -> Value {
    if let Some(recoveries) = value
        .pointer_mut("/file/recoveries")
        .and_then(Value::as_array_mut)
    {
        for recovery in recoveries {
            recovery.as_object_mut().unwrap().remove("directory");
        }
    }
    value
}

/// The `processes` revision: every Process recorded or forgotten moves it.
fn processes(database: &Path) -> i64 {
    rusqlite::Connection::open(database)
        .unwrap()
        .query_row(
            "SELECT revision FROM store_revisions WHERE domain='processes'",
            [],
            |row| row.get(0),
        )
        .unwrap()
}

/// The first frame `lf <args>` prints, with its stdin held open as a subscription's
/// parent holds it.
fn first_frame(repo: &Path, home: &Path, args: &[String]) -> Value {
    let mut child = isolated_lf(repo, home, args);
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    serde_json::from_str(&line).unwrap_or_else(|_| panic!("{args:?}: no frame"))
}

/// `value` without the times a reading stamps when it runs.
fn without_clock(mut value: Value) -> Value {
    match &mut value {
        Value::Object(fields) => {
            fields.retain(|key, _| {
                !(key == "evidence_age_secs" || key == "generated_at" || key == "observed_at")
            });
            for field in fields.values_mut() {
                *field = without_clock(field.take());
            }
        }
        Value::Array(items) => {
            for item in items {
                *item = without_clock(item.take());
            }
        }
        _ => {}
    }
    value
}

fn server_read(query: loopflow::lf::commands::read::Read) -> Value {
    let kind = serde_json::to_value(&query).unwrap()["kind"].clone();
    let result = loopflow_execution::machine::client::Connection::open()
        .unwrap()
        .request(loopflow::server::wire::Operation::Read(query))
        .unwrap()
        .result;
    assert_declared_result(kind.as_str().unwrap(), &result);
    result
}

/// `result` has the shape `lf server describe` declares for `kind`.
fn assert_declared_result(kind: &str, result: &Value) {
    let schema = loopflow::server::schema::describe();
    let read = schema["$defs"]["Read"]["oneOf"]
        .as_array()
        .unwrap()
        .iter()
        .find(|arm| arm["properties"]["kind"]["const"] == kind)
        .unwrap_or_else(|| panic!("{kind} is not in the schema"));
    let mut declared = read["x-result"].clone();
    declared["$defs"] = schema["$defs"].clone();
    let validator = jsonschema::draft202012::new(&declared).unwrap();
    let failed: Vec<_> = validator
        .iter_errors(result)
        .map(|error| format!("{}: {error}", error.instance_path()))
        .collect();
    assert!(failed.is_empty(), "{kind} answered {result}: {failed:#?}");
}

fn server_write(change: loopflow::lf::commands::write::Write) -> Value {
    loopflow_execution::machine::client::Connection::open()
        .unwrap()
        .request(loopflow::server::wire::Operation::Write(change))
        .unwrap()
        .result
}

/// The ID of the fixture Task `INF-123`.
fn served_task(home: &Path) -> loopflow_model::id::WorkId {
    let id: String = rusqlite::Connection::open(home.join("loopflow.db"))
        .unwrap()
        .query_row(
            "SELECT id FROM tasks WHERE issue_identifier='INF-123'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    loopflow_model::id::WorkId::parse(&id).unwrap()
}

/// The `lf` command each write equals, printing with `--json` what the
/// server returns for it.
fn spelled(write: &loopflow::lf::commands::write::Write) -> Vec<String> {
    use loopflow::lf::commands::write::Write;
    use loopflow_execution::portfolio::PortfolioCommand;
    let path = |path: &Path| path.display().to_string();
    let (directory, words): (String, Vec<String>) = match write {
        Write::MemoryAdd {
            directory,
            target,
            body,
        } => {
            let mut args = words(&["memory", "add", "--json"]);
            args.extend(target.flags());
            args.extend(words(&["--", body]));
            (path(directory), args)
        }
        Write::MemoryEdit {
            directory,
            id,
            body,
        } => (
            path(directory),
            words(&["memory", "edit", id, "--json", "--", body]),
        ),
        Write::MemoryRetire { directory, id } => {
            (path(directory), words(&["memory", "retire", id, "--json"]))
        }
        Write::MemoryPromote {
            directory,
            id,
            target,
        } => {
            let mut args = words(&["memory", "promote", id, "--json"]);
            args.extend(target.flags());
            (path(directory), args)
        }
        Write::TaskCreate {
            directory,
            request_id,
            title,
            request,
            wave,
            parent,
            graph,
            session,
            run,
        } => {
            let mut args = words(&["task", "create", "--request-id", request_id, "--json"]);
            for (flag, value) in [
                ("--title", title),
                ("--notes", request),
                ("--wave", wave),
                ("--parent", parent),
                ("--graph", graph),
                ("--session", session),
            ] {
                if let Some(value) = value {
                    args.extend([flag.into(), value.clone()]);
                }
            }
            if *run {
                args.push("--run".into());
            }
            (path(directory), args)
        }
        Write::TaskComplete {
            directory,
            issue,
            children,
        } => {
            let mut args = words(&["task", "complete", issue]);
            if let Some(children) = children {
                args.push("--children".into());
                args.push(
                    serde_json::to_value(children)
                        .unwrap()
                        .as_str()
                        .unwrap()
                        .into(),
                );
            }
            args.push("--json".into());
            (path(directory), args)
        }
        Write::TaskReopen { directory, issue } => {
            (path(directory), words(&["task", "reopen", issue, "--json"]))
        }
        Write::TaskUpdate {
            directory,
            issue,
            notes,
            rank,
        } => {
            let mut args = words(&["work", "update", issue]);
            args.extend(notes.iter().map(|notes| format!("--description={notes}")));
            args.extend(rank.iter().map(|rank| format!("--rank={rank}")));
            args.push("--json".into());
            (path(directory), args)
        }
        Write::TaskAbandon { directory, issue } => (
            path(directory),
            words(&["task", "abandon", issue, "--json"]),
        ),
        Write::TaskClaim { directory, issue } => {
            (path(directory), words(&["task", "claim", issue, "--json"]))
        }
        Write::TaskUnassign { directory, issue } => (
            path(directory),
            words(&["task", "unassign", issue, "--json"]),
        ),
        Write::TaskAutoOff {
            directory,
            issue,
            reason,
        } => {
            let mut spelled = words(&["task", "auto", "off", issue, "--json"]);
            if let Some(reason) = reason {
                spelled.extend(words(&["--reason", reason]));
            }
            (path(directory), spelled)
        }
        Write::TaskSync { directory, issue } => {
            (path(directory), words(&["work", "link", "sync", issue]))
        }
        Write::RunAdmit(request) => {
            use loopflow_model::contract::FlowSelector;

            let mut spelled = Vec::new();
            if request.approve {
                spelled.push("--batch".to_owned());
            }
            if let Some(agent) = &request.agent {
                spelled.extend(words(&["--agent", agent]));
            }
            spelled.extend(words(&[
                "work",
                "admit",
                "--json",
                "--request-id",
                &request.creation_id,
            ]));
            if let Some(from) = &request.from {
                spelled.extend(words(&["--from", from]));
            }
            if let Some(FlowSelector::Inline { yaml }) = &request.flow {
                spelled.extend(words(&["--flow", yaml]));
            }
            spelled.extend(words(&["--", request.work_id.as_str()]));
            if let Some(FlowSelector::Named { name }) = &request.flow {
                spelled.push(name.clone());
            }
            ("/".into(), spelled)
        }
        Write::TaskRun {
            directory,
            issue,
            request,
        } => (path(directory), request.argv(issue)),
        Write::TaskAutoOn { directory, issue } => (
            path(directory),
            words(&["work", "auto", "on", issue, "--json"]),
        ),
        Write::TaskPause { directory, issue } => {
            (path(directory), words(&["task", "pause", issue, "--json"]))
        }
        Write::TaskInterrupt { directory, issue } => (
            path(directory),
            words(&["task", "interrupt", issue, "--json"]),
        ),
        Write::TaskMove {
            directory,
            issue,
            wave,
            machine,
        } => (
            path(directory),
            match machine {
                Some(machine) => words(&["work", "move", issue, "--to", machine, "--json"]),
                None => words(&[
                    "work",
                    "update",
                    issue,
                    "--parent",
                    wave.as_deref().unwrap_or("none"),
                    "--json",
                ]),
            },
        ),
        Write::TaskSave {
            directory,
            issue,
            path: file,
            revision,
            ..
        } => (
            path(directory),
            words(&[
                "task",
                "save",
                issue,
                file,
                "--revision",
                revision,
                "--json",
            ]),
        ),
        Write::SteerSend { .. } => unreachable!("names no checkout; compared in place"),
        Write::WorkCreate { .. }
        | Write::WorkComplete { .. }
        | Write::WorkReopen { .. }
        | Write::WorkAbandon { .. }
        | Write::WorkUpdate { .. }
        | Write::WorkClaim { .. }
        | Write::WorkUnassign { .. }
        | Write::WorkMove { .. }
        | Write::WorkLinkAdd { .. }
        | Write::WorkLinkRm { .. }
        | Write::WorkLinkSync { .. }
        | Write::WorkAuto { .. }
        | Write::RunPause { .. }
        | Write::RunContinue { .. }
        | Write::WorkspaceCommit { .. }
        | Write::WorkspaceSync { .. }
        | Write::WorkspaceFileSave { .. } => {
            unreachable!("names no checkout; shares its task twin")
        }
        Write::SessionRename {
            session_id: id,
            name,
            ..
        } => (
            "/".into(),
            words(&["session", "rename", "--json", "--", id.as_str(), name]),
        ),
        Write::SessionStatus {
            session_id: id,
            terminal,
            agent_process,
            stream,
            sequence,
            ..
        } => {
            let sequence = sequence.to_string();
            let mut spelled = words(&[
                "session",
                "observe-status",
                "--json",
                id,
                "--terminal",
                terminal,
                "--stream",
                stream,
                "--sequence",
                &sequence,
            ]);
            if let Some(agent_process) = agent_process {
                spelled.extend(words(&["--agent-process", agent_process]));
            }
            ("/".into(), spelled)
        }
        Write::SessionBind {
            session_id: id,
            task,
            preview,
            ..
        } => {
            let mut spelled = words(&["session", "bind", "--json", "--task", task]);
            if *preview {
                spelled.push("--dry-run".into());
            }
            spelled.extend(words(&["--", id.as_str()]));
            ("/".into(), spelled)
        }
        Write::SessionResume {
            directory,
            id,
            task,
            wave,
            agent,
        } => {
            let mut spelled = Vec::new();
            if let Some(agent) = agent {
                spelled.extend(words(&["--agent", agent]));
            }
            spelled.extend(words(&["session", "resume"]));
            if id.is_none() && task.is_none() && wave.is_none() {
                spelled.push("--repository".into());
            }
            spelled.extend(id.clone());
            if let Some(task) = task {
                spelled.extend(words(&["--work", task]));
            }
            if let Some(wave) = wave {
                spelled.extend(words(&["--work", wave]));
            }
            spelled.extend(words(&["--prepare", "--json"]));
            (path(directory), spelled)
        }
        Write::SessionMove {
            directory,
            on,
            agent,
        } => {
            let mut spelled = words(&["--agent", agent, "session", "restart", "--all", "--json"]);
            if let Some(on) = on {
                spelled.extend(words(&["--on", on]));
            }
            (path(directory), spelled)
        }
        Write::SessionNew {
            directory,
            id,
            agent,
            request_id,
            task: _,
        } => {
            let mut spelled = Vec::new();
            if let Some(agent) = agent {
                spelled.extend(words(&["--agent", agent]));
            }
            spelled.extend(words(&[
                "session",
                "restart",
                id,
                "--prepare",
                "--json",
                "--request-id",
                request_id,
            ]));
            (path(directory), spelled)
        }
        Write::WaveRename { .. }
        | Write::WaveRemove { .. }
        | Write::WaveMachine { .. }
        | Write::WaveCreate { .. }
        | Write::WaveSync { .. }
        | Write::WavePlanConnect { .. }
        | Write::WavePlanReteam { .. }
        | Write::SteerRetract { .. }
        | Write::RunAnswer { .. }
        | Write::SessionTurnFork { .. }
        | Write::WorkAttend { .. } => unreachable!("Desktop-only write"),
        Write::FlowCustomize { directory, name } => (
            path(directory),
            words(&["flow", "customize", name, "--json"]),
        ),
        Write::SkillCustomize {
            directory,
            name,
            full,
        } => {
            let mut spelled = words(&["skill", "customize", name]);
            if *full {
                spelled.push("--full".into());
            }
            spelled.push("--json".into());
            (path(directory), spelled)
        }
        Write::FlowRun {
            directory,
            name,
            message,
            agent,
        }
        | Write::SkillRun {
            directory,
            name,
            message,
            agent,
        } => {
            let noun: &[&str] = if matches!(write, Write::FlowRun { .. }) {
                &["flow", "run"]
            } else {
                &["skill"]
            };
            let mut spelled = words(&["--batch"]);
            if let Some(agent) = agent {
                spelled.extend(words(&["--agent", agent]));
            }
            spelled.extend(words(noun));
            spelled.push(name.clone());
            spelled.extend(message.clone());
            (path(directory), spelled)
        }
        Write::CheckoutCreate {
            directory,
            name,
            preview,
            persistent,
            stack,
        } => {
            let mut spelled = words(&["wt", "create", name]);
            if *preview {
                spelled.push("--plan".into());
            }
            if *persistent {
                spelled.push("--persistent".into());
            }
            if *stack {
                spelled.push("--stack".into());
            }
            spelled.push("--json".into());
            (path(directory), spelled)
        }
        Write::DesktopPortfolioSet { change } => {
            let mut spelled = words(&["desktop", "portfolio"]);
            match change {
                PortfolioCommand::Folder { path: folder } => {
                    spelled.push("folder".into());
                    spelled.extend(folder.as_deref().map(path));
                }
                PortfolioCommand::Manual => spelled.push("manual".into()),
                PortfolioCommand::Add { paths } | PortfolioCommand::Import { paths } => {
                    let verb = if matches!(change, PortfolioCommand::Add { .. }) {
                        "add"
                    } else {
                        "import"
                    };
                    spelled.push(verb.into());
                    spelled.extend(paths.iter().map(|each| path(each)));
                }
                PortfolioCommand::Remove { path: removed } => {
                    spelled.extend(["remove".into(), path(removed)]);
                }
            }
            spelled.push("--json".into());
            ("/".into(), spelled)
        }
        Write::DesktopDashboardQuery {
            directory,
            id,
            expression,
            revision,
        } => {
            let mut spelled = words(&["desktop", "dashboard", "query"]);
            spelled.extend(revision.map(|revision| format!("--revision={revision}")));
            spelled.extend(words(&["--", id, expression]));
            (path(directory), spelled)
        }
        Write::DesktopDashboardPin {
            directory,
            id,
            revision,
        } => (
            path(directory),
            words(&[
                "desktop",
                "dashboard",
                "pin",
                &format!("--revision={revision}"),
                "--",
                id,
            ]),
        ),
        Write::DesktopDashboardUnpin {
            directory,
            id,
            revision,
        } => (
            path(directory),
            words(&[
                "desktop",
                "dashboard",
                "unpin",
                &format!("--revision={revision}"),
                "--",
                id,
            ]),
        ),
        Write::DesktopDashboardRename {
            directory,
            id,
            name,
            revision,
        } => (
            path(directory),
            words(&[
                "desktop",
                "dashboard",
                "rename",
                &format!("--revision={revision}"),
                "--",
                &format!("query:{id}"),
                name,
            ]),
        ),
        Write::DesktopDashboardHide {
            directory,
            id,
            member,
        } => (
            path(directory),
            words(&[
                "desktop",
                "dashboard",
                "hide",
                &format!("query:{id}/{member}"),
            ]),
        ),
        Write::DesktopDashboardShow {
            directory,
            id,
            member,
        } => (
            path(directory),
            words(&[
                "desktop",
                "dashboard",
                "show",
                &format!("query:{id}/{member}"),
            ]),
        ),
        Write::DesktopDashboardSlots {
            directory,
            id,
            revision,
            ..
        } => (
            path(directory),
            words(&[
                "desktop",
                "dashboard",
                "slots",
                &format!("query:{id}"),
                &format!("--revision={revision}"),
            ]),
        ),
        Write::DesktopDashboardMove {
            directory,
            board,
            member,
            destination,
            side,
        } => {
            let mut args = words(&[
                "desktop",
                "dashboard",
                "move",
                &format!("{board}/{member}"),
                "--destination",
                destination,
            ]);
            if let Some(side) = side {
                use loopflow_storage::work::selection::DropSide;
                args.extend(words(&[
                    "--side",
                    match side {
                        DropSide::Before => "before",
                        DropSide::After => "after",
                    },
                ]));
            }
            (path(directory), args)
        }
        Write::ConfigSet { .. }
        | Write::ConfigPromote { .. }
        | Write::ConfigPreview { .. }
        | Write::ConfigEdit { .. }
        | Write::ConfigUnset { .. }
        | Write::ConfigTheme { .. } => {
            unreachable!("settings writes are compared on their own")
        }
    };
    let mut argv = vec!["--cwd".to_owned(), directory];
    argv.extend(words);
    argv
}

fn words(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| (*word).to_owned()).collect()
}

/// `value` without the times each write stamps when it runs.
fn without_times(mut value: Value) -> Value {
    match &mut value {
        Value::Object(fields) => {
            fields.retain(|key, _| !key.ends_with("_at") && key != "revision");
            for field in fields.values_mut() {
                *field = without_times(field.take());
            }
        }
        Value::Array(items) => {
            for item in items {
                *item = without_times(item.take());
            }
        }
        _ => {}
    }
    value
}

#[test]
fn served_wave_lifecycle_keeps_the_same_work() {
    use loopflow::lf::commands::write::Write;

    let home = tempfile::tempdir().unwrap();
    let _env = EnvGuard::with_home(&[], Some(home.path()));
    std::env::set_var("LF_HOME", home.path().canonicalize().unwrap());
    let repo = TestRepo::new();
    let _server = Server::start(repo.path(), home.path());
    let name = "desktop";
    let renamed = "desktop-renamed";
    let created = server_write(Write::WaveCreate {
        directory: repo.path().into(),
        wave: name.into(),
        objective: Some("Keep the creation identity".into()),
    });
    let refreshed = server_write(Write::WaveSync {
        directory: repo.path().into(),
        wave: name.into(),
    });
    assert_eq!(refreshed["wave"]["id"], created["id"]);
    let machine = server_write(Write::WaveMachine {
        directory: repo.path().into(),
        wave: name.into(),
        machine: "local".into(),
    });
    assert_eq!(machine["value"], "local");
    let moved = server_write(Write::WaveRename {
        directory: repo.path().into(),
        wave: name.into(),
        name: renamed.into(),
    });
    assert_eq!(moved["id"], created["id"]);
    assert_eq!(moved["from"], name);
    assert_eq!(moved["to"], renamed);
    assert!(!repo.path().join(format!(".lf/wave/{name}")).exists());
    assert!(!repo.path().join(".lf/wave").exists());
    let preview = server_write(Write::WaveRemove {
        directory: repo.path().into(),
        wave: renamed.into(),
        preview: true,
    });
    assert_eq!(preview["id"], moved["id"]);
    assert_eq!(preview["has_files"], false);
    let removed = server_write(Write::WaveRemove {
        directory: repo.path().into(),
        wave: renamed.into(),
        preview: false,
    });
    assert_eq!(removed["id"], moved["id"]);
    assert!(!repo.path().join(".lf/wave").exists());
}

#[test]
fn served_task_create_survives_a_dropped_connection_and_server_restart() {
    use loopflow::lf::commands::{read::Read, write::Write};
    use loopflow::server::wire::{Operation, REVISION};
    use std::io::Write as _;
    use std::os::unix::net::UnixStream;

    let home = tempfile::tempdir().unwrap();
    let _env = EnvGuard::with_home(&[], Some(home.path()));
    std::env::set_var("LF_HOME", home.path().canonicalize().unwrap());
    let repo = TestRepo::new();
    support::seed_store(home.path());
    let server = Server::start(repo.path(), home.path());
    let change = Write::TaskCreate {
        directory: repo.path().to_path_buf(),
        request_id: "lost-answer".into(),
        title: Some("One Task".into()),
        request: None,
        wave: None,
        parent: None,
        graph: None,
        session: None,
        run: false,
    };
    let mut socket = UnixStream::connect(loopflow::server::socket_path().unwrap()).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(15)))
        .unwrap();
    writeln!(
        socket,
        "{}",
        serde_json::json!({"type":"hello","revision":REVISION,"min_revision":REVISION,
        "client":{"kind":"test","platform":"test","name":"lost","version":"0"}})
    )
    .unwrap();
    let mut reader = BufReader::new(socket.try_clone().unwrap());
    let mut welcome = String::new();
    reader.read_line(&mut welcome).unwrap();
    writeln!(
        socket,
        "{}",
        serde_json::json!({"type":"request","id":"first","idempotency_key":null,"operation":change})
    )
    .unwrap();
    // Wait for the server to finish, then lose the answer before any client
    // handles it. Recovery must use the saved request, not this frame.
    let mut discarded = Vec::new();
    assert_ne!(reader.read_until(b'\n', &mut discarded).unwrap(), 0);
    drop(reader);
    drop(socket);
    let mut connection = loopflow_execution::machine::client::Connection::open().unwrap();
    let first = connection
        .request(Operation::Write(change.clone()))
        .unwrap()
        .result;
    assert_eq!(first["milestone"], "filed");
    drop(connection);
    drop(server);
    let _server = Server::start(repo.path(), home.path());
    let mut connection = loopflow_execution::machine::client::Connection::open().unwrap();
    let second = connection
        .request(Operation::Write(change.clone()))
        .unwrap()
        .result;
    // A repeat returns the same receipt; the reads beside it are taken again.
    let receipt = |mut answer: serde_json::Value| {
        let fields = answer.as_object_mut().unwrap();
        for read in ["session", "row", "parent"] {
            fields.remove(read).unwrap();
        }
        answer
    };
    assert_eq!(receipt(first.clone()), receipt(second));
    std::thread::scope(|scope| {
        let concurrent: Vec<_> = (0..4)
            .map(|_| {
                let change = change.clone();
                scope.spawn(move || {
                    loopflow_execution::machine::client::Connection::open()
                        .unwrap()
                        .request(Operation::Write(change))
                        .unwrap()
                        .result
                })
            })
            .collect();
        for retry in concurrent {
            assert_eq!(receipt(retry.join().unwrap()), receipt(first.clone()));
        }
    });
    let found = connection
        .request(Operation::Read(Read::CreationGet {
            creation_id: "lost-answer".into(),
            work_id: None,
            machine: None,
        }))
        .unwrap()
        .result;
    assert_eq!(found["result"]["task"]["id"], first["task"]["id"]);
    assert_eq!(found["result"]["task"]["title"], first["task"]["title"]);
    assert_eq!(found["result"]["milestone"], first["milestone"]);
    assert_eq!(found["disposition"], "complete");
    assert_eq!(found["explanation"], "Task created");
    let mut changed = change.clone();
    if let Write::TaskCreate { title, .. } = &mut changed {
        *title = Some("Different".into());
    }
    let error = connection
        .request(Operation::Write(changed.clone()))
        .unwrap_err()
        .downcast::<loopflow_execution::engine::Error>()
        .unwrap();
    assert_eq!(error.code, loopflow_execution::engine::ErrorCode::Conflict);
    let conn = rusqlite::Connection::open(home.path().join("loopflow.db")).unwrap();
    assert_eq!(
        conn.query_row(
            "SELECT count(*) FROM tasks WHERE id <> repository_id",
            [],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    // An unrelated Task graph cannot confirm this creation's interrupted launch.
    let input = loopflow_execution::engine::creation::TaskCreation {
        directory: repo.path().canonicalize().unwrap(),
        title: Some("One Task".into()),
        request: None,
        wave: None,
        parent: Default::default(),
        graph: None,
        session: None,
        worktree: None,
        run: true,
        agent: None,
        approve: false,
    };
    use sha2::{Digest, Sha256};
    let fingerprint = hex::encode(Sha256::digest(
        serde_json::to_vec(&serde_json::to_value(&input).unwrap()).unwrap(),
    ));
    conn.execute("UPDATE creation_receipts SET fingerprint=?1,run=1,milestone='filed' WHERE request_id='lost-answer'", [fingerprint]).unwrap();
    let continuation = connection
        .request(Operation::Read(Read::CreationGet {
            creation_id: "lost-answer".into(),
            work_id: None,
            machine: None,
        }))
        .unwrap()
        .result;
    assert_eq!(continuation["disposition"], "continue");
    conn.execute(
        "UPDATE creation_receipts SET milestone='run_requested' WHERE request_id='lost-answer'",
        [],
    )
    .unwrap();
    let interrupted = connection
        .request(Operation::Read(Read::CreationGet {
            creation_id: "lost-answer".into(),
            work_id: None,
            machine: None,
        }))
        .unwrap()
        .result;
    assert_eq!(interrupted["disposition"], "inspect");
    assert_eq!(
        interrupted["explanation"],
        "Task created; start unconfirmed"
    );
    conn.execute(
        "INSERT INTO runs(task_id,graph,step,updated_at) VALUES(?1,?2,'demo',1)",
        rusqlite::params![
            first["task"]["id"].as_str().unwrap(),
            r#"{"name":"unrelated","nodes":[]}"#
        ],
    )
    .unwrap();
    if let Write::TaskCreate { run, .. } = &mut changed {
        *run = true;
    }
    if let Write::TaskCreate { title, .. } = &mut changed {
        *title = Some("One Task".into());
    }
    let unknown = connection
        .request(Operation::Write(changed.clone()))
        .unwrap_err()
        .downcast::<loopflow_execution::engine::Error>()
        .unwrap();
    assert_eq!(
        unknown.code,
        loopflow_execution::engine::ErrorCode::OutcomeUnknown
    );
    assert_eq!(unknown.data.unwrap()["milestone"], "run_requested");
    assert_eq!(
        conn.query_row("SELECT count(*) FROM creation_receipts", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    conn.execute(
        "UPDATE tasks SET planning_deleted_at=1 WHERE id=?1",
        [first["task"]["id"].as_str().unwrap()],
    )
    .unwrap();
    let removed = connection
        .request(Operation::Read(Read::CreationGet {
            creation_id: "lost-answer".into(),
            work_id: None,
            machine: None,
        }))
        .unwrap()
        .result;
    assert_eq!(removed["disposition"], "inspect");
    assert_eq!(removed["explanation"], "The created Task was removed");
    assert_eq!(removed["result"], found["result"]);
    assert!(connection.request(Operation::Write(changed)).is_err());
    assert_eq!(
        conn.query_row(
            "SELECT count(*) FROM tasks WHERE id <> repository_id AND planning_deleted_at IS NULL",
            [],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}

#[test]
fn served_session_new_recovers_its_input_after_a_lost_reply_and_restart() {
    use loopflow::lf::commands::write::Write;
    use loopflow::server::wire::{Operation, REVISION};
    use std::io::Write as _;
    use std::os::unix::net::UnixStream;

    let home = tempfile::tempdir().unwrap();
    let _env = EnvGuard::with_home(&[], Some(home.path()));
    std::env::set_var("LF_HOME", home.path().canonicalize().unwrap());
    let repo = TestRepo::new();
    repo.create_file(".lf/config.yaml", "default_agent: codex\n");
    let server = Server::start(repo.path(), home.path());
    let session: Value = serde_json::from_str(&read(
        repo.path(),
        home.path(),
        &["session", "resume", "--prepare", "--json"],
        None,
    ))
    .unwrap();
    let id = session["id"].as_str().unwrap();
    let conn = rusqlite::Connection::open(home.path().join("loopflow.db")).unwrap();
    let captures = || {
        conn.query_row(
            "SELECT count(*) FROM session_inputs WHERE session_id=?1",
            [id],
            |row| row.get::<_, i64>(0),
        )
        .unwrap()
    };
    let before = captures();
    let change = Write::SessionNew {
        directory: repo.path().into(),
        id: id.into(),
        request_id: "lost-thread".into(),
        task: None,
        agent: None,
    };
    let mut socket = UnixStream::connect(loopflow::server::socket_path().unwrap()).unwrap();
    writeln!(
        socket,
        "{}",
        serde_json::json!({"type":"hello","revision":REVISION,"min_revision":REVISION,
        "client":{"kind":"test","platform":"test","name":"lost","version":"0"}})
    )
    .unwrap();
    let mut reader = BufReader::new(socket.try_clone().unwrap());
    reader.read_line(&mut String::new()).unwrap();
    writeln!(
        socket,
        "{}",
        serde_json::json!({"type":"request","id":"first","idempotency_key":null,"operation":change})
    )
    .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while conn
        .query_row(
            "SELECT count(*) FROM creation_receipts WHERE request_id='lost-thread'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .unwrap()
        == 0
    {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(reader);
    drop(socket);
    let result = loopflow_execution::machine::client::Connection::open()
        .unwrap()
        .request(Operation::Write(change.clone()))
        .unwrap()
        .result;
    assert_eq!(result["id"], id);
    assert_eq!(captures(), before + 1);
    drop(server);
    let _server = Server::start(repo.path(), home.path());
    let again = loopflow_execution::machine::client::Connection::open()
        .unwrap()
        .request(Operation::Write(change))
        .unwrap()
        .result;
    assert_eq!(again, result);
    assert_eq!(captures(), before + 1, "recovery appended another input");
}
