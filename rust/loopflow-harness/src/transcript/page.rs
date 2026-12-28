//! One provider conversation, read in bounded pages. Execution owns the
//! Session's thread order and the facts available when its provider is gone.

mod copied;
pub use copied::{read_turns, read_turns_chunk};
mod file;
mod sqlite;

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;

use anyhow::{anyhow, bail, Result};
use base64::prelude::*;
use serde::{Deserialize, Serialize};

use loopflow_model::chat::types::ConversationItem;
use loopflow_model::contract::{
    ProviderTimestamp, TokenUsage, TranscriptItem, TranscriptItemChunk, TranscriptItemContent,
    TranscriptItemKey, TranscriptRequestSource, TranscriptText, TranscriptTurn,
    TranscriptTurnProvenance, TranscriptTurnState, TranscriptWindow,
};

use super::{
    live::TurnState, normalize, BuiltTurn, LocatedItem, Position, RequestSource, Row, Source,
    TurnItem,
};
use crate::HarnessKind;

pub const PAGE_ITEMS: usize = 64;
pub const PAGE_BYTES: usize = 256 * 1024;
const PREVIEW_BYTES: usize = 4 * 1024;
const CHUNK_BYTES: usize = 64 * 1024;
const LABEL_BYTES: usize = 512;

#[derive(Debug, Clone, Copy)]
pub struct PageRequest<'a> {
    pub before: Option<&'a str>,
    pub items: usize,
    pub bytes: usize,
}

impl Default for PageRequest<'_> {
    fn default() -> Self {
        Self {
            before: None,
            items: PAGE_ITEMS,
            bytes: PAGE_BYTES,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RawTranscriptPage {
    pub window: TranscriptWindow,
    pub turns: Vec<TranscriptTurn>,
}

#[derive(Debug, thiserror::Error)]
#[error("cursor_expired")]
pub struct CursorExpired;

#[derive(Debug, thiserror::Error)]
#[error("provider conversation is missing")]
pub struct SourceMissing;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct Cursor {
    source: SourceStamp,
    position: Position,
    kind: CursorKind,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct SourceStamp {
    generation: u64,
    seal: Seal,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
enum Seal {
    /// Complete-record boundary and the bytes ending there.
    File(u64, u64),
    /// Newest sequence at issue time and the identity of that message.
    OpenCode(Option<(u64, u64)>),
    Copied,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
enum CursorKind {
    Before,
    More { field: Field, offset: usize },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
enum Field {
    Body,
    Input,
    Output,
}

type TextLengths = HashMap<(Position, Field), u64>;

impl Cursor {
    fn token(self) -> String {
        let encoded = serde_json::to_vec(&self).expect("a transcript cursor contains only scalars");
        format!("v1:{}", BASE64_URL_SAFE_NO_PAD.encode(encoded))
    }

    fn before(token: &str) -> Result<Self, CursorExpired> {
        let cursor = Self::parse(token)?;
        match cursor.kind {
            CursorKind::Before => Ok(cursor),
            _ => Err(CursorExpired),
        }
    }

    fn parse(token: &str) -> Result<Self, CursorExpired> {
        let token = token
            .strip_prefix("v1:")
            .filter(|token| token.len() <= 512)
            .ok_or(CursorExpired)?;
        let bytes = BASE64_URL_SAFE_NO_PAD
            .decode(token)
            .map_err(|_| CursorExpired)?;
        serde_json::from_slice(&bytes).map_err(|_| CursorExpired)
    }
}

pub fn read_page(
    harness: HarnessKind,
    source: &Source,
    request: &PageRequest<'_>,
) -> Result<RawTranscriptPage> {
    let before = request.before.map(Cursor::before).transpose()?;
    match source {
        Source::File(path) => file::read_page(harness, path, before, request),
        Source::OpenCode { store, id } => sqlite::read_page(store, id, before, request),
    }
}

pub fn read_chunk(
    harness: HarnessKind,
    source: &Source,
    more: &str,
) -> Result<TranscriptItemChunk> {
    chunk(more, |cursor, field, offset| match source {
        Source::File(path) => file::read_chunk(harness, path, cursor, field, offset),
        Source::OpenCode { store, id } => sqlite::read_chunk(store, id, cursor, field, offset),
    })
}

fn chunk(
    more: &str,
    read: impl FnOnce(Cursor, Field, usize) -> Result<TranscriptText>,
) -> Result<TranscriptItemChunk> {
    let cursor = Cursor::parse(more)?;
    let CursorKind::More { field, offset } = cursor.kind else {
        return Err(CursorExpired.into());
    };
    if offset == 0 {
        return Err(CursorExpired.into());
    }
    let TranscriptText {
        text,
        total_bytes,
        more,
    } = read(cursor, field, offset)?;
    Ok(TranscriptItemChunk {
        offset: offset as u64,
        text,
        total_bytes,
        more,
    })
}

fn slice(
    text: &str,
    offset: usize,
    limit: usize,
    total_bytes: u64,
    cursor: Cursor,
    field: Field,
) -> TranscriptText {
    let end = text.floor_char_boundary(limit.min(text.len()));
    let more = (((offset + end) as u64) < total_bytes).then(|| {
        Cursor {
            kind: CursorKind::More {
                field,
                offset: offset + end,
            },
            ..cursor
        }
        .token()
    });
    TranscriptText {
        text: text[..end].to_owned(),
        total_bytes,
        more,
    }
}

fn digest(data: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    data.hash(&mut hasher);
    hasher.finish()
}

fn key(source: SourceStamp, position: Position) -> TranscriptItemKey {
    let record = position.record;
    TranscriptItemKey {
        source_gen: format!("gen_{:016x}", source.generation),
        record_locator: match source.seal {
            Seal::File(..) => format!("{}:{}", record.number, record.bytes),
            Seal::Copied | Seal::OpenCode(_) => record.number.to_string(),
        },
        part_ordinal: position.part,
    }
}

fn label(value: &str) -> String {
    value[..value.floor_char_boundary(LABEL_BYTES.min(value.len()))].to_owned()
}

fn as_text(input: &serde_json::Value) -> String {
    match input {
        serde_json::Value::String(text) => text.clone(),
        _ => input.to_string(),
    }
}

fn normalized_chunk(
    harness: HarnessKind,
    value: &serde_json::Value,
    cursor: Cursor,
    field: Field,
    offset: usize,
) -> Result<TranscriptText> {
    let position = cursor.position;
    let row = Row {
        record: position.record,
        value: Some(value),
    };
    let output = (field == Field::Output).then_some(position);
    let turns = normalize(harness, std::iter::once(row), output);
    let text = if field == Field::Output {
        turns.selected_output.ok_or(CursorExpired)?
    } else {
        let item = turns
            .finish()
            .into_iter()
            .flat_map(|turn| turn.turn.items)
            .find(|item| item.position == position)
            .and_then(|item| item.item)
            .ok_or(CursorExpired)?;
        item_text(field, item)?
    };
    text_chunk(&text, cursor, field, offset)
}

fn item_text(field: Field, item: TurnItem) -> Result<String> {
    Ok(match (field, item) {
        (Field::Body, TurnItem::Request(request)) => request.text,
        (
            Field::Body,
            TurnItem::Agent(
                ConversationItem::Message { text, .. } | ConversationItem::Thought { text, .. },
            ),
        ) => text,
        (
            Field::Input,
            TurnItem::Agent(ConversationItem::Tool {
                input: Some(input), ..
            }),
        ) => as_text(&input),
        (
            Field::Output,
            TurnItem::Agent(ConversationItem::Tool {
                output: Some(output),
                ..
            }),
        ) => output,
        _ => return Err(CursorExpired.into()),
    })
}

fn text_chunk(text: &str, cursor: Cursor, field: Field, offset: usize) -> Result<TranscriptText> {
    let fragment = text
        .get(offset..)
        .filter(|s| !s.is_empty())
        .ok_or(CursorExpired)?;
    Ok(slice(
        fragment,
        offset,
        CHUNK_BYTES,
        text.len() as u64,
        cursor,
        field,
    ))
}

fn render_item(
    source: SourceStamp,
    item: &LocatedItem,
    preview: usize,
    lengths: &TextLengths,
) -> Result<TranscriptItem> {
    let text = |body: &str, position, field| {
        let cursor = Cursor {
            source,
            position,
            kind: CursorKind::Before,
        };
        let total = lengths
            .get(&(position, field))
            .copied()
            .unwrap_or(body.len() as u64);
        slice(body, 0, preview, total, cursor, field)
    };
    let body = |value| text(value, item.position, Field::Body);
    let (id, content) = match &item.item {
        Some(TurnItem::Request(request)) => (
            item.request_id.as_deref(),
            TranscriptItemContent::Request {
                from: match request.from {
                    RequestSource::Person => TranscriptRequestSource::Person,
                    RequestSource::Injected => TranscriptRequestSource::Injected,
                },
                body: body(&request.text),
            },
        ),
        Some(TurnItem::Agent(ConversationItem::Message {
            id, phase, text, ..
        })) => (
            Some(id.as_str()),
            TranscriptItemContent::Message {
                phase: phase.as_deref().map(label),
                body: body(text),
            },
        ),
        Some(TurnItem::Agent(ConversationItem::Thought { id, text })) => (
            Some(id.as_str()),
            TranscriptItemContent::Thought { body: body(text) },
        ),
        Some(TurnItem::Agent(ConversationItem::Tool {
            id,
            name,
            status,
            input,
            output,
        })) => (
            Some(id.as_str()),
            TranscriptItemContent::Tool {
                name: label(name),
                status: *status,
                subject: item.subject.clone(),
                working_directory: item.working_directory.clone(),
                input: input
                    .as_ref()
                    .map(|value| text(&as_text(value), item.position, Field::Input)),
                output: output
                    .as_ref()
                    .zip(item.output)
                    .map(|(value, at)| text(value, at, Field::Output)),
                effect: item.effect,
                duration_ms: item.duration_ms,
                exit_code: item.exit_code,
            },
        ),
        None => (
            None,
            TranscriptItemContent::OmittedRecord {
                reason: "record exceeds the transcript parse limit".into(),
                source_bytes: item.position.record.bytes,
            },
        ),
        Some(TurnItem::Agent(_)) => return Err(anyhow!("unsupported transcript item")),
    };
    Ok(TranscriptItem {
        key: key(source, item.position),
        native_id: id.filter(|id| !id.is_empty()).map(label),
        at: item.at.as_deref().map(|at| ProviderTimestamp(label(at))),
        content,
    })
}

fn render_turn<'a>(
    source: SourceStamp,
    built: &BuiltTurn,
    items: impl Iterator<Item = &'a LocatedItem>,
    includes_start: bool,
    preview: usize,
    lengths: &TextLengths,
) -> Result<TranscriptTurn> {
    let key = built
        .start
        .filter(|_| includes_start)
        .map(|at| key(source, at));
    let turn = &built.turn;
    Ok(TranscriptTurn {
        state: match turn.state {
            TurnState::Running => TranscriptTurnState::Running,
            TurnState::Ended => TranscriptTurnState::Ended,
            TurnState::Interrupted => TranscriptTurnState::Interrupted,
        },
        started_at: key
            .as_ref()
            .and(turn.started_at.as_deref())
            .map(|at| ProviderTimestamp(label(at))),
        ended_at: turn
            .ended_at
            .as_deref()
            .map(|at| ProviderTimestamp(label(at))),
        model: turn.model.as_deref().map(label),
        usage: key.as_ref().and(turn.usage).map(|usage| TokenUsage {
            input_tokens: Some(usage.input_tokens),
            cached_input_tokens: Some(usage.cached_input_tokens),
            output_tokens: Some(usage.output_tokens),
            cost_usd: None,
        }),
        key,
        id: turn.id.as_deref().map(label),
        provenance: (includes_start && turn.continuation)
            .then_some(TranscriptTurnProvenance::Continued {}),
        items: items
            .map(|item| render_item(source, item, preview, lengths))
            .collect::<Result<_>>()?,
    })
}

fn assemble(
    source: SourceStamp,
    mut window: TranscriptWindow,
    turns: &[BuiltTurn],
    before: Option<Position>,
    earlier: Option<Position>,
    request: &PageRequest<'_>,
    lengths: &TextLengths,
) -> Result<RawTranscriptPage> {
    // Some harnesses attach a request that woke the agent to a later
    // turn. Select on source position before grouping for display so turning
    // that page cannot duplicate or skip records.
    let mut positions = Vec::new();
    for (turn_index, built) in turns.iter().enumerate() {
        positions.extend(
            built
                .turn
                .items
                .iter()
                .enumerate()
                .filter(|(_, item)| before.is_none_or(|at| item.position < at))
                .map(|(item_index, item)| (item.position, turn_index, item_index)),
        );
    }
    positions.sort_unstable();
    let count = positions.len();
    let mut keep = count.min(request.items);
    let mut preview = PREVIEW_BYTES;
    window.source_gen = format!("gen_{:016x}", source.generation);
    loop {
        let mut selected = positions[count - keep..].to_vec();
        let oldest = selected.first().map(|(position, _, _)| *position);
        selected.sort_unstable_by_key(|(position, turn, _)| (*turn, *position));
        let mut rendered = Vec::new();
        for group in selected.chunk_by(|a, b| a.1 == b.1) {
            let built = &turns[group[0].1];
            let includes_start = group.iter().any(|&(_, _, index)| index == 0);
            rendered.push(render_turn(
                source,
                built,
                group.iter().map(|&(_, _, index)| &built.turn.items[index]),
                includes_start,
                preview,
                lengths,
            )?);
        }
        let older = if keep < count || earlier.is_some() {
            oldest.or(earlier)
        } else {
            None
        };
        window.older = older.map(|mut position| {
            if matches!(source.seal, Seal::OpenCode(_)) {
                // Previous-page boundaries name the row, not its mutable contents.
                position.record.bytes = 0;
                position.record.revision = None;
            }
            Cursor {
                source,
                position,
                kind: CursorKind::Before,
            }
            .token()
        });
        let page = RawTranscriptPage {
            window,
            turns: rendered,
        };
        let mut budget = Budget {
            remaining: request.bytes,
        };
        match serde_json::to_writer(&mut budget, &page) {
            Ok(()) => return Ok(page),
            Err(error) if !error.is_io() => return Err(error.into()),
            Err(_) => {}
        }
        window = page.window;
        if keep > 1 {
            keep -= 1;
        } else if keep == 1 && preview > 4 {
            preview /= 2;
        } else {
            bail!("transcript page cannot fit the byte budget");
        }
    }
}

/// Count encoded bytes without allocating a second copy of the page.
struct Budget {
    remaining: usize,
}

impl io::Write for Budget {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.remaining = self
            .remaining
            .checked_sub(bytes.len())
            .ok_or_else(|| io::Error::other("transcript byte budget"))?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests;
