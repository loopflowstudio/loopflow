//! Claude transcripts: `projects/<directory>/<id>.jsonl`, one row per message
//! block. Sidechains belong to subagents and are not this conversation.

use serde_json::{json, Value};

use super::live::{TurnState, TurnUsage};
use super::{text_of, RequestSource, Row, ToolTiming, Turns};

/// A turn ends on `end_turn` or a tool result marked `toolEndsTurn`. Claude can
/// resume that turn with a meta nudge. The turn's id is the `uuid` of the row
/// that started it. A question or tool permission prompt reads as running:
/// Claude writes the call's row only with its result.
#[cfg(test)]
fn read(rows: &[Value]) -> Vec<super::Turn> {
    super::read_values(crate::HarnessKind::Claude, rows)
}

pub(super) fn normalize<'a>(rows: impl Iterator<Item = Row<'a>>, mut turns: Turns) -> Turns {
    let mut tally = Tally::default();
    for row in rows {
        let Some(row) = turns.enter(row) else {
            continue;
        };
        if row["isSidechain"].as_bool() == Some(true) {
            continue;
        }
        let content = &row["message"]["content"];
        let id = row["uuid"].as_str().unwrap_or_default();
        let request = || row["uuid"].as_str().map(str::to_owned);
        let stamp = || row["timestamp"].as_str().map(str::to_owned);
        match row["type"].as_str() {
            Some("user") => {
                if is_user_input(row) {
                    turns.start(request(), stamp());
                    turns.request(stamp(), text_of(content), RequestSource::Person);
                    continue;
                }
                let text = text_of(content);
                let meta = row["isMeta"] == true;
                if !meta && !text.trim().is_empty() {
                    turns.request(stamp(), text, RequestSource::Injected);
                }
                let mut answered = false;
                for block in content.as_array().into_iter().flatten() {
                    if block["type"] == "tool_result" {
                        answered = true;
                        turns.resolve(
                            Some(block["tool_use_id"].as_str().unwrap_or_default()),
                            block["is_error"].as_bool() == Some(true),
                            text_of(&block["content"]),
                            ToolTiming::Rows,
                            row["toolUseResult"]["exitCode"].as_i64(),
                        );
                    }
                }
                if is_interruption(row) {
                    turns.end(TurnState::Interrupted, stamp());
                } else if row["toolEndsTurn"] == true {
                    turns.end(TurnState::Ended, stamp());
                } else if answered {
                    turns.current();
                } else if !meta || row["turnOrigin"].is_string() {
                    // Only a background notification continues the preceding answer.
                    turns.wake(request(), stamp(), is_task_notification(row));
                }
            }
            Some("assistant") => {
                let message = &row["message"];
                if message["model"] == "<synthetic>" && row["isApiErrorMessage"] != true {
                    continue;
                }
                turns.current();
                for block in content.as_array().into_iter().flatten() {
                    match block["type"].as_str() {
                        Some("text") => turns.message(id, block["text"].as_str().unwrap_or("")),
                        Some("thinking") => {
                            turns.thought(id, block["thinking"].as_str().unwrap_or(""))
                        }
                        Some("tool_use") => turns.tool(
                            block["id"].as_str(),
                            block["name"].as_str(),
                            block["input"].clone(),
                            super::ToolContext {
                                cwd: row["cwd"].as_str(),
                                ..Default::default()
                            },
                        ),
                        _ => {}
                    }
                }
                tally.count(turns.turns.len(), message);
                let turn = turns.current();
                if let Some((usage, receipt)) = tally.usage() {
                    turn.usage = Some(usage);
                    turn.receipt.usage = receipt;
                }
                turn.model = tally.model.clone();
                if message["stop_reason"] == "end_turn" {
                    turn.state = TurnState::Ended;
                    turn.ended_at = stamp();
                }
            }
            Some("system") => match (row["subtype"].as_str(), turns.last_mut()) {
                (Some("turn_duration"), Some(turn)) if turn.state == TurnState::Ended => {
                    turn.receipt.duration_ms = row["durationMs"].as_u64();
                }
                (Some("api_error"), Some(turn)) if turn.ended_at.is_none() => {
                    turn.receipt.errors.push(row["error"].clone());
                }
                _ => {}
            },
            _ => {}
        }
    }
    turns
}

/// One turn's model calls.
#[derive(Debug, Default)]
struct Tally {
    /// Which turn the calls belong to, by its position.
    turn: usize,
    /// Usage by message id: rows repeat one message for each content block.
    calls: Vec<(String, [u64; 4])>,
    model: Option<String>,
}

impl Tally {
    fn count(&mut self, turn: usize, message: &Value) {
        if self.turn != turn {
            *self = Self {
                turn,
                ..Self::default()
            };
        }
        let id = message["id"].as_str().unwrap_or_default();
        let reported = crate::claude::usage(&message["usage"]);
        let tokens = [
            reported.input_tokens,
            reported.cache_read_tokens,
            reported.cache_write_tokens,
            reported.output_tokens,
        ];
        if let Some(model) = message["model"].as_str().filter(|m| *m != "<synthetic>") {
            self.model = Some(model.to_owned());
        }
        if tokens.iter().all(Option::is_none) {
            return;
        }
        let tokens = tokens.map(Option::unwrap_or_default);
        match self.calls.iter_mut().find(|(call, _)| call == id) {
            Some((_, counted)) => *counted = tokens,
            None => self.calls.push((id.to_owned(), tokens)),
        }
    }

    /// The turn's usage so far, and the same as its store row.
    fn usage(&self) -> Option<(TurnUsage, Value)> {
        if self.calls.is_empty() {
            return None;
        }
        let [input, cache_read, cache_write, output] =
            self.calls.iter().fold([0; 4], |sum, (_, call)| {
                [0, 1, 2, 3].map(|i| sum[i] + call[i])
            });
        let total = input + cache_read + cache_write;
        Some((
            TurnUsage {
                input_tokens: total,
                cached_input_tokens: cache_read,
                output_tokens: output,
            },
            json!({"provider": "claude", "final": true, "usage": {
                "input_tokens": input,
                "output_tokens": output,
                "total_input_tokens": total,
                "cache_read_tokens": cache_read,
                "cache_write_tokens": cache_write,
                "model": self.model,
            }}),
        ))
    }
}

fn is_interruption(row: &Value) -> bool {
    let content = &row["message"]["content"];
    let text = |text: &str| text.starts_with("[Request interrupted by user");
    content.as_str().is_some_and(text)
        || content.as_array().is_some_and(|blocks| {
            blocks
                .iter()
                .any(|block| block["text"].as_str().is_some_and(text))
        })
}

fn is_task_notification(row: &Value) -> bool {
    row["turnOrigin"] == "task_notification"
}

/// Whether a Claude transcript row is something a person typed: not a tool
/// result, sidechain, meta line, compaction, or Loopflow/harness-injected block.
pub fn is_user_input(row: &Value) -> bool {
    if row["type"] != "user"
        || row["userType"] != "external"
        || is_task_notification(row)
        || ["isSidechain", "isMeta", "isCompactSummary", "isSynthetic"]
            .iter()
            .any(|key| row[key].as_bool() == Some(true))
        || ["sourceToolAssistantUUID", "agentId", "toolUseResult"]
            .iter()
            .any(|key| !row[key].is_null())
    {
        return false;
    }
    let content = &row["message"]["content"];
    let texts = if let Some(text) = content.as_str() {
        vec![text]
    } else if let Some(blocks) = content.as_array() {
        blocks
            .iter()
            .filter(|block| block["type"] == "text")
            .filter_map(|block| block["text"].as_str())
            .collect::<Vec<_>>()
    } else {
        return false;
    };
    let image = content
        .as_array()
        .is_some_and(|blocks| blocks.iter().any(|block| block["type"] == "image"));
    (image || texts.iter().any(|text| !text.trim().is_empty()))
        && !texts.iter().any(|text| {
            [
                "<lf:",
                "<local-command",
                "<command-name>",
                "<system-reminder>",
                "<session-start-hook>",
                "<tick>",
                "<goal>",
                "<ide_opened_file>",
                "<ide_selection>",
                "[Request interrupted by user",
                "This session is being continued from a previous conversation",
            ]
            .iter()
            .any(|marker| text.contains(marker))
        })
}

#[cfg(test)]
mod tests {
    use super::read;
    use crate::transcript::live::TurnState;
    use crate::transcript::{json_lines, testdata, RequestSource, TurnItem};
    use loopflow_model::chat::types::{ConversationItem, Lifecycle};
    use serde_json::{json, Value};

    fn user(uuid: &str, at: &str, content: Value) -> Value {
        json!({"type":"user","userType":"external","uuid":uuid,
            "timestamp":format!("2026-11-10T16:{at}Z"),"message":{"content":content}})
    }

    fn assistant(message: &str, at: &str, stop: &str, content: Value) -> Value {
        json!({"type":"assistant","uuid":message,
            "timestamp":format!("2026-11-10T16:{at}Z"),
            "message":{"id":message,"model":"claude-opus-5-5","stop_reason":stop,"content":content,
                "usage":{"input_tokens":1,"output_tokens":10}}})
    }

    fn text(text: &str) -> Value {
        json!([{"type":"text","text":text}])
    }

    #[test]
    fn a_turn_holds_its_requests_and_pairs_tool_results() {
        let mut result = user(
            "r1",
            "00:07",
            json!([{"type":"tool_result","tool_use_id":"t1","content":"Cargo.toml"}]),
        );
        result["toolUseResult"] = "ok".into();
        let mut side = user("s1", "00:08", "subagent".into());
        side["isSidechain"] = true.into();
        let rows = [
            user("u1", "00:00", "<lf:message>\nFix it\n</lf:message>".into()),
            assistant(
                "a1",
                "00:05",
                "tool_use",
                json!([
                    {"type":"thinking","thinking":"plan"},
                    {"type":"tool_use","id":"t1","name":"Bash","input":{"command":"ls"}}]),
            ),
            result,
            side,
            assistant("a2", "00:09", "end_turn", text("Fixed.")),
            user("u2", "05:00", "Now ship".into()),
        ];
        let turns = read(&rows);
        assert_eq!(turns.len(), 2);
        // The launch message woke the agent and is the turn's first item.
        assert_eq!(turns[0].id.as_deref(), Some("u1"));
        assert_eq!(turns[0].state, TurnState::Ended);
        let TurnItem::Request(launch) = &turns[0].items[0] else {
            panic!("{:?}", turns[0].items[0]);
        };
        assert_eq!(launch.from, RequestSource::Injected);
        let said = turns[0].agent().collect::<Vec<_>>();
        assert!(matches!(said[0], ConversationItem::Thought { text, .. } if text == "plan"));
        assert!(matches!(said[1],
            ConversationItem::Tool { status: Lifecycle::Completed, output: Some(output), .. } if output == "Cargo.toml"));
        assert_eq!(said.len(), 3);

        let person = turns[1].requests().next().unwrap();
        assert_eq!(
            (person.text.as_str(), person.from),
            ("Now ship", RequestSource::Person)
        );
        assert_eq!(turns[1].at(), Some(1_794_326_700));
        assert_eq!(turns[1].state, TurnState::Running);
    }

    #[test]
    fn a_question_the_agent_asked_reads_as_running_until_the_turn_ends() {
        let question = json!([{"type":"tool_use","id":"q1","name":"AskUserQuestion","input":{}}]);
        let rows = [
            user("u1", "00:00", "Pick a color".into()),
            assistant("m1", "00:05", "tool_use", question),
        ];
        assert_eq!(read(&rows)[0].state, TurnState::Running);
    }

    #[test]
    fn a_turn_starts_at_what_woke_the_agent_and_holds_input_queued_before_it_ends() {
        let mut caveat = user("c1", "02:00", "<local-command-caveat>ran /model".into());
        caveat["isMeta"] = true.into();
        let mut notification = user("n1", "05:00", "build finished".into());
        notification["turnOrigin"] = "task_notification".into();
        let rows = [
            user("u1", "00:00", "<lf:message>\nFix it\n</lf:message>".into()),
            assistant("m1", "00:05", "tool_use", text("working")),
            user("u2", "00:30", "also the tests".into()),
            assistant("m2", "01:00", "end_turn", text("done")),
            caveat,
            notification,
        ];
        let turns = read(&rows);
        // The launch message woke the agent; typing over it ended that turn.
        assert_eq!(
            turns
                .iter()
                .map(|turn| (
                    turn.id.as_deref(),
                    turn.state,
                    turn.usage.unwrap().output_tokens
                ))
                .collect::<Vec<_>>(),
            [
                (Some("u1"), TurnState::Interrupted, 10),
                (Some("u2"), TurnState::Ended, 10),
            ]
        );
        assert_eq!(turns[0].ended_at.as_deref(), Some("2026-11-10T16:00:30Z"));
        // A notification no model call follows starts nothing: it stays with
        // the turn before it.
        assert_eq!(turns[1].requests().count(), 2);

        // Once the agent answers it, it is the first item of a turn of its own.
        let mut rows = rows.to_vec();
        rows.push(assistant("m3", "05:02", "tool_use", text("looking")));
        let turns = read(&rows);
        assert_eq!(
            (turns.len(), turns[2].id.as_deref(), turns[2].state),
            (3, Some("n1"), TurnState::Running)
        );
        assert_eq!(turns[2].started_at.as_deref(), Some("2026-11-10T16:05:00Z"));
        assert_eq!(turns[1].requests().count(), 1);
        assert!(turns[2]
            .requests()
            .next()
            .unwrap()
            .text
            .contains("build finished"));
        assert!(turns[2].continuation);
    }

    #[test]
    fn structured_output_ends_each_turn_and_notifications_can_continue_the_answer() {
        let rows = json_lines(&testdata("claude_structured_output.jsonl")).collect::<Vec<_>>();
        let turns = read(&rows);
        assert_eq!(
            turns
                .iter()
                .map(|turn| (
                    turn.id.as_deref(),
                    turn.state,
                    turn.continuation,
                    turn.usage.unwrap().output_tokens,
                ))
                .collect::<Vec<_>>(),
            [
                (Some("u1"), TurnState::Ended, false, 30),
                (Some("n1"), TurnState::Ended, true, 120),
                (Some("u2"), TurnState::Ended, false, 160),
            ]
        );
        assert_eq!(turns[0].ended_at.as_deref(), Some("2026-11-10T16:00:04Z"));
        assert_eq!(turns[1].ended_at.as_deref(), Some("2026-11-10T16:00:15Z"));
        assert!(turns.iter().flat_map(|turn| turn.agent()).all(|item|
            !matches!(item, ConversationItem::Message { text, .. } if text == "No response requested.")
        ));
    }

    #[test]
    fn only_meta_rows_with_a_turn_origin_can_wake_a_turn() {
        let mut nudge = user(
            "m1",
            "00:06",
            "Continue. The last response was cut off.".into(),
        );
        nudge["isMeta"] = true.into();
        let mut peer = user("p1", "00:09", "A message from a peer.".into());
        peer["isMeta"] = true.into();
        peer["turnOrigin"] = "peer".into();
        let rows = [
            user("u1", "00:00", "Build it.".into()),
            assistant("a1", "00:05", "end_turn", text("Building.")),
            nudge,
            assistant("a2", "00:07", "end_turn", text("Built.")),
            peer,
            assistant("a3", "00:10", "end_turn", text("Acknowledged.")),
        ];
        let turns = read(&rows);
        assert_eq!(
            turns
                .iter()
                .map(|turn| (
                    turn.id.as_deref(),
                    turn.continuation,
                    turn.usage.unwrap().output_tokens,
                ))
                .collect::<Vec<_>>(),
            [(Some("u1"), false, 20), (Some("p1"), false, 10)]
        );
    }

    #[test]
    fn a_rejected_structured_output_leaves_the_turn_open() {
        let rows = [
            user("u1", "00:00", "Build it.".into()),
            assistant(
                "a1",
                "00:01",
                "tool_use",
                json!([
                    {"type":"tool_use","id":"t1","name":"StructuredOutput","input":{}}
                ]),
            ),
            user(
                "r1",
                "00:02",
                json!([
                    {"type":"tool_result","tool_use_id":"t1","is_error":true,"content":"Required field missing."}
                ]),
            ),
        ];
        let turns = read(&rows);
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].state, TurnState::Running);
        assert!(matches!(
            turns[0].agent().next(),
            Some(ConversationItem::Tool {
                status: Lifecycle::Failed,
                ..
            })
        ));
    }

    #[test]
    fn synthetic_filler_does_not_wake_a_notification_but_api_errors_are_visible() {
        let mut filler = assistant(
            "s1",
            "00:08",
            "stop_sequence",
            text("No response requested."),
        );
        filler["message"]["model"] = "<synthetic>".into();
        let mut error = assistant("s2", "00:09", "stop_sequence", text("API error"));
        error["message"]["model"] = "<synthetic>".into();
        error["isApiErrorMessage"] = true.into();
        let mut notification = user("n1", "00:07", "<task-notification>Cleanup finished.".into());
        notification["turnOrigin"] = "task_notification".into();
        let rows = [
            user("u1", "00:00", "Build it.".into()),
            assistant("a1", "00:05", "end_turn", text("Built.")),
            notification,
            filler,
            error,
        ];
        let turns = read(&rows[..4]);
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].state, TurnState::Ended);
        assert_eq!(turns[0].agent().count(), 1);

        let turns = read(&rows);
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[1].id.as_deref(), Some("n1"));
        assert!(matches!(turns[1].agent().next(),
            Some(ConversationItem::Message { text, .. }) if text == "API error"));
    }
}
