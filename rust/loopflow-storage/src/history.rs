//! What happened in a Session lives in `history.db` beside `loopflow.db`:
//! observations a person reads later (`session_history`, 90 days by default) and one
//! row per provider turn (`turns`, kept). It has its own write lock, WAL and
//! revision row. A write never takes the store's write lock, and one that
//! fails is a [`RecordingGap`] in `logs/lf.log`, never a failed turn. Nothing
//! the product acts on lives here. Deleting the file loses raw history and
//! starts a new generation. Previously saved usage buckets survive.

use std::collections::HashMap;
use std::fs::{self, Metadata};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, SystemTime};

use rusqlite::{Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior};

use crate::pool::ValidatedStamp;
use crate::{RecordingGap, StoreError, StoreResult};

const FILE: &str = "history.db";
/// The schema store connections attach the file as.
const ALIAS: &str = "history";
const VERSION: i64 = 7;

/// The file's schema. A new version creates what it lacks without rewriting
/// recorded rows. `{p}` names the schema the objects go in: empty
/// for the file itself, `history.` for the empty stand-in a store attaches
/// when it cannot reach the file.
const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS {p}history_meta (
    singleton INTEGER PRIMARY KEY CHECK(singleton = 1),
    generation TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS {p}session_history (
    seq INTEGER PRIMARY KEY,
    session_id TEXT NOT NULL,
    receipt_key TEXT NOT NULL,
    lf_process_id TEXT,
    task_id TEXT,
    wave_id TEXT,
    captured_event INTEGER,
    observed_at INTEGER NOT NULL,
    payload TEXT NOT NULL,
    -- What the row records, named once from its receipt key: every writer,
    -- and the retention pass moving old rows, write it by inserting.
    kind TEXT GENERATED ALWAYS AS (CASE
        WHEN receipt_key GLOB 'provider-transition:*' OR receipt_key GLOB 'agent-session:*'
            THEN 'transition'
        WHEN receipt_key GLOB 'lineage:*' THEN 'lineage'
        WHEN receipt_key GLOB 'attachment:*:exit' THEN 'departure'
        WHEN receipt_key GLOB '*:manifest.json' THEN 'manifest'
        WHEN receipt_key GLOB '*:terminal.json' THEN 'terminal'
        WHEN receipt_key GLOB '*:events.jsonl:*' THEN 'events'
        WHEN receipt_key GLOB '*:silence:*' THEN 'silence'
        WHEN receipt_key GLOB '*:store-gap:*' THEN 'gap'
        WHEN receipt_key GLOB '*:runs' THEN 'runs'
        ELSE 'other' END) STORED,
    UNIQUE(session_id, receipt_key)
);
CREATE INDEX IF NOT EXISTS {p}session_history_order ON session_history(session_id, seq);
CREATE INDEX IF NOT EXISTS {p}session_history_input ON session_history(captured_event)
    WHERE captured_event IS NOT NULL;
CREATE INDEX IF NOT EXISTS {p}session_history_outcome_window ON session_history(observed_at)
    WHERE kind IN ('manifest','terminal');
CREATE INDEX IF NOT EXISTS {p}session_history_window ON session_history(observed_at);
CREATE INDEX IF NOT EXISTS {p}session_history_process ON session_history(lf_process_id, session_id)
    WHERE lf_process_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS {p}session_history_task ON session_history(task_id)
    WHERE task_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS {p}session_history_kind ON session_history(session_id, kind, seq);

CREATE TABLE IF NOT EXISTS {p}turns (
    id INTEGER PRIMARY KEY,
    session_id TEXT NOT NULL,
    provider_thread TEXT NOT NULL,
    provider_turn TEXT NOT NULL,
    captured_event INTEGER,
    lf_process_id TEXT,
    agent_process_id TEXT,
    task_id TEXT,
    wave_id TEXT,
    project_id TEXT,
    repository TEXT,
    skill TEXT,
    graph TEXT,
    step TEXT,
    started_at INTEGER,
    ended_at INTEGER,
    status TEXT,
    duration_ms INTEGER,
    error TEXT,
    provider TEXT,
    model TEXT,
    usage_at INTEGER,
    usage_final INTEGER,
    usage_partial INTEGER,
    input_tokens INTEGER,
    cached_input_tokens INTEGER,
    cache_write_tokens INTEGER,
    output_tokens INTEGER,
    reasoning_tokens INTEGER,
    total_input_tokens INTEGER,
    peak_input_tokens INTEGER,
    context_window_tokens INTEGER,
    cost_usd REAL,
    first_request_tokens INTEGER,
    peak_request_tokens INTEGER,
    tool_results INTEGER,
    tool_output_tokens INTEGER,
    compactions INTEGER,
    compaction_tokens INTEGER,
    final_message TEXT,
    routed_agent TEXT,
    fallback_reason TEXT,
    UNIQUE(session_id, provider_thread, provider_turn)
);
CREATE INDEX IF NOT EXISTS {p}turns_input ON turns(captured_event)
    WHERE captured_event IS NOT NULL;
CREATE INDEX IF NOT EXISTS {p}turns_started ON turns(started_at);
CREATE INDEX IF NOT EXISTS {p}turns_ended ON turns(ended_at) WHERE ended_at IS NOT NULL;
CREATE INDEX IF NOT EXISTS {p}turns_usage ON turns(usage_at)
    WHERE captured_event IS NULL AND +started_at IS NULL;
CREATE INDEX IF NOT EXISTS {p}turns_process ON turns(lf_process_id, session_id)
    WHERE lf_process_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS {p}turns_task ON turns(task_id) WHERE task_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS {p}turns_work ON turns(COALESCE(task_id,wave_id,repository));

CREATE TABLE IF NOT EXISTS {p}session_export_changes (
    position INTEGER PRIMARY KEY,
    session_id TEXT NOT NULL UNIQUE
);
CREATE TRIGGER IF NOT EXISTS {p}export_turns_insert AFTER INSERT ON turns
BEGIN
    INSERT INTO session_export_changes(session_id) VALUES(NEW.session_id)
        ON CONFLICT(session_id) DO UPDATE SET position=(SELECT MAX(position)+1 FROM session_export_changes);
END;
CREATE TRIGGER IF NOT EXISTS {p}export_turns_update AFTER UPDATE ON turns
BEGIN
    INSERT INTO session_export_changes(session_id) VALUES(NEW.session_id)
        ON CONFLICT(session_id) DO UPDATE SET position=(SELECT MAX(position)+1 FROM session_export_changes);
END;
CREATE TRIGGER IF NOT EXISTS {p}export_session_history_insert AFTER INSERT ON session_history
BEGIN
    INSERT INTO session_export_changes(session_id) VALUES(NEW.session_id)
        ON CONFLICT(session_id) DO UPDATE SET position=(SELECT MAX(position)+1 FROM session_export_changes);
END;
CREATE TABLE IF NOT EXISTS {p}history_revision (
    id INTEGER PRIMARY KEY CHECK(id = 1),
    revision INTEGER NOT NULL
);
INSERT OR IGNORE INTO {p}history_revision(id, revision) VALUES(1, 0);
CREATE TRIGGER IF NOT EXISTS {p}history_revision_session_insert AFTER INSERT ON session_history
BEGIN UPDATE history_revision SET revision = revision + 1; END;
CREATE TRIGGER IF NOT EXISTS {p}history_revision_session_delete AFTER DELETE ON session_history
BEGIN UPDATE history_revision SET revision = revision + 1; END;
CREATE TRIGGER IF NOT EXISTS {p}history_revision_turn_insert AFTER INSERT ON turns
BEGIN UPDATE history_revision SET revision = revision + 1; END;
CREATE TRIGGER IF NOT EXISTS {p}history_revision_turn_update AFTER UPDATE ON turns
BEGIN UPDATE history_revision SET revision = revision + 1; END;
CREATE TRIGGER IF NOT EXISTS {p}history_revision_turn_delete AFTER DELETE ON turns
BEGIN UPDATE history_revision SET revision = revision + 1; END;
";

fn schema(prefix: &str) -> String {
    SCHEMA.replace("{p}", prefix)
}

/// `history.db` in the directory of the store at `store`.
pub fn history_path(store: &Path) -> PathBuf {
    store.with_file_name(FILE)
}

/// One observation appended to `history.session_history`.
#[derive(Debug, Clone)]
pub(crate) struct Row {
    pub session_id: String,
    pub receipt_key: String,
    pub lf_process_id: Option<String>,
    pub task_id: Option<String>,
    pub wave_id: Option<String>,
    pub captured_event: Option<i64>,
    pub observed_at: i64,
    pub payload: String,
}

impl Row {
    /// An observation of `session` keyed `receipt_key`, belonging to input
    /// `captured_event`.
    pub fn observed(
        session: &str,
        receipt_key: String,
        captured_event: Option<i64>,
        observed_at: i64,
        payload: String,
    ) -> Self {
        Self {
            session_id: session.into(),
            receipt_key,
            lf_process_id: None,
            task_id: None,
            wave_id: None,
            captured_event,
            observed_at,
            payload,
        }
    }
}

/// Append `row` and return its sequence; a receipt already kept answers with
/// its own, and one kept with another payload is conflicting evidence.
pub(crate) fn append_in(tx: &Connection, row: &Row) -> StoreResult<i64> {
    let kept: Option<(i64, String)> = tx
        .query_row(
            "SELECT seq,payload FROM session_history WHERE session_id=?1 AND receipt_key=?2",
            rusqlite::params![row.session_id, row.receipt_key],
            |found| Ok((found.get(0)?, found.get(1)?)),
        )
        .optional()?;
    if let Some((seq, payload)) = kept {
        if payload == row.payload {
            return Ok(seq);
        }
        return Err(crate::StoreError::InvalidData(format!(
            "conflicting {} receipt for Session {}",
            row.receipt_key, row.session_id
        )));
    }
    tx.execute(
        "INSERT INTO session_history(session_id,receipt_key,lf_process_id,task_id,wave_id,
            captured_event,observed_at,payload)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
        rusqlite::params![
            row.session_id,
            row.receipt_key,
            row.lf_process_id,
            row.task_id,
            row.wave_id,
            row.captured_event,
            row.observed_at,
            row.payload
        ],
    )?;
    Ok(tx.last_insert_rowid())
}

/// A history write waits this long for another writer of the file, then
/// becomes a gap: a turn boundary does not queue behind history.
/// While a gap is open the next write does not wait at all, so a held lock
/// costs a process one wait, not one per write. Against a lock that
/// is never released, SQLite's WAL retries make that wait about 5 s.
#[cfg(not(test))]
const BUSY: Duration = Duration::from_secs(2);
#[cfg(test)]
const BUSY: Duration = Duration::from_millis(50);

/// Lazy readers and writer shared by every store beside the same `history.db`.
/// Sharing the writer limits a held lock to one wait across store opens.
#[derive(Debug)]
pub struct HistoryFile {
    store: Option<PathBuf>,
    writer: Mutex<WriterState>,
    /// A rollup scans all turns. Keep its lock out of Session and Work reads.
    pub(crate) rollups: Mutex<RollupState>,
    pub(crate) usage_reader: Mutex<Option<HistoryReader>>,
}

/// Device and inode identify the same file across ordinary writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct FileId(u64, u64);

impl FileId {
    pub(crate) fn read(path: &Path) -> std::io::Result<Self> {
        path.metadata().map(|meta| Self::from(&meta))
    }
}

impl From<&Metadata> for FileId {
    fn from(meta: &Metadata) -> Self {
        Self(meta.dev(), meta.ino())
    }
}

pub(crate) fn file_id(store: &Path) -> std::io::Result<Option<FileId>> {
    match FileId::read(&history_path(store)) {
        Ok(id) => Ok(Some(id)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

#[derive(Debug, Default)]
pub(crate) struct RollupState {
    pub(crate) published: Option<FileStamp>,
    pub(crate) reader: Option<HistoryReader>,
}

#[derive(Debug)]
pub(crate) struct HistoryReader {
    files: FileIds,
    conn: Connection,
    validated: Option<ValidatedStamp>,
}

/// Readers and the writer use opposite main/attached databases, but both
/// connections belong to the same pair of files. History may not exist yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileIds {
    store: FileId,
    history: Option<FileId>,
}

impl FileIds {
    fn read(store: &Path) -> StoreResult<Self> {
        Self::with_history(store, fs::metadata(history_path(store)).ok().as_ref())
    }

    fn with_history(store: &Path, history: Option<&Metadata>) -> StoreResult<Self> {
        let store_id = FileId::read(store).map_err(|error| {
            StoreError::InvalidData(format!("cannot stat {}: {error}", store.display()))
        })?;
        Ok(Self {
            store: store_id,
            history: history.map(FileId::from),
        })
    }
}

pub(crate) fn reader<'a>(
    slot: &'a mut Option<HistoryReader>,
    path: &Path,
) -> StoreResult<&'a mut Connection> {
    let files = FileIds::read(path)?;
    if slot.as_ref().is_none_or(|held| held.files != files) {
        *slot = None;
        let conn = crate::sqlite::read_connection(path)?;
        conn.pragma_update(None, "query_only", true)?;
        *slot = Some(HistoryReader {
            files,
            conn,
            validated: None,
        });
    }
    let reader = slot.as_mut().expect("history reader just opened");
    crate::pool::validate_plain_reader(&reader.conn, &mut reader.validated)?;
    Ok(&mut reader.conn)
}

/// A publication belongs to its destination store and the history snapshot
/// it summarized. Only history writes need to trigger another scan.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct FileStamp {
    files: FileIds,
    history: Option<(SystemTime, u64)>,
    wal: Option<(SystemTime, u64)>,
}

impl FileStamp {
    pub(crate) fn read(store: &Path) -> StoreResult<Self> {
        let path = history_path(store);
        let history = fs::metadata(&path).ok();
        let stamp = |meta: Metadata| Some((meta.modified().ok()?, meta.len()));
        Ok(Self {
            files: FileIds::with_history(store, history.as_ref())?,
            history: history.and_then(stamp),
            wal: fs::metadata(path.with_extension("db-wal"))
                .ok()
                .and_then(stamp),
        })
    }
}

#[derive(Debug, Default)]
struct WriterState {
    conn: Option<(FileIds, Connection)>,
    gap: RecordingGap,
}

impl HistoryFile {
    /// Share connections across store opens and aliases of the same directory.
    pub(crate) fn beside(store: Option<&Path>) -> Arc<Self> {
        static FILES: LazyLock<Mutex<HashMap<PathBuf, Arc<HistoryFile>>>> =
            LazyLock::new(Mutex::default);
        let new = || {
            Arc::new(Self {
                store: store.map(Path::to_path_buf),
                writer: Mutex::default(),
                rollups: Mutex::default(),
                usage_reader: Mutex::default(),
            })
        };
        let Some(store) = store else {
            return new();
        };
        let path = history_path(store);
        let key = path
            .parent()
            .and_then(|dir| dir.canonicalize().ok())
            .map_or(path, |dir| dir.join(FILE));
        FILES
            .lock()
            .expect("history files mutex poisoned")
            .entry(key)
            .or_insert_with(new)
            .clone()
    }

    /// Run `write` in one transaction on `history.db`, with the store
    /// attached read-only as `store`. Returns what it committed; a failure is
    /// a recording gap of the file, logged once however many kinds of write
    /// meet it, with `what` each missed at debug.
    pub(crate) fn write<T>(
        &self,
        what: &str,
        write: impl FnOnce(&Transaction<'_>) -> StoreResult<T>,
    ) -> Option<T> {
        self.transact(what, OpenFlags::SQLITE_OPEN_CREATE, write)
    }

    pub(crate) fn absent(&self) -> bool {
        self.store.as_deref().is_none_or(absent)
    }

    /// Maintenance may upgrade existing history but never starts a generation.
    pub(crate) fn maintain<T>(
        &self,
        what: &str,
        write: impl FnOnce(&Transaction<'_>) -> StoreResult<T>,
    ) -> StoreResult<Option<T>> {
        if self.absent() {
            return Ok(None);
        }
        self.transact(what, OpenFlags::empty(), write)
            .map(Some)
            .ok_or_else(|| crate::StoreError::InvalidData("history.db is unavailable".into()))
    }

    fn transact<T>(
        &self,
        what: &str,
        flags: OpenFlags,
        write: impl FnOnce(&Transaction<'_>) -> StoreResult<T>,
    ) -> Option<T> {
        let mut state = self.writer.lock().expect("history mutex poisoned");
        let Some(store) = &self.store else {
            tracing::debug!("history write missed: {what}");
            state
                .gap
                .note(FILE, &"the store has no file beside which to keep it");
            return None;
        };
        let busy = if state.gap.span().is_some() {
            Duration::ZERO
        } else {
            BUSY
        };
        let result = commit(&mut state.conn, store, busy, flags, write);
        match result {
            Ok(value) => {
                state.gap.recovered();
                Some(value)
            }
            Err(error) => {
                // A connection that failed mid-write is reopened next time.
                state.conn = None;
                tracing::debug!("history write missed: {what}");
                state.gap.note(FILE, &error);
                None
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn gap(&self) -> Option<String> {
        self.writer
            .lock()
            .unwrap()
            .gap
            .span()
            .map(|span| span.what.clone())
    }
}

fn commit<T>(
    slot: &mut Option<(FileIds, Connection)>,
    store: &Path,
    busy: Duration,
    flags: OpenFlags,
    write: impl FnOnce(&Transaction<'_>) -> StoreResult<T>,
) -> StoreResult<T> {
    let files = FileIds::read(store)?;
    if slot.as_ref().is_none_or(|(held, _)| *held != files) {
        *slot = None;
        let conn = open_writer(store, flags)?;
        // The first write creates history.db. Never cache a handle under
        // a replacement's identity if either file moved while opening.
        let opened = FileIds::read(store)?;
        if opened.history.is_none()
            || files.store != opened.store
            || (files.history.is_some() && files.history != opened.history)
        {
            return Err(StoreError::Stale(
                "database changed while opening history.db".into(),
            ));
        }
        *slot = Some((opened, conn));
    }
    let (_, conn) = slot.as_mut().expect("history connection was just opened");
    conn.busy_timeout(busy)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let value = write(&tx)?;
    tx.commit()?;
    Ok(value)
}

fn absent(store: &Path) -> bool {
    history_path(store)
        .symlink_metadata()
        .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
}

/// Stand in with a private schema until the first recording.
pub(crate) fn attach(conn: &Connection, store: &Path) {
    if !absent(store) {
        match attach_initialized(conn, store) {
            Ok(()) => return,
            Err(crate::StoreError::NotFound) => {}
            Err(error) => RecordingGap::default().note(FILE, &error),
        }
    }
    attach_empty(conn);
}

/// Keep a snapshot on the attachment it started with. After the first
/// recording, switch once and stop probing the filesystem.
pub(crate) fn catch_up(conn: &Connection) {
    // Only the private memory schema is writable. Real history uses mode=ro.
    if !conn.is_autocommit() || !matches!(conn.is_readonly(ALIAS), Ok(false)) {
        return;
    }
    let Some(store) = conn.path().filter(|path| !path.is_empty()).map(Path::new) else {
        return;
    };
    if absent(store) {
        return;
    }
    conn.flush_prepared_statement_cache();
    if let Err(error) = conn.execute_batch("DETACH DATABASE history") {
        tracing::debug!(%error, "could not detach empty history");
        return;
    }
    if let Err(error) = attach_initialized(conn, store) {
        tracing::debug!(%error, "history still unavailable");
        attach_empty(conn);
    }
}

fn attach_initialized(conn: &Connection, store: &Path) -> StoreResult<()> {
    attach_existing(conn, store)?;
    // SQLite creates the file before the writer commits its schema and version.
    // Leave the connection free to attach it again after that commit.
    let empty = uninitialized(conn);
    if matches!(empty, Ok(false)) {
        return Ok(());
    }
    conn.execute_batch("DETACH DATABASE history")?;
    empty?;
    Err(crate::StoreError::NotFound)
}

/// Attach real history for a read that distinguishes an empty file from a
/// missing or unreadable one. Never create a file or attach an empty substitute.
pub(crate) fn attach_existing(conn: &Connection, store: &Path) -> StoreResult<()> {
    conn.execute(
        "ATTACH ?1 AS history",
        [read_only_uri(&history_path(store))],
    )?;
    Ok(())
}

/// A new file can be attached without any tables. Keep a partial or
/// incompatible schema visible so a read error isn't mistaken for no data.
pub(crate) fn uninitialized(conn: &Connection) -> StoreResult<bool> {
    Ok(!conn
        .prepare_cached("SELECT 1 FROM history.sqlite_schema LIMIT 1")?
        .exists([])?)
}

fn history_version(conn: &Connection) -> StoreResult<i64> {
    Ok(conn.query_row("PRAGMA history.user_version", [], |row| row.get(0))?)
}

/// The generation of the attached file, absent on pre-v6 history.
pub(crate) fn generation(conn: &Connection) -> StoreResult<Option<String>> {
    let version = history_version(conn)?;
    if version < 6 {
        return Ok(None);
    }
    Ok(Some(conn.query_row(
        "SELECT generation FROM history.history_meta WHERE singleton=1",
        [],
        |row| row.get(0),
    )?))
}

/// Rollup refresh can be the first read after an upgrade. Give an existing
/// history file an identity without creating a file or waiting for a writer.
pub(crate) fn upgrade_existing(store: &Path) -> StoreResult<()> {
    let conn = Connection::open_with_flags(history_path(store), OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    conn.busy_timeout(Duration::ZERO)?;
    upgrade(&conn)
}

/// A private empty schema until the first recording. On a read-only
/// connection ':memory:' inherits the read-only flag, so request memory
/// mode explicitly to allow the schema to be created.
pub(crate) fn attach_empty(conn: &Connection) {
    let attached = (|| -> StoreResult<()> {
        let query_only: bool = conn.pragma_query_value(None, "query_only", |row| row.get(0))?;
        conn.execute_batch(&format!(
            "ATTACH 'file:history?mode=memory&cache=private' AS {ALIAS}"
        ))?;
        if query_only {
            conn.pragma_update(None, "query_only", false)?;
        }
        let result = conn.execute_batch(&schema(&format!("{ALIAS}.")));
        if query_only {
            conn.pragma_update(None, "query_only", true)?;
        }
        Ok(result?)
    })();
    if let Err(error) = attached {
        RecordingGap::default().note(&format!("empty {FILE}"), &error);
    }
}

/// A connection whose main database is `history.db`, so `BEGIN IMMEDIATE`
/// locks only it. The store is attached read-only for the attachment fences
/// rows check; a read-only attachment never takes its lock.
fn open_writer(store: &Path, flags: OpenFlags) -> StoreResult<Connection> {
    let conn = Connection::open_with_flags(
        history_path(store),
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_URI | flags,
    )?;
    conn.set_prepared_statement_cache_capacity(crate::pool::STATEMENT_CACHE_CAPACITY);
    crate::instrumentation::record_connection_open();
    crate::instrumentation::observe_sqlite(&conn);
    conn.busy_timeout(BUSY)?;
    let mode: String =
        conn.pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get(0))?;
    if mode != "wal" {
        return Err(crate::StoreError::InvalidData(format!(
            "{FILE} stayed in {mode} journal mode"
        )));
    }
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    upgrade(&conn)?;
    conn.execute("ATTACH ?1 AS store", [read_only_uri(store)])?;
    Ok(conn)
}

fn upgrade(conn: &Connection) -> StoreResult<()> {
    let version = |conn: &Connection| {
        conn.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
    };
    if version(conn)? < VERSION {
        let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
        let previous = version(&tx)?;
        if previous < VERSION {
            tx.execute_batch(&schema(""))?;
            if previous < 5 {
                let columns: Vec<String> = tx
                    .prepare("SELECT name FROM pragma_table_info('turns')")?
                    .query_map([], |row| row.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                for column in ["routed_agent", "fallback_reason"] {
                    if !columns.iter().any(|name| name == column) {
                        tx.execute_batch(&format!("ALTER TABLE turns ADD COLUMN {column} TEXT"))?;
                    }
                }
                tx.execute_batch("DROP INDEX IF EXISTS turns_work_cost")?;
            }
            tx.execute(
                "INSERT OR IGNORE INTO history_meta(singleton,generation)
                 VALUES(1,'hist_' || lower(hex(randomblob(16))))",
                [],
            )?;
            tx.pragma_update(None, "user_version", VERSION)?;
        }
        tx.commit()?;
    }
    Ok(())
}

/// A `file:` URI opening `path` read-only.
pub(crate) fn read_only_uri(path: &Path) -> String {
    let path = path
        .to_string_lossy()
        .replace('%', "%25")
        .replace('?', "%3f")
        .replace('#', "%23");
    format!("file:{path}?mode=ro")
}

#[cfg(any(test, feature = "test-support"))]
pub fn fixture_writer(store: &Path) -> Connection {
    let conn = open_writer(store, OpenFlags::SQLITE_OPEN_CREATE).unwrap();
    conn.execute_batch("DETACH DATABASE store").unwrap();
    conn
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::history_path;
    use crate::sqlite::SqliteStore;
    use rusqlite::{Connection, OptionalExtension};

    fn append(store: &SqliteStore, receipt: &str) -> Option<i64> {
        store.write_history("session history", |tx| {
            // The fence reads the store through the read-only attachment.
            let session: String =
                tx.query_row("SELECT id FROM store.agent_sessions", [], |row| row.get(0))?;
            tx.execute(
                "INSERT INTO session_history(session_id,receipt_key,observed_at,payload)
                 VALUES(?1,?2,0,'{}')",
                rusqlite::params![session, receipt],
            )?;
            Ok(tx.last_insert_rowid())
        })
    }

    #[test]
    fn readers_follow_history_through_initialization_replacement_and_removal() {
        use crate::test_fixture;

        const INSERT: &str =
            "INSERT INTO turns(session_id,provider_thread,provider_turn,input_tokens)
             VALUES('s','chat','first',?1)";
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("loopflow.db");
        crate::test_database::copy(&path).unwrap();
        let history = history_path(&path);
        let read = |expected: Option<u64>| {
            let check = |store: SqliteStore| {
                assert_eq!(store.session_usage("s").unwrap().input_tokens, expected);
                let conn = store.conn.lock().unwrap();
                let tokens: Option<u64> = conn
                    .query_row("SELECT input_tokens FROM history.turns", [], |r| r.get(0))
                    .optional()
                    .unwrap();
                assert_eq!(tokens, expected);
                if expected.is_some() {
                    assert!(conn.is_readonly("history").unwrap());
                }
                assert!(conn.execute("DELETE FROM history.turns", []).is_err());
                assert!(conn.execute("CREATE TEMP TABLE probe(x)", []).is_err());
            };
            check(SqliteStore::open_read_only(&path, test_fixture::key).unwrap());
            let validated = SqliteStore::open_read_only_validated(
                &path,
                true,
                false,
                &test_fixture::build(),
                &test_fixture::observers(),
                test_fixture::key,
            );
            check(validated.unwrap());
        };
        let initialize = |file: &std::path::Path, tokens: i64| {
            let conn = Connection::open(file).unwrap();
            super::upgrade(&conn).unwrap();
            conn.execute(INSERT, [tokens]).unwrap();
        };

        std::fs::write(&history, []).unwrap();
        read(None);
        assert_eq!(std::fs::metadata(&history).unwrap().len(), 0);
        initialize(&history, 12);
        read(Some(12));
        let replacement = home.path().join("replacement.db");
        initialize(&replacement, 34);
        std::fs::rename(replacement, &history).unwrap();
        read(Some(34));
        std::fs::remove_file(&history).unwrap();
        read(None);
        assert!(!history.exists());

        let writer = test_fixture::open(&path).unwrap();
        writer.execute_history(INSERT, [56]).unwrap();
        read(Some(56));
    }

    #[test]
    fn opening_maintaining_and_exporting_a_new_store_leave_history_absent() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("loopflow.db");
        let store = crate::test_fixture::open(&path).unwrap();
        let reader = SqliteStore::open_read_only(&path, crate::test_fixture::key).unwrap();
        assert_eq!(reader.revisions().unwrap().history, 0);
        store.refresh_statistics().unwrap();
        crate::sqlite::retention::prune(
            &path,
            &[],
            0,
            crate::sqlite::retention::HistoryRetention::Forever,
        )
        .unwrap();
        reader.prepare_history_export().unwrap();
        assert_eq!(reader.export_cursor().unwrap().history, 0);
        assert!(!history_path(&path).exists());
        assert_eq!(store.history.gap(), None);
    }

    #[test]
    fn a_refused_reader_cannot_claim_the_directorys_history() {
        let home = tempfile::tempdir().unwrap();
        let rejected = home.path().join("future.db");
        crate::test_database::copy(&rejected).unwrap();
        Connection::open(&rejected).unwrap().execute(
            "INSERT INTO schema_migrations(version,applied_at,reader_floor) VALUES ('future',0,'future')",
            [],
        ).unwrap();
        assert!(SqliteStore::open_read_only(&rejected, crate::test_fixture::key).is_err());

        let store = crate::test_fixture::open(&home.path().join("loopflow.db")).unwrap();
        store.test_session("session", &crate::session_record::new_artifact_key());
        assert!(append(&store, "first").is_some());
    }

    #[test]
    fn readers_use_empty_history_until_first_schema_commit() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("loopflow.db");
        let writer = crate::test_fixture::open(&path).unwrap();
        writer.test_session("session", &crate::session_record::new_artifact_key());

        // Hold the state between file creation and the first schema commit.
        let uninitialized = Connection::open(history_path(&path)).unwrap();
        assert_eq!(writer.revisions().unwrap().history, 0);
        let reader = SqliteStore::open_read_only(&path, crate::test_fixture::key).unwrap();
        let count_turns = || {
            reader
                .conn
                .lock()
                .unwrap()
                .query_row("SELECT COUNT(*) FROM history.turns", [], |row| {
                    row.get::<_, i64>(0)
                })
                .unwrap()
        };
        assert_eq!(count_turns(), 0);
        assert_eq!(reader.revisions().unwrap().history, 0);
        drop(uninitialized);

        append(&writer, "first").unwrap();
        assert_eq!(reader.revisions().unwrap().history, 1);
        assert_eq!(count_turns(), 0);
    }

    #[test]
    fn first_recording_reaches_live_and_pooled_readers_after_their_snapshot() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("loopflow.db");
        let writer = crate::test_fixture::open(&path).unwrap();
        writer.test_session("session", &crate::session_record::new_artifact_key());
        let open = || SqliteStore::open_read_only(&path, crate::test_fixture::key).unwrap();
        let reader = open();
        let query_only = || {
            reader
                .conn
                .lock()
                .unwrap()
                .pragma_query_value(None, "query_only", |row| row.get::<_, bool>(0))
                .unwrap()
        };
        assert!(query_only());
        let snapshot = reader.read_snapshot().unwrap();
        assert_eq!(reader.revisions().unwrap().history, 0);
        drop(open());
        assert!(!history_path(&path).exists());
        append(&writer, "first").unwrap();
        let count = |store: &SqliteStore| {
            store
                .conn
                .lock()
                .unwrap()
                .query_row("SELECT COUNT(*) FROM history.session_history", [], |row| {
                    row.get::<_, i64>(0)
                })
                .unwrap()
        };
        assert_eq!(count(&writer), 1);
        assert_eq!(writer.revisions().unwrap().history, 1);
        assert_eq!(count(&open()), 1);
        assert_eq!(reader.revisions().unwrap().history, 0);
        drop(snapshot);
        assert_eq!(reader.revisions().unwrap().history, 1);
        assert_eq!(count(&reader), 1);
        assert!(query_only());
    }

    #[test]
    fn unreadable_history_allows_state_reads_but_refuses_export() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("loopflow.db");
        std::fs::write(history_path(&path), b"invalid sqlite database").unwrap();
        let store = crate::test_fixture::open(&path).unwrap();
        assert_eq!(store.revisions().unwrap().history, 0);
        assert!(store
            .prepare_history_export()
            .unwrap_err()
            .to_string()
            .contains("history.db is unavailable for export"));
        assert_eq!(store.revisions().unwrap().history, 0);
    }

    #[test]
    fn history_is_written_while_the_store_write_lock_is_held() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("loopflow.db");
        let store = crate::test_fixture::open(&path).unwrap();
        store.test_session("session", &crate::session_record::new_artifact_key());

        let mut holder = Connection::open(&path).unwrap();
        let held = holder
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .unwrap();
        held.execute("UPDATE store_revisions SET revision=revision+1", [])
            .unwrap();

        let started = Instant::now();
        assert!(append(&store, "first").is_some());
        assert!(started.elapsed() < Duration::from_secs(1));
        // The attached store is read-only: history cannot write state.
        let wrote_state = store.write_history("state", |tx| {
            Ok(tx.execute("UPDATE store.store_revisions SET revision=revision+1", [])?)
        });
        assert_eq!(wrote_state, None);
        held.rollback().unwrap();

        let written: (String, String, i64) = Connection::open(history_path(&path))
            .unwrap()
            .query_row(
                "SELECT session_id,receipt_key,(SELECT revision FROM history_revision)
                 FROM session_history",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(written, ("session".into(), "first".into(), 1));
    }

    #[test]
    fn a_failed_history_write_is_a_gap_and_the_next_one_closes_it() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("loopflow.db");
        let store = crate::test_fixture::open(&path).unwrap();
        store.test_session("session", &crate::session_record::new_artifact_key());
        assert!(append(&store, "first").is_some());

        // Another history writer holds the file past the busy wait.
        let mut other = Connection::open(history_path(&path)).unwrap();
        let held = other
            .transaction_with_behavior(rusqlite::TransactionBehavior::Exclusive)
            .unwrap();
        assert_eq!(append(&store, "missed"), None);
        let gap = store.history.gap().unwrap();
        assert!(gap.starts_with("history.db: "), "{gap}");
        // The gap belongs to the file, not the store: a store opened again
        // sees it open, so its writes skip the busy wait too.
        let again = crate::test_fixture::open(&path).unwrap();
        assert_eq!(again.history.gap(), Some(gap.clone()));
        assert_eq!(append(&again, "missed again"), None);
        // Another kind of write meeting the same lock is the same gap, so
        // lf.log warns once.
        assert_eq!(again.write_history("turn usage", |_| Ok(())), None);
        assert_eq!(again.history.gap(), Some(gap));
        // The store itself keeps answering writes while history is gapped.
        store
            .conn
            .lock()
            .unwrap()
            .execute("UPDATE store_revisions SET revision=revision+1", [])
            .unwrap();
        held.rollback().unwrap();

        assert!(append(&store, "after").is_some());
        assert_eq!(store.history.gap(), None);
    }

    #[test]
    fn the_store_reads_history_and_writes_while_a_history_writer_holds_its_lock() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("loopflow.db");
        let store = crate::test_fixture::open(&path).unwrap();
        store.test_session("session", &crate::session_record::new_artifact_key());
        assert!(append(&store, "first").is_some());

        let mut other = Connection::open(history_path(&path)).unwrap();
        let held = other
            .transaction_with_behavior(rusqlite::TransactionBehavior::Exclusive)
            .unwrap();
        let conn = store.conn.lock().unwrap();
        conn.execute_batch(
            "BEGIN IMMEDIATE; UPDATE store_revisions SET revision=revision+1; COMMIT;",
        )
        .unwrap();
        let receipt: String = conn
            .query_row(
                "SELECT receipt_key FROM history.session_history h
                 JOIN agent_sessions s ON s.id=h.session_id",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(receipt, "first");
        drop(conn);
        held.rollback().unwrap();
    }
}
