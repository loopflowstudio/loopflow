use crate::test_linear_input::SeedLinear;
use crate::test_support as support;
use loopflow_execution::test_support::task_graph::{hold_build_jobs, holding_claude, worker_job};
use loopflow_harness::HarnessKind;
use loopflow_storage::graph_process::ExecutionStart;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use loopflow_execution::work::task::{GithubPr, PrPublication};
use loopflow_test_support::{MachineServer, TestRepo};

fn command(repo: &Path, home: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(loopflow_test_support::lf_binary());
    for (name, _) in
        std::env::vars_os().filter(|(name, _)| name.to_string_lossy().starts_with("LF_"))
    {
        command.env_remove(name);
    }
    command
        .args(args)
        .current_dir(repo)
        .env("LF_HOME", home)
        .env("LF_BIN", loopflow_test_support::lf_binary())
        .env("HTTPS_PROXY", "http://127.0.0.1:1")
        .env("HTTP_PROXY", "http://127.0.0.1:1");
    command
}

/// The three ways to name a Task for a Graph: the Task entry, `--work`, and its
/// worktree. All block in the foreground; only the Task entry requires
/// admission to start Task work.
const LAUNCHES: [&[&str]; 3] = [
    &["-b", "task", "run", "INF-123", "proof"],
    &["-b", "--work", "INF-123", "flow", "run", "proof"],
    &["-b", "flow", "run", "proof"],
];

/// Linear received lf's state writes before someone changed the Task there; an
/// unsent one would otherwise outrank what Linear reports next.
fn deliver_state_writes(
    store: &loopflow_execution::store::Store,
    task: &loopflow_model::id::WorkId,
) {
    use loopflow_storage::sqlite::tracker_actions::{
        ActionKind, ActionOwner, ActionPhase, Resolution,
    };
    let delivered = Resolution::Confirmed {
        revision: None,
        remote_id: None,
    };
    for action in store
        .sqlite
        .tracker_actions_for(&ActionOwner::Task(task.clone()))
        .unwrap()
    {
        if action.kind == ActionKind::State
            && matches!(action.phase, ActionPhase::Queued | ActionPhase::Sent)
        {
            store
                .sqlite
                .resolve_tracker_action(&action.id, &delivered)
                .unwrap();
        }
    }
}

#[test]
fn task_run_checks_admission_while_standalone_graphs_run_with_task_context() {
    for condition in [
        "valid",
        "invalid",
        "invalid_without_inventory",
        "removed",
        "terminal",
        "moved",
        "team",
    ] {
        let repo = TestRepo::new();
        support::bind_task_planning(&repo);
        let config = repo.path().join(".lf/config.yaml");
        fs::write(
            &config,
            format!("{}\ngraph: proof\n", fs::read_to_string(&config).unwrap()),
        )
        .unwrap();
        repo.create_branch("launch-proof");
        let home = tempfile::tempdir().unwrap();
        let _env = support::EnvGuard::new(&[
            ("open", "#!/bin/sh\nexit 0\n"),
            ("gh", "#!/bin/sh\necho '[]'\n"),
        ]);
        let registered = support::register_task_with_pr(
            home.path(),
            &repo.path().canonicalize().unwrap(),
            "launch-proof",
            &repo.head_sha(),
        );
        fs::create_dir_all(repo.path().join(".lf/graphs")).unwrap();
        // The repository selects `proof`, initially only a Graph.
        fs::write(
            repo.path().join(".lf/graphs/proof.yaml"),
            "- cmd: task sync --plan\n",
        )
        .unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let scope = repo.path().canonicalize().unwrap().display().to_string();
        let mut record: crate::test_linear_input::IssueFixture =
            loopflow_test_support::retained_task_input(&registered.database, &scope, "INF-123");
        record.project.as_mut().unwrap().revision = Some("2026-10-07T12:00:00Z".into());
        record.item.revision = Some("2026-10-04T12:00:00Z".into());
        if condition == "terminal" {
            record.item.state = Some("canceled".into());
        }
        if condition == "team" {
            record.item.team_id = Some("another-team".into());
        }
        if condition == "moved" {
            record.project.as_mut().unwrap().id = "another-project".into();
            record.item.project_id = Some("another-project".into());
        }
        deliver_state_writes(&registered.store, &registered.task.id);
        runtime
            .block_on(registered.store.seed_issue(&scope, "linear", record, None))
            .unwrap();
        // Old valid planning still admits a launch without reaching the provider.
        rusqlite::Connection::open(home.path().join("loopflow.db"))
            .unwrap()
            .execute_batch(
                "UPDATE tracker_items SET observed_at=1; UPDATE tracker_projects SET observed_at=1;",
            )
            .unwrap();
        if condition.starts_with("invalid") || condition == "removed" {
            runtime
                .block_on(registered.store.record_tracker_event(
                    registered.task.tracker_id.as_ref().unwrap().as_str(),
                    None,
                    condition == "removed",
                ))
                .unwrap();
        }
        if condition == "invalid_without_inventory" {
            rusqlite::Connection::open(home.path().join("loopflow.db"))
                .unwrap()
                .execute("DELETE FROM tracker_items", [])
                .unwrap();
        }
        let run = |args: &[&str]| command(repo.path(), home.path(), args).output().unwrap();
        if condition != "valid" {
            let expected = match condition {
                "terminal" => "terminal",
                "moved" | "team" => "invalid ownership",
                "removed" => "deleted",
                _ => "planning",
            };
            for (launched, launch) in LAUNCHES.iter().enumerate() {
                let output = run(launch);
                let error = String::from_utf8_lossy(&output.stderr);
                let graphs = support::recorded_graphs(home.path());
                if launched == 0 {
                    assert!(!output.status.success(), "{condition} admitted {launch:?}");
                    assert!(error.contains(expected), "{condition} {launch:?}: {error}");
                    assert!(graphs.is_empty(), "{condition} started Task work");
                } else {
                    // The Graph starts even when its `task sync --plan` command
                    // cannot use the retained planning input.
                    assert_eq!(graphs.len(), launched, "{condition} {launch:?}: {error}");
                    let (outcome, steps) = graphs.last().unwrap();
                    assert_eq!(steps.len(), 1, "{condition} {launch:?}: {error}");
                    assert_eq!(steps[0]["label"], "sync --plan");
                    assert_eq!(
                        outcome.as_deref(),
                        Some(if output.status.success() {
                            "succeeded"
                        } else {
                            "failed"
                        }),
                        "{condition} {launch:?}: {error}"
                    );
                }
            }
            continue;
        }
        // Each launch has finished when its command returns, and is its own
        // Graph; none continues another. The Task run takes up `proof` and
        // reaches its end while publication is pending.
        let mut pr = registered.pr.clone();
        pr.publication = Some(PrPublication {
            requested_at: time::OffsetDateTime::now_utc(),
            presentation: None,
            github: None,
            merge: None,
        });
        registered.store.sqlite.update_task_pr(&pr).unwrap();
        for (launched, launch) in LAUNCHES.iter().enumerate() {
            let output = run(launch);
            let error = String::from_utf8_lossy(&output.stderr);
            assert!(!error.contains("Started requires recorded Task work"));
            assert!(output.status.success(), "{launch:?}: {error}");
            let graphs = support::recorded_graphs(home.path());
            assert_eq!(graphs.len(), launched + 1, "{launch:?}");
            assert!(graphs
                .iter()
                .all(|(outcome, _)| outcome.as_deref() == Some("succeeded")));
            assert!(runtime
                .block_on(registered.store.task_owned(&registered.task.id))
                .unwrap());
        }
        // However the Task was named, the Graph left the same Processes.
        let recorded = support::recorded_graphs(home.path());
        assert_eq!(recorded[0].1.len(), 1);
        assert_eq!(recorded[0].1[0]["label"], "sync --plan");
        assert!(recorded.iter().all(|(_, steps)| *steps == recorded[0].1));
        // Explicit completion still checks the PR without replaying the Run.
        let output = run(&["-b", "task", "run", "INF-123"]);
        assert!(!output.status.success());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains("is at the end of graph proof"), "{error}");
        let output = run(&["task", "complete", "INF-123"]);
        assert!(output.status.success(), "{output:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).trim(),
            "INF-123 will complete when its pull request opens and merges"
        );
        assert_eq!(support::recorded_graphs(home.path()).len(), 3);
        let status = run(&["work", "pane", "INF-123", "--json"]);
        assert!(
            status.status.success(),
            "{}",
            String::from_utf8_lossy(&status.stderr)
        );
        let status: serde_json::Value = serde_json::from_slice(&status.stdout).unwrap();
        assert_eq!(
            status["execution"]["work"]["graph_processes"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
        assert!(status["execution"]["work"]["graph_processes"]
            .as_array()
            .unwrap()
            .iter()
            .all(|graph| graph["state"] == "completed"));
        let graph = &status["execution"]["work"]["graph"];
        assert_eq!(
            (&graph["name"], &graph["position"]),
            (&"proof".into(), &at("end"))
        );
        assert_eq!(status["execution"]["completion"]["status"], "waiting");
        let task = runtime
            .block_on(registered.store.get_task(&registered.task.id))
            .unwrap()
            .unwrap();
        assert_eq!(task.worktree, registered.task.worktree);
        assert_eq!(
            runtime
                .block_on(registered.store.active_task_pr(&registered.task.id))
                .unwrap()
                .unwrap()
                .id,
            registered.pr.id
        );
        // The worker's entry points are gone; nothing restarts a Graph.
        {
            let removed = ["task", "__worker", registered.task.id.as_str()];
            assert!(
                !command(repo.path(), home.path(), &removed)
                    .output()
                    .unwrap()
                    .status
                    .success(),
                "{removed:?}"
            );
        }
        assert_eq!(support::recorded_graphs(home.path()).len(), 3);
    }
}

#[test]
fn failed_placement_is_observed_without_starting_a_task() {
    let task = GraphTask::new();
    let db = rusqlite::Connection::open(task.home.path().join("loopflow.db")).unwrap();
    let parent =
        loopflow_test_support::RunningParent::insert(&task.home.path().join("loopflow.db"));
    let output = parent
        .adopt(&mut command(
            task.repo.path(),
            task.home.path(),
            &["--work", "missing-task", "flow", "run", "proof"],
        ))
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(support::recorded_graphs(task.home.path()).is_empty());
    // A failed launch for another selector writes no ownership entry anywhere.
    let entries: i64 = db
        .query_row(
            "SELECT count(*) FROM task_ownership WHERE task_id!=?1",
            [task.registered.task.id.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(entries, 0);
}

// Release the fixture even when an assertion fails, so no held child escapes.
struct HeldGraph {
    child: Child,
    release: PathBuf,
    caller: PathBuf,
}

impl Drop for HeldGraph {
    fn drop(&mut self) {
        let _ = fs::write(&self.release, "");
        let deadline = Instant::now() + Duration::from_secs(10);
        while self.child.try_wait().unwrap().is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.caller);
    }
}

/// The skill step `holding_task`'s stand-in holds until `release`.
const HOLD_STEP: &str = "- step: {name: hold}\n";
const HOLD_SKILL: (&str, &str) = (".lf/skills/hold.md", "Hold.");

/// The fixture with a `hold` skill whose provider holds its step open until
/// the test writes `release` in the home.
fn holding_task() -> GraphTask {
    let task = GraphTask::with_tools(&[("claude", holding_claude().as_str())]);
    loopflow_execution::config::files::update(&task.home.path().join("config.yaml"), |value| {
        value["agent"] = "claude".into();
        Ok(())
    })
    .unwrap();
    task.repo.create_file(HOLD_SKILL.0, HOLD_SKILL.1);
    task
}

#[test]
fn running_graphs_belong_to_the_target_checkout_and_retain_their_caller() {
    for launch in ["task", "direct", "checkout", "alias", "ws"] {
        let task = holding_task();
        // A real sibling checkout, managed through the public placement command.
        task.ok(&["wt", "create", "caller"]);
        // Worktree discovery is read-only and does not select an ambient Home.
        let caller = {
            loopflow_execution::git::worktrees::list_porcelain(task.repo.path())
                .unwrap()
                .into_iter()
                .map(|(path, _)| path)
                .find(|path| path != &task.repo.path().canonicalize().unwrap())
                .unwrap()
        };
        let alias_root = tempfile::tempdir().unwrap();
        let alias = alias_root.path().join("target");
        #[cfg(unix)]
        std::os::unix::fs::symlink(task.repo.path(), &alias).unwrap();
        task.repo.create_file(".lf/graphs/proof.yaml", HOLD_STEP);
        let db = rusqlite::Connection::open(task.home.path().join("loopflow.db")).unwrap();
        // The checkout already claimed the Task; inspection and Graphs add no entry.
        let entries = || {
            db.query_row(
                "SELECT count(*) FROM task_ownership WHERE task_id=?1",
                [task.registered.task.id.as_str()],
                |row| row.get::<_, i64>(0),
            )
            .unwrap()
        };
        let claimed = entries();
        // Explicit placement and passive inspection must not claim the Task again.
        let read = command(
            &caller,
            task.home.path(),
            &["work", "pane", "INF-123", "--json"],
        )
        .output()
        .unwrap();
        assert!(
            read.status.success(),
            "{}",
            String::from_utf8_lossy(&read.stderr)
        );
        assert_eq!(entries(), claimed);
        assert!(support::recorded_graphs(task.home.path()).is_empty());

        let parent = loopflow_model::id::LfProcessId::new();
        let trace = loopflow_model::id::TraceId::new();
        let (cwd, args): (&Path, &[&str]) = match launch {
            "task" => (&caller, &["-b", "task", "run", "INF-123", "proof"]),
            "direct" => (
                &caller,
                &["-b", "--work", "INF-123", "flow", "run", "proof"],
            ),
            "ws" => (
                &caller,
                &["-b", "--ws", "launch-proof", "flow", "run", "proof"],
            ),
            "alias" => (&alias, &["-b", "flow", "run", "proof"]),
            _ => (task.repo.path(), &["-b", "flow", "run", "proof"]),
        };
        let log_path = task.home.path().join("launch.log");
        let log = fs::File::create(&log_path).unwrap();
        let mut held = HeldGraph {
            child: command(cwd, task.home.path(), args)
                .env("LF_PROCESS_ID", parent.as_str())
                .env("LF_TRACE_ID", trace.as_str())
                .stdout(log.try_clone().unwrap())
                .stderr(log)
                .spawn()
                .unwrap(),
            release: task.home.path().join("release"),
            caller: caller.clone(),
        };
        let deadline = Instant::now() + Duration::from_secs(30);
        while !task.home.path().join("ready").exists() {
            assert!(
                held.child.try_wait().unwrap().is_none() && Instant::now() < deadline,
                "{launch}: {}",
                fs::read_to_string(&log_path).unwrap()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(entries(), claimed, "{launch}");
        // The Task's background conversation runs the same stand-in, so `ready`
        // can arrive before the Graph's step; wait for the Graph itself.
        let status = loop {
            let status = task.status();
            if !status["work"]["graph_processes"]
                .as_array()
                .unwrap()
                .is_empty()
                || Instant::now() >= deadline
            {
                break status;
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        let graphs = status["work"]["graph_processes"].as_array().unwrap();
        assert_eq!(graphs.len(), 1, "{launch}: {status}");
        assert_eq!(graphs[0]["state"], "current");
        assert_eq!(graphs[0]["task_id"], task.registered.task.id.as_str());
        let graph_process = graphs[0]["id"].as_str().unwrap();
        let recorded: String = db
            .query_row(
                "SELECT cwd FROM run_attempts WHERE lf_process_id=?1",
                [graph_process],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            Path::new(&recorded),
            task.repo.path().canonicalize().unwrap()
        );
        let inventory: loopflow_execution::durable::GraphProcessPage =
            serde_json::from_value(support::graph_runs(task.home.path(), Some("INF-123"), None))
                .unwrap();
        assert_eq!(inventory.entries.len(), 1);
        assert_eq!(inventory.entries[0].summary.id, graph_process);
        assert_eq!(
            inventory.entries[0].summary.task_id.as_ref(),
            Some(&task.registered.task.id)
        );
        fs::write(&held.release, "").unwrap();
        assert!(
            held.child.wait().unwrap().success(),
            "{}",
            fs::read_to_string(&log_path).unwrap()
        );
        assert!(!fs::read_to_string(&log_path)
            .unwrap()
            .contains("did not record"));
        println!("{launch}: Started; target status and inventory show current Graph; caller retained; exit 0");
    }
}

#[test]
fn task_run_open_reuses_the_primary_while_the_graph_is_running() {
    task_run_open_while_running(false);
}

#[test]
fn task_run_open_attachment_failure_leaves_the_graph_running() {
    task_run_open_while_running(true);
}

fn task_run_open_while_running(fail_open: bool) {
    let task = holding_task();
    let lf = task.open_fixture();
    if fail_open {
        fs::write(task.home.path().join("open-fails"), "").unwrap();
    }
    task.repo.create_file(".lf/graphs/held.yaml", HOLD_STEP);
    task.repo.create_file(
        ".lf/graphs/held-flow.yaml",
        "- graph: held\n- breakpoint: review\n",
    );
    let out = task.home.path().join("open.out");
    let log = fs::File::create(&out).unwrap();
    let child = command(
        task.repo.path(),
        task.home.path(),
        &["task", "run", "INF-123", "held-flow", "--open"],
    )
    .env("LF_BIN", &lf)
    .stdin(std::process::Stdio::null())
    .stdout(log.try_clone().unwrap())
    .stderr(log)
    .spawn()
    .unwrap();
    let mut held = HeldGraph {
        child,
        release: task.home.path().join("release"),
        caller: task.home.path().join("unused-caller"),
    };
    let deadline = Instant::now() + Duration::from_secs(60);
    let status = loop {
        if let Some(status) = held.child.try_wait().unwrap() {
            break status;
        }
        assert!(
            Instant::now() < deadline,
            "opening waited for the Graph: {}",
            fs::read_to_string(&out).unwrap()
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    let text = fs::read_to_string(&out).unwrap();
    assert_eq!(status.success(), !fail_open, "{text}");
    let launched = text.find("running as Run").unwrap();
    let opened = text
        .find(if fail_open {
            "Conversation exited"
        } else {
            ": Attached"
        })
        .unwrap();
    assert!(launched < opened, "opening preceded launch: {text}");
    assert_eq!(
        fs::read_to_string(task.home.path().join("opened"))
            .unwrap()
            .trim(),
        "opening-primary"
    );
    assert_eq!(
        task.status()["work"]["graph_processes"][0]["state"],
        "current"
    );
    let db = rusqlite::Connection::open(task.home.path().join("loopflow.db")).unwrap();
    // Besides the conversation a selected agent starts beside a checked-out
    // Task, opening made none.
    let count: i64 = db
        .query_row(
            "SELECT count(*) FROM agent_sessions WHERE task_id=?1 AND interactive=1
             AND skill IS NOT 'task-session'",
            [task.registered.task.id.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 1);
    fs::write(&held.release, "").unwrap();
    assert!(task
        .ran(std::process::Output {
            status,
            stdout: text.into_bytes(),
            stderr: Vec::new()
        })
        .success());
}

#[test]
fn task_run_open_waits_for_foreground_runs() {
    for mode in ["-b", "-i"] {
        let task = holding_task();
        let lf = task.open_fixture();
        task.repo.create_file(
            ".lf/graphs/foreground.yaml",
            &format!("{HOLD_STEP}- cmd: task sync --plan\n"),
        );
        let out = task.home.path().join("foreground.out");
        let log = fs::File::create(&out).unwrap();
        let mut held = HeldGraph {
            child: command(
                task.repo.path(),
                task.home.path(),
                &[mode, "task", "run", "INF-123", "foreground", "--open"],
            )
            .env("LF_BIN", &lf)
            .stdin(std::process::Stdio::null())
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .unwrap(),
            release: task.home.path().join("release"),
            caller: task.home.path().join("unused-caller"),
        };
        let deadline = Instant::now() + Duration::from_secs(60);
        while !task.home.path().join("ready").exists() {
            assert!(
                held.child.try_wait().unwrap().is_none() && Instant::now() < deadline,
                "{mode}: {}",
                fs::read_to_string(&out).unwrap()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(held.child.try_wait().unwrap().is_none());
        assert!(!task.home.path().join("opened").exists());
        fs::write(&held.release, "").unwrap();
        let status = loop {
            if let Some(status) = held.child.try_wait().unwrap() {
                break status;
            }
            assert!(
                Instant::now() < deadline,
                "{mode}: {}",
                fs::read_to_string(&out).unwrap()
            );
            std::thread::sleep(Duration::from_millis(20));
        };
        let text = fs::read_to_string(&out).unwrap();
        assert!(status.success(), "{mode}: {text}");
        assert!(text.contains(": Attached"), "{mode}: {text}");
        assert_eq!(
            fs::read_to_string(task.home.path().join("opened"))
                .unwrap()
                .trim(),
            "opening-primary"
        );
        let outcomes: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(task.home.path().join("opened-graphs.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(outcomes, serde_json::json!(["succeeded"]), "{mode}");
    }
}

#[test]
fn task_run_open_successful_quote_launches_and_opens_nothing() {
    let task = GraphTask::new();
    let lf = task.open_fixture();
    task.ok(&[
        "ondemand",
        "add",
        "quote",
        "--provider",
        "modal",
        "--vcpus",
        "8",
        "--memory-gb",
        "16",
        "--max",
        "1",
        "--max-usd-per-hour",
        "1",
    ]);
    let before = task.graph();
    let output = command(
        task.repo.path(),
        task.home.path(),
        &[
            "task", "run", "INF-123", "--rent", "quote", "--quote", "--open",
        ],
    )
    .env("LF_BIN", &lf)
    .stdin(std::process::Stdio::null())
    .output()
    .unwrap();
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        text.contains("would rent 8 vCPU 16 GB burst on modal at $0.95184/h ceiling, ≤ $3.80736")
            && text.contains("runs nothing"),
        "{text}"
    );
    assert!(!task.home.path().join("opened").exists());
    assert!(support::recorded_graphs(task.home.path()).is_empty());
    assert_eq!(task.graph(), before);
    assert!(task
        .registered
        .store
        .sqlite
        .rentals(None)
        .unwrap()
        .is_empty());
}

#[test]
fn task_run_open_leaves_failed_launches_and_reads_alone() {
    let task = GraphTask::new();
    let lf = task.open_fixture();
    let opened = task.home.path().join("opened");
    for (args, success) in [
        (
            vec!["task", "run", "INF-123", "--open", "--from", "missing-step"],
            false,
        ),
        (vec!["task", "run", "INF-123", "--open", "--explain"], true),
        // A quote without --pool or --rent is refused before launch.
        (vec!["task", "run", "INF-123", "--open", "--quote"], false),
    ] {
        let output = command(task.repo.path(), task.home.path(), &args)
            .env("LF_BIN", &lf)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        assert_eq!(output.status.success(), success, "{args:?}: {output:?}");
        assert!(!opened.exists(), "{args:?}: {output:?}");
        assert!(
            support::recorded_graphs(task.home.path()).is_empty(),
            "{args:?}"
        );
    }

    // Parking a real Graph without --open records the run, but leaves the
    // terminal alone.
    let waiting = command(
        task.repo.path(),
        task.home.path(),
        &["task", "run", "INF-123", "--from", "review"],
    )
    .env("LF_BIN", &lf)
    .stdin(std::process::Stdio::null())
    .output()
    .unwrap();
    let ran = task.ran(waiting);
    assert!(ran.success(), "{}", ran.text);
    assert!(at_breakpoint(&task.graph()["position"], "review"));
    assert!(!opened.exists());
    assert_eq!(support::recorded_graphs(task.home.path()).len(), 1);
}

#[test]
fn task_run_open_opens_the_selected_waiting_task() {
    let task = GraphTask::new();
    let lf = task.open_fixture();
    let opened = task.home.path().join("opened");
    // Omitted and root Task selectors retain the same primary, including an explicit --cwd.
    for args in [
        vec!["task", "run", "--from", "review", "--open"],
        vec!["task", "run", "--from", "review", "--open", "--json"],
        vec!["task", "run", "--from", "review", "--open", "--", "INF-123"],
        vec![
            "--cwd",
            task.repo.path().to_str().unwrap(),
            "task",
            "run",
            "--from",
            "review",
            "--open",
        ],
        vec![
            "--work", "INF-123", "task", "run", "--from", "review", "--open",
        ],
    ] {
        let previous = task.graph()["position"]["arrival"].clone();
        let waiting = command(task.repo.path(), task.home.path(), &args)
            .env("LF_BIN", &lf)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        assert!(waiting.status.success(), "{args:?}: {waiting:?}");
        if args.contains(&"--json") {
            // Exactly the `task.run` value; the open receipt goes to stderr.
            serde_json::from_slice::<serde_json::Value>(&waiting.stdout)
                .unwrap_or_else(|error| panic!("{error}: {waiting:?}"));
        }
        assert_eq!(
            fs::read_to_string(&opened).unwrap().trim(),
            "opening-primary"
        );
        fs::remove_file(&opened).unwrap();
        wait_for("the run to park", || {
            let position = &task.graph()["position"];
            at_breakpoint(position, "review") && position["arrival"] != previous
        });
    }
    assert_eq!(support::recorded_graphs(task.home.path()).len(), 5);
}

#[test]
fn task_run_returns_while_its_graph_keeps_running() {
    let task = holding_task();
    task.repo.create_file(
        ".lf/graphs/held.yaml",
        &format!("{HOLD_STEP}- cmd: task sync --plan\n"),
    );
    task.repo.create_file(
        ".lf/graphs/held-flow.yaml",
        "- graph: held\n- breakpoint: review\n",
    );
    task.select_wave_graph("held-flow");
    let home = task.home.path();
    let (out, returned, release) = (
        home.join("launcher.out"),
        home.join("returned"),
        home.join("release"),
    );
    // A launching shell that keeps living after `lf work run` returns.
    let mut shell = Command::new("/bin/sh");
    for (name, _) in
        std::env::vars_os().filter(|(name, _)| name.to_string_lossy().starts_with("LF_"))
    {
        shell.env_remove(name);
    }
    std::os::unix::process::CommandExt::process_group(&mut shell, 0);
    let mut shell = shell
        .arg("-c")
        .arg(format!(
            "'{}' task run INF-123 > '{}' 2>&1 < /dev/null; touch '{}'; sleep 600",
            loopflow_test_support::lf_binary(),
            out.display(),
            returned.display()
        ))
        .current_dir(task.repo.path())
        .env("LF_HOME", home)
        .env("LF_BIN", loopflow_test_support::lf_binary())
        .env("HTTPS_PROXY", "http://127.0.0.1:1")
        .env("HTTP_PROXY", "http://127.0.0.1:1")
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while !returned.exists() {
        assert!(
            Instant::now() < deadline,
            "lf run never returned: {}",
            fs::read_to_string(&out).unwrap_or_default()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let printed = fs::read_to_string(&out).unwrap();
    let run_id = printed
        .split("running as Run ")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .unwrap_or_else(|| panic!("no Run named: {printed}"));
    assert!(
        printed.contains(&format!("follow: lf run show {run_id}")),
        "{printed}"
    );
    let detail = task.run(&["run", "show", run_id, "--json"]);
    assert!(detail.status.success(), "{detail:?}");
    let detail: serde_json::Value = serde_json::from_slice(&detail.stdout).unwrap();
    assert_eq!(detail["status"]["id"], run_id);
    assert_eq!(detail["status"]["state"], "running");
    let graph = printed
        .lines()
        .find_map(|line| line.trim_start().strip_prefix("log:    "))
        .and_then(|log| Path::new(log).file_stem()?.to_str()?.strip_prefix("graph-"))
        .unwrap_or_else(|| panic!("no attempt log: {printed}"));
    // Returned while the first step is still held.
    let graphs = task.status()["work"]["graph_processes"].clone();
    assert_eq!(graphs[0]["id"], graph);
    assert_eq!(graphs[0]["state"], "current");
    // The launching shell and everything in its process group go away.
    let killed = Command::new("kill")
        .args(["-KILL", "--", &format!("-{}", shell.id())])
        .status()
        .unwrap();
    assert!(killed.success());
    shell.wait().unwrap();
    fs::write(&release, "").unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while !at_breakpoint(&task.graph()["position"], "review") {
        assert!(Instant::now() < deadline, "Graph never parked at review");
        std::thread::sleep(Duration::from_millis(50));
    }
    let graphs = task.status()["work"]["graph_processes"].clone();
    assert_eq!(graphs[0]["id"], graph);
    assert_eq!(graphs[0]["state"], "breakpoint", "{graphs}");
    let db = rusqlite::Connection::open(home.join("loopflow.db")).unwrap();
    let steps: i64 = db
        .query_row(
            "SELECT count(*) FROM run_steps WHERE graph_lf_process_id=?1",
            [&graph],
            |row| row.get(0),
        )
        .unwrap();
    assert!(steps >= 2, "the second step never ran: {steps}");
    let status = task.run(&["task", "status", "INF-123"]);
    let status = String::from_utf8_lossy(&status.stdout);
    let log = home
        .canonicalize()
        .unwrap()
        .join("logs")
        .join(format!("graph-{graph}.log"));
    assert!(
        status.contains(&format!("Graph: {graph}"))
            && status.contains(&format!("log: {}", log.display())),
        "{status}"
    );
    // The step that ran after the launcher was gone wrote to the log.
    let written = fs::read_to_string(&log).unwrap();
    assert!(written.contains("op: sync --plan"), "{written}");
}

#[test]
fn a_refused_bare_task_run_returns_its_refusal() {
    let task = GraphTask::new();
    let output = command(
        task.repo.path(),
        task.home.path(),
        &["task", "run", "missing-task", "proof"],
    )
    .stdin(std::process::Stdio::null())
    .output()
    .unwrap();
    assert!(!refusal(output).is_empty());
    assert!(support::recorded_graphs(task.home.path()).is_empty());
}

/// A Claude stand-in that records each launch's arguments, home and the login
/// that home carries: the stand-in Keychain on macOS, else its file.
const CLAUDE_RECORDER: &str = r#"#!/usr/bin/python3
import glob
import json
import os
import shutil
import sys

if sys.argv[1:] == ['auth', 'status']:
    sys.exit(0)
if '--version' in sys.argv:
    print('fixture')
    sys.exit(0)
# The launch's login probe is not a launch.
if sys.argv[1:3] == ['auth', 'status']:
    print(json.dumps({'loggedIn': True}))
    sys.exit(0)
security = shutil.which('security')
stores = glob.glob(os.path.join(os.path.dirname(security), 'keychain', '*')) if security else []
claude_home = os.environ.get('CLAUDE_CONFIG_DIR') or os.path.join(os.environ['HOME'], '.claude')
stores.append(os.path.join(claude_home, '.credentials.json'))
login = next((text for text in (open(path).read() for path in stores if os.path.isfile(path)) if 'claudeAiOauth' in text), None)
with open(os.path.join(os.environ['LF_HOME'], 'launches.jsonl'), 'a') as launches:
    launches.write(json.dumps({'args': sys.argv[1:], 'claude_home': claude_home, 'claude_login': login}) + '\n')
if '--input-format' not in sys.argv:
    sys.exit(0)
message = json.loads(sys.stdin.readline())
message['session_id'] = 'agent-fixture'
print(json.dumps(message), flush=True)
print(json.dumps({'type': 'system', 'subtype': 'init', 'session_id': 'agent-fixture'}), flush=True)
print(json.dumps({'type': 'result', 'uuid': 'fixture-result', 'session_id': 'agent-fixture', 'subtype': 'success', 'is_error': False, 'result': 'done'}), flush=True)
for line in sys.stdin:
    pass
"#;

#[test]
fn a_task_run_takes_its_waves_agent_without_flags() {
    let repo = TestRepo::new();
    support::bind_task_planning(&repo);
    repo.create_branch("wave-setup");
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(
        &[
            ("open", "#!/bin/sh\nexit 0\n"),
            ("gh", "#!/bin/sh\nexit 1\n"),
            ("claude", CLAUDE_RECORDER),
        ],
        Some(home.path()),
    );
    let _server = MachineServer::start_with_path(
        loopflow_test_support::lf_binary(),
        home.path(),
        &std::env::var("PATH").unwrap(),
    );
    let registered = support::register_task_without_pr(
        home.path(),
        &repo.path().canonicalize().unwrap(),
        "wave-setup",
        &repo.head_sha(),
    );

    for (path, content) in [
        (".lf/skills/probe.md", "Probe."),
        (
            ".lf/graphs/proof.yaml",
            "- step: {name: probe}\n- breakpoint: review\n",
        ),
    ] {
        repo.create_file(path, content);
    }
    repo.create_file(
        ".lf/wave/task-pr-tests/config.yaml",
        &format!(
            "id: {}\nlinear:\n  initiative: initiative-task-pr-tests\nagent: claude:opus\n",
            registered.task.wave_id.as_ref().unwrap()
        ),
    );
    repo.stage_all();
    repo.commit("Set up the Wave once");
    {
        let args = &["task", "run", "INF-123", "proof"];
        let output = command(repo.path(), home.path(), args)
            .env("CLAUDE_CONFIG_DIR", home.path().join(".claude"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    wait_for("the Graph to park at its review", || {
        registered
            .store
            .sqlite
            .task_graph_row(&registered.task.id)
            .unwrap()
            .is_some_and(|row| row.breakpoint.is_some())
    });
    let log = home.path().join("launches.jsonl");
    assert_eq!(fs::read_to_string(&log).unwrap().lines().count(), 1);

    // Opening the Task starts its conversation with the same Wave settings.
    let output = command(repo.path(), home.path(), &["resume", "--task", "INF-123"])
        .env("CLAUDE_CONFIG_DIR", home.path().join(".claude"))
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let launches = fs::read_to_string(log).unwrap();
    let launches: Vec<serde_json::Value> = launches
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .collect();
    assert_eq!(
        launches.len(),
        2,
        "only the Graph worker and the explicitly opened conversation launch"
    );
    // Task workers and the managed conversation both report turn boundaries.
    for launch in launches {
        let args = launch["args"].as_array().unwrap();
        let settings = args
            .iter()
            .position(|arg| arg == "--settings")
            .map(|flag| fs::read_to_string(args[flag + 1].as_str().unwrap()).unwrap())
            .unwrap_or_else(|| panic!("{launch}"));
        assert!(settings.contains("\"Stop\""), "{settings}");
        assert!(
            args.windows(2).any(|pair| pair == ["--model", "opus"]),
            "{launch}"
        );
        // The native home is inherited, without installing a saved login.
        assert_eq!(
            launch["claude_home"].as_str().map(Path::new),
            Some(home.path().join(".claude").as_path())
        );
        assert!(launch["claude_login"].is_null());
    }
}

/// A registered Task whose repository defines the Graphs below.
struct GraphTask {
    /// Agent steps start only once the Task's Machine server answers.
    server: MachineServer,
    repo: TestRepo,
    home: tempfile::TempDir,
    registered: support::RegisteredTask,
    _env: support::EnvGuard,
}

/// How one `lf work run` ended once its run stopped: a bare run returns as its
/// Graph process registers and keeps going in that Graph's log.
struct Ran {
    code: Option<i32>,
    /// Everything it printed, its log included.
    text: String,
}

impl Ran {
    fn success(&self) -> bool {
        self.code == Some(0)
    }
}

impl GraphTask {
    /// A retained primary and a stand-in for terminal attachment, not Graph execution.
    fn open_fixture(&self) -> PathBuf {
        let db = rusqlite::Connection::open(self.home.path().join("loopflow.db")).unwrap();
        db.execute(
            "INSERT INTO agent_sessions(
                id,title,title_source,created_at,input_published,interactive,task_id,wave_id,cwd,provider
             ) VALUES('opening-primary','Task conversation','generated',unixepoch(),1,1,?1,?2,?3,'claude')",
            rusqlite::params![
                self.registered.task.id.as_str(),
                self.registered.task.wave_id.as_ref().unwrap().as_str(),
                self.repo.path().to_str().unwrap(),
            ],
        )
        .unwrap();
        db.execute(
            "INSERT OR REPLACE INTO task_primary_sessions(task_id,session_id) VALUES(?1,'opening-primary')",
            [self.registered.task.id.as_str()],
        )
        .unwrap();
        db.execute(
            "UPDATE agent_sessions SET task_id=?1,wave_id=(SELECT p.wave_id FROM tasks t LEFT JOIN projects p ON p.id=t.project_id WHERE t.id=?1) WHERE id='opening-primary'",
            [self.registered.task.id.as_str()],
        )
        .unwrap();
        let lf = self.home.path().join("lf-open-fixture");
        fs::write(
            &lf,
            format!(
                r#"#!/usr/bin/env python3
import json, os, sqlite3, subprocess, sys
from pathlib import Path
if sys.argv[1:3] == ['session', 'resume']:
    home = Path(os.environ['LF_HOME'])
    # The Graph's background Task conversation resumes the same Session; only
    # lf open's resume is the opening under test.
    parent = subprocess.run(['ps', '-o', 'command=', '-p', str(os.getppid())], capture_output=True, text=True).stdout.split()
    if 'open' not in parent[1:]:
        sys.exit(0)
    # Capture completion at attachment, not after the caller exits.
    with sqlite3.connect(home / 'loopflow.db') as db:
        outcomes = [row[0] for row in db.execute("SELECT CASE WHEN ended_at IS NULL THEN NULL WHEN exit_code=0 THEN 'succeeded' ELSE 'failed' END FROM run_attempts")]
    (home / 'opened-graphs.json').write_text(json.dumps(outcomes))
    with (home / 'opened').open('a') as opened:
        opened.write(sys.argv[3] + '\n')
    sys.exit(9 if (home / 'open-fails').exists() else 0)
os.execv({binary}, [{binary}, *sys.argv[1:]])
"#,
                binary = serde_json::to_string(&loopflow_test_support::lf_binary()).unwrap(),
            ),
        )
        .unwrap();
        fs::set_permissions(&lf, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        lf
    }

    /// The fixture, its Wave selecting `feature`.
    fn new() -> Self {
        let task = Self::without_wave_graph(&[]);
        task.select_wave_graph("feature");
        task
    }

    /// The fixture with these executables on PATH as well.
    fn with_tools(tools: &[(&str, &str)]) -> Self {
        let task = Self::without_wave_graph(tools);
        task.select_wave_graph("feature");
        task
    }

    fn without_wave_graph(tools: &[(&str, &str)]) -> Self {
        let repo = TestRepo::new();
        support::bind_task_planning(&repo);
        let home = tempfile::tempdir().unwrap();
        let mut entries = vec![
            ("open", "#!/bin/sh\nexit 0\n"),
            ("gh", "#!/bin/sh\nexit 1\n"),
        ];
        entries.extend_from_slice(tools);
        let env = support::EnvGuard::new(&entries);
        for (path, content) in [
            (".lf/graphs/proof.yaml", "- cmd: task sync --plan\n"),
            (".lf/graphs/land-proof.yaml", "- cmd: task sync --plan\n"),
            // Fails until the repository defines a Graph named `late`.
            (".lf/graphs/gate.yaml", "- cmd: flow show late\n"),
            // Accepting fails until `late` exists.
            (
                ".lf/graphs/gated.yaml",
                "- graph: proof\n- breakpoint: review\n- graph: gate\n- breakpoint: accepted\n",
            ),
            // A step that is done, then one that a limit can hold.
            (
                ".lf/graphs/held.yaml",
                "- cmd: task sync --plan\n- cmd: flow show late\n",
            ),
            // The same, with a stop for a person: running it turns no auto on.
            (
                ".lf/graphs/held-review.yaml",
                "- cmd: task sync --plan\n- cmd: flow show late\n- breakpoint: review\n",
            ),
            // The Wave's default, `feature`, as this repository defines it.
            (
                ".lf/graphs/feature.yaml",
                "- graph: proof\n- breakpoint: review\n",
            ),
            // No PR: nothing runs after the findings.
            (
                ".lf/graphs/findings.yaml",
                "- graph: proof\n- breakpoint: findings\n",
            ),
            // Merged work is checked at a final breakpoint before `end`.
            (
                ".lf/graphs/verified.yaml",
                "- graph: proof\n- breakpoint: review\n- graph: land-proof\n- breakpoint: check\n",
            ),
        ] {
            let path = repo.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
        // The Task's branch starts from these definitions and holds nothing.
        repo.stage_all();
        repo.commit("Define the fixture Graphs");
        repo.create_branch("launch-proof");
        let registered = support::register_task_without_pr(
            home.path(),
            &repo.path().canonicalize().unwrap(),
            "launch-proof",
            &repo.head_sha(),
        );
        let fixture = Self {
            // The server restarts what died, with this fixture's tools.
            server: MachineServer::start_with_path(
                loopflow_test_support::lf_binary(),
                home.path(),
                &std::env::var("PATH").unwrap(),
            ),
            repo,
            home,
            registered,
            _env: env,
        };
        fixture.ok(&["task", "checkout", "INF-123"]);
        fixture
    }

    fn select_wave_graph(&self, name: &str) {
        self.set_wave_setting("graph", name);
    }

    fn set_wave_setting(&self, key: &str, value: &str) {
        let store =
            loopflow_execution::store::open_sqlite(&self.home.path().join("loopflow.db")).unwrap();
        support::set_wave_setting(
            self.repo.path(),
            &store,
            self.registered.task.wave_id.as_ref().unwrap(),
            key,
            value,
        );
    }

    fn publish(&self, merged: bool) {
        let mut pr = self.registered.pr.clone();
        pr.publication = Some(PrPublication {
            requested_at: time::OffsetDateTime::now_utc(),
            presentation: None,
            github: Some(GithubPr {
                number: 42,
                url: "https://github.com/fixture/repo/pull/42".into(),
                head_sha: Some(self.repo.head_sha()),
            }),
            merge: None,
        });
        if merged {
            pr.merge_commit = Some(self.repo.head_sha());
        }
        let runtime = tokio::runtime::Runtime::new().unwrap();
        if runtime
            .block_on(self.registered.store.active_task_pr(&pr.task_id))
            .unwrap()
            .is_some()
        {
            runtime
                .block_on(self.registered.store.update_task_pr(&pr))
                .unwrap();
        } else {
            runtime
                .block_on(self.registered.store.insert_task_pr(&pr))
                .unwrap();
        }
    }

    fn primary_run_id(&self) -> String {
        let output = self.run(&["work", "show", "INF-123", "--json"]);
        let work: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        work["execution"]["primary_run"]["id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    fn status(&self) -> serde_json::Value {
        self.status_for("INF-123")
    }

    fn status_for(&self, issue: &str) -> serde_json::Value {
        let status = self.run(&["work", "pane", issue, "--json"]);
        assert!(
            status.status.success(),
            "{}",
            String::from_utf8_lossy(&status.stderr)
        );
        let status: serde_json::Value = serde_json::from_slice(&status.stdout).unwrap();
        status["execution"].clone()
    }

    /// Planning status, independent of where the Task stands on its Graph.
    fn state(&self) -> String {
        self.status()["status"].as_str().unwrap().to_string()
    }

    /// Linear now calls the Task complete, as last read.
    fn complete_in_linear(&self) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let scope = self
            .repo
            .path()
            .canonicalize()
            .unwrap()
            .display()
            .to_string();
        let store = &self.registered.store;
        deliver_state_writes(store, &self.registered.task.id);
        let mut record: crate::test_linear_input::IssueFixture =
            loopflow_test_support::retained_task_input(
                &self.registered.database,
                &scope,
                "INF-123",
            );
        record.item.revision = Some("2026-10-06T12:00:00Z".into());
        record.item.state = Some("completed".into());
        record.item.completed = true;
        runtime
            .block_on(store.seed_issue(&scope, "linear", record, None))
            .unwrap();
    }

    fn run(&self, args: &[&str]) -> std::process::Output {
        command(self.repo.path(), self.home.path(), args)
            .output()
            .unwrap()
    }

    fn ok(&self, args: &[&str]) {
        let output = self.run(args);
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// Turn on Auto through the served Work address.
    fn served_auto_on(&self) -> serde_json::Value {
        let status = self.run(&["server", "status"]);
        let status: serde_json::Value = serde_json::from_slice(&status.stdout).unwrap();
        let write = crate::lf::commands::write::Write::WorkAuto {
            work_id: self.registered.task.id.clone(),
            auto: true,
            reason: None,
            machine: None,
        };
        loopflow_execution::machine::client::Connection::open_at(Path::new(
            status["socket"].as_str().unwrap(),
        ))
        .unwrap()
        .request(crate::server::wire::Operation::Write(write))
        .unwrap()
        .result
    }

    fn auto_on(&self) {
        self.ok(&["work", "update", "INF-123", "--auto", "on"]);
    }

    /// Run `lf work run …` and wait for the run it started to stop.
    fn task_run(&self, args: &[&str]) -> Ran {
        self.ran(self.run(args))
    }

    /// `lf work run …` that must succeed, waited.
    fn task_run_ok(&self, args: &[&str]) {
        let ran = self.task_run(args);
        assert!(
            ran.success(),
            "{args:?} exited {:?}: {}",
            ran.code,
            ran.text
        );
    }

    /// Wait for the announced attempt, including its in-process retries.
    fn ran(&self, output: std::process::Output) -> Ran {
        let mut text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let printed = |label: &str| {
            text.split(label)
                .nth(1)
                .and_then(|rest| rest.split_whitespace().next())
                .map(str::to_owned)
        };
        let (Some(run_id), Some(log)) = (printed("running as Run "), printed("log:    ")) else {
            return Ran {
                code: output.status.code(),
                text,
            };
        };
        let db = rusqlite::Connection::open(self.home.path().join("loopflow.db")).unwrap();
        let mut process = None;
        let deadline = Instant::now() + Duration::from_secs(120);
        let code = loop {
            let (pid, ended, code): (Option<i32>, bool, Option<i32>) = db
                .query_row(
                    "SELECT pid,ended_at IS NOT NULL,exit_code FROM run_attempts WHERE run_id=?1 ORDER BY rowid DESC LIMIT 1",
                    [&run_id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .unwrap();
            // Completion can still be settling after the Graph records success.
            process = process.or(pid);
            // SAFETY: signal 0 only asks whether this fixture's process exists.
            if ended && process.is_none_or(|pid| unsafe { libc::kill(pid, 0) } == -1) {
                break code;
            }
            assert!(
                Instant::now() < deadline,
                "the run never stopped: {text}\n{}",
                fs::read_to_string(&log).unwrap_or_default()
            );
            std::thread::sleep(Duration::from_millis(50));
        };
        text.push_str(&fs::read_to_string(&log).unwrap_or_default());
        Ran { code, text }
    }

    fn finish_after_provider_observation(&self, args: &[&str]) {
        self.ok(args);
        assert_eq!(self.state(), "done");
        assert!(self.status()["completion"].is_null());
        let graph = self.graph();
        self.complete_in_linear();
        self.ok(&["task", "complete", "INF-123"]);
        assert_eq!(self.graph(), graph);
        assert_eq!(self.state(), "done");
    }

    fn graph(&self) -> serde_json::Value {
        self.status()["work"]["graph"].clone()
    }

    fn text_status(&self) -> String {
        String::from_utf8_lossy(&self.run(&["task", "status", "INF-123"]).stdout).to_string()
    }
}

fn at(step: &str) -> serde_json::Value {
    serde_json::json!({"kind": "at", "step": step})
}

fn at_breakpoint(position: &serde_json::Value, step: &str) -> bool {
    position["kind"] == "breakpoint"
        && position["step"] == step
        && position["arrival"]
            .as_str()
            .is_some_and(|id| !id.is_empty())
}

fn refusal(output: std::process::Output) -> String {
    assert!(!output.status.success());
    String::from_utf8_lossy(&output.stderr).to_string()
}

/// An `lf` that runs the real one, except that `flow show late` runs `script`.
fn lf_shim(dir: &Path, script: &str) -> PathBuf {
    let lf = dir.join("lf");
    fs::write(
        &lf,
        format!(
            "#!/bin/sh\ncase \"$*\" in *'flow show late'*)\n{script}\nesac\nexec '{}' \"$@\"\n",
            loopflow_test_support::lf_binary()
        ),
    )
    .unwrap();
    fs::set_permissions(&lf, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    lf
}

fn unplaced_issue(
    fixture: &GraphTask,
    branch: Option<&str>,
) -> loopflow_execution::work::task::Task {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let store = &fixture.registered.store;
    let scope = fixture
        .repo
        .path()
        .canonicalize()
        .unwrap()
        .display()
        .to_string();
    let mut observation: crate::test_linear_input::IssueFixture =
        loopflow_test_support::retained_task_input(
            &fixture.registered.database,
            &scope,
            &fixture.registered.task.identifier,
        );
    observation.item.id = "unplaced-issue".into();
    observation.item.identifier = Some("INF-124".into());
    observation.item.name = "Graph chosen at first run".into();
    observation.item.branch_name = branch.map(String::from);
    runtime
        .block_on(store.seed_issue(&scope, "linear", observation, None))
        .unwrap();
    runtime
        .block_on(store.get_task_by_issue("INF-124"))
        .unwrap()
        .unwrap()
}

#[test]
fn unplaced_task_shows_auto_in_status_and_work_show() {
    let fixture = GraphTask::new();
    let task = unplaced_issue(&fixture, None);
    let issue = task.identifier.as_str();
    for state in ["on", "off"] {
        let update = fixture.run(&["work", "update", issue, "--auto", state]);
        assert!(update.status.success(), "{update:?}");
        for (args, prefix) in [
            (["task", "status", issue], "Not checked out on "),
            (["work", "show", issue], "No live execution recorded here."),
        ] {
            let output = fixture.run(&args);
            assert!(output.status.success(), "{output:?}");
            let text = String::from_utf8_lossy(&output.stdout);
            let auto = format!("auto: {state} by ");
            assert!(
                text.lines()
                    .any(|line| line.contains(prefix) && line.contains(&auto)),
                "{text}"
            );
        }
    }
}

#[test]
fn checkout_leaves_graph_selection_to_the_first_run() {
    let fixture = GraphTask::new();
    let task = unplaced_issue(&fixture, None);
    let sqlite = &fixture.registered.store.sqlite;
    let wave = sqlite
        .get_wave(task.wave_id.as_ref().unwrap())
        .unwrap()
        .unwrap();
    let select = |checkout: &Path, name: &str| {
        fs::write(
            checkout.join(format!(".lf/graphs/{name}.yaml")),
            "- graph: proof\n- breakpoint: review\n",
        )
        .unwrap();
        fs::write(
            checkout
                .join(".lf/wave")
                .join(wave.slug())
                .join("config.yaml"),
            format!("graph: {name}\n"),
        )
        .unwrap();
    };
    select(fixture.repo.path(), "before-checkout");
    fixture.repo.stage_all();
    fixture.repo.commit("Select the Wave Graph before checkout");
    fixture.repo.push_new_branch("main");
    let placed = fixture.run(&[
        "task",
        "checkout",
        "INF-124",
        "--name",
        "first-graph",
        "--json",
    ]);
    assert!(placed.status.success(), "{placed:?}");
    let placed: serde_json::Value = serde_json::from_slice(&placed.stdout).unwrap();
    let checkout = Path::new(placed["worktree"].as_str().unwrap());
    assert!(loopflow_execution::store::task_work::task_work(
        sqlite,
        &task.id,
        crate::lf::navigation::command_merges
    )
    .unwrap()
    .graph
    .is_none());
    select(checkout, "at-first-run");
    fixture.task_run_ok(&["task", "run", "INF-124"]);
    let captured = loopflow_execution::store::task_work::task_work(
        sqlite,
        &task.id,
        crate::lf::navigation::command_merges,
    )
    .unwrap()
    .graph
    .unwrap();
    assert_eq!(captured.name, "at-first-run");
    assert!(at_breakpoint(
        &serde_json::to_value(&captured.position).unwrap(),
        "review"
    ));
    select(checkout, "after-first-run");
    fixture.task_run_ok(&["task", "run", "INF-124"]);
    let retained = loopflow_execution::store::task_work::task_work(
        sqlite,
        &task.id,
        crate::lf::navigation::command_merges,
    )
    .unwrap()
    .graph
    .unwrap();
    assert_eq!(retained.name, captured.name);
    assert_eq!(serde_json::to_value(&retained.position).unwrap(), at("end"));
}

#[test]
fn a_task_takes_up_its_waves_graph_and_keeps_the_one_it_named() {
    // Nothing named, no graph yet: the Wave default, stopping at its review.
    let task = GraphTask::new();
    task.task_run_ok(&["task", "run"]);
    let graph = task.graph();
    assert_eq!(graph["name"], "feature");
    assert!(at_breakpoint(&graph["position"], "review"));
    let output = task.run(&["task", "status", "INF-123", "--json"]);
    assert!(output.status.success(), "{output:?}");
    let status: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(status["task"].get("state").is_none());
    assert!(status["task"].get("graph").is_none());
    assert!(status["lifecycle"].is_string());
    assert_eq!(status["graph"], graph);
    assert_eq!(
        status["position"],
        serde_json::json!({"name": "feature", "step": "review"})
    );
    assert_eq!(status["next"], "lf run INF-123");
    drop(task);

    // A Task that named its own keeps it when later runs name nothing.
    let task = GraphTask::new();
    task.task_run_ok(&["task", "run", "INF-123", "findings"]);
    task.task_run_ok(&["task", "run", "INF-123"]);
    let graph = task.graph();
    assert_eq!(graph["name"], "findings");
    assert_eq!(graph["position"], at("end"));
}

#[test]
fn task_create_run_starts_the_graph_and_admits_the_request_as_first_turn() {
    let task = GraphTask::without_wave_graph(&[("claude", &holding_claude())]);
    fs::write(task.home.path().join("release"), "").unwrap();
    task.ok(&["set", "--global", "default_agent", "claude"]);
    // New Tasks branch from the remote's main, which carries the fixture Graphs.
    assert!(Command::new("git")
        .args(["push", "origin", "main"])
        .current_dir(task.repo.path())
        .output()
        .unwrap()
        .status
        .success());
    let db = rusqlite::Connection::open(task.home.path().join("loopflow.db")).unwrap();
    let tasks = || -> i64 {
        db.query_row("SELECT count(*) FROM tasks", [], |row| row.get(0))
            .unwrap()
    };
    // An unknown graph is refused before any Task exists.
    let before = tasks();
    let refused = task.run(&["task", "create", "never filed", "--run", "--graph", "nope"]);
    assert!(!refused.status.success());
    assert_eq!(tasks(), before);

    let request = "fix the flaky retry test\n\nIt fails one run in ten.";
    let output = task.run(&[
        "task", "create", request, "--run", "--graph", "feature", "--json",
    ]);
    let receipt: serde_json::Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stderr)));
    let ran = task.ran(output);
    assert!(ran.success(), "{}", ran.text);
    let issue = receipt["task"]["identifier"].as_str().unwrap();
    assert_eq!(receipt["task"]["title"], "fix the flaky retry test");
    assert_eq!(receipt["task"]["description"], request);
    assert_eq!(receipt["graph"], "feature");
    // Creation returns when the Graph registers, before its first step finishes.
    wait_for("the created Task to reach review", || {
        at_breakpoint(
            &task.status_for(issue)["work"]["graph"]["position"],
            "review",
        )
    });
    let status = task.status_for(issue);
    let graph = &status["work"]["graph"];
    assert_eq!(graph["name"], "feature");
    assert!(at_breakpoint(&graph["position"], "review"));
    // The admitted primary conversation opens with the request, word for word.
    let session = receipt["session_id"].as_str().unwrap();
    let first_turn: String = db
        .query_row(
            "SELECT request FROM agent_sessions WHERE id=?1",
            [session],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(first_turn, request);
    let primary: String = db
        .query_row(
            "SELECT session_id FROM task_primary_sessions WHERE task_id=?1",
            [receipt["task"]["id"].as_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(primary, session);

    // `-b` runs to the end headless and returns no conversation to open.
    let output = task.run(&[
        "-b", "task", "create", "headless", "--run", "--graph", "proof", "--json",
    ]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let receipt: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(receipt["session_id"].is_null(), "{receipt}");
    assert_eq!(receipt["graph"], "proof");
    let status = task.status_for(receipt["task"]["identifier"].as_str().unwrap());
    assert_eq!(status["work"]["graph"]["position"], at("end"));
    assert_eq!(status["status"], "idle");
    assert!(status["completion"].is_null());

    // A run that fails still reports the filed Task, so nothing files it twice.
    let before = tasks();
    let output = task.run(&[
        "-b", "task", "create", "fails", "--run", "--graph", "gate", "--json",
    ]);
    assert!(!output.status.success());
    let receipt: serde_json::Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stderr)));
    assert_eq!(receipt["task"]["title"], "fails");
    assert_eq!(receipt["graph"], "gate", "{receipt}");
    assert_eq!(receipt["milestone"], "started", "{receipt}");
    assert!(receipt["session_id"].is_null(), "{receipt}");
    assert_eq!(tasks(), before + 1);
}

#[test]
fn continuing_the_last_breakpoint_reaches_end_without_a_pr() {
    let task = GraphTask::new();
    task.task_run_ok(&["task", "run", "INF-123", "findings"]);
    let graph = task.graph();
    assert_eq!(graph["name"], "findings");
    assert!(at_breakpoint(&graph["position"], "findings"));
    assert_eq!(task.state(), "active");
    let status = task.text_status();
    assert!(
        status.contains("Graph findings: At breakpoint findings."),
        "{status}"
    );
    assert_eq!(support::recorded_graphs(task.home.path()).len(), 1);
    task.repo
        .create_file("findings.md", "Accepted recommendation\n");
    task.repo.stage_all();
    task.repo.commit("Record research findings");
    task.repo
        .create_file("draft.md", "Retained working notes\n");
    task.finish_after_provider_observation(&["task", "run", "INF-123"]);
    assert_eq!(task.graph()["position"], at("end"));
    assert_eq!(
        fs::read_to_string(task.repo.path().join("draft.md")).unwrap(),
        "Retained working notes\n"
    );
    assert!(task.repo.path().join("findings.md").exists());
    // Nothing remained to run.
    assert_eq!(support::recorded_graphs(task.home.path()).len(), 1);
    // Reaching the end completes research without creating a PR.
    assert_eq!(task.state(), "done");
    assert!(task.status()["pr"].is_null());
    let error = refusal(task.run(&["task", "run", "INF-123"]));
    assert!(error.contains("is done"), "{error}");
    assert!(task.text_status().contains("Graph findings: At its end."));
}

#[test]
fn a_run_continues_after_the_step_it_stopped_at_and_from_goes_back_or_skips() {
    let task = GraphTask::new();
    fs::write(
        task.repo.path().join(".lf/graphs/late.yaml"),
        "- cmd: task sync --plan\n",
    )
    .unwrap();
    task.task_run_ok(&["task", "run", "INF-123", "gated"]);
    assert!(at_breakpoint(&task.graph()["position"], "review"));
    // The next run continues after review and stops before accepted.
    task.task_run_ok(&["task", "run", "INF-123"]);
    assert!(at_breakpoint(&task.graph()["position"], "accepted"));
    assert_eq!(support::recorded_graphs(task.home.path()).len(), 2);
    // Going straight to the marker records a new visit without replaying proof.
    task.task_run_ok(&["task", "run", "INF-123", "--from", "review"]);
    assert!(at_breakpoint(&task.graph()["position"], "review"));
    let graphs = support::recorded_graphs(task.home.path());
    assert_eq!(graphs.len(), 3);
    assert!(graphs[2].1.is_empty());
    task.task_run_ok(&["task", "run", "INF-123", "--from", "proof"]);
    assert!(at_breakpoint(&task.graph()["position"], "review"));
    assert_eq!(support::recorded_graphs(task.home.path()).len(), 4);
    // Skip ahead to accepted.
    task.task_run_ok(&["task", "run", "INF-123", "--from", "accepted"]);
    assert!(at_breakpoint(&task.graph()["position"], "accepted"));
    let error = refusal(task.run(&["task", "run", "INF-123", "--from", "nowhere"]));
    assert!(
        error.contains("graph gated has no step \"nowhere\""),
        "{error}"
    );
    assert!(error.contains("review"), "{error}");
    // Taking up another graph starts it over.
    task.task_run_ok(&["task", "run", "INF-123", "findings"]);
    let graph = task.graph();
    assert_eq!(graph["name"], "findings");
    assert!(at_breakpoint(&graph["position"], "findings"));
}

#[test]
fn lf_graph_in_the_worktree_does_not_move_the_task() {
    let task = GraphTask::new();
    task.task_run_ok(&["task", "run", "INF-123", "gated"]);
    let before = task.graph();
    task.ok(&["-b", "flow", "run", "land-proof"]);
    task.ok(&["-b", "--work", "INF-123", "flow", "run", "land-proof"]);
    assert_eq!(support::recorded_graphs(task.home.path()).len(), 3);
    assert_eq!(task.graph(), before);
}

/// The last Graph run recorded, as a mark for [`attempts`].
fn last_graph(home: &Path) -> i64 {
    rusqlite::Connection::open(home.join("loopflow.db"))
        .unwrap()
        .query_row(
            "SELECT COALESCE(MAX(rowid),0) FROM run_attempts",
            [],
            |row| row.get(0),
        )
        .unwrap()
}

/// The Graph runs recorded after `mark`, by how they ended, oldest first.
fn attempts(home: &Path, mark: i64) -> Vec<String> {
    let db = rusqlite::Connection::open(home.join("loopflow.db")).unwrap();
    let mut rows = db
        .prepare(
            "SELECT CASE WHEN ended_at IS NULL THEN 'running' WHEN exit_code=0 THEN 'succeeded'
                 WHEN exit_code=130 AND error IS NULL THEN 'interrupted' ELSE 'failed' END
             FROM run_attempts WHERE rowid>?1 ORDER BY rowid",
        )
        .unwrap();
    let outcomes = rows
        .query_map([mark], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    outcomes
}

#[test]
fn a_run_that_ended_waiting_on_a_limit_starts_again_at_that_step_without_replaying_the_done_ones() {
    let mut task = GraphTask::new();
    let failed = task.task_run(&["task", "run", "INF-123", "held"]);
    assert!(!failed.success(), "{}", failed.text);
    drop(task.server);
    let db = rusqlite::Connection::open(task.home.path().join("loopflow.db")).unwrap();
    let steps_of_latest_graph = || -> Vec<String> {
        db.prepare(
            "SELECT (SELECT json_extract(n.value,'$.label') FROM json_each(g.compiled,'$.steps') n
                     WHERE json_extract(n.value,'$.key')=s.node)
             FROM run_steps s JOIN run_attempts g ON g.lf_process_id=s.graph_lf_process_id
             WHERE g.rowid=(SELECT MAX(rowid) FROM run_attempts) ORDER BY s.seq",
        )
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
    };
    let steps = steps_of_latest_graph();
    assert_eq!(
        steps,
        [
            "sync --plan",
            "flow show late",
            "flow show late",
            "flow show late"
        ]
    );
    // The step ended waiting on a limit; the wait is over.
    let waiting: String = db
        .query_row(
            "SELECT lf_process_id FROM run_steps WHERE graph_lf_process_id=
                (SELECT lf_process_id FROM run_attempts ORDER BY rowid DESC LIMIT 1)
             ORDER BY seq DESC LIMIT 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    db.execute(
        "INSERT INTO agent_limit_recoveries(lf_process_id,provider,reason,retry_at,updated_at)
         VALUES(?1,'claude','rejected: five_hour',1,1)",
        [&waiting],
    )
    .unwrap();
    // Record the server's restart without running it, so the explicit run
    // below is the only Graph that starts.
    let bin = tempfile::tempdir().unwrap();
    let (lf, _) = restart_recorder(bin.path());
    task.server = MachineServer::start_with_path(
        lf.to_str().unwrap(),
        task.home.path(),
        &std::env::var("PATH").unwrap(),
    );
    let read = command(
        task.repo.path(),
        task.home.path(),
        &["task", "status", "INF-123"],
    )
    .output()
    .unwrap();
    assert!(String::from_utf8_lossy(&read.stdout).contains("ended while waiting to retry claude"));

    let again = task.task_run(&["task", "run", "INF-123"]);
    assert!(!again.success(), "{}", again.text);
    let steps = steps_of_latest_graph();
    assert_eq!(steps, ["flow show late"; 3]);
}

#[test]
fn pause_cancels_a_scheduled_limit_retry() {
    let task = GraphTask::new();
    let stopped = task.task_run(&["task", "run", "INF-123", "held"]);
    assert!(!stopped.success(), "{}", stopped.text);

    let store = &task.registered.store.sqlite;
    let id = &task.registered.task.id;
    let graph = store.task_graphs(id).unwrap().pop().unwrap();
    let step = &graph.latest().unwrap().run.id;
    let retry_at = loopflow_storage::rows::now_unix() + 3600;
    store
        .record_agent_limit_recovery(step, "claude", "five_hour", Some(retry_at), None)
        .unwrap();
    let scheduled = || {
        store
            .tasks_past_a_limit_wait(retry_at)
            .unwrap()
            .contains(id)
    };
    assert!(scheduled());

    task.ok(&["task", "pause", "INF-123"]);
    assert!(!scheduled());
}

/// An `lf` that records the restart the server would start, with the
/// agent settings it saw, in place of running it. Returns it and its record.
fn restart_recorder(bin: &Path) -> (PathBuf, PathBuf) {
    let restarts = bin.join("restarts");
    let lf = bin.join("lf");
    fs::write(
        &lf,
        format!(
            "#!/bin/sh\ncase \"$*\" in *'task run INF-123')\n  printf '%s\\n' \"$*|$LF_AGENT_OVERRIDE|$LF_SETTINGS\" > '{}'.$$; mv '{}'.$$ '{}'; exit 0;;\nesac\nexec '{}' \"$@\"\n",
            restarts.display(),
            restarts.display(),
            restarts.display(),
            loopflow_test_support::lf_binary()
        ),
    )
    .unwrap();
    fs::set_permissions(&lf, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    (lf, restarts)
}

/// What the server starts for a run of `graph` that ended waiting on a
/// limit with `recorded` as its explicit agent, when that reader exported its
/// own choice: the restart's arguments and the agent settings it saw.
fn restart_of_a_finished_wait(graph: &str, recorded: Option<&str>) -> String {
    let task = GraphTask::new();
    let failed = task.task_run(&["task", "run", "INF-123", graph]);
    assert!(!failed.success(), "{}", failed.text);
    drop(task.server);
    let db = rusqlite::Connection::open(task.home.path().join("loopflow.db")).unwrap();
    let waiting: String = db
        .query_row(
            "SELECT lf_process_id FROM run_steps WHERE graph_lf_process_id=
                (SELECT lf_process_id FROM run_attempts ORDER BY rowid DESC LIMIT 1)
             ORDER BY seq DESC LIMIT 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    db.execute(
        "INSERT INTO agent_limit_recoveries(lf_process_id,provider,reason,retry_at,agent,updated_at)
         VALUES(?1,'claude','rejected: five_hour',1,?2,1)",
        rusqlite::params![waiting, recorded],
    )
    .unwrap();

    let bin = tempfile::tempdir().unwrap();
    let (lf, restarts) = restart_recorder(bin.path());
    let read = command(
        task.repo.path(),
        task.home.path(),
        &["task", "status", "INF-123"],
    )
    .env("LF_BIN", &lf)
    .env("LF_AGENT_OVERRIDE", "codex:reader")
    .env("LF_SETTINGS", "agent: codex:reader")
    .output()
    .unwrap();
    assert!(
        read.status.success(),
        "{}",
        String::from_utf8_lossy(&read.stderr)
    );
    assert!(!restarts.exists());
    let _server = MachineServer::start_with_path(
        lf.to_str().unwrap(),
        task.home.path(),
        &std::env::var("PATH").unwrap(),
    );
    wait_for("the restart", || restarts.exists());
    fs::read_to_string(restarts).unwrap().trim().to_string()
}

#[test]
fn a_restarted_wait_keeps_its_explicit_agent() {
    assert_eq!(
        restart_of_a_finished_wait("held-review", Some("claude:opus")),
        "--agent claude:opus task run INF-123||{}"
    );
}

#[test]
fn a_restarted_wait_with_no_explicit_agent_ignores_the_readers() {
    assert_eq!(
        restart_of_a_finished_wait("held-review", None),
        "task run INF-123||{}"
    );
}

/// With no stop for a person ahead the run may merge; it is carried again
/// as `lf work run` all the same.
#[test]
fn an_auto_tasks_restarted_wait_keeps_its_explicit_agent() {
    assert_eq!(
        restart_of_a_finished_wait("held", Some("claude:opus")),
        "--agent claude:opus task run INF-123||{}"
    );
}

/// November 12: a step refused by a usage limit, with no agent to move to, was
/// relaunched three times into the same refusal.
#[test]
fn a_run_stopped_by_a_usage_limit_is_not_started_again() {
    let task = GraphTask::new();
    // The failing step ends having recorded that a limit left it nowhere to go.
    let reason = format!(
        "codex_error: You’ve hit your usage limit{}there is no `agents` list",
        loopflow_execution::ops::task_execution::STOPPED
    );
    let lf = task.home.path().join("lf-limit-fixture");
    fs::write(
        &lf,
        format!(
            r#"#!/usr/bin/env python3
import os, sqlite3, subprocess, sys
binary = {binary}
if sys.argv[-3:] != ['flow', 'show', 'late']:
    os.execv(binary, [binary, *sys.argv[1:]])
code = subprocess.call([binary, *sys.argv[1:]])
db = sqlite3.connect(os.path.join(os.environ['LF_HOME'], 'loopflow.db'), timeout=30)
with db:
    db.execute(
        "INSERT INTO agent_limit_recoveries(lf_process_id,provider,reason,updated_at) "
        "SELECT s.lf_process_id,'codex',?,1 FROM run_steps s WHERE s.graph_lf_process_id="
        "(SELECT lf_process_id FROM run_attempts ORDER BY rowid DESC LIMIT 1) "
        "ORDER BY s.seq DESC LIMIT 1",
        [{reason}],
    )
sys.exit(code)
"#,
            binary = serde_json::to_string(&loopflow_test_support::lf_binary()).unwrap(),
            reason = serde_json::to_string(&reason).unwrap(),
        ),
    )
    .unwrap();
    fs::set_permissions(&lf, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let output = command(
        task.repo.path(),
        task.home.path(),
        &["-b", "task", "run", "INF-123", "held-review"],
    )
    .env("LF_BIN", &lf)
    .output()
    .unwrap();
    let ran = task.ran(output);
    assert!(!ran.success(), "{}", ran.text);
    assert!(
        ran.text.contains(
            "stopped after a provider refusal at flow show late: codex_error: You’ve hit your usage limit. there is no `agents` list; `lf run INF-123` starts the run again at it"
        ),
        "{}",
        ran.text
    );
    assert!(!ran.text.contains("starting it again"), "{}", ran.text);
    assert_eq!(support::recorded_graphs(task.home.path()).len(), 1);
    // `-b` writes no auto; nothing starts the stopped run again.
    for _ in 0..2 {
        let status = task.text_status();
        assert!(!status.contains("auto:"), "{status}");
        assert!(
            status.contains("stopped after a provider refusal"),
            "{status}"
        );
        assert!(status.contains("there is no `agents` list"), "{status}");
        assert!(
            status.contains("`lf run INF-123` starts the run again at it"),
            "{status}"
        );
    }
    assert_eq!(support::recorded_graphs(task.home.path()).len(), 1);

    // Once capacity is available, a manual run picks up the refused step; with
    // auto off it waits at review for a person.
    task.ok(&["work", "update", "INF-123", "--auto", "off"]);
    fs::write(
        task.repo.path().join(".lf/graphs/late.yaml"),
        "- cmd: task sync --plan\n",
    )
    .unwrap();
    task.task_run_ok(&["task", "run", "INF-123"]);
    let graphs = support::recorded_graphs(task.home.path());
    assert_eq!(graphs.len(), 2);
    assert_eq!(graphs[0].1.len(), 2);
    assert_eq!(graphs[1].1.len(), 1);
    assert_eq!(graphs[1].1[0]["label"], "flow show late");
    assert!(at_breakpoint(&task.graph()["position"], "review"));
}

/// `worker`: one `implement` step, then a person's review.
fn define_worker_graph(task: &GraphTask) {
    task.repo.create_file(
        ".lf/graphs/worker.yaml",
        "- implement\n- breakpoint: review\n",
    );
    task.repo.stage_all();
    task.repo.commit("Define a worker followed by a review");
}

fn opencode_stand_in() -> String {
    include_str!("../../../loopflow-execution/tests/support/opencode_cli.py")
        .replace("__WAIT__", "False")
        .replace(
            "Path(__file__).resolve().parent.parent",
            "Path(os.environ['LF_HOME'])",
        )
}

fn antigravity_stand_in() -> String {
    include_str!("../../../loopflow-execution/tests/support/agy_cli.py").replace(
        "Path(__file__).resolve().parent.parent",
        "Path(os.environ['LF_HOME'])",
    )
}

fn pi_stand_in() -> String {
    format!(
        "#!/usr/bin/python3 -I\n{}",
        include_str!("../../../loopflow-execution/src/harness/testdata/pi_rpc.py").replace(
            "Path.cwd() / \"pi-conversation.jsonl\"",
            "Path(os.environ['LF_HOME']) / (os.environ['LF_CAPTURE_KEY'] + '.jsonl')"
        )
    )
}

/// Agent selection, executable and final answer for one worker.
fn worker(harness: HarnessKind) -> (&'static str, String, &'static str) {
    match harness {
        HarnessKind::Claude => ("claude", holding_claude(), "Held."),
        HarnessKind::Codex => (
            "codex",
            support::codex_app_server_script("Worker finished.", ""),
            "Worker finished.",
        ),
        HarnessKind::OpenCode => (
            "opencode:opencode/fixture",
            opencode_stand_in(),
            "Fixture completed.",
        ),
        HarnessKind::Pi => ("pi:fixture/model", pi_stand_in(), "answer 1:"),
        HarnessKind::Antigravity => ("agy", antigravity_stand_in(), "answer to:"),
    }
}

/// One `implement` step on each stand-in: it settles and the Graph moves on,
/// with its answer, native thread and usage recorded. Compare the receipts
/// from both sides of the conversation with what each hook actually renders.
#[test]
fn task_steer_skips_sending_session_on_every_harness() {
    for harness in HarnessKind::ALL {
        let provider = harness.as_str();
        let (agent, script, answer) = worker(harness);
        let task = GraphTask::with_tools(&[(provider, &script)]);
        define_worker_graph(&task);
        let home = task.home.path();
        fs::write(home.join("release"), "").unwrap();
        // Each stand-in runs the hooks lf gave its harness around one tool.
        fs::write(
            home.join("tool_turn.py"),
            include_str!("../../../loopflow-execution/tests/support/tool_turn.py"),
        )
        .unwrap();

        let started = task.run(&["task", "run", "INF-123", "worker", "-a", agent]);
        wait_for("the worker's tool", || home.join("holding").exists());
        let store = &task.registered.store.sqlite;
        let scope = loopflow_storage::session::PrimaryScope::Task(task.registered.task.id.clone());
        let primary = store.primary_session(&scope).unwrap().unwrap().id;
        let primary = primary.as_str();
        let started_at =
            loopflow_execution::process::os_process::process_started_at(std::process::id())
                .unwrap()
                .unwrap();
        let adapter = loopflow_storage::test_fixture::attach_steer_session(
            store, primary, "native", started_at,
        );
        let context = fs::read_to_string(home.join("hook-context")).unwrap();
        let worker = context
            .split_once("This Session: ")
            .unwrap()
            .1
            .lines()
            .next()
            .unwrap();
        let check = |receipt: serde_json::Value, expected: &[&str]| {
            let sessions = receipt["delivery"]["sessions"].as_array().unwrap();
            let actual: Vec<_> = sessions
                .iter()
                .map(|s| s["session"].as_str().unwrap())
                .collect();
            assert_eq!(actual.len(), expected.len(), "{provider}: {receipt}");
            assert!(
                expected.iter().all(|id| actual.contains(id)),
                "{provider}: {receipt}"
            );
        };
        let json = |output: std::process::Output| {
            assert!(output.status.success(), "{provider}: {output:?}");
            serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
        };
        let caller = serde_json::json!({"session_id":primary, "origin_exec_id":loopflow_model::id::LfProcessId::new()});
        let sent = command(
            task.repo.path(),
            home,
            &["steer", "INF-123", "FROM_PRIMARY", "--json"],
        )
        .env("LF_AGENT_CALLER", caller.to_string())
        .output()
        .unwrap();
        check(json(sent), &[worker]);
        assert!(!store.has_undelivered_steers(primary).unwrap());
        assert_eq!(
            json(task.run(&["session", "steers", primary, "--json"]))["pending"],
            0
        );
        let primary_hook = || {
            loopflow_execution::steer::claim(
                store,
                task.repo.path(),
                &adapter,
                "native",
                loopflow_execution::steer::NativeBoundary::Turn,
            )
            .unwrap()
        };
        assert!(primary_hook().is_none());
        check(
            json(task.run(&["steer", "INF-123", "FROM_OUTSIDE", "--json"])),
            &[primary, worker],
        );
        // Run inside the provider's tool environment, including Codex's thread settings.
        fs::write(
            home.join("tool.sh"),
            format!(
                r#"set -eu
"{lf}" steer INF-123 FROM_WORKER --json > "$LF_HOME/from-worker"
"{lf}" steer "{worker}" SELF_DIRECT --json > "$LF_HOME/self-direct"
"#,
                lf = loopflow_test_support::lf_binary()
            ),
        )
        .unwrap();
        fs::write(home.join("tool-done"), "").unwrap();
        let ran = task.ran(started);
        assert!(ran.success(), "{provider}: {}", ran.text);
        assert!(
            at_breakpoint(&task.graph()["position"], "review"),
            "{provider}"
        );
        let graphs = support::recorded_graphs(task.home.path());
        assert_eq!(graphs.len(), 1, "{provider}");
        assert_eq!(graphs[0].1.len(), 1, "{provider}");

        let db = rusqlite::Connection::open(task.home.path().join("loopflow.db")).unwrap();
        let (session, thread): (String, String) = db
            .query_row(
                "SELECT id, provider_thread FROM agent_sessions
                 WHERE task_id=?1 AND provider=?2 AND skill='implement'
                   AND interactive=0 AND completed_at IS NOT NULL",
                rusqlite::params![task.registered.task.id.as_str(), provider],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert!(!thread.is_empty(), "{provider}");
        let history = task.run(&["session", "show", &session, "--final"]);
        assert!(
            history.status.success(),
            "{provider}: {}",
            String::from_utf8_lossy(&history.stderr)
        );
        assert!(
            String::from_utf8_lossy(&history.stdout).contains(answer),
            "{provider}: missing worker answer"
        );

        assert_eq!(worker, session);
        assert!(
            context.contains("This Session's Task: INF-123"),
            "{provider}: {context}",
        );
        let steer = fs::read_to_string(home.join("hook-steer")).unwrap();
        for direction in ["FROM_PRIMARY", "FROM_OUTSIDE", "SELF_DIRECT"] {
            assert!(steer.contains(direction), "{provider}: {steer}");
        }
        assert!(!steer.contains("FROM_WORKER"), "{provider}: {steer}");
        for (file, reader) in [("from-worker", primary), ("self-direct", worker)] {
            check(
                serde_json::from_slice(&fs::read(home.join(file)).unwrap()).unwrap(),
                &[reader],
            );
        }
        let heard = primary_hook().unwrap().text;
        for direction in ["FROM_OUTSIDE", "FROM_WORKER", "FROM_PRIMARY", "SELF_DIRECT"] {
            assert_eq!(
                heard.contains(direction),
                matches!(direction, "FROM_OUTSIDE" | "FROM_WORKER"),
                "{provider}: {heard:?}"
            );
        }

        let runs = task.run(&["usage", "--days", "0", "--work", "INF-123", "--json"]);
        let runs: serde_json::Value = serde_json::from_slice(&runs.stdout).unwrap();
        let usage = runs
            .as_array()
            .unwrap()
            .iter()
            .find(|run| run["session_id"] == session.as_str())
            .map(|run| &run["usage"]);
        // Pi's stand-in counts its one model call its own way.
        let (input, output) = if provider == "pi" { (10, 3) } else { (20, 5) };
        assert!(
            usage.is_some_and(|u| u["input_tokens"] == input && u["output_tokens"] == output),
            "{provider}: {usage:?}",
        );
    }
}

/// A second attempt would only ask again. The next run hears the answer as a steer.
#[test]
fn a_question_with_nobody_there_ends_the_step() {
    for harness in HarnessKind::ALL {
        let provider = harness.as_str();
        let (agent, script, answer) = worker(harness);
        let task = GraphTask::with_tools(&[(provider, &script)]);
        define_worker_graph(&task);
        let home = task.home.path();
        fs::write(home.join("ask-question"), "").unwrap();
        fs::write(home.join("release"), "").unwrap();

        let asked = task.task_run(&["task", "run", "INF-123", "worker", "-a", agent]);
        let reason = "asked a question with nobody there to answer it: Use the fixture?";
        match harness {
            // agy 1.6.6 reports ask_question as an unknown step with no input.
            HarnessKind::Antigravity => {
                assert!(asked.success(), "{provider}: {}", asked.text);
                assert!(
                    at_breakpoint(&task.graph()["position"], "review"),
                    "{provider}"
                );
                continue;
            }
            HarnessKind::Codex => assert_eq!(
                fs::read_to_string(home.join("interrupt-id"))
                    .unwrap()
                    .trim(),
                "4"
            ),
            HarnessKind::Claude | HarnessKind::OpenCode | HarnessKind::Pi => {}
        }
        assert!(
            !asked.success() && asked.text.contains(reason),
            "{provider}: {}",
            asked.text
        );
        assert!(
            asked
                .text
                .contains("answer with `lf steer INF-123 \"…\"`, then `lf run INF-123`"),
            "{provider}: {}",
            asked.text
        );
        assert!(
            !asked.text.contains("starting it again"),
            "{provider}: {}",
            asked.text
        );
        assert_eq!(support::recorded_graphs(home).len(), 1, "{provider}");
        assert_eq!(task.graph()["position"]["running"], false, "{provider}");
        assert!(!asked.text.contains("?."), "{provider}: {}", asked.text);
        let status = task.text_status();
        assert!(status.contains(reason), "{provider}: {status}");
        assert!(
            status.contains("answer with `lf steer INF-123 \"…\"`, then `lf run INF-123`"),
            "{provider}: {status}"
        );
        assert!(
            !status.contains("launch fresh work"),
            "{provider}: {status}"
        );
        assert!(!status.contains(answer), "{provider}: {status}");

        // The answer reaches the conversation the next run starts.
        task.ok(&["steer", "INF-123", "USE_THE_FIXTURE"]);
        fs::remove_file(home.join("ask-question")).unwrap();
        fs::write(
            home.join("tool_turn.py"),
            include_str!("../../../loopflow-execution/tests/support/tool_turn.py"),
        )
        .unwrap();
        fs::write(home.join("tool-done"), "").unwrap();
        task.task_run_ok(&["task", "run", "INF-123", "-a", agent]);
        assert!(
            at_breakpoint(&task.graph()["position"], "review"),
            "{provider}"
        );
        let heard = ["hook-context", "hook-steer"]
            .map(|hook| fs::read_to_string(home.join(hook)).unwrap())
            .join("\n");
        assert!(heard.contains("USE_THE_FIXTURE"), "{provider}: {heard}");
    }
}

#[test]
fn a_question_survives_codex_disconnect_after_async_interrupt() {
    let (agent, script, _) = worker(HarnessKind::Codex);
    let task = GraphTask::with_tools(&[("codex", &script)]);
    define_worker_graph(&task);
    let home = task.home.path();
    fs::write(home.join("ask-question"), "").unwrap();
    fs::write(home.join("async-disconnect"), "").unwrap();
    let asked = task.task_run(&["task", "run", "INF-123", "worker", "-a", agent]);
    assert!(
        !asked.success() && asked.text.contains("Use the fixture?"),
        "{}",
        asked.text
    );
    assert_eq!(
        fs::read_to_string(home.join("interrupt-id"))
            .unwrap()
            .trim(),
        "4"
    );
    assert_eq!(support::recorded_graphs(home).len(), 1);
    assert!(task.text_status().contains("Use the fixture?"));
}

/// The tool's shell exits after starting a background build in its own group.
/// Only the worker's OS session still ties that build to the Task.
#[test]
fn interrupt_stops_a_reparented_build_in_the_workers_session() {
    interrupt_worker_build(false);
}

#[test]
fn pause_during_interrupt_holds_the_interrupted_step() {
    interrupt_worker_build(true);
}

fn interrupt_worker_build(pause: bool) {
    use loopflow_execution::process::OsProcess;
    use loopflow_execution::store::ProcessIdentityEvidence;

    let task = GraphTask::with_tools(&[("claude", &holding_claude())]);
    define_worker_graph(&task);
    let home = task.home.path();
    let _writer = hold_build_jobs(home);

    let started = task.run(&["task", "run", "INF-123", "worker", "-a", "claude"]);
    assert!(started.status.success(), "{started:?}");
    // The provider reports "holding" after the tool's shell has exited.
    wait_for("the worker's turn", || home.join("holding").exists());
    let build = worker_job(home, "build");
    let daemon = worker_job(home, "daemon");
    assert_eq!(build.pgid, build.pid);

    let store = &task.registered.store.sqlite;
    let id = &task.registered.task.id;
    let cursor = store.task_graph_record(id).unwrap().unwrap();
    if pause {
        // The interrupt is recorded, but its provider cannot close until
        // the attachment fence opens. Start pause inside that interval.
        let worker = store.task_worker_agents(id).unwrap().pop().unwrap();
        let fence = store.begin_agent_settlement(&worker).unwrap().unwrap();
        let before = interrupt_rows(home);
        task.ok(&["task", "interrupt", "INF-123"]);
        assert_eq!(interrupt_rows(home), before + 1);
        let mut pausing = command(task.repo.path(), home, &["task", "pause", "INF-123"])
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let lock = home
            .join("workspace-locks")
            .join(format!("pause-{id}.lock"));
        wait_for("pause to reach the stopping worker", || {
            assert!(pausing.try_wait().unwrap().is_none());
            lock.exists()
        });
        drop(fence);
        let output = pausing.wait_with_output().unwrap();
        assert!(output.status.success(), "{output:?}");
    } else {
        task.ok(&["task", "interrupt", "INF-123"]);
    }
    let stopped = task.ran(started);
    assert_eq!(stopped.code, Some(130), "{}", stopped.text);
    let live = |job: &OsProcess| {
        OsProcess::read(job.pid)
            .unwrap()
            .is_some_and(|p| p.evidence(job.started_at) == ProcessIdentityEvidence::Live)
    };
    assert_eq!(task.status()["execution"]["state"], "idle");
    assert!(!live(&build), "build survived the worker");
    assert!(live(&daemon), "interrupt stopped a detached service");
    if pause {
        assert_eq!(task.state(), "idle");
        assert_eq!(store.task_graph_record(id).unwrap().unwrap(), cursor);
        assert!(store.task_pause(id).unwrap().is_some());
    }
}

/// Invoke pause from an independent CLI while the process being paused is
/// still inside the launch or Git operation that called this fixture.
fn lf_fixture(task: &GraphTask, path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    let script = format!(
        r#"#!/usr/bin/env python3
import json, os, subprocess, sys
lf = {binary}
env = {{k: v for k, v in os.environ.items() if not k.startswith(('LF_', 'GIT_'))}}
env.update(LF_HOME={home}, LF_BIN=lf)
repo = {repo}
def task(*args):
    return subprocess.run([lf, 'task', *args], cwd=repo, env=env,
                          stdin=subprocess.DEVNULL, capture_output=True, text=True)

{body}
"#,
        home = serde_json::json!(task.home.path()),
        binary = serde_json::json!(loopflow_test_support::lf_binary()),
        repo = serde_json::json!(task.repo.path()),
    );
    fs::write(path, script).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn pause_during_commit_finishes_the_commit_and_stops_before_the_next_step() {
    let task = GraphTask::new();
    task.repo.create_file(
        ".lf/graphs/commit-then-sync.yaml",
        "- cmd: commit --no-push -m drain\n- cmd: task sync --plan\n",
    );
    task.repo.create_file("feature.txt", "commit this change");
    let hook = task.repo.path().join(".git/hooks/pre-commit");
    task.publish(false);
    lf_fixture(
        &task,
        &hook,
        r#"paused = task('pause', 'INF-123')
assert paused.returncode == 0, paused.stderr
assert 'pausing' in paused.stdout and 'finishing' in paused.stdout, paused.stdout
status = task('status', 'INF-123', '--json')
assert status.returncode == 0, status.stderr
graph = json.loads(status.stdout)['graph']
assert graph['control'] == {'action': 'pausing', 'label': 'Pausing: commit --no-push -m drain'}, graph
sentence = graph['sentence']
assert 'commit --no-push -m drain is finishing' in sentence, sentence
result = task('run', 'INF-123')
assert result.returncode != 0 and 'still finishing' in result.stderr, result"#,
    );

    let ran = task.task_run(&["-b", "task", "run", "INF-123", "commit-then-sync"]);
    assert_eq!(ran.code, Some(130), "{}", ran.text);
    assert_eq!(
        loopflow_execution::git::git_stdout(task.repo.path(), &["log", "-1", "--format=%s"])
            .unwrap()
            .trim(),
        "drain"
    );
    let graphs = support::recorded_graphs(task.home.path());
    assert_eq!(graphs.len(), 1);
    assert_eq!(graphs[0].1.len(), 1, "the next command started");
    assert_eq!(task.state(), "idle");
    let paused = task.graph();
    assert_eq!(paused["position"]["at"], "sync --plan");
    assert_eq!(
        paused["control"],
        serde_json::json!({"action": "run", "label": "Run: sync --plan"})
    );
    let status = task.run(&["task", "status", "INF-123"]);
    let status = String::from_utf8_lossy(&status.stdout);
    assert!(
        status.contains(
            "commit --no-push -m drain finished; the Task is paused before its next step"
        ),
        "{status}"
    );
    task.task_run_ok(&["task", "run", "INF-123"]);
    assert_eq!(task.graph()["position"], at("end"));
    let graphs = support::recorded_graphs(task.home.path());
    assert_eq!(graphs.len(), 2);
    assert_eq!(
        graphs[1].1.len(),
        1,
        "task run must run only task sync --plan, not rerun commit --no-push -m drain"
    );
}

#[test]
fn draining_command_before_breakpoint_arrives_under_pause_hold() {
    let task = GraphTask::new();
    task.repo.create_file(
        ".lf/graphs/commit-demo.yaml",
        "- cmd: commit --no-push -m drain\n- breakpoint: review\n",
    );
    task.repo.create_file("feature.txt", "commit this change");
    let hook = task.repo.path().join(".git/hooks/pre-commit");
    task.publish(false);
    lf_fixture(
        &task,
        &hook,
        r#"paused = task('pause', 'INF-123')
assert paused.returncode == 0, paused.stderr"#,
    );

    let ran = task.task_run(&["task", "run", "INF-123", "commit-demo"]);
    assert!(ran.success(), "{}", ran.text);
    assert_eq!(
        loopflow_execution::git::git_stdout(task.repo.path(), &["log", "-1", "--format=%s"])
            .unwrap()
            .trim(),
        "drain"
    );
    let graphs = support::recorded_graphs(task.home.path());
    assert_eq!(graphs.len(), 1);
    assert_eq!(graphs[0].1.len(), 1);
    assert_eq!(task.state(), "idle");
    let paused = task.graph();
    assert!(at_breakpoint(&paused["position"], "review"));
    assert_eq!(
        paused["control"],
        serde_json::json!({"action": "continue", "label": "review"})
    );
    assert_eq!(
        paused["sentence"],
        "Paused at review. `lf run` continues it."
    );
    let status = task.run(&["task", "status", "INF-123"]);
    let status = String::from_utf8_lossy(&status.stdout);
    assert!(
        status.contains("latest Graph: Paused at review. `lf run` continues it."),
        "{status}"
    );

    let arrival = paused["position"]["arrival"].as_str().unwrap();
    let rejected = task.run(&[
        "task",
        "run",
        "INF-123",
        "--at-arrival",
        arrival,
        "--from",
        "missing-step",
    ]);
    assert!(!rejected.status.success(), "{rejected:?}");
    assert_eq!(task.graph()["position"], paused["position"]);
    assert_eq!(task.state(), "idle");
    task.publish(true);
    task.task_run_ok(&["task", "run", "INF-123", "--at-arrival", arrival]);
    assert_eq!(task.graph()["position"], at("end"));
    assert_eq!(support::recorded_graphs(task.home.path()).len(), 1);
}

#[test]
fn draining_final_command_arrives_at_paused_end_without_completing() {
    let task = GraphTask::new();
    task.repo.create_file(
        ".lf/graphs/commit-only.yaml",
        "- cmd: commit --no-push -m drain\n",
    );
    task.repo.create_file("feature.txt", "commit this change");
    let hook = task.repo.path().join(".git/hooks/pre-commit");
    task.publish(false);
    lf_fixture(
        &task,
        &hook,
        r#"paused = task('pause', 'INF-123')
assert paused.returncode == 0, paused.stderr"#,
    );

    let ran = task.task_run(&["-b", "task", "run", "INF-123", "commit-only"]);
    assert!(ran.success(), "{}", ran.text);
    assert_eq!(
        loopflow_execution::git::git_stdout(task.repo.path(), &["log", "-1", "--format=%s"])
            .unwrap()
            .trim(),
        "drain"
    );
    assert_eq!(task.state(), "idle");
    let paused = task.graph();
    assert_eq!(paused["position"], at("end"));
    assert_eq!(
        paused["control"],
        serde_json::json!({"action": "done", "label": "Done"})
    );
    assert_eq!(paused["sentence"], "At its end.");
    assert_eq!(
        task.status()["actions"]["reason"],
        "Task is at the end. PR #42 has not merged; merge it or abandon the Task."
    );
    let sqlite = &task.registered.store.sqlite;
    let id = &task.registered.task.id;
    assert!(sqlite.task_pause(id).unwrap().is_some());
    assert!(sqlite.task_completion_pending(id).unwrap().is_none());
    assert!(task.status()["task"]["completion_error"].is_null());

    task.publish(true);
    task.ok(&["task", "complete", "INF-123"]);
    assert!(sqlite.task_pause(id).unwrap().is_none());
    assert_eq!(task.state(), "done");
}

fn landing_attempt(start: ExecutionStart) -> GraphTask {
    use loopflow_execution::task_graph::CapturedGraph;
    use loopflow_model::id::LfProcessId;

    let task = GraphTask::new();
    task.repo
        .create_file(".lf/graphs/stops.yaml", "- cmd: land\n");
    let captured = CapturedGraph::load("stops", task.repo.path())
        .unwrap()
        .unwrap();
    let sqlite = &task.registered.store.sqlite;
    let id = &task.registered.task.id;
    loopflow_execution::store::task_work::take_up_task_graph(sqlite, id, &captured).unwrap();

    sqlite.set_task_graph_step(id, "start").unwrap();
    let launch = loopflow_storage::graph_process::GraphLaunch {
        started: start,
        compiled: loopflow_execution::graph::compiled::compile(&captured.name, &captured.steps),
        ..loopflow_storage::test_fixture::graph_launch(&LfProcessId::new(), &captured.name)
    };
    let cursor = captured.find("land").unwrap().cursor();
    assert!(sqlite
        .start_task_graph_run(
            id,
            loopflow_storage::sqlite::task_work::TaskGraphClaim {
                graph: &serde_json::to_string(&captured).unwrap(),
                step: "start",
                stopped: None,
                arrival: None,
            },
            &serde_json::to_string(&cursor).unwrap(),
            &launch,
        )
        .unwrap());
    task
}

fn live_landing_attempt() -> GraphTask {
    let pid = std::process::id();
    landing_attempt(ExecutionStart {
        pid: Some(pid),
        os_started_at: loopflow_execution::process::os_process::process_started_at(pid).unwrap(),
        ..ExecutionStart::reserved(loopflow_storage::rows::now_unix())
    })
}

#[test]
fn auto_on_before_the_first_step_keeps_the_live_attempt() {
    let task = live_landing_attempt();
    let live = task.served_auto_on();
    assert_eq!(live["execution"]["auto"], true, "{live}");
    assert_eq!(support::recorded_graphs(task.home.path()).len(), 1);
    let sqlite = &task.registered.store.sqlite;
    let row = sqlite
        .task_graph_row(&task.registered.task.id)
        .unwrap()
        .unwrap();
    let attempt = row.latest_attempt.unwrap();
    assert_eq!(row.run.unwrap().1, attempt.id);
    assert_eq!(attempt.pid, Some(std::process::id()));
}

#[test]
fn a_live_pre_upgrade_attempt_blocks_a_second_run_despite_an_unmatched_claim() {
    let task = live_landing_attempt();
    let sqlite = &task.registered.store.sqlite;
    let id = &task.registered.task.id;
    sqlite
        .conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE runs SET lf_process_id=?2 WHERE task_id=?1",
            rusqlite::params![id.as_str(), loopflow_model::id::LfProcessId::new()],
        )
        .unwrap();
    assert_eq!(
        sqlite.task_state(id).unwrap(),
        loopflow_storage::execution::TaskState::Moving
    );
    let error = refusal(task.run(&["-b", "run", "INF-123"]));
    assert!(error.contains("is running graph stops"), "{error}");
    assert_eq!(support::recorded_graphs(task.home.path()).len(), 1);
}

#[test]
fn auto_off_while_held_at_a_landing_cursor_waits_when_run() {
    use loopflow_storage::process::Starter;
    use loopflow_storage::sqlite::{Auto, AutoState};

    let task = landing_attempt(ExecutionStart::reserved(1));
    let sqlite = &task.registered.store.sqlite;
    let id = &task.registered.task.id;
    let person = Starter::Person {
        name: Some("Maya".into()),
    };
    sqlite
        .set_task_auto(
            id,
            &Auto {
                state: AutoState::On,
                at: 1,
                by: person.clone(),
            },
            false,
        )
        .unwrap();
    sqlite.begin_task_pause(id, &person, Vec::new()).unwrap();
    sqlite.settle_task_pause(id, false).unwrap();

    let before_off = task.graph();
    assert_eq!(
        before_off["control"],
        serde_json::json!({"action": "run", "label": "Run: land"})
    );
    assert_eq!(
        before_off["sentence"],
        "Paused at land. `lf run` continues it."
    );
    task.ok(&["work", "update", "INF-123", "--auto", "off"]);
    let after_off = task.graph();
    assert_eq!(
        after_off["control"],
        serde_json::json!({"action": "run", "label": "Run: land"})
    );
    assert_eq!(after_off["sentence"], "Paused at land. Auto is off.");
    task.ok(&["task", "run", "INF-123"]);
    assert_eq!(task.graph()["position"], at("land"));
    assert_eq!(
        task.graph()["control"],
        serde_json::json!({"action": "wait", "label": "Waiting: land"})
    );
    // Plain `lf work run` at a landing step with auto off also waits without spawning a throwaway GraphProcess.
    let graphs_before = support::recorded_graphs(task.home.path()).len();
    let waiting = task.task_run(&["task", "run", "INF-123"]);
    assert!(waiting.success(), "{}", waiting.text);
    assert_eq!(task.graph()["position"], at("land"));
    assert_eq!(
        support::recorded_graphs(task.home.path()).len(),
        graphs_before
    );
    // Neither a headless run nor a jump to the merging step lifts the off.
    for args in [
        &["-b", "task", "run", "INF-123"][..],
        &["task", "run", "INF-123", "--from", "land"],
    ] {
        let held = task.task_run(args);
        assert!(held.success(), "{args:?}: {}", held.text);
        assert_eq!(task.graph()["position"], at("land"), "{args:?}");
        assert_eq!(
            task.graph()["control"],
            serde_json::json!({"action": "wait", "label": "Waiting: land"}),
            "{args:?}"
        );
    }
}

#[test]
fn pause_retry_stops_the_saved_build_and_unassign_returns_it_to_backlog() {
    use loopflow_execution::process::OsProcess;
    use loopflow_storage::process::Starter;
    use loopflow_storage::sqlite::task_pause::StoppingSession;
    use std::process::Stdio;

    let task = holding_task();
    task.ok(&["task", "claim", "INF-123"]);
    let sqlite = &task.registered.store.sqlite;
    let id = &task.registered.task.id;
    // The primary checkout cannot be released; give the Task a linked one.
    task.repo.checkout("main");
    let checkout = task.home.path().canonicalize().unwrap().join("linked");
    loopflow_execution::git::git_stdout(
        task.repo.path(),
        &[
            "worktree",
            "add",
            checkout.to_str().unwrap(),
            "launch-proof",
        ],
    )
    .unwrap();
    sqlite
        .conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE workspaces SET path=?1 WHERE work_id=?2",
            [checkout.to_str().unwrap(), id.as_str()],
        )
        .unwrap();

    // The worker exits, leaving a build whose stdin the fixture holds open.
    let mut worker = Command::new("/usr/bin/python3")
        .args([
            "-c",
            "import os, subprocess, sys
os.setsid()
build = subprocess.Popen(['/bin/cat'], stdin=sys.stdin, stdout=subprocess.DEVNULL)
print(build.pid)",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let session = worker.id();
    let _build_input = worker.stdin.take().unwrap();
    let report = worker.wait_with_output().unwrap();
    assert!(report.status.success());
    let pid = String::from_utf8(report.stdout)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let build = OsProcess::read(pid).unwrap().unwrap();

    // A pause caller died just after committing the interrupt and its stop list.
    sqlite
        .begin_task_pause(
            id,
            &Starter::Person { name: None },
            vec![StoppingSession {
                session,
                members: vec![(pid, build.started_at)],
            }],
        )
        .unwrap();
    assert!(refusal(task.run(&["task", "unassign", "INF-123"])).contains("still stopping"));
    assert!(
        loopflow_execution::store::ownership::task_ownership(sqlite, id)
            .unwrap()
            .owner
            .is_some()
    );
    task.ok(&["task", "pause", "INF-123"]);
    assert!(OsProcess::read(pid)
        .unwrap()
        .is_none_or(|p| !p.matches_start(pid, build.started_at)));
    task.ok(&["task", "unassign", "INF-123"]);
    assert!(sqlite.task_pause(id).unwrap().is_none());
    let listed = task.run(&["task", "list", "INF-123", "--json"]);
    assert!(listed.status.success(), "{listed:?}");
    let rows: Vec<serde_json::Value> = serde_json::from_slice(&listed.stdout).unwrap();
    assert_eq!(rows[0]["section"], "backlog");
}

#[test]
fn pause_leaves_a_previously_quit_primary_quit() {
    let task = holding_task();
    fs::write(task.home.path().join("release"), "").unwrap();
    task.ok(&["task", "claim", "INF-123"]);
    task.ok(&["task", "checkout", "INF-123", "-a", "claude"]);
    let sqlite = &task.registered.store.sqlite;
    let id = &task.registered.task.id;
    let primary = sqlite.task_primary(id).unwrap().unwrap();
    let summary = || {
        loopflow_execution::store::session_projection::session_summary(
            sqlite,
            &primary.id,
            loopflow_storage::rows::now_unix(),
        )
        .unwrap()
        .unwrap()
    };
    task.ok(&["resume", "INF-123", "--json"]);
    wait_for("primary provider quit", || {
        summary()
            .agent_end
            .is_some_and(|end| end.exit_code == Some(0))
    });
    let quit = summary();
    task.ok(&["task", "pause", "INF-123"]);
    let after = summary();
    assert_eq!(after.agent_end, quit.agent_end);
    assert_eq!(after.agent_process_id, quit.agent_process_id);
    assert!(
        !loopflow_execution::ops::recovery::due_task_conversations(sqlite, i64::MAX)
            .unwrap()
            .now
            .iter()
            .any(|c| &c.task == id)
    );
}

#[test]
fn pause_stops_the_worker_and_keeps_its_task_conversation_open() {
    use loopflow_execution::process::OsProcess;
    use loopflow_storage::session::PrimaryScope;

    let mut task = holding_task();
    define_worker_graph(&task);
    let sibling = task.repo.create_named_worktree("neighbor");
    fs::create_dir_all(sibling.join(".lf/graphs")).unwrap();
    fs::copy(
        task.repo.path().join(".lf/graphs/worker.yaml"),
        sibling.join(".lf/graphs/worker.yaml"),
    )
    .unwrap();
    support::register_sibling_task(&task.registered, "INF-124", "neighbor", &sibling);
    task.publish(false);
    task.ok(&["task", "claim", "INF-123"]);
    task.ok(&["work", "attend", "INF-123"]);
    let home = task.home.path();
    let pipe = home.join("build-input");
    assert!(Command::new("mkfifo")
        .arg(&pipe)
        .status()
        .unwrap()
        .success());
    let writer = fs::File::options()
        .read(true)
        .write(true)
        .open(pipe)
        .unwrap();
    fs::write(home.join("hold-turn"), "").unwrap();

    fs::write(
        home.join("tool_turn.py"),
        r#"import json, os, signal, sqlite3
from pathlib import Path
home = Path(os.environ['LF_HOME'])
if (home / 'hold-turn').exists():
    with (home / 'build-input').open('rb') as pipe:
        if os.fork() == 0:
            os.setpgrp()
            def on_term(*_):
                with sqlite3.connect(home / 'loopflow.db') as db:
                    rows = db.execute('SELECT stopping_sessions FROM work_local WHERE stopping_sessions IS NOT NULL')
                    if any(pid == os.getpid() for row, in rows for group in json.loads(row)
                           for pid, birth in group['members']):
                        Path('pause-observed').touch()
            signal.signal(signal.SIGTERM, on_term)
            Path('build.tmp').write_text(str(os.getpid()))
            Path('build.tmp').rename('build.pid')
            pipe.read()
            os._exit(0)
"#,
    )
    .unwrap();

    let start = |issue| {
        let output = task.run(&["task", "run", issue, "worker", "-a", "claude"]);
        assert!(output.status.success(), "{issue}: {output:?}");
        output
    };
    let build = |path: &Path| {
        let path = path.join("build.pid");
        wait_for("worker build", || path.exists());
        let pid = fs::read_to_string(path).unwrap().parse().unwrap();
        OsProcess::read(pid).unwrap().unwrap()
    };
    let living = |p: &OsProcess| {
        OsProcess::read(p.pid)
            .unwrap()
            .is_some_and(|live| live.matches_start(p.pid, p.started_at))
    };
    let first = start("INF-123");
    let owned = build(task.repo.path());
    let second = start("INF-124");
    let neighbor = build(&sibling);
    let sqlite = &task.registered.store.sqlite;
    let id = &task.registered.task.id;
    let scope = PrimaryScope::Task(id.clone());
    let primary = || sqlite.primary_session(&scope).unwrap().unwrap();
    let before = primary();
    assert_eq!(
        loopflow_execution::store::session_projection::session_summary(
            sqlite,
            &before.id,
            loopflow_storage::rows::now_unix(),
        )
        .unwrap()
        .unwrap()
        .agent_process_id,
        None,
        "starting the Task Run leaves the primary conversation unopened"
    );
    let socket = loopflow_execution::machine::socket_path_at(home).unwrap();
    loopflow_execution::machine::client::Connection::open_at(&socket)
        .unwrap()
        .request(
            loopflow_execution::machine::wire::ServerOperation::SessionOpen {
                take_over: false,
                session_id: before.id.clone(),
                request: uuid::Uuid::new_v4().to_string(),
                rows: 24,
                cols: 80,
                work_id: None,
                machine: None,
                settings: None,
                placement: None,
            },
        )
        .unwrap();
    wait_for("the primary provider", || {
        sqlite
            .agent_process_identity(before.id.as_str())
            .unwrap()
            .is_some()
    });
    let (pid, birth) = sqlite
        .agent_process_identity(before.id.as_str())
        .unwrap()
        .unwrap();
    let attachment = sqlite
        .session_attachment(before.id.as_str())
        .unwrap()
        .unwrap();
    let thread = loopflow_model::id::AgentSessionId::from("ea535e10-ed6b-4707-8e80-778130633344");
    sqlite
        .record_session_agent_session(before.id.as_str(), &attachment, &thread)
        .unwrap();
    let claim = || loopflow_execution::store::ownership::task_ownership(sqlite, id).unwrap();
    let owner = claim();
    assert!(owner.owner.is_some());
    let pr = || {
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(task.registered.store.active_task_pr(id))
            .unwrap()
    };
    let published = pr().unwrap();
    let graph = sqlite.task_graph_record(id).unwrap().unwrap();
    assert!(graph.run_start.is_some());

    let turn_interrupt = sqlite.latest_interrupt_id(id).unwrap();
    task.ok(&["task", "pause", "INF-123"]);
    assert_eq!(
        sqlite.latest_interrupt_id(id).unwrap(),
        turn_interrupt,
        "an independent turn on the Task received an interrupt"
    );
    assert!(!living(&owned));
    assert_eq!(task.ran(first).code, Some(130));
    assert!(
        task.repo.path().join("pause-observed").exists(),
        "build was signaled before its identity was saved"
    );
    assert!(living(&neighbor));
    assert_eq!(task.state(), "idle");
    let status = task.run(&["task", "status", "INF-123"]);
    let status = String::from_utf8_lossy(&status.stdout);
    assert!(
        status.contains("latest Graph: implement is stopped while the Task is paused"),
        "{status}"
    );
    assert_eq!(sqlite.task_graph_record(id).unwrap().unwrap(), graph);
    assert_eq!(owner, claim());
    assert_eq!(published.id, pr().unwrap().id);
    assert_eq!(
        fs::read_to_string(task.repo.path().join("build.pid")).unwrap(),
        owned.pid.to_string()
    );
    assert_eq!(primary().id, before.id);
    assert!(OsProcess::read(pid)
        .unwrap()
        .is_some_and(|p| p.matches_start(pid, birth)));
    assert_eq!(
        sqlite.session_thread(before.id.as_str()).unwrap(),
        Some(thread)
    );
    let count = last_graph(home);
    task.ok(&["task", "pause", "INF-123"]);
    assert!(!sqlite.local_task_runs().unwrap().contains(id));
    assert!(sqlite
        .task_conversations_here()
        .unwrap()
        .iter()
        .any(|c| &c.task == id));
    assert_eq!(last_graph(home), count);

    let status = task.status();
    assert_eq!(status["execution"]["state"], "idle", "{status}");
    assert_eq!(status["actions"]["recommended"], "no_action", "{status}");
    assert_eq!(sqlite.task_graph_record(id).unwrap().unwrap(), graph);
    fs::remove_file(task.repo.path().join("build.pid")).unwrap();
    let restarted = task.run(&["task", "run", "INF-123", "-a", "claude"]);
    assert!(restarted.status.success(), "{restarted:?}");
    let next_build = build(task.repo.path());
    task.ok(&["task", "pause", "INF-123"]);
    assert!(!living(&next_build));
    assert_eq!(task.ran(restarted).code, Some(130));
    assert!(living(&neighbor));

    fs::write(home.join("release"), "").unwrap();
    fs::remove_file(home.join("hold-turn")).unwrap();
    drop(writer);
    assert!(task.ran(second).success());
    drop(task.server);
    task.server = MachineServer::start_with_path(
        loopflow_test_support::lf_binary(),
        home,
        &std::env::var("PATH").unwrap(),
    );
    assert_eq!(task.state(), "idle");
    assert!(!sqlite.local_task_runs().unwrap().contains(id));
    assert_eq!(
        task.graph()["control"],
        serde_json::json!({"action": "run", "label": "Run: implement"})
    );
    task.task_run_ok(&["task", "run", "INF-123", "-a", "claude"]);
    assert!(at_breakpoint(&task.graph()["position"], "review"));
    task.ok(&["task", "pause", "INF-123"]);
    let review = task.graph();
    assert_eq!(
        review["control"],
        serde_json::json!({"action": "continue", "label": "review"})
    );
    task.ok(&["task", "run", "INF-123"]);
    assert_eq!(task.status()["completion"]["status"], "waiting");
    assert_eq!(task.graph()["position"], at("end"));
    assert!(sqlite.task_pause(id).unwrap().is_none());
}

#[test]
fn auto_starts_an_uncaptured_held_graph_and_crosses_the_review() {
    let task = GraphTask::new();
    task.ok(&["task", "pause", "INF-123"]);
    assert_eq!(task.state(), "idle");
    task.auto_on();
    task.task_run_ok(&["task", "run", "INF-123"]);
    assert_eq!(task.graph()["position"], at("end"));
    assert_eq!(task.status()["auto"]["state"], "on");
}

/// `lf task interrupt` ends a worker's turn while it runs: the turn is recorded
/// interrupted, nothing starts the run again, and the next `lf work run` takes
/// the step up and moves the Graph on.
#[test]
fn a_worker_stops_on_interrupt_and_the_next_run_starts_its_step_again() {
    for harness in HarnessKind::ALL {
        let provider = harness.as_str();
        let (agent, script, answer) = worker(harness);
        let task = GraphTask::with_tools(&[(provider, &script)]);
        define_worker_graph(&task);
        let home = task.home.path();
        fs::write(home.join("hold-turn"), "").unwrap();
        fs::write(home.join("release"), "").unwrap();

        let mark = last_graph(home);
        let started = task.run(&["task", "run", "INF-123", "worker", "-a", agent]);
        // The stand-in says when the worker's own turn is under way.
        wait_for("the worker's turn", || home.join("holding").exists());
        task.ok(&["task", "interrupt", "INF-123"]);
        let stopped = task.ran(started);
        assert_eq!(stopped.code, Some(130), "{provider}: {}", stopped.text);
        assert_eq!(attempts(home, mark), ["interrupted"], "{provider}");
        assert_eq!(task.graph()["position"]["running"], false, "{provider}");

        let db = rusqlite::Connection::open(home.join("loopflow.db")).unwrap();
        let worker = |ended: &str| -> (String, Option<String>, Option<String>) {
            db.query_row(
                &format!(
                    "SELECT s.id, s.provider_thread,
                        (SELECT turn_status FROM session_inputs
                          WHERE session_id=s.id
                          ORDER BY rowid DESC LIMIT 1)
                     FROM agent_sessions s
                     WHERE s.task_id=?1 AND s.provider=?2 AND s.skill='implement'
                       AND s.interactive=0 {ended}
                     ORDER BY s.rowid DESC LIMIT 1"
                ),
                rusqlite::params![task.registered.task.id.as_str(), provider],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap_or_else(|error| panic!("{provider}: no worker Session: {error}"))
        };
        let (interrupted, thread, turn) = worker("");
        assert_eq!(turn.as_deref(), Some("interrupted"), "{provider}");
        assert!(
            thread.is_some_and(|thread| !thread.is_empty()),
            "{provider}"
        );
        // The stand-in is gone with its turn: nothing answers after the stop.
        let history = task.run(&["session", "show", &interrupted, "--final"]);
        assert!(
            !String::from_utf8_lossy(&history.stdout).contains(answer),
            "{provider}: {history:?}"
        );

        // Nobody continues a Run: the step starts again in a conversation of its own.
        fs::remove_file(home.join("hold-turn")).unwrap();
        task.task_run_ok(&["task", "run", "INF-123", "-a", agent]);
        assert!(
            at_breakpoint(&task.graph()["position"], "review"),
            "{provider}"
        );
        let (resumed, _, turn) = worker("AND s.completed_at IS NOT NULL");
        assert_ne!(resumed, interrupted, "{provider}");
        assert_eq!(turn.as_deref(), Some("completed"), "{provider}");
        let history = task.run(&["session", "show", &resumed, "--final"]);
        assert!(
            String::from_utf8_lossy(&history.stdout).contains(answer),
            "{provider}: {history:?}"
        );
    }
}

/// A harness that is not installed fails the same way on every attempt, so the
/// run is not started again; with another agent in the order the step runs there.
#[test]
fn a_step_that_cannot_launch_is_not_started_again() {
    // Filtering PATH alone cannot model an uninstalled CLI: lf restores the
    // Machine's tool directories at startup. Use the same filesystem view as
    // gate when a developer runs this single test on a Machine with providers.
    let restored = [
        "/opt/homebrew/bin",
        "/opt/homebrew/sbin",
        "/usr/local/bin",
        "/usr/local/sbin",
    ];
    if restored.iter().any(|dir| {
        HarnessKind::ALL.iter().any(|kind| {
            loopflow_execution::os_process::which_on_path(&Path::new(dir).join(kind.as_str()))
                .is_some()
        })
    }) {
        assert!(
            std::env::var_os("LOOPFLOW_NETWORK_ISOLATED").is_none(),
            "test sandbox still sees a Machine provider"
        );
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/test_network.py");
        let status = Command::new("uv")
            .args(["run", "--no-sync", "python"])
            .arg(script)
            .arg(std::env::current_exe().unwrap())
            .args([
                "--exact",
                std::thread::current().name().unwrap(),
                "--nocapture",
            ])
            .env("LOOPFLOW_TEST_LF", loopflow_test_support::lf_binary())
            .status()
            .unwrap();
        assert!(status.success(), "isolated missing-CLI fixture: {status}");
        return;
    }
    for harness in HarnessKind::ALL {
        let provider = harness.as_str();
        let (agent, _, _) = worker(harness);
        let fallback = if harness == HarnessKind::Codex {
            HarnessKind::Claude
        } else {
            HarnessKind::Codex
        };
        let (next, script, _) = worker(fallback);
        let task = GraphTask::with_tools(&[(fallback.as_str(), &script)]);
        define_worker_graph(&task);
        fs::write(task.home.path().join("release"), "").unwrap();
        let pinned = task.task_run(&["task", "run", "INF-123", "worker", "-a", agent]);
        let missing = format!("'{provider}' is not installed");
        let hint = loopflow_execution::harness::launcher(harness)
            .capabilities()
            .install_hint;
        assert!(
            !pinned.success() && pinned.text.contains(&missing) && pinned.text.contains(hint),
            "{provider}: {}",
            pinned.text
        );
        assert!(
            pinned.text.contains("stopped before any agent started"),
            "{}",
            pinned.text
        );
        assert!(
            !pinned.text.contains("starting it again"),
            "{}",
            pinned.text
        );
        assert_eq!(support::recorded_graphs(task.home.path()).len(), 1);
        assert!(task.text_status().contains(&missing), "{provider}");

        task.ok(&["set", "--global", "agents", &format!("{agent},{next}")]);
        let moved = task.task_run(&["task", "run", "INF-123"]);
        let db = rusqlite::Connection::open(task.home.path().join("loopflow.db")).unwrap();
        let ran_on_fallback: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM agent_sessions WHERE task_id=?1 AND provider=?2
             AND skill='implement' AND interactive=0 AND completed_at IS NOT NULL)",
                [task.registered.task.id.as_str(), fallback.as_str()],
                |row| row.get(0),
            )
            .unwrap();
        assert!(moved.success(), "{provider}: {}", moved.text);
        assert!(
            ran_on_fallback,
            "{provider}: no completed {fallback:?} worker"
        );
        assert!(
            at_breakpoint(&task.graph()["position"], "review"),
            "{provider}: {}",
            moved.text
        );
        assert_eq!(support::recorded_graphs(task.home.path()).len(), 2);
        let recorded: String = db
            .query_row("SELECT reason FROM agent_limit_recoveries", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert!(
            recorded.starts_with(&missing)
                && recorded.ends_with(&format!(
                    "{}{next}",
                    loopflow_execution::ops::task_execution::MOVED_TO
                )),
            "{recorded}"
        );
    }
}

#[test]
fn a_retry_refused_before_launch_stops_even_when_the_first_try_ran_an_agent() {
    let failing = STAND_IN_CLAUDE.replace("message['session_id'] = 'stand-in'", "sys.exit(1)");
    let task = GraphTask::with_tools(&[("claude", &failing)]);
    task.repo.create_file(".lf/graphs/try.yaml", "- demo\n");
    let shim = task.home.path().join("lf");
    lf_fixture(
        &task,
        &shim,
        r#"if '__step' in sys.argv and os.path.exists(os.path.join(env['LF_HOME'], 'stand-ins.jsonl')):
    sys.exit(1)
os.execv(lf, [lf, *sys.argv[1:]])"#,
    );
    let ran = task.ran(
        command(
            task.repo.path(),
            task.home.path(),
            &["-b", "-a", "claude", "run", "INF-123", "try"],
        )
        .env("LF_BIN", shim)
        .output()
        .unwrap(),
    );
    assert_eq!(ran.code, Some(1), "{}", ran.text);
    assert!(
        ran.text.contains("stopped before any agent started"),
        "{}",
        ran.text
    );
    assert_eq!(stand_ins(&task).len(), 1);
    let graphs = support::recorded_graphs(task.home.path());
    assert_eq!(graphs.len(), 1);
    assert_eq!(graphs[0].1.len(), 2, "{}", ran.text);
}

#[test]
fn a_failed_command_step_is_started_again() {
    let task = GraphTask::new();
    let failed = task.task_run(&["task", "run", "INF-123", "held-review"]);
    assert!(!failed.success(), "{}", failed.text);
    assert!(
        failed.text.contains(
            "The run of held-review from start failed (attempt 1 of 3); starting it again at flow show late."
        ),
        "{}",
        failed.text
    );
    let graphs = support::recorded_graphs(task.home.path());
    assert_eq!(graphs.len(), 1);
    let labels: Vec<_> = graphs[0]
        .1
        .iter()
        .map(|s| s["label"].as_str().unwrap())
        .collect();
    assert_eq!(
        labels,
        [
            "sync --plan",
            "flow show late",
            "flow show late",
            "flow show late"
        ]
    );
    let stopped = task.graph();
    assert_eq!(stopped["position"]["step"], "start");
    assert_eq!(stopped["position"]["at"], "flow show late");
    assert_eq!(stopped["position"]["running"], false);
    let status = task.text_status();
    assert!(
        status.contains("Graph held-review: Stopped at flow show late."),
        "{status}"
    );
    let failure = task.status()["execution"].clone();
    assert_eq!(failure["state"], "blocked");
    task.ok(&["task", "pause", "INF-123"]);
    assert_eq!(task.status()["execution"], failure);
}

#[test]
fn from_starts_a_stopped_run_where_it_names() {
    let task = GraphTask::new();
    let failed = task.task_run(&["task", "run", "INF-123", "held-review"]);
    assert!(!failed.success(), "{}", failed.text);
    fs::write(
        task.repo.path().join(".lf/graphs/late.yaml"),
        "- cmd: task sync --plan\n",
    )
    .unwrap();
    task.task_run_ok(&["task", "run", "INF-123", "--from", "start"]);
    let graphs = support::recorded_graphs(task.home.path());
    let steps = &graphs.last().unwrap().1;
    assert_eq!(steps.len(), 2);
    assert_eq!(steps[0]["label"], "sync --plan");
    assert!(at_breakpoint(&task.graph()["position"], "review"));
}

#[test]
fn a_run_that_failed_after_moving_agents_starts_again_at_the_step_that_failed() {
    let task = GraphTask::new();
    let failed = task.task_run(&["task", "run", "INF-123", "held-review"]);
    assert!(!failed.success(), "{}", failed.text);
    let db = rusqlite::Connection::open(task.home.path().join("loopflow.db")).unwrap();
    db.execute(
        "INSERT INTO agent_limit_recoveries(lf_process_id,provider,reason,updated_at)
         SELECT s.lf_process_id,'codex',?1,1 FROM run_steps s WHERE s.graph_lf_process_id=
             (SELECT lf_process_id FROM run_attempts ORDER BY rowid DESC LIMIT 1)
         ORDER BY s.seq DESC LIMIT 1",
        [format!(
            "codex_error: You’ve hit your usage limit{}claude",
            loopflow_execution::ops::task_execution::MOVED_TO
        )],
    )
    .unwrap();
    fs::write(
        task.repo.path().join(".lf/graphs/late.yaml"),
        "- cmd: task sync --plan\n",
    )
    .unwrap();
    let id = task.primary_run_id();
    assert!(!task.task_run(&["run", &id, "--generation", "1"]).success());
    task.task_run_ok(&["run", &id]);
    let graphs = support::recorded_graphs(task.home.path());
    let steps = &graphs.last().unwrap().1;
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0]["label"], "flow show late");
    assert!(at_breakpoint(&task.graph()["position"], "review"));
}

#[test]
fn a_stopped_run_is_started_again_at_the_step_that_failed() {
    let task = GraphTask::new();
    task.task_run_ok(&["task", "run", "INF-123", "gated"]);
    // Every attempt fails: the Task run gives up and the run holds the Task.
    let mark = last_graph(task.home.path());
    let ran = task.task_run(&["task", "run", "INF-123"]);
    assert!(!ran.success());
    assert!(ran.text.contains("failed 3 times"), "{}", ran.text);
    let stopped = task.graph();
    assert_eq!(stopped["position"]["kind"], "run");
    assert_eq!(stopped["position"]["step"], "review");
    assert_eq!(stopped["position"]["at"], "flow show late");
    assert_eq!(stopped["position"]["running"], false);
    assert_eq!(attempts(task.home.path(), mark), ["failed"]);
    let status = task.text_status();
    assert!(
        status.contains("Graph gated: Stopped in gate at flow show late."),
        "{status}"
    );

    // The cause clears as the third attempt starts: an `lf` that defines
    // `late` the third time the gate asks for it.
    let bin = tempfile::tempdir().unwrap();
    let mark = last_graph(task.home.path());
    let lf = lf_shim(
        bin.path(),
        &format!(
            "  echo asked >> '{count}'\n  [ \"$(wc -l < '{count}')\" -ge 3 ] && printf -- '- cmd: task sync --plan\\n' > '{late}';;",
            count = bin.path().join("asked").display(),
            late = task.repo.path().join(".lf/graphs/late.yaml").display(),
        ),
    );
    let ran = task.ran(
        command(
            task.repo.path(),
            task.home.path(),
            &["task", "run", "INF-123"],
        )
        .env("LF_BIN", &lf)
        .output()
        .unwrap(),
    );
    assert!(ran.success(), "{}", ran.text);
    // The bare run started the stopped run again at the gate, not after review.
    assert!(at_breakpoint(&task.graph()["position"], "accepted"));
    assert_eq!(attempts(task.home.path(), mark), ["succeeded"]);
    assert_eq!(support::recorded_graphs(task.home.path()).len(), 3);
}

#[test]
fn a_held_command_stops_the_task_run_without_repeating_the_graph() {
    let task = GraphTask::new();
    task.task_run_ok(&["task", "run", "INF-123", "gated"]);
    let bin = tempfile::tempdir().unwrap();
    let lf = lf_shim(bin.path(), "  exit 3;;");
    let ran = task.ran(
        command(
            task.repo.path(),
            task.home.path(),
            &["task", "run", "INF-123"],
        )
        .env("LF_BIN", &lf)
        .output()
        .unwrap(),
    );
    assert_eq!(ran.code, Some(3), "{}", ran.text);
    task.check_run("interrupted", "held at flow show late");
    assert_eq!(support::recorded_graphs(task.home.path()).len(), 2);
    let graph = task.graph();
    assert_eq!(graph["position"]["kind"], "run");
    assert_eq!(graph["position"]["running"], false);
    assert!(!ran.text.contains("); starting it again"), "{}", ran.text);
}

fn interrupt_rows(home: &Path) -> i64 {
    rusqlite::Connection::open(home.join("loopflow.db"))
        .unwrap()
        .query_row(
            "SELECT COUNT(*) FROM task_events WHERE json_extract(kind_json,'$.kind')='interrupt'",
            [],
            |row| row.get(0),
        )
        .unwrap()
}

#[test]
fn an_interrupt_during_an_operation_stops_the_graph_before_its_next_step() {
    let task = GraphTask::new();
    for (path, content) in [
        (
            ".lf/graphs/interrupting.yaml",
            "- cmd: task interrupt INF-123\n- cmd: task sync --plan\n",
        ),
        (
            ".lf/graphs/interrupted.yaml",
            "- graph: interrupting\n- breakpoint: review\n",
        ),
    ] {
        fs::write(task.repo.path().join(path), content).unwrap();
    }
    task.select_wave_graph("interrupted");
    let mark = last_graph(task.home.path());
    let ran = task.task_run(&["task", "run", "INF-123", "interrupted"]);
    assert_eq!(ran.code, Some(130), "{}", ran.text);
    assert!(
        ran.text.contains("INF-123: stopped Graph interrupted"),
        "{}",
        ran.text
    );
    assert!(!ran.text.contains("); starting it again"), "{}", ran.text);
    let graphs = support::recorded_graphs(task.home.path());
    assert_eq!(graphs.len(), 1);
    assert_eq!(graphs[0].1.len(), 1, "the second step never started");
    assert_eq!(attempts(task.home.path(), mark), ["interrupted"]);
    // Status reads the interrupted run as stopped, not failed.
    let status = command(
        task.repo.path(),
        task.home.path(),
        &["task", "status", "INF-123"],
    )
    .output()
    .unwrap();
    let status = String::from_utf8_lossy(&status.stdout);
    let line = status
        .lines()
        .find(|line| line.trim_start().starts_with("Graph: "))
        .unwrap_or_else(|| panic!("{status}"));
    assert!(
        line.contains("Stopped") && !line.contains("ailed"),
        "{status}"
    );
    task.check_run("interrupted", "stopped at sync --plan");
    let id = task.primary_run_id();
    task.task_run_ok(&["run", &id]);
    let graphs = support::recorded_graphs(task.home.path());
    assert_eq!(graphs.len(), 2);
    assert_eq!(graphs[1].1.len(), 1);
    assert_eq!(graphs[1].1[0]["label"], "sync --plan");
}

#[test]
fn interrupting_an_idle_task_records_nothing_and_says_so() {
    let task = GraphTask::new();
    let before = interrupt_rows(task.home.path());
    let output = task.run(&["task", "interrupt", "INF-123", "--json"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let receipt: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(receipt["receipt"]["kind"], "no_live_run");
    assert_eq!(interrupt_rows(task.home.path()), before);
}

#[test]
fn a_graph_that_fails_with_retained_edits_is_not_started_again() {
    // LOO-578: starting a Graph over on top of a checkout-update stash strands
    // the edits it holds more deeply with every attempt.
    let task = GraphTask::new();
    task.task_run_ok(&["task", "run", "INF-123", "gated"]);
    let checkout = task.repo.path();
    fs::write(checkout.join("work.txt"), "unrestored\n").unwrap();
    let message = format!("lf checkout update: caller edits in {}", checkout.display());
    let pushed = std::process::Command::new("git")
        .args(["stash", "push", "--include-untracked", "-m", &message])
        .current_dir(checkout)
        .status()
        .unwrap();
    assert!(pushed.success());
    let stash = String::from_utf8(
        std::process::Command::new("git")
            .args(["rev-parse", "refs/stash"])
            .current_dir(checkout)
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();

    let mark = last_graph(task.home.path());
    let ran = task.task_run(&["task", "run", "INF-123"]);
    assert!(!ran.success());
    assert!(ran.text.contains(stash.trim()), "{}", ran.text);
    assert!(!ran.text.contains("); starting it again"), "{}", ran.text);
    assert_eq!(attempts(task.home.path(), mark), ["failed"]);
}

#[test]
fn completion_is_independent_of_graph_position() {
    let task = GraphTask::new();
    assert_eq!(task.state(), "idle");
    // At a breakpoint, then a stopped run: both between start and end.
    task.task_run_ok(&["task", "run", "INF-123", "gated"]);
    assert!(at_breakpoint(&task.graph()["position"], "review"));
    assert_eq!(task.state(), "active");
    // Wait for the Graph to exit before reading the stopped position.
    let failed = task.task_run(&["-b", "task", "run", "INF-123"]);
    assert_eq!(failed.code, Some(1), "{}", failed.text);
    let status = task.status();
    let stopped = &status["work"]["graph"];
    assert_eq!(stopped["position"]["kind"], "run");
    assert_eq!(stopped["position"]["running"], false);
    assert_eq!(status["status"], "idle");
    // Completion doesn't require the Graph to reach end.
    task.finish_after_provider_observation(&["task", "complete", "INF-123"]);
    assert_eq!(task.state(), "done");
    assert!(task.graph().is_null());
    let text = task.text_status();
    assert!(text.contains("\nINF-123  done\n"), "{text}");
    // The retired completion flags do not return with the alias.
    assert!(!task
        .run(&["task", "complete", "INF-123", "--summary", "x"])
        .status
        .success());
}

fn unpublished_task_held_at_end() -> GraphTask {
    use loopflow_execution::task_graph::CapturedGraph;
    use loopflow_storage::process::Starter;

    let task = GraphTask::new();
    let sqlite = &task.registered.store.sqlite;
    let id = &task.registered.task.id;
    sqlite.insert_task_pr(&task.registered.pr).unwrap();
    let graph = CapturedGraph::load("proof", task.repo.path())
        .unwrap()
        .unwrap();
    loopflow_execution::store::task_work::take_up_task_graph(sqlite, id, &graph).unwrap();
    assert!(sqlite.set_task_graph_step(id, "end").unwrap());
    sqlite
        .begin_task_pause(id, &Starter::Person { name: None }, Vec::new())
        .unwrap();
    sqlite.settle_task_pause(id, false).unwrap();
    task
}

#[test]
fn queued_completion_at_paused_end_agrees_across_task_and_roadmap_until_reopened() {
    let task = unpublished_task_held_at_end();
    task.publish(false);
    let store = &task.registered.store.sqlite;
    store
        .request_task_completion(&task.registered.task.id, None)
        .unwrap()
        .unwrap();

    let output = task.run(&["work", "pane", "INF-123", "--json"]);
    assert!(output.status.success(), "{output:?}");
    let pane: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let queued = &pane["execution"]["completion"];
    assert_eq!(
        queued["sentence"],
        "INF-123 will complete when PR #42 merges"
    );
    assert_eq!(pane["row"]["runtime"]["completion"], *queued);
    assert_eq!(pane["execution"]["actions"]["reason"], queued["sentence"]);
    assert_eq!(pane["row"]["actions"]["reason"], queued["sentence"]);
    assert_eq!(pane["row"]["next_move"]["reason"], queued["sentence"]);
    let text = task.text_status();
    assert_eq!(
        text.matches(queued["sentence"].as_str().unwrap()).count(),
        1,
        "{text}"
    );
    assert!(!text.contains("merge it or abandon"), "{text}");

    task.ok(&["work", "reopen", "INF-123"]);
    let status = task.status();
    assert_eq!(status.get("completion"), Some(&serde_json::Value::Null));
    assert_eq!(status["work"]["graph"]["position"], at("end"));
    assert_ne!(status["actions"]["reason"], queued["sentence"]);
}

#[test]
fn unpublished_task_completes_at_end_and_keeps_its_checkout() {
    for committed in [false, true] {
        let task = unpublished_task_held_at_end();
        if committed {
            task.repo.create_file("local.txt", "keep this");
            task.repo.stage_all();
            task.repo.commit("Local work");
        }
        assert_eq!(
            task.status()["actions"]["reason"],
            "Task is at the end. `lf work complete INF-123` finishes it."
        );
        task.ok(&["work", "complete", "INF-123"]);
        assert_eq!(task.state(), "done");
        assert!(task.repo.path().is_dir());
        if committed {
            assert_eq!(
                fs::read_to_string(task.repo.path().join("local.txt")).unwrap(),
                "keep this"
            );
        }
    }
}

#[test]
fn unpublished_task_names_the_stack_blocking_completion_at_end() {
    let task = unpublished_task_held_at_end();
    let path = task.repo.create_named_worktree("neighbor");
    let child = support::register_sibling_task(&task.registered, "INF-124", "neighbor", &path);
    let sqlite = &task.registered.store.sqlite;
    sqlite
        .stack_task_placement(&child, &task.registered.pr.id, &task.repo.head_sha())
        .unwrap();

    let reason = "INF-124 is stacked on this Task; run `lf sync main` in its Workspace or publish and merge this Task's PR";
    assert_eq!(
        task.status()["actions"]["reason"],
        format!("Task is at the end. {reason}.")
    );
    assert_eq!(
        refusal(task.run(&["work", "complete", "INF-123"])).trim(),
        format!("Error: {reason}")
    );
    assert_eq!(task.state(), "idle");
    assert!(sqlite
        .task_completion_pending(&task.registered.task.id)
        .unwrap()
        .is_none());
}

#[test]
fn end_is_retained_while_the_tasks_pr_blocks_completion() {
    let task = GraphTask::with_tools(&[("gh", support::OPEN_GITHUB_PRS)]);
    task.task_run_ok(&["task", "run", "INF-123", "findings"]);
    support::set_fixture_github_origin(&task.repo);
    task.publish(false);
    // Reaching end queues completion until the PR merges.
    task.ok(&["task", "run", "INF-123"]);
    assert_eq!(
        task.status()["completion"]["sentence"],
        "INF-123 will complete when PR #42 merges"
    );
    assert_eq!(task.graph()["position"], at("end"));
    // Nothing runs while completion waits on the PR, so the Task reads idle.
    assert_eq!(task.state(), "idle");
    // Nothing turned auto on; a stop stands at `end` all the same.
    let stop = task.run(&["work", "update", "INF-123", "--auto", "off"]);
    let stop = String::from_utf8_lossy(&stop.stdout);
    assert!(stop.contains("INF-123: auto off"), "{stop}");
    task.ok(&["task", "complete", "INF-123"]);
    assert_eq!(task.graph()["position"], at("end"));
    // At end, a run points to `--from`.
    let error = refusal(task.run(&["task", "run", "INF-123"]));
    assert!(error.contains("--from <step>"), "{error}");
    assert_eq!(task.state(), "idle");
}

#[test]
fn local_reopening_preserves_delivery_and_graph_and_supersedes_pending_completion() {
    let task = GraphTask::new();
    task.task_run_ok(&["task", "run", "INF-123", "findings"]);
    task.publish(false);
    task.ok(&["task", "run", "INF-123"]);
    assert!(!task.status()["completion"].is_null());
    let graph = task.graph();
    assert_eq!(graph["position"], at("end"));
    let graphs = support::recorded_graphs(task.home.path());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let pr = runtime
        .block_on(
            task.registered
                .store
                .active_task_pr(&task.registered.task.id),
        )
        .unwrap();
    task.ok(&[
        "task",
        "reopen",
        "INF-123",
        "--reason",
        "Continue accepted work",
    ]);
    assert!(task.status()["completion"].is_null());
    assert_eq!(task.graph(), graph);
    assert_eq!(support::recorded_graphs(task.home.path()), graphs);
    assert_eq!(
        runtime
            .block_on(
                task.registered
                    .store
                    .active_task_pr(&task.registered.task.id)
            )
            .unwrap(),
        pr
    );
    task.complete_in_linear();
    assert_eq!(task.state(), "done");
    task.ok(&["task", "reopen", "INF-123"]);
    assert_eq!(task.state(), "idle");
    assert_eq!(task.graph(), graph);
    task.ok(&["task", "reopen", "INF-123"]);
    assert_eq!(task.graph(), graph);
    assert!(task.repo.path().exists());
}

#[test]
fn linear_reopening_restores_the_parked_graph() {
    let task = GraphTask::new();
    task.task_run_ok(&["task", "run", "INF-123", "gated"]);
    let graph = task.graph();
    assert!(at_breakpoint(&graph["position"], "review"));
    task.complete_in_linear();
    assert_eq!(task.state(), "done");
    assert!(task.graph().is_null());
    assert!(task.status()["completion"].is_null());
    let rt = tokio::runtime::Runtime::new().unwrap();
    let scope = task
        .repo
        .path()
        .canonicalize()
        .unwrap()
        .display()
        .to_string();
    let store = &task.registered.store;
    let mut record: crate::test_linear_input::IssueFixture =
        loopflow_test_support::retained_task_input(&task.registered.database, &scope, "INF-123");
    let stale = record.clone();
    record.item.revision = Some("2026-10-07T12:00:00Z".into());
    record.item.state = Some("started".into());
    record.item.completed = false;
    rt.block_on(store.seed_issue(&scope, "linear", record, None))
        .unwrap();
    rt.block_on(store.seed_issue(&scope, "linear", stale, None))
        .unwrap();
    assert_eq!(task.state(), "active");
    assert_eq!(task.graph(), graph);
    assert!(task.status()["completion"].is_null());
}

#[test]
fn linear_completing_a_task_that_never_started_withdraws_it() {
    let task = GraphTask::new();
    task.complete_in_linear();
    assert!(task.status()["completion"].is_null());
    let ran = task.task_run(&["task", "run", "INF-123", "gated"]);
    assert!(!ran.success());
    assert!(
        ran.text.contains("terminal") || ran.text.contains("is done"),
        "{}",
        ran.text
    );
    assert!(support::recorded_graphs(task.home.path()).is_empty());
    assert_eq!(task.state(), "done");
}

#[test]
fn completion_preserves_retained_session_input_and_unknown_process_history() {
    let task = GraphTask::new();
    let db = rusqlite::Connection::open(task.home.path().join("loopflow.db")).unwrap();
    let exec = uuid::Uuid::new_v4().to_string();
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    db.execute("INSERT INTO processes(id,trace_id,cwd,started_at,command) VALUES(?1,?1,?2,?3,'historical inspection')",
        rusqlite::params![exec, task.repo.path().canonicalize().unwrap().to_str().unwrap(), now]).unwrap();
    db.execute("INSERT INTO agent_sessions(id,title,title_source,created_at,input_published,interactive,task_id,wave_id,cwd)
        VALUES('retained-input','retained input','generated',?1,0,0,?2,?3,?4)",
        rusqlite::params![now, task.registered.task.id.as_str(), task.registered.task.wave_id.as_ref().unwrap().as_str(), task.repo.path().to_str().unwrap()]).unwrap();
    db.execute("INSERT INTO session_inputs(session_id,receipt_key,observed_at,payload) VALUES('retained-input',?1,1,'{}')", [uuid::Uuid::new_v4().simple().to_string()]).unwrap();
    db.execute(
        "UPDATE agent_sessions SET current_capture=?1 WHERE id='retained-input'",
        [db.last_insert_rowid()],
    )
    .unwrap();
    let sessions: String = db.query_row("SELECT json_object('published',input_published,'completed',completed_at,'cwd',cwd) FROM agent_sessions WHERE id='retained-input'", [], |row| row.get(0)).unwrap();
    task.finish_after_provider_observation(&["task", "complete", "INF-123"]);
    assert!(task.graph().is_null());
    for _ in 0..2 {
        task.ok(&["task", "complete", "INF-123"]);
        assert_eq!(task.state(), "done");
        assert!(task.repo.path().exists());
    }
    let after: String = db.query_row("SELECT json_object('published',input_published,'completed',completed_at,'cwd',cwd) FROM agent_sessions WHERE id='retained-input'", [], |row| row.get(0)).unwrap();
    assert_eq!(sessions, after);
    let unfinished: bool = db
        .query_row(
            "SELECT completed_at IS NULL AND outcome IS NULL FROM processes WHERE id=?1",
            [&exec],
            |row| row.get(0),
        )
        .unwrap();
    assert!(unfinished);
    let count: i64 = db
        .query_row(
            "SELECT count(*) FROM task_events WHERE json_extract(kind_json,'$.kind')='completed'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 1);
}

#[test]
fn merged_delivery_completes_without_disposition_and_is_idempotent() {
    let task = GraphTask::new();
    task.publish(true);
    task.task_run_ok(&["task", "run", "INF-123", "findings"]);
    assert_ne!(task.state(), "done");
    assert!(task.repo.path().exists());
    task.finish_after_provider_observation(&["task", "complete", "INF-123"]);
    let graph = task.graph();
    task.ok(&["task", "complete", "INF-123"]);
    assert_eq!(task.graph(), graph);
    let status = task.status();
    assert_eq!(status["status"], "done");
    assert_eq!(status["pr"]["publication"]["github"]["number"], 42);
    assert!(status.get("follow_through").is_none());
    assert!(!task
        .run(&["task", "follow-up", "INF-123", "--none", "obsolete"])
        .status
        .success());
}

#[test]
fn unmerged_completion_in_graph_queues_without_replaying_it() {
    let task = GraphTask::with_tools(&[("gh", support::OPEN_GITHUB_PRS)]);
    support::set_fixture_github_origin(&task.repo);
    fs::write(
        task.repo.path().join(".lf/graphs/finish-proof.yaml"),
        "- cmd: task complete INF-123\n",
    )
    .unwrap();
    fs::write(
        task.repo.path().join(".lf/graphs/delivery.yaml"),
        "- graph: finish-proof\n",
    )
    .unwrap();
    task.publish(false);
    task.select_wave_graph("delivery");
    task.ok(&["-b", "task", "run", "INF-123", "delivery"]);
    assert_eq!(task.status()["completion"]["status"], "waiting");
    let graphs = support::recorded_graphs(task.home.path());
    assert!(!graphs.is_empty());
    assert!(graphs
        .iter()
        .all(|graph| graph.0.as_deref() == Some("succeeded")));
    task.publish(true);
    task.ok(&["task", "complete", "INF-123"]);
    assert_eq!(task.state(), "done");
    let graph = task.graph();
    task.ok(&["task", "complete", "INF-123"]);
    assert_eq!(task.graph(), graph);
    assert_eq!(support::recorded_graphs(task.home.path()), graphs);
}

#[test]
fn reopening_restores_a_live_attempt_and_completion_ends_its_run() {
    let task = holding_task();
    let worktree = tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(task.registered.store.get_task(&task.registered.task.id))
        .unwrap()
        .unwrap()
        .worktree
        .unwrap();
    let write = |path: &str, content: &str| {
        let path = worktree.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    };
    write(".lf/graphs/live-graph.yaml", "- graph: live\n");
    write(HOLD_SKILL.0, HOLD_SKILL.1);
    write(
        ".lf/graphs/live.yaml",
        &format!("{HOLD_STEP}- cmd: task complete INF-123\n"),
    );
    // The run names the checkout's graph file; no Wave selection is needed.
    let log_path = task.home.path().join("live.log");
    let log = fs::File::create(&log_path).unwrap();
    let mut held = HeldGraph {
        child: command(
            task.repo.path(),
            task.home.path(),
            &["-b", "task", "run", "INF-123", "live-graph"],
        )
        .stdout(log.try_clone().unwrap())
        .stderr(log)
        .spawn()
        .unwrap(),
        release: task.home.path().join("release"),
        caller: task.home.path().join("unused"),
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    // The native Task conversation also writes `ready`. Wait for the Graph's
    // headless provider before moving the Task out of its launch Wave.
    while !task.home.path().join("stream-ready").exists() {
        assert!(
            held.child.try_wait().unwrap().is_none() && Instant::now() < deadline,
            "{}",
            fs::read_to_string(&log_path).unwrap()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let before = task.graph();
    assert_eq!(before["position"]["running"], true);
    task.publish(false);
    let placement = task.status();
    assert!(placement["pr"]["id"].is_string());
    // `wave add` would make the Project in Linear, which this fixture can't reach.
    let repo = task.repo.path().canonicalize().unwrap();
    loopflow_execution::test_support::seed_wave_project(
        &task.registered.store.sqlite,
        repo.to_str().unwrap(),
        "other",
    )
    .unwrap();
    task.ok(&["work", "update", "INF-123", "--parent", "other"]);
    let moved = task.status();
    assert_eq!(moved["wave"], "other");
    assert_eq!(moved["pr"], placement["pr"]);
    assert_eq!(moved["worktree"], placement["worktree"]);
    assert_eq!(moved["branch"], placement["branch"]);
    assert_eq!(task.graph(), before);
    assert!(held.child.try_wait().unwrap().is_none());
    task.ok(&["work", "update", "INF-123", "--parent", "none"]);
    assert_eq!(task.status()["pr"], placement["pr"]);
    assert_eq!(task.graph(), before);
    assert!(held.child.try_wait().unwrap().is_none());
    task.ok(&[
        "task",
        "update",
        "INF-123",
        "--parent",
        task.registered.task.wave_id.as_ref().unwrap().as_str(),
    ]);
    assert_eq!(task.graph(), before);
    assert_eq!(task.status()["worktree"], placement["worktree"]);
    assert_eq!(task.status()["branch"], placement["branch"]);
    assert_eq!(task.status()["pr"], placement["pr"]);
    assert!(held.child.try_wait().unwrap().is_none());
    task.complete_in_linear();
    assert_eq!(task.state(), "done");
    assert!(task.graph().is_null());
    assert!(held.child.try_wait().unwrap().is_none());
    task.ok(&["task", "reopen", "INF-123"]);
    assert_ne!(task.state(), "done");
    assert_eq!(task.graph(), before);
    assert!(held.child.try_wait().unwrap().is_none());
    assert!(task.repo.path().exists());
    task.publish(true);
    fs::write(&held.release, "").unwrap();
    assert!(
        held.child.wait().unwrap().success(),
        "{}",
        fs::read_to_string(&log_path).unwrap()
    );
    assert_eq!(task.state(), "done");
    assert!(task.graph().is_null());
    let graphs = support::recorded_graphs(task.home.path());
    assert_eq!(graphs.len(), 1);
    assert_eq!(graphs[0].0.as_deref(), Some("succeeded"));
}

#[test]
fn subroutine_ends_with_work_open_until_explicit_completion() {
    let task = GraphTask::new();
    task.ok(&["-b", "run", "INF-123", "proof"]);
    assert_eq!(task.graph()["position"], at("end"));
    assert_ne!(task.state(), "done");
    assert!(task.status()["completion"].is_null());
    task.ok(&["work", "complete", "INF-123"]);
    assert_eq!(task.state(), "done");
}

#[test]
fn publish_only_flow_ends_without_waiting_for_the_pr_to_merge() {
    let task = stand_in_task();
    task.repo
        .create_file(".lf/graphs/share.yaml", "- review-and-publish\n");
    task.publish(false);
    task.ok(&["-b", "run", "INF-123", "share"]);
    assert_eq!(task.graph()["position"], at("end"));
    assert!(task.status()["completion"].is_null());
    assert_ne!(task.state(), "done");
}

#[test]
fn successful_final_graph_keeps_arrival_while_completion_waits_and_never_replays() {
    let task = GraphTask::new();
    task.repo.create_file(
        ".lf/graphs/final.yaml",
        "- graph: proof\n- checkpoint: accepted\n",
    );
    task.select_wave_graph("final");
    task.publish(false);
    task.ok(&["-b", "task", "run", "INF-123", "final"]);
    assert_eq!(task.status()["completion"]["status"], "waiting");
    let arrived = task.graph();
    assert_eq!(arrived["position"], at("end"));
    let graphs = support::recorded_graphs(task.home.path());
    assert_eq!(graphs.len(), 1);
    assert_eq!(graphs[0].0.as_deref(), Some("succeeded"));
    task.publish(true);
    task.ok(&["task", "complete", "INF-123"]);
    assert_eq!(task.graph(), arrived);
    assert_eq!(support::recorded_graphs(task.home.path()), graphs);
}

/// A Claude stand-in that records each first turn and, while `hold` exists in
/// LF_HOME, waits before answering.
const STAND_IN_CLAUDE: &str = r#"#!/usr/bin/python3
import json, os, sys, time
if sys.argv[1:] == ['auth', 'status']:
    sys.exit(0)
if '--version' in sys.argv:
    print('fixture')
    sys.exit(0)
home = os.environ['LF_HOME']
message = json.loads(sys.stdin.readline())
with open(os.path.join(home, 'stand-ins.jsonl'), 'a') as turns:
    turns.write(json.dumps(message['message']['content'][0]['text']) + '\n')
while os.path.exists(os.path.join(home, 'hold')):
    time.sleep(0.1)
message['session_id'] = 'stand-in'
print(json.dumps(message), flush=True)
print(json.dumps({'type': 'system', 'subtype': 'init', 'session_id': 'stand-in'}), flush=True)
print(json.dumps({'type': 'assistant', 'message': {'content': [{'type': 'text', 'text': 'The proof passes; advance.'}]}}), flush=True)
print(json.dumps({'type': 'result', 'uuid': 'stand-in-result', 'session_id': 'stand-in', 'subtype': 'success', 'is_error': False, 'result': 'The proof passes; advance.'}), flush=True)
for line in sys.stdin:
    pass
"#;

fn stand_in_task() -> GraphTask {
    stand_in_task_with_gh("#!/bin/sh\nexit 1\n")
}

fn stand_in_task_with_gh(gh: &str) -> GraphTask {
    let task = GraphTask::with_tools(&[("claude", STAND_IN_CLAUDE), ("gh", gh)]);
    task.repo.create_file(
        ".lf/graphs/feature.yaml",
        "- graph: proof\n- demo\n- breakpoint: review\n",
    );
    task.repo.create_file(
        ".lf/graphs/verified.yaml",
        "- demo\n- breakpoint: review\n- graph: land-proof\n- step: research\n- breakpoint: check\n",
    );
    task.repo.stage_all();
    task.repo.commit("Exercise workers before their reviews");

    loopflow_execution::config::files::update(&task.home.path().join("config.yaml"), |value| {
        value["agent"] = "claude".into();
        Ok(())
    })
    .unwrap();
    task
}

fn stand_ins(task: &GraphTask) -> Vec<String> {
    fs::read_to_string(task.home.path().join("stand-ins.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// The Task history lines that record auto turning on.
fn handoffs(task: &GraphTask) -> Vec<String> {
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(
            task.registered
                .store
                .task_events_after(&task.registered.task.id, 0),
        )
        .unwrap()
        .into_iter()
        .filter_map(|event| match event.kind {
            loopflow_execution::work::task::TaskEventKind::Progress { summary }
                if summary.starts_with("auto on: ") =>
            {
                Some(summary)
            }
            _ => None,
        })
        .collect()
}

/// Whether the Task carries a steer saying `direction`.
fn steered(task: &GraphTask, direction: &str) -> bool {
    task.registered
        .store
        .task_comments(&task.registered.task.id)
        .unwrap()
        .comments
        .iter()
        .any(|comment| {
            comment.body.starts_with(direction) && comment.body.contains("loopflow-steer:")
        })
}

fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(90);
    while !ready() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[test]
fn a_batch_task_run_runs_through_breakpoints_to_the_end() {
    let task = stand_in_task();
    let output = task.run(&["-b", "task", "run", "INF-123"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(task.graph()["position"], at("end"));
    // One Graph process ran proof and the demo worker.
    assert_eq!(support::recorded_graphs(task.home.path()).len(), 1);
    let has_conversation: bool = task
        .registered
        .store
        .sqlite
        .conn
        .lock()
        .unwrap()
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM agent_sessions
                           WHERE task_id=?1 AND interactive=1 AND agent_process_id IS NOT NULL)",
            [task.registered.task.id.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert!(
        !has_conversation,
        "the batch Run opened its Task conversation"
    );
    let turns = stand_ins(&task);
    assert_eq!(turns.len(), 1);
    assert!(turns[0].contains("lf:skill:demo"), "{}", turns[0]);
    assert_eq!(task.state(), "done");
    // `-b` stood in for its own run; it turned no auto on.
    assert!(task.status()["auto"].is_null());
}

#[test]
fn auto_on_runs_workers_through_their_breakpoints() {
    let task = stand_in_task();
    task.ok(&[
        "work",
        "update",
        "INF-123",
        "--auto",
        "on",
        "--reason",
        "good to go",
    ]);
    let output = task.run(&["-b", "run", "INF-123"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(task.graph()["position"], at("end"));
    assert_eq!(handoffs(&task).len(), 1);
    // `--reason` is the run's direction: a steer on the Task.
    assert!(steered(&task, "good to go"));
    // The review uses the ordinary demo worker.
    let turns = stand_ins(&task);
    assert_eq!(turns.len(), 1);
    assert!(turns[0].contains("lf:skill:demo"), "{}", turns[0]);
    // Reaching the end completed the Task; nothing remains to run.
    assert_eq!(task.state(), "done");
    task.auto_on();
    let error = refusal(task.run(&["-b", "run", "INF-123"]));
    assert!(error.contains("INF-123 is done"), "{error}");
}

#[test]
fn a_waited_auto_on_accepts_the_last_review_without_replaying_its_worker() {
    let task = stand_in_task();
    task.task_run_ok(&["task", "run", "INF-123"]);
    assert!(at_breakpoint(&task.graph()["position"], "review"));
    task.auto_on();
    let output = task.run(&["-b", "run", "INF-123"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert_eq!(task.graph()["position"], at("end"));
    assert_eq!(support::recorded_graphs(task.home.path()).len(), 1);
    assert_eq!(stand_ins(&task).len(), 1);
    assert_eq!(task.state(), "done");
}

#[test]
fn auto_on_at_the_last_breakpoint_completes_without_another_graph_run() {
    let task = stand_in_task();
    task.task_run_ok(&["task", "run", "INF-123"]);
    assert!(at_breakpoint(&task.graph()["position"], "review"));
    let graphs = support::recorded_graphs(task.home.path()).len();
    let runs = || {
        support::graph_runs(task.home.path(), Some("INF-123"), None)["entries"]
            .as_array()
            .unwrap()
            .to_vec()
    };
    let waiting = runs();
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0]["state"], "breakpoint");
    // With auto on nobody is waited for, so the Task runs.
    task.ok(&[
        "work",
        "update",
        "INF-123",
        "--auto",
        "on",
        "--reason",
        "good to go",
    ]);
    let on = task.task_run(&["run", "INF-123"]);
    assert!(on.success(), "{}", on.text);
    assert_eq!(task.graph()["position"], at("end"));
    assert_eq!(support::recorded_graphs(task.home.path()).len(), graphs);
    assert_eq!(stand_ins(&task).len(), 1);
    assert_eq!(handoffs(&task).len(), 1);
    let settled = runs();
    assert_eq!(settled.len(), 1);
    assert_eq!(settled[0]["id"], waiting[0]["id"]);
    assert_eq!(settled[0]["state"], "completed");
    assert!(settled[0]["continued_by"].is_null());
    // `--reason` is the run's direction: a steer on the Task.
    assert!(steered(&task, "good to go"));
    let status = task.status();
    assert_eq!(status["auto"]["state"], "on", "{status}");
    assert_eq!(status["auto"]["by"]["kind"], "person");
}

#[test]
fn replacing_a_parked_task_graph_keeps_its_recorded_position() {
    let task = GraphTask::new();
    task.repo.create_file(
        ".lf/graphs/original.yaml",
        "- graph: proof\n- breakpoint: review\n- graph: proof\n",
    );
    task.task_run_ok(&["task", "run", "INF-123", "original"]);
    let history = support::graph_runs(task.home.path(), Some("INF-123"), None);
    let waiting = &history["entries"][0];
    assert_eq!(waiting["state"], "breakpoint");

    let previous = task.primary_run_id();
    task.task_run_ok(&["task", "run", "INF-123", "proof"]);
    let current = task.primary_run_id();
    let replaced = task.task_run(&["run", &previous]);
    assert!(
        !replaced.success() && replaced.text.contains(&current),
        "{}",
        replaced.text
    );
    let ended = task.task_run(&["run", &current]);
    assert!(
        !ended.success() && ended.text.contains("has ended"),
        "{}",
        ended.text
    );
    let original = waiting["id"].as_str().unwrap();
    let detail = support::graph_run(task.home.path(), original);
    assert_eq!(detail["entry"]["state"], "completed");
    assert!(detail["entry"]["continued_by"].is_null());
    assert_eq!(detail["current"], 1);
    assert_eq!(detail["completed"], serde_json::json!([0]));
}

#[test]
fn auto_on_a_task_that_never_ran_leaves_exactly_one_run() {
    let task = stand_in_task();
    task.auto_on();
    let on = task.task_run(&["run", "INF-123"]);
    assert!(on.success(), "{}", on.text);
    assert!(on.text.contains("running as Run"), "{}", on.text);
    // One run completed the worker and accepted its result.
    assert_eq!(task.graph()["position"], at("end"));
    assert_eq!(support::recorded_graphs(task.home.path()).len(), 1);
    assert_eq!(stand_ins(&task).len(), 1);
    assert_eq!(task.status()["auto"]["state"], "on");
}

#[test]
fn a_waves_auto_on_takes_every_step_of_its_tasks_and_an_off_still_wins() {
    let task = stand_in_task();
    task.set_wave_setting("auto", "on");
    // A bare run: the Wave's setting, not the command, stands in at review.
    task.task_run_ok(&["task", "run", "INF-123"]);
    assert_eq!(task.graph()["position"], at("end"));
    assert_eq!(stand_ins(&task).len(), 1);
    assert!(
        task.text_status().contains("auto: on by wave config"),
        "{}",
        task.text_status()
    );
    // Reopened and taken up again, a Task keeps the off someone gave it.
    task.ok(&["task", "reopen", "INF-123"]);
    task.ok(&["work", "update", "INF-123", "--auto", "off"]);
    task.task_run_ok(&["task", "run", "INF-123", "findings"]);
    assert!(at_breakpoint(&task.graph()["position"], "findings"));
    assert_eq!(stand_ins(&task).len(), 1);
    assert!(
        task.text_status().contains("auto: off by "),
        "{}",
        task.text_status()
    );
}

#[test]
fn an_off_before_the_first_run_outlasts_a_waves_auto_on() {
    let task = stand_in_task();
    task.set_wave_setting("auto", "on");
    // The Task has taken up no Graph; the off is the Task's all the same.
    let off = task.run(&["work", "update", "INF-123", "--auto", "off"]);
    let off = String::from_utf8_lossy(&off.stdout);
    assert!(off.contains("INF-123: auto off"), "{off}");
    task.task_run_ok(&["task", "run", "INF-123"]);
    assert!(at_breakpoint(&task.graph()["position"], "review"));
    assert_eq!(stand_ins(&task).len(), 1);
    assert!(
        task.text_status().contains("auto: off by "),
        "{}",
        task.text_status()
    );
}

#[test]
fn auto_on_a_running_task_reports_its_run_and_starts_nothing() {
    let task = stand_in_task();
    fs::write(task.home.path().join("hold"), "").unwrap();
    let mut first = command(
        task.repo.path(),
        task.home.path(),
        &["-b", "task", "run", "INF-123"],
    )
    .stdin(std::process::Stdio::null())
    .stdout(std::process::Stdio::null())
    .stderr(std::process::Stdio::null())
    .spawn()
    .unwrap();
    wait_for("the stand-in", || !stand_ins(&task).is_empty());
    // Off first, so the `on` below is the run's.
    task.run(&["work", "update", "INF-123", "--auto", "off"]);
    assert!(
        task.text_status().contains("auto: off by "),
        "{}",
        task.text_status()
    );
    let live = task.served_auto_on();
    assert_eq!(live["execution"]["status"], "working", "{live}");
    assert_eq!(live["execution"]["auto"], true, "{live}");
    assert!(
        task.text_status().contains("auto: on by "),
        "{}",
        task.text_status()
    );
    fs::remove_file(task.home.path().join("hold")).unwrap();
    assert!(first.wait().unwrap().success());
    assert_eq!(task.graph()["position"], at("end"));
    assert_eq!(support::recorded_graphs(task.home.path()).len(), 1);
    assert_eq!(stand_ins(&task).len(), 1);
}

#[test]
fn merges_warning_follows_reachable_landing_steps() {
    let task = stand_in_task();
    task.repo.create_file(
        ".lf/graphs/post-merge-stop.yaml",
        "- demo\n- breakpoint: review\n- cmd: land\n- breakpoint: check\n",
    );
    task.repo.stage_all();
    task.repo.commit("Define post-merge-stop Graph");

    // Non-landing Graph with no interactive stops omits `merges:`.
    let no_merge = task.task_run(&["task", "run", "INF-123", "proof"]);
    assert!(no_merge.success(), "{}", no_merge.text);
    assert!(!no_merge.text.contains("merges:"), "{}", no_merge.text);

    // Custom Graph with a post-merge stop omits `merges:` before the pre-merge stop.
    let before_review = task.task_run(&["task", "run", "INF-123", "post-merge-stop"]);
    assert!(before_review.success(), "{}", before_review.text);
    assert!(at_breakpoint(&task.graph()["position"], "review"));
    assert!(
        !before_review.text.contains("merges:"),
        "{}",
        before_review.text
    );

    // Continuing past `review` crosses `land` before `check`, so it warns `merges:`.
    let crossing_land = task.task_run(&["task", "run", "INF-123"]);
    assert!(
        crossing_land.text.contains("merges:"),
        "{}",
        crossing_land.text
    );

    // Turning auto off again before landing still holds the live Run.
    let turns = stand_ins(&task).len();
    fs::write(task.home.path().join("hold"), "").unwrap();
    let mut first = command(
        task.repo.path(),
        task.home.path(),
        &["-b", "task", "run", "INF-123", "--from", "demo"],
    )
    .stdin(std::process::Stdio::null())
    .stdout(std::process::Stdio::null())
    .stderr(std::process::Stdio::null())
    .spawn()
    .unwrap();
    wait_for("the new demo worker", || {
        assert!(
            first.try_wait().unwrap().is_none(),
            "the Graph exited before its demo worker started"
        );
        stand_ins(&task).len() > turns
    });
    let live = task.served_auto_on();
    assert_eq!(live["execution"]["status"], "working", "{live}");
    assert_eq!(live["execution"]["auto"], true, "{live}");
    // Turn auto off so the live run stops cleanly at `land`.
    task.run(&["work", "update", "INF-123", "--auto", "off"]);
    fs::remove_file(task.home.path().join("hold")).unwrap();
    assert!(first.wait().unwrap().success());
    assert_eq!(task.graph()["position"], at("land"));
}

#[test]
fn auto_off_kills_nothing_and_its_run_carries_on() {
    let task = stand_in_task();
    fs::write(task.home.path().join("hold"), "").unwrap();
    task.auto_on();
    let mut first = command(
        task.repo.path(),
        task.home.path(),
        &["-b", "run", "INF-123"],
    )
    .stdin(std::process::Stdio::null())
    .stdout(std::process::Stdio::null())
    .stderr(std::process::Stdio::null())
    .spawn()
    .unwrap();
    wait_for("the stand-in", || !stand_ins(&task).is_empty());
    // State says a Graph runs; the setting says who takes its steps.
    assert_eq!(task.state(), "moving");
    assert!(
        task.text_status().contains("moving · auto: on by "),
        "{}",
        task.text_status()
    );
    let stopped = task.run(&["work", "update", "INF-123", "--auto", "off"]);
    let stopped = String::from_utf8_lossy(&stopped.stdout);
    assert!(stopped.contains("INF-123: auto off"), "{stopped}");
    // Auto is off; the step already standing in finishes.
    assert_eq!(task.state(), "moving");
    fs::remove_file(task.home.path().join("hold")).unwrap();
    assert!(first.wait().unwrap().success());
    let again = task.run(&["work", "update", "INF-123", "--auto", "off"]);
    let again = String::from_utf8_lossy(&again.stdout);
    assert!(again.contains("INF-123: auto off"), "{again}");
    assert!(
        task.text_status().contains("auto: off by "),
        "{}",
        task.text_status()
    );
    let json = task.run(&["task", "status", "INF-123", "--json"]);
    let json: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(json["auto"]["state"], "off", "{json}");
}

#[test]
fn auto_off_lands_once_a_person_takes_a_checkpoint_after_it() {
    review_and_land(false);
}

#[test]
fn auto_off_fenced_answer_survives_pause_and_resume() {
    review_and_land(true);
}

fn review_and_land(pause: bool) {
    let task = stand_in_task();
    task.repo.create_file(
        ".lf/graphs/review-land.yaml",
        "- graph: proof\n- checkpoint: review\n- demo\n- cmd: land\n",
    );
    task.repo.stage_all();
    task.repo.commit("Review before landing");
    let home = task.home.path();
    let shim = home.join("lf");
    crate::graph_tests::write_executable(
        &shim,
        &format!(
            r#"#!/bin/sh
case "$*" in
  land*) touch "$LF_HOME/landed"; exit 0;;
esac
exec '{}' "$@"
"#,
            loopflow_test_support::lf_binary()
        ),
    );
    task.ok(&["work", "update", "INF-123", "--auto", "off"]);
    task.task_run_ok(&["run", "INF-123", "review-land"]);
    assert!(at_breakpoint(&task.graph()["position"], "review"));
    let batch = task.task_run(&["-b", "run", "INF-123", "--generation", "1"]);
    assert!(
        !batch.success() && batch.text.contains("cannot take -b"),
        "{}",
        batch.text
    );
    if pause {
        fs::write(home.join("hold"), "").unwrap();
        task.ok(&["run", "INF-123", "--generation", "1"]);
        wait_for("the worker after the fenced answer", || {
            !stand_ins(&task).is_empty()
        });
        task.ok(&["task", "pause", "INF-123"]);
        fs::remove_file(home.join("hold")).unwrap();
    }
    let ran = task.ran(
        command(task.repo.path(), home, &["run", "INF-123"])
            .env("LF_BIN", &shim)
            .output()
            .unwrap(),
    );
    assert!(ran.success(), "{}", ran.text);
    assert!(home.join("landed").exists(), "{}", ran.text);
    assert_eq!(task.graph()["position"], at("end"));
    assert_eq!(task.status()["auto"]["state"], "off");
}

#[test]
fn auto_off_holds_after_a_stand_in_or_a_later_off() {
    for case in ["batch", "session", "auto", "later"] {
        let task = stand_in_task();
        task.repo.create_file(
            ".lf/graphs/review-land.yaml",
            "- graph: proof\n- checkpoint: review\n- demo\n- cmd: land\n- checkpoint: after\n",
        );
        task.repo.stage_all();
        task.repo
            .commit("Hold the worker between review and landing");
        let home = task.home.path();
        let off = || task.ok(&["work", "update", "INF-123", "--auto", "off"]);
        if case == "auto" {
            task.auto_on();
        } else {
            if case != "later" {
                off();
            }
            task.task_run_ok(&["run", "INF-123", "review-land"]);
            assert!(at_breakpoint(&task.graph()["position"], "review"));
        }
        fs::write(home.join("hold"), "").unwrap();
        let args: &[&str] = match case {
            "auto" => &["run", "INF-123", "review-land"],
            "batch" => &["-b", "run", "INF-123"],
            _ => &["run", "INF-123"],
        };
        let mut cmd = command(task.repo.path(), home, args);
        if case == "session" {
            cmd.env("LF_CALLER_SESSION", "session_other");
        }
        let child = cmd
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        wait_for("the worker after review", || !stand_ins(&task).is_empty());
        if matches!(case, "auto" | "later") {
            off();
        }
        fs::remove_file(home.join("hold")).unwrap();
        let ran = task.ran(child.wait_with_output().unwrap());
        assert!(ran.success(), "{case}: {}", ran.text);
        assert_eq!(task.graph()["position"], at("land"), "{case}");
        let status = task.text_status();
        assert!(
            status.contains("lf run INF-123 --from review"),
            "{case}: {status}"
        );
    }
}

#[test]
fn auto_off_sticks_through_a_headless_relaunch() {
    let task = stand_in_task();
    task.repo
        .create_file(".lf/graphs/landing.yaml", "- graph: proof\n- cmd: land\n");
    // A person turns auto off; it stands though auto was never on.
    task.task_run_ok(&["task", "run", "INF-123"]);
    let stopped = task.run(&["work", "update", "INF-123", "--auto", "off"]);
    assert!(stopped.status.success());
    // A run with nothing interactive ahead would merge; under the stop it
    // waits at the landing step instead.
    let ran = task.task_run(&["task", "run", "INF-123", "landing"]);
    assert!(ran.success(), "{}", ran.text);
    assert!(
        ran.text.contains("Waiting at land: auto is off (")
            && ran
                .text
                .contains("`lf work update INF-123 --auto on` then `lf run INF-123`."),
        "{}",
        ran.text
    );
    assert_eq!(task.graph()["position"], at("land"));
    // Relaunched headless from its first step, `-b` leaves the stop.
    let again = task.run(&["-b", "task", "run", "INF-123", "--from", "proof"]);
    assert!(
        again.status.success(),
        "{}",
        String::from_utf8_lossy(&again.stderr)
    );
    assert_eq!(task.graph()["position"], at("land"));
    assert!(handoffs(&task).is_empty());
    let status = task.status();
    assert_eq!(status["auto"]["state"], "off", "{status}");
    assert_eq!(status["auto"]["by"]["kind"], "person");
    // Status says why it waits and what lands it, not "finished" and a run.
    let text = task.text_status();
    assert!(
        text.contains("latest Graph: Waiting at land: auto is off (")
            && text.contains("`lf work update INF-123 --auto on` then `lf run INF-123`."),
        "{text}"
    );
    assert!(text.contains("action: no_action"), "{text}");
    task.ok(&["task", "pause", "INF-123"]);
    let held = task.text_status();
    assert!(held.contains("Paused at land."), "{held}");
    assert!(
        held.contains("latest Graph: Waiting at land while the Task is paused"),
        "{held}"
    );
    assert!(!held.contains("lf work update INF-123 --auto on"), "{held}");
    assert_eq!(task.graph()["control"]["action"], "wait");
    task.ok(&["task", "run", "INF-123"]);
    assert_eq!(task.graph()["position"], at("land"));
    assert_eq!(
        task.graph()["control"],
        serde_json::json!({"action": "wait", "label": "Waiting: land"})
    );
    // Standing at the landing step, a plain relaunch waits there again.
    let waiting = task.task_run(&["task", "run", "INF-123"]);
    assert!(waiting.success(), "{}", waiting.text);
    assert_eq!(task.graph()["position"], at("land"));
    assert!(
        task.text_status().contains("auto: off by "),
        "{}",
        task.text_status()
    );
}

#[test]
fn a_run_that_fails_the_same_way_stops_and_keeps_auto_on() {
    let task = GraphTask::new();
    let mark = last_graph(task.home.path());
    // `gate` refuses identically until the repository defines `late`.
    task.auto_on();
    let output = task.run(&["-b", "run", "INF-123", "gate"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(
        stderr.contains("failed 3 times with the same error"),
        "{stderr}"
    );
    // The foreground run finished all three attempts and left auto on.
    assert_eq!(attempts(task.home.path(), mark), ["failed"]);
    assert_eq!(task.state(), "idle");
    assert_eq!(task.status()["auto"]["state"], "on");
    let stopped = task.run(&["work", "update", "INF-123", "--auto", "off"]);
    let stopped = String::from_utf8_lossy(&stopped.stdout);
    assert!(stopped.contains("INF-123: auto off"), "{stopped}");
}

#[test]
fn an_auto_run_completes_when_its_pr_merges_mid_run() {
    let task = stand_in_task();
    fs::write(task.home.path().join("hold"), "").unwrap();
    task.auto_on();
    let first = command(
        task.repo.path(),
        task.home.path(),
        &["-b", "run", "INF-123"],
    )
    .stdin(std::process::Stdio::null())
    .stdout(std::process::Stdio::piped())
    .stderr(std::process::Stdio::null())
    .spawn()
    .unwrap();
    wait_for("the stand-in", || !stand_ins(&task).is_empty());
    // Someone merges the PR by hand while the stand-in is still working.
    task.publish(true);
    fs::remove_file(task.home.path().join("hold")).unwrap();
    let output = first.wait_with_output().unwrap();
    assert!(output.status.success());
    // The merge interrupts nothing: the stand-in at review finishes into `end`.
    assert_eq!(task.state(), "done");
    assert_eq!(task.graph()["position"], at("end"));
    assert_eq!(stand_ins(&task).len(), 1);
}

#[test]
fn an_auto_run_meets_a_hand_merged_pr_at_its_landing_step() {
    let task = stand_in_task();
    task.task_run_ok(&["task", "run", "INF-123", "verified"]);
    assert!(at_breakpoint(&task.graph()["position"], "review"));
    // Someone merged the PR by hand while the Task waited at review.
    task.publish(true);
    task.auto_on();
    let output = task.run(&["-b", "run", "INF-123"]);
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    // The run continued through landing and checked the merged work.
    assert_eq!(task.state(), "done");
    assert_eq!(task.graph()["position"], at("end"));
    let turns = stand_ins(&task);
    assert_eq!(turns.len(), 2, "{turns:?}");
    assert!(turns[1].contains("lf:skill:research"), "{}", turns[1]);
}

fn debug_run(task: &GraphTask) -> String {
    let db = rusqlite::Connection::open(task.home.path().join("loopflow.db")).unwrap();
    let mut out = String::new();
    for sql in [
        "SELECT json_array(step,run_start,lf_process_id,restarts,restarted_at) FROM primary_runs",
        "SELECT json_array(lf_process_id,graph,started_at,ended_at,pid,exit_code) FROM run_attempts",
        "SELECT json_array(task_id,auto) FROM primary_runs",
    ] {
        let mut query = db.prepare(sql).unwrap();
        for row in query.query_map([], |row| row.get::<_, String>(0)).unwrap() {
            out.push_str(&row.unwrap());
            out.push('\n');
        }
    }
    out
}

#[test]
fn sigterm_to_the_graph_interrupts_its_active_step_without_recovery() {
    let task = holding_task();
    task.repo.create_file(".lf/graphs/proof.yaml", HOLD_STEP);
    let mut held = HeldGraph {
        child: command(task.repo.path(), task.home.path(), LAUNCHES[0])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap(),
        release: task.home.path().join("release"),
        caller: task.home.path().join("unused"),
    };
    wait_for("the active worker", || {
        assert!(held.child.try_wait().unwrap().is_none());
        task.home.path().join("stream-ready").exists()
    });
    let db = rusqlite::Connection::open(task.home.path().join("loopflow.db")).unwrap();
    // The batch launcher waits for the detached Graph's exit.
    let pid: i32 = db
        .query_row(
            "SELECT pid FROM run_attempts WHERE ended_at IS NULL",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(pid > 1);
    // SAFETY: this is the active Graph in the fixture's private Home.
    assert_eq!(unsafe { libc::kill(pid, libc::SIGTERM) }, 0);
    assert_eq!(held.child.wait().unwrap().code(), Some(130));
    wait_for("the step to record its interruption", || {
        db.query_row(
            "SELECT exit_code IS 130 FROM run_steps WHERE lf_process_id IS NOT NULL",
            [],
            |row| row.get::<_, bool>(0),
        )
        .unwrap()
    });
    assert_eq!(attempts(task.home.path(), 0), ["interrupted"]);
    assert!(loopflow_execution::ops::task::run_recovery::died_run(
        &task.registered.store.sqlite,
        &task.registered.task.id
    )
    .unwrap()
    .is_none());
}

/// Stop the fixture server so all CLI reads can observe the crash before settlement.
fn crash_run(task: &mut GraphTask, args: &[&str]) {
    let turns = stand_ins(task).len();
    let hold = task.home.path().join("hold");
    fs::write(&hold, "").unwrap();
    task.ok(&[&["task", "run", "INF-123"], args].concat());
    wait_for("the stand-in", || stand_ins(task).len() > turns);
    task.server.stop();
    let db = rusqlite::Connection::open(task.home.path().join("loopflow.db")).unwrap();
    let (graph, step): (i32, i32) = db
        .query_row(
            "SELECT a.pid,s.pid FROM runs r
         JOIN run_attempts a ON a.lf_process_id=r.lf_process_id AND a.run_id=r.run_id
         JOIN run_steps s ON s.graph_lf_process_id=a.lf_process_id
         WHERE r.task_id=?1 AND r.is_primary AND r.run_pid IS NULL AND a.task_carrier_id IS NULL
           AND a.ended_at IS NULL AND s.ended_at IS NULL AND s.pid IS NOT NULL",
            [task.registered.task.id.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    let sqlite = &task.registered.store.sqlite;
    let id = &task.registered.task.id;
    for pid in [graph, step] {
        assert!(pid > 1);
        // SAFETY: these are the two live PIDs in this fixture's private Home.
        assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
        if pid == graph {
            wait_for("the Graph to exit", || {
                // SAFETY: signal 0 probes this fixture's Graph.
                unsafe { libc::kill(graph, 0) == -1 }
            });
            assert!(
                loopflow_execution::ops::task::run_recovery::died_run(sqlite, id)
                    .unwrap()
                    .is_none()
            );
            task.check_run("running", "Running demo");
        }
    }
    fs::remove_file(hold).unwrap();
    wait_for("the Graph and step to exit", || {
        loopflow_execution::ops::task::run_recovery::died_run(sqlite, id)
            .unwrap()
            .is_some()
    });
    task.check_run("interrupted", "stopped at demo");
    assert_eq!(
        sqlite.task_state(id).unwrap(),
        loopflow_storage::execution::TaskState::Moving
    );
    task.server = MachineServer::start_with_path(
        loopflow_test_support::lf_binary(),
        task.home.path(),
        &std::env::var("PATH").unwrap(),
    );
}

#[test]
fn sigkill_leaves_one_dead_attempt_and_recovery_restarts_at_the_saved_cursor() {
    let mut task = stand_in_task();
    crash_run(&mut task, &["feature"]);
    wait_for("the recovered Run to stop at review", || {
        at_breakpoint(&task.graph()["position"], "review")
    });
    let db = rusqlite::Connection::open(task.home.path().join("loopflow.db")).unwrap();
    let assert_stopped = |task: &GraphTask, index: usize| {
        let output = task.run(&["task", "status", "INF-123", "--json"]);
        assert!(output.status.success(), "{output:?}");
        let status: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let graphs = status["graph_processes"].as_array().unwrap();
        assert_eq!(graphs[index]["state"], "stopped", "{graphs:?}");
        assert!(graphs.iter().all(|graph| graph["state"] != "current"));
        let id = graphs[index]["id"].as_str().unwrap();
        let text = task.text_status();
        assert!(
            text.contains(&format!("Graph: {id}  feature  Stopped")),
            "{text}"
        );
        let settled: bool = db
            .query_row(
                "SELECT a.ended_at IS NOT NULL AND a.pid IS NULL AND a.os_started_at IS NULL
                    AND a.exit_code IS NULL AND a.error IS NULL AND s.ended_at IS NOT NULL AND s.pid IS NULL
                    AND s.os_started_at IS NULL
             FROM run_attempts a JOIN run_steps s ON s.graph_lf_process_id=a.lf_process_id
             WHERE a.lf_process_id=?1 ORDER BY s.seq DESC LIMIT 1",
                [id],
                |row| row.get(0),
            )
            .unwrap();
        assert!(settled, "{id}");
    };
    assert_stopped(&task, 0);
    assert!(task.status()["auto"].is_null());
    let attempts = support::recorded_graphs(task.home.path());
    assert_eq!(attempts.len(), 2, "{}", debug_run(&task));
    assert_eq!(attempts[0].1.len(), 2);
    assert_eq!(attempts[1].1.len(), 1);
    assert_eq!(attempts[1].1[0]["label"], "demo");
    assert_eq!(
        db.query_row(
            "SELECT count(DISTINCT run_id) FROM run_attempts",
            [],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );

    // A Run restarted five times without progress waits for a person.
    db.execute(
        "UPDATE runs SET restarts=5,restarted_at=unixepoch() WHERE task_id=?1",
        [task.registered.task.id.as_str()],
    )
    .unwrap();
    crash_run(&mut task, &["--from", "demo"]);
    wait_for("recovery to settle the exhausted attempt", || {
        db.query_row(
            "SELECT a.ended_at IS NOT NULL FROM primary_runs r
             JOIN run_attempts a ON a.lf_process_id=r.lf_process_id WHERE r.task_id=?1",
            [task.registered.task.id.as_str()],
            |row| row.get::<_, bool>(0),
        )
        .unwrap_or(false)
    });
    assert_stopped(&task, 2);
    assert_ne!(
        task.registered
            .store
            .sqlite
            .task_state(&task.registered.task.id)
            .unwrap(),
        loopflow_storage::execution::TaskState::Moving
    );
    let execution = task.status()["execution"].clone();
    assert!(execution["died"]["at"].is_string(), "{execution}");
    // The conversation's words: what it left it for, then the command.
    let reason = execution["reason"].as_str().unwrap_or_default();
    assert!(
        reason.starts_with("Run died ")
            && reason.ends_with("at demo · started 5 times; `lf run INF-123` starts it again"),
        "{execution} {}",
        debug_run(&task)
    );
    assert_eq!(execution["state"], "blocked");
    assert_eq!(execution["died"]["at_step"], "demo");
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(
        support::recorded_graphs(task.home.path()).len(),
        attempts.len() + 1,
        "recovery exceeded its restart budget"
    );
}

#[test]
fn unassign_reclaims_the_custom_pr_branch_and_runs_from_the_beginning() {
    let fixture = GraphTask::with_tools(&[(
        "gh",
        r#"#!/bin/sh
case "$*" in
  --version) echo "gh fixture" ;;
  "pr list --head "*inf-124-custom" "*) echo '[{"number":42,"state":"OPEN","url":"https://github.com/fixture/repo/pull/42"}]' ;;
  *) exit 1 ;;
esac
"#,
    )]);
    let task = unplaced_issue(&fixture, Some("tracker-name"));
    let db = &fixture.registered.store.sqlite;
    fixture.repo.push_new_branch("main");
    fixture.ok(&[
        "worktree", "create", "--work", "INF-124", "--name", "custom",
    ]);
    let placed = db.task(&task.id).unwrap().unwrap();
    assert!(placed.branch.ends_with("inf-124-custom"));
    let workspace = db
        .live_task_workspace(&task.id, &task.repository_id)
        .unwrap()
        .unwrap();
    let now = time::OffsetDateTime::now_utc();
    db.reserve_workspace_pr(&workspace.id, now).unwrap();
    db.attach_workspace_pr(
        &workspace.id,
        &GithubPr {
            number: 42,
            url: "https://github.com/fixture/repo/pull/42".into(),
            head_sha: None,
        },
        false,
        now,
    )
    .unwrap();
    let review = || {
        let graph = loopflow_execution::store::task_work::task_work(
            db,
            &task.id,
            crate::lf::navigation::command_merges,
        )
        .unwrap()
        .graph
        .unwrap();
        assert!(at_breakpoint(
            &serde_json::to_value(graph.position).unwrap(),
            "review"
        ));
    };
    fixture.task_run_ok(&["task", "run", "INF-124", "feature"]);
    review();
    fs::write(placed.worktree.unwrap().join("handoff"), "saved").unwrap();
    fixture.ok(&["work", "unassign", "INF-124"]);
    assert!(db.task_graph_record(&task.id).unwrap().is_none());
    assert_eq!(
        db.task_issue_branch(&task.id).unwrap().suggested.as_deref(),
        Some("tracker-name")
    );
    fixture.ok(&["work", "claim", "INF-124"]);
    fixture.task_run_ok(&["task", "run", "INF-124", "feature"]);
    review();
    let reclaimed = db.task(&task.id).unwrap().unwrap();
    assert_eq!(reclaimed.branch, placed.branch);
    assert_eq!(
        fs::read_to_string(reclaimed.worktree.unwrap().join("handoff")).unwrap(),
        "saved"
    );
    fixture.ok(&["work", "unassign", "INF-124"]);
    fixture.ok(&[
        "worktree", "create", "--work", "INF-124", "--name", "another",
    ]);
    let release = fixture.run(&["work", "unassign", "INF-124"]);
    assert!(release.status.success(), "{release:?}");
    let notice = String::from_utf8_lossy(&release.stderr);
    assert!(
        notice.contains("inf-124-another") && notice.contains("tracker-name"),
        "{notice}"
    );
    fixture.ok(&["worktree", "create", "--work", "INF-124"]);
    assert_eq!(db.task(&task.id).unwrap().unwrap().branch, "tracker-name");
}

#[test]
fn unassign_on_another_machine_recovers_the_published_head_without_local_history() {
    let fixture = GraphTask::with_tools(&[(
        "gh",
        r#"#!/bin/sh
case "$*" in
  --version) echo "gh fixture" ;;
  "pr view 42 --json "*) echo '{"state":"OPEN","headRefName":"custom-head","isCrossRepository":false}' ;;
  "pr list --head custom-head "*) echo '[{"number":42,"state":"OPEN","url":"https://github.com/fixture/repo/pull/42"}]' ;;
  *) exit 1 ;;
esac
"#,
    )]);
    let task = unplaced_issue(&fixture, Some("tracker-name"));
    let db = &fixture.registered.store.sqlite;
    db.conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE tasks SET planning_pull_request=?1 WHERE id=?2",
            [
                r#"{"number":42,"url":"https://github.com/fixture/repo/pull/42","phase":"open","merged_at":null}"#,
                task.id.as_str(),
            ],
        )
        .unwrap();
    fixture.repo.push_new_branch("main");
    loopflow_execution::git::git_stdout(
        fixture.repo.path(),
        &["push", "origin", "HEAD:refs/heads/custom-head"],
    )
    .unwrap();
    fixture.ok(&["worktree", "create", "--work", "INF-124"]);
    assert_eq!(db.task(&task.id).unwrap().unwrap().branch, "custom-head");
    assert_eq!(
        db.active_task_pr(&task.id)
            .unwrap()
            .unwrap()
            .github()
            .unwrap()
            .number,
        42
    );
}

#[test]
fn unassign_stops_a_running_auto_flow_and_releases_its_checkout() {
    let task = stand_in_task_with_gh(
        r#"#!/bin/sh
case "$*" in
  --version) echo "gh fixture" ;;
  "pr list --head launch-proof "*) echo '[{"number":42,"state":"OPEN","url":"https://github.com/fixture/repo/pull/42"}]' ;;
  *) exit 1 ;;
esac
"#,
    );
    // This fixture normally runs in the primary checkout, which cannot be released.
    task.repo.checkout("main");
    let checkout = task.home.path().canonicalize().unwrap().join("linked");
    loopflow_execution::git::git_stdout(
        task.repo.path(),
        &[
            "worktree",
            "add",
            checkout.to_str().unwrap(),
            "launch-proof",
        ],
    )
    .unwrap();
    let db = &task.registered.store.sqlite;
    let id = &task.registered.task.id;
    db.conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE workspaces SET path=?1 WHERE work_id=?2",
            [checkout.to_str().unwrap(), id.as_str()],
        )
        .unwrap();
    fs::write(task.home.path().join("hold"), "").unwrap();
    task.auto_on();
    let mut first = command(
        task.repo.path(),
        task.home.path(),
        &["-b", "run", "INF-123"],
    )
    .stdin(std::process::Stdio::null())
    .stdout(std::process::Stdio::null())
    .stderr(std::process::Stdio::null())
    .spawn()
    .unwrap();
    wait_for("the stand-in", || !stand_ins(&task).is_empty());
    let session: String = db.conn.lock().unwrap().query_row(
        "SELECT id FROM agent_sessions WHERE task_id=?1 AND interactive=0 ORDER BY rowid DESC LIMIT 1",
        [id.as_str()], |row| row.get(0)
    ).unwrap();
    task.publish(false);
    fs::write(checkout.join("handoff"), "saved").unwrap();
    task.ok(&["task", "unassign", "INF-123"]);
    wait_for("the interrupted Flow to exit", || {
        first.try_wait().unwrap().is_some()
    });
    assert!(!checkout.exists());
    assert!(!db.task_owned(id).unwrap());
    assert!(db.task_auto(id).unwrap().is_none());
    assert!(db.task_graph_record(id).unwrap().is_none());
    assert_eq!(
        db.task_state(id).unwrap(),
        loopflow_storage::execution::TaskState::Unstarted
    );
    assert!(db.task_open_work(id).unwrap().is_empty());
    assert!(!support::recorded_graphs(task.home.path()).is_empty());
    assert_eq!(stand_ins(&task).len(), 1);
    let json = |args: &[&str]| -> serde_json::Value {
        let output = task.run(args);
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    };
    let sessions = json(&["session", "ls", "--work", "INF-123", "--finished", "--json"]);
    assert!(sessions.to_string().contains(&session), "{sessions}");
    let list = json(&["work", "ls", "--json"]);
    let row = list
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["task"]["id"] == id.as_str())
        .unwrap();
    assert_eq!(row["lifecycle"], "unstarted");
    assert_eq!(row["section"], "backlog");
    assert!(row["owner"].is_null() && row["execution"].is_null());
    assert_eq!(row["pr"]["number"], 42);
    let show = json(&["work", "show", "INF-123", "--json"]);
    assert_eq!(
        show.get("execution"),
        Some(&serde_json::Value::Null),
        "{show}"
    );
    let state = json(&["machine", "state", "--json"]);
    assert!(!state["machines"][0]["reading"]["value"]["works"]
        .as_array()
        .unwrap()
        .iter()
        .any(|w| w["work_id"] == id.as_str()));
    task.ok(&["work", "claim", "INF-123"]);
    assert!(db.task(id).unwrap().unwrap().worktree.is_none());
    task.ok(&["worktree", "create", "--work", "INF-123"]);
    let placed = db.task(id).unwrap().unwrap();
    assert_eq!(placed.branch, "launch-proof");
    let workspace = db
        .live_task_workspace(id, &placed.repository_id)
        .unwrap()
        .unwrap();
    db.reserve_workspace_pr(&workspace.id, time::OffsetDateTime::now_utc())
        .unwrap();
    assert_eq!(
        db.active_task_pr(id)
            .unwrap()
            .unwrap()
            .github()
            .unwrap()
            .number,
        42
    );
    assert_eq!(
        fs::read_to_string(placed.worktree.unwrap().join("handoff")).unwrap(),
        "saved"
    );
    assert!(db.task_graph_record(id).unwrap().is_none());
    task.ok(&["work", "unassign", "INF-123"]);
    task.ok(&["worktree", "create", "--work", "INF-123", "--name", "fresh"]);
    let fresh = db.task(id).unwrap().unwrap();
    assert!(fresh.branch.ends_with("inf-123-fresh"));
    assert!(!fresh.worktree.unwrap().join("handoff").exists());
}

#[test]
fn auto_on_runs_new_work_on_a_reopened_task_despite_its_old_merged_pr() {
    let task = stand_in_task();
    // The first delivery merged and completed the Task; then it was reopened.
    task.publish(true);
    task.ok(&["task", "complete", "INF-123"]);
    assert_eq!(task.state(), "done");
    task.ok(&["task", "reopen", "INF-123", "--reason", "new repair"]);
    assert_ne!(task.state(), "done");
    task.auto_on();
    let output = task.run(&["-b", "run", "INF-123", "feature"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // The old merge settled nothing: the new graph ran, standing in at review.
    assert!(!stdout.contains("its PR merged"), "{stdout}");
    assert_eq!(support::recorded_graphs(task.home.path()).len(), 1);
    assert_eq!(stand_ins(&task).len(), 1);
    assert_eq!(task.graph()["position"], at("end"));
}

/// A Claude stand-in that records its first turn and answers that the step is
/// blocked on something only a person can do.
const BLOCKED_CLAUDE: &str = r#"#!/usr/bin/python3
import json, os, sys
if '--version' in sys.argv:
    print('fixture')
    sys.exit(0)
home = os.environ['LF_HOME']
message = json.loads(sys.stdin.readline())
with open(os.path.join(home, 'stand-ins.jsonl'), 'a') as turns:
    turns.write(json.dumps(message['message']['content'][0]['text']) + '\n')
message['session_id'] = 'stand-in'
print(json.dumps(message), flush=True)
print(json.dumps({'type': 'system', 'subtype': 'init', 'session_id': 'stand-in'}), flush=True)
summary = 'Main-source checks pass; the installed release must be checked first.'
decision = {'decision': 'blocked', 'summary': None, 'reason': summary}
keep_claude_turn(message, summary, decision)
print(json.dumps({'type': 'result', 'uuid': 'stand-in-result', 'session_id': 'stand-in', 'subtype': 'success', 'is_error': False, 'result': summary, 'structured_output': decision}), flush=True)
for line in sys.stdin:
    pass
"#;

#[test]
fn an_auto_run_blocked_at_verification_waits_there_without_building_again() {
    let task =
        GraphTask::with_tools(&[("claude", support::claude_stand_in(BLOCKED_CLAUDE).as_str())]);
    loopflow_execution::config::files::update(&task.home.path().join("config.yaml"), |value| {
        value["agent"] = "claude".into();
        Ok(())
    })
    .unwrap();
    task.repo.create_file(
        ".lf/graphs/verifying.yaml",
        "- loop:\n    - graph: proof\n    - step: research\n    - breakpoint: check\n",
    );
    task.repo.stage_all();
    task.repo.commit("Define the verifying Graph");
    let held = Some(i32::from(loopflow_execution::process::GraphHeld::EXIT));
    task.auto_on();
    let first = task.run(&["-b", "run", "INF-123", "verifying"]);
    assert_eq!(first.status.code(), held, "{first:?}");
    let position = task.graph()["position"].clone();
    assert!(at_breakpoint(&position, "check"), "{position}");
    assert!(task
        .text_status()
        .contains("the installed release must be checked first"));
    let again = task.run(&["task", "run", "INF-123"]);
    assert!(!again.status.success());
    assert_eq!(task.graph()["position"], position);
    task.task_run_ok(&[
        "task",
        "run",
        "INF-123",
        "--at-arrival",
        position["arrival"].as_str().unwrap(),
        "--decision",
        "advance",
        "--reason",
        "Checked the installed release",
    ]);
    assert_eq!(task.graph()["position"], at("end"));
    assert_eq!(stand_ins(&task).len(), 1);
    assert_eq!(support::recorded_graphs(task.home.path()).len(), 1);
}

#[test]
fn failed_flow_retry_inside_xor_loop() {
    let task = GraphTask::new();
    let (repo, home) = (task.repo.path(), task.home.path());
    let (bin, path) = crate::graph_tests::nested_retry_fixture(repo, home);
    task.repo.stage_all();
    task.repo.commit("Define nested retry");
    let run = |args: &[&str]| {
        task.ran(
            command(repo, home, args)
                .env("LF_BIN", bin.path().join("lf"))
                .env("PATH", &path)
                .output()
                .unwrap(),
        )
    };
    let failed = run(&["-b", "-a", "codex", "run", "INF-123", "retry-loop"]);
    assert!(failed.text.contains("failed 3 times"), "{}", failed.text);
    crate::graph_tests::finish_nested_retry(repo, home, |id| {
        let ran = run(&["-b", "-a", "codex", "run", id]);
        assert!(ran.success(), "{}", ran.text);
    });
}

impl GraphTask {
    fn check_run(&self, state: &str, sentence: &str) -> serde_json::Value {
        let json = |args: &[&str]| {
            let out = self.run(args);
            serde_json::from_slice::<serde_json::Value>(&out.stdout)
                .unwrap_or_else(|_| panic!("{args:?}: {out:?}"))
        };
        let work = json(&["work", "show", "INF-123", "--json"]);
        let execution = &work["execution"];
        let primary = &execution["primary_run"];
        let id = primary["id"].as_str().unwrap();
        assert_eq!(primary["state"], state, "{execution}");
        let machine = json(&["machine", "state", "--json"]);
        let works = machine["machines"][0]["reading"]["value"]["works"]
            .as_array()
            .unwrap_or_else(|| panic!("{machine}"));
        let reading = works
            .iter()
            .find(|w| w["primary_run"]["id"] == id)
            .unwrap_or_else(|| panic!("{machine}"));
        assert_eq!(reading["primary_run"], *primary);
        assert_eq!(reading["failed"], state == "failed");
        let show = json(&["run", "show", id, "--json"]);
        assert_eq!(show["status"]["state"], state, "{show}");
        assert_eq!(reading["sentence"], show["sentence"]);
        assert_eq!(execution["sentence"], show["sentence"]);
        assert!(
            show["sentence"].as_str().unwrap().contains(sentence),
            "{show}"
        );
        let list = json(&["run", "ls", "--json"]);
        assert_eq!(list["entries"][0]["run_id"], id);
        assert_eq!(list["entries"][0]["sentence"], show["sentence"]);
        show
    }
}

#[test]
fn failed_flow_retry_reconciles_landing() {
    for merged_before_failure in [false, true] {
        let task = GraphTask::with_tools(&[(
            "gh",
            r#"#!/bin/sh
case "$*" in
  --version) exit 0;;
  *--cache*) exit 1;;
  "api "*repos/fixture/repo/pulls/42)
    [ -f "$LF_HOME/merged" ] || exit 1
    echo observed >> "$LF_HOME/events"
    head=$(git rev-parse HEAD)
    echo "{\"state\":\"closed\",\"merged\":true,\"merged_at\":\"2026-07-21T19:00:00Z\",\"merge_commit_sha\":\"$head\",\"number\":42,\"html_url\":\"https://github.com/fixture/repo/pull/42\",\"head\":{\"sha\":\"$head\"}}"
    ;;
  "pr create"*|"pr merge"*|"api graphql"*) echo mutation >> "$LF_HOME/events"; exit 1;;
  *) exit 1;;
esac
"#,
        )]);
        let home = task.home.path();
        // Edit the local Flow without changing the PR head or dirtying its checkout.
        task.repo
            .create_file(".gitignore", ".lf/graphs/ship-proof.yaml\n");
        task.repo.create_file(
            ".lf/graphs/ship-proof.yaml",
            "- cmd: flow show gate\n- cmd: land\n- cmd: flow show verified\n",
        );
        task.repo.stage_all();
        task.repo.commit("Define waited landing");
        task.publish(false);
        task.auto_on();
        let shim = home.join("lf");
        crate::graph_tests::write_executable(
            &shim,
            &format!(
                r#"#!/bin/sh
case "$*" in
  *'flow show gate'*) echo gate >> "$LF_HOME/events"; exit 0;;
  *'flow show verified'*) echo verify >> "$LF_HOME/events"; exit 0;;
  land*)
    echo land >> "$LF_HOME/events"
    if [ ! -f "$LF_HOME/retry" ]; then
      if [ '{0}' = true ]; then touch "$LF_HOME/merged"; fi
      exit 1
    fi
    if [ '{0}' = false ]; then touch "$LF_HOME/merged"; fi
    export GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=remote.origin.url GIT_CONFIG_VALUE_0=https://github.com/fixture/repo.git
    ;;
esac
exec '{1}' "$@"
"#,
                merged_before_failure,
                loopflow_test_support::lf_binary()
            ),
        );
        let run = |args: &[&str]| {
            task.ran(
                command(task.repo.path(), home, args)
                    .env("LF_BIN", &shim)
                    .output()
                    .unwrap(),
            )
        };
        let failed = run(&["-b", "run", "INF-123", "ship-proof"]);
        assert!(failed.text.contains("failed 3 times"), "{}", failed.text);
        let failed = task.check_run("failed", "failed at land");
        assert_eq!(failed["steps"].as_array().unwrap().len(), 4);
        assert_eq!(home.join("merged").exists(), merged_before_failure);
        task.repo
            .create_file(".lf/graphs/ship-proof.yaml", "- cmd: flow show wrong\n");
        fs::write(home.join("retry"), "").unwrap();
        let id = failed["status"]["id"].as_str().unwrap();
        let ran = run(&[
            "-b",
            "run",
            if merged_before_failure { id } else { "INF-123" },
        ]);
        assert!(ran.success(), "{}", ran.text);
        assert_eq!(
            fs::read_to_string(home.join("events")).unwrap(),
            "gate\nland\nland\nland\nland\nobserved\nverify\n"
        );
        let out = task.run(&["run", "show", id, "--json"]);
        let ended: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(ended["status"]["state"], "ended", "{ended}");
        let steps = ended["steps"].as_array().unwrap();
        assert_eq!(&steps[..4], failed["steps"].as_array().unwrap());
        assert_eq!(steps[4]["name"], "land");
        assert_eq!(steps[4]["state"], "succeeded");
        assert_eq!(steps[5]["name"], "flow show verified");
        assert_eq!(task.state(), "done");
    }
}
