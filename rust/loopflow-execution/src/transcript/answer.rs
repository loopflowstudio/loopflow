//! A turn's final answer, read from the transcript its provider keeps. A
//! transcript that is gone, unreadable or without the turn is an error naming
//! the file, never an empty answer. The turn's row in history keeps a copy
//! for people, read only when the transcript is gone; routing never reads it.

use anyhow::{anyhow, Context, Result};
use loopflow_model::chat::types::{ConversationItem, Lifecycle};
use loopflow_storage::sqlite::SqliteStore;

use super::{locate, Gap, Located};
use loopflow_harness::transcript::{json_lines, read, Source, Turn};
use loopflow_harness::HarnessKind;

/// The final answer of the turn that last answered `input`; `None` when no
/// turn of it completed, or the turn ended without saying anything.
///
/// # Errors
/// When the input's provider transcript cannot be found or read, or holds no
/// such turn.
pub fn input_final_answer(store: &SqliteStore, input: &str) -> Result<Option<String>> {
    let Some(answered) = store.input_answered_turn(input)? else {
        return Ok(None);
    };
    let harness = answered
        .provider
        .as_deref()
        .and_then(HarnessKind::parse)
        .ok_or_else(|| anyhow!("input {input} names no provider whose transcript lf reads"))?;
    let source = match locate(store, harness, &answered.thread, &answered.cwd)? {
        Located::Found { source, .. } => source,
        Located::Gone(gap) => {
            let gone = match gap {
                Gap::AccountHomeRemoved => "its account home was removed".to_owned(),
                Gap::FileMissing { home } => format!("{} has no file for it", home.display()),
            };
            let error = anyhow!(
                "the transcript of conversation {} that answered {input} is gone: {gone}",
                answered.thread
            );
            tracing::warn!(%error, "final answer unavailable");
            return Err(error);
        }
    };
    last_assistant_message(harness, &source, &answered.turn)
        .with_context(|| {
            format!(
                "read the final answer of {input} from {}",
                source.path().display()
            )
        })
        .inspect_err(|error| {
            tracing::warn!(error = format!("{error:#}"), "final answer unavailable")
        })
}

/// The final answer of `input` for a person reading it later: the
/// transcript's, or when the transcript cannot answer, the copy its turn's
/// row in history kept.
///
/// # Errors
/// When the transcript cannot answer and history kept no copy.
pub fn input_final_answer_for_people(store: &SqliteStore, input: &str) -> Result<Option<String>> {
    input_final_answer(store, input).or_else(|error| {
        let kept = store.input_recorded_answer(input)?;
        kept.map(Some).ok_or(error)
    })
}

/// What the agent said last in turn `turn` of a transcript, one reader per
/// provider: Codex's own record of the turn's last message, Claude's
/// structured answer or final message across background-task continuations,
/// and the final message of the others.
/// `None` when the turn ended without one.
///
/// # Errors
/// When the transcript cannot be read or holds no such turn.
fn last_assistant_message(
    harness: HarnessKind,
    source: &Source,
    turn: &str,
) -> Result<Option<String>> {
    if harness == HarnessKind::Codex {
        let completed = json_lines(source.path()).find(|row| {
            row["type"] == "event_msg"
                && row["payload"]["type"] == "task_complete"
                && row["payload"]["turn_id"] == turn
        });
        let completed = completed.ok_or_else(|| anyhow!("it has no completed turn {turn}"))?;
        return Ok(completed["payload"]["last_agent_message"]
            .as_str()
            .map(str::to_owned));
    }
    let turns = read(harness, source)?;
    let found = turns
        .iter()
        .rposition(|candidate| candidate.id.as_deref() == Some(turn))
        // Pi names its turns differently from what lf records.
        .or_else(|| {
            (harness == HarnessKind::Pi)
                .then(|| turns.len().checked_sub(1))
                .flatten()
        })
        .ok_or_else(|| anyhow!("it has no turn {turn}"))?;
    Ok(final_answer(&turns, found))
}

/// A turn's latest structured answer or final message, including its
/// background-task continuations. Claude keeps structured answers as
/// `StructuredOutput` tool calls.
pub(super) fn final_answer(turns: &[Turn], position: usize) -> Option<String> {
    let continuations = turns[position + 1..]
        .iter()
        .take_while(|turn| turn.continuation)
        .count();
    let turns = &turns[position..=position + continuations];
    let items = || turns.iter().rev().flat_map(|turn| turn.agent().rev());
    let structured = items().find_map(|item| match item {
        ConversationItem::Tool {
            name,
            input: Some(input),
            status,
            ..
        } if name == "StructuredOutput" && *status != Lifecycle::Failed => Some(input.to_string()),
        _ => None,
    });
    structured.or_else(|| {
        items().find_map(|item| match item {
            ConversationItem::Message { text, phase, .. }
                if phase.as_deref().is_none_or(|phase| phase == "final_answer")
                    && !text.trim().is_empty() =>
            {
                Some(text.clone())
            }
            _ => None,
        })
    })
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{input_final_answer, input_final_answer_for_people, last_assistant_message};
    use loopflow_harness::transcript::{json_lines, Source};
    use loopflow_harness::HarnessKind;
    use serde_json::{json, Value};

    fn testdata(name: &str) -> Source {
        Source::File(loopflow_harness::transcript::testdata(name))
    }

    fn transcript(dir: &Path, rows: &[Value]) -> Source {
        let path: PathBuf = dir.join("conversation.jsonl");
        let lines: Vec<String> = rows.iter().map(ToString::to_string).collect();
        std::fs::write(&path, lines.join("\n")).unwrap();
        Source::File(path)
    }

    #[test]
    fn codex_answers_with_the_last_message_it_recorded_for_the_turn() {
        let rollout = testdata("codex_rollout.jsonl");
        assert_eq!(
            last_assistant_message(HarnessKind::Codex, &rollout, "turn-2").unwrap(),
            Some("Done again.".into())
        );
        let missing = last_assistant_message(HarnessKind::Codex, &rollout, "turn-9").unwrap_err();
        assert!(missing.to_string().contains("turn-9"), "{missing}");
    }

    #[test]
    fn claude_answers_with_its_structured_output_or_its_last_message() {
        let dir = tempfile::tempdir().unwrap();
        let user = |uuid: &str| {
            serde_json::json!({"type":"user","uuid":uuid,"timestamp":"2026-11-16T10:00:00Z",
                "message":{"role":"user","content":"go"}})
        };
        let assistant = |content: serde_json::Value| {
            serde_json::json!({"type":"assistant","uuid":"a","timestamp":"2026-11-16T10:00:01Z",
                "message":{"id":"m","role":"assistant","stop_reason":"end_turn","content":content}})
        };
        let decision = serde_json::json!({"decision":"advance","summary":"done"});
        let source = transcript(
            dir.path(),
            &[
                user("text-turn"),
                assistant(serde_json::json!([{"type":"text","text":"Plain answer."}])),
                user("structured-turn"),
                assistant(serde_json::json!([
                    {"type":"tool_use","id":"t1","name":"StructuredOutput","input":decision}])),
                assistant(serde_json::json!([{"type":"text","text":"Decided."}])),
            ],
        );
        assert_eq!(
            last_assistant_message(HarnessKind::Claude, &source, "text-turn").unwrap(),
            Some("Plain answer.".into())
        );
        let structured =
            last_assistant_message(HarnessKind::Claude, &source, "structured-turn").unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&structured.unwrap()).unwrap(),
            decision
        );
        assert!(last_assistant_message(HarnessKind::Claude, &source, "other").is_err());
    }

    #[test]
    fn a_rejected_structured_output_is_not_an_answer() {
        let dir = tempfile::tempdir().unwrap();
        let mut rows = vec![
            json!({"type":"user","uuid":"u1","message":{"content":"<lf:message>Decide.</lf:message>"}}),
            json!({"type":"assistant","message":{"content":[
                {"type":"tool_use","id":"t1","name":"StructuredOutput","input":{}}]}}),
            json!({"type":"user","message":{"content":[
                {"type":"tool_result","tool_use_id":"t1","is_error":true,"content":"Required field missing."}]}}),
        ];
        let answer = |rows: &[Value]| {
            let source = transcript(dir.path(), rows);
            last_assistant_message(HarnessKind::Claude, &source, "u1").unwrap()
        };
        assert_eq!(answer(&rows), None);
        rows.extend([
            json!({"type":"assistant","message":{"content":[
                {"type":"tool_use","id":"t2","name":"StructuredOutput","input":{"decision":"advance"}}]}}),
            json!({"type":"user","toolEndsTurn":true,"message":{"content":[
                {"type":"tool_result","tool_use_id":"t2","content":"Structured output received."}]}}),
        ]);
        assert_eq!(
            answer(&rows),
            Some(json!({"decision":"advance"}).to_string())
        );
    }

    #[test]
    fn claude_answers_with_the_latest_structured_output_before_the_next_steer() {
        let source = testdata("claude_structured_output.jsonl");
        let answer = |turn| last_assistant_message(HarnessKind::Claude, &source, turn).unwrap();
        assert_eq!(
            answer("u1"),
            Some(json!({"summary":"Build passed"}).to_string())
        );
        assert_eq!(
            answer("u2"),
            Some(json!({"summary":"Tests passed"}).to_string())
        );
    }

    #[test]
    fn a_claude_steer_mentioning_a_task_notification_has_its_own_answer() {
        let dir = tempfile::tempdir().unwrap();
        let fixture = testdata("claude_structured_output.jsonl");
        let rows = json_lines(fixture.path())
            .map(|mut row| {
                if row["uuid"] == "u2" {
                    row["message"]["content"] =
                        "<lf:message>Run the tests and check the <task-notification> tag.</lf:message>"
                            .into();
                }
                row
            })
            .collect::<Vec<_>>();
        let source = transcript(dir.path(), &rows);
        let answer = |turn| last_assistant_message(HarnessKind::Claude, &source, turn).unwrap();
        assert_eq!(
            answer("u1"),
            Some(json!({"summary":"Build passed"}).to_string())
        );
        assert_eq!(
            answer("u2"),
            Some(json!({"summary":"Tests passed"}).to_string())
        );
    }

    #[test]
    fn claude_follows_chained_notifications_to_the_latest_answer() {
        let dir = tempfile::tempdir().unwrap();
        let source = testdata("claude_structured_output.jsonl");
        // The cleanup notification gets an answer in this replay.
        let mut rows = json_lines(source.path())
            .filter(|row| row["uuid"] != "u2")
            .collect::<Vec<_>>();
        let answer = |rows: &[Value]| {
            let source = transcript(dir.path(), rows);
            last_assistant_message(HarnessKind::Claude, &source, "u1").unwrap()
        };
        assert_eq!(
            answer(&rows),
            Some(json!({"summary":"Tests passed"}).to_string())
        );

        // If cleanup only produces prose, the build's structured answer still wins.
        rows.truncate(rows.len() - 2);
        rows.push(
            json!({"type":"assistant","message":{"stop_reason":"end_turn","content":[
            {"type":"text","text":"Cleanup finished."}]}}),
        );
        assert_eq!(
            answer(&rows),
            Some(json!({"summary":"Build passed"}).to_string())
        );
    }

    #[test]
    fn a_completed_turn_whose_transcript_is_gone_fails_and_says_where() {
        let home = tempfile::tempdir().unwrap();
        let store = crate::store::opening::open_ephemeral(&home.path().join("store.db")).unwrap();
        let input = crate::session_record::new_artifact_key();
        let session = store.test_session("conversation", &input);
        assert_eq!(input_final_answer(&store, &input).unwrap(), None);
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE agent_sessions SET provider='codex' WHERE id=?1",
                [&session.id],
            )
            .unwrap();
        loopflow_storage::test_fixture::record_captured_start(&store, &session.id, "turn");
        let captured = store
            .session(&session.id)
            .unwrap()
            .unwrap()
            .captured
            .unwrap();
        let completed = serde_json::json!({"status":"completed"});
        store
            .record_answered_turn_end(captured, &"thread".into(), "turn", 1, &completed)
            .unwrap();
        let gone = format!("{:#}", input_final_answer(&store, &input).unwrap_err());
        assert!(
            gone.contains("thread") && gone.contains("is gone"),
            "{gone}"
        );
        // A person still reads the copy the turn's row kept; routing never does.
        store.record_turn_final_message(&session.id, &"thread".into(), "turn", "Kept answer.");
        assert!(input_final_answer(&store, &input).is_err());
        assert_eq!(
            input_final_answer_for_people(&store, &input).unwrap(),
            Some("Kept answer.".into())
        );
    }

    #[test]
    fn a_claude_input_resolves_its_structured_answer_without_a_saved_turn() {
        let home = tempfile::tempdir().unwrap();
        let store = crate::store::opening::open_ephemeral(&home.path().join("store.db")).unwrap();
        let input = crate::session_record::new_artifact_key();
        let session = store.test_session("conversation", &input);
        let thread = "0199a213-81c0-7800-8aa1-bbab2a035a53";
        let account = home.path().join("claude-home");
        {
            let conn = store.conn.lock().unwrap();
            conn.execute(
                "UPDATE agent_sessions SET provider='claude',cwd='/work/repo' WHERE id=?1",
                [&session.id],
            )
            .unwrap();
            conn.execute(
                "UPDATE session_events SET provider_thread=?2
                 WHERE kind='captured' AND session_id=?1",
                rusqlite::params![session.id, thread],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO provider_accounts(provider,account_id,home,credential_state,created_at,updated_at)
                 VALUES('claude','fixture',?1,'missing',1,1)",
                [account.to_str().unwrap()],
            )
            .unwrap();
        }
        store.record_account_home_conversation(
            crate::provider_auth::Provider::Claude,
            thread,
            "fixture",
        );
        let captured_at: i64 = store
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT observed_at FROM session_events WHERE kind='captured' AND session_id=?1",
                [&session.id],
                |row| row.get(0),
            )
            .unwrap();
        let project =
            loopflow_harness::transcript::live::claude_project(&account, Path::new("/work/repo"));
        std::fs::create_dir_all(&project).unwrap();
        std::fs::copy(
            testdata("claude_structured_output.jsonl").path(),
            project.join(format!("{thread}.jsonl")),
        )
        .unwrap();
        // History kept no row for the turn: the input's row names it.
        assert_eq!(input_final_answer(&store, &input).unwrap(), None);
        let captured = store
            .session(&session.id)
            .unwrap()
            .unwrap()
            .captured
            .unwrap();
        store
            .record_answered_turn_end(
                captured,
                &thread.into(),
                "u1",
                captured_at + 15,
                &json!({"status":"completed"}),
            )
            .unwrap();
        assert_eq!(
            input_final_answer(&store, &input).unwrap(),
            Some(json!({"summary":"Build passed"}).to_string())
        );
    }
}
