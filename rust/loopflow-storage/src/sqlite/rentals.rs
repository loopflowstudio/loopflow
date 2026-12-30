//! Pools, on-demands and rentals. Admission checks capacity and writes the
//! claim or rental inside one immediate transaction.
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use time::OffsetDateTime;

use crate::rental::{
    self, Hardware, OnDemand, Ownership, OwnershipUpdate, Pool, PoolMachine, PoolRefusal, Provider,
    Rental, RentalCost, RentalId, RentalState, Usd,
};
use crate::rows::now_unix;
use crate::{StoreError, StoreResult};
use loopflow_model::durable::{Machine, MachineId, RepositoryId, TaskOwnershipEntry};
use loopflow_model::id::WorkId;

use super::durable::SavedMachine;
use super::task_ownership::{hand_off_in, held_in, OwnershipFacts};
use super::SqliteStore;

fn invalid(error: impl std::fmt::Display) -> StoreError {
    StoreError::InvalidData(error.to_string())
}

fn at(seconds: i64) -> StoreResult<OffsetDateTime> {
    OffsetDateTime::from_unix_timestamp(seconds).map_err(invalid)
}

fn usd(text: String) -> StoreResult<Usd> {
    Usd::parse(&text).map_err(invalid)
}

const RENTAL_COLUMNS: &str = "id,ondemand,provider,provider_name,provider_id,machine_id,by_hand,
    hardware,usd_per_hour,cap_usd,deadline,state,created_at,ended_at,cost_usd";

fn map_rental(row: &rusqlite::Row<'_>) -> StoreResult<Rental> {
    let provider: String = row.get(2)?;
    let hardware: Hardware = serde_json::from_str(&row.get::<_, String>(7)?)?;
    let amount = row.get::<_, Option<String>>(14)?.map(usd).transpose()?;
    let cost = if hardware.modal_sizing.is_some() {
        RentalCost::CeilingEstimateUsd(amount)
    } else {
        RentalCost::CostUsd(amount)
    };
    let state: String = row.get(11)?;
    Ok(Rental {
        id: RentalId::from_raw(row.get::<_, String>(0)?),
        ondemand: row.get(1)?,
        provider: Provider::parse(&provider)
            .ok_or_else(|| invalid(format!("unknown provider {provider}")))?,
        provider_name: row.get(3)?,
        provider_id: row.get(4)?,
        machine_id: row.get::<_, Option<String>>(5)?.map(MachineId::from_raw),
        by_hand: row.get(6)?,
        hardware,
        usd_per_hour: usd(row.get(8)?)?,
        cap_usd: usd(row.get(9)?)?,
        deadline: at(row.get(10)?)?,
        state: RentalState::parse(&state)
            .ok_or_else(|| invalid(format!("unknown rental state {state}")))?,
        created_at: at(row.get(12)?)?,
        ended_at: row.get::<_, Option<i64>>(13)?.map(at).transpose()?,
        cost,
    })
}

fn collect<T>(
    conn: &Connection,
    sql: &str,
    params: impl rusqlite::Params,
    map: fn(&rusqlite::Row<'_>) -> StoreResult<T>,
) -> StoreResult<Vec<T>> {
    let mut statement = conn.prepare(sql)?;
    let rows = statement.query_map(params, |row| Ok(map(row)))?;
    rows.map(|row| row?).collect()
}

fn rental_in(conn: &Connection, id: &RentalId) -> StoreResult<Rental> {
    conn.query_row(
        &format!("SELECT {RENTAL_COLUMNS} FROM rentals WHERE id=?1"),
        [id.as_str()],
        |row| Ok(map_rental(row)),
    )
    .optional()?
    .ok_or(StoreError::NotFound)?
}

fn pool_machines_in(
    conn: &Connection,
    name: &str,
    present: impl Fn(SavedMachine) -> StoreResult<Machine>,
) -> StoreResult<Vec<PoolMachine>> {
    let mut statement = conn.prepare_cached(
        "SELECT machine_id,pool,cost_usd,expires_at,slots
         FROM pool_machines WHERE pool=?1 ORDER BY machine_id",
    )?;
    let mut rows = statement.query([name])?;
    let mut machines = Vec::new();
    while let Some(row) = rows.next()? {
        let id = MachineId::from_raw(row.get::<_, String>(0)?);
        let machine = super::durable::map_machine_by_id(conn, &id)?.ok_or(StoreError::NotFound)?;
        machines.push(PoolMachine {
            machine: present(machine)?,
            ownership: Ownership {
                pool: row.get(1)?,
                cost_usd: row
                    .get::<_, Option<String>>(2)?
                    .map(usd)
                    .transpose()?
                    .unwrap_or_default(),
                expires_at: row.get::<_, Option<i64>>(3)?.map(at).transpose()?,
                slots: row.get(4)?,
            },
            tasks: held_in(conn, &id)?
                .into_iter()
                .map(|held| held.task)
                .collect(),
        });
    }
    Ok(machines)
}

impl SqliteStore {
    // -- Pools -------------------------------------------------------------

    /// A removed pool's Machines stay owned, with no pool.
    pub fn clear_pool_machines(&self, name: &str) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute("UPDATE pool_machines SET pool=NULL WHERE pool=?1", [name])?;
        Ok(())
    }

    /// The pool's labeled machines with the unfinished Tasks each owns.
    pub fn pool_machines_prepared(
        &self,
        name: &str,
        present: impl Fn(SavedMachine) -> StoreResult<Machine>,
    ) -> StoreResult<Vec<PoolMachine>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        pool_machines_in(&snapshot, name, present)
    }

    /// Select and claim a free slot without another local placement getting in
    /// between. `None` means the prepared Task scope changed, not that the pool is full.
    pub fn place_in_pool_prepared(
        &self,
        task: &WorkId,
        pool: &Pool,
        me: &OwnershipFacts,
        present: impl Fn(SavedMachine) -> StoreResult<Machine>,
    ) -> StoreResult<Option<(Machine, TaskOwnershipEntry)>> {
        if pool.off {
            return Err(PoolRefusal::Off(pool.name.clone()).into());
        }
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !me.matches_task_in(&tx, task)? {
            return Ok(None);
        }
        let machines = pool_machines_in(&tx, &pool.name, present)?;
        let machine = rental::free_machine(pool, &machines, OffsetDateTime::now_utc())?
            .machine
            .clone();
        let sent = hand_off_in(&tx, task, &machine.id, me)?;
        tx.commit()?;
        Ok(Some((machine, sent)))
    }

    // -- Owned machines ------------------------------------------------------

    pub fn set_machine_ownership_prepared(
        &self,
        machine: &MachineId,
        ownership: &OwnershipUpdate,
    ) -> StoreResult<()> {
        if ownership.slots == Some(0) {
            return Err(invalid("slots must be at least 1"));
        }
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let rented: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM rentals WHERE machine_id=?1)",
            [machine.as_str()],
            |row| row.get(0),
        )?;
        if rented {
            return Err(invalid(
                "a rented machine has no pool, cost, expiry or slots",
            ));
        }
        let known: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM machines WHERE id=?1)",
            [machine.as_str()],
            |row| row.get(0),
        )?;
        if !known {
            return Err(StoreError::NotFound);
        }
        tx.execute(
            "INSERT INTO pool_machines(machine_id,pool,cost_usd,expires_at,slots)
             VALUES(?1,?2,?3,?4,COALESCE(?5,1))
             ON CONFLICT(machine_id) DO UPDATE SET pool=COALESCE(?2,pool),
                 cost_usd=COALESCE(?3,cost_usd),expires_at=COALESCE(?4,expires_at),
                 slots=COALESCE(?5,slots)",
            params![
                machine.as_str(),
                ownership.pool,
                ownership.cost_usd.map(Usd::to_decimal),
                ownership.expires_at.map(OffsetDateTime::unix_timestamp),
                ownership.slots,
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Whether any Task was ever handed to or claimed on this Machine.
    pub fn machine_ever_held(&self, machine: &MachineId) -> StoreResult<bool> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM task_ownership WHERE machine_id=?1)",
            [machine.as_str()],
            |row| row.get(0),
        )?)
    }

    /// When the latest Task ever handed to or claimed on this Machine was
    /// completed or abandoned.
    pub fn work_finished_at(&self, machine: &MachineId) -> StoreResult<Option<OffsetDateTime>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut statement = conn.prepare_cached(
            "SELECT DISTINCT t.id,t.planning_completed_at,t.abandoned_at
             FROM task_ownership o JOIN tasks t ON t.id=o.task_id WHERE o.machine_id=?1",
        )?;
        let rows = statement.query_map([machine.as_str()], |row| {
            Ok((
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<i64>>(2)?,
            ))
        })?;
        let mut latest = None;
        for row in rows {
            let finished = match row? {
                (_, Some(abandoned)) => at(abandoned)?,
                (Some(completed), None) => OffsetDateTime::parse(
                    &completed,
                    &time::format_description::well_known::Rfc3339,
                )
                .map_err(invalid)?,
                (None, None) => continue,
            };
            latest = latest.max(Some(finished));
        }
        Ok(latest)
    }

    /// Unfinished Tasks `machine` owns, each with when its claim reached it.
    pub fn tasks_held_by(&self, machine: &MachineId) -> StoreResult<Vec<(WorkId, i64)>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        super::task_ownership::held_in(&snapshot, machine)?
            .into_iter()
            .map(|held| {
                let since = held.since.ok_or_else(|| {
                    StoreError::InvalidData(format!(
                        "Task {} is owned on {machine} with no log entry naming it",
                        held.task
                    ))
                })?;
                Ok((held.task, since))
            })
            .collect()
    }

    // -- Rentals -------------------------------------------------------------

    /// Admit and record a rental as `requested`, before the provider is asked.
    pub fn admit_rental_prepared(
        &self,
        ondemand: &OnDemand,
        hours: Option<f64>,
        max_usd: Option<Usd>,
        by_hand: bool,
    ) -> StoreResult<Rental> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let live = live_in(&tx, &ondemand.name)?;
        let now = at(now_unix())?;
        let admission = rental::admit(ondemand, live, hours, max_usd, now).map_err(invalid)?;
        let id = RentalId::new();
        tx.execute(
            "INSERT INTO rentals(id,ondemand,provider,provider_name,by_hand,hardware,usd_per_hour,
                cap_usd,deadline,state,created_at)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,'requested',?10)",
            params![
                id.as_str(),
                ondemand.name,
                ondemand.provider.as_str(),
                Rental::provider_name_for(&id),
                by_hand,
                serde_json::to_string(&admission.hardware)?,
                admission.usd_per_hour.to_decimal(),
                admission.cap_usd.to_decimal(),
                admission.deadline.unix_timestamp(),
                now.unix_timestamp()
            ],
        )?;
        let rental = rental_in(&tx, &id)?;
        tx.commit()?;
        Ok(rental)
    }

    /// Rentals of this on-demand that count against its limit.
    pub fn live_rentals(&self, ondemand: &str) -> StoreResult<u32> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        live_in(&conn, ondemand)
    }

    pub fn rental(&self, id: &RentalId) -> StoreResult<Rental> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        rental_in(&conn, id)
    }

    /// Every rental, newest first; only one on-demand's when named.
    pub fn rentals(&self, ondemand: Option<&str>) -> StoreResult<Vec<Rental>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        collect(
            &conn,
            &format!(
                "SELECT {RENTAL_COLUMNS} FROM rentals WHERE ?1 IS NULL OR ondemand=?1
                 ORDER BY created_at DESC, id"
            ),
            [ondemand],
            map_rental,
        )
    }

    pub fn rental_for_machine(&self, machine: &MachineId) -> StoreResult<Option<Rental>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.query_row(
            &format!("SELECT {RENTAL_COLUMNS} FROM rentals WHERE machine_id=?1"),
            [machine.as_str()],
            |row| Ok(map_rental(row)),
        )
        .optional()?
        .transpose()
    }

    pub fn track_rental_repository(
        &self,
        rental: &RentalId,
        repository: &RepositoryId,
    ) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "INSERT INTO rental_repositories(rental_id,repository_id) VALUES(?1,?2) ON CONFLICT DO NOTHING",
            params![rental.as_str(), repository.as_str()],
        )?;
        Ok(())
    }

    pub fn rental_repositories(&self, machine: &MachineId) -> StoreResult<Vec<RepositoryId>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut query = conn.prepare_cached(
            "SELECT repository_id FROM rental_repositories
             WHERE rental_id=(SELECT id FROM rentals WHERE machine_id=?1)",
        )?;
        let rows = query.query_map([machine.as_str()], |row| row.get::<_, String>(0))?;
        rows.map(|row| RepositoryId::parse(&row?).map_err(invalid))
            .collect()
    }

    /// The partial admission index contains only rentals the provider can still hold.
    pub fn open_rentals(&self) -> StoreResult<Vec<Rental>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        collect(
            &conn,
            &format!("SELECT {RENTAL_COLUMNS} FROM rentals WHERE state NOT IN ('ended','lost')"),
            [],
            map_rental,
        )
    }

    /// The provider confirmed (or the inventory found) the pod.
    pub fn confirm_rental(
        &self,
        id: &RentalId,
        provider_id: &str,
        usd_per_hour: Usd,
    ) -> StoreResult<Rental> {
        self.update_rental(
            id,
            "UPDATE rentals SET provider_id=?2,usd_per_hour=?3,state='booting'
             WHERE id=?1 AND state IN ('requested','unconfirmed')",
            params![id.as_str(), provider_id, usd_per_hour.to_decimal()],
        )
    }

    /// Once the rental is no longer live, Tasks its Machine still owns come back
    /// to this Machine in the same write, so none forwards to a gone pod;
    /// returns them.
    pub fn set_rental_state_prepared(
        &self,
        id: &RentalId,
        state: RentalState,
        prepared: Option<&(
            super::task_ownership::HeldPlanningScope,
            std::collections::HashMap<WorkId, bool>,
        )>,
    ) -> StoreResult<Option<(Rental, Vec<WorkId>)>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let rental = rental_in(&tx, id)?;
        let returned = match (&rental.machine_id, state.is_live()) {
            (Some(machine), false) => {
                let Some((scope, planning)) = prepared else {
                    return Ok(None);
                };
                let Some(tasks) =
                    super::task_ownership::hand_back_in(&tx, machine, scope, planning)?
                else {
                    return Ok(None);
                };
                tasks
            }
            _ => Vec::new(),
        };
        let ended = (!state.is_live()).then(now_unix);
        tx.execute(
            "UPDATE rentals SET state=?2,ended_at=COALESCE(ended_at,?3) WHERE id=?1",
            params![id.as_str(), state.as_str(), ended],
        )?;
        let rental = rental_in(&tx, id)?;
        tx.commit()?;
        Ok(Some((rental, returned)))
    }

    /// Reachable and added: the rental is running as this Machine.
    pub fn attach_rental(&self, id: &RentalId, machine: &MachineId) -> StoreResult<Rental> {
        self.update_rental(
            id,
            "UPDATE rentals SET machine_id=?2,state='running' WHERE id=?1 AND state='booting'",
            params![id.as_str(), machine.as_str()],
        )
    }

    pub fn set_rental_cost(&self, id: &RentalId, cost: Usd) -> StoreResult<Rental> {
        self.update_rental(
            id,
            "UPDATE rentals SET cost_usd=?2 WHERE id=?1",
            params![id.as_str(), cost.to_decimal()],
        )
    }

    fn update_rental(
        &self,
        id: &RentalId,
        sql: &str,
        params: impl rusqlite::Params,
    ) -> StoreResult<Rental> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        if conn.execute(sql, params)? == 0 {
            let current = rental_in(&conn, id)?;
            return Err(invalid(format!(
                "rental {id} is {}; that change does not apply",
                current.state
            )));
        }
        rental_in(&conn, id)
    }
}

fn live_in(conn: &Connection, ondemand: &str) -> StoreResult<u32> {
    Ok(conn.query_row(
        "SELECT count(*) FROM rentals WHERE ondemand=?1 AND state NOT IN ('ended','lost')",
        [ondemand],
        |row| row.get(0),
    )?)
}

#[cfg(test)]
#[path = "rentals_tests.rs"]
mod tests;
