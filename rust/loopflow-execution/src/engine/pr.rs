//! Publish, submit, and land the pull request for a checkout.

use std::path::{Path, PathBuf};

use serde::Serialize;

use super::{launch, Error, ErrorCode, Result};
use crate::ops::{LandOptions, PrInfo, Progress};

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
    /// The PR prepared; null when `local` kept everything on this Machine.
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

/// Arguments shared by `lf submit` and `lf land`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LandInput {
    pub strict: bool,
    /// Keep everything on this Machine: no push, no PR.
    pub local: bool,
    /// Arm auto-merge and return without watching or repairing CI.
    pub no_wait: bool,
    pub worktree: Option<String>,
    pub message: Option<String>,
    pub title: Option<String>,
    pub body: Option<String>,
    pub agent: Option<String>,
}

impl LandInput {
    fn options(&self) -> LandOptions {
        LandOptions {
            strict: self.strict,
            local: self.local,
            worktree: self.worktree.clone(),
            commit_message: self.message.clone(),
            pr_title: self.title.clone(),
            pr_body: self.body.clone(),
            agent: self.agent.clone(),
        }
    }
}

/// Push and create or refresh a ready PR.
pub fn publish(
    directory: &Path,
    title: Option<&str>,
    body: Option<&str>,
    agent: Option<&str>,
    progress: &impl Progress,
) -> Result<Published> {
    let repo = repo_root(directory)?;
    let result = crate::ops::create_or_update_pr(
        &repo,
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
        pr: crate::ops::current_pr(&repo).ok().flatten(),
    })
}

/// Sync and mark the exact PR head ready for a teammate to merge.
pub fn submit(directory: &Path, input: &LandInput, progress: &impl Progress) -> Result<Prepared> {
    let repo = repo_root(directory)?;
    let pr = crate::ops::sync_execution::with_sync_retry(
        &repo,
        "submit",
        progress,
        |repo, integrated| {
            if integrated {
                crate::ops::finish_submit_after_sync(repo, &input.options(), progress)
            } else {
                crate::ops::submit(repo, &input.options(), progress)
            }
        },
    )
    .map_err(outcome_unknown)?;
    Ok(Prepared { pr })
}

/// Record the landing Process and keep its exit status, including `GraphHeld`
/// for a held delivery.
pub fn carry_land(
    directory: &Path,
    input: &LandInput,
    progress: &impl Progress,
) -> anyhow::Result<Landed> {
    let repo = crate::repo::require_repo_root(directory, "lf land")?;
    launch::carry(
        "pr.land",
        format!(
            "land {}",
            input
                .worktree
                .clone()
                .or_else(|| crate::git::current_branch(&repo).ok().flatten())
                .unwrap_or_else(|| "the checkout".into())
        ),
    )?;
    land_in(&repo, &input.options(), input.no_wait, progress)
}

/// Arm the checkout's PR and watch for a merge by default.
fn land_in(
    repo: &Path,
    options: &LandOptions,
    no_wait: bool,
    progress: &impl Progress,
) -> anyhow::Result<Landed> {
    use crate::ops::OpsError;
    let (checkout, _) = crate::ops::land::resolve_repos(repo, options.worktree.as_deref())?;
    if !options.local {
        if let Some((task, pr, state)) = crate::ops::task::reconcile_checkout_pr(&checkout)? {
            let unchanged = pr.phase() == loopflow_storage::work::task::PrPhase::Merged
                && crate::git::git_stdout(
                    &checkout,
                    &["status", "--porcelain", "--", ".", ":(exclude)scratch"],
                )?
                .trim()
                .is_empty()
                && (pr.head_sha() == Some(crate::git::rev_parse(&checkout, "HEAD")?.as_str())
                    || crate::ops::landed_at(
                        &checkout,
                        &crate::git::integration_base(&checkout)?,
                        "HEAD",
                    )?);
            if unchanged {
                let next = match state {
                    crate::durable::TaskState::Done => {
                        format!("Task {} is complete.", task.identifier)
                    }
                    crate::durable::TaskState::Abandoned => {
                        format!("Task {} is abandoned.", task.identifier)
                    }
                    _ => format!(
                        "Complete the accepted outcome with lf task complete {}.",
                        task.identifier
                    ),
                };
                progress.status(&format!("Pull request already merged. {next}"));
                return Ok(Landed {
                    pr: None,
                    merged: true,
                });
            }
        }
    }
    // The wave home stays put on land.
    let pr =
        crate::ops::sync_execution::with_sync_retry(repo, "land", progress, |repo, integrated| {
            if integrated {
                crate::ops::finish_arm_after_sync(repo, options, progress, &|_| {})
            } else {
                crate::ops::arm(repo, options, progress)
            }
        })?;
    let Some(pr) = pr else {
        return Ok(Landed {
            pr: None,
            merged: false,
        });
    };
    if !no_wait {
        crate::agent::register_interrupt_cleanup(|| {
            eprintln!("Landing wait interrupted; merge intent retained.");
        });
        crate::ops::pr_landing::wait_for_merge(repo, options, &pr).map_err(
            |error| match error {
                OpsError::DeliveryHeld(reason) => {
                    anyhow::Error::new(crate::process::GraphHeld(reason))
                }
                error => anyhow::Error::new(error),
            },
        )?;
        progress.status("Pull request merged; Task completion can proceed.");
        return Ok(Landed {
            pr: Some(pr),
            merged: true,
        });
    }
    let head = pr
        .head_sha
        .as_deref()
        .expect("arming records the exact PR head");
    progress.status(&format!(
        "PR #{} armed for auto-merge at {head}; nothing is watching. Run `lf land` to watch and repair CI.",
        pr.number
    ));
    Ok(Landed {
        pr: Some(pr),
        merged: false,
    })
}

fn repo_root(directory: &Path) -> Result<PathBuf> {
    crate::repo::require_repo_root(directory, "this command")
        .map_err(|error| Error::refused(&error, ErrorCode::Invalid))
}

fn outcome_unknown(error: impl Into<anyhow::Error>) -> Error {
    Error::outcome_unknown(&error.into())
}
