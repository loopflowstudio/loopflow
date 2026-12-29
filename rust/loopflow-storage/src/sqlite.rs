use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};

use crate::pool::{is_stamp_fresh, stamp_for, PoolKey, PoolMode, ValidatedStamp, Validation};
use crate::provider::Provider;
use crate::rows::{map_wave_row, now_unix};
use crate::token_crypto;
use crate::work::wave::{Wave, WaveLocator};
use crate::{
    CredentialState, ProviderAccount, ProviderAccountId, ProviderTokenReplacement, StoreError,
    StoreResult, WaveLocatorUpdate,
};
use loopflow_model::durable::TaskId;
use loopflow_model::id::{AgentSessionId, WaveId, WorkId, WorkSelector};

mod admission;
pub mod children;
pub mod ci_incidents;
pub mod command_answers;
pub mod creation;
pub mod desktop_shells;
pub mod durable;
mod graph_inventory;
pub mod linear_events;
mod linear_issue_state;

mod machine_records;
pub mod plan_carriers;
pub mod planning_order;
pub mod planning_scope_checks;
mod planning_sync;
pub mod planning_write;
pub mod pr_attributions;
mod pr_landings;
mod processes;
pub mod usage_rollups;
pub mod work_context;
pub mod work_detail;
mod work_local;
mod work_records;
pub mod work_review;
pub mod work_tree;
pub use processes::{ActiveFileOwners, PreviousAgentDisposition, SessionTransfer};
pub use work_records::{LegacyWaveImport, WorkSettings};
pub mod machine_state;
mod program_status;
#[cfg(test)]
mod project_content_tests;
pub mod provider_transitions;
mod rentals;
pub mod repositories;
pub mod retention;
mod revisions;
pub mod run_admission;
pub mod runs;
pub mod scope_defaults;
pub mod selections;
mod session_events;
pub mod session_idle;
pub mod session_recovery;
pub mod sessions;
mod turns;
pub use sessions::SessionCaller;
pub use turns::TranscriptTurn;
pub mod task_ownership;
pub mod workspaces;

pub mod steer_receipts;
mod steers;
mod task_comments;
pub use task_comments::TaskCommentThread;
mod task_content;
mod task_details;
mod task_retirement;
mod transport;
pub mod work_moves;
pub use task_retirement::{TaskRetirement, ViewerHold, WORKSPACE_GRACE};
pub mod task_pause;
mod task_state;
pub mod task_summaries;
pub mod task_work;
pub mod tracker_actions;
pub mod wave_definitions;
pub mod work_memories;

pub use graph_inventory::{entry_of, AgentLimitRecovery, GraphExecutionFacts, UnrunGraph};
pub use loopflow_model::revisions::{Revisions, StoreRevisions};
pub use session_events::{AnsweredTurn, CurrentConversation, TurnSpan};
pub use task_details::{GraphDetailInput, GraphDetailReader, TaskDetailFacts, TaskPlanLinks};
pub use task_work::{Auto, AutoState, OpenWork};

/// A fleet can legitimately queue longer than SQLite's common five-second
/// default while every process opens and records its first receipt. Durable
/// writes wait for that bounded local contention instead of dropping evidence.
pub const SQLITE_WRITE_BUSY_TIMEOUT: Duration = Duration::from_secs(15);

/// Bytes of write-ahead log kept on disk after a checkpoint resets it.
const WAL_SIZE_LIMIT_BYTES: i64 = 64 * 1024 * 1024;

/// Writers that skip the migration runner still need WAL. An open on an
/// existing WAL database can stay a read without taking the migration lock.
fn ensure_wal(conn: &Connection, path: &Path) -> StoreResult<()> {
    let mode: String = conn.pragma_query_value(None, "journal_mode", |row| row.get(0))?;
    if mode != "wal" {
        let _lock = super::migration_runner::migration_lock(path)?;
        let mode: String = conn.pragma_query_value(None, "journal_mode", |row| row.get(0))?;
        if mode != "wal" {
            conn.pragma_update(None, "journal_mode", "WAL")?;
        }
    }
    Ok(())
}

// rusqlite takes a function pointer, so keep explicit shorter budgets on
// SQLite's native timer. Only the standard writer budget uses this callback.
fn set_write_busy_timeout(conn: &Connection, busy: Duration) -> rusqlite::Result<()> {
    if busy == SQLITE_WRITE_BUSY_TIMEOUT {
        conn.busy_handler(Some(wait_for_writer))
    } else {
        conn.busy_timeout(busy)
    }
}

fn wait_for_writer(attempts: i32) -> bool {
    // SQLite calls synchronously on the thread running this statement. Each
    // lock event starts at attempt zero, even on a reused connection.
    thread_local! {
        static START: std::cell::Cell<Instant> = std::cell::Cell::new(Instant::now());
    }
    if attempts == 0 {
        START.set(Instant::now());
    }
    let elapsed = START.get().elapsed();
    let Some(remaining) = SQLITE_WRITE_BUSY_TIMEOUT.checked_sub(elapsed) else {
        return false;
    };
    // Desynchronize competing writers without sleeping through a short write.
    let ceiling = (400_u64 << attempts.min(6)).min(25_000);
    let jitter = u64::from(elapsed.subsec_nanos()) % (ceiling / 2);
    std::thread::sleep(Duration::from_micros(ceiling / 2 + jitter).min(remaining));
    true
}

fn configure_write_connection(conn: &mut Connection, busy: Duration) -> StoreResult<()> {
    conn.busy_timeout(busy)?;
    // A deferred transaction that reads, then writes after another process
    // committed, fails at once with SQLITE_BUSY_SNAPSHOT: the busy handler
    // never runs. Taking the write lock at BEGIN makes it wait instead.
    conn.set_transaction_behavior(TransactionBehavior::Immediate);
    conn.pragma_update(None, "foreign_keys", "ON")?;
    super::write_holds::watch_write_holds(conn)?;
    // A WAL file never shrinks by itself: one migration or burst leaves its
    // high-water mark on disk forever. Truncate it whenever a checkpoint resets it.
    conn.pragma_update(None, "journal_size_limit", WAL_SIZE_LIMIT_BYTES)?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct SqliteStore {
    #[cfg(feature = "test-support")]
    pub conn: Arc<Mutex<Connection>>,
    #[cfg(not(feature = "test-support"))]
    pub(crate) conn: Arc<Mutex<Connection>>,
    #[cfg(feature = "test-support")]
    pub token_key: token_crypto::TokenKeySource,
    #[cfg(not(feature = "test-support"))]
    pub(crate) token_key: token_crypto::TokenKeySource,
    /// Shared readers and writer for the history beside this store.
    #[cfg(feature = "test-support")]
    pub history: Arc<crate::history::HistoryFile>,
    #[cfg(not(feature = "test-support"))]
    pub(crate) history: Arc<crate::history::HistoryFile>,
    /// Pool return handle; declared after `conn` so `self.conn` drops before
    /// `PoolLease::drop` calls `Arc::try_unwrap`.
    lease: Option<Arc<crate::pool::PoolLease>>,
}

fn wave_rows_in(
    conn: &Connection,
    repo: Option<&str>,
    leaf: Option<&str>,
    path: Option<&str>,
    parent: Option<&WaveId>,
) -> StoreResult<Vec<Wave>> {
    let scope = if repo.is_some() {
        "r.repo=?3"
    } else {
        "?3 IS NULL"
    };
    let name = if leaf.is_some() {
        "lower(w.short_name)=lower(?1)"
    } else {
        "?1 IS NULL"
    };
    let children = if parent.is_some() {
        "w.parent_task_id=?4"
    } else {
        "?4 IS NULL"
    };
    let order = match (leaf, parent) {
        (Some(_), _) => "a.repo,a.slug,w.id",
        (_, Some(_)) => "w.created_at ASC,w.id",
        _ => "w.created_at DESC,w.id",
    };
    let sql = format!(
        "WITH RECURSIVE addresses(id,repo,parent,slug) AS (
            SELECT w.id,r.repo,w.parent_task_id,w.short_name
            FROM repository_plans r CROSS JOIN tasks w ON w.repository_id=r.id
            WHERE w.short_name IS NOT NULL AND w.abandoned_at IS NULL
              AND w.planning_completed_at IS NULL
              AND EXISTS(SELECT 1 FROM waves legacy WHERE legacy.id=w.id AND legacy.retired_at IS NULL)
              AND {name} AND {scope} AND {children}
            UNION ALL
            SELECT a.id,a.repo,w.parent_task_id,CASE
                WHEN w.short_name IS NOT NULL THEN w.short_name || '/' || a.slug
                ELSE a.slug END
            FROM addresses a CROSS JOIN tasks w ON w.id=a.parent
        )
        SELECT w.id,w.short_name,a.repo,w.created_at,
               parent.id,previous.promoted_at,w.abandoned_at,replacement.id,w.abandon_reason,a.slug
        FROM addresses a CROSS JOIN tasks w ON w.id=a.id
        JOIN waves previous ON previous.id=w.id
        LEFT JOIN waves parent ON parent.id=w.parent_task_id
        LEFT JOIN waves replacement ON replacement.id=w.superseded_by_id
        WHERE a.parent IS NULL AND (?2 IS NULL OR lower(a.slug)=lower(?2))
        ORDER BY {order}"
    );
    let mut query = conn.prepare_cached(&sql)?;
    let rows = query.query_map(params![leaf, path, repo, parent], |row| {
        Ok(map_wave_row(row))
    })?;
    rows.map(|wave| wave?).collect()
}

impl SqliteStore {
    /// The database backing this connection; in-memory connections have no path.
    pub fn path(&self) -> Option<PathBuf> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.path()
            .filter(|path| !path.is_empty())
            .map(PathBuf::from)
    }

    /// Refresh `sqlite_stat1` for tables whose size changed enough to move a
    /// plan, in the store and in `history.db`. Bounded by `analysis_limit`,
    /// it holds the write lock under a second on a store of 770 MB. The
    /// Machine server runs it at start and about once a day; nothing else
    /// does. A history that cannot be measured is a gap.
    pub fn refresh_statistics(&self) -> StoreResult<()> {
        const OPTIMIZE: &str = "PRAGMA analysis_limit=400; PRAGMA main.optimize=0x10002;";
        self.conn
            .lock()
            .expect("store mutex poisoned")
            .execute_batch(OPTIMIZE)?;
        let _ = self
            .history
            .maintain("statistics", |tx| Ok(tx.execute_batch(OPTIMIZE)?));
        Ok(())
    }

    pub fn home_dir(&self) -> StoreResult<PathBuf> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        home_dir_in(&conn)
    }

    /// A store over a fixture's own connection, with its history attached as
    /// an opened store's is.
    #[cfg(any(test, feature = "test-support"))]
    pub fn from_fixture_connection(
        conn: Connection,
        token_key: token_crypto::TokenKeySource,
    ) -> Self {
        let path = conn
            .path()
            .filter(|path| !path.is_empty())
            .map(PathBuf::from);
        match &path {
            Some(path) => crate::history::attach(&conn, path),
            None => crate::history::attach_empty(&conn),
        }
        Self::with_history(conn, token_key, path.as_deref())
    }

    /// A store over `conn`, whose history lives beside `path` and is already
    /// attached.
    fn with_history(
        conn: Connection,
        token_key: token_crypto::TokenKeySource,
        path: Option<&Path>,
    ) -> Self {
        Self {
            conn: Arc::new(Mutex::new(conn)),
            token_key,
            history: crate::history::HistoryFile::beside(path),
            lease: None,
        }
    }

    fn with_pooled(
        conn: Connection,
        token_key: token_crypto::TokenKeySource,
        history: Arc<crate::history::HistoryFile>,
        key: Option<PoolKey>,
        validated: Option<ValidatedStamp>,
        busy: Option<Duration>,
    ) -> Self {
        let conn = Arc::new(Mutex::new(conn));
        let lease = key.map(|key| {
            Arc::new(crate::pool::PoolLease::new(
                key,
                conn.clone(),
                history.clone(),
                validated,
                busy,
            ))
        });
        Self {
            conn,
            token_key,
            history,
            lease,
        }
    }

    fn history_conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        crate::history::catch_up(&conn);
        conn
    }

    /// Run `write` on this store's `history.db`, never under the store's write
    /// lock. A failure is a recording gap for `what`, and `None`.
    pub(crate) fn write_history<T>(
        &self,
        what: &str,
        write: impl FnOnce(&rusqlite::Transaction<'_>) -> StoreResult<T>,
    ) -> Option<T> {
        let value = self.history.write(what, write)?;
        // Never block recording on a busy reader. Its next read catches up.
        if let Ok(conn) = self.conn.try_lock() {
            crate::history::catch_up(&conn);
        }
        Some(value)
    }

    /// Run `sql` on this store's history file, with the store attached as
    /// `store`, for fixtures that seed history and turn rows directly.
    #[cfg(any(test, feature = "test-support"))]
    pub fn execute_history(&self, sql: &str, params: impl rusqlite::Params) -> StoreResult<usize> {
        self.write_history("fixture", |tx| Ok(tx.execute(sql, params)?))
            .ok_or_else(|| StoreError::InvalidData("fixture history write failed".into()))
    }

    /// Append `rows` to Session history in one transaction, after the state
    /// they describe has committed; a failure is a recording gap.
    pub(crate) fn append_history(&self, what: &str, rows: &[crate::history::Row]) {
        if rows.is_empty() {
            return;
        }
        self.write_history(what, |tx| {
            for row in rows {
                crate::history::append_in(tx, row)?;
            }
            Ok(())
        });
    }
}

// SQLite mode=ro still creates WAL sidecars on a checkpointed database.
// Scope immutable reads to the synchronous preview. Never pool those readers
// or use them to authorize a deletion.
thread_local! {
    static DISK_PREVIEW: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub fn with_disk_preview<T>(read: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            DISK_PREVIEW.set(self.0);
        }
    }
    let _restore = Restore(DISK_PREVIEW.replace(true));
    read()
}

fn preview_path(path: &Path) -> StoreResult<PathBuf> {
    let sidecar = |suffix: &str| {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        PathBuf::from(name)
            .try_exists()
            .map_err(|e| StoreError::InvalidData(e.to_string()))
    };
    if sidecar("-wal")? {
        if !sidecar("-shm")? {
            return Err(StoreError::InvalidData(format!(
                "{} has a WAL without a shared index",
                path.display()
            )));
        }
        return Ok(path.to_owned());
    }
    Ok(format!("{}&immutable=1", crate::history::read_only_uri(path)).into())
}

pub(crate) fn read_connection(path: &Path) -> StoreResult<Connection> {
    let preview = DISK_PREVIEW.get().then(|| preview_path(path)).transpose()?;
    let conn = Connection::open_with_flags(
        preview.as_deref().unwrap_or(path),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
            | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX
            | rusqlite::OpenFlags::SQLITE_OPEN_URI,
    )?;
    conn.set_prepared_statement_cache_capacity(crate::pool::STATEMENT_CACHE_CAPACITY);
    crate::instrumentation::record_connection_open();
    crate::instrumentation::observe_sqlite(&conn);
    conn.execute_batch("PRAGMA query_only = ON; PRAGMA busy_timeout = 5000;")?;
    Ok(conn)
}

pub(crate) fn validate_plain_reader(
    conn: &Connection,
    validated: &mut Option<ValidatedStamp>,
) -> StoreResult<()> {
    if !validated
        .as_mut()
        .is_some_and(|stamp| is_stamp_fresh(conn, stamp, Validation::ReaderFloor))
    {
        let stamp = stamp_for(conn, Validation::ReaderFloor);
        super::migration_runner::check_reader_floor(conn)?;
        *validated = stamp;
    }
    Ok(())
}

fn validate_frontier(
    path: &Path,
    shared: bool,
    build: &super::migration_runner::MigrationBuild,
    conn: &Connection,
) -> StoreResult<()> {
    let path = path.display();
    let message = match super::migration_runner::validate_sqlite_schema(build, conn) {
        Ok(None) => return Ok(()),
        Ok(Some(pending)) if !shared => format!(
            "{path} needs migration {} before read-only verification",
            pending.version
        ),
        Ok(Some(pending)) if pending.merged => format!(
            "shared store {path} does not have migration {} yet; run `lf install` to \
             finish installing this build",
            pending.version
        ),
        Ok(Some(pending)) => format!(
            "shared store {path} does not have this build's unmerged migration {}; \
             run this build with a private LF_HOME",
            pending.version
        ),
        Err(error @ StoreError::ReaderFloorUnmet { .. }) => return Err(error),
        Err(error) if shared => return Err(error),
        Err(error) => format!(
            "{error}\nDatabase: {path}\nA private LF_HOME is disposable: start a fresh one; \
             lf will not repair it."
        ),
    };
    Err(StoreError::InvalidData(message))
}

fn check_identity(key: Option<&PoolKey>) -> StoreResult<()> {
    if key.is_some_and(|key| !key.still_current()) {
        return Err(StoreError::InvalidData(
            "database changed during open".into(),
        ));
    }
    Ok(())
}

fn require_existing_database(path: &Path, may_apply_migrations: bool) -> StoreResult<bool> {
    let existing = std::fs::metadata(path).is_ok_and(|metadata| metadata.len() > 0);
    if !may_apply_migrations && !existing {
        return Err(StoreError::InvalidData(format!(
            "shared store {} is not initialized and an ordinary lf may not create it; \
             install lf with `lf self install`",
            path.display()
        )));
    }
    Ok(existing)
}

fn home_dir_in(conn: &Connection) -> StoreResult<PathBuf> {
    conn.path()
        .and_then(|path| Path::new(path).parent())
        .map(Path::to_path_buf)
        .ok_or_else(|| StoreError::InvalidData("store has no owning Machine path".into()))
}

/// A Task's checkout on this Machine, usable without project metadata.
#[derive(Debug, Clone)]
pub struct TaskCheckout {
    pub task_id: TaskId,
    pub issue_identifier: String,
    pub worktree: PathBuf,
}

/// Stable identity fields for observation, independent of execution schema.
#[derive(Debug)]
pub struct WorkIdentity {
    pub work: WorkId,
    pub parent: Option<WorkId>,
    pub kind: &'static str,
    pub subject: String,
    pub external_id: Option<String>,
}

pub fn read_nonterminal_task_worktrees(path: &Path) -> StoreResult<Vec<PathBuf>> {
    Ok(read_task_worktree_ownership(path)?
        .into_iter()
        .filter(|owner| owner.unfinished)
        .map(|owner| owner.path)
        .collect())
}

#[derive(Debug)]
pub struct TaskWorktreeOwnership {
    pub task: String,
    pub path: PathBuf,
    pub completed: bool,
    pub unfinished: bool,
}

/// Copy only into a fresh fixture; reopening must retain its writes and schema.
#[cfg(any(test, feature = "test-support"))]
fn copy_test_store(path: &Path) -> StoreResult<()> {
    crate::test_database::copy(path)
        .map_err(|error| StoreError::InvalidData(format!("copy test store: {error}")))
}

/// Open a registry read-only without migrating it.
fn open_unmigrated(path: &Path) -> StoreResult<Connection> {
    let conn = read_connection(path)?;
    super::migration_runner::check_reader_floor(&conn)?;
    Ok(conn)
}

/// Every branch a Task names, on its checkout or any of its PRs, and whether
/// that Task is still open.
pub fn read_task_branches(path: &Path) -> StoreResult<Vec<(String, bool)>> {
    let mut conn = open_unmigrated(path)?;
    let conn = conn.savepoint()?;
    let (checkouts, prs) = if has_workspaces(&conn)? {
        ("SELECT work_id AS task_id, branch FROM workspaces WHERE ended_at IS NULL AND work_id IS NOT NULL", "pull_requests")
    } else {
        ("SELECT task_id, branch FROM task_checkouts", "task_prs")
    };
    let mut statement = conn.prepare(&format!(
        "SELECT b.branch,({open}) FROM tasks t JOIN \
         ({checkouts} UNION SELECT task_id, branch FROM {prs}) b \
         ON b.task_id=t.id",
        open = unmigrated_task_open(&conn)?,
    ))?;
    let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    rows.map(|row| row.map_err(StoreError::from)).collect()
}

/// This Machine's Task checkouts, read from a registry without migrating it.
pub fn read_task_worktree_ownership(path: &Path) -> StoreResult<Vec<TaskWorktreeOwnership>> {
    let mut conn = open_unmigrated(path)?;
    let conn = conn.savepoint()?;
    task_worktree_ownership_in(&conn)
}

fn task_worktree_ownership_in(conn: &Connection) -> StoreResult<Vec<TaskWorktreeOwnership>> {
    let checkouts = if has_workspaces(conn)? {
        "SELECT work_id AS task_id,path FROM workspaces WHERE ended_at IS NULL AND work_id IS NOT NULL"
    } else {
        "SELECT task_id,worktree AS path FROM task_checkouts"
    };
    let query = format!(
        "SELECT t.id,c.path,t.abandoned_at IS NULL AND NOT ({open}),({open})
         FROM ({checkouts}) c JOIN tasks t ON t.id=c.task_id",
        open = unmigrated_task_open(conn)?,
    );
    let mut statement = conn.prepare(&query)?;
    let rows = statement.query_map([], |row| {
        Ok(TaskWorktreeOwnership {
            task: row.get(0)?,
            path: PathBuf::from(row.get::<_, String>(1)?),
            completed: row.get(2)?,
            unfinished: row.get(3)?,
        })
    })?;
    rows.map(|row| row.map_err(StoreError::from)).collect()
}

impl SqliteStore {
    /// Checkout labels and whether their Work is unfinished, on either schema.
    pub fn prune_checkouts(&self) -> StoreResult<Vec<(TaskCheckout, bool)>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        task_worktree_ownership_in(&snapshot)?
            .into_iter()
            .map(|owner| {
                let task_id = TaskId::from_raw(owner.task);
                let issue_identifier =
                    children::short_task_id(&snapshot, &task_id)?.ok_or(StoreError::NotFound)?;
                Ok((
                    TaskCheckout {
                        task_id,
                        issue_identifier,
                        worktree: owner.path,
                    },
                    owner.unfinished,
                ))
            })
            .collect()
    }
}

fn has_workspaces(conn: &Connection) -> StoreResult<bool> {
    Ok(conn
        .prepare("SELECT 1 FROM sqlite_schema WHERE type='table' AND name='workspaces'")?
        .exists([])?)
}

fn unmigrated_task_open(conn: &Connection) -> StoreResult<String> {
    let unified = conn
        .prepare("SELECT 1 FROM pragma_table_info('tasks') WHERE name='short_name'")?
        .exists([])?;
    Ok(if unified {
        durable::task_open_sql("t")
    } else {
        "(t.abandoned_at IS NULL AND t.planning_state IS NOT 'completed')".into()
    })
}

fn migrate_plaintext_provider_tokens(
    conn: &mut Connection,
    token_key: token_crypto::TokenKeySource,
) -> StoreResult<()> {
    let mut scan = conn.prepare(
        "SELECT provider, access_token, refresh_token
         FROM provider_tokens
         WHERE encrypted = 0",
    )?;
    let rows = scan.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, Option<String>>(2)?,
        ))
    })?;

    let mut pending = Vec::new();
    for row in rows {
        pending.push(row?);
    }
    drop(scan);

    if pending.is_empty() {
        return Ok(());
    }

    let tx = conn.transaction()?;
    for (provider, access_token, refresh_token) in pending {
        let encrypted_access =
            token_crypto::encrypt_token(&access_token, token_key).map_err(|error| {
                StoreError::InvalidData(format!(
                    "failed to encrypt existing access token for provider '{provider}': {error}"
                ))
            })?;
        let encrypted_refresh = token_crypto::encrypt_optional(refresh_token.as_deref(), token_key)
            .map_err(|error| {
                StoreError::InvalidData(format!(
                    "failed to encrypt existing refresh token for provider '{provider}': {error}"
                ))
            })?;
        tx.execute(
            "UPDATE provider_tokens
             SET access_token = ?1,
                 refresh_token = ?2,
                 encrypted = 1
             WHERE provider = ?3",
            params![encrypted_access, encrypted_refresh, provider],
        )?;
    }
    tx.commit()?;
    Ok(())
}

type TokenRow = (
    String,
    String,
    Option<String>,
    Option<String>,
    Option<i64>,
    Option<String>,
    i64,
    String,
    bool,
);

fn read_token_row(row: &rusqlite::Row) -> rusqlite::Result<TokenRow> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
        row.get(8)?,
    ))
}

fn decrypt_token_row(
    row: TokenRow,
    token_key: token_crypto::TokenKeySource,
) -> StoreResult<super::ProviderToken> {
    let (
        provider,
        access_token,
        refresh_token,
        oauth_client_id,
        expires_at,
        login,
        updated_at,
        ct,
        encrypted,
    ) = row;
    let access_token = token_crypto::decrypt_if_needed(&access_token, encrypted, token_key)
        .map_err(StoreError::ProviderTokenRead)?;
    let refresh_token = refresh_token
        .as_deref()
        .map(|token| token_crypto::decrypt_if_needed(token, encrypted, token_key))
        .transpose()
        .map_err(StoreError::ProviderTokenRead)?;
    Ok(super::ProviderToken {
        provider,
        access_token,
        refresh_token,
        oauth_client_id,
        expires_at,
        login,
        updated_at,
        credential_type: super::CredentialType::from_db(&ct),
    })
}

const PROVIDER_ACCOUNT_COLUMNS: &str = "provider, account_id, home, credential_state,
    utilization_percent, cooldown_until, cooldown_reason, last_selected_at,
    created_at, updated_at, observed_email, observed_subject, observed_plan, observed_credential_digest";

fn read_provider_account(row: &rusqlite::Row) -> StoreResult<ProviderAccount> {
    Ok(ProviderAccount {
        provider: row.get(0)?,
        account_id: ProviderAccountId::parse(&row.get::<_, String>(1)?)
            .map_err(StoreError::InvalidData)?,
        home: row.get::<_, Option<String>>(2)?.map(PathBuf::from),
        credential_state: CredentialState::from_db(&row.get::<_, String>(3)?)
            .map_err(StoreError::InvalidData)?,
        utilization_percent: row.get(4)?,
        cooldown_until: row.get(5)?,
        cooldown_reason: row.get(6)?,
        last_selected_at: row.get(7)?,
        created_at: row.get(8)?,
        updated_at: row.get(9)?,
        observed_email: row.get(10)?,
        observed_subject: row.get(11)?,
        observed_plan: row.get(12)?,
        observed_credential_digest: row.get(13)?,
        // Historical labels are applied from one configuration read per operation.
        login_email: None,
    })
}

impl SqliteStore {
    /// Check a live connection before interrupting a provider that will need to reopen it.
    pub fn check_reader_floor(&self) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        super::migration_runner::check_reader_floor(&conn)
    }

    /// Revalidate a connection after a child executable may have upgraded it.
    pub fn validate_current_schema(
        &self,
        build: &super::migration_runner::MigrationBuild,
    ) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        // This checks compatibility only. Leave the checkout stamp alone so a
        // changed ledger still gets the full frontier check on the next open.
        super::migration_runner::validate_sqlite_schema(build, &conn)?;
        Ok(())
    }

    /// Open a hermetic, fully-migrated store at `path`: this build's whole
    /// migration catalog, reading **no**
    /// process- or machine-global state — no `LF_HOME`, no install selection, no
    /// shared `~/.lf` identity, no frontier authority. Tests use this so their
    /// schema is deterministic under parallel execution; the application
    /// opener resolves real install/frontier authority and is what
    /// races when tests mutate ambient env concurrently.
    pub fn open_ephemeral_prepared(
        path: &Path,
        build: &super::migration_runner::MigrationBuild,
        observers: &super::migration_runner::MigrationObservers<'_>,
        token_key: token_crypto::TokenKeySource,
    ) -> StoreResult<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| {
                StoreError::InvalidData(format!("failed to create db dir: {error}"))
            })?;
        }
        #[cfg(any(test, feature = "test-support"))]
        copy_test_store(path)?;
        let mut conn = Connection::open(path)?;
        conn.set_prepared_statement_cache_capacity(crate::pool::STATEMENT_CACHE_CAPACITY);
        crate::instrumentation::record_connection_open();
        crate::instrumentation::observe_sqlite(&conn);
        configure_write_connection(&mut conn, SQLITE_WRITE_BUSY_TIMEOUT)?;
        ensure_wal(&conn, path)?;
        super::migration_runner::apply_sqlite(build, &conn, observers)?;
        #[cfg(test)]
        crate::leaving_guard::install(&conn);
        crate::history::attach(&conn, path);
        Ok(Self::with_history(conn, token_key, Some(path)))
    }

    /// Open with the application's selected frontier authority and upgrade observations.
    pub fn open_prepared(
        path: &Path,
        shared_database: bool,
        may_apply_migrations: bool,
        busy: Duration,
        build: &super::migration_runner::MigrationBuild,
        observers: &super::migration_runner::MigrationObservers<'_>,
        token_key: token_crypto::TokenKeySource,
    ) -> StoreResult<Self> {
        let existing_database = require_existing_database(path, may_apply_migrations)?;

        let mut key = existing_database
            .then(|| PoolKey::for_path(path, PoolMode::Write))
            .flatten();
        let promotion = shared_database && may_apply_migrations;
        let (mut conn, history, fresh_conn) =
            if let Some(mut pooled) = key.as_ref().and_then(crate::pool::take) {
                crate::instrumentation::rearm_sqlite(&pooled.conn);
                if pooled.busy != Some(busy) {
                    set_write_busy_timeout(&pooled.conn, busy)?;
                }
                if !promotion
                    && pooled.validated.as_mut().is_some_and(|stamp| {
                        (!may_apply_migrations || stamp.tokens_migrated)
                            && is_stamp_fresh(&pooled.conn, stamp, Validation::Current)
                    })
                {
                    return Ok(Self::with_pooled(
                        pooled.conn,
                        token_key,
                        pooled.history,
                        key,
                        pooled.validated,
                        Some(busy),
                    ));
                }
                (pooled.conn, pooled.history, false)
            } else {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).map_err(|err| {
                        StoreError::InvalidData(format!("failed to create db dir: {err}"))
                    })?;
                }
                #[cfg(test)]
                if !existing_database {
                    copy_test_store(path)?;
                }
                let mut conn = Connection::open(path)?;
                conn.set_prepared_statement_cache_capacity(crate::pool::STATEMENT_CACHE_CAPACITY);
                crate::instrumentation::record_connection_open();
                crate::instrumentation::observe_sqlite(&conn);
                configure_write_connection(&mut conn, busy)?;
                if key.is_none() {
                    key = PoolKey::for_path(path, PoolMode::Write);
                }
                check_identity(key.as_ref())?;
                (conn, crate::history::HistoryFile::beside(Some(path)), true)
            };

        let stamp = {
            let uncached = Mutex::new(None);
            let mut frontier = key
                .as_ref()
                .map_or(&uncached, |key| &key.frontier)
                .lock()
                .expect("store validation mutex poisoned");
            let mut stamp = stamp_for(&conn, Validation::Current);
            let cached = !promotion && stamp.as_mut().is_some_and(|stamp| stamp.reuse(*frontier));
            if !cached {
                *frontier = None;
                if may_apply_migrations {
                    // This also serializes first opens across processes.
                    super::migration_runner::apply_sqlite_with_backup(
                        build, &conn, path, observers,
                    )?;
                    stamp = stamp_for(&conn, Validation::Current);
                }
                validate_frontier(path, shared_database, build, &conn)?;
            }
            // Migration installs its own timeout. A new handle also starts with
            // SQLite's native timer until it joins the pool.
            if fresh_conn || (!cached && may_apply_migrations) {
                if key.is_some() {
                    set_write_busy_timeout(&conn, busy)?;
                } else {
                    conn.busy_timeout(busy)?;
                }
            }
            if fresh_conn && (cached || !may_apply_migrations) {
                ensure_wal(&conn, path)?;
            }
            if may_apply_migrations && !stamp.as_ref().is_some_and(|stamp| stamp.tokens_migrated) {
                migrate_plaintext_provider_tokens(&mut conn, token_key)?;
                if let Some(stamp) = &mut stamp {
                    stamp.tokens_migrated = true;
                }
            }
            *frontier = stamp.as_ref().and_then(ValidatedStamp::frontier);
            stamp
        };
        if fresh_conn {
            crate::history::attach(&conn, path);
        }
        Ok(Self::with_pooled(
            conn,
            token_key,
            history,
            key,
            stamp,
            Some(busy),
        ))
    }

    /// Open without schema or token writes: readers use this when a source
    /// build may be older or newer than the Machine's database.
    pub fn open_read_only(
        path: &Path,
        token_key: token_crypto::TokenKeySource,
    ) -> StoreResult<Self> {
        Self::open_reader(path, token_key, |conn, validated, _| {
            validate_plain_reader(conn, validated)
        })
    }

    fn open_reader(
        path: &Path,
        token_key: token_crypto::TokenKeySource,
        validate: impl FnOnce(
            &Connection,
            &mut Option<ValidatedStamp>,
            Option<&PoolKey>,
        ) -> StoreResult<()>,
    ) -> StoreResult<Self> {
        let key = (!DISK_PREVIEW.get())
            .then(|| PoolKey::for_path(path, PoolMode::ReadOnly))
            .flatten();
        let (conn, history, mut validated) = match key.as_ref().and_then(crate::pool::take) {
            Some(pooled) => {
                crate::instrumentation::rearm_sqlite(&pooled.conn);
                (pooled.conn, Some(pooled.history), pooled.validated)
            }
            None => {
                let conn = read_connection(path)?;
                check_identity(key.as_ref())?;
                (conn, None, None)
            }
        };
        validate(&conn, &mut validated, key.as_ref())?;
        let history = history.unwrap_or_else(|| {
            // Disk accounting reads history separately and needs no attachment.
            if !DISK_PREVIEW.get() {
                crate::history::attach(&conn, path);
            }
            crate::history::HistoryFile::beside(Some(path))
        });
        Ok(Self::with_pooled(
            conn, token_key, history, key, validated, None,
        ))
    }

    /// Open for reading only with the same schema and frontier checks as
    /// [`Self::open_prepared`], without opening a separate write connection on
    /// an already-migrated store.
    pub fn open_read_only_validated(
        path: &Path,
        shared_database: bool,
        may_apply_migrations: bool,
        build: &super::migration_runner::MigrationBuild,
        observers: &super::migration_runner::MigrationObservers<'_>,
        token_key: token_crypto::TokenKeySource,
    ) -> StoreResult<Self> {
        let migrate = || {
            Self::open_prepared(
                path,
                shared_database,
                may_apply_migrations,
                SQLITE_WRITE_BUSY_TIMEOUT,
                build,
                observers,
                token_key,
            )
            .map(drop)
        };
        if !require_existing_database(path, may_apply_migrations)? {
            migrate()?;
        }
        Self::open_reader(path, token_key, |conn, validated, key| {
            if validated
                .as_mut()
                .is_some_and(|stamp| is_stamp_fresh(conn, stamp, Validation::Current))
            {
                return Ok(());
            }
            let uncached = Mutex::new(None);
            let gate = key.map_or(&uncached, |key| &key.frontier);
            let mut can_migrate = may_apply_migrations;
            loop {
                let mut frontier = gate.lock().expect("store validation mutex poisoned");
                let mut stamp = stamp_for(conn, Validation::Current);
                if !stamp.as_mut().is_some_and(|stamp| stamp.reuse(*frontier)) {
                    *frontier = None;
                    if can_migrate
                        && super::migration_runner::requires_migration_sqlite(build, conn)?
                    {
                        // The writer takes this same gate. Check the new snapshot on return.
                        drop(frontier);
                        migrate()?;
                        check_identity(key)?;
                        can_migrate = false;
                        continue;
                    }
                    validate_frontier(path, shared_database, build, conn)?;
                    *frontier = stamp.as_ref().and_then(ValidatedStamp::frontier);
                }
                *validated = stamp;
                return Ok(());
            }
        })
    }

    pub fn work_identities(&self) -> StoreResult<Vec<WorkIdentity>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let conn = conn.savepoint()?;
        let mut statement = conn.prepare(
            "SELECT 0 AS kind, id, NULL AS parent, slug, NULL AS external_id FROM wave_addresses
             UNION ALL
             SELECT 1, id, wave_id, project_slug, external_project_id FROM projects
             UNION ALL
             SELECT 2, id, project_id, NULL, external_issue_id FROM tasks
             WHERE id<>repository_id AND short_name IS NULL
             ORDER BY kind",
        )?;
        let identifiers = children::TaskIdentifiers::read(&conn)?;
        let rows = statement.query_and_then([], |row| {
            let work: WorkId = row.get(1)?;
            let (kind, subject) = match row.get::<_, u8>(0)? {
                0 => ("wave", row.get(3)?),
                1 => ("project", row.get(3)?),
                2 => (
                    "task",
                    identifiers
                        .short(&TaskId::from_raw(work.as_str()))
                        .ok_or(StoreError::NotFound)?,
                ),
                _ => unreachable!("identity query selects only Wave, Project, and Task"),
            };
            Ok(WorkIdentity {
                work,
                parent: row.get(2)?,
                kind,
                subject,
                external_id: row.get(4)?,
            })
        })?;
        rows.collect()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn apply_migration_for_test(&self, name: &str) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        if crate::migration_runner::migration_is_applied(&conn, name)? {
            return Ok(());
        }
        conn.execute_batch(&crate::migration_runner::migration_sql_for_test(name))?;
        Ok(())
    }

    pub fn upsert_wave_prepared(
        &self,
        wave: &Wave,
        registration: Option<(
            &repositories::RepositoryRegistration,
            &loopflow_model::durable::RepositoryId,
        )>,
    ) -> StoreResult<bool> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some((inputs, id)) = registration {
            if !repositories::register_in(&tx, wave.repo(), inputs, id, false)? {
                return Ok(false);
            }
        }
        let created_at = wave
            .created_at()
            .map(|dt| dt.unix_timestamp())
            .unwrap_or_else(now_unix);

        validate_wave_parent(&tx, wave.name(), wave.repo(), wave.parent_wave_id())?;
        let parent: Option<Option<String>> = tx
            .query_row(
                "SELECT NULLIF(parent_task_id,repository_id) FROM tasks
                 WHERE id=?1 AND short_name IS NOT NULL",
                [wave.id()],
                |r| r.get(0),
            )
            .optional()?;
        let saved = parent.is_some();
        let edits = if saved {
            vec![loopflow_model::plan::WorkValue::WaveParent(
                parent
                    .flatten()
                    .or_else(|| wave.parent_wave_id().map(ToString::to_string)),
            )]
        } else {
            vec![
                loopflow_model::plan::WorkValue::WaveName(wave.name().into()),
                loopflow_model::plan::WorkValue::WaveParent(
                    wave.parent_wave_id().map(ToString::to_string),
                ),
                loopflow_model::plan::WorkValue::WaveRetired(
                    wave.retired_at().map(|at| at.unix_timestamp()),
                ),
            ]
        };
        planning_write::create(
            &tx,
            wave.repo(),
            &crate::work::edit::WorkEdit::for_target(wave.id().as_str(), &edits),
            crate::sqlite::planning_write::WriteOrigin::Local,
        )?;
        if !saved && wave.retired_at().is_none() {
            // A Wave is made with its one Project.
            children::wave_project_in(&tx, wave.id())?;
        }
        if !saved {
            tx.execute(
                "UPDATE tasks SET created_at=?2,superseded_by_id=?3,abandon_reason=?4 WHERE id=?1",
                params![
                    wave.id(),
                    created_at,
                    wave.superseded_by_wave_id(),
                    wave.retirement_reason()
                ],
            )?;
            planning_write::save_released_wave(&tx, wave.id().as_str())?;
        }
        tx.execute(
            "UPDATE waves SET promoted_at=COALESCE(promoted_at,?2) WHERE id=?1",
            params![wave.id(), wave.promoted_at().map(|at| at.unix_timestamp())],
        )?;
        tx.commit()?;
        Ok(true)
    }
}

fn validate_wave_parent(
    conn: &Connection,
    name: &str,
    repo: &str,
    parent: Option<&WaveId>,
) -> StoreResult<()> {
    crate::work::edit::validate_work_name(name)?;
    if let Some(parent) = parent {
        let parent_repo: String = conn.query_row(
            "SELECT repo FROM waves WHERE id=?1 AND retired_at IS NULL",
            params![parent],
            |row| row.get(0),
        )?;
        if parent_repo != repo {
            return Err(StoreError::InvalidData(
                "Wave directory parent belongs to another repository".into(),
            ));
        }
    }
    Ok(())
}

impl SqliteStore {
    pub fn health_check(&self) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.query_row("SELECT 1", [], |_| Ok(()))?;
        super::migration_runner::validate_persisted_json(&conn)
    }

    pub fn schema_version(
        &self,
        build: &super::migration_runner::MigrationBuild,
    ) -> StoreResult<String> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        super::migration_runner::latest_version_sqlite(build, &conn)
    }

    pub fn applied_schema_version(&self) -> StoreResult<Option<String>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        super::migration_runner::latest_applied_version_sqlite(&conn)
    }

    // -- Provider tokens -------------------------------------------------------

    pub fn provider_auth_snapshot(
        &self,
        provider: Provider,
    ) -> StoreResult<Option<crate::provider::ProviderAuthSnapshot>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.query_row(
            "SELECT login, expires_at, credential_type FROM provider_tokens WHERE provider = ?1",
            [provider.as_str()],
            |row| {
                let login: Option<String> = row.get(0)?;
                let expires_at: Option<i64> = row.get(1)?;
                let credential_type: String = row.get(2)?;
                Ok((login, expires_at, credential_type))
            },
        )
        .optional()?
        .map(|(login, expires_at, credential_type)| {
            Ok(crate::provider::ProviderAuthSnapshot {
                provider,
                status: if expires_at.is_some_and(|expiry| expiry <= now_unix()) {
                    crate::provider::AuthStatus::Expired
                } else {
                    crate::provider::AuthStatus::Active { login }
                },
                expires_at,
                next_refresh_at: None,
                credential_type: Some(super::CredentialType::from_db(&credential_type)),
            })
        })
        .transpose()
    }

    pub fn get_provider_token(&self, provider: &str) -> StoreResult<Option<super::ProviderToken>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut stmt = conn.prepare(
            "SELECT provider, access_token, refresh_token, oauth_client_id, expires_at, login, updated_at, credential_type, encrypted
             FROM provider_tokens WHERE provider = ?1",
        )?;
        let row = stmt
            .query_row(params![provider], read_token_row)
            .optional()?;

        row.map(|row| decrypt_token_row(row, self.token_key))
            .transpose()
    }

    pub fn upsert_provider_token(&self, token: &super::ProviderToken) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let encrypted_access = token_crypto::encrypt_token(&token.access_token, self.token_key)
            .map_err(|error| {
                StoreError::InvalidData(format!(
                    "failed to encrypt access token for provider '{}': {error}",
                    token.provider
                ))
            })?;
        let encrypted_refresh =
            token_crypto::encrypt_optional(token.refresh_token.as_deref(), self.token_key)
                .map_err(|error| {
                    StoreError::InvalidData(format!(
                        "failed to encrypt refresh token for provider '{}': {error}",
                        token.provider
                    ))
                })?;
        conn.execute(
            "INSERT INTO provider_tokens (provider, access_token, refresh_token, oauth_client_id, expires_at, login, updated_at, credential_type, encrypted)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1)
             ON CONFLICT(provider) DO UPDATE SET
                access_token = excluded.access_token,
                refresh_token = excluded.refresh_token,
                oauth_client_id = excluded.oauth_client_id,
                expires_at = excluded.expires_at,
                login = excluded.login,
                updated_at = excluded.updated_at,
                credential_type = excluded.credential_type,
                encrypted = excluded.encrypted",
            params![
                token.provider,
                encrypted_access,
                encrypted_refresh,
                token.oauth_client_id,
                token.expires_at,
                token.login,
                token.updated_at,
                token.credential_type.as_str(),
            ],
        )?;
        Ok(())
    }

    pub fn replace_provider_token(
        &self,
        expected: &super::ProviderToken,
        replacement: &super::ProviderToken,
        deadline: std::time::Instant,
    ) -> StoreResult<super::ProviderTokenReplacement> {
        let expired = || StoreError::InvalidData("credential replacement deadline elapsed".into());
        let access = token_crypto::encrypt_token(&replacement.access_token, self.token_key)
            .map_err(|_| StoreError::InvalidData("credential encryption failed".into()))?;
        let refresh =
            token_crypto::encrypt_optional(replacement.refresh_token.as_deref(), self.token_key)
                .map_err(|_| StoreError::InvalidData("credential encryption failed".into()))?;
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let pooled_busy = self.lease.as_ref().and_then(|lease| lease.busy);
        let previous = match pooled_busy {
            Some(busy) => busy,
            None => conn
                .pragma_query_value(None, "busy_timeout", |row| row.get(0))
                .map(Duration::from_millis)?,
        };
        let remaining = deadline
            .checked_duration_since(std::time::Instant::now())
            .ok_or_else(expired)?;
        conn.busy_timeout(remaining)?;
        let result = (|| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if std::time::Instant::now() >= deadline {
                return Err(expired());
            }
            let row = tx.query_row(
                "SELECT provider, access_token, refresh_token, oauth_client_id, expires_at, login, updated_at, credential_type, encrypted
                 FROM provider_tokens WHERE provider = ?1",
                params![expected.provider], read_token_row,
            ).optional()?.map(|row| decrypt_token_row(row, self.token_key)).transpose()?;
            let Some(current) = row else {
                return Ok(ProviderTokenReplacement::Missing);
            };
            if current != *expected {
                return Ok(ProviderTokenReplacement::Changed(current));
            }
            if replacement
                .expires_at
                .is_some_and(|expiry| expiry <= now_unix())
            {
                return Err(StoreError::InvalidData(
                    "refreshed credential expired before persistence".into(),
                ));
            }
            tx.execute(
                "UPDATE provider_tokens SET access_token=?2, refresh_token=?3, oauth_client_id=?4,
                 expires_at=?5, login=?6, updated_at=?7, credential_type=?8, encrypted=1 WHERE provider=?1",
                params![expected.provider, access, refresh, replacement.oauth_client_id,
                    replacement.expires_at, replacement.login, replacement.updated_at,
                    replacement.credential_type.as_str()],
            )?;
            tx.commit()?;
            Ok(ProviderTokenReplacement::Replaced)
        })();
        if pooled_busy.is_some() {
            set_write_busy_timeout(&conn, previous)?;
        } else {
            conn.busy_timeout(previous)?;
        }
        result
    }

    pub fn delete_provider_token(&self, provider: &str) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "DELETE FROM provider_tokens WHERE provider = ?1",
            params![provider],
        )?;
        Ok(())
    }

    pub fn list_provider_tokens(&self) -> StoreResult<Vec<super::ProviderToken>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut stmt = conn.prepare(
            "SELECT provider, access_token, refresh_token, oauth_client_id, expires_at, login, updated_at, credential_type, encrypted
             FROM provider_tokens ORDER BY provider",
        )?;
        let rows = stmt.query_map([], read_token_row)?;
        let mut tokens = Vec::new();
        for row in rows {
            tokens.push(decrypt_token_row(row?, self.token_key)?);
        }
        Ok(tokens)
    }

    // -- Provider accounts -----------------------------------------------------

    pub fn upsert_provider_account_row(&self, account: &ProviderAccount) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute("INSERT INTO provider_accounts(provider,account_id,home,credential_state,utilization_percent,cooldown_until,cooldown_reason,last_selected_at,created_at,updated_at,observed_email,observed_subject,observed_plan,observed_credential_digest)
            VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)
            ON CONFLICT(provider,account_id) DO UPDATE SET capacity_revision=provider_accounts.capacity_revision+1,home=excluded.home,credential_state=excluded.credential_state,utilization_percent=excluded.utilization_percent,cooldown_until=excluded.cooldown_until,cooldown_reason=excluded.cooldown_reason,last_selected_at=excluded.last_selected_at,updated_at=excluded.updated_at,observed_email=excluded.observed_email,observed_subject=excluded.observed_subject,observed_plan=excluded.observed_plan,observed_credential_digest=excluded.observed_credential_digest",
            params![account.provider,account.account_id.as_str(),account.home.as_ref().map(|path| path.to_string_lossy().to_string()),account.credential_state.as_str(),account.utilization_percent,account.cooldown_until,account.cooldown_reason,account.last_selected_at,account.created_at,account.updated_at,account.observed_email,account.observed_subject,account.observed_plan,account.observed_credential_digest])?;
        Ok(())
    }

    pub fn provider_account_row(
        &self,
        provider: &str,
        account_id: &ProviderAccountId,
    ) -> StoreResult<Option<ProviderAccount>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut statement = conn.prepare(
            &format!("SELECT {PROVIDER_ACCOUNT_COLUMNS} FROM provider_accounts WHERE provider = ?1 AND account_id = ?2"),
        )?;
        statement
            .query_row(params![provider, account_id.as_str()], |row| {
                Ok(read_provider_account(row))
            })
            .optional()?
            .transpose()
    }

    pub fn provider_account_rows(
        &self,
        provider: Option<&str>,
    ) -> StoreResult<Vec<ProviderAccount>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut statement = conn.prepare(&format!(
            "SELECT {PROVIDER_ACCOUNT_COLUMNS} FROM provider_accounts
             WHERE (?1 IS NULL OR provider = ?1) ORDER BY provider, account_id"
        ))?;
        let accounts = statement.query_map([provider], |row| Ok(read_provider_account(row)))?;
        accounts.map(|row| row?).collect()
    }

    // -- Session moves --------------------------------------------------------

    /// Leave a move for a busy Session; its next Stop hook applies it.
    pub fn record_session_move(&self, session: &str, agent: &str) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "INSERT INTO session_moves (session_id, agent, requested_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(session_id) DO UPDATE SET
                agent = excluded.agent,
                requested_at = excluded.requested_at",
            params![session, agent, now_unix()],
        )?;
        Ok(())
    }

    /// The agent a move left for `session` names, if one waits.
    pub fn pending_session_move(&self, session: &str) -> StoreResult<Option<String>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(conn
            .query_row(
                "SELECT agent FROM session_moves WHERE session_id = ?1",
                [session],
                |row| row.get::<_, String>(0),
            )
            .optional()?)
    }

    /// Clear an applied move. A move re-requested for another agent meanwhile stays.
    pub fn clear_session_move(&self, session: &str, agent: &str) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "DELETE FROM session_moves WHERE session_id = ?1 AND agent = ?2",
            [session, agent],
        )?;
        Ok(())
    }

    /// Transcript adoption changes its location, never its historical account.
    pub fn record_native_conversation_home(
        &self,
        provider: Provider,
        thread: &AgentSessionId,
    ) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "UPDATE provider_session_accounts SET isolated = 0 WHERE provider = ?1 AND provider_session_id = ?2",
            params![provider.as_str(), thread],
        )?;
        Ok(())
    }

    /// The account a launch last ran this conversation on.
    pub fn provider_session_account(
        &self,
        provider: Provider,
        agent_session: &AgentSessionId,
    ) -> StoreResult<Option<ProviderAccountId>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.query_row(
            "SELECT account_id FROM provider_session_accounts
             WHERE provider = ?1 AND provider_session_id = ?2",
            params![provider.as_str(), agent_session],
            |row| row.get::<_, String>(0),
        )
        .optional()?
        .as_deref()
        .map(ProviderAccountId::parse)
        .transpose()
        .map_err(StoreError::InvalidData)
    }

    /// The account whose own home still holds this conversation: it ran
    /// there before every launch shared one, and has not resumed since.
    pub fn provider_session_account_home(
        &self,
        provider: Provider,
        agent_session: &AgentSessionId,
    ) -> StoreResult<Option<ProviderAccountId>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.query_row(
            "SELECT account_id FROM provider_session_accounts
             WHERE provider = ?1 AND provider_session_id = ?2 AND isolated = 1",
            params![provider.as_str(), agent_session],
            |row| row.get::<_, String>(0),
        )
        .optional()?
        .as_deref()
        .map(ProviderAccountId::parse)
        .transpose()
        .map_err(StoreError::InvalidData)
    }

    /// Record that `agent_session` ran in `account_id`'s own home, as every
    /// conversation did before launches shared one. Nothing writes this now.
    #[cfg(any(test, feature = "test-support"))]
    pub fn record_account_home_conversation(
        &self,
        provider: Provider,
        agent_session: &str,
        account_id: &str,
    ) {
        self.conn
            .lock()
            .expect("store mutex poisoned")
            .execute(
                "INSERT INTO provider_session_accounts
                    (provider, provider_session_id, account_id, created_at, isolated)
                 VALUES (?1, ?2, ?3, 1, 1)",
                params![provider.as_str(), agent_session, account_id],
            )
            .expect("record account-home conversation");
    }

    pub fn list_waves(&self, repo: Option<&str>) -> StoreResult<Vec<Wave>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        wave_rows_in(&conn, repo, None, None, None)
    }

    pub fn list_child_waves(&self, parent: &WaveId) -> StoreResult<Vec<Wave>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        wave_rows_in(&conn, None, None, None, Some(parent))
    }

    pub fn get_wave(&self, wave_id: &WaveId) -> StoreResult<Option<Wave>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut stmt = conn.prepare(
            "SELECT id, name, repo, created_at, parent_wave_id, promoted_at,
                    retired_at, superseded_by_wave_id, retirement_reason, slug
             FROM wave_addresses WHERE id = ?1",
        )?;
        let wave = stmt
            .query_row(params![wave_id], |row| Ok(map_wave_row(row)))
            .optional()?;
        wave.transpose()
    }

    pub fn get_wave_at(&self, locator: &WaveLocator) -> StoreResult<Option<Wave>> {
        let selector = WorkSelector::parse(locator.slug());
        let waves = self.named_waves(Some(&locator.repo().to_string()), &selector)?;
        Ok(waves.into_iter().find(|wave| wave.slug() == locator.slug()))
    }

    /// Read named candidates and their paths from the leaf up. A qualified
    /// address admits just its path, while a bare name can match any depth.
    pub fn named_waves(
        &self,
        repo: Option<&str>,
        selector: &WorkSelector<'_>,
    ) -> StoreResult<Vec<Wave>> {
        let address = selector.name_address().ok_or_else(|| {
            StoreError::InvalidData(format!("invalid Work address {:?}", selector.id()))
        })?;
        let (leaf, path) = address
            .rsplit_once('/')
            .map_or((address, None), |(_, leaf)| (leaf, Some(address)));
        let conn = self.conn.lock().expect("store mutex poisoned");
        wave_rows_in(&conn, repo, Some(leaf), path, None)
    }

    pub fn relocate_waves(&self, updates: &[WaveLocatorUpdate]) -> StoreResult<()> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for update in updates {
            let current = tx
                .query_row(
                    "SELECT repo, slug FROM wave_addresses WHERE id = ?1 AND retired_at IS NULL",
                    params![update.wave_id],
                    |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
                )
                .optional()?
                .ok_or_else(|| {
                    StoreError::InvalidData(format!("Wave {} is not registered", update.wave_id))
                })?;
            if current != (update.expected_repo.clone(), update.expected_slug.clone()) {
                return Err(StoreError::InvalidData(format!(
                    "Wave {} moved from {}/{} while relocation was staged",
                    update.wave_id, update.expected_repo, update.expected_slug
                )));
            }

            let collision = tx
                .query_row(
                    "SELECT id FROM wave_addresses
                     WHERE repo = ?1 AND slug = ?2 AND id != ?3
                       AND retired_at IS NULL",
                    params![
                        update.target.repo().to_string(),
                        update.target.slug(),
                        update.wave_id
                    ],
                    |row| row.get::<_, String>(0),
                )
                .optional()?;
            if let Some(collision) = collision {
                return Err(StoreError::InvalidData(format!(
                    "Wave {}/{} already exists as {collision}",
                    update.target.repo(),
                    update.target.slug()
                )));
            }
        }

        for update in updates {
            let (parent_slug, name) = update
                .target
                .slug()
                .rsplit_once('/')
                .map_or((None, update.target.slug()), |(parent, name)| {
                    (Some(parent), name)
                });
            let repo = update.target.repo().to_string();
            let parent: Option<WaveId> = match parent_slug {
                Some(slug) => Some(tx.query_row(
                    "SELECT id FROM wave_addresses
                     WHERE repo = ?1 AND slug = ?2 AND retired_at IS NULL",
                    params![repo, slug],
                    |row| row.get(0),
                )?),
                None => None,
            };
            validate_wave_parent(&tx, name, &repo, parent.as_ref())?;
            tx.execute(
                "UPDATE waves SET repo=?2 WHERE id=?1 AND repo IS NOT ?2",
                params![update.wave_id, repo],
            )?;
            planning_write::local(
                &tx,
                &crate::work::edit::WorkEdit::for_target(
                    update.wave_id.as_str(),
                    &[
                        loopflow_model::plan::WorkValue::WaveName(name.into()),
                        loopflow_model::plan::WorkValue::WaveParent(parent.map(|p| p.to_string())),
                    ],
                ),
            )?;
            // A Wave's Project is named for it; a linked one's new name goes to the tracker.
            if let Some(project) = children::held_wave_project_in(&tx, &update.wave_id)? {
                planning_write::local(
                    &tx,
                    &crate::work::edit::WorkEdit::for_target(
                        project.as_str(),
                        &[
                            loopflow_model::plan::WorkValue::ProjectSlug(Some(name.into())),
                            loopflow_model::plan::WorkValue::ProjectName(Some(name.into())),
                        ],
                    ),
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Write a Process row the way a released lf does; fixtures for the
    /// upgrade bridge and the released-lf readers LOO-965 deletes seed with it.
    #[cfg(any(test, feature = "test-support"))]
    pub fn record_process(&self, process: &crate::process::LfProcess) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "INSERT INTO processes(id,trace_id,parent_lf_process_id,command,repo,cwd,started_at,
                via_agent,caller_session_id,caller_agent_process_id,completed_at,outcome,exit_code,signal,error,pid,os_started_at)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)
             ON CONFLICT(id) DO UPDATE SET completed_at=excluded.completed_at,
                outcome=excluded.outcome,exit_code=excluded.exit_code,signal=excluded.signal,error=excluded.error
             WHERE processes.completed_at IS NULL AND excluded.completed_at IS NOT NULL",
            params![process.id,process.trace_id,process.parent_lf_process_id,process.command,process.repo,process.cwd,
                process.started_at,process.via_agent,process.caller_session_id,process.caller_agent_process_id,
                process.completed_at,process.outcome,process.exit_code,process.signal,process.error,process.pid,
                process.os_started_at],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod fixture_tests {
    use super::SqliteStore;

    #[test]
    fn concurrent_copies_share_one_initialized_machine() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("store.db");
        let start = std::sync::Barrier::new(8);
        let machines = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        start.wait();
                        super::copy_test_store(&path).unwrap();
                        rusqlite::Connection::open(&path)
                            .unwrap()
                            .query_row("SELECT id FROM machines WHERE is_local=1", [], |row| {
                                row.get::<_, String>(0)
                            })
                            .unwrap()
                    })
                })
                .collect();
            workers
                .into_iter()
                .map(|worker| worker.join().unwrap())
                .collect::<Vec<_>>()
        });
        assert!(machines.iter().all(|machine| machine == &machines[0]));
    }

    #[test]
    fn test_store_image_matches_migrations_and_copies_are_independent() {
        let migrated = rusqlite::Connection::open_in_memory().unwrap();
        crate::migration_runner::apply_sqlite(
            &crate::test_fixture::build(),
            &migrated,
            &crate::test_fixture::observers(),
        )
        .unwrap();
        let directory = tempfile::tempdir().unwrap();
        let first = directory.path().join("first.db");
        let second = directory.path().join("second.db");
        super::copy_test_store(&first).unwrap();
        super::copy_test_store(&second).unwrap();
        let image = rusqlite::Connection::open(&first).unwrap();
        let schema = crate::migration_schema::product_schema(&migrated).unwrap();
        assert_eq!(
            *schema,
            *crate::migration_schema::product_schema(&image).unwrap()
        );
        for table in schema.iter().filter(|object| object.object_type == "table") {
            let rows = |conn: &rusqlite::Connection| {
                let mut query = conn
                    .prepare(&format!("SELECT * FROM [{}]", table.name))
                    .unwrap();
                let columns = query.column_count();
                let mut rows: Vec<_> = query
                    .query_map([], |row| {
                        (if table.name == "machines" { 3 } else { 0 }..columns)
                            .map(|column| row.get::<_, rusqlite::types::Value>(column))
                            .collect::<rusqlite::Result<Vec<_>>>()
                    })
                    .unwrap()
                    .map(|row| format!("{:?}", row.unwrap()))
                    .collect();
                rows.sort();
                rows
            };
            assert_eq!(rows(&migrated), rows(&image), "{}", table.name);
        }
        let machine = |conn: &rusqlite::Connection| {
            conn.query_row("SELECT id FROM machines WHERE is_local=1", [], |row| {
                row.get::<_, String>(0)
            })
            .unwrap()
        };
        assert_ne!(
            machine(&image),
            machine(&rusqlite::Connection::open(&second).unwrap())
        );
        image
            .execute_batch("CREATE TABLE fixture_write(value); INSERT INTO fixture_write VALUES(1)")
            .unwrap();
        super::copy_test_store(&first).unwrap();
        assert_eq!(
            image
                .query_row("SELECT value FROM fixture_write", [], |row| row
                    .get::<_, i64>(0))
                .unwrap(),
            1
        );
        assert!(rusqlite::Connection::open(second)
            .unwrap()
            .prepare("SELECT * FROM fixture_write")
            .is_err());
    }

    #[test]
    fn observation_reads_identity_without_execution_schema() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE waves (id TEXT, name TEXT, created_at INTEGER, parent_wave_id TEXT);
             CREATE TABLE projects (id TEXT, wave_id TEXT, project_slug TEXT, external_project_id TEXT, created_at INTEGER);
             CREATE TABLE tasks (id TEXT, project_id TEXT, issue_identifier TEXT, external_issue_id TEXT, created_at INTEGER, repository_id TEXT, short_name TEXT);
             INSERT INTO waves VALUES ('00000000-0000-0000-0000-000000000001', 'product', 1, NULL);
             INSERT INTO projects VALUES ('proj_00000000000040008000000000000002', '00000000-0000-0000-0000-000000000001', 'desktop', 'linear-project', 2);
             INSERT INTO tasks VALUES ('task_00000000000040008000000000000003', 'proj_00000000000040008000000000000002', 'LOO-293', 'linear-issue', 3, 'root', NULL);
             INSERT INTO tasks VALUES ('task_abcdef10000000000000000000000001', NULL, NULL, NULL, 4, 'root', NULL);",
        ).unwrap();
        let directory = tempfile::tempdir().unwrap();
        let reference = crate::test_fixture::open(&directory.path().join("reference.db")).unwrap();
        let view: String = reference
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT sql FROM sqlite_master WHERE name='wave_addresses'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        conn.execute_batch(&view).unwrap();
        conn.execute_batch("PRAGMA query_only = ON").unwrap();
        let store = SqliteStore::with_history(conn, crate::test_fixture::key, None);
        let identities = store.work_identities().unwrap();
        assert_eq!(identities.len(), 4);
        assert_eq!(identities[3].subject, "abcdef");
        assert!(identities[3].parent.is_none());
        assert_eq!(identities[2].subject, "LOO-293");
        assert_eq!(identities[2].external_id.as_deref(), Some("linear-issue"));
        assert_eq!(identities[2].parent.as_ref(), Some(&identities[1].work));
        assert_eq!(identities[1].parent.as_ref(), Some(&identities[0].work));
    }
}

#[cfg(test)]
mod wal_tests {
    use super::{configure_write_connection, SQLITE_WRITE_BUSY_TIMEOUT, WAL_SIZE_LIMIT_BYTES};

    #[test]
    fn a_burst_does_not_leave_its_wal_on_disk() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("loopflow.db");
        let mut conn = rusqlite::Connection::open(&path).unwrap();
        configure_write_connection(&mut conn, SQLITE_WRITE_BUSY_TIMEOUT).unwrap();
        super::ensure_wal(&conn, &path).unwrap();
        conn.execute_batch("CREATE TABLE history (payload BLOB)")
            .unwrap();
        let wal = directory.path().join("loopflow.db-wal");

        conn.execute(
            "INSERT INTO history VALUES (zeroblob(?1))",
            [2 * WAL_SIZE_LIMIT_BYTES],
        )
        .unwrap();
        assert!(std::fs::metadata(&wal).unwrap().len() > WAL_SIZE_LIMIT_BYTES as u64);
        // The commit above checkpointed; the next write restarts the log.
        conn.execute("INSERT INTO history VALUES (x'00')", [])
            .unwrap();

        assert!(std::fs::metadata(&wal).unwrap().len() <= WAL_SIZE_LIMIT_BYTES as u64);
    }

    #[test]
    fn a_transaction_that_reads_then_writes_waits_for_a_concurrent_writer() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("loopflow.db");
        let open = || {
            let mut conn = rusqlite::Connection::open(&path).unwrap();
            configure_write_connection(&mut conn, SQLITE_WRITE_BUSY_TIMEOUT).unwrap();
            super::ensure_wal(&conn, &path).unwrap();
            conn
        };
        let mut first = open();
        first
            .execute_batch("CREATE TABLE rows (value INTEGER)")
            .unwrap();
        let tx = first.transaction().unwrap();
        let before: i64 = tx
            .query_row("SELECT COUNT(*) FROM rows", [], |row| row.get(0))
            .unwrap();
        // Another process writes while this transaction holds its read.
        let second = std::thread::spawn({
            let second = open();
            move || second.execute("INSERT INTO rows VALUES (2)", []).unwrap()
        });
        std::thread::sleep(std::time::Duration::from_millis(200));
        tx.execute("INSERT INTO rows VALUES (?1)", [before + 1])
            .unwrap();
        tx.commit().unwrap();
        second.join().unwrap();
        let count: i64 = first
            .query_row("SELECT COUNT(*) FROM rows", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 2);
    }

    #[test]
    fn concurrent_first_opens_serialize_initial_migration_beyond_busy_timeout() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("loopflow.db");
        // A zero-byte file skips the pre-migrated test image while still
        // taking the fresh-database open path (`existing_database == false`).
        std::fs::File::create(&path).unwrap();
        let start = std::sync::Barrier::new(2);
        let open = || {
            start.wait();
            super::SqliteStore::open_prepared(
                &path,
                false,
                true,
                std::time::Duration::from_millis(50),
                &crate::test_fixture::build(),
                &crate::test_fixture::observers(),
                crate::test_fixture::key,
            )
        };
        std::thread::scope(|scope| {
            let first = scope.spawn(open);
            let second = scope.spawn(open);
            let first = first.join().unwrap().unwrap();
            let second = second.join().unwrap().unwrap();
            for store in [&first, &second] {
                let conn = store.conn.lock().unwrap();
                let mode: String = conn
                    .pragma_query_value(None, "journal_mode", |row| row.get(0))
                    .unwrap();
                let timeout: i64 = conn
                    .pragma_query_value(None, "busy_timeout", |row| row.get(0))
                    .unwrap();
                assert_eq!(mode, "wal");
                assert_eq!(timeout, 50);
            }
        });
        assert!(crate::migration_runner::migration_backups(&path).is_empty());
    }
}
