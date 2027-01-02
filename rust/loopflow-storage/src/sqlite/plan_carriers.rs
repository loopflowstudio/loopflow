//! The hub’s sequence, the spoke’s unsent fields and transactional import.
use crate::planning_sync::{TrackerKind, TrackerReading};
use std::collections::{BTreeMap, BTreeSet, HashMap};

use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};

use super::planning_write::WriteOrigin;
use super::usage_rollups;
use super::work_records;
use super::SqliteStore;
use crate::rows::now_unix;
use crate::work::edit::WorkEdit;
use crate::{StoreError, StoreResult};
use loopflow_model::contract::{SyncChannelStatus, SyncStatus};
use loopflow_model::durable::{MachineId, RepositoryId};
use loopflow_model::id::WorkId;
use loopflow_model::plan::{
    DecodedPlanRecord, NotTakenRecord, PlanApplyRequest, PlanChangesResponse, PlanField,
    PlanRecord, PlanRecordId, PlanRecordKind, SyncScope, WorkValue, PLAN_PROTOCOL_VERSION,
};
use PlanRecordKind::{Comment, UsageHourlyRollup, Work, WorkLink, WorkMemory, WorkSetting};

pub const PERSONAL_CHANNEL: &str = "personal";

// Bulk counterpart of owner_belongs_elsewhere. A checkout can retain several
// identities, but only the selected one's Work travels with its carrier.
const IN_SELECTED_CHANNEL: &str = "owner_table NOT IN ('waves','projects') AND (
    p.repo='personal' OR EXISTS (
        SELECT 1 FROM repository_plans r
        WHERE r.repo=p.repo AND r.selected=1 AND CASE owner_table
            WHEN 'work_links' THEN r.id=(SELECT repo_id FROM work_links WHERE id=p.owner_id)
            WHEN 'work_memories' THEN EXISTS (
                SELECT 1 FROM work_memories m LEFT JOIN tasks t ON t.id=m.owner_id
                WHERE m.id=p.owner_id AND m.repo=r.repo
                  AND (m.owner_id IS NULL OR t.repository_id=r.id)
            )
            ELSE r.id=(SELECT repository_id FROM tasks WHERE id=CASE owner_table
                WHEN 'tasks' THEN p.owner_id
                WHEN 'work_settings' THEN substr(p.owner_id,1,instr(p.owner_id,':')-1)
                WHEN 'task_comments' THEN (SELECT task_id FROM task_comments WHERE id=p.owner_id)
            END)
        END
    )
)";

pub(crate) static BOOTSTRAP_RECORDS: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    format!(
        "SELECT owner_table,owner_id FROM plan_changes p WHERE repo=?1 AND {IN_SELECTED_CHANNEL}"
    )
});

pub(crate) static UNSENT_RECORDS: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    format!("SELECT DISTINCT owner_table,owner_id FROM plan_unsent p WHERE repo=?1 AND {IN_SELECTED_CHANNEL}")
});

pub(crate) static UPLOAD_RECORDS: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    format!(
        "{} AND (owner_table,owner_id)>(?2,?3) ORDER BY owner_table,owner_id",
        *UNSENT_RECORDS
    )
});

pub(crate) static SYNC_REPOSITORIES: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    format!(
        "SELECT checkout.repo, EXISTS(SELECT 1 FROM plan_unsent p
             WHERE p.repo=checkout.repo AND {IN_SELECTED_CHANNEL})
             FROM repository_plans checkout WHERE checkout.selected=1"
    )
});

fn pending_records(bootstrapped: bool) -> &'static str {
    if bootstrapped {
        &UNSENT_RECORDS
    } else {
        &BOOTSTRAP_RECORDS
    }
}

fn pending_count(conn: &Connection, repo: &str, bootstrapped: bool) -> StoreResult<u64> {
    let pending = pending_records(bootstrapped);
    Ok(conn
        .prepare_cached(&format!("SELECT COUNT(*) FROM ({pending})"))?
        .query_row([repo], |row| row.get::<_, i64>(0))? as u64)
}

fn scope_in(conn: &Connection, repo: &str) -> StoreResult<Option<SyncScope>> {
    if repo == PERSONAL_CHANNEL {
        Ok(Some(SyncScope::personal_root()))
    } else {
        Ok(super::repositories::repository_id_in(conn, repo)?.map(SyncScope::repository))
    }
}

/// The person's names for their Machines, which an ownership steer shows.
pub type MachineNames = HashMap<MachineId, String>;

fn plan_epoch(conn: &Connection) -> StoreResult<u32> {
    let missing = || StoreError::InvalidData("store has no planning epoch".into());
    let epoch = conn
        .prepare_cached("SELECT protocol_version FROM plan_epoch WHERE singleton=1")
        .and_then(|mut query| query.query_row([], |row| row.get(0)).optional());
    match epoch {
        Ok(epoch) => epoch.ok_or_else(missing),
        Err(error)
            if error.sqlite_error_code() == Some(rusqlite::ErrorCode::Unknown)
                && !conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_schema
                     WHERE type='table' AND name='plan_epoch')",
                    [],
                    |row| row.get::<_, bool>(0),
                )? =>
        {
            Err(missing())
        }
        Err(error) => Err(error.into()),
    }
}

pub(crate) fn require_plan_epoch(conn: &Connection) -> StoreResult<()> {
    let store = plan_epoch(conn)?;
    if store != PLAN_PROTOCOL_VERSION {
        return Err(StoreError::PlanEpochMismatch {
            store,
            build: PLAN_PROTOCOL_VERSION,
        });
    }
    Ok(())
}

fn require_page_version(version: u32) -> StoreResult<()> {
    if version != PLAN_PROTOCOL_VERSION {
        return Err(StoreError::InvalidData(format!(
            "plan page is at protocol v{version}, expected v{PLAN_PROTOCOL_VERSION}"
        )));
    }
    Ok(())
}

pub(crate) fn table(kind: PlanRecordKind) -> &'static str {
    match kind {
        Work => "tasks",
        WorkLink => "work_links",
        Comment => "task_comments",
        WorkMemory => "work_memories",
        WorkSetting => "work_settings",
        UsageHourlyRollup => usage_rollups::HOURLY,
    }
}

pub(crate) fn kind(table: &str) -> PlanRecordKind {
    match table {
        "tasks" => Work,
        "work_links" => WorkLink,
        "task_comments" => Comment,
        "work_memories" => WorkMemory,
        "work_settings" => WorkSetting,
        usage_rollups::HOURLY => UsageHourlyRollup,
        _ => unreachable!("Work tables are exhaustive"),
    }
}

/// Where one carrier stands for one repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanCarrier {
    /// The hub’s Machine id.
    pub peer: String,
    /// The first read has finished, so imports preserve unsent edits.
    pub bootstrapped: bool,
    replay_before_upload: bool,
    /// The last hub sequence imported in full.
    pub seen_seq: Option<i64>,
    pub error: Option<String>,
    /// When the carrier stopped working, while it still doesn't.
    pub failing_since: Option<i64>,
    /// What its last read brought that could not be written here; `None`
    /// when it took everything.
    pub not_taken: Option<NotTaken>,
}

impl PlanCarrier {
    pub fn may_upload(&self) -> bool {
        self.bootstrapped && !self.replay_before_upload
    }
}

/// What the selected hub last reported, and why a refresh failed, if it did.
#[derive(Debug)]
pub struct HubTrackerReading {
    pub saved: Option<(TrackerReading, i64)>,
    pub error: Option<String>,
}

/// Delivery across the repositories that share a hub.
#[derive(Debug)]
pub struct HubDelivery {
    pub failing_since: Option<i64>,
    pub unsent: usize,
    pub repositories_with_unsent: usize,
}

/// Records refused during an exchange, with the first refusal's reason.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    thiserror::Error,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[error("{count} not taken: {reason}")]
pub struct NotTaken {
    /// How many records.
    pub count: usize,
    /// Why the first was not, and what to do about it when something can be
    /// done.
    pub reason: String,
}

impl NotTaken {
    /// A record refused in both directions counts once.
    pub fn of(skipped: &[NotTakenRecord]) -> Option<Self> {
        let first = skipped.first()?;
        let records = skipped
            .iter()
            .map(|record| (table(record.kind), record.id.as_str()))
            .collect::<BTreeSet<_>>();
        Some(Self {
            count: records.len(),
            reason: first.reason.clone(),
        })
    }
}

/// What a carrier has yet to take.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unsent {
    pub count: usize,
    /// Some of the pending records, as (table, id).
    pub first: Vec<(String, String)>,
}

pub(super) fn owner_repo(conn: &Connection, table: &str, id: &str) -> StoreResult<Option<String>> {
    if table == usage_rollups::HOURLY {
        return Ok(Some(PERSONAL_CHANNEL.into()));
    }
    if matches!(table, "tasks" | "waves" | "work_settings") {
        let setting_owner = (table == "work_settings")
            .then(|| work_records::setting_target(id))
            .transpose()?;
        let owner = setting_owner
            .as_ref()
            .map_or(id, |(owner, _)| owner.as_str());
        return Ok(conn.prepare_cached(
            "SELECT COALESCE(r.repo,?2) FROM tasks t LEFT JOIN repository_plans r ON r.id=t.repository_id WHERE t.id=?1",
        )?.query_row(params![owner, PERSONAL_CHANNEL], |row| row.get(0)).optional()?);
    }
    let sql = match table {
        "work_memories" => "SELECT repo FROM work_memories WHERE id=?1",
        "work_links" => "SELECT r.repo FROM work_links l JOIN repository_plans r ON r.id=l.repo_id WHERE l.id=?1",
        "projects" => "SELECT r.repo FROM projects p JOIN tasks w ON w.id=p.wave_id
             JOIN repository_plans r ON r.id=w.repository_id WHERE p.id=?1",
        "task_comments" => "SELECT r.repo FROM task_comments c JOIN tasks t ON t.id=c.task_id
             JOIN repository_plans r ON r.id=t.repository_id WHERE c.id=?1",
        _ => return Err(StoreError::InvalidData("unknown Work table".into())),
    };
    Ok(conn
        .prepare_cached(sql)?
        .query_row([id], |row| row.get(0))
        .optional()?)
}

/// Advance the local sequence and remember what a local save owes the hub.
pub(super) fn record_change(
    conn: &Connection,
    table: &str,
    id: &str,
    fields: &[&str],
    origin: WriteOrigin,
    created: bool,
) -> StoreResult<()> {
    let Some(repo) = owner_repo(conn, table, id)? else {
        return Ok(());
    };
    conn.prepare_cached(
        "INSERT OR REPLACE INTO plan_changes(repo,owner_table,owner_id) VALUES(?1,?2,?3)",
    )?
    .execute(params![repo, table, id])?;
    if origin == WriteOrigin::Local {
        // The cursor describes only the selected plan. Earlier Work can still change.
        let earlier = owner_belongs_elsewhere(conn, &repo, table, id)?;
        let mut insert = conn.prepare_cached(
            "INSERT OR IGNORE INTO plan_unsent(repo,owner_table,owner_id,field)
             SELECT ?1,?2,?3,?4 WHERE EXISTS(
                 SELECT 1 FROM plan_carriers WHERE repo=?1 AND carrier='hub'
                 AND (?5 OR bootstrapped=1 OR seen_seq IS NOT NULL)
             )",
        )?;
        if created {
            insert.execute(params![repo, table, id, "", earlier])?;
        } else {
            for field in fields {
                insert.execute(params![repo, table, id, field, earlier])?;
            }
        }
    }
    Ok(())
}

pub(crate) fn discard(conn: &Connection, repo: &str, table: &str, id: &str) -> StoreResult<()> {
    for sql in [
        "DELETE FROM plan_unsent WHERE repo=?1 AND owner_table=?2 AND owner_id=?3",
        "DELETE FROM plan_changes WHERE repo=?1 AND owner_table NOT IN ('waves','projects') AND owner_table=?2 AND owner_id=?3",
    ] {
        conn.prepare_cached(sql)?.execute(params![repo, table, id])?;
    }
    Ok(())
}

/// A replacement can change stored membership without asking the tracker to
/// move anything. A record already waiting to be created carries the new
/// membership with it.
pub(super) fn moved(
    conn: &Connection,
    repo: &str,
    table: &str,
    field: &str,
    ids: &[String],
) -> StoreResult<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let ids = serde_json::to_string(ids)?;
    conn.prepare_cached(
        "INSERT OR REPLACE INTO plan_changes(repo,owner_table,owner_id)
         SELECT ?1,?2,value FROM json_each(?3)",
    )?
    .execute(params![repo, table, ids])?;
    conn.prepare_cached(
        "INSERT OR IGNORE INTO plan_unsent(repo,owner_table,owner_id,field)
         SELECT ?1,?2,value,?4 FROM json_each(?3)
         WHERE EXISTS(SELECT 1 FROM plan_carriers WHERE repo=?1 AND carrier='hub')
         AND NOT EXISTS(SELECT 1 FROM plan_unsent
             WHERE repo=?1 AND owner_table=?2 AND owner_id=value AND field='')",
    )?
    .execute(params![repo, table, ids, field])?;
    Ok(())
}

pub(super) fn has_carrier(conn: &Connection, repo: &str) -> StoreResult<bool> {
    Ok(conn
        .prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM plan_carriers WHERE repo=?1 AND carrier='hub')",
        )?
        .query_row([repo], |row| row.get(0))?)
}

fn carrier_in(conn: &Connection, repo: &str) -> StoreResult<Option<PlanCarrier>> {
    Ok(conn
        .prepare_cached(
            "SELECT peer,bootstrapped,seen_seq,error,failing_since,not_taken,not_taken_reason,replay_before_upload
             FROM plan_carriers WHERE repo=?1 AND carrier='hub'",
        )?
        .query_row([repo],
            |row| {
                Ok(PlanCarrier {
                    peer: row.get(0)?,
                    bootstrapped: row.get(1)?,
                    replay_before_upload: row.get(7)?,
                    seen_seq: row.get(2)?,
                    error: row.get(3)?,
                    failing_since: row.get(4)?,
                    not_taken: row.get::<_, Option<i64>>(5)?.zip(row.get(6)?).map(
                        |(count, reason)| NotTaken {
                            count: count as usize,
                            reason,
                        },
                    ),
                })
            },
        )
        .optional()?)
}

pub(super) fn reset_carrier_in(
    conn: &Connection,
    repo: &str,
    peer: Option<&str>,
) -> StoreResult<()> {
    conn.execute(
        "UPDATE plan_carriers SET peer=coalesce(?2,peer),bootstrapped=0,seen_seq=NULL,
           error=NULL,failing_since=NULL,not_taken=NULL,not_taken_reason=NULL,
           tracker_reading=NULL,tracker_read_at=NULL,tracker_read_error=NULL,replay_before_upload=0
         WHERE repo=?1 AND carrier='hub'",
        params![repo, peer],
    )?;
    Ok(())
}

fn require_plan_scope(conn: &Connection, repo: &str, scope: &SyncScope) -> StoreResult<()> {
    require_plan_epoch(conn)?;
    if scope_in(conn, repo)?.as_ref() != Some(scope) {
        return Err(StoreError::Stale(format!(
            "{repo} is no longer bound to plan channel {}",
            scope.channel_id()
        )));
    }
    Ok(())
}

fn carrier_for_hub(conn: &Connection, repo: &str, hub: &str) -> StoreResult<Option<PlanCarrier>> {
    let held = carrier_in(conn, repo)?;
    if held.as_ref().is_some_and(|carrier| carrier.peer != hub) {
        return Err(StoreError::InvalidAuthority("the plan hub changed".into()));
    }
    Ok(held)
}

fn ensure_upload_allowed(conn: &Connection, repo: &str, hub: &str) -> StoreResult<()> {
    if carrier_for_hub(conn, repo, hub)?.is_some_and(|held| held.replay_before_upload) {
        return Err(StoreError::InvalidAuthority(
            "local uploads are held until this hub's plan replay finishes".into(),
        ));
    }
    Ok(())
}

fn needs(fields: &[PlanField]) -> impl DoubleEndedIterator<Item = &str> {
    fields
        .iter()
        .filter_map(work_records::reference)
        .filter(|id| id.to_repository_id().is_none() && id.as_str() != WorkId::PERSONAL_ROOT_ID)
        .map(|id| id.as_str())
}

/// Add `table`/`id` to `page` after everything it needs, each record once,
/// so a page can be applied on its own. Returns the bytes added.
fn push_record(
    conn: &Connection,
    page: &mut Vec<PlanRecord>,
    held: &mut BTreeSet<(&'static str, String)>,
    repo: &str,
    initial: (PlanRecordKind, &str),
    unsent_only: bool,
) -> StoreResult<usize> {
    enum Entry {
        Read(PlanRecordKind, String),
        Emit(PlanRecord),
    }
    let mut stack = vec![Entry::Read(initial.0, initial.1.to_owned())];
    let mut bytes = 0;
    while let Some(entry) = stack.pop() {
        let (kind, id) = match entry {
            Entry::Read(kind, id) => (kind, id),
            Entry::Emit(record) => {
                bytes += serde_json::to_vec(&record)?.len() + 1;
                page.push(record);
                continue;
            }
        };
        let table = table(kind);
        if !held.insert((table, id.clone())) {
            continue;
        }
        if owner_belongs_elsewhere(conn, repo, table, &id)? {
            continue;
        }
        let pending = unsent_only
            .then(|| pending_fields(conn, repo, table, &id))
            .transpose()?;
        if pending.as_ref().is_some_and(BTreeSet::is_empty) {
            continue;
        }
        let mut fields = match work_records::read(conn, table, &id) {
            Ok(fields) => fields,
            Err(StoreError::NotFound) => continue,
            Err(error) => return Err(error),
        };
        let required: Vec<_> = needs(&fields)
            .rev()
            .map(|id| Entry::Read(Work, id.to_owned()))
            .collect();
        if let Some(pending) = pending.filter(|pending| !pending.contains("")) {
            fields.retain(|field| {
                pending.contains(field.field()) || matches!(field, PlanField::SettingOwner(_))
            });
        }
        if !fields.is_empty() {
            stack.push(Entry::Emit(PlanRecord { kind, id, fields }));
            stack.extend(required);
        }
    }
    Ok(bytes)
}

pub(crate) fn pending_fields(
    conn: &Connection,
    repo: &str,
    table: &str,
    id: &str,
) -> rusqlite::Result<BTreeSet<String>> {
    let mut stmt = conn.prepare_cached(
        "SELECT field FROM plan_unsent WHERE repo=?1 AND owner_table=?2 AND owner_id=?3",
    )?;
    let rows = stmt.query_map(params![repo, table, id], |row| row.get(0))?;
    rows.collect()
}

pub type PendingCursor = (String, String);

/// The spoke's immutable page until the hub answers, including where to resume.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct PendingPlanPage {
    records: Vec<PlanRecord>,
    next: Option<PendingCursor>,
}

fn pending_plan_records(
    conn: &Connection,
    repo: &str,
    after: Option<&PendingCursor>,
    budget: usize,
) -> StoreResult<PendingPlanPage> {
    let mut query = conn.prepare_cached(&UPLOAD_RECORDS)?;
    let (table, id) = after.map_or(("", ""), |(table, id)| (table.as_str(), id.as_str()));
    let mut rows = query.query(params![repo, table, id])?;
    let mut page = Vec::new();
    let mut held = BTreeSet::new();
    let mut bytes = 0;
    let mut cursor = None;
    while let Some(row) = rows.next()? {
        if bytes >= budget {
            return Ok(PendingPlanPage {
                records: page,
                next: cursor,
            });
        }
        let (table, id): PendingCursor = (row.get(0)?, row.get(1)?);
        bytes += push_record(conn, &mut page, &mut held, repo, (kind(&table), &id), true)?;
        cursor = Some((table, id));
    }
    Ok(PendingPlanPage {
        records: page,
        next: None,
    })
}

fn staged_upload(
    conn: &Connection,
    channel_id: &str,
    peer: &str,
) -> StoreResult<Option<(i64, PendingPlanPage)>> {
    let row: Option<(i64, String)> = conn
        .prepare_cached(
            "SELECT seq,page FROM plan_outgoing WHERE repository_id=?1 AND hub_id=?2 AND page IS NOT NULL",
        )?
        .query_row(params![channel_id, peer], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?;
    row.map(|(seq, page)| Ok((seq, serde_json::from_str(&page)?)))
        .transpose()
}

impl SqliteStore {
    /// Read delivery for the selected routes without selecting a Hub or staging a page.
    pub fn sync_status(&self) -> StoreResult<SyncStatus> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        let mut repos = snapshot
            .prepare_cached("SELECT repo,id FROM repository_plans WHERE selected=1 ORDER BY id")?;
        let repositories = repos
            .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        let scopes = std::iter::once((PERSONAL_CHANNEL.to_owned(), SyncScope::personal_root()))
            .chain(
                repositories
                    .into_iter()
                    .map(|(repo, id)| (repo, SyncScope::repository(id))),
            );
        let mut channels = Vec::new();
        for (repo, scope) in scopes {
            let (pending_unsent, in_flight_sequence, degraded_reason) = if let Some(carrier) =
                carrier_in(&snapshot, &repo)?
            {
                let pending_unsent = pending_count(&snapshot, &repo, carrier.bootstrapped)?;
                let in_flight_sequence = snapshot.prepare_cached(
                        "SELECT seq FROM plan_outgoing WHERE repository_id=?1 AND hub_id=?2 AND page IS NOT NULL",
                    )?.query_row(params![scope.channel_id(), carrier.peer], |row| row.get::<_, i64>(0))
                        .optional()?.map(|seq| seq as u64);
                let reason = carrier
                    .error
                    .or_else(|| carrier.not_taken.map(|skip| skip.reason));
                (pending_unsent, in_flight_sequence, reason)
            } else {
                (0, None, None)
            };
            channels.push(SyncChannelStatus {
                scope,
                pending_unsent,
                in_flight_sequence,
                degraded_reason,
            });
        }
        Ok(SyncStatus { channels })
    }

    pub fn plan_scope(&self, repo: &str) -> StoreResult<Option<SyncScope>> {
        scope_in(&self.conn.lock().expect("store mutex poisoned"), repo)
    }

    pub fn has_plan_hub(&self, repo: &str) -> StoreResult<bool> {
        has_carrier(&self.conn.lock().expect("store mutex poisoned"), repo)
    }

    pub fn plan_carrier(&self, repo: &str) -> StoreResult<Option<PlanCarrier>> {
        carrier_in(&self.conn.lock().expect("store mutex poisoned"), repo)
    }

    pub fn require_plan_epoch(&self) -> StoreResult<()> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        require_plan_epoch(&snapshot)
    }

    pub fn plan_sync_carrier(
        &self,
        repo: &str,
        scope: &SyncScope,
    ) -> StoreResult<Option<PlanCarrier>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        require_plan_scope(&snapshot, repo, scope)?;
        carrier_in(&snapshot, repo)
    }

    pub fn select_carrier(
        &self,
        repo: &str,
        scope: &SyncScope,
        peer: &str,
    ) -> StoreResult<PlanCarrier> {
        if let Some(held) = self
            .plan_sync_carrier(repo, scope)?
            .filter(|held| held.peer == peer)
        {
            return Ok(held);
        }
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        require_plan_scope(&tx, repo, scope)?;
        match carrier_in(&tx, repo)? {
            Some(held) if held.peer == peer => return Ok(held),
            Some(_) => reset_carrier_in(&tx, repo, Some(peer))?,
            None => {
                tx.execute(
                    "INSERT INTO plan_carriers(repo,carrier,peer) VALUES(?1,'hub',?2)",
                    params![repo, peer],
                )?;
            }
        }
        // A different hub starts clean across all plans retained here. Keep
        // sequence numbers so returning to a previous hub cannot reuse a receipt.
        tx.execute("DELETE FROM plan_unsent WHERE repo=?1", [repo])?;
        tx.execute(
            "UPDATE plan_outgoing SET page=NULL WHERE page IS NOT NULL AND repository_id IN (
                SELECT id FROM repository_plans WHERE repo=?1 UNION ALL SELECT ?1 WHERE ?1='personal'
            )",
            [repo],
        )?;
        super::tracker_actions::retire_replica_actions(&tx, repo)?;
        let held = carrier_in(&tx, repo)?.ok_or(StoreError::NotFound)?;
        tx.commit()?;
        Ok(held)
    }

    pub fn forget_carrier(&self) -> StoreResult<()> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        require_plan_epoch(&tx)?;
        tx.execute("DELETE FROM plan_carriers WHERE carrier='hub'", [])?;
        tx.execute("DELETE FROM plan_unsent", [])?;
        tx.execute(
            "UPDATE plan_outgoing SET page=NULL WHERE page IS NOT NULL",
            [],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn hub_delivery(&self, hub: &MachineId) -> StoreResult<HubDelivery> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut delivery = conn.prepare_cached(
            &format!("WITH delivery AS MATERIALIZED (
                    SELECT c.failing_since,
                        CASE WHEN c.bootstrapped THEN (
                            SELECT COUNT(*) FROM (
                                SELECT DISTINCT owner_table,owner_id FROM plan_unsent p
                                WHERE repo=c.repo AND {IN_SELECTED_CHANNEL}
                            )
                        ) ELSE (
                            SELECT COUNT(*) FROM plan_changes p WHERE repo=c.repo AND {IN_SELECTED_CHANNEL}
                        ) END AS unsent
                    FROM plan_carriers c WHERE c.carrier='hub' AND c.peer=?1
                 )
                 SELECT MIN(failing_since),COALESCE(SUM(unsent),0),
                        COUNT(CASE WHEN unsent>0 THEN 1 END) FROM delivery"),
        )?;
        Ok(delivery.query_row([hub.as_str()], |row| {
            Ok(HubDelivery {
                failing_since: row.get(0)?,
                unsent: row.get::<_, i64>(1)? as usize,
                repositories_with_unsent: row.get::<_, i64>(2)? as usize,
            })
        })?)
    }

    /// Open tracker actions reported by this hub, grouped by tracker.
    pub fn saved_hub_queues(&self, hub: &MachineId) -> StoreResult<Vec<(TrackerKind, usize)>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut query = conn.prepare_cached(
            "SELECT tracker_reading FROM plan_carriers
             WHERE carrier='hub' AND peer=?1 AND tracker_reading IS NOT NULL",
        )?;
        let readings = query
            .query_map([hub.as_str()], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        drop(query);
        drop(conn);
        let mut counts = BTreeMap::new();
        for json in readings {
            let reading: TrackerReading = serde_json::from_str(&json)?;
            if let Some(tracker) = reading.tracker {
                let count = reading
                    .actions
                    .iter()
                    .filter(|action| {
                        matches!(
                            action.phase,
                            super::tracker_actions::ActionPhase::Queued
                                | super::tracker_actions::ActionPhase::Sent
                        )
                    })
                    .count();
                if count > 0 {
                    counts.entry(tracker.as_str()).or_insert((tracker, 0)).1 += count;
                }
            }
        }
        Ok(counts.into_values().collect())
    }

    /// What the hub has yet to take, naming at most `limit` records.
    pub fn plan_unsent(&self, repo: &str, peer: &str, limit: usize) -> StoreResult<Unsent> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        require_plan_epoch(&snapshot)?;
        let bootstrapped =
            carrier_in(&snapshot, repo)?.is_some_and(|held| held.peer == peer && held.bootstrapped);
        let count = pending_count(&snapshot, repo, bootstrapped)? as usize;
        let pending = pending_records(bootstrapped);
        let mut query = snapshot.prepare_cached(&format!("{pending} LIMIT ?2"))?;
        let first = query
            .query_map(params![repo, limit as i64], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?
            .collect::<Result<_, _>>()?;
        Ok(Unsent { count, first })
    }

    /// Retry a frozen page after a cursor reset without staging new edits before the pull.
    pub fn staged_plan_upload(
        &self,
        repo: &str,
        scope: &SyncScope,
        hub: &str,
    ) -> StoreResult<Option<PlanApplyRequest>> {
        let upload = {
            let mut conn = self.conn.lock().expect("store mutex poisoned");
            let snapshot = conn.savepoint()?;
            require_plan_scope(&snapshot, repo, scope)?;
            if carrier_for_hub(&snapshot, repo, hub)?.is_some_and(|held| held.replay_before_upload)
            {
                return Ok(None);
            }
            staged_upload(&snapshot, scope.channel_id(), hub)?
        };
        upload
            .map(|(seq, page)| self.upload_request(scope, seq, page.records))
            .transpose()
    }

    fn upload_request(
        &self,
        scope: &SyncScope,
        sender_seq: i64,
        records: Vec<PlanRecord>,
    ) -> StoreResult<PlanApplyRequest> {
        Ok(PlanApplyRequest {
            protocol_version: PLAN_PROTOCOL_VERSION,
            scope: scope.clone(),
            sender_machine: self.saved_local_machine()?.id,
            sender_seq,
            records,
        })
    }

    /// Read an existing upload, or reserve a sequence and freeze a new page.
    pub fn stage_plan_upload(
        &self,
        repo: &str,
        scope: &SyncScope,
        hub: &str,
        after: Option<&PendingCursor>,
        budget: usize,
    ) -> StoreResult<Option<(PlanApplyRequest, Option<PendingCursor>)>> {
        let Some((sender_seq, page)) = self.stage_plan_page(repo, scope, hub, after, budget)?
        else {
            return Ok(None);
        };
        Ok(Some((
            self.upload_request(scope, sender_seq, page.records)?,
            page.next,
        )))
    }

    fn stage_plan_page(
        &self,
        repo: &str,
        scope: &SyncScope,
        hub: &str,
        after: Option<&PendingCursor>,
        budget: usize,
    ) -> StoreResult<Option<(i64, PendingPlanPage)>> {
        let channel_id = scope.channel_id();
        let page = {
            let mut conn = self.conn.lock().expect("store mutex poisoned");
            let snapshot = conn.savepoint()?;
            require_plan_scope(&snapshot, repo, scope)?;
            ensure_upload_allowed(&snapshot, repo, hub)?;
            if let Some(upload) = staged_upload(&snapshot, channel_id, hub)? {
                return Ok(Some(upload));
            }
            pending_plan_records(&snapshot, repo, after, budget)?
        };
        if page.records.is_empty() {
            return Ok(None);
        }
        let encoded = serde_json::to_string(&page)?;
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        require_plan_scope(&tx, repo, scope)?;
        ensure_upload_allowed(&tx, repo, hub)?;
        let seq = tx
            .prepare_cached(
                "INSERT INTO plan_outgoing(repository_id,hub_id,seq,page) VALUES(?1,?2,1,?3)
                 ON CONFLICT(repository_id) DO UPDATE SET hub_id=excluded.hub_id,seq=seq+1,page=excluded.page
                 WHERE plan_outgoing.hub_id<>excluded.hub_id OR plan_outgoing.page IS NULL
                 RETURNING seq",
            )?
            .query_row(params![channel_id, hub, encoded], |row| row.get(0))
            .optional()?;
        let upload = match seq {
            Some(seq) => Some((seq, page)),
            None => staged_upload(&tx, channel_id, hub)?,
        };
        tx.commit()?;
        Ok(upload)
    }

    /// Clear only the accepted values from the frozen page. Both a spoke
    /// and a hub calling back into a rental acknowledge the same sequence.
    pub fn acknowledge_plan_upload(
        &self,
        repo: &str,
        scope: &SyncScope,
        hub: &str,
        sequence: i64,
        skipped: &[NotTakenRecord],
    ) -> StoreResult<()> {
        let skipped: BTreeSet<_> = skipped
            .iter()
            .map(|r| (table(r.kind), r.id.as_str()))
            .collect();
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let page = {
            let snapshot = conn.savepoint()?;
            require_plan_scope(&snapshot, repo, scope)?;
            let Some((_, page)) = staged_upload(&snapshot, scope.channel_id(), hub)?
                .filter(|(seq, _)| *seq == sequence)
            else {
                return Ok(());
            };
            page
        };
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        require_plan_scope(&tx, repo, scope)?;
        // Another exchange may have acknowledged this page since we read it.
        if tx.execute(
            "UPDATE plan_outgoing SET page=NULL WHERE repository_id=?1 AND hub_id=?2 AND seq=?3 AND page IS NOT NULL",
            params![scope.channel_id(), hub, sequence],
        )? == 0 {
            return Ok(());
        }
        {
            let mut clear = tx.prepare_cached(
                "DELETE FROM plan_unsent WHERE repo=?1 AND owner_table=?2 AND owner_id=?3 AND field=?4",
            )?;
            for record in &page.records {
                let table = table(record.kind);
                if skipped.contains(&(table, record.id.as_str())) {
                    continue;
                }
                let current = match work_records::read(&tx, table, &record.id) {
                    Ok(fields) => fields,
                    Err(StoreError::NotFound) => Vec::new(),
                    Err(error) => return Err(error),
                };
                clear.execute(params![repo, table, record.id, ""])?;
                for field in &record.fields {
                    if current.contains(field) {
                        clear.execute(params![repo, table, record.id, field.field()])?;
                    }
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Record the result of an exchange for `lf repo tracker`.
    pub fn record_carrier_exchange(
        &self,
        repo: &str,
        scope: &SyncScope,
        peer: &str,
        result: Result<Option<&NotTaken>, &str>,
    ) -> StoreResult<()> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        require_plan_scope(&tx, repo, scope)?;
        match result {
            Err(error) => tx.execute(
                "UPDATE plan_carriers SET error=?2,failing_since=COALESCE(failing_since,?3)
                 WHERE repo=?1 AND carrier='hub' AND peer=?4",
                params![repo, error, now_unix(), peer],
            )?,
            Ok(refused) => tx.execute(
                "UPDATE plan_carriers SET error=NULL,failing_since=NULL,not_taken=?2,not_taken_reason=?3
                 WHERE repo=?1 AND carrier='hub' AND peer=?4",
                params![repo, refused.map(|r| r.count as i64), refused.map(|r| &r.reason), peer],
            )?,
        };
        tx.commit()?;
        Ok(())
    }

    pub fn hub_tracker_reading(
        &self,
        repo: &str,
        peer: &MachineId,
    ) -> StoreResult<Option<HubTrackerReading>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let row = conn
            .prepare_cached(
                "SELECT tracker_reading,tracker_read_at,tracker_read_error
                 FROM plan_carriers WHERE repo=?1 AND carrier='hub' AND peer=?2",
            )?
            .query_row(params![repo, peer.as_str()], |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?
                        .zip(row.get::<_, Option<i64>>(1)?),
                    row.get::<_, Option<String>>(2)?,
                ))
            })
            .optional()?;
        drop(conn);
        row.map(|(saved, error)| {
            let saved = saved
                .map(|(json, at)| serde_json::from_str(&json).map(|reading| (reading, at)))
                .transpose()?;
            Ok(HubTrackerReading { saved, error })
        })
        .transpose()
    }

    pub fn record_tracker_reading(
        &self,
        repo: &str,
        repository: &RepositoryId,
        peer: &MachineId,
        result: Result<&TrackerReading, &str>,
    ) -> StoreResult<()> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        require_plan_scope(&tx, repo, &SyncScope::repository(repository.clone()))?;
        match result {
            Ok(reading) => {
                let reading = serde_json::to_string(reading)?;
                tx.execute(
                    "UPDATE plan_carriers SET tracker_reading=?3,tracker_read_at=?4,tracker_read_error=NULL
                 WHERE repo=?1 AND carrier='hub' AND peer=?2",
                    params![repo, peer.as_str(), reading, now_unix()],
                )?
            }
            Err(error) => tx.execute(
                "UPDATE plan_carriers SET tracker_read_error=?3
                 WHERE repo=?1 AND carrier='hub' AND peer=?2 AND tracker_read_error IS NOT ?3",
                params![repo, peer.as_str(), error],
            )?,
        };
        tx.commit()?;
        Ok(())
    }

    /// The newest plan record on this Machine. Read from the end of the rowid
    /// index so a change watch never needs to scan the repository plans.
    pub fn plan_change_sequence(&self) -> StoreResult<i64> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        require_plan_epoch(&snapshot)?;
        let sequence = snapshot
            .prepare_cached("SELECT max(seq) FROM plan_changes")?
            .query_row([], |row| row.get::<_, Option<i64>>(0))?;
        Ok(sequence.unwrap_or(0))
    }

    /// The records of `repo` changed after `since`, in change order, each
    /// behind the records it needs, until about `budget` bytes.
    pub fn plan_records_since(
        &self,
        repo: &str,
        scope: &SyncScope,
        since: i64,
        budget: usize,
    ) -> StoreResult<PlanChangesResponse> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        require_plan_scope(&snapshot, repo, scope)?;
        let mut query = snapshot.prepare_cached(
            "SELECT seq,owner_table,owner_id FROM plan_changes WHERE repo=?1 AND owner_table NOT IN ('waves','projects') AND seq>?2 ORDER BY seq",
        )?;
        let mut rows = query.query(params![repo, since])?;
        let mut page = PlanChangesResponse {
            protocol_version: PLAN_PROTOCOL_VERSION,
            records: Vec::new(),
            seq: since,
            more: false,
        };
        let mut held = BTreeSet::new();
        let mut bytes = 0;
        while let Some(row) = rows.next()? {
            if bytes >= budget {
                page.more = true;
                break;
            }
            let (seq, table, id): (i64, String, String) = (row.get(0)?, row.get(1)?, row.get(2)?);
            page.seq = seq;
            bytes += push_record(
                &snapshot,
                &mut page.records,
                &mut held,
                repo,
                (kind(&table), &id),
                false,
            )?;
        }
        Ok(page)
    }

    /// Import a complete reading on a spoke, saving the cursor with its fields.
    #[allow(clippy::too_many_arguments)]
    pub fn import_hub_records(
        &self,
        repo: &str,
        scope: &SyncScope,
        records: &[PlanRecord],
        seq: i64,
        names: &MachineNames,
        hub: &str,
        tracker: Option<TrackerKind>,
    ) -> StoreResult<Vec<NotTakenRecord>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let mut tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        require_plan_scope(&tx, repo, scope)?;
        let records = decode_page(records)?;
        let held = carrier_for_hub(&tx, repo, hub)?.ok_or(StoreError::NotFound)?;
        if held.seen_seq.is_some_and(|seen| seen > seq) {
            return Ok(Vec::new());
        }
        let skipped = import_hub_page(&mut tx, repo, &held, &records, seq, true, names, tracker)?;
        tx.commit()?;
        Ok(skipped)
    }

    /// Import one page on a replica reached by its hub. Reconcile existing
    /// records until the last page of the first reading has been imported.
    pub fn apply_replica_page(
        &self,
        repo: &str,
        scope: &SyncScope,
        page: &PlanChangesResponse,
        names: &MachineNames,
        hub: &str,
        tracker: Option<TrackerKind>,
    ) -> StoreResult<Vec<NotTakenRecord>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let mut tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        require_plan_scope(&tx, repo, scope)?;
        require_page_version(page.protocol_version)?;
        let records = decode_page(&page.records)?;
        let held = carrier_for_hub(&tx, repo, hub)?.ok_or(StoreError::NotFound)?;
        if held.seen_seq.is_some_and(|seen| seen > page.seq)
            || (held.may_upload() && page.records.is_empty() && held.seen_seq == Some(page.seq))
        {
            return Ok(Vec::new());
        }
        let skipped = import_hub_page(
            &mut tx, repo, &held, &records, page.seq, !page.more, names, tracker,
        )?;
        if skipped.is_empty() {
            tx.commit()?;
        }
        Ok(skipped)
    }

    /// Apply a spoke's upload once and keep its latest receipt in the same transaction.
    pub fn receive_plan_upload(
        &self,
        repo: &str,
        request: &PlanApplyRequest,
        names: &MachineNames,
        tracker: Option<TrackerKind>,
    ) -> StoreResult<Vec<NotTakenRecord>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let mut tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        require_plan_scope(&tx, repo, &request.scope)?;
        require_page_version(request.protocol_version)?;
        if request.sender_seq <= 0 {
            return Err(StoreError::InvalidData(
                "plan sender sequence must be positive".into(),
            ));
        }
        let channel_id = request.scope.channel_id();
        let records = decode_page(&request.records)?;
        let sender = request.sender_machine.as_str();
        let last: Option<(i64, String)> = tx
            .prepare_cached(
                "SELECT seq,not_taken FROM plan_received WHERE repository_id=?1 AND sender_machine=?2 AND seq>=?3",
            )?
            .query_row(params![channel_id, sender, request.sender_seq], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?;
        if let Some((seq, skipped)) = last {
            // Only the latest page can be awaiting an answer at the sender.
            return if seq == request.sender_seq {
                Ok(serde_json::from_str(&skipped)?)
            } else {
                Ok(Vec::new())
            };
        }
        let skipped = apply_changes(
            &mut tx,
            repo,
            &records,
            ImportFields::All,
            Arrival::Spoke {
                sender: &request.sender_machine,
                tracker,
            },
            names,
        )?;
        tx.prepare_cached(
            "INSERT INTO plan_received(repository_id,sender_machine,seq,not_taken) VALUES(?1,?2,?3,?4)
             ON CONFLICT(repository_id,sender_machine) DO UPDATE SET seq=excluded.seq,not_taken=excluded.not_taken",
        )?
        .execute(params![channel_id, sender, request.sender_seq, serde_json::to_string(&skipped)?])?;
        tx.commit()?;
        Ok(skipped)
    }
}

fn decode_page(records: &[PlanRecord]) -> StoreResult<Vec<DecodedPlanRecord<'_>>> {
    records
        .iter()
        .map(|record| {
            record
                .decode()
                .map_err(|error| StoreError::InvalidData(error.to_string()))
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn import_hub_page(
    tx: &mut rusqlite::Transaction<'_>,
    repo: &str,
    held: &PlanCarrier,
    records: &[DecodedPlanRecord<'_>],
    seq: i64,
    final_page: bool,
    names: &MachineNames,
    tracker: Option<TrackerKind>,
) -> StoreResult<Vec<NotTakenRecord>> {
    if !held.bootstrapped && held.seen_seq.is_none() {
        // Rebuild whole-record offers for this plan only. Field edits may
        // predate the cursor reset or have been made while bound elsewhere.
        tx.execute(
            &format!(
                "DELETE FROM plan_unsent AS p WHERE repo=?1 AND field='' AND {IN_SELECTED_CHANNEL}"
            ),
            [repo],
        )?;
        tx.execute(
            &format!(
                "INSERT OR IGNORE INTO plan_unsent(repo,owner_table,owner_id,field)
                 SELECT repo,owner_table,owner_id,'' FROM plan_changes p
                 WHERE repo=?1 AND {IN_SELECTED_CHANNEL}
                   AND (owner_table<>'usage_hourly_rollups' OR
                        json_extract(owner_id,'$[0]')=(SELECT id FROM machines WHERE is_local=1))"
            ),
            [repo],
        )?;
    }
    let fields = if held.bootstrapped {
        ImportFields::KeepUnsent
    } else {
        ImportFields::FirstRead
    };
    let skipped = apply_changes(tx, repo, records, fields, Arrival::Hub(tracker), names)?;
    if !held.bootstrapped {
        let refused: BTreeSet<_> = skipped
            .iter()
            .map(|r| (table(r.kind), r.id.as_str()))
            .collect();
        let mut clear = tx.prepare_cached(
            "DELETE FROM plan_unsent WHERE repo=?1 AND owner_table=?2 AND owner_id=?3 AND field=''",
        )?;
        let mut preserve_publication = tx.prepare_cached(
            "INSERT OR IGNORE INTO plan_unsent(repo,owner_table,owner_id,field)
             SELECT ?1,'tasks',id,'pull_request' FROM tasks
             WHERE id=?2 AND planning_pull_request IS NOT NULL
               AND (?3 OR json_extract(planning_pull_request,'$.merged_at') IS NOT NULL)",
        )?;
        let mut preserve_follows = tx.prepare_cached(
            "INSERT OR IGNORE INTO plan_unsent(repo,owner_table,owner_id,field)
             SELECT ?1,'tasks',work_id,'follows' FROM work_follow_ups WHERE work_id=?2",
        )?;
        for record in records {
            let kind = record.id().kind();
            // A Hub copy of our own rollup cannot clear our local offer.
            if kind == UsageHourlyRollup {
                continue;
            }
            let table = table(kind);
            if refused.contains(&(table, record.wire_id())) {
                continue;
            }
            let id = record.id().as_str();
            let cleared = clear.execute(params![repo, table, id])?;
            if cleared != 0 && kind == Work {
                let publication = work_records::field!(record.fields(), PullRequest);
                if publication.is_none_or(|pr| pr.merged_at.is_none()) {
                    preserve_publication.execute(params![repo, id, publication.is_none()])?;
                }
                if work_records::field!(record.fields(), Follows).is_none() {
                    preserve_follows.execute(params![repo, id])?;
                }
            }
        }
    }
    tx.execute(
        "UPDATE plan_carriers SET bootstrapped=bootstrapped OR ?4,
             seen_seq=CASE WHEN ?3 THEN ?2 ELSE seen_seq END,
             replay_before_upload=CASE WHEN ?3 AND ?4 THEN 0 ELSE replay_before_upload END
         WHERE repo=?1 AND carrier='hub'",
        params![
            repo,
            seq,
            skipped.is_empty(),
            final_page && skipped.is_empty()
        ],
    )?;
    Ok(skipped)
}

#[derive(Clone, Copy)]
enum Arrival<'a> {
    Hub(Option<TrackerKind>),
    Spoke {
        sender: &'a MachineId,
        tracker: Option<TrackerKind>,
    },
}

impl Arrival<'_> {
    fn tracker(self) -> Option<TrackerKind> {
        match self {
            Self::Hub(tracker) | Self::Spoke { tracker, .. } => tracker,
        }
    }

    fn origin(self) -> WriteOrigin {
        match self {
            Self::Hub(_) => WriteOrigin::Hub,
            Self::Spoke { tracker, .. } => WriteOrigin::Spoke(tracker),
        }
    }
}

fn apply_changes(
    tx: &mut rusqlite::Transaction<'_>,
    repo: &str,
    records: &[DecodedPlanRecord<'_>],
    fields: ImportFields,
    arrival: Arrival<'_>,
    names: &MachineNames,
) -> StoreResult<Vec<NotTakenRecord>> {
    let arriving = new_comments(tx, records)?;
    let (written, skipped) = apply_each(tx, repo, records, fields, arrival)?;
    let mut touched = written.assignees;
    comments_arrived(tx, &written.comments, &arriving, names, &mut touched)?;
    // A takeover in this same page must win before we restore an assignee.
    super::task_ownership::reassert_in(
        tx,
        &touched,
        matches!(arrival.origin(), WriteOrigin::Spoke(Some(_))),
        arrival.tracker(),
    )?;
    Ok(skipped)
}

pub(super) fn owner_belongs_elsewhere(
    conn: &Connection,
    repo: &str,
    table: &str,
    id: &str,
) -> StoreResult<bool> {
    // New attachments have no local owner. incoming_fields also checks the
    // proposed Work reference, including when an attachment changes owners.
    let sql = match table {
        "tasks" => "SELECT repository_id FROM tasks WHERE id=?1",
        "work_links" => "SELECT repo_id FROM work_links WHERE id=?1",
        "task_comments" => {
            "SELECT t.repository_id FROM task_comments c
            JOIN tasks t ON t.id=c.task_id WHERE c.id=?1"
        }
        "work_settings" => {
            let (owner, _) = work_records::setting_target(id)?;
            return owner_belongs_elsewhere(conn, repo, "tasks", owner.as_str());
        }
        "work_memories" => {
            let memory: Option<(String, Option<String>)> = conn
                .prepare_cached("SELECT repo,owner_id FROM work_memories WHERE id=?1")?
                .query_row([id], |row| Ok((row.get(0)?, row.get(1)?)))
                .optional()?;
            return match memory {
                Some((path, _)) if path != repo => Ok(true),
                Some((_, Some(task))) => owner_belongs_elsewhere(conn, repo, "tasks", &task),
                _ => Ok(false),
            };
        }
        _ => return Ok(owner_repo(conn, table, id)?.is_some_and(|held| held != repo)),
    };
    let held: Option<Option<String>> = conn
        .prepare_cached(sql)?
        .query_row([id], |row| row.get(0))
        .optional()?;
    let selected = super::repositories::repository_id_in(conn, repo)?;
    Ok(held.is_some_and(|held| {
        if repo == PERSONAL_CHANNEL {
            held.is_some()
        } else {
            selected
                .as_ref()
                .is_none_or(|root| held.as_deref() != Some(root.as_str()))
        }
    }))
}

#[derive(Clone, Copy)]
enum ImportFields {
    All,
    FirstRead,
    KeepUnsent,
}

fn incoming_fields(
    conn: &Connection,
    repo: &str,
    record: &DecodedPlanRecord<'_>,
    import: ImportFields,
) -> StoreResult<Vec<PlanField>> {
    let table = table(record.id().kind());
    let target = record.id().as_str();
    if owner_belongs_elsewhere(conn, repo, table, target)? {
        return Err(StoreError::InvalidData(
            "Work belongs to another repository".into(),
        ));
    }
    let pending = match import {
        ImportFields::All => BTreeSet::new(),
        _ => pending_fields(conn, repo, table, target)?,
    };
    let keep_record = matches!(import, ImportFields::KeepUnsent) && pending.contains("");
    let mut fields = Vec::new();
    let repo_root =
        matches!(record.id(), PlanRecordId::Work(id) if id.to_repository_id().is_some());
    for field in record.fields() {
        work_records::validate(field)?;
        if let Some(id) = work_records::reference(field) {
            // Only a Repo root's parent crosses channels. The actual writer
            // still requires that parent to be a known Personal Work.
            if !(repo_root && matches!(field, PlanField::Parent(_)))
                && owner_belongs_elsewhere(conn, repo, "tasks", id.as_str())?
            {
                return Err(StoreError::InvalidData(
                    "Work belongs to another repository".into(),
                ));
            }
        }
        if !keep_record && !pending.contains(field.field()) {
            fields.push(field.clone());
        }
    }
    Ok(fields)
}

#[derive(Default)]
struct Applied {
    comments: Vec<WorkEdit>,
    assignees: Vec<WorkId>,
}

fn apply_records(
    conn: &Connection,
    repo: &str,
    records: &[&DecodedPlanRecord<'_>],
    import: ImportFields,
    arrival: Arrival<'_>,
) -> StoreResult<Applied> {
    let origin = arrival.origin();
    let mut applied = Applied::default();
    let mut rank_changes = BTreeSet::new();
    let mut created = Vec::new();
    for record in records {
        let id = record.id().as_str();
        let fields = incoming_fields(conn, repo, record, import)?;
        if fields.is_empty() {
            continue;
        }
        match record.id() {
            PlanRecordId::Work(work) => {
                let rank = if matches!(origin, WriteOrigin::Spoke(Some(_))) {
                    fields.iter().find_map(|field| match field {
                        PlanField::Rank(rank) => Some(*rank),
                        _ => None,
                    })
                } else {
                    None
                };
                if let Some(rank) = rank {
                    let before: Option<u32> = conn
                        .prepare_cached("SELECT planning_rank FROM tasks WHERE id=?1")?
                        .query_row([id], |row| row.get(0))
                        .optional()?;
                    if before != Some(rank) {
                        rank_changes.insert(id);
                    }
                }
                if arrival.tracker() == Some(TrackerKind::Linear)
                    && fields
                        .iter()
                        .any(|field| matches!(field, PlanField::Assignee(_)))
                {
                    applied.assignees.push(work.clone());
                }
                if work_records::apply_work(conn, repo, work, &fields, origin)?.is_none() {
                    created.push(work);
                }
            }
            PlanRecordId::WorkSetting(_) => {
                work_records::apply_setting(conn, repo, id, &fields, origin)?
            }
            PlanRecordId::UsageRollup { key, .. } => {
                let [PlanField::UsageHourlyRollup(state)] = fields.as_slice() else {
                    return Err(StoreError::InvalidData(
                        "usage rollup measurement missing".into(),
                    ));
                };
                let local: bool = conn
                    .prepare_cached(
                        "SELECT EXISTS(SELECT 1 FROM machines WHERE id=?1 AND is_local=1)",
                    )?
                    .query_row([key.machine.as_str()], |row| row.get(0))?;
                match arrival {
                    Arrival::Hub(_) if local => continue,
                    Arrival::Spoke { sender, .. } if local || sender != &key.machine => {
                        return Err(StoreError::InvalidAuthority(
                            "only the originating Machine can upload its usage rollups".into(),
                        ));
                    }
                    _ => usage_rollups::save(conn, key, state, origin, None)?,
                }
            }
            PlanRecordId::WorkLink(_) => work_records::apply_link(conn, repo, id, &fields, origin)?,
            PlanRecordId::WorkMemory(_) => {
                work_records::apply_memory(conn, repo, id, &fields, origin)?
            }
            PlanRecordId::Comment(_) => applied.comments.extend(work_records::apply_comment(
                conn, repo, id, &fields, origin,
            )?),
            _ => return Err(StoreError::InvalidData("unsupported plan record ID".into())),
        }
    }
    if let WriteOrigin::Spoke(tracker) = origin {
        for id in created {
            work_records::queue_creation(conn, id, tracker)?;
        }
    }
    let mut projects = BTreeMap::new();
    for task in rank_changes {
        if let Some(id) = work_records::inherited_project_in(conn, task, None)? {
            projects.insert(id.to_string(), id);
        }
    }
    for id in projects.values() {
        super::planning_order::send_local_order_in(conn, id)?;
    }
    Ok(applied)
}

/// Order dependencies carried in this page, retaining arrival order where possible.
/// Leave cycles for the writer to validate so other records can still be saved.
fn dependencies_first<'a>(records: &'a [DecodedPlanRecord<'_>]) -> Vec<&'a DecodedPlanRecord<'a>> {
    let mut positions = HashMap::with_capacity(records.len());
    let mut dependents = vec![Vec::new(); records.len()];
    let mut waiting = vec![0; records.len()];
    for (index, record) in records.iter().enumerate() {
        if let PlanRecordId::Work(id) = record.id() {
            positions.entry(id.as_str()).or_insert(index);
        }
    }
    for (index, record) in records.iter().enumerate() {
        for id in needs(record.fields()) {
            if let Some(parent) = positions.get(id) {
                dependents[*parent].push(index);
                waiting[index] += 1;
            }
        }
    }
    let priority = |index: usize| {
        let record = &records[index];
        let order = match record.id().kind() {
            Work => 0,
            WorkLink
                if record
                    .fields()
                    .iter()
                    .any(|field| matches!(field, PlanField::UnlinkedAt(Some(_)))) =>
            {
                1
            }
            WorkLink => 2,
            _ => 3,
        };
        (order, index)
    };
    let mut ready: BTreeSet<_> = (0..records.len())
        .filter(|&index| waiting[index] == 0)
        .map(priority)
        .collect();
    let mut ordered = Vec::with_capacity(records.len());
    while let Some((_, index)) = ready.pop_first() {
        ordered.push(&records[index]);
        for &child in &dependents[index] {
            waiting[child] -= 1;
            if waiting[child] == 0 {
                ready.insert(priority(child));
            }
        }
    }
    ordered.extend(
        (0..records.len())
            .filter(|&index| waiting[index] > 0)
            .map(|index| &records[index]),
    );
    ordered
}

fn apply_each(
    tx: &mut rusqlite::Transaction<'_>,
    repo: &str,
    records: &[DecodedPlanRecord<'_>],
    fields: ImportFields,
    arrival: Arrival<'_>,
) -> StoreResult<(Applied, Vec<NotTakenRecord>)> {
    let ordered = dependencies_first(records);
    let together = tx.savepoint()?;
    if let Ok(written) = apply_records(&together, repo, &ordered, fields, arrival) {
        together.commit()?;
        return Ok((written, Vec::new()));
    }
    drop(together);
    let (mut written, mut skipped) = (Applied::default(), Vec::new());
    for record in ordered {
        let one = tx.savepoint()?;
        match apply_records(&one, repo, &[record], fields, arrival) {
            Ok(edits) => {
                one.commit()?;
                written.comments.extend(edits.comments);
                written.assignees.extend(edits.assignees);
            }
            Err(error) => {
                drop(one);
                let kind = record.id().kind();
                let id = record.wire_id();
                tracing::warn!(%id, %error, "skipped a plan record that cannot be written here");
                skipped.push(NotTakenRecord {
                    kind,
                    id: id.to_owned(),
                    reason: format!("{kind:?} {id} could not be written: {error}"),
                });
            }
        }
    }
    Ok((written, skipped))
}

/// The comments in `records` this Machine does not have yet.
fn new_comments<'a>(
    conn: &Connection,
    records: &'a [DecodedPlanRecord<'_>],
) -> StoreResult<BTreeSet<&'a str>> {
    let mut exists =
        conn.prepare_cached("SELECT EXISTS(SELECT 1 FROM task_comments WHERE id=?1)")?;
    let mut new = BTreeSet::new();
    for record in records {
        if let PlanRecordId::Comment(id) = record.id() {
            if !exists.query_row([id.as_str()], |row| row.get::<_, bool>(0))? {
                new.insert(id.as_str());
            }
        }
    }
    Ok(new)
}

/// What a comment from another Machine carries besides its row: an
/// ownership entry, which joins the Task's log, and a person's direction,
/// which steers the Task as a comment made here would. An open claim here
/// that the arrived log no longer shows is claimed again.
fn comments_arrived(
    tx: &rusqlite::Transaction<'_>,
    edits: &[WorkEdit],
    arriving: &BTreeSet<&str>,
    names: &MachineNames,
    touched: &mut Vec<WorkId>,
) -> StoreResult<()> {
    let comments = edits
        .iter()
        .filter(|edit| matches!(edit.change, WorkValue::CommentContent(_)))
        .map(|edit| edit.target.as_str())
        .collect::<BTreeSet<_>>();

    for id in comments {
        let (task, comment) = tx.query_row(
            "SELECT id,body,author,created_at,task_id FROM task_comments WHERE id=?1",
            [id],
            |row| {
                Ok((
                    row.get::<_, WorkId>(4)?,
                    super::task_comments::read_comment(row)?,
                ))
            },
        )?;
        super::task_ownership::ingest_marker_in(
            tx,
            &task,
            &comment.body,
            super::task_ownership::provider_order(comment.created_at.as_deref()),
            names,
        )?;
        if arriving.contains(id) {
            super::task_comments::comment_steer_in(tx, &task, &comment)?;
        }
        touched.push(task);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::planning_sync::{TrackerKind, TrackerReading};
    use crate::sqlite::planning_write;
    use crate::sqlite::task_ownership::CLOCK_MS;
    use crate::work::task::{NewTask, TaskUpdate};
    use crate::work::wave::Wave;
    use loopflow_model::id::WaveId;

    const REPO: &str = "/repo";

    fn fixture_repository() -> RepositoryId {
        RepositoryId::parse("repo_11111111111111111111111111111111").unwrap()
    }

    fn machine(dir: &tempfile::TempDir, name: &str) -> SqliteStore {
        let store = crate::test_fixture::open(&dir.path().join(name)).unwrap();
        crate::test_fixture::bind_repository(&store, REPO, &fixture_repository());
        store
    }

    #[test]
    fn a_fresh_migration_stamps_the_builds_planning_epoch() {
        let dir = tempfile::tempdir().unwrap();
        let conn = Connection::open(dir.path().join("fresh.db")).unwrap();
        assert!(matches!(plan_epoch(&conn), Err(StoreError::InvalidData(_))));
        crate::migration_runner::apply_sqlite(
            &crate::test_fixture::build(),
            &conn,
            &crate::test_fixture::observers(),
        )
        .unwrap();
        assert_eq!(plan_epoch(&conn).unwrap(), PLAN_PROTOCOL_VERSION);
        conn.execute("DELETE FROM plan_epoch", []).unwrap();
        assert!(matches!(plan_epoch(&conn), Err(StoreError::InvalidData(_))));
    }

    fn plan_state(conn: &Connection) -> Vec<Vec<Vec<rusqlite::types::Value>>> {
        [
            "tasks",
            "work_links",
            "work_settings",
            "usage_hourly_rollups",
            "work_memories",
            "task_comments",
            "plan_changes",
            "plan_carriers",
            "plan_unsent",
            "plan_outgoing",
            "plan_received",
        ]
        .map(|table| {
            let mut query = conn.prepare(&format!("SELECT * FROM {table}")).unwrap();
            let columns = query.column_count();
            query
                .query_map([], |row| {
                    (0..columns).map(|column| row.get(column)).collect()
                })
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        })
        .into()
    }

    #[test]
    fn plan_sync_refuses_a_newer_epoch_even_on_an_already_open_store() {
        let dir = tempfile::tempdir().unwrap();
        let store = machine(&dir, "store.db");
        let (_, task) = task(&store, "local");
        let repo = store.repository_id(REPO).unwrap().unwrap();
        let hub = "hub";
        let names = MachineNames::default();
        store
            .select_carrier(REPO, &SyncScope::repository(repo.clone()), hub)
            .unwrap();
        store
            .import_hub_records(
                REPO,
                &SyncScope::repository(repo.clone()),
                &[],
                1,
                &names,
                hub,
                None,
            )
            .unwrap();
        let (upload, _) = store
            .stage_plan_upload(
                REPO,
                &SyncScope::repository(repo.clone()),
                hub,
                None,
                usize::MAX,
            )
            .unwrap()
            .unwrap();
        store
            .receive_plan_upload(REPO, &upload, &names, None)
            .unwrap();
        let mut page = store
            .plan_records_since(
                REPO,
                &SyncScope::repository(fixture_repository()),
                0,
                usize::MAX,
            )
            .unwrap();
        page.seq += 1;
        let path = dir.path().join("store.db");
        let mut external = Connection::open(&path).unwrap();
        let newer = PLAN_PROTOCOL_VERSION + 1;
        let upgrade = external.transaction().unwrap();
        upgrade
            .execute("UPDATE plan_epoch SET protocol_version=?1", [newer])
            .unwrap();
        upgrade.execute(
            "INSERT INTO schema_migrations(version,applied_at) VALUES ('raise_plan_epoch_fixture',unixepoch())",
            [],
        ).unwrap();
        upgrade.commit().unwrap();
        let before = plan_state(&external);

        let reopened = SqliteStore::open_read_only_validated(
            &path,
            false,
            false,
            &crate::test_fixture::build(),
            &crate::test_fixture::observers(),
            crate::test_fixture::key,
        )
        .unwrap();
        assert_eq!(reopened.task(&task).unwrap().unwrap().title, "local");
        assert_eq!(store.plan_carrier(REPO).unwrap().unwrap().seen_seq, Some(1));
        for result in [
            store.plan_change_sequence().map(drop),
            store
                .plan_records_since(
                    REPO,
                    &SyncScope::repository(fixture_repository()),
                    1,
                    usize::MAX,
                )
                .map(drop),
            store.plan_unsent(REPO, hub, 1).map(drop),
            store.require_plan_epoch(),
            store
                .stage_plan_upload(
                    REPO,
                    &SyncScope::repository(repo.clone()),
                    hub,
                    None,
                    usize::MAX,
                )
                .map(drop),
            store
                .stage_plan_upload(
                    REPO,
                    &SyncScope::repository(repo.clone()),
                    "other",
                    None,
                    usize::MAX,
                )
                .map(drop),
            store.acknowledge_plan_upload(
                REPO,
                &SyncScope::repository(repo.clone()),
                hub,
                upload.sender_seq,
                &[],
            ),
            store
                .import_hub_records(
                    REPO,
                    &SyncScope::repository(repo.clone()),
                    &page.records,
                    page.seq,
                    &names,
                    hub,
                    None,
                )
                .map(drop),
            store
                .apply_replica_page(
                    REPO,
                    &SyncScope::repository(repo.clone()),
                    &page,
                    &names,
                    hub,
                    None,
                )
                .map(drop),
            store
                .receive_plan_upload(REPO, &upload, &names, None)
                .map(drop),
            store
                .select_carrier(REPO, &SyncScope::repository(repo.clone()), hub)
                .map(drop),
            store
                .select_carrier(REPO, &SyncScope::repository(repo.clone()), "other")
                .map(drop),
            store.record_carrier_exchange(
                REPO,
                &SyncScope::repository(repo.clone()),
                hub,
                Err("no connection"),
            ),
            store.record_tracker_reading(REPO, &repo, &MachineId::new(), Err("offline")),
            store.forget_carrier(),
        ] {
            assert!(
                matches!(result, Err(StoreError::PlanEpochMismatch { store, build })
                    if store == newer && build == PLAN_PROTOCOL_VERSION),
                "{result:?}"
            );
        }
        assert_eq!(plan_state(&external), before);
    }

    #[test]
    fn stale_page_versions_cannot_reuse_an_import_cursor_or_upload_receipt() {
        let dir = tempfile::tempdir().unwrap();
        let store = machine(&dir, "store.db");
        task(&store, "local");
        let names = MachineNames::default();
        let repo = store.repository_id(REPO).unwrap().unwrap();
        store
            .select_carrier(REPO, &SyncScope::repository(repo.clone()), "hub")
            .unwrap();
        let mut page = store
            .plan_records_since(
                REPO,
                &SyncScope::repository(fixture_repository()),
                0,
                usize::MAX,
            )
            .unwrap();
        store
            .import_hub_records(
                REPO,
                &SyncScope::repository(repo.clone()),
                &[],
                page.seq + 1,
                &names,
                "hub",
                None,
            )
            .unwrap();
        let (mut upload, _) = store
            .stage_plan_upload(
                REPO,
                &SyncScope::repository(repo.clone()),
                "hub",
                None,
                usize::MAX,
            )
            .unwrap()
            .unwrap();
        store
            .receive_plan_upload(REPO, &upload, &names, None)
            .unwrap();
        let external = Connection::open(dir.path().join("store.db")).unwrap();
        let snapshot = || plan_state(&external);
        let before = snapshot();
        page.protocol_version -= 1;
        upload.protocol_version -= 1;
        for result in [
            store.apply_replica_page(
                REPO,
                &SyncScope::repository(repo.clone()),
                &page,
                &names,
                "hub",
                None,
            ),
            store.receive_plan_upload(REPO, &upload, &names, None),
        ] {
            assert!(
                matches!(result, Err(StoreError::InvalidData(reason)) if reason.contains("protocol"))
            );
        }
        assert_eq!(snapshot(), before);
    }

    #[test]
    fn malformed_plan_pages_leave_every_ingress_path_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let store = machine(&dir, "store.db");
        let names = MachineNames::default();
        let repo = store.repository_id(REPO).unwrap().unwrap();
        store
            .select_carrier(REPO, &SyncScope::repository(repo.clone()), "hub")
            .unwrap();
        let (_, task) = task(&store, "local");
        store
            .import_hub_records(
                REPO,
                &SyncScope::repository(repo.clone()),
                &[],
                1,
                &names,
                "hub",
                None,
            )
            .unwrap();
        let (upload, _) = store
            .stage_plan_upload(
                REPO,
                &SyncScope::repository(repo.clone()),
                "hub",
                None,
                usize::MAX,
            )
            .unwrap()
            .unwrap();
        assert!(store
            .receive_plan_upload(REPO, &upload, &names, None)
            .unwrap()
            .is_empty());
        // Reset the cursor with an upload still on disk for this hub.
        crate::test_fixture::rebind_repository(&store, REPO);
        bind_back(&store);
        assert_eq!(
            store
                .select_carrier(REPO, &SyncScope::repository(repo.clone()), "hub")
                .unwrap()
                .seen_seq,
            None
        );
        let good = PlanRecord {
            kind: Work,
            id: task.to_string(),
            fields: vec![PlanField::Title(Some(
                "would change the local title".into(),
            ))],
        };
        let wrong_fields = PlanRecord {
            kind: Work,
            id: task.to_string(),
            fields: vec![PlanField::MemoryText("not Work".into())],
        };
        let wrong_id = PlanRecord {
            kind: Comment,
            id: "task_22222222222222222222222222222222".into(),
            fields: vec![PlanField::CommentTask(task.clone())],
        };
        let wrong_setting_id = PlanRecord {
            kind: WorkSetting,
            id: format!("{task}:skills..agent"),
            fields: vec![PlanField::SettingValue(None)],
        };
        let wrong_rollup_id = PlanRecord {
            kind: UsageHourlyRollup,
            id: task.to_string(),
            fields: vec![PlanField::UsageHourlyRollup(
                loopflow_model::plan::UsageRollupState::EMPTY,
            )],
        };
        let external = Connection::open(dir.path().join("store.db")).unwrap();
        let before = plan_state(&external);
        for (bad, reason) in [
            (wrong_fields, "carries a field of another kind"),
            (wrong_id, "has an invalid ID for its kind"),
            (wrong_setting_id, "has an invalid ID for its kind"),
            (wrong_rollup_id, "has an invalid ID for its kind"),
        ] {
            let expected = format!("{:?} {} {reason}", bad.kind, bad.id);
            let page = PlanChangesResponse {
                protocol_version: PLAN_PROTOCOL_VERSION,
                records: vec![good.clone(), bad],
                seq: 100,
                more: false,
            };
            let request = PlanApplyRequest {
                sender_seq: upload.sender_seq + 1,
                records: page.records.clone(),
                ..upload.clone()
            };
            for result in [
                store.import_hub_records(
                    REPO,
                    &SyncScope::repository(repo.clone()),
                    &page.records,
                    page.seq,
                    &names,
                    "hub",
                    None,
                ),
                store.apply_replica_page(
                    REPO,
                    &SyncScope::repository(repo.clone()),
                    &page,
                    &names,
                    "hub",
                    None,
                ),
                store.receive_plan_upload(REPO, &request, &names, None),
                store.receive_plan_upload(
                    REPO,
                    &PlanApplyRequest {
                        sender_seq: upload.sender_seq,
                        ..request
                    },
                    &names,
                    None,
                ),
            ] {
                assert!(
                    matches!(result, Err(StoreError::InvalidData(ref message)) if message == &expected),
                    "{result:?}"
                );
            }
            assert_eq!(plan_state(&external), before);
        }
    }

    #[test]
    fn rewrite_adoption_project_ids() {
        use crate::migration_runner::{
            apply_before_migration, apply_pending_migrations, upgrade_from_migration,
        };
        use crate::test_fixture::{build, observers};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("spoke");
        let conn = Connection::open(&path).unwrap();
        crate::test_fixture::seed_adoption_projects(&conn, REPO);
        let migration = "rewrite_adoption_project_ids";
        conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
        apply_before_migration(&observers(), &build(), &conn, migration);
        let hub = crate::test_fixture::open(&dir.path().join("hub")).unwrap();
        let repo: RepositoryId = conn
            .query_row(
                "SELECT id FROM repository_plans WHERE repo='/repo'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        crate::test_fixture::bind_repository(&hub, REPO, &repo);
        conn.execute_batch(r#"
            INSERT INTO plan_carriers(repo,carrier,peer) VALUES('/repo','hub','hub');
            INSERT OR IGNORE INTO plan_unsent SELECT '/repo','work_links',id,'' FROM work_links;
            INSERT INTO steers(id,project_id,source,revision,author,text,created_at)
                SELECT '44444444-2222-4333-8444-555555555555',id,'source','1','author','text',5 FROM projects WHERE external_project_id='second';
            INSERT INTO project_events(project_id,kind_json,created_at) SELECT id,'{}',5 FROM projects;
            UPDATE waves SET current_project_id=(SELECT id FROM projects WHERE wave_id=waves.id);
            INSERT INTO project_changes(id,project_id,value_json)
                SELECT '55555555-2222-4333-8444-555555555555',id,'{"field":"project_name","value":"Name"}' FROM projects WHERE external_project_id='second';
            INSERT INTO tracker_actions(id,project_id,kind,value_json,phase,tracker)
                SELECT id,project_id,'field',value_json,'confirmed','linear' FROM project_changes;
            INSERT INTO tracker_actions(id,task_id,kind,value_json,phase,tracker)
                SELECT '66666666-2222-4333-8444-555555555555',id,'create',
                    json_array(json_object('field','task_project','value',project_id)),'queued','linear'
                FROM tasks WHERE issue_identifier='OPS-1';
        "#).unwrap();
        let page = pending_plan_records(&conn, REPO, None, usize::MAX).unwrap();
        let frozen = serde_json::to_string(&page).unwrap();
        let error = crate::test_fixture::upload(&hub, REPO, page.records).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("WorkLink link_project_adoption_"),
            "{error}"
        );
        let other = r#"{ "records": [], "next": null }"#;
        conn.execute(
            "INSERT INTO plan_outgoing VALUES(?1,'hub',7,?2),('other','hub',9,?3)",
            params![repo, frozen, other],
        )
        .unwrap();

        let waves = [
            ("11111111-2222-4333-8444-555555555555", "second"),
            ("22222222-2222-4333-8444-555555555555", "third"),
        ];
        let held = |wave: &WaveId| {
            let id = crate::sqlite::children::held_wave_project_in(&conn, wave)
                .unwrap()
                .unwrap();
            let external: String = conn
                .query_row(
                    "SELECT external_project_id FROM projects WHERE id=?1",
                    [id.as_str()],
                    |r| r.get(0),
                )
                .unwrap();
            (id, external)
        };
        for (wave, external) in waves {
            let legacy: String = conn
                .query_row(
                    "SELECT external_project_id FROM projects WHERE wave_id=?1 ORDER BY created_at,id LIMIT 1",
                    [wave],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(legacy, external);
        }
        upgrade_from_migration(&observers(), &build(), &conn, migration);
        for (wave, external) in waves {
            let wave = wave.parse().unwrap();
            assert_eq!(
                held(&wave),
                (
                    loopflow_model::durable::ProjectId::for_wave(&wave),
                    external.to_owned()
                )
            );
        }
        let outgoing = |id: &str| {
            conn.query_row(
                "SELECT page FROM plan_outgoing WHERE repository_id=?1",
                [id],
                |r| r.get::<_, Option<String>>(0),
            )
            .unwrap()
        };
        assert_eq!(outgoing(repo.as_str()), None);
        assert_eq!(outgoing("other").as_deref(), Some(other));
        let parent: String = conn
            .query_row(
                "SELECT p.external_project_id FROM tasks t JOIN projects p ON p.id=t.project_id
             WHERE t.issue_identifier='OPS-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(parent, "second");
        assert_no_adoption_ids(&conn);
        drop(conn);
        let spoke = crate::test_fixture::open(&path).unwrap();
        exchange(&spoke, &hub);
        assert!(spoke.plan_carrier(REPO).unwrap().unwrap().error.is_none());
        assert_eq!(unsent(&spoke), 0);

        let peer = Connection::open_in_memory().unwrap();
        crate::test_fixture::seed_adoption_projects(&peer, REPO);
        apply_pending_migrations(&observers(), &build(), &peer);
        let links = |conn: &Connection| {
            conn.prepare("SELECT id FROM work_links ORDER BY id")
                .unwrap()
                .query_map([], |r| r.get::<_, String>(0))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
        };
        let expected = links(&peer);
        assert_eq!(expected.len(), 3);
        for id in &expected {
            loopflow_model::plan::WorkLinkId::parse(id).unwrap();
        }
        assert_eq!(links(&spoke.conn.lock().unwrap()), expected);
        assert_eq!(links(&hub.conn.lock().unwrap()), expected);
    }

    fn assert_no_adoption_ids(conn: &Connection) {
        let mut columns = conn
            .prepare(
                "SELECT m.name,c.name FROM sqlite_master m,pragma_table_info(m.name) c
                 WHERE m.type='table' AND c.type='TEXT'",
            )
            .unwrap();
        let mut rows = columns.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            let table: String = row.get(0).unwrap();
            let column: String = row.get(1).unwrap();
            let sql = format!(
                r#"SELECT EXISTS(SELECT 1 FROM "{table}" WHERE "{column}" GLOB '*project_adoption_*')"#
            );
            assert!(
                !conn.query_row(&sql, [], |r| r.get::<_, bool>(0)).unwrap(),
                "{table}.{column}"
            );
        }
    }

    #[test]
    fn hub_steers_restore_the_sender_from_the_comment_marker() {
        use loopflow_model::comment::TaskCommentAuthor;
        use loopflow_model::plan::CommentContent;
        let dir = tempfile::tempdir().unwrap();
        let (hub, spoke) = (machine(&dir, "hub"), machine(&dir, "spoke"));
        let task = WorkId::new();
        let root = hub.repository_id(REPO).unwrap().unwrap();
        let records = vec![
            PlanRecord {
                kind: Work,
                id: task.to_string(),
                fields: vec![
                    PlanField::Parent(Some(WorkId::from(&root))),
                    PlanField::Title(Some("Review".into())),
                ],
            },
            PlanRecord {
                kind: Comment,
                id: uuid::Uuid::new_v4().to_string(),
                fields: vec![
                    PlanField::CommentTask(task.clone()),
                    PlanField::CommentContent(CommentContent {
                        body: "Review this <!-- loopflow-steer:1 --> <!-- loopflow-session:primary -->"
                            .into(),
                        author: TaskCommentAuthor::Person { name: Some("Author".into()) },
                        created_at: None,
                    }),
                ],
            },
        ];
        assert!(crate::test_fixture::upload(&hub, REPO, records)
            .unwrap()
            .is_empty());
        exchange(&spoke, &hub);
        for store in [&hub, &spoke] {
            let pending = store.pending_task_steers(&task).unwrap();
            assert_eq!(pending.len(), 1);
            assert_eq!(pending[0].sender_session_id.as_deref(), Some("primary"));
        }
    }

    #[test]
    fn legacy_work_links_and_comments_round_trip_through_the_hub() {
        use loopflow_model::comment::TaskCommentAuthor;
        use loopflow_model::plan::{CommentContent, LinkBinding};

        let dir = tempfile::tempdir().unwrap();
        let (hub, spoke) = (machine(&dir, "hub"), machine(&dir, "spoke"));
        let work_id = "task_22222222222222222222222222222222";
        let owner: loopflow_model::id::WorkId = work_id.parse().unwrap();
        let root = hub.repository_id(REPO).unwrap().unwrap();
        let link_id = format!("link_{work_id}");
        let comments = ["aBcDeF12-3456-4789-8123-456789abcdef", "1204429107704617"];
        let mut records: Vec<_> = comments
            .iter()
            .map(|id| PlanRecord {
                kind: Comment,
                id: (*id).into(),
                fields: vec![
                    PlanField::CommentTask(owner.clone()),
                    PlanField::CommentContent(CommentContent {
                        body: "portable comment".into(),
                        author: TaskCommentAuthor::Integration,
                        created_at: None,
                    }),
                ],
            })
            .collect();
        records.extend([
            PlanRecord {
                kind: WorkLink,
                id: link_id.clone(),
                fields: vec![
                    PlanField::LinkOwner(owner),
                    PlanField::Binding(LinkBinding {
                        domain: "tracker".into(),
                        provider: "linear".into(),
                        external_kind: "issue".into(),
                        external_id: "legacy".into(),
                    }),
                ],
            },
            PlanRecord {
                kind: Work,
                id: work_id.into(),
                fields: vec![
                    PlanField::Parent(Some(WorkId::from(&root))),
                    PlanField::Title(Some("legacy Task".into())),
                ],
            },
        ]);
        let refused = crate::test_fixture::upload(&hub, REPO, records).unwrap();
        assert!(refused.is_empty(), "{refused:?}");
        exchange(&spoke, &hub);
        for store in [&hub, &spoke] {
            let task = WorkId::parse(work_id).unwrap();
            assert_eq!(store.task(&task).unwrap().unwrap().title, "legacy Task");
            let thread = store.task_comment_thread(&task).unwrap().thread;
            assert_eq!(thread.comments.len(), comments.len());
            for id in comments {
                assert!(thread.comments.iter().any(|comment| {
                    comment.id == id.to_ascii_lowercase() && comment.body == "portable comment"
                }));
            }
            let conn = store.conn.lock().unwrap();
            let fields = work_records::read(&conn, "work_links", &link_id).unwrap();
            assert!(fields.contains(&PlanField::LinkOwner(work_id.parse().unwrap())));
        }
    }

    #[test]
    fn a_hub_tracker_reading_survives_a_failed_refresh_until_the_hub_changes() {
        let dir = tempfile::tempdir().unwrap();
        let laptop = machine(&dir, "laptop");
        let mini = MachineId::new();
        laptop
            .select_carrier(
                REPO,
                &SyncScope::repository(fixture_repository()),
                mini.as_str(),
            )
            .unwrap();
        let reading = TrackerReading {
            tracker: Some(TrackerKind::Linear),
            actions: Vec::new(),
            needs_sign_in: true,
        };
        laptop
            .record_tracker_reading(REPO, &fixture_repository(), &mini, Ok(&reading))
            .unwrap();
        let saved = laptop.hub_tracker_reading(REPO, &mini).unwrap().unwrap();
        let received = saved.saved.unwrap();
        assert_eq!(received.0, reading);

        laptop
            .record_tracker_reading(REPO, &fixture_repository(), &mini, Err("offline"))
            .unwrap();
        let stale = laptop.hub_tracker_reading(REPO, &mini).unwrap().unwrap();
        assert_eq!(stale.saved, Some(received));
        assert_eq!(stale.error.as_deref(), Some("offline"));

        let other = MachineId::new();
        laptop
            .select_carrier(
                REPO,
                &SyncScope::repository(fixture_repository()),
                other.as_str(),
            )
            .unwrap();
        laptop
            .record_tracker_reading(REPO, &fixture_repository(), &mini, Ok(&reading))
            .unwrap();
        let empty = laptop.hub_tracker_reading(REPO, &other).unwrap().unwrap();
        assert!(empty.saved.is_none());
        assert!(empty.error.is_none());
    }

    /// The wall clock every later save in this test reads.
    fn at(ms: i64) {
        CLOCK_MS.with(|clock| clock.set(Some(ms)));
    }

    fn exchange(laptop: &SqliteStore, hub: &SqliteStore) {
        crate::test_fixture::exchange(laptop, REPO, hub, REPO);
    }

    fn unsent(store: &SqliteStore) -> usize {
        let carrier = store.plan_carrier(REPO).unwrap().unwrap();
        store.plan_unsent(REPO, &carrier.peer, 0).unwrap().count
    }

    fn rename_wave(store: &SqliteStore, wave: &WaveId, name: &str) {
        let mut conn = store.conn.lock().unwrap();
        let tx = conn.transaction().unwrap();
        planning_write::local(
            &tx,
            &WorkEdit::for_target(wave.as_str(), &[WorkValue::WaveName(name.into())]),
        )
        .unwrap();
        tx.commit().unwrap();
    }

    fn task(store: &SqliteStore, title: &str) -> (WaveId, WorkId) {
        let wave = Wave::new(WaveId::new(), "plan".into(), REPO.into());
        crate::test_fixture::wave(store, &wave);
        let project = store.seed_project(wave.id()).unwrap().id;
        let task = WorkId::new();
        store
            .create_task(&NewTask {
                parent_task_id: None,
                repository_id: crate::test_fixture::repository(store, REPO),
                id: task.clone(),
                project_id: Some(project),
                title: title.into(),
                description: "Brief".into(),
                due_date: None,
            })
            .unwrap();
        (wave.id().clone(), task)
    }

    fn retitle(store: &SqliteStore, task: &WorkId, title: &str) {
        let revision = store.task(task).unwrap().unwrap().revision;
        store
            .edit_task(
                task,
                revision,
                &TaskUpdate {
                    title: Some(title.into()),
                    ..Default::default()
                },
            )
            .unwrap();
    }

    fn title(store: &SqliteStore, task: &WorkId) -> String {
        store.task(task).unwrap().unwrap().title
    }

    fn bind_back(store: &SqliteStore) {
        store
            .register_repository(
                REPO,
                &store.repository_registration(REPO).unwrap(),
                &fixture_repository(),
                true,
                None,
            )
            .unwrap();
    }

    #[test]
    fn earlier_work_closes_survive_bind_back() {
        use crate::execution::TaskState;
        use crate::sqlite::children::{ChildChoice, ChildPolicy};
        use loopflow_model::comment::{TaskComment, TaskCommentAuthor};

        let dir = tempfile::tempdir().unwrap();
        let laptop = machine(&dir, "laptop");
        let hub = machine(&dir, "hub");
        let (wave, id) = task(&laptop, "Invoice");
        rename_wave(&laptop, &wave, "shared");
        let project = laptop.task(&id).unwrap().unwrap().project_id;
        let add = |title: &str, parent_task_id| {
            let id = WorkId::new();
            laptop
                .create_task(&NewTask {
                    id: id.clone(),
                    title: title.into(),
                    description: String::new(),
                    due_date: None,
                    repository_id: fixture_repository(),
                    project_id: project.clone(),
                    parent_task_id,
                })
                .unwrap();
            id
        };
        let reopen = add("Reopen", None);
        let untouched = add("Untouched", None);
        let parent = add("Parent", None);
        let child = add("Child", Some(parent.clone()));
        let offline = add("Offline", None);
        laptop
            .abandon_task_now(&reopen, "Old reason", None)
            .unwrap();
        laptop
            .complete_task_now(&laptop.task(&untouched).unwrap().unwrap(), None, None)
            .unwrap();
        exchange(&laptop, &hub);
        hub.reopen_task(&untouched, None).unwrap();
        retitle(&hub, &id, "Updated on hub");
        laptop
            .complete_task_now(&laptop.task(&offline).unwrap().unwrap(), None, None)
            .unwrap();
        let local = add("Local only", None);
        let selected = crate::test_fixture::rebind_repository(&laptop, REPO);
        let other = crate::test_fixture::open(&dir.path().join("other")).unwrap();
        crate::test_fixture::bind_repository(&other, REPO, &selected);
        // The selected plan has not finished its first read yet.
        laptop.reopen_task(&reopen, None).unwrap();
        exchange(&laptop, &other);
        let invoice = laptop.task(&id).unwrap().unwrap();
        let patch = TaskUpdate {
            title: Some("Changed".into()),
            ..Default::default()
        };
        for result in [
            laptop.validate_task_planning(&invoice),
            laptop.require_task_run(&id),
            laptop.edit_task(&id, invoice.revision, &patch).map(drop),
        ] {
            assert!(
                matches!(result, Err(StoreError::EarlierPlan { repository, .. }) if repository == fixture_repository())
            );
        }
        let sequence = || {
            let conn = laptop.conn.lock().unwrap();
            conn.query_row(
                "SELECT seq FROM plan_changes WHERE repo=?1 AND owner_table='tasks' AND owner_id=?2",
                params![REPO, id],
                |row| row.get::<_, i64>(0),
            ).unwrap()
        };
        let before = sequence();
        laptop.complete_task_now(&invoice, None, None).unwrap();
        let completed = sequence();
        assert!(completed > before);
        laptop.reopen_task(&id, None).unwrap();
        let reopened = sequence();
        assert!(reopened > completed);
        laptop.abandon_task_now(&id, "Retired", None).unwrap();
        assert!(sequence() > reopened);
        let local_task = laptop.task(&local).unwrap().unwrap();
        laptop.complete_task_now(&local_task, None, None).unwrap();
        assert_eq!(laptop.task_state(&id).unwrap(), TaskState::Abandoned);
        laptop
            .complete_task_now(
                &laptop.task(&parent).unwrap().unwrap(),
                None,
                Some(&ChildChoice::any(ChildPolicy::Abandon)),
            )
            .unwrap();
        let comment = "1204429107704617";
        laptop
            .append_task_comment(
                &offline,
                &TaskComment {
                    id: comment.into(),
                    author: TaskCommentAuthor::Integration,
                    body: "Follow up".into(),
                    created_at: Some("2026-12-05T00:00:00Z".into()),
                },
            )
            .unwrap();
        assert_eq!(laptop.comment_carrier(&offline, comment).unwrap(), None);
        assert_eq!(unsent(&laptop), 0);
        assert!(laptop
            .sync_status()
            .unwrap()
            .channels
            .iter()
            .all(|c| c.pending_unsent == 0));
        assert!(!laptop.plan_sync_repositories().unwrap()[REPO]);
        assert!(laptop
            .stage_plan_upload(
                REPO,
                &SyncScope::repository(selected),
                "hub",
                None,
                usize::MAX
            )
            .unwrap()
            .is_none());
        exchange(&laptop, &other);
        assert!(other.task(&id).unwrap().is_none());
        assert!(other.task(&local).unwrap().is_none());

        bind_back(&laptop);
        exchange(&laptop, &hub);
        assert_eq!(unsent(&laptop), 0);
        assert_eq!(
            laptop
                .comment_carrier(&offline, comment)
                .unwrap()
                .as_deref(),
            Some("hub")
        );
        for store in [&laptop, &hub] {
            assert_eq!(title(store, &id), "Updated on hub");
            assert_eq!(store.task_state(&id).unwrap(), TaskState::Abandoned);
            assert_eq!(store.task_state(&child).unwrap(), TaskState::Abandoned);
            for done in [&local, &parent, &offline] {
                assert_eq!(store.task_state(done).unwrap(), TaskState::Done);
            }
            for open in [&reopen, &untouched] {
                assert_eq!(store.task_state(open).unwrap(), TaskState::Unstarted);
            }
            let fields =
                work_records::read(&store.conn.lock().unwrap(), "tasks", reopen.as_str()).unwrap();
            assert!(fields.contains(&PlanField::EndReason(None)), "{fields:?}");
        }
    }

    #[test]
    fn bind_back_retries_the_receipt_before_merging_later_edits() {
        let dir = tempfile::tempdir().unwrap();
        let (laptop, hub) = (machine(&dir, "laptop"), machine(&dir, "hub"));
        let (_, id) = task(&laptop, "original");
        exchange(&laptop, &hub);
        for local_edit in [false, true] {
            retitle(&laptop, &id, "sent");
            let sent = stage_upload(&laptop);
            assert!(hub
                .receive_plan_upload(REPO, &sent, &Default::default(), None)
                .unwrap()
                .is_empty());
            retitle(&hub, &id, "later hub title");
            if local_edit {
                retitle(&laptop, &id, "later local title");
            }
            crate::test_fixture::rebind_repository(&laptop, REPO);
            bind_back(&laptop);
            exchange(&laptop, &hub);
            for store in [&laptop, &hub] {
                assert_eq!(
                    title(store, &id),
                    if local_edit {
                        "later local title"
                    } else {
                        "later hub title"
                    }
                );
            }
            assert_eq!(unsent(&laptop), 0);
        }
    }

    #[test]
    fn bind_back_after_changing_or_clearing_hubs_discards_old_edits_and_pages() {
        for clear in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let (laptop, hub) = (machine(&dir, "laptop"), machine(&dir, "hub"));
            let (_, id) = task(&laptop, "original");
            exchange(&laptop, &hub);
            retitle(&laptop, &id, "frozen");
            let sent = stage_upload(&laptop);
            let selected = crate::test_fixture::rebind_repository(&laptop, REPO);
            laptop.abandon_task_now(&id, "Retired", None).unwrap();
            if clear {
                laptop.forget_carrier().unwrap();
            } else {
                laptop
                    .select_carrier(REPO, &SyncScope::repository(selected), "other")
                    .unwrap();
            }
            bind_back(&laptop);
            exchange(&laptop, &hub);
            for store in [&laptop, &hub] {
                assert_eq!(title(store, &id), "original");
                assert_eq!(
                    store.task_state(&id).unwrap(),
                    crate::execution::TaskState::Unstarted
                );
            }
            retitle(&laptop, &id, "new edit");
            assert!(stage_upload(&laptop).sender_seq > sent.sender_seq);
        }
    }

    #[test]
    fn rebinding_syncs_only_the_selected_work_and_its_attachments() {
        use crate::test_fixture::{bind_repository, upload};
        use loopflow_model::comment::{TaskComment, TaskCommentAuthor};
        use loopflow_model::plan::LinkBinding;

        const RETAINED_COMMENT: &str = "1204429107704617";
        const SELECTED_COMMENT: &str = "1204429107704618";

        let dir = tempfile::tempdir().unwrap();
        let store = machine(&dir, "local");
        let create = |name: &str, comment: &str| {
            let (wave, task) = task(&store, name);
            rename_wave(&store, &wave, name);
            store
                .append_task_comment(
                    &task,
                    &TaskComment {
                        id: comment.into(),
                        author: TaskCommentAuthor::Integration,
                        body: name.into(),
                        created_at: Some("2026-12-05T00:00:00Z".into()),
                    },
                )
                .unwrap();
            let note = store.add_memory(&task, name, "cli").unwrap();
            store
                .edit_work_settings(&task, None, |settings| {
                    settings.insert("agent".into(), "codex".into());
                    Ok(())
                })
                .unwrap();
            let link = PlanRecord {
                kind: WorkLink,
                id: format!("link_{task}"),
                fields: vec![
                    PlanField::LinkOwner(task.clone()),
                    PlanField::Binding(LinkBinding {
                        domain: "tracker".into(),
                        provider: "linear".into(),
                        external_kind: "issue".into(),
                        external_id: name.into(),
                    }),
                ],
            };
            assert!(upload(&store, REPO, vec![link]).unwrap().is_empty());
            (task, note)
        };
        let (old, old_note) = create("retained", RETAINED_COMMENT);
        let root = WorkId::from(fixture_repository());
        let root_note = store.add_memory(&root, "repository", "cli").unwrap();
        let selected = RepositoryId::new();
        assert!(store
            .register_repository(
                REPO,
                &store.repository_registration(REPO).unwrap(),
                &selected,
                true,
                None
            )
            .unwrap());
        let (current, note) = create("selected", SELECTED_COMMENT);
        let scope = SyncScope::repository(selected.clone());
        let page = store
            .plan_records_since(REPO, &scope, 0, usize::MAX)
            .unwrap();
        let ids = |kind| {
            page.records
                .iter()
                .filter(|r| r.kind == kind)
                .map(|r| r.id.as_str())
                .collect::<BTreeSet<_>>()
        };
        assert!(!ids(Work).contains(old.as_str()));
        assert!(ids(Work).contains(current.as_str()));
        assert_eq!(ids(Comment), BTreeSet::from([SELECTED_COMMENT]));
        assert_eq!(
            ids(WorkMemory),
            BTreeSet::from([note.as_str(), root_note.as_str()])
        );
        assert_eq!(
            ids(WorkLink),
            BTreeSet::from([format!("link_{current}").as_str()])
        );
        assert_eq!(
            ids(WorkSetting),
            BTreeSet::from([format!("{current}:agent").as_str()])
        );

        let hub = MachineId::new();
        store.select_carrier(REPO, &scope, hub.as_str()).unwrap();
        assert_eq!(unsent(&store), page.records.len());
        assert_eq!(store.hub_delivery(&hub).unwrap().unsent, page.records.len());
        let skipped = store
            .import_hub_records(
                REPO,
                &scope,
                &page.records,
                page.seq,
                &Default::default(),
                hub.as_str(),
                None,
            )
            .unwrap();
        assert!(skipped.is_empty(), "{skipped:?}");
        let fresh = crate::test_fixture::open(&dir.path().join("fresh")).unwrap();
        bind_repository(&fresh, REPO, &selected);
        exchange(&fresh, &store);
        for db in [&store, &fresh] {
            let carrier = db.plan_carrier(REPO).unwrap().unwrap();
            assert!(carrier.bootstrapped && carrier.not_taken.is_none());
            assert!(carrier.seen_seq.unwrap() >= page.seq);
            assert_eq!(unsent(db), 0);
        }
        let earlier_task = store.task(&old).unwrap().unwrap();
        store.complete_task_now(&earlier_task, None, None).unwrap();
        assert_eq!(unsent(&store), 0);
        assert_eq!(store.hub_delivery(&hub).unwrap().unsent, 0);

        // Valid references cannot authorize overwriting a retained record by ID.
        let mut edits = Vec::new();
        for (from, to) in [
            (SELECTED_COMMENT, RETAINED_COMMENT),
            (note.as_str(), old_note.as_str()),
        ] {
            let mut edit = page.records.iter().find(|r| r.id == from).unwrap().clone();
            edit.id = to.into();
            edits.push(edit);
        }
        edits.push(PlanRecord {
            kind: Work,
            id: current.to_string(),
            fields: vec![PlanField::Title(Some("accepted".into()))],
        });
        let skipped = upload(&store, REPO, edits).unwrap();
        assert_eq!(skipped.len(), 2);
        assert!(skipped
            .iter()
            .all(|r| r.reason.contains("Work belongs to another repository")));
        assert_eq!(title(&store, &current), "accepted");
    }

    #[test]
    fn work_settings_sync_root_values_overrides_and_removals() {
        let dir = tempfile::tempdir().unwrap();
        let (laptop, hub) = (machine(&dir, "laptop"), machine(&dir, "hub"));
        let (wave, task) = task(&laptop, "Inherit settings");
        exchange(&laptop, &hub);
        let root = laptop
            .work_context_walk(Some(REPO), &[], None)
            .unwrap()
            .nodes
            .pop()
            .unwrap()
            .settings
            .id;
        let wave = WorkId::from(wave);
        for (id, agent) in [(&root, "codex"), (&wave, "claude")] {
            laptop
                .edit_work_settings(id, None, |settings| {
                    settings.insert("agent".into(), agent.into());
                    Ok(())
                })
                .unwrap();
        }
        assert_eq!(unsent(&laptop), 2);
        exchange(&laptop, &hub);
        let inherited = |store: &SqliteStore| {
            store
                .work_context_walk(Some(REPO), &[task.as_str()], None)
                .unwrap()
                .nodes
                .into_iter()
                .map(|node| node.settings)
                .collect::<Vec<_>>()
        };
        assert_eq!(inherited(&hub), inherited(&laptop));
        let chain = inherited(&hub);
        assert_eq!(chain[1].values["agent"], "codex");
        assert_eq!(chain[2].values["agent"], "claude");
        assert!(chain[3].values.is_empty());

        hub.edit_work_settings(&wave, None, |settings| {
            settings.remove("agent");
            Ok(())
        })
        .unwrap();
        exchange(&laptop, &hub);
        assert!(inherited(&laptop)[2].values.is_empty());
        assert_eq!(inherited(&laptop)[2].cleared, ["agent"]);
        assert_eq!(inherited(&laptop)[1].values["agent"], "codex");
        assert_eq!(unsent(&laptop), 0);
    }

    #[test]
    fn work_settings_keep_disjoint_offline_keys_and_a_newer_edit_after_losing_a_reply() {
        use loopflow_model::id::WorkId;
        use serde_json::json;

        let dir = tempfile::tempdir().unwrap();
        let (laptop, hub) = (machine(&dir, "laptop"), machine(&dir, "hub"));
        let personal = WorkId::personal_root();
        let (_, task) = task(&laptop, "Write offline");
        let personal_exchange =
            || crate::test_fixture::exchange(&laptop, PERSONAL_CHANNEL, &hub, PERSONAL_CHANNEL);
        personal_exchange();
        exchange(&laptop, &hub);
        let setting = |store: &SqliteStore, owner: &WorkId, key, value| {
            store
                .edit_work_settings(owner, None, |settings| {
                    settings.insert(key, value);
                    Ok(())
                })
                .unwrap();
        };
        setting(
            &laptop,
            &personal,
            "skills".into(),
            json!({"implement":{"agent":"codex"}}),
        );
        setting(
            &hub,
            &personal,
            "skills".into(),
            json!({"review":{"agent":"claude"}}),
        );
        setting(&laptop, &task, "agent".into(), json!("codex"));
        setting(&hub, &task, "context".into(), json!({"diff":true}));
        setting(&hub, &task, "yolo".into(), json!(true));
        laptop
            .edit_work_settings(&task, Some("yolo"), |_| Ok(()))
            .unwrap();
        personal_exchange();
        exchange(&laptop, &hub);
        let assert_leaves = |store: &SqliteStore, agent| {
            let conn = store.conn.lock().unwrap();
            assert_eq!(
                work_records::settings_in(&conn, personal.as_str()).unwrap(),
                [
                    ("skills.implement.agent".into(), json!("codex")),
                    ("skills.review.agent".into(), json!("claude")),
                ]
                .into()
            );
            assert_eq!(
                work_records::settings_in(&conn, task.as_str()).unwrap(),
                [
                    ("agent".into(), json!(agent)),
                    ("context.diff".into(), json!(true)),
                    ("yolo".into(), serde_json::Value::Null),
                ]
                .into()
            );
            assert!(conn.prepare_cached(
                "SELECT 1 FROM work_settings WHERE work_id=?1 AND key='yolo' AND cleared_at IS NOT NULL",
            ).unwrap().exists([&task]).unwrap());
        };
        for store in [&laptop, &hub] {
            assert_leaves(store, "codex");
        }

        setting(&laptop, &task, "agent".into(), json!("claude"));
        let sent = stage_upload(&laptop);
        let apply = |upload| {
            hub.receive_plan_upload(REPO, upload, &Default::default(), None)
                .unwrap()
        };
        assert!(apply(&sent).is_empty());
        setting(&laptop, &task, "agent".into(), json!("pi"));
        let retry = stage_upload(&laptop);
        assert_eq!(retry, sent);
        let receipt = apply(&retry);
        laptop
            .acknowledge_plan_upload(REPO, &retry.scope, "hub", retry.sender_seq, &receipt)
            .unwrap();
        assert_eq!(unsent(&laptop), 1);
        let next = stage_upload(&laptop);
        assert_eq!(next.sender_seq, sent.sender_seq + 1);
        exchange(&laptop, &hub);
        for store in [&laptop, &hub] {
            assert_leaves(store, "pi");
        }
        let revisions = (laptop.revisions().unwrap(), hub.revisions().unwrap());
        exchange(&laptop, &hub);
        personal_exchange();
        assert_eq!(unsent(&laptop), 0);
        assert_eq!(
            laptop
                .plan_unsent(PERSONAL_CHANNEL, "hub", 0)
                .unwrap()
                .count,
            0
        );
        assert_eq!(
            revisions,
            (laptop.revisions().unwrap(), hub.revisions().unwrap())
        );
    }

    #[test]
    fn work_settings_repo_placement_waits_for_its_org_area() {
        use loopflow_model::id::WorkId;

        let dir = tempfile::tempdir().unwrap();
        let (laptop, hub) = (machine(&dir, "laptop"), machine(&dir, "hub"));
        exchange(&laptop, &hub);
        let org = WorkId::new();
        let personal = WorkId::personal_root();
        laptop
            .save_work(
                &org,
                &[
                    PlanField::Parent(Some(personal.clone())),
                    PlanField::ShortName(Some("studio".into())),
                    PlanField::Title(Some("Studio".into())),
                ],
                None,
            )
            .unwrap();
        let root = WorkId::from(laptop.repository_id(REPO).unwrap().unwrap());
        laptop
            .save_work(
                &root,
                &[
                    PlanField::Parent(Some(org.clone())),
                    PlanField::RemoteUrl(Some("https://example.com/studio/project.git".into())),
                ],
                None,
            )
            .unwrap();
        exchange(&laptop, &hub);
        assert!(laptop
            .plan_carrier(REPO)
            .unwrap()
            .unwrap()
            .not_taken
            .is_some());
        assert_eq!(
            hub.work_by_id(&root).unwrap().unwrap().parent_id,
            Some(personal)
        );
        crate::test_fixture::exchange(&laptop, PERSONAL_CHANNEL, &hub, PERSONAL_CHANNEL);
        exchange(&laptop, &hub);
        assert_eq!(hub.work_by_id(&root).unwrap().unwrap().parent_id, Some(org));
        assert_eq!(unsent(&laptop), 0);
    }

    #[test]
    fn the_hub_queues_a_spokes_creation_and_only_the_pr_links_it_learns_live() {
        use crate::planning_sync::TrackerKind::{Asana, Linear};
        use crate::sqlite::tracker_actions::{ActionKind, ActionOwner};
        use loopflow_model::plan::{PublishedPrPhase, PublishedPullRequest};

        for tracker in [Linear, Asana] {
            let dir = tempfile::tempdir().unwrap();
            let laptop = machine(&dir, "laptop");
            let hub = machine(&dir, "hub");
            let repository = laptop.repository_id(REPO).unwrap().unwrap();
            let held = laptop
                .select_carrier(REPO, &SyncScope::repository(repository.clone()), "hub")
                .unwrap();
            laptop
                .import_hub_records(
                    REPO,
                    &SyncScope::repository(repository.clone()),
                    &[],
                    0,
                    &Default::default(),
                    &held.peer,
                    None,
                )
                .unwrap();

            let (_, task) = task(&laptop, "Offline task");
            let upload = || {
                assert!(laptop.unconfirmed_tracker_actions(REPO).unwrap().is_empty());
                let (request, _) = laptop
                    .stage_plan_upload(
                        REPO,
                        &SyncScope::repository(fixture_repository()),
                        &held.peer,
                        None,
                        usize::MAX,
                    )
                    .unwrap()
                    .unwrap();
                let refused = hub
                    .receive_plan_upload(REPO, &request, &Default::default(), Some(tracker))
                    .unwrap();
                assert!(refused.is_empty(), "{refused:?}");
                laptop
                    .acknowledge_plan_upload(
                        REPO,
                        &request.scope,
                        &held.peer,
                        request.sender_seq,
                        &[],
                    )
                    .unwrap();
            };
            let publish = |number, phase, merged_at| {
                crate::test_fixture::edit(
                    &laptop,
                    task.as_str(),
                    &[WorkValue::TaskPullRequest(PublishedPullRequest {
                        merged_at,
                        url: format!("https://github.com/acme/repo/pull/{number}"),
                        number,
                        phase,
                    })],
                )
                .unwrap();
                upload();
            };
            publish(1, PublishedPrPhase::Merged, None);
            assert_eq!(title(&hub, &task), "Offline task");
            let actions = || {
                hub.tracker_actions_for(&ActionOwner::Task(task.clone()))
                    .unwrap()
            };
            assert_eq!(
                actions()
                    .iter()
                    .map(|action| action.kind)
                    .collect::<Vec<_>>(),
                [ActionKind::Create]
            );
            assert_eq!(hub.enqueue_tracker_creations(REPO, tracker).unwrap(), 0);

            publish(2, PublishedPrPhase::Open, None);
            publish(2, PublishedPrPhase::Merged, None);
            let pending = hub.unconfirmed_tracker_actions(REPO).unwrap();
            assert_eq!(pending.len(), 2);
            assert_eq!(pending[1].kind, ActionKind::Link);
            assert_eq!(pending[1].tracker, tracker);
            assert_eq!(pending[1].value["state"], "Merged");
            assert_eq!(pending[1].value["number"], 2);
            publish(2, PublishedPrPhase::Merged, Some(100));
            assert_eq!(
                hub.unconfirmed_tracker_actions(REPO).unwrap()[1].seq,
                pending[1].seq
            );
        }
    }

    #[test]
    fn tracker_readback_keeps_newer_unsent_edits_with_either_hub() {
        use crate::planning::TrackerItem;
        use crate::planning_sync::TrackerKind::{Asana, Linear};
        use crate::sqlite::linear_events::accept_linear_issue_in;
        use crate::sqlite::tracker_actions::ActionPhase;

        for tracker in [Linear, Asana] {
            for spoke in [false, true] {
                for echo in ["First edit", "First edit as rendered by the tracker"] {
                    let dir = tempfile::tempdir().unwrap();
                    let hub = machine(&dir, "hub");
                    let laptop = machine(&dir, "laptop");
                    let mut item = TrackerItem {
                        id: uuid::Uuid::new_v4().to_string(),
                        identifier: Some("TEST-42".into()),
                        revision: None,
                        branch_name: None,
                        url: None,
                        name: "Task".into(),
                        description: String::new(),
                        rank: 0,
                        completed: false,
                        completed_at: None,
                        due_date: None,
                        state: Some("unstarted".into()),
                        project_id: None,
                        team_id: None,
                        assignee: None,
                        parent_id: None,
                        parent_observed: true,
                    };
                    let read = |item: &mut TrackerItem, at, description: &str| {
                        item.description = description.into();
                        item.revision = Some(format!("2026-12-01T12:{at:02}:00Z"));
                        accept_linear_issue_in(&hub, REPO, item, None, at, tracker).unwrap();
                    };
                    read(&mut item, 1, "Original");
                    let task = hub.task_by_issue(&item.id).unwrap().unwrap().id;
                    let held = laptop
                        .select_carrier(REPO, &SyncScope::repository(fixture_repository()), "hub")
                        .unwrap();
                    exchange(&laptop, &hub);

                    let save = |description: &str| {
                        let author = if spoke { &laptop } else { &hub };
                        crate::test_fixture::edit(
                            author,
                            task.as_str(),
                            &[WorkValue::TaskDescription(Some(description.into()))],
                        )
                        .unwrap();
                        if spoke {
                            let (page, _) = laptop
                                .stage_plan_upload(
                                    REPO,
                                    &SyncScope::repository(fixture_repository()),
                                    &held.peer,
                                    None,
                                    usize::MAX,
                                )
                                .unwrap()
                                .unwrap();
                            assert!(hub
                                .receive_plan_upload(
                                    REPO,
                                    &page,
                                    &Default::default(),
                                    Some(tracker),
                                )
                                .unwrap()
                                .is_empty());
                            laptop
                                .acknowledge_plan_upload(
                                    REPO,
                                    &page.scope,
                                    &held.peer,
                                    page.sender_seq,
                                    &[],
                                )
                                .unwrap();
                        }
                    };
                    let queued = || hub.unconfirmed_tracker_actions(REPO).unwrap();
                    let description = || hub.task(&task).unwrap().unwrap().description;

                    // Tracker first, then a save and a send whose reply is unknown.
                    read(&mut item, 2, "Tracker edit before the save");
                    save("First edit");
                    let sent = queued().remove(0);
                    assert_eq!(sent.tracker, tracker);
                    assert!(hub.attempt_tracker_action(&sent).unwrap());
                    let sent = hub.tracker_action(&sent.id).unwrap().unwrap();
                    let baseline = "Tracker edit before the save";
                    read(&mut item, 3, baseline);
                    assert_eq!(queued()[0].phase, ActionPhase::Sent);
                    assert_eq!(queued()[0].id, sent.id);

                    // A save arrives first this time. The prior send's echo
                    // settles that send while keeping the queued edit and basing
                    // its delivery on the tracker content that actually arrived.
                    save("Second edit");
                    read(&mut item, 4, echo);
                    let resolved = hub.tracker_action(&sent.id).unwrap().unwrap();
                    assert_eq!(
                        resolved.phase,
                        if echo == "First edit" {
                            ActionPhase::Confirmed
                        } else {
                            ActionPhase::Retired
                        }
                    );
                    assert_eq!(description(), "Second edit");
                    let next = queued().remove(0);
                    assert_eq!(next.phase, ActionPhase::Queued);
                    assert_eq!(next.base.as_ref().unwrap()["value"]["value"], echo);

                    // The tracker can be edited again after the worker read
                    // the queue. The queued send is still authorized to go out.
                    read(&mut item, 5, "Tracker edit before the send");
                    assert!(hub.attempt_tracker_action(&next).unwrap());
                    read(&mut item, 6, "Second edit");
                    assert_eq!(
                        hub.tracker_action(&next.id).unwrap().unwrap().phase,
                        ActionPhase::Confirmed
                    );
                    assert_eq!(description(), "Second edit");
                    assert!(queued().is_empty());
                    if spoke {
                        exchange(&laptop, &hub);
                        assert_eq!(
                            laptop.task(&task).unwrap().unwrap().description,
                            "Second edit"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn review_pages_by_settled_time_with_links_and_no_local_pr() {
        use crate::sqlite::creation::{
            CreationIdentity, TaskCreationRecord, TaskFiling, WORK_CREATE_KIND,
        };
        use crate::work::task::{GithubPr, PrPublication};
        use loopflow_model::contract::{FollowUpKind, WorkFollows};
        use loopflow_model::id::WorkId;
        use time::OffsetDateTime;

        let dir = tempfile::tempdir().unwrap();
        let (a, hub, b) = (machine(&dir, "a"), machine(&dir, "hub"), machine(&dir, "b"));
        let (_, root) = task(&hub, "root");
        exchange(&a, &hub);
        let child = |title: &str| NewTask {
            parent_task_id: Some(root.clone()),
            repository_id: fixture_repository(),
            id: WorkId::new(),
            project_id: None,
            title: title.into(),
            description: "Brief".into(),
            due_date: None,
        };
        let mut ids = [
            a.create_task(&child("one")).unwrap().id,
            a.create_task(&child("two")).unwrap().id,
        ];
        ids.sort_by(|x, y| x.as_str().cmp(y.as_str()));
        let [newer, older] = ids;
        for (id, number, at) in [(&newer, 1, 200), (&older, 2, 100)] {
            let time = OffsetDateTime::from_unix_timestamp(at).unwrap();
            let mut pr = crate::test_fixture::task_pr(id.clone(), time);
            pr.publication = Some(PrPublication {
                requested_at: time,
                presentation: None,
                github: Some(GithubPr {
                    number,
                    url: format!("https://github.com/a/b/pull/{number}"),
                    head_sha: None,
                }),
                merge: None,
            });
            a.insert_task_pr(&pr).unwrap();
            pr.merge_commit = Some("abc".into());
            if number == 1 {
                a.settle_task_pr_merged(&pr, None).unwrap();
                exchange(&a, &hub);
            }
            a.settle_task_pr_merged(&pr, Some(time)).unwrap();
            assert!(
                matches!(a.settle_task_pr_merged(&pr, Some(OffsetDateTime::UNIX_EPOCH)).unwrap(),
                crate::TaskPrMergeEvidenceOutcome::Conflict {accepted_at} if accepted_at == at)
            );
        }
        let links = [
            ("fix", FollowUpKind::FollowUp),
            ("undo", FollowUpKind::Revert),
        ];
        for (title, kind) in links {
            let input = child(title);
            let me = crate::test_fixture::ownership(&a, a.promotion_scope(&input, None).unwrap());
            let receipt = TaskCreationRecord {
                filing: TaskFiling {
                    identity: CreationIdentity {
                        request_id: title.into(),
                        kind: WORK_CREATE_KIND,
                        fingerprint: title.into(),
                        run: false,
                    },
                    follows: Some(WorkFollows {
                        work_id: newer.clone(),
                        kind,
                    }),
                },
                admission: None,
            };
            a.promote_task_prepared(
                &input.id,
                Some((&input, None)),
                None,
                None,
                Some(&receipt),
                &me,
                &crate::sqlite::SessionCaller {
                    agent: None,
                    capture_key: None,
                },
            )
            .unwrap()
            .unwrap();
        }
        exchange(&a, &hub);
        exchange(&b, &hub);
        assert!(b.task_prs(&newer).unwrap().is_empty());
        let page = |after: Option<&WorkId>| {
            b.work_review(None, None, root.as_str(), Some(1), after)
                .unwrap()
                .unwrap()
                .0
        };
        let first = page(None);
        assert_eq!(first.landed[0].work_id.as_str(), newer.as_str());
        assert_eq!(first.landed[0].landed_at.0, 200);
        assert_eq!(first.follow_ups.len(), 2);
        for (title, kind) in links {
            assert!(first
                .follow_ups
                .iter()
                .any(|link| link.title == title && link.kind == kind));
        }
        let second = page(first.landed_next.as_ref());
        assert_eq!(second.landed[0].work_id.as_str(), older.as_str());
        assert_eq!(second.landed[0].landed_at.0, 100);
        assert!(second.landed_next.is_none());
        assert!(second.follow_ups.is_empty());
        let (_, _, detail) = b.landed_pr(None, None, newer.as_str()).unwrap().unwrap();
        assert_eq!(detail.merged_at.unwrap().0, 200);

        // Read-only clients also see v5 publications before the first migrated write.
        b.conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE tasks SET planning_pull_request=json_object('number',3,'phase','open',
             'url','https://github.com/a/b/pull/3') WHERE id=?1",
                [first.follow_ups[0].work_id.as_str()],
            )
            .unwrap();
        let legacy = page(None);
        let pr = legacy.follow_ups[0].pull_request.as_ref().unwrap();
        assert_eq!(pr.number, 3);
        assert_eq!(pr.merged_at, None);
    }

    #[test]
    fn review_fields_survive_pairing_and_edits_after_a_lost_reply() {
        use loopflow_model::contract::{FollowUpKind, WorkFollows};
        use loopflow_model::id::WorkId;
        use loopflow_model::plan::{PublishedPrPhase, PublishedPullRequest};

        for edit_on_hub in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let (laptop, hub) = (machine(&dir, "laptop"), machine(&dir, "hub"));
            let (wave, task) = task(&hub, "linked");
            let publication = |number, merged_at| {
                PlanField::PullRequest(PublishedPullRequest {
                    number,
                    url: format!("https://github.com/a/b/pull/{number}"),
                    phase: PublishedPrPhase::Merged,
                    merged_at,
                })
            };
            let follows = |kind| {
                PlanField::Follows(WorkFollows {
                    work_id: WorkId::from(&wave),
                    kind,
                })
            };
            let save = |store: &SqliteStore, fields: &[PlanField]| {
                store.save_work(&task, fields, None).unwrap();
            };
            let check = |expected: &[PlanField]| {
                for store in [&hub, &laptop] {
                    let fields =
                        work_records::read(&store.conn.lock().unwrap(), "tasks", task.as_str())
                            .unwrap();
                    assert!(expected.iter().all(|f| fields.contains(f)), "{fields:?}");
                }
                assert_eq!(unsent(&laptop), 0);
            };

            save(&hub, &[publication(1, None)]);
            exchange(&laptop, &hub);
            laptop.forget_carrier().unwrap();
            let local = [publication(1, Some(100)), follows(FollowUpKind::FollowUp)];
            save(&laptop, &local);
            exchange(&laptop, &hub);
            check(&local);

            save(
                &laptop,
                &[publication(2, None), follows(FollowUpKind::Revert)],
            );
            let sent = stage_upload(&laptop);
            assert!(hub
                .receive_plan_upload(REPO, &sent, &Default::default(), None)
                .unwrap()
                .is_empty());
            let newer = [publication(2, Some(200)), follows(FollowUpKind::FollowUp)];
            save(if edit_on_hub { &hub } else { &laptop }, &newer);
            assert_eq!(stage_upload(&laptop), sent);
            exchange(&laptop, &hub);
            exchange(&laptop, &hub);
            check(&newer);
        }
    }

    #[test]
    fn review_fields_reject_self_and_foreign_links_and_unmerged_timestamps() {
        use loopflow_model::contract::{FollowUpKind, WorkFollows};
        use loopflow_model::id::WorkId;
        use loopflow_model::plan::{PublishedPrPhase, PublishedPullRequest};

        let dir = tempfile::tempdir().unwrap();
        let hub = machine(&dir, "hub");
        let (_, task) = task(&hub, "invalid");
        let foreign = crate::test_fixture::repository(&hub, "/foreign");
        let link = |target| {
            PlanField::Follows(WorkFollows {
                work_id: WorkId::parse(target).unwrap(),
                kind: FollowUpKind::Revert,
            })
        };
        let pr = |phase| {
            PlanField::PullRequest(PublishedPullRequest {
                number: 1,
                url: "https://github.com/a/b/pull/1".into(),
                phase,
                merged_at: Some(1),
            })
        };
        for field in [
            link(task.as_str()),
            link(foreign.as_str()),
            pr(PublishedPrPhase::Open),
            pr(PublishedPrPhase::Abandoned),
        ] {
            assert!(matches!(
                hub.save_work(&task, std::slice::from_ref(&field), None),
                Err(StoreError::InvalidData(_))
            ));
            let record = PlanRecord {
                kind: Work,
                id: task.as_str().into(),
                fields: vec![field],
            };
            let refused = crate::test_fixture::upload(&hub, REPO, vec![record]).unwrap();
            assert_eq!(refused.len(), 1);
        }
    }

    #[test]
    fn the_first_hub_read_sends_the_publication_it_lacks() {
        use loopflow_model::plan::{PublishedPrPhase, PublishedPullRequest};

        let dir = tempfile::tempdir().unwrap();
        let (laptop, hub) = (machine(&dir, "laptop"), machine(&dir, "hub"));
        let (_, task) = task(&hub, "Published before pairing");
        exchange(&laptop, &hub);
        laptop.forget_carrier().unwrap();

        let publication = |number| PublishedPullRequest {
            merged_at: None,
            number,
            url: format!("https://github.com/fixture/repo/pull/{number}"),
            phase: PublishedPrPhase::Open,
        };
        let publish = |store: &SqliteStore, number| {
            let mut conn = store.conn.lock().unwrap();
            let tx = conn.transaction().unwrap();
            planning_write::local(
                &tx,
                &WorkEdit::for_target(
                    task.as_str(),
                    &[WorkValue::TaskPullRequest(publication(number))],
                ),
            )
            .unwrap();
            tx.commit().unwrap();
        };
        let read = |store: &SqliteStore| {
            super::work_records::read(&store.conn.lock().unwrap(), "tasks", task.as_str()).unwrap()
        };
        assert!(!read(&hub)
            .iter()
            .any(|value| matches!(value, PlanField::PullRequest(_))));
        assert!(serde_json::from_value::<WorkValue>(
            serde_json::json!({"field": "task_pull_request", "value": null})
        )
        .is_err());

        publish(&laptop, 7);
        exchange(&laptop, &hub);
        assert_eq!(unsent(&laptop), 0);
        for store in [&hub, &laptop] {
            assert!(read(store).contains(&PlanField::PullRequest(publication(7))));
        }

        publish(&laptop, 8);
        exchange(&laptop, &hub);
        for store in [&hub, &laptop] {
            assert!(read(store).contains(&PlanField::PullRequest(publication(8))));
            assert!(!read(store).contains(&PlanField::PullRequest(publication(7))));
        }
    }

    #[test]
    fn a_plan_made_on_a_laptop_reaches_the_hub_and_the_hub_s_changes_come_back() {
        let dir = tempfile::tempdir().unwrap();
        let (laptop, hub) = (machine(&dir, "laptop"), machine(&dir, "hub"));
        // Made before the laptop had a hub: the first exchange sends it whole.
        let (wave, task) = task(&laptop, "hub smoke");
        exchange(&laptop, &hub);
        assert_eq!(unsent(&laptop), 0);
        let held = hub.work_by_id(&task).unwrap().unwrap();
        assert_eq!(held.title, "hub smoke");
        assert_eq!(
            held.parent_id
                .as_ref()
                .map(loopflow_model::id::WorkId::as_str),
            Some(wave.as_str())
        );

        rename_wave(&hub, &wave, "payments");
        retitle(&laptop, &task, "two");
        assert_eq!(unsent(&laptop), 1);
        exchange(&laptop, &hub);
        assert_eq!(laptop.get_wave(&wave).unwrap().unwrap().name(), "payments");
        assert_eq!(title(&hub, &task), "two");
        // What the hub gave is not owed back to it.
        assert_eq!(unsent(&laptop), 0);
    }

    #[test]
    fn a_local_edit_between_the_rentals_first_pages_is_still_sent() {
        let dir = tempfile::tempdir().unwrap();
        let (hub, rental) = (machine(&dir, "hub"), machine(&dir, "rental"));
        let (_, parent) = task(&hub, "parent");
        let held = hub.task(&parent).unwrap().unwrap();
        let hub_id = hub.saved_local_machine().unwrap().id;
        rental
            .select_carrier(
                REPO,
                &SyncScope::repository(fixture_repository()),
                hub_id.as_str(),
            )
            .unwrap();
        let import = |page: &PlanChangesResponse| {
            assert!(rental
                .apply_replica_page(
                    REPO,
                    &SyncScope::repository(fixture_repository()),
                    page,
                    &Default::default(),
                    hub_id.as_str(),
                    None
                )
                .unwrap()
                .is_empty());
        };
        let mut first = hub
            .plan_records_since(
                REPO,
                &SyncScope::repository(fixture_repository()),
                0,
                usize::MAX,
            )
            .unwrap();
        // Split the initial read after the parent. The child page repeats it.
        let child = hub
            .create_task(&NewTask {
                id: WorkId::new(),
                parent_task_id: Some(parent.clone()),
                repository_id: held.repository_id,
                project_id: held.project_id,
                title: "child".into(),
                description: String::new(),
                due_date: None,
            })
            .unwrap();
        first.more = true;
        import(&first);
        assert!(!rental.plan_carrier(REPO).unwrap().unwrap().bootstrapped);
        retitle(&rental, &parent, "edited on rental");
        import(
            &hub.plan_records_since(
                REPO,
                &SyncScope::repository(fixture_repository()),
                first.seq,
                usize::MAX,
            )
            .unwrap(),
        );
        assert!(rental.task(&child.id).unwrap().is_some());
        assert!(rental.plan_carrier(REPO).unwrap().unwrap().bootstrapped);
        assert_eq!(title(&rental, &parent), "edited on rental");
        assert_eq!(unsent(&rental), 1);
    }

    #[test]
    fn repair_replay_holds_a_frozen_upload_until_the_selected_hubs_empty_final_page() {
        let dir = tempfile::tempdir().unwrap();
        let spoke = machine(&dir, "spoke");
        let hub = "hub";
        spoke
            .select_carrier(REPO, &SyncScope::repository(fixture_repository()), hub)
            .unwrap();
        spoke
            .import_hub_records(
                REPO,
                &SyncScope::repository(fixture_repository()),
                &[],
                5,
                &Default::default(),
                hub,
                None,
            )
            .unwrap();
        task(&spoke, "queued before replay");
        let frozen = stage_upload(&spoke);
        spoke
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE plan_carriers SET replay_before_upload=1 WHERE repo=?1 AND carrier='hub'",
                [REPO],
            )
            .unwrap();

        let last = PlanChangesResponse {
            protocol_version: loopflow_model::plan::PLAN_PROTOCOL_VERSION,
            records: Vec::new(),
            seq: 5,
            more: false,
        };
        assert!(spoke
            .apply_replica_page(
                REPO,
                &SyncScope::repository(fixture_repository()),
                &last,
                &Default::default(),
                "another hub",
                None
            )
            .is_err());
        assert!(spoke
            .import_hub_records(
                REPO,
                &SyncScope::repository(fixture_repository()),
                &[],
                last.seq,
                &Default::default(),
                "another hub",
                None
            )
            .is_err());
        assert!(matches!(
            spoke.stage_plan_upload(
                REPO,
                &SyncScope::repository(fixture_repository()),
                hub,
                None,
                usize::MAX
            ),
            Err(crate::StoreError::InvalidAuthority(_))
        ));

        assert!(spoke
            .apply_replica_page(
                REPO,
                &SyncScope::repository(fixture_repository()),
                &last,
                &Default::default(),
                hub,
                None
            )
            .unwrap()
            .is_empty());
        assert_eq!(stage_upload(&spoke), frozen);
    }

    #[test]
    fn a_follow_up_reaches_another_machine_under_its_parent() {
        let dir = tempfile::tempdir().unwrap();
        let (laptop, hub) = (machine(&dir, "laptop"), machine(&dir, "hub"));
        let (_, parent) = task(&laptop, "parent");
        let filed = laptop.task(&parent).unwrap().unwrap();
        let child = WorkId::new();
        laptop
            .create_task(&NewTask {
                parent_task_id: Some(parent.clone()),
                repository_id: filed.repository_id.clone(),
                id: child.clone(),
                project_id: filed.project_id.clone(),
                title: "follow-up".into(),
                description: "Brief".into(),
                due_date: None,
            })
            .unwrap();
        // Only the child changed last, and a page still holds its parent first.
        retitle(&laptop, &child, "follow-up, renamed");
        let page = laptop
            .plan_records_since(
                REPO,
                &SyncScope::repository(fixture_repository()),
                0,
                usize::MAX,
            )
            .unwrap();
        let at = |id: &WorkId| {
            page.records
                .iter()
                .position(|record| record.id == id.as_str())
                .unwrap()
        };
        assert!(at(&parent) < at(&child));

        exchange(&laptop, &hub);
        let children = hub.task_children(&parent).unwrap();
        assert_eq!(children.len(), 1);
        assert_eq!(children[0].id, child);
        assert_eq!(
            hub.task(&child).unwrap().unwrap().parent_task_id,
            Some(parent)
        );
    }

    #[test]
    fn a_cross_wave_follow_up_needs_its_parent_on_the_receiving_machine() {
        let dir = tempfile::tempdir().unwrap();
        let (hub, rental) = (machine(&dir, "hub"), machine(&dir, "rental"));
        let (parent_wave, parent) = task(&hub, "parent in another Wave");
        let project = crate::test_fixture::project(&hub, REPO, "delivery");
        let child = WorkId::new();
        hub.create_task(&NewTask {
            parent_task_id: Some(parent.clone()),
            repository_id: crate::test_fixture::repository(&hub, REPO),
            id: child.clone(),
            project_id: Some(project.id),
            title: "follow-up in delivery".into(),
            description: String::new(),
            due_date: None,
        })
        .unwrap();

        let hub_id = hub.saved_local_machine().unwrap().id;
        rental
            .select_carrier(
                REPO,
                &SyncScope::repository(fixture_repository()),
                hub_id.as_str(),
            )
            .unwrap();
        let page = hub
            .plan_records_since(
                REPO,
                &SyncScope::repository(fixture_repository()),
                0,
                usize::MAX,
            )
            .unwrap();
        let without_parent = page
            .records
            .iter()
            .filter(|record| record.id != parent.as_str())
            .cloned()
            .collect::<Vec<_>>();
        let refused = rental
            .import_hub_records(
                REPO,
                &SyncScope::repository(fixture_repository()),
                &without_parent,
                page.seq,
                &Default::default(),
                hub_id.as_str(),
                None,
            )
            .unwrap();
        assert_eq!(refused.len(), 1, "{refused:?}");
        assert_eq!(refused[0].id, child.as_str());
        assert!(refused[0].reason.contains("parent Work is not known"));
        assert!(rental.task(&child).unwrap().is_none());
        assert_eq!(rental.plan_carrier(REPO).unwrap().unwrap().seen_seq, None);

        let refused = rental
            .import_hub_records(
                REPO,
                &SyncScope::repository(fixture_repository()),
                &page.records,
                page.seq,
                &Default::default(),
                hub_id.as_str(),
                None,
            )
            .unwrap();
        assert!(refused.is_empty());
        let received = rental.task(&child).unwrap().unwrap();
        assert_eq!(received.parent_task_id, Some(parent));
        assert_eq!(received.wave_id, Some(parent_wave));
    }

    fn claim(store: &SqliteStore, task: &WorkId) -> loopflow_model::durable::MachineId {
        let facts = crate::test_fixture::ownership(store, store.task_scope(task).unwrap());
        store
            .claim_task_prepared(task, &facts)
            .unwrap()
            .unwrap()
            .unwrap()
            .machine_id
            .unwrap()
    }

    fn owner(store: &SqliteStore, task: &WorkId) -> Option<loopflow_model::durable::MachineId> {
        let (_, ownership) = store.saved_task_ownership(task).unwrap();
        ownership.owner.and_then(|owner| owner.machine.id)
    }

    fn assignee(store: &SqliteStore, task: &WorkId) -> Option<String> {
        store
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT planning_assignee FROM tasks WHERE id=?1",
                [task.as_str()],
                |row| row.get(0),
            )
            .unwrap()
    }

    #[test]
    fn moved_linear_assignee_returns_on_the_next_upload_and_unassign_survives_retry() {
        let dir = tempfile::tempdir().unwrap();
        let (laptop, hub) = (machine(&dir, "laptop"), machine(&dir, "hub"));
        let (_, task) = task(&hub, "move after connecting Linear");
        let tracker = Some(TrackerKind::Linear);
        let sync =
            || crate::test_fixture::exchange_with_tracker(&laptop, REPO, &hub, REPO, tracker);
        hub.record_local_person("journal:old", None).unwrap();
        claim(&hub, &task);
        hub.record_local_person("linear:lee", None).unwrap();
        hub.assert_linear_assignee(&task).unwrap();
        sync();
        let facts = |store: &SqliteStore| {
            crate::test_fixture::ownership(store, store.task_scope(&task).unwrap())
        };
        let target = facts(&laptop).scope.placement.local_machine;
        let moved = hub
            .move_claim_prepared(&task, &target, &facts(&hub))
            .unwrap()
            .unwrap();
        assert_eq!(moved.person_id.as_deref(), Some("linear:lee"));
        sync();
        assert!(laptop.task_claimed_here(&task).unwrap());
        for lost_reply in [false, true] {
            crate::test_fixture::set_assignee(&hub, &task, None);
            sync();
            assert_eq!(assignee(&hub, &task), None);
            assert_eq!(assignee(&laptop, &task).as_deref(), Some("lee"));
            assert_eq!(unsent(&laptop), 1);
            if lost_reply {
                let sent = stage_upload(&laptop);
                assert!(hub
                    .receive_plan_upload(REPO, &sent, &Default::default(), tracker)
                    .unwrap()
                    .is_empty());
                assert_eq!(assignee(&hub, &task).as_deref(), Some("lee"));
                laptop
                    .unassign_task_prepared(&task, &facts(&laptop))
                    .unwrap()
                    .unwrap()
                    .unwrap();
                assert_eq!(stage_upload(&laptop), sent);
                sync();
                assert_eq!(assignee(&laptop, &task), None);
            }
            sync();
            assert_eq!(
                assignee(&hub, &task).as_deref(),
                (!lost_reply).then_some("lee")
            );
            assert_eq!(unsent(&laptop), 0);
        }
    }

    #[test]
    fn hub_restores_linear_assignee_unless_the_upload_also_transfers_ownership() {
        let dir = tempfile::tempdir().unwrap();
        let (laptop, hub) = (machine(&dir, "laptop"), machine(&dir, "hub"));
        let (_, task) = task(&hub, "transfer");
        let sync = || {
            crate::test_fixture::exchange_with_tracker(
                &laptop,
                REPO,
                &hub,
                REPO,
                Some(TrackerKind::Linear),
            )
        };
        hub.record_local_person("linear:lee", None).unwrap();
        laptop.record_local_person("journal:other", None).unwrap();
        claim(&hub, &task);
        hub.assert_linear_assignee(&task).unwrap();
        sync();
        crate::test_fixture::set_assignee(&laptop, &task, None);
        sync();
        assert_eq!(assignee(&hub, &task).as_deref(), Some("lee"));
        claim(&laptop, &task);
        crate::test_fixture::set_assignee(&laptop, &task, None);
        sync();
        assert!(laptop.task_claimed_here(&task).unwrap());
        assert!(!hub.task_claimed_here(&task).unwrap());
        assert_eq!(assignee(&hub, &task), None);
        crate::test_fixture::set_assignee(&hub, &task, Some("other"));
        sync();
        assert_eq!(assignee(&laptop, &task).as_deref(), Some("other"));
        assert_eq!(unsent(&laptop), 0);
    }

    fn interrupted(store: &SqliteStore, task: &WorkId) -> bool {
        store
            .task_events_after(task, 0)
            .unwrap()
            .iter()
            .any(|event| matches!(event.kind, crate::work::task::TaskEventKind::Interrupt))
    }

    #[test]
    fn of_two_claims_that_never_saw_each_other_the_first_holds_on_both_machines() {
        let dir = tempfile::tempdir().unwrap();
        let (laptop, hub) = (machine(&dir, "laptop"), machine(&dir, "hub"));
        at(1_000);
        let (_, task) = task(&laptop, "claimed twice");
        exchange(&laptop, &hub);

        at(2_000);
        let first = claim(&hub, &task);
        at(3_000);
        let second = claim(&laptop, &task);
        assert_eq!(owner(&laptop, &task), Some(second.clone()));
        exchange(&laptop, &hub);
        assert_eq!(owner(&laptop, &task), Some(first.clone()));
        assert_eq!(owner(&hub, &task), Some(first.clone()));
        // The run that lost is stopped; the one that holds the Task is not.
        assert!(interrupted(&laptop, &task));
        assert!(!interrupted(&hub, &task));
        // Both entries stay in the log, in one order.
        let log = |store: &SqliteStore| store.saved_task_ownership(&task).unwrap().1.log;
        assert_eq!(log(&laptop), log(&hub));
        assert_eq!(log(&hub).len(), 2);

        // A claim made after seeing the first takes the Task over, as before.
        at(4_000);
        assert_eq!(claim(&laptop, &task), second);
        exchange(&laptop, &hub);
        assert_eq!(owner(&laptop, &task), Some(second.clone()));
        let (_, held) = hub.saved_task_ownership(&task).unwrap();
        assert_eq!(
            held.superseded_by.and_then(|owner| owner.machine.id),
            Some(second)
        );
        assert!(!interrupted(&hub, &task));
    }

    #[test]
    fn the_lower_order_holds_though_a_slow_clock_made_its_claim_later() {
        let dir = tempfile::tempdir().unwrap();
        let (laptop, hub) = (machine(&dir, "laptop"), machine(&dir, "hub"));
        at(1_000);
        let (_, task) = task(&laptop, "claimed twice");
        exchange(&laptop, &hub);
        // The laptop's clock is behind: its claim is made later and sorts first.
        at(3_000);
        claim(&hub, &task);
        at(2_000);
        let fast = claim(&laptop, &task);
        exchange(&laptop, &hub);
        assert_eq!(owner(&laptop, &task), Some(fast.clone()));
        assert_eq!(owner(&hub, &task), Some(fast));
        assert!(interrupted(&hub, &task));
        assert!(!interrupted(&laptop, &task));
    }

    #[test]
    fn the_edit_reaching_the_hub_last_wins_on_both_machines() {
        let dir = tempfile::tempdir().unwrap();
        let (laptop, hub) = (machine(&dir, "laptop"), machine(&dir, "hub"));
        let (_, task) = task(&laptop, "zero");
        exchange(&laptop, &hub);

        // The laptop edits first. Its edit reaches the hub after the hub's edit.
        retitle(&laptop, &task, "offline");
        retitle(&hub, &task, "later");
        exchange(&laptop, &hub);
        assert_eq!(title(&laptop, &task), "offline");
        assert_eq!(title(&hub, &task), "offline");

        // The hub already holds its edit when the laptop edits again.
        retitle(&hub, &task, "earlier");
        retitle(&laptop, &task, "latest");
        exchange(&laptop, &hub);
        assert_eq!(title(&laptop, &task), "latest");
        assert_eq!(title(&hub, &task), "latest");
    }

    #[test]
    fn a_note_uses_its_works_role_when_exchanged() {
        use loopflow_model::id::WorkId;
        use loopflow_model::plan::PlanRecordKind;

        let dir = tempfile::tempdir().unwrap();
        let (laptop, hub) = (machine(&dir, "laptop"), machine(&dir, "hub"));
        let (wave, _) = task(&laptop, "A Task");
        let owner = WorkId::from(&wave);
        let id = laptop.add_memory(&owner, "Remember this", "cli").unwrap();
        laptop
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE work_memories SET owner_kind='task' WHERE id=?1",
                [id.as_str()],
            )
            .unwrap();

        let page = laptop
            .plan_records_since(
                REPO,
                &SyncScope::repository(fixture_repository()),
                0,
                usize::MAX,
            )
            .unwrap();
        let sent = page
            .records
            .iter()
            .find(|record| record.kind == PlanRecordKind::WorkMemory)
            .unwrap();
        assert!(sent.fields.contains(&PlanField::MemoryOwner(owner.clone())));

        exchange(&laptop, &hub);
        let note = hub.show_memory(REPO, id.as_str()).unwrap();
        assert_eq!(note.owner, owner);
        assert_eq!(note.body, "Remember this");
    }

    #[test]
    fn memory_edits_follow_hub_order_with_skewed_saved_times() {
        use loopflow_model::id::WorkId;

        let dir = tempfile::tempdir().unwrap();
        let (laptop, hub) = (machine(&dir, "laptop"), machine(&dir, "hub"));
        let (wave, _) = task(&laptop, "A Task");
        let memory = laptop
            .add_memory(&WorkId::from(&wave), "Initial note", "cli")
            .unwrap();
        let note = |store: &SqliteStore| store.show_memory(REPO, memory.as_str()).unwrap();
        let now = note(&laptop).created_at;
        let set_updated_at = |store: &SqliteStore, at| {
            store
                .conn
                .lock()
                .unwrap()
                .execute(
                    "UPDATE work_memories SET updated_at=?1 WHERE id=?2",
                    rusqlite::params![at, memory.as_str()],
                )
                .unwrap();
        };
        exchange(&laptop, &hub);

        laptop.edit_memory(&memory, "Laptop").unwrap();
        hub.edit_memory(&memory, "Hub").unwrap();
        set_updated_at(&laptop, now + 3_600);
        set_updated_at(&hub, now + 7_200);
        assert!(note(&laptop).updated_at < note(&hub).updated_at);
        exchange(&laptop, &hub);
        assert_eq!(note(&laptop).body, "Laptop");
        assert_eq!(note(&hub).body, "Laptop");

        hub.edit_memory(&memory, "Hub again").unwrap();
        set_updated_at(&laptop, now + 3_600);
        set_updated_at(&hub, now + 1);
        assert!(note(&hub).updated_at < note(&laptop).updated_at);
        exchange(&laptop, &hub);
        assert_eq!(note(&laptop).body, "Hub again");
        assert_eq!(note(&hub).body, "Hub again");
    }

    #[test]
    fn a_stale_laptop_meeting_the_hub_for_the_first_time_takes_the_newer_value() {
        let dir = tempfile::tempdir().unwrap();
        let (laptop, hub) = (machine(&dir, "laptop"), machine(&dir, "hub"));
        let (_, task) = task(&laptop, "stale");
        // The hub got the Task some other way, then changed it.
        let page = laptop
            .plan_records_since(
                REPO,
                &SyncScope::repository(fixture_repository()),
                0,
                usize::MAX,
            )
            .unwrap();
        crate::test_fixture::upload(&hub, REPO, page.records).unwrap();
        retitle(&hub, &task, "newer");
        exchange(&laptop, &hub);
        assert_eq!(title(&laptop, &task), "newer");
        assert_eq!(title(&hub, &task), "newer");
    }

    #[test]
    fn a_retry_keeps_its_page_and_receipt_after_an_intervening_hub_edit() {
        let dir = tempfile::tempdir().unwrap();
        let (laptop, hub) = (machine(&dir, "laptop"), machine(&dir, "hub"));
        let (_, task) = task(&laptop, "once");
        exchange(&laptop, &hub);
        retitle(&laptop, &task, "send twice");
        let sent = stage_upload(&laptop);
        assert_eq!(
            sent.records[0].fields,
            [PlanField::Title(Some("send twice".into()))]
        );
        let apply = |request| {
            hub.receive_plan_upload(REPO, request, &Default::default(), None)
                .unwrap()
        };
        assert!(apply(&sent).is_empty());
        assert_eq!(unsent(&laptop), 1);
        retitle(&hub, &task, "after the first delivery");
        let revisions = hub.revisions().unwrap();
        let cursor = hub
            .plan_records_since(
                REPO,
                &SyncScope::repository(fixture_repository()),
                0,
                usize::MAX,
            )
            .unwrap()
            .seq;
        let retry = stage_upload(&laptop);
        assert_eq!(retry, sent);
        assert!(apply(&retry).is_empty());
        assert_eq!(hub.revisions().unwrap(), revisions);
        assert!(hub
            .plan_records_since(
                REPO,
                &SyncScope::repository(fixture_repository()),
                cursor,
                usize::MAX
            )
            .unwrap()
            .records
            .is_empty());
        exchange(&laptop, &hub);
        assert_eq!(unsent(&laptop), 0);
        assert_eq!(title(&laptop, &task), "after the first delivery");
        assert_eq!(title(&hub, &task), "after the first delivery");
        retitle(&laptop, &task, "a later upload");
        let later = stage_upload(&laptop);
        // A late receipt cannot release the next page or one staged for another hub.
        for (peer, sequence) in [("hub", retry.sender_seq), ("another hub", later.sender_seq)] {
            laptop
                .acknowledge_plan_upload(REPO, &later.scope, peer, sequence, &[])
                .unwrap();
            assert_eq!(stage_upload(&laptop), later);
        }
        exchange(&laptop, &hub);
        assert!(apply(&retry).is_empty());
        assert_eq!(title(&hub, &task), "a later upload");
    }

    fn stage_upload(store: &SqliteStore) -> loopflow_model::plan::PlanApplyRequest {
        let held = store.plan_carrier(REPO).unwrap().unwrap();
        store
            .stage_plan_upload(
                REPO,
                &SyncScope::repository(fixture_repository()),
                &held.peer,
                None,
                usize::MAX,
            )
            .unwrap()
            .unwrap()
            .0
    }

    #[test]
    fn hub_serialization_never_leaks_machine_local_facts() {
        use crate::accounts::{CredentialType, ProviderToken};
        use crate::planning::TrackerItem;
        use crate::process::Starter;
        use crate::sqlite::linear_events::accept_linear_issue_in;
        use crate::sqlite::task_pause::TaskPause;
        use crate::sqlite::{Auto, AutoState};
        use loopflow_model::comment::{TaskComment, TaskCommentAuthor};

        const REPO_PATH: &str = "/local-repository-sentinel";
        const CHECKOUT: &str = "/local-checkout-sentinel";
        const TOKEN: &str = "local-token-sentinel";
        const PIN_TIME: i64 = 4_204_242_424;
        const READING: &str = "2042-04-21T10:21:42Z";
        const PAUSE: &str = "local-pause-sentinel";
        const AUTO: &str = "local-auto-sentinel";
        const SESSION: &str = "local-session-sentinel";
        const WORK: &str = "portable Work description";
        const MEMORY: &str = "portable memory";
        const COMMENT: &str = "portable comment";

        let (_dir, store, mut task, pr) = crate::test_fixture::task();
        let repository = &task.repository_id;
        store.relocate_repository(repository, REPO_PATH).unwrap();
        task.worktree = Some(CHECKOUT.into());
        store.seed_task(&task, &pr, None).unwrap();
        let id = &task.id;
        assert_eq!(
            store.task_checkout(id).unwrap().unwrap().worktree,
            std::path::Path::new(CHECKOUT)
        );
        let receipt = super::super::creation::CreationIdentity {
            request_id: "local-run-request-sentinel".into(),
            fingerprint: "local-run-fingerprint-sentinel".into(),
            kind: super::super::run_admission::KIND,
            run: true,
        };
        let me = crate::test_fixture::ownership(&store, store.task_scope(id).unwrap());
        let admitted = store
            .admit_workspace_and_run(super::super::run_admission::PreparedRunAdmission {
                task: id,
                primary: super::super::run_admission::PrimaryRun::Refuse(&receipt),
                ownership: &me,
                placement: None,
                graph: r#"{"name":"code","steps":[]}"#,
                initial: &super::super::run_admission::InitialRun::At("review".into()),
                expected_auto: None,
                auto: None,
            })
            .unwrap();

        let carrier = store
            .select_carrier(REPO_PATH, &SyncScope::repository(repository.clone()), "hub")
            .unwrap();
        store
            .import_hub_records(
                REPO_PATH,
                &SyncScope::repository(repository.clone()),
                &[],
                0,
                &Default::default(),
                &carrier.peer,
                None,
            )
            .unwrap();
        crate::test_fixture::edit(
            &store,
            id.as_str(),
            &[WorkValue::TaskDescription(Some(WORK.into()))],
        )
        .unwrap();
        store.add_memory(id, MEMORY, "fixture").unwrap();
        store
            .append_task_comment(
                id,
                &TaskComment {
                    id: uuid::Uuid::new_v4().to_string(),
                    body: COMMENT.into(),
                    author: TaskCommentAuthor::Integration,
                    created_at: Some("2026-12-05T00:00:00Z".into()),
                },
            )
            .unwrap();

        store
            .upsert_provider_token(&ProviderToken {
                provider: "linear".into(),
                access_token: TOKEN.into(),
                refresh_token: None,
                oauth_client_id: None,
                expires_at: None,
                login: None,
                updated_at: 1,
                credential_type: CredentialType::ApiKey,
            })
            .unwrap();
        store.set_work_attended(id, true, None).unwrap();
        let encrypted: String = {
            let conn = store.conn.lock().unwrap();
            // The pin API supplies its own clock. Give this row a distinct marker.
            assert_eq!(
                conn.execute(
                    "UPDATE work_local SET open_at=?1 WHERE work_id=?2",
                    rusqlite::params![PIN_TIME, id]
                )
                .unwrap(),
                1
            );
            conn.query_row(
                "SELECT access_token FROM provider_tokens WHERE provider='linear'",
                [],
                |row| row.get(0),
            )
            .unwrap()
        };
        let tracker_id = task.tracker_id.as_ref().unwrap().as_str();
        accept_linear_issue_in(
            &store,
            REPO_PATH,
            &TrackerItem {
                id: tracker_id.to_owned(),
                identifier: Some(task.identifier),
                revision: Some(READING.into()),
                branch_name: None,
                url: None,
                name: task.title,
                description: WORK.into(),
                rank: 0,
                completed: false,
                completed_at: None,
                due_date: None,
                state: None,
                project_id: None,
                team_id: None,
                assignee: None,
                parent_id: None,
                parent_observed: false,
            },
            None,
            1,
            TrackerKind::Linear,
        )
        .unwrap();
        let saved_revision: String = store
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT revision FROM tracker_items WHERE repo=?1 AND tracker='linear' AND id=?2",
                rusqlite::params![REPO_PATH, tracker_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(saved_revision, READING);
        let from = MachineId::new();
        store.record_move_checked(id, &from).unwrap();
        let person = |name: &str| Starter::Person {
            name: Some(name.into()),
        };
        store
            .place_moved_task_pause(
                id,
                Some(&TaskPause {
                    at: 1,
                    by: person(PAUSE),
                }),
            )
            .unwrap();
        store
            .set_task_auto(
                id,
                &Auto {
                    state: AutoState::Off,
                    at: 1,
                    by: person(AUTO),
                },
                false,
            )
            .unwrap();
        let session = store.test_session(SESSION, &crate::session_record::new_artifact_key());
        store
            .bind_session_prepared(
                session.id.as_str(),
                session.captured,
                id,
                &session.cwd,
                &crate::sqlite::SessionCaller {
                    agent: None,
                    capture_key: None,
                },
            )
            .unwrap();

        let (upload, next) = store
            .stage_plan_upload(
                REPO_PATH,
                &SyncScope::repository(repository.clone()),
                &carrier.peer,
                None,
                usize::MAX,
            )
            .unwrap()
            .unwrap();
        assert!(next.is_none());
        assert_eq!(upload.scope.repository_id().as_ref(), Some(repository));
        let wire = serde_json::to_string(&upload).unwrap();
        let mut page: serde_json::Value = serde_json::from_str(&wire).unwrap();
        // The Hub sends PlanField, the portable projection of the store's WorkValue.
        // This allowlist is independent of the enum used by the serializer.
        let allowed = [
            "parent_id",
            "short_name",
            "title",
            "description",
            "rank",
            "assignee",
            "due_date",
            "deleted_at",
            "branch",
            "status",
            "ended_at",
            "end_reason",
            "superseded_by_id",
            "pull_request",
            "follows",
            "remote_url",
            "setting_owner",
            "value",
            "work_id",
            "binding",
            "external_identifier",
            "external_url",
            "external_scope_id",
            "config_json",
            "unlinked_at",
            "memory_owner",
            "memory_text",
            "memory_retired_at",
            "memory_source",
            "memory_created_at",
            "comment_task",
            "comment_content",
        ];
        let fields = page["records"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|record| record["fields"].as_array().unwrap());
        for field in fields {
            let name = field["field"].as_str().unwrap();
            assert!(
                allowed.contains(&name),
                "non-replicated field {name} in Hub upload"
            );
        }
        for shared in [WORK, MEMORY, COMMENT] {
            assert!(wire.contains(shared), "missing replicated value {shared}");
        }
        let pin = PIN_TIME.to_string();
        let sentinels = [
            REPO_PATH,
            CHECKOUT,
            TOKEN,
            &encrypted,
            &pin,
            READING,
            from.as_str(),
            PAUSE,
            AUTO,
            SESSION,
            admitted.workspace_id.as_str(),
            admitted.run_id.as_str(),
            receipt.request_id.as_str(),
            receipt.fingerprint.as_str(),
        ];
        let leak = |wire: &str| sentinels.into_iter().find(|marker| wire.contains(*marker));
        assert_eq!(leak(&wire), None);

        let personal = loopflow_model::id::WorkId::personal_root();
        store
            .select_carrier(PERSONAL_CHANNEL, &SyncScope::personal_root(), "hub")
            .unwrap();
        store
            .import_hub_records(
                PERSONAL_CHANNEL,
                &SyncScope::personal_root(),
                &[],
                0,
                &Default::default(),
                "hub",
                None,
            )
            .unwrap();
        for (channel, id) in [(PERSONAL_CHANNEL, personal), (REPO_PATH, id.clone())] {
            let local = store
                .edit_work_settings(&id, None, |settings| {
                    settings.insert(
                        "skills".into(),
                        serde_json::json!({"implement":{"chrome":true}}),
                    );
                    Ok(())
                })
                .unwrap_err();
            assert!(local.to_string().contains("--global"));
            let record = PlanRecord {
                kind: WorkSetting,
                id: format!("{id}:context.paste"),
                fields: vec![
                    PlanField::SettingOwner(id.clone()),
                    PlanField::SettingValue(Some(true.into())),
                ],
            };
            assert_eq!(
                crate::test_fixture::upload(&store, channel, vec![record])
                    .unwrap()
                    .len(),
                1
            );
            store
                .edit_work_settings(&id, None, |settings| {
                    settings.insert("agent".into(), "codex".into());
                    Ok(())
                })
                .unwrap();
            let saved = store
                .plan_records_since(
                    channel,
                    &store.plan_scope(channel).unwrap().unwrap(),
                    0,
                    usize::MAX,
                )
                .unwrap();
            let wire = serde_json::to_string(&saved).unwrap();
            assert!(wire.contains("\"work_setting\""));
            assert!(!wire.contains("chrome") && !wire.contains("context.paste"));
            assert_eq!(leak(&wire), None);
        }

        // Even an allowed field carrying a Machine-local value must trip the guard.
        page["records"][0]["fields"][0] = serde_json::json!({"field": "title", "value": CHECKOUT});
        assert_eq!(leak(&page.to_string()), Some(CHECKOUT));
    }

    #[test]
    fn a_refused_record_stays_unsent_when_the_page_reply_is_lost() {
        let dir = tempfile::tempdir().unwrap();
        let (laptop, hub) = (machine(&dir, "laptop"), machine(&dir, "hub"));
        exchange(&laptop, &hub);
        let (conflict, _) = task(&hub, "hub's Task");
        let (_, mine) = task(&laptop, "laptop's Task");
        let sent = stage_upload(&laptop);
        let apply = || {
            hub.receive_plan_upload(REPO, &sent, &Default::default(), None)
                .unwrap()
        };
        let refused = apply();
        assert_eq!(refused.len(), 2, "{refused:?}");
        rename_wave(&hub, &conflict, "hub-plan");
        assert_eq!(apply(), refused);
        assert!(hub.task(&mine).unwrap().is_none());

        laptop
            .acknowledge_plan_upload(REPO, &sent.scope, "hub", sent.sender_seq, &refused)
            .unwrap();
        assert_eq!(unsent(&laptop), 2);
        exchange(&laptop, &hub);
        assert_eq!(title(&hub, &mine), "laptop's Task");
        assert_eq!(unsent(&laptop), 0);
    }

    #[test]
    fn the_hub_keeps_disjoint_edits_and_acknowledges_only_the_value_sent() {
        let dir = tempfile::tempdir().unwrap();
        let (laptop, hub) = (machine(&dir, "laptop"), machine(&dir, "hub"));
        let (_, task) = task(&laptop, "initial");
        exchange(&laptop, &hub);
        let revision = laptop.task(&task).unwrap().unwrap().revision;
        laptop
            .edit_task(
                &task,
                revision,
                &TaskUpdate {
                    title: Some("in flight".into()),
                    description: Some("in flight".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        let sent = stage_upload(&laptop);
        assert!(hub
            .receive_plan_upload(REPO, &sent, &Default::default(), None)
            .unwrap()
            .is_empty());
        // The reply was lost. Both sides edit the already accepted record.
        let revision = hub.task(&task).unwrap().unwrap().revision;
        hub.edit_task(
            &task,
            revision,
            &TaskUpdate {
                description: Some("from the hub".into()),
                ..Default::default()
            },
        )
        .unwrap();
        retitle(&laptop, &task, "edited again");
        let retry = stage_upload(&laptop);
        assert_eq!(retry, sent);
        assert!(hub
            .receive_plan_upload(REPO, &retry, &Default::default(), None)
            .unwrap()
            .is_empty());
        laptop
            .acknowledge_plan_upload(REPO, &retry.scope, "hub", retry.sender_seq, &[])
            .unwrap();
        assert_eq!(unsent(&laptop), 1);
        let seen = laptop
            .plan_carrier(REPO)
            .unwrap()
            .unwrap()
            .seen_seq
            .unwrap();
        let page = hub
            .plan_records_since(
                REPO,
                &SyncScope::repository(fixture_repository()),
                seen,
                usize::MAX,
            )
            .unwrap();
        laptop
            .import_hub_records(
                REPO,
                &SyncScope::repository(fixture_repository()),
                &page.records,
                page.seq,
                &Default::default(),
                "hub",
                None,
            )
            .unwrap();
        assert_eq!(title(&laptop, &task), "edited again");
        exchange(&laptop, &hub);
        for store in [&laptop, &hub] {
            let held = store.task(&task).unwrap().unwrap();
            assert_eq!(held.title, "edited again");
            assert_eq!(held.description, "from the hub");
        }
        assert_eq!(unsent(&laptop), 0);
    }

    #[test]
    fn repository_memory_keeps_the_root_work_id_and_rejects_foreign_owners() {
        use loopflow_model::durable::{MemoryId, RepositoryId};
        use loopflow_model::id::WorkId;
        use loopflow_model::plan::{PlanRecord, PlanRecordKind};
        let dir = tempfile::tempdir().unwrap();
        let store = machine(&dir, "hub");
        let alternate = RepositoryId::new();
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO repository_plans(repo,id,selected) VALUES(?1,?2,0)",
                rusqlite::params![REPO, alternate.as_str()],
            )
            .unwrap();
        let foreign = crate::test_fixture::repository(&store, "/foreign");
        let foreign_wave = Wave::new(WaveId::new(), "foreign".into(), "/foreign".into());
        crate::test_fixture::wave(&store, &foreign_wave);
        let record = |owner| PlanRecord {
            kind: PlanRecordKind::WorkMemory,
            id: MemoryId::new().to_string(),
            fields: vec![
                PlanField::MemoryOwner(owner),
                PlanField::MemoryText("A note".into()),
                PlanField::MemorySource("cli".into()),
                PlanField::MemoryCreatedAt(123),
            ],
        };
        for owner in [
            WorkId::from(&foreign),
            WorkId::from(foreign_wave.id()),
            WorkId::from(&alternate),
        ] {
            let rejected = crate::test_fixture::upload(&store, REPO, vec![record(owner)]).unwrap();
            assert_eq!(rejected.len(), 1);
            assert!(
                rejected[0].reason.contains("another repository"),
                "{rejected:?}"
            );
        }
        let root = WorkId::from(store.repository_id(REPO).unwrap().unwrap());
        let record = record(root.clone());
        assert!(
            crate::test_fixture::upload(&store, REPO, vec![record.clone()])
                .unwrap()
                .is_empty()
        );
        let page = store
            .plan_records_since(
                REPO,
                &SyncScope::repository(fixture_repository()),
                0,
                usize::MAX,
            )
            .unwrap();
        let saved = page.records.iter().find(|r| r.id == record.id).unwrap();
        assert!(saved.fields.contains(&PlanField::MemoryOwner(root)));
        let rev = store.revisions().unwrap();
        crate::test_fixture::upload(&store, REPO, vec![record]).unwrap();
        assert_eq!(store.revisions().unwrap(), rev);
    }

    #[test]
    fn the_hub_refuses_invalid_wave_paths_and_parent_cycles() {
        use loopflow_model::plan::{PlanRecord, PlanRecordKind};

        let dir = tempfile::tempdir().unwrap();
        let store = machine(&dir, "hub");
        let (parent, _) = task(&store, "A Task");
        let child =
            Wave::new(WaveId::new(), "child".into(), REPO.into()).with_parent(parent.clone());
        crate::test_fixture::wave(&store, &child);
        let page = || {
            store
                .plan_records_since(
                    REPO,
                    &SyncScope::repository(fixture_repository()),
                    0,
                    usize::MAX,
                )
                .unwrap()
        };
        let before = page();
        for (field, reason) in [
            (
                PlanField::ShortName(Some("invalid/name".into())),
                "one segment",
            ),
            (
                PlanField::Parent(Some(loopflow_model::id::WorkId::from(child.id()))),
                "cannot be its own ancestor",
            ),
        ] {
            let rejected = crate::test_fixture::upload(
                &store,
                REPO,
                vec![PlanRecord {
                    kind: PlanRecordKind::Work,
                    id: parent.to_string(),
                    fields: vec![field],
                }],
            )
            .unwrap();
            assert_eq!(rejected.len(), 1);
            assert!(rejected[0].reason.contains(reason), "{rejected:?}");
            assert_eq!(page(), before);
        }
    }

    #[test]
    fn every_page_applies_on_its_own_though_a_parent_changed_after_its_child() {
        let dir = tempfile::tempdir().unwrap();
        let (laptop, hub) = (machine(&dir, "laptop"), machine(&dir, "hub"));
        let (wave, task) = task(&laptop, "child first");
        rename_wave(&laptop, &wave, "renamed later");
        let mut since = 0;
        loop {
            // One changed record a page.
            let page = laptop
                .plan_records_since(REPO, &SyncScope::repository(fixture_repository()), since, 1)
                .unwrap();
            crate::test_fixture::upload(&hub, REPO, page.records).unwrap();
            since = page.seq;
            if !page.more {
                break;
            }
        }
        assert_eq!(title(&hub, &task), "child first");
        assert_eq!(
            hub.get_wave(&wave).unwrap().unwrap().name(),
            "renamed later"
        );
    }

    #[test]
    fn a_page_carries_a_deep_chain_before_its_changed_leaf() {
        let dir = tempfile::tempdir().unwrap();
        let store = machine(&dir, "hub");
        let repository = store.repository_id(REPO).unwrap().unwrap();
        let depth = 10_000_u32;
        {
            let conn = store.conn.lock().unwrap();
            conn.execute(
                "WITH RECURSIVE chain(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM chain WHERE n<?2)
                 INSERT INTO tasks(id,repository_id,issue_identifier,created_at,parent_task_id)
                 SELECT printf('task_%032x',n),?1,printf('lf-%032x',n),1,
                        CASE WHEN n>1 THEN printf('task_%032x',n-1) END FROM chain",
                rusqlite::params![repository.as_str(), depth],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO plan_changes(repo,owner_table,owner_id) VALUES(?1,'tasks',?2)",
                rusqlite::params![REPO, format!("task_{depth:032x}")],
            )
            .unwrap();
        }

        let page = store
            .plan_records_since(REPO, &SyncScope::repository(fixture_repository()), 0, 1)
            .unwrap();

        assert!(!page.more);
        assert_eq!(page.records.len(), depth as usize);
        for (n, record) in (1..=depth).zip(page.records) {
            assert_eq!(record.id, format!("task_{n:032x}"));
        }
    }

    #[test]
    fn a_partial_page_keeps_valid_tasks_even_when_children_arrive_first() {
        use loopflow_model::plan::{PlanRecord, PlanRecordKind};

        let dir = tempfile::tempdir().unwrap();
        let (spoke, hub) = (machine(&dir, "spoke"), machine(&dir, "hub"));
        let (_, parent) = task(&spoke, "Parent");
        let parent_task = spoke.task(&parent).unwrap().unwrap();
        let child = WorkId::new();
        spoke
            .create_task(&NewTask {
                id: child.clone(),
                repository_id: parent_task.repository_id,
                project_id: parent_task.project_id,
                parent_task_id: Some(parent.clone()),
                title: "Child".into(),
                description: String::new(),
                due_date: None,
            })
            .unwrap();
        let mut page = spoke
            .plan_records_since(
                REPO,
                &SyncScope::repository(fixture_repository()),
                0,
                usize::MAX,
            )
            .unwrap()
            .records;
        page.reverse();
        let invalid = WaveId::new();
        page.push(PlanRecord {
            kind: PlanRecordKind::Work,
            id: invalid.to_string(),
            fields: vec![PlanField::ShortName(Some("invalid/name".into()))],
        });

        let refused = crate::test_fixture::upload(&hub, REPO, page).unwrap();

        assert_eq!(refused.len(), 1, "{refused:?}");
        assert_eq!(refused[0].id, invalid.as_str());
        assert_eq!(
            hub.task(&child).unwrap().unwrap().parent_task_id,
            Some(parent)
        );
    }

    #[test]
    fn a_named_works_hub_snapshot_and_retirement_follow_its_work_row() {
        let dir = tempfile::tempdir().unwrap();
        let (laptop, hub) = (machine(&dir, "laptop"), machine(&dir, "hub"));
        let (wave, _) = task(&hub, "A Task");

        // A process launched before the upgrade changed the released row
        // after the Work row was backfilled.
        hub.conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE waves SET name='released-name',retired_at=1 WHERE id=?1",
                [&wave],
            )
            .unwrap();

        exchange(&laptop, &hub);
        let id = loopflow_model::id::WorkId::from(&wave);
        let local = laptop.work_by_id(&id).unwrap().unwrap();
        assert_eq!(local.short_name.as_deref(), Some("plan"));
        assert!(local.ended_at.is_none());

        hub.retire_waves(std::slice::from_ref(&wave), "removed")
            .unwrap();
        assert_eq!(
            hub.get_wave(&wave).unwrap().unwrap().retirement_reason(),
            Some("removed")
        );
        exchange(&laptop, &hub);
        assert!(laptop.get_wave(&wave).unwrap().unwrap().is_retired());
    }

    #[test]
    fn relinking_reaches_a_peer_even_when_the_replacement_arrives_first() {
        use loopflow_model::id::WorkId;
        use loopflow_model::plan::{LinkBinding, PlanRecord, PlanRecordKind};

        let dir = tempfile::tempdir().unwrap();
        let (hub, laptop) = (machine(&dir, "hub"), machine(&dir, "laptop"));
        let (wave, _) = task(&hub, "Shared work");
        let owner = WorkId::from(&wave);
        let link = |id: &str, provider: &str, kind: &str, external: &str| PlanRecord {
            kind: PlanRecordKind::WorkLink,
            id: id.into(),
            fields: vec![
                PlanField::LinkOwner(owner.clone()),
                PlanField::Binding(LinkBinding {
                    domain: "tracker".into(),
                    provider: provider.into(),
                    external_kind: kind.into(),
                    external_id: external.into(),
                }),
            ],
        };
        let first = link(
            "link_11111111-1111-4111-8111-111111111111",
            "linear",
            "project",
            "first-project",
        );
        let next = link(
            "link_22222222-2222-4222-8222-222222222222",
            "linear",
            "project",
            "next-project",
        );
        assert!(crate::test_fixture::upload(&hub, REPO, vec![first.clone()])
            .unwrap()
            .is_empty());
        exchange(&laptop, &hub);
        let since = laptop
            .plan_carrier(REPO)
            .unwrap()
            .unwrap()
            .seen_seq
            .unwrap();
        assert!(crate::test_fixture::upload(&hub, REPO, vec![next.clone()])
            .unwrap()
            .is_empty());

        let page = hub
            .plan_records_since(
                REPO,
                &SyncScope::repository(fixture_repository()),
                since,
                usize::MAX,
            )
            .unwrap();
        let old = page
            .records
            .iter()
            .find(|r| r.id == first.id)
            .unwrap()
            .clone();
        let new = page
            .records
            .iter()
            .find(|r| r.id == next.id)
            .unwrap()
            .clone();
        let arrival = |records: &[PlanRecord]| {
            laptop
                .import_hub_records(
                    REPO,
                    &SyncScope::repository(fixture_repository()),
                    records,
                    page.seq,
                    &Default::default(),
                    "hub",
                    None,
                )
                .unwrap()
        };
        assert!(arrival(&[new]).is_empty());
        assert!(arrival(&[old]).is_empty());
        let conn = laptop.conn.lock().unwrap();
        let state = |id: &str| super::work_records::read(&conn, "work_links", id).unwrap();
        assert!(state(&first.id)
            .iter()
            .any(|field| matches!(field, PlanField::UnlinkedAt(Some(_)))));
        assert!(state(&next.id).contains(&PlanField::UnlinkedAt(None)));
    }

    #[test]
    fn an_interrupted_first_read_keeps_tasks_notes_and_a_running_graph_under_the_hubs_wave() {
        use loopflow_model::{durable::ProjectId, id::WorkId};

        let dir = tempfile::tempdir().unwrap();
        let (laptop, hub) = (machine(&dir, "laptop"), machine(&dir, "hub"));
        let (shared, theirs) = task(&hub, "in the hub's plan");
        let (old, mine) = task(&laptop, "in the laptop's plan");
        let old_project = ProjectId::for_wave(&old);
        let project = ProjectId::for_wave(&shared);
        assert_ne!(old, shared);
        let child = Wave::new(WaveId::new(), "child".into(), REPO.into()).with_parent(old.clone());
        crate::test_fixture::wave(&laptop, &child);

        // Both copies already link the same tracker Project.
        for (store, project) in [(&laptop, &old_project), (&hub, &project)] {
            store
                .edit_project_fields(
                    project,
                    &[WorkValue::ProjectLinearId(Some("tracker-project".into()))],
                )
                .unwrap();
        }
        let note = laptop
            .add_memory(&WorkId::from(&old), "Local knowledge", "cli")
            .unwrap();
        let owner = WorkId::from(&shared);
        let graph = loopflow_model::id::LfProcessId::new();
        let mut launch = crate::test_fixture::graph_launch(&graph, "code");
        launch.repo = Some(REPO.into());
        launch.cwd = Some(REPO.into());
        laptop.record_graph(&launch, Some(&mine), None).unwrap();
        let graph_summary = |store: &SqliteStore| {
            store
                .graph_process(graph.as_str(), crate::graph_process::Execution::result)
                .unwrap()
                .unwrap()
                .1
                .summary
        };
        assert_eq!(graph_summary(&laptop).wave_id.as_ref(), Some(&old));

        // Save just the first page (only the Wave), then reopen the store.
        laptop
            .select_carrier(REPO, &SyncScope::repository(fixture_repository()), "hub")
            .unwrap();
        let wave_page = hub
            .plan_records_since(REPO, &SyncScope::repository(fixture_repository()), 0, 1)
            .unwrap();
        assert!(wave_page.more);
        assert_eq!(wave_page.records.len(), 1);
        assert_eq!(wave_page.records[0].id, shared.as_str());
        let refused = laptop
            .apply_replica_page(
                REPO,
                &SyncScope::repository(fixture_repository()),
                &wave_page,
                &Default::default(),
                "hub",
                None,
            )
            .unwrap();
        assert!(refused.is_empty(), "{refused:?}");
        drop(laptop);
        let laptop = machine(&dir, "laptop");
        let summary = graph_summary(&laptop);
        assert_eq!(summary.wave_id.as_ref(), Some(&shared));
        assert_eq!(summary.task_id.as_ref(), Some(&mine));
        assert_eq!(
            summary.state,
            crate::session::GraphProcessSummaryState::Current
        );
        assert_eq!(
            laptop
                .get_wave(&old)
                .unwrap()
                .unwrap()
                .superseded_by_wave_id(),
            Some(&shared)
        );

        exchange(&laptop, &hub);
        assert_eq!(laptop.plan_carrier(REPO).unwrap().unwrap().not_taken, None);
        assert_eq!(unsent(&laptop), 0);
        for store in [&hub, &laptop] {
            assert_eq!(
                store.work_by_id(&mine).unwrap().unwrap().parent_id.as_ref(),
                Some(&owner)
            );
            assert_eq!(title(store, &theirs), "in the hub's plan");
            assert_eq!(
                store
                    .get_wave(child.id())
                    .unwrap()
                    .unwrap()
                    .parent_wave_id(),
                Some(&shared)
            );
            assert_eq!(
                store
                    .work_project(&owner, crate::planning_sync::TrackerKind::Linear)
                    .unwrap()
                    .as_deref(),
                Some("tracker-project")
            );
            assert_eq!(store.show_memory(REPO, note.as_str()).unwrap().owner, owner);
        }
        assert!(hub.get_wave(&old).unwrap().is_none());
    }
}
