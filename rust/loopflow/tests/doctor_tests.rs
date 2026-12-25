use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use loopflow_test_support::TestRepo;

fn run_lf(home: &Path, args: &[&str]) -> Output {
    let binary_dir = Path::new(env!("CARGO_BIN_EXE_lf")).parent().unwrap();
    Command::new(env!("CARGO_BIN_EXE_lf"))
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
        .env_remove("LF_CAPTURE_KEY")
        .output()
        .unwrap()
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
fn assert_unanswered(home: &Path, cause: &str) {
    let report = doctor_report(home);
    assert_eq!(report["file_access"]["subject"]["kind"], "unknown");
    assert_eq!(report["file_access"]["full_disk"], "unknown");
    let check = report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["name"] == "file-access")
        .unwrap();
    assert_eq!(check["status"], "warn");
    assert!(check["detail"].as_str().unwrap().contains(cause), "{check}");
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
            message: "unsupported operation".into(),
            data: None,
            revisions: None,
        };
        writeln!(stream, "{}", serde_json::to_string(&error).unwrap()).unwrap();
    });
    assert_unanswered(home.path(), "unsupported operation");
    refusal.join().unwrap();
}

#[cfg(target_os = "macos")]
#[test]
fn doctor_warns_when_the_server_is_silent() {
    use loopflow_execution::machine::socket_path_at;
    use std::os::unix::net::UnixListener;

    let home = TestRepo::new();
    let _listener = UnixListener::bind(socket_path_at(home.path()).unwrap()).unwrap();
    assert_unanswered(home.path(), "within 5s");
}
