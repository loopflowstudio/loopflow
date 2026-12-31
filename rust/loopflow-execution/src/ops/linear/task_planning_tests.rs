//! Task planning operations against stateful, isolated Linear responses.

use std::cell::RefCell;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use super::test_fixture::{now, Fixture, PlanningEnvironment};
use super::LINEAR_TEST_CONTEXT;
use crate::engine::{Error, ErrorCode};
use crate::ops::NullProgress;
use crate::ops::{run, task, wave_lifecycle};
use loopflow_model::contract::{FlowSelector, RunAdmitRequest, RunState};
use loopflow_model::durable::WorkStatus;
use loopflow_model::id::WorkId;
use loopflow_storage::work::task::{
    LinearWritebackState, Observation, PrPhase, Task, TaskPr, TaskPrId,
};

use crate::test_support::planning_tasks::*;

/// A Task the tracker holds and this Machine has not saved.
fn add_unsaved_issue(provider: &mut PlanningState) -> &'static str {
    let mut issue = provider.issues[0].clone();
    issue["id"] = json!("issue-2");
    issue["identifier"] = json!("FIX-2");
    provider.issues.push(issue);
    "FIX-2"
}

#[test]
fn fresh_home_sync_saves_an_unsaved_linear_issue() {
    let _lock = crate::journal::test_env_lock();
    let _restore = PlanningEnvironment::isolate();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let fixture = runtime.block_on(Fixture::new());
    std::env::set_var("LF_HOME", fixture.directory.path());
    let repo = fixture.unregistered_repo();
    runtime.block_on(fixture.seed(now() + 86_400));
    let state = Arc::new(tokio::sync::Mutex::new(PlanningState::default()));
    runtime.block_on(state.lock()).issues.push(json!({
        "id":"issue-1","identifier":"FIX-1","title":"First sync",
        "description":"","url":null,"prioritySortOrder":0.0,
        "updatedAt":"2026-10-01T00:00:00Z","sortOrder":0.0,
        "state":{"type":"unstarted"},"team":{"id":"team-1"},
        "completedAt":null,"dueDate":null,"assignee":null,"parent":null,"project":null
    }));
    let (url, server) = runtime.block_on(serve(state));
    LINEAR_TEST_CONTEXT.sync_scope(fixture.context(&url), || {
        let path = repo.to_str().unwrap();
        assert!(fixture.store.sqlite.repository_id(path).unwrap().is_none());
        assert_eq!(
            crate::ops::tracker::sync_work(&repo, "FIX-1").unwrap(),
            "FIX-1: nothing open"
        );
        let saved = fixture
            .store
            .sqlite
            .work_at(path, "FIX-1")
            .unwrap()
            .unwrap();
        assert_eq!(saved.identifier, "FIX-1");
    });
    server.abort();
}

fn proof_admission(work_id: WorkId) -> RunAdmitRequest {
    RunAdmitRequest {
        creation_id: "import-run".into(),
        work_id,
        machine: None,
        flow: Some(FlowSelector::Named {
            name: "proof".into(),
        }),
        from: None,
        agent: None,
        approve: false,
    }
}

#[test]
fn run_admission_imports_unknown_work_through_the_task_entry() {
    with_planning_task(|runtime, fixture, repo, _, state| {
        let selector = add_unsaved_issue(&mut runtime.block_on(state.lock()));
        assert!(fixture
            .store
            .sqlite
            .task_by_issue(selector)
            .unwrap()
            .is_none());

        std::fs::create_dir_all(repo.join(".lf/graphs")).unwrap();
        std::fs::write(repo.join(".lf/graphs/proof.yaml"), "- breakpoint: review\n").unwrap();
        super::test_fixture::commit_planning_repo(repo);
        // Keep the Team's owner/repo claim while all Git transport stays local.
        let origin = fixture.directory.path().join("loopflowstudio/fixture.git");
        let git = |args: &[&str]| crate::git::git_stdout(repo, args).unwrap();
        git(&[
            "init",
            "--bare",
            "--initial-branch=main",
            origin.to_str().unwrap(),
        ]);
        git(&[
            "config",
            "--local",
            &format!("url.{}.insteadOf", origin.display()),
            "https://github.com/loopflowstudio/fixture.git",
        ]);
        git(&["branch", "-M", "main"]);
        git(&["push", "--set-upstream", "origin", "main"]);

        let request = proof_admission(task::admission_work(repo, selector).unwrap());

        // Even a Graph beginning at a breakpoint needs a process to record the
        // arrival. Drive the admission under the same Process scope as the CLI.
        let admit = || {
            crate::journal::with_test_ledger(fixture.database.clone(), || {
                crate::journal::with_runtime(
                    repo,
                    &["lf".into(), "task".into(), "admit".into()],
                    || task::admit_task_run(&request, |_| false)?.answer(),
                )
                .unwrap()
            })
        };
        let imported = admit();
        assert_eq!(imported.state, RunState::Running);
        assert!(Path::new(&imported.workspace.path).join(".git").is_file());
        let saved = fixture
            .store
            .sqlite
            .task_by_issue(selector)
            .unwrap()
            .unwrap();
        assert_eq!(imported.work_id, saved.id);
        let calls = runtime.block_on(state.lock()).requests;

        // A pre-upgrade receipt can still name an unrelated process. The
        // first attempt exited before its first step, so retry takes over.
        let sqlite = &fixture.store.sqlite;
        let attempt = || {
            sqlite
                .task_graph_row(&saved.id)
                .unwrap()
                .unwrap()
                .latest_attempt
                .unwrap()
                .id
        };
        let first = attempt();
        assert!(sqlite
            .creation_receipt(&request.creation_id)
            .unwrap()
            .unwrap()
            .launch
            .is_none());
        sqlite.conn.lock().unwrap().execute(
            "UPDATE creation_receipts SET launch=json_object('carrier_id',?2) WHERE request_id=?1",
            rusqlite::params![request.creation_id, loopflow_model::id::LfProcessId::new()],
        ).unwrap();
        let retry = admit();
        assert_eq!(retry, imported);
        assert_ne!(attempt(), first);
        let changed = RunAdmitRequest {
            work_id: WorkId::new(),
            ..request
        };
        let error = task::admit_task_run(&changed, |_| false).unwrap_err();
        assert_eq!(
            error.downcast_ref::<Error>().unwrap().code,
            ErrorCode::Conflict
        );
        assert_eq!(runtime.block_on(state.lock()).requests, calls);
    });
}

#[test]
fn run_admission_without_the_task_entry_does_not_fetch_work() {
    with_planning_task(|runtime, fixture, _, _, state| {
        let request = proof_admission(WorkId::new());
        let calls = runtime.block_on(state.lock()).requests;
        let error = runtime
            .block_on(run::admit(&fixture.store, &request, |_| false))
            .unwrap_err();
        assert_eq!(
            error.downcast_ref::<Error>().unwrap().code,
            ErrorCode::NotFound
        );
        assert_eq!(runtime.block_on(state.lock()).requests, calls);
        assert!(fixture
            .store
            .sqlite
            .creation_receipt(&request.creation_id)
            .unwrap()
            .is_none());
    });
}

#[test]
fn named_work_sync_reads_every_project_page() {
    with_planning_task(|runtime, fixture, repo, task, state| {
        {
            let mut provider = runtime.block_on(state.lock());
            provider.operations.clear();
            let template = provider.issues[0].clone();
            for number in 2..=450 {
                let mut issue = template.clone();
                issue["id"] = json!(format!("issue-{number}"));
                issue["identifier"] = json!(format!("FIX-{number}"));
                issue["sortOrder"] = json!(number);
                provider.issues.push(issue);
            }
            provider.inventory_page_delay = Some(Duration::from_secs(3));
        }
        crate::ops::tracker::sync_work(repo, task.wave_id.as_ref().unwrap().as_str()).unwrap();
        assert_eq!(runtime.block_on(state.lock()).sent("ListProjectIssues"), 2);
        assert!(runtime
            .block_on(fixture.store.get_task_by_issue("issue-450"))
            .unwrap()
            .is_some());
    });
}

#[test]
fn a_hung_inventory_request_leaves_the_saved_work_readable() {
    with_planning_task(|runtime, fixture, repo, task, state| {
        let id = task.wave_id.as_ref().unwrap();
        let wave = runtime
            .block_on(fixture.store.get_wave(id))
            .unwrap()
            .unwrap();
        let acquired = fixture.wave_refresh_at(&wave).unwrap();
        runtime.block_on(state.lock()).inventory_page_delay = Some(Duration::from_secs(60));
        let error = crate::ops::tracker::sync_work(repo, id.as_str())
            .unwrap_err()
            .to_string();
        assert!(error.contains("timed out"), "{error}");
        assert_eq!(fixture.wave_refresh_at(&wave), Some(acquired));
        assert_eq!(
            fixture
                .store
                .sqlite
                .task(&task.id)
                .unwrap()
                .unwrap()
                .description,
            task.description
        );
    });
}

#[test]
fn connect_links_a_new_wave_without_creating_a_linear_project() {
    with_planning_task(|runtime, _, repo, _, state| {
        super::test_fixture::commit_planning_repo(repo);
        let existing = json!({
            "id": "refunds-project", "name": "Refunds", "description": "", "content": "",
            "status": {"type": "started"}, "teams": {"nodes": [{"id": "team-1"}]}
        });
        {
            let mut provider = runtime.block_on(state.lock());
            provider.export_mode = true;
            provider.extra_projects.push(existing.clone());
        }
        let result = super::connect(
            repo,
            &super::LinearInitOptions {
                wave: Some("ops".into()),
                project: Some("Refunds".into()),
            },
            &NullProgress,
        )
        .unwrap();

        assert_eq!(result.project_id.as_deref(), existing["id"].as_str());
        assert!(!result.created);
        let provider = runtime.block_on(state.lock());
        assert!(!provider.operations.contains_key("DeliverProjectCreation"));
        assert_eq!(provider.extra_projects, [existing]);
    });
}

#[test]
fn connect_adopts_an_authored_wave_with_one_project() {
    with_planning_task(|runtime, fixture, repo, _, state| {
        let id = loopflow_model::id::WaveId::new();
        let tracker_id = "f5c48a68-d77e-4d73-a02a-c72bb536bf97";
        let directory = repo.join(".lf/wave/refunds");
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("config.yaml"), format!("id: {id}\n")).unwrap();
        super::test_fixture::commit_planning_repo(repo);
        let head = crate::git::git_stdout(repo, &["rev-parse", "HEAD"]).unwrap();
        runtime.block_on(async {
            let mut provider = state.lock().await;
            provider.export_mode = true;
            provider.extra_projects.push(json!({
                "id": tracker_id, "name": "Refunds", "description": "", "content": "",
                "status": {"type": "started"}, "teams": {"nodes": [{"id": "team-1"}]}
            }));
            let mut issue = provider.issues[0].clone();
            issue["id"] = json!("refunds-issue");
            issue["identifier"] = json!("FIX-2");
            issue["project"] = json!({"id": tracker_id, "name": "Refunds"});
            provider.issues.push(issue);
        });

        let connected = super::connect(
            repo,
            &super::LinearInitOptions {
                wave: Some("refunds".into()),
                project: Some(tracker_id.into()),
            },
            &NullProgress,
        )
        .unwrap();
        assert_eq!(connected.project_id.as_deref(), Some(tracker_id));
        let project = fixture.store.sqlite.project_of_wave(&id).unwrap().unwrap();
        assert_eq!(
            project.id,
            loopflow_model::durable::ProjectId::for_wave(&id)
        );
        assert_eq!(project.tracker_id.unwrap().as_str(), tracker_id);
        let task = runtime
            .block_on(fixture.store.get_task_by_issue("refunds-issue"))
            .unwrap()
            .unwrap();
        assert_eq!(task.project_id.as_ref(), Some(&project.id));
        assert!(!runtime
            .block_on(state.lock())
            .operations
            .contains_key("DeliverProjectCreation"));
        assert_eq!(
            crate::git::git_stdout(repo, &["rev-parse", "HEAD"]).unwrap(),
            head
        );
        assert_eq!(
            crate::git::git_stdout(repo, &["status", "--porcelain"]).unwrap(),
            ""
        );
    });
}

#[test]
fn connect_naming_a_missing_project_adds_no_wave() {
    with_planning_task(|runtime, fixture, repo, _, state| {
        super::test_fixture::commit_planning_repo(repo);
        runtime.block_on(state.lock()).export_mode = true;
        let error = super::connect(
            repo,
            &super::LinearInitOptions {
                wave: Some("ops".into()),
                project: Some("Refunds".into()),
            },
            &NullProgress,
        )
        .unwrap_err();

        assert!(error
            .to_string()
            .contains("no Linear Project matches `Refunds`"));
        let locator = crate::work::wave::discover(repo, "ops").unwrap();
        assert!(runtime
            .block_on(fixture.store.get_wave_at(&locator))
            .unwrap()
            .is_none());
        assert!(!repo.join(".lf/wave/ops").exists());
    });
}

#[test]
fn connect_can_claim_another_waves_project_only_after_removal() {
    with_planning_task(|runtime, fixture, repo, task, state| {
        super::test_fixture::commit_planning_repo(repo);
        let head = || crate::git::git_stdout(repo, &["rev-parse", "HEAD"]).unwrap();
        let before = head();
        runtime.block_on(state.lock()).extra_projects.push(json!({
            "id": "project-1", "name": "Billing", "description": "", "content": "",
            "status": {"type": "started"},
            "teams": {"nodes": [{"id": "team-1"}]}
        }));

        let options = |wave: &str| super::LinearInitOptions {
            wave: Some(wave.into()),
            project: Some("Billing".into()),
        };
        let error = super::connect(repo, &options("payments"), &NullProgress).unwrap_err();
        assert!(
            error.to_string().contains("already linked to product"),
            "{error}"
        );
        let locator = crate::work::wave::discover(repo, "payments").unwrap();
        assert!(runtime
            .block_on(fixture.store.get_wave_at(&locator))
            .unwrap()
            .is_none());
        assert!(!repo.join(".lf/wave/payments").exists());
        assert_eq!(head(), before);

        let mut issue = runtime.block_on(state.lock()).issues[0].clone();
        // Work abandonment does not yet retire the linked Project.
        fixture
            .store
            .sqlite
            .retire_waves(
                std::slice::from_ref(task.wave_id.as_ref().unwrap()),
                "Archived",
            )
            .unwrap();
        issue["id"] = json!("issue-99");
        issue["identifier"] = json!("FIX-99");
        {
            let mut provider = runtime.block_on(state.lock());
            provider.export_mode = true;
            provider.issues.push(issue);
        }
        let error = runtime
            .block_on(super::fetch_task(
                repo,
                "FIX-99",
                super::LinearRefresh::Force,
            ))
            .unwrap_err();
        assert!(error.to_string().contains("linked by no Work"), "{error}");
        assert!(runtime
            .block_on(fixture.store.get_task_by_issue("issue-99"))
            .unwrap()
            .is_none());

        runtime.block_on(async {
            let payments = options("payments");
            let refunds = options("refunds");
            let (one, two) = tokio::join!(
                super::connect_async(repo, &payments, &NullProgress),
                super::connect_async(repo, &refunds, &NullProgress),
            );
            let (winner, loser, error) = match (one, two) {
                (Ok(result), Err(error)) => (result, "refunds", error),
                (Err(error), Ok(result)) => (result, "payments", error),
                outcomes => panic!("expected one Wave to claim Billing: {outcomes:?}"),
            };
            assert_eq!(winner.project_id.as_deref(), Some("project-1"));
            assert!(
                error
                    .to_string()
                    .contains(&format!("already linked to {}", winner.wave)),
                "{error}"
            );
            assert!(!repo.join(".lf/wave").join(loser).exists());
            let loser = crate::work::wave::discover(repo, loser).unwrap();
            assert!(fixture.store.get_wave_at(&loser).await.unwrap().is_none());
            let imported = fixture
                .store
                .get_task_by_issue("issue-99")
                .await
                .unwrap()
                .unwrap();
            let wave = fixture
                .store
                .get_wave(imported.wave_id.as_ref().unwrap())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(wave.slug(), winner.wave);
        });
    });
}

#[test]
fn connecting_after_an_offline_rename_keeps_the_linear_projects_name() {
    with_planning_task(|runtime, fixture, repo, _, state| {
        super::test_fixture::commit_planning_repo(repo);
        runtime.block_on(async {
            fixture.store.delete_provider_token("linear").await.unwrap();
            // Offline, the Wave is added without its Linear Project.
            let sales = wave_lifecycle::add_local(&fixture.store, repo, "sales", None)
                .await
                .unwrap();
            crate::work::wave::relocate::relocate_wave(
                &fixture.store,
                &sales.id,
                repo,
                None,
                Some("payments"),
            )
            .await
            .unwrap();
            fixture.seed(now() + 3600).await;
            let mut provider = state.lock().await;
            provider.export_mode = true;
            provider.extra_projects.push(json!({
                "id": "billing-project", "name": "Billing", "description": "", "content": "",
                "status": {"type": "started"}, "teams": {"nodes": [{"id": "team-1"}]}
            }));
        });

        let result = super::connect(
            repo,
            &super::LinearInitOptions {
                wave: Some("payments".into()),
                project: Some("Billing".into()),
            },
            &NullProgress,
        )
        .unwrap();
        assert_eq!(result.project_name, "Billing");
        runtime.block_on(crate::ops::planning_sync::sync_after_save(
            &fixture.store,
            repo.to_str().unwrap(),
            None,
        ));
        let provider = runtime.block_on(state.lock());
        assert!(!provider.operations.contains_key("DeliverProjectField"));
        assert!(!provider.operations.contains_key("DeliverProjectCreation"));
    });
}

#[test]
fn a_lost_reply_distinguishes_retired_and_unlinked_projects_from_no_project() {
    use loopflow_storage::planning::rules::ObservedProject;

    with_planning_task(|runtime, fixture, repo, task, _| {
        let mut item = fixture.retained_task(repo, "FIX-1").item;
        fixture
            .store
            .sqlite
            .retire_waves(
                std::slice::from_ref(task.wave_id.as_ref().unwrap()),
                "removed",
            )
            .unwrap();
        runtime.block_on(async {
            for (external, expected) in [
                (
                    Some("project-1"),
                    ObservedProject::Work(task.wave_id.as_ref().unwrap().into()),
                ),
                (
                    Some("unlinked"),
                    ObservedProject::Unlinked("unlinked".into()),
                ),
                (None, ObservedProject::Absent),
            ] {
                item.project_id = external.map(str::to_owned);
                let observed = crate::ops::tracker::observed_task(
                    &fixture.store,
                    repo,
                    loopflow_storage::planning_sync::TrackerKind::Linear,
                    &item,
                )
                .await
                .unwrap();
                assert_eq!(observed.project, Some(expected));
            }
        });
    });
}

#[test]
fn wave_creation_requires_an_explicit_linear_project_request() {
    with_planning_task(|runtime, fixture, repo, task, state| {
        super::test_fixture::commit_planning_repo(repo);
        runtime.block_on(async {
            state.lock().await.export_mode = true;
            let added = wave_lifecycle::add_local(&fixture.store, repo, "billing", None)
                .await
                .unwrap();
            assert!(!state
                .lock()
                .await
                .operations
                .contains_key("DeliverProjectCreation"));
            crate::ops::tracker::create_wave_project(&fixture.store, repo, &added.id)
                .await
                .unwrap();
            let project = fixture
                .store
                .project_of_wave(&added.id)
                .await
                .unwrap()
                .unwrap();
            let linked = project
                .tracker_id
                .expect("the Wave records its Linear Project");
            assert!(state
                .lock()
                .await
                .extra_projects
                .iter()
                .any(|p| p["name"] == "billing" && p["id"] == linked.as_str()));
            // Nothing waits in the queue for a Project.
            assert!(fixture
                .store
                .sqlite
                .tracker_actions_for(
                    &loopflow_storage::sqlite::tracker_actions::ActionOwner::Project(
                        fixture.store.sqlite.project_work(&project.id)
                    )
                )
                .unwrap()
                .is_empty());

            let product = task.wave_id.as_ref().unwrap();
            crate::work::wave::relocate::relocate_wave(
                &fixture.store,
                product,
                repo,
                None,
                Some("payments"),
            )
            .await
            .unwrap();
            let project = fixture.store.sqlite.wave_project(product).unwrap();
            crate::ops::planning_sync::sync_after_save(
                &fixture.store,
                &repo.to_string_lossy(),
                Some(
                    &loopflow_storage::sqlite::tracker_actions::ActionOwner::Project(
                        fixture.store.sqlite.project_work(&project),
                    ),
                ),
            )
            .await;
            let provider = state.lock().await;
            let renamed = provider.project_fields.as_ref().unwrap();
            assert_eq!(renamed["id"], "project-1");
            assert_eq!(renamed["name"], "payments");
        });
    });
}

#[test]
fn an_offline_project_request_can_be_retried_after_creating_the_wave() {
    with_planning_task(|runtime, fixture, repo, _, state| {
        super::test_fixture::commit_planning_repo(repo);
        runtime.block_on(async {
            state.lock().await.export_mode = true;
            fixture.store.delete_provider_token("linear").await.unwrap();
            let wave = wave_lifecycle::add_local(&fixture.store, repo, "billing", None)
                .await
                .unwrap();
            crate::ops::tracker::create_wave_project(&fixture.store, repo, &wave.id)
                .await
                .unwrap_err();
            let project = fixture
                .store
                .project_of_wave(&wave.id)
                .await
                .unwrap()
                .unwrap();
            assert!(project.tracker_id.is_none());
            assert!(fixture
                .store
                .sqlite
                .tracker_actions_for(
                    &loopflow_storage::sqlite::tracker_actions::ActionOwner::Project(
                        fixture.store.sqlite.project_work(&project.id)
                    )
                )
                .unwrap()
                .is_empty());

            fixture.seed(now() + 3600).await;
            crate::ops::tracker::create_wave_project(&fixture.store, repo, &wave.id)
                .await
                .unwrap();
            let project = fixture
                .store
                .project_of_wave(&wave.id)
                .await
                .unwrap()
                .unwrap();
            assert!(project.tracker_id.is_some());
        });
    });
}

#[test]
fn native_runner_is_quiet_until_its_turn_ends_codex_task_headless() {
    assert_native_runner_is_quiet_until_its_turn_ends("codex", true);
}

#[test]
fn native_runner_is_quiet_until_its_turn_ends_claude_task_headless() {
    assert_native_runner_is_quiet_until_its_turn_ends("claude", true);
}

#[test]
fn native_runner_is_quiet_until_its_turn_ends_claude_taskless_headless() {
    assert_native_runner_is_quiet_until_its_turn_ends("claude", false);
}

fn assert_native_runner_is_quiet_until_its_turn_ends(agent: &str, task_bound: bool) {
    with_planning_task(|runtime, fixture, repo, task, state| {
        let _environment = crate::test_ambient::EnvGuard::clear(&[
            "HOME",
            "LF_HOME",
            "LF_BIN",
            "PATH",
            "CODEX_HOME",
            "CLAUDE_CONFIG_DIR",
        ]);
        let home = fixture.directory.path().join("provider-home");
        let bin = fixture.directory.path().join("bin");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        std::env::set_var("HOME", &home);
        std::env::set_var("LF_HOME", fixture.directory.path());
        std::env::set_var("LF_BIN", std::env::current_exe().unwrap());
        let path = format!("{}:/usr/bin:/bin", bin.display());
        std::env::set_var("PATH", &path);
        let started = home.join("started");
        let stop = home.join("stop");
        if agent == "codex" {
            crate::test_support::install_native_codex(&bin);
        } else {
            let executable = bin.join(agent);
            std::fs::write(
                &executable,
                include_str!("../../../tests/support/holding_provider.py"),
            )
            .unwrap();
            std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        runtime.block_on(async {
            seed_finished_tasks(fixture, repo, &state).await;
            state.lock().await.requests = 0;
        });
        let process = crate::agent::ProcessConfig {
            task_input: task_bound.then(|| {
                crate::ops::task_input::TaskInput::new(
                    fixture.store.clone(),
                    crate::ops::task_input::TaskSeed {
                        task: task.clone(),
                        message: String::new(),
                        interrupt: 0,
                    },
                )
            }),
            ..Default::default()
        };
        let launch = crate::agent::AgentConfig {
            agent: crate::config::Agent::parse(agent).unwrap(),
            cwd: Some(repo.to_path_buf()),
            task_prompt: "Hold the turn open".into(),
            env: std::collections::BTreeMap::from([
                ("PATH".into(), path),
                ("FIXTURE_STARTED".into(), started.display().to_string()),
                ("FIXTURE_STOP".into(), stop.display().to_string()),
            ]),
            ..crate::agent::AgentConfig::default()
        };
        let context = LINEAR_TEST_CONTEXT.with(Clone::clone);
        let database = fixture.database.clone();
        runtime.block_on(async {
            let running = tokio::task::spawn_blocking(move || {
                crate::journal::with_test_ledger(database, || {
                    LINEAR_TEST_CONTEXT.sync_scope(context, || {
                        crate::agent::run_agent(
                            &launch,
                            &process,
                            crate::harness::LaunchKind::Batch,
                        )
                    })
                })
            });
            let observed = tokio::time::timeout(std::time::Duration::from_secs(70), async {
                while !started.exists() {
                    assert!(
                        !running.is_finished(),
                        "fixture provider exited before readiness"
                    );
                    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                }
                // Native agent stays open without a watcher. Only the turn
                // boundary may acquire the change made while it was idle.
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                assert_eq!(state.lock().await.requests, 0);
                let mut provider = state.lock().await;
                provider.issues[0]["title"] = json!("Changed during the turn");
                mark_issue_updated(&mut provider.issues[0]);
            })
            .await;
            std::fs::write(&stop, "stop").unwrap();
            assert_eq!(running.await.unwrap().unwrap().exit_code, 0);
            observed.unwrap();
            // The turn's delta, then the Project its changed issue names.
            assert_eq!(state.lock().await.requests, 2);
            assert_eq!(
                fixture
                    .store
                    .get_task(&task.id)
                    .await
                    .unwrap()
                    .unwrap()
                    .title,
                "Changed during the turn"
            );
        });
    });
}

#[test]
fn task_abandon_composes_cancellation_pr_and_git_from_anywhere() {
    let _lock = crate::journal::test_env_lock();
    for selector in ["FIX-1", "cancel-me"] {
        let _restore = PlanningEnvironment::isolate();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let fixture = runtime.block_on(Fixture::new());
        std::env::set_var("LF_HOME", fixture.directory.path());
        let (repo, wave) = runtime.block_on(planning_repo(&fixture));
        runtime.block_on(fixture.seed(now() + 86_400));
        let remote = fixture.directory.path().join("loopflowstudio/fixture.git");
        std::fs::create_dir_all(&remote).unwrap();
        let git = |cwd: &Path, args: &[&str]| {
            let output = std::process::Command::new("git")
                .args(args)
                .current_dir(cwd)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8(output.stdout).unwrap()
        };
        git(&remote, &["init", "--bare", "-q"]);
        git(&repo, &["symbolic-ref", "HEAD", "refs/heads/main"]);
        git(&repo, &["config", "user.name", "Fixture"]);
        git(&repo, &["config", "user.email", "fixture@example.com"]);
        git(
            &repo,
            &["remote", "set-url", "origin", remote.to_str().unwrap()],
        );
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-qm", "baseline"]);
        git(&repo, &["push", "-u", "origin", "main"]);
        let checkout = fixture.directory.path().join("task");
        git(
            &repo,
            &[
                "worktree",
                "add",
                "-b",
                "cancel-me",
                checkout.to_str().unwrap(),
            ],
        );
        git(&checkout, &["push", "-u", "origin", "cancel-me"]);
        let bin = fixture.directory.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let gh = bin.join("gh");
        // Git is real; only GitHub is simulated. State survives separate calls.
        std::fs::write(&gh, r#"#!/bin/sh
root=$(git rev-parse --git-common-dir)
case "$2" in
  list) if [ -f "$root/pr-closed" ]; then echo '[{"number":42,"state":"CLOSED","headRepository":{"nameWithOwner":"loopflowstudio/fixture"}}]'; else echo '[{"number":42,"state":"OPEN","headRepository":{"nameWithOwner":"loopflowstudio/fixture"}}]'; fi ;;
  close) if [ -f "$root/fail-close" ]; then echo 'GitHub unavailable' >&2; exit 1; fi; touch "$root/pr-closed" ;;
  *) echo 'Unexpected GitHub operation' >&2; exit 1 ;;
esac
"#).unwrap();
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = std::env::var_os("PATH").unwrap();
        std::env::set_var(
            "PATH",
            std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&path))).unwrap(),
        );
        let state = Arc::new(tokio::sync::Mutex::new(PlanningState::default()));
        let (url, server) = runtime.block_on(serve(state.clone()));
        LINEAR_TEST_CONTEXT.sync_scope(fixture.context(&url), || {
            let item = seed_provider_task(
                &runtime,
                &fixture,
                &state,
                &repo,
                "Cancel me",
                "Keep history",
            )
            .unwrap();
            let timestamp = time::OffsetDateTime::now_utc();
            let project = runtime
                .block_on(fixture.store.project_of_wave(wave.id()))
                .unwrap()
                .unwrap();
            assert_eq!(project.tracker_id.as_ref().unwrap().as_str(), "project-1");
            let task = Task {
                parent_task_id: None,
                repository_id: crate::repository::location::ensure_repository(
                    &fixture.store.sqlite,
                    repo.to_str().unwrap(),
                )
                .unwrap(),
                id: runtime
                    .block_on(fixture.store.get_task_by_issue(&item.id))
                    .unwrap()
                    .unwrap()
                    .id,

                revision: 0,
                tracker_id: Some(crate::linear::LinearIssueId::new(&item.id).unwrap()),
                identifier: item.identifier.expect("Linear fixture has a ticket key"),
                title: item.name,
                description: item.description,
                tracker_synced_at: Some(1),

                tracker_writeback: LinearWritebackState::Current,
                wave_id: Some(wave.id().clone()),
                project_id: Some(project.id),
                worktree: Some(checkout.clone()),
                workspace_slug: "cancel-me".into(),
                branch: "cancel-me".into(),
                base_commit: git(&repo, &["rev-parse", "HEAD"]).trim().into(),
                parent_pr_id: None,
                created_at: timestamp,
                updated_at: timestamp,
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
                slug: "cancel-me".into(),
                branch: "cancel-me".into(),
                base_commit: git(&repo, &["rev-parse", "HEAD"]).trim().into(),
                parent_pr_id: None,
                publication: None,
                merge_commit: None,
                abandoned_at: None,
                ci_observation: None,
                github_observation: None,
                linear_attachment_id: None,
                linear_comment_id: None,
                linear_link_error: None,
                created_at: timestamp,
                updated_at: timestamp,
            };
            runtime
                .block_on(fixture.store.seed_task(&task, &pr))
                .unwrap();
            fixture.store.sqlite.test_graph(
                "review",
                &task.worktree.as_ref().unwrap().to_string_lossy(),
                &[("review", Some("failed"))],
                Some("failed"),
            );
            assert_eq!(
                crate::ops::task::task_repository(&checkout, None).unwrap(),
                checkout.canonicalize().unwrap()
            );
            let caller = if selector == "FIX-1" {
                fixture.directory.path()
            } else {
                &repo
            };
            if selector == "cancel-me" {
                let progress = LifecycleMessages::default();
                crate::ops::wt::delete_worktree(&repo, "cancel-me", true, &progress).unwrap();
                assert!(progress
                    .0
                    .borrow()
                    .iter()
                    .any(|message| message.contains("Task FIX-1")
                        && message.contains("remain unchanged")));
                assert_eq!(
                    runtime
                        .block_on(
                            fixture
                                .store
                                .work_status(&loopflow_model::durable::WorkRef::Task(
                                    task.id.clone()
                                ))
                        )
                        .unwrap(),
                    WorkStatus::Ready
                );
                assert_eq!(
                    runtime
                        .block_on(async { state.lock().await.issues[0]["state"]["type"].clone() }),
                    json!("unstarted")
                );
                assert!(!checkout.exists());
            } else {
                // Cleanup failure cannot undo cancellation; retry retains the PR and checkout.
                std::fs::write(repo.join(".git/fail-close"), "").unwrap();
                assert_eq!(
                    crate::ops::task::task_abandon(caller, selector, false, None, None)
                        .unwrap()
                        .label,
                    "FIX-1"
                );
                assert_eq!(
                    runtime
                        .block_on(
                            fixture
                                .store
                                .work_status(&loopflow_model::durable::WorkRef::Task(
                                    task.id.clone()
                                ))
                        )
                        .unwrap(),
                    WorkStatus::Abandoned
                );
                assert_eq!(
                    runtime
                        .block_on(async { state.lock().await.issues[0]["state"]["type"].clone() }),
                    json!("canceled")
                );
                assert!(matches!(
                    fixture
                        .store
                        .sqlite
                        .task(&task.id)
                        .unwrap()
                        .unwrap()
                        .tracker_writeback,
                    LinearWritebackState::Current
                ));
                assert!(checkout.exists());
                std::fs::remove_file(repo.join(".git/fail-close")).unwrap();
            }
            assert_eq!(
                crate::ops::task::task_abandon(caller, selector, false, None, None)
                    .unwrap()
                    .label,
                "FIX-1"
            );
            assert!(!checkout.exists());
            assert!(git(
                &repo,
                &["ls-remote", "--heads", "origin", "refs/heads/cancel-me"]
            )
            .is_empty());
            assert!(git(&repo, &["branch", "--list", "cancel-me"]).is_empty());
            assert!(repo.join(".git/pr-closed").exists());
            // The Graph's Processes remain as history; abandonment retires nothing.
            assert_eq!(fixture.store.sqlite.task_graphs(&task.id).unwrap().len(), 1);
            assert_eq!(
                runtime
                    .block_on(
                        fixture
                            .store
                            .work_status(&loopflow_model::durable::WorkRef::Task(task.id.clone()))
                    )
                    .unwrap(),
                WorkStatus::Abandoned
            );
            assert_eq!(
                runtime.block_on(fixture.store.task_prs(&task.id)).unwrap()[0].phase(),
                PrPhase::Abandoned
            );
            // Retry survives deletion of the checkout and refs.
            crate::ops::task::task_abandon(&repo, "cancel-me", false, None, None).unwrap();
        });
        server.abort();
        std::env::set_var("PATH", path);
    }
}

#[test]
fn foreign_projects_do_not_block_refresh() {
    let _lock = crate::journal::test_env_lock();
    let _restore = PlanningEnvironment::isolate();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let fixture = runtime.block_on(Fixture::new());
    std::env::set_var("LF_HOME", fixture.directory.path());
    let (repo, wave) = runtime.block_on(planning_repo(&fixture));
    runtime.block_on(fixture.seed(now() + 86_400));
    for args in [
        vec!["branch", "-M", "main"],
        vec!["add", "."],
        vec![
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-qm",
            "merged goals",
        ],
    ] {
        assert!(std::process::Command::new("git")
            .args(args)
            .current_dir(&repo)
            .status()
            .unwrap()
            .success());
    }
    let foreign = json!({
        "id":"foreign-project", "name":"Other Repository — Technical Architecture",
        "description":"", "content":"", "status":{"type":"started"},
        "initiatives":{"nodes":[{"id":"initiative-1"},{"id":"other-initiative"}]},
        "teams":{"nodes":[{"id":"other-team"}]}
    });
    let state = Arc::new(tokio::sync::Mutex::new(PlanningState {
        extra_projects: vec![foreign.clone()],
        ..PlanningState::default()
    }));
    let (url, server) = runtime.block_on(serve(state.clone()));
    LINEAR_TEST_CONTEXT.sync_scope(fixture.context(&url), || {
        // Import owned planning while foreign Projects remain independently unavailable.
        seed_provider_task(
            &runtime,
            &fixture,
            &state,
            &repo,
            "Eligible work",
            "Cancel only repository work",
        )
        .unwrap();
        let result = super::refresh(
            &repo,
            &super::LinearSyncOptions {
                wave: Some("product".into()),
            },
            &NullProgress,
        )
        .unwrap();
        assert!(!result
            .actions
            .iter()
            .any(|action| action.contains("Technical Architecture")));
        runtime.block_on(async {
            let provider = state.lock().await;
            assert_eq!(provider.extra_projects, vec![foreign.clone()]);
            let project = fixture
                .store
                .project_of_wave(wave.id())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(project.tracker_id.as_ref().unwrap().as_str(), "project-1");
            assert_eq!(project.name, "Project");
        });
    });
    server.abort();
}

#[derive(Default)]
struct LifecycleMessages(RefCell<Vec<String>>);

impl crate::ops::Progress for LifecycleMessages {
    fn status(&self, message: &str) {
        self.0.borrow_mut().push(message.to_string());
    }
    fn error(&self, message: &str) {
        self.status(message);
    }
    fn confirm(&self, _: &str) -> bool {
        true
    }
}

fn with_export_plan(
    test: impl FnOnce(
        &tokio::runtime::Runtime,
        &Fixture,
        &Path,
        &Task,
        Arc<tokio::sync::Mutex<PlanningState>>,
    ),
) {
    let _lock = crate::journal::test_env_lock();
    let _restore = PlanningEnvironment::isolate();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let fixture = runtime.block_on(Fixture::new());
    std::env::set_var("LF_HOME", fixture.directory.path());
    let (repo, wave) = runtime.block_on(fixture.local_planning_repo());
    let project = fixture.store.sqlite.seed_project(wave.id()).unwrap().id;
    let task = fixture
        .store
        .sqlite
        .create_task(&loopflow_storage::work::task::NewTask {
            parent_task_id: None,
            repository_id: crate::repository::location::ensure_repository(
                &fixture.store.sqlite,
                repo.to_str().unwrap(),
            )
            .unwrap(),
            due_date: None,
            id: WorkId::new(),
            project_id: Some(project),
            title: "Same title".into(),
            description: "Saved offline".into(),
        })
        .unwrap();
    runtime.block_on(fixture.seed(now() + 86_400));
    let state = Arc::new(tokio::sync::Mutex::new(PlanningState {
        export_mode: true,
        ..Default::default()
    }));
    let (url, server) = runtime.block_on(serve(state.clone()));
    LINEAR_TEST_CONTEXT.sync_scope(fixture.context(&url), || {
        test(&runtime, &fixture, &repo, &task, state)
    });
    server.abort();
}

#[test]
fn task_create_in_linear_repository_returns_published_task_without_execution() {
    with_export_plan(|runtime, fixture, repo, task, _state| {
        let wave = runtime
            .block_on(fixture.store.get_wave(task.wave_id.as_ref().unwrap()))
            .unwrap()
            .unwrap();
        let saved = crate::ops::task::task_create(
            repo,
            Some(wave.slug()),
            Some("New Linear Task".into()),
            Some("Retain this work".into()),
            crate::ops::task::TaskAdoptionOptions::default(),
            Default::default(),
            None,
        )
        .unwrap();
        assert!(saved.tracker_id.is_some());
        assert!(saved.identifier.starts_with("FIX-"));
        assert!(saved.worktree.is_none());
    });
}

#[test]
fn a_follow_up_is_created_in_linear_under_its_parents_issue() {
    with_export_plan(|runtime, fixture, repo, task, state| {
        let wave = runtime
            .block_on(fixture.store.get_wave(task.wave_id.as_ref().unwrap()))
            .unwrap()
            .unwrap();
        let file = |title: &str, parent: Option<&Task>| {
            crate::ops::task::task_create(
                repo,
                Some(wave.slug()),
                Some(title.into()),
                Some("Retain this work".into()),
                crate::ops::task::TaskAdoptionOptions::default(),
                parent.map(|parent| parent.identifier.clone()),
                None,
            )
            .unwrap()
        };
        let parent = file("Parent", None);
        let child = file("Follow-up", Some(&parent));
        let issue = runtime
            .block_on(state.lock())
            .issues
            .iter()
            .find(|issue| issue["id"] == child.tracker_id.as_ref().unwrap().as_str())
            .cloned()
            .expect("the follow-up reached Linear");
        assert_eq!(
            issue["parent"]["id"],
            parent.tracker_id.as_ref().unwrap().as_str()
        );
        // What Linear answered names the same parent, so the link stands.
        assert_eq!(child.parent_task_id, Some(parent.id.clone()));

        // Reparenting via `task_edit` refuses cycles and syncs clear/set to Linear.
        let cycle = crate::ops::task::task_edit(
            repo,
            &parent.identifier,
            None,
            loopflow_storage::work::task::TaskUpdate::default(),
            Some(&child.identifier),
        );
        assert!(cycle
            .unwrap_err()
            .to_string()
            .contains("cannot be its own ancestor"));

        crate::ops::task::task_edit(
            repo,
            &child.identifier,
            None,
            loopflow_storage::work::task::TaskUpdate::default(),
            Some("none"),
        )
        .unwrap();
        let unparented = runtime
            .block_on(fixture.store.get_task(&child.id))
            .unwrap()
            .unwrap();
        assert_eq!(unparented.parent_task_id, None);
        let remote = runtime
            .block_on(state.lock())
            .issues
            .iter()
            .find(|issue| issue["id"] == child.tracker_id.as_ref().unwrap().as_str())
            .cloned()
            .unwrap();
        assert!(remote["parent"].is_null(), "{remote}");

        crate::ops::task::task_edit(
            repo,
            &child.identifier,
            None,
            loopflow_storage::work::task::TaskUpdate::default(),
            Some(&parent.identifier),
        )
        .unwrap();
        let adopted = runtime
            .block_on(fixture.store.get_task(&child.id))
            .unwrap()
            .unwrap();
        assert_eq!(adopted.parent_task_id, Some(parent.id));
        let remote = runtime
            .block_on(state.lock())
            .issues
            .iter()
            .find(|issue| issue["id"] == child.tracker_id.as_ref().unwrap().as_str())
            .cloned()
            .unwrap();
        assert_eq!(
            remote["parent"]["id"],
            parent.tracker_id.as_ref().unwrap().as_str()
        );
    });
}

#[test]
fn task_sync_still_adopts_a_newer_linear_state() {
    with_planning_task(|runtime, fixture, repo, task, state| {
        runtime.block_on(state.lock()).fail_completion = true;
        crate::ops::task::task_complete(repo, task.id.as_str(), None, None).unwrap();
        runtime.block_on(async {
            let mut provider = state.lock().await;
            provider.issues[0]["state"] = json!({"type":"started"});
            mark_issue_updated(&mut provider.issues[0]);
        });
        crate::ops::tracker::sync_work(repo, task.id.as_str()).unwrap();
        let saved = runtime
            .block_on(fixture.store.get_task(&task.id))
            .unwrap()
            .unwrap();
        assert_eq!(saved.state.as_deref(), Some("started"));
        assert_eq!(
            fixture.store.task_tracker_sync(&task.id).unwrap().lines(),
            ["complete · retired · the tracker kept a different value"]
        );
        assert_eq!(runtime.block_on(state.lock()).completion_writes, 0);
    });
}

#[test]
fn named_work_sync_refreshes_project_inventory_without_publishing_an_issue() {
    with_planning_task(|runtime, _, repo, task, state| {
        let work = task.wave_id.as_ref().unwrap();
        runtime.block_on(state.lock()).operations.clear();

        crate::ops::tracker::sync_work(repo, work.as_str()).unwrap();

        let provider = runtime.block_on(state.lock());
        assert_eq!(provider.sent("TeamChanges"), 1);
        assert_eq!(provider.sent("ListProjectIssues"), 1);
        assert_eq!(provider.creation_writes, 0);
    });
}

#[test]
fn task_sync_publishes_saved_task_and_reuses_its_identity() {
    with_export_plan(|runtime, fixture, repo, task, state| {
        assert!(task.tracker_id.is_none());
        let result = crate::ops::tracker::sync_work(repo, task.id.as_str()).unwrap();
        let saved = runtime
            .block_on(fixture.store.get_task(&task.id))
            .unwrap()
            .unwrap();
        assert!(saved.tracker_id.is_some());
        assert!(result.contains(&saved.identifier));
        assert!(!saved.identifier.starts_with("lf-"));
        crate::ops::tracker::sync_work(repo, task.id.as_str()).unwrap();
        assert_eq!(runtime.block_on(state.lock()).creation_writes, 1);
    });
}

#[path = "planning_order_tests.rs"]
mod planning_order_tests;

#[path = "planning_action_tests.rs"]
mod planning_action_tests;

async fn seed_finished_tasks(
    fixture: &Fixture,
    repo: &Path,
    state: &tokio::sync::Mutex<PlanningState>,
) {
    {
        let mut provider = state.lock().await;
        for index in 2..=351 {
            let mut issue = provider.issues[0].clone();
            issue["id"] = json!(format!("issue-{index}"));
            issue["identifier"] = json!(format!("FIX-{index}"));
            issue["state"]["type"] = json!(if index % 2 == 0 {
                "completed"
            } else {
                "canceled"
            });
            provider.issues.push(issue);
        }
    }
    // Bulk fixture setup is not an opportunistic foreground refresh. Its disk
    // writes must finish before measuring on-demand requests on slower CI hosts.
    let context = super::resolve_repository_context(repo).await.unwrap();
    super::refresh_inventory(repo, "product", &context)
        .await
        .unwrap();
    rusqlite::Connection::open(&fixture.database)
        .unwrap()
        .execute(
            "UPDATE tasks SET abandoned_at=?1 WHERE planning_state='canceled'",
            [now()],
        )
        .unwrap();
}

#[test]
fn linear_on_demand_shares_checks_and_excludes_finished_tasks() {
    with_planning_task(|runtime, fixture, repo, task, state| {
        runtime.block_on(async {
            seed_finished_tasks(fixture, repo, &state).await;
            let conn = rusqlite::Connection::open(&fixture.database).unwrap();
            conn.execute("DELETE FROM planning_scope_checks", [])
                .unwrap();
            state.lock().await.requests = 0;
            let results = futures_util::future::join_all((0..4).map(|_| {
                crate::ops::tracker_events::check_repository(&fixture.store, repo.to_str().unwrap())
            }))
            .await;
            for result in results {
                result.unwrap();
            }
            // One shared delta, then one read of the Project its changed issue names.
            assert_eq!(state.lock().await.requests, 2);
            conn.execute(
                "UPDATE tasks SET abandoned_at=?1 WHERE id=?2",
                rusqlite::params![now(), task.id.as_str()],
            )
            .unwrap();
            assert!(!crate::ops::tracker_events::check_repository(
                &fixture.store,
                repo.to_str().unwrap()
            )
            .await
            .unwrap());
            assert_eq!(
                state.lock().await.requests,
                2,
                "a team without live Tasks is not checked"
            );
        });
    });
}

/// A sibling Home sends direction through the same tracker as the owner.
async fn steer_from_sibling(selector: &str, text: &str) {
    let url = LINEAR_TEST_CONTEXT.with(|context| context.graphql_url.clone());
    let sibling = Fixture::new().await;
    let _home = crate::config::environment::EnvVarGuard::set(
        "LF_HOME",
        sibling.directory.path().to_str().unwrap(),
    );
    let (repo, _) = planning_repo(&sibling).await;
    sibling.seed(now() + 86_400).await;
    LINEAR_TEST_CONTEXT
        .scope(sibling.context(&url), async {
            sibling.force_wave_inventory(&repo).await.unwrap();
            let (store, task) = crate::ops::task::resolve_saved_task(&repo, None, selector)
                .await
                .unwrap();
            let owner = loopflow_model::durable::MachineRef {
                id: Some(loopflow_model::durable::MachineId::new()),
                label: Some("owner".into()),
            };
            let receipt = crate::engine::task::steer(
                &store,
                &task,
                loopflow_storage::steer::SteerMessage::unkeyed(
                    text,
                    loopflow_storage::steer::SteerDeliveryMode::AfterTurn,
                ),
                None,
                Some((owner, "owner is not registered here".into())),
                |_, _| unreachable!("the remote Machine has the readers"),
            )
            .await
            .unwrap();
            assert_eq!(
                receipt.delivery.reached,
                crate::engine::steer::SteerReached::Shared
            );
            assert!(
                receipt.delivery.sentence.contains("in Linear"),
                "{receipt:?}"
            );
        })
        .await;
}

#[test]
fn owned_tracker_checks_deliver_a_late_comment_to_worker_and_primary_once() {
    use crate::ops::tracker_events::check_owned_work;
    use crate::steer::{claim, delivered, NativeBoundary};
    use time::format_description::well_known::Rfc3339;

    with_planning_task(|runtime, fixture, repo, task, state| {
        runtime.block_on(async {
            let store = &fixture.store;
            let db = &store.sqlite;
            let conn = rusqlite::Connection::open(&fixture.database).unwrap();
            // The previous check finished before Linear made this comment visible.
            steer_from_sibling(&task.identifier, "Keep the saved identity").await;
            let published = state.lock().await.comments.last().unwrap()["updatedAt"]
                .as_str()
                .unwrap()
                .to_owned();
            let through = (time::OffsetDateTime::parse(&published, &Rfc3339).unwrap()
                + time::Duration::seconds(15))
            .format(&Rfc3339)
            .unwrap();
            let previous_check = || {
                conn.execute(
                    "INSERT OR REPLACE INTO planning_scope_checks
                    (scope,attempted_at,synced_through) VALUES('team-1',0,?1)",
                    [&through],
                )
                .unwrap();
            };
            previous_check();
            state.lock().await.operations.clear();
            check_owned_work(store, None).await.unwrap();
            check_owned_work(store, Some(&task.id)).await.unwrap();
            assert_eq!(state.lock().await.sent("TeamChanges"), 0);

            crate::git::git_stdout(repo, &["config", "user.email", "owner@example.test"]).unwrap();
            crate::store::ownership::claim_task(db, &task.id).unwrap();
            let worker = loopflow_storage::test_fixture::start_steer_session(db, "worker");
            db.test_session(
                "primary",
                &loopflow_storage::session_record::new_artifact_key(),
            );
            conn.execute(
                "UPDATE agent_sessions SET task_id=?1,wave_id=?2,interactive=(id='primary')
                 WHERE id IN ('primary','worker')",
                rusqlite::params![
                    task.id.as_str(),
                    task.wave_id.as_ref().map(|id| id.as_str())
                ],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO task_primary_sessions(task_id,session_id) VALUES(?1,'primary')",
                [task.id.as_str()],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO work_local(work_id,open_at) VALUES(?1,unixepoch())",
                [task.id.as_str()],
            )
            .unwrap();
            db.read_steer_wakes().unwrap();
            let marker = loopflow_storage::steer_markers::task_marker(
                fixture.directory.path(),
                task.id.as_str(),
            );
            if marker.exists() {
                std::fs::remove_file(&marker).unwrap();
            }

            check_owned_work(store, None).await.unwrap();
            // A staggered Graph tick shares the server's next deadline.
            conn.execute(
                "UPDATE planning_scope_checks SET attempted_at=attempted_at-10",
                [],
            )
            .unwrap();
            let attempted = db.last_scope_attempt("team-1").unwrap().unwrap();
            let due = check_owned_work(store, Some(&task.id)).await.unwrap();
            assert_eq!(
                due,
                std::time::SystemTime::from(
                    time::OffsetDateTime::from_unix_timestamp(attempted + 30).unwrap()
                )
            );
            assert_eq!(state.lock().await.sent("TeamChanges"), 1);
            assert!(marker.is_file());
            let news = claim(db, repo, &worker, "native-worker", NativeBoundary::Turn)
                .unwrap()
                .unwrap();
            assert!(
                news.text.contains("Keep the saved identity"),
                "{}",
                news.text
            );
            delivered(db, "worker", &news);
            assert_eq!(
                crate::steer::sessions_to_start(db).unwrap()[0].session,
                "primary"
            );
            let input = db.take_steers_to_start("primary").unwrap();
            assert!(input
                .iter()
                .any(|steer| steer.text.contains("Keep the saved identity")));

            previous_check();
            check_owned_work(store, Some(&task.id)).await.unwrap();
            assert_eq!(state.lock().await.sent("TeamChanges"), 2);
            assert!(
                claim(db, repo, &worker, "native-worker", NativeBoundary::Turn)
                    .unwrap()
                    .is_none()
            );
            assert!(crate::steer::sessions_to_start(db).unwrap().is_empty());
        });
    });
}

#[test]
fn linear_on_demand_acquires_comment_only_changes_and_completion() {
    with_planning_task(|runtime, fixture, repo, task, state| {
        runtime.block_on(async {
            let conn = rusqlite::Connection::open(&fixture.database).unwrap();
            conn.execute("DELETE FROM planning_scope_checks", [])
                .unwrap();
            crate::ops::tracker_events::check_repository(&fixture.store, repo.to_str().unwrap())
                .await
                .unwrap();
            let timestamp = time::OffsetDateTime::now_utc()
                .format(&time::format_description::well_known::Rfc3339)
                .unwrap();
            state.lock().await.comments.push(json!({
                "id": "00000000-0000-4000-8000-000000000001",
                "body": "Keep the saved identity",
                "createdAt": timestamp,
                "updatedAt": timestamp,
                "user": {"id": "person-1", "displayName": "Jack Heart", "name": "Jack Heart"}
            }));
            conn.execute("UPDATE planning_scope_checks SET attempted_at=0", [])
                .unwrap();
            crate::ops::tracker_events::check_repository(&fixture.store, repo.to_str().unwrap())
                .await
                .unwrap();
            assert!(fixture
                .store
                .task_steers(&task.id)
                .await
                .unwrap()
                .iter()
                .any(|steer| steer.text.contains("Keep the saved identity")));
            {
                let mut provider = state.lock().await;
                provider.issues[0]["state"]["type"] = json!("completed");
                mark_issue_updated(&mut provider.issues[0]);
            }
            conn.execute("UPDATE planning_scope_checks SET attempted_at=0", [])
                .unwrap();
            crate::ops::tracker_events::check_repository(&fixture.store, repo.to_str().unwrap())
                .await
                .unwrap();
            assert!(fixture
                .store
                .task_state(&task.id)
                .await
                .unwrap()
                .is_terminal());
        });
    });
}

#[test]
fn linear_on_demand_failure_throttles_attempts_without_losing_changes() {
    with_planning_task(|runtime, fixture, repo, task, state| {
        runtime.block_on(async {
            let conn = rusqlite::Connection::open(&fixture.database).unwrap();
            conn.execute("DELETE FROM planning_scope_checks", [])
                .unwrap();
            crate::ops::tracker_events::check_repository(&fixture.store, repo.to_str().unwrap())
                .await
                .unwrap();
            let through: String = conn
                .query_row(
                    "SELECT synced_through FROM planning_scope_checks",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            conn.execute("UPDATE planning_scope_checks SET attempted_at=0", [])
                .unwrap();
            state.lock().await.field_outage = true;
            assert!(crate::ops::tracker_events::check_repository(
                &fixture.store,
                repo.to_str().unwrap()
            )
            .await
            .is_err());
            let requests = state.lock().await.requests;
            assert!(!crate::ops::tracker_events::check_repository(
                &fixture.store,
                repo.to_str().unwrap()
            )
            .await
            .unwrap());
            assert_eq!(state.lock().await.requests, requests);
            assert_eq!(
                conn.query_row(
                    "SELECT synced_through FROM planning_scope_checks",
                    [],
                    |row| { row.get::<_, String>(0) }
                )
                .unwrap(),
                through
            );
            {
                let mut provider = state.lock().await;
                provider.field_outage = false;
                provider.issues[0]["title"] = json!("Retained through the outage");
                mark_issue_updated(&mut provider.issues[0]);
            }
            conn.execute("UPDATE planning_scope_checks SET attempted_at=0", [])
                .unwrap();
            crate::ops::tracker_events::check_repository(&fixture.store, repo.to_str().unwrap())
                .await
                .unwrap();
            assert_eq!(
                fixture
                    .store
                    .get_task(&task.id)
                    .await
                    .unwrap()
                    .unwrap()
                    .title,
                "Retained through the outage"
            );
        });
    });
}

#[test]
fn linear_on_demand_adopts_new_open_issues_without_allocating_execution() {
    with_planning_task(|runtime, fixture, repo, task, state| {
        runtime.block_on(async {
            let mut issue = state.lock().await.issues[0].clone();
            issue["id"] = json!("new-open-issue");
            issue["identifier"] = json!("FIX-352");
            issue["title"] = json!("New work in the Wave's Project");
            mark_issue_updated(&mut issue);
            state.lock().await.issues.push(issue);
            rusqlite::Connection::open(&fixture.database)
                .unwrap()
                .execute("DELETE FROM planning_scope_checks", [])
                .unwrap();
            crate::ops::tracker_events::check_repository(&fixture.store, repo.to_str().unwrap())
                .await
                .unwrap();
            let adopted = fixture
                .store
                .get_task_by_issue("new-open-issue")
                .await
                .unwrap()
                .unwrap();
            assert_eq!(adopted.wave_id, task.wave_id);
            assert_eq!(adopted.title, "New work in the Wave's Project");
            assert_eq!(adopted.project_id, task.project_id);
            assert!(adopted.worktree.is_none());
            assert!(
                crate::store::task_work::task_graph(&fixture.store.sqlite, &adopted.id)
                    .unwrap()
                    .is_none()
            );
            assert!(fixture
                .store
                .sqlite
                .task_prs(&adopted.id)
                .unwrap()
                .is_empty());
        });
    });
}

#[test]
fn a_work_project_recovers_its_create_and_admits_a_direct_issue_without_a_project_row() {
    use loopflow_model::id::WorkId;
    use loopflow_model::plan::PlanField;
    use loopflow_storage::planning_sync::TrackerKind::Linear;

    with_export_plan(|runtime, fixture, repo, _, provider| {
        super::test_fixture::commit_planning_repo(repo);
        runtime.block_on(async {
            let sqlite = &fixture.store.sqlite;
            let path = repo.to_str().unwrap();
            let root = sqlite.repository_id(path).unwrap().unwrap();
            let id = WorkId::new();
            let work = sqlite
                .save_work(
                    &id,
                    &[
                        PlanField::Parent(Some(WorkId::from(&root))),
                        PlanField::ShortName(Some("delivery".into())),
                        PlanField::Title(Some("Deliver reliably".into())),
                    ],
                    None,
                )
                .unwrap();
            let mut landed = planning_project(id.as_str());
            landed["name"] = json!("Delivery");
            {
                let mut state = provider.lock().await;
                state.extra_projects.push(landed);
                state.issues.push(json!({
                    "id":"new-delivery-issue","identifier":"FIX-60","title":"Check the direct read",
                    "description":"","url":"https://fixture.invalid/issue","prioritySortOrder":0.0,
                    "updatedAt":"2026-10-01T00:00:00Z",
                    "sortOrder":0.0,"state":{"type":"unstarted"},"team":{"id":"team-1"},
                    "completedAt":null,"dueDate":null,"assignee":null,"parent":null,
                    "project":{"id":id.as_str(),"name":"Delivery"}
                }));
            }
            assert!(crate::ops::tracker::link_work_project(
                &fixture.store,
                repo,
                &work,
                Linear,
                None,
            )
            .await
            .unwrap());
            assert_eq!(
                sqlite.work_project(&id, Linear).unwrap().as_deref(),
                Some(id.as_str())
            );
            assert_eq!(provider.lock().await.extra_projects.len(), 1);
            assert!(fixture
                .store
                .project_of_wave(&id.as_str().parse().unwrap())
                .await
                .unwrap()
                .is_none());
            let issue = super::fetch_task(repo, "FIX-60", super::LinearRefresh::Force)
                .await
                .unwrap();
            let issue_work = sqlite.work_at(path, issue.id.as_str()).unwrap().unwrap();
            assert_eq!(issue_work.parent_id.as_ref(), Some(&id));
            assert!(issue.project_id.is_none());
            assert!(sqlite
                .work_links(&issue_work.id)
                .unwrap()
                .iter()
                .any(|link| link.kind == "issue" && link.work_id == issue_work.id));
            crate::ops::tracker::unlink_work_project(&fixture.store, repo, &id, Linear)
                .await
                .unwrap();
            assert!(sqlite.work_project(&id, Linear).unwrap().is_none());
            assert_eq!(provider.lock().await.extra_projects.len(), 1);
            crate::ops::tracker::link_work_project(&fixture.store, repo, &issue_work, Linear, None)
                .await
                .unwrap();
            let links = sqlite.work_links(&issue_work.id).unwrap();
            assert!(links
                .iter()
                .any(|link| link.kind == "issue" && link.work_id == issue_work.id));
            assert!(links
                .iter()
                .any(|link| link.kind == "project" && link.work_id == issue_work.id));
            assert_eq!(provider.lock().await.extra_projects.len(), 2);
            sqlite
                .save_work(
                    &issue_work.id,
                    &[PlanField::Title(Some("Deliver both".into()))],
                    Some(Linear),
                )
                .unwrap();
            let mut state = provider.lock().await;
            state.operations.clear();
        });
        crate::ops::tracker::sync_work(repo, "FIX-60").unwrap();
        let state = runtime.block_on(provider.lock());
        assert_eq!(state.sent("DeliverProjectField"), 1);
        assert_eq!(state.sent("DeliverTaskField"), 1);
        assert_eq!(state.sent("ListProjectIssues"), 1);
        assert_eq!(state.extra_projects[1]["description"], "Deliver both");
        assert_eq!(
            state
                .issues
                .iter()
                .find(|issue| issue["identifier"] == "FIX-60")
                .unwrap()["title"],
            "Deliver both"
        );
    });
}

#[test]
fn connect_binds_the_linear_project_a_lost_create_reply_left() {
    with_export_plan(|runtime, fixture, repo, task, state| {
        super::test_fixture::commit_planning_repo(repo);
        let project = task.project_id.clone().unwrap();
        let id = crate::ops::tracker::creation_id(project.as_str()).unwrap();
        // A create whose reply was lost landed under the Project's own UUID;
        // Linear refuses that id again, so connect finds it instead.
        let mut landed = planning_project(&id);
        landed["name"] = json!("Product");
        runtime.block_on(state.lock()).extra_projects.push(landed);
        let wave = runtime
            .block_on(fixture.store.get_wave(task.wave_id.as_ref().unwrap()))
            .unwrap()
            .unwrap();
        let connected = super::connect(
            repo,
            &super::LinearInitOptions {
                wave: Some(wave.slug().into()),
                ..Default::default()
            },
            &NullProgress,
        )
        .unwrap();
        assert_eq!(connected.project_id.as_deref(), Some(id.as_str()));
        let saved = crate::ops::task::task_create(
            repo,
            Some(wave.slug()),
            Some("Filed on this Machine".into()),
            None,
            crate::ops::task::TaskAdoptionOptions::default(),
            Default::default(),
            None,
        )
        .unwrap();
        let bound = runtime
            .block_on(fixture.store.get_project(&project))
            .unwrap()
            .unwrap();
        assert_eq!(
            bound.tracker_id.as_ref().map(|id| id.as_str()),
            Some(id.as_str())
        );
        let provider = runtime.block_on(state.lock());
        assert_eq!(provider.extra_projects.len(), 1);
        let issue = provider
            .issues
            .iter()
            .find(|issue| {
                Some(issue["id"].as_str().unwrap())
                    == saved.tracker_id.as_ref().map(|id| id.as_str())
            })
            .expect("the Task reached Linear");
        assert_eq!(issue["project"]["id"], id.as_str());
    });
}

#[test]
fn connect_and_sync_upgraded_older_lf_store() {
    use loopflow_storage::planning_sync::TrackerKind::Linear;
    super::test_fixture::with_upgraded_store(|runtime, fixture| {
        let repo = fixture.unregistered_repo();
        super::test_fixture::commit_planning_repo(&repo);
        runtime.block_on(fixture.seed(now() + 86_400));
        let revision = "2026-10-10T12:00:00Z";
        let mut project = planning_project("second");
        project["updatedAt"] = json!(revision);
        project["name"] = json!("Current");
        project["description"] = json!("Summary");
        project["content"] = json!("Details");
        let state = Arc::new(tokio::sync::Mutex::new(PlanningState {
            export_mode: true,
            extra_projects: vec![project],
            issues: vec![json!({
                "id":"issue","identifier":"OPS-1","title":"Retained task",
                "description":"","url":null,"prioritySortOrder":0.0,
                "updatedAt":revision,"sortOrder":0.0,
                "state":{"type":"unstarted"},"team":{"id":"team-1"},
                "completedAt":null,"dueDate":null,"assignee":null,"parent":null,
                "project":{"id":"second","name":"Current"}
            })],
            ..Default::default()
        }));
        let (url, server) = runtime.block_on(serve(state.clone()));
        LINEAR_TEST_CONTEXT.sync_scope(fixture.context(&url), || {
            let sqlite = &fixture.store.sqlite;
            let path = repo.to_str().unwrap();
            let work = sqlite.work_at(path, "infra").unwrap().unwrap();
            let parent = || sqlite.work_at(path, "OPS-1").unwrap().unwrap().parent_id;
            assert_eq!(parent().as_ref(), Some(&work.id));
            let db = rusqlite::Connection::open(&fixture.database).unwrap();
            let assert_facts = |name: &str, summary: &str, description: &str| {
                let facts: (String, String, String, String) = db
                    .query_row(
                        "SELECT revision,name,summary,description FROM tracker_projects
                         WHERE repo=?1 AND tracker='linear' AND id='second'",
                        [path],
                        |row| row.try_into(),
                    )
                    .unwrap();
                assert_eq!(
                    facts,
                    (
                        revision.into(),
                        name.into(),
                        summary.into(),
                        description.into()
                    )
                );
            };
            assert_facts("Second", "", "");
            let connected = super::connect(
                &repo,
                &super::LinearInitOptions {
                    wave: Some("infra".into()),
                    project: Some("Current".into()),
                },
                &NullProgress,
            )
            .unwrap();
            assert_eq!(connected.project_id.as_deref(), Some("second"));
            assert_facts("Current", "Summary", "Details");
            runtime.block_on(state.lock()).extra_projects[0]["name"] = json!("Relinked");
            assert!(runtime
                .block_on(crate::ops::tracker::link_work_project(
                    &fixture.store,
                    &repo,
                    &work,
                    Linear,
                    Some("Relinked")
                ))
                .unwrap());
            assert_facts("Relinked", "Summary", "Details");
            runtime.block_on(state.lock()).extra_projects[0]["name"] = json!("Refreshed");
            crate::ops::tracker::sync_work(&repo, work.id.as_str()).unwrap();
            assert_facts("Refreshed", "Summary", "Details");
            assert_eq!(parent().as_ref(), Some(&work.id));
        });
        server.abort();
    });
}
