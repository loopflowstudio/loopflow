//! The old tree migration filed children at the root when their Wave had
//! another repository ID. Those children are already on the right channel,
//! so publishing the moved Wave alone cannot protect their parent on pull.
use std::path::Path;

use loopflow_model::id::WorkId;
use rusqlite::{params, Connection, OptionalExtension, Row};

use super::{change_sequence, checks, offline, Mapping, ReconcileError, ReconcileOptions, Result};

#[derive(Debug, Default, PartialEq, Eq)]
pub struct FieldReport {
    pub parents: usize,
    pub ends: usize,
    pub reasons: usize,
    pub cancellations: usize,
}

/// Queue only missing fields on the canonical spoke. Both the repaired hub
/// and its rollback copy are read-only. No Work or frozen page is rewritten.
pub fn reoffer_spoke_fields(
    options: &ReconcileOptions<'_>,
    original: &Path,
    confirmed_cancellations: &[WorkId],
    machine_db: &Path,
) -> Result<FieldReport> {
    offline::repair(options, machine_db, Some(original), |spoke| {
        let old = offline::evidence(original)?;
        let hub = offline::evidence(options.peer_db.ok_or(ReconcileError::SpokeProof)?)?;
        let prior = Mapping::read(&old, options)?;
        let repaired = Mapping::read(&hub, options)?;
        if prior.spoke || repaired.spoke || prior.repo != repaired.repo {
            return Err(ReconcileError::SpokeProof);
        }
        prior.validate(&old)?;
        prior.prove(&old, spoke)?;
        repaired.check_channels(&hub)?;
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
        let to = prior.to;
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
        let (report, offers) = missing_fields(
            &old,
            &hub,
            spoke,
            &repo,
            seen,
            &prior,
            confirmed_cancellations,
        )?;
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
        if seen > change_sequence(&old)? || receipt(&old)? != receipt(&hub)? {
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

// Match work_records::read's wire seconds.
const COLUMNS: &str = "t.parent_task_id,t.planning_state,coalesce(t.abandoned_at,unixepoch(t.planning_completed_at)),t.abandon_reason";

// A spoke publishes moved records in full. Unlike a hub move there is no
// later field election to protect the other copy before that upload.
pub(super) fn check_spoke_upload(spoke: &Connection, hub: &Connection, from: &str) -> Result<()> {
    let mut local = spoke.prepare(&format!(
        "SELECT {COLUMNS},t.id FROM tasks t WHERE t.sync_channel=?1 AND t.id<>?1"
    ))?;
    let mut peer = hub.prepare(&format!(
        "SELECT {COLUMNS},t.planning_completed_at IS NOT NULL FROM tasks t WHERE t.id=?1"
    ))?;
    let mut rows = local.query([from])?;
    let mut conflicts = 0;
    while let Some(row) = rows.next()? {
        let id: String = row.get(4)?;
        let Some((remote, completion)) = peer
            .query_row([id], |r| Ok((Fields::read(r)?, r.get::<_, bool>(4)?)))
            .optional()?
        else {
            continue;
        };
        let local = Fields::read(row)?;
        if local.state != remote.state
            || (remote.end.is_some() && local.end != remote.end)
            || (remote.reason.is_some() && local.reason != remote.reason)
            || (completion && remote.end.is_none())
        {
            conflicts += 1;
        }
    }
    checks::reject(
        "tasks",
        "spoke upload would overwrite hub lifecycle evidence",
        conflicts,
    )
}

type Offers = Vec<(String, &'static str)>;

fn missing_fields(
    old: &Connection,
    hub: &Connection,
    spoke: &Connection,
    repo: &str,
    seen: i64,
    prior: &Mapping<'_>,
    confirmed_cancellations: &[WorkId],
) -> Result<(FieldReport, Offers)> {
    let to = prior.to;
    // A switch exposes the entire target. On an already selected channel
    // a moved Wave, an unseen hub change or even a pending title edit can
    // still bring back a full record on pull. Leave idle siblings alone.
    let mut original = old.prepare(&format!(
        "SELECT {COLUMNS},t.id,w.id,t.planning_completed_at IS NULL,t.sync_channel=?2,
                ?3 OR t.sync_channel=?2 OR w.id IS NOT NULL OR EXISTS(
                    SELECT 1 FROM plan_changes c WHERE c.owner_table='tasks' AND c.owner_id=t.id AND c.seq>?4)
         FROM tasks t LEFT JOIN projects p ON p.id=t.project_id
         LEFT JOIN tasks w ON w.id=p.wave_id AND w.sync_channel=?2 AND w.short_name IS NOT NULL AND t.short_name IS NULL
         WHERE t.sync_channel IN (?1,?2) AND t.id<>t.sync_channel"
    ))?;
    let mut current = hub.prepare(&format!(
        "SELECT {COLUMNS},t.planning_completed_at IS NULL FROM tasks t WHERE t.id=?1 AND t.sync_channel=?2"
    ))?;
    let mut local = spoke.prepare(&format!(
        "SELECT {COLUMNS},p.short_name IS NOT NULL AND p.sync_channel=?2,t.abandoned_at IS NOT NULL,
                EXISTS(SELECT 1 FROM plan_unsent u WHERE u.repo=?3 AND u.owner_table='tasks' AND u.owner_id=t.id)
         FROM tasks t LEFT JOIN tasks p ON p.id=t.parent_task_id
         WHERE t.id=?1 AND t.sync_channel=?2"
    ))?;
    let mut pending = spoke.prepare(
        "SELECT 1 FROM plan_unsent WHERE repo=?1 AND owner_table='tasks' AND owner_id=?2 AND field=?3"
    )?;
    let mut offers = Vec::new();
    let mut report = FieldReport::default();
    let mut conflicts = 0;
    let mut rows = original.query(params![to, prior.from, prior.selected_source, seen])?;
    while let Some(row) = rows.next()? {
        let id: String = row.get(4)?;
        let exposed: bool = row.get(8)?;
        let Some((local_fields, named, abandoned, uploading)) = local
            .query_row([&id, to, repo], |r| {
                Ok((
                    Fields::read(r)?,
                    r.get::<_, bool>(4)?,
                    r.get::<_, bool>(5)?,
                    r.get::<_, bool>(6)?,
                ))
            })
            .optional()?
        else {
            continue;
        };
        if !exposed && !uploading {
            continue;
        }
        let (hub_fields, no_completion) = current
            .query_row([&id, to], |r| Ok((Fields::read(r)?, r.get::<_, bool>(4)?)))
            .optional()?
            .ok_or(ReconcileError::SpokeProof)?;
        if hub_fields == local_fields {
            continue;
        }
        let mut before = Fields::read(row)?;
        if before.parent == prior.from {
            before.parent = to.to_owned();
        }
        if hub_fields != before {
            conflicts += 1;
            continue;
        }
        // A field already in flight is an authored decision, including a
        // clear. Keep the frozen page and let normal delivery settle it.
        let mut queued = |field: &str| pending.exists([repo, &id, field]);
        if queued("")? {
            continue;
        }
        let mut offer = |field, count: &mut usize| {
            offers.push((id.clone(), field));
            *count += 1;
        };
        if hub_fields.parent != local_fields.parent && !queued("parent_id")? {
            let wave: Option<String> = row.get(5)?;
            if hub_fields.parent != to || !named || wave.as_ref() != Some(&local_fields.parent) {
                conflicts += 1;
                continue;
            }
            offer("parent_id", &mut report.parents);
        }
        if hub_fields.state != local_fields.state && !queued("status")? {
            let moved: bool = row.get(7)?;
            if !moved
                || hub_fields.state.as_deref() != Some("planned")
                || hub_fields.end.is_some()
                || hub_fields.reason.is_some()
                || local_fields.state.as_deref() != Some("canceled")
                || !abandoned
            {
                conflicts += 1;
                continue;
            }
            if !confirmed_cancellations
                .iter()
                .any(|work| work.as_str() == id)
            {
                return Err(ReconcileError::UnconfirmedCancellation);
            }
            offer("status", &mut report.cancellations);
        }
        if hub_fields.end != local_fields.end && !queued("ended_at")? {
            if hub_fields.end.is_some() || !no_completion || !row.get::<_, bool>(6)? {
                conflicts += 1;
                continue;
            }
            offer("ended_at", &mut report.ends);
        }
        if hub_fields.reason != local_fields.reason && !queued("end_reason")? {
            if hub_fields.reason.is_some() || local_fields.end.is_none() {
                conflicts += 1;
                continue;
            }
            offer("end_reason", &mut report.reasons);
        }
    }
    checks::reject(
        "tasks",
        "unconfirmed parent or conflicting end evidence",
        conflicts,
    )?;
    Ok((report, offers))
}
