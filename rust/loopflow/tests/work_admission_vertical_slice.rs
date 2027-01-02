//! Exercise admission across real CLI and server processes with a private Machine.

mod isolated_lf;
mod support;

use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write as _};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

use isolated_lf::{isolated_read as read, Server};
use loopflow::lf::commands::{read::Read, write::Write};
use loopflow::server::wire::{Operation, REVISION};
use loopflow_execution::engine::{Error, ErrorCode};
use loopflow_execution::machine::client::Connection;
use loopflow_model::contract::{FlowSelector, RunAdmitResult, RunState, WorkDetail};
use loopflow_test_support::TestRepo;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

fn json_cli(repo: &Path, home: &Path, args: &[&str]) -> Value {
    serde_json::from_str(&read(repo, home, args, None)).unwrap()
}

#[track_caller]
fn wait_for<T>(mut read: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(value) = read() {
            return value;
        }
        assert!(
            Instant::now() < deadline,
            "Machine did not settle the admission"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn change(work: &str, id: &str, from: Option<&str>) -> Write {
    Write::RunAdmit(loopflow_model::contract::RunAdmitRequest {
        creation_id: id.to_owned(),
        work_id: loopflow_model::id::WorkId::parse(work).unwrap(),
        machine: None,
        flow: Some(FlowSelector::Named {
            name: "proof".into(),
        }),
        from: from.map(str::to_owned),
        agent: None,
        approve: false,
    })
}

#[test]
fn machine_preference_explains_the_inherited_destination_by_id() {
    let home = tempfile::tempdir().unwrap();
    let repo = TestRepo::new();
    let read = |args: &[&str]| json_cli(repo.path(), home.path(), args);
    fs::write(
        home.path().join("config.yaml"),
        "machines:\n  devbox:\n    id: home_example\n",
    )
    .unwrap();
    let parent = read(&["work", "create", "--name", "infra", "--json"]);
    read(&[
        "work", "create", "--parent", "infra", "--name", "cron", "--json",
    ]);
    let explain = || {
        read(&[
            "--work",
            "infra/cron",
            "config",
            "explain",
            "machine.tasks",
            "--json",
        ])
    };
    assert_eq!(explain()["value"], Value::Null);
    read(&[
        "--work",
        "infra",
        "config",
        "set",
        "machine.tasks",
        "devbox",
        "--json",
    ]);
    let explanation = explain();
    assert_eq!(explanation["value"], "home_example");
    assert!(
        explanation["layers"].as_array().unwrap().contains(&json!({
            "source": {"kind": "work_setting", "work_id": parent["task"]["id"]},
            "value": {"kind": "set", "value": "devbox"},
        })),
        "{explanation}"
    );
}

#[test]
fn served_work_show_matches_the_cli_without_local_history() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let home = home.path().canonicalize().unwrap();
    std::env::set_var("LF_HOME", &home);
    support::seed_store(&home);
    let repo = TestRepo::new();
    let path = repo.path();
    let created = json_cli(
        path,
        &home,
        &[
            "work",
            "create",
            "--title",
            "Read the plan",
            "--description",
            "No checkout",
            "--json",
        ],
    );
    let work = created["task"]["id"].as_str().unwrap();
    let history = home.join("history.db");
    assert!(!history.exists(), "creating Work must leave history absent");
    let cli = read(path, &home, &["work", "show", work, "--json"], None);
    assert!(!history.exists(), "reading Work must not create history");
    for args in [
        &["work", "ls", "--json"][..],
        &["work", "status", work, "--json"],
        &["work", "sync-status", "--json"],
        &["work", "closed-tasks", work, "--json"],
        &["work", "link", "ls", work, "--json"],
    ] {
        json_cli(path, &home, args);
        assert!(!history.exists(), "{args:?} created history");
    }
    let _server = Server::start(path, &home);
    let mut peer = Connection::open().unwrap();
    let operation = |work: &str| {
        Operation::Read(Read::WorkShow {
            work_id: loopflow_model::id::WorkId::parse(work).unwrap(),
        })
    };
    let served = peer.request(operation(work)).unwrap().result;
    assert!(!history.exists(), "served work.show created history");
    assert_eq!(cli.strip_suffix('\n').unwrap(), served.to_string());
    let detail: WorkDetail = serde_json::from_value(served.clone()).unwrap();
    assert_eq!(detail.work.id.as_str(), work);
    assert_eq!(detail.lineage.len(), 3);
    assert_eq!(
        detail.lineage[0].id,
        loopflow_model::id::WorkId::personal_root()
    );
    assert!(detail.lineage[1].repository.is_some());
    assert_eq!(detail.lineage.last(), Some(&detail.work));
    assert_eq!(detail.brief, "No checkout");
    assert!(detail.execution.is_none());
    let [machine] = served["spend"]["machines"].as_array().unwrap().as_slice() else {
        panic!("one answering Machine");
    };
    assert_eq!(machine["completeness"], "unavailable");
    assert_eq!(machine.get("synced_at"), Some(&Value::Null));
    assert_eq!(
        machine["usage"],
        json!({
            "input_tokens": null,
            "cached_input_tokens": null,
            "output_tokens": null,
            "cost_usd": null
        })
    );
    std::os::unix::fs::symlink(home.join("missing/history.db"), &history).unwrap();
    assert_eq!(peer.request(operation(work)).unwrap().result, served);
    let error = peer
        .request(operation("task_00000000000040008000000000000000"))
        .unwrap_err();
    assert_eq!(
        error.downcast_ref::<Error>().unwrap().code,
        ErrorCode::NotFound
    );
    let missing = isolated_lf::isolated_lf(path, &home, &["work", "show", "missing", "--json"])
        .wait_with_output()
        .unwrap();
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("Work \"missing\" was not found"));
}

#[test]
fn work_attend_unattend_and_spend_use_the_saved_machine_facts() {
    let home = tempfile::tempdir().unwrap();
    let repo = TestRepo::new();
    let path = repo.path();
    let home = home.path();
    support::seed_store(home);
    let created = json_cli(
        path,
        home,
        &[
            "work",
            "create",
            "--name",
            "viewer",
            "--description",
            "Check the local receipt",
            "--json",
        ],
    );
    let id = &created["task"]["id"];
    let show = || json_cli(path, home, &["work", "show", "viewer", "--json"]);
    let detail = show();
    assert_eq!(&detail["work"]["id"], id);
    let watched = json_cli(
        path,
        home,
        &["work", "show", "viewer", "--json", "--subscribe"],
    );
    assert_eq!(watched["body"], detail);

    let state = || json_cli(path, home, &["machine", "state", "--json"]);
    let open = || json_cli(path, home, &["work", "attend", "viewer", "--json"]);
    let opened = open();
    assert_eq!(opened["attended"], true);
    assert_eq!(show()["execution"], opened);
    assert_eq!(opened["status"], "idle");
    assert_eq!(open(), opened);
    assert!(state()["machines"][0]["reading"]["value"]["works"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["work_id"] == *id && entry["attended"] == true));
    assert_eq!(
        json_cli(path, home, &["work", "ls", "--attended", "--json"])[0]["task"]["id"],
        *id,
    );
    let rendered = read(path, home, &["work", "show", "viewer"], None);
    assert!(rendered.contains("viewer · viewer"), "{rendered}");
    assert!(
        rendered.contains("Attending here with nothing running."),
        "{rendered}"
    );
    let closed = json_cli(path, home, &["work", "unattend", "viewer", "--json"]);
    assert_eq!(closed["attended"], false);
    assert_eq!(show().get("execution"), Some(&Value::Null));
    assert_eq!(closed["status"], "idle");
    assert!(state()["machines"][0]["reading"]["value"]["works"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| entry["work_id"] != *id));
}

#[test]
fn run_admission_recovers_a_dropped_reply_across_cli_and_server() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let home = home.path().canonicalize().unwrap();
    std::env::set_var("LF_HOME", &home);
    support::seed_store(&home);
    let repo = TestRepo::new();
    repo.create_file(
        ".lf/graphs/proof.yaml",
        "- cmd: flow show proof\n- breakpoint: review\n- breakpoint: second\n",
    );
    repo.stage_all();
    repo.commit("A Graph which runs one command then waits");
    repo.push();
    let path = repo.path();
    let created = json_cli(
        path,
        &home,
        &["work", "create", "Vertical slice proof", "--json"],
    );
    let work = created["task"]["id"]
        .as_str()
        .expect("work create returned its Task");
    let db = rusqlite::Connection::open(home.join("loopflow.db")).unwrap();
    let count = |table: &str| -> i64 {
        db.query_row(
            &format!("SELECT count(*) FROM {table} WHERE task_id=?1"),
            [work],
            |r| r.get(0),
        )
        .unwrap()
    };
    let count_workspaces = || -> i64 {
        db.query_row(
            "SELECT count(*) FROM workspaces WHERE work_id=?1",
            [work],
            |r| r.get(0),
        )
        .unwrap()
    };
    let wait_for_breakpoint = |work: &str, step: &str| {
        wait_for(|| {
            db.query_row(
                "SELECT EXISTS(SELECT 1 FROM primary_runs
                  WHERE task_id=?1 AND step=?2 AND checkpoint IS NOT NULL)",
                [work, step],
                |r| r.get::<_, bool>(0),
            )
            .unwrap()
            .then_some(())
        });
    };
    assert_eq!(count_workspaces(), 0);
    // Hold Git placement using the production lease. The Run can commit
    // its reservation, but cannot make the worktree before we kill it.
    let preview = json_cli(
        path,
        &home,
        &["--explain", "work", "checkout", work, "--json"],
    );
    let checkout = Path::new(
        preview["action"]["path"]
            .as_str()
            .expect("checkout proposal"),
    );
    let locks = path.join(".git/loopflow/worktree-locks");
    fs::create_dir_all(&locks).unwrap();
    let digest = hex::encode(Sha256::digest(checkout.as_os_str().as_encoded_bytes()));
    let lease = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(locks.join(format!("{digest}.lock")))
        .unwrap();
    fs2::FileExt::lock_exclusive(&lease).unwrap();
    let server = Server::start(path, &home);
    let original = change(work, "req-1", None);
    let socket = UnixStream::connect(&server.socket).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut peer = BufReader::new(socket);
    writeln!(
        peer.get_mut(),
        "{}",
        json!({
            "type":"hello","revision":REVISION,"min_revision":REVISION,
            "client":{"kind":"test","platform":"test","name":"lost","version":"0"}
        })
    )
    .unwrap();
    let mut welcome = String::new();
    peer.read_line(&mut welcome).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&welcome).unwrap()["type"],
        "welcome"
    );
    // The envelope cannot supply a second durable identity, even when it
    // matches the operation. The same connection can submit the valid request.
    let mut message = json!({
        "type":"request","id":"admit",
        "idempotency_key":"req-1","operation":original
    });
    writeln!(peer.get_mut(), "{message}").unwrap();
    let mut refusal = String::new();
    peer.read_line(&mut refusal).unwrap();
    let refusal: Value = serde_json::from_str(&refusal).unwrap();
    assert_eq!(refusal["id"], "admit");
    assert_eq!(refusal["code"], "invalid");
    assert!(refusal["sentence"]
        .as_str()
        .unwrap()
        .contains("takes no idempotency_key"));
    let admissions: i64 = db
        .query_row(
            "SELECT count(*) FROM creation_receipts WHERE kind='run.admit'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(admissions, 0);
    assert_eq!(count("runs"), 0);
    assert_eq!(count_workspaces(), 0);
    message["idempotency_key"] = Value::Null;
    writeln!(peer.get_mut(), "{message}").unwrap();
    // Wait for the commit without reading the reply (or any later frame).
    let (workspace_id, run_id, graph_pid): (String, String, i32) = wait_for(|| {
        db.query_row(
            "SELECT json_extract(r.result,'$.workspace_id'),json_extract(r.result,'$.run_id'),a.pid
                      FROM creation_receipts r JOIN primary_runs g ON g.task_id=r.task_id
                      JOIN run_attempts a ON a.lf_process_id=g.lf_process_id
                      WHERE r.request_id='req-1' AND r.milestone='admitted'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .ok()
    });
    assert_eq!(count_workspaces(), 1);
    assert!(!checkout.exists(), "Git placement is still held");
    drop(peer);
    // The PID is the private Machine's own admitted Graph process.
    assert!(graph_pid > 1);
    // SAFETY: `graph_pid` is a positive child PID owned by this test's private Machine.
    assert_eq!(unsafe { libc::kill(graph_pid, libc::SIGKILL) }, 0);
    wait_for(|| {
        // SAFETY: signal 0 only probes whether the child PID is still alive.
        (unsafe { libc::kill(graph_pid, 0) } == -1).then_some(())
    });
    drop(lease);
    let cli: RunAdmitResult = serde_json::from_value(json_cli(
        path,
        &home,
        &[
            "work",
            "admit",
            work,
            "proof",
            "--request-id",
            "req-1",
            "--json",
        ],
    ))
    .unwrap();
    assert_eq!(cli.workspace.id.as_str(), workspace_id);
    assert_eq!(cli.run_id.as_str(), run_id);
    assert_eq!(cli.workspace.primary_run_id.as_ref(), Some(&cli.run_id));
    assert_eq!(Path::new(&cli.workspace.path), checkout);
    assert!(checkout.join(".git").is_file());
    // Both processes claimed the same Run. Only the replacement starts steps.
    assert_eq!(count("run_attempts"), 2);
    let abandoned: bool = db
        .query_row(
            "SELECT ended_at IS NOT NULL AND exit_code IS NULL AND error IS NULL
            AND NOT EXISTS(SELECT 1 FROM run_steps s WHERE s.graph_lf_process_id=a.lf_process_id)
         FROM run_attempts a WHERE run_id=?1 ORDER BY rowid LIMIT 1",
            [&run_id],
            |row| row.get(0),
        )
        .unwrap();
    assert!(abandoned);
    assert_eq!(count_workspaces(), 1);
    assert_eq!(count("primary_runs"), 1);
    wait_for_breakpoint(work, "review");
    let legacy: (i64, i64, i64) = db
        .query_row(
            "SELECT (SELECT count(*) FROM task_graphs),
                (SELECT count(*) FROM graph_processes), (SELECT count(*) FROM graph_process_steps)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(legacy, (0, 0, 0));

    // A new server still finds the same admission via the operation's ID.
    drop(server);
    let _server = Server::start(path, &home);
    let mut peer = Connection::open().unwrap();
    let answer = |peer: &mut Connection| -> RunAdmitResult {
        serde_json::from_value(
            peer.request(Operation::Write(original.clone()))
                .unwrap()
                .result,
        )
        .unwrap()
    };
    let served = answer(&mut peer);
    assert_eq!(served.workspace, cli.workspace);
    assert_eq!(served.run_id, cli.run_id);
    assert_eq!(served.state, RunState::Waiting);
    assert!(served.sentence.contains("review"));
    let receipt = peer
        .request(Operation::Read(Read::CreationGet {
            creation_id: "req-1".into(),
            work_id: None,
            machine: None,
        }))
        .unwrap()
        .result;
    assert_eq!(receipt["disposition"], "complete");
    assert_eq!(
        receipt["result"],
        json!({"workspace_id":workspace_id,"run_id":run_id})
    );
    let remembered: i64 = db
        .query_row("SELECT count(*) FROM command_answers", [], |r| r.get(0))
        .unwrap();
    assert_eq!(remembered, 0);

    for (id, from) in [("req-1", Some("second")), ("req-fresh", None)] {
        let error = peer
            .request(Operation::Write(change(work, id, from)))
            .unwrap_err();
        let refusal = error
            .downcast_ref::<Error>()
            .expect("server returned a typed conflict");
        assert_eq!(refusal.code, ErrorCode::Conflict);
        if id == "req-fresh" {
            assert!(refusal.to_string().contains(&run_id));
            assert!(refusal.to_string().contains("lf run"));
        }
    }
    assert_eq!(
        answer(&mut peer),
        served,
        "conflicts did not advance the cursor"
    );
    let conflicting = isolated_lf::isolated_lf(
        path,
        &home,
        &[
            "work",
            "admit",
            work,
            "proof",
            "--request-id",
            "req-1",
            "--from",
            "second",
            "--json",
        ],
    )
    .wait_with_output()
    .unwrap();
    assert!(!conflicting.status.success());
    assert!(String::from_utf8_lossy(&conflicting.stderr).contains("different content"));
    // A legacy continue moves the position under the same primary Run ID.
    json_cli(
        path,
        &home,
        &["work", "run", work, "--from", "second", "--json"],
    );
    wait_for_breakpoint(work, "second");
    let advanced = answer(&mut peer);
    assert_eq!(advanced.workspace, served.workspace);
    assert_eq!(advanced.run_id, served.run_id);
    assert!(advanced.sentence.contains("second"));

    let step: String = db
        .query_row(
            "SELECT id FROM run_steps WHERE run_id=?1 AND ended_at IS NULL",
            [&run_id],
            |r| r.get(0),
        )
        .unwrap();
    read(
        path,
        &home,
        &["run", &step, "--generation", "2", "--work", work],
        None,
    );
    wait_for(|| {
        db.query_row(
            "SELECT ended_at IS NOT NULL FROM runs WHERE run_id=?1",
            [&run_id],
            |r| r.get::<_, bool>(0),
        )
        .unwrap()
        .then_some(())
    });
    // Answering the final breakpoint completes Work. Reopen it to admit a new Run.
    json_cli(path, &home, &["work", "reopen", work, "--json"]);
    let next: RunAdmitResult = serde_json::from_value(
        peer.request(Operation::Write(change(
            work,
            "replacement",
            Some("review"),
        )))
        .unwrap()
        .result,
    )
    .unwrap();
    assert_ne!(next.run_id, advanced.run_id);
    assert_eq!(next.workspace.id, advanced.workspace.id);
    let replaced = answer(&mut peer);
    assert_eq!(replaced.run_id, advanced.run_id);
    assert_eq!(replaced.state, RunState::Ended);
    assert!(replaced.sentence.contains("replaced"));
    assert!(replaced.workspace.ended_at.is_none());

    let existing = json_cli(
        path,
        &home,
        &["work", "create", "Existing workspace proof", "--json"],
    );
    let existing = existing["task"]["id"].as_str().unwrap();
    json_cli(path, &home, &["work", "checkout", existing, "--json"]);
    let reserved: String = db
        .query_row(
            "SELECT id FROM workspaces WHERE work_id=?1",
            [existing],
            |r| r.get(0),
        )
        .unwrap();
    let served: RunAdmitResult = serde_json::from_value(
        peer.request(Operation::Write(change(existing, "req-2", Some("review"))))
            .unwrap()
            .result,
    )
    .unwrap();
    assert_eq!(served.workspace.id.as_str(), reserved);
    wait_for_breakpoint(existing, "review");
    let settled: RunAdmitResult = serde_json::from_value(
        peer.request(Operation::Write(change(existing, "req-2", Some("review"))))
            .unwrap()
            .result,
    )
    .unwrap();
    assert_eq!(settled.workspace, served.workspace);
    assert_eq!(settled.run_id, served.run_id);
    assert_eq!(settled.state, RunState::Waiting);
    // Record Workspace retirement independently of its Run, then replay the
    // receipt over the socket. Retirement itself is tested in storage.
    db.execute("UPDATE workspaces SET ended_at=42 WHERE id=?1", [&reserved])
        .unwrap();
    let retired: RunAdmitResult = serde_json::from_value(
        peer.request(Operation::Write(change(existing, "req-2", Some("review"))))
            .unwrap()
            .result,
    )
    .unwrap();
    assert_eq!(retired.run_id, settled.run_id);
    assert_eq!(retired.workspace.id, settled.workspace.id);
    assert!(retired.workspace.ended_at.is_some());
    assert_eq!(retired.state, RunState::Ended);
    assert!(retired.sentence.contains("retired"));
}

#[test]
fn unplaced_task_runs_use_the_fetched_revision_without_updating_the_default_checkout() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let home = home.path().canonicalize().unwrap();
    support::seed_store(&home);
    let repo = TestRepo::new();
    let path = repo.path();
    let graph = ".lf/graphs/coverage.yaml";
    repo.create_file(graph, "- loop: plan\n");
    repo.create_file(".lf/config.yaml", "graph: stale\nauto: on\n");
    repo.stage_all();
    repo.commit("Old Machine checkout");
    let stale = repo.head_sha();
    repo.create_file(graph, "- cmd: flow show coverage\n- breakpoint: review\n");
    repo.create_file(".lf/config.yaml", "graph: coverage\n");
    repo.stage_all();
    repo.commit("Current Task definitions");
    let current = repo.head_sha();
    repo.push();
    loopflow_execution::git::git_stdout(path, &["reset", "--hard", &stale]).unwrap();

    let db = rusqlite::Connection::open(home.join("loopflow.db")).unwrap();
    for (title, args) in [
        ("Explicit coverage", &["coverage"][..]),
        ("Default coverage", &["--request-id", "coverage-default"]),
        (
            "Inline coverage",
            &[
                "--request-id",
                "coverage-inline",
                "--flow=- graph: coverage\n",
            ],
        ),
    ] {
        let legacy = title == "Explicit coverage";
        let created = json_cli(path, &home, &["work", "create", title, "--json"]);
        let work = created["task"]["id"].as_str().unwrap();
        // A new run fetches even when the Machine has not seen the new base.
        loopflow_execution::git::git_stdout(
            path,
            &["update-ref", "refs/remotes/origin/main", &stale],
        )
        .unwrap();

        if legacy {
            let invalid =
                isolated_lf::isolated_lf(path, &home, &["work", "run", work, "not-defined"])
                    .wait_with_output()
                    .unwrap();
            assert!(!invalid.status.success());
            assert!(String::from_utf8_lossy(&invalid.stderr).contains("not-defined"));
            let reserved: bool = db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM workspaces WHERE work_id=?1)",
                    [work],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(!reserved, "an invalid Graph does not reserve a checkout");
        }
        let mut command = vec!["work", if legacy { "run" } else { "admit" }, work, "--json"];
        command.extend_from_slice(args);
        json_cli(path, &home, &command);
        let (checkout, ephemeral) = wait_for(|| {
            db.query_row(
                "SELECT w.path, coalesce(json_extract(g.graph, '$.ephemeral'), 0)
                 FROM workspaces w JOIN primary_runs g ON w.id=g.workspace_id
                 WHERE w.work_id=?1 AND g.step='review' AND g.checkpoint IS NOT NULL",
                [work],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?)),
            )
            .ok()
        });
        assert_eq!(ephemeral, title == "Inline coverage");
        assert_eq!(
            loopflow_execution::git::rev_parse(Path::new(&checkout), "HEAD").unwrap(),
            current
        );
    }
    assert_eq!(repo.head_sha(), stale);
    assert_eq!(
        fs::read_to_string(path.join(graph)).unwrap(),
        "- loop: plan\n"
    );
}

#[test]
fn served_earlier_work_can_close_but_edits_and_admission_need_its_plan() {
    use loopflow_model::durable::RepositoryId;
    use loopflow_model::id::WorkId;

    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let home = home.path().canonicalize().unwrap();
    std::env::set_var("LF_HOME", &home);
    support::seed_store(&home);
    let repo = TestRepo::new();
    repo.create_file(".lf/graphs/proof.yaml", "- breakpoint: review\n");
    repo.stage_all();
    repo.commit("Wait for review");
    repo.push();
    let path = repo.path();
    let old = read(path, &home, &["repo"], None);
    let old = old.trim();
    let create = |title| {
        let created = json_cli(path, &home, &["work", "create", title, "--json"]);
        WorkId::parse(created["task"]["id"].as_str().unwrap()).unwrap()
    };
    let work = create("Invoice fix");
    let idle = create("Retired invoice");
    let bind = |id: &str| read(path, &home, &["repo", "--bind", id], None);
    bind(RepositoryId::new().as_str());
    let _server = Server::start(path, &home);
    let mut peer = Connection::open().unwrap();
    let update = Write::WorkUpdate {
        work_id: work.clone(),
        notes: Some("Revised brief".into()),
        rank: None,
    };
    let admit = change(work.as_str(), "invoice-run", None);
    for write in [
        update.clone(),
        admit.clone(),
        Write::RunContinue {
            work_id: work.clone(),
            flow: Some("proof".into()),
            from: None,
            agent: None,
            machine: None,
        },
    ] {
        let error = peer.request(Operation::Write(write)).unwrap_err();
        let refusal = error.downcast_ref::<Error>().unwrap();
        assert_eq!(refusal.code, ErrorCode::Conflict, "{refusal}");
        assert!(
            refusal.to_string().contains(&format!(
                "belongs to earlier ID {old}. Run `lf repo --bind {old}`"
            )),
            "{refusal}"
        );
    }
    for write in [
        Write::WorkComplete {
            work_id: work.clone(),
            children: None,
        },
        Write::WorkReopen {
            work_id: work.clone(),
        },
        Write::WorkAbandon {
            work_id: idle,
            children: None,
        },
    ] {
        peer.request(Operation::Write(write)).unwrap();
    }
    bind(old);
    peer.request(Operation::Write(update)).unwrap();
    wait_for(|| {
        let result = peer
            .request(Operation::Write(admit.clone()))
            .unwrap()
            .result;
        let run: RunAdmitResult = serde_json::from_value(result).unwrap();
        (run.state == RunState::Waiting).then_some(())
    });
}
