//! Publish, submit, and land the pull request for a checkout.

use std::path::Path;

use loopflow_storage::work::task::PrPhase;
use serde::Serialize;

use super::{launch, Error, Result};
use crate::durable::TaskState;
use crate::ops::{LandOptions, OpsError, PrInfo, Progress};

/// What `lf publish` left on the provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Published {
    pub url: String,
    /// The PR was created now; false when an existing one was refreshed.
    pub created: bool,
    /// The PR as the provider reports it afterwards, when it does.
    pub pr: Option<PrInfo>,
}

/// What `lf submit` prepared.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Prepared {
    /// The PR GitHub reported during preparation.
    pub pr: Option<PrInfo>,
}

/// What `lf land` reached.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Landed {
    /// The PR armed or merged; null when it had already merged or `local`.
    pub pr: Option<PrInfo>,
    /// The PR is merged, by this land or before it.
    pub merged: bool,
}

/// Push and create or refresh a ready PR.
pub fn publish(
    repo: &Path,
    title: Option<&str>,
    body: Option<&str>,
    agent: Option<&str>,
    progress: &impl Progress,
) -> Result<Published> {
    let result = crate::ops::create_or_update_pr(
        repo,
        &crate::ops::PrOptions {
            title: title.map(str::to_owned),
            body: body.map(str::to_owned),
            agent: agent.map(str::to_owned),
        },
        progress,
    )
    .map_err(outcome_unknown)?;
    Ok(Published {
        url: result.url,
        created: result.created,
        pr: crate::ops::current_pr(repo).ok().flatten(),
    })
}

/// Sync and mark the exact PR head ready for a teammate to merge.
pub fn submit(repo: &Path, options: &LandOptions, progress: &impl Progress) -> Result<Prepared> {
    let pr = crate::ops::sync_execution::with_sync_retry(
        repo,
        "submit",
        progress,
        |repo, integrated| {
            if integrated {
                crate::ops::land::finish_submit_after_sync(repo, options, progress)
            } else {
                crate::ops::submit(repo, options, progress)
            }
        },
    )
    .map_err(outcome_unknown)?;
    Ok(Prepared { pr })
}

/// Record the landing Process and keep its exit status, including `GraphHeld`
/// for a held delivery.
pub fn carry_land(
    repo: &Path,
    options: &LandOptions,
    no_wait: bool,
    progress: &impl Progress,
) -> anyhow::Result<Landed> {
    launch::carry(
        "pr.land",
        format!(
            "land {}",
            options
                .worktree
                .clone()
                .or_else(|| crate::git::current_branch(repo).ok().flatten())
                .unwrap_or_else(|| "the checkout".into())
        ),
    )?;
    if !options.local {
        let (checkout, _) = crate::ops::land::resolve_repos(repo, options.worktree.as_deref())?;
        if let Some(status) = merged_task_status(&checkout)? {
            progress.status(&status);
            return Ok(Landed {
                pr: None,
                merged: true,
            });
        }
    }

    let armed =
        crate::ops::sync_execution::with_sync_retry(repo, "land", progress, |repo, integrated| {
            if integrated {
                crate::ops::land::finish_arm_after_sync(repo, options, progress, &|_| {})
            } else {
                crate::ops::arm(repo, options, progress)
            }
        })?;
    let Some(armed) = armed else {
        return Ok(Landed {
            pr: None,
            merged: false,
        });
    };
    if no_wait {
        let head = armed
            .pr
            .head_sha
            .as_deref()
            .expect("arming records the exact PR head");
        progress.status(&format!(
            "PR #{} armed for auto-merge at {head}; nothing is watching. Run `lf land` to watch and repair CI.",
            armed.pr.number
        ));
    } else {
        crate::agent::register_interrupt_cleanup(|| {
            eprintln!("Landing wait interrupted; merge intent retained.");
        });
        crate::ops::pr_landing::wait_for_merge(&armed.landing_id).map_err(|error| match error {
            OpsError::DeliveryHeld(reason) => anyhow::Error::new(crate::process::GraphHeld(reason)),
            error => anyhow::Error::new(error),
        })?;
        progress.status("Pull request merged; Task completion can proceed.");
    }
    Ok(Landed {
        pr: Some(armed.pr),
        merged: !no_wait,
    })
}

/// Later edits in the same Task checkout need a new delivery.
fn merged_task_status(checkout: &Path) -> anyhow::Result<Option<String>> {
    let Some((task, pr, state)) = crate::ops::task::reconcile_checkout_pr(checkout)? else {
        return Ok(None);
    };
    if pr.phase() != PrPhase::Merged {
        return Ok(None);
    }
    let changes = crate::git::git_stdout(
        checkout,
        &["status", "--porcelain", "--", ".", ":(exclude)scratch"],
    )?;
    if !changes.trim().is_empty() {
        return Ok(None);
    }
    let head = crate::git::rev_parse(checkout, "HEAD")?;
    if pr.head_sha() != Some(head.as_str())
        && !crate::ops::landed_at(checkout, &crate::git::integration_base(checkout)?, "HEAD")?
    {
        return Ok(None);
    }
    let next = match state {
        TaskState::Done => format!("Task {} is complete.", task.identifier),
        TaskState::Abandoned => format!("Task {} is abandoned.", task.identifier),
        _ => format!(
            "Complete the accepted outcome with lf task complete {}.",
            task.identifier
        ),
    };
    Ok(Some(format!("Pull request already merged. {next}")))
}

fn outcome_unknown(error: impl Into<anyhow::Error>) -> Error {
    Error::outcome_unknown(&error.into())
}
