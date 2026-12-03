//! The Machine's configured plan hub and the local command that asks it to sync.
use std::path::Path;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use loopflow_model::durable::{Machine, MachineId};
use loopflow_storage::sqlite::{plan_carriers::CarrierScope, SqliteStore};

use crate::machine::client::Connection;
use crate::machine::wire::ServerOperation;

/// Which plan records the hub carries alongside the repository's tracker.
pub fn scope(repo: &str) -> CarrierScope {
    match crate::config::load_planning_transport(Path::new(repo)) {
        Ok(None) => CarrierScope::Full,
        // An unreadable tracker setting must not transfer its records to the hub.
        Ok(Some(_)) | Err(_) => CarrierScope::LoopflowOnly,
    }
}

/// The Machine that orders this Machine's plan.
pub fn hub(store: &SqliteStore) -> Result<Machine> {
    use crate::store::machines::present;

    let config = crate::config::placement::global_settings_at(&store.home_dir()?)?;
    let local = store.saved_local_machine()?;
    let id = config.hub.clone().unwrap_or_else(|| local.id.clone());
    let saved = if id == local.id {
        Some(local)
    } else {
        store.saved_machine(&id)?
    };
    present(saved, &id, &config)?
        .ok_or_else(|| anyhow!("hub {id} is not an added Machine; run `lf machine add` for it, or `lf machine hub --clear`"))
}

/// The hub's name in a reading on this Machine.
pub fn name(hub: &Machine) -> String {
    if hub.is_local() {
        "this Machine".to_owned()
    } else {
        hub.name()
    }
}

/// `lf machine hub <machine>` selects a peer; `--clear` selects this Machine.
pub fn set_hub(store: &SqliteStore, hub: Option<&MachineId>) -> Result<()> {
    crate::config::placement::write_global(
        &store.home_dir()?,
        &["hub"],
        hub.map(|id| id.as_str().into()),
    )?;
    if hub.is_none() {
        store.forget_carrier()?;
    }
    Ok(())
}

/// Ask the installed Machine server for one exchange. The local socket is the
/// only connection opened here. The local hub already has this plan.
pub fn sync(store: &SqliteStore, directory: &Path) -> Result<()> {
    if hub(store)?.is_local() {
        return Ok(());
    }
    let socket = crate::machine::socket_path()?;
    Connection::open_at(&socket)
        .context("only the Machine server syncs with a hub")?
        .request(ServerOperation::PlanSync {
            directory: Some(directory.to_owned()),
        })?;
    Ok(())
}

/// Best effort: the periodic read also picks up changes to the configured hub.
pub fn wake() {
    if let Ok(socket) = crate::machine::socket_path() {
        let _ = crate::machine::client::hook_request(
            &socket,
            ServerOperation::PlanSync { directory: None },
            Duration::from_millis(250),
        );
    }
}
