//! OpenCode keeps every conversation in one SQLite store under its home,
//! `session_message` rows in order of `seq`. Each row's `data`, with its `id`
//! and `type`, is the message `opencode session export` writes. The store is
//! opened read-only.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use rusqlite::{params, Connection, OpenFlags};
use serde_json::Value;

use loopflow_model::chat::types::ConversationItem;

use super::live::TurnState;
use super::{text_of, Calls, Launch, RequestSource, Row, ToolTiming, Turns};

/// The store in OpenCode's home.
pub fn store(home: &Path) -> PathBuf {
    home.join("opencode.db")
}

pub(super) fn open(store: &Path) -> Result<Connection> {
    let connection = Connection::open_with_flags(
        store,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .with_context(|| format!("open {}", store.display()))?;
    connection.busy_timeout(std::time::Duration::from_millis(200))?;
    Ok(connection)
}

pub fn has_session(store: &Path, id: &str) -> Result<bool> {
    has_session_in(&open(store)?, id)
}

pub(super) fn has_session_in(db: &Connection, id: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM session_v2 WHERE id=?1)",
        [id],
        |row| row.get(0),
    )?)
}

/// Conversation `id`'s messages, oldest first.
pub(crate) fn messages(store: &Path, id: &str) -> Result<Vec<Value>> {
    let connection = open(store)?;
    let mut statement = connection
        .prepare("SELECT id, type, data FROM session_message WHERE session_id=?1 ORDER BY seq")?;
    let rows = statement.query_map(params![id], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
        ))
    })?;
    let mut messages = Vec::new();
    for row in rows {
        let (id, kind, data) = row?;
        if let Some(message) = message_with_identity(id, kind, &data) {
            messages.push(message);
        }
    }
    Ok(messages)
}

pub(super) fn message_with_identity(id: String, kind: String, data: &str) -> Option<Value> {
    let mut message: Value = serde_json::from_str(data).ok()?;
    let fields = message.as_object_mut()?;
    fields.insert("id".into(), id.into());
    fields.insert("type".into(), kind.into());
    Some(message)
}

/// The newest user message of conversation `id`: the request a run answers.
pub fn last_request(store: &Path, id: &str) -> Option<String> {
    open(store)
        .ok()?
        .query_row(
            "SELECT id FROM session_message WHERE session_id=?1 AND type='user'
             ORDER BY seq DESC LIMIT 1",
            params![id],
            |row| row.get(0),
        )
        .ok()
}

/// Unix seconds of conversation `id`'s last write.
pub(super) fn last_written(store: &Path, id: &str) -> Option<i64> {
    let at: Option<i64> = open(store)
        .ok()?
        .query_row(
            "SELECT max(time_updated) FROM session_message WHERE session_id=?1",
            params![id],
            |row| row.get(0),
        )
        .ok()?;
    Some(at? / 1000)
}

/// The conversations last written in `cwd` since `since`, in Unix seconds,
/// newest first, with when.
pub fn written_in(store: &Path, cwd: &Path, since: i64) -> Vec<(String, i64)> {
    let read = || -> Result<Vec<(String, i64)>> {
        let connection = open(store)?;
        let mut statement = connection.prepare(
            "SELECT id, time_updated FROM session_v2
             WHERE directory=?1 AND time_updated>=?2 ORDER BY time_updated DESC",
        )?;
        let rows = statement.query_map(
            params![cwd.to_string_lossy(), since.saturating_mul(1000)],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? / 1000)),
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    };
    read().unwrap_or_else(|error| {
        tracing::debug!(%error, "Could not read OpenCode conversations");
        Vec::new()
    })
}

/// A user message starts a turn, named by its id as Loopflow's own recording
/// names it; a `synthetic` one starts a turn once OpenCode answers it. Each
/// assistant message is one model call with its usage and cost; one that
/// completed with any `finish` but `tool-calls` hands back, and an `idle` row
/// says how the turn ended.
pub fn read(rows: &[Value]) -> Vec<super::Turn> {
    super::read_values(crate::HarnessKind::OpenCode, rows)
}

pub(super) fn normalize<'a>(rows: impl Iterator<Item = Row<'a>>, mut turns: Turns) -> Turns {
    let mut calls = Calls::default();
    for row in rows {
        normalize_message(&mut turns, &mut calls, row, None);
    }
    turns
}

/// A large row supplies its visible content already trimmed to field previews.
#[derive(Debug)]
pub(super) struct Projection {
    pub part_start: u32,
    pub injected: bool,
}

pub(super) fn normalize_message(
    turns: &mut Turns,
    calls: &mut Calls,
    row: Row<'_>,
    projection: Option<Projection>,
) {
    let Some(message) = turns.enter(row) else {
        return;
    };
    let id = message["id"].as_str().unwrap_or_default();
    let time = |key: &str| super::rfc3339(message["time"][key].as_i64()? / 1000);
    match message["type"].as_str() {
        Some("user") => {
            let text = message["text"].as_str().unwrap_or_default();
            turns.start(Some(id.to_owned()), time("created"));
            let (text, from) = if let Some(projected) = &projection {
                (
                    text,
                    if projected.injected {
                        RequestSource::Injected
                    } else {
                        RequestSource::Person
                    },
                )
            } else if Launch::parse(text).is_some() {
                (text, RequestSource::Injected)
            } else {
                let typed = text.split("<lf:").next().unwrap_or_default();
                (
                    if typed.trim().is_empty() { "" } else { typed },
                    RequestSource::Person,
                )
            };
            if !text.is_empty() {
                turns.request(time("created"), text.to_owned(), from);
            }
        }
        Some("synthetic") => turns.wake(Some(id.to_owned()), time("created"), false),
        Some("assistant") => {
            turns.current();
            parts(turns, id, &message["content"], projection.as_ref());
            let tokens = &message["tokens"];
            let count = |value: &Value| value.as_u64();
            let turn = calls.add(
                turns,
                "opencode",
                [
                    count(&tokens["input"]),
                    count(&tokens["cache"]["read"]),
                    count(&tokens["cache"]["write"]),
                    count(&tokens["output"]),
                    count(&tokens["reasoning"]),
                ],
                message["cost"].as_f64(),
                message["model"]["id"].as_str(),
            );
            if !message["error"].is_null() {
                turn.receipt.errors.push(message["error"].clone());
            }
            if message["time"]["completed"].is_null() || message["finish"] == "tool-calls" {
                return;
            }
            let aborted = message["error"]["type"]
                .as_str()
                .is_some_and(|kind| kind.contains("abort"));
            let state = if aborted {
                TurnState::Interrupted
            } else {
                TurnState::Ended
            };
            turns.end(state, time("completed"));
        }
        Some("idle") if !turns.turns.is_empty() => {
            let state = match message["outcome"].as_str() {
                Some("interrupted") => TurnState::Interrupted,
                _ => TurnState::Ended,
            };
            turns.end(state, time("created"));
        }
        _ => {}
    }
}

/// Milliseconds a tool ran: `part.time` (`ran`, else `created`, to `completed`),
/// or the older `state.time` (`start` to `end`).
fn tool_duration_ms(part: &Value) -> Option<u64> {
    let time = &part["time"];
    let span = |from: &Value, to: &Value| to.as_u64()?.checked_sub(from.as_u64()?);
    let ran = if time["ran"].is_null() {
        &time["created"]
    } else {
        &time["ran"]
    };
    span(ran, &time["completed"]).or_else(|| {
        let legacy = &part["state"]["time"];
        span(&legacy["start"], &legacy["end"])
    })
}

fn parts(turns: &mut Turns, id: &str, content: &Value, projection: Option<&Projection>) {
    let part_start = projection.map_or(0, |projection| projection.part_start);
    for (index, part) in content.as_array().into_iter().flatten().enumerate() {
        // A part that is not rendered still owns its slot in the provider's array.
        turns.part = part_start + index as u32;
        turns.output_part = turns.part;
        match part["type"].as_str() {
            Some(kind @ ("text" | "reasoning")) => {
                let Some(text) = part["text"].as_str() else {
                    continue;
                };
                let visible = if projection.is_some() {
                    !text.is_empty()
                } else {
                    !text.trim().is_empty()
                };
                if visible {
                    let id = id.to_owned();
                    let text = text.to_owned();
                    turns.agent(if kind == "text" {
                        ConversationItem::Message {
                            id,
                            text,
                            phase: None,
                        }
                    } else {
                        ConversationItem::Thought { id, text }
                    });
                }
            }
            Some("tool") => {
                let state = &part["state"];
                let call = part["id"].as_str().unwrap_or_default();
                let name = part["name"].as_str();
                turns.tool(
                    Some(call),
                    name,
                    state["input"].clone(),
                    super::ToolContext {
                        projection: projection
                            .and_then(|_| state.get("subject_input"))
                            .filter(|input| !input.is_null()),
                        ..Default::default()
                    },
                );
                let timing = ToolTiming::Measured(tool_duration_ms(part));
                let exit_code = state["metadata"]["metadata"]["exit"]
                    .as_i64()
                    .or_else(|| state["metadata"]["exit"].as_i64());
                match state["status"].as_str() {
                    Some("error") => turns.resolve(
                        Some(call),
                        true,
                        text_of(&state["error"]),
                        timing,
                        exit_code,
                    ),
                    Some("completed") => {
                        let output = match state["output"].as_str() {
                            Some(output) => output.to_owned(),
                            None => text_of(&state["content"]),
                        };
                        turns.resolve(Some(call), false, output, timing, exit_code);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::live::TurnUsage;

    /// An OpenCode store holding `messages` of conversation `ses`, in order.
    fn store(messages: &[Value]) -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        let connection = Connection::open(super::store(home.path())).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE session_v2(id TEXT PRIMARY KEY, directory TEXT, time_updated INTEGER);
                 CREATE TABLE session_message(id TEXT PRIMARY KEY, session_id TEXT, type TEXT,
                    seq INTEGER, time_created INTEGER, time_updated INTEGER, data TEXT);
                 INSERT INTO session_v2 VALUES('ses','/work',1794327909000);",
            )
            .unwrap();
        for (seq, message) in messages.iter().enumerate() {
            let mut data = message.clone();
            let fields = data.as_object_mut().unwrap();
            let id = fields.remove("id").unwrap();
            let kind = fields.remove("type").unwrap();
            connection
                .execute(
                    "INSERT INTO session_message VALUES(?1,'ses',?2,?3,0,?4,?5)",
                    params![
                        id.as_str(),
                        kind.as_str(),
                        seq as i64,
                        1_794_327_900_000 + seq as i64 * 1000,
                        data.to_string()
                    ],
                )
                .unwrap();
        }
        home
    }

    fn assistant(id: &str, finish: Option<&str>, completed: Option<i64>, input: u64) -> Value {
        serde_json::json!({"id":id,"type":"assistant",
            "time":{"created":1_794_327_901_000_i64,"completed":completed},
            "model":{"id":"glm-5.2","providerID":"opencode"},"finish":finish,"cost":0.01,
            "tokens":{"input":input,"output":50,"reasoning":5,"cache":{"read":1000,"write":0}},
            "content":[{"type":"text","text":"Working."}]})
    }

    #[test]
    fn an_opencode_turn_runs_through_its_tool_calls_and_ends_at_its_answer() {
        let user = serde_json::json!({"id":"msg_u1","type":"user","text":"Fix the build",
            "time":{"created":1_794_327_900_000_i64}});
        let calling = assistant("msg_a1", Some("tool-calls"), Some(1_794_327_903_000), 200);
        let home = store(&[user.clone(), calling.clone()]);
        let source = super::store(home.path());
        let turn = read(&messages(&source, "ses").unwrap()).pop().unwrap();
        assert_eq!(turn.id.as_deref(), Some("msg_u1"));
        assert_eq!(turn.state, TurnState::Running);
        assert_eq!(turn.started_at.as_deref(), Some("2026-11-10T16:25:00Z"));
        assert_eq!(last_written(&source, "ses"), Some(1_794_327_901));

        let answer = assistant("msg_a2", Some("stop"), Some(1_794_327_909_000), 100);
        let idle = serde_json::json!({"id":"msg_i","type":"idle","outcome":"succeeded",
            "time":{"created":1_794_327_910_000_i64}});
        let turn = read(&[user, calling, answer, idle]).pop().unwrap();
        assert_eq!(turn.state, TurnState::Ended);
        assert_eq!(turn.ended_at.as_deref(), Some("2026-11-10T16:25:10Z"));
        assert_eq!(turn.model.as_deref(), Some("glm-5.2"));
        assert_eq!(
            turn.usage,
            Some(TurnUsage {
                input_tokens: 2300,
                cached_input_tokens: 2000,
                output_tokens: 100,
            })
        );
        assert_eq!(turn.receipt.usage["provider"], "opencode");
        assert_eq!(turn.receipt.usage["usage"]["cost_usd"], 0.02);
        assert_eq!(turn.receipt.usage["usage"]["peak_input_tokens"], 1200);
    }

    #[test]
    fn an_opencode_conversation_is_found_by_its_directory_since_a_time() {
        let home = store(&[]);
        let source = super::store(home.path());
        assert!(super::has_session(&source, "ses").unwrap());
        assert!(!super::has_session(&source, "never-saved").unwrap());
        let written = written_in(&source, Path::new("/work"), 1_794_327_000);
        assert_eq!(written, [("ses".to_owned(), 1_794_327_909)]);
        assert!(written_in(&source, Path::new("/work"), 1_794_328_000).is_empty());
        assert!(written_in(&source, Path::new("/elsewhere"), 0).is_empty());
    }
}
