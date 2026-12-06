use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

use loopflow_model::chat::types::Lifecycle;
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
        writer.write_all(encoded[..split].as_bytes()).unwrap();
        let partial = page(harness, &source, 1, None);
        assert!(partial.window.trailing_partial);
        assert_eq!(partial.turns, pending.turns);
        writer.write_all(encoded[split..].as_bytes()).unwrap();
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
            bytes: 1_200,
            ..PageRequest::default()
        },
    )
    .unwrap();
    assert_eq!(items(&tail).count(), 1);
    assert!(serde_json::to_vec(&tail).unwrap().len() <= 1_200);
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
