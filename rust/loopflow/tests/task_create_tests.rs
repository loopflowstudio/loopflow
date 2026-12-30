use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use crate::support;
use loopflow_execution::machine::client::Connection;
use loopflow_test_support::TestRepo;
use sha2::{Digest, Sha256};

struct CreationFixture {
    repo: TestRepo,
    home: tempfile::TempDir,
}

struct Service {
    child: std::process::Child,
    socket: PathBuf,
    home: PathBuf,
}

impl Service {
    fn start(fixture: &CreationFixture) -> Self {
        Self::start_command(fixture, fixture.command())
    }

    fn start_command(fixture: &CreationFixture, mut command: Command) -> Self {
        let home = fixture.home.path().canonicalize().unwrap();
        let hash = hex::encode(Sha256::digest(home.as_os_str().as_encoded_bytes()));
        // SAFETY: geteuid has no preconditions.
        let uid = unsafe { libc::geteuid() };
        let socket = PathBuf::from(format!("/tmp/lf-{uid}-{}", &hash[..16])).join("machine.sock");
        let child = command
            .args(["server", "run"])
            .stdout(Stdio::null())
            .stderr(fs::File::create(fixture.home.path().join("service.stderr")).unwrap())
            .spawn()
            .unwrap();
        let mut service = Self {
            child,
            socket,
            home,
        };
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if Connection::open_at(&service.socket).is_ok() {
                return service;
            }
            assert!(
                service.child.try_wait().unwrap().is_none(),
                "Loopflow server exited"
            );
            assert!(Instant::now() < deadline, "Loopflow server did not listen");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn connect(&self) -> Connection {
        let connection = Connection::open_at(&self.socket).unwrap();
        connection
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        connection
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        // A process still running would install its own server for this home
        // once this one stops. The terminal holder outlives its terminals.
        let deadline = Instant::now() + Duration::from_secs(30);
        while let Ok(db) = rusqlite::Connection::open(self.home.join("loopflow.db")) {
            let running: i64 = db
                .query_row(
                    "SELECT (SELECT count(*) FROM run_attempts WHERE ended_at IS NULL)
                        + (SELECT count(*) FROM primary_runs WHERE run_pid IS NOT NULL)",
                    [],
                    |row| row.get(0),
                )
                .unwrap_or(0);
            if running == 0 || Instant::now() > deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(self.socket.parent().unwrap());
    }
}

#[test]
fn task_create_answers_and_its_conversation_starts_the_graph_across_a_server_restart() {
    use loopflow::lf::commands::write::Write as Change;
    use loopflow::server::wire::Operation;
    let task = CreationFixture::new();
    task.repo.push();
    let id = uuid::Uuid::new_v4().to_string();
    let change = Change::WorkCreate {
        follows: None,
        creation_id: id.clone(),
        parent_id: task.repository_work(),
        title: None,
        request: Some("Create from the phone".into()),
        flow: Some("feature".into()),
        session_id: None,
        run: true,
    };
    let operation = || Operation::Write(change.clone());
    let service = Service::start(&task);
    let mut lost = service.connect();
    lost.send(operation()).unwrap();
    let db = rusqlite::Connection::open(task.home.path().join("loopflow.db")).unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let admitted: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM creation_receipts WHERE request_id=?1)",
                [id.as_str()],
                |row| row.get(0),
            )
            .unwrap();
        if admitted {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "Machine command was not admitted"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(lost);
    // The held conversation makes the checkout and launches the Graph; the
    // receipt stays as it was answered.
    task.wait_for_graph_start();
    let saved: serde_json::Value = serde_json::from_str(
        &db.query_row(
            "SELECT result FROM creation_receipts WHERE request_id=?1",
            [id.as_str()],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(saved["milestone"], "admitted", "{saved}");
    assert!(saved["session_id"].is_string(), "{saved}");
    task.wait_for_graphs();
    drop(service);
    let service = Service::start(&task);
    let mut connection = service.connect();
    let replay = connection.request(operation()).unwrap().result;
    assert_same_creation(&saved, &replay);
    assert!(replay.get("row").is_none());
    assert!(replay["task"].get("wave_id").is_none());
    let lookup = connection
        .request(Operation::Read(
            loopflow::lf::commands::read::Read::CreationGet {
                creation_id: id.clone(),
                work_id: None,
                machine: None,
            },
        ))
        .unwrap();
    let mut expected = saved.clone();
    let fields = expected["task"].as_object_mut().unwrap();
    for (released, current) in [
        ("linear_id", "tracker_id"),
        ("pm_snapshot_synced_at", "tracker_synced_at"),
        ("pm_writeback", "tracker_writeback"),
    ] {
        let value = fields.remove(released).expect("released receipt format");
        assert!(fields.insert(current.into(), value).is_none());
    }
    assert_eq!(lookup.result["result"], expected);
    let output = task.run(&[
        "task",
        "create",
        "Create from the phone",
        "--run",
        "--graph",
        "feature",
        "--request-id",
        &id,
        "--json",
    ]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let output: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    for field in ["graph", "session_id", "milestone"] {
        assert_eq!(output[field], replay[field]);
    }
    assert_eq!(output["task"]["id"], replay["task"]["id"]);
    assert!(output.get("work").is_none());
    assert!(output.get("row").is_none());
    let counts: (i64, i64, i64) = db
        .query_row(
            "SELECT (SELECT count(*) FROM tasks WHERE id<>repository_id),
        (SELECT count(*) FROM run_attempts),(SELECT count(*) FROM agent_sessions)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(counts, (1, 1, 1));
}

#[test]
fn task_create_answers_and_its_conversation_checks_out_without_the_network() {
    use loopflow::lf::commands::write::Write as Change;
    use loopflow::server::wire::Operation;
    let task = CreationFixture::new();
    task.repo.push();
    // Every fetch waits for the test; neither the answer nor the checkout does.
    let release = task.home.path().join("release-fetch");
    let git = task.home.path().join("bin/git");
    fs::write(
        &git,
        format!(
            "#!/bin/sh\nfor arg in \"$@\"; do [ \"$arg\" = fetch ] && while [ ! -e '{}' ]; do sleep 0.05; done; done\nexec /usr/bin/git \"$@\"\n",
            release.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&git, fs::Permissions::from_mode(0o755)).unwrap();
    let service = Service::start(&task);
    let id = uuid::Uuid::new_v4().to_string();
    let answer = service
        .connect()
        .request(Operation::Write(Change::WorkCreate {
            follows: None,
            creation_id: id.clone(),
            parent_id: task.repository_work(),
            title: None,
            request: Some("Answer before the checkout".into()),
            flow: Some("feature".into()),
            session_id: None,
            run: true,
        }))
        .unwrap()
        .result;
    assert_eq!(answer["milestone"], "admitted", "{answer}");
    assert_eq!(answer["graph"], "feature");
    let session = answer["session_id"].as_str().unwrap().to_owned();
    // The answer opens the conversation without another read.
    assert_eq!(answer["session"]["id"], session.as_str());
    assert!(!answer["session"]["open_argv"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(answer.get("row").is_none());
    let db = rusqlite::Connection::open(task.home.path().join("loopflow.db")).unwrap();
    let graphs = || -> i64 {
        db.query_row("SELECT count(*) FROM run_attempts", [], |row| row.get(0))
            .unwrap()
    };
    // The admission took up the Graph.
    assert!(db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM primary_runs WHERE task_id=?1)",
            [answer["task"]["id"].as_str().unwrap()],
            |row| row.get::<_, bool>(0),
        )
        .unwrap());

    // A repeat during setup answers the same Task and conversation.
    let repeat = task.run(&[
        "task",
        "create",
        "Answer before the checkout",
        "--run",
        "--graph",
        "feature",
        "--request-id",
        &id,
        "--json",
    ]);
    assert!(
        repeat.status.success(),
        "{}",
        String::from_utf8_lossy(&repeat.stderr)
    );
    let repeated: serde_json::Value = serde_json::from_slice(&repeat.stdout).unwrap();
    assert_eq!(repeated["task"]["id"], answer["task"]["id"]);
    assert_eq!(repeated["session_id"], session.as_str());
    assert_eq!(repeated["session"]["id"], session.as_str());

    // The conversation checks out from local refs and starts the Graph while
    // every fetch still waits.
    task.wait_for_graph_start();
    fs::write(&release, "").unwrap();
    task.wait_for_graphs();
    assert_eq!(graphs(), 1);
    let milestone: String = db
        .query_row(
            "SELECT milestone FROM creation_receipts WHERE request_id=?1",
            [id.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    // Setup is owed by the Task; the receipt only answers repeats.
    assert_eq!(milestone, "admitted");
    // A Start's report reads the server's and the conversation's steps by
    // request ID.
    let log = fs::read_to_string(task.home.path().join("logs/lf.log")).unwrap();
    let timed = |span: &str, step: &str| {
        log.lines().any(|line| {
            line.contains(&format!("request_id=\"{id}\""))
                && line.contains(&format!("{span}{{"))
                && line.contains(&format!("step=\"{step}\""))
                && line.contains("elapsed_ms=")
        })
    };
    for step in ["file_task", "hold_conversation", "read_session", "row"] {
        assert!(timed("creation_step", step), "no {step} timing:\n{log}");
    }
    for step in ["checkout", "graph"] {
        assert!(
            timed("conversation_setup", step),
            "no {step} timing:\n{log}"
        );
    }
}

#[test]
fn task_create_takes_a_prepared_checkout() {
    use std::os::unix::fs::MetadataExt;
    let task = CreationFixture::new();
    task.repo.push();
    let _service = Service::start(&task);

    // Find the managed workspace directory, then prepare the fixture with Git
    // so the test does not depend on detached checkout creation.
    let placed = task.run(&["wt", "create", "seed", "--persistent", "--json"]);
    assert!(
        placed.status.success(),
        "{}",
        String::from_utf8_lossy(&placed.stderr)
    );
    let seed: serde_json::Value = serde_json::from_slice(&placed.stdout).unwrap();
    let ready = PathBuf::from(seed["path"].as_str().unwrap()).with_file_name(".ready");
    loopflow_execution::git::git_stdout(
        task.repo.path(),
        &["worktree", "add", "--detach", ready.to_str().unwrap()],
    )
    .unwrap();
    let made = fs::metadata(&ready).unwrap().ino();

    // Cleanup sees no Task's checkout there and leaves it alone.
    // Build cleanup reads open files with lsof.
    let pruned = task
        .command()
        .args(["wt", "prune", "--all"])
        .env(
            "PATH",
            format!(
                "{}:/usr/bin:/bin:/usr/sbin",
                task.home.path().join("bin").display()
            ),
        )
        .output()
        .unwrap();
    assert!(
        pruned.status.success(),
        "{}",
        String::from_utf8_lossy(&pruned.stderr)
    );
    assert!(ready.join(".git").is_file());
    let listed = task.run(&["wt", "ls", "--json"]);
    assert!(listed.status.success());
    assert!(!String::from_utf8_lossy(&listed.stdout).contains(".ready"));

    let id = task.start("Take the prepared checkout");
    task.wait_for_graphs();
    assert_eq!(
        fs::metadata(task.checkout(&id)).unwrap().ino(),
        made,
        "the Task took the ready checkout"
    );
}

#[test]
fn a_stopped_setup_shows_on_the_task_and_a_reopened_conversation_retries_it() {
    let task = CreationFixture::new();
    task.repo.push();
    let _service = Service::start(&task);
    // Hold checkout setup open for the status read, then make Git refuse it.
    let marker = task.home.path().join("refuse-checkouts");
    let entered = task.home.path().join("checking-out");
    // Dropping the gate also unblocks the Git shim if the test panics.
    let gate = tempfile::tempdir_in(task.home.path()).unwrap();
    fs::write(&marker, "").unwrap();
    let git = task.home.path().join("bin/git");
    fs::write(
        &git,
        format!(
            "#!/bin/sh\ncase \"$*\" in *\"worktree add\"*|*\"worktree move\"*) touch '{}'; while [ -d '{}' ]; do sleep 0.05; done; [ -e '{}' ] && exit 1;; esac\nexec /usr/bin/git \"$@\"\n",
            entered.display(),
            gate.path().display(),
            marker.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&git, fs::Permissions::from_mode(0o755)).unwrap();
    let request_id = uuid::Uuid::new_v4().to_string();
    let creating = task
        .command()
        .args([
            "task",
            "create",
            "Stops at checkout",
            "--request-id",
            &request_id,
            "--run",
            "--graph",
            "feature",
            "--json",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !entered.exists() {
        assert!(Instant::now() < deadline, "setup never reached Git");
        std::thread::sleep(Duration::from_millis(50));
    }
    let id: String = rusqlite::Connection::open(task.home.path().join("loopflow.db"))
        .unwrap()
        .query_row(
            "SELECT task_id FROM creation_receipts WHERE request_id=?1",
            [&request_id],
            |row| row.get(0),
        )
        .unwrap();
    let reason = |status: Output| {
        assert!(
            status.status.success(),
            "{}",
            String::from_utf8_lossy(&status.stderr)
        );
        let status: serde_json::Value = serde_json::from_slice(&status.stdout).unwrap();
        status["reason"].as_str().unwrap().to_owned()
    };
    // While the server is in checkout setup, the Task already has its Graph.
    assert_eq!(
        reason(task.run(&["task", "status", &id, "--json"])),
        "Starting feature"
    );
    drop(gate);
    let output = creating.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(
        stderr.contains("Open its conversation after recovery: lf resume --work"),
        "{stderr}"
    );
    let answer: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(answer["task"]["id"], id);
    assert_eq!(answer["launch_error"], "Checkout failed");
    let issue = answer["task"]["identifier"].as_str().unwrap().to_owned();
    let session = answer["session_id"].as_str().unwrap().to_owned();
    let deadline = Instant::now() + Duration::from_secs(30);
    let status = loop {
        let status = task.run(&["task", "status", &issue, "--json"]);
        let text = String::from_utf8_lossy(&status.stdout).into_owned();
        if text.contains("Setup stopped: checkout failed") {
            let reason = reason(status);
            assert!(reason.starts_with("Setup stopped"), "{text}");
            assert!(
                reason.ends_with(&format!(
                    "Reopen the conversation or run `lf run {issue}` to retry."
                )),
                "{text}"
            );
            break text;
        }
        assert!(
            Instant::now() < deadline,
            "setup's stop never reached the Task: {text}\n{}",
            fs::read_to_string(task.home.path().join("logs/lf.log")).unwrap_or_default()
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(!status.contains("Starting"), "{status}");
    // With the cause gone, opening the conversation again sets the Task up.
    fs::remove_file(&marker).unwrap();
    let reopened = task.run(&["session", "resume", &session]);
    task.wait_for_graph_start();
    task.wait_for_graphs();
    let reason = reason(task.run(&["task", "status", &issue, "--json"]));
    assert!(
        !reason.contains("Setup stopped"),
        "{reason}\n{}",
        String::from_utf8_lossy(&reopened.stdout)
    );
}

#[test]
fn task_create_with_an_agent_runs_its_conversation_and_graph_on_it() {
    let task = CreationFixture::new();
    task.repo.push();
    let codex = task.home.path().join("bin/codex");
    support::install_native_codex(codex.parent().unwrap());
    fs::rename(&codex, codex.with_file_name("codex-native")).unwrap();
    fs::write(
        &codex,
        PARENTED_PROVIDER.replace("exit 99", r#"exec "$0-native" "$@""#),
    )
    .unwrap();
    fs::set_permissions(&codex, fs::Permissions::from_mode(0o755)).unwrap();
    // Every `lf` the Start causes, with the agent its environment names.
    let starts = task.home.path().join("lf-starts");
    let lf = task.home.path().join("bin/lf-recorder");
    fs::write(
        &lf,
        format!(
            "#!/bin/sh\necho \"$*|${{LF_AGENT_OVERRIDE-}}\" >> '{}'\nexec '{}' \"$@\"\n",
            starts.display(),
            env!("CARGO_BIN_EXE_lf")
        ),
    )
    .unwrap();
    fs::set_permissions(&lf, fs::Permissions::from_mode(0o755)).unwrap();
    let mut server = task.command();
    server.env("LF_BIN", &lf);
    let _service = Service::start_command(&task, server);
    let output = task
        .command()
        .args([
            "-a",
            "codex",
            "task",
            "create",
            "Run on codex",
            "--run",
            "--graph",
            "feature",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let answer: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let session = answer["session_id"].as_str().unwrap().to_owned();
    task.wait_for_graph_start();
    task.wait_for_graphs();
    let db = rusqlite::Connection::open(task.home.path().join("loopflow.db")).unwrap();
    let provider: String = db
        .query_row(
            "SELECT provider FROM agent_sessions WHERE id=?1",
            [session.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(provider, "codex");
    let parent = task.provider_parent();
    // The machine server owns the native provider launch.
    assert!(parent.contains("lf server run"), "{parent}");
    let calls = fs::read_to_string(&starts).unwrap();
    assert!(
        !calls
            .lines()
            .any(|line| line.starts_with("-i ") || line.contains("session resume")),
        "the conversation exec'd a second lf: {calls}"
    );
    let graph = calls
        .lines()
        .find(|line| {
            line.contains(&format!(
                "task run {}",
                answer["task"]["identifier"].as_str().unwrap()
            ))
        })
        .unwrap_or_else(|| panic!("no Task run: {calls}"));
    assert!(graph.contains("--agent codex"), "{calls}");
}

/// A provider stand-in that records its PID and the command line of the
/// process that started it, then fails its launch.
const PARENTED_PROVIDER: &str = "#!/bin/sh
if [ \"$1\" = --version ]; then echo fixture; exit 0; fi
echo \"$$ $(ps -o command= -p \"$PPID\")\" >> \"$HOME/provider-parents\"
exit 99
";

#[test]
fn task_create_runs_its_provider_in_the_held_session_resume() {
    let task = CreationFixture::new();
    task.repo.push();
    let _service = Service::start(&task);
    let output = task.run(&[
        "task",
        "create",
        "Run in the held conversation",
        "--run",
        "--graph",
        "feature",
        "--json",
    ]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let answer: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(answer["session_id"].is_string(), "{answer}");
    // A held provider replaces the process that launched it.
    let line = task.provider_parent();
    let (_, parent) = line.split_once(' ').unwrap();
    assert!(parent.contains("holder run"), "{line}");
    task.wait_for_graph_start();
    task.wait_for_graphs();
}

impl CreationFixture {
    /// The repository's own Work, which top-level Work is filed under.
    fn repository_work(&self) -> loopflow_model::id::WorkId {
        let store =
            loopflow_execution::store::open_sqlite(&self.home.path().join("loopflow.db")).unwrap();
        let repository = loopflow_execution::repository::location::ensure_repository(
            &store,
            self.repo.path().canonicalize().unwrap().to_str().unwrap(),
        )
        .unwrap();
        loopflow_model::id::WorkId::parse(repository.as_str()).unwrap()
    }

    /// `<pid> <parent's command line>` of the conversation's provider.
    fn provider_parent(&self) -> String {
        let parents = self.home.path().join("provider-parents");
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(line) = fs::read_to_string(&parents)
                .unwrap_or_default()
                .lines()
                .next()
            {
                return line.to_owned();
            }
            assert!(
                Instant::now() < deadline,
                "the conversation started no provider:\n{}",
                fs::read_to_string(self.home.path().join("logs/lf.log")).unwrap_or_default()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn new() -> Self {
        let fixture = Self {
            repo: TestRepo::new(),
            home: tempfile::tempdir().unwrap(),
        };
        fixture
            .repo
            .create_file(".lf/config.yaml", "agent: claude\n");
        fixture.repo.create_file(
            ".lf/graphs/feature.yaml",
            "- cmd: help task\n- breakpoint: demo\n",
        );
        fixture.repo.create_file(
            ".lf/graphs/gate.yaml",
            "- cmd: flow show absent-fixture-graph\n",
        );
        fixture.repo.stage_all();
        fixture.repo.commit("Fixture Graphs");
        fs::create_dir(fixture.home.path().join("bin")).unwrap();
        for (name, text) in [("gh", "#!/bin/sh\nexit 1\n"), ("claude", PARENTED_PROVIDER)] {
            let path = fixture.home.path().join("bin").join(name);
            fs::write(&path, text).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let output = fixture.run(&["repo", "--json"]);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        fixture
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_lf"));
        command
            .env_clear()
            .env("HOME", self.home.path())
            .env("LF_HOME", self.home.path())
            .env("LF_BIN", env!("CARGO_BIN_EXE_lf"))
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.home.path().join("bin").display()),
            )
            .env("HTTPS_PROXY", "http://127.0.0.1:1")
            .env("HTTP_PROXY", "http://127.0.0.1:1")
            .current_dir(self.repo.path())
            .stdin(Stdio::null());
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command().args(args).output().unwrap()
    }

    /// Start a new Task as Desktop does and wait for its conversation's Graph.
    fn start(&self, request: &str) -> String {
        let before: i64 = rusqlite::Connection::open(self.home.path().join("loopflow.db"))
            .unwrap()
            .query_row("SELECT count(*) FROM run_attempts", [], |row| row.get(0))
            .unwrap();
        let output = self.run(&[
            "task", "create", request, "--run", "--graph", "feature", "--json",
        ]);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let answer: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let db = rusqlite::Connection::open(self.home.path().join("loopflow.db")).unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        while db
            .query_row("SELECT count(*) FROM run_attempts", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap()
            == before
        {
            assert!(
                Instant::now() < deadline,
                "the conversation started no Graph: {}",
                fs::read_to_string(self.home.path().join("logs/lf.log")).unwrap_or_default()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        answer["task"]["id"].as_str().unwrap().to_owned()
    }

    fn checkout(&self, task: &str) -> PathBuf {
        let db = rusqlite::Connection::open(self.home.path().join("loopflow.db")).unwrap();
        let path: String = db
            .query_row(
                "SELECT path FROM workspaces WHERE work_id=?1",
                [task],
                |row| row.get(0),
            )
            .unwrap();
        PathBuf::from(path)
    }

    /// The conversation's detached Task run registers its Graph.
    fn wait_for_graph_start(&self) {
        let db = rusqlite::Connection::open(self.home.path().join("loopflow.db")).unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        while db
            .query_row("SELECT count(*) FROM run_attempts", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap()
            == 0
        {
            assert!(
                Instant::now() < deadline,
                "the conversation started no Graph"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn wait_for_graphs(&self) {
        let db = rusqlite::Connection::open(self.home.path().join("loopflow.db")).unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let active: i64 = db
                .query_row(
                    "SELECT count(*) FROM run_attempts WHERE ended_at IS NULL",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            if active == 0 {
                break;
            }
            assert!(Instant::now() < deadline, "fixture Graph did not stop");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

#[test]
fn task_create_request_recovers_lost_replies_without_repeating_start() {
    let task = CreationFixture::new();
    task.repo.push();
    let service = Service::start(&task);
    let id = uuid::Uuid::new_v4().to_string();
    let args = [
        "task",
        "create",
        "Keep this request",
        "--run",
        "--graph",
        "feature",
        "--json",
        "--request-id",
        &id,
    ];
    let first = task.run(&args);
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let receipt: serde_json::Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(receipt["milestone"], "admitted");
    assert_eq!(receipt["graph"], "feature");
    assert!(receipt["session_id"].is_string());
    let db = rusqlite::Connection::open(task.home.path().join("loopflow.db")).unwrap();
    task.wait_for_graph_start();
    task.wait_for_graphs();
    let counts = || -> (i64, i64, i64) {
        db.query_row("SELECT (SELECT count(*) FROM tasks WHERE id<>repository_id), (SELECT count(*) FROM run_attempts), (SELECT count(*) FROM agent_sessions)", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap()
    };
    let after = counts();
    let retry = task.run(&args);
    assert!(retry.status.success());
    let repeated: serde_json::Value = serde_json::from_slice(&retry.stdout).unwrap();
    assert_same_creation(&receipt, &repeated);
    assert_eq!(counts(), after);
    let mut changed = args;
    changed[2] = "A different request";
    assert!(!task.run(&changed).status.success());
    assert_eq!(counts(), after);
    // A lost launch acknowledgment must not advance an existing Graph.
    db.execute(
        "UPDATE creation_receipts SET milestone='run_requested',launch=NULL WHERE request_id=?1",
        [&id],
    )
    .unwrap();
    let retry = task.run(&args);
    assert!(!retry.status.success());
    let saved: serde_json::Value = serde_json::from_slice(&retry.stdout).unwrap();
    assert_eq!(saved["task"]["id"], receipt["task"]["id"]);
    assert_eq!(counts(), after);
    let lookup = service
        .connect()
        .request(loopflow::server::wire::Operation::Read(
            loopflow::lf::commands::read::Read::CreationGet {
                creation_id: id,
                work_id: None,
                machine: None,
            },
        ))
        .unwrap()
        .result;
    assert_eq!(lookup["disposition"], "inspect");
}

#[test]
fn task_create_request_preserves_a_filed_task_after_start_failure() {
    let task = CreationFixture::new();
    let _service = Service::start(&task);
    assert!(Command::new("git")
        .args(["push", "origin", "main"])
        .current_dir(task.repo.path())
        .output()
        .unwrap()
        .status
        .success());
    let id = uuid::Uuid::new_v4().to_string();
    let args = [
        "-b",
        "task",
        "create",
        "Fails once",
        "--run",
        "--graph",
        "gate",
        "--json",
        "--request-id",
        &id,
    ];
    let output = task.run(&args);
    assert!(
        !output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let outcome: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(outcome["milestone"], "started");
    assert_eq!(outcome["task"]["title"], "Fails once");
    let before = support::recorded_graphs(task.home.path());
    assert_eq!(
        before.len(),
        3,
        "Batch creation waits for the original run's retry limit"
    );
    assert!(before
        .iter()
        .all(|(outcome, _)| outcome.as_deref() == Some("failed")));
    let retry = task.run(&args);
    assert!(!retry.status.success());
    let repeated = serde_json::from_slice(&retry.stdout).unwrap();
    assert_same_creation(&outcome, &repeated);
    assert_eq!(support::recorded_graphs(task.home.path()), before);
}

#[test]
fn batch_creation_returns_the_original_runs_success_after_a_failed_attempt() {
    let task = CreationFixture::new();
    let _service = Service::start(&task);
    task.repo.push();
    let shim = task.home.path().join("bin/lf");
    fs::write(
        &shim,
        format!(
            r#"#!/bin/sh
if [ "$*" = 'flow show absent-fixture-graph' ]; then
  if [ -f "$LF_HOME/first-attempt" ]; then
    printf -- '- cmd: help task\n' > .lf/graphs/absent-fixture-graph.yaml
  else
    touch "$LF_HOME/first-attempt"
  fi
fi
exec {} "$@"
"#,
            shlex::try_quote(env!("CARGO_BIN_EXE_lf")).unwrap()
        ),
    )
    .unwrap();
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    let args = [
        "-b",
        "task",
        "create",
        "Recovers",
        "--run",
        "--graph",
        "gate",
        "--json",
        "--request-id",
        &id,
    ];
    let run = || {
        task.command()
            .env("LF_BIN", &shim)
            .args(args)
            .output()
            .unwrap()
    };
    let output = run();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let before = support::recorded_graphs(task.home.path());
    assert_eq!(
        before
            .iter()
            .map(|(outcome, _)| outcome.as_deref())
            .collect::<Vec<_>>(),
        [Some("failed"), Some("succeeded")]
    );
    let retry = run();
    assert!(
        retry.status.success(),
        "{}",
        String::from_utf8_lossy(&retry.stderr)
    );
    let first = serde_json::from_slice(&output.stdout).unwrap();
    let repeated = serde_json::from_slice(&retry.stdout).unwrap();
    assert_same_creation(&first, &repeated);
    assert_eq!(support::recorded_graphs(task.home.path()), before);
}

#[test]
fn task_create_without_recovery_keeps_the_existing_receipt_and_exit_status() {
    let task = CreationFixture::new();
    let _service = Service::start(&task);
    task.repo.push();
    let refused = task.run(&[
        "task",
        "create",
        "Unknown graph",
        "--run",
        "--graph",
        "absent",
        "--json",
    ]);
    assert!(!refused.status.success());
    let db = rusqlite::Connection::open(task.home.path().join("loopflow.db")).unwrap();
    let count: i64 = db
        .query_row(
            "SELECT count(*) FROM tasks WHERE id<>repository_id",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 0);

    let created = task.run(&[
        "task",
        "create",
        "Ordinary creation",
        "--run",
        "--graph",
        "feature",
        "--json",
    ]);
    assert!(
        created.status.success(),
        "{}",
        String::from_utf8_lossy(&created.stderr)
    );
    let answer: loopflow::lf::commands::task_create::WorkCreated =
        serde_json::from_slice(&created.stdout).unwrap();
    assert_eq!(answer.receipt.graph.as_deref(), Some("feature"));
    assert_ne!(
        answer.evidence.lifecycle,
        Some(loopflow_execution::durable::TaskState::Unstarted)
    );
    assert_eq!(
        answer.receipt.session.map(|session| session.id),
        answer.receipt.session_id
    );
    assert_eq!(
        answer
            .evidence
            .position
            .as_ref()
            .map(|graph| graph.name.as_str()),
        Some("feature")
    );
    task.wait_for_graphs();

    let failed = task.run(&[
        "-b",
        "task",
        "create",
        "Ordinary failure",
        "--run",
        "--graph",
        "gate",
        "--json",
    ]);
    assert!(!failed.status.success());
    let receipt: loopflow::lf::commands::task_create::WorkCreated =
        serde_json::from_slice(&failed.stdout).unwrap();
    assert_eq!(receipt.receipt.task.title, "Ordinary failure");
    assert_eq!(receipt.receipt.graph.as_deref(), Some("gate"));
}

fn assert_same_creation(first: &serde_json::Value, repeated: &serde_json::Value) {
    for field in ["graph", "session_id", "milestone"] {
        assert_eq!(first[field], repeated[field], "{field}");
    }
    assert_eq!(first["task"]["id"], repeated["task"]["id"]);
}

#[test]
fn work_tree_subscription_reads_work_created_after_admission() {
    use loopflow::lf::commands::read::Read;
    use loopflow::server::wire::Operation;

    let fixture = CreationFixture::new();
    let service = Service::start(&fixture);
    let mut client = service.connect();
    let id = client
        .subscribe(Operation::Read(Read::WorkList {
            root: None,
            depth: None,
            include_ended: false,
        }))
        .unwrap();
    let initial = client.reading(&id).unwrap().unwrap();
    assert_eq!(initial["body"]["works"][0]["title"], "My Work");

    let output = fixture.run(&["work", "create", "Atlas planning update", "--json"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let created: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    loop {
        let frame = client.reading(&id).unwrap().unwrap();
        let works = frame["body"]["works"].as_array().unwrap();
        if works.iter().any(|work| work["id"] == created["task"]["id"]) {
            assert_ne!(frame["body"]["revisions"], initial["body"]["revisions"]);
            break;
        }
    }
}

#[test]
fn work_tree_acceptance_preserves_identity_inheritance_and_local_pins() {
    let fixture = CreationFixture::new();
    fixture.repo.push();
    let run = |args: &[&str]| {
        let output = fixture.run(args);
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    };
    let json = |args: &[&str]| -> serde_json::Value { serde_json::from_slice(&run(args)).unwrap() };
    let platform = json(&["work", "create", "--name", "platform", "--json"]);
    assert_eq!(platform["task"]["status"], "unstarted");
    let area = json(&["work", "status", "platform", "--json"]);
    let saved_area = json(&["work", "show", "platform", "--json"]);
    assert_eq!(saved_area["work"]["id"], area["task"]["id"]);
    assert_eq!(saved_area["work"]["parent_id"], area["task"]["parent_id"]);
    assert_eq!(area["parent"]["id"], platform["task"]["parent_id"]);
    let root = json(&[
        "work",
        "status",
        area["parent"]["id"].as_str().unwrap(),
        "--json",
    ]);
    assert_eq!(root["parent"]["title"], "My Work");
    assert_eq!(root["parent"]["id"], root["task"]["parent_id"]);
    assert!(root["parent"]["parent_id"].is_null());
    assert!(root["parent"]["lifecycle"].is_null());
    let twin = fixture.run(&["work", "create", "--name", "Platform"]);
    assert!(!twin.status.success());
    let error = String::from_utf8_lossy(&twin.stderr);
    assert!(
        error.contains("Work platform already uses this name"),
        "{error}"
    );
    run(&["--work", "platform", "config", "set", "agent", "codex"]);
    run(&[
        "memory",
        "add",
        "--work",
        "platform",
        "Transport stays independent of SSH",
    ]);
    let sync = json(&[
        "work",
        "create",
        "Sync stability",
        "--parent",
        "platform",
        "--name",
        "sync",
        "--json",
    ]);
    assert_eq!(sync["task"]["title"], "Sync stability");
    let parent = json(&[
        "work",
        "create",
        "Unify Work tree",
        "--parent",
        "platform/sync",
        "--json",
    ]);
    let parent_id = parent["task"]["id"].as_str().unwrap();
    let uuid = uuid::Uuid::parse_str(parent_id).unwrap();
    assert_eq!(uuid.to_string(), parent_id);
    let compact = uuid.simple().to_string();
    assert_eq!(
        json(&["work", "show", &compact[..12], "--json"])["work"]["id"],
        parent_id
    );
    let inventory = json(&["work", "list", "--work", "platform/sync", "--json"]);
    let filed = inventory
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["task"]["id"] == parent_id)
        .unwrap();
    let status = json(&["work", "status", parent_id, "--json"]);
    assert_eq!(parent["task"], status["task"]);
    assert!(status["task"].get("state").is_none());
    for (field, value) in parent["task"].as_object().unwrap() {
        assert_eq!(&filed["task"][field], value, "{field}");
    }
    assert_eq!(filed["task"]["parent_id"], sync["task"]["id"]);
    run(&["--work", parent_id, "config", "set", "graph", "code"]);
    let child = json(&[
        "task",
        "create",
        "Nearest linked ancestor",
        "--parent",
        parent_id,
        "--json",
    ]);
    let child_id = child["task"]["id"].as_str().unwrap();
    assert_eq!(child["task"]["parent_id"], parent_id);
    assert_eq!(child["parent"]["id"], parent_id);
    assert!(child.get("work").is_none());
    let explain = json(&["--work", child_id, "config", "explain", "graph", "--json"]);
    assert_eq!(explain["value"], "code");
    let notes = json(&["memory", "list", "--work", child_id, "--json"]);
    assert_eq!(
        notes["entries"][0]["body"],
        "Transport stays independent of SSH"
    );
    run(&["work", "update", parent_id, "--name", "loose"]);
    let desktop =
        crate::support::plan_list(fixture.home.path(), fixture.repo.path(), None, None, true);
    let tasks = desktop["tasks"]["items"].as_array().unwrap();
    for id in [parent_id, child_id] {
        let row = tasks.iter().find(|row| row["task"]["id"] == id).unwrap();
        assert_eq!(row["task"]["area_id"], sync["task"]["id"]);
        assert_eq!(
            row["section"],
            if id == parent_id { "area" } else { "backlog" }
        );
    }
    run(&["work", "update", parent_id, "--name", "none"]);
    run(&["work", "checkout", parent_id]);
    let db = rusqlite::Connection::open(fixture.home.path().join("loopflow.db")).unwrap();
    db.execute(
        "INSERT INTO work_links(id,repo_id,work_id,domain,provider,external_kind,external_id,
                                external_identifier,created_at,updated_at)
         SELECT 'project-link',repository_id,id,'tracker','linear','project','external-project',
                'platform-roadmap',1,1 FROM tasks WHERE id=?1",
        [platform["task"]["id"].as_str().unwrap()],
    )
    .unwrap();
    db.execute(
        "INSERT INTO runs(task_id,graph,step,updated_at) VALUES(?1,?2,'start',1)",
        rusqlite::params![parent_id, r#"{"name":"feature","steps":[]}"#],
    )
    .unwrap();
    db.execute(
        "UPDATE tasks SET planning_pull_request=?2 WHERE id=?1",
        rusqlite::params![
            parent_id,
            r#"{"number":42,"url":"https://example.test/pull/42","phase":"open","merged_at":null}"#
        ],
    )
    .unwrap();
    let before = json(&["work", "status", parent_id, "--json"]);
    let checkout = before["worktree"].as_str().unwrap();
    assert!(before["branch"].is_string());
    assert!(before["graph"].is_object());
    assert_eq!(before["pr"]["number"], 42);
    assert_eq!(before["parent"]["id"], sync["task"]["id"]);
    assert_eq!(before["lifecycle"], "idle");
    run(&["work", "create", "--name", "sync"]);
    let relative = fixture
        .command()
        .current_dir(checkout)
        .args(["work", "status", "sync", "--json"])
        .output()
        .unwrap();
    assert!(
        relative.status.success(),
        "{}",
        String::from_utf8_lossy(&relative.stderr)
    );
    let relative: serde_json::Value = serde_json::from_slice(&relative.stdout).unwrap();
    assert_eq!(relative["task"]["id"], sync["task"]["id"]);
    let saved = json(&[
        "memory",
        "add",
        "--work",
        parent_id,
        "Keep retries bounded.",
        "--json",
    ]);
    let note = saved["id"].as_str().unwrap();
    run(&["work", "update", parent_id, "--name", "work-tree"]);
    run(&[
        "work",
        "update",
        "work-tree",
        "--description",
        "A saved brief",
    ]);
    run(&["work", "attend", "work-tree"]);
    let detail = json(&["work", "pane", "work-tree", "--json"]);
    assert_eq!(detail["task"]["description"], "A saved brief");
    assert_eq!(detail["row"]["task"]["area_id"], sync["task"]["id"]);
    assert_eq!(detail["row"]["task"]["short_name"], "work-tree");
    assert_eq!(detail["row"]["task"]["pinned"], true);
    assert_eq!(detail["row"]["task"]["parent_id"], sync["task"]["id"]);
    assert!(detail["task"].get("wave_id").is_none());
    assert!(detail["row"]["task"].get("project_id").is_none());
    assert_eq!(detail["links"], detail["row"]["task"]["links"]);
    assert_eq!(detail["links"][0]["work_id"], platform["task"]["id"]);
    assert_eq!(detail["links"][0]["external_id"], "external-project");
    let child_detail = json(&["work", "pane", child_id, "--json"]);
    assert_eq!(child_detail["row"]["task"]["parent_id"], parent_id);
    assert_eq!(child_detail["row"]["task"]["area_id"], sync["task"]["id"]);
    assert_eq!(child_detail["row"]["task"]["rank_area_id"], parent_id);
    assert_eq!(child_detail["links"], detail["links"]);
    let desktop =
        crate::support::plan_list(fixture.home.path(), fixture.repo.path(), None, None, true);
    let inventory = desktop["tasks"]["items"].as_array().unwrap();
    assert!(inventory
        .iter()
        .any(|row| { row["task"]["id"] == parent_id && row["section"] == "working" }));
    run(&["work", "unattend", "work-tree"]);
    let inherited = json(&["memory", "list", "--work", child_id, "--json"]);
    assert_eq!(inherited["selected"], child_id);
    let entry = &inherited["entries"][0];
    assert_eq!(entry["owner"], parent_id);
    assert_eq!(entry["owner_name"], "platform/sync/work-tree");
    assert_eq!(entry["id"], note);
    assert_eq!(json(&["memory", "show", note, "--json"]), *entry);

    run(&["memory", "promote", note]);
    let shown = json(&["memory", "show", note, "--json"]);
    assert_eq!(shown["id"], note);
    assert_eq!(shown["owner"], sync["task"]["id"]);
    assert_eq!(shown["owner_name"], "platform/sync");
    run(&["memory", "retire", note]);
    let current = json(&["work", "status", "work-tree", "--json"]);
    assert_eq!(current["task"]["id"], parent_id);
    assert_eq!(current["children"][0]["id"], child_id);
    for fact in ["worktree", "branch", "graph", "parent"] {
        assert_eq!(current[fact], before[fact], "{fact}");
    }
    let rendered = String::from_utf8(run(&["work", "show", "work-tree"])).unwrap();
    assert!(rendered.contains(checkout), "{rendered}");
    assert!(rendered.contains("A saved brief"), "{rendered}");
    assert_eq!(current["pr"], before["pr"]);
    let scoped = json(&[
        "work",
        "list",
        "--work",
        "platform/sync",
        "--state",
        "stopped",
        "--json",
    ]);
    let rows = scoped.as_array().unwrap();
    assert_eq!(rows.len(), 1, "{scoped}");
    assert_eq!(rows[0]["task"]["id"], parent_id);
    assert_eq!(rows[0]["lifecycle"], "stopped");
    assert_eq!(rows[0]["section"], "working");

    run(&["work", "update", "work-tree", "--name", "none"]);
    let cleared = json(&["work", "status", parent_id, "--json"]);
    assert!(cleared["task"]["short_name"].is_null());
    assert_eq!(cleared["worktree"], checkout);
    assert!(!fixture
        .run(&["work", "status", "work-tree", "--json"])
        .status
        .success());
    run(&["work", "update", parent_id, "--name", "work-tree"]);
    let area_link = run(&[
        "open",
        "--work",
        "platform/sync",
        "--link",
        "--format",
        "markdown",
    ]);
    assert_eq!(
        area_link,
        run(&[
            "open",
            "--work",
            sync["task"]["id"].as_str().unwrap(),
            "--link",
            "--format",
            "markdown"
        ])
    );
    assert_eq!(
        run(&[
            "open",
            "--work",
            "platform/sync/work-tree",
            "--link",
            "--format",
            "markdown"
        ]),
        run(&["open", "--work", parent_id, "--link", "--format", "markdown"])
    );
    let local = fixture
        .command()
        .current_dir(checkout)
        .args(["memory", "list", "--work", "sync", "--json"])
        .output()
        .unwrap();
    assert!(
        local.status.success(),
        "{}",
        String::from_utf8_lossy(&local.stderr)
    );
    let local: serde_json::Value = serde_json::from_slice(&local.stdout).unwrap();
    assert_eq!(
        local["entries"][0]["body"],
        "Transport stays independent of SSH"
    );
    let drift = fixture.run(&["work", "move", child_id, "--wave", "platform"]);
    assert!(!drift.status.success());
    run(&["work", "update", child_id, "--parent", "platform"]);
    assert_eq!(
        json(&["work", "status", child_id, "--json"])["parent"]["id"],
        platform["task"]["id"]
    );
    run(&["work", "update", child_id, "--parent", parent_id]);
    assert_eq!(
        json(&["work", "status", child_id, "--json"])["parent"]["id"],
        parent_id
    );
    run(&["work", "attend", "platform/sync"]);
    let pinned = json(&[
        "work",
        "list",
        "--named",
        "--attended",
        "--state",
        "unstarted",
        "--json",
    ]);
    assert_eq!(pinned[0]["task"]["short_name"], "sync");
    assert_eq!(pinned[0]["section"], "area");
    assert_eq!(pinned.as_array().unwrap().len(), 1);
    run(&["work", "unattend", "platform/sync"]);
    assert_eq!(
        json(&["work", "list", "--attended", "--json"]),
        serde_json::json!([])
    );
    assert!(!fixture.run(&["work", "list", "--tree"]).status.success());
    let failed = fixture.run(&["work", "complete", "platform"]);
    assert!(!failed.status.success());
    let refusal = String::from_utf8_lossy(&failed.stderr);
    assert!(refusal.contains("platform has 1 open child"), "{refusal}");
    assert!(
        refusal.contains("lf work complete platform --children rehome"),
        "{refusal}"
    );
    let retired = json(&[
        "work",
        "abandon",
        "platform/sync",
        "--children",
        "rehome",
        "--reason",
        "Fold into platform",
        "--json",
    ]);
    assert_eq!(retired["task"]["id"], sync["task"]["id"]);
    assert_eq!(retired["task"]["status"], "canceled");
    assert!(retired["task"]["ended_at"].is_number());
    assert_eq!(retired["task"]["end_reason"], "Fold into platform");
    let moved = json(&["work", "status", "platform/work-tree", "--json"]);
    assert_eq!(moved["task"]["id"], parent_id);
    assert_eq!(moved["task"]["parent_id"], platform["task"]["id"]);
    assert_eq!(moved["children"][0]["id"], child_id);
    // Ending frees a name, so receipts print the address the Work had while open.
    let receipt = String::from_utf8(run(&[
        "work",
        "complete",
        "platform",
        "--children",
        "rehome",
    ]))
    .unwrap();
    assert!(receipt.starts_with("platform done\n"), "{receipt}");
    let completed = json(&[
        "work",
        "status",
        platform["task"]["id"].as_str().unwrap(),
        "--json",
    ]);
    assert_eq!(completed["task"]["status"], "completed");
    let moved = json(&["work", "status", "work-tree", "--json"]);
    assert_eq!(moved["task"]["id"], parent_id);
    assert_eq!(moved["task"]["parent_id"], platform["task"]["parent_id"]);
    assert_eq!(moved["children"][0]["id"], child_id);
    let closed = json(&[
        "work", "list", "--closed", "--named", "--state", "done", "--json",
    ]);
    assert_eq!(closed["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(closed["tasks"][0]["task"]["id"], platform["task"]["id"]);
    let legacy = json(&[
        "work",
        "closed-tasks",
        platform["task"]["id"].as_str().unwrap(),
        "--json",
    ]);
    assert!(
        legacy["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["task"]["id"] == platform["task"]["id"]),
        "closed Work missing from {legacy}"
    );

    let ended = json(&["work", "create", "--name", "scratch-a", "--json"]);
    let remaining = json(&[
        "work",
        "create",
        "Under A",
        "--parent",
        "scratch-a",
        "--json",
    ]);
    let id = remaining["task"]["id"].as_str().unwrap();
    let refused = fixture.run(&["work", "abandon", "scratch-a"]);
    assert!(!refused.status.success());
    run(&["work", "abandon", id]);
    let receipt = String::from_utf8(run(&["work", "abandon", "scratch-a"])).unwrap();
    assert!(receipt.starts_with("scratch-a: canceled"), "{receipt}");
    let retained = json(&["work", "status", id, "--json"]);
    assert_eq!(retained["parent"]["id"], ended["task"]["id"]);
    run(&["work", "reopen", "scratch-a"]);
    let reopened = json(&["work", "status", "scratch-a", "--json"]);
    assert_eq!(reopened["task"]["id"], ended["task"]["id"]);
    assert!(reopened["task"]["ended_at"].is_null());
    run(&["work", "abandon", "scratch-a"]);
    let newer = json(&["work", "create", "--name", "scratch-a", "--json"]);
    assert_eq!(
        json(&["work", "status", "scratch-a", "--json"])["task"],
        newer["task"]
    );
    run(&["work", "abandon", "scratch-a"]);
    let collision = fixture.run(&["work", "reopen", "scratch-a"]);
    assert!(!collision.status.success());
    let collision = String::from_utf8_lossy(&collision.stderr);
    for id in [&newer["task"]["id"], &ended["task"]["id"]] {
        assert!(collision.contains(id.as_str().unwrap()), "{collision}");
    }
    let unnamed = json(&["work", "create", "To retire", "--json"]);
    let unnamed = unnamed["task"]["id"].as_str().unwrap();
    let lifted = json(&["work", "create", "To lift", "--parent", unnamed, "--json"]);
    let refused = fixture.run(&["work", "abandon", unnamed]);
    assert!(!refused.status.success());
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("open child"),
        "{refused:?}"
    );
    run(&["work", "abandon", unnamed, "--children", "rehome"]);
    let lifted = json(&[
        "work",
        "status",
        lifted["task"]["id"].as_str().unwrap(),
        "--json",
    ]);
    assert_eq!(lifted["task"]["parent_id"], platform["task"]["parent_id"]);
    let unconfigured = fixture.run(&["work", "link", "add", "work-tree", "linear:project"]);
    assert!(!unconfigured.status.success());
    assert!(String::from_utf8_lossy(&unconfigured.stderr).contains("configure Linear"));
    assert!(
        loopflow_execution::git::git_stdout(fixture.repo.path(), &["status", "--porcelain"])
            .unwrap()
            .is_empty()
    );
    let violations: i64 = db
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(violations, 0);
}

#[test]
fn busy_server_returns_the_saved_work_and_reopen_command_without_installing() {
    use loopflow::lf::commands::write::Write;
    use loopflow::server::wire::Operation;
    use loopflow_execution::machine::wire::MAX_CONNECTIONS;

    let task = CreationFixture::new();
    let parent_id = task.repository_work();
    let service = Service::start(&task);
    let mut clients: Vec<_> = (0..MAX_CONNECTIONS).map(|_| service.connect()).collect();
    let status = loopflow_execution::machine::client::status_at(&service.socket);
    assert!(status.ready);
    let create = Write::WorkCreate {
        follows: None,
        creation_id: uuid::Uuid::new_v4().to_string(),
        parent_id,
        title: None,
        request: Some("Saved on the server".into()),
        flow: Some("feature".into()),
        session_id: None,
        run: true,
    };
    let mut submit = || {
        clients[0]
            .request(Operation::Write(create.clone()))
            .unwrap()
            .result
    };
    let saved = submit();
    assert!(saved["session_id"].is_string(), "{saved}");
    assert!(
        saved["launch_error"]
            .as_str()
            .unwrap()
            .contains("connections"),
        "{saved}"
    );
    let replay = submit();
    assert_same_creation(&saved, &replay);
    assert_eq!(replay["launch_error"], serde_json::Value::Null);

    let selected = task.home.path().join("selected");
    let marker = task.home.path().join("installed");
    fs::write(
        &selected,
        format!("#!/bin/sh\ntouch '{}'\nexit 1\n", marker.display()),
    )
    .unwrap();
    fs::set_permissions(&selected, fs::Permissions::from_mode(0o755)).unwrap();
    let output = task
        .command()
        .env("LF_BIN", &selected)
        .args([
            "work",
            "create",
            "Saved from CLI",
            "--run",
            "--graph",
            "feature",
            "--json",
        ])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(!marker.exists(), "{stderr}");
    let answer: loopflow::lf::commands::task_create::WorkCreated =
        serde_json::from_slice(&output.stdout).unwrap_or_else(|e| panic!("{e}: {stderr}"));
    let receipt = answer.receipt;
    assert_eq!(receipt.task.title, "Saved from CLI");
    assert!(
        receipt.launch_error.unwrap().contains("connections"),
        "{stderr}"
    );
    assert!(
        stderr.contains(&format!("lf resume --work {}", receipt.task.identifier)),
        "{stderr}"
    );
    assert_eq!(
        loopflow_execution::machine::client::status_at(&service.socket).instance,
        status.instance
    );
}

#[test]
fn stopped_server_prints_the_saved_work_before_the_launch_error() {
    let task = CreationFixture::new();
    let output = task
        .command()
        .env("LF_BIN", "/usr/bin/false")
        .args([
            "work",
            "create",
            "Saved locally",
            "--run",
            "--graph",
            "feature",
        ])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stdout}");
    let (identifier, _) = stdout
        .split_once(" · Saved locally")
        .unwrap_or_else(|| panic!("{stdout} {stderr}"));
    assert!(
        stderr.contains("Loopflow server is not running"),
        "{stderr}"
    );
    assert!(
        stderr.contains(&format!("lf resume --work {identifier}")),
        "{stderr}"
    );
}

#[test]
fn batch_launch_failure_prints_the_filed_work() {
    let task = CreationFixture::new();
    let output = task
        .command()
        .env("LF_BIN", "/usr/bin/false")
        .args([
            "-b",
            "work",
            "create",
            "Saved before batch",
            "--run",
            "--graph",
            "gate",
        ])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains(" · Saved before batch"),
        "{stdout} {}",
        String::from_utf8_lossy(&output.stderr)
    );
}
