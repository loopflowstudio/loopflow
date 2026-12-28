//! Pi session files: `sessions/--<directory>--/<time>_<id>.jsonl` under
//! Pi's home, one entry per line.

use std::collections::{HashMap, HashSet};

#[cfg(test)]
use serde_json::Value;

use super::live::TurnState;
use super::{text_of, Calls, Launch, RequestSource, Row, ToolTiming, Turns};

/// A user message starts a turn, named by its entry id; a Loopflow
/// `custom_message` starts one once Pi answers it. Each assistant message is
/// one model call with its own usage and cost; its `stopReason` says whether
/// the turn goes on (`toolUse`), was cut off (`aborted`, `error`) or handed
/// back. Loopflow's own recording of a Pi turn names it by Loopflow's request
/// id, which the session file never holds.
#[cfg(test)]
fn read(rows: &[Value]) -> Vec<super::Turn> {
    super::read_values(crate::HarnessKind::Pi, rows)
}

pub(super) fn normalize<'a>(rows: impl Iterator<Item = Row<'a>>, mut turns: Turns) -> Turns {
    let mut calls = Calls::default();
    for row in rows {
        let Some(entry) = turns.enter(row) else {
            continue;
        };
        let id = entry["id"].as_str().unwrap_or_default();
        let stamp = || entry["timestamp"].as_str().map(str::to_owned);
        let message = &entry["message"];
        match (entry["type"].as_str(), message["role"].as_str()) {
            (Some("custom_message"), _) => {
                turns.request(stamp(), text_of(&entry["content"]), RequestSource::Injected);
                turns.wake(Some(id.to_owned()), stamp(), false);
            }
            (Some("message"), Some("user")) => {
                let text = text_of(&message["content"]);
                let from = if Launch::parse(&text).is_some() || text.contains("<lf:") {
                    RequestSource::Injected
                } else {
                    RequestSource::Person
                };
                turns.start(Some(id.to_owned()), stamp());
                turns.request(stamp(), text, from);
            }
            (Some("message"), Some("assistant")) => {
                turns.current();
                for part in message["content"].as_array().into_iter().flatten() {
                    match part["type"].as_str() {
                        Some("text") => turns.message(id, part["text"].as_str().unwrap_or("")),
                        Some("thinking") => {
                            turns.thought(id, part["thinking"].as_str().unwrap_or(""))
                        }
                        Some("toolCall") => turns.tool(
                            part["id"].as_str(),
                            part["name"].as_str(),
                            part["arguments"].clone(),
                            Default::default(),
                        ),
                        _ => {}
                    }
                }
                let usage = &message["usage"];
                let count = |key: &str| usage[key].as_u64();
                let turn = calls.add(
                    &mut turns,
                    "pi",
                    [
                        count("input"),
                        count("cacheRead"),
                        count("cacheWrite"),
                        count("output"),
                        count("reasoning"),
                    ],
                    usage["cost"]["total"].as_f64(),
                    message["model"].as_str(),
                );
                match message["stopReason"].as_str() {
                    Some("toolUse") => {}
                    Some(stop @ ("aborted" | "error")) => {
                        if stop == "error" {
                            turn.receipt.errors.push(message["errorMessage"].clone());
                        }
                        turns.end(TurnState::Interrupted, stamp());
                    }
                    _ => turns.end(TurnState::Ended, stamp()),
                }
            }
            (Some("message"), Some("toolResult")) => turns.resolve(
                Some(message["toolCallId"].as_str().unwrap_or_default()),
                message["isError"].as_bool() == Some(true),
                text_of(&message["content"]),
                message["durationMs"]
                    .as_u64()
                    .map_or(ToolTiming::Rows, |ms| ToolTiming::Measured(Some(ms))),
                message["details"]["exitCode"].as_i64(),
            ),
            _ => {}
        }
    }
    turns
}

/// Pi resumes the ancestors of the last entry. Keep just topology so a page
/// does not have to retain the bodies of abandoned or old entries.
#[derive(Debug)]
pub(super) struct Branch<K> {
    entries: HashMap<String, (Option<String>, K)>,
    head: Option<String>,
}

impl<K> Default for Branch<K> {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            head: None,
        }
    }
}

impl<K: Copy + Ord> Branch<K> {
    pub(super) fn is_empty(&self) -> bool {
        self.head.is_none()
    }

    pub(super) fn add(
        &mut self,
        kind: Option<&str>,
        id: Option<&str>,
        parent: Option<&str>,
        key: K,
    ) {
        let Some(id) = id.filter(|_| kind != Some("session")) else {
            return;
        };
        self.entries
            .insert(id.to_owned(), (parent.map(str::to_owned), key));
        self.head = Some(id.to_owned());
    }

    /// The newest abandoned ancestor changes on a fork and stays put on a
    /// normal append to the active head.
    pub(super) fn active(self) -> Option<(Vec<K>, Option<K>)> {
        let mut branch = Vec::new();
        let mut next = self.head.as_deref();
        let mut active = HashSet::new();
        while let Some((id, (parent, key))) = next.and_then(|id| self.entries.get_key_value(id)) {
            if !active.insert(id) {
                return None;
            }
            branch.push(*key);
            next = parent.as_deref();
        }
        branch.reverse();
        let abandoned = self
            .entries
            .iter()
            .filter(|(id, _)| !active.contains(*id))
            .map(|(_, (_, key))| *key)
            .max();
        Some((branch, abandoned))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use loopflow_model::chat::types::{ConversationItem, Lifecycle};

    #[test]
    fn a_pi_session_reads_only_the_branch_it_resumes_with_its_turn_end_and_cost() {
        let entry = |id: &str, parent: Option<&str>, message: Value| {
            serde_json::json!({"type":"message","id":id,"parentId":parent,
                "timestamp":"2026-10-18T23:14:46.212Z","message":message})
        };
        let rows = [
            serde_json::json!({"type":"session","version":3,"id":"s","cwd":"/repo"}),
            serde_json::json!({"type":"model_change","id":"m","parentId":null}),
            entry(
                "sys",
                Some("m"),
                serde_json::json!({"role":"system","content":""}),
            ),
            entry(
                "u1",
                Some("sys"),
                serde_json::json!({"role":"user","content":[{"type":"text","text":"List files"}]}),
            ),
            entry(
                "a1",
                Some("u1"),
                serde_json::json!({"role":"assistant","model":"gemini-4-argon","stopReason":"toolUse",
                "usage":{"input":900,"output":20,"cacheRead":100,"cacheWrite":75,"reasoning":5,
                    "cost":{"total":0.25}},
                "content":[
                {"type":"thinking","thinking":"use ls"},
                {"type":"toolCall","id":"c1","name":"bash","arguments":{"command":"ls"}}]}),
            ),
            entry(
                "r1",
                Some("a1"),
                serde_json::json!({"role":"toolResult","toolCallId":"c1","isError":true,
                "content":[{"type":"text","text":"denied"}]}),
            ),
            entry(
                "abandoned",
                Some("u1"),
                serde_json::json!({"role":"assistant","content":[{"type":"text","text":"forked away"}]}),
            ),
            entry(
                "a2",
                Some("r1"),
                serde_json::json!({"role":"assistant","model":"gemini-4-argon","stopReason":"stop",
                "usage":{"input":50,"output":10,"cacheRead":950,"cacheWrite":0,"reasoning":0,
                    "cost":{"total":0.5}},
                "content":[{"type":"text","text":"ls was denied"}]}),
            ),
        ];
        let turns = read(&rows);
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].requests().next().unwrap().text, "List files");
        assert_eq!(turns[0].id.as_deref(), Some("u1"));
        assert_eq!(turns[0].state, TurnState::Ended);
        assert_eq!(turns[0].model.as_deref(), Some("gemini-4-argon"));
        assert_eq!(
            turns[0].usage,
            Some(crate::transcript::live::TurnUsage {
                input_tokens: 2075,
                cached_input_tokens: 1050,
                output_tokens: 30,
            })
        );
        assert_eq!(turns[0].receipt.usage["usage"]["cost_usd"], 0.75);
        assert_eq!(turns[0].receipt.usage["usage"]["reasoning_tokens"], 5);
        assert_eq!(turns[0].receipt.usage["usage"]["peak_input_tokens"], 1075);
        let said = turns[0].agent().collect::<Vec<_>>();
        assert!(matches!(said[1],
            ConversationItem::Tool { status: Lifecycle::Failed, output: Some(output), .. } if output == "denied"));
        assert!(
            matches!(said[2], ConversationItem::Message { text, .. } if text == "ls was denied")
        );
        assert_eq!(said.len(), 3);
    }
}
