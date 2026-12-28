//! Codex rollouts: `response_item` rows carry the conversation; `event_msg`
//! rows repeat parts of it for the UI and mark where each run starts and ends.

use serde_json::{json, Map, Value};

use super::live::{TurnState, TurnUsage};
use loopflow_model::contract::TranscriptToolEffect;

use super::{text_of, tool_effect, RequestSource, Row, ToolTiming, Turns};

/// Turns are marked by `task_started`, `task_complete` and `turn_aborted`
/// events and named by their `turn_id`. `token_count` reports the
/// conversation's running total; a turn's usage is the total's growth across it.
pub(super) fn normalize<'a>(rows: impl Iterator<Item = Row<'a>>, mut turns: Turns) -> Turns {
    let mut tally = Tally::default();
    for row in rows {
        let Some(row) = turns.enter(row) else {
            continue;
        };
        let payload = &row["payload"];
        let stamp = || row["timestamp"].as_str().map(str::to_owned);
        match (row["type"].as_str(), payload["type"].as_str()) {
            (Some("response_item"), _) => item(&mut turns, row),
            (Some("event_msg"), Some("task_started")) => {
                turns.start(payload["turn_id"].as_str().map(str::to_owned), stamp());
                tally.start();
            }
            (Some("turn_context"), _) => {
                if let (Some(model), Some(turn)) = (payload["model"].as_str(), turns.open()) {
                    turn.model = Some(model.to_owned());
                }
            }
            (Some("event_msg"), Some("token_count")) => {
                let info = &payload["info"];
                if !info["total_token_usage"].is_object() {
                    continue;
                }
                // A report after a turn ended moves only the running total.
                if turns.open().is_none() && !turns.turns.is_empty() {
                    tally.count(info, true);
                    continue;
                }
                let turn = turns.current();
                tally.count(info, turn.started_at.is_some());
                let (usage, receipt) = tally.usage();
                turn.usage = Some(usage);
                turn.receipt.usage = receipt;
            }
            (Some("event_msg"), Some(end @ ("task_complete" | "turn_aborted"))) => {
                let state = if end == "task_complete" {
                    TurnState::Ended
                } else {
                    TurnState::Interrupted
                };
                turns.end(state, stamp());
                if let Some(turn) = turns.last_mut() {
                    turn.receipt.duration_ms = payload["duration_ms"].as_u64();
                }
            }
            _ => {}
        }
    }
    turns
}

/// The conversation's running token total, and where the current turn began.
#[derive(Debug, Default)]
struct Tally {
    /// The total when the turn started; absent until one is known.
    before: Option<Value>,
    /// `before` was taken from the turn's first report, not its start.
    partial: bool,
    total: Value,
    last: Value,
    window: Value,
    peak: u64,
}

impl Tally {
    fn start(&mut self) {
        self.before = Some(self.total.clone());
        self.partial = false;
        self.peak = 0;
    }

    /// `started` is whether the turn's start was among the rows read; one
    /// begun before them counts from its first report.
    fn count(&mut self, info: &Value, started: bool) {
        let total = &info["total_token_usage"];
        let last = &info["last_token_usage"];
        if !started && self.before.is_none() {
            self.before = Some(counters(total, |key, now| {
                now.saturating_sub(last[key].as_u64().unwrap_or(0))
            }));
            self.partial = true;
        }
        self.peak = self.peak.max(last["input_tokens"].as_u64().unwrap_or(0));
        self.total = total.clone();
        self.last = last.clone();
        self.window = info["model_context_window"].clone();
    }

    /// The turn's usage so far, and the same as its store row, which names
    /// these counters in camel case as Codex's app-server does.
    fn usage(&self) -> (TurnUsage, Value) {
        let total = &self.total;
        let before = self.before.as_ref().unwrap_or(&Value::Null);
        let grown = |key: &str| {
            let count = |from: &Value| from[key].as_u64().unwrap_or(0);
            count(total).saturating_sub(count(before))
        };
        let camel = |from: &Value| {
            Value::Object(
                counters(total, |key, _| from[key].as_u64().unwrap_or(0))
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(key, count)| (camel_case(key), count.clone()))
                    .collect::<Map<_, _>>(),
            )
        };
        (
            TurnUsage {
                input_tokens: grown("input_tokens"),
                cached_input_tokens: grown("cached_input_tokens"),
                output_tokens: grown("output_tokens"),
            },
            json!({
                "baseline": camel(before),
                "last": camel(&self.last),
                "total": camel(total),
                "modelContextWindow": self.window,
                "peakInputTokens": self.peak,
                "partial": self.partial,
            }),
        )
    }
}

/// Each of `total`'s counters, mapped.
fn counters(total: &Value, count: impl Fn(&str, u64) -> u64) -> Value {
    Value::Object(
        total
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(key, now)| Some((key.clone(), count(key, now.as_u64()?).into())))
            .collect::<Map<_, _>>(),
    )
}

fn camel_case(snake: &str) -> String {
    let mut out = String::new();
    let mut upper = false;
    for c in snake.chars() {
        match c {
            '_' => upper = true,
            c if upper => {
                out.extend(c.to_uppercase());
                upper = false;
            }
            c => out.push(c),
        }
    }
    out
}

fn item(turns: &mut Turns, row: &Value) {
    let item = &row["payload"];
    let id = item["id"].as_str().unwrap_or_default();
    match item["type"].as_str() {
        Some("message") => {
            let text = text_of(&item["content"]);
            match item["role"].as_str() {
                Some("user") => {
                    let from = if injected(&text) {
                        RequestSource::Injected
                    } else {
                        RequestSource::Person
                    };
                    turns.request(row["timestamp"].as_str().map(str::to_owned), text, from);
                }
                Some("assistant") => turns.message(id, &text),
                _ => {}
            }
        }
        Some("reasoning") => turns.thought(id, &text_of(&item["summary"])),
        Some("function_call") => turns.tool(
            item["call_id"].as_str(),
            item["name"].as_str(),
            Value::String(item["arguments"].as_str().unwrap_or_default().to_owned()),
        ),
        Some("custom_tool_call") => {
            let input = item["input"].as_str().unwrap_or_default();
            let name = item["name"].as_str();
            // Code mode routes every call through `exec`. A script that applies a
            // patch changes files and stays visible in Essential activity.
            let effect = if name == Some("exec") && input.contains("tools.apply_patch") {
                TranscriptToolEffect::Edits
            } else {
                tool_effect(name.unwrap_or("unknown"))
            };
            turns.tool_as(
                item["call_id"].as_str(),
                name,
                Value::String(input.to_owned()),
                effect,
                None,
                None,
            );
        }
        Some("function_call_output" | "custom_tool_call_output") => {
            let output = text_of(&item["output"]);
            let exit_code = command_exit(&output);
            turns.resolve(
                Some(item["call_id"].as_str().unwrap_or_default()),
                exit_code.is_some_and(|code| code != 0),
                output,
                ToolTiming::Rows,
                exit_code,
            );
        }
        _ => {}
    }
}

/// Instructions and context Codex and Loopflow write as user messages.
fn injected(text: &str) -> bool {
    let trimmed = text.trim_start();
    trimmed.is_empty()
        || trimmed.starts_with("# AGENTS.md instructions")
        || trimmed.starts_with("<environment_context>")
        || trimmed.starts_with("<user_instructions>")
        || trimmed.contains("<lf:")
}

/// Only the runner envelope supplies exit evidence. Stdout can contain
/// arbitrary exit-like strings, including the output of a nested command.
fn command_exit(output: &str) -> Option<i64> {
    if output.starts_with('{') {
        let result: Value = serde_json::from_str(output).ok()?;
        return result["metadata"]["exit_code"].as_i64();
    }
    let mut lines = output.lines();
    let header = lines.next()?;
    if let Some(code) = header.strip_prefix("Exit code: ") {
        return lines
            .next()?
            .starts_with("Output:")
            .then(|| code.parse().ok())
            .flatten();
    }
    header.strip_prefix("Chunk ID: ")?;
    lines.next()?.strip_prefix("Wall time: ")?;
    lines
        .next()?
        .strip_prefix("Process exited with code ")?
        .parse()
        .ok()
}
