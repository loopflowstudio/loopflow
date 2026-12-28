use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::LazyLock;

use anyhow::{anyhow, Result};
use loopflow_model::contract::{TranscriptText, TranscriptWindow, UnixSeconds};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

use super::{
    assemble, digest, normalized_chunk, slice, Cursor, CursorExpired, CursorKind, Field,
    PageRequest, RawTranscriptPage, Seal, SourceMissing, SourceStamp, TextLengths, CHUNK_BYTES,
    PREVIEW_BYTES,
};
use crate::transcript::{
    opencode, Calls, Position, Record, Row, Turns, COMMAND_SUBJECT_KEYS, DIRECTORY_BYTES,
    DIRECTORY_KEYS, ENTITY_SUBJECT_KEYS, FILE_SUBJECT_KEYS, QUERY_SUBJECT_KEYS, SUBJECT_BYTES,
    URL_SUBJECT_KEYS,
};
use crate::HarnessKind;

// Zero marks commands. Keep a prefix with room for the shell wrapper and
// cd separator beyond a full directory. Other fields must fit whole.
static SUBJECT_FIELDS_JSON: LazyLock<String> = LazyLock::new(|| {
    let fields = [
        FILE_SUBJECT_KEYS,
        QUERY_SUBJECT_KEYS,
        URL_SUBJECT_KEYS,
        ENTITY_SUBJECT_KEYS,
    ]
    .into_iter()
    .flatten()
    .map(|key| (*key, SUBJECT_BYTES))
    .chain(DIRECTORY_KEYS.iter().map(|key| (*key, DIRECTORY_BYTES)))
    .chain(COMMAND_SUBJECT_KEYS.iter().map(|key| (*key, 0)))
    .collect::<std::collections::BTreeMap<_, _>>();
    serde_json::to_string(&fields).expect("subject fields are strings and limits")
});

const SMALL_ROW: u64 = 512 * 1024;
const ROWS: usize = 256;
const ROW_BYTES: u64 = 8 * 1024 * 1024;
const PARTS: u32 = 128;

// The provider's (session_id, seq) index handles both the range and descending
// order. In particular, a deep historical page does not need SQL OFFSET.
const TAIL: &str = "SELECT seq, id, type, time_updated, length(CAST(data AS BLOB))
    FROM session_message WHERE session_id=?1 AND seq<=?2 ORDER BY seq DESC LIMIT ?3";
const META: &str = "SELECT seq, id, type, time_updated, length(CAST(data AS BLOB))
    FROM session_message WHERE session_id=?1 AND seq=?2";

struct Message {
    seq: i64,
    id: String,
    kind: String,
    updated: i64,
    bytes: u64,
}

impl Message {
    fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        let seq = row.get(0)?;
        if seq < 0 {
            return Err(rusqlite::Error::IntegralValueOutOfRange(0, seq));
        }
        Ok(Self {
            seq,
            id: row.get(1)?,
            kind: row.get(2)?,
            updated: row.get(3)?,
            bytes: row.get::<_, i64>(4)? as u64,
        })
    }

    fn position(&self, part: u32) -> Position {
        Position {
            record: Record {
                number: self.seq as u64,
                bytes: self.bytes,
                digest: digest(&self.id),
                revision: Some(self.updated),
            },
            part,
        }
    }

    fn decode(&self, data: &str) -> Result<Value> {
        opencode::message_with_identity(self.id.clone(), self.kind.clone(), data)
            .ok_or_else(|| anyhow!("invalid OpenCode message at sequence {}", self.seq))
    }
}

struct Store<'a> {
    db: &'a Connection,
    id: &'a str,
    source: SourceStamp,
    updated: Option<i64>,
}

impl<'a> Store<'a> {
    fn read(db: &'a Connection, path: &Path, id: &'a str) -> Result<Self> {
        let file = path.metadata()?;
        let first: Option<(i64, String)> = db
            .query_row(
                "SELECT seq, id FROM session_message WHERE session_id=?1 ORDER BY seq LIMIT 1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if first.is_none()
            && !db.query_row(
                "SELECT EXISTS(SELECT 1 FROM session_v2 WHERE id=?1)",
                [id],
                |row| row.get::<_, bool>(0),
            )?
        {
            return Err(SourceMissing.into());
        }
        let last: Option<(i64, String, i64)> = db
            .query_row(
                "SELECT seq, id, time_updated FROM session_message
                 WHERE session_id=?1 ORDER BY seq DESC LIMIT 1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let tail = last
            .as_ref()
            .map(|(seq, id, _)| u64::try_from(*seq).map(|seq| (seq, digest(id))))
            .transpose()?;
        let source = SourceStamp {
            generation: digest((path, file.dev(), file.ino(), id, first)),
            seal: Seal::OpenCode(tail),
        };
        Ok(Self {
            db,
            id,
            source,
            updated: last.map(|(_, _, updated)| updated),
        })
    }

    fn verify(&self, cursor: Cursor) -> Result<Message> {
        let Seal::OpenCode(Some((tail, identity))) = cursor.source.seal else {
            return Err(CursorExpired.into());
        };
        if cursor.source.generation != self.source.generation
            || cursor.position.record.number > tail
        {
            return Err(CursorExpired.into());
        }
        let tail = i64::try_from(tail).map_err(|_| CursorExpired)?;
        let seq = i64::try_from(cursor.position.record.number).map_err(|_| CursorExpired)?;
        let previous_tail: Option<String> = self
            .db
            .query_row(
                "SELECT id FROM session_message WHERE session_id=?1 AND seq=?2",
                params![self.id, tail],
                |row| row.get(0),
            )
            .optional()?;
        if previous_tail.is_none_or(|id| digest(id) != identity) {
            return Err(CursorExpired.into());
        }
        let message = self
            .db
            .query_row(META, params![self.id, seq], Message::read)
            .optional()?
            .ok_or(CursorExpired)?;
        let actual = message.position(cursor.position.part);
        if actual.record.digest != cursor.position.record.digest
            || (matches!(cursor.kind, CursorKind::More { .. }) && actual != cursor.position)
        {
            return Err(CursorExpired.into());
        }
        Ok(message)
    }

    fn tail(&self, ceiling: i64) -> Result<(Vec<Message>, bool)> {
        let mut statement = self.db.prepare(TAIL)?;
        let mut rows = statement.query(params![self.id, ceiling, ROWS as i64 + 1])?;
        let mut messages = Vec::new();
        let mut bytes: u64 = 0;
        while let Some(row) = rows.next()? {
            let message = Message::read(row)?;
            bytes = bytes.saturating_add(message.bytes);
            if !messages.is_empty() && (bytes > ROW_BYTES || messages.len() == ROWS) {
                return Ok((messages, true));
            }
            messages.push(message);
        }
        Ok((messages, false))
    }

    fn small_rows(&self, newest: i64, oldest: i64) -> Result<Vec<(i64, String)>> {
        let mut statement = self.db.prepare(
            "SELECT seq, data FROM session_message
             WHERE session_id=?1 AND seq BETWEEN ?2 AND ?3
               AND length(CAST(data AS BLOB))<=?4 ORDER BY seq",
        )?;
        let rows = statement
            .query_map(params![self.id, oldest, newest, SMALL_ROW as i64], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

pub(super) fn read_page(
    path: &Path,
    id: &str,
    before: Option<Cursor>,
    request: &PageRequest<'_>,
) -> Result<RawTranscriptPage> {
    let mut connection = opencode::open(path)?;
    let snapshot = connection.savepoint()?;
    let store = Store::read(&snapshot, path, id)?;
    let before = if let Some(cursor) = before {
        let message = store.verify(cursor)?;
        Some(message.position(cursor.position.part))
    } else {
        None
    };
    let ceiling = before.map_or(i64::MAX, |at| {
        at.record.number as i64 - i64::from(at.part == 0)
    });
    let (messages, has_earlier) = store.tail(ceiling)?;
    let window = TranscriptWindow {
        source_gen: String::new(),
        older: None,
        trailing_partial: false,
        source_bytes: None,
        last_written_at: messages
            .iter()
            .map(|message| message.updated)
            .chain(store.updated)
            .max()
            .map(|at| UnixSeconds(at / 1000)),
    };
    let mut earlier = messages
        .last()
        .filter(|_| has_earlier)
        .map(|row| row.position(0));
    let mut lengths = TextLengths::new();
    let mut turns = Turns::default();
    let mut calls = Calls::default();
    if let (Some(newest), Some(oldest)) = (messages.first(), messages.last()) {
        let mut loaded = Vec::new();
        let mut small = store.small_rows(newest.seq, oldest.seq)?.into_iter().rev();
        for message in &messages {
            if message.bytes <= SMALL_ROW {
                let (_, data) = small
                    .next()
                    .filter(|(seq, _)| *seq == message.seq)
                    .ok_or_else(|| anyhow!("OpenCode snapshot changed while reading"))?;
                loaded.push((message, message.decode(&data)?, None));
                continue;
            }
            let limit = before
                .filter(|at| at.record.number == message.seq as u64)
                .map_or(u32::MAX, |at| at.part);
            let (value, projection) = store.project(message, limit, &mut lengths)?;
            let part_start = projection.part_start;
            loaded.push((message, value, Some(projection)));
            if part_start > 0 {
                earlier = Some(message.position(part_start));
                break;
            }
        }
        for (message, value, projection) in loaded.into_iter().rev() {
            opencode::normalize_message(
                &mut turns,
                &mut calls,
                Row {
                    record: message.position(0).record,
                    value: Some(&value),
                },
                projection,
            );
        }
    }
    let source = store.source;
    snapshot.commit()?;
    assemble(
        source,
        window,
        &turns.finish(),
        before,
        earlier,
        request,
        &lengths,
    )
}

pub(super) fn read_chunk(
    path: &Path,
    id: &str,
    cursor: Cursor,
    field: Field,
    offset: usize,
) -> Result<TranscriptText> {
    if offset as u64 >= i64::MAX as u64 - 1 {
        return Err(CursorExpired.into());
    }
    let mut connection = opencode::open(path)?;
    let snapshot = connection.savepoint()?;
    let store = Store::read(&snapshot, path, id)?;
    let message = store.verify(cursor)?;
    let chunk = if message.bytes <= SMALL_ROW {
        let data: String = store.db.query_row(
            "SELECT data FROM session_message WHERE session_id=?1 AND seq=?2",
            params![store.id, message.seq],
            |row| row.get(0),
        )?;
        let value = message.decode(&data)?;
        normalized_chunk(HarnessKind::OpenCode, &value, cursor, field, offset)?
    } else {
        let part = cursor.position.part;
        let mut fields = store.fields(
            &message,
            part..part.saturating_add(1),
            offset,
            CHUNK_BYTES,
            Some(field),
        )?;
        let (text, total) = fields
            .pop()
            .and_then(|part| match field {
                Field::Body => part.body,
                Field::Input => part.input,
                Field::Output => part.output,
            })
            .ok_or(CursorExpired)?;
        if offset as u64 >= total || text.is_empty() {
            return Err(CursorExpired.into());
        }
        slice(&text, offset, CHUNK_BYTES, total, cursor, field)
    };
    snapshot.commit()?;
    Ok(chunk)
}

// For large rows, build the same message shape consumed by the normalizer,
// replacing only the bodies with bounded slices. Do not send arbitrary
// metadata objects (errors, models, receipts) across the SQLite boundary.
const HEADER: &str = "
    SELECT json_object(
        'time', json_object(
            'created', CAST(data->>'$.time.created' AS INTEGER),
            'completed', CAST(data->>'$.time.completed' AS INTEGER)),
        'model', json_object('id', substr(data->>'$.model.id', 1, 512)),
        'finish', substr(data->>'$.finish', 1, 512),
        'outcome', substr(data->>'$.outcome', 1, 512),
        'cost', CAST(data->>'$.cost' AS REAL),
        'error', CASE WHEN json_type(data, '$.error') NOT IN ('null')
                      THEN json_object('type', substr(data->>'$.error.type', 1, 512)) END,
        'tokens', json_object(
            'input', CAST(data->>'$.tokens.input' AS INTEGER),
            'output', CAST(data->>'$.tokens.output' AS INTEGER),
            'reasoning', CAST(data->>'$.tokens.reasoning' AS INTEGER),
            'cache', json_object(
                'read', CAST(data->>'$.tokens.cache.read' AS INTEGER),
                'write', CAST(data->>'$.tokens.cache.write' AS INTEGER)))),
        coalesce(json_array_length(data, '$.content'), 0)
    FROM session_message WHERE session_id=?1 AND seq=?2";

// Use the same expression for a preview and its subsequent chunks. A
// completed OpenCode tool normally stores an array of text blocks, not an
// output string. Join in array order, including newlines between empty blocks.
const FIELDS: &str = "
    WITH whitespace(chars) AS (
        VALUES(char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,
                    8199,8200,8201,8202,8232,8233,8239,8287,12288))
    ), message AS MATERIALIZED (
        SELECT type, jsonb(data) AS data FROM session_message
        WHERE session_id=?1 AND seq=?2
    ), user_text AS (
        SELECT CAST(data->>'$.text' AS BLOB) AS body FROM message
        WHERE type='user' AND typeof(data->>'$.text')='text'
    ), launch_start AS (
        SELECT body, instr(body, CAST('<lf:skill:' AS BLOB)) AS skill,
                     instr(body, CAST('<lf:message>' AS BLOB)) AS msg
        FROM user_text
    ), launch_name AS (
        SELECT body, skill, msg, substr(body, skill+10) AS rest FROM launch_start
    ), launch AS (
        SELECT body,
           (msg>0 AND instr(substr(body, msg+12), CAST('</lf:message>' AS BLOB))>0)
           OR (skill>0 AND instr(rest, CAST('>' AS BLOB))>0
               AND instr(substr(rest, instr(rest, CAST('>' AS BLOB))),
                   CAST('</lf:skill:' || substr(rest, 1, instr(rest, CAST('>' AS BLOB))-1)
                        || '>' AS BLOB))>0) AS injected
        FROM launch_name
    ), part AS (
        SELECT CAST(p.key AS INTEGER) AS ordinal,
               CASE WHEN p.type='object' THEN p.value END AS data
        FROM message, jsonb_each(message.data, '$.content') AS p
        WHERE message.type='assistant' AND p.key>=?3 AND p.key<?4
    ), field AS (
        SELECT ordinal, 0 AS injected, data->>'$.type' AS kind,
               substr(data->>'$.id', 1, 512) AS id,
               substr(data->>'$.name', 1, 512) AS name,
               data->>'$.state.status' AS status,
               CASE WHEN ?7 IN (0,1) AND data->>'$.type' IN ('text','reasoning')
                         AND typeof(data->>'$.text')='text'
                    THEN data->>'$.text' END AS body,
               CASE WHEN ?7 IN (0,2) AND data->>'$.type'='tool' THEN
                    CASE WHEN json_type(data,'$.state.input')='text' THEN data->>'$.state.input'
                         ELSE coalesce(data->'$.state.input', 'null') END END AS input,
               CASE WHEN ?7 IN (0,3) AND data->>'$.type'='tool' THEN
                    CASE data->>'$.state.status'
                    WHEN 'completed' THEN
                         CASE WHEN json_type(data, '$.state.output')='text' THEN data->>'$.state.output'
                         ELSE coalesce((
                             SELECT group_concat(b.value->>'$.text', char(10) ORDER BY b.key)
                             FROM jsonb_each(part.data, '$.state.content') AS b
                             WHERE json_type(part.data, '$.state.content')='array'
                               AND CASE WHEN b.type='object' THEN json_type(b.value, '$.text')='text' END
                         ), '') END
                    WHEN 'error' THEN
                         CASE WHEN json_type(data, '$.state.error')='text' THEN data->>'$.state.error'
                         ELSE coalesce((
                             SELECT group_concat(b.value->>'$.text', char(10) ORDER BY b.key)
                             FROM jsonb_each(part.data, '$.state.error') AS b
                             WHERE json_type(part.data, '$.state.error')='array'
                               AND CASE WHEN b.type='object' THEN json_type(b.value, '$.text')='text' END
                         ), '') END
                    END END AS output,
               json_object(
                   'time', json_object('created', CAST(data->>'$.time.created' AS INTEGER),
                                       'ran', CAST(data->>'$.time.ran' AS INTEGER),
                                       'completed', CAST(data->>'$.time.completed' AS INTEGER)),
                   'state_time', json_object('start', CAST(data->>'$.state.time.start' AS INTEGER),
                                             'end', CAST(data->>'$.state.time.end' AS INTEGER)),
                   'exit', CASE
                       WHEN json_type(data, '$.state.metadata.metadata.exit')='integer'
                           THEN data->>'$.state.metadata.metadata.exit'
                       WHEN json_type(data, '$.state.metadata.exit')='integer'
                           THEN data->>'$.state.metadata.exit'
                   END
               ) AS timing,
               CASE WHEN ?7=0 AND data->>'$.type'='tool'
                              AND json_type(data,'$.state.input')='object' THEN (
                   SELECT json_group_object(key, CASE WHEN byte_limit=0 THEN
                       substr(ltrim(value, (SELECT chars FROM whitespace)), 1, ?9)
                       ELSE value END) FROM (
                       SELECT k.key AS key, k.value AS byte_limit, data->>('$.state.input.' || k.key) AS value
                       FROM json_each(?8) AS k
                       WHERE json_type(data, '$.state.input.' || k.key)='text'
                   ) WHERE CASE WHEN byte_limit=0 THEN instr(value, char(0))=0 ELSE length(CAST(value AS BLOB))<=byte_limit END
               ) END AS subject_input
        FROM part
        UNION ALL
        SELECT 0, injected, 'user', NULL, NULL, NULL,
               CASE WHEN injected OR instr(body, CAST('<lf:' AS BLOB))=0 THEN body
                    ELSE substr(body, 1, instr(body, CAST('<lf:' AS BLOB))-1) END,
               NULL, NULL, NULL, NULL
        FROM launch WHERE ?3=0 AND ?4>0 AND ?7 IN (0,1)
    ), bytes AS (
        SELECT ordinal, injected, substr(kind, 1, 512) AS kind, id, name,
               substr(status, 1, 512) AS status,
               CASE WHEN trim(CAST(body AS TEXT), (SELECT chars FROM whitespace))<>''
                    THEN CAST(body AS BLOB) END AS body,
               CAST(input AS BLOB) AS input, CAST(output AS BLOB) AS output, timing, subject_input
        FROM field
    )
    SELECT injected, kind, id, name, status,
           substr(body, ?5, ?6), length(body),
           substr(input, ?5, ?6), length(input),
           substr(output, ?5, ?6), length(output), timing, subject_input
    FROM bytes ORDER BY ordinal";

struct Part {
    injected: bool,
    kind: Option<String>,
    id: Option<String>,
    name: Option<String>,
    status: Option<String>,
    body: Option<(String, u64)>,
    input: Option<(String, u64)>,
    output: Option<(String, u64)>,
    timing: Option<String>,
    subject_input: Option<String>,
}

impl Store<'_> {
    fn fields(
        &self,
        message: &Message,
        parts: std::ops::Range<u32>,
        offset: usize,
        limit: usize,
        field: Option<Field>,
    ) -> Result<Vec<Part>> {
        let mut query = self.db.prepare(FIELDS)?;
        let selector = match field {
            None => 0,
            Some(Field::Body) => 1,
            Some(Field::Input) => 2,
            Some(Field::Output) => 3,
        };
        let mut rows = query.query(params![
            self.id,
            message.seq,
            parts.start,
            parts.end,
            offset as i64 + 1,
            limit as i64,
            selector,
            SUBJECT_FIELDS_JSON.as_str(),
            (DIRECTORY_BYTES + 64) as i64,
        ])?;
        let mut fields = Vec::new();
        while let Some(row) = rows.next()? {
            let fragment = |column| -> Result<Option<(String, u64)>> {
                let Some(total) = row.get::<_, Option<i64>>(column + 1)? else {
                    return Ok(None);
                };
                let total = total as u64;
                let raw = row.get_ref(column)?.as_blob()?;
                let text = match std::str::from_utf8(raw) {
                    Ok(text) => text,
                    Err(error)
                        if error.error_len().is_none()
                            && offset as u64 + (raw.len() as u64) < total =>
                    {
                        std::str::from_utf8(&raw[..error.valid_up_to()])?
                    }
                    Err(_) if offset > 0 => return Err(CursorExpired.into()),
                    Err(error) => return Err(error.into()),
                };
                Ok(Some((text.to_owned(), total)))
            };
            fields.push(Part {
                injected: row.get(0)?,
                kind: row.get(1)?,
                id: row.get(2)?,
                name: row.get(3)?,
                status: row.get(4)?,
                body: fragment(5)?,
                input: fragment(7)?,
                output: fragment(9)?,
                timing: row.get(11)?,
                subject_input: row.get(12)?,
            });
        }
        Ok(fields)
    }

    fn project(
        &self,
        message: &Message,
        before: u32,
        lengths: &mut TextLengths,
    ) -> Result<(Value, opencode::Projection)> {
        let (data, count): (String, u32) =
            self.db
                .query_row(HEADER, params![self.id, message.seq], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })?;
        let mut value = message.decode(&data)?;
        let end = match message.kind.as_str() {
            "user" => 1,
            "assistant" => count.min(before),
            _ => 0,
        };
        let start = end.saturating_sub(PARTS);
        let mut projection = opencode::Projection {
            part_start: start,
            injected: false,
        };
        if start == end {
            return Ok((value, projection));
        }
        let fields = self.fields(message, start..end, 0, PREVIEW_BYTES, None)?;
        let mut parts = Vec::with_capacity(fields.len());
        for (index, part) in fields.into_iter().enumerate() {
            let position = message.position(start + index as u32);
            let mut preview = |data: Option<(String, u64)>, field| {
                data.map(|(text, total)| {
                    if (text.len() as u64) < total {
                        lengths.insert((position, field), total);
                    }
                    text
                })
            };
            let body = preview(part.body, Field::Body);
            if message.kind == "user" {
                projection.injected = part.injected;
                value["text"] = json!(body);
                break;
            }
            let output = preview(part.output, Field::Output);
            let (error, output) = if part.status.as_deref() == Some("error") {
                (output, None)
            } else {
                (None, output)
            };
            let timing: Value = part
                .timing
                .and_then(|timing| serde_json::from_str(&timing).ok())
                .unwrap_or_default();
            let subject_input = part
                .subject_input
                .as_deref()
                .map(serde_json::from_str::<Value>)
                .transpose()?;
            parts.push(json!({
                "id": part.id, "name": part.name, "type": part.kind, "text": body,
                "time": timing["time"],
                "state": {"status": part.status, "input": preview(part.input, Field::Input),
                          "subject_input": subject_input,
                          "output": output, "error": error, "time": timing["state_time"],
                          "metadata": {"exit": timing["exit"]}}
            }));
        }
        if message.kind == "assistant" {
            value["content"] = Value::Array(parts);
        }
        Ok((value, projection))
    }
}
