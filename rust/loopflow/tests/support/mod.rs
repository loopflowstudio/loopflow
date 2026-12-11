#[allow(unused_imports)] // Each test binary uses a different subset of these fixtures.
pub use loopflow_execution::test_support::*;

#[ctor::ctor(unsafe)]
fn initialize_application_build() {
    loopflow_execution::test_support::isolate_from_the_developers_machine();
    loopflow::build_info::initialize();
    // An integration binary runs the `lf` Cargo built beside it. Building it
    // again from inside the test would link another feature set over that
    // path while this binary's Machine server still spawns from it.
    if let (Some(built), None) = (
        option_env!("CARGO_BIN_EXE_lf"),
        std::env::var_os("LOOPFLOW_TEST_LF"),
    ) {
        std::env::set_var("LOOPFLOW_TEST_LF", built);
    }
}

#[allow(dead_code)]
pub const CALLER: &str = "run_00000000000000000000000000000002";

/// Guard the committed configuration even when another config destination is edited.
#[allow(dead_code)] // Only the integration binary includes the config guards.
pub fn assert_git_config_unchanged<T>(repo: &std::path::Path, run: impl FnOnce() -> T) -> T {
    use std::fs::File;
    use std::io::Read;

    let path = repo.join(".lf/config.yaml");
    let read = |file: &mut File| {
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).unwrap();
        bytes
    };
    let mut original = File::open(&path).expect("fixture has .lf/config.yaml");
    let before = read(&mut original);
    let result = run();
    let mut current = File::open(&path).expect(".lf/config.yaml disappeared");
    let after = read(&mut current);
    if before != after {
        let offset = before
            .iter()
            .zip(&after)
            .position(|(old, new)| old != new)
            .unwrap_or(before.len().min(after.len()));
        panic!(
            ".lf/config.yaml changed at byte {offset}: {:02x?} -> {:02x?} ({} -> {} bytes)",
            before.get(offset),
            after.get(offset),
            before.len(),
            after.len()
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let old = original.metadata().unwrap();
        let new = current.metadata().unwrap();
        assert_eq!(
            (old.dev(), old.ino()),
            (new.dev(), new.ino()),
            ".lf/config.yaml was replaced"
        );
    }
    result
}

#[allow(dead_code)] // Used by Task completion fixtures.
pub const OPEN_GITHUB_PRS: &str = r#"#!/bin/sh
case "$1" in
    --version) echo 'gh fixture' ;;
    api)
        for endpoint do :; done
        case "$endpoint" in
            repos/fixture/repo/pulls/[0-9]*) number=${endpoint##*/} ;;
            *) exit 1 ;;
        esac
        printf '{"number":%s,"html_url":"https://github.com/fixture/repo/pull/%s","state":"open","head":{"sha":"%s"}}\n' "$number" "$number" "$(git rev-parse HEAD)"
        ;;
    *) exit 1 ;;
esac
"#;

/// Give the PR reader a GitHub origin while Git fetches from the local fixture.
#[allow(dead_code)] // Used by Task completion fixtures.
pub fn set_fixture_github_origin(repo: &loopflow_test_support::TestRepo) {
    let origin = "https://github.com/fixture/repo.git";
    let rewrite = format!("url.{}.insteadOf", repo.bare_path().display());
    for key in [rewrite.as_str(), "remote.origin.url"] {
        let output = std::process::Command::new("git")
            .current_dir(repo.path())
            .args(["config", key, origin])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git config {key}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

/// Start a command as the foreground job in a private controlling terminal.
#[cfg(unix)]
#[allow(dead_code)]
pub fn spawn_in_terminal(
    launch: &mut std::process::Command,
) -> (std::fs::File, std::process::Child) {
    use std::fs::File;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;

    let mut master = -1;
    let mut slave = -1;
    // SAFETY: valid output pointers; null selects default PTY settings.
    let rc = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    assert_eq!(rc, 0);
    // SAFETY: openpty returned two independently owned descriptors.
    let master = unsafe { File::from_raw_fd(master) };
    // SAFETY: the fresh slave descriptor is owned only by this File.
    let slave = unsafe { File::from_raw_fd(slave) };
    // SAFETY: fcntl only changes this fixture's own descriptor. Only the
    // fixture holds the master so dropping it hangs up the terminal.
    unsafe { libc::fcntl(master.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) };
    launch
        .env("TERM", "xterm-256color")
        .stdin(Stdio::from(slave.try_clone().unwrap()))
        .stdout(Stdio::from(slave.try_clone().unwrap()))
        .stderr(Stdio::from(slave));
    // SAFETY: setsid and TIOCSCTTY are async-signal-safe.
    unsafe {
        launch.pre_exec(|| {
            if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    (master, launch.spawn().unwrap())
}

/// A prepared conversation, before a provider has started.
#[allow(dead_code)]
pub fn prepare_conversation(
    home: &std::path::Path,
    cwd: &std::path::Path,
    harness: &str,
    title: &str,
) -> (String, String, std::path::PathBuf) {
    let store = loopflow_execution::store::open_sqlite(&home.join("loopflow.db")).unwrap();
    let input = format!("run_{}", uuid::Uuid::new_v4().simple());
    let session = loopflow_execution::store::sessions::create_session(
        &store,
        loopflow_execution::session::LfSession {
            captured: None,
            id: format!("session_{input}").into(),
            artifact_key: Some(input.clone()),
            caller_artifact_key: Some(CALLER.into()),
            input_published: false,
            cwd: cwd.into(),
            skill: None,
            provider: Some(harness.into()),
            model: None,
            node: None,
            iterations: None,
            task_id: None,
            wave_id: None,
            graph_lf_process_id: None,
            work_source: None,
            bound_at: None,
            interactive: true,
            repo: None,
            title: title.into(),
            title_source: loopflow_execution::session::TitleSource::Generated,
            request: Some(title.into()),
            completed_at: None,
            created_at: 1,
        },
        None,
    )
    .unwrap();
    let dir = home.join("runs").join(&input[4..6]).join(&input);
    std::fs::create_dir_all(&dir).unwrap();
    let manifest = serde_json::json!({
        "schema_version": 1, "artifact_key": input, "caller_artifact_key": CALLER,
        "created_at": "2026-01-01T00:00:00Z", "harness": harness, "model": null,
        "surface": "tui", "cwd": cwd, "repo": null, "worktree": null,
        "skill": null, "subjects": [], "flow": {"kind":"independent"}, "exec": null, "context": null,
        "runtime_path": null, "runtime_digest": null, "host": "test", "boot_id": null
    });
    std::fs::write(dir.join("manifest.json"), manifest.to_string()).unwrap();
    std::fs::write(dir.join("prepared"), "").unwrap();
    rusqlite::Connection::open(home.join("loopflow.db"))
        .unwrap()
        .execute(
            "UPDATE agent_sessions SET input_published=1 WHERE id=?1",
            [&session.id],
        )
        .unwrap();
    (session.id.to_string(), input, dir)
}

#[allow(dead_code)]
pub fn record_native(home: &std::path::Path, id: &str, input: &str, native: &str) {
    let db = rusqlite::Connection::open(home.join("loopflow.db")).unwrap();
    db.execute(
        "UPDATE agent_sessions SET provider_thread=?2 WHERE id=?1",
        [id, native],
    )
    .unwrap();
    // The input resumes the native conversation its captured row names.
    db.execute(
        "UPDATE session_inputs SET provider_thread=?3,provider_account=NULL
         WHERE session_id=?1 AND receipt_key=?2",
        [id, input, native],
    )
    .unwrap();
}

/// A stopped Claude conversation with a saved thread, and a stand-in Claude
/// on `bin` that appends each launch's first input to `first-input`.
#[allow(dead_code)]
pub fn stopped_claude_conversation(
    home: &std::path::Path,
    cwd: &std::path::Path,
) -> (String, String) {
    use std::{fs, os::unix::fs::PermissionsExt};
    let (id, input, _) = prepare_conversation(home, cwd, "claude", "Remember the word mango");
    let native = uuid::Uuid::new_v4().to_string();
    record_native(home, &id, &input, &native);
    let transcripts = home.join(".claude/projects/fixture");
    fs::create_dir_all(&transcripts).unwrap();
    fs::write(
        transcripts.join(format!("{native}.jsonl")),
        r#"{"type":"user","userType":"external","message":{"content":"remember the word mango"}}"#,
    )
    .unwrap();
    fs::write(
        home.join(".claude.json"),
        serde_json::json!({"projects": {"/": {"hasTrustDialogAccepted": true}}}).to_string(),
    )
    .unwrap();
    let bin = home.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let provider = bin.join("claude");
    fs::write(
        &provider,
        r#"#!/bin/sh
if [ "$1" = --version ]; then echo '2.1.302'; exit; fi
if [ "$1 $2" = "auth status" ]; then echo '{"loggedIn":true}'; exit 0; fi
previous=
for arg in "$@"; do
    if [ "$previous" = --resume ]; then echo "$arg" > "$LF_HOME/resumed-thread"; fi
    previous="$arg"
done
{ cat; printf '\n--launch--\n'; } >> "$LF_HOME/first-input"
"#,
    )
    .unwrap();
    fs::set_permissions(provider, fs::Permissions::from_mode(0o755)).unwrap();
    (id, native)
}

/// What the stand-in has been given once it has launched `launches` times.
#[allow(dead_code)]
pub fn first_inputs(home: &std::path::Path, launches: usize) -> String {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        let text = std::fs::read_to_string(home.join("first-input")).unwrap_or_default();
        if text.matches("--launch--").count() >= launches {
            return text;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{launches} launches; saw {text:?}\n{}",
            std::fs::read_to_string(home.join("logs/lf.log")).unwrap_or_default()
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// Send a typed request to a running fixture server without changing the process environment.
#[allow(dead_code)]
pub fn request_on_machine(
    home: &std::path::Path,
    operation: loopflow::server::wire::Operation,
) -> anyhow::Result<serde_json::Value> {
    let endpoint = loopflow_execution::transport::directory(home)?.join("machine.sock");
    Ok(
        loopflow_execution::machine::client::Connection::open_at(&endpoint)?
            .request(operation)?
            .result,
    )
}

/// What the server's `plan.list` reads from `directory` for the Machine at `home`.
///
/// Takes the environment lock: a test already holding an [`EnvGuard`] reads
/// [`loopflow::lf::commands::read::Read::PlanList`] itself.
#[allow(dead_code)] // Only some test binaries read the planning snapshot.
pub fn plan_list(
    home: &std::path::Path,
    directory: &std::path::Path,
    wave: Option<&str>,
    task: Option<&str>,
    all: bool,
) -> serde_json::Value {
    let _env = EnvGuard::with_lf_home(&[], home);
    loopflow::lf::commands::read::Read::PlanList {
        directory: directory.to_path_buf(),
        wave: wave.map(str::to_owned),
        task: task.map(str::to_owned),
        all,
    }
    .read()
    .expect("read the planning snapshot")
}

/// One page of the Graphs that ran in the store under `home`, as Desktop's
/// inventory reads it. Reads the store by path, so a caller holding an
/// [`EnvGuard`] can use it.
#[allow(dead_code)] // Only some test binaries inspect past Graphs.
pub fn graph_runs(
    home: &std::path::Path,
    for_task: Option<&str>,
    state: Option<loopflow_execution::session::GraphProcessSummaryState>,
) -> serde_json::Value {
    loopflow_execution::runtime::block_on(async {
        let store = open_home(home).await;
        let filter = loopflow_execution::durable::GraphProcessFilter {
            task_id: for_task.map(|task| {
                loopflow_execution::store::children::resolve_task_id(&store.sqlite, task, None)
                    .expect("resolve the Task")
                    .expect("Task was not found")
            }),
            wave_id: None,
            state,
            repo: None,
            taskless: false,
            search: None,
        };
        let page = store
            .graph_inventory(&filter, None, std::num::NonZeroU32::new(100).unwrap())
            .await
            .expect("list Graphs");
        serde_json::to_value(page).unwrap()
    })
}

/// One Graph that ran, with its steps.
#[allow(dead_code)] // Only some test binaries inspect past Graphs.
pub fn graph_run(home: &std::path::Path, id: &str) -> serde_json::Value {
    loopflow_execution::runtime::block_on(async {
        let detail = open_home(home)
            .await
            .graph_detail(id)
            .await
            .expect("read the Graph")
            .expect("no Graph with that id");
        serde_json::to_value(detail).unwrap()
    })
}

async fn open_home(home: &std::path::Path) -> loopflow_execution::store::Store {
    loopflow_execution::store::open_store(&loopflow_execution::store::StorageConfig::Sqlite {
        path: home.join("loopflow.db"),
    })
    .await
    .expect("open the store")
}
