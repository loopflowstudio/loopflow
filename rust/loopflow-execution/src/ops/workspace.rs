//! Prepare and realize the Machine-local checkout selected by admission.

use std::path::Path;

use crate::git::worktree_name::WorktreeName;
use crate::git::worktrees::{
    plan_branch_placement, PlacementPlan, PlacementStrategy, WorktreeSegment,
};
use crate::git::{fetch, merge_base, ref_exists, rev_parse};
use crate::naming::git_user;
use crate::store::SharedStore;

use super::task::{
    delivery::{local_upstream_base, resolve_upstream_base},
    fetch_task_refs, record_stack_parent, remote, repository_for_task,
    snapshot::git_output_bytes,
    task_error, TaskProcessOptions,
};
use super::{OpsError, OpsResult};
use loopflow_storage::work::task::{
    GithubPr, PrPublication, Task, TaskEventKind, TaskPr, TaskPrId,
};

use loopflow_model::contract::{CiIncident, Landing, PullRequest, Workspace};
use loopflow_model::id::WorkId;
use loopflow_storage::sqlite::run_admission::AdmittedWorkspace;

pub(super) fn project(saved: AdmittedWorkspace) -> anyhow::Result<Workspace> {
    let AdmittedWorkspace {
        ids,
        task,
        pr,
        parent,
        landing,
        incident,
        ..
    } = saved;
    let path = task.worktree()?.to_string_lossy().into_owned();
    let pull_request = pr.map(|pr| PullRequest {
        id: pr.id.clone(),
        phase: pr.phase(),
        number: pr
            .publication
            .as_ref()
            .and_then(|p| p.github.as_ref())
            .map(|p| p.number),
        url: pr
            .publication
            .as_ref()
            .and_then(|p| p.github.as_ref())
            .map(|p| p.url.clone()),
        head_sha: pr
            .publication
            .and_then(|p| p.github)
            .and_then(|p| p.head_sha),
    });
    let landing = landing.map(|l| Landing {
        id: l.id,
        generation: l.generation,
        state: l.state,
        requested_head_sha: l.requested_head_sha,
        sentence: l
            .blocked_reason
            .unwrap_or_else(|| format!("PR #{} landing is {}.", l.pr_number, l.state.as_str())),
    });
    let ci_incident = landing.as_ref().zip(incident).map(
        |(landing, (identity, failed_head_sha, failing_checks))| CiIncident {
            identity,
            landing_id: landing.id.clone(),
            landing_generation: landing.generation,
            failed_head_sha,
            failing_checks,
        },
    );
    Ok(Workspace {
        id: ids.workspace_id,
        work_id: Some(WorkId::parse(task.id.as_str())?),
        repository_id: task.repository_id,
        path,
        branch: task.branch,
        base_commit: task.base_commit,
        stack_parent_work_id: parent
            .as_ref()
            .map(|p| WorkId::parse(p.task_id.as_str()))
            .transpose()?,
        stack_parent_branch: parent.map(|p| p.branch),
        pull_request,
        landing,
        ci_incident,
        primary_run_id: Some(ids.run_id),
        ended_at: None,
    })
}

pub(super) async fn prepare_new_checkout(
    store: &SharedStore,
    main: &Path,
    task: &Task,
    options: &TaskProcessOptions,
    source: Option<&remote::TaskSource>,
) -> OpsResult<TaskPlacement> {
    // A retained provider branch is placement metadata, not another Task.
    let branch = options
        .branch
        .clone()
        .or(source.map(|source| source.branch.clone()))
        .or(store
            .sqlite
            .task_issue_branch(&task.id)
            .map_err(task_error)?);
    prepare_task_placement(store, main, task, branch.as_deref(), options).await
}

const CHECKOUT_LEASE_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

pub(super) async fn restore_task_checkout(
    store: &SharedStore,
    task: &Task,
    recover_from: Option<&str>,
    fetch_from_origin: bool,
) -> OpsResult<()> {
    let repo = crate::git::worktrees::main_repo_root(&repository_for_task(store, task)?)?;
    let worktree = task.worktree()?;
    // Two starts of one Task at the same moment both restore its checkout;
    // the second waits out the first's short hold instead of failing.
    let _lease = crate::git::acquire_worktree_lease_wait(
        &repo,
        worktree,
        "Task checkout",
        CHECKOUT_LEASE_WAIT,
    )?;
    let recovered = recover_from
        .map(|commit| {
            let output = git_output_bytes(
                &repo,
                &[
                    "rev-parse",
                    "--verify",
                    "--end-of-options",
                    &format!("{commit}^{{commit}}"),
                ],
            )?;
            let commit = String::from_utf8_lossy(&output).trim().to_string();
            if crate::git::worktrees::branch_exists(&repo, &task.branch)?
                && rev_parse(&repo, &task.branch)? != commit
            {
                return Err(task_error(
                    "Recovery never replaces an existing Task branch",
                ));
            }
            if worktree.join(".git").try_exists()? && rev_parse(worktree, "HEAD")? != commit {
                return Err(task_error(
                    "Recovery never replaces an existing Task checkout",
                ));
            }
            Ok(commit)
        })
        .transpose()?;
    if worktree.join(".git").try_exists()? {
        return finish_task_checkout(store, task).await;
    }
    validate_checkout_restoration(task, &repo)?;
    let path = worktree.to_string_lossy();
    // --force replaces only the stale registration at this absent exact path.
    // A different registered path was rejected above; no branch is reset.
    if !crate::git::worktrees::branch_exists(&repo, &task.branch)? {
        let remote = format!("refs/remotes/origin/{}", task.branch);
        if fetch_from_origin
            && recovered.is_none()
            && !ref_exists(&repo, &remote)?
            && store
                .active_task_pr(&task.id)
                .await
                .map_err(task_error)?
                .is_some_and(|pr| pr.github().is_some())
        {
            fetch(&repo, "origin", &task.branch)?;
        }
        let base = if let Some(commit) = recovered {
            commit
        } else if ref_exists(&repo, &remote)? {
            remote
        } else {
            if store
                .sqlite
                .task_checkout_ready(&task.id)
                .map_err(task_error)?
            {
                return Err(task_error(format!("Task branch {} is missing locally and remotely; its committed work cannot be recovered from the base alone; use --recover-from COMMIT only after locating its retained history", task.branch)));
            }
            task.base_commit.clone()
        };
        if !crate::git::worktrees::take_ready_checkout(&repo, worktree, &task.branch, &base) {
            git_output_bytes(
                &repo,
                &[
                    "worktree",
                    "add",
                    "--force",
                    "--no-track",
                    "-b",
                    &task.branch,
                    &path,
                    &base,
                ],
            )?;
        }
    } else {
        git_output_bytes(&repo, &["worktree", "add", "--force", &path, &task.branch])?;
    }
    crate::git::mark_lf_created(worktree);
    crate::git::scratch::restore_if_empty(worktree, fetch_from_origin);
    finish_task_checkout(store, task).await
}

pub(super) fn checkout_path_exists(path: &Path) -> std::io::Result<bool> {
    match path.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

pub(super) fn validate_checkout_restoration(task: &Task, repo: &Path) -> OpsResult<()> {
    let worktree = task.worktree()?;
    if checkout_path_exists(worktree)? {
        return Err(task_error(format!(
            "Task checkout path {} is occupied; its contents were preserved",
            worktree.display()
        )));
    }
    let checkouts = crate::git::worktrees::list_worktrees(repo)?;
    let destination = crate::store::canonicalize_with_missing_tail(worktree)?;
    for other in checkouts
        .iter()
        .filter(|entry| entry.branch.as_deref() == Some(&task.branch))
    {
        if crate::store::canonicalize_with_missing_tail(&other.path)? != destination {
            return Err(task_error(format!(
                "Task branch {} is registered at {}; preserve that checkout before restoring {}",
                task.branch,
                other.path.display(),
                worktree.display()
            )));
        }
    }
    Ok(())
}

async fn finish_task_checkout(store: &SharedStore, task: &Task) -> OpsResult<()> {
    crate::git::scratch::ensure(task.worktree()?)?;
    if !store
        .sqlite
        .task_checkout_ready(&task.id)
        .map_err(task_error)?
    {
        store
            .append_task_event(
                &task.id,
                &TaskEventKind::CheckoutReady {
                    branch: task.branch.clone(),
                    base_commit: task.base_commit.clone(),
                },
            )
            .await
            .map_err(task_error)?;
    }
    Ok(())
}

#[derive(Debug)]
pub(super) struct TaskPlacement {
    pub(super) plan: PlacementPlan,
    pub(super) workspace_slug: String,
    pub(super) stack_parent: Option<TaskPr>,
    pub(super) github: Option<GithubPr>,
}

impl TaskPlacement {
    pub(super) fn pr(&self, task_id: &loopflow_model::durable::TaskId) -> TaskPr {
        let now = time::OffsetDateTime::now_utc();
        TaskPr {
            id: TaskPrId::new(),
            task_id: task_id.clone(),
            sequence: 1,
            slug: self.workspace_slug.clone(),
            branch: self.plan.branch.clone(),
            base_commit: self.plan.base_ref.clone(),
            parent_pr_id: self.stack_parent.as_ref().map(|parent| parent.id.clone()),
            publication: self.github.clone().map(|github| PrPublication {
                requested_at: now,
                presentation: None,
                github: Some(github),
                merge: None,
            }),
            merge_commit: None,
            abandoned_at: None,
            ci_observation: None,
            github_observation: None,
            linear_attachment_id: None,
            linear_comment_id: None,
            linear_link_error: None,
            created_at: now,
            updated_at: now,
        }
    }
}

pub(super) fn plan_task_placement(
    main_repo: &Path,
    task: &Task,
    recorded_branch: Option<&str>,
    options: &TaskProcessOptions,
) -> OpsResult<(PlacementPlan, String)> {
    let explicit_segment = options
        .name
        .as_deref()
        .map(WorktreeSegment::parse)
        .transpose()
        .map_err(task_error)?;
    let title = match &explicit_segment {
        Some(segment) => segment.as_str().to_string(),
        None => task
            .title
            .split(|ch: char| !ch.is_ascii_alphanumeric())
            .filter(|word| !word.is_empty())
            .take(3)
            .collect::<Vec<_>>()
            .join("-")
            .to_ascii_lowercase()
            .chars()
            .take(32)
            .collect::<String>()
            .trim_end_matches('-')
            .to_string(),
    };
    let segment = WorktreeSegment::parse(
        format!("{}-{title}", task.identifier.to_ascii_lowercase()).trim_end_matches('-'),
    )
    .map_err(task_error)?;
    let recorded_branch = recorded_branch.filter(|branch| !branch.is_empty());
    let branch = match recorded_branch {
        Some(branch) => branch.to_string(),
        None => WorktreeName::new(git_user(main_repo)?, segment.clone())
            .expect("git_user returns a nonempty branch-safe author")
            .branch(),
    };
    let segment = explicit_segment.unwrap_or(segment);
    let workspace_slug = segment.as_str().to_string();
    let plan = plan_branch_placement(main_repo, segment, Some(&branch))?;
    if recorded_branch.is_none() && plan.strategy != PlacementStrategy::Create {
        return Err(task_error(format!(
            "branch {} already exists; choose another workspace name with --name",
            plan.branch
        )));
    }
    // Plan without touching an occupied checkout; restoration consumes the saved placement.
    if plan.strategy != PlacementStrategy::UseExistingWorktree && plan.worktree_path.try_exists()? {
        return Err(task_error(format!(
            "worktree path already exists: {}",
            plan.worktree_path.display()
        )));
    }
    Ok((plan, workspace_slug))
}

pub(super) async fn prepare_task_placement(
    store: &SharedStore,
    main_repo: &Path,
    task: &Task,
    recorded_branch: Option<&str>,
    options: &TaskProcessOptions,
) -> OpsResult<TaskPlacement> {
    options.validate_directive(None)?;
    let recorded_branch = recorded_branch.filter(|branch| !branch.is_empty());
    if !options.from_last_fetch {
        fetch_task_refs(main_repo)?;
    }
    let (plan, workspace_slug) = plan_task_placement(main_repo, task, recorded_branch, options)?;
    let stack_parent = match options.stack_on.as_deref() {
        Some(requested) => {
            let (parent, note) = record_stack_parent(store, main_repo, task, requested).await?;
            if let Some(note) = note {
                eprintln!("Task {} stacks on {requested}: {note}.", task.identifier);
            }
            Some(parent)
        }
        None => None,
    };
    let observe_pr = recorded_branch.is_some() || plan.strategy != PlacementStrategy::Create;
    prepare_placement(
        main_repo,
        plan,
        workspace_slug,
        stack_parent,
        observe_pr,
        !options.from_last_fetch,
    )
}

pub(super) fn prepare_placement(
    main_repo: &Path,
    mut plan: PlacementPlan,
    workspace_slug: String,
    stack_parent: Option<TaskPr>,
    observe_pr: bool,
    fetch: bool,
) -> OpsResult<TaskPlacement> {
    let mut base_commit = match &stack_parent {
        Some(parent) => {
            let base_ref = format!("origin/{}", parent.branch);
            rev_parse(main_repo, &base_ref).map_err(|error| {
                task_error(format!("failed to resolve task base {base_ref}: {error}"))
            })?
        }
        None if fetch => resolve_upstream_base(main_repo, &plan.base_ref)?.1,
        None => local_upstream_base(main_repo, &plan.base_ref)?.1,
    };
    // An unreadable PR (no GitHub login on this Machine, an origin GitHub
    // does not host) leaves the checkout without one; a later sync finds it.
    let found = observe_pr
        .then(|| {
            super::pr::branch_pr(main_repo, &plan.branch).unwrap_or_else(|error| {
                tracing::warn!(branch = %plan.branch, %error, "PR unread for the Task checkout");
                None
            })
        })
        .flatten();
    let github = found
        .map(|pr| {
            Ok::<_, OpsError>(GithubPr {
                number: u32::try_from(pr.number).map_err(task_error)?,
                url: pr.url,
                head_sha: pr.head_sha,
            })
        })
        .transpose()?;
    if plan.strategy != PlacementStrategy::Create {
        let branch_ref = if ref_exists(main_repo, &format!("refs/heads/{}", plan.branch))? {
            format!("refs/heads/{}", plan.branch)
        } else {
            format!("refs/remotes/origin/{}", plan.branch)
        };
        base_commit = merge_base(main_repo, &base_commit, &branch_ref).map_err(task_error)?;
    }
    // Provider creation can yield while another fetch advances the branch.
    // Place the checkout on the same commit recorded by its placement.
    plan.base_ref = base_commit;
    Ok(TaskPlacement {
        plan,
        workspace_slug,
        stack_parent,
        github,
    })
}
