use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use loopflow_test_support::TestRepo;

fn run_lf(home: &Path, args: &[&str]) -> Output {
    lf_command(home, args).output().unwrap()
}

fn lf_command(home: &Path, args: &[&str]) -> Command {
    let binary_dir = Path::new(env!("CARGO_BIN_EXE_lf")).parent().unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_lf"));
    command
        .args(args)
        .current_dir(home)
        .env("HOME", home)
        .env("LF_HOME", home)
        .env("LF_BIN", env!("CARGO_BIN_EXE_lf"))
        .env_remove("LF_AS")
        .env("NO_COLOR", "1")
        .env(
            "PATH",
            format!(
                "{}:{}",
                binary_dir.display(),
                std::env::var("PATH").unwrap()
            ),
        )
        // Doctor prefers the compiled source root; scope even git -C there to
        // this fixture so freshness checks cannot fetch into a shared checkout.
        .env("GIT_DIR", home.join(".git"))
        .env("GIT_WORK_TREE", home)
        .env("GIT_ALLOW_PROTOCOL", "file")
        .env_remove("LF_TRACE_ID")
        .env_remove("LF_PROCESS_ID")
        .env_remove("LF_WAVE_ID")
        .env_remove("LF_CAPTURE_KEY");
    command
}

#[test]
fn footprint_requires_every_wire_field() {
    use loopflow_execution::disk::Footprint;
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/dto/doctor_footprint.json"
    ))
    .unwrap();
    let report: Footprint = serde_json::from_value(fixture.clone()).unwrap();
    assert_eq!(serde_json::to_value(report).unwrap(), fixture);
    for key in fixture.as_object().unwrap().keys() {
        let mut missing = fixture.clone();
        missing.as_object_mut().unwrap().remove(key);
        assert!(
            serde_json::from_value::<Footprint>(missing).is_err(),
            "{key}"
        );
    }
}

#[test]
fn doctor_measures_home_without_writing_databases_or_copying_to_temp() {
    use std::os::unix::fs::MetadataExt;
    let repo = TestRepo::new();
    let home = repo.path();
    let tmp = tempfile::tempdir().unwrap();
    let db = home.join("loopflow.db");
    let history = home.join("history.db");
    let _store = loopflow_execution::store::open_sqlite(&db).unwrap();
    // Keep the sidecars live across both reads, as on a running Machine.
    let history_writer = rusqlite::Connection::open(&history).unwrap();
    history_writer
        .execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE footprint_test(id INTEGER);")
        .unwrap();
    for name in ["loopflow.db.backup-old", "runs/log", "bin/lf-test"] {
        let path = home.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, [7; 8192]).unwrap();
    }
    let bytes = |name: &str| home.join(name).metadata().unwrap().blocks() * 512;
    let store = bytes("loopflow.db") + bytes("history.db");
    let wal = bytes("loopflow.db-wal")
        + bytes("loopflow.db-shm")
        + bytes("history.db-wal")
        + bytes("history.db-shm");
    let backups = bytes("loopflow.db.backup-old");
    let captures = bytes("runs") + bytes("runs/log");
    let binaries = bytes("bin") + bytes("bin/lf-test");
    let snapshot = || {
        let names = fs::read_dir(home)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect::<std::collections::BTreeSet<_>>();
        (
            names,
            fs::read(&db).unwrap(),
            fs::read(&history).unwrap(),
            tmp.path().metadata().unwrap().modified().unwrap(),
        )
    };
    let before = snapshot();
    let run = |args: &[&str]| {
        let output = lf_command(home, args)
            .env("TMPDIR", tmp.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    let report: serde_json::Value =
        serde_json::from_str(&run(&["machine", "doctor", "--json"])).unwrap();
    assert_eq!(
        report["footprint"],
        serde_json::json!({
            "store_bytes":store, "wal_bytes":wal, "migration_backups_bytes":backups,
            "captures_bytes":captures, "binaries_bytes":binaries,
            "total_bytes":store+wal+backups+captures+binaries,
            "warning_threshold_bytes":10737418240u64, "truncated":false, "unreadable_paths":0
        })
    );
    let human = run(&["doctor"]);
    let check = report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "footprint")
        .unwrap();
    assert_eq!(check["status"], "ok");
    assert!(
        human.lines().any(|line| line.contains("footprint")
            && line.contains("10 GiB")
            && line.contains(check["detail"].as_str().unwrap())),
        "{human}"
    );
    assert!(
        before == snapshot(),
        "doctor changed Home, a database or TMPDIR"
    );
}

#[test]
fn doctor_json_reports_the_build_revision_and_freshness_check() {
    let home = TestRepo::new();
    loopflow_execution::store::open_sqlite(&home.path().join("loopflow.db")).unwrap();
    let fetch_head = home.path().join(".git/FETCH_HEAD");
    let before = fs::read(&fetch_head).ok();
    let output = run_lf(home.path(), &["machine", "doctor", "--json"]);
    assert!(
        output.status.success(),
        "lf machine doctor failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    assert_eq!(fs::read(fetch_head).ok(), before);
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        report["store"]["build_source_revision"],
        loopflow::build_info::source_revision()
    );
    assert!(report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .any(|check| check["name"] == "binary-freshness"));
}

#[test]
fn doctor_does_not_initialize_a_missing_database() {
    let home = TestRepo::new();
    let output = run_lf(home.path(), &["machine", "doctor", "--json"]);
    assert!(!output.status.success());
    assert!(!home.path().join("loopflow.db").exists());
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(report["store"]["migration_error"]
        .as_str()
        .unwrap()
        .contains("does not exist"));
    assert!(report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .any(|check| check["name"] == "install-selection"));
}

/// A store a newer lf migrated stays readable: doctor and status reads answer
/// from it instead of refusing the migration they don't know.
#[test]
fn reads_answer_from_a_store_a_newer_build_migrated() {
    let home = TestRepo::new();
    let path = home.path().join("loopflow.db");
    loopflow_execution::store::open_sqlite(&path).unwrap();
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection.execute("INSERT INTO schema_migrations (version, applied_at) VALUES ('9.0.001_future', unixepoch() + 1)", []).unwrap();

    let output = run_lf(home.path(), &["machine", "doctor", "--json"]);
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(report["store"]["migration_error"].is_null(), "{report}");

    let output = run_lf(home.path(), &["work", "ls", "--named"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let latest: String = connection
        .query_row(
            "SELECT version FROM schema_migrations ORDER BY applied_at DESC LIMIT 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(latest, "9.0.001_future");
}

#[test]
fn doctor_keeps_reporting_when_the_database_is_corrupt() {
    let home = TestRepo::new();
    let path = home.path().join("loopflow.db");
    fs::write(&path, b"not a sqlite database").unwrap();
    let output = run_lf(home.path(), &["machine", "doctor", "--json"]);
    assert!(!output.status.success());
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(report["store"]["migration_error"].is_string());
    assert!(report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .any(|check| check["name"] == "store" && check["status"] == "fail"));
    assert_eq!(fs::read(path).unwrap(), b"not a sqlite database");
}

#[test]
fn doctor_warns_about_a_cleaner_that_removed_nothing_and_still_succeeds() {
    let home = TestRepo::new();
    loopflow_execution::store::open_sqlite(&home.path().join("loopflow.db")).unwrap();
    fs::create_dir_all(home.path().join("Library/LaunchAgents")).unwrap();
    fs::create_dir_all(home.path().join("Library/Logs")).unwrap();
    fs::write(
        home.path()
            .join("Library/LaunchAgents/com.loopflow.disk-cleanup.plist"),
        "",
    )
    .unwrap();
    let finished = time::OffsetDateTime::now_utc().unix_timestamp();
    fs::write(
        home.path().join("Library/Logs/loopflow-disk-cleanup.json"),
        format!(
            r#"{{"dry_run": false, "finished_at": {finished}.0, "removed_allocated_bytes": 0, "target_shortfall_bytes": 66800000000}}"#
        ),
    )
    .unwrap();
    let output = run_lf(home.path(), &["machine", "doctor", "--json"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let disk = report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["name"] == "disk")
        .expect("disk check");
    assert_eq!(disk["status"], "warn");
    assert!(disk["detail"]
        .as_str()
        .unwrap()
        .contains("removed nothing against a 66.8 GB shortfall"));
}

#[cfg(target_os = "macos")]
fn doctor_report(home: &Path) -> serde_json::Value {
    let output = run_lf(home, &["machine", "doctor", "--json"]);
    serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|error| panic!("{error}: {}", String::from_utf8_lossy(&output.stderr)))
}

#[cfg(target_os = "macos")]
#[test]
fn doctor_routes_file_access_through_running_server() {
    use loopflow::lf::commands::read::Read;
    use loopflow_execution::machine::{client::Connection, socket_path_at};
    use loopflow_test_support::MachineServer;

    let home = TestRepo::new();
    let home = home.path();
    let contents = home.join("Loopflow Test.app/Contents");
    let helper = contents.join("MacOS/lf");
    fs::create_dir_all(helper.parent().unwrap()).unwrap();
    fs::copy(env!("CARGO_BIN_EXE_lf"), &helper).unwrap();
    fs::write(
        contents.join("Info.plist"),
        r#"<plist version="1.0"><dict><key>CFBundleDisplayName</key><string>Loopflow Test</string></dict></plist>"#,
    ).unwrap();

    let local = doctor_report(home)["file_access"].clone();
    assert!(local.is_object());
    let server = MachineServer::start(helper.to_str().unwrap(), home);
    let served = Connection::open_at(&socket_path_at(home).unwrap())
        .unwrap()
        .query(Read::MachineFileAccess {})
        .unwrap()
        .result;
    assert_eq!(served["subject"]["kind"], "app", "{served}");
    assert_eq!(served["subject"]["name"], "Loopflow Test");
    assert_ne!(local, served);
    assert_eq!(doctor_report(home)["file_access"], served);

    drop(server);
    assert_eq!(doctor_report(home)["file_access"], local);
}

#[cfg(target_os = "macos")]
#[test]
fn doctor_warns_when_the_server_refuses() {
    use loopflow_execution::machine::{socket_path_at, wire::ServerMessage};
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;

    let home = TestRepo::new();
    let listener = UnixListener::bind(socket_path_at(home.path()).unwrap()).unwrap();
    let refusal = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        BufReader::new(&stream)
            .read_line(&mut String::new())
            .unwrap();
        let error = ServerMessage::Error {
            id: None,
            code: loopflow_execution::engine::ErrorCode::Invalid,
            sentence: Some("unsupported operation".into()),
            machine: None,
            data: None,
            revisions: None,
        };
        writeln!(stream, "{}", serde_json::to_string(&error).unwrap()).unwrap();
    });
    let report = doctor_report(home.path());
    assert_eq!(report["file_access"]["subject"]["kind"], "unknown");
    assert_eq!(report["file_access"]["full_disk"], "unknown");
    let check = report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["name"] == "file-access")
        .unwrap();
    assert_eq!(check["status"], "warn");
    assert!(
        check["detail"]
            .as_str()
            .unwrap()
            .contains("unsupported operation"),
        "{check}"
    );
    refusal.join().unwrap();
}

#[test]
fn disk_report_wire() {
    let value: serde_json::Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/dto/machine_disk.json"
    ))
    .unwrap();
    let report: loopflow_execution::disk::MachineDiskReport =
        serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(report).unwrap(), value);
}

#[test]
fn disk_preview_and_prune() {
    use crate::support::{register_sibling_task, register_task_without_pr};
    use loopflow_storage::session_record::new_artifact_key;
    use sha2::Digest;
    use std::time::{Duration, SystemTime};
    let repo = TestRepo::new();
    fs::write(repo.path().join(".gitignore"), "target/\n").unwrap();
    repo.stage_all();
    repo.commit("ignore builds");
    let checkout = |name| repo.create_named_worktree(name).canonicalize().unwrap();
    let done = checkout("finished");
    let idle = checkout("idle");
    let active = checkout("unfinished");
    let live = checkout("live");
    let nested = active.join("managym");
    fs::create_dir(&nested).unwrap();
    fs::write(nested.join("Cargo.lock"), "").unwrap();
    loopflow_execution::git::git_stdout(&active, &["add", "managym/Cargo.lock"]).unwrap();
    for path in [&done, &nested] {
        fs::create_dir(path.join("target")).unwrap();
        fs::write(path.join("target/cache"), vec![42; 1048576]).unwrap();
    }
    let other = TestRepo::new();
    let same_branch = other
        .create_named_worktree("finished")
        .canonicalize()
        .unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let db = home.join("loopflow.db");
    let history = home.join("history.db");
    let registered = register_task_without_pr(home, &done, "finished", "HEAD");
    register_sibling_task(&registered, "INF-124", "unfinished", &active);
    let task = registered.task.id.to_string();
    drop(registered);
    fs::write(home.join("config.yaml"), "history:\n  retention_days: 30\n").unwrap();
    let store = loopflow_execution::store::open_sqlite(&db).unwrap();
    loopflow_execution::repository::location::ensure_repository(
        &store,
        other.path().to_str().unwrap(),
    )
    .unwrap();
    let capture = |id: &str, days| {
        let key = new_artifact_key();
        store.test_session(id, &key);
        let path = loopflow_execution::session_record::record_dir(home, &key).unwrap();
        fs::create_dir_all(&path).unwrap();
        let file = path.join("manifest");
        fs::write(&file, "capture").unwrap();
        for item in [&file, &path] {
            fs::File::open(item)
                .unwrap()
                .set_modified(SystemTime::now() - Duration::from_secs(days * 86400u64))
                .unwrap();
        }
        path
    };
    let expired = capture("old", 45);
    let recent = capture("recent", 10);
    let held = capture("running", 45);
    for id in ["idle", "finished-idle", "primary"] {
        store.test_session(id, &new_artifact_key());
    }
    drop(store);
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute(
        "UPDATE tasks SET planning_state='completed' WHERE id=?1",
        [task],
    )
    .unwrap();
    conn.execute(
        "UPDATE agent_sessions SET completed_at=1 WHERE id IN ('old','recent')",
        [],
    )
    .unwrap();
    conn.execute("UPDATE agent_sessions SET cwd=?1, agent_process_id='agent',attachment_token='agent',agent_started_at=unixepoch(),agent_pid=?2 WHERE id='running'",rusqlite::params![live.to_str().unwrap(),std::process::id()]).unwrap();
    conn.execute(
        "UPDATE agent_sessions SET cwd=?1 WHERE id='primary'",
        [done.to_str().unwrap()],
    )
    .unwrap();
    for (id, path) in [("idle", &idle), ("finished-idle", &done)] {
        conn.execute("UPDATE agent_sessions SET cwd=?1,interactive=1,agent_started_at=1,idle_stopped_at=2,agent_ended_at=2 WHERE id=?2",[path.to_str().unwrap(),id]).unwrap();
    }
    drop(conn);
    loopflow_storage::history::fixture_writer(&db).execute_batch(
        "INSERT INTO session_history(session_id,receipt_key,observed_at,payload) VALUES ('old','old',unixepoch()-45*86400,'{}'),('recent','recent',unixepoch()-10*86400,'{}');
        INSERT INTO turns(session_id,provider_thread,provider_turn,started_at) VALUES ('old','thread','turn',unixepoch()-45*86400);"
    ).unwrap();
    let run = |flag: &str| {
        let output = Command::new(env!("CARGO_BIN_EXE_lf"))
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("HOME", home)
            .env("LF_HOME", home)
            .env("GIT_ALLOW_PROTOCOL", "file")
            .current_dir(repo.path())
            .args(["machine", "doctor", flag, "--json"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{} {}",
            String::from_utf8_lossy(&output.stderr),
            String::from_utf8_lossy(&output.stdout)
        );
        let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(value["warnings"], serde_json::json!([]), "{value}");
        assert_eq!(value["failures"], serde_json::json!([]), "{value}");
        let _: loopflow_execution::disk::MachineDiskReport =
            serde_json::from_value(value.clone()).unwrap();
        value
    };
    let snapshot = || {
        let mut files = std::collections::BTreeMap::new();
        let mut pending = vec![repo.path().join(".git"), db.clone(), history.clone()];
        while let Some(path) = pending.pop() {
            if path.is_dir() {
                pending.extend(fs::read_dir(path).unwrap().map(|e| e.unwrap().path()));
            } else {
                files.insert(path.clone(), sha2::Sha256::digest(fs::read(path).unwrap()));
            }
        }
        files
    };
    let entries = || {
        fs::read_dir(home)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect::<std::collections::BTreeSet<_>>()
    };
    let names = entries();
    let before = snapshot();
    let preview = run("--disk");
    assert_eq!(before, snapshot());
    assert_eq!(names, entries());
    assert_eq!(
        names,
        preview["home"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["name"].as_str().unwrap().to_owned())
            .collect()
    );
    assert!(
        preview["worktrees"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["path"] == same_branch.to_str().unwrap() && e["action"] == "keep"),
        "{preview}"
    );
    assert_eq!(preview["history_policy"]["retention_days"], 30);
    assert_eq!(preview["expired_history_rows"], 1);
    assert_eq!(preview["expired_captures"]["count"], 1);
    assert!(expired.exists() && done.exists());
    let tree = |name: &str| {
        preview["worktrees"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["branch"] == name && t["path"] != same_branch.to_str().unwrap())
            .unwrap()
    };
    assert_eq!(tree("finished")["reason"], "finished-task", "{preview}");
    assert_eq!(tree("idle")["reason"], "dormant-session");
    assert_eq!(tree("live")["reason"], "running-session");
    assert!(
        tree("unfinished")["build_allocated_bytes"]
            .as_u64()
            .unwrap()
            >= 1048576
    );
    let expected_reclaimable = preview["expired_captures"]["allocated_bytes"]
        .as_u64()
        .unwrap()
        + tree("finished")["allocated_bytes"].as_u64().unwrap();
    assert_eq!(
        preview["reclaimable_allocated_bytes"].as_u64().unwrap(),
        expected_reclaimable
    );
    let applied = run("--prune");
    assert_eq!(
        applied["reclaimable_allocated_bytes"].as_u64().unwrap(),
        expected_reclaimable
    );
    assert_eq!(applied["store"]["forgotten_history"], 1);
    assert!(!expired.exists() && !done.exists());
    assert!(
        recent.exists()
            && held.exists()
            && idle.exists()
            && live.exists()
            && nested.join("target/cache").exists()
    );
    let conn = rusqlite::Connection::open(&db).unwrap();
    assert!(conn
        .query_row(
            "SELECT ended_at IS NOT NULL FROM workspaces WHERE branch='finished'",
            [],
            |r| r.get::<_, bool>(0)
        )
        .unwrap());
    let conn = rusqlite::Connection::open(&history).unwrap();
    assert_eq!(
        conn.query_row("SELECT session_id FROM session_history", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "recent"
    );
    assert_eq!(
        conn.query_row("SELECT count(*) FROM turns", [], |r| r.get::<_, u64>(0))
            .unwrap(),
        1
    );
    let after = run("--disk");
    assert!(same_branch.exists());
    let total = |r: &serde_json::Value| {
        r["worktrees"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["allocated_bytes"].as_u64().unwrap())
            .sum::<u64>()
    };
    assert!(total(&after) < total(&preview));
    assert_eq!(after["expired_captures"]["count"], 0);
    assert_eq!(after["expired_history_rows"], 0);
    assert_eq!(after["reclaimable_allocated_bytes"], 0);
    assert!(after["worktrees"]
        .as_array()
        .unwrap()
        .iter()
        .all(|t| t["action"] == "keep"));
}

#[test]
fn prune_reports_sizing_warnings_without_failing_and_counts_home_worktrees_once() {
    use std::os::unix::fs::PermissionsExt;

    let repo = TestRepo::new();
    fs::write(repo.path().join(".gitignore"), "target/\n").unwrap();
    repo.stage_all();
    repo.commit("ignore builds");
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let db = home.join("loopflow.db");
    let under_home = home.join("workspaces/repo/done");
    fs::create_dir_all(under_home.parent().unwrap()).unwrap();
    let status = Command::new("git")
        .args([
            "-C",
            repo.path().to_str().unwrap(),
            "worktree",
            "add",
            "-b",
            "done",
            under_home.to_str().unwrap(),
            "HEAD",
        ])
        .status()
        .unwrap();
    assert!(status.success());
    let done = under_home.canonicalize().unwrap();
    fs::create_dir(done.join("target")).unwrap();
    fs::write(done.join("target/payload"), vec![7u8; 65536]).unwrap();
    let registered = crate::support::register_task_without_pr(home, &done, "done", "HEAD");
    let task = registered.task.id.to_string();
    drop(registered);
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute(
            "UPDATE tasks SET planning_state='completed' WHERE id=?1",
            [task],
        )
        .unwrap();

    // Unreadable directory outside managed cleanup produces a sizing warning, not a cleanup failure.
    let unreadable = home.join("scratch/blocked");
    fs::create_dir_all(&unreadable).unwrap();
    fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o000)).unwrap();

    let run = |flag: &str| {
        Command::new(env!("CARGO_BIN_EXE_lf"))
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("HOME", home)
            .env("LF_HOME", home)
            .env("GIT_ALLOW_PROTOCOL", "file")
            .current_dir(repo.path())
            .args(["machine", "doctor", flag, "--json"])
            .output()
            .unwrap()
    };

    let preview_out = run("--disk");
    assert!(preview_out.status.success());
    let preview: serde_json::Value = serde_json::from_slice(&preview_out.stdout).unwrap();
    let ws = preview["home"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["name"] == "workspaces")
        .unwrap();
    let tree_bytes = preview["worktrees"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["branch"] == "done")
        .unwrap()["allocated_bytes"]
        .as_u64()
        .unwrap();
    assert!(tree_bytes >= 65536);
    assert_eq!(ws["reclaimable_bytes"].as_u64().unwrap(), tree_bytes);
    // Home worktree is counted once in the report total, not doubled.
    assert_eq!(
        preview["reclaimable_allocated_bytes"].as_u64().unwrap(),
        tree_bytes
    );

    let prune_out = run("--prune");
    let _ = fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o755));
    assert!(
        prune_out.status.success(),
        "{} {}",
        String::from_utf8_lossy(&prune_out.stderr),
        String::from_utf8_lossy(&prune_out.stdout)
    );
    let applied: serde_json::Value = serde_json::from_slice(&prune_out.stdout).unwrap();
    assert!(
        !applied["warnings"].as_array().unwrap().is_empty(),
        "expected sizing warning for unreadable dir: {applied}"
    );
    assert_eq!(applied["failures"], serde_json::json!([]));
    assert!(!done.exists());

    // Invalid config pauses expiry and fails --prune, while --disk still exits 0 with a warning.
    fs::write(home.join("config.yaml"), "history: [\n").unwrap();
    let bad_preview = run("--disk");
    assert!(bad_preview.status.success());
    let bad_preview_json: serde_json::Value = serde_json::from_slice(&bad_preview.stdout).unwrap();
    assert!(!bad_preview_json["warnings"].as_array().unwrap().is_empty());
    assert_eq!(bad_preview_json["failures"], serde_json::json!([]));

    let bad_prune = run("--prune");
    assert!(!bad_prune.status.success());
    let bad_prune_json: serde_json::Value = serde_json::from_slice(&bad_prune.stdout).unwrap();
    assert!(!bad_prune_json["failures"].as_array().unwrap().is_empty());
}

#[test]
fn server_maintenance_prunes_finished_worktrees_and_keeps_protected_checkouts() {
    use crate::support::{register_sibling_task, register_task_without_pr};
    use loopflow_execution::git::git_stdout;
    use loopflow_test_support::MachineServer;
    use std::os::unix::fs::PermissionsExt;
    use std::time::{Duration, Instant, SystemTime};

    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let db = home.join("loopflow.db");
    // Maintenance visits repositories in path order. Wait for the last one's build removal.
    let mut repos = [TestRepo::new(), TestRepo::new(), TestRepo::new()];
    repos.sort_by_key(|repo| repo.path().canonicalize().unwrap());
    let [online, offline, repo] = &repos;
    let github = |repo: &TestRepo, branch: &str| {
        let path = repo.create_named_worktree(branch).canonicalize().unwrap();
        git_stdout(
            repo.path(),
            &[
                "remote",
                "set-url",
                "origin",
                &format!("https://github.com/test/{branch}.git"),
            ],
        )
        .unwrap();
        path
    };
    let open = github(online, "review");
    let unknown = github(offline, "offline");
    let gh = home.join("gh");
    fs::write(&gh, r#"#!/bin/sh
case "$*" in
  *offline*) touch "$LF_HOME/offline-called"; exit 1 ;;
  *review*) touch "$LF_HOME/review-called"
    echo '{"data":{"repository":{"b0":{"pageInfo":{"hasNextPage":false},"nodes":[{"number":1,"state":"OPEN","headRefOid":"different"}]}}}}' ;;
  *) exit 2 ;;
esac
"#).unwrap();
    fs::set_permissions(&gh, fs::Permissions::from_mode(0o755)).unwrap();
    repo.create_file(".gitignore", "target/\n");
    repo.stage_all();
    repo.commit("ignore build output");
    let checkout = |branch| repo.create_named_worktree(branch).canonicalize().unwrap();
    let done = checkout("done");
    let dirty = checkout("dirty");
    let live = checkout("live");
    let active = checkout("active");
    for tree in [&done, &dirty, &live, &active] {
        let target = tree.join("target");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("cache"), "build").unwrap();
        for path in [target.join("cache"), target] {
            fs::File::open(path)
                .unwrap()
                .set_modified(SystemTime::now() - Duration::from_secs(172800))
                .unwrap();
        }
    }
    let _held = fs::File::open(live.join("target/cache")).unwrap();
    fs::write(dirty.join("edit"), "keep").unwrap();
    let registered = register_task_without_pr(home, &done, "done", "HEAD");
    for (id, branch, path) in [
        ("INF-124", "dirty", &dirty),
        ("INF-125", "live", &live),
        ("INF-126", "review", &open),
        ("INF-127", "offline", &unknown),
    ] {
        register_sibling_task(&registered, id, branch, path);
    }
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute("UPDATE tasks SET planning_state='completed'", [])
        .unwrap();
    register_sibling_task(&registered, "INF-128", "active", &active);
    drop(registered);
    loopflow_storage::history::fixture_writer(&db).execute_batch(
        "INSERT INTO session_history(session_id,receipt_key,observed_at,payload) VALUES ('old','old',unixepoch()-100*86400,'{}')"
    ).unwrap();
    let path = format!("{}:{}", home.display(), std::env::var("PATH").unwrap());
    let _server = MachineServer::start_with_path(env!("CARGO_BIN_EXE_lf"), home, &path);
    let deadline = Instant::now() + Duration::from_secs(60);
    while dirty.join("target").exists() {
        assert!(
            Instant::now() < deadline,
            "startup cleanup did not remove idle build output, done exists = {}",
            done.exists()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!done.exists());
    assert!(git_stdout(repo.path(), &["branch", "--list", "done"])
        .unwrap()
        .is_empty());
    assert!(conn
        .query_row(
            "SELECT ended_at IS NOT NULL FROM workspaces WHERE path=?1",
            [done.to_str().unwrap()],
            |row| row.get::<_, bool>(0)
        )
        .unwrap());
    assert_eq!(fs::read_to_string(dirty.join("edit")).unwrap(), "keep");
    for tree in [&live, &active] {
        assert!(tree.join("target/cache").exists());
    }
    for tree in [&live, &active, &dirty, &open, &unknown] {
        assert!(tree.is_dir());
        assert!(!git_stdout(tree, &["branch", "--show-current"])
            .unwrap()
            .is_empty());
    }
    assert!(home.join("offline-called").exists() && home.join("review-called").exists());
    let history = rusqlite::Connection::open(home.join("history.db")).unwrap();
    assert_eq!(
        history
            .query_row("SELECT count(*) FROM session_history", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
}
