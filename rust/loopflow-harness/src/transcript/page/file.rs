use std::fs::{File, Metadata};
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::os::unix::fs::{FileExt, MetadataExt};
use std::path::Path;

use anyhow::{anyhow, Context, Result};
use serde::Deserialize;
use serde_json::Value;

use super::{
    assemble, digest, Cursor, CursorExpired, Field, PageRequest, RawTranscriptPage, SourceStamp,
};
use crate::transcript::{normalize, pi, Position, Record, Row, TurnItem};
use crate::HarnessKind;
use loopflow_model::chat::types::ConversationItem;
use loopflow_model::contract::TranscriptWindow;

const BLOCK: u64 = 128 * 1024;
const MAX_WINDOW: u64 = 8 * 1024 * 1024;
const MAX_LINE: u64 = 16 * 1024 * 1024;
const FINGERPRINT_BYTES: u64 = 1024;

struct Lines {
    file: File,
    metadata: Metadata,
    block_start: u64,
    block: Vec<u8>,
    end: u64,
    partial: bool,
}

impl Lines {
    fn open(path: &Path) -> Result<Self> {
        let file =
            File::open(path).with_context(|| format!("open transcript {}", path.display()))?;
        let metadata = file.metadata()?;
        let mut lines = Self {
            file,
            metadata,
            block_start: u64::MAX,
            block: Vec::new(),
            end: 0,
            partial: false,
        };
        let size = lines.metadata.len();
        if size > 0 {
            lines.end = lines.newline_before(size)?.map_or(0, |newline| newline + 1);
            let trailing = size - lines.end;
            lines.partial = trailing > 0;
            // An unterminated but syntactically possible first row may still
            // be in flight. A non-JSON file is unreadable, not an empty chat.
            if lines.end == 0 && trailing <= MAX_LINE {
                let bytes = lines.bytes(0, trailing)?;
                if let Err(error) = serde_json::from_slice::<Value>(&bytes) {
                    if !error.is_eof() {
                        return Err(error).context("parse initial transcript record");
                    }
                }
            }
        }
        Ok(lines)
    }

    fn bytes(&self, offset: u64, len: u64) -> Result<Vec<u8>> {
        let mut bytes = vec![0; usize::try_from(len)?];
        self.file.read_exact_at(&mut bytes, offset)?;
        Ok(bytes)
    }

    fn block_at(&mut self, offset: u64) -> Result<()> {
        let start = offset / BLOCK * BLOCK;
        if start != self.block_start {
            let len = (self.metadata.len() - start).min(BLOCK) as usize;
            self.block.resize(len, 0);
            self.file.read_exact_at(&mut self.block, start)?;
            self.block_start = start;
        }
        Ok(())
    }

    fn newline_before(&mut self, mut end: u64) -> Result<Option<u64>> {
        while end > 0 {
            self.block_at(end - 1)?;
            if let Some(index) = self.block[..(end - self.block_start) as usize]
                .iter()
                .rposition(|byte| *byte == b'\n')
            {
                return Ok(Some(self.block_start + index as u64));
            }
            end = self.block_start;
        }
        Ok(None)
    }

    fn newline_after(&mut self, mut start: u64) -> Result<Option<u64>> {
        while start < self.end {
            self.block_at(start)?;
            if let Some(index) = self.block[(start - self.block_start) as usize..]
                .iter()
                .position(|byte| *byte == b'\n')
            {
                return Ok(Some(start + index as u64));
            }
            start = self.block_start + self.block.len() as u64;
        }
        Ok(None)
    }

    fn previous(&mut self, end: u64) -> Result<Record> {
        let number = self
            .newline_before(end - 1)?
            .map_or(0, |newline| newline + 1);
        Ok(Record {
            number,
            bytes: end - number - 1,
            digest: 0,
        })
    }

    fn parse(&self, mut record: Record) -> Result<(Record, Option<Value>)> {
        let oversized = record.bytes > MAX_LINE;
        let length = if oversized {
            FINGERPRINT_BYTES
        } else {
            record.bytes
        };
        let bytes = self.bytes(record.number, length)?;
        record.digest = digest(&bytes);
        if oversized {
            return Ok((record, None));
        }
        let value = serde_json::from_slice::<Value>(&bytes)
            .ok()
            .filter(Value::is_object);
        Ok((record, value))
    }

    fn verified(&self, record: Record) -> Result<Option<Value>> {
        let end = record
            .number
            .checked_add(record.bytes)
            .filter(|end| *end < self.end)
            .ok_or(CursorExpired)?;
        if (record.number > 0 && self.bytes(record.number - 1, 1)? != b"\n")
            || self.bytes(end, 1)? != b"\n"
        {
            return Err(CursorExpired.into());
        }
        let (actual, value) = self.parse(record)?;
        if actual != record || (record.bytes <= MAX_LINE && value.is_none()) {
            return Err(CursorExpired.into());
        }
        Ok(value)
    }

    fn generation(&self, path: &Path, harness: HarnessKind, fork: Option<Record>) -> Result<u64> {
        let prefix = self.bytes(0, self.end.min(FINGERPRINT_BYTES))?;
        let first_line = prefix
            .split(|byte| *byte == b'\n')
            .next()
            .unwrap_or_default();
        Ok(digest((
            path,
            harness,
            self.metadata.dev(),
            self.metadata.ino(),
            first_line,
            fork,
        )))
    }

    fn seal(&self, end: u64) -> Result<u64> {
        let len = end.min(FINGERPRINT_BYTES);
        Ok(digest(self.bytes(end - len, len)?))
    }

    fn window(&self) -> TranscriptWindow {
        TranscriptWindow {
            trailing_partial: self.partial,
            source_bytes: Some(self.metadata.len()),
            last_written_at: Some(self.metadata.mtime()),
            source_gen: String::new(),
            older: None,
        }
    }

    fn pi_branch(&mut self) -> Result<(Vec<Record>, Option<Record>)> {
        #[derive(Deserialize)]
        struct Entry {
            #[serde(rename = "type")]
            kind: Option<String>,
            id: Option<String>,
            #[serde(rename = "parentId")]
            parent: Option<String>,
        }

        let mut branch = pi::Branch::default();
        let mut start = 0;
        while let Some(newline) = self.newline_after(start)? {
            let bytes = newline - start;
            let record = Record {
                number: start,
                bytes,
                digest: 0,
            };
            // Ignore body fields even on oversized lines so the next Pi entry
            // can still reach its ancestors through an omitted item.
            let mut reader = &self.file;
            reader.seek(SeekFrom::Start(start))?;
            let entry = serde_json::from_reader::<_, Entry>(BufReader::new(reader.take(bytes)));
            if let Ok(entry) = entry {
                branch.add(
                    entry.kind.as_deref(),
                    entry.id.as_deref(),
                    entry.parent.as_deref(),
                    record,
                );
            }
            start = newline + 1;
        }
        if start > 0 && branch.is_empty() {
            // A real header without entries is an empty conversation.
            let header_end = self.newline_after(0)?.map_or(1, |newline| newline + 1);
            let header = self.previous(header_end)?;
            if self
                .parse(header)?
                .1
                .is_none_or(|row| row["type"] != "session")
            {
                return Err(anyhow!("no readable Pi transcript records"));
            }
        }
        branch
            .active()
            .ok_or_else(|| anyhow!("invalid Pi transcript ancestor chain"))
    }
}

pub(super) fn read_page(
    harness: HarnessKind,
    path: &Path,
    before: Option<Cursor>,
    request: &PageRequest<'_>,
) -> Result<RawTranscriptPage> {
    let mut lines = Lines::open(path)?;
    let (chain, fork) = if harness == HarnessKind::Pi {
        let (chain, fork) = lines.pi_branch()?;
        (Some(chain), fork)
    } else {
        (None, None)
    };
    let generation = lines.generation(path, harness, fork)?;
    if let Some(cursor) = before {
        check_cursor(&lines, generation, chain.as_deref(), cursor)?;
    }
    let before = before.map(|cursor| cursor.position);
    // Normalize a small look-ahead on historical pages so nearby tool results
    // and turn ends still settle calls that the page contains.
    let cutoff = before.map_or(lines.end, |at| at.record.number + at.record.bytes + 1);
    let older_end = before.map_or(lines.end, |at| at.record.number);
    let scan_end = if before.is_some() {
        lines
            .newline_before(lines.end.min(cutoff + BLOCK))?
            .map_or(cutoff, |newline| newline + 1)
    } else {
        cutoff
    };
    let source = SourceStamp {
        generation,
        seal: Some((lines.end, lines.seal(lines.end)?)),
    };
    let window = lines.window();
    let mut span = BLOCK;
    loop {
        let (records, has_earlier) =
            records(&mut lines, chain.as_deref(), scan_end, older_end, span)?;
        let mut rows = Vec::new();
        for record in records.into_iter().rev() {
            let (record, value) = lines.parse(record)?;
            if value.is_some() || record.bytes > MAX_LINE {
                rows.push((record, value));
            }
        }
        let turns = normalize(
            harness,
            rows.iter().map(|(record, value)| Row {
                record: *record,
                value: value.as_ref(),
            }),
            None,
        )
        .finish();
        let in_page = |position| before.is_none_or(|at| position < at);
        let enough = turns
            .iter()
            .flat_map(|built| &built.turn.items)
            .filter(|item| in_page(item.position))
            .take(request.items)
            .count()
            == request.items;
        let complete_turn = turns
            .iter()
            .find(|built| {
                built
                    .turn
                    .items
                    .first()
                    .is_some_and(|item| in_page(item.position))
            })
            .is_some_and(|built| built.start.is_some());
        if !has_earlier || span == MAX_WINDOW || (enough && complete_turn) {
            if lines.end > 0 && rows.is_empty() && chain.is_none() {
                return Err(anyhow!(
                    "no readable transcript records in the source window"
                ));
            }
            let earliest = has_earlier
                .then(|| {
                    rows.first().map(|(record, _)| Position {
                        record: *record,
                        part: 0,
                    })
                })
                .flatten();
            return assemble(source, window, &turns, before, earliest, request);
        }
        span = (span * 4).min(MAX_WINDOW);
    }
}

fn records(
    lines: &mut Lines,
    chain: Option<&[Record]>,
    scan_end: u64,
    older_end: u64,
    span: u64,
) -> Result<(Vec<Record>, bool)> {
    let lower = older_end.saturating_sub(span);
    if let Some(chain) = chain {
        let end = chain.partition_point(|record| record.number < scan_end);
        let start = chain[..end].partition_point(|record| record.number + record.bytes < lower);
        return Ok((chain[start..end].iter().rev().copied().collect(), start > 0));
    }
    let mut end = scan_end;
    let mut records = Vec::new();
    while end > lower {
        let record = lines.previous(end)?;
        end = record.number;
        records.push(record);
    }
    Ok((records, end > 0))
}

fn check_cursor(
    lines: &Lines,
    generation: u64,
    chain: Option<&[Record]>,
    cursor: Cursor,
) -> Result<Option<Value>> {
    let record = cursor.position.record;
    let (end, seal) = cursor.source.seal.ok_or(CursorExpired)?;
    if cursor.source.generation != generation
        || end > lines.end
        || lines.seal(end)? != seal
        || chain.is_some_and(|chain| {
            chain
                .binary_search_by_key(&record.number, |item| item.number)
                .is_err()
        })
    {
        return Err(CursorExpired.into());
    }
    lines.verified(record)
}

pub(super) fn read_text(
    harness: HarnessKind,
    path: &Path,
    cursor: Cursor,
    field: Field,
) -> Result<String> {
    let mut lines = Lines::open(path)?;
    let (chain, fork) = if harness == HarnessKind::Pi {
        let (chain, fork) = lines.pi_branch()?;
        (Some(chain), fork)
    } else {
        (None, None)
    };
    let generation = lines.generation(path, harness, fork)?;
    let value = check_cursor(&lines, generation, chain.as_deref(), cursor)?.ok_or(CursorExpired)?;
    let position = cursor.position;
    let row = Row {
        record: position.record,
        value: Some(&value),
    };
    let selected = matches!(field, Field::Output).then_some(position);
    let turns = normalize(harness, std::iter::once(row), selected);
    if selected.is_some() {
        return turns.selected_output.ok_or_else(|| CursorExpired.into());
    }
    let item = turns
        .finish()
        .into_iter()
        .flat_map(|turn| turn.turn.items)
        .find(|item| item.position == position)
        .and_then(|item| item.item);
    let text = match (field, item) {
        (Field::Body, Some(TurnItem::Request(request))) => request.text,
        (
            Field::Body,
            Some(TurnItem::Agent(
                ConversationItem::Message { text, .. } | ConversationItem::Thought { text, .. },
            )),
        ) => text,
        (
            Field::Input,
            Some(TurnItem::Agent(ConversationItem::Tool {
                input: Some(input), ..
            })),
        ) => super::as_text(&input),
        _ => return Err(CursorExpired.into()),
    };
    Ok(text)
}
