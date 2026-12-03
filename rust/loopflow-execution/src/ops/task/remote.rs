//! Portable code requirements for one SSH invocation; no execution state travels.
/// Pushed code requirements for one remote Task invocation.
pub const TASK_SOURCE_ENV: &str = "LF_TASK_SOURCE";
pub(crate) const TASK_SCRATCH_ENV: &str = "LF_TASK_SCRATCH";

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::git::{is_ancestor, ref_exists, rev_parse};
use crate::ops::{OpsError, OpsResult};
use crate::store::Store;
use loopflow_storage::work::task::Task;

use super::{fetch_task_refs, task_error};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskSource {
    pub branch: String,
    pub commit: String,
    pub task_id: loopflow_model::durable::TaskId,
    #[serde(deserialize_with = "loopflow_model::id::deserialize_task_identifier")]
    pub identifier: String,
    #[serde(deserialize_with = "loopflow_model::id::deserialize_uuid_option")]
    pub issue_id: Option<String>,
}

impl TaskSource {
    pub async fn resolve(store: &Store, selector: &str) -> OpsResult<Option<Self>> {
        let Some(task) = store
            .get_task_by_issue(selector)
            .await
            .map_err(task_error)?
        else {
            return Ok(None);
        };
        let Some(worktree) = task.worktree.as_deref() else {
            return Ok(None);
        };
        crate::git::scratch::ScratchDir::resolve(worktree)?.ensure()?;
        if !crate::git::is_clean(worktree)? {
            return Err(task_error(format!("Task {} has uncommitted work on branch {}; commit and push it before running it on another machine", task.identifier, task.branch)));
        }
        let commit = rev_parse(worktree, "HEAD")?;
        require_pushed_code(worktree, &task.identifier, &task.branch, &commit)?;
        Ok(Some(Self {
            branch: task.branch,
            commit,
            task_id: task.id,
            identifier: task.identifier,
            issue_id: task.tracker_id.as_ref().map(|id| id.as_str().to_owned()),
        }))
    }

    pub fn require_pushed(&self, repo: &Path) -> OpsResult<()> {
        require_pushed_code(repo, &self.identifier, &self.branch, &self.commit)
    }

    pub fn require_checkout(&self, task: &Task) -> OpsResult<()> {
        let worktree = task.worktree()?;
        let branch = crate::git::current_branch(worktree)?;
        if branch.as_deref() != Some(&self.branch) || !is_ancestor(worktree, &self.commit, "HEAD")?
        {
            return Err(task_error(format!("Task {} needs branch {} at commit {}; run `lf sync` in {} before continuing; existing work is preserved", self.identifier, self.branch, self.commit, worktree.display())));
        }
        Ok(())
    }
}

/// A remote launch needs the sender's scratch only when its checkout has some.
pub fn launch_scratch(
    selector: &str,
    target: Option<&loopflow_model::durable::MachineId>,
) -> anyhow::Result<Vec<crate::machine::files::MovedFile>> {
    let Some(store) = crate::store::read_existing_registry()? else {
        return Ok(Vec::new());
    };
    let Some(task) = store.sqlite.task_by_issue(selector)? else {
        return Ok(Vec::new());
    };
    if let Some(target) = target {
        if store.sqlite.task_move_arrived_on(&task.id, target)? {
            return Ok(Vec::new());
        }
    }
    task.worktree
        .as_deref()
        .filter(|path| path.join(".git").exists())
        .map(crate::git::scratch::read_scratch)
        .transpose()
        .map(Option::unwrap_or_default)
}

pub(crate) fn source_for_task(issue: &str) -> OpsResult<Option<TaskSource>> {
    if crate::journal::request::active() {
        return Ok(None);
    }
    let Some(value) = std::env::var_os(crate::ops::task::TASK_SOURCE_ENV) else {
        return Ok(None);
    };
    let source: TaskSource = serde_json::from_str(&value.to_string_lossy())
        .map_err(|error| OpsError::Message(format!("invalid SSH Task source: {error}")))?;
    let selector = loopflow_model::id::TaskSelector::parse(issue);
    Ok((selector.matches(&source.identifier)
        || selector.matches(source.task_id.as_str())
        || source
            .issue_id
            .as_deref()
            .is_some_and(|id| selector.matches(id)))
    .then_some(source))
}

pub(super) fn install_launch_scratch(worktree: &Path, already_placed: bool) -> OpsResult<()> {
    let Some(path) = std::env::var_os(TASK_SCRATCH_ENV) else {
        return Ok(());
    };
    let pending = crate::git::git_stdout(
        worktree,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "lf-launch-scratch-pending",
        ],
    )?;
    let pending = PathBuf::from(pending.trim_end_matches('\n'));
    let _lock = crate::config::files::lock(&pending).map_err(task_error)?;
    if !already_placed || pending.try_exists()? {
        // A checkout can already exist on retry after note installation failed.
        std::fs::write(&pending, [])?;
        let file = std::fs::File::open(&path)?;
        let scratch: Vec<crate::machine::files::MovedFile> =
            serde_json::from_reader(std::io::BufReader::new(file)).map_err(task_error)?;
        crate::git::scratch::write_scratch(worktree, &scratch).map_err(task_error)?;
        std::fs::remove_file(pending)?;
    }
    std::fs::remove_file(path)?;
    Ok(())
}

fn require_pushed_code(repo: &Path, issue: &str, branch: &str, commit: &str) -> OpsResult<()> {
    fetch_task_refs(repo)?;
    let remote = format!("refs/remotes/origin/{}", branch);
    if !ref_exists(repo, &remote)? {
        // A checkout with only scratch may still sit on the published base.
        let base = format!(
            "refs/remotes/origin/{}",
            crate::git::get_default_branch(repo)?
        );
        if crate::git::commit_exists(repo, commit)?
            && ref_exists(repo, &base)?
            && is_ancestor(repo, commit, &base)?
        {
            return Ok(());
        }
        return Err(task_error(format!(
            "Task {} branch {} is missing on origin; push it from the source machine first",
            issue, branch
        )));
    }
    if !crate::git::commit_exists(repo, commit)? || !is_ancestor(repo, commit, &remote)? {
        return Err(task_error(format!(
            "Task {} commit {} is missing from origin/{}; push it from the source machine first",
            issue, commit, branch
        )));
    }
    Ok(())
}
