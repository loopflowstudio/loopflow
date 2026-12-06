//! Replicate daily spend, never raw turns. Only the originating Machine
//! derives its buckets, outside history's turn write and the planning lock.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use loopflow_model::contract::{MachineSpend, Remote, SpendCompleteness, Usage, WorkSpend};
use loopflow_model::durable::MachineId;
use loopflow_model::id::WorkId;
use loopflow_model::plan::{portable_usage_dimension, RollupKey, UsageRollupState};
use rusqlite::{params, Connection, ErrorCode, OptionalExtension, Row, TransactionBehavior};
use time::Date;

use super::plan_carriers;
use super::planning_write::WriteOrigin;
use super::SqliteStore;
use crate::work::ancestry::spend_subtree;
use crate::{StoreError, StoreResult};

pub(super) const TABLE: &str = "usage_daily_rollups";

const COUNTS: &str = "turn_count,priced_turns,metered_turns,input_tokens,cached_input_tokens,
    cache_write_tokens,output_tokens,reasoning_tokens,cost_usd";
const BY_KEY: &str = "machine_id=?1 AND day=?2 AND work_id=?3 AND skill=?4 AND agent=?5";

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
    })
}

pub(super) fn read(conn: &Connection, key: &RollupKey) -> StoreResult<UsageRollupState> {
    conn.prepare_cached(&format!(
        "SELECT {COUNTS} FROM usage_daily_rollups WHERE {BY_KEY}"
    ))?
    .query_row(key.parts(), |row| read_state(row, 0))
    .optional()?
    .ok_or(StoreError::NotFound)
}

pub(super) fn save(
    conn: &Connection,
    key: &RollupKey,
    state: &UsageRollupState,
    origin: WriteOrigin,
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
    let [machine, day, work, skill, agent] = key.parts();
    let changed = conn
        .prepare_cached(&format!(
        "INSERT INTO usage_daily_rollups(machine_id,day,work_id,skill,agent,{COUNTS},updated_at)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,unixepoch())
         ON CONFLICT(machine_id,day,work_id,skill,agent) DO UPDATE SET
            ({COUNTS},updated_at)=(?6,?7,?8,?9,?10,?11,?12,?13,?14,unixepoch())
         WHERE ({COUNTS}) IS NOT (?6,?7,?8,?9,?10,?11,?12,?13,?14)"
    ))?
        .execute(params![
            machine,
            day,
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
            state.cost_usd
        ])?;
    if changed != 0 {
        // Always mark the field, even on creation. A receipt for a frozen
        // value must not clear a correction made while that value was in flight.
        plan_carriers::record_change(
            conn,
            TABLE,
            &key.record_id()?,
            &["usage_rollup"],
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
    COALESCE(SUM(t.reasoning_tokens),0),SUM(t.cost_usd)";

fn derive(
    conn: &Connection,
    machine: &MachineId,
) -> StoreResult<HashMap<RollupKey, UsageRollupState>> {
    let mut query = conn.prepare(&format!(
        "SELECT date(t.started_at,'unixepoch') AS day,
                COALESCE(t.task_id,t.wave_id,r.id,'') AS work,
                COALESCE(t.skill,'') AS skill_name,
                CASE WHEN NULLIF(t.provider,'') IS NULL THEN ''
                     WHEN NULLIF(t.model,'') IS NULL THEN t.provider
                     ELSE t.provider||':'||t.model END AS agent,
                {HISTORY_COUNTS}
         FROM history.turns t LEFT JOIN repository_plans r
             ON t.task_id IS NULL AND t.wave_id IS NULL AND r.repo=t.repository AND r.selected=1
         WHERE t.started_at IS NOT NULL AND day IS NOT NULL
         GROUP BY day,work,skill_name,agent"
    ))?;
    let rows = query.query_map([], |row| {
        Ok((
            RollupKey {
                machine: machine.clone(),
                day: row.get(0)?,
                work: row.get(1)?,
                skill: row.get(2)?,
                agent: row.get(3)?,
            },
            read_state(row, 4)?,
        ))
    })?;
    let mut result = HashMap::new();
    for row in rows {
        let (mut key, state) = row?;
        // Old or unbound history may have a nonportable label. Count those
        // turns under unknown rather than serializing a path as a dimension.
        key.work = WorkId::parse(&key.work).map_or_else(|_| String::new(), |id| id.to_string());
        if !portable_usage_dimension(&key.skill) {
            key.skill.clear();
        }
        if !portable_usage_dimension(&key.agent) {
            key.agent.clear();
        }
        key.validate()
            .map_err(|error| StoreError::InvalidData(error.to_string()))?;
        add(result.entry(key).or_default(), &state);
    }
    Ok(result)
}

fn add(total: &mut UsageRollupState, state: &UsageRollupState) {
    total.turn_count += state.turn_count;
    total.priced_turns += state.priced_turns;
    total.metered_turns += state.metered_turns;
    total.input_tokens += state.input_tokens;
    total.cached_input_tokens += state.cached_input_tokens;
    total.cache_write_tokens += state.cache_write_tokens;
    total.output_tokens += state.output_tokens;
    total.reasoning_tokens += state.reasoning_tokens;
    if let Some(cost) = state.cost_usd {
        *total.cost_usd.get_or_insert(0.0) += cost;
    }
}

fn optional_history<T>(
    conn: &Connection,
    path: &Path,
    read: impl FnOnce() -> StoreResult<T>,
) -> StoreResult<Option<T>> {
    // A history lock must not delay a planning read or exchange.
    conn.busy_timeout(Duration::ZERO)?;
    let result = crate::history::attach_existing(conn, path).and_then(|()| read());
    match result {
        Ok(value) => Ok(Some(value)),
        Err(StoreError::Sqlite(rusqlite::Error::SqliteFailure(error, _)))
            if matches!(
                error.code,
                ErrorCode::CannotOpen | ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked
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
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let machine = super::durable::map_local_machine(&conn)?.id;
        let mut source = super::open_unmigrated(&path)?;
        let snapshot = source.savepoint()?;
        let Some(mut current) = optional_history(&snapshot, &path, || derive(&snapshot, &machine))?
        else {
            return Ok(());
        };
        snapshot.commit()?;
        drop(source);
        let mut changed = Vec::new();
        {
            let mut query = conn.prepare_cached(&format!(
                "SELECT day,work_id,skill,agent,{COUNTS} FROM usage_daily_rollups WHERE machine_id=?1"
            ))?;
            let mut stored = query.query([machine.as_str()])?;
            while let Some(row) = stored.next()? {
                let key = RollupKey {
                    machine: machine.clone(),
                    day: row.get(0)?,
                    work: row.get(1)?,
                    skill: row.get(2)?,
                    agent: row.get(3)?,
                };
                let next = current.remove(&key).unwrap_or_default();
                if next != read_state(row, 4)? {
                    changed.push((key, next));
                }
            }
        }
        if changed.is_empty() && current.is_empty() {
            return Ok(());
        }
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for (key, state) in changed.into_iter().chain(current) {
            save(&tx, &key, &state, WriteOrigin::Local)?;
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

pub(super) fn live_spend_sql() -> String {
    format!(
        "{}, owners(id) AS (
             SELECT id FROM subtree
             UNION ALL
             SELECT r.repo FROM subtree b
             CROSS JOIN repository_plans r ON r.id=b.repository AND r.selected=1
             WHERE b.id=b.repository
         )
         SELECT COUNT(*),COUNT(cost_usd),SUM(input_tokens),SUM(output_tokens),SUM(cost_usd)
         FROM history.turns WHERE COALESCE(task_id,wave_id,repository) IN (SELECT +id FROM owners)",
        spend_subtree("?1")
    )
}

fn optional_tokens(row: &Row<'_>, i: usize) -> rusqlite::Result<Option<u64>> {
    row.get::<_, Option<i64>>(i)?
        .map(|count| {
            u64::try_from(count).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(i, count))
        })
        .transpose()
}

fn machine_spend(row: &Row<'_>, i: usize, machine_id: MachineId) -> rusqlite::Result<MachineSpend> {
    Ok(MachineSpend {
        machine_id,
        completeness: completeness(row.get(i)?, row.get(i + 1)?),
        input_tokens: optional_tokens(row, i + 2)?,
        output_tokens: optional_tokens(row, i + 3)?,
        cost_usd: row.get(i + 4)?,
    })
}

fn machine_spend_sql() -> String {
    format!(
        "{} SELECT u.machine_id,SUM(u.turn_count),SUM(u.priced_turns),
                  CASE WHEN SUM(u.metered_turns)>0 THEN SUM(u.input_tokens) END,
                  CASE WHEN SUM(u.metered_turns)>0 THEN SUM(u.output_tokens) END,
                  SUM(u.cost_usd),MAX(u.updated_at)
         FROM subtree b CROSS JOIN usage_daily_rollups u ON u.work_id=b.id
         WHERE u.turn_count>0 AND u.machine_id IS NOT ?2 GROUP BY u.machine_id",
        spend_subtree("?1")
    )
}

pub(super) fn subtree_spend(
    conn: &Connection,
    path: &Path,
    id: &WorkId,
) -> StoreResult<Vec<Remote<MachineSpend>>> {
    let local = super::durable::map_local_machine(conn)?.id;
    let live = optional_history(conn, path, || {
        Ok(conn.query_row(&live_spend_sql(), [id], |row| {
            machine_spend(row, 0, local.clone())
        })?)
    })
    .unwrap_or_else(|error| {
        tracing::debug!(%error, "live Work spend unavailable");
        None
    });
    let exclude = live.as_ref().map(|_| local.as_str());
    let mut query = conn.prepare_cached(&machine_spend_sql())?;
    let mut saved = query
        .query_map(params![id, exclude], |row| {
            Ok(Remote::Cached {
                at: row.get(6)?,
                value: machine_spend(row, 1, MachineId::from_raw(row.get::<_, String>(0)?))?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if let Some(value) = live {
        saved.insert(0, Remote::Live { value });
    } else if !saved
        .iter()
        .any(|row| matches!(row, Remote::Cached { value, .. } if value.machine_id == local))
    {
        saved.insert(
            0,
            Remote::Live {
                value: MachineSpend {
                    machine_id: local,
                    completeness: SpendCompleteness::Unavailable,
                    cost_usd: None,
                    input_tokens: None,
                    output_tokens: None,
                },
            },
        );
    }
    Ok(saved)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Spend {
    pub totals: UsageRollupState,
    pub completeness: SpendCompleteness,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SkillAgentSpend {
    pub skill: String,
    pub agent: String,
    pub spend: Spend,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TaskSpend {
    pub work_id: WorkId,
    pub spend: Spend,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AverageTaskSpend {
    pub total_tasks: i64,
    pub measured_tasks: i64,
    pub average_cost_usd: Option<f64>,
    pub spend: Spend,
}

const SUMS: &str = "COALESCE(SUM(turn_count),0),COALESCE(SUM(priced_turns),0),
    COALESCE(SUM(metered_turns),0),COALESCE(SUM(input_tokens),0),
    COALESCE(SUM(cached_input_tokens),0),COALESCE(SUM(cache_write_tokens),0),
    COALESCE(SUM(output_tokens),0),COALESCE(SUM(reasoning_tokens),0),SUM(cost_usd)";

fn read_spend(row: &Row<'_>, i: usize) -> rusqlite::Result<Spend> {
    let totals = read_state(row, i)?;
    Ok(Spend {
        completeness: completeness(totals.turn_count, totals.priced_turns),
        totals,
    })
}

fn task_totals() -> String {
    // Keep the Task predicate aligned with planning order. A tracker-linked
    // Task can have a short name, unlike a plain Area.
    format!(
        "WITH task_totals(work_id,{COUNTS}) AS (
            SELECT u.work_id,{SUMS} FROM usage_daily_rollups u
            CROSS JOIN tasks t ON t.id=u.work_id
            WHERE u.day>=?1 AND u.day<?2 AND u.turn_count>0
              AND t.id<>t.repository_id
              AND (t.short_name IS NULL OR t.external_issue_id IS NOT NULL)
            GROUP BY u.work_id
        )"
    )
}

impl SqliteStore {
    /// Spend under any Work ID, including My Work and Org Areas that are
    /// outside repository-relative selectors.
    pub fn work_spend(&self, id: &WorkId) -> StoreResult<WorkSpend> {
        let Some(path) = self.path() else {
            return Ok(WorkSpend {
                machines: Vec::new(),
            });
        };
        let mut conn = super::open_unmigrated(&path)?;
        let snapshot = conn.savepoint()?;
        Ok(WorkSpend {
            machines: subtree_spend(&snapshot, &path, id)?,
        })
    }

    /// A Session's reported usage from history.db. Every count is null when
    /// history is gone or no turn reported it; missing usage is never zero.
    pub fn session_usage(&self, session: &str) -> StoreResult<Usage> {
        let unreported = Usage {
            input_tokens: None,
            output_tokens: None,
            cost_usd: None,
        };
        let Some(path) = self.path() else {
            return Ok(unreported);
        };
        let mut conn = super::open_unmigrated(&path)?;
        let snapshot = conn.savepoint()?;
        let usage = optional_history(&snapshot, &path, || {
            Ok(snapshot.query_row(
                "SELECT CASE WHEN COUNT(input_tokens)>0 THEN SUM(input_tokens) END,
                        CASE WHEN COUNT(output_tokens)>0 THEN SUM(output_tokens) END,
                        SUM(cost_usd)
                 FROM history.turns WHERE session_id=?1",
                [session],
                |row| {
                    Ok(Usage {
                        input_tokens: optional_tokens(row, 0)?,
                        output_tokens: optional_tokens(row, 1)?,
                        cost_usd: row.get(2)?,
                    })
                },
            )?)
        })?;
        Ok(usage.unwrap_or(unreported))
    }

    /// Measured spend across Machines, in the half-open UTC day range.
    pub fn skill_agent_spend(&self, from: Date, before: Date) -> StoreResult<Vec<SkillAgentSpend>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut query = conn.prepare_cached(&format!(
            "SELECT skill,agent,{SUMS} FROM usage_daily_rollups
             WHERE day>=?1 AND day<?2 AND turn_count>0 GROUP BY skill,agent"
        ))?;
        let rows = query
            .query_map(params![from.to_string(), before.to_string()], |row| {
                Ok(SkillAgentSpend {
                    skill: row.get(0)?,
                    agent: row.get(1)?,
                    spend: read_spend(row, 2)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Rank Tasks by reported cost, with unpriced Tasks after priced ones.
    pub fn top_task_spend(&self, from: Date, before: Date) -> StoreResult<Vec<TaskSpend>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut query = conn.prepare_cached(&format!(
            "{} SELECT work_id,{COUNTS} FROM task_totals
             ORDER BY cost_usd DESC,work_id LIMIT 10",
            task_totals()
        ))?;
        let rows = query
            .query_map(params![from.to_string(), before.to_string()], |row| {
                Ok(TaskSpend {
                    work_id: row.get(0)?,
                    spend: read_spend(row, 1)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// The population is Tasks with turns in the range. Only Tasks with
    /// reported cost contribute to the average, even when partially priced.
    pub fn average_task_spend(&self, from: Date, before: Date) -> StoreResult<AverageTaskSpend> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(conn.query_row(
            &format!(
                "{} SELECT COUNT(*),COUNT(cost_usd),AVG(cost_usd),{SUMS} FROM task_totals",
                task_totals()
            ),
            params![from.to_string(), before.to_string()],
            |row| {
                Ok(AverageTaskSpend {
                    total_tasks: row.get(0)?,
                    measured_tasks: row.get(1)?,
                    average_cost_usd: row.get(2)?,
                    spend: read_spend(row, 3)?,
                })
            },
        )?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
        let unreported = Usage {
            input_tokens: None,
            output_tokens: None,
            cost_usd: None,
        };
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
            Usage {
                input_tokens: Some(24),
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
                hub_id.as_str()
            )
            .unwrap()
            .is_empty());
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
        let [PlanField::UsageRollup(state)] = record.fields.as_slice() else {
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
        let matrix = hub.skill_agent_spend(from, before).unwrap();
        assert_eq!(matrix.len(), 2);
        assert!(matrix
            .iter()
            .any(|row| row.agent == key.agent && row.spend.totals.input_tokens == 24));
        assert!(matrix
            .iter()
            .any(|row| row.agent == "codex" && row.spend.totals.cost_usd.is_none()));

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
        assert_eq!(hub.skill_agent_spend(from, before).unwrap().len(), 1);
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
            panic!("only the originating Machine's offer")
        };
        assert_eq!(row.kind, PlanRecordKind::UsageDailyRollup);
        assert_eq!(
            RollupKey::parse(&row.id).unwrap().machine,
            upload.sender_machine
        );
        let [PlanField::UsageRollup(state)] = row.fields.as_slice() else {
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
        // Seed without opening the process-shared history writer. A live
        // WAL writer would prevent the fixture switching to rollback mode.
        let mut history = Connection::open(&history_path).unwrap();
        history
            .execute(
                "INSERT INTO turns(session_id,provider_thread,provider_turn,repository,started_at,cost_usd)
                 VALUES('fixture','native','paid',?1,1796428800,1.0)",
                [REPO],
            )
            .unwrap();
        store.refresh_local_usage_rollups().unwrap();
        let sequence = store.plan_change_sequence().unwrap();
        drop(store);
        history
            .execute_batch("PRAGMA journal_mode=DELETE;")
            .unwrap();
        let store = open(root.path(), "machine");
        let held = history
            .transaction_with_behavior(TransactionBehavior::Exclusive)
            .unwrap();
        assert_no_empty_writes(&store, || store.refresh_local_usage_rollups().unwrap());
        let detail = super::super::work_detail::work_detail(&path, REPO, None, repo.as_str())
            .unwrap()
            .unwrap();
        assert!(
            matches!(detail.spend.machines.as_slice(), [Remote::Cached { value, .. }] if value.cost_usd == Some(1.0))
        );
        held.rollback().unwrap();
        drop(history);
        std::fs::remove_file(history_path).unwrap();
        assert_no_empty_writes(&store, || store.refresh_local_usage_rollups().unwrap());
        assert_eq!(store.plan_change_sequence().unwrap(), sequence);
    }

    #[test]
    fn usage_rollups_query_plans_seek_the_day_range_or_work_subtree() {
        let root = tempfile::tempdir().unwrap();
        let store = open(root.path(), "machine");
        let repo = crate::test_fixture::repository(&store, REPO);
        turn(&store, "turn", None, Some(1.0));
        store.refresh_local_usage_rollups().unwrap();
        let (from, before) = days();
        let mut reads = statements(&store, || {
            assert_eq!(store.skill_agent_spend(from, before).unwrap().len(), 1);
            assert!(store.top_task_spend(from, before).unwrap().is_empty());
            assert_eq!(
                store
                    .average_task_spend(from, before)
                    .unwrap()
                    .average_cost_usd,
                None
            );
        });
        reads.push(machine_spend_sql());
        reads.push(live_spend_sql());
        let id = repo.as_str();
        let work = super::super::work_detail::work_detail(&store.path().unwrap(), REPO, None, id)
            .unwrap()
            .unwrap();
        assert_eq!(work.work.id.as_str(), id);
        let scans = growing_scans(&store, &reads);
        assert!(scans.is_empty(), "{}", scans.join("\n"));
    }
}
