use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use loopflow_test_support::TestRepo;
use rusqlite::params;

use super::{advance, now, sweep, NullProgress, SqliteStore};
use crate::store::{SharedStore, StorageConfig};

use loopflow_model::contract::{RetirementCause, WorkspaceRetirement};
use loopflow_model::id::{LfProcessId, TerminalId, WorkId};
use loopflow_storage::sqlite::{machine_state::RetirementFacts, ViewerHold};
use loopflow_storage::work::task::Task;

struct Workspace {
    repo: TestRepo,
    _directory: tempfile::TempDir,
    checkout: PathBuf,
    remote: PathBuf,
    branch: String,
    store: SharedStore,
    task: Task,
}

struct Child(std::process::Child);

impl Drop for Child {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn visiting_session(checkout: &Path) -> (SqliteStore, TerminalId) {
    let store = crate::store::opening::open_ephemeral(&crate::store::default_db_path()).unwrap();
    store.test_session("visitor", &crate::session_record::new_artifact_key());
    let terminal = held_terminal(&store.conn.lock().unwrap());
    store
        .conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE agent_sessions SET cwd=?1,held_terminal_id=?2 WHERE id='visitor'",
            params![checkout.to_str().unwrap(), terminal],
        )
        .unwrap();
    (store, terminal)
}

#[test]
fn live_checkout_defers_retirement_for_an_unrelated_terminal() {
    let _ledger = crate::journal::TestLedgerGuard::new();
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let fixture = Workspace::new().await;
        let (store, terminal) = visiting_session(&fixture.checkout);
        let error = crate::ops::wt::delete_worktree(
            fixture.repo.path(),
            &fixture.branch,
            true,
            &NullProgress,
        )
        .unwrap_err();
        assert!(error.to_string().contains("Session visitor"), "{error}");
        fixture.due();
        advance(&fixture.store, &fixture.task).await.unwrap();
        fixture.assert_retained();
        let running = fixture.projected_retirement();
        assert_eq!(running.cause, Some(RetirementCause::Running));
        assert!(!running.needs_person);
        assert!(running.sentence.contains("Session visitor"));
        store.end_terminal(&terminal, Some(0)).unwrap();
        advance(&fixture.store, &fixture.task).await.unwrap();
        assert!(!fixture.checkout.exists());
    });
}

#[test]
fn retirement_open_viewers_hold_completed_checkout_and_an_ordinary_shell_does_not() {
    let _ledger = crate::journal::TestLedgerGuard::new();
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let fixture = Workspace::new().await;
        // An ordinary shell with cwd in the checkout is neither a hold nor ours to close.
        let mut shell = Child(
            Command::new("/bin/sleep")
                .arg("60")
                .current_dir(&fixture.checkout)
                .spawn()
                .unwrap(),
        );
        let first = fixture.session_terminal("first", Some(ViewerHold::Viewed(now())));
        let second = fixture.session_terminal("second", Some(ViewerHold::Viewed(now())));
        advance(&fixture.store, &fixture.task).await.unwrap();
        let intent = fixture.intent();
        let viewed = fixture.projected_retirement();
        assert_eq!(
            (intent.due_at, viewed.cause),
            (None, Some(RetirementCause::Viewed))
        );
        assert!(!viewed.needs_person);
        assert_eq!(
            viewed.sentence,
            "Checkout stays while a terminal for this Work is open."
        );
        // A passive or hidden viewer is still an attached viewer: its exit alone releases.
        fixture
            .store
            .sqlite
            .record_viewer_hold(&first, None)
            .unwrap();
        advance(&fixture.store, &fixture.task).await.unwrap();
        assert_eq!(fixture.intent().due_at, None);
        fixture.assert_retained();
        fixture
            .store
            .sqlite
            .record_viewer_hold(&second, None)
            .unwrap();
        advance(&fixture.store, &fixture.task).await.unwrap();
        let released = fixture.intent();
        assert!(released.due_at.unwrap() >= now() + 899);
        fixture.assert_retained();
        // A renewed viewer cancels the queued deadline; leaving starts a fresh one.
        fixture
            .store
            .sqlite
            .record_viewer_hold(&first, Some(ViewerHold::Viewed(now())))
            .unwrap();
        advance(&fixture.store, &fixture.task).await.unwrap();
        assert_eq!(fixture.intent().due_at, None);
        fixture
            .store
            .sqlite
            .record_viewer_hold(&first, None)
            .unwrap();
        fixture
            .sql()
            .execute("UPDATE task_retirements SET due_at=NULL", [])
            .unwrap();
        fixture.due();
        advance(&fixture.store, &fixture.task).await.unwrap();
        assert!(!fixture.checkout.exists());
        assert!(
            shell.0.try_wait().unwrap().is_none(),
            "LF closed an ordinary shell"
        );
        assert!(fixture
            .store
            .get_task(&fixture.task.id)
            .await
            .unwrap()
            .is_some());
    });
}

#[test]
fn stale_viewing_after_sleep_asks_the_host_only_for_a_running_terminal() {
    use super::{terminal_hold, TerminalHold};
    let mut terminal = TerminalHold {
        terminal: TerminalId::new(),
        hold: ViewerHold::Viewed(100),
        ended: false,
    };
    assert_eq!(
        terminal_hold(&terminal, 129, |_| panic!("fresh")),
        terminal.hold
    );
    assert_eq!(
        terminal_hold(&terminal, 130, |_| Ok(true)),
        ViewerHold::Viewed(130)
    );
    assert_eq!(
        terminal_hold(&terminal, 1200, |_| Ok(false)),
        ViewerHold::Absent(130)
    );
    assert_eq!(
        terminal_hold(&terminal, 1200, |_| anyhow::bail!("offline")),
        ViewerHold::Absent(130)
    );
    terminal.ended = true;
    assert_eq!(
        terminal_hold(&terminal, 1200, |_| panic!("ended")),
        ViewerHold::Absent(130)
    );
}

#[test]
fn retirement_lost_viewers_and_ended_terminals_expire_without_reopening() {
    let _ledger = crate::journal::TestLedgerGuard::new();
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        for hold in [
            ViewerHold::Absent(now() - 901),
            ViewerHold::Viewed(now() - 931),
        ] {
            let fixture = Workspace::new().await;
            // Completion initially observed the viewer, then the terminal ended.
            fixture
                .store
                .sqlite
                .reconcile_task_retirement(
                    &fixture.task.id,
                    now() - 1000,
                    Some(ViewerHold::Viewed(now() - 1000)),
                )
                .unwrap();
            let terminal = fixture.session_terminal("lost", Some(hold));
            fixture.store.sqlite.end_terminal(&terminal, None).unwrap();
            advance(&fixture.store, &fixture.task).await.unwrap();
            assert!(!fixture.checkout.exists());
        }
    });
}

#[test]
fn retirement_waits_for_final_work_and_shell_job_settlement() {
    let _ledger = crate::journal::TestLedgerGuard::new();
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let fixture = Workspace::new().await;
        let shell = loopflow_model::id::TerminalId::new();
        fixture.store.sqlite.create_terminal(&shell, "build").unwrap();
        fixture
            .store
            .sqlite
            .create_desktop_shell(
                "shell",
                Some(&fixture.task.id),
                fixture.checkout.to_str().unwrap(),
                None,
            )
            .unwrap();
        fixture
            .store
            .sqlite
            .bind_desktop_shell("shell", &shell)
            .unwrap();
        // The shell's terminal ended; its jobs are not yet confirmed gone.
        fixture.store.sqlite.end_terminal(&shell, Some(0)).unwrap();
        fixture.due();
        // The agent's own exit says nothing about viewers: it simply holds no viewer.
        let terminal = fixture.session_terminal("final-turn", None);
        let agent = fixture.store.sqlite.test_lf_process();
        let mut worker = Child(Command::new("/bin/sleep").arg("60").spawn().unwrap());
        let process = crate::process::OsProcess::read(worker.0.id()).unwrap().unwrap();
        fixture.sql().execute("UPDATE processes SET started_at=?2,pid=?3,os_started_at=?2,held_terminal_id=?4 WHERE id=?1",
            params![agent,process.started_at,process.pid,terminal]).unwrap();
        fixture.sql().execute("UPDATE agent_sessions SET agent_process_id=?1 WHERE id='final-turn'", [&agent]).unwrap();
        fixture.sql().execute("INSERT INTO session_activity(session_id,agent_process_id,observed_at,open_tools,pending_input,yielded) VALUES('final-turn',?1,1,1,0,0)", [&agent]).unwrap();
        for (tools, pending, yielded) in [(1, 0, 0), (0, 1, 1), (0, 0, 0)] {
            fixture.sql().execute("UPDATE session_activity SET open_tools=?1,pending_input=?2,yielded=?3", params![tools,pending,yielded]).unwrap();
            advance(&fixture.store, &fixture.task).await.unwrap();
            fixture.assert_retained();
        }
        fixture.sql().execute("UPDATE session_activity SET open_tools=0,pending_input=0,yielded=1", []).unwrap();
        // Closing waits for the conversation's agent to exit.
        advance(&fixture.store, &fixture.task).await.unwrap();
        assert_eq!(fixture.intent().phase, "closing");
        let reason = fixture.retirement().detail.unwrap_or_default();
        assert!(reason.contains("Session final-turn"), "{reason}");
        let _ = worker.0.kill();
        worker.0.wait().unwrap();
        let error = advance(&fixture.store, &fixture.task).await.unwrap_err();
        assert!(error.to_string().contains("without confirmed job cleanup"));
        assert_eq!(fixture.intent().phase, "closing");
        fixture.sql().execute("UPDATE agent_sessions SET completed_at=1 WHERE id='final-turn'", []).unwrap();
        fixture.sql().execute("UPDATE processes SET completed_at=1 WHERE id=?1", [&agent]).unwrap();
        let error = advance(&fixture.store, &fixture.task).await.unwrap_err();
        assert!(error.to_string().contains("without confirmed job cleanup"));
        fixture.assert_retained();
        fixture.store.sqlite.settle_shell_jobs(&shell).unwrap();
        advance(&fixture.store, &fixture.task).await.unwrap();
        assert!(!fixture.checkout.exists());
        assert_eq!(fixture.intent().phase, "retired");
        advance(&fixture.store, &fixture.task).await.unwrap();
    });
}

/// A held terminal is no process. The conversation's lf process names it, so
/// its work is excused, and cleanup names the terminal for the server to end.
#[test]
fn cleanup_ends_a_done_tasks_held_conversation() {
    let _ledger = crate::journal::TestLedgerGuard::new();
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let fixture = Workspace::new().await;
        fixture.due();
        let terminal = loopflow_model::id::TerminalId::new();
        fixture
            .sql()
            .execute(
                "INSERT INTO held_terminals(id,holder_build,created_at) VALUES(?1,'fixture',1)",
                [&terminal],
            )
            .unwrap();
        fixture
            .store
            .sqlite
            .test_session("held", &crate::session_record::new_artifact_key());
        fixture
            .sql()
            .execute(
                "UPDATE agent_sessions SET task_id=?1,interactive=1,held_terminal_id=?2 WHERE id='held'",
                params![fixture.task.id.as_str(), terminal],
            )
            .unwrap();
        // The conversation's lf process, a child of the holder.
        let live = crate::process::OsProcess::read(std::process::id())
            .unwrap()
            .unwrap();
        let conversation = crate::process::LfProcess {
            id: LfProcessId::new(),
            pid: Some(live.pid),
            os_started_at: Some(live.started_at),
            trace_id: loopflow_model::id::TraceId::new(),
            parent_lf_process_id: None,
            via_agent: Some(false),
            caller_session_id: None,
            caller_agent_process_id: None,
            command: None,
            repo: None,
            cwd: Some(fixture.checkout.display().to_string()),
            started_at: live.started_at,
            completed_at: None,
            outcome: None,
            exit_code: None,
            signal: None,
            error: None,
        };
        fixture
            .store
            .sqlite
            .record_process(&conversation)
            .unwrap();
        // Its provider, attached to it, binds the conversation to the Task.
        let agent = loopflow_model::id::AgentProcessId::new();
        fixture.sql().execute(
            "INSERT INTO processes(id,kind,trace_id,parent_lf_process_id,started_at,pid,os_started_at,
                agent_session_id,agent_provider,agent_interactive,attached_lf_process_id)
             VALUES(?1,'agent',?2,?3,?4,?5,?4,'held','claude',1,?3)",
            params![agent, conversation.trace_id, conversation.id, live.started_at, live.pid],
        ).unwrap();
        fixture
            .sql()
            .execute("UPDATE agent_sessions SET agent_process_id=?1 WHERE id='held'", [&agent])
            .unwrap();
        advance(&fixture.store, &fixture.task).await.unwrap();
        let reason = fixture.retirement().detail.unwrap_or_default();
        assert!(!reason.contains("still has live"), "{reason}");
        assert_eq!(fixture.intent().phase, "closing");
        // Past the viewing grace since completion, cleanup names the terminal.
        let later = now() + loopflow_storage::sqlite::WORKSPACE_GRACE;
        assert_eq!(
            fixture
                .store
                .sqlite
                .task_close_candidates(&fixture.task.id, later)
                .unwrap(),
            vec![(terminal.clone(), false)]
        );
        fixture.assert_retained();
        // The server ends the terminal; its conversation settles with it.
        fixture.sql().execute_batch(&format!(
            "UPDATE held_terminals SET ended_at=2,exit_code=0 WHERE id='{terminal}';
             UPDATE agent_sessions SET completed_at=2 WHERE id='held';
             UPDATE processes SET completed_at=2,outcome='succeeded' WHERE id IN ('{}','{agent}');",
            conversation.id
        )).unwrap();
        advance(&fixture.store, &fixture.task).await.unwrap();
        assert!(!fixture.checkout.exists());
        assert_eq!(fixture.intent().phase, "retired");
    });
}

#[test]
fn a_closed_tasks_conversations_reopen_in_the_main_checkout() {
    use crate::ops::session::{admit_workspace, select_connection, SessionTarget};
    let _ledger = crate::journal::TestLedgerGuard::new();
    let executable = std::env::current_exe().unwrap();
    let _bin = crate::config::environment::EnvVarGuard::set("LF_BIN", executable.to_str().unwrap());
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let fixture = Workspace::new().await;
        fixture.due();
        for session in ["primary", "bound"] {
            fixture
                .store
                .sqlite
                .test_session(session, &crate::session_record::new_artifact_key());
            fixture
                .sql()
                .execute(
                    "UPDATE agent_sessions SET task_id=?1,interactive=1,cwd=?2 WHERE id=?3",
                    params![
                        fixture.task.id.as_str(),
                        fixture.checkout.to_str().unwrap(),
                        session
                    ],
                )
                .unwrap();
        }
        fixture
            .sql()
            .execute_batch(&format!(
                "UPDATE agent_sessions SET bound_at=1 WHERE id='bound';
                 INSERT INTO task_primary_sessions(task_id,session_id) VALUES('{}','primary');",
                fixture.task.id
            ))
            .unwrap();
        advance(&fixture.store, &fixture.task).await.unwrap();
        assert!(!fixture.checkout.exists());

        let main = fixture.repo.path().canonicalize().unwrap();
        // `lf resume <Task>` finds the conversation without rebuilding the checkout.
        let selected = select_connection(
            &fixture.store,
            fixture.repo.path(),
            SessionTarget::Task(fixture.task.id.as_str()),
        )
        .await
        .unwrap();
        assert_eq!(selected.id, "primary");
        for id in ["primary", "bound"] {
            let session = fixture.store.session(id).await.unwrap().unwrap();
            let admitted = admit_workspace(&fixture.store, session).await.unwrap();
            assert_eq!(admitted.cwd.canonicalize().unwrap(), main, "{id}");
            let recorded = fixture.store.session(id).await.unwrap().unwrap();
            assert_eq!(recorded.cwd, admitted.cwd);
            assert_eq!(recorded.task_id.as_ref(), Some(&fixture.task.id));
        }
        assert!(!fixture.checkout.exists());
    });
}

#[test]
fn merged_work_on_a_different_branch_offers_only_checkout_removal() {
    let _ledger = crate::journal::TestLedgerGuard::new();
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let fixture = Workspace::new().await;
        git(&fixture.checkout, &["switch", "-c", "new-work"]);
        let retirement = fixture.blocked_delivery().await;
        assert!(retirement.sentence.ends_with(&format!(
            "git -C {} worktree remove .",
            fixture.checkout.display()
        )));
        fixture.assert_retained();
    });
}

#[test]
fn retirement_ends_a_pr_less_tasks_conversations_and_keeps_its_checkout() {
    let _ledger = crate::journal::TestLedgerGuard::new();
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let fixture = Workspace::new().await;
        fixture
            .sql()
            .execute(
                "DELETE FROM pull_requests WHERE task_id=?1",
                [fixture.task.id.as_str()],
            )
            .unwrap();
        let terminal = fixture.session_terminal("pr-less", None);
        let retirement = fixture.blocked_delivery().await;
        assert!(retirement.sentence.starts_with("Work ended without a PR"));
        assert_eq!(fixture.intent().phase, "closing");
        fixture
            .sql()
            .execute(
                "UPDATE tasks SET planning_completed_at='2000-01-01T00:00:00Z' WHERE id=?1",
                [fixture.task.id.as_str()],
            )
            .unwrap();
        fixture
            .store
            .sqlite
            .record_viewer_hold(&terminal, Some(ViewerHold::Absent(0)))
            .unwrap();
        assert_eq!(
            super::conversation_closes(&fixture.store.sqlite, &fixture.task.id).unwrap(),
            vec![(terminal, false)]
        );
        fixture.assert_retained();
    });
}

/// A running held terminal, created long enough ago to be past any grace.
fn held_terminal(conn: &rusqlite::Connection) -> TerminalId {
    let terminal = TerminalId::new();
    conn.execute(
        "INSERT INTO held_terminals(id,holder_build,created_at) VALUES(?1,'fixture',1)",
        [&terminal],
    )
    .unwrap();
    terminal
}

fn git(repo: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn stub_gh(home: &Path, script: &str) -> crate::test_ambient::EnvGuard {
    let bin = home.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let gh = bin.join("gh");
    std::fs::write(&gh, script).unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let guard = crate::test_ambient::EnvGuard::clear(&["PATH"]);
    std::env::set_var("PATH", path);
    guard
}

impl Workspace {
    async fn new() -> Self {
        Self::with_store(None).await
    }

    async fn with_store(existing: Option<SharedStore>) -> Self {
        let id = WorkId::new();
        let branch = format!("completed-{id}");
        let repo = TestRepo::new();
        let directory = tempfile::tempdir().unwrap();
        let checkout = directory.path().canonicalize().unwrap().join("checkout");
        let remote = directory.path().join("remote.git");
        git(repo.path(), &["init", "--bare", remote.to_str().unwrap()]);
        git(
            repo.path(),
            &["remote", "set-url", "origin", remote.to_str().unwrap()],
        );
        git(
            repo.path(),
            &["worktree", "add", "-b", &branch, checkout.to_str().unwrap()],
        );
        git(repo.path(), &["push", "origin", &branch]);
        let head = repo.head_sha();
        let database = directory.path().join("loopflow.db");
        let store = match existing {
            Some(store) => store,
            None => Arc::new(
                crate::store::open_ephemeral_store(&StorageConfig::sqlite(database))
                    .await
                    .unwrap(),
            ),
        };
        let repository = crate::repository::location::ensure_repository(
            &store.sqlite,
            repo.path().to_str().unwrap(),
        )
        .unwrap();
        {
            let conn = store.sqlite.conn.lock().unwrap();
            conn.execute("INSERT INTO tasks(id,repository_id,issue_identifier,issue_title,issue_description,created_at,updated_at,planning_state,planning_completed_at) VALUES(?1,?2,?1,'Retire workspace','',1,1,'completed','2026-11-03T00:00:00Z')", params![id.as_str(),repository.as_str()]).unwrap();
            conn.execute("INSERT INTO workspaces(work_id,path,branch,base_commit,slug,repo_id) VALUES(?1,?2,?3,?4,?3,(SELECT repository_id FROM tasks WHERE id=?1))", params![id.as_str(),checkout.to_str().unwrap(),branch,head]).unwrap();
            conn.execute("INSERT INTO pull_requests(id,task_id,sequence,slug,branch,base_commit,publication_requested_at,github_number,github_url,github_head_sha,merge_commit,created_at,updated_at) VALUES(?1,?1,1,?3,?3,?2,1,1,'https://example.test/pull/1',?2,?2,1,1)", params![id.as_str(),head,branch]).unwrap();
        }
        let task = store.get_task(&id).await.unwrap().unwrap();
        std::fs::write(checkout.join("discard-me"), "uncommitted work").unwrap();
        Self {
            repo,
            _directory: directory,
            checkout,
            remote,
            branch,
            store,
            task,
        }
    }

    fn sql(&self) -> std::sync::MutexGuard<'_, rusqlite::Connection> {
        self.store.sqlite.conn.lock().unwrap()
    }

    /// A Task Session whose running held terminal records its viewers' hold.
    fn session_terminal(&self, session: &str, hold: Option<ViewerHold>) -> TerminalId {
        let terminal = held_terminal(&self.sql());
        self.store
            .sqlite
            .test_session(session, &crate::session_record::new_artifact_key());
        self.sql().execute("UPDATE agent_sessions SET task_id=?1,interactive=1,held_terminal_id=?2 WHERE id=?3",
            params![self.task.id.as_str(), terminal, session]).unwrap();
        self.store
            .sqlite
            .record_viewer_hold(&terminal, hold)
            .unwrap();
        terminal
    }

    fn recreate_directory(&self) {
        git(
            self.repo.path(),
            &[
                "worktree",
                "remove",
                "--force",
                self.checkout.to_str().unwrap(),
            ],
        );
        std::fs::create_dir(&self.checkout).unwrap();
    }

    fn due(&self) {
        self.store
            .sqlite
            .reconcile_task_retirement(&self.task.id, now() - 901, None)
            .unwrap();
    }

    async fn blocked_delivery(&self) -> WorkspaceRetirement {
        self.due();
        sweep(&self.store, std::slice::from_ref(&self.task.id))
            .await
            .unwrap_err();
        let retirement = self.projected_retirement();
        assert_eq!(retirement.cause, Some(RetirementCause::UnsettledDelivery));
        assert!(retirement.needs_person);
        retirement
    }

    fn intent(&self) -> loopflow_storage::sqlite::TaskRetirement {
        self.store
            .sqlite
            .task_retirement(&self.task.id)
            .unwrap()
            .unwrap()
    }

    fn retirement(&self) -> RetirementFacts {
        self.store
            .sqlite
            .live_workspace_facts(Some(&self.task.id))
            .unwrap()
            .pop()
            .unwrap()
            .retirement
            .unwrap()
    }

    fn projected_retirement(&self) -> WorkspaceRetirement {
        crate::ops::machine_state::execution(&self.store.sqlite, &self.task.id)
            .unwrap()
            .workspaces
            .pop()
            .unwrap()
            .retirement
            .unwrap()
    }

    fn listed(&self) -> bool {
        crate::ops::machine_state::machine_state(&self.store.sqlite)
            .unwrap()
            .works
            .iter()
            .any(|work| work.work_id == self.task.id)
    }

    fn assert_retained(&self) {
        assert!(self.checkout.join("discard-me").exists());
        assert!(!git(
            self.repo.path(),
            &["ls-remote", "--heads", "origin", &self.branch]
        )
        .is_empty());
        assert_eq!(
            git(self.repo.path(), &["rev-parse", &self.branch]),
            self.repo.head_sha()
        );
    }
}

#[test]
fn retirement_returning_viewer_and_reopen_cancel_closing_before_git_deletion() {
    let _ledger = crate::journal::TestLedgerGuard::new();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        for reopen in [false, true] {
            let fixture = Workspace::new().await;
            fixture.due();
            assert!(fixture
                .store
                .sqlite
                .retirement_progress(&fixture.intent(), "closing", None)
                .unwrap());
            if reopen {
                fixture
                    .sql()
                    .execute(
                        "UPDATE tasks SET planning_state='started' WHERE id=?1",
                        [fixture.task.id.as_str()],
                    )
                    .unwrap();
            } else {
                fixture.session_terminal("returned", Some(ViewerHold::Viewed(now())));
            }
            advance(&fixture.store, &fixture.task).await.unwrap();
            fixture.assert_retained();
            let intent = fixture
                .store
                .sqlite
                .task_retirement(&fixture.task.id)
                .unwrap();
            if reopen {
                assert!(intent.is_none());
            } else {
                let intent = intent.unwrap();
                assert_eq!((intent.phase.as_str(), intent.due_at), ("waiting", None));
            }
        }
    });
}

#[test]
fn retirement_retries_after_remote_deletion_and_worktree_failure() {
    let _ledger = crate::journal::TestLedgerGuard::new();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let fixture = Workspace::new().await;
        let scratch = crate::git::scratch::reference(&fixture.branch);
        fixture.repo.create_file(
            crate::config::files::PRIVATE_FILE,
            "scratch: {backup: true}\n",
        );
        let notes = crate::git::scratch::ensure(&fixture.checkout).unwrap();
        std::fs::write(notes.join("plan.md"), "retain until retirement").unwrap();
        crate::git::scratch::back_up(&fixture.checkout);
        crate::git::scratch::save_pruned(&fixture.checkout, &fixture.branch).unwrap();
        let pruned = format!("refs/lf/pruned-scratch/{}", fixture.branch);
        assert_eq!(
            git(&fixture.remote, &["show", &format!("{scratch}:plan.md")]),
            "retain until retirement"
        );
        fixture.due();
        git(
            fixture.repo.path(),
            &["worktree", "lock", fixture.checkout.to_str().unwrap()],
        );
        let other = Workspace::with_store(Some(fixture.store.clone())).await;
        other.due();
        let tasks = vec![fixture.task.id.clone(), other.task.id.clone()];
        let before_sweep = now();
        let error = sweep(&fixture.store, &tasks).await.unwrap_err();
        assert!(
            !other.checkout.exists(),
            "one failure starved the next Task"
        );
        let failed = fixture.intent();
        let retirement = fixture.retirement();
        assert_eq!(retirement.cause, Some(RetirementCause::Other));
        assert_eq!(retirement.failures, 1);
        assert!(failed.retry_at.unwrap() >= before_sweep + 60);
        assert!(retirement.detail.unwrap().contains("locked"));
        // The next invocation observes backoff without changing the absence deadline.
        sweep(&fixture.store, &tasks).await.unwrap();
        assert_eq!(fixture.retirement().failures, 1);
        assert_eq!(fixture.intent().due_at, failed.due_at);
        assert!(error.to_string().contains("locked"), "{error}");
        assert!(git(
            fixture.repo.path(),
            &["ls-remote", "--heads", "origin", &fixture.branch]
        )
        .is_empty());
        assert!(fixture.checkout.join("discard-me").exists());
        assert!(!git(&fixture.remote, &["for-each-ref", &scratch]).is_empty());
        assert!(!git(fixture.repo.path(), &["for-each-ref", &pruned]).is_empty());
        assert_eq!(
            fixture
                .store
                .sqlite
                .task_retirement(&fixture.task.id)
                .unwrap()
                .unwrap()
                .phase,
            "closing"
        );
        // The branch deletion must not be replayed. Scratch retires with the checkout.
        let hook = fixture.remote.join("hooks/pre-receive");
        std::fs::write(
            &hook,
            "#!/bin/sh\nwhile read old new ref; do\n  case \"$ref\" in refs/heads/*) exit 1;; esac\ndone\n",
        )
        .unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        git(
            fixture.repo.path(),
            &["worktree", "unlock", fixture.checkout.to_str().unwrap()],
        );
        fixture
            .sql()
            .execute("UPDATE task_retirements SET retry_at=0", [])
            .unwrap();
        let pending = fixture.store.sqlite.pending_retirements().unwrap();
        sweep(&fixture.store, &pending).await.unwrap();
        assert!(!fixture.checkout.exists());
        assert!(git(&fixture.remote, &["for-each-ref", &scratch]).is_empty());
        assert!(git(fixture.repo.path(), &["for-each-ref", &scratch]).is_empty());
        assert!(git(fixture.repo.path(), &["for-each-ref", &pruned]).is_empty());
        assert!(git(fixture.repo.path(), &["branch", "--list", &fixture.branch]).is_empty());
        assert!(fixture.repo.path().join(".git").exists());
        assert!(fixture
            .store
            .get_task(&fixture.task.id)
            .await
            .unwrap()
            .is_some());
        advance(&fixture.store, &fixture.task).await.unwrap();
    });
}

#[test]
fn retirement_sweep_resumes_an_interrupted_close() {
    let ledger = crate::journal::TestLedgerGuard::new();
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let fixture = Workspace::new().await;
        assert_eq!(
            fixture.store.sqlite.pending_retirements().unwrap(),
            vec![fixture.task.id.clone()]
        );
        let scratch = crate::git::scratch::ensure(&fixture.checkout).unwrap();
        std::fs::write(scratch.join("late.html"), "after merge").unwrap();
        fixture.due();
        fixture
            .store
            .sqlite
            .retirement_progress(&fixture.intent(), "closing", None)
            .unwrap();
        let pending = fixture.store.sqlite.pending_retirements().unwrap();
        sweep(&fixture.store, &pending).await.unwrap();
        assert!(!fixture.checkout.exists());
        let page = ledger
            .home()
            .join("review")
            .join(fixture.task.id.as_str())
            .join(".lf/scratch/late.html");
        assert_eq!(std::fs::read_to_string(page).unwrap(), "after merge");
        assert!(fixture
            .store
            .sqlite
            .pending_retirements()
            .unwrap()
            .is_empty());
    });
}

#[test]
fn retirement_sweep_releases_missing_finished_checkouts_even_when_held() {
    let _ledger = crate::journal::TestLedgerGuard::new();
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        for finish in [
            "planning_state='completed', planning_completed_at=NULL",
            "planning_state='canceled', planning_completed_at=NULL, abandoned_at=1",
            "planning_state='started', planning_completed_at=NULL, planning_deleted_at=1",
        ] {
            for queued in [false, true] {
                let fixture = Workspace::new().await;
                fixture
                    .sql()
                    .execute(
                        &format!("UPDATE tasks SET {finish} WHERE id=?1"),
                        [fixture.task.id.as_str()],
                    )
                    .unwrap();
                if queued {
                    fixture.session_terminal("viewer", Some(ViewerHold::Viewed(now())));
                    super::reconcile(&fixture.store.sqlite, &fixture.task.id).unwrap();
                    assert_eq!(fixture.intent().due_at, None);
                    fixture
                        .sql()
                        .execute("UPDATE task_retirements SET retry_at=unixepoch()+3600", [])
                        .unwrap();
                }
                std::fs::remove_dir_all(&fixture.checkout).unwrap();
                assert!(fixture.listed());
                let pending = fixture.store.sqlite.pending_retirements().unwrap();
                assert_eq!(pending, vec![fixture.task.id.clone()]);
                sweep(&fixture.store, &pending).await.unwrap();
                assert_eq!(fixture.intent().phase, "retired");
                assert!(fixture
                    .store
                    .sqlite
                    .task_checkout(&fixture.task.id)
                    .unwrap()
                    .is_none());
                fixture
                    .sql()
                    .execute(
                        "UPDATE agent_sessions SET completed_at=unixepoch() WHERE id='viewer'",
                        [],
                    )
                    .unwrap();
                assert!(!fixture.listed(), "{finish}");
                assert!(fixture
                    .store
                    .sqlite
                    .pending_retirements()
                    .unwrap()
                    .is_empty());
            }
        }
    });
}

#[test]
fn sweep_releases_recreated_directories_without_touching_their_contents() {
    let _ledger = crate::journal::TestLedgerGuard::new();
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        for finish in [
            "", // Completed with a merged PR.
            "DELETE FROM pull_requests",
            "DELETE FROM pull_requests;
             UPDATE tasks SET planning_state='canceled',planning_completed_at=NULL,abandoned_at=1",
        ] {
            let fixture = Workspace::new().await;
            fixture.sql().execute_batch(finish).unwrap();
            fixture.due();
            // Even an old failure streak in backoff should clear on this sweep.
            fixture
                .sql()
                .execute(
                    "UPDATE task_retirements SET failures=537, cause='other', reason='old error',
                 retry_at=unixepoch()+3600",
                    [],
                )
                .unwrap();
            fixture.recreate_directory();
            // Discovery from the recreated directory would find this unrelated repo.
            let parent = fixture.checkout.parent().unwrap();
            git(parent, &["init"]);
            let log = fixture.checkout.join("stdout.log");
            std::fs::write(&log, "still running").unwrap();

            let pending = fixture.store.sqlite.pending_retirements().unwrap();
            sweep(&fixture.store, &pending).await.unwrap();
            assert_eq!(fixture.intent().phase, "retired");
            assert!(fixture
                .store
                .sqlite
                .pending_retirements()
                .unwrap()
                .is_empty());
            assert!(!fixture.listed());
            assert_eq!(std::fs::read_to_string(log).unwrap(), "still running");
            assert_eq!(std::fs::read_dir(&fixture.checkout).unwrap().count(), 1);
            assert!(!parent.join(".git/lf-pr-mutation.lock").exists());
        }
    });
}

#[test]
fn a_dangling_gitdir_holds_for_inspection_until_the_directory_is_removed() {
    let _ledger = crate::journal::TestLedgerGuard::new();
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        for abandoned in [false, true] {
            let fixture = Workspace::new().await;
            if abandoned {
                fixture.sql().execute_batch(
                    "DELETE FROM pull_requests;
                     UPDATE tasks SET planning_state='canceled',planning_completed_at=NULL,abandoned_at=1"
                ).unwrap();
            }
            // Model the result of a failed Git removal without relying on
            // permission errors or the order in which Git unlinks files.
            let gitfile = fixture.checkout.join(".git");
            let pointer = std::fs::read(&gitfile).unwrap();
            fixture.recreate_directory();
            std::fs::write(&gitfile, &pointer).unwrap();
            let retirement = fixture.blocked_delivery().await;
            assert_eq!(retirement.sentence, format!(
                "Checkout removal did not finish. Inspect {}, save anything needed, then delete the directory.",
                fixture.checkout.display()
            ));
            let facts = fixture.retirement();
            assert_eq!((facts.failures, facts.retry_at), (0, None));
            assert_eq!(std::fs::read(&gitfile).unwrap(), pointer);
            std::fs::remove_dir_all(&fixture.checkout).unwrap();
            sweep(&fixture.store, std::slice::from_ref(&fixture.task.id)).await.unwrap();
            assert_eq!(fixture.intent().phase, "retired");
        }
    });
}

#[test]
fn abandon_reports_retained_checkout_for_a_merged_pr() {
    let _ledger = crate::journal::TestLedgerGuard::new();
    let fixture = tokio::runtime::Runtime::new().unwrap().block_on(async {
        let store = crate::store::open_ephemeral_store(&StorageConfig::sqlite(
            crate::store::default_db_path(),
        ))
        .await
        .unwrap();
        Workspace::with_store(Some(Arc::new(store))).await
    });
    fixture
        .sql()
        .execute(
            "UPDATE tasks SET planning_state='started', planning_completed_at=NULL",
            [],
        )
        .unwrap();
    std::fs::remove_file(fixture.checkout.join("discard-me")).unwrap();

    let outcome = super::super::task_abandon(
        fixture.repo.path(),
        fixture.task.id.as_str(),
        false,
        None,
        None,
    )
    .unwrap();
    assert_eq!(
        outcome.retained,
        Some(format!(
            "{} is canceled. Checkout was kept because its PR state is incomplete. Remove it: lf --cwd {} worktree rm {}",
            outcome.label, fixture.checkout.display(), fixture.branch
        ))
    );
    assert!(fixture.checkout.is_dir());
    let intent = fixture.intent();
    assert!(intent.abandoned);
    assert_eq!(intent.phase, "waiting");
}

#[test]
fn retirement_sweep_schedules_finished_checkouts_still_on_disk() {
    let _ledger = crate::journal::TestLedgerGuard::new();
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        for (finish, immediate) in [
            (
                "planning_state='completed', planning_completed_at=NULL",
                false,
            ),
            (
                "planning_state='started', planning_completed_at=NULL, abandoned_at=1",
                true,
            ),
            (
                "planning_state='started', planning_completed_at=NULL, planning_deleted_at=1",
                false,
            ),
        ] {
            let fixture = Workspace::new().await;
            fixture
                .sql()
                .execute(
                    &format!("UPDATE tasks SET {finish} WHERE id=?1"),
                    [fixture.task.id.as_str()],
                )
                .unwrap();
            let pending = fixture.store.sqlite.pending_retirements().unwrap();
            assert_eq!(pending, vec![fixture.task.id.clone()]);
            // The test has a merged PR, so immediate cleanup cannot abandon it.
            let result = sweep(&fixture.store, &pending).await;
            assert_eq!(result.is_err(), immediate, "{result:?}");
            assert_eq!(fixture.intent().phase, "waiting");
            assert_eq!(fixture.intent().due_at.unwrap() <= now(), immediate);
            fixture.assert_retained();
            assert!(fixture.listed(), "{finish}");
        }
    });
}

#[test]
fn retirement_sweep_preserves_deleted_tasks_open_delivery() {
    let ledger = crate::journal::TestLedgerGuard::new();
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let fixture = Workspace::new().await;
        fixture
            .sql()
            .execute_batch(
                "UPDATE tasks SET planning_state='started',planning_completed_at=NULL;
                 UPDATE pull_requests SET merge_commit=NULL;",
            )
            .unwrap();
        std::fs::remove_file(fixture.checkout.join("discard-me")).unwrap();

        let repo = crate::repository::RepoId::discover(fixture.repo.path()).unwrap();
        let _gh = stub_gh(
            ledger.home(),
            &format!(
                r#"#!/bin/sh
case "$1 $2" in
    'pr list') printf '%s\n' '[{{"number":1,"state":"OPEN","headRepository":{{"nameWithOwner":"{repo}"}}}}]' ;;
    'pr close') touch "$LF_HOME/pr-closed" ;;
    *) exit 1 ;;
esac
"#
            ),
        );

        fixture.store.sqlite.delete_task(&fixture.task.id).unwrap();
        fixture.due();
        let pending = fixture.store.sqlite.pending_retirements().unwrap();
        assert_eq!(pending, vec![fixture.task.id.clone()]);
        let result = sweep(&fixture.store, &pending).await;

        assert!(
            !ledger.home().join("pr-closed").exists(),
            "deleted Task's PR was closed"
        );
        assert!(fixture.checkout.is_dir());
        let head = fixture.repo.head_sha();
        assert_eq!(
            git(fixture.repo.path(), &["rev-parse", &fixture.branch]),
            head
        );
        assert_eq!(git(&fixture.remote, &["rev-parse", &fixture.branch]), head);
        assert!(fixture.listed());
        assert!(fixture
            .store
            .sqlite
            .task_checkout(&fixture.task.id)
            .unwrap()
            .is_some());
        let pr = fixture
            .store
            .active_task_pr(&fixture.task.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(pr.phase(), loopflow_model::delivery::PrPhase::Open);
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("Checkout stays until its PR is merged or closed."));
        assert_eq!(
            fixture.retirement().detail.as_deref(),
            Some("Checkout stays until its PR is merged or closed.")
        );
    });
}

#[test]
fn conversation_cleanup_owns_grace_membership_and_work() {
    let guard = crate::journal::TestLedgerGuard::new();
    let store = crate::journal::process_ledger().unwrap();
    let conn = rusqlite::Connection::open(guard.home().join("loopflow.db")).unwrap();
    let repo = crate::repository::location::ensure_repository(&store, "/repo").unwrap();
    let task = WorkId::new();
    conn.execute("INSERT INTO tasks(id,repository_id,issue_identifier,created_at,planning_state,planning_completed_at)
        VALUES(?1,?2,'CLOSE-1',1,'completed','2000-01-01T00:00:00Z')", params![task.as_str(),repo.as_str()]).unwrap();
    let terminal = held_terminal(&conn);
    let agent = store.test_lf_process();
    // A live agent is needed to exercise Task-wide work retention.
    let live = crate::process::OsProcess::read(std::process::id())
        .unwrap()
        .unwrap();
    conn.execute(
        "UPDATE processes SET pid=?2,os_started_at=?3,held_terminal_id=?4 WHERE id=?1",
        params![agent, live.pid, live.started_at, terminal],
    )
    .unwrap();
    store.test_session("conversation", &crate::session_record::new_artifact_key());
    conn.execute("UPDATE agent_sessions SET task_id=?1,interactive=1,held_terminal_id=?2,agent_process_id=?3 WHERE id='conversation'", params![task.as_str(),terminal,agent]).unwrap();
    assert!(store.pending_retirements().unwrap().contains(&task));
    assert!(store.task_retirement(&task).unwrap().is_none());
    let request = || {
        super::conversation_closes(&store, &task)
            .unwrap()
            .into_iter()
            .find(|(host, _)| host == &terminal)
            .map(|(_, abandoned)| abandoned)
    };
    assert_eq!(request(), Some(false));
    // A conversation resumed after its checkout retired still closes, and the
    // finished retirement stays finished.
    conn.execute(
        "INSERT INTO task_retirements(task_id,completion,checkout,branch,due_at,phase)
         VALUES(?1,'2000-01-01T00:00:00Z','/removed','retired',0,'retired')",
        [task.as_str()],
    )
    .unwrap();
    assert_eq!(request(), Some(false));
    let phase: String = conn
        .query_row("SELECT phase FROM task_retirements", [], |r| r.get(0))
        .unwrap();
    assert_eq!(phase, "retired");
    conn.execute("DELETE FROM task_retirements", []).unwrap();
    // Returning holds cleanup even with no checkout or retirement row.
    store
        .record_viewer_hold(&terminal, Some(ViewerHold::Viewed(now())))
        .unwrap();
    assert_eq!(request(), None);
    store
        .record_viewer_hold(&terminal, Some(ViewerHold::Absent(now())))
        .unwrap();
    assert_eq!(request(), None);
    conn.execute(
        "UPDATE held_terminals SET viewer_hold_at=0 WHERE id=?1",
        [&terminal],
    )
    .unwrap();
    assert_eq!(request(), Some(false));
    for change in [
        "UPDATE tasks SET planning_state='started'",
        "UPDATE tasks SET planning_completed_at=strftime('%Y-%m-%dT%H:%M:%SZ','now')",
        "UPDATE agent_sessions SET primary_scope='repository'",
        "UPDATE agent_sessions SET primary_scope='wave'",
        "UPDATE agent_sessions SET held_terminal_id=NULL",
    ] {
        conn.execute_batch(change).unwrap();
        assert_eq!(request(), None, "{change}");
        conn.execute_batch("UPDATE tasks SET planning_state='completed',planning_completed_at='2000-01-01T00:00:00Z'; UPDATE agent_sessions SET primary_scope=NULL;").unwrap();
        conn.execute("UPDATE agent_sessions SET held_terminal_id=?1", [&terminal])
            .unwrap();
        assert_eq!(request(), Some(false));
    }
    // Requested work keeps execution until it yields.
    conn.execute("INSERT INTO session_activity(session_id,agent_process_id,observed_at,open_tools,pending_input,yielded)
        VALUES('conversation',?1,1,0,1,1)", [&agent]).unwrap();
    for (tools, pending, yielded) in [(1, 0, 0), (0, 1, 1), (0, 0, 0)] {
        conn.execute(
            "UPDATE session_activity SET open_tools=?1,pending_input=?2,yielded=?3",
            params![tools, pending, yielded],
        )
        .unwrap();
        assert_eq!(request(), None);
    }
    conn.execute(
        "UPDATE session_activity SET open_tools=0,pending_input=0,yielded=1",
        [],
    )
    .unwrap();
    assert_eq!(request(), Some(false));
    // Work in another conversation of the Task holds it.
    let other = store.test_lf_process();
    let other_terminal = held_terminal(&conn);
    conn.execute("INSERT INTO workspaces(work_id,path,repo_id) VALUES(?1,'/repo.task',(SELECT repository_id FROM tasks WHERE id=?1)) ON CONFLICT(work_id,repo_id) WHERE ended_at IS NULL AND work_id IS NOT NULL DO UPDATE SET path=excluded.path", [task.as_str()]).unwrap();
    conn.execute(
        "UPDATE processes SET pid=?2,os_started_at=?3,held_terminal_id=?4 WHERE id=?1",
        params![other, live.pid, live.started_at, other_terminal],
    )
    .unwrap();
    store.test_session("other", &crate::session_record::new_artifact_key());
    conn.execute("UPDATE agent_sessions SET cwd='/repo.task/nested',task_id=?3,wave_id=(SELECT p.wave_id FROM tasks t LEFT JOIN projects p ON p.id=t.project_id WHERE t.id=?3),interactive=1,held_terminal_id=?1,agent_process_id=?2 WHERE id='other'", params![other_terminal, other, task.as_str()]).unwrap();
    assert_eq!(request(), Some(false));
    conn.execute("INSERT INTO session_activity(session_id,agent_process_id,observed_at,open_tools,pending_input,yielded)
        VALUES('other',?1,1,0,1,1)", [&other]).unwrap();
    assert_eq!(request(), None);
    conn.execute(
        "UPDATE agent_sessions SET completed_at=1 WHERE id='other'",
        [],
    )
    .unwrap();
    assert_eq!(request(), Some(false));
    let graph = loopflow_model::id::LfProcessId::new();
    conn.execute(
        "INSERT INTO run_attempts(task_id,graph,compiled,lf_process_id,started_at,pid,os_started_at)
        VALUES(?1,'test','{}',?2,1,?3,?4)",
        params![task.as_str(), graph, live.pid, live.started_at],
    )
    .unwrap();
    assert_eq!(request(), None);
    conn.execute(
        "UPDATE run_attempts SET ended_at=1,pid=NULL,os_started_at=NULL WHERE lf_process_id=?1",
        [&graph],
    )
    .unwrap();
    assert_eq!(request(), Some(false));
    // Abandonment bypasses grace and pending work, but cleanup protects viewers.
    conn.execute("UPDATE session_activity SET yielded=0", [])
        .unwrap();
    conn.execute("UPDATE tasks SET abandoned_at=unixepoch()", [])
        .unwrap();
    assert_eq!(request(), Some(true));
    store
        .record_viewer_hold(&terminal, Some(ViewerHold::Viewed(now())))
        .unwrap();
    assert_eq!(request(), None);
    store
        .record_viewer_hold(&terminal, Some(ViewerHold::Absent(now())))
        .unwrap();
    assert_eq!(request(), Some(true));
}

#[test]
fn abandoned_checkout_retries_after_live_work_exits_and_keeps_dirty_files() {
    let ledger = crate::journal::TestLedgerGuard::new();
    let _gh = stub_gh(
        ledger.home(),
        "#!/bin/sh\n[ \"$1 $2\" = 'pr list' ] || exit 1\nprintf '[]\\n'\n",
    );
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let fixture = Workspace::new().await;
        fixture
            .sql()
            .execute(
                "UPDATE tasks SET planning_state='started',planning_completed_at=NULL,abandoned_at=1 WHERE id=?1",
                [fixture.task.id.as_str()],
            )
            .unwrap();
        fixture
            .sql()
            .execute("UPDATE pull_requests SET merge_commit=NULL", [])
            .unwrap();
        let task = fixture
            .store
            .get_task(&fixture.task.id)
            .await
            .unwrap()
            .unwrap();
        let terminal = fixture.session_terminal("headless", None);
        fixture
            .sql()
            .execute(
                "UPDATE agent_sessions SET interactive=0 WHERE id='headless'",
                [],
            )
            .unwrap();
        // The Run's lf process, live in its terminal.
        let run = fixture.store.sqlite.test_lf_process();
        let mut worker = Child(Command::new("/bin/sleep").arg("60").spawn().unwrap());
        let process = crate::process::OsProcess::read(worker.0.id())
            .unwrap()
            .unwrap();
        fixture
            .sql()
            .execute(
                "UPDATE processes SET pid=?2,os_started_at=?3,held_terminal_id=?4,agent_session_id='headless' WHERE id=?1",
                params![run, process.pid, process.started_at, terminal],
            )
            .unwrap();
        let pending = || fixture.store.sqlite.pending_retirements().unwrap();
        assert!(pending().contains(&task.id));
        assert!(sweep(&fixture.store, &pending()).await.is_err());
        fixture.assert_retained();
        worker.0.kill().unwrap();
        worker.0.wait().unwrap();
        fixture
            .sql()
            .execute("UPDATE processes SET completed_at=1 WHERE id=?1", [&run])
            .unwrap();
        fixture.store.sqlite.end_terminal(&terminal, Some(0)).unwrap();
        assert!(
            pending().contains(&task.id),
            "ending the last terminal lost cleanup"
        );
        let (visitor, held) = visiting_session(&fixture.checkout);
        let error = sweep(&fixture.store, &pending()).await.unwrap_err();
        assert!(error.to_string().contains("Session visitor"), "{error}");
        fixture.assert_retained();
        assert_eq!(fixture.retirement().cause, Some(RetirementCause::Running));
        visitor.end_terminal(&held, Some(0)).unwrap();
        let error = sweep(&fixture.store, &pending()).await.unwrap_err();
        assert!(error.to_string().contains("uncommitted changes"), "{error}");
        assert_eq!(fixture.retirement().cause, Some(RetirementCause::UncommittedChanges));
        fixture.assert_retained();
        std::fs::remove_file(fixture.checkout.join("discard-me")).unwrap();
        // End the Session too. An ended worker alone need not remove its
        // Session from the Machine reading.
        fixture
            .sql()
            .execute(
                "UPDATE agent_sessions SET completed_at=unixepoch() WHERE id='headless'",
                [],
            )
            .unwrap();
        // Explicit abandonment records the receipt in the same operation.
        super::super::lifecycle::finish_abandon(&fixture.store, &task, false)
            .await
            .unwrap();
        assert!(!fixture.checkout.exists());
        assert_eq!(fixture.intent().phase, "retired");
        assert!(!fixture.listed());
        assert!(
            !pending().contains(&task.id),
            "successful cleanup must leave the queue"
        );
        fixture
            .sql()
            .execute(
                "UPDATE tasks SET abandoned_at=NULL WHERE id=?1",
                [task.id.as_str()],
            )
            .unwrap();
        assert!(fixture
            .store
            .sqlite
            .task_retirement(&task.id)
            .unwrap()
            .is_none());
        assert!(git(fixture.repo.path(), &["branch", "--list", &fixture.branch]).is_empty());
    });
}

#[test]
fn sweep_retries_dirty_abandoned_checkout_without_a_pr() {
    let ledger = crate::journal::TestLedgerGuard::new();
    let _gh = stub_gh(ledger.home(), "#!/bin/sh\necho '[]'\n");
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let fixture = Workspace::new().await;
        fixture
            .sql()
            .execute_batch(
                "DELETE FROM pull_requests;
             UPDATE tasks SET planning_state='canceled',planning_completed_at=NULL,abandoned_at=1;",
            )
            .unwrap();
        fixture.due();
        let pending = || fixture.store.sqlite.pending_retirements().unwrap();
        let error = sweep(&fixture.store, &pending()).await.unwrap_err();
        assert!(error.to_string().contains("uncommitted changes"), "{error}");
        assert_eq!(
            fixture.retirement().cause,
            Some(RetirementCause::UncommittedChanges)
        );
        fixture.assert_retained();

        std::fs::remove_file(fixture.checkout.join("discard-me")).unwrap();
        sweep(&fixture.store, &pending()).await.unwrap();
        assert_eq!(fixture.intent().phase, "retired");
        assert!(!fixture.checkout.exists());
        assert!(git(fixture.repo.path(), &["branch", "--list", &fixture.branch]).is_empty());
        assert!(git(
            fixture.repo.path(),
            &["ls-remote", "--heads", "origin", &fixture.branch]
        )
        .is_empty());
    });
}

#[test]
fn persistent_checkout_ends_a_failure_streak_and_stays_visible() {
    let _ledger = crate::journal::TestLedgerGuard::new();
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let fixture = Workspace::new().await;
        fixture.due();
        let id = &fixture.task.id;
        for _ in 0..2 {
            fixture
                .store
                .sqlite
                .record_retirement_blocker(id, RetirementCause::Other, "offline", now() - 300)
                .unwrap();
        }
        assert_eq!(fixture.retirement().failures, 2);
        crate::git::worktrees::mark_persistent(&fixture.checkout, &fixture.branch).unwrap();
        sweep(&fixture.store, std::slice::from_ref(id))
            .await
            .unwrap_err();
        let facts = fixture.retirement();
        assert_eq!(facts.cause, Some(RetirementCause::Persistent));
        assert!(!fixture.projected_retirement().needs_person);
        assert_eq!((facts.failures, facts.retry_at), (0, None));
        fixture.assert_retained();
        assert!(fixture.listed());
    });
}

#[test]
fn settling_children_records_dirty_checkout_before_the_first_sweep() {
    use loopflow_storage::sqlite::children::{ChildChoice, ChildPolicy};
    let _ledger = crate::journal::TestLedgerGuard::new();
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let fixture = Workspace::new().await;
        let store = &fixture.store.sqlite;
        let mut parent = fixture.task.clone();
        parent.id = WorkId::new();
        parent.tracker_id = None;
        store.seed_unplaced_task(&parent);
        fixture
            .sql()
            .execute_batch(
                "DELETE FROM pull_requests;
            UPDATE tasks SET planning_state='started',planning_completed_at=NULL;",
            )
            .unwrap();
        fixture
            .sql()
            .execute(
                "UPDATE tasks SET parent_task_id=?1 WHERE id=?2",
                [parent.id.as_str(), fixture.task.id.as_str()],
            )
            .unwrap();
        let decision = store
            .abandon_task_now(
                &parent.id,
                "cancel tree",
                Some(&ChildChoice::any(ChildPolicy::Abandon)),
            )
            .unwrap();
        super::super::settle_children(&fixture.store, &decision.children).await;
        let facts = fixture.retirement();
        assert_eq!(facts.cause, Some(RetirementCause::UncommittedChanges));
        assert_eq!((facts.failures, facts.retry_at), (0, None));
        let state = crate::ops::machine_state::machine_state(store).unwrap();
        let child = state
            .works
            .iter()
            .find(|work| work.work_id == fixture.task.id)
            .unwrap();
        let retirement = child.workspaces[0].retirement.as_ref().unwrap();
        assert!(retirement.needs_person);
        assert_eq!(retirement.cause, facts.cause);
        assert_eq!(child.sentence, retirement.sentence);
        assert_eq!(
            facts.selector,
            &fixture.task.id.as_str().trim_start_matches("task_")[..6]
        );
        fixture.assert_retained();
    });
}
