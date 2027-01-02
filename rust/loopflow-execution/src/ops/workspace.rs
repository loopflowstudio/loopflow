//! Prepare and realize the Machine-local checkout selected by admission.

pub mod files;

use std::path::{Path, PathBuf};

use loopflow_model::durable::RepositoryId;
use loopflow_model::id::{WorkId, WorkspaceId};
use loopflow_storage::sqlite::{
    workspaces::{WorkspaceRecord, WorkspaceSyncParent},
    SqliteStore,
};
use sha2::{Digest, Sha256};

use crate::git::worktree_name::WorktreeName;
use crate::git::worktrees::{
    branch_exists, checkout_path_exists, materialize_workspace, plan_branch_placement,
    CheckoutPurpose, PlacementPlan, PlacementStrategy, Worktree, WorktreeBranch, WorktreeOwnership,
    WorktreeSegment,
};
use crate::git::{fetch, merge_base, ref_exists, rev_parse};
use crate::naming::git_user;
use crate::store::SharedStore;

use super::task::{
    delivery::{self, local_upstream_base, resolve_upstream_base, ManagedTask},
    fetch_task_refs, record_stack_parent, remote, repository_for_task, TaskProcessOptions,
};
use super::util::git_output_bytes;
use super::{OpsError, OpsResult};
use loopflow_storage::work::task::{
    GithubPr, PrMergeMode, PrPresentation, PrPublication, Task, TaskEventKind, TaskPr, TaskPrId,
};

use loopflow_model::contract::{
    CiIncident, Landing, PullRequest, RetirementCause, UnixSeconds, Workspace, WorkspaceList,
    WorkspaceRetirement,
};
use loopflow_storage::sqlite::machine_state::{RetirementFacts, WorkspaceFacts};

/// A live Workspace on this Machine: the checkout its ID names.
pub fn live(id: &WorkspaceId) -> anyhow::Result<WorkspaceRecord> {
    let (_, record) = open_live(id)?;
    Ok(record)
}

fn open_live(id: &WorkspaceId) -> anyhow::Result<(SqliteStore, WorkspaceRecord)> {
    let path = crate::store::database_path_from_env()?;
    if path.try_exists()? {
        let store = crate::store::opening::open_read_only_validated(&path)?;
        if let Some(record) = store.live_workspace(id)? {
            return Ok((store, record));
        }
    }
    Err(crate::engine::Error::new(
        crate::engine::ErrorCode::NotFound,
        format!("Workspace {id} was not found"),
    )
    .with(serde_json::json!({ "workspace_id": id }))
    .into())
}

/// Live managed Workspaces on this Machine, optionally scoped to one Work. No Git or GitHub reads.
pub fn list(work: Option<&WorkId>) -> anyhow::Result<WorkspaceList> {
    let path = crate::store::database_path_from_env()?;
    let workspaces = if path.try_exists()? {
        crate::store::opening::open_read_only_validated(&path)?
            .live_workspace_facts(work)?
            .into_iter()
            .map(project)
            .collect::<anyhow::Result<_>>()?
    } else {
        Vec::new()
    };
    Ok(WorkspaceList { workspaces })
}

/// A Workspace as the wire shows it.
pub(super) fn project(facts: WorkspaceFacts) -> anyhow::Result<Workspace> {
    Ok(project_with_repair(facts)?.0)
}

fn repair_sentence(facts: &WorkspaceFacts) -> Option<String> {
    let landing = facts.landing.as_ref()?;
    if landing.state.is_terminal() || landing.blocked_reason.is_some() {
        return None;
    }
    let message = if let Some(wait) = &landing.repair_wait {
        super::pr_landing::repair_wait_message(wait, crate::observe::now())
    } else {
        let (session, since) = facts.incident.as_ref()?.handoff.as_ref()?;
        let elapsed = (crate::observe::now().unix_timestamp() - since).max(0) as u64;
        let duration = super::git_operation::held_for(elapsed);
        format!("repair handed to Session {session} {duration} ago")
    };
    Some(format!("PR #{} {message}.", landing.pr_number))
}

pub(super) fn project_retirement(
    facts: RetirementFacts,
    path: &Path,
) -> anyhow::Result<WorkspaceRetirement> {
    use crate::observe::deadline;
    use crate::output::format_time;
    use RetirementCause::*;

    const REPEATED_FAILURES: u32 = 3;
    let RetirementFacts {
        cause,
        detail,
        due_at,
        retry_at,
        failures,
        selector,
    } = facts;
    let (needs_person, sentence) = match (cause, detail) {
        (None, None) => (
            false,
            match due_at.filter(|due| !deadline(*due)) {
                Some(due) => format!("Checkout is removed after {}.", format_time(due)),
                None => "Checkout is queued for removal on the next cleanup pass.".into(),
            },
        ),
        (Some(Viewed), _) => (
            false,
            "Checkout stays while a terminal for this Work is open.".into(),
        ),
        (Some(Running), Some(detail)) => (
            false,
            format!(
                "Checkout stays while work runs in it: {}.",
                detail.trim_end_matches('.')
            ),
        ),
        (Some(Persistent), _) => (
            false,
            "Checkout is kept because its branch is marked persistent.".into(),
        ),
        (Some(UncommittedChanges), _) => (
            true,
            format!(
                "Checkout has uncommitted changes. Discard them: lf work abandon {selector} --force"
            ),
        ),
        (Some(UnsettledDelivery | UnreadablePr), Some(detail)) => (true, detail),
        (Some(Other), Some(detail)) => {
            let detail = detail.trim_end().trim_end_matches('.');
            if failures >= REPEATED_FAILURES {
                (true, format!(
                    "Cleanup failed {failures} times: {detail}. Inspect {} and save any work. Delete the directory only if it is safe to remove.",
                    path.display()
                ))
            } else {
                let retry = match retry_at.filter(|retry| !deadline(*retry)) {
                    Some(retry) => format!("after {}", format_time(retry)),
                    None => "on the next cleanup pass".into(),
                };
                (
                    false,
                    format!("Cleanup failed: {detail}. Retrying {retry}."),
                )
            }
        }
        _ => anyhow::bail!("Invalid checkout retirement for {}", path.display()),
    };
    Ok(WorkspaceRetirement {
        cause,
        needs_person,
        sentence,
    })
}

pub(super) fn project_with_repair(
    facts: WorkspaceFacts,
) -> anyhow::Result<(Workspace, Option<String>)> {
    let repair = repair_sentence(&facts);
    let WorkspaceFacts {
        retirement,
        workspace,
        pr,
        landing,
        incident,
        primary_run_id,
    } = facts;
    let pull_request = pr.map(|pr| PullRequest {
        id: pr.id.clone(),
        phase: pr.phase(),
        number: pr.github().map(|github| github.number),
        url: pr.github().map(|github| github.url.clone()),
        head_sha: pr.head_sha().map(str::to_owned),
    });
    let landing = landing.map(|l| Landing {
        id: l.id,
        generation: l.generation,
        state: l.state,
        requested_head_sha: l.requested_head_sha,
        sentence: l
            .blocked_reason
            .or_else(|| repair.clone())
            .unwrap_or_else(|| format!("PR #{} landing is {}.", l.pr_number, l.state.as_str())),
    });
    let ci_incident = landing
        .as_ref()
        .zip(incident)
        .map(|(landing, incident)| CiIncident {
            identity: incident.identity,
            landing_id: landing.id.clone(),
            landing_generation: landing.generation,
            failed_head_sha: incident.failed_head_sha,
            failing_checks: incident.failing_checks,
        });
    let retirement = retirement
        .map(|facts| project_retirement(facts, &workspace.path))
        .transpose()?;
    let workspace = Workspace {
        retirement,
        id: workspace.id,
        work_id: workspace.work_id,
        repository: WorkId::from(&workspace.repo_id),
        path: workspace.path.to_string_lossy().into_owned(),
        branch: workspace.branch,
        base_commit: workspace.base_commit,
        stack_parent_work_id: workspace.stack_parent_work_id,
        stack_parent_branch: workspace.stack_parent_branch,
        pull_request,
        landing,
        ci_incident,
        primary_run_id,
        ended_at: workspace.ended_at.map(UnixSeconds),
    };
    Ok((workspace, repair))
}

pub(super) async fn prepare_new_checkout(
    store: &SharedStore,
    main: &Path,
    task: &Task,
    options: &TaskProcessOptions,
    source: Option<&remote::TaskSource>,
) -> OpsResult<TaskPlacement> {
    let branch = options.checkout_branch(main, &store.sqlite, task, source)?;
    prepare_task_placement(store, main, task, branch.as_deref(), options).await
}

const CHECKOUT_LEASE_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

pub(super) enum CheckoutSource<'a> {
    Recorded,
    Prepared(&'a str),
    Recovery(&'a str),
}

impl<'a> CheckoutSource<'a> {
    pub(super) fn prepared(commit: Option<&'a str>) -> Self {
        commit.map_or(Self::Recorded, Self::Prepared)
    }
}

fn branch_tip(repo: &Path, branch: &str) -> OpsResult<Option<String>> {
    let local = crate::git::ref_tip(repo, &format!("refs/heads/{branch}"))?;
    match local {
        Some(_) => Ok(local),
        None => Ok(crate::git::ref_tip(
            repo,
            &format!("refs/remotes/origin/{branch}"),
        )?),
    }
}

async fn recorded_checkout_commit(
    store: &SharedStore,
    repo: &Path,
    task: &WorkId,
    branch: &str,
    base: &str,
    fetch_from_origin: bool,
) -> OpsResult<String> {
    if let Some(commit) = branch_tip(repo, branch)? {
        return Ok(commit);
    }
    if fetch_from_origin
        && store
            .active_task_pr(task)
            .await
            .map_err(OpsError::message)?
            .is_some_and(|pr| pr.github().is_some())
    {
        fetch(repo, "origin", branch)?;
        if let Some(commit) = branch_tip(repo, branch)? {
            return Ok(commit);
        }
    }
    if store
        .sqlite
        .task_checkout_ready(task)
        .map_err(OpsError::message)?
    {
        return Err(OpsError::Message(format!(
            "Task branch {branch} is missing locally and remotely; its committed work cannot be recovered from the base alone; use --recover-from COMMIT only after locating its retained history"
        )));
    }
    Ok(base.to_owned())
}

/// A missing checkout takes up definitions from the commit restoration will use.
pub(super) async fn checkout_commit(
    store: &SharedStore,
    repo: &Path,
    task: &Task,
    placement: Option<&TaskPlacement>,
    fetch_from_origin: bool,
) -> OpsResult<Option<String>> {
    if let Some(placement) = placement {
        return Ok((!placement.plan.worktree_path.join(".git").try_exists()?)
            .then(|| placement.checkout_rev.clone()));
    }
    let worktree = task.worktree()?;
    if worktree.join(".git").try_exists()? {
        return Ok(None);
    }
    validate_checkout_restoration(repo, worktree, &task.branch)?;
    Ok(Some(
        recorded_checkout_commit(
            store,
            repo,
            &task.id,
            &task.branch,
            &task.base_commit,
            fetch_from_origin,
        )
        .await?,
    ))
}

pub(super) async fn stage_moved_task_checkout(
    store: &SharedStore,
    main: &Path,
    task: &Task,
    source: &remote::TaskSource,
) -> OpsResult<(PathBuf, Option<(String, TaskPr)>)> {
    let repo = crate::git::worktrees::main_repo_root(&repository_for_task(store, task)?)?;
    let (worktree, branch, base_commit, checkout_rev, placement) = if task.worktree.is_none() {
        let prepared = prepare_new_checkout(
            store,
            main,
            task,
            &TaskProcessOptions::default(),
            Some(source),
        )
        .await?;
        let pr = prepared.pr(&task.id);
        (
            prepared.plan.worktree_path,
            prepared.plan.branch,
            prepared.plan.base_ref,
            prepared.checkout_rev,
            Some((prepared.workspace_slug, pr)),
        )
    } else {
        let workspace = store
            .sqlite
            .live_task_workspace(&task.id, &task.repository_id)
            .map_err(OpsError::message)?
            .ok_or_else(|| {
                OpsError::Message(format!(
                    "Task {} has no checkout; place it with `lf checkout {}`",
                    task.id, task.id
                ))
            })?;
        let checkout_rev = recorded_checkout_commit(
            store,
            &repo,
            &task.id,
            &workspace.branch,
            &workspace.base_commit,
            true,
        )
        .await?;
        (
            workspace.path,
            workspace.branch,
            workspace.base_commit,
            checkout_rev,
            None,
        )
    };
    stage_worktree_on_disk(
        &store.sqlite,
        &repo,
        &task.repository_id,
        &worktree,
        &branch,
        &base_commit,
        &checkout_rev,
    )?;
    source.require_checkout_at(&worktree)?;
    Ok((worktree, placement))
}

fn stage_worktree_on_disk(
    store: &SqliteStore,
    repo: &Path,
    repository_id: &RepositoryId,
    worktree: &Path,
    branch: &str,
    base_commit: &str,
    checkout_rev: &str,
) -> OpsResult<()> {
    require_selected(store, repo, repository_id)?;
    let _lease = crate::git::acquire_worktree_lease_wait(
        repo,
        worktree,
        "Task checkout",
        CHECKOUT_LEASE_WAIT,
    )?;
    if worktree.join(".git").try_exists()? {
        if crate::git::current_branch(worktree)?.as_deref() != Some(branch)
            || crate::git::worktrees::main_repo_root(worktree)?.canonicalize()?
                != repo.canonicalize()?
        {
            return Err(OpsError::Message(format!(
                "{} no longer holds Task branch {branch}; its contents were preserved",
                worktree.display()
            )));
        }
        crate::git::scratch::ensure(worktree)?;
        return Ok(());
    }
    validate_checkout_restoration(repo, worktree, branch)?;
    let local = crate::git::ref_tip(repo, &format!("refs/heads/{branch}"))?;
    let mode = if local.is_none() {
        WorktreeBranch::New {
            start_point: checkout_rev,
        }
    } else {
        WorktreeBranch::Existing
    };
    let staged = WorkspaceRecord {
        id: WorkspaceId::new(),
        work_id: None,
        repo_id: repository_id.clone(),
        path: worktree.to_path_buf(),
        branch: branch.to_owned(),
        base_commit: base_commit.to_owned(),
        stack_parent_work_id: None,
        stack_parent_branch: None,
        ended_at: None,
    };
    materialize_workspace(
        repo,
        &staged,
        mode,
        CheckoutPurpose::Restore {
            fetch_from_origin: false,
        },
    )?;
    Ok(())
}

pub(super) async fn restore_task_checkout(
    store: &SharedStore,
    task: &Task,
    source: CheckoutSource<'_>,
    fetch_from_origin: bool,
) -> OpsResult<()> {
    let repo = crate::git::worktrees::main_repo_root(&repository_for_task(store, task)?)?;
    let workspace = store
        .sqlite
        .live_task_workspace(&task.id, &task.repository_id)
        .map_err(OpsError::message)?
        .ok_or_else(|| {
            OpsError::Message(format!(
                "Task {} has no checkout; place it with `lf checkout {}`",
                task.id, task.id
            ))
        })?;
    let worktree = &workspace.path;
    let branch = &workspace.branch;
    require_selected(&store.sqlite, &repo, &task.repository_id)?;
    // Two starts of one Task at the same moment both restore its checkout;
    // the second waits out the first's short hold instead of failing.
    let _lease = crate::git::acquire_worktree_lease_wait(
        &repo,
        worktree,
        "Task checkout",
        CHECKOUT_LEASE_WAIT,
    )?;
    let recovered = match source {
        CheckoutSource::Recovery(commit) => {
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
            if branch_exists(&repo, branch)? && rev_parse(&repo, branch)? != commit {
                return Err(OpsError::message(
                    "Recovery never replaces an existing Task branch",
                ));
            }
            if worktree.join(".git").try_exists()? && rev_parse(worktree, "HEAD")? != commit {
                return Err(OpsError::message(
                    "Recovery never replaces an existing Task checkout",
                ));
            }
            Some(commit)
        }
        _ => None,
    };
    if worktree.join(".git").try_exists()? {
        if crate::git::current_branch(worktree)?.as_deref() != Some(branch)
            || crate::git::worktrees::main_repo_root(worktree)? != repo
        {
            return Err(OpsError::Message(format!(
                "{} no longer holds Task branch {branch}; its contents were preserved",
                worktree.display()
            )));
        }
        crate::git::scratch::ensure(worktree)?;
        return finish_task_checkout(store, &task.id, &workspace).await;
    }
    validate_checkout_restoration(&repo, worktree, branch)?;
    let local = crate::git::ref_tip(&repo, &format!("refs/heads/{branch}"))?;
    let base = match (source, recovered, local.as_deref()) {
        (CheckoutSource::Prepared(expected), _, Some(actual)) if expected != actual => {
            return Err(OpsError::Message(format!(
                "Task branch {branch} changed before checkout; retry without resetting the branch"
            )));
        }
        (CheckoutSource::Prepared(commit), _, _) => commit.to_owned(),
        (_, Some(commit), _) => commit,
        (_, _, Some(commit)) => commit.to_owned(),
        _ => {
            recorded_checkout_commit(
                store,
                &repo,
                &task.id,
                branch,
                &workspace.base_commit,
                fetch_from_origin,
            )
            .await?
        }
    };
    let mode = if local.is_none() {
        WorktreeBranch::New { start_point: &base }
    } else {
        WorktreeBranch::Existing
    };
    materialize_workspace(
        &repo,
        &workspace,
        mode,
        CheckoutPurpose::Restore { fetch_from_origin },
    )?;
    finish_task_checkout(store, &task.id, &workspace).await
}

pub(super) fn validate_checkout_restoration(
    repo: &Path,
    worktree: &Path,
    branch: &str,
) -> OpsResult<()> {
    if checkout_path_exists(worktree)? {
        return Err(OpsError::Message(format!(
            "Task checkout path {} is occupied; its contents were preserved",
            worktree.display()
        )));
    }
    let destination = crate::store::canonicalize_with_missing_tail(worktree)?;
    for (path, at) in crate::git::worktrees::list_porcelain(repo)? {
        if at.as_deref() == Some(branch)
            && crate::store::canonicalize_with_missing_tail(&path)? != destination
        {
            return Err(OpsError::Message(format!(
                "Task branch {branch} is registered at {}; preserve that checkout before restoring {}",
                path.display(),
                worktree.display()
            )));
        }
    }
    Ok(())
}

async fn finish_task_checkout(
    store: &SharedStore,
    task: &WorkId,
    workspace: &WorkspaceRecord,
) -> OpsResult<()> {
    if !store
        .sqlite
        .task_checkout_ready(task)
        .map_err(OpsError::message)?
    {
        store
            .append_task_event(
                task,
                &TaskEventKind::CheckoutReady {
                    branch: workspace.branch.clone(),
                    base_commit: workspace.base_commit.clone(),
                },
            )
            .await
            .map_err(OpsError::message)?;
    }
    Ok(())
}

#[derive(Debug)]
pub(super) struct TaskPlacement {
    pub(super) plan: PlacementPlan,
    pub(super) checkout_rev: String,
    pub(super) workspace_slug: String,
    pub(super) stack_parent: Option<TaskPr>,
    pub(super) github: Option<GithubPr>,
}

impl TaskPlacement {
    pub(super) fn pr(&self, task_id: &WorkId) -> TaskPr {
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
    store: &SqliteStore,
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
        .map_err(OpsError::message)?;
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
    .map_err(OpsError::message)?;
    let recorded_branch = recorded_branch.filter(|branch| !branch.is_empty());
    let branch = match recorded_branch {
        Some(branch) => branch.to_string(),
        None => WorktreeName::new(git_user(main_repo)?, segment.clone())
            .expect("git_user returns a nonempty branch-safe author")
            .branch(),
    };
    let segment = explicit_segment.unwrap_or(segment);
    let workspace_slug = segment.as_str().to_string();
    let main = main_repo.canonicalize()?;
    require_selected(store, &main, &task.repository_id)?;
    let plan = managed_plan(
        &store.home_dir().map_err(OpsError::message)?,
        &main,
        Some(&task.repository_id),
        segment,
        Some(&branch),
    )?;
    check_reservation(store, &task.repository_id, &plan, Some(&task.id))?.require_free()?;
    if recorded_branch.is_none() && plan.strategy != PlacementStrategy::Create {
        return Err(OpsError::Message(format!(
            "branch {} already exists; choose another workspace name with --name",
            plan.branch
        )));
    }
    // Plan without touching an occupied checkout; restoration consumes the saved placement.
    if plan.strategy != PlacementStrategy::UseExistingWorktree && plan.worktree_path.try_exists()? {
        return Err(OpsError::Message(format!(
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
    let (mut plan, mut workspace_slug) =
        plan_task_placement(&store.sqlite, main_repo, task, recorded_branch, options)?;
    if !options.from_last_fetch {
        fetch_task_refs(main_repo)?;
        (plan, workspace_slug) =
            plan_task_placement(&store.sqlite, main_repo, task, recorded_branch, options)?;
    }
    let stack_parent = match options.stack_on.as_deref() {
        Some(requested) => {
            let (parent, label, note) =
                record_stack_parent(store, main_repo, task, requested).await?;
            if let Some(note) = note {
                eprintln!("Task {} stacks on {label}: {note}.", task.identifier);
            }
            Some(parent)
        }
        None => None,
    };
    let observe_pr = recorded_branch.is_some() || plan.strategy != PlacementStrategy::Create;
    let mut placement = prepare_placement(
        main_repo,
        plan,
        workspace_slug,
        stack_parent,
        observe_pr,
        !options.from_last_fetch,
    )?;
    if let Some(commit) = &options.start_at {
        if placement.plan.strategy != PlacementStrategy::Create {
            return Err(OpsError::Message(format!(
                "branch {} already exists; it cannot start at {commit}",
                placement.plan.branch
            )));
        }
        // The integration base stays where the stack puts it; only the checkout moves.
        placement.checkout_rev = rev_parse(main_repo, &format!("{commit}^{{commit}}"))
            .map_err(|error| OpsError::Message(format!("failed to resolve {commit}: {error}")))?;
    }
    Ok(placement)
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
                OpsError::Message(format!("failed to resolve task base {base_ref}: {error}"))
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
                number: u32::try_from(pr.number).map_err(OpsError::message)?,
                url: pr.url,
                head_sha: pr.head_sha,
            })
        })
        .transpose()?;
    let checkout_rev = if plan.strategy == PlacementStrategy::Create {
        base_commit.clone()
    } else {
        let commit = branch_tip(main_repo, &plan.branch)?
            .ok_or_else(|| OpsError::Message(format!("Task branch {} is missing", plan.branch)))?;
        base_commit = merge_base(main_repo, &base_commit, &commit).map_err(OpsError::message)?;
        commit
    };
    // Provider creation can yield while another fetch advances the branch.
    // Keep the integration base distinct from the commit the checkout will hold.
    plan.base_ref = base_commit;
    Ok(TaskPlacement {
        plan,
        checkout_rev,
        workspace_slug,
        stack_parent,
        github,
    })
}

fn require_selected(store: &SqliteStore, main: &Path, expected: &RepositoryId) -> OpsResult<()> {
    let selected = store
        .repository_id(&main.to_string_lossy())
        .map_err(OpsError::message)?;
    if selected.as_ref() != Some(expected) {
        if store
            .repository_path(expected)
            .map_err(OpsError::message)?
            .as_deref()
            == Some(main.to_string_lossy().as_ref())
        {
            return Err(crate::engine::Error::conflict(
                loopflow_storage::StoreError::EarlierPlan {
                    address: format!("Checkout {}", main.display()),
                    repository: expected.clone(),
                }
                .to_string(),
            )
            .into());
        }
        return Err(OpsError::Message(format!(
            "Repository {expected} is not selected at {}; use `lf repo path` to find its checkout",
            main.display()
        )));
    }
    Ok(())
}

fn register_checkout(store: &SqliteStore, main: &Path) -> OpsResult<RepositoryId> {
    crate::repository::location::ensure_repository(store, &main.to_string_lossy()).map_err(
        |error| {
            OpsError::Message(format!(
                "{error}; see `lf repo path` and `lf worktree create <name>`"
            ))
        },
    )
}

fn check_checkout_registration(store: &SqliteStore, main: &Path) -> OpsResult<()> {
    if store
        .repository_id(&main.to_string_lossy())
        .map_err(OpsError::message)?
        .is_some()
    {
        return Ok(());
    }
    reject_second_clone(main, || store.repository_paths().map_err(OpsError::message))
}

/// A matching origin can stop automatic placement, but it cannot authorize
/// binding, moving, or adopting the other checkout's Work.
fn reject_second_clone(
    main: &Path,
    other_checkouts: impl FnOnce() -> OpsResult<Vec<PathBuf>>,
) -> OpsResult<()> {
    let Some(origin) = checkout_origin(main) else {
        return Ok(());
    };
    for other in other_checkouts()? {
        if other != main
            && other.join(".git").exists()
            && (matches!(&origin, CheckoutOrigin::Local(path) if path == &other)
                || checkout_origin(&other).as_ref() == Some(&origin))
        {
            return Err(OpsError::Message(format!(
                "{} is a second clone; use the selected checkout at {}. Run `lf repo path` and `lf worktree create <name>` there.",
                main.display(),
                other.display(),
            )));
        }
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
enum CheckoutOrigin {
    Local(PathBuf),
    Remote(String),
}

fn checkout_origin(repo: &Path) -> Option<CheckoutOrigin> {
    let origin = crate::repository::location::clone_origin(repo)?;
    if let Some((owner, name)) = crate::git::worktrees::github_nwo(&origin) {
        return Some(CheckoutOrigin::Remote(
            format!("https://github.com/{owner}/{name}").to_ascii_lowercase(),
        ));
    }
    let local_path = if origin.starts_with("file://") {
        reqwest::Url::parse(&origin).ok()?.to_file_path().ok()?
    } else if !origin.contains(':') || Path::new(&origin).is_absolute() {
        repo.join(&origin)
    } else {
        return Some(CheckoutOrigin::Remote(origin));
    };
    local_path.canonicalize().ok().map(CheckoutOrigin::Local)
}

fn checkout_root(repo: &Path) -> OpsResult<PathBuf> {
    crate::repo::discover_repo_root(repo)
        .map_err(OpsError::message)?
        .ok_or_else(|| OpsError::message("not in a Git checkout"))?
        .canonicalize()
        .map_err(Into::into)
}

fn attached_branch(repo: &Path) -> OpsResult<String> {
    crate::git::current_branch(repo)?.ok_or_else(|| {
        OpsError::message(
            "HEAD is detached; run `git switch -c <branch>` or switch to an existing branch",
        )
    })
}

fn workspace_dir(home: &Path, main: &Path, id: Option<&RepositoryId>) -> OpsResult<PathBuf> {
    let root = crate::config::placement::global_settings_at(home)
        .map_err(OpsError::message)?
        .workspaces_dir
        .as_deref()
        .map(crate::repo::expand_home)
        .transpose()
        .map_err(OpsError::message)?
        .unwrap_or_else(|| home.join("workspaces"));
    let root = crate::store::canonicalize_with_missing_tail(&root)?;
    let basename = main
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("repo");
    let hash = id.map(|id| hex::encode(&Sha256::digest(id.as_str())[..4]));
    let slot = root.join(format!(
        "{basename}-{}",
        hash.as_deref().unwrap_or("<repo-id>")
    ));
    let resolved = crate::store::canonicalize_with_missing_tail(&slot)?;
    if !resolved.starts_with(&root) {
        return Err(OpsError::Message(format!(
            "Workspace directory escapes {}",
            root.display()
        )));
    }
    Ok(resolved)
}

fn ready_path(store: &SqliteStore, main: &Path, repo_id: &RepositoryId) -> OpsResult<PathBuf> {
    let home = store.home_dir().map_err(OpsError::message)?;
    Ok(workspace_dir(&home, main, Some(repo_id))?.join(".ready"))
}

pub(crate) fn prepare_ready(repo: &Path) -> OpsResult<()> {
    let main = crate::git::worktrees::main_repo_root(repo)?.canonicalize()?;
    let store = placement_store()?;
    let id = register_placement(&store, &main)?;
    let ready = ready_path(&store, &main, &id)?;
    if store
        .workspace_at(&ready)
        .map_err(OpsError::message)?
        .is_none()
    {
        crate::git::worktrees::prepare_ready_checkout(&main, &ready);
    }
    Ok(())
}

fn managed_plan(
    home: &Path,
    main: &Path,
    id: Option<&RepositoryId>,
    segment: WorktreeSegment,
    branch: Option<&str>,
) -> OpsResult<PlacementPlan> {
    let slot = workspace_dir(home, main, id)?.join(segment.as_str());
    let mut plan = plan_branch_placement(main, segment, branch, slot.clone())?;
    plan.worktree_path = if plan.strategy == PlacementStrategy::UseExistingWorktree {
        crate::store::canonicalize_with_missing_tail(&plan.worktree_path)?
    } else {
        if slot
            .symlink_metadata()
            .is_ok_and(|meta| meta.file_type().is_symlink())
        {
            return Err(OpsError::Message(format!(
                "Workspace path {} is a symlink",
                slot.display()
            )));
        }
        slot
    };
    Ok(plan)
}

// Only an implicit launch may choose another name. Lookup failures remain errors.
enum Slot {
    Free(Option<WorkspaceRecord>),
    Blocked(String),
}

impl Slot {
    fn require_free(self) -> OpsResult<Option<WorkspaceRecord>> {
        match self {
            Self::Free(saved) => Ok(saved),
            Self::Blocked(reason) => Err(OpsError::message(reason)),
        }
    }
}

fn check_reservation(
    store: &SqliteStore,
    repo: &RepositoryId,
    plan: &PlacementPlan,
    task: Option<&WorkId>,
) -> OpsResult<Slot> {
    let path = &plan.worktree_path;
    let existing = store.workspace_at(path).map_err(OpsError::message)?;
    if let Some(saved) = &existing {
        if saved.repo_id != *repo
            || saved.branch != plan.branch
            || saved
                .work_id
                .as_ref()
                .is_some_and(|owner| Some(owner) != task)
        {
            return Ok(Slot::Blocked(format!(
                "Workspace path {} is already reserved for branch {}",
                path.display(),
                saved.branch
            )));
        }
    }
    for saved in store
        .workspaces_on_branch(repo, &plan.branch)
        .map_err(OpsError::message)?
    {
        if saved.path != *path && saved.work_id.is_some() {
            return Ok(Slot::Blocked(format!(
                "Workspace branch {} is already reserved at {}",
                plan.branch,
                saved.path.display()
            )));
        }
    }
    Ok(Slot::Free(existing))
}

pub(crate) fn place(
    repo: &Path,
    segment: WorktreeSegment,
    preview: bool,
    persistent: bool,
    stack: bool,
    progress: &impl super::Progress,
) -> OpsResult<crate::engine::checkout::Checkout> {
    let branch = attached_branch(repo)?;
    let main = crate::git::worktrees::main_repo_root(repo)?.canonicalize()?;
    let stacked_on = stack
        .then_some(branch.as_str())
        .filter(|branch| crate::git::get_default_branch(repo).is_ok_and(|base| *branch != base));
    if preview {
        let plan = preview_placement(&main, segment, stacked_on)?;
        return Ok(crate::engine::checkout::Checkout {
            path: plan.worktree_path,
            branch: plan.branch,
            base: Some(plan.base_ref),
            strategy: Some(plan.strategy),
            created: false,
        });
    }
    let store = placement_store()?;
    let id = register_placement(&store, &main)?;
    let plan = place_unowned(
        &store,
        &main,
        &id,
        segment,
        PlacementSource::Worktree {
            persistent,
            stacked_on,
        },
        progress,
    )?;
    super::telemetry::record_ops_metric(
        repo,
        serde_json::json!({
            "op": "wt.create", "branch": plan.branch, "base_ref": plan.base_ref,
            "strategy": plan.strategy, "exit_status": "ok",
        }),
    );
    Ok(crate::engine::checkout::Checkout {
        path: plan.worktree_path,
        branch: plan.branch,
        base: stacked_on
            .filter(|_| plan.strategy == PlacementStrategy::Create)
            .map(str::to_owned),
        strategy: (!persistent || stack).then_some(plan.strategy),
        created: true,
    })
}

pub(super) fn preview_placement(
    main: &Path,
    segment: WorktreeSegment,
    stacked_on: Option<&str>,
) -> OpsResult<PlacementPlan> {
    let main = main.canonicalize()?;
    let database = crate::store::database_path_from_env()?;
    let (id, other_checkouts) = loopflow_storage::sqlite::workspaces::read_placement_registration(
        &database,
        &main.to_string_lossy(),
    )
    .map_err(OpsError::message)?;
    if id.is_none() {
        reject_second_clone(&main, || Ok(other_checkouts))?;
    }
    let mut plan = managed_plan(
        &crate::store::lf_home_dir(),
        &main,
        id.as_ref(),
        segment,
        None,
    )?;
    if let Some(base) = stacked_on {
        plan.base_ref = base.to_owned();
    }
    Ok(plan)
}

pub(super) fn placement_store() -> OpsResult<SqliteStore> {
    crate::store::open_sqlite(&crate::store::database_path_from_env()?).map_err(OpsError::message)
}

fn register_placement(store: &SqliteStore, main: &Path) -> OpsResult<RepositoryId> {
    check_checkout_registration(store, main)?;
    register_checkout(store, main)
}

#[derive(Clone, Copy)]
enum PlacementSource<'a> {
    Worktree {
        persistent: bool,
        stacked_on: Option<&'a str>,
    },
    Default {
        reset_to: &'a str,
        carry_head: Option<&'a str>,
    },
    Moved {
        branch: &'a str,
        commit: &'a str,
    },
}

pub(super) fn place_scope(
    store: &SqliteStore,
    repo: &Path,
    segment: WorktreeSegment,
) -> OpsResult<Worktree> {
    let main = crate::git::worktrees::main_repo_root(repo)?.canonicalize()?;
    let id = register_placement(store, &main)?;
    let plan = place_unowned(
        store,
        &main,
        &id,
        segment,
        PlacementSource::Worktree {
            persistent: true,
            stacked_on: None,
        },
        &super::NullProgress,
    )?;
    Ok(plan.into())
}

/// Move a plain `lf` launch off the primary default branch without losing its changes.
pub fn move_default_agent_to_worktree(repo: &Path) -> OpsResult<Option<Worktree>> {
    use crate::git::worktrees::{agent_base_ref, main_repo_root};
    let main = main_repo_root(repo)?.canonicalize()?;
    if repo.canonicalize()? != main {
        return Ok(None);
    }
    let default = crate::git::get_default_branch(&main)?;
    if crate::git::current_branch(&main)?.as_deref() != Some(&default) {
        return Ok(None);
    }

    let store = placement_store()?;
    if store.refuses_temporary_checkout(&main) {
        return Ok(None);
    }
    let id = register_placement(&store, &main)?;
    let _main_lease = crate::git::acquire_worktree_lease_wait(
        &main,
        &main,
        "default conversation",
        CHECKOUT_LEASE_WAIT,
    )?;
    if crate::git::current_branch(&main)?.as_deref() != Some(&default) {
        return Ok(None);
    }
    let base = agent_base_ref(&main)?;
    let carries_state =
        !crate::git::is_clean(&main)? || crate::git::has_commits_beyond(&main, &default, &base)?;
    let head = carries_state
        .then(|| rev_parse(&main, "HEAD"))
        .transpose()?;
    let source = PlacementSource::Default {
        reset_to: &base,
        carry_head: head.as_deref(),
    };
    let segment = WorktreeSegment::parse("agent").map_err(OpsError::message)?;
    let plan = place_unowned(&store, &main, &id, segment, source, &super::NullProgress)?;
    Ok(Some(plan.into()))
}

fn unique_agent_plan(
    store: &SqliteStore,
    home: &Path,
    main: &Path,
    id: &RepositoryId,
    source: PlacementSource<'_>,
) -> OpsResult<(WorktreeSegment, PlacementPlan)> {
    for _ in 0..100 {
        let nonce = uuid::Uuid::new_v4();
        let segment =
            WorktreeSegment::parse(&format!("agent-{}", &nonce.simple().to_string()[..8]))
                .map_err(OpsError::message)?;
        let plan = managed_plan(home, main, Some(id), segment.clone(), None)?;
        if plan.strategy == PlacementStrategy::Create
            && matches!(slot(store, id, main, &plan, source)?, Slot::Free(_))
        {
            return Ok((segment, plan));
        }
    }
    Err(OpsError::message(
        "could not allocate a unique default-agent worktree",
    ))
}

/// Place a carried branch on the receiving Machine, or advance its existing
/// checkout to the carried commit without overwriting local work.
pub(crate) fn place_moved(
    store: &SqliteStore,
    repo: &Path,
    id: &RepositoryId,
    branch: &str,
    commit: &str,
) -> OpsResult<PathBuf> {
    let main = crate::git::worktrees::main_repo_root(repo)?.canonicalize()?;
    require_selected(store, &main, id)?;
    fetch(&main, "origin", branch)?;
    let leaf = branch
        .rsplit('/')
        .next()
        .unwrap_or(branch)
        .replace('.', "-");
    let segment = WorktreeSegment::parse(&leaf).map_err(OpsError::message)?;
    let plan = place_unowned(
        store,
        &main,
        id,
        segment,
        PlacementSource::Moved { branch, commit },
        &super::NullProgress,
    )?;
    Ok(plan.worktree_path)
}

fn slot(
    store: &SqliteStore,
    id: &RepositoryId,
    main: &Path,
    plan: &PlacementPlan,
    source: PlacementSource<'_>,
) -> OpsResult<Slot> {
    let reservation = check_reservation(store, id, plan, None)?;
    if matches!(reservation, Slot::Blocked(_)) {
        return Ok(reservation);
    }
    let path = &plan.worktree_path;
    if plan.strategy == PlacementStrategy::UseExistingWorktree {
        let is_moved_primary = path == main && matches!(source, PlacementSource::Moved { .. });
        if (!is_moved_primary && !path.join(".git").is_file())
            || crate::git::worktrees::main_repo_root(path)?.canonicalize()? != main
            || crate::git::current_branch(path)?.as_deref() != Some(&plan.branch)
        {
            return Ok(Slot::Blocked(format!(
                "Git still registers branch {} at {}; restore the checkout or run `git worktree prune`",
                plan.branch, path.display()
            )));
        }
    } else if checkout_path_exists(path)? {
        return Ok(Slot::Blocked(format!(
            "worktree path already exists: {}",
            path.display()
        )));
    }

    if matches!(
        source,
        PlacementSource::Default {
            carry_head: Some(_),
            ..
        }
    ) && plan.strategy != PlacementStrategy::Create
    {
        return Ok(Slot::Blocked(
            "default conversation checkout changed before it could take local work; retry".into(),
        ));
    }
    Ok(reservation)
}

fn place_unowned(
    store: &SqliteStore,
    main: &Path,
    id: &RepositoryId,
    mut segment: WorktreeSegment,
    source: PlacementSource<'_>,
    progress: &impl super::Progress,
) -> OpsResult<PlacementPlan> {
    use crate::git::worktrees::{
        agent_base_ref, list_porcelain, mark_persistent, record_stacked_base,
        schedule_upstream_sync,
    };
    let home = store.home_dir().map_err(OpsError::message)?;
    let (branch, persistent, stacked_on) = match source {
        PlacementSource::Worktree {
            persistent,
            stacked_on,
        } => (None, persistent, stacked_on),
        PlacementSource::Moved { branch, .. } => (Some(branch), false, None),
        PlacementSource::Default { .. } => (None, false, None),
    };
    let plan_for =
        |segment: &WorktreeSegment| managed_plan(&home, main, Some(id), segment.clone(), branch);

    let (_lease, mut plan) = loop {
        let mut initial = plan_for(&segment)?;
        if matches!(source, PlacementSource::Default { .. })
            && matches!(slot(store, id, main, &initial, source)?, Slot::Blocked(_))
        {
            (segment, initial) = unique_agent_plan(store, &home, main, id, source)?;
        }
        let lease = crate::git::acquire_worktree_lease_wait(
            main,
            &initial.worktree_path,
            "Workspace placement",
            CHECKOUT_LEASE_WAIT,
        )?;
        let plan = plan_for(&segment)?;
        if plan.worktree_path != initial.worktree_path {
            return Err(OpsError::message(
                "Workspace placement changed while acquiring its lease; retry",
            ));
        }
        if persistent
            && plan.strategy == PlacementStrategy::UseExistingWorktree
            && !checkout_path_exists(&plan.worktree_path)?
        {
            // A vanished Session checkout can be rebuilt without deleting its branch.
            let saved = check_reservation(store, id, &plan, None)?.require_free()?;
            crate::git::worktree_remove_owned(main, &plan.worktree_path, true, &lease)?;
            if let Some(saved) = saved {
                store
                    .end_unowned_workspace(&saved.id)
                    .map_err(OpsError::message)?;
            }
            continue;
        }
        break (lease, plan);
    };
    let path = plan.worktree_path.clone();
    if let Some(saved) = store.workspace_at(&path).map_err(OpsError::message)? {
        if saved.work_id.is_none()
            && saved.repo_id == *id
            && !list_porcelain(main)?
                .iter()
                .any(|(path, _)| path == &saved.path)
        {
            store
                .end_unowned_workspace(&saved.id)
                .map_err(OpsError::message)?;
        }
    }
    slot(store, id, main, &plan, source)?.require_free()?;

    match source {
        PlacementSource::Worktree { .. }
            if plan.strategy != PlacementStrategy::UseExistingWorktree =>
        {
            if !persistent || stacked_on.is_some() {
                super::checkout::refresh_main(main, progress)?;
                plan = plan_for(&segment)?;
                if plan.worktree_path != path {
                    return Err(OpsError::message(
                        "Workspace placement changed during refresh; retry",
                    ));
                }
            } else if plan.strategy == PlacementStrategy::Create {
                plan.base_ref = agent_base_ref(main)?;
            }
        }
        PlacementSource::Default {
            reset_to,
            carry_head,
        } if plan.strategy == PlacementStrategy::Create => {
            plan.base_ref = carry_head.unwrap_or(reset_to).to_owned();
        }
        PlacementSource::Moved { branch, .. } if plan.strategy == PlacementStrategy::Create => {
            return Err(OpsError::Message(format!(
                "the moved branch {branch} is unavailable after fetching origin"
            )));
        }
        _ => {}
    }
    if let Some(base) = stacked_on {
        plan.base_ref = base.to_owned();
    }
    let stacked_on = stacked_on.filter(|_| plan.strategy == PlacementStrategy::Create);
    // A moved Session on the primary branch can reuse the primary checkout.
    let workspace = match check_reservation(store, id, &plan, None)?.require_free()? {
        None if path != main => {
            let base = placement_base(main, &plan)?;
            let parent = if plan.strategy == PlacementStrategy::UseExistingWorktree {
                crate::git::worktrees::stacked_base(&path)?
            } else {
                stacked_on.map(str::to_owned)
            };
            Some(
                store
                    .reserve_workspace(
                        id,
                        &path,
                        &plan.branch,
                        &base,
                        segment.as_str(),
                        parent.as_deref(),
                    )
                    .map_err(OpsError::message)?,
            )
        }
        saved => saved,
    };
    let publish =
        matches!(source, PlacementSource::Worktree { .. }) && (!persistent || stacked_on.is_some());
    let stashed = matches!(source, PlacementSource::Default { .. })
        && crate::git::stash_including_untracked(main)?;
    let applied = (|| -> Result<(), crate::error::GitError> {
        if let Some(workspace) = workspace {
            let mode = match plan.strategy {
                PlacementStrategy::UseExistingWorktree => None,
                PlacementStrategy::Create => Some(WorktreeBranch::New {
                    start_point: &workspace.base_commit,
                }),
                PlacementStrategy::CheckoutExisting if branch_exists(main, &workspace.branch)? => {
                    Some(WorktreeBranch::Existing)
                }
                PlacementStrategy::CheckoutExisting => Some(WorktreeBranch::TrackOrigin),
            };
            if let Some(mode) = mode {
                materialize_workspace(main, &workspace, mode, CheckoutPurpose::Placement)?;
                if plan.strategy == PlacementStrategy::Create && publish {
                    schedule_upstream_sync(workspace.path, workspace.branch);
                }
            }
        }
        if let PlacementSource::Default { reset_to, .. } = source {
            crate::git::git_stdout(main, &["reset", "--hard", reset_to])?;
        }
        Ok(())
    })();
    if let Err(error) = applied {
        if stashed {
            crate::git::stash_pop(main).map_err(|restore| OpsError::Message(format!(
                    "{error}; restoring local changes in {} failed: {restore}. The changes remain in Git stash.",
                    main.display()
                )))?;
        }
        return Err(error.into());
    }
    if stashed {
        crate::git::stash_pop(&path).map_err(|error| OpsError::Message(format!(
            "canonical main is clean and the moved state remains recoverable in the latest stash, but applying it in {} failed: {error}",
            path.display()
        )))?;
    }
    if let PlacementSource::Moved { branch, commit } = source {
        if !crate::git::is_ancestor(&path, commit, "HEAD")? {
            crate::git::scratch::exclude(&path)?;
            if !crate::git::is_clean(&path)? || !crate::git::is_ancestor(&path, "HEAD", commit)? {
                return Err(OpsError::Message(format!(
                    "{} has work on {branch} that {commit} lacks; reconcile it there, then move again",
                    path.display()
                )));
            }
            crate::git::git_stdout(&path, &["merge", "--ff-only", commit])?;
        }
    }
    if let Some(base) = stacked_on {
        record_stacked_base(main, &plan.branch, base)?;
    }
    if persistent {
        mark_persistent(main, &plan.branch)?;
    }
    Ok(plan)
}

fn placement_base(main: &Path, plan: &PlacementPlan) -> OpsResult<String> {
    if plan.strategy == PlacementStrategy::Create {
        return Ok(rev_parse(main, &plan.base_ref)?);
    }
    let local = format!("refs/heads/{}", plan.branch);
    let branch = if ref_exists(main, &local)? {
        local
    } else {
        format!("refs/remotes/origin/{}", plan.branch)
    };
    Ok(merge_base(main, &plan.base_ref, &branch)?)
}

/// Take the identity of an existing linked worktree without moving it or
/// claiming it for a Task. Primary checkouts keep their repository identity.
pub fn adopt(repo: &Path) -> OpsResult<Option<WorkspaceRecord>> {
    let path = checkout_root(repo)?;
    let Some(branch) = crate::git::current_branch(&path)? else {
        return Ok(None);
    };
    Ok(admit_linked_checkout(&path, &branch, true)?.map(|(workspace, _)| workspace))
}

fn admit_linked_checkout(
    path: &Path,
    branch: &str,
    write: bool,
) -> OpsResult<Option<(WorkspaceRecord, SqliteStore)>> {
    let main = crate::git::worktrees::main_repo_root(path)?.canonicalize()?;
    let database = crate::store::database_path_from_env()?;
    if (path == main || !write) && !database.try_exists()? {
        return Ok(None);
    }
    let store = crate::store::open_sqlite(&database).map_err(OpsError::message)?;
    if store.refuses_temporary_checkout(&main)
        && store
            .workspace_at(path)
            .map_err(OpsError::message)?
            .is_none()
    {
        return Ok(None);
    }
    check_checkout_registration(&store, &main)?;
    let _lease = (write && path != main)
        .then(|| {
            crate::git::acquire_worktree_lease_wait(
                &main,
                path,
                "Workspace adoption",
                CHECKOUT_LEASE_WAIT,
            )
        })
        .transpose()?;
    if let Some(saved) = store.workspace_at(path).map_err(OpsError::message)? {
        require_selected(&store, &main, &saved.repo_id)?;
        if saved.branch == branch {
            return Ok(Some((saved, store)));
        }
        return Err(OpsError::Message(format!(
            "Workspace path {} is already reserved for branch {}",
            path.display(),
            saved.branch
        )));
    }
    if path == main || !write {
        return Ok(None);
    }
    let id = register_checkout(&store, &main)?;
    if store
        .workspaces_on_branch(&id, branch)
        .map_err(OpsError::message)?
        .iter()
        .any(|row| row.work_id.is_some())
    {
        return Err(OpsError::Message(format!(
            "Workspace branch {branch} is already reserved at another path"
        )));
    }
    let stack = crate::git::worktrees::stacked_base(path)?;
    let base = match &stack {
        Some(parent) => parent.clone(),
        None => crate::git::get_default_branch(&main)?,
    };
    let base = merge_base(path, "HEAD", &base)?;
    store
        .reserve_workspace(
            &id,
            path,
            branch,
            &base,
            path.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(branch),
            stack.as_deref(),
        )
        .map(|row| Some((row, store)))
        .map_err(OpsError::message)
}

/// The checkout and Task authority selected at a delivery boundary.
#[derive(Debug, Clone)]
pub(super) struct WorkspaceDelivery {
    checkout: Option<(WorkspaceRecord, SqliteStore)>,
    pub(super) task: ManagedTask,
}

impl WorkspaceDelivery {
    #[cfg(test)]
    pub(super) fn unmanaged_fixture() -> Self {
        Self {
            checkout: None,
            task: ManagedTask::Unmanaged,
        }
    }

    pub(super) fn resolve(repo: &Path, write: bool) -> OpsResult<Self> {
        let path = checkout_root(repo)?;
        let branch = crate::git::current_branch(&path)?;
        Self::resolve_at(&path, branch.as_deref(), write)
    }

    fn for_publication(repo: &Path) -> OpsResult<Self> {
        let path = checkout_root(repo)?;
        let branch = attached_branch(&path)?;
        Self::resolve_at(&path, Some(&branch), true)
    }

    fn resolve_at(path: &Path, branch: Option<&str>, write: bool) -> OpsResult<Self> {
        let task = super::task::block_on_task(delivery::resolve_managed_task(path))?;
        let checkout = branch
            .map(|branch| admit_linked_checkout(path, branch, write))
            .transpose()?
            .flatten();
        if write {
            let owner = checkout.as_ref().and_then(|(row, _)| row.work_id.as_ref());
            match &task {
                ManagedTask::Managed { task, .. } if owner != Some(&task.id) => {
                    return Err(OpsError::Message(format!(
                        "Task {} does not own this Workspace; deliver from its checkout",
                        task.identifier
                    )));
                }
                ManagedTask::Unmanaged if owner.is_some() => {
                    return Err(OpsError::message(
                        "Workspace owner changed during delivery; retry",
                    ));
                }
                _ => {}
            }
        }
        Ok(Self { checkout, task })
    }

    pub(super) fn workspace(&self) -> Option<&WorkspaceRecord> {
        self.checkout.as_ref().map(|(record, _)| record)
    }

    pub(super) fn live_checkout(&self) -> OpsResult<Option<&(WorkspaceRecord, SqliteStore)>> {
        if let Some((workspace, store)) = self.checkout.as_ref() {
            let current = store
                .live_workspace(&workspace.id)
                .map_err(OpsError::message)?;
            if !current.is_some_and(|row| {
                row.path == workspace.path
                    && row.branch == workspace.branch
                    && row.work_id == workspace.work_id
            }) {
                return Err(OpsError::Message(format!(
                    "Workspace {} changed during delivery; retry",
                    workspace.id
                )));
            }
        }
        Ok(self.checkout.as_ref())
    }

    pub(super) fn reserve_pr(
        &self,
        repo: &Path,
        open_number: Option<u64>,
        title: &str,
        body: &str,
    ) -> OpsResult<()> {
        let Some((workspace, store)) = self.live_checkout()? else {
            return Ok(());
        };
        if crate::git::current_branch(repo)?.as_deref() != Some(&workspace.branch) {
            return Err(OpsError::Message(format!(
                "Workspace expects branch {:?}, but the checkout is on another branch",
                workspace.branch
            )));
        }
        if matches!(self.task, ManagedTask::Managed { .. }) {
            delivery::validate_task_pr_copy(&self.task, title, body)?;
        } else if let Some(number) = store
            .workspace_pr(&workspace.id)
            .map_err(OpsError::message)?
            .filter(|pr| !pr.settled)
            .and_then(|pr| pr.github)
            .map(|pr| pr.number)
            .filter(|number| Some(u64::from(*number)) != open_number)
        {
            // The open-list miss alone does not prove settlement. Do
            // not release this reservation on a quota or network error.
            use super::pr::{observe_pr_by_number, PrObservation, PrReadFreshness};
            let old = observe_pr_by_number(repo, number, &workspace.branch, PrReadFreshness::Fresh);
            let merge = match old {
                PrObservation::Fresh(pr) if pr.state.eq_ignore_ascii_case("merged") => {
                    Some(pr.merge_commit.ok_or_else(|| {
                        OpsError::Message(format!("GitHub omitted merge evidence for PR #{number}"))
                    })?)
                }
                PrObservation::Fresh(pr) if pr.state.eq_ignore_ascii_case("closed") => None,
                PrObservation::Degraded { reason } => return Err(OpsError::message(reason)),
                _ => {
                    return Err(OpsError::Message(format!(
                        "Could not confirm settlement for Workspace PR #{number}"
                    )))
                }
            };
            store
                .settle_unowned_pr(&workspace.id, number, merge.as_deref())
                .map_err(OpsError::message)?;
        }
        store
            .reserve_workspace_pr(&workspace.id, time::OffsetDateTime::now_utc())
            .map_err(OpsError::message)
    }

    pub(super) fn attach_pr(&self, repo: &Path, pr: Option<&super::PrInfo>) -> OpsResult<()> {
        let Some((workspace, store)) = self.live_checkout()? else {
            return Ok(());
        };
        let pr = pr.ok_or_else(|| {
            OpsError::message("GitHub did not report the Workspace's pull request")
        })?;
        if pr.branch != workspace.branch {
            return Err(OpsError::message(
                "GitHub reported a different branch for the Workspace PR",
            ));
        }
        let github = GithubPr {
            number: u32::try_from(pr.number).map_err(|_| {
                OpsError::Message(format!(
                    "pull request #{} exceeds supported range",
                    pr.number
                ))
            })?,
            url: pr.url.clone(),
            head_sha: pr.head_sha.clone(),
        };
        let current = store
            .workspace_pr(&workspace.id)
            .map_err(OpsError::message)?;
        if current.as_ref().is_some_and(|current| {
            current.settled
                || current
                    .github
                    .as_ref()
                    .is_some_and(|known| known.number != github.number || known.url != github.url)
        }) {
            return Err(OpsError::message(
                "Workspace already owns a different or settled pull request",
            ));
        }
        let clear_merge = delivery::invalidate_stale_merge_request(
            repo,
            current.as_ref().and_then(|pr| pr.merge.as_ref()),
            pr,
        )?;
        let attached = store
            .attach_workspace_pr(
                &workspace.id,
                &github,
                clear_merge,
                time::OffsetDateTime::now_utc(),
            )
            .map_err(OpsError::message)?;
        if let ManagedTask::Managed { store, task } = &self.task {
            delivery::after_workspace_pr_attach(repo, store, &task.id, attached, github)?;
        }
        Ok(())
    }

    pub(super) fn record_copy(&self, repo: &Path, title: &str, body: &str) -> OpsResult<()> {
        if let Some((workspace, store)) = self.live_checkout()? {
            store
                .record_workspace_pr_copy(
                    &workspace.id,
                    &PrPresentation {
                        title: title.into(),
                        body: body.into(),
                        head_sha: rev_parse(repo, "HEAD")?,
                    },
                    time::OffsetDateTime::now_utc(),
                )
                .map_err(OpsError::message)?;
        }
        Ok(())
    }

    pub(super) fn record_base(&self, base: &str, clear_stack: bool) -> OpsResult<()> {
        if let Some((workspace, store)) = self.checkout.as_ref() {
            // A Task's comparison fork is resolved from its PR range.
            if workspace.work_id.is_none() {
                self.live_checkout()?;
                let parent = if clear_stack {
                    WorkspaceSyncParent::Clear
                } else {
                    WorkspaceSyncParent::Keep
                };
                store
                    .sync_workspace(&workspace.id, base, parent, time::OffsetDateTime::now_utc())
                    .map_err(OpsError::message)?;
            }
        }
        Ok(())
    }
}

pub(crate) fn sync(
    repo: &Path,
    input: &crate::engine::checkout::SyncInput<'_>,
    progress: &impl super::Progress,
) -> anyhow::Result<crate::engine::checkout::Sync> {
    let delivery = WorkspaceDelivery::resolve(repo, !input.preview)?;
    super::sync_execution::run_sync_in(repo, input, &delivery, progress)
}

pub fn publish(
    repo: &Path,
    options: &super::PrOptions,
    progress: &impl super::Progress,
) -> OpsResult<super::Published> {
    let delivery = WorkspaceDelivery::for_publication(repo)?;
    super::pr::reject_control_plane_pr(repo)?;
    super::pr::publish(repo, options, &delivery, progress)
}

/// Arm and record delivery against the Workspace selected before Git changes.
pub fn land(
    repo: &Path,
    options: &super::land::LandOptions,
    progress: &impl super::Progress,
) -> OpsResult<super::land::ArmedPr> {
    let delivery = WorkspaceDelivery::for_publication(repo)?;
    let repair_of = super::pr_landing::calling_repair()?;
    super::sync_execution::with_sync_retry(repo, "land", progress, |integration| {
        let (pr, _mutation) = super::land::prepare_pr(
            repo,
            options,
            PrMergeMode::Auto,
            integration,
            &delivery,
            repair_of.as_ref(),
            progress,
        )?;
        let checkout = delivery.live_checkout()?;
        let landing = super::pr_landing::record_armed_pr(
            repo,
            checkout.map(|(workspace, _)| workspace),
            &pr,
            repair_of.as_ref(),
        )?;
        Ok(super::land::ArmedPr {
            pr,
            landing_id: landing.id,
        })
    })
}

pub fn submit(
    repo: &Path,
    options: &super::land::LandOptions,
    progress: &impl super::Progress,
) -> OpsResult<super::PrInfo> {
    let delivery = WorkspaceDelivery::for_publication(repo)?;
    super::sync_execution::with_sync_retry(repo, "submit", progress, |integration| {
        super::land::prepare_pr(
            repo,
            options,
            PrMergeMode::User,
            integration,
            &delivery,
            None,
            progress,
        )
        .map(|(pr, _mutation)| pr)
    })
}

/// A landing must not use a different Workspace that now occupies its path.
pub(super) fn require_landing_workspace(
    store: &SqliteStore,
    landing: &loopflow_storage::pr_landing::PrLanding,
) -> OpsResult<()> {
    if let Some(id) = &landing.workspace_id {
        let workspace = store
            .workspace_at(&landing.worktree)
            .map_err(OpsError::message)?;
        if !workspace.is_some_and(|row| {
            &row.id == id && row.branch == landing.branch && row.work_id == landing.task_id
        }) || crate::git::current_branch(&landing.worktree)?.as_deref() != Some(&landing.branch)
        {
            return Err(OpsError::Message(format!(
                "Workspace {id} no longer owns the checkout for landing {}",
                landing.id
            )));
        }
    }
    Ok(())
}

fn add_session_checkouts(
    ownership: &mut WorktreeOwnership,
    path: &Path,
    closing: &[String],
) -> anyhow::Result<()> {
    use crate::store;
    use anyhow::Context;
    use loopflow_storage::sqlite::sessions::{read_session_checkouts, CheckoutHolder};

    for checkout in read_session_checkouts(path).with_context(|| {
        format!(
            "cannot verify Session ownership from {} before worktree removal",
            path.display()
        )
    })? {
        let holds = match checkout.holder {
            CheckoutHolder::Terminal if closing.contains(&checkout.session) => continue,
            CheckoutHolder::Dormant => &mut ownership.dormant_session_checkouts,
            CheckoutHolder::Agent(agent)
                if store::session_projection::agent_evidence(&agent)
                    == store::ProcessIdentityEvidence::Dead =>
            {
                continue
            }
            CheckoutHolder::Terminal | CheckoutHolder::Agent(_) => {
                &mut ownership.running_session_checkouts
            }
        };
        holds.insert(checkout.cwd, checkout.session);
    }
    Ok(())
}

/// Only the selected Home can be closing its own conversation terminals.
pub(crate) fn session_ownership(
    selected: &Path,
    production: &Path,
    closing: &[String],
) -> anyhow::Result<WorktreeOwnership> {
    let mut ownership = WorktreeOwnership::default();
    if selected.try_exists()? {
        add_session_checkouts(&mut ownership, selected, closing)?;
    }
    if production.try_exists()? && !crate::store::same_database_file(selected, production)? {
        add_session_checkouts(&mut ownership, production, &[])?;
    }
    Ok(ownership)
}

/// Read both registries without migrating either. Checkout ownership does not
/// depend on which rows the current schema can present as Tasks.
pub fn worktree_ownership() -> anyhow::Result<WorktreeOwnership> {
    use super::branch_prune::TaskBranches;
    use crate::store;
    use anyhow::Context;

    let mut named = Vec::new();
    let selected = store::default_db_path();
    let production = store::production_database_path();
    let mut ownership = session_ownership(&selected, &production, &[])?;
    ownership.process_paths = crate::git::build_cleanup::running_paths()?;
    let unreadable = |path: &Path| {
        format!(
            "cannot verify Task ownership from {} before pruning",
            path.display()
        )
    };
    if selected
        .try_exists()
        .with_context(|| unreadable(&selected))?
    {
        let store = store::read_existing_registry()
            .with_context(|| unreadable(&selected))?
            .with_context(|| unreadable(&selected))?;
        named.extend(store::read_task_branches(&selected).with_context(|| unreadable(&selected))?);
        let local = store.sqlite.saved_local_machine()?.id;
        for (checkout, unfinished) in store
            .sqlite
            .prune_checkouts()
            .with_context(|| unreadable(&selected))?
        {
            let loopflow_storage::sqlite::TaskCheckout {
                task_id,
                issue_identifier,
                worktree,
            } = checkout;
            if unfinished {
                // A move pushed the branch before handing the Task off.
                let owned = store::ownership::task_ownership(&store.sqlite, &task_id)
                    .with_context(|| unreadable(&selected))?;
                if let Some(machine) = owned.owner_elsewhere(&local) {
                    ownership
                        .departed_checkouts
                        .insert(worktree, (issue_identifier, machine.name()));
                } else {
                    ownership
                        .unfinished_checkouts
                        .insert(worktree, Some(issue_identifier));
                }
            } else {
                ownership
                    .finished_checkouts
                    .insert(worktree, issue_identifier);
            }
        }
    }

    // A private Home cannot erase release-owned work.
    if production != selected
        && production
            .try_exists()
            .with_context(|| unreadable(&production))?
    {
        for path in store::read_nonterminal_task_worktrees(&production)
            .with_context(|| unreadable(&production))?
        {
            ownership.finished_checkouts.remove(&path);
            ownership.unfinished_checkouts.entry(path).or_insert(None);
        }
        named.extend(
            store::read_task_branches(&production).with_context(|| unreadable(&production))?,
        );
    }
    let TaskBranches { live, finished } = named.into_iter().collect();
    ownership.live_branches = live;
    ownership.finished_branches = finished;
    Ok(ownership)
}

/// End only the identities observed before removing their Git worktrees.
pub(super) fn end_removed_workspaces(ids: impl IntoIterator<Item = WorkspaceId>) -> OpsResult<()> {
    let mut ids = ids.into_iter().peekable();
    if ids.peek().is_some() {
        let store = placement_store()?;
        for id in ids {
            store.end_pruned_workspace(&id).map_err(OpsError::message)?;
        }
    }
    Ok(())
}

pub fn prune(
    main: &Path,
    current: &Path,
    ownership: &crate::git::worktrees::WorktreeOwnership,
    all: bool,
    dry_run: bool,
) -> OpsResult<crate::git::worktrees::WorktreePruneReport> {
    if dry_run {
        return Ok(crate::git::worktrees::prune_worktrees(
            main, current, ownership, all, true,
        )?);
    }
    let paths: Vec<_> = crate::git::worktrees::list_porcelain(main)?
        .into_iter()
        .map(|(path, _)| path)
        .collect();
    let mut workspaces = loopflow_storage::sqlite::workspaces::read_workspaces_at(
        &crate::store::database_path_from_env()?,
        &paths,
    )
    .map_err(OpsError::message)?;
    let report = crate::git::worktrees::prune_worktrees_with(
        main,
        current,
        ownership,
        all,
        false,
        |path| {
            if let Some(id) = workspaces.get(path).and_then(|ws| ws.work_id.as_ref()) {
                super::review_evidence::retain_from_checkout(id, path);
            }
        },
    )?;
    end_removed_workspaces(
        report
            .removed
            .iter()
            .filter_map(|target| workspaces.remove(&target.path).map(|ws| ws.id)),
    )?;
    Ok(report)
}

#[cfg(test)]
mod tests;
