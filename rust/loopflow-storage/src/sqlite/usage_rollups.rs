//! Replicate hourly spend, never raw turns. Only the originating Machine
//! derives its buckets, outside history's turn write and the planning lock.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::time::Duration;

use loopflow_model::contract::{
    MachineSpend, RepositoryUsage, RepositoryUsageSeries, SkillUsage, SpendCompleteness,
    TokenUsage, UnixSeconds, UsageBucket, UsageBucketTotals, UsageMachineAttribution,
    UsageMachineStatus, UsageMultiScale, UsageReport, UsageScaleSeries, WorkSpend, WorkUsage,
};
use loopflow_model::durable::{MachineId, RepositoryId};
use loopflow_model::id::WorkId;
use loopflow_model::plan::{portable_usage_dimension, RollupKey, UsageRollupState};
use rusqlite::{params, Connection, ErrorCode, OptionalExtension, Row, TransactionBehavior};
use time::Date;

use super::plan_carriers;
use super::planning_write::WriteOrigin;
use super::work_detail::work_kind_sql;
use super::SqliteStore;
use crate::work::ancestry::spend_subtree;
use crate::{StoreError, StoreResult};

pub(super) const HOURLY: &str = "usage_hourly_rollups";

const HOUR_FORMAT: &str = "%Y-%m-%dT%H:00:00Z";
const COUNTS: &str = "turn_count,priced_turns,metered_turns,input_tokens,cached_input_tokens,
    cache_write_tokens,output_tokens,reasoning_tokens,cost_usd,routed_turns,fallback_turns";
const BY_KEY: &str = "machine_id=?1 AND hour=?2 AND work_id=?3 AND skill=?4 AND agent=?5";

fn read_state(row: &Row<'_>, i: usize) -> rusqlite::Result<UsageRollupState> {
    Ok(UsageRollupState {
        turn_count: row.get(i)?,
        priced_turns: row.get(i + 1)?,
        metered_turns: row.get(i + 2)?,
        input_tokens: row.get(i + 3)?,
        cached_input_tokens: row.get(i + 4)?,
        cache_write_tokens: row.get(i + 5)?,
        output_tokens: row.get(i + 6)?,
        reasoning_tokens: row.get(i + 7)?,
        cost_usd: row.get(i + 8)?,
        routed_turns: row.get(i + 9)?,
        fallback_turns: row.get(i + 10)?,
    })
}

pub(super) fn read(conn: &Connection, key: &RollupKey) -> StoreResult<UsageRollupState> {
    conn.prepare_cached(&format!("SELECT {COUNTS} FROM {HOURLY} WHERE {BY_KEY}"))?
        .query_row(key.parts(), |row| read_state(row, 0))
        .optional()?
        .ok_or(StoreError::NotFound)
}

pub(super) fn save(
    conn: &Connection,
    key: &RollupKey,
    state: &UsageRollupState,
    origin: WriteOrigin,
    generation: Option<&str>,
) -> StoreResult<()> {
    let tokens = [
        state.input_tokens,
        state.cached_input_tokens,
        state.cache_write_tokens,
        state.output_tokens,
        state.reasoning_tokens,
    ];
    if state.priced_turns < 0
        || state.metered_turns < 0
        || state.priced_turns > state.turn_count
        || state.metered_turns > state.turn_count
        || state.routed_turns > state.turn_count
        || state.fallback_turns < 0
        || state.fallback_turns > state.routed_turns
        || tokens
            .iter()
            .any(|&count| count < 0 || (state.metered_turns == 0 && count != 0))
        || (state.priced_turns == 0) != state.cost_usd.is_none()
        || state
            .cost_usd
            .is_some_and(|cost| !cost.is_finite() || cost < 0.0)
    {
        return Err(StoreError::InvalidData(
            "invalid usage rollup measurement".into(),
        ));
    }
    let [machine, hour, work, skill, agent] = key.parts();
    let changed = conn
        .prepare_cached(&format!(
        "INSERT INTO {HOURLY}(machine_id,hour,work_id,skill,agent,{COUNTS},history_generation,updated_at)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,unixepoch())
         ON CONFLICT(machine_id,hour,work_id,skill,agent) DO UPDATE SET
            ({COUNTS},history_generation,updated_at)=(?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,unixepoch())
         WHERE ({COUNTS}) IS NOT (?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)"
    ))?
        .execute(params![
            machine,
            hour,
            work,
            skill,
            agent,
            state.turn_count,
            state.priced_turns,
            state.metered_turns,
            state.input_tokens,
            state.cached_input_tokens,
            state.cache_write_tokens,
            state.output_tokens,
            state.reasoning_tokens,
            state.cost_usd,
            state.routed_turns,
            state.fallback_turns,
            generation,
        ])?;
    if changed != 0 {
        // Always mark the field, even on creation. A receipt for a frozen
        // value must not clear a correction made while that value was in flight.
        plan_carriers::record_change(
            conn,
            HOURLY,
            &key.record_id()?,
            &["usage_hourly_rollup"],
            origin,
            false,
        )?;
    }
    Ok(())
}

const HISTORY_COUNTS: &str = "COUNT(*),COUNT(t.cost_usd),
    COUNT(COALESCE(t.input_tokens,t.cached_input_tokens,t.cache_write_tokens,t.output_tokens,t.reasoning_tokens)),
    COALESCE(SUM(t.input_tokens),0),COALESCE(SUM(t.cached_input_tokens),0),
    COALESCE(SUM(t.cache_write_tokens),0),COALESCE(SUM(t.output_tokens),0),
    COALESCE(SUM(t.reasoning_tokens),0),SUM(t.cost_usd),
    COUNT(t.routed_agent),COUNT(CASE WHEN t.routed_agent IS NOT NULL THEN t.fallback_reason END)";

// Both readers use the same keys, including attribution from older turns.
const HISTORY_TIME: &str = "COALESCE(t.started_at,
    CASE WHEN t.captured_event IS NULL AND t.lf_process_id IS NULL
         THEN COALESCE(t.usage_at,t.ended_at) END)";
const HISTORY_DIMENSIONS: &str = "COALESCE(t.task_id,t.wave_id,r.id,''),
    COALESCE(t.skill,''),
    CASE WHEN NULLIF(t.provider,'') IS NULL THEN ''
         WHEN NULLIF(t.model,'') IS NULL THEN t.provider
         ELSE t.provider||':'||t.model END";
const HISTORY_SOURCE: &str = "history.turns t LEFT JOIN repository_plans r
    ON t.task_id IS NULL AND t.wave_id IS NULL AND r.repo=t.repository AND r.selected=1";

fn bucket_key(row: &Row<'_>, machine: &MachineId) -> rusqlite::Result<RollupKey> {
    Ok(RollupKey {
        machine: machine.clone(),
        hour: row.get::<_, Option<String>>(0)?.unwrap_or_default(),
        work: row.get(1)?,
        skill: row.get(2)?,
        agent: row.get(3)?,
    })
}

fn history_key(row: &Row<'_>, machine: &MachineId) -> rusqlite::Result<RollupKey> {
    let mut key = bucket_key(row, machine)?;
    // Old or unbound history may contain local labels. Never sync them.
    key.work = WorkId::parse(&key.work).map_or_else(|_| String::new(), |id| id.to_string());
    if !portable_usage_dimension(&key.skill) {
        key.skill.clear();
    }
    if !portable_usage_dimension(&key.agent) {
        key.agent.clear();
    }
    Ok(key)
}

fn derive(
    conn: &mut Connection,
    path: &Path,
    machine: &MachineId,
) -> StoreResult<(String, HashMap<RollupKey, UsageRollupState>)> {
    attach_history(conn, path)?;
    if crate::history::generation(conn)?.is_none() {
        crate::history::upgrade_existing(path)?;
    }
    let snapshot = conn.savepoint()?;
    let generation = crate::history::generation(&snapshot)?.ok_or_else(|| {
        StoreError::InvalidData("history upgrade did not establish a generation".into())
    })?;
    let mut query = snapshot.prepare(&format!(
        "SELECT strftime('{HOUR_FORMAT}',{HISTORY_TIME},'unixepoch') AS hour,{HISTORY_DIMENSIONS},{HISTORY_COUNTS}
         FROM {HISTORY_SOURCE}
         GROUP BY 1,2,3,4 HAVING hour IS NOT NULL"
    ))?;
    let rows = query.query_map([], |row| {
        Ok((history_key(row, machine)?, read_state(row, 4)?))
    })?;
    let mut result = HashMap::new();
    for row in rows {
        let (key, state) = row?;
        key.validate()
            .map_err(|error| StoreError::InvalidData(error.to_string()))?;
        add(result.entry(key).or_insert(UsageRollupState::EMPTY), &state);
    }
    Ok((generation, result))
}

fn add(total: &mut UsageRollupState, state: &UsageRollupState) {
    total.turn_count += state.turn_count;
    total.priced_turns += state.priced_turns;
    total.metered_turns += state.metered_turns;
    total.routed_turns += state.routed_turns;
    total.fallback_turns += state.fallback_turns;
    total.input_tokens += state.input_tokens;
    total.cached_input_tokens += state.cached_input_tokens;
    total.cache_write_tokens += state.cache_write_tokens;
    total.output_tokens += state.output_tokens;
    total.reasoning_tokens += state.reasoning_tokens;
    if let Some(cost) = state.cost_usd {
        *total.cost_usd.get_or_insert(0.0) += cost;
    }
}

fn attach_history(conn: &Connection, path: &Path) -> StoreResult<()> {
    // A history lock must not delay a planning read or exchange.
    conn.busy_timeout(Duration::ZERO)?;
    // A pooled connection keeps its attachment between reads.
    let attached = conn
        .prepare_cached("SELECT 1 FROM pragma_database_list WHERE name='history'")?
        .exists([])?;
    if attached {
        return Ok(());
    }
    crate::history::attach_existing(conn, path)
}

fn optional_history<T>(read: impl FnOnce() -> StoreResult<T>) -> StoreResult<Option<T>> {
    match read() {
        Ok(value) => Ok(Some(value)),
        Err(StoreError::Sqlite(rusqlite::Error::SqliteFailure(error, _)))
            if matches!(
                error.code,
                ErrorCode::CannotOpen
                    | ErrorCode::DatabaseBusy
                    | ErrorCode::DatabaseLocked
                    | ErrorCode::ReadOnly
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

impl SqliteStore {
    /// Refresh on the sync cadence, not on each turn or page. The history
    /// snapshot closes before any planning write can take the write lock.
    pub fn refresh_local_usage_rollups(&self) -> StoreResult<()> {
        let Some(path) = self.path() else {
            return Ok(());
        };
        // A Personal cursor can race the sync worker. Serialize snapshots in
        // publication order, without holding the planning connection to scan.
        let mut rollups = self.history.rollups.lock().expect("rollups poisoned");
        let stamp = crate::history::FileStamp::read(&path)?;
        if rollups.published.as_ref() == Some(&stamp) {
            return Ok(());
        }
        let machine = self.saved_local_machine()?.id;
        let reader = crate::history::reader(&mut rollups.reader, &path)?;
        if let Some((generation, current)) = optional_history(|| derive(reader, &path, &machine))? {
            self.publish_rollups(&machine, &generation, current)?;
            rollups.published = Some(stamp);
        }
        Ok(())
    }

    fn publish_rollups(
        &self,
        machine: &MachineId,
        generation: &str,
        mut current: HashMap<RollupKey, UsageRollupState>,
    ) -> StoreResult<()> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let mut changed = Vec::new();
        let mut stamps = Vec::new();
        {
            let mut query = conn.prepare_cached(&format!(
                "SELECT hour,work_id,skill,agent,history_generation,{COUNTS}
                 FROM {HOURLY} WHERE machine_id=?1"
            ))?;
            let mut stored = query.query([machine.as_str()])?;
            while let Some(row) = stored.next()? {
                let key = bucket_key(row, machine)?;
                let covered = row.get_ref(4)?.as_str().ok() == Some(generation);
                let next = match current.remove(&key) {
                    Some(next) => next,
                    None if covered => UsageRollupState::EMPTY,
                    None => continue,
                };
                if next != read_state(row, 5)? {
                    changed.push((key, next));
                } else if !covered {
                    stamps.push(key);
                }
            }
        }
        if changed.is_empty() && current.is_empty() && stamps.is_empty() {
            return Ok(());
        }
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for (key, state) in changed.into_iter().chain(current) {
            save(&tx, &key, &state, WriteOrigin::Local, Some(generation))?;
        }
        if !stamps.is_empty() {
            let mut stamp = tx.prepare_cached(&format!(
                "UPDATE {HOURLY} SET history_generation=?6
                 WHERE {BY_KEY} AND history_generation IS NOT ?6"
            ))?;
            for key in stamps {
                let [machine, hour, work, skill, agent] = key.parts();
                stamp.execute(params![machine, hour, work, skill, agent, generation])?;
            }
        }
        tx.commit()?;
        Ok(())
    }
}

fn completeness(turns: i64, priced: i64) -> SpendCompleteness {
    match priced {
        0 => SpendCompleteness::Unavailable,
        n if n == turns => SpendCompleteness::Complete,
        _ => SpendCompleteness::Partial,
    }
}

// History stores nullable components. Rollups retain a metered-turn count
// alongside their non-null components, so an unmetered bucket stays unknown.
const HISTORY_USAGE: &str = "SUM(CASE WHEN COALESCE(t.input_tokens,t.cached_input_tokens,t.cache_write_tokens) IS NOT NULL
    THEN COALESCE(t.input_tokens,0)+COALESCE(t.cached_input_tokens,0)+COALESCE(t.cache_write_tokens,0) END),
    SUM(t.cached_input_tokens),SUM(t.output_tokens),SUM(t.cost_usd)";
const ROLLUP_USAGE: &str = "CASE WHEN SUM(u.metered_turns)>0
    THEN SUM(u.input_tokens+u.cached_input_tokens+u.cache_write_tokens) END,
    CASE WHEN SUM(u.metered_turns)>0 THEN SUM(u.cached_input_tokens) END,
    CASE WHEN SUM(u.metered_turns)>0 THEN SUM(u.output_tokens) END,SUM(u.cost_usd)";

pub(super) fn live_spend_sql() -> String {
    format!(
        "{}, owners(id) AS (
             SELECT id FROM subtree
             UNION ALL
             SELECT r.repo FROM subtree b
             CROSS JOIN repository_plans r ON r.id=b.repository AND r.selected=1
             WHERE b.id=b.repository
         )
         SELECT strftime('{HOUR_FORMAT}',{HISTORY_TIME},'unixepoch') AS hour,{HISTORY_DIMENSIONS},COUNT(*),COUNT(t.cost_usd),{HISTORY_USAGE}
         FROM {HISTORY_SOURCE}
         WHERE COALESCE(t.task_id,t.wave_id,t.repository) IN (SELECT +id FROM owners)
         GROUP BY 1,2,3,4",
        spend_subtree("?1")
    )
}

fn read_usage(row: &Row<'_>, i: usize) -> rusqlite::Result<TokenUsage> {
    Ok(TokenUsage {
        input_tokens: row.get(i)?,
        cached_input_tokens: row.get(i + 1)?,
        output_tokens: row.get(i + 2)?,
        cost_usd: row.get(i + 3)?,
    })
}

struct Spend {
    turns: i64,
    priced: i64,
    usage: TokenUsage,
}

impl Spend {
    fn empty() -> Self {
        Self {
            turns: 0,
            priced: 0,
            usage: TokenUsage::UNREPORTED,
        }
    }

    fn read(row: &Row<'_>, i: usize) -> rusqlite::Result<Self> {
        Ok(Self {
            turns: row.get(i)?,
            priced: row.get(i + 1)?,
            usage: read_usage(row, i + 2)?,
        })
    }

    fn add(&mut self, other: Self) {
        self.turns += other.turns;
        self.priced += other.priced;
        for (total, count) in [
            (&mut self.usage.input_tokens, other.usage.input_tokens),
            (
                &mut self.usage.cached_input_tokens,
                other.usage.cached_input_tokens,
            ),
            (&mut self.usage.output_tokens, other.usage.output_tokens),
        ] {
            if let Some(count) = count {
                *total.get_or_insert(0) += count;
            }
        }
        if let Some(cost) = other.usage.cost_usd {
            *self.usage.cost_usd.get_or_insert(0.0) += cost;
        }
    }

    fn project(self, machine_id: MachineId, synced_at: Option<UnixSeconds>) -> MachineSpend {
        MachineSpend {
            machine_id,
            synced_at,
            completeness: completeness(self.turns, self.priced),
            usage: self.usage,
        }
    }
}

fn machine_spend_sql() -> String {
    format!(
        "{} SELECT u.machine_id,SUM(u.turn_count),SUM(u.priced_turns),
                  {ROLLUP_USAGE},MAX(u.updated_at)
         FROM subtree b CROSS JOIN usage_hourly_rollups u ON u.work_id=b.id
         WHERE u.turn_count>0 AND u.machine_id IS NOT ?2 GROUP BY u.machine_id",
        spend_subtree("?1")
    )
}

fn preserved_spend_sql() -> String {
    format!(
        "{} SELECT u.hour,u.work_id,u.skill,u.agent,u.turn_count,u.priced_turns,
                   CASE WHEN u.metered_turns>0 THEN u.input_tokens+u.cached_input_tokens+u.cache_write_tokens END,
                   CASE WHEN u.metered_turns>0 THEN u.cached_input_tokens END,
                   CASE WHEN u.metered_turns>0 THEN u.output_tokens END,u.cost_usd
         FROM subtree b CROSS JOIN usage_hourly_rollups u ON u.work_id=b.id
         WHERE u.turn_count>0 AND u.machine_id=?2
           AND (?3 IS NULL OR u.history_generation IS NOT ?3)",
        spend_subtree("?1")
    )
}

pub(super) fn subtree_spend(
    conn: &Connection,
    path: &Path,
    id: &WorkId,
) -> StoreResult<Vec<MachineSpend>> {
    let local = super::durable::map_local_machine(conn)?.id;
    let live = optional_history(|| {
        attach_history(conn, path)?;
        let generation = crate::history::generation(conn)?;
        let mut keys = HashSet::new();
        let mut spend = Spend::empty();
        let mut query = conn.prepare_cached(&live_spend_sql())?;
        let mut rows = query.query([id])?;
        while let Some(row) = rows.next()? {
            keys.insert(history_key(row, &local)?);
            spend.add(Spend::read(row, 4)?);
        }
        Ok((generation, keys, spend))
    })
    .unwrap_or_else(|error| {
        tracing::debug!(%error, "live Work spend unavailable");
        None
    });
    let exclude = live.as_ref().map(|_| local.as_str());
    let mut query = conn.prepare_cached(&machine_spend_sql())?;
    let mut saved = query
        .query_map(params![id, exclude], |row| {
            Ok(Spend::read(row, 1)?.project(
                MachineId::from_raw(row.get::<_, String>(0)?),
                row.get::<_, Option<i64>>(7)?.map(UnixSeconds),
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if let Some((generation, keys, mut spend)) = live {
        let mut query = conn.prepare_cached(&preserved_spend_sql())?;
        let mut rows = query.query(params![id, local.as_str(), generation])?;
        while let Some(row) = rows.next()? {
            // A live bucket replaces the previous measurement for its exact
            // key, even before the next sync refresh persists that replacement.
            if !keys.contains(&bucket_key(row, &local)?) {
                spend.add(Spend::read(row, 4)?);
            }
        }
        saved.insert(0, spend.project(local, None));
    } else if !saved.iter().any(|row| row.machine_id == local) {
        saved.insert(0, Spend::empty().project(local, None));
    }
    Ok(saved)
}

// One rollup population for both the Skill table and Work rankings. Work
// scopes seek by Work and hour. My Work includes unattributed turns too.
fn usage_window(scope: Option<&WorkId>) -> String {
    let range = "u.hour>=?1 AND u.hour<?2 AND u.turn_count>0";
    let columns = "u.work_id,u.skill,u.cost_usd,u.turn_count,u.input_tokens,u.output_tokens,
                   u.cached_input_tokens,u.cache_write_tokens,u.metered_turns,u.routed_turns,u.fallback_turns";
    match scope {
        None => {
            format!("WITH window AS (SELECT {columns} FROM usage_hourly_rollups u WHERE {range})")
        }
        Some(_) => format!(
            "{}, window AS (
                SELECT {columns} FROM subtree b CROSS JOIN usage_hourly_rollups u ON u.work_id=b.id
                WHERE {range}
            )",
            spend_subtree("?3")
        ),
    }
}

impl SqliteStore {
    fn usage_snapshot<T>(
        &self,
        path: &Path,
        read: impl FnOnce(&Connection) -> StoreResult<T>,
    ) -> StoreResult<T> {
        let mut slot = self
            .history
            .usage_reader
            .lock()
            .expect("usage reader poisoned");
        let snapshot = crate::history::reader(&mut slot, path)?.savepoint()?;
        read(&snapshot)
    }

    /// Spend under any Work ID, including My Work and Org Areas that are
    /// outside repository-relative selectors.
    pub fn work_spend(&self, id: &WorkId) -> StoreResult<WorkSpend> {
        let Some(path) = self.path() else {
            return Ok(WorkSpend {
                machines: Vec::new(),
            });
        };
        self.usage_snapshot(&path, |snapshot| {
            Ok(WorkSpend {
                machines: subtree_spend(snapshot, &path, id)?,
            })
        })
    }

    /// A Session's reported usage from history.db. Every count is null when
    /// history is gone or no turn reported it; missing usage is never zero.
    pub fn session_usage(&self, session: &str) -> StoreResult<TokenUsage> {
        let Some(path) = self.path() else {
            return Ok(TokenUsage::UNREPORTED);
        };
        let usage = self.usage_snapshot(&path, |snapshot| {
            optional_history(|| {
                attach_history(snapshot, &path)?;
                if crate::history::uninitialized(snapshot)? {
                    return Ok(TokenUsage::UNREPORTED);
                }
                let sql =
                    format!("SELECT {HISTORY_USAGE} FROM history.turns t WHERE t.session_id=?1");
                Ok(snapshot.query_row(&sql, [session], |row| read_usage(row, 0))?)
            })
        })?;
        Ok(usage.unwrap_or(TokenUsage::UNREPORTED))
    }
}

const HOUR_SECONDS: i64 = 3600;
const DAY_SECONDS: i64 = 24 * HOUR_SECONDS;

struct Scale {
    start: i64,
    width: i64,
    buckets: Vec<UsageRollupState>,
}

impl Scale {
    fn new(anchor: i64, width: i64, count: usize) -> Self {
        Self {
            start: (anchor.div_euclid(width) + 1 - count as i64) * width,
            width,
            buckets: vec![UsageRollupState::EMPTY; count],
        }
    }

    fn record(&mut self, at: i64, state: &UsageRollupState) {
        let index = (at - self.start).div_euclid(self.width);
        let Some(bucket) = self.buckets.get_mut(index as usize) else {
            return;
        };
        add(bucket, state);
    }

    fn project(self) -> UsageScaleSeries {
        let mut sum = UsageRollupState::EMPTY;
        let buckets = self
            .buckets
            .into_iter()
            .enumerate()
            .map(|(i, state)| {
                add(&mut sum, &state);
                UsageBucket {
                    start: UnixSeconds(self.start + i as i64 * self.width),
                    totals: measurements(state),
                }
            })
            .collect();
        UsageScaleSeries {
            bucket_seconds: self.width as u64,
            buckets,
            totals: measurements(sum),
        }
    }
}

fn measurements(state: UsageRollupState) -> UsageBucketTotals {
    let metered = state.metered_turns > 0;
    UsageBucketTotals {
        turns: state.turn_count as u64,
        metered_turns: state.metered_turns as u64,
        priced_turns: state.priced_turns as u64,
        cached_input_tokens: metered.then_some(state.cached_input_tokens as u64),
        uncached_input_tokens: metered
            .then_some(state.input_tokens as u64 + state.cache_write_tokens as u64),
        output_tokens: metered.then_some(state.output_tokens as u64),
        cost_usd: state.cost_usd,
    }
}

struct Series {
    hours: Scale,
    week: Scale,
    month: Scale,
    last: Option<UnixSeconds>,
}

impl Series {
    fn new(as_of: UnixSeconds) -> Self {
        Self {
            hours: Scale::new(as_of.0, HOUR_SECONDS, 24),
            week: Scale::new(as_of.0, 6 * HOUR_SECONDS, 28),
            month: Scale::new(as_of.0, DAY_SECONDS, 30),
            last: None,
        }
    }

    fn project(self) -> UsageMultiScale {
        UsageMultiScale {
            hours_24: self.hours.project(),
            days_7: self.week.project(),
            days_30: self.month.project(),
        }
    }
}

/// Read the replicated plan only. An idle Machine's last report can predate
/// every chart, so seek the latest update independently of the chart ranges.
pub fn repository_usage_series(
    path: &Path,
    as_of: UnixSeconds,
) -> StoreResult<RepositoryUsageSeries> {
    if !super::work_detail::registry_exists(path)? {
        return repository_usage_in(None, as_of);
    }
    let mut conn = super::open_unmigrated(path)?;
    let snapshot = conn.savepoint()?;
    repository_usage_in(Some(&snapshot), as_of)
}

fn repository_usage_in(
    conn: Option<&Connection>,
    as_of: UnixSeconds,
) -> StoreResult<RepositoryUsageSeries> {
    let anchor = time::OffsetDateTime::from_unix_timestamp(as_of.0)
        .map_err(|e| StoreError::InvalidData(e.to_string()))?;
    if !(1..=9999).contains(&anchor.year()) {
        return Err(StoreError::InvalidData(
            "usage window outside UTC rollup dates".into(),
        ));
    }
    let mut unattributed = Series::new(as_of);
    let mut repositories = BTreeMap::new();
    let mut machines = Vec::new();
    let mut sync_error = None;
    if let Some(conn) = conn {
        let mut selected = conn.prepare("SELECT id FROM repository_plans WHERE selected=1")?;
        for id in selected.query_map([], |row| row.get::<_, String>(0))? {
            repositories.insert(id?, Series::new(as_of));
        }
        let last_hour = (as_of.0.div_euclid(DAY_SECONDS) + 1) * DAY_SECONDS - HOUR_SECONDS;
        let mut query = conn.prepare(&format!(
            "SELECT unixepoch(u.hour), COALESCE(t.sync_channel,u.work_id), {COUNTS}
             FROM {HOURLY} u LEFT JOIN tasks t ON t.id=u.work_id
             WHERE u.hour BETWEEN strftime('{HOUR_FORMAT}',?1,'unixepoch')
                              AND strftime('{HOUR_FORMAT}',?2,'unixepoch')
               AND u.turn_count>0"
        ))?;
        let mut rows = query.query(params![unattributed.month.start, last_hour])?;
        while let Some(row) = rows.next()? {
            let at: i64 = row.get(0)?;
            let id: String = row.get(1)?;
            let state = read_state(row, 2)?;
            let series = repositories.get_mut(&id).unwrap_or(&mut unattributed);
            series.hours.record(at, &state);
            series.week.record(at, &state);
            series.month.record(at, &state);
            series.last = series.last.max(Some(UnixSeconds(at)));
        }
        machines = machine_attribution(conn)?;
        sync_error = conn
            .query_row(
                "SELECT error FROM plan_carriers WHERE repo=?1 AND carrier='hub'",
                [plan_carriers::PERSONAL_CHANNEL],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
    }
    Ok(RepositoryUsageSeries {
        as_of,
        repositories: repositories
            .into_iter()
            .map(|(id, series)| RepositoryUsage {
                repository_id: RepositoryId::from_raw(id),
                last_activity_at: series.last,
                series: series.project(),
            })
            .collect(),
        unattributed: unattributed.project(),
        machines,
        sync_error,
    })
}

fn machine_attribution(conn: &Connection) -> StoreResult<Vec<UsageMachineAttribution>> {
    let mut query = conn.prepare(
        "SELECT id,
            (SELECT MAX(updated_at) FROM usage_hourly_rollups WHERE machine_id=m.id)
         FROM machines m ORDER BY id",
    )?;
    let machines = query
        .query_map([], |row| {
            let id: String = row.get(0)?;
            let hourly_synced_at = row.get::<_, Option<i64>>(1)?.map(UnixSeconds);
            let status = if hourly_synced_at.is_none() {
                UsageMachineStatus::NeverReported
            } else {
                UsageMachineStatus::Complete
            };
            Ok(UsageMachineAttribution {
                machine_id: MachineId::from_raw(id),
                status,
                daily_synced_at: None,
                hourly_synced_at,
                missing_hourly_turns: 0,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(machines)
}

/// One snapshot of the synced rollups for a half-open UTC day range.
/// No history connection or refresh belongs on this read path.
pub fn usage_report(
    path: &Path,
    scope: Option<&WorkId>,
    from: Date,
    before: Date,
) -> StoreResult<UsageReport> {
    let mut conn = super::open_unmigrated(path)?;
    usage_report_in(&mut conn, scope, from, before)
}

fn usage_report_in(
    conn: &mut Connection,
    scope: Option<&WorkId>,
    from: Date,
    before: Date,
) -> StoreResult<UsageReport> {
    let scope = scope.filter(|id| **id != WorkId::personal_root());
    let snapshot = conn.savepoint()?;
    let from = format!("{from}T00:00:00Z");
    let before = format!("{before}T00:00:00Z");
    let bind: &[&dyn rusqlite::ToSql] = match scope {
        Some(id) => &[&from, &before, id],
        None => &[&from, &before],
    };
    let window = usage_window(scope);
    let mut skills: Vec<SkillUsage> = snapshot
        .prepare_cached(&format!(
            "{window} SELECT skill,SUM(turn_count),
                CASE WHEN SUM(routed_turns)>0 THEN SUM(fallback_turns) END,{ROLLUP_USAGE}
             FROM window u GROUP BY skill ORDER BY skill"
        ))?
        .query_map(bind, |row| {
            Ok(SkillUsage {
                skill: row.get(0)?,
                turns: row.get(1)?,
                fallbacks: row.get(2)?,
                usage: read_usage(row, 3)?,
                cost_share: None,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut total_cost_usd = None;
    for cost in skills.iter().filter_map(|skill| skill.usage.cost_usd) {
        *total_cost_usd.get_or_insert(0.0) += cost;
    }
    if let Some(total) = total_cost_usd.filter(|&total| total > 0.0) {
        for skill in &mut skills {
            skill.cost_share = skill.usage.cost_usd.map(|cost| cost / total);
        }
    }

    // Only Work with turns enters the population. Only priced Work enters
    // the ranking and average, even when their cost is partial.
    let mut query = snapshot.prepare_cached(&format!(
        "{window}, work_totals(work_id,input,cached,output,cost) AS (
            SELECT u.work_id,{ROLLUP_USAGE} FROM window u
            CROSS JOIN tasks t ON t.id=u.work_id
            WHERE {kind}='task'
            GROUP BY u.work_id
        )
        SELECT work_id,input,cached,output,cost,COUNT(*) OVER (),COUNT(cost) OVER (),AVG(cost) OVER ()
        FROM work_totals ORDER BY cost DESC,work_id LIMIT 10",
        kind = work_kind_sql("t")
    ))?;
    let mut costs = query.query(bind)?;
    let mut report = UsageReport {
        skills,
        total_cost_usd,
        ..UsageReport::empty()
    };
    if let Some(first) = costs.next()? {
        report.work_count = first.get(5)?;
        report.priced_work_count = first.get(6)?;
        report.average_work_cost_usd = first.get(7)?;
        let mut next = Some(first);
        while let Some(row) = next {
            let usage = read_usage(row, 1)?;
            if usage.cost_usd.is_none() {
                break;
            }
            report.top_works.push(WorkUsage {
                work_id: row.get(0)?,
                usage,
            });
            next = costs.next()?;
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instrumentation::thread_opens;
    use crate::query_plans::{assert_no_empty_writes, growing_scans, statements};
    use crate::sqlite::plan_carriers::MachineNames;
    use loopflow_model::plan::{PlanField, PlanRecordKind, SyncScope};

    const REPO: &str = "/private/worktree/customer/repo";
    const CH: &str = plan_carriers::PERSONAL_CHANNEL;

    fn open(root: &Path, machine: &str) -> SqliteStore {
        crate::test_fixture::open(&root.join(machine).join("loopflow.db")).unwrap()
    }

    fn turn(store: &SqliteStore, id: &str, task: Option<&str>, cost: Option<f64>) {
        store
            .execute_history(
                "INSERT INTO turns(session_id,provider_thread,provider_turn,task_id,repository,
                               started_at,skill,provider,model,input_tokens,output_tokens,cost_usd)
             VALUES('fixture','native',?1,?2,?3,1796428800,'implement',?4,?5,12,4,?6)",
                params![
                    id,
                    task,
                    REPO,
                    if cost.is_some() { "claude" } else { "codex" },
                    cost.map(|_| "opus:4"),
                    cost
                ],
            )
            .unwrap();
    }

    #[test]
    fn session_usage_sums_reported_turns_and_is_null_without_history() {
        let root = tempfile::tempdir().unwrap();
        let store = open(root.path(), "laptop");
        let unreported = TokenUsage::UNREPORTED;
        assert_eq!(store.session_usage("fixture").unwrap(), unreported);
        // A turn that reported nothing stays out of the counts, never zero.
        store
            .execute_history(
                "INSERT INTO turns(session_id,provider_thread,provider_turn,started_at)
                 VALUES('fixture','native','silent',1796428800)",
                [],
            )
            .unwrap();
        assert_eq!(store.session_usage("fixture").unwrap(), unreported);
        turn(&store, "a", None, None);
        turn(&store, "b", None, Some(0.5));
        assert_eq!(
            store.session_usage("fixture").unwrap(),
            TokenUsage {
                input_tokens: Some(24),
                cached_input_tokens: None,
                output_tokens: Some(8),
                cost_usd: Some(0.5),
            }
        );
        assert_eq!(store.session_usage("other").unwrap(), unreported);
        let history = crate::history::history_path(&store.path().unwrap());
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", history.display()));
        }
        assert_eq!(store.session_usage("fixture").unwrap(), unreported);
        std::fs::write(&history, []).unwrap();
        assert_eq!(store.session_usage("fixture").unwrap(), unreported);
        assert_eq!(std::fs::metadata(history).unwrap().len(), 0);
    }

    fn days() -> (Date, Date) {
        let from = Date::from_calendar_date(2026, time::Month::December, 5).unwrap();
        (from, from.next_day().unwrap())
    }

    fn bootstrap(spoke: &SqliteStore, hub: &SqliteStore) {
        let hub_id = hub.saved_local_machine().unwrap().id;
        spoke
            .select_carrier(CH, &SyncScope::personal_root(), hub_id.as_str())
            .unwrap();
        let page = hub
            .plan_records_since(CH, &SyncScope::personal_root(), 0, usize::MAX)
            .unwrap();
        assert!(spoke
            .apply_replica_page(
                CH,
                &SyncScope::personal_root(),
                &page,
                &MachineNames::new(),
                hub_id.as_str(),
                None
            )
            .unwrap()
            .is_empty());
    }

    #[test]
    fn cached_history_follows_a_replaced_store_with_unchanged_turns() {
        let root = tempfile::tempdir().unwrap();
        let original = open(root.path(), "machine");
        let path = original.path().unwrap();
        crate::test_fixture::repository(&original, REPO);
        turn(&original, "first", None, Some(0.5));
        original.refresh_local_usage_rollups().unwrap();
        let work = WorkId::personal_root();
        let old_machine = original.work_spend(&work).unwrap().machines[0]
            .machine_id
            .clone();
        drop(original);

        let replacement = open(root.path(), "replacement");
        let repo = crate::test_fixture::repository(&replacement, REPO);
        let machine = replacement.saved_local_machine().unwrap().id;
        assert_ne!(machine, old_machine);
        let mut session = crate::test_fixture::conversation(None, None, None);
        session.repo = Some(REPO.into());
        let session = replacement.create_session_prepared(session, None).unwrap();
        let next = replacement.path().unwrap();
        drop(replacement);
        checkpoint(&path);
        std::fs::rename(next, &path).unwrap();

        let store = open(root.path(), "machine");
        store.refresh_local_usage_rollups().unwrap();
        let owner: String = store
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT work_id FROM usage_hourly_rollups WHERE machine_id=?1",
                [machine.as_str()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(owner, repo.as_str());
        assert_eq!(
            store.work_spend(&work).unwrap().machines[0].machine_id,
            machine
        );
        assert_eq!(store.session_usage("fixture").unwrap().cost_usd, Some(0.5));

        // Only the replacement can supply this transcript's owner.
        store.record_transcript_turn(
            &session.id,
            &"thread".into(),
            crate::sqlite::TranscriptTurn {
                id: "second",
                started_at: Some(100),
                observed_at: 101,
                usage: None,
                completion: None,
                final_message: None,
            },
        );
        assert_eq!(
            store.session_turns(&session.id).unwrap()[0]
                .repository
                .as_deref(),
            Some(REPO)
        );
    }

    fn checkpoint(path: &Path) {
        // Keep the cached handles alive, but leave no WAL frames to replay
        // against a different database at the same path.
        let busy: i64 = Connection::open(path)
            .unwrap()
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))
            .unwrap();
        assert_eq!(busy, 0);
    }

    #[test]
    fn cached_history_follows_a_replaced_history_file_then_stays_warm() {
        use std::fs;

        let root = tempfile::tempdir().unwrap();
        let store = open(root.path(), "machine");
        let path = crate::history::history_path(&store.path().unwrap());
        let work = WorkId::personal_root();
        turn(&store, "first", Some(work.as_str()), Some(0.5));
        checkpoint(&path);
        store.refresh_local_usage_rollups().unwrap();
        assert_eq!(store.session_usage("fixture").unwrap().cost_usd, Some(0.5));

        // Same generation, length and mtime. Only the inode tells the sync
        // worker it must publish again before the next turn arrives.
        let next = root.path().join("replacement.db");
        let meta = fs::metadata(&path).unwrap();
        fs::copy(&path, &next).unwrap();
        Connection::open(&next)
            .unwrap()
            .execute("UPDATE turns SET cost_usd=0.75", [])
            .unwrap();
        fs::File::open(&next)
            .unwrap()
            .set_modified(meta.modified().unwrap())
            .unwrap();
        assert_eq!(fs::metadata(&next).unwrap().len(), meta.len());
        fs::rename(next, &path).unwrap();

        let before = thread_opens();
        store.refresh_local_usage_rollups().unwrap();
        let published: f64 = store
            .conn
            .lock()
            .unwrap()
            .query_row("SELECT cost_usd FROM usage_hourly_rollups", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(published, 0.75);
        assert_eq!(store.session_usage("fixture").unwrap().cost_usd, Some(0.75));
        turn(&store, "second", Some(work.as_str()), Some(0.25));
        assert_eq!(store.work_cost(&work).unwrap(), Some(1.0));
        assert_eq!(thread_opens(), before + 3, "two readers and one writer");

        let opened = thread_opens();
        turn(&store, "third", Some(work.as_str()), Some(0.25));
        store.refresh_local_usage_rollups().unwrap();
        assert_eq!(store.session_usage("fixture").unwrap().cost_usd, Some(1.25));
        assert_eq!(thread_opens(), opened);
    }

    #[test]
    fn unchanged_history_skips_the_rollup_refresh_and_a_write_resumes_it() {
        let root = tempfile::tempdir().unwrap();
        let store = open(root.path(), "spoke");
        crate::test_fixture::repository(&store, REPO);
        turn(&store, "free", None, None);
        store.refresh_local_usage_rollups().unwrap();
        let opened = thread_opens();
        let rollups = |store: &SqliteStore| -> i64 {
            let conn = store.conn.lock().unwrap();
            conn.query_row(
                "SELECT COALESCE(SUM(turn_count),0) FROM usage_hourly_rollups",
                [],
                |row| row.get(0),
            )
            .unwrap()
        };
        assert_eq!(rollups(&store), 1);
        store
            .conn
            .lock()
            .unwrap()
            .execute("UPDATE usage_hourly_rollups SET turn_count = 7", [])
            .unwrap();
        store.refresh_local_usage_rollups().unwrap();
        assert_eq!(
            rollups(&store),
            7,
            "history did not move, so nothing is re-derived"
        );
        turn(&store, "again", None, None);
        store.refresh_local_usage_rollups().unwrap();
        assert_eq!(
            rollups(&store),
            2,
            "a history write re-derives every bucket"
        );
        assert_eq!(
            thread_opens(),
            opened,
            "refresh reuses its reader across writes"
        );
    }

    #[test]
    fn overlapping_refreshes_keep_new_counts_and_new_buckets_in_the_same_generation() {
        use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
        use std::sync::mpsc;

        let root = tempfile::tempdir().unwrap();
        let background = open(root.path(), "machine");
        let cursor = open(root.path(), "machine");
        turn(&background, "first", None, Some(0.5));

        // Pause after deriving the older snapshot, before reading stored buckets
        // or taking a SQLite write lock that would exclude the cursor.
        let (derived, paused) = mpsc::channel();
        let (resume, wait) = mpsc::channel::<()>();
        let mut once = Some(derived);
        background
            .conn
            .lock()
            .unwrap()
            .authorizer(Some(move |ctx: AuthContext<'_>| {
                if matches!(
                    ctx.action,
                    AuthAction::Read {
                        table_name: HOURLY,
                        ..
                    }
                ) {
                    if let Some(derived) = once.take() {
                        derived.send(()).unwrap();
                        let _ = wait.recv();
                    }
                }
                Authorization::Allow
            }))
            .unwrap();

        std::thread::scope(|scope| {
            scope.spawn(move || background.refresh_local_usage_rollups().unwrap());
            paused.recv().unwrap();
            turn(&cursor, "second", None, Some(0.25));
            turn(&cursor, "new agent", None, None);
            assert_eq!(
                cursor.session_usage("fixture").unwrap().input_tokens,
                Some(36)
            );

            // If the cursor can overtake the background scan, force that order.
            // Otherwise let the older publication finish before the cursor's.
            let can_overtake = cursor.history.rollups.try_lock().is_ok();
            let hold_background = can_overtake.then_some(resume);
            cursor.refresh_local_usage_rollups().unwrap();
            drop(hold_background);
        });
        let conn = cursor.conn.lock().unwrap();
        let mut query = conn
            .prepare("SELECT turn_count, cost_usd FROM usage_hourly_rollups ORDER BY cost_usd")
            .unwrap();
        let buckets = query
            .query_map([], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, Option<f64>>(1)?))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(buckets, [(1, None), (2, Some(0.75))]);
    }

    #[test]
    fn interactive_usage_reads_have_a_reader_independent_of_rollup_scans() {
        let root = tempfile::tempdir().unwrap();
        let store = open(root.path(), "machine");
        let foreground = open(root.path(), "machine");
        let work = WorkId::personal_root();
        turn(&store, "first", Some(work.as_str()), Some(0.5));
        store.refresh_local_usage_rollups().unwrap();
        let opened = thread_opens();
        assert_eq!(
            foreground.session_usage("fixture").unwrap().cost_usd,
            Some(0.5)
        );
        assert_eq!(
            thread_opens(),
            opened + 1,
            "session usage gets its own reader"
        );

        turn(&store, "second", Some(work.as_str()), Some(0.25));
        assert_eq!(store.work_cost(&work).unwrap(), Some(0.75));
        foreground.refresh_local_usage_rollups().unwrap();
        assert_eq!(
            thread_opens(),
            opened + 1,
            "both readers stay warm across stores"
        );
    }

    #[test]
    fn both_history_readers_stay_query_only_on_reuse_and_reopen() {
        let root = tempfile::tempdir().unwrap();
        let store = open(root.path(), "machine");
        let path = store.path().unwrap();
        let history = store.history.clone();
        drop(store);
        drop(crate::history::fixture_writer(&path));

        let check = || {
            let check_reader = |slot: &mut Option<crate::history::HistoryReader>| {
                let conn = crate::history::reader(slot, &path).unwrap();
                assert!(conn.is_readonly(rusqlite::MAIN_DB).unwrap());
                let error = conn.execute("CREATE TEMP TABLE probe(x)", []).unwrap_err();
                assert_eq!(error.sqlite_error_code(), Some(ErrorCode::ReadOnly));
            };
            check_reader(&mut history.rollups.lock().unwrap().reader);
            check_reader(&mut history.usage_reader.lock().unwrap());
        };
        check();
        let opened = thread_opens();
        check();
        assert_eq!(thread_opens(), opened);
        std::fs::remove_file(crate::history::history_path(&path)).unwrap();
        check();
        assert_eq!(thread_opens(), opened + 2);
    }

    #[test]
    fn cached_usage_readers_refuse_a_breaking_migration_without_reopening() {
        let root = tempfile::tempdir().unwrap();
        let store = open(root.path(), "machine");
        turn(&store, "before", None, Some(0.5));
        store.refresh_local_usage_rollups().unwrap();
        assert_eq!(store.session_usage("fixture").unwrap().cost_usd, Some(0.5));
        let opened = thread_opens();

        let writer = Connection::open(store.path().unwrap()).unwrap();
        let newer = crate::migration_runner::apply_newer_migration(
            &crate::test_fixture::observers(),
            &crate::test_fixture::build(),
            &writer,
            crate::test_fixture::BREAKING_REWRITE,
        )
        .unwrap();
        turn(&store, "after", None, Some(0.25));

        for error in [
            store.session_usage("fixture").unwrap_err(),
            store.refresh_local_usage_rollups().unwrap_err(),
        ] {
            let message = error.to_string();
            assert!(
                message.contains(&newer) && message.contains("lf install"),
                "{message}"
            );
        }
        assert_eq!(thread_opens(), opened);
    }

    #[test]
    fn hourly_corrections_survive_a_lost_receipt_and_reconcile_with_the_day() {
        let root = tempfile::tempdir().unwrap();
        let spoke = open(root.path(), "spoke");
        let hub = open(root.path(), "hub");
        let hub_id = hub.saved_local_machine().unwrap().id;
        let scope = SyncScope::personal_root();
        turn(&spoke, "first", None, None);
        turn(&spoke, "second", None, None);
        spoke
            .execute_history(
                "UPDATE turns SET started_at=started_at+3600, input_tokens=NULL, output_tokens=NULL
             WHERE provider_turn='second'",
                [],
            )
            .unwrap();
        spoke.refresh_local_usage_rollups().unwrap();
        bootstrap(&spoke, &hub);
        let stage = || {
            spoke
                .stage_plan_upload(CH, &scope, hub_id.as_str(), None, 4096)
                .unwrap()
                .unwrap()
                .0
        };
        let original = stage();
        assert_eq!(original.records.len(), 2);
        assert!(!serde_json::to_string(&original).unwrap().contains(REPO));
        let receive = |page| {
            hub.receive_plan_upload(CH, page, &MachineNames::new(), None)
                .unwrap()
        };
        assert!(receive(&original).is_empty());
        spoke
            .execute_history(
                "UPDATE turns SET input_tokens=37 WHERE provider_turn='first'",
                [],
            )
            .unwrap();
        spoke.refresh_local_usage_rollups().unwrap();
        let replay = stage();
        assert_eq!(replay, original);
        let receipt = receive(&replay);
        spoke
            .acknowledge_plan_upload(CH, &scope, hub_id.as_str(), replay.sender_seq, &receipt)
            .unwrap();
        let corrected = stage();
        assert_eq!(corrected.records.len(), 1);
        assert!(receive(&corrected).is_empty());
        for store in [&spoke, &hub] {
            let midnight = 1796428800;
            let usage = repository_usage_series(
                &store.path().unwrap(),
                UnixSeconds(midnight + HOUR_SECONDS),
            )
            .unwrap();
            let series = &usage.unattributed;
            let hours = &series.hours_24.buckets;
            assert_eq!(hours[22].start, UnixSeconds(midnight));
            assert_eq!(hours[22].totals.uncached_input_tokens, Some(37));
            assert_eq!(hours[23].totals.turns, 1);
            assert_eq!(hours[23].totals.uncached_input_tokens, None);
            let day = &series.days_30.totals;
            assert_eq!(day.turns, 2);
            assert_eq!(day.metered_turns, 1);
            assert_eq!(day.cost_usd, None);
            assert_eq!(&series.hours_24.totals, day);
        }
    }

    #[test]
    fn usage_rollups_correct_a_frozen_page_and_never_offer_local_paths() {
        let root = tempfile::tempdir().unwrap();
        let spoke = open(root.path(), "spoke");
        let hub = open(root.path(), "hub");
        let repo = crate::test_fixture::repository(&spoke, REPO);
        let hub_id = hub.saved_local_machine().unwrap().id;
        turn(&spoke, "free", None, None);
        turn(&spoke, "paid", None, Some(1.0));
        spoke.refresh_local_usage_rollups().unwrap();
        assert_no_empty_writes(&spoke, || spoke.refresh_local_usage_rollups().unwrap());
        bootstrap(&spoke, &hub);
        let (original, next) = spoke
            .stage_plan_upload(CH, &SyncScope::personal_root(), hub_id.as_str(), None, 1)
            .unwrap()
            .unwrap();
        assert!(next.is_some(), "multiple buckets must obey the byte budget");
        let [record] = original.records.as_slice() else {
            panic!("one bucket on the tiny page")
        };
        let key = RollupKey::parse(&record.id).unwrap();
        assert_eq!(key.work, repo.as_str());
        assert!(!serde_json::to_string(&original).unwrap().contains(REPO));
        let [PlanField::UsageHourlyRollup(state)] = record.fields.as_slice() else {
            panic!("expected usage")
        };
        assert_eq!(state.turn_count, 1);
        assert_eq!(state.metered_turns, 1);
        assert!(hub
            .receive_plan_upload(CH, &original, &MachineNames::new(), None)
            .unwrap()
            .is_empty());

        // While the receipt is lost, the provider corrects the same bucket.
        spoke
            .execute_history(
                "UPDATE turns SET input_tokens=24 WHERE provider=?1",
                [if key.agent == "codex" {
                    "codex"
                } else {
                    "claude"
                }],
            )
            .unwrap();
        spoke.refresh_local_usage_rollups().unwrap();
        let (replay, _) = spoke
            .stage_plan_upload(CH, &SyncScope::personal_root(), hub_id.as_str(), None, 1)
            .unwrap()
            .unwrap();
        assert_eq!(replay, original);
        let receipt = hub
            .receive_plan_upload(CH, &replay, &MachineNames::new(), None)
            .unwrap();
        spoke
            .acknowledge_plan_upload(
                CH,
                &replay.scope,
                hub_id.as_str(),
                replay.sender_seq,
                &receipt,
            )
            .unwrap();
        let (corrected, _) = spoke
            .stage_plan_upload(CH, &SyncScope::personal_root(), hub_id.as_str(), None, 4096)
            .unwrap()
            .unwrap();
        assert!(hub
            .receive_plan_upload(CH, &corrected, &MachineNames::new(), None)
            .unwrap()
            .is_empty());
        let (from, before) = days();
        let matrix = usage_report(&hub.path().unwrap(), None, from, before).unwrap();
        assert_eq!(matrix.skills[0].turns, 2);
        assert_eq!(matrix.skills[0].usage.input_tokens, Some(36));
        assert_eq!(matrix.skills[0].usage.output_tokens, Some(8));
        assert_eq!(matrix.skills[0].fallbacks, None);
        assert_eq!(matrix.total_cost_usd, Some(1.0));

        // If the date changes, the old key must disappear from analytical reads
        // on Machines that already hold it, not just from the originating store.
        spoke
            .acknowledge_plan_upload(
                CH,
                &corrected.scope,
                hub_id.as_str(),
                corrected.sender_seq,
                &[],
            )
            .unwrap();
        spoke
            .execute_history(
                "UPDATE turns SET started_at=started_at+86400 WHERE provider='claude'",
                [],
            )
            .unwrap();
        spoke.refresh_local_usage_rollups().unwrap();
        let (moved, _) = spoke
            .stage_plan_upload(CH, &SyncScope::personal_root(), hub_id.as_str(), None, 4096)
            .unwrap()
            .unwrap();
        assert_eq!(moved.records.len(), 2);
        assert!(hub
            .receive_plan_upload(CH, &moved, &MachineNames::new(), None)
            .unwrap()
            .is_empty());
        let report = usage_report(&hub.path().unwrap(), None, from, before).unwrap();
        assert_eq!(report.skills[0].turns, 1);
        assert_eq!(report.total_cost_usd, None);
    }

    #[test]
    fn usage_rollups_report_synced_routing_without_opening_history() {
        let root = tempfile::tempdir().unwrap();
        let spoke = open(root.path(), "spoke");
        let hub = open(root.path(), "hub");
        let spoke_path = spoke.path().unwrap();
        let hub_path = hub.path().unwrap();
        let repo = crate::test_fixture::repository(&spoke, REPO);
        let scope = WorkId::parse(repo.as_str()).unwrap();
        let (from, before) = days();

        // A v4 copy with a turn but no route columns. The first reader is
        // refresh, not a writer: it still measures spend from the old file.
        let old = crate::history::fixture_writer(&spoke_path);
        old.execute_batch(
            "ALTER TABLE turns DROP COLUMN fallback_reason;
             ALTER TABLE turns DROP COLUMN routed_agent;
             PRAGMA user_version=4;",
        )
        .unwrap();
        old.execute(
            "INSERT INTO turns(session_id,provider_thread,provider_turn,repository,started_at,skill,cost_usd)
             VALUES('fixture','native','old',?1,1796428800,'old-skill',1.5)",
            [REPO],
        ).unwrap();
        drop(old);
        spoke.refresh_local_usage_rollups().unwrap();
        let old_report = usage_report(&spoke_path, Some(&scope), from, before).unwrap();
        assert_eq!(old_report.skills[0].fallbacks, None);
        assert_eq!(old_report.total_cost_usd, Some(1.5));

        turn(&spoke, "moved", None, None);
        turn(&spoke, "direct", None, Some(0.5));
        spoke
            .execute_history(
                "UPDATE turns SET routed_agent=provider,cached_input_tokens=7,cache_write_tokens=3,
                fallback_reason=CASE provider_turn WHEN 'moved' THEN 'provider_usage_limit' END,
                skill=CASE provider_turn WHEN 'direct' THEN 'review' ELSE skill END
             WHERE provider_turn IN ('moved','direct')",
                [],
            )
            .unwrap();
        spoke.refresh_local_usage_rollups().unwrap();
        bootstrap(&spoke, &hub);
        let hub_id = hub.saved_local_machine().unwrap().id;
        let (upload, _) = spoke
            .stage_plan_upload(CH, &SyncScope::personal_root(), hub_id.as_str(), None, 4096)
            .unwrap()
            .unwrap();
        assert!(hub
            .receive_plan_upload(CH, &upload, &MachineNames::new(), None)
            .unwrap()
            .is_empty());

        let history = crate::history::history_path(&hub_path);
        assert!(!history.exists());
        let report = usage_report(&hub_path, None, from, before).unwrap();
        let [moved, unknown, direct] = report.skills.as_slice() else {
            panic!("three distinct skill populations: {report:?}");
        };
        assert_eq!(
            (
                moved.turns,
                moved.fallbacks,
                moved.usage.cost_usd,
                moved.cost_share
            ),
            (1, Some(1), None, None)
        );
        assert_eq!(
            (
                unknown.fallbacks,
                unknown.usage.cost_usd,
                unknown.cost_share
            ),
            (None, Some(1.5), Some(0.75))
        );
        assert_eq!(
            (direct.fallbacks, direct.usage.cost_usd, direct.cost_share),
            (Some(0), Some(0.5), Some(0.25))
        );
        assert_eq!(moved.usage.input_tokens, Some(22));
        assert_eq!(moved.usage.cached_input_tokens, Some(7));
        assert_eq!(moved.usage.output_tokens, Some(4));
        assert_eq!(report.total_cost_usd, Some(2.0));
        assert_eq!(
            report,
            usage_report(&spoke_path, Some(&scope), from, before).unwrap()
        );
        assert_eq!(
            usage_report(&hub_path, None, before, before.next_day().unwrap()).unwrap(),
            UsageReport::empty()
        );
        assert!(!history.exists());
    }

    #[test]
    fn usage_rollups_preserve_origin_authority_across_bootstrap_and_hub_changes() {
        let root = tempfile::tempdir().unwrap();
        let spoke = open(root.path(), "spoke");
        let previous_hub = open(root.path(), "previous");
        let new_hub = open(root.path(), "new");
        let old_id = previous_hub.saved_local_machine().unwrap().id;
        let new_id = new_hub.saved_local_machine().unwrap().id;
        let work = WorkId::personal_root();
        turn(&spoke, "paid", Some(work.as_str()), Some(1.0));
        spoke.refresh_local_usage_rollups().unwrap();
        bootstrap(&spoke, &previous_hub);
        let (mut upload, _) = spoke
            .stage_plan_upload(CH, &SyncScope::personal_root(), old_id.as_str(), None, 4096)
            .unwrap()
            .unwrap();
        let sender = upload.sender_machine.clone();
        upload.sender_machine = MachineId::new();
        assert_eq!(
            new_hub
                .receive_plan_upload(CH, &upload, &MachineNames::new(), None)
                .unwrap()
                .len(),
            1
        );
        upload.sender_machine = sender;
        assert!(new_hub
            .receive_plan_upload(CH, &upload, &MachineNames::new(), None)
            .unwrap()
            .is_empty());
        let repository = crate::test_fixture::repository(&new_hub, REPO);
        upload.scope = SyncScope::repository(repository);
        assert_eq!(
            new_hub
                .receive_plan_upload(REPO, &upload, &MachineNames::new(), None)
                .unwrap()
                .len(),
            1
        );

        turn(&new_hub, "free", Some(work.as_str()), None);
        new_hub.refresh_local_usage_rollups().unwrap();
        spoke
            .execute_history("UPDATE turns SET cost_usd=2.0", [])
            .unwrap();
        spoke.refresh_local_usage_rollups().unwrap();
        bootstrap(&spoke, &new_hub);
        let (offered, _) = spoke
            .stage_plan_upload(CH, &SyncScope::personal_root(), new_id.as_str(), None, 4096)
            .unwrap()
            .unwrap();
        let [row] = offered.records.as_slice() else {
            panic!("one local hour")
        };
        assert_eq!(row.kind, PlanRecordKind::UsageHourlyRollup);
        assert_eq!(
            RollupKey::parse(&row.id).unwrap().machine,
            upload.sender_machine
        );
        let [PlanField::UsageHourlyRollup(state)] = row.fields.as_slice() else {
            panic!("expected usage")
        };
        assert_eq!(state.cost_usd, Some(2.0));

        // A new Hub must not get the previous one’s buckets from its spoke.
        let next = open(root.path(), "next");
        bootstrap(&spoke, &next);
        let id = next.saved_local_machine().unwrap().id;
        let (offered, _) = spoke
            .stage_plan_upload(CH, &SyncScope::personal_root(), id.as_str(), None, 4096)
            .unwrap()
            .unwrap();
        assert_eq!(offered.records.len(), 1);
    }

    #[test]
    fn usage_rollups_keep_last_reading_when_history_cannot_be_read() {
        let root = tempfile::tempdir().unwrap();
        let store = open(root.path(), "machine");
        let repo = crate::test_fixture::repository(&store, REPO);
        let path = store.path().unwrap();
        let history_path = crate::history::history_path(&path);
        // Switch to rollback mode before the first shared reader attaches.
        drop(store);
        let mut history = crate::history::fixture_writer(&path);
        history
            .execute_batch("PRAGMA journal_mode=DELETE;")
            .unwrap();
        let store = open(root.path(), "machine");
        history
            .execute(
                "INSERT INTO turns(session_id,provider_thread,provider_turn,repository,started_at,cost_usd)
                 VALUES('fixture','native','paid',?1,1796428800,1.0)",
                [REPO],
            )
            .unwrap();
        store.refresh_local_usage_rollups().unwrap();
        let sequence = store.plan_change_sequence().unwrap();
        // Move the stamp so the refresh attempts a read under the lock.
        history
            .execute("UPDATE turns SET cost_usd=2.0", [])
            .unwrap();
        let held = history
            .transaction_with_behavior(TransactionBehavior::Exclusive)
            .unwrap();
        assert_no_empty_writes(&store, || store.refresh_local_usage_rollups().unwrap());
        let (from, before) = days();
        assert_eq!(
            usage_report(&path, None, from, before)
                .unwrap()
                .total_cost_usd,
            Some(1.0)
        );
        let detail = SqliteStore::open_work_reader(&path, || unreachable!())
            .unwrap()
            .unwrap()
            .work_detail(Some(REPO), None, repo.as_str())
            .unwrap()
            .unwrap();
        let [spend] = detail.spend.machines.as_slice() else {
            panic!("expected only the saved local rollup");
        };
        assert_eq!(spend.usage.cost_usd, Some(1.0));
        assert!(spend.synced_at.is_some());
        held.rollback().unwrap();
        drop(history);
        std::fs::remove_file(history_path).unwrap();
        assert_no_empty_writes(&store, || store.refresh_local_usage_rollups().unwrap());
        let opened = thread_opens();
        for _ in 0..3 {
            store.refresh_local_usage_rollups().unwrap();
        }
        assert_eq!(thread_opens(), opened, "history is still missing");
        assert_eq!(store.plan_change_sequence().unwrap(), sequence);
    }

    #[test]
    fn usage_rollups_recreated_history_preserves_uncovered_buckets_on_spoke_and_hub() {
        for (offset, first_day_cost, combined_cost) in [
            (0, 2.5, 2.5),
            (HOUR_SECONDS, 3.5, 3.5),
            (DAY_SECONDS, 3.0, 3.5),
        ] {
            let root = tempfile::tempdir().unwrap();
            let spoke = open(root.path(), "spoke");
            let hub = open(root.path(), "hub");
            let hub_id = hub.saved_local_machine().unwrap().id;
            let scope = SyncScope::personal_root();
            let work = WorkId::personal_root();
            let path = spoke.path().unwrap();
            let history = crate::history::history_path(&path);
            let day = 1796428800;
            let seed = |conn: &Connection, turn: &str, skill: &str, started_at: i64, cost: f64| {
                conn.execute(
                    "INSERT INTO turns(session_id,provider_thread,provider_turn,task_id,started_at,
                                       skill,provider,input_tokens,cost_usd)
                     VALUES('fixture','native',?1,?2,?3,?4,'claude',12,?5)",
                    params![turn, work, started_at, skill, cost],
                )
                .unwrap();
            };
            let sync = |spoke: &SqliteStore| {
                let (page, _) = spoke
                    .stage_plan_upload(CH, &scope, hub_id.as_str(), None, 4096)
                    .unwrap()
                    .unwrap();
                let receipt = hub
                    .receive_plan_upload(CH, &page, &MachineNames::new(), None)
                    .unwrap();
                assert!(receipt.is_empty());
                spoke
                    .acknowledge_plan_upload(CH, &scope, hub_id.as_str(), page.sender_seq, &receipt)
                    .unwrap();
                page.records.len()
            };
            let history_conn = crate::history::fixture_writer(&path);
            seed(&history_conn, "old", "implement", day, 1.0);
            seed(&history_conn, "prior", "review", day, 2.0);
            drop(history_conn);
            spoke.refresh_local_usage_rollups().unwrap();
            bootstrap(&spoke, &hub);
            assert_eq!(sync(&spoke), 2);
            assert_eq!(spoke.work_cost(&work).unwrap(), Some(3.0));

            drop(spoke);
            std::fs::remove_file(history).unwrap();
            let spoke = open(root.path(), "spoke");
            let history_conn = crate::history::fixture_writer(&path);
            let sequence = spoke.plan_change_sequence().unwrap();
            let opened = thread_opens();
            assert_no_empty_writes(&spoke, || spoke.refresh_local_usage_rollups().unwrap());
            assert_eq!(
                thread_opens(),
                opened + 1,
                "reopen for the new history file"
            );
            assert_eq!(spoke.plan_change_sequence().unwrap(), sequence);
            assert_eq!(spoke.work_cost(&work).unwrap(), Some(3.0));

            seed(&history_conn, "new", "implement", day + offset, 0.5);
            drop(history_conn);
            assert_eq!(spoke.work_cost(&work).unwrap(), Some(combined_cost));
            spoke.refresh_local_usage_rollups().unwrap();
            assert_eq!(thread_opens(), opened + 2, "one replacement reader per job");
            assert_eq!(sync(&spoke), 1, "no retraction for uncovered keys");
            assert_eq!(spoke.work_cost(&work).unwrap(), Some(combined_cost));
            let (from, before) = days();
            let hub_path = hub.path().unwrap();
            let report = |end| {
                usage_report(&hub_path, None, from, end)
                    .unwrap()
                    .total_cost_usd
            };
            assert_eq!(report(before), Some(first_day_cost));
            assert_eq!(report(before.next_day().unwrap()), Some(combined_cost));
            drop(spoke);
            let peer = open(root.path(), "peer");
            bootstrap(&peer, &hub);
            assert_eq!(peer.work_cost(&work).unwrap(), Some(combined_cost));
        }
    }

    #[test]
    fn usage_rollups_stamps_unchanged_legacy_buckets_before_retracting_a_date_move() {
        let root = tempfile::tempdir().unwrap();
        let store = open(root.path(), "machine");
        let path = store.path().unwrap();
        let work = WorkId::personal_root();
        let history = crate::history::fixture_writer(&path);
        history
            .execute(
                "INSERT INTO turns(session_id,provider_thread,provider_turn,task_id,started_at,cost_usd)
                 VALUES('fixture','native','moved',?1,1796428800,1.0)",
                [&work],
            )
            .unwrap();
        store.refresh_local_usage_rollups().unwrap();
        history
            .execute_batch("DROP TABLE history_meta; PRAGMA user_version=5;")
            .unwrap();
        {
            let conn = store.conn.lock().unwrap();
            conn.execute(
                "UPDATE usage_hourly_rollups SET history_generation=NULL",
                [],
            )
            .unwrap();
        }
        let sequence = store.plan_change_sequence().unwrap();
        store.refresh_local_usage_rollups().unwrap();
        assert_eq!(store.plan_change_sequence().unwrap(), sequence);
        let generation: String = history
            .query_row("SELECT generation FROM history_meta", [], |row| row.get(0))
            .unwrap();
        let stamp: String = store
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT history_generation FROM usage_hourly_rollups",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(stamp, generation);
        assert!(stamp.starts_with("hist_"));
        assert_no_empty_writes(&store, || store.refresh_local_usage_rollups().unwrap());
        history
            .execute("UPDATE turns SET started_at=started_at+86400", [])
            .unwrap();
        store.refresh_local_usage_rollups().unwrap();
        let (from, before) = days();
        assert_eq!(
            usage_report(&path, None, from, before).unwrap(),
            UsageReport::empty()
        );
        assert_eq!(
            usage_report(&path, None, before, before.next_day().unwrap())
                .unwrap()
                .total_cost_usd,
            Some(1.0)
        );
    }

    #[test]
    fn repository_usage_reconciles_utc_windows_and_machine_status() {
        let (_dir, store, task) = crate::test_fixture::store_with_task();
        let repository = crate::test_fixture::repository(&store, "/repo");
        let idle = crate::test_fixture::repository(&store, "/idle");
        let local = store.saved_local_machine().unwrap().id;
        let silent = MachineId::new();
        store.register_machine(&silent).unwrap();
        let midnight = 1796428800;
        // Both sides of each half-open window. The turn at -163h is on
        // the first day of the week, but before its first six-hour bucket.
        for hour in [-720, -696, -163, -162, -24, -23, 0, 1, 6, 24] {
            store
                .execute_history(
                    "INSERT INTO turns(session_id,provider_thread,provider_turn,task_id,started_at,
                  input_tokens,cached_input_tokens,cache_write_tokens,output_tokens,cost_usd)
                 VALUES('fixture','native',?1,?2,?3,10,4,2,3,0.25)",
                    params![
                        hour.to_string(),
                        task.as_str(),
                        midnight + hour * HOUR_SECONDS
                    ],
                )
                .unwrap();
        }
        store
            .execute_history(
                "INSERT INTO turns(session_id,provider_thread,provider_turn,started_at,repository)
             VALUES('fixture','native','unbound',?1,NULL),('fixture','native','root',?1,'/repo')",
                [midnight],
            )
            .unwrap();
        store.refresh_local_usage_rollups().unwrap();
        {
            let conn = store.conn.lock().unwrap();
            conn.execute("INSERT INTO plan_carriers(repo,carrier,peer,error) VALUES('personal','hub','peer','offline')", []).unwrap();
        }
        let path = store.path().unwrap();
        let opens = thread_opens();
        let report = repository_usage_series(&path, UnixSeconds(midnight + 1)).unwrap();
        assert_eq!(thread_opens(), opens + 1, "only the plan database");
        assert_eq!(report.sync_error.as_deref(), Some("offline"));
        let machine = |id: &MachineId| {
            report
                .machines
                .iter()
                .find(|m| &m.machine_id == id)
                .unwrap()
        };
        assert_eq!(machine(&local).status, UsageMachineStatus::Complete);
        assert_eq!(machine(&silent).status, UsageMachineStatus::NeverReported);
        assert_eq!(machine(&silent).hourly_synced_at, None);
        let empty = report
            .repositories
            .iter()
            .find(|r| r.repository_id == idle)
            .unwrap();
        assert_eq!(empty.last_activity_at, None);
        assert_eq!(empty.series.days_30.totals.turns, 0);
        let repo = report
            .repositories
            .iter()
            .find(|r| r.repository_id == repository)
            .unwrap();
        assert_eq!(
            repo.last_activity_at,
            Some(UnixSeconds(midnight + 6 * HOUR_SECONDS))
        );
        for (scale, count, width, turns) in [
            (&repo.series.hours_24, 24, 1, 3),
            (&repo.series.days_7, 28, 6, 6),
            (&repo.series.days_30, 30, 24, 9),
        ] {
            assert_eq!(scale.buckets.len(), count);
            assert_eq!(scale.bucket_seconds, width * 3600);
            assert_eq!(scale.buckets[0].totals.turns, 1);
            assert_eq!(scale.buckets[count - 1].start, UnixSeconds(midnight));
            assert_eq!(scale.totals.turns, turns);
            assert_eq!(scale.totals.metered_turns, turns - 1);
            assert_eq!(scale.totals.priced_turns, turns - 1);
            assert_eq!(scale.totals.cached_input_tokens, Some(4 * (turns - 1)));
            assert_eq!(scale.totals.uncached_input_tokens, Some(12 * (turns - 1)));
            assert_eq!(scale.totals.output_tokens, Some(3 * (turns - 1)));
            assert_eq!(scale.totals.cost_usd, Some(0.25 * (turns - 1) as f64));
        }
        assert_eq!(report.unattributed.days_30.totals.turns, 1);
        let unbound = &report.unattributed.hours_24.buckets[23].totals;
        assert_eq!(unbound.turns, 1);
        assert_eq!(unbound.cost_usd, None);
        assert_eq!(unbound.uncached_input_tokens, None);
        let later =
            repository_usage_series(&path, UnixSeconds(midnight + 40 * DAY_SECONDS)).unwrap();
        let old = later
            .machines
            .iter()
            .find(|m| m.machine_id == local)
            .unwrap();
        assert_eq!(old.status, UsageMachineStatus::Complete);
        assert!(later
            .repositories
            .iter()
            .all(|r| r.last_activity_at.is_none()));
    }

    #[test]
    fn usage_rollups_query_plans_seek_the_day_range_or_work_subtree() {
        let root = tempfile::tempdir().unwrap();
        let store = open(root.path(), "machine");
        let repo = crate::test_fixture::repository(&store, REPO);
        turn(&store, "turn", None, Some(1.0));
        let mut reads = statements(&store, || store.refresh_local_usage_rollups().unwrap());
        let (from, before) = days();
        reads.extend(statements(&store, || {
            let mut conn = store.conn.lock().unwrap();
            let snapshot = conn.savepoint().unwrap();
            repository_usage_in(Some(&snapshot), UnixSeconds(1796428800)).unwrap();
            drop(snapshot);
            let scope = WorkId::parse(repo.as_str()).unwrap();
            for scope in [None, Some(&scope)] {
                let report = usage_report_in(&mut conn, scope, from, before).unwrap();
                assert_eq!(report.skills.len(), 1);
                assert!(report.top_works.is_empty());
                assert_eq!(report.average_work_cost_usd, None);
            }
        }));
        reads.push(machine_spend_sql());
        reads.push(live_spend_sql());
        reads.push(preserved_spend_sql());
        let id = repo.as_str();
        let work = SqliteStore::open_work_reader(&store.path().unwrap(), || unreachable!())
            .unwrap()
            .unwrap()
            .work_detail(Some(REPO), None, id)
            .unwrap()
            .unwrap();
        assert_eq!(work.work.id.as_str(), id);
        let scans = growing_scans(&store, &reads);
        assert!(scans.is_empty(), "{}", scans.join("\n"));
    }
}
