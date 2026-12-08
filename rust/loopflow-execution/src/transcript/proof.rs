//! Verification receipts from the bounded native transcript, with checkout
//! observations as the only evidence of later edits.

use std::collections::HashSet;

use anyhow::Result;
use loopflow_model::chat::types::Lifecycle;
use loopflow_model::contract::{
    ProofAvailability, ProofOutcome, ProofReceipt, ProviderTimestamp, TranscriptContent,
    TranscriptItemContent, TranscriptToolEffect, TranscriptTurnState, WorkProof,
};
use loopflow_model::durable::TaskId;
use loopflow_storage::session::LfSession;
use loopflow_storage::sqlite::{sessions::HistorySelection, SqliteStore};
use serde_json::Value;
use time::{format_description::well_known::Rfc3339, Duration, OffsetDateTime};

use super::session_transcript_page;
use crate::git::turn_snapshots;
use crate::store::{session_projection::session_summary, ProcessIdentityEvidence};

const SESSIONS: usize = 24;
const INPUTS: usize = 128;
const PAGES: usize = 16;
const TOOLS: usize = 500;
const RECEIPTS: usize = 64;

pub fn work_proof(store: &SqliteStore, work: &TaskId) -> Result<WorkProof> {
    let history = store.pending_inputs(
        None,
        None,
        Some(work.as_str()),
        None,
        (0, true, Some(INPUTS)),
        HistorySelection::Local,
    )?;
    let mut proof = WorkProof {
        receipts: Vec::new(),
        availability: ProofAvailability::Available {},
        truncated: history.truncated,
    };
    let mut seen = HashSet::new();
    let mut sessions = Vec::new();
    for input in history.inputs {
        if !seen.insert(input.session_id.clone()) {
            continue;
        }
        let Some(session) = store.session(&input.session_id)? else {
            continue;
        };
        if session.task_id.as_ref() != Some(work) {
            continue;
        }
        if sessions.len() == SESSIONS {
            proof.truncated = true;
            break;
        }
        scan_session(store, &session, &mut proof);
        sessions.push(session);
    }
    proof
        .receipts
        .sort_by_cached_key(|receipt| std::cmp::Reverse(timestamp(receipt.at.as_ref())));
    proof.truncated |= proof.receipts.len() > RECEIPTS;
    proof.receipts.truncate(RECEIPTS);

    if let Some(oldest) = proof.receipts.iter().filter_map(completed_at).min() {
        let mut latest = None;
        for session in sessions {
            let bound_at = session
                .bound_at
                .and_then(|at| OffsetDateTime::from_unix_timestamp(at).ok());
            let after = oldest
                .max(bound_at.unwrap_or(oldest))
                .max(latest.unwrap_or(oldest));
            match turn_snapshots::latest_edit(store, &session, after) {
                Ok(at) => latest = latest.max(at),
                Err(error) => unavailable(
                    &mut proof,
                    &session,
                    &format!("Checkout snapshots: {error}"),
                ),
            }
        }
        for receipt in &mut proof.receipts {
            receipt.stale_after_edits = completed_at(receipt)
                .zip(latest)
                .is_some_and(|(checked, edited)| checked < edited);
        }
    }

    Ok(proof)
}

#[cfg(test)]
mod tests;

fn scan_session(store: &SqliteStore, session: &LfSession, proof: &mut WorkProof) {
    let mut before = None;
    let mut remaining = TOOLS;
    for _ in 0..PAGES {
        let page = match session_transcript_page(store, session.id.as_str(), before.as_deref()) {
            Ok(page) => page,
            Err(error) => {
                unavailable(proof, session, &format!("{error:#}"));
                return;
            }
        };
        let Some(conversation) = page.conversation else {
            return;
        };
        let live_tail = before.is_none() && page.session.ended_at.is_none();
        before = conversation.window.older;
        match conversation.content {
            TranscriptContent::Read { turns } => {
                let mut live = live_tail;
                let mut live_agent = None;
                for turn in turns.into_iter().rev() {
                    for item in turn.items.into_iter().rev() {
                        let TranscriptItemContent::Tool {
                            effect,
                            exit_code,
                            status,
                            duration_ms,
                            input,
                            subject,
                            ..
                        } = item.content
                        else {
                            continue;
                        };
                        if remaining == 0 {
                            proof.truncated = true;
                            return;
                        }
                        remaining -= 1;
                        if effect != TranscriptToolEffect::Runs
                            || session.bound_at.is_some_and(|bound| {
                                timestamp(item.at.as_ref())
                                    .is_none_or(|at| at.unix_timestamp() < bound)
                            })
                        {
                            continue;
                        }
                        let complete = input
                            .filter(|input| input.more.is_none())
                            .and_then(|input| serde_json::from_str::<Value>(&input.text).ok())
                            .and_then(command_line);
                        let Some(command) = complete
                            .as_deref()
                            .or_else(|| subject.as_ref().map(|subject| subject.text.as_str()))
                        else {
                            continue;
                        };
                        let Some(direct) = verification(command) else {
                            continue;
                        };
                        let outcome = match (direct && complete.is_some(), exit_code, status) {
                            (true, Some(0), _) => ProofOutcome::Passed,
                            (true, Some(_), _) => ProofOutcome::Failed,
                            (true, None, Lifecycle::Running)
                                if live && turn.state == TranscriptTurnState::Running =>
                            {
                                let observed = live_agent.get_or_insert_with(|| {
                                    let now = loopflow_storage::rows::now_unix();
                                    match session_summary(store, session.id.as_str(), now) {
                                        Ok(summary) => summary.is_some_and(|summary| {
                                            summary.agent_process_evidence
                                                == ProcessIdentityEvidence::Live
                                        }),
                                        Err(error) => {
                                            unavailable(proof, session, &error.to_string());
                                            false
                                        }
                                    }
                                });
                                if *observed {
                                    ProofOutcome::Running
                                } else {
                                    ProofOutcome::Unknown
                                }
                            }
                            _ => ProofOutcome::Unknown,
                        };
                        proof.receipts.push(ProofReceipt {
                            command: command.chars().take(240).collect(),
                            outcome,
                            duration_ms,
                            at: item.at,
                            session_id: session.id.clone(),
                            stale_after_edits: false,
                        });
                    }
                    live = false;
                }
            }
            TranscriptContent::FactsOnly { reason, .. }
            | TranscriptContent::Unreadable { reason, .. } => {
                unavailable(proof, session, &reason);
            }
            _ => {}
        }
        if before.is_none() {
            return;
        }
    }
    proof.truncated = true;
}

fn unavailable(proof: &mut WorkProof, session: &LfSession, reason: &str) {
    if matches!(proof.availability, ProofAvailability::Available {}) {
        proof.availability = ProofAvailability::Unavailable {
            reason: format!(
                "Session {}: {}",
                session.id,
                reason.chars().take(240).collect::<String>()
            ),
        };
    }
}

fn timestamp(at: Option<&ProviderTimestamp>) -> Option<OffsetDateTime> {
    OffsetDateTime::parse(&at?.0, &Rfc3339).ok()
}

fn completed_at(receipt: &ProofReceipt) -> Option<OffsetDateTime> {
    let at = timestamp(receipt.at.as_ref())?;
    at.checked_add(Duration::milliseconds(
        i64::try_from(receipt.duration_ms.unwrap_or(0)).ok()?,
    ))
}

fn command_line(input: Value) -> Option<String> {
    let input = match input {
        Value::String(json) => serde_json::from_str(&json).ok()?,
        input => input,
    };
    ["command", "cmd", "CommandLine"]
        .into_iter()
        .find_map(|field| match &input[field] {
            Value::String(line) => Some(line.clone()),
            Value::Array(argv) => {
                let words = argv.iter().map(Value::as_str).collect::<Option<Vec<_>>>()?;
                shlex::try_join(words).ok()
            }
            _ => None,
        })
}

/// Some tool results report the shell's own exit status. A compound command
/// or expansion can mask verification failure even if the shell returns zero.
fn verification(command: &str) -> Option<bool> {
    let line = command.trim_start();
    let mut quote = None;
    let mut escaped = false;
    let mut expansion = false;
    let mut end = line.len();
    for (index, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match (quote, ch) {
            (Some('\''), '\'') | (Some('"'), '"') => quote = None,
            (Some('\''), _) => {}
            (_, '\\') => escaped = true,
            (_, '$' | '`') => expansion = true,
            (None, '\'' | '"') => quote = Some(ch),
            (None, '|' | '&' | ';' | '(' | ')' | '\r' | '\n') => {
                end = index;
                break;
            }
            _ => {}
        }
    }

    let words = shlex::split(&line[..end])?;
    let mut args = words.iter().map(String::as_str).peekable();
    while args.peek().is_some_and(|word| {
        word.split_once('=').is_some_and(|(name, _)| {
            !name.is_empty()
                && name
                    .bytes()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == b'_')
        })
    }) {
        args.next();
    }
    let mut program = args.next()?;
    if program == "uv" && args.next()? == "run" {
        program = args.next()?;
    }
    let recognized = match program {
        "cargo" => {
            if args.peek().is_some_and(|arg| arg.starts_with('+')) {
                args.next();
            }
            args.next() == Some("test")
        }
        "swift" => args.next() == Some("test"),
        "python" | "python3" => args.next() == Some("-m") && args.next() == Some("pytest"),
        "pytest" => true,
        "ruff" => match args.next() {
            Some("check") => true,
            Some("format") => args.any(|arg| arg == "--check"),
            _ => false,
        },
        _ => false,
    };
    recognized.then_some(end == line.len() && !expansion)
}
