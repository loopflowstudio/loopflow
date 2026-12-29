//! Record viewing off the byte path.
//!
//! Nothing here ends a conversation for want of viewers. Task cleanup ends a
//! done or abandoned Task's conversations (`ops::task::retirement`); a Desktop
//! shell's Close ends its terminal directly (`desktop::shells`).

use std::collections::HashMap;
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use anyhow::Result;

use crate::harness::exit::ExitSettlement;
use crate::process::SessionAttachment;
use crate::read_stream::{follow_revisions, RevisionFollow};
use crate::store::RecordingGap;
use loopflow_model::id::TerminalId;
use loopflow_storage::sqlite::{SqliteStore, ViewerHold};

/// Retry failed viewer writes and native attachment reads.
#[cfg(not(test))]
const POLL: Duration = Duration::from_secs(2);
#[cfg(test)]
const POLL: Duration = Duration::from_millis(100);

/// The exec'd native client whose attachment the watcher checks. Store reads
/// never run in the terminal's descriptor loop.
#[derive(Debug, Default)]
pub struct Client(Mutex<ClientState>);

#[derive(Debug, Default)]
struct ClientState {
    attached: Option<(String, SessionAttachment)>,
    departure: Option<String>,
    wake: Option<(u64, mpsc::Sender<Message>)>,
    #[cfg(test)]
    checked: Option<mpsc::Sender<bool>>,
}

impl Client {
    pub fn set(&self, record: Option<&ExitSettlement>) {
        let mut state = self.0.lock().expect("client attachment lock poisoned");
        let attached = record
            .filter(|record| record.client)
            .map(|record| (record.session.clone(), record.attachment.clone()));
        if state.attached == attached && state.departure.is_none() {
            return;
        }
        state.attached = attached;
        state.departure = None;
        if let Some((key, wake)) = &state.wake {
            let _ = wake.send(Message::Client(*key));
        }
    }

    pub fn take_departure(&self) -> Option<String> {
        self.0
            .lock()
            .expect("client attachment lock poisoned")
            .departure
            .take()
    }

    fn attached(&self) -> bool {
        self.0
            .lock()
            .expect("client attachment lock poisoned")
            .attached
            .is_some()
    }

    fn check(&self, store: &SqliteStore) -> Result<bool> {
        let attached = self
            .0
            .lock()
            .expect("client attachment lock poisoned")
            .attached
            .clone();
        let Some((session, expected)) = &attached else {
            return Ok(false);
        };
        if store.session_attachment(session)?.as_ref() == Some(expected) {
            return Ok(false);
        }
        let notice = store
            .attachment_departure(session, expected)?
            .map(|departure| {
                crate::harness::native_session::departure_notice(store, session, departure)
            })
            .transpose()?;
        let mut state = self.0.lock().expect("client attachment lock poisoned");
        if state.attached != attached {
            return Ok(false);
        }
        state.attached = None;
        state.departure = notice;
        Ok(state.departure.is_some())
    }
}

/// One thread recording viewing for every held terminal the Machine server
/// hosts. It ends once its handle and every watched execution are gone.
#[derive(Debug)]
pub struct Watcher {
    messages: mpsc::Sender<Message>,
    next: std::sync::atomic::AtomicU64,
}

/// Where one execution sends its viewing; dropping it stops the watch.
#[derive(Debug)]
pub(super) struct Viewing {
    key: u64,
    messages: mpsc::Sender<Message>,
}

impl Viewing {
    pub fn send(&self, hold: Option<ViewerHold>) {
        let _ = self.messages.send(Message::Hold(self.key, hold));
    }
}

impl Drop for Viewing {
    fn drop(&mut self) {
        let _ = self.messages.send(Message::Gone(self.key));
    }
}

#[derive(Debug)]
enum Message {
    Watch(u64, Box<Watch>),
    Hold(u64, Option<ViewerHold>),
    Gone(u64),
    Client(u64),
    Sessions,
}

impl Watcher {
    pub fn spawn() -> Self {
        let (messages, received) = mpsc::channel();
        #[cfg(any(test, feature = "test-support"))]
        let path = crate::journal::test_ledger_path();
        std::thread::Builder::new()
            .name("lifetime".into())
            .spawn(move || {
                #[cfg(any(test, feature = "test-support"))]
                if let Some(path) = path {
                    return crate::journal::with_test_ledger(path, || record(&received));
                }
                record(&received)
            })
            .expect("spawn the lifetime thread");
        Self {
            messages,
            next: std::sync::atomic::AtomicU64::new(0),
        }
    }

    /// Record `terminal`'s viewing sent through the returned handle. A host
    /// whose `client` moved to another attachment learns of it through
    /// `client` itself, after `waker` wakes its wait.
    pub fn watch(&self, terminal: TerminalId, waker: UnixStream, client: Arc<Client>) -> Viewing {
        let key = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        client
            .0
            .lock()
            .expect("client attachment lock poisoned")
            .wake = Some((key, self.messages.clone()));
        let watch = Watch {
            terminal,
            waker,
            client,
            hold: None,
            recorded: None,
            hold_failure: RecordingGap::default(),
            client_failure: RecordingGap::default(),
            client_check: false,
        };
        let _ = self.messages.send(Message::Watch(key, Box::new(watch)));
        Viewing {
            key,
            messages: self.messages.clone(),
        }
    }
}

#[derive(Debug)]
struct Watch {
    terminal: TerminalId,
    waker: UnixStream,
    client: Arc<Client>,
    hold: Option<ViewerHold>,
    /// None means no observation has been committed, including initial absence.
    recorded: Option<Option<ViewerHold>>,
    hold_failure: RecordingGap,
    client_failure: RecordingGap,
    client_check: bool,
}

impl Watch {
    fn needs_retry(&self) -> bool {
        self.recorded != Some(self.hold) || self.client_check
    }

    /// Record what changed.
    fn record(&mut self, store: &loopflow_storage::sqlite::SqliteStore) {
        if self.recorded != Some(self.hold)
            && report_result(
                &mut self.hold_failure,
                "Session viewer hold",
                store.record_viewer_hold(&self.terminal, self.hold),
            )
            .is_some()
        {
            self.recorded = Some(self.hold);
        }
        if !self.client_check {
            return;
        }
        let result = self.client.check(store);
        #[cfg(test)]
        if let Some(checked) = &self.client.0.lock().unwrap().checked {
            let _ = checked.send(result.is_ok());
        }
        if let Some(departed) =
            report_result(&mut self.client_failure, "native client attachment", result)
        {
            self.client_check = false;
            if departed {
                let _ = (&self.waker).write_all(&[1]);
            }
        }
    }
}

fn sync_follow(
    follow: &mut Option<RevisionFollow>,
    watches: &HashMap<u64, Watch>,
    path: &std::path::Path,
) {
    let Some(watch) = watches.values().find(|w| w.client.attached()) else {
        *follow = None;
        return;
    };
    follow.get_or_insert_with(|| {
        let (_, wake) = watch
            .client
            .0
            .lock()
            .expect("client attachment lock poisoned")
            .wake
            .clone()
            .expect("registered client has a wake sender");
        follow_revisions(path, move |previous, next| {
            if previous.map(|r| r.sessions) != next.map(|r| r.sessions) {
                let _ = wake.send(Message::Sessions);
            }
        })
    });
}

fn record(received: &mpsc::Receiver<Message>) {
    let mut watches: HashMap<u64, Watch> = HashMap::new();
    let mut store = None;
    let mut follow = None;
    let mut store_failure = RecordingGap::default();
    loop {
        let message = if watches.values().any(Watch::needs_retry) {
            received.recv_timeout(POLL)
        } else {
            received
                .recv()
                .map_err(|_| mpsc::RecvTimeoutError::Disconnected)
        };
        let mut apply = |message| match message {
            Message::Watch(key, mut watch) => {
                watch.client_check = watch.client.attached();
                watches.insert(key, *watch);
            }
            Message::Hold(key, hold) => {
                if let Some(watch) = watches.get_mut(&key) {
                    watch.hold = hold;
                }
            }
            Message::Gone(key) => {
                if let Some(watch) = watches.remove(&key) {
                    watch
                        .client
                        .0
                        .lock()
                        .expect("client attachment lock poisoned")
                        .wake = None;
                }
            }
            Message::Client(key) => {
                if let Some(watch) = watches.get_mut(&key) {
                    watch.client_check = watch.client.attached();
                }
            }
            Message::Sessions => {
                for watch in watches.values_mut() {
                    watch.client_check = watch.client.attached();
                }
            }
        };
        match message {
            Ok(message) => apply(message),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
        for message in received.try_iter() {
            apply(message);
        }
        if store.is_none() {
            store = report_result(
                &mut store_failure,
                "Session store",
                crate::journal::ledger_db_path()
                    .and_then(|path| crate::store::open_sqlite(&path).map(|store| (path, store))),
            );
        }
        let Some((path, store)) = store.as_ref() else {
            continue;
        };
        // Subscribe before checking so a departure during the read is observed.
        sync_follow(&mut follow, &watches, path);
        for watch in watches.values_mut() {
            watch.record(store);
        }
        sync_follow(&mut follow, &watches, path);
    }
}

/// Each operation keeps its own gap until that operation succeeds.
fn report_result<T>(
    gap: &mut RecordingGap,
    what: &str,
    result: Result<T, impl std::fmt::Display>,
) -> Option<T> {
    result
        .inspect(|_| gap.recovered())
        .inspect_err(|error| gap.note(what, error))
        .ok()
}

#[cfg(test)]
mod tests {
    use crate::process::attachment;

    use loopflow_model::id::TerminalId;
    use loopflow_storage::sqlite::ViewerHold;
    use std::time::{Duration, Instant};

    #[test]
    fn viewer_state_retries_after_a_store_failure_without_another_viewer_change() {
        let guard = crate::journal::TestLedgerGuard::new();
        let store = crate::journal::process_ledger().unwrap();
        let terminal = TerminalId::new();
        store.create_terminal(&terminal, "build").unwrap();
        let db = guard.home().join("loopflow.db");
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TRIGGER reject_viewer_change BEFORE UPDATE OF viewed ON held_terminals
            BEGIN SELECT RAISE(FAIL, 'temporary viewer write failure'); END;",
        )
        .unwrap();
        let (messages, received) = std::sync::mpsc::channel();
        let watcher = super::Watcher {
            messages,
            next: std::sync::atomic::AtomicU64::new(0),
        };
        let recorder = std::thread::spawn(move || {
            crate::journal::with_test_ledger(db, || super::record(&received))
        });
        let (_wake, waker) = std::os::unix::net::UnixStream::pair().unwrap();
        let viewing = watcher.watch(terminal.clone(), waker, std::sync::Arc::default());
        viewing.send(Some(ViewerHold::Viewed(123)));
        std::thread::sleep(super::POLL * 2);
        let read = || {
            conn.query_row(
                "SELECT viewer_hold_at FROM held_terminals WHERE id=?1",
                [&terminal],
                |r| r.get::<_, Option<i64>>(0),
            )
            .unwrap()
        };
        assert_eq!(read(), None);
        conn.execute_batch("DROP TRIGGER reject_viewer_change")
            .unwrap();
        // Retries come every POLL; the deadline only bounds a broken retry.
        let deadline = Instant::now() + Duration::from_secs(5);
        while read().is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(read(), Some(123));
        // After recovery the recorder waits for changes; departure must wake it.
        viewing.send(Some(ViewerHold::Absent(124)));
        let deadline = Instant::now() + Duration::from_secs(5);
        while read() != Some(124) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        drop(viewing);
        drop(watcher);
        recorder.join().unwrap();
        assert_eq!(read(), Some(124));
    }

    fn attached_client(
        store: &super::SqliteStore,
    ) -> (super::Client, String, super::SessionAttachment) {
        use super::{Client, ClientState};
        let session = store.test_session("moving", &crate::session_record::new_artifact_key());
        let attachment = attachment::claim_session_attachment(
            store,
            &session.id,
            None,
            &store.test_lf_process(),
        )
        .unwrap();
        let client = Client(std::sync::Mutex::new(ClientState {
            attached: Some((session.id.to_string(), attachment.clone())),
            departure: None,
            checked: None,
            wake: None,
        }));
        (client, session.id.to_string(), attachment)
    }

    #[test]
    fn release_without_a_move_leaves_the_exit_to_the_child() {
        let home = tempfile::tempdir().unwrap();
        let store = crate::store::opening::open_ephemeral(&home.path().join("db")).unwrap();
        let (client, session, attachment) = attached_client(&store);
        attachment::finish_session_attachment(
            &store,
            &session,
            &attachment,
            "interrupted",
            None,
            || Ok(false),
        )
        .unwrap();
        assert!(!client.check(&store).unwrap());
        assert!(!client.attached());
        assert!(client.take_departure().is_none());
    }

    fn attach(client: &super::Client, session: &str, attachment: &super::SessionAttachment) {
        client.set(Some(&super::ExitSettlement {
            session: session.to_owned(),
            attachment: attachment.clone(),
            provider: "codex".into(),
            client: true,
            cwd: std::env::temp_dir(),
            capture_key: None,
        }));
    }

    #[test]
    fn idle_client_only_checks_on_session_changes_and_releases_its_listener() {
        use std::io::Read;
        use std::sync::{mpsc, Arc};
        let guard = crate::journal::TestLedgerGuard::new();
        let db = guard.home().join("loopflow.db");
        let store = crate::journal::process_ledger().unwrap();
        let (client, session, attachment) = attached_client(&store);
        let client = Arc::new(client);
        let (checked, checks) = mpsc::channel();
        client.0.lock().unwrap().checked = Some(checked);
        let terminal = TerminalId::new();
        store.create_terminal(&terminal, "build").unwrap();
        let (mut wake, waker) = super::UnixStream::pair().unwrap();
        let timeout = Duration::from_secs(5);
        wake.set_read_timeout(Some(timeout)).unwrap();
        let wait_for_unsubscribe = || {
            let deadline = Instant::now() + timeout;
            while crate::read_stream::has_revision_listener(&db) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(!crate::read_stream::has_revision_listener(&db));
        };
        let watcher = super::Watcher::spawn();
        let viewing = watcher.watch(terminal, waker, client.clone());
        assert!(checks.recv_timeout(timeout).unwrap());
        assert!(crate::read_stream::has_revision_listener(&db));
        client.set(None);
        wait_for_unsubscribe();
        attach(&client, &session, &attachment);
        assert!(checks.recv_timeout(timeout).unwrap());
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'",
                [],
            )
            .unwrap();
        assert_eq!(
            checks.recv_timeout(super::POLL * 4),
            Err(mpsc::RecvTimeoutError::Timeout)
        );
        attachment::finish_session_attachment(
            &store,
            &session,
            &attachment,
            "completed",
            Some(&crate::process::Departure::Terminal {
                to: Some("tmux %9".into()),
            }),
            || Ok(true),
        )
        .unwrap();
        wake.read_exact(&mut [0]).unwrap();
        assert!(checks.recv_timeout(timeout).unwrap());
        assert!(client
            .take_departure()
            .unwrap()
            .contains("moved to tmux %9"));
        assert!(client.take_departure().is_none());
        wait_for_unsubscribe();
        drop(viewing);
        drop(watcher);
        assert_eq!(wake.read(&mut [0]).unwrap(), 0);
        assert!(client.0.lock().unwrap().wake.is_none());
    }

    #[test]
    fn failed_client_check_retries_without_a_revision_then_goes_quiet() {
        use std::sync::{mpsc, Arc};
        let _guard = crate::journal::TestLedgerGuard::new();
        let store = crate::journal::process_ledger().unwrap();
        let (client, session, attachment) = attached_client(&store);
        let (checked, checks) = mpsc::channel();
        client.0.lock().unwrap().checked = Some(checked);
        let terminal = TerminalId::new();
        store.create_terminal(&terminal, "build").unwrap();
        let (_wake, waker) = super::UnixStream::pair().unwrap();
        let watcher = super::Watcher::spawn();
        let client = Arc::new(client);
        let _viewing = watcher.watch(terminal, waker, client.clone());
        let timeout = Duration::from_secs(5);
        // Open the ledger before making just the attachment query fail.
        assert!(checks.recv_timeout(timeout).unwrap());
        client.set(None);
        let revision = store.revisions().unwrap().sessions;
        store
            .conn
            .lock()
            .unwrap()
            .execute_batch("ALTER TABLE agent_sessions RENAME TO agent_sessions_unavailable")
            .unwrap();
        attach(&client, &session, &attachment);
        assert!(!checks.recv_timeout(timeout).unwrap());
        store
            .conn
            .lock()
            .unwrap()
            .execute_batch("ALTER TABLE agent_sessions_unavailable RENAME TO agent_sessions")
            .unwrap();
        let deadline = Instant::now() + timeout;
        while !checks
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap()
        {}
        assert_eq!(revision, store.revisions().unwrap().sessions);
        assert_eq!(
            checks.recv_timeout(super::POLL * 4),
            Err(mpsc::RecvTimeoutError::Timeout)
        );
    }
}
