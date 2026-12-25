//! One finite pass over unarmed Task PRs. A passive steer is also the receipt
//! for a head that must wait for a person's decision.
use std::path::Path;

use loopflow_model::durable::TaskId;
use loopflow_storage::execution::TaskState;
use loopflow_storage::pr_landing::PrLandingState;
use loopflow_storage::session::{SessionWork, WorkSource};
use loopflow_storage::sqlite::{machine_state::WorkspaceFacts, OpenWork, SqliteStore};
use loopflow_storage::work::task::{PrMergeMode, PrPhase, TaskPr, TaskPrId};
use serde::{Deserialize, Serialize};

use super::task::{block_on_task, task_error, task_store};
use super::workspace::WorkspaceDelivery;
use super::{sync, NullProgress, OpsError, OpsResult, SyncOptions, SyncStrategy};
use crate::git;
use crate::store::ProcessIdentityEvidence;

#[derive(Debug, Serialize, Deserialize)]
pub struct ResyncReport {
    pub work: TaskId,
    pub number: u32,
    #[serde(flatten)]
    pub outcome: Outcome,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Outcome {
    Synced { head: String },
    NeedsJudgment { summary: String },
    Clean,
    Skipped { reason: String },
    Failed { error: String },
}

fn skip(reason: &str) -> Outcome {
    Outcome::Skipped {
        reason: reason.into(),
    }
}

pub fn run(issue: Option<&str>) -> OpsResult<Vec<ResyncReport>> {
    let store = block_on_task(task_store())?;
    let db = &store.sqlite;
    let rows = match issue {
        Some(issue) => {
            let id = crate::store::children::resolve_task_id(db, issue, None)
                .map_err(task_error)?
                .ok_or_else(|| OpsError::TaskNotFound(issue.into()))?;
            db.work_execution_facts(id).map_err(task_error)?.workspaces
        }
        None => db.live_workspace_facts().map_err(task_error)?,
    };
    let mut reports = Vec::new();
    for row in rows {
        let Some(pr) = &row.pr else { continue };
        let Some(github) = pr.github() else { continue };
        let outcome = attempt(db, &row, pr, github.number).unwrap_or_else(|error| {
            tracing::warn!(work = %pr.task_id, %error, "PR re-sync failed");
            Outcome::Failed {
                error: error.to_string(),
            }
        });
        reports.push(ResyncReport {
            work: pr.task_id.clone(),
            number: github.number,
            outcome,
        });
    }
    Ok(reports)
}

pub fn unarmed(row: &WorkspaceFacts, pr: &TaskPr) -> bool {
    row.workspace.work_id.as_ref() == Some(&pr.task_id)
        && row.workspace.branch == pr.branch
        && pr.phase() == PrPhase::Open
        && pr
            .merge_request()
            .is_none_or(|request| request.mode != PrMergeMode::Auto)
        && !row.landing.as_ref().is_some_and(|l| {
            matches!(
                l.state,
                PrLandingState::Watching | PrLandingState::Repairing
            )
        })
}

fn idle(db: &SqliteStore, pr: &TaskPr, repo: &Path) -> OpsResult<bool> {
    let facts = db
        .work_execution_facts(pr.task_id.clone())
        .map_err(task_error)?;
    if !matches!(
        db.task_state(&pr.task_id).map_err(task_error)?,
        TaskState::Idle | TaskState::Active | TaskState::Moving
    ) || facts.held
        || !db.task_claimed_here(&pr.task_id).map_err(task_error)?
        || !facts.workspaces.iter().any(|row| {
            row.workspace.path == repo
                && row
                    .pr
                    .as_ref()
                    .is_some_and(|current| current.id == pr.id && unarmed(row, current))
        })
    {
        return Ok(false);
    }
    let work = db
        .task_and_checkout_open_work(&pr.task_id, Some(repo))
        .map_err(task_error)?;
    for (item, evidence) in super::task_execution::unresolved(db, work.iter()) {
        let (OpenWork::Session { id, agent, .. }, ProcessIdentityEvidence::Live) = (item, evidence)
        else {
            return Ok(false);
        };
        if facts.primary_session.as_ref() != Some(id)
            || !db
                .idle_conversation_candidates(Some(id.as_str()))
                .map_err(task_error)?
                .iter()
                .any(|c| c.adapter.agent_process_id == *agent)
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn observe(repo: &Path, number: u32, branch: &str, head: &str) -> OpsResult<Option<String>> {
    let observation = super::pr::observe_pr_merge(repo, number.into())?;
    let pr = observation.pr;
    if pr.state != "open"
        || pr.number != u64::from(number)
        || pr.branch != branch
        || pr.head_sha.as_deref() != Some(head)
        || observation.request.is_some()
    {
        return Ok(None);
    }
    Ok(pr.merge_state)
}

/// Called with the PR mutation lock held, after any resolver has exited.
pub(super) fn require_unarmed(
    repo: &Path,
    delivery: &WorkspaceDelivery,
    id: &TaskPrId,
    head: &str,
) -> OpsResult<()> {
    let Some((_, db)) = delivery.live_checkout()? else {
        return Err(task_error("Workspace disappeared"));
    };
    let pr = db
        .task_pr(id)
        .map_err(task_error)?
        .ok_or_else(|| task_error("PR disappeared"))?;
    let number = pr
        .github()
        .ok_or_else(|| task_error("PR unpublished"))?
        .number;
    if observe(repo, number, &pr.branch, head)?.as_deref() != Some("dirty") || !idle(db, &pr, repo)?
    {
        return Err(task_error(
            "PR or checkout changed during re-sync; merge kept local",
        ));
    }
    Ok(())
}

fn attempt(db: &SqliteStore, row: &WorkspaceFacts, pr: &TaskPr, number: u32) -> OpsResult<Outcome> {
    let repo = &row.workspace.path;
    if !unarmed(row, pr) || !repo.is_dir() || !idle(db, pr, repo)? {
        return Ok(skip("ineligible"));
    }
    let Some(_claim) = super::pr_landing::lock_landing(repo)? else {
        return Ok(skip("busy"));
    };
    if git::current_branch(repo)?.as_ref() != Some(&pr.branch)
        || git::intervention_state(repo)?.is_some()
        || !git::is_clean(repo)?
    {
        return Ok(skip("checkout_changed"));
    }
    let head = git::rev_parse(repo, "HEAD")?;
    let source = format!("update:-:resync-conflict:{}", pr.id);
    if db
        .steer_by_source(&source, &head)
        .map_err(task_error)?
        .is_some()
    {
        return Ok(skip("already_handed_back"));
    }
    match observe(repo, number, &pr.branch, &head)?.as_deref() {
        Some("dirty") => {}
        Some("clean" | "behind" | "has_hooks" | "unstable") => return Ok(Outcome::Clean),
        _ => return Ok(skip("not_actionable")),
    }
    let delivery = WorkspaceDelivery::resolve(repo, true)?;
    let super::task::delivery::ManagedTask::Managed { task, .. } = &delivery.task else {
        return Ok(skip("workspace_changed"));
    };
    if task.id != pr.task_id || delivery.workspace().map(|ws| &ws.id) != Some(&row.workspace.id) {
        return Ok(skip("workspace_changed"));
    }
    let default = git::get_default_branch(repo)?;
    let base = super::checkout::checkout_base_for(repo, &default, &delivery)?;
    let onto = format!("origin/{}", base.branch(&default)?);
    let fork_base = base.stack().map(|s| s.fork_base.clone());
    git::fetch_tracking_ref(repo, &onto)?;
    let branch = format!("origin/{}", pr.branch);
    git::fetch_tracking_ref(repo, &branch)?;
    if git::rev_parse(repo, &branch)? != head {
        return Ok(skip("remote_changed"));
    }
    let plan = sync::plan_sync(repo, Some(&onto), fork_base.clone())?;
    if plan.head != head
        || plan.branch != pr.branch
        || plan.strategy != SyncStrategy::MergeTarget
        || !idle(db, pr, repo)?
    {
        return Ok(skip("checkout_changed"));
    }
    let options = SyncOptions {
        onto,
        fork_base,
        push: true,
    };
    let result = sync::start_owned_sync(
        repo,
        &options,
        Some(&plan),
        sync::SyncPurpose::Resync(pr.id.clone()),
        &delivery,
        &NullProgress,
    );
    let result = match result {
        Err(OpsError::SyncConflict {
            onto,
            detail,
            recovery,
        }) => {
            let work = SessionWork {
                task_id: Some(pr.task_id.clone()),
                wave_id: task.wave_id.clone(),
                source: WorkSource::Checkout,
            };
            super::sync_execution::resolve_sync_conflict(
                repo,
                &onto,
                &detail,
                recovery,
                &NullProgress,
                &crate::config::load_config_or_default(Some(repo)),
                Some(work),
            )
        }
        result => result,
    };
    match result {
        Ok(done) => Ok(Outcome::Synced { head: done.head }),
        Err(OpsError::SyncNeedsJudgment { onto, summary }) => {
            let text = format!(
                "Re-sync of PR #{number} onto {onto} needs judgment at {head}. {summary}\n{}",
                super::error::MANUAL_SYNC
            );
            db.save_task_update_steer(&pr.task_id, &source, &head, &text)
                .map_err(task_error)?;
            Ok(Outcome::NeedsJudgment { summary })
        }
        Err(error) => Err(error),
    }
}
