//! Explicit experiments preserve one Machine across real CLI processes.

#[allow(dead_code)] // Linked for its inherited provider-home scrub.
mod support;

use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::Path;
use std::process::{Command, Output};

use loopflow_test_support::TestRepo;
use rusqlite::Connection;

fn command(home: &Path, cwd: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_lf"));
    command
        .env_clear()
        .env("HOME", home)
        .env("LF_HOME", home)
        .env("LF_BIN", env!("CARGO_BIN_EXE_lf"))
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .current_dir(cwd)
        .args(args);
    command
}

fn success(output: Output) {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn private_install_promotes_only_the_cli_and_skips_global_commands() {
    let fixture = tempfile::tempdir().unwrap();
    let root = &fixture.path().canonicalize().unwrap();
    let alternate_home = root.join("home");
    let private_lf_home = root.join("machine");
    let account_home = loopflow_execution::installation::account_home().unwrap();
    let account_lf_home = account_home.join(".lf");
    let app = root.join("Loopflow.app");
    let app_lf = app.join("Contents/MacOS/lf");
    fs::create_dir_all(app_lf.parent().unwrap()).unwrap();
    fs::write(&app_lf, "old bundled CLI").unwrap();
    let staged_app = root.join("staged/Loopflow.app");
    let staged_lf = staged_app.join("Contents/MacOS/lf");
    fs::create_dir_all(staged_lf.parent().unwrap()).unwrap();
    fs::write(&staged_lf, "new bundled CLI").unwrap();
    let legacy = root.join("Concerto.app");
    fs::create_dir(&legacy).unwrap();

    for (index, (home, lf_home, selected)) in [
        (alternate_home.as_path(), None, alternate_home.join(".lf")),
        (
            alternate_home.as_path(),
            Some(account_lf_home.as_path()),
            alternate_home.join(".lf"),
        ),
        (
            account_home.as_path(),
            Some(private_lf_home.as_path()),
            private_lf_home.clone(),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let cli = root.join(format!("bin-{index}/lf"));
        fs::create_dir(cli.parent().unwrap()).unwrap();
        symlink(&app_lf, &cli).unwrap();
        let run = |args: &[&str]| {
            let mut cli = command(home, root, args);
            match lf_home {
                Some(path) => {
                    cli.env("LF_HOME", path);
                }
                None => {
                    cli.env_remove("LF_HOME");
                }
            }
            cli.env("LF_APPLICATIONS_DIR", root).output().unwrap()
        };
        let promote = [
            "install",
            "promote",
            "--cli-target",
            cli.to_str().unwrap(),
            "--app-source",
            staged_app.to_str().unwrap(),
            "--app-target",
            app.to_str().unwrap(),
            "--legacy-app-target",
            legacy.to_str().unwrap(),
            "--sync-skills",
        ];
        let mut preview = promote.to_vec();
        preview.push("--preview");
        success(run(&preview));
        assert_eq!(fs::read_link(&cli).unwrap(), app_lf);

        let output = run(&promote);
        assert!(String::from_utf8_lossy(&output.stdout)
            .contains(&format!("Run it with LF_HOME={}", selected.display())));
        success(output);
        success(run(&["install", "recover-switch", "--switch", "missing"]));
        success(run(&["install", "advance-switch", "--switch", "missing"]));
        success(run(&["schedule"]));

        assert!(fs::symlink_metadata(&cli).unwrap().is_file());
        success(
            Command::new("/usr/bin/cmp")
                .arg(&cli)
                .arg(env!("CARGO_BIN_EXE_lf"))
                .output()
                .unwrap(),
        );
        assert_eq!(
            fs::metadata(&cli).unwrap().permissions().mode() & 0o111,
            0o111
        );
        assert_eq!(fs::read_to_string(&app_lf).unwrap(), "old bundled CLI");
        assert_eq!(fs::read_to_string(&staged_lf).unwrap(), "new bundled CLI");
        assert!(legacy.is_dir());
        assert!(!selected.exists());
    }
}

#[test]
fn private_stream_install_copies_the_cli_and_records_only_a_successful_install() {
    let fixture = tempfile::tempdir().unwrap();
    let root = &fixture.path().canonicalize().unwrap();
    let home = root.join("home");
    let account_home = loopflow_execution::installation::account_home().unwrap();
    let stubs = root.join("stubs");
    fs::create_dir(&stubs).unwrap();
    let gh = stubs.join("gh");
    fs::write(
        &gh,
        r#"#!/bin/sh
case "$1 $2" in
  'run list') printf '%s\n' '[{"databaseId":1,"headSha":"abc"}]' ;;
  'run download')
    [ "$7" = "$TEST_ARTIFACT" ] || exit 2
    cp "$TEST_ARCHIVE" "$9/$TEST_ARTIFACT.tar.gz" ;;
  *) exit 2 ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&gh, fs::Permissions::from_mode(0o755)).unwrap();
    let candidate = "#!/bin/sh\ntouch \"$TEST_EXECUTED\"\nexit 91\n";
    fs::write(root.join("lf"), candidate).unwrap();
    fs::set_permissions(root.join("lf"), fs::Permissions::from_mode(0o755)).unwrap();
    let arch = std::env::consts::ARCH;
    let platform = if cfg!(target_os = "macos") {
        "apple-darwin"
    } else {
        "unknown-linux-gnu"
    };
    let archive = root.join("archive.tar.gz");
    let stream = home.join("config.yaml");
    let run = |args: &[&str]| {
        command(&account_home, root, args)
            .env("LF_HOME", &home)
            .env("PATH", format!("{}:/usr/bin:/bin", stubs.display()))
            .env("TEST_ARTIFACT", format!("lf-{arch}-{platform}"))
            .env("TEST_ARCHIVE", &archive)
            .env("TEST_EXECUTED", root.join("candidate-ran"))
            .output()
            .unwrap()
    };

    fs::create_dir(&home).unwrap();
    fs::write(&stream, "stream: stable\n").unwrap();
    assert!(!run(&["install", "--dev"]).status.success());
    assert_eq!(fs::read_to_string(&stream).unwrap(), "stream: stable\n");
    success(
        Command::new("/usr/bin/tar")
            .current_dir(root)
            .args(["-czf", "archive.tar.gz", "lf"])
            .output()
            .unwrap(),
    );
    success(run(&["install", "--dev"]));
    fs::remove_file(home.join("bin/lf")).unwrap();
    let output = run(&["install"]);
    assert!(!String::from_utf8_lossy(&output.stdout).contains("recorded in"));
    success(output);
    assert_eq!(fs::read_to_string(home.join("bin/lf")).unwrap(), candidate);
    assert_eq!(fs::read_to_string(&stream).unwrap(), "stream: dev\n");
    assert!(!root.join("candidate-ran").exists());
    assert!(!home.join("loopflow.db").exists());
}

#[test]
fn work_list_leaves_a_fresh_home_empty_and_storage_refuses_schema_repair() {
    let home = tempfile::tempdir().unwrap();
    let repo = TestRepo::new();
    success(
        command(home.path(), repo.path(), &["work", "list", "--json"])
            .output()
            .unwrap(),
    );
    success(
        command(home.path(), repo.path(), &["work", "list", "--json"])
            .output()
            .unwrap(),
    );
    let database = home.path().join("loopflow.db");
    assert!(!database.exists());
    assert!(!home.path().join("history.db").exists());
    support::seed_store(home.path());
    let connection = Connection::open(&database).unwrap();
    connection
        .execute_batch(
            "ALTER TABLE waves ADD COLUMN experiment TEXT; UPDATE waves SET experiment='retained';",
        )
        .unwrap();
    let before: String = connection
        .query_row(
            "SELECT group_concat(sql) FROM sqlite_master ORDER BY name",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let error = loopflow_execution::store::open_sqlite(&database)
        .unwrap_err()
        .to_string();
    assert!(error.contains("disposable"), "{error}");
    let after: String = connection
        .query_row(
            "SELECT group_concat(sql) FROM sqlite_master ORDER BY name",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(before, after);
    assert!(!home.path().join("backups").exists());
}

#[test]
fn graph_steps_keep_the_explicit_home() {
    let repo = TestRepo::new();
    let home = tempfile::tempdir().unwrap();
    repo.create_file(".lf/graphs/home-proof.yaml", "- cmd: sync --plan\n");
    let output = command(
        home.path(),
        repo.path(),
        &["flow", "run", "home-proof", "--batch"],
    )
    .output()
    .unwrap();
    success(output);
    let connection = Connection::open(home.path().join("loopflow.db")).unwrap();
    let child_commands: i64 = connection
        .query_row(
            "SELECT count(*) FROM run_steps WHERE exit_code=0",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(child_commands, 1);
}

#[test]
fn local_promotion_and_retained_home_commands_are_removed() {
    let home = tempfile::tempdir().unwrap();
    for args in [
        vec![
            "self",
            "install",
            "local-preflight",
            "--store",
            "/unused",
            "--json",
        ],
        vec![
            "self",
            "install",
            "promote",
            "--from-build",
            "/unused",
            "--cli-target",
            "/unused",
        ],
        vec![
            "self",
            "install",
            "promote",
            "--fresh",
            "--cli-target",
            "/unused",
        ],
        vec![
            "self",
            "install",
            "promote",
            "--reuse-home",
            "old",
            "--cli-target",
            "/unused",
        ],
    ] {
        let output = command(home.path(), home.path(), &args).output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{output:?}");
    }
    assert_eq!(fs::read_dir(home.path()).unwrap().count(), 0);
}
