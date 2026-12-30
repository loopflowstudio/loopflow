//! Pi 1.3 session events, decoded once each. A Loopflow turn ends at
//! agent_settled, not agent_end. Pi evidence carries no provider-account
//! inference.
use std::collections::BTreeMap;

use anyhow::Result;
use serde_json::{json, Value};

use crate::fact::{Decoded, ProviderFact, ProviderTurn, Signal};
use loopflow_model::chat::types::{ConversationEvent, ConversationItem, Lifecycle, TurnUsage};
use loopflow_model::id::AgentSessionId;

mod failure;
pub use failure::{classify, Failure};

#[derive(Debug, Clone, serde::Serialize, thiserror::Error)]
#[error("{code}: {message}")]
pub struct TurnError {
    code: &'static str,
    message: String,
}

impl TurnError {
    pub fn new(code: &'static str, message: &str) -> Self {
        Self {
            code,
            message: crate::redact::sanitize_error_message(message),
        }
    }

    pub fn code(&self) -> &'static str {
        self.code
    }

    pub fn model(message: &str) -> Self {
        Self::new(
            classify(message).map_or("pi_model_error", Failure::code),
            message,
        )
    }
}

/// One Loopflow turn in a Pi conversation.
#[derive(Debug)]
pub struct Turn {
    turn: ProviderTurn,
    id: String,
    usage: TurnUsage,
    messages: usize,
    /// Why the turn failed so far; a later message Pi answers clears it.
    error: Option<TurnError>,
    answered: bool,
    final_text: String,
    streamed_text: bool,
    tools: BTreeMap<String, ConversationItem>,
}

fn message_usage(message: &Value) -> TurnUsage {
    let usage = &message["usage"];
    let input = usage["input"].as_u64();
    let read = usage["cacheRead"].as_u64();
    let write = usage["cacheWrite"].as_u64();
    let total = input
        .zip(read)
        .zip(write)
        .and_then(|((a, b), c)| a.checked_add(b)?.checked_add(c));
    TurnUsage {
        input_tokens: input,
        output_tokens: usage["output"].as_u64(),
        total_input_tokens: total,
        peak_input_tokens: total,
        cache_read_tokens: read,
        cache_write_tokens: write,
        model: message["model"].as_str().map(str::to_owned),
        cost_usd: usage["cost"]["total"].as_f64(),
        ..Default::default()
    }
}

fn text_content(content: &Value) -> String {
    if let Some(text) = content.as_str() {
        return text.into();
    }
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|part| part["type"] == "text")
        .filter_map(|part| part["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

impl Turn {
    pub fn new(turn: ProviderTurn) -> Self {
        Self {
            id: turn.turn.clone(),
            turn,
            usage: TurnUsage::default(),
            messages: 0,
            error: None,
            answered: false,
            final_text: String::new(),
            streamed_text: false,
            tools: BTreeMap::new(),
        }
    }

    /// Decode one session event of this turn.
    pub fn event(&mut self, event: &Value) -> Vec<Decoded> {
        let mut facts = signals(event)
            .into_iter()
            .map(|signal| ProviderFact::Activity(signal).into())
            .collect();
        let display = self.display(event, &mut facts);
        facts.extend(display.into_iter().map(Decoded::from));
        facts
    }

    /// End the turn, as Pi settled it or as its stream died with `error`.
    /// A failure Pi already reported stays the turn's error.
    pub fn finish(&mut self, status: Lifecycle, error: Option<TurnError>) -> Vec<Decoded> {
        if self.error.is_none() {
            self.error = error;
        }
        let mut facts = Vec::new();
        let display = self.settle(status, &mut facts);
        facts.extend(display.into_iter().map(Decoded::from));
        facts
    }

    fn display(&mut self, event: &Value, facts: &mut Vec<Decoded>) -> Vec<ConversationEvent> {
        let mut out = Vec::new();
        match event["type"].as_str() {
            Some("message_update") => {
                let update = &event["assistantMessageEvent"];
                if let Some(content) = update["delta"].as_str() {
                    match update["type"].as_str() {
                        Some("text_delta") => {
                            self.streamed_text = true;
                            out.push(ConversationEvent::TextDelta {
                                turn_id: self.id.clone(),
                                content: content.into(),
                            });
                        }
                        Some("thinking_delta") => out.push(ConversationEvent::ReasoningDelta {
                            turn_id: self.id.clone(),
                            content: content.into(),
                        }),
                        _ => {}
                    }
                }
            }
            Some("message_end") if event["message"]["role"] == "assistant" => {
                let message = &event["message"];
                self.final_text = text_content(&message["content"]);
                self.answered =
                    message["stopReason"] == "stop" && !self.final_text.trim().is_empty();
                if !self.streamed_text && !self.final_text.is_empty() {
                    out.push(ConversationEvent::TextDelta {
                        turn_id: self.id.clone(),
                        content: self.final_text.clone(),
                    });
                }
                self.streamed_text = false;
                self.error = None;
                if message["stopReason"] == "error" {
                    let reason = message["errorMessage"]
                        .as_str()
                        .unwrap_or("Pi model request failed");
                    self.error = Some(TurnError::model(reason));
                }
                let usage = message_usage(message);
                if let Some(input_tokens) = usage.total_input_tokens {
                    facts.push(ProviderFact::Request { input_tokens }.into());
                }
                if self.messages == 0 {
                    self.usage = usage;
                } else {
                    self.add_usage(usage);
                }
                self.messages += 1;
                for (index, part) in message["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .enumerate()
                {
                    let id = format!("{}:{}:{index}", self.id, self.messages);
                    let item = match part["type"].as_str() {
                        Some("text") => ConversationItem::Message {
                            id,
                            text: part["text"].as_str().unwrap_or_default().into(),
                            phase: Some("commentary".into()),
                        },
                        Some("thinking") => ConversationItem::Thought {
                            id,
                            text: part["thinking"].as_str().unwrap_or_default().into(),
                        },
                        _ => continue,
                    };
                    out.push(ConversationEvent::ItemCompleted {
                        turn_id: self.id.clone(),
                        item,
                    });
                }
                if self.usage.is_reported() {
                    out.push(ConversationEvent::UsageCheckpoint {
                        turn_id: self.id.clone(),
                        usage: self.usage.clone(),
                        final_receipt: false,
                    });
                }
            }
            Some("tool_execution_start") => {
                if let Some(id) = event["toolCallId"].as_str() {
                    let item = ConversationItem::Tool {
                        id: id.into(),
                        name: event["toolName"].as_str().unwrap_or("unknown").into(),
                        status: Lifecycle::Running,
                        input: event.get("args").cloned(),
                        output: None,
                    };
                    self.tools.insert(id.into(), item.clone());
                    out.push(ConversationEvent::ItemStarted {
                        turn_id: self.id.clone(),
                        item,
                    });
                }
            }
            Some("tool_execution_end") => {
                if let Some(id) = event["toolCallId"].as_str() {
                    let mut item =
                        self.tools
                            .remove(id)
                            .unwrap_or_else(|| ConversationItem::Tool {
                                id: id.into(),
                                name: event["toolName"].as_str().unwrap_or("unknown").into(),
                                status: Lifecycle::Running,
                                input: None,
                                output: None,
                            });
                    if let ConversationItem::Tool { status, output, .. } = &mut item {
                        *status = if event["isError"] == true {
                            Lifecycle::Failed
                        } else {
                            Lifecycle::Completed
                        };
                        *output = Some(text_content(&event["result"]["content"]));
                    }
                    out.push(ConversationEvent::ItemCompleted {
                        turn_id: self.id.clone(),
                        item,
                    });
                }
            }
            Some("auto_retry_end") => {
                if event["success"] == true {
                    self.error = None;
                } else if let Some(reason) = event["finalError"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                {
                    self.error = Some(TurnError::model(reason));
                }
            }
            Some("agent_settled") => {
                if !self.answered && self.error.is_none() && event["aborted"] != true {
                    self.error = Some(TurnError::new(
                        "pi_empty_turn",
                        "Pi settled without a nonempty final answer",
                    ));
                }
                let status = if event["aborted"] == true {
                    Lifecycle::Interrupted
                } else if self.error.is_some() || !self.answered {
                    Lifecycle::Failed
                } else {
                    Lifecycle::Completed
                };
                out.extend(self.settle(status, facts));
            }
            _ => {}
        }
        out
    }

    fn add_usage(&mut self, usage: TurnUsage) {
        // A missing receipt makes the aggregate unknown, never zero.
        let sum = |a: Option<u64>, b: Option<u64>| a.zip(b).and_then(|(a, b)| a.checked_add(b));
        self.usage.input_tokens = sum(self.usage.input_tokens, usage.input_tokens);
        self.usage.output_tokens = sum(self.usage.output_tokens, usage.output_tokens);
        self.usage.total_input_tokens =
            sum(self.usage.total_input_tokens, usage.total_input_tokens);
        self.usage.cache_read_tokens = sum(self.usage.cache_read_tokens, usage.cache_read_tokens);
        self.usage.cache_write_tokens =
            sum(self.usage.cache_write_tokens, usage.cache_write_tokens);
        self.usage.peak_input_tokens = self
            .usage
            .peak_input_tokens
            .zip(usage.peak_input_tokens)
            .map(|(a, b)| a.max(b));
        self.usage.cost_usd = self.usage.cost_usd.zip(usage.cost_usd).map(|(a, b)| a + b);
        self.usage.model = usage.model;
    }

    fn settle(&mut self, status: Lifecycle, facts: &mut Vec<Decoded>) -> Vec<ConversationEvent> {
        let mut out = Vec::new();
        facts.push(ProviderFact::Activity(Signal::Yielded(status == Lifecycle::Completed)).into());
        if !self.final_text.is_empty() {
            out.push(ConversationEvent::ItemCompleted {
                turn_id: self.id.clone(),
                item: ConversationItem::Message {
                    id: format!("{}:final", self.id),
                    text: self.final_text.clone(),
                    phase: Some("final".into()),
                },
            });
        }
        for (_, mut item) in std::mem::take(&mut self.tools) {
            if let ConversationItem::Tool {
                status: item_status,
                ..
            } = &mut item
            {
                *item_status = status;
            }
            out.push(ConversationEvent::ItemCompleted {
                turn_id: self.id.clone(),
                item,
            });
        }
        if self.usage.is_reported() {
            out.push(ConversationEvent::UsageCheckpoint {
                turn_id: self.id.clone(),
                usage: self.usage.clone(),
                final_receipt: true,
            });
        }
        if status != Lifecycle::Failed {
            self.error = None;
        }
        if let Some(error) = &self.error {
            out.push(ConversationEvent::Error {
                code: error.code.into(),
                message: error.message.clone(),
                evidence: None,
            });
        }
        facts.push(
            ProviderFact::TurnCompleted {
                turn: Some(self.turn.clone()),
                status,
                detail: json!({"status": status.name(), "error": self.error}),
            }
            .into(),
        );
        out.push(ConversationEvent::TurnCompleted {
            turn_id: self.id.clone(),
            status,
        });
        out
    }
}

/// What one session event says about availability; settlement yields through
/// `settle`, which knows how the turn ended.
fn signals(value: &Value) -> Vec<Signal> {
    match value["type"].as_str() {
        Some("agent_start" | "message_update") => vec![Signal::Working],
        Some("tool_execution_start") => value["toolCallId"]
            .as_str()
            .map(|id| Signal::ToolStarted(id.into()))
            .into_iter()
            .collect(),
        Some("tool_execution_end") => value["toolCallId"]
            .as_str()
            .map(|id| Signal::ToolResolved(id.into()))
            .into_iter()
            .collect(),
        _ => Vec::new(),
    }
}

/// One callback from Pi's native extension, which counts its own
/// availability and supplies cumulative turn evidence.
pub fn native(thread: &AgentSessionId, value: &Value) -> Result<Vec<Decoded>> {
    let turn = value["turn"].as_str();
    let require_turn = || -> Result<ProviderTurn> {
        Ok(ProviderTurn {
            thread: thread.clone(),
            turn: turn
                .ok_or_else(|| anyhow::anyhow!("Pi event has no turn"))?
                .into(),
        })
    };
    let mut out = Vec::new();
    if value["type"] == "agent_start" {
        let turn = require_turn()?;
        out.push(
            ProviderFact::TurnAnswered {
                request: turn.turn.clone(),
                turn,
            }
            .into(),
        );
    }
    let settled = value["type"] == "agent_settled";
    let mut yielded = turn.is_none() && value["type"] == "ui_prompt_end";
    if settled || (value["type"] == "message_end" && value["message"]["role"] == "assistant") {
        let mut state = Turn::new(require_turn()?);
        let mut latest = Vec::new();
        for event in value["events"].as_array().into_iter().flatten() {
            // The extension supplies cumulative evidence; retain only the latest
            // checkpoint. Existing receipt keys make repeated observations idempotent.
            latest = state.event(event);
        }
        if settled {
            latest = state.event(value);
        }
        yielded = latest.iter().any(|decoded| {
            matches!(
                decoded,
                Decoded::Fact(ProviderFact::TurnCompleted {
                    status: Lifecycle::Completed,
                    ..
                })
            )
        });
        // The extension's own counts describe availability, not replayed signals.
        let completed: Vec<_> = latest
            .into_iter()
            .filter(|decoded| matches!(decoded, Decoded::Fact(ProviderFact::TurnCompleted { .. })))
            .collect();
        // Each callback reaches its own writer, which never saw `agent_start`,
        // so the end names the turn it answered again for its input's row.
        if !completed.is_empty() {
            let turn = require_turn()?;
            out.push(
                ProviderFact::TurnAnswered {
                    request: turn.turn.clone(),
                    turn,
                }
                .into(),
            );
        }
        out.extend(completed);
    }
    let count = |key: &str| -> Result<usize> {
        Ok(value[key]
            .as_u64()
            .ok_or_else(|| anyhow::anyhow!("Pi callback has no {key} count"))? as usize)
    };
    out.push(
        ProviderFact::AvailabilityReading {
            open_tools: count("openTools")?,
            pending_input: count("pendingInput")?,
            yielded,
            settled,
        }
        .into(),
    );
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use Failure::*;

    fn turn() -> Turn {
        Turn::new(ProviderTurn {
            thread: "session.jsonl".into(),
            turn: "1".into(),
        })
    }

    // Trimmed Pi RPC probe events, plus a synthetic answer quoting diagnostics.
    #[test]
    fn only_the_settled_failure_is_reported_before_completion() {
        for (trace, expected) in [
            (
                include_str!("testdata/pi_usage_limit.jsonl"),
                Some(UsageLimit),
            ),
            (
                include_str!("testdata/pi_auth_error.jsonl"),
                Some(CredentialInvalidated),
            ),
            (
                include_str!("testdata/pi_model_not_found.jsonl"),
                Some(ModelUnavailable),
            ),
            (
                include_str!("testdata/pi_transient_retry_exhausted.jsonl"),
                Some(Capacity),
            ),
            (include_str!("testdata/pi_prose_not_error.jsonl"), None),
        ] {
            let mut turn = turn();
            let events: Vec<_> = trace
                .lines()
                .flat_map(|line| turn.event(&serde_json::from_str(line).unwrap()))
                .filter_map(|d| match d {
                    Decoded::Display(
                        e @ (ConversationEvent::Error { .. }
                        | ConversationEvent::TurnCompleted { .. }),
                    ) => Some(e),
                    _ => None,
                })
                .collect();
            if let Some(failure) = expected {
                assert!(
                    matches!(events.as_slice(), [
                    ConversationEvent::Error { code, .. },
                    ConversationEvent::TurnCompleted { status: Lifecycle::Failed, .. }
                ] if code == failure.code()),
                    "{events:?}"
                );
            } else {
                assert!(matches!(
                    events.as_slice(),
                    [ConversationEvent::TurnCompleted {
                        status: Lifecycle::Completed,
                        ..
                    }]
                ));
            }
        }
    }

    #[test]
    fn retry_can_recover_be_interrupted_or_supply_a_new_final_error() {
        for status in [
            Lifecycle::Interrupted,
            Lifecycle::Completed,
            Lifecycle::Failed,
        ] {
            let mut turn = turn();
            let mut events = turn.event(&json!({"type":"message_end","message":{"role":"assistant","stopReason":"error","errorMessage":"Connection error."}}));
            if status == Lifecycle::Completed {
                events.extend(turn.event(&json!({"type":"message_end","message":{"role":"assistant","stopReason":"stop","content":"done"}})));
                events.extend(turn.event(&json!({"type":"auto_retry_end","success":true})));
            } else {
                events.extend(turn.event(&json!({"type":"auto_retry_end","success":false,"finalError":"401 Incorrect API key provided: sensitive-key, Bearer sensitive-token"})));
            }
            events.extend(turn.event(
                &json!({"type":"agent_settled","aborted":status == Lifecycle::Interrupted}),
            ));
            assert!(!format!("{events:?}").contains("sensitive"));
            let errors: Vec<_> = events
                .iter()
                .filter_map(|e| match e {
                    Decoded::Display(ConversationEvent::Error { code, .. }) => Some(code.as_str()),
                    _ => None,
                })
                .collect();
            assert!(
                matches!(events.last(), Some(Decoded::Display(ConversationEvent::TurnCompleted {status: actual, ..})) if *actual == status)
            );
            if status == Lifecycle::Failed {
                assert_eq!(errors, [CredentialInvalidated.code()]);
            } else {
                assert!(errors.is_empty());
            }
        }
    }

    #[test]
    fn provider_diagnostics_distinguish_refusals_from_retryable_errors() {
        for (kind, messages) in [
            (
                CredentialInvalidated,
                &[
                    "401 authentication_error",
                    "OpenAI API error (401): invalid_api_key",
                    "Authentication failed for \"anthropic\". Credentials may have expired",
                    "invalid_grant",
                    "token refresh failed",
                    "429 quota exceeded\nHTTP 401",
                ][..],
            ),
            (
                SignedOut,
                &[
                    "No API key found for the selected model",
                    "No API key for anthropic",
                    "No models available",
                ],
            ),
            (
                UsageLimit,
                &[
                    "OpenAI API error (429): insufficient_quota",
                    "You have hit your ChatGPT usage limit (plus plan)",
                    "subscription_sharing_workplace_individual_usage_limit_exceeded",
                    "GoUsageLimitError",
                    "FreeUsageLimitError",
                    "Monthly usage limit reached",
                    "Monthly Google AI Ultra allowance reached",
                    "429 RESOURCE_EXHAUSTED quota exceeded",
                ],
            ),
            (
                ModelUnavailable,
                &[
                    "Error: Model \"foo\" not found. Use --list-models to see available models.",
                    "Unknown provider: foo",
                    "404 not_found_error model: claude",
                    r#"{"code":404,"message":"models/foo","status":"NOT_FOUND"}"#,
                    "foo is not available on the Google AI Ultra plan",
                ],
            ),
            (
                Capacity,
                &["429: engine_overloaded_error", "529 overloaded_error"],
            ),
            (
                RateLimit,
                &[
                    "429 rate_limit_error",
                    r#"{"error":{"code":429,"status":"RESOURCE_EXHAUSTED"}}"#,
                    "status code 429",
                ],
            ),
            (
                Unavailable,
                &[
                    "OpenAI API error (503): server_error",
                    r#"{"code":503,"status":"UNAVAILABLE"}"#,
                    "status 502",
                    "HTTP 500",
                    "504: gateway",
                    "520 unknown",
                    "524 timeout",
                    "525 handshake",
                ],
            ),
            (
                Transport,
                &[
                    "Connection error.",
                    "Connection error.: other side closed (UND_ERR_SOCKET)",
                ],
            ),
        ] {
            for message in messages {
                assert_eq!(classify(message), Some(kind), "{message}");
            }
        }
        for message in [
            "content_filter",
            "context_length_exceeded: 503 tokens",
            "expected 429 bytes",
            "404 not_found_error\nmodel: abc",
            "4290",
            "Pi model request failed",
        ] {
            assert_eq!(classify(message), None, "{message}");
        }
    }
}
