use std::collections::{BTreeMap, HashMap};

use super::{canonicalize_turn, digest, label, missing, page_facts, wrap, Cursor};
use crate::machine_records::{CopiedHistory, RecordKind, TranscriptTurn as CollectedTurn};
use crate::observe;
use crate::transcript::TurnFacts;
use anyhow::Result;
use loopflow_harness::transcript::{
    page::{read_turns, read_turns_chunk, CursorExpired, RawTranscriptPage},
    Turn,
};
use loopflow_model::contract::{
    SessionTranscriptPage, TranscriptContent, TranscriptConversation, TranscriptItemChunk,
    TranscriptRetention, TranscriptRetentionPolicy, TranscriptSession, TranscriptWindow,
    UnixSeconds,
};
use loopflow_model::id::AgentSessionId;
use loopflow_storage::sqlite::SqliteStore;

#[derive(serde::Deserialize)]
struct Metadata {
    interactive: i64,
    skill: Option<String>,
    provider: Option<String>,
    model: Option<String>,
}

struct Thread {
    key: u64,
    thread: AgentSessionId,
    harness: Option<String>,
    content: Content,
}

enum Content {
    Text(Vec<Turn>),
    Facts(Vec<TurnFacts>),
}

fn threads(store: &SqliteStore, history: &CopiedHistory) -> Result<Vec<Thread>> {
    let session = &history.session;
    let rows: Vec<CollectedTurn> =
        store.copied_session_rows(&session.origin, RecordKind::Transcript, &session.id)?;
    // Scope even the link to a previous thread to this collection.
    let generation = digest((
        &session.id,
        &session.origin,
        history.copied_at,
        rows.len(),
        history.turns.len(),
    ));
    if !rows.is_empty() {
        let mut groups = BTreeMap::new();
        for row in rows {
            groups
                .entry((row.thread_position, row.thread, row.harness))
                .or_insert_with(Vec::new)
                .push((row.position, row.turn));
        }
        return Ok(groups
            .into_iter()
            .map(|((position, thread, harness), mut turns)| {
                turns.sort_by_key(|(position, _)| *position);
                Thread {
                    key: digest((generation, position, &thread, &harness)),
                    thread: thread.into(),
                    harness: Some(harness),
                    content: Content::Text(turns.into_iter().map(|(_, turn)| turn).collect()),
                }
            })
            .collect());
    }
    // History is ordered by turn id. Order threads by first use, just
    // like session_turn_facts, even when the first receipt lacks a provider.
    let mut groups = HashMap::new();
    for turn in &history.turns {
        groups
            .entry(&turn.thread)
            .or_insert_with(Vec::new)
            .push(turn);
    }
    let mut groups: Vec<_> = groups.into_iter().collect();
    groups.sort_by_key(|(_, turns)| turns[0].id);
    Ok(groups
        .into_iter()
        .map(|(thread, turns)| Thread {
            key: digest((generation, thread)),
            thread: thread.clone(),
            harness: turns.iter().find_map(|turn| turn.provider.clone()),
            content: Content::Facts(
                turns
                    .into_iter()
                    .map(|turn| TurnFacts {
                        turn: turn.turn.clone(),
                        started_at: turn.started_at,
                        settled_at: turn.ended_at,
                        status: turn.status.clone(),
                    })
                    .collect(),
            ),
        })
        .collect())
}

pub(super) fn page(
    store: &SqliteStore,
    id: &str,
    before: Option<&str>,
) -> Result<SessionTranscriptPage> {
    let history = crate::store::machines::copied_history(store, id)?.ok_or_else(|| missing(id))?;
    let session = &history.session;
    let meta = store
        .copied_session_rows::<Metadata>(&session.origin, RecordKind::Session, id)?
        .pop()
        .ok_or_else(|| missing(id))?;
    let mut page = SessionTranscriptPage {
        session_id: id.into(),
        session: TranscriptSession {
            title: label(&session.title),
            interactive: meta.interactive != 0,
            ended_at: session.completed_at.map(UnixSeconds),
            skill: meta.skill.as_deref().map(label),
            harness: meta.provider.as_deref().map(label),
            model: meta.model.as_deref().map(label),
            model_switch: None,
        },
        conversation: None,
    };
    let mut threads = threads(store, &history)?;
    let cursor = if let Some(token) = before {
        let (key, cursor) = Cursor::parse(token)?;
        let index = threads
            .iter()
            .position(|t| t.key == key)
            .ok_or(CursorExpired)?;
        threads.truncate(index + 1);
        cursor
    } else {
        Cursor::Tail
    };
    let Some(Thread {
        key,
        thread,
        harness,
        content,
    }) = threads.pop()
    else {
        return Ok(page);
    };
    let previous = threads.last().map(|t| Cursor::Tail.token(t.key));
    let conversation = |window, content| TranscriptConversation {
        harness,
        agent_session_id: thread,
        window,
        content,
        retention: TranscriptRetention {
            path: None,
            policy: TranscriptRetentionPolicy::Kept {},
            expires_after: None,
        },
    };
    let written = Some(UnixSeconds(history.copied_at));
    match content {
        Content::Text(turns) => {
            let before = match cursor {
                Cursor::Tail => None,
                Cursor::Provider { epoch: 0, token } => Some(token),
                _ => return Err(CursorExpired.into()),
            };
            let RawTranscriptPage {
                mut window,
                mut turns,
            } = read_turns(turns, key, &observe::transcript_request(before))?;
            window.last_written_at = written;
            wrap(key, &mut window.older, 0);
            window.older = window.older.or(previous);
            for turn in &mut turns {
                canonicalize_turn(key, turn, &window.source_gen, 0);
            }
            page.conversation = Some(conversation(window, TranscriptContent::Read { turns }));
        }
        Content::Facts(turns) => {
            let before = match cursor {
                Cursor::Tail => None,
                Cursor::Facts { index, stamp } => Some((index, stamp)),
                _ => return Err(CursorExpired.into()),
            };
            page.conversation = Some(conversation(
                TranscriptWindow {
                    source_gen: format!("facts_{key:016x}"),
                    older: previous,
                    trailing_partial: false,
                    source_bytes: None,
                    last_written_at: written,
                },
                TranscriptContent::FactsOnly {
                    reason: format!(
                        "No transcript text was collected from {}",
                        label(session.origin_name())
                    ),
                    facts: Vec::new(),
                },
            ));
            page_facts(key, &mut page, &turns, before)?;
        }
    }
    Ok(page)
}

pub(super) fn chunk(
    store: &SqliteStore,
    id: &str,
    key: u64,
    epoch: u64,
    token: &str,
) -> Result<TranscriptItemChunk> {
    let history = store.saved_copied_history(id)?.ok_or_else(|| missing(id))?;
    let thread = threads(store, &history)?
        .into_iter()
        .find(|t| t.key == key)
        .ok_or(CursorExpired)?;
    let (Content::Text(turns), 0) = (thread.content, epoch) else {
        return Err(CursorExpired.into());
    };
    let mut chunk = read_turns_chunk(turns, key, token)?;
    wrap(key, &mut chunk.more, epoch);
    Ok(chunk)
}
