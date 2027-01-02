//! Native client operations through the real server match the CLI.

mod isolated_lf;
mod support;

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::time::Duration;

use isolated_lf::{isolated_lf, isolated_read as read, Server};
use loopflow_execution::git::{git_stdout, turn_snapshots::Boundary};
use loopflow_model::id::LfSessionId;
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
    let migrated = lf().args(["ready"]).stdin(Stdio::null()).output().unwrap();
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
            let records: std::collections::BTreeMap<String, Value> = serde_json::from_str(
                &fs::read_to_string(home.path().join("profile-retention.json")).unwrap(),
            )
            .unwrap();
            let receipt = records.values().next().unwrap();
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
    // A revision-1 listener rejects both readiness and its Status fallback
    // because it reads their first bytes as an absurd frame length.
    let older = std::thread::spawn(move || {
        for _ in 0..2 {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut header = [0; 4];
            socket.read_exact(&mut header).unwrap();
            assert_eq!(&header, b"{\"ty");
        }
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
fn files_watch_recovers_directly_and_through_one_peer_connection() {
    use loopflow::lf::commands::read::Read;
    use loopflow_execution::machine::{client::Connection, socket_path_at};
    use loopflow_execution::store::{machines, opening::open_ephemeral};
    use loopflow_test_support::MachineServer;

    let homes = tempfile::tempdir().unwrap();
    let root = homes.path().canonicalize().unwrap();
    let laptop = root.join("laptop");
    let mini = root.join("mini");
    let lf = env!("CARGO_BIN_EXE_lf");
    let _env = peer_environment(&laptop, &mini, lf);
    support::seed_store(&laptop);
    let local = open_ephemeral(&laptop.join("loopflow.db")).unwrap();
    let repo = TestRepo::new_in(&root);
    let task = register_task_with_pr(&mini, repo.path(), "main", &repo.head_sha());
    let remote = &task.store.sqlite;
    let peer = machines::local_machine(remote).unwrap().id;
    machines::add_machine(&local, &peer, "mini", "Mini").unwrap();
    let workspace_id = remote.workspace_at(repo.path()).unwrap().unwrap().id;
    let _server = MachineServer::start_with_path(lf, &laptop, &std::env::var("PATH").unwrap());
    let _peer_server = MachineServer::start(lf, &mini);
    wait_for_peer(&mini, &peer);

    use std::os::unix::fs::PermissionsExt;
    // SAFETY: `geteuid` takes no pointers or preconditions and always succeeds.
    let euid = unsafe { libc::geteuid() };
    let inotify = cfg!(target_os = "linux") && euid != 0;
    let denied = repo.path().join("denied");
    let git = repo.path().join(".git");
    let saved = root.join("saved-git");
    if inotify {
        // Git can prepare both roots, but recursive inotify installation fails.
        fs::create_dir(&denied).unwrap();
        fs::set_permissions(&denied, fs::Permissions::from_mode(0o000)).unwrap();
    } else {
        // FSEvents and root can watch unreadable directories. Fail preparation.
        fs::rename(&git, &saved).unwrap();
        fs::write(&git, "gitdir: missing\n").unwrap();
    }
    let mut watchers = [(&mini, None), (&laptop, Some(peer))].map(|(home, machine)| {
        let mut client = Connection::open_at(&socket_path_at(home).unwrap()).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let id = client
            .subscribe(Read::WorkspaceFilesWatch {
                workspace_id: workspace_id.clone(),
                machine,
            })
            .unwrap();
        let first = client.reading(&id).unwrap().unwrap();
        assert!(
            first["unavailable"].is_string() && first["body"].is_null(),
            "{first}"
        );
        if inotify {
            assert!(
                first["unavailable"].as_str().unwrap().contains("denied"),
                "{first}"
            );
        }
        (client, id)
    });
    // A relay reconnect would now fail.
    fs::write(mini.join("down"), "").unwrap();
    // Hold through the first retry. Neither stream should queue a duplicate.
    std::thread::sleep(Duration::from_millis(1500));
    if inotify {
        fs::set_permissions(&denied, fs::Permissions::from_mode(0o755)).unwrap();
    } else {
        fs::remove_file(&git).unwrap();
        fs::rename(saved, git).unwrap();
    }
    let mut readings = || {
        watchers.each_mut().map(|(client, id)| {
            let frame = client.reading(id).unwrap().unwrap();
            assert!(frame["unavailable"].is_null(), "{frame}");
            frame["body"].clone()
        })
    };
    let before = readings();
    for body in &before {
        assert!(body["revision"].is_string(), "{body}");
    }
    let away = root.join("away");
    fs::rename(repo.path(), &away).unwrap();
    for body in readings() {
        assert!(body["checkout"].is_null(), "{body}");
    }
    fs::rename(away, repo.path()).unwrap();
    let restored = readings();
    repo.create_file("after.txt", "live");
    let edited = readings();
    for i in 0..2 {
        assert_eq!(restored[i]["checkout"], serde_json::json!(repo.path()));
        assert_ne!(before[i]["revision"], restored[i]["revision"]);
        assert!(edited[i]["revision"].is_string());
        assert_ne!(restored[i]["revision"], edited[i]["revision"]);
    }
}

fn peer_environment(laptop: &Path, mini: &Path, lf: &str) -> EnvGuard {
    use loopflow_execution::machine::ssh::sh_quote;
    let ssh = format!(
        "#!/bin/sh\n[ ! -e {0}/down ] || exit 255\nexport HOME={0} LF_HOME={0}\nexec {1} server connect\n",
        sh_quote(mini.to_str().unwrap()), sh_quote(lf)
    );
    let env = EnvGuard::with_home(&[("ssh", &ssh)], Some(laptop));
    std::env::set_var("LF_HOME", laptop);
    env
}

fn wait_for_peer(mini: &Path, peer: &loopflow_model::durable::MachineId) {
    use loopflow_execution::machine::{client::Connection, socket_path_at};
    // The peer can answer status before its background identity read finishes.
    let socket = socket_path_at(mini).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while !Connection::open_at(&socket).ok().is_some_and(|connection| {
        connection
            .welcome()
            .machine
            .as_ref()
            .and_then(|machine| machine["id"].as_str())
            == Some(peer.as_str())
    }) {
        assert!(
            std::time::Instant::now() < deadline,
            "Mini did not advertise its Machine identity"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn machines_state_keeps_stale_checkouts_set_aside_after_restart() {
    use loopflow_execution::machine::client::Connection;
    use loopflow_execution::store::{machines, opening::open_ephemeral};
    use loopflow_storage::test_fixture::{bind_repository, repository};
    use loopflow_test_support::MachineServer;
    use serde_json::json;

    let homes = tempfile::tempdir().unwrap();
    let root = homes.path().canonicalize().unwrap();
    let laptop = root.join("laptop");
    let mini = root.join("mini");
    let lf = env!("CARGO_BIN_EXE_lf");
    let _env = peer_environment(&laptop, &mini, lf);
    let path = std::env::var("PATH").unwrap();
    support::seed_store(&laptop);
    support::seed_store(&mini);
    let local = open_ephemeral(&laptop.join("loopflow.db")).unwrap();
    let remote = open_ephemeral(&mini.join("loopflow.db")).unwrap();
    let peer = machines::local_machine(&remote).unwrap().id;
    machines::add_machine(&local, &peer, "mini", "Mini").unwrap();
    let stale = repository(&local, laptop.join("missing").to_str().unwrap());
    bind_repository(&remote, mini.join("missing").to_str().unwrap(), &stale);

    let repo = TestRepo::new();
    let cli = |args: &[&str]| -> Value {
        serde_json::from_str(&read(repo.path(), &laptop, args, None)).unwrap()
    };
    let server = MachineServer::start_with_path(lf, &laptop, &path);
    let peer_server = MachineServer::start(lf, &mini);
    wait_for_peer(&mini, &peer);
    let known = json!({"state":"known", "repositories":[stale]});
    let live = cli(&["machine", "state", "--json"]);
    assert_eq!(live["set_aside"], known);
    let reading = &live["machines"][1]["reading"];
    assert_eq!(reading["kind"], "live", "{live}");
    let cached =
        json!({"kind":"cached", "at":reading["value"]["observed_at"], "value":reading["value"]});
    let check = |fleet: &Value| {
        assert_eq!(fleet["machines"][1]["reading"], cached, "{fleet}");
        assert_eq!(fleet["set_aside"], known);
    };
    fs::write(mini.join("down"), "").unwrap();
    drop(peer_server);
    drop(server);
    let offline = std::process::Command::new(lf)
        .env_clear()
        .env("HOME", &laptop)
        .env("LF_HOME", &laptop)
        .env("PATH", &path)
        .current_dir(repo.path())
        .args(["machine", "state", "--json"])
        .output()
        .unwrap();
    assert!(
        offline.status.success(),
        "{}",
        String::from_utf8_lossy(&offline.stderr)
    );
    check(&serde_json::from_slice(&offline.stdout).unwrap());

    let _server = MachineServer::start_with_path(lf, &laptop, &path);
    check(&cli(&["machine", "state", "--json"]));
    check(&cli(&["ready", "--json"]));
    let listing = read(repo.path(), &laptop, &["work", "ls", "--all"], None);
    assert!(
        listing.contains("Set aside (1)")
            && listing.contains(stale.as_str())
            && listing.contains("Mini"),
        "{listing}"
    );
    let mut viewer = Connection::open().unwrap();
    viewer
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let feed = viewer
        .subscribe(loopflow::lf::commands::read::Read::MachinesState { status: None })
        .unwrap();
    check(&viewer.reading(&feed).unwrap().unwrap()["body"]);
}

#[test]
fn machines_state_filters_after_protecting_attended_work() {
    use loopflow::lf::commands::read::Read;
    use loopflow_execution::machine::client::Connection;
    use loopflow_model::{contract::WorkExecutionStatus, id::WorkId, plan::PlanField};
    use serde_json::json;

    let home = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let _env = EnvGuard::with_home(&[], Some(home.path()));
    std::env::set_var("LF_HOME", home.path());
    let repo = TestRepo::new();
    let store = loopflow_execution::store::open_sqlite(&home.path().join("loopflow.db")).unwrap();
    let missing = home.path().join("missing");
    let id = loopflow_storage::test_fixture::repository(&store, missing.to_str().unwrap());
    let repository = WorkId::from(&id);
    let work = WorkId::new();
    store
        .save_work(&work, &[PlanField::Parent(Some(repository.clone()))], None)
        .unwrap();
    store.set_work_attended(&work, true, None).unwrap();
    let cli = |args: &[&str]| -> Value {
        serde_json::from_str(&read(repo.path(), home.path(), args, None)).unwrap()
    };
    let known = json!({"state":"known","repositories":[]});
    let offline = cli(&["machine", "state", "--json"]);
    assert_eq!(
        offline["machines"][0]["reading"]["value"]["works"][0]["work_id"],
        json!(work)
    );
    assert_eq!(offline["set_aside"], known);

    let _server = Server::start(repo.path(), home.path());
    let ready = cli(&["ready", "--json"]);
    assert_eq!(ready["machines"][0]["reading"]["value"]["works"], json!([]));
    assert_eq!(ready["set_aside"], known);
    let mut viewer = Connection::open().unwrap();
    viewer
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let feed = viewer
        .subscribe(Read::MachinesState {
            status: Some(vec![WorkExecutionStatus::Waiting]),
        })
        .unwrap();
    let mut next = || viewer.reading(&feed).unwrap().unwrap()["body"].take();
    assert_eq!(next()["set_aside"], known);
    store.set_work_attended(&work, false, None).unwrap();
    let after = next();
    assert_eq!(after["machines"][0]["reading"]["value"]["works"], json!([]));
    assert_eq!(
        after["set_aside"],
        json!({"state":"known","repositories":[repository]})
    );
    assert_eq!(
        cli(&["machine", "state", "--json"])["set_aside"],
        after["set_aside"]
    );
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
    assert_eq!(expired.code, ErrorCode::Invalid);
    assert_eq!(expired.data.unwrap()["reason"], "cursor_expired");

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
    assert_eq!(error.data.unwrap()["reason"], "cursor_expired");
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
    assert_eq!(
        read_session(&mut client, "before any agent").get("agent"),
        Some(&serde_json::Value::Null)
    );

    let queued = client
        .request(ServerOperation::SessionRestart {
            session_id: id.into(),
            work_id: None,
            machine: None,
            agent: Some("claude:sonnet".into()),
            fresh_thread: false,
            confirm_restart: false,
            creation_id: "queue-sonnet".into(),
        })
        .unwrap();
    assert_eq!(queued.result["outcome"], "updated_for_next_start");
    let stopped = read_session(&mut client, "queued for next open");
    assert_eq!(
        stopped["agent"],
        json!({
            "harness": "claude",
            "model": "sonnet",
            "harness_label": "Claude",
            "label": "Claude · sonnet"
        })
    );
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
    assert_eq!(
        running["agent"],
        json!({
            "harness": "pi",
            "model": "openai/old",
            "harness_label": "Pi",
            "label": "Pi · openai/old"
        })
    );
    assert_eq!(running["model_switch"], "restart_required");

    let socket = server
        .socket
        .with_file_name(format!("model-{}.sock", attachment.agent_process_id));
    let listener = UnixListener::bind(&socket).unwrap();
    let live = read_session(&mut client, "model socket appeared");
    assert_eq!(live["model_switch"], "live_model_switch");
    assert_eq!(live["agent"], running["agent"]);
    drop(listener);
    fs::remove_file(socket).unwrap();
    assert_eq!(
        read_session(&mut client, "model socket removed")["model_switch"],
        json!("restart_required")
    );
}

#[test]
fn keyed_steer_survives_reconnect_end_and_answer_expiry() {
    use loopflow::lf::commands::{read::Read, write::Write};
    use loopflow::server::wire::MeasuredOperation;
    use loopflow_execution::engine::{Error, ErrorCode};
    use loopflow_execution::machine::client::Connection;
    use loopflow_model::contract::SteerTarget;
    use loopflow_storage::steer::SteerDeliveryMode;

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
    let ledger = rusqlite::Connection::open(&database).unwrap();
    ledger
        .execute(
            "UPDATE agent_sessions SET interactive=0, skill='implement' WHERE id=?1",
            [session],
        )
        .unwrap();
    let change = Write::SteerSend {
        sender_session_id: None,
        target: SteerTarget::Session {
            session_id: session.into(),
        },
        body: "Keep it readable".into(),
        delivery: SteerDeliveryMode::Immediate,
        work_id: None,
        machine: None,
    };
    let send = || {
        Connection::open()
            .unwrap()
            .request_with_key(&change, "one")
            .unwrap()
    };
    let server = Server::start(repo.path(), home.path());
    let (first, again) = std::thread::scope(|scope| {
        let first = scope.spawn(send);
        let again = send();
        (first.join().unwrap(), again)
    });
    assert_eq!(again.result, first.result);
    assert_eq!(again.revisions, first.revisions);
    assert!(first.revisions.is_some());
    let id = serde_json::from_value(first.result["steer_id"].clone()).unwrap();
    store.deliver_session_steers(session, &[id]).unwrap();
    let private: String = ledger
        .query_row(
            "SELECT request_id FROM creation_receipts WHERE kind='steer.send'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(loopflow_execution::engine::creation::lookup(&private)
        .unwrap()
        .is_none());
    assert_eq!(
        Connection::open()
            .unwrap()
            .query(Read::CreationGet {
                creation_id: private,
                work_id: None,
                machine: None,
            })
            .unwrap()
            .result,
        Value::Null
    );

    let measured = MeasuredOperation::Write {
        change: change.clone(),
    };
    let replay_measured = || {
        let reply = Connection::open()
            .unwrap()
            .request_with_key(&measured, "one")
            .unwrap();
        assert_eq!(reply.result["result"], first.result);
        assert!(reply.result["work"].is_object());
        assert_eq!(reply.revisions, first.revisions);
    };
    let replay_plain = || {
        let reply = send();
        assert_eq!(reply.result, first.result);
        assert_eq!(reply.revisions, first.revisions);
    };
    let invalid = |operation: Value| {
        let err = Connection::open()
            .unwrap()
            .request_with_key(operation, "one")
            .unwrap_err();
        let error = err.downcast::<Error>().unwrap();
        assert_eq!(error.code, ErrorCode::Invalid);
        assert_eq!(error.data.unwrap()["reason"], "idempotency_conflict");
    };
    replay_measured();
    replay_plain();
    drop(server);
    drop(store);
    ledger
        .execute_batch(
            "UPDATE agent_sessions SET agent_ended_at=42;
        UPDATE store_revisions SET revision=revision+1 WHERE domain='planning';
        UPDATE command_answers SET answered_at=answered_at-86400;",
        )
        .unwrap();
    let store = loopflow_execution::store::open_sqlite(&database).unwrap();
    let _server = Server::start(repo.path(), home.path());
    // Another write sweeps the stale answer, even when that write is refused.
    assert!(Connection::open()
        .unwrap()
        .request_with_key(&change, "fresh")
        .is_err());
    assert_eq!(
        ledger
            .query_row(
                "SELECT COUNT(*) FROM command_answers WHERE request_id='one'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
    for (field, value) in [
        ("body", serde_json::json!("Keep it readable ")),
        ("delivery", serde_json::json!("after_turn")),
        ("sender_session_id", serde_json::json!(session)),
        (
            "work_id",
            serde_json::json!(loopflow_model::id::WorkId::new()),
        ),
        (
            "machine",
            serde_json::json!(store.saved_local_machine().unwrap().id),
        ),
        (
            "target",
            serde_json::json!({"kind":"session","session_id":"session_00000000000040008000000000000001"}),
        ),
    ] {
        let mut other = serde_json::json!(change);
        other[field] = value;
        invalid(other);
        assert!(store.command_answer("one").unwrap().is_none());
    }
    replay_measured();
    replay_plain();
    assert_ne!(
        first.revisions,
        Some(loopflow_model::revisions::Revisions::planning(
            store.planning_revision().unwrap()
        ))
    );
    assert_eq!(store.session_steers(session, 0, 10).unwrap().items.len(), 1);
    assert!(!store.has_undelivered_steers(session).unwrap());
}

#[test]
fn keyed_work_steers_recover_the_original_owner_and_direction_after_retraction() {
    use loopflow::lf::commands::write::Write;
    use loopflow_execution::machine::client::Connection;
    use loopflow_model::contract::SteerTarget;
    use loopflow_model::id::WorkId;

    let home = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let _env = EnvGuard::with_home(&[], Some(home.path()));
    std::env::set_var("LF_HOME", home.path());
    let repo = TestRepo::new();
    let registered =
        support::register_task_without_pr(home.path(), repo.path(), "main", &repo.head_sha());
    let store = &registered.store.sqlite;
    let task = &registered.task;
    let ledger = rusqlite::Connection::open(&registered.database).unwrap();
    ledger
        .execute("DELETE FROM task_primary_sessions", [])
        .unwrap();
    let events = || store.task_events_after(&task.id, 0).unwrap().len();
    let before = events();
    let comments = || store.task_comment_thread(&task.id).unwrap().thread.comments;
    let existing = comments().len();
    let _server = Server::start(repo.path(), home.path());
    // The private socket accepts peer frames from Machine clients. Neither
    // an unrelated repository nor a different origin can reuse a local key.
    let check_peer = |change: &Write, key: &str| {
        use loopflow::server::wire::REVISION;
        use loopflow_execution::machine::wire::{Secrets, Selection, Sender, MACHINE_CLIENT};
        use std::io::Write as _;
        use std::os::unix::net::UnixStream;
        let mut socket = UnixStream::connect(loopflow::server::socket_path().unwrap()).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut reader = BufReader::new(socket.try_clone().unwrap());
        let mut exchange = |frame: Value| -> Value {
            writeln!(socket, "{frame}").unwrap();
            let mut answer = String::new();
            reader.read_line(&mut answer).unwrap();
            serde_json::from_str(&answer).unwrap()
        };
        let welcome = exchange(
            serde_json::json!({"type":"hello","revision":REVISION,"min_revision":REVISION,
            "client":{"kind":MACHINE_CLIENT,"platform":"test","name":"peer","version":"0"}}),
        );
        assert_eq!(welcome["type"], "welcome");
        for (repository, expected) in [
            (loopflow_model::durable::RepositoryId::new(), "not_found"),
            (task.repository_id.clone(), "invalid"),
        ] {
            let sender = Sender {
                repository,
                selection: Selection::origin_only().unwrap(),
                secrets: Secrets::default(),
            };
            let refused = exchange(
                serde_json::json!({"type":"peer_request","id":"peer","operation":change,
                "sender":sender,"idempotency_key":key}),
            );
            assert_eq!(refused["code"], expected, "{refused}");
        }
    };
    for key in [
        task.id.as_str(),
        task.wave_id.as_ref().unwrap().as_str(),
        task.repository_id.as_str(),
    ] {
        let change = Write::SteerSend {
            sender_session_id: Some("writer".into()),
            target: SteerTarget::Work {
                work_id: WorkId::parse(key).unwrap(),
            },
            body: "After this turn".into(),
            delivery: loopflow_storage::steer::SteerDeliveryMode::AfterTurn,
            work_id: None,
            machine: None,
        };
        if key == task.id.as_str() {
            for blank in ["", "  "] {
                let mut invalid = serde_json::json!(change);
                invalid["sender_session_id"] = blank.into();
                let err = Connection::open()
                    .unwrap()
                    .request(invalid)
                    .unwrap_err()
                    .downcast::<loopflow_execution::engine::Error>()
                    .unwrap();
                assert_eq!(err.code, loopflow_execution::engine::ErrorCode::Invalid);
            }
        }
        let send = || {
            Connection::open()
                .unwrap()
                .request_with_key(&change, key)
                .unwrap()
        };
        let first = send();
        if key == task.id.as_str() {
            check_peer(&change, key);
        }
        let sender: Option<String> = ledger
            .query_row(
                "SELECT sender_session_id FROM steers WHERE id=?1",
                [first.result["steer_id"].as_str().unwrap()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            sender.as_deref(),
            (key == task.id.as_str()).then_some("writer")
        );
        let id = serde_json::from_value(first.result["steer_id"].clone()).unwrap();
        assert!(matches!(
            store.retract_steer(&id).unwrap(),
            Some(loopflow_storage::steer::SteerRetraction::Retracted { .. })
        ));
        ledger
            .execute("DELETE FROM command_answers WHERE request_id=?1", [key])
            .unwrap();
        if key == task.id.as_str() {
            check_peer(&change, key);
        }
        let again = send();
        assert_eq!(again.result, first.result);
        assert_eq!(again.revisions, first.revisions);
    }
    assert_eq!(events(), before + 1);
    let comments = comments();
    assert_eq!(comments.len(), existing + 1);
    assert_eq!(
        comments
            .iter()
            .filter(|comment| comment.body.starts_with("After this turn"))
            .count(),
        1
    );
    assert_eq!(
        ledger
            .query_row(
                "SELECT COUNT(*) FROM steers WHERE delivery_mode='after_turn'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
        3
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
                           "agent": null, "model_switch": null})
    );
    assert!(running["conversation"].is_null());
    let write = |message: &str| Write::SteerSend {
        sender_session_id: None,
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
        error.to_string(),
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

// Publish the staged tree under a retained ref without advancing HEAD or
// depending on the live recorder's best-effort capture deadline.
fn publish_turn_snapshot(cwd: &Path, session: &LfSessionId, boundary: Boundary) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    let git = |args: &[&str]| git_stdout(cwd, args).unwrap().trim().to_owned();
    let head = git(&["rev-parse", "HEAD"]);
    git(&["add", "."]);
    let tree = git(&["write-tree"]);
    let message = serde_json::json!({
        "version": 1,
        "session_id": session,
        "boundary": boundary,
        "recorded_at": now.as_secs(),
        "head_oid": head,
    });
    let oid = git(&[
        "commit-tree",
        &tree,
        "-p",
        &head,
        "-m",
        &message.to_string(),
    ]);
    let reference = format!("refs/lf/turns/{session}/{:020}", now.as_nanos());
    git(&["update-ref", &reference, &oid, ""]);
}

#[test]
fn turn_pair_matches_chat_for_a_bound_session_in_an_unbound_checkout() {
    use loopflow::lf::commands::read::Read;
    use loopflow_execution::machine::client::Connection;
    use loopflow_execution::ops::workspace::files::WorkspaceChangesSnapshot;
    use loopflow_model::contract::{SessionTurnDiff, SessionTurnFile};

    let home = tempfile::tempdir().unwrap();
    let _env = EnvGuard::with_home(&[], Some(home.path()));
    std::env::set_var("LF_HOME", home.path().canonicalize().unwrap());
    let repo = TestRepo::new();
    let cwd = repo.path().canonicalize().unwrap();
    let registered = support::register_task_without_pr(home.path(), &cwd, "main", &repo.head_sha());
    let store = loopflow_execution::store::open_sqlite(&home.path().join("loopflow.db")).unwrap();
    let session = store.test_session(
        "session_checkout_diffs",
        &loopflow_storage::session_record::new_artifact_key(),
    );
    store.relocate_session(session.id.as_str(), &cwd).unwrap();
    let db = rusqlite::Connection::open(&registered.database).unwrap();
    db.execute(
        "UPDATE workspaces SET work_id=NULL WHERE work_id=?1",
        [registered.task.id.as_str()],
    )
    .unwrap();
    db.execute(
        "UPDATE agent_sessions SET task_id=?1 WHERE id=?2",
        [registered.task.id.as_str(), session.id.as_str()],
    )
    .unwrap();
    let workspace = store.workspace_at(&cwd).unwrap().unwrap();
    assert!(workspace.work_id.is_none());
    drop(db);
    let base = repo.head_sha();
    repo.create_file("source.txt", "before\n");
    repo.create_file(".lf/note", "old note\n");
    publish_turn_snapshot(&cwd, &session.id, Boundary::Start);
    loopflow_execution::git::scratch::ensure(&cwd).unwrap();
    repo.create_file(".lf/scratch/plan.md", "local notes");
    repo.create_file(".lf/note", "new note\n");
    repo.stage_all();
    repo.commit("Update the tracked Loopflow note");
    repo.create_file("source.txt", "after\n");
    repo.create_file(".lf/new.md", "new skill\n");
    repo.create_file("new.txt", "new\n");
    publish_turn_snapshot(&cwd, &session.id, Boundary::End);
    // The fixture stages the tree. Leave the new file untracked for the live read.
    git_stdout(&cwd, &["reset", "-q", "--", ".lf/new.md"]).unwrap();
    repo.create_file("later.txt", "outside the interval\n");
    drop(store);

    let _server = Server::start(&cwd, home.path());
    let mut client = Connection::open().unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut query = |read: Read| client.query(read).unwrap().result;
    let [diff]: [SessionTurnDiff; 1] = serde_json::from_value(query(Read::SessionTurnDiffs {
        session_id: session.id.clone(),
        work_id: Some(registered.task.id.clone()),
        machine: None,
    }))
    .unwrap();
    assert_eq!((diff.files, diff.added, diff.removed), (4, 4, 2));
    let before = diff.before_oid.unwrap();
    let after = diff.after_oid.unwrap();
    let files: Vec<SessionTurnFile> = serde_json::from_value(query(Read::SessionTurnChanges {
        session_id: session.id.clone(),
        work_id: Some(registered.task.id.clone()),
        machine: None,
        before_oid: before.clone(),
        after_oid: after.clone(),
    }))
    .unwrap();
    let card = query(Read::SessionTurnPatch {
        path: None,
        session_id: session.id,
        work_id: Some(registered.task.id),
        machine: None,
        before_oid: before.clone(),
        after_oid: after.clone(),
    });
    for field in ["base_commit", "head_commit", "path"] {
        assert!(card.get(field).is_none());
    }
    assert_eq!(card["binary"], false);
    assert_eq!(card["truncated"], false);
    let body = card["patch"].as_str().unwrap();
    assert!(body.contains("-before\n+after\n"));
    assert!(!body.contains("later.txt"));
    let card_paths: Vec<_> = body
        .lines()
        .filter_map(|line| line.strip_prefix("+++ b/"))
        .collect();
    assert_eq!(
        card_paths,
        [".lf/new.md", ".lf/note", "new.txt", "source.txt"]
    );
    let paths: Vec<_> = files.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(paths, card_paths);

    let mut changes = |base, head| -> WorkspaceChangesSnapshot {
        serde_json::from_value(query(Read::WorkspaceChanges {
            workspace_id: workspace.id.clone(),
            machine: None,
            base,
            head,
        }))
        .unwrap()
    };
    let all = changes("parent".into(), None);
    assert_eq!(all.base_commit, base);
    assert!(all
        .files
        .iter()
        .any(|file| file.path == ".lf/note" && file.committed));
    assert!(all
        .files
        .iter()
        .any(|file| file.path == "later.txt" && file.untracked));

    assert!(all
        .files
        .iter()
        .any(|file| file.path == ".lf/new.md" && file.untracked));
    assert!(!all
        .files
        .iter()
        .any(|file| file.path.starts_with(".lf/scratch/")));

    let fixed = changes(before.clone(), Some(after.clone()));
    assert_eq!(
        fixed
            .files
            .iter()
            .map(|file| file.path.as_str())
            .collect::<Vec<_>>(),
        card_paths
    );
    let note = query(Read::WorkspaceDiff {
        workspace_id: workspace.id,
        machine: None,
        base: before,
        head: Some(after),
        path: Some(".lf/note".into()),
        draft: None,
    });
    assert!(note["patch"]
        .as_str()
        .unwrap()
        .contains("-old note\n+new note\n"));
}

#[test]
fn turn_patch_and_fork_survive_removing_the_last_workspace() {
    use loopflow::lf::commands::{read::Read, write::Write};
    use loopflow_execution::engine::{Error, ErrorCode};
    use loopflow_execution::machine::client::Connection;
    use loopflow_execution::ops::{
        turn_fork::TurnFork,
        workspace::files::{WorkspaceFileSnapshot, WorkspaceFileState},
    };
    use loopflow_model::contract::{
        SessionTurnDiff, SessionTurnFile, SessionTurnPatch,
        TurnSide::{After, Before},
    };
    use serde_json::json;

    let home = tempfile::tempdir().unwrap();
    let _env = EnvGuard::with_home(&[], Some(home.path()));
    std::env::set_var("LF_HOME", home.path().canonicalize().unwrap());
    let root = tempfile::tempdir().unwrap();
    let repo = TestRepo::new_in(root.path());
    repo.create_file("untouched.txt", "unchanged\n");
    repo.create_file("source.txt", "before\n");
    repo.create_file(".lf/note", "old\n");
    repo.stage_all();
    repo.commit("Track source and a Loopflow note");
    let base = repo.head_sha();
    let cwd = repo.create_named_worktree("turn").canonicalize().unwrap();
    let registered = support::register_task_without_pr(home.path(), &cwd, "turn", &base);
    let task = registered.task;
    let store = loopflow_execution::store::open_sqlite(&registered.database).unwrap();
    let session = store
        .test_session(
            "session_turn_patch",
            &loopflow_storage::session_record::new_artifact_key(),
        )
        .id;
    let db = rusqlite::Connection::open(&registered.database).unwrap();
    db.execute(
        "UPDATE agent_sessions SET task_id=?1, cwd=?2, repo=?3 WHERE id=?4",
        rusqlite::params![
            task.id.as_str(),
            cwd.to_str(),
            repo.path().to_str(),
            session.as_str()
        ],
    )
    .unwrap();

    publish_turn_snapshot(&cwd, &session, Boundary::Start);
    let scratch = loopflow_execution::git::scratch::ensure(&cwd).unwrap();
    fs::write(scratch.join("local.md"), "local notes").unwrap();
    fs::write(cwd.join(".lf/note"), "new note\n").unwrap();
    git_stdout(&cwd, &["commit", "-qm", "Update note", "--", ".lf/note"]).unwrap();
    let head = git_stdout(&cwd, &["rev-parse", "HEAD"]).unwrap();
    fs::write(cwd.join("source.txt"), "after\n").unwrap();
    fs::write(cwd.join("new.txt"), "new\n").unwrap();
    publish_turn_snapshot(&cwd, &session, Boundary::End);

    publish_turn_snapshot(&cwd, &session, Boundary::Start);
    fs::rename(cwd.join("new.txt"), cwd.join("[id].txt")).unwrap();
    fs::write(cwd.join("i.txt"), "unrelated\n").unwrap();
    fs::write(cwd.join("binary.dat"), [0, 1, 2]).unwrap();
    publish_turn_snapshot(&cwd, &session, Boundary::End);
    git_stdout(
        repo.path(),
        &["worktree", "remove", "--force", cwd.to_str().unwrap()],
    )
    .unwrap();
    db.execute(
        "UPDATE workspaces SET ended_at=unixepoch() WHERE work_id=?1",
        [task.id.as_str()],
    )
    .unwrap();
    assert!(store.live_workspaces().unwrap().is_empty());

    let _server = Server::start(root.path(), home.path());
    let mut client = Connection::open().unwrap();
    let [diff, rename]: [SessionTurnDiff; 2] = serde_json::from_value(
        client
            .query(Read::SessionTurnDiffs {
                session_id: session.clone(),
                work_id: Some(task.id.clone()),
                machine: None,
            })
            .unwrap()
            .result,
    )
    .unwrap();
    assert_eq!((diff.files, diff.added, diff.removed), (3, 3, 2));
    let before = diff.before_oid.as_deref().unwrap();
    let after = diff.after_oid.as_deref().unwrap();
    let changes = |before: &str, after: &str| Read::SessionTurnChanges {
        session_id: session.clone(),
        work_id: Some(task.id.clone()),
        machine: None,
        before_oid: before.to_owned(),
        after_oid: after.to_owned(),
    };
    let files: Vec<SessionTurnFile> =
        serde_json::from_value(client.query(changes(before, after)).unwrap().result).unwrap();
    let paths: Vec<_> = files.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(paths, [".lf/note", "new.txt", "source.txt"]);
    assert_eq!(files.len() as u64, diff.files);
    let lines = files.iter().map(|file| file.lines.unwrap());
    assert_eq!(
        lines.clone().map(|line| line.added).sum::<u64>(),
        diff.added
    );
    assert_eq!(lines.map(|line| line.removed).sum::<u64>(), diff.removed);

    let from = rename.before_oid.as_deref().unwrap();
    let to = rename.after_oid.as_deref().unwrap();
    let renamed: Vec<SessionTurnFile> =
        serde_json::from_value(client.query(changes(from, to)).unwrap().result).unwrap();
    let file = |path: &str| renamed.iter().find(|file| file.path == path).unwrap();
    assert_eq!(file("[id].txt").old_path.as_deref(), Some("new.txt"));
    assert_eq!(file("binary.dat").lines, None);

    let request =
        |session_id, before: &str, after: &str, path: Option<&str>| Read::SessionTurnPatch {
            path: path.map(str::to_owned),
            session_id,
            work_id: Some(task.id.clone()),
            machine: None,
            before_oid: before.to_owned(),
            after_oid: after.to_owned(),
        };
    let mut patch = |before, after, path| {
        serde_json::from_value::<SessionTurnPatch>(
            client
                .query(request(session.clone(), before, after, path))
                .unwrap()
                .result,
        )
        .unwrap()
    };
    let whole = patch(before, after, None);
    assert!(whole.patch.contains("-before\n+after\n"));
    assert!(whole.patch.contains("+++ b/new.txt\n"));
    assert!(whole.patch.contains("-old\n+new note\n"));
    assert!(!whole.patch.contains(".lf/scratch/"));
    assert!(patch(before, after, Some(".lf/note"))
        .patch
        .contains("-old\n+new note\n"));

    let source = patch(before, after, Some("source.txt"));
    assert!(source.patch.contains("-before\n+after\n"));
    assert!(!source.patch.contains("new.txt"));
    for path in [".lf/scratch/local.md", "untouched.txt", "../x", "/abs", ""] {
        let empty = patch(before, after, Some(path));
        assert!(empty.patch.is_empty() && !empty.binary && !empty.truncated);
    }
    let renamed = patch(from, to, Some("[id].txt"));
    assert!(renamed
        .patch
        .contains("rename from new.txt\nrename to [id].txt"));
    assert!(!renamed.patch.contains("i.txt"));
    assert!(patch(from, to, Some("binary.dat")).binary);

    let turn_file = |session_id, before: &str, after: &str, side, path: &str, max_bytes| {
        Read::SessionTurnFile {
            session_id,
            work_id: Some(task.id.clone()),
            machine: None,
            before_oid: before.to_owned(),
            after_oid: after.to_owned(),
            side,
            path: path.to_owned(),
            max_bytes,
        }
    };
    let mut read = |before, after, side, path, cap| -> WorkspaceFileSnapshot {
        let result = client
            .query(turn_file(session.clone(), before, after, side, path, cap))
            .unwrap();
        serde_json::from_value(result.result).unwrap()
    };
    for (start, end, side, path, expected) in [
        (before, after, Before, "source.txt", "before\n"),
        (before, after, After, "source.txt", "after\n"),
        (before, after, After, "untouched.txt", "unchanged\n"),
        (from, to, Before, "new.txt", "new\n"),
        (from, to, After, "[id].txt", "new\n"),
    ] {
        let file = read(start, end, side, path, None);
        assert_eq!(file.content.as_deref(), Some(expected), "{side:?} {path}");
        assert!(file.read_only_reason.is_some() && file.revision.is_some());
    }
    for path in ["new.txt", ":source.txt"] {
        assert_eq!(
            read(before, after, Before, path, None).state,
            WorkspaceFileState::Missing
        );
    }
    assert_eq!(
        read(from, to, After, "binary.dat", None).state,
        WorkspaceFileState::Binary
    );
    let capped = read(before, after, After, "source.txt", Some(0));
    assert_eq!(capped.state, WorkspaceFileState::Truncated);
    assert_eq!(capped.size_bytes, 6);
    assert!(capped.content.is_none());
    for path in ["../x", "/abs", "", ".lf"] {
        assert!(client
            .query(turn_file(session.clone(), before, after, After, path, None))
            .is_err());
    }
    for read in [
        request("missing".into(), before, after, None),
        turn_file("missing".into(), before, after, After, "source.txt", None),
    ] {
        let missing = client.query(read).unwrap_err().downcast::<Error>().unwrap();
        assert_eq!(missing.code, ErrorCode::NotFound);
        assert_eq!(missing.data, Some(json!({"id": "missing"})));
    }
    let unretained = |client: &mut Connection, before: &str, after: &str| {
        for read in [
            request(session.clone(), before, after, None),
            changes(before, after),
            turn_file(session.clone(), before, after, After, "source.txt", None),
        ] {
            let error = client.query(read).unwrap_err().downcast::<Error>().unwrap();
            assert_eq!(error.code, ErrorCode::NotFound);
            assert_eq!(
                error.data,
                Some(json!({
                    "session_id": session, "before_oid": before, "after_oid": after,
                }))
            );
        }
    };
    unretained(&mut client, after, before);
    unretained(&mut client, &base, after);
    unretained(&mut client, before, head.trim());
    unretained(&mut client, "unknown", "--stat");

    let fork: TurnFork = serde_json::from_value(
        client
            .request(Write::SessionTurnFork {
                session_id: session.clone(),
                work_id: Some(task.id.clone()),
                machine: None,
                after_oid: after.to_owned(),
            })
            .unwrap()
            .result,
    )
    .unwrap();
    let child = store.task(&fork.work).unwrap().unwrap();
    assert_eq!(child.parent_task_id.as_ref(), Some(&task.id));
    assert_eq!(child.repository_id, task.repository_id);
    let checkout = child.worktree().unwrap();
    assert!(!checkout.join(".lf/scratch/local.md").exists());
    assert_eq!(
        fs::read_to_string(checkout.join(".lf/note")).unwrap(),
        "new note\n"
    );
    assert_eq!(git_stdout(checkout, &["rev-parse", "HEAD"]).unwrap(), head);
    assert_eq!(
        fs::read_to_string(checkout.join("source.txt")).unwrap(),
        "after\n"
    );
    assert_eq!(
        fs::read_to_string(checkout.join("new.txt")).unwrap(),
        "new\n"
    );
    assert_eq!(
        git_stdout(
            checkout,
            &["status", "--porcelain", "--", "source.txt", "new.txt"]
        )
        .unwrap(),
        " M source.txt\n?? new.txt\n"
    );

    drop(repo);
    unretained(&mut client, before, after);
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
                     CREATE UNIQUE INDEX session_message_session_seq_idx ON session_message(session_id, seq);
                     CREATE TABLE session_v2(id TEXT PRIMARY KEY);
                     INSERT INTO session_v2 VALUES('thread');",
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
    use loopflow::lf::commands::{read::Read, write::Write};
    use loopflow::server::wire::ServerOperation;
    use loopflow_execution::engine::{Error, ErrorCode};
    use loopflow_execution::machine::client::Connection;
    use loopflow_model::contract::{ContinuitySeat, DraftText, SteerTarget, TranscriptItemKey};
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
            "UPDATE agent_sessions SET interactive=0, skill='implement' WHERE id=?1",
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
    let empty = json!({"session_id": session, "machine_id": store.saved_local_machine().unwrap().id, "draft": null, "handoff": null, "claimed_draft_id": null});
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
        draft_id: (!text.is_empty()).then(|| "draft".into()),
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
    let handoff =
        |session: LfSessionId, text: Option<&str>| ServerOperation::SessionReadingHandoff {
            session_id: session,
            work_id: None,
            seat: mac_seat.clone(),
            last_read_key: anchor.clone(),
            draft_id: text.map(|_| "draft".into()),
            draft: text.map(|text| DraftText(text.into())),
            expected_draft_revision: None,
            machine: None,
        };
    let stamped = mac.request(handoff(session.clone(), None)).unwrap().result;
    assert_eq!(reading(&mut phone, &stream), stamped);
    assert_eq!(reading(&mut mac, &mac_stream), stamped);
    assert_eq!(stamped["handoff"]["last_read_key"], json!(anchor));
    assert_eq!(stamped["draft"], saved["draft"]);

    let claimed = phone.request(claim(&phone_seat)).unwrap().result;
    assert_eq!(claimed["text"], text);
    assert_eq!(claimed["continuity"]["draft"]["id"], "draft");
    assert_eq!(claimed["continuity"]["handoff"], stamped["handoff"]);
    assert_eq!(
        claimed["continuity"]["claimed_draft_id"],
        saved["draft"]["id"]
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
    assert_eq!(cleared["claimed_draft_id"], saved["draft"]["id"]);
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
    assert_eq!(
        error(mac.request(handoff(unknown, None))),
        ErrorCode::NotFound
    );
    assert_eq!(store.revisions().unwrap(), revisions);
    assert!(store
        .command_answer("not-a-durable-write")
        .unwrap()
        .is_none());

    drop(phone);
    drop(mac);
    drop(server);
    let restarted = Server::start(repo.path(), home.path());
    let mut mac = connect();
    assert_eq!(mac.query(&query).unwrap().result, empty);
    assert_eq!(
        mac.request(set(&mac_seat, text)).unwrap().result["draft"]["holder"],
        json!(mac_seat)
    );

    let mut phone = connect();
    let claimed = phone.request(claim(&phone_seat)).unwrap().result;
    let stream = mac.subscribe(&query).unwrap();
    assert_eq!(reading(&mut mac, &stream), claimed["continuity"]);
    let send = Write::SteerSend {
        sender_session_id: None,
        target: SteerTarget::Session {
            session_id: session.clone(),
        },
        body: text.into(),
        delivery: loopflow_storage::steer::SteerDeliveryMode::Immediate,
        work_id: None,
        machine: None,
    };
    let key = claimed["continuity"]["draft"]["id"].as_str().unwrap();
    let receipt = phone.request_with_key(&send, key).unwrap().result;
    let cleared = reading(&mut mac, &stream);
    assert_eq!(cleared, empty);
    let assert_sent = |mac: &mut Connection| {
        let late = handoff(session.clone(), Some("late edit"));
        for operation in [set(&mac_seat, text), late] {
            let error = mac
                .request(operation)
                .unwrap_err()
                .downcast::<Error>()
                .unwrap();
            assert_eq!(error.code, ErrorCode::Conflict);
            assert_eq!(error.data.unwrap()["reason"], "draft_sent");
            assert_eq!(mac.query(&query).unwrap().result, empty);
        }
    };
    assert_sent(&mut mac);

    drop(phone);
    drop(mac);
    drop(restarted);
    let _after_send = Server::start(repo.path(), home.path());
    let mut mac = connect();
    assert_sent(&mut mac);
    assert_eq!(mac.request_with_key(&send, key).unwrap().result, receipt);
    assert_eq!(
        store
            .session_steers(session.as_str(), 0, 10)
            .unwrap()
            .items
            .len(),
        1
    );
}

#[test]
fn work_list_subscription_follows_private_and_synced_machine_tasks() {
    use loopflow::lf::commands::read::Read;
    use loopflow_execution::machine::client::Connection;
    use loopflow_model::{contract::WorkList, durable::MachineId, id::WorkId};

    let home = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let _env = EnvGuard::with_home(&[], Some(home.path()));
    std::env::set_var("LF_HOME", home.path());
    let repo = TestRepo::new();
    let mini = MachineId::new();
    fs::write(
        home.path().join("config.yaml"),
        format!("machines: {{mini: {{id: {mini}}}}}\n"),
    )
    .unwrap();
    let _server = Server::start(repo.path(), home.path());
    let cli = |args: &[&str]| read(repo.path(), home.path(), args, None);
    let created: Value =
        serde_json::from_str(&cli(&["work", "create", "Check routes", "--json"])).unwrap();
    let task = WorkId::parse(created["task"]["id"].as_str().unwrap()).unwrap();
    let mut connection = Connection::open().unwrap();
    let id = connection
        .subscribe(Read::WorkList {
            root: None,
            depth: None,
            include_ended: false,
        })
        .unwrap();
    connection
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut next = || -> WorkList {
        let frame = connection.reading(&id).unwrap().unwrap();
        serde_json::from_value(frame["body"].clone()).unwrap()
    };
    let before = next();
    let row = before.works.iter().find(|work| work.id == task).unwrap();
    assert!(row.owner.is_none());
    assert_eq!(
        before.routes[&task],
        before.routes[&WorkId::personal_root()]
    );
    assert_ne!(before.routes[&task], mini);

    // The checkout's private file changes the route without touching planning.
    cli(&["config", "set", "--local", "machine.tasks", "mini"]);
    let private = next();
    assert_eq!(private.routes[&task], mini);
    assert_eq!(private.works, before.works);
    assert_eq!(private.revisions, before.revisions);
    cli(&["config", "unset", "--local", "machine.tasks"]);
    assert_eq!(next(), before);

    // The same preference on repository Work is synced.
    cli(&["config", "set", "machine.tasks", "mini"]);
    let synced = next();
    assert_eq!(synced.routes, private.routes);
    assert!(synced.revisions.0["planning"] > before.revisions.0["planning"]);
}

#[test]
fn config_scope_reads_the_selected_work_settings() {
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
    loopflow_execution::work::wave::bootstrap::ensure_wave(
        &store,
        directory.to_str().unwrap(),
        "release",
    )
    .unwrap();
    drop(store);
    let work_id =
        loopflow_execution::engine::config::select_checkout_work(&directory, "release").unwrap();

    let scope = Read::ConfigScope {
        target: ScopeTarget::General,
        directory: Some(directory.clone()),
        work_id: Some(work_id.clone()),
    };
    assert!(scope.argv().is_none());
    let served = scope.read().unwrap();
    assert_eq!(served["settings"]["agent"]["value"], "codex");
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
    let work_id = loopflow_model::id::WorkId::from(&wave);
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
fn config_routes_match_the_matrix_after_replacing_and_clearing_a_work_pin() {
    use loopflow::lf::commands::{read::Read, write::Write};
    use loopflow::server::wire::Operation;
    use loopflow_execution::config::files::Destination;
    use loopflow_execution::machine::client::Connection;
    use loopflow_model::id::WorkId;
    use serde_json::json;

    let home = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let _env = EnvGuard::with_home(&[], Some(home.path()));
    std::env::set_var("LF_HOME", home.path());
    let repo = TestRepo::new();
    repo.create_file(
        ".lf/config.yaml",
        "agents: [claude]\nclaude: {model: fable}\n",
    );
    repo.create_file(
        ".lf/skills/broken.md",
        "---\nextends: absent-skill\n---\nBody.\n",
    );
    repo.stage_all();
    repo.commit("Routing fixture");
    let _server = Server::start(repo.path(), home.path());
    let cli = |args: &[&str]| -> Value {
        serde_json::from_str(&read(repo.path(), home.path(), args, None)).unwrap()
    };
    let task = cli(&["work", "create", "Tune routes", "--json"]);
    let id = task["task"]["id"].as_str().unwrap();
    let destination = Destination::Work {
        work_id: WorkId::parse(id).unwrap(),
    };
    let routes = || {
        server_read(Read::ConfigRoutes {
            destination: destination.clone(),
        })
    };
    let prefer = |agent: Option<&str>| Write::ConfigPrefer {
        destination: destination.clone(),
        skill: "implement".into(),
        agent: agent.map(str::to_owned),
    };
    let get = |key: &str| cli(&["config", "get", key, "--work", id, "--json"])["value"].clone();
    let pin = "skill.implement.agent";
    let preference = "skill.implement.default_agent";
    let set_pin = || {
        server_write(Write::ConfigSet {
            destination: destination.clone(),
            key: pin.into(),
            value: "pi".into(),
        })
    };
    set_pin();
    let mut connection = Connection::open().unwrap();
    let refused = connection
        .request(Operation::Write(prefer(Some("unknown"))))
        .unwrap_err();
    assert!(
        refused.to_string().contains("unsupported agent harness"),
        "{refused}"
    );
    let initial = routes();
    assert_eq!(
        initial["implement"],
        json!({
            "kind": "resolved",
            "agent_order": {"order":["pi"], "pinned":true},
            "source":{"kind":"work_setting", "work_id":id}
        })
    );
    assert_eq!(initial["broken"]["kind"], "invalid");
    assert!(initial["broken"]["error"]
        .as_str()
        .unwrap()
        .contains("absent-skill"));

    assert_eq!(server_write(prefer(Some("codex")))["value"], "codex");
    assert_eq!(get(pin), Value::Null);
    assert_eq!(get(preference), "codex");
    let updated = routes();
    assert_eq!(
        updated["implement"],
        json!({
            "kind": "resolved",
            "agent_order": {"order":["codex","claude:fable","claude:opus","claude:sonnet","claude:haiku"], "pinned":false},
            "source":{"kind":"work_setting", "work_id":id}
        })
    );
    assert_eq!(updated, cli(&["config", "--work", id, "--json"])["routes"]);
    set_pin();
    assert_eq!(server_write(prefer(None))["value"], Value::Null);
    assert_eq!(get(pin), Value::Null);
    assert_eq!(get(preference), Value::Null);
    assert_eq!(routes()["implement"]["source"]["kind"], "repo_file");

    let personal = server_read(Read::ConfigRoutes {
        destination: Destination::Work {
            work_id: WorkId::personal_root(),
        },
    });
    assert_eq!(personal["implement"], json!({"kind":"unselected"}));
    assert!(personal.get("broken").is_none());
    let missing = connection
        .request(Operation::Read(Read::ConfigRoutes {
            destination: Destination::Work {
                work_id: WorkId::parse("task_00000000000040008000000000000015").unwrap(),
            },
        }))
        .unwrap_err();
    assert!(missing.to_string().contains("not registered"), "{missing}");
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
    assert_eq!(status["listening"], true, "{status}");
    assert_eq!(status["ready"], false, "{status}");
    assert_eq!(status["work"]["state"], "unavailable", "{status}");
    assert!(
        status["work"]["error"]
            .as_str()
            .is_some_and(|error| error.contains("not a database")),
        "{status}"
    );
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
    assert!(refused.to_string().contains("read-only"), "{refused:?}");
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
    let created: Value = serde_json::from_str(&read(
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
    .unwrap();
    let session: Value = serde_json::from_str(&read(
        repo.path(),
        home.path(),
        &["session", "resume", "--prepare", "--json"],
        None,
    ))
    .unwrap();
    assert_ne!(session["cwd"], destination.to_str().unwrap());
    let _server = Server::start(repo.path(), home.path());
    let database = home.path().join("loopflow.db");
    let before = processes(&database);
    let bound = server_write(Write::SessionBind {
        session_id: session["id"].as_str().unwrap().into(),
        work_id: None,
        machine: None,
        task: created["task"]["id"].as_str().unwrap().into(),
        preview: false,
    });
    assert_eq!(bound["id"], session["id"]);
    assert_eq!(bound["cwd"], session["cwd"]);
    assert_eq!(bound["primary_scope"], "task");
    assert_eq!(bound.get("agent_process_id"), Some(&Value::Null));

    // The server must leave this prepared Session alone even after any recovery backoff.
    let store = loopflow_execution::store::open_sqlite(&database).unwrap();
    let due = loopflow_execution::ops::recovery::due_task_conversations(&store, i64::MAX).unwrap();
    assert!(due.now.is_empty(), "{due:?}");
    assert_eq!(due.next_at, None);
    assert_eq!(processes(&database), before);
}

/// The repository's own Work, which top-level Work is filed under.
fn repository_work(home: &Path, repo: &Path) -> loopflow_model::id::WorkId {
    let store = loopflow_execution::store::open_sqlite(&home.join("loopflow.db")).unwrap();
    let repository = loopflow_execution::repository::location::ensure_repository(
        &store,
        repo.canonicalize().unwrap().to_str().unwrap(),
    )
    .unwrap();
    loopflow_model::id::WorkId::from(&repository)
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
        let parent_id = repository_work(home.path(), repo.path());
        let request_id = format!("adoption-{served_first}");
        let create = |title: &str, request_id: &str| Write::WorkCreate {
            follows: None,
            creation_id: request_id.into(),
            parent_id: parent_id.clone(),
            title: Some(title.into()),
            request: None,
            flow: None,
            session_id: Some(id.into()),
            run: false,
        };
        let change = create("Keep the conversation", &request_id);
        let cli = || {
            let args = [
                "task",
                "create",
                "--request-id",
                &request_id,
                "--json",
                "--title",
                "Keep the conversation",
                "--session",
                id,
            ];
            let output = read(&checkout, home.path(), &args, None);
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
        assert!(answer.get("row").is_none(), "{answer}");
        // The served envelope retains the released evidence keys on `task`/`parent`.
        // The CLI flattens the same evidence beside the saved Work.
        let mut common = cli.clone();
        let fields = common.as_object_mut().unwrap();
        fields.remove("runtime");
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
        assert_eq!(first["parent_id"], cli["parent"]["id"]);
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
        let refused = served(create(" ", "bad-adoption"))
            .unwrap_err()
            .downcast::<loopflow_execution::engine::Error>()
            .unwrap();
        assert!(!refused.to_string().is_empty());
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
        serde_json::json!({"type": "subscribe", "id": "watch", "operation": {"kind": "repo.tracker", "directory": repo.path()}, "resume": null}),
        true,
    );
    let mut subscribed = false;
    let mut answered = false;
    while !(subscribed && answered) {
        let message = receive().unwrap();
        assert_eq!(message["id"], "watch", "{message}");
        match message["type"].as_str().unwrap() {
            "response" => {
                assert!(message["result"].is_null());
                subscribed = true;
                write(
                    serde_json::json!({"type": "mark", "id": "watch", "mark": 1}),
                    true,
                );
            }
            "reading" => {
                conforms(&declared("repo.tracker"), &message["frame"]["body"]);
                answered |= message["frame"]["answers"] == 1;
            }
            other => panic!("unexpected {other}: {message}"),
        }
    }
    write(serde_json::json!({"type": "cancel", "id": "watch"}), true);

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
            assert_eq!(message["id"], "watch");
        };
        assert_eq!(refused["type"], "error");
        assert_eq!(refused["code"], "invalid");
        assert_eq!(refused["data"]["kind"], kind);
    }
    write(
        serde_json::json!({"type": "request", "id": "after", "operation": {"kind": "config.catalog"}, "idempotency_key": null}),
        true,
    );
    let after = loop {
        let message = receive().unwrap();
        if message["id"] == "after" {
            break message;
        }
    };
    assert_eq!(after["type"], "response", "{after}");
    conforms(&declared("config.catalog"), &after["result"]);
}

#[test]
fn observed_git_changes_reach_requests_on_the_same_connection() {
    use loopflow::lf::commands::read::Read;
    use loopflow::server::wire::Operation;

    let home = tempfile::tempdir().unwrap();
    let _env = EnvGuard::with_home(&[], Some(home.path()));
    std::env::set_var("LF_HOME", home.path().canonicalize().unwrap());
    let repo = TestRepo::new();
    repo.create_file("edit.txt", "before\n");
    repo.stage_all();
    repo.commit("Comparison base");
    let task = register_task_with_pr(home.path(), repo.path(), "main", &repo.head_sha());
    let workspace = task
        .store
        .sqlite
        .workspace_at(&repo.path().canonicalize().unwrap())
        .unwrap()
        .unwrap();
    let _server = Server::start(repo.path(), home.path());
    let mut connection = loopflow_execution::machine::client::Connection::open().unwrap();
    let changes = || {
        Operation::Read(Read::WorkspaceChanges {
            workspace_id: workspace.id.clone(),
            machine: None,
            base: "parent".into(),
            head: None,
        })
    };
    let before = connection.request(changes()).unwrap().result;
    assert!(before["files"].as_array().unwrap().is_empty(), "{before}");
    repo.create_file("edit.txt", "after\n");
    repo.create_file("new.txt", "new\n");
    // External edits reach the next request without a store commit.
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
            id: loopflow_model::id::WorkId::new(),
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
    let detail = |directory: &Path, issue: &str| {
        loopflow::lf::commands::screens::task_detail(directory, issue)
            .map(|detail| serde_json::to_value(detail).unwrap())
    };
    let database = home.path().join("loopflow.db");
    let before = changes(&database);
    let addressed = detail(Path::new("/"), registered.task.id.as_str()).unwrap();
    assert_eq!(addressed["task"]["id"], registered.task.id.as_str());
    let detail_here = detail(&directory, "INF-123").unwrap();
    assert_eq!(detail_here["task"]["identifier"], "INF-123");
    assert!(detail_here["pr"].is_object());
    assert!(detail_here["checks"].is_null());
    assert!(detail_here["current_session"].is_null());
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
    let error = detail(&directory, "missing").unwrap_err();
    assert_eq!(
        error
            .downcast_ref::<loopflow_execution::engine::Error>()
            .unwrap()
            .code,
        loopflow_execution::engine::ErrorCode::NotFound
    );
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
    let populated = detail(repo.path(), "INF-123").unwrap();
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
    repo.create_file("z/nested/Reader.swift", "struct Reader {}");
    fs::remove_file(repo.path().join("deleted")).unwrap();
    fs::write(home.path().join("outside.txt"), "outside checkout").unwrap();
    symlink(home.path().join("outside.txt"), repo.path().join("outside")).unwrap();
    symlink("z/nested/Reader.swift", repo.path().join("linked")).unwrap();

    // Build the whole checkout before the watcher takes its first inventory.
    for i in 0..2_100 {
        repo.create_file(&format!("src/file-{i:04}"), "");
    }
    let _server = Server::start(repo.path(), home.path());
    let workspace: String = rusqlite::Connection::open(home.path().join("loopflow.db"))
        .unwrap()
        .query_row("SELECT id FROM workspaces", [], |row| row.get(0))
        .unwrap();
    let workspace_id = loopflow_model::id::WorkspaceId::parse(&workspace).unwrap();
    let find = |query: Option<&str>, limit| {
        server_read(Read::WorkspaceFind {
            workspace_id: workspace_id.clone(),
            machine: None,
            query: query.map(str::to_owned),
            limit,
        })
    };
    let inventory = find(None, Some(2_200));
    assert_eq!(inventory["truncated"], false);
    let paths = inventory["paths"].as_array().unwrap();
    for path in [
        "z/nested/Reader.swift",
        "ignored/tracked",
        "linked",
        ".lf/scratch/notes.md",
        ".lf/scratch/page.HTML",
    ] {
        assert!(paths.contains(&Value::from(path)));
    }
    for path in ["deleted", "outside", "ignored/build"] {
        assert!(!paths.contains(&Value::from(path)));
    }
    let page = find(None, None);
    let paths = page["paths"].as_array().unwrap();
    assert_eq!(paths.len(), 2_000);
    assert!(!paths.contains(&Value::from("z/nested/Reader.swift")));
    assert_eq!(page["truncated"], true);
    let found = find(Some("nstrdr"), None);
    assert_eq!(found["paths"], serde_json::json!(["z/nested/Reader.swift"]));
    assert_eq!(found["truncated"], false);
    let limited = find(Some("file"), Some(3));
    assert_eq!(limited["paths"].as_array().unwrap().len(), 3);
    assert_eq!(limited["truncated"], true);
}

#[test]
fn server_operations_match_their_lf_commands() {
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
    register_task_with_pr(home.path(), &canonical, "served-reads", &base);
    support::record_graph(home.path(), repo.path(), "code", "implement", "succeeded");
    // Registration is a write: `lf` owns it, as at Desktop's workspace opening.
    let repository: Value =
        serde_json::from_str(&read(repo.path(), home.path(), &["repo", "--json"], None)).unwrap();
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
    let folder = repo.path().file_name().unwrap().to_str().unwrap();
    // Planning status also serves a Work folder without Git.
    let work_folder = home.path().join("folder");
    fs::create_dir_all(&work_folder).unwrap();
    let memory = || Read::MemoryList {
        repository: serde_json::from_value(repository["id"].clone()).unwrap(),
        work_id: served_task(home.path()),
        local: false,
        retired: false,
    };
    let scoped_tree = || Read::WorkList {
        root: Some(serde_json::from_value(repository["id"].clone()).unwrap()),
        depth: Some(1),
        include_ended: true,
    };
    // A new Read fails to compile here until it is compared too.
    let (reads, subscriptions) = match memory() {
        // The transcript's stateful CLI comparison is above.
        Read::SessionTranscript { .. } | Read::SessionTranscriptChunk { .. } => unreachable!(),
        Read::SessionShow { .. }
        | Read::CreationGet { .. }
        | Read::CheckpointGet { .. }
        | Read::WorkShow { .. }
        | Read::WorkList { .. }
// The step 4 demo compares a served Run with the store it reads.
        | Read::RunShow { .. }// The step 4 demo reads machine.state; Sessions carry live process evidence.
        | Read::MachineStateGet { .. }
        | Read::MachinesState { .. }
        | Read::WorkspaceList { .. }// The two-Machine Workspace test reads these over the wire.
        | Read::WorkspaceChanges { .. }
        | Read::WorkspaceDiff { .. }
        | Read::WorkspaceFile { .. }
        | Read::WorkspaceFiles { .. }
        | Read::WorkspaceFind { .. }
        | Read::WorkspaceGrep { .. }
        | Read::WorkspaceSymbols { .. }
        | Read::WorkspaceFilesWatch { .. }
        | Read::ConfigScope { .. }
        | Read::ConfigCatalog {}
        | Read::ConfigGet { .. }
        | Read::ConfigExplain { .. }
        | Read::ConfigRoutes { .. }
        | Read::ConfigShow { .. }
        | Read::SkillShow { .. }
        | Read::FlowList { .. }
        | Read::FlowShow { .. }
        | Read::MemoryBudget { .. }
        | Read::ServerStatus {}
        | Read::MachineList {}
        | Read::RepoTracker { .. }
        | Read::MemoryList { .. }
        | Read::WorkLinkResolve { .. }
        | Read::WorkReview { .. }
        | Read::WorkLinkList { .. }
        | Read::RunList { .. }
        | Read::SessionInventory { .. }
        | Read::RepoPath { .. }
        | Read::MachineFileAccess {}
        | Read::MachineDoctor {}
        | Read::RepoCi { .. } => (
            [
                memory(),
                Read::WorkspaceList {
                    work_id: None,
                    machine: None,
                },
                Read::WorkShow {
                    work_id: served_task(home.path()),
                },

                Read::WorkReview {
                    work_id: served_task(home.path()),
                    machine: None,
                    landed_limit: None,
                    landed_after: None,
                },
                Read::MachinesState { status: Some(vec![loopflow_model::contract::WorkExecutionStatus::Waiting]) },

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


                Read::CreationGet {
                    creation_id: "absent-creation".into(),
                    work_id: None,
                    machine: None,
                },




                Read::MachineList {},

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
                Read::MachineDoctor {},
                // An absolute window: a relative one is measured from each run's now.
                Read::RepoCi {
                    since: "2026-01-01T00:00:00Z".into(),
                    wave: None,
                    repo: None,
                },

            ],
            [

                memory(),
                Read::RepoTracker {
                    directory: work_folder,
                },
            ],
        ),
        Read::SteerGet { .. } => unreachable!("steer.get is exercised over the wire"),
        Read::RepositoriesGet {} | Read::UsageRepositories { .. } => unreachable!("repository reads are exercised over the wire"),
        Read::UsageReport { .. } => unreachable!("the Work sync fixture reads usage over the wire"),
        Read::SessionContinuity { .. }
        | Read::SessionLiveTail { .. }
        | Read::SessionTurnDiffs { .. }
        | Read::SessionTurnChanges { .. }
        | Read::SessionTurnPatch { .. }
        | Read::SessionTurnFile { .. } => {
            unreachable!("ephemeral Session state is exercised over the wire")
        }
        Read::WorkReviewPage { .. } | Read::WorkReviewPr { .. } => unreachable!("compared after pruning a landed checkout"),
        Read::WorkCompletion { .. } => unreachable!("completion previews have no CLI equivalent"),
        Read::WorkProof { .. } => unreachable!("proof receipts are read from the checkout over the wire"),
        Read::HarnessCatalog { .. } => unreachable!("the Machine fixture reads the catalog over the wire"),
        Read::SkillList { .. } => {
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
    let before = changes(&database);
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
    // The phone watches a page of Sessions as it reads one.
    let sessions = Read::SessionInventory {
        work_id: Some(served_task(home.path())),
        machine: None,
        headless: true,
        finished: false,
        since: None,
        after: None,
        limit: 100,
    };
    let page = server_read(sessions.clone());
    assert!(!page["entries"].as_array().unwrap().is_empty(), "{page}");
    let subscription = connection.subscribe(sessions).unwrap();
    let frame = connection
        .reading(&subscription)
        .unwrap()
        .expect("a Session page");
    assert_eq!(frame["body"], page, "{frame}");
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
        let printed = read(repo.path(), home.path(), &argv, None);
        let mut served = Value::Null;
        unchanged(&argv, &mut || served = server_read(query.clone()));
        let Ok(mut printed) = serde_json::from_str::<Value>(&printed) else {
            // History is rendered text, including its final newline. A path's
            // CLI newline is only its output delimiter.
            assert_eq!(served, Value::String(printed.trim().into()), "{argv:?}");
            continue;
        };
        if matches!(query, Read::MachineDoctor {}) {
            assert_eq!(
                served["file_access"],
                server_read(Read::MachineFileAccess {})
            );
            // PTY usage and free disk space can change between the two reads.
            for report in [&mut served, &mut printed] {
                let checks = report["checks"].as_array_mut().unwrap();
                for name in ["ptys", "disk"] {
                    let check = checks
                        .iter_mut()
                        .find(|check| check["name"] == name)
                        .unwrap_or_else(|| panic!("machine doctor reports {name}"));
                    *check = serde_json::json!({"name": name});
                }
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
    let session = session["id"].as_str().unwrap().to_owned();
    // What a write changed, as the app reads it.
    let effect = |issue: &str| {
        without_clock(
            serde_json::to_value(
                loopflow::lf::commands::waves::show_snapshot(
                    &directory,
                    None,
                    Some(issue),
                    false,
                    false,
                )
                .unwrap(),
            )
            .unwrap(),
        )
    };
    // A new Write fails to compile here until it is compared too.
    let writes = match (Write::WorkReopen {
        work_id: served_task(home.path()),
    }) {
        // Memory creates a fresh ID and promotion moves it up one edge.
        // a_memory_watch_follows_served_edits_promotions_and_retirement follows the same note.
        Write::MemoryAdd { .. }
        | Write::MemoryEdit { .. }
        | Write::MemoryPromote { .. }
        | Write::MemoryRetire { .. }// Creation has its own two-order comparison in served_session_adoption_matches_cli_without_new_execution.
        | Write::WorkAuto { .. }// Each shares its task twin's function; protocol_v2_gateway_runs_work_by_id runs them.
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
        | Write::WorkspaceFileSave { .. }// Starting a run or a ship starts Processes; the Task Graph launch tests
        // cover parking at a breakpoint, and comments differ by their saved IDs.
        // The same body ID is compared across adapters in work_admission_vertical_slice.
        | Write::RunAdmit(_)
        | Write::SteerSend { .. }// Retracting answers from the steer row; sqlite::steers pins it.
        | Write::SteerRetract { .. }// step4_single_writer_e2e answers a migrated checkpoint and races two replies.
        | Write::RunAnswer { .. }// Opening answers from work_local; sqlite::work_local pins it.
        | Write::WorkAttend { .. }
        | Write::SessionRename { .. }
        // The turn patch test forks a child with fresh IDs over the wire.
        | Write::SessionTurnFork { .. }
        | Write::SessionBind { .. }// program_status_cli_observes_available_without_completing_work drives its spelling.
        | Write::SessionStatus { .. }
        // Connecting and reteaming reach Linear; served_planning_binding_matches_cli
        // compares their spelling.
        // Task sync exchanges with the tracker; its spelling is below.
        | Write::FlowCustomize { .. }
        | Write::SkillCustomize { .. }// Committing, syncing and creating worktrees change the
        // repository and its remote; their spellings are compared below.
        | Write::FlowRun { .. }
        | Write::SkillRun { .. }// configuration_edits_use_the_server_without_work_processes covers settings.
        | Write::RepositoriesSet { .. }
        | Write::ConfigSet { .. }
        | Write::ConfigPrefer { .. }
        | Write::ConfigPromote { .. }
        | Write::ConfigPreview { .. }
        | Write::ConfigEdit { .. }
        | Write::ConfigUnset { .. }
        | Write::ConfigTheme { .. } => [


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
        ],
    };
    // Compare the saved Work after a served write and its CLI equivalent.
    // Edit receipts share the Work ID. The other receipts match in full.
    let compare = |served: Write, again: &dyn Fn() -> Write, effect: &dyn Fn() -> Value| {
        let argv = spelled(&served);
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
        let printed = read(repo.path(), home.path(), &args, None);
        assert_eq!(effect(), effected, "{argv:?}");
        let printed: Value = serde_json::from_str(&printed)
            .unwrap_or_else(|error| panic!("{argv:?} printed no JSON ({error}): {printed}"));
        assert_eq!(
            without_times(without_clock(written)),
            without_times(without_clock(printed)),
            "{argv:?}"
        );
    };
    for write in writes {
        compare(write.clone(), &|| write.clone(), &|| effect("INF-123"));
    }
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
        sender_session_id: None,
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
            sender_session_id: None,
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
    // Auto is the Work's setting: this one has taken up no Graph and keeps the
    // off. Why it went off is a comment on it.
    server_write(Write::WorkAuto {
        work_id: served_task(home.path()),
        auto: false,
        reason: Some("waiting on the design".into()),
        machine: None,
    });
    let pane = isolated_lf(
        repo.path(),
        home.path(),
        &["task", "pane", "INF-123", "--json"],
    )
    .wait_with_output()
    .unwrap();
    let pane: Value = serde_json::from_slice(&pane.stdout).unwrap();
    assert!(!pane["execution"]["auto"]["by"].is_null(), "{pane}");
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
    assert!(String::from_utf8_lossy(&cli.stderr).contains(&refused.to_string()));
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
    let path = |path: &Path| path.display().to_string();
    let (directory, words): (String, Vec<String>) = match write {
        Write::MemoryAdd { .. }
        | Write::MemoryEdit { .. }
        | Write::MemoryRetire { .. }
        | Write::MemoryPromote { .. } => {
            unreachable!("names no checkout; covered by the memory watch test")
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
        Write::SteerRetract { .. }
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

        Write::RepositoriesSet { .. } => {
            unreachable!("repository membership is exercised over the wire")
        }
        Write::ConfigSet { .. }
        | Write::ConfigPrefer { .. }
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
    let change = Write::WorkCreate {
        follows: None,
        creation_id: "lost-answer".into(),
        parent_id: repository_work(home.path(), repo.path()),
        title: Some("One Task".into()),
        request: None,
        flow: None,
        session_id: None,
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
        assert!(!fields.contains_key("row"));
        for read in ["session", "parent"] {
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
    assert_eq!(found["kind"], "work.create");
    assert_eq!(found["result"]["task"]["id"], first["task"]["id"]);
    assert_eq!(found["result"]["task"]["title"], first["task"]["title"]);
    assert_eq!(found["result"]["milestone"], first["milestone"]);
    assert_eq!(found["disposition"], "complete");
    assert_eq!(found["explanation"], "Task created");
    let mut changed = change.clone();
    if let Write::WorkCreate { title, .. } = &mut changed {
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
        follows: None,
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
    if let Write::WorkCreate { run, .. } = &mut changed {
        *run = true;
    }
    if let Write::WorkCreate { title, .. } = &mut changed {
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

fn verification_server_command(
    repo: &Path,
    home: &Path,
    subcommand: &str,
) -> std::process::Command {
    use std::os::unix::fs::PermissionsExt;

    let tool = |name: &str, script: &str| {
        let path = home.join(name);
        fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    };
    let launcher = tool(
        "launch",
        &format!(
            "echo $$ > \"$LF_HOME/pid\"\nexec '{}' \"$@\"",
            env!("CARGO_BIN_EXE_lf")
        ),
    );
    // The login shell receives HOME but no LF_* variables.
    let probe = tool("ssh", "touch \"$HOME/unexpected-probe\"; exit 1");
    let mut command = isolated_lf::isolated_command(repo, home);
    command
        .args(["server", subcommand])
        .env("PATH", format!("{}:/usr/bin:/bin", home.display()))
        .env("SHELL", probe)
        .env("LF_BIN", launcher);
    command
}

fn check_held_peer(command: &mut std::process::Command) {
    use loopflow::lf::commands::read::Read;
    use loopflow::server::wire::{MIN_REVISION, REVISION};
    use std::io::Write as _;

    let mut relay = command.spawn().unwrap();
    let input = relay.stdin.as_mut().unwrap();
    let mut output = BufReader::new(relay.stdout.take().unwrap()).lines();
    let mut ask = |frame: Value| -> Value {
        writeln!(input, "{frame}").unwrap();
        serde_json::from_str(&output.next().unwrap().unwrap()).unwrap()
    };
    let welcome = ask(serde_json::json!({
        "type": "hello", "revision": REVISION, "min_revision": MIN_REVISION,
        "client": {"kind": "machine", "platform": "test", "name": "peer", "version": "1"}
    }));
    assert_eq!(welcome["type"], "welcome", "{welcome}");
    let answer = ask(serde_json::json!({
        "type": "peer_read", "id": "p",
        "operation": Read::MachineStateGet { status: None },
        "repository": loopflow_model::durable::RepositoryId::new()
    }));
    assert_eq!(answer["code"], "unavailable", "{answer}");
    assert!(answer["message"]
        .as_str()
        .unwrap()
        .contains("lf server resume"));
    assert!(relay.wait().unwrap().success());
}

fn check_held_requests(
    repo: &Path,
    peer: &loopflow_model::durable::MachineId,
    rename: loopflow::server::wire::Operation,
) {
    use loopflow::lf::commands::read::Read;
    use loopflow::server::wire::{Operation, ServerOperation};
    use loopflow_execution::machine::client::Connection;

    let mut client = Connection::open().unwrap();
    for query in [
        Read::ConfigCatalog {},
        Read::MachineDoctor {},
        Read::MachineStateGet { status: None },
        Read::WorkList {
            root: None,
            depth: None,
            include_ended: false,
        },
        Read::MachinesState { status: None },
        Read::WorkspaceList {
            work_id: None,
            machine: None,
        },
        Read::SessionInventory {
            work_id: None,
            machine: None,
            headless: false,
            finished: false,
            since: None,
            after: None,
            limit: 100,
        },
        Read::ConfigShow {
            directory: repo.to_owned(),
            skill: None,
            flow: None,
            step: None,
        },
    ] {
        client
            .query(&query)
            .unwrap_or_else(|error| panic!("{query:?}: {error:#}"));
    }
    for operation in [
        rename,
        Operation::Server(ServerOperation::PlanSync { directory: None }),
        Operation::Read(Read::HarnessCatalog {
            work_id: None,
            machine: None,
            refresh: true,
        }),
        Operation::Read(Read::WorkspaceList {
            work_id: None,
            machine: Some(peer.clone()),
        }),
    ] {
        let error = client.request(operation).unwrap_err();
        assert!(error.to_string().contains("lf server resume"), "{error:#}");
    }
    let error = client
        .subscribe(Read::MachinesState { status: None })
        .unwrap_err();
    assert!(error.to_string().contains("lf server resume"), "{error:#}");
}

#[test]
fn held_server_verifies_the_store_across_ordinary_starts() {
    use loopflow::lf::commands::write::Write;
    use loopflow::server::wire::{Operation, REVISION};
    use loopflow_execution::installation::server::EpochFence;
    use loopflow_execution::machine::client::{status, Connection};
    use loopflow_model::durable::MachineId;
    use std::os::unix::fs::PermissionsExt;

    let home = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let home = home.path();
    let _env = EnvGuard::with_home(&[], Some(home));
    std::env::set_var("LF_HOME", home);
    let repo = TestRepo::new();
    let repo = repo.path();
    let cli = |args: &[&str]| read(repo, home, args, None);
    let db = home.join("loopflow.db");
    let history = home.join("history.db");
    let session = "session_00000000000040008000000000000000";
    let work = repository_work(home, repo);
    let peer = MachineId::new();
    {
        let store = loopflow_execution::store::open_sqlite(&db).unwrap();
        loopflow_execution::store::machines::add_machine(&store, &peer, "offline.invalid", "Mini")
            .unwrap();
        store.test_session(
            session,
            &loopflow_storage::session_record::new_artifact_key(),
        );
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute_batch(
            "UPDATE machines SET public_name='preserve' WHERE is_local=1;
             INSERT INTO held_terminals(id,holder_build,created_at)
             VALUES('00000000-0000-4000-8000-000000000004','fixture',1);",
        )
        .unwrap();
        conn.execute(
            r#"INSERT INTO runs(task_id,graph,step,updated_at,run_pid,run_os_started_at,run_start,lf_process_id)
               VALUES(?1,'{"name":"verify","steps":[]}','start',1,2147483647,456,'{"index":0}',?2)"#,
            rusqlite::params![work.as_str(), loopflow_model::id::LfProcessId::new()],
        ).unwrap();
        conn.execute(r#"INSERT INTO tracker_actions(id,task_id,subject,kind,value_json,phase,tracker)
             VALUES('edit',?1,'task_title','field','{"field":"task_title","value":"Pending"}','queued','linear')"#,
             [work.as_str()]).unwrap();
        loopflow_storage::history::fixture_writer(&db)
            .execute_batch("DROP INDEX IF EXISTS turns_usage; PRAGMA user_version=6;")
            .unwrap();
    }
    // Keep the same read-only connections so data_version catches commits
    // even in WAL files and even if later writes undo them.
    let monitors = [&db, &history].map(|path| {
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap()
    });
    let versions = || {
        monitors.each_ref().map(|conn| {
            conn.query_row("PRAGMA data_version", [], |r| r.get::<_, i64>(0))
                .unwrap()
        })
    };
    let before = versions();
    let bytes = fs::read(&history).unwrap();
    struct Stop<'a>(&'a Path);
    impl Drop for Stop<'_> {
        fn drop(&mut self) {
            EpochFence::lock(self.0).unwrap().stop_server().unwrap();
        }
    }
    let _stop = Stop(home);
    cli(&["server", "hold"]);
    assert!(!status().unwrap().listening);
    {
        let store = loopflow_execution::store::opening::open_read_only_validated(&db).unwrap();
        let conn = store.conn.lock().unwrap();
        assert!(conn.is_readonly("history").unwrap());
        let version: i64 = conn
            .query_row("PRAGMA history.user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, 6);
    }
    let rename = || {
        Operation::Write(Write::SessionRename {
            session_id: session.into(),
            work_id: None,
            machine: None,
            name: "Verified".into(),
        })
    };
    // A cold SSH relay goes through ensure(), just like install server.
    let mut relay = verification_server_command(repo, home, "connect");
    let mut last = None;
    for attempt in 0..2 {
        check_held_peer(&mut relay);
        let running = status().unwrap();
        assert!(running.ready);
        assert_ne!(last, running.instance);
        last = running.instance;
        assert_eq!(running.revision, Some(REVISION));
        assert_eq!(
            fs::metadata(&running.socket).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(!running.socket.with_file_name("held.sock").exists());
        check_held_requests(repo, &peer, rename());
        let verify = |args: &[&str]| {
            let result: Value = serde_json::from_str(&cli(args)).unwrap();
            assert_eq!(versions(), before, "{args:?}");
            result
        };
        verify(&["server", "status"]);
        let doctor = verify(&["machine", "doctor", "--json"]);
        assert_eq!(doctor["checks"][0]["status"], "ok", "{doctor}");
        assert_eq!(doctor["checks"][1]["name"], "verification-hold");
        assert_eq!(doctor["checks"][1]["status"], "warn");
        assert!(doctor["file_access"].is_null(), "{doctor}");
        verify(&["work", "ls", "--json"]);
        let machines = verify(&["machine", "state", "--json"]);
        assert_eq!(
            machines["machines"][0]["reading"]["kind"], "live",
            "{machines}"
        );
        assert_eq!(
            machines["machines"][1]["reading"]["reason"], "held for store verification",
            "{machines}"
        );
        verify(&["ready", "--json"]);
        verify(&["session", "ls", "--json"]);
        verify(&["worktree", "ls", "--json"]);
        verify(&["config", "show", "--json"]);
        for args in [
            ["work", "create", "should-fail"],
            ["machine", "doctor", "--disk"],
        ] {
            let rejected = isolated_lf(repo, home, &args).wait_with_output().unwrap();
            assert!(!rejected.status.success(), "{args:?}");
            assert!(String::from_utf8_lossy(&rejected.stderr).contains("lf server resume"));
        }
        if attempt == 0 {
            let restarted = verification_server_command(repo, home, "restart")
                .output()
                .unwrap();
            assert!(
                restarted.status.success(),
                "{}",
                String::from_utf8_lossy(&restarted.stderr)
            );
            assert!(home.join("verification-hold").exists());
            assert!(!home.join("unexpected-probe").exists());
            assert_eq!(versions(), before);
            assert_eq!(fs::read(&history).unwrap(), bytes);
            continue;
        }
        let pid = fs::read_to_string(home.join("pid")).unwrap();
        assert!(std::process::Command::new("/bin/kill")
            .args(["-TERM", pid.trim()])
            .status()
            .unwrap()
            .success());
        let lock = fs::File::open(running.socket.with_extension("lock")).unwrap();
        fs2::FileExt::lock_exclusive(&lock).unwrap();
        assert!(!running.socket.exists());
        assert!(!home.join("unexpected-probe").exists());
        assert_eq!(versions(), before);
        assert_eq!(fs::read(&history).unwrap(), bytes);
    }
    // Keep the normal boot isolated from recovery and outbound delivery.
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch("DELETE FROM runs; DELETE FROM tracker_actions;")
        .unwrap();
    cli(&["server", "resume"]);
    assert!(!home.join("verification-hold").exists());
    assert_ne!(status().unwrap().instance, last);
    Connection::open().unwrap().request(rename()).unwrap();
    let normal = status().unwrap().instance;
    cli(&["server", "resume"]);
    assert_eq!(status().unwrap().instance, normal);
    cli(&["server", "hold"]);
    let held = status().unwrap().instance;
    assert_ne!(held, normal);
    cli(&["server", "hold"]);
    assert_eq!(status().unwrap().instance, held);
    assert!(Connection::open().unwrap().request(rename()).is_err());
}

#[test]
fn held_server_reads_never_initialize_a_missing_file_or_finish_a_migration() {
    use loopflow_execution::installation::server::{start_mode, StartMode};
    use loopflow_execution::store::{migrations, opening::open_read_only_validated};

    let home = tempfile::tempdir().unwrap();
    let _env = EnvGuard::with_home(&[], Some(home.path()));
    std::env::set_var("LF_HOME", home.path());
    let path = home.path().join("loopflow.db");
    fs::write(home.path().join("verification-hold"), "incomplete").unwrap();
    assert_eq!(start_mode(home.path()).unwrap(), StartMode::Held);
    assert!(open_read_only_validated(&path).is_err());
    assert!(!path.exists());

    let conn = rusqlite::Connection::open(&path).unwrap();
    migrations::apply_before_migration(&conn, "unify_work_tree");
    let before = migrations::latest_applied_version_sqlite(&conn).unwrap();
    assert!(open_read_only_validated(&path).is_err());
    fs::remove_file(home.path().join("verification-hold")).unwrap();
    let doctor = || {
        let report = read(
            home.path(),
            home.path(),
            &["machine", "doctor", "--json"],
            None,
        );
        serde_json::from_str::<Value>(&report).unwrap()
    };
    // An ordinary private home can migrate on first read. A held one cannot.
    let normal = doctor();
    assert_eq!(normal["checks"][0]["status"], "ok", "{normal}");
    read(home.path(), home.path(), &["server", "hold"], None);
    let held = doctor();
    assert_eq!(held["checks"][0]["status"], "fail", "{held}");
    assert!(
        held["store"]["migration_error"]
            .as_str()
            .unwrap()
            .contains("unify_work_tree"),
        "{held}"
    );
    assert_eq!(held["checks"][1]["status"], "warn");
    assert_eq!(
        migrations::latest_applied_version_sqlite(&conn).unwrap(),
        before
    );
    assert!(!home.path().join("history.db").exists());
}

#[test]
fn work_reads_with_absent_or_empty_history() {
    let repo = TestRepo::new();
    for empty in [false, true] {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let history = home.join("history.db");
        let cli = |args: &[&str]| read(repo.path(), home, args, None);
        if empty {
            fs::write(&history, []).unwrap();
        }
        cli(&["work", "create", "--title", "Probe history", "--json"]);
        let check_work = || {
            assert!(cli(&["work", "ls", "--json"]).contains("Probe history"));
            if empty {
                assert!(fs::read(&history).unwrap().is_empty());
            } else {
                assert!(!history.exists());
            }
        };
        check_work();

        // Held verification reads leave missing and empty history untouched.
        cli(&["server", "hold"]);
        let machines: Value = serde_json::from_str(&cli(&["machine", "state", "--json"])).unwrap();
        assert_eq!(
            machines["machines"][0]["reading"]["kind"], "live",
            "{machines}"
        );
        cli(&["session", "ls", "--json"]);
        check_work();
    }
}

#[test]
fn work_review_lists_pages_from_the_repository_session() {
    use loopflow::lf::commands::read::Read;
    use loopflow_execution::ops::session::SessionRecord;
    use loopflow_model::contract::{FleetState, WorkDetail, WorkReview};

    let home = tempfile::tempdir().unwrap();
    let _env = EnvGuard::with_home(&[], Some(home.path()));
    std::env::set_var("LF_HOME", home.path().canonicalize().unwrap());
    let repo = TestRepo::new();
    repo.create_file(".lf/config.yaml", "default_agent: codex\n");
    repo.stage_all();
    repo.commit("Repository conversation");
    let cli = |args: &[&str]| read(repo.path(), home.path(), args, None);
    let session: SessionRecord = serde_json::from_str(&cli(&[
        "session",
        "resume",
        "--repository",
        "--prepare",
        "--json",
    ]))
    .unwrap();
    let orphans: Vec<SessionRecord> =
        serde_json::from_str(&cli(&["session", "ls", "--orphan", "--json"])).unwrap();
    assert!(orphans.is_empty());
    let repository = repository_work(home.path(), repo.path());
    let owned: Vec<SessionRecord> = serde_json::from_str(&cli(&[
        "session",
        "ls",
        "--work",
        repository.as_str(),
        "--json",
    ]))
    .unwrap();
    assert_eq!(owned.len(), 1);
    assert_eq!(owned[0].id, session.id);
    let cwd = Path::new(&session.cwd);
    let source = ".lf/scratch/overview.page.html";
    fs::create_dir_all(cwd.join(".lf/scratch")).unwrap();
    fs::write(cwd.join(source), "<h1>Repository overview</h1>").unwrap();
    read(
        cwd,
        home.path(),
        &["page", "build", source, "--base", "HEAD"],
        None,
    );

    let _server = Server::start(repo.path(), home.path());
    let inventory = server_read(Read::SessionInventory {
        work_id: Some(repository.clone()),
        machine: None,
        headless: false,
        finished: false,
        since: None,
        after: None,
        limit: 100,
    });
    assert_eq!(inventory["entries"].as_array().unwrap().len(), 1);
    assert_eq!(inventory["entries"][0]["id"], session.id.as_str());
    let fleet: FleetState = serde_json::from_str(&cli(&["machine", "state", "--json"])).unwrap();
    let machine = fleet.machines[0].reading.held().unwrap();
    assert!(machine.unbound_sessions.is_empty());
    let execution = machine
        .works
        .iter()
        .find(|w| w.work_id == repository)
        .unwrap();
    assert_eq!(execution.sessions.len(), 1);
    assert_eq!(execution.sessions[0].id, session.id);
    let workspace = &machine.unbound_workspaces[0];
    assert_eq!(
        execution.sessions[0].workspace_id.as_ref(),
        Some(&workspace.id)
    );
    let detail: WorkDetail = serde_json::from_value(server_read(Read::WorkShow {
        work_id: repository.clone(),
    }))
    .unwrap();
    assert_eq!(detail.execution.unwrap().sessions, execution.sessions);

    let review: WorkReview =
        serde_json::from_str(&cli(&["work", "review", repository.as_str(), "--json"])).unwrap();
    assert_eq!(review.pages.len(), 1);
    let page = &review.pages[0];
    assert_eq!(page.work_id, repository);
    assert_eq!(page.workspace_id, workspace.id);
    assert_eq!(page.path, ".lf/scratch/overview.html");
    assert_eq!(page.title.as_deref(), Some("Repository overview"));
}

#[test]
fn work_review_joins_live_pages_synced_landings_and_filed_follow_ups() {
    use loopflow::lf::commands::{read::Read, write::Write};
    use loopflow_model::contract::{FollowUpKind, WorkFollows, WorkReview};
    use loopflow_model::id::WorkId;

    let home = tempfile::tempdir().unwrap();
    let _env = EnvGuard::with_home(&[], Some(home.path()));
    std::env::set_var("LF_HOME", home.path().canonicalize().unwrap());
    let repo = TestRepo::new();
    let fixture = register_task_with_pr(home.path(), repo.path(), "main", &repo.head_sha());
    let root = served_task(home.path());
    let repository = WorkId::from(&fixture.task.repository_id);
    let store = loopflow_execution::store::open_sqlite(&fixture.database).unwrap();
    let db = rusqlite::Connection::open(&fixture.database).unwrap();
    let child = || {
        store
            .create_task(&loopflow_execution::work::task::NewTask {
                parent_task_id: Some(fixture.task.id.clone()),
                id: loopflow_model::id::WorkId::new(),
                repository_id: fixture.task.repository_id.clone(),
                project_id: None,
                title: "Synced only".into(),
                description: "Read the brief".into(),
                due_date: None,
            })
            .unwrap()
            .id
    };
    let completed = child();
    let mut open = [child(), child()];
    open.sort_by(|a, b| b.as_str().cmp(a.as_str()));
    let abandoned = child();
    for (id, number, state, completed_at) in [
        (root.as_str(), 42, Some("completed"), Some("2026-01-01")),
        (
            completed.as_str(),
            43,
            Some("completed"),
            Some("2026-01-02"),
        ),
        (open[0].as_str(), 44, Some("started"), None),
        (open[1].as_str(), 45, Some("started"), None),
        (child().as_str(), 46, Some("canceled"), None),
        (child().as_str(), 47, None, None),
        (abandoned.as_str(), 48, Some("started"), None),
    ] {
        let pr = serde_json::json!({
            "number": number, "phase": "merged", "url": format!("https://example.com/pull/{number}"),
            "merged_at": match number { 44 => Some(100), 45 => Some(200), _ => None },
        });
        db.execute(
            "UPDATE tasks SET planning_pull_request=?2,planning_state=?3,planning_completed_at=?4 WHERE id=?1",
            rusqlite::params![id, pr.to_string(), state, completed_at],
        )
        .unwrap();
    }
    db.execute(
        "UPDATE tasks SET abandoned_at=1 WHERE id=?1",
        [abandoned.as_str()],
    )
    .unwrap();
    // A local Jan 3 merge must not outrank the synced Jan 2 completion.
    db.execute(
        "UPDATE pull_requests SET publication_requested_at=1767225500,github_number=42,
         github_url='https://example.com/pull/42',pr_title='Local detail',pr_body='Summary',
         merged_at=1767398400,merge_commit='abc' WHERE task_id=?1",
        [&root],
    )
    .unwrap();
    for (name, body) in [
        ("plan", "<h1>Review everywhere</h1>"),
        ("notes", "<p>Notes</p>"),
    ] {
        let source = format!(".lf/scratch/{name}.page.html");
        repo.create_file(&source, body);
        read(
            repo.path(),
            home.path(),
            &["page", "build", &source, "--base", "HEAD"],
            None,
        );
    }
    repo.create_file(".lf/scratch/notes.md", "Notes");
    let _server = Server::start(repo.path(), home.path());
    let review = |after| -> WorkReview {
        serde_json::from_value(server_read(Read::WorkReview {
            work_id: root.clone(),
            machine: None,
            landed_limit: Some(1),
            landed_after: after,
        }))
        .unwrap()
    };
    let first = review(None);
    let titles = first
        .pages
        .iter()
        .map(|page| (page.path.as_str(), page.title.as_deref()))
        .collect::<std::collections::BTreeMap<_, _>>();
    assert_eq!(titles[".lf/scratch/plan.html"], Some("Review everywhere"));
    assert_eq!(titles[".lf/scratch/notes.html"], None);
    assert_eq!(first.pages.len(), 2);
    let second = review(first.landed_next);
    assert_eq!(first.landed[0].work_id.as_str(), open[1].as_str());
    assert_eq!(second.landed[0].work_id.as_str(), open[0].as_str());

    assert!(first.landed[0].open);
    assert!(second.landed[0].open);
    let latest = review(second.landed_next.clone());
    assert!(!latest.landed[0].open);
    assert_eq!(latest.landed.len(), 1);
    assert_eq!(latest.landed[0].number, 43);
    assert_eq!(latest.landed[0].brief.as_deref(), Some("Read the brief"));
    assert!(latest.landed[0].body.is_none());
    let cursor = latest.landed_next.unwrap();
    assert_eq!(cursor.as_str(), completed.as_str());
    let older = review(Some(cursor.clone()));
    assert_eq!(older.landed.len(), 1);
    assert_eq!(older.landed[0].work_id, root);
    assert!(!older.landed[0].open);
    assert_eq!(older.landed[0].body.as_deref(), Some("Summary"));
    assert_eq!(older.landed[0].title, "Local detail");
    assert_eq!(older.landed[0].landed_at.0, 1767398400);
    assert_eq!(older.landed[0].merge_commit.as_deref(), Some("abc"));
    let mut after = older.landed_next.clone();
    let mut undated = [0; 3];
    for number in &mut undated {
        let page = review(after);
        assert!(!page.landed[0].open);
        *number = page.landed[0].number;
        after = page.landed_next;
    }
    assert!(after.is_none());
    undated.sort();
    assert_eq!(undated, [46, 47, 48]);
    let cli: WorkReview = serde_json::from_str(&read(
        repo.path(),
        home.path(),
        &[
            "work",
            "review",
            root.as_str(),
            "--after",
            cursor.as_str(),
            "--limit",
            "1",
            "--json",
        ],
        None,
    ))
    .unwrap();
    assert_eq!(cli, older);

    let text = read(
        repo.path(),
        home.path(),
        &["work", "review", root.as_str()],
        None,
    );
    assert!(
        text.contains("  Review everywhere · .lf/scratch/plan.html · "),
        "{text}"
    );
    assert!(text.contains("  .lf/scratch/notes.html · "), "{text}");
    assert!(text.contains(&format!(
        "Open merged (2)\n  #45 Synced only · https://example.com/pull/45 · {}\n  #44 Synced only · https://example.com/pull/44 · {}\nLanded (5)\n  #43 Synced only · https://example.com/pull/43\n",
        open[1], open[0]
    )), "{text}");
    let earlier = read(
        repo.path(),
        home.path(),
        &["work", "review", root.as_str(), "--after", cursor.as_str()],
        None,
    );
    assert!(!earlier.contains("Open merged"), "{earlier}");
    assert!(earlier.contains("Landed (4)"), "{earlier}");

    let follow = Write::WorkCreate {
        follows: Some(WorkFollows {
            work_id: cursor.clone(),
            kind: FollowUpKind::FollowUp,
        }),
        creation_id: "review-follow".into(),
        parent_id: repository,
        title: Some("Clarify the brief".into()),
        request: None,
        flow: None,
        session_id: None,
        run: false,
    };
    server_write(follow.clone());
    server_write(follow);
    let links = review(second.landed_next).follow_ups;
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].follows, cursor);
    assert_eq!(links[0].title, "Clarify the brief");
    assert!(review(Some(cursor)).follow_ups.is_empty());
}

#[test]
fn work_review_retains_review_pages_and_fetches_remote_pr_body() {
    use loopflow::lf::commands::read::Read;
    use loopflow_execution::ops::{task, workspace};
    use loopflow_model::comment::{TaskComment, TaskCommentAuthor};
    use loopflow_model::id::WorkId;
    use std::os::unix::fs::PermissionsExt;

    let preview = std::process::Command::new("node")
        .args([
            "tests/fixtures/page_retained.mjs",
            "../loopflow-definitions/src/builtins/page/runtime.js",
            "preview",
        ])
        .output()
        .unwrap();
    assert!(
        preview.status.success(),
        "{}",
        String::from_utf8_lossy(&preview.stderr)
    );

    let home = tempfile::tempdir().unwrap();
    let gh = r#"#!/bin/sh
echo "$*" >> "$LF_HOME/calls"
case "$*" in
  --version) exit 0 ;;
  */pulls/42) n=42 ;;
  */pulls/43) n=43 ;;
  */pulls/44) n=44 ;;
  *) echo 'rate limit exceeded' >&2; exit 1 ;;
esac
body='"Remote summary"'
if [ "$n" = 44 ]; then body=null; fi
echo "{\"number\":$n,\"html_url\":\"https://github.com/loopflowstudio/loopflow/pull/$n\",\"title\":\"From GitHub\",\"body\":$body,\"state\":\"closed\",\"merged\":true,\"merged_at\":\"2026-01-01T00:00:00Z\",\"merge_commit_sha\":\"abc\",\"head\":{\"sha\":\"def\"}}"
"#;
    let _env = EnvGuard::with_home(&[("gh", gh)], Some(home.path()));
    std::env::set_var("LF_HOME", home.path().canonicalize().unwrap());
    let repo = TestRepo::new_in(home.path());
    let checkout = repo
        .create_named_worktree("evidence")
        .canonicalize()
        .unwrap();
    let mut fixture = support::register_task_with_pr_in_repo(
        home.path(),
        repo.path(),
        &checkout,
        "evidence",
        &repo.head_sha(),
    );
    let root = served_task(home.path());
    let db = rusqlite::Connection::open(&fixture.database).unwrap();
    db.execute("UPDATE pull_requests SET publication_requested_at=1767225500,github_number=42,
        github_url='https://github.com/loopflowstudio/loopflow/pull/42',pr_title='Local detail',pr_body='Local summary',pr_copy_head_sha='def' WHERE task_id=?1",[&root]).unwrap();
    let path = ".lf/scratch/qa.html";
    use base64::prelude::*;
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
    let scratch = loopflow_execution::git::scratch::ensure(&checkout).unwrap();
    fs::write(
        scratch.join("shot.png"),
        BASE64_STANDARD.decode(png).unwrap(),
    )
    .unwrap();
    fs::copy(scratch.join("shot.png"), scratch.join("gone.png")).unwrap();
    fs::write(
        scratch.join("qa.page.html"),
        r#"<h1>QA &amp; checks</h1>
<div data-choice="result"><button>Accept</button></div>
<div data-multiselect="areas"><button>UI</button><button>Store</button></div>
<div data-question="why" data-label="QA: why?"></div>
<button data-lf='{"kind":"work.create","title":"Follow up"}'>File follow-up</button>
<img src="shot.png"><img src="shot.png"><img src="gone.png" alt="Before">"#,
    )
    .unwrap();
    let build = isolated_lf(
        &checkout,
        home.path(),
        &[
            "page",
            "build",
            ".lf/scratch/qa.page.html",
            "--base",
            "HEAD",
        ],
    )
    .wait_with_output()
    .unwrap();
    assert!(
        build.status.success(),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let catalog = ".lf/scratch/catalog.html";
    fs::write(
        checkout.join(catalog),
        r#"<script type="application/json" id="lf-page">{"retain":false}</script>"#,
    )
    .unwrap();
    let live_html = fs::read_to_string(checkout.join(path)).unwrap();
    assert_eq!(live_html.matches(r#"data-lf-src="shot.png""#).count(), 2);
    fixture
        .store
        .sqlite
        .append_task_comment(
            &root,
            &TaskComment {
                id: uuid::Uuid::new_v4().to_string(),
                author: TaskCommentAuthor::Person {
                    name: Some("Reviewer".into()),
                },
                body: String::from_utf8(preview.stdout).unwrap(),
                created_at: Some("2026-01-01T00:00:00Z".into()),
            },
        )
        .unwrap();
    fs::remove_file(scratch.join("gone.png")).unwrap();
    let origin = |url: &str| {
        assert!(std::process::Command::new("git")
            .current_dir(repo.path())
            .args(["remote", "set-url", "origin", url])
            .status()
            .unwrap()
            .success())
    };
    origin("https://github.com/loopflowstudio/loopflow.git");
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(task::reconcile_task_pr(
            &std::sync::Arc::new(fixture.store),
            &mut fixture.task,
        ))
        .unwrap();
    origin(repo.bare_path().to_str().unwrap());
    let retained = home.path().join("review").join(root.as_str()).join(path);
    let html = live_html
        .replace(
            r#"data-lf-src="shot.png""#,
            &format!(r#"src="data:image/png;base64,{png}""#),
        )
        .replacen(
            r#"id="lf-page">{"#,
            concat!(
                r#"id="lf-page">{"retained":{"unkept":{"gone.png":"Its file was gone when this page was kept."},"answers":["#,
                r#"{"kind":"choice","id":"result","values":["Accept"]},"#,
                r#"{"kind":"multiselect","id":"areas","values":["UI","Store"]},"#,
                r#"{"kind":"question","id":"why","values":["No duplicate replies."]}]},"#,
            ),
            1,
        );
    assert_eq!(fs::read_to_string(&retained).unwrap(), html);

    let calls = home.path().join("calls");
    let stub = home.path().join("bin/gh");
    fs::create_dir(stub.parent().unwrap()).unwrap();
    fs::remove_file(&calls).unwrap();
    fs::write(&stub, gh).unwrap();
    fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();
    let server = Server::start(repo.path(), home.path());
    let list = |work_id: &WorkId| Read::WorkReview {
        work_id: work_id.clone(),
        machine: None,
        landed_limit: None,
        landed_after: None,
    };
    let pr = |work_id: &WorkId| Read::WorkReviewPr {
        work_id: work_id.clone(),
        machine: None,
    };
    let compare = |query: Read| {
        let argv = query.argv().unwrap();
        let args = argv.iter().map(String::as_str).collect::<Vec<_>>();
        let printed = read(repo.path(), home.path(), &args, None);
        let served = server_read(query);
        assert_eq!(
            serde_json::from_str::<Value>(&printed).unwrap(),
            served,
            "{args:?}"
        );
        served
    };
    let live = server_read(list(&root));
    let live_pages = live["pages"].as_array().unwrap();
    for expected in [path, catalog] {
        assert!(live_pages.iter().any(|page| page["path"] == expected));
    }
    assert_eq!(live["landed"][0]["pages"], serde_json::json!([]), "{live}");
    assert_eq!(compare(pr(&root))["body"]["text"], "Local summary");
    fs::write(checkout.join(".lf/scratch/late.html"), "late").unwrap();
    // Startup maintenance also prunes completed worktrees.
    drop(server);
    // A merge alone leaves Work open. Pruning ends only completed placements.
    let store = loopflow_execution::store::open_sqlite(&fixture.database).unwrap();
    store.complete_task_now(&fixture.task, None, None).unwrap();
    let mut ownership = loopflow_execution::git::worktrees::WorktreeOwnership::default();
    ownership
        .finished_checkouts
        .insert(checkout.clone(), root.to_string());
    let report = workspace::prune(repo.path(), repo.path(), &ownership, false, false).unwrap();
    assert!(!checkout.exists(), "{report:?}");
    let ended: Option<i64> = db
        .query_row(
            "SELECT ended_at FROM workspaces WHERE work_id=?1",
            [&root],
            |row| row.get(0),
        )
        .unwrap();
    assert!(ended.is_some(), "{report:?}");
    assert_eq!(fs::read_to_string(&retained).unwrap(), html);
    assert_eq!(
        fs::read_to_string(retained.with_file_name("late.html")).unwrap(),
        "late"
    );
    let _server = Server::start(repo.path(), home.path());
    let landed = compare(list(&root));
    assert_eq!(landed["pages"], serde_json::json!([]));
    let pages = landed["landed"][0]["pages"].as_array().unwrap();
    assert!(pages.iter().all(|page| page["path"] != catalog));
    assert_eq!(pages.len(), 2, "{landed}");
    assert!(pages
        .iter()
        .any(|page| page["path"] == path && page["title"] == "QA & checks"));
    let text = read(
        repo.path(),
        home.path(),
        &["work", "review", root.as_str()],
        None,
    );
    assert!(
        text.contains("Page · QA & checks · .lf/scratch/qa.html"),
        "{text}"
    );
    let page = compare(Read::WorkReviewPage {
        work_id: root.clone(),
        path: path.into(),
        machine: None,
    });
    assert_eq!(page["html"], html);
    let args = ["work", "review", root.as_str(), "--page", path];
    assert_eq!(read(repo.path(), home.path(), &args, None), html);

    // A Session can host new pages without replacing the pruned checkout's evidence.
    let probe = repo.path().canonicalize().unwrap();
    let workspace = store
        .reserve_workspace(
            &fixture.task.repository_id,
            &probe,
            "probe",
            &repo.head_sha(),
            "probe",
            None,
        )
        .unwrap();
    repo.create_file(".lf/scratch/probe.html", "<title>Session review</title>");
    db.execute(
        "INSERT INTO agent_sessions(id,title,title_source,created_at,cwd,task_id,interactive,input_published)
         VALUES('probe','Probe','human',1,?1,?2,1,1)",
        rusqlite::params![probe.to_str().unwrap(), &root],
    )
    .unwrap();
    let hosted = compare(list(&root));
    assert_eq!(hosted["landed"], landed["landed"]);
    assert_eq!(hosted["pages"].as_array().unwrap().len(), 1, "{hosted}");
    let page = &hosted["pages"][0];
    assert_eq!(page["work_id"], root.as_str());
    assert_eq!(page["work_title"], fixture.task.title);
    assert_eq!(page["workspace_id"], workspace.id.as_str());
    assert_eq!(page["workspace_branch"], "probe");
    assert_eq!(page["path"], ".lf/scratch/probe.html");
    assert_eq!(page["title"], "Session review");

    let remote = store
        .create_task(&loopflow_execution::work::task::NewTask {
            parent_task_id: None,
            id: loopflow_model::id::WorkId::new(),
            repository_id: fixture.task.repository_id.clone(),
            project_id: None,
            title: "Synced only".into(),
            description: "Brief".into(),
            due_date: None,
        })
        .unwrap()
        .id;
    let sync = |number: u32, url: &str| {
        let pull = serde_json::json!({"number":number,"url":url,"phase":"merged","merged_at":null});
        db.execute(
            "UPDATE tasks SET planning_pull_request=?2 WHERE id=?1",
            rusqlite::params![&remote, pull.to_string()],
        )
        .unwrap();
    };
    sync(43, "https://github.com/loopflowstudio/loopflow/pull/43");
    assert_eq!(server_read(list(&remote))["landed"][0]["body"], Value::Null);
    assert!(!calls.exists());
    let detail = server_read(pr(&remote));
    assert_eq!(
        detail["body"],
        serde_json::json!({"state":"available","text":"Remote summary"})
    );
    assert_eq!(detail["merge_commit"], "abc");
    assert_eq!(detail["merged_at"], 1767225600);
    assert_eq!(server_read(pr(&remote)), detail);
    for url in [
        "https://github.com/../repo/pull/43",
        "https://github.com/org/repo/pull/42",
        "https://example.com/org/repo/pull/43",
        "https://github.com/-org/repo/pull/43",
    ] {
        sync(43, url);
        assert_eq!(server_read(pr(&remote))["body"]["state"], "unavailable");
    }
    assert_eq!(fs::read_to_string(&calls).unwrap(),"api --cache 300s -H Accept: application/vnd.github+json repos/loopflowstudio/loopflow/pulls/43\n");
    sync(44, "https://github.com/loopflowstudio/loopflow/pull/44");
    assert_eq!(server_read(pr(&remote))["body"]["state"], "empty");
    sync(45, "https://github.com/loopflowstudio/loopflow/pull/45");
    let failure = server_read(pr(&remote));
    assert_eq!(failure["body"]["state"], "unavailable");
    assert!(failure["body"]["reason"]
        .as_str()
        .unwrap()
        .contains("rate limit"));
}

fn assert_open_children(write: loopflow::lf::commands::write::Write) -> String {
    use loopflow::server::wire::Operation;
    use loopflow_execution::engine::{Error, ErrorCode};
    use loopflow_execution::machine::client::Connection;

    let error = Connection::open()
        .unwrap()
        .request(Operation::Write(write))
        .unwrap_err()
        .downcast::<Error>()
        .unwrap();
    assert_eq!(error.code, ErrorCode::Conflict);
    assert_eq!(
        error.data,
        Some(serde_json::json!({"reason": "open_children"}))
    );
    error.to_string()
}

#[test]
fn work_completion_refuses_a_child_filed_after_the_preview() {
    use loopflow::lf::commands::{read::Read, write::Write};
    use loopflow_model::contract::CompletionPreview;
    use loopflow_model::id::WorkId;
    use loopflow_storage::sqlite::children::{ChildChoice, ChildPolicy};

    let home = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let _env = EnvGuard::with_home(&[], Some(home.path()));
    std::env::set_var("LF_HOME", home.path());
    let repo = TestRepo::new();
    repo.create_file(".lf/config.yaml", "default_agent: codex\n");
    repo.stage_all();
    repo.commit("Completion preview");
    let _server = Server::start(repo.path(), home.path());
    let file = |title: &str, parent: Option<&WorkId>| {
        let mut args = vec!["work", "create", title, "--json"];
        if let Some(id) = parent {
            args.extend(["--parent", id.as_str()]);
        }
        let created: Value =
            serde_json::from_str(&read(repo.path(), home.path(), &args, None)).unwrap();
        WorkId::parse(created["task"]["id"].as_str().unwrap()).unwrap()
    };
    let parent = file("Release", None);
    let first = file("Notes", Some(&parent));
    let preview = || -> CompletionPreview {
        serde_json::from_value(server_read(Read::WorkCompletion {
            work_ids: vec![parent.clone()],
            ending: loopflow_model::contract::WorkEnding::Complete,
        }))
        .unwrap()
    };
    let before = preview();
    assert_eq!(before.descendants, std::slice::from_ref(&first));
    let second = file("Announcement", Some(&parent));
    let complete = |children| Write::WorkComplete {
        work_id: parent.clone(),
        children,
    };
    assert_open_children(complete(None));
    for policy in [ChildPolicy::Rehome, ChildPolicy::Abandon] {
        assert_open_children(complete(Some(ChildChoice {
            policy,
            seen: Some(before.descendants.clone()),
        })));
    }
    let refreshed = preview();
    assert_eq!(refreshed.descendants, [first, second]);
    let answer = ChildChoice {
        policy: ChildPolicy::Rehome,
        seen: Some(refreshed.descendants),
    };
    let completed = server_write(complete(Some(answer)));
    assert_eq!(completed["children"].as_array().unwrap().len(), 2);
}

#[test]
fn work_completion_previews_abandon_despite_an_open_pr_and_rechecks_the_answer() {
    use loopflow::lf::commands::{read::Read, write::Write};
    use loopflow_model::contract::{CompletionPreview, WorkEnding};
    use loopflow_storage::execution::TaskState;
    use loopflow_storage::sqlite::children::{ChildChoice, ChildPolicy};

    let home = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let _env = EnvGuard::with_home(&[], Some(home.path()));
    std::env::set_var("LF_HOME", home.path());
    let repo = TestRepo::new();
    let fixture = register_task_with_pr(home.path(), repo.path(), "main", &repo.head_sha());
    let parent = &fixture.task;
    let store = &fixture.store.sqlite;
    let db = rusqlite::Connection::open(&fixture.database).unwrap();
    db.execute(
        "UPDATE pull_requests SET publication_requested_at=1767225500,github_number=42,
         github_url='https://example.com/pull/42' WHERE task_id=?1",
        [&parent.id],
    )
    .unwrap();
    let first = store.seed_open_child(parent, "INF-124");
    let _server = Server::start(repo.path(), home.path());
    let preview = |ending| -> CompletionPreview {
        serde_json::from_value(server_read(Read::WorkCompletion {
            work_ids: vec![parent.id.clone()],
            ending,
        }))
        .unwrap()
    };
    assert!(preview(WorkEnding::Complete).parents.is_empty());
    let before = preview(WorkEnding::Abandon);
    assert_eq!(before.parents[0].work.id, parent.id);
    assert_eq!(before.descendants, std::slice::from_ref(&first));

    let second = store.seed_open_child(parent, "INF-125");
    let abandon = |children| Write::WorkAbandon {
        work_id: parent.id.clone(),
        children,
    };
    let refusal = assert_open_children(abandon(None));
    let label = store.work_label(&parent.id).unwrap();
    for policy in ["rehome", "abandon"] {
        assert!(
            refusal.contains(&format!("lf work abandon {label} --children {policy}")),
            "{refusal}"
        );
    }
    assert_open_children(abandon(Some(ChildChoice {
        policy: ChildPolicy::Abandon,
        seen: Some(before.descendants),
    })));
    for id in [&parent.id, &first, &second] {
        assert!(!store.task_state(id).unwrap().is_terminal());
    }

    let refreshed = preview(WorkEnding::Abandon);
    assert_eq!(refreshed.descendants, [first.clone(), second.clone()]);
    let outcome = server_write(abandon(Some(ChildChoice {
        policy: ChildPolicy::Rehome,
        seen: Some(refreshed.descendants),
    })));
    assert_eq!(outcome["label"], label);
    let retained = outcome["retained"].as_str().unwrap();
    assert!(
        retained.starts_with(&format!("{label} is canceled. Cleanup failed: ")),
        "{retained}"
    );
    assert!(
        retained.contains("cannot delete the primary checkout"),
        "{retained}"
    );
    assert_eq!(store.task_state(&parent.id).unwrap(), TaskState::Abandoned);
    assert_eq!(store.open_task_child_count(&parent.id).unwrap(), 0);
    for id in [&first, &second] {
        assert!(!store.task_state(id).unwrap().is_terminal());
        assert_ne!(
            store.task(id).unwrap().unwrap().parent_task_id.as_ref(),
            Some(&parent.id)
        );
    }
}
