//! SQLite persistence for watched-landing CI recovery incidents and the
//! admission of the repairs they own.

use rusqlite::{params, types::Type, OptionalExtension};
use time::OffsetDateTime;

use crate::graph_process::{Execution, ExecutionStart};
use crate::pr_landing::{PrLanding, PrLandingId};
use crate::records::CiIncidentReportRow;
use crate::work::task::{CiIncident, TaskId, TaskPrId};
use crate::{StoreError, StoreResult};
use loopflow_model::id::{LfProcessId, LfSessionId};

fn timestamp(value: OffsetDateTime) -> i64 {
    value.unix_timestamp_nanos() as i64
}

fn datetime(index: usize, value: i64) -> rusqlite::Result<OffsetDateTime> {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(value)).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(index, Type::Integer, Box::new(error))
    })
}

fn optional_datetime(index: usize, value: Option<i64>) -> rusqlite::Result<Option<OffsetDateTime>> {
    value.map(|value| datetime(index, value)).transpose()
}

fn map_incident_report_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<CiIncidentReportRow> {
    let failure_set_json: String = row.get(7)?;
    let failure_set = serde_json::from_str(&failure_set_json).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(7, Type::Text, Box::new(error))
    })?;
    Ok(CiIncidentReportRow {
        incident: CiIncident {
            identity: row.get(0)?,
            landing_id: row.get::<_, Option<String>>(1)?.map(PrLandingId::from_raw),
            task_id: row.get::<_, Option<String>>(2)?.map(TaskId::from_raw),
            pr_id: row.get::<_, Option<String>>(3)?.map(TaskPrId::from_raw),
            repo: row.get(4)?,
            pr_number: row.get::<_, i64>(5)? as u32,
            failed_head_sha: row.get(6)?,
            failure_set,
            provider_completed_at: optional_datetime(8, row.get(8)?)?,
            poll_observed_at: optional_datetime(9, row.get(9)?)?,
            webhook_received_at: optional_datetime(10, row.get(10)?)?,
            claimed_landing_generation: row
                .get::<_, Option<i64>>(11)?
                .map(|generation| generation as u64),
            responded_at: optional_datetime(12, row.get(12)?)?,
            green_at: optional_datetime(13, row.get(13)?)?,
            merged_at: optional_datetime(14, row.get(14)?)?,
            blocked_at: optional_datetime(15, row.get(15)?)?,
            blocked_reason: row.get(16)?,
            created_at: datetime(17, row.get(17)?)?,
            updated_at: datetime(18, row.get(18)?)?,
            repaired_head_sha: row.get(19)?,
        },
        wave: row.get(20)?,
        task: None,
        task_status: row.get(21)?,
        task_started_at: optional_datetime(22, row.get(22)?)?,
        human_assisted: row.get::<_, i64>(23)? != 0,
    })
}

fn require_repair_ownership(
    tx: &rusqlite::Transaction<'_>,
    landing: &PrLanding,
) -> StoreResult<()> {
    if let Some(task) = &landing.task_id {
        if !super::task_ownership::owned_in(tx, task)? {
            return Err(StoreError::InvalidAuthority(
                "Task is unassigned; CI repair waits for `lf task claim`".into(),
            ));
        }
    }
    Ok(())
}

#[derive(Debug)]
pub struct SessionRepair {
    pub identity: String,
    pub session: LfSessionId,
    pub agent: Option<loopflow_model::id::AgentProcessId>,
}

impl super::SqliteStore {
    pub fn observe_ci_incident(&self, incident: &CiIncident) -> StoreResult<()> {
        let failure_set = serde_json::to_string(&incident.failure_set)?;
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "INSERT INTO ci_incidents (
                identity, landing_id, task_id, pull_request_id, repo, pr_number,
                failed_head_sha, failure_set_json, provider_completed_at,
                poll_observed_at, webhook_received_at, claimed_landing_generation,
                responded_at, green_at, merged_at, blocked_at, blocked_reason,
                created_at, updated_at, repaired_head_sha
             ) SELECT ?1, ?2, ?3, COALESCE(?4, (SELECT p.id FROM pr_landings l
                    JOIN pull_requests p ON p.workspace_id=l.workspace_id
                    WHERE l.id=?2 AND p.github_number=?6
                    ORDER BY p.historical, p.created_at DESC, p.id DESC LIMIT 1)),
                ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12,
                ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20
             WHERE ?2 IS NULL OR EXISTS(
                 SELECT 1 FROM pr_landings WHERE id=?2 AND superseded_at IS NULL
             )
             ON CONFLICT(identity) DO UPDATE SET
                landing_id=COALESCE(ci_incidents.landing_id, excluded.landing_id),
                task_id=COALESCE(ci_incidents.task_id, excluded.task_id),
                pull_request_id=COALESCE(ci_incidents.pull_request_id, excluded.pull_request_id),
                provider_completed_at=CASE
                    WHEN ci_incidents.provider_completed_at IS NULL THEN excluded.provider_completed_at
                    WHEN excluded.provider_completed_at IS NULL THEN ci_incidents.provider_completed_at
                    ELSE MIN(ci_incidents.provider_completed_at, excluded.provider_completed_at)
                END,
                poll_observed_at=CASE
                    WHEN ci_incidents.poll_observed_at IS NULL THEN excluded.poll_observed_at
                    WHEN excluded.poll_observed_at IS NULL THEN ci_incidents.poll_observed_at
                    ELSE MIN(ci_incidents.poll_observed_at, excluded.poll_observed_at)
                END,
                webhook_received_at=CASE
                    WHEN ci_incidents.webhook_received_at IS NULL THEN excluded.webhook_received_at
                    WHEN excluded.webhook_received_at IS NULL THEN ci_incidents.webhook_received_at
                    ELSE MIN(ci_incidents.webhook_received_at, excluded.webhook_received_at)
                END,
                updated_at=MAX(ci_incidents.updated_at, excluded.updated_at)",
            params![
                incident.identity,
                incident.landing_id.as_ref().map(PrLandingId::as_str),
                incident.task_id.as_ref().map(TaskId::as_str),
                incident.pr_id.as_ref().map(TaskPrId::as_str),
                incident.repo,
                i64::from(incident.pr_number),
                incident.failed_head_sha,
                failure_set,
                incident.provider_completed_at.map(timestamp),
                incident.poll_observed_at.map(timestamp),
                incident.webhook_received_at.map(timestamp),
                incident.claimed_landing_generation.map(|value| value as i64),
                incident.responded_at.map(timestamp),
                incident.green_at.map(timestamp),
                incident.merged_at.map(timestamp),
                incident.blocked_at.map(timestamp),
                incident.blocked_reason,
                timestamp(incident.created_at),
                timestamp(incident.updated_at),
                incident.repaired_head_sha,
            ],
        )?;
        Ok(())
    }

    pub fn record_ci_response(
        &self,
        identity: &str,
        landing_id: &PrLandingId,
        generation: u64,
        responded_at: OffsetDateTime,
    ) -> StoreResult<bool> {
        let at = timestamp(responded_at);
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(conn.execute(
            "UPDATE ci_incidents
             SET claimed_landing_generation=?3,
                 responded_at=?4,
                 updated_at=MAX(updated_at, ?4)
             WHERE identity=?1 AND landing_id=?2 AND responded_at IS NULL
               AND EXISTS (
                    SELECT 1 FROM pr_landings landing
                    WHERE landing.id=?2 AND landing.generation=?3 AND landing.superseded_at IS NULL
                      AND landing.state IN ('watching', 'repairing', 'blocked')
               )",
            params![identity, landing_id.as_str(), generation as i64, at],
        )? > 0)
    }

    pub fn mark_ci_incidents_green(
        &self,
        landing_id: &PrLandingId,
        generation: u64,
        green_at: OffsetDateTime,
    ) -> StoreResult<usize> {
        let at = timestamp(green_at);
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(conn.execute(
            "UPDATE ci_incidents
             SET green_at=COALESCE(green_at, ?3), updated_at=MAX(updated_at, ?3)
             WHERE landing_id=?1 AND green_at IS NULL
               AND EXISTS (
                    SELECT 1 FROM pr_landings landing
                    WHERE landing.id=?1 AND landing.generation=?2 AND landing.superseded_at IS NULL
                      AND landing.state IN ('watching', 'repairing')
               )",
            params![landing_id.as_str(), generation as i64, at],
        )?)
    }

    pub fn mark_ci_incidents_merged(
        &self,
        landing_id: &PrLandingId,
        generation: u64,
        merged_at: OffsetDateTime,
    ) -> StoreResult<usize> {
        let at = timestamp(merged_at);
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(conn.execute(
            "UPDATE ci_incidents
             SET merged_at=COALESCE(merged_at, ?3), updated_at=MAX(updated_at, ?3)
             WHERE landing_id=?1
               AND EXISTS (
                    SELECT 1 FROM pr_landings landing
                    WHERE landing.id=?1 AND landing.generation=?2 AND landing.superseded_at IS NULL
                      AND landing.state IN ('watching', 'repairing')
               )",
            params![landing_id.as_str(), generation as i64, at],
        )?)
    }

    pub fn mark_ci_incidents_blocked(
        &self,
        landing_id: &PrLandingId,
        generation: u64,
        blocked_at: OffsetDateTime,
        reason: &str,
    ) -> StoreResult<usize> {
        let at = timestamp(blocked_at);
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(conn.execute(
            "UPDATE ci_incidents
             SET blocked_at=COALESCE(blocked_at, ?3), blocked_reason=?4,
                 updated_at=MAX(updated_at, ?3)
             WHERE landing_id=?1 AND green_at IS NULL AND merged_at IS NULL
               AND EXISTS (
                    SELECT 1 FROM pr_landings landing
                    WHERE landing.id=?1 AND landing.generation=?2 AND landing.superseded_at IS NULL
                      AND landing.state IN ('watching', 'repairing')
               )",
            params![landing_id.as_str(), generation as i64, at, reason],
        )?)
    }

    /// Each unsettled repair for this PR, as its incident and run, newest first.
    pub fn pr_repair_processes(
        &self,
        repo: &str,
        pr_number: u32,
    ) -> StoreResult<Vec<(String, Execution)>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut statement = conn.prepare(&format!(
            "SELECT identity,{REPAIR_RUN} FROM ci_incidents
             WHERE repo=?1 AND pr_number=?2
               AND repair_lf_process_id IS NOT NULL AND repair_finished_at IS NULL
             ORDER BY updated_at DESC"
        ))?;
        let rows = statement.query_map(params![repo, i64::from(pr_number)], |row| {
            Ok((row.get(0)?, read_repair_run(row, 1)?))
        })?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(StoreError::from)
    }

    /// Only the latest attempt of each incident is retained.
    pub fn pr_repair_lifetimes(
        &self,
        repo: &str,
        pr_number: u32,
    ) -> StoreResult<Vec<RepairLifetime>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut statement = conn.prepare(&format!(
            "SELECT {REPAIR_RUN},COALESCE(repair_finished_at,green_at/1000000000,merged_at/1000000000)
             FROM ci_incidents WHERE repo=?1 AND pr_number=?2
               AND (repair_lf_process_id IS NOT NULL OR repair_session_id IS NOT NULL)"
        ))?;
        let rows = statement.query_map(params![repo, i64::from(pr_number)], |row| {
            if row.get_ref(0)?.data_type() == Type::Null {
                Ok(RepairLifetime::Session {
                    started_at: row.get(1)?,
                    ended_at: row.get(6)?,
                })
            } else {
                read_repair_run(row, 0).map(RepairLifetime::Process)
            }
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn ci_incidents_since(
        &self,
        since: OffsetDateTime,
        wave: Option<&str>,
        repo: Option<&str>,
    ) -> StoreResult<Vec<CiIncidentReportRow>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        // One snapshot that only reads: a savepoint, not the write lock.
        let conn = conn.savepoint()?;
        let mut statement = conn.prepare(&format!(
            "SELECT
                ci.identity, ci.landing_id, ci.task_id, ci.pull_request_id,
                ci.repo, ci.pr_number, ci.failed_head_sha, ci.failure_set_json,
                ci.provider_completed_at, ci.poll_observed_at, ci.webhook_received_at,
                ci.claimed_landing_generation, ci.responded_at, ci.green_at,
                ci.merged_at, ci.blocked_at, ci.blocked_reason, ci.created_at,
                ci.updated_at, ci.repaired_head_sha,
                w.slug,
                CASE WHEN ts.id IS NOT NULL THEN {task_state} END,
                (SELECT min(o.at) * 1000000000 FROM task_ownership o
                 WHERE o.task_id=ci.task_id AND o.kind IN ('claim','recorded')),
                EXISTS (
                    SELECT 1 FROM task_events event
                    JOIN steers direction ON direction.id=json_extract(event.kind_json, '$.steer_id')
                    WHERE event.task_id=ci.task_id
                      AND json_extract(event.kind_json, '$.kind')='steer'
                      AND json_extract(direction.author, '$.kind') IN ('user','named')
                      AND event.created_at * 1000000000 >= CASE
                          WHEN ci.poll_observed_at IS NULL THEN COALESCE(ci.webhook_received_at, ci.created_at)
                          WHEN ci.webhook_received_at IS NULL THEN ci.poll_observed_at
                          ELSE MIN(ci.poll_observed_at, ci.webhook_received_at)
                      END
                      AND event.created_at * 1000000000 <= COALESCE(ci.green_at, ci.merged_at, 9223372036854775807)
                )
             FROM ci_incidents ci
             LEFT JOIN tasks ts ON ts.id=ci.task_id
             LEFT JOIN projects p ON p.id=ts.project_id
             LEFT JOIN wave_addresses w ON w.id=p.wave_id
             WHERE COALESCE(ci.provider_completed_at, ci.poll_observed_at,
                            ci.webhook_received_at, ci.created_at) >= ?1
               AND (?2 IS NULL OR w.slug=?2)
               AND (?3 IS NULL OR ci.repo=?3)
             ORDER BY COALESCE(ci.provider_completed_at, ci.poll_observed_at,
                               ci.webhook_received_at, ci.created_at) DESC",
            task_state = super::durable::task_state_sql("ts")
        ))?;
        let rows = statement.query_map(
            params![timestamp(since), wave, repo],
            map_incident_report_row,
        )?;
        let mut incidents = rows.collect::<Result<Vec<_>, _>>()?;
        let mut labels = std::collections::HashMap::new();
        for row in &mut incidents {
            row.task = row
                .incident
                .task_id
                .as_ref()
                .map(|id| super::children::cached_short_task_id(&conn, &mut labels, id))
                .transpose()?
                .flatten();
        }
        Ok(incidents)
    }
}

// ---- Repair admission

#[derive(Debug)]
pub struct RepairReservation {
    /// The run holding the reservation: the launcher until its ci-fix run
    /// takes it over. Its end is when the attempt was settled.
    pub run: Option<Execution>,
    pub retries: u32,
    pub conclusion: Option<String>,
}

/// A repair's run, from the incident's `repair_*` columns.
const REPAIR_RUN: &str = "repair_lf_process_id,repair_started_at,repair_finished_at,\
    repair_pid,repair_os_started_at,repair_error";

fn read_repair_run(row: &rusqlite::Row<'_>, at: usize) -> rusqlite::Result<Execution> {
    Ok(Execution {
        id: row.get(at)?,
        // A repair a released lf reserved before its Process row has no start.
        started_at: row.get::<_, Option<i64>>(at + 1)?.unwrap_or_default(),
        ended_at: row.get(at + 2)?,
        pid: row.get(at + 3)?,
        os_started_at: row.get(at + 4)?,
        exit_code: None,
        error: row.get(at + 5)?,
    })
}

#[derive(Debug)]
pub enum RepairLifetime {
    Process(Execution),
    Session {
        started_at: i64,
        ended_at: Option<i64>,
    },
}

/// One repair attempt for a CI incident, as its row records it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepairAttempt {
    /// No repair responded yet, or one is still starting or running.
    Open,
    HandedOff,
    /// Keep the old steer and its owner, but allow immediate reassignment.
    Released,
    /// The attempt concluded, or its startup exhausted its retries.
    Finished {
        /// Unix seconds.
        ended_at: i64,
    },
}

impl super::SqliteStore {
    /// `None` when no incident row has this identity yet.
    pub fn repair_attempt(
        &self,
        identity: &str,
        startup_retries: u32,
    ) -> StoreResult<Option<RepairAttempt>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(conn
            .query_row(
                "SELECT repair_conclusion IS NOT NULL
                     OR (responded_at IS NOT NULL AND repair_lf_process_id IS NULL AND repair_session_id IS NULL)
                     OR (repair_lf_process_id IS NOT NULL AND repair_finished_at IS NOT NULL AND repair_retries >= ?2),
                     COALESCE(repair_finished_at, responded_at / 1000000000, updated_at / 1000000000),
                     repair_session_id IS NOT NULL AND repair_lf_process_id IS NULL,
                     repair_finished_at IS NOT NULL OR green_at IS NOT NULL OR merged_at IS NOT NULL
                 FROM ci_incidents WHERE identity=?1",
                params![identity, startup_retries],
                |row| {
                    Ok(if row.get::<_, bool>(0)? {
                        RepairAttempt::Finished {
                            ended_at: row.get(1)?,
                        }
                    } else if row.get::<_, bool>(2)? {
                        if row.get::<_, bool>(3)? {
                            RepairAttempt::Released
                        } else {
                            RepairAttempt::HandedOff
                        }
                    } else {
                        RepairAttempt::Open
                    })
                },
            )
            .optional()?)
    }

    pub fn repair_reservation(&self, identity: &str) -> StoreResult<RepairReservation> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(conn.query_row(
            &format!("SELECT repair_retries,repair_conclusion,repair_lf_process_id IS NOT NULL,{REPAIR_RUN}
                 FROM ci_incidents WHERE identity=?1"),
            [identity],
            |row| {
                Ok(RepairReservation {
                    retries: row.get(0)?,
                    conclusion: row.get(1)?,
                    run: if row.get(2)? { Some(read_repair_run(row, 3)?) } else { None },
                })
            },
        )?)
    }

    /// Claim and enqueue together. A failed marker write or conflicting steer
    /// must leave the incident available for the next check.
    pub fn record_session_repair(
        &self,
        identity: &str,
        landing: &PrLanding,
        session: &LfSessionId,
        text: &str,
        now: OffsetDateTime,
    ) -> StoreResult<bool> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        require_repair_ownership(&tx, landing)?;
        let live_workspace = super::pr_landings::LANDING_WORKSPACE_LIVE;
        let changed = tx.execute(
            &format!(
                "UPDATE ci_incidents SET repair_session_id=?3,repair_lf_process_id=NULL,
                repair_started_at=?4,repair_finished_at=NULL,repair_error=NULL,
                repair_pid=NULL,repair_os_started_at=NULL,claimed_landing_generation=?5,
                responded_at=COALESCE(responded_at,?6),updated_at=MAX(updated_at,?6)
              WHERE identity=?1 AND landing_id=?2 AND repair_conclusion IS NULL
                AND repair_session_id IS NULL
                AND (repair_lf_process_id IS NULL OR repair_finished_at IS NOT NULL)
                AND EXISTS (SELECT 1 FROM pr_landings WHERE id=?2 AND generation=?5
                    AND supervisor_process_id=?7 AND superseded_at IS NULL
                    AND state IN ('watching','repairing') AND {live_workspace})"
            ),
            params![
                identity,
                landing.id.as_str(),
                session.as_str(),
                now.unix_timestamp(),
                landing.generation as i64,
                timestamp(now),
                landing.supervisor.as_ref().map(|s| s.process_id)
            ],
        )?;
        if changed == 0 {
            return Ok(false);
        }
        super::steers::save_in(
            &tx,
            ("session", session.as_str()),
            &format!("ci-fix:{}", landing.id),
            identity,
            &loopflow_model::durable::Author::Named("lf land".into()),
            crate::steer::SteerMessage::unkeyed(text, crate::steer::SteerDeliveryMode::AfterTurn),
        )?;
        tx.commit()?;
        Ok(true)
    }

    pub fn session_repair_checks(
        &self,
        landing: &PrLanding,
        session: &LfSessionId,
    ) -> StoreResult<Option<Vec<String>>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let checks: Option<String> = conn
            .query_row(
                "SELECT failure_set_json FROM ci_incidents
             WHERE landing_id=?1 AND failed_head_sha=?2 AND repair_session_id=?3
               AND repair_lf_process_id IS NULL AND repair_finished_at IS NULL
               AND green_at IS NULL AND merged_at IS NULL
             ORDER BY created_at DESC LIMIT 1",
                params![landing.id.as_str(), landing.observed_head_sha, session],
                |row| row.get(0),
            )
            .optional()?;
        Ok(checks.map(|json| serde_json::from_str(&json)).transpose()?)
    }

    pub fn pr_session_repairs(
        &self,
        repo: &str,
        pr_number: u32,
    ) -> StoreResult<Vec<SessionRepair>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut statement = conn.prepare(
            "SELECT i.identity,i.repair_session_id,a.agent_process_id FROM ci_incidents i
             LEFT JOIN agent_sessions a ON a.id=i.repair_session_id
               AND a.completed_at IS NULL AND a.agent_ended_at IS NULL
             WHERE i.repo=?1 AND i.pr_number=?2
             AND repair_session_id IS NOT NULL AND repair_lf_process_id IS NULL
             AND repair_finished_at IS NULL AND green_at IS NULL AND merged_at IS NULL",
        )?;
        let rows = statement.query_map(params![repo, pr_number], |row| {
            Ok(SessionRepair {
                identity: row.get(0)?,
                session: row.get(1)?,
                agent: row.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn close_session_repair(
        &self,
        identity: &str,
        session: &LfSessionId,
        now: OffsetDateTime,
    ) -> StoreResult<()> {
        self.conn.lock().expect("store mutex poisoned").execute(
            "UPDATE ci_incidents SET repair_finished_at=?3,repair_error='Session closed before publishing',
                updated_at=MAX(updated_at,?4)
             WHERE identity=?1 AND repair_session_id=?2 AND repair_lf_process_id IS NULL
               AND repair_finished_at IS NULL",
            params![identity,session.as_str(),now.unix_timestamp(),timestamp(now)],
        )?;
        Ok(())
    }

    pub fn settle_session_repairs_for_new_head(
        &self,
        landing: &PrLanding,
        head: &str,
        now: OffsetDateTime,
    ) -> StoreResult<()> {
        self.conn.lock().expect("store mutex poisoned").execute(
            "UPDATE ci_incidents SET repair_finished_at=?3,repair_conclusion='published',
                repaired_head_sha=?2,updated_at=MAX(updated_at,?4)
             WHERE landing_id=?1 AND failed_head_sha<>?2 AND repair_session_id IS NOT NULL
               AND repair_lf_process_id IS NULL AND repair_finished_at IS NULL
               AND EXISTS (SELECT 1 FROM pr_landings WHERE id=?1 AND generation=?5
                   AND supervisor_process_id=?6 AND superseded_at IS NULL)",
            params![
                landing.id.as_str(),
                head,
                now.unix_timestamp(),
                timestamp(now),
                landing.generation as i64,
                landing.supervisor.as_ref().map(|s| s.process_id)
            ],
        )?;
        Ok(())
    }

    /// Reserve an incident's repair for the running `process`; the run it
    /// launches takes the reservation over, and settlement records the
    /// Session it opened.
    pub fn reserve_repair(
        &self,
        identity: &str,
        landing: &PrLanding,
        process: &LfProcessId,
        start: &ExecutionStart,
        retry: bool,
    ) -> StoreResult<bool> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        require_repair_ownership(&tx, landing)?;
        let live_workspace = super::pr_landings::LANDING_WORKSPACE_LIVE;
        let changed = tx.execute(
            &format!("UPDATE ci_incidents SET repair_lf_process_id=?3,repair_session_id=NULL,
                 repair_retries=repair_retries+?4,repair_finished_at=NULL,repair_error=NULL,
                 claimed_landing_generation=?2,repair_started_at=?5,repair_pid=?6,repair_os_started_at=?7
                 WHERE identity=?1 AND landing_id=?8
                   AND (repair_session_id IS NULL OR repair_lf_process_id IS NOT NULL)
                   AND EXISTS (
                     SELECT 1 FROM pr_landings WHERE id=?8 AND generation=?2 AND supervisor_process_id IS ?9 AND superseded_at IS NULL
                     AND state IN ('watching','repairing','blocked') AND {live_workspace}
                 )"),
            params![identity,landing.generation as i64,process.as_str(),retry,start.started_at,start.pid,start.os_started_at,landing.id.as_str(),landing.supervisor.as_ref().map(|s| s.process_id)],
        )? == 1;
        if changed {
            tx.commit()?;
        }
        Ok(changed)
    }

    /// The ci-fix run `worker`, started as `pid`, takes over `launcher`'s
    /// reservation.
    pub fn handoff_repair(
        &self,
        identity: &str,
        launcher: &LfProcessId,
        worker: &LfProcessId,
        start: &ExecutionStart,
    ) -> StoreResult<bool> {
        Ok(self.conn.lock().expect("store mutex poisoned").execute("UPDATE ci_incidents SET repair_lf_process_id=?3,responded_at=COALESCE(responded_at,?4),
                repair_started_at=?5,repair_pid=?6,repair_os_started_at=?7
            WHERE identity=?1 AND repair_lf_process_id=?2 AND repair_finished_at IS NULL", params![identity,launcher.as_str(),worker.as_str(),time::OffsetDateTime::now_utc().unix_timestamp_nanos() as i64,start.started_at,start.pid,start.os_started_at])? == 1)
    }

    /// A worker can exit just after acknowledging, before its launcher has
    /// handed off the reservation. Neither write settles the repair.
    pub fn record_repair_error(
        &self,
        identity: &str,
        worker: &LfProcessId,
        launcher: Option<&LfProcessId>,
        error: &str,
    ) -> StoreResult<()> {
        self.conn.lock().expect("store mutex poisoned").execute(
            "UPDATE ci_incidents SET repair_error=?4 WHERE identity=?1
             AND repair_lf_process_id IN (?2,?3) AND repair_finished_at IS NULL",
            params![identity, worker, launcher, error],
        )?;
        Ok(())
    }

    /// Settle an exited run: its Session, if any, and its conclusion or the
    /// reason it reached none. The run's exit already completed the Session.
    pub fn finish_repair(
        &self,
        identity: &str,
        process: &LfProcessId,
        session: Option<&str>,
        error: Option<&str>,
        conclusion: Option<&str>,
    ) -> StoreResult<()> {
        // A run another check already settled matches no row.
        self.conn.lock().expect("store mutex poisoned").execute("UPDATE ci_incidents SET repair_finished_at=?3,repair_error=?4,repair_conclusion=?5,repair_session_id=?6,repair_pid=NULL,repair_os_started_at=NULL WHERE identity=?1 AND repair_lf_process_id=?2 AND repair_finished_at IS NULL",params![identity,process.as_str(),time::OffsetDateTime::now_utc().unix_timestamp(),error,conclusion,session])?;
        Ok(())
    }
}
