//! The Machine's configured plan hub and the local command that asks it to sync.
use std::path::Path;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use loopflow_model::durable::Machine;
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

/// The Machine this one exchanges its plan with; `None` on a Machine with no
/// hub or that is its own hub.
pub fn hub(store: &SqliteStore) -> Result<Option<Machine>> {
    let config = crate::config::placement::global_settings_at(&store.home_dir()?)?;
    let Some(id) = config.hub else {
        return Ok(None);
    };
    if crate::store::machines::local_machine(store)?.id == id {
        return Ok(None);
    }
    crate::store::machines::machine_by_id(store, &id)?
        .map(Some)
        .ok_or_else(|| anyhow!("hub {id} is not an added Machine; run `lf machine add` for it, or `lf machine hub --clear`"))
}

/// `lf machine hub <machine>` and `--clear` (`None`). The plan stays on this
/// Machine either way.
pub fn set_hub(
    store: &SqliteStore,
    hub: Option<&loopflow_model::durable::MachineId>,
) -> Result<()> {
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
/// only connection opened here. Repositories without a hub have nothing to send.
pub fn sync(store: &SqliteStore, directory: &Path) -> Result<()> {
    if hub(store)?.is_none() {
        return Ok(());
    }
    let socket = crate::machine::socket_path()?;
    Connection::open_at(&socket)
        .context("Loopflow server is not running; only the Machine server syncs with a hub (run `lf server status` or `lf install server`)")?
        .request(ServerOperation::PlanSync { directory: Some(directory.to_owned()) })?;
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
