//! Register named Work and its authored settings.

pub mod recovery;

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::ops::{OpsError, OpsResult};
use crate::store::Store;
use loopflow_model::id::WaveId;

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
