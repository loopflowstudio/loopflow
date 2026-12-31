use std::io::{self, Write};

use anyhow::Result;
use loopflow_execution::engine::{Error, ErrorCode};
use loopflow_execution::observe::Cache;
use loopflow_execution::read_stream::{self, Subscription, Transport, Watch};
use loopflow_execution::store::read_existing_registry;
use loopflow_execution::transcript::{self, session_transcript_chunk, session_transcript_page};
use loopflow_harness::transcript::page::CursorExpired;
use loopflow_model::contract::{
    SessionTranscriptPage, TranscriptContent, TranscriptItemChunk, TranscriptItemContent,
    TranscriptRequestSource, TranscriptRetentionPolicy, TranscriptText, TranscriptTurn,
    TranscriptTurnState,
};
use loopflow_storage::sqlite::SqliteStore;

use super::read::Read;

pub(super) fn run(
    id: &str,
    task: Option<&str>,
    before: Option<&str>,
    more: Option<&str>,
    json: bool,
    follow: bool,
) -> Result<()> {
    let work = task.map(super::work_route::addressed_work).transpose()?;
    let read = match more {
        Some(more) => Read::SessionTranscriptChunk {
            session_id: id.into(),
            work_id: work,
            more: more.into(),
            machine: None,
        },
        None => Read::SessionTranscript {
            session_id: id.into(),
            work_id: work,
            before: before.map(str::to_owned),
            machine: None,
        },
    };
    if follow {
        if task.is_some() {
            // The local server follows the Task when its owner changes.
            return super::server::print_subscription(
                super::server::connect_or_start()?,
                read,
                read_stream::selected(),
                |_| {},
            );
        }
        let _transcripts = transcript::watch::watch(&Cache::shared());
        return subscribe(id.to_owned(), Transport::Stdio).map(drop);
    }

    let reading = Cache::shared().read_once(|| read.read())?;
    let mut out = io::stdout().lock();
    if !json {
        if more.is_some() {
            let chunk: TranscriptItemChunk = serde_json::from_value(reading)?;
            return out.write_all(chunk.text.as_bytes()).map_err(Into::into);
        }
        return render(&mut out, &serde_json::from_value(reading)?, task);
    }
    serde_json::to_writer(&mut out, &reading)?;
    writeln!(out)?;
    Ok(())
}

pub(super) fn page(id: &str, before: Option<&str>) -> Result<SessionTranscriptPage> {
    read(id, |store| session_transcript_page(store, id, before))
}

pub(super) fn chunk(id: &str, more: &str) -> Result<TranscriptItemChunk> {
    read(id, |store| session_transcript_chunk(store, id, more))
}

fn read<T>(id: &str, read: impl FnOnce(&SqliteStore) -> Result<T>) -> Result<T> {
    let store = read_existing_registry()?.ok_or_else(|| missing(id))?;
    let _snapshot = store.sqlite.read_snapshot()?;
    read(&store.sqlite).map_err(|error| {
        if error.is::<CursorExpired>() {
            Error::new(
                ErrorCode::Invalid,
                "Transcript cursor expired. Reload the transcript.",
            )
            .with(serde_json::json!({"reason":"cursor_expired"}))
            .into()
        } else {
            error
        }
    })
}

pub(super) fn subscribe(id: String, transport: Transport) -> Result<Option<Subscription>> {
    // Refuse an unknown ID before a stream starts. Store read failures go
    // through the normal unavailable frame so the stream can recover.
    match read_existing_registry() {
        Ok(None) => return Err(missing(&id).into()),
        Ok(Some(store))
            if matches!(store.sqlite.session(&id), Ok(None))
                && matches!(store.sqlite.copied_session_origins(&id), Ok(origins) if origins.is_empty()) =>
        {
            return Err(missing(&id).into());
        }
        _ => {}
    }
    read_stream::start(
        Watch::HistoryAndCommits,
        (),
        move |store, ()| {
            let id = id.clone();
            async move {
                let store =
                    store.ok_or_else(|| anyhow::anyhow!("Loopflow store is unavailable"))?;
                session_transcript_page(&store.sqlite, &id, None)
            }
        },
        transport,
    )
}

fn missing(id: &str) -> Error {
    Error::new(ErrorCode::NotFound, format!("Session {id} was not found"))
        .with(serde_json::json!({ "id": id }))
}

pub(super) fn with_history(store: &SqliteStore, id: &str, history: String) -> Result<String> {
    let _snapshot = store.read_snapshot()?;
    let page = session_transcript_page(store, id, None)?;
    let mut output = history.into_bytes();
    output.push(b'\n');
    render(&mut output, &page, None)?;
    Ok(String::from_utf8(output)?)
}

pub(super) fn render(
    out: &mut impl Write,
    page: &SessionTranscriptPage,
    task: Option<&str>,
) -> Result<()> {
    if !page.session.interactive {
        let session = &page.session;
        if let Some(skill) = session
            .skill
            .as_deref()
            .filter(|skill| *skill != session.title)
        {
            write!(out, "{skill} · ")?;
        }
        let ended = if session.ended_at.is_some() {
            " · Ended"
        } else {
            ""
        };
        writeln!(out, "{} · Headless{ended}", session.title)?;
    }
    let Some(conversation) = &page.conversation else {
        writeln!(out, "No provider conversation yet.")?;
        return Ok(());
    };
    let thread = &conversation.agent_session_id;
    if let Some(harness) = &conversation.harness {
        writeln!(out, "{} · {harness} {thread}", page.session_id)?;
    } else {
        writeln!(out, "{} · {thread}", page.session_id)?;
    }
    let retention = &conversation.retention;
    if let Some(path) = &retention.path {
        writeln!(out, "  {path}")?;
    }
    if let TranscriptRetentionPolicy::ClaudeCleanup { days, settings } = &retention.policy {
        let policy = loopflow_harness::transcript::ExpiryPolicy::ClaudeCleanup {
            days: *days,
            settings: settings.clone(),
        }
        .describe();
        match (retention.expires_after, &conversation.content) {
            (
                Some(after),
                TranscriptContent::Read { .. } | TranscriptContent::Unreadable { .. },
            ) => {
                writeln!(
                    out,
                    "  Kept by {} until after {} · {policy}",
                    conversation.harness.as_deref().unwrap_or("claude"),
                    loopflow_harness::transcript::date(after.0)
                )?;
            }
            _ => writeln!(out, "  Retention: {policy}")?,
        }
    }
    match &conversation.content {
        TranscriptContent::FactsOnly { reason, facts }
        | TranscriptContent::Unreadable { reason, facts } => {
            writeln!(out, "{reason}")?;
            for fact in facts {
                writeln!(
                    out,
                    "  turn {} · {}",
                    fact.turn,
                    fact.status.as_deref().unwrap_or("running")
                )?;
            }
        }
        TranscriptContent::Read { turns } => {
            if turns.is_empty() && !conversation.window.trailing_partial {
                writeln!(out, "No turns on this page.")?;
            }
            for turn in turns {
                render_turn(out, turn)?;
            }
        }
        _ => {}
    }
    if conversation.window.trailing_partial {
        writeln!(out, "\nThe provider is still writing the last record.")?;
    }
    if let Some(older) = &conversation.window.older {
        let work = task
            .and_then(|task| shlex::try_quote(task).ok())
            .map_or_else(String::new, |task| format!(" --work {task}"));
        writeln!(
            out,
            "\nOlder · lf{work} session transcript {} --before {older}",
            page.session_id
        )?;
    }
    Ok(())
}

fn render_turn(out: &mut impl Write, turn: &TranscriptTurn) -> io::Result<()> {
    let state = match turn.state {
        TranscriptTurnState::Running => "running",
        TranscriptTurnState::Ended => "ended",
        TranscriptTurnState::Interrupted => "interrupted",
        _ => "unknown",
    };
    let continued = if turn.key.is_none() {
        " · continued from earlier page"
    } else {
        ""
    };
    writeln!(out, "\nTurn · {state}{continued}")?;
    for item in &turn.items {
        match &item.content {
            TranscriptItemContent::Request { from, body } => {
                let label = match from {
                    TranscriptRequestSource::Person => "Request",
                    TranscriptRequestSource::Injected => "Injected request",
                    _ => "Request",
                };
                render_text(out, label, body)?;
            }
            TranscriptItemContent::Message { body, .. } => render_text(out, "Reply", body)?,
            TranscriptItemContent::Thought { body } => render_text(out, "Thought", body)?,
            TranscriptItemContent::Tool {
                name,
                status,
                subject,
                input,
                output,
                ..
            } => {
                write!(out, "Tool {name}")?;
                if let Some(subject) = subject {
                    write!(out, " {}", subject.text)?;
                }
                writeln!(out, " · {}", status.name())?;
                if let Some(input) = input {
                    render_text(out, "Input", input)?;
                }
                if let Some(output) = output {
                    render_text(out, "Output", output)?;
                }
            }
            TranscriptItemContent::OmittedRecord {
                reason,
                source_bytes,
            } => {
                writeln!(out, "Omitted record ({source_bytes} bytes) · {reason}")?;
            }
            _ => {}
        }
    }
    Ok(())
}

fn render_text(out: &mut impl Write, label: &str, text: &TranscriptText) -> io::Result<()> {
    writeln!(out, "{label}: {}", text.text)?;
    if let Some(more) = &text.more {
        writeln!(
            out,
            "  More text ({} bytes total) · --more {more}",
            text.total_bytes
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gone_claude_conversation_says_how_to_keep_more() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../tests/fixtures/dto/session_transcript.json"
        ))
        .unwrap();
        let mut page: SessionTranscriptPage =
            serde_json::from_value(fixture["pages"][1].clone()).unwrap();
        let mut bytes = Vec::new();
        render(&mut bytes, &page, None).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.contains("/tmp/0199a213.jsonl"));
        assert!(text.contains("Kept by claude until after"));
        page.conversation.as_mut().unwrap().content = TranscriptContent::FactsOnly {
            reason: "gone at claude; removed after 1970-01-01".into(),
            facts: vec![],
        };
        let mut bytes = Vec::new();
        render(&mut bytes, &page, None).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.contains("removed after") && text.contains("cleanupPeriodDays"));
        assert!(!text.contains("Kept by"));
    }

    #[test]
    fn plain_transcript_shows_the_tool_subject_and_unmodified_input() {
        let answer: serde_json::Value = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../loopflow-execution/tests/fixtures/dto/server/session_transcript_answer.json"
        )))
        .unwrap();
        let page: SessionTranscriptPage = serde_json::from_value(answer["result"].clone()).unwrap();
        assert_eq!(serde_json::to_value(&page).unwrap(), answer["result"]);
        let mut bytes = Vec::new();
        render(&mut bytes, &page, None).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        assert!(text
            .contains("Tool shell cargo test · completed\nInput: {\"command\":\"cargo test\"}\n"));
        assert!(text.contains("Tool WebFetch https://example.com/retry · completed\n"));
    }
}
