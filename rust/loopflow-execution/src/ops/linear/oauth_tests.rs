use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use serde_json::json;
use tokio::sync::Barrier;

use super::test_fixture::{now, token, Fixture, PlanningEnvironment};
use super::{
    planning_refresh_lock, resolve_planning_token, resolve_planning_token_from_store,
    LinearTestContext, LINEAR_TEST_CONTEXT,
};
use crate::linear::test_server::{self, json_response, QueuedResponse};
use crate::linear::LinearProjectId;
use crate::ops::error::OpsResult;
use crate::provider_auth::{PmRefreshError, Provider, PM_REFRESH_CONFIG, PM_REFRESH_URL};
use crate::store::{open_ephemeral_store, ProviderToken, StorageConfig, Store};
use crate::work::wave::Wave;
use loopflow_storage::work::project::{Project, ProjectId};

impl Fixture {
    async fn resolve(&self, url: &str) -> OpsResult<String> {
        scoped(
            self.context(""),
            url,
            resolve_planning_token(Provider::Linear),
        )
        .await
    }

    async fn assert_token(&self, expected: &ProviderToken) {
        let current = self.store.get_provider_token("linear").await.unwrap();
        assert!(
            current.as_ref() == Some(expected),
            "credential generation changed"
        );
    }

    fn seed_snapshot(&self, wave: &Wave) {
        rusqlite::Connection::open(&self.database).unwrap().execute(
            "INSERT INTO tracker_wave_sync(wave_id,tracker,initiative,synced_at) VALUES(?1,'linear','',1)",
            [wave.id()],
        ).unwrap();
    }
}

// Unlike expect_err, this cannot dump a credential on an unexpected success.
fn failure_message<T>(result: OpsResult<T>) -> String {
    match result {
        Err(error) => error.to_string(),
        Ok(_) => panic!("operation should fail"),
    }
}

#[tokio::test]
async fn planning_token_reads_preserve_recovery_advice_without_quoting_credential_bytes() {
    use crate::store::token_crypto::{TokenCryptoError, KEY_BYTES};

    fn locked() -> Result<[u8; KEY_BYTES], TokenCryptoError> {
        Err(TokenCryptoError::KeyRetrieval(
            "unlock the macOS login Keychain once".into(),
        ))
    }

    let fixture = Fixture::new().await;
    let mut token = token("synthetic-access", "synthetic-refresh", now() + 86_400);
    for provider in [Provider::Linear, Provider::Asana] {
        token.provider = provider.to_string();
        fixture.store.upsert_provider_token(&token).await.unwrap();
    }
    let store = Store {
        sqlite: crate::store::sqlite::SqliteStore::open_read_only(&fixture.database, locked)
            .unwrap(),
    };
    for provider in [Provider::Linear, Provider::Asana] {
        let resolve = || {
            resolve_planning_token_from_store(
                provider,
                &store,
                &fixture.database,
                Instant::now() + Duration::from_secs(1),
                false,
            )
        };
        let message = failure_message(resolve().await);
        assert!(
            message.contains("unlock the macOS login Keychain once"),
            "{message}"
        );
        assert!(message.contains("no credential was cleared"), "{message}");
        assert!(!message.contains("synthetic"));

        rusqlite::Connection::open(&fixture.database)
            .unwrap()
            .execute(
                "UPDATE provider_tokens SET access_token = '!' WHERE provider = ?1",
                [provider.as_str()],
            )
            .unwrap();
        let message = failure_message(resolve().await);
        assert!(message.contains("ciphertext is malformed"), "{message}");
        assert!(
            !message.contains("33") && !message.contains('!'),
            "{message}"
        );
    }
}

async fn scoped<T>(context: LinearTestContext, url: &str, future: impl Future<Output = T>) -> T {
    LINEAR_TEST_CONTEXT
        .scope(context, PM_REFRESH_URL.scope(url.to_string(), future))
        .await
}

fn rotated() -> QueuedResponse {
    json_response(
        StatusCode::OK,
        json!({ "access_token": "A2", "refresh_token": "R2", "expires_in": 86400 }),
    )
}

fn rejected(code: &str) -> QueuedResponse {
    json_response(
        StatusCode::BAD_REQUEST,
        json!({ "error": code, "error_description": "synthetic-secret-description" }),
    )
}

fn gated(mut response: QueuedResponse) -> (QueuedResponse, Arc<Barrier>, Arc<Barrier>) {
    let entered = Arc::new(Barrier::new(2));
    let release = Arc::new(Barrier::new(2));
    response.gate = Some((entered.clone(), release.clone()));
    (response, entered, release)
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // Serialize process-wide Machine selection.
async fn pm_read_linear_oauth_recovers() {
    let _lock = crate::journal::test_env_lock();
    let _restore = PlanningEnvironment::isolate();
    let fixture = Fixture::new().await;
    std::env::set_var("LF_HOME", fixture.directory.path());
    let (repo, wave) = fixture.planning_repo().await;
    let stored_wave =
        serde_json::to_value(fixture.store.get_wave(wave.id()).await.unwrap()).unwrap();
    let timestamp = time::OffsetDateTime::from_unix_timestamp(now()).unwrap();
    let project = Project {
        id: ProjectId::for_wave(wave.id()),

        summary: String::new(),
        status: loopflow_model::plan::ProjectStatus::Started,
        tracker_id: Some(LinearProjectId::new("project-1").unwrap()),
        slug: "reliability".into(),
        name: "Reliability".into(),
        description: "Retain this planning history.".into(),
        tracker_synced_at: Some(1),

        wave_id: wave.id().clone(),
        created_at: timestamp,
        updated_at: timestamp,
    };
    fixture.store.create_project(&project).await.unwrap();
    let previous = serde_json::from_value(json!({
        "id": "project-1", "slug": "reliability", "name": "Reliability",
        "summary": "", "status": "started", "team_ids": ["team-1"],
        "description": project.description,
        "revision": "2026-01-01T00:00:00Z"
    }))
    .unwrap();
    loopflow_storage::sqlite::linear_events::accept_linear_project_in(
        &fixture.store.sqlite,
        wave.id(),
        &previous,
        1,
        loopflow_storage::planning_sync::TrackerKind::Linear,
    )
    .unwrap();
    fixture.seed_snapshot(&wave);
    fixture.seed(now() - 1).await;
    let (oauth, exchanges) = test_server::spawn(vec![
        json_response(StatusCode::SERVICE_UNAVAILABLE, json!({})),
        rotated(),
    ])
    .await;
    let (graphql, requests) = test_server::spawn_authorized(vec![
        json_response(StatusCode::OK, json!({"data":{"teams":{"nodes":[{
            "id":"team-1", "name":"Fixture", "key":"FIX",
            "description":"<!-- loopflow-repository: loopflowstudio/fixture -->"
        }]}}})),
        json_response(StatusCode::OK, json!({"data":{"project":{"id":"project-1", "updatedAt":"2026-02-01T00:00:00Z", "name":"Product — Reliability", "description":"", "status":{"type":"started"},
            "content":"workflow: feature\n\n## Definition\n\nFresh definition.\n\n## KRs\n\n- [ ] Fresh proof",
            "teams":{"nodes":[{"id":"team-1"}]}}}})),
        json_response(StatusCode::OK, json!({"data":{"project":{"issues":{
            "nodes":[],"pageInfo":{"hasNextPage":false,"endCursor":null}
        }}}})),
    ], Some("Bearer A2".into())).await;
    scoped(
        fixture.context(&graphql),
        &oauth,
        fixture.force_wave_inventory(&repo),
    )
    .await
    .unwrap();
    assert_eq!(
        serde_json::to_value(fixture.store.get_wave(wave.id()).await.unwrap()).unwrap(),
        stored_wave
    );
    let refreshed = fixture
        .store
        .get_project(&project.id)
        .await
        .unwrap()
        .unwrap();
    // The KR section released lf wrote stays in Linear and out of the description.
    assert_eq!(refreshed.description, "## Definition\n\nFresh definition.");
    assert_eq!(refreshed.id, project.id);
    assert_eq!(refreshed.wave_id, project.wave_id);
    assert_eq!(refreshed.created_at, project.created_at);
    assert!(refreshed.updated_at >= project.updated_at);
    assert_eq!(refreshed.tracker_id, project.tracker_id);
    assert_eq!(
        refreshed.status,
        loopflow_model::plan::ProjectStatus::Started
    );

    assert!(refreshed.tracker_synced_at > project.tracker_synced_at);
    assert_eq!(exchanges.lock().await.len(), 2);
    assert!(exchanges
        .lock()
        .await
        .iter()
        .all(|r| r.body.contains("refresh_token=R1")));
    assert!(requests
        .lock()
        .await
        .iter()
        .all(|r| r.authorization.as_deref() == Some("Bearer A2")));
    let current = fixture
        .store
        .get_provider_token("linear")
        .await
        .unwrap()
        .unwrap();
    assert!(current.access_token == "A2" && current.refresh_token.as_deref() == Some("R2"));
    let conn = rusqlite::Connection::open(&fixture.database).unwrap();
    let (access, refresh, encrypted): (String,String,bool) = conn.query_row(
        "SELECT access_token, refresh_token, encrypted FROM provider_tokens WHERE provider='linear'", [],
        |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?))).unwrap();
    assert!(encrypted && access != "A2" && refresh != "R2");
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // Serialize process-wide Machine selection.
async fn pm_read_linear_oauth_invalid_grant() {
    for cached in [true, false] {
        let _lock = crate::journal::test_env_lock();
        let _restore = PlanningEnvironment::isolate();
        let fixture = Fixture::new().await;
        std::env::set_var("LF_HOME", fixture.directory.path());
        let (repo, wave) = fixture.planning_repo().await;
        if cached {
            fixture.seed_snapshot(&wave);
        }
        let previous = fixture.wave_refresh_at(&wave);
        let original = fixture.seed(now() - 1).await;
        let (oauth, exchanges) = test_server::spawn(vec![rejected("invalid_grant")]).await;
        let (graphql, requests) = test_server::spawn(vec![]).await;
        let error = failure_message(
            scoped(
                fixture.context(&graphql),
                &oauth,
                fixture.force_wave_inventory(&repo),
            )
            .await,
        );
        assert!(
            error.contains("invalid_grant")
                && error.contains("doppler run -- lf machine auth login linear")
        );
        assert!(!error.contains("synthetic-secret"));
        assert_eq!(exchanges.lock().await.len(), 1);
        assert!(requests.lock().await.is_empty());
        fixture.assert_token(&original).await;
        assert_eq!(fixture.wave_refresh_at(&wave), previous);
    }
}

#[tokio::test]
async fn linear_oauth_classifies_failures_without_partial_writes() {
    let cases = [
        (
            json_response(
                StatusCode::SERVICE_UNAVAILABLE,
                json!({"error":"invalid_grant"}),
            ),
            false,
            2,
        ),
        (
            json_response(
                StatusCode::TOO_MANY_REQUESTS,
                json!({"error":"invalid_client"}),
            ),
            false,
            2,
        ),
        (rejected("invalid_client"), true, 1),
        (rejected("synthetic-secret-code"), false, 1),
        (json_response(StatusCode::UNAUTHORIZED, json!({})), false, 1),
        (
            json_response(
                StatusCode::OK,
                json!({"access_token":"A2","expires_in":86400}),
            ),
            false,
            2,
        ),
        (
            json_response(
                StatusCode::OK,
                json!({"access_token":"", "refresh_token":"R2","expires_in":86400}),
            ),
            false,
            2,
        ),
        (
            json_response(
                StatusCode::OK,
                json!({"access_token":"A2", "refresh_token":"  ","expires_in":86400}),
            ),
            false,
            2,
        ),
        (
            json_response(
                StatusCode::OK,
                json!({"access_token":"A2", "refresh_token":"R2","expires_in":0}),
            ),
            false,
            2,
        ),
        (
            json_response(
                StatusCode::OK,
                json!({"access_token":"A2", "refresh_token":"R2"}),
            ),
            false,
            2,
        ),
        (
            json_response(
                StatusCode::OK,
                json!({"access_token":"A2", "refresh_token":"R2","expires_in":-1}),
            ),
            false,
            2,
        ),
        (
            json_response(
                StatusCode::OK,
                json!({"access_token":"A2", "refresh_token":"R2","expires_in":i64::MAX}),
            ),
            false,
            2,
        ),
        (
            test_server::response(
                StatusCode::OK,
                vec![],
                "not json synthetic-secret-body".into(),
            ),
            false,
            2,
        ),
    ];
    let fixture = Fixture::new().await;
    for (response, reconnect, attempts) in cases {
        let original = fixture.seed(now() - 1).await;
        let (url, requests) = test_server::spawn(vec![response.clone(), response]).await;
        let error = failure_message(fixture.resolve(&url).await);
        assert_eq!(
            error.contains("doppler run -- lf machine auth login linear"),
            reconnect
        );
        assert!(!error.contains("synthetic-secret"));
        assert_eq!(requests.lock().await.len(), attempts);
        fixture.assert_token(&original).await;
    }
}

#[tokio::test]
async fn linear_oauth_concurrent_alias_readers_share_one_rotation() {
    let fixture = Fixture::new().await;
    fixture.seed(now() - 1).await;
    let alias = fixture.directory.path().join("alias.db");
    std::os::unix::fs::symlink(&fixture.database, &alias).unwrap();
    let other = Arc::new(
        open_ephemeral_store(&StorageConfig::sqlite(alias.clone()))
            .await
            .unwrap(),
    );
    let (response, entered, release) = gated(rotated());
    let (url, requests) = test_server::spawn(vec![response]).await;
    let first_ctx = fixture.context("");
    let first_url = url.clone();
    let first = tokio::spawn(async move {
        scoped(
            first_ctx,
            &first_url,
            resolve_planning_token(Provider::Linear),
        )
        .await
    });
    entered.wait().await;
    let second_ctx = LinearTestContext {
        path: alias,
        store: other,
        graphql_url: String::new(),
    };
    let second = scoped(second_ctx, &url, resolve_planning_token(Provider::Linear));
    let (second, _) = tokio::join!(second, release.wait());
    assert!(first.await.unwrap().unwrap() == "A2");
    assert!(second.unwrap() == "A2");
    assert_eq!(requests.lock().await.len(), 1);
}

#[tokio::test]
async fn linear_oauth_interactive_connection_and_deletion_win_inflight_exchange() {
    let fixture = Fixture::new().await;
    for (response, delete) in [
        (rotated(), false),
        (rejected("invalid_grant"), false),
        (rotated(), true),
    ] {
        fixture.seed(now() - 1).await;
        let (response, entered, release) = gated(response);
        let (url, requests) = test_server::spawn(vec![response]).await;
        let ctx = fixture.context("");
        let resolver = tokio::spawn(async move {
            scoped(ctx, &url, resolve_planning_token(Provider::Linear)).await
        });
        entered.wait().await;
        let winner = token("interactive", "interactive-refresh", now() + 86400);
        if delete {
            fixture.store.delete_provider_token("linear").await.unwrap();
        } else {
            fixture.store.upsert_provider_token(&winner).await.unwrap();
        }
        release.wait().await;
        let result = resolver.await.unwrap();
        if delete {
            assert!(failure_message(result).contains("No Linear credential found"));
            assert!(fixture
                .store
                .get_provider_token("linear")
                .await
                .unwrap()
                .is_none());
        } else {
            assert!(result.unwrap() == "interactive");
            fixture.assert_token(&winner).await;
        }
        assert_eq!(requests.lock().await.len(), 1);
    }
}

#[tokio::test]
async fn linear_oauth_recovers_after_rolled_back_rotation() {
    let fixture = Fixture::new().await;
    let conn = rusqlite::Connection::open(&fixture.database).unwrap();
    for expired in [true, false] {
        let original = fixture.seed(now() + if expired { -1 } else { 60 }).await;
        conn.execute_batch("CREATE TRIGGER reject_rotation BEFORE UPDATE ON provider_tokens BEGIN SELECT RAISE(ABORT, 'fixture rollback'); END").unwrap();
        let (url, requests) = test_server::spawn(vec![rotated(), rotated()]).await;
        let result = fixture.resolve(&url).await;
        if expired {
            let error = failure_message(result);
            assert!(error.contains("persist") && !error.contains("reconnect"));
        } else {
            assert!(result.unwrap() == "A1");
        }
        fixture.assert_token(&original).await;
        conn.execute_batch("DROP TRIGGER reject_rotation").unwrap();
        assert!(fixture.resolve(&url).await.unwrap() == "A2");
        assert!(requests
            .lock()
            .await
            .iter()
            .all(|r| r.body.contains("refresh_token=R1")));
    }
}

#[tokio::test]
async fn linear_oauth_cancelled_lock_waiter_never_exchanges() {
    let fixture = Fixture::new().await;
    let original = fixture.seed(now() - 1).await;
    let lock = planning_refresh_lock(
        Provider::Linear,
        &fixture.database,
        Instant::now() + Duration::from_secs(5),
    )
    .await
    .unwrap();
    let (url, requests) = test_server::spawn(vec![rotated()]).await;
    let future = fixture.resolve(&url);
    assert!(tokio::time::timeout(Duration::from_millis(50), future)
        .await
        .is_err());
    drop(lock);
    assert!(fixture.resolve(&url).await.unwrap() == "A2");
    assert_eq!(requests.lock().await.len(), 1);
    assert!(original.access_token == "A1");
}

#[tokio::test]
async fn linear_oauth_missing_credential_and_legacy_guidance() {
    let fixture = Fixture::new().await;
    let (url, requests) = test_server::spawn(vec![]).await;
    assert!(failure_message(fixture.resolve(&url).await).contains("No Linear credential found"));
    let mut original = fixture.seed(now() - 1).await;
    original.oauth_client_id = None;
    fixture
        .store
        .upsert_provider_token(&original)
        .await
        .unwrap();
    for (reason, reconnect) in [
        (PmRefreshError::ClientConfigurationUnavailable, true),
        (PmRefreshError::ConfigurationLookupFailed, false),
    ] {
        let error = failure_message(
            PM_REFRESH_CONFIG
                .scope(Err(reason), fixture.resolve(&url))
                .await,
        );
        assert_eq!(
            error.contains("doppler run -- lf machine auth login linear"),
            reconnect
        );
        fixture.assert_token(&original).await;
    }
    assert!(requests.lock().await.is_empty());
}

#[tokio::test]
async fn linear_oauth_failed_refresh_checks_expiry_at_return() {
    let fixture = Fixture::new().await;
    for expires_during_request in [false, true] {
        let expires = now() + if expires_during_request { 1 } else { 60 };
        let original = fixture.seed(expires).await;
        let (response, entered, release) = gated(rejected("unknown"));
        let (url, _) = test_server::spawn(vec![response]).await;
        let ctx = fixture.context("");
        let resolver = tokio::spawn(async move {
            scoped(ctx, &url, resolve_planning_token(Provider::Linear)).await
        });
        entered.wait().await;
        if expires_during_request {
            let remaining = (expires as i128 * 1_000_000_000
                - time::OffsetDateTime::now_utc().unix_timestamp_nanos())
            .max(0);
            tokio::time::sleep(Duration::from_nanos(remaining as u64)).await;
        }
        release.wait().await;
        let result = resolver.await.unwrap();
        if expires_during_request {
            assert!(result.is_err());
        } else {
            assert!(result.unwrap() == "A1");
        }
        fixture.assert_token(&original).await;
    }
}

#[tokio::test]
async fn linear_oauth_transport_failure_preserves_grant() {
    let fixture = Fixture::new().await;
    let original = fixture.seed(now() - 1).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        for _ in 0..2 {
            let (socket, _) = listener.accept().await.unwrap();
            drop(socket);
        }
    });
    let error = failure_message(fixture.resolve(&url).await);
    assert!(error.contains("unavailable") && !error.contains("reconnect"));
    fixture.assert_token(&original).await;
    server.await.unwrap();
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // Serialize process-wide Machine selection.
async fn pm_read_linear_oauth_sqlite_contention_has_bounded_failure_and_recovers() {
    let _lock = crate::journal::test_env_lock();
    let _restore = PlanningEnvironment::isolate();
    let fixture = Fixture::new().await;
    std::env::set_var("LF_HOME", fixture.directory.path());
    let (repo, wave) = fixture.planning_repo().await;
    fixture.seed_snapshot(&wave);
    let previous = fixture.wave_refresh_at(&wave);
    let original = fixture.seed(now() - 1).await;
    let conn = rusqlite::Connection::open(&fixture.database).unwrap();
    conn.execute_batch("BEGIN IMMEDIATE").unwrap();
    let (url, requests) = test_server::spawn(vec![rotated(), rotated()]).await;
    let start = Instant::now();
    let result = scoped(
        fixture.context(""),
        &url,
        fixture.force_wave_inventory(&repo),
    )
    .await;
    assert!(result.is_err());
    assert!(start.elapsed() < Duration::from_secs(6));
    assert_eq!(requests.lock().await.len(), 1);
    // Inventory now waits for credential resolution's own deadline. Once that
    // attempt ends, an expired write will decline to commit after SQLite wakes.
    conn.execute_batch("ROLLBACK").unwrap();
    let guard = planning_refresh_lock(
        Provider::Linear,
        &fixture.database,
        Instant::now() + Duration::from_secs(2),
    )
    .await
    .unwrap();
    fixture.assert_token(&original).await;
    assert_eq!(fixture.wave_refresh_at(&wave), previous);
    drop(guard);
    assert!(fixture.resolve(&url).await.unwrap() == "A2");
}

#[derive(Clone)]
struct TraceBuffer(Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for TraceBuffer {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn linear_oauth_proactive_failure_tracing_is_secret_free() {
    // Tracing callsite interest is process-global. Capture in an isolated process
    // so concurrently running tests cannot disable this subscriber's callsites.
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "ops::linear::oauth_tests::oauth_trace_process_entry",
            "--ignored",
            "--nocapture",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[tokio::test]
#[ignore = "isolated tracing entry point"]
async fn oauth_trace_process_entry() {
    let fixture = Fixture::new().await;
    let mut original = fixture.seed(now() + 60).await;
    original.access_token = "synthetic-secret-access".into();
    original.refresh_token = Some("synthetic-secret-refresh".into());
    fixture
        .store
        .upsert_provider_token(&original)
        .await
        .unwrap();
    let (url, _) = test_server::spawn(vec![rejected("synthetic-secret-code")]).await;
    let output = TraceBuffer(Arc::new(std::sync::Mutex::new(Vec::new())));
    let writer = output.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .without_time()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || writer.clone())
        .finish();
    tracing::subscriber::set_global_default(subscriber).unwrap();
    let value = fixture.resolve(&url).await.unwrap();
    assert!(value == original.access_token);
    let captured = String::from_utf8(output.0.lock().unwrap().clone()).unwrap();
    assert!(captured.contains("proactive planning refresh failed"));
    assert!(!captured.contains("synthetic-secret"));
}

#[tokio::test]
async fn linear_oauth_stalled_first_attempt_leaves_time_for_one_replay() {
    let fixture = Fixture::new().await;
    fixture.seed(now() - 1).await;
    let (response, entered, _release) = gated(rotated());
    let (url, requests) = test_server::spawn(vec![response, rotated()]).await;
    let ctx = fixture.context("");
    let start = Instant::now();
    let resolver =
        tokio::spawn(
            async move { scoped(ctx, &url, resolve_planning_token(Provider::Linear)).await },
        );
    entered.wait().await;
    let value = resolver.await.unwrap().unwrap();
    assert!(value == "A2");
    assert!(start.elapsed() < Duration::from_secs(5));
    assert_eq!(requests.lock().await.len(), 2);
}

#[tokio::test]
async fn linear_oauth_stale_rejection_does_not_condemn_expired_winner() {
    let fixture = Fixture::new().await;
    fixture.seed(now() - 1).await;
    let (response, entered, release) = gated(rejected("invalid_grant"));
    let (url, _) = test_server::spawn(vec![response]).await;
    let ctx = fixture.context("");
    let resolver =
        tokio::spawn(
            async move { scoped(ctx, &url, resolve_planning_token(Provider::Linear)).await },
        );
    entered.wait().await;
    let winner = token("newer-access", "newer-refresh", now() - 1);
    fixture.store.upsert_provider_token(&winner).await.unwrap();
    release.wait().await;
    let error = failure_message(resolver.await.unwrap());
    assert!(!error.contains("invalid_grant") && !error.contains("reconnect"));
    fixture.assert_token(&winner).await;
}
