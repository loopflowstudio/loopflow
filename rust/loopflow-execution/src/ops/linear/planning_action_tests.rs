//! Lost replies and retirements on the Linear stand-in, end to end through the
//! queue: a save, a send whose reply is lost, and the look that confirms it.

use std::path::Path;

use super::{mark_issue_updated, with_planning_task};
use crate::store::Store;
use loopflow_storage::sqlite::tracker_actions::{
    ActionKind, ActionOwner, ActionPhase, TrackerAction,
};
use loopflow_storage::work::task::{Task, TaskUpdate};

async fn deliver_owner(store: &Store, repo: &Path, owner: &ActionOwner) {
    crate::ops::tracker::drain::drain_repository(
        store,
        &repo.to_string_lossy(),
        crate::ops::tracker::drain::Scope::Only(owner),
        None,
    )
    .await
    .unwrap();
}

async fn deliver(store: &Store, repo: &Path, task: &Task) {
    deliver_owner(store, repo, &ActionOwner::Task(task.id.clone())).await;
}

fn rename(store: &Store, task: &Task, title: &str) {
    let current = store.sqlite.task(&task.id).unwrap().unwrap();
    store
        .sqlite
        .edit_task(
            &task.id,
            current.revision,
            &TaskUpdate {
                title: Some(title.into()),
                ..Default::default()
            },
        )
        .unwrap();
}

fn action(store: &Store, task: &Task, kind: ActionKind) -> TrackerAction {
    store
        .sqlite
        .tracker_actions_for(&ActionOwner::Task(task.id.clone()))
        .unwrap()
        .into_iter()
        .rfind(|action| action.kind == kind)
        .unwrap()
}

fn one_pending_save<T>(save: impl FnOnce() -> T) -> T {
    let mut diagnostics = Vec::new();
    let start = std::time::Instant::now();
    let saved = crate::journal::request::diagnostics(&mut diagnostics, || Ok(save())).unwrap();
    let elapsed = start.elapsed();
    assert!(elapsed < std::time::Duration::from_secs(6), "{elapsed:?}");
    let output = String::from_utf8(diagnostics).unwrap();
    assert_eq!(output.matches("Saved locally;").count(), 1, "{output}");
    assert!(output.contains("pending Linear sync"), "{output}");
    saved
}

#[test]
fn new_wave_saves_spend_one_deadline_and_admission_skips_delivery() {
    use crate::ops::task::{admit_task, task_create};
    use loopflow_storage::sqlite::creation::WORK_CREATE_KIND;
    use std::time::{Duration, Instant};

    with_planning_task(|runtime, fixture, repo, task, state| {
        crate::ops::linear::test_fixture::commit_planning_repo(repo);
        rename(&fixture.store, task, "Older backlog");
        runtime.block_on(state.lock()).response_delay = Some(Duration::from_secs(60));
        let start = Instant::now();
        let admitted = admit_task(
            repo,
            Some("admitted"),
            Some("Run locally".into()),
            None,
            Default::default(),
            None,
            None,
            crate::engine::creation::identity(WORK_CREATE_KIND, "admit-wave", &repo, true).unwrap(),
        )
        .unwrap();
        assert!(start.elapsed() < Duration::from_secs(1));
        assert!(admitted.wave_id.is_some());
        assert_eq!(
            action(&fixture.store, task, ActionKind::Field).phase,
            ActionPhase::Queued
        );

        let saved = one_pending_save(|| {
            task_create(
                repo,
                Some("billing"),
                Some("Hanging save".into()),
                None,
                Default::default(),
                None,
                None,
            )
            .unwrap()
        });
        assert!(saved.wave_id.is_some());
        assert!(saved.tracker_id.is_none());
        assert_eq!(
            action(&fixture.store, &saved, ActionKind::Create).phase,
            ActionPhase::Sent
        );
    });
}

#[test]
fn completing_with_children_spends_one_deadline() {
    use crate::ops::task::{task_complete, task_create};
    use loopflow_storage::sqlite::children::ChildPolicy;

    with_planning_task(|runtime, fixture, repo, task, state| {
        runtime.block_on(state.lock()).export_mode = true;
        for title in ["First", "Second"] {
            let child = task_create(
                repo,
                None,
                Some(title.into()),
                None,
                Default::default(),
                Some(task.identifier.clone()),
                None,
            )
            .unwrap();
            assert!(child.tracker_id.is_some());
        }
        runtime.block_on(state.lock()).response_delay = Some(std::time::Duration::from_secs(60));
        let completion = one_pending_save(|| {
            task_complete(repo, &task.identifier, None, Some(ChildPolicy::Abandon)).unwrap()
        });
        assert_eq!(completion.children.len(), 2);
        // The drain sends these owners concurrently in the same pass.
        for saved in
            std::iter::once(task).chain(completion.children.iter().map(|child| &child.task))
        {
            let state = action(&fixture.store, saved, ActionKind::State);
            assert_eq!(state.phase, ActionPhase::Sent);
            assert_eq!(state.error.as_deref(), Some("request timed out"));
        }
    });
}

#[test]
fn claim_spends_one_deadline_on_the_viewer_and_queued_edits() {
    use crate::ops::task_ownership::{change, OwnershipChange};
    use std::time::{Duration, Instant};

    with_planning_task(|runtime, fixture, repo, task, state| {
        rename(&fixture.store, task, "Still queued");
        runtime.block_on(state.lock()).response_delay = Some(Duration::from_secs(60));
        let mut diagnostics = Vec::new();
        let start = Instant::now();
        crate::journal::request::diagnostics(&mut diagnostics, || {
            change(repo, &task.identifier, OwnershipChange::Claim)?;
            Ok(())
        })
        .unwrap();
        let elapsed = start.elapsed();
        assert!(elapsed < Duration::from_secs(6), "{elapsed:?}");
        let output = String::from_utf8(diagnostics).unwrap();
        assert!(
            output.contains("Linear viewer unavailable (request timed out)"),
            "{output}"
        );
        assert_eq!(
            output.matches("Saved locally; pending Linear sync").count(),
            1,
            "{output}"
        );
        assert!(fixture.store.sqlite.task_claimed_here(&task.id).unwrap());
        assert_eq!(
            action(&fixture.store, task, ActionKind::Field).phase,
            ActionPhase::Queued
        );
    });
}

#[test]
fn a_successful_task_edit_adopts_linears_markdown_without_a_retirement() {
    with_planning_task(|runtime, fixture, repo, task, state| {
        runtime.block_on(state.lock()).normalize_markdown = true;
        let saved = crate::ops::task::task_edit(
            repo,
            &task.identifier,
            None,
            TaskUpdate {
                description: Some("- One\n- Two\n".into()),
                ..Default::default()
            },
            None,
        )
        .unwrap();
        assert!(saved.sync.actions.is_empty(), "{:?}", saved.sync.actions);
        assert_eq!(
            action(&fixture.store, task, ActionKind::Field).phase,
            ActionPhase::Confirmed
        );
        assert_eq!(
            fixture
                .store
                .sqlite
                .task(&task.id)
                .unwrap()
                .unwrap()
                .description,
            "* One\n* Two"
        );
    });
}

#[test]
fn a_successful_project_edit_adopts_linears_markdown_without_a_retirement() {
    use loopflow_model::plan::WorkValue::ProjectDescription;

    with_planning_task(|runtime, fixture, repo, task, state| {
        let sqlite = &fixture.store.sqlite;
        let project = task.project_id.as_ref().unwrap();
        let owner = ActionOwner::Project(project.clone());
        runtime.block_on(state.lock()).normalize_markdown = true;
        sqlite
            .edit_project_fields(project, &[ProjectDescription(Some("- One\n".into()))])
            .unwrap();
        runtime.block_on(deliver_owner(&fixture.store, repo, &owner));

        let actions = sqlite.tracker_actions_for(&owner).unwrap();
        assert_eq!(actions.last().unwrap().phase, ActionPhase::Confirmed);
        assert_eq!(
            sqlite.project(project).unwrap().unwrap().description,
            "* One"
        );
    });
}

#[test]
fn a_lost_field_reply_confirms_before_the_newer_edit_goes_out() {
    with_planning_task(|runtime, fixture, repo, task, state| {
        runtime.block_on(async {
            state.lock().await.field_reply_lost = true;
            rename(&fixture.store, task, "Renamed");
            deliver(&fixture.store, repo, task).await;
            let sent = action(&fixture.store, task, ActionKind::Field);
            assert_eq!(sent.phase, ActionPhase::Sent);
            rename(&fixture.store, task, "Renamed again");
            state.lock().await.field_reads_blocked = false;
            deliver(&fixture.store, repo, task).await;
            let provider = state.lock().await;
            assert_eq!(provider.field_writes, 2);
            assert_eq!(provider.issues[0]["title"], "Renamed again");
            assert_eq!(
                fixture
                    .store
                    .sqlite
                    .tracker_action(&sent.id)
                    .unwrap()
                    .unwrap()
                    .phase,
                ActionPhase::Confirmed
            );
            assert_eq!(
                action(&fixture.store, task, ActionKind::Field).phase,
                ActionPhase::Confirmed
            );
        });
    });
}

#[test]
fn a_coworkers_newer_edit_retires_a_send_with_a_notice() {
    with_planning_task(|runtime, fixture, repo, task, state| {
        runtime.block_on(async {
            state.lock().await.field_reply_lost = true;
            rename(&fixture.store, task, "Mine");
            deliver(&fixture.store, repo, task).await;
            {
                let mut provider = state.lock().await;
                provider.field_reads_blocked = false;
                provider.issues[0]["title"] = serde_json::json!("Theirs");
                mark_issue_updated(&mut provider.issues[0]);
            }
            deliver(&fixture.store, repo, task).await;
            assert_eq!(state.lock().await.field_writes, 1);
            let resolved = action(&fixture.store, task, ActionKind::Field);
            assert_eq!(resolved.phase, ActionPhase::Retired);
            assert_eq!(resolved.value["value"], "Mine");
            assert_eq!(
                resolved.error.as_deref(),
                Some("the tracker kept a different value")
            );
            let saved = fixture.store.sqlite.task(&task.id).unwrap().unwrap();
            assert_eq!(saved.title, "Theirs");
        });
    });
}

#[test]
fn a_deletion_restored_in_linear_after_a_lost_reply_retires() {
    with_planning_task(|runtime, fixture, repo, task, state| {
        runtime.block_on(async {
            state.lock().await.lose_deletion_reply = true;
            fixture.store.sqlite.delete_task(&task.id).unwrap();
            deliver(&fixture.store, repo, task).await;
            assert_eq!(
                action(&fixture.store, task, ActionKind::Delete).phase,
                ActionPhase::Sent
            );
            {
                let mut provider = state.lock().await;
                provider.issues[0]["trashed"] = serde_json::Value::Null;
                mark_issue_updated(&mut provider.issues[0]);
            }
            deliver(&fixture.store, repo, task).await;
            assert_eq!(state.lock().await.deletion_writes, 1);
            assert_eq!(
                action(&fixture.store, task, ActionKind::Delete).phase,
                ActionPhase::Retired
            );
        });
    });
}

#[test]
fn a_released_queue_delivers_after_its_chapter_projects_collapse() {
    use crate::ops::tracker::creation_id;
    use loopflow_model::durable::{RepositoryId, TaskId};
    use loopflow_storage::migration_runner::{apply_before_migration, upgrade_from_migration};
    use loopflow_storage::test_fixture::{build, observers};
    use rusqlite::params;
    use serde_json::json;

    with_planning_task(|runtime, fixture, repo, _, state| {
        let database = fixture.directory.path().join("released.db");
        let conn = rusqlite::Connection::open(&database).unwrap();
        apply_before_migration(&observers(), &build(), &conn, "remove_chapters");
        let repository = RepositoryId::new();
        conn.execute(
            "INSERT INTO repository_plans(id,repo,selected) VALUES(?1,?2,1)",
            params![repository.as_str(), repo.to_str().unwrap()],
        )
        .unwrap();
        conn.execute_batch(include_str!(
            "../../../../loopflow-storage/tests/fixtures/migrations/chapter_deliveries.sql"
        ))
        .unwrap();
        let [queued, arrived, moving, moved, retry] =
            ["Queued", "Arrived", "Moving", "Moved", "Retry"].map(|title| {
                TaskId::from_raw(
                    conn.query_row(
                        "SELECT id FROM tasks WHERE issue_title=?1",
                        [title],
                        |row| row.get::<_, String>(0),
                    )
                    .unwrap(),
                )
            });
        upgrade_from_migration(&observers(), &build(), &conn, "remove_chapters");
        drop(conn);
        let store =
            Store::from_sqlite_for_test(loopflow_storage::test_fixture::open(&database).unwrap());
        let arrived_id = creation_id(arrived.as_str()).unwrap();
        let [moving_id, moved_id, retry_id] =
            [&moving, &moved, &retry].map(|id| creation_id(id.as_str()).unwrap());
        {
            let mut linear = runtime.block_on(state.lock());
            linear.extra_projects.extend(
                ["november", "december", "refunds"]
                    .map(crate::test_support::planning_tasks::planning_project),
            );
            for (index, (id, project)) in [
                (arrived_id.as_str(), "november"),
                (moving_id.as_str(), "november"),
                (moved_id.as_str(), "november"),
                (retry_id.as_str(), "refunds"),
            ]
            .into_iter()
            .enumerate()
            {
                let mut issue = linear.issues[0].clone();
                issue["id"] = json!(id);
                issue["identifier"] = json!(format!("FIX-{}", index + 20));
                issue["project"]["id"] = json!(project);
                linear.issues.push(issue);
            }
        }
        for id in [&queued, &arrived, &moving, &moved, &retry] {
            let task = store.sqlite.task(id).unwrap().unwrap();
            runtime.block_on(deliver(&store, repo, &task));
            let actions = store
                .sqlite
                .tracker_actions_for(&ActionOwner::Task(id.clone()))
                .unwrap();
            assert_eq!(actions[0].phase, ActionPhase::Confirmed, "{actions:?}");
        }
        assert_eq!(
            store
                .sqlite
                .task(&arrived)
                .unwrap()
                .unwrap()
                .tracker_id
                .unwrap()
                .as_str(),
            arrived_id
        );
        let linear = runtime.block_on(state.lock());
        assert_eq!(linear.creation_writes, 1);
        assert_eq!(linear.field_writes, 2);
        for (id, project) in [
            (creation_id(queued.as_str()).unwrap(), "december"),
            (arrived_id, "november"),
            (moving_id, "refunds"),
            (moved_id, "november"),
            (retry_id, "december"),
        ] {
            let issue = linear
                .issues
                .iter()
                .find(|issue| issue["id"] == id)
                .unwrap();
            assert_eq!(issue["project"]["id"], project);
        }
    });
}

#[test]
fn distinct_comment_ids_survive_linear_delivery_and_a_lost_reply() {
    use crate::ops::tracker::drain::Scope;
    for lose_reply in [false, true] {
        with_planning_task(|runtime, fixture, repo, task, state| {
            runtime.block_on(async {
                let store = &fixture.store;
                state.lock().await.comment_moves_issue = true;
                let first = fixture.save_retry(task);
                deliver(store, repo, task).await;
                state.lock().await.lose_comment = lose_reply;
                let second = fixture.save_retry(task);
                let ids = [first.as_str(), second.as_str()];
                assert_ne!(first, second);
                fixture.assert_thread(task, &ids, &[&second]);
                deliver(store, repo, task).await;
                fixture.assert_thread(task, &ids, &[]);

                let owner = ActionOwner::Task(task.id.clone());
                crate::ops::tracker_events::refresh_repository(
                    store,
                    repo.to_str().unwrap(),
                    Scope::Only(&owner),
                )
                .await;
                fixture.assert_thread(task, &ids, &[]);
                let provider = state.lock().await;
                assert_eq!(provider.operations["SyncComment"], 2);
                assert_eq!(
                    provider
                        .operations
                        .get("CommentDelivery")
                        .copied()
                        .unwrap_or_default(),
                    usize::from(lose_reply)
                );
                assert_eq!(provider.comments.len(), 2);
                let actions = fixture.comment_actions(task);
                assert_eq!(actions.len(), 2);
                for ((action, comment), id) in actions.iter().zip(&provider.comments).zip(ids) {
                    assert_eq!(action.phase, ActionPhase::Confirmed);
                    assert_eq!(action.subject.as_deref(), Some(id));
                    assert_eq!(action.remote_id.as_deref(), Some(id));
                    assert_eq!(comment["id"], id);
                    assert_eq!(comment["body"], "retry");
                    assert_eq!(
                        comment["issue"]["id"],
                        task.tracker_id.as_ref().unwrap().as_str()
                    );
                }
            });
        });
    }
}
