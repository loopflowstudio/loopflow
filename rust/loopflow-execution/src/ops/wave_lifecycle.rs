//! Register named Work and its authored settings.

pub mod recovery;

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::ops::{OpsError, OpsResult};
use crate::store::Store;
use loopflow_model::id::WaveId;
use loopflow_storage::sqlite::tracker_actions::ActionOwner;

fn lifecycle_error(message: impl ToString) -> OpsError {
    OpsError::Message(message.to_string())
}

/// Receipt for registering a Wave.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WaveAdded {
    pub id: WaveId,
    pub name: String,
    pub created: bool,
    pub main_checkout: PathBuf,
}

/// Register a Wave and save its brief.
pub async fn add(repo: &Path, name: &str, objective: Option<&str>) -> OpsResult<WaveAdded> {
    add_with_tracker(repo, name, objective, false).await
}

pub async fn add_with_tracker(
    repo: &Path,
    name: &str,
    objective: Option<&str>,
    project: bool,
) -> OpsResult<WaveAdded> {
    let store = super::planning_sync::planning_store().await?;
    let main = crate::repository::discover(repo).map_err(lifecycle_error)?;
    let added = {
        let _lifecycle = recovery::lock_async(main.as_path()).await?;
        add_local(&store, main.as_path(), name, objective).await?
    };
    sync_wave_project(&store, &main.to_string(), &added.id).await?;
    if project {
        super::tracker::create_wave_project(&store, &added.main_checkout, &added.id).await?;
    }
    Ok(added)
}

/// Save the area and its brief under the caller's lifecycle lock.
pub(crate) async fn add_local(
    store: &Store,
    main: &Path,
    name: &str,
    objective: Option<&str>,
) -> OpsResult<WaveAdded> {
    let locator = crate::work::wave::discover(main, name).map_err(lifecycle_error)?;
    let (id, created) = crate::work::wave::bootstrap::ensure_named_wave(
        &store.sqlite,
        &main.to_string_lossy(),
        locator.slug(),
        objective.map(str::trim).filter(|text| !text.is_empty()),
    )
    .map_err(lifecycle_error)?;
    let wave = store
        .get_wave(&id)
        .await
        .map_err(lifecycle_error)?
        .ok_or_else(|| lifecycle_error("saved Wave is missing"))?;
    Ok(WaveAdded {
        id,
        name: wave.slug().to_owned(),
        created,
        main_checkout: main.to_path_buf(),
    })
}

async fn sync_wave_project(store: &Store, repo: &str, wave: &WaveId) -> OpsResult<()> {
    let project = store.sqlite.wave_project(wave).map_err(lifecycle_error)?;
    super::planning_sync::sync_after_save(store, repo, Some(&ActionOwner::Project(project))).await;
    Ok(())
}

/// Register the authored Wave directories of `repo`'s main checkout that the
/// planning store does not know yet. Desktop lists only what the store knows, so
/// this runs when a repository joins the portfolio or all its Waves are connected
/// to Linear. A directory of a removed Wave stays removed.
pub async fn register_authored(repo: &Path) -> OpsResult<()> {
    let main = crate::repository::discover(repo).map_err(lifecycle_error)?;
    let store = super::planning_sync::planning_store().await?;
    crate::work::wave::bootstrap::register_authored_waves(&store.sqlite, &main.to_string())
        .map_err(lifecycle_error)
}
