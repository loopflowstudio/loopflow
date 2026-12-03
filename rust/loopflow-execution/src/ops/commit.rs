use std::collections::HashSet;
use std::path::Path;
use std::process::Command;

use serde::Deserialize;

use crate::agent::{run_agent, AgentConfig, ProcessConfig};
use crate::config::load_config;
use crate::git::{
    commit, current_branch, git_stdout, git_stdout_inheriting, has_staged_changes, is_clean, push,
    push_with_upstream, stage_all,
};
use crate::graph::load_skill;

use crate::ops::error::{OpsError, OpsResult};
use crate::ops::progress::Progress;
use crate::prompt::change::{Change, ChangeRange};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommitPush {
    Local,
    OffDefaultBranch,
    Always,
}

#[derive(Debug, Clone)]
pub struct CommitOptions<'a> {
    pub add: bool,
    pub push: CommitPush,
    pub paths: &'a [String],
    pub task: &'a str,
    pub message: Option<&'a str>,
    pub agent: Option<&'a str>,
}

impl<'a> CommitOptions<'a> {
    pub fn for_task(task: &'a str) -> Self {
        Self {
            add: false,
            push: CommitPush::Local,
            paths: &[],
            task,
            message: None,
            agent: None,
        }
    }
}

/// Commit an explicit document selection using an independent index. The real
/// index retains unrelated staged work, and scratch remains on disk.
pub fn commit_selected(repo: &Path, paths: &[String], message: Option<&str>) -> OpsResult<()> {
    commit_selected_with(repo, paths, message, &|_| {}, Selection::Stage)
}

enum Selection {
    Stage,
    UntrackScratch,
}

pub(super) fn untrack_scratch(repo: &Path, paths: &[String]) -> OpsResult<()> {
    commit_selected_with(
        repo,
        paths,
        Some("Untrack added scratch files"),
        &|_| {},
        Selection::UntrackScratch,
    )
}

fn commit_selected_with(
    repo: &Path,
    paths: &[String],
    message: Option<&str>,
    inherit_git: &impl Fn(&mut Command),
    selection: Selection,
) -> OpsResult<()> {
    let message =
        message.ok_or_else(|| OpsError::Message("selected-path commits require -m".into()))?;
    let _mutation = crate::ops::task::lock_task_pr_mutation(repo)?;
    restart_landed_persistent(repo)?;
    let directory = tempfile::tempdir()?;
    let index = directory.path().join("index");
    let inherit_index = |command: &mut Command| {
        inherit_git(command);
        command.env("GIT_INDEX_FILE", &index);
    };
    let run = |args: &[&str]| git_stdout_inheriting(repo, args, &inherit_index);
    run(&["read-tree", "HEAD"])?;
    let paths: Vec<_> = paths.iter().map(String::as_str).collect();
    if !paths.is_empty() {
        match selection {
            Selection::UntrackScratch => {
                crate::git::scratch::untrack(repo, &paths, &inherit_index)?;
            }
            Selection::Stage => {
                crate::git::ensure_scratch_excluded(repo)?;
                let mut args = vec!["--literal-pathspecs", "ls-files", "-z", "--"];
                args.extend_from_slice(&paths);
                let tracked = run(&args)?;
                let tracked: HashSet<_> = tracked.split_terminator('\0').collect();
                let (tracked, untracked): (Vec<_>, Vec<_>) = paths
                    .iter()
                    .copied()
                    .partition(|path| tracked.contains(path));
                // Git's add -A refuses even tracked selections inside an ignored directory.
                for (flag, paths) in [("-u", tracked), ("-A", untracked)] {
                    if !paths.is_empty() {
                        let mut args = vec!["--literal-pathspecs", "add", flag, "--"];
                        args.extend(paths);
                        run(&args)?;
                    }
                }
            }
        }
    }
    if !has_staged_changes(repo, &inherit_index)? {
        return Err(OpsError::Message(
            "Nothing selected to commit; edit the selected files or select changed paths.".into(),
        ));
    }
    commit(repo, message, &inherit_index)?;
    let mut reset = vec!["--literal-pathspecs", "reset", "-q", "HEAD", "--"];
    reset.extend(paths);
    git_stdout_inheriting(repo, &reset, inherit_git).map_err(|error| {
        OpsError::Message(format!("commit saved; index refresh failed: {error}"))
    })?;
    Ok(())
}

/// Whenever a persistent checkout is about to commit or publish, drop history
/// its merged PRs already delivered. Nothing has to observe the merge itself.
pub(crate) fn restart_landed_persistent(repo: &Path) -> OpsResult<()> {
    if crate::git::worktrees::is_persistent_worktree(repo)?
        && crate::ops::sync::restart_landed_branch(repo)?
    {
        eprintln!("Earlier commits have merged; restarted this branch from the default branch.");
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommitResult {
    pub committed: bool,
    pub pushed: bool,
}

/// Commit the selection or the worktree, then push an eligible checkpoint.
pub fn commit_workflow(
    repo: &Path,
    options: &CommitOptions<'_>,
    progress: &impl Progress,
    inherit_git: &impl Fn(&mut Command),
) -> OpsResult<CommitResult> {
    let finish = |committed| -> OpsResult<CommitResult> {
        let pushed = match options.push {
            CommitPush::Local => false,
            CommitPush::OffDefaultBranch => off_default_branch(repo)?,
            CommitPush::Always => true,
        };
        if pushed {
            progress.status("Pushing...");
            push_with_upstream_if_needed(repo, inherit_git)
                .map_err(|error| OpsError::PushFailed(error.to_string().trim_end().to_string()))?;
        }
        Ok(CommitResult { committed, pushed })
    };
    if !options.paths.is_empty() {
        commit_selected_with(
            repo,
            options.paths,
            options.message,
            inherit_git,
            Selection::Stage,
        )?;
        return finish(true);
    }

    restart_landed_persistent(repo)?;
    if options.add {
        progress.status("Staging changes...");
        stage_all(repo, inherit_git)?;
    } else {
        crate::git::ensure_scratch_excluded(repo)?;
    }

    if !has_staged_changes(repo, inherit_git)? {
        // Staging a working-tree reversal can restore HEAD's tree. A clean
        // checkout can still have a local checkpoint to publish.
        if is_clean(repo)? {
            progress.status("Nothing to commit");
            return finish(false);
        }
        progress.status("Nothing staged to commit");
        return Ok(CommitResult {
            committed: false,
            pushed: false,
        });
    }

    let message = if let Some(message) = options
        .message
        .map(str::trim)
        .filter(|message| !message.is_empty())
    {
        message.to_string()
    } else {
        progress.status("Generating commit message...");
        match generate_commit_message(repo, options.agent) {
            Ok(message) => message.text(),
            Err(error) => {
                progress.error(&error.to_string());
                format!("lf {}", options.task)
            }
        }
    };

    progress.status("Committing...");
    commit(repo, &message, inherit_git)?;
    finish(true)
}

#[derive(Debug, Deserialize)]
struct CommitMessage {
    title: String,
    body: String,
}

impl CommitMessage {
    fn text(&self) -> String {
        match self.body.trim() {
            "" => self.title.trim().to_string(),
            body => format!("{}\n\n{body}", self.title.trim()),
        }
    }
}

/// Commit what a skill left as `lf <step>: <what changed>` with a body, and
/// push the branch unless it is the default branch, including commits the
/// skill made itself. The `commit-message` skill writes the message on its
/// own configured agents unless this command names one. Without an answer
/// the title is `lf <step>: checkpoint`.
///
/// # Errors
/// Returns the Git failure when staging, committing or pushing fails.
pub fn commit_step(
    repo: &Path,
    step: &str,
    agent: Option<&str>,
    progress: &impl Progress,
) -> OpsResult<bool> {
    stage_all(repo, &|_| {})?;
    // The index can change while the agent writes. commit_workflow reads it again.
    let written = if has_staged_changes(repo, &|_| {})? {
        progress.status("Writing the commit message...");
        generate_commit_message(repo, agent)
            .inspect_err(|error| progress.error(&error.to_string()))
            .ok()
    } else {
        None
    };
    commit_workflow(
        repo,
        &CommitOptions {
            push: CommitPush::OffDefaultBranch,
            message: Some(&step_commit_message(step, written.as_ref())),
            ..CommitOptions::for_task(step)
        },
        progress,
        &|_| {},
    )
    .map(|result| result.committed)
}

/// Whether a finished skill step left work for [`commit_step`]: edits to
/// commit, or commits a branch other than the default hasn't pushed. A
/// checkout Git can't read has nothing to commit.
pub fn step_commit_pending(repo: &Path) -> bool {
    let unpushed = || -> OpsResult<bool> {
        if !off_default_branch(repo)? {
            return Ok(false);
        }
        Ok(match crate::git::rev_parse(repo, "@{upstream}") {
            Ok(upstream) => upstream != crate::git::rev_parse(repo, "HEAD")?,
            Err(_) => true,
        })
    };
    !is_clean(repo).unwrap_or(true) || unpushed().unwrap_or(false)
}

fn off_default_branch(repo: &Path) -> OpsResult<bool> {
    let default_branch = crate::git::get_default_branch(repo)?;
    Ok(current_branch(repo)?.is_some_and(|branch| branch != default_branch))
}

fn step_commit_message(step: &str, written: Option<&CommitMessage>) -> String {
    match written.filter(|message| !message.title.trim().is_empty()) {
        Some(message) => format!("lf {step}: {}", message.text()),
        None => format!("lf {step}: checkpoint"),
    }
}

/// A hung provider must not hold the Graph or the skill run that asked.
const COMMIT_MESSAGE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(300);

fn generate_commit_message(repo: &Path, agent: Option<&str>) -> OpsResult<CommitMessage> {
    let skill = load_skill("commit-message", repo)
        .map_err(|err| OpsError::Message(format!("commit-message skill not found: {err}")))?;
    let template = skill
        .content
        .clone()
        .ok_or_else(|| OpsError::Message("commit-message skill has no content".to_string()))?;

    let change = Change::read(repo, ChangeRange::Staged)?.prompt_section();

    let prompt = format!(
        "{template}\n\n## Change\n{change}\n\
         Return exactly one JSON object with this schema:\n\
         {{\"title\":\"...\",\"body\":\"...\"}}\n\
         No markdown fences. No explanation."
    );

    let process = ProcessConfig {
        stream: false,
        timeout: Some(COMMIT_MESSAGE_TIMEOUT),
        ..Default::default()
    };
    let launch = message_launch(repo, &skill, agent, prompt)?;
    let failure = match run_agent(&launch, &process, crate::harness::LaunchKind::Batch) {
        Ok(result) if result.exit_code == 0 => {
            let combined = format!("{}\n{}", result.stdout, result.stderr);
            if let Some(message) = parse_commit_message(&combined) {
                return Ok(message);
            }
            "no commit message in the reply".to_owned()
        }
        Ok(result) => format!("exit {}: {}", result.exit_code, result.stderr.trim()),
        Err(error) => error.to_string(),
    };
    Err(OpsError::Message(format!(
        "commit message generation failed ({failure})"
    )))
}

/// The launch that writes a message for `skill`. The skill's own `agent`,
/// `default_agent` and `agents` lead, so a cheap model can be chosen for
/// `commit-message` or `pr-message` alone, and the rest of the order is where
/// the launch moves when a provider refuses it.
pub(crate) fn message_launch(
    repo: &Path,
    skill: &crate::graph::Skill,
    agent: Option<&str>,
    prompt: String,
) -> OpsResult<AgentConfig> {
    let config = load_config(Some(repo))?.unwrap_or_default();
    let mut config = crate::config::settings::resolve(&config, Some(skill))?.config;
    if let Some(agent) = agent {
        config.agent = Some(agent.to_owned());
    }
    let (agent, fallback_agents) = crate::agent::MachineAgents::default().choose(&config)?;
    Ok(AgentConfig {
        chrome: config.chrome,
        codex_service_tier: config.codex.service_tier,
        task_prompt: prompt,
        cwd: Some(repo.to_path_buf()),
        yolo: config.yolo,
        fallback_agents,
        ..AgentConfig::new(agent)
    })
}

fn parse_commit_message(raw: &str) -> Option<CommitMessage> {
    let trimmed = raw.trim();
    // Try direct JSON parse
    if let Ok(msg) = serde_json::from_str::<CommitMessage>(trimmed) {
        return Some(msg);
    }
    // Try fenced JSON
    if let Some(start) = trimmed.find("```json") {
        let rest = &trimmed[start + "```json".len()..];
        if let Some(end) = rest.find("```") {
            if let Ok(msg) = serde_json::from_str::<CommitMessage>(rest[..end].trim()) {
                return Some(msg);
            }
        }
    }
    // Try extracting JSON object
    let start = trimmed.find('{')?;
    let end = trimmed.rfind('}')?;
    if end <= start {
        return None;
    }
    serde_json::from_str::<CommitMessage>(&trimmed[start..=end]).ok()
}

pub(crate) fn push_with_upstream_if_needed(
    repo: &Path,
    inherit_git: &impl Fn(&mut Command),
) -> OpsResult<()> {
    // Every ordinary Loopflow branch push shares the Task settlement fence.
    // After a commit, a changed HEAD clears a head-pinned merge request (and
    // revokes Auto remotely) before Git can expose the new head. Same-head
    // publication remains a no-op and preserves the request.
    let _mutation = crate::ops::task::lock_task_pr_mutation(repo)?;
    crate::ops::task::clear_task_pr_merge_before_head_mutation(repo, false, inherit_git)?;
    push_with_upstream_if_needed_locked(repo, inherit_git)
}

fn push_with_upstream_if_needed_locked(
    repo: &Path,
    inherit_git: &impl Fn(&mut Command),
) -> OpsResult<()> {
    let branch =
        current_branch(repo)?.ok_or_else(|| OpsError::Message("not on a branch".into()))?;
    let remote_ref = format!("refs/remotes/origin/{branch}");
    if let Ok(previous) = crate::git::rev_parse(repo, &remote_ref) {
        if !crate::git::is_ancestor(repo, &previous, "HEAD")? {
            let base = crate::git::integration_base(repo)?;
            if crate::git::is_ancestor(repo, &base, "HEAD")?
                && crate::ops::sync::landed_at(repo, &base, &previous)?
            {
                let reference = format!("refs/heads/{branch}");
                let remote = git_stdout(repo, &["ls-remote", "--heads", "origin", &reference])?;
                if remote.split_whitespace().next() == Some(previous.as_str()) {
                    // Replace only the exact head delivered to a base retained
                    // in HEAD. Divergent rewrites and concurrent pushes survive.
                    let lease = format!("--force-with-lease={reference}:{previous}");
                    return git_stdout_inheriting(
                        repo,
                        &["push", &lease, "-u", "origin", &reference],
                        inherit_git,
                    )
                    .map(|_| ())
                    .map_err(OpsError::from);
                }
            }
        }
    }
    let output = std::process::Command::new("git")
        .arg("rev-parse")
        .arg("--abbrev-ref")
        .arg("--symbolic-full-name")
        .arg("@{upstream}")
        .current_dir(repo)
        .output()?;

    if output.status.success() {
        push(repo, false, inherit_git)?;
        return Ok(());
    }

    push_with_upstream(repo, "origin", &branch, inherit_git)?;
    Ok(())
}

pub(crate) fn verify_remote_branch_head(
    repo: &Path,
    branch: &str,
    expected_head: &str,
) -> OpsResult<()> {
    let reference = format!("refs/heads/{branch}");
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["ls-remote", "--heads", "origin", &reference])
        .output()?;
    if !output.status.success() {
        return Err(OpsError::CommandFailed {
            command: format!("git ls-remote --heads origin {reference}"),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        });
    }
    let remote_head = String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_string();
    if remote_head != expected_head {
        return Err(OpsError::Message(format!(
            "origin/{branch} is {remote_head}, expected the pushed head {expected_head}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{step_commit_message, CommitMessage};

    #[test]
    fn step_commits_name_the_skill_before_what_changed() {
        let written = CommitMessage {
            title: "Count retries per Task".into(),
            body: "The board read attempts from the wrong row.".into(),
        };
        assert_eq!(
            step_commit_message("implement", Some(&written)),
            "lf implement: Count retries per Task\n\nThe board read attempts from the wrong row."
        );
        let untitled = CommitMessage {
            title: " ".into(),
            body: "orphan body".into(),
        };
        assert_eq!(
            step_commit_message("implement", Some(&untitled)),
            "lf implement: checkpoint"
        );
        assert_eq!(
            step_commit_message("reflect", None),
            "lf reflect: checkpoint"
        );
    }
}
