use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use tempfile::TempDir;

/// Fixtures may nest on one thread, but process environment changes must stay
/// exclusive until the last guard drops.
#[derive(Debug)]
pub struct EnvLock(parking_lot::ReentrantMutex<()>);

pub type EnvLockGuard = parking_lot::ReentrantMutexGuard<'static, ()>;

static ENV_LOCK: EnvLock = EnvLock(parking_lot::const_reentrant_mutex(()));

pub fn env_lock() -> &'static EnvLock {
    &ENV_LOCK
}

impl EnvLock {
    // Preserve the Mutex API for existing fixtures. ReentrantMutex never poisons.
    pub fn lock(&'static self) -> std::sync::LockResult<EnvLockGuard> {
        Ok(self.0.lock())
    }
}

#[test]
fn env_lock_excludes_other_threads_until_the_last_guard_drops() {
    let outer = env_lock().lock().unwrap();
    let inner = env_lock().lock().unwrap();
    drop(outer);
    let available = || {
        std::thread::spawn(|| env_lock().0.try_lock().is_some())
            .join()
            .unwrap()
    };
    assert!(!available());
    drop(inner);
    assert!(available());
}

/// `path` without the harnesses installed on this Machine, so a stand-in is the
/// one `lf` finds. Stand-ins live under the temporary directory.
pub fn path_without_installed_harnesses(path: &str) -> String {
    let stand_ins = std::env::temp_dir();
    let stand_ins = stand_ins.canonicalize().unwrap_or(stand_ins);
    std::env::split_paths(path)
        .filter(|entry| {
            entry
                .canonicalize()
                .is_ok_and(|entry| entry.starts_with(&stand_ins))
                || !["claude", "codex", "opencode", "pi", "agy"]
                    .iter()
                    .any(|harness| entry.join(harness).exists())
        })
        .map(|entry| entry.display().to_string())
        .collect::<Vec<_>>()
        .join(":")
}

/// An unfinished `lf` Process row. A running parent keeps its finished
/// children, so a child command's row stays readable after it exits.
#[derive(Debug)]
pub struct RunningParent {
    pub id: String,
    pub trace: String,
}

impl RunningParent {
    pub fn insert(database: &Path) -> Self {
        let parent = Self {
            id: uuid::Uuid::new_v4().to_string(),
            trace: uuid::Uuid::new_v4().to_string(),
        };
        rusqlite::Connection::open(database)
            .unwrap()
            .execute(
                "INSERT INTO processes(id,trace_id,command,started_at) VALUES(?1,?2,'caller',1)",
                [&parent.id, &parent.trace],
            )
            .unwrap();
        parent
    }

    /// Run `command` as this Process's child.
    pub fn adopt<'a>(&self, command: &'a mut Command) -> &'a mut Command {
        command
            .env("LF_PROCESS_ID", &self.id)
            .env("LF_TRACE_ID", &self.trace)
    }
}

/// Owner rows keep a pid only while their process runs.
const RUNNING_OWNERS: &str = "SELECT pid,1 FROM (
    SELECT agent_pid pid FROM agent_sessions UNION SELECT attached_pid FROM agent_sessions
    UNION SELECT pid FROM run_attempts UNION SELECT pid FROM run_steps
    UNION SELECT repair_pid FROM ci_incidents
) WHERE pid IS NOT NULL";
/// Rows a released lf or a fixture wrote, finished ones included.
const PROCESS_ROWS: &str = "SELECT pid,completed_at IS NULL FROM processes WHERE pid IS NOT NULL";

/// End running fixture processes their records name, and wait for completed
/// ones to finish exiting. A completion receipt can precede the owner's final
/// screen write. Detached owners leave the test's process group and must
/// settle before removing `home`.
#[cfg(unix)]
pub fn end_recorded_processes(home: &Path, lf: &Path) {
    let Ok(sql) = rusqlite::Connection::open_with_flags(
        home.join("loopflow.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    ) else {
        return;
    };
    let mut pids: Vec<(libc::pid_t, bool)> = Vec::new();
    for query in [RUNNING_OWNERS, PROCESS_ROWS] {
        if let Ok(mut rows) = sql.prepare(query) {
            pids.extend(
                rows.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                    .map(|rows| rows.flatten().collect::<Vec<_>>())
                    .unwrap_or_default(),
            );
        }
    }
    let home = home.to_string_lossy().into_owned();
    let lf = lf.to_string_lossy().into_owned();
    let ours = |pid: libc::pid_t| {
        Command::new("ps")
            .args(["-o", "command=", "-p", &pid.to_string()])
            .output()
            .map(|out| {
                let command = String::from_utf8_lossy(&out.stdout);
                command.contains(&home) || command.starts_with(&lf)
            })
            .unwrap_or(false)
    };
    let mut running: Vec<_> = pids.into_iter().filter(|(pid, _)| ours(*pid)).collect();
    for signals in [&[libc::SIGCONT, libc::SIGTERM][..], &[libc::SIGKILL][..]] {
        for &(pid, unfinished) in &running {
            // Completed records need only a wait; do not signal historical PIDs.
            if unfinished {
                for &signal in signals {
                    // SAFETY: a live PID this fixture recorded, checked above.
                    unsafe { libc::kill(pid, signal) };
                }
            }
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while !running.is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
            running.retain(|(pid, _)| ours(*pid));
        }
    }
}

#[cfg(all(test, unix))]
mod cleanup_tests {
    use std::path::Path;
    use std::process::Command;

    #[test]
    fn completed_process_finishes_writing_before_fixture_cleanup_returns() {
        let home = tempfile::tempdir().unwrap();
        let screen = home.path().join("screen");
        let mut child = Command::new("/bin/sh")
            .args(["-c", "sleep 0.2; printf finished > \"$1\"", "fixture"])
            .arg(&screen)
            .spawn()
            .unwrap();
        let sql = rusqlite::Connection::open(home.path().join("loopflow.db")).unwrap();
        sql.execute_batch("CREATE TABLE processes(pid INTEGER,completed_at INTEGER)")
            .unwrap();
        sql.execute("INSERT INTO processes VALUES(?1,1)", [child.id()])
            .unwrap();
        super::end_recorded_processes(home.path(), Path::new("/unused/lf"));
        let written = std::fs::read_to_string(screen);
        assert!(child.wait().unwrap().success());
        assert_eq!(written.unwrap(), "finished");
    }
}

/// Use the runner's prepared CLI, or build it with Cargo's target-directory selection.
pub fn lf_binary() -> &'static str {
    static BINARY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    BINARY.get_or_init(|| {
        if let Ok(binary) = std::env::var("LOOPFLOW_TEST_LF") {
            return binary;
        }
        let mut command = Command::new(env!("CARGO"));
        command
            .args([
                "build",
                "--offline",
                "-p",
                "loopflow",
                "--bin",
                "lf",
                "--message-format=json",
            ])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .stdin(std::process::Stdio::null());
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("LF_") {
                command.env_remove(name);
            }
        }
        let output = command.output().expect("build fixture CLI");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout)
            .expect("Cargo JSON output")
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .find_map(|entry| {
                (entry["target"]["name"] == "lf")
                    .then(|| entry["executable"].as_str().map(str::to_owned))
                    .flatten()
            })
            .expect("Cargo reports the CLI artifact")
    })
}

/// The Machine server under a fixture home, stopped when dropped. Task and
/// Wave launches start their agent only once it answers; a fixture without one
/// would have `lf` ask the OS supervisor for a server under the temporary home.
#[derive(Debug)]
pub struct MachineServer(std::process::Child);

impl MachineServer {
    /// Run `lf server run` for `home` and wait until it is ready.
    pub fn start(lf: &str, home: &Path) -> Self {
        Self::start_with_path(lf, home, "/usr/bin:/bin")
    }

    /// [`MachineServer::start`] with the `PATH` the server, and every
    /// conversation it starts, finds providers on.
    pub fn start_with_path(lf: &str, home: &Path, path: &str) -> Self {
        Self::start_with_env(lf, home, path, &[])
    }

    /// Supply explicit exports to the fixture server without inheriting the test runner's environment.
    pub fn start_with_env(
        lf: &str,
        home: &Path,
        path: &str,
        exports: &[(&str, &std::ffi::OsStr)],
    ) -> Self {
        std::fs::create_dir_all(home).expect("create the fixture's Machine home");
        let command = |args: &[&str]| {
            let mut command = Command::new(lf);
            command
                .env_clear()
                .env("HOME", home)
                .env("LF_HOME", home)
                .env("LF_BIN", lf)
                .env("PATH", path)
                .env("HTTPS_PROXY", "http://127.0.0.1:1")
                .env("HTTP_PROXY", "http://127.0.0.1:1")
                .envs(exports.iter().copied())
                .args(args)
                .stdin(std::process::Stdio::null());
            command
        };
        let server = Self(
            command(&["server", "run"])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("start the fixture's Machine server"),
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        loop {
            let status = command(&["server", "status"])
                .output()
                .expect("read the fixture's Machine server status");
            let status: serde_json::Value =
                serde_json::from_slice(&status.stdout).unwrap_or_default();
            if status["ready"] == true {
                return server;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "Machine server did not start: {status}"
            );
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    /// Stop automatic recovery while a test observes the state left by a crash.
    pub fn stop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Drop for MachineServer {
    fn drop(&mut self) {
        self.stop();
    }
}

#[derive(Debug)]
pub struct TestRepo {
    bare: TempDir,
    // Kept alive so the temp directory isn't deleted while TestRepo exists.
    #[allow(dead_code)]
    work: TempDir,
    repo: PathBuf,
}

impl Default for TestRepo {
    fn default() -> Self {
        Self::new()
    }
}

impl TestRepo {
    pub fn new() -> Self {
        Self::new_in(std::env::temp_dir())
    }

    pub fn new_in(parent: impl AsRef<Path>) -> Self {
        let work = TempDir::new_in(parent).expect("temp work dir");
        let bare = TempDir::new().expect("temp bare dir");

        init_repo(work.path());
        config_user(work.path());
        create_initial_commit(work.path());
        init_bare_remote(bare.path());
        add_remote(work.path(), bare.path());
        push_main(work.path());

        let repo = work.path().to_path_buf();
        Self { bare, work, repo }
    }

    pub fn path(&self) -> &Path {
        &self.repo
    }

    pub fn bare_path(&self) -> &Path {
        self.bare.path()
    }

    pub fn create_file(&self, name: &str, content: &str) {
        let path = self.repo.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent dirs");
        }
        std::fs::write(&path, content).expect("write file");
    }

    pub fn stage_all(&self) {
        run_git(self.repo.as_path(), &["add", "."]);
    }

    pub fn commit(&self, message: &str) {
        run_git(self.repo.as_path(), &["commit", "-m", message]);
    }

    pub fn create_branch(&self, name: &str) {
        run_git(self.repo.as_path(), &["checkout", "-b", name]);
    }

    pub fn checkout(&self, name: &str) {
        run_git(self.repo.as_path(), &["checkout", name]);
    }

    pub fn push(&self) {
        run_git(self.repo.as_path(), &["push"]);
    }

    pub fn push_new_branch(&self, branch: &str) {
        run_git(self.repo.as_path(), &["push", "-u", "origin", branch]);
    }

    pub fn create_named_worktree(&self, name: &str) -> PathBuf {
        let parent = self.repo.parent().expect("repo parent");
        let repo_name = self
            .repo
            .file_name()
            .and_then(|name| name.to_str())
            .expect("repo name utf8");
        let worktree = parent.join(format!("{repo_name}.{name}"));
        let worktree_str = worktree.to_str().expect("worktree path utf8");
        run_git(
            self.repo.as_path(),
            &["worktree", "add", "-b", name, worktree_str, "main"],
        );
        worktree
    }

    /// A persistent branch for delivery tests, independent of Session placement.
    pub fn create_persistent_worktree(&self, branch: &str) -> PathBuf {
        let path = self.create_named_worktree(branch);
        std::fs::create_dir_all(path.join(".lf/scratch")).expect("scratch dir");
        run_git(
            &path,
            &[
                "config",
                &format!("branch.{branch}.loopflow-persistent"),
                "true",
            ],
        );
        path
    }

    pub fn head_sha(&self) -> String {
        run_git_output(self.repo.as_path(), &["rev-parse", "HEAD"])
    }

    pub fn bare_head_sha(&self) -> String {
        run_git_output_bare(self.bare.path(), &["rev-parse", "HEAD"])
    }
}

fn init_repo(dir: &Path) {
    run_git(dir, &["init", "-b", "main"]);
}

fn config_user(dir: &Path) {
    run_git(dir, &["config", "user.email", "test@test.com"]);
    run_git(dir, &["config", "user.name", "Jack"]);
}

fn create_initial_commit(dir: &Path) {
    std::fs::write(dir.join("README.md"), "initial").expect("write readme");
    run_git(dir, &["add", "."]);
    run_git(dir, &["commit", "-m", "initial"]);
}

fn init_bare_remote(dir: &Path) {
    run_git(dir, &["init", "--bare", "-b", "main"]);
    // Detached receiver maintenance can retain a publisher's inherited lock
    // after push returns. Disposable fixture remotes need no housekeeping.
    run_git(dir, &["config", "receive.autogc", "false"]);
}

fn add_remote(work: &Path, bare: &Path) {
    let bare_str = bare.to_str().expect("bare path utf8");
    run_git(work, &["remote", "add", "origin", bare_str]);
}

fn push_main(work: &Path) {
    run_git(work, &["push", "-u", "origin", "main"]);
}

fn run_git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run git");
    if !output.status.success() {
        panic!(
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

fn run_git_output(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run git");
    if !output.status.success() {
        panic!(
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
    }
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn run_git_output_bare(dir: &Path, args: &[&str]) -> String {
    let dir_str = dir.to_str().expect("bare path utf8");
    let output = Command::new("git")
        .arg("--git-dir")
        .arg(dir_str)
        .args(args)
        .output()
        .expect("run git");
    if !output.status.success() {
        panic!(
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
    }
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// Every `.jsonl` journal file anywhere under `root`, sorted. The channels-as-
/// wires invariant is a statement about the whole filesystem — "one journal per
/// served mind, zero per channel" — so proving it means looking everywhere, not
/// at the paths we expect.
pub fn journal_files_under(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|ext| ext == "jsonl") {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

/// Read retained tracker input for replay and preservation assertions in fixtures.
/// This never resolves Work or makes a fetch or admission decision.
pub fn retained_task_input<T: serde::de::DeserializeOwned>(
    database: &Path,
    repo: &str,
    selector: &str,
) -> T {
    let conn = rusqlite::Connection::open(database).expect("fixture database");
    retained_task_input_in(&conn, repo, selector)
}

pub fn retained_task_input_in<T: serde::de::DeserializeOwned>(
    conn: &rusqlite::Connection,
    repo: &str,
    selector: &str,
) -> T {
    let (item, project, observed_at): (String, Option<String>, i64) = conn
        .query_row(
            "SELECT json_object('id',i.id,'identifier',i.identifier,'project_id',i.project_id,'revision',i.revision,'branch_name',i.branch_name,'url',i.url,'name',i.name,'description',i.description,'rank',i.rank,'completed',json(CASE i.completed WHEN 1 THEN 'true' ELSE 'false' END),'completed_at',i.completed_at,'due_date',i.due_date,'state',i.state,'team_id',i.team_id,'assignee',i.assignee,'parent_id',i.parent_id,'parent_observed',json(CASE i.parent_id_observed WHEN 1 THEN 'true' ELSE 'false' END)),CASE WHEN p.id IS NOT NULL THEN json_object('id',p.id,'revision',p.revision,'slug',p.slug,'name',p.name,'summary',p.summary,'status',p.status,'team_ids',json(p.team_ids)) END,i.observed_at FROM tracker_items i LEFT JOIN tracker_projects p
         ON p.repo=i.repo AND p.tracker=i.tracker AND p.id=i.project_id
         WHERE i.repo=?1 AND i.tracker='linear' AND (i.id=?2 OR i.identifier=?2)",
            rusqlite::params![repo, selector],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .expect("retained fixture input");
    let item: serde_json::Value = serde_json::from_str(&item).expect("issue input");
    let project: serde_json::Value = project
        .map(|body| serde_json::from_str(&body).expect("project input"))
        .unwrap_or(serde_json::Value::Null);
    serde_json::from_value(
        serde_json::json!({"item":item,"project":project,"observed_at":observed_at}),
    )
    .expect("typed fixture input")
}
