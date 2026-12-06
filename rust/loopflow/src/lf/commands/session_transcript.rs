use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use anyhow::Result;
use loopflow_execution::engine::{Error, ErrorCode};
use loopflow_execution::machine::client::Connection;
use loopflow_execution::observe::Cache;
use loopflow_execution::read_stream::{self, Subscription, Transport, Watch};
use loopflow_execution::store::read_existing_registry;
use loopflow_execution::transcript::{self, session_transcript_chunk, session_transcript_page};
use loopflow_harness::transcript::page::CursorExpired;
use loopflow_model::contract::{
    SessionTranscriptPage, TranscriptItemChunk, TranscriptItemContent, TranscriptRequestSource,
    TranscriptSourceState, TranscriptText, TranscriptTurnState,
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
    let tail = Read::SessionTranscript {
        id: id.into(),
        task: task.map(str::to_owned),
        before: before.map(str::to_owned),
    };
    if follow {
        if task.is_some() {
            return follow_task(tail);
        }
        let observations = Cache::shared();
        let _transcripts = transcript::watch::watch(&observations);
        return subscribe(id.to_owned(), Transport::Stdio).map(drop);
    }

    let read = match more {
        Some(more) => Read::SessionTranscriptChunk {
            id: id.into(),
            task: task.map(str::to_owned),
            more: more.into(),
        },
        None => tail,
    };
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

fn follow_task(read: Read) -> Result<()> {
    // Subscribe here so a change of Task ownership can replace the peer.
    let mut connection = match Connection::open() {
        Ok(connection) => connection,
        Err(error)
            if error.downcast_ref::<io::Error>().is_some_and(|error| {
                matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                )
            }) =>
        {
            loopflow_execution::installation::server::ensure()?;
            Connection::open()?
        }
        Err(error) => return Err(error),
    };
    let id = connection.subscribe(read, read_stream::selected())?;
    // Closing stdin ends the stream, after its first reading.
    let first_or_eof = Arc::new(AtomicBool::new(false));
    let on_eof = first_or_eof.clone();
    std::thread::spawn(move || {
        let _ = io::copy(&mut io::stdin().lock(), &mut io::sink());
        if on_eof.swap(true, Ordering::SeqCst) {
            std::process::exit(0);
        }
    });
    let mut out = io::stdout().lock();
    let mut first = true;
    while let Some(frame) = connection.reading(&id)? {
        serde_json::to_writer(&mut out, &frame)?;
        writeln!(out)?;
        out.flush()?;
        if std::mem::take(&mut first) && first_or_eof.swap(true, Ordering::SeqCst) {
            break;
        }
    }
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
            Error::new(ErrorCode::Invalid, "cursor_expired").into()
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
        Ok(Some(store)) if matches!(store.sqlite.session(&id), Ok(None)) => {
            return Err(missing(&id).into());
        }
        _ => {}
    }
    read_stream::start(
        Watch::History,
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

fn render(out: &mut impl Write, page: &SessionTranscriptPage, task: Option<&str>) -> Result<()> {
    if let (Some(harness), Some(thread)) = (&page.harness, &page.agent_session_id) {
        writeln!(out, "{} · {harness} {thread}", page.session_id)?;
    }
    match &page.source_state {
        TranscriptSourceState::NoConversation {} => writeln!(out, "No provider conversation yet.")?,
        TranscriptSourceState::FactsOnly { reason, facts }
        | TranscriptSourceState::Unreadable { reason, facts } => {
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
        TranscriptSourceState::Read {}
            if page.turns.is_empty() && !page.window.trailing_partial =>
        {
            writeln!(out, "No turns on this page.")?;
        }
        _ => {}
    }
    for turn in &page.turns {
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
                    input,
                    output,
                } => {
                    writeln!(out, "Tool {name} · {}", status.name())?;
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
    }
    if page.window.trailing_partial {
        writeln!(out, "\nThe provider is still writing the last record.")?;
    }
    if let Some(older) = &page.window.older {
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
