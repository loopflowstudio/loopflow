//! Task planning through the Asana provider against a stateful Asana stand-in.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::ops::tracker::drain::{drain_repository, Scope};
use crate::ops::tracker_events::{refresh_repository, refresh_task_comments};
use axum::extract::{Path as Segment, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Json;
use loopflow_storage::sqlite::tracker_actions::{ActionOwner, ActionPhase, Resolution};
use loopflow_storage::work::task::Task;
use serde_json::{json, Value};
use tokio::sync::Mutex;

use super::test_fixture::{now, token, Fixture, PlanningEnvironment};
use super::LINEAR_TEST_CONTEXT;

const TEAM: &str = "1100000000000001";
/// The gid the stand-in gives the repository's team project when Loopflow creates it.
const PROJECT: &str = "1200000000000001";

#[derive(Clone, Copy, PartialEq, Eq)]
enum StoryFailure {
    BeforeAppend,
    AfterAppend,
    RateLimit,
}

#[derive(Default)]
struct Asana {
    /// The team's projects.
    projects: Vec<Value>,
    tasks: BTreeMap<String, Value>,
    stories: BTreeMap<String, Vec<Value>>,
    story_posts: usize,
    story_reads: usize,
    next_story_failure: Option<StoryFailure>,
    creations: usize,
    clock: u32,
    offline: bool,
    lose_next_update: bool,
    project_listing_unavailable: bool,
}

impl Asana {
    fn tick(&mut self) -> String {
        self.clock += 1;
        format!("2026-10-19T12:00:{:02}.000Z", self.clock)
    }
}

type Shared = Arc<Mutex<Asana>>;

fn external(gid: &str) -> String {
    gid.strip_prefix("external:")
        .expect("Loopflow addresses tasks by external identity")
        .to_string()
}

/// A task addressed by `external:<id>` or by Asana's own gid.
fn key(asana: &Asana, gid: &str) -> Option<String> {
    match gid.strip_prefix("external:") {
        Some(id) => asana.tasks.contains_key(id).then(|| id.to_string()),
        None => owner(asana, gid),
    }
}

/// Asana lists stories only under its own task gid.
fn owner(asana: &Asana, gid: &str) -> Option<String> {
    asana
        .tasks
        .iter()
        .find(|(_, task)| task["gid"] == gid)
        .map(|(id, _)| id.clone())
}

fn data(value: Value) -> Response {
    Json(json!({ "data": value })).into_response()
}

fn missing() -> Response {
    (
        StatusCode::NOT_FOUND,
        Json(json!({"errors":[{"message":"task: Unknown object"}]})),
    )
        .into_response()
}

async fn create(State(state): State<Shared>, Json(body): Json<Value>) -> Response {
    let mut asana = state.lock().await;
    if asana.offline {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let input = &body["data"];
    let id = input["external"]["gid"].as_str().unwrap().to_string();
    let modified = asana.tick();
    let task = json!({
        "gid": format!("9{}", asana.creations), "external": {"gid": id, "data": null},
        "name": input["name"], "html_notes": input["html_notes"],
        "completed": input["completed"].as_bool().unwrap_or(false), "completed_at": null,
        "modified_at": modified, "permalink_url": format!("https://app.asana.com/0/{PROJECT}/{id}"),
        "due_on": input["due_on"], "assignee": null, "parent": input["parent"],
        "memberships": input["projects"].as_array().unwrap().iter()
            .map(|project| json!({"project": {"gid": project}})).collect::<Vec<_>>(),
    });
    asana.creations += 1;
    asana.tasks.insert(id, task.clone());
    data(task)
}

async fn read(State(state): State<Shared>, Segment(gid): Segment<String>) -> Response {
    let asana = state.lock().await;
    if asana.offline {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    match asana.tasks.get(&external(&gid)) {
        Some(task) => data(task.clone()),
        None => missing(),
    }
}

async fn update(
    State(state): State<Shared>,
    Segment(gid): Segment<String>,
    Json(body): Json<Value>,
) -> Response {
    let mut asana = state.lock().await;
    if asana.offline {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let modified = asana.tick();
    let Some(mut id) = key(&asana, &gid) else {
        return missing();
    };
    // Claiming a task created in Asana files it under its new Loopflow identity.
    if let Some(claimed) = body["data"]["external"]["gid"].as_str() {
        let task = asana.tasks.remove(&id).unwrap();
        let thread = asana.stories.remove(&id);
        id = claimed.to_string();
        asana.tasks.insert(id.clone(), task);
        if let Some(thread) = thread {
            asana.stories.insert(id.clone(), thread);
        }
    }
    let task = asana.tasks.get_mut(&id).unwrap();
    for (field, value) in body["data"].as_object().unwrap() {
        task[field] = value.clone();
    }
    task["modified_at"] = json!(modified);
    task["completed_at"] = if task["completed"] == true {
        json!(modified)
    } else {
        Value::Null
    };
    let body = task.clone();
    if std::mem::take(&mut asana.lose_next_update) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    data(body)
}

async fn team_projects(State(state): State<Shared>, Segment(team): Segment<String>) -> Response {
    assert_eq!(team, TEAM);
    let asana = state.lock().await;
    if asana.project_listing_unavailable {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    data(json!(asana.projects))
}

async fn create_project(
    State(state): State<Shared>,
    Segment(team): Segment<String>,
    Json(body): Json<Value>,
) -> Response {
    assert_eq!(team, TEAM);
    let mut asana = state.lock().await;
    let gid = format!("12000000000000{:02}", asana.projects.len() + 1);
    let modified = asana.tick();
    let project = json!({"gid": gid, "name": body["data"]["name"],
        "html_notes": body["data"]["html_notes"], "modified_at": modified});
    asana.projects.push(project.clone());
    data(project)
}

/// `addProject` and `removeProject`, by Asana's own task gid.
async fn membership(
    State(state): State<Shared>,
    Segment((gid, action)): Segment<(String, String)>,
    Json(body): Json<Value>,
) -> Response {
    let mut asana = state.lock().await;
    let modified = asana.tick();
    let Some(id) = owner(&asana, &gid) else {
        return missing();
    };
    let project = body["data"]["project"].clone();
    let task = asana.tasks.get_mut(&id).unwrap();
    let memberships = task["memberships"].as_array_mut().unwrap();
    memberships.retain(|member| member["project"]["gid"] != project);
    if action == "addProject" {
        memberships.push(json!({"project": {"gid": project}}));
    }
    task["modified_at"] = json!(modified);
    data(json!({}))
}

async fn project_tasks(
    State(state): State<Shared>,
    Segment(project): Segment<String>,
    Query(query): Query<BTreeMap<String, String>>,
) -> Response {
    let asana = state.lock().await;
    if asana.offline {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let tasks = asana
        .tasks
        .values()
        .filter(|task| {
            task["memberships"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["project"]["gid"] == project)
                && query
                    .get("modified_since")
                    .is_none_or(|since| task["modified_at"].as_str().unwrap() >= since.as_str())
        })
        .collect::<Vec<_>>();
    data(json!(tasks))
}

async fn remove(State(state): State<Shared>, Segment(gid): Segment<String>) -> Response {
    match state.lock().await.tasks.remove(&external(&gid)) {
        Some(_) => data(json!({})),
        None => missing(),
    }
}

async fn stories(State(state): State<Shared>, Segment(gid): Segment<String>) -> Response {
    let mut asana = state.lock().await;
    asana.story_reads += 1;
    let Some(id) = owner(&asana, &gid) else {
        return missing();
    };
    data(json!(asana.stories.get(&id).cloned().unwrap_or_default()))
}

async fn comment(
    State(state): State<Shared>,
    Segment(gid): Segment<String>,
    Json(body): Json<Value>,
) -> Response {
    let mut asana = state.lock().await;
    asana.story_posts += 1;
    let failure = asana.next_story_failure.take();
    match failure {
        Some(StoryFailure::BeforeAppend) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
        Some(StoryFailure::RateLimit) => return StatusCode::TOO_MANY_REQUESTS.into_response(),
        _ => {}
    }
    let created = asana.tick();
    let id = external(&gid);
    let thread = asana.stories.entry(id).or_default();
    let story = json!({
        "gid": format!("8{}", thread.len()), "created_at": created,
        "html_text": body["data"]["html_text"], "resource_subtype": "comment_added",
        "created_by": {"gid": "100", "name": "Loopflow"},
    });
    thread.push(story.clone());
    if failure == Some(StoryFailure::AfterAppend) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    data(story)
}

async fn delete_project(State(state): State<Shared>, Segment(gid): Segment<String>) -> Response {
    let mut asana = state.lock().await;
    asana.projects.retain(|p| p["gid"] != gid);
    data(json!({}))
}

#[test]
fn asana_uuidv8_roundtrip_and_cleanup() {
    let _lock = crate::journal::test_env_lock();
    let _restore = PlanningEnvironment::isolate();
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let state = Shared::default();
        let (url, server) = serve(state.clone()).await;
        crate::ops::task::provider_admission::roundtrip(
            loopflow_storage::planning_sync::TrackerKind::Asana,
            TEAM,
            &url,
            "fixture",
        )
        .await;
        server.abort();
        let saved = state.lock().await;
        assert_eq!(saved.creations, 1);
        assert!(saved.tasks.is_empty());
        assert!(saved.projects.is_empty());
    });
}

async fn serve(state: Shared) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = axum::Router::new()
        .route(
            "/teams/{team}/projects",
            get(team_projects).post(create_project),
        )
        .route("/tasks", axum::routing::post(create))
        .route("/projects/{project}", axum::routing::delete(delete_project))
        .route("/projects/{project}/tasks", get(project_tasks))
        .route("/tasks/{gid}", get(read).put(update).delete(remove))
        .route("/tasks/{gid}/stories", get(stories).post(comment))
        .route("/tasks/{gid}/{action}", axum::routing::post(membership))
        .with_state(state);
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, server)
}

async fn asana_repo(fixture: &Fixture) -> PathBuf {
    let (repo, _) = fixture.local_planning_repo().await;
    std::fs::write(
        repo.join(".lf/config.yaml"),
        format!("planning:\n  provider: asana\n  team: \"https://app.asana.com/0/team/{TEAM}/overview\"\n"),
    )
    .unwrap();
    let mut credential = token("asana-access", "asana-refresh", now() + 86_400);
    credential.provider = "asana".into();
    fixture
        .store
        .upsert_provider_token(&credential)
        .await
        .unwrap();
    repo
}

fn with_asana(test: impl FnOnce(&tokio::runtime::Runtime, &Fixture, &Path, Shared)) {
    let _lock = crate::journal::test_env_lock();
    let _restore = PlanningEnvironment::isolate();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let fixture = runtime.block_on(Fixture::new());
    std::env::set_var("LF_HOME", fixture.directory.path());
    let repo = runtime.block_on(asana_repo(&fixture));
    let state = Shared::default();
    let (url, server) = runtime.block_on(serve(state.clone()));
    LINEAR_TEST_CONTEXT.sync_scope(fixture.context(&url), || {
        test(&runtime, &fixture, &repo, state)
    });
    server.abort();
}

fn mirrored(runtime: &tokio::runtime::Runtime, state: &Shared, id: &str) -> Value {
    runtime.block_on(state.lock()).tasks[id].clone()
}

#[test]
fn fresh_home_sync_reports_unsaved_asana_task() {
    with_asana(|_, fixture, repo, _| {
        let error = crate::ops::tracker::sync_work(repo, "123").unwrap_err();
        assert!(
            error
                .to_string()
                .contains("Asana Tasks are not fetched yet"),
            "{error}"
        );
        assert!(fixture
            .store
            .sqlite
            .work_at(repo.to_str().unwrap(), "123")
            .unwrap()
            .is_none());
    });
}

#[test]
fn asana_task_create_mirrors_task_under_its_loopflow_identity() {
    with_asana(|runtime, fixture, repo, state| {
        let saved = crate::ops::task::task_create(
            repo,
            None,
            Some("Ship the Asana provider".into()),
            Some("Mirror **Tasks** into Asana".into()),
            crate::ops::task::TaskAdoptionOptions::default(),
            Default::default(),
            None,
        )
        .unwrap();
        let id = saved
            .tracker_id
            .as_ref()
            .expect("Task reached Asana")
            .as_str();
        // Asana has no ticket numbers; the Task keeps Loopflow's own identifier.
        assert_eq!(saved.identifier, &id.replace('-', "")[..6]);
        let detail = fixture
            .store
            .sqlite
            .work_detail(repo.to_str(), None, &saved.identifier)
            .unwrap()
            .unwrap();
        assert_eq!(detail.work.tracker.unwrap().identifier, None);
        let task = mirrored(runtime, &state, id);
        assert_eq!(task["name"], "Ship the Asana provider");
        // The Task lives in the team project Loopflow made for the repository.
        let projects = runtime.block_on(state.lock()).projects.clone();
        let team: Vec<_> = projects.iter().filter(|p| p["name"] == "fixture").collect();
        assert_eq!(team.len(), 1);

        assert_eq!(
            task["memberships"],
            json!([{"project": {"gid": team[0]["gid"]}}])
        );
        // Asana renders rich text, so markdown arrives formatted.
        assert_eq!(
            task["html_notes"],
            "<body>Mirror <strong>Tasks</strong> into Asana</body>"
        );
        assert_eq!(task["completed"], false);
    });
}

#[test]
fn asana_follow_up_is_created_as_a_subtask_of_its_parent() {
    with_asana(|runtime, _fixture, repo, state| {
        let file = |title: &str, parent: Option<&Task>| {
            crate::ops::task::task_create(
                repo,
                None,
                Some(title.into()),
                Some("Brief".into()),
                crate::ops::task::TaskAdoptionOptions::default(),
                parent.map(|parent| parent.identifier.clone()),
                None,
            )
            .unwrap()
        };
        let parent = file("Parent", None);
        let child = file("Follow-up", Some(&parent));
        let asana =
            |task: &Task| mirrored(runtime, &state, task.tracker_id.as_ref().unwrap().as_str());
        assert_eq!(asana(&child)["parent"], asana(&parent)["gid"]);
        // Asana's answer does not say what the parent is; the link stands.
        assert_eq!(child.parent_task_id, Some(parent.id));
    });
}

fn comment_task(repo: &Path, title: &str) -> Task {
    crate::ops::task::task_create(
        repo,
        None,
        Some(title.into()),
        None,
        Default::default(),
        None,
        None,
    )
    .unwrap()
}

#[test]
fn asana_status_title_and_comments_write_back_to_the_mirrored_task() {
    with_asana(|runtime, fixture, repo, state| {
        let saved = comment_task(repo, "Write back");
        let id = saved.tracker_id.as_ref().unwrap().as_str();

        crate::ops::task::task_complete(repo, saved.id.as_str(), None, None).unwrap();
        assert_eq!(mirrored(runtime, &state, id)["completed"], true);

        crate::ops::task::task_reopen(saved.id.as_str(), None).unwrap();
        assert_eq!(mirrored(runtime, &state, id)["completed"], false);

        crate::ops::task::task_edit(
            repo,
            saved.id.as_str(),
            None,
            loopflow_storage::work::task::TaskUpdate {
                title: Some("Write back, renamed".into()),
                ..Default::default()
            },
            None,
        )
        .unwrap();
        assert_eq!(mirrored(runtime, &state, id)["name"], "Write back, renamed");

        crate::ops::task::task_comment(
            repo,
            saved.id.as_str(),
            None,
            Some("Delivered **once**"),
            false,
        )
        .unwrap();
        let original = fixture.store.task_comments(&saved.id).unwrap().comments;
        assert!(original[0].body.contains("<!-- loopflow-steer:"));
        // A later delivery pass and observation neither repost nor echo it.
        runtime.block_on(crate::ops::tracker_events::sync_repository(
            &fixture.store,
            repo.to_str().unwrap(),
        ));
        runtime
            .block_on(refresh_task_comments(&fixture.store, &saved))
            .unwrap();
        let thread = runtime.block_on(state.lock()).stories[id].clone();
        assert_eq!(thread.len(), 1);
        assert_eq!(
            thread[0]["html_text"],
            "<body>Delivered <strong>once</strong></body>"
        );
        let comments = fixture.store.task_comments(&saved.id).unwrap();
        assert_eq!(comments.comments, original);
        assert!(comments.pending_sync.is_empty());
    });
}

#[test]
fn asana_acknowledges_an_edit_whose_html_round_trip_changes_the_markdown() {
    use loopflow_storage::work::task::TaskUpdate;

    with_asana(|_, fixture, repo, _| {
        let task = crate::ops::task::task_create(
            repo,
            None,
            Some("Track description".into()),
            None,
            Default::default(),
            Default::default(),
            None,
        )
        .unwrap();
        let saved = crate::ops::task::task_edit(
            repo,
            task.id.as_str(),
            None,
            TaskUpdate {
                description: Some("A paragraph.\n\n".into()),
                ..Default::default()
            },
            None,
        )
        .unwrap();
        assert!(saved.sync.actions.is_empty(), "{:?}", saved.sync.actions);
        let sqlite = &fixture.store.sqlite;
        let actions = sqlite
            .tracker_actions_for(&ActionOwner::Task(task.id.clone()))
            .unwrap();
        assert_eq!(actions.last().unwrap().phase, ActionPhase::Confirmed);
        assert_eq!(
            sqlite.task(&task.id).unwrap().unwrap().description,
            "A paragraph."
        );
    });
}

#[test]
fn asana_confirms_field_edits_when_the_project_lookup_fails() {
    use loopflow_storage::work::task::TaskUpdate;

    with_asana(|runtime, _fixture, repo, state| {
        let task = crate::ops::task::task_create(
            repo,
            None,
            Some("Old title".into()),
            None,
            Default::default(),
            Default::default(),
            None,
        )
        .unwrap();
        runtime.block_on(state.lock()).project_listing_unavailable = true;
        let saved = crate::ops::task::task_edit(
            repo,
            task.id.as_str(),
            None,
            TaskUpdate {
                title: Some("New title".into()),
                description: Some("New notes".into()),
                ..Default::default()
            },
            None,
        )
        .unwrap();

        assert!(saved.sync.actions.is_empty(), "{:?}", saved.sync.actions);
        let remote = mirrored(runtime, &state, task.tracker_id.as_ref().unwrap().as_str());
        assert_eq!(remote["name"], "New title");
        assert_eq!(remote["html_notes"], "<body>New notes</body>");
    });
}

#[test]
fn asana_readback_retires_a_rendered_edit_and_sends_the_next_one() {
    use loopflow_storage::work::task::TaskUpdate;

    with_asana(|runtime, fixture, repo, state| {
        let saved = crate::ops::task::task_create(
            repo,
            None,
            Some("Track description".into()),
            None,
            Default::default(),
            Default::default(),
            None,
        )
        .unwrap();
        let id = saved.tracker_id.as_ref().unwrap().as_str();
        let sqlite = &fixture.store.sqlite;
        let owner = ActionOwner::Task(saved.id.clone());
        let edit = |description: &str| {
            let revision = sqlite.task(&saved.id).unwrap().unwrap().revision;
            sqlite
                .edit_task(
                    &saved.id,
                    revision,
                    &TaskUpdate {
                        description: Some(description.into()),
                        ..Default::default()
                    },
                )
                .unwrap();
        };
        let action = || sqlite.tracker_actions_for(&owner).unwrap().pop().unwrap();
        runtime.block_on(state.lock()).lose_next_update = true;
        edit("First edit");
        crate::ops::tracker::sync_work(repo, saved.id.as_str()).unwrap();
        let first = action();
        assert_eq!(first.phase, ActionPhase::Sent);

        edit("Second edit");
        runtime.block_on(async {
            let mut provider = state.lock().await;
            let revision = provider.tick();
            let remote = provider.tasks.get_mut(id).unwrap();
            remote["html_notes"] = json!("<body><strong>First edit</strong></body>");
            remote["modified_at"] = json!(revision);
        });
        let result = crate::ops::tracker::sync_work(repo, saved.id.as_str()).unwrap();
        assert!(result.contains("description · retired"), "{result}");
        assert_eq!(
            sqlite.tracker_action(&first.id).unwrap().unwrap().phase,
            ActionPhase::Retired
        );
        assert_eq!(action().phase, ActionPhase::Confirmed);
        assert!(mirrored(runtime, &state, id)["html_notes"]
            .as_str()
            .unwrap()
            .contains("Second edit"));
        assert_eq!(
            sqlite.task(&saved.id).unwrap().unwrap().description,
            "Second edit"
        );
    });
}

#[test]
fn asana_outage_keeps_the_local_save_and_publishes_once_on_retry() {
    with_asana(|runtime, fixture, repo, state| {
        runtime.block_on(state.lock()).offline = true;
        let saved = crate::ops::task::task_create(
            repo,
            None,
            Some("Saved offline".into()),
            None,
            crate::ops::task::TaskAdoptionOptions::default(),
            Default::default(),
            None,
        )
        .unwrap();
        assert!(saved.tracker_id.is_none());

        runtime.block_on(state.lock()).offline = false;
        runtime.block_on(crate::ops::tracker_events::sync_repository(
            &fixture.store,
            repo.to_str().unwrap(),
        ));
        let task = runtime
            .block_on(fixture.store.get_task(&saved.id))
            .unwrap()
            .unwrap();
        assert!(task.tracker_id.is_some());
        assert_eq!(runtime.block_on(state.lock()).creations, 1);
    });
}

#[test]
fn asana_comments_and_edits_by_people_become_task_direction() {
    with_asana(|runtime, fixture, repo, state| {
        let saved = comment_task(repo, "Take direction");
        let id = saved.tracker_id.clone().unwrap().as_str().to_string();
        let refresh = || {
            runtime
                .block_on(refresh_task_comments(&fixture.store, &saved))
                .unwrap()
        };
        refresh();
        runtime.block_on(async {
            let mut asana = state.lock().await;
            let created = asana.tick();
            asana.stories.entry(id.clone()).or_default().push(json!({
                "gid": "7001", "created_at": created,
                "html_text": "<body>Also cover <em>retries</em></body>",
                "resource_subtype": "comment_added",
                "created_by": {"gid": "1204429107704617", "name": "Jack Heart"},
            }));
            let modified = asana.tick();
            let task = asana.tasks.get_mut(&id).unwrap();
            task["name"] = json!("Take direction from Asana");
            task["modified_at"] = json!(modified);
        });
        refresh();
        let steers = runtime
            .block_on(fixture.store.task_steers(&saved.id))
            .unwrap();
        assert!(steers
            .iter()
            .any(|steer| steer.text.contains("Also cover *retries*")
                && steer.text.contains("Jack Heart")));
        assert!(steers
            .iter()
            .any(|steer| steer.text.contains("Take direction from Asana")));
        let local = runtime
            .block_on(fixture.store.get_task(&saved.id))
            .unwrap()
            .unwrap();
        assert_eq!(local.title, "Take direction from Asana");
    });
}

#[test]
fn asana_tasks_coworkers_create_become_tasks() {
    with_asana(|runtime, fixture, repo, state| {
        runtime.block_on(async {
            let mut asana = state.lock().await;
            // The team already has the repository's project, beside others.
            asana.projects = vec![
                json!({"gid": "1200000000000009", "name": "Roadmap"}),
                json!({"gid": PROJECT, "name": "fixture"}),
            ];
            let modified = asana.tick();
            asana.tasks.insert(
                "coworker".into(),
                json!({
                    "gid": "7100", "external": null, "name": "Filed in Asana",
                    "html_notes": "<body>From the <strong>meeting</strong></body>",
                    "completed": false, "completed_at": null, "modified_at": modified,
                    "permalink_url": "https://app.asana.com/0/1/7100", "due_on": null,
                    "assignee": null, "memberships": [{"project": {"gid": PROJECT}}],
                }),
            );
        });
        runtime.block_on(crate::ops::tracker_events::sync_repository(
            &fixture.store,
            repo.to_str().unwrap(),
        ));
        let tasks = runtime.block_on(fixture.store.list_tasks(None)).unwrap();
        let task = tasks
            .iter()
            .find(|task| task.title == "Filed in Asana")
            .expect("the Asana task became a Task");
        assert_eq!(task.description, "From the **meeting**");
        // Asana now carries the Loopflow identity every machine derives.
        let asana = runtime.block_on(state.lock());
        let id = task.tracker_id.as_ref().unwrap().as_str();
        assert_eq!(asana.tasks[id]["external"]["gid"], id);
        // The existing team project was reused. The fixture Wave's Project is
        // made only by a command on that Wave or a Task sent into it.
        assert_eq!(asana.projects.len(), 2);
        assert_eq!(
            asana
                .projects
                .iter()
                .filter(|p| p["name"] == "fixture")
                .count(),
            1
        );
    });
}

#[test]
fn asana_tasks_coworkers_delete_leave_the_plan() {
    with_asana(|runtime, fixture, repo, state| {
        let saved = crate::ops::task::task_create(
            repo,
            None,
            Some("Deleted in Asana".into()),
            None,
            crate::ops::task::TaskAdoptionOptions::default(),
            Default::default(),
            None,
        )
        .unwrap();
        let id = saved.tracker_id.clone().unwrap().as_str().to_string();
        runtime.block_on(state.lock()).tasks.remove(&id);
        let task = runtime
            .block_on(fixture.store.get_task(&saved.id))
            .unwrap()
            .unwrap();
        runtime
            .block_on(crate::ops::tracker_events::refresh_task_comments(
                &fixture.store,
                &task,
            ))
            .unwrap();
        let tasks = runtime.block_on(fixture.store.list_tasks(None)).unwrap();
        assert!(tasks.iter().all(|task| task.id != saved.id));
    });
}

#[test]
fn asana_new_wave_save_spends_one_deadline() {
    with_asana(|runtime, fixture, repo, state| {
        // Every request to the stand-in waits for this lock.
        let _stall = runtime.block_on(state.lock());
        fixture.assert_pending_wave_task(repo, "Asana");
    });
}

#[test]
fn asana_only_creates_work_projects_on_request() {
    with_asana(|runtime, fixture, repo, state| {
        let unlinked = crate::ops::task::task_create(
            repo,
            Some("unlinked"),
            Some("Repository work".into()),
            None,
            crate::ops::task::TaskAdoptionOptions::default(),
            Default::default(),
            None,
        )
        .unwrap();
        {
            let asana = runtime.block_on(state.lock());
            assert_eq!(asana.projects.len(), 1);
            let issue = &asana.tasks[unlinked.tracker_id.as_ref().unwrap().as_str()];
            assert_eq!(
                issue["memberships"][0]["project"]["gid"],
                asana.projects[0]["gid"]
            );
        }
        let wave = crate::work::wave::bootstrap::ensure_wave(
            &fixture.store.sqlite,
            repo.to_str().unwrap(),
            "product",
        )
        .unwrap();
        runtime
            .block_on(crate::ops::tracker::create_wave_project(
                &fixture.store,
                repo,
                &wave,
            ))
            .unwrap();
        let saved = crate::ops::task::task_create(
            repo,
            Some("product"),
            Some("Planned work".into()),
            None,
            crate::ops::task::TaskAdoptionOptions::default(),
            Default::default(),
            None,
        )
        .unwrap();
        let id = saved
            .tracker_id
            .clone()
            .expect("the Task reached Asana after its Project");
        let project = runtime
            .block_on(
                fixture
                    .store
                    .get_project(saved.project_id.as_ref().unwrap()),
            )
            .unwrap()
            .unwrap();
        let mirrored = project
            .tracker_id
            .clone()
            .expect("the Project reached Asana");
        let (repository, wave_project, task) = runtime.block_on(async {
            let asana = state.lock().await;
            let repository = asana
                .projects
                .iter()
                .find(|candidate| candidate["name"] == "fixture")
                .cloned()
                .unwrap();
            let wave_project = asana
                .projects
                .iter()
                .find(|candidate| candidate["name"] == project.name)
                .cloned()
                .expect("the Wave Project is an Asana project in the team");
            (repository, wave_project, asana.tasks[id.as_str()].clone())
        });
        // Asana projects take no caller ID; the notes' last line carries it.
        assert!(wave_project["html_notes"]
            .as_str()
            .unwrap()
            .contains(&format!("Loopflow ID: {}", mirrored.as_str())));
        let members: Vec<&Value> = task["memberships"]
            .as_array()
            .unwrap()
            .iter()
            .map(|member| &member["project"]["gid"])
            .collect();
        assert_eq!(members, [&repository["gid"], &wave_project["gid"]]);

        {
            let mut asana = runtime.block_on(state.lock());
            let modified = asana.tick();
            let task = asana.tasks.get_mut(id.as_str()).unwrap();
            task["name"] = json!("Updated in Asana");
            task["modified_at"] = json!(modified);
        }
        crate::ops::tracker::sync_work(repo, project.wave_id.as_str()).unwrap();
        let local = runtime
            .block_on(fixture.store.get_task(&saved.id))
            .unwrap()
            .unwrap();
        assert_eq!(local.title, "Updated in Asana");
        assert_eq!(local.project_id, saved.project_id);
    });
}

#[test]
fn existing_asana_projects_take_nested_work_by_gid() {
    use loopflow_model::id::WorkId;
    use loopflow_model::plan::PlanField;
    use loopflow_storage::planning_sync::TrackerKind::Asana;

    with_asana(|runtime, fixture, repo, state| {
        let path = repo.to_str().unwrap();
        let id = WorkId::new();
        let gid = "1200000000000099";
        runtime.block_on(async {
            state.lock().await.projects.push(json!({
                "gid":gid,"name":"Existing","html_notes":"<body>Existing Project</body>",
                "permalink_url":format!("https://app.asana.com/0/{gid}/list")
            }));
            let sqlite = &fixture.store.sqlite;
            let root = sqlite.repository_id(path).unwrap().unwrap();
            let work = sqlite
                .save_work(
                    &id,
                    &[
                        PlanField::Parent(Some(root.as_str().parse().unwrap())),
                        PlanField::ShortName(Some("existing".into())),
                        PlanField::Title(Some("Retain existing Work".into())),
                    ],
                    None,
                )
                .unwrap();
            assert!(crate::ops::tracker::link_work_project(
                &fixture.store,
                repo,
                &work,
                Asana,
                Some(gid),
            )
            .await
            .unwrap());
            assert_eq!(
                sqlite.work_project(&id, Asana).unwrap().as_deref(),
                Some(gid)
            );
            assert!(fixture
                .store
                .project_of_wave(&id.as_str().parse().unwrap())
                .await
                .unwrap()
                .is_none());
        });
        let moved = comment_task(repo, "Already filed");
        fixture
            .store
            .sqlite
            .save_work(
                &WorkId::parse(moved.id.as_str()).unwrap(),
                &[PlanField::Parent(Some(id.clone()))],
                Some(Asana),
            )
            .unwrap();
        crate::ops::tracker::sync_work(repo, moved.id.as_str()).unwrap();
        let task = mirrored(runtime, &state, moved.tracker_id.as_ref().unwrap().as_str());
        assert!(
            task["memberships"]
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| entry["project"]["gid"] == gid),
            "{task}"
        );
        let saved = crate::ops::task::task_create(
            repo,
            None,
            Some("Check existing membership".into()),
            None,
            crate::ops::task::TaskAdoptionOptions::default(),
            Some(id.to_string()),
            None,
        )
        .unwrap();
        assert!(saved.project_id.is_none());
        assert_eq!(
            fixture
                .store
                .sqlite
                .work_at(path, saved.id.as_str())
                .unwrap()
                .unwrap()
                .parent_id,
            Some(id),
        );
        let external = saved.tracker_id.unwrap();
        let asana = runtime.block_on(state.lock());
        let memberships = asana.tasks[external.as_str()]["memberships"]
            .as_array()
            .unwrap();
        assert!(memberships
            .iter()
            .any(|entry| entry["project"]["gid"] == gid));
    });
}

#[test]
fn retrying_the_project_request_binds_the_asana_project_a_lost_reply_left() {
    with_asana(|runtime, fixture, repo, state| {
        let wave = fixture
            .store
            .sqlite
            .list_waves(None)
            .unwrap()
            .into_iter()
            .find(|wave| wave.slug() == "product")
            .unwrap();
        let project = fixture.store.sqlite.wave_project(wave.id()).unwrap();
        let id = crate::ops::tracker::creation_id(project.as_str()).unwrap();
        // Asana takes no caller id; a create whose reply was lost left a
        // project carrying it in its footer.
        runtime.block_on(state.lock()).projects.push(json!({
            "gid": "1200000000000099", "name": "Product",
            "html_notes": format!("<body>Loopflow ID: {id}</body>"),
            "modified_at": "2026-10-19T11:00:00.000Z",
        }));
        runtime
            .block_on(crate::ops::tracker::create_wave_project(
                &fixture.store,
                repo,
                wave.id(),
            ))
            .unwrap();
        let saved = crate::ops::task::task_create(
            repo,
            Some("product"),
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
        let asana = runtime.block_on(state.lock());
        // Only the repository's team project was made beside the existing one.
        assert_eq!(asana.projects.len(), 2);
        let task = &asana.tasks[saved.tracker_id.as_ref().unwrap().as_str()];
        assert!(task["memberships"]
            .as_array()
            .unwrap()
            .iter()
            .any(|member| member["project"]["gid"] == "1200000000000099"));
    });
}

#[test]
fn owned_asana_projects_in_one_team_receive_their_own_direction() {
    with_asana(|runtime, fixture, repo, state| {
        let other = repo.with_file_name("other");
        std::fs::create_dir_all(other.join(".lf")).unwrap();
        std::fs::copy(repo.join(".lf/config.yaml"), other.join(".lf/config.yaml")).unwrap();
        crate::git::git_stdout(&other, &["init", "-q"]).unwrap();
        let mut tasks = Vec::new();
        for (path, direction) in [(repo, "first project"), (other.as_path(), "second project")] {
            crate::git::git_stdout(path, &["config", "user.email", "owner@example.test"]).unwrap();
            let task = crate::ops::task::task_create(
                path,
                None,
                Some(direction.into()),
                None,
                Default::default(),
                Default::default(),
                None,
            )
            .unwrap();
            crate::store::ownership::claim_task(&fixture.store.sqlite, &task.id).unwrap();
            let mut asana = runtime.block_on(state.lock());
            let issue = task.tracker_id.as_ref().unwrap().as_str();
            let created = asana.tick();
            asana.stories.entry(issue.to_owned()).or_default().push(json!({
                "gid": format!("700{}", tasks.len() + 1), "created_at": created,
                "html_text": format!("<body>Steer the {direction}</body>"), "resource_subtype":"comment_added",
                "created_by":{"gid":"123","name":"Ada"}
            }));
            tasks.push((task.id, direction));
        }
        runtime.block_on(async {
            let store = &fixture.store;
            crate::ops::tracker_events::check_owned_work(store, Some(&tasks[0].0))
                .await
                .unwrap();
            assert!(store
                .task_steers(&tasks[1].0)
                .await
                .unwrap()
                .iter()
                .all(|s| !s.text.contains("Steer the")));
            crate::ops::tracker_events::check_owned_work(store, None)
                .await
                .unwrap();
            for (task, direction) in &tasks {
                let steers = store.task_steers(task).await.unwrap();
                assert_eq!(
                    steers
                        .iter()
                        .filter(|s| s.text.contains("Steer the"))
                        .count(),
                    1
                );
                assert!(steers
                    .iter()
                    .any(|s| s.text.contains(&format!("Steer the {direction}"))));
            }

            // The name now resolves to a different gid. Its existing Tasks
            // predate the old project's watermark and still have to arrive.
            {
                let mut asana = state.lock().await;
                let replacement = "1200000000000042";
                asana
                    .projects
                    .iter_mut()
                    .find(|p| p["name"] == "fixture")
                    .unwrap()["gid"] = json!(replacement);
                let mut imported = asana
                    .tasks
                    .values()
                    .find(|t| t["name"] == "first project")
                    .unwrap()
                    .clone();
                imported["gid"] = json!("replacement-task");
                imported["name"] = json!("Already in the replacement project");
                imported["external"] = Value::Null;
                imported["memberships"] = json!([{"project":{"gid":replacement}}]);
                asana.tasks.insert("replacement-task".into(), imported);
            }
            crate::ops::tracker_events::refresh_repository(
                store,
                repo.to_str().unwrap(),
                crate::ops::tracker::drain::Scope::All,
            )
            .await;
            assert!(store
                .list_tasks(None)
                .await
                .unwrap()
                .iter()
                .any(|t| t.title == "Already in the replacement project"));
        });
    });
}

async fn coworker_story(state: &Shared, task: &Task, text: &str) {
    let mut asana = state.lock().await;
    let created = asana.tick();
    let id = task.tracker_id.as_ref().unwrap().as_str();
    asana.stories.entry(id.to_owned()).or_default().push(json!({
        "gid": "7001", "created_at": created, "html_text": format!("<body>{text}</body>"),
        "resource_subtype": "comment_added", "created_by": {"gid": "200", "name": "Alex"},
    }));
    // Keep this Task visible past the scope watermark on repeated explicit syncs.
    asana.tasks.get_mut(id).unwrap()["modified_at"] = json!("2099-01-01T00:00:00Z");
}

async fn observe_thread(
    fixture: &Fixture,
    repo: &str,
    task: &Task,
    state: &Shared,
    ids: &[&str],
    pending: &[&str],
) {
    let owner = ActionOwner::Task(task.id.clone());
    for _ in 0..2 {
        let before = state.lock().await.story_reads;
        refresh_task_comments(&fixture.store, task).await.unwrap();
        assert!(state.lock().await.story_reads > before);
        fixture.assert_thread(task, ids, pending);

        let before = state.lock().await.story_reads;
        assert!(refresh_repository(&fixture.store, repo, Scope::Only(&owner)).await);
        assert!(state.lock().await.story_reads > before);
        fixture.assert_thread(task, ids, pending);
    }
}

#[test]
fn distinct_comment_ids_keep_both_asana_stories_and_a_coworkers_identical_reply() {
    with_asana(|runtime, fixture, repo, state| {
        let task = comment_task(repo, "Discuss retries");
        let repo = repo.to_str().unwrap();
        runtime.block_on(async {
            let first = fixture.save_retry(&task);
            let second = fixture.save_retry(&task);
            assert_ne!(first, second);
            drain_repository(&fixture.store, repo, Scope::All, None)
                .await
                .unwrap();
            fixture.assert_thread(&task, &[&first, &second], &[]);
            let actions = fixture.comment_actions(&task);
            assert_eq!(actions.len(), 2);
            {
                let asana = state.lock().await;
                assert_eq!(asana.story_posts, 2);
                let stories = &asana.stories[task.tracker_id.as_ref().unwrap().as_str()];
                assert_eq!(stories.len(), 2);
                assert_ne!(stories[0]["gid"], stories[1]["gid"]);
                for ((action, story), id) in actions.iter().zip(stories).zip([&first, &second]) {
                    assert_eq!(action.subject.as_ref(), Some(id));
                    assert_eq!(action.phase, ActionPhase::Confirmed);
                    assert_eq!(action.remote_id.as_deref(), story["gid"].as_str());
                    assert_eq!(story["html_text"], "<body>retry</body>");
                }
            }
            coworker_story(&state, &task, "retry").await;
            observe_thread(
                fixture,
                repo,
                &task,
                &state,
                &[&first, &second, "7001"],
                &[],
            )
            .await;
            assert_eq!(state.lock().await.story_posts, 2);
        });
    });
}

#[test]
fn distinct_comment_ids_keep_the_second_asana_send_uncertain() {
    for (failure, expected_stories) in [
        (StoryFailure::AfterAppend, 2),
        (StoryFailure::BeforeAppend, 1),
    ] {
        with_asana(|runtime, fixture, repo, state| {
            let task = comment_task(repo, "Discuss retries");
            let repo = repo.to_str().unwrap();
            runtime.block_on(async {
                let drain = || drain_repository(&fixture.store, repo, Scope::All, None);
                let first = fixture.save_retry(&task);
                drain().await.unwrap();
                state.lock().await.next_story_failure = Some(failure);
                let second = fixture.save_retry(&task);
                drain().await.unwrap();
                let check = || {
                    let actions = fixture.comment_actions(&task);
                    assert_eq!(actions.len(), 2);
                    assert_eq!(actions[0].phase, ActionPhase::Confirmed);
                    assert_eq!(actions[1].phase, ActionPhase::Sent);
                    assert_eq!(actions[1].subject.as_ref(), Some(&second));
                    assert_eq!(actions[1].remote_id, None);
                    let error = actions[1].error.as_deref().unwrap();
                    assert!(error.contains("story ID"), "{error}");
                };
                check();
                drain().await.unwrap();
                check();
                fixture.assert_thread(&task, &[&first, &second], &[&second]);
                coworker_story(&state, &task, "change the timeout").await;
                observe_thread(
                    fixture,
                    repo,
                    &task,
                    &state,
                    &[&first, &second, "7001"],
                    &[&second],
                )
                .await;
                check();
                let asana = state.lock().await;
                assert_eq!(asana.story_posts, 2);
                let stories = &asana.stories[task.tracker_id.as_ref().unwrap().as_str()];
                let committed = stories
                    .iter()
                    .filter(|s| s["html_text"] == "<body>retry</body>")
                    .count();
                assert_eq!(committed, expected_stories);
            });
        });
    }
}

#[test]
fn distinct_comment_ids_preserve_legacy_asana_echo_suppression_without_claiming_a_new_send() {
    with_asana(|runtime, fixture, repo, state| {
        let task = comment_task(repo, "Discuss retries");
        let first = fixture.save_retry(&task);
        let old = fixture.comment_actions(&task).pop().unwrap();
        fixture
            .store
            .sqlite
            .resolve_tracker_action(
                &old.id,
                &Resolution::Confirmed {
                    revision: None,
                    remote_id: Some(first.clone()),
                },
            )
            .unwrap();
        runtime.block_on(async {
            coworker_story(&state, &task, "retry").await;
            refresh_task_comments(&fixture.store, &task).await.unwrap();
            fixture.assert_thread(&task, &[&first], &[]);
            let second = fixture.save_retry(&task);
            drain_repository(&fixture.store, repo.to_str().unwrap(), Scope::All, None)
                .await
                .unwrap();
            assert_eq!(state.lock().await.story_posts, 1);
            observe_thread(
                fixture,
                repo.to_str().unwrap(),
                &task,
                &state,
                &[&first, &second],
                &[],
            )
            .await;
            let actions = fixture.comment_actions(&task);
            assert_eq!(actions[0].remote_id.as_ref(), Some(&first));
            let asana = state.lock().await;
            let stories = &asana.stories[task.tracker_id.as_ref().unwrap().as_str()];
            assert_eq!(actions[1].remote_id.as_deref(), stories[1]["gid"].as_str());
        });
    });
}

#[test]
fn distinct_comment_ids_retry_a_rate_limited_asana_post() {
    with_asana(|runtime, fixture, repo, state| {
        let task = comment_task(repo, "Discuss retries");
        let id = fixture.save_retry(&task);
        runtime.block_on(async {
            state.lock().await.next_story_failure = Some(StoryFailure::RateLimit);
            let drain =
                || drain_repository(&fixture.store, repo.to_str().unwrap(), Scope::All, None);
            drain().await.unwrap();
            assert_eq!(fixture.comment_actions(&task)[0].phase, ActionPhase::Queued);
            fixture.assert_thread(&task, &[&id], &[&id]);
            drain().await.unwrap();
            assert_eq!(
                fixture.comment_actions(&task)[0].phase,
                ActionPhase::Confirmed
            );
            assert_eq!(state.lock().await.story_posts, 2);
            fixture.assert_thread(&task, &[&id], &[]);
        });
    });
}

#[test]
fn distinct_comment_ids_manual_sync_neither_resends_nor_confirms_by_text() {
    for matching_story in [false, true] {
        with_asana(|runtime, fixture, repo, state| {
            let task = comment_task(repo, "Discuss retries");
            let id = fixture.save_retry(&task);
            // Simulate interruption after recording the attempt, before saving a reply.
            let sent = fixture.comment_actions(&task).pop().unwrap();
            assert!(fixture.store.sqlite.attempt_tracker_action(&sent).unwrap());
            if matching_story {
                runtime.block_on(async {
                    coworker_story(&state, &task, "retry").await;
                    observe_thread(
                        fixture,
                        repo.to_str().unwrap(),
                        &task,
                        &state,
                        &[&id],
                        &[&id],
                    )
                    .await;
                });
            }
            let status = crate::ops::tracker::sync_work(repo, task.id.as_str()).unwrap();
            assert!(status.contains("story ID"), "{status}");
            fixture.assert_thread(&task, &[&id], &[&id]);
            assert_eq!(runtime.block_on(state.lock()).story_posts, 0);
        });
    }
}

#[test]
fn distinct_comment_ids_keep_an_incoming_asana_story_separate_from_a_queued_comment() {
    with_asana(|runtime, fixture, repo, state| {
        let task = comment_task(repo, "Discuss retries");
        let id = fixture.save_retry(&task);
        runtime.block_on(async {
            coworker_story(&state, &task, "retry").await;
            refresh_task_comments(&fixture.store, &task).await.unwrap();
            fixture.assert_thread(&task, &[&id, "7001"], &[&id]);
            assert_eq!(fixture.comment_actions(&task)[0].phase, ActionPhase::Queued);
        });
    });
}

#[test]
fn connect_and_sync_upgraded_older_lf_store() {
    use loopflow_storage::planning_sync::TrackerKind::Asana;
    super::test_fixture::with_upgraded_store(|runtime, fixture| {
        let repo = runtime.block_on(asana_repo(fixture));
        let state = Shared::default();
        let gid = "1200000000000099";
        runtime.block_on(state.lock()).projects.push(json!({
            "gid":gid,"name":"Original","modified_at":"2026-10-10T12:00:00Z"
        }));
        let (url, server) = runtime.block_on(serve(state.clone()));
        LINEAR_TEST_CONTEXT.sync_scope(fixture.context(&url), || {
            let path = repo.to_str().unwrap();
            let sqlite = &fixture.store.sqlite;
            let work = sqlite.work_at(path, "ops").unwrap().unwrap();
            for name in ["Original", "Updated"] {
                runtime.block_on(state.lock()).projects[0]["name"] = json!(name);
                assert!(runtime
                    .block_on(crate::ops::tracker::link_work_project(
                        &fixture.store,
                        &repo,
                        &work,
                        Asana,
                        Some(gid)
                    ))
                    .unwrap());
                assert_eq!(
                    sqlite
                        .tracker_project_name(path, Asana, gid)
                        .unwrap()
                        .as_deref(),
                    Some(name)
                );
            }
            let status = crate::ops::tracker::sync_work(&repo, work.id.as_str()).unwrap();
            assert!(status.contains("refreshed planning"), "{status}");
            assert_eq!(
                sqlite.work_project(&work.id, Asana).unwrap().as_deref(),
                Some(gid)
            );
        });
        server.abort();
    });
}
