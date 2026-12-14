//! Move one proven repository alias on an offline copy. Never open a SqliteStore
//! here: opening a Machine can migrate, recover sessions and touch history.db.
use std::path::{Path, PathBuf};
use std::time::Duration;

use loopflow_model::durable::RepositoryId;
use loopflow_model::plan::PLAN_PROTOCOL_VERSION;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension, TransactionBehavior};

use crate::{copy, migration_runner};

mod checks;
mod fields;
pub use fields::{reoffer_spoke_fields, FieldReport};
#[cfg(test)]
mod tests;

#[derive(Debug)]
pub struct ReconcileOptions<'a> {
    pub db: &'a Path,
    pub from: &'a RepositoryId,
    pub to: &'a RepositoryId,
    pub peer_db: Option<&'a Path>,
    pub backup: Option<&'a Path>,
    pub dry_run: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ReconcileStatus {
    AlreadyReconciled,
    DryRun,
    Reconciled,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ProofSummary {
    pub shared: usize,
    pub local_only: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ReconcileReport {
    pub status: ReconcileStatus,
    pub spoke: bool,
    pub proof: Option<ProofSummary>,
    pub tasks: usize,
    pub work_links: usize,
    pub workspaces: usize,
    pub task_creation_intents: usize,
    pub published: usize,
}

// Do not expose SQLite diagnostics: they can contain paths and record values.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum ReconcileError {
    #[error("this is the Machine's own store; reconcile a copy")]
    OwnStore,
    #[error("supply distinct known --from and --to IDs for one checkout, with one selected")]
    Mapping,
    #[error("store schema, triggers or plan protocol differ; use copies prepared with this build")]
    Schema,
    #[error("store busy or changed; stop other writers and reconcile a fresh copy")]
    Busy,
    #[error("cannot open or verify the offline store")]
    Database,
    #[error("cannot save a verified rollback copy; supply an unused --backup path")]
    Backup,
    #[error("run lf repo on each Machine and supply --peer-db selecting --to with shared non-root Work IDs; independent plans require a decision")]
    InsufficientProof,
    #[error("use the canonical spoke, its repaired hub as --peer-db and that hub's pre-repair backup before exchanging")]
    SpokeProof,
    #[error("plan_carriers has 1 hub carrier on a spoke selecting --from; repair the hub copy first and review the spoke mapping")]
    SpokeSelectsSource,
    #[error("review {count} conflicting rows in {table} ({reason})")]
    Conflict {
        table: &'static str,
        reason: &'static str,
        count: usize,
    },
    #[error("verification failed for {0}; no changes committed")]
    Verification(&'static str),
}

type Result<T> = std::result::Result<T, ReconcileError>;

impl From<rusqlite::Error> for ReconcileError {
    fn from(error: rusqlite::Error) -> Self {
        use rusqlite::ErrorCode::{DatabaseBusy, DatabaseLocked};
        match error.sqlite_error_code() {
            Some(DatabaseBusy | DatabaseLocked) => Self::Busy,
            _ => Self::Database,
        }
    }
}

fn require_schema(db: &Connection) -> Result<()> {
    if !migration_runner::current_schema(db).map_err(|_| ReconcileError::Schema)?
        || db
            .query_row(
                "SELECT protocol_version FROM plan_epoch WHERE singleton=1",
                [],
                |r| r.get::<_, u32>(0),
            )
            .ok()
            != Some(PLAN_PROTOCOL_VERSION)
    {
        return Err(ReconcileError::Schema);
    }
    Ok(())
}

fn backup(
    db: &Path,
    destination: Option<&Path>,
    machine_db: &Path,
    peer: &Path,
    original: Option<&Path>,
) -> Result<()> {
    let mut name = db.as_os_str().to_owned();
    name.push(".pre-reconcile");
    let destination = destination.unwrap_or_else(|| Path::new(&name));
    // An absent sidecar is still reserved by SQLite. Publishing the backup
    // there could destroy it on the first write to either store.
    for store in [machine_db, db, peer].into_iter().chain(original) {
        for suffix in ["-wal", "-shm", "-journal"] {
            let mut sidecar = store.as_os_str().to_owned();
            sidecar.push(suffix);
            if copy::same_database_file(destination, Path::new(&sidecar))
                .map_err(|_| ReconcileError::Backup)?
            {
                return Err(ReconcileError::Backup);
            }
        }
    }
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut path = destination.as_os_str().to_owned();
        path.push(suffix);
        if PathBuf::from(path)
            .try_exists()
            .map_err(|_| ReconcileError::Backup)?
        {
            return Err(ReconcileError::Backup);
        }
    }
    let dir = tempfile::tempdir_in(parent).map_err(|_| ReconcileError::Backup)?;
    let path = dir.path().join("rollback.db");
    copy::sealed_snapshot(db, &path).map_err(|_| ReconcileError::Backup)?;
    let snapshot = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|_| ReconcileError::Backup)?;
    if snapshot
        .query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
        .as_deref()
        != Ok("ok")
        || require_schema(&snapshot).is_err()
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

struct Mapping<'a> {
    from: &'a str,
    to: &'a str,
    repo: String,
    spoke: bool,
    selected_source: bool,
}

impl<'a> Mapping<'a> {
    fn read(db: &Connection, from: &'a str, to: &'a str) -> Result<Self> {
        let mapping = db
            .query_row(
                "SELECT s.repo, s.selected, EXISTS(
                SELECT 1 FROM plan_carriers WHERE repo=s.repo AND carrier='hub')
             FROM repository_plans s JOIN repository_plans t USING(repo)
             WHERE s.id=?1 AND t.id=?2 AND s.id<>t.id AND s.selected+t.selected=1",
                [from, to],
                |r| {
                    Ok(Self {
                        from,
                        to,
                        repo: r.get(0)?,
                        selected_source: r.get(1)?,
                        spoke: r.get(2)?,
                    })
                },
            )
            .optional()?
            .ok_or(ReconcileError::Mapping)?;
        if mapping.spoke && mapping.selected_source {
            return Err(ReconcileError::SpokeSelectsSource);
        }
        Ok(mapping)
    }
}

/// Pass the Machine's database path even for a preview. Both copies must be
/// separate from that file, including through symlinks and hard links.
pub fn reconcile_repository(
    options: &ReconcileOptions<'_>,
    machine_db: &Path,
) -> Result<ReconcileReport> {
    offline(options, machine_db, None, |db| {
        let mapping = Mapping::read(db, options.from.as_str(), options.to.as_str())?;
        let mut report = mapping.prepare(db)?;
        if report.tasks == 0 && !mapping.selected_source {
            mapping.verify_locator(db)?;
            report.status = ReconcileStatus::AlreadyReconciled;
            return Ok((report, None));
        }
        let peer = evidence(options.peer_db.ok_or(ReconcileError::InsufficientProof)?)?;
        report.proof = Some(mapping.prove(db, &peer)?);
        if !options.dry_run {
            report.status = ReconcileStatus::Reconciled;
        }
        Ok((
            report,
            Some(move |db: &Connection| mapping.move_and_verify(db)),
        ))
    })
}

fn evidence(path: &Path) -> Result<Connection> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.execute_batch("BEGIN")?;
    require_schema(&db)?;
    Ok(db)
}

// Preparation may populate TEMP tables. Only the returned operation can
// modify the store, after a verified rollback copy of this generation.
fn offline<T, Apply>(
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
    let peer_path = options.peer_db.ok_or(ReconcileError::InsufficientProof)?;
    backup(&path, options.backup, machine_db, peer_path, original)?;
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

impl Mapping<'_> {
    fn move_and_verify(&self, db: &Connection) -> Result<()> {
        let before = checks::counts(db)?;
        let seq = db.query_row("SELECT coalesce(max(seq),0) FROM plan_changes", [], |r| {
            r.get::<_, i64>(0)
        })?;
        self.apply(db)?;
        self.verify_locator(db)?;
        self.verify_move(db, seq)?;
        if checks::counts(db)? != before {
            return Err(ReconcileError::Verification("row counts"));
        }
        Ok(())
    }

    fn prepare(&self, db: &Connection) -> Result<ReconcileReport> {
        self.validate(db)?;
        db.execute_batch(
            "CREATE TEMP TABLE prior_work(id TEXT PRIMARY KEY, moved INTEGER NOT NULL) WITHOUT ROWID;
             CREATE TEMP TABLE publish(owner_table TEXT,owner_id TEXT, PRIMARY KEY(owner_table,owner_id)) WITHOUT ROWID;"
        )?;
        db.execute(
            "INSERT INTO prior_work SELECT id,sync_channel=?1 AND id<>?1
             FROM tasks WHERE sync_channel IN (?1,?2)",
            [self.from, self.to],
        )?;
        db.execute(
            "INSERT INTO publish
             SELECT 'tasks',id FROM prior_work WHERE moved
             UNION ALL SELECT 'tasks',t.id FROM tasks s JOIN tasks t ON t.id=?2
               WHERE s.id=?1 AND s.remote_url IS NOT NULL AND t.remote_url IS NULL
             UNION ALL SELECT 'work_links',id FROM work_links WHERE repo_id=?1
             UNION ALL SELECT 'task_comments',c.id FROM task_comments c JOIN prior_work w ON w.id=c.task_id WHERE w.moved
             UNION ALL SELECT 'work_memories',m.id FROM work_memories m JOIN prior_work w ON w.id=m.owner_id WHERE w.moved
             UNION ALL SELECT 'work_settings',s.work_id||':'||s.key FROM work_settings s JOIN prior_work w ON w.id=s.work_id WHERE w.moved",
            [self.from, self.to],
        )?;
        for table in ["plan_changes", "plan_unsent"] {
            let count = db.query_row(
                &format!(
                    "SELECT count(*) FROM {table} c JOIN publish USING(owner_table,owner_id)
                          WHERE c.repo<>?1"
                ),
                [&self.repo],
                |r| r.get(0),
            )?;
            if count != 0 {
                return Err(ReconcileError::Conflict {
                    table,
                    reason: "record queued for another checkout",
                    count,
                });
            }
        }
        db.query_row(
            "SELECT (SELECT count(*) FROM prior_work WHERE moved),
                    (SELECT count(*) FROM work_links WHERE repo_id=?1),
                    (SELECT count(*) FROM workspaces WHERE repo_id=?1),
                    (SELECT count(*) FROM task_creation_intents WHERE repository_id=?1),
                    (SELECT count(*) FROM publish)",
            [self.from],
            |r| {
                Ok(ReconcileReport {
                    status: ReconcileStatus::DryRun,
                    spoke: self.spoke,
                    proof: None,
                    tasks: r.get(0)?,
                    work_links: r.get(1)?,
                    workspaces: r.get(2)?,
                    task_creation_intents: r.get(3)?,
                    published: r.get(4)?,
                })
            },
        )
        .map_err(Into::into)
    }

    fn apply(&self, db: &Connection) -> Result<()> {
        // Root substitution is not a Wave move. Letting task_session_membership
        // observe a half-rekeyed tree would reassign historical sessions.
        let triggers = [
            "task_repository_is_fixed",
            "task_sync_channel_is_fixed",
            "task_session_membership",
        ];
        let mut restore = Vec::new();
        for name in triggers {
            restore.push(db.query_row(
                "SELECT sql FROM sqlite_schema WHERE type='trigger' AND tbl_name='tasks' AND name=?1",
                [name], |r| r.get::<_, String>(0),
            )?);
            db.execute(&format!("DROP TRIGGER {name}"), [])?;
        }
        // Offline migration only: the released repository column must mirror
        // sync_channel until the LOO-1279 contract removes it.
        db.execute(
            "UPDATE tasks SET sync_channel=?2,repository_id=?2,
                parent_task_id=CASE WHEN parent_task_id=?1 THEN ?2 ELSE parent_task_id END
             WHERE sync_channel=?1 AND id<>?1",
            [self.from, self.to],
        )?;
        for sql in restore {
            db.execute(&sql, [])?;
        }
        crate::sqlite::workspaces::reconcile_repository(db, self.from, self.to)?;
        for sql in [
            "UPDATE work_links SET repo_id=?2 WHERE repo_id=?1",
            "UPDATE task_creation_intents SET repository_id=?2,
                parent_task_id=CASE WHEN parent_task_id=?1 THEN ?2 ELSE parent_task_id END
             WHERE repository_id=?1",
            "UPDATE tasks SET remote_url=(SELECT remote_url FROM tasks WHERE id=?1)
             WHERE id=?2 AND remote_url IS NULL AND EXISTS(SELECT 1 FROM publish WHERE owner_table='tasks' AND owner_id=?2)",
        ] {
            db.execute(sql, [self.from, self.to])?;
        }
        if self.selected_source {
            db.execute(
                "UPDATE repository_plans SET selected=0 WHERE id=?1",
                [self.from],
            )?;
            db.execute(
                "UPDATE repository_plans SET selected=1 WHERE id=?1",
                [self.to],
            )?;
        }
        for table in ["plan_changes", "plan_unsent"] {
            db.execute(
                &format!(
                    "DELETE FROM {table} WHERE repo=?1 AND owner_table='tasks' AND owner_id=?2"
                ),
                params![self.repo, self.from],
            )?;
        }
        db.execute(
            "INSERT OR REPLACE INTO plan_changes(repo,owner_table,owner_id)
             SELECT ?1,owner_table,owner_id FROM publish ORDER BY owner_table<>'tasks',owner_table,owner_id",
            [&self.repo],
        )?;
        if self.spoke {
            db.execute(
                "INSERT OR IGNORE INTO plan_unsent(repo,owner_table,owner_id,field)
                 SELECT ?1,owner_table,owner_id,'' FROM publish",
                [&self.repo],
            )?;
        }
        Ok(())
    }
}
