//! SQLite persistence for finite pull-request delivery checks.

use std::path::PathBuf;

use loopflow_model::id::{LfProcessId, WorkspaceId};
use rusqlite::{params, types::Type, OptionalExtension, TransactionBehavior};
use time::OffsetDateTime;

use crate::pr_landing::{
    LandingPlacement, LandingSupervisor, PrLanding, PrLandingId, PrLandingState,
};
use crate::work::task::TaskId;
use crate::{StoreError, StoreResult};

fn timestamp(value: OffsetDateTime) -> i64 {
    value.unix_timestamp()
}

fn datetime(index: usize, value: i64) -> rusqlite::Result<OffsetDateTime> {
    OffsetDateTime::from_unix_timestamp(value).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(index, Type::Integer, Box::new(error))
    })
}

fn invalid_column(
    index: usize,
    error: impl std::error::Error + Send + Sync + 'static,
) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(index, Type::Text, Box::new(error))
}

fn map_landing(row: &rusqlite::Row<'_>) -> rusqlite::Result<PrLanding> {
    let generation = row.get::<_, i64>(10)? as u64;
    let placement = match row.get::<_, Option<String>>(11)?.as_deref() {
        None => None,
        Some("local") => Some(LandingPlacement::Local),
        Some(value) => {
            return Err(invalid_column(
                11,
                crate::pr_landing::PrLandingDataError::InvalidInvariant(format!(
                    "invalid stored landing placement: {value}"
                )),
            ))
        }
    };
    let supervisor = match placement {
        Some(placement) => Some(LandingSupervisor {
            placement,
            process_id: row.get::<_, i64>(13)? as u32,
            heartbeat_at: datetime(14, row.get(14)?)?,
        }),
        None => None,
    };
    let state = row
        .get::<_, String>(9)?
        .parse()
        .map_err(|error| invalid_column(9, error))?;
    let repair_wait = match row.get::<_, Option<String>>(20)? {
        Some(on) => Some(crate::pr_landing::RepairWait {
            on,
            since: datetime(21, row.get(21)?)?,
        }),
        None => None,
    };
    Ok(PrLanding {
        repair_wait,
        id: PrLandingId::from_raw(row.get::<_, String>(0)?),
        repo: row.get(1)?,
        pr_number: row.get::<_, i64>(2)? as u32,
        worktree: PathBuf::from(row.get::<_, String>(3)?),
        branch: row.get(4)?,
        task_id: row.get::<_, Option<String>>(5)?.map(TaskId::from_raw),
        requested_head_sha: row.get(6)?,
        observed_head_sha: row.get(7)?,
        merge_commit: row.get(8)?,
        state,
        generation,
        supervisor,
        blocked_reason: row.get(15)?,
        created_at: datetime(16, row.get(16)?)?,
        updated_at: datetime(17, row.get(17)?)?,
        workspace_id: row.get::<_, Option<String>>(18)?.map(WorkspaceId::from_raw),
        superseded_at: row
            .get::<_, Option<i64>>(19)?
            .map(|at| datetime(19, at))
            .transpose()?,
    })
}

const LANDING_COLUMNS: &str = "
    id, repo, pr_number, worktree, branch, task_id,
    requested_head_sha, observed_head_sha, merge_commit, state, generation,
    supervisor_placement, supervisor_machine_id,
    supervisor_process_id, supervisor_heartbeat_at,
    blocked_reason, created_at, updated_at, workspace_id, superseded_at,
    repair_waiting_on, repair_waiting_since";

// For legacy receipts without a Workspace the landing generation remains the
// only fence. A bound receipt also loses authority when its checkout ends or
// is claimed by different Work, even between Git observation and the write.
pub(super) const LANDING_WORKSPACE_LIVE: &str = "
    (pr_landings.workspace_id IS NULL OR EXISTS (
        SELECT 1 FROM workspaces w WHERE w.id=pr_landings.workspace_id AND w.ended_at IS NULL
        AND w.path=pr_landings.worktree AND w.branch=pr_landings.branch AND w.work_id IS pr_landings.task_id
    ))";

pub(super) fn workspace_landings_in(
    conn: &rusqlite::Connection,
    prs: &[(WorkspaceId, u32)],
) -> StoreResult<std::collections::HashMap<WorkspaceId, PrLanding>> {
    let prs = serde_json::to_string(prs)?;
    let mut query = conn.prepare_cached(&format!(
        "SELECT {LANDING_COLUMNS} FROM pr_landings WHERE id IN (
             SELECT (SELECT id FROM pr_landings
                     WHERE workspace_id=json_extract(value,'$[0]')
                       AND pr_number=json_extract(value,'$[1]') AND superseded_at IS NULL
                     ORDER BY updated_at DESC, id DESC LIMIT 1)
             FROM json_each(?1)
         )",
    ))?;
    let rows = query.query_map([prs], |row| {
        Ok((
            WorkspaceId::from_raw(row.get::<_, String>("workspace_id")?),
            map_landing(row)?,
        ))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn rearm(
    conn: &rusqlite::Connection,
    existing: &PrLanding,
    request: &PrLanding,
) -> StoreResult<PrLanding> {
    if existing.state == PrLandingState::Blocked {
        conn.execute(
            "UPDATE pr_landings
             SET state='watching', generation=generation+1, blocked_reason=NULL,
                 supervisor_placement=NULL, supervisor_machine_id=NULL,
                 supervisor_process_id=NULL, supervisor_heartbeat_at=NULL,
                 repair_waiting_on=NULL, repair_waiting_since=NULL,
                 worktree=?2, branch=?3
             WHERE id=?1",
            params![
                existing.id.as_str(),
                request.worktree.display().to_string(),
                request.branch
            ],
        )?;
    }
    // An active supervisor keeps its checkout and OS lock through a repair.
    conn.execute(
        "UPDATE pr_landings
         SET requested_head_sha=?2, updated_at=?3, workspace_id=COALESCE(workspace_id,?4)
         WHERE id=?1",
        params![
            existing.id.as_str(),
            request.requested_head_sha,
            timestamp(request.updated_at),
            request.workspace_id.as_ref().map(WorkspaceId::as_str),
        ],
    )?;
    Ok(conn.query_row(
        &format!("SELECT {LANDING_COLUMNS} FROM pr_landings WHERE id=?1"),
        [existing.id.as_str()],
        map_landing,
    )?)
}

impl super::SqliteStore {
    pub fn release_pr_landing(&self, landing: &PrLanding) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "UPDATE pr_landings SET supervisor_placement=NULL, supervisor_machine_id=NULL,
             supervisor_process_id=NULL, supervisor_heartbeat_at=NULL
             WHERE id=?1 AND generation=?2 AND supervisor_process_id=?3 AND superseded_at IS NULL",
            params![
                landing.id.as_str(),
                landing.generation as i64,
                landing.supervisor.as_ref().map(|s| s.process_id)
            ],
        )?;
        Ok(())
    }

    pub fn repair_landing_for_caller(
        &self,
        process: &LfProcessId,
        session: &loopflow_model::id::LfSessionId,
    ) -> StoreResult<Option<PrLandingId>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(conn
            .query_row(
                "SELECT landing_id FROM ci_incidents
             WHERE repair_lf_process_id=?1 AND landing_id IS NOT NULL
             UNION ALL
             SELECT i.landing_id FROM ci_incidents i JOIN pr_landings l ON l.id=i.landing_id
             WHERE i.repair_session_id=?2 AND i.repair_finished_at IS NULL
               AND i.green_at IS NULL AND i.merged_at IS NULL AND l.superseded_at IS NULL
               AND l.state IN ('watching','repairing') LIMIT 1",
                [process.as_str(), session.as_str()],
                |row| row.get::<_, String>(0).map(PrLandingId::from_raw),
            )
            .optional()?)
    }

    pub fn start_or_join_pr_landing(
        &self,
        landing: &PrLanding,
        repair_of: Option<&PrLandingId>,
    ) -> StoreResult<PrLanding> {
        landing
            .validate()
            .map_err(|error| StoreError::InvalidData(error.to_string()))?;
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(id) = &landing.workspace_id {
            let workspace =
                super::workspaces::live_workspace_in(&transaction, id)?.filter(|workspace| {
                    workspace.path == landing.worktree
                        && workspace.branch == landing.branch
                        && workspace.work_id == landing.task_id
                });
            if workspace.is_none() {
                return Err(StoreError::InvalidAuthority(format!(
                    "Workspace {id} no longer owns the requested landing checkout"
                )));
            }
        }
        let find = |predicate: &str| -> StoreResult<Option<PrLanding>> {
            Ok(transaction
                .query_row(
                    &format!(
                        "SELECT {LANDING_COLUMNS} FROM pr_landings
                     WHERE repo=?1 AND pr_number=?2 AND superseded_at IS NULL {predicate}"
                    ),
                    params![landing.repo, i64::from(landing.pr_number)],
                    map_landing,
                )
                .optional()?)
        };
        let existing = match find("AND state IN ('watching','repairing')")? {
            Some(active) => Some(active),
            None => find("ORDER BY created_at DESC, rowid DESC LIMIT 1")?,
        }
        .filter(|existing| !existing.state.is_terminal());
        if let Some(id) = repair_of {
            if existing.as_ref().is_none_or(|existing| &existing.id != id) {
                return Err(StoreError::InvalidAuthority(format!(
                    "CI repair no longer owns landing {id}"
                )));
            }
        }
        if let Some(existing) = existing {
            if existing.task_id != landing.task_id {
                return Err(StoreError::InvalidData(format!(
                    "active landing {} belongs to a different Task identity",
                    existing.id
                )));
            }
            // A joined request never transfers a supervisor to a different
            // checkout. A legacy receipt can gain the ID only at its old location.
            if existing.workspace_id.is_some() && existing.workspace_id != landing.workspace_id
                || existing.workspace_id.is_none()
                    && landing.workspace_id.is_some()
                    && (existing.worktree != landing.worktree || existing.branch != landing.branch)
            {
                return Err(StoreError::InvalidAuthority(format!(
                    "active landing {} belongs to a different Workspace",
                    existing.id
                )));
            }
            if repair_of.is_some() || existing.requested_head_sha == landing.requested_head_sha {
                let joined = rearm(&transaction, &existing, landing)?;
                transaction.commit()?;
                return Ok(joined);
            }
            // Keep the last observation and requested head on the old receipt.
            // Revoking the claim and inserting its replacement commit together.
            transaction.execute(
                "UPDATE pr_landings
                 SET superseded_at=?2, generation=generation+1,
                     supervisor_placement=NULL, supervisor_machine_id=NULL,
                     supervisor_process_id=NULL, supervisor_heartbeat_at=NULL
                 WHERE id=?1",
                params![existing.id.as_str(), timestamp(landing.created_at)],
            )?;
        } else if let Some(existing) = transaction
            .query_row(
                &format!(
                    "SELECT {LANDING_COLUMNS} FROM pr_landings
                     WHERE repo=?1 AND pr_number=?2 AND requested_head_sha=?3 AND workspace_id IS ?4
                       AND superseded_at IS NULL AND state IN ('merged','closed')
                     ORDER BY created_at DESC LIMIT 1"
                ),
                params![
                    landing.repo,
                    i64::from(landing.pr_number),
                    landing.requested_head_sha,
                    landing.workspace_id.as_ref().map(WorkspaceId::as_str),
                ],
                map_landing,
            )
            .optional()?
        {
            transaction.commit()?;
            return Ok(existing);
        }
        transaction.execute(
            "INSERT INTO pr_landings (
                id, repo, pr_number, worktree, branch, task_id,
                requested_head_sha, observed_head_sha, state, generation, created_at, updated_at, workspace_id
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11, ?12)",
            params![
                landing.id.as_str(),
                landing.repo,
                i64::from(landing.pr_number),
                landing.worktree.display().to_string(),
                landing.branch,
                landing.task_id.as_ref().map(TaskId::as_str),
                landing.requested_head_sha,
                landing.observed_head_sha,
                landing.state.as_str(),
                landing.generation as i64,
                timestamp(landing.created_at),
                landing.workspace_id.as_ref().map(WorkspaceId::as_str),
            ],
        )?;
        transaction.commit()?;
        Ok(landing.clone())
    }

    pub fn get_pr_landing(&self, landing_id: &PrLandingId) -> StoreResult<Option<PrLanding>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.query_row(
            &format!("SELECT {LANDING_COLUMNS} FROM pr_landings WHERE id=?1"),
            [landing_id.as_str()],
            map_landing,
        )
        .optional()
        .map_err(StoreError::from)
    }
    pub fn claim_pr_landing(
        &self,
        landing_id: &PrLandingId,
        expected_generation: u64,
        claim: &LandingSupervisor,
        stale_before: OffsetDateTime,
    ) -> StoreResult<Option<PrLanding>> {
        if claim.process_id == 0 {
            return Err(StoreError::InvalidData(
                "landing supervisor process id cannot be zero".to_string(),
            ));
        }
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = transaction
            .query_row(
                &format!("SELECT {LANDING_COLUMNS} FROM pr_landings WHERE id=?1"),
                [landing_id.as_str()],
                map_landing,
            )
            .optional()?;
        let Some(current) = current else {
            transaction.commit()?;
            return Ok(None);
        };
        if current.superseded_at.is_some()
            || current.state.is_terminal()
            || current.generation != expected_generation
        {
            transaction.commit()?;
            return Ok(None);
        }
        let stale = current
            .supervisor
            .as_ref()
            .is_some_and(|owner| owner.heartbeat_at <= stale_before);
        if current.supervisor.is_some() && !stale {
            transaction.commit()?;
            return Ok(None);
        }
        let generation = if stale {
            expected_generation.checked_add(1).ok_or_else(|| {
                StoreError::InvalidData("landing generation is exhausted".to_string())
            })?
        } else {
            expected_generation
        };
        let now = claim.heartbeat_at;
        let changed = transaction.execute(
            &format!(
                "UPDATE pr_landings
                 SET generation=?2, supervisor_placement=?3, supervisor_machine_id=?4,
                     supervisor_process_id=?5, supervisor_heartbeat_at=?6, updated_at=?6
                 WHERE id=?1 AND generation=?7 AND state IN ('watching', 'repairing', 'blocked')
                   AND superseded_at IS NULL AND {LANDING_WORKSPACE_LIVE}"
            ),
            params![
                landing_id.as_str(),
                generation as i64,
                claim.placement.storage_str(),
                Option::<String>::None,
                i64::from(claim.process_id),
                timestamp(now),
                expected_generation as i64,
            ],
        )?;
        let claimed = if changed == 1 {
            transaction.query_row(
                &format!("SELECT {LANDING_COLUMNS} FROM pr_landings WHERE id=?1"),
                [landing_id.as_str()],
                map_landing,
            )?
        } else {
            transaction.commit()?;
            return Ok(None);
        };
        transaction.commit()?;
        Ok(Some(claimed))
    }

    pub fn update_pr_landing(&self, landing: &PrLanding) -> StoreResult<bool> {
        landing
            .validate()
            .map_err(|error| StoreError::InvalidData(error.to_string()))?;
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(conn.execute(
            &format!(
                "UPDATE pr_landings
                 SET state=?3, observed_head_sha=?4, merge_commit=?5,
                     blocked_reason=?6,
                     supervisor_heartbeat_at=?7, updated_at=?7,
                     repair_waiting_on=?8, repair_waiting_since=?9
                 WHERE id=?1 AND generation=?2 AND supervisor_process_id IS ?10
                   AND state IN ('watching', 'repairing', 'blocked') AND superseded_at IS NULL AND {LANDING_WORKSPACE_LIVE}"
            ),
            params![
                landing.id.as_str(),
                landing.generation as i64,
                landing.state.as_str(),
                landing.observed_head_sha,
                landing.merge_commit,
                landing.blocked_reason,
                timestamp(landing.updated_at),
                landing.repair_wait.as_ref().map(|wait| &wait.on),
                landing.repair_wait.as_ref().map(|wait| timestamp(wait.since)),
                landing.supervisor.as_ref().map(|s| s.process_id),
            ],
        )? == 1)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use rusqlite::params;
    use time::OffsetDateTime;

    use crate::pr_landing::{
        LandingPlacement, LandingSupervisor, NewPrLanding, PrLanding, PrLandingState,
    };
    use crate::sqlite::SqliteStore;
    use crate::work::task::TaskId;

    fn landing(now: OffsetDateTime) -> PrLanding {
        PrLanding::new(
            NewPrLanding {
                repo: "loopflowstudio/loopflow".to_string(),
                pr_number: 248,
                worktree: PathBuf::from("/tmp/loopflow.make-pr-landing-a-watched"),
                branch: "jack/make-pr-landing-a-watched".to_string(),
                task_id: None,
                workspace_id: None,
                requested_head_sha: "head-a".to_string(),
            },
            now,
        )
        .unwrap()
    }

    fn store() -> (tempfile::TempDir, SqliteStore) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("registry.db");
        let store = crate::test_fixture::open(&path).unwrap();
        (directory, store)
    }

    #[test]
    fn session_repair_claim_and_after_turn_steer_commit_together() {
        use crate::sqlite::ci_incidents::RepairAttempt;
        use loopflow_model::id::{LfProcessId, LfSessionId};
        let (_home, store, adapter) = crate::test_fixture::steer();
        let session = LfSessionId::from("session");
        store
            .record_native_turn(&adapter, "native", false, None)
            .unwrap();
        let now = OffsetDateTime::now_utc();
        let created = store.start_or_join_pr_landing(&landing(now), None).unwrap();
        let claimed = store
            .claim_pr_landing(
                &created.id,
                1,
                &LandingSupervisor {
                    placement: LandingPlacement::Local,
                    process_id: 41,
                    heartbeat_at: now,
                },
                now - time::Duration::minutes(1),
            )
            .unwrap()
            .unwrap();
        let observe = |identity: &str| {
            let conn = store.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO ci_incidents(identity,landing_id,repo,pr_number,failed_head_sha,
                     failure_set_json,poll_observed_at,created_at,updated_at)
                 VALUES(?4,?1,?2,?3,'head-a','[]',1,1,1)",
                params![
                    claimed.id.as_str(),
                    claimed.repo,
                    claimed.pr_number,
                    identity
                ],
            )
            .unwrap();
        };
        observe("incident");
        let hand_over =
            |text| store.record_session_repair("incident", &claimed, &session, text, now);
        let open = || {
            store
                .pr_session_repairs(&claimed.repo, claimed.pr_number)
                .unwrap()
        };
        assert!(hand_over("").is_err());
        assert!(open().is_empty());
        assert!(hand_over("Fix the check").unwrap());
        assert!(!hand_over("Fix the check").unwrap());
        let repairs = open();
        assert_eq!(repairs.len(), 1);
        assert_eq!(repairs[0].identity, "incident");
        assert_eq!(repairs[0].session, session);
        assert_eq!(
            store.repair_attempt("incident", 0).unwrap(),
            Some(RepairAttempt::HandedOff)
        );
        let caller = || {
            store
                .repair_landing_for_caller(&LfProcessId::new(), &session)
                .unwrap()
        };
        assert_eq!(caller(), Some(claimed.id.clone()));
        assert!(store
            .claim_session_steers(&adapter, "native")
            .unwrap()
            .0
            .is_empty());
        assert!(store
            .claim_wake_steers(&adapter, Some("native"), true)
            .unwrap()
            .0
            .is_empty());
        store
            .record_native_turn(&adapter, "native", true, Some(0))
            .unwrap();
        let (steers, remaining) = store
            .claim_wake_steers(&adapter, Some("native"), true)
            .unwrap();
        assert_eq!((steers.len(), remaining), (1, 0));
        assert_eq!(steers[0].source, format!("ci-fix:{}", claimed.id));
        assert_eq!(steers[0].revision, "incident");
        store
            .settle_session_repairs_for_new_head(&claimed, "head-b", now)
            .unwrap();
        assert!(open().is_empty());
        assert_eq!(caller(), None);
        let retracted = |revision| {
            let steer = store
                .steer_by_source(&steers[0].source, revision)
                .unwrap()
                .unwrap();
            store
                .saved_steer(&steer.id)
                .unwrap()
                .unwrap()
                .retracted_at
                .is_some()
        };
        assert!(!retracted("incident"));
        assert_eq!(
            store.repair_attempt("incident", 0).unwrap(),
            Some(RepairAttempt::Finished {
                ended_at: now.unix_timestamp()
            })
        );

        observe("another");
        store
            .record_session_repair("another", &claimed, &session, "Fix the next check", now)
            .unwrap();
        let reserve = || {
            store
                .reserve_repair(
                    "another",
                    &claimed,
                    &LfProcessId::new(),
                    &crate::graph_process::ExecutionStart::reserved(now.unix_timestamp()),
                    false,
                )
                .unwrap()
        };
        assert!(!reserve());
        store
            .close_session_repair("another", &session, now)
            .unwrap();
        assert!(retracted("another"));
        assert_eq!(
            store.repair_attempt("another", 0).unwrap(),
            Some(RepairAttempt::Released)
        );
        assert!(!reserve());
        assert_eq!(
            store
                .pr_repair_lifetimes(&claimed.repo, claimed.pr_number)
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn clean_release_preserves_wait_and_fences_previous_supervisor() {
        let (_directory, store) = store();
        let now = OffsetDateTime::from_unix_timestamp(100).unwrap();
        let created = store.start_or_join_pr_landing(&landing(now), None).unwrap();
        let claim = |process_id| {
            store
                .claim_pr_landing(
                    &created.id,
                    1,
                    &LandingSupervisor {
                        placement: LandingPlacement::Local,
                        process_id,
                        heartbeat_at: now,
                    },
                    now - time::Duration::minutes(1),
                )
                .unwrap()
                .unwrap()
        };
        let mut first = claim(41);
        first.repair_wait = Some(crate::pr_landing::RepairWait {
            on: "Graph run 1".into(),
            since: now,
        });
        assert!(store.update_pr_landing(&first).unwrap());
        store.release_pr_landing(&first).unwrap();
        let mut second = claim(42);
        assert_eq!(second.repair_wait, first.repair_wait);
        first.repair_wait = None;
        assert!(!store.update_pr_landing(&first).unwrap());
        store.release_pr_landing(&first).unwrap();
        second.repair_wait = None;
        assert!(store.update_pr_landing(&second).unwrap());
        store.release_pr_landing(&second).unwrap();
        assert!(claim(43).repair_wait.is_none());
    }

    #[test]
    fn landing_claims_join_and_fence_stale_generations() {
        let (_directory, store) = store();
        let now = OffsetDateTime::now_utc();
        let candidate = landing(now);
        let created = store.start_or_join_pr_landing(&candidate, None).unwrap();
        let joined = store.start_or_join_pr_landing(&landing(now), None).unwrap();
        assert_eq!(joined.id, created.id);

        let local = LandingSupervisor {
            placement: LandingPlacement::Local,
            process_id: 41,
            heartbeat_at: now,
        };
        let claimed = store
            .claim_pr_landing(&created.id, 1, &local, now - time::Duration::minutes(1))
            .unwrap()
            .unwrap();
        assert_eq!(claimed.generation, 1);
        assert!(store
            .claim_pr_landing(
                &created.id,
                1,
                &LandingSupervisor {
                    placement: LandingPlacement::Local,
                    process_id: 42,
                    heartbeat_at: now,
                },
                now - time::Duration::minutes(1),
            )
            .unwrap()
            .is_none());

        let replacement = store
            .claim_pr_landing(
                &created.id,
                1,
                &LandingSupervisor {
                    placement: LandingPlacement::Local,
                    process_id: 42,
                    heartbeat_at: now + time::Duration::minutes(2),
                },
                now + time::Duration::minutes(1),
            )
            .unwrap()
            .unwrap();
        assert_eq!(replacement.generation, 2);
        let mut stale = claimed;
        stale.state = PrLandingState::Merged;
        stale.merge_commit = Some("merge-a".to_string());
        assert!(!store.update_pr_landing(&stale).unwrap());
        let mut merged = replacement;
        merged.state = PrLandingState::Merged;
        merged.merge_commit = Some("merge-a".to_string());
        assert!(store.update_pr_landing(&merged).unwrap());

        let same_head = store.start_or_join_pr_landing(&landing(now), None).unwrap();
        assert_eq!(same_head.id, created.id);
        let mut next_head = landing(now);
        next_head.requested_head_sha = "head-b".to_string();
        next_head.observed_head_sha = "head-b".to_string();
        let next_head = store.start_or_join_pr_landing(&next_head, None).unwrap();
        assert_ne!(next_head.id, created.id);
    }

    #[test]
    fn workspace_landing_keeps_each_settled_head_and_refuses_a_reused_path() {
        let (_directory, store) = store();
        let now = OffsetDateTime::now_utc();
        let repo = crate::test_fixture::repository(&store, "/tmp/loopflow");
        let mut first = landing(now);
        let place = |candidate: &PrLanding| {
            store
                .reserve_workspace(
                    &repo,
                    &candidate.worktree,
                    &candidate.branch,
                    "base",
                    "feature",
                    None,
                )
                .unwrap()
                .id
        };
        let workspace = place(&first);
        first.workspace_id = Some(workspace.clone());
        let first = store.start_or_join_pr_landing(&first, None).unwrap();
        assert_eq!(first.workspace_id.as_ref(), Some(&workspace));
        let supervisor = LandingSupervisor {
            placement: LandingPlacement::Local,
            process_id: 41,
            heartbeat_at: now,
        };
        let mut settled = store
            .claim_pr_landing(
                &first.id,
                first.generation,
                &supervisor,
                now - time::Duration::minutes(1),
            )
            .unwrap()
            .unwrap();
        settled.state = PrLandingState::Closed;
        assert!(store.update_pr_landing(&settled).unwrap());

        let mut next = landing(now + time::Duration::seconds(1));
        next.workspace_id = Some(workspace.clone());
        next.requested_head_sha = "head-b".into();
        next.observed_head_sha = "head-b".into();
        let next = store.start_or_join_pr_landing(&next, None).unwrap();
        let saved_next = store.get_pr_landing(&next.id).unwrap().unwrap();
        {
            let conn = store.conn.lock().unwrap();
            let plan: String = conn.query_row(
                "EXPLAIN QUERY PLAN SELECT id FROM pr_landings WHERE workspace_id=?1 AND pr_number=?2 AND superseded_at IS NULL
                 ORDER BY updated_at DESC, id DESC LIMIT 1",
                params![workspace.as_str(), next.pr_number],
                |row| row.get(3),
            ).unwrap();
            assert!(
                plan.starts_with("SEARCH") && plan.contains("pr_landings_workspace_pr"),
                "{plan}"
            );
        }
        assert_ne!(next.id, first.id);
        assert_eq!(next.workspace_id, first.workspace_id);
        assert!(!store.update_pr_landing(&settled).unwrap());

        let incident = "github:ci:proof:head-b";
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO ci_incidents(identity,landing_id,repo,pr_number,failed_head_sha,
                                      failure_set_json,poll_observed_at,created_at,updated_at)
             VALUES(?1,?2,?3,?4,'head-b',json_array('check'),1,1,1)",
                params![incident, next.id.as_str(), next.repo, next.pr_number],
            )
            .unwrap();
        let reserve = || {
            store
                .reserve_repair(
                    incident,
                    &next,
                    &loopflow_model::id::LfProcessId::new(),
                    &crate::graph_process::ExecutionStart::reserved(now.unix_timestamp()),
                    false,
                )
                .unwrap()
        };
        assert!(reserve());
        let claimed = store
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT landing_id, claimed_landing_generation FROM ci_incidents WHERE identity=?1",
                [incident],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
            )
            .unwrap();
        assert_eq!(claimed, (next.id.to_string(), next.generation as i64));
        assert!(store.end_unowned_workspace(&workspace).unwrap());
        assert!(!reserve());
        assert!(!store.update_pr_landing(&next).unwrap());
        assert!(store
            .claim_pr_landing(&next.id, next.generation, &supervisor, now)
            .unwrap()
            .is_none());
        let mut replacement = landing(now);
        replacement.workspace_id = Some(place(&replacement));
        let error = store
            .start_or_join_pr_landing(&replacement, None)
            .unwrap_err();
        assert!(error.to_string().contains("different Workspace"), "{error}");
        assert_eq!(store.get_pr_landing(&next.id).unwrap().unwrap(), saved_next);
    }

    #[test]
    fn joining_active_landing_refreshes_head_and_preserves_task_placement() {
        let (_directory, store) = store();
        store
            .conn
            .lock()
            .unwrap()
            .execute_batch("PRAGMA foreign_keys=OFF")
            .unwrap();
        let now = OffsetDateTime::now_utc();
        let mut initial = landing(now);
        initial.task_id = Some(TaskId::new());
        let created = store.start_or_join_pr_landing(&initial, None).unwrap();

        let mut revised = initial;
        revised.requested_head_sha = "head-b".to_string();
        revised.observed_head_sha = "head-b".to_string();
        revised.worktree = PathBuf::from("/tmp/another-checkout");
        revised.branch = "another-local-branch".to_string();
        let joined = store
            .start_or_join_pr_landing(&revised, Some(&created.id))
            .unwrap();

        assert_eq!(joined.id, created.id);
        assert_eq!(joined.task_id, created.task_id);
        assert_eq!(joined.requested_head_sha, "head-b");
        assert_eq!(joined.worktree, created.worktree);
        assert_eq!(joined.branch, created.branch);
    }

    #[test]
    fn concurrent_retries_resume_one_blocked_landing_and_fence_its_old_owner() {
        let (_directory, store) = store();
        let now = OffsetDateTime::now_utc();
        let mut candidate = landing(now);
        let created = store.start_or_join_pr_landing(&candidate, None).unwrap();
        let claim = LandingSupervisor {
            placement: LandingPlacement::Local,
            process_id: 41,
            heartbeat_at: now,
        };
        let mut old = store
            .claim_pr_landing(&created.id, 1, &claim, now - time::Duration::minutes(1))
            .unwrap()
            .unwrap();
        old.state = PrLandingState::Blocked;
        old.blocked_reason = Some("provider credential revoked".to_string());
        assert!(store.update_pr_landing(&old).unwrap());

        candidate.worktree = PathBuf::from("/tmp/resumed-checkout");
        candidate.branch = "resumed-local-branch".to_string();

        let barrier = std::sync::Barrier::new(2);
        let retries = std::thread::scope(|scope| {
            let retry = || {
                barrier.wait();
                store.start_or_join_pr_landing(&candidate, None).unwrap()
            };
            let first = scope.spawn(retry);
            let second = scope.spawn(retry);
            [first.join().unwrap(), second.join().unwrap()]
        });
        for resumed in &retries {
            assert_eq!(resumed.id, old.id);
            assert_eq!(resumed.generation, old.generation + 1);
            assert_eq!(resumed.state, PrLandingState::Watching);
            assert!(resumed.blocked_reason.is_none());
            assert!(resumed.supervisor.is_none());
            assert_eq!(resumed.worktree, candidate.worktree);
            assert_eq!(resumed.branch, candidate.branch);
        }
        assert!(!store.update_pr_landing(&old).unwrap());
        let generation = retries[0].generation;
        assert!(store
            .claim_pr_landing(
                &old.id,
                generation,
                &claim,
                now - time::Duration::minutes(1)
            )
            .unwrap()
            .is_some());
        assert!(store
            .claim_pr_landing(
                &old.id,
                generation,
                &claim,
                now - time::Duration::minutes(1)
            )
            .unwrap()
            .is_none());
    }
}
