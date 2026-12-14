//! The old tree migration filed children at the root when their Wave had
//! another repository ID. Those children are already on the right channel,
//! so publishing the moved Wave alone cannot protect their parent on pull.
use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension, Row};

use super::{evidence, offline, Mapping, ReconcileError, ReconcileOptions, Result};

#[derive(Debug, Default, PartialEq, Eq)]
pub struct FieldReport {
    pub parents: usize,
    pub ends: usize,
    pub reasons: usize,
}

/// Queue only missing fields on the canonical spoke. Both the repaired hub
/// and its rollback copy are read-only. No Work or frozen page is rewritten.
pub fn reoffer_spoke_fields(
    options: &ReconcileOptions<'_>,
    original: &Path,
    machine_db: &Path,
) -> Result<FieldReport> {
    offline(options, machine_db, Some(original), |spoke| {
        let old = evidence(original)?;
        let hub = evidence(options.peer_db.ok_or(ReconcileError::SpokeProof)?)?;
        let from = options.from.as_str();
        let to = options.to.as_str();
        let prior = Mapping::read(&old, from, to)?;
        let repaired = Mapping::read(&hub, from, to)?;
        if prior.spoke || repaired.spoke || prior.repo != repaired.repo {
            return Err(ReconcileError::SpokeProof);
        }
        prior.validate(&old)?;
        prior.prove(&old, spoke)?;
        repaired.verify_locator(&hub)?;
        if prior.prove(&old, &hub)?.local_only != 0 {
            return Err(ReconcileError::SpokeProof);
        }
        let machine = |db: &Connection| -> Result<String> {
            Ok(db.query_row("SELECT id FROM machines WHERE is_local=1", [], |r| r.get(0))?)
        };
        let peer = machine(&hub)?;
        let sender = machine(spoke)?;
        if machine(&old)? != peer || sender == peer {
            return Err(ReconcileError::SpokeProof);
        }
        let (repo, seen): (String, i64) = spoke
            .query_row(
                "SELECT r.repo,c.seen_seq FROM repository_plans r JOIN plan_carriers c USING(repo)
             WHERE r.id=?1 AND r.selected AND c.carrier='hub' AND c.peer=?2 AND c.bootstrapped
               AND NOT c.replay_before_upload AND c.seen_seq IS NOT NULL
               AND NOT EXISTS(SELECT 1 FROM plan_outgoing WHERE repository_id=?1 AND hub_id<>?2)",
                [to, &peer],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or(ReconcileError::SpokeProof)?;
        prior.check_channels(spoke)?;
        let (report, offers) = missing_fields(&old, &hub, spoke, &repo, from, to)?;
        if offers.is_empty() {
            return Ok((report, None));
        }
        // Delivery may be followed by an intentional clear. Never use the
        // old evidence to refill it after either side has advanced.
        let receipt = |db: &Connection| {
            db.query_row(
                "SELECT seq FROM plan_received WHERE repository_id=?1 AND sender_machine=?2",
                [to, &sender],
                |r| r.get::<_, i64>(0),
            )
            .optional()
        };
        let last: i64 =
            old.query_row("SELECT coalesce(max(seq),0) FROM plan_changes", [], |r| {
                r.get(0)
            })?;
        if seen > last || receipt(&old)? != receipt(&hub)? {
            return Err(ReconcileError::SpokeProof);
        }
        Ok((
            report,
            Some(move |db: &Connection| {
                let mut queue = db.prepare(
                    "INSERT INTO plan_unsent(repo,owner_table,owner_id,field)
                     VALUES(?1,'tasks',?2,?3)",
                )?;
                for (id, field) in offers {
                    if queue.execute(params![repo, id, field])? != 1 {
                        return Err(ReconcileError::Verification("plan_unsent"));
                    }
                }
                Ok(())
            }),
        ))
    })
}

#[derive(PartialEq)]
struct Fields {
    parent: String,
    state: Option<String>,
    end: Option<i64>,
    reason: Option<String>,
}

impl Fields {
    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            parent: row.get(0)?,
            state: row.get(1)?,
            end: row.get(2)?,
            reason: row.get(3)?,
        })
    }
}

type Offers = Vec<(String, &'static str)>;

fn missing_fields(
    old: &Connection,
    hub: &Connection,
    spoke: &Connection,
    repo: &str,
    from: &str,
    to: &str,
) -> Result<(FieldReport, Offers)> {
    // Match work_records::read's wire seconds. Never treat an unparseable
    // completion date as evidence of a missing end.
    let columns = "t.parent_task_id,t.planning_state,coalesce(t.abandoned_at,unixepoch(t.planning_completed_at)),t.abandon_reason";
    let mut original = old.prepare(&format!(
        "SELECT {columns},t.id,w.id,t.planning_completed_at IS NULL
         FROM tasks t LEFT JOIN projects p ON p.id=t.project_id
         LEFT JOIN tasks w ON w.id=p.wave_id AND w.sync_channel=?2 AND w.short_name IS NOT NULL AND t.short_name IS NULL
         WHERE t.sync_channel=?1 AND t.id<>?1"
    ))?;
    let mut current = hub.prepare(&format!(
        "SELECT {columns},t.planning_completed_at IS NULL FROM tasks t WHERE t.id=?1 AND t.sync_channel=?2"
    ))?;
    let mut local = spoke.prepare(&format!(
        "SELECT {columns},p.short_name IS NOT NULL AND p.sync_channel=?2
         FROM tasks t LEFT JOIN tasks p ON p.id=t.parent_task_id
         WHERE t.id=?1 AND t.sync_channel=?2 AND t.repository_id=?2"
    ))?;
    let mut pending = spoke.prepare(
        "SELECT 1 FROM plan_unsent WHERE repo=?1 AND owner_table='tasks' AND owner_id=?2 AND field=?3"
    )?;
    let mut offers = Vec::new();
    let mut report = FieldReport::default();
    let mut conflicts = 0;
    let mut rows = original.query([to, from])?;
    while let Some(row) = rows.next()? {
        let id: String = row.get(4)?;
        let key = [id.as_str(), to];
        let Some((local_fields, named)) = local
            .query_row(key, |r| Ok((Fields::read(r)?, r.get::<_, bool>(4)?)))
            .optional()?
        else {
            continue;
        };
        let (hub_fields, no_completion) = current
            .query_row(key, |r| Ok((Fields::read(r)?, r.get::<_, bool>(4)?)))
            .optional()?
            .ok_or(ReconcileError::SpokeProof)?;
        if hub_fields == local_fields {
            continue;
        }
        let before = Fields::read(row)?;
        if hub_fields != before {
            conflicts += 1;
            continue;
        }
        let mut offer = |field, count: &mut usize| -> Result<()> {
            if !pending.exists([repo, &id, field])? {
                offers.push((id.clone(), field));
                *count += 1;
            }
            Ok(())
        };
        if hub_fields.parent != local_fields.parent {
            let wave: Option<String> = row.get(5)?;
            if hub_fields.parent != to || !named || wave.as_ref() != Some(&local_fields.parent) {
                conflicts += 1;
                continue;
            }
            offer("parent_id", &mut report.parents)?;
        }
        if hub_fields.state != local_fields.state {
            // A queued status transition owns its own end evidence.
            if !pending.exists([repo, &id, "status"])? && !pending.exists([repo, &id, ""])? {
                conflicts += 1;
            }
            continue;
        }
        if hub_fields.end != local_fields.end {
            if hub_fields.end.is_some() || !no_completion || !row.get::<_, bool>(6)? {
                conflicts += 1;
                continue;
            }
            offer("ended_at", &mut report.ends)?;
        }
        if hub_fields.reason != local_fields.reason {
            if hub_fields.reason.is_some() || local_fields.end.is_none() {
                conflicts += 1;
                continue;
            }
            offer("end_reason", &mut report.reasons)?;
        }
    }
    if conflicts != 0 {
        return Err(ReconcileError::Conflict {
            table: "tasks",
            reason: "unconfirmed parent or conflicting end evidence",
            count: conflicts,
        });
    }
    Ok((report, offers))
}
