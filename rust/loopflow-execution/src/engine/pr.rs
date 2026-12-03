//! Publish, submit, and land the pull request for a checkout.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{launch, Error, ErrorCode, Result};
use crate::ops::{LandOptions, PrInfo, Progress};

/// What `pr.publish` left on the provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Published {
    pub url: String,
    /// The PR was created now; false when an existing one was refreshed.
    pub created: bool,
    /// The PR as the provider reports it afterwards, when it does.
    pub pr: Option<PrInfo>,
}

/// What `pr.submit` prepared.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Prepared {
    /// The PR prepared; null when `local` kept everything on this Machine.
    pub pr: Option<PrInfo>,
}

/// What `lf land` reached.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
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
    /// `pr.land` only: wait for the verified merge, repairing failing CI.
    pub wait_and_fix: bool,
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
            wait_and_fix: self.wait_and_fix,
            worktree: self.worktree.clone(),
            commit_message: self.message.clone(),
            pr_title: self.title.clone(),
            pr_body: self.body.clone(),
            agent: self.agent.clone(),
        }
    }
}

/// `pr.publish`: push and create or refresh a ready PR, as `lf publish`
/// does; no review surface opens.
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

/// `pr.submit`: sync, clear committed scratch additions and mark the PR
/// ready for a teammate's merge, as `lf submit` does.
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

/// `pr.land`: start `lf land …` detached and return the Process carrying
/// it. Landing syncs first, which may launch an agent to resolve conflicts;
/// with `wait_and_fix` the Process stays until the merge is verified.
pub fn land(directory: &Path, input: &LandInput) -> Result<launch::Launched> {
    launch::start(directory, &spell_land(input))
}

pub fn spell_land(input: &LandInput) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(agent) = &input.agent {
        args.extend(["--agent".to_owned(), agent.clone()]);
    }
    args.push("land".to_owned());
    for (flag, on) in [
        ("--strict", input.strict),
        ("--local", input.local),
        ("--no-wait", !input.wait_and_fix),
    ] {
        if on {
            args.push(flag.to_owned());
        }
    }
    for (flag, value) in [
        ("--worktree", &input.worktree),
        ("--message", &input.message),
        ("--title", &input.title),
        ("--body", &input.body),
    ] {
        if let Some(value) = value {
            args.extend([flag.to_owned(), value.clone()]);
        }
    }
    args.push("--json".to_owned());
    args
}

/// `lf land` in this process. Started by [`land`], it reports its Process
/// first and carries on in its own log. Its errors keep their exit status: a
/// held delivery is `GraphHeld`.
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
    land_in(&repo, &input.options(), progress)
}

/// Arm the checkout's PR, and with `wait_and_fix` stay until it merges. A PR
/// that already merged with nothing new to push is reported without a push.
fn land_in(repo: &Path, options: &LandOptions, progress: &impl Progress) -> anyhow::Result<Landed> {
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
    if options.wait_and_fix {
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

#[cfg(test)]
mod tests {
    use super::Published;

    fn result<T: serde::de::DeserializeOwned + serde::Serialize>(raw: &str) -> T {
        let message: serde_json::Value = serde_json::from_str(raw).unwrap();
        let typed: T = serde_json::from_value(message["result"].clone()).unwrap();
        assert_eq!(serde_json::to_value(&typed).unwrap(), message["result"]);
        typed
    }

    #[test]
    fn receipts_match_the_shared_fixtures_without_defaults() {
        let published: Published = result(include_str!(
            "../../tests/fixtures/dto/server/pr_published.json"
        ));
        assert_eq!(published.pr.as_ref().map(|pr| pr.number), Some(1813));
        assert!(
            serde_json::from_str::<Published>(r#"{"url":"https://example.com/pr/1"}"#).is_err()
        );
    }
}
