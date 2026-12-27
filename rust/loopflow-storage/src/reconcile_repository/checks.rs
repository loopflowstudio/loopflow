use loopflow_model::id::WorkId;
use rusqlite::{params, Connection, OptionalExtension};

use super::{Mapping, ProofSummary, ReconcileError, Result};

// These references keep the Work ID. A reference to the locator itself has
// no unambiguous destination, so it must be resolved before the move.
const ROOT_REFERENCES: &[(&str, &str)] = &[
    ("work_links", "work_id"),
    ("workspaces", "work_id"),
    ("workspaces", "stack_parent_work_id"),
    ("work_memories", "owner_id"),
    ("work_settings", "work_id"),
    ("local_work_settings", "work_id"),
    ("work_local", "work_id"),
    ("work_moves", "work_id"),
    ("work_attend_receipts", "work_id"),
    ("usage_daily_rollups", "work_id"),
    ("usage_hourly_rollups", "work_id"),
    ("task_comments", "task_id"),
    ("task_ownership", "task_id"),
    ("task_creation_intents", "task_id"),
    ("task_events", "task_id"),
    ("task_update_readings", "task_id"),
    ("task_auto", "task_id"),
    ("task_changes", "task_id"),
    ("task_summaries", "task_id"),
    ("task_retirements", "task_id"),
    ("task_primary_sessions", "task_id"),
    ("task_state_deliveries", "task_id"),
    ("task_linear_ingested_comments", "task_id"),
    ("task_linear_observations", "task_id"),
    ("tracker_actions", "work_id"),
    ("tracker_actions", "task_id"),
    ("runs", "task_id"),
    ("run_attempts", "task_id"),
    ("agent_sessions", "task_id"),
    ("steers", "task_id"),
    ("desktop_shells", "task_id"),
    ("pull_requests", "task_id"),
    ("pr_landings", "task_id"),
    ("ci_incidents", "task_id"),
    ("creation_receipts", "task_id"),
    ("session_events", "task_id"),
    ("session_inputs", "task_id"),
];

pub(super) fn counts(db: &Connection) -> Result<Vec<usize>> {
    [
        "tasks",
        "work_links",
        "workspaces",
        "task_creation_intents",
        "task_comments",
        "work_memories",
        "task_ownership",
        "tracker_actions",
        "runs",
        "agent_sessions",
        "pull_requests",
        "steers",
        "work_settings",
        "plan_carriers",
        "plan_received",
        "plan_outgoing",
    ]
    .into_iter()
    .map(|table| Ok(db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))?))
    .collect()
}

pub(super) fn reject(table: &'static str, reason: &'static str, count: usize) -> Result<()> {
    if count > 0 {
        return Err(ReconcileError::Conflict {
            table,
            reason,
            count,
        });
    }
    Ok(())
}

impl Mapping<'_> {
    pub(super) fn validate(&self, db: &Connection) -> Result<()> {
        let ids = [self.from, self.to];
        for (table, condition) in [
            ("plan_received", "repository_id=?1"),
            ("plan_outgoing", "repository_id=?1 AND page IS NOT NULL"),
            ("legacy_wave_imports", "repo_id=?1 OR work_id=?1"),
            ("creation_dispatches", "repository_id=?1 OR task_id=?1"),
            ("rental_repositories", "repository_id=?1"),
            ("tasks", "superseded_by_id=?1"),
        ] {
            let sql = format!("SELECT count(*) FROM {table} WHERE {condition}");
            reject(
                table,
                "references --from",
                db.query_row(&sql, [self.from], |r| r.get(0))?,
            )?;
        }
        for &(table, column) in ROOT_REFERENCES {
            let sql = format!("SELECT count(*) FROM {table} WHERE {column}=?1");
            reject(
                table,
                "state on the source root",
                db.query_row(&sql, [self.from], |r| r.get(0))?,
            )?;
        }
        let title = self
            .repo
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.repo);
        if !db.prepare(
            "SELECT 1 FROM tasks s JOIN tasks t ON t.id=?2 AND t.sync_channel=t.id
             WHERE s.id=?1 AND s.sync_channel=s.id AND s.parent_task_id=?3 AND s.issue_title=?4
               AND s.issue_identifier IS NULL AND coalesce(s.issue_description,'')=''
               AND s.short_name IS NULL AND s.project_id IS NULL AND s.external_issue_id IS NULL
               AND s.superseded_by_id IS NULL AND s.abandoned_at IS NULL AND s.abandon_reason IS NULL
               AND s.planning_rank=0 AND s.planning_assignee IS NULL AND s.planning_state='planned'
               AND s.planning_completed_at IS NULL AND s.planning_deleted_at IS NULL
               AND s.planning_branch_name IS NULL AND s.planning_pull_request IS NULL
               AND s.planning_due_date IS NULL AND s.planning_url IS NULL AND s.planning_team_id IS NULL"
        )?.exists(params![self.from, self.to, WorkId::PERSONAL_ROOT_ID, title])? {
            return reject("tasks", "missing root or authored state on the source root", 1);
        }
        for (table, reason, sql) in [
            ("tasks", "active sibling name",
             "SELECT count(*) FROM tasks s JOIN tasks t ON lower(s.short_name)=lower(t.short_name)
              WHERE s.parent_task_id=?1 AND t.parent_task_id=?2
              AND s.short_name IS NOT NULL AND s.abandoned_at IS NULL AND s.planning_completed_at IS NULL
              AND t.short_name IS NOT NULL AND t.abandoned_at IS NULL AND t.planning_completed_at IS NULL"),
            ("work_links", "active external key",
             "SELECT count(*) FROM work_links s JOIN work_links t USING(domain,provider,external_id)
              WHERE s.repo_id=?1 AND t.repo_id=?2 AND s.unlinked_at IS NULL AND t.unlinked_at IS NULL"),
            ("workspaces", "live workspace",
             "SELECT count(*) FROM workspaces s JOIN workspaces t USING(work_id)
              WHERE s.repo_id=?1 AND t.repo_id=?2 AND s.ended_at IS NULL AND t.ended_at IS NULL"),
            ("tasks", "project outside checkout",
             "SELECT count(*) FROM tasks t JOIN projects p ON p.id=t.project_id JOIN waves w ON w.id=p.wave_id
              JOIN repository_plans r ON r.id=t.sync_channel WHERE t.sync_channel IN (?1,?2) AND w.repo<>r.repo"),
            ("task_creation_intents", "project outside checkout",
             "SELECT count(*) FROM task_creation_intents i JOIN projects p ON p.id=i.project_id
              JOIN waves w ON w.id=p.wave_id JOIN repository_plans r ON r.id=i.repository_id
              WHERE i.repository_id IN (?1,?2) AND w.repo<>r.repo"),
            ("work_memories", "owner outside checkout",
             "SELECT count(*) FROM work_memories m JOIN tasks t ON t.id=m.owner_id
              JOIN repository_plans r ON r.id=t.sync_channel WHERE t.sync_channel IN (?1,?2) AND m.repo<>r.repo"),
            ("task_creation_intents", "parent outside repository",
             "SELECT count(*) FROM task_creation_intents i LEFT JOIN tasks t ON t.id=i.parent_task_id
              WHERE (i.repository_id IN (?1,?2) OR i.parent_task_id=?1)
              AND i.parent_task_id IS NOT NULL AND t.sync_channel IS NOT i.repository_id"),
        ] {
            reject(table, reason, db.query_row(sql, ids, |r| r.get(0))?)?;
        }
        self.check_channels(db)
    }

    pub(super) fn check_channels(&self, db: &Connection) -> Result<()> {
        reject(
            "tasks",
            "inconsistent sync channel",
            db.query_row(
                "SELECT count(*) FROM tasks WHERE repository_id IS NOT sync_channel",
                [],
                |r| r.get(0),
            )?,
        )?;
        let ids = [self.from, self.to];
        // Repository roots are themselves filed in Personal.
        reject(
            "tasks",
            "cross-repository parent",
            db.query_row(
                "SELECT count(*) FROM tasks t LEFT JOIN tasks p ON p.id=t.parent_task_id
             WHERE (t.sync_channel IN (?1,?2) OR p.sync_channel IN (?1,?2))
               AND t.id IS NOT t.sync_channel AND t.sync_channel IS NOT p.sync_channel",
                ids,
                |r| r.get(0),
            )?,
        )?;
        // A Workspace can be reserved before it has Work. Check every
        // assigned ID, including dangling references, on both sides.
        for (table, owner, channel) in [
            ("work_links", "work_id", "repo_id"),
            ("workspaces", "work_id", "repo_id"),
            ("task_creation_intents", "task_id", "repository_id"),
        ] {
            let sql = format!(
                "SELECT count(*) FROM {table} c LEFT JOIN tasks t ON t.id=c.{owner}
                 WHERE c.{owner} IS NOT NULL
                   AND (c.{channel} IN (?1,?2) OR t.sync_channel IN (?1,?2))
                   AND c.{channel} IS NOT t.sync_channel"
            );
            reject(
                table,
                "missing Work or wrong repository",
                db.query_row(&sql, ids, |r| r.get(0))?,
            )?;
        }
        if db.prepare("PRAGMA foreign_key_check")?.exists([])? {
            return Err(ReconcileError::Verification("foreign keys"));
        }
        Ok(())
    }

    pub(super) fn prove(&self, db: &Connection, peer: &Connection) -> Result<ProofSummary> {
        if !peer
            .prepare(
                "SELECT 1 FROM repository_plans r JOIN tasks t ON t.id=r.id
                 WHERE r.id=?1 AND r.selected=1 AND t.sync_channel=r.id",
            )?
            .exists([self.to])?
        {
            return Err(ReconcileError::InsufficientProof);
        }
        // Both connections hold snapshots. Probe the peer's primary and unique
        // keys only; never attach the peer to a writable connection.
        let mut owner = peer.prepare(
            "SELECT sync_channel IS ?2 AND id<>?2 AND repository_id IS ?2 FROM tasks WHERE id=?1",
        )?;
        let mut sibling = peer.prepare(
            "SELECT 1 FROM tasks WHERE parent_task_id=?1 AND lower(short_name)=lower(?2) AND id<>?3
             AND short_name IS NOT NULL AND abandoned_at IS NULL AND planning_completed_at IS NULL",
        )?;
        let mut work = db.prepare(
            "SELECT id,CASE WHEN parent_task_id=?1 AND abandoned_at IS NULL AND planning_completed_at IS NULL THEN short_name END
             FROM tasks WHERE sync_channel=?1 AND id<>?1")?;
        let mut rows = work.query([self.from])?;
        let mut proof = ProofSummary {
            shared: 0,
            local_only: 0,
        };
        let mut elsewhere = 0;
        let mut siblings = 0;
        while let Some(row) = rows.next()? {
            let id = row.get::<_, String>(0)?;
            match owner
                .query_row([&id, self.to], |r| r.get::<_, bool>(0))
                .optional()?
            {
                Some(true) => proof.shared += 1,
                Some(false) => elsewhere += 1,
                None => proof.local_only += 1,
            }
            if let Some(name) = row.get::<_, Option<String>>(1)? {
                siblings += usize::from(sibling.exists([self.to, &name, &id])?);
            }
        }
        reject(
            "tasks",
            "peer assigns Work to another repository or Personal",
            elsewhere,
        )?;
        if proof.shared == 0 {
            return Err(ReconcileError::InsufficientProof);
        }
        reject("tasks", "active sibling name on peer", siblings)?;
        let mut links = db.prepare(
            "SELECT domain,provider,external_id,work_id,id FROM work_links
             WHERE repo_id=?1 AND unlinked_at IS NULL",
        )?;
        let mut conflict = peer.prepare(
            "SELECT 1 FROM work_links WHERE repo_id=?1 AND domain=?2 AND provider=?3 AND external_id=?4
             AND unlinked_at IS NULL AND (work_id<>?5 OR id<>?6)
             UNION ALL SELECT 1 FROM work_links WHERE id=?6 AND (repo_id<>?1 OR work_id<>?5)")?;
        let mut rows = links.query([self.from])?;
        let mut collisions = 0;
        while let Some(row) = rows.next()? {
            collisions += usize::from(conflict.exists(params![
                self.to,
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ])?);
        }
        reject(
            "work_links",
            "peer link identity or active external key",
            collisions,
        )?;
        Ok(proof)
    }

    pub(super) fn verify_locator(&self, db: &Connection) -> Result<()> {
        if !db.prepare(
            "SELECT 1 FROM repository_plans s JOIN repository_plans t USING(repo)
             WHERE s.id=?1 AND t.id=?2 AND s.selected=0 AND t.selected=1
             AND NOT EXISTS(SELECT 1 FROM tasks WHERE (sync_channel=?1 AND id<>?1) OR parent_task_id=?1 OR superseded_by_id=?1)
             AND NOT EXISTS(SELECT 1 FROM work_links WHERE repo_id=?1)
             AND NOT EXISTS(SELECT 1 FROM workspaces WHERE repo_id=?1)
             AND NOT EXISTS(SELECT 1 FROM task_creation_intents WHERE repository_id=?1 OR parent_task_id=?1)
             AND NOT EXISTS(SELECT 1 FROM plan_changes WHERE owner_table='tasks' AND owner_id=?1)
             AND NOT EXISTS(SELECT 1 FROM plan_unsent WHERE owner_table='tasks' AND owner_id=?1)"
        )?.exists([self.from, self.to])? {
            return Err(ReconcileError::Verification("empty source locator"));
        }
        Ok(())
    }

    pub(super) fn verify_move(&self, db: &Connection, seq: i64) -> Result<()> {
        if db
            .prepare(
                "SELECT 1 FROM prior_work w LEFT JOIN tasks t ON t.id=w.id
             WHERE t.id IS NULL OR t.sync_channel IS NOT (CASE WHEN w.id=?1 THEN ?1 ELSE ?2 END)",
            )?
            .exists([self.from, self.to])?
        {
            return Err(ReconcileError::Verification("Work IDs"));
        }
        if db
            .prepare(
                "SELECT 1 FROM preserved_abandonments a LEFT JOIN tasks t ON t.id=a.id
             WHERE t.planning_completed_at IS NOT a.completed OR t.abandoned_at IS NOT a.ended
                OR t.abandon_reason IS NOT a.reason",
            )?
            .exists([])?
        {
            return Err(ReconcileError::Verification("completion and abandonment"));
        }
        if db
            .prepare(
                "SELECT 1 FROM publish p LEFT JOIN plan_changes c USING(owner_table,owner_id)
             WHERE c.seq IS NULL OR c.seq<=?1 OR c.repo<>?2 OR (?3 AND NOT EXISTS(
               SELECT 1 FROM plan_unsent u WHERE u.repo=?2 AND u.owner_table=p.owner_table
                 AND u.owner_id=p.owner_id AND u.field=''))",
            )?
            .exists(params![seq, self.repo, self.spoke])?
        {
            return Err(ReconcileError::Verification("publication"));
        }
        Ok(())
    }
}
