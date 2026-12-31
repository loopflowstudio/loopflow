//! Task status, changes and diffs.

use super::{
    block_on_task, comparison_context, completion_pending, completion_refusal, repository_for_task,
    resolve_task_agent, task_configuration_refusal, task_error, task_event_process_refusal,
    task_store, task_worktree_blocker, ChangedLines, TaskChangedFile, TaskChangesSnapshot,
    TaskCommit, TaskComparison, TaskDiffSnapshot, TaskSnapshot,
};
use crate::ops::util::{git_output, git_output_bytes};
use crate::ops::workspace::files::{
    resolve_file_base, validate_workspace_relative_path, MAX_FILE_BYTES,
};
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

use crate::ops::error::OpsResult;
use crate::ops::task_actions::{
    derive_task_actions, paused_task_reason, TaskActionEvidence, TaskActionModel,
};
use crate::store::SharedStore;
use loopflow_model::durable::MachineId;
use loopflow_storage::work::task::{PrPhase, Task, TaskPr};

pub fn task_snapshot(task: &Task, merges: fn(&[String]) -> bool) -> OpsResult<TaskSnapshot> {
    block_on_task(async {
        let store = task_store().await?;
        read_task_snapshot(&store, task.clone(), merges).await
    })
}

pub(super) async fn read_task_snapshot(
    store: &SharedStore,
    mut task: Task,
    merges: fn(&[String]) -> bool,
) -> OpsResult<TaskSnapshot> {
    let (local, ownership) = store
        .sqlite
        .saved_task_ownership(&task.id)
        .map_err(task_error)?;
    if ownership.owner_elsewhere(&local).is_some() {
        task.worktree = None;
    }
    snapshot_here(store, task, local, merges).await
}

pub(super) async fn snapshot_here(
    store: &SharedStore,
    task: Task,
    local: MachineId,
    merges: fn(&[String]) -> bool,
) -> OpsResult<TaskSnapshot> {
    let work = store.sqlite.work_by_id(&task.id).map_err(task_error)?;
    let wave = match work.and_then(|work| work.area_id) {
        Some(area) => store.sqlite.work_by_id(&area).map_err(task_error)?,
        None => None,
    };
    let repo = repository_for_task(store, &task)?;
    let links = store.sqlite.work_links(&task.id).map_err(task_error)?;
    let project = links
        .iter()
        .find(|link| link.domain == "tracker" && link.kind == "project");
    let latest_event = store
        .latest_task_event(&task.id)
        .await
        .map_err(|error| task_error(format!("failed to read latest task event: {error}")))?;
    let pr = store.active_task_pr(&task.id).await.map_err(task_error)?;
    let active = pr.as_ref().filter(|pr| pr.is_active());
    let status = store.task_state(&task.id).await.map_err(task_error)?;
    let held = store.sqlite.is_task_held(&task.id).map_err(task_error)?;
    let latest_graph = store
        .sqlite
        .latest_task_graph(&task.id)
        .map_err(task_error)?;
    let mut execution = crate::ops::task_execution::task_execution(
        &store.sqlite,
        &task,
        held,
        latest_graph.as_ref(),
    )
    .map_err(task_error)?;
    let work_set =
        crate::store::task_work::task_work(&store.sqlite, &task.id, merges).map_err(task_error)?;
    let auto = store.sqlite.task_auto(&task.id).map_err(task_error)?;
    let mut breakpoint_evidence = None;
    if let Some(graph) = work_set.graph.as_ref() {
        match &graph.position {
            crate::task_graph::TaskGraphPosition::Breakpoint { step, blocker, .. } => {
                let blocked = blocker.is_some();
                let evidence = crate::ops::task_actions::BreakpointActionEvidence {
                    blocked,
                    sentence: graph.sentence.as_str(),
                };
                if evidence.owns_execution(execution.state) {
                    // A run that parked ended its carrier; the Graph itself goes on.
                    execution.reason = if blocked || held {
                        graph.sentence.clone()
                    } else {
                        format!(
                            "Graph {} stopped at breakpoint {step}; `lf run {}` continues it",
                            graph.name, task.identifier
                        )
                    };
                    if !held {
                        breakpoint_evidence = Some(evidence);
                    }
                }
            }
            _ if execution.state == crate::ops::task_execution::TaskExecutionState::Idle => {
                if let Some((step, off)) = graph.landing_stop(auto.as_ref()) {
                    if held {
                        execution.reason = format!("Waiting at {step} while the Task is paused");
                    } else {
                        execution.state = crate::ops::task_execution::TaskExecutionState::Waiting;
                        let captured =
                            crate::store::task_work::task_graph_row(&store.sqlite, &task.id)
                                .map_err(task_error)?;
                        let review = captured.as_ref().and_then(|row| {
                            crate::task_graph::review_before_landing(&row.graph.steps, step)
                        });
                        execution.reason = crate::ops::task::auto::landing_wait(
                            step,
                            off,
                            &task.identifier,
                            review,
                        );
                    }
                }
            }
            _ => {}
        }
    }
    let parent_pr = match task.parent_pr_id.as_ref() {
        Some(parent_id) => store
            .get_task_pr(parent_id)
            .await
            .map_err(|error| task_error(format!("failed to read parent PR: {error}")))?,
        None => None,
    };
    let stack_parent = match parent_pr.as_ref() {
        Some(parent) => store
            .get_task(&parent.task_id)
            .await
            .map_err(task_error)?
            .map(|parent_task| super::TaskStackParent {
                identifier: parent_task.identifier,
                branch: parent.branch.clone(),
                pr_number: parent.github().map(|github| u64::from(github.number)),
            }),
        None => None,
    };
    let actions = if store.sqlite.task_deleted(&task).map_err(task_error)? {
        TaskActionModel {
            recommended: Some(crate::ops::task_actions::TaskAction::NoAction),
            reason: "Task was deleted; retained history is read-only".into(),
        }
    } else {
        let predecessor_phase = parent_pr.as_ref().map(TaskPr::phase);
        let completion_refusal = completion_refusal(pr.as_ref(), &task.identifier);
        let worktree_blocker = task_worktree_blocker(store, &task).await?;
        let run_refusal = worktree_blocker
            .as_ref()
            .map(|blocker| blocker.reason.clone());
        let launch_refusal = if worktree_blocker.is_some() {
            None
        } else {
            task_configuration_refusal(&task, &repo)
                .or_else(|| task_event_process_refusal(latest_event.as_ref()).map(str::to_string))
        };
        let at_end = work_set.graph.as_ref().is_some_and(|graph| {
            matches!(
                &graph.position,
                crate::task_graph::TaskGraphPosition::At { step } if step == crate::task_graph::END
            )
        });
        let hold_reason = held.then(|| paused_task_reason(&task.identifier, at_end));
        let action_evidence = TaskActionEvidence {
            status,
            hold_reason: hold_reason.as_deref(),
            execution: Some(&execution),
            latest_pr_phase: pr.as_ref().map(TaskPr::phase),
            latest_pr_merge_request: pr.as_ref().and_then(TaskPr::merge_request),
            latest_pr_presentation_current: pr
                .as_ref()
                .filter(|pr| pr.phase() == PrPhase::Open)
                .map(|pr| pr.presentation().is_some()),
            at_end,
            breakpoint: breakpoint_evidence,
            open_children: store
                .sqlite
                .open_task_child_count(&task.id)
                .map_err(task_error)?,
            completion_refusal: completion_refusal.as_deref(),
            run_refusal: run_refusal.as_deref(),
            ci: active.and_then(|pr| pr.fresh_ci()),
            predecessor_phase,
            launch_refusal: launch_refusal.as_deref(),
        };
        derive_task_actions(&action_evidence)
    };
    let agent = resolve_task_agent(
        task.worktree.as_deref().unwrap_or(&repo),
        &repo,
        Some(task.id.as_str()),
    );
    let provider = agent.ok().map(|agent| agent.harness.as_str().to_owned());
    let machine_id = task.worktree.is_some().then_some(local);
    let worktree = task.worktree.as_ref().map(|path| {
        crate::git::worktree_root(path)
            .ok()
            .and_then(|root| root.canonicalize().ok())
            .unwrap_or_else(|| path.clone())
    });
    let completion_pending = completion_pending(store, &task)?;
    let starter = |session: Option<&loopflow_model::id::LfSessionId>| {
        super::auto::starter(&store.sqlite, &repo, session).map_err(task_error)
    };
    let started_by = latest_graph
        .as_ref()
        .map(|graph| starter(graph.caller_session.as_ref()))
        .transpose()?;
    Ok(TaskSnapshot {
        machine_id,
        issue_id: task.tracker_id.as_ref().map(|id| id.as_str().to_string()),
        issue_identifier: task.identifier,
        task_id: task.id,
        external_project_id: project.map(|link| link.external_id.clone()),
        project: project.and_then(|link| link.identifier.clone()),
        tracker_synced_at: task.tracker_synced_at,
        tracker_writeback: task.tracker_writeback,
        wave: wave.map(|area| area.identifier),
        repository_id: task.repository_id.to_string(),
        status,
        completion_pending,
        execution,
        work: work_set,
        worktree: worktree.map(|path| path.display().to_string()),
        workspace_slug: task.workspace_slug,
        branch: task.worktree.as_ref().map(|_| task.branch.clone()),
        base_commit: task.worktree.as_ref().map(|_| task.base_commit.clone()),
        provider,
        pr,
        latest_event,
        created_at: task.created_at,
        updated_at: task.updated_at,
        observation: task.observation,
        actions,
        started_by,
        auto,
        stack_parent,
    })
}

pub fn task_changes(issue: &str, base: &str, head: Option<&str>) -> OpsResult<TaskChangesSnapshot> {
    let (checkout, base) = comparison_context(issue, base)?;
    let head = head
        .map(|head| resolve_file_base(&checkout.worktree, &base, head))
        .transpose()?;
    changes_snapshot(TaskComparison::from_checkout(
        &checkout,
        &base,
        head.as_deref(),
    ))
}

pub(super) fn changes_snapshot(comparison: TaskComparison<'_>) -> OpsResult<TaskChangesSnapshot> {
    let mut files = BTreeMap::<String, TaskChangedFile>::new();
    record_changed_paths(
        comparison.worktree,
        &[
            "diff",
            "--name-only",
            "-z",
            &format!(
                "{}..{}",
                comparison.base_commit,
                comparison.head_commit.unwrap_or("HEAD")
            ),
        ],
        &mut files,
        |file| file.committed = true,
    )?;
    if comparison.head_commit.is_none() {
        record_changed_paths(
            comparison.worktree,
            &["diff", "--cached", "--name-only", "-z"],
            &mut files,
            |file| file.staged = true,
        )?;
        record_changed_paths(
            comparison.worktree,
            &["diff", "--name-only", "-z"],
            &mut files,
            |file| file.unstaged = true,
        )?;
        record_changed_paths(
            comparison.worktree,
            &["ls-files", "--others", "--exclude-standard", "-z"],
            &mut files,
            |file| file.untracked = true,
        )?;
    }
    let head_commit = git_output(
        comparison.worktree,
        &["rev-parse", comparison.head_commit.unwrap_or("HEAD")],
    )?
    .trim()
    .to_string();
    let commits = git_output(
        comparison.worktree,
        &[
            "log",
            "--reverse",
            "--first-parent",
            "--no-merges",
            "--format=%H%x1f%P%x1f%s",
            &format!("{}..{head_commit}", comparison.base_commit),
        ],
    )?
    .lines()
    .filter_map(|line| {
        let mut fields = line.splitn(3, '\u{1f}');
        Some(TaskCommit {
            sha: fields.next()?.to_string(),
            parent: fields.next()?.to_string(),
            subject: fields.next()?.to_string(),
        })
    })
    .collect();
    let net = net_changed_paths(comparison)?;
    let counts = change_counts(comparison)?;
    files.retain(|path, file| {
        file.old_path = net.get(path).cloned().flatten();
        let counts = match counts.get(path) {
            Some(count) => *count,
            None if file.untracked => untracked_changes(&comparison.worktree.join(path)),
            None => PatchCount::empty(),
        };
        file.changes = counts.stops;
        file.lines = counts.lines;
        net.contains_key(path) || file.untracked
    });
    let (scratch, scratch_truncated) = if comparison.head_commit.is_none() {
        crate::git::scratch::paths(comparison.worktree)?
    } else {
        (Vec::new(), false)
    };
    Ok(TaskChangesSnapshot {
        identifier: comparison.issue_identifier.to_string(),
        work_id: comparison.task_id.clone(),
        base_commit: comparison.base_commit.to_string(),
        head_commit,
        commits,
        files: files.into_values().collect(),
        scratch,
        scratch_truncated,
    })
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub(super) struct PatchCount {
    pub(super) stops: u64,
    pub(super) lines: Option<ChangedLines>,
}

impl PatchCount {
    fn empty() -> Self {
        Self {
            stops: 0,
            lines: Some(ChangedLines {
                added: 0,
                removed: 0,
            }),
        }
    }
}

/// Each tracked file's runs of changed lines, from the patch the Diff reads:
/// with its usual context, since Git aligns some changes differently without.
/// A file with no hunks (binary, a pure rename) is absent.
fn change_counts(comparison: TaskComparison<'_>) -> OpsResult<BTreeMap<String, PatchCount>> {
    Ok(count_changes(&git_output_bytes(
        comparison.worktree,
        &comparison_diff_args(comparison),
    )?))
}

/// Patch flags pinned against Machine configuration (`color.diff`, external
/// drivers, `diff.noprefix`, `diff.mnemonicPrefix`), so the counts and the Diff
/// read the same patch.
const PINNED_PATCH_FLAGS: [&str; 4] = [
    "--no-color",
    "--no-ext-diff",
    "--src-prefix=a/",
    "--dst-prefix=b/",
];

/// `git diff` over the comparison, renames found whatever `diff.renames` says.
/// Pathspecs follow.
fn comparison_diff_args<'a>(comparison: TaskComparison<'a>) -> Vec<&'a str> {
    let mut args = vec!["diff", "--find-renames"];
    args.extend(PINNED_PATCH_FLAGS);
    args.push(comparison.base_commit);
    args.extend(comparison.head_commit);
    args.push("--");
    args
}

pub(super) fn count_changes(patch: &[u8]) -> BTreeMap<String, PatchCount> {
    let mut counts = BTreeMap::new();
    let mut old_path = None::<String>;
    let mut path = None::<String>;
    // Lines left in the current hunk, old and new side.
    let (mut old, mut new) = (0u64, 0u64);
    let mut previous = b' ';
    let mut count = PatchCount::empty();
    for line in patch.split(|byte| *byte == b'\n') {
        if old > 0 || new > 0 {
            match line.first() {
                Some(b'-') => old = old.saturating_sub(1),
                Some(b'+') => new = new.saturating_sub(1),
                Some(b' ') => {
                    old = old.saturating_sub(1);
                    new = new.saturating_sub(1);
                }
                _ => continue,
            }
            let kind = line[0];
            let starts = kind != b' ' && (previous == b' ' || (kind == b'-' && previous == b'+'));
            if kind != b' ' {
                count.stops += u64::from(starts);
                if let Some(lines) = &mut count.lines {
                    lines.added += u64::from(kind == b'+');
                    lines.removed += u64::from(kind == b'-');
                }
            }
            previous = kind;
        } else if line.starts_with(b"diff --git ") {
            if let Some(name) = path.take().or(old_path.take()) {
                counts.insert(name, count);
            }
            count = PatchCount::empty();
        } else if let Some(name) = line.strip_prefix(b"--- ") {
            old_path = patch_path(name).strip_prefix("a/").map(str::to_owned);
        } else if let Some(name) = line.strip_prefix(b"+++ ") {
            path = patch_path(name).strip_prefix("b/").map(str::to_owned);
        } else if line.starts_with(b"@@ ") {
            (old, new) = hunk_lengths(line);
            previous = b' ';
        }
    }
    if let Some(name) = path.or(old_path) {
        counts.insert(name, count);
    }
    counts
}

/// A path as Git writes it: C-quoted when it holds
/// unusual bytes, followed by a tab when it holds a space.
fn patch_path(name: &[u8]) -> String {
    let name = name.strip_suffix(b"\t").unwrap_or(name);
    let Some(quoted) = name
        .strip_prefix(b"\"")
        .and_then(|name| name.strip_suffix(b"\""))
    else {
        return String::from_utf8_lossy(name).into_owned();
    };
    let mut bytes = Vec::with_capacity(quoted.len());
    let mut rest = quoted.iter().copied();
    while let Some(byte) = rest.next() {
        if byte != b'\\' {
            bytes.push(byte);
            continue;
        }
        match rest.next() {
            Some(b'n') => bytes.push(b'\n'),
            Some(b't') => bytes.push(b'\t'),
            Some(digit @ b'0'..=b'7') => {
                let mut value = digit - b'0';
                for _ in 0..2 {
                    if let Some(next) = rest.next() {
                        value = value.wrapping_mul(8).wrapping_add(next.wrapping_sub(b'0'));
                    }
                }
                bytes.push(value);
            }
            Some(other) => bytes.push(other),
            None => {}
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// The old and new line counts of `@@ -a[,b] +c[,d] @@`; a missing count is 1.
fn hunk_lengths(header: &[u8]) -> (u64, u64) {
    let header = String::from_utf8_lossy(header);
    let mut sides = header.split(' ').skip(1).take(2);
    let mut length = || {
        let side = sides.next().and_then(|side| side.get(1..)).unwrap_or("");
        side.split_once(',')
            .map_or(Ok(1), |(_, count)| count.parse())
            .unwrap_or(0)
    };
    (length(), length())
}

/// An untracked file reads as one addition, unless it is empty or binary (a
/// NUL in Git's first 8,000 bytes), when there is nothing to step to.
fn untracked_changes(path: &Path) -> PatchCount {
    use std::io::Read;
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return PatchCount {
                stops: 1,
                lines: Some(ChangedLines {
                    added: 1,
                    removed: 0,
                }),
            }
        }
        Ok(metadata) if metadata.is_file() => metadata,
        _ => return PatchCount::empty(),
    };
    let limit = if metadata.len() > MAX_FILE_BYTES as u64 {
        8_000
    } else {
        MAX_FILE_BYTES + 1
    };
    let mut bytes = Vec::new();
    let read =
        std::fs::File::open(path).and_then(|file| file.take(limit as u64).read_to_end(&mut bytes));
    if read.is_err() || bytes.is_empty() || bytes.iter().take(8_000).any(|b| *b == 0) {
        return PatchCount::empty();
    }
    let lines =
        (metadata.len() <= MAX_FILE_BYTES as u64 && bytes.len() <= MAX_FILE_BYTES).then(|| {
            ChangedLines {
                added: bytes.iter().filter(|b| **b == b'\n').count() as u64
                    + u64::from(!bytes.ends_with(b"\n")),
                removed: 0,
            }
        });
    PatchCount { stops: 1, lines }
}

pub fn task_diff(
    issue: &str,
    path: Option<&str>,
    base: &str,
    head: Option<&str>,
    draft: Option<&str>,
) -> OpsResult<TaskDiffSnapshot> {
    let (checkout, base) = comparison_context(issue, base)?;
    if head.is_some() && draft.is_some() {
        return Err(task_error(
            "A commit comparison cannot include a working-tree draft",
        ));
    }
    let head = head
        .map(|head| resolve_file_base(&checkout.worktree, &base, head))
        .transpose()?;
    let comparison = TaskComparison::from_checkout(&checkout, &base, head.as_deref());
    match draft {
        Some(draft) => draft_snapshot(
            comparison,
            path.ok_or_else(|| task_error("Draft diff requires a path"))?,
            draft,
        ),
        None => diff_snapshot(comparison, path),
    }
}

/// Diff one checkout-relative file path against `base_commit`, reusing
/// Loopflow's rename detection and untracked-file `--no-index` logic.
pub fn checkout_file_diff(
    worktree: &Path,
    base_commit: &str,
    path: &str,
) -> OpsResult<TaskDiffSnapshot> {
    let task_id = loopflow_model::id::WorkId::new();
    let comparison = TaskComparison {
        issue_identifier: "",
        task_id: &task_id,
        worktree,
        base_commit,
        head_commit: None,
    };
    diff_snapshot(comparison, Some(path))
}

pub(super) fn diff_snapshot(
    comparison: TaskComparison<'_>,
    path: Option<&str>,
) -> OpsResult<TaskDiffSnapshot> {
    let relative = path.map(validate_workspace_relative_path).transpose()?;
    let old_path = match &relative {
        Some(path) => net_changed_paths(comparison)?.remove(path).flatten(),
        None => None,
    };
    let mut args = comparison_diff_args(comparison);
    // Both sides of a rename are needed for Git to preserve its identity.
    if let Some(old) = &old_path {
        args.push(old);
    }
    if let Some(path) = &relative {
        args.push(path);
    }
    let mut patch = git_output_bytes(comparison.worktree, &args)?;
    let untracked = if comparison.head_commit.is_none() {
        untracked_paths(comparison.worktree)?
    } else {
        Vec::new()
    };
    let include_untracked = untracked
        .into_iter()
        .filter(|candidate| relative.as_ref().is_none_or(|path| path == candidate));
    for path in include_untracked {
        let output = crate::observe::git(
            comparison.worktree,
            &[
                &["diff", "--no-index"][..],
                &PINNED_PATCH_FLAGS,
                &["--", "/dev/null", &path],
            ]
            .concat(),
        )
        .map_err(|error| task_error(format!("failed to diff untracked file {path}: {error}")))?;
        if !output.status.success() && output.status.code() != Some(1) {
            return Err(task_error(format!(
                "failed to diff untracked file {path}: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        patch.extend_from_slice(&output.stdout);
    }
    patch_snapshot(comparison, relative, &patch)
}

pub fn task_workspace_context(task: &Task) -> OpsResult<String> {
    if !task.worktree.as_ref().is_some_and(|path| path.is_dir()) {
        return Ok("This Task has no checkout here: none was made, or it was retired when the Task closed. Read its changes from its pull request and Git history.".into());
    }
    if !crate::git::commit_exists(task.worktree()?, &task.base_commit)? {
        return Ok(format!(
            "The recorded Task comparison base {} is unavailable in {}. The saved checkout and its edits remain the working copy. Inspect Git history and the actual files, recover the comparison base through managed sync, and do not treat the missing diff as an empty change.",
            task.base_commit,
            task.worktree()?.display()
        ));
    }
    let comparison = TaskComparison::new(task)?;
    let changes = changes_snapshot(comparison)?;
    let diff = diff_snapshot(comparison, None)?;
    // This inventory locates changes; it is not a content receipt. Avoid reading
    // and hashing every file again, especially when the patch is too large.
    let files = changes
        .files
        .iter()
        .map(|file| {
            let states = [
                (file.committed, "committed"),
                (file.staged, "staged"),
                (file.unstaged, "unstaged"),
                (file.untracked, "untracked"),
            ]
            .into_iter()
            .filter_map(|(present, state)| present.then_some(state))
            .collect::<Vec<_>>()
            .join(", ");
            let path = serde_json::to_string(&file.path).expect("a file path is a JSON string");
            format!("{path}: {states}")
        })
        .collect::<Vec<_>>()
        .join("\n");
    let include_patch = !diff.binary
        && !diff.truncated
        && crate::prompt::count_tokens(&diff.patch) < crate::prompt::change::PATCH_INLINE_TOKENS;
    let patch = if include_patch {
        diff.patch.as_str()
    } else {
        "Patch omitted from prompt because it is binary, truncated, or exceeds 15,000 tokens. Read the named worktree paths for exact bytes."
    };
    Ok(format!(
        "<lf:task-workspace>\nCheckout base: {}\nCurrent HEAD: {}\nChanges across the checkout base, index, worktree, and untracked files:\n{files}\n\nPatch (included={include_patch}, binary={}, truncated={}):\n{patch}\n</lf:task-workspace>",
        changes.base_commit, changes.head_commit, diff.binary, diff.truncated
    ))
}

fn net_changed_paths(
    comparison: TaskComparison<'_>,
) -> OpsResult<BTreeMap<String, Option<String>>> {
    let mut args = vec![
        "diff",
        "--name-status",
        "--no-ext-diff",
        "--find-renames",
        "-z",
        comparison.base_commit,
    ];
    args.extend(comparison.head_commit);
    args.push("--");
    let output = git_output_bytes(comparison.worktree, &args)?;
    let entries = nul_paths(&output);
    let mut entries = entries.into_iter();
    let mut paths = BTreeMap::new();
    while let Some(status) = entries.next() {
        let source = entries
            .next()
            .ok_or_else(|| task_error("Missing Git path"))?;
        if status.starts_with('R') || status.starts_with('C') {
            let destination = entries
                .next()
                .ok_or_else(|| task_error("Missing Git rename destination"))?;
            paths.insert(destination, Some(source));
        } else {
            paths.insert(source, None);
        }
    }
    Ok(paths)
}

fn patch_snapshot(
    comparison: TaskComparison<'_>,
    path: Option<String>,
    bytes: &[u8],
) -> OpsResult<TaskDiffSnapshot> {
    let truncated = bytes.len() > MAX_FILE_BYTES;
    let patch = String::from_utf8_lossy(&bytes[..bytes.len().min(MAX_FILE_BYTES)]).into_owned();
    // Git's binary markers start a line; patch content is always prefixed.
    let binary = patch
        .lines()
        .any(|line| line.starts_with("Binary files ") || line == "GIT binary patch");
    Ok(TaskDiffSnapshot {
        identifier: comparison.issue_identifier.to_string(),
        work_id: comparison.task_id.clone(),
        base_commit: comparison.base_commit.to_string(),
        head_commit: comparison.head_commit.map(str::to_owned),
        path,
        patch,
        binary,
        truncated,
    })
}

pub(super) fn draft_snapshot(
    comparison: TaskComparison<'_>,
    path: &str,
    draft: &str,
) -> OpsResult<TaskDiffSnapshot> {
    if draft.len() > MAX_FILE_BYTES {
        return Err(task_error("Draft exceeds 1 MB"));
    }
    let path = validate_workspace_relative_path(path)?;
    let changes = net_changed_paths(comparison)?;
    let old_path = changes
        .get(&path)
        .and_then(Option::as_deref)
        .unwrap_or(&path);
    let spec = format!("{}:{old_path}", comparison.base_commit);
    let exists = !git_output_bytes(
        comparison.worktree,
        &["ls-tree", "-z", comparison.base_commit, "--", old_path],
    )?
    .is_empty();
    let original = if exists {
        git_output_bytes(comparison.worktree, &["show", &spec])?
    } else {
        Vec::new()
    };
    // Private temporary files only: draft comparisons never touch the worktree or index.
    // The a/ and b/ directories stand in for Git's prefixes so headers name the real paths.
    let directory = tempfile::tempdir()?;
    let before = format!("a/{old_path}");
    let after = format!("b/{path}");
    for (relative, bytes) in [(&before, original.as_slice()), (&after, draft.as_bytes())] {
        let file = directory.path().join(relative);
        std::fs::create_dir_all(file.parent().expect("prefixed path has a parent"))?;
        std::fs::write(file, bytes)?;
    }
    let output = Command::new("git")
        .current_dir(directory.path())
        .args([
            "diff",
            "--no-index",
            "--no-ext-diff",
            "--no-color",
            "--no-prefix",
            "--",
            &before,
            &after,
        ])
        .output()?;
    if !output.status.success() && output.status.code() != Some(1) {
        return Err(task_error(String::from_utf8_lossy(&output.stderr)));
    }
    patch_snapshot(comparison, Some(path), &output.stdout)
}

fn record_changed_paths(
    worktree: &Path,
    args: &[&str],
    files: &mut BTreeMap<String, TaskChangedFile>,
    mark: impl Fn(&mut TaskChangedFile),
) -> OpsResult<()> {
    for path in nul_paths(&git_output_bytes(worktree, args)?) {
        let file = files
            .entry(path)
            .or_insert_with_key(|path| TaskChangedFile {
                path: path.clone(),
                old_path: None,
                committed: false,
                staged: false,
                unstaged: false,
                untracked: false,
                changes: 0,
                lines: None,
            });
        mark(file);
    }
    Ok(())
}

fn untracked_paths(worktree: &Path) -> OpsResult<Vec<String>> {
    Ok(nul_paths(&git_output_bytes(
        worktree,
        &["ls-files", "--others", "--exclude-standard", "-z"],
    )?))
}

fn nul_paths(output: &[u8]) -> Vec<String> {
    output
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| String::from_utf8_lossy(path).into_owned())
        .collect()
}
