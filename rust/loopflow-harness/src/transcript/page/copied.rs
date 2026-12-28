//! Collected turns have no provider offsets. Use the turn and item ordinals
//! within one immutable collection as their record and part.
use super::{
    assemble, chunk, item_text, text_chunk, Cursor, CursorExpired, PageRequest, RawTranscriptPage,
    Seal, SourceStamp, TextLengths,
};
use crate::transcript::{tool_effect, tool_metadata, BuiltTurn, Position, Turn, TurnItem, Turns};
use anyhow::Result;
use loopflow_model::chat::types::ConversationItem;
use loopflow_model::contract::{TranscriptItemChunk, TranscriptWindow};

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
        .map(|token| position(&turns, generation, Cursor::before(token)?))
        .transpose()?;
    let built: Vec<_> = turns
        .into_iter()
        .enumerate()
        .map(|(number, turn)| {
            let mut locator = Turns::default();
            locator.record.number = number as u64;
            let turn = turn.filter_map_items(|item| {
                let mut located = locator.locate(Some(item));
                match &located.item {
                    Some(TurnItem::Request(request)) => located.at = request.at.clone(),
                    Some(TurnItem::Agent(ConversationItem::Tool { name, input, .. })) => {
                        located.output = Some(located.position);
                        located.effect = tool_effect(name);
                        if let Some(input) = input {
                            (located.subject, located.working_directory) =
                                tool_metadata(name, located.effect, input, None);
                        }
                    }
                    _ => {}
                }
                Some(located)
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
    chunk(more, |cursor, field, offset| {
        let at = position(&turns, generation, cursor)?;
        let item = turns[at.record.number as usize]
            .items
            .swap_remove(at.part as usize);
        let text = item_text(field, item)?;
        text_chunk(&text, cursor, field, offset)
    })
}
