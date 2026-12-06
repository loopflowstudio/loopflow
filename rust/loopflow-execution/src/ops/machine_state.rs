//! This Machine's execution readings, derived from its store in one snapshot
//! and never kept as a separate queue.

use loopflow_model::contract::{CheckpointAddressee, ReadyItem, ReadyItemKind, ReadyList};
use loopflow_model::durable::MachineRef;
use loopflow_model::id::WorkId;
use loopflow_storage::sqlite::SqliteStore;

/// What waits for the person on this Machine, from its store.
pub fn ready() -> anyhow::Result<ReadyList> {
    let path = crate::store::database_path_from_env()?;
    ready_list(&crate::store::opening::open_read_only_validated(&path)?)
}

/// What waits for the person here. A checkpoint addressed to an open
/// parent's Session stays with that Session and off this list.
pub fn ready_list(store: &SqliteStore) -> anyhow::Result<ReadyList> {
    let machine = crate::store::machines::local_machine(store)?;
    let items = store
        .waiting_checkpoints()?
        .into_iter()
        .filter(|waiting| waiting.checkpoint.addressee == CheckpointAddressee::Person)
        .map(|waiting| {
            let checkpoint = waiting.checkpoint;
            Ok(ReadyItem {
                key: format!(
                    "checkpoint:{}:{}",
                    checkpoint.stop_id, checkpoint.generation
                ),
                work_id: Some(WorkId::parse(waiting.work.as_str())?),
                sentence: format!("{} is waiting for your answer.", checkpoint.question),
                kind: ReadyItemKind::Checkpoint { checkpoint },
            })
        })
        .collect::<anyhow::Result<_>>()?;
    Ok(ReadyList {
        machine: MachineRef {
            id: Some(machine.id),
            label: machine.label,
        },
        observed_at: loopflow_storage::rows::now_unix(),
        items,
    })
}
