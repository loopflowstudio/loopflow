//! Turn Fork: a new child Work whose checkout holds one turn's captured tree.
use anyhow::{anyhow, Context};

use super::task::{
    task_checkout, task_create, task_error, TaskAdoptionOptions, TaskCheckoutOptions,
};
use super::OpsResult;
use crate::git::turn_snapshots;
use crate::work::link::{WorkTarget, WorkUrl};
use loopflow_model::id::{LfSessionId, WorkId};

/// The child Work a fork filed and where its checkout now holds the turn.
#[derive(Debug, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct TurnFork {
    pub work: WorkId,
    pub identifier: String,
    /// The `loopflow://` address that opens the child Work.
    pub url: String,
}

/// File a child of the Session's Work, branch it at the HEAD recorded with the
/// turn's end capture `after_oid`, and restore the captured tree there as
/// uncommitted changes. The source Session, index, and checkout are untouched,
/// and no snapshot commit enters the child's history.
pub fn turn_fork(session: &LfSessionId, after_oid: &str) -> OpsResult<TurnFork> {
    let (source, record_cwd, head, captured_at) = crate::runtime::block_on(async {
        let store = crate::store::read_existing_registry()
            .map_err(task_error)?
            .map(std::sync::Arc::new)
            .ok_or_else(|| task_error("no Loopflow store exists on this Machine"))?;
        let record = store
            .sqlite
            .session(session.as_str())
            .map_err(task_error)?
            .ok_or_else(|| task_error(format!("Session {session} was not found")))?;
        let captured_at = turn_snapshots::session_turn_diffs(&store.sqlite, &record)
            .map_err(task_error)?
            .iter()
            .find(|diff| diff.after_oid.as_deref() == Some(after_oid))
            .map(|diff| diff.recorded_at.0)
            .ok_or_else(|| {
                task_error(format!(
                    "{after_oid} is not a turn capture of Session {session}"
                ))
            })?;
        let task = match &record.task_id {
            Some(id) => store.get_task(id).await.map_err(task_error)?,
            None => None,
        }
        .ok_or_else(|| task_error(format!("Session {session} has no Work to fork from")))?;
        let head = turn_snapshots::snapshot_head(&record.cwd, after_oid).map_err(task_error)?;
        Ok::<_, super::OpsError>((task, record.cwd, head, captured_at))
    })?;
    let child = task_create(
        &record_cwd,
        None,
        Some(format!("Fork of {}", source.title)),
        Some(fork_brief(
            &source.identifier,
            session,
            captured_at,
            after_oid,
            &head,
        )),
        TaskAdoptionOptions::default(),
        Some(source.id.to_string()),
        None,
    )?;
    let child = task_checkout(
        &record_cwd,
        &child.identifier,
        TaskCheckoutOptions {
            start_at: Some(head.clone()),
            ..Default::default()
        },
    )?;
    let worktree = child.worktree().map_err(task_error)?;
    turn_snapshots::restore(worktree, after_oid)
        .with_context(|| format!("restoring {after_oid} into {}", worktree.display()))
        .map_err(|error| task_error(anyhow!("{error:#}")))?;
    let repository = crate::git::worktrees::main_repo_root(&record_cwd)
        .map_err(task_error)?
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .ok_or_else(|| task_error("the repository folder has no readable name"))?;
    Ok(TurnFork {
        work: WorkId::parse(child.id.as_str()).map_err(task_error)?,
        identifier: child.identifier.clone(),
        url: WorkUrl::new(repository, WorkTarget::Task(child.identifier.clone())).to_string(),
    })
}

/// Where a fork came from, kept on the child because the turn's capture ref
/// expires.
fn fork_brief(
    source: &str,
    session: &LfSessionId,
    captured_at: i64,
    after_oid: &str,
    head: &str,
) -> String {
    format!(
        "Forked from {source}, Session {session}, at the turn captured at unix time \
         {captured_at}.\n\nThe checkout starts at {head} with the turn's captured tree \
         ({after_oid}) restored as uncommitted changes.\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_brief_names_where_the_fork_came_from() {
        let session = LfSessionId::from("session_1");
        let brief = fork_brief("LOO-12", &session, 1_700_000_000, "aaaa", "bbbb");
        for part in ["LOO-12", session.as_str(), "1700000000", "aaaa", "bbbb"] {
            assert!(brief.contains(part), "{part} missing from {brief}");
        }
    }
}
