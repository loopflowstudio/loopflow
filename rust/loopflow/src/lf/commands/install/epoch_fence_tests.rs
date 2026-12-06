//! A protocol-1 stand-in keeps real Unix connections and takes the released
//! admission flock. It has no receipt check or SIGTERM handler. The candidate
//! runs the real SQLite migration and selection code; the same socket fixture
//! speaks for the replacement so no OS account or app installation is needed.
use super::*;
use crate::server::wire::Operation;
use loopflow_execution::installation::{
    ActivationTargets, ArtifactIdentity, ArtifactSet, InstallSelection, InstallSource,
    InstallationState, RecoveryOwner, SwitchPhase,
};
use loopflow_execution::machine::{client, socket_path_at};
use std::os::unix::process::ExitStatusExt;
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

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
            build = dict(instance='fixture', executable_sha256=sha, revision=17, min_revision=17)
            if kind == 'status':
                reply(type='status', clients=[], **build)
                return
            if kind == 'hello':
                reply(type='welcome', client_id='fixture', server_revision=17, build='fixture',
                      machine=None, limits=dict(max_message=65536, max_connections=8,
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
                    assert operation == 'machine.self'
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
                let _ = fence.fence_for_epoch_change();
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
        fs::write(path.join("server"), SERVER).unwrap();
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
                phase: SwitchPhase::TargetPrepared,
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
        let fence = plan_switch_fence(&mut self.receipt).unwrap();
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

    fn rebuild_readiness(&self) -> client::Status {
        let sha = self.connect().welcome().executable_sha256.clone();
        client::Status {
            executable_sha256: Some(sha),
            socket: self.socket.clone(),
            ready: true,
            listening: true,
            revision: Some(17),
            instance: Some("fixture".into()),
            clients: vec![],
            error: None,
        }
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
fn the_old_build_cannot_serve_between_migration_and_activation() {
    let mut fixture = Rehearsal::new("unify_work_tree");
    let mut old = fixture.start(&fixture.receipt.coordinator.sha256);
    let mut reader = fixture.connect();
    let mut writer = fixture.connect();
    assert_eq!(reader.query(changes()).unwrap().result, 0);
    assert_eq!(writer.request(apply()).unwrap().result, 1);

    let fence = fixture.stage();
    let root = &fixture.root;
    let fence = fence_and_advance(root, &mut fixture.receipt, fence, |receipt| {
        advance_switch_store(root, receipt, &fenced_switch_verdict(receipt)?)
    })
    .unwrap();
    assert_eq!(
        old.0.try_wait().unwrap().unwrap().signal(),
        Some(libc::SIGTERM)
    );
    assert_eq!(
        installation::pending_planning_epoch(&fixture.receipt.target.store).unwrap(),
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

    activate_switch_targets(root, &fixture.receipt, None).unwrap();
    mark_switch_activated(root, &mut fixture.receipt).unwrap();
    let mut receipt = fixture.receipt.clone();
    let mut replacement = None;
    finish_switch(root, &mut receipt, &fixture.bin, fence, |receipt| {
        assert_eq!(fixture.selected(), receipt.target);
        assert_eq!(
            fs::read_link(&receipt.activation.cli)?,
            receipt.candidate.path
        );
        replacement = Some(fixture.start(&receipt.candidate.sha256));
        let ready = fixture.rebuild_readiness();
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
fn an_additive_migration_does_not_fence_the_server() {
    let mut fixture = Rehearsal::new("workspace_run_admission");
    let _old = fixture.start(&fixture.receipt.coordinator.sha256);
    let mut peer = fixture.connect();
    let fence = fixture.stage();
    assert!(fence.is_none());
    assert!(fixture.receipt.server_fence.is_none());
    assert!(matches!(
        build_preview(&fixture.receipt.target.store).verdict,
        Verdict::PromoteAndMigrate
    ));
    fence_and_advance(&fixture.root, &mut fixture.receipt, fence, |receipt| {
        assert_eq!(peer.query(changes())?.result, 0);
        // This is the store effect normally performed by the pinned child.
        receipt.phase = SwitchPhase::Advancing;
        receipt.recovery_owner = RecoveryOwner::Candidate;
        receipt.target_store_advance_started = true;
        installation::write_switch(&fixture.root, receipt)?;
        advance_published_store(&fixture.root, receipt)?;
        assert_eq!(peer.query(changes())?.result, 0);
        Ok(())
    })
    .unwrap();
}

#[test]
fn migration_failure_restores_the_prior_service() {
    let mut fixture = Rehearsal::new("unify_work_tree");
    let mut old = fixture.start(&fixture.receipt.coordinator.sha256);
    let fence = fixture.stage();
    let root = &fixture.root;
    let connection = rusqlite::Connection::open(&fixture.receipt.target.store).unwrap();
    connection
        .execute_batch("CREATE TABLE task_completion_requests (conflict INTEGER);")
        .unwrap();
    drop(connection);

    let result = fence_and_advance(root, &mut fixture.receipt, fence, |receipt| {
        advance_switch_store(root, receipt, &Verdict::PromoteAndMigrate)
    });
    // Always retire the test's detached rollback server, including after a
    // verification failure.
    let restored = client::Connection::open_at(&fixture.socket).and_then(|mut peer| {
        assert_eq!(
            peer.welcome().executable_sha256,
            fixture.receipt.coordinator.sha256
        );
        peer.set_read_timeout(Some(Duration::from_secs(2)))?;
        peer.query(changes())
    });
    lock_switch_server(&fixture.receipt.target.store)
        .unwrap()
        .fence_for_epoch_change()
        .unwrap();
    assert_eq!(
        old.0.try_wait().unwrap().unwrap().signal(),
        Some(libc::SIGTERM)
    );
    let error = result.unwrap_err();
    assert!(
        format!("{error:#}").contains("task_completion_requests"),
        "{error:#}"
    );
    assert_eq!(restored.unwrap().result, 0);
    assert_eq!(
        installation::pending_planning_epoch(&fixture.receipt.target.store).unwrap(),
        Some(2)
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
    let mut fixture = Rehearsal::new("unify_work_tree");
    let _old = fixture.start(&fixture.receipt.coordinator.sha256);
    let fence = fixture.stage();
    let root = &fixture.root;
    let fence = fence_and_advance(root, &mut fixture.receipt, fence, |receipt| {
        receipt.phase = SwitchPhase::Advancing;
        receipt.target_store_advance_started = true;
        installation::write_switch(root, receipt)?;
        store::opening::open_for_promotion(&receipt.target.store)?;
        // Process interruption after SQLite commit but before the receipt write.
        Ok(())
    })
    .unwrap();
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
        &fixture.rebuild_readiness(),
        Some(&receipt.candidate.sha256),
    )
    .unwrap();
    fixture
        .connect()
        .query(Operation::Read(super::super::read::Read::MachineSelf))
        .unwrap();
}
