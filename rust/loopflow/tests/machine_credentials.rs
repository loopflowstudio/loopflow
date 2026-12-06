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

#[test]
fn unadded_machine_is_rejected_before_any_local_credential_command() {
    let home = tempfile::tempdir().unwrap();
    fs::create_dir(home.path().join("bin")).unwrap();
    for executable in ["gh", "ssh", "codex", "claude", "security", "doppler"] {
        let path = home.path().join("bin").join(executable);
        fs::write(
            &path,
            "#!/bin/sh\ntouch \"$HOME/credential-command-ran\"\nexit 99\n",
        )
        .unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let output = command(home.path())
        .args(["machine", "login", "github", "unadded"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(!home.path().join("credential-command-ran").exists());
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
        let path = home.join("bin").join(name);
        fs::write(&path, format!("#!/bin/sh\n{script}")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let state = Arc::new(Mutex::new(PlanningState::default()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new()
        .route("/", post(authenticated_graphql))
        .with_state(state.clone());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let cli = || {
        let mut cli = command(home);
        cli.current_dir(&repo)
            .env("LF_TEST_MACHINE_LINEAR_URL", &url);
        cli
    };
    let login = |provider| {
        let output = success(
            cli()
                .args(["machine", "logins", "--json"])
                .output()
                .unwrap(),
        );
        serde_json::from_str::<Vec<LoginRow>>(&output)
            .unwrap()
            .into_iter()
            .find(|row| row.provider == provider)
            .unwrap()
    };
    let logins = || login(Provider::Linear);
    let receive = || {
        let mut child = cli()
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
    };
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
    let sync = |task: &loopflow_model::durable::TaskId| {
        cli()
            .args(["task", "sync", task.as_str()])
            .output()
            .unwrap()
    };
    let key = home.join("provider-token.key");

    assert_eq!(logins().state, LoginState::SignedOut);
    assert!(!key.exists());
    success(receive());
    assert_eq!(
        fs::metadata(&key).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let row = logins();
    assert_eq!(row.state, LoginState::SignedIn);
    assert_eq!(row.account.as_deref(), Some("fixture-viewer"));
    success(
        cli()
            .args(["machine", "login", "opencode", "--api-key"])
            .env("OPENCODE_API_KEY", "fixture-opencode-key")
            .output()
            .unwrap(),
    );
    assert_eq!(
        login(Provider::OpenCodeZen).account.as_deref(),
        Some("native-opencode")
    );
    let fresh = queue("Publish from a headless Machine");
    let output = success(sync(&fresh.id));
    assert!(output.contains("nothing open"), "{output}");

    let saved_key = home.join("saved-key");
    fs::rename(&key, &saved_key).unwrap();
    let row = logins();
    assert_eq!(row.state, LoginState::Unknown);
    assert!(row.account.unwrap().contains("lf machine logout linear"));
    let sibling = login(Provider::OpenCodeZen);
    assert_eq!(sibling.state, LoginState::Unknown);
    assert!(sibling
        .account
        .unwrap()
        .contains("lf machine logout opencodezen"));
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

    fs::remove_file(&key).unwrap();
    success(
        cli()
            .args(["machine", "logout", "linear"])
            .output()
            .unwrap(),
    );
    assert_eq!(logins().state, LoginState::SignedOut);
    assert!(!key.exists());
    assert!(failure(receive()).contains("restore the retained key file"));
    success(
        cli()
            .args(["machine", "logout", "opencode"])
            .output()
            .unwrap(),
    );
    assert!(!key.exists());
    success(receive());
    assert_eq!(logins().state, LoginState::SignedIn);
    assert_eq!(
        fs::metadata(&key).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(!home.join("keychain-was-read").exists());
    server.abort();
    assert!(server.await.unwrap_err().is_cancelled());
}
