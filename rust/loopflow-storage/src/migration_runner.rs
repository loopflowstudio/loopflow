//! Schema migrations. See `MIGRATIONS.md` next to this file for the
//! convention; the one rule is that a merged migration is never edited.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

pub use super::migration_catalog::{Migration, MigrationId};
use super::migration_schema::{product_schema, ProductSchemaObject};
use crate::sqlite::SQLITE_WRITE_BUSY_TIMEOUT;
use crate::{StoreError, StoreResult};
use fs2::FileExt;
use rusqlite::OptionalExtension;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};

#[path = "work_shadow_preflight.rs"]
mod work_shadow_preflight;

/// Saved identity at the migration frontier, before canonicalization.
#[derive(Debug)]
pub struct MigrationProcess {
    pub id: String,
    pub trace: String,
    pub kind: String,
    pub pid: Option<u32>,
    pub os_started_at: Option<i64>,
    pub started_at: i64,
    pub completed_at: Option<i64>,
}

/// Provenance of the application opening the store, never of the storage library.
#[derive(Debug, Clone)]
pub struct MigrationBuild<'a> {
    pub provenance: &'a str,
    pub source_identity: String,
    pub source_revision: &'a str,
    pub version: &'a str,
}

type ContractExporter<'a> = dyn Fn(&rusqlite::Connection, &mut Vec<File>) -> StoreResult<()> + 'a;
type ProcessObserver<'a> =
    dyn Fn(Option<&Path>, &MigrationProcess) -> super::ProcessIdentityEvidence + 'a;

/// Required application observations; guards remain held until commit or rollback.
pub struct MigrationObservers<'a> {
    pub export_contract: &'a ContractExporter<'a>,
    pub process_evidence: &'a ProcessObserver<'a>,
}

impl std::fmt::Debug for MigrationObservers<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MigrationObservers").finish_non_exhaustive()
    }
}

// The catalog `build.rs` generates: released batches, then later migrations in
// the order origin/main added them, then this checkout's unmerged ones.
include!(concat!(env!("OUT_DIR"), "/migrations.rs"));

const INITIAL_PLANNING_EPOCH: u32 = 1;
// In migration order. Add a boundary when a prior server would interpret the
// migrated planning data under a different protocol.
const PLANNING_EPOCH_MIGRATIONS: &[(&str, u32)] = &[
    ("unify_work_tree", 2),
    ("personal_root_key_settings_usage_rollups", 3),
    ("usage_routing", 4),
    ("usage_hourly_rollups", 5),
    ("work_follows_and_pr_merged_at", 6),
    ("retire_daily_usage_rollups", 7),
];

pub fn catalog_planning_epoch() -> u32 {
    PLANNING_EPOCH_MIGRATIONS
        .last()
        .map_or(INITIAL_PLANNING_EPOCH, |&(_, epoch)| epoch)
}

/// The newest planning boundary in the candidate's catalog that the store has
/// applied. A store with no applied migrations has no prior epoch to fence.
pub fn store_planning_epoch(conn: &rusqlite::Connection) -> StoreResult<Option<u32>> {
    _read_snapshot(conn, |conn| {
        if !has_ledger(conn)? {
            return Ok(None);
        }
        for &(name, epoch) in PLANNING_EPOCH_MIGRATIONS.iter().rev() {
            if migration_is_applied(conn, name)? {
                return Ok(Some(epoch));
            }
        }
        let initialized: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM schema_migrations)",
            [],
            |row| row.get(0),
        )?;
        Ok(initialized.then_some(INITIAL_PLANNING_EPOCH))
    })
}

#[cfg(test)]
pub(crate) fn migration_sqls() -> impl Iterator<Item = &'static str> {
    MIGRATIONS.iter().map(|migration| migration.sql)
}

/// The SQL of a migration named by its slug, or of the released batch whose
/// `-- draft: <name>` section carries it.
#[doc(hidden)]
pub fn migration_sql_for_test(name: &str) -> String {
    migration_named(MIGRATIONS, name)
        .expect("migration is in the catalog")
        .sql
        .to_string()
}

/// The slug migrations this build carries that origin/main has not added.
pub fn unmerged_migrations() -> Vec<&'static str> {
    MIGRATIONS
        .iter()
        .filter(|migration| !migration.merged)
        .map(|migration| migration.version)
        .collect()
}

/// Whether the store includes this change, including a draft folded into a release.
pub(crate) fn migration_is_applied(conn: &rusqlite::Connection, name: &str) -> StoreResult<bool> {
    let Some(migration) = migration_named(MIGRATIONS, name) else {
        return Ok(false);
    };
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM schema_migrations WHERE version = ?1)",
        [migration.version],
        |row| row.get(0),
    )?)
}

fn migration_by_version<'a>(set: &'a [Migration], version: &str) -> Option<&'a Migration> {
    set.iter().find(|migration| migration.version == version)
}

/// An expand step can also be a draft folded into a released batch.
fn migration_named<'a>(set: &'a [Migration], name: &str) -> Option<&'a Migration> {
    migration_by_version(set, name).or_else(|| {
        let marker = format!("-- draft: {name}");
        set.iter()
            .find(|migration| migration.sql.lines().any(|line| line == marker))
    })
}

#[cfg(any(test, feature = "test-support"))]
pub fn apply_released_planning_fixture(
    observers: &MigrationObservers<'_>,
    build: &MigrationBuild,
    conn: &rusqlite::Connection,
) {
    let count = MIGRATIONS
        .iter()
        .take_while(|m| {
            MigrationId::parse_version(m.version)
                .is_some_and(|id| (id.major, id.minor, id.patch.unwrap_or(0)) <= (0, 12, 29))
        })
        .count();
    apply_set(
        observers,
        build,
        conn,
        &MIGRATIONS[..count],
        &mut Vec::new(),
    )
    .unwrap();
}

#[cfg(any(test, feature = "test-support"))]
pub use fixtures::{
    apply_before_migration, apply_pending_migrations, migration_section_sql, upgrade_from_migration,
};

#[cfg(any(test, feature = "test-support"))]
#[path = "migration_fixtures.rs"]
pub mod fixtures;

/// The exact branch-local history that reached one production ledger before
/// main established `0.11.008_interactive_handoffs`. These ids were never
/// released. They remain here only long enough to recognize and converge that
/// known history without treating arbitrary unknown migrations as ours.
const DIVERGENT_MIGRATIONS: &[Migration] = &[
    Migration {
        version: "0.11.008_context_pressure",
        sql: include_str!("migrations/0.11.009_context_pressure.sql"),
        merged: true,
    },
    Migration {
        version: "0.11.009_context_input_normalization",
        sql: include_str!("migrations/0.11.010_context_input_normalization.sql"),
        merged: true,
    },
    Migration {
        version: "0.11.010_profiles",
        sql: include_str!("migrations/0.11.011_profiles.sql"),
        merged: true,
    },
    Migration {
        version: "0.11.011_provider_account_lifecycle",
        sql: include_str!("migrations/0.11.012_provider_account_lifecycle.sql"),
        merged: true,
    },
];

const CONVERGED_VERSIONS: &[&str] = &[
    "0.11.008_interactive_handoffs",
    "0.11.009_context_pressure",
    "0.11.010_context_input_normalization",
    "0.11.011_profiles",
    "0.11.012_provider_account_lifecycle",
];

/// Databases written before release-scoped ids stamped the baseline under this
/// name. The file is byte-identical to `0.10.001_initial.sql`, so adoption is a
/// bookkeeping rename, not a schema change.
const LEGACY_BASELINE_VERSION: &str = "001_initial";

// -- Applying -----------------------------------------------------------------

pub fn apply_sqlite(
    build: &MigrationBuild,
    conn: &rusqlite::Connection,
    observers: &MigrationObservers<'_>,
) -> StoreResult<()> {
    apply_sqlite_transaction(
        build,
        conn,
        MigrationPurpose::Upgrade,
        observers,
        |_| Ok(()),
    )
}

/// Advance a validation snapshot without changing preferences in the real
/// checkouts its rows reference. Promotion owns the actual settings cutover.
pub fn apply_sqlite_preview(
    build: &MigrationBuild,
    conn: &rusqlite::Connection,
    observers: &MigrationObservers<'_>,
) -> StoreResult<()> {
    apply_sqlite_transaction(
        build,
        conn,
        MigrationPurpose::Preview,
        observers,
        |_| Ok(()),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MigrationPurpose {
    Upgrade,
    Preview,
}

#[cfg(any(test, feature = "test-support"))]
pub fn apply_all_but_head(
    observers: &MigrationObservers<'_>,
    build: &MigrationBuild,
    conn: &rusqlite::Connection,
) -> StoreResult<()> {
    apply_set(
        observers,
        build,
        conn,
        &MIGRATIONS[..MIGRATIONS.len() - 1],
        &mut Vec::new(),
    )
}

/// The migration immediately before this build's head.
#[cfg(any(test, feature = "test-support"))]
pub fn prior_known_version() -> String {
    MIGRATIONS[MIGRATIONS.len() - 2].version()
}

/// Stand in for a newer build: apply one more migration after this binary's
/// head, as the build that knows it would, and return its version. This binary
/// is then the older reader.
#[cfg(any(test, feature = "test-support"))]
pub fn apply_newer_migration(
    observers: &MigrationObservers<'_>,
    build: &MigrationBuild,
    conn: &rusqlite::Connection,
    sql: &'static str,
) -> StoreResult<String> {
    let newer = Migration {
        version: "newer_migration",
        sql,
        merged: true,
    };
    let set: Vec<Migration> = MIGRATIONS.iter().copied().chain([newer]).collect();
    apply_set(observers, build, conn, &set, &mut Vec::new())?;
    Ok(newer.version())
}

/// Whether the old reader — a binary whose head is the prior migration — still
/// recognizes the store as exactly its own frontier (nothing pending). It is
/// `false` if the store was advanced to the newer head, which is what makes the
/// shared-frontier regression sabotage-sensitive.
#[cfg(any(test, feature = "test-support"))]
pub fn old_reader_recognizes(conn: &rusqlite::Connection) -> bool {
    let prior = MIGRATIONS[..MIGRATIONS.len() - 1]
        .iter()
        .map(Migration::version);
    applied_versions(conn).is_ok_and(|applied| applied.into_iter().eq(prior))
}

#[cfg(test)]
thread_local! {
    pub(crate) static SCHEMA_VALIDATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Validate the applied schema and report the first pending migration in the
/// same snapshot. Only the install switch may advance the shared store.
pub fn validate_sqlite_schema(
    build: &MigrationBuild,
    conn: &rusqlite::Connection,
) -> StoreResult<Option<&'static Migration>> {
    #[cfg(test)]
    SCHEMA_VALIDATIONS.set(SCHEMA_VALIDATIONS.get() + 1);
    _read_snapshot(conn, |conn| {
        validate_set(MIGRATIONS).map_err(StoreError::InvalidData)?;
        if !has_ledger(conn)? {
            return Err(StoreError::InvalidData(
                "an ordinary lf cannot initialize the shared store; install lf with `lf self install`"
                    .to_string(),
            ));
        }
        let applied = applied_versions(conn)?;
        let pending = pending_migrations(build, conn, &applied, MIGRATIONS)?;
        validate_applied_checksums(conn, MIGRATIONS)?;
        validate_applied_schema(build, conn, MIGRATIONS, &applied)?;
        Ok(pending.first())
    })
}

/// Diagnose the release database in full: its schema and every stored foreign key.
pub fn validate_sqlite(
    build: &MigrationBuild,
    conn: &rusqlite::Connection,
) -> StoreResult<Option<&'static Migration>> {
    _read_snapshot(conn, |conn| {
        let pending = validate_sqlite_schema(build, conn)?;
        validate_foreign_keys(conn)?;
        Ok(pending)
    })
}

fn apply_sqlite_transaction(
    build: &MigrationBuild,
    conn: &rusqlite::Connection,
    purpose: MigrationPurpose,
    observers: &MigrationObservers<'_>,
    before_migration: impl FnOnce(&rusqlite::Connection) -> StoreResult<()>,
) -> StoreResult<()> {
    _migration_transaction(conn, |conn, guards| {
        before_migration(conn)?;
        apply_set_with_purpose(build, conn, MIGRATIONS, guards, purpose, observers)?;
        validate_foreign_keys(conn)?;
        validate_quick_check(conn)?;
        validate_persisted_json(conn)
    })
}

fn _read_snapshot<T>(
    conn: &rusqlite::Connection,
    read: impl FnOnce(&rusqlite::Connection) -> StoreResult<T>,
) -> StoreResult<T> {
    if !conn.is_autocommit() {
        return read(conn);
    }
    let transaction =
        rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Deferred)?;
    let value = read(&transaction)?;
    transaction.commit()?;
    Ok(value)
}

fn _migration_transaction(
    conn: &rusqlite::Connection,
    migrate: impl FnOnce(&rusqlite::Connection, &mut Vec<File>) -> StoreResult<()>,
) -> StoreResult<()> {
    let foreign_keys_enabled: bool =
        conn.pragma_query_value(None, "foreign_keys", |row| row.get(0))?;
    conn.pragma_update(None, "foreign_keys", "OFF")?;
    let migration_result = match conn.execute_batch("BEGIN EXCLUSIVE") {
        Ok(()) => {
            // Even a preflight or validation error retains acquired OS fences
            // until SQLite has rolled back. Waiting dispatchers then re-read authority.
            let mut guards = Vec::new();
            let result = migrate(conn, &mut guards)
                .and_then(|()| conn.execute_batch("COMMIT").map_err(StoreError::from));
            if result.is_err() {
                let _ = conn.execute_batch("ROLLBACK");
            }
            result
        }
        Err(error) => Err(StoreError::from(error)),
    };
    let restore_result = if foreign_keys_enabled {
        conn.pragma_update(None, "foreign_keys", "ON")
            .map_err(StoreError::from)
    } else {
        Ok(())
    };
    match migration_result {
        Err(error) => Err(error),
        Ok(()) => restore_result,
    }
}

pub(crate) fn validate_persisted_json(conn: &rusqlite::Connection) -> StoreResult<()> {
    // Released stores still carry this field until delivery receipts take ownership.
    let mut failures = if conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('tasks') WHERE name='pm_writeback_json')",
        [],
        |row| row.get::<_, bool>(0),
    )? {
        validate_json_column::<crate::work::task::LinearWritebackState>(
            conn,
            "tasks",
            "id",
            "pm_writeback_json",
        )?
    } else {
        Vec::new()
    };
    // A historical migration prefix has not moved delivery into pull_requests yet.
    let pr_table = if conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='pull_requests')",
        [],
        |row| row.get::<_, bool>(0),
    )? {
        "pull_requests"
    } else {
        "task_prs"
    };
    failures.extend(validate_json_column::<crate::work::task::CiObservation>(
        conn,
        pr_table,
        "id",
        "ci_observation",
    )?);
    failures.extend(
        validate_json_column::<crate::work::task::GithubObservation>(
            conn,
            pr_table,
            "id",
            "github_observation",
        )?,
    );
    failures.extend(validate_json_column::<crate::work::task::TaskEventKind>(
        conn,
        "task_events",
        "id",
        "kind_json",
    )?);
    failures.extend(validate_json_column::<Vec<String>>(
        conn,
        "ci_incidents",
        "identity",
        "failure_set_json",
    )?);
    if failures.is_empty() {
        Ok(())
    } else {
        Err(StoreError::InvalidData(format!(
            "semantic migration check failed:\n  - {}",
            failures.join("\n  - ")
        )))
    }
}

fn validate_json_column<T: DeserializeOwned>(
    conn: &rusqlite::Connection,
    table: &str,
    key: &str,
    column: &str,
) -> StoreResult<Vec<String>> {
    let sql =
        format!("SELECT CAST({key} AS TEXT), {column} FROM {table} WHERE {column} IS NOT NULL");
    let mut statement = conn.prepare(&sql)?;
    let rows = statement.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut failures = Vec::new();
    for row in rows {
        let (row_key, json) = row?;
        if let Err(error) = serde_json::from_str::<T>(&json) {
            failures.push(format!("{table}.{column} row {row_key}: {error}"));
        }
    }
    Ok(failures)
}

pub(super) fn migration_lock(path: &Path) -> StoreResult<std::fs::File> {
    let lock_path = path.with_file_name(format!(
        "{}.migration.lock",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("loopflow.db")
    ));
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(lock_path)
        .map_err(|error| StoreError::InvalidData(format!("open migration lock: {error}")))?;
    lock.lock_exclusive()
        .map_err(|error| StoreError::InvalidData(format!("acquire migration lock: {error}")))?;
    Ok(lock)
}

pub fn apply_sqlite_with_backup(
    build: &MigrationBuild,
    conn: &rusqlite::Connection,
    path: &Path,
    observers: &MigrationObservers<'_>,
) -> StoreResult<()> {
    conn.busy_timeout(SQLITE_WRITE_BUSY_TIMEOUT)?;
    let lock = migration_lock(path)?;
    let pending = requires_migration_sqlite(build, conn)?;
    conn.execute_batch("PRAGMA journal_mode = WAL;")?;
    if pending {
        apply_sqlite_transaction(build, conn, MigrationPurpose::Upgrade, observers, |conn| {
            backup_before_migration(build, conn, path).map(|_| ())
        })?;
        prune_migration_backups(path, 1);
    }
    lock.unlock()
        .map_err(|error| StoreError::InvalidData(format!("release migration lock: {error}")))
}

fn backup_before_migration(
    build: &MigrationBuild,
    conn: &rusqlite::Connection,
    path: &Path,
) -> StoreResult<Option<PathBuf>> {
    if !requires_migration_sqlite(build, conn)? {
        return Ok(None);
    }
    // Nothing applied: no previous generation to preserve, and the fingerprint
    // below reads `schema_migrations`, which does not exist yet.
    let Some(previous) = latest_applied_version_sqlite(conn)? else {
        return Ok(None);
    };
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("loopflow.db");
    let safe_version = previous
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_') {
                character
            } else {
                '-'
            }
        })
        .collect::<String>();
    let history = migration_history_fingerprint(conn)?;
    let backup_path = path.with_file_name(format!(
        "{file_name}.backup-{safe_version}-{}",
        &history[..16]
    ));

    let unique = format!(
        "{file_name}.backup-{safe_version}.tmp-{}-{}",
        std::process::id(),
        time::OffsetDateTime::now_utc().unix_timestamp_nanos()
    );
    let temporary_path = path.with_file_name(unique);
    // An APFS clone shares blocks, so the backup costs nothing at any size.
    // Folding its WAL in keeps the published generation one file.
    let sealed = super::copy::sealed_snapshot(path, &temporary_path);
    if let Err(error) = sealed {
        remove_with_sidecars(&temporary_path);
        return Err(error);
    }
    if let Err(error) = std::fs::rename(&temporary_path, &backup_path) {
        return Err(StoreError::InvalidData(format!(
            "failed to atomically publish migration backup (existing backup and {} were preserved): {error}",
            temporary_path.display()
        )));
    }
    #[cfg(unix)]
    if let Some(parent) = backup_path.parent() {
        std::fs::File::open(parent)
            .and_then(|directory| directory.sync_all())
            .map_err(|error| {
                StoreError::InvalidData(format!(
                    "failed to sync migration backup directory: {error}"
                ))
            })?;
    }
    Ok(Some(backup_path))
}

/// The clones this writer made beside `path`, oldest first:
/// `loopflow.db.backup-<version>-<16 hex>`. Names it did not produce are not listed.
pub fn migration_backups(path: &Path) -> Vec<PathBuf> {
    let (Some(parent), Some(file_name)) = (
        path.parent(),
        path.file_name().and_then(|name| name.to_str()),
    ) else {
        return Vec::new();
    };
    let prefix = format!("{file_name}.backup-");
    let Ok(entries) = std::fs::read_dir(parent) else {
        return Vec::new();
    };
    let mut backups: Vec<(std::time::SystemTime, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter(|entry| {
            let name = entry.file_name();
            let Some(generation) = name.to_str().and_then(|name| name.strip_prefix(&prefix)) else {
                return false;
            };
            generation.rsplit_once('-').is_some_and(|(_, fingerprint)| {
                fingerprint.len() == 16
                    && fingerprint
                        .bytes()
                        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
            })
        })
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .collect();
    backups.sort();
    backups.into_iter().map(|(_, path)| path).collect()
}

/// The Unix timestamp of the most recent schema migration applied to `conn`.
pub fn latest_migration_applied_at(conn: &rusqlite::Connection) -> StoreResult<Option<i64>> {
    if !has_table(conn, "schema_migrations")? {
        return Ok(None);
    }
    Ok(
        conn.query_row("SELECT MAX(applied_at) FROM schema_migrations", [], |row| {
            row.get(0)
        })?,
    )
}

/// Each release that migrates clones the store first. Once a migration commits
/// only the generation it made stays (`kept` 1); once its install settles with no
/// process left on an older build, none does (`kept` 0). A failed removal is
/// retried by the next migration or settlement.
pub fn prune_migration_backups(path: &Path, kept: usize) {
    let backups = migration_backups(path);
    let superseded = backups.len().saturating_sub(kept);
    for backup in backups.into_iter().take(superseded) {
        if let Err(error) = std::fs::remove_file(&backup) {
            tracing::warn!(%error, backup = %backup.display(), "superseded migration backup was not removed");
            continue;
        }
        remove_with_sidecars(&backup);
    }
}

fn remove_with_sidecars(path: &Path) {
    let _ = std::fs::remove_file(path);
    for sidecar in ["-shm", "-wal"] {
        let mut name = path.as_os_str().to_owned();
        name.push(sidecar);
        let _ = std::fs::remove_file(name);
    }
}

fn migration_history_fingerprint(conn: &rusqlite::Connection) -> StoreResult<String> {
    let mut digest = Sha256::new();
    let versions = applied_versions(conn)?;
    digest.update((versions.len() as u64).to_be_bytes());
    for version in versions {
        hash_text(&mut digest, &version);
    }
    let schema = product_schema(conn)?;
    digest.update((schema.len() as u64).to_be_bytes());
    for object in schema.iter() {
        hash_text(&mut digest, &object.object_type);
        hash_text(&mut digest, &object.name);
        hash_text(&mut digest, &object.table_name);
        hash_text(&mut digest, &object.sql);
        digest.update((object.foreign_keys.len() as u64).to_be_bytes());
        for foreign_key in &object.foreign_keys {
            digest.update(foreign_key.id.to_be_bytes());
            digest.update(foreign_key.sequence.to_be_bytes());
            hash_text(&mut digest, &foreign_key.table);
            hash_text(&mut digest, &foreign_key.from);
            match &foreign_key.to {
                Some(to) => {
                    digest.update([1]);
                    hash_text(&mut digest, to);
                }
                None => digest.update([0]),
            }
            hash_text(&mut digest, &foreign_key.on_update);
            hash_text(&mut digest, &foreign_key.on_delete);
            hash_text(&mut digest, &foreign_key.match_clause);
        }
    }
    Ok(hex::encode(digest.finalize()))
}

fn hash_text(digest: &mut Sha256, value: &str) {
    digest.update((value.len() as u64).to_be_bytes());
    digest.update(value.as_bytes());
}

/// Scan every stored row for a dangling reference. This reads the whole
/// database, so opening a store never runs it: every connection enforces
/// foreign keys and only a migration can violate them. Migrations check before
/// they commit; `lf doctor` and installation preflight diagnose in full.
fn validate_foreign_keys(conn: &rusqlite::Connection) -> StoreResult<()> {
    let mut statement = conn.prepare("PRAGMA foreign_key_check")?;
    if statement.query([])?.next()?.is_some() {
        return Err(StoreError::InvalidData(
            "migration produced invalid foreign keys".to_string(),
        ));
    }
    Ok(())
}

fn validate_quick_check(conn: &rusqlite::Connection) -> StoreResult<()> {
    let mut statement = conn.prepare("PRAGMA quick_check")?;
    let results = statement
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    if results != ["ok"] {
        return Err(StoreError::InvalidData(format!(
            "migration failed SQLite quick_check: {}",
            results.join(", ")
        )));
    }
    Ok(())
}

/// Apply every migration in `set` the database has not seen, in id order, exactly
/// once. Taking the set as an argument is what lets the fixtures below drive
/// synthetic release histories without a test-only seam in the store.
#[cfg(any(test, feature = "test-support"))]
fn apply_set(
    observers: &MigrationObservers<'_>,
    build: &MigrationBuild,
    conn: &rusqlite::Connection,
    set: &[Migration],
    guards: &mut Vec<File>,
) -> StoreResult<()> {
    apply_set_with_purpose(
        build,
        conn,
        set,
        guards,
        MigrationPurpose::Upgrade,
        observers,
    )
}

fn apply_set_with_purpose(
    build: &MigrationBuild,
    conn: &rusqlite::Connection,
    set: &[Migration],
    guards: &mut Vec<File>,
    purpose: MigrationPurpose,
    observers: &MigrationObservers<'_>,
) -> StoreResult<()> {
    validate_set(set).map_err(StoreError::InvalidData)?;

    if !has_ledger(conn)? {
        // Product tables with no ledger were never written by us.
        if user_table_count(conn)? > 0 {
            return Err(incompatible(build, conn));
        }
        conn.execute_batch(
            "CREATE TABLE schema_migrations (
                version TEXT PRIMARY KEY,
                applied_at INTEGER NOT NULL
            );",
        )?;
    }

    adopt_legacy_baseline(build, conn, set)?;
    adopt_divergent_history(build, conn, set)?;
    adopt_permuted_history(build, conn, set)?;

    let applied = applied_versions(conn)?;
    let mut repaired_hubs = Vec::new();
    for (offset, migration) in pending_migrations(build, conn, &applied, set)?
        .iter()
        .enumerate()
    {
        let parent_history = migration_prefix_fingerprint(&set[..applied.len() + offset]);
        migration_preflight(conn, migration, guards, purpose, observers)?;
        let unifies_work = migration_contains(migration, "unify_work_tree");
        let sql = if unifies_work {
            // A released batch can carry other cuts before unification.
            let (before, unify) = migration
                .sql
                .split_once("-- draft: unify_work_tree\n")
                .unwrap_or(("", migration.sql));
            conn.execute_batch(before)?;
            repaired_hubs = work_shadow_preflight::preflight(conn)?;
            unify
        } else {
            migration.sql
        };
        let splits_settings =
            migration_contains(migration, "personal_root_key_settings_usage_rollups");
        if unifies_work || splits_settings {
            check_pending_plan_sync(conn, splits_settings)?;
        }
        conn.execute_batch(sql)?;
        if migration_contains(migration, "work_follows_and_pr_merged_at") {
            upgrade_frozen_publications(conn)?;
        }
        convert_released_data(conn, migration.sql)?;
        backfill_known_checksums(conn, set)?;
        insert_applied_migration(build, conn, migration, &parent_history)?;
    }
    work_shadow_preflight::gate_uploads(conn, repaired_hubs)?;

    validate_applied_checksums(conn, set)?;
    validate_applied_schema(build, conn, set, &applied_versions(conn)?)
}

// Keep the sequence and the v5 value even if the live PR has since changed.
// A Hub that already applied the sequence will return its saved receipt.
fn upgrade_frozen_publications(conn: &rusqlite::Connection) -> StoreResult<()> {
    let mut query =
        conn.prepare("SELECT repository_id,page FROM plan_outgoing WHERE page IS NOT NULL")?;
    let pages = query
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    for (repo, raw) in pages {
        let Ok(mut page) = serde_json::from_str::<serde_json::Value>(&raw) else {
            continue;
        };
        let mut changed = false;
        let Some(serde_json::Value::Array(records)) = page.get_mut("records") else {
            continue;
        };
        for record in records {
            let Some(serde_json::Value::Array(fields)) = record.get_mut("fields") else {
                continue;
            };
            for field in fields {
                if field["field"] == "pull_request"
                    && field["value"].is_object()
                    && field["value"].get("merged_at").is_none()
                {
                    field["value"]["merged_at"] = serde_json::Value::Null;
                    changed = true;
                }
            }
        }
        if changed {
            conn.execute(
                "UPDATE plan_outgoing SET page=?2 WHERE repository_id=?1",
                rusqlite::params![repo, page.to_string()],
            )?;
        }
    }
    Ok(())
}

/// Convert stored rows whose shape a migration's SQL changes. Released
/// migrations and drafts both run it after their SQL, keyed on that SQL.
pub(crate) fn convert_released_data(conn: &rusqlite::Connection, sql: &str) -> StoreResult<()> {
    if sql.contains("Expand legacy interactive graphs") {
        crate::legacy_interactive_graphs::upgrade(conn)?;
    }
    if sql.contains("CREATE TABLE planning_peer_changes (") {
        convert_project_content(conn)?;
        let mut query = conn.prepare(
            "SELECT json_extract(export_json,'$.baseline') FROM project_transitions WHERE export_json IS NOT NULL
            UNION ALL SELECT json_extract(export_json,'$.baseline') FROM task_creation_intents WHERE export_json IS NOT NULL",
        )?;
        for row in query.query_map([], |row| row.get::<_, String>(0))? {
            for value in crate::work::edit::known_values(serde_json::from_str(&row?)?)? {
                crate::work::edit::validate(&value)?;
            }
        }
        let mut query = conn.prepare("SELECT value_json,base_json,conflict_json FROM task_changes WHERE field!='deleted'
            UNION ALL SELECT value_json,base_json,conflict_json FROM project_changes WHERE field!='task_order'")?;
        for row in query.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })? {
            let (value, base, conflict) = row?;
            let mut values = vec![serde_json::from_str::<serde_json::Value>(&value)?];
            for retained in [base, conflict].into_iter().flatten() {
                let baseline = serde_json::from_str::<serde_json::Value>(&retained)?;
                if !baseline["value"].is_null() {
                    values.push(baseline["value"].clone());
                }
            }
            for value in crate::work::edit::known_values(serde_json::Value::Array(values))? {
                crate::work::edit::validate(&value)?;
            }
        }
    }
    Ok(())
}

fn convert_project_content(conn: &rusqlite::Connection) -> StoreResult<()> {
    let mut query =
        conn.prepare("SELECT id,description FROM projects WHERE description IS NOT NULL")?;
    let rows = query
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    for (id, body) in rows {
        let document = crate::planning::project_document::parse_project_document(&body)
            .map_err(|error| StoreError::InvalidData(format!("Project {id}: {error}")))?;
        conn.execute(
            "UPDATE projects SET description=?2,krs=?3,metric_targets=?4 WHERE id=?1",
            rusqlite::params![
                id,
                document.description(),
                serde_json::to_string(&document.released_krs)?,
                serde_json::to_string(&document.released_targets)?
            ],
        )?;
    }
    Ok(())
}

// Both migrations erase the retry page. Resending under a new sequence can
// overwrite a newer Hub edit. Even after acknowledgement, a pending v2
// settings map can omit keys that only the original Hub knows to delete.
fn check_pending_plan_sync(conn: &rusqlite::Connection, splits_settings: bool) -> StoreResult<()> {
    let blockers = conn
        .prepare(
            "SELECT repository_id,hub_id,seq FROM plan_outgoing
             WHERE page IS NOT NULL
             UNION ALL
             SELECT COALESCE(r.id,'(no selected plan)'),c.peer,NULL FROM plan_carriers c
             LEFT JOIN repository_plans r ON r.repo=c.repo AND r.selected=1
             WHERE ?1 AND c.carrier='hub' AND EXISTS (
                 SELECT 1 FROM plan_unsent u
                 WHERE u.repo=c.repo AND u.owner_table='tasks' AND u.field='settings'
             )
             ORDER BY repository_id",
        )?
        .query_map([splits_settings], |row| {
            let repository: String = row.get(0)?;
            let hub: String = row.get(1)?;
            let detail = match row.get::<_, Option<i64>>(2)? {
                Some(seq) => format!("sequence {seq} (unacknowledged upload)"),
                None => "unsent settings (upgrading could restore removed keys)".into(),
            };
            Ok(format!("  repository {repository}, hub {hub}, {detail}"))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    if blockers.is_empty() {
        return Ok(());
    }
    Err(StoreError::InvalidData(format!(
        "Finish plan sync before upgrading. The store is unchanged.\n{}\n\
         Pause edits. If either side already upgraded, a page is unreadable or you cannot verify \
         the pairing or finish syncing, stop and preserve both stores and backups. Do not clear \
         the queue, switch hubs or downgrade.\n\
         On compatible old builds, verify each spoke's original repository (`lf repo`) and remote \
         hub (`lf repo tracker --json`, hub.machine_id). A local hub can report zero without syncing.\n\
         Run `lf task sync` (v0.16.1) or `lf work sync` (v2) without an issue ID. Resolve errors \
         and `not taken` refusals. Repeat until `nothing unsent` and confirm with `lf repo tracker`. \
         Let the original hub sync rentals. Upgrade together once all senders finish.",
        blockers.join("\n")
    )))
}

fn migration_preflight(
    conn: &rusqlite::Connection,
    migration: &Migration,
    guards: &mut Vec<File>,
    purpose: MigrationPurpose,
    observers: &MigrationObservers<'_>,
) -> StoreResult<()> {
    if purpose == MigrationPurpose::Upgrade && migration_contains(migration, "settings_authority") {
        (observers.export_contract)(conn, guards)?;
    }
    if migration_contains(migration, "canonical_structured_ids") {
        super::canonical_ids::preflight(conn, guards, observers.process_evidence)?;
    }
    if migration.sql.contains("CREATE TABLE tasks_migration (")
        && migration.sql.contains("repository_id TEXT NOT NULL")
    {
        let mut query = conn.prepare("SELECT t.id FROM tasks t LEFT JOIN projects p ON p.id=t.project_id
            LEFT JOIN waves w ON w.id=p.wave_id LEFT JOIN repository_plans r ON r.repo=w.repo AND r.selected=1
            WHERE r.id IS NULL UNION SELECT t.task_id FROM task_creation_intents t
            LEFT JOIN projects p ON p.id=t.project_id LEFT JOIN waves w ON w.id=p.wave_id
            LEFT JOIN repository_plans r ON r.repo=w.repo AND r.selected=1 WHERE r.id IS NULL")?;
        let missing = query
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        if !missing.is_empty() {
            return Err(StoreError::InvalidData(format!(
                "Tasks have no retained repository: {}",
                missing.join(", ")
            )));
        }
    }
    if !migration_contains(migration, "durable_input_spine") {
        return Ok(());
    }
    let mut active = Vec::new();
    for (kind, table) in [("Project", "project_sessions"), ("Task", "task_sessions")] {
        let mut statement = conn.prepare(&format!(
            "SELECT id FROM {table}
             WHERE process_lease_state IN ('reserved', 'active', 'revoked')
             ORDER BY id"
        ))?;
        let ids = statement
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        active.extend(ids.into_iter().map(|id| format!("{kind} {id}")));
    }
    if !active.is_empty() {
        return Err(StoreError::InvalidData(format!(
            "durable input migration requires every writer to be quiescent and reaped; active: {}",
            active.join(", ")
        )));
    }
    let ambiguous_project: Option<String> = conn
        .query_row(
            "SELECT project_id FROM project_sessions
             GROUP BY project_id HAVING COUNT(DISTINCT wave_id) > 1 LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(project) = ambiguous_project {
        return Err(StoreError::InvalidData(format!(
            "Project {project} appears under more than one Wave; repair parentage before durable input migration"
        )));
    }
    let ambiguous_task: Option<String> = conn
        .query_row(
            "SELECT issue_id FROM task_sessions
             GROUP BY issue_id HAVING COUNT(DISTINCT project_id) > 1 LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(task) = ambiguous_task {
        return Err(StoreError::InvalidData(format!(
            "Task {task} appears under more than one Project; repair parentage before durable input migration"
        )));
    }
    Ok(())
}

fn migration_contains(migration: &Migration, name: &str) -> bool {
    let marker = format!("-- draft: {name}");
    migration.version == name || migration.sql.lines().any(|line| line == marker)
}

fn migration_checksum(migration: &Migration) -> String {
    hex::encode(Sha256::digest(migration.sql.as_bytes()))
}

fn migration_prefix_fingerprint(prefix: &[Migration]) -> String {
    let mut digest = Sha256::new();
    digest.update((prefix.len() as u64).to_be_bytes());
    for migration in prefix {
        hash_text(&mut digest, migration.version);
        hash_text(&mut digest, &migration_checksum(migration));
    }
    hex::encode(digest.finalize())
}

fn migration_ledger_has_provenance(conn: &rusqlite::Connection) -> StoreResult<bool> {
    let mut statement = conn.prepare("PRAGMA table_info(schema_migrations)")?;
    let columns = statement
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok([
        "checksum",
        "parent_history",
        "build_provenance",
        "source_identity",
        "source_revision",
        "package_version",
    ]
    .iter()
    .all(|required| columns.iter().any(|column| column == required)))
}

fn backfill_known_checksums(conn: &rusqlite::Connection, set: &[Migration]) -> StoreResult<()> {
    if !migration_ledger_has_provenance(conn)? {
        return Ok(());
    }
    let missing = conn
        .prepare("SELECT version FROM schema_migrations WHERE checksum IS NULL")?
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    for version in missing {
        if let Some(migration) = migration_by_version(set, &version) {
            conn.execute(
                "UPDATE schema_migrations SET checksum = ?1
                 WHERE version = ?2 AND checksum IS NULL",
                (migration_checksum(migration), version),
            )?;
        }
    }
    Ok(())
}

fn insert_applied_migration(
    build: &MigrationBuild,
    conn: &rusqlite::Connection,
    migration: &Migration,
    parent_history: &str,
) -> StoreResult<()> {
    if migration_ledger_has_provenance(conn)? {
        conn.execute(
            "INSERT INTO schema_migrations (
                version, applied_at, checksum, parent_history, build_provenance,
                source_identity, source_revision, package_version
             ) VALUES (?1, unixepoch(), ?2, ?3, ?4, ?5, ?6, ?7)",
            (
                migration.version,
                migration_checksum(migration),
                parent_history,
                build.provenance,
                &build.source_identity,
                build.source_revision,
                build.version,
            ),
        )?;
    } else {
        conn.execute(
            "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, unixepoch())",
            [migration.version],
        )?;
    }
    // Additive rows default to NULL. All marked migrations follow the column addition.
    if let Some(floor) = migration.reader_floor() {
        conn.execute(
            "UPDATE schema_migrations SET reader_floor = ?1 WHERE version = ?2",
            (floor, migration.version),
        )?;
    }
    Ok(())
}

type FloorCallback = Arc<dyn Fn() + Send + Sync>;
static FLOOR_WATCHERS: Mutex<Vec<(PathBuf, FloorCallback)>> = Mutex::new(Vec::new());

/// Unregisters the observation when the server stops.
#[must_use]
pub struct ReaderFloorGuard(FloorCallback);

impl std::fmt::Debug for ReaderFloorGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReaderFloorGuard").finish_non_exhaustive()
    }
}

impl Drop for ReaderFloorGuard {
    fn drop(&mut self) {
        FLOOR_WATCHERS
            .lock()
            .expect("reader floor watchers poisoned")
            .retain(|(_, callback)| !Arc::ptr_eq(callback, &self.0));
    }
}

/// Called synchronously inside a store read. Only signal shutdown here, never
/// re-enter the store or wait for a worker to finish.
pub fn watch_reader_floor(
    path: &Path,
    on_unmet: impl Fn() + Send + Sync + 'static,
) -> ReaderFloorGuard {
    let path =
        crate::copy::canonicalize_with_missing_tail(path).unwrap_or_else(|_| path.to_owned());
    let guard = ReaderFloorGuard(Arc::new(on_unmet));
    FLOOR_WATCHERS
        .lock()
        .expect("reader floor watchers poisoned")
        .push((path, guard.0.clone()));
    guard
}

fn notify_reader_floor(conn: &rusqlite::Connection) {
    let Some(path) = conn.path().filter(|path| !path.is_empty()).map(Path::new) else {
        return;
    };
    let path =
        crate::copy::canonicalize_with_missing_tail(path).unwrap_or_else(|_| path.to_owned());
    let callbacks: Vec<_> = FLOOR_WATCHERS
        .lock()
        .expect("reader floor watchers poisoned")
        .iter()
        .filter(|(watched, _)| *watched == path)
        .map(|(_, callback)| callback.clone())
        .collect();
    for callback in callbacks {
        callback();
    }
}

/// Lightweight readers may open pre-ledger databases. Check only constraints
/// imposed by unknown migrations: known rows can contain legacy release numbers.
pub(crate) fn check_reader_floor(conn: &rusqlite::Connection) -> StoreResult<()> {
    _read_snapshot(conn, |conn| {
        refuse_unmet_reader_floor(None, conn, MIGRATIONS)
    })
}

fn refuse_unmet_reader_floor(
    build: Option<&MigrationBuild>,
    conn: &rusqlite::Connection,
    set: &[Migration],
) -> StoreResult<()> {
    let has_floor: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('schema_migrations') WHERE name='reader_floor')",
        [],
        |row| row.get(0),
    )?;
    if !has_floor {
        return Ok(());
    }
    let mut stmt = conn.prepare(
        "SELECT version, reader_floor FROM schema_migrations WHERE reader_floor IS NOT NULL",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let version: String = row.get(0)?;
        if migration_by_version(set, &version).is_some() {
            continue;
        }
        let floor: String = row.get(1)?;
        if floor != version && migration_named(set, &floor).is_some() {
            continue;
        }
        let head = ledger_head(conn)?;
        let migrated = last_migrated_by(conn)
            .map(|by| format!(", last migrated by lf {by}"))
            .unwrap_or_default();
        let current = build
            .map(|b| format!("lf {}", b.version))
            .unwrap_or_else(|| "This build".to_owned());
        let latest = set.last().map_or("none", |m| m.version);
        notify_reader_floor(conn);
        return Err(StoreError::ReaderFloorUnmet {
            floor,
            detail: format!(
                "(imposed by `{version}`, store head `{head}`{migrated}). \
                 {current} knows through `{latest}`. Keep loopflow.db and run `lf install`."
            ),
        });
    }
    Ok(())
}

fn validate_applied_checksums(conn: &rusqlite::Connection, set: &[Migration]) -> StoreResult<()> {
    if !migration_ledger_has_provenance(conn)? {
        return Ok(());
    }
    let mut statement = conn.prepare(
        "SELECT version, checksum FROM schema_migrations
         WHERE checksum IS NOT NULL ORDER BY applied_at, rowid",
    )?;
    let rows = statement.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    for row in rows {
        let (version, checksum) = row?;
        let Some(migration) = migration_by_version(set, &version) else {
            // Callers check history first; only a newer build's tail reaches here.
            continue;
        };
        if checksum != migration_checksum(migration) {
            let fix = if migration.merged {
                ""
            } else {
                "; it is unmerged schema work, so start a fresh LF_HOME"
            };
            return Err(StoreError::InvalidData(format!(
                "database migration {version} checksum does not match this lf build{fix}"
            )));
        }
    }
    Ok(())
}

/// Canonicalize a ledger whose migration names are exactly a known leading
/// prefix but whose branch-local ordinals were assigned in another order. The
/// product schema must already equal the canonical prefix before any ledger row
/// moves; migration SQL is never replayed during this repair.
fn adopt_permuted_history(
    build: &MigrationBuild,
    conn: &rusqlite::Connection,
    set: &[Migration],
) -> StoreResult<()> {
    let applied = applied_versions(conn)?;
    let Some(prefix_len) = permuted_history(&applied, set) else {
        return Ok(());
    };

    let expected = expected_schema(set[..prefix_len].iter().map(|migration| migration.sql))?;
    if *product_schema(conn)? != *expected {
        return Err(incompatible(build, conn));
    }

    let mut applied_at = conn
        .prepare("SELECT applied_at FROM schema_migrations ORDER BY applied_at, rowid")?
        .query_map([], |row| row.get::<_, i64>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    applied_at.sort_unstable();

    conn.execute("DELETE FROM schema_migrations", [])?;
    for (migration, applied_at) in set[..prefix_len].iter().zip(applied_at) {
        conn.execute(
            "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, ?2)",
            (migration.version(), applied_at),
        )?;
    }
    Ok(())
}

fn permuted_history(applied: &[String], set: &[Migration]) -> Option<usize> {
    if applied.len() > set.len() {
        return None;
    }
    let canonical = set[..applied.len()]
        .iter()
        .map(Migration::version)
        .collect::<Vec<_>>();
    if applied == canonical {
        return None;
    }

    let mut applied_names = applied
        .iter()
        .map(|version| {
            MigrationId::parse_version(version)?;
            version.split_once('_').map(|(_, name)| name)
        })
        .collect::<Option<Vec<_>>>()?;
    let mut canonical_names = set[..applied.len()]
        .iter()
        .map(|migration| {
            migration
                .version
                .split_once('_')
                .map_or(migration.version, |(_, name)| name)
        })
        .collect::<Vec<_>>();
    applied_names.sort_unstable();
    canonical_names.sort_unstable();
    (applied_names == canonical_names).then_some(applied.len())
}

/// Rewrite a pre-namespace baseline stamp to its release-scoped id. The bytes on
/// disk are the same file, so no product data moves; only the ledger row changes.
fn adopt_legacy_baseline(
    build: &MigrationBuild,
    conn: &rusqlite::Connection,
    set: &[Migration],
) -> StoreResult<()> {
    if applied_versions(conn)?.as_slice() != [LEGACY_BASELINE_VERSION] {
        return Ok(());
    }
    let Some(baseline) = set.first() else {
        return Err(incompatible(build, conn));
    };
    conn.execute(
        "UPDATE schema_migrations SET version = ?1 WHERE version = ?2",
        [baseline.version(), LEGACY_BASELINE_VERSION.to_string()],
    )?;
    Ok(())
}

/// Converge the one known branch-local history that reached production before
/// `0.11.008_interactive_handoffs` shipped. Product schema must exactly match
/// the claimed divergent prefix before any ledger identity is rewritten.
fn adopt_divergent_history(
    build: &MigrationBuild,
    conn: &rusqlite::Connection,
    set: &[Migration],
) -> StoreResult<()> {
    let applied = applied_versions(conn)?;
    let Some((canonical_start, divergent_len)) = divergent_history(&applied, set) else {
        return Ok(());
    };

    validate_divergent_schema(build, conn, set, canonical_start, divergent_len)?;

    let divergent_versions = DIVERGENT_MIGRATIONS[..divergent_len]
        .iter()
        .map(Migration::version)
        .collect::<Vec<_>>();
    let applied_at = divergent_versions
        .iter()
        .map(|version| {
            conn.query_row(
                "SELECT applied_at FROM schema_migrations WHERE version = ?1",
                [version],
                |row| row.get::<_, i64>(0),
            )
        })
        .collect::<Result<Vec<_>, _>>()?;

    for version in &divergent_versions {
        conn.execute(
            "DELETE FROM schema_migrations WHERE version = ?1",
            [version],
        )?;
    }

    let interactive = &set[canonical_start];
    conn.execute_batch(interactive.sql)?;
    conn.execute(
        "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, ?2)",
        (interactive.version(), applied_at[0]),
    )?;

    for (offset, applied_at) in applied_at.into_iter().enumerate() {
        conn.execute(
            "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, ?2)",
            (set[canonical_start + offset + 1].version(), applied_at),
        )?;
    }
    Ok(())
}

fn divergent_history(applied: &[String], set: &[Migration]) -> Option<(usize, usize)> {
    let canonical = set.iter().map(Migration::version).collect::<Vec<_>>();
    let canonical_start = canonical
        .iter()
        .position(|version| version == CONVERGED_VERSIONS[0])?;
    if canonical.len() < canonical_start + CONVERGED_VERSIONS.len()
        || !canonical[canonical_start..canonical_start + CONVERGED_VERSIONS.len()]
            .iter()
            .map(String::as_str)
            .eq(CONVERGED_VERSIONS.iter().copied())
        || applied.len() <= canonical_start
        || applied.len() > canonical_start + DIVERGENT_MIGRATIONS.len()
        || applied[..canonical_start] != canonical[..canonical_start]
    {
        return None;
    }

    let divergent_len = applied.len() - canonical_start;
    let divergent = DIVERGENT_MIGRATIONS[..divergent_len]
        .iter()
        .map(Migration::version)
        .collect::<Vec<_>>();
    (applied[canonical_start..] == divergent).then_some((canonical_start, divergent_len))
}

fn validate_divergent_schema(
    build: &MigrationBuild,
    conn: &rusqlite::Connection,
    set: &[Migration],
    canonical_start: usize,
    divergent_len: usize,
) -> StoreResult<()> {
    let expected = expected_schema(
        set[..canonical_start]
            .iter()
            .chain(&DIVERGENT_MIGRATIONS[..divergent_len])
            .map(|migration| migration.sql),
    )?;
    if *product_schema(conn)? != *expected {
        return Err(incompatible(build, conn));
    }
    Ok(())
}

/// The migrations still to run, given what the database has already applied.
///
/// A history extending `set` owes nothing if this build meets every reader
/// floor in the tail. Otherwise the applied versions must be exactly the
/// leading run of `set`: a database that skipped a migration, or that carries one
/// this binary does not know, cannot be brought forward by running the tail.
///
/// An unknown released id or slug came from a newer lf. Anything else — the flat
/// ledger of the pre-loop store, abandoned when the runtime collapsed to waves,
/// projects, and tasks — is simply not our database.
fn pending_migrations<'a>(
    build: &MigrationBuild,
    conn: &rusqlite::Connection,
    applied: &[String],
    set: &'a [Migration],
) -> StoreResult<&'a [Migration]> {
    if applied
        .iter()
        .zip(set)
        .all(|(version, migration)| version == migration.version)
    {
        if applied.len() > set.len() {
            refuse_unmet_reader_floor(Some(build), conn, set)?;
            return Ok(&[]);
        }
        return Ok(&set[applied.len()..]);
    }
    let Some(version) = applied
        .iter()
        .find(|v| migration_by_version(set, v).is_none())
    else {
        return Err(incompatible(build, conn));
    };
    if MigrationId::parse_version(version).is_none() && !super::migration_catalog::is_slug(version)
    {
        return Err(incompatible(build, conn));
    }
    Err(StoreError::InvalidData(format!(
        "database migration {version} is unknown to lf {} (latest known {}); a newer lf migrated this store; run `lf install`",
        build.version,
        set.last().map_or("none", |m| m.version)
    )))
}

/// Migrations an installed candidate would apply. Ordinary readers can use a
/// store beyond their catalogue, but promoting such a build would go backwards.
pub fn pending_install_migrations(
    build: &MigrationBuild,
    conn: &rusqlite::Connection,
) -> StoreResult<&'static [Migration]> {
    if !has_ledger(conn)? {
        return Ok(MIGRATIONS);
    }
    let applied = applied_versions(conn)?;
    let pending = pending_migrations(build, conn, &applied, MIGRATIONS)?;
    if applied.len() > MIGRATIONS.len() {
        return Err(StoreError::InvalidData(format!(
            "store has applied migrations unknown to this build ({}). Candidate knows through {}",
            applied[MIGRATIONS.len()..].join(", "),
            latest_known_version(),
        )));
    }
    Ok(pending)
}

/// One row, however many tables: every open asks this, so it never lists them.
fn user_table_count(conn: &rusqlite::Connection) -> StoreResult<i64> {
    Ok(conn.query_row(
        "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
        [],
        |row| row.get(0),
    )?)
}

fn has_table(conn: &rusqlite::Connection, name: &str) -> StoreResult<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [name],
        |row| row.get(0),
    )?)
}

fn has_ledger(conn: &rusqlite::Connection) -> StoreResult<bool> {
    has_table(conn, "schema_migrations")
}

/// Applied versions in the order they were applied. Sorting by the version string
/// would be wrong — `0.10.001` sorts before `0.9.001` lexically — and the ledger
/// records application order, which is the order that matters.
fn applied_versions(conn: &rusqlite::Connection) -> StoreResult<Vec<String>> {
    let mut statement =
        conn.prepare("SELECT version FROM schema_migrations ORDER BY applied_at, rowid")?;
    let rows = statement.query_map([], |row| row.get(0))?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

// -- Validation ---------------------------------------------------------------

/// Every version appears once. `build.rs` orders the catalog; a malformed set is
/// a programmer error caught by the tests, never a condition a user can create.
pub fn validate_set(set: &[Migration]) -> Result<(), String> {
    for (index, migration) in set.iter().enumerate() {
        if migration_by_version(&set[..index], migration.version).is_some() {
            return Err(format!("migration {} appears twice", migration.version));
        }
    }
    Ok(())
}

/// A database matches only if its complete product schema matches the schema the
/// migration chain builds. Names alone miss type, constraint, index, trigger,
/// and foreign-key drift.
fn matches_schema(conn: &rusqlite::Connection, set: &[Migration]) -> StoreResult<bool> {
    let expected = expected_schema(set.iter().map(|migration| migration.sql))?;
    Ok(*product_schema(conn)? == *expected)
}

/// Offline data repairs must know every table and trigger in the store.
pub(crate) fn current_schema(conn: &rusqlite::Connection) -> StoreResult<bool> {
    matches_schema(conn, MIGRATIONS)
}

fn validate_schema(
    build: &MigrationBuild,
    conn: &rusqlite::Connection,
    set: &[Migration],
) -> StoreResult<()> {
    if !matches_schema(conn, set)? {
        return Err(incompatible(build, conn));
    }
    Ok(())
}

/// Validate what this build's catalog says the applied history built. A store a
/// newer build extended has no schema this catalog can name. For that case
/// pending_migrations already checked the unknown tail's reader floors.
fn validate_applied_schema(
    build: &MigrationBuild,
    conn: &rusqlite::Connection,
    set: &[Migration],
    applied: &[String],
) -> StoreResult<()> {
    match set.get(..applied.len()) {
        Some(known) => validate_schema(build, conn, known),
        None => Ok(()),
    }
}

/// Cache the immutable reference derived from this build's ordered SQL. Every
/// caller still compares it against the live schema, which `product_schema`
/// serves per file and schema cookie; no comparison result is cached.
fn expected_schema(
    sql: impl IntoIterator<Item = &'static str>,
) -> StoreResult<Arc<[ProductSchemaObject]>> {
    type References = HashMap<Vec<&'static str>, Arc<[ProductSchemaObject]>>;
    static REFERENCES: OnceLock<Mutex<References>> = OnceLock::new();
    let sql: Vec<_> = sql.into_iter().collect();
    let mut references = REFERENCES
        .get_or_init(|| {
            let canonical: Vec<ProductSchemaObject> = serde_json::from_str(include_str!(concat!(
                env!("OUT_DIR"),
                "/canonical_schema.json"
            )))
            .expect("build-generated canonical schema is valid");
            Mutex::new(HashMap::from([(
                MIGRATIONS.iter().map(|migration| migration.sql).collect(),
                canonical.into(),
            )]))
        })
        .lock()
        .expect("schema reference cache poisoned");
    if let Some(schema) = references.get(&sql) {
        return Ok(Arc::clone(schema));
    }
    let expected = rusqlite::Connection::open_in_memory()?;
    expected.execute_batch(
        "CREATE TABLE schema_migrations (
            version TEXT PRIMARY KEY,
            applied_at INTEGER NOT NULL
        );",
    )?;
    for statement in &sql {
        expected.execute_batch(statement)?;
    }
    let schema = product_schema(&expected)?;
    references.insert(sql, Arc::clone(&schema));
    Ok(schema)
}

/// The highest migration the database has applied — a release-scoped version
/// string such as `0.10.001_initial`.
pub fn latest_version_sqlite(
    build: &MigrationBuild,
    conn: &rusqlite::Connection,
) -> StoreResult<String> {
    let applied = applied_versions(conn)?;
    if !pending_migrations(build, conn, &applied, MIGRATIONS)?.is_empty() {
        return Err(incompatible(build, conn));
    }
    validate_applied_schema(build, conn, MIGRATIONS, &applied)?;
    applied
        .last()
        .cloned()
        .ok_or_else(|| incompatible(build, conn))
}

pub fn latest_known_version() -> String {
    MIGRATIONS
        .last()
        .map(Migration::version)
        .unwrap_or_else(|| "none".to_string())
}

pub fn latest_applied_version_sqlite(conn: &rusqlite::Connection) -> StoreResult<Option<String>> {
    if !has_ledger(conn)? {
        return Ok(None);
    }
    Ok(ledger_head(conn).optional()?)
}

fn ledger_head(conn: &rusqlite::Connection) -> rusqlite::Result<String> {
    conn.query_row(
        "SELECT version FROM schema_migrations ORDER BY applied_at DESC, rowid DESC LIMIT 1",
        [],
        |row| row.get(0),
    )
}

/// Whether this database still owes migration work.
///
/// An uninitialized database owes all of it — no user tables, or an empty
/// `schema_migrations` as its only table. Neither is "nothing to do"; only a
/// current schema is.
pub fn requires_migration_sqlite(
    build: &MigrationBuild,
    conn: &rusqlite::Connection,
) -> StoreResult<bool> {
    _read_snapshot(conn, |conn| {
        if !has_ledger(conn)? {
            return if user_table_count(conn)? == 0 {
                Ok(true)
            } else {
                Err(incompatible(build, conn))
            };
        }
        let applied = applied_versions(conn)?;
        if applied.is_empty() && user_table_count(conn)? == 1 {
            return Ok(true);
        }
        if applied.as_slice() == [LEGACY_BASELINE_VERSION] {
            return Ok(true);
        }
        if divergent_history(&applied, MIGRATIONS).is_some() {
            return Ok(true);
        }
        if permuted_history(&applied, MIGRATIONS).is_some() {
            return Ok(true);
        }
        Ok(!pending_migrations(build, conn, &applied, MIGRATIONS)?.is_empty())
    })
}

/// A history or schema no build of this catalog produced. The data is still
/// someone's: name the builds that can open it and never suggest deletion.
fn incompatible(build: &MigrationBuild, conn: &rusqlite::Connection) -> StoreError {
    let keep = match last_migrated_by(conn) {
        Some(build) => {
            format!("keep loopflow.db: it was last migrated by lf {build}. Open it with that build")
        }
        None => "keep loopflow.db and open it with the lf that last migrated it".to_string(),
    };
    StoreError::InvalidData(format!(
        "this Loopflow database's migration history or schema differs from lf {} (latest known {}); \
         {keep}, or run `lf install`",
        build.version,
        latest_known_version(),
    ))
}

/// The build that wrote the ledger's newest row, when it recorded itself. A
/// ledger without provenance columns fails the query and names no build.
fn last_migrated_by(conn: &rusqlite::Connection) -> Option<String> {
    let (version, revision): (Option<String>, Option<String>) = conn
        .query_row(
            "SELECT package_version, source_revision FROM schema_migrations
             ORDER BY applied_at DESC, rowid DESC LIMIT 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .ok()?;
    let version = version?;
    Some(match revision.filter(|revision| revision != "unknown") {
        Some(revision) => format!("{version} ({})", revision.get(..9).unwrap_or(&revision)),
        None => version,
    })
}

#[cfg(any(test, feature = "test-support"))]
pub fn canonical_fixture(
    observers: &MigrationObservers<'_>,
    build: &MigrationBuild<'_>,
) -> (tempfile::TempDir, rusqlite::Connection) {
    let home = tempfile::tempdir().unwrap();
    let conn = rusqlite::Connection::open(home.path().join("loopflow.db")).unwrap();
    let frontier = MIGRATIONS
        .iter()
        .position(|migration| migration_contains(migration, "canonical_structured_ids"))
        .expect("focused tests run against the materialized release");
    apply_set(
        observers,
        build,
        &conn,
        &MIGRATIONS[..frontier],
        &mut Vec::new(),
    )
    .unwrap();
    conn.execute_batch(include!(concat!(env!("OUT_DIR"), "/canonical_fixture.rs")))
        .unwrap();
    (home, conn)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::has_table;
    use rusqlite::OptionalExtension;

    use super::apply_newer_migration;
    use super::{
        applied_versions, apply_set, apply_sqlite_with_backup, backup_before_migration,
        latest_applied_version_sqlite, latest_known_version, latest_version_sqlite,
        migration_checksum, pending_migrations, product_schema, prune_migration_backups,
        requires_migration_sqlite, validate_foreign_keys, validate_persisted_json, validate_schema,
        validate_set, validate_sqlite, validate_sqlite_schema, Migration, MigrationId,
        DIVERGENT_MIGRATIONS, MIGRATIONS,
    };

    use super::fixtures::{
        apply_before_migration, apply_pending_migrations, migration_section_sql, section,
        upgrade_from_migration,
    };
    use crate::test_fixture::{build, observers};

    fn apply_sqlite(conn: &rusqlite::Connection) -> crate::StoreResult<()> {
        super::apply_sqlite(&build(), conn, &observers())
    }

    #[test]
    fn supplied_upgrade_observations_keep_transaction_order_and_skip_preview_export() {
        use super::{MigrationObservers, MigrationPurpose};
        use std::cell::Cell;

        let exports = Cell::new(0);
        let export = |conn: &rusqlite::Connection, _: &mut Vec<std::fs::File>| {
            assert!(!conn.is_autocommit());
            let value: String =
                conn.query_row("SELECT value FROM export_probe", [], |row| row.get(0))?;
            assert_eq!(value, "before contract");
            assert!(conn.prepare("SELECT replaced FROM export_probe").is_err());
            exports.set(exports.get() + 1);
            Ok(())
        };
        let process = |_: Option<&std::path::Path>, _: &super::MigrationProcess| unreachable!();
        let observers = MigrationObservers {
            export_contract: &export,
            process_evidence: &process,
        };
        let set = [baseline(), Migration {
            version: "before_export",
            sql: "CREATE TABLE export_probe(value TEXT); INSERT INTO export_probe VALUES('before contract');",
            merged: true,
        }, Migration {
            version: "settings_authority",
            sql: "ALTER TABLE export_probe RENAME COLUMN value TO replaced;",
            merged: true,
        }];
        for purpose in [MigrationPurpose::Upgrade, MigrationPurpose::Preview] {
            let conn = open();
            super::_migration_transaction(&conn, |conn, guards| {
                super::apply_set_with_purpose(&build(), conn, &set, guards, purpose, &observers)
            })
            .unwrap();
            let value: String = conn
                .query_row("SELECT replaced FROM export_probe", [], |row| row.get(0))
                .unwrap();
            assert_eq!(value, "before contract");
        }
        assert_eq!(exports.get(), 1);
    }

    const GATE_PROPOSAL_REPAIR_NAME: &str = "repair_legacy_task_gate_proposals";
    const LEGACY_TASK_FLOW_REPAIR_NAME: &str = "repair_legacy_task_flow";
    const TURN_USAGE_SAMPLES_NAME: &str = "add_turn_usage_samples";
    const REPOSITORY_OWNED_WAVES_NAME: &str = "repository_owned_waves";
    const REMOVE_TASK_LIFECYCLE_OUTCOME_NAME: &str = "remove_task_lifecycle_outcome";
    const RUN_IDENTITY_NAME: &str = "run_identity";

    /// Stand-ins for migrations that have not merged yet.
    const SECOND_IN_SAME_MINOR: Migration = Migration {
        version: "add_note",
        sql: "ALTER TABLE waves ADD COLUMN note TEXT;",
        merged: true,
    };
    const FIRST_IN_NEXT_MINOR: Migration = Migration {
        version: "add_colour",
        sql: "ALTER TABLE waves ADD COLUMN colour TEXT;",
        merged: true,
    };

    /// A migration's name: a slug, or a released batch's name after its id.
    fn name_of(migration: &Migration) -> &'static str {
        migration
            .version
            .split_once('_')
            .filter(|_| MigrationId::parse_version(migration.version).is_some())
            .map_or(migration.version, |(_, name)| name)
    }

    fn open() -> rusqlite::Connection {
        rusqlite::Connection::open_in_memory().unwrap()
    }

    #[test]
    fn retire_daily_usage_rollups_restages_edits_after_a_lost_receipt() {
        use loopflow_model::{durable::MachineId, plan::SyncScope};
        use rusqlite::{params, Connection};

        let dir = tempfile::tempdir().unwrap();
        let migration = "retire_daily_usage_rollups";
        let scope = SyncScope::personal_root();
        let root = scope.channel_id();
        let before = |name: &str| {
            let path = dir.path().join(name);
            let conn = Connection::open(&path).unwrap();
            apply_before_migration(&observers(), &build(), &conn, migration);
            let machine = conn
                .query_row("SELECT id FROM machines WHERE is_local=1", [], |r| {
                    r.get::<_, String>(0)
                })
                .unwrap();
            conn.execute(
                r#"INSERT INTO work_settings(work_id,key,value_json,updated_at)
                   VALUES(?1,'agent','"old"',1)"#,
                [root],
            )
            .unwrap();
            (path, conn, MachineId::parse(&machine).unwrap())
        };
        let (spoke_path, spoke, sender) = before("spoke");
        let (hub_path, hub, peer) = before("hub");
        for conn in [&spoke, &hub] {
            conn.execute(
                "INSERT INTO usage_hourly_rollups(machine_id,hour,work_id,skill,agent,
                    turn_count,priced_turns,metered_turns,input_tokens,cached_input_tokens,
                    cache_write_tokens,output_tokens,reasoning_tokens,updated_at)
                 VALUES(?1,'2026-12-05T13:00:00Z',?2,'','',1,0,0,0,0,0,0,0,1)",
                params![sender.as_str(), root],
            )
            .unwrap();
        }
        // Sequence 7 arrived, but the spoke edited both surviving records
        // before hearing that the Hub refused the daily one.
        hub.execute(
            r#"INSERT INTO plan_received VALUES(?1,?2,7,
            '[{"kind":"usage_daily_rollup","id":"daily","reason":"refused"}]')"#,
            params![root, sender.as_str()],
        )
        .unwrap();
        spoke.execute(r#"INSERT INTO plan_outgoing VALUES
            (?1,?2,7,'{"records":[{"kind":"work_setting"},{"kind":"usage_daily_rollup"},{"kind":"usage_hourly_rollup"}],"next":null}'),
            ('repo',?2,8,'{"records":[],"next":null}')"#, params![root,peer.as_str()]).unwrap();
        spoke.execute("INSERT INTO plan_unsent VALUES
            ('personal','usage_daily_rollups','daily','usage_rollup'),
            ('personal','work_settings',?1||':agent','value'),
            ('personal','usage_hourly_rollups',json_array(?2,'2026-12-05T13:00:00Z',?1,'',''),'usage_hourly_rollup')",params![root,sender.as_str()]).unwrap();
        spoke
            .execute_batch(
                r#"INSERT INTO plan_changes(repo,owner_table,owner_id)
            SELECT repo,owner_table,owner_id FROM plan_unsent;
            UPDATE work_settings SET value_json='"new"' WHERE key='agent';
            UPDATE usage_hourly_rollups SET turn_count=2;"#,
            )
            .unwrap();

        for conn in [&spoke, &hub] {
            upgrade_from_migration(&observers(), &build(), conn, migration);
            assert_eq!(
                conn.query_row("SELECT protocol_version FROM plan_epoch", [], |r| r
                    .get::<_, i64>(0))
                    .unwrap(),
                7
            );
        }
        assert_eq!(
            spoke
                .query_row(
                    "SELECT page FROM plan_outgoing WHERE repository_id='repo'",
                    [],
                    |r| r.get::<_, String>(0)
                )
                .unwrap(),
            r#"{"records":[],"next":null}"#
        );
        assert_eq!(
            spoke
                .query_row(
                    "SELECT count(*) FROM plan_changes WHERE owner_table='usage_daily_rollups'",
                    [],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
            0
        );
        let source = crate::test_fixture::open(&spoke_path).unwrap();
        let target = crate::test_fixture::open(&hub_path).unwrap();
        let (upload, _) = source
            .stage_plan_upload("personal", &scope, peer.as_str(), None, usize::MAX)
            .unwrap()
            .unwrap();
        assert_eq!(upload.sender_seq, 8);
        assert_eq!(upload.records.len(), 2);
        let receipt = target
            .receive_plan_upload("personal", &upload, &Default::default(), None)
            .unwrap();
        assert!(receipt.is_empty());
        source
            .acknowledge_plan_upload(
                "personal",
                &scope,
                peer.as_str(),
                upload.sender_seq,
                &receipt,
            )
            .unwrap();
        assert!(source
            .stage_plan_upload("personal", &scope, peer.as_str(), None, usize::MAX)
            .unwrap()
            .is_none());
        for conn in [&spoke, &hub] {
            assert_eq!(
                conn.query_row(
                    "SELECT value_json FROM work_settings WHERE key='agent'",
                    [],
                    |r| r.get::<_, String>(0)
                )
                .unwrap(),
                r#""new""#
            );
            assert_eq!(
                conn.query_row("SELECT turn_count FROM usage_hourly_rollups", [], |r| r
                    .get::<_, i64>(0))
                    .unwrap(),
                2
            );
        }
    }

    #[test]
    fn planning_epoch_boundaries_match_the_protocol() {
        use super::{catalog_planning_epoch, INITIAL_PLANNING_EPOCH, PLANNING_EPOCH_MIGRATIONS};

        let mut previous = None;
        let mut previous_epoch = INITIAL_PLANNING_EPOCH;
        for &(name, epoch) in PLANNING_EPOCH_MIGRATIONS {
            let index = section(name).index;
            // Multiple boundaries can be folded into the same released batch.
            assert!(previous.is_none_or(|previous| previous <= index), "{name}");
            assert!(previous_epoch < epoch, "{name}");
            previous = Some(index);
            previous_epoch = epoch;
        }
        assert_eq!(
            catalog_planning_epoch(),
            loopflow_model::plan::PLAN_PROTOCOL_VERSION
        );
    }

    #[test]
    fn planning_epoch_changes_with_the_applied_boundaries() {
        use super::store_planning_epoch;

        let empty_ledger = open();
        empty_ledger
            .execute_batch("CREATE TABLE schema_migrations (version TEXT PRIMARY KEY)")
            .unwrap();
        assert_eq!(store_planning_epoch(&empty_ledger).unwrap(), None);
        let conn = open();
        assert_eq!(store_planning_epoch(&conn).unwrap(), None);
        apply_before_migration(&observers(), &build(), &conn, "unify_work_tree");
        assert_eq!(store_planning_epoch(&conn).unwrap(), Some(1));

        let conn = open();
        let &(boundary, epoch) = super::PLANNING_EPOCH_MIGRATIONS.last().unwrap();
        apply_before_migration(&observers(), &build(), &conn, boundary);
        // If boundaries ship in one batch, its ledger row marks all of them.
        let before = super::PLANNING_EPOCH_MIGRATIONS
            .iter()
            .filter(|(name, _)| section(name).index < section(boundary).index)
            .map(|(_, epoch)| *epoch)
            .max()
            .unwrap_or(super::INITIAL_PLANNING_EPOCH);
        assert_eq!(store_planning_epoch(&conn).unwrap(), Some(before));
        upgrade_from_migration(&observers(), &build(), &conn, boundary);
        assert_eq!(store_planning_epoch(&conn).unwrap(), Some(epoch));
        apply_newer_migration(
            &observers(),
            &build(),
            &conn,
            "CREATE TABLE unrelated (id INTEGER);",
        )
        .unwrap();
        assert_eq!(store_planning_epoch(&conn).unwrap(), Some(epoch));
    }

    #[test]
    fn work_local_backfills_overlapping_and_independent_machine_facts() {
        let conn = open();
        let slug = "single_writer_run_session_steer_move";
        apply_before_migration(&observers(), &build(), &conn, slug);
        conn.execute_batch(r#"
            INSERT INTO repository_plans(id,repo,selected) VALUES('repo_11111111111111111111111111111111','/repo',1);
            INSERT INTO tasks(id,repository_id,issue_identifier,created_at) VALUES
                ('task_11111111111111111111111111111111','repo_11111111111111111111111111111111','PROOF-1',1),
                ('task_22222222222222222222222222222222','repo_11111111111111111111111111111111','PROOF-2',1),
                ('task_33333333333333333333333333333333','repo_11111111111111111111111111111111','PROOF-3',1);
            INSERT INTO work_pins(work_id,pinned_at) VALUES
                ('task_11111111111111111111111111111111',10);
            INSERT INTO task_pauses(task_id,paused_at,paused_by,stopping_sessions) VALUES
                ('task_11111111111111111111111111111111',20,'{"kind":"person","name":"Ada"}','[{"session":123,"members":[[123,456]]}]');
            INSERT INTO task_completion_requests(task_id,request,error) VALUES
                ('task_11111111111111111111111111111111',30,'Merge required'),
                ('task_22222222222222222222222222222222',31,NULL);
        "#).unwrap();
        upgrade_from_migration(&observers(), &build(), &conn, slug);

        let facts: Vec<serde_json::Value> = conn
            .prepare("SELECT json_array(open_at,paused_at,json_extract(paused_by,'$.name'),
                       json_extract(stopping_sessions,'$[0].session'),completion_request,completion_error)
                      FROM work_local ORDER BY work_id")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .map(|row| serde_json::from_str(&row.unwrap()).unwrap())
            .collect();
        assert_eq!(
            facts,
            [
                serde_json::json!([10, 20, "Ada", 123, 30, "Merge required"]),
                serde_json::json!([null, null, null, null, 31, null]),
            ],
        );
    }

    #[test]
    fn work_moves_name_each_move_and_carry_its_id_in_the_sent_packet() {
        let conn = open();
        let slug = "single_writer_run_session_steer_move";
        apply_before_migration(&observers(), &build(), &conn, slug);
        conn.execute_batch(r#"
            INSERT INTO repository_plans(id,repo,selected) VALUES('repo_11111111111111111111111111111111','/repo',1);
            INSERT INTO tasks(id,repository_id,issue_identifier,created_at) VALUES
                ('task_11111111111111111111111111111111','repo_11111111111111111111111111111111','PROOF-1',1);
            INSERT INTO task_moves(task_id,from_machine_id,to_machine_id,state,at,claim_id,payload) VALUES
                ('task_11111111111111111111111111111111','home_a','home_b','arrived',5,NULL,NULL),
                ('task_11111111111111111111111111111111','home_b','home_c','sent',9,'own_1','{"task":{"task_id":"t"}}');
        "#).unwrap();
        upgrade_from_migration(&observers(), &build(), &conn, slug);

        let rows: Vec<(String, String, Option<String>, Option<String>)> = conn
            .prepare(
                "SELECT move_id,state,packet_json,arrival_receipt_json FROM work_moves ORDER BY id",
            )
            .unwrap()
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let [(arrived, _, None, Some(receipt)), (sent, state, Some(packet), None)] = &rows[..]
        else {
            panic!("{rows:?}");
        };
        assert_eq!(state, "sent");
        assert_ne!(arrived, sent);
        loopflow_model::durable::MoveId::parse(sent).unwrap();
        let receipt: serde_json::Value = serde_json::from_str(receipt).unwrap();
        assert_eq!(receipt["move_id"], arrived.as_str());
        assert_eq!(receipt["to_machine_id"], "home_b");
        let packet: serde_json::Value = serde_json::from_str(packet).unwrap();
        assert_eq!(packet["task"]["move_id"], sent.as_str());
    }

    #[test]
    fn session_threads_backfill_to_latest_active_owner_and_keep_recording_inputs() {
        let conn = open();
        let slug = "single_writer_run_session_steer_move";
        apply_before_migration(&observers(), &build(), &conn, slug);
        conn.execute_batch(
            "INSERT INTO agent_sessions(id,title,title_source,input_published,cwd,created_at,provider,provider_thread,completed_at) VALUES
                ('early','t','generated',0,'/',10,'claude','shared',NULL),
                ('late','t','generated',0,'/',20,'claude','shared',NULL),
                ('closed','t','generated',0,'/',30,'claude','shared',40),
                ('solo','t','generated',0,'/',30,'codex','own',NULL);
             INSERT INTO session_events(session_id,kind,receipt_key,provider_thread,observed_at,payload)
             VALUES('early','captured','pre-upgrade','input-only',10,'{\"provider\":\"pi\"}');",
        ).unwrap();
        upgrade_from_migration(&observers(), &build(), &conn, slug);
        let owner = |provider: &str, thread: &str| -> String {
            conn.query_row(
                "SELECT session_id FROM session_threads WHERE provider=?1 AND provider_thread=?2",
                [provider, thread],
                |row| row.get(0),
            )
            .unwrap()
        };
        assert_eq!(owner("claude", "shared"), "late");
        assert_eq!(owner("codex", "own"), "solo");
        assert_eq!(owner("pi", "input-only"), "early");
        assert!(conn
            .execute(
                "UPDATE agent_sessions SET provider='codex',provider_thread='own' WHERE id='early'",
                [],
            )
            .unwrap_err()
            .to_string()
            .contains("another Session"));
        conn.execute_batch(
            "INSERT INTO session_inputs(session_id,receipt_key,provider_thread,observed_at,payload)
             VALUES('early','follows','first',50,'{}');
             UPDATE session_inputs SET provider_thread='next' WHERE receipt_key='follows';
             UPDATE session_inputs SET provider_thread='shared' WHERE receipt_key='follows';
             UPDATE agent_sessions SET provider_thread='shared' WHERE id='solo';",
        )
        .unwrap();
        assert_eq!(owner("claude", "first"), "early");
        assert_eq!(owner("claude", "next"), "early");
        assert_eq!(
            owner("claude", "shared"),
            "late",
            "a recording never takes ownership"
        );
        assert_eq!(
            owner("codex", "shared"),
            "solo",
            "ownership includes the provider"
        );
    }

    #[test]
    fn session_inputs_take_the_captures_and_keep_every_reference_to_them() {
        let conn = open();
        let slug = "single_writer_run_session_steer_move";
        apply_before_migration(&observers(), &build(), &conn, slug);
        conn.execute_batch(
            r#"INSERT INTO agent_sessions(id,title,title_source,input_published,cwd,created_at) VALUES
                ('session','t','generated',1,'/',1);
            INSERT INTO session_events(seq,session_id,kind,receipt_key,observed_at,payload,provider_thread,turn_status) VALUES
                (7,'session','captured','input-1',1,'{"artifact_key":"input-1"}','thread-1','completed');
            INSERT INTO session_events(seq,session_id,kind,receipt_key,observed_at,payload,captured_event,provider_thread,provider_turn) VALUES
                (8,'session','started','',2,'{}',7,'thread-1','turn-1'),
                (9,'session','observed','input-1:manifest.json',3,'{}',7,NULL,NULL);
            UPDATE agent_sessions SET current_capture=7 WHERE id='session';
            INSERT INTO machines(id,created_at,observed_at) VALUES('peer',1,1);
            INSERT INTO machine_records(origin_machine_id,kind,key,row,observed_at) VALUES
                ('peer','session_event','7','{"kind":"captured","session_id":"remote","receipt_key":"remote-input"}',1),
                ('peer','session_event','8','{"kind":"started","session_id":"remote"}',1);"#,
        )
        .unwrap();
        upgrade_from_migration(&observers(), &build(), &conn, slug);

        let input: (i64, String, Option<String>, Option<String>) = conn
            .query_row(
                "SELECT seq,receipt_key,provider_thread,turn_status FROM session_inputs",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(
            input,
            (
                7,
                "input-1".into(),
                Some("thread-1".into()),
                Some("completed".into())
            )
        );
        let events: Vec<(i64, String, Option<i64>)> = conn
            .prepare("SELECT seq,kind,captured_event FROM session_events ORDER BY seq")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            events,
            [
                (8, "started".into(), Some(7)),
                (9, "observed".into(), Some(7))
            ]
        );
        let current: String = conn
            .query_row(
                "SELECT i.receipt_key FROM agent_sessions s JOIN session_inputs i ON i.seq=s.current_capture",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(current, "input-1");
        assert!(conn
            .prepare("PRAGMA foreign_key_check")
            .unwrap()
            .query([])
            .unwrap()
            .next()
            .unwrap()
            .is_none());
        let copies: Vec<String> = conn
            .prepare("SELECT key FROM machine_records ORDER BY key")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(copies, ["8", "input:7"]);
        // Nothing records an input as an event any more, and an input never changes.
        assert!(conn
            .execute(
                "INSERT INTO session_events(session_id,kind,receipt_key,observed_at,payload) VALUES('session','captured','input-2',4,'{}')",
                [],
            )
            .is_err());
        assert!(conn
            .execute("UPDATE session_inputs SET payload='{}' WHERE seq=7", [])
            .unwrap_err()
            .to_string()
            .contains("immutable"));
    }

    #[test]
    fn run_admission_backfills_ids_and_mints_for_released_writers() {
        use loopflow_model::id::{RunId, WorkspaceId};

        let conn = open();
        let slug = "workspace_run_admission";
        apply_before_migration(&observers(), &build(), &conn, slug);
        conn.execute_batch(r#"
            INSERT INTO repository_plans(id,repo,selected) VALUES('repo_11111111111111111111111111111111','/repo',1);
            INSERT INTO tasks(id,repository_id,issue_identifier,created_at) VALUES
                ('task_11111111111111111111111111111111','repo_11111111111111111111111111111111','PROOF-1',1),
                ('task_22222222222222222222222222222222','repo_11111111111111111111111111111111','PROOF-2',1);
        "#).unwrap();
        let insert = |task: &str, path: &str| {
            conn.execute(
                "INSERT INTO task_checkouts(task_id,worktree,branch,base_commit)
                 VALUES (?1,?2,'proof','abc') ON CONFLICT(task_id) DO UPDATE SET worktree=excluded.worktree",
                rusqlite::params![task, path],
            ).unwrap();
            conn.execute(
                r#"INSERT OR REPLACE INTO task_graphs(task_id,graph,step,updated_at) VALUES (?1,'{"name":"proof","steps":[]}','review',2)"#,
                [task],
            ).unwrap();
        };
        let old = "task_11111111111111111111111111111111";
        let new = "task_22222222222222222222222222222222";
        insert(old, "/repo.old");
        upgrade_from_migration(&observers(), &build(), &conn, slug);
        let ids = |task| -> (WorkspaceId, RunId) {
            let (workspace, run): (String, String) = conn.query_row(
                "SELECT c.workspace_id,g.run_id FROM task_checkouts c JOIN task_graphs g USING (task_id)
                 WHERE c.task_id=?1",
                [task], |row| Ok((row.get(0)?, row.get(1)?)),
            ).unwrap();
            (
                WorkspaceId::parse(&workspace).unwrap(),
                RunId::parse(&run).unwrap(),
            )
        };
        let backfilled = ids(old);
        insert(new, "/repo.new");
        let minted = ids(new);
        assert_ne!(backfilled.0, minted.0);
        assert_ne!(backfilled.1, minted.1);
        conn.execute("UPDATE task_graphs SET step='next' WHERE task_id=?1", [old])
            .unwrap();
        assert_eq!(ids(old), backfilled);
        insert(old, "/repo.moved");
        let replaced = ids(old);
        assert_eq!(replaced.0, backfilled.0);
        assert_ne!(replaced.1, backfilled.1);
    }

    #[test]
    fn workspace_delivery_backfill_keeps_identity_and_only_releases_retired_paths() {
        let conn = open();
        let slug = "workspace_delivery";
        apply_before_migration(&observers(), &build(), &conn, slug);
        conn.execute_batch(
            "INSERT INTO repository_plans(id,repo,selected) VALUES
                ('repo_11111111111111111111111111111111','/repo',1),
                ('repo_22222222222222222222222222222222','/repo',0);
             INSERT INTO tasks(id,repository_id,issue_identifier,created_at) VALUES
                ('task_11111111111111111111111111111111','repo_22222222222222222222222222222222','PROOF-1',1),
                ('task_22222222222222222222222222222222','repo_11111111111111111111111111111111','PROOF-2',2),
                ('task_33333333333333333333333333333333','repo_11111111111111111111111111111111','PROOF-3',3);
             INSERT INTO task_checkouts(task_id,worktree,branch,base_commit,workspace_slug) VALUES
                ('task_11111111111111111111111111111111','/repo.retired','parent','base-1','retired'),
                ('task_22222222222222222222222222222222','/repo.missing','child','base-2','missing');
             INSERT INTO task_prs(id,task_id,sequence,slug,branch,base_commit,created_at,updated_at) VALUES
                ('pr_11111111111111111111111111111111','task_11111111111111111111111111111111',1,'retired','parent','base-1',1,1),
                ('pr_33333333333333333333333333333333','task_33333333333333333333333333333333',1,'unplaced','','',3,3);
             UPDATE task_checkouts SET parent_pr_id='pr_11111111111111111111111111111111'
                WHERE branch='child';
             INSERT INTO task_retirements(task_id,completion,checkout,branch,phase) VALUES
                ('task_11111111111111111111111111111111','closed','/repo.retired','parent','retired'),
                ('task_22222222222222222222222222222222','closed','/repo.previous','previous','retired');
             INSERT INTO pr_landings(id,repo,pr_number,worktree,branch,task_id,
                                    requested_head_sha,observed_head_sha,state,generation,created_at,updated_at)
             VALUES ('landing_11111111111111111111111111111111','proof/repo',1,'/repo.retired','parent',
                     'task_11111111111111111111111111111111','a','a','closed',1,1,1),
                    ('landing_22222222222222222222222222222222','proof/repo',2,'/repo.previous','previous',
                     'task_22222222222222222222222222222222','b','b','closed',1,1,1);
             INSERT INTO ci_incidents(identity,landing_id,task_id,pr_id,repo,pr_number,failed_head_sha,
                                     failure_set_json,poll_observed_at,claimed_landing_generation,created_at,updated_at)
             VALUES ('github:ci:proof/repo:1:a:checks#2','landing_11111111111111111111111111111111',
                     'task_11111111111111111111111111111111','pr_11111111111111111111111111111111',
                     'proof/repo',1,'a','[]',1,1,1,1);",
        )
        .unwrap();

        upgrade_from_migration(&observers(), &build(), &conn, slug);

        let selected = crate::sqlite::repositories::repository_id_in(&conn, "/repo")
            .unwrap()
            .unwrap();
        assert_eq!(selected.as_str(), "repo_11111111111111111111111111111111");
        let preserved: i64 = conn
            .query_row(
                "SELECT count(*) FROM workspaces w JOIN task_checkouts c ON w.id=c.workspace_id
                 JOIN tasks t ON t.id=c.task_id WHERE w.work_id=t.id AND w.repo_id=t.repository_id
                 AND w.path=c.worktree AND w.branch=c.branch AND w.base_commit=c.base_commit
                 AND w.slug=c.workspace_slug",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(preserved, 2);
        let delivery: (String, String, String, i64, String) = conn
            .query_row(
                "SELECT p.id, c.pull_request_id, c.landing_id, c.claimed_landing_generation, c.identity
             FROM workspaces child JOIN pull_requests p ON p.id=child.parent_pr_id
             JOIN workspaces parent ON parent.id=p.workspace_id
             JOIN ci_incidents c ON c.pull_request_id=p.id
             WHERE child.path='/repo.missing' AND parent.path='/repo.retired'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
        assert_eq!(delivery.0, "pr_11111111111111111111111111111111");
        assert_eq!(delivery.1, delivery.0);
        assert_eq!(delivery.2, "landing_11111111111111111111111111111111");
        assert_eq!(delivery.3, 1);
        assert_eq!(
            delivery.4,
            format!("landing:{}:github:ci:proof/repo:1:a:checks#2", delivery.2)
        );
        let unplaced: Option<String> = conn.query_row(
            "SELECT workspace_id FROM pull_requests WHERE id='pr_33333333333333333333333333333333'",
            [], |r| r.get(0),
        ).unwrap();
        assert_eq!(unplaced, None, "history cannot mint a checkout");
        validate_foreign_keys(&conn).unwrap();
        let stack: (String, String) = conn
            .query_row(
                "SELECT stack_parent_work_id, stack_parent_branch FROM workspaces
                 WHERE path='/repo.missing' AND ended_at IS NULL",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(stack.0, "task_11111111111111111111111111111111");
        assert_eq!(stack.1, "parent");
        let landing_workspace: (Option<String>, Option<String>, String) = conn
            .query_row(
                "SELECT (SELECT workspace_id FROM pr_landings WHERE pr_number=1),
                    (SELECT workspace_id FROM pr_landings WHERE pr_number=2),
                    (SELECT id FROM workspaces WHERE path='/repo.retired')",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(landing_workspace.0.as_ref(), Some(&landing_workspace.2));
        assert!(
            landing_workspace.1.is_none(),
            "a different checkout must not be inferred"
        );
        let claim = |path| {
            conn.execute(
                "INSERT INTO workspaces(id,repo_id,path,branch,base_commit,slug,created_at)
                 VALUES (?1,?2,?3,'new','base-3','new',unixepoch())",
                rusqlite::params![
                    loopflow_model::id::WorkspaceId::new().as_str(),
                    selected.as_str(),
                    path
                ],
            )
        };
        assert!(
            claim("/repo.missing").is_err(),
            "an unretired Task retains its path"
        );
        assert_eq!(claim("/repo.retired").unwrap(), 1);
        assert!(
            claim("/repo.retired").is_err(),
            "only one live checkout per path"
        );
    }

    #[test]
    fn unify_work_tree_keeps_pending_completion_without_a_checkout() {
        use crate::sqlite::SqliteStore;

        use loopflow_model::id::WorkId;

        let conn = open();
        let slug = "unify_work_tree";
        apply_before_migration(&observers(), &build(), &conn, slug);
        conn.execute_batch(include_str!(
            "../tests/fixtures/migrations/unify_work_tree_seed.sql"
        ))
        .unwrap();
        let placed = WorkId::parse("task_11111111111111111111111111111111").unwrap();
        let pending = WorkId::parse("task_22222222222222222222222222222222").unwrap();
        conn.execute(
            "UPDATE tasks SET issue_description='',updated_at=created_at",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO task_events(id,task_id,kind_json,created_at)
             VALUES(42,?1,'{\"kind\":\"completion_requested\",\"reason\":null}',7)",
            [pending.as_str()],
        )
        .unwrap();
        conn.execute(
            "UPDATE tasks SET workspace_slug='held-work' WHERE id=?1",
            [placed.as_str()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO task_checkouts(task_id,worktree,branch) VALUES(?1,'/repo.held','branch')",
            [placed.as_str()],
        )
        .unwrap();
        conn.execute(
            "UPDATE tasks SET completion_request=42,completion_error='Waiting for merge' WHERE id=?1",
            [pending.as_str()],
        )
        .unwrap();

        upgrade_from_migration(&observers(), &build(), &conn, slug);
        let store = SqliteStore::from_fixture_connection(conn, crate::test_fixture::key);
        assert_eq!(
            store.task(&placed).unwrap().unwrap().workspace_slug,
            "held-work"
        );
        assert!(store.task(&pending).unwrap().unwrap().worktree.is_none());
        assert_eq!(
            store.task_completion_pending(&pending).unwrap(),
            Some((42, Some("Waiting for merge".into())))
        );
        store.reopen_task(&pending, None).unwrap();
        assert_eq!(store.task_completion_pending(&pending).unwrap(), None);
    }

    fn upgrade_work_tree(seed: &str) -> rusqlite::Connection {
        let conn = open();
        let slug = "unify_work_tree";
        apply_before_migration(&observers(), &build(), &conn, slug);
        conn.execute_batch(include_str!(
            "../tests/fixtures/migrations/unify_work_tree_seed.sql"
        ))
        .unwrap();
        conn.execute_batch(seed).unwrap();
        upgrade_from_migration(&observers(), &build(), &conn, slug);
        validate_foreign_keys(&conn).unwrap();
        conn
    }

    #[test]
    fn work_settings_cutover_queues_shared_keys_and_keeps_machine_local_values() {
        use loopflow_model::plan::PlanField;
        use serde_json::json;

        let conn = open();
        let slug = "personal_root_key_settings_usage_rollups";
        apply_before_migration(&observers(), &build(), &conn, slug);
        let repo = "repo_11111111111111111111111111111111";
        conn.execute_batch(
            r#"INSERT INTO repository_plans(id,repo,selected)
                VALUES('repo_11111111111111111111111111111111','/repo',1);
             INSERT INTO work_settings(work_id,key,value_json,updated_at) VALUES
                ('repo_11111111111111111111111111111111','skills',
                 '{"implement":{"agent":"pi","chrome":true}}',5),
                ('repo_11111111111111111111111111111111','context',
                 '{"diff":true,"docs":["a.md","b.md"],"paste":true}',6);
             INSERT INTO plan_changes(seq,repo,owner_table,owner_id)
                VALUES(99,'/repo','tasks','repo_11111111111111111111111111111111');
             UPDATE sqlite_sequence SET seq=101 WHERE name='plan_changes';
             INSERT INTO plan_carriers(repo,carrier,peer,seen_seq,bootstrapped)
                VALUES('/repo','hub','hub',99,1);
             INSERT INTO plan_received(repository_id,sender_machine,seq,not_taken) VALUES
                ('repo_11111111111111111111111111111111','spoke',7,
                 '[{"kind":"work","id":"repo_11111111111111111111111111111111","reason":"old settings refusal"}]');
             INSERT INTO plan_outgoing(repository_id,hub_id,seq)
                VALUES('repo_11111111111111111111111111111111','hub',7);
             -- A whole record can still bootstrap. Explicit settings edits must sync first.
             INSERT INTO plan_unsent(repo,owner_table,owner_id,field)
                VALUES('/repo','tasks','repo_11111111111111111111111111111111','');"#,
        )
        .unwrap();
        upgrade_from_migration(&observers(), &build(), &conn, slug);
        validate_foreign_keys(&conn).unwrap();
        let receipt: (i64, String) = conn
            .query_row(
                "SELECT seq,not_taken FROM plan_received WHERE repository_id=?1 AND sender_machine='spoke'",
                [repo],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(receipt, (7, "[]".into()));
        let local: Vec<String> = conn
            .prepare("SELECT key FROM local_work_settings ORDER BY key")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(local, ["context.paste", "skills.implement.chrome"]);
        let store =
            crate::sqlite::SqliteStore::from_fixture_connection(conn, crate::test_fixture::key);
        assert_eq!(
            store.plan_carrier("/repo").unwrap().unwrap().seen_seq,
            Some(99)
        );
        let scope = store.plan_scope("/repo").unwrap().unwrap();
        let page = store
            .plan_records_since("/repo", &scope, 101, usize::MAX)
            .unwrap();
        assert_eq!(page.records.len(), 3);
        let (next, _) = store
            .stage_plan_upload("/repo", &scope, "hub", None, usize::MAX)
            .unwrap()
            .unwrap();
        assert_eq!(next.sender_seq, 8);
        let value = |key| {
            let id = format!("{repo}:{key}");
            next.records
                .iter()
                .find(|record| record.id == id)
                .unwrap()
                .fields
                .iter()
                .find_map(|field| {
                    if let PlanField::SettingValue(value) = field {
                        Some(value.clone())
                    } else {
                        None
                    }
                })
                .unwrap()
        };
        assert_eq!(value("skills.implement.agent"), Some(json!("pi")));
        assert_eq!(value("context.docs"), Some(json!(["a.md", "b.md"])));
        assert_eq!(value("context.diff"), Some(json!(true)));
    }

    #[test]
    fn personal_root_upgrade_keeps_repository_tasks_and_checkout_owners() {
        use loopflow_model::id::WorkId;

        let conn = open();
        let slug = "personal_root_key_settings_usage_rollups";
        apply_before_migration(&observers(), &build(), &conn, slug);
        let saved_repo = "repo_11111111111111111111111111111111";
        let new_repo = "repo_22222222222222222222222222222222";
        let task = "task_33333333333333333333333333333333";
        let register = |id: &str, path: &str| {
            conn.execute(
                "INSERT INTO repository_plans(id,repo,selected) VALUES(?1,?2,1)",
                rusqlite::params![id, path],
            )
            .unwrap();
        };
        register(saved_repo, "/repo");
        conn.execute(
            "INSERT INTO tasks(rowid,id,repository_id,issue_identifier,created_at)
             VALUES(42,?1,?2,'PROOF-1',1)",
            rusqlite::params![task, saved_repo],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO task_checkouts(task_id,worktree,branch) VALUES(?1,'/repo.proof','proof')",
            [task],
        )
        .unwrap();

        upgrade_from_migration(&observers(), &build(), &conn, slug);
        register(new_repo, "/new-repo");
        let parent = |id: &str| -> Option<String> {
            conn.query_row(
                "SELECT parent_task_id FROM tasks WHERE id=?1",
                [id],
                |row| row.get(0),
            )
            .unwrap()
        };
        let root = WorkId::personal_root();
        assert_eq!(parent(root.as_str()), None);
        let (repository, title): (Option<String>, String) = conn
            .query_row(
                "SELECT repository_id,issue_title FROM tasks WHERE id=?1",
                [&root],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!((repository, title.as_str()), (None, "My Work"));
        assert_eq!(parent(saved_repo).as_deref(), Some(root.as_str()));
        assert_eq!(parent(new_repo).as_deref(), Some(root.as_str()));
        assert_eq!(parent(task).as_deref(), Some(saved_repo));
        let checkout: (i64, String) = conn
            .query_row(
                "SELECT t.rowid,c.worktree FROM tasks t JOIN task_checkouts c ON c.task_id=t.id
                 WHERE t.id=?1 AND t.repository_id=?2",
                rusqlite::params![task, saved_repo],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(checkout, (42, "/repo.proof".into()));
        validate_foreign_keys(&conn).unwrap();
    }

    #[test]
    fn unify_work_tree_reads_released_task_writes_after_upgrade() {
        use crate::sqlite::SqliteStore;
        use loopflow_model::id::WaveId;
        use loopflow_model::id::WorkId;

        let conn = upgrade_work_tree("");
        let task = WorkId::new();
        let wave = WaveId::parse("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa").unwrap();
        conn.execute(
            "INSERT INTO tasks(id,repository_id,project_id,issue_identifier,created_at,updated_at)
             VALUES(?1,'repo_11111111111111111111111111111111',
                    'proj_aaaaaaaaaaaa4aaa8aaaaaaaaaaaaaaa','PROOF-4',8,8)",
            [task.as_str()],
        )
        .unwrap();
        conn.execute(
            "UPDATE tasks SET parent_task_id=NULL,issue_title='Filed by a released lf',
                              issue_description='',planning_state='unstarted' WHERE id=?1",
            [task.as_str()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO work_memories(id,repo,owner_kind,owner_id,body,source,created_at,updated_at)
             VALUES('mem_44444444444444444444444444444444','/repo','wave',?1,
                    'Saved by a released lf','cli',8,8)",
            [&wave],
        )
        .unwrap();

        conn.execute(
            "INSERT INTO work_memories(id,repo,owner_kind,owner_id,body,source,created_at,updated_at)
             VALUES('mem_55555555555555555555555555555555','/repo','project',
                    'proj_aaaaaaaaaaaa4aaa8aaaaaaaaaaaaaaa','Saved to a released Project','cli',9,9)",
            [],
        )
        .unwrap();
        conn.execute(
            "UPDATE work_memories SET owner_kind='project',owner_id='proj_aaaaaaaaaaaa4aaa8aaaaaaaaaaaaaaa'
             WHERE id='mem_44444444444444444444444444444444'",
            [],
        )
        .unwrap();

        let store = SqliteStore::from_fixture_connection(conn, crate::test_fixture::key);
        assert!(store.task_ids_in_wave(&wave).unwrap().contains(&task));
        let walk = store
            .work_context_walk(Some("/repo"), &[task.as_str()], None)
            .unwrap();
        let wave_work = WorkId::from(&wave);
        for body in ["Saved by a released lf", "Saved to a released Project"] {
            assert!(walk
                .memories
                .iter()
                .any(|note| note.body == body && note.owner == wave_work));
        }
    }

    #[test]
    fn unify_work_tree_merges_the_held_project_and_keeps_both_projects_tasks() {
        let conn = upgrade_work_tree("");
        let wave: (String, String, String, String) = conn
            .query_row(
                "SELECT t.issue_title,t.issue_description,t.parent_task_id,l.external_id
                 FROM tasks t JOIN work_links l ON l.work_id=t.id WHERE t.short_name='platform'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(
            wave,
            (
                "Held project".into(),
                "Shared brief".into(),
                "repo_11111111111111111111111111111111".into(),
                "held-project".into(),
            )
        );
        let details: (i64, i64, i64, i64) = conn
            .query_row(
                "SELECT
                     (SELECT count(*) FROM tasks WHERE id=repository_id),
                     (SELECT count(*) FROM tasks WHERE parent_task_id=(SELECT id FROM tasks WHERE short_name='platform')),
                     (SELECT count(*) FROM work_pins),
                     (SELECT count(*) FROM work_links WHERE external_id='extra-project')",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(details, (2, 2, 2, 0));
        let issue_kind: (String, String) = conn
            .query_row(
                "SELECT provider,external_kind FROM work_links WHERE external_id='extra-issue'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(issue_kind, ("asana".into(), "task".into()));

        let child: (String, i64) = conn
            .query_row(
                "SELECT planning_state,unixepoch(planning_completed_at) FROM tasks WHERE issue_title='Cross-Project child'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(child, ("completed".into(), 42));

        let inherited: Vec<String> = conn
            .prepare(
                "WITH RECURSIVE lineage(id,parent_task_id,depth) AS (
                     SELECT id,parent_task_id,0 FROM tasks WHERE issue_title='Cross-Project child'
                     UNION ALL SELECT w.id,w.parent_task_id,p.depth+1 FROM lineage p JOIN tasks w ON w.id=p.parent_task_id
                 ) SELECT m.body FROM lineage l JOIN work_memories m ON COALESCE(m.owner_id,'repo_11111111111111111111111111111111')=l.id ORDER BY l.depth",
            )
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            inherited,
            [
                "Remember at the parent Task",
                "Remember at the Wave",
                "Remember at the repository"
            ]
        );
    }

    #[test]
    fn unify_work_tree_keeps_the_saved_branch_and_active_graph_when_a_wave_is_superseded() {
        let conn = upgrade_work_tree(include_str!(
            "../tests/fixtures/migrations/work_tree_colliding_waves.sql"
        ));
        let root: (String, i64) = conn
            .query_row(
                "SELECT issue_title,created_at FROM tasks WHERE id='repo_11111111111111111111111111111111'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(root, ("repo".into(), 1));

        let saved: (String, String, String, String, String) = conn
            .query_row(
                "SELECT g.task_id,w.planning_branch_name,c.branch,p.short_name,ancestor.short_name
                 FROM graph_processes g JOIN tasks w ON w.id=g.task_id
                 JOIN task_checkouts c ON c.task_id=w.id JOIN tasks p ON p.id=w.parent_task_id
                 JOIN tasks ancestor ON ancestor.id=p.parent_task_id WHERE g.lf_process_id='running-graph'",
                [],
                |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?)),
            )
            .unwrap();
        assert_eq!(
            saved,
            (
                "task_44444444444444444444444444444444".into(),
                "saved-branch".into(),
                "checkout-branch".into(),
                "sync".into(),
                "platform".into(),
            )
        );

        let identities: (i64, i64, i64) = conn.query_row(
            "SELECT (SELECT count(*) FROM tasks WHERE abandon_reason='superseded' AND abandoned_at IS NOT NULL),
                    (SELECT count(*) FROM work_pins p JOIN tasks w ON w.id=p.work_id
                        WHERE w.superseded_by_id IS NOT NULL),
                    (SELECT count(*) FROM work_memories m JOIN tasks w ON w.id=m.owner_id
                        WHERE w.short_name='sync' AND m.body='Keep the discarded name’s note')",
            [],
            |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?)),
        ).unwrap();
        assert_eq!(identities, (2, 0, 1));

        let links: Vec<(String, Option<i64>)> = conn
            .prepare(
                "SELECT external_id,unlinked_at FROM work_links
                      WHERE work_id='aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa' ORDER BY external_id",
            )
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(links[0], ("held-project".into(), None));
        assert_eq!(links[1].0, "losing-project");
        assert!(links[1].1.is_some());

        conn.pragma_update(None, "foreign_keys", true).unwrap();
        conn.execute_batch(
            "INSERT INTO tasks(id,repository_id,issue_identifier,issue_title,planning_state,created_at)
             VALUES('dddddddd-dddd-4ddd-8ddd-dddddddddddd','repo_11111111111111111111111111111111',
                    'lf-dddd','Fresh Work','started',8);
             INSERT INTO task_checkouts(task_id,worktree) VALUES('dddddddd-dddd-4ddd-8ddd-dddddddddddd','/fresh');
             INSERT INTO task_completion_requests(task_id,request) VALUES('dddddddd-dddd-4ddd-8ddd-dddddddddddd',42);
             INSERT INTO graph_processes(lf_process_id,graph,compiled,task_id,started_at)
             VALUES('fresh-graph','code','{}','dddddddd-dddd-4ddd-8ddd-dddddddddddd',8);",
        )
        .unwrap();
        assert!(conn
            .execute(
                "INSERT INTO task_checkouts(task_id,worktree) VALUES('absent-work','/absent')",
                [],
            )
            .is_err());
    }

    #[test]
    fn nullable_issue_identifier_preserves_tracker_keys_and_clears_placeholders() {
        let conn = open();
        let slug = "nullable_issue_identifier";
        apply_before_migration(&observers(), &build(), &conn, slug);
        conn.execute_batch(
            "INSERT INTO repository_plans(id,repo,selected)
             VALUES('repo_11111111111111111111111111111111','/repo',1);
             INSERT INTO tasks(id,repository_id,external_issue_id,issue_identifier,created_at)
             SELECT column1,'repo_11111111111111111111111111111111',column2,column3,1 FROM (VALUES
               ('area',NULL,'work:area'),
               ('local',NULL,'lf-123456'),
               ('linked','remote','LOO-1'),
               ('asana','123','lf-abcdef'));
             INSERT INTO work_links(id,repo_id,work_id,domain,provider,external_kind,external_id,
                                    external_identifier,created_at,updated_at)
             VALUES('link','repo_11111111111111111111111111111111','asana','tracker','asana',
                    'task','123','lf-abcdef',1,1);
             INSERT INTO tracker_items(repo,tracker,id,identifier,observed_at) VALUES
               ('/repo','asana','123','lf-abcdef',1),('/repo','linear','remote','LOO-1',1);",
        )
        .unwrap();
        upgrade_from_migration(&observers(), &build(), &conn, slug);
        let index = section(slug).index;
        let error =
            super::refuse_unmet_reader_floor(None, &conn, &MIGRATIONS[..index]).unwrap_err();
        assert!(error.to_string().contains(MIGRATIONS[index].version));
        conn.execute_batch(
            "INSERT INTO repository_plans(id,repo,selected)
             VALUES('repo_22222222222222222222222222222222','/other',1);
             INSERT INTO tracker_items(repo,tracker,id,observed_at) VALUES('/repo','asana','456',2);",
        )
        .unwrap();
        let count = |sql: &str| conn.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(
            count("SELECT count(*) FROM tasks WHERE issue_identifier IS NULL"),
            6
        );
        assert_eq!(
            count("SELECT count(*) FROM tasks WHERE id='linked' AND issue_identifier='LOO-1'"),
            1
        );
        assert_eq!(
            count("SELECT count(*) FROM work_links WHERE external_identifier IS NULL"),
            1
        );
        for table in ["tracker_items", "pm_items"] {
            assert_eq!(
                count(&format!(
                    "SELECT count(*) FROM {table} WHERE identifier IS NULL"
                )),
                2
            );
            assert_eq!(
                count(&format!(
                    "SELECT count(*) FROM {table} WHERE identifier='loo-1'"
                )),
                1
            );
        }
    }

    #[test]
    fn unique_project_wave_collapses_released_chapters_and_preserves_delivery() {
        let conn = open();
        let slug = "unique_project_wave";
        apply_before_migration(&observers(), &build(), &conn, slug);
        conn.execute_batch(r#"
            INSERT INTO repository_plans(id,repo,selected)
                VALUES('repo_11111111111111111111111111111111','/repo',1);
            INSERT INTO waves(id,name,repo,created_at) VALUES
                ('aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa','platform','/repo',1),
                ('bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb','runtime','/repo',1);
            INSERT INTO projects(id,wave_id,created_at,external_project_id) VALUES
                ('proj_aaaaaaaaaaaa4aaa8aaaaaaaaaaaaaaa','aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa',3,NULL),
                ('proj_11111111111111111111111111111111','aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa',1,NULL),
                ('proj_33333333333333333333333333333333','bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb',1,NULL),
                ('proj_22222222222222222222222222222222','bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb',2,'cccccccc-cccc-4ccc-8ccc-cccccccccccc');
            INSERT INTO tasks(id,repository_id,created_at)
                SELECT id,'repo_11111111111111111111111111111111',1 FROM waves;
            INSERT INTO tasks(id,repository_id,project_id,created_at)
                VALUES('task_11111111111111111111111111111111','repo_11111111111111111111111111111111',
                       'proj_22222222222222222222222222222222',1);
            INSERT INTO task_creation_intents(task_id,repository_id,project_id,title,description)
                SELECT id,repository_id,project_id,'Task','' FROM tasks WHERE project_id IS NOT NULL;
            UPDATE waves SET current_project_id='proj_22222222222222222222222222222222' WHERE name='runtime';
            INSERT INTO steers(id,project_id,source,revision,author,text,created_at)
                VALUES('11111111-1111-4111-8111-111111111111','proj_22222222222222222222222222222222','local','1','lf','go',1);
            INSERT INTO tracker_actions(id,project_id,work_id,kind,subject,value_json,phase,tracker) VALUES
                ('22222222-2222-4222-8222-222222222222','proj_22222222222222222222222222222222',
                 'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb','order',NULL,'[]','sent','linear'),
                ('66666666-6666-4666-8666-666666666666','proj_22222222222222222222222222222222',
                 'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb','field','project_name',
                 '{"field":"project_name","value":"old"}','queued','linear'),
                ('77777777-7777-4777-8777-777777777777','proj_11111111111111111111111111111111',
                 'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa','order',NULL,'[]','sent','linear'),
                ('88888888-8888-4888-8888-888888888888','proj_11111111111111111111111111111111',
                 NULL,'order',NULL,'[]','retired','linear');
            UPDATE tracker_actions SET work_id=NULL WHERE id='88888888-8888-4888-8888-888888888888';
            INSERT INTO tracker_actions(id,task_id,kind,subject,value_json,phase,tracker) VALUES
                ('33333333-3333-4333-8333-333333333333','task_11111111111111111111111111111111','create',NULL,
                 '[{"field":"task_project","value":"proj_22222222222222222222222222222222"}]','queued','linear'),
                ('44444444-4444-4444-8444-444444444444','task_11111111111111111111111111111111','field','task_project',
                 '{"field":"task_project","value":"proj_22222222222222222222222222222222"}','conflicted','linear');
            INSERT INTO project_changes(id,project_id,value_json)
                VALUES('55555555-5555-4555-8555-555555555555','proj_22222222222222222222222222222222','[]');
            INSERT INTO project_events(project_id,kind_json,created_at) VALUES('proj_22222222222222222222222222222222','{}',1);
            INSERT INTO plan_stamps(owner_id,field,at,machine_id)
                VALUES('proj_22222222222222222222222222222222','project_name',1,'home_11111111111111111111111111111111');
            INSERT INTO plan_changes(repo,owner_table,owner_id)
                VALUES('/repo','projects','proj_22222222222222222222222222222222');
            INSERT INTO plan_unsent(repo,owner_table,owner_id,field)
                VALUES('/repo','projects','proj_22222222222222222222222222222222','project_name');
        "#).unwrap();
        apply_through(&conn, slug);
        validate_foreign_keys(&conn).unwrap();
        let scalar = |sql: &str| {
            conn.query_row(sql, [], |row| row.get::<_, String>(0))
                .unwrap()
        };
        assert_eq!(
            scalar("SELECT id FROM projects WHERE wave_id='aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa'"),
            "proj_aaaaaaaaaaaa4aaa8aaaaaaaaaaaaaaa"
        );
        for sql in [
            "SELECT id FROM projects WHERE wave_id='bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb'",
            "SELECT project_id FROM tasks WHERE id='task_11111111111111111111111111111111'",
            "SELECT project_id FROM task_creation_intents",
            "SELECT project_id FROM steers",
            "SELECT current_project_id FROM waves WHERE name='runtime'",
        ] {
            assert_eq!(
                scalar(sql),
                "proj_33333333333333333333333333333333",
                "{sql}"
            );
        }
        assert_eq!(
            scalar(
                "SELECT remote_id FROM tracker_actions WHERE id='22222222-2222-4222-8222-222222222222'
                    AND phase='sent' AND project_id IS NULL
                    AND work_id='bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb'"
            ),
            "cccccccc-cccc-4ccc-8ccc-cccccccccccc"
        );
        assert_eq!(
            scalar(
                "SELECT phase || ':' || coalesce(remote_id,'') FROM tracker_actions
                    WHERE id='66666666-6666-4666-8666-666666666666'
                    AND project_id IS NULL AND work_id='bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb'"
            ),
            "retired:cccccccc-cccc-4ccc-8ccc-cccccccccccc"
        );
        assert_eq!(
            scalar(
                "SELECT phase || ':' || coalesce(remote_id,'') FROM tracker_actions
                    WHERE id='77777777-7777-4777-8777-777777777777'
                    AND project_id IS NULL AND work_id='aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa'"
            ),
            "retired:"
        );
        assert!(
            !conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM tracker_actions WHERE id='88888888-8888-4888-8888-888888888888')",
                    [],
                    |row| row.get::<_, bool>(0),
                )
                .unwrap()
        );
        for sql in [
            "SELECT json_extract(value_json,'$[0].value') FROM tracker_actions WHERE kind='create'",
            "SELECT json_extract(value_json,'$.value') FROM tracker_actions WHERE phase='conflicted'",
        ] {
            assert_eq!(scalar(sql), "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb");
        }
        for table in [
            "project_events",
            "project_changes",
            "plan_stamps",
            "plan_changes",
            "plan_unsent",
        ] {
            let key = if table.starts_with("plan_") {
                "owner_id"
            } else {
                "project_id"
            };
            let sql = format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE {key}='proj_22222222222222222222222222222222')");
            assert!(
                !conn
                    .query_row(&sql, [], |row| row.get::<_, bool>(0))
                    .unwrap(),
                "{table}"
            );
        }
        let error = conn.execute(
            "INSERT INTO projects(id,wave_id,created_at)
             VALUES('proj_11111111111111111111111111111111','aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa',4)",
            [],
        ).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("UNIQUE constraint failed: projects.wave_id"),
            "{error}"
        );
        assert_eq!(
            recorded_floor(&conn, slug).as_deref(),
            Some("remove_chapters")
        );
        super::refuse_unmet_reader_floor(None, &conn, prefix_before(slug)).unwrap();
    }

    #[test]
    fn work_owned_project_actions_preserve_outstanding_moves_and_one_project_queue() {
        use crate::sqlite::{tracker_actions::ActionOwner, SqliteStore};
        let conn = upgrade_work_tree(
            r#"
            INSERT INTO tracker_actions(id,project_id,subject,kind,value_json,phase,tracker)
            VALUES('released-order','proj_aaaaaaaaaaaa4aaa8aaaaaaaaaaaaaaa',NULL,'order','[]','sent','linear');
            INSERT INTO tracker_actions(id,task_id,subject,kind,value_json,base_json,phase,tracker)
            VALUES('move','task_11111111111111111111111111111111','task_project','field',
              '{"field":"task_project","value":"proj_aaaaaaaaaaaa4aaa8aaaaaaaaaaaaaaa"}',
              '{"value":{"field":"task_project","value":"proj_aaaaaaaaaaaa4aaa8aaaaaaaaaaaaaaa"},"sent_project":"remote"}',
              'sent','linear');
        "#,
        );
        let work = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
        conn.execute(
            "INSERT INTO tracker_actions(id,work_id,kind,value_json,phase,tracker)
            VALUES('new-order',?1,'order','[]','queued','linear')",
            [work],
        )
        .unwrap();
        let store = SqliteStore::from_fixture_connection(conn, crate::test_fixture::key);
        let queue = store
            .tracker_actions_for(&ActionOwner::Project(work.parse().unwrap()))
            .unwrap();
        assert_eq!(
            queue.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
            ["released-order", "new-order"]
        );
        let movement = store.tracker_action("move").unwrap().unwrap();
        assert_eq!(movement.value["value"], work);
        assert_eq!(movement.base.as_ref().unwrap()["value"]["value"], work);
        assert_eq!(movement.sent_project(), Some("remote"));
    }

    #[test]
    fn unify_work_tree_keeps_tracker_delivery_on_the_work_that_absorbed_a_project() {
        use crate::sqlite::tracker_actions::ActionPhase;
        use crate::sqlite::SqliteStore;

        let conn = upgrade_work_tree(
            "INSERT INTO tracker_actions(id,project_id,subject,kind,value_json,phase,tracker) VALUES
              ('held-edit','proj_aaaaaaaaaaaa4aaa8aaaaaaaaaaaaaaa','project_name',
               'field','{\"field\":\"project_name\",\"value\":\"Held\"}','sent','linear'),
              ('extra-edit','proj_eeeeeeeeeeee4eee8eeeeeeeeeeeeeee','project_name',
               'field','{\"field\":\"project_name\",\"value\":\"Extra\"}','queued','linear'),
              ('extra-send','proj_eeeeeeeeeeee4eee8eeeeeeeeeeeeeee','project_name',
               'field','{\"field\":\"project_name\",\"value\":\"Sent\"}','sent','linear');",
        );
        conn.execute(
            "INSERT INTO tracker_actions(id,task_id,subject,kind,value_json,phase,tracker)
             VALUES('released-edit','task_11111111111111111111111111111111','task_title',
               'field','{\"field\":\"task_title\",\"value\":\"Released edit\"}','queued','linear')",
            [],
        )
        .unwrap();
        let held_owner: String = conn
            .query_row(
                "SELECT work_id FROM tracker_actions WHERE id='held-edit'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(held_owner, "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa");

        let store = SqliteStore::from_fixture_connection(conn, crate::test_fixture::key);
        let queue = store.unconfirmed_tracker_actions("/repo").unwrap();
        assert_eq!(
            queue
                .iter()
                .map(|action| action.id.as_str())
                .collect::<Vec<_>>(),
            ["held-edit", "extra-send", "released-edit"]
        );
        assert_eq!(queue[0].phase, ActionPhase::Sent);
        assert_eq!(queue[0].project_destination(), Some("held-project"));
        assert_eq!(queue[1].phase, ActionPhase::Sent);
        assert_eq!(queue[1].project_destination(), Some("extra-project"));
        assert!(store
            .unconfirmed_tracker_actions("/elsewhere")
            .unwrap()
            .is_empty());
        let extra = store.tracker_action("extra-edit").unwrap().unwrap();
        assert_eq!(extra.phase, ActionPhase::Retired);
        assert!(extra.error.unwrap().contains("original Project link"));
    }

    #[test]
    fn unify_work_tree_keeps_pending_fields_and_the_hub_read_position() {
        let conn = upgrade_work_tree(
            "UPDATE tasks SET planning_branch_name='branch-without-a-checkout'
             WHERE id='task_11111111111111111111111111111111';
             UPDATE projects SET project_name='Rename waiting for the hub',project_slug='held-slug'
             WHERE id='proj_aaaaaaaaaaaa4aaa8aaaaaaaaaaaaaaa';
             INSERT INTO plan_changes(seq,repo,owner_table,owner_id) VALUES
              (11,'/repo','waves','aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa'),
              (12,'/repo','projects','proj_aaaaaaaaaaaa4aaa8aaaaaaaaaaaaaaa'),
              (13,'/repo','tasks','task_11111111111111111111111111111111');
             INSERT INTO plan_unsent(repo,owner_table,owner_id,field) VALUES
              ('/repo','projects','proj_aaaaaaaaaaaa4aaa8aaaaaaaaaaaaaaa','project_description'),
              ('/repo','projects','proj_aaaaaaaaaaaa4aaa8aaaaaaaaaaaaaaa','project_name'),
              ('/repo','tasks','task_11111111111111111111111111111111','task_branch');
             INSERT INTO plan_carriers(repo,carrier,peer,seen_seq) VALUES('/repo','hub','hub',12);
             INSERT INTO plan_outgoing(repository_id,hub_id,seq) VALUES
              ('repo_11111111111111111111111111111111','hub',7);",
        );
        use loopflow_model::plan::{PlanField, PlanRecordKind};
        let store =
            crate::sqlite::SqliteStore::from_fixture_connection(conn, crate::test_fixture::key);
        let seen = store
            .plan_carrier("/repo")
            .unwrap()
            .unwrap()
            .seen_seq
            .unwrap();
        assert_eq!(seen, 25);
        let page = store
            .plan_records_since(
                "/repo",
                &store.plan_scope("/repo").unwrap().unwrap(),
                seen,
                usize::MAX,
            )
            .unwrap();
        assert!(!page
            .records
            .iter()
            .any(|record| record.id == "link_proj_aaaaaaaaaaaa4aaa8aaaaaaaaaaaaaaa"));
        assert!(page
            .records
            .iter()
            .any(|record| record.id == "link_task_11111111111111111111111111111111"));
        let task = page
            .records
            .iter()
            .find(|record| record.id == "task_11111111111111111111111111111111")
            .unwrap();
        assert!(task
            .fields
            .contains(&PlanField::Branch(Some("branch-without-a-checkout".into()))));

        let (upload, _) = store
            .stage_plan_upload(
                "/repo",
                &store.plan_scope("/repo").unwrap().unwrap(),
                "hub",
                None,
                usize::MAX,
            )
            .unwrap()
            .unwrap();
        assert_eq!(upload.sender_seq, 8);
        assert_eq!(
            upload.protocol_version,
            loopflow_model::plan::PLAN_PROTOCOL_VERSION
        );
        assert_eq!(
            upload
                .records
                .iter()
                .map(|record| record.fields.len())
                .sum::<usize>(),
            3
        );
        let link = upload
            .records
            .iter()
            .find(|record| record.kind == PlanRecordKind::WorkLink)
            .unwrap();
        assert_eq!(
            link.fields,
            [PlanField::LinkConfig(Some(
                serde_json::from_value(serde_json::json!({"name":"Rename waiting for the hub"}))
                    .unwrap()
            ))]
        );
    }

    #[test]
    fn unify_work_tree_addresses_use_indexes_at_ten_thousand_rows() {
        let conn = upgrade_work_tree("");
        conn.execute_batch(
            "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<10000)
             INSERT INTO tasks(id,repository_id,parent_task_id,short_name,issue_identifier,issue_title,planning_state,created_at,updated_at)
             SELECT printf('f0000000-0000-4000-8000-%012x',i),root.id,root.id,
                    printf('area-%d',i),printf('lf-%x',i),'Synthetic area','planned',1,1
             FROM n CROSS JOIN tasks root WHERE root.id='repo_11111111111111111111111111111111';
             INSERT INTO work_links(id,repo_id,work_id,domain,provider,external_kind,external_id,
                                    external_identifier,created_at,updated_at)
             SELECT 'link_' || id,repository_id,id,'tracker','linear','project',id,short_name,1,1
             FROM tasks WHERE id BETWEEN 'f0000000-' AND 'f0000000-~';
             ANALYZE main;",
        )
        .unwrap();
        for (sql, index) in [
            (
                "SELECT id FROM tasks WHERE parent_task_id=?1 AND lower(short_name)=lower(?2)
                 AND short_name IS NOT NULL AND abandoned_at IS NULL AND planning_completed_at IS NULL",
                "tasks_sibling_work_name",
            ),
            (
                "SELECT id FROM tasks WHERE repository_id=?1 AND lower(short_name)=lower(?2)
                 AND short_name IS NOT NULL AND abandoned_at IS NULL AND planning_completed_at IS NULL",
                "tasks_repository_work_name",
            ),
            (
                "WITH RECURSIVE children(id) AS (
                     SELECT id FROM tasks WHERE id=?1
                     UNION ALL SELECT w.id FROM children p JOIN tasks w ON w.parent_task_id=p.id
                 ) SELECT id FROM children",
                "tasks_parent",
            ),
            (
                "SELECT work_id FROM work_links WHERE repo_id=?1 AND external_id=?2 AND unlinked_at IS NULL",
                "idx_work_links_external",
            ),
            (
                "SELECT work_id FROM work_links WHERE repo_id=?1 AND external_identifier=?2 AND unlinked_at IS NULL",
                "idx_work_links_identifier",
            ),
        ] {
            let mut statement = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
            let mut rows = statement.raw_query();
            let mut plan = Vec::new();
            while let Some(row) = rows.next().unwrap() {
                plan.push(row.get::<_, String>(3).unwrap());
            }
            assert!(
                plan.iter().any(|line| line.contains(index)),
                "{index} missing from {plan:?}"
            );
            assert!(
                !plan
                    .iter()
                    .any(|line| line.starts_with("SCAN w") || line.starts_with("SCAN tasks")),
                "unbounded Work scan in {plan:?}"
            );
        }
    }

    #[test]
    fn finished_headless_sessions_upgrade_to_history_without_closing_live_runs() {
        let conn = open();
        apply_before_migration(
            &observers(),
            &build(),
            &conn,
            "complete_finished_headless_sessions",
        );
        for (session, interactive, completed) in [
            ("finished", false, None),
            ("no-process", false, None),
            ("live", false, None),
            ("older-live", false, None),
            ("interactive", true, None),
            ("already-completed", false, Some(15)),
        ] {
            conn.execute(
                "INSERT INTO agent_sessions(id,title,title_source,created_at,cwd,input_published,
                    interactive,completed_at) VALUES(?1,?1,'generated',10,'/repo',0,?2,?3)",
                rusqlite::params![session, interactive, completed],
            )
            .unwrap();
        }
        for (session, completed) in [
            ("finished", Some(20)),
            ("live", None),
            ("older-live", Some(20)),
            ("interactive", Some(20)),
            ("already-completed", Some(20)),
        ] {
            let process = loopflow_model::id::AgentProcessId::new();
            conn.execute(
                "INSERT INTO processes(id,trace_id,started_at,kind,agent_session_id,completed_at)
                 VALUES(?1,?1,10,'agent',?2,?3)",
                rusqlite::params![process, session, completed],
            )
            .unwrap();
            conn.execute(
                "UPDATE agent_sessions SET agent_process_id=?2 WHERE id=?1",
                rusqlite::params![session, process],
            )
            .unwrap();
        }
        // Any unfinished agent keeps its Session open, even when it is no longer
        // current. Unassociated processes must not poison the NOT IN query.
        for session in [Some("older-live"), None] {
            let process = loopflow_model::id::AgentProcessId::new();
            conn.execute(
                "INSERT INTO processes(id,trace_id,started_at,kind,agent_session_id)
                 VALUES(?1,?1,10,'agent',?2)",
                rusqlite::params![process, session],
            )
            .unwrap();
        }

        upgrade_from_migration(
            &observers(),
            &build(),
            &conn,
            "complete_finished_headless_sessions",
        );

        let sessions = conn
            .prepare("SELECT id,completed_at FROM agent_sessions ORDER BY id")
            .unwrap()
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Option<i64>>(1)?))
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(
            sessions,
            [
                ("already-completed".into(), Some(15)),
                ("finished".into(), Some(20)),
                ("interactive".into(), None),
                ("live".into(), None),
                ("no-process".into(), Some(10)),
                ("older-live".into(), None),
            ]
        );
    }

    #[test]
    fn sessions_upgrade_to_the_provider_that_recorded_their_thread() {
        let conn = open();
        apply_before_migration(
            &observers(),
            &build(),
            &conn,
            "resume_on_latest_input_provider",
        );
        conn.execute_batch(
            "INSERT INTO provider_accounts(provider,account_id,credential_state,created_at,updated_at)
             VALUES('codex','account','connected',10,10),('opencode','account','connected',10,10)",
        )
        .unwrap();
        for (session, provider, thread) in [
            ("switched", "claude", "codex-thread"),
            ("same", "codex", "own-thread"),
            ("ambiguous", "claude", "shared-thread"),
            ("unrecorded", "claude", "unknown-thread"),
            ("unaccounted", "claude", "manifest-thread"),
        ] {
            conn.execute(
                "INSERT INTO agent_sessions(id,title,title_source,created_at,cwd,input_published,
                    interactive,provider,model,provider_thread)
                 VALUES(?1,?1,'generated',10,'/repo',1,1,?2,'opus',?3)",
                rusqlite::params![session, provider, thread],
            )
            .unwrap();
        }
        for (provider, thread) in [
            ("codex", "codex-thread"),
            ("codex", "own-thread"),
            ("codex", "shared-thread"),
            ("opencode", "shared-thread"),
        ] {
            conn.execute(
                "INSERT INTO provider_session_accounts(provider,provider_session_id,account_id,created_at)
                 VALUES(?1,?2,'account',10)",
                rusqlite::params![provider, thread],
            )
            .unwrap();
        }

        // Without an account record, the current input's manifest names its harness.
        conn.execute_batch(
            r#"INSERT INTO session_events(seq,session_id,kind,receipt_key,observed_at,payload)
             VALUES(100,'unaccounted','captured','input',10,'{}'),
                (101,'unaccounted','observed','input:manifest.json',10,
                 '{"evidence":{"harness":"codex","model":"gpt-5"}}');
             UPDATE agent_sessions SET current_capture=100 WHERE id='unaccounted';"#,
        )
        .unwrap();

        upgrade_from_migration(
            &observers(),
            &build(),
            &conn,
            "resume_on_latest_input_provider",
        );

        let sessions = conn
            .prepare("SELECT id,provider,model FROM agent_sessions ORDER BY id")
            .unwrap()
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        let opus = Some("opus".to_string());
        assert_eq!(
            sessions,
            [
                ("ambiguous".into(), "claude".into(), opus.clone()),
                ("same".into(), "codex".into(), opus.clone()),
                ("switched".into(), "codex".into(), None),
                ("unaccounted".into(), "codex".into(), Some("gpt-5".into())),
                ("unrecorded".into(), "claude".into(), opus),
            ]
        );
    }

    #[test]
    fn task_update_revision_upgrade_preserves_existing_counters() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, "task_update_revision");
        conn.execute("UPDATE store_revisions SET revision=41", [])
            .unwrap();
        let counters = || {
            conn.prepare("SELECT domain,revision FROM store_revisions WHERE domain!='task_updates' ORDER BY domain")
                .unwrap().query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))
                .unwrap().collect::<rusqlite::Result<Vec<_>>>().unwrap()
        };
        let before = counters();
        // Later migrations can legitimately move these counters as they add Work.
        conn.execute_batch(&migration_section_sql("task_update_revision"))
            .unwrap();
        assert_eq!(counters(), before);
        assert_eq!(
            conn.query_row(
                "SELECT revision FROM store_revisions WHERE domain='task_updates'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
        validate_foreign_keys(&conn).unwrap();
    }

    #[test]
    fn task_session_promotion_releases_shared_scope_but_preserves_permanent_binds() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, "task_session_promotion");
        conn.execute_batch(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/migrations/task_session_promotion.sql"
        )))
        .unwrap();
        apply_pending_migrations(&observers(), &build(), &conn);

        conn.execute(
            "UPDATE agent_sessions SET primary_scope=NULL,wave_id=NULL WHERE id='primary'",
            [],
        )
        .unwrap();
        conn.execute("UPDATE agent_sessions SET task_id='task_promotion',bound_at=2,work_source='bound' WHERE id='primary'", []).unwrap();
        let history: (String, String) = conn.query_row(
            "SELECT s.cwd,e.wave_id FROM agent_sessions s JOIN session_inputs e ON e.session_id=s.id WHERE s.id='primary'",
            [], |row| Ok((row.get(0)?, row.get(1)?)),
        ).unwrap();
        assert_eq!(history, ("/repo/wave".into(), "wave-promotion".into()));
        for sql in [
            "UPDATE agent_sessions SET task_id='task_other' WHERE id='primary'",
            "UPDATE agent_sessions SET task_id=NULL WHERE id='primary'",
            "UPDATE agent_sessions SET wave_id=NULL WHERE id='ordinary'",
            "UPDATE agent_sessions SET wave_id='wave-promotion' WHERE id='primary'",
        ] {
            assert!(conn.execute(sql, []).is_err(), "{sql}");
        }
    }

    #[test]
    fn graph_process_task_backfills_the_read_time_pairing() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, "graph_process_task");
        conn.execute_batch(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/migrations/graph_process_task_released.sql"
        )))
        .unwrap();
        apply_pending_migrations(&observers(), &build(), &conn);

        let tasks: Vec<(String, Option<String>)> = conn
            .prepare("SELECT lf_process_id,task_id FROM graph_processes ORDER BY lf_process_id")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let expected = [
            ("graph-deep", Some("task_inner")),
            ("graph-moved", Some("task_bound")),
            ("graph-outside", None),
            ("graph-session", Some("task_bound")),
            ("graph-sibling", Some("task_sibling")),
        ]
        .map(|(graph, task)| (graph.to_string(), task.map(str::to_string)));
        assert_eq!(tasks, expected);
        assert!(conn
            .execute("UPDATE graph_processes SET task_id=NULL", [])
            .is_err());
        validate_foreign_keys(&conn).unwrap();
    }

    #[test]
    fn run_steps_settle_from_a_released_runners_process_end() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, "process_rows_on_owners");
        conn.execute_batch(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/migrations/process_rows_on_owners_released.sql"
        )))
        .unwrap();
        apply_pending_migrations(&observers(), &build(), &conn);
        let step = || -> (Option<i64>, Option<i64>, Option<i64>, Option<String>) {
            conn.query_row(
                "SELECT ended_at,pid,exit_code,error FROM run_steps WHERE lf_process_id='step-live'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap()
        };
        assert_eq!(step(), (None, Some(4002), None, None));
        conn.execute(
            "UPDATE processes SET completed_at=60,outcome='failed',exit_code=1,error='boom' WHERE id='step-live'",
            [],
        )
        .unwrap();
        assert_eq!(step(), (Some(60), None, Some(1), Some("boom".into())));
    }

    #[test]
    fn run_owners_carry_their_process_lifecycle_after_upgrade() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, "process_rows_on_owners");
        conn.execute_batch(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/migrations/process_rows_on_owners_released.sql"
        )))
        .unwrap();
        // These bridges served released runners until runs took the Run rows;
        // run_steps_settle_from_a_released_runners_process_end covers after.
        super::_migration_transaction(&conn, |conn, guards| {
            let prefix = prefix_before("single_writer_run_session_steer_move");
            apply_set(&observers(), &build(), conn, prefix, guards)
        })
        .unwrap();

        type Run = (
            String,
            i64,
            Option<i64>,
            Option<i64>,
            Option<i64>,
            Option<String>,
        );
        let runs = |sql: &str| -> Vec<Run> {
            conn.prepare(sql)
                .unwrap()
                .query_map([], |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                    ))
                })
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap()
        };
        let select = "SELECT lf_process_id,started_at,ended_at,pid,exit_code,error FROM";
        assert_eq!(
            runs(&format!("{select} graph_processes ORDER BY lf_process_id")),
            [
                (
                    "graph-done".into(),
                    10,
                    Some(30),
                    None,
                    Some(1),
                    Some("the run failed".into())
                ),
                ("graph-live".into(), 40, None, Some(4001), None, None),
            ]
        );
        assert_eq!(
            runs(&format!(
                "{select} graph_process_steps ORDER BY lf_process_id"
            )),
            [
                (
                    "step-done".into(),
                    11,
                    Some(29),
                    None,
                    Some(1),
                    Some("gate: tests failed".into())
                ),
                ("step-live".into(), 41, None, Some(4002), None, None),
            ]
        );
        let wait: i64 = conn
            .query_row("SELECT count(*) FROM agent_limit_recoveries", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(wait, 1);

        // A released runner still alive after install: its step's end reaches
        // the step row, and a step it records after the Process row is filled.
        conn.execute_batch(
            "INSERT INTO processes(id,trace_id,parent_lf_process_id,started_at,completed_at,outcome,exit_code)
                 VALUES('step-next','trace','graph-live',50,51,'succeeded',0);
             INSERT INTO graph_process_steps(graph_lf_process_id,lf_process_id,node,iterations)
                 VALUES('graph-live','step-next',0,'[[1]]');
             UPDATE processes SET completed_at=60,outcome='failed',exit_code=1,error='boom' WHERE id='step-live';",
        )
        .unwrap();
        assert_eq!(
            runs(&format!(
                "{select} graph_process_steps WHERE graph_lf_process_id='graph-live' ORDER BY seq"
            )),
            [
                (
                    "step-live".into(),
                    41,
                    Some(60),
                    None,
                    Some(1),
                    Some("boom".into())
                ),
                ("step-next".into(), 50, Some(51), None, Some(0), None),
            ]
        );
        // What a run launched with stays fixed.
        assert!(conn
            .execute("UPDATE graph_processes SET task_id=NULL,graph='other'", [])
            .is_err());

        // A Project activation's run is on its Wave, backfilled and bridged
        // from a released activating lf.
        type Activation = (
            String,
            Option<i64>,
            Option<i64>,
            Option<i64>,
            Option<i64>,
            Option<i64>,
            Option<String>,
        );
        let activations = || -> Vec<Activation> {
            conn.prepare(
                "SELECT id,project_activation_started_at,project_activation_pid,
                    project_activation_os_started_at,project_activation_ended_at,
                    project_activation_exit_code,project_activation_error
                 FROM waves WHERE id LIKE 'wave-%' ORDER BY id",
            )
            .unwrap()
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            })
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
        };
        let failed: Activation = (
            "wave-done".into(),
            Some(20),
            None,
            None,
            Some(25),
            Some(1),
            Some("provider unavailable".into()),
        );
        assert_eq!(
            activations(),
            [
                failed.clone(),
                (
                    "wave-live".into(),
                    Some(42),
                    Some(4003),
                    Some(41),
                    None,
                    None,
                    None
                ),
            ]
        );
        conn.execute(
            "UPDATE processes SET completed_at=45,outcome='succeeded',exit_code=0 WHERE id='activation-live'",
            [],
        )
        .unwrap();
        assert_eq!(
            activations()[1],
            (
                "wave-live".into(),
                Some(42),
                None,
                None,
                Some(45),
                Some(0),
                None
            )
        );
        // A released lf activating again brings the new run's start, not the
        // last one's end.
        conn.execute(
            "UPDATE waves SET project_activation_lf_process_id='activation-next' WHERE id='wave-done'",
            [],
        )
        .unwrap();
        assert_eq!(
            activations()[0],
            (
                "wave-done".into(),
                Some(46),
                Some(4004),
                Some(45),
                None,
                None,
                None
            )
        );

        // A repair's run is on its incident; a released launcher's handoff
        // brings the worker's start and pid from its Process row.
        type Repair = (String, Option<i64>, Option<i64>, Option<i64>);
        let repairs = || -> Vec<Repair> {
            conn.prepare(
                "SELECT identity,repair_started_at,repair_pid,repair_os_started_at
                 FROM ci_incidents ORDER BY identity",
            )
            .unwrap()
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
        };
        assert_eq!(
            repairs(),
            [
                ("incident-done".into(), Some(60), None, None),
                ("incident-live".into(), Some(80), Some(5001), Some(79)),
            ]
        );
        conn.execute(
            "UPDATE ci_incidents SET repair_lf_process_id='repair-worker' WHERE identity='incident-live'",
            [],
        )
        .unwrap();
        assert_eq!(
            repairs()[1],
            ("incident-live".into(), Some(90), Some(5002), Some(89))
        );

        // A Task's carrier and its ship carrier record the OS process they
        // run as; a released carrier's end clears both and ends the ship run.
        let carrier = || -> (Option<String>, Option<i64>, Option<i64>) {
            conn.query_row(
                "SELECT lf_process_id,run_pid,run_os_started_at FROM task_graphs WHERE task_id='task-live'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap()
        };
        type ShipRun = (String, Option<i64>, Option<i64>, Option<i64>);
        let ship = || -> Vec<ShipRun> {
            conn.prepare(
                "SELECT lf_process_id,pid,ended_at,exit_code FROM task_ship_events
                 WHERE task_id='task-live' ORDER BY id",
            )
            .unwrap()
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
        };
        assert_eq!(
            carrier(),
            (Some("carrier-live".into()), Some(6001), Some(99))
        );
        assert_eq!(ship(), [("carrier-live".into(), Some(6001), None, None)]);
        conn.execute(
            "UPDATE processes SET completed_at=105,outcome='failed',exit_code=1 WHERE id='carrier-live'",
            [],
        )
        .unwrap();
        assert_eq!(carrier(), (Some("carrier-live".into()), None, None));
        assert_eq!(ship(), [("carrier-live".into(), None, Some(105), Some(1))]);
        conn.execute_batch(
            "UPDATE task_graphs SET lf_process_id='carrier-next' WHERE task_id='task-live';
             INSERT INTO task_ship_events(task_id,kind,at,lf_process_id)
                 VALUES('task-live','carried',110,'carrier-next');",
        )
        .unwrap();
        assert_eq!(
            carrier(),
            (Some("carrier-next".into()), Some(6002), Some(109))
        );
        assert_eq!(ship()[1], ("carrier-next".into(), Some(6002), None, None));
        // What an Auto-Ship event says stays as written.
        assert!(conn
            .execute("UPDATE task_ship_events SET kind='stopped'", [])
            .is_err());

        // A Session carries its current agent's lifetime, backfilled and
        // bridged from the agent row a released launcher writes.
        type Agent = (Option<i64>, Option<i64>, Option<i64>, Option<i64>);
        let agent = |session: &str| -> Agent {
            conn.query_row(
                "SELECT agent_started_at,agent_pid,agent_ended_at,agent_exit_code
                 FROM agent_sessions WHERE id=?1",
                [session],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap()
        };
        assert_eq!(agent("session-live"), (Some(120), Some(7001), None, None));
        assert_eq!(agent("session-done"), (Some(121), None, Some(130), Some(0)));
        conn.execute_batch(
            "UPDATE processes SET completed_at=140,exit_code=1
             WHERE id='00000000-0000-4000-8000-00000000a001';
             INSERT INTO processes(id,trace_id,kind,started_at,spawn_state)
             VALUES('00000000-0000-4000-8000-00000000a003','00000000-0000-4000-8000-00000000a003','agent',150,'reserved');
             UPDATE agent_sessions SET agent_process_id='00000000-0000-4000-8000-00000000a003'
             WHERE id='session-done';",
        )
        .unwrap();
        assert_eq!(agent("session-live"), (Some(120), None, Some(140), Some(1)));
        assert_eq!(agent("session-done"), (Some(150), None, None, None));
        validate_foreign_keys(&conn).unwrap();
    }

    #[test]
    fn this_builds_own_frontier_stays_exact() {
        let conn = open();
        apply_set(&observers(), &build(), &conn, MIGRATIONS, &mut Vec::new()).unwrap();
        conn.execute_batch("DROP INDEX idx_tasks_project;").unwrap();

        assert!(validate_sqlite_schema(&build(), &conn).is_err());
    }

    fn apply_project_content_cut(conn: &rusqlite::Connection) -> crate::StoreResult<()> {
        super::_migration_transaction(conn, |conn, guards| {
            apply_set(&observers(), &build(), conn, MIGRATIONS, guards)?;
            super::validate_persisted_json(conn)
        })
    }

    #[test]
    fn structured_project_conversion_refuses_unreadable_criteria_without_losing_original() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, "planning_peers");
        conn.execute_batch(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/migrations/project_content.sql"
        )))
        .unwrap();
        // Historical bytes are fixture data, not a second runtime content writer.
        let body = "Keep this evidence.\n## Metric targets\nnot valid JSON\n";
        conn.execute(
            "UPDATE projects SET project_prompt_context=?1 WHERE id='retained-project'",
            [body],
        )
        .unwrap();
        let error = apply_project_content_cut(&conn).unwrap_err().to_string();
        assert!(error.contains("retained-project"), "{error}");
        assert_eq!(
            conn.query_row(
                "SELECT project_prompt_context FROM projects WHERE id='retained-project'",
                [],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
            body
        );
        assert!(conn.prepare("SELECT krs FROM projects").is_err());
        assert_eq!(
            conn.query_row(
                "SELECT node FROM task_workflows WHERE task_id='retained-task'",
                [],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
            "review"
        );
    }

    #[test]
    fn tracker_upgrade_retires_losses_and_preserves_unconfirmed_sends() {
        let conn = open();
        let slug = "work_plan_carrier";
        apply_before_migration(&observers(), &build(), &conn, slug);
        conn.execute_batch(include_str!(
            "../tests/fixtures/migrations/retired_tracker_actions.sql"
        ))
        .unwrap();
        upgrade_from_migration(&observers(), &build(), &conn, slug);

        let mut rows = conn
            .prepare("SELECT id,phase,retired_at IS NOT NULL FROM tracker_actions ORDER BY id")
            .unwrap();
        let phases = rows
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, bool>(2)?,
                ))
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(
            phases,
            [
                ("released-loss".into(), "retired".into(), true),
                ("still-sent".into(), "sent".into(), false),
                ("unreleased-loss".into(), "retired".into(), true),
            ]
        );
    }

    #[test]
    fn project_prose_receipt_migration_preserves_uncertain_effects() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, "planning_peers");
        conn.execute_batch("INSERT INTO waves(id,name,repo,created_at) VALUES('wave-proof','proof','/repo',1);
            INSERT INTO projects(id,wave_id,created_at) VALUES('project-proof','wave-proof',1);
            INSERT INTO project_changes(seq,id,project_id,field,value_json,base_json,conflict_json,attempted,error,acknowledged_revision,acknowledged,order_effects_json)
            VALUES(7,'receipt-proof','project-proof','summary','\"Saved\"','{\"revision\":\"r1\",\"value\":\"Before\"}',NULL,1,'Lost reply',NULL,0,'[\"effect-proof\"]');
            UPDATE sqlite_sequence SET seq=42 WHERE name='project_changes';").unwrap();
        let rows = |conn: &rusqlite::Connection| {
            conn.query_row("SELECT json_array(seq,id,project_id,field,value_json,base_json,conflict_json,attempted,error,acknowledged_revision,acknowledged,order_effects_json) FROM project_changes WHERE id='receipt-proof'", [], |r| r.get::<_, String>(0)).unwrap()
        };
        let mut expected: serde_json::Value = serde_json::from_str(&rows(&conn)).unwrap();
        expected[3] = serde_json::json!("project_summary");
        expected[4] = serde_json::json!(
            serde_json::json!({"field":"project_summary","value":"Saved"}).to_string()
        );
        expected[5]=serde_json::json!(serde_json::json!({"revision":"r1","value":{"field":"project_summary","value":"Before"}}).to_string());
        conn.execute_batch(&migration_section_sql("planning_peers"))
            .unwrap();
        let mut actual: serde_json::Value = serde_json::from_str(&rows(&conn)).unwrap();
        // Compare retained JSON values, independently of object-key ordering.
        for index in [4, 5] {
            actual[index] = serde_json::from_str(actual[index].as_str().unwrap()).unwrap();
            expected[index] = serde_json::from_str(expected[index].as_str().unwrap()).unwrap();
        }
        assert_eq!(actual, expected);
        conn.execute("INSERT INTO project_changes(id,project_id,value_json) VALUES('prose-proof','project-proof',?1)", [serde_json::to_string(&loopflow_model::plan::WorkValue::ProjectDescription(Some("Purpose".into()))).unwrap()]).unwrap();
        assert_eq!(
            conn.query_row(
                "SELECT seq FROM project_changes WHERE id='prose-proof'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            43
        );
        validate_foreign_keys(&conn).unwrap();
    }

    #[test]
    fn provider_columns_preserve_released_observations_and_local_execution() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, "planning_peers");
        conn.execute_batch(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/migrations/planning_relationships.sql"
        )))
        .unwrap();
        conn.execute_batch(r#"
            INSERT INTO pm_projects(repo,provider,id,observed_at,body,archived,membership_unresolved,task_order_json)
            VALUES('/repo','linear','foreign',17,'{"revision":"2026-10-10T12:00:00Z","description":"Foreign prose","initiative_ids":["other","disputed"],"team_ids":["foreign"]}',1,1,'["not-local"]'),
                  ('/repo','linear','partial',19,'{"initiative_ids":["initiative"]}',0,0,NULL);
            INSERT INTO pm_items(repo,provider,id,identifier,project_id,observed_at,body,needs_refresh)
            VALUES('/repo','linear','unmapped','OTHER-1','foreign',23,'{"project_id":"contradictory","team_id":"foreign","completed_at":null,"due_date":"2026-10-17"}',1),
                  ('/repo','linear','partial','OTHER-2',NULL,11,'{"name":"Unmapped"}',0);
            INSERT INTO pm_issue_changes(issue_id,revision_ns,removed) VALUES('unmapped',123,1);
            INSERT INTO pm_wave_sync(wave_id,provider,initiative,synced_at) VALUES('wave-proof','linear','initiative',29);
            INSERT INTO pm_wave_projects(wave_id,project_id,position) VALUES('wave-proof','foreign',4);
            INSERT INTO processes(id,trace_id,command,cwd,started_at)
            VALUES('11111111-1111-4111-8111-111111111111','trace','lf run code','/retained/task',2);
            INSERT INTO task_workflows(task_id,graph,node,edge,lf_process_id,updated_at)
            VALUES('task-proof','{"name":"saved","nodes":[],"edges":[{"from":"review","to":"end"}]}','review',0,'11111111-1111-4111-8111-111111111111',7);
            UPDATE tasks SET worktree='/retained/task',external_issue_id='legacy-identity' WHERE id='task-proof';
            INSERT INTO task_state_deliveries(id,task_id,target,attempted,error)
            VALUES('uncertain','task-proof','completed',1,'Lost response');
        "#).unwrap();
        conn.execute_batch(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/migrations/planning_local_sessions.sql"
        )))
        .unwrap();
        let tables = [
            "tasks",
            "processes",
            "task_workflows",
            "agent_sessions",
            "session_events",
            "session_activity",
            "task_events",
            "task_comment_deliveries",
            "task_state_deliveries",
            "pm_issue_changes",
            "pm_wave_sync",
            "pm_wave_projects",
        ];
        let rows = |table: &str| {
            let mut query = conn.prepare(&format!("SELECT * FROM {table}")).unwrap();
            let columns = query.column_count();
            query
                .query_map([], |row| {
                    (0..columns)
                        .map(|i| row.get::<_, rusqlite::types::Value>(i))
                        .collect::<rusqlite::Result<Vec<_>>>()
                })
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap()
        };
        let before: Vec<_> = tables.iter().map(|table| rows(table)).collect();
        let sql = migration_section_sql("planning_peers");
        super::_migration_transaction(&conn, |conn, _guards| {
            conn.execute_batch(&sql)?;
            super::convert_released_data(conn, &sql)
        })
        .unwrap();
        for (table, expected) in tables.iter().zip(before) {
            assert_eq!(rows(table), expected, "{table}");
        }
        let project: (String,String,i64,i64,i64,String) = conn.query_row(
            "SELECT description,description_revision,description_observed_at,observed_at,archived+membership_unresolved,initiative_ids FROM pm_projects WHERE id='foreign'", [],
            |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?,row.get(5)?))).unwrap();
        assert_eq!(
            project,
            (
                "Foreign prose".into(),
                "2026-10-10T12:00:00Z".into(),
                17,
                17,
                2,
                "[\"other\",\"disputed\"]".into()
            )
        );
        let issues: Vec<_> = conn.prepare(
            "SELECT id,project_id,claimed_project_id,completed_at_observed,due_date_observed,observed_at FROM pm_items ORDER BY id").unwrap()
            .query_map([], |row| Ok((row.get::<_,String>(0)?,row.get::<_,Option<String>>(1)?,row.get::<_,Option<String>>(2)?,row.get::<_,bool>(3)?,row.get::<_,bool>(4)?,row.get::<_,i64>(5)?))).unwrap().collect::<Result<_,_>>().unwrap();
        assert_eq!(
            issues,
            vec![
                ("partial".into(), None, None, false, false, 11),
                (
                    "unmapped".into(),
                    Some("foreign".into()),
                    Some("contradictory".into()),
                    true,
                    true,
                    23
                )
            ]
        );
        assert!(conn.prepare("SELECT body FROM pm_projects").is_err());
        assert!(conn.prepare("SELECT body FROM pm_items").is_err());
        assert_eq!(
            conn.query_row("SELECT count(*) FROM projects", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            1
        );
        validate_foreign_keys(&conn).unwrap();
    }

    #[test]
    fn invalid_provider_conversion_rolls_back_schema_and_original_evidence() {
        for body in [
            "retained invalid input",
            r#"{"name":[]}"#,
            r#"{"name":12}"#,
            r#"{"rank":true}"#,
            r#"{"completed":1}"#,
        ] {
            let conn = open();
            apply_before_migration(&observers(), &build(), &conn, "planning_peers");
            conn.execute("INSERT INTO pm_items(repo,provider,id,identifier,observed_at,body) VALUES('/repo','linear','unreadable','OTHER-1',17,?1)",[body]).unwrap();
            let error = super::_migration_transaction(&conn, |conn, _guards| {
                conn.execute_batch(&migration_section_sql("planning_peers"))?;
                Ok(())
            })
            .unwrap_err();
            assert!(
                error.to_string().contains("malformed JSON")
                    || error.to_string().contains("valid=1"),
                "{error}"
            );
            assert_eq!(
                conn.query_row("SELECT body,observed_at FROM pm_items", [], |r| Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?
                )))
                .unwrap(),
                (body.into(), 17)
            );
            assert!(conn.prepare("SELECT description FROM projects").is_err());
            assert!(conn.prepare("SELECT revision FROM pm_items").is_err());
        }
    }

    #[test]
    fn structured_project_content_preserves_released_work_and_pending_delivery() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, "planning_peers");
        conn.execute_batch(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/migrations/project_content.sql"
        )))
        .unwrap();
        apply_project_content_cut(&conn).unwrap();
        let (description, krs, targets, revision): (String, String, String, i64) = conn.query_row(
            "SELECT description,krs,metric_targets,pm_snapshot_synced_at FROM projects WHERE id='retained-project'", [],
            |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?))).unwrap();
        assert_eq!(
            description,
            "Authored purpose.\n\n## Example\n````markdown\n```yaml\nworkflow: example\nflow: legacy-example\n```\n## KRs\n- [x] Example only\n````\nTarget rationale.\nTarget note.\nThis preamble is authored prose.\n## Notes\nKeep these bytes.\n"
        );
        assert_eq!(revision, 7);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&krs).unwrap(),
            serde_json::json!([
                {"text":"Retain this continued proof","holds":true}, {"text":"Check offline saves","holds":false}
            ])
        );
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&targets).unwrap(),
            serde_json::json!([
                {"metric_id":"recovery","target":{"kind":"at_least","value":1.0}}
            ])
        );
        // `ship_it` drops Workflows short of `end`; the next run takes up a graph.
        assert_eq!(
            conn.query_row(
                "SELECT count(*) FROM task_graphs WHERE task_id='retained-task'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
        assert_eq!(
            conn.query_row(
                "SELECT worktree FROM tasks WHERE id='retained-task'",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            "/retained/task"
        );
        assert_eq!(
            conn.query_row(
                "SELECT external_project_id FROM projects WHERE id='retained-project'",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            "linear-project"
        );
        assert_eq!(
            conn.query_row(
                "SELECT count(*) FROM task_state_deliveries WHERE task_id='retained-task'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            1
        );
        assert_eq!(
            conn.query_row(
                "SELECT kind_json FROM project_events WHERE project_id='retained-project'",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            r#"{"kind":"iteration_completed","iteration":3,"summary":"Keep judgment"}"#
        );
        assert!(conn
            .prepare("SELECT project_prompt_context FROM projects")
            .is_err());
    }

    #[test]
    fn task_checkout_machine_migration_preserves_locations_and_history() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, "task_checkout_machine");
        conn.execute_batch(r#"
            INSERT INTO waves(id,name,repo,created_at) VALUES('w','proof','/repo',1);
            INSERT INTO projects(id,wave_id,external_project_id,created_at) VALUES('p','w','external-p',1);
            INSERT INTO tasks(id,project_id,external_issue_id,issue_identifier,created_at,worktree)
                VALUES('t','p','external-t','PROOF-1',1,'/repo/task'),
                      ('unknown','p','external-unknown','PROOF-2',1,'/repo/unknown'),
                      ('no-checkout','p','external-empty','PROOF-3',1,'');
            INSERT INTO machines(id,route,created_at,observed_at) VALUES('machine-b','worker',1,1);
            INSERT INTO work_placements(task_id,machine_id,placed_at)
                SELECT 't',id,1 FROM machines WHERE route='local';
            INSERT INTO work_placements(task_id,machine_id,placed_at)
                SELECT 'no-checkout',id,1 FROM machines WHERE route='local';
            UPDATE tasks SET branch='proof',base_commit='abc' WHERE id='t';
            INSERT INTO task_prs(id,task_id,sequence,slug,branch,base_commit,created_at,updated_at)
                VALUES('pr','t',1,'proof','proof','abc',1,1);
            INSERT INTO processes(id,trace_id,command,cwd,started_at)
                VALUES('process','trace','lf run code','/repo/task',1);
            INSERT INTO agent_sessions(id,title,title_source,created_at,cwd,task_id,wave_id,input_published)
                VALUES('session','Keep draft','human',1,'/repo/task','t','w',0);
            INSERT INTO processes(id,kind,trace_id,parent_lf_process_id,agent_session_id,attached_lf_process_id,started_at)
                VALUES('agent','agent','trace','process','session','process',1);
            UPDATE agent_sessions SET agent_process_id='agent' WHERE id='session';
        "#).unwrap();
        let history = || -> Vec<Vec<Vec<rusqlite::types::Value>>> {
            ["task_prs", "processes", "agent_sessions"]
                .iter()
                .map(|table| {
                    let mut query = conn.prepare(&format!("SELECT * FROM {table}")).unwrap();
                    let count = query.column_count();
                    query
                        .query_map([], |row| (0..count).map(|i| row.get(i)).collect())
                        .unwrap()
                        .collect::<Result<_, _>>()
                        .unwrap()
                })
                .collect()
        };
        let before = history();
        let local: String = conn
            .query_row("SELECT id FROM machines WHERE route='local'", [], |r| {
                r.get(0)
            })
            .unwrap();
        conn.execute_batch(&migration_section_sql("task_checkout_machine"))
            .unwrap();
        super::convert_released_data(&conn, &migration_section_sql("task_checkout_machine"))
            .unwrap();
        conn.execute(
            "UPDATE work_placements SET machine_id='machine-b' WHERE task_id='t'",
            [],
        )
        .unwrap();
        let locations: Vec<(String, String, Option<String>)> = conn
            .prepare("SELECT id,worktree,checkout_machine_id FROM tasks ORDER BY id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            locations,
            vec![
                ("no-checkout".into(), "".into(), None),
                ("t".into(), "/repo/task".into(), Some(local.clone())),
                ("unknown".into(), "/repo/unknown".into(), None),
            ]
        );
        let provenance: String = conn
            .query_row(
                "SELECT provenance FROM work_placements WHERE task_id='t'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(provenance, "legacy");
        // An unconfigured destination can be retained without a Machine row;
        // the recorded execution location and local enablement stay unchanged.
        conn.execute(
            "UPDATE work_placements SET machine_id='unconfigured' WHERE task_id='t'",
            [],
        )
        .unwrap();
        assert_eq!(
            conn.query_row(
                "SELECT count(*) FROM machines WHERE id='unconfigured'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
        let repository: String = conn
            .query_row(
                "SELECT id FROM repository_plans WHERE repo='/repo'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        loopflow_model::durable::RepositoryId::parse(&repository).unwrap();
        assert_eq!(history(), before);
        validate_foreign_keys(&conn).unwrap();
    }

    #[test]
    fn task_pr_continuation_preserves_released_delivery_and_one_current_pr() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        apply_before_migration(&observers(), &build(), &conn, "task_pr_continuation");
        conn.execute_batch(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/migrations/task_pr_continuation.sql"
        )))
        .unwrap();
        conn.execute_batch(&migration_section_sql("task_pr_continuation"))
            .unwrap();
        conn.execute("UPDATE tasks SET base_commit='next-base' WHERE id='t'", [])
            .unwrap();
        let base: String = conn
            .query_row(
                "SELECT base_commit FROM task_prs WHERE id='first'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(base, "base");
        conn.execute("UPDATE task_prs SET historical=1 WHERE id='first'", [])
            .unwrap();
        conn.execute_batch("INSERT INTO task_prs(id,task_id,sequence,slug,branch,base_commit,publication_requested_at,created_at,updated_at)
          VALUES('second','t',2,'work','work','next-base',2,2,2)").unwrap();
        assert!(conn
            .execute("UPDATE task_prs SET historical=1 WHERE id='second'", [])
            .is_err());
        assert!(conn
            .execute("UPDATE task_prs SET github_number=99 WHERE id='first'", [])
            .is_err());
        assert!(conn
            .execute("DELETE FROM task_prs WHERE id='first'", [])
            .is_err());
        assert!(conn.execute_batch("INSERT INTO task_prs(id,task_id,sequence,slug,branch,base_commit,created_at,updated_at)
          VALUES('third','t',3,'work','work','next-base',3,3)").is_err());
        let current: String = conn
            .query_row(
                "SELECT id FROM task_prs WHERE task_id='t' AND historical=0",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(current, "second");
        validate_foreign_keys(&conn).unwrap();
    }

    #[test]
    fn optional_task_pr_preserves_placement_and_freezes_prior_delivery() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        apply_before_migration(&observers(), &build(), &conn, "local_planning");
        conn.execute_batch(r#"
            INSERT INTO waves(id,name,repo,created_at) VALUES('w','product','/repo',1);
            INSERT INTO projects(id,wave_id,external_project_id,created_at) VALUES('p','w','linear-p',1);
            INSERT INTO tasks(id,project_id,external_issue_id,issue_identifier,worktree,workspace_slug,created_at,updated_at)
            VALUES('research','p','research-issue','R-1','/research','research',1,1),
                  ('single','p','single-issue','R-2','/single','single',1,1),
                  ('chain','p','chain-issue','R-3','/chain','chain',1,1),
                  ('continuing','p','continuing-issue','R-4','/continuing','continuing',1,1);
            INSERT INTO task_prs(id,task_id,sequence,slug,branch,base_commit,created_at,updated_at)
            VALUES('placeholder','research',1,'research','research','research-base',1,1);
            INSERT INTO task_prs(id,task_id,sequence,slug,branch,base_commit,publication_requested_at,
              github_number,github_url,merge_commit,created_at,updated_at)
            VALUES('single-pr','single',1,'single','single','single-base',1,1,'https://github.com/a/b/pull/1',NULL,1,1),
                  ('old-pr','chain',1,'old','old','old-base',1,2,'https://github.com/a/b/pull/2','merged',1,1),
                  ('current-pr','chain',2,'current','current','current-base',1,3,'https://github.com/a/b/pull/3',NULL,1,1);
            INSERT INTO task_prs(id,task_id,sequence,slug,branch,base_commit,publication_requested_at,
              github_number,github_url,merge_commit,after_merge,next_slug,merge_mode,merge_requested_at,merge_head_sha,github_head_sha,created_at,updated_at)
            VALUES('continued-pr','continuing',1,'prior','prior','prior-base',1,4,'https://github.com/a/b/pull/4','merged','continue_task','continuing','auto',1,'head','head',1,1);
            INSERT INTO task_prs(id,task_id,sequence,slug,branch,base_commit,created_at,updated_at)
            VALUES('successor-placeholder','continuing',2,'continuing','continuing','prior-base',2,2);
            INSERT INTO task_events(task_id,kind_json,created_at) VALUES('chain',
              '{"kind":"follow_up","remaining":{"outcome":"Check release","evidence":"Installed command works","check_at":42},"reason":"Accepted release check"}',1);
        "#).unwrap();
        conn.execute_batch(r#"INSERT INTO task_workflows(task_id,graph,node,updated_at)
            VALUES('research','{"name":"research","nodes":[],"edges":[]}','end',4);
            INSERT INTO task_events(task_id,kind_json,created_at) VALUES('research','{"kind":"completed","summary":"accepted findings"}',4);"#).unwrap();
        conn.execute_batch(r#"
            UPDATE tasks SET pm_writeback_json='{"state":"pending","operation":"complete_task","error":"offline"}' WHERE id='single';
            INSERT INTO agent_sessions(id,title,title_source,created_at,input_published,cwd,task_id,wave_id)
                VALUES('conversation','Retained conversation','human',2,0,'/single','single','w');
            UPDATE task_prs SET parent_pr_id='old-pr' WHERE id='current-pr';
        "#).unwrap();
        conn.execute_batch(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/migrations/optional_task_pr_held_process.sql"
        )))
        .unwrap();
        apply_sqlite(&conn).unwrap();
        apply_pending_migrations(&observers(), &build(), &conn);
        assert_eq!(
            conn.query_row(
                "SELECT planning_completed FROM tasks WHERE id='research'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            1
        );
        conn.execute(
            "UPDATE task_graphs SET step='start' WHERE task_id='research'",
            [],
        )
        .unwrap();
        assert_eq!(
            conn.query_row(
                "SELECT planning_completed FROM tasks WHERE id='research'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            1
        );
        // The pending completion reaches the tracker queue still unconfirmed.
        let pending: (String, String) = conn
            .query_row(
                "SELECT json_extract(value_json,'$.value.planning_state'),phase FROM tracker_actions
                 WHERE task_id='single' AND kind='state'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(pending, ("completed".into(), "sent".into()));
        // Released `ship_it` dropped positions short of `end`; their next run
        // takes up a Graph without retaining that earlier execution.
        let execution: i64 = conn
            .query_row(
                "SELECT count(*) FROM task_graphs WHERE task_id='single'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(execution, 0);
        assert_eq!(
            conn.query_row(
                "SELECT task_id FROM agent_sessions WHERE id='conversation'",
                [],
                |row| row.get::<_, String>(0),
            )
            .unwrap(),
            "single"
        );
        assert_eq!(
            conn.query_row(
                "SELECT parent_pr_id FROM tasks WHERE id='chain'",
                [],
                |row| row.get::<_, String>(0),
            )
            .unwrap(),
            "old-pr"
        );
        let placement: (String, String) = conn
            .query_row(
                "SELECT branch,base_commit FROM tasks WHERE id='research'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(placement, ("research".into(), "research-base".into()));
        let current: Vec<String> = conn
            .prepare("SELECT id FROM task_prs WHERE historical=0 ORDER BY id")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(current, vec!["current-pr", "single-pr"]);
        assert!(conn
            .execute(
                "UPDATE task_prs SET base_commit='changed' WHERE id='old-pr'",
                []
            )
            .is_err());
        assert!(conn
            .execute("DELETE FROM task_prs WHERE id='old-pr'", [])
            .is_err());
        // The retained placeholder cannot block first publication on this branch.
        conn.execute_batch("INSERT INTO task_prs(id,task_id,sequence,slug,branch,base_commit,publication_requested_at,created_at,updated_at)
          VALUES('research-pr','research',2,'research','research','research-base',2,2,2)").unwrap();
        assert!(conn.execute_batch("INSERT INTO task_prs(id,task_id,sequence,slug,branch,base_commit,publication_requested_at,created_at,updated_at)
          VALUES('duplicate','research',3,'research','research','research-base',3,3,3)").is_err());
        let obligation: String = conn.query_row("SELECT kind_json FROM task_events WHERE task_id='chain' AND json_extract(kind_json,'$.kind')='follow_up'", [], |row| row.get(0)).unwrap();
        assert!(obligation.contains("Check release"));
        let conversion: String = conn.query_row("SELECT kind_json FROM task_events WHERE task_id='continuing' AND json_extract(kind_json,'$.kind')='follow_through_conversion'", [], |row| row.get(0)).unwrap();
        assert!(conversion.contains("continuing"));
        let current_continuation: i64 = conn
            .query_row(
                "SELECT count(*) FROM task_prs WHERE task_id='continuing' AND historical=0",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(current_continuation, 0);
        let violations: i64 = conn
            .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(violations, 0);
    }

    #[test]
    fn process_names_preserves_released_history_and_constraints() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, "process_names");
        conn.execute_batch(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/migrations/process_names_released.sql"
        )))
        .unwrap();
        let rows = |table: &str| -> Vec<Vec<rusqlite::types::Value>> {
            let mut query = conn.prepare(&format!("SELECT * FROM {table}")).unwrap();
            let columns = query.column_count();
            query
                .query_map([], |row| (0..columns).map(|i| row.get(i)).collect())
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        let tables = [
            ("execs", "processes"),
            ("flow_execs", "flow_processes"),
            ("flow_exec_steps", "flow_process_steps"),
            ("agent_sessions", "agent_sessions"),
            ("session_events", "session_events"),
            ("waves", "waves"),
            ("tasks", "tasks"),
            ("task_workflows", "task_workflows"),
            ("task_workflow_moves", "task_workflow_moves"),
        ];
        let before: Vec<_> = tables.iter().map(|(old, _)| rows(old)).collect();
        let revision: i64 = conn
            .query_row(
                "SELECT revision FROM store_revisions WHERE domain='execs'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        conn.execute_batch(&migration_section_sql("process_names"))
            .unwrap();
        for ((_, current), mut expected) in tables.iter().zip(before) {
            if *current == "processes" {
                for row in &mut expected {
                    row.push(rusqlite::types::Value::Null);
                }
            }
            assert_eq!(rows(current), expected, "{current}");
        }
        assert!(rows("pragma_foreign_key_check").is_empty());
        assert!(conn.prepare("SELECT * FROM execs").is_err());
        assert!(conn
            .execute("UPDATE flow_processes SET flow='changed'", [])
            .is_err());
        assert!(conn
            .execute("UPDATE flow_process_steps SET node=8", [])
            .is_err());
        assert!(conn
            .execute_batch(include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/migrations/process_names_unstarted_step.sql"
            )))
            .is_err());
        conn.execute("UPDATE tasks SET started_at=started_at WHERE id='t'", [])
            .unwrap();
        assert!(conn
            .execute("UPDATE tasks SET started_at=started_at+1 WHERE id='t'", [])
            .is_err());
        conn.execute_batch(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/migrations/process_names_finish_parent.sql"
        )))
        .unwrap();
        let after: i64 = conn
            .query_row(
                "SELECT revision FROM store_revisions WHERE domain='processes'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(after, revision + 1);
    }

    #[test]
    fn store_revisions_upgrade_starts_counting_without_touching_released_rows() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, "store_revisions");
        conn.execute_batch(
            "INSERT INTO waves(id,name,repo,created_at) VALUES('wave-released','proof','/repo',1);",
        )
        .unwrap();
        conn.execute_batch(&migration_section_sql("store_revisions"))
            .unwrap();
        let revision = |domain: &str| -> i64 {
            conn.query_row(
                "SELECT revision FROM store_revisions WHERE domain=?1",
                [domain],
                |row| row.get(0),
            )
            .unwrap()
        };
        // Rows written before the upgrade are not counted as changes.
        assert_eq!(revision("planning"), 0);
        conn.execute(
            "UPDATE waves SET name='renamed' WHERE id='wave-released'",
            [],
        )
        .unwrap();
        assert_eq!(revision("planning"), 1);
        assert_eq!(revision("sessions"), 0);
        let unfinished: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name IN
                 ('execs_unfinished','session_events_exec','flow_events_exec')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(unfinished, 3);
    }

    #[test]
    fn remove_ask_preserves_conversations_and_history() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, "remove_ask");
        conn.execute_batch("INSERT INTO waves(id,name,repo,created_at) VALUES('wave-preserved','proof','/repo',1);
            INSERT INTO projects(id,wave_id,external_project_id,created_at) VALUES('project-preserved','wave-preserved','external-project',1);
            INSERT INTO tasks(id,project_id,external_issue_id,issue_identifier,worktree,created_at) VALUES('task-preserved','project-preserved','external-issue','PROOF-1','/repo',1);").unwrap();
        for (id, completed, native, published) in [
            ("completed", Some(30), Some("native-completed"), true),
            ("open", None, Some("native-open"), true),
            ("reserved", None, None, false),
        ] {
            conn.execute("INSERT INTO agent_sessions(id,title,title_source,ready_summary,completed_at,created_at,request,kind,interactive,cwd,skill,provider,provider_thread,input_published)
                VALUES(?1,?1,'human',?2,?3,10,'Retained request','ask',1,'/repo','unblock','codex',?4,?5)",
                rusqlite::params![id, completed.map(|_| "Retained answer"), completed, native, published]).unwrap();
            conn.execute("INSERT INTO session_events(session_id,kind,receipt_key,observed_at,payload) VALUES(?1,'captured',?2,10,'{}')",
                rusqlite::params![id, format!("run_{id}")]).unwrap();
            conn.execute(
                "UPDATE agent_sessions SET current_capture=last_insert_rowid() WHERE id=?1",
                [id],
            )
            .unwrap();
        }
        conn.execute("UPDATE agent_sessions SET task_id='task-preserved',wave_id='wave-preserved',work_source='inherited'", []).unwrap();
        let before: Vec<(i64, String, String)> = conn
            .prepare("SELECT seq,session_id,payload FROM session_events ORDER BY seq")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        conn.execute_batch(&migration_section_sql("remove_ask"))
            .unwrap();
        for (id, completed, native, published) in [
            ("completed", Some(30), Some("native-completed"), true),
            ("open", None, Some("native-open"), true),
            ("reserved", None, None, false),
        ] {
            let row = conn.query_row("SELECT kind,skill,primary_scope,request,completed_at,provider_thread,input_published,ready_summary FROM agent_sessions WHERE id=?1", [id], |row| Ok((
                row.get::<_,String>(0)?,row.get::<_,Option<String>>(1)?,row.get::<_,Option<String>>(2)?,row.get::<_,String>(3)?,
                row.get::<_,Option<i64>>(4)?,row.get::<_,Option<String>>(5)?,row.get::<_,bool>(6)?,row.get::<_,Option<String>>(7)?
            ))).unwrap();
            assert_eq!(
                row,
                (
                    "conversation".into(),
                    None,
                    None,
                    "Retained request".into(),
                    completed,
                    native.map(str::to_string),
                    published,
                    completed.map(|_| "Retained answer".into())
                )
            );
        }
        let after: Vec<(i64, String, String)> = conn
            .prepare("SELECT seq,session_id,payload FROM session_events ORDER BY seq")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(after, before);
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM agent_sessions WHERE task_id='task-preserved' AND wave_id='wave-preserved' AND work_source='inherited'", [], |row| row.get::<_, i64>(0)).unwrap(), 3);
    }

    #[test]
    fn expected_schema_reuse_keeps_prefixes_and_changed_sql_distinct() {
        let conn = open();
        let first = [baseline(), SECOND_IN_SAME_MINOR];
        apply_set(&observers(), &build(), &conn, &first, &mut Vec::new()).unwrap();
        validate_schema(&build(), &conn, &first).unwrap();
        assert!(validate_schema(&build(), &conn, &first[..1]).is_err());

        let changed = [
            baseline(),
            Migration {
                sql: "ALTER TABLE waves ADD COLUMN different_note TEXT;",
                ..SECOND_IN_SAME_MINOR
            },
        ];
        assert!(validate_schema(&build(), &conn, &changed).is_err());
        let other = open();
        apply_set(&observers(), &build(), &other, &changed, &mut Vec::new()).unwrap();
        validate_schema(&build(), &other, &changed).unwrap();
        assert!(validate_schema(&build(), &other, &first).is_err());
        validate_schema(&build(), &conn, &first).unwrap();
    }

    fn baseline() -> Migration {
        MIGRATIONS[0]
    }

    fn apply_divergent_history(conn: &rusqlite::Connection, count: usize) {
        let canonical_start = MIGRATIONS
            .iter()
            .position(|migration| name_of(migration) == "interactive_handoffs")
            .unwrap();
        apply_set(
            &observers(),
            &build(),
            conn,
            &MIGRATIONS[..canonical_start],
            &mut Vec::new(),
        )
        .unwrap();
        for migration in &DIVERGENT_MIGRATIONS[..count] {
            conn.execute_batch(migration.sql).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, unixepoch())",
                [migration.version()],
            )
            .unwrap();
        }
    }

    fn apply_permuted_history(conn: &rusqlite::Connection) {
        let context_start = MIGRATIONS
            .iter()
            .position(|migration| name_of(migration) == "context_pressure")
            .unwrap();
        apply_set(
            &observers(),
            &build(),
            conn,
            &MIGRATIONS[..context_start],
            &mut Vec::new(),
        )
        .unwrap();
        conn.execute("UPDATE schema_migrations SET applied_at = rowid", [])
            .unwrap();
        let applied_at = conn
            .query_row("SELECT MAX(applied_at) FROM schema_migrations", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap();
        let permutation = [
            ("0.11.009_profiles", "profiles"),
            (
                "0.11.010_provider_account_lifecycle",
                "provider_account_lifecycle",
            ),
            ("0.11.011_context_pressure", "context_pressure"),
            (
                "0.11.012_context_input_normalization",
                "context_input_normalization",
            ),
        ];
        for (offset, (version, name)) in permutation.into_iter().enumerate() {
            let migration = MIGRATIONS
                .iter()
                .find(|migration| name_of(migration) == name)
                .unwrap();
            conn.execute_batch(migration.sql).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, ?2)",
                (version, applied_at + offset as i64 + 1),
            )
            .unwrap();
        }
    }

    fn columns(conn: &rusqlite::Connection, table: &str) -> Vec<String> {
        let quoted = format!("\"{}\"", table.replace('"', "\"\""));
        let mut statement = conn
            .prepare(&format!("PRAGMA table_info({quoted})"))
            .unwrap();
        statement
            .query_map([], |row| row.get(1))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    }

    /// Insert one trace row carrying `capture_status`, reporting whether the
    /// table's CHECK constraint accepted it. Historical prefixes still use
    /// the pre-reduction table name.
    fn capture_status_accepts(conn: &rusqlite::Connection, capture_status: &str) -> bool {
        let id = format!("probe-{capture_status}");
        let table = if conn
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'agent_invocations'",
                [],
                |_| Ok(()),
            )
            .is_ok()
        {
            "agent_invocations"
        } else {
            "agent_launches"
        };
        let inserted = conn
            .execute(
                &format!(
                    "INSERT INTO {table} (
                     id, run_id, process_id, started_at, repo, worktree, provider,
                     surface, capture_status, outcome, artifact_dir,
                     conversation_path, conversation_event_count, conversation_bytes
                 ) VALUES (?1, 'run-probe', 'proc-probe', 100, '/repo', '/repo',
                     'codex', 'headless', ?2, 'completed', 'probe/dir',
                     'probe/conversation.jsonl', 1, 10)"
                ),
                rusqlite::params![id, capture_status],
            )
            .is_ok();
        if inserted {
            conn.execute(&format!("DELETE FROM {table} WHERE id = ?1"), [&id])
                .unwrap();
        }
        inserted
    }

    fn find_backup(directory: &std::path::Path, prefix: &str) -> std::path::PathBuf {
        std::fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| {
                path.file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with(prefix))
            })
            .unwrap_or_else(|| panic!("no backup starts with {prefix:?}"))
    }

    /// Released batches stay in numeric id order and every later migration
    /// follows them.
    #[test]
    fn released_history_precedes_later_migrations_in_id_order() {
        let released: Vec<MigrationId> = MIGRATIONS
            .iter()
            .map_while(|migration| MigrationId::parse_version(migration.version))
            .collect();
        assert!(released.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(MIGRATIONS[released.len()..]
            .iter()
            .all(|migration| super::super::migration_catalog::is_slug(migration.version)));
        validate_set(MIGRATIONS).unwrap();
    }

    #[test]
    fn a_fresh_database_applies_the_whole_chain_once() {
        let conn = open();
        conn.execute_batch("PRAGMA foreign_keys = ON").unwrap();
        apply_sqlite(&conn).unwrap();

        assert!(conn
            .query_row("PRAGMA foreign_keys", [], |row| row.get::<_, bool>(0))
            .unwrap());
        assert_eq!(
            latest_version_sqlite(&build(), &conn).unwrap(),
            latest_known_version()
        );
        assert!(product_schema(&conn)
            .unwrap()
            .iter()
            .any(|object| object.object_type == "table" && object.name == "tasks"));
        let schema = product_schema(&conn).unwrap();
        for deleted in ["bus_messages", "bus_cursors"] {
            assert!(
                !schema
                    .iter()
                    .any(|object| object.object_type == "table" && object.name == deleted),
                "{deleted} must be absent from the current schema"
            );
        }
        assert!(!schema.iter().any(|object| {
            object.object_type == "table"
                && matches!(object.name.as_str(), "task_sessions" | "project_sessions")
        }));
        assert!(!columns(&conn, "tasks")
            .iter()
            .any(|column| { matches!(column.as_str(), "status" | "status_reason" | "status_at") }));
        assert!(!columns(&conn, "projects")
            .iter()
            .any(|column| { matches!(column.as_str(), "status_reason" | "status_at") }));
        for table in ["projects", "tasks"] {
            let names = columns(&conn, table);
            assert!(!names.iter().any(|name| name == "current_directive_version"));
            assert!(!names
                .iter()
                .any(|name| name == "incorporated_directive_version"));
        }
        assert_eq!(
            conn.query_row(
                "SELECT COUNT(*) FROM sqlite_schema
                 WHERE type='table' AND name IN (
                    'child_directives', 'launches', 'turns',
                    'interaction_reviews', 'interactive_handoffs',
                    'bus_messages', 'bus_cursors'
                 )",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap(),
            0,
            "the durable spine has no compatibility, Agent Bus, or shadow lifecycle tables"
        );
        apply_sqlite(&conn).unwrap();
        assert_eq!(
            applied_versions(&conn).unwrap(),
            MIGRATIONS
                .iter()
                .map(Migration::version)
                .collect::<Vec<_>>()
        );
    }

    /// Everything up to but excluding `name`. A test whose subject is one
    /// migration names it, so appending the next migration cannot silently
    /// re-point the test at different SQL.
    fn prefix_before(name: &str) -> &'static [Migration] {
        let index = MIGRATIONS
            .iter()
            .position(|migration| name_of(migration) == name)
            .expect("named migration is registered");
        &MIGRATIONS[..index]
    }

    fn apply_through(conn: &rusqlite::Connection, name: &str) {
        let index = MIGRATIONS
            .iter()
            .position(|migration| name_of(migration) == name)
            .expect("named migration is registered");
        apply_set(
            &observers(),
            &build(),
            conn,
            &MIGRATIONS[..=index],
            &mut Vec::new(),
        )
        .unwrap();
    }

    fn apply_draft(conn: &rusqlite::Connection, name: &str) {
        let section = section(name);
        conn.execute_batch(&section.sql[section.body]).unwrap();
    }

    #[test]
    fn clear_confirmed_tracker_action_errors_preserves_pending_and_retired_reasons() {
        let conn = open();
        let slug = "clear_confirmed_tracker_action_errors";
        apply_before_migration(&observers(), &build(), &conn, slug);
        conn.execute_batch(
            "INSERT INTO repository_plans(id,repo,selected)
             VALUES('repo_11111111111111111111111111111111','/repo',1);
             INSERT INTO tasks(id,repository_id,issue_identifier,created_at)
             VALUES('task_11111111111111111111111111111111','repo_11111111111111111111111111111111','lf-123456',1);
             INSERT INTO tracker_actions(id,task_id,kind,value_json,phase,tracker,error)
             SELECT column1,'task_11111111111111111111111111111111','comment','{}',column1,'linear','reason'
             FROM (VALUES ('queued'),('sent'),('confirmed'),('retired'));"
        ).unwrap();
        apply_draft(&conn, slug);
        for phase in ["queued", "sent", "confirmed", "retired"] {
            let error: Option<String> = conn
                .query_row(
                    "SELECT error FROM tracker_actions WHERE phase=?1",
                    [phase],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(
                error.as_deref(),
                (phase != "confirmed").then_some("reason"),
                "{phase}"
            );
        }
    }

    #[test]
    fn work_create_receipt_kind_preserves_retry_identity_and_recovery() {
        use crate::sqlite::creation::{CreationIdentity, RecoveryDisposition, WORK_CREATE_KIND};
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, "work_create_receipt_kind");
        conn.execute_batch(
            r#"INSERT INTO creation_receipts
               (request_id,kind,fingerprint,run,task_id,milestone,result,created_at,updated_at)
               VALUES ('retry','task.create','original',0,'task_0123456789ab40008000000000000001','filed',
                       '{"task":{"linear_id":"issue"}}',1,2),
                      ('other','session.new','other',0,NULL,'stopping',NULL,1,2)"#,
        )
        .unwrap();
        apply_draft(&conn, "work_create_receipt_kind");
        let store =
            crate::sqlite::SqliteStore::from_fixture_connection(conn, crate::test_fixture::key);
        let receipt = store.creation_receipt("retry").unwrap().unwrap();
        assert_eq!(receipt.kind, "work.create");
        assert_eq!(receipt.result.unwrap()["task"]["tracker_id"], "issue");
        assert_eq!(receipt.disposition, RecoveryDisposition::Inspect);
        assert_eq!(receipt.explanation, "The created Task was removed");
        assert_eq!(
            store.creation_receipt("other").unwrap().unwrap().kind,
            "session.new"
        );

        let mut retry = CreationIdentity {
            request_id: "retry".into(),
            kind: WORK_CREATE_KIND,
            fingerprint: "original".into(),
            run: false,
        };
        store.check_creation(&retry).unwrap();
        retry.fingerprint = "different".into();
        assert!(matches!(
            store.check_creation(&retry),
            Err(crate::StoreError::Stale(_))
        ));
    }

    #[test]
    fn conversation_admission_preserves_started_history_and_starts_only_on_input() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        apply_before_migration(&observers(), &build(), &conn, "session_admission");
        conn.execute_batch(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/migrations/conversation_admission_released.sql"
        )))
        .unwrap();
        let started = || {
            conn.query_row(
                "SELECT started_at FROM tasks WHERE id='started'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap()
        };
        let first = started();
        conn.execute_batch(&migration_section_sql("session_admission"))
            .unwrap();
        assert_eq!(started(), first);
        let retained: (String, String) = conn.query_row("SELECT t.primary_session_id,c.receipt_key FROM tasks t JOIN agent_sessions s ON s.id=t.primary_session_id JOIN session_events c ON c.seq=s.current_capture WHERE t.id='started'", [], |row| Ok((row.get(0)?,row.get(1)?))).unwrap();
        assert_eq!(
            retained,
            ("history".into(), "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into())
        );
        conn.execute("INSERT INTO agent_sessions(id,title,title_source,interactive,created_at,repo,task_id,wave_id,work_source,cwd,input_published) VALUES('admitted','Future conversation','human',1,3,'/repo',NULL,'wave','declared','/repo',0)", []).unwrap();
        let backlog = || {
            conn.query_row(
                "SELECT started_at FROM tasks WHERE id='backlog'",
                [],
                |row| row.get::<_, Option<i64>>(0),
            )
            .unwrap()
        };
        assert_eq!(backlog(), None);
        conn.execute("UPDATE agent_sessions SET task_id='backlog',work_source='bound',bound_at=6 WHERE id='admitted'", []).unwrap();
        assert_eq!(
            backlog(),
            None,
            "binding an uncaptured conversation is metadata admission"
        );
        conn.execute("INSERT INTO session_events(session_id,kind,receipt_key,observed_at,payload) VALUES('admitted','captured','bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb',7,'{}')", []).unwrap();
        conn.execute(
            "UPDATE agent_sessions SET current_capture=?1 WHERE id='admitted'",
            [conn.last_insert_rowid()],
        )
        .unwrap();
        assert_eq!(backlog(), Some(7));
        assert_eq!(started(), first);
    }

    #[test]
    fn repository_relocation_upgrade_retains_released_work() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        apply_before_migration(&observers(), &build(), &conn, "repository_relocation");
        conn.execute_batch(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/migrations/repository_relocation_released.sql"
        )))
        .unwrap();
        conn.execute_batch(&migration_section_sql("repository_relocation"))
            .unwrap();
        conn.execute(
            "INSERT INTO relocated_task_processes(task_id,process_id) VALUES('task','process')",
            [],
        )
        .unwrap();
        let addresses: (String, String) = conn.query_row(
            "SELECT t.worktree,p.cwd FROM relocated_task_processes r JOIN tasks t ON t.id=r.task_id JOIN processes p ON p.id=r.process_id", [],
            |row| Ok((row.get(0)?,row.get(1)?))).unwrap();
        assert_eq!(addresses, ("/before/task".into(), "/before/task".into()));
    }

    #[test]
    fn designated_panes_resets_released_free_trees() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        apply_before_migration(&observers(), &build(), &conn, "designated_panes");
        conn.execute_batch(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/migrations/pane_layouts_released.sql"
        )))
        .unwrap();
        let sql = migration_section_sql("designated_panes");
        conn.execute_batch(&sql).unwrap();
        super::convert_released_data(&conn, &sql).unwrap();
        super::validate_persisted_json(&conn).unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM work_pane_layouts", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn native_terminal_input_upgrade_preserves_owners_without_inventing_drafts() {
        let conn = open();
        let migration = section("native_terminal_input");
        apply_set(
            &observers(),
            &build(),
            &conn,
            &MIGRATIONS[..migration.index],
            &mut Vec::new(),
        )
        .unwrap();
        conn.execute_batch(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/migrations/native_terminal_input_released.sql"
        )))
        .unwrap();
        apply_set(&observers(), &build(), &conn, MIGRATIONS, &mut Vec::new()).unwrap();
        let owner: (i64, bool, Option<String>) = conn
            .query_row(
                "SELECT started_at,viewed,native_input FROM processes WHERE id='retained-owner'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(owner, (100, true, None));
    }

    #[test]
    fn session_preview_upgrades_released_activity_without_inventing_output() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        apply_before_migration(&observers(), &build(), &conn, "session_preview");
        conn.execute_batch(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/migrations/session_preview_released.sql"
        )))
        .unwrap();
        conn.execute_batch(&migration_section_sql("session_preview"))
            .unwrap();
        let activity: (i64, i64, Option<String>) = conn.query_row(
            "SELECT observed_at,pending_input,preview FROM session_activity WHERE session_id='retained'", [],
            |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?))).unwrap();
        assert_eq!(activity, (100, 1, None));
    }

    #[test]
    fn session_facts_only_folds_stream_usage_into_native_turns_and_keeps_facts() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        apply_before_migration(&observers(), &build(), &conn, "session_facts_only");
        conn.execute_batch(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/migrations/session_facts_only_released.sql"
        )))
        .unwrap();
        conn.execute_batch(&migration_section_sql("session_facts_only"))
            .unwrap();
        let usage = |thread: &str, turn: &str| -> (serde_json::Value, Option<i64>) {
            conn.query_row(
                "SELECT payload,captured_event FROM session_events
                 WHERE kind='usage' AND provider_thread=?1 AND provider_turn=?2",
                [thread, turn],
                |row| {
                    Ok((
                        serde_json::from_str(&row.get::<_, String>(0)?).unwrap(),
                        row.get(1)?,
                    ))
                },
            )
            .unwrap()
        };
        // A matched Claude receipt takes the stream's final usage, with cost.
        let (matched, _) = usage("claude-thread", "matched");
        assert_eq!(matched["final"], true);
        assert_eq!(matched["usage"]["cost_usd"], 0.25);
        assert_eq!(matched["usage"]["context_window_tokens"], 200000);
        // An unmatched one is converted from Claude's raw result usage.
        let (raw, _) = usage("claude-thread", "raw");
        assert_eq!(
            raw,
            serde_json::json!({"provider":"claude","final":true,"usage":{"input_tokens":3,
                "output_tokens":4,"total_input_tokens":10,"cache_read_tokens":5,"cache_write_tokens":2}})
        );
        // Stream-only turns get their native row, kept with their capture.
        let (stream_only, captured) = usage("claude-thread", "stream-only");
        assert_eq!(stream_only["usage"]["cost_usd"], 0.5);
        assert_eq!(captured, Some(1));
        let (codex, _) = usage("codex-thread", "codex-turn");
        assert_eq!(codex["provider"], "codex");
        assert_eq!(codex["usage"]["input_tokens"], 40);
        let (native_codex, _) = usage("codex-thread", "native-codex");
        assert_eq!(native_codex["total"]["inputTokens"], 30);
        let usage_rows: i64 = conn
            .query_row(
                "SELECT count(*) FROM session_events WHERE kind='usage'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(usage_rows, 5, "usage without a provider thread is dropped");

        let stream: Vec<i64> = conn
            .prepare(
                "SELECT seq FROM session_events WHERE kind='observed'
                 AND instr(receipt_key,':events.jsonl:')>0 ORDER BY seq",
            )
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(stream, [3, 8, 10, 31, 32]);
        let silences: Vec<(String, String)> = conn
            .prepare(
                "SELECT receipt_key,json_extract(payload,'$.evidence') FROM session_events
                 WHERE instr(receipt_key,':silence:')>0",
            )
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(
            silences,
            [(
                "run_00000000000000000000000000000001:silence:3".to_string(),
                r#"{"since":1020,"observed_at":1900}"#.to_string()
            )]
        );
        let exec: Option<String> = conn
            .query_row(
                "SELECT json_extract(payload,'$.evidence.exec') FROM session_events
                 WHERE receipt_key LIKE '%:manifest.json'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(exec, None);

        let triggers: String = conn
            .query_row(
                "SELECT group_concat(sql,char(10)) FROM sqlite_master WHERE type='trigger'
                 AND (name LIKE 'store_revision_session_events_%' OR name='store_revision_usage_insert')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(triggers.matches("CREATE TRIGGER").count(), 4);
        for transcript in [
            "events.jsonl",
            "provider_output",
            "conversation",
            "evidence",
        ] {
            assert!(!triggers.contains(transcript), "{transcript} in {triggers}");
        }
        let revision = |domain: &str| -> i64 {
            conn.query_row(
                "SELECT revision FROM store_revisions WHERE domain=?1",
                [domain],
                |row| row.get(0),
            )
            .unwrap()
        };
        let (sessions, usage_revision) = (revision("sessions"), revision("usage"));
        conn.execute(
            "UPDATE session_events SET payload=payload WHERE provider_turn='raw'",
            [],
        )
        .unwrap();
        assert_eq!(
            revision("sessions"),
            sessions,
            "usage is not a Session change"
        );
        conn.execute(
            "INSERT INTO session_events(session_id,provider_thread,provider_turn,kind,receipt_key,observed_at,payload)
             VALUES('conversation','claude-thread','next','usage','',3000,'{}')",
            [],
        )
        .unwrap();
        assert_eq!(revision("usage"), usage_revision + 1);
    }

    fn current_store() -> (tempfile::TempDir, rusqlite::Connection) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("loopflow.db");
        crate::test_database::copy(&path).unwrap();
        (dir, rusqlite::Connection::open(path).unwrap())
    }

    fn recorded_floor(conn: &rusqlite::Connection, version: &str) -> Option<String> {
        conn.query_row(
            "SELECT reader_floor FROM schema_migrations WHERE version = ?1",
            [version],
            |row| row.get(0),
        )
        .unwrap()
    }

    #[test]
    fn additive_tail_does_not_inherit_a_legacy_release_floor() {
        let (_dir, conn) = current_store();
        conn.execute("UPDATE schema_migrations SET reader_floor='0.15.0'", [])
            .unwrap();
        let newer = apply_newer_migration(
            &observers(),
            &build(),
            &conn,
            "-- leaving: waves.promoted_at LOO-123
             ALTER TABLE waves ADD COLUMN colour TEXT;
             CREATE TABLE newer_table (id TEXT);
             CREATE INDEX newer_index ON waves(name);",
        )
        .unwrap();

        assert_eq!(recorded_floor(&conn, &newer), None);
        assert_eq!(latest_version_sqlite(&build(), &conn).unwrap(), newer);
        assert!(!requires_migration_sqlite(&build(), &conn).unwrap());
        validate_sqlite(&build(), &conn).unwrap();
        super::check_reader_floor(&conn).unwrap();
    }

    #[test]
    fn step6_contract_requires_the_catalog_that_retired_the_tables() {
        let conn = open();
        let build = build();
        let expand = "retire_step6_remnants";
        let index = section(expand).index;
        let older = &MIGRATIONS[..index];
        let expanded = &MIGRATIONS[..=index];
        let contract = Migration {
            version: "step6_contract",
            sql: crate::test_fixture::STEP6_CONTRACT,
            merged: true,
        };
        // Later breaking migrations have their own floors.
        let contracted: Vec<_> = expanded.iter().copied().chain([contract]).collect();
        apply_set(&observers(), &build, &conn, &contracted, &mut Vec::new()).unwrap();

        assert_eq!(
            recorded_floor(&conn, contract.version).as_deref(),
            Some(expand)
        );
        let message = apply_set(&observers(), &build, &conn, older, &mut Vec::new())
            .unwrap_err()
            .to_string();
        for expected in [
            expand,
            contract.version,
            "lf install",
            older.last().unwrap().version,
        ] {
            assert!(message.contains(expected), "{message}");
        }
        apply_set(&observers(), &build, &conn, expanded, &mut Vec::new()).unwrap();
        validate_foreign_keys(&conn).unwrap();
    }

    #[test]
    fn a_breaking_rewrite_still_refuses_after_an_additive_migration() {
        let (_dir, conn) = current_store();
        let build = build();
        let rewrite = Migration {
            version: "rewrite_receipts",
            sql: crate::test_fixture::BREAKING_REWRITE,
            merged: true,
        };
        let additive = Migration {
            version: "add_colour",
            sql: "ALTER TABLE waves ADD COLUMN colour TEXT;",
            merged: true,
        };
        let set: Vec<_> = MIGRATIONS
            .iter()
            .copied()
            .chain([rewrite, additive])
            .collect();
        apply_set(&observers(), &build, &conn, &set, &mut Vec::new()).unwrap();
        assert_eq!(
            recorded_floor(&conn, rewrite.version),
            Some(rewrite.version())
        );
        assert_eq!(recorded_floor(&conn, additive.version), None);
        for err in [
            validate_sqlite_schema(&build, &conn).unwrap_err(),
            validate_sqlite(&build, &conn).unwrap_err(),
            latest_version_sqlite(&build, &conn).unwrap_err(),
            requires_migration_sqlite(&build, &conn).unwrap_err(),
            super::pending_install_migrations(&build, &conn).unwrap_err(),
            apply_sqlite(&conn).unwrap_err(),
        ] {
            let message = err.to_string();
            for expected in [
                rewrite.version,
                additive.version,
                "last migrated by lf storage-fixture",
                "Keep loopflow.db",
                "lf install",
            ] {
                assert!(message.contains(expected), "{message}");
            }
        }
    }

    #[test]
    fn server_request_stops_preserve_unknown_historical_attribution() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, "server_request_stops");
        conn.execute_batch(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/migrations/request_stops_released.sql"
        )))
        .unwrap();
        apply_pending_migrations(&observers(), &build(), &conn);
        let stop: (i64, Option<String>, Option<String>) = conn.query_row(
            "SELECT ship_stopped_at,ship_stopped_lf_process_id,ship_stopped_person FROM tasks WHERE id='task_00000000000040008000000000000001'",
            [], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?)),
        ).unwrap();
        assert_eq!(stop, (25, None, None));
    }

    #[test]
    fn task_workspace_teardown_upgrade_keeps_explicit_closes_and_rejudges_automatic_closes() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, "task_workspace_teardown");
        conn.execute_batch(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/migrations/task_workspace_teardown_released.sql"
        )))
        .unwrap();
        apply_pending_migrations(&observers(), &build(), &conn);
        let mut query = conn
            .prepare(
                "SELECT id,close_requested FROM desktop_shells WHERE owner IS NOT NULL ORDER BY id",
            )
            .unwrap();
        let requests = query
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(
            requests,
            vec![("automatic".into(), 0), ("explicit".into(), 1)]
        );
        let closed: bool = conn
            .query_row(
                "SELECT jobs_settled FROM desktop_shells WHERE id='unstarted'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(closed);
        validate_foreign_keys(&conn).unwrap();
    }

    #[test]
    fn task_workspace_upgrade_preserves_checkout_and_adds_retry_queue() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, "task_workspace_lifetimes");
        conn.execute_batch(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/migrations/task_workspace_released.sql"
        )))
        .unwrap();
        apply_pending_migrations(&observers(), &build(), &conn);
        apply_pending_migrations(&observers(), &build(), &conn);
        let checkout: String = conn
            .query_row(
                "SELECT worktree FROM tasks WHERE id='task_workspace'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(checkout, "/repo.task");
        conn.execute("INSERT INTO desktop_shells(id,task_id,checkout,created_at) VALUES('shell','task_workspace','/repo.task',100)", []).unwrap();
        let shell: (String, Option<String>, bool) = conn
            .query_row(
                "SELECT checkout,owner,jobs_settled FROM desktop_shells WHERE id='shell'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(shell, ("/repo.task".into(), None, false));
        assert!(!conn.table_exists(None, "task_shells").unwrap());

        conn.execute("INSERT INTO task_retirements(task_id,completion,checkout,branch,due_at,phase) SELECT id,planning_completed_at,worktree,branch,900,'waiting' FROM tasks WHERE id='task_workspace'", []).unwrap();
        let retry: (Option<i64>, i64) = conn
            .query_row("SELECT retry_at,failures FROM task_retirements", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(retry, (None, 0));
        conn.execute(
            "UPDATE tasks SET planning_state='started' WHERE id='task_workspace'",
            [],
        )
        .unwrap();
        let remaining: i64 = conn
            .query_row("SELECT count(*) FROM task_retirements", [], |r| r.get(0))
            .unwrap();
        assert_eq!(remaining, 0);
        validate_foreign_keys(&conn).unwrap();
    }

    #[test]
    fn ownership_log_records_released_evidence_without_inventing_owners() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, "task_ownership");
        conn.execute_batch(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/migrations/ownership_log_released.sql"
        )))
        .unwrap();
        super::_migration_transaction(&conn, |conn, _| {
            conn.execute_batch(&migration_section_sql("task_ownership"))?;
            validate_foreign_keys(conn)
        })
        .unwrap();
        type Entry = (String, String, Option<String>, Option<String>, i64);
        let entries: Vec<Entry> = conn
            .prepare(
                "SELECT task_id,kind,person,machine_id,at FROM task_ownership ORDER BY task_id",
            )
            .unwrap()
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let recorded = |task: &str, machine: Option<&str>, at| {
            (
                task.to_string(),
                "recorded".to_string(),
                None,
                machine.map(str::to_string),
                at,
            )
        };
        assert_eq!(
            entries,
            vec![
                recorded("task_admitted", Some("home_admitted"), 12),
                recorded("task_checkout", Some("home_checkout"), 11),
                recorded("task_started", None, 20),
            ]
        );
        for table in ["task_admissions", "work_placements"] {
            assert!(conn.prepare(&format!("SELECT * FROM {table}")).is_err());
        }
        let retired: i64 = conn
            .query_row(
                "SELECT count(*) FROM pragma_table_info('tasks') WHERE name IN ('started_at','admission_authority')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(retired, 0);
        // The Machine registry is the person's: a label survives, a checkout does not.
        let label: String = conn
            .query_row(
                "SELECT label FROM machines WHERE id='home_labeled'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(label, "mini");
        assert!(conn.prepare("SELECT repo FROM machines").is_err());
        let journal: Vec<String> = conn
            .prepare("SELECT id FROM planning_peer_changes ORDER BY id")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(journal, vec!["kept-1".to_string()]);
        assert!(conn
            .execute("UPDATE task_ownership SET person='Jack'", [])
            .is_err());
        assert!(conn.execute("DELETE FROM task_ownership", []).is_err());
        conn.execute("UPDATE task_ownership SET ordered_at=ordered_at", [])
            .unwrap_err();
    }

    #[test]
    fn optional_task_ancestry_preserves_released_work_and_current_defaults() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, "optional_task_ancestry");
        conn.execute_batch(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/migrations/optional_task_ancestry.sql"
        )))
        .unwrap();
        super::_migration_transaction(&conn, |conn, _| {
            conn.execute_batch(&migration_section_sql("optional_task_ancestry"))?;
            validate_foreign_keys(conn)
        })
        .unwrap();
        let task: (String, String, String, String) = conn.query_row(
            "SELECT repository_id,project_id,worktree,branch FROM tasks WHERE id='task_retained'", [],
            |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?))).unwrap();
        assert_eq!(
            task,
            (
                "repo_retained".into(),
                "proj_current".into(),
                "/retained/task".into(),
                "branch".into()
            )
        );
        let defaults: Vec<(String, Option<String>)> = conn
            .prepare("SELECT id,workflow FROM waves ORDER BY id")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            defaults,
            vec![
                ("wave-retained".into(), Some("code".into())),
                ("wave-unselected".into(), None)
            ]
        );
        let receipt: (String, bool, String) = conn
            .query_row(
                "SELECT repository_id,export_attempted,export_json FROM task_creation_intents",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            receipt,
            (
                "repo_retained".into(),
                true,
                r#"{"id":"reserved-issue"}"#.into()
            )
        );
        conn.execute(
            "UPDATE tasks SET project_id=NULL WHERE id='task_retained'",
            [],
        )
        .unwrap();
        let current: Option<String> = conn
            .query_row("SELECT wave_id FROM agent_sessions", [], |row| row.get(0))
            .unwrap();
        assert_eq!(current, None);
        let capture: String = conn
            .query_row("SELECT wave_id FROM session_events", [], |row| row.get(0))
            .unwrap();
        assert_eq!(capture, "wave-retained");
        let position: String = conn
            .query_row("SELECT node FROM task_workflows", [], |row| row.get(0))
            .unwrap();
        assert_eq!(position, "review");
        assert!(!conn
            .prepare("PRAGMA foreign_key_check")
            .unwrap()
            .exists([])
            .unwrap());
    }

    #[test]
    fn paused_migration_keeps_existing_tasks_unpaused_and_retains_work() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, "task_paused");
        conn.execute_batch("INSERT INTO waves(id,name,repo,created_at) VALUES('w','product','/repo',1);
            INSERT INTO projects(id,wave_id,created_at) VALUES('p','w',1);
            INSERT INTO tasks(id,project_id,issue_identifier,issue_title,worktree,created_at) VALUES('t','p','PROOF-1','Retained','/repo/task',1);").unwrap();
        conn.execute_batch(&migration_section_sql("task_paused"))
            .unwrap();
        let task: (bool, String, String) = conn
            .query_row(
                "SELECT paused,issue_title,worktree FROM tasks WHERE id='t'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(task, (false, "Retained".into(), "/repo/task".into()));
    }

    #[test]
    fn task_flow_observations_removes_scheduling_and_worker_control_and_preserves_history() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, "task_flow_observations");
        conn.execute_batch(r#"
            INSERT INTO execs(id,trace_id,started_at,outcome) VALUES('old-exec','trace',1,'interrupted');
            INSERT INTO waves(id,name,repo,created_at) VALUES('w','product','/repo',1);
            INSERT INTO projects(id,wave_id,external_project_id,created_at,flow) VALUES('p','w','linear-p',1,'custom');
            INSERT INTO pm_projects(repo,provider,id,observed_at,body)
            VALUES('/repo','linear','linear-p',1,'{"id":"linear-p","flow":"custom"}');
            INSERT INTO tasks(id,project_id,external_issue_id,issue_identifier,created_at,worktree,
              automation_enabled,automation_exec_id,automation_retry_key,automation_retries,
              automation_checked_at,automation_detail)
            VALUES('t','p','linear-t','LOO-1',1,'/repo/task',0,'old-exec','old-position',3,20,'stopped');
            INSERT INTO task_events(task_id,kind_json,created_at) VALUES('t','{"kind":"started"}',17);
            INSERT INTO agent_sessions(id,title,title_source,created_at,ready_summary,completed_at,input_published,cwd,kind,task_id,wave_id)
            VALUES('review','Review','human',3,'Retained exact feedback',NULL,0,'/repo/task','flow_review','t','w'),
                  ('closed','Closed','human',4,'Historical result',7,0,'/repo/task','flow_review','t','w');
            INSERT INTO flow_sessions(id,task_id,wave_id,invocation_json,step_index,iteration,position_version,worker_generation,claim_json,updated_at,state,pending_session_id)
            VALUES('legacy-flow','t','w','{"id":"legacy-flow","flow":"feature"}',2,3,4,7,'{"generation":7}',5,'current','review');
            UPDATE tasks SET current_invocation_id='legacy-flow' WHERE id='t';
            UPDATE agent_sessions SET flow_session_id='legacy-flow' WHERE id='review';
            INSERT INTO flow_events(flow_id,version,node,iterations,kind,observed_at,payload)
            VALUES('legacy-flow',4,2,'[]','operation_started',5,'{"command":"pr publish"}');
            INSERT INTO tasks(id,project_id,external_issue_id,issue_identifier,created_at,worktree)
            VALUES('flow-only','p','linear-f','LOO-2',1,'/repo/flow-only');
            INSERT INTO flow_sessions(id,task_id,wave_id,invocation_json,step_index,iteration,position_version,worker_generation,updated_at,state)
            VALUES('only','flow-only','w','{"id":"only","flow":"code"}',0,0,1,0,9,'current');
            INSERT INTO tasks(id,project_id,external_issue_id,issue_identifier,created_at,updated_at,worktree,work_state,work_terminal_at)
            VALUES('finished','p','linear-d','LOO-3',1,30,'/repo/finished','done',25),
                  ('dropped','p','linear-a','LOO-4',1,30,'/repo/dropped','abandoned',26);
        "#).unwrap();
        conn.execute_batch(&migration_section_sql("task_flow_observations"))
            .unwrap();
        // A Task's state is now its Workflow position. A done Task stands at
        // the end of a workflow with nothing between, placed by a move no
        // process made; abandoned keeps its own mark; the rest have no
        // Workflow until they next run.
        let states: Vec<(String, String)> = conn
            .prepare(&format!(
                "SELECT t.id,{} FROM tasks t ORDER BY t.id",
                "CASE WHEN t.abandoned_at IS NOT NULL THEN 'abandoned' WHEN EXISTS(SELECT 1 FROM task_workflows w WHERE w.task_id=t.id AND w.node='end') THEN 'done' ELSE 'not_ready' END"
            ))
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            states,
            [
                ("dropped", "abandoned"),
                ("finished", "done"),
                ("flow-only", "not_ready"),
                ("t", "not_ready")
            ]
            .map(|(id, state)| (id.to_string(), state.to_string()))
        );
        let placed: (String, i64, Option<String>, i64, i64) = conn
            .query_row(
                "SELECT w.graph,w.updated_at,m.exec_id,m.at,t.abandoned_at IS NULL
                 FROM task_workflows w JOIN task_workflow_moves m ON m.task_id=w.task_id
                 JOIN tasks t ON t.id=w.task_id WHERE w.task_id='finished'",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .unwrap();
        // That release's Workflow shape; `ship_it` later empties it to a graph.
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&placed.0).unwrap(),
            serde_json::json!({"name":"unplanned","nodes":[],"edges":[{"from":"start","to":"end","flow":null}]})
        );
        assert_eq!((placed.1, placed.2, placed.3, placed.4), (25, None, 25, 1));
        assert_eq!(
            conn.query_row(
                "SELECT abandoned_at FROM tasks WHERE id='dropped'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            26
        );
        assert_eq!(
            conn.query_row(
                "SELECT count(*) FROM pragma_table_info('tasks') WHERE name IN ('work_state','work_terminal_at')",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
        let feedback: (String, Option<i64>) = conn
            .query_row(
                "SELECT json_extract(e.payload,'$.summary'),s.completed_at FROM agent_sessions s
             JOIN session_events e ON e.session_id=s.id AND e.receipt_key='legacy_review_feedback'
             WHERE s.id='review'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(feedback, ("Retained exact feedback".into(), None));
        let boundary: (String, i64, Option<i64>) = conn.query_row(
            "SELECT json_extract(e.payload,'$.flow_id'),json_extract(e.payload,'$.pending'),s.completed_at FROM agent_sessions s JOIN session_events e ON e.session_id=s.id AND e.receipt_key='legacy_flow_review' WHERE s.id='review'",
            [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        ).unwrap();
        assert_eq!(boundary, ("legacy-flow".into(), 1, None));
        // The saved Flow's name, state and last position stay on the
        // conversation it opened; nothing else of the Flow record remains.
        let history: (String, String, i64, i64) = conn.query_row(
            "SELECT json_extract(e.payload,'$.flow'),json_extract(e.payload,'$.state'),
                json_extract(e.payload,'$.step_index'),json_extract(e.payload,'$.iteration')
             FROM session_events e WHERE e.session_id='review' AND e.receipt_key='legacy_flow:legacy-flow'",
            [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        ).unwrap();
        assert_eq!(history, ("feature".into(), "current".into(), 2, 3));
        let control: i64 = conn.query_row(
            "SELECT (SELECT count(*) FROM pragma_table_info('tasks') WHERE name='current_invocation_id')
                + (SELECT count(*) FROM pragma_table_info('agent_sessions') WHERE name='flow_session_id')
                + (SELECT count(*) FROM sqlite_master WHERE name IN ('flow_sessions','flow_events')
                    OR sql LIKE '%flow_sessions%' OR sql LIKE '%flow_events%')",
            [], |row| row.get(0),
        ).unwrap();
        assert_eq!(control, 0);
        // A Project's stored name for its Tasks' workflow keeps its value.
        let workflow: (String, String, Option<String>) = conn
            .query_row(
                "SELECT p.workflow,json_extract(m.body,'$.workflow'),json_extract(m.body,'$.flow')
                 FROM projects p JOIN pm_projects m ON m.id=p.external_project_id",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(workflow, ("custom".into(), "custom".into(), None));
        // No saved Flow becomes a Flow exec: the Flow process record starts empty.
        let flows: i64 = conn
            .query_row(
                "SELECT (SELECT count(*) FROM flow_execs)+(SELECT count(*) FROM flow_exec_steps)",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(flows, 0);
        // A conversation still cannot leave its Task, and Started is still set once.
        assert!(conn
            .execute(
                "UPDATE agent_sessions SET task_id=NULL WHERE id='review'",
                []
            )
            .is_err());
        assert_eq!(
            conn.query_row(
                "SELECT started_at FROM tasks WHERE id='flow-only'",
                [],
                |row| row.get::<_, Option<i64>>(0)
            )
            .unwrap(),
            Some(9),
            "a Task whose only start evidence was its Flow row keeps it"
        );
        assert_eq!(
            conn.query_row(
                "SELECT completed_at FROM agent_sessions WHERE id='closed'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            7
        );
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM pragma_table_info('agent_sessions') WHERE name='ready_summary'", [], |row| row.get::<_, i64>(0)).unwrap(), 0);
        let retained: (String, bool, String) = conn.query_row(
            "SELECT worktree,automation_enabled,kind_json FROM tasks JOIN task_events ON tasks.id=task_events.task_id WHERE tasks.id='t'",
            [], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?)),
        ).unwrap();
        assert_eq!(
            retained,
            ("/repo/task".into(), false, r#"{"kind":"started"}"#.into())
        );
        let retired: i64 = conn.query_row(
            "SELECT count(*) FROM pragma_table_info('tasks') WHERE name IN ('automation_exec_id','automation_retry_key','automation_retries','automation_checked_at','automation_detail')",
            [], |row| row.get(0),
        ).unwrap();
        assert_eq!(
            conn.query_row("SELECT outcome FROM execs WHERE id='old-exec'", [], |row| {
                row.get::<_, String>(0)
            })
            .unwrap(),
            "interrupted"
        );
        assert_eq!(retired, 0);
    }

    #[test]
    fn task_issue_identities_migration_preserves_confirmation_and_planning() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, "task_issue_identities");
        conn.execute_batch(
            r#"INSERT INTO waves(id,name,repo,created_at) VALUES('wave_history','history','/repo',100);
             INSERT INTO task_deletions(wave_id,issue_id,identifier,confirmed_at)
               VALUES('wave_history','deleted','FIX-1',150);
             INSERT INTO pm_snapshots(wave_id,provider,initiative,synced_at,payload)
               VALUES('wave_history','linear','initiative',200,'{"items":[{"id":"observed"}]}');
             INSERT INTO wave_chapters(wave_id,chapter_id,project_id,current,receipt)
               VALUES('wave_history','old','linear-project',1,'{"tasks":[{"applied":true}]}');"#,
        ).unwrap();
        conn.execute_batch(&migration_section_sql("task_issue_identities"))
            .unwrap();
        assert_eq!(
            conn.query_row("SELECT COUNT(*) FROM task_issue_identities", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap(),
            0
        );
        assert_eq!(
            conn.query_row(
                "SELECT issue_id,identifier,confirmed_at FROM task_deletions",
                [],
                |row| Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?
                ))
            )
            .unwrap(),
            ("deleted".into(), "FIX-1".into(), 150)
        );
        assert_eq!(
            conn.query_row("SELECT payload FROM pm_snapshots", [], |row| row
                .get::<_, String>(0))
                .unwrap(),
            r#"{"items":[{"id":"observed"}]}"#
        );
        assert_eq!(
            conn.query_row("SELECT receipt FROM wave_chapters", [], |row| row
                .get::<_, String>(0))
                .unwrap(),
            r#"{"tasks":[{"applied":true}]}"#
        );
    }

    #[test]
    fn task_deletions_migration_preserves_terminal_history_without_inventing_confirmation() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, "task_deletions");
        conn.execute_batch(
            r#"INSERT INTO waves(id,name,repo,created_at) VALUES('wave_history','history','/repo',100);
             INSERT INTO projects(id,wave_id,external_project_id,created_at,updated_at)
               VALUES('project_history','wave_history','linear-project',100,200);
             INSERT INTO tasks(id,project_id,external_issue_id,issue_identifier,created_at,updated_at,work_state,work_terminal_at)
               VALUES('task_old','project_history','old-issue','FIX-1',100,200,'abandoned',150),
                     ('task_done','project_history','done-issue','FIX-2',100,200,'done',160);
             INSERT INTO pm_snapshots(wave_id,provider,initiative,synced_at,payload)
               VALUES('wave_history','linear','initiative',200,'{"items":[{"id":"old-issue"}]}');
             INSERT INTO wave_chapters(wave_id,chapter_id,project_id,current,receipt)
               VALUES('wave_history','old','linear-project',1,'{"tasks":[{"applied":true}]}');"#
        ).unwrap();
        conn.execute_batch(&migration_section_sql("task_deletions"))
            .unwrap();
        let rows = conn
            .prepare("SELECT id,work_state,work_terminal_at,updated_at FROM tasks ORDER BY id")
            .unwrap()
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                ))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            rows,
            vec![
                ("task_done".into(), "done".into(), 160, 200),
                ("task_old".into(), "abandoned".into(), 150, 200)
            ]
        );
        assert_eq!(
            conn.query_row("SELECT COUNT(*) FROM task_deletions", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
        assert_eq!(
            conn.query_row("SELECT payload FROM pm_snapshots", [], |row| row
                .get::<_, String>(0))
                .unwrap(),
            r#"{"items":[{"id":"old-issue"}]}"#
        );
        assert_eq!(
            conn.query_row("SELECT receipt FROM wave_chapters", [], |row| row
                .get::<_, String>(0))
                .unwrap(),
            r#"{"tasks":[{"applied":true}]}"#
        );
    }

    #[test]
    fn machine_connections_preserve_released_records() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        apply_before_migration(&observers(), &build(), &conn, "rename_home_to_machine");
        conn.execute_batch("INSERT INTO homes (id, route, created_at, observed_at)
            VALUES ('home_11111111111111111111111111111111', 'ssh://jack@mini', 9, 10);
            INSERT INTO waves (id, name, repo, created_at) VALUES ('machine-wave', 'machine', '/repo', 7);
            INSERT INTO work_placements (wave_id, home_id, placed_at)
            VALUES ('machine-wave', 'home_11111111111111111111111111111111', 8);").unwrap();
        conn.execute_batch(&migration_section_sql("rename_home_to_machine"))
            .unwrap();
        conn.execute_batch(&migration_section_sql("machine_connections"))
            .unwrap();
        let row: (String, i64, i64, Option<String>, Option<String>, i64) = conn.query_row(
            "SELECT m.route, m.created_at, m.observed_at, m.label, m.repo, p.placed_at
             FROM machines m JOIN work_placements p ON p.machine_id=m.id WHERE p.wave_id='machine-wave'",
            [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?))).unwrap();
        assert_eq!(row, ("ssh://jack@mini".into(), 9, 10, None, None, 8));
        validate_foreign_keys(&conn).unwrap();
    }

    #[test]
    fn machine_rename_preserves_released_identity_and_placement() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        apply_before_migration(&observers(), &build(), &conn, "rename_home_to_machine");
        let id: String = conn
            .query_row("SELECT id FROM homes WHERE route='local'", [], |row| {
                row.get(0)
            })
            .unwrap();
        conn.execute_batch(
            "INSERT INTO waves (id, name, repo, created_at)
            VALUES ('rename-wave', 'rename', '/repo', 7);
            INSERT INTO work_placements (wave_id, home_id, placed_at)
            SELECT 'rename-wave', id, 8 FROM homes WHERE route='local';
            INSERT INTO homes (id, route, created_at, observed_at)
            VALUES ('home_00000000000000000000000000000001', 'ssh://jack@mini', 9, 10);",
        )
        .unwrap();
        conn.execute_batch(&migration_section_sql("rename_home_to_machine"))
            .unwrap();
        let retained: (String, i64) = conn
            .query_row(
                "SELECT machine_id, placed_at FROM work_placements WHERE wave_id='rename-wave'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(retained, (id.clone(), 8));
        assert!(loopflow_model::durable::MachineId::parse(&id).is_ok());
        let remote: (String, i64, i64) = conn.query_row(
            "SELECT route, created_at, observed_at FROM machines WHERE id='home_00000000000000000000000000000001'",
            [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))).unwrap();
        assert_eq!(remote, ("ssh://jack@mini".into(), 9, 10));
        assert!(conn.prepare("SELECT * FROM homes").is_err());
        assert!(conn
            .execute("UPDATE work_placements SET machine_id='missing'", [])
            .is_err());
        validate_foreign_keys(&conn).unwrap();
    }

    #[test]
    fn landing_timeout_removal_preserves_intent_and_recovers_synthetic_blocks() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        apply_before_migration(&observers(), &build(), &conn, "remove_landing_timeouts");
        conn.execute_batch(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/migrations/landing_timeouts.sql"
        )))
        .unwrap();
        conn.execute_batch(&migration_section_sql("remove_landing_timeouts"))
            .unwrap();
        let state: (String, String, String, Option<String>) = conn.query_row(
            "SELECT state,requested_head_sha,observed_head_sha,blocked_reason FROM pr_landings WHERE id='slow'",
            [], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?)),
        ).unwrap();
        assert_eq!(
            state,
            (
                "watching".into(),
                "requested".into(),
                "observed".into(),
                None
            )
        );
        let blocker: String = conn
            .query_row(
                "SELECT blocked_reason FROM pr_landings WHERE id='blocked'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(blocker, "credential revoked");
        let columns: Vec<String> = conn
            .prepare("SELECT name FROM pragma_table_info('pr_landings')")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(!columns.iter().any(|name| name.starts_with("ci_")));
        validate_foreign_keys(&conn).unwrap();
    }

    #[test]
    fn landing_repair_counter_removal_preserves_supervision() {
        let conn = open();
        let name = "remove_landing_repair_counter";
        apply_before_migration(&observers(), &build(), &conn, name);
        conn.execute_batch(
            "INSERT INTO pr_landings (
                id, repo, pr_number, worktree, branch, requested_head_sha,
                observed_head_sha, state, generation, supervisor_placement,
                supervisor_process_id, supervisor_heartbeat_at, repair_count,
                blocked_reason, created_at, updated_at
             ) VALUES (
                'landing_history', 'owner/repo', 42, '/tmp/landing', 'repair',
                'failed', 'repaired', 'blocked', 7, 'local', 123, 30, 4,
                'credential revoked', 10, 40
             );",
        )
        .unwrap();
        let retained = columns(&conn, "pr_landings")
            .into_iter()
            .filter(|column| column != "repair_count")
            .collect::<Vec<_>>();
        let read_landing = || {
            conn.query_row(
                &format!("SELECT {} FROM pr_landings", retained.join(",")),
                [],
                |row| {
                    (0..retained.len())
                        .map(|index| row.get::<_, rusqlite::types::Value>(index))
                        .collect::<rusqlite::Result<Vec<_>>>()
                },
            )
            .unwrap()
        };
        let before = read_landing();

        conn.execute_batch(&migration_section_sql(name)).unwrap();

        assert_eq!(read_landing(), before);
        assert!(!columns(&conn, "pr_landings").contains(&"repair_count".to_string()));
        validate_foreign_keys(&conn).unwrap();
    }

    #[test]
    fn stable_work_draft_keeps_definitions_and_clears_execution_state() {
        let conn = open();
        conn.execute_batch("PRAGMA foreign_keys = ON").unwrap();
        apply_before_migration(&observers(), &build(), &conn, "stable_work_state");
        if !columns(&conn, "tasks").contains(&"work_state".to_string()) {
            conn.execute_batch(&migration_section_sql("opaque_steer_run_provenance"))
                .unwrap();
        }
        conn.execute(
            "INSERT INTO waves (id, name, repo, created_at, parent_wave_id)
             VALUES ('wave_keep', 'keep', '/repo', 1700000000, NULL)",
            [],
        )
        .unwrap();

        conn.execute_batch(&migration_section_sql("stable_work_state"))
            .unwrap();

        let state: (String, Option<i64>) = conn
            .query_row(
                "SELECT work_state, work_terminal_at FROM waves WHERE id='wave_keep'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(state, ("ready".to_string(), None));
        for table in [
            "waits",
            "work_truth",
            "epoch_revisions",
            "work_flow_positions",
        ] {
            let exists: bool = conn
                .query_row(
                    "SELECT EXISTS(
                        SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1
                     )",
                    [table],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(!exists, "{table} must be deleted");
        }
        for table in ["steers", "tool_responses", "ask_exchanges"] {
            let rows: i64 = conn
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(rows, 0, "{table} must start empty");
        }
    }

    #[test]
    fn obsolete_sql_lifecycle_draft_preserves_only_the_outer_exec_ledger() {
        let conn = open();
        conn.execute_batch("PRAGMA foreign_keys = OFF").unwrap();
        apply_before_migration(&observers(), &build(), &conn, "obsolete_sql_lifecycle");
        if !columns(&conn, "tasks").contains(&"work_state".to_string()) {
            for draft in ["opaque_steer_run_provenance", "stable_work_state"] {
                conn.execute_batch(&migration_section_sql(draft)).unwrap();
            }
        }
        conn.execute(
            "INSERT INTO run_events (run_id, process_id, seq, ts, node, event)
             VALUES ('trace-keep', 'exec-keep', 0, 1, 'run', 'started')",
            [],
        )
        .unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON").unwrap();
        conn.execute_batch(&migration_section_sql("obsolete_sql_lifecycle"))
            .unwrap();

        validate_foreign_keys(&conn).unwrap();
        for table in [
            "runs",
            "epochs",
            "run_liveness",
            "home_upgrade_work",
            "home_upgrades",
            "home_runtime_generations",
            "agent_invocations",
            "agent_turns",
            "turn_usage_samples",
            "context_assets",
            "context_decisions",
            "done_proposals",
            "sends",
            "performance_evidence_authority",
        ] {
            let exists = conn
                .query_row(
                    "SELECT EXISTS(
                        SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1
                     )",
                    [table],
                    |row| row.get::<_, bool>(0),
                )
                .unwrap();
            assert!(!exists, "{table} must be deleted");
        }
        assert!(!columns(&conn, "project_events").contains(&"run_id".to_string()));
        assert_eq!(
            conn.query_row("SELECT COUNT(*) FROM run_events", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap(),
            1
        );
    }

    #[test]
    fn task_lifecycle_outcome_is_removed_from_the_persisted_model() {
        let conn = open();
        apply_before_migration(
            &observers(),
            &build(),
            &conn,
            REMOVE_TASK_LIFECYCLE_OUTCOME_NAME,
        );
        assert!(columns(&conn, "tasks")
            .iter()
            .any(|column| column == "lifecycle_outcome"));

        conn.execute_batch(&migration_section_sql(REMOVE_TASK_LIFECYCLE_OUTCOME_NAME))
            .unwrap();

        assert!(!columns(&conn, "tasks")
            .iter()
            .any(|column| column == "lifecycle_outcome"));
        for column in ["pr_title", "pr_body", "pr_copy_head_sha"] {
            assert!(columns(&conn, "task_prs").iter().any(|name| name == column));
        }
    }

    #[test]
    fn run_identity_removes_secret_columns_and_preserves_run_invariants() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, RUN_IDENTITY_NAME);
        conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
        conn.execute_batch(&migration_section_sql(RUN_IDENTITY_NAME))
            .unwrap();
        validate_foreign_keys(&conn).unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();

        let run_columns = columns(&conn, "runs");
        assert!(!run_columns.contains(&"lease_hash".to_string()));
        assert!(!run_columns.contains(&"lease_generation".to_string()));
        for object in [
            "idx_runs_one_active_epoch",
            "idx_runs_runtime_generation",
            "runs_execution_shape_insert",
            "runs_execution_shape_update",
            "runs_preserve_first_material",
        ] {
            assert!(conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name=?1)",
                    [object],
                    |row| row.get::<_, bool>(0),
                )
                .unwrap());
        }
        for removed in ["idx_runs_lease_hash", "idx_runs_source_generation"] {
            assert!(!conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name=?1)",
                    [removed],
                    |row| row.get::<_, bool>(0),
                )
                .unwrap());
        }
    }

    #[test]
    fn turn_usage_samples_move_provider_receipts_out_of_turn_lifecycle() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, TURN_USAGE_SAMPLES_NAME);
        conn.execute_batch(
            "INSERT INTO agent_invocations (
                id, run_id, process_id, started_at, ended_at, repo, worktree,
                provider, model, surface, capture_status, outcome, artifact_dir,
                conversation_path, conversation_event_count, conversation_bytes
             ) VALUES (
                'invocation-measured', 'run-measured', 'process-measured', 90, 110,
                '/repo', '/repo', 'codex', 'gpt-5', 'headless', 'complete',
                'completed', 'artifact', 'conversation.jsonl', 2, 100
             );
             INSERT INTO agent_turns (
                id, invocation_id, ordinal, started_at, ended_at, status, input_op,
                context_coverage, tokenizer, task_prompt_path, system_tokens,
                task_tokens, supplied_context_tokens, provider_input_tokens,
                provider_total_input_tokens, peak_input_tokens, context_window_tokens,
                provider_output_tokens, reasoning_tokens, cache_read_tokens,
                cache_write_tokens, cost_usd, context_gather_ms, context_render_ms,
                context_persist_ms, root_output
             ) VALUES (
                'turn-measured', 'invocation-measured', 1, 100, 110, 'completed',
                'initial', 'assembled', 'provider', 'task.md', 11, 12, 13,
                101, 401, 390, 1000000, 202, 88, 303, 17, 1.25, 2, 3, 4,
                'done'
             );
             INSERT INTO agent_turns (
                id, invocation_id, ordinal, started_at, ended_at, status, input_op,
                context_coverage, tokenizer, task_prompt_path, system_tokens,
                task_tokens, supplied_context_tokens, context_gather_ms,
                context_render_ms, context_persist_ms
             ) VALUES (
                'turn-unmeasured', 'invocation-measured', 2, 111, 112, 'completed',
                'message', 'unknown', 'provider', 'task.md', 0, 0, 0, 0, 0, 0
             );
             INSERT INTO context_assets (
                turn_id, position, channel, kind, scope, label, source_path,
                included_by, content_sha256, byte_start, byte_end, bytes,
                isolated_tokens, attributed_tokens
             ) VALUES (
                'turn-measured', 0, 'task', 'repo_instructions', 'repo',
                'AGENTS.md', 'AGENTS.md', 'test', 'hash', 0, 12, 12, 3, 3
             );",
        )
        .unwrap();

        conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
        conn.execute_batch(&migration_section_sql(TURN_USAGE_SAMPLES_NAME))
            .unwrap();
        validate_foreign_keys(&conn).unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();

        let turn_columns = columns(&conn, "agent_turns");
        for removed in [
            "provider_input_tokens",
            "provider_total_input_tokens",
            "peak_input_tokens",
            "context_window_tokens",
            "provider_output_tokens",
            "reasoning_tokens",
            "cache_read_tokens",
            "cache_write_tokens",
            "cost_usd",
        ] {
            assert!(!turn_columns.contains(&removed.to_string()));
        }
        assert_eq!(
            conn.query_row(
                "SELECT turn_id, observed_at, final_receipt, input_tokens,
                        total_input_tokens, peak_input_tokens, context_window_tokens,
                        output_tokens, reasoning_tokens, cache_read_tokens,
                        cache_write_tokens, model, cost_usd
                 FROM turn_usage_samples",
                [],
                |row| {
                    Ok((
                        (
                            row.get::<_, String>(0)?,
                            row.get::<_, i64>(1)?,
                            row.get::<_, bool>(2)?,
                            row.get::<_, i64>(3)?,
                            row.get::<_, i64>(4)?,
                            row.get::<_, i64>(5)?,
                            row.get::<_, i64>(6)?,
                        ),
                        (
                            row.get::<_, i64>(7)?,
                            row.get::<_, i64>(8)?,
                            row.get::<_, i64>(9)?,
                            row.get::<_, i64>(10)?,
                            row.get::<_, String>(11)?,
                            row.get::<_, f64>(12)?,
                        ),
                    ))
                },
            )
            .unwrap(),
            (
                (
                    "turn-measured".to_string(),
                    110,
                    true,
                    101,
                    401,
                    390,
                    1_000_000,
                ),
                (202, 88, 303, 17, "gpt-5".to_string(), 1.25),
            )
        );
        assert_eq!(
            conn.query_row("SELECT COUNT(*) FROM agent_turns", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            2
        );
        assert_eq!(
            conn.query_row(
                "SELECT root_output FROM agent_turns WHERE id='turn-measured'",
                [],
                |row| { row.get::<_, String>(0) }
            )
            .unwrap(),
            "done"
        );
        assert_eq!(
            conn.query_row(
                "SELECT turn_id, label, attributed_tokens FROM context_assets",
                [],
                |row| Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            )
            .unwrap(),
            ("turn-measured".to_string(), "AGENTS.md".to_string(), 3),
            "Turn-owned context evidence survives the table rebuild"
        );
    }

    #[test]
    fn repository_owned_waves_preserve_uuid_projection_and_allow_duplicate_slugs() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, REPOSITORY_OWNED_WAVES_NAME);
        conn.execute(
            "INSERT INTO waves (id, name, repo, created_at) VALUES ('wave-a', 'infrastructure', '/repo/a', 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO pm_snapshots (repo, wave, provider, initiative, synced_at, payload)
             VALUES ('/repo/a', 'infrastructure', 'linear', 'initiative-a', 2, '{}')",
            [],
        )
        .unwrap();
        conn.execute_batch(
            "INSERT INTO projects (id, wave_id, external_project_id, created_at)
             VALUES ('project-a', 'wave-a', 'linear-project-a', 3);
             INSERT INTO tasks (id, project_id, external_issue_id, issue_identifier, created_at)
             VALUES ('task-a', 'project-a', 'linear-task-a', 'LOO-127', 4);
             INSERT INTO epochs (
                 id, number, task_id, state, current_rev, created_at, terminal_at
             ) VALUES ('epoch-a', 1, 'task-a', 'done', 0, 5, 6);
             INSERT INTO runs (
                 id, epoch_id, home_id, state, trigger_json, source_kind,
                 source_id, created_at, ended_at
             ) VALUES (
                 'run-a', 'epoch-a', (SELECT id FROM homes LIMIT 1), 'ended',
                 '{\"kind\":\"migration\"}', 'task', 'task-a', 5, 6
             );
             INSERT INTO work_placements (task_id, home_id, placed_at)
             VALUES ('task-a', (SELECT id FROM homes LIMIT 1), 4);",
        )
        .unwrap();

        conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
        conn.execute_batch(&migration_section_sql(REPOSITORY_OWNED_WAVES_NAME))
            .unwrap();
        validate_foreign_keys(&conn).unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        conn.execute(
            "INSERT INTO waves (id, name, repo, created_at) VALUES ('wave-b', 'infrastructure', '/repo/b', 3)",
            [],
        )
        .unwrap();

        assert_eq!(
            conn.query_row(
                "SELECT wave_id || ':' || initiative FROM pm_snapshots",
                [],
                |row| row.get::<_, String>(0),
            )
            .unwrap(),
            "wave-a:initiative-a"
        );
        assert_eq!(
            conn.query_row(
                "SELECT COUNT(*) FROM waves WHERE name = 'infrastructure'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap(),
            2
        );
        assert_eq!(
            conn.query_row(
                "SELECT waves.id || ':' || projects.id || ':' || tasks.id || ':' || runs.id
                 FROM runs
                 JOIN epochs ON epochs.id = runs.epoch_id
                 JOIN tasks ON tasks.id = epochs.task_id
                 JOIN projects ON projects.id = tasks.project_id
                 JOIN waves ON waves.id = projects.wave_id
                 WHERE runs.id = 'run-a'",
                [],
                |row| row.get::<_, String>(0),
            )
            .unwrap(),
            "wave-a:project-a:task-a:run-a"
        );
        assert_eq!(
            conn.query_row(
                "SELECT COUNT(*) FROM work_placements WHERE task_id = 'task-a'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap(),
            1
        );
    }

    #[test]
    fn repository_owned_waves_abort_on_an_unmatched_pm_projection() {
        let mut conn = open();
        apply_before_migration(&observers(), &build(), &conn, REPOSITORY_OWNED_WAVES_NAME);
        conn.execute(
            "INSERT INTO waves (id, name, repo, created_at) VALUES ('wave-a', 'infrastructure', '/repo/a', 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO pm_snapshots (repo, wave, provider, initiative, synced_at, payload)
             VALUES ('/missing', 'infrastructure', 'linear', 'orphan', 2, '{}')",
            [],
        )
        .unwrap();

        let transaction = conn.transaction().unwrap();
        let error = transaction
            .execute_batch(&migration_section_sql(REPOSITORY_OWNED_WAVES_NAME))
            .unwrap_err();
        assert!(error.to_string().contains("NOT NULL"));
        transaction.rollback().unwrap();

        assert_eq!(columns(&conn, "pm_snapshots")[..2], ["repo", "wave"]);
        assert_eq!(
            conn.query_row("SELECT COUNT(*) FROM waves", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            1
        );
    }

    #[test]
    fn validation_does_not_apply_a_pending_tail() {
        let conn = open();
        let published = prefix_before("durable_input_spine");
        apply_set(&observers(), &build(), &conn, published, &mut Vec::new()).unwrap();

        validate_sqlite(&build(), &conn).unwrap();

        assert_eq!(
            latest_applied_version_sqlite(&conn).unwrap(),
            published.last().map(Migration::version),
            "validation advances nothing"
        );
        assert!(capture_status_accepts(&conn, "pruned"));
        // Bait for the withheld tail: the durable input migration creates the
        // stable Work tables. Their absence proves validation stayed read-only.
        assert!(
            conn.prepare("SELECT id FROM projects LIMIT 0").is_err(),
            "validation must not run the tail's schema change"
        );
    }

    /// The validation primitive underneath the shared-store gate recognizes a
    /// store one migration behind, names the exact pending head, and never
    /// advances the frontier the old reader still recognizes.
    #[test]
    fn validate_recognizes_a_shorter_frontier_and_names_the_pending_head() {
        let installed = &MIGRATIONS[..MIGRATIONS.len() - 1];
        let candidate = MIGRATIONS;

        let conn = open();
        conn.execute_batch("PRAGMA foreign_keys = ON").unwrap();
        // Bring the store to the frontier the installed binary shipped with.
        apply_set(&observers(), &build(), &conn, installed, &mut Vec::new()).unwrap();
        let installed_frontier = latest_applied_version_sqlite(&conn).unwrap().unwrap();
        assert_eq!(
            installed_frontier,
            installed
                .last()
                .expect("installed set has a head")
                .version()
        );

        // The candidate is ahead by one migration. `validate_sqlite` runs the
        // full (candidate) set the ordinary runtime trusts and must leave the
        // frontier untouched — no unpublished migration becomes durable — while
        // reporting the exact pending head the store open refuses on.
        assert_eq!(
            validate_sqlite(&build(), &conn).unwrap(),
            MIGRATIONS.last(),
            "the pending head the ordinary shared open refuses on"
        );
        assert_eq!(
            latest_applied_version_sqlite(&conn).unwrap().unwrap(),
            installed_frontier,
            "validation must not advance the shared frontier"
        );

        // The installed binary — whose set ends at the store's frontier — still
        // opens the store: it is exactly the recognized prefix, nothing pending.
        assert!(
            pending_migrations(
                &build(),
                &conn,
                &applied_versions(&conn).unwrap(),
                installed
            )
            .unwrap()
            .is_empty(),
            "the installed binary must keep reading the store the candidate left alone"
        );

        // Only the promotion boundary advances the frontier to the head.
        apply_set(&observers(), &build(), &conn, candidate, &mut Vec::new()).unwrap();
        assert_eq!(
            latest_applied_version_sqlite(&conn).unwrap().unwrap(),
            latest_known_version()
        );
    }

    /// Retire the pointer, keep the run: the rows are evidence of real work,
    /// only the parent id names nothing.
    #[test]
    fn the_lineage_boundary_migration_retires_ghost_parents_and_keeps_real_ones() {
        let conn = open();
        apply_set(
            &observers(),
            &build(),
            &conn,
            prefix_before("lineage_boundary"),
            &mut Vec::new(),
        )
        .unwrap();
        conn.execute_batch(
            "INSERT INTO run_events (run_id, process_id, parent_process_id, seq, ts, node, event)
             VALUES ('trace_a', 'proc_root',   NULL,         0, 100, 'run', 'started'),
                    ('trace_a', 'proc_child',  'proc_root',  0, 101, 'run', 'started'),
                    ('trace_b', 'proc_orphan', 'proc_ghost', 0, 102, 'run', 'started')",
        )
        .unwrap();

        apply_through(&conn, "lineage_boundary");

        let parents = |process: &str| -> Option<Option<String>> {
            conn.query_row(
                "SELECT parent_process_id FROM run_events WHERE process_id = ?1",
                [process],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()
            .unwrap()
        };
        assert_eq!(
            parents("proc_orphan"),
            Some(None),
            "a parent no row records is dropped, and the run itself stays"
        );
        assert_eq!(
            parents("proc_child"),
            Some(Some("proc_root".to_string())),
            "a parent the ledger holds is untouched"
        );
        assert_eq!(
            conn.query_row("SELECT COUNT(*) FROM run_events", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            3,
            "the migration retires pointers, never rows"
        );
        apply_sqlite(&conn).unwrap();
        assert!(!conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='run_events')",
                [],
                |row| row.get::<_, bool>(0),
            )
            .unwrap());
    }

    #[test]
    fn capture_pruned_migration_widens_the_enum_and_keeps_existing_launches() {
        // SQLite bakes CHECK into the table, so `pruned` arrives via a table
        // rebuild. The rebuild must carry every historical launch across —
        // those rows are the token and spend accounting we tombstone rather
        // than delete.
        let conn = open();
        conn.execute_batch("PRAGMA foreign_keys = ON").unwrap();
        apply_set(
            &observers(),
            &build(),
            &conn,
            prefix_before("capture_pruned_state"),
            &mut Vec::new(),
        )
        .unwrap();
        assert!(
            !capture_status_accepts(&conn, "pruned"),
            "pruned must not be a legal status before the migration"
        );
        conn.execute_batch(
            "INSERT INTO agent_launches (
                 id, run_id, process_id, started_at, ended_at, repo, worktree,
                 provider, surface, capture_status, outcome, artifact_dir,
                 conversation_path, conversation_event_count, conversation_bytes
             ) VALUES ('al_history', 'run_history', 'proc_history', 100, 200,
                 '/repo', '/repo', 'codex', 'headless', 'complete', 'completed',
                 'history/dir', 'history/conversation.jsonl', 7, 4096)",
        )
        .unwrap();

        apply_through(&conn, "capture_pruned_state");

        let (status, events, bytes) = conn
            .query_row(
                "SELECT capture_status, conversation_event_count, conversation_bytes
                 FROM agent_launches WHERE id = 'al_history'",
                [],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(status, "complete");
        assert_eq!((events, bytes), (7, 4096));
        assert!(capture_status_accepts(&conn, "pruned"));
        assert!(
            !capture_status_accepts(&conn, "invented"),
            "the rebuild must keep the enum closed, not drop the CHECK"
        );
        assert_eq!(
            conn.query_row("PRAGMA foreign_key_check", [], |row| row
                .get::<_, String>(0))
                .optional()
                .unwrap(),
            None
        );
    }

    #[test]
    fn capture_terminal_states_preserve_history_and_keep_the_enum_closed() {
        let conn = open();
        conn.execute_batch("PRAGMA foreign_keys = ON").unwrap();
        apply_set(
            &observers(),
            &build(),
            &conn,
            prefix_before("capture_terminal_states"),
            &mut Vec::new(),
        )
        .unwrap();
        assert!(!capture_status_accepts(&conn, "interrupted"));
        assert!(!capture_status_accepts(&conn, "lost"));

        for (position, status) in ["capturing", "complete", "partial", "prompt_only", "pruned"]
            .into_iter()
            .enumerate()
        {
            conn.execute(
                "INSERT INTO agent_launches (
                     id, run_id, process_id, started_at, ended_at, repo, worktree,
                     provider, surface, capture_status, incomplete_reason, outcome,
                     artifact_dir, conversation_path, conversation_event_count,
                     conversation_bytes
                 ) VALUES (?1, ?2, ?3, 100, 200, '/repo', '/repo', 'codex',
                     'headless', ?4, 'historical reason', ?5, ?6, ?7, 7, 4096)",
                rusqlite::params![
                    format!("history-{status}"),
                    format!("run-{position}"),
                    format!("process-{position}"),
                    status,
                    if status == "capturing" {
                        "running"
                    } else {
                        "completed"
                    },
                    format!("history-{status}/dir"),
                    format!("history-{status}/conversation.jsonl"),
                ],
            )
            .unwrap();
        }

        apply_through(&conn, "capture_terminal_states");

        let mut statuses = conn
            .prepare(
                "SELECT capture_status FROM agent_launches
                 WHERE id LIKE 'history-%' ORDER BY capture_status",
            )
            .unwrap()
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        statuses.sort();
        assert_eq!(
            statuses,
            vec!["capturing", "complete", "partial", "prompt_only", "pruned"]
        );
        for status in [
            "capturing",
            "complete",
            "partial",
            "prompt_only",
            "pruned",
            "interrupted",
            "lost",
        ] {
            assert!(capture_status_accepts(&conn, status), "{status}");
        }
        assert!(!capture_status_accepts(&conn, "invented"));
        validate_foreign_keys(&conn).unwrap();
    }

    #[test]
    fn capture_terminal_states_repairs_half_control_trace_receipts() {
        let conn = open();
        apply_set(
            &observers(),
            &build(),
            &conn,
            prefix_before("run_launch_attention"),
            &mut Vec::new(),
        )
        .unwrap();
        conn.execute_batch(
            "INSERT INTO agent_launches (
                 id, run_id, process_id, started_at, ended_at, repo, worktree,
                 provider, surface, capture_status, outcome, artifact_dir,
                 conversation_path, provider_session_id,
                 conversation_event_count, conversation_bytes
             ) VALUES ('legacy-trace', 'trace-run', 'trace-process', 100, 200,
                 '/repo', '/repo', 'codex', 'headless', 'complete', 'completed',
                 'trace/dir', 'trace/conversation.jsonl', 'provider-receipt', 7, 4096)",
        )
        .unwrap();

        apply_set(
            &observers(),
            &build(),
            &conn,
            prefix_before("capture_terminal_states"),
            &mut Vec::new(),
        )
        .unwrap();
        conn.execute_batch(
            "INSERT INTO agent_launches (
                 id, run_id, process_id, started_at, ended_at, repo, worktree,
                 provider, surface, capture_status, outcome, artifact_dir,
                 conversation_path, provider_session_id,
                 conversation_event_count, conversation_bytes, launch_state,
                 containment_kind, containment_id, resume_token
             ) VALUES ('control-shaped', 'control-run', 'control-process', 100, 200,
                 '/repo', '/repo', 'codex', 'headless', 'complete', 'completed',
                 'control/dir', 'control/conversation.jsonl', 'provider-receipt',
                 7, 4096, 'ended', 'process_group', 'control-process',
                 'explicit-resume')",
        )
        .unwrap();

        apply_through(&conn, "capture_terminal_states");

        let legacy_trace = conn
            .query_row(
                "SELECT product_run_id, home_id, containment_kind, containment_id,
                        resume_token
                 FROM agent_launches WHERE id = 'legacy-trace'",
                [],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, Option<String>>(4)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(legacy_trace, (None, None, None, None, None));
        assert_eq!(
            conn.query_row(
                "SELECT resume_token FROM agent_launches WHERE id = 'control-shaped'",
                [],
                |row| row.get::<_, String>(0),
            )
            .unwrap(),
            "explicit-resume"
        );
    }

    #[test]
    fn provenance_migration_records_checksums_and_the_applying_build() {
        let conn = open();
        let applying_build = super::MigrationBuild {
            provenance: "development",
            source_identity: "/different-checkout".into(),
            source_revision: "0123456789012345678901234567890123456789",
            version: "application build",
        };
        super::apply_sqlite(&applying_build, &conn, &observers()).unwrap();

        let old_checksum: Option<String> = conn
            .query_row(
                "SELECT checksum FROM schema_migrations WHERE version = '0.10.001_initial'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let applied_by: (String, String, String, String) = conn
            .query_row(
                "SELECT build_provenance, source_identity, source_revision, package_version
                 FROM schema_migrations WHERE version = '0.11.017_migration_provenance'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();

        assert!(old_checksum.is_some());
        assert_eq!(applied_by.0, applying_build.provenance);
        assert_eq!(applied_by.1, applying_build.source_identity);
        assert_eq!(applied_by.2, applying_build.source_revision);
        assert_eq!(applied_by.3, applying_build.version);
        // Receipts captured before prefix hashing stopped rereading the ledger.
        for (version, expected) in [
            (
                "0.11.017_migration_provenance",
                "bac372f031c01dc844a91f4327aa0a280c1194b2375b3fb89af0d2e20542736b",
            ),
            (
                "0.12.24.001_release",
                "20587abd87630443beb3874af02f01a8d4c37677859999ce542b7da301b1005e",
            ),
        ] {
            let parent: String = conn
                .query_row(
                    "SELECT parent_history FROM schema_migrations WHERE version = ?1",
                    [version],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(parent, expected, "{version}");
        }
    }

    #[test]
    fn current_database_does_not_backfill_missing_checksums_on_open() {
        let conn = open();
        apply_sqlite(&conn).unwrap();
        conn.execute(
            "UPDATE schema_migrations SET checksum = NULL WHERE version = '0.10.001_initial'",
            [],
        )
        .unwrap();
        let changes = conn.total_changes();

        apply_sqlite(&conn).unwrap();

        assert_eq!(conn.total_changes(), changes);
        let checksum: Option<String> = conn
            .query_row(
                "SELECT checksum FROM schema_migrations WHERE version = '0.10.001_initial'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(checksum, None);
    }

    #[test]
    fn failed_upgrade_preserves_missing_and_mismatched_checksums() {
        let conn = open();
        apply_through(&conn, "migration_provenance");
        let applied = applied_versions(&conn).unwrap();
        conn.execute_batch(
            "UPDATE schema_migrations SET checksum = NULL WHERE version = '0.10.001_initial';
             UPDATE schema_migrations SET checksum = 'wrong' WHERE version = '0.11.017_migration_provenance';"
        ).unwrap();

        let error = apply_sqlite(&conn).unwrap_err();

        assert!(error.to_string().contains("checksum does not match"));
        assert_eq!(applied_versions(&conn).unwrap(), applied);
        let checksums = conn.prepare(
            "SELECT checksum FROM schema_migrations WHERE version IN ('0.10.001_initial', '0.11.017_migration_provenance') ORDER BY version",
        ).unwrap().query_map([], |row| row.get::<_, Option<String>>(0)).unwrap()
            .collect::<Result<Vec<_>, _>>().unwrap();
        assert_eq!(checksums, [None, Some("wrong".to_string())]);
    }

    #[test]
    fn validation_rejects_a_recorded_checksum_mismatch() {
        let conn = open();
        apply_sqlite(&conn).unwrap();
        conn.execute(
            "UPDATE schema_migrations SET checksum = 'wrong'
             WHERE version = '0.10.001_initial'",
            [],
        )
        .unwrap();

        let error = validate_sqlite(&build(), &conn).unwrap_err();

        assert!(error.to_string().contains("checksum does not match"));
    }

    #[test]
    fn released_0_12_4_frontier_is_reconstructible() {
        let migration = MIGRATIONS
            .iter()
            .find(|migration| migration.version() == "0.12.4.001_release")
            .expect("the production frontier remains in source history");

        assert_eq!(
            migration_checksum(migration),
            "6aa0076adfd1f115c8a473fd0403ede22d97d59d03a14bf234fad8170669a999"
        );
    }

    #[test]
    fn every_known_divergent_prefix_converges_without_losing_rows() {
        for count in 1..=DIVERGENT_MIGRATIONS.len() {
            let conn = open();
            conn.execute_batch("PRAGMA foreign_keys = ON").unwrap();
            apply_divergent_history(&conn, count);
            conn.execute(
                "INSERT INTO waves (id, name, repo, created_at) VALUES (?1, ?2, '/repo', 1)",
                (format!("wave-{count}"), format!("Wave {count}")),
            )
            .unwrap();

            apply_sqlite(&conn).unwrap();

            assert_eq!(
                latest_version_sqlite(&build(), &conn)
                    .unwrap_or_else(|error| panic!("divergent prefix {count}: {error}")),
                latest_known_version()
            );
            assert_eq!(
                conn.query_row("SELECT COUNT(*) FROM waves", [], |row| row.get::<_, i64>(0))
                    .unwrap(),
                1
            );
            assert_eq!(
                applied_versions(&conn).unwrap(),
                MIGRATIONS
                    .iter()
                    .map(Migration::version)
                    .collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn live_permuted_history_converges_without_losing_rows() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("loopflow.db");
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON").unwrap();
        apply_permuted_history(&conn);
        conn.execute(
            "INSERT INTO waves (id, name, repo, created_at) VALUES ('wave-live', 'Live', '/repo', 1)",
            [],
        )
        .unwrap();

        apply_sqlite_with_backup(&build(), &conn, &path, &observers()).unwrap();

        assert_eq!(
            latest_version_sqlite(&build(), &conn).unwrap(),
            latest_known_version()
        );
        assert_eq!(
            applied_versions(&conn).unwrap(),
            MIGRATIONS
                .iter()
                .map(Migration::version)
                .collect::<Vec<_>>()
        );
        assert_eq!(
            conn.query_row("SELECT name FROM waves WHERE id = 'wave-live'", [], |row| {
                row.get::<_, String>(0)
            })
            .unwrap(),
            "Live"
        );
        let backup = rusqlite::Connection::open(find_backup(
            directory.path(),
            "loopflow.db.backup-0.11.012_context_input_normalization-",
        ))
        .unwrap();
        assert_eq!(
            applied_versions(&backup).unwrap()[10..],
            [
                "0.11.009_profiles",
                "0.11.010_provider_account_lifecycle",
                "0.11.011_context_pressure",
                "0.11.012_context_input_normalization",
            ]
        );
    }

    #[test]
    fn embedded_canonical_reference_matches_runtime_and_detects_drift() {
        let conn = open();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version TEXT PRIMARY KEY, applied_at INTEGER NOT NULL);",
        ).unwrap();
        for migration in MIGRATIONS {
            conn.execute_batch(migration.sql).unwrap();
        }
        validate_schema(&build(), &conn, MIGRATIONS).unwrap();

        let index: String = conn
            .query_row(
                "SELECT name FROM sqlite_master WHERE type = 'index' AND sql IS NOT NULL LIMIT 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        conn.execute_batch(&format!("DROP INDEX \"{}\"", index.replace('"', "\"\"")))
            .unwrap();
        assert!(validate_schema(&build(), &conn, MIGRATIONS).is_err());
    }

    #[test]
    fn warmed_schema_reference_still_detects_live_index_drift() {
        let migration = Migration {
            sql: "CREATE TABLE example (id TEXT PRIMARY KEY, value TEXT NOT NULL);
                  CREATE INDEX idx_example_value ON example(value);",
            ..MIGRATIONS[0]
        };
        let conn = open();
        conn.execute_batch(migration.sql).unwrap();
        validate_schema(&build(), &conn, &[migration]).unwrap();

        conn.execute_batch("DROP INDEX idx_example_value;").unwrap();
        assert!(validate_schema(&build(), &conn, &[migration]).is_err());

        let intact = open();
        intact.execute_batch(migration.sql).unwrap();
        validate_schema(&build(), &intact, &[migration]).unwrap();
    }

    #[test]
    fn cached_schema_is_reread_after_ddl_from_another_connection() {
        let migration = Migration {
            sql: "CREATE TABLE example (id TEXT PRIMARY KEY, value TEXT NOT NULL);
                  CREATE INDEX idx_example_value ON example(value);",
            ..MIGRATIONS[0]
        };
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("loopflow.db");
        let first = rusqlite::Connection::open(&path).unwrap();
        first.execute_batch(migration.sql).unwrap();
        validate_schema(&build(), &first, &[migration]).unwrap();

        let second = rusqlite::Connection::open(&path).unwrap();
        second
            .execute_batch("DROP INDEX idx_example_value;")
            .unwrap();
        assert!(validate_schema(&build(), &first, &[migration]).is_err());

        let third = rusqlite::Connection::open(&path).unwrap();
        third
            .execute_batch("CREATE INDEX idx_example_value ON example(value);")
            .unwrap();
        validate_schema(&build(), &first, &[migration]).unwrap();
        third
            .execute_batch(
                "BEGIN IMMEDIATE;
                 CREATE INDEX idx_example_extra ON example(id, value);",
            )
            .unwrap();
        assert!(validate_schema(&build(), &third, &[migration]).is_err());
        third.execute_batch("ROLLBACK;").unwrap();
        validate_schema(&build(), &second, &[migration]).unwrap();
        validate_schema(&build(), &third, &[migration]).unwrap();
    }

    #[test]
    fn schema_reference_distinguishes_sql_under_the_same_migration_identity() {
        let required = Migration {
            sql: "CREATE TABLE example (id TEXT PRIMARY KEY, value TEXT NOT NULL);",
            ..MIGRATIONS[0]
        };
        let nullable = Migration {
            sql: "CREATE TABLE example (id TEXT PRIMARY KEY, value TEXT);",
            ..required
        };
        let conn = open();
        conn.execute_batch(required.sql).unwrap();
        validate_schema(&build(), &conn, &[required]).unwrap();
        assert!(validate_schema(&build(), &conn, &[nullable]).is_err());

        let other = open();
        other.execute_batch(nullable.sql).unwrap();
        validate_schema(&build(), &other, &[nullable]).unwrap();
        assert!(validate_schema(&build(), &other, &[required]).is_err());
    }

    #[test]
    fn product_schema_detects_constraint_and_index_drift() {
        let expected = open();
        expected
            .execute_batch(
                "CREATE TABLE example (id TEXT PRIMARY KEY, value TEXT NOT NULL);
                 CREATE INDEX idx_example_value ON example(value);",
            )
            .unwrap();
        let drifted = open();
        drifted
            .execute_batch("CREATE TABLE example (id TEXT PRIMARY KEY, value TEXT);")
            .unwrap();

        assert_ne!(
            product_schema(&expected).unwrap(),
            product_schema(&drifted).unwrap()
        );
    }

    #[test]
    fn provider_account_identity_preserves_existing_labels_and_health() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, "provider_account_identity");
        conn.execute_batch("INSERT INTO provider_accounts (provider, account_id, home, login_email, credential_state, routing_state, plan, cooldown_until, created_at, updated_at)
            VALUES ('codex', 'engineering', '/fixture/account', 'eng@example.com', 'connected', 'automatic', 'pro', 123, 1, 2);").unwrap();
        conn.execute_batch(&migration_section_sql("provider_account_identity"))
            .unwrap();
        let row = conn.query_row("SELECT login_email, cooldown_until, observed_email, observed_subject, observed_plan FROM provider_accounts WHERE account_id = 'engineering'", [], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?, row.get::<_, Option<String>>(2)?, row.get::<_, Option<String>>(3)?, row.get::<_, Option<String>>(4)?))).unwrap();
        assert_eq!(row, ("eng@example.com".into(), 123, None, None, None));
    }

    #[test]
    fn provider_account_credential_identity_retains_unbound_historical_observations() {
        let conn = open();
        apply_before_migration(
            &observers(),
            &build(),
            &conn,
            "provider_account_credential_identity",
        );
        conn.execute_batch("INSERT INTO provider_accounts (provider, account_id, home, login_email, credential_state, routing_state, observed_email, observed_subject, cooldown_until, created_at, updated_at)
            VALUES ('claude', 'engineering', '/fixture/account', 'eng@example.com', 'connected', 'explicit_only', 'eng@example.com', 'user-one', 123, 1, 2);").unwrap();
        conn.execute_batch(&migration_section_sql(
            "provider_account_credential_identity",
        ))
        .unwrap();
        let row = conn.query_row("SELECT observed_email, observed_subject, observed_credential_digest, cooldown_until, routing_state FROM provider_accounts WHERE account_id = 'engineering'", [], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, Option<String>>(2)?, row.get::<_, i64>(3)?, row.get::<_, String>(4)?))).unwrap();
        assert_eq!(
            row,
            (
                "eng@example.com".into(),
                "user-one".into(),
                None,
                123,
                "explicit_only".into()
            )
        );
    }

    #[test]
    fn auth_browser_bindings_preserve_populated_profiles_accounts_and_routes() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, "auth_browser_bindings");
        conn.execute_batch("INSERT INTO provider_accounts (provider, account_id, home, login_email, credential_state, routing_state, created_at, updated_at)
            VALUES ('codex', 'primary', '/account', 'person@example.com', 'connected', 'explicit_only', 1, 2);
            INSERT INTO access_profiles VALUES ('Work', 'Profile 3', 'person@example.com', 1, 2), ('Personal', 'Default', 'other@example.com', 3, 4);
            INSERT INTO account_access_profiles VALUES ('codex', 'primary', 0, 'Work'), ('codex', 'primary', 1, 'Personal');
            INSERT INTO provider_routes VALUES ('default', '', 'codex', 0, 'primary', 1, 2);").unwrap();
        conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
        conn.execute_batch(&migration_section_sql("auth_browser_bindings"))
            .unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        validate_foreign_keys(&conn).unwrap();
        assert_eq!(conn.query_row("SELECT group_concat(profile_id, ',') FROM (SELECT profile_id FROM auth_browser_bindings WHERE account_id = 'primary' ORDER BY position)", [], |row| row.get::<_, String>(0)).unwrap(), "Work,Personal");
        assert_eq!(
            conn.query_row(
                "SELECT expected_login FROM access_profiles WHERE profile_id = 'Work'",
                [],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
            "person@example.com"
        );
        assert_eq!(
            conn.query_row("SELECT account_id FROM provider_routes", [], |row| row
                .get::<_, String>(
                0
            ))
            .unwrap(),
            "primary"
        );
        conn.execute_batch(
            "INSERT INTO access_profiles VALUES ('Unsigned', 'Profile 9', NULL, 5, 5);
            INSERT INTO auth_browser_bindings VALUES ('linear', NULL, 0, 'Work');",
        )
        .unwrap();
        assert!(conn
            .execute(
                "INSERT INTO auth_browser_bindings VALUES ('linear', NULL, 0, 'Personal')",
                []
            )
            .is_err());
        validate_foreign_keys(&conn).unwrap();
    }

    #[test]
    fn accounts_first_migration_preserves_asymmetric_routes_venues_and_session_pins() {
        let conn = open();
        conn.execute_batch("PRAGMA foreign_keys = ON").unwrap();
        apply_set(
            &observers(),
            &build(),
            &conn,
            prefix_before("accounts_first"),
            &mut Vec::new(),
        )
        .unwrap();
        conn.execute_batch(
            "INSERT INTO provider_accounts (
                provider, account_id, home, login_email, credential_state,
                routing_state, plan, paid_through, utilization_percent,
                cooldown_until, cooldown_reason, last_selected_at, created_at, updated_at
             ) VALUES
                ('claude', 'primary', '/accounts/claude/primary', 'jackstah@gmail.com',
                 'connected', 'automatic', 'max', NULL, 0, NULL, NULL, 5, 1, 5),
                ('claude', 'loopflow', '/accounts/claude/loopflow', 'jack@loopflow.studio',
                 'connected', 'automatic', 'max', NULL, 0, NULL, NULL, 6, 1, 6),
                ('codex', 'jackstah-1066', '/accounts/codex/jackstah-1066', 'jackstah@gmail.com',
                 'connected', 'automatic', 'plus', NULL, 0, NULL, NULL, 6, 1, 6),
                ('codex', 'engineering', '/accounts/codex/engineering', 'loopflow-eng@loopflow.studio',
                 'connected', 'automatic', 'team', NULL, 0, NULL, NULL, 5, 1, 5),
                ('codex', 'jack-42', '/accounts/codex/jack-42', 'jack@loopflow.studio',
                 'connected', 'automatic', 'plus', NULL, 0, NULL, NULL, 4, 1, 4),
                ('codex', 'manabot-eng', '/accounts/codex/manabot-eng', 'manabot-eng@loopflow.studio',
                 'connected', 'automatic', 'team', NULL, 80, NULL, NULL, NULL, 1, 1);

             INSERT INTO profiles (profile_id, created_at, updated_at) VALUES
                ('jackstah@gmail.com', 1, 1),
                ('loopflow-eng@loopflow.studio', 1, 2),
                ('jack@loopflow.studio', 1, 3),
                ('manabot-eng@loopflow.studio', 1, 4);
             INSERT INTO chrome_profile_bindings (
                profile_id, host_id, chrome_directory, created_at, updated_at
             ) VALUES
                ('jackstah@gmail.com', 'mini', 'Profile 3', 1, 1),
                ('loopflow-eng@loopflow.studio', 'mini', 'Profile 8', 1, 2),
                ('jack@loopflow.studio', 'mini', 'Default', 1, 3);
             INSERT INTO profile_provider_accounts (
                profile_id, provider, account_id, created_at, updated_at
             ) VALUES
                ('jackstah@gmail.com', 'claude', 'primary', 1, 1),
                ('loopflow-eng@loopflow.studio', 'claude', 'primary', 1, 2),
                ('jack@loopflow.studio', 'claude', 'loopflow', 1, 3),
                ('jackstah@gmail.com', 'codex', 'jackstah-1066', 1, 1),
                ('loopflow-eng@loopflow.studio', 'codex', 'engineering', 1, 2),
                ('jack@loopflow.studio', 'codex', 'jack-42', 1, 3),
                ('manabot-eng@loopflow.studio', 'codex', 'manabot-eng', 1, 4);
             INSERT INTO repo_profile_routes (
                repo_id, default_profile, created_at, updated_at
             ) VALUES ('loopflowstudio/loopflow', 'jackstah@gmail.com', 1, 4);
             INSERT INTO repo_backup_profiles (repo_id, position, profile_id) VALUES
                ('loopflowstudio/loopflow', 0, 'loopflow-eng@loopflow.studio'),
                ('loopflowstudio/loopflow', 1, 'jack@loopflow.studio');
             INSERT INTO provider_session_accounts (
                provider, provider_session_id, account_id, created_at, profile_id
             ) VALUES (
                'claude', 'session-1', 'primary', 7, 'loopflow-eng@loopflow.studio'
             );",
        )
        .unwrap();

        apply_through(&conn, "accounts_first");

        assert_eq!(
            conn.query_row("SELECT COUNT(*) FROM access_profiles", [], |row| row
                .get::<_, i64>(0),)
                .unwrap(),
            3
        );
        assert_eq!(
            conn.query_row(
                "SELECT group_concat(profile_id, ',') FROM (
                    SELECT profile_id FROM account_access_profiles
                    WHERE provider = 'claude' AND account_id = 'primary'
                    ORDER BY position
                 )",
                [],
                |row| row.get::<_, String>(0),
            )
            .unwrap(),
            "jackstah@gmail.com,loopflow-eng@loopflow.studio"
        );
        assert_eq!(
            conn.query_row(
                "SELECT group_concat(account_id, ',') FROM (
                    SELECT account_id FROM provider_routes
                    WHERE scope = 'repo' AND scope_id = 'loopflowstudio/loopflow'
                      AND provider = 'claude'
                    ORDER BY position
                 )",
                [],
                |row| row.get::<_, String>(0),
            )
            .unwrap(),
            "primary,loopflow"
        );
        assert_eq!(
            conn.query_row(
                "SELECT group_concat(account_id, ',') FROM (
                    SELECT account_id FROM provider_routes
                    WHERE scope = 'repo' AND scope_id = 'loopflowstudio/loopflow'
                      AND provider = 'codex'
                    ORDER BY position
                 )",
                [],
                |row| row.get::<_, String>(0),
            )
            .unwrap(),
            "jackstah-1066,engineering,jack-42"
        );
        assert_eq!(
            conn.query_row(
                "SELECT group_concat(account_id, ',') FROM (
                    SELECT account_id FROM provider_routes
                    WHERE scope = 'default' AND provider = 'codex'
                    ORDER BY position
                 )",
                [],
                |row| row.get::<_, String>(0),
            )
            .unwrap(),
            "jackstah-1066,engineering,jack-42,manabot-eng"
        );
        assert_eq!(
            conn.query_row(
                "SELECT account_id FROM provider_session_accounts
                 WHERE provider = 'claude' AND provider_session_id = 'session-1'",
                [],
                |row| row.get::<_, String>(0),
            )
            .unwrap(),
            "primary"
        );
        assert_eq!(
            conn.query_row(
                "SELECT COUNT(*) FROM pragma_table_info('provider_session_accounts')
                 WHERE name = 'profile_id'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap(),
            0
        );
        assert_eq!(
            conn.query_row(
                "SELECT COUNT(*) FROM sqlite_schema
                 WHERE type = 'table' AND name IN (
                    'profiles', 'chrome_profile_bindings', 'profile_provider_accounts',
                    'repo_profile_routes', 'repo_backup_profiles'
                 )",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap(),
            0
        );
    }

    #[test]
    fn project_successor_migration_allows_one_current_successor() {
        let conn = open();
        conn.execute_batch("PRAGMA foreign_keys = ON").unwrap();
        apply_set(
            &observers(),
            &build(),
            &conn,
            &MIGRATIONS[..2],
            &mut Vec::new(),
        )
        .unwrap();
        conn.execute_batch(
            "INSERT INTO waves (id, name, repo, created_at)
                 VALUES ('w1', 'infrastructure', '/repo', 1);
             INSERT INTO project_sessions (
                 id, project_id, project_slug, project_name,
                 project_prompt_context, wave_id, pm_snapshot_synced_at,
                 status, status_reason, status_at, iteration,
                 observation_cursor, agent, provider, created_at, updated_at,
                 current_directive_version, incorporated_directive_version
             ) VALUES (
                 'ps_old', 'project-1', 'developer-efficiency',
                 'Developer Efficiency', 'Definition', 'w1', 1,
                 'abandoned', 'legacy Session ended', 2, 1, 0,
                 'codex', 'codex', 1, 2, 1, 1
             );",
        )
        .unwrap();

        apply_set(
            &observers(),
            &build(),
            &conn,
            &MIGRATIONS[..4],
            &mut Vec::new(),
        )
        .unwrap();
        conn.execute_batch(
            "INSERT INTO project_sessions (
                 id, project_id, project_slug, project_name,
                 project_prompt_context, wave_id, pm_snapshot_synced_at,
                 status, status_reason, status_at, iteration,
                 observation_cursor, agent, provider, created_at, updated_at,
                 current_directive_version, incorporated_directive_version
             ) VALUES (
                 'ps_new', 'project-1', 'developer-efficiency',
                 'Developer Efficiency', 'Definition', 'w1', 3,
                 'created', 'successor', 3, 0, 0,
                 'codex', 'codex', 3, 3, 1, 1
             );",
        )
        .unwrap();
        assert!(conn
            .execute_batch(
                "INSERT INTO project_sessions (
                     id, project_id, project_slug, project_name,
                     project_prompt_context, wave_id, pm_snapshot_synced_at,
                     status, status_reason, status_at, iteration,
                     observation_cursor, agent, provider, created_at, updated_at,
                     current_directive_version, incorporated_directive_version
                 ) VALUES (
                     'ps_parallel', 'project-1', 'developer-efficiency',
                     'Developer Efficiency', 'Definition', 'w1', 3,
                     'created', 'parallel', 3, 0, 0,
                     'codex', 'codex', 3, 3, 1, 1
                 );"
            )
            .is_err());
        assert_eq!(
            conn.query_row("PRAGMA foreign_key_check", [], |row| row
                .get::<_, String>(0))
                .optional()
                .unwrap(),
            None
        );
    }

    /// The upgrade every shipped database takes: a pre-namespace `001_initial`
    /// stamp is adopted, and everything released after it runs on top.
    #[test]
    fn a_legacy_baseline_database_is_adopted_and_upgraded_without_data_loss() {
        let conn = open();
        apply_set(
            &observers(),
            &build(),
            &conn,
            &[baseline()],
            &mut Vec::new(),
        )
        .unwrap();
        conn.execute(
            "UPDATE schema_migrations SET version = '001_initial' WHERE version = ?1",
            [baseline().version()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO waves (id, name, repo, created_at) VALUES ('w1', 'infra', '/repo', 1)",
            [],
        )
        .unwrap();

        apply_set(
            &observers(),
            &build(),
            &conn,
            &[baseline(), SECOND_IN_SAME_MINOR, FIRST_IN_NEXT_MINOR],
            &mut Vec::new(),
        )
        .unwrap();

        assert_eq!(
            applied_versions(&conn).unwrap(),
            vec!["0.10.001_initial", "add_note", "add_colour"]
        );
        let name: String = conn
            .query_row("SELECT name FROM waves WHERE id = 'w1'", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(name, "infra");
    }

    #[test]
    fn existing_task_rows_collapse_into_stable_work_and_prs() {
        let conn = open();
        conn.execute_batch("PRAGMA foreign_keys = ON").unwrap();
        apply_set(
            &observers(),
            &build(),
            &conn,
            &MIGRATIONS[..2],
            &mut Vec::new(),
        )
        .unwrap();
        conn.execute(
            "INSERT INTO waves (id, name, repo, created_at)
             VALUES ('wave-1', 'runtime', '/repo', 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO project_sessions (
                id, project_id, project_slug, project_name, project_prompt_context,
                wave_id, pm_snapshot_synced_at, status, status_reason, status_at,
                iteration, observation_cursor, agent, provider,
                process_generation, process_pid, process_tmux_name, process_started_at,
                created_at, updated_at,
                current_directive_version, incorporated_directive_version
             ) VALUES (
                'ps_legacy', 'project-1', 'runtime', 'Runtime', 'Definition',
                'wave-1', 9, 'running', 'active', 10, 1, 0, 'codex', 'codex',
                3, 33, 'project-legacy', 8, 10, 20, 1, 1
             )",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO task_sessions (
                id, issue_id, issue_identifier, issue_title, issue_description,
                project_id, project_slug, project_name, project_prompt_context, wave_id,
                status, status_reason, status_at, worktree, branch, base_commit,
                agent, provider, process_generation, process_pid,
                process_tmux_name, process_started_at, pr_number, pr_url, created_at, updated_at,
                pm_snapshot_synced_at, pm_writeback_json, project_session_id,
                current_directive_version, incorporated_directive_version
             ) VALUES (
                'ts_legacy', 'issue-1', 'INF-123', 'Ship it', '',
                'project-1', 'runtime', 'Runtime', 'Definition', 'wave-1',
                'merged', 'pull request merged', 10, '/repo.inf-123',
                'jack/inf-123', 'base-sha', 'codex', 'codex', 7, 77,
                'task-legacy', 8, 101,
                'https://github.com/loopflowstudio/loopflow/pull/101', 10, 20,
                9, '{\"state\":\"current\"}', 'ps_legacy', 1, 1
             )",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO task_events (session_id, kind_json, created_at)
             VALUES
                ('ts_legacy', '{\"kind\":\"started\"}', 11),
                ('ts_legacy', '{\"kind\":\"pull_request_opened\",\"number\":101,\"url\":\"https://github.com/loopflowstudio/loopflow/pull/101\"}', 12),
                ('ts_legacy', '{\"kind\":\"status_changed\",\"from\":\"submitted\",\"to\":\"merged\",\"reason\":\"merged\"}', 13)",
            [],
        )
        .unwrap();

        apply_sqlite(&conn).unwrap();

        apply_pending_migrations(&observers(), &build(), &conn);

        let task: (String, String, String, String) = conn
            .query_row(
                "SELECT t.id, t.issue_identifier, c.workspace_slug, w.step
                 FROM tasks t JOIN task_graphs w ON w.task_id=t.id
                 JOIN task_checkouts c ON c.task_id=t.id
                 WHERE t.external_issue_id='issue-1'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(task.1, "INF-123");
        assert_eq!(task.2, "inf-123");
        assert_eq!(task.3, "end");
        let pr: (
            i64,
            String,
            i64,
            Option<String>,
            i64,
            String,
            String,
            Option<i64>,
        ) = conn
            .query_row(
                "SELECT sequence, branch, publication_requested_at, after_merge,
                        github_number, github_url, merge_commit, abandoned_at
                 FROM task_prs WHERE task_id=?1",
                [&task.0],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                        row.get(7)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            pr,
            (
                1,
                "jack/inf-123".to_string(),
                20,
                None,
                101,
                "https://github.com/loopflowstudio/loopflow/pull/101".to_string(),
                "legacy-unknown".to_string(),
                None,
            )
        );
        let events: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM task_events WHERE task_id=?1",
                [&task.0],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(events, 0);
    }

    #[test]
    fn planning_cutover_preserves_provider_fields_and_editable_project_content() {
        let conn = open();
        conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
        apply_before_migration(&observers(), &build(), &conn, "local_planning");
        let mut snapshot: serde_json::Value = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/dto/task_history_planning.json"
        )))
        .unwrap();
        let mut project = snapshot["project"].take();
        // The released Project body included Initiative membership, KRs and targets.
        project["initiative_ids"] = serde_json::json!(["initiative"]);
        project["krs"] = serde_json::json!([{"text":"Saved planning survives","holds":true}]);
        project["metric_targets"] = serde_json::json!([]);
        let item = &mut snapshot["items"][0];
        item["state"] = serde_json::Value::Null;
        item["completed"] = serde_json::json!(true);
        item["completed_at"] = serde_json::json!("2026-10-05T12:00:00Z");
        item["url"] = serde_json::json!("https://linear.app/example");
        item["branch_name"] = serde_json::json!("saved-branch");
        item["rank"] = serde_json::json!(7);
        item["assignee"] = serde_json::json!("person-id");
        conn.execute_batch("INSERT INTO waves(id,name,repo,created_at) VALUES('wave_fields','fields','/repo',1);
            INSERT INTO projects(id,wave_id,external_project_id,created_at) VALUES('project_fields','wave_fields','current',1);
            INSERT INTO tasks(id,project_id,external_issue_id,issue_identifier,created_at)
                VALUES('task_fields','project_fields','LOO-318','LOO-318',1);").unwrap();
        let mut historical_project = serde_json::to_value(&project).unwrap();
        historical_project["workflow"] = serde_json::json!("");
        conn.execute("INSERT INTO pm_projects(repo,provider,id,observed_at,body) VALUES('/repo','linear','current',17,?1)", [historical_project.to_string()]).unwrap();
        conn.execute("INSERT INTO pm_wave_projects(wave_id,project_id,position) VALUES('wave_fields','current',11)", []).unwrap();
        conn.execute("INSERT INTO pm_items(repo,provider,id,identifier,project_id,observed_at,body) VALUES('/repo','linear','LOO-318','LOO-318','current',17,?1)", [serde_json::to_string(item).unwrap()]).unwrap();
        conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
        conn.execute_batch(&migration_section_sql("local_planning"))
            .unwrap();
        validate_foreign_keys(&conn).unwrap();
        assert_eq!(
            conn.query_row("SELECT count(*) FROM project_changes", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            0
        );

        assert_eq!(
            conn.query_row("SELECT count(*) FROM task_changes", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
        let order: String = conn
            .query_row(
                "SELECT task_order_json FROM pm_projects WHERE id='current'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Vec<String>>(&order).unwrap(),
            ["task_fields"]
        );
        let fields: serde_json::Value = conn.query_row("SELECT json_object('state',planning_state,'completed',planning_completed,
            'completed_at',planning_completed_at,'revision',planning_provider_revision,'url',planning_url,
            'branch_name',planning_branch_name,'team_id',planning_team_id,'assignee',planning_assignee,'rank',planning_rank)
            FROM tasks WHERE id='task_fields'", [], |row| row.get::<_, String>(0)).map(|json| serde_json::from_str(&json).unwrap()).unwrap();
        let expected = serde_json::to_value(item).unwrap();
        for field in [
            "state",
            "completed_at",
            "revision",
            "url",
            "branch_name",
            "team_id",
            "assignee",
            "rank",
        ] {
            assert_eq!(fields[field], expected[field], "{field}");
        }
        assert_eq!(fields["completed"], 1);
        assert_eq!(
            conn.query_row(
                "SELECT planning_rank FROM projects WHERE id='project_fields'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            11
        );
        let text: String = conn
            .query_row(
                "SELECT project_prompt_context FROM projects WHERE id='project_fields'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let content = crate::planning::project_document::parse_project_document(&text).unwrap();
        assert_eq!(
            serde_json::to_value(content.released_krs).unwrap(),
            project["krs"]
        );
        assert_eq!(
            serde_json::to_value(content.released_targets).unwrap(),
            project["metric_targets"]
        );
        conn.execute("INSERT INTO task_changes(id,task_id,field,value_json) VALUES('membership','task_fields','project_id','\"project_fields\"')", []).unwrap();
        assert_eq!(
            conn.query_row(
                "SELECT task_id FROM task_changes WHERE id='membership'",
                [],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
            "task_fields"
        );
    }

    #[test]
    fn local_planning_preserves_pending_decisions_without_workflow_history() {
        let conn = open();
        conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
        apply_before_migration(&observers(), &build(), &conn, "local_planning");
        conn.execute_batch(
            "INSERT INTO waves(id,name,repo,created_at) VALUES('wave_delivery','delivery','/repo',1);
             INSERT INTO projects(id,wave_id,external_project_id,created_at)
                 VALUES('project_delivery','wave_delivery','linear_project',1);
             INSERT INTO tasks(id,project_id,external_issue_id,issue_identifier,created_at,pm_writeback_json)
                 VALUES('task_complete','project_delivery','issue_complete','FIX-1',1,
                    '{\"state\":\"pending\",\"operation\":\"complete_task\",\"error\":\"lost completion reply\"}'),
                       ('task_reopen','project_delivery','issue_reopen','FIX-2',1,
                    '{\"state\":\"pending\",\"operation\":\"reopen_task\",\"error\":\"lost reopening reply\"}');",
        ).unwrap();
        conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
        conn.execute_batch(&migration_section_sql("local_planning"))
            .unwrap();
        validate_foreign_keys(&conn).unwrap();
        validate_persisted_json(&conn).unwrap();
        let mut query = conn.prepare(
            "SELECT task_id,target,attempted,settled,error,move_seq FROM task_state_deliveries ORDER BY task_id",
        ).unwrap();
        let receipts = query
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, bool>(2)?,
                    row.get::<_, bool>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, Option<i64>>(5)?,
                ))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            receipts,
            vec![
                (
                    "task_complete".into(),
                    "completed".into(),
                    true,
                    false,
                    "lost completion reply".into(),
                    None
                ),
                (
                    "task_reopen".into(),
                    "unstarted".into(),
                    true,
                    false,
                    "lost reopening reply".into(),
                    None
                ),
            ]
        );
        assert_eq!(
            conn.query_row("SELECT count(*) FROM task_workflow_moves", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
        assert_eq!(
            conn.query_row(
                "SELECT count(*) FROM pragma_table_info('tasks') WHERE name='pm_writeback_json'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
    }

    #[test]
    fn legacy_persisted_json_upgrades_to_typed_stable_tasks() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("loopflow.db");
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON").unwrap();
        apply_set(
            &observers(),
            &build(),
            &conn,
            &MIGRATIONS[..2],
            &mut Vec::new(),
        )
        .unwrap();
        conn.execute(
            "INSERT INTO waves (id, name, repo, created_at)
             VALUES ('00000000-0000-0000-0000-000000000001', 'runtime', '/repo', 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO project_sessions (
                id, project_id, project_slug, project_name, project_prompt_context,
                wave_id, pm_snapshot_synced_at, status, status_reason, status_at,
                iteration, observation_cursor, agent, provider,
                created_at, updated_at,
                current_directive_version, incorporated_directive_version
             ) VALUES (
                'ps_reopen', 'project-reopen', 'runtime', 'Runtime', 'Definition',
                '00000000-0000-0000-0000-000000000001', 9, 'running', 'active', 10, 1, 0, 'codex', 'codex',
                10, 20, 1, 1
             )",
            [],
        )
        .unwrap();
        conn.execute_batch(
            "INSERT INTO task_sessions (
                id, issue_id, issue_identifier, issue_title, issue_description,
                project_id, project_slug, project_name, project_prompt_context, wave_id,
                status, status_reason, status_at, worktree, branch, base_commit,
                agent, provider, created_at, updated_at,
                pm_snapshot_synced_at, pm_writeback_json, project_session_id,
                current_directive_version, incorporated_directive_version
             ) VALUES
             (
                'ts_completed', 'issue-completed', 'INF-DONE', 'Finish it', '',
                'project-reopen', 'runtime', 'Runtime', 'Definition',
                '00000000-0000-0000-0000-000000000001',
                'completed', 'done', 10, '/repo.inf-done',
                'jack/inf-done', 'base-sha', 'codex', 'codex', 10, 20,
                9, '{\"state\":\"current\"}', 'ps_reopen', 1, 1
             ),
             (
                'ts_reopen', 'issue-reopen', 'INF-REOPEN', 'Resume it', '',
                'project-reopen', 'runtime', 'Runtime', 'Definition',
                '00000000-0000-0000-0000-000000000001',
                'waiting', 'writeback failed', 10, '/repo.inf-reopen',
                'jack/inf-reopen', 'base-sha', 'codex', 'codex', 10, 20,
                9, '{\"state\":\"pending\",\"operation\":\"reopen_task\",\"error\":\"offline\"}',
                'ps_reopen', 1, 1
             ),
             (
                'ts_blocked', 'issue-blocked', 'INF-BLOCKED', 'Unblock it', '',
                'project-reopen', 'runtime', 'Runtime', 'Definition',
                '00000000-0000-0000-0000-000000000001',
                'blocked', 'dependency', 10, '/repo.inf-blocked',
                'jack/inf-blocked', 'base-sha', 'codex', 'codex', 10, 20,
                9, '{\"state\":\"current\"}', 'ps_reopen', 1, 1
             ),
             (
                'ts_failed', 'issue-failed', 'INF-FAILED', 'Recover it', '',
                'project-reopen', 'runtime', 'Runtime', 'Definition',
                '00000000-0000-0000-0000-000000000001',
                'failed', 'provider error', 10, '/repo.inf-failed',
                'jack/inf-failed', 'base-sha', 'codex', 'codex', 10, 20,
                9, '{\"state\":\"current\"}', 'ps_reopen', 1, 1
             ),
             (
                'ts_abandoned', 'issue-abandoned', 'INF-ABANDONED', 'Retire it', '',
                'project-reopen', 'runtime', 'Runtime', 'Definition',
                '00000000-0000-0000-0000-000000000001',
                'abandoned', 'superseded', 10, '/repo.inf-abandoned',
                'jack/inf-abandoned', 'base-sha', 'codex', 'codex', 10, 20,
                9, '{\"state\":\"current\"}', 'ps_reopen', 1, 1
             ),
             (
                'ts_current', 'issue-current', 'INF-CURRENT', 'Keep it', '',
                'project-reopen', 'runtime', 'Runtime', 'Definition',
                '00000000-0000-0000-0000-000000000001',
                'waiting', 'review', 10, '/repo.inf-current',
                'jack/inf-current', 'base-sha', 'codex', 'codex', 10, 20,
                9, '{\"state\":\"current\"}', 'ps_reopen', 1, 1
             );",
        )
        .unwrap();

        conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
        apply_set(
            &observers(),
            &build(),
            &conn,
            prefix_before("interaction_reviews"),
            &mut Vec::new(),
        )
        .unwrap();
        conn.execute_batch(
            "UPDATE task_sessions
             SET gate_proposal_json = CASE id
                 WHEN 'ts_completed' THEN '{\"status\":\"completed\",\"reason\":\"all done\"}'
                 WHEN 'ts_reopen' THEN '{\"status\":\"waiting\",\"reason\":\"needs another pass\"}'
                 WHEN 'ts_blocked' THEN '{\"status\":\"blocked\",\"reason\":\"dependency\"}'
                 WHEN 'ts_failed' THEN '{\"status\":\"failed\",\"reason\":\"provider error\"}'
                 WHEN 'ts_abandoned' THEN '{\"status\":\"abandoned\",\"reason\":\"superseded\"}'
                 WHEN 'ts_current' THEN '{\"done\":false,\"reason\":\"current\",\"future\":\"preserved\"}'
             END
             WHERE id IN (
                 'ts_completed', 'ts_reopen', 'ts_blocked', 'ts_failed', 'ts_abandoned',
                 'ts_current'
             );",
        )
        .unwrap();

        // Prove the historical JSON repair before later releases retire its storage.
        let repair_index = section(GATE_PROPOSAL_REPAIR_NAME).index;
        apply_set(
            &observers(),
            &build(),
            &conn,
            &MIGRATIONS[..=repair_index],
            &mut Vec::new(),
        )
        .unwrap();
        let current_gate: String = conn
            .query_row(
                "SELECT gate_proposal_json FROM tasks WHERE external_issue_id='issue-current'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            current_gate,
            "{\"done\":false,\"reason\":\"current\",\"future\":\"preserved\"}"
        );
        let stale_gate_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM tasks
                 WHERE json_type(gate_proposal_json, '$.status') IS NOT NULL",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(stale_gate_count, 0);

        let error = super::_migration_transaction(&conn, |conn, _guards| {
            conn.execute(
                "UPDATE tasks
                 SET pm_writeback_json='{\"state\":\"pending\",\"operation\":\"invented\",\"error\":\"offline\"}'
                 WHERE external_issue_id='issue-reopen'",
                [],
            )?;
            validate_persisted_json(conn)
        })
        .unwrap_err();
        let message = error.to_string();
        assert!(message.contains("tasks.pm_writeback_json"));
        assert_eq!(
            conn.query_row(
                "SELECT pm_writeback_json FROM tasks WHERE external_issue_id='issue-reopen'",
                [],
                |row| row.get::<_, String>(0),
            )
            .unwrap(),
            "{\"state\":\"current\"}"
        );
        conn.execute_batch("BEGIN EXCLUSIVE").unwrap();
        apply_set(&observers(), &build(), &conn, MIGRATIONS, &mut Vec::new()).unwrap();
        conn.execute_batch("COMMIT").unwrap();
        validate_foreign_keys(&conn).unwrap();
        validate_persisted_json(&conn).unwrap();
        drop(conn);

        let store = crate::test_fixture::open(&path).unwrap();
        store.health_check().unwrap();
        let tasks = store.list_tasks(None).unwrap();
        assert_eq!(tasks.len(), 6);
        let reopen = tasks
            .iter()
            .find(|task| task.identifier == "INF-REOPEN")
            .unwrap();
        assert!(matches!(
            reopen.tracker_writeback,
            crate::work::task::LinearWritebackState::Current
        ));
    }

    #[test]
    fn after_merge_review_rows_become_continue_task() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, "after_merge_continue_task");
        conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
        conn.execute(
            "INSERT INTO task_prs (
                id, task_id, sequence, slug, branch, base_commit,
                publication_requested_at, after_merge, next_slug,
                github_number, github_url, merge_commit, abandoned_at,
                created_at, updated_at
             ) VALUES (
                'pr_legacy', 'task_legacy', 1, 'proof', 'jack/proof', 'base',
                10, 'review', 'follow-up', 17, 'https://example.test/pull/17',
                'merge', NULL, 1, 11
             )",
            [],
        )
        .unwrap();

        apply_draft(&conn, "after_merge_continue_task");

        let disposition: String = conn
            .query_row(
                "SELECT after_merge FROM task_prs WHERE id='pr_legacy'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(disposition, "continue_task");
        assert!(conn
            .execute(
                "UPDATE task_prs SET after_merge='review' WHERE id='pr_legacy'",
                [],
            )
            .is_err());
    }

    #[test]
    fn historical_publications_gain_no_implicit_merge_request() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, "explicit_pr_merge_requests");
        conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
        conn.execute(
            "INSERT INTO task_prs (
                id, task_id, sequence, slug, branch, base_commit,
                publication_requested_at, after_merge, next_slug,
                github_number, github_url, merge_commit, abandoned_at,
                created_at, updated_at, github_head_sha
             ) VALUES (
                'pr_published', 'task_legacy', 1, 'proof', 'jack/proof', 'base',
                10, 'continue_task', NULL, 17, 'https://example.test/pull/17',
                NULL, NULL, 1, 11, 'head-17'
             )",
            [],
        )
        .unwrap();

        apply_draft(&conn, "explicit_pr_merge_requests");

        let merge: (Option<String>, Option<i64>, Option<String>) = conn
            .query_row(
                "SELECT merge_mode, merge_requested_at, merge_head_sha
                 FROM task_prs WHERE id='pr_published'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(merge, (None, None, None));
        let disposition: (Option<String>, Option<String>) = conn
            .query_row(
                "SELECT after_merge, next_slug
                 FROM task_prs WHERE id='pr_published'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(disposition, (None, None));
        conn.execute(
            "UPDATE task_prs
             SET merge_mode='user', merge_requested_at=12, merge_head_sha='head-17',
                 after_merge='continue_task'
             WHERE id='pr_published'",
            [],
        )
        .unwrap();
        assert!(conn
            .execute(
                "UPDATE task_prs SET merge_head_sha='later-head' WHERE id='pr_published'",
                [],
            )
            .is_err());
    }

    #[test]
    fn several_migrations_in_one_minor_release_apply_in_order() {
        let conn = open();
        apply_set(
            &observers(),
            &build(),
            &conn,
            &[baseline(), SECOND_IN_SAME_MINOR],
            &mut Vec::new(),
        )
        .unwrap();

        assert_eq!(
            applied_versions(&conn).unwrap(),
            vec!["0.10.001_initial", "add_note"]
        );
        assert!(columns(&conn, "waves").contains(&"note".to_string()));
    }

    /// The release boundary: a database at the end of 0.10 takes only the 0.11
    /// tail, and takes it exactly once.
    #[test]
    fn a_database_from_the_previous_minor_applies_only_the_new_namespace() {
        let conn = open();
        apply_set(
            &observers(),
            &build(),
            &conn,
            &[baseline(), SECOND_IN_SAME_MINOR],
            &mut Vec::new(),
        )
        .unwrap();

        let next = [baseline(), SECOND_IN_SAME_MINOR, FIRST_IN_NEXT_MINOR];
        apply_set(&observers(), &build(), &conn, &next, &mut Vec::new()).unwrap();
        apply_set(&observers(), &build(), &conn, &next, &mut Vec::new()).unwrap();

        assert_eq!(
            applied_versions(&conn).unwrap(),
            vec!["0.10.001_initial", "add_note", "add_colour"]
        );
        assert_eq!(
            columns(&conn, "waves")
                .iter()
                .filter(|column| *column == "colour")
                .count(),
            1
        );
    }

    /// Downgrade: the database ran a migration this binary has never heard of.
    #[test]
    fn an_unknown_migration_reports_both_database_and_binary_evidence() {
        let conn = open();
        apply_set(
            &observers(),
            &build(),
            &conn,
            &[baseline(), FIRST_IN_NEXT_MINOR],
            &mut Vec::new(),
        )
        .unwrap();

        let branch = Migration {
            version: "branch_only",
            sql: "SELECT 1;",
            merged: false,
        };
        let error = apply_set(
            &observers(),
            &build(),
            &conn,
            &[baseline(), branch],
            &mut Vec::new(),
        )
        .unwrap_err();
        let message = error.to_string();
        assert!(message.contains("add_colour"), "{message}");
        assert!(message.contains("latest known branch_only"), "{message}");
        assert!(message.contains("run `lf install`"), "{message}");
    }

    #[test]
    fn applying_an_older_catalog_leaves_a_newer_history_alone() {
        let conn = open();
        let newer = [baseline(), FIRST_IN_NEXT_MINOR];
        apply_set(&observers(), &build(), &conn, &newer, &mut Vec::new()).unwrap();

        apply_set(
            &observers(),
            &build(),
            &conn,
            &[baseline()],
            &mut Vec::new(),
        )
        .unwrap();

        assert_eq!(applied_versions(&conn).unwrap().len(), 2);
    }

    fn assert_keeps_the_store(error: &crate::StoreError) {
        let message = error.to_string();
        assert!(!message.contains("delete"), "{message}");
        assert!(message.contains("keep loopflow.db"), "{message}");
        assert!(message.contains("run `lf install`"), "{message}");
    }

    /// The pre-loop store's flat ledger (`001_initial`, `002_...`, …) was abandoned
    /// when the runtime collapsed to waves, projects, and tasks. No build upgrades
    /// it, but its data is still the owner's: the build that wrote it opens it.
    #[test]
    fn a_database_from_the_abandoned_flat_ledger_keeps_the_store_and_names_the_newest_build() {
        let conn = open();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (
                version TEXT PRIMARY KEY,
                applied_at INTEGER NOT NULL
             );
             INSERT INTO schema_migrations VALUES ('001_initial', 1);
             INSERT INTO schema_migrations VALUES ('002_stimulus_enabled', 2);
             CREATE TABLE waves (id TEXT PRIMARY KEY, workers INTEGER NOT NULL);",
        )
        .unwrap();

        let error = apply_sqlite(&conn).unwrap_err();
        assert_keeps_the_store(&error);
    }

    #[test]
    fn a_stale_edit_of_a_shipped_migration_keeps_the_store_and_names_the_newest_build() {
        let conn = open();
        apply_sqlite(&conn).unwrap();
        conn.execute_batch("DROP INDEX idx_tasks_project").unwrap();

        let error = apply_sqlite(&conn).unwrap_err();
        assert_keeps_the_store(&error);
    }

    #[test]
    fn a_drifted_store_names_the_build_that_last_migrated_it() {
        let conn = open();
        apply_sqlite(&conn).unwrap();
        conn.execute_batch(
            "UPDATE schema_migrations
             SET package_version = '0.14.2',
                 source_revision = '0123456789abcdef0123456789abcdef01234567'
             WHERE rowid = (SELECT rowid FROM schema_migrations
                            ORDER BY applied_at DESC, rowid DESC LIMIT 1);
             DROP INDEX idx_tasks_project;",
        )
        .unwrap();

        let error = apply_sqlite(&conn).unwrap_err();
        assert_keeps_the_store(&error);
        let message = error.to_string();
        assert!(
            message.contains("last migrated by lf 0.14.2 (012345678)"),
            "{message}"
        );
    }

    #[test]
    fn a_skipped_migration_keeps_the_store_and_names_the_newest_build() {
        let conn = open();
        apply_set(
            &observers(),
            &build(),
            &conn,
            &[baseline()],
            &mut Vec::new(),
        )
        .unwrap();
        conn.execute(
            "INSERT INTO schema_migrations (version, applied_at) VALUES ('add_colour', 2)",
            [],
        )
        .unwrap();

        let error = apply_set(
            &observers(),
            &build(),
            &conn,
            &[baseline(), SECOND_IN_SAME_MINOR, FIRST_IN_NEXT_MINOR],
            &mut Vec::new(),
        )
        .unwrap_err();
        assert_keeps_the_store(&error);
    }

    #[test]
    fn fresh_on_disk_database_reopens_at_the_latest_version() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("loopflow.db");

        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            apply_sqlite(&conn).unwrap();
        }

        let conn = rusqlite::Connection::open(&path).unwrap();
        apply_sqlite(&conn).unwrap();
        assert_eq!(
            latest_version_sqlite(&build(), &conn).unwrap(),
            latest_known_version()
        );
    }

    /// A durable snapshot of a real store at the 0.10 release, frozen once and
    /// committed — deliberately *not* derived from the current MIGRATIONS
    /// registry. A prefix of MIGRATIONS regenerates itself from the same source
    /// it validates against, so a rewritten early migration would slip past it;
    /// this frozen fixture diverges and fails instead.
    const PREVIOUS_RELEASE_FIXTURE: &str = include_str!("tests/fixtures/store_0_10_release.sql");

    /// A real two-generation upgrade: a database frozen at the *previous release*
    /// (the committed fixture, independent of MIGRATIONS) takes the current
    /// canonical tail exactly once, reaches the latest known version, and carries
    /// its live rows and referential integrity across every rebuild in the tail.
    #[test]
    fn a_previous_release_database_upgrades_through_the_current_canonical_tail() {
        let conn = open();
        conn.execute_batch(PREVIOUS_RELEASE_FIXTURE).unwrap();

        // The fixture starts at the 0.10 generation with live, self-referential
        // data — a two-generation upgrade, not a from-scratch run.
        assert_eq!(
            applied_versions(&conn).unwrap(),
            vec![
                "0.10.001_initial".to_string(),
                "0.10.002_session_execution_context".to_string(),
            ]
        );
        assert!(MIGRATIONS.len() > 2, "need a tail beyond the fixture");

        // The generated tail advances it through the production transaction,
        // and applying it again is a no-op.
        apply_sqlite(&conn).unwrap();
        apply_sqlite(&conn).unwrap();

        assert_eq!(applied_versions(&conn).unwrap().len(), MIGRATIONS.len());
        assert_eq!(
            latest_version_sqlite(&build(), &conn).unwrap(),
            latest_known_version()
        );
        validate_foreign_keys(&conn).unwrap();

        // Rows survive; directory parentage supersedes the old promotion link
        // once the subwave migration is part of the canonical release tail.
        let waves: i64 = conn
            .query_row("SELECT count(*) FROM waves", [], |row| row.get(0))
            .unwrap();
        assert_eq!(waves, 2, "seeded waves did not survive the upgrade");
        let child_parent: Option<String> = conn
            .query_row(
                "SELECT parent_wave_id FROM waves WHERE id = 'wave-child'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(child_parent, None);
        let tokens: i64 = conn
            .query_row("SELECT count(*) FROM provider_tokens", [], |row| row.get(0))
            .unwrap();
        assert_eq!(
            tokens, 1,
            "seeded provider token did not survive the upgrade"
        );
    }

    #[test]
    fn claude_usage_reconciliation_upgrade_keeps_capacity_and_adds_revision() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, "account_capacity_revision");
        conn.execute_batch("INSERT INTO provider_accounts
            (provider,account_id,credential_state,cooldown_until,cooldown_reason,created_at,updated_at)
            VALUES ('claude','primary','connected',1900000005,'rejected: seven_day',1,1);
            INSERT INTO provider_account_limits
            (provider,account_id,window,used_percent,resets_at,observed_at,source,model,limited_until)
            VALUES ('claude','primary','seven_day_overage_included',100,1900000000,1,'stream','fable',1900000005);").unwrap();
        apply_pending_migrations(&observers(), &build(), &conn);
        let capacity: (i64, i64, String) = conn
            .query_row(
                "SELECT capacity_revision,cooldown_until,cooldown_reason FROM provider_accounts
             WHERE provider='claude' AND account_id='primary'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(capacity, (0, 1900000005, "rejected: seven_day".into()));
        let used: i64 = conn
            .query_row(
                "SELECT used_percent FROM provider_account_limits",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(used, 100);
        validate_foreign_keys(&conn).unwrap();
    }

    /// Fresh initialization over the full real registry — a brand-new database
    /// runs the entire canonical tail from empty to the latest known version.
    #[test]
    fn a_fresh_database_initializes_through_the_full_canonical_tail() {
        let conn = open();
        apply_set(&observers(), &build(), &conn, MIGRATIONS, &mut Vec::new()).unwrap();

        assert_eq!(applied_versions(&conn).unwrap().len(), MIGRATIONS.len());
        assert_eq!(
            latest_version_sqlite(&build(), &conn).unwrap(),
            latest_known_version()
        );
        validate_foreign_keys(&conn).unwrap();
    }

    #[test]
    fn divergent_repair_publishes_the_unmodified_previous_generation() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("loopflow.db");
        let conn = rusqlite::Connection::open(&path).unwrap();
        apply_divergent_history(&conn, DIVERGENT_MIGRATIONS.len());

        apply_sqlite_with_backup(&build(), &conn, &path, &observers()).unwrap();

        let backup_path = find_backup(
            directory.path(),
            "loopflow.db.backup-0.11.011_provider_account_lifecycle-",
        );
        let backup = rusqlite::Connection::open(backup_path).unwrap();
        assert_eq!(
            latest_applied_version_sqlite(&backup).unwrap().as_deref(),
            Some("0.11.011_provider_account_lifecycle")
        );
        assert_eq!(
            latest_version_sqlite(&build(), &conn).unwrap(),
            latest_known_version()
        );
    }

    #[test]
    fn release_migration_publishes_a_complete_previous_generation_backup() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("loopflow.db");
        let conn = rusqlite::Connection::open(&path).unwrap();
        apply_set(
            &observers(),
            &build(),
            &conn,
            &MIGRATIONS[..1],
            &mut Vec::new(),
        )
        .unwrap();

        apply_sqlite_with_backup(&build(), &conn, &path, &observers()).unwrap();

        let backup_path = find_backup(directory.path(), "loopflow.db.backup-0.10.001_initial-");
        let backup = rusqlite::Connection::open(backup_path).unwrap();
        assert_eq!(
            latest_applied_version_sqlite(&backup).unwrap().as_deref(),
            Some("0.10.001_initial")
        );
        assert!(!columns(&backup, "task_sessions").contains(&"lf_bin".to_string()));
    }

    #[test]
    fn a_committed_migration_keeps_only_the_backup_it_made() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("loopflow.db");
        let conn = rusqlite::Connection::open(&path).unwrap();
        apply_set(
            &observers(),
            &build(),
            &conn,
            &MIGRATIONS[..1],
            &mut Vec::new(),
        )
        .unwrap();
        let old = |name: &str, age_secs: u64| {
            let file = directory.path().join(name);
            std::fs::write(&file, b"generation").unwrap();
            let modified = std::time::SystemTime::now() - Duration::from_secs(age_secs);
            std::fs::File::options()
                .write(true)
                .open(&file)
                .unwrap()
                .set_modified(modified)
                .unwrap();
            file
        };
        let oldest = old("loopflow.db.backup-0.9.001_a-0123456789abcdef", 300);
        let sidecar = old("loopflow.db.backup-0.9.001_a-0123456789abcdef-shm", 300);
        let previous = old("loopflow.db.backup-0.9.002_b-fedcba9876543210", 200);
        let by_hand = old("loopflow.db.backup-before-abandon-20260930", 400);
        let unfingerprinted = old("loopflow.db.backup-0.11.003_child_body_lease", 400);

        apply_sqlite_with_backup(&build(), &conn, &path, &observers()).unwrap();

        find_backup(directory.path(), "loopflow.db.backup-0.10.001_initial-");
        assert!(!previous.exists());
        assert!(!oldest.exists());
        assert!(!sidecar.exists());
        assert!(by_hand.exists());
        assert!(unfingerprinted.exists());

        prune_migration_backups(&path, 0);
        let left: Vec<_> = std::fs::read_dir(directory.path())
            .unwrap()
            .filter_map(|entry| entry.unwrap().file_name().into_string().ok())
            .filter(|name| name.contains(".backup-0.10.001_initial-"))
            .collect();
        assert!(left.is_empty(), "settled backup remains: {left:?}");
        assert!(by_hand.exists());
    }

    #[test]
    fn backup_snapshot_and_migration_share_one_exclusive_transaction() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("loopflow.db");
        let conn = rusqlite::Connection::open(&path).unwrap();
        apply_set(
            &observers(),
            &build(),
            &conn,
            &MIGRATIONS[..1],
            &mut Vec::new(),
        )
        .unwrap();
        conn.execute_batch("PRAGMA journal_mode = WAL").unwrap();
        const INSERT_PROBE: &str = "INSERT INTO waves (id, name, repo, created_at)
                                   VALUES ('writer-probe', 'writer-probe', '/writer-probe', 1)";
        let writer = rusqlite::Connection::open(&path).unwrap();
        writer.busy_timeout(Duration::ZERO).unwrap();

        super::apply_sqlite_transaction(
            &build(),
            &conn,
            super::MigrationPurpose::Upgrade,
            &observers(),
            |conn| {
                backup_before_migration(&build(), conn, &path)?;
                let error = writer.execute(INSERT_PROBE, []).unwrap_err();
                assert!(
                    matches!(
                        error.sqlite_error_code(),
                        Some(
                            rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
                        )
                    ),
                    "competing write after backup: {error}"
                );
                Ok(())
            },
        )
        .unwrap();

        writer.execute(INSERT_PROBE, []).unwrap();
        assert_eq!(
            latest_version_sqlite(&build(), &writer).unwrap(),
            latest_known_version()
        );
        let backup = rusqlite::Connection::open(find_backup(
            directory.path(),
            "loopflow.db.backup-0.10.001_initial-",
        ))
        .unwrap();
        let has_probe = |connection: &rusqlite::Connection| {
            connection
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM waves WHERE id = 'writer-probe')",
                    [],
                    |row| row.get::<_, bool>(0),
                )
                .unwrap()
        };
        assert!(has_probe(&conn));
        assert!(!has_probe(&backup));
    }

    #[test]
    fn current_schema_does_not_take_the_database_write_lock() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("loopflow.db");
        let current = rusqlite::Connection::open(&path).unwrap();
        apply_sqlite(&current).unwrap();
        current.execute_batch("PRAGMA journal_mode = WAL").unwrap();

        let writer = rusqlite::Connection::open(&path).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        current.busy_timeout(Duration::ZERO).unwrap();

        apply_sqlite_with_backup(&build(), &current, &path, &observers()).unwrap();

        writer.execute_batch("ROLLBACK").unwrap();
    }

    /// An interrupted first initialization can leave a header without a schema.
    #[test]
    fn an_existing_schema_less_database_still_gets_its_schema() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("loopflow.db");
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute_batch("PRAGMA user_version = 1;").unwrap();
        }
        assert!(
            std::fs::metadata(&path).unwrap().len() > 0,
            "this is not the case under test unless the file has bytes already"
        );

        let store = crate::test_fixture::open(&path).unwrap();

        // A bare `Ok` is not the proof: the regression opened fine and failed
        // on the first read of a table it never created.
        assert!(store.processes_since(0).unwrap().is_empty());
        let conn = rusqlite::Connection::open(&path).unwrap();
        validate_sqlite_schema(&build(), &conn).unwrap();
        assert_eq!(
            applied_versions(&conn).unwrap().last(),
            Some(&latest_known_version())
        );
    }

    #[test]
    fn unmarked_existing_schema_is_never_adopted() {
        let conn = open();
        conn.execute_batch("CREATE TABLE waves (id TEXT PRIMARY KEY)")
            .unwrap();

        let error = apply_sqlite(&conn).unwrap_err();
        assert_keeps_the_store(&error);
    }

    #[test]
    fn a_repeated_id_is_rejected_before_anything_runs() {
        let error = validate_set(&[baseline(), baseline()]).unwrap_err();
        assert!(error.contains("appears twice"));
    }

    #[test]
    fn legacy_and_release_scoped_versions_parse() {
        assert_eq!(
            MigrationId::parse_version("0.10.001_initial"),
            Some(MigrationId {
                major: 0,
                minor: 10,
                patch: None,
                ordinal: 1,
            })
        );
        assert_eq!(MigrationId::parse_version("001_initial"), None);
        assert_eq!(
            MigrationId::parse_version("0.12.2.001_release"),
            Some(MigrationId {
                major: 0,
                minor: 12,
                patch: Some(2),
                ordinal: 1,
            })
        );
        assert_eq!(MigrationId::parse_version("0.10.1.2.3_initial"), None);
        assert_eq!(MigrationId::parse_version("0.10.001"), None);
    }

    #[test]
    fn task_feedback_reviewers_rename_columns_and_map_authority() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, "task_feedback_reviewers");
        conn.execute_batch(
            "INSERT INTO waves (id, name, repo, created_at)
                 VALUES ('wave_test', 'test', '/repo', 100);
             INSERT INTO projects (id, wave_id, external_project_id, created_at)
                 VALUES ('proj_test', 'wave_test', 'ext_proj', 100);
             INSERT INTO tasks (
                 id, project_id, external_issue_id, issue_identifier, created_at,
                 iterate_interaction_policy, kickoff_interaction_policy,
                 gate_interaction_policy
             ) VALUES
                 ('task_mixed', 'proj_test', 'ext_a', 'W2-1', 100,
                  'defer', 'require', 'require'),
                 ('task_parent', 'proj_test', 'ext_b', 'W2-2', 100,
                  'defer', 'defer', 'defer');",
        )
        .unwrap();

        apply_draft(&conn, "task_feedback_reviewers");

        let task_columns = columns(&conn, "tasks");
        assert!(task_columns.contains(&"iterate_reviewer".to_string()));
        assert!(task_columns.contains(&"kickoff_reviewer".to_string()));
        assert!(task_columns.contains(&"gate_reviewer".to_string()));
        assert!(!task_columns
            .iter()
            .any(|column| column.contains("interaction_policy")));

        let mixed: (String, String, String) = conn
            .query_row(
                "SELECT kickoff_reviewer, iterate_reviewer, gate_reviewer
                 FROM tasks WHERE id='task_mixed'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(mixed, ("user".into(), "parent".into(), "user".into()));
        let parent: (String, String, String) = conn
            .query_row(
                "SELECT kickoff_reviewer, iterate_reviewer, gate_reviewer
                 FROM tasks WHERE id='task_parent'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(parent, ("parent".into(), "parent".into(), "parent".into()));
    }

    #[test]
    fn ownership_cutover_keeps_current_task_review_without_importing_history() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, "session_ownership");
        conn.execute_batch(r#"
            INSERT INTO waves(id,name,repo,created_at) VALUES('w','infra','/repo',1);
            INSERT INTO projects(id,wave_id,external_project_id,created_at) VALUES('p','w','linear-p',1);
            INSERT INTO tasks(id,project_id,external_issue_id,issue_identifier,created_at,worktree)
              VALUES('t','p','linear-t','LOO-1',1,'/repo/task');
            INSERT INTO task_events(task_id,kind_json,created_at) VALUES('t','{"kind":"started"}',17);
            INSERT INTO task_flow_positions(task_id,invocation_json,flow,step,node_id,human,
              session_run_id,ready_summary,step_index,iteration,position_version,worker_generation,
              claim_json,updated_at,review_json)
            VALUES('t','{"id":"saved","flow":"custom","steps":[{"Skill":{"skill":{"name":"review","content":"Saved instructions"},"policy":{"id":"review","human":true},"flow_parents":["custom"]}}]}',
              'custom','review','review',1,'run_11111111111111111111111111111111','Keep this feedback',
              0,2,7,3,NULL,20,'{"index":0,"iteration":2}');
        "#).unwrap();
        conn.execute_batch(&migration_section_sql("session_ownership"))
            .unwrap();
        let (plan, feedback, started, worktree, selected): (String, String, i64, String, String) =
            conn.query_row(
                "SELECT f.invocation_json,a.ready_summary,t.started_at,t.worktree,c.receipt_key
             FROM tasks t JOIN flow_sessions f ON f.id=t.current_invocation_id
             JOIN agent_sessions a ON a.id=f.pending_session_id
             JOIN session_events c ON c.seq=a.current_capture",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
        let plan: serde_json::Value = serde_json::from_str(&plan).unwrap();
        assert_eq!(plan["id"], "saved");
        let step = &plan["steps"][0]["Skill"];
        assert_eq!(step["human"], true);
        assert_eq!(step["skill"]["content"], "Saved instructions");
        assert_eq!(step["sources"], serde_json::json!(["custom"]));
        assert_eq!(feedback, "Keep this feedback");
        assert_eq!(started, 17);
        assert_eq!(worktree, "/repo/task");
        assert_eq!(selected, "run_11111111111111111111111111111111");
        assert_eq!(
            conn.query_row("SELECT count(*) FROM execs", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            0
        );
        for table in [
            "runs",
            "sessions",
            "flow_invocations",
            "import_evidence",
            "run_events",
            "task_flow_positions",
        ] {
            assert!(!has_table(&conn, table).unwrap(), "{table}");
        }
        validate_foreign_keys(&conn).unwrap();
    }

    #[test]
    fn project_status_adoption_preserves_current_identity_and_custom_flow() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, "project_status_chapters");
        conn.execute_batch(
            r#"INSERT INTO waves(id,name,repo,created_at) VALUES('w','infra','/repo',1);
            INSERT INTO projects(id,wave_id,external_project_id,created_at,updated_at,
                project_slug,project_name,project_prompt_context,pm_snapshot_synced_at,iteration)
            VALUES('retained','w','old',1,2,'old','Old','Retain context',2,7);
            INSERT INTO wave_chapters(wave_id,chapter_id,project_id,current,receipt) VALUES
                ('w','old','old',1,'{"phase":"complete","created_at":1}'),
                ('w','next','next',0,'{"phase":"preparing","created_at":2}');
            INSERT INTO pm_snapshots(wave_id,provider,initiative,synced_at,payload)
            VALUES('w','linear','initiative',3,'{"projects":[
                {"id":"old","slug":"old","name":"Old","summary":"","metric_targets":[],
                 "flows":{"recommended":"custom"},"krs":[],"team_ids":["team"]},
                {"id":"next","slug":"next","name":"Next","summary":"","metric_targets":[],
                 "flows":{"recommended":"future-custom"},"krs":[],"team_ids":["team"]}
            ],"items":[]}');"#,
        )
        .unwrap();
        conn.execute_batch(&migration_section_sql("project_status_chapters"))
            .unwrap();
        let preserved: (String, String, i64, i64, i64, String, i64) = conn.query_row(
            "SELECT id,project_prompt_context,created_at,updated_at,iteration,flow,legacy_current FROM projects WHERE external_project_id='old'",
            [], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?,row.get(5)?,row.get(6)?)),
        ).unwrap();
        assert_eq!(
            preserved,
            (
                "retained".into(),
                "Retain context".into(),
                1,
                2,
                7,
                "custom".into(),
                1
            )
        );
        let future: (String, i64) = conn
            .query_row(
                "SELECT flow,legacy_current FROM projects WHERE external_project_id='next'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(future, ("future-custom".into(), 0));
        let payload: String = conn
            .query_row(
                "SELECT payload FROM pm_snapshots WHERE wave_id='w'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        // This release's shape; the Project key is renamed by a later one.
        let snapshot: serde_json::Value = serde_json::from_str(&payload).unwrap();
        assert_eq!(snapshot["projects"][0]["id"], "old");
        assert_eq!(snapshot["projects"][0]["flow"], "custom");
        assert_eq!(snapshot["projects"][0]["status"], "started");
        assert_eq!(snapshot["projects"][1]["status"], "planned");
        assert!(!has_table(&conn, "wave_chapters").unwrap());
        validate_foreign_keys(&conn).unwrap();
    }

    #[test]
    fn dropping_project_fingerprint_preserves_planning_and_progress() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, "drop_project_fingerprint");
        conn.execute_batch(
            "INSERT INTO waves (id, name, repo, created_at)
             VALUES ('wave_project', 'project', '/repo', 100);
             INSERT INTO projects (
                 id, wave_id, external_project_id, created_at, updated_at,
                 project_prompt_context, iteration, last_state_fingerprint
             ) VALUES (
                 'proj_progress', 'wave_project', 'linear-project', 100, 200,
                 'Current definition and KRs', 7, 'retired-controller-evidence'
             );",
        )
        .unwrap();

        conn.execute_batch(&migration_section_sql("drop_project_fingerprint"))
            .unwrap();

        assert!(!columns(&conn, "projects").contains(&"last_state_fingerprint".to_string()));
        let retained: (String, String, i64, i64, i64) = conn
            .query_row(
                "SELECT wave_id, project_prompt_context, iteration, created_at, updated_at
                 FROM projects WHERE id='proj_progress' AND external_project_id='linear-project'",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            retained,
            (
                "wave_project".into(),
                "Current definition and KRs".into(),
                7,
                100,
                200
            )
        );
    }

    #[test]
    fn task_loop_review_preserves_existing_human_and_claimed_positions() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, "task_loop_review");
        conn.execute_batch(
            "INSERT INTO task_flow_positions (
                task_id, invocation_json, flow, step, node_id, human, session_run_id,
                ready_summary, step_index, iteration, position_version,
                worker_generation, claim_json, updated_at
            ) VALUES
                ('human', '{\"id\":\"pinned-human\"}', 'task-design', 'review-design', 'review', 1,
                 'run-human', 'approved scope', 1, 3, 7, 0, NULL, 100),
                ('worker', '{\"id\":\"pinned-worker\"}', 'slice', 'implement', NULL, 0,
                 NULL, NULL, 0, 2, 8, 4, '{\"generation\":4}', 101);",
        )
        .unwrap();
        let before: Vec<String> = conn
            .prepare(
                "SELECT json_array(task_id, invocation_json, session_run_id, ready_summary,
                step_index, iteration, position_version, worker_generation, claim_json)
             FROM task_flow_positions ORDER BY task_id",
            )
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        conn.execute_batch(&migration_section_sql("task_loop_review"))
            .unwrap();
        let after: Vec<String> = conn
            .prepare(
                "SELECT json_array(task_id, invocation_json, session_run_id, ready_summary,
                step_index, iteration, position_version, worker_generation, claim_json)
             FROM task_flow_positions ORDER BY task_id",
            )
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(before, after);
        assert_eq!(
            conn.query_row(
                "SELECT COUNT(*) FROM task_flow_positions WHERE review_json IS NULL",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            2
        );
    }

    #[test]
    fn durable_ask_invocations_migrate_pending_and_answered_history() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, "durable_ask_invocations");
        conn.execute_batch(
            "PRAGMA foreign_keys=OFF;
             INSERT INTO waves (id, name, repo, created_at)
             VALUES ('wave_migration', 'migration', '/repo', 10);
             INSERT INTO epochs (
                 id, number, wave_id, project_id, task_id, state, current_rev,
                 created_at, terminal_at
             ) VALUES (
                 'epoch_00000000000000000000000000000001', 1, 'wave_migration',
                 NULL, NULL, 'open', 0, 10, NULL
             );
             INSERT INTO runs (
                 id, epoch_id, home_id, state, trigger_json, retry_of,
                 lease_hash, lease_generation, source_kind, source_id,
                 created_at, ended_at, stop_reason, containment_kind,
                 containment_id, cwd, started_at
             ) VALUES (
                 'run_00000000000000000000000000000001',
                 'epoch_00000000000000000000000000000001',
                 (SELECT id FROM homes LIMIT 1), 'active', '{\"kind\":\"user\"}',
                 NULL, 'lease', 1, 'wave', 'wave_migration', 11, NULL, NULL,
                 'tmux', 'migration', '/repo/worktree', 11
             );
             INSERT INTO agent_invocations (
                 id, run_id, process_id, started_at, ended_at, repo, worktree,
                 wave, flow, skill, provider, model, surface, capture_status,
                 incomplete_reason, outcome, artifact_dir, conversation_path,
                 provider_events_path, provider_session_id, provider_session_path,
                 conversation_event_count, conversation_bytes, project, task,
                 supervising_run_id, account_id, resume_token, handback_state,
                 answer_ask_id
             ) VALUES (
                 'invocation_00000000000000000000000000000001', 'trace', 'process',
                 12, NULL, '/repo', '/repo/worktree', 'migration', NULL, NULL,
                 'codex', NULL, 'headless', 'capturing', NULL, 'running',
                 '/tmp/artifacts', '/tmp/conversation', NULL, NULL, NULL,
                 0, 0, NULL, NULL, 'run_00000000000000000000000000000001',
                 NULL, NULL, NULL, 'ask_00000000000000000000000000000001'
             );
             INSERT INTO agent_turns (
                 id, invocation_id, ordinal, provider_turn_id, started_at,
                 ended_at, status, input_op, context_coverage, tokenizer,
                 system_prompt_path, task_prompt_path, system_tokens, task_tokens,
                 supplied_context_tokens, context_gather_ms, context_render_ms,
                 context_persist_ms, first_event_seq, last_event_seq, root_output,
                 epoch_id, basis_rev
             ) VALUES
                 ('turn_00000000000000000000000000000001',
                  'invocation_00000000000000000000000000000001', 1, NULL, 13,
                  NULL, 'running', 'initial', 'assembled', 'o200k_base', NULL,
                  '/tmp/task', 0, 0, 0, 0, 0, 0, NULL, NULL, NULL,
                  'epoch_00000000000000000000000000000001', 0),
                 ('turn_00000000000000000000000000000002',
                  'invocation_00000000000000000000000000000001', 2, NULL, 14,
                  NULL, 'running', 'message', 'assembled', 'o200k_base', NULL,
                  '/tmp/task', 0, 0, 0, 0, 0, 0, NULL, NULL, NULL,
                  'epoch_00000000000000000000000000000001', 0);
             INSERT INTO ask_exchanges (
                 id, turn_id, route_kind, route_work_kind, route_work_id,
                 question, asked_at, answer_author_kind, answer_author_id,
                 answer_text, answered_at
             ) VALUES
                 ('ask_00000000000000000000000000000001',
                  'turn_00000000000000000000000000000001', 'parent', 'project',
                  'proj_00000000000000000000000000000001', 'Pending?', 20,
                  NULL, NULL, NULL, NULL),
                 ('ask_00000000000000000000000000000002',
                 'turn_00000000000000000000000000000002', 'user', NULL, NULL,
                  'Answered?', 21, 'run',
                  'run_00000000000000000000000000000001', 'The answer', 22);
             INSERT INTO ask_linear_comment_outbox (
                 ask_id, transition, task_id, issue_id, body, created_at,
                 attempt_count, attempt_started_at, last_error,
                 linear_comment_id, delivered_at
             ) VALUES (
                 'ask_00000000000000000000000000000002', 'answer',
                 'task_00000000000000000000000000000001', 'ENG-1',
                 'historical task answer attribution', 22, 1, NULL, NULL,
                 'comment-1', 23
             );",
        )
        .unwrap();

        apply_draft(&conn, "durable_ask_invocations");

        let pending: (
            String,
            String,
            String,
            String,
            String,
            String,
            i64,
            Option<i64>,
        ) = conn
            .query_row(
                "SELECT state, target_kind, request_prompt, origin_cwd,
                        origin_turn_id, origin_invocation_id, asked_at, terminal_at
                 FROM ask_exchanges
                 WHERE id='ask_00000000000000000000000000000001'",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                        row.get(7)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            pending,
            (
                "queued".into(),
                "parent".into(),
                "Pending?".into(),
                "/repo/worktree".into(),
                "turn_00000000000000000000000000000001".into(),
                "invocation_00000000000000000000000000000001".into(),
                20,
                None,
            )
        );
        let answered: (
            String,
            String,
            String,
            String,
            String,
            Option<String>,
            String,
            String,
            i64,
            i64,
        ) = conn
            .query_row(
                "SELECT state, target_kind, result_kind, result_text,
                        terminal_author_kind, terminal_author_id,
                        origin_turn_id, origin_invocation_id, asked_at, terminal_at
                 FROM ask_exchanges
                 WHERE id='ask_00000000000000000000000000000002'",
                [],
                |row| {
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
                        row.get(9)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            answered,
            (
                "resolved".into(),
                "user".into(),
                "resolved".into(),
                "The answer".into(),
                "run".into(),
                Some("run_00000000000000000000000000000001".into()),
                "turn_00000000000000000000000000000002".into(),
                "invocation_00000000000000000000000000000001".into(),
                21,
                22,
            )
        );
        assert_eq!(
            conn.query_row(
                "SELECT issue_id || ':' || body FROM ask_linear_comment_outbox
                 WHERE ask_id='ask_00000000000000000000000000000002'",
                [],
                |row| row.get::<_, String>(0),
            )
            .unwrap(),
            "ENG-1:historical task answer attribution"
        );
        assert_eq!(
            conn.query_row(
                "SELECT answer_ask_id FROM agent_invocations
                 WHERE id='invocation_00000000000000000000000000000001'",
                [],
                |row| row.get::<_, Option<String>>(0),
            )
            .unwrap(),
            None
        );
    }

    #[test]
    fn legacy_task_flow_repair_restores_existing_tasks_without_moving_their_work() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, LEGACY_TASK_FLOW_REPAIR_NAME);
        conn.execute_batch(
            "INSERT INTO waves (id, name, repo, created_at)
                 VALUES ('wave_restore', 'restore', '/repo', 100);
             INSERT INTO projects (id, wave_id, external_project_id, created_at)
                 VALUES ('proj_restore', 'wave_restore', 'linear_project', 100);
             INSERT INTO tasks (
                 id, project_id, external_issue_id, issue_identifier, created_at,
                 issue_title, issue_description, pm_snapshot_synced_at,
                 pm_writeback_json, worktree, workspace_slug, agent, provider,
                 iterate_flow, phase_cursor, phase_iteration, kickoff_flow,
                 gate_flow, lifecycle_phase, phase_epoch, gate_cycle, updated_at
             ) VALUES
                 ('task_legacy_a', 'proj_restore', 'issue_a', 'LOO-193', 101,
                  'Legacy A', '', 101, '{\"state\":\"current\"}', '/repo.a',
                  'legacy-a', 'codex', 'codex', 'task', 3, 4,
                  'task-design', 'ship', 'iterate', 7, 2, 111),
                 ('task_legacy_b', 'proj_restore', 'issue_b', 'LOO-195', 102,
                  'Legacy B', '', 102, '{\"state\":\"current\"}', '/repo.b',
                  'legacy-b', 'codex', 'codex', 'task', 5, 6,
                  'incident', 'ship', 'iterate', 8, 3, 112),
                 ('task_explicit', 'proj_restore', 'issue_c', 'LOO-206', 103,
                  'Explicit', '', 103, '{\"state\":\"current\"}', '/repo.c',
                  'explicit-c', 'codex', 'codex', 'ship-5whys', 1, 2,
                  'incident', 'ship', 'iterate', 9, 4, 113);
             INSERT INTO epochs (
                 id, number, task_id, state, current_rev, created_at
             ) VALUES
                 ('epoch_a', 1, 'task_legacy_a', 'open', 0, 101),
                 ('epoch_b', 1, 'task_legacy_b', 'open', 0, 102),
                 ('epoch_c', 1, 'task_explicit', 'open', 0, 103);
             INSERT INTO task_prs (
                 id, task_id, sequence, slug, branch, base_commit,
                 created_at, updated_at
             ) VALUES
                 ('pr_a', 'task_legacy_a', 1, 'legacy-a', 'jack/legacy-a', 'base-a', 101, 111),
                 ('pr_b', 'task_legacy_b', 1, 'legacy-b', 'jack/legacy-b', 'base-b', 102, 112),
                 ('pr_c', 'task_explicit', 1, 'explicit-c', 'jack/explicit-c', 'base-c', 103, 113);",
        )
        .unwrap();

        apply_draft(&conn, LEGACY_TASK_FLOW_REPAIR_NAME);

        let tasks = conn
            .prepare(
                "SELECT id, iterate_flow, kickoff_flow, gate_flow, lifecycle_phase,
                        phase_epoch, phase_cursor, phase_iteration, gate_cycle,
                        worktree, updated_at
                 FROM tasks ORDER BY id",
            )
            .unwrap()
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, i64>(6)?,
                    row.get::<_, i64>(7)?,
                    row.get::<_, i64>(8)?,
                    row.get::<_, String>(9)?,
                    row.get::<_, i64>(10)?,
                ))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            tasks,
            vec![
                (
                    "task_explicit".into(),
                    "ship-5whys".into(),
                    "incident".into(),
                    "ship".into(),
                    "iterate".into(),
                    9,
                    1,
                    2,
                    4,
                    "/repo.c".into(),
                    113,
                ),
                (
                    "task_legacy_a".into(),
                    "slice".into(),
                    "task-design".into(),
                    "ship".into(),
                    "iterate".into(),
                    7,
                    3,
                    4,
                    2,
                    "/repo.a".into(),
                    111,
                ),
                (
                    "task_legacy_b".into(),
                    "slice".into(),
                    "incident".into(),
                    "ship".into(),
                    "iterate".into(),
                    8,
                    5,
                    6,
                    3,
                    "/repo.b".into(),
                    112,
                ),
            ]
        );
        assert_eq!(
            conn.query_row("SELECT COUNT(*) FROM epochs", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            3
        );
        assert_eq!(
            conn.query_row("SELECT COUNT(*) FROM task_prs", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            3
        );
    }

    #[test]
    fn repair_durable_input_timestamp_units_preserves_rows_and_seconds() {
        const LEGACY_NANOS: i64 = 1_784_521_517_123_456_789;
        const EXPECTED_SECONDS: i64 = 1_784_521_517;
        const EARLIEST_VALID_SECOND: i64 = -377_705_116_800;
        const LATEST_VALID_SECOND: i64 = 253_402_300_799;

        assert!(time::OffsetDateTime::from_unix_timestamp(EARLIEST_VALID_SECOND).is_ok());
        assert!(time::OffsetDateTime::from_unix_timestamp(EARLIEST_VALID_SECOND - 1).is_err());
        assert!(time::OffsetDateTime::from_unix_timestamp(LATEST_VALID_SECOND).is_ok());
        assert!(time::OffsetDateTime::from_unix_timestamp(LATEST_VALID_SECOND + 1).is_err());

        let conn = open();
        apply_before_migration(
            &observers(),
            &build(),
            &conn,
            "repair_durable_input_timestamp_units",
        );
        conn.execute_batch(&format!(
            "PRAGMA foreign_keys = OFF;
             INSERT INTO epoch_revisions (epoch_id, rev, kind, source_id, created_at)
             VALUES
                 ('epoch_legacy', 0, 'steer', 'steer_legacy', {LEGACY_NANOS}),
                 ('epoch_legacy', 1, 'tool_response', 'response_legacy', {LEGACY_NANOS}),
                 ('epoch_seconds', 0, 'steer', 'steer_seconds', {EXPECTED_SECONDS}),
                 ('epoch_seconds', 1, 'tool_response', 'response_seconds', {EXPECTED_SECONDS}),
                 ('epoch_seconds', 2, 'evidence', 'latest_valid', {LATEST_VALID_SECOND});
             INSERT INTO steers (
                 id, epoch_id, rev, author_kind, author_run_id, text, issued_at
             ) VALUES
                 ('steer_legacy', 'epoch_legacy', 0, 'user', NULL, 'legacy', {LEGACY_NANOS}),
                 ('steer_seconds', 'epoch_seconds', 0, 'user', NULL, 'seconds', {EXPECTED_SECONDS});
             INSERT INTO tool_responses (
                 id, epoch_id, rev, request_id, choice, responded_at
             ) VALUES
                 ('response_legacy', 'epoch_legacy', 1, 'request_legacy', 'legacy', {LEGACY_NANOS}),
                 ('response_seconds', 'epoch_seconds', 1, 'request_seconds', 'seconds', {EXPECTED_SECONDS});"
        ))
        .unwrap();

        apply_draft(&conn, "repair_durable_input_timestamp_units");

        let timestamp = |table: &str, column: &str, id_column: &str, id: &str| -> i64 {
            conn.query_row(
                &format!("SELECT {column} FROM {table} WHERE {id_column}=?1"),
                [id],
                |row| row.get(0),
            )
            .unwrap()
        };
        assert_eq!(
            timestamp("epoch_revisions", "created_at", "source_id", "steer_legacy"),
            EXPECTED_SECONDS
        );
        assert_eq!(
            timestamp("steers", "issued_at", "id", "steer_legacy"),
            EXPECTED_SECONDS
        );
        assert_eq!(
            timestamp("tool_responses", "responded_at", "id", "response_legacy"),
            EXPECTED_SECONDS
        );
        assert_eq!(
            timestamp("epoch_revisions", "created_at", "source_id", "latest_valid"),
            LATEST_VALID_SECOND,
            "an already valid second at the OffsetDateTime boundary is untouched"
        );
        assert_eq!(
            timestamp("steers", "issued_at", "id", "steer_seconds"),
            EXPECTED_SECONDS
        );
        assert_eq!(
            timestamp("tool_responses", "responded_at", "id", "response_seconds"),
            EXPECTED_SECONDS
        );
        for (table, expected) in [
            ("epoch_revisions", 5_i64),
            ("steers", 2_i64),
            ("tool_responses", 2_i64),
        ] {
            assert_eq!(
                conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get::<_, i64>(0)
                })
                .unwrap(),
                expected,
                "the repair must preserve every {table} row"
            );
        }
    }

    #[test]
    fn wave_directory_migration_preserves_ids_and_derives_parent_addresses() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, "wave_directory_parents");
        conn.execute_batch(
            "INSERT INTO waves(id,name,repo,created_at) VALUES
            ('parent','infrastructure','/repo',1),
            ('child','infrastructure/release','/repo',2),
            ('other','product/release','/repo',3);
            INSERT INTO projects(id,wave_id,external_project_id,created_at,updated_at)
            VALUES ('release-plan','child','linear-release',1,1);",
        )
        .unwrap();
        conn.execute_batch(&migration_section_sql("wave_directory_parents"))
            .unwrap();
        let child: (String, String, String, i64) = conn
            .query_row(
                "SELECT name,parent_wave_id,slug,created_at FROM wave_addresses WHERE id='child'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(
            child,
            (
                "release".into(),
                "parent".into(),
                "infrastructure/release".into(),
                2
            )
        );
        assert_eq!(
            conn.query_row(
                "SELECT wave_id FROM projects WHERE id='release-plan'",
                [],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
            "child"
        );
        conn.execute("UPDATE waves SET name='infra' WHERE id='parent'", [])
            .unwrap();
        assert_eq!(
            conn.query_row(
                "SELECT slug FROM wave_addresses WHERE id='child'",
                [],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
            "infra/release"
        );
        assert_eq!(
            conn.query_row(
                "SELECT slug FROM wave_addresses WHERE id='other'",
                [],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
            "product/release"
        );
        assert_eq!(
            conn.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap(),
            0
        );
        let schema = product_schema(&conn).unwrap();
        conn.execute_batch("DROP VIEW wave_addresses").unwrap();
        assert_ne!(
            schema,
            product_schema(&conn).unwrap(),
            "schema verification must detect a missing address view"
        );
    }

    #[test]
    fn wave_directory_migration_preserves_paths_across_retired_ancestors() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, "wave_directory_parents");
        conn.execute_batch(
            "INSERT INTO waves(id,name,repo,created_at,retired_at,superseded_by_wave_id,retirement_reason) VALUES
            ('retired-parent','infra','/repo',1,2,'root','relocated'),
            ('child','infra/release','/repo',3,NULL,NULL,NULL),
            ('root','release','/repo',4,NULL,NULL,NULL),
            ('retired-child','archive/retired','/repo',1,2,'root','relocated');",
        )
        .unwrap();
        conn.execute_batch(&migration_section_sql("wave_directory_parents"))
            .unwrap();
        let (slug, parent_retired): (String, Option<i64>) = conn
            .query_row(
                "SELECT child.slug,parent.retired_at FROM wave_addresses child
                 JOIN waves parent ON parent.id=child.parent_wave_id WHERE child.id='child'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(slug, "infra/release");
        assert_eq!(parent_retired, None);
        assert_eq!(
            conn.query_row(
                "SELECT slug FROM wave_addresses WHERE id='retired-child'",
                [],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
            "archive/retired"
        );
        assert_eq!(
            conn.query_row(
                "SELECT retired_at FROM waves WHERE id='retired-parent'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            2
        );
        assert_eq!(
            conn.query_row(
                "SELECT count(*) FROM waves WHERE retired_at IS NULL",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            3,
            "only the missing active ancestor is registered"
        );
        assert_eq!(
            conn.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap(),
            0
        );
    }

    #[test]
    fn wave_promotion_occurrence_does_not_backfill_existing_ancestry() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, "wave_promotion_occurrence");
        conn.execute_batch(
            "INSERT INTO waves (id, name, repo, created_at)
                 VALUES ('wave_parent', 'parent', '/repo', 100);
             INSERT INTO waves (id, name, repo, created_at, parent_wave_id)
                 VALUES ('wave_child', 'child', '/repo', 101, 'wave_parent');",
        )
        .unwrap();

        apply_draft(&conn, "wave_promotion_occurrence");

        assert!(columns(&conn, "waves").contains(&"promoted_at".to_string()));
        let promoted_at: Option<i64> = conn
            .query_row(
                "SELECT promoted_at FROM waves WHERE id='wave_child'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(promoted_at, None, "ancestry is not a promotion occurrence");
    }

    #[test]
    fn status_surfaces_migration_attributes_only_uniquely_contained_project_failures() {
        let conn = open();
        apply_before_migration(&observers(), &build(), &conn, "status_truth");
        conn.execute_batch(
            "PRAGMA foreign_keys=OFF;
             INSERT INTO waves (id, name, repo, created_at)
             VALUES ('wave_status', 'status', '/repo', 1);
             INSERT INTO projects (id, wave_id, external_project_id, created_at)
             VALUES ('project_status', 'wave_status', 'linear-status', 2);
             INSERT INTO epochs (
                 id, number, wave_id, project_id, task_id, state, current_rev,
                 created_at, terminal_at
             ) VALUES
                 ('epoch_status', 1, NULL, 'project_status', NULL, 'open', 0, 100, NULL);
             INSERT INTO runs (
                 id, epoch_id, home_id, state, trigger_json, retry_of,
                 runtime_generation, source_kind, source_id,
                 created_at, ended_at, stop_reason,
                 containment_kind, containment_id, cwd, started_at
             ) VALUES
                 ('run_unique', 'epoch_status', (SELECT id FROM homes LIMIT 1),
                  'ended', '{\"kind\":\"user\"}', NULL, NULL,
                  'project', 'project_status', 100, 130, '{\"kind\":\"recovery\"}',
                  NULL, NULL, NULL, NULL),
                 ('run_overlap_a', 'epoch_status', (SELECT id FROM homes LIMIT 1),
                  'ended', '{\"kind\":\"user\"}', NULL, NULL,
                  'project', 'project_status', 200, 240, 'historical import',
                  NULL, NULL, NULL, NULL),
                 ('run_overlap_b', 'epoch_status', (SELECT id FROM homes LIMIT 1),
                  'ended', '{\"kind\":\"user\"}', NULL, NULL,
                  'project', 'project_status', 200, 240, NULL, NULL, NULL, NULL, NULL);
             INSERT INTO project_events (project_id, kind_json, created_at) VALUES
                 ('project_status',
                  '{\"kind\":\"failed\",\"error\":\"credential\",\"resumable\":true}',
                  120),
                 ('project_status',
                  '{\"kind\":\"failed\",\"error\":\"controller\",\"resumable\":true}',
                  90),
                 ('project_status',
                  '{\"kind\":\"failed\",\"error\":\"ambiguous\",\"resumable\":true}',
                  220);
             INSERT INTO agent_invocations (
                 id, run_id, process_id, started_at, ended_at, repo, worktree,
                 provider, surface, capture_status, outcome, artifact_dir,
                 conversation_path, conversation_event_count, conversation_bytes,
                 supervising_run_id
             ) VALUES (
                 'invocation_74115449', 'trace-status', 'process-status', 110, 125,
                 '/repo', '/repo', 'codex', 'headless', 'complete', 'completed',
                 '/tmp/artifact', '/tmp/conversation', 1, 1, 'run_unique'
             ), (
                 'invocation_11111111111111111111111111111111',
                 'trace-stale', 'process-stale', 115, NULL,
                 '/repo', '/repo', 'codex', 'headless', 'capturing', 'running',
                 '/tmp/stale-artifact', '/tmp/stale-conversation', 0, 0, 'run_unique'
             );
             INSERT INTO agent_turns (
                 id, invocation_id, ordinal, started_at, ended_at, status,
                 input_op, context_coverage, tokenizer, task_prompt_path,
                 system_tokens, task_tokens, supplied_context_tokens,
                 context_gather_ms, context_render_ms, context_persist_ms
             ) VALUES (
                 'turn_status', 'invocation_74115449', 0, 111, 124, 'completed',
                 'initial', 'assembled', 'none', '/tmp/prompt', 0, 0, 0, 0, 0, 0
             );
             INSERT INTO ask_exchanges (
                 id, epoch_id, origin_work_kind, origin_work_id, origin_run_id,
                 origin_turn_id, origin_invocation_id, origin_home_id, origin_cwd,
                 target_kind, request_kind, request_prompt, state,
                 active_invocation_id, asked_at
             ) VALUES (
                 'ask_status', 'epoch_status', 'project', 'project_status',
                 'run_unique', 'turn_status', 'invocation_74115449',
                 (SELECT id FROM homes LIMIT 1), '/repo', 'user', 'intervention',
                 'preserve invocation ownership', 'claimed',
                 'invocation_74115449', 112
             );",
        )
        .unwrap();

        conn.execute_batch(&migration_section_sql("status_truth"))
            .unwrap();

        let rows = conn
            .prepare("SELECT run_id FROM project_events ORDER BY id")
            .unwrap()
            .query_map([], |row| row.get::<_, Option<String>>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(rows, vec![Some("run_unique".to_string()), None, None]);
        assert_eq!(
            conn.query_row(
                "SELECT stop_reason FROM runs WHERE id='run_overlap_a'",
                [],
                |row| row.get::<_, String>(0),
            )
            .unwrap(),
            "historical import"
        );
        let canonical = "invocation_74115449000000000000000000000000";
        assert_eq!(
            conn.query_row(
                "SELECT invocation_id FROM agent_turns WHERE id='turn_status'",
                [],
                |row| row.get::<_, String>(0),
            )
            .unwrap(),
            canonical
        );
        assert_eq!(
            conn.query_row(
                "SELECT origin_invocation_id || ':' || active_invocation_id
                 FROM ask_exchanges WHERE id='ask_status'",
                [],
                |row| row.get::<_, String>(0),
            )
            .unwrap(),
            format!("{canonical}:{canonical}")
        );
        assert_eq!(
            conn.query_row(
                "SELECT ended_at || ':' || outcome || ':' || handback_state
                 FROM agent_invocations
                 WHERE id='invocation_11111111111111111111111111111111'",
                [],
                |row| row.get::<_, String>(0),
            )
            .unwrap(),
            "130:unknown:unknown"
        );
    }
}

#[cfg(test)]
#[path = "canonical_ids_tests.rs"]
mod canonical_ids_tests;

#[cfg(test)]
#[path = "frozen_upload_upgrade.rs"]
mod frozen_upload_upgrade;
