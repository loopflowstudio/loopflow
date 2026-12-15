//! Hold one store generation through proof, backup and the exclusive write.
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, TransactionBehavior};

use crate::{copy, migration_runner, sqlite::plan_carriers};

use super::{ReconcileError, ReconcileOptions, Result};

pub(super) fn evidence(path: &Path) -> Result<Connection> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.execute_batch("BEGIN")?;
    require_schema(&db)?;
    Ok(db)
}

// Preparation may populate TEMP tables. Only the returned operation can
// modify the store, after a verified rollback copy of this generation.
pub(super) fn repair<T, Apply>(
    options: &ReconcileOptions<'_>,
    machine_db: &Path,
    original: Option<&Path>,
    prepare: impl FnOnce(&Connection) -> Result<(T, Option<Apply>)>,
) -> Result<T>
where
    Apply: FnOnce(&Connection) -> Result<()>,
{
    for path in [Some(options.db), options.peer_db, options.backup, original]
        .into_iter()
        .flatten()
    {
        if copy::same_database_file(path, machine_db).map_err(|_| ReconcileError::Database)? {
            return Err(ReconcileError::OwnStore);
        }
    }
    let path = options
        .db
        .canonicalize()
        .map_err(|_| ReconcileError::Database)?;
    let mut db = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.busy_timeout(Duration::ZERO)?;
    db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA temp_store=MEMORY;")?;
    // In rollback-journal mode EXCLUSIVE would also lock out the snapshot
    // reader. Reserve the writer through backup, then check the data version
    // under EXCLUSIVE before using the preparation from that generation.
    let wal: bool = db.query_row(
        "SELECT journal_mode='wal' FROM pragma_journal_mode",
        [],
        |r| r.get(0),
    )?;
    let mut tx = db.transaction_with_behavior(if wal {
        TransactionBehavior::Exclusive
    } else {
        TransactionBehavior::Immediate
    })?;
    require_schema(&tx)?;
    let (report, apply) = prepare(&tx)?;
    let Some(apply) = apply.filter(|_| !options.dry_run) else {
        return Ok(report);
    };
    backup(&path, options, machine_db, original)?;
    if !wal {
        let generation: i64 = tx.query_row("PRAGMA data_version", [], |r| r.get(0))?;
        tx.commit()?;
        tx = db.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        if tx.query_row("PRAGMA data_version", [], |r| r.get::<_, i64>(0))? != generation {
            return Err(ReconcileError::Busy);
        }
    }
    apply(&tx)?;
    require_schema(&tx)?;
    tx.commit()?;
    Ok(report)
}

fn require_schema(db: &Connection) -> Result<()> {
    if !migration_runner::current_schema(db).map_err(|_| ReconcileError::Schema)? {
        return Err(ReconcileError::Schema);
    }
    plan_carriers::require_plan_epoch(db).map_err(|_| ReconcileError::Schema)
}

fn sidecars(db: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    ["-wal", "-shm", "-journal"].into_iter().map(|suffix| {
        let mut path = db.as_os_str().to_owned();
        path.push(suffix);
        PathBuf::from(path)
    })
}

fn backup(
    db: &Path,
    options: &ReconcileOptions<'_>,
    machine_db: &Path,
    original: Option<&Path>,
) -> Result<()> {
    let default = db.with_added_extension("pre-reconcile");
    let destination = options.backup.unwrap_or(&default);
    // An absent sidecar is still reserved by SQLite. Publishing the backup
    // there could destroy it on the first write to either store.
    let stores = [machine_db, db]
        .into_iter()
        .chain(options.peer_db)
        .chain(original);
    for sidecar in stores.flat_map(sidecars) {
        if copy::same_database_file(destination, &sidecar).map_err(|_| ReconcileError::Backup)? {
            return Err(ReconcileError::Backup);
        }
    }
    for path in std::iter::once(destination.to_owned()).chain(sidecars(destination)) {
        if path.try_exists().map_err(|_| ReconcileError::Backup)? {
            return Err(ReconcileError::Backup);
        }
    }
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let dir = tempfile::tempdir_in(parent).map_err(|_| ReconcileError::Backup)?;
    let path = dir.path().join("rollback.db");
    copy::sealed_snapshot(db, &path).map_err(|_| ReconcileError::Backup)?;
    let snapshot = evidence(&path).map_err(|_| ReconcileError::Backup)?;
    if snapshot
        .query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
        .as_deref()
        != Ok("ok")
    {
        return Err(ReconcileError::Backup);
    }
    drop(snapshot);
    // A hard link publishes atomically and cannot replace an earlier backup.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .map_err(|_| ReconcileError::Backup)?;
    }
    std::fs::File::open(&path)
        .and_then(|f| f.sync_all())
        .and_then(|_| std::fs::hard_link(&path, destination))
        .and_then(|_| std::fs::File::open(parent)?.sync_all())
        .map_err(|_| ReconcileError::Backup)
}
