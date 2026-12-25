use crate::agent::{run_agent, ProcessConfig};
use crate::config::{load_config_or_default, Config};
use crate::git::{current_branch, get_default_branch};
use crate::graph::load_skill;
use crate::harness::Mode;
use crate::ops::telemetry::record_ops_metric;
use crate::ops::{
    abort_sync_for_resolution, plan_sync, recover_sync, sync_class_name, sync_strategy_name,
    OpsError, Progress, SyncOptions,
};
use crate::prompt::process::{prepare_process_prompt, ContextSourceOverrides, ProcessPromptInput};
use anyhow::{anyhow, Result};
use loopflow_storage::session::SessionWork;
use std::path::Path;
use std::process::Command;
use std::time::Instant;

pub(super) fn run_sync_in(
    repo_root: &Path,
    input: &crate::engine::checkout::SyncInput<'_>,
    delivery: &super::workspace::WorkspaceDelivery,
    progress: &impl Progress,
) -> Result<crate::engine::checkout::Sync> {
    use crate::engine::checkout::Sync;
    let crate::engine::checkout::SyncInput {
        mut onto,
        preview: plan_only,
        manual,
        continue_sync,
        abort,
        adopt,
    } = *input;
    if onto.is_some() && (continue_sync || abort) {
        return Err(anyhow!(
            "a sync target cannot be combined with --continue or --abort"
        ));
    }
    if adopt && !(continue_sync || abort) {
        return Err(anyhow!(
            "--adopt is only valid with `lf sync --continue` or `lf sync --abort`"
        ));
    }
    if continue_sync {
        super::sync::continue_sync_for(repo_root, adopt, delivery)?;
        return Ok(Sync::Finished {
            message: "Sync complete; branch remains local.".into(),
        });
    }
    if abort {
        abort_sync_for_resolution(repo_root, adopt)?;
        return Ok(Sync::Finished {
            message: "Sync aborted.".into(),
        });
    }
    if !plan_only {
        crate::engine::launch::carry(
            "workspace.sync",
            format!("sync onto {}", onto.unwrap_or("the branch it follows")),
        )?;
    }
    let started = Instant::now();
    let default = get_default_branch(repo_root)?;
    let upstream = crate::git::default_branch_upstream(repo_root, &default)?;
    let on_main = current_branch(repo_root)?.as_deref() == Some(&default);
    if !plan_only && (onto.is_none() || (on_main && onto == Some(upstream.as_str()))) {
        crate::ops::checkout::refresh_main(repo_root, progress)?;
        if on_main {
            return Ok(Sync::Finished {
                message: "Main is current; unpublished commits and edits remain local.".into(),
            });
        }
    }
    // Another open Task as the target stacks this Task on it; the stacked sync
    // below then merges the parent the record now names.
    if let Some(target) =
        onto.filter(|target| !plan_only && !on_main && *target != default && *target != upstream)
    {
        if let Some(parent) = crate::ops::task::open_task_named(repo_root, target)? {
            progress.status(&crate::ops::task::stack_task(
                repo_root,
                &parent,
                &delivery.task,
            )?);
            onto = None;
        }
    }
    // An explicit default branch detaches the child using its recorded fork;
    // ordinary sync continues to follow the live parent.
    let base = if on_main {
        None
    } else {
        Some(crate::ops::checkout::checkout_base_for(
            repo_root, &default, delivery,
        )?)
    };
    let stacked = base.as_ref().and_then(|base| base.stack());
    let detach =
        stacked.is_some() && onto.is_some_and(|target| target == default || target == upstream);
    if let (Some(_), Some(onto), false) = (stacked, onto, detach) {
        return Err(anyhow!(
            "{onto} names no other open Task; name one to restack this Task on it, the default branch to detach it, or omit the target to sync its parent"
        ));
    }
    let fork_base = stacked.map(|stacked| stacked.fork_base.clone());
    let target = match (&base, onto) {
        _ if detach => upstream.clone(),
        (_, Some(onto)) => onto.to_string(),
        (Some(base), None) => base.sync_ref(&default)?,
        (None, None) => upstream.clone(),
    };
    let target = target.as_str();
    if !plan_only {
        crate::git::fetch_tracking_ref(repo_root, target)?;
    }
    // Classify against the tree holding the caller's edits. The plan that
    // runs is the one the metric records.
    let mut plan = plan_sync(repo_root, Some(target), fork_base.clone())?;
    if plan_only {
        return Ok(Sync::Planned { plan });
    }
    // Checkpoint ordinary edits so their conflicts reach the merge resolver,
    // rather than surfacing during stash restoration after the resolver is gone.
    // The checkpoint moves HEAD, so plan again against it.
    if !manual
        && !on_main
        && matches!(plan.strategy, crate::ops::SyncStrategy::MergeTarget)
        && crate::git::intervention_state(repo_root)?.is_none()
        && checkpoint_uncommitted_work(
            repo_root,
            &format!("Checkpoint edits before syncing onto {}", plan.base_ref),
        )?
    {
        progress.status("Committed uncommitted edits before merging.");
        plan = plan_sync(repo_root, Some(target), fork_base.clone())?;
    }
    let options = SyncOptions {
        onto: plan.base_ref.clone(),
        push: !manual && !on_main,
        fork_base,
    };
    let (verification, agent_launched) = if manual {
        (
            super::sync::sync_with_plan_for(repo_root, &options, &plan, delivery, progress)?,
            false,
        )
    } else {
        let recovery_config = load_config_or_default(Some(repo_root));
        crate::ops::checkout::with_preserved_edits(repo_root, || {
            match super::sync::sync_with_plan_for(repo_root, &options, &plan, delivery, progress) {
                Ok(verification) => Ok((verification, false)),
                Err(OpsError::SyncConflict {
                    onto,
                    detail,
                    recovery,
                }) => Ok((
                    resolve_sync_conflict(
                        repo_root,
                        &onto,
                        &detail,
                        recovery,
                        progress,
                        &recovery_config,
                        None,
                    )?,
                    true,
                )),
                Err(err) => Err(err),
            }
        })?
    };
    if manual {
        return Ok(Sync::Finished {
            message: format!(
                "Synced onto {}; the sync and edits remain local.",
                plan.base_ref
            ),
        });
    }
    record_ops_metric(
        repo_root,
        serde_json::json!({
            "op": "sync",
            "branch": plan.branch,
            "base_ref": plan.base_ref,
            "class": sync_class_name(&plan.class),
            "strategy": sync_strategy_name(&plan.strategy),
            "unique_commits": verification.unique_commits,
            "changed_files": plan.changed_files.len(),
            "protected": matches!(plan.class, crate::ops::SyncClass::Protected),
            "agent_launched": agent_launched,
            "duration_ms": started.elapsed().as_millis(),
            "exit_status": "ok",
        }),
    );
    Ok(Sync::Finished {
        message: format!("Synced onto {}.", plan.base_ref),
    })
}

/// Checkpoint ordinary edits while retaining telemetry's staged and working contents.
/// Returns whether there was anything to commit.
pub fn checkpoint_uncommitted_work(repo: &Path, message: &str) -> Result<bool> {
    // A literal `.lf/tmp` prefix makes Git reject the pathspec when ignored.
    // Use the same rooted glob when staging and refreshing the real index.
    const EXCLUDE_TELEMETRY: &str = ":(exclude,top,glob)[.]lf/tmp/**";
    crate::git::git_stdout(repo, &["add", "-A", "--", ":/", EXCLUDE_TELEMETRY])?;
    // Start from the staged tree so explicitly staged ignored user files survive.
    // Excluding telemetry from `add` alone cannot exclude already-staged entries.
    let staged_tree = crate::git::git_stdout(repo, &["write-tree"])?;
    let directory = tempfile::tempdir()?;
    let index = directory.path().join("index");
    let inherit_index = |command: &mut Command| {
        command.env("GIT_INDEX_FILE", &index);
    };
    let run = |args: &[&str]| crate::git::git_stdout_inheriting(repo, args, &inherit_index);
    run(&["read-tree", staged_tree.trim()])?;
    run(&["reset", "-q", "HEAD", "--", ":(top,glob)[.]lf/tmp/**"])?;
    if !crate::git::has_staged_changes(repo, &inherit_index)? {
        return Ok(false);
    }
    crate::git::commit(repo, message, &inherit_index)?;
    // Refresh only committed paths; the merge's existing preservation wrapper
    // carries the remaining telemetry through the merge with its index intact.
    crate::git::git_stdout(
        repo,
        &["reset", "-q", "HEAD", "--", ":/", EXCLUDE_TELEMETRY],
    )
    .map_err(|error| anyhow!("checkpoint saved; index refresh failed: {error}"))?;
    Ok(true)
}

#[derive(Debug, serde::Deserialize)]
#[serde(tag = "status", content = "summary", rename_all = "snake_case")]
enum SyncConflictConclusion {
    Resolved(serde::de::IgnoredAny),
    NeedsJudgment(String),
}

/// Run one conflict resolution under the owning operation's scoped IDs.
/// The agent continues the existing sequencer. The caller keeps ownership
/// and performs verification and the single push.
pub(super) fn resolve_sync_conflict(
    repo_root: &Path,
    onto: &str,
    detail: &str,
    recovery: Option<Box<crate::ops::SyncRecovery>>,
    progress: &impl Progress,
    config: &Config,
    unattended: Option<SessionWork>,
) -> Result<crate::ops::SyncVerification, OpsError> {
    let recovery = recovery
        .ok_or_else(|| OpsError::Message("sync conflict has no owned recovery operation".into()))?;
    let context = format!(
        "<lf:sync-conflict>\nSync onto: {onto}\n{detail}\nContinue the existing owned sequencer; do not start another sync or push.\n</lf:sync-conflict>"
    );
    progress.status("Launching sync agent to resolve conflicts...");
    let recovery_head = recovery.original_head().to_owned();
    recover_sync(*recovery, || {
        let abort_on_failure = unattended.is_some();
        let judgment = |summary| OpsError::SyncNeedsJudgment {
            onto: onto.to_owned(),
            summary,
        };
        let answer = match run_resolver(repo_root, context, config, unattended) {
            Ok(answer) => answer,
            Err(error) if abort_on_failure => return Err(judgment(error.to_string())),
            Err(error) => return Err(OpsError::Message(error.to_string())),
        };
        let verdict = super::parse_conclusion("sync-conflicts", &answer);
        if let Ok(SyncConflictConclusion::NeedsJudgment(summary)) = verdict {
            return Err(judgment(summary));
        }
        if abort_on_failure
            && (crate::git::intervention_state(repo_root)?.is_some()
                || crate::git::rev_parse(repo_root, "HEAD")? == recovery_head)
        {
            return Err(judgment("sync-conflicts left the merge unfinished".into()));
        }
        // Older resolvers only ran --continue. finish_sync still proves
        // ancestry and branch identity before any push.
        Ok(())
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Integration {
    Required,
    Completed,
}

/// Run a PR-mutating op; on a sync conflict, launch the sync agent to
/// resolve it and retry once. A second conflict is a real error.
pub(super) fn with_sync_retry<T>(
    repo_root: &Path,
    label: &str,
    progress: &impl Progress,
    op: impl Fn(Integration) -> Result<T, OpsError>,
) -> Result<T, OpsError> {
    match op(Integration::Required) {
        Err(OpsError::SyncConflict {
            onto,
            detail,
            recovery,
        }) => {
            resolve_sync_conflict(
                repo_root,
                &onto,
                &detail,
                recovery,
                progress,
                &load_config_or_default(Some(repo_root)),
                None,
            )?;
            progress.status(&format!("Retrying {label} after sync..."));
            op(Integration::Completed)
        }
        result => result,
    }
}

fn run_resolver(
    repo_root: &Path,
    context: String,
    config: &Config,
    work: Option<SessionWork>,
) -> Result<String> {
    let skill_name = "sync-conflicts";
    let skill = load_skill(skill_name, repo_root)?;
    let mut prepared = prepare_process_prompt(
        config,
        ProcessPromptInput {
            repo_root: repo_root.to_path_buf(),
            skill: Some(skill_name.to_string()),
            resolved_skill: Some(skill),
            mode: Mode::Headless,
            message: Some(context),
            source_overrides: ContextSourceOverrides {
                // Sync conflicts already name the affected paths in `context`.
                // Embedding every authored file here makes the task prompt grow
                // with the branch and can exceed the OS argument limit before
                // the resolver starts. The agent has the repository as its cwd
                // and can inspect the conflict in place.
                diff_files: Some(false),
                diff: Some(false),
                ..Default::default()
            },
            ..ProcessPromptInput::default()
        },
    )?;

    prepared.config.output_schema = Some(super::conclusion_schema(["resolved", "needs_judgment"]));
    let agent = &prepared.config.agent;
    let provider = agent.harness.as_str().to_owned();
    let model = agent.model.clone();
    let cwd = prepared
        .config
        .cwd
        .clone()
        .unwrap_or_else(|| repo_root.to_path_buf());
    let context = crate::trace::PreparedTurnContext::from_prompts(
        &crate::agent::system_prompt_with_structured_replies(&prepared.config),
        &prepared.config.task_prompt,
    );
    let stream = work.is_none();
    let capture = crate::session_record::SessionRecorder::begin_with_context(
        crate::session_record::SessionCaptureSpec {
            harness: provider,
            model,
            surface: "headless".to_string(),
            cwd,
            repo: Some(repo_root.to_path_buf()),
            worktree: Some(repo_root.to_path_buf()),
            skill: Some(skill_name.to_string()),
            subjects: Vec::new(),
            graph: crate::session_record::SessionGraphMembership::Independent,
            work,
        },
        &context,
        Some(crate::session_record::AgentProcessRequest::from_prepared(
            &prepared.config,
        )?),
    )
    .map(crate::process::LfProcessRuntime::new)?;

    let launch = prepared.config;
    let process = ProcessConfig {
        stream,
        runtime: Some(capture.clone()),
        ..Default::default()
    };

    let result = run_agent(&launch, &process, crate::harness::LaunchKind::Batch);
    let outcome = match &result {
        Ok(result) if result.exit_code == 0 => "completed",
        Ok(_) | Err(_) => "failed",
    };
    let recording = capture.recording();
    capture.finish(outcome)?;
    let result = result?;
    if result.exit_code != 0 {
        let reason = result.stderr.trim();
        let reason = if reason.is_empty() {
            String::new()
        } else {
            format!("\n{reason}")
        };
        return Err(anyhow!(
            "agent exited with code {} while resolving {skill_name}{reason}",
            result.exit_code
        ));
    }
    if let Some(recording) = recording {
        if let Ok(Some(answer)) =
            crate::transcript::answer::input_final_answer(&recording.store, &capture.artifact_key())
        {
            return Ok(answer);
        }
    }
    Ok(result.stdout)
}
