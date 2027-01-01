//! Steers and Task updates for idle conversations, pushed by the
//! Machine server. The store records which conversations are idle. Each
//! launcher selects its endpoint in `loopflow_execution::steer::idle_conversations`.
//! When a steer is saved or the `task_updates` revision moves, one watcher checks
//! for direction, breakpoint reviews and conductor notices that can wake a
//! conversation. Passive updates ride along or wait for the next boundary.
//! A server restart forgets nothing. No process or
//! clock per Session: Claude takes the message in its cross-session inbox,
//! Codex as a turn its app-server starts, OpenCode and Pi as a turn their
//! plugin or extension starts, and Antigravity through its shared server
//! or a replacement child in the same terminal. A cold, large held thread can
//! take its next turn in a replacement child on any harness.
//! A conversation the server cannot reach hears it at its next boundary.
//!
//! Step lines are no wake: on the same readings the watcher sends each open
//! work session whose harness logs them the runs it witnessed, and writes
//! the newest line to the step file of each whose harness shows it live,
//! busy or idle, and claims, records and starts nothing.
//!
//! A steer can start a stopped interactive Session in a held terminal, once
//! per steer. Task direction starts the primary conversation only for a
//! watched manual Task with no live Run. An explicit Session steer or child
//! conductor notice can wake a dormant conversation anytime.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::{anyhow, Context, Result};
use serde_json::json;

use loopflow_execution::harness::{step_lines, StepDisplay};
use loopflow_execution::steer::{self, IdleConversation, Inbox, Reach};
use loopflow_execution::transport::registry::Registry;
use loopflow_model::id::{AgentProcessId, LfSessionId};
use loopflow_storage::sqlite::SqliteStore;

/// How long the watcher waits for a store change before reading the revision
/// anyway: the change signal can miss a checkpoint or a Machine's sleep.
pub(super) const UNSIGNALLED: Duration = Duration::from_secs(60);
const SEND_DEADLINE: Duration = Duration::from_secs(2);
/// A provider's turn start loads nothing new; it answers once the turn exists.
const TURN_START_DEADLINE: Duration = Duration::from_secs(15);

/// The last store revisions checked by the recovery/wake watcher.
pub(super) struct Watcher {
    /// Where step files are kept.
    home: PathBuf,
    seen: Option<(i64, i64)>,
    last_wake_pass: Option<SystemTime>,
    posted: HashMap<AgentProcessId, PostedSteps>,
}

impl Watcher {
    pub(super) fn new(home: PathBuf) -> Self {
        Self {
            home,
            seen: None,
            last_wake_pass: None,
            posted: HashMap::new(),
        }
    }

    /// The first reading and changes wake conversations. The periodic reading
    /// covers missed revisions and endpoints that became reachable during launch.
    pub(super) fn read(&mut self, store: &SqliteStore, terminals: Option<&Registry>) -> Result<()> {
        let revision = match store.wake_revisions() {
            Ok(revision) => revision,
            Err(error) => {
                tracing::warn!(%error, "steer and Task update revisions unread");
                return Ok(());
            }
        };
        let moved = self.seen != Some(revision);
        let now = SystemTime::now();
        let periodic = self.last_wake_pass.is_none_or(|last| {
            !now.duration_since(last)
                .is_ok_and(|elapsed| elapsed < UNSIGNALLED)
        });
        if !moved && !periodic {
            return Ok(());
        }
        let tasks_changed = self.seen.is_none_or(|seen| seen.0 != revision.0);
        self.seen = Some(revision);
        if let Some(terminals) = terminals {
            if tasks_changed || periodic {
                if let Err(error) = loopflow_execution::harness::task_updates::write_dormant(store)
                {
                    tracing::warn!(%error, "dormant Session notices unwritten");
                }
            }
            let mut agents = loopflow_execution::agent::MachineAgents::default();
            start_stopped(
                store,
                |session| {
                    loopflow_execution::ops::recovery::launch_failure(store, session, &mut agents)
                },
                |session, request| hold(terminals, session, request),
            )?;
        }
        self.last_wake_pass = Some(now);
        post_steps(store, &self.home, &mut self.posted);
        wake_idle(store, None, terminals)
    }
}

enum PostedSteps {
    Log(Vec<String>),
    Latest(String),
}

/// Replay witnessed runs after a restart. Logs drop keys they already hold.
/// Only remember successful deliveries so an unreachable socket gets another try.
fn post_steps(store: &SqliteStore, home: &Path, posted: &mut HashMap<AgentProcessId, PostedSteps>) {
    let conversations = match steer::step_conversations(store) {
        Ok(conversations) => conversations,
        Err(error) => {
            tracing::warn!(%error, "step conversations unread");
            return;
        }
    };
    posted.retain(|agent, _| {
        conversations
            .iter()
            .any(|conversation| &conversation.adapter.agent_process_id == agent)
    });
    remove_closed_step_files(home, &conversations);
    let mut tasks = HashMap::new();
    for conversation in conversations {
        let runs = match tasks
            .entry(conversation.task.clone())
            .or_insert_with(|| step_lines::task_runs(store, &conversation.task))
        {
            Ok(runs) => runs,
            Err(error) => {
                tracing::warn!(task = %conversation.task, %error, "Task steps unread");
                continue;
            }
        };
        let mut visible = runs
            .iter()
            .filter(|run| run.visible_to(conversation.started_at))
            .flat_map(|run| &run.lines);
        let agent = &conversation.adapter.agent_process_id;
        let result = match &conversation.display {
            StepDisplay::Log(socket) => {
                if let Some(PostedSteps::Log(keys)) = posted.get(agent) {
                    if keys.iter().eq(visible.clone().map(|line| &line.key)) {
                        continue;
                    }
                }
                let lines: Vec<_> = visible.collect();
                if lines.is_empty() {
                    continue;
                }
                post(socket, &conversation.thread, &lines).map(|()| {
                    PostedSteps::Log(lines.into_iter().map(|line| line.key.clone()).collect())
                })
            }
            StepDisplay::Latest => {
                let Some(newest) = visible.next_back() else {
                    continue;
                };
                if matches!(posted.get(agent), Some(PostedSteps::Latest(text)) if text == &newest.text)
                {
                    continue;
                }
                write_latest(home, agent, &newest.text)
                    .map(|()| PostedSteps::Latest(newest.text.clone()))
            }
            StepDisplay::None => continue,
        };
        match result {
            Ok(shown) => {
                posted.insert(agent.clone(), shown);
            }
            Err(error) => {
                tracing::warn!(session = %conversation.adapter.session, error = %format!("{error:#}"), "step lines not shown; the next pass sends them again");
            }
        }
    }
}

/// Remove the step file of every conversation no longer open, including the
/// ones a stopped server left behind.
fn remove_closed_step_files(home: &Path, conversations: &[steer::StepConversation]) {
    let Ok(files) = std::fs::read_dir(step_lines::directory(home)) else {
        return;
    };
    for file in files.flatten() {
        let name = file.file_name();
        let open = conversations
            .iter()
            .any(|conversation| conversation.adapter.agent_process_id.as_str() == name);
        if !open {
            let _ = std::fs::remove_file(file.path());
        }
    }
}

/// Rename into place so the status line never reads half a line.
fn write_latest(home: &Path, agent: &AgentProcessId, text: &str) -> Result<()> {
    let directory = step_lines::directory(home);
    std::fs::create_dir_all(&directory)?;
    let mut file = tempfile::NamedTempFile::new_in(&directory)?;
    file.write_all(text.as_bytes())?;
    file.persist(step_lines::file(home, agent))?;
    Ok(())
}

fn post(socket: &Path, thread: &str, lines: &[&step_lines::StepLine]) -> Result<()> {
    let mut socket = open_socket(socket)?;
    socket.write_all(format!("{}\n", json!({"thread":thread,"steps":lines})).as_bytes())?;
    socket.shutdown(std::net::Shutdown::Write)?;
    let mut answer = String::new();
    socket
        .read_to_string(&mut answer)
        .context("the conversation did not answer the step lines")?;
    anyhow::ensure!(
        answer.trim() == "posted",
        "the conversation refused the step lines"
    );
    Ok(())
}

/// Start each stopped Session eligible for a steer since the last reading.
/// The start request is the first qualifying steer. A Session whose harness
/// cannot start here is not spawned; that,
/// or a start that fails, is recorded as its `start_failure`, and its steers
/// wait, unread, for its next start. A later steer tries again.
fn start_stopped(
    store: &SqliteStore,
    mut readiness: impl FnMut(&LfSessionId) -> Result<Option<String>>,
    mut start: impl FnMut(&LfSessionId, String) -> Result<()>,
) -> Result<()> {
    store.check_reader_floor()?;
    let wakes = match loopflow_execution::steer::sessions_to_start(store) {
        Ok(wakes) => wakes,
        Err(error) => {
            tracing::warn!(%error, "steers unread for stopped Sessions");
            return Ok(());
        }
    };
    for wake in wakes {
        let session = LfSessionId::from(wake.session.as_str());
        let ready = match readiness(&session) {
            Ok(ready) => ready,
            Err(error) if super::reader_floor_unmet(&error) => return Err(error),
            Err(error) => {
                // An unreadable harness check does not cost the steer its start.
                tracing::warn!(%session, error = %format!("{error:#}"), "could not check this Session’s harness");
                None
            }
        };
        let failure = match ready {
            Some(failure) => Some(failure),
            None => match start(&session, wake.steer.clone()) {
                Ok(()) => None,
                // A client can claim the Session between selection and the launch lock.
                Err(error) if loopflow_execution::ops::session::is_take_over_required(&error) => {
                    continue
                }
                Err(error) if super::reader_floor_unmet(&error) => return Err(error),
                Err(error) => Some(format!("{error:#}")),
            },
        };
        if let Some(failure) = &failure {
            tracing::warn!(%session, steer = wake.steer, %failure, "stopped Session not started; its steers wait for its next start");
        }
        if let Err(error) = store.record_start_failure(&session, failure.as_deref()) {
            tracing::warn!(%session, %error, "start failure unrecorded");
        }
    }
    Ok(())
}

/// `session.open`'s held start, unless a held terminal already runs it.
fn hold(terminals: &Registry, session: &LfSessionId, request: String) -> Result<()> {
    super::session_runtime::start(
        terminals,
        super::session_runtime::Start::new(session.clone(), request),
        &|_| {},
    )?;
    Ok(())
}

pub(super) fn wake_idle(
    store: &SqliteStore,
    session: Option<&str>,
    terminals: Option<&Registry>,
) -> Result<()> {
    store.check_reader_floor()?;
    for conversation in steer::idle_conversations(store, session)? {
        if let Err(error) = wake(store, &conversation, terminals) {
            if super::reader_floor_unmet(&error) {
                return Err(error);
            }
            tracing::warn!(session = %conversation.adapter.session, error = %format!("{error:#}"), "idle conversation not woken; its steers wait for its next boundary");
        }
    }
    Ok(())
}

/// Deliver pending steers in place or as a held replacement's opening turn.
fn wake(
    store: &SqliteStore,
    conversation: &IdleConversation,
    terminals: Option<&Registry>,
) -> Result<()> {
    let IdleConversation {
        adapter,
        thread,
        reach,
        cwd,
        held_terminal,
        chat,
        ..
    } = conversation;
    let session = &adapter.session;
    loopflow_execution::harness::task_updates::write(store, session)?;
    if !store.has_steers_to_wake(session, *chat)? {
        return Ok(());
    }

    let _launch = loopflow_execution::ops::session::lock_session_process(session)?;
    if store.pending_session_move(session)?.is_some() {
        return Ok(());
    }
    if let (Some(terminals), Some(terminal)) = (terminals, held_terminal) {
        if super::session_runtime::wake(store, conversation, terminals, terminal)? {
            return Ok(());
        }
    }
    // Connect before claiming, so an unreachable conversation keeps its
    // news for its next boundary.
    let (thread, reach) = match (reach, thread.as_deref()) {
        (Reach::Terminal(_), _) => return Ok(()),
        (Reach::AntigravityServer, Some(thread)) => {
            return loopflow_execution::harness::antigravity::server::wake(
                store,
                conversation,
                thread,
                terminals.map(Registry::terminal_environment),
                TURN_START_DEADLINE,
            )
            .inspect_err(|error| {
                if super::reader_floor_unmet(error) {
                    return;
                }
                if let Err(error) = store.record_wake_failure(adapter, &format!("{error:#}")) {
                    tracing::warn!(%session, %error, "Antigravity wake failure unrecorded");
                }
            });
        }
        (Reach::AntigravityChat(socket), _) => {
            let mut stream = open_socket(socket)?;
            stream.shutdown(std::net::Shutdown::Write)?;
            return read_turn_start(&mut stream, &["started", "cycling"]);
        }
        (Reach::Inbox(Inbox::Claude(key)), Some(thread)) => {
            let Some((socket, token)) = open_inbox(key, thread)? else {
                return Ok(());
            };
            (thread, Connection::Claude(socket, token))
        }
        (Reach::Inbox(Inbox::Socket(socket)), Some(thread)) => {
            (thread, Connection::Socket(open_socket(socket)?))
        }
        (Reach::Codex(endpoint), Some(thread)) => (thread, Connection::Codex(endpoint)),
        (_, None) => return Ok(()),
    };
    let steers = if *chat {
        steer::claim_chat_wake(store, cwd, adapter, Some(thread))?
    } else {
        steer::claim_work_session_wake(store, adapter, thread)?
    };
    let Some(steers) = steers else { return Ok(()) };
    match reach {
        Connection::Claude(mut socket, token) => {
            send_inbox(&mut socket, &token, thread, &steers.text)?
        }
        Connection::Codex(endpoint) => start_codex_turn(endpoint, thread, &steers.text)?,
        Connection::Socket(mut socket) => start_extension_turn(&mut socket, thread, &steers.text)?,
    }
    store.record_woken(adapter)?;
    steer::delivered(store, session, &steers);
    Ok(())
}

enum Connection<'a> {
    Claude(UnixStream, String),
    Codex(&'a Path),
    Socket(UnixStream),
}

/// The socket an OpenCode plugin, Pi extension, or Antigravity chat parent
/// listens on.
fn open_socket(socket: &Path) -> Result<UnixStream> {
    let stream = UnixStream::connect(socket)
        .with_context(|| format!("wake socket {} unreachable", socket.display()))?;
    stream.set_write_timeout(Some(SEND_DEADLINE))?;
    stream.set_read_timeout(Some(TURN_START_DEADLINE))?;
    Ok(stream)
}

/// One JSON line naming the conversation and the message, then this side
/// closes. The plugin or extension asks its provider for a turn and answers
/// `started` once the provider took the message; a turn already running
/// queues it as a steer.
fn start_extension_turn(socket: &mut UnixStream, thread: &str, text: &str) -> Result<()> {
    socket.write_all(format!("{}\n", json!({"thread":thread,"text":text})).as_bytes())?;
    socket.shutdown(std::net::Shutdown::Write)?;
    read_turn_start(socket, &["started"])
}

fn read_turn_start(socket: &mut UnixStream, accepted: &[&str]) -> Result<()> {
    let mut answer = String::new();
    socket
        .read_to_string(&mut answer)
        .context("the provider did not answer the turn start")?;
    anyhow::ensure!(
        accepted.contains(&answer.trim()),
        "the provider did not start a turn"
    );
    Ok(())
}

/// Claude's inbox socket and key for `thread`, from the key it publishes
/// beside its session record, `<config>/sessions/<pid>.<sha256 of socket>.key`;
/// `<pid>.json` names the socket. `None` once that Claude exited or moved to
/// another conversation, whose own boundary records it. Its `status` is not
/// read: a Stop hook can run before it says `idle`.
fn open_inbox(key: &Path, thread: &str) -> Result<Option<(UnixStream, String)>> {
    let pid = key
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.split('.').next())
        .ok_or_else(|| anyhow!("Claude inbox key {} names no process", key.display()))?;
    let record = key.with_file_name(format!("{pid}.json"));
    let record: serde_json::Value = match std::fs::read(&record) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .with_context(|| format!("Claude session record {} unreadable", record.display()))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if record["sessionId"].as_str() != Some(thread) {
        return Ok(None);
    }
    let socket = record["messagingSocketPath"]
        .as_str()
        .ok_or_else(|| anyhow!("Claude session record {pid}.json names no inbox"))?;
    let token = std::fs::read_to_string(key)
        .with_context(|| format!("Claude inbox key {} unreadable", key.display()))?;
    let socket = UnixStream::connect(socket)
        .with_context(|| format!("Claude inbox {socket} unreachable"))?;
    socket.set_write_timeout(Some(SEND_DEADLINE))?;
    Ok(Some((socket, token.trim().to_owned())))
}

fn start_codex_turn(endpoint: &Path, thread: &str, text: &str) -> Result<()> {
    loopflow_execution::runtime::block_on(async {
        tokio::time::timeout(
            TURN_START_DEADLINE,
            loopflow_execution::harness::codex_connection::deliver_update(endpoint, thread, text),
        )
        .await
        .map_err(|_| anyhow!("Codex turn start timed out"))?
    })
}

/// Claude's own peer envelope, so its transcript attributes the message to
/// lf instead of rendering it as something the person typed. `next` runs it
/// as the conversation's next turn.
fn send_inbox(socket: &mut UnixStream, token: &str, thread: &str, text: &str) -> Result<()> {
    let content = format!(
        "<cross-session-message from=\"loopflow\" from-name=\"Loopflow\">\n{}\n</cross-session-message>",
        text.trim_end()
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    );
    let bytes = format!(
        "{}\n{}\n",
        json!({"type":"auth","token":token}),
        json!({"type":"user","session_id":thread,"uuid":uuid::Uuid::new_v4().to_string(),
            "priority":"next","from":"loopflow","message":{"role":"user","content":content}})
    );
    // No acknowledgement exists on this connection: a write is not
    // consumption, and the dispatched receipt is never replayed.
    socket.write_all(bytes.as_bytes())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use loopflow_execution::engine::steer::SteerDeliveryContext;
    use loopflow_execution::process::attachment;
    use loopflow_harness::HarnessKind;

    use super::{start_stopped, wake_idle, Registry, Watcher};
    use crate::server::wire::{BoundaryMoment, SessionBoundary};
    use loopflow_execution::context_block::ContextDelivery;
    use loopflow_execution::harness::step_lines;
    use loopflow_execution::steer::{self, Inbox, NativeBoundary, SteerAdapter};
    use loopflow_execution::terminal_holder::{with_test_holder, TEST_BUILD};
    use loopflow_storage::sqlite::SqliteStore;
    use std::io::Read;
    use std::os::unix::net::UnixListener;
    use std::path::{Path, PathBuf};

    struct Fixture {
        home: tempfile::TempDir,
        store: SqliteStore,
        adapter: SteerAdapter,
        task: loopflow_model::id::WorkId,
        delivery: PathBuf,
    }

    #[test]
    fn repository_steer_receipts_count_sessions_and_keep_each_reading() {
        let fixture = fixture("summary");
        let store = &fixture.store;
        let repo =
            loopflow_execution::repository::discover(&fixture.home.path().join("repo")).unwrap();
        let pid = std::process::id();
        let started = loopflow_execution::process::os_process::process_started_at(pid)
            .unwrap()
            .unwrap();
        for session in ["summary", "summary-2", "summary-3"] {
            if session != "summary" {
                store.test_session(
                    session,
                    &loopflow_execution::session_record::new_artifact_key(),
                );
                let process = store.test_lf_process();
                let claim =
                    attachment::claim_session_attachment(store, session, None, &process).unwrap();
                store
                    .record_agent_process_identity(session, &claim, pid, started)
                    .unwrap();
            }
            store
                .conn
                .lock()
                .unwrap()
                .execute(
                    "UPDATE agent_sessions SET repo=?2 WHERE id=?1",
                    rusqlite::params![session, repo.to_string()],
                )
                .unwrap();
        }
        let read = SteerDeliveryContext::Server(None);
        let saved = store
            .save_repository_steer(
                &repo,
                "Fixture",
                "Look here",
                loopflow_storage::steer::SteerDeliveryMode::Immediate,
            )
            .unwrap();
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO steer_delivered(session_id,steer_id,claimed_at,delivered_at)
             VALUES('summary',?1,unixepoch(),unixepoch())",
                [&saved.id],
            )
            .unwrap();
        let receipt = read.read(store, &saved.id).unwrap();
        assert_eq!(
            receipt.sentence,
            format!("Saved {} · 3 Sessions: 1 received it, 2 will read it after a tool call or on their next turn", saved.id)
        );
        assert_eq!(
            receipt
                .sessions
                .iter()
                .map(|reader| reader.session.as_str())
                .collect::<Vec<_>>(),
            ["summary", "summary-2", "summary-3"]
        );
        assert_eq!(
            receipt.sessions[0].sentence,
            "\"Retained\" already received it"
        );
        assert_eq!(
            receipt.sessions[2].sentence,
            "\"Retained\" will read it after a tool call or on its next turn"
        );
    }

    #[test]
    fn a_finished_batch_says_its_steer_has_no_reader() {
        let fixture = fixture("finished-batch");
        let store = &fixture.store;
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE agent_sessions SET interactive=0,completed_at=1,agent_ended_at=1
                 WHERE id='finished-batch'",
                [],
            )
            .unwrap();
        let steer = store
            .save_session_steer(
                "finished-batch",
                "Fixture",
                "Direction",
                loopflow_storage::steer::SteerDeliveryMode::Immediate,
            )
            .unwrap();
        let read = SteerDeliveryContext::Server(None);
        let receipt = read.read(store, &steer.id).unwrap();
        assert_eq!(
            receipt.sessions[0].sentence,
            "\"Retained\" is a finished batch with no reader for this steer"
        );
        let page = read.page(store, &"finished-batch".into(), 0, 8).unwrap();
        assert_eq!(page.pending, 1);
        assert_eq!(
            page.waiting.as_deref(),
            Some("is a finished batch with no reader for this steer")
        );
    }

    /// A live interactive Session bound to a Task, whose provider selected
    /// conversation `native`, and its delivery file.
    fn fixture(session: &str) -> Fixture {
        let fixture = unbound_fixture(session);
        let store = &fixture.store;
        let captured = store.session(session).unwrap().unwrap().captured;
        loopflow_execution::store::sessions::bind_session(store, session, captured, &fixture.task)
            .unwrap();
        store.set_work_attended(&fixture.task, true, None).unwrap();
        // The conversation's first boundary records what it already knows.
        loopflow_execution::harness::task_updates::write(store, session).unwrap();
        fixture
    }

    fn unbound_fixture(session: &str) -> Fixture {
        let home = tempfile::tempdir_in("/tmp").unwrap();
        let store =
            loopflow_execution::store::opening::open_ephemeral(&home.path().join("loopflow.db"))
                .unwrap();
        store.test_session(
            session,
            &loopflow_execution::session_record::new_artifact_key(),
        );
        let process = store.test_lf_process();
        let claim = attachment::claim_session_attachment(&store, session, None, &process).unwrap();
        let terminal = loopflow_model::id::TerminalId::new();
        store.create_terminal(&terminal, "work-fixture").unwrap();
        store
            .bind_session_terminal(session, &claim, &terminal)
            .unwrap();
        let pid = std::process::id();
        store
            .record_agent_process_identity(
                session,
                &claim,
                pid,
                loopflow_execution::process::os_process::process_started_at(pid)
                    .unwrap()
                    .unwrap(),
            )
            .unwrap();
        let adapter = store.reserve_steer_adapter(session, &claim).unwrap();
        store
            .with_provider_context(
                &adapter,
                "native",
                NativeBoundary::Activate { source: "startup" },
                || Ok(()),
            )
            .unwrap();
        let task = loopflow_model::id::WorkId::new();
        store
            .create_task(&loopflow_storage::work::task::NewTask {
                parent_task_id: None,
                repository_id: loopflow_execution::repository::location::ensure_repository(
                    &store, "/wake",
                )
                .unwrap(),
                id: task.clone(),
                project_id: None,
                title: "Wake".into(),
                description: String::new(),
                due_date: None,
            })
            .unwrap();
        {
            let conn = store.conn.lock().unwrap();
            conn.execute(
                "UPDATE agent_sessions SET interactive=1,provider='claude' WHERE id=?1",
                [session],
            )
            .unwrap();
            conn.execute(
                "UPDATE agent_sessions SET agent_interactive=1 WHERE agent_process_id=?1",
                [&adapter.agent_process_id],
            )
            .unwrap();
        }
        let repo = home.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE agent_sessions SET cwd=?2 WHERE id=?1",
                rusqlite::params![session, repo.to_string_lossy()],
            )
            .unwrap();
        let delivery = home.path().join("delivery.json");
        ContextDelivery {
            capture_key: None,
            identity: None,
            repository: None,
            repo,
            wave: None,
            skill_file: None,
            submitted_docs: None,
            references: Vec::new(),
            home: home.path().to_owned(),
        }
        .save(&delivery)
        .unwrap();
        Fixture {
            home,
            store,
            adapter,
            task,
            delivery,
        }
    }

    impl Fixture {
        fn raise_floor(&self) {
            self.store
                .conn
                .lock()
                .unwrap()
                .execute(
                    "INSERT INTO schema_migrations(version,applied_at,reader_floor)
                 VALUES ('future',unixepoch(),'future')",
                    [],
                )
                .unwrap();
        }

        fn after_turn(&self) {
            // Even an inbox wake takes the Session launch lock under LF_HOME.
            let _home = pin_lf_home(self.home.path());
            wake_idle(&self.store, Some(&self.adapter.session), None).unwrap();
        }

        fn use_chat(&self) {
            self.store
                .conn
                .lock()
                .unwrap()
                .execute(
                    "UPDATE agent_sessions SET held_terminal_id=NULL WHERE id=?1",
                    [&self.adapter.session],
                )
                .unwrap();
        }

        fn store_path(&self) -> PathBuf {
            self.home.path().join("loopflow.db")
        }

        /// A server's watcher keeping step files in this fixture's home.
        fn watcher(&self) -> Watcher {
            Watcher::new(self.home.path().to_owned())
        }

        /// The Task checked out at `/wake`, where its Graph runs.
        fn check_out(&self) {
            self.store
                .conn
                .lock()
                .unwrap()
                .execute(
                    "INSERT INTO workspaces(work_id,path,repo_id) VALUES(?1,'/wake',(SELECT repository_id FROM tasks WHERE id=?1))",
                    [self.task.as_str()],
                )
                .unwrap();
        }

        /// A Claude conversation whose turn ended, listening on its inbox.
        fn idle_claude(&self) -> (UnixListener, PathBuf) {
            let socket = self.home.path().join("inbox.sock");
            let listener = UnixListener::bind(&socket).unwrap();
            let inbox = self.claude(&socket);
            self.stop(&self.store, &inbox);
            (listener, inbox)
        }

        /// A Claude inbox as Claude publishes it: the session record naming
        /// `socket` for conversation `native`, and the peer key beside it.
        fn claude(&self, socket: &Path) -> PathBuf {
            let sessions = self.home.path().join("sessions");
            std::fs::create_dir_all(&sessions).unwrap();
            std::fs::write(
                sessions.join("4242.json"),
                serde_json::json!({"pid":4242,"sessionId":"native","messagingSocketPath":socket,"status":"idle"}).to_string(),
            )
            .unwrap();
            let key = sessions.join("4242.9c1d.key");
            std::fs::write(&key, "peer-key\n").unwrap();
            key
        }

        fn boundary(
            &self,
            store: &SqliteStore,
            moment: BoundaryMoment,
            callback: serde_json::Value,
            inbox: Option<Inbox>,
        ) -> Option<super::super::boundary::After> {
            super::super::boundary::answer(
                store,
                &SessionBoundary {
                    moment,
                    delivery: self.delivery.clone(),
                    adapter: Some(self.adapter.clone()),
                    callback,
                    gap: None,
                    printed: Vec::new(),
                    inbox,
                },
            )
            .unwrap()
            .1
        }

        /// The conversation's turn ends; its hook names its inbox.
        fn stop(&self, store: &SqliteStore, inbox: &Path) {
            self.boundary(
                store,
                BoundaryMoment::Stop,
                serde_json::json!({"hook_event_name":"Stop","session_id":"native"}),
                Some(Inbox::Claude(inbox.to_owned())),
            );
        }

        /// An OpenCode or Pi work session's turn ends, as its plugin or
        /// extension reports it, naming the socket it listens on.
        fn settle(&self, provider: &str, socket: &Path) {
            let thread = match provider {
                "pi" => "/pi/session.jsonl",
                _ => "native",
            };
            self.store
                .conn
                .lock()
                .unwrap()
                .execute(
                    "UPDATE agent_sessions SET provider=?1,provider_thread=?2 WHERE id=?3",
                    [provider, thread, &self.adapter.session],
                )
                .unwrap();
            let report = |moment, callback| {
                super::super::boundary::answer(
                    &self.store,
                    &SessionBoundary {
                        moment,
                        delivery: self.delivery.clone(),
                        adapter: Some(self.adapter.clone()),
                        callback,
                        gap: None,
                        printed: Vec::new(),
                        inbox: Some(Inbox::Socket(socket.to_owned())),
                    },
                )
                .unwrap();
            };
            if provider == "pi" {
                let answer = serde_json::json!({"type":"message_end","message":{"role":"assistant",
                    "content":[{"type":"text","text":"Done."}],"stopReason":"stop"}});
                report(
                    BoundaryMoment::Event,
                    serde_json::json!({"type":"agent_settled","aborted":false,"sessionFile":thread,
                        "turn":uuid::Uuid::new_v4().to_string(),"openTools":0,"pendingInput":0,
                        "events":[answer]}),
                );
                report(BoundaryMoment::Stop, serde_json::json!({}));
            } else {
                report(
                    BoundaryMoment::Stop,
                    serde_json::json!({"hook_event_name":"Stop","session_id":thread}),
                );
            }
        }

        fn check_own_direction(&self, terminals: Option<&Registry>) {
            use loopflow_model::comment::{TaskComment, TaskCommentAuthor};
            let session = &self.adapter.session;
            let store = &self.store;
            // A Task steer names the primary even when it is a Chat.
            store
                .conn
                .lock()
                .unwrap()
                .execute(
                    "INSERT INTO task_primary_sessions(task_id,session_id) VALUES(?1,?2)",
                    [self.task.as_str(), session],
                )
                .unwrap();
            let saved = store
                .append_comment(
                    &self.task,
                    &TaskComment {
                        id: uuid::Uuid::new_v4().to_string(),
                        body: "FROM_IDLE\n\n<!-- loopflow-steer:1 -->".into(),
                        author: TaskCommentAuthor::Session {
                            session_id: session.clone(),
                            requester: None,
                        },
                        created_at: Some("2026-11-11T09:00:00Z".into()),
                    },
                    None,
                    None,
                )
                .unwrap();
            assert!(saved.is_some());
            wake_idle(store, Some(session), terminals).unwrap();
            assert!(store
                .session_steers(session, 0, 8)
                .unwrap()
                .items
                .is_empty());
            assert_eq!(
                steer::idle_conversations(store, Some(session))
                    .unwrap()
                    .len(),
                1
            );
        }

        fn direction(&self, wake_at: WakeAt) -> loopflow_storage::steer::Steer {
            let store = &self.store;
            let session = self.adapter.session.as_str();
            use steer::SteerDeliveryMode::Immediate;
            match wake_at {
                WakeAt::Chat(ChatInput::Wave) => {
                    let wave = loopflow_model::id::WaveId::new();
                    loopflow_storage::test_fixture::wave(
                        store,
                        &loopflow_storage::work::wave::Wave::new(
                            wave.clone(),
                            "parent".into(),
                            "/wake".into(),
                        ),
                    );
                    store
                        .conn
                        .lock()
                        .unwrap()
                        .execute(
                            "UPDATE agent_sessions SET primary_scope='wave',wave_id=?2 WHERE id=?1",
                            rusqlite::params![session, wave],
                        )
                        .unwrap();
                    store
                        .save_wave_steer(&wave, "Fixture", "use the other table", Immediate)
                        .unwrap()
                }
                WakeAt::Chat(ChatInput::Repository) => {
                    let repo =
                        loopflow_execution::repository::discover(&self.home.path().join("repo"))
                            .unwrap();
                    store.conn.lock().unwrap().execute(
                        "UPDATE agent_sessions SET primary_scope='repository',repo=?2 WHERE id=?1",
                        rusqlite::params![session, repo.to_string()],
                    ).unwrap();
                    store
                        .save_repository_steer(&repo, "Fixture", "use the other table", Immediate)
                        .unwrap()
                }
                WakeAt::Chat(ChatInput::Task) => {
                    self.comment(store, 1, "use the other table\n\n<!-- loopflow-steer:1 -->");
                    store
                        .session_steers(session, 0, 1)
                        .unwrap()
                        .items
                        .remove(0)
                        .steer
                }
                _ => store
                    .save_session_steer(session, "Fixture author", "use the other table", Immediate)
                    .unwrap(),
            }
        }

        fn child(&self) -> loopflow_model::id::WorkId {
            self.store
                .create_task(&loopflow_storage::work::task::NewTask {
                    id: loopflow_model::id::WorkId::new(),
                    parent_task_id: Some(self.task.clone()),
                    repository_id: self.store.task(&self.task).unwrap().unwrap().repository_id,
                    project_id: None,
                    title: "Child".into(),
                    description: String::new(),
                    due_date: None,
                })
                .unwrap()
                .id
        }

        fn comment(&self, store: &SqliteStore, number: u128, body: &str) {
            store
                .append_task_comment(
                    &self.task,
                    &loopflow_model::comment::TaskComment {
                        id: uuid::Uuid::from_u128(0x00000000_0000_4000_8000_000000000000 + number)
                            .to_string(),
                        body: body.into(),
                        author: loopflow_model::comment::TaskCommentAuthor::Person {
                            name: Some("jack".into()),
                        },
                        created_at: Some("2026-11-11T09:00:00Z".into()),
                    },
                )
                .unwrap();
        }
    }

    fn received(listener: &UnixListener) -> Vec<serde_json::Value> {
        let (mut stream, _) = listener.accept().unwrap();
        let mut wire = String::new();
        stream.read_to_string(&mut wire).unwrap();
        wire.lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    /// A plugin or extension listening for the server: every message it
    /// takes, each answered as `answer`.
    fn extension(
        socket: &Path,
        answer: &'static str,
        count: usize,
    ) -> std::sync::mpsc::Receiver<serde_json::Value> {
        let listener = UnixListener::bind(socket).unwrap();
        let (taken, messages) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming().take(count) {
                let mut stream = stream.unwrap();
                let mut wire = String::new();
                stream.read_to_string(&mut wire).unwrap();
                let message: serde_json::Value = serde_json::from_str(&wire).unwrap();
                let answer = if message.get("steps").is_some() {
                    "posted\n"
                } else {
                    answer
                };
                if taken.send(message).is_err() {
                    return;
                }
                let _ = std::io::Write::write_all(&mut stream, answer.as_bytes());
            }
        });
        messages
    }

    /// A Codex app-server that answers one client's `turn/start`: the request
    /// it took.
    fn codex_app_server(endpoint: &Path) -> std::thread::JoinHandle<serde_json::Value> {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message;
        let listener = UnixListener::bind(endpoint).unwrap();
        listener.set_nonblocking(true).unwrap();
        std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(async move {
                    let listener = tokio::net::UnixListener::from_std(listener).unwrap();
                    let (stream, _) = listener.accept().await.unwrap();
                    let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
                    async fn receive(
                        socket: &mut tokio_tungstenite::WebSocketStream<tokio::net::UnixStream>,
                    ) -> serde_json::Value {
                        loop {
                            if let Message::Text(text) = socket.next().await.unwrap().unwrap() {
                                return serde_json::from_str(&text).unwrap();
                            }
                        }
                    }
                    let initialize = receive(&mut socket).await;
                    let answer = serde_json::json!({"id":initialize["id"],"result":{}});
                    socket
                        .send(Message::Text(answer.to_string().into()))
                        .await
                        .unwrap();
                    assert_eq!(receive(&mut socket).await["method"], "initialized");
                    let start = receive(&mut socket).await;
                    let answer =
                        serde_json::json!({"id":start["id"],"result":{"turn":{"id":"woken"}}});
                    socket
                        .send(Message::Text(answer.to_string().into()))
                        .await
                        .unwrap();
                    let _ = socket.next().await;
                    start
                })
        })
    }

    #[test]
    fn an_idle_opencode_or_pi_work_session_starts_a_turn_on_its_direction_once() {
        for (provider, thread) in [("opencode", "native"), ("pi", "/pi/session.jsonl")] {
            let session = format!("wake-{provider}");
            let fixture = fixture(&session);
            let socket = fixture.home.path().join("s");
            let messages = extension(&socket, "started\n", 2);
            fixture.settle(provider, &socket);
            fixture.comment(&fixture.store, 1, "use the staging bucket");
            fixture.after_turn();
            let message = messages.try_recv().expect(provider);
            assert_eq!(message["thread"], thread);
            let text = message["text"].as_str().unwrap();
            assert!(text.contains("use the staging bucket"), "{text}");
            assert_eq!(
                fixture
                    .store
                    .session_steers(&session, 0, 8)
                    .unwrap()
                    .pending,
                0
            );
            // Woken, it is in a turn: nothing more goes out until that ends.
            fixture.comment(&fixture.store, 2, "and the eu region");
            wake_idle(&fixture.store, None, None).unwrap();
            assert!(messages.try_recv().is_err(), "{provider} woken mid-turn");
            fixture.settle(provider, &socket);
            fixture.after_turn();
            let text = messages.try_recv().expect(provider)["text"].to_string();
            assert!(text.contains("and the eu region"));
            assert!(!text.contains("staging bucket"), "{text}");
        }
    }

    #[test]
    fn holder_input_racing_a_wake_keeps_the_steer_pending_without_a_start_failure() {
        held_wake(WakeRace::Draft);
    }

    #[test]
    fn a_stale_server_stops_without_ending_the_held_agent_or_claiming_its_steer() {
        held_wake(WakeRace::Upgrade);
    }

    enum WakeRace {
        Draft,
        Upgrade,
    }

    fn held_wake(race: WakeRace) {
        use loopflow_execution::terminal_holder::{client::Client, wire::Frame};
        use loopflow_execution::transport::registry::Start;
        use std::io::Write;
        use std::time::Duration;

        let fixture = fixture("waiting-agy");
        let session = &fixture.adapter.session;
        let _home = pin_lf_home(fixture.home.path());
        with_test_holder(|place| {
            let registry = Registry::open(TEST_BUILD, Default::default()).unwrap();
            let delivery = SteerDeliveryContext::Server(Some(&registry));
            let argv = vec![
                "/bin/sh".into(),
                "-c".into(),
                "stty raw -echo; printf ready; exec cat".into(),
            ];
            let terminal = registry
                .start(Start {
                    session: Some(session.as_str().into()),
                    request: "agy-wake".into(),
                    launch: loopflow_execution::terminal_holder::wire::Launch {
                        command: loopflow_execution::os_process::ProviderLaunch {
                            argv,
                            cwd: fixture.home.path().into(),
                            env: [("PATH".into(), "/usr/bin:/bin".into())].into(),
                            ..Default::default()
                        },
                        placement: None,
                    },
                    rows: 24,
                    cols: 80,
                })
                .unwrap();
            let held_child = || Client::connect(place).unwrap().list().unwrap()[0].child;
            let child = held_child();
            let store = &fixture.store;
            store
                .conn
                .lock()
                .unwrap()
                .execute(
                    "UPDATE agent_sessions SET provider='agy',provider_thread=NULL,held_terminal_id=?2,
                    agent_pid=?3,agent_os_started_at=?4 WHERE id=?1",
                    rusqlite::params![session, terminal.as_str(), child.pid, child.started_at.unwrap()],
                )
                .unwrap();
            store.record_first_boundary(&fixture.adapter).unwrap();
            fixture.check_own_direction(Some(&registry));
            fixture.comment(store, 1, "PR: https://example.test/pr/1");
            wake_idle(store, Some(session), Some(&registry)).unwrap();
            assert_eq!(held_child(), child);
            assert_eq!(store.session_steers(session, 0, 8).unwrap().pending, 1);
            let steer = store
                .save_session_steer(
                    session,
                    "Fixture author",
                    "use the other table",
                    loopflow_storage::steer::SteerDeliveryMode::Immediate,
                )
                .unwrap();

            let receipt = delivery.read(store, &steer.id).unwrap();
            assert!(receipt.sessions[0].sentence.contains("is set to wake"));

            let mut output = Client::connect(place)
                .unwrap()
                .read(terminal.as_str(), 0)
                .unwrap();
            output
                .socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();

            let mut wait_for = |expected: &[u8]| {
                let mut bytes = Vec::new();
                while !bytes.ends_with(expected) {
                    match output.frame().unwrap() {
                        Frame::Out(out) => bytes.extend(out),
                        Frame::Mode(_) => {}
                        frame => panic!("unexpected frame waiting for {expected:?}: {frame:?}"),
                    }
                }
            };
            wait_for(b"ready");
            match race {
                WakeRace::Draft => {
                    // Cat echoes the paste only once the holder has seen it, bypassing the relay.
                    let mut writer = Client::connect(place)
                        .unwrap()
                        .write(terminal.as_str())
                        .unwrap();
                    let paste = b"\x1b[200~draft";
                    writer.write_all(paste).unwrap();
                    wait_for(paste);

                    wake_idle(store, Some(session), Some(&registry)).unwrap();
                }
                WakeRace::Upgrade => {
                    use crate::server::boundary::{self, After};
                    assert_eq!(
                        registry.cycle_readiness(&terminal, child.pid).unwrap(),
                        loopflow_execution::transport::registry::CycleReadiness::Ready
                    );
                    let idle = steer::idle_conversations(store, Some(session)).unwrap();
                    let [conversation] = idle.as_slice() else {
                        panic!("expected one idle agent")
                    };
                    fixture.raise_floor();
                    // A wake already has a connection. Its next boundary
                    // will open another. Both must yield to the install.
                    let error = crate::server::session_runtime::wake(
                        store,
                        conversation,
                        &registry,
                        &terminal,
                    )
                    .unwrap_err();
                    assert!(crate::server::reader_floor_unmet(&error), "{error:#}");
                    let (_guard, stale) =
                        crate::server::service::watch_reader_floor(&fixture.store_path());
                    boundary::after(After::Reachable(session.clone()), Some(&registry));
                    assert!(stale.is_cancelled(), "boundary must signal server shutdown");
                    assert!(store.has_steers_to_wake(session, false).unwrap());
                }
            }
            assert_eq!(
                store.session_steer_waiter(session).unwrap().start_failure,
                None
            );
            assert_eq!(held_child(), child);
            let page = delivery
                .page(store, &session.as_str().into(), 0, 8)
                .unwrap();
            assert_eq!(page.pending, 2);
            assert!(page.items.iter().all(|item| item.delivered_at.is_none()));
            assert!(
                store.has_undelivered_steers(session).unwrap(),
                "the next hook can claim it"
            );
            registry.close();
        });
    }

    #[test]
    fn every_harness_wakes_its_idle_work_session() {
        for harness in HarnessKind::ALL {
            check_waiting_steer(harness, WakeAt::TurnEnd);
        }
    }

    #[test]
    fn every_harness_wakes_its_idle_chat_on_named_steers() {
        for harness in HarnessKind::ALL {
            for input in [
                ChatInput::Session,
                ChatInput::Task,
                ChatInput::Wave,
                ChatInput::Repository,
                ChatInput::ChildNotice,
            ] {
                check_waiting_steer(harness, WakeAt::Chat(input));
            }
        }
    }

    #[test]
    fn reopened_work_sessions_take_waiting_steers() {
        for harness in HarnessKind::ALL {
            if harness != HarnessKind::Antigravity {
                check_waiting_steer(harness, WakeAt::Reopen);
            }
        }
    }

    #[derive(Debug, Copy, Clone, PartialEq, Eq)]
    enum ChatInput {
        Session,
        Task,
        Wave,
        Repository,
        ChildNotice,
    }

    #[derive(Debug, Copy, Clone, PartialEq, Eq)]
    enum WakeAt {
        Chat(ChatInput),
        TurnEnd,
        Reopen,
    }

    fn pin_lf_home(home: &Path) -> crate::test_ambient::EnvGuard {
        let guard = crate::test_ambient::EnvGuard::snapshot(&["LF_HOME"]);
        std::env::set_var("LF_HOME", home);
        guard
    }

    fn check_waiting_steer(harness: HarnessKind, wake_at: WakeAt) {
        let chat = matches!(wake_at, WakeAt::Chat(_));
        if harness == HarnessKind::Antigravity && !chat {
            // The held restart runs in transport_tests.rs::antigravity_steer_restarts_the_provider_in_the_same_terminal.
            return;
        }
        let session = "waiting";
        let broadcast = matches!(
            wake_at,
            WakeAt::Chat(ChatInput::Wave | ChatInput::Repository)
        );
        let fixture = if broadcast {
            unbound_fixture(session)
        } else {
            fixture(session)
        };
        if chat {
            fixture.use_chat();
        }
        // Reopening reads the home database at the boundary, before the wake.
        let _home = pin_lf_home(fixture.home.path());
        let store = &fixture.store;
        let socket = fixture.home.path().join("s");
        let thread = if harness == HarnessKind::Pi {
            "/pi/session.jsonl"
        } else {
            "native"
        };
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE agent_sessions SET provider=?2,provider_thread=?3 WHERE id=?1",
                [session, harness.as_str(), thread],
            )
            .unwrap();

        // Each listener returns the actual turn addressed to this conversation.
        type ReadTurn = Box<dyn FnOnce() -> String>;
        let (inbox, message): (Option<Inbox>, ReadTurn) = match harness {
            HarnessKind::Claude => {
                let listener = UnixListener::bind(&socket).unwrap();
                (
                    Some(Inbox::Claude(fixture.claude(&socket))),
                    Box::new(move || {
                        let frames = received(&listener);
                        assert_eq!(frames[1]["session_id"], thread);
                        frames[1]["message"]["content"].as_str().unwrap().to_owned()
                    }),
                )
            }
            HarnessKind::Codex => {
                store
                    .conn
                    .lock()
                    .unwrap()
                    .execute(
                        "UPDATE agent_sessions SET agent_endpoint=?2 WHERE id=?1",
                        rusqlite::params![session, socket.to_str().unwrap()],
                    )
                    .unwrap();
                let server = codex_app_server(&socket);
                (
                    None,
                    Box::new(move || {
                        let start = server.join().unwrap();
                        assert_eq!(start["method"], "turn/start");
                        assert_eq!(start["params"]["threadId"], thread);
                        start["params"]["toolOutput"]["output"].to_string()
                    }),
                )
            }
            HarnessKind::OpenCode | HarnessKind::Pi => {
                let messages = extension(&socket, "started\n", 1);
                (
                    Some(Inbox::Socket(socket)),
                    Box::new(move || {
                        let message = messages.recv().unwrap();
                        assert_eq!(message["thread"], thread);
                        message["text"].as_str().unwrap().to_owned()
                    }),
                )
            }
            HarnessKind::Antigravity => {
                let listener = UnixListener::bind(&socket).unwrap();
                let adapter = fixture.adapter.clone();
                let parent = store.clone();
                let cwd = fixture.home.path().join("repo");
                let wake = std::thread::spawn(move || {
                    let (mut stream, _) = listener.accept().unwrap();
                    let mut request = String::new();
                    stream.read_to_string(&mut request).unwrap();
                    assert!(request.is_empty(), "the parent reads its own steer");
                    let claim = steer::claim_chat_wake(&parent, &cwd, &adapter, Some(thread))
                        .unwrap()
                        .unwrap();
                    std::io::Write::write_all(&mut stream, b"started\n").unwrap();
                    claim.text
                });
                (
                    Some(Inbox::Socket(socket)),
                    Box::new(move || wake.join().unwrap()),
                )
            }
        };

        let report = |moment, callback, inbox| fixture.boundary(store, moment, callback, inbox);
        let event = |name| serde_json::json!({"hook_event_name":name, "session_id":thread});
        if wake_at == WakeAt::Reopen {
            // The previous process quit mid-turn. Its successor's first
            // boundary makes the saved conversation reachable before input.
            report(BoundaryMoment::Tool, event("UserPromptSubmit"), None);
            store
                .conn
                .lock()
                .unwrap()
                .execute("UPDATE session_activity SET agent_process_id='earlier'", [])
                .unwrap();
            fixture.direction(wake_at);
            let (moment, callback) = match harness {
                HarnessKind::Codex | HarnessKind::Claude => (
                    BoundaryMoment::Start,
                    serde_json::json!({"hook_event_name":"SessionStart","session_id":thread,"source":"resume"}),
                ),
                HarnessKind::OpenCode => (BoundaryMoment::Tool, event("OpenCodeMessagesTransform")),
                HarnessKind::Pi => (
                    BoundaryMoment::Event,
                    serde_json::json!({"type":"session_start","sessionFile":thread}),
                ),
                HarnessKind::Antigravity => {
                    unreachable!("Antigravity reopens through its launch prompt")
                }
            };
            let after = report(moment, callback, inbox);
            assert!(
                matches!(&after, Some(super::super::boundary::After::Reachable(id)) if id == session),
                "{harness:?} {wake_at:?}"
            );
            // The follow-up must finish even when it has the last blocking worker.
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .max_blocking_threads(1)
                .enable_all()
                .build()
                .unwrap();
            let wake = runtime.spawn_blocking(move || {
                super::super::boundary::after(after.unwrap(), None);
            });
            let result = runtime.block_on(async {
                tokio::time::timeout(std::time::Duration::from_secs(5), wake).await
            });
            runtime.shutdown_background();
            result
                .expect("boundary wake stalled on the last worker")
                .unwrap();
        } else {
            let mut stop = event("Stop");
            if harness == HarnessKind::Antigravity {
                stop["provider"] = "agy".into();
                stop["fullyIdle"] = true.into();
            }
            report(BoundaryMoment::Stop, stop, inbox);
            if !broadcast {
                fixture.check_own_direction(None);
            }
            if !chat {
                fixture.comment(store, 1, "PR: https://example.test/pr/1");
                wake_idle(store, Some(session), None).unwrap();
                assert_eq!(store.session_steers(session, 0, 8).unwrap().pending, 1);
                assert_eq!(
                    steer::idle_conversations(store, Some(session))
                        .unwrap()
                        .len(),
                    1
                );
            }
            if wake_at == WakeAt::Chat(ChatInput::ChildNotice) {
                let child = fixture.child();
                store
                    .abandon(&loopflow_model::durable::WorkRef::Task(child), "superseded")
                    .unwrap();
                // The watcher must discover the notice without a manual turn.
                wake_idle(store, Some(session), None).unwrap();
                let page = store.session_steers(session, 0, 8).unwrap();
                assert_eq!(page.items.len(), 1, "{harness:?} {page:?}");
                let receipt = SteerDeliveryContext::Server(None)
                    .read(store, &page.items[0].steer.id)
                    .unwrap();
                let state = if harness == HarnessKind::Antigravity {
                    "is picking it up"
                } else {
                    "already received it"
                };
                assert_eq!(
                    receipt.sessions[0].sentence,
                    format!("Task conversation \"Retained\" {state}")
                );
                assert!(message().contains("was abandoned"), "{harness:?}");
                return;
            }
            let saved = fixture.direction(wake_at);
            let receipt = SteerDeliveryContext::Server(None)
                .read(store, &saved.id)
                .unwrap();
            let next = if chat {
                "is set to wake in its terminal"
            } else {
                "is set to wake"
            };
            let role = if wake_at == WakeAt::Chat(ChatInput::Task) {
                "Task conversation "
            } else {
                ""
            };
            assert_eq!(
                receipt.sessions[0].sentence,
                format!("{role}\"Retained\" {next}"),
                "{harness:?} {wake_at:?}"
            );
            let unavailable = SteerDeliveryContext::Offline
                .read(store, &saved.id)
                .unwrap();
            assert!(
                unavailable.sessions[0]
                    .sentence
                    .contains("will wake when the Machine server runs"),
                "{harness:?}"
            );
            wake_idle(store, Some(session), None).unwrap();
        }
        let text = message();
        assert!(
            text.contains("use the other table"),
            "{harness:?} {wake_at:?}: {text}"
        );
        if harness == HarnessKind::Antigravity {
            // Delivery is confirmed by the replacement's hook in the CLI fixture.
            return;
        }
        let page = store.session_steers(session, 0, 8).unwrap();
        let work_wake = wake_at == WakeAt::TurnEnd;
        assert_eq!(text.contains("pr/1"), work_wake, "{harness:?} {wake_at:?}");
        assert_eq!(
            page.items.len(),
            if work_wake { 2 } else { 1 },
            "{harness:?} {wake_at:?}"
        );
        assert!(
            page.items.iter().all(|item| item.delivered_at.is_some()),
            "{harness:?} {wake_at:?}"
        );
        assert_eq!(page.pending, 0, "{harness:?} {wake_at:?}");
    }

    #[test]
    fn antigravity_server_wakes_a_yielded_turn_with_timers_and_releases_refused_input() {
        check_antigravity_server_wake(&fixture("server-agy"), "is set to wake");
    }

    #[test]
    fn antigravity_server_reports_failed_chat_wakes_until_delivery() {
        let fixture = fixture("server-agy-chat");
        fixture.use_chat();
        check_antigravity_server_wake(&fixture, "is set to wake in its terminal");
    }

    fn check_antigravity_server_wake(fixture: &Fixture, waiting: &str) {
        use std::fs;
        use std::os::unix::fs::PermissionsExt;

        let session = fixture.adapter.session.as_str();
        let store = &fixture.store;
        let home = fixture.home.path();
        let _env = crate::test_ambient::EnvGuard::snapshot(&["HOME", "LF_HOME"]);
        std::env::set_var("HOME", home);
        std::env::set_var("LF_HOME", home);
        fs::create_dir(home.join("bin")).unwrap();
        let program = home.join("bin/agy");
        fs::write(
            &program,
            include_bytes!("../../../loopflow-execution/tests/support/agy_cli.py"),
        )
        .unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(home.join("agy-check-wake"), "").unwrap();
        fs::write(home.join("tui-hold"), "").unwrap();
        let argv = serde_json::json!([
            program,
            "--server",
            "--model",
            "opal",
            "--conversation",
            "old",
            "--add-dir",
            "hooks",
            "--add-dir",
            "git",
            "--dangerously-skip-permissions",
            "--settings",
            "old settings",
            "-i",
            "old input"
        ]);
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE agent_sessions SET provider='agy', agent_command=?1 WHERE id=?2",
                [argv.to_string().as_str(), session],
            )
            .unwrap();
        fixture.boundary(store, BoundaryMoment::Stop, serde_json::json!({
            "session_id": "native", "hook_event_name": "Stop", "provider": "agy", "fullyIdle": false
        }), None);
        let steer = store
            .save_session_steer(
                session,
                "Fixture",
                "PELICAN",
                steer::SteerDeliveryMode::AfterTurn,
            )
            .unwrap();
        let delivery = SteerDeliveryContext::Server(None);
        let assert_receipt = |expected: &str| {
            let receipt = delivery.read(store, &steer.id).unwrap();
            assert!(
                receipt.sessions[0].sentence.ends_with(expected),
                "{receipt:?}"
            );
        };
        assert_receipt(waiting);
        let wake = || wake_idle(store, Some(session), None).unwrap();
        // Status inactive exits zero. Do not launch or reserve the input.
        wake();
        assert!(!home.join("wake-pid").exists());
        let waiter = store.session_steer_waiter(session).unwrap();
        assert!(waiter.idle && !waiter.claimed, "{waiter:?}");
        assert_eq!(
            waiter.start_failure.as_deref(),
            Some("Antigravity server unavailable")
        );
        let failure = "could not start for the steer (Antigravity server unavailable)";
        assert_receipt(failure);
        let page = delivery.page(store, &session.into(), 0, 8).unwrap();
        assert_eq!(page.pending, 1);
        assert_eq!(page.waiting.as_deref(), Some(failure));

        fs::write(home.join("agy-server-mode"), "").unwrap();
        fs::write(home.join("agy-refuse"), "").unwrap();
        wake();
        let waiter = store.session_steer_waiter(session).unwrap();
        assert!(
            waiter.idle && !waiter.claimed && waiter.start_failure.is_some(),
            "{waiter:?}"
        );
        assert_eq!(store.session_steers(session, 0, 8).unwrap().pending, 1);

        // Retry immediately. A fresh claim should not have to wait for a lease.
        fs::remove_file(home.join("agy-refuse")).unwrap();
        wake();
        let page = store.session_steers(session, 0, 8).unwrap();
        assert_eq!(page.pending, 0, "{:?}", store.session_steer_waiter(session));
        assert!(page.items[0].delivered_at.is_some());
        assert!(store
            .session_steer_waiter(session)
            .unwrap()
            .start_failure
            .is_none());
        assert!(!store.has_yielded(&fixture.adapter).unwrap());
        let received: serde_json::Value =
            serde_json::from_slice(&fs::read(home.join("received.json")).unwrap()).unwrap();
        let input = received["input"].as_str().unwrap();
        assert!(input.contains("PELICAN"));
        let cwd = home.join("repo");
        let mut folders = vec![cwd.clone()];
        let real = cwd.canonicalize().unwrap();
        if real != cwd {
            folders.push(real);
        }
        assert_eq!(
            received["args"],
            serde_json::json!([
                "--server",
                "--model",
                "opal",
                "--add-dir",
                "hooks",
                "--add-dir",
                "git",
                "--dangerously-skip-permissions",
                "--conversation",
                "native",
                "--settings",
                serde_json::json!({"trustedWorkspaces": folders}).to_string(),
                "-i",
                input
            ])
        );
        let pid: i32 = fs::read_to_string(home.join("wake-pid"))
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(
            // SAFETY: signal zero only checks existence.
            unsafe { libc::kill(pid, 0) },
            -1,
            "disposable client still alive"
        );
    }

    #[test]
    fn a_work_session_that_starts_no_turn_keeps_its_news_for_the_next_boundary() {
        // Nothing listens on the first socket; the second takes the message
        // and closes without starting a turn.
        for refused in [false, true] {
            let session = format!("wake-refused-{refused}");
            let fixture = fixture(&session);
            let socket = fixture.home.path().join("s");
            let _messages = refused.then(|| extension(&socket, "", 1));
            fixture.settle("opencode", &socket);
            fixture.comment(&fixture.store, 1, "use the staging bucket");
            fixture.after_turn();
            assert_eq!(
                loopflow_execution::steer::idle_conversations(&fixture.store, Some(&session))
                    .unwrap()
                    .len(),
                1,
                "still idle"
            );
            // Claimed or not, nothing was stamped as read.
            let page = fixture.store.session_steers(&session, 0, 8).unwrap();
            assert!(
                !page.items.is_empty() && page.items.iter().all(|row| row.delivered_at.is_none()),
                "refused: {refused}: {:?}",
                page.items
            );
        }
    }

    #[test]
    fn an_idle_work_session_takes_updates_only_with_direction_and_leaves_any_overflow() {
        let session = "wake-claude";
        let fixture = fixture(session);
        let store = &fixture.store;
        let (listener, inbox) = fixture.idle_claude();
        listener.set_nonblocking(true).unwrap();
        for number in 1..=10 {
            fixture.comment(
                store,
                number,
                &format!("PR: https://example.test/pr/{number}"),
            );
        }
        fixture.after_turn();
        wake_idle(store, None, None).unwrap();
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        assert_eq!(store.session_steers(session, 0, 20).unwrap().pending, 10);
        assert_eq!(
            steer::idle_conversations(store, Some(session))
                .unwrap()
                .len(),
            1
        );

        fixture.comment(store, 11, "use the staging bucket");
        fixture.after_turn();
        let frames = received(&listener);
        assert_eq!(
            frames[0],
            serde_json::json!({"type":"auth","token":"peer-key"})
        );
        assert_eq!(frames[1]["session_id"], "native");
        assert_eq!(frames[1]["priority"], "next");
        let content = frames[1]["message"]["content"].as_str().unwrap();
        assert!(content.starts_with("<cross-session-message from=\"loopflow\""));
        assert!(content.contains("use the staging bucket"), "{content}");
        assert_eq!(content.matches("Task update ").count(), 7, "{content}");
        assert!(content.contains("3 pending."), "{content}");
        assert_eq!(store.session_steers(session, 0, 20).unwrap().pending, 3);
        assert!(steer::idle_conversations(store, Some(session))
            .unwrap()
            .is_empty());

        fixture.stop(store, &inbox);
        fixture.after_turn();
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        let overflow = steer::claim(
            store,
            fixture.home.path(),
            &fixture.adapter,
            "native",
            steer::NativeBoundary::Turn,
        )
        .unwrap()
        .expect("the next prompt takes the remaining updates");
        assert_eq!(overflow.steers.len(), 3);
        steer::delivered(store, session, &overflow);
        assert_eq!(store.session_steers(session, 0, 20).unwrap().pending, 0);
    }

    #[test]
    fn a_child_notice_wakes_its_paused_tasks_conversation_with_pending_updates() {
        let session = "paused-inbox";
        let fixture = fixture(session);
        let store = &fixture.store;
        store.choose_task_primary(&fixture.task, session).unwrap();
        store
            .take_up_task_graph(&fixture.task, r#"{"name":"code","steps":[]}"#)
            .unwrap();
        let (listener, _) = fixture.idle_claude();
        listener.set_nonblocking(true).unwrap();
        store
            .begin_task_pause(
                &fixture.task,
                &loopflow_storage::process::Starter::Person { name: None },
                vec![],
            )
            .unwrap();
        let child = fixture.child();
        fixture.comment(store, 1, "PR: https://example.test/pr/1");
        fixture.after_turn();
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        store
            .abandon(&loopflow_model::durable::WorkRef::Task(child), "superseded")
            .unwrap();
        fixture.after_turn();
        let frames = received(&listener);
        let content = frames[1]["message"]["content"].as_str().unwrap();
        assert!(content.contains("pr/1"), "{content}");
        assert!(content.contains("Task notice "), "{content}");
        assert!(content.contains("was abandoned"), "{content}");
        assert_eq!(store.session_steers(session, 0, 8).unwrap().pending, 0);
    }

    #[test]
    fn a_restarted_server_still_wakes_a_conversation_idle_since_before() {
        let fixture = fixture("wake-restart");
        let (listener, inbox) = fixture.idle_claude();
        // News lands while no server runs; a new server process carries over
        // nothing but the store, and its first reading delivers it.
        fixture.comment(&fixture.store, 1, "use the staging bucket");
        let restarted = loopflow_execution::store::open_sqlite(&fixture.store_path()).unwrap();
        let _home = pin_lf_home(fixture.home.path());
        fixture.watcher().read(&restarted, None).unwrap();
        let content = received(&listener)[1]["message"]["content"].to_string();
        assert!(content.contains("use the staging bucket"));
        // Direction after the restart wakes it too.
        fixture.stop(&restarted, &inbox);
        fixture.comment(&restarted, 2, "and the eu region");
        wake_idle(&restarted, None, None).unwrap();
        let content = received(&listener)[1]["message"]["content"].to_string();
        assert!(
            content.contains("and the eu region") && !content.contains("use the staging bucket")
        );
    }

    #[test]
    fn a_revision_with_nothing_new_leaves_the_conversation_alone() {
        let fixture = fixture("wake-quiet");
        let (listener, _) = fixture.idle_claude();
        listener.set_nonblocking(true).unwrap();
        let mut watcher = fixture.watcher();
        watcher.read(&fixture.store, None).unwrap();
        // Another Task's Graph moves.
        fixture
            .store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE store_revisions SET revision=revision+1 WHERE domain='task_updates'",
                [],
            )
            .unwrap();
        watcher.read(&fixture.store, None).unwrap();
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock,
            "no socket opened"
        );
    }

    #[test]
    fn a_graph_settling_waits_for_its_idle_task_conversations_next_prompt() {
        use loopflow_storage::graph_process::RunOwner;

        let fixture = fixture("wake-graph");
        let (listener, _) = fixture.idle_claude();
        listener.set_nonblocking(true).unwrap();
        let store = &fixture.store;
        fixture.check_out();
        let run = store.test_graph(
            "feature",
            "/wake",
            &[("implement", Some("succeeded")), ("gate", None)],
            None,
        );
        let mut watcher = fixture.watcher();
        watcher.read(&fixture.store, None).unwrap();
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );

        store
            .finish_run(RunOwner::GraphRun, &run, 20, Some(1), Some("lint failed"))
            .unwrap();
        watcher.read(&fixture.store, None).unwrap();
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        let update = steer::claim(
            store,
            fixture.home.path(),
            &fixture.adapter,
            "native",
            steer::NativeBoundary::Turn,
        )
        .unwrap()
        .expect("run outcome on the next prompt");
        assert!(update
            .text
            .contains(&format!("Run feature ({run}) · failed")));
        assert!(update.text.contains("lint failed"));
    }

    #[test]
    fn a_pi_work_session_logs_every_step_and_the_outcome_without_waking() {
        use loopflow_storage::graph_process::RunOwner;

        let fixture = fixture("steps-pi");
        let store = &fixture.store;
        let session = &fixture.adapter.session;
        fixture.check_out();
        let socket = fixture.home.path().join("pi.sock");
        fixture.settle("pi", &socket);
        let wait = std::time::Duration::from_secs(5);
        let texts = |message: &serde_json::Value| -> Vec<String> {
            message["steps"]
                .as_array()
                .unwrap()
                .iter()
                .map(|step| step["text"].as_str().unwrap().to_owned())
                .collect()
        };

        let run = store.test_graph(
            "feature",
            "/wake",
            &[("implement", Some("succeeded")), ("gate", None)],
            None,
        );
        // The extension is not listening yet: the lines wait for the next
        // pass, with no revision moving in between.
        let mut watcher = fixture.watcher();
        watcher.read(store, None).unwrap();
        let messages = extension(&socket, "started\n", 4);
        watcher.last_wake_pass = None;
        watcher.read(store, None).unwrap();
        let first = messages.recv_timeout(wait).unwrap();
        assert_eq!(first["thread"], "/pi/session.jsonl");
        let identifier = store.task(&fixture.task).unwrap().unwrap().identifier;
        let prefix = format!("{identifier} · feature ({run})");
        assert_eq!(
            texts(&first),
            [
                format!("{prefix} · implement started"),
                format!("{prefix} · implement succeeded · 0s"),
                format!("{prefix} · gate started"),
            ]
        );
        assert!(
            !store.has_undelivered_steers(session).unwrap(),
            "mid-run quiet"
        );

        // The gate ends: the run's lines again, one more at the end.
        let gate = store
            .latest_task_graph(&fixture.task)
            .unwrap()
            .unwrap()
            .steps[1]
            .run
            .id
            .clone();
        store
            .finish_run(RunOwner::GraphStep, &gate, 20, Some(0), None)
            .unwrap();
        watcher.read(store, None).unwrap();
        let second = messages.recv_timeout(wait).unwrap();
        assert_eq!(texts(&second)[..3], texts(&first)[..]);
        assert!(texts(&second)[3].starts_with(&format!("{prefix} · gate succeeded · ")));
        assert!(
            !store.has_undelivered_steers(session).unwrap(),
            "mid-run quiet"
        );

        // A restarted server sends the same keys; the extension drops them.
        fixture.watcher().read(store, None).unwrap();
        let resent = messages.recv_timeout(wait).unwrap();
        assert_eq!(resent["steps"], second["steps"]);

        // The run settles while the conversation is open, adding its outcome.
        store
            .finish_run(
                RunOwner::GraphRun,
                &run,
                loopflow_storage::rows::now_unix(),
                Some(0),
                None,
            )
            .unwrap();
        watcher.read(store, None).unwrap();
        let settled = messages.recv_timeout(wait).unwrap();
        assert_eq!(texts(&settled)[..4], texts(&second)[..]);
        assert!(texts(&settled)[4].starts_with(&format!("{prefix} · succeeded · ")));
        assert!(messages.try_recv().is_err());
        assert!(store.has_undelivered_steers(session).unwrap());

        // A run that ended before this conversation's provider started is
        // absent from its log. Listen again to check the next watcher pass.
        std::fs::remove_file(&socket).unwrap();
        let later_listener = UnixListener::bind(&socket).unwrap();
        later_listener.set_nonblocking(true).unwrap();
        let ended_before_open =
            store.test_graph("feature", "/wake", &[("implement", Some("failed"))], None);
        store
            .finish_run(RunOwner::GraphRun, &ended_before_open, 20, Some(1), None)
            .unwrap();
        watcher.last_wake_pass = None;
        watcher.read(store, None).unwrap();
        assert_eq!(
            later_listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }

    #[test]
    fn pi_sees_a_killed_runs_ending_before_its_retry_even_after_server_restart() {
        use loopflow_execution::process::os_process::process_started_at;

        for restart in [false, true] {
            let fixture = fixture("retry-pi");
            fixture.check_out();
            let store = &fixture.store;
            let socket = fixture.home.path().join("pi.sock");
            fixture.settle("pi", &socket);
            let _home = pin_lf_home(fixture.home.path());
            let messages = extension(&socket, "started\n", 2);
            let wait = std::time::Duration::from_secs(5);

            let old = store.test_graph("feature", "/wake", &[("decide", None)], None);
            let mut child = std::process::Command::new("sleep")
                .arg("30")
                .spawn()
                .unwrap();
            store
                .conn
                .lock()
                .unwrap()
                .execute(
                    "UPDATE run_attempts SET pid=?1,os_started_at=?2 WHERE lf_process_id=?3",
                    rusqlite::params![
                        child.id(),
                        process_started_at(child.id()).unwrap().unwrap(),
                        old
                    ],
                )
                .unwrap();
            let mut watcher = fixture.watcher();
            watcher.read(store, None).unwrap();
            child.kill().unwrap();
            child.wait().unwrap();
            let first = messages.recv_timeout(wait).unwrap();
            assert_eq!(first["steps"].as_array().unwrap().len(), 1);
            if restart {
                watcher = fixture.watcher();
            }

            // Settlement and replacement both precede the next watcher reading.
            loopflow_execution::ops::recovery::settle(|_| false);
            let graph = store.latest_task_graph(&fixture.task).unwrap().unwrap();
            assert!(graph.run.ended_at.is_some());
            let step = &graph.steps[0].run;
            assert!(step.ended_at.is_some());
            let retry = store.test_graph("feature", "/wake", &[("decide", None)], None);
            watcher.read(store, None).unwrap();
            let message = messages.recv_timeout(wait).unwrap();
            let steps = message["steps"].as_array().unwrap();
            assert_eq!(steps.len(), 4);
            assert_eq!(steps[0], first["steps"][0]);
            assert_eq!(steps[1]["key"], format!("{old}/{}/ended", step.id));
            assert!(steps[1]["text"]
                .as_str()
                .unwrap()
                .contains("decide unknown · "));
            assert_eq!(steps[2]["key"], format!("{old}/ended"));
            assert!(steps[2]["text"]
                .as_str()
                .unwrap()
                .contains("unknown at decide · "));
            assert!(steps[3]["text"]
                .as_str()
                .unwrap()
                .ends_with(&format!("({retry}) · decide started")));
            assert_eq!(
                store
                    .idle_conversation_candidates(Some(&fixture.adapter.session))
                    .unwrap()
                    .len(),
                1
            );
        }
    }

    #[test]
    fn pi_receives_a_late_ending_even_when_the_newest_step_is_unchanged() {
        use loopflow_storage::graph_process::RunOwner;

        let fixture = fixture("overlap-pi");
        fixture.check_out();
        let store = &fixture.store;
        let socket = fixture.home.path().join("pi.sock");
        fixture.settle("pi", &socket);
        let messages = extension(&socket, "started\n", 2);
        let mut watcher = fixture.watcher();
        // The provider opened after this attempt ended.
        store.test_graph_started(
            "feature",
            "/wake",
            &[("earlier", Some("failed"))],
            Some("failed"),
            1,
        );
        let old = store.test_graph("feature", "/wake", &[], None);
        store.test_graph("feature", "/wake", &[("decide", None)], None);
        watcher.read(store, None).unwrap();
        let wait = std::time::Duration::from_secs(5);
        let first = messages.recv_timeout(wait).unwrap();
        assert_eq!(first["steps"].as_array().unwrap().len(), 1);
        assert!(first["steps"][0]["text"]
            .as_str()
            .unwrap()
            .ends_with("decide started"));
        store
            .finish_run(
                RunOwner::GraphRun,
                &old,
                loopflow_storage::rows::now_unix(),
                None,
                None,
            )
            .unwrap();
        watcher.read(store, None).unwrap();
        let second = messages.recv_timeout(wait).unwrap();
        assert_eq!(second["steps"][0]["key"], format!("{old}/ended"));
        assert_eq!(second["steps"][1], first["steps"][0]);
    }

    /// A Claude work session's step file holds the run's newest line as the
    /// Graph moves, claims no steer, and goes when the conversation closes.
    #[test]
    fn a_claude_work_session_keeps_the_newest_step_line_in_its_step_file() {
        use loopflow_storage::graph_process::RunOwner;

        let fixture = fixture("steps-claude");
        let _home = pin_lf_home(fixture.home.path());
        let store = &fixture.store;
        let session = &fixture.adapter.session;
        fixture.check_out();
        // Its first turn ended; it stays open for the run.
        let (listener, _inbox) = fixture.idle_claude();
        let file = step_lines::file(fixture.home.path(), &fixture.adapter.agent_process_id);
        let run = store.test_graph(
            "feature",
            "/wake",
            &[("implement", Some("succeeded")), ("gate", None)],
            None,
        );
        let identifier = store.task(&fixture.task).unwrap().unwrap().identifier;
        let prefix = format!("{identifier} · feature ({run})");
        let mut watcher = fixture.watcher();
        watcher.read(store, None).unwrap();
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            format!("{prefix} · gate started")
        );

        let gate = store
            .latest_task_graph(&fixture.task)
            .unwrap()
            .unwrap()
            .steps[1]
            .run
            .id
            .clone();
        store
            .finish_run(RunOwner::GraphStep, &gate, 20, Some(0), None)
            .unwrap();
        watcher.read(store, None).unwrap();
        assert!(std::fs::read_to_string(&file)
            .unwrap()
            .starts_with(&format!("{prefix} · gate succeeded · ")));
        assert!(
            !store.has_undelivered_steers(session).unwrap(),
            "mid-run quiet"
        );

        // The run settles while the conversation is open. The bar rests on
        // its outcome and the update waits for the next prompt.
        store
            .finish_run(
                RunOwner::GraphRun,
                &run,
                loopflow_storage::rows::now_unix(),
                Some(0),
                None,
            )
            .unwrap();
        watcher.read(store, None).unwrap();
        assert!(std::fs::read_to_string(&file)
            .unwrap()
            .starts_with(&format!("{prefix} · succeeded · ")));
        assert!(store.has_undelivered_steers(session).unwrap());
        listener.set_nonblocking(true).unwrap();
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );

        // A retry without a first step leaves the last ending in place.
        let ending = std::fs::read_to_string(&file).unwrap();
        store.test_graph("feature", "/wake", &[], None);
        watcher.read(store, None).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), ending);

        // A file a stopped server left behind goes with the closed one.
        let stray = step_lines::file(
            fixture.home.path(),
            &loopflow_model::id::AgentProcessId::new(),
        );
        std::fs::write(&stray, "left behind").unwrap();
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE agent_sessions SET agent_ended_at=unixepoch() WHERE id=?1",
                [session],
            )
            .unwrap();
        watcher.last_wake_pass = None;
        watcher.read(store, None).unwrap();
        assert!(!file.exists(), "a closed conversation's step file goes");
        assert!(!stray.exists(), "a stray step file goes");
    }

    /// A Graph process killed while the server runs never writes its end, so
    /// no step row moves; the step file still rests on the ending the settle
    /// update reads.
    #[test]
    fn a_killed_graph_run_shows_its_ending_in_the_step_file() {
        use loopflow_execution::process::os_process::{
            process_started_at, set_test_machine_booted_at,
        };

        let fixture = fixture("steps-killed");
        let _home = pin_lf_home(fixture.home.path());
        let store = &fixture.store;
        fixture.check_out();
        let (listener, _inbox) = fixture.idle_claude();
        let file = step_lines::file(fixture.home.path(), &fixture.adapter.agent_process_id);
        // The run reached gate before this conversation's provider started
        // and dies after it: the conversation still sees how it ended.
        let opened = process_started_at(std::process::id()).unwrap().unwrap();
        let started = opened - 60;
        set_test_machine_booted_at(Some(started - 1));
        let run = store.test_graph_started(
            "feature",
            "/wake",
            &[("implement", Some("succeeded")), ("gate", None)],
            None,
            started,
        );
        let prefix = format!(
            "{} · feature ({run})",
            store.task(&fixture.task).unwrap().unwrap().identifier
        );
        let mut watcher = fixture.watcher();
        watcher.read(store, None).unwrap();
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            format!("{prefix} · gate started")
        );

        // The Machine booted after the run started: its process is gone.
        set_test_machine_booted_at(Some(opened + 1));
        watcher.last_wake_pass = None;
        watcher.read(store, None).unwrap();
        loopflow_execution::ops::recovery::settle(|_| false);
        set_test_machine_booted_at(None);
        // Its real end is unknown, so the line shows no span.
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            format!("{prefix} · unknown at gate")
        );

        // Recovery recorded the end and launched a retry before the next reading.
        assert!(store
            .latest_task_graph(&fixture.task)
            .unwrap()
            .unwrap()
            .run
            .ended_at
            .is_some());
        let retry = store.test_graph("feature", "/wake", &[("decide", None)], None);
        watcher.read(store, None).unwrap();
        let identifier = store.task(&fixture.task).unwrap().unwrap().identifier;
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            format!("{identifier} · feature ({retry}) · decide started")
        );
        listener.set_nonblocking(true).unwrap();
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }

    /// A Task observation leaves a reachable chat idle until its next prompt.
    #[test]
    fn an_idle_chat_hears_task_updates_at_its_next_prompt() {
        let fixture = fixture("wake-bare");
        fixture.use_chat();
        fixture
            .store
            .choose_task_primary(&fixture.task, "wake-bare")
            .unwrap();
        let (listener, _) = fixture.idle_claude();
        listener.set_nonblocking(true).unwrap();
        fixture.comment(&fixture.store, 1, "PR: https://example.test/pr/1");
        loopflow_execution::harness::task_updates::write(&fixture.store, "wake-bare").unwrap();
        let page = fixture.store.session_steers("wake-bare", 0, 8).unwrap();
        let steer = page
            .items
            .iter()
            .find(|row| row.steer.text.contains("pr/1"))
            .unwrap();
        let readers = SteerDeliveryContext::Server(None)
            .read(&fixture.store, &steer.steer.id)
            .unwrap();
        assert_eq!(
            readers.sessions[0].sentence,
            "\"Retained\" will read it when you start its next turn"
        );
        assert_eq!(
            SteerDeliveryContext::Server(None)
                .page(&fixture.store, &"wake-bare".into(), 0, 1)
                .unwrap()
                .waiting
                .as_deref(),
            Some("will read it when you start its next turn")
        );
        fixture.after_turn();
        wake_idle(&fixture.store, None, None).unwrap();
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock,
            "never woken"
        );
        fixture.comment(&fixture.store, 2, "use the other table");
        fixture.after_turn();
        let records = received(&listener);
        let text = records[1]["message"]["content"].as_str().unwrap();
        assert!(text.contains("use the other table"), "{text}");
        assert!(!text.contains("pr/1"), "{text}");
        let update = loopflow_execution::steer::claim(
            &fixture.store,
            fixture.home.path(),
            &fixture.adapter,
            "native",
            loopflow_execution::steer::NativeBoundary::Turn,
        )
        .unwrap()
        .expect("the next prompt's hook hears the Task");
        assert!(update.text.contains("pr/1"));
    }

    #[test]
    fn an_unreachable_inbox_leaves_its_news_for_the_next_boundary() {
        let fixture = fixture("wake-gone");
        let inbox = fixture.claude(&fixture.home.path().join("gone.sock"));
        fixture.stop(&fixture.store, &inbox);
        fixture.comment(&fixture.store, 1, "use the staging bucket");
        fixture.comment(&fixture.store, 2, "PR: https://example.test/pr/1");
        fixture.after_turn();
        assert_eq!(
            loopflow_execution::steer::idle_conversations(&fixture.store, Some("wake-gone"))
                .unwrap()
                .len(),
            1,
            "still idle"
        );
        let page = fixture.store.session_steers("wake-gone", 0, 8).unwrap();
        assert_eq!(page.pending, 2, "the direction and the Task update");
        assert!(page.items.iter().any(|row| row.steer.text.contains("pr/1")));
    }
    #[test]
    fn an_unknown_provider_identity_is_never_woken() {
        let fixture = fixture("wake-unknown");
        let inbox = fixture.claude(&fixture.home.path().join("unknown.sock"));
        fixture.stop(&fixture.store, &inbox);
        assert_eq!(
            loopflow_execution::steer::idle_conversations(&fixture.store, Some("wake-unknown"))
                .unwrap()
                .len(),
            1
        );
        let conn = rusqlite::Connection::open(fixture.store_path()).unwrap();
        conn.execute("UPDATE processes SET os_started_at=NULL WHERE id=(SELECT agent_process_id FROM agent_sessions WHERE id='wake-unknown')", []).unwrap();
        assert!(loopflow_execution::steer::idle_conversations(
            &fixture.store,
            Some("wake-unknown")
        )
        .unwrap()
        .is_empty());
    }

    /// The steers saved since the last reading start each stopped Session
    /// they name once, however many name it; a running one and a steer
    /// already read start nothing.
    #[test]
    fn steers_start_a_stopped_session_once() {
        let fixture = fixture("wake-stopped");
        let started = |store: &SqliteStore| {
            let mut starts = Vec::new();
            start_stopped(
                store,
                |_| Ok(None),
                |session, request| {
                    starts.push((session.to_string(), request));
                    Ok(())
                },
            )
            .unwrap();
            starts
        };
        let running = fixture
            .store
            .save_session_steer(
                "wake-stopped",
                "jack",
                "while running",
                loopflow_storage::steer::SteerDeliveryMode::Immediate,
            )
            .unwrap();
        assert!(
            started(&fixture.store).is_empty(),
            "{running:?} is read at a boundary"
        );
        fixture
            .store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE agent_sessions SET agent_ended_at=unixepoch(), agent_pid=NULL, agent_os_started_at=NULL WHERE agent_process_id=?1",
                [&fixture.adapter.agent_process_id],
            )
            .unwrap();
        let first = fixture
            .store
            .save_session_steer(
                "wake-stopped",
                "jack",
                "what word did I give you?",
                loopflow_storage::steer::SteerDeliveryMode::Immediate,
            )
            .unwrap();
        fixture
            .store
            .save_session_steer(
                "wake-stopped",
                "jack",
                "and spell it backwards",
                loopflow_storage::steer::SteerDeliveryMode::Immediate,
            )
            .unwrap();
        assert_eq!(
            started(&fixture.store),
            [("wake-stopped".to_string(), first.id.to_string())]
        );
        // A restarted server's first reading starts nothing it read before.
        let restarted = loopflow_execution::store::open_sqlite(&fixture.store_path()).unwrap();
        assert!(started(&restarted).is_empty());
        assert_eq!(
            fixture
                .store
                .session_steers("wake-stopped", 0, 8)
                .unwrap()
                .pending,
            3,
            "unread until the started conversation takes them"
        );
    }

    #[test]
    fn wake_leaves_a_bound_unshared_client_and_its_steer_alone() {
        let fixture = fixture("wake-unshared");
        let binary = loopflow_test_support::lf_binary();
        let _env = crate::test_ambient::EnvGuard::snapshot(&["LF_HOME", "LF_BIN"]);
        std::env::set_var("LF_HOME", fixture.home.path());
        std::env::set_var("LF_BIN", binary);
        let registry = Registry::open(TEST_BUILD, Default::default()).unwrap();
        let store = &fixture.store;
        let session = &fixture.adapter.session;
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE agent_sessions SET held_terminal_id=NULL WHERE id=?1",
                [session],
            )
            .unwrap();
        // The first steer sees a live process. Without a birth time the
        // second reaches the launch lock, where taking over is refused.
        for known in [true, false] {
            if !known {
                store
                    .conn
                    .lock()
                    .unwrap()
                    .execute(
                        "UPDATE agent_sessions SET agent_os_started_at=NULL WHERE id=?1",
                        [session],
                    )
                    .unwrap();
            }
            store
                .save_session_steer(
                    session,
                    "Fixture author",
                    "continue",
                    steer::SteerDeliveryMode::Immediate,
                )
                .unwrap();
            let mut attempted = false;
            start_stopped(
                store,
                |_| Ok(None),
                |id, request| {
                    attempted = true;
                    super::hold(&registry, id, request)
                },
            )
            .unwrap();
            assert_eq!(attempted, !known);
            assert_eq!(
                store.session_steer_waiter(session).unwrap().start_failure,
                None
            );
        }
        assert_eq!(store.session_steers(session, 0, 8).unwrap().pending, 2);
    }

    #[test]
    fn a_floor_change_during_stopped_start_leaves_the_steer_unread() {
        let fixture = fixture("wake-upgrade");
        let store = &fixture.store;
        let session = &fixture.adapter.session;
        store.conn.lock().unwrap().execute(
            "UPDATE agent_sessions SET agent_ended_at=unixepoch(),agent_pid=NULL,agent_os_started_at=NULL WHERE id=?1",
            [session],
        ).unwrap();
        store
            .save_session_steer(
                session,
                "Fixture author",
                "continue",
                steer::SteerDeliveryMode::Immediate,
            )
            .unwrap();
        let error = start_stopped(
            store,
            |_| Ok(None),
            |_, _| {
                fixture.raise_floor();
                Ok(store.check_reader_floor()?)
            },
        )
        .unwrap_err();
        assert!(crate::server::reader_floor_unmet(&error), "{error:#}");
        assert_eq!(
            store.session_steer_waiter(session).unwrap().start_failure,
            None
        );
        assert_eq!(store.session_steers(session, 0, 8).unwrap().pending, 1);
    }

    /// A steer naming a stopped Session whose harness has no login spawns
    /// nothing, and `lf session list` says why. After a login, the next
    /// steer starts it and the failure is gone.
    #[test]
    fn a_denied_wakeup_shows_its_start_failure_until_a_later_steer_starts_it() {
        let fixture = fixture("wake-denied");
        let _home = pin_lf_home(fixture.home.path());
        let registry = Registry::open(TEST_BUILD, Default::default()).unwrap();
        let delivery = SteerDeliveryContext::Server(Some(&registry));
        let store = &fixture.store;
        let session = "wake-denied";
        fixture
            .store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE agent_sessions SET agent_ended_at=unixepoch(), agent_pid=NULL, agent_os_started_at=NULL WHERE agent_process_id=?1",
                [&fixture.adapter.agent_process_id],
            )
            .unwrap();
        let listed = || {
            let shared = std::sync::Arc::new(loopflow_execution::store::Store {
                sqlite: fixture.store.clone(),
            });
            loopflow_execution::ops::session::listed(&shared, "wake-denied")
                .unwrap()
                .unwrap()
                .status_line
                .unwrap()
        };
        let login = "codex has no usable login on this Machine; run `codex login`";
        let mut starts = Vec::new();
        let read = |ready: Option<&str>, starts: &mut Vec<String>| {
            start_stopped(
                &fixture.store,
                |_| {
                    Ok(ready.map(|reason| {
                        format!(
                            "{}{reason}",
                            loopflow_execution::ops::recovery::WAITING_FOR_HARNESS
                        )
                    }))
                },
                |_, request| {
                    starts.push(request);
                    Ok(())
                },
            )
            .unwrap()
        };

        fixture
            .store
            .save_session_steer(
                "wake-denied",
                "jack",
                "are you there?",
                loopflow_storage::steer::SteerDeliveryMode::Immediate,
            )
            .unwrap();
        read(Some(login), &mut starts);
        assert!(starts.is_empty(), "an unavailable harness is not spawned");
        let line = listed();
        assert!(
            line.starts_with(&format!("could not start: {login}")),
            "{line}"
        );
        let page = delivery.page(store, &session.into(), 0, 8).unwrap();
        assert_eq!(
            page.waiting.as_deref(),
            Some(format!("could not start for the steer ({login})").as_str())
        );

        // The same steer is not read twice; a new one, after a login, starts it.
        read(None, &mut starts);
        assert!(starts.is_empty());
        let next = fixture
            .store
            .save_session_steer(
                "wake-denied",
                "jack",
                "logged in now",
                loopflow_storage::steer::SteerDeliveryMode::Immediate,
            )
            .unwrap();
        let receipt = delivery.read(store, &next.id).unwrap();
        assert_eq!(
            receipt.sessions[0].sentence,
            "\"Retained\" is set to reopen"
        );
        let page = delivery.page(store, &session.into(), 0, 8).unwrap();
        assert_eq!(page.waiting.as_deref(), Some("is set to reopen"));
        read(None, &mut starts);
        assert_eq!(starts, [next.id.to_string()]);
        let line = listed();
        assert!(!line.contains("could not start"), "{line}");
        registry.close();
    }

    fn park_breakpoint(
        store: &SqliteStore,
        task: &loopflow_model::id::WorkId,
        step: &str,
        text: &str,
    ) -> loopflow_model::id::LfProcessId {
        store
            .take_up_task_graph(task, r#"{"name":"feature","steps":[]}"#)
            .unwrap();
        loopflow_storage::test_fixture::park_breakpoint(store, task, step, text)
    }

    #[test]
    fn a_closed_childs_run_wakes_its_parent_without_starting_the_child() {
        use loopflow_model::id::{AgentProcessId, WorkId};
        use loopflow_storage::graph_process::RunOwner;

        let parent = fixture("parent");
        let store = &parent.store;
        store.choose_task_primary(&parent.task, "parent").unwrap();
        let child = store
            .create_task(&loopflow_storage::work::task::NewTask {
                id: WorkId::new(),
                parent_task_id: Some(parent.task.clone()),
                repository_id: store.task(&parent.task).unwrap().unwrap().repository_id,
                project_id: None,
                title: "Closed child".into(),
                description: String::new(),
                due_date: None,
            })
            .unwrap();
        let session = "child-primary";
        store.test_session(
            session,
            &loopflow_execution::session_record::new_artifact_key(),
        );
        {
            let conn = store.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO workspaces(work_id,path,repo_id)
                 SELECT id,'/child',repository_id FROM tasks WHERE id=?1",
                [child.id.as_str()],
            )
            .unwrap();
            conn.execute(
                "UPDATE agent_sessions SET task_id=?1,interactive=1,agent_process_id=?2,agent_ended_at=2
                 WHERE id=?3",
                rusqlite::params![child.id.as_str(), AgentProcessId::new(), session],
            )
            .unwrap();
        }
        store.choose_task_primary(&child.id, session).unwrap();
        let (listener, inbox) = parent.idle_claude();
        listener.set_nonblocking(true).unwrap();
        let parent_hears = |expected: &str| {
            parent.stop(store, &inbox);
            let _home = pin_lf_home(parent.home.path());
            wake_idle(store, None, None).unwrap();
            let content = received(&listener)[1]["message"]["content"].to_string();
            assert!(content.contains(expected), "{content}");
            start_stopped(
                store,
                |_| panic!("the child must stay stopped"),
                |_, _| unreachable!(),
            )
            .unwrap();
            assert!(!store.has_steers_to_wake(session, false).unwrap());
        };

        park_breakpoint(store, &child.id, "review", "Check the plan");
        assert_eq!(store.session_steers(session, 0, 10).unwrap().pending, 0);
        parent_hears("waits at checkpoint");
        assert!(store.set_task_graph_step(&child.id, "start").unwrap());
        let run = store.test_graph("feature", "/child", &[("verify", Some("failed"))], None);
        store
            .finish_run(
                RunOwner::GraphRun,
                &run,
                time::OffsetDateTime::now_utc().unix_timestamp(),
                Some(1),
                Some("child failed"),
            )
            .unwrap();
        parent_hears("failed");
        store.complete_task_now(&child, None, None).unwrap();
        parent_hears("was completed");
    }

    #[test]
    fn a_closed_standalone_task_reads_its_breakpoint_on_explicit_open() {
        let fixture = fixture("closed-review");
        let store = &fixture.store;
        let session = &fixture.adapter.session;
        store.choose_task_primary(&fixture.task, session).unwrap();
        store.set_work_attended(&fixture.task, false, None).unwrap();
        let review = park_breakpoint(store, &fixture.task, "review", "Inspect the result");
        assert!(!store.has_steers_to_wake(session, false).unwrap());
        store.conn.lock().unwrap().execute(
            "UPDATE agent_sessions SET agent_ended_at=unixepoch(),agent_pid=NULL,agent_os_started_at=NULL WHERE id=?1",
            [session],
        ).unwrap();
        start_stopped(
            store,
            |_| panic!("a closed Task's breakpoint cannot start its conversation"),
            |_, _| unreachable!(),
        )
        .unwrap();
        let opening = store.take_steers_to_start(session).unwrap();
        assert_eq!(opening.len(), 1);
        assert_eq!(opening[0].revision, review.as_str());
    }

    #[test]
    fn a_breakpoint_waits_for_the_unopened_primarys_first_start() {
        let fixture = fixture("worker");
        fixture.check_out();
        let store = &fixture.store;
        let primary = "prepared";
        store.test_session(
            primary,
            &loopflow_execution::session_record::new_artifact_key(),
        );
        let captured = store.session(primary).unwrap().unwrap().captured;
        loopflow_execution::store::sessions::bind_session(store, primary, captured, &fixture.task)
            .unwrap();
        store.choose_task_primary(&fixture.task, primary).unwrap();
        let review = park_breakpoint(
            store,
            &fixture.task,
            "after-explore",
            "Read scratch/explore.html",
        );
        start_stopped(
            store,
            |_| panic!("a checkpoint does not try to start an unopened Session"),
            |_, _| unreachable!(),
        )
        .unwrap();
        assert_eq!(store.session_steers(primary, 0, 8).unwrap().pending, 1);
        let opening = store.take_steers_to_start(primary).unwrap();
        assert_eq!(opening.len(), 1);
        assert_eq!(opening[0].revision, review.as_str());
    }

    #[test]
    fn a_held_task_review_waits_for_its_primarys_next_turn() {
        let held = fixture("held-review");
        held.check_out();
        let store = &held.store;
        store
            .choose_task_primary(&held.task, "held-review")
            .unwrap();
        let (listener, _) = held.idle_claude();
        listener.set_nonblocking(true).unwrap();
        store
            .begin_task_pause(
                &held.task,
                &loopflow_storage::process::Starter::Person { name: None },
                vec![],
            )
            .unwrap();
        store.settle_task_pause(&held.task, true).unwrap();
        park_breakpoint(
            store,
            &held.task,
            "after-explore",
            "Read scratch/explore.html",
        );

        wake_idle(store, None, None).unwrap();
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        assert!(store.session_steers("held-review", 0, 10).unwrap().pending > 0);

        let review = steer::claim(
            store,
            held.home.path(),
            &held.adapter,
            "native",
            steer::NativeBoundary::Turn,
        )
        .unwrap()
        .unwrap();
        assert!(review.text.contains("Read scratch/explore.html"));
        steer::delivered(store, "held-review", &review);
        assert!(store.is_task_held(&held.task).unwrap());
        assert_eq!(
            store.session_steers("held-review", 0, 10).unwrap().pending,
            0
        );
    }

    /// Breakpoint delivery through provider inboxes and at an Antigravity turn
    /// boundary, including a busy primary and a failed held start after restart.
    #[test]
    fn breakpoint_delivery_covers_five_harnesses_busy_restart_and_failed_start() {
        // 1. Open-idle Claude + busy turn delivery.
        let claude = fixture("brk-claude");
        claude
            .store
            .choose_task_primary(&claude.task, "brk-claude")
            .unwrap();
        let (listener, inbox) = claude.idle_claude();
        listener.set_nonblocking(true).unwrap();
        // Busy turn: watcher does not wake until the turn ends.
        claude
            .store
            .record_native_turn(&claude.adapter, "native", false, None)
            .unwrap();
        park_breakpoint(
            &claude.store,
            &claude.task,
            "after-explore",
            "Compare scratch/explore.html",
        );
        wake_idle(&claude.store, None, None).unwrap();
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock,
            "busy primary is not woken mid-turn"
        );
        claude.stop(&claude.store, &inbox);
        claude.after_turn();
        listener.set_nonblocking(false).unwrap();
        let content = received(&listener)[1]["message"]["content"].to_string();
        assert!(content.contains("Breakpoint review "), "{content}");
        assert!(
            content.contains("Compare scratch/explore.html"),
            "{content}"
        );

        // 2. Open-idle Codex.
        let codex = fixture("brk-codex");
        codex
            .store
            .choose_task_primary(&codex.task, "brk-codex")
            .unwrap();
        let endpoint = codex.home.path().join("codex.sock");
        {
            let conn = codex.store.conn.lock().unwrap();
            conn.execute(
                "UPDATE agent_sessions SET provider='codex',agent_endpoint=?2 WHERE id=?1",
                rusqlite::params!["brk-codex", endpoint.to_string_lossy()],
            )
            .unwrap();
        }
        codex
            .store
            .record_native_turn(&codex.adapter, "native", true, Some(0))
            .unwrap();
        park_breakpoint(
            &codex.store,
            &codex.task,
            "after-explore",
            "Codex review artifact",
        );
        let server = codex_app_server(&endpoint);
        codex.after_turn();
        let start = server.join().unwrap();
        let output = start["params"]["toolOutput"]["output"].to_string();
        assert!(output.contains("Codex review artifact"), "{output}");

        // 3. Open-idle OpenCode and Pi.
        for provider in ["opencode", "pi"] {
            let session = format!("brk-{provider}");
            let fx = fixture(&session);
            fx.store.choose_task_primary(&fx.task, &session).unwrap();
            let socket = fx.home.path().join("ext.sock");
            let messages = extension(&socket, "started\n", 1);
            fx.settle(provider, &socket);
            park_breakpoint(
                &fx.store,
                &fx.task,
                "after-explore",
                &format!("{provider} review"),
            );
            fx.after_turn();
            let text = messages.try_recv().expect(provider)["text"].to_string();
            assert!(text.contains(&format!("{provider} review")), "{text}");
        }

        // 4. Antigravity: next-turn claim while open, then held-start after quit
        //    with server restart before delivery and a failed start first.
        let agy = fixture("brk-agy");
        agy.store.choose_task_primary(&agy.task, "brk-agy").unwrap();
        {
            let conn = agy.store.conn.lock().unwrap();
            conn.execute(
                "UPDATE agent_sessions SET provider='antigravity' WHERE id='brk-agy'",
                [],
            )
            .unwrap();
        }
        park_breakpoint(
            &agy.store,
            &agy.task,
            "after-explore",
            "Agy next-turn review",
        );
        let claimed = loopflow_execution::steer::claim(
            &agy.store,
            agy.home.path(),
            &agy.adapter,
            "native",
            loopflow_execution::steer::NativeBoundary::Turn,
        )
        .unwrap()
        .expect("next-turn hook receives breakpoint");
        assert!(
            claimed.text.contains("Agy next-turn review"),
            "{}",
            claimed.text
        );
        loopflow_execution::steer::delivered(&agy.store, "brk-agy", &claimed);

        // Quit during work, then a second breakpoint arrives while server is down.
        {
            let conn = agy.store.conn.lock().unwrap();
            conn.execute(
                "UPDATE agent_sessions SET agent_ended_at=unixepoch(),agent_pid=NULL,agent_os_started_at=NULL WHERE id='brk-agy'",
                [],
            )
            .unwrap();
        }
        let second = park_breakpoint(
            &agy.store,
            &agy.task,
            "after-ship-review",
            "Agy held-start review",
        );
        let restarted = loopflow_execution::store::open_sqlite(&agy.store_path()).unwrap();
        let mut starts = Vec::new();
        start_stopped(
            &restarted,
            |_| Ok(Some("antigravity unavailable".into())),
            |session, request| {
                starts.push((session.to_string(), request));
                Ok(())
            },
        )
        .unwrap();
        assert!(starts.is_empty(), "failed readiness spawns nothing");
        assert_eq!(
            restarted.session_steers("brk-agy", 0, 8).unwrap().pending,
            1,
            "failed start leaves the breakpoint steer unread"
        );
        let manual = restarted.take_steers_to_start("brk-agy").unwrap();
        assert_eq!(manual.len(), 1);
        assert_eq!(manual[0].revision, second.as_str());
        assert!(manual[0].text.contains("Agy held-start review"));
    }
}
