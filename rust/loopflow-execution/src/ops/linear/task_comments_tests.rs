//! `lf steer` and `lf task report` against an isolated Linear GraphQL fixture.

use loopflow_model::comment::TaskCommentAuthor;

use std::sync::Arc;

use axum::{extract::State, routing::post, Json, Router};
use serde_json::{json, Value};
use tokio::sync::Mutex;

use super::{LinearTestContext, LINEAR_TEST_CONTEXT};
use crate::ops::task::task_comment_async;
use crate::store::{open_ephemeral_store, CredentialType, ProviderToken, StorageConfig};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Thread {
    Paged,
    Empty,
    MissingCursor,
    Failing,
}

struct Provider {
    thread: Thread,
    queries: Vec<String>,
    posted: Vec<Value>,
    lose_reply: bool,
}

const COMMENT_BOT: &str = "00000000-0000-4000-8000-000000000000";
const COMMENT_ONE: &str = "00000000-0000-4000-8000-000000000001";
const COMMENT_TWO: &str = "00000000-0000-4000-8000-000000000002";
const COMMENT_THREE: &str = "00000000-0000-4000-8000-000000000003";
const COMMENT_AFTER_RECONNECT: &str = "00000000-0000-4000-8000-000000000004";

fn comment(id: &str, created: Option<&str>, body: Option<&str>, user: Value) -> Value {
    let mut node = json!({"id": id, "updatedAt": "2026-09-25T09:00:00Z", "user": user});
    if let Some(created) = created {
        node["createdAt"] = json!(created);
    }
    if let Some(body) = body {
        node["body"] = json!(body);
    }
    node
}

/// One pass over the repository's queue, as a connected command makes.
async fn deliver(store: &crate::store::Store, repo: &std::path::Path) -> crate::ops::OpsResult<()> {
    crate::ops::tracker::drain::drain_repository(
        store,
        &repo.to_string_lossy(),
        crate::ops::tracker::drain::Scope::All,
    )
    .await
    .map(|_| ())
}

fn page(nodes: Vec<Value>, next: Option<&str>, has_next: bool) -> Value {
    json!({"nodes": nodes, "pageInfo": {"hasNextPage": has_next, "endCursor": next}})
}

async fn graphql(
    State(state): State<Arc<Mutex<Provider>>>,
    Json(request): Json<Value>,
) -> Json<Value> {
    let query = request["query"].as_str().unwrap().to_string();
    let vars = request["variables"].clone();
    let mut provider = state.lock().await;
    provider.queries.push(query.clone());
    let thread = provider.thread;
    let data = if query.contains("query ListTeams") {
        json!({"teams": {"nodes": [{"id":"team-1","name":"Fixture","key":"FIX",
            "description":"<!-- loopflow-repository: loopflowstudio/fixture -->"}]}})
    } else if query.contains("query ProjectOwnership") || query.contains("query TeamChanges") {
        // Comment delivery remains independent of unavailable repository inventory.
        return Json(json!({"errors":[{"message":"inventory unavailable"}]}));
    } else if query.contains("query IssueOwnership") {
        json!({"issue": {"id":"issue-uuid","identifier":"FIX-7","url":null,"title":"Comments",
            "description":"","completedAt": null, "dueDate": null, "parent":null,"prioritySortOrder":0.0,"sortOrder":0.0, "updatedAt":"2026-09-29T12:00:00.123Z","assignee":null,
            "state":{"type":"unstarted"},"team":{"id":"team-1"},
            "project":{"id":"project-1","name":"Project","description":"","content":"workflow: feature",
                "status":{"type":"started"},
                "teams":{"nodes":[{"id":"team-1"}]}}}})
    } else if query.contains("mutation SyncComment") {
        if thread == Thread::Failing {
            return Json(json!({"errors":[{"message":"offline"}]}));
        }
        let id = vars["id"].as_str().unwrap();
        if provider.posted.iter().any(|comment| comment["id"] == id) {
            return Json(json!({"errors":[{"message":"ID already exists"}]}));
        }
        provider.posted.push(comment(
            id,
            Some("2026-09-27T00:00:00Z"),
            vars["body"].as_str(),
            Value::Null,
        ));
        if provider.lose_reply {
            provider.lose_reply = false;
            return Json(json!({"errors":[{"message":"lost reply after commit"}]}));
        }
        json!({"commentCreate":{"comment":{"id":id}}})
    } else if query.contains("query CommentDelivery") {
        let mut comment = provider
            .posted
            .iter()
            .find(|c| c["id"] == vars["id"])
            .cloned()
            .unwrap_or(Value::Null);
        if !comment.is_null() {
            comment["issue"] = json!({"id":"issue-uuid"});
        }
        json!({"comment":comment})
    } else if query.contains("query IssueTrash") {
        json!({"issue": {"id": vars["id"], "updatedAt": "2026-09-24T12:00:00Z", "trashed": false}})
    } else if query.contains("query IssueEvent") {
        assert_eq!(
            vars["id"], "issue-uuid",
            "read uses the resolved provider UUID"
        );
        if thread == Thread::Failing {
            return Json(json!({"errors":[{"message":"rate limited"}]}));
        }
        let comments = match thread {
            Thread::Empty => page(provider.posted.clone(), None, false),
            _ => page(
                vec![comment(
                    COMMENT_THREE,
                    Some("2026-09-24T12:00:00Z"),
                    Some("Third, written last.\n\n```sh\nlf wave status\n```"),
                    json!({"id":"person-1","displayName":"Jack","name":"Jack H"}),
                )],
                Some("cursor-1"),
                true,
            ),
        };
        json!({"issue": {"updatedAt":"2026-09-25T09:00:00Z","title":"Comments",
            "description":"Current brief.","comments": comments}})
    } else if query.contains("query IssueComments") {
        let comments = match (thread, vars["after"].as_str()) {
            (Thread::MissingCursor, _) => page(vec![], None, true),
            (_, Some("cursor-1")) => page(
                vec![
                    comment(
                        COMMENT_ONE,
                        Some("2026-09-22T08:00:00Z"),
                        Some("- first\n  - nested\n\n[spec](https://example.com)\n\n<!-- loopflow-steer:legacy -->"),
                        json!({"id":"person-2","displayName":"Maya","name":null}),
                    ),
                    comment(COMMENT_BOT, None, None, Value::Null),
                ],
                Some("cursor-2"),
                true,
            ),
            (_, Some("cursor-2")) => page(
                vec![comment(
                    COMMENT_TWO,
                    Some("2026-09-23T08:00:00Z"),
                    Some("Keep the API.\n\n<!-- loopflow-requester:\"Jack\" -->\n\n<!-- loopflow-steer:x -->"),
                    Value::Null,
                )],
                None,
                false,
            ),
            other => panic!("unexpected continuation {other:?}"),
        };
        json!({"issue": {"comments": comments}})
    } else {
        panic!("unexpected fixture operation: {query}")
    };
    Json(json!({"data": data}))
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // isolates capture provenance
async fn task_comments_read_and_publish_without_starting_work() {
    let _lock = crate::journal::test_env_lock();
    let _ambient = crate::test_ambient::EnvGuard::new();
    let directory = tempfile::tempdir().unwrap();
    std::env::set_var("LF_HOME", directory.path());
    let repo = directory.path().join("repo");
    std::fs::create_dir_all(repo.join(".lf")).unwrap();
    std::fs::create_dir_all(repo.join(".lf/wave/product")).unwrap();
    std::fs::create_dir_all(repo.join(".lf/wave/other")).unwrap();
    for args in [
        vec!["init", "-q"],
        vec![
            "remote",
            "add",
            "origin",
            "https://github.com/loopflowstudio/fixture.git",
        ],
    ] {
        assert!(std::process::Command::new("git")
            .args(args)
            .current_dir(&repo)
            .status()
            .unwrap()
            .success());
    }
    std::fs::write(
        repo.join(".lf/config.yaml"),
        "planning:\n  provider: linear\n  team: team-1\n",
    )
    .unwrap();
    for wave in ["product", "other"] {
        std::fs::write(repo.join(format!(".lf/wave/{wave}/GOAL.md")), "Mandate.\n").unwrap();
    }
    let repo = std::fs::canonicalize(repo).unwrap();
    let database = directory.path().join("loopflow.db");
    let store = Arc::new(
        open_ephemeral_store(&StorageConfig::sqlite(database.clone()))
            .await
            .unwrap(),
    );
    store
        .upsert_provider_token(&ProviderToken {
            provider: "linear".into(),
            access_token: "fixture".into(),
            refresh_token: None,
            oauth_client_id: None,
            expires_at: None,
            login: None,
            updated_at: 1,
            credential_type: CredentialType::ApiKey,
        })
        .await
        .unwrap();
    for name in ["product", "other"] {
        let wave = crate::work::wave::Wave::new(
            loopflow_model::id::WaveId::new(),
            name.into(),
            repo.display().to_string(),
        );
        store.create_wave(&wave).await.unwrap();
        // Product's Project links Linear Project `project-1`; other's links none.
        if name == "product" {
            let project = serde_json::from_value(json!({
                "id": "project-1", "revision": null, "slug": "project", "name": "Project",
                "summary": "", "status": "started", "team_ids": ["team-1"]
            }))
            .unwrap();
            loopflow_storage::sqlite::linear_events::link_wave_project_in(
                &store.sqlite,
                wave.id(),
                &project,
                0,
                loopflow_storage::planning_sync::TrackerKind::Linear,
            )
            .unwrap();
        }
    }
    let provider = Arc::new(Mutex::new(Provider {
        thread: Thread::Paged,
        queries: Vec::new(),
        posted: Vec::new(),
        lose_reply: true,
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new()
        .route("/", post(graphql))
        .with_state(provider.clone());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let context = LinearTestContext {
        path: database,
        store: store.clone(),
        graphql_url: url,
    };
    LINEAR_TEST_CONTEXT
        .scope(context, async {
            let read = task_comment_async(&repo, None, "FIX-7", None, false)
                .await
                .unwrap();
            assert_eq!(read.identifier, "FIX-7");
            // Missing creation time sorts first; the rest follow when they were written.
            assert_eq!(
                read.comments
                    .iter()
                    .map(|c| c.id.as_str())
                    .collect::<Vec<_>>(),
                [COMMENT_BOT, COMMENT_ONE, COMMENT_TWO, COMMENT_THREE]
            );
            let bot = &read.comments[0];
            assert_eq!(bot.author, TaskCommentAuthor::Integration);
            assert_eq!((bot.body.as_str(), bot.created_at.as_deref()), ("", None));
            assert_eq!(
                read.comments[1].author,
                TaskCommentAuthor::Person {
                    name: Some("Maya".into())
                }
            );
            assert_eq!(
                read.comments[1].body,
                "- first\n  - nested\n\n[spec](https://example.com)\n\n<!-- loopflow-steer:legacy -->"
            );
            // An explicit steer through an integration still speaks for its requester.
            assert_eq!(
                read.comments[2].author,
                TaskCommentAuthor::Person {
                    name: Some("Jack".into())
                }
            );
            assert!(read.comments[3].body.ends_with("```sh\nlf wave status\n```"));
            assert_eq!(
                read.comments[3].created_at.as_deref(),
                Some("2026-09-24T12:00:00Z")
            );

            let wrong_wave = task_comment_async(&repo, Some("other"), "FIX-7", None, false)
                .await.unwrap_err();
            assert!(wrong_wave.to_string().contains("requested Wave does not own Task"));

            provider.lock().await.thread = Thread::MissingCursor;
            let truncated = task_comment_async(&repo, None, "FIX-7", None, false).await.unwrap();
            assert!(truncated.refresh_error.unwrap().contains("continuation cursor"));
            assert_eq!(truncated.comments, read.comments);

            let task = store.get_task_by_issue("FIX-7").await.unwrap().unwrap();
            rusqlite::Connection::open(directory.path().join("loopflow.db")).unwrap()
                .execute("INSERT INTO tracker_actions(id,task_id,kind,value_json,base_json,phase,tracker,error,sent_at,looked_at)
                    VALUES('00000000-0000-4000-8000-00000000c0de',?1,'state',
                        '{\"field\":\"disposition\",\"value\":{\"planning_state\":\"completed\",\"planning_completed\":true,\"planning_completed_at\":null}}',
                        '{\"revision\":\"2026-09-29T12:00:00.123Z\",\"value\":{\"field\":\"disposition\",\"value\":{\"planning_state\":\"unstarted\",\"planning_completed\":false,\"planning_completed_at\":null}}}',
                        'sent','linear','unrelated completion remains pending',unixepoch(),unixepoch())",
                    [task.id.as_str()]).unwrap();
            provider.lock().await.thread = Thread::Failing;
            let saved = task_comment_async(&repo, None, "FIX-7", Some("Keep the public name"), true)
                .await.unwrap();
            assert_eq!(saved.comments.len(), 5);
            assert_eq!(saved.pending_sync.len(), 1);
            let id = saved.pending_sync[0].clone();
            assert!(provider.lock().await.posted.is_empty());
            assert!(!store.task_owned(&task.id).await.unwrap());
            deliver(&store, &repo).await.unwrap();
            assert_eq!(store.sqlite.pending_task_comments(&task.id).unwrap().len(), 1);
            let saved_steers = store.task_steers(&task.id).await.unwrap();

            provider.lock().await.thread = Thread::Empty;
            // A failed comment resends once its window has passed.
            rusqlite::Connection::open(directory.path().join("loopflow.db")).unwrap()
                .execute("UPDATE tracker_actions SET sent_at=sent_at-600 WHERE kind='comment'", [])
                .unwrap();
            // The provider commits but loses its first reply. Concurrent catch-up
            // keeps the same UUID and confirms the exact issue and body.
            let (one, two) = tokio::join!(
                deliver(&store, &repo),
                deliver(&store, &repo),
            );
            one.unwrap(); two.unwrap();
            assert_eq!(provider.lock().await.posted.len(), 1);
            assert_eq!(provider.lock().await.posted[0]["id"], id);
            assert!(store.sqlite.pending_task_comments(&task.id).unwrap().is_empty());
            crate::ops::tracker_events::refresh_task_comments(&store, &task).await.unwrap();
            crate::ops::tracker_events::refresh_task_comments(&store, &task).await.unwrap();
            assert_eq!(store.task_steers(&task.id).await.unwrap(), saved_steers);
            assert_eq!(store.task_comments(&task.id).unwrap().comments.len(), 5);

            provider.lock().await.posted.push(comment(COMMENT_AFTER_RECONNECT,
                Some("2026-09-27T00:00:01Z"), Some("Keep inbound independent"),
                json!({"id":"person-1","displayName":"Maya","name":null})));
            crate::ops::tracker_events::refresh_task_comments(&store, &task).await.unwrap();
            // Keep this create pending deliberately; connected saves may deliver immediately.
            provider.lock().await.thread = Thread::Failing;
            let saved = task_comment_async(&repo, None, "FIX-7", Some("Local value survives"), true)
                .await.unwrap();
            let collision = saved.pending_sync[0].clone();
            provider.lock().await.thread = Thread::Empty;
            provider.lock().await.posted.push(comment(&collision,
                Some("2026-09-27T00:00:03Z"), Some("Provider value survives"),
                json!({"id":"person-1","displayName":"Maya","name":null})));
            crate::ops::tracker_events::refresh_task_comments(&store, &task).await.unwrap();
            deliver(&store, &repo).await.unwrap();
            let conflict = store.task_comments(&task.id).unwrap();
            assert!(conflict.conflicts[&collision].starts_with("Local value survives"));
            assert!(conflict.comments.iter().find(|c| c.id == collision).unwrap().body == "Provider value survives");
            assert!(!conflict.pending_sync.contains(&collision));
            // A late acknowledgement records delivery, not authority to discard
            // the newer remote value acquired while the create was in flight.
            crate::ops::tracker_events::refresh_task_comments(&store, &task).await.unwrap();
            assert_eq!(store.task_comments(&task.id).unwrap().conflicts, conflict.conflicts);

            // An acknowledged create with a retained collision must not hide
            // newer provider direction as an echo of the saved local body.
            {
                let mut remote = provider.lock().await;
                let amended = remote.posted.iter_mut().find(|c| c["id"] == collision).unwrap();
                amended["body"] = json!("Provider correction survives");
                amended["updatedAt"] = json!("2026-09-25T09:00:01Z");
            }
            crate::ops::tracker_events::refresh_task_comments(&store, &task).await.unwrap();
            assert_eq!(store.task_comments(&task.id).unwrap().comments.iter().find(|c| c.id == collision).unwrap().body, "Provider correction survives");
            assert!(store.task_steers(&task.id).await.unwrap().iter().any(|steer| steer.text.contains("Provider correction survives")));

            let before_retry = store.task_steers(&task.id).await.unwrap();
            let posted_before = provider.lock().await.posted.len();
            deliver(&store, &repo).await.unwrap();
            crate::ops::tracker_events::refresh_task_comments(&store, &task).await.unwrap();
            assert!(store.sqlite.pending_task_comments(&task.id).unwrap().is_empty());
            assert_eq!(provider.lock().await.posted.len(), posted_before);
            assert_eq!(store.task_steers(&task.id).await.unwrap(), before_retry);


            let delivered = store.task_steers(&task.id).await.unwrap();
            assert_eq!(delivered.iter().filter(|steer| steer.text.contains(COMMENT_AFTER_RECONNECT)).count(), 1);
            assert!(matches!(store.get_task(&task.id).await.unwrap().unwrap().tracker_writeback,
                loopflow_storage::work::task::LinearWritebackState::Pending {
                    operation: loopflow_storage::work::task::LinearWritebackOperation::CompleteTask, ..
                }));
            assert!(!store.task_owned(&task.id).await.unwrap());

        })
        .await;
    server.abort();

    // Reading a thread leaves the existing Wave inventory unchanged.
    assert_eq!(store.list_waves(None).await.unwrap().len(), 2);
}
