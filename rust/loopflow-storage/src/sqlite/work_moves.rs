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
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::rows::now_unix;
use crate::{StoreError, StoreResult};
use loopflow_model::durable::{MachineId, MoveId, OwnershipEntryId, TaskId};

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
    pub work_id: TaskId,
    pub from_machine_id: MachineId,
    pub to_machine_id: MachineId,
    pub at: i64,
}

impl SqliteStore {
    /// The move stopped the Work's Graph: keep it, so carrying on leaving
    /// continues the step it stopped.
    pub fn record_move_stopped(&self, task: &TaskId, stopped: &str) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "UPDATE work_moves SET stopped=?2 WHERE work_id=?1 AND state='leaving'",
            params![task.as_str(), stopped],
        )?;
        Ok(())
    }

    /// The leaving move was sent as `packet`. It stays one move, as old as
    /// when it began; a repeat of a sent move returns its packet instead.
    pub fn record_move_sent(&self, task: &TaskId, packet: &str) -> StoreResult<()> {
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
    pub fn record_move_checked(&self, task: &TaskId, from: &MachineId) -> StoreResult<()> {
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
    pub fn task_move_check(&self, task: &TaskId) -> StoreResult<Option<MoveCheck>> {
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
    pub fn record_arrival_here(
        &self,
        task: &TaskId,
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
        task: &TaskId,
        to: &MachineId,
    ) -> StoreResult<Option<ArrivalReceipt>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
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

    /// The source can still include a new pause until its move is sent.
    pub fn task_is_leaving(&self, task: &TaskId) -> StoreResult<bool> {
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
    pub fn task_move_in_flight(&self, task: &TaskId) -> StoreResult<Option<MoveInFlight>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let read = conn.savepoint()?;
        move_in_flight_in(&read, task)
    }
}

fn decode_receipt(json: &str) -> StoreResult<ArrivalReceipt> {
    serde_json::from_str(json)
        .map_err(|error| StoreError::InvalidData(format!("arrival receipt: {error}")))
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
    task: &TaskId,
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

fn current_claim(conn: &Connection, task: &TaskId, claim: &OwnershipEntryId) -> StoreResult<bool> {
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
    use loopflow_model::durable::{MachineId, MoveId, TaskId};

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

    fn sent_to(store: &crate::sqlite::SqliteStore, task: &TaskId, to: &MachineId) -> MoveId {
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
        task: &TaskId,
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
}
