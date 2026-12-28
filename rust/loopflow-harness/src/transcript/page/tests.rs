use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

use loopflow_model::chat::types::Lifecycle;
use loopflow_model::contract::{
    TranscriptToolEffect, TranscriptToolSubject, TranscriptToolSubjectKind, UnixSeconds,
};
use serde_json::{json, Value};
use tempfile::tempdir;

use super::*;

fn append(path: &Path, rows: impl IntoIterator<Item = Value>) {
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    for row in rows {
        writeln!(file, "{row}").unwrap();
    }
}

fn page(
    harness: HarnessKind,
    source: &Source,
    items: usize,
    before: Option<&str>,
) -> RawTranscriptPage {
    read_page(
        harness,
        source,
        &PageRequest {
            before,
            items,
            ..PageRequest::default()
        },
    )
    .unwrap()
}

fn items(page: &RawTranscriptPage) -> impl Iterator<Item = &TranscriptItem> {
    page.turns.iter().flat_map(|turn| &turn.items)
}

fn recover(harness: HarnessKind, source: &Source, body: &TranscriptText) -> String {
    let mut assembled = body.text.clone();
    let mut next = body.more.clone();
    while let Some(more) = next {
        let chunk = read_chunk(harness, source, &more).unwrap();
        assert_eq!(chunk.offset, assembled.len() as u64);
        assert_eq!(chunk.total_bytes, body.total_bytes);
        assert!(chunk.text.len() <= CHUNK_BYTES);
        assembled.push_str(&chunk.text);
        next = chunk.more;
    }
    assert_eq!(assembled.len() as u64, body.total_bytes);
    assembled
}

fn entry(id: &str, parent: Option<&str>, message: Value) -> Value {
    json!({"type":"message","id":id,"parentId":parent,"message":message})
}

#[test]
fn verification_tools_keep_only_provider_exit_evidence() {
    let cases = [
        (
            HarnessKind::Claude,
            vec![
                json!({"type":"user","userType":"external","uuid":"u","message":{"content":"go"}}),
                json!({"type":"assistant","uuid":"a","message":{"content":[{"type":"tool_use","id":"call","name":"Bash","input":{"command":"cargo test"}}]}}),
                json!({"type":"user","uuid":"r","message":{"content":[{"type":"tool_result","tool_use_id":"call","content":"Exit code: 0\nOutput:\ndone"}]}}),
            ],
            None,
        ),
        (
            HarnessKind::Codex,
            vec![
                json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"t"}}),
                json!({"type":"response_item","payload":{"type":"function_call","call_id":"call","name":"exec_command","arguments":"{\"cmd\":\"cargo test\"}"}}),
                json!({"type":"response_item","payload":{"type":"function_call_output","call_id":"call",
                "output":"Chunk ID: d42\nWall time: 0.1 seconds\nProcess exited with code 0\nFinal output:\nExit code: 7"}}),
            ],
            Some(0),
        ),
        (
            HarnessKind::Antigravity,
            vec![
                json!({"type":"USER_INPUT","step_index":1,"content":"go"}),
                json!({"type":"PLANNER_RESPONSE","step_index":2,"tool_calls":[{"name":"run_command","args":{"CommandLine":"cargo test"}}]}),
                json!({"type":"GENERIC","step_index":3,"status":"DONE","content":"Command exited with code 101.\n\nCommand output:\nfailed"}),
            ],
            Some(101),
        ),
        (
            HarnessKind::Pi,
            vec![
                entry("u", None, json!({"role":"user","content":"go"})),
                entry(
                    "a",
                    Some("u"),
                    json!({"role":"assistant","stopReason":"toolUse",
                "content":[{"type":"toolCall","id":"call","name":"bash","arguments":{"command":"cargo test"}}]}),
                ),
                entry(
                    "r",
                    Some("a"),
                    json!({"role":"toolResult","toolCallId":"call","isError":true,"content":"Tool denied"}),
                ),
            ],
            None,
        ),
    ];
    let dir = tempdir().unwrap();
    let assert_exit = |harness, source: &Source, expected| {
        let page = page(harness, source, PAGE_ITEMS, None);
        let tool = items(&page).find_map(|item| match &item.content {
            TranscriptItemContent::Tool {
                effect: TranscriptToolEffect::Runs,
                exit_code,
                ..
            } => Some(*exit_code),
            _ => None,
        });
        assert_eq!(tool, Some(expected), "{harness:?}");
    };
    for (harness, rows, expected) in cases {
        let file = dir.path().join(format!("{harness:?}.jsonl"));
        append(&file, rows);
        assert_exit(harness, &Source::File(file), expected);
    }
    let store = dir.path().join("opencode.db");
    let db = opencode_store(&store);
    opencode_message(&db, 0, "user", json!({"text":"go","time":{"created":1000}}));
    opencode_message(
        &db,
        1,
        "assistant",
        json!({
            "time":{"created":1000}, "finish":"tool-calls", "content":[
                {"type":"tool","id":"call","name":"bash","state":{
                    "input":{"command":"cargo test"},"status":"completed","output":"done".repeat(160_000),
                    "metadata":{"metadata":{"exit":4}}}}
            ]
        }),
    );
    assert_exit(
        HarnessKind::OpenCode,
        &Source::OpenCode {
            store,
            id: "session".into(),
        },
        Some(4),
    );
}

#[test]
fn jsonl_readers_keep_tool_keys_when_outputs_arrive_and_page_multiple_parts() {
    let output = "🦊€\t".repeat(20_000);
    let cases = [
        (
            HarnessKind::Claude,
            vec![
                json!({"type":"user","userType":"external","uuid":"u","message":{"content":"go"}}),
                json!({"type":"assistant","uuid":"a","message":{"content":[{"type":"text","text":"working"},{"type":"tool_use","id":"call","name":"read","input":{"path":"file"}}]}}),
            ],
            json!({"type":"user","uuid":"r","message":{"content":[{"type":"tool_result","tool_use_id":"call","content":output}]}}),
        ),
        (
            HarnessKind::Codex,
            vec![
                json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"turn"}}),
                json!({"type":"response_item","payload":{"type":"message","role":"user","content":"go"}}),
                json!({"type":"response_item","payload":{"type":"message","role":"assistant","content":"working"}}),
                json!({"type":"response_item","payload":{"type":"function_call","call_id":"call","name":"read","arguments":"{}"}}),
            ],
            json!({"type":"response_item","payload":{"type":"function_call_output","call_id":"call","output":output}}),
        ),
        (
            HarnessKind::Antigravity,
            vec![
                json!({"type":"USER_INPUT","step_index":1,"content":"go"}),
                json!({"type":"PLANNER_RESPONSE","step_index":2,"content":"working","tool_calls":[{"name":"read","args":{}}]}),
            ],
            json!({"type":"GENERIC","step_index":3,"status":"DONE","content":output}),
        ),
        (
            HarnessKind::Pi,
            vec![
                entry("u", None, json!({"role":"user","content":"go"})),
                entry(
                    "a",
                    Some("u"),
                    json!({"role":"assistant","stopReason":"toolUse","content":[{"type":"text","text":"working"},{"type":"toolCall","id":"call","name":"read","arguments":{}}]}),
                ),
            ],
            entry(
                "r",
                Some("a"),
                json!({"role":"toolResult","toolCallId":"call","content":output}),
            ),
        ),
    ];
    for (harness, pending_rows, result) in cases {
        let dir = tempdir().unwrap();
        let path = dir.path().join("transcript.jsonl");
        append(&path, pending_rows);
        let source = Source::File(path.clone());
        let pending = page(harness, &source, 1, None);
        let pending_tool = items(&pending).next().unwrap();
        assert!(matches!(
            pending_tool.content,
            TranscriptItemContent::Tool {
                status: Lifecycle::Running,
                output: None,
                ..
            }
        ));
        let older = pending.window.older.as_deref().unwrap();
        let previous = page(harness, &source, 2, Some(older));
        assert_eq!(items(&previous).count(), 2, "{harness:?}");
        assert!(previous.window.older.is_none());
        assert!(previous.turns[0].key.is_some());
        assert!(pending.turns[0].key.is_none());
        assert!(pending.turns[0].usage.is_none());

        let encoded = result.to_string();
        let split = encoded.floor_char_boundary(encoded.len() / 2);
        let mut writer = OpenOptions::new().append(true).open(&path).unwrap();
        writer.write_all(&encoded.as_bytes()[..split]).unwrap();
        let partial = page(harness, &source, 1, None);
        assert!(partial.window.trailing_partial);
        assert_eq!(partial.turns, pending.turns);
        writer.write_all(&encoded.as_bytes()[split..]).unwrap();
        writeln!(writer).unwrap();

        let settled = page(harness, &source, 1, None);
        assert!(!settled.window.trailing_partial);
        let tool = items(&settled).next().unwrap();
        assert_eq!(tool.key, pending_tool.key, "{harness:?}");
        let TranscriptItemContent::Tool {
            status: Lifecycle::Completed,
            output: Some(body),
            ..
        } = &tool.content
        else {
            panic!("{harness:?} left the tool unresolved");
        };
        assert!(body.text.len() <= PREVIEW_BYTES);
        assert_eq!(recover(harness, &source, body), output, "{harness:?}");
        assert_eq!(page(harness, &source, 2, Some(older)).turns, previous.turns);
    }
}

#[test]
fn a_long_turn_pages_by_actual_encoded_bytes_without_skipping_items() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("transcript.jsonl");
    let source = Source::File(path.clone());
    let harness = HarnessKind::Codex;
    let big = "x".repeat(34 * 1024);
    let escaped = "\u{0001}".repeat(34 * 1024);
    append(
        &path,
        [
            json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"long"},"timestamp":"2026-12-05T18:10:04Z"}),
        ],
    );
    let rows = (0..1_025).flat_map(|id| [
        json!({"type":"response_item","payload":{"type":"function_call","call_id":id.to_string(),"name":"shell","arguments":"{}"}}),
        json!({"type":"response_item","payload":{"type":"function_call_output","call_id":id.to_string(),
            "output": if id >= 1_012 { escaped.as_str() } else if id % 50 == 0 { big.as_str() } else { "done" } }}),
    ]);
    append(&path, rows);
    let tail = page(harness, &source, PAGE_ITEMS, None);
    assert!(items(&tail).count() < PAGE_ITEMS);
    assert!(tail.turns[0].key.is_none());
    assert!(tail.turns[0].started_at.is_none());
    assert!(tail.turns[0].usage.is_none());

    let mut ids = HashSet::new();
    let mut next = Some(tail);
    while let Some(current) = next {
        assert!(serde_json::to_vec(&current).unwrap().len() <= PAGE_BYTES);
        for item in items(&current) {
            assert!(ids.insert(item.key.clone()));
        }
        next = current
            .window
            .older
            .as_deref()
            .map(|before| page(harness, &source, PAGE_ITEMS, Some(before)));
        if next.is_none() {
            assert!(current.turns.first().unwrap().key.is_some());
        }
    }
    assert_eq!(ids.len(), 1_025);

    // Control characters expand to six bytes on the wire. Enforce the actual
    // serialized limit, not the sum of unescaped text lengths.
    let tail = read_page(
        harness,
        &source,
        &PageRequest {
            bytes: 1_300,
            ..PageRequest::default()
        },
    )
    .unwrap();
    assert_eq!(items(&tail).count(), 1);
    assert!(serde_json::to_vec(&tail).unwrap().len() <= 1_300);
}

#[test]
fn a_pi_fork_expires_page_and_chunk_tokens_but_a_plain_append_does_not() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("transcript.jsonl");
    let source = Source::File(path.clone());
    let harness = HarnessKind::Pi;
    append(
        &path,
        [
            json!({"type":"session","id":"pi","version":3}),
            entry("u", None, json!({"role":"user","content":"go"})),
            entry(
                "a",
                Some("u"),
                json!({"role":"assistant","content":[{"type":"text","text":"🦊".repeat(2_000)}]}),
            ),
        ],
    );
    let first = page(harness, &source, 1, None);
    let before = first.window.older.as_deref().unwrap();
    let TranscriptItemContent::Message { body, .. } = &items(&first).next().unwrap().content else {
        panic!("expected reply")
    };
    let more = body.more.as_deref().unwrap();
    append(
        &path,
        [entry(
            "b",
            Some("a"),
            json!({"role":"assistant","content":[{"type":"text","text":"appended"}]}),
        )],
    );
    let appended = page(harness, &source, 3, None);
    assert_eq!(appended.window.source_gen, first.window.source_gen);
    assert!(read_chunk(harness, &source, more).is_ok());
    assert_eq!(items(&page(harness, &source, 1, Some(before))).count(), 1);

    append(
        &path,
        [entry(
            "c",
            Some("u"),
            json!({"role":"assistant","content":[{"type":"text","text":"forked"}]}),
        )],
    );
    let forked = page(harness, &source, 3, None);
    assert_ne!(forked.window.source_gen, first.window.source_gen);
    assert_eq!(items(&forked).count(), 2);
    assert!(read_page(
        harness,
        &source,
        &PageRequest {
            before: Some(before),
            ..PageRequest::default()
        }
    )
    .unwrap_err()
    .is::<CursorExpired>());
    assert!(read_chunk(harness, &source, more)
        .unwrap_err()
        .is::<CursorExpired>());
}

#[test]
fn jsonl_invalid_and_oversized_rows_are_not_an_empty_conversation() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("transcript.jsonl");
    let source = Source::File(path.clone());
    let harness = HarnessKind::Codex;
    fs::write(&path, b"{garbage}\n").unwrap();
    assert!(read_page(harness, &source, &PageRequest::default()).is_err());
    fs::write(&path, b"{").unwrap();
    let partial = page(harness, &source, 64, None);
    assert!(partial.window.trailing_partial);
    assert!(partial.turns.is_empty());
    fs::write(&path, b"").unwrap();
    append(
        &path,
        [
            json!({"type":"response_item","payload":{"type":"message","role":"assistant","content":"after"}}),
            json!({"type":"response_item","payload":{"type":"message","role":"assistant","content":"x".repeat(16 * 1024 * 1024)}}),
        ],
    );
    let tail = page(harness, &source, 2, None);
    assert_eq!(items(&tail).count(), 1);
    assert!(
        matches!(items(&tail).next().unwrap().content, TranscriptItemContent::OmittedRecord { source_bytes, .. } if source_bytes > 16 * 1024 * 1024)
    );
    let older = page(harness, &source, 2, tail.window.older.as_deref());
    assert!(matches!(&items(&older).next().unwrap().content,
        TranscriptItemContent::Message { body, .. } if body.text == "after"
    ));
    assert!(older.window.older.is_none());
}

#[test]
fn rewriting_or_truncating_a_file_expires_tokens_even_if_the_first_row_stays() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("transcript.jsonl");
    let source = Source::File(path.clone());
    let harness = HarnessKind::Codex;
    append(
        &path,
        [
            json!({"type":"response_item","payload":{"type":"message","role":"assistant","content":"first"}}),
            json!({"type":"response_item","payload":{"type":"message","role":"assistant","content":"x".repeat(8000)}}),
        ],
    );
    let original = fs::read(&path).unwrap();
    let tail = page(harness, &source, 1, None);
    let before = tail.window.older.as_deref().unwrap();
    let TranscriptItemContent::Message { body, .. } = &items(&tail).next().unwrap().content else {
        panic!("expected reply");
    };
    let more = body.more.as_deref().unwrap();
    append(
        &path,
        [json!({"type":"event_msg","payload":{"type":"task_complete"}})],
    );
    assert!(read_chunk(harness, &source, more).is_ok());
    assert!(read_page(
        harness,
        &source,
        &PageRequest {
            before: Some(before),
            ..PageRequest::default()
        }
    )
    .is_ok());

    let length = original.len();
    let mut rewritten = original.clone();
    rewritten[length - 100] = b'y';
    fs::write(&path, &rewritten).unwrap();
    for bytes in [&rewritten[..], &original[..length - 1]] {
        fs::write(&path, bytes).unwrap();
        assert!(read_chunk(harness, &source, more)
            .unwrap_err()
            .is::<CursorExpired>());
        assert!(read_page(
            harness,
            &source,
            &PageRequest {
                before: Some(before),
                ..PageRequest::default()
            }
        )
        .unwrap_err()
        .is::<CursorExpired>());
    }
}

fn opencode_store(path: &Path) -> rusqlite::Connection {
    let db = rusqlite::Connection::open(path).unwrap();
    db.execute_batch(
        "PRAGMA journal_mode=WAL;
         CREATE TABLE session_message(id TEXT PRIMARY KEY, session_id TEXT NOT NULL,
             type TEXT NOT NULL, seq INTEGER NOT NULL, time_updated INTEGER NOT NULL, data TEXT NOT NULL);
         CREATE UNIQUE INDEX session_message_session_seq_idx ON session_message(session_id, seq);",
    )
    .unwrap();
    db
}

fn opencode_message(db: &rusqlite::Connection, seq: i64, kind: &str, data: Value) {
    db.execute(
        "INSERT INTO session_message VALUES(?1,'session',?2,?3,1000,?4)",
        rusqlite::params![format!("msg_{seq}"), kind, seq, data.to_string()],
    )
    .unwrap();
}

#[test]
fn opencode_wal_updates_keep_tool_identity_while_sqlite_slices_large_fields() {
    let dir = tempdir().unwrap();
    let store = dir.path().join("opencode.db");
    let db = opencode_store(&store);
    let source = Source::OpenCode {
        store,
        id: "session".into(),
    };
    let harness = HarnessKind::OpenCode;
    opencode_message(&db, 0, "user", json!({"text":"go","time":{"created":1000}}));
    let assistant = |state| {
        json!({
            "time":{"created":1000}, "finish":"tool-calls",
            "content": [
                {"type":"text","text":"  "},
                {"type":"text","text":"running a command"},
                {"type":"tool","id":"call","name":"shell","state":state}
            ]
        })
    };
    let small_input = "🦊€".repeat(1_200);
    opencode_message(
        &db,
        1,
        "assistant",
        assistant(json!({"status":"running","input":small_input})),
    );
    let pending = page(harness, &source, 1, None);
    let tool = items(&pending).next().unwrap();
    let TranscriptItemContent::Tool {
        status: Lifecycle::Running,
        input: Some(input),
        ..
    } = &tool.content
    else {
        panic!("expected a running tool")
    };
    assert_eq!(recover(harness, &source, input), small_input);

    // The native completed shape uses content blocks. Escapes, NUL, multi-byte
    // boundaries and the newlines between blocks are part of the byte count.
    let block = "€🦊\u{0000}\n".repeat(65_537);
    let long_input = format!("{{\"command\":\"{}\"}}", "🦊".repeat(35_001));
    db.execute(
        "UPDATE session_message SET data=?1,time_updated=2000 WHERE seq=1",
        [assistant(json!({
            "status":"completed",
            "input":{"command":"🦊".repeat(35_001)},
            "content":[{"text":block},{"ignored":true},{"text":""},{"text":"last"}]
        }))
        .to_string()],
    )
    .unwrap();
    let settled = page(harness, &source, 1, None);
    let done = items(&settled).next().unwrap();
    assert_eq!(settled.window.source_gen, pending.window.source_gen);
    assert_eq!(settled.window.last_written_at, Some(UnixSeconds(2)));
    assert_eq!(done.key, tool.key);
    assert_eq!(done.key.part_ordinal, 2);
    assert_eq!(done.key.record_locator, "1");
    assert!(read_chunk(harness, &source, input.more.as_deref().unwrap())
        .unwrap_err()
        .is::<CursorExpired>());
    let TranscriptItemContent::Tool {
        status: Lifecycle::Completed,
        input: Some(input),
        output: Some(output),
        ..
    } = &done.content
    else {
        panic!("expected the resolved tool")
    };
    assert!(output.text.len() <= PREVIEW_BYTES);
    assert_eq!(
        recover(harness, &source, output),
        format!("{block}\n\nlast")
    );
    assert_eq!(recover(harness, &source, input), long_input);
    let mut bad = Cursor::parse(output.more.as_deref().unwrap()).unwrap();
    bad.kind = CursorKind::More {
        field: Field::Output,
        offset: 1,
    };
    assert!(read_chunk(harness, &source, &bad.token())
        .unwrap_err()
        .is::<CursorExpired>());

    let older = settled.window.older.as_deref().unwrap();
    let previous = page(harness, &source, 2, Some(older));
    assert_eq!(pending.window.older.as_deref(), Some(older));
    assert_eq!(
        items(&previous)
            .map(|item| item.key.part_ordinal)
            .collect::<Vec<_>>(),
        [0, 1]
    );
    assert!(previous.window.older.is_none());

    opencode_message(
        &db,
        2,
        "assistant",
        json!({"content":[{"type":"text","text":"done"}]}),
    );
    assert_eq!(page(harness, &source, 2, Some(older)).turns, previous.turns);
    // Removing the tail at issue time invalidates even a cursor pointing at a surviving row.
    let token = page(harness, &source, 2, None).window.older.unwrap();
    db.execute("DELETE FROM session_message WHERE seq=2", [])
        .unwrap();
    assert!(read_page(
        harness,
        &source,
        &PageRequest {
            before: Some(&token),
            ..PageRequest::default()
        }
    )
    .unwrap_err()
    .is::<CursorExpired>());
}

#[test]
fn opencode_pages_inside_one_giant_row_without_skipping_parts_or_older_rows() {
    let dir = tempdir().unwrap();
    let store = dir.path().join("opencode.db");
    let db = opencode_store(&store);
    let source = Source::OpenCode {
        store,
        id: "session".into(),
    };
    let harness = HarnessKind::OpenCode;
    let user = format!(
        "{}<lf:some-context>{}",
        " 🦊€".repeat(1_500),
        "private".repeat(100_000)
    );
    opencode_message(&db, 0, "user", json!({"text":user}));
    let body = format!("{}🦊", " ".repeat(4_100));
    let content: Vec<_> = (0..300)
        .map(|index| {
            if index == 10 {
                json!({"type":"reasoning","text":" ".repeat(5_000)})
            } else {
                json!({"type":"text","text":format!("{body} {index}")})
            }
        })
        .collect();
    opencode_message(&db, 1, "assistant", json!({"content":content}));

    let mut paged = Vec::new();
    let mut before = None;
    for _ in 0..20 {
        let current = page(harness, &source, PAGE_ITEMS, before.as_deref());
        assert!(serde_json::to_vec(&current).unwrap().len() <= PAGE_BYTES);
        for item in items(&current).collect::<Vec<_>>().into_iter().rev() {
            if item.key.record_locator == "1" {
                if item.key.part_ordinal == 299 {
                    let TranscriptItemContent::Message { body: text, .. } = &item.content else {
                        panic!("expected text")
                    };
                    assert_eq!(text.text, " ".repeat(PREVIEW_BYTES));
                    assert_eq!(recover(harness, &source, text), format!("{body} 299"));
                }
                paged.push(item.key.part_ordinal);
            } else {
                let TranscriptItemContent::Request {
                    from: TranscriptRequestSource::Person,
                    body,
                } = &item.content
                else {
                    panic!("expected a person request")
                };
                assert_eq!(recover(harness, &source, body), " 🦊€".repeat(1_500));
                paged.push(u32::MAX);
            }
        }
        before = current.window.older;
        if before.is_none() {
            break;
        }
    }
    assert!(before.is_none());
    assert_eq!(
        paged,
        (0..300)
            .rev()
            .filter(|index| *index != 10)
            .chain([u32::MAX])
            .collect::<Vec<_>>()
    );

    let injected = format!("<lf:skill:demo>{}</lf:skill:demo>", "€🦊".repeat(100_000));
    opencode_message(&db, 2, "user", json!({"text":injected}));
    let page = page(harness, &source, 1, None);
    let TranscriptItemContent::Request {
        from: TranscriptRequestSource::Injected,
        body,
    } = &items(&page).next().unwrap().content
    else {
        panic!("expected an injected request")
    };
    assert_eq!(recover(harness, &source, body), injected);
}

#[test]
fn opencode_reports_a_locked_or_incompatible_store_instead_of_an_empty_page() {
    let dir = tempdir().unwrap();
    let store = dir.path().join("opencode.db");
    let db = rusqlite::Connection::open(&store).unwrap();
    let source = Source::OpenCode {
        store,
        id: "session".into(),
    };
    let read = || read_page(HarnessKind::OpenCode, &source, &PageRequest::default());
    assert!(read().unwrap_err().to_string().contains("no such table"));
    db.execute_batch(
        "CREATE TABLE session_message(id TEXT, session_id TEXT, type TEXT,
             seq INTEGER, time_updated INTEGER, data TEXT);
         CREATE TABLE session_v2(id TEXT PRIMARY KEY);
         BEGIN EXCLUSIVE;",
    )
    .unwrap();
    let error = read().unwrap_err();
    assert!(error
        .chain()
        .any(|cause| cause.to_string().contains("database is locked")));
    db.execute_batch("ROLLBACK").unwrap();
    assert!(read().unwrap_err().is::<SourceMissing>());
    db.execute("INSERT INTO session_v2 VALUES('session')", [])
        .unwrap();
    assert!(read().unwrap().turns.is_empty());
    db.execute(
        "INSERT INTO session_message VALUES('bad','session','assistant',0,0,'not JSON')",
        [],
    )
    .unwrap();
    assert!(read()
        .unwrap_err()
        .to_string()
        .contains("invalid OpenCode message"));
}

#[test]
fn opencode_seeks_to_older_rows_beyond_the_tail_scan() {
    let dir = tempdir().unwrap();
    let store = dir.path().join("opencode.db");
    let mut db = opencode_store(&store);
    let source = Source::OpenCode {
        store,
        id: "session".into(),
    };
    let harness = HarnessKind::OpenCode;
    let write = db.transaction().unwrap();
    opencode_message(&write, 0, "user", json!({"text":"start"}));
    for seq in 1..=1_025 {
        opencode_message(
            &write,
            seq,
            "assistant",
            json!({"content":[{"type":"text","text":"step"}]}),
        );
    }
    write.commit().unwrap();

    let mut current = page(harness, &source, PAGE_ITEMS, None);
    let mut expected = 1_025;
    for _ in 0..20 {
        if expected >= PAGE_ITEMS {
            assert_eq!(current.turns[0].key, None);
        }
        assert!(items(&current).count() <= PAGE_ITEMS);
        for item in items(&current).collect::<Vec<_>>().into_iter().rev() {
            assert_eq!(item.key.record_locator, expected.to_string());
            if expected == 0 {
                assert!(current.turns[0].key.is_some());
                assert!(current.window.older.is_none());
                return;
            }
            expected -= 1;
        }
        current = page(
            harness,
            &source,
            PAGE_ITEMS,
            current.window.older.as_deref(),
        );
    }
    panic!("the oldest row was never reached");
}

fn tool_facts(
    harness: HarnessKind,
    rows: impl IntoIterator<Item = Value>,
) -> (
    TranscriptToolEffect,
    Option<u64>,
    Option<TranscriptToolSubject>,
) {
    let dir = tempdir().unwrap();
    let path = dir.path().join("transcript.jsonl");
    append(&path, rows);
    let page = page(harness, &Source::File(path), 10, None);
    let tool = items(&page)
        .find_map(|item| match &item.content {
            TranscriptItemContent::Tool {
                effect,
                duration_ms,
                subject,
                ..
            } => Some((*effect, *duration_ms, subject.clone())),
            _ => None,
        })
        .expect("a tool item");
    tool
}

fn subject(kind: TranscriptToolSubjectKind, text: &str) -> TranscriptToolSubject {
    TranscriptToolSubject {
        kind,
        text: text.into(),
    }
}

#[test]
fn jsonl_harnesses_emit_tool_subject_and_measured_duration() {
    use TranscriptToolEffect::*;
    use TranscriptToolSubjectKind::{Command, File, Query, Url};
    let claude = |name: &str, input: Value, result: Option<&str>| {
        let mut rows = vec![
            json!({"type":"user","userType":"external","uuid":"u","timestamp":"2026-12-06T10:00:00.000Z","message":{"content":"go"}}),
            json!({"type":"assistant","uuid":"a","timestamp":"2026-12-06T10:00:01.000Z","message":{"content":[{"type":"tool_use","id":"c","name":name,"input":input}]}}),
        ];
        if let Some(at) = result {
            rows.push(json!({"type":"user","uuid":"r","timestamp":at,"message":{"content":[{"type":"tool_result","tool_use_id":"c","content":"ok"}]}}));
        }
        tool_facts(HarnessKind::Claude, rows)
    };
    assert_eq!(
        claude(
            "WebFetch",
            json!({"url":"https://example.com/retry","prompt":"summarize the page"}),
            None
        ),
        (Reads, None, Some(subject(Url, "https://example.com/retry")))
    );
    assert_eq!(
        claude(
            "Read",
            json!({"file_path":"src/main.rs"}),
            Some("2026-12-06T10:00:01.420Z")
        ),
        (Reads, Some(420), Some(subject(File, "src/main.rs")))
    );
    assert_eq!(
        claude(
            "Bash",
            json!({"command":"\r\n  cargo test\r\nnext"}),
            Some("2026-12-06T10:00:01.000Z")
        ),
        (Runs, Some(0), Some(subject(Command, "cargo test")))
    );
    assert_eq!(
        claude("Edit", json!({"file_path":"界".repeat(86)}), None),
        (Edits, None, None)
    );
    assert_eq!(
        claude(
            "mcp__x__read",
            json!({"query":"LOO-12"}),
            Some("2026-12-06T10:00:02.000Z")
        ),
        (Other, Some(1000), Some(subject(Query, "LOO-12")))
    );
    // A result stamped before its call is clock skew, not zero.
    assert_eq!(
        claude(
            "Grep",
            json!({"pattern":"todo","path":"src"}),
            Some("2026-12-06T10:00:00.500Z")
        ),
        (Reads, None, Some(subject(Query, "todo")))
    );

    let codex = |name: &str, kind: &str, input: &str| {
        tool_facts(
            HarnessKind::Codex,
            [
                json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"t"}}),
                json!({"type":"response_item","payload":{"type":"message","role":"user","content":"go"}}),
                json!({"timestamp":"2026-12-06T10:00:00.000Z","type":"response_item","payload":{"type":kind,"call_id":"c","name":name,"input":input,"arguments":input}}),
                json!({"timestamp":"2026-12-06T10:00:05.181Z","type":"response_item","payload":{"type":format!("{kind}_output"),"call_id":"c","output":"ok"}}),
            ],
        )
    };
    let patch = "const r = await tools.apply_patch(p);";
    let both = "await tools.exec_command(c); await tools.apply_patch(p);";
    assert_eq!(
        codex("exec", "custom_tool_call", patch),
        (Edits, Some(5181), None)
    );
    assert_eq!(codex("exec", "custom_tool_call", both).0, Edits);
    assert_eq!(
        codex("exec", "custom_tool_call", "await tools.exec_command(c);").0,
        Runs
    );
    assert_eq!(
        codex(
            "exec_command",
            "function_call",
            r#"{"cmd":"  \n\ncargo test\nnext","workdir":"/repo"}"#
        ),
        (Runs, Some(5181), Some(subject(Command, "cargo test")))
    );
    assert_eq!(
        codex("exec_command", "function_call", r#"{"cmd":"bad\u001b"}"#).2,
        None
    );

    // Antigravity stamps inference start and records no per-tool duration.
    for (name, args, effect, subject) in [
        (
            "view_file",
            json!({"AbsolutePath":"/repo/main.rs"}),
            Reads,
            subject(File, "/repo/main.rs"),
        ),
        (
            "read_url_content",
            json!({"Url":"https://example.com/retry"}),
            Reads,
            subject(Url, "https://example.com/retry"),
        ),
        (
            "run_command",
            json!({"CommandLine":format!("\n  {}\nnext", "界".repeat(100))}),
            Runs,
            subject(Command, &"界".repeat(85)),
        ),
    ] {
        let agy = tool_facts(
            HarnessKind::Antigravity,
            [
                json!({"type":"USER_INPUT","step_index":1,"content":"go","created_at":"2026-12-06T10:00:00Z"}),
                json!({"type":"PLANNER_RESPONSE","step_index":2,"created_at":"2026-12-06T10:00:00Z","tool_calls":[{"name":name,"args":args}]}),
                json!({"type":"GENERIC","step_index":3,"status":"DONE","content":"x","created_at":"2026-12-06T10:00:06Z"}),
            ],
        );
        assert_eq!(agy, (effect, None, Some(subject)));
    }

    let pi = |name: &str, arguments: Value, result: Value| {
        tool_facts(
            HarnessKind::Pi,
            [
                entry("u", None, json!({"role":"user","content":"go"})),
                json!({"type":"message","id":"a","parentId":"u","timestamp":"2026-12-06T10:00:00.000Z","message":{"role":"assistant","stopReason":"toolUse","content":[{"type":"toolCall","id":"c","name":name,"arguments":arguments}]}}),
                json!({"type":"message","id":"r","parentId":"a","timestamp":"2026-12-06T10:00:03.000Z","message":result}),
            ],
        )
    };
    let tool_result = json!({"role":"toolResult","toolCallId":"c","content":"ok"});
    assert_eq!(
        pi("edit", json!({"path":"Cargo.toml"}), tool_result.clone()),
        (Edits, Some(3000), Some(subject(File, "Cargo.toml")))
    );
    let mut measured = tool_result;
    measured["durationMs"] = json!(7);
    assert_eq!(
        pi("edit", json!({"path":"Cargo.toml"}), measured),
        (Edits, Some(7), Some(subject(File, "Cargo.toml")))
    );
    assert_eq!(
        pi(
            "bash",
            json!({"command":"\necho hi\necho bye"}),
            json!({"role":"toolResult","toolCallId":"c","content":"ok"})
        ),
        (Runs, Some(3000), Some(subject(Command, "echo hi")))
    );
}

#[test]
fn tool_directories_follow_provider_arguments_and_claude_record_cwd() {
    let check = |harness, rows: Vec<Value>, expected: Option<&str>| {
        let dir = tempdir().unwrap();
        let path = dir.path().join("transcript.jsonl");
        append(&path, rows);
        let page = page(harness, &Source::File(path), 10, None);
        let actual = items(&page).find_map(|item| match &item.content {
            TranscriptItemContent::Tool {
                working_directory, ..
            } => Some(working_directory.as_deref()),
            _ => None,
        });
        assert_eq!(actual, Some(expected), "{harness:?}");
    };
    for (command, expected) in [
        ("rg main", Some("/repo/swift")),
        (
            "cd 'Sources Here' && rg main",
            Some("/repo/swift/Sources Here"),
        ),
        ("cd /repo/rust; rg main", Some("/repo/rust")),
        ("echo hi; cd elsewhere && rg main", Some("/repo/swift")),
        ("cd $HOME && rg main", None),
    ] {
        check(
            HarnessKind::Claude,
            vec![
                json!({"type":"user","uuid":"u","message":{"content":"go"}}),
                json!({"type":"assistant","uuid":"a","cwd":"/repo/swift","message":{"content":[{"type":"tool_use","id":"c","name":"Bash","input":{"command":command}}]}}),
            ],
            expected,
        );
    }
    check(
        HarnessKind::Codex,
        vec![
            json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"t"}}),
            json!({"type":"response_item","payload":{"type":"message","role":"user","content":"go"}}),
            json!({"type":"response_item","payload":{"type":"function_call","name":"exec_command","call_id":"c","arguments":json!({"cmd":"cd swift && rg main","workdir":"/repo"}).to_string()}}),
        ],
        Some("/repo/swift"),
    );
    check(
        HarnessKind::Pi,
        vec![
            entry("u", None, json!({"role":"user","content":"go"})),
            json!({"type":"message","id":"a","parentId":"u","message":{"role":"assistant","stopReason":"toolUse","content":[{"type":"toolCall","id":"c","name":"bash","arguments":{"command":"cd swift && rg main"}}]}}),
        ],
        Some("swift"),
    );
    check(
        HarnessKind::Antigravity,
        vec![
            json!({"type":"USER_INPUT","step_index":1,"content":"go"}),
            json!({"type":"PLANNER_RESPONSE","step_index":2,"tool_calls":[{"name":"run_command","args":{"Cwd":"/repo","CommandLine":"cd swift && rg main"}}]}),
        ],
        Some("/repo/swift"),
    );
}

#[test]
fn tool_directories_require_a_bounded_literal_target() {
    use crate::transcript::tool_working_directory;
    for target in [
        "~",
        "-",
        "*.rs",
        "$(pwd)",
        "`pwd`",
        "x\u{202e}",
        "x\0",
        "x\n",
        "x\x1b",
        &"界".repeat(342),
    ] {
        let input = json!({"command":format!("cd {target} && rg main")});
        assert_eq!(
            tool_working_directory(&input, Some("/repo")),
            None,
            "{target:?}"
        );
    }
    for key in ["cwd", "working_directory", "workingDirectory"] {
        for cmd in [
            json!(["/bin/bash", "-lc", "cd \"a b\" && ls"]),
            json!("bash -lc 'cd \"a b\" && ls'"),
        ] {
            let input = json!({(key):"/repo","command":cmd});
            assert_eq!(
                tool_working_directory(&input, Some("/other")).as_deref(),
                Some("/repo/a b")
            );
        }
    }
}

#[test]
fn opencode_tool_subject_and_duration_survive_sliced_rows() {
    use TranscriptToolEffect::{Reads, Runs};
    use TranscriptToolSubjectKind::{Command, File, Query, Url};

    let dir = tempdir().unwrap();
    let store = dir.path().join("opencode.db");
    let db = opencode_store(&store);
    let source = Source::OpenCode {
        store,
        id: "session".into(),
    };
    opencode_message(&db, 0, "user", json!({"text":"go","time":{"created":1000}}));
    let tool = |name: &str, id: &str, time: Value, state_time: Value, padding: usize| {
        json!({"type":"tool","id":id,"name":name,"time":time,
               "state":{"status":"completed","input":{"filePath":"src/main.rs","pattern":(name == "grep").then_some("TODO"),"url":(name == "webfetch").then_some("https://example.com/retry"),"workdir":"/repo","command":format!("{}\r\ncd {} && rg main\nnext", "\u{2003}".repeat(300), "界".repeat(100)),"padding":"x".repeat(padding)},"output":"ok","time":state_time}})
    };
    let content = |padding| {
        json!({"time":{"created":1000},"finish":"stop","content":[
            tool("read", "a", json!({"created":10_000,"ran":10_100,"completed":10_420}), json!({}), padding),
            tool("grep", "b", json!({}), json!({"start":5,"end":50}), padding),
            tool("bash", "c", json!({"created":9,"completed":3}), json!({}), padding),
            tool("webfetch", "d", json!({}), json!({}), padding),
        ]})
    };
    for (seq, padding) in [(1, 0), (2, 600 * 1024)] {
        opencode_message(&db, seq, "assistant", content(padding));
        let page = page(HarnessKind::OpenCode, &source, 4 * seq as usize, None);
        let all: Vec<_> = items(&page)
            .filter_map(|item| match &item.content {
                TranscriptItemContent::Tool {
                    effect,
                    duration_ms,
                    subject,
                    working_directory,
                    ..
                } => {
                    assert_eq!(
                        working_directory.as_deref(),
                        (*effect == Runs)
                            .then(|| format!("/repo/{}", "界".repeat(100)))
                            .as_deref()
                    );
                    Some((*effect, *duration_ms, subject.as_ref()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            all[all.len() - 4..],
            [
                (Reads, Some(320), Some(&subject(File, "src/main.rs"))),
                (Reads, Some(45), Some(&subject(Query, "TODO"))),
                (
                    Runs,
                    None,
                    Some(&subject(Command, &format!("cd {}", "界".repeat(84))))
                ),
                (
                    Reads,
                    None,
                    Some(&subject(Url, "https://example.com/retry"))
                ),
            ],
            "{padding} bytes of padding"
        );
    }
}

#[test]
fn copied_tools_keep_their_subject_and_chunked_output() {
    let output = "界".repeat(30000);
    let turns = crate::transcript::read_values(
        HarnessKind::Claude,
        &[
            json!({"type":"user","uuid":"u","message":{"role":"user","content":"go"}}),
            json!({"type":"assistant","uuid":"a","message":{"content":[{"type":"tool_use","id":"call","name":"Bash","input":{"command":"cd rust && cargo test"}}]}}),
            json!({"type":"user","uuid":"r","message":{"content":[{"type":"tool_result","tool_use_id":"call","content":output}]}}),
        ],
    );
    let page = read_turns(
        turns.clone(),
        42,
        &PageRequest {
            items: 1,
            ..PageRequest::default()
        },
    )
    .unwrap();
    assert!(page.window.older.is_some());
    let TranscriptItemContent::Tool {
        effect,
        subject: Some(subject),
        working_directory: Some(directory),
        output: Some(body),
        ..
    } = &items(&page).next().unwrap().content
    else {
        panic!("expected a tool")
    };
    assert_eq!(*effect, TranscriptToolEffect::Runs);
    assert_eq!(subject.text, "cd rust && cargo test");
    assert_eq!(directory, "rust");
    let mut text = body.text.clone();
    let mut more = body.more.clone();
    while let Some(token) = more {
        assert!(read_turns_chunk(turns.clone(), 43, &token)
            .unwrap_err()
            .is::<CursorExpired>());
        let chunk = read_turns_chunk(turns.clone(), 42, &token).unwrap();
        assert_eq!(chunk.offset, text.len() as u64);
        assert!(chunk.text.len() <= CHUNK_BYTES);
        text.push_str(&chunk.text);
        more = chunk.more;
    }
    assert_eq!(text, output);
}
