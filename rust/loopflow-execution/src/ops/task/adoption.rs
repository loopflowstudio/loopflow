//! Adopt existing work without touching its files, input, or provider attachment.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::git::worktrees::{PlacementPlan, PlacementStrategy};
use crate::ops::session::{checkout_scope, SessionTarget};
use crate::ops::OpsResult;
use crate::session::{LfSession, PrimaryScope};
use crate::store::{PlanningLocks, SharedStore};
use loopflow_model::durable::TaskId;
use loopflow_storage::work::task::{NewTask, Task};

use super::{task_error, TaskPlacement};

#[derive(Debug, Clone, Default)]
pub struct TaskAdoptionOptions {
    pub session: Option<String>,
    pub worktree: Option<PathBuf>,
}

#[derive(Debug, Default)]
pub struct Source {
    pub task: Option<Task>,
    checkout: Option<PathBuf>,
    explicit_checkout: bool,
    pub(super) session: Option<LfSession>,
    // Serialize source resolution and the local commit, including concurrent retries.
    _admission: Vec<Arc<std::fs::File>>,
}

impl Source {
    /// The conversation adopted work brings: the selected Session, else the
    /// last eligible one opened in an explicitly adopted checkout.
    pub(super) fn conversation(
        &self,
        store: &SharedStore,
        task: &TaskId,
    ) -> OpsResult<Option<LfSession>> {
        match (&self.session, &self.checkout) {
            (Some(session), _) => Ok(Some(session.clone())),
            (None, Some(root)) if self.explicit_checkout => store
                .sqlite
                .checkout_conversation(root, Some(task))
                .map_err(task_error),
            (None, _) => Ok(None),
        }
    }
}

pub(super) async fn resolve_source(
    store: &SharedStore,
    repo: &Path,
    options: &TaskAdoptionOptions,
) -> OpsResult<Source> {
    let selected = match &options.session {
        Some(id) => Some(
            crate::ops::session::session_by_id(store, id)
                .await
                .map_err(task_error)?
                .ok_or_else(|| task_error(format!("Session {id} was not found on this Machine")))?,
        ),
        None => None,
    };
    resolve_checkout(store, repo, selected, options.worktree.as_deref(), None).await
}

async fn resolve_checkout(
    store: &SharedStore,
    repo: &Path,
    mut selected: Option<LfSession>,
    worktree: Option<&Path>,
    target: Option<&TaskId>,
) -> OpsResult<Source> {
    let Some(cwd) = worktree.or_else(|| selected.as_ref().map(|session| session.cwd.as_path()))
    else {
        // Plain creation never adopts the caller's checkout or conversation.
        return Ok(Source::default());
    };
    let main = crate::repository::discover(repo).map_err(task_error)?;
    let root = crate::git::worktree_root(cwd).map_err(task_error)?;
    if crate::repository::discover(&root).map_err(task_error)? != main {
        return Err(task_error(
            "The selected work belongs to another repository; run promotion there",
        ));
    }
    if let Some(session) = &selected {
        let session_root = crate::git::worktree_root(&session.cwd).map_err(task_error)?;
        if session_root != root {
            return Err(task_error("The Session and worktree are different checkouts; select the Session's existing checkout"));
        }
        if !session.interactive || session.completed_at.is_some() {
            return Err(task_error(
                "Select an unfinished interactive Session to become the Task conversation",
            ));
        }
    }
    let admission = store
        .lock_checkout_roots(vec![root.clone()])
        .await
        .map_err(task_error)?;
    if let Some(session) = &selected {
        // A bind can have completed while checkout admission was being acquired.
        let current = store
            .session(&session.id)
            .await
            .map_err(task_error)?
            .ok_or_else(|| task_error("Session disappeared before promotion"))?;
        if current.cwd != session.cwd {
            return Err(task_error(
                "Session workspace changed before promotion; retry",
            ));
        }
        selected = Some(current);
    }
    let scope = checkout_scope(store, &root, SessionTarget::Context)
        .await
        .map_err(task_error)?;
    let (mut checkout, mut checkout_task) = match scope {
        Some(PrimaryScope::Task(id)) => (Some(root), Some(id)),
        None => (Some(root), None),
        Some(PrimaryScope::Repository(_) | PrimaryScope::Named(_)) => {
            if worktree.is_some() {
                return Err(task_error("This checkout is shared by its repository or Wave; select a Session without --worktree, or use an unassociated linked checkout"));
            }
            (None, None)
        }
        Some(scope) => {
            return Err(task_error(format!(
                "Unsupported conversation scope: {scope:?}"
            )))
        }
    };
    let session_task = selected
        .as_ref()
        .and_then(|session| session.task_id.as_ref());
    if let (Some(owner), Some(session_task)) = (&checkout_task, session_task) {
        if owner != session_task {
            if worktree.is_none() && target == Some(session_task) {
                // Re-selecting a Session already assigned to `target` keeps its
                // directory without touching the other Task's checkout.
                checkout = None;
                checkout_task = None;
            } else {
                return Err(task_error("The Session and checkout belong to different Tasks; permanent bindings are unchanged"));
            }
        }
    }
    let task = match session_task.or(checkout_task.as_ref()) {
        Some(id) => Some(
            store
                .get_task(id)
                .await
                .map_err(task_error)?
                .ok_or_else(|| task_error("The selected work's Task is unavailable"))?,
        ),
        None => None,
    };
    Ok(Source {
        task,
        checkout,
        explicit_checkout: worktree.is_some(),
        session: selected,
        _admission: admission,
    })
}

pub async fn save(
    store: &SharedStore,
    main: &Path,
    id: TaskId,
    creation: Option<(NewTask, Option<loopflow_model::id::WaveId>)>,
    source: Source,
    acquisition: Option<Arc<PlanningLocks>>,
    receipt: Option<loopflow_storage::sqlite::creation::TaskCreationRecord>,
) -> OpsResult<Task> {
    if let Some(task) = source.task.as_ref().filter(|task| task.id != id) {
        return Err(super::refused(format!(
            "The selected work already belongs to {}; ownership is unchanged",
            task.identifier
        )));
    }
    let existing = store.get_task(&id).await.map_err(task_error)?;
    if let Some(task) = &existing {
        if super::repository_for_task(store, task)? != main {
            return Err(super::refused(
                "The Task belongs to another repository; its ownership is unchanged",
            ));
        }
        if source.explicit_checkout
            && task
                .worktree
                .as_ref()
                .is_some_and(|path| Some(path) != source.checkout.as_ref())
        {
            return Err(task_error(format!(
                "{} already has a different checkout; its work is unchanged",
                task.identifier
            )));
        }
    }
    let placement = match (
        &source.checkout,
        existing.as_ref().and_then(|task| task.worktree.as_ref()),
    ) {
        (Some(root), None)
            if existing.is_none()
                || !store
                    .task_state(&id)
                    .await
                    .map_err(task_error)?
                    .is_terminal() =>
        {
            let prepared = prepare(main, root)?;
            Some((root.clone(), prepared.pr(&id)))
        }
        _ => None,
    };
    // No checkout restoration here: the selected files and branch already exist.
    let task = store
        .promote_task(
            &id,
            creation,
            placement,
            source.session,
            acquisition,
            receipt,
        )
        .await
        .map_err(super::ownership_error)?;
    drop(source._admission);
    Ok(task)
}

fn prepare(main: &Path, root: &Path) -> OpsResult<TaskPlacement> {
    let branch = crate::git::current_branch(root)?.ok_or_else(|| {
        task_error("Promotion needs a named branch; create a branch at the current commit first")
    })?;
    let plan = PlacementPlan {
        base_ref: crate::git::get_default_branch(main)?,
        branch,
        worktree_path: root.to_path_buf(),
        strategy: PlacementStrategy::UseExistingWorktree,
    };
    let slug = root
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| task_error("Worktree has no UTF-8 name"))?
        .to_owned();
    super::prepare_placement(
        main,
        plan,
        slug,
        None,
        crate::git::worktrees::github_repo_nwo(main).is_some(),
        true,
    )
}

/// Bind and select one existing conversation through the adoption transaction.
pub async fn bind_session(store: &SharedStore, session: &LfSession, task: &Task) -> OpsResult<()> {
    super::check_execution_ownership(store, task)?;
    let repo = super::repository_for_task(store, task)?;
    let source =
        resolve_checkout(store, &repo, Some(session.clone()), None, Some(&task.id)).await?;
    let acquisition = match &task.wave_id {
        Some(wave) => Some(crate::ops::planning_sync::lock_wave_planning(wave).await?),
        None => None,
    };
    let checkout = source.checkout.clone();
    let task = save(
        store,
        &repo,
        task.id.clone(),
        None,
        source,
        acquisition,
        None,
    )
    .await?;
    crate::journal::request::diagnostic(format_args!(
        "Binding {} to {} ({}). Permanent.",
        session.id, task.identifier, task.title
    ));
    if let Some(worktree) = task.worktree.as_ref() {
        let root = worktree.canonicalize().unwrap_or_else(|_| worktree.clone());
        if checkout.as_ref() != Some(&root) {
            crate::journal::request::diagnostic(format_args!(
                "Conversation stays in {}; {}'s checkout is {}.",
                session.cwd.display(),
                task.identifier,
                worktree.display()
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
