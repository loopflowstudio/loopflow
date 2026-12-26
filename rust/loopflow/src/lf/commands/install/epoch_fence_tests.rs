//! A legacy server stand-in keeps real Unix connections and takes the released
//! admission flock. It has no receipt check or SIGTERM handler. The candidate
//! rehearses an approved release with real SQLite migration and selection code,
//! regardless of which migrations are still unmerged in this checkout. The same
//! socket fixture speaks for the replacement, so no app installation is needed.
use super::*;
use loopflow_execution::installation::{
    ActivationTargets, ArtifactIdentity, ArtifactSet, InstallSelection, InstallSource,
    InstallationState, RecoveryOwner, SwitchPhase,
};
use loopflow_execution::machine::{
    client, socket_path_at,
    wire::{MIN_REVISION, REVISION},
};
use loopflow_model::plan::PLAN_PROTOCOL_VERSION;
use std::os::unix::process::ExitStatusExt;
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

const PERSONAL_PLAN_BOUNDARY: &str = "personal_root_key_settings_usage_rollups";
const READER_BOUNDARY: &str = "work_owned_project_actions";

const SERVER: &str = r#"
import fcntl, json, os, socket, sqlite3, threading

sock = open('socket').read()
sha = open('build').read()
lock = open(os.path.splitext(sock)[0] + '.lock', 'a')
try:
    fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
except BlockingIOError:
    raise SystemExit(73)
if os.path.exists(sock):
    os.unlink(sock)
server = socket.socket(socket.AF_UNIX)
server.bind(sock)
server.listen()

def peer(conn):
    with conn, conn.makefile('rwb') as stream:
        def reply(**message):
            stream.write(json.dumps(message).encode() + b'\n')
            stream.flush()

        for line in stream:
            message = json.loads(line)
            kind = message['type']
            build = dict(instance='fixture', executable_sha256=sha,
                         revision=__REVISION__, min_revision=__MIN_REVISION__)
            if kind == 'status':
                reply(type='status', clients=[], **build)
                return
            if kind == 'hello':
                reply(type='welcome', client_id='fixture', server_revision=__REVISION__,
                      build='fixture', machine=None,
                      limits=dict(max_message=65536, max_connections=8,
                                  max_open=8, max_retained_bytes=65536), **build)
                continue

            operation = message['operation']['kind']
            with sqlite3.connect('loopflow.db') as db:
                if operation == 'plan.apply':
                    writes = db.execute('PRAGMA user_version').fetchone()[0]
                    db.execute(f'PRAGMA user_version = {writes + 1}')
                if operation.startswith('plan.'):
                    value = db.execute('PRAGMA user_version').fetchone()[0]
                else:
                    assert operation == 'config.catalog'
                    if not db.execute("SELECT 1 FROM sqlite_master WHERE name = 'work_links'").fetchone():
                        reply(type='error', id=message['id'], code='unavailable',
                              message='work schema is missing', data=None, revisions=None)
                        continue
                    value = db.execute('SELECT COUNT(*) FROM work_links').fetchone()[0]
            reply(type='response', id=message['id'], result=value,
                  trace_id='01234567-89ab-cdef-0123-456789abcdef', revisions=None)

while True:
    threading.Thread(target=peer, args=(server.accept()[0],), daemon=True).start()
"#;

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

struct Rehearsal {
    home: tempfile::TempDir,
    root: PathBuf,
    bin: PathBuf,
    socket: PathBuf,
    receipt: SwitchReceipt,
}

impl Drop for Rehearsal {
    fn drop(&mut self) {
        if self.socket.exists() {
            if let Ok(mut fence) = lock_switch_server(&self.receipt.target.store) {
                let _ = fence.stop_server();
            }
        }
    }
}

impl Rehearsal {
    fn new(before: &str) -> Self {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().canonicalize().unwrap();
        let root = path.join("install");
        let bin = path.join("bin");
        fs::create_dir(&bin).unwrap();
        let python = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|path| path.join("python3"))
            .find(|path| path.is_file())
            .expect("python3 for the released server fixture");
        let candidate = bin.join("candidate");
        fs::write(&candidate, "candidate build").unwrap();
        let store = path.join("loopflow.db");
        let conn = rusqlite::Connection::open(&store).unwrap();
        migrations::apply_before_migration(&conn, before);
        let select = |id: &str, executable: &Path| {
            let identity = CandidateIdentity::current();
            InstallSelection {
                installation_id: id.into(),
                source: InstallSource::Published,
                store: store.clone(),
                artifact_set: ArtifactSet {
                    id: id.into(),
                    source: InstallSource::Published,
                    source_revision: identity.source_revision,
                    source_identity: identity.source_identity,
                    build_label: None,
                    content_sha256: installation::artifact_set_sha256(executable, None, None)
                        .unwrap(),
                    artifacts: vec![
                        ArtifactIdentity::capture(ArtifactRole::Cli, executable).unwrap()
                    ],
                },
            }
        };
        let prior = select("prior", &python);
        let target = select("target", &candidate);
        let cli = bin.join("lf");
        std::os::unix::fs::symlink(&prior.artifact_set.artifacts[0].path, &cli).unwrap();
        installation::write_active(
            &root,
            &installation::ActiveInstall {
                schema_version: 1,
                selection: prior.clone(),
                published_fallback: prior.artifact_set.clone(),
                retained_published_sets: vec![prior.artifact_set.clone()],
            },
        )
        .unwrap();
        let socket = socket_path_at(&path).unwrap();
        fs::write(
            path.join("server"),
            SERVER
                .replace("__REVISION__", &REVISION.to_string())
                .replace("__MIN_REVISION__", &MIN_REVISION.to_string()),
        )
        .unwrap();
        fs::write(path.join("socket"), socket.as_os_str().as_encoded_bytes()).unwrap();
        Self {
            home,
            root,
            bin,
            socket,
            receipt: SwitchReceipt {
                schema_version: 1,
                id: "rehearsal".into(),
                coordinator: prior.artifact_set.artifacts[0].clone(),
                candidate: target.artifact_set.artifacts[0].clone(),
                published_fallback: Some(prior.artifact_set.clone()),
                target_published_fallback: Some(target.artifact_set.clone()),
                prior: Some(prior),
                target,
                phase: SwitchPhase::Planned,
                recovery_owner: RecoveryOwner::Coordinator,
                target_store_advance_started: false,
                target_store_advanced: false,
                active_selection_committed: false,
                activation: ActivationTargets {
                    cli,
                    daemon: None,
                    app: None,
                    legacy_app: None,
                },
                app_was_running: false,
                disposable_store_owned: false,
                server_fence: None,
            },
        }
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.receipt.coordinator.path);
        command
            .args(["server", "run"])
            .current_dir(self.home.path());
        command
    }

    fn start(&self, sha: &str) -> Process {
        fs::write(self.home.path().join("build"), sha).unwrap();
        let mut process = Process(
            self.command()
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let until = Instant::now() + Duration::from_secs(5);
        while std::os::unix::net::UnixStream::connect(&self.socket).is_err() {
            assert!(
                process.0.try_wait().unwrap().is_none(),
                "server fixture exited"
            );
            assert!(Instant::now() < until, "server fixture did not listen");
            std::thread::sleep(Duration::from_millis(10));
        }
        process
    }

    fn stage(&mut self) -> Option<EpochFence> {
        let fence = plan_switch_fence(&mut self.receipt, false).unwrap();
        installation::write_switch(&self.root, &self.receipt).unwrap();
        fence
    }

    fn connect(&self) -> client::Connection {
        let connection = client::Connection::open_at(&self.socket).unwrap();
        connection
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        connection
    }

    fn selected(&self) -> InstallSelection {
        match installation::read_state(&self.root).unwrap() {
            InstallationState::Settled(active) => active.selection,
            state => panic!("expected settled selection, found {state:?}"),
        }
    }
}

fn changes() -> serde_json::Value {
    serde_json::json!({"kind": "plan.changes", "protocol_version": 1, "repository": "repo_rehearsal", "since": null})
}

fn apply() -> serde_json::Value {
    serde_json::json!({"kind": "plan.apply", "protocol_version": 1, "repository": "repo_rehearsal",
                      "sender_machine": "home_rehearsal", "sender_seq": 1, "records": []})
}

#[test]
fn the_old_build_is_stopped_before_v3_validation_and_migration() {
    assert_fenced_cutover(&mut Rehearsal::new(PERSONAL_PLAN_BOUNDARY));
}

#[test]
fn a_reader_floor_alone_stops_the_old_server_and_starts_the_selected_build() {
    let mut fixture = Rehearsal::new(READER_BOUNDARY);
    let store = &fixture.receipt.target.store;
    let conn = rusqlite::Connection::open(store).unwrap();
    assert_eq!(
        migrations::store_planning_epoch(&conn).unwrap(),
        Some(PLAN_PROTOCOL_VERSION)
    );
    assert_fenced_cutover(&mut fixture);
    let upgrade = &fixture.receipt.server_fence.as_ref().unwrap().upgrade;
    assert_eq!(upgrade.target_planning_epoch, PLAN_PROTOCOL_VERSION);

    // A later additive migration must not hide the floor recorded by the rewrite.
    let floor: String = conn.query_row(
        "SELECT reader_floor FROM schema_migrations WHERE reader_floor IS NOT NULL ORDER BY rowid DESC LIMIT 1",
        [],
        |row| row.get(0),
    ).unwrap();
    assert_eq!(upgrade.target_reader_floor, Some(floor));
}

fn assert_fenced_cutover(fixture: &mut Rehearsal) {
    let mut old = fixture.start(&fixture.receipt.coordinator.sha256);
    let mut reader = fixture.connect();
    let mut writer = fixture.connect();
    assert_eq!(reader.query(changes()).unwrap().result, 0);
    assert_eq!(writer.request(apply()).unwrap().result, 1);

    let fence = fixture.stage();
    let root = &fixture.root;
    // The real preflight only permits migrations already on main.
    let fence = advance_fenced_store(root, &mut fixture.receipt, fence.unwrap(), |_| {
        assert_eq!(
            old.0.try_wait().unwrap().unwrap().signal(),
            Some(libc::SIGTERM)
        );
        Ok(Verdict::PromoteAndMigrate)
    })
    .unwrap();
    assert_eq!(
        installation::pending_server_upgrade(&fixture.receipt.target.store).unwrap(),
        None
    );
    assert!(reader.query(changes()).is_err());
    assert!(writer.request(apply()).is_err());
    assert_eq!(fixture.command().status().unwrap().code(), Some(73));
    assert!(!fixture.socket.exists());
    assert_eq!(
        fs::read_link(&fixture.receipt.activation.cli).unwrap(),
        fixture.receipt.coordinator.path
    );

    activate_switch_targets(root, &mut fixture.receipt, None).unwrap();
    let mut receipt = fixture.receipt.clone();
    let mut replacement = None;
    finish_switch(root, &mut receipt, &fixture.bin, Some(fence), |receipt| {
        assert_eq!(fixture.selected(), receipt.target);
        assert_eq!(
            fs::read_link(&receipt.activation.cli)?,
            receipt.candidate.path
        );
        replacement = Some(fixture.start(&receipt.candidate.sha256));
        let ready = client::status_at(&fixture.socket).unwrap();
        assert!(verify_promoted_server(
            &fixture.socket,
            &ready,
            Some(&fixture.receipt.coordinator.sha256)
        )
        .is_err());
        verify_promoted_server(&fixture.socket, &ready, Some(&receipt.candidate.sha256))
    })
    .unwrap();
    assert!(replacement.is_some());
}

#[test]
fn a_current_store_does_not_fence_the_server() {
    let mut fixture = Rehearsal::new(PERSONAL_PLAN_BOUNDARY);
    store::opening::open_for_promotion(&fixture.receipt.target.store).unwrap();
    let _old = fixture.start(&fixture.receipt.coordinator.sha256);
    let mut peer = fixture.connect();
    let fence = fixture.stage();
    assert!(fence.is_none());
    assert!(fixture.receipt.server_fence.is_none());
    let verdict = build_preview(&fixture.receipt.target.store).verdict;
    assert_eq!(verdict, Verdict::Promote);
    let receipt = &mut fixture.receipt;
    assert_eq!(peer.query(changes()).unwrap().result, 0);
    advance_switch_store(&fixture.root, receipt, &verdict).unwrap();
    assert_eq!(peer.query(changes()).unwrap().result, 0);
}

#[test]
fn migration_failure_restores_the_prior_service() {
    assert_restored_after_failure("unify_work_tree");
}

#[test]
fn failed_reader_floor_migration_restores_the_prior_service() {
    assert_restored_after_failure(READER_BOUNDARY);
}

fn assert_restored_after_failure(before: &str) {
    let mut fixture = Rehearsal::new(before);
    let mut old = fixture.start(&fixture.receipt.coordinator.sha256);
    let fence = fixture.stage();
    let root = &fixture.root;
    // Candidate validation succeeds. Only the live advance fails.
    fs::create_dir(fixture.home.path().join("loopflow.db.migration.lock")).unwrap();
    let result = advance_fenced_store(root, &mut fixture.receipt, fence.unwrap(), |_| {
        Ok(Verdict::PromoteAndMigrate)
    });
    assert_eq!(
        old.0.try_wait().unwrap().unwrap().signal(),
        Some(libc::SIGTERM)
    );
    let error = result.unwrap_err();
    assert!(
        format!("{error:#}").contains("open migration lock"),
        "{error:#}"
    );
    let mut restored = fixture.connect();
    assert_eq!(
        restored.welcome().executable_sha256,
        fixture.receipt.coordinator.sha256
    );
    assert_eq!(restored.query(changes()).unwrap().result, 0);
    assert_eq!(
        installation::pending_server_upgrade(&fixture.receipt.target.store)
            .unwrap()
            .as_ref(),
        fixture.receipt.server_fence.as_ref().map(|f| &f.upgrade)
    );
    assert_eq!(fixture.selected(), *fixture.receipt.prior.as_ref().unwrap());
}

#[test]
fn pre_advance_recovery_clears_the_receipt() {
    let mut fixture = Rehearsal::new("unify_work_tree");
    let _old = fixture.start(&fixture.receipt.coordinator.sha256);
    drop(fixture.stage());
    assert_eq!(fixture.receipt.recovery_owner, RecoveryOwner::Candidate);
    let mut receipt = fixture.receipt.clone();
    recover_fenced_switch(&fixture.root, &mut receipt, &fixture.bin, |_| {
        panic!("candidate started before advance")
    })
    .unwrap();
    assert_eq!(fixture.selected(), *receipt.prior.as_ref().unwrap());
    assert_eq!(fixture.connect().query(changes()).unwrap().result, 0);
}

#[test]
fn recovery_after_sqlite_commit_never_restores_the_old_selection() {
    assert_recovery_after_commit("unify_work_tree");
}

#[test]
fn recovery_after_a_reader_floor_commit_never_restores_the_old_selection() {
    assert_recovery_after_commit(READER_BOUNDARY);
}

fn assert_recovery_after_commit(before: &str) {
    let mut fixture = Rehearsal::new(before);
    let _old = fixture.start(&fixture.receipt.coordinator.sha256);
    let fence = fixture.stage();
    let root = &fixture.root;
    let mut fence = fence.unwrap();
    fence.stop_server().unwrap();
    fixture.receipt.phase = SwitchPhase::Advancing;
    fixture.receipt.target_store_advance_started = true;
    installation::write_switch(root, &fixture.receipt).unwrap();
    store::opening::open_for_promotion(&fixture.receipt.target.store).unwrap();
    // Process interruption after SQLite commit but before the receipt write.
    assert!(installation::clear_switch(root, &fixture.receipt.id).is_err());
    drop(fence);

    let InstallationState::Switching(mut receipt) = installation::read_state(root).unwrap() else {
        panic!("missing receipt for interrupted switch");
    };
    assert!(!receipt.target_store_advanced);
    let result = recover_fenced_switch(root, &mut receipt, &fixture.bin, |_| {
        assert_eq!(fixture.selected(), fixture.receipt.target);
        assert!(!fixture.socket.exists());
        Err(anyhow!("fixture replacement is unready"))
    });
    let error = format!("{:#}", result.unwrap_err());
    assert!(
        error.contains("lf install server") && error.contains("lf server status"),
        "{error}"
    );
    assert_eq!(fixture.selected(), fixture.receipt.target);
    assert_eq!(
        fs::read_link(&receipt.activation.cli).unwrap(),
        receipt.candidate.path
    );
    assert!(!fixture.socket.exists());

    let _replacement = fixture.start(&receipt.candidate.sha256);
    verify_promoted_server(
        &fixture.socket,
        &client::status_at(&fixture.socket).unwrap(),
        Some(&receipt.candidate.sha256),
    )
    .unwrap();
}

#[test]
fn promotion_refresh_requires_a_listening_server() {
    let fixture = Rehearsal::new("workspace_shell_ownership");
    let home = fixture.home.path();
    let old = fixture.start(&fixture.receipt.coordinator.sha256);
    assert_eq!(
        listening_server(home).unwrap().as_ref(),
        Some(&fixture.socket)
    );
    drop(old);
    assert!(fixture.socket.exists());
    assert_eq!(listening_server(home).unwrap(), None);
}

#[test]
fn hold_precedes_same_epoch_advance_and_survives_candidate_failure() {
    let mut fixture = Rehearsal::new("workspace_shell_ownership");
    let mut old = fixture.start(&fixture.receipt.coordinator.sha256);
    let home = fixture.home.path();
    let switch = &mut fixture.receipt;
    let candidate = &switch.candidate.path;
    fs::write(
        candidate,
        r#"#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
test "$1 $2" = "install advance-switch"
test -s verification-hold
test ! -S "$(cat socket)"
touch observed-hold
exit 23
"#,
    )
    .unwrap();
    fs::set_permissions(candidate, fs::Permissions::from_mode(0o755)).unwrap();
    switch.candidate = ArtifactIdentity::capture(ArtifactRole::Cli, candidate).unwrap();
    switch.target.artifact_set.artifacts[0] = switch.candidate.clone();
    switch.target.artifact_set.content_sha256 =
        installation::artifact_set_sha256(&switch.candidate.path, None, None).unwrap();
    switch.target_published_fallback = Some(switch.target.artifact_set.clone());

    let fence = plan_switch_fence(switch, true).unwrap();
    let error = advance_installation(
        &fixture.root,
        switch,
        fence,
        false,
        &Verdict::PromoteAndMigrate,
    )
    .unwrap_err();
    assert!(home.join("observed-hold").exists(), "{error:#}");
    assert!(error.to_string().contains("23"), "{error:#}");
    assert_eq!(old.0.wait().unwrap().signal(), Some(libc::SIGTERM));
    assert!(switch.server_fence.is_none());
    assert!(installation::server::held_since(home).unwrap().is_some());
    assert!(!fixture.socket.exists());
}
