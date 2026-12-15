//! Move one proven repository alias on an offline copy. Never open a SqliteStore
//! here: opening a Machine can migrate, recover sessions and touch history.db.
use std::path::Path;

use loopflow_model::durable::RepositoryId;
use loopflow_model::id::WorkId;
use rusqlite::{Connection, OptionalExtension};

mod checks;
mod fields;
mod offline;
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
    pub preserve_spoke_abandonment: &'a [WorkId],
}

#[derive(Debug, PartialEq, Eq)]
pub struct ReconcileReport {
    pub spoke: bool,
    /// None when the source is already an empty locator.
    pub movement: Option<Movement>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ProofSummary {
    pub shared: usize,
    pub local_only: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Movement {
    pub proof: ProofSummary,
    pub work_links: usize,
    pub workspaces: usize,
    pub task_creation_intents: usize,
    pub published: usize,
    pub abandonments: usize,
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
    #[error("Work is planned on the hub and canceled on the spoke; review both copies before using --confirm-spoke-cancellation <WORK_ID>")]
    UnconfirmedCancellation,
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

struct Mapping<'a> {
    from: &'a str,
    to: &'a str,
    repo: String,
    spoke: bool,
    selected_source: bool,
}

impl<'a> Mapping<'a> {
    fn read(db: &Connection, options: &ReconcileOptions<'a>) -> Result<Self> {
        let from = options.from.as_str();
        let to = options.to.as_str();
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
    offline::repair(options, machine_db, None, |db| {
        let mapping = Mapping::read(db, options)?;
        let spoke = mapping.spoke;
        mapping.validate(db)?;
        if !mapping.selected_source
            && !db
                .prepare("SELECT 1 FROM tasks WHERE sync_channel=?1 AND id<>?1")?
                .exists([mapping.from])?
        {
            mapping.verify_locator(db)?;
            return Ok((
                ReconcileReport {
                    spoke,
                    movement: None,
                },
                None,
            ));
        }

        let peer = offline::evidence(options.peer_db.ok_or(ReconcileError::InsufficientProof)?)?;
        let proof = mapping.prove(db, &peer)?;
        if spoke {
            fields::check_spoke_upload(db, &peer, &mapping)?;
        }
        fields::stage_abandonments(db, &peer, &mapping, options.preserve_spoke_abandonment)?;
        let movement = Some(mapping.stage_publication(db, proof)?);
        Ok((
            ReconcileReport { spoke, movement },
            Some(move |db: &Connection| mapping.move_and_verify(db)),
        ))
    })
}

fn change_sequence(db: &Connection) -> rusqlite::Result<i64> {
    db.query_row("SELECT coalesce(max(seq),0) FROM plan_changes", [], |r| {
        r.get(0)
    })
}

impl Mapping<'_> {
    fn move_and_verify(&self, db: &Connection) -> Result<()> {
        let before = checks::counts(db)?;
        let seq = change_sequence(db)?;
        self.apply(db)?;
        self.check_channels(db)?;
        self.verify_locator(db)?;
        self.verify_move(db, seq)?;
        if checks::counts(db)? != before {
            return Err(ReconcileError::Verification("row counts"));
        }
        Ok(())
    }

    fn stage_publication(&self, db: &Connection, proof: ProofSummary) -> Result<Movement> {
        db.execute_batch(
            "CREATE TEMP TABLE prior_work(id TEXT PRIMARY KEY, moved INTEGER NOT NULL) WITHOUT ROWID;
             CREATE TEMP TABLE publish(owner_table TEXT,owner_id TEXT, PRIMARY KEY(owner_table,owner_id)) WITHOUT ROWID;"
        )?;
        db.execute(
            "INSERT INTO prior_work SELECT id,sync_channel=?1 AND id<>?1
             FROM tasks WHERE sync_channel IN (?1,?2)",
            [self.from, self.to],
        )?;
        let published = db.execute(
            "INSERT INTO publish
             SELECT 'tasks',id FROM prior_work WHERE moved
             UNION ALL SELECT 'tasks',id FROM preserved_abandonments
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
            checks::reject(table, "record queued for another checkout", count)?;
        }
        db.query_row(
            "SELECT (SELECT count(*) FROM work_links WHERE repo_id=?1),
                    (SELECT count(*) FROM workspaces WHERE repo_id=?1),
                    (SELECT count(*) FROM task_creation_intents WHERE repository_id=?1),
                    (SELECT count(*) FROM preserved_abandonments)",
            [self.from],
            |r| {
                Ok(Movement {
                    proof,
                    work_links: r.get(0)?,
                    workspaces: r.get(1)?,
                    task_creation_intents: r.get(2)?,
                    published,
                    abandonments: r.get(3)?,
                })
            },
        )
        .map_err(Into::into)
    }

    fn apply(&self, db: &Connection) -> Result<()> {
        // Keep task_session_membership from reassigning historical Sessions
        // while children and their Wave temporarily have different roots.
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
        db.execute(
            "UPDATE tasks SET abandoned_at=a.ended, abandon_reason=a.reason
             FROM preserved_abandonments a WHERE tasks.id=a.id",
            [],
        )?;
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
        crate::sqlite::plan_carriers::discard(db, &self.repo, "tasks", self.from)
            .map_err(|_| ReconcileError::Database)?;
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
