//! Turn Fork: a new child Work whose checkout holds one turn's captured tree.
use anyhow::{anyhow, Context};

use super::task::{
    task_checkout, task_create, task_error, TaskAdoptionOptions, TaskCheckoutOptions,
};
use super::OpsResult;
use crate::git::turn_snapshots;
use loopflow_model::id::LfSessionId;

/// The child Work a fork filed and where its checkout now holds the turn.
#[derive(Debug, serde::Serialize, schemars::JsonSchema)]
pub struct TurnFork {
    pub work: String,
    pub identifier: String,
    pub worktree: std::path::PathBuf,
}

/// File a child of the Session's Work, branch it at the HEAD recorded with the
/// turn's end capture `after_oid`, and restore the captured tree there as
/// uncommitted changes. The source Session, index, and checkout are untouched,
/// and no snapshot commit enters the child's history.
pub fn turn_fork(session: &LfSessionId, after_oid: &str) -> OpsResult<TurnFork> {
    let (source, record_cwd, head) = crate::runtime::block_on(async {
        let store = crate::store::read_existing_registry()
            .map_err(task_error)?
            .map(std::sync::Arc::new)
            .ok_or_else(|| task_error("no Loopflow store exists on this Machine"))?;
        let record = store
            .sqlite
            .session(session.as_str())
            .map_err(task_error)?
            .ok_or_else(|| task_error(format!("Session {session} was not found")))?;
        let known = turn_snapshots::session_turn_diffs(&store.sqlite, &record)
            .map_err(task_error)?
            .iter()
            .any(|diff| diff.after_oid.as_deref() == Some(after_oid));
        if !known {
            return Err(task_error(format!(
                "{after_oid} is not a turn capture of Session {session}"
            )));
        }
        let task = match &record.task_id {
            Some(id) => store.get_task(id).await.map_err(task_error)?,
            None => None,
        }
        .ok_or_else(|| task_error(format!("Session {session} has no Work to fork from")))?;
        let head = turn_snapshots::snapshot_head(&record.cwd, after_oid).map_err(task_error)?;
        Ok((task, record.cwd, head))
    })?;
    let child = task_create(
        &record_cwd,
        None,
        Some(format!("Fork of {}", source.title)),
        None,
        TaskAdoptionOptions::default(),
        Some(source.id.to_string()),
        None,
    )?;
    let child = task_checkout(
        &record_cwd,
        &child.identifier,
        TaskCheckoutOptions {
            start_at: Some(head),
            ..Default::default()
        },
    )?;
    let worktree = child.worktree().map_err(task_error)?;
    turn_snapshots::restore(worktree, after_oid)
        .with_context(|| format!("restoring {after_oid} into {}", worktree.display()))
        .map_err(|error| task_error(anyhow!("{error:#}")))?;
    Ok(TurnFork {
        work: child.id.to_string(),
        identifier: child.identifier.clone(),
        worktree: worktree.clone(),
    })
}
