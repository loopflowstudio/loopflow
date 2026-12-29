//! Process-wide SQLite connection pool keyed by database identity `(canonical
//! path, dev, ino)`, history file identity and access mode (`Write` vs `ReadOnly`).
//!
//! Readers and writers share a validated frontier for the lifetime of a file’s
//! handles. The caller supplies `token_key` on every checkout. `PoolLease::drop`
//! returns a connection only when no extra `Arc<Mutex<Connection>>` clone
//! escaped, the connection is in autocommit mode, and both database file
//! identities still match.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, Weak};
use std::time::Duration;

use rusqlite::Connection;

use crate::history::{self, FileId, HistoryFile};

/// Prepared statement LRU cache size per pooled connection (rusqlite default is 16).
pub(crate) const STATEMENT_CACHE_CAPACITY: usize = 256;

// Twelve blocking workers plus the Machine server's background workers.
const MAX_IDLE_PER_KEY: usize = 16;
const MAX_TOTAL_IDLE: usize = 48;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PoolMode {
    Write,
    ReadOnly,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct DbId {
    path: PathBuf,
    id: FileId,
}

impl DbId {
    fn for_path(path: &Path, mode: PoolMode) -> Option<Self> {
        let canonical = std::fs::canonicalize(path).ok()?;
        let id = FileId::read(&canonical).ok()?;
        let db = Self {
            path: canonical,
            id,
        };
        #[cfg(unix)]
        if !is_accessible(&db.path, mode) {
            // Close idle descriptors before SQLite can reuse an inaccessible file.
            let evicted = POOL.lock().ok()?.evict(&db.path);
            drop(evicted);
            return None;
        }
        Some(db)
    }
}

type Frontier = Mutex<Option<ValidatedFrontier>>;

#[derive(Debug)]
pub(crate) struct PoolKey {
    db: DbId,
    history_id: Option<FileId>,
    mode: PoolMode,
    pub(crate) frontier: Arc<Frontier>,
}

impl PoolKey {
    /// A newly created database has no identity until SQLite has opened it.
    pub(crate) fn created(path: &Path) -> Option<Self> {
        let db = DbId::for_path(path, PoolMode::Write)?;
        let history_id = history::file_id(path).ok()?;
        let (key, _evicted) = POOL.lock().ok()?.register(db, history_id, PoolMode::Write);
        Some(key)
    }

    fn matches(&self, other: &Self) -> bool {
        self.mode == other.mode
            && self.history_id == other.history_id
            && Arc::ptr_eq(&self.frontier, &other.frontier)
    }

    pub(crate) fn still_current(&self) -> bool {
        DbId::for_path(&self.db.path, self.mode).as_ref() == Some(&self.db)
    }
}

#[cfg(unix)]
fn is_accessible(path: &Path, mode: PoolMode) -> bool {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    let flags = match mode {
        PoolMode::Write => libc::R_OK | libc::W_OK,
        PoolMode::ReadOnly => libc::R_OK,
    };
    // SAFETY: `c_path` is a valid NUL-terminated C string; `access` only checks permissions.
    unsafe { libc::access(c_path.as_ptr(), flags) == 0 }
}

/// What a pooled connection last validated against this binary's schema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ValidatedStamp {
    ledger: (i64, i64),
    schema: Option<ValidatedSchema>,
    /// Plaintext provider tokens were already checked/migrated on this DB.
    pub(crate) tokens_migrated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ValidatedSchema {
    data_version: i64,
    schema_version: i64,
}

/// Only the schema cookie and append-only ledger compare across connections.
/// SQLite's data_version belongs to the connection that read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ValidatedFrontier {
    schema_version: i64,
    ledger: (i64, i64),
    tokens_migrated: bool,
}

impl ValidatedStamp {
    /// Capture before validation so a concurrent upgrade cannot stamp a newer
    /// ledger with an older snapshot's successful validation.
    pub(crate) fn capture(conn: &Connection) -> Option<Self> {
        let schema = ValidatedSchema {
            data_version: read_data_version(conn).ok()?,
            schema_version: read_schema_version(conn).ok()?,
        };
        Some(Self {
            ledger: ledger_fingerprint(conn).ok()?,
            schema: Some(schema),
            tokens_migrated: false,
        })
    }

    fn is_current(&mut self, conn: &Connection) -> bool {
        let Some(schema) = &mut self.schema else {
            return false;
        };
        let Ok(version) = read_data_version(conn) else {
            return false;
        };
        if version == schema.data_version {
            return true;
        }
        if read_schema_version(conn).ok() != Some(schema.schema_version)
            || ledger_fingerprint(conn).ok() != Some(self.ledger)
        {
            return false;
        }
        schema.data_version = version;
        true
    }

    pub(crate) fn frontier(&self) -> Option<ValidatedFrontier> {
        Some(ValidatedFrontier {
            schema_version: self.schema.as_ref()?.schema_version,
            ledger: self.ledger,
            tokens_migrated: self.tokens_migrated,
        })
    }

    pub(crate) fn reuse(&mut self, cached: Option<ValidatedFrontier>) -> bool {
        let Some(cached) = cached else { return false };
        if self.ledger != cached.ledger
            || self.schema.as_ref().map(|s| s.schema_version) != Some(cached.schema_version)
        {
            return false;
        }
        self.tokens_migrated = cached.tokens_migrated;
        true
    }
}

pub(crate) struct PooledConn {
    pub(crate) conn: Connection,
    // Fresh connections join the directory’s history only after validation.
    pub(crate) history: Option<Arc<HistoryFile>>,
    pub(crate) validated: Option<ValidatedStamp>,
}

impl PooledConn {
    pub(crate) fn is_current(&mut self, require_tokens: bool) -> bool {
        self.validated.as_mut().is_some_and(|stamp| {
            (!require_tokens || stamp.tokens_migrated) && stamp.is_current(&self.conn)
        })
    }

    pub(crate) fn new(conn: Connection) -> Self {
        Self {
            conn,
            history: None,
            validated: None,
        }
    }
}

/// Returns a borrowed connection to the process pool when the last handle to a
/// [`crate::sqlite::SqliteStore`] drops.
#[derive(Debug)]
pub(crate) struct PoolLease {
    handle: Option<(PoolKey, Arc<Mutex<Connection>>)>,
    history: Option<Arc<HistoryFile>>,
    validated: Option<ValidatedStamp>,
    pub(crate) busy: Option<Duration>,
}

impl PoolLease {
    pub(crate) fn new(
        key: PoolKey,
        conn: Arc<Mutex<Connection>>,
        history: Arc<HistoryFile>,
        validated: Option<ValidatedStamp>,
        busy: Option<Duration>,
    ) -> Self {
        Self {
            handle: Some((key, conn)),
            history: Some(history),
            validated,
            busy,
        }
    }
}

impl Drop for PoolLease {
    fn drop(&mut self) {
        let Some((key, arc_conn)) = self.handle.take() else {
            return;
        };
        // Only return when no other clone (such as test-support `pub conn`) escaped.
        let Ok(mutex) = Arc::try_unwrap(arc_conn) else {
            return;
        };
        let Ok(conn) = mutex.into_inner() else {
            return;
        };
        if !conn.is_autocommit() {
            return;
        }
        // Only cache a private schema while the file is absent. An existing
        // empty file can gain tables without changing its inode.
        match (key.history_id, conn.is_readonly("history")) {
            (Some(_), Ok(true)) => {}
            (None, Ok(false)) => {}
            _ => return,
        }
        // Skip pooling if either database was removed or replaced on disk.
        if !key.still_current() || history::file_id(&key.db.path).ok() != Some(key.history_id) {
            return;
        }
        put(
            key,
            PooledConn {
                conn,
                history: self.history.take(),
                validated: self.validated.take(),
            },
        );
    }
}

#[derive(Default)]
struct PoolState {
    // The last idle connection or active lease releases the validation result.
    databases: HashMap<DbId, Weak<Frontier>>,
    idle: Vec<(PoolKey, PooledConn)>,
}

impl PoolState {
    fn evict(&mut self, path: &Path) -> Vec<(PoolKey, PooledConn)> {
        self.databases
            .retain(|db, weak| db.path != path && weak.strong_count() > 0);
        self.idle
            .extract_if(.., |(key, _)| key.db.path == path)
            .collect()
    }

    fn register(
        &mut self,
        db: DbId,
        history_id: Option<FileId>,
        mode: PoolMode,
    ) -> (PoolKey, Vec<(PoolKey, PooledConn)>) {
        let (frontier, evicted) =
            if let Some(frontier) = self.databases.get(&db).and_then(Weak::upgrade) {
                let evicted = self
                    .idle
                    .extract_if(.., |(idle, _)| {
                        idle.db == db && idle.history_id != history_id
                    })
                    .collect();
                (frontier, evicted)
            } else {
                let evicted = self.evict(&db.path);
                let frontier = Arc::new(Mutex::new(None));
                self.databases.insert(db.clone(), Arc::downgrade(&frontier));
                (frontier, evicted)
            };
        (
            PoolKey {
                db,
                history_id,
                mode,
                frontier,
            },
            evicted,
        )
    }

    fn put(&mut self, key: PoolKey, item: PooledConn) -> Option<PooledConn> {
        // A checkout against a replaced or inaccessible file may still be in flight.
        if !self
            .databases
            .get(&key.db)
            .is_some_and(|weak| weak.as_ptr() == Arc::as_ptr(&key.frontier))
            || self.idle.iter().filter(|(k, _)| k.matches(&key)).count() >= MAX_IDLE_PER_KEY
        {
            return Some(item);
        }
        self.idle.push((key, item));
        (self.idle.len() > MAX_TOTAL_IDLE).then(|| self.idle.remove(0).1)
    }
}

static POOL: LazyLock<Mutex<PoolState>> = LazyLock::new(Mutex::default);

pub(crate) fn checkout(path: &Path, mode: PoolMode) -> (Option<PoolKey>, Option<PooledConn>) {
    let Some(db) = DbId::for_path(path, mode) else {
        return (None, None);
    };
    let Ok(history_id) = history::file_id(path) else {
        return (None, None);
    };
    let Ok(mut pool) = POOL.lock() else {
        return (None, None);
    };
    let (key, evicted) = pool.register(db, history_id, mode);
    let idle = pool
        .idle
        .iter()
        .rposition(|(k, _)| k.matches(&key))
        .map(|index| pool.idle.remove(index).1);
    drop(pool);
    drop(evicted);
    if let Some(pooled) = &idle {
        crate::history::catch_up(&pooled.conn);
        crate::instrumentation::rearm_sqlite(&pooled.conn);
    }
    (Some(key), idle)
}

fn put(key: PoolKey, item: PooledConn) {
    // Closing a connection can checkpoint its WAL. Never hold the pool lock there.
    let Ok(mut pool) = POOL.lock() else { return };
    let evicted = pool.put(key, item);
    drop(pool);
    drop(evicted);
}

#[cfg(test)]
fn idle_count(path: &Path, mode: PoolMode) -> usize {
    let db = DbId::for_path(path, mode).unwrap();
    let history_id = history::file_id(path).unwrap();
    POOL.lock()
        .unwrap()
        .idle
        .iter()
        .filter(|(key, _)| key.db == db && key.history_id == history_id && key.mode == mode)
        .count()
}

/// Plain readers check only the append-only ledger. Preserve a matching
/// schema stamp so a later validated checkout still detects intervening DDL.
pub(crate) fn validate_plain_reader(
    conn: &Connection,
    validated: &mut Option<ValidatedStamp>,
) -> crate::StoreResult<()> {
    let ledger = ledger_fingerprint(conn).ok();
    if validated
        .as_ref()
        .is_some_and(|stamp| Some(stamp.ledger) == ledger)
    {
        return Ok(());
    }
    crate::migration_runner::check_reader_floor(conn)?;
    *validated = ledger.map(|ledger| ValidatedStamp {
        ledger,
        schema: None,
        tokens_migrated: false,
    });
    Ok(())
}

fn read_data_version(conn: &Connection) -> rusqlite::Result<i64> {
    conn.pragma_query_value(None, "data_version", |row| row.get(0))
}

fn read_schema_version(conn: &Connection) -> rusqlite::Result<i64> {
    conn.pragma_query_value(None, "schema_version", |row| row.get(0))
}

fn ledger_fingerprint(conn: &Connection) -> rusqlite::Result<(i64, i64)> {
    // Separate aggregates let SQLite use its count shortcut and a last-row
    // lookup instead of walking the entire ledger.
    let mut stmt = conn.prepare_cached(
        "SELECT (SELECT COUNT(*) FROM schema_migrations),
                COALESCE((SELECT MAX(rowid) FROM schema_migrations), 0)",
    )?;
    stmt.query_row([], |row| Ok((row.get(0)?, row.get(1)?)))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use rusqlite::Connection;

    use super::{idle_count, PoolMode};
    use crate::sqlite::{SqliteStore, SQLITE_WRITE_BUSY_TIMEOUT};
    use crate::test_fixture;
    use crate::token_crypto::{TokenCryptoError, TokenKeySource};
    use crate::{CredentialType, ProviderToken, StoreResult};

    fn token() -> ProviderToken {
        ProviderToken {
            provider: "linear".into(),
            access_token: "test".into(),
            refresh_token: Some("refresh".into()),
            oauth_client_id: None,
            expires_at: None,
            login: None,
            updated_at: 1,
            credential_type: CredentialType::OAuth,
        }
    }

    fn unavailable_key() -> Result<[u8; 32], TokenCryptoError> {
        Err(TokenCryptoError::KeyRetrieval("key unavailable".into()))
    }

    fn open_writer(
        path: &Path,
        shared: bool,
        may_apply: bool,
        key: TokenKeySource,
    ) -> StoreResult<SqliteStore> {
        SqliteStore::open_prepared(
            path,
            shared,
            may_apply,
            SQLITE_WRITE_BUSY_TIMEOUT,
            &test_fixture::build(),
            &test_fixture::observers(),
            key,
        )
    }

    fn validated_reader(path: &Path, shared: bool, may_apply: bool) -> StoreResult<SqliteStore> {
        SqliteStore::open_read_only_validated(
            path,
            shared,
            may_apply,
            &test_fixture::build(),
            &test_fixture::observers(),
            test_fixture::key,
        )
    }

    fn conn_handle(store: &SqliteStore) -> usize {
        let conn = store.conn.lock().unwrap();
        // SAFETY: `handle()` is only cast to an integer address for identity
        // comparison in tests; the pointer is never dereferenced.
        unsafe { conn.handle() as usize }
    }

    #[test]
    fn concurrent_checkouts_validate_once_per_frontier_and_reuse_every_connection() {
        use crate::instrumentation::thread_opens;
        use crate::migration_runner::SCHEMA_VALIDATIONS;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("loopflow.db");
        crate::test_database::copy(&path).unwrap();
        let external = Connection::open(&path).unwrap();
        external.pragma_update(None, "journal_mode", "WAL").unwrap();
        drop(SqliteStore::open_read_only(&path, test_fixture::key).unwrap());

        let burst = |mode| {
            let start = std::sync::Barrier::new(12);
            std::thread::scope(|scope| {
                let workers: Vec<_> = (0..12)
                    .map(|_| {
                        scope.spawn(|| {
                            start.wait();
                            let store = match mode {
                                PoolMode::Write => {
                                    open_writer(&path, true, false, test_fixture::key)
                                }
                                PoolMode::ReadOnly => validated_reader(&path, true, false),
                            }
                            .unwrap();
                            (store, thread_opens(), SCHEMA_VALIDATIONS.get())
                        })
                    })
                    .collect();
                // Hold all twelve leases until every checkout has completed.
                let stores: Vec<_> = workers
                    .into_iter()
                    .map(|worker| worker.join().unwrap())
                    .collect();
                (
                    stores.iter().map(|s| s.1).sum::<u64>(),
                    stores.iter().map(|s| s.2).sum::<usize>(),
                )
            })
        };
        assert_eq!(burst(PoolMode::Write), (12, 1));
        assert_eq!(burst(PoolMode::ReadOnly), (11, 0));
        assert_eq!(burst(PoolMode::Write), (0, 0));
        crate::migration_runner::apply_newer_migration(
            &test_fixture::observers(),
            &test_fixture::build(),
            &external,
            "CREATE TABLE extra_burst_check (id INTEGER PRIMARY KEY);",
        )
        .unwrap();
        assert_eq!(burst(PoolMode::ReadOnly), (0, 1));
        assert_eq!(burst(PoolMode::Write), (0, 0));
    }

    #[test]
    fn replacement_revalidates_and_discards_idle_and_outstanding_handles() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("loopflow.db");
        let replacement = dir.path().join("replacement.db");
        crate::test_database::copy(&path).unwrap();
        crate::test_database::copy(&replacement).unwrap();
        let held = validated_reader(&path, true, false).unwrap();
        drop(validated_reader(&path, true, false).unwrap());
        let old = super::DbId::for_path(&path, PoolMode::ReadOnly).unwrap();
        let identity = |store: &SqliteStore| -> String {
            store
                .conn
                .lock()
                .unwrap()
                .query_row("SELECT id FROM machines WHERE is_local=1", [], |row| {
                    row.get(0)
                })
                .unwrap()
        };
        let original = identity(&held);
        std::fs::rename(&replacement, &path).unwrap();
        let before = crate::migration_runner::SCHEMA_VALIDATIONS.get();
        let new = validated_reader(&path, true, false).unwrap();
        assert_ne!(identity(&new), original);
        assert_eq!(
            crate::migration_runner::SCHEMA_VALIDATIONS.get(),
            before + 1
        );
        drop(held);
        let pool = super::POOL.lock().unwrap();
        assert!(!pool.databases.contains_key(&old));
        assert!(!pool.idle.iter().any(|(key, _)| key.db == old));
    }

    #[test]
    fn pooled_writer_restores_its_wait_after_a_credential_deadline() {
        use std::time::{Duration, Instant};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("loopflow.db");
        let writer = || open_writer(&path, false, true, test_fixture::key).unwrap();
        let token = token();
        let store = writer();
        let other = Connection::open(&path).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        let deadline = Instant::now() + Duration::from_millis(10);
        assert!(store
            .replace_provider_token(&token, &token, deadline)
            .is_err());
        // The deadline must not leak into the next write on this lease.
        std::thread::scope(|scope| {
            let write = scope.spawn(|| store.upsert_provider_token(&token));
            std::thread::sleep(Duration::from_millis(30));
            other.execute_batch("ROLLBACK").unwrap();
            write.join().unwrap().unwrap();
        });
        drop(store);
        assert_eq!(writer().get_provider_token("linear").unwrap(), Some(token));
    }

    #[test]
    fn sequential_opens_reuse_one_physical_connection() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("loopflow.db");

        // First open creates and migrates the DB, then returns the warm connection to the pool.
        let first = open_writer(&path, false, true, test_fixture::key).unwrap();
        let first_handle = conn_handle(&first);
        drop(first);
        assert_eq!(idle_count(&path, PoolMode::Write), 1);

        let second = open_writer(&path, false, true, test_fixture::key).unwrap();
        assert_eq!(idle_count(&path, PoolMode::Write), 0);
        assert_eq!(
            conn_handle(&second),
            first_handle,
            "sequential write open should reuse the exact same sqlite3 handle"
        );
        second.health_check().unwrap();
        drop(second);
        assert_eq!(idle_count(&path, PoolMode::Write), 1);

        let ro_first = validated_reader(&path, false, true).unwrap();
        let ro_handle = conn_handle(&ro_first);
        ro_first.health_check().unwrap();
        drop(ro_first);
        assert_eq!(idle_count(&path, PoolMode::ReadOnly), 1);

        let ro_second = validated_reader(&path, false, true).unwrap();
        assert_eq!(
            conn_handle(&ro_second),
            ro_handle,
            "sequential validated read-only open should reuse the exact same sqlite3 handle"
        );
        ro_second.health_check().unwrap();
        drop(ro_second);
        assert_eq!(idle_count(&path, PoolMode::ReadOnly), 1);
    }

    #[test]
    fn token_key_is_per_caller_and_never_pooled() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("loopflow.db");

        let token = token();
        let writer = open_writer(&path, false, true, test_fixture::key).unwrap();
        let handle = conn_handle(&writer);
        writer.upsert_provider_token(&token).unwrap();
        drop(writer);

        let denied = open_writer(&path, false, true, unavailable_key).unwrap();
        assert_eq!(conn_handle(&denied), handle);
        assert!(
            denied.get_provider_token("linear").is_err(),
            "pooled connection must use caller's unavailable token_key"
        );
        drop(denied);

        let allowed = open_writer(&path, false, true, test_fixture::key).unwrap();
        assert_eq!(conn_handle(&allowed), handle);
        assert_eq!(allowed.get_provider_token("linear").unwrap(), Some(token));
    }

    #[test]
    fn ddl_and_data_only_schema_changes_trigger_revalidation_and_refuse_behind_store() {
        // 1. Data-only change to `schema_migrations` (no DDL, schema_version unchanged):
        // removing the head migration makes the store behind this binary, which a
        // pooled shared checkout must detect and refuse.
        let dir1 = tempfile::tempdir().unwrap();
        let path1 = dir1.path().join("loopflow.db");
        drop(open_writer(&path1, false, true, test_fixture::key).unwrap());
        drop(open_writer(&path1, true, false, test_fixture::key).unwrap());

        let external = Connection::open(&path1).unwrap();
        let head = crate::migration_runner::latest_known_version();
        external
            .execute("DELETE FROM schema_migrations WHERE version = ?1", [&head])
            .unwrap();
        drop(external);

        let err = open_writer(&path1, true, false, test_fixture::key)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains(&head),
            "pooled connection must detect data-only migration change and refuse behind store: {err}"
        );

        // 2. DDL change (newer additive migration applied externally): pooled shared
        // checkout revalidates and keeps working.
        let dir2 = tempfile::tempdir().unwrap();
        let path2 = dir2.path().join("loopflow.db");
        drop(open_writer(&path2, false, true, test_fixture::key).unwrap());
        let shared = open_writer(&path2, true, false, test_fixture::key).unwrap();
        let handle = conn_handle(&shared);
        drop(shared);

        let external = Connection::open(&path2).unwrap();
        crate::migration_runner::apply_newer_migration(
            &test_fixture::observers(),
            &test_fixture::build(),
            &external,
            "CREATE TABLE extra_pool_check (id TEXT PRIMARY KEY);",
        )
        .unwrap();
        drop(external);

        let after_ddl = open_writer(&path2, true, false, test_fixture::key).unwrap();
        assert_eq!(conn_handle(&after_ddl), handle);
        after_ddl.health_check().unwrap();
    }

    #[test]
    fn ordinary_writes_do_not_add_reader_checkout_statements() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("loopflow.db");
        crate::test_database::copy(&path).unwrap();
        let writer = Connection::open(&path).unwrap();
        crate::instrumentation::enable_request_tracing();
        let read = || drop(SqliteStore::open_read_only(&path, test_fixture::key).unwrap());
        read();
        let (_, idle) = crate::instrumentation::capture(read);
        let rows = writer
            .execute("UPDATE machines SET observed_at = observed_at + 1", [])
            .unwrap();
        assert!(rows > 0);
        let (_, changed) = crate::instrumentation::capture(read);
        assert_eq!(idle.statements, 1);
        assert_eq!(changed.statements, idle.statements);
    }

    #[test]
    fn a_plain_checkout_cannot_hide_ddl_from_a_validated_reader() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("loopflow.db");
        crate::test_database::copy(&path).unwrap();
        drop(validated_reader(&path, true, false).unwrap());
        Connection::open(&path)
            .unwrap()
            .execute("CREATE TABLE unexpected (id INTEGER)", [])
            .unwrap();
        drop(SqliteStore::open_read_only(&path, test_fixture::key).unwrap());
        let error = validated_reader(&path, true, false)
            .unwrap_err()
            .to_string();
        assert!(error.contains("schema differs"), "{error}");
    }

    #[test]
    fn pooled_and_fresh_connections_refuse_a_data_only_break() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("loopflow.db");
        let write = |advance| open_writer(&path, true, advance, test_fixture::key);
        let read = || SqliteStore::open_read_only(&path, test_fixture::key);
        drop(write(true).unwrap());
        drop(read().unwrap());
        assert_eq!(idle_count(&path, PoolMode::Write), 1);
        assert_eq!(idle_count(&path, PoolMode::ReadOnly), 1);

        let external = Connection::open(&path).unwrap();
        let newer = crate::migration_runner::apply_newer_migration(
            &test_fixture::observers(),
            &test_fixture::build(),
            &external,
            test_fixture::BREAKING_REWRITE,
        )
        .unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let other = tx.clone();
        let _unrelated = crate::watch_reader_floor(&dir.path().join("other.db"), move || {
            other.send(false).unwrap()
        });
        let guard = crate::watch_reader_floor(&dir.path().join("./loopflow.db"), move || {
            tx.send(true).unwrap()
        });
        for err in [
            write(false).unwrap_err(),
            read().unwrap_err(),
            write(true).unwrap_err(),
            read().unwrap_err(),
            validated_reader(&path, true, false).unwrap_err(),
            crate::sqlite::read_task_branches(&path).unwrap_err(),
        ] {
            assert!(rx.try_recv().unwrap());
            let message = err.to_string();
            assert!(
                message.contains(&newer) && message.contains("lf install"),
                "{message}"
            );
        }
        drop(guard);
        assert!(read().is_err());
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn plain_reads_do_not_authorize_pending_migrations() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("loopflow.db");
        let build = test_fixture::build();
        let conn = Connection::open(&path).unwrap();
        crate::migration_runner::apply_all_but_head(&test_fixture::observers(), &build, &conn)
            .unwrap();

        let head = crate::migration_runner::latest_known_version();
        for shared in [true, false] {
            drop(SqliteStore::open_read_only(&path, test_fixture::key).unwrap());
            for error in [
                validated_reader(&path, shared, false).unwrap_err(),
                open_writer(&path, shared, false, test_fixture::key).unwrap_err(),
            ] {
                assert!(error.to_string().contains(&head), "{error}");
            }
            assert!(crate::migration_runner::requires_migration_sqlite(&build, &conn).unwrap());
        }
        validated_reader(&path, false, true).unwrap();
        assert_eq!(
            crate::migration_runner::latest_version_sqlite(&build, &conn).unwrap(),
            head
        );
    }

    #[test]
    fn mid_transaction_and_escaped_conn_are_not_returned_to_pool() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("loopflow.db");

        let store = open_writer(&path, false, true, test_fixture::key).unwrap();
        // Leave connection mid-transaction before drop.
        store
            .conn
            .lock()
            .unwrap()
            .execute_batch("BEGIN DEFERRED")
            .unwrap();
        drop(store);
        assert_eq!(
            idle_count(&path, PoolMode::Write),
            0,
            "mid-transaction connection must be closed, not pooled"
        );

        let fresh = open_writer(&path, false, true, test_fixture::key).unwrap();
        assert!(fresh.conn.lock().unwrap().is_autocommit());
        // Escape a clone of `conn` past drop.
        let escaped = fresh.conn.clone();
        drop(fresh);
        assert_eq!(
            idle_count(&path, PoolMode::Write),
            0,
            "connection with escaped Arc clone must not be pooled"
        );
        drop(escaped);
    }

    #[cfg(unix)]
    #[test]
    fn inaccessible_database_bypasses_pool_and_fails_to_open() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("loopflow.db");

        let store = open_writer(&path, false, true, test_fixture::key).unwrap();
        drop(store);
        assert_eq!(idle_count(&path, PoolMode::Write), 1);

        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        let opened = open_writer(&path, false, true, test_fixture::key);
        let read_only = SqliteStore::open_read_only(&path, test_fixture::key);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();

        assert!(
            opened.is_err(),
            "chmod 000 database must not reuse a pooled write connection"
        );
        assert!(
            read_only.is_err(),
            "chmod 000 database must not reuse a pooled read-only connection"
        );
    }
}
