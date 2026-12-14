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

/// What happened to the authored files on the main checkout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum AuthoredFiles {
    Committed { commit: String },
    Unchanged,
    Uncommitted { reason: String },
}

/// Receipt for creating a Wave in Desktop. `summary`
/// holds what is left to do after the add, one sentence per line; empty when
/// nothing is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WaveAdded {
    pub id: WaveId,
    pub name: String,
    pub created: bool,
    pub main_checkout: PathBuf,
    pub files: AuthoredFiles,
    pub summary: Vec<String>,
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
        files: AuthoredFiles::Unchanged,
        summary: Vec::new(),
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

/// Commit the repository configuration selected by tracker connection.
pub(crate) fn commit_authored(main: &Path, paths: &[String], message: &str) -> AuthoredFiles {
    let mut status = vec!["status", "--porcelain", "--"];
    status.extend(paths.iter().map(String::as_str));
    match crate::git::git_stdout(main, &status) {
        Ok(changes) if changes.trim().is_empty() => return AuthoredFiles::Unchanged,
        Ok(_) => {}
        Err(error) => {
            return AuthoredFiles::Uncommitted {
                reason: error.to_string(),
            }
        }
    }
    if crate::git::git_stdout(main, &["symbolic-ref", "-q", "HEAD"]).is_err() {
        return AuthoredFiles::Uncommitted {
            reason: format!("{} is not on a branch", main.display()),
        };
    }
    match crate::ops::commit_selected(main, paths, Some(message))
        .map_err(lifecycle_error)
        .and_then(|()| {
            crate::git::git_stdout(main, &["rev-parse", "HEAD"]).map_err(lifecycle_error)
        }) {
        Ok(commit) => AuthoredFiles::Committed {
            commit: commit.trim().to_string(),
        },
        // A concurrent lifecycle command may have committed the same files.
        Err(_) if crate::git::git_stdout(main, &status).is_ok_and(|s| s.trim().is_empty()) => {
            AuthoredFiles::Unchanged
        }
        Err(error) => AuthoredFiles::Uncommitted {
            reason: error.to_string(),
        },
    }
}
