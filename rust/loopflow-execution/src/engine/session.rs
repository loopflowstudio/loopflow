//! The `session` namespace: direction for conversations. `session.steer`
//! saves a steer and reports how the Sessions in its scope receive it.

use std::path::Path;

use super::steer::{SteerDelivery, SteerReceipt};
use super::{Error, ErrorCode, Result};
use crate::store::SharedStore;
use loopflow_model::id::SteerId;
use loopflow_storage::sqlite::SqliteStore;
use loopflow_storage::steer::SteerDeliveryMode;

/// Whose Sessions a steer reaches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SteerScope<'a> {
    Session(&'a str),
    /// Every Session on the Wave, by name.
    Wave(&'a str),
    /// Every Session of the repository containing the directory.
    Repository,
}

/// `session.steer`: save `message` for `scope`, as `lf steer` does,
/// and return its delivery receipt.
pub async fn steer(
    store: &SharedStore,
    directory: &Path,
    scope: SteerScope<'_>,
    message: &str,
    delivery: SteerDeliveryMode,
    participant: Option<&str>,
    read_delivery: impl FnOnce(&SqliteStore, &SteerId) -> anyhow::Result<SteerDelivery>,
) -> Result<SteerReceipt> {
    let local;
    let author = match participant {
        Some(participant) => participant,
        None => {
            local = crate::config::participant_name_in(directory).map_err(written)?;
            local.as_deref().unwrap_or("attribution unresolved")
        }
    };
    let steer = match scope {
        SteerScope::Session(id) => {
            let session = crate::ops::session::session_by_id(store, id)
                .await
                .map_err(written)?
                .ok_or_else(|| {
                    Error::new(ErrorCode::NotFound, format!("Session {id} not found"))
                        .with(serde_json::json!({ "session": id }))
                })?;
            if !session.interactive
                && crate::ops::session::ended_at(&store.sqlite, &session)
                    .map_err(written)?
                    .is_some()
            {
                let mut message =
                    format!("Session {} has ended and reads no more steers", session.id);
                if let Some(task) = &session.task_id {
                    let name = store
                        .sqlite
                        .task(task)
                        .map_err(written)?
                        .map_or_else(|| task.to_string(), |task| task.identifier);
                    message.push_str(&format!("; `lf steer {name}` reaches its Task's next step"));
                }
                return Err(Error::new(ErrorCode::Invalid, message)
                    .with(serde_json::json!({ "session": session.id })));
            }
            store
                .sqlite
                .save_session_steer(&session.id, author, message, delivery)
                .map_err(written)
        }
        SteerScope::Wave(wave) => {
            crate::steer::save_steer(store, directory, wave, author, message, delivery)
                .await
                .map_err(written)
        }
        SteerScope::Repository => {
            let root = crate::repo::discover_repo_root(directory)
                .map_err(written)?
                .unwrap_or_else(|| directory.to_path_buf());
            let repo = crate::repository::discover(&root).map_err(written)?;
            store
                .sqlite
                .save_repository_steer(&repo, author, message, delivery)
                .map_err(written)
        }
    }?;
    Ok(SteerReceipt {
        identifier: None,
        delivery: SteerDelivery::saved(&steer.id, read_delivery(&store.sqlite, &steer.id)),
        steer_id: steer.id,
    })
}

fn written(error: impl Into<anyhow::Error>) -> Error {
    Error::written(&error.into())
}
