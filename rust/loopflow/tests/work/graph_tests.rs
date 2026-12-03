use crate::test_linear_input::SeedLinear;
use crate::test_support as support;

use std::fs;
use std::path::Path;
use std::process::Command;

use loopflow_execution::graph::compile_graph;
use loopflow_execution::graph::load_graph;
use loopflow_execution::graph::{ConcreteStep, Step};
use loopflow_test_support::{lf_binary, MachineServer};
use support::codex_app_server_script;
use tempfile::TempDir;

fn start_codex_fixture_server(home: &Path) -> MachineServer {
    // These Graphs exercise the Codex stand-in even when other harnesses are installed.
    fs::write(home.join("config.yaml"), "default_agent: codex\n").unwrap();
    MachineServer::start(lf_binary(), home)
}

fn session_id_for_capture(home: &Path, artifact: &str) -> String {
    rusqlite::Connection::open_with_flags(
        home.join("loopflow.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap()
    .query_row(
        "SELECT session_id FROM session_events WHERE kind='captured' AND receipt_key=?1",
        [artifact],
        |row| row.get(0),
    )
    .unwrap()
}

fn write_skill(repo: &Path, name: &str, content: &str) {
    let skills_dir = repo.join(".lf/skills");
    fs::create_dir_all(&skills_dir).unwrap();
    fs::write(skills_dir.join(format!("{name}.md")), content).unwrap();
}

fn write_graph(repo: &Path, name: &str, content: &str) {
    let graphs_dir = repo.join(".lf/graphs");
    fs::create_dir_all(&graphs_dir).unwrap();
    fs::write(graphs_dir.join(format!("{name}.yaml")), content).unwrap();
}

fn lf_json(repo: &Path, home: &Path, args: &[&str]) -> serde_json::Value {
    let output = run_lf(repo, home, args, None);
    assert!(
        output.status.success(),
        "lf {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

/// Every Graph on this Machine as `lf graph show --json` reads it back.
fn graph_details(repo: &Path, home: &Path) -> Vec<serde_json::Value> {
    lf_json(repo, home, &["graph", "list", "--runs", "--all", "--json"])["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| {
            let id = entry["id"].as_str().unwrap();
            lf_json(repo, home, &["graph", "show", id, "--json"])
        })
        .collect()
}

/// One field of each recorded step, in launch order.
fn step_fields(graph: &serde_json::Value, field: &str) -> Vec<serde_json::Value> {
    graph["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|step| step[field].clone())
        .collect()
}

fn kill_recorded_graph(home: &Path, id: &str) {
    let pid: u32 = rusqlite::Connection::open(home.join("loopflow.db"))
        .unwrap()
        .query_row(
            "SELECT pid FROM graph_processes WHERE lf_process_id=?1",
            [id],
            |row| row.get(0),
        )
        .unwrap();
    // SAFETY: this is the recorded live Graph created by this fixture.
    assert_eq!(unsafe { libc::kill(pid as i32, libc::SIGKILL) }, 0);
}

/// Wait for a condition another process brings about; a bound, never a retry.
fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !ready() {
        assert!(std::time::Instant::now() < deadline, "{what}");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

#[test]
fn graph_steps_use_explicit_binary_and_retain_effects_after_experimental_schema_changes() {
    for upgrade in [false, true] {
        let repo = loopflow_test_support::TestRepo::new();
        let home = TempDir::new().unwrap();
        let bin = home.path().join("bin");
        fs::create_dir(&bin).unwrap();
        write_graph(
            repo.path(),
            "path-proof",
            "- cmd: sync --plan\n- cmd: sync --plan\n",
        );
        // An explicitly selected executable delegates the effect to lf, then
        // changes the experimental schema so subsequent opens must refuse it.
        let migration = if upgrade {
            r#"python3 - <<'PYTHON'
import os
import sqlite3
with sqlite3.connect(os.path.join(os.environ["LF_HOME"], "loopflow.db")) as connection:
    connection.executescript("""
BEGIN IMMEDIATE;
CREATE TABLE future_graph_feature (id INTEGER PRIMARY KEY);
COMMIT;
""")
PYTHON
"#
        } else {
            ""
        };
        write_executable(
            &bin.join("lf"),
            &format!(
                "#!/bin/sh\nset -eu\necho selected >> '{}'\n'{}' \"$@\"\n{migration}",
                home.path().join("selected").display(),
                loopflow_test_support::lf_binary()
            ),
        );
        let output = lf_command(
            repo.path(),
            home.path(),
            &["graph", "path-proof", "--batch"],
            None,
        )
        .env("LF_BIN", bin.join("lf"))
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .output()
        .unwrap();
        assert_eq!(
            output.status.success(),
            !upgrade,
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        // Raw reads: the changed schema refuses every lf, old or new.
        let conn = rusqlite::Connection::open(home.path().join("loopflow.db")).unwrap();
        let graphs = support::recorded_graphs(home.path());
        assert_eq!(graphs.len(), 1);
        let (outcome, steps) = &graphs[0];
        assert_eq!(steps.len(), if upgrade { 1 } else { 2 });
        let succeeded: i64 = conn
            .query_row(
                "SELECT count(*) FROM graph_process_steps WHERE ended_at IS NOT NULL AND exit_code=0",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            succeeded as usize,
            steps.len(),
            "each step the wrapper delegated succeeded"
        );
        assert_eq!(
            fs::read_to_string(home.path().join("selected"))
                .unwrap()
                .lines()
                .count(),
            steps.len()
        );
        if !upgrade {
            assert_eq!(outcome.as_deref(), Some("succeeded"));
            continue;
        }
        // The completed effect stays recorded; its successor never launched.
        assert_ne!(outcome.as_deref(), Some("succeeded"));
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("cannot read the result of"),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let graph_process: String = conn
            .query_row("SELECT lf_process_id FROM graph_processes", [], |row| {
                row.get(0)
            })
            .unwrap();
        let inspection = run_lf(
            repo.path(),
            home.path(),
            &["graph", "show", &graph_process, "--json"],
            None,
        );
        assert!(
            !inspection.status.success(),
            "an older executable must still refuse the new store"
        );
    }
}

#[test]
fn mechanical_failure_retains_earlier_step_success() {
    let repo = loopflow_test_support::TestRepo::new();
    let home = TempDir::new().unwrap();
    write_graph(
        repo.path(),
        "mechanical-failure",
        "- cmd: sync --plan\n- cmd: graph show no-such-graph\n",
    );
    let output = run_lf(
        repo.path(),
        home.path(),
        &["graph", "mechanical-failure", "--batch"],
        None,
    );
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("graph not found: no-such-graph"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let graphs = graph_details(repo.path(), home.path());
    assert_eq!(graphs.len(), 1);
    assert_eq!(graphs[0]["entry"]["state"], "stopped");
    assert_eq!(
        step_fields(&graphs[0], "label"),
        ["sync --plan", "graph show no-such-graph"]
    );
    assert_eq!(step_fields(&graphs[0], "outcome"), ["succeeded", "failed"]);
    let count: i64 = rusqlite::Connection::open(home.path().join("loopflow.db"))
        .unwrap()
        .query_row("SELECT count(*) FROM agent_sessions", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 0);
}

#[test]
fn a_step_that_finishes_before_the_graph_looks_keeps_its_result() {
    let repo = loopflow_test_support::TestRepo::new();
    let home = TempDir::new().unwrap();
    // A rejected argument exits before admission, so its Process row first
    // appears at exit: only the Graph's post-exit read can find it.
    write_graph(
        repo.path(),
        "fast-steps",
        "- cmd: sync --plan\n- cmd: sync --no-such-flag\n- cmd: sync --plan\n",
    );
    let output = run_lf(
        repo.path(),
        home.path(),
        &["graph", "fast-steps", "--batch"],
        None,
    );
    assert!(!output.status.success());
    let graphs = graph_details(repo.path(), home.path());
    assert_eq!(graphs.len(), 1);
    assert_eq!(graphs[0]["entry"]["state"], "stopped");
    assert_eq!(
        step_fields(&graphs[0], "label"),
        ["sync --plan", "sync --no-such-flag"]
    );
    assert_eq!(step_fields(&graphs[0], "outcome"), ["succeeded", "failed"]);
}

#[test]
fn a_step_that_dies_before_writing_its_end_ends_as_its_graph_saw_it() {
    let repo = loopflow_test_support::TestRepo::new();
    let home = TempDir::new().unwrap();
    write_graph(
        repo.path(),
        "dying-step",
        "- cmd: sync --plan\n- cmd: die-unrecorded\n",
    );
    // The step's lf is killed before it can record anything of itself.
    let bin = home.path().join("lf-or-die");
    write_executable(
        &bin,
        &format!(
            "#!/bin/sh\ncase \"$*\" in *die-unrecorded*) kill -9 $$;; esac\nexec '{}' \"$@\"\n",
            loopflow_test_support::lf_binary()
        ),
    );
    let output = lf_command(
        repo.path(),
        home.path(),
        &["graph", "dying-step", "--batch"],
        None,
    )
    .env("LF_BIN", &bin)
    .output()
    .unwrap();
    assert!(!output.status.success());
    let graphs = graph_details(repo.path(), home.path());
    assert_eq!(graphs.len(), 1);
    assert_eq!(
        step_fields(&graphs[0], "label"),
        ["sync --plan", "die-unrecorded"]
    );
    // Killed by a signal, its Graph saw no exit code: it ended, outcome unknown.
    assert_eq!(step_fields(&graphs[0], "outcome"), ["succeeded", "unknown"]);
    assert!(step_fields(&graphs[0], "completed_at")
        .iter()
        .all(serde_json::Value::is_i64));
    assert_eq!(
        step_fields(&graphs[0], "exit_code")[1],
        serde_json::Value::Null
    );
}

fn expand_named_graph(repo: &Path, name: &str) -> Vec<ConcreteStep> {
    let graph = load_graph(name, repo).unwrap();
    compile_graph(&graph, repo).unwrap()
}

fn assert_skill_name(item: &ConcreteStep, expected: &str) {
    match item {
        ConcreteStep::Skill(skill) => assert_eq!(skill.skill.name, expected),
        other => panic!("expected skill {expected}, got {other:?}"),
    }
}

fn run_git(repo: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(repo)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?} failed");
}

fn write_executable(path: &Path, content: &str) {
    fs::write(path, content).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = fs::metadata(path).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(path, permissions).unwrap();
    }
}

fn run_lf(repo: &Path, home: &Path, args: &[&str], path: Option<&str>) -> std::process::Output {
    lf_command(repo, home, args, path).output().unwrap()
}

fn lf_command(repo: &Path, home: &Path, args: &[&str], path: Option<&str>) -> Command {
    let mut command = Command::new(loopflow_test_support::lf_binary());
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("LF_") {
            command.env_remove(key);
        }
    }
    command
        .args(args)
        .current_dir(repo)
        .env("HOME", home)
        .env("CODEX_HOME", home.join(".codex"))
        .env("LF_HOME", home)
        .env("LF_BIN", loopflow_test_support::lf_binary())
        .env("NO_COLOR", "1");
    let binary_dir = Path::new(loopflow_test_support::lf_binary())
        .parent()
        .unwrap();
    command.env(
        "PATH",
        format!(
            "{}:{}",
            binary_dir.display(),
            loopflow_test_support::path_without_installed_harnesses(
                &path
                    .map(str::to_owned)
                    .unwrap_or_else(|| std::env::var("PATH").unwrap())
            )
        ),
    );
    command
}

/// Record the planning a Task launch requires: its issue observed at a revision.
fn observe_planning(task: &support::RegisteredTask, checkout: &Path) {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let scope = checkout.display().to_string();
    let mut record: crate::test_linear_input::IssueFixture =
        loopflow_test_support::retained_task_input(&task.database, &scope, "INF-123");
    record.item.revision = Some("2026-10-04T12:00:00Z".into());
    runtime
        .block_on(task.store.seed_issue(&scope, "linear", record, None))
        .unwrap();
}

fn publish_stack_fixture_pr(
    runtime: &tokio::runtime::Runtime,
    store: &loopflow_execution::store::Store,
    task: &loopflow_execution::work::task::TaskId,
) -> loopflow_execution::work::task::TaskPr {
    let mut pr = runtime
        .block_on(store.active_task_pr(task))
        .unwrap()
        .unwrap_or_else(|| {
            let task = runtime.block_on(store.get_task(task)).unwrap().unwrap();
            let pr = loopflow_execution::work::task::TaskPr {
                id: loopflow_execution::work::task::TaskPrId::new(),
                task_id: task.id,
                sequence: 1,
                slug: task.workspace_slug,
                branch: task.branch,
                base_commit: task.base_commit,
                parent_pr_id: task.parent_pr_id,
                publication: None,
                merge_commit: None,
                abandoned_at: None,
                ci_observation: None,
                github_observation: None,
                linear_attachment_id: None,
                linear_comment_id: None,
                linear_link_error: None,
                created_at: task.created_at,
                updated_at: task.updated_at,
            };
            runtime.block_on(store.insert_task_pr(&pr)).unwrap();
            pr
        });
    pr.publication = Some(loopflow_execution::work::task::PrPublication {
        requested_at: pr.created_at,
        presentation: None,
        github: Some(loopflow_execution::work::task::GithubPr {
            number: 41,
            url: "https://github.com/fixture/repo/pull/41".into(),
            head_sha: Some(pr.base_commit.clone()),
        }),
        merge: None,
    });
    runtime.block_on(store.update_task_pr(&pr)).unwrap();
    runtime
        .block_on(store.append_task_event(
            task,
            &loopflow_execution::work::task::TaskEventKind::PrStarted {
                pr_id: pr.id.clone(),
                sequence: pr.sequence,
                branch: pr.branch.clone(),
                base_commit: pr.base_commit.clone(),
            },
        ))
        .unwrap();
    pr
}

#[test]
fn task_checkout_selects_parent_without_rewriting_work_or_publication() {
    let repo = loopflow_test_support::TestRepo::new();
    let home = TempDir::new().unwrap();
    let child =
        support::register_task_with_pr(home.path(), repo.path(), "child-task", &repo.head_sha());
    let parent_path = repo.create_named_worktree("parent-task");
    let parent = support::register_sibling_task(&child, "INF-124", "parent-task", &parent_path);
    // A published parent has a remote branch; its absence triggers GitHub reconciliation.
    repo.push_new_branch("parent-task");
    repo.create_branch("child-task");
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let task_before = runtime
        .block_on(child.store.get_task(&child.task.id))
        .unwrap()
        .unwrap();
    let before = publish_stack_fixture_pr(&runtime, &child.store, &child.task.id);
    let parent_pr = publish_stack_fixture_pr(&runtime, &child.store, &parent.id);
    repo.create_file("committed.txt", "child-authored commit");
    repo.stage_all();
    repo.commit("Child work before selecting its parent");
    repo.create_file("staged.txt", "staged bytes");
    repo.stage_all();
    repo.create_file("committed.txt", "unstaged bytes");
    repo.create_file("untracked.txt", "untracked bytes");
    let head = repo.head_sha();
    let index = Command::new("git")
        .args(["diff", "--cached", "--binary"])
        .current_dir(repo.path())
        .output()
        .unwrap()
        .stdout;
    let events = runtime
        .block_on(child.store.task_events_after(&child.task.id, 0))
        .unwrap();
    // Stacking retargets the child's open PR; a stand-in `gh` records the edit.
    let bin = TempDir::new().unwrap();
    let gh_calls = bin.path().join("gh-calls");
    write_executable(
        &bin.path().join("gh"),
        &format!("#!/bin/sh\necho \"$*\" >> '{}'\n", gh_calls.display()),
    );
    let path = format!(
        "{}:{}",
        bin.path().display(),
        std::env::var("PATH").unwrap()
    );
    for _ in 0..2 {
        let output = lf_command(
            repo.path(),
            home.path(),
            &[
                "task",
                "checkout",
                "INF-123",
                "--stack-on",
                "INF-124",
                "--json",
            ],
            Some(&path),
        )
        .output()
        .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let returned: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert!(returned.is_object());
        let after = runtime
            .block_on(child.store.active_task_pr(&child.task.id))
            .unwrap()
            .unwrap();
        let mut expected = before.clone();
        expected.parent_pr_id = Some(parent_pr.id.clone());
        expected.updated_at = after.updated_at;
        assert_eq!(after, expected);
        let task_after = runtime
            .block_on(child.store.get_task(&child.task.id))
            .unwrap()
            .unwrap();
        let mut expected_task = task_before.clone();
        expected_task.parent_pr_id = Some(parent_pr.id.clone());
        expected_task.updated_at = task_after.updated_at;
        assert_eq!(task_after, expected_task);
        assert_eq!(
            runtime
                .block_on(child.store.task_events_after(&child.task.id, 0))
                .unwrap(),
            events
        );
    }
    assert_eq!(
        fs::read_to_string(&gh_calls).unwrap(),
        "pr edit 41 --base parent-task\n".repeat(2)
    );
    let selected = runtime
        .block_on(child.store.active_task_pr(&child.task.id))
        .unwrap();
    let failed = lf_command(
        repo.path(),
        home.path(),
        &[
            "task",
            "prepare",
            "INF-123",
            "--stack-on",
            "INF-404",
            "--json",
        ],
        None,
    )
    .output()
    .unwrap();
    assert!(!failed.status.success());
    assert_eq!(
        runtime
            .block_on(child.store.active_task_pr(&child.task.id))
            .unwrap(),
        selected
    );
    // A successful publication observed from an older snapshot must survive,
    // while the dedicated parent writer retains the newer dependency.
    let mut publication = before.clone();
    publication
        .publication
        .as_mut()
        .unwrap()
        .github
        .as_mut()
        .unwrap()
        .head_sha = Some("published-after-selection".into());
    publication.linear_attachment_id = Some("linked-after-selection".into());
    runtime
        .block_on(child.store.update_task_pr(&publication))
        .unwrap();
    let recorded = runtime
        .block_on(child.store.get_task_pr(&before.id))
        .unwrap()
        .unwrap();
    assert_eq!(
        recorded.parent_pr_id,
        selected.as_ref().unwrap().parent_pr_id
    );
    assert_eq!(recorded.publication, publication.publication);
    assert_eq!(
        recorded.linear_attachment_id,
        publication.linear_attachment_id
    );
    assert_eq!(repo.head_sha(), head);
    assert_eq!(
        fs::read_to_string(repo.path().join("committed.txt")).unwrap(),
        "unstaged bytes"
    );
    assert_eq!(
        fs::read_to_string(repo.path().join("staged.txt")).unwrap(),
        "staged bytes"
    );
    assert_eq!(
        fs::read_to_string(repo.path().join("untracked.txt")).unwrap(),
        "untracked bytes"
    );
    assert_eq!(
        Command::new("git")
            .args(["diff", "--cached", "--binary"])
            .current_dir(repo.path())
            .output()
            .unwrap()
            .stdout,
        index
    );
    assert_eq!(
        runtime
            .block_on(child.store.get_task_pr(&parent_pr.id))
            .unwrap()
            .unwrap(),
        parent_pr
    );
}

#[test]
fn checkout_task_identity_ignores_main_and_parent_upstreams() {
    for upstream in ["main", "parent-task"] {
        let repo = loopflow_test_support::TestRepo::new();
        support::bind_task_planning(&repo);
        let home = TempDir::new().unwrap();
        let checkout = repo.path().canonicalize().unwrap();
        let child =
            support::register_task_with_pr(home.path(), &checkout, "child-task", &repo.head_sha());
        let _server = start_codex_fixture_server(home.path());
        observe_planning(&child, &checkout);
        let parent_path = repo.create_named_worktree("parent-task");
        let parent = support::register_sibling_task(&child, "INF-124", "parent-task", &parent_path);
        // Both tracking configurations are real Git refs, with no network.
        run_git(repo.path(), &["push", "origin", "parent-task"]);
        repo.create_branch("child-task");
        run_git(
            repo.path(),
            &["branch", "--set-upstream-to", &format!("origin/{upstream}")],
        );
        let runtime = tokio::runtime::Runtime::new().unwrap();
        if upstream == "parent-task" {
            let parent_pr = publish_stack_fixture_pr(&runtime, &child.store, &parent.id);
            runtime
                .block_on(child.store.stack_task_placement(
                    &child.task,
                    &parent_pr.id,
                    &child.task.base_commit,
                ))
                .unwrap();
        }
        write_skill(repo.path(), "identity-proof", "Prove checkout identity.");
        write_graph(repo.path(), "identity-proof", "- cmd: sync --plan\n");
        let parent_before = runtime
            .block_on(child.store.get_task(&parent.id))
            .unwrap()
            .unwrap();
        // A Graph process from the checkout is this Task's work, never its upstream's.
        let ran = run_lf(
            repo.path(),
            home.path(),
            &["--batch", "graph", "identity-proof"],
            None,
        );
        assert!(
            ran.status.success(),
            "{upstream}: {}",
            String::from_utf8_lossy(&ran.stderr)
        );
        let graphs = |issue: &str| {
            let status = lf_json(
                repo.path(),
                home.path(),
                &["desktop", "task", issue, "--json"],
            );
            status["execution"]["work"]["graph_processes"]
                .as_array()
                .unwrap()
                .len()
        };
        assert_eq!((graphs("INF-123"), graphs("INF-124")), (1, 0), "{upstream}");

        // A subdirectory still resolves the registered checkout.
        let subdir = repo.path().join("nested");
        fs::create_dir(&subdir).unwrap();
        let status = run_lf(&subdir, home.path(), &["task", "status", "--json"], None);
        assert!(
            status.status.success(),
            "{upstream}: {}",
            String::from_utf8_lossy(&status.stderr)
        );
        let status: serde_json::Value = serde_json::from_slice(&status.stdout).unwrap();
        assert_eq!(status["task"]["id"], child.task.id.as_str(), "{status}");

        let bin = TempDir::new().unwrap();
        let launched = home.path().join("launched");
        support::install_native_codex(bin.path());
        let path = format!(
            "{}:{}",
            bin.path().display(),
            std::env::var("PATH").unwrap()
        );
        let launch = run_lf(
            repo.path(),
            home.path(),
            &["-i", "skill", "identity-proof"],
            Some(&path),
        );
        assert!(
            launch.status.success(),
            "{upstream}: {}",
            String::from_utf8_lossy(&launch.stderr)
        );
        let run_id = fs::read_to_string(launched).unwrap();
        let sessions = run_lf(
            repo.path(),
            home.path(),
            &["desktop", "sessions", "--all", "--json"],
            None,
        );
        assert!(
            sessions.status.success(),
            "{}",
            String::from_utf8_lossy(&sessions.stderr)
        );
        let sessions: serde_json::Value = serde_json::from_slice(&sessions.stdout).unwrap();
        let session = sessions
            .as_array()
            .unwrap()
            .iter()
            .find(|session| session["id"] == session_id_for_capture(home.path(), run_id.trim()))
            .unwrap();
        assert_eq!(
            session["work"],
            serde_json::json!({"kind": "task", "id": child.task.id})
        );
        // The parent's own pending claim delivery may record a failed sync; its
        // Work is otherwise untouched by the child's Graph.
        let mut parent_after = runtime
            .block_on(child.store.get_task(&parent.id))
            .unwrap()
            .unwrap();
        parent_after.tracker_writeback = parent_before.tracker_writeback.clone();
        assert_eq!(parent_after, parent_before);
    }
}

#[test]
fn graph_parsing_parity() {
    let temp = TempDir::new().unwrap();
    let repo = temp.path();
    write_graph(
        repo,
        "sample",
        r#"
- implement
- step:
    name: review
"#,
    );

    let graph = load_graph("sample", repo).unwrap();
    assert_eq!(graph.name, "sample");
    assert_eq!(graph.items.len(), 2);
    assert!(
        matches!(&graph.items[0].target, loopflow_execution::definition::Target::Skill(skill) if skill.name == "implement")
    );
    let loopflow_execution::definition::Target::Skill(skill) = &graph.items[1].target else {
        panic!("expected review skill");
    };
    assert_eq!(skill.name, "review");
    assert_eq!(skill.occurrence.as_ref().unwrap().graph, "sample");
    assert_eq!(graph.items[1].id, None);
    assert!(!graph.items[1].interactive);
}

fn standalone_review(output: &std::process::Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    stderr.into_owned()
}

fn continuation_id(text: &str) -> &str {
    text.lines()
        .find_map(|line| line.strip_prefix("Continue with `lf graph continue "))
        .and_then(|rest| rest.strip_suffix("`."))
        .unwrap_or_else(|| panic!("No continuation in {text}"))
}

#[test]
fn standalone_graph_continues_its_capture_once_from_another_directory() {
    let repo = loopflow_test_support::TestRepo::new();
    let home = TempDir::new().unwrap();
    let elsewhere = TempDir::new().unwrap();
    let capture = "- cmd: graph show research\n- breakpoint: first\n- cmd: graph show repo-proof\n- breakpoint: second\n- cmd: graph show code\n- breakpoint: last\n";
    write_graph(repo.path(), "conversation", capture);
    write_graph(repo.path(), "repo-proof", "- cmd: help graph\n");

    let start = run_lf(repo.path(), home.path(), &["graph", "conversation"], None);
    let first = standalone_review(&start);
    assert!(first.contains("Breakpoint first"), "{first}");
    assert!(
        first.contains("Continuing runs graph show repo-proof."),
        "{first}"
    );
    assert!(!first.contains("op: graph show repo-proof"), "{first}");
    let first_id = continuation_id(&first);
    let show = |id: &str| {
        let output = run_lf(elsewhere.path(), home.path(), &["graph", "show", id], None);
        assert!(output.status.success(), "{output:?}");
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    assert!(show(first_id).contains("Breakpoint"));
    assert_eq!(continuation_id(&show(first_id)), first_id);
    let detail = lf_json(
        repo.path(),
        home.path(),
        &["graph", "show", first_id, "--json"],
    );
    assert_eq!(detail["entry"]["state"], "breakpoint");
    assert_eq!(detail["entry"]["continued_by"], serde_json::Value::Null);
    assert_eq!(detail["current"], 1);
    assert_eq!(detail["completed"], serde_json::json!([0]));
    let waiting = || {
        let filtered = lf_json(
            repo.path(),
            home.path(),
            &["graph", "list", "--runs", "--state", "breakpoint", "--json"],
        );
        let all = lf_json(
            repo.path(),
            home.path(),
            &["graph", "list", "--runs", "--json"],
        );
        let displayed: Vec<_> = all["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|entry| entry["state"] == "breakpoint")
            .cloned()
            .collect();
        assert_eq!(filtered["entries"], serde_json::json!(displayed));
        filtered
    };
    assert_eq!(waiting()["entries"][0]["id"], first_id);

    // A bad request leaves the review available, and edits to the authored
    // Graph cannot move a run's saved cursor.
    let bad_move = run_lf(
        elsewhere.path(),
        home.path(),
        &["graph", "continue", first_id, "--decision", "iterate"],
        None,
    );
    assert!(!bad_move.status.success());
    assert!(String::from_utf8_lossy(&bad_move.stderr).contains("no loop decision"));
    write_graph(repo.path(), "conversation", "- cmd: graph show missing\n");

    let args = ["graph", "continue", first_id];
    let winner = std::thread::scope(|scope| {
        let a = scope.spawn(|| run_lf(elsewhere.path(), home.path(), &args, None));
        let b = run_lf(elsewhere.path(), home.path(), &args, None);
        let a = a.join().unwrap();
        assert_ne!(a.status.success(), b.status.success(), "{a:?}\n{b:?}");
        let (winner, loser) = if a.status.success() { (a, b) } else { (b, a) };
        assert!(String::from_utf8_lossy(&loser.stderr).contains("already been continued"));
        winner
    });
    let second = standalone_review(&winner);
    assert!(second.contains("op: graph show repo-proof"), "{second}");
    assert!(second.contains("Breakpoint second"), "{second}");
    assert!(!second.contains("op: graph show research"), "{second}");
    assert!(!second.contains("op: graph show code"), "{second}");
    let second_id = continuation_id(&second);
    assert_ne!(first_id, second_id);
    let retry = run_lf(elsewhere.path(), home.path(), &args, None);
    assert!(!retry.status.success());
    assert!(String::from_utf8_lossy(&retry.stderr)
        .contains(&format!("has already been continued by {second_id}")));
    let shown = show(first_id);
    assert!(
        shown.contains(&format!(
            "{first_id}  Completed  conversation · continued by {second_id}"
        )),
        "{shown}"
    );
    assert!(!shown.contains("Continue with"), "{shown}");
    let detail = lf_json(
        repo.path(),
        home.path(),
        &["graph", "show", first_id, "--json"],
    );
    assert_eq!(detail["entry"]["state"], "completed");
    assert_eq!(detail["entry"]["continued_by"], second_id);
    assert_eq!(detail["current"], 1);
    assert_eq!(detail["completed"], serde_json::json!([0]));
    assert_eq!(waiting()["entries"].as_array().unwrap().len(), 1);
    assert_eq!(waiting()["entries"][0]["id"], second_id);

    let end = run_lf(
        elsewhere.path(),
        home.path(),
        &["-b", "graph", "continue", second_id],
        None,
    );
    let end = standalone_review(&end);
    assert!(end.contains("op: graph show code"), "{end}");
    assert!(!end.contains("Continue with"), "{end}");
    assert!(waiting()["entries"].as_array().unwrap().is_empty());
}

#[test]
fn standalone_graph_continues_with_the_requested_loop_direction() {
    let repo = loopflow_test_support::TestRepo::new();
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let (_bin, path) = scripted_provider(home.path(), &[ADVANCE, ADVANCE]);
    let run = |args: &[&str]| run_lf(repo.path(), home.path(), args, Some(&path));
    let first = standalone_review(&run(&[
        "-a",
        "codex",
        "graph",
        "research",
        "Find alternatives",
    ]));
    assert!(first.contains("Continuing finishes the Graph."), "{first}");
    let second = standalone_review(&run(&[
        "-a",
        "codex",
        "graph",
        "continue",
        continuation_id(&first),
        "--decision",
        "iterate",
        "--reason",
        "Compare keyboard use",
    ]));
    assert!(second.contains("Breakpoint after-research"), "{second}");
    let contexts = received_contexts(home.path());
    assert_eq!(contexts.len(), 2);
    assert!(contexts[1].contains("Decision pass 2"), "{}", contexts[1]);
    assert!(contexts[1].contains("Find alternatives"), "{}", contexts[1]);
    assert!(
        contexts[1].contains("Compare keyboard use"),
        "{}",
        contexts[1]
    );
    let completed = standalone_review(&run(&["graph", "continue", continuation_id(&second)]));
    assert!(!completed.contains("Continue with"), "{completed}");
    assert_eq!(received_contexts(home.path()).len(), 2);
}

#[test]
fn authored_graph_records_each_skill_as_one_session() {
    let repo = TempDir::new().unwrap();
    run_git(repo.path(), &["init", "-b", "main"]);
    run_git(repo.path(), &["config", "user.email", "test@example.com"]);
    run_git(repo.path(), &["config", "user.name", "Test"]);
    for skill in ["implement", "compress"] {
        write_skill(repo.path(), skill, &format!("Run the {skill} step."));
    }
    write_graph(repo.path(), "two-skills", "- implement\n- compress\n");
    run_git(repo.path(), &["add", "."]);
    run_git(repo.path(), &["commit", "-m", "fixture"]);

    let home = TempDir::new().unwrap();
    let bin = TempDir::new().unwrap();
    write_executable(
        &bin.path().join("codex"),
        &codex_app_server_script("done", ""),
    );
    let path = std::env::var("PATH")
        .map(|path| format!("{}:{path}", bin.path().display()))
        .unwrap_or_else(|_| bin.path().display().to_string());

    let output = run_lf(
        repo.path(),
        home.path(),
        &["two-skills", "--batch"],
        Some(&path),
    );
    assert!(
        output.status.success(),
        "two-skills failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let output = run_lf(
        repo.path(),
        home.path(),
        &["history", "usage", "--days", "7", "--json"],
        None,
    );
    assert!(
        output.status.success(),
        "lf runs failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let runs: Vec<serde_json::Value> = serde_json::from_slice(&output.stdout).unwrap();
    let mut skills = runs
        .iter()
        .filter_map(|run| run["skill"].as_str())
        .collect::<Vec<_>>();
    skills.sort_unstable();
    assert_eq!(skills, ["compress", "implement"]);
    assert!(runs
        .iter()
        .all(|run| run["recorded_outcome"] == "completed"));
    let sessions: Vec<_> = runs
        .iter()
        .map(|run| {
            lf_json(
                repo.path(),
                home.path(),
                &[
                    "session",
                    "card",
                    run["session_id"].as_str().unwrap(),
                    "--json",
                ],
            )["session"]
                .clone()
        })
        .collect();
    let count: i64 = rusqlite::Connection::open(home.path().join("loopflow.db"))
        .unwrap()
        .query_row(
            "SELECT count(*) FROM agent_sessions WHERE interactive=0",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 2);
    let mut titles = sessions
        .iter()
        .map(|session| session["title"].as_str().unwrap())
        .collect::<Vec<_>>();
    titles.sort_unstable();
    assert_eq!(titles, ["compress", "implement"]);
}

#[test]
fn graph_output_shows_steps_and_agent_messages_with_opt_in_diagnostics() {
    let repo = loopflow_test_support::TestRepo::new();
    // Even a skill named default obeys the Graph's headless execution mode.
    for name in ["default", "work"] {
        write_skill(repo.path(), name, "private-instructions-marker");
    }
    write_graph(
        repo.path(),
        "readable",
        "- default\n- cmd: graph list\n- work\n",
    );
    let bin = TempDir::new().unwrap();
    write_executable(
        &bin.path().join("codex"),
        &codex_app_server_script("agent-readable-text", ""),
    );
    let path = format!(
        "{}:{}",
        bin.path().display(),
        std::env::var("PATH").unwrap()
    );
    for (verbose, log_filter) in [
        (false, None),
        (true, None),
        (true, Some("loopflow=trace,lf=trace")),
    ] {
        let home = TempDir::new().unwrap();
        let mut args = vec![
            "--batch",
            "-a",
            "codex",
            "graph",
            "readable",
            "private-message-marker",
        ];
        if verbose {
            args.insert(0, "--verbose");
        }
        let mut command = lf_command(repo.path(), home.path(), &args, Some(&path));
        command.env_remove("RUST_LOG");
        if let Some(filter) = log_filter {
            command.env("RUST_LOG", filter);
        }
        let output = command.output().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{stderr}");
        assert!(String::from_utf8_lossy(&output.stdout).contains("agent-readable-text"));
        assert!(stderr.contains("  default"), "{stderr}");
        assert!(stderr.contains("  cmd: graph list"), "{stderr}");
        assert!(stderr.contains("  work"), "{stderr}");
        assert_eq!(stderr.contains("INFO"), verbose, "{stderr}");
        assert_eq!(stderr.contains("total"), verbose, "{stderr}");
        assert!(!stderr.contains("private-message-marker"), "{stderr}");
        assert!(!stderr.contains("private-instructions-marker"), "{stderr}");
    }
}

#[test]
fn killed_graph_process_leaves_its_agent_step_as_history_without_another_turn() {
    let repo = loopflow_test_support::TestRepo::new();
    let home = TempDir::new().unwrap();
    let bin = TempDir::new().unwrap();
    write_skill(repo.path(), "work", "Finish the selected work.");
    write_skill(repo.path(), "after", "Never reached.");
    write_graph(repo.path(), "survive-agent", "- work\n- after\n");
    let provider = codex_app_server_script("done", "if [ \"$1\" = --version ]; then exit 0; fi").replace(
        "read -r turn_start",
        "read -r turn_start\nprintf 'turn\\n' >> \"$LF_HOME/turns\"",
    ).replace(
        "printf '%s\\n'",
        "touch \"$LF_HOME/entered\"\ni=0\nwhile [ ! -e \"$LF_HOME/release\" ]; do\n  i=$((i+1)); [ \"$i\" -lt 300 ] || exit 1\n  sleep 0.1\ndone\nprintf '%s\\n'",
    );
    write_executable(&bin.path().join("codex"), &provider);
    let path = format!(
        "{}:{}",
        bin.path().display(),
        std::env::var("PATH").unwrap()
    );
    let mut graph_process = lf_command(
        repo.path(),
        home.path(),
        &["--batch", "graph", "survive-agent"],
        Some(&path),
    )
    .stdout(std::process::Stdio::null())
    .stderr(std::process::Stdio::null())
    .spawn()
    .unwrap();
    wait_for("agent never started", || {
        assert!(
            graph_process.try_wait().unwrap().is_none(),
            "Graph process exited before provider input"
        );
        home.path().join("entered").exists()
    });
    let read = || {
        let mut graphs = graph_details(repo.path(), home.path());
        assert_eq!(graphs.len(), 1);
        graphs.remove(0)
    };
    let id = read()["entry"]["id"].as_str().unwrap().to_owned();
    kill_recorded_graph(home.path(), &id);
    graph_process.kill().unwrap();
    graph_process.wait().unwrap();
    // Nothing restarts the Graph, before or after its orphaned turn ends.
    for command in ["resume", "start"] {
        let refused = run_lf(
            repo.path(),
            home.path(),
            &["graph", command, &id],
            Some(&path),
        );
        assert!(
            !refused.status.success(),
            "graph {command} restarted a Graph"
        );
    }
    fs::write(home.path().join("release"), "").unwrap();
    wait_for("the orphaned step never recorded its exit", || {
        !read()["steps"][0]["completed_at"].is_null()
    });
    let graph = read();
    assert_eq!(
        step_fields(&graph, "label"),
        ["work"],
        "the dead Graph process's successor never launched"
    );
    assert_ne!(graph["entry"]["state"], "completed");
    assert_eq!(
        fs::read_to_string(home.path().join("turns")).unwrap(),
        "turn\n"
    );
}

#[test]
fn observing_and_preparing_a_task_are_not_execution() {
    let repo = loopflow_test_support::TestRepo::new();
    let home = TempDir::new().unwrap();
    let task = support::register_task_with_pr(
        home.path(),
        repo.path(),
        "task-observation",
        &repo.head_sha(),
    );
    let runtime = tokio::runtime::Runtime::new().unwrap();
    // Allocating the checkout claimed the Task; nothing after it adds an entry.
    let entries = || {
        loopflow_execution::store::ownership::task_ownership(&task.store.sqlite, &task.task.id)
            .unwrap()
            .log
            .len()
    };
    let _ = &runtime;
    assert_eq!(entries(), 1, "the prepared checkout claimed its Task");
    for args in [
        vec!["session", "list", "--task", "INF-123", "--json"],
        vec!["history", "usage", "--task", "INF-123", "--json"],
    ] {
        let read = run_lf(repo.path(), home.path(), &args, None);
        assert!(read.status.success(), "{read:?}");
        assert_eq!(entries(), 1, "inspection writes no ownership entry");
    }
}

#[test]
fn task_run_history_reads_only_that_tasks_runs_without_starting_it() {
    let repo = loopflow_test_support::TestRepo::new();
    repo.create_branch("task-history");
    let home = TempDir::new().unwrap();
    let task =
        support::register_task_with_pr(home.path(), repo.path(), "task-history", &repo.head_sha());
    let _server = start_codex_fixture_server(home.path());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let events = || {
        runtime
            .block_on(task.store.task_events_after(&task.task.id, 0))
            .unwrap()
            .len()
    };
    let read = |selector: &str| -> Vec<serde_json::Value> {
        let output = run_lf(
            repo.path(),
            home.path(),
            &[
                "history", "usage", "--days", "0", "--task", selector, "--json",
            ],
            None,
        );
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    };

    // A Task without Runs: an empty list, and asking prepares and claims nothing.
    let before = events();
    let claims =
        loopflow_execution::store::ownership::task_ownership(&task.store.sqlite, &task.task.id)
            .unwrap()
            .log;
    assert!(read("INF-123").is_empty());
    assert_eq!(events(), before, "reading Run history writes no Task event");
    assert_eq!(
        loopflow_execution::store::ownership::task_ownership(&task.store.sqlite, &task.task.id)
            .unwrap()
            .log,
        claims
    );

    write_skill(repo.path(), "history-work", "Do proof-owned work.");
    let bin = TempDir::new().unwrap();
    write_executable(
        &bin.path().join("codex"),
        &codex_app_server_script("done", ""),
    );
    let path = format!(
        "{}:{}",
        bin.path().display(),
        std::env::var("PATH").unwrap()
    );
    // Explicit and checkout selection both name this Task. An unrelated checkout stays unbound.
    let outside = loopflow_test_support::TestRepo::new();
    write_skill(
        outside.path(),
        "history-work",
        "Do unrelated proof-owned work.",
    );
    for args in [
        &["--task", "INF-123", "history-work", "--batch"][..],
        &["history-work", "--batch"][..],
    ] {
        let launched = run_lf(repo.path(), home.path(), args, Some(&path));
        assert!(
            launched.status.success(),
            "{}",
            String::from_utf8_lossy(&launched.stderr)
        );
    }

    let unrelated = run_lf(
        outside.path(),
        home.path(),
        &["history-work", "--batch"],
        Some(&path),
    );
    assert!(
        unrelated.status.success(),
        "{}",
        String::from_utf8_lossy(&unrelated.stderr)
    );
    let runs = read("INF-123");
    assert_eq!(
        runs.len(),
        2,
        "explicit and checkout work, excluding unrelated work: {runs:?}"
    );
    assert_eq!(runs[0]["harness"], "codex");
    assert_eq!(runs[0]["skill"], "history-work");
    assert!(
        !session_id_for_capture(home.path(), runs[0]["artifact_key"].as_str().unwrap()).is_empty()
    );
    assert!(runs[0]["observed_at"].as_i64().is_some());
    let after_launch = events();
    assert!(read("INF-999").is_empty(), "another Task sees none of them");
    assert_eq!(
        events(),
        after_launch,
        "reads leave the Task's events alone"
    );
}

#[test]
fn lf_launches_inside_a_task_checkout_bind_to_that_task() {
    let repo = loopflow_test_support::TestRepo::new();
    let home = TempDir::new().unwrap();
    let task =
        support::register_task_with_pr(home.path(), repo.path(), "task-binding", &repo.head_sha());
    let _server = start_codex_fixture_server(home.path());
    let sibling_worktree = repo.create_named_worktree("task-sibling");
    let sibling =
        support::register_sibling_task(&task, "INF-124", "task-sibling", &sibling_worktree);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    // The checkout's claim is the only ownership entry; launches add none.
    let starts = |id: &loopflow_execution::work::task::TaskId| {
        rusqlite::Connection::open(home.path().join("loopflow.db"))
            .unwrap()
            .query_row(
                "SELECT count(*) FROM task_ownership WHERE task_id=?1",
                [id.as_str()],
                |row| row.get::<_, i64>(0),
            )
            .unwrap()
    };
    let events = || {
        runtime
            .block_on(task.store.task_events_after(&task.task.id, 0))
            .unwrap()
            .len()
    };
    let json = |args: &[&str]| -> serde_json::Value {
        let output = run_lf(repo.path(), home.path(), args, None);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    };
    let session = |run_id: &str| -> serde_json::Value {
        json(&["desktop", "sessions", "--all", "--json"])
            .as_array()
            .unwrap()
            .iter()
            .find(|session| session["id"] == session_id_for_capture(home.path(), run_id))
            .cloned()
            .unwrap_or_else(|| panic!("Session {run_id} is not listed"))
    };
    let task_runs = |identifier: &str| -> Vec<String> {
        json(&[
            "history", "usage", "--days", "0", "--task", identifier, "--json",
        ])
        .as_array()
        .unwrap()
        .iter()
        .map(|run| run["artifact_key"].as_str().unwrap().to_string())
        .collect()
    };

    write_skill(repo.path(), "binding-work", "Do proof-owned work.");
    // Both branches keep their definitions when an unbound command checkpoints.
    repo.stage_all();
    repo.commit("Keep the shared launch fixture skill across branches");
    // An explicit `--task` launch runs in that Task's worktree, which has its
    // own uncommitted catalog.
    write_skill(&sibling_worktree, "binding-work", "Do proof-owned work.");
    let bin = TempDir::new().unwrap();
    let launched = home.path().join("launched");
    support::install_native_codex(bin.path());
    let path = format!(
        "{}:{}",
        bin.path().display(),
        std::env::var("PATH").unwrap()
    );
    let launch = |cwd: &Path, args: &[&str]| -> String {
        let before = std::fs::read_to_string(&launched).unwrap_or_default();
        let output = run_lf(cwd, home.path(), args, Some(&path));
        assert!(
            output.status.success(),
            "lf {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let after = std::fs::read_to_string(&launched).unwrap();
        after[before.len()..].trim().to_string()
    };

    assert_eq!(starts(&task.task.id), 1);

    // In the Task's checkout, a plain launch binds to that Task.
    repo.create_branch("task-binding");
    let bound = launch(repo.path(), &["-i", "binding-work"]);
    let listed = session(&bound);
    assert_eq!(
        listed["work"],
        serde_json::json!({"kind": "task", "id": task.task.id}),
        "{listed}"
    );
    assert_eq!(listed["wave_id"], serde_json::json!(task.task.wave_id));
    assert_eq!(task_runs("INF-123"), vec![bound.clone()]);
    assert_eq!(
        starts(&task.task.id),
        1,
        "a launch bound from its checkout keeps the checkout's claim"
    );
    assert!(runtime
        .block_on(task.store.task_owned(&task.task.id))
        .unwrap());

    // A checkout no Task owns stays unbound and retires on exit.
    let unrelated = repo.create_named_worktree("unregistered");
    let unbound = launch(&unrelated, &["-i", "binding-work"]);
    let card = json(&[
        "session",
        "card",
        &session_id_for_capture(home.path(), &unbound),
        "--json",
    ]);
    let retired = &card["session"];
    assert_eq!(retired["work"], serde_json::Value::Null);
    assert_eq!(retired["state"], "closed");
    assert_eq!(task_runs("INF-123"), vec![bound.clone()]);

    // Explicit selection wins over the checkout.
    repo.checkout("task-binding");
    let explicit = launch(repo.path(), &["--task", "INF-124", "-i", "binding-work"]);
    assert_eq!(
        session(&explicit)["work"],
        serde_json::json!({"kind": "task", "id": sibling.id})
    );
    assert_eq!(task_runs("INF-124"), vec![explicit]);
    assert_eq!(task_runs("INF-123"), vec![bound.clone()]);
    assert_eq!(starts(&task.task.id), 1);
    assert_eq!(starts(&sibling.id), 1);

    // Observation stays observation.
    let settled = events();
    let _ = json(&["session", "list", "--all", "--json"]);
    let _ = json(&[
        "history", "usage", "--days", "0", "--task", "INF-123", "--json",
    ]);
    assert_eq!(events(), settled, "reads write no Task event");

    // Landing preserves the checkout's Task context and historical attribution.
    let mut landed = task.pr.clone();
    landed.publication = Some(loopflow_execution::work::task::PrPublication {
        requested_at: time::OffsetDateTime::now_utc(),
        presentation: None,
        github: Some(loopflow_execution::work::task::GithubPr {
            number: 912,
            url: "https://example.com/pr/912".to_string(),
            head_sha: None,
        }),
        merge: None,
    });
    landed.merge_commit = Some(repo.head_sha());
    runtime
        .block_on(task.store.update_task_pr(&landed))
        .unwrap();
    let after_landing = launch(repo.path(), &["-i", "binding-work"]);
    assert_eq!(
        session(&after_landing)["work"],
        serde_json::json!({"kind": "task", "id": task.task.id})
    );
    assert_eq!(task_runs("INF-123"), vec![after_landing, bound]);
}

#[test]
fn bound_graphs_keep_task_context_and_leave_other_graphs_and_shared_edits_alone() {
    use loopflow_test_support::TestRepo;

    let repo = TestRepo::new();
    support::bind_task_planning(&repo);
    let caller = TestRepo::new();
    let home = TempDir::new().unwrap();
    let checkout = repo.path().canonicalize().unwrap();
    let task = support::register_task_with_pr(
        home.path(),
        &checkout,
        "task-contribution",
        &repo.head_sha(),
    );
    let _server = start_codex_fixture_server(home.path());
    observe_planning(&task, &checkout);
    for skill in ["first", "second"] {
        write_skill(repo.path(), skill, &format!("Execute {skill}."));
    }
    write_graph(repo.path(), "contribution", "- first\n- second\n");
    // A real collision: bare and explicit run select the graph; typed skill
    // selects the single skill, including when Work-bound.
    write_skill(
        repo.path(),
        "contribution",
        "Execute the single contribution skill.",
    );
    fs::create_dir_all(repo.path().join("scratch")).unwrap();
    fs::write(
        repo.path().join("scratch/existing.md"),
        "Another contributor's unfinished work.",
    )
    .unwrap();
    let original_head = repo.head_sha();
    // An earlier Graph of this Task that stopped: later launches leave it alone.
    let earlier = support::record_graph(home.path(), &checkout, "code", "implement", "failed");
    let earlier_graph = || {
        lf_json(
            repo.path(),
            home.path(),
            &["graph", "show", &earlier, "--json"],
        )
    };
    let stopped = earlier_graph();
    assert_eq!(stopped["entry"]["state"], "stopped");

    let bin = TempDir::new().unwrap();
    let provider = codex_app_server_script("done", "if [ \"$1\" = --version ]; then exit 0; fi").replace(
        "read -r turn_start",
        "read -r turn_start\npwd >> \"$LF_HOME/cwds\"\n@record-context@\nprintf '%s\\n' 'Evidence from preceding step.' > scratch/step.md",
    );
    let provider = provider.replace("@record-context@", record_context_script());
    write_executable(&bin.path().join("codex"), &provider);
    let path = format!(
        "{}:{}",
        bin.path().display(),
        std::env::var("PATH").unwrap()
    );
    // Distinct name tests bare graph dispatch without the collision above.
    write_graph(repo.path(), "two-steps", "- first\n- second\n");
    for args in [
        vec!["--task", "INF-123", "two-steps"],
        vec!["--task", "INF-123", "contribution"],
        vec!["--task", "INF-123", "graph", "contribution"],
        vec!["--task", "INF-123", "graph", "contribution"],
        vec!["--task", "INF-123", "graph", "contribution"],
    ] {
        let _ = fs::remove_file(home.path().join("prompts"));
        let _ = fs::remove_file(home.path().join("cwds"));
        let _ = fs::remove_file(repo.path().join("scratch/step.md"));
        let mut args = args;
        args.extend(["--batch", "Keep the Task context."]);
        let output = run_lf(caller.path(), home.path(), &args, Some(&path));
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let prompts = received_contexts(home.path());
        assert_eq!(
            prompts.len(),
            2,
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        for prompt in &prompts {
            assert!(prompt.contains("Exercise the persisted lifecycle."));
            assert!(prompt.contains(task.task.id.as_str()));
            assert!(prompt.contains("Another contributor's unfinished work."));
            assert!(prompt.contains("Keep the Task context."));
        }
        assert!(!prompts[0].contains("Evidence from preceding step."));
        assert!(prompts[1].contains("Evidence from preceding step."));
        let cwds = fs::read_to_string(home.path().join("cwds")).unwrap();
        for cwd in cwds.lines() {
            assert_eq!(
                Path::new(cwd).canonicalize().unwrap(),
                repo.path().canonicalize().unwrap()
            );
        }
        assert_eq!(repo.head_sha(), original_head);
        assert_eq!(earlier_graph(), stopped);
        let staged = Command::new("git")
            .args(["diff", "--cached", "--name-only"])
            .current_dir(repo.path())
            .output()
            .unwrap();
        assert!(staged.stdout.is_empty());
    }
    // Each launch was its own Graph of two steps; none continued another.
    let graphs = support::recorded_graphs(home.path());
    assert_eq!(graphs.len(), 6);
    for (outcome, steps) in &graphs[1..] {
        assert_eq!(outcome.as_deref(), Some("succeeded"));
        let labels: Vec<_> = steps.iter().map(|step| step["label"].clone()).collect();
        assert_eq!(labels, ["first", "second"]);
    }
    let output = run_lf(
        repo.path(),
        home.path(),
        &["history", "usage", "--days", "7", "--json"],
        None,
    );
    assert!(output.status.success());
    let runs: Vec<serde_json::Value> = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(runs.len(), 10);
    for run in runs {
        assert_eq!(run["task_identifier"], task.task.identifier);
        assert_eq!(run["recorded_outcome"], "completed");
    }
    for invocation in [vec!["skill", "contribution"], vec!["design"]] {
        let _ = fs::remove_file(home.path().join("prompts"));
        let mut args = vec!["--task", "INF-123"];
        args.extend(invocation);
        args.extend(["--batch"]);
        let output = run_lf(caller.path(), home.path(), &args, Some(&path));
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            fs::read_to_string(home.path().join("prompts"))
                .unwrap()
                .lines()
                .count(),
            1
        );
    }
    // Batch runs the worker and crosses the breakpoint from the released spelling.
    write_graph(
        repo.path(),
        "review-contribution",
        "- interactive:\n    id: accept\n    name: first\n- second\n",
    );
    fs::remove_file(home.path().join("prompts")).unwrap();
    let output = run_lf(
        caller.path(),
        home.path(),
        &["--task", "INF-123", "review-contribution", "--batch"],
        Some(&path),
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::read_to_string(home.path().join("prompts"))
            .unwrap()
            .lines()
            .count(),
        2
    );
    let listed = run_lf(
        repo.path(),
        home.path(),
        &["session", "list", "--all", "--json"],
        Some(&path),
    );
    assert!(
        listed.status.success(),
        "{}",
        String::from_utf8_lossy(&listed.stderr)
    );
    let sessions: serde_json::Value = serde_json::from_slice(&listed.stdout).unwrap();
    assert!(sessions
        .as_array()
        .unwrap()
        .iter()
        .all(|session| session["kind"] != "graph"));
    // That launch is one more Graph process; the Task's earlier Graph is untouched.
    assert_eq!(support::recorded_graphs(home.path()).len(), 7);
    assert_eq!(earlier_graph(), stopped);
    assert_eq!(repo.head_sha(), original_head);
}

#[test]
fn graph_names_load_into_targets() {
    let temp = TempDir::new().unwrap();
    let repo = temp.path();
    write_graph(
        repo,
        "child",
        r#"
- implement
"#,
    );
    write_graph(
        repo,
        "parent",
        r#"
- graph: child
- realign
"#,
    );

    let graph = load_graph("parent", repo).unwrap();
    assert_eq!(graph.items.len(), 2);
    assert!(matches!(
        &graph.items[0].target,
        loopflow_execution::definition::Target::Graph(_)
    ));
    assert!(matches!(
        graph.items[1],
        Step {
            target: loopflow_execution::definition::Target::Skill(_),
            ..
        }
    ));
}

#[test]
fn command_item_parses_and_expands() {
    let temp = TempDir::new().unwrap();
    let repo = temp.path();
    write_graph(
        repo,
        "ship-ish",
        r#"
- implement
- cmd: pr land
"#,
    );

    let graph = load_graph("ship-ish", repo).unwrap();
    assert_eq!(graph.items.len(), 2);
    match &graph.items[1] {
        Step {
            target: loopflow_execution::definition::Target::Command(item),
            ..
        } => {
            assert_eq!(item.command, "pr");
            assert_eq!(item.args, vec!["land"]);
        }
        other => panic!("expected command item, got {other:?}"),
    }

    let expanded = compile_graph(&graph, repo).unwrap();
    assert!(matches!(&expanded[1], ConcreteStep::Command(_)));
}

#[test]
fn scheduled_release_graph_propagates_the_operation_failure() {
    let repo = loopflow_test_support::TestRepo::new();
    let home = TempDir::new().unwrap();
    let bin = home.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    write_executable(&bin.join("gh"), "#!/bin/sh\nexit 0\n");
    write_executable(
        &bin.join("release-publisher"),
        "#!/bin/sh\necho 'fixture publisher unavailable' >&2\nexit 27\n",
    );
    write_graph(
        repo.path(),
        "release-run",
        include_str!("../../../../.lf/graphs/release-run.yaml"),
    );
    fs::write(
        repo.path().join(".lf/config.yaml"),
        "release:\n  targets:\n    default:\n      publisher: [release-publisher]\n",
    )
    .unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());

    let output = run_lf(
        repo.path(),
        home.path(),
        &["--batch", "graph", "release-run"],
        Some(&path),
    );

    assert!(
        !output.status.success(),
        "a failed release must fail its scheduled target"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("fixture publisher unavailable"), "{stderr}");
    assert!(!stderr.contains("launching agent"), "{stderr}");
}

#[test]
fn compile_graph_tracks_sources() {
    let temp = TempDir::new().unwrap();
    let repo = temp.path();
    write_graph(
        repo,
        "child",
        r#"
- implement
"#,
    );
    write_graph(
        repo,
        "parent",
        r#"
- graph: child
- realign
"#,
    );

    let graph = load_graph("parent", repo).unwrap();
    let items = compile_graph(&graph, repo).unwrap();
    match &items[0] {
        ConcreteStep::Skill(skill) => {
            assert_eq!(skill.skill.name, "implement");
            assert_eq!(skill.sources, vec!["parent", "child"]);
        }
        _ => panic!("expected expanded skill"),
    }
}

/// Plain string items in graph YAML that match a sub-graph name should be
/// expanded as sub-graphs, not treated as skill names.
#[test]
fn compile_graph_resolves_plain_string_as_subgraph() {
    let temp = TempDir::new().unwrap();
    let repo = temp.path();

    write_skill(repo, "skill-a", "First captured skill.");
    write_skill(repo, "skill-b", "Second captured skill.");
    write_graph(repo, "publish", "- skill-a\n- skill-b");
    write_skill(repo, "review", "Review the supplied evidence.");
    write_graph(repo, "parent", "- step: review\n- publish");

    let items = expand_named_graph(repo, "parent");

    assert_eq!(items.len(), 3, "publish should expand into its sub-skills");
    assert_skill_name(&items[0], "review");
    match &items[1] {
        ConcreteStep::Skill(s) => {
            assert_eq!(s.skill.name, "skill-a");
            assert_eq!(s.sources, vec!["parent", "publish"]);
        }
        _ => panic!("expected skill from publish sub-graph"),
    }
    match &items[2] {
        ConcreteStep::Skill(s) => {
            assert_eq!(s.skill.name, "skill-b");
            assert_eq!(s.sources, vec!["parent", "publish"]);
        }
        _ => panic!("expected skill from publish sub-graph"),
    }
}

#[test]
fn adding_a_graph_changes_an_untyped_reference_but_not_an_explicit_skill() {
    let temp = TempDir::new().unwrap();
    let repo = temp.path();
    write_skill(repo, "custom-review", "Review the code.");
    write_skill(repo, "replacement", "Follow the new review workflow.");
    write_graph(repo, "parent", "- custom-review\n- step: custom-review");
    let initial = expand_named_graph(repo, "parent");
    assert_skill_name(&initial[0], "custom-review");
    write_graph(repo, "custom-review", "- step: replacement");
    let changed = expand_named_graph(repo, "parent");
    assert_skill_name(&changed[0], "replacement");
    assert_skill_name(&changed[1], "custom-review");
}

fn roadmap_task(repo: &Path, home: &Path) -> serde_json::Value {
    lf_json(repo, home, &["desktop", "plan", "--json"])["tasks"]["items"][0].clone()
}

fn labels(compiled: &serde_json::Value) -> Vec<&str> {
    compiled["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|node| node["label"].as_str().unwrap())
        .collect()
}

// Stand-in provider executes the supplied startup callback and reads its complete
// references at turn time; later scratch edits must not rewrite earlier evidence.
fn record_context_script() -> &'static str {
    r#"printf '[%s,%s]\n' "$thread_start" "$turn_start" | python3 -c '
import json, pathlib, re, subprocess, sys
requests = json.load(sys.stdin)
hook = requests[0]["params"]["config"]["hooks"]["SessionStart"][0]["hooks"][0]["command"]
event = {"session_id": requests[1]["params"]["threadId"], "hook_event_name": "SessionStart", "source": "startup"}
block = json.loads(subprocess.check_output(hook, shell=True, input=json.dumps(event).encode()))["hookSpecificOutput"]["additionalContext"]
pointer = re.search(r"\"(?:[^\"\\]|\\.)*-context-manifest\.md\"", block).group(0)
listing = json.loads(pathlib.Path(json.loads(pointer)).read_text())
references = "\n".join(pathlib.Path(entry["path"]).read_text() for entry in listing["files"])
requests.append({"context": block + "\n" + references})
print(json.dumps(requests))
' >> "$LF_HOME/prompts" || exit 1"#
}

fn received_contexts(home: &Path) -> Vec<String> {
    fs::read_to_string(home.join("prompts"))
        .unwrap()
        .lines()
        .map(|line| {
            let requests: serde_json::Value = serde_json::from_str(line).unwrap();
            let instructions = requests[0]["params"]["developerInstructions"]
                .as_str()
                .unwrap_or_default();
            let turn = requests[1]["params"]["input"][0]["text"].as_str().unwrap();
            format!(
                "{instructions}\n\n{turn}\n{}",
                requests[2]["context"].as_str().unwrap()
            )
        })
        .collect()
}

const WORK: &str = "done";
const ITERATE: &str = r#"{"decision":"iterate","summary":"More to do","reason":null}"#;
const ADVANCE: &str = r#"{"decision":"advance","summary":"Proof observed","reason":null}"#;

/// A Codex stand-in whose nth turn returns the nth answer, and the PATH that
/// finds it.
fn scripted_provider(home: &Path, answers: &[&str]) -> (TempDir, String) {
    fs::write(
        home.join("answers"),
        answers
            .iter()
            .map(|answer| serde_json::to_string(answer).unwrap() + "\n")
            .collect::<String>(),
    )
    .unwrap();
    let provider = codex_app_server_script("@answer@", "if [ \"$1\" = --version ]; then exit 0; fi")
        .replace(
            "read -r turn_start",
            "read -r turn_start\n@record-context@\necho turn >> \"$LF_HOME/turns\"\nanswer=$(sed -n \"$(grep -c turn \"$LF_HOME/turns\")p\" \"$LF_HOME/answers\")",
        )
        .replace("\"@answer@\"", "'\"$answer\"'");
    assert!(
        provider.contains("$answer\"'"),
        "the stand-in takes a script"
    );
    let bin = TempDir::new().unwrap();
    let provider = provider.replace("@record-context@", record_context_script());
    write_executable(&bin.path().join("codex"), &provider);
    let path = format!(
        "{}:{}",
        bin.path().display(),
        std::env::var("PATH").unwrap()
    );
    (bin, path)
}

#[test]
fn task_graph_read_keeps_captured_topology_and_counts_both_returns() {
    let repo = loopflow_test_support::TestRepo::new();
    support::bind_task_planning(&repo);
    let home = TempDir::new().unwrap();
    // A Task's Graphs are those whose Processes ran in its checkout, as Processes name it.
    let checkout = repo.path().canonicalize().unwrap();
    repo.create_branch("task-graph-read");
    let task =
        support::register_task_with_pr(home.path(), &checkout, "task-graph-read", &repo.head_sha());
    let _server = start_codex_fixture_server(home.path());
    observe_planning(&task, &checkout);
    support::select_wave_graph(
        &checkout,
        &task.store.sqlite,
        task.task.wave_id.as_ref().unwrap(),
        "feature",
    );
    for skill in [
        "implement-proof",
        "decide-proof",
        "route-proof",
        "demo-proof",
    ] {
        write_skill(repo.path(), skill, "Fixture step.");
    }
    write_graph(repo.path(), "plan-check", "- cmd: sync --plan\n");
    // Two returns to one node, one skill deciding both, an XOR, and a last
    // operation that fails so the Graph stops where that step did.
    write_graph(
        repo.path(),
        "two-loops",
        "- cmd: sync --plan\n- loop:\n    - loop:\n        - implement-proof\n        - decide-proof\n    - xor:\n        router: route-proof\n        paths:\n          alpha:\n            description: Check the plan\n            graph: plan-check\n          zeta:\n            description: Show the work\n            skill: demo-proof\n    - decide-proof\n- cmd: graph show no-such-graph\n",
    );
    let task_graph = || {
        lf_json(
            repo.path(),
            home.path(),
            &["desktop", "task", "INF-123", "--json"],
        )["execution"]
            .clone()
    };

    // Before any Graph: the recommendation, Start, and no invented history.
    let graph = roadmap_task(repo.path(), home.path());
    assert_eq!(graph["graph_name"], "feature");
    assert!(graph["latest_graph_process"].is_null());
    assert!(graph["run_control"]["unavailable"].is_null(), "{graph}");
    assert_eq!(
        task_graph()["work"]["graph_processes"],
        serde_json::json!([])
    );

    // The catalogue previews the authored topology through the shared loader.
    let catalog = lf_json(repo.path(), home.path(), &["graph", "list", "--json"]);
    let preview = catalog
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["name"] == "two-loops")
        .unwrap();
    let returns: Vec<_> = preview["compiled"]["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|node| node["returns_to"].as_u64())
        .collect();
    assert_eq!(returns, [None, None, Some(1), None, Some(1), None]);

    let (work, iterate, advance, route) = (WORK, ITERATE, ADVANCE, r#"{"path":"alpha"}"#);
    let answers = [
        work, iterate, work, iterate, work, advance, route, iterate, work, advance, route, advance,
    ];
    let (_bin, path) = scripted_provider(home.path(), &answers);
    let ran = run_lf(
        repo.path(),
        home.path(),
        &["--task", "INF-123", "graph", "two-loops", "--batch"],
        Some(&path),
    );
    assert!(!ran.status.success(), "the last operation fails");
    assert!(
        String::from_utf8_lossy(&ran.stderr).contains("graph not found: no-such-graph"),
        "{}",
        String::from_utf8_lossy(&ran.stderr)
    );

    // Read back from Processes alone: where it stopped and each edge's returns.
    let execution = task_graph();
    let graphs = execution["work"]["graph_processes"].as_array().unwrap();
    assert_eq!(graphs.len(), 1, "{execution}");
    let id = graphs[0]["id"].as_str().unwrap();
    assert_eq!(graphs[0]["name"], "two-loops");
    assert_eq!(graphs[0]["state"], "stopped");
    let sessions = execution["work"]["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), answers.len(), "one conversation per turn");
    assert!(sessions
        .iter()
        .all(|session| session["graph_lf_process_id"] == id));
    // The failed step is red and stays with the Graph for its caller.
    assert_eq!(execution["execution"]["state"], "blocked");
    assert_eq!(execution["execution"]["step"], "graph show no-such-graph");
    let graph = roadmap_task(repo.path(), home.path());
    let record = &graph["latest_graph_process"];
    assert_eq!(record["entry"]["id"], id);
    assert_eq!(graph["execution"]["state"], "blocked");
    let shown = lf_json(repo.path(), home.path(), &["graph", "show", id, "--json"]);
    for read in [record, &shown] {
        assert_eq!(
            labels(&read["compiled"]),
            [
                "sync --plan",
                "implement-proof",
                "decide-proof",
                "route-proof",
                "decide-proof",
                "graph show no-such-graph"
            ]
        );
        assert_eq!(read["current"], 7);
        assert_eq!(read["completed"], serde_json::json!([0, 1, 2, 3, 6]));
        assert_eq!(read["iterations"], serde_json::json!([[2, 1]]));
        assert_eq!(
            read["returns"],
            serde_json::json!([
                {"decider": 2, "traversals": 2},
                {"decider": 6, "traversals": 1}
            ])
        );
    }
    // Every pass is its own step Process at the node and return counts it ran with.
    assert_eq!(
        step_fields(&shown, "key"),
        [0, 1, 2, 1, 2, 1, 2, 3, 4, 6, 1, 2, 3, 4, 6, 7]
    );
    assert_eq!(
        shown["steps"][8]["iterations"],
        serde_json::json!([[2, 0], []])
    );
    assert_eq!(
        shown["steps"][10]["iterations"],
        serde_json::json!([[2, 1]])
    );

    // A stopped Graph is history: a fresh launch stays legal, and no command
    // restarts or resumes this one.
    assert!(graph["run_control"]["unavailable"].is_null(), "{graph}");
    for removed in [
        vec!["task", "restart", "INF-123", "--graph", "two-loops"],
        vec!["--task", "INF-123", "graph", "start", "two-loops"],
        vec!["graph", "resume", id],
    ] {
        let rejected = run_lf(repo.path(), home.path(), &removed, Some(&path));
        assert!(!rejected.status.success(), "{removed:?}");
    }
    assert_eq!(
        task_graph()["work"]["graph_processes"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let status = run_lf(
        repo.path(),
        home.path(),
        &["task", "status", "INF-123"],
        None,
    );
    let status = String::from_utf8(status.stdout).unwrap();
    assert!(
        status.lines().any(|line| line == "INF-123  idle"),
        "{status}"
    );
    assert!(
        status.contains("graph show no-such-graph: command exited with status 2"),
        "{status}"
    );

    // Its YAML changed since: the past Graph keeps the graph it launched with.
    write_graph(repo.path(), "two-loops", "- implement-proof\n");
    let redrawn = lf_json(repo.path(), home.path(), &["graph", "show", id, "--json"]);
    assert_eq!(redrawn["compiled"], shown["compiled"]);
    assert_eq!(redrawn["current"], shown["current"]);
    assert_eq!(redrawn["completed"], shown["completed"]);
    assert_eq!(
        redrawn["steps"], shown["steps"],
        "nothing ran or was rewritten"
    );
    assert_eq!(
        roadmap_task(repo.path(), home.path())["latest_graph_process"]["current"],
        7
    );
}

#[test]
fn three_nested_loops_each_return_to_their_own_first_step() {
    let repo = loopflow_test_support::TestRepo::new();
    support::bind_task_planning(&repo);
    let home = TempDir::new().unwrap();
    let checkout = repo.path().canonicalize().unwrap();
    let task =
        support::register_task_with_pr(home.path(), &checkout, "nested-loops", &repo.head_sha());
    let _server = start_codex_fixture_server(home.path());
    observe_planning(&task, &checkout);
    repo.create_branch("nested-loops");
    write_skill(repo.path(), "work-proof", "Fixture step.");
    // One skill three times, in three nested blocks; `loop-or-next`
    // closes the inner region first and the outer one last.
    write_graph(
        repo.path(),
        "nested",
        "- loop:\n    - step: {name: work-proof, id: outer}\n    - loop:\n        - step: {name: work-proof, id: middle}\n        - loop:\n            - step: {name: work-proof, id: inner}\n            - loop-or-next\n        - loop-or-next\n    - loop-or-next\n",
    );
    let catalog = lf_json(repo.path(), home.path(), &["graph", "list", "--json"]);
    let preview = catalog
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["name"] == "nested")
        .unwrap();
    assert_eq!(
        labels(&preview["compiled"]),
        [
            "work-proof",
            "work-proof",
            "work-proof",
            "loop-or-next",
            "loop-or-next",
            "loop-or-next"
        ]
    );
    assert_eq!(
        step_fields(&preview["compiled"], "returns_to"),
        [None, None, None, Some(2), Some(1), Some(0)].map(serde_json::Value::from)
    );

    // Each loop returns once: the inner alone, then inside the middle's pass,
    // then all three inside the outer's.
    let (w, i, a) = (WORK, ITERATE, ADVANCE);
    let answers = [w, w, w, i, w, a, i, w, w, a, a, i, w, w, w, a, a, a];
    let (_bin, path) = scripted_provider(home.path(), &answers);
    let ran = run_lf(
        repo.path(),
        home.path(),
        &["--task", "INF-123", "graph", "nested", "--batch"],
        Some(&path),
    );
    assert!(
        ran.status.success(),
        "{}",
        String::from_utf8_lossy(&ran.stderr)
    );

    let status = lf_json(
        repo.path(),
        home.path(),
        &["desktop", "task", "INF-123", "--json"],
    );
    let graphs = status["execution"]["work"]["graph_processes"]
        .as_array()
        .unwrap();
    assert_eq!(graphs.len(), 1, "{status}");
    assert_eq!(graphs[0]["state"], "completed");
    let shown = lf_json(
        repo.path(),
        home.path(),
        &["graph", "show", graphs[0]["id"].as_str().unwrap(), "--json"],
    );
    assert_eq!(
        step_fields(&shown, "key"),
        [0, 1, 2, 3, 2, 3, 4, 1, 2, 3, 4, 5, 0, 1, 2, 3, 4, 5]
    );
    assert_eq!(
        shown["returns"],
        serde_json::json!([
            {"decider": 3, "traversals": 1},
            {"decider": 4, "traversals": 1},
            {"decider": 5, "traversals": 1}
        ])
    );
}

fn install_review_primary(home: &Path, checkout: &Path, task: &support::RegisteredTask) -> String {
    let (session, thread) = support::stopped_claude_conversation(home, checkout);
    let store = &task.store.sqlite;
    let captured = store.session(&session).unwrap().unwrap().captured;
    loopflow_execution::store::sessions::bind_session(store, &session, captured, &task.task.id)
        .unwrap();
    store.choose_task_primary(&task.task.id, &session).unwrap();
    store
        .conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE agent_sessions SET agent_exit_code=0,agent_ended_at=1 WHERE id=?1",
            [&session],
        )
        .unwrap();
    thread
}

fn start_review_server(home: &Path) -> MachineServer {
    fs::write(home.join("config.yaml"), "default_agent: codex\n").unwrap();
    let path = format!("{}:/usr/bin:/bin", home.join("bin").display());
    MachineServer::start_with_path(lf_binary(), home, &path)
}

/// A fresh feature Task on a private Machine with a quit primary conversation.
fn with_feature_task(test: impl FnOnce(&Path, &Path, &support::RegisteredTask)) {
    let repo = loopflow_test_support::TestRepo::new();
    support::bind_task_planning(&repo);
    let checkout = repo.path().canonicalize().unwrap();
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let task = support::register_task_without_pr(
        home.path(),
        &checkout,
        "feature-review",
        &repo.head_sha(),
    );
    install_review_primary(home.path(), &checkout, &task);
    let _server = start_review_server(home.path());
    observe_planning(&task, &checkout);
    repo.create_branch("feature-review");
    test(&checkout, home.path(), &task);
}

// Wait for the handoff at the primary, not just the parked cursor.
fn first_explore_review(
    home: &Path,
    task: &support::RegisteredTask,
    result: &str,
) -> loopflow_execution::store::task_work::BreakpointArrival {
    let presented = support::first_inputs(home, 1);
    let store = &task.store.sqlite;
    let row = store.task_graph_row(&task.task.id).unwrap().unwrap();
    assert_eq!(row.step, "after-explore");
    let stop: loopflow_execution::store::task_work::BreakpointArrival =
        serde_json::from_str(row.breakpoint.as_ref().unwrap()).unwrap();
    let review = store
        .steer_by_source(&format!("breakpoint:{}", task.task.id), stop.id.as_str())
        .unwrap()
        .unwrap();
    assert!(review.text.contains(result), "{}", review.text);
    assert!(presented.contains(&review.text), "{presented}");
    stop
}

#[test]
fn breakpoint_runs_the_released_pending_worker_once() {
    with_feature_task(|checkout, home, task| {
        let store = &task.store.sqlite;
        let history = store.test_graph(
            "old-feature",
            checkout.to_str().unwrap(),
            &[
                ("explore", Some("succeeded")),
                ("explore", Some("succeeded")),
            ],
            Some("succeeded"),
        );
        // Only the pending one of these identically named workers may run.
        let capture = serde_json::json!({"name":"old-feature","steps":[
            {"Skill":{"skill":{"name":"explore","content":"A finished prefix."},"id":null,"interactive":false,"returns":null,"sources":["old-feature"]}},
            {"Skill":{"skill":{"name":"explore","content":"Explore the captured layout."},"id":null,"human":true,"returns":null,"sources":["old-feature"]}}
        ]});
        store
            .take_up_task_graph(&task.task.id, &capture.to_string())
            .unwrap();
        store.set_task_graph_step(&task.task.id, "explore").unwrap();

        let result = "Compare the two layouts in scratch/explore.html.";
        let (_bin, path) = scripted_provider(home, &[result]);
        let resume = || {
            let output = run_lf(checkout, home, &["task", "run", "INF-123"], Some(&path));
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        resume();
        assert_eq!(first_explore_review(home, task, result).cursor.index, 2);
        let previous = lf_json(
            checkout,
            home,
            &["graph", "show", history.as_str(), "--json"],
        );
        assert_eq!(step_fields(&previous, "key"), [0, 1]);
        assert_eq!(step_fields(&previous, "label"), ["explore", "explore"]);
        let runs = || lf_json(checkout, home, &["task", "runs", "INF-123", "--json"]);
        let waiting_runs = runs();
        let waiting_entries = waiting_runs["entries"].as_array().unwrap();
        let parked = waiting_entries
            .iter()
            .find(|entry| entry["state"] == "breakpoint")
            .unwrap();
        let parked_id = parked["id"].as_str().unwrap();
        assert!(parked["continued_by"].is_null());
        let text = run_lf(checkout, home, &["task", "runs", "INF-123"], Some(&path));
        assert!(String::from_utf8_lossy(&text.stdout).contains(&format!("{parked_id}  Breakpoint")));
        let waiting = lf_json(
            checkout,
            home,
            &[
                "graph",
                "list",
                "--runs",
                "--state",
                "breakpoint",
                "--for-task",
                "INF-123",
                "--json",
            ],
        );
        assert_eq!(waiting["entries"].as_array().unwrap().len(), 1);
        assert_eq!(waiting["entries"][0]["id"], parked_id);
        resume();
        assert_eq!(
            store.task_graph_row(&task.task.id).unwrap().unwrap().step,
            "end"
        );
        let contexts = received_contexts(home);
        assert_eq!(contexts.len(), 1);
        assert!(contexts[0].contains("Explore the captured layout."));
        let settled_runs = runs();
        let settled_entries = settled_runs["entries"].as_array().unwrap();
        assert_eq!(settled_entries.len(), waiting_entries.len());
        let settled = settled_entries
            .iter()
            .find(|entry| entry["id"] == parked_id)
            .unwrap();
        assert_eq!(settled["state"], "completed");
        assert!(settled["continued_by"].is_null());
        let waiting = lf_json(
            checkout,
            home,
            &[
                "graph",
                "list",
                "--runs",
                "--state",
                "breakpoint",
                "--for-task",
                "INF-123",
                "--json",
            ],
        );
        assert!(waiting["entries"].as_array().unwrap().is_empty());
    });
}

#[derive(Clone, Copy)]
enum LayoutChoice {
    Reply,
    Continue,
    Auto,
}

#[test]
fn breakpoint_feature_kickoff_receives_the_chosen_layout() {
    run_layout_choice(LayoutChoice::Reply);
}

#[test]
fn breakpoint_feature_kickoff_receives_the_recommendation_on_continue() {
    run_layout_choice(LayoutChoice::Continue);
}

#[test]
fn breakpoint_feature_kickoff_receives_the_recommendation_on_auto() {
    run_layout_choice(LayoutChoice::Auto);
}

fn run_layout_choice(choice: LayoutChoice) {
    let recommendation = "Plan the roomy layout so each row can show a preview.";
    let reply = "1b — use the compact layout and keep the keyboard shortcuts";
    let result = format!("Compare scratch/explore.html. {recommendation} 1a Roomy. 1b Compact.");
    with_feature_task(|checkout, home, task| {
        let (_bin, path) = scripted_provider(home, &[&result, WORK]);
        // Explore writes its artifacts during its turn. Hold kickoff once it has
        // read its input so the real feature Graph never runs build or delivery.
        fs::write(
            home.join("tool_turn.py"),
            format!(
                r#"
import json, os, pathlib, subprocess
home = pathlib.Path(os.environ["LF_HOME"])
turn = json.loads((home / "prompts").read_text().splitlines()[-1])[1]["params"]["input"][0]["text"]
if "<lf:skill:explore>" in turn:
    scratch = pathlib.Path("scratch")
    scratch.mkdir(exist_ok=True)
    (scratch / "explore.html").write_text("<h1>Task layouts</h1><p>1a Roomy. 1b Compact.</p>")
    (scratch / "direction.md").write_text("Recommendation: {recommendation}")
    subprocess.run(["git", "add", "scratch/explore.html", "scratch/direction.md"], check=True)
    subprocess.run(["git", "commit", "-qm", "Compare Task layouts"], check=True)
elif "<lf:skill:kickoff>" in turn:
    (home / "hold-turn").touch()
"#
            ),
        )
        .unwrap();
        let check = |args: &[&str]| {
            let output = run_lf(checkout, home, args, Some(&path));
            assert!(
                output.status.success(),
                "{args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        let mut continued = None;
        if matches!(choice, LayoutChoice::Auto) {
            check(&["task", "auto", "on", "INF-123", "--graph", "feature"]);
        } else {
            check(&["task", "run", "INF-123", "feature"]);
            let stop = first_explore_review(home, task, &result);
            assert_eq!(stop.cursor.index, 1);
            assert!(checkout.join("scratch/explore.html").is_file());
            assert_eq!(received_contexts(home).len(), 1);
            let status = run_lf(checkout, home, &["task", "status", "INF-123"], Some(&path));
            assert!(
                String::from_utf8_lossy(&status.stdout).contains(
                    "latest Graph: Graph feature stopped at breakpoint after-explore; \
                     `lf task run INF-123` continues it"
                ),
                "{}",
                String::from_utf8_lossy(&status.stdout)
            );
            let parked = stop.graph_process.as_ref().unwrap();
            assert!(String::from_utf8_lossy(&status.stdout)
                .contains(&format!("Graph: {parked}  feature  Breakpoint")));
            let status = lf_json(checkout, home, &["task", "status", "INF-123", "--json"]);
            assert!(status["graph_processes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| entry["id"] == parked.as_str()
                    && entry["state"] == "breakpoint"
                    && entry["continued_by"].is_null()));
            match choice {
                LayoutChoice::Reply => check(&[
                    "task",
                    "run",
                    "INF-123",
                    "--at-arrival",
                    stop.id.as_str(),
                    "--reason",
                    reply,
                ]),
                _ => check(&["task", "run", "INF-123"]),
            }
            continued = stop.graph_process;
        }
        wait_for("kickoff to read its planning input", || {
            home.join("holding").exists()
        });
        if let Some(previous) = continued {
            let runs = lf_json(checkout, home, &["task", "runs", "INF-123", "--json"]);
            let entries = runs["entries"].as_array().unwrap();
            let parked = entries
                .iter()
                .find(|entry| entry["id"] == previous.as_str())
                .unwrap();
            let next = entries
                .iter()
                .find(|entry| entry["state"] == "current")
                .unwrap();
            assert_eq!(parked["state"], "completed");
            assert_eq!(parked["continued_by"], next["id"]);
            let status = run_lf(checkout, home, &["task", "status", "INF-123"], Some(&path));
            assert!(String::from_utf8_lossy(&status.stdout).contains(&format!(
                "Graph: {previous}  feature  Completed · continued by {}",
                next["id"].as_str().unwrap()
            )));
        }
        check(&["task", "interrupt", "INF-123"]);
        fs::remove_file(home.join("hold-turn")).unwrap();
        wait_for("the feature Graph to stop", || {
            support::recorded_graphs(home)
                .last()
                .is_some_and(|(end, _)| end.is_some())
        });
        let contexts = received_contexts(home);
        assert_eq!(contexts.len(), 2);
        assert!(contexts[0].contains("<lf:skill:explore>"));
        let kickoff = &contexts[1];
        assert!(kickoff.contains("<lf:skill:kickoff>"));
        assert!(
            kickoff.contains(&format!("Recommendation: {recommendation}")),
            "{kickoff}"
        );
        if matches!(choice, LayoutChoice::Reply) {
            assert!(
                kickoff.contains(&format!(
                    "Previous step feedback or iteration direction:\n{reply}"
                )),
                "{kickoff}"
            );
            assert_eq!(
                kickoff.matches(reply).count(),
                1,
                "breakpoint reply must reach kickoff once without double-steering:\n{kickoff}"
            );
            assert!(task
                .store
                .task_comments(&task.task.id)
                .unwrap()
                .comments
                .iter()
                .any(|c| c.body.starts_with(reply) && c.body.contains("loopflow-breakpoint:")));
        } else {
            assert!(!kickoff.contains(reply));
        }
    });
}

#[test]
fn breakpoint_batch_accepts_the_verdict_without_parking() {
    let repo = loopflow_test_support::TestRepo::new();
    support::bind_task_planning(&repo);
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let checkout = repo.path().canonicalize().unwrap();
    let task = support::register_task_without_pr(
        home.path(),
        &checkout,
        "batch-research",
        &repo.head_sha(),
    );
    let _server = start_codex_fixture_server(home.path());
    observe_planning(&task, &checkout);
    repo.create_branch("batch-research");
    let (_bin, path) = scripted_provider(home.path(), &[ADVANCE]);
    let run = run_lf(
        &checkout,
        home.path(),
        &["-b", "task", "run", "INF-123", "research"],
        Some(&path),
    );
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let row = task
        .store
        .sqlite
        .task_graph_row(&task.task.id)
        .unwrap()
        .unwrap();
    assert_eq!(row.step, "end");
    assert!(row.breakpoint.is_none());
    assert!(task
        .store
        .sqlite
        .task_auto(&task.task.id)
        .unwrap()
        .is_none());
    assert_eq!(received_contexts(home.path()).len(), 1);
    let runs = lf_json(
        &checkout,
        home.path(),
        &["task", "runs", "INF-123", "--json"],
    );
    let entry = &runs["entries"][0];
    let detail = lf_json(
        &checkout,
        home.path(),
        &["graph", "show", entry["id"].as_str().unwrap(), "--json"],
    );
    assert_eq!(detail["entry"]["state"], "completed");
    assert!(detail["current"].is_null());
}

#[test]
fn breakpoint_presents_finished_work() {
    let repo = loopflow_test_support::TestRepo::new();
    support::bind_task_planning(&repo);
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let checkout = repo.path().canonicalize().unwrap();
    let task =
        support::register_task_without_pr(home.path(), &checkout, "research-end", &repo.head_sha());
    let thread = install_review_primary(home.path(), &checkout, &task);
    let start_server = || start_review_server(home.path());
    let server = start_server();
    observe_planning(&task, &checkout);
    repo.create_branch("research-end");
    let answer = r#"{"decision":"advance","summary":"Findings in scratch/research.md. 1a Finish. 1b Compare keyboard use.","reason":null}"#;
    let (_bin, path) = scripted_provider(home.path(), &[answer, ADVANCE]);
    let run = |args: &[&str]| run_lf(repo.path(), home.path(), args, Some(&path));
    let position = || {
        lf_json(
            repo.path(),
            home.path(),
            &["desktop", "task", "INF-123", "--json"],
        )["execution"]["work"]["graph"]["position"]
            .clone()
    };
    let wait_for_review = |previous: Option<&str>| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        loop {
            let current = position();
            if current["kind"] == "breakpoint" && current["arrival"].as_str() != previous {
                assert_eq!(current["step"], "after-research");
                return current["arrival"].as_str().unwrap().to_owned();
            }
            assert!(std::time::Instant::now() < deadline, "{current}");
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    };
    let check = |args: &[&str]| {
        let output = run(args);
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    check(&["task", "run", "INF-123", "research"]);
    let first = wait_for_review(None);
    let review = task
        .store
        .sqlite
        .steer_by_source(&format!("breakpoint:{}", task.task.id), &first)
        .unwrap()
        .unwrap();
    assert!(review
        .text
        .contains("scratch/research.md. 1a Finish. 1b Compare keyboard use."));
    assert!(review.text.contains("Continuing finishes the Graph."));
    let presented = support::first_inputs(home.path(), 1);
    assert!(presented.contains(&review.text), "{presented}");
    assert_eq!(
        fs::read_to_string(home.path().join("resumed-thread"))
            .unwrap()
            .trim(),
        thread
    );
    drop(server);
    let _server = start_server();
    let reply = "1b — compare keyboard use";
    let iterated = run(&[
        "task",
        "run",
        "INF-123",
        "--at-arrival",
        &first,
        "--decision",
        "iterate",
        "--reason",
        reply,
    ]);
    let launched = String::from_utf8_lossy(&iterated.stdout);
    assert!(
        launched.contains("research from research running"),
        "the continued run names where it sets out: {launched}{}",
        String::from_utf8_lossy(&iterated.stderr)
    );
    let second = wait_for_review(Some(&first));
    let contexts = received_contexts(home.path());
    assert_eq!(contexts.len(), 2);
    assert!(
        contexts[1].contains("Decision pass 2.") && contexts[1].contains(reply),
        "{}",
        contexts[1]
    );
    let stale = run(&["task", "run", "INF-123", "--at-arrival", &first]);
    assert!(!stale.status.success());
    assert_eq!(position()["arrival"], second);
    assert_eq!(
        fs::read_to_string(home.path().join("turns"))
            .unwrap()
            .lines()
            .count(),
        2
    );
    check(&["task", "run", "INF-123"]);
    assert_eq!(position(), serde_json::json!({"kind": "at", "step": "end"}));
    // Running the Graph left its prompt files; ending kept them.
    assert!(checkout.join(".lf/prompts").exists());
}

#[test]
fn breakpoint_direct_graph_in_task_checkout_leaves_task_alone() {
    with_feature_task(|checkout, home, task| {
        let result = "Explore result in scratch/explore.html.";
        let (_bin, path) = scripted_provider(home, &[result, ADVANCE]);
        let run = run_lf(
            checkout,
            home,
            &["task", "run", "INF-123", "feature"],
            Some(&path),
        );
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        let stop = first_explore_review(home, task, result);

        // Run a direct Graph with a breakpoint inside the Task checkout.
        let direct = run_lf(checkout, home, &["graph", "research"], Some(&path));
        let review = standalone_review(&direct);
        let run = continuation_id(&review);
        let detail = lf_json(checkout, home, &["graph", "show", run, "--json"]);
        assert_eq!(detail["entry"]["task_id"], task.task.id.as_str());
        let shown = run_lf(checkout, home, &["graph", "show", run], Some(&path));
        assert!(shown.status.success(), "{shown:?}");
        assert_eq!(
            continuation_id(&String::from_utf8_lossy(&shown.stdout)),
            run
        );
        let direct = run_lf(checkout, home, &["graph", "continue", run], Some(&path));
        assert!(
            direct.status.success(),
            "{}",
            String::from_utf8_lossy(&direct.stderr)
        );

        // The Task's Graph, step, parked arrival and breakpoint steers stay untouched.
        let row = task
            .store
            .sqlite
            .task_graph_row(&task.task.id)
            .unwrap()
            .unwrap();
        assert_eq!(row.step, "after-explore");
        let after: loopflow_execution::store::task_work::BreakpointArrival =
            serde_json::from_str(row.breakpoint.as_ref().unwrap()).unwrap();
        assert_eq!(after.id, stop.id);
        assert!(task
            .store
            .sqlite
            .task_completion_pending(&task.task.id)
            .unwrap()
            .is_none());
    });
}

#[test]
fn wave_context_keeps_task_location_and_rejects_another_owner() {
    use loopflow_execution::work::wave::Wave;
    use loopflow_model::id::WaveId;
    use loopflow_test_support::TestRepo;

    let repo = TestRepo::new();
    repo.create_branch("wave-context");
    let home = TempDir::new().unwrap();
    let task =
        support::register_task_with_pr(home.path(), repo.path(), "wave-context", &repo.head_sha());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let other = Wave::new(
        WaveId::new(),
        "other".into(),
        repo.path().display().to_string(),
    );
    runtime.block_on(task.store.create_wave(&other)).unwrap();
    let output = run_lf(
        repo.path(),
        home.path(),
        &["--wave", "other", "ops", "tokens", "--json"],
        None,
    );
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("does not own Task"));
    assert!(output.stdout.is_empty());
    let output = run_lf(
        repo.path(),
        home.path(),
        &["--wave", "task-pr-tests", "ops", "tokens", "--json"],
        None,
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(serde_json::from_slice::<serde_json::Value>(&output.stdout).is_ok());
}

#[test]
fn worktree_selector_uses_the_named_checkout_without_changing_the_caller() {
    use loopflow_test_support::TestRepo;
    let repo = TestRepo::new();
    let home = TempDir::new().unwrap();
    let selected = repo.create_named_worktree("selected");
    fs::create_dir_all(selected.join("selected-only")).unwrap();
    fs::write(selected.join("selected-only/proof.rs"), "fn proof() {}\n").unwrap();
    assert!(Command::new("git")
        .args(["add", "selected-only"])
        .current_dir(&selected)
        .status()
        .unwrap()
        .success());
    let output = run_lf(
        repo.path(),
        home.path(),
        &["--wt", "selected", "ops", "tokens", "--json"],
        None,
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("selected-only"));
    assert!(!repo.path().join("selected-only").exists());
    write_skill(
        &selected,
        "checkout-proof",
        "Inspect the selected checkout.",
    );
    for args in [
        vec!["--wt", "selected", "help", "skill", "checkout-proof"],
        vec!["--wt", "selected", "skill", "checkout-proof", "--help"],
        vec!["skill", "checkout-proof", "--wt=selected", "--help"],
    ] {
        let output = run_lf(repo.path(), home.path(), &args, None);
        assert!(output.status.success(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains("Inspect the selected checkout."));
    }
}

#[test]
fn claude_deciding_step_records_native_answer_and_advances() {
    for correct_first in [true, false] {
        let repo = loopflow_test_support::TestRepo::new();
        let home = TempDir::new().unwrap();
        let bin = home.path().join("bin");
        fs::create_dir(&bin).unwrap();
        for name in ["work-proof", "decide-proof", "publish-proof"] {
            write_skill(repo.path(), name, "Fixture step.");
        }
        write_graph(
            repo.path(),
            "claude-decision",
            "- loop:\n    - work-proof\n    - decide-proof\n- publish-proof\n",
        );
        write_executable(
            &bin.join("claude"),
            &support::claude_stand_in(
                r#"#!/usr/bin/python3
import json, os, sys
if '--version' in sys.argv:
    print('fixture')
    sys.exit(0)
sys.stderr = open(os.path.join(os.environ['LF_HOME'], 'provider-errors'), 'a', buffering=1)
assert sys.argv[sys.argv.index('--input-format') + 1] == 'stream-json'
context = open(sys.argv[sys.argv.index('--append-system-prompt-file') + 1]).read()
schema = json.loads(sys.argv[sys.argv.index('--json-schema') + 1]) if '--json-schema' in sys.argv else None
deciding = schema is not None
if deciding:
    assert schema['properties']['decision']['enum'] == ['advance', 'iterate', 'blocked']
thread = sys.argv[sys.argv.index('--resume') + 1] if '--resume' in sys.argv else 'fixture-' + str(os.getpid())
for line in sys.stdin:
    message = json.loads(line)
    if message.get('shouldQuery') is False:
        continue
    assert deciding == ('<lf:skill:decide-proof>' in message['message']['content'][0]['text'] or '--resume' in sys.argv)
    message['session_id'] = thread
    print(json.dumps(message), flush=True)
    print(json.dumps({'type': 'system', 'subtype': 'init', 'session_id': thread}), flush=True)
    result = {'type': 'result', 'uuid': 'result', 'session_id': thread, 'subtype': 'success', 'is_error': False, 'result': 'ordinary prose, not a decision'}
    if deciding:
        result['structured_output'] = {'decision': 'advance', 'summary': 'Proof observed', 'reason': None}
        if os.environ['CORRECT_FIRST'] == 'false' and '--resume' not in sys.argv:
            result['structured_output']['summary'] = ''
    keep_claude_turn(message, result["result"], result.get("structured_output"))
    print(json.dumps(result), flush=True)
"#,
            ),
        );
        let output = lf_command(
            repo.path(),
            home.path(),
            &["-a", "claude", "-b", "graph", "claude-decision"],
            Some(&format!("{}:/usr/bin:/bin", bin.display())),
        )
        .env("CORRECT_FIRST", correct_first.to_string())
        .env("CLAUDE_CONFIG_DIR", home.path().join(".claude"))
        .env_remove("ANTHROPIC_API_KEY")
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
            fs::read_to_string(home.path().join("provider-errors")).unwrap_or_default()
        );
        let graphs = graph_details(repo.path(), home.path());
        assert_eq!(
            graphs[0]["steps"].as_array().unwrap().len(),
            if correct_first { 3 } else { 4 },
            "{:?}",
            graphs
        );
        let history = rusqlite::Connection::open(loopflow_storage::history::history_path(
            &home.path().join("loopflow.db"),
        ))
        .unwrap();
        for column in ["started_at", "ended_at"] {
            let count: i64 = history
                .query_row(
                    &format!("SELECT count(*) FROM turns WHERE {column} IS NOT NULL"),
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(count, if correct_first { 3 } else { 4 }, "{column}");
        }
        // The decision is the structured answer Claude kept for its last turn.
        let decision: String = rusqlite::Connection::open(home.path().join("loopflow.db"))
            .unwrap()
            .query_row(
                "SELECT id FROM agent_sessions WHERE skill='decide-proof'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let answer = lf_command(
            repo.path(),
            home.path(),
            &["history", "show", &decision, "--final"],
            None,
        )
        .env("CLAUDE_CONFIG_DIR", home.path().join(".claude"))
        .output()
        .unwrap();
        assert!(answer.status.success(), "{answer:?}");
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&answer.stdout).unwrap(),
            serde_json::json!({"decision": "advance", "summary": "Proof observed", "reason": null})
        );
    }
}
