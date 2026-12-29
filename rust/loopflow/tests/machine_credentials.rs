//! Public credential boundary: real CLI with stand-in credential commands.
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{routing::post, Json, Router};
use loopflow_execution::machine::login::{LoginRow, LoginState};
use loopflow_execution::ops::linear::test_fixture::Fixture;
use loopflow_execution::provider_auth::Provider;
use loopflow_execution::test_support::planning_tasks::{
    operation_name, planning_graphql, planning_repo, PlanningState,
};
use loopflow_storage::work::task::NewTask;
use serde_json::{json, Value};
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::Arc;
use tokio::sync::Mutex;

async fn serve(app: Router) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, server)
}

fn command(home: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_lf"));
    command
        .env_clear()
        .env("HOME", home)
        .env("LF_HOME", home)
        .env("LF_BIN", env!("CARGO_BIN_EXE_lf"))
        .env("GH_CONFIG_DIR", home.join("gh"))
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", home.join("bin").display()),
        )
        .current_dir(home);
    command
}

fn success(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn failure(output: Output) -> String {
    assert!(!output.status.success());
    String::from_utf8(output.stderr).unwrap()
}

fn stand_in(home: &Path, name: &str, script: &str) {
    let path = home.join("bin").join(name);
    fs::write(&path, format!("#!/bin/sh\n{script}")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn unadded_machine_is_rejected_before_any_local_credential_command() {
    let home = tempfile::tempdir().unwrap();
    fs::create_dir(home.path().join("bin")).unwrap();
    for executable in ["gh", "ssh", "codex", "claude", "security", "doppler"] {
        stand_in(
            home.path(),
            executable,
            "touch \"$HOME/credential-command-ran\"\nexit 99",
        );
    }
    let output = command(home.path())
        .args(["machine", "auth", "login", "github", "unadded"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(!home.path().join("credential-command-ran").exists());
}

fn receive_linear(mut cli: Command) -> Output {
    let mut child = cli
        .args(["machine", "credentials", "receive"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(
            br#"{"provider":"linear","login":"fixture-viewer","access_token":"fixture-tracker-token","expires_at":null}"#,
        ).unwrap();
    child.wait_with_output().unwrap()
}

async fn authenticated_graphql(
    state: State<Arc<Mutex<PlanningState>>>,
    headers: HeaderMap,
    request: Json<Value>,
) -> Response {
    if headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        != Some("Bearer fixture-tracker-token")
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if operation_name(request["query"].as_str().unwrap()) == "Viewer" {
        return Json(json!({"data":{"viewer":{"id":"fixture-viewer"}}})).into_response();
    }
    planning_graphql(state, request).await
}

fn tracker_server(home: &Path, url: &str) -> loopflow_test_support::MachineServer {
    loopflow_test_support::MachineServer::start_with_env(
        env!("CARGO_BIN_EXE_lf"),
        home,
        &format!("{}/bin:/usr/bin:/bin", home.display()),
        &[
            ("LF_TEST_MACHINE_LINEAR_URL", url.as_ref()),
            ("NO_PROXY", "127.0.0.1".as_ref()),
        ],
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn admitted_creation_publishes_through_the_machine_server() {
    let fixture = Fixture::new().await;
    let home = fixture.directory.path();
    let (repo, _) = planning_repo(&fixture).await;
    fs::create_dir(repo.join(".lf/graphs")).unwrap();
    fs::write(repo.join(".lf/graphs/fixture.yaml"), "- breakpoint: demo\n").unwrap();
    for args in [
        &["config", "user.name", "Fixture Person"][..],
        &["config", "user.email", "fixture@example.com"],
        &["add", ".lf"],
        &["commit", "-qm", "seed"],
        &["config", "protocol.https.allow", "never"],
    ] {
        loopflow_execution::git::git_stdout(&repo, args).unwrap();
    }
    let state = Arc::new(Mutex::new(PlanningState::default()));
    let app = Router::new()
        .route("/", post(authenticated_graphql))
        .with_state(state.clone());
    let (url, server) = serve(app).await;
    let mut login = command(home);
    login
        .current_dir(&repo)
        .env("LF_TEST_MACHINE_LINEAR_URL", &url);
    success(receive_linear(login));
    let _machine = tracker_server(home, &url);
    success(
        command(home)
            .current_dir(&repo)
            .env("HTTPS_PROXY", "http://127.0.0.1:1")
            .args([
                "-a",
                "codex",
                "work",
                "create",
                "Admitted task",
                "--parent",
                "product",
                "--run",
                "--graph",
                "fixture",
                "--json",
            ])
            .output()
            .unwrap(),
    );
    let provider = state.lock().await;
    assert_eq!(provider.creation_writes, 1, "{:?}", provider.operations);
    assert_eq!(provider.issues[0]["title"], "Admitted task");
    assert_eq!(provider.issues[0]["assignee"]["id"], "fixture-viewer");
    server.abort();
    let _ = server.await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn headless_linear_credentials_publish_and_recover_without_keychain() {
    let fixture = Fixture::new().await;
    let home = fixture.directory.path();
    let (repo, wave) = planning_repo(&fixture).await;
    fs::create_dir(home.join("bin")).unwrap();
    for (name, script) in [
        ("security", "touch \"$HOME/keychain-was-read\"\nexit 36\n"),
        ("claude", "exit 127\n"),
        ("codex", "exit 127\n"),
        (
            "opencode",
            "printf '%s\\n' '[{\"integrationID\":\"opencode\",\"active\":true,\"id\":\"native-opencode\"}]'",
        ),
    ] {
        stand_in(home, name, script);
    }
    let state = Arc::new(Mutex::new(PlanningState::default()));
    let app = Router::new()
        .route("/", post(authenticated_graphql))
        .with_state(state.clone());
    let (url, server) = serve(app).await;

    let cli = || {
        let mut cli = command(home);
        cli.current_dir(&repo)
            .env("LF_TEST_MACHINE_LINEAR_URL", &url);
        cli
    };
    let run = |args: &[&str]| cli().args(args).output().unwrap();
    let login = |provider| {
        let output = success(run(&["machine", "auth", "ls", "--json"]));
        serde_json::from_str::<Vec<LoginRow>>(&output)
            .unwrap()
            .into_iter()
            .find(|row| row.provider == provider)
            .unwrap()
    };
    let receive = || receive_linear(cli());
    let queue = |title: &str| {
        fixture
            .store
            .sqlite
            .create_task(&NewTask {
                id: loopflow_model::durable::TaskId::new(),
                repository_id: loopflow_execution::repository::location::ensure_repository(
                    &fixture.store.sqlite,
                    repo.to_str().unwrap(),
                )
                .unwrap(),
                project_id: Some(loopflow_storage::work::project::ProjectId::for_wave(
                    wave.id(),
                )),
                parent_task_id: None,
                due_date: None,
                title: title.into(),
                description: "Queued offline".into(),
            })
            .unwrap()
    };
    // Only the Machine server can reach the fixture tracker during sync.
    let sync = |task: &loopflow_model::durable::TaskId| {
        command(home)
            .current_dir(&repo)
            .env("HTTPS_PROXY", "http://127.0.0.1:1")
            .args(["work", "link", "sync", task.as_str()])
            .output()
            .unwrap()
    };
    let key = home.join("provider-token.key");

    assert_eq!(login(Provider::Linear).state, LoginState::SignedOut);
    assert!(!key.exists());
    success(receive());
    assert_eq!(
        fs::metadata(&key).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let row = login(Provider::Linear);
    assert_eq!(row.state, LoginState::SignedIn);
    assert_eq!(row.account.as_deref(), Some("fixture-viewer"));
    success(
        cli()
            .args(["machine", "auth", "login", "opencode", "--api-key"])
            .env("OPENCODE_API_KEY", "fixture-opencode-key")
            .output()
            .unwrap(),
    );
    assert_eq!(
        login(Provider::OpenCodeZen).account.as_deref(),
        Some("native-opencode")
    );
    let fresh = queue("Publish from a headless Machine");
    let stopped = failure(sync(&fresh.id));
    assert!(
        stopped.contains("only the Machine server syncs with the tracker"),
        "{stopped}"
    );
    let machine = tracker_server(home, &url);
    let output = success(sync(&fresh.id));
    assert!(output.contains("nothing open"), "{output}");

    let saved_key = home.join("saved-key");
    fs::rename(&key, &saved_key).unwrap();
    let row = login(Provider::Linear);
    assert_eq!(row.state, LoginState::Unknown);
    assert!(row
        .account
        .unwrap()
        .contains("lf machine auth logout linear"));
    let sibling = login(Provider::OpenCodeZen);
    assert_eq!(sibling.state, LoginState::Unknown);
    assert!(sibling
        .account
        .unwrap()
        .contains("lf machine auth logout opencodezen"));
    let pending = queue("Publish after key recovery");
    let error = failure(sync(&pending.id));
    assert!(error.contains("restore the retained key file"), "{error}");
    assert!(failure(receive()).contains("restore the retained key file"));
    assert!(!key.exists());
    assert_eq!(state.lock().await.creation_writes, 1);

    fs::rename(&saved_key, &key).unwrap();
    assert!(success(sync(&pending.id)).contains("nothing open"));
    {
        let provider = state.lock().await;
        assert_eq!(provider.creation_writes, 2);
        assert_eq!(provider.issues[0]["title"], fresh.title);
        assert_eq!(provider.issues[1]["title"], pending.title);
    }

    drop(machine);
    fs::remove_file(&key).unwrap();
    success(run(&["machine", "auth", "logout", "linear"]));
    assert_eq!(login(Provider::Linear).state, LoginState::SignedOut);
    assert!(!key.exists());
    assert!(failure(receive()).contains("restore the retained key file"));
    success(run(&["machine", "auth", "logout", "opencode"]));
    assert!(!key.exists());
    success(receive());
    assert_eq!(login(Provider::Linear).state, LoginState::SignedIn);
    assert_eq!(
        fs::metadata(&key).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(!home.join("keychain-was-read").exists());
    server.abort();
    let _ = server.await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tracker_connect_linear_uses_the_hub_and_leaves_repository_config_to_git() {
    use loopflow_execution::ops::plan_hub;
    use loopflow_model::durable::MachineId;

    let fixture = Fixture::new().await;
    let home = fixture.directory.path();
    let (repo, _) = planning_repo(&fixture).await;

    let config = repo.join(".lf/config.yaml");
    let notes = Arc::new(Mutex::new(String::from("Keep this.")));
    let app = Router::new()
        .route(
            "/",
            post(
                |State(notes): State<Arc<Mutex<String>>>, Json(request): Json<Value>| async move {
                    let mut description = notes.lock().await;
                    match operation_name(request["query"].as_str().unwrap()).as_str() {
                        "Viewer" => Json(json!({"data":{"viewer":{"id":"fixture-viewer"}}})),
                        "ListTeams" => Json(json!({"data":{"teams":{"nodes":[{
                            "id":"team-1", "key":"FIX", "name":"Fixture", "description":*description
                        }]}}})),
                        "UpdateTeamDescription" => {
                            *description = request["variables"]["description"]
                                .as_str()
                                .unwrap()
                                .to_string();
                            Json(json!({"data":{"teamUpdate":{"team":{"id":"team-1"}}}}))
                        }
                        other => panic!("unexpected Linear request {other}"),
                    }
                },
            ),
        )
        .with_state(notes.clone());
    let (url, server) = serve(app).await;
    let cli = || {
        let mut cli = command(home);
        cli.current_dir(&repo)
            .env("LF_TEST_MACHINE_LINEAR_URL", &url);
        cli
    };
    success(receive_linear(cli()));
    let run = |args: &[&str]| {
        cli()
            .args(["repo", "tracker", "connect"])
            .args(args)
            .output()
            .unwrap()
    };

    let refuses = |args: &[&str], expected: &str| {
        let message = failure(run(args));
        assert!(message.contains(expected), "{message}");
    };
    refuses(&["--create", "App", "--key", "APP"], "already bound");
    refuses(&["linear", "BAD"], "already bound");
    assert_eq!(
        success(run(&[])),
        "Claimed Linear Team FIX (team-1) for loopflowstudio/fixture.\n"
    );
    assert_eq!(
        *notes.lock().await,
        "Keep this.\n\n<!-- loopflow-repository: loopflowstudio/fixture -->"
    );
    fs::remove_file(&config).unwrap();
    refuses(&[], "connect asana");
    refuses(&["linear", "BAD"], "no Linear Team");
    let result: Value = serde_json::from_str(&success(run(&["linear", "fix", "--json"]))).unwrap();
    assert_eq!(result["configured"], false);
    assert_eq!(result["team_id"], "team-1");
    assert!(success(run(&["linear", "team-1"])).contains(result["config_yaml"].as_str().unwrap()));
    assert!(!config.exists());

    fs::write(&config, "tracker: {asana: {team: '123'}}").unwrap();
    refuses(&["linear", "FIX"], "already bound to Asana");
    fs::remove_file(&config).unwrap();
    plan_hub::set_hub(&fixture.store.sqlite, Some(&MachineId::from_raw("peer"))).unwrap();
    refuses(&["linear", "FIX"], "plan hub");
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tracker_connect_asana_reads_only_the_selected_team() {
    use loopflow_execution::ops::{linear::test_fixture::token, plan_hub};
    use loopflow_model::durable::MachineId;
    let fixture = Fixture::new().await;
    let home = fixture.directory.path();
    let (repo, _) = planning_repo(&fixture).await;
    let config = repo.join(".lf/config.yaml");
    fs::remove_file(&config).unwrap();
    success(
        Command::new("git")
            .current_dir(&repo)
            .args(["remote", "remove", "origin"])
            .output()
            .unwrap(),
    );
    let requests = Arc::new(Mutex::new(Vec::new()));
    let app =
        Router::new()
            .fallback(
                |State(requests): State<Arc<Mutex<Vec<String>>>>,
                 request: axum::extract::Request| async move {
                    let path = format!("{} {}", request.method(), request.uri());
                    requests.lock().await.push(path);
                    if request.uri().path() == "/teams/1200123" {
                        Json(json!({"data":{"gid":"1200123","name":"Design"}})).into_response()
                    } else {
                        StatusCode::NOT_FOUND.into_response()
                    }
                },
            )
            .with_state(requests.clone());
    let (url, server) = serve(app).await;
    let run = |args: &[&str]| {
        command(home)
            .current_dir(&repo)
            .env("LF_TEST_MACHINE_ASANA_URL", &url)
            .args(["repo", "tracker", "connect"])
            .args(args)
            .output()
            .unwrap()
    };
    let refuses = |args: &[&str], expected: &str| {
        let message = failure(run(args));
        assert!(message.contains(expected), "{message}");
    };
    refuses(&["asana", "1200123"], "lf machine auth login asana");
    {
        let _env = crate::support::EnvGuard::with_lf_home(&[], home);
        let mut credential = token("fixture-asana", "fixture-refresh", 4_000_000_000);
        credential.provider = "asana".into();
        fixture
            .store
            .sqlite
            .upsert_provider_token(&credential)
            .unwrap();
    }
    let team_url = "https://app.asana.com/0/team/1200123/overview";
    refuses(&["asana", "--create", "App", "--key", "APP"], "Linear-only");
    refuses(&["asana", "Design"], "numeric");
    refuses(&["asana", "https://app.asana.com/0/team/Design"], "numeric");
    let result: Value =
        serde_json::from_str(&success(run(&["asana", team_url, "--json"]))).unwrap();
    let expected: Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/dto/tracker_connect.json"
    ))
    .unwrap();
    assert_eq!(result, expected["asana"]);
    let text = success(run(&["asana", "1200123"]));
    assert!(text.contains("Found Asana team Design (1200123)."));
    assert!(text.contains(result["config_yaml"].as_str().unwrap()));
    assert!(!config.exists());
    let yaml = format!("repo: {{tracker: {{asana: {{team: '{team_url}'}}}}}}");
    fs::write(&config, &yaml).unwrap();
    refuses(&["asana", "456"], "already bound");
    let verified = success(run(&[]));
    assert!(!verified.contains("config.yaml"));
    let configured: Value =
        serde_json::from_str(&success(run(&["asana", "1200123", "--json"]))).unwrap();
    assert_eq!(configured["configured"], true);
    assert_eq!(fs::read_to_string(&config).unwrap(), yaml);
    fs::remove_file(config).unwrap();
    refuses(&["asana", "456"], "no Asana team with GID 456");
    plan_hub::set_hub(&fixture.store.sqlite, Some(&MachineId::from_raw("peer"))).unwrap();
    refuses(&["asana", "1200123"], "plan hub");
    let mut expected = vec!["GET /teams/1200123?opt_fields=gid,name"; 4];
    expected.push("GET /teams/456?opt_fields=gid,name");
    assert_eq!(*requests.lock().await, expected);
    server.abort();
}
