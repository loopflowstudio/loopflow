//! The recovery pass settles this Machine's work, parks idle Task
//! conversations after close or auto-on, and restarts conversations whose
//! agents died. One watcher reads
//! the store when its planning, Session or process revisions move, and at
//! least every minute for backoffs and deaths nothing recorded. Each due
//! conversation is started the way `session.open` starts one, in a held
//! terminal, one at a time. The store counts each start, so a server restart
//! forgets nothing and one death never starts two providers.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use anyhow::Result;
use tokio_util::sync::CancellationToken;

use loopflow_execution::journal::request;
use loopflow_execution::transport::registry::Registry;

use loopflow_model::id::{AgentProcessId, LfSessionId, WorkId};
use loopflow_storage::sqlite::session_recovery::{HeldTaskConversation, TaskConversation};
use loopflow_storage::sqlite::{SqliteStore, StoreRevisions};

/// How long the watcher goes without reading when nothing it reads moved:
/// backoffs come due, and a reboot leaves deaths nobody recorded.
const UNREAD: Duration = Duration::from_secs(60);
/// The shortest time between two settlements: each one writes what it
/// settles, which moves the revisions the watcher reads.
const SETTLE_EVERY: Duration = Duration::from_secs(10);
/// How soon the watcher reads again after a due conversation still had a
/// terminal: the registry forgets an ended terminal just after the store
/// records its end, and nothing writes after that.
const ENDING: Duration = Duration::from_secs(1);

pub(super) fn start(hosted: Arc<super::HostedSessions>, stop: CancellationToken) {
    tokio::spawn(async move {
        if let Err(error) = watch(hosted, stop).await {
            tracing::warn!(%error, "recovery/wake watcher stopped");
        }
    });
}

async fn watch(hosted: Arc<super::HostedSessions>, stop: CancellationToken) -> Result<()> {
    let (mut revisions, mut passes) = request::spawn_blocking(move || {
        let path = loopflow_execution::store::default_db_path();
        let revisions = loopflow_execution::read_stream::watch_revisions(&path);
        (
            revisions,
            Passes {
                hosted,
                path,
                recovery: Watcher::default(),
                idle: super::idle_shutdown::Watcher::default(),
                wake: super::wake::Watcher::new(loopflow_execution::store::lf_home_dir()),
            },
        )
    })
    .await?;
    while !stop.is_cancelled() {
        // A commit during the pass must schedule another pass.
        let seen = revisions.borrow_and_update().map(StoreRevisions::state);
        let wait;
        (passes, wait) = request::spawn_blocking(move || {
            request::isolate(|| {
                let wait = passes.read();
                (passes, wait)
            })
        })
        .await?;
        let Some(wait) = wait else { break };
        if !wait_for_pass(&mut revisions, seen, wait, &stop).await {
            break;
        }
    }
    Ok(())
}

async fn wait_for_pass(
    revisions: &mut tokio::sync::watch::Receiver<Option<StoreRevisions>>,
    seen: Option<StoreRevisions>,
    wait: Duration,
    stop: &CancellationToken,
) -> bool {
    tokio::select! {
        _ = stop.cancelled() => false,
        changed = revisions.wait_for(|next| next.map(StoreRevisions::state) != seen) => changed.is_ok(),
        _ = tokio::time::sleep(wait) => true,
    }
}

struct Passes {
    hosted: Arc<super::HostedSessions>,
    path: std::path::PathBuf,
    recovery: Watcher,
    idle: super::idle_shutdown::Watcher,
    wake: super::wake::Watcher,
}

impl Passes {
    fn read_pass(&mut self) -> Result<()> {
        if !self.path.exists() {
            return Ok(());
        }
        let store = loopflow_execution::store::open_sqlite(&self.path)?;
        let terminals = self.hosted.terminals();
        if let Some(terminals) = terminals {
            self.recovery.read_with(&store, terminals)?;
        }
        self.wake.read(&store, terminals)?;
        if let Some(terminals) = terminals {
            self.idle.read(&store, terminals);
        }
        Ok(())
    }

    fn read(&mut self) -> Option<Duration> {
        if let Err(error) = self.read_pass() {
            if super::reader_floor_unmet(&error) {
                return None;
            }
            tracing::warn!(%error, "recovery/wake pass failed");
        }
        let mut wait = super::wake::UNSIGNALLED;
        if self.hosted.terminals().is_some() {
            let now = SystemTime::now();
            wait = wait.min(self.recovery.wait(now)).min(self.idle.wait(now));
        }
        Some(wait)
    }
}

/// What the recovery watcher read last and when, when it last settled, and
/// when the pass must read again though nothing moved: a due conversation's
/// terminal was still ending, a backoff comes due, or settlement was throttled
/// when run records changed.
#[derive(Default)]
struct Watcher {
    seen: Option<(StoreRevisions, SystemTime)>,
    settled: Option<SystemTime>,
    agents_checked_at: Option<SystemTime>,
    conversations_due: Option<SystemTime>,
    runs_due: Option<SystemTime>,
    held: HashMap<WorkId, HeldConversation>,
}

/// A close or auto-on applies to the child that was running then, not the
/// next generation opened explicitly in Chat or TUI.
struct HeldConversation {
    agent: AgentProcessId,
    open: bool,
    auto_on: bool,
    retire: bool,
}

impl HeldConversation {
    fn observe(held: &HeldTaskConversation, previous: Option<&Self>) -> Self {
        let auto_on = held.auto_on_at.is_some();
        let retire = (!held.open || auto_on)
            && (previous.is_some_and(|old| {
                old.agent == held.agent
                    && (old.retire || (old.open && !held.open) || (!old.auto_on && auto_on))
            }) || held.auto_on_at.is_some_and(|at| held.started_at < at));
        Self {
            agent: held.agent.clone(),
            open: held.open,
            auto_on,
            retire,
        }
    }
}

impl Watcher {
    /// When to read again though nothing moved.
    fn wake(&self) -> Option<SystemTime> {
        self.conversations_due
            .into_iter()
            .chain(self.runs_due)
            .min()
    }

    /// How long to wait for a change before reading anyway.
    fn wait(&self, now: SystemTime) -> Duration {
        self.wake().map_or(UNREAD, |at| {
            at.duration_since(now).unwrap_or(Duration::ZERO).min(UNREAD)
        })
    }

    /// Whether this reading settles: [`SETTLE_EVERY`] passed, or a run's
    /// backoff came due. Settling answers when the next run comes due.
    fn settles(&self, now: SystemTime) -> bool {
        due(self.settled, now, SETTLE_EVERY) || self.runs_due.is_some_and(|at| at <= now)
    }

    /// Run the pass if the revisions moved, a minute passed or a wake came
    /// due. The first reading runs it: after a reboot or a server restart,
    /// that is when what died meanwhile comes back.
    fn read_with(&mut self, store: &SqliteStore, terminals: &Registry) -> Result<()> {
        let revisions = match store.revisions() {
            Ok(revisions) => revisions,
            Err(error) => {
                tracing::warn!(%error, "recovery pass cannot read store revisions");
                return Ok(());
            }
        };
        let now = SystemTime::now();
        let unchanged = self.seen.is_some_and(|(seen, at)| {
            (seen.planning, seen.sessions, seen.processes)
                == (revisions.planning, revisions.sessions, revisions.processes)
                && now.duration_since(at).is_ok_and(|waited| waited < UNREAD)
        });
        if unchanged && self.wake().is_none_or(|at| now < at) {
            return Ok(());
        }
        if let Err(error) = self.retire_idle(store, terminals) {
            tracing::warn!(%error, "idle Task conversations unread");
        }
        let held = |session: &LfSessionId| terminals.held_terminal(session).is_some();
        if self.settles(now) {
            self.settled = Some(now);
            self.runs_due = loopflow_execution::ops::recovery::settle(held).map(time_at);
            if let Err(error) =
                loopflow_execution::rental::recovery::check(super::plan_sync::drain_rental)
            {
                tracing::warn!("Rentals: {error:#}");
            }
        } else if self.seen.is_some_and(|(seen, _)| {
            (seen.planning, seen.processes) != (revisions.planning, revisions.processes)
        }) {
            // A move can bring a Task with auto on while settlement is throttled.
            // Revisit that change even if nothing else writes to the store.
            self.runs_due = self
                .runs_due
                .into_iter()
                .chain(self.settled.map(|at| at + SETTLE_EVERY))
                .min();
        }
        self.seen = Some((revisions, now));
        let start = |conversation: &TaskConversation, request: String| {
            super::session_runtime::start(
                terminals,
                super::session_runtime::Start::new(conversation.session.clone(), request),
                &|_| {},
            )?;
            Ok(())
        };
        let refresh = due(self.agents_checked_at, now, UNREAD);
        if refresh {
            self.agents_checked_at = Some(now);
        }
        let mut agents = loopflow_execution::agent::MachineAgents::default();
        let readiness = |conversation: &TaskConversation| {
            if !refresh {
                if let Some(failure) = conversation.start_failure.as_ref().filter(|reason| {
                    reason.starts_with(loopflow_execution::ops::recovery::WAITING_FOR_HARNESS)
                }) {
                    return Ok(Some(failure.clone()));
                }
            }
            loopflow_execution::ops::recovery::launch_failure(
                store,
                &conversation.session,
                &mut agents,
            )
        };
        match recover_conversations(store, unix(now), held, readiness, start) {
            Ok(wake) => self.conversations_due = wake.map(time_at),
            Err(error) if super::reader_floor_unmet(&error) => return Err(error),
            Err(error) => {
                self.conversations_due = None;
                tracing::warn!(error = %format!("{error:#}"), "recovery pass failed; it runs again at the next change");
            }
        }
        Ok(())
    }

    fn retire_idle(&mut self, store: &SqliteStore, terminals: &Registry) -> Result<()> {
        let held = store.held_task_conversations()?;
        let mut previous = std::mem::take(&mut self.held);
        for conversation in held {
            let task = &conversation.task;
            let observed = HeldConversation::observe(&conversation, previous.remove(task).as_ref());
            if observed.retire && conversation.idle {
                if let Err(error) = park_if_idle(store, terminals, &conversation) {
                    tracing::warn!(session = %conversation.session, %error, "idle Task conversation not parked");
                }
            }
            self.held.insert(conversation.task, observed);
        }
        Ok(())
    }
}

/// Park a closed or auto-on Task's idle provider the way the idle timer does,
/// so the Session wakes later from its saved conversation.
fn park_if_idle(
    store: &SqliteStore,
    terminals: &Registry,
    held: &HeldTaskConversation,
) -> Result<()> {
    use loopflow_execution::ops::session;
    use loopflow_storage::sqlite::session_idle::ResidentSession;

    let Some(_launch) = session::try_lock_session_process(&held.session)? else {
        return Ok(());
    };
    if store.can_retire_held_task(held)? {
        terminals.end_for_idle(
            &ResidentSession {
                session: held.session.clone(),
                terminal: held.terminal.clone(),
                agent: held.agent.clone(),
                attached_pid: Some(held.child.0),
                observed_at: None,
                viewer_absent_at: 0,
            },
            None,
        )?;
    }
    Ok(())
}

/// Whether `every` has passed since `last`, or it never ran.
fn due(last: Option<SystemTime>, now: SystemTime, every: Duration) -> bool {
    last.is_none_or(|at| now.duration_since(at).is_ok_and(|since| since >= every))
}

fn time_at(unix: i64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(unix.max(0) as u64)
}

fn unix(at: SystemTime) -> i64 {
    at.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() as i64)
}

/// Start every due Task conversation that has no terminal, one at a time,
/// and record why a start failed on its Session. Each start's request names
/// the ended agent and the attempt, so the registry answers a repeat with the
/// terminal it already started. Returns when to read again though nothing
/// moved: [`ENDING`] from now when a due one still had its terminal, else
/// when the soonest backoff comes due.
fn recover_conversations(
    store: &SqliteStore,
    now: i64,
    held: impl Fn(&LfSessionId) -> bool,
    mut readiness: impl FnMut(&TaskConversation) -> Result<Option<String>>,
    mut start: impl FnMut(&TaskConversation, String) -> Result<()>,
) -> Result<Option<i64>> {
    let due = loopflow_execution::ops::recovery::due_task_conversations(store, now)?;
    let mut wake = due.next_at;
    for conversation in due.now {
        let TaskConversation { session, agent, .. } = &conversation;
        if held(session) {
            wake = Some(now + ENDING.as_secs() as i64);
            continue;
        }
        let failure = match readiness(&conversation) {
            Ok(failure) => failure,
            Err(error) if super::reader_floor_unmet(&error) => return Err(error),
            Err(error) => {
                tracing::warn!(%session, %error, "could not check this conversation’s harness");
                continue;
            }
        };
        if let Some(failure) = failure {
            if conversation.start_failure.as_ref() != Some(&failure) {
                store.record_start_failure(session, Some(&failure))?;
                tracing::warn!(%session, task = %conversation.task, %failure);
            }
            continue;
        }
        let Some(attempt) = store.record_conversation_start(session, agent, now)? else {
            continue;
        };
        let request = format!(
            "{}{session}:{agent}:{attempt}",
            loopflow_execution::ops::recovery::RECOVER_REQUEST
        );
        match start(&conversation, request) {
            Ok(()) => {
                store.record_start_failure(session, None)?;
                tracing::info!(%session, task = %conversation.task, exit = ?conversation.exit_code, attempt, "Task conversation started")
            }
            // A client can claim the Session between selection and the launch lock.
            Err(error) if loopflow_execution::ops::session::is_take_over_required(&error) => {
                continue
            }
            Err(error) if super::reader_floor_unmet(&error) => return Err(error),
            Err(error) => {
                let failure = format!("{error:#}");
                store.record_start_failure(session, Some(&failure))?;
                tracing::warn!(%session, task = %conversation.task, attempt, error = %failure, "Task conversation did not start")
            }
        }
    }
    Ok(wake)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use std::time::{Duration, SystemTime};

    use super::{recover_conversations, HeldConversation, Watcher};
    use loopflow_execution::process::attachment;
    use loopflow_model::id::{AgentProcessId, LfSessionId, TerminalId, WorkId};
    use loopflow_storage::sqlite::session_recovery::HeldTaskConversation;
    use loopflow_storage::sqlite::SqliteStore;
    use loopflow_test_support::TestRepo;
    use rusqlite::params;

    #[tokio::test]
    async fn recovery_follows_store_commits_and_deadlines_until_cancelled() {
        use super::{wait_for_pass, StoreRevisions};
        let base = loopflow_model::revisions::Revisions::default().to_store_revisions();
        let stop = tokio_util::sync::CancellationToken::new();
        let (tx, mut rx) = tokio::sync::watch::channel(Some(base));
        let seen = Some(base.state());
        tx.send_replace(Some(StoreRevisions { history: 1, ..base }));
        let pending = wait_for_pass(&mut rx, seen, super::UNREAD, &stop);
        assert!(tokio::time::timeout(Duration::from_millis(10), pending)
            .await
            .is_err());
        assert!(wait_for_pass(&mut rx, seen, Duration::ZERO, &stop).await);
        for next in [
            Some(StoreRevisions {
                planning: 1,
                ..base
            }),
            Some(StoreRevisions {
                sessions: 1,
                ..base
            }),
            Some(StoreRevisions {
                task_updates: 1,
                ..base
            }),
            None,
        ] {
            tx.send_replace(next);
            assert!(tokio::time::timeout(
                Duration::from_secs(1),
                wait_for_pass(&mut rx, seen, super::UNREAD, &stop)
            )
            .await
            .unwrap());
        }
        stop.cancel();
        assert!(!wait_for_pass(&mut rx, None, super::UNREAD, &stop).await);
    }

    const NOW: i64 = 1_800_000_000;

    #[test]
    fn retirement_marks_the_resident_agent_not_a_same_second_chat_start() {
        let mut held = HeldTaskConversation {
            session: LfSessionId::from("session_held"),
            task: WorkId::new(),
            terminal: TerminalId::new(),
            agent: AgentProcessId::new(),
            child: (42, NOW),
            started_at: NOW,
            open: true,
            auto_on_at: None,
            idle: false,
        };
        let manual = HeldConversation::observe(&held, None);
        held.open = false;
        let closed = HeldConversation::observe(&held, Some(&manual));
        assert!(closed.retire);
        held.idle = true;
        assert!(HeldConversation::observe(&held, Some(&closed)).retire);
        held.open = true;
        assert!(!HeldConversation::observe(&held, Some(&closed)).retire);

        held.auto_on_at = Some(NOW);
        let automatic = HeldConversation::observe(&held, Some(&manual));
        assert!(
            automatic.retire,
            "an observed transition can be same-second"
        );
        held.agent = AgentProcessId::new();
        assert!(!HeldConversation::observe(&held, Some(&automatic)).retire);
        assert!(!HeldConversation::observe(&held, Some(&manual)).retire);
        assert!(!HeldConversation::observe(&held, None).retire);
        held.started_at = NOW - 1;
        assert!(HeldConversation::observe(&held, None).retire);
    }

    /// A Task claimed here with a checkout and its conversation, whose agent
    /// is running as this test process.
    struct Fixture {
        home: tempfile::TempDir,
        repo: TestRepo,
        store: SqliteStore,
        task: WorkId,
        session: LfSessionId,
        agent: AgentProcessId,
    }

    fn fixture() -> Fixture {
        let home = tempfile::tempdir_in("/tmp").unwrap();
        let store =
            loopflow_execution::store::opening::open_ephemeral(&home.path().join("loopflow.db"))
                .unwrap();
        let repo = TestRepo::new();
        let checkout = repo.path().to_string_lossy().into_owned();
        let task = WorkId::new();
        store
            .create_task(&loopflow_storage::work::task::NewTask {
                parent_task_id: None,
                repository_id: loopflow_execution::repository::location::ensure_repository(
                    &store, &checkout,
                )
                .unwrap(),
                id: task.clone(),
                project_id: None,
                title: "Recover".into(),
                description: String::new(),
                due_date: None,
            })
            .unwrap();
        loopflow_execution::store::ownership::claim_task(&store, &task).unwrap();
        store.set_work_attended(&task, true, None).unwrap();
        let session = store
            .test_session(
                "session_recovered",
                &loopflow_execution::session_record::new_artifact_key(),
            )
            .id;
        let captured = store.session(session.as_str()).unwrap().unwrap().captured;
        loopflow_execution::store::sessions::bind_session(
            &store,
            session.as_str(),
            captured,
            &task,
        )
        .unwrap();
        let launcher = store.test_lf_process();
        let claim = attachment::claim_session_attachment(&store, session.as_str(), None, &launcher)
            .unwrap();
        {
            let conn = store.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO workspaces(work_id,path,repo_id) VALUES(?1,?2,(SELECT repository_id FROM tasks WHERE id=?1))",
                params![task.as_str(), checkout],
            )
            .unwrap();
            conn.execute(
                "UPDATE agent_sessions SET interactive=1,cwd=?2 WHERE id=?1",
                params![session.as_str(), format!("{checkout}/")],
            )
            .unwrap();
            conn.execute(
                "INSERT OR REPLACE INTO task_primary_sessions(task_id,session_id) VALUES(?1,?2)",
                params![task.as_str(), session.as_str()],
            )
            .unwrap();
        }
        let fixture = Fixture {
            home,
            repo,
            store,
            task,
            session,
            agent: claim.agent_process_id,
        };
        let pid = std::process::id();
        fixture.agent_identity(
            pid,
            loopflow_execution::process::os_process::process_started_at(pid)
                .unwrap()
                .unwrap(),
        );
        fixture
    }

    impl Fixture {
        fn execute(&self, sql: &str, params: impl rusqlite::Params) {
            self.store
                .conn
                .lock()
                .unwrap()
                .execute(sql, params)
                .unwrap();
        }

        fn agent_identity(&self, pid: u32, started_at: i64) {
            self.execute(
                "UPDATE agent_sessions SET agent_pid=?2,agent_os_started_at=?3
                 WHERE agent_process_id=?1",
                params![self.agent, pid, started_at],
            );
        }

        /// The provider exited with `code`, as the holder's settlement records it.
        fn exited(&self, code: i32) {
            self.execute(
                "UPDATE agent_sessions SET agent_ended_at=?2,agent_exit_code=?3,agent_pid=NULL,
                     agent_os_started_at=NULL WHERE agent_process_id=?1",
                params![self.agent, NOW - 5, code],
            );
        }

        /// The requests one pass at `now` starts, with `held` Sessions skipped.
        fn pass(&self, now: i64, held: bool) -> Vec<String> {
            let started = RefCell::new(Vec::new());
            recover_conversations(
                &self.store,
                now,
                |_| held,
                |_| Ok(None),
                |conversation, request| {
                    assert_eq!(conversation.session, self.session);
                    started.borrow_mut().push(request);
                    Ok(())
                },
            )
            .unwrap();
            started.into_inner()
        }

        fn failure(&self) -> Option<String> {
            self.store
                .conn
                .lock()
                .unwrap()
                .query_row(
                    "SELECT start_failure FROM agent_sessions WHERE id=?1",
                    [self.session.as_str()],
                    |row| row.get(0),
                )
                .unwrap()
        }

        fn attempts(&self) -> (u32, Option<i64>) {
            self.store
                .conn
                .lock()
                .unwrap()
                .query_row(
                    "SELECT starts_since_turn,last_started_at FROM agent_sessions WHERE id=?1",
                    [self.session.as_str()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap()
        }
    }

    #[test]
    fn a_killed_task_conversation_starts_again_once_per_backoff() {
        let fixture = fixture();
        assert!(
            fixture.pass(NOW, false).is_empty(),
            "a live agent is left alone"
        );
        fixture.exited(137);
        let first = format!("recover:{}:{}:1", fixture.session, fixture.agent);
        assert_eq!(fixture.pass(NOW, false), [first]);
        assert_eq!(fixture.attempts(), (1, Some(NOW)));
        // The start is in flight: the next change starts nothing, and the
        // watcher reads again when the backoff comes due.
        let wake = recover_conversations(
            &fixture.store,
            NOW + 30,
            |_| false,
            |_| Ok(None),
            |_, _| Ok(()),
        );
        assert_eq!(wake.unwrap(), Some(NOW + 60));
        // Still down a minute later: started again, as a new request.
        assert_eq!(
            fixture.pass(NOW + 60, false),
            [format!("recover:{}:{}:2", fixture.session, fixture.agent)]
        );
    }

    #[test]
    fn a_floor_change_during_recovery_is_not_a_session_start_failure() {
        let fixture = fixture();
        fixture.exited(137);
        let error = recover_conversations(
            &fixture.store,
            NOW,
            |_| false,
            |_| Ok(None),
            |_, _| {
                fixture.execute(
                    "INSERT INTO schema_migrations(version,applied_at,reader_floor)
                     VALUES ('future',unixepoch(),'future')",
                    [],
                );
                Ok(fixture.store.check_reader_floor()?)
            },
        )
        .unwrap_err();
        assert!(crate::server::reader_floor_unmet(&error), "{error:#}");
        assert_eq!(fixture.failure(), None);
    }

    #[test]
    fn a_missing_login_waits_without_spending_starts_and_recovers_after_sign_in() {
        let fixture = fixture();
        fixture.exited(137);
        let reason = "Waiting for a harness: codex has no usable login";
        for pass in 0..8 {
            let wake = recover_conversations(
                &fixture.store,
                NOW + pass * 3600,
                |_| false,
                |_| Ok(Some(reason.into())),
                |_, _| panic!("a missing login must not start a terminal"),
            )
            .unwrap();
            assert_eq!(wake, None);
            assert_eq!(fixture.attempts(), (0, None));
            assert_eq!(fixture.failure().as_deref(), Some(reason));
        }
        assert_eq!(fixture.pass(NOW + 8 * 3600, false).len(), 1);
        assert_eq!(fixture.attempts().0, 1);
        assert_eq!(fixture.failure(), None);
    }

    #[test]
    fn a_quit_task_conversation_stays_quit() {
        for code in [0, 130] {
            let fixture = fixture();
            fixture.exited(code);
            assert!(fixture.pass(NOW, false).is_empty(), "exit {code}");
            assert_eq!(fixture.attempts(), (0, None));
        }
    }

    #[test]
    fn idle_shutdown_keeps_open_work_dormant_until_a_new_attachment() {
        let fixture = fixture();
        fixture.execute(
            "INSERT INTO work_local(work_id,open_at) VALUES(?1,?2)
             ON CONFLICT(work_id) DO UPDATE SET open_at=excluded.open_at",
            params![fixture.task.as_str(), NOW - 600],
        );
        let terminal = loopflow_model::id::TerminalId::new();
        fixture.store.create_terminal(&terminal, "test").unwrap();
        fixture.execute(
            "UPDATE agent_sessions SET held_terminal_id=?2 WHERE id=?1",
            params![fixture.session, terminal],
        );
        let claim = fixture
            .store
            .session_attachment(&fixture.session)
            .unwrap()
            .unwrap();
        fixture
            .store
            .begin_session_transfer(&fixture.session, Some(&claim))
            .unwrap()
            .finish_idle(&terminal)
            .unwrap();

        assert!(fixture.pass(NOW, false).is_empty());
        assert_eq!(fixture.attempts(), (0, None));
        assert!(!fixture.store.terminal_running(&terminal).unwrap());
        let conn = fixture.store.conn.lock().unwrap();
        let (open, dormant): (bool, bool) = conn.query_row(
            "SELECT w.open_at IS NOT NULL,
                s.completed_at IS NULL AND s.agent_ended_at=s.idle_stopped_at AND s.agent_exit_code IS NULL
             FROM agent_sessions s JOIN work_local w ON w.work_id=s.task_id WHERE s.id=?1",
            [&fixture.session], |row| Ok((row.get(0)?, row.get(1)?)),
        ).unwrap();
        assert!(open && dormant);
        drop(conn);

        let previous = fixture.store.session_attachment(&fixture.session).unwrap();
        let next = attachment::claim_session_attachment(
            &fixture.store,
            &fixture.session,
            previous.as_ref(),
            &fixture.store.test_lf_process(),
        )
        .unwrap();
        assert_ne!(next.agent_process_id, fixture.agent);
        assert!(fixture.store.task_conversations_here().unwrap()[0]
            .idle_stopped_at
            .is_none());
    }

    #[test]
    fn recovery_leaves_a_live_unshared_task_conversation_alone() {
        let fixture = fixture();
        assert!(fixture.pass(NOW, false).is_empty());
        assert_eq!(fixture.attempts(), (0, None));
        assert_eq!(fixture.failure(), None);
    }

    #[test]
    fn an_agent_gone_with_no_recorded_end_counts_as_died() {
        let fixture = fixture();
        // A reboot or a dead holder: the row is unfinished and its process gone.
        fixture.agent_identity(std::process::id(), 1);
        assert_eq!(fixture.pass(NOW, false).len(), 1);
    }

    #[test]
    fn a_conversation_with_a_terminal_is_not_started_or_counted() {
        let fixture = fixture();
        fixture.exited(1);
        assert!(fixture.pass(NOW, true).is_empty());
        assert_eq!(fixture.attempts(), (0, None));
        // Its terminal is ending: the watcher reads again soon.
        let wake =
            recover_conversations(&fixture.store, NOW, |_| true, |_| Ok(None), |_, _| Ok(()))
                .unwrap();
        assert_eq!(wake, Some(NOW + 1));
    }

    #[test]
    fn a_closed_task_or_a_conversation_out_of_starts_is_not_started() {
        let out_of_starts = fixture();
        out_of_starts.exited(137);
        out_of_starts.execute(
            "UPDATE agent_sessions SET starts_since_turn=5,last_started_at=?2 WHERE id=?1",
            params![out_of_starts.session.as_str(), NOW - 3600],
        );
        assert!(out_of_starts.pass(NOW, false).is_empty(), "gave up after 5");

        let abandoned = fixture();
        abandoned.exited(137);
        abandoned.execute(
            "UPDATE tasks SET abandoned_at=?2 WHERE id=?1",
            params![abandoned.task.as_str(), NOW - 60],
        );
        assert!(abandoned.pass(NOW, false).is_empty(), "abandoned");
    }

    #[test]
    fn recovery_leaves_a_prepared_task_conversation_unopened() {
        let fixture = fixture();
        fixture.execute(
            "UPDATE agent_sessions SET agent_process_id=NULL,agent_pid=NULL,agent_os_started_at=NULL
             WHERE id=?1",
            [fixture.session.as_str()],
        );
        let wake = recover_conversations(
            &fixture.store,
            NOW,
            |_| false,
            |_| panic!("opening a prepared conversation is up to its caller"),
            |_, _| panic!("recovery must not start a provider"),
        )
        .unwrap();
        assert_eq!(wake, None);
        assert_eq!((fixture.attempts(), fixture.failure()), ((0, None), None));
    }

    #[test]
    fn a_persons_start_counts_the_passs_starts_from_zero() {
        let fixture = fixture();
        fixture.exited(137);
        fixture.execute(
            "UPDATE agent_sessions SET starts_since_turn=4,last_started_at=?2,
                start_failure='no PTY left' WHERE id=?1",
            params![fixture.session.as_str(), NOW - 3600],
        );
        // `lf resume` by a person; the pass's own resume carries its request.
        let record = |request: Option<&str>| {
            loopflow_execution::ops::recovery::record_start(
                &fixture.store,
                &fixture.session,
                request,
                NOW,
            )
            .unwrap()
        };
        record(Some(&format!(
            "recover:{}:{}:4",
            fixture.session, fixture.agent
        )));
        assert_eq!(
            fixture.attempts().0,
            4,
            "the pass's start is not a person's"
        );
        record(None);
        assert_eq!(fixture.failure(), None);
        // While the person's start comes up, the pass does not race it.
        assert!(fixture.pass(NOW + 1, false).is_empty());
        // It died: the pass starts it as attempt 1, not out of starts.
        assert_eq!(
            fixture.pass(NOW + 60, false),
            [format!("recover:{}:{}:1", fixture.session, fixture.agent)]
        );
    }

    /// A run's backoff wakes the watcher when it comes due, with nothing
    /// written to the store, and that reading settles though one just did.
    #[test]
    fn a_runs_backoff_wakes_the_watcher_and_settles() {
        let now = SystemTime::now();
        let watcher = Watcher {
            settled: Some(now),
            runs_due: Some(now + Duration::from_secs(5)),
            conversations_due: Some(now + Duration::from_secs(40)),
            ..Watcher::default()
        };
        assert_eq!(watcher.wait(now), Duration::from_secs(5));
        assert!(!watcher.settles(now + Duration::from_secs(4)));
        assert!(watcher.settles(now + Duration::from_secs(5)));
        assert_eq!(Watcher::default().wait(now), super::UNREAD);
    }

    #[test]
    fn a_failed_start_says_why_until_one_succeeds() {
        let fixture = fixture();
        fixture.exited(137);
        recover_conversations(
            &fixture.store,
            NOW,
            |_| false,
            |_| Ok(None),
            |_, _| Err(anyhow::anyhow!("no PTY left")),
        )
        .unwrap();
        assert_eq!(fixture.failure().as_deref(), Some("no PTY left"));
        assert_eq!(fixture.attempts(), (1, Some(NOW)), "a failure is a start");
        assert_eq!(fixture.pass(NOW + 60, false).len(), 1);
        assert_eq!(fixture.failure(), None);
    }

    #[test]
    fn a_dead_task_conversation_in_another_directory_restarts_in_its_own_directory() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let fixture = fixture();
        let _home = loopflow_execution::config::environment::EnvVarGuard::set(
            "LF_HOME",
            fixture.home.path().to_str().unwrap(),
        );
        let shared = std::sync::Arc::new(loopflow_execution::store::Store {
            sqlite: fixture.store.clone(),
        });
        let admit = |session: &LfSessionId| -> anyhow::Result<_> {
            let record = fixture.store.session(session)?.unwrap();
            loopflow_execution::runtime::block_on(
                loopflow_execution::ops::session::primary::admit_workspace(&shared, record),
            )
        };
        let session_dir = fixture
            .repo
            .create_named_worktree("research")
            .canonicalize()
            .unwrap();
        assert_ne!(session_dir, fixture.repo.path().canonicalize().unwrap());
        fixture.execute(
            "UPDATE agent_sessions SET cwd=?2 WHERE id=?1",
            params![fixture.session.as_str(), session_dir.to_str().unwrap()],
        );
        fixture.exited(137);

        let started_cwds = RefCell::new(Vec::new());
        recover_conversations(
            &fixture.store,
            NOW,
            |_| false,
            |_| Ok(None),
            |conversation, request| {
                assert_eq!(conversation.session, fixture.session);
                assert_eq!(
                    request,
                    format!("recover:{}:{}:1", fixture.session, fixture.agent)
                );
                started_cwds
                    .borrow_mut()
                    .push(admit(&conversation.session)?.cwd);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(started_cwds.into_inner(), [session_dir]);

        // The server relocates a missing checkout before opening the provider.
        let retired = fixture.repo.path().join("retired");
        fixture.execute(
            "UPDATE agent_sessions SET cwd=?2 WHERE id=?1",
            params![fixture.session.as_str(), retired.to_str().unwrap()],
        );
        assert_eq!(
            admit(&fixture.session).unwrap().cwd,
            fixture.repo.path().canonicalize().unwrap()
        );

        // Without a local checkout row for the Task, recovery leaves it down.
        fixture.execute(
            "DELETE FROM workspaces WHERE work_id=?1",
            [fixture.task.as_str()],
        );
        assert!(fixture.pass(NOW + 60, false).is_empty());
    }
}
