use std::fs::{self, OpenOptions};
use std::io::Write;
use std::sync::atomic::AtomicUsize;

use loopflow_model::chat::types::Lifecycle;
use loopflow_model::contract::TranscriptItemContent;
use serde_json::json;

use super::*;

const REQUEST: &str = r#"{"type":"user","userType":"external","message":{"content":"go"}}"#;
const CALL: &str = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t","name":"shell","input":{}}]}}"#;
const RESULT: &str = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t","content":"done"}]}}"#;

fn tool(tail: &TranscriptTail) -> &loopflow_model::contract::TranscriptItem {
    tail.page
        .as_ref()
        .unwrap()
        .turns
        .iter()
        .flat_map(|turn| &turn.items)
        .find(|item| matches!(&item.content, TranscriptItemContent::Tool { .. }))
        .unwrap()
}

#[derive(Default)]
struct Wakes(AtomicUsize);

impl FactWatcher for Wakes {
    fn wake(&self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn transcript_hint_and_partial_retry_wake_shared_readers_without_a_ledger_write() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("file.jsonl");
    fs::write(&path, format!("{REQUEST}\n{CALL}\n")).unwrap();
    let source = Source::File(path.clone());
    let cache = Arc::new(Cache::default());
    let read = || transcript_tail(HarnessKind::Claude, &source);
    let clients = std::thread::scope(|scope| {
        (0..8)
            .map(|_| scope.spawn(|| cache.capture(read)))
            .collect::<Vec<_>>()
            .into_iter()
            .map(|client| client.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(cache.held_facts(), 1);
    assert!(clients
        .iter()
        .all(|(tail, _)| Arc::ptr_eq(tail, &clients[0].0)));

    let (start, finish) = RESULT.split_at(RESULT.len() / 2);
    let mut writer = OpenOptions::new().append(true).open(&path).unwrap();
    writer.write_all(start.as_bytes()).unwrap();
    cache.refresh_local();
    assert!(clients.iter().all(|(_, held)| !held.changed()));
    cache.hint_transcripts(Some(&[path].into()), false);
    let at = SystemTime::now() + TRANSCRIPT_HINTED;
    cache.refresh_due_at(at);
    assert!(clients.iter().all(|(_, held)| held.changed()));
    let (partial, held) = cache.capture(read);
    assert!(partial.page.as_ref().unwrap().window.trailing_partial);
    let pending = tool(&partial);
    assert!(matches!(
        pending.content,
        TranscriptItemContent::Tool {
            status: Lifecycle::Running,
            ..
        }
    ));

    // No second filesystem hint. Completing an in-flight record is reconciled
    // at the partial-line rate, not at the ordinary thirty-second rate.
    writeln!(writer, "{finish}").unwrap();
    cache.refresh_due_at(at + TRANSCRIPT_HINTED);
    assert!(held.changed());
    let (complete, held) = cache.capture(read);
    let settled = tool(&complete);
    assert_eq!(settled.key, pending.key);
    assert!(matches!(
        settled.content,
        TranscriptItemContent::Tool {
            status: Lifecycle::Completed,
            ..
        }
    ));
    assert!(!complete.page.as_ref().unwrap().window.trailing_partial);
    cache.refresh_due_at(at + Duration::from_secs(31));
    assert!(
        !held.changed(),
        "an idle reconciliation has no replacement frame"
    );
}

#[test]
fn opencode_transcript_wal_content_wakes_held_readers_and_is_fresh_unheld() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("opencode.db");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "PRAGMA journal_mode=WAL;
         CREATE TABLE session_message(id TEXT PRIMARY KEY, session_id TEXT,
             type TEXT, seq INTEGER, time_updated INTEGER, data TEXT);
         CREATE UNIQUE INDEX session_message_session_seq_idx ON session_message(session_id, seq);",
    )
    .unwrap();
    let message = |status| {
        json!({
        "time":{"created":1000}, "finish":"tool-calls",
        "content":[{"type":"tool","id":"call","name":"shell","state":{"status":status,"input":{},"content":[{"text":"done"}]}}]
    }).to_string()
    };
    db.execute(
        "INSERT INTO session_message VALUES('m','s','assistant',1,1000,?1)",
        [message("running")],
    )
    .unwrap();
    let source = Source::OpenCode {
        store: path,
        id: "s".into(),
    };
    let cache = Arc::new(Cache::default());
    let read = || transcript_tail(HarnessKind::OpenCode, &source);
    let wakes = Arc::new(Wakes::default());
    let watcher: Arc<dyn FactWatcher> = wakes.clone();
    let (start, held) = cache.capture_for(Arc::downgrade(&watcher), read);
    db.execute("UPDATE session_message SET data=?1", [message("completed")])
        .unwrap();
    cache.refresh_due_at(SystemTime::now() + Duration::from_secs(5));
    assert!(held.changed());
    assert_eq!(wakes.0.load(Ordering::Relaxed), 1);
    let done = cache.read_once(read);
    assert_eq!(tool(&done).key, tool(&start).key);
    assert_eq!(
        done.page.as_ref().unwrap().window,
        start.page.as_ref().unwrap().window
    );
    assert!(matches!(
        tool(&done).content,
        TranscriptItemContent::Tool {
            status: Lifecycle::Completed,
            ..
        }
    ));

    db.execute("UPDATE session_message SET data=?1", [message("running")])
        .unwrap();
    drop(held);
    let (again, repeated) = cache.read_once(|| (read(), read()));
    assert!(Arc::ptr_eq(&again, &repeated));
    assert_eq!(start, again);
    assert_eq!(cache.held_facts(), 0);
}
