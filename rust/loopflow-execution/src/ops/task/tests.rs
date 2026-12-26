use super::delivery::apply_merged_task_landing;
use super::{lock_task_pr_mutation, resolve_task_create_input, task_event_process_refusal};
use crate::durable::TaskState;
use crate::linear::{LinearIssueId, LinearProjectId};
use crate::ops::pr_landing::{
    reconcile_pr_landing, wait_for_landing, LandingIo, LandingObservation,
};
use crate::store::{SharedStore, StorageConfig};
use crate::task_graph::tests::test_merges;
use crate::test_linear_input::SeedLinear;
use crate::work::wave::Wave;
use loopflow_model::durable::{WorkRef, WorkStatus};
use loopflow_storage::child::ChildRef;
use loopflow_storage::pr_landing::{NewPrLanding, PrLanding, PrLandingState};
use loopflow_storage::work::project::{Project, ProjectId};
use loopflow_storage::work::task::{
    GithubPr, Observation, PrMergeMode, PrMergeRequest, PrPresentation, PrPublication, Task,
    TaskEventKind, TaskId, TaskPr, TaskPrId,
};
use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct TaskFixture {
    _database: tempfile::TempDir,
    database_path: std::path::PathBuf,
    store: SharedStore,
    task: Task,
    work: WorkRef,
}

#[test]
fn task_wait_condition_releases_terminal_tasks() {
    use crate::ops::task::TaskWaitUntil;

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let repo = loopflow_test_support::TestRepo::new();
    let fixture = runtime.block_on(task_fixture_at("WAIT-1", repo.path().into()));
    let store = &fixture.store;
    let read = |until| {
        runtime
            .block_on(super::task_wait_condition(store, "WAIT-1", until))
            .unwrap()
            .unwrap()
    };
    assert!(!read(TaskWaitUntil::Terminal).1);
    assert!(!read(TaskWaitUntil::Open).1);
    assert!(!read(TaskWaitUntil::Breakpoint).1);
    // A parked Task releases `--until breakpoint`, while `--until submitted` waits for an open PR.
    store
        .sqlite
        .take_up_task_graph(&fixture.task.id, "{}")
        .unwrap();
    let park = |breakpoint: Option<&str>| {
        let conn = store.sqlite.conn.lock().unwrap();
        if let Some(payload) = breakpoint {
            conn.execute(
                "INSERT INTO run_steps(run_id,stop_kind,stop_generation,stop_payload)
                 SELECT run_id,'checkpoint',1,?2 FROM primary_runs WHERE task_id=?1",
                rusqlite::params![fixture.task.id.as_str(), payload],
            )
            .unwrap();
        } else {
            conn.execute(
                "UPDATE run_steps SET ended_at=2
                 WHERE run_id=(SELECT run_id FROM primary_runs WHERE task_id=?1) AND stop_kind='checkpoint'",
                [fixture.task.id.as_str()],
            ).unwrap();
        }
    };
    park(Some(r#"{"id":"arrival"}"#));
    assert!(read(TaskWaitUntil::Breakpoint).1);
    assert!(!read(TaskWaitUntil::Open).1);
    assert!(!read(TaskWaitUntil::Terminal).1);
    park(None);
    assert!(!read(TaskWaitUntil::Breakpoint).1);
    assert!(!read(TaskWaitUntil::Open).1);
    let mut pr = runtime
        .block_on(store.active_task_pr(&fixture.task.id))
        .unwrap()
        .unwrap();
    pr.publication = Some(PrPublication {
        requested_at: time::OffsetDateTime::now_utc(),
        presentation: None,
        github: Some(GithubPr {
            number: 1,
            url: "https://github.com/example/repo/pull/1".into(),
            head_sha: None,
        }),
        merge: None,
    });
    runtime.block_on(store.update_task_pr(&pr)).unwrap();
    assert!(read(TaskWaitUntil::Open).1);
    // With an open PR and a live Graph running toward a breakpoint, `--until breakpoint` keeps waiting.
    assert!(!read(TaskWaitUntil::Breakpoint).1);
    assert!(!read(TaskWaitUntil::Terminal).1);
    // Once parked at after-ship-review with the PR still open, `--until breakpoint` returns.
    park(Some(r#"{"id":"arrival-2"}"#));
    assert!(read(TaskWaitUntil::Breakpoint).1);
    park(None);
    // Reaching `end` also releases `--until breakpoint`.
    store
        .sqlite
        .set_task_graph_step(&fixture.task.id, crate::task_graph::END)
        .unwrap();
    assert!(read(TaskWaitUntil::Breakpoint).1);
    store
        .sqlite
        .set_task_graph_step(&fixture.task.id, crate::task_graph::START)
        .unwrap();
    assert!(!read(TaskWaitUntil::Breakpoint).1);
    pr.publication = None;
    runtime.block_on(store.update_task_pr(&pr)).unwrap();
    for (terminal, open) in [
        ("planning_state='completed'", "planning_state='started'"),
        ("abandoned_at=1", "abandoned_at=NULL"),
    ] {
        store
            .sqlite
            .conn
            .lock()
            .unwrap()
            .execute(
                &format!("UPDATE tasks SET {terminal} WHERE id=?1"),
                [fixture.task.id.as_str()],
            )
            .unwrap();
        assert!(read(TaskWaitUntil::Terminal).1);
        assert!(
            read(TaskWaitUntil::Open).1,
            "terminal also releases submitted waits"
        );
        assert!(
            read(TaskWaitUntil::Breakpoint).1,
            "terminal also releases breakpoint waits"
        );
        store
            .sqlite
            .conn
            .lock()
            .unwrap()
            .execute(
                &format!("UPDATE tasks SET {open} WHERE id=?1"),
                [fixture.task.id.as_str()],
            )
            .unwrap();
    }
    assert!(runtime
        .block_on(super::task_wait_condition(
            store,
            "missing",
            TaskWaitUntil::Terminal
        ))
        .unwrap()
        .is_none());
}

struct EnvRestore(Vec<(&'static str, Option<OsString>)>);

impl EnvRestore {
    fn capture(names: &[&'static str]) -> Self {
        Self(
            names
                .iter()
                .map(|name| (*name, std::env::var_os(name)))
                .collect(),
        )
    }
}

impl Drop for EnvRestore {
    fn drop(&mut self) {
        for (name, value) in &self.0 {
            match value {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
    }
}

async fn task_fixture(identifier: &str) -> TaskFixture {
    let repository =
        std::fs::canonicalize(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
            .unwrap();
    task_fixture_at(identifier, repository).await
}

#[test]
fn task_decision_preserves_unknown_history_and_live_process_protection() {
    let _ledger = crate::journal::TestLedgerGuard::new();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let repo = loopflow_test_support::TestRepo::new();
    let fixture = runtime.block_on(task_fixture_at("ACCEPT-HISTORY", repo.path().into()));
    let mut pr = runtime
        .block_on(fixture.store.task_prs(&fixture.task.id))
        .unwrap()
        .remove(0);
    repo.create_branch(&pr.branch);
    pr.base_commit = repo.head_sha();
    runtime
        .block_on(fixture.store.sync_task_placement(
            &pr.task_id,
            &pr.base_commit,
            pr.parent_pr_id.as_ref(),
            pr.updated_at,
        ))
        .unwrap();

    rusqlite::Connection::open(&fixture.database_path)
        .unwrap()
        .execute(
            "DELETE FROM pull_requests WHERE task_id=?1",
            [fixture.task.id.as_str()],
        )
        .unwrap();
    // A Graph run in the checkout that recorded no OS process: its liveness is unknown.
    let graph = loopflow_model::id::LfProcessId::new();
    fixture
        .store
        .sqlite
        .record_graph(
            &graph,
            &loopflow_storage::graph::CompiledGraph {
                name: "historical".into(),
                steps: vec![],
            },
            None,
            &loopflow_storage::graph_process::ExecutionStart::reserved(
                time::OffsetDateTime::now_utc().unix_timestamp(),
            ),
            None,
            Some(&fixture.task.worktree.as_ref().unwrap().to_string_lossy()),
            None,
            None,
        )
        .unwrap();
    let session = fixture.store.sqlite.test_session(
        "reserved-session",
        &crate::session_record::new_artifact_key(),
    );
    let conn = rusqlite::Connection::open(&fixture.database_path).unwrap();
    conn.execute("UPDATE agent_sessions SET cwd=?1,task_id=?2,wave_id=?3,input_published=0,interactive=0 WHERE id=?4",
            rusqlite::params![fixture.task.worktree.as_ref().unwrap().to_str().unwrap(), fixture.task.id.as_str(), fixture.task.wave_id.as_ref().unwrap().as_str(), session.id]).unwrap();
    conn.execute("INSERT INTO session_inputs(session_id,receipt_key,observed_at,payload) VALUES(?1,?2,1,'{}')",
            rusqlite::params![session.id, crate::session_record::new_artifact_key()]).unwrap();
    conn.execute(
        "UPDATE agent_sessions SET current_capture=?1 WHERE id=?2",
        rusqlite::params![conn.last_insert_rowid(), session.id],
    )
    .unwrap();
    fixture
        .store
        .sqlite
        .record_turn_start(&session.id, &"thread".into(), "turn", 1);
    let before = fixture.store.sqlite.session(&session.id).unwrap();
    // A reserved input and an unanswered turn are history; only the
    // Graph run with unknown evidence blocks.
    let blockers = crate::ops::task_execution::task_execution_blockers(
        &fixture.store.sqlite,
        &fixture.task.id,
    )
    .unwrap();
    assert_eq!(blockers.len(), 1, "{blockers:?}");
    assert!(blockers[0].contains(&format!("lf session show {graph} --history")));
    let gate = runtime
        .block_on(super::task_completion_refusal(
            &fixture.store,
            &fixture.task,
        ))
        .unwrap();
    assert!(gate.is_none(), "{:?}", gate);

    // Exact live identity does not change the decision or confer stop authority.
    let pid = std::process::id();
    rusqlite::Connection::open(&fixture.database_path)
        .unwrap()
        .execute(
            "UPDATE run_attempts SET pid=?2,os_started_at=?3 WHERE lf_process_id=?1",
            rusqlite::params![
                graph,
                pid,
                crate::process::os_process::process_started_at(pid)
                    .unwrap()
                    .unwrap()
            ],
        )
        .unwrap();
    assert!(runtime
        .block_on(super::task_completion_refusal(
            &fixture.store,
            &fixture.task
        ))
        .unwrap()
        .is_none());
    for _ in 0..2 {
        runtime
            .block_on(
                fixture.store.complete_task(
                    &fixture.task,
                    fixture
                        .store
                        .sqlite
                        .request_task_completion(&fixture.task.id, None)
                        .unwrap()
                        .unwrap_or(0),
                ),
            )
            .unwrap();
        runtime
            .block_on(super::retirement::schedule(&fixture.store, &fixture.task))
            .unwrap();
    }
    assert!(repo.path().exists());
    assert_eq!(
        runtime
            .block_on(super::task_work_status(&fixture.store, &fixture.task))
            .unwrap(),
        WorkStatus::Done
    );
    assert!(fixture
        .store
        .sqlite
        .graphs_at(fixture.task.worktree.as_ref().unwrap())
        .unwrap()[0]
        .run
        .ended_at
        .is_none());
    assert_eq!(fixture.store.sqlite.session(&session.id).unwrap(), before);
    assert!(crate::ops::task_execution::task_execution_blockers(
        &fixture.store.sqlite,
        &fixture.task.id,
    )
    .unwrap()
    .iter()
    .any(|reason| reason.contains("live or unresolved")));
}

#[test]
fn prepared_placement_consumes_accepted_facts_before_checkout_or_execution() {
    let _ledger = crate::journal::TestLedgerGuard::new();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    {
        let repo = loopflow_test_support::TestRepo::new();
        let fixture = runtime.block_on(task_fixture_at("EXISTING", repo.path().to_path_buf()));
        std::env::set_var("LF_HOME", fixture._database.path());
        std::fs::create_dir_all(repo.path().join(".lf/wave/task-recovery")).unwrap();
        std::fs::write(
            repo.path().join(".lf/wave/task-recovery/GOAL.md"),
            "Recover work.",
        )
        .unwrap();
        let mut snapshot = crate::test_linear_input::task_history_inventory();
        snapshot.items.truncate(1);
        snapshot.project.id = "999bdbdd-c045-41a6-8ffc-a97c4a40b0b3".into();
        snapshot.project.status = loopflow_model::plan::ProjectStatus::Started;
        snapshot.items[0].id = "new-issue".into();
        snapshot.items[0].completed = false;
        snapshot.items[0].completed_at = None;
        snapshot.items[0].state = Some("unstarted".into());
        snapshot.items[0].project_id = Some("999bdbdd-c045-41a6-8ffc-a97c4a40b0b3".into());
        snapshot.items[0].revision = Some("2026-10-05T12:00:00Z".into());
        snapshot.items[0].name = "Accepted after resolution".into();
        snapshot.items[0].description = "Preserve this direction".into();
        snapshot.items[0].revision = Some("2026-10-05T13:00:00Z".into());
        runtime
            .block_on(fixture.store.seed_inventory(
                crate::test_linear_input::InventoryFixture {
                    wave_id: fixture.task.wave_id.clone().unwrap(),
                    synced_at: 7,
                    snapshot,
                },
                None,
            ))
            .unwrap();
        let checkout = repo.path().join("reserved-checkout");
        let prepared = |path| super::TaskPlacement {
            plan: crate::git::worktrees::PlacementPlan {
                base_ref: repo.head_sha(),
                branch: "retained-branch".into(),
                worktree_path: path,
                strategy: crate::git::worktrees::PlacementStrategy::UseExistingWorktree,
            },
            checkout_rev: repo.head_sha(),
            workspace_slug: "reserved-checkout".into(),
            stack_parent: None,
            github: None,
        };
        let saved = runtime
            .block_on(fixture.store.get_task_by_issue("new-issue"))
            .unwrap()
            .unwrap();
        let task = runtime
            .block_on(super::place_prepared_task(
                &fixture.store,
                &saved.id,
                prepared(checkout.clone()),
                &Default::default(),
            ))
            .unwrap();
        {
            assert_eq!(task.title, "Accepted after resolution");
            assert_eq!(task.description, "Preserve this direction");
            assert_eq!(task.tracker_synced_at, Some(7));
            assert_eq!(task.worktree.as_ref(), Some(&checkout));
            assert_eq!(
                runtime.block_on(fixture.store.get_task(&task.id)).unwrap(),
                Some(task.clone())
            );
            assert!(runtime
                .block_on(fixture.store.active_task_pr(&task.id))
                .unwrap()
                .is_none());
            assert_eq!(task.branch, "retained-branch");
            assert_eq!(task.base_commit, repo.head_sha());
        }
        assert!(runtime
            .block_on(fixture.store.get_task(&fixture.task.id))
            .unwrap()
            .is_some());
    }
}
#[test]
fn explicit_reconciliation_recovers_merged_delivery_without_completing_work() {
    let _ledger = crate::journal::TestLedgerGuard::new();
    let _environment = EnvRestore::capture(&["PATH"]);
    let repo = loopflow_test_support::TestRepo::new();
    assert!(std::process::Command::new("git")
        .current_dir(repo.path())
        .args([
            "remote",
            "set-url",
            "origin",
            "https://github.com/example/repo.git"
        ])
        .output()
        .unwrap()
        .status
        .success());
    let bin = tempfile::tempdir().unwrap();
    let gh = bin.path().join("gh");
    std::fs::write(
            &gh,
            "#!/bin/sh\nfixture=$(dirname \"$0\")\ncase \"$1\" in\npr) cat \"$fixture/discovery.json\" ;;\napi) cat \"$fixture/pr.json\" ;;\nesac\n",
        )
        .unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    let prior_path = std::env::var_os("PATH").unwrap_or_default();
    std::env::set_var(
        "PATH",
        std::env::join_paths(
            std::iter::once(bin.path().to_path_buf()).chain(std::env::split_paths(&prior_path)),
        )
        .unwrap(),
    );
    std::fs::write(
        bin.path().join("pr.json"),
        serde_json::json!({
            "number":1283,"html_url":"https://github.com/example/repo/pull/1283",
            "state":"closed","merged":true,"mergeable_state":null,
            "merge_commit_sha":"merged-commit","merged_at":"2026-09-25T21:56:42Z",
            "head":{"sha":"authored-head"}
        })
        .to_string(),
    )
    .unwrap();
    let viewer = repo.path().join("unrelated-viewer.html");
    std::fs::write(&viewer, "keep this authored artifact").unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    for (discovery, merged) in [
        ("[]", false),
        ("[{\"number\":1283},{\"number\":1284}]", false),
        ("invalid response", false),
        ("[{\"number\":1283}]", true),
    ] {
        std::fs::write(bin.path().join("discovery.json"), discovery).unwrap();
        let mut fixture = runtime.block_on(task_fixture_at("RECOVER-PR", repo.path().into()));
        let before = runtime
            .block_on(fixture.store.task_prs(&fixture.task.id))
            .unwrap();
        let cached = runtime
            .block_on(super::reconcile_task_pr(&fixture.store, &mut fixture.task))
            .unwrap()
            .unwrap();
        assert!(cached.publication.is_none());
        let pr = runtime
            .block_on(super::reconcile_task_pr_observation(
                &fixture.store,
                &mut fixture.task,
                crate::ops::pr::PrReadFreshness::Fresh,
            ))
            .unwrap()
            .unwrap();
        assert_eq!(pr.id, before[0].id);
        assert_eq!(
            pr.merge_commit.as_deref(),
            merged.then_some("merged-commit")
        );
        assert_eq!(
            pr.github().map(|github| github.number),
            merged.then_some(1283)
        );
        assert_eq!(
            runtime
                .block_on(fixture.store.task_prs(&fixture.task.id))
                .unwrap()
                .len(),
            1
        );
        assert_ne!(
            runtime
                .block_on(super::task_work_status(&fixture.store, &fixture.task))
                .unwrap(),
            WorkStatus::Done
        );
        assert_eq!(
            std::fs::read_to_string(&viewer).unwrap(),
            "keep this authored artifact"
        );
        if merged {
            let saved = runtime
                .block_on(fixture.store.task_prs(&fixture.task.id))
                .unwrap()
                .remove(0);
            let repeated = runtime
                .block_on(super::reconcile_task_pr_observation(
                    &fixture.store,
                    &mut fixture.task,
                    crate::ops::pr::PrReadFreshness::Fresh,
                ))
                .unwrap()
                .unwrap();
            assert_eq!(repeated, saved);
        } else {
            assert!(pr.publication.is_none());
        }
    }
}

#[test]
fn adopting_a_checkout_with_a_running_graph_prevents_another_run() {
    let _ledger = crate::journal::TestLedgerGuard::new();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let repo = loopflow_test_support::TestRepo::new();
    let adopted = loopflow_test_support::TestRepo::new();
    let mut fixture = runtime.block_on(task_fixture_at("ADOPT-LIVE", repo.path().into()));
    let graph = fixture.store.sqlite.test_graph(
        "code",
        adopted.path().to_str().unwrap(),
        &[("implement", Some("succeeded"))],
        None,
    );
    // The Task, with no checkout here, takes the one the Graph is running in.
    let conn = rusqlite::Connection::open(&fixture.database_path).unwrap();
    conn.execute(
        "UPDATE workspaces SET ended_at=unixepoch() WHERE work_id=?1",
        [fixture.task.id.as_str()],
    )
    .unwrap();
    let pr = runtime
        .block_on(fixture.store.active_task_pr(&fixture.task.id))
        .unwrap()
        .unwrap();
    fixture.task = runtime
        .block_on(fixture.store.place_task(
            &fixture.task.id,
            adopted.path(),
            &fixture.task.workspace_slug,
            &pr,
            None,
        ))
        .unwrap();

    // Use this process's identity without launching a provider or a watcher.
    let live = rusqlite::params![
        std::process::id(),
        crate::process::os_process::process_started_at(std::process::id())
            .unwrap()
            .unwrap(),
        graph
    ];
    conn.execute(
        "UPDATE run_attempts SET pid=?1,os_started_at=?2 WHERE lf_process_id=?3",
        live,
    )
    .unwrap();
    let assert_running = |state| {
        let snapshot = runtime
            .block_on(super::snapshot::read_task_snapshot(
                &fixture.store,
                fixture.task.clone(),
                |_| false,
            ))
            .unwrap();
        assert_eq!(snapshot.execution.state, state);
        assert_eq!(snapshot.status, TaskState::Moving);
        assert_eq!(
            crate::store::ownership::task_detail_facts(
                &fixture.store.sqlite,
                &[&fixture.task],
                test_merges
            )
            .unwrap()
            .states[&fixture.task.id],
            TaskState::Moving
        );
        assert_eq!(
            snapshot.actions.recommended,
            Some(crate::ops::task_actions::TaskAction::NoAction)
        );
        assert!(snapshot.execution.reason.contains(graph.as_str()));
        let error = super::select_task_run(
            &fixture.store,
            &fixture.task,
            || Ok(super::definitions::DefinitionRoot::Checkout(adopted.path())),
            &Default::default(),
            |_| false,
        )
        .unwrap_err();
        assert!(error.to_string().contains(graph.as_str()), "{error}");
        assert!(fixture
            .store
            .sqlite
            .task_graphs(&fixture.task.id)
            .unwrap()
            .is_empty());
    };
    assert_running(crate::ops::task_execution::TaskExecutionState::Running);
    conn.execute(
        "UPDATE run_attempts SET pid=NULL,os_started_at=NULL WHERE lf_process_id=?1",
        [&graph],
    )
    .unwrap();
    assert_running(crate::ops::task_execution::TaskExecutionState::Unknown);
    // Once the carrier ends, the adopted checkout has no live execution.
    conn.execute(
        "UPDATE run_attempts SET ended_at=started_at,exit_code=130 WHERE lf_process_id=?1",
        [&graph],
    )
    .unwrap();
    let snapshot = runtime
        .block_on(super::snapshot::read_task_snapshot(
            &fixture.store,
            fixture.task.clone(),
            |_| false,
        ))
        .unwrap();
    assert_eq!(
        snapshot.execution.state,
        crate::ops::task_execution::TaskExecutionState::Idle
    );
    assert_eq!(snapshot.status, TaskState::Idle);
    assert!(super::select_task_run(
        &fixture.store,
        &fixture.task,
        || Ok(super::definitions::DefinitionRoot::Checkout(adopted.path())),
        &Default::default(),
        |_| false
    )
    .is_ok());
}

#[test]
fn a_dead_graph_is_history_while_a_live_graph_process_retains_the_checkout() {
    let _ledger = crate::journal::TestLedgerGuard::new();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let fixture = runtime.block_on(task_fixture("WORK-1"));
    let worktree = fixture
        .task
        .worktree
        .as_ref()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let blockers = || {
        crate::ops::task_execution::task_execution_blockers(&fixture.store.sqlite, &fixture.task.id)
            .unwrap()
    };
    fixture.store.sqlite.test_graph(
        "code",
        &worktree,
        &[("implement", Some("failed"))],
        Some("failed"),
    );
    assert!(
        blockers().is_empty(),
        "a Graph whose process exited is history"
    );
    let live = fixture
        .store
        .sqlite
        .test_graph("code", &worktree, &[("implement", None)], None);
    assert!(blockers()
        .iter()
        .any(|reason| reason.contains(live.as_str())));
    let conn = rusqlite::Connection::open(&fixture.database_path).unwrap();
    conn.execute(
        "UPDATE run_attempts SET ended_at=started_at,exit_code=130 WHERE ended_at IS NULL",
        [],
    )
    .unwrap();
    assert!(blockers().is_empty());

    // A reboot proves stale execution exited without settling the Graph.
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    let stale = loopflow_model::id::LfProcessId::new();
    fixture
        .store
        .sqlite
        .record_graph(
            &stale,
            &loopflow_storage::graph::CompiledGraph {
                name: "code".into(),
                steps: vec![],
            },
            None,
            &loopflow_storage::graph_process::ExecutionStart::reserved(now - 100),
            None,
            Some(&worktree),
            None,
            None,
        )
        .unwrap();
    let session = fixture
        .store
        .sqlite
        .test_session("stalled", &crate::session_record::new_artifact_key());
    conn.execute(
        "UPDATE agent_sessions SET cwd=?1,task_id=?3,
            wave_id=(SELECT p.wave_id FROM tasks t LEFT JOIN projects p ON p.id=t.project_id WHERE t.id=?3)
         WHERE id=?2",
        rusqlite::params![
            fixture.task.worktree.as_ref().unwrap().to_str().unwrap(),
            session.id,
            fixture.task.id.as_str()
        ],
    )
    .unwrap();
    fixture
        .store
        .sqlite
        .execute_history(
            "INSERT INTO turns(session_id,provider_thread,provider_turn,started_at)
             VALUES(?1,'thread','turn',?2)",
            rusqlite::params![session.id, now - 100],
        )
        .unwrap();
    crate::process::os_process::set_test_machine_booted_at(Some(now - 200));
    let unresolved = blockers();
    crate::process::os_process::set_test_machine_booted_at(Some(now - 50));
    let after_boot = blockers();
    crate::process::os_process::set_test_machine_booted_at(None);
    // The stalled Session's unanswered turn is history, not execution.
    assert_eq!(unresolved.len(), 1, "{unresolved:?}");
    assert!(unresolved[0].contains(stale.as_str()));
    assert!(after_boot.is_empty(), "{after_boot:?}");
    assert_eq!(
        fixture
            .store
            .sqlite
            .task_graphs(&fixture.task.id)
            .unwrap()
            .len(),
        3
    );
}

async fn task_fixture_at(identifier: &str, repository: std::path::PathBuf) -> TaskFixture {
    // lf records a checkout as Git names it, resolved through symlinks such
    // as macOS's /var -> /private/var.
    let repository = repository.canonicalize().unwrap_or(repository);
    let database = tempfile::tempdir().unwrap();
    let database_path = database.path().join("loopflow.db");
    let store = std::sync::Arc::new(
        crate::store::open_ephemeral_store(&StorageConfig::sqlite(database_path.clone()))
            .await
            .unwrap(),
    );
    let now = time::OffsetDateTime::now_utc();
    let wave = Wave::new(
        loopflow_model::id::WaveId::new(),
        "task-recovery".to_string(),
        repository.display().to_string(),
    );
    let project = Project {
        id: ProjectId::for_wave(wave.id()),

        summary: String::new(),
        status: loopflow_model::plan::ProjectStatus::Started,
        tracker_id: Some(LinearProjectId::new("999bdbdd-c045-41a6-8ffc-a97c4a40b0b3").unwrap()),
        slug: "task-recovery".to_string(),
        name: "Task recovery".to_string(),
        description: "Keep automatic Task recovery bounded.".to_string(),
        tracker_synced_at: Some(now.unix_timestamp()),

        wave_id: wave.id().clone(),
        created_at: now,
        updated_at: now,
    };
    let task = Task {
        parent_task_id: None,
        repository_id: crate::repository::location::ensure_repository(&store.sqlite, wave.repo())
            .unwrap(),
        id: TaskId::new(),

        revision: 0,
        tracker_id: Some(LinearIssueId::new(format!("{identifier}-issue")).unwrap()),
        identifier: identifier.to_string(),
        title: "Task recovery fixture".to_string(),
        description: String::new(),
        tracker_synced_at: Some(now.unix_timestamp()),

        tracker_writeback: loopflow_storage::work::task::LinearWritebackState::Current,
        wave_id: Some(wave.id().clone()),
        project_id: Some(project.id.clone()),
        worktree: Some(repository),
        workspace_slug: "task-recovery-fixture".to_string(),
        branch: "test/task-recovery-fixture".to_string(),
        base_commit: "deadbeef".to_string(),
        parent_pr_id: None,
        created_at: now,
        updated_at: now,
        rank: 0,
        assignee: None,
        due_date: None,
        state: None,
        completed_at: None,
        observation: Observation::NotRequired,
    };
    let pr = TaskPr {
        id: TaskPrId::new(),
        task_id: task.id.clone(),
        sequence: 1,
        slug: task.workspace_slug.clone(),
        branch: format!("test/{}", task.workspace_slug),
        base_commit: "deadbeef".to_string(),
        parent_pr_id: None,
        publication: None,
        merge_commit: None,
        abandoned_at: None,
        ci_observation: None,
        github_observation: None,
        linear_attachment_id: None,
        linear_comment_id: None,
        linear_link_error: None,
        created_at: now,
        updated_at: now,
    };
    store.create_wave(&wave).await.unwrap();
    store.create_project(&project).await.unwrap();
    store.seed_task(&task, &pr).await.unwrap();
    let work = store
        .work_for_child(&ChildRef::Task(task.id.clone()))
        .await
        .unwrap();
    TaskFixture {
        _database: database,
        database_path,
        store,
        task,
        work,
    }
}

#[test]
fn task_checkout_machine_survives_without_lifecycle_reconciliation() {
    let repo = loopflow_test_support::TestRepo::new();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let fixture = runtime.block_on(task_fixture_at("FILES-1", repo.path().to_path_buf()));
    let local = crate::store::machines::local_machine(&fixture.store.sqlite)
        .unwrap()
        .id;
    let remote = loopflow_model::durable::MachineId::new();
    crate::store::machines::add_machine(&fixture.store.sqlite, &remote, "worker", "worker")
        .unwrap();
    let mut pr = runtime
        .block_on(fixture.store.active_task_pr(&fixture.task.id))
        .unwrap()
        .unwrap();
    repo.create_branch(&pr.branch);
    pr.base_commit = super::git_output(repo.path(), &["rev-parse", "HEAD"])
        .unwrap()
        .trim()
        .into();
    rusqlite::Connection::open(&fixture.database_path)
        .unwrap()
        .execute(
            "UPDATE workspaces SET base_commit=?2 WHERE work_id=?1",
            rusqlite::params![fixture.task.id.as_str(), pr.base_commit],
        )
        .unwrap();
    crate::git::scratch::ensure(repo.path()).unwrap();
    repo.create_file("scratch/catalog.md", "project catalog\n");
    std::fs::write(repo.path().join(".lf/scratch/note.md"), "local note\n").unwrap();
    let original_task = runtime
        .block_on(fixture.store.get_task(&fixture.task.id))
        .unwrap()
        .unwrap();
    let connection = rusqlite::Connection::open(&fixture.database_path).unwrap();
    connection
        .execute(
            "INSERT INTO agent_sessions(id,title,title_source,created_at,input_published,cwd,task_id,wave_id)
             VALUES('checkout-session','Retained','human',1,0,?1,?2,?3)",
            rusqlite::params![
                repo.path().to_str().unwrap(),
                fixture.task.id.as_str(),
                fixture.task.wave_id.as_ref().map(|wave| wave.as_str())
            ],
        )
        .unwrap();
    assert_eq!(
        crate::store::task_work::task_work(&fixture.store.sqlite, &fixture.task.id, |_| false)
            .unwrap()
            .sessions
            .len(),
        1
    );
    connection.execute_batch(
            "CREATE TRIGGER no_file_task_update BEFORE UPDATE ON tasks BEGIN SELECT RAISE(FAIL,'file access cannot update Task'); END;
             CREATE TRIGGER no_file_pr_update BEFORE UPDATE ON pull_requests BEGIN SELECT RAISE(FAIL,'file access cannot reconcile PR'); END;"
        ).unwrap();
    crate::ops::linear::LINEAR_TEST_CONTEXT.sync_scope(
        crate::ops::linear::LinearTestContext {
            path: fixture.database_path.clone(),
            store: fixture.store.clone(),
            graphql_url: "http://127.0.0.1:1".into(),
        },
        || {
            let snapshot = super::task_snapshot(&fixture.task, |_| false).unwrap();
            assert_eq!(snapshot.machine_id, Some(local.clone()));
            assert_eq!(snapshot.task_id, fixture.task.id.as_str());
            assert_eq!(snapshot.pr.as_ref().map(|pr| &pr.id), Some(&pr.id));
            let record = fixture
                .store
                .sqlite
                .workspace_at(&repo.path().canonicalize().unwrap())
                .unwrap()
                .unwrap();
            let compact = fixture.task.id.as_str().replace('-', "");
            for issue in [
                "FILES-1",
                fixture.task.id.as_str(),
                &compact[..4],
                &compact[..9],
                fixture.task.tracker_id.as_ref().unwrap().as_str(),
            ] {
                let changes = super::task_changes(issue, "parent", None).unwrap();
                assert_eq!(changes.base_commit, pr.base_commit);
                assert_eq!(changes.scratch, [".lf/scratch/note.md"]);
                let diff = super::task_diff(issue, None, "head", None, None).unwrap();
                assert!(!diff.patch.contains(".lf/scratch/note.md"));
                assert!(diff.patch.contains("scratch/catalog.md"));
            }
            let file = super::task_file(&record, ".lf/scratch/note.md", None, None, false).unwrap();
            assert_eq!(file.content.as_deref(), Some("local note\n"));
            let saved = super::file_save::task_save(
                &record,
                ".lf/scratch/note.md",
                file.revision.as_deref().unwrap(),
                "saved\n",
            )
            .unwrap();
            assert!(saved.published);
            assert_eq!(saved.file.content.as_deref(), Some("saved\n"));
        },
    );
    assert_eq!(
        runtime
            .block_on(fixture.store.get_task(&fixture.task.id))
            .unwrap()
            .unwrap(),
        original_task
    );
    assert_eq!(
        runtime
            .block_on(fixture.store.active_task_pr(&fixture.task.id))
            .unwrap()
            .unwrap(),
        pr
    );
    connection
        .execute_batch("PRAGMA foreign_keys=OFF; DELETE FROM pull_requests; DELETE FROM projects;")
        .unwrap();
    crate::ops::linear::LINEAR_TEST_CONTEXT.sync_scope(
        crate::ops::linear::LinearTestContext {
            path: fixture.database_path.clone(),
            store: fixture.store.clone(),
            graphql_url: "http://127.0.0.1:1".into(),
        },
        || {
            let record = fixture
                .store
                .sqlite
                .workspace_at(&repo.path().canonicalize().unwrap())
                .unwrap()
                .unwrap();
            let file = super::task_file(&record, ".lf/scratch/note.md", None, None, false).unwrap();
            let saved = super::task_save(
                &record,
                ".lf/scratch/note.md",
                file.revision.as_deref().unwrap(),
                "no PR needed\n",
            )
            .unwrap();
            assert!(saved.published);
            assert_eq!(saved.file.content.as_deref(), Some("no PR needed\n"));
            let directory = super::task_files(&record.path, ".lf/scratch", None, false).unwrap();
            assert_eq!(directory.entries[0].path, ".lf/scratch/note.md");
            let changes = super::task_changes("FILES-1", "parent", None).unwrap();
            assert_eq!(changes.base_commit, pr.base_commit);
            assert_eq!(changes.scratch, [".lf/scratch/note.md"]);
            let conflict = super::task_save(
                &record,
                ".lf/scratch/note.md",
                file.revision.as_deref().unwrap(),
                "stale",
            )
            .unwrap();
            assert!(!conflict.published);
            assert_eq!(conflict.file.content, saved.file.content);
        },
    );
}

#[test]
fn task_without_a_local_checkout_never_reads_a_local_path() {
    let repo = loopflow_test_support::TestRepo::new();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let fixture = runtime.block_on(task_fixture_at("LOCATION-1", repo.path().into()));
    std::fs::write(repo.path().join("note.md"), "local file").unwrap();
    let connection = rusqlite::Connection::open(&fixture.database_path).unwrap();
    connection
        .execute(
            "INSERT INTO agent_sessions(id,title,title_source,created_at,input_published,cwd)
             VALUES('unbound','Local conversation','human',1,0,?1),
                   ('bound','Explicit conversation','human',1,0,?1)",
            [repo.path().to_str().unwrap()],
        )
        .unwrap();
    connection
        .execute(
            "UPDATE agent_sessions SET task_id=?1,wave_id=?2 WHERE id='bound'",
            rusqlite::params![
                fixture.task.id.as_str(),
                fixture.task.wave_id.as_ref().unwrap().as_str()
            ],
        )
        .unwrap();
    connection
        .execute(
            "UPDATE workspaces SET ended_at=unixepoch() WHERE work_id=?1",
            [fixture.task.id.as_str()],
        )
        .unwrap();
    crate::ops::linear::LINEAR_TEST_CONTEXT.sync_scope(
        crate::ops::linear::LinearTestContext {
            path: fixture.database_path.clone(),
            store: fixture.store.clone(),
            graphql_url: "http://127.0.0.1:1".into(),
        },
        || {
            let expected = "is not started";
            assert!(fixture
                .store
                .sqlite
                .workspace_at(&repo.path().canonicalize().unwrap())
                .unwrap()
                .is_none());
            assert!(super::task_changes("LOCATION-1", "head", None)
                .unwrap_err()
                .to_string()
                .contains(expected));
            let work =
                crate::store::task_work::task_work(&fixture.store.sqlite, &fixture.task.id, |_| {
                    false
                })
                .unwrap();
            assert_eq!(
                work.sessions
                    .iter()
                    .map(|s| s.id.as_str())
                    .collect::<Vec<_>>(),
                ["bound"]
            );
        },
    );
    assert_eq!(
        std::fs::read_to_string(repo.path().join("note.md")).unwrap(),
        "local file"
    );
}

#[test]
fn task_changes_offer_first_parent_commits_without_merges() {
    let repo = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        super::git_output(repo.path(), args)
            .unwrap()
            .trim()
            .to_string()
    };
    let commit = |file: &str, subject: &str| {
        std::fs::write(repo.path().join(file), subject).unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", subject]);
        git(&["rev-parse", "HEAD"])
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.name", "Test"]);
    git(&["config", "user.email", "test@example.com"]);
    let base = commit("base.txt", "base");
    git(&["checkout", "-qb", "task"]);
    let before = commit("task.txt", "lf implement: before");
    git(&["checkout", "-q", "main"]);
    commit("main.txt", "main moves on");
    git(&["checkout", "-q", "task"]);
    git(&["merge", "-q", "--no-edit", "main"]);
    let merge = git(&["rev-parse", "HEAD"]);
    let after = commit("task.txt", "lf implement: after");
    let id = TaskId::new();
    let changes = super::snapshot::changes_snapshot(super::TaskComparison {
        checkout: super::TaskWorkspace {
            issue_identifier: "TEST-1",
            task_id: &id,
            worktree: repo.path(),
        },
        base_commit: &base,
        head_commit: None,
    })
    .unwrap();
    // Neither the merge nor main's commit is offered; the commit after the
    // merge compares against the merge, so it cannot fold into `before`.
    assert_eq!(
        changes.commits,
        [
            super::TaskCommit {
                sha: before,
                parent: base,
                subject: "lf implement: before".to_string()
            },
            super::TaskCommit {
                sha: after,
                parent: merge,
                subject: "lf implement: after".to_string()
            },
        ]
    );
}

#[test]
fn task_changes_count_each_files_stops_before_any_patch_is_read() {
    let repo = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        super::git_output(repo.path(), args)
            .unwrap()
            .trim()
            .to_string()
    };
    let lines = |numbers: &[&str]| numbers.join("\n") + "\n";
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.name", "Test"]);
    git(&["config", "user.email", "test@example.com"]);
    let file = |name: &str, content: &str| std::fs::write(repo.path().join(name), content).unwrap();
    let ten = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "10"];
    file("edited.txt", &lines(&ten));
    file("with space.txt", &lines(&ten));
    file("old name.txt", &lines(&ten));
    file("removed.txt", &lines(&["a", "b"]));
    git(&["add", "."]);
    git(&["commit", "-qm", "base"]);
    let base = git(&["rev-parse", "HEAD"]);
    // Two runs: the first line, and the last line replaced with one added.
    file(
        "edited.txt",
        &lines(&[
            "one", "2", "3", "4", "5", "6", "7", "8", "9", "ten", "eleven",
        ]),
    );
    file(
        "with space.txt",
        &lines(&["1", "2", "3", "4", "five", "6", "7", "8", "9", "10"]),
    );
    git(&["mv", "old name.txt", "renamed.txt"]);
    git(&["rm", "-q", "removed.txt"]);
    file("binary.bin", "\0\u{1}\u{2}");
    git(&["add", "binary.bin"]);
    file("new.txt", &lines(&["a", "b", "c"]));
    file("empty.txt", "");
    let id = TaskId::new();
    let changes = super::snapshot::changes_snapshot(super::TaskComparison {
        checkout: super::TaskWorkspace {
            issue_identifier: "TEST-1",
            task_id: &id,
            worktree: repo.path(),
        },
        base_commit: &base,
        head_commit: None,
    })
    .unwrap();
    let counts = changes
        .files
        .iter()
        .map(|file| (file.path.as_str(), file.changes))
        .collect::<std::collections::BTreeMap<_, _>>();
    assert_eq!(
        counts,
        std::collections::BTreeMap::from([
            ("binary.bin", 0),
            ("edited.txt", 2),
            ("empty.txt", 0),
            ("new.txt", 1),
            ("removed.txt", 1),
            ("renamed.txt", 0),
            ("with space.txt", 1),
        ])
    );
    // The Diff's patch holds the same stops; Swift parses the checked-in copy.
    let diff = super::snapshot::diff_snapshot(
        super::TaskComparison {
            checkout: super::TaskWorkspace {
                issue_identifier: "TEST-1",
                task_id: &id,
                worktree: repo.path(),
            },
            base_commit: &base,
            head_commit: None,
        },
        None,
    )
    .unwrap();
    let nonzero = counts
        .iter()
        .filter(|(_, count)| **count > 0)
        .map(|(path, count)| (path.to_string(), *count))
        .collect::<std::collections::BTreeMap<_, _>>();
    assert_eq!(
        super::snapshot::count_changes(diff.patch.as_bytes())
            .into_iter()
            .map(|(p, c)| (p, c.stops))
            .collect::<std::collections::BTreeMap<_, _>>(),
        nonzero
    );
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/review/change_counts.patch");
    assert_eq!(
        super::snapshot::count_changes(&std::fs::read(fixture).unwrap())
            .into_iter()
            .map(|(p, c)| (p, c.stops))
            .collect::<std::collections::BTreeMap<_, _>>(),
        nonzero
    );
    let adjacent =
        b"diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n+new\n-old\n+again\n-more\n";
    // A removal right after additions starts a new stop, as the Diff reads it.
    let count = super::snapshot::count_changes(adjacent)["x"];
    let quoted = b"diff --git a/x b/x\n--- \"a/na\\303\\257ve\"\n+++ \"b/na\\303\\257ve\"\n@@ -1 +1 @@\n-old\n+new\n";
    assert_eq!(super::snapshot::count_changes(quoted)["naïve"].stops, 1);
    assert_eq!(count.stops, 3);
    assert_eq!(
        count.lines,
        Some(super::ChangedLines {
            added: 2,
            removed: 2
        })
    );
}

#[test]
fn task_files_compare_net_parent_head_and_revisioned_drafts() {
    let repo = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        super::git_output(repo.path(), args)
            .unwrap()
            .trim()
            .to_string()
    };
    git(&["init", "-q", "-b", "main"]);
    let commit = || {
        git(&[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-qm",
            "fixture",
        ]);
    };
    std::fs::write(repo.path().join("cancelled.txt"), "base\n").unwrap();
    std::fs::write(repo.path().join("old.txt"), "rename me\n").unwrap();
    git(&["add", "."]);
    commit();
    let parent = git(&["rev-parse", "HEAD"]);
    std::fs::write(repo.path().join("cancelled.txt"), "committed\n").unwrap();
    git(&["mv", "old.txt", "new.txt"]);
    git(&["add", "."]);
    commit();
    std::fs::write(repo.path().join("cancelled.txt"), "base\n").unwrap();
    crate::git::scratch::ensure(repo.path()).unwrap();
    std::fs::create_dir_all(repo.path().join(".lf/scratch/nested")).unwrap();
    std::fs::write(
        repo.path().join(".lf/scratch/nested/notes.md"),
        "\u{feff}notes\r\n",
    )
    .unwrap();
    let id = TaskId::new();
    let workspace = super::TaskComparison {
        checkout: super::TaskWorkspace {
            issue_identifier: "TEST-1",
            task_id: &id,
            worktree: repo.path(),
        },
        base_commit: &parent,
        head_commit: None,
    };
    let changes = super::snapshot::changes_snapshot(workspace).unwrap();
    assert!(!changes
        .files
        .iter()
        .any(|file| file.path == "cancelled.txt"));
    let renamed = changes
        .files
        .iter()
        .find(|file| file.path == "new.txt")
        .unwrap();
    assert_eq!(renamed.old_path.as_deref(), Some("old.txt"));
    assert_eq!(changes.scratch, [".lf/scratch/nested/notes.md"]);
    let patch = super::snapshot::diff_snapshot(workspace, Some("new.txt")).unwrap();
    assert!(patch.patch.contains("rename from old.txt"));
    let head = super::resolve_file_base(repo.path(), &parent, "head").unwrap();
    let committed = super::TaskComparison {
        head_commit: Some(&head),
        ..workspace
    };
    let committed_files = super::snapshot::changes_snapshot(committed).unwrap();
    assert_eq!(
        committed_files.commits,
        [super::TaskCommit {
            sha: head.clone(),
            parent: parent.clone(),
            subject: "fixture".to_string()
        }]
    );
    assert!(committed_files
        .files
        .iter()
        .any(|file| file.path == "cancelled.txt"));
    assert!(!committed_files
        .files
        .iter()
        .any(|file| file.untracked || file.staged || file.unstaged));
    let committed_patch = super::snapshot::diff_snapshot(committed, None).unwrap();
    assert!(committed_patch.patch.contains("+committed"));
    assert!(!committed_patch
        .patch
        .contains(".lf/scratch/nested/notes.md"));
    assert_eq!(committed_patch.head_commit.as_deref(), Some(head.as_str()));
    let head_changes = super::snapshot::changes_snapshot(super::TaskComparison {
        base_commit: &head,
        ..workspace
    })
    .unwrap();
    assert!(head_changes
        .files
        .iter()
        .any(|file| file.path == "cancelled.txt"));
    assert!(!head_changes.files.iter().any(|file| file.path == "new.txt"));
    let file =
        super::file_snapshot(workspace.checkout, ".lf/scratch/nested/notes.md", None).unwrap();
    assert_eq!(file.content.as_deref(), Some("\u{feff}notes\r\n"));
    assert_eq!(file.revision.as_ref().unwrap().len(), 64);
    let draft = super::snapshot::draft_snapshot(workspace, "new.txt", "local draft\n").unwrap();
    assert!(draft.patch.contains("--- a/old.txt\n+++ b/new.txt\n"));
    assert!(draft.patch.contains("-rename me"));
    assert!(draft.patch.contains("+local draft"));
    let quoted =
        super::snapshot::draft_snapshot(workspace, "new.txt", "Binary files differ\n").unwrap();
    assert!(!quoted.binary);
    std::fs::write(repo.path().join("new.txt"), "Binary files differ\n").unwrap();
    assert!(
        !super::snapshot::diff_snapshot(workspace, Some("new.txt"))
            .unwrap()
            .binary
    );
    std::fs::write(repo.path().join("new.txt"), "rename me\n").unwrap();
    assert_eq!(
        std::fs::read_to_string(repo.path().join("new.txt")).unwrap(),
        "rename me\n"
    );
    assert_eq!(
        super::file_snapshot(workspace.checkout, "gone", None)
            .unwrap()
            .state,
        super::TaskFileState::Missing
    );
    for (bytes, state) in [
        (vec![0], super::TaskFileState::Binary),
        (vec![255], super::TaskFileState::UnsupportedEncoding),
        (vec![b'a'; 1_000_001], super::TaskFileState::Truncated),
    ] {
        std::fs::write(repo.path().join("edge"), bytes).unwrap();
        let file = super::file_snapshot(workspace.checkout, "edge", None).unwrap();
        assert_eq!(file.state, state);
        assert!(file.content.is_none());
        assert!(file.revision.is_none());
    }
    assert!(super::file_snapshot(workspace.checkout, "../outside", None).is_err());
    #[cfg(unix)]
    {
        let before = super::file_snapshot(workspace.checkout, "new.txt", None).unwrap();
        assert!(before.read_only_reason.is_none());
        std::fs::rename(repo.path().join("new.txt"), repo.path().join("target.txt")).unwrap();
        std::os::unix::fs::symlink("target.txt", repo.path().join("new.txt")).unwrap();
        let after = super::file_snapshot(workspace.checkout, "new.txt", None).unwrap();
        assert_eq!(before.revision, after.revision);
        assert_eq!(before.content, after.content);
        assert!(after.read_only_reason.is_some());
        std::os::unix::fs::symlink("nested", repo.path().join(".lf/scratch/alias")).unwrap();
        let nested =
            super::file_snapshot(workspace.checkout, ".lf/scratch/alias/notes.md", None).unwrap();
        assert_eq!(nested.content, file.content);
        assert!(nested.read_only_reason.is_some());
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("private"), "outside").unwrap();
        std::os::unix::fs::symlink(outside.path(), repo.path().join(".lf/scratch/link")).unwrap();
        assert_eq!(
            crate::git::scratch::paths(repo.path()).unwrap().0,
            [".lf/scratch/nested/notes.md"]
        );
        assert!(
            super::file_snapshot(workspace.checkout, ".lf/scratch/link/private", None).is_err()
        );
    }
}

#[test]
fn task_files_read_committed_versions_and_carry_binary_bytes() {
    use base64::Engine as _;
    let repo = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        super::git_output(repo.path(), args)
            .unwrap()
            .trim()
            .to_string()
    };
    git(&["init", "-q", "-b", "main"]);
    let image = [b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".as_slice(), &[7; 1_500_000]].concat();
    std::fs::write(repo.path().join("notes.md"), "first\n").unwrap();
    std::fs::write(repo.path().join("image.png"), &image).unwrap();
    let page_cap = 256 * 1024;
    let html = "x".repeat(page_cap);
    std::fs::write(repo.path().join("review.html"), &html).unwrap();
    git(&["add", "."]);
    git(&[
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.com",
        "commit",
        "-qm",
        "fixture",
    ]);
    let parent = git(&["rev-parse", "HEAD"]);
    std::fs::write(repo.path().join("notes.md"), "second\n").unwrap();
    std::fs::remove_file(repo.path().join("image.png")).unwrap();
    let id = TaskId::new();
    let workspace = super::TaskWorkspace {
        issue_identifier: "TEST-1",
        task_id: &id,
        worktree: repo.path(),
    };

    let old =
        super::snapshot::committed_file_snapshot(workspace, &parent, "notes.md", None).unwrap();
    assert_eq!(old.content.as_deref(), Some("first\n"));
    assert_eq!(old.state, super::TaskFileState::Text);
    assert_eq!(
        old.read_only_reason.as_deref(),
        Some("A committed version is read-only.")
    );
    let current = super::file_snapshot(workspace, "notes.md", None).unwrap();
    assert_eq!(current.content.as_deref(), Some("second\n"));
    assert!(current.read_only_reason.is_none());

    // A binary file past the 1 MB text limit still carries its bytes, at a commit and on disk.
    let committed =
        super::snapshot::committed_file_snapshot(workspace, &parent, "image.png", None).unwrap();
    assert_eq!(committed.state, super::TaskFileState::Binary);
    assert_eq!(committed.size_bytes, image.len() as u64);
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(committed.data.unwrap())
        .unwrap();
    assert_eq!(decoded, image);
    assert_eq!(
        super::file_snapshot(workspace, "image.png", None)
            .unwrap()
            .state,
        super::TaskFileState::Missing
    );
    std::fs::write(repo.path().join("image.png"), &image).unwrap();
    let on_disk = super::file_snapshot(workspace, "image.png", None).unwrap();
    assert_eq!(on_disk.state, super::TaskFileState::Binary);
    assert_eq!(
        on_disk.data,
        Some(base64::engine::general_purpose::STANDARD.encode(&image))
    );

    for at in [None, Some(parent.as_str())] {
        let read = |path, cap| match at {
            Some(commit) => super::snapshot::committed_file_snapshot(workspace, commit, path, cap),
            None => super::file_snapshot(workspace, path, cap),
        };
        let exact = read("review.html", Some(page_cap)).unwrap();
        assert_eq!(exact.content.as_deref(), Some(html.as_str()));
        for (path, cap, size) in [
            ("review.html", page_cap - 1, page_cap),
            ("image.png", page_cap, image.len()),
        ] {
            let capped = read(path, Some(cap)).unwrap();
            assert_eq!(capped.state, super::TaskFileState::Truncated);
            assert_eq!(capped.size_bytes, size as u64);
            assert!(capped.content.is_none() && capped.data.is_none() && capped.revision.is_none());
        }
    }

    let absent =
        super::snapshot::committed_file_snapshot(workspace, &parent, "new.md", None).unwrap();
    assert_eq!(absent.state, super::TaskFileState::Missing);
    assert!(absent.data.is_none());
    assert!(
        super::snapshot::committed_file_snapshot(workspace, &parent, "../outside", None).is_err()
    );
}

#[tokio::test]
async fn task_workspace_context_covers_committed_staged_unstaged_and_untracked_bytes() {
    let repository = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .current_dir(repository.path())
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    };
    git(&["init", "-q", "-b", "main"]);
    std::fs::write(repository.path().join("tracked.txt"), "base\n").unwrap();
    git(&["add", "tracked.txt"]);
    git(&[
        "-c",
        "user.email=test@loopflow.dev",
        "-c",
        "user.name=Loopflow Test",
        "commit",
        "-q",
        "-m",
        "base",
    ]);
    let base = git(&["rev-parse", "HEAD"]);
    let TaskFixture { mut task, .. } = task_fixture_at(
        "TEST-WORKSPACE",
        std::fs::canonicalize(repository.path()).unwrap(),
    )
    .await;
    task.worktree = Some(std::fs::canonicalize(repository.path()).unwrap());
    task.base_commit = base;

    std::fs::write(repository.path().join("tracked.txt"), "committed\n").unwrap();
    git(&["add", "tracked.txt"]);
    git(&[
        "-c",
        "user.email=test@loopflow.dev",
        "-c",
        "user.name=Loopflow Test",
        "commit",
        "-q",
        "-m",
        "committed",
    ]);
    std::fs::write(repository.path().join("staged.txt"), "staged bytes\n").unwrap();
    git(&["add", "staged.txt"]);
    std::fs::write(repository.path().join("tracked.txt"), "unstaged bytes\n").unwrap();
    std::fs::write(repository.path().join("untracked.txt"), "untracked bytes\n").unwrap();

    let context = super::task_workspace_context(&task).unwrap();

    for expected in [
        "\"tracked.txt\": committed, unstaged",
        "\"staged.txt\": staged",
        "\"untracked.txt\": untracked",
        "unstaged bytes",
        "staged bytes",
        "untracked bytes",
    ] {
        assert!(context.contains(expected), "missing {expected:?}");
    }

    // A large branch keeps every path and state without filling the goal
    // budget with per-file hashes, nulls and repeated JSON field names.
    for index in 0..300 {
        std::fs::write(repository.path().join(format!("file-{index:03}.bin")), [0]).unwrap();
    }
    let unusual = "quoted\"\npath.bin";
    std::fs::write(repository.path().join(unusual), [0]).unwrap();
    let context = super::task_workspace_context(&task).unwrap();
    for index in 0..300 {
        assert!(context.contains(&format!("\"file-{index:03}.bin\": untracked")));
    }
    assert!(context.contains(&format!(
        "{}: untracked",
        serde_json::to_string(unusual).unwrap()
    )));
    assert!(context.contains("Patch omitted"));
    assert!(!context.contains("content_sha256"));
    assert!(crate::prompt::count_tokens(&context) < 5_000);

    // A stale comparison must not prevent an agent from recovering saved work.
    task.base_commit = "0000000000000000000000000000000000000001".into();
    let recovery = super::task_workspace_context(&task).unwrap();
    assert!(recovery.contains("comparison base"));
    assert!(recovery.contains("unavailable"));
    assert_eq!(
        std::fs::read_to_string(repository.path().join("tracked.txt")).unwrap(),
        "unstaged bytes\n"
    );
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // the guard serializes process-wide capture environment
async fn parent_run_cannot_override_task_worktree_resolution() {
    let _lock = crate::journal::test_env_lock();
    let _environment = EnvRestore::capture(&[crate::session_record::CAPTURE_KEY_ENV, "LF_RUN_DIR"]);
    let repository = loopflow_test_support::TestRepo::new();
    repository.create_branch("test/task-recovery-fixture");
    repository.push_new_branch("test/task-recovery-fixture");
    let TaskFixture { store, task, .. } =
        task_fixture_at("TEST-PARENT", repository.path().to_path_buf()).await;
    let parent_run_id = crate::session_record::new_artifact_key();
    std::env::set_var(
        crate::session_record::CAPTURE_KEY_ENV,
        parent_run_id.as_str(),
    );
    std::env::remove_var("LF_RUN_DIR");

    let resolved = super::checkout_owner(&store, task.worktree.as_ref().unwrap())
        .await
        .unwrap()
        .unwrap();

    assert_eq!(resolved.id, task.id);
}

#[tokio::test]
async fn checkout_resolution_reads_only_this_machines_checkouts() {
    let repo = loopflow_test_support::TestRepo::new();
    let fixture = task_fixture_at("LOCATION-1", repo.path().canonicalize().unwrap()).await;
    let resolved = super::checkout_owner(&fixture.store, repo.path())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(resolved.id, fixture.task.id);
    let conn = rusqlite::Connection::open(&fixture.database_path).unwrap();
    conn.execute(
        "UPDATE workspaces SET ended_at=unixepoch() WHERE work_id=?1",
        [fixture.task.id.as_str()],
    )
    .unwrap();
    assert!(super::checkout_owner(&fixture.store, repo.path())
        .await
        .unwrap()
        .is_none());
}

#[tokio::test(start_paused = true)]
async fn waited_landing_survives_pending_and_repair_then_completes_requested_task() {
    let ledger = crate::journal::TestLedgerGuard::new();
    let restore = EnvRestore::capture(&["PATH"]);
    let repository = loopflow_test_support::TestRepo::new();
    let fixture = task_fixture_at("LOO-503", repository.path().canonicalize().unwrap()).await;
    ledger.set_db_path(fixture.database_path.clone());
    let store = &fixture.store;
    let task = &fixture.task;
    repository.create_branch(&task.branch);
    assert!(std::process::Command::new("git")
        .args([
            "config",
            &format!("url.{}.insteadOf", repository.bare_path().display()),
            "https://github.com/loopflowstudio/loopflow.git",
        ])
        .current_dir(repository.path())
        .status()
        .unwrap()
        .success());
    assert!(std::process::Command::new("git")
        .args([
            "remote",
            "set-url",
            "origin",
            "https://github.com/loopflowstudio/loopflow.git"
        ])
        .current_dir(repository.path())
        .status()
        .unwrap()
        .success());

    // Task settlement independently reads GitHub. No test writes a merged
    // PR or completed Task into the database.
    let github = ledger.home().join("github.json");
    std::fs::write(&github, "{}").unwrap();
    let gh = ledger.home().join("gh");
    std::fs::write(
        &gh,
        format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then exit 0; fi\ncat '{}'\n",
            github.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::env::set_var(
        "PATH",
        format!(
            "{}:{}",
            ledger.home().display(),
            std::env::var("PATH").unwrap()
        ),
    );

    let now = time::OffsetDateTime::now_utc();
    let mut pr = store.active_task_pr(&task.id).await.unwrap().unwrap();
    pr.publication = Some(PrPublication {
        requested_at: now,
        presentation: Some(PrPresentation {
            title: "Wait through repair".into(),
            body: "Complete only after verified delivery.".into(),
            head_sha: "original".into(),
        }),
        github: Some(GithubPr {
            number: 503,
            url: "https://github.com/loopflowstudio/loopflow/pull/503".into(),
            head_sha: Some("original".into()),
        }),
        merge: Some(PrMergeRequest {
            mode: PrMergeMode::Auto,
            requested_at: now,
            head_sha: "original".into(),
        }),
    });
    store.update_task_pr(&pr).await.unwrap();
    store
        .sqlite
        .request_task_completion(&task.id, Some("Accepted delivery"))
        .unwrap();
    let landing = PrLanding::new(
        NewPrLanding {
            repo: "loopflowstudio/loopflow".into(),
            pr_number: 503,
            worktree: task.worktree.clone().unwrap(),
            branch: task.branch.clone(),
            task_id: Some(task.id.clone()),
            workspace_id: None,
            requested_head_sha: "original".into(),
        },
        now,
    )
    .unwrap();
    let landing = store
        .start_or_join_pr_landing(&landing, None)
        .await
        .unwrap();

    let phase = Arc::new(AtomicUsize::new(0));
    let (observed, mut observations) = tokio::sync::mpsc::unbounded_channel();
    let observe: crate::ops::pr_landing::ObservePr = {
        let phase = phase.clone();
        Arc::new(move |_| {
            let phase = phase.load(Ordering::SeqCst);
            observed.send(phase).unwrap();
            Ok(match phase {
                0 => LandingObservation::Pending {
                    head_sha: "original".into(),
                },
                1 => LandingObservation::Failing {
                    head_sha: "original".into(),
                    failing_checks: vec![loopflow_storage::work::task::CiCheck {
                        name: "rust".into(),
                        url: None,
                    }],
                },
                2 => LandingObservation::Pending {
                    head_sha: "repaired".into(),
                },
                _ => LandingObservation::Merged {
                    head_sha: "repaired".into(),
                    merge_commit: "merge".into(),
                },
            })
        })
    };
    let repairs = Arc::new(AtomicUsize::new(0));
    let (started, running) = tokio::sync::oneshot::channel();
    let (release, held) = std::sync::mpsc::channel();
    let repair: crate::ops::pr_landing::RepairCi = {
        let started = Mutex::new(Some(started));
        let held = Mutex::new(held);
        let repairs = repairs.clone();
        let store = store.clone();
        let phase = phase.clone();
        Arc::new(move |_, landing, _, _| {
            repairs.fetch_add(1, Ordering::SeqCst);
            started.lock().unwrap().take().unwrap().send(()).unwrap();
            held.lock().unwrap().recv().map_err(super::task_error)?;
            // Model the repair provider's publication through the same
            // persisted head/request boundary used by arm.
            let mut pr = store
                .sqlite
                .active_task_pr(landing.task_id.as_ref().unwrap())
                .unwrap()
                .unwrap();
            let publication = pr.publication.as_mut().unwrap();
            publication.presentation.as_mut().unwrap().head_sha = "repaired".into();
            publication.github.as_mut().unwrap().head_sha = Some("repaired".into());
            publication.merge.as_mut().unwrap().head_sha = "repaired".into();
            store.sqlite.update_task_pr(&pr).unwrap();
            let mut requested = landing.clone();
            requested.requested_head_sha = "repaired".into();
            store
                .sqlite
                .start_or_join_pr_landing(&requested, Some(&landing.id))
                .unwrap();
            phase.store(2, Ordering::SeqCst);
            Ok(())
        })
    };
    let mut waiter = tokio::spawn({
        let store = store.clone();
        let id = landing.id.clone();
        let observe = observe.clone();
        let repair = repair.clone();
        async move { wait_for_landing(&store, &id, LandingIo::scripted(observe, repair)).await }
    });

    assert_eq!(
        tokio::select! {
            observation = observations.recv() => observation,
            result = &mut waiter => panic!("waiter stopped before pending observation: {result:?}"),
        },
        Some(0)
    );
    tokio::time::advance(Duration::from_secs(24 * 60 * 60)).await;
    assert_eq!(
        tokio::select! {
            observation = observations.recv() => observation,
            result = &mut waiter => panic!("waiter stopped during pending CI: {result:?}"),
        },
        Some(0)
    );
    assert!(!waiter.is_finished());
    assert_eq!(repairs.load(Ordering::SeqCst), 0);
    assert!(store
        .ci_incidents_since(time::OffsetDateTime::UNIX_EPOCH, None, None)
        .await
        .unwrap()
        .is_empty());
    assert_ne!(store.task_state(&task.id).await.unwrap(), TaskState::Done);

    phase.store(1, Ordering::SeqCst);
    tokio::select! {
        result = running => result.unwrap(),
        result = &mut waiter => panic!("waiter stopped before repair: {result:?}"),
    }
    tokio::time::advance(Duration::from_secs(24 * 60 * 60)).await;
    assert!(!waiter.is_finished());
    let repairing = store.get_pr_landing(&landing.id).await.unwrap().unwrap();
    assert_eq!(repairing.state, PrLandingState::Repairing);
    let competing = reconcile_pr_landing(
        store.clone(),
        repairing.clone(),
        LandingIo::scripted(observe, repair),
    )
    .await
    .unwrap();
    assert_eq!(
        competing, repairing,
        "the competing observer cannot claim the landing"
    );
    assert_eq!(repairs.load(Ordering::SeqCst), 1);
    release.send(()).unwrap();
    loop {
        let observation = tokio::select! {
            observation = observations.recv() => observation,
            result = &mut waiter => panic!("waiter stopped before observing publication: {result:?}"),
        };
        match observation {
            Some(2) => break,
            Some(_) => {}
            None => panic!("waiter stopped before observing the repaired head"),
        }
    }
    assert!(!waiter.is_finished());
    assert_ne!(store.task_state(&task.id).await.unwrap(), TaskState::Done);
    let pr = store.active_task_pr(&task.id).await.unwrap().unwrap();
    assert_eq!(pr.head_sha(), Some("repaired"));
    assert_eq!(pr.merge_request().unwrap().head_sha, "repaired");

    std::fs::write(&github, r#"{"merged":true,"state":"closed","draft":false,"merge_commit_sha":"merge","merged_at":"2026-10-17T00:00:00Z","number":503,"html_url":"https://github.com/loopflowstudio/loopflow/pull/503","head":{"sha":"repaired"}}"#).unwrap();
    phase.store(3, Ordering::SeqCst);
    waiter.await.unwrap().unwrap();
    assert_eq!(store.task_state(&task.id).await.unwrap(), TaskState::Done);
    let saved = store.get_pr_landing(&landing.id).await.unwrap().unwrap();
    assert_eq!(saved.state, PrLandingState::Merged);
    assert_eq!(saved.requested_head_sha, "repaired");
    assert_eq!(saved.observed_head_sha, "repaired");
    assert_eq!(saved.merge_commit.as_deref(), Some("merge"));
    let incidents = store
        .ci_incidents_since(time::OffsetDateTime::UNIX_EPOCH, None, None)
        .await
        .unwrap();
    assert_eq!(incidents.len(), 1);
    assert_eq!(incidents[0].incident.failure_set, ["rust"]);
    assert!(incidents[0].incident.merged_at.is_some());
    assert_eq!(repairs.load(Ordering::SeqCst), 1);
    drop(restore);
}

#[tokio::test]
async fn watched_landing_completes_task_only_from_merged_pr_evidence() {
    let repository = loopflow_test_support::TestRepo::new();
    let TaskFixture {
        _database,
        store,
        mut task,
        work,
        database_path,
        ..
    } = task_fixture_at("LOO-248", repository.path().canonicalize().unwrap()).await;
    let now = time::OffsetDateTime::now_utc();
    let mut pr = store.active_task_pr(&task.id).await.unwrap().unwrap();
    pr.branch = "HEAD".to_string();
    rusqlite::Connection::open(database_path)
        .unwrap()
        .execute(
            "UPDATE workspaces SET branch=?2 WHERE work_id=?1",
            rusqlite::params![task.id.as_str(), pr.branch],
        )
        .unwrap();
    let landed_head = crate::git::rev_parse(task.worktree.as_ref().unwrap(), "HEAD").unwrap();
    pr.publication = Some(PrPublication {
        requested_at: now,
        presentation: Some(PrPresentation {
            title: "Watch the landing".to_string(),
            body: "Finish only after GitHub confirms merge.".to_string(),
            head_sha: landed_head.clone(),
        }),
        github: Some(GithubPr {
            number: 248,
            url: "https://github.com/loopflowstudio/loopflow/pull/248".to_string(),
            head_sha: Some(landed_head.clone()),
        }),
        merge: Some(PrMergeRequest {
            mode: PrMergeMode::Auto,
            requested_at: now,
            head_sha: landed_head.clone(),
        }),
    });
    store.update_task_pr(&pr).await.unwrap();
    let landing = loopflow_storage::pr_landing::PrLanding::new(
        loopflow_storage::pr_landing::NewPrLanding {
            repo: "loopflowstudio/loopflow".to_string(),
            pr_number: 248,
            worktree: task.worktree.as_ref().unwrap().clone(),
            branch: pr.branch.clone(),
            task_id: Some(task.id.clone()),
            workspace_id: None,
            requested_head_sha: landed_head.clone(),
        },
        now,
    )
    .unwrap();

    assert_eq!(store.work_status(&work).await.unwrap(), WorkStatus::Ready);
    let error = apply_merged_task_landing(&store, &mut task, &pr, &landing)
        .await
        .expect_err("an armed but unmerged PR cannot complete the Task");
    assert!(error.to_string().contains("did not confirm"));
    assert_eq!(store.work_status(&work).await.unwrap(), WorkStatus::Ready);

    pr.merge_commit = Some(landed_head);
    store.settle_task_pr(&pr).await.unwrap();
    let follow_up = loopflow_storage::work::task::TaskFollowUp {
        outcome: "Installed latency meets budget".into(),
        evidence: "20 samples below 1s p95".into(),
        check_at: now.unix_timestamp() - 1,
    };
    store
        .append_task_event(
            &task.id,
            &TaskEventKind::FollowUp {
                remaining: Some(follow_up.clone()),
                reason: "Accepted production check".into(),
            },
        )
        .await
        .unwrap();
    for _ in 0..2 {
        apply_merged_task_landing(&store, &mut task, &pr, &landing)
            .await
            .unwrap();
        assert_eq!(store.work_status(&work).await.unwrap(), WorkStatus::Ready);
        assert!(super::task_completion_refusal(&store, &task)
            .await
            .unwrap()
            .is_none());
        assert!(store.task_events_after(&task.id, 0).await.unwrap().iter().any(|event|
                matches!(&event.kind, TaskEventKind::FollowUp { remaining: Some(saved), .. } if saved == &follow_up)
            ));
    }
    apply_merged_task_landing(&store, &mut task, &pr, &landing)
        .await
        .unwrap();
    assert_eq!(store.work_status(&work).await.unwrap(), WorkStatus::Ready);
    store
        .sqlite
        .request_task_completion(&task.id, Some("Accepted outcome complete"))
        .unwrap();
    apply_merged_task_landing(&store, &mut task, &pr, &landing)
        .await
        .unwrap();
    assert_eq!(store.work_status(&work).await.unwrap(), WorkStatus::Done);
    apply_merged_task_landing(&store, &mut task, &pr, &landing)
        .await
        .unwrap();
    assert_eq!(store.work_status(&work).await.unwrap(), WorkStatus::Done);

    let current = store.active_task_pr(&task.id).await.unwrap().unwrap();
    let task = store.get_task(&task.id).await.unwrap().unwrap();
    let mut next = super::delivery::next_task_pr(&store, &task).unwrap();
    next.branch = "wrong-placement".into();
    assert!(store.insert_task_pr(&next).await.is_err());
    assert_eq!(store.active_task_pr(&task.id).await.unwrap(), Some(current));
    assert_eq!(store.work_status(&work).await.unwrap(), WorkStatus::Done);

    next.branch = task.branch.clone();
    store.insert_task_pr(&next).await.unwrap();
    // A new PR respects completion; only an explicit reopen uncompletes.
    assert_eq!(store.work_status(&work).await.unwrap(), WorkStatus::Done);
    store
        .sqlite
        .reopen_task(&task.id, Some("New delivery"))
        .unwrap();
    store
        .sqlite
        .request_task_completion(&task.id, Some("New delivery"))
        .unwrap();
    super::settle_task_landing(&store, &landing).await.unwrap();
    assert_eq!(store.work_status(&work).await.unwrap(), WorkStatus::Ready);
    assert_eq!(
        store.active_task_pr(&task.id).await.unwrap().unwrap().id,
        next.id
    );
    assert!(store
        .sqlite
        .task_completion_pending(&task.id)
        .unwrap()
        .is_some());
}

#[test]
fn deleted_task_status_requires_explicit_history_lookup() {
    const CHILD: &str = "LOOPFLOW_DELETED_STATUS_CHILD";
    if let Some(home) = std::env::var_os(CHILD) {
        std::env::set_var("LF_HOME", home);
        let path =
            std::path::PathBuf::from(std::env::var_os("LF_HOME").unwrap()).join("loopflow.db");
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let store = std::sync::Arc::new(
            runtime
                .block_on(crate::store::open_ephemeral_store(&StorageConfig::sqlite(
                    path.clone(),
                )))
                .unwrap(),
        );
        // Install fault injection after schema validation opens the fixture.
        let connection = rusqlite::Connection::open(&path).unwrap();
        connection.execute_batch(
            "CREATE TRIGGER no_history_task_update BEFORE UPDATE ON tasks BEGIN SELECT RAISE(FAIL,'historical Task must remain read-only'); END;
             CREATE TRIGGER no_history_pr_update BEFORE UPDATE ON pull_requests BEGIN SELECT RAISE(FAIL,'historical PR must remain read-only'); END;
             CREATE TRIGGER no_history_event BEFORE INSERT ON task_events BEGIN SELECT RAISE(FAIL,'historical Task must not gain events'); END;"
        ).unwrap();
        crate::ops::linear::LINEAR_TEST_CONTEXT.sync_scope(
            crate::ops::linear::LinearTestContext {
                path,
                store,
                graphql_url: "http://127.0.0.1:1".into(),
            },
            || {
                let repo = std::env::current_dir().unwrap();
                let error = super::task_status(&repo, None, |_| false).unwrap_err();
                assert!(error.to_string().contains("Work was deleted"), "{error}");
                let status = super::task_status(&repo, Some("HISTORY-1"), |_| false).unwrap();
                let snapshot = status.execution.as_ref().unwrap();
                assert_eq!(
                    super::task_status(&repo, Some(&snapshot.task_id), |_| false).unwrap(),
                    status
                );
                assert_eq!(
                    super::task_status(&repo, Some(&snapshot.task_id), |_| false).unwrap(),
                    status
                );
                assert_eq!(snapshot.status, TaskState::Done);
                assert_eq!(
                    snapshot.actions.recommended,
                    Some(crate::ops::task_actions::TaskAction::NoAction)
                );
            },
        );
        return;
    }

    let repo = loopflow_test_support::TestRepo::new();
    repo.create_branch("test/task-recovery-fixture");
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let fixture = runtime.block_on(task_fixture_at("HISTORY-1", repo.path().to_path_buf()));
    let connection = rusqlite::Connection::open(&fixture.database_path).unwrap();
    // Seed a completed historical outcome and positive removal evidence.
    // This is a reader proof, not a provider-deletion fixture.
    connection
        .execute(
            "UPDATE tasks SET planning_state='completed' WHERE id=?1",
            [fixture.task.id.as_str()],
        )
        .unwrap();
    connection
        .execute(
            "UPDATE tasks SET planning_deleted_at=456 WHERE id=?1",
            [fixture.task.id.as_str()],
        )
        .unwrap();
    let pr = runtime
        .block_on(fixture.store.active_task_pr(&fixture.task.id))
        .unwrap();
    let events = runtime
        .block_on(fixture.store.task_events_after(&fixture.task.id, 0))
        .unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "ops::task::tests::deleted_task_status_requires_explicit_history_lookup",
            "--test-threads=1",
        ])
        .env_clear()
        .envs(std::env::vars().filter(|(name, _)| !name.starts_with("LF_")))
        .env(CHILD, fixture._database.path())
        .env("LF_HOME", fixture._database.path())
        .current_dir(repo.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        runtime
            .block_on(fixture.store.active_task_pr(&fixture.task.id))
            .unwrap(),
        pr
    );
    assert_eq!(
        runtime
            .block_on(fixture.store.task_events_after(&fixture.task.id, 0))
            .unwrap(),
        events
    );
    assert_eq!(
        connection
            .query_row(
                "SELECT planning_state IS 'completed' FROM tasks WHERE id=?1",
                [fixture.task.id.as_str()],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
}

#[test]
fn piped_report_supplies_title_and_preserves_full_description() {
    let report = "\n  lf wave status rejects stored timestamp  \n\nstack trace\nmore evidence\n";
    let input = resolve_task_create_input(None, Some(report)).expect("resolve piped report");

    assert_eq!(input.title, "lf wave status rejects stored timestamp");
    assert_eq!(
        input.report,
        "lf wave status rejects stored timestamp  \n\nstack trace\nmore evidence"
    );
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // Serializes identity configuration used during publication.
async fn steering_publication_resolves_empty_participant_from_config_or_git() {
    let _lock = crate::journal::test_env_lock();
    let _restore = EnvRestore::capture(&[
        "LF_HOME",
        "LF_USER_NAME",
        "LF_AGENT_CALLER",
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_KEY_0",
        "GIT_CONFIG_VALUE_0",
    ]);
    // A person's steer: no agent Session runs this publication.
    std::env::remove_var("LF_AGENT_CALLER");
    let repo = loopflow_test_support::TestRepo::new();
    let fixture = task_fixture_at("FIX-STEER", repo.path().canonicalize().unwrap()).await;
    std::env::set_var("LF_HOME", fixture._database.path());
    std::env::set_var("GIT_CONFIG_COUNT", "1");
    std::env::set_var("GIT_CONFIG_KEY_0", "user.name");
    std::env::set_var("GIT_CONFIG_VALUE_0", "Git Person");
    for (configured, participant, expected) in [
        (Some("Configured Person"), "", "Configured Person"),
        (None, "  ", "Git Person"),
        (Some("Configured Person"), "Caller", "Caller"),
    ] {
        std::env::set_var("LF_USER_NAME", participant);
        let config = configured
            .map(|name| format!("user:\n  name: {name}\n"))
            .unwrap_or_default();
        std::fs::write(fixture._database.path().join("config.yaml"), config).unwrap();
        let id =
            super::append_task_comment(&fixture.store, &fixture.task, "Keep going", true).unwrap();
        let comments = fixture
            .store
            .task_comments(&fixture.task.id)
            .unwrap()
            .comments;
        let body = &comments
            .iter()
            .find(|comment| comment.id == id)
            .unwrap()
            .body;
        assert!(body.contains("Keep going"));
        assert!(body.contains("<!-- loopflow-steer:"));
        assert!(
            body.contains(&format!("<!-- loopflow-requester:\"{expected}\" -->")),
            "{body}"
        );
        assert_eq!(
            loopflow_model::comment::comment_requester(body, Some("Publisher")),
            Some(expected.to_string())
        );
    }
}

#[tokio::test]
async fn stacking_is_idempotent_and_preserves_history() {
    let _ledger = crate::journal::TestLedgerGuard::new();
    let repo = loopflow_test_support::TestRepo::new();
    let fixture = task_fixture_at("STACK-1", repo.path().canonicalize().unwrap()).await;
    let store = &fixture.store;
    let child = store
        .active_task_pr(&fixture.task.id)
        .await
        .unwrap()
        .unwrap();
    let mut parent_task = fixture.task.clone();
    parent_task.id = TaskId::new();
    parent_task.tracker_id = Some(LinearIssueId::new("stack-parent-issue").unwrap());
    parent_task.identifier = "STACK-2".into();
    parent_task.worktree = Some(repo.path().join("parent"));
    parent_task.workspace_slug = "stack-parent".into();
    let mut parent = child.clone();
    parent.id = TaskPrId::new();
    parent.task_id = parent_task.id.clone();
    parent_task.branch = "test/stack-parent".into();
    parent.branch = parent_task.branch.clone();
    parent.slug = "stack-parent".into();
    store.seed_task(&parent_task, &parent).await.unwrap();
    parent.publication = Some(PrPublication {
        requested_at: parent.created_at,
        presentation: None,
        github: Some(GithubPr {
            number: 42,
            url: "https://github.com/fixture/repo/pull/42".into(),
            head_sha: None,
        }),
        merge: None,
    });
    store.update_task_pr(&parent).await.unwrap();
    let events = store.task_events_after(&fixture.task.id, 0).await.unwrap();
    store
        .stack_task_placement(&fixture.task, &parent.id, &fixture.task.base_commit)
        .await
        .unwrap();
    store
        .stack_task_placement(&fixture.task, &parent.id, &fixture.task.base_commit)
        .await
        .unwrap();
    assert_eq!(
        store.task_events_after(&fixture.task.id, 0).await.unwrap(),
        events
    );
    // Both self-parenting and a reverse edge preserve the accepted dependency.
    assert!(store
        .stack_task_placement(&parent_task, &parent.id, &parent_task.base_commit)
        .await
        .is_err());
    let mut published_child = store
        .active_task_pr(&fixture.task.id)
        .await
        .unwrap()
        .unwrap();
    published_child.publication = parent.publication.clone();
    store.update_task_pr(&published_child).await.unwrap();
    assert!(store
        .stack_task_placement(&parent_task, &child.id, &parent_task.base_commit)
        .await
        .unwrap_err()
        .to_string()
        .contains("cycle"));
    assert_eq!(
        store.get_task_pr(&parent.id).await.unwrap(),
        Some(parent.clone())
    );
    assert_eq!(
        store.get_task_pr(&child.id).await.unwrap(),
        Some(published_child)
    );

    let current = store.get_task(&fixture.task.id).await.unwrap().unwrap();
    let mut next_task = parent_task.clone();
    next_task.id = TaskId::new();
    next_task.identifier = "STACK-3".into();
    next_task.tracker_id = None;
    next_task.branch = "test/next-parent".into();
    next_task.workspace_slug = "next-parent".into();
    next_task.worktree = Some(repo.path().join("next-parent"));
    let mut next = store.get_task_pr(&parent.id).await.unwrap().unwrap();
    next.id = TaskPrId::new();
    next.task_id = next_task.id.clone();
    next.branch = next_task.branch.clone();
    next.slug = next_task.workspace_slug.clone();
    store.seed_task(&next_task, &next).await.unwrap();
    let selected = super::select_stack_parent(store, &current, "STACK-3")
        .await
        .unwrap()
        .pr
        .expect("STACK-3 has a PR record");
    store
        .stack_task_placement(&current, &selected.id, "new-parent-fork")
        .await
        .unwrap();
    let placement = store.get_task(&current.id).await.unwrap().unwrap();
    assert_eq!(placement.base_commit, "new-parent-fork");
    assert_eq!(placement.parent_pr_id, Some(selected.id));
    let moved = store.get_task_pr(&child.id).await.unwrap().unwrap();
    assert_eq!(moved.parent_pr_id, Some(next.id));
    assert_eq!(moved.base_commit, "new-parent-fork");
    assert_eq!(moved.id, child.id);
    assert_eq!(
        store.task_events_after(&fixture.task.id, 0).await.unwrap(),
        events
    );
    assert!(store
        .stack_task_placement(&current, &parent.id, &current.base_commit)
        .await
        .is_err());
}

#[tokio::test]
async fn stacking_retry_keeps_a_merged_parent_without_republishing_its_branch() {
    let repo = loopflow_test_support::TestRepo::new();
    let parent = task_fixture_at("FIX-1", repo.path().canonicalize().unwrap()).await;
    let mut pr = parent
        .store
        .active_task_pr(&parent.task.id)
        .await
        .unwrap()
        .unwrap();
    pr.publication = Some(PrPublication {
        requested_at: pr.created_at,
        presentation: None,
        github: Some(GithubPr {
            number: 42,
            url: "https://github.com/fixture/repo/pull/42".into(),
            head_sha: None,
        }),
        merge: None,
    });
    pr.merge_commit = Some(repo.head_sha());
    parent.store.update_task_pr(&pr).await.unwrap();
    let child = Task {
        id: TaskId::new(),
        parent_pr_id: Some(pr.id.clone()),
        ..parent.task.clone()
    };

    // Cleanup can leave the branch locally or delete it entirely.
    for local_branch in [false, true] {
        if local_branch {
            repo.create_branch(&pr.branch);
        }
        let (selected, label, note) =
            super::record_stack_parent(&parent.store, repo.path(), &child, "FIX-1")
                .await
                .unwrap();
        assert_eq!(selected, pr);
        assert_eq!(label, "FIX-1");
        assert_eq!(note, None);
        assert!(
            !super::ref_exists(repo.bare_path(), &format!("refs/heads/{}", pr.branch)).unwrap()
        );
    }
}

#[tokio::test]
async fn task_placement_accepts_shared_worktree_names() {
    let repo = loopflow_test_support::TestRepo::new();
    let fixture = task_fixture_at("FIX-2", repo.path().to_path_buf()).await;
    for (name, expected) in [
        ("fix", "fix"),
        ("Fix Workspace", "fix-workspace"),
        ("one-two-three-four-five-six", "one-two-three-four-five-six"),
    ] {
        let (plan, slug) = super::plan_task_placement(
            &fixture.store.sqlite,
            repo.path(),
            &fixture.task,
            None,
            &super::TaskProcessOptions {
                name: Some(name.into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(slug, expected);
        assert!(plan.worktree_path.ends_with(expected));
        assert!(!plan.worktree_path.exists());
    }
}

#[tokio::test]
async fn task_preparation_rejects_invalid_inputs_before_allocating_placement() {
    let repo = loopflow_test_support::TestRepo::new();
    let fixture = task_fixture_at("FIX-2", repo.path().to_path_buf()).await;
    for (options, message) in [
        (
            super::TaskProcessOptions {
                name: Some("bad.name".into()),
                ..Default::default()
            },
            "flat worktree name",
        ),
        (
            super::TaskProcessOptions {
                directive: Some("  ".into()),
                ..Default::default()
            },
            "directive cannot be empty",
        ),
    ] {
        let error = super::prepare_task_placement(
            &fixture.store,
            repo.path(),
            &fixture.task,
            None,
            &options,
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains(message), "{error}");
    }
    assert_eq!(
        crate::git::worktrees::list_porcelain(repo.path())
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn task_preparation_preserves_occupied_placement_and_resolves_base_without_creating() {
    let repo = loopflow_test_support::TestRepo::new();
    let fixture = task_fixture_at("FIX-2", repo.path().to_path_buf()).await;
    let options = super::TaskProcessOptions {
        name: Some("existing-task".into()),
        ..Default::default()
    };
    let planned =
        super::prepare_task_placement(&fixture.store, repo.path(), &fixture.task, None, &options)
            .await
            .unwrap();
    assert_eq!(planned.plan.base_ref, repo.head_sha());
    assert!(!planned.plan.worktree_path.exists());
    std::fs::create_dir_all(&planned.plan.worktree_path).unwrap();
    let authored = planned.plan.worktree_path.join("authored.txt");
    std::fs::write(&authored, "retain these bytes").unwrap();
    let result =
        super::prepare_task_placement(&fixture.store, repo.path(), &fixture.task, None, &options)
            .await;
    assert!(result.unwrap_err().to_string().contains("already exists"));
    assert_eq!(
        std::fs::read_to_string(&authored).unwrap(),
        "retain these bytes"
    );
    std::fs::remove_dir_all(planned.plan.worktree_path).unwrap();
}

#[tokio::test]
async fn task_checkout_pins_upstream_without_requiring_clean_canonical_main() {
    let repo = loopflow_test_support::TestRepo::new();
    let fixture = task_fixture_at("FIX-2", repo.path().to_path_buf()).await;
    let upstream = repo.head_sha();
    repo.create_file("local.txt", "unpublished main work");
    repo.stage_all();
    repo.commit("Local main work");
    repo.create_branch("local-feature");
    repo.create_file("dirty.txt", "uncommitted work");
    let prepared = super::prepare_task_placement(
        &fixture.store,
        repo.path(),
        &fixture.task,
        None,
        &super::TaskProcessOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(prepared.plan.base_ref, upstream);
    assert_eq!(
        crate::git::current_branch(repo.path()).unwrap().as_deref(),
        Some("local-feature")
    );
    assert_eq!(
        std::fs::read_to_string(repo.path().join("dirty.txt")).unwrap(),
        "uncommitted work"
    );
    assert!(!prepared.plan.worktree_path.exists());
}

#[tokio::test]
async fn task_preparation_keeps_the_resolved_base_when_the_remote_ref_advances() {
    let repo = loopflow_test_support::TestRepo::new();
    let fixture = task_fixture_at("FIX-2", repo.path().to_path_buf()).await;
    rusqlite::Connection::open(&fixture.database_path)
        .unwrap()
        .execute(
            "UPDATE workspaces SET ended_at=unixepoch() WHERE work_id=?1",
            [fixture.task.id.as_str()],
        )
        .unwrap();
    let prepared = super::prepare_task_placement(
        &fixture.store,
        repo.path(),
        &fixture.task,
        None,
        &super::TaskProcessOptions::default(),
    )
    .await
    .unwrap();
    let original = repo.head_sha();
    repo.create_file("later.txt", "arrived before placement committed");
    repo.stage_all();
    repo.commit("Advance the remote after preparation");
    repo.push();
    assert_ne!(
        crate::git::rev_parse(repo.path(), "origin/main").unwrap(),
        original
    );

    let path = &prepared.plan.worktree_path;
    assert!(super::restore_task_checkout(
        &fixture.store,
        &fixture.task,
        super::CheckoutSource::Prepared(&prepared.checkout_rev),
        false,
    )
    .await
    .unwrap_err()
    .to_string()
    .contains("has no checkout"));
    assert!(!path.exists());
    fixture
        .store
        .place_task(
            &fixture.task.id,
            path,
            &prepared.workspace_slug,
            &prepared.pr(&fixture.task.id),
            None,
        )
        .await
        .unwrap();
    // The stale Task snapshot still points at the fixture's primary checkout.
    // Restoration must take its destination and branch from the reservation.
    super::restore_task_checkout(
        &fixture.store,
        &fixture.task,
        super::CheckoutSource::Prepared(&prepared.checkout_rev),
        false,
    )
    .await
    .unwrap();
    let placed_head = crate::git::rev_parse(path, "HEAD").unwrap();
    let has_later_file = path.join("later.txt").exists();
    std::fs::remove_dir_all(path).unwrap();

    assert_eq!(placed_head, original);
    assert_eq!(placed_head, prepared.plan.base_ref);
    assert!(!has_later_file);
}

#[test]
fn task_preparation_uses_the_existing_branch_tip_not_its_integration_base() {
    use crate::git::worktrees::{PlacementPlan, PlacementStrategy};
    let repo = loopflow_test_support::TestRepo::new();
    let base = repo.head_sha();
    let branch = "retained";
    repo.create_branch(branch);
    repo.create_file(".lf/graphs/retained.yaml", "- cmd: help task\n");
    repo.stage_all();
    repo.commit("Definitions committed on the retained branch");
    let remote = repo.head_sha();
    repo.push_new_branch(branch);
    repo.create_file(".lf/graphs/retained.yaml", "- cmd: help work\n");
    repo.stage_all();
    repo.commit("Local definitions lead the remote branch");
    let local = repo.head_sha();
    repo.checkout("main");

    let prepare = || {
        super::prepare_placement(
            repo.path(),
            PlacementPlan {
                base_ref: "main".into(),
                branch: branch.into(),
                worktree_path: repo.path().join("checkout"),
                strategy: PlacementStrategy::CheckoutExisting,
            },
            "checkout".into(),
            None,
            false,
            false,
        )
        .unwrap()
    };
    let prepared = prepare();
    assert_eq!(prepared.checkout_rev, local);
    assert_eq!(prepared.plan.base_ref, base);
    crate::git::delete_local_branch(repo.path(), branch).unwrap();
    let prepared = prepare();
    assert_eq!(prepared.checkout_rev, remote);
    assert_eq!(prepared.plan.base_ref, base);
}

#[tokio::test]
async fn task_preparation_refuses_an_unresolvable_base_before_allocating_placement() {
    let repo = loopflow_test_support::TestRepo::new();
    let fixture = task_fixture_at("FIX-2", repo.path().to_path_buf()).await;
    let output = std::process::Command::new("git")
        .current_dir(repo.path())
        .args([
            "remote",
            "set-url",
            "origin",
            "/nonexistent/loopflow-fixture-remote",
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    let error = super::prepare_task_placement(
        &fixture.store,
        repo.path(),
        &fixture.task,
        None,
        &super::TaskProcessOptions {
            name: Some("missing-base".into()),
            ..Default::default()
        },
    )
    .await
    .unwrap_err();
    assert!(
        error.to_string().contains("failed to fetch task base"),
        "{error}"
    );
    assert_eq!(
        crate::git::worktrees::list_porcelain(repo.path())
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn task_preparation_stacks_on_an_unpushed_parent_branch_without_a_pr() {
    let repo = loopflow_test_support::TestRepo::new();
    let parent = task_fixture_at("FIX-1", repo.path().canonicalize().unwrap()).await;
    for selector in ["FIX-1", parent.task.id.as_str(), "FIX-1-issue"] {
        let error = super::prepare_task_placement(
            &parent.store,
            repo.path(),
            &parent.task,
            None,
            &super::TaskProcessOptions {
                stack_on: Some(selector.into()),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
        assert!(
            error.to_string().contains("cannot stack on itself"),
            "{error}"
        );
    }
    // Placed through a Graph kickoff: a local branch, no Task PR row, nothing on origin.
    repo.create_branch(&parent.task.branch);
    repo.create_file("parent.txt", "parent work");
    repo.stage_all();
    repo.commit("Parent work");
    let parent_tip = repo.head_sha();
    repo.checkout("main");
    let db = rusqlite::Connection::open(&parent.database_path).unwrap();
    db.execute(
        "DELETE FROM pull_requests WHERE task_id=?1",
        [parent.task.id.as_str()],
    )
    .unwrap();
    let child = Task {
        id: TaskId::new(),
        ..parent.task.clone()
    };
    let options = super::TaskProcessOptions {
        name: Some("child-task".into()),
        stack_on: Some("FIX-1".into()),
        ..Default::default()
    };

    db.execute(
        "DELETE FROM workspaces WHERE work_id=?1",
        [parent.task.id.as_str()],
    )
    .unwrap();
    let error = super::prepare_task_placement(&parent.store, repo.path(), &child, None, &options)
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("FIX-1 has no placed branch"),
        "{error}"
    );
    db.execute(
        "INSERT INTO workspaces(work_id,path,branch,base_commit,slug,repo_id) VALUES(?1,?2,?3,?4,?5,(SELECT repository_id FROM tasks WHERE id=?1))",
        [
            parent.task.id.as_str(),
            &parent.task.worktree.as_ref().unwrap().display().to_string(),
            &parent.task.branch,
            &parent.task.base_commit,
            &parent.task.workspace_slug,
        ],
    )
    .unwrap();

    let prepared =
        super::prepare_task_placement(&parent.store, repo.path(), &child, None, &options)
            .await
            .unwrap();
    let remote = std::process::Command::new("git")
        .current_dir(repo.bare_path())
        .args(["rev-parse", &format!("refs/heads/{}", parent.task.branch)])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&remote.stdout).trim(), parent_tip);
    assert_eq!(prepared.plan.base_ref, parent_tip);
    let recorded = parent
        .store
        .active_task_pr(&parent.task.id)
        .await
        .unwrap()
        .expect("stacking records the parent's PR");
    assert_eq!(recorded.branch, parent.task.branch);
    assert!(recorded.publication.is_none());
    assert_eq!(prepared.pr(&child.id).parent_pr_id, Some(recorded.id));
}

#[tokio::test]
async fn task_preparation_stacks_on_a_placed_parent_with_an_abandoned_pr() {
    let repo = loopflow_test_support::TestRepo::new();
    let parent = task_fixture_at("FIX-1", repo.path().canonicalize().unwrap()).await;
    repo.create_branch(&parent.task.branch);
    repo.create_file("parent.txt", "parent work");
    repo.stage_all();
    repo.commit("Parent work");
    let parent_tip = repo.head_sha();
    repo.checkout("main");
    let mut previous = parent
        .store
        .active_task_pr(&parent.task.id)
        .await
        .unwrap()
        .unwrap();
    previous.publication = Some(PrPublication {
        requested_at: previous.created_at,
        presentation: None,
        github: Some(GithubPr {
            number: 42,
            url: "https://github.com/fixture/repo/pull/42".into(),
            head_sha: Some(parent_tip.clone()),
        }),
        merge: None,
    });
    previous.abandoned_at = Some(previous.created_at);
    parent.store.update_task_pr(&previous).await.unwrap();
    let child = Task {
        id: TaskId::new(),
        ..parent.task.clone()
    };
    let prepared = super::prepare_task_placement(
        &parent.store,
        repo.path(),
        &child,
        None,
        &super::TaskProcessOptions {
            name: Some("child-task".into()),
            stack_on: Some("FIX-1".into()),
            ..Default::default()
        },
    )
    .await
    .unwrap();

    assert_eq!(prepared.plan.base_ref, parent_tip);
    let recorded = parent
        .store
        .active_task_pr(&parent.task.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(recorded.sequence, previous.sequence + 1);
    assert_eq!(recorded.branch, parent.task.branch);
    assert!(!recorded.is_settled());
    assert!(recorded.publication.is_none());
    assert_eq!(prepared.pr(&child.id).parent_pr_id, Some(recorded.id));
    assert_eq!(
        parent.store.get_task_pr(&previous.id).await.unwrap(),
        Some(previous)
    );
}

#[tokio::test]
async fn task_preparation_stacks_without_moving_a_published_parents_merge_request() {
    let repo = loopflow_test_support::TestRepo::new();
    let parent = task_fixture_at("FIX-1", repo.path().canonicalize().unwrap()).await;
    repo.create_branch(&parent.task.branch);
    repo.create_file("published.txt", "reviewed work");
    repo.stage_all();
    repo.commit("Published parent work");
    repo.push_new_branch(&parent.task.branch);
    let published_tip = repo.head_sha();
    let mut pr = parent
        .store
        .active_task_pr(&parent.task.id)
        .await
        .unwrap()
        .unwrap();
    pr.publication = Some(PrPublication {
        requested_at: pr.created_at,
        presentation: Some(PrPresentation {
            title: "Parent work".into(),
            body: "Reviewed parent changes".into(),
            head_sha: published_tip.clone(),
        }),
        github: Some(GithubPr {
            number: 42,
            url: "https://github.com/fixture/repo/pull/42".into(),
            head_sha: Some(published_tip.clone()),
        }),
        merge: Some(PrMergeRequest {
            mode: PrMergeMode::Auto,
            requested_at: pr.created_at,
            head_sha: published_tip.clone(),
        }),
    });
    parent.store.update_task_pr(&pr).await.unwrap();
    let saved = parent.store.get_task_pr(&pr.id).await.unwrap();
    repo.create_file("unreviewed.txt", "local work");
    repo.stage_all();
    repo.commit("Unreviewed parent work");
    let local_tip = repo.head_sha();
    repo.checkout("main");
    let child = Task {
        id: TaskId::new(),
        ..parent.task.clone()
    };
    let prepared = super::prepare_task_placement(
        &parent.store,
        repo.path(),
        &child,
        None,
        &super::TaskProcessOptions {
            name: Some("child-task".into()),
            stack_on: Some("FIX-1".into()),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(prepared.plan.base_ref, published_tip);
    assert_eq!(prepared.pr(&child.id).parent_pr_id, Some(pr.id.clone()));
    let (_, _, note) = super::record_stack_parent(&parent.store, repo.path(), &child, "FIX-1")
        .await
        .unwrap();
    let note = note.unwrap();
    assert!(
        note.contains("leaves out 1 local FIX-1 commit not on origin"),
        "{note}"
    );
    assert!(note.contains("`lf commit`"), "{note}");
    assert_eq!(
        crate::git::rev_parse(repo.bare_path(), &parent.task.branch).unwrap(),
        published_tip
    );
    assert_eq!(
        crate::git::rev_parse(repo.path(), &parent.task.branch).unwrap(),
        local_tip
    );
    assert_eq!(parent.store.get_task_pr(&pr.id).await.unwrap(), saved);
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // Serializes PATH while GitHub is replaced by a fixture.
async fn task_preparation_stacks_on_a_published_parent_without_a_remote_branch() {
    let _ledger = crate::journal::TestLedgerGuard::new();
    let _environment = EnvRestore::capture(&["PATH"]);
    let bin = tempfile::tempdir().unwrap();
    let gh = bin.path().join("gh");
    std::fs::write(
        &gh,
        r#"#!/bin/sh
fixture="$(dirname "$0")"
case "$*" in
  --version) echo 'gh fixture' ;;
  *--cache*) exit 1 ;;
  *repos/fixture/repo/pulls/42*) touch "$fixture/read"; cat "$fixture/rest.json" ;;
  *--disable-auto*) rm "$fixture/armed" ;;
  *LoopflowPrMerge*) cat "$fixture/pr.json" ;;
  *) exit 1 ;;
esac
"#,
    )
    .unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    let prior_path = std::env::var_os("PATH").unwrap_or_default();
    std::env::set_var(
        "PATH",
        std::env::join_paths(
            std::iter::once(bin.path().to_path_buf()).chain(std::env::split_paths(&prior_path)),
        )
        .unwrap(),
    );
    for (remote_state, changed_head) in [
        ("open", false),
        ("open", true),
        ("merged", true),
        ("closed", true),
        ("unreadable", true),
    ] {
        let repo = loopflow_test_support::TestRepo::new();
        let parent = task_fixture_at("FIX-1", repo.path().canonicalize().unwrap()).await;
        repo.create_branch(&parent.task.branch);
        repo.create_file("published.txt", "reviewed work");
        repo.stage_all();
        repo.commit("Published parent work");
        repo.push_new_branch(&parent.task.branch);
        let published_tip = repo.head_sha();
        let mut pr = parent
            .store
            .active_task_pr(&parent.task.id)
            .await
            .unwrap()
            .unwrap();
        pr.publication = Some(PrPublication {
            requested_at: pr.created_at,
            presentation: Some(PrPresentation {
                title: "Parent work".into(),
                body: "Reviewed parent changes".into(),
                head_sha: published_tip.clone(),
            }),
            github: Some(GithubPr {
                number: 42,
                url: "https://github.com/fixture/repo/pull/42".into(),
                head_sha: Some(published_tip.clone()),
            }),
            merge: Some(PrMergeRequest {
                mode: PrMergeMode::Auto,
                requested_at: pr.created_at,
                head_sha: published_tip.clone(),
            }),
        });
        parent.store.update_task_pr(&pr).await.unwrap();
        if changed_head {
            repo.create_file("unreviewed.txt", "local work");
            repo.stage_all();
            repo.commit("Unreviewed parent work");
        } else {
            // The push exposes the branch, not uncommitted edits.
            repo.create_file("draft.txt", "uncommitted work");
        }
        let local_tip = repo.head_sha();
        // Keep Git transport local while exercising the GitHub observation path.
        for args in [
            vec![
                "config".into(),
                format!("url.{}.insteadOf", repo.bare_path().display()),
                "https://github.com/fixture/repo.git".into(),
            ],
            vec![
                "remote".into(),
                "set-url".into(),
                "origin".into(),
                "https://github.com/fixture/repo.git".into(),
            ],
        ] {
            assert!(std::process::Command::new("git")
                .current_dir(repo.path())
                .args(args)
                .status()
                .unwrap()
                .success());
        }
        let read = bin.path().join("read");
        if read.exists() {
            std::fs::remove_file(&read).unwrap();
        }
        let rest = if remote_state == "unreadable" {
            "invalid response".into()
        } else {
            serde_json::json!({
                "number": 42, "html_url": "https://github.com/fixture/repo/pull/42",
                "state": if remote_state == "open" { "open" } else { "closed" },
                "merged": remote_state == "merged", "merge_commit_sha": published_tip,
                "merged_at": "2026-11-13T00:00:00Z", "head": {"sha": published_tip}
            })
            .to_string()
        };
        std::fs::write(bin.path().join("rest.json"), rest).unwrap();
        assert!(std::process::Command::new("git")
            .current_dir(repo.path())
            .args(["push", "origin", "--delete", &parent.task.branch])
            .output()
            .unwrap()
            .status
            .success());
        std::fs::write(bin.path().join("armed"), "").unwrap();
        std::fs::write(bin.path().join("pr.json"), serde_json::json!({
            "data": {"repository": {
                "mergeCommitAllowed": true, "squashMergeAllowed": true, "rebaseMergeAllowed": true,
                "pullRequest": {
                    "id": "PR_fixture", "number": 42, "url": "https://github.com/fixture/repo/pull/42",
                    "state": "OPEN", "isDraft": false, "headRefName": parent.task.branch,
                    "headRefOid": published_tip, "mergedAt": null, "mergeCommit": null,
                    "mergeStateStatus": "CLEAN", "isMergeQueueEnabled": false, "isInMergeQueue": false,
                    "autoMergeRequest": {"enabledAt": "2026-11-13T00:00:00Z"}, "mergeQueueEntry": null
                }
            }}
        }).to_string()).unwrap();
        // Reject exposing a changed head while GitHub Auto is still armed.
        if changed_head && matches!(remote_state, "open" | "unreadable") {
            let hook = repo.bare_path().join("hooks/pre-receive");
            std::fs::write(
                &hook,
                format!("#!/bin/sh\ntest ! -f '{}/armed'\n", bin.path().display()),
            )
            .unwrap();
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let child = Task {
            id: TaskId::new(),
            ..parent.task.clone()
        };
        let prepared = super::prepare_task_placement(
            &parent.store,
            repo.path(),
            &child,
            None,
            &super::TaskProcessOptions {
                name: Some("child-task".into()),
                stack_on: Some("FIX-1".into()),
                ..Default::default()
            },
        )
        .await;
        assert!(read.exists(), "missing fresh read for {remote_state}");
        if remote_state == "merged" {
            assert!(prepared.unwrap_err().to_string().contains("already merged"));
            assert!(crate::git::rev_parse(repo.bare_path(), &parent.task.branch).is_err());
            assert!(bin.path().join("armed").exists());
            assert_eq!(
                parent
                    .store
                    .get_task_pr(&pr.id)
                    .await
                    .unwrap()
                    .unwrap()
                    .phase(),
                loopflow_storage::work::task::PrPhase::Merged
            );
            continue;
        }
        let prepared = prepared.unwrap();
        assert_eq!(prepared.plan.base_ref, local_tip);
        if remote_state == "closed" {
            let recorded = parent
                .store
                .active_task_pr(&parent.task.id)
                .await
                .unwrap()
                .unwrap();
            assert_ne!(recorded.id, pr.id);
            assert_eq!(recorded.sequence, pr.sequence + 1);
            assert!(recorded.publication.is_none());
            assert_eq!(prepared.pr(&child.id).parent_pr_id, Some(recorded.id));
            assert_eq!(
                parent
                    .store
                    .get_task_pr(&pr.id)
                    .await
                    .unwrap()
                    .unwrap()
                    .phase(),
                loopflow_storage::work::task::PrPhase::Abandoned
            );
            assert_eq!(
                crate::git::rev_parse(repo.bare_path(), &parent.task.branch).unwrap(),
                local_tip
            );
            assert!(bin.path().join("armed").exists());
            continue;
        }
        assert_eq!(prepared.pr(&child.id).parent_pr_id, Some(pr.id.clone()));
        assert_eq!(
            crate::git::rev_parse(repo.bare_path(), &parent.task.branch).unwrap(),
            local_tip
        );
        assert_eq!(repo.head_sha(), local_tip);
        assert_eq!(bin.path().join("armed").exists(), !changed_head);
        let saved = parent.store.get_task_pr(&pr.id).await.unwrap().unwrap();
        pr.github_observation = saved.github_observation.clone();
        pr.updated_at = saved.updated_at;
        if changed_head {
            pr.publication.as_mut().unwrap().merge = None;
        }
        assert_eq!(saved, pr);
    }
}

#[tokio::test]
async fn task_preparation_stacks_on_origin_when_the_parent_branch_diverged() {
    let repo = loopflow_test_support::TestRepo::new();
    let parent = task_fixture_at("FIX-1", repo.path().canonicalize().unwrap()).await;
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .current_dir(repo.path())
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    };
    repo.create_branch(&parent.task.branch);
    repo.create_file("origin.txt", "work only origin has");
    repo.stage_all();
    repo.commit("Origin parent work");
    let origin_tip = repo.head_sha();
    repo.push_new_branch(&parent.task.branch);
    git(&["reset", "--hard", "HEAD~1"]);
    repo.create_file("local.txt", "work only this Machine has");
    repo.stage_all();
    repo.commit("Local parent work");
    repo.checkout("main");
    let child = Task {
        id: TaskId::new(),
        ..parent.task.clone()
    };
    let options = super::TaskProcessOptions {
        name: Some("child-task".into()),
        stack_on: Some("FIX-1".into()),
        ..Default::default()
    };

    let prepared =
        super::prepare_task_placement(&parent.store, repo.path(), &child, None, &options)
            .await
            .unwrap();
    assert_eq!(prepared.checkout_rev, origin_tip);
    assert_eq!(prepared.plan.base_ref, origin_tip);
    let (_, _, note) = super::record_stack_parent(&parent.store, repo.path(), &child, "FIX-1")
        .await
        .unwrap();
    assert_eq!(
        note.as_deref(),
        Some(format!(
            "this Task bases on origin/{} and leaves out 1 local FIX-1 commit not on origin; run `lf commit` in FIX-1's checkout to include them",
            parent.task.branch
        ).as_str())
    );
    let remote = std::process::Command::new("git")
        .current_dir(repo.bare_path())
        .args(["rev-parse", &format!("refs/heads/{}", parent.task.branch)])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&remote.stdout).trim(), origin_tip);
}

#[tokio::test]
async fn nonresumable_execution_blocker_remains_a_launch_refusal() {
    let TaskFixture { store, task, .. } = task_fixture("TEST-BOUNDARY").await;
    let blocker = "Task execution boundary is blocked: linked Git index.lock is not writable";
    store
        .append_task_event(
            &task.id,
            &TaskEventKind::Failed {
                error: blocker.to_string(),
                resumable: false,
            },
        )
        .await
        .unwrap();
    let settled = store.latest_task_event(&task.id).await.unwrap().unwrap();

    let event = store.latest_task_event(&task.id).await.unwrap().unwrap();
    assert_eq!(event, settled);
    assert_eq!(task_event_process_refusal(Some(&event)), Some(blocker));
    assert!(matches!(
        event.kind,
        TaskEventKind::Failed {
            resumable: false,
            ..
        }
    ));
}

#[test]
fn pr_mutation_lock_refuses_a_concurrent_writer() {
    let repo = tempfile::tempdir().expect("temporary repository");
    let status = std::process::Command::new("git")
        .args(["init", "--quiet"])
        .current_dir(repo.path())
        .status()
        .expect("initialize repository");
    assert!(status.success());

    let _first = lock_task_pr_mutation(repo.path()).expect("first mutation lock");
    let error = lock_task_pr_mutation(repo.path()).expect_err("second writer must be refused");
    assert!(error.to_string().contains("already running"));
}

#[test]
fn breakpoint_in_a_task_terminal_still_waits_for_its_conversation() {
    let checkout = tempfile::tempdir().unwrap();
    let graph = crate::task_graph::CapturedGraph::load("research", checkout.path())
        .unwrap()
        .unwrap();
    let start = crate::task_graph::Place::default();
    assert_eq!(
        super::TaskRunMode::Stop.next_stop(&graph, &start),
        Some("after-research")
    );
    assert_eq!(super::TaskRunMode::Headless.next_stop(&graph, &start), None);
}

#[tokio::test]
async fn auto_delivery_requires_an_open_pr_and_respects_explicit_starts() {
    use super::TaskProcessOptions;
    use loopflow_storage::sqlite::{Auto, AutoState};

    let repo = loopflow_test_support::TestRepo::new();
    let checkout = repo.path().canonicalize().unwrap();
    let fx = task_fixture_at("END-1", checkout.clone()).await;
    let db = &fx.store.sqlite;
    let id = &fx.task.id;
    let graph = crate::task_graph::CapturedGraph::load("research", &checkout)
        .unwrap()
        .unwrap();
    crate::store::task_work::take_up_task_graph(db, id, &graph).unwrap();
    assert!(db.end_task_graph(id, None, None).unwrap());
    let select = |options| {
        super::select_task_run(
            &fx.store,
            &fx.task,
            || Ok(super::definitions::DefinitionRoot::Checkout(&checkout)),
            &options,
            |_| false,
        )
    };
    let ended = || {
        let error = select(TaskProcessOptions::default()).unwrap_err();
        assert!(
            error.to_string().contains("end of graph research"),
            "{error}"
        );
    };
    let mark = |state| {
        db.set_task_auto(
            id,
            &Auto {
                state,
                at: 1,
                by: loopflow_storage::process::Starter::Person { name: None },
            },
            false,
        )
        .unwrap()
    };
    let mut pr = db.active_task_pr(id).unwrap().unwrap();
    pr.publication = Some(PrPublication {
        requested_at: time::OffsetDateTime::now_utc(),
        presentation: None,
        github: Some(GithubPr {
            number: 1,
            url: "https://github.com/example/repo/pull/1".into(),
            head_sha: None,
        }),
        merge: None,
    });
    db.update_task_pr(&pr).unwrap();
    ended();
    mark(AutoState::Off);
    ended();
    mark(AutoState::On);
    assert_eq!(
        select(TaskProcessOptions::default())
            .unwrap()
            .graph
            .graph()
            .name,
        "deliver"
    );
    let restart = select(TaskProcessOptions {
        from: Some("research".into()),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(restart.graph.graph().name, "research");
    let named = select(TaskProcessOptions {
        graph: Some("pursue".into()),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(named.graph.graph().name, "pursue");

    pr.merge_commit = Some(repo.head_sha());
    db.update_task_pr(&pr).unwrap();
    ended();
    pr.merge_commit = None;
    pr.publication = None;
    db.update_task_pr(&pr).unwrap();
    ended();
    pr.abandoned_at = Some(time::OffsetDateTime::now_utc());
    db.update_task_pr(&pr).unwrap();
    ended();
}

#[tokio::test]
async fn breakpoint_edges_cover_launch_failure_terminal_auto_race_and_named_restart() {
    let repo = loopflow_test_support::TestRepo::new();
    let fx = task_fixture_at("EDGE-1", repo.path().canonicalize().unwrap()).await;
    let checkout = repo.path().canonicalize().unwrap();
    std::fs::create_dir_all(checkout.join(".lf/graphs")).unwrap();
    std::fs::create_dir_all(checkout.join(".lf/skills")).unwrap();
    for skill in ["step-a", "step-b"] {
        std::fs::write(
            checkout.join(format!(".lf/skills/{skill}.md")),
            format!("Fixture {skill}"),
        )
        .unwrap();
    }
    std::fs::write(
        checkout.join(".lf/graphs/edges.yaml"),
        "- step:\n    id: first_a\n    name: step-a\n- breakpoint: after-a\n- step:\n    id: second_a\n    name: step-a\n- step-b\n- breakpoint: finish\n",
    )
    .unwrap();
    let graph = crate::task_graph::CapturedGraph::load("edges", &checkout)
        .unwrap()
        .unwrap();
    crate::store::task_work::take_up_task_graph(&fx.store.sqlite, &fx.task.id, &graph).unwrap();

    let park = |store: &crate::store::Store,
                step: &str,
                index: usize|
     -> loopflow_model::id::LfProcessId {
        let carrier = loopflow_model::id::LfProcessId::new();
        {
            let conn = store.sqlite.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO processes(id,trace_id,started_at) VALUES(?1,'fixture',1)",
                [&carrier],
            )
            .unwrap();
            conn.execute(
                "UPDATE runs SET lf_process_id=?2,run_start='{\"index\":0}' WHERE task_id=?1",
                rusqlite::params![fx.task.id.as_str(), carrier.as_str()],
            )
            .unwrap();
        }
        let arrival = crate::store::task_work::BreakpointArrival {
            graph_process: None,
            position: None,
            id: carrier.clone(),
            cursor: crate::graph::runner::ExecutionCursor {
                index,
                ..Default::default()
            },
        };
        store
            .sqlite
            .arrive_task_graph(
                &fx.task.id,
                &carrier,
                step,
                Some((
                    &serde_json::to_string(&arrival).unwrap(),
                    "Ready for review",
                )),
            )
            .unwrap();
        carrier
    };

    // 1. Launch failure after accepting a reply retains the reply and next step for retry.
    let first = park(&fx.store, "after-a", 1);
    let reply = "Use the compact variant";
    let selection = super::select_task_run(
        &fx.store,
        &fx.task,
        || Ok(super::definitions::DefinitionRoot::Checkout(&checkout)),
        &super::TaskProcessOptions {
            at_arrival: Some(first.clone()),
            reason: Some(reply.into()),
            ..Default::default()
        },
        |_| false,
    )
    .unwrap();
    let start = selection.start.expect("advances to second_a");
    assert_eq!(start.cursor.index, 2);
    assert_eq!(start.cursor.progress.handoff.as_deref(), Some(reply));
    assert_eq!(start.cursor.progress.direction, None);
    // Simulate carrier claiming the breakpoint then dying before running step 2.
    let dead_carrier = loopflow_model::id::LfProcessId::new();
    let row = crate::store::task_work::task_graph_row(&fx.store.sqlite, &fx.task.id)
        .unwrap()
        .unwrap();
    assert!(crate::store::task_work::start_task_graph_run(
        &fx.store.sqlite,
        &fx.task.id,
        &row,
        &start.cursor,
        (
            &dead_carrier,
            &loopflow_storage::graph_process::ExecutionStart::reserved(1)
        ),
    )
    .unwrap());
    fx.store
        .sqlite
        .finish_run(
            loopflow_storage::graph_process::RunOwner::TaskCarrier,
            &dead_carrier,
            2,
            Some(1),
            Some("launch failed"),
        )
        .unwrap();
    // Plain retry picks up the saved cursor at index 2 with the accepted reply intact.
    let retry = super::select_task_run(
        &fx.store,
        &fx.task,
        || Ok(super::definitions::DefinitionRoot::Checkout(&checkout)),
        &super::TaskProcessOptions::default(),
        |_| false,
    )
    .unwrap();
    let retry_start = retry.start.expect("resumes at second_a");
    assert_eq!(retry_start.cursor.index, 2);
    assert_eq!(retry_start.cursor.progress.handoff.as_deref(), Some(reply));
    assert_eq!(retry_start.cursor.progress.direction, None);

    // 2. Deliberate restart targeting a named occurrence with the arrival the primary saw.
    let second = park(&fx.store, "after-a", 1);
    let restart = super::select_task_run(
        &fx.store,
        &fx.task,
        || Ok(super::definitions::DefinitionRoot::Checkout(&checkout)),
        &super::TaskProcessOptions {
            at_arrival: Some(second.clone()),
            from: Some("second_a".into()),
            reason: Some("Restart at second_a".into()),
            ..Default::default()
        },
        |_| false,
    )
    .unwrap();
    let restart_start = restart.start.expect("targets second_a");
    assert_eq!(restart_start.cursor.index, 2);
    assert_eq!(
        restart_start.cursor.progress.handoff.as_deref(),
        Some("Restart at second_a")
    );
    assert_eq!(restart_start.cursor.progress.direction, None);

    // 3. Auto racing a late reply at a repeated marker: only the winning transition claims it.
    let visit_one = park(&fx.store, "after-a", 1);
    let visit_two = park(&fx.store, "after-a", 1);
    assert_ne!(visit_one, visit_two);
    let late = super::select_task_run(
        &fx.store,
        &fx.task,
        || Ok(super::definitions::DefinitionRoot::Checkout(&checkout)),
        &super::TaskProcessOptions {
            at_arrival: Some(visit_one.clone()),
            reason: Some("Late reply for visit 1".into()),
            ..Default::default()
        },
        |_| false,
    );
    assert!(
        late.unwrap_err()
            .to_string()
            .contains("that review has ended"),
        "stale arrival at repeated marker is refused"
    );
    // And if two callers read visit_two simultaneously, only one claim succeeds.
    let snapshot = crate::store::task_work::task_graph_row(&fx.store.sqlite, &fx.task.id)
        .unwrap()
        .unwrap();
    let winner = loopflow_model::id::LfProcessId::new();
    let loser = loopflow_model::id::LfProcessId::new();
    assert!(crate::store::task_work::start_task_graph_run(
        &fx.store.sqlite,
        &fx.task.id,
        &snapshot,
        &restart_start.cursor,
        (
            &winner,
            &loopflow_storage::graph_process::ExecutionStart::reserved(1)
        ),
    )
    .unwrap());
    assert!(!crate::store::task_work::start_task_graph_run(
        &fx.store.sqlite,
        &fx.task.id,
        &snapshot,
        &restart_start.cursor,
        (
            &loser,
            &loopflow_storage::graph_process::ExecutionStart::reserved(1)
        ),
    )
    .unwrap());

    // 4. Terminal settlement: continuing a terminal breakpoint reaches end, requests
    //    completion, and refuses a duplicate continuation of the same arrival.
    let final_visit = park(&fx.store, "finish", 4);
    let terminal = super::select_task_run(
        &fx.store,
        &fx.task,
        || Ok(super::definitions::DefinitionRoot::Checkout(&checkout)),
        &super::TaskProcessOptions {
            at_arrival: Some(final_visit.clone()),
            ..Default::default()
        },
        |_| false,
    )
    .unwrap();
    assert!(terminal.start.is_none(), "continuing finish reaches end");
    assert!(fx
        .store
        .sqlite
        .end_task_graph(&fx.task.id, None, Some(&final_visit))
        .unwrap());
    assert!(!fx
        .store
        .sqlite
        .end_task_graph(&fx.task.id, None, Some(&final_visit))
        .unwrap());
    let ended_row = fx
        .store
        .sqlite
        .task_graph_row(&fx.task.id)
        .unwrap()
        .unwrap();
    assert_eq!(ended_row.step, "end");
    assert!(ended_row.breakpoint.is_none());
    assert!(fx
        .store
        .sqlite
        .task_completion_pending(&fx.task.id)
        .unwrap()
        .is_some());
}

#[test]
fn abandoning_children_waits_for_live_work_but_not_an_idle_conversation() {
    let ledger = crate::journal::TestLedgerGuard::new();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let repo = loopflow_test_support::TestRepo::new();
    let fixture = runtime.block_on(task_fixture_at("WORK-2", repo.path().to_owned()));
    std::env::set_var("LF_HOME", fixture._database.path());
    ledger.set_db_path(fixture.database_path.clone());
    let store = &fixture.store;
    let mut parent = fixture.task.clone();
    parent.id = TaskId::new();
    parent.identifier = "WORK-1".into();
    parent.tracker_id = None;
    store.sqlite.seed_unplaced_task(&parent);
    let conn = rusqlite::Connection::open(&fixture.database_path).unwrap();
    conn.execute(
        "UPDATE tasks SET parent_task_id=?1 WHERE id=?2",
        [parent.id.as_str(), fixture.task.id.as_str()],
    )
    .unwrap();
    conn.execute(
        "UPDATE pull_requests SET publication_requested_at=1,github_number=101,
            github_url='https://example.test/pr/101' WHERE task_id=?1",
        [fixture.task.id.as_str()],
    )
    .unwrap();
    let complete = |policy| super::task_complete(repo.path(), "WORK-1", None, policy);
    let abandon = Some(loopflow_storage::sqlite::children::ChildPolicy::Abandon);
    let refusal = |policy| {
        let error = crate::engine::Error::written(&complete(policy).unwrap_err().into());
        assert_eq!(error.code, crate::engine::ErrorCode::Conflict);
        assert_eq!(store.sqlite.open_task_child_count(&parent.id).unwrap(), 1);
        assert!(store
            .sqlite
            .task_completion_pending(&parent.id)
            .unwrap()
            .is_none());
        error.message
    };
    let worktree = fixture.task.worktree.as_ref().unwrap().to_string_lossy();
    let live = store
        .sqlite
        .test_graph("code", &worktree, &[("implement", None)], None);
    assert!(refusal(None).contains("#101 open, running"));
    let blocked = refusal(abandon);
    assert!(
        blocked.contains("lf work interrupt WORK-2") && blocked.contains(live.as_str()),
        "{blocked}"
    );
    conn.execute(
        "UPDATE run_attempts SET ended_at=started_at,exit_code=0 WHERE ended_at IS NULL",
        [],
    )
    .unwrap();

    // A live conversation held in its terminal, with no turn running.
    let terminal = loopflow_model::id::TerminalId::new();
    conn.execute(
        "INSERT INTO held_terminals(id,holder_build,created_at) VALUES(?1,'fixture',1)",
        [&terminal],
    )
    .unwrap();
    store
        .sqlite
        .test_session("conversation", &crate::session_record::new_artifact_key());
    let attachment = store
        .sqlite
        .attach_session(
            "conversation",
            None,
            &store.sqlite.test_lf_process(),
            None,
            &loopflow_storage::sqlite::SessionCaller {
                agent: None,
                capture_key: None,
            },
        )
        .unwrap();
    let me = crate::process::OsProcess::read(std::process::id())
        .unwrap()
        .unwrap();
    store
        .sqlite
        .record_agent_process_identity("conversation", &attachment, me.pid, me.started_at)
        .unwrap();
    conn.execute(
        "UPDATE agent_sessions SET task_id=?1,held_terminal_id=?2,
            wave_id=(SELECT p.wave_id FROM tasks t LEFT JOIN projects p ON p.id=t.project_id WHERE t.id=?1)
         WHERE id='conversation'",
        rusqlite::params![fixture.task.id.as_str(), terminal],
    )
    .unwrap();
    assert_eq!(
        store.sqlite.task_open_work(&fixture.task.id).unwrap().len(),
        1,
        "the conversation is open work"
    );

    let mut activity = loopflow_storage::session::SessionActivity {
        preview: None,
        observed_at: 1,
        open_tools: 1,
        pending_input: 0,
        yielded: false,
    };
    store
        .sqlite
        .record_session_activity("conversation", &attachment, &activity)
        .unwrap();
    assert!(refusal(abandon).contains("Session conversation"));
    activity.open_tools = 0;
    activity.yielded = true;
    store
        .sqlite
        .record_session_activity("conversation", &attachment, &activity)
        .unwrap();

    // Run headless in the same terminal, it is live work.
    conn.execute(
        "UPDATE agent_sessions SET interactive=0 WHERE id='conversation'",
        [],
    )
    .unwrap();
    assert!(refusal(abandon).contains("Session conversation"));
    conn.execute(
        "UPDATE agent_sessions SET interactive=1 WHERE id='conversation'",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO runs(task_id,graph,step,updated_at) VALUES(?1,?2,'ship-review',1)",
        rusqlite::params![
            fixture.task.id.as_str(),
            serde_json::json!({"name":"code","steps":[]}).to_string()
        ],
    )
    .unwrap();
    let settled = complete(abandon).unwrap();
    assert_eq!(settled.children.len(), 1);
    assert_eq!(
        settled.children[0].outcome,
        loopflow_storage::sqlite::children::ChildOutcome::Abandoned
    );
    assert_eq!(settled.children[0].step.as_deref(), Some("ship-review"));
}

#[tokio::test]
async fn a_completion_refused_inside_the_transaction_is_a_conflict() {
    let fixture = task_fixture("RACE-1").await;
    let complete = || {
        fixture
            .store
            .sqlite
            .complete_task_now(&fixture.task, None, None)
            .map_err(super::completion_error)
            .unwrap_err()
    };
    // The preflight read a leaf. Its PR or a new child can now prevent completion.
    let conflict = |error| crate::engine::Error::written(&anyhow::Error::from(error));
    let pr = conflict(complete());
    assert_eq!(pr.code, crate::engine::ErrorCode::Conflict);
    assert!(pr.message.contains("verified merge"));
    let conn = rusqlite::Connection::open(&fixture.database_path).unwrap();
    conn.execute(
        "DELETE FROM pull_requests WHERE task_id=?1",
        [fixture.task.id.as_str()],
    )
    .unwrap();
    let mut child = fixture.task.clone();
    child.id = TaskId::new();
    child.identifier = "RACE-2".into();
    child.tracker_id = None;
    child.parent_task_id = Some(fixture.task.id.clone());
    fixture.store.sqlite.seed_unplaced_task(&child);
    let refused = conflict(complete());
    assert_eq!(refused.code, crate::engine::ErrorCode::Conflict);
    assert!(refused.message.contains("open children"));
    assert_eq!(
        fixture.store.work_status(&fixture.work).await.unwrap(),
        WorkStatus::Ready
    );
}

#[tokio::test]
async fn breakpoint_loop_decisions_follow_graph_topology_and_scope_replies() {
    let repo = loopflow_test_support::TestRepo::new();
    let checkout = repo.path().canonicalize().unwrap();
    let fx = task_fixture_at("LOOP-1", checkout.clone()).await;
    let graph = crate::task_graph::CapturedGraph::load("feature", &checkout)
        .unwrap()
        .unwrap();
    fx.store
        .sqlite
        .take_up_task_graph(&fx.task.id, &serde_json::to_string(&graph).unwrap())
        .unwrap();

    let park_at = |step: &str, verdict: Option<crate::graph::transitions::GraphVerdict>| {
        let place = graph.find(step).unwrap();
        let mut cursor = place.cursor();
        cursor.leaf_mut().progress.verdict = verdict;
        let carrier = loopflow_model::id::LfProcessId::new();
        {
            let conn = fx.store.sqlite.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO processes(id,trace_id,started_at) VALUES(?1,?2,1)",
                rusqlite::params![
                    carrier.as_str(),
                    loopflow_model::id::TraceId::new().as_str()
                ],
            )
            .unwrap();
            conn.execute(
                "UPDATE runs SET lf_process_id=?2, run_start='{}' WHERE task_id=?1",
                rusqlite::params![fx.task.id.as_str(), carrier.as_str()],
            )
            .unwrap();
        }
        let arrival = crate::store::task_work::BreakpointArrival {
            graph_process: None,
            position: None,
            id: carrier.clone(),
            cursor,
        };
        fx.store
            .sqlite
            .arrive_task_graph(
                &fx.task.id,
                &carrier,
                step,
                Some((&serde_json::to_string(&arrival).unwrap(), "Review ready")),
            )
            .unwrap();
        carrier
    };

    // 1. CLI `--from after-ship-review` parks with `verdict: None`; `--decision iterate --reason`
    //    must still work because `after-ship-review` has a backward edge in the Graph topology.
    let ship_arrival = park_at("after-ship-review", None);
    let missing_reason = super::select_task_run(
        &fx.store,
        &fx.task,
        || Ok(super::definitions::DefinitionRoot::Checkout(&checkout)),
        &super::TaskProcessOptions {
            at_arrival: Some(ship_arrival.clone()),
            decision: Some(crate::graph::transitions::GraphDecision::Iterate),
            ..Default::default()
        },
        |_| false,
    );
    assert!(missing_reason
        .unwrap_err()
        .to_string()
        .contains("requires `--reason <direction>`"));

    let iterate = super::select_task_run(
        &fx.store,
        &fx.task,
        || Ok(super::definitions::DefinitionRoot::Checkout(&checkout)),
        &super::TaskProcessOptions {
            at_arrival: Some(ship_arrival.clone()),
            decision: Some(crate::graph::transitions::GraphDecision::Iterate),
            reason: Some("Fix the failing edge test".into()),
            ..Default::default()
        },
        |_| false,
    )
    .unwrap();
    let iterate_start = iterate.start.expect("loops back into build");
    assert_eq!(
        iterate_start.cursor.leaf().progress.direction.as_deref(),
        Some("Fix the failing edge test")
    );
    assert_eq!(iterate_start.cursor.leaf().progress.handoff, None);

    // 2. `--decision advance --reason` at `after-ship-review` puts the reply into one-step
    //    `handoff` and clears `direction` so it never leaks past `deliver` into `verify`.
    let ship_advance = park_at(
        "after-ship-review",
        Some(crate::graph::transitions::GraphVerdict {
            decision: crate::graph::transitions::GraphDecision::Iterate,
            summary: "earlier iteration".into(),
        }),
    );
    let advance = super::select_task_run(
        &fx.store,
        &fx.task,
        || Ok(super::definitions::DefinitionRoot::Checkout(&checkout)),
        &super::TaskProcessOptions {
            at_arrival: Some(ship_advance.clone()),
            decision: Some(crate::graph::transitions::GraphDecision::Advance),
            reason: Some("Land with follow-up note".into()),
            ..Default::default()
        },
        |_| false,
    )
    .unwrap();
    let advance_start = advance.start.expect("advances to deliver");
    assert_eq!(advance_start.cursor.leaf().progress.direction, None);
    assert_eq!(
        advance_start.cursor.leaf().progress.handoff.as_deref(),
        Some("Land with follow-up note")
    );

    // 3. Non-loop breakpoint (`after-explore`) refuses `--decision iterate`.
    let explore_arrival = park_at("after-explore", None);
    let non_loop = super::select_task_run(
        &fx.store,
        &fx.task,
        || Ok(super::definitions::DefinitionRoot::Checkout(&checkout)),
        &super::TaskProcessOptions {
            at_arrival: Some(explore_arrival.clone()),
            decision: Some(crate::graph::transitions::GraphDecision::Iterate),
            reason: Some("nope".into()),
            ..Default::default()
        },
        |_| false,
    );
    assert!(non_loop
        .unwrap_err()
        .to_string()
        .contains("this breakpoint has no loop decision"));

    // 4. Breakpoint reply comment is stored once in task_comments without creating a duplicate steer.
    super::append_breakpoint_reply_comment(
        &fx.store,
        &fx.task,
        "1b — compact layout",
        &explore_arrival,
    )
    .unwrap();
    let comments = fx.store.task_comments(&fx.task.id).unwrap();
    assert!(comments.comments.iter().any(|c| {
        c.body.starts_with("1b — compact layout")
            && c.body.contains("loopflow-breakpoint:")
            && !c.body.contains("loopflow-steer:")
    }));
    let steers = fx.store.task_steers(&fx.task.id).await.unwrap();
    assert!(
        !steers
            .iter()
            .any(|steer| steer.text.contains("1b — compact layout")),
        "breakpoint reply must not create a duplicate steer: {steers:?}"
    );
}

#[tokio::test]
async fn task_snapshot_owns_breakpoint_actions_across_pr_phases_and_blocked_auto() {
    let repo = loopflow_test_support::TestRepo::new();
    let checkout = repo.path().canonicalize().unwrap();
    let fx = task_fixture_at("SNAP-BP-1", checkout.clone()).await;
    let graph = crate::task_graph::CapturedGraph::load("feature", &checkout)
        .unwrap()
        .unwrap();
    fx.store
        .sqlite
        .take_up_task_graph(&fx.task.id, &serde_json::to_string(&graph).unwrap())
        .unwrap();
    let local = fx.store.sqlite.saved_local_machine().unwrap().id;

    let park = |step: &str,
                verdict: Option<crate::graph::transitions::GraphVerdict>,
                exit_blocked: bool| {
        let mut cursor = graph.find(step).unwrap().cursor();
        cursor.leaf_mut().progress.verdict = verdict.clone();
        let carrier = loopflow_model::id::LfProcessId::new();
        {
            let conn = fx.store.sqlite.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO processes(id,trace_id,started_at) VALUES(?1,?2,1)",
                rusqlite::params![
                    carrier.as_str(),
                    loopflow_model::id::TraceId::new().as_str()
                ],
            )
            .unwrap();
            conn.execute(
                "UPDATE runs SET lf_process_id=?2, run_start='{}' WHERE task_id=?1",
                rusqlite::params![fx.task.id.as_str(), carrier.as_str()],
            )
            .unwrap();
        }
        let arrival = crate::store::task_work::BreakpointArrival {
            graph_process: None,
            position: None,
            id: carrier.clone(),
            cursor,
        };
        fx.store
            .sqlite
            .arrive_task_graph(
                &fx.task.id,
                &carrier,
                step,
                Some((&serde_json::to_string(&arrival).unwrap(), "Review ready")),
            )
            .unwrap();
        if exit_blocked {
            let graph_proc = loopflow_model::id::LfProcessId::new();
            let compiled = crate::graph::compiled::compile("feature", &graph.steps);
            fx.store
                .sqlite
                .record_graph(
                    &graph_proc,
                    &compiled,
                    Some(&fx.task.id),
                    &loopflow_storage::graph_process::ExecutionStart::reserved(1),
                    Some(&checkout.display().to_string()),
                    Some(&checkout.display().to_string()),
                    None,
                    None,
                )
                .unwrap();
            let reason = verdict
                .as_ref()
                .map(|v| format!("{}{}", crate::process::GraphHeld::BLOCKED_PREFIX, v.summary))
                .unwrap();
            fx.store
                .sqlite
                .finish_run(
                    loopflow_storage::graph_process::RunOwner::GraphRun,
                    &graph_proc,
                    2,
                    Some(i32::from(crate::process::GraphHeld::EXIT)),
                    Some(&reason),
                )
                .unwrap();
        }
    };

    // 1. Open PR + parked at after-ship-review recommends Run with breakpoint sentence, NOT `lf land`.
    let mut pr = fx.store.active_task_pr(&fx.task.id).await.unwrap().unwrap();
    pr.publication = Some(PrPublication {
        requested_at: time::OffsetDateTime::now_utc(),
        presentation: Some(PrPresentation {
            title: "T".into(),
            body: "B".into(),
            head_sha: "abc".into(),
        }),
        github: Some(GithubPr {
            number: 42,
            url: "https://github.com/example/repo/pull/42".into(),
            head_sha: Some("abc".into()),
        }),
        merge: None,
    });
    fx.store.update_task_pr(&pr).await.unwrap();
    park("after-ship-review", None, false);
    let snap = super::snapshot::snapshot_here(&fx.store, fx.task.clone(), local.clone(), |_| false)
        .await
        .unwrap();
    assert_eq!(
        snap.actions.recommended,
        Some(crate::ops::task_actions::TaskAction::Run)
    );
    assert_eq!(snap.actions.reason, "At breakpoint after-ship-review.");
    assert!(matches!(
        snap.work.graph.as_ref().unwrap().position,
        crate::task_graph::TaskGraphPosition::Breakpoint { blocker: None, .. }
    ));

    // Merging a PR while this Graph is parked leaves the review available.
    pr.merge_commit = Some("deadbeef".into());
    fx.store.update_task_pr(&pr).await.unwrap();
    park("after-explore", None, false);
    let snap = super::snapshot::snapshot_here(&fx.store, fx.task.clone(), local.clone(), |_| false)
        .await
        .unwrap();
    assert_eq!(
        snap.actions.recommended,
        Some(crate::ops::task_actions::TaskAction::Run)
    );
    assert_eq!(snap.actions.reason, "At breakpoint after-explore.");

    // 3. Blocked worker verdict under auto:on/-b (non-zero GraphHeld::EXIT) -> NoAction with blocked sentence
    //    and the worker's blocker on the position.
    pr.merge_commit = None;
    fx.store.update_task_pr(&pr).await.unwrap();
    park(
        "after-ship-review",
        Some(crate::graph::transitions::GraphVerdict {
            decision: crate::graph::transitions::GraphDecision::Blocked,
            summary: "Two incompatible schema migrations".into(),
        }),
        true,
    );
    let snap = super::snapshot::snapshot_here(&fx.store, fx.task.clone(), local, |_| false)
        .await
        .unwrap();
    assert_eq!(
        snap.actions.recommended,
        Some(crate::ops::task_actions::TaskAction::NoAction)
    );
    assert_eq!(
        snap.actions.reason,
        "At breakpoint after-ship-review. Blocked: Two incompatible schema migrations"
    );
    assert!(matches!(
        &snap.work.graph.as_ref().unwrap().position,
        crate::task_graph::TaskGraphPosition::Breakpoint { blocker: Some(reason), .. }
            if reason == "Two incompatible schema migrations"
    ));
}

#[tokio::test]
async fn task_placement_starts_a_new_branch_at_the_requested_commit() {
    let repo = loopflow_test_support::TestRepo::new();
    let fixture = task_fixture_at("FIX-2", repo.path().canonicalize().unwrap()).await;
    let first = repo.head_sha();
    repo.create_file("later.txt", "after the requested commit");
    repo.stage_all();
    repo.commit("Later work");
    repo.push();
    let later = repo.head_sha();
    assert_ne!(first, later);

    let options = super::TaskProcessOptions {
        name: Some("forked".into()),
        start_at: Some(first.clone()),
        from_last_fetch: true,
        ..Default::default()
    };
    let prepared =
        super::prepare_task_placement(&fixture.store, repo.path(), &fixture.task, None, &options)
            .await
            .unwrap();
    assert_eq!(prepared.checkout_rev, first);
    assert_eq!(prepared.plan.base_ref, later);
}
