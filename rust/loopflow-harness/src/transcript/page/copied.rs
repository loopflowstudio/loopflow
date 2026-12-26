//! Collected turns have no provider offsets. Use the turn and item ordinals
//! within one immutable collection as their record and part.
use super::{
    assemble, item_text, text_chunk, Cursor, CursorExpired, CursorKind, PageRequest,
    RawTranscriptPage, Seal, SourceStamp, TextLengths,
};
use crate::transcript::{tool_effect, tool_subject, BuiltTurn, Position, Turn, TurnItem, Turns};
use anyhow::Result;
use loopflow_model::chat::types::ConversationItem;
use loopflow_model::contract::{TranscriptItemChunk, TranscriptText, TranscriptWindow};

fn position(turns: &[Turn], generation: u64, cursor: Cursor) -> Result<Position, CursorExpired> {
    let at = cursor.position;
    if !matches!(cursor.source.seal, Seal::Copied)
        || cursor.source.generation != generation
        || turns
            .get(at.record.number as usize)
            .and_then(|turn| turn.items.get(at.part as usize))
            .is_none()
    {
        return Err(CursorExpired);
    }
    Ok(at)
}

pub fn read_turns(
    turns: Vec<Turn>,
    generation: u64,
    request: &PageRequest<'_>,
) -> Result<RawTranscriptPage> {
    let before = request
        .before
        .map(|token| {
            let cursor = Cursor::parse(token)?;
            if !matches!(cursor.kind, CursorKind::Before) {
                return Err(CursorExpired);
            }
            position(&turns, generation, cursor)
        })
        .transpose()?;
    let built: Vec<_> = turns
        .into_iter()
        .enumerate()
        .map(|(number, turn)| {
            let mut locator = Turns::default();
            locator.record.number = number as u64;
            let turn = turn.map_items(|items| {
                items
                    .into_iter()
                    .map(|item| {
                        let mut located = locator.locate(Some(item));
                        match &located.item {
                            Some(TurnItem::Request(request)) => located.at = request.at.clone(),
                            Some(TurnItem::Agent(ConversationItem::Tool {
                                name, input, ..
                            })) => {
                                located.output = Some(located.position);
                                located.effect = tool_effect(name);
                                located.subject = input
                                    .as_ref()
                                    .and_then(|input| tool_subject(name, located.effect, input));
                            }
                            _ => {}
                        }
                        located
                    })
                    .collect()
            });
            BuiltTurn {
                start: turn.items.first().map(|item| item.position),
                turn,
            }
        })
        .collect();
    assemble(
        SourceStamp {
            generation,
            seal: Seal::Copied,
        },
        TranscriptWindow {
            source_gen: String::new(),
            older: None,
            trailing_partial: false,
            source_bytes: None,
            last_written_at: None,
        },
        &built,
        before,
        None,
        request,
        &TextLengths::new(),
    )
}

pub fn read_turns_chunk(
    mut turns: Vec<Turn>,
    generation: u64,
    more: &str,
) -> Result<TranscriptItemChunk> {
    let cursor = Cursor::parse(more)?;
    let CursorKind::More { field, offset } = cursor.kind else {
        return Err(CursorExpired.into());
    };
    if offset == 0 {
        return Err(CursorExpired.into());
    }
    let at = position(&turns, generation, cursor)?;
    let item = turns[at.record.number as usize]
        .items
        .swap_remove(at.part as usize);
    let text = item_text(field, Some(item))?;
    let TranscriptText {
        text,
        total_bytes,
        more,
    } = text_chunk(&text, cursor, field, offset)?;
    Ok(TranscriptItemChunk {
        offset: offset as u64,
        text,
        total_bytes,
        more,
    })
}
