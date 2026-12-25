//! The Machine's configured plan hub and the local command that asks it to sync.
use std::path::Path;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use loopflow_model::durable::{Machine, MachineId};
use loopflow_storage::sqlite::SqliteStore;

use crate::machine::client::Connection;
use crate::machine::wire::ServerOperation;

/// Whether this checkout's Machine talks to the tracker. A rental learns its
/// hub from its first replica request; a spoke can select one while offline.
pub fn carries_tracker(store: &SqliteStore, repo: &str) -> Result<bool> {
    if let Some(hub) = crate::config::placement::global_settings_at(&store.home_dir()?)?.hub {
        if hub != store.saved_local_machine()?.id {
            return Ok(false);
        }
    }
    Ok(!store.has_plan_hub(repo)?)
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
    let local = store.saved_local_machine()?.id;
    let hub = hub.filter(|id| **id != local);
    crate::config::placement::write_global(
        &store.home_dir()?,
        &["hub"],
        hub.map(|id| id.as_str().into()),
    )?;
    if let Some(hub) = hub {
        for repo in store.repository_paths()? {
            let repo = repo.to_string_lossy();
            if let Some(repository) = store.repository_id(&repo)? {
                store.select_carrier(
                    &repo,
                    &loopflow_model::plan::SyncScope::repository(repository),
                    hub.as_str(),
                )?;
            }
        }
    } else {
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
        let _ = crate::machine::client::ask(
            &socket,
            crate::machine::client::identity("cli", "lf"),
            ServerOperation::PlanSync { directory: None },
            Duration::from_millis(250),
        );
    }
}
