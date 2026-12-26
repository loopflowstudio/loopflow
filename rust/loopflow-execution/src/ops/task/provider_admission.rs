//! A fresh Machine learns a filing only through the provider's delta.
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;

use crate::ops::linear::test_fixture::{
    commit_planning_repo, now, token, Fixture, PlanningEnvironment,
};
use crate::ops::linear::{resolve_planning_token, LINEAR_TEST_CONTEXT};
use crate::ops::tracker::{drain, link_work_project, Tracker};
use crate::provider_auth::Provider;
use futures_util::FutureExt;
use loopflow_model::durable::TaskId;
use loopflow_storage::planning_sync::TrackerKind;
use loopflow_storage::sqlite::tracker_actions::ActionOwner;
use uuid::Uuid;

#[test]
#[ignore = "writes to a disposable Linear Team claimed by loopflowstudio/uuid-probe"]
fn live_linear_uuidv8_roundtrip() {
    let team = std::env::var("LF_LIVE_LINEAR_TEAM").expect("set the sandbox Linear Team UUID");
    let team = Uuid::parse_str(&team).unwrap().to_string();
    live(
        TrackerKind::Linear,
        Provider::Linear,
        &team,
        crate::linear::LINEAR_BASE_URL,
    );
}

#[test]
#[ignore = "writes to a disposable Asana team"]
fn live_asana_uuidv8_roundtrip() {
    let team = std::env::var("LF_LIVE_ASANA_TEAM").expect("set the sandbox Asana team gid");
    assert!(!team.is_empty() && team.bytes().all(|b| b.is_ascii_digit()));
    live(
        TrackerKind::Asana,
        Provider::Asana,
        &team,
        crate::asana::ASANA_BASE_URL,
    );
}

fn live(kind: TrackerKind, provider: Provider, team: &str, url: &str) {
    let _lock = crate::journal::test_env_lock();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let access = runtime.block_on(resolve_planning_token(provider)).unwrap();
    let _restore = PlanningEnvironment::isolate();
    runtime.block_on(roundtrip(kind, team, url, &access));
}

async fn checkout(
    machine: &Fixture,
    name: &str,
    kind: TrackerKind,
    team: &str,
    access: &str,
) -> PathBuf {
    let repo = machine.directory.path().join(name);
    std::fs::create_dir_all(repo.join(".lf")).unwrap();
    crate::git::git_stdout(&repo, &["init", "-q"]).unwrap();
    let origin = format!("https://github.com/loopflowstudio/{name}.git");
    crate::git::git_stdout(&repo, &["remote", "add", "origin", &origin]).unwrap();
    std::fs::write(
        repo.join(".lf/config.yaml"),
        format!(
            "repo:\n  tracker:\n    {}:\n      team: \"{team}\"\n",
            kind.as_str()
        ),
    )
    .unwrap();
    commit_planning_repo(&repo);
    let repo = repo.canonicalize().unwrap();
    crate::repository::location::ensure_repository(&machine.store.sqlite, repo.to_str().unwrap())
        .unwrap();
    let mut credential = token(access, "", now() + 3600);
    credential.provider = kind.as_str().into();
    credential.refresh_token = None;
    machine
        .store
        .upsert_provider_token(&credential)
        .await
        .unwrap();
    repo
}

pub(crate) async fn roundtrip(kind: TrackerKind, team: &str, url: &str, access: &str) {
    // Asana creates its repository Project by name. Never reuse a shared Project.
    let name = if kind == TrackerKind::Asana {
        format!("uuid-probe-{}", Uuid::new_v4())
    } else {
        "uuid-probe".into()
    };
    let a = Fixture::new().await;
    let b = Fixture::new().await;
    std::env::set_var("LF_HOME", a.directory.path());
    let repo = checkout(&a, &name, kind, team, access).await;
    let path = repo.to_str().unwrap();
    LINEAR_TEST_CONTEXT
        .scope(a.context(url), async {
            let client = Tracker::for_repository(&a.store, &repo).await.unwrap();
            let task = super::file_task_in(
                &a.store,
                &repo,
                &repo,
                None,
                Some(format!("UUID admission {}", Uuid::new_v4())),
                Some("Temporary provider check".into()),
                Default::default(),
                None,
                None,
            )
            .await
            .unwrap();
            let id = task.id.as_str();
            let uuid = Uuid::parse_str(id).unwrap();
            assert_eq!(uuid.get_version_num(), 8);
            assert_eq!(TaskId::from_issue(id), task.id);
            let project = Uuid::new_v5(
                &Uuid::NAMESPACE_URL,
                format!("loopflow/work/{id}/project").as_bytes(),
            )
            .to_string();
            eprintln!("Sandbox {name}, issue {id}, Project {project}");
            let outcome = AssertUnwindSafe(async {
                drain::drain_repository(&a.store, path, drain::Scope::All, None)
                    .await
                    .unwrap();
                let saved = a.store.get_task(&task.id).await.unwrap().unwrap();
                assert_eq!(
                    saved.tracker_id.as_ref().map(|t| t.as_str()),
                    Some(id),
                    "delivery errors: {:?}",
                    a.store
                        .sqlite
                        .tracker_actions_for(&ActionOwner::Task(task.id.clone()))
                        .unwrap()
                        .iter()
                        .filter_map(|action| action.error.as_ref())
                        .collect::<Vec<_>>()
                );
                let item = match &client {
                    Tracker::Linear(c) => c.find_export_issue(id).await.unwrap().unwrap().0,
                    Tracker::Asana(c) => c.task(id).await.unwrap().unwrap(),
                    _ => unreachable!(),
                };
                assert_eq!(item.id, id);
                assert_eq!(item.name, task.title);

                std::env::set_var("LF_HOME", b.directory.path());
                let other = checkout(&b, &name, kind, team, access).await;
                LINEAR_TEST_CONTEXT
                    .scope(b.context(url), async {
                        crate::ops::tracker_events::check_repository(
                            &b.store,
                            other.to_str().unwrap(),
                        )
                        .await
                        .unwrap();
                        let found = b
                            .store
                            .get_task_by_issue(id)
                            .await
                            .unwrap()
                            .expect("missing from provider delta");
                        assert_eq!(found.id, task.id);
                        assert_eq!(found.tracker_id, saved.tracker_id);
                        assert_eq!(found.title, task.title);
                        let twin = TaskId::parse(&format!("task_{}", uuid.simple())).unwrap();
                        assert!(b.store.get_task(&twin).await.unwrap().is_none());
                    })
                    .await;

                std::env::set_var("LF_HOME", a.directory.path());
                let work = a
                    .store
                    .sqlite
                    .work_by_id(&id.parse().unwrap())
                    .unwrap()
                    .unwrap();
                assert!(link_work_project(&a.store, &repo, &work, kind, None)
                    .await
                    .unwrap());
                assert_eq!(
                    a.store
                        .sqlite
                        .work_project(&work.id, kind)
                        .unwrap()
                        .as_deref(),
                    Some(project.as_str())
                );
                match &client {
                    Tracker::Linear(c) => {
                        assert_eq!(c.find_project(&project).await.unwrap().unwrap().id, project)
                    }
                    Tracker::Asana(c) => assert_eq!(
                        c.named_project(&task.title).await.unwrap().unwrap().id,
                        project
                    ),
                    _ => unreachable!(),
                }
            })
            .catch_unwind()
            .await;
            // Also look up deterministic IDs after rejected or lost create replies.
            let cleanup = match &client {
                Tracker::Linear(c) => {
                    let issue = c.delete_issue(id).await;
                    let deletion = match c.find_project(&project).await {
                        Ok(Some(_)) => c.delete_probe_project(&project).await,
                        Ok(None) => Ok(()),
                        Err(error) => Err(error),
                    };
                    issue.and(deletion).map_err(|error| error.to_string())
                }
                Tracker::Asana(c) => {
                    let issue = c.delete_task(id).await;
                    let deletion = c.delete_probe_projects(&project).await;
                    issue.and(deletion).map_err(|error| error.to_string())
                }
                _ => unreachable!(),
            };
            if let Err(error) = &cleanup {
                eprintln!("Check sandbox cleanup for {name}, {id}, {project}: {error}");
            }
            if let Err(panic) = outcome {
                std::panic::resume_unwind(panic);
            }
            cleanup.unwrap();
        })
        .await;
}
