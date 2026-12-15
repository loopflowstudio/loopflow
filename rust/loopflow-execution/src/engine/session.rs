//! The `session` namespace: direction for conversations. `steer.send`
//! saves a steer and reports how the Sessions in its scope receive it.

use std::path::Path;

use super::steer::{SteerDelivery, SteerReceipt};
use super::{Error, ErrorCode, Result};
use crate::store::SharedStore;
use loopflow_model::id::SteerId;
use loopflow_storage::sqlite::SqliteStore;
use loopflow_storage::steer::{ScopeAddress, SteerMessage};

/// Whose Sessions a steer reaches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SteerScope<'a> {
    Session(&'a str),
    /// Every Session on the Wave, by name.
    Wave(&'a str),
    /// Every Session of the repository containing the directory.
    Repository,
}

/// Save `message` for `scope`, as `lf steer` does,
/// and return its delivery receipt.
pub async fn steer(
    store: &SharedStore,
    directory: &Path,
    scope: SteerScope<'_>,
    message: SteerMessage<'_>,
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
    let wave;
    let repo;
    let session;
    let address = match scope {
        SteerScope::Session(id) => {
            session = crate::ops::session::session_by_id(store, id)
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
            ScopeAddress::Session(&session.id)
        }
        SteerScope::Wave(name) => {
            wave = crate::work::wave::context::resolve_in(store, directory, Some(name))
                .await
                .map_err(written)?;
            ScopeAddress::Wave(wave.id())
        }
        SteerScope::Repository => {
            let root = crate::repo::discover_repo_root(directory)
                .map_err(written)?
                .unwrap_or_else(|| directory.to_path_buf());
            repo = crate::repository::discover(&root).map_err(written)?;
            ScopeAddress::Repository(&repo)
        }
    };
    let steer = store
        .sqlite
        .save_scope_steer(address, author, message)
        .map_err(written)?;
    Ok(SteerReceipt {
        identifier: None,
        delivery: SteerDelivery::saved(&steer.id, read_delivery(&store.sqlite, &steer.id)),
        steer_id: steer.id,
    })
}

fn written(error: impl Into<anyhow::Error>) -> Error {
    Error::written(&error.into())
}
