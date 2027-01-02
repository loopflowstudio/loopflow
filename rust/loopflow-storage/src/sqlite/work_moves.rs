//! Machine-local moves of a Work, each named by its [`MoveId`]: `leaving`
//! from the claim naming its target, then `sent` when this Machine sent it,
//! until an [`ArrivalReceipt`] for that same move arrives. A leaving move
//! keeps its claim and the Graph it stopped, so running the same move again
//! carries on leaving; a sent move keeps its packet, so running it again
//! delivers it without stopping, committing or pushing again. A move is in
//! flight only while its claim is the Work's last ownership entry: a later
//! claim, unassign or move ends it, and its row stays as history. The target
//! records a move it `checked` it can take, naming the Machine it comes from,
//! and records each arrival once under the move's ID, so a repeated delivery
//! after a lost reply returns the first receipt.
use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::rows::now_unix;
use crate::steer::PendingSteer;
use crate::work::task::TaskPr;
use crate::{StoreError, StoreResult};
use loopflow_model::durable::{MachineId, MoveId, OwnershipEntryId, TaskOwnershipEntry};
use loopflow_model::id::{LfProcessId, WorkId};

use super::SqliteStore;

/// A move of the Work this Machine began that has not arrived.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveInFlight {
    pub move_id: MoveId,
    pub to_machine_id: MachineId,
    /// When the move began; sending it keeps this time.
    pub at: i64,
    pub stage: MoveStage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MoveStage {
    /// Its claim naming the target is written; stopping, committing, pushing
    /// or taking its conversation did not finish.
    Leaving {
        claim_id: OwnershipEntryId,
        /// The Graph the move stopped, as JSON; absent until one stopped.
        stopped: Option<String>,
    },
    /// Sent, with the packet as sent.
    Sent { packet: String },
}

/// A past check that this Machine could take a Work from another Machine.
/// It does not establish ownership or whether the source still plans to send it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveCheck {
    pub from_machine_id: MachineId,
    pub at: i64,
}

/// The target's word that one move arrived. Only a receipt naming the source's
/// own sent move settles it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArrivalReceipt {
    pub move_id: MoveId,
    pub work_id: WorkId,
    pub from_machine_id: MachineId,
    pub to_machine_id: MachineId,
    pub at: i64,
}

/// Checkout state staged on disk before an atomic move arrival commits.
#[derive(Debug, Clone, Copy)]
pub enum MovedCheckoutCommit<'a> {
    /// New workspace placement to record in `workspaces` alongside `CheckoutReady`.
    Place {
        worktree: &'a Path,
        workspace_slug: &'a str,
        pr: &'a TaskPr,
    },
    /// Existing recorded workspace was verified/restored on disk.
    Restored,
}

/// All durable Task state that commits together when a moved Task arrives.
#[derive(Debug, Clone, Copy)]
pub struct MovedTaskArrival<'a> {
    pub task: &'a WorkId,
    pub move_id: &'a MoveId,
    pub from: &'a MachineId,
    pub ownership_log: &'a [TaskOwnershipEntry],
    pub checkout: Option<MovedCheckoutCommit<'a>>,
    pub paused: Option<&'a super::task_pause::TaskPause>,
    pub auto: Option<&'a super::task_work::Auto>,
    pub open_at: Option<i64>,
    pub steers: &'a [PendingSteer],
    pub graph: Option<&'a super::task_work::SavedTaskGraphRecord>,
    pub by: Option<&'a LfProcessId>,
}

/// Result of committing a moved Task arrival on the receiving Machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveArrival {
    pub receipt: ArrivalReceipt,
    pub already_arrived: bool,
}

impl SqliteStore {
    /// The move stopped the Work's Graph: keep it, so carrying on leaving
    /// continues the step it stopped.
    pub fn record_move_stopped(&self, task: &WorkId, stopped: &str) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "UPDATE work_moves SET stopped=?2 WHERE work_id=?1 AND state='leaving'",
            params![task.as_str(), stopped],
        )?;
        Ok(())
    }

    /// The leaving move was sent as `packet`. It stays one move, as old as
    /// when it began; a repeat of a sent move returns its packet instead.
    pub fn record_move_sent(&self, task: &WorkId, packet: &str) -> StoreResult<()> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        super::task_pause::require_settled_in(&tx, task)?;
        let updated = tx.execute(
            "UPDATE work_moves INDEXED BY work_moves_work SET state='sent',stopped=NULL,packet_json=?2
             WHERE work_id=?1 AND state='leaving'",
            params![task.as_str(), packet],
        )?;
        if updated == 0 {
            return Err(StoreError::InvalidData(format!(
                "Task {task} has no move leaving"
            )));
        }
        tx.commit()?;
        Ok(())
    }

    /// A move of the Work from `from` checked that this Machine can take it.
    /// Until it arrives, running the move here asks `from` for it.
    pub fn record_move_checked(&self, task: &WorkId, from: &MachineId) -> StoreResult<()> {
        let here = self.saved_local_machine()?.id;
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM work_moves WHERE work_id=?1 AND state='checked'",
            [task.as_str()],
        )?;
        tx.execute(
            "INSERT INTO work_moves(move_id,work_id,from_machine_id,to_machine_id,state,at)
             VALUES(?1,?2,?3,?4,'checked',?5)",
            params![
                MoveId::new().as_str(),
                task.as_str(),
                from.as_str(),
                here.as_str(),
                now_unix()
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// The past check's source and time, when the check is this Machine's
    /// latest move record for the Work.
    pub fn task_move_check(&self, task: &WorkId) -> StoreResult<Option<MoveCheck>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(conn
            .query_row(
                "SELECT from_machine_id,at FROM work_moves WHERE work_id=?1
                 AND id=(SELECT max(id) FROM work_moves WHERE work_id=?1) AND state='checked'",
                [task.as_str()],
                |row| {
                    Ok(MoveCheck {
                        from_machine_id: MachineId::from_raw(row.get::<_, String>(0)?),
                        at: row.get(1)?,
                    })
                },
            )
            .optional()?)
    }

    /// The move `move_id` arrived on this Machine from `from`: record its
    /// receipt once. A repeat returns the receipt first recorded, so a source
    /// that lost the first reply settles on the same receipt.
    #[cfg(any(test, feature = "test-support"))]
    pub fn record_arrival_here(
        &self,
        task: &WorkId,
        move_id: &MoveId,
        from: &MachineId,
    ) -> StoreResult<ArrivalReceipt> {
        let here = self.saved_local_machine()?.id;
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if let Some(receipt) = receipt_in(&tx, move_id)? {
            return Ok(receipt);
        }
        let receipt = ArrivalReceipt {
            move_id: move_id.clone(),
            work_id: task.clone(),
            from_machine_id: from.clone(),
            to_machine_id: here,
            at: now_unix(),
        };
        record_receipt_in(&tx, &receipt)?;
        tx.commit()?;
        Ok(receipt)
    }

    /// Commit a moved Task's ownership log, optional checkout placement,
    /// pause/auto/open state, pending steers, primary Run, and arrival receipt
    /// in one `BEGIN IMMEDIATE` transaction. If `move_id` already arrived,
    /// returns the original receipt with `already_arrived = true` without
    /// mutating anything. Returns `Ok(None)` when `me` is stale for the Task.
    pub fn arrive_moved_task_prepared(
        &self,
        arrival: &MovedTaskArrival<'_>,
        me: &super::task_ownership::OwnershipFacts,
    ) -> StoreResult<Option<MoveArrival>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if let Some(receipt) = receipt_in(&tx, arrival.move_id)? {
            return Ok(Some(MoveArrival {
                receipt,
                already_arrived: true,
            }));
        }
        if !me.matches_task_in(&tx, arrival.task)? {
            return Ok(None);
        }
        super::task_ownership::ingest_task_entries_in(
            &tx,
            arrival.task,
            arrival.ownership_log,
            me,
        )?;
        super::task_ownership::require_arrival_owner_in(
            &tx,
            arrival.task,
            arrival.ownership_log.last(),
            me,
        )?;
        if let Some(checkout) = arrival.checkout {
            let current =
                super::children::task_on(&tx, arrival.task)?.ok_or(StoreError::NotFound)?;
            let ready = match checkout {
                MovedCheckoutCommit::Place {
                    worktree,
                    workspace_slug,
                    pr,
                } if current.worktree.is_none() => {
                    super::children::place_task_in(
                        &tx,
                        arrival.task,
                        worktree,
                        workspace_slug,
                        pr,
                        me,
                    )?;
                    Some((pr.branch.clone(), pr.base_commit.clone()))
                }
                _ if current.worktree.is_some()
                    && !super::children::task_checkout_ready_in(&tx, arrival.task)? =>
                {
                    Some((current.branch, current.base_commit))
                }
                _ => None,
            };
            if let Some((branch, base_commit)) = ready {
                super::children::insert_task_event_in(
                    &tx,
                    arrival.task,
                    &crate::work::task::TaskEventKind::CheckoutReady {
                        branch,
                        base_commit,
                    },
                )?;
            }
        }
        super::task_pause::place_moved_pause_in(&tx, arrival.task, arrival.paused)?;
        super::task_work::place_moved_auto_in(&tx, arrival.task, arrival.auto)?;
        super::work_local::place_moved_open_in(&tx, arrival.task, arrival.open_at)?;
        super::steers::place_moved_steers_in(&tx, arrival.task, arrival.steers)?;
        if let Some(graph) = arrival.graph {
            super::task_work::place_moved_graph_in(&tx, arrival.task, graph, arrival.by)?;
        }
        let here = super::task_ownership::local_machine_in(&tx)?;
        let receipt = ArrivalReceipt {
            move_id: arrival.move_id.clone(),
            work_id: arrival.task.clone(),
            from_machine_id: arrival.from.clone(),
            to_machine_id: here,
            at: now_unix(),
        };
        record_receipt_in(&tx, &receipt)?;
        tx.commit()?;
        Ok(Some(MoveArrival {
            receipt,
            already_arrived: false,
        }))
    }

    /// Whether the moved Run from `move_id` on this Machine is still untouched
    /// where arrival left it, ready for one automatic continuation.
    pub fn moved_run_awaiting_continuation(
        &self,
        task: &WorkId,
        move_id: &MoveId,
        record: &super::task_work::SavedTaskGraphRecord,
    ) -> StoreResult<bool> {
        let Some(expected_run_start) = record.run_start.as_deref() else {
            return Ok(false);
        };
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let read = conn.savepoint()?;
        let local = super::task_ownership::local_machine_in(&read)?;
        if task_arrival_on_in(&read, task, &local)?.is_none_or(|latest| latest.move_id != *move_id)
        {
            return Ok(false);
        }
        let owner = super::task_ownership::ownership_in(&read, task)?
            .owner
            .and_then(|owner| owner.machine.id);
        if owner.as_ref() != Some(&local) {
            return Ok(false);
        }
        if super::task_pause::is_paused_in(&read, task)? {
            return Ok(false);
        }
        if super::durable::task_state_in(&read, task)?.is_terminal() {
            return Ok(false);
        }
        let row = read
            .query_row(
                "SELECT run_id,graph,step,run_start,checkpoint,restarts,ended_at
                 FROM primary_runs WHERE task_id=?1",
                [task.as_str()],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, Option<String>>(4)?,
                        row.get::<_, u32>(5)?,
                        row.get::<_, Option<i64>>(6)?,
                    ))
                },
            )
            .optional()?;
        let Some((run_id, graph, step, run_start, checkpoint, restarts, ended_at)) = row else {
            return Ok(false);
        };
        if restarts != 0
            || ended_at.is_some()
            || graph != record.graph
            || step != record.step
            || run_start.as_deref() != Some(expected_run_start)
            || checkpoint != record.breakpoint
        {
            return Ok(false);
        }
        let has_attempts: bool = read.query_row(
            "SELECT EXISTS(SELECT 1 FROM run_attempts WHERE run_id=?1)",
            [run_id.as_str()],
            |row| row.get(0),
        )?;
        Ok(!has_attempts)
    }

    /// Record `receipt`, which the move's target issued. On its source this
    /// settles the sent move it names, and only that move. Returns whether the
    /// move is settled here: sent from here now, or recorded before.
    pub fn record_move_arrived(&self, receipt: &ArrivalReceipt) -> StoreResult<bool> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let settled = record_receipt_in(&tx, receipt)?;
        tx.commit()?;
        Ok(settled)
    }

    /// The receipt this Machine holds for `move_id`, once it arrived.
    pub fn move_arrival(&self, move_id: &MoveId) -> StoreResult<Option<ArrivalReceipt>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        receipt_in(&conn, move_id)
    }

    /// The receipt of the Work's last move this Machine knows of, when that
    /// move arrived on `to`.
    pub fn task_arrival_on(
        &self,
        task: &WorkId,
        to: &MachineId,
    ) -> StoreResult<Option<ArrivalReceipt>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        task_arrival_on_in(&conn, task, to)
    }

    /// The source can still include a new pause until its move is sent.
    pub fn task_is_leaving(&self, task: &WorkId) -> StoreResult<bool> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let read = conn.savepoint()?;
        let leaving = read
            .query_row(
                "SELECT claim_id FROM work_moves INDEXED BY work_moves_work WHERE work_id=?1 AND state='leaving'",
                [task.as_str()],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        match leaving {
            Some(claim) => current_claim(&read, task, &OwnershipEntryId::from_raw(claim)),
            None => Ok(false),
        }
    }

    /// The Work's move this Machine began that has not arrived, while its
    /// claim is still the Work's last ownership entry. At most one is in
    /// flight: beginning a move replaces the last.
    pub fn task_move_in_flight(&self, task: &WorkId) -> StoreResult<Option<MoveInFlight>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let read = conn.savepoint()?;
        move_in_flight_in(&read, task)
    }
}

fn decode_receipt(json: &str) -> StoreResult<ArrivalReceipt> {
    serde_json::from_str(json)
        .map_err(|error| StoreError::InvalidData(format!("arrival receipt: {error}")))
}

fn task_arrival_on_in(
    conn: &Connection,
    task: &WorkId,
    to: &MachineId,
) -> StoreResult<Option<ArrivalReceipt>> {
    let receipt = conn
        .query_row(
            "SELECT arrival_receipt_json FROM work_moves INDEXED BY work_moves_work
             WHERE work_id=?1 AND id=(SELECT max(id) FROM work_moves WHERE work_id=?1)
               AND state='arrived' AND to_machine_id=?2",
            [task.as_str(), to.as_str()],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten();
    receipt.map(|json| decode_receipt(&json)).transpose()
}

fn receipt_in(conn: &Connection, move_id: &MoveId) -> StoreResult<Option<ArrivalReceipt>> {
    conn.query_row(
        "SELECT arrival_receipt_json FROM work_moves WHERE move_id=?1 AND state='arrived'",
        [move_id.as_str()],
        |row| row.get::<_, Option<String>>(0),
    )
    .optional()?
    .flatten()
    .map(|json| decode_receipt(&json))
    .transpose()
}

/// Record `receipt` on this Machine: settle the sent move it names, else take
/// the target's check for it, else keep it as history unless it is older than
/// a move of this Machine's still in flight. A Work arriving here
/// ends any move this Machine sent of it earlier, even one whose arrival it
/// never heard of.
fn record_receipt_in(conn: &Connection, receipt: &ArrivalReceipt) -> StoreResult<bool> {
    if receipt_in(conn, &receipt.move_id)?.is_some() {
        return Ok(true);
    }
    let local = super::task_ownership::local_machine_in(conn)?;
    let task = &receipt.work_id;
    let json = serde_json::to_string(receipt)
        .map_err(|error| StoreError::InvalidData(format!("arrival receipt: {error}")))?;
    let sent = conn.execute(
        "UPDATE work_moves SET state='arrived',at=?2,claim_id=NULL,packet_json=NULL,
             arrival_receipt_json=?3
         WHERE move_id=?1 AND work_id=?4 AND to_machine_id=?5 AND state='sent'",
        params![
            receipt.move_id.as_str(),
            receipt.at,
            json,
            task.as_str(),
            receipt.to_machine_id.as_str()
        ],
    )? != 0;
    let taken = sent
        || conn.execute(
            "UPDATE work_moves SET state='arrived',at=?2,move_id=?1,from_machine_id=?3,
                 arrival_receipt_json=?4
             WHERE work_id=?5 AND to_machine_id=?6 AND state='checked'",
            params![
                receipt.move_id.as_str(),
                receipt.at,
                receipt.from_machine_id.as_str(),
                json,
                task.as_str(),
                receipt.to_machine_id.as_str()
            ],
        )? != 0;
    // A receipt for an older move, while a later one of this Machine's is in
    // flight, is not this Machine's latest word on the Work.
    let older = !taken
        && receipt.to_machine_id != local
        && conn
            .query_row(
                "SELECT 1 FROM work_moves INDEXED BY work_moves_work
                 WHERE work_id=?1 AND state IN ('leaving','sent')",
                [task.as_str()],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
    if !taken && !older {
        conn.execute(
            "INSERT INTO work_moves(move_id,work_id,from_machine_id,to_machine_id,state,at,arrival_receipt_json)
             VALUES(?1,?2,?3,?4,'arrived',?5,?6)",
            params![
                receipt.move_id.as_str(),
                task.as_str(),
                receipt.from_machine_id.as_str(),
                receipt.to_machine_id.as_str(),
                receipt.at,
                json
            ],
        )?;
    }
    // A failed send can be claimed back with its hold. A receipt for an old
    // move cannot release a Work the sender has since reclaimed.
    if sent
        && super::task_ownership::ownership_in(conn, task)?
            .owner
            .and_then(|owner| owner.machine.id)
            .as_ref()
            == Some(&receipt.to_machine_id)
    {
        super::task_pause::clear_in(conn, task)?;
    }
    if receipt.to_machine_id == local {
        conn.execute(
            "UPDATE work_moves SET state='arrived',claim_id=NULL,stopped=NULL,packet_json=NULL
             WHERE work_id=?1 AND state IN ('leaving','sent')",
            [task.as_str()],
        )?;
    }
    Ok(sent)
}

/// [`SqliteStore::task_move_in_flight`] on `conn`, inside the caller's
/// savepoint or transaction.
pub(super) fn move_in_flight_in(
    conn: &Connection,
    task: &WorkId,
) -> StoreResult<Option<MoveInFlight>> {
    let moving = conn
        .query_row(
            "SELECT move_id,to_machine_id,at,state,claim_id,stopped,packet_json FROM work_moves
             WHERE work_id=?1 AND state IN ('leaving','sent') ORDER BY id DESC LIMIT 1",
            [task.as_str()],
            |row| {
                let claim_id = OwnershipEntryId::from_raw(row.get::<_, String>(4)?);
                let stage = match row.get::<_, String>(3)?.as_str() {
                    "leaving" => MoveStage::Leaving {
                        claim_id: claim_id.clone(),
                        stopped: row.get(5)?,
                    },
                    _ => MoveStage::Sent {
                        packet: row.get(6)?,
                    },
                };
                let moving = MoveInFlight {
                    move_id: MoveId::from_raw(row.get::<_, String>(0)?),
                    to_machine_id: MachineId::from_raw(row.get::<_, String>(1)?),
                    at: row.get(2)?,
                    stage,
                };
                Ok((claim_id, moving))
            },
        )
        .optional()?;
    let Some((claim_id, moving)) = moving else {
        return Ok(None);
    };
    Ok(current_claim(conn, task, &claim_id)?.then_some(moving))
}

fn current_claim(conn: &Connection, task: &WorkId, claim: &OwnershipEntryId) -> StoreResult<bool> {
    let last = super::task_ownership::log_in(conn, task)?
        .pop()
        .map(|entry| entry.id);
    Ok(last.as_ref() == Some(claim))
}

#[cfg(test)]
mod tests {
    use super::{ArrivalReceipt, MoveStage};
    use crate::process::Starter;
    use crate::test_fixture::{ownership, store_with_task};
    use loopflow_model::durable::{MachineId, MoveId};
    use loopflow_model::id::WorkId;

    #[test]
    fn a_leaving_move_waits_for_pause_cleanup_before_sending() {
        let (_home, store, task) = store_with_task();
        let mini = MachineId::new();
        let owner = ownership(&store, store.task_scope(&task).unwrap());
        store
            .begin_task_move_prepared(&task, &mini, &owner)
            .unwrap()
            .unwrap();

        // The pause caller exited after recording the interrupt.
        store
            .begin_task_pause(&task, &Starter::Person { name: None }, vec![])
            .unwrap();
        let held = store.task_pause(&task).unwrap().unwrap();
        let refused = store.record_move_sent(&task, "{}").unwrap_err();
        assert!(refused.to_string().contains("still stopping"), "{refused}");
        assert!(store.task_is_leaving(&task).unwrap());

        store.settle_task_pause(&task, false).unwrap();
        store.record_move_sent(&task, "{}").unwrap();
        assert!(!store.task_is_leaving(&task).unwrap());
        assert_eq!(store.task_pause(&task).unwrap(), Some(held));
    }

    fn sent_to(store: &crate::sqlite::SqliteStore, task: &WorkId, to: &MachineId) -> MoveId {
        let owner = ownership(store, store.task_scope(task).unwrap());
        store
            .begin_task_move_prepared(task, to, &owner)
            .unwrap()
            .unwrap();
        store.record_move_sent(task, "{}").unwrap();
        store.task_move_in_flight(task).unwrap().unwrap().move_id
    }

    fn receipt(
        store: &crate::sqlite::SqliteStore,
        task: &WorkId,
        move_id: MoveId,
        to: &MachineId,
    ) -> ArrivalReceipt {
        ArrivalReceipt {
            move_id,
            work_id: task.clone(),
            from_machine_id: store.saved_local_machine().unwrap().id,
            to_machine_id: to.clone(),
            at: 7,
        }
    }

    #[test]
    fn only_the_receipt_naming_the_sent_move_settles_it() {
        let (_home, store, task) = store_with_task();
        let mini = MachineId::new();
        let sent = sent_to(&store, &task, &mini);

        let older = receipt(&store, &task, MoveId::new(), &mini);
        assert!(!store.record_move_arrived(&older).unwrap());
        let moving = store.task_move_in_flight(&task).unwrap().unwrap();
        assert_eq!(moving.move_id, sent);
        assert!(matches!(moving.stage, MoveStage::Sent { .. }));

        let exact = receipt(&store, &task, sent, &mini);
        assert!(store.record_move_arrived(&exact).unwrap());
        assert_eq!(store.task_move_in_flight(&task).unwrap(), None);
        assert_eq!(
            store.task_arrival_on(&task, &mini).unwrap(),
            Some(exact.clone())
        );
        // The same receipt delivered again after a lost reply changes nothing.
        assert!(store.record_move_arrived(&exact).unwrap());
    }

    #[test]
    fn a_repeated_arrival_returns_the_first_receipt() {
        let (_home, store, task) = store_with_task();
        let laptop = MachineId::new();
        store.record_move_checked(&task, &laptop).unwrap();
        let move_id = MoveId::new();

        let first = store.record_arrival_here(&task, &move_id, &laptop).unwrap();
        let here = store.saved_local_machine().unwrap().id;
        assert_eq!(first.to_machine_id, here);
        assert_eq!(store.task_move_check(&task).unwrap(), None);
        let again = store.record_arrival_here(&task, &move_id, &laptop).unwrap();
        assert_eq!(again, first);
        assert_eq!(store.task_arrival_on(&task, &here).unwrap(), Some(first));
    }

    fn claim_entry(
        task: &WorkId,
        target: &MachineId,
        writer: &MachineId,
        me: &crate::sqlite::task_ownership::OwnershipFacts,
    ) -> super::TaskOwnershipEntry {
        super::TaskOwnershipEntry {
            id: loopflow_model::durable::OwnershipEntryId::new(),
            task_id: task.clone(),
            kind: loopflow_model::durable::OwnershipKind::Claim,
            person: me.person.name.clone(),
            person_key: me.person.key.clone(),
            person_id: me.person.id.clone(),
            machine_id: Some(target.clone()),
            machine_label: None,
            writer_machine_id: Some(writer.clone()),
            at: 100,
            order: Some(100_000),
            seen: Some(loopflow_model::durable::OwnershipEntryId::new()),
        }
    }

    fn sample_pr(task: &WorkId) -> crate::work::task::TaskPr {
        let now = time::OffsetDateTime::now_utc();
        crate::work::task::TaskPr {
            id: crate::work::task::TaskPrId::new(),
            task_id: task.clone(),
            sequence: 1,
            slug: "moved-slug".into(),
            branch: "moved-branch".into(),
            base_commit: "0123456789abcdef0123456789abcdef01234567".into(),
            parent_pr_id: None,
            publication: None,
            merge_commit: None,
            abandoned_at: None,
            ci_observation: None,
            github_observation: None,
            linear_attachment_id: None,
            linear_comment_id: None,
            linear_link_error: None,
            created_at: now,
            updated_at: now,
        }
    }

    fn sample_graph_record() -> crate::sqlite::task_work::SavedTaskGraphRecord {
        crate::sqlite::task_work::SavedTaskGraphRecord {
            breakpoint: None,
            graph: r#"{"name":"code","steps":[]}"#.into(),
            step: "implement".into(),
            run_start: Some(r#"{"index":1}"#.into()),
        }
    }

    #[test]
    fn arrival_requires_the_standing_claim_even_with_an_existing_checkout() {
        let (_home, store, task) = crate::test_fixture::unowned_task();
        let here = store.saved_local_machine().unwrap().id;
        let peer = MachineId::new();
        let me = ownership(&store, store.task_scope(&task).unwrap());
        let pr = sample_pr(&task);
        let mut log = vec![claim_entry(&task, &peer, &peer, &me)];
        store
            .ingest_ownership_log_prepared(&task, &log, &me)
            .unwrap()
            .unwrap();
        for round in 1..=2 {
            let me = ownership(&store, store.task_scope(&task).unwrap());
            if round == 2 {
                let outbound = store
                    .begin_task_move_prepared(&task, &peer, &me)
                    .unwrap()
                    .unwrap();
                log.push(outbound);
            }
            let before = log.clone();
            // Unseen failed handoff, hand-back, then the real move.
            for target in [&here, &peer, &here] {
                let mut entry = claim_entry(&task, target, &peer, &me);
                entry.seen = Some(log.last().unwrap().id.clone());
                entry.order = Some(log.last().unwrap().order.unwrap() + 1);
                log.push(entry);
            }
            let move_id = MoveId::new();
            let mut arrival = super::MovedTaskArrival {
                task: &task,
                move_id: &move_id,
                from: &peer,
                ownership_log: &log,
                checkout: Some(super::MovedCheckoutCommit::Place {
                    worktree: std::path::Path::new("/tmp/moved-worktree"),
                    workspace_slug: "moved-slug",
                    pr: &pr,
                }),
                paused: None,
                auto: None,
                open_at: Some(round),
                steers: &[],
                graph: None,
                by: None,
            };
            use crate::ClaimRejection::{Lost, MissingAncestry};
            let end = log.len();
            let mut race = log[end - 1].clone();
            race.seen = Some(race.id.clone());
            for (bad, expected) in [
                (&log[..0], None),
                (&log[..end - 1], None),
                (
                    &log[end - 1..],
                    Some(MissingAncestry {
                        missing: log[end - 2].id.clone(),
                    }),
                ),
                (
                    &log[end - 2..],
                    Some(MissingAncestry {
                        missing: log[end - 3].id.clone(),
                    }),
                ),
                (std::slice::from_ref(&race), Some(Lost)),
            ] {
                arrival.ownership_log = bad;
                assert!(matches!(
                    store.arrive_moved_task_prepared(&arrival, &me),
                    Err(crate::StoreError::MoveRefused { why, .. }) if why == expected
                ));
                assert_eq!(store.saved_task_ownership(&task).unwrap().1.log, before);
                assert_eq!(store.move_arrival(&move_id).unwrap(), None);
                assert_eq!(
                    store.task_open_at(&task).unwrap(),
                    (round == 2).then_some(1)
                );
            }
            arrival.ownership_log = &log;
            store
                .arrive_moved_task_prepared(&arrival, &me)
                .unwrap()
                .unwrap();
            assert_eq!(store.saved_task_ownership(&task).unwrap().1.log, log);
            assert!(store.pending_task_steers(&task).unwrap().is_empty());
            assert_eq!(store.latest_interrupt_id(&task).unwrap(), 0);
            assert!(store.task_checkout_ready(&task).unwrap());

            // The failed claim also named this Machine. It cannot stand in
            // for the later one even though both would route here.
            let stale_id = MoveId::new();
            arrival.move_id = &stale_id;
            arrival.ownership_log = &log[..log.len() - 2];
            let current = ownership(&store, store.task_scope(&task).unwrap());
            assert!(matches!(
                store.arrive_moved_task_prepared(&arrival, &current),
                Err(crate::StoreError::MoveRefused { why: None, .. })
            ));
            assert_eq!(store.move_arrival(&stale_id).unwrap(), None);
        }
    }

    #[test]
    fn atomic_arrival_commits_all_state_once_and_keeps_run_stopped() {
        let (_home, store, task) = crate::test_fixture::unowned_task();
        let here = store.saved_local_machine().unwrap().id;
        let laptop = MachineId::new();
        let move_id = MoveId::new();
        let me = ownership(&store, store.task_scope(&task).unwrap());
        let claim = claim_entry(&task, &here, &laptop, &me);
        let pr = sample_pr(&task);
        let worktree = std::path::PathBuf::from("/tmp/moved-worktree");
        let graph = sample_graph_record();
        let auto = crate::sqlite::task_work::Auto {
            state: crate::sqlite::task_work::AutoState::On,
            at: 42,
            by: Starter::Person {
                name: Some("Test".into()),
            },
        };
        let steer = crate::steer::PendingSteer {
            sender_session_id: None,
            work_id: task.clone(),
            source: "steer:move1".into(),
            revision: "1".into(),
            author: loopflow_model::durable::Author::User,
            text: "keep going".into(),
            delivery: crate::steer::SteerDeliveryMode::AfterTurn,
        };
        let arrival = super::MovedTaskArrival {
            task: &task,
            move_id: &move_id,
            from: &laptop,
            ownership_log: &[claim],
            checkout: Some(super::MovedCheckoutCommit::Place {
                worktree: &worktree,
                workspace_slug: "moved-slug",
                pr: &pr,
            }),
            paused: None,
            auto: Some(&auto),
            open_at: Some(99),
            steers: std::slice::from_ref(&steer),
            graph: Some(&graph),
            by: None,
        };
        let first = store
            .arrive_moved_task_prepared(&arrival, &me)
            .unwrap()
            .unwrap();
        assert!(!first.already_arrived);
        assert_eq!(first.receipt.move_id, move_id);
        assert_eq!(first.receipt.to_machine_id, here);
        assert!(store.task_checkout_ready(&task).unwrap());
        assert_eq!(store.task_open_at(&task).unwrap(), Some(99));
        assert_eq!(store.task_auto(&task).unwrap().as_ref(), Some(&auto));
        assert_eq!(store.pending_task_steers(&task).unwrap().len(), 1);

        // `runs` has a single primary row with workspace_id populated, run_start
        // preserved with a non-null arrival ID.
        {
            struct ArrivedRunRow {
                count: i64,
                ws_id: Option<String>,
                run_start: Option<String>,
                claim: Option<String>,
                restarts: u32,
            }
            let conn = store.conn.lock().unwrap();
            let row = conn
                .query_row(
                    "SELECT (SELECT count(*) FROM runs WHERE task_id=?1),
                            workspace_id, run_start, lf_process_id, restarts
                     FROM primary_runs WHERE task_id=?1",
                    [task.as_str()],
                    |row| {
                        Ok(ArrivedRunRow {
                            count: row.get(0)?,
                            ws_id: row.get(1)?,
                            run_start: row.get(2)?,
                            claim: row.get(3)?,
                            restarts: row.get(4)?,
                        })
                    },
                )
                .unwrap();
            assert_eq!(row.count, 1);
            assert!(
                row.ws_id.is_some(),
                "workspace placement must precede run admission"
            );
            assert_eq!(row.run_start, graph.run_start);
            assert!(
                row.claim.is_some(),
                "run_start must mint an arrival ID when by is None"
            );
            assert_eq!(row.restarts, 0);
        }
        assert!(store
            .moved_run_awaiting_continuation(&task, &move_id, &graph)
            .unwrap());

        // Replaying the same move_id returns the first receipt and leaves mutated state intact.
        store.place_moved_task_auto(&task, None).unwrap();
        let replay = store
            .arrive_moved_task_prepared(&arrival, &me)
            .unwrap()
            .unwrap();
        assert!(replay.already_arrived);
        assert_eq!(replay.receipt, first.receipt);
        assert_eq!(store.task_auto(&task).unwrap(), None);
    }

    #[test]
    fn an_open_receiving_process_does_not_own_the_moved_run() {
        let (_home, store, task) = crate::test_fixture::unowned_task();
        let here = store.saved_local_machine().unwrap().id;
        let laptop = MachineId::new();
        let move_id = MoveId::new();
        let me = ownership(&store, store.task_scope(&task).unwrap());
        let claim = claim_entry(&task, &here, &laptop, &me);
        let graph = sample_graph_record();
        let receiver = loopflow_model::id::LfProcessId::new();
        {
            let conn = store.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO processes(id,trace_id,pid,os_started_at,started_at)
                 VALUES(?1,?2,?3,12345,1)",
                rusqlite::params![
                    receiver,
                    loopflow_model::id::TraceId::new(),
                    std::process::id()
                ],
            )
            .unwrap();
        }
        let arrival = super::MovedTaskArrival {
            task: &task,
            move_id: &move_id,
            from: &laptop,
            ownership_log: &[claim],
            checkout: None,
            paused: None,
            auto: None,
            open_at: None,
            steers: &[],
            graph: Some(&graph),
            by: Some(&receiver),
        };
        store
            .arrive_moved_task_prepared(&arrival, &me)
            .unwrap()
            .unwrap();
        let row = store.task_graph_row(&task).unwrap().unwrap();
        let (_, claim) = row.run.expect("run_start preserved");
        assert_eq!(claim, receiver);
        assert!(row.latest_attempt.is_none());
        assert!(store.local_task_runs().unwrap().is_empty());
        assert!(store
            .moved_run_awaiting_continuation(&task, &move_id, &graph)
            .unwrap());
    }

    #[test]
    fn moved_run_awaiting_continuation_false_after_any_target_progress() {
        let (_home, store, task) = crate::test_fixture::unowned_task();
        let here = store.saved_local_machine().unwrap().id;
        let laptop = MachineId::new();
        let me = ownership(&store, store.task_scope(&task).unwrap());
        let claim = claim_entry(&task, &here, &laptop, &me);
        let graph = sample_graph_record();
        let move_id = MoveId::new();
        let arrival = super::MovedTaskArrival {
            task: &task,
            move_id: &move_id,
            from: &laptop,
            ownership_log: &[claim],
            checkout: None,
            paused: None,
            auto: None,
            open_at: None,
            steers: &[],
            graph: Some(&graph),
            by: None,
        };
        store
            .arrive_moved_task_prepared(&arrival, &me)
            .unwrap()
            .unwrap();
        assert!(store
            .moved_run_awaiting_continuation(&task, &move_id, &graph)
            .unwrap());
        assert!(!store
            .moved_run_awaiting_continuation(&task, &MoveId::new(), &graph)
            .unwrap());

        // Without run_start, never auto-continues.
        let mut no_start = graph.clone();
        no_start.run_start = None;
        assert!(!store
            .moved_run_awaiting_continuation(&task, &move_id, &no_start)
            .unwrap());

        // Paused -> false.
        store
            .begin_task_pause(&task, &Starter::Person { name: None }, vec![])
            .unwrap();
        store.settle_task_pause(&task, false).unwrap();
        assert!(!store
            .moved_run_awaiting_continuation(&task, &move_id, &graph)
            .unwrap());
        store.place_moved_task_pause(&task, None).unwrap();
        assert!(store
            .moved_run_awaiting_continuation(&task, &move_id, &graph)
            .unwrap());

        // Attempt recorded for primary run_id (even after exit) -> false.
        let run_id = store.task_graph_row(&task).unwrap().unwrap().run_id;
        {
            let conn = store.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO run_attempts(lf_process_id,run_id,graph,compiled,task_id,started_at,ended_at)
                 VALUES(?1,?2,'code','{\"name\":\"code\",\"steps\":[]}',?3,1,2)",
                rusqlite::params![loopflow_model::id::LfProcessId::new(), run_id.as_str(), task.as_str()],
            )
            .unwrap();
        }
        assert!(!store
            .moved_run_awaiting_continuation(&task, &move_id, &graph)
            .unwrap());
        {
            let conn = store.conn.lock().unwrap();
            conn.execute(
                "DELETE FROM run_attempts WHERE run_id=?1",
                [run_id.as_str()],
            )
            .unwrap();
        }
        assert!(store
            .moved_run_awaiting_continuation(&task, &move_id, &graph)
            .unwrap());

        // Parked at checkpoint -> false.
        let claim = store.task_graph_row(&task).unwrap().unwrap().run.unwrap().1;
        store
            .arrive_task_graph(
                &task,
                &claim,
                "review",
                Some(crate::test_fixture::breakpoint_handoff(
                    r#"{"id":"lfp_00000000000040008000000000000001","cursor":{"index":1}}"#.into(),
                    "review",
                )),
            )
            .unwrap();
        assert!(!store
            .moved_run_awaiting_continuation(&task, &move_id, &graph)
            .unwrap());

        // Restore untouched arrival, then test ended & moved & abandoned.
        store.place_moved_task_graph(&task, &graph, None).unwrap();
        assert!(store
            .moved_run_awaiting_continuation(&task, &move_id, &graph)
            .unwrap());
        let claim = store.task_graph_row(&task).unwrap().unwrap().run.unwrap().1;
        store
            .arrive_task_graph(&task, &claim, crate::sqlite::task_work::END, None)
            .unwrap();
        assert!(!store
            .moved_run_awaiting_continuation(&task, &move_id, &graph)
            .unwrap());

        store.place_moved_task_graph(&task, &graph, None).unwrap();
        assert!(store
            .moved_run_awaiting_continuation(&task, &move_id, &graph)
            .unwrap());
        let other = MachineId::new();
        let me = ownership(&store, store.task_scope(&task).unwrap());
        store
            .begin_task_move_prepared(&task, &other, &me)
            .unwrap()
            .unwrap();
        assert!(!store
            .moved_run_awaiting_continuation(&task, &move_id, &graph)
            .unwrap());
    }
}
