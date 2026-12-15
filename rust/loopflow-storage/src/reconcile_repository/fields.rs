//! A later pull can replace every field of a shared record. Compare the
//! whole channel before sync, preserving any edits already in flight.
use std::path::Path;

use loopflow_model::id::WorkId;
use loopflow_model::plan::LinkBinding;
use rusqlite::{params, Connection, OptionalExtension, Row};

use crate::sqlite::plan_carriers::pending_fields;

use super::{change_sequence, checks, offline, Mapping, ReconcileError, ReconcileOptions, Result};

#[derive(Debug, Default, PartialEq, Eq)]
pub struct FieldReport {
    pub parents: usize,
    pub ends: usize,
    pub reasons: usize,
    pub cancellations: usize,
    pub link_urls: usize,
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
        let (report, offers) =
            missing_fields(&old, &hub, spoke, &repo, &prior, confirmed_cancellations)?;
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
                     VALUES(?1,?2,?3,?4)",
                )?;
                for (table, id, field) in offers {
                    if queue.execute(params![repo, table, id, field])? != 1 {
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
            parent: row.get("parent_task_id")?,
            state: row.get("planning_state")?,
            end: row.get("ended_at")?,
            reason: row.get("abandon_reason")?,
        })
    }
}

// Compare wire seconds as in work_records::read, but never treat an
// unparseable completion timestamp as a missing end.
const COLUMNS: &str = "t.parent_task_id, t.planning_state, t.abandon_reason,
    coalesce(t.abandoned_at, unixepoch(t.planning_completed_at)) AS ended_at,
    t.abandoned_at IS NOT NULL OR t.planning_completed_at IS NOT NULL AS has_end";

// A spoke publishes moved records in full. Unlike a hub move there is no
// later field election to protect the other copy before that upload.
pub(super) fn check_spoke_upload(
    spoke: &Connection,
    hub: &Connection,
    mapping: &Mapping<'_>,
) -> Result<()> {
    // Without a hub move there is no rollback evidence for new offers.
    // Previously queued fields are safe. Block any other unresolved siblings.
    let (report, _) = missing_fields(hub, hub, spoke, &mapping.repo, mapping, &[])?;
    checks::reject(
        "tasks",
        "unresolved target fields before spoke move",
        report.parents + report.ends + report.reasons,
    )?;
    checks::reject(
        "work_links",
        "unresolved target URLs before spoke move",
        report.link_urls,
    )?;
    let from = mapping.from;
    let mut local = spoke.prepare(&format!(
        "SELECT {COLUMNS},t.id FROM tasks t WHERE t.sync_channel=?1 AND t.id<>?1"
    ))?;
    let mut peer = hub.prepare(&format!("SELECT {COLUMNS} FROM tasks t WHERE t.id=?1"))?;
    let mut rows = local.query([from])?;
    let mut conflicts = 0;
    while let Some(row) = rows.next()? {
        let id: String = row.get("id")?;
        let mut peer_rows = peer.query([id])?;
        let Some(peer_row) = peer_rows.next()? else {
            continue;
        };
        let remote = Fields::read(peer_row)?;
        let local = Fields::read(row)?;
        if local.state != remote.state
            || (peer_row.get::<_, bool>("has_end")?
                && (remote.end.is_none() || local.end != remote.end))
            || (remote.reason.is_some() && local.reason != remote.reason)
        {
            conflicts += 1;
        }
    }
    checks::reject(
        "tasks",
        "spoke upload would overwrite hub lifecycle evidence",
        conflicts,
    )?;
    let mut links = spoke.prepare("SELECT id,external_url FROM work_links WHERE repo_id=?1")?;
    let mut mismatch = hub.prepare(
        "SELECT 1 FROM work_links WHERE id=?1 AND external_url IS NOT NULL AND external_url IS NOT ?2"
    )?;
    let mut rows = links.query([from])?;
    while let Some(row) = rows.next()? {
        conflicts += usize::from(mismatch.exists(params![
            row.get::<_, String>(0)?,
            row.get::<_, Option<String>>(1)?
        ])?);
    }
    checks::reject(
        "work_links",
        "spoke upload would overwrite a hub URL",
        conflicts,
    )
}

type Offers = Vec<(&'static str, String, &'static str)>;

fn missing_fields(
    old: &Connection,
    hub: &Connection,
    spoke: &Connection,
    repo: &str,
    prior: &Mapping<'_>,
    confirmed_cancellations: &[WorkId],
) -> Result<(FieldReport, Offers)> {
    let to = prior.to;
    let mut original = old.prepare(&format!(
        "SELECT {COLUMNS}, t.id, w.id AS wave
         FROM tasks t LEFT JOIN projects p ON p.id=t.project_id
         LEFT JOIN tasks w ON w.id=p.wave_id AND w.sync_channel=?2 AND w.short_name IS NOT NULL AND t.short_name IS NULL
         WHERE t.sync_channel IN (?1,?2) AND t.id<>t.sync_channel"
    ))?;
    let mut current = hub.prepare(&format!(
        "SELECT {COLUMNS} FROM tasks t WHERE t.id=?1 AND t.sync_channel=?2"
    ))?;
    let mut local = spoke.prepare(&format!(
        "SELECT {COLUMNS}, p.short_name IS NOT NULL AND p.sync_channel=?2 AS named_parent,
                t.abandoned_at IS NOT NULL AS abandoned
         FROM tasks t LEFT JOIN tasks p ON p.id=t.parent_task_id
         WHERE t.id=?1 AND t.sync_channel=?2"
    ))?;
    let mut offers = Vec::new();
    let mut report = FieldReport::default();
    let mut conflicts = 0;
    let mut rows = original.query([to, prior.from])?;
    while let Some(row) = rows.next()? {
        let id: String = row.get("id")?;
        let mut local_rows = local.query([&id, to])?;
        let Some(local_row) = local_rows.next()? else {
            continue;
        };
        let mut hub_rows = current.query([&id, to])?;
        let hub_row = hub_rows.next()?.ok_or(ReconcileError::SpokeProof)?;
        let hub_fields = Fields::read(hub_row)?;
        let local_fields = Fields::read(local_row)?;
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
        let pending = pending_fields(spoke, repo, "tasks", &id)?;
        if pending.contains("") {
            continue;
        }
        let mut offer = |field, count: &mut usize| {
            offers.push(("tasks", id.clone(), field));
            *count += 1;
        };
        if hub_fields.parent != local_fields.parent && !pending.contains("parent_id") {
            let wave: Option<String> = row.get("wave")?;
            if hub_fields.parent != to
                || !local_row.get::<_, bool>("named_parent")?
                || wave.as_ref() != Some(&local_fields.parent)
            {
                conflicts += 1;
                continue;
            }
            offer("parent_id", &mut report.parents);
        }
        if hub_fields.state != local_fields.state && !pending.contains("status") {
            if hub_fields.state.as_deref() != Some("planned")
                || hub_row.get::<_, bool>("has_end")?
                || hub_fields.reason.is_some()
                || local_fields.state.as_deref() != Some("canceled")
                || !local_row.get::<_, bool>("abandoned")?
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
        if hub_fields.end != local_fields.end && !pending.contains("ended_at") {
            if hub_row.get::<_, bool>("has_end")? || row.get::<_, bool>("has_end")? {
                conflicts += 1;
                continue;
            }
            offer("ended_at", &mut report.ends);
        }
        if hub_fields.reason != local_fields.reason && !pending.contains("end_reason") {
            if hub_fields.reason.is_some() || local_fields.end.is_none() {
                conflicts += 1;
                continue;
            }
            offer("end_reason", &mut report.reasons);
        }
    }
    checks::reject(
        "tasks",
        "unconfirmed parent or conflicting end, reason or status",
        conflicts,
    )?;
    report.link_urls = missing_link_urls(old, hub, spoke, repo, prior, &mut offers)?;
    Ok((report, offers))
}

// A completed Work can also carry an abandonment. The wire has only one
// ended_at, so uploading it would replace the completion both stores agree on.
pub(super) fn stage_abandonments(
    hub: &Connection,
    spoke: &Connection,
    mapping: &Mapping<'_>,
    confirmed: &[WorkId],
) -> Result<()> {
    hub.execute_batch(
        "CREATE TEMP TABLE preserved_abandonments(
        id TEXT PRIMARY KEY, completed TEXT NOT NULL, ended INTEGER NOT NULL, reason TEXT) WITHOUT ROWID;",
    )?;
    if confirmed.is_empty() {
        return Ok(());
    }
    let conflict = ReconcileError::Conflict {
        table: "tasks",
        reason: "cannot preserve abandonment alongside an identical completion",
        count: 1,
    };
    if mapping.spoke {
        return Err(ReconcileError::SpokeProof);
    }
    let machine: String =
        hub.query_row("SELECT id FROM machines WHERE is_local", [], |r| r.get(0))?;
    let mut evidence = spoke.prepare(
        "SELECT t.planning_completed_at,t.abandoned_at,t.abandon_reason
         FROM tasks t JOIN repository_plans r ON r.id=t.sync_channel
         JOIN plan_carriers c USING(repo)
         WHERE t.id=?1 AND r.id=?2 AND r.selected AND c.carrier='hub' AND c.peer=?3
           AND c.bootstrapped AND NOT c.replay_before_upload
           AND t.planning_state='completed' AND t.abandoned_at IS NOT NULL
           AND unixepoch(t.planning_completed_at) IS NOT NULL
           AND NOT EXISTS(SELECT 1 FROM plan_unsent WHERE owner_table='tasks' AND owner_id=t.id)
           AND NOT EXISTS(SELECT 1 FROM plan_outgoing WHERE repository_id=r.id AND page IS NOT NULL)"
    )?;
    let mut preserve = hub.prepare(
        "INSERT INTO preserved_abandonments
         SELECT id,planning_completed_at,?4,?5 FROM tasks t WHERE id=?1 AND sync_channel=?2 AND id<>?2
           AND planning_state='completed' AND planning_completed_at=?3 AND abandoned_at IS NULL
           AND (abandon_reason IS NULL OR abandon_reason IS ?5)
           AND NOT EXISTS(SELECT 1 FROM task_retirements WHERE task_id=t.id)
           AND NOT EXISTS(SELECT 1 FROM work_local WHERE work_id=t.id AND open_at IS NOT NULL)
           AND NOT EXISTS(SELECT 1 FROM runs WHERE task_id=t.id AND is_primary AND replaced_at IS NULL AND ended_at IS NULL)"
    )?;
    for id in confirmed {
        let mut rows = evidence.query(params![id, mapping.to, machine])?;
        let Some(row) = rows.next()? else {
            return Err(conflict);
        };
        if preserve.execute(params![
            id,
            mapping.to,
            row.get::<_, String>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, Option<String>>(2)?
        ])? != 1
        {
            return Err(conflict);
        }
    }
    Ok(())
}

#[derive(PartialEq)]
struct Link {
    owner: String,
    binding: LinkBinding,
    url: Option<String>,
}

const LINK_COLUMNS: &str = "work_id,domain,provider,external_kind,external_id,external_url";

impl Link {
    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            owner: row.get(0)?,
            binding: LinkBinding {
                domain: row.get(1)?,
                provider: row.get(2)?,
                external_kind: row.get(3)?,
                external_id: row.get(4)?,
            },
            url: row.get(5)?,
        })
    }
}

fn missing_link_urls(
    old: &Connection,
    hub: &Connection,
    spoke: &Connection,
    repo: &str,
    prior: &Mapping<'_>,
    offers: &mut Offers,
) -> Result<usize> {
    let mut original = old.prepare(&format!(
        "SELECT {LINK_COLUMNS} FROM work_links WHERE id=?1 AND repo_id IN (?2,?3)"
    ))?;
    let mut current = hub.prepare(&format!(
        "SELECT {LINK_COLUMNS} FROM work_links WHERE id=?1 AND repo_id=?2"
    ))?;
    let mut links = spoke.prepare(&format!(
        "SELECT {LINK_COLUMNS},id FROM work_links WHERE repo_id=?1"
    ))?;
    let mut conflicts = 0;
    let start = offers.len();
    let mut rows = links.query([prior.to])?;
    while let Some(row) = rows.next()? {
        let id: String = row.get("id")?;
        let Some(remote) = current.query_row([&id, prior.to], Link::read).optional()? else {
            continue;
        };
        let saved = Link::read(row)?;
        if remote.owner != saved.owner || remote.binding != saved.binding {
            conflicts += 1;
            continue;
        }
        if remote.url == saved.url {
            continue;
        }
        let pending = pending_fields(spoke, repo, "work_links", &id)?;
        if pending.contains("") || pending.contains("external_url") {
            continue;
        }
        let before = original
            .query_row([&id, prior.to, prior.from], Link::read)
            .optional()?;
        if remote.url.is_some() || before.as_ref() != Some(&remote) {
            conflicts += 1;
            continue;
        }
        offers.push(("work_links", id, "external_url"));
    }
    checks::reject(
        "work_links",
        "conflicting link identity or external URL",
        conflicts,
    )?;
    Ok(offers.len() - start)
}
