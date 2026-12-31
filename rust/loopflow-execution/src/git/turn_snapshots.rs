//! Local Git refs retain a bounded window of turn-boundary checkout observations.

use std::fs;
use std::io::{Seek, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{ensure, Context, Result};
use loopflow_model::contract::{
    SessionTurnDiff, SessionTurnFile, TranscriptContent, TranscriptItemKey, TranscriptTurn,
    UnixSeconds,
};
use loopflow_model::id::LfSessionId;
use loopflow_storage::session::LfSession;
use loopflow_storage::sqlite::SqliteStore;
use serde::{Deserialize, Serialize};
use time::{format_description::well_known::Rfc3339, OffsetDateTime};

use super::{
    git_command, git_stdout_bytes, run_git, successful_output, NON_SOURCE_PATHSPECS,
    PINNED_PATCH_FLAGS,
};

const PREFIX: &str = "refs/lf/turns/";
const RETAIN: usize = 64;
const DAYS: i64 = 14;
const MAX_UNTRACKED: usize = 500;
const MAX_FILE: u64 = 2 * 1024 * 1024;
const MAX_TOTAL: u64 = 16 * 1024 * 1024;
const GIT_OUTPUT_BYTES: u64 = 4 * 1024 * 1024;
const READ_BYTES: usize = 32 * 1024;
const TRANSCRIPT_PAGES: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Boundary {
    Start,
    End,
}

#[derive(Debug, Deserialize, Serialize)]
struct TurnSnapshotRecord {
    version: u8,
    session_id: LfSessionId,
    boundary: Boundary,
    recorded_at: UnixSeconds,
    head_oid: Option<String>,
    turn_id: Option<String>,
    missed_reason: Option<String>,
}

#[derive(Debug)]
struct Capture {
    sequence: i128,
    oid: String,
    record: TurnSnapshotRecord,
}

impl Capture {
    fn tree(&self) -> Option<&str> {
        self.record
            .missed_reason
            .is_none()
            .then_some(self.oid.as_str())
    }
}

fn prefix(session: &LfSessionId) -> String {
    // Encode legacy IDs that cannot be a single Git ref component.
    let id = session.as_str();
    if id
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
    {
        format!("{PREFIX}{id}/")
    } else {
        use sha2::{Digest, Sha256};
        format!("{PREFIX}legacy.{:x}/", Sha256::digest(id.as_bytes()))
    }
}

fn misses_repo(home: &Path) -> PathBuf {
    home.join("turn-snapshot-misses.git")
}

/// Failure is display evidence and cannot interrupt a provider turn.
pub fn record(
    store: &SqliteStore,
    cwd: &Path,
    session: LfSessionId,
    boundary: Boundary,
    turn_id: Option<&str>,
) {
    let result = store
        .home_dir()
        .map_err(anyhow::Error::from)
        .and_then(|home| capture(cwd, &misses_repo(&home), session.clone(), boundary, turn_id));
    if let Err(error) = result {
        tracing::warn!(%error, %session, "could not record checkout snapshot");
    }
}

fn capture(
    cwd: &Path,
    misses: &Path,
    session: LfSessionId,
    boundary: Boundary,
    turn_id: Option<&str>,
) -> Result<()> {
    let at = OffsetDateTime::now_utc();
    let started = Instant::now();
    let publish_by = started + Duration::from_millis(1550);
    let mut record = TurnSnapshotRecord {
        version: 1,
        session_id: session,
        boundary,
        recorded_at: UnixSeconds(at.unix_timestamp()),
        head_oid: None,
        turn_id: turn_id.map(str::to_owned),
        missed_reason: None,
    };
    let root = super::worktree_root(cwd).ok();
    let repo = if let Some(root) = &root {
        root.as_path()
    } else {
        record.missed_reason = Some(if cwd.is_dir() {
            "Working directory has no Git checkout".into()
        } else {
            "Working directory is missing".into()
        });
        if !misses.join("HEAD").exists() {
            let parent = misses
                .parent()
                .context("missing snapshot repository parent")?;
            fs::create_dir_all(parent)?;
            let args = ["init", "--bare", "--template=", "--"];
            let mut init = snapshot_command(parent, &args);
            init.arg(misses);
            let output = crate::os_process::collect_output(
                &mut init,
                publish_by.saturating_duration_since(Instant::now()),
                Stdio::null(),
                GIT_OUTPUT_BYTES,
            )
            .context("initialize the local skipped-snapshot repository")?;
            successful_output(&args, output)?;
        }
        misses
    };
    let deadline = started + Duration::from_millis(900);
    let git = |args: &[&str], index: Option<&Path>| -> Result<Vec<u8>> {
        let left = deadline.saturating_duration_since(Instant::now());
        ensure!(
            !left.is_zero(),
            "checkout snapshot exceeded its time budget"
        );
        snapshot_git(repo, args, index, left)
    };
    let mut tree = None;
    if root.is_some() {
        let result = (|| -> Result<String> {
            let head = text(git(&["rev-parse", "--verify", "HEAD^{commit}"], None)?)?;
            record.head_oid = Some(head.clone());
            source_tree(repo, &head, &git)
        })();
        match result {
            Ok(oid) => tree = Some(oid),
            Err(error) => {
                tracing::warn!(%error, session = %record.session_id, "checkout snapshot skipped");
                record.missed_reason = Some(
                    error
                        .downcast_ref::<Skip>()
                        .map_or("Git could not capture checkout sources", |reason| reason.0)
                        .into(),
                );
            }
        }
    }

    // A skipped capture has a metadata-only commit. Its empty tree is never
    // returned as a comparison endpoint.
    let publish = |args: &[&str]| {
        let left = publish_by.saturating_duration_since(Instant::now());
        ensure!(
            !left.is_zero(),
            "checkout snapshot publication exceeded its time budget"
        );
        snapshot_git(repo, args, None, left)
    };
    let tree = match tree {
        Some(tree) => tree,
        None => text(publish(&["hash-object", "-w", "-t", "tree", "--stdin"])?)?,
    };
    let message = serde_json::to_string(&record)?;
    let mut args = vec!["commit-tree", "--no-gpg-sign", &tree, "-m", &message];
    if let Some(head) = &record.head_oid {
        args.extend(["-p", head]);
    }
    let oid = text(publish(&args)?)?;
    let own = prefix(&record.session_id);
    let reference = format!("{own}{:020}", at.unix_timestamp_nanos());
    // A racing publication of this sequence cannot replace the first capture.
    publish(&["update-ref", &reference, &oid, ""])?;
    if let Err(error) = prune(repo, &own, at) {
        tracing::warn!(%error, session = %record.session_id, "could not prune checkout snapshots");
    }
    Ok(())
}

fn snapshot_git(
    repo: &Path,
    args: &[&str],
    index: Option<&Path>,
    timeout: Duration,
) -> Result<Vec<u8>> {
    let mut command = snapshot_command(repo, args);
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", index);
    }
    Ok(successful_output(
        args,
        crate::os_process::collect_output(&mut command, timeout, Stdio::null(), GIT_OUTPUT_BYTES)
            .with_context(|| format!("git {}", args[0]))?,
    )?)
}

fn snapshot_command(repo: &Path, args: &[&str]) -> Command {
    let settings = [
        "-c",
        "user.name=Loopflow",
        "-c",
        "user.email=loopflow@users.noreply.github.com",
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "core.splitIndex=false",
        "-c",
        "core.fsmonitor=false",
    ];
    let mut command = git_command(repo, &settings);
    command
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
        .env_remove("GIT_NAMESPACE");
    command
}

fn text(bytes: Vec<u8>) -> Result<String> {
    Ok(String::from_utf8(bytes)?.trim().to_owned())
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
struct Skip(&'static str);

fn source_tree(
    repo: &Path,
    head: &str,
    git: &impl Fn(&[&str], Option<&Path>) -> Result<Vec<u8>>,
) -> Result<String> {
    use std::os::unix::ffi::OsStrExt;

    let scratch = tempfile::tempdir()?;
    let index = scratch.path().join("index");
    git(&["read-tree", head], Some(&index))?;
    let mut list = vec![
        "ls-files",
        "--others",
        "--exclude-standard",
        "-z",
        "--",
        ".",
    ];
    list.extend(NON_SOURCE_PATHSPECS);
    let untracked = git(&list, Some(&index))?;
    let mut additions = vec![
        "diff",
        "--cached",
        "--name-only",
        "--no-renames",
        "--no-ext-diff",
        "--diff-filter=A",
        "-z",
        head,
        "--",
        ".",
    ];
    additions.extend(NON_SOURCE_PATHSPECS);
    let staged = git(&additions, None)?;
    let staged: std::collections::BTreeSet<_> = nul_paths(&staged).collect();
    let mut extra = Vec::new();
    let mut total = 0u64;
    for (position, path) in nul_paths(&untracked)
        .filter(|path| !staged.contains(path))
        .enumerate()
    {
        if position == MAX_UNTRACKED {
            return Err(Skip("More than 500 untracked files").into());
        }
        let metadata = fs::symlink_metadata(repo.join(std::ffi::OsStr::from_bytes(path)))?;
        if !(metadata.is_file() || metadata.is_symlink()) {
            return Err(Skip("Untracked entry is not a file or symlink").into());
        }
        if metadata.len() > MAX_FILE {
            return Err(Skip("An untracked file exceeds 2 MiB").into());
        }
        total += metadata.len();
        if total > MAX_TOTAL {
            return Err(Skip("Untracked files exceed 16 MiB").into());
        }
        extra.extend_from_slice(path);
        extra.push(0);
    }
    // A staged addition is tracked even if ignore rules changed after staging.
    // Capture the working content, as with a path that already exists in HEAD.
    for path in staged {
        match fs::symlink_metadata(repo.join(std::ffi::OsStr::from_bytes(path))) {
            Ok(_) => {
                extra.extend_from_slice(path);
                extra.push(0);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }

    let mut tracked = vec!["add", "-u", "--", "."];
    tracked.extend(NON_SOURCE_PATHSPECS);
    if let Err(error) = git(&tracked, Some(&index)) {
        // Git rejects an explicit pathspec for add -u when no source paths are indexed.
        let mut indexed = vec!["ls-files", "--cached", "-z", "--", "."];
        indexed.extend(NON_SOURCE_PATHSPECS);
        match git(&indexed, Some(&index)) {
            Ok(paths) if paths.is_empty() => {}
            _ => return Err(error),
        }
    }
    if !extra.is_empty() {
        // NUL keeps newline-containing and non-UTF-8 filenames intact.
        let list = scratch.path().join("additions");
        fs::write(&list, extra)?;
        let pathspec = format!("--pathspec-from-file={}", list.display());
        git(
            &[
                "--literal-pathspecs",
                "add",
                "--force",
                "--sparse",
                &pathspec,
                "--pathspec-file-nul",
            ],
            Some(&index),
        )?;
    }
    text(git(&["write-tree"], Some(&index))?)
}

fn nul_paths(paths: &[u8]) -> impl Iterator<Item = &[u8]> {
    paths
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
}

fn sequence(reference: &str) -> Option<i128> {
    reference.rsplit_once('/')?.1.parse().ok()
}

fn cutoff(now: OffsetDateTime) -> i128 {
    (now - time::Duration::days(DAYS)).unix_timestamp_nanos()
}

fn prune(repo: &Path, own: &str, now: OffsetDateTime) -> Result<()> {
    let refs = snapshot_git(
        repo,
        &[
            "for-each-ref",
            "--sort=-refname",
            "--format=%(refname) %(objectname)",
            PREFIX,
        ],
        None,
        Duration::from_millis(150),
    )?;
    let expired_at = cutoff(now);
    let mut own_count = 0;
    let mut pending = tempfile::tempfile()?;
    let mut changed = false;
    for (reference, oid) in std::str::from_utf8(&refs)?
        .lines()
        .filter_map(|line| line.split_once(' '))
    {
        let Some(seq) = sequence(reference) else {
            continue;
        };
        let own_ref = reference.starts_with(own);
        own_count += usize::from(own_ref);
        if seq < expired_at || (own_ref && own_count > RETAIN) {
            writeln!(pending, "delete {reference} {oid}")?;
            changed = true;
        }
    }
    if changed {
        pending.rewind()?;
        let args = ["update-ref", "--stdin"];
        let mut command = snapshot_command(repo, &args);
        successful_output(
            &args,
            crate::os_process::collect_output(
                &mut command,
                Duration::from_millis(150),
                pending.into(),
                GIT_OUTPUT_BYTES,
            )?,
        )?;
    }
    Ok(())
}

fn captures(repo: &Path, session: &LfSessionId, now: OffsetDateTime) -> Result<Vec<Capture>> {
    let args = [
        "for-each-ref",
        "--sort=-refname",
        &format!("--count={RETAIN}"),
        "--format=%(refname)%09%(objectname)%09%(contents:subject)",
        &prefix(session),
    ];
    let output = git_stdout_bytes(repo, &args)?;
    let mut captures = Vec::new();
    for line in output
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
    {
        let mut parts = line.splitn(3, |byte| *byte == b'\t');
        let sequence = parts
            .next()
            .and_then(|name| sequence(std::str::from_utf8(name).ok()?));
        let Some(sequence) = sequence.filter(|seq| *seq >= cutoff(now)) else {
            continue;
        };
        let oid = std::str::from_utf8(parts.next().context("snapshot ref has no object")?)?;
        let record: TurnSnapshotRecord =
            serde_json::from_slice(parts.next().context("snapshot has no record")?)?;
        ensure!(
            record.version == 1 && &record.session_id == session,
            "unexpected checkout snapshot record"
        );
        captures.push(Capture {
            sequence,
            oid: oid.into(),
            record,
        });
    }
    Ok(captures)
}

fn diff_args<'a>(
    before: &'a str,
    after: &'a str,
    flags: &[&'a str],
    file: Option<&'a SessionTurnFile>,
) -> Vec<&'a str> {
    let mut args = Vec::new();
    if file.is_some() {
        args.push("--literal-pathspecs");
    }
    args.extend(["diff", "--no-textconv"]);
    args.extend(PINNED_PATCH_FLAGS);
    args.extend(flags);
    args.extend([before, after, "--"]);
    if let Some(file) = file {
        // Git needs both sides of a rename to produce the same patch as the card.
        args.extend(file.old_path.as_deref());
        args.push(&file.path);
    } else {
        args.push(".");
        args.extend(NON_SOURCE_PATHSPECS);
    }
    args
}

fn files(repo: &Path, before: &str, after: &str) -> Result<Vec<SessionTurnFile>> {
    let args = diff_args(before, after, &["--numstat", "-z", "--find-renames"], None);
    let raw = git_stdout_bytes(repo, &args)?;
    Ok(super::parse_numstat(&String::from_utf8_lossy(&raw))?)
}

fn stats(repo: &Path, before: &str, after: &str) -> Result<(u64, u64, u64)> {
    let files = files(repo, before, after)?;
    let mut counts = (files.len() as u64, 0u64, 0u64);
    for lines in files.into_iter().filter_map(|file| file.lines) {
        counts.1 = counts.1.saturating_add(lines.added);
        counts.2 = counts.2.saturating_add(lines.removed);
    }
    Ok(counts)
}

#[derive(Debug)]
struct Interval<'a> {
    first: &'a Capture,
    last: &'a Capture,
    diff: SessionTurnDiff,
}

fn pairs(snapshots: &[Capture]) -> Vec<(&Capture, &Capture)> {
    let mut pairs = Vec::new();
    let mut start: Option<&Capture> = None;
    for capture in snapshots {
        let pair = match capture.record.boundary {
            Boundary::Start => {
                let prior = start.replace(capture);
                prior
                    .filter(|prior| prior.record.missed_reason.is_some())
                    .map(|prior| (prior, prior))
            }
            Boundary::End => match start.take() {
                Some(start) => Some((start, capture)),
                None => capture
                    .record
                    .missed_reason
                    .as_ref()
                    .map(|_| (capture, capture)),
            },
        };
        pairs.extend(pair);
    }
    if let Some(skipped) = start.filter(|start| start.record.missed_reason.is_some()) {
        pairs.push((skipped, skipped));
    }
    pairs.retain(|(before, after)| {
        before
            .record
            .turn_id
            .as_ref()
            .zip(after.record.turn_id.as_ref())
            .is_none_or(|(before, after)| before == after)
    });
    pairs
}

fn intervals<'a>(repo: Option<&Path>, snapshots: &'a [Capture]) -> Result<Vec<Interval<'a>>> {
    let mut intervals = Vec::new();
    for (first, last) in pairs(snapshots) {
        intervals.extend(interval(repo, first, last)?);
    }
    Ok(intervals)
}

fn interval<'a>(
    repo: Option<&Path>,
    first: &'a Capture,
    last: &'a Capture,
) -> Result<Option<Interval<'a>>> {
    let missed_reason = last
        .record
        .missed_reason
        .clone()
        .or_else(|| first.record.missed_reason.clone());
    let before_oid = first.tree();
    let after_oid = last.tree();
    let (files, added, removed) = if let Some((before, after)) = before_oid.zip(after_oid) {
        stats(
            repo.context("snapshot comparison has no checkout")?,
            before,
            after,
        )?
    } else {
        (0, 0, 0)
    };
    Ok((files != 0 || missed_reason.is_some()).then_some(Interval {
        first,
        last,
        diff: SessionTurnDiff {
            before_oid: before_oid.map(str::to_owned),
            after_oid: after_oid.map(str::to_owned),
            recorded_at: last.record.recorded_at,
            files,
            added,
            removed,
            missed_reason,
            turn: None,
        },
    }))
}

fn matches_turn(interval: &Interval<'_>, turn: &TranscriptTurn) -> bool {
    let turn_id = interval
        .first
        .record
        .turn_id
        .as_ref()
        .or(interval.last.record.turn_id.as_ref());
    if let Some(id) = turn_id {
        return turn.id.as_ref() == Some(id);
    }
    let parse = |stamp: &loopflow_model::contract::ProviderTimestamp| {
        OffsetDateTime::parse(&stamp.0, &Rfc3339)
            .ok()
            .map(|at| at.unix_timestamp_nanos())
    };
    let Some(start) = turn.started_at.as_ref().and_then(parse) else {
        return false;
    };
    let before = interval.first.sequence;
    let after = interval.last.sequence;
    // Headless captures run before dispatch. Include a turn first named
    // inside the interval, but leave ambiguous overlaps unjoined.
    start <= after
        && turn
            .ended_at
            .as_ref()
            .and_then(parse)
            .is_none_or(|end| before <= end)
}

fn turn_keys(turns: &[TranscriptTurn], interval: &Interval<'_>) -> Option<TranscriptItemKey> {
    let mut matches = turns
        .iter()
        .filter(|turn| matches_turn(interval, turn))
        .filter_map(|turn| turn.key.as_ref());
    let key = matches.next()?;
    matches.next().is_none().then(|| key.clone())
}

fn checkout_captures(
    store: &SqliteStore,
    record: &LfSession,
) -> Result<(Option<PathBuf>, Vec<Capture>)> {
    let session = &record.id;
    let repo = super::observed_worktree_root(&record.cwd).or_else(|| {
        record
            .repo
            .as_deref()
            .and_then(|path| super::observed_worktree_root(Path::new(path)))
    });
    let now = OffsetDateTime::now_utc();
    let mut snapshots = match &repo {
        Some(repo) => captures(repo, session, now)?,
        None => Vec::new(),
    };
    let misses = misses_repo(&store.home_dir()?);
    if crate::observe::try_exists(&misses.join("HEAD"))? {
        snapshots.extend(captures(&misses, session, now)?);
    }
    snapshots.sort_unstable_by_key(|capture| std::cmp::Reverse(capture.sequence));
    snapshots.truncate(RETAIN);
    snapshots.reverse();
    Ok((repo, snapshots))
}

#[derive(Debug)]
pub struct RetainedPair<'a> {
    repo: PathBuf,
    before: &'a str,
    after: &'a str,
}

pub fn retained_pair<'a>(
    store: &SqliteStore,
    record: &LfSession,
    before: &'a str,
    after: &'a str,
) -> Result<Option<RetainedPair<'a>>> {
    let (Some(repo), snapshots) = checkout_captures(store, record)? else {
        return Ok(None);
    };
    // Two intervals can share an End commit. Match both before diffing.
    let retained = pairs(&snapshots)
        .into_iter()
        .any(|(first, last)| first.tree() == Some(before) && last.tree() == Some(after));
    Ok(retained.then_some(RetainedPair {
        repo,
        before,
        after,
    }))
}

impl RetainedPair<'_> {
    pub fn files(&self) -> Result<Vec<SessionTurnFile>> {
        files(&self.repo, self.before, self.after)
    }

    pub fn patch(&self, path: Option<&str>) -> Result<Vec<u8>> {
        let file = if let Some(path) = path {
            let Some(file) = self.files()?.into_iter().find(|file| file.path == path) else {
                return Ok(Vec::new());
            };
            Some(file)
        } else {
            None
        };
        let args = diff_args(self.before, self.after, &["--find-renames"], file.as_ref());
        Ok(git_stdout_bytes(&self.repo, &args)?)
    }
}

/// Ends at the newest nonempty interval, using the same observations as the
/// turn cards. No transcript join or line counts are needed for proof receipts.
pub(crate) fn latest_edit(
    store: &SqliteStore,
    record: &LfSession,
    after: OffsetDateTime,
) -> Result<Option<OffsetDateTime>> {
    let (Some(repo), snapshots) = checkout_captures(store, record)? else {
        return Ok(None);
    };
    for (before, end) in pairs(&snapshots).into_iter().rev() {
        if end.sequence <= after.unix_timestamp_nanos() {
            break;
        }
        let Some((base, head)) = before.tree().zip(end.tree()) else {
            continue;
        };
        let args = diff_args(base, head, &["--quiet"], None);
        let output = run_git(&repo, &args)?;
        if output.status.code() == Some(1) {
            return Ok(Some(OffsetDateTime::from_unix_timestamp_nanos(
                end.sequence,
            )?));
        }
        successful_output(&args, output)?;
    }
    Ok(None)
}

/// Read at most 64 captures, with the join bounded by the transcript page
/// limit. Missing transcript evidence leaves the interval in time order.
pub fn session_turn_diffs(store: &SqliteStore, record: &LfSession) -> Result<Vec<SessionTurnDiff>> {
    let session = &record.id;
    let (repo, snapshots) = checkout_captures(store, record)?;
    let intervals = intervals(repo.as_deref(), &snapshots)?;
    if intervals.is_empty() {
        return Ok(Vec::new());
    }
    let mut turns = Vec::new();
    let mut before = None;
    for _ in 0..TRANSCRIPT_PAGES {
        let page = match crate::transcript::session_transcript_page(
            store,
            session.as_str(),
            before.as_deref(),
        ) {
            Ok(page) => page,
            Err(error) => {
                tracing::warn!(%error, %session, "could not join checkout snapshots to transcript");
                break;
            }
        };
        let Some(conversation) = page.conversation else {
            break;
        };
        before = conversation.window.older;
        if let TranscriptContent::Read { turns: page_turns } = conversation.content {
            turns.extend(page_turns);
        }
        if before.is_none()
            || intervals
                .iter()
                .all(|interval| turn_keys(&turns, interval).is_some())
        {
            break;
        }
    }
    let mut remaining = READ_BYTES - 2;
    let mut diffs = Vec::new();
    for mut interval in intervals.into_iter().rev() {
        interval.diff.turn = turn_keys(&turns, &interval);
        let size = serde_json::to_vec(&interval.diff)?.len() + 1;
        let Some(left) = remaining.checked_sub(size) else {
            break;
        };
        remaining = left;
        diffs.push(interval.diff);
    }
    diffs.reverse();
    Ok(diffs)
}

#[derive(Debug)]
pub(crate) struct ForkPoint {
    pub repo: PathBuf,
    pub after: String,
    pub head: String,
    pub recorded_at: UnixSeconds,
}

/// A fork needs only the End capture and the commit it was taken on.
pub(crate) fn fork_point(
    store: &SqliteStore,
    record: &LfSession,
    after_oid: &str,
) -> Result<Option<ForkPoint>> {
    let (Some(repo), snapshots) = checkout_captures(store, record)? else {
        return Ok(None);
    };
    for (_, end) in pairs(&snapshots) {
        if end.tree() == Some(after_oid) {
            let parent = format!("{}^", end.oid);
            let head = git_command_text(&repo, &["rev-parse", "--verify", "--quiet", &parent])
                .context("the snapshot has no recorded HEAD")?;
            return Ok(Some(ForkPoint {
                repo,
                after: end.oid.clone(),
                head,
                recorded_at: end.record.recorded_at,
            }));
        }
    }
    Ok(None)
}

impl ForkPoint {
    /// Restore the captured tree as uncommitted changes in a clean checkout.
    pub(crate) fn restore(&self, checkout: &Path) -> Result<()> {
        let at = git_command_text(checkout, &["rev-parse", "HEAD"])?;
        ensure!(at == self.head, "checkout is not at the snapshot's HEAD");
        let dirty = git_command_text(
            checkout,
            &["status", "--porcelain=v1", "--untracked-files=all"],
        )?;
        ensure!(dirty.is_empty(), "checkout already has changes");
        // read-tree makes files match the snapshot tree; the mixed reset then
        // unstages them, leaving the HEAD-to-snapshot difference as plain edits.
        super::git_mutation(checkout, &["read-tree", "--reset", "-u", &self.after])?;
        super::git_mutation(checkout, &["reset", "-q"])?;
        Ok(())
    }
}

fn git_command_text(repo: &Path, args: &[&str]) -> Result<String> {
    text(git_stdout_bytes(repo, args)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::{git_mutation, git_stdout};

    fn repo() -> tempfile::TempDir {
        let repo = tempfile::tempdir().unwrap();
        git_mutation(repo.path(), &["init", "-q"]).unwrap();
        fs::create_dir(repo.path().join(".lf")).unwrap();
        fs::write(repo.path().join(".lf/committed"), "old note\n").unwrap();
        fs::write(repo.path().join("tracked"), "before\n").unwrap();
        git_mutation(repo.path(), &["add", "."]).unwrap();
        git_mutation(
            repo.path(),
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.test",
                "commit",
                "--no-gpg-sign",
                "--no-verify",
                "-qm",
                "baseline",
            ],
        )
        .unwrap();
        repo
    }

    #[test]
    fn restore_puts_tracked_and_untracked_changes_in_a_fork_without_a_commit() {
        let repo = repo();
        let cwd = repo.path();
        let home = tempfile::tempdir().unwrap();
        let store = crate::store::opening::open_ephemeral(&home.path().join("store.db")).unwrap();
        let mut session =
            store.test_session("session_fork", &crate::session_record::new_artifact_key());
        session.cwd = cwd.to_owned();
        fs::write(cwd.join("gone"), "deleted later\n").unwrap();
        git_mutation(cwd, &["add", "gone"]).unwrap();
        git_mutation(
            cwd,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.test",
                "commit",
                "--no-gpg-sign",
                "--no-verify",
                "-qm",
                "add gone",
            ],
        )
        .unwrap();
        let head = git_stdout(cwd, &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_owned();
        record(&store, cwd, session.id.clone(), Boundary::Start, Some("t"));
        fs::write(cwd.join("tracked"), "after\n").unwrap();
        fs::remove_file(cwd.join("gone")).unwrap();
        fs::write(cwd.join("new source"), "new\n").unwrap();
        record(&store, cwd, session.id.clone(), Boundary::End, Some("t"));
        let (_, snapshots) = checkout_captures(&store, &session).unwrap();
        assert!(fork_point(&store, &session, &snapshots[0].oid)
            .unwrap()
            .is_none());
        let point = fork_point(&store, &session, &snapshots[1].oid)
            .unwrap()
            .unwrap();
        assert_eq!(point.head, head);

        let fork = tempfile::tempdir().unwrap();
        let fork = fork.path().join("fork");
        let path = fork.to_str().unwrap();
        git_mutation(cwd, &["worktree", "add", "-q", "--detach", path, &head]).unwrap();
        // The original checkout keeps its own changes.
        let status = git_stdout(cwd, &["status", "--porcelain=v1"]).unwrap();
        point.restore(&fork).unwrap();

        assert_eq!(
            git_stdout(cwd, &["status", "--porcelain=v1"]).unwrap(),
            status
        );
        assert_eq!(fs::read_to_string(fork.join("tracked")).unwrap(), "after\n");
        assert!(!fork.join("gone").exists());
        assert_eq!(
            fs::read_to_string(fork.join("new source")).unwrap(),
            "new\n"
        );
        assert_eq!(
            git_stdout(&fork, &["rev-parse", "HEAD"]).unwrap().trim(),
            head
        );
        assert_eq!(
            git_stdout(&fork, &["status", "--porcelain=v1"]).unwrap(),
            " D gone\n M tracked\n?? \"new source\"\n"
        );
        let error = point.restore(&fork).unwrap_err();
        assert!(
            error.to_string().contains("already has changes"),
            "{error:#}"
        );
    }

    #[test]
    fn snapshots_compare_working_sources_without_touching_head_or_index() {
        let repo = repo();
        let cwd = repo.path();
        let session = LfSessionId::from("session_sources");
        let misses = cwd.join("unused.git");
        let head = git_stdout(cwd, &["rev-parse", "HEAD"]).unwrap();
        capture(
            cwd,
            &misses,
            session.clone(),
            Boundary::Start,
            Some("turn-1"),
        )
        .unwrap();

        fs::write(cwd.join("tracked"), "staged\n").unwrap();
        fs::write(cwd.join(".lf/committed"), "staged note\n").unwrap();
        fs::write(cwd.join(".lf/new"), "private note\n").unwrap();
        git_mutation(cwd, &["add", "tracked", ".lf"]).unwrap();
        fs::write(cwd.join("tracked"), "after\n").unwrap();
        fs::write(cwd.join("new\nsource"), "new source\n").unwrap();
        let status = git_stdout(cwd, &["status", "--porcelain=v1"]).unwrap();
        let index = fs::read(cwd.join(".git/index")).unwrap();

        capture(cwd, &misses, session.clone(), Boundary::End, Some("turn-1")).unwrap();
        assert_eq!(fs::read(cwd.join(".git/index")).unwrap(), index);
        assert_eq!(
            git_stdout(cwd, &["status", "--porcelain=v1"]).unwrap(),
            status
        );
        assert_eq!(git_stdout(cwd, &["rev-parse", "HEAD"]).unwrap(), head);

        let mut snapshots = captures(cwd, &session, OffsetDateTime::now_utc()).unwrap();
        snapshots.reverse();
        assert_eq!(snapshots[1].record.head_oid.as_deref(), Some(head.trim()));
        assert_eq!(
            git_stdout(
                cwd,
                &["show", &format!("{}:.lf/committed", snapshots[1].oid)]
            )
            .unwrap(),
            "old note\n"
        );
        let diffs = intervals(Some(cwd), &snapshots).unwrap();
        let diff = &diffs[0].diff;
        assert_eq!((diff.files, diff.added, diff.removed), (2, 2, 1));
        let patch = git_stdout(
            cwd,
            &[
                "diff",
                diff.before_oid.as_deref().unwrap(),
                diff.after_oid.as_deref().unwrap(),
                "--",
            ],
        )
        .unwrap();
        assert!(patch.contains("-before\n+after\n"));
        assert!(patch.contains("+new source\n"));
        assert!(!patch.contains(".lf/"));
    }

    #[test]
    fn turn_numstat_preserves_renames_binary_files_and_path_separators() {
        use loopflow_model::contract::ChangedLines;
        let files = crate::git::parse_numstat(concat!(
            "2\t1\tplain\tname\0",
            "-\t-\tbin.dat\0",
            "1\t0\t\0old\tname\0new\nname\0",
            "-\t-\t\0old.bin\0new.bin\0",
        ))
        .unwrap();
        assert_eq!(
            files,
            [
                SessionTurnFile {
                    path: "plain\tname".into(),
                    old_path: None,
                    lines: Some(ChangedLines {
                        added: 2,
                        removed: 1
                    })
                },
                SessionTurnFile {
                    path: "bin.dat".into(),
                    old_path: None,
                    lines: None
                },
                SessionTurnFile {
                    path: "new\nname".into(),
                    old_path: Some("old\tname".into()),
                    lines: Some(ChangedLines {
                        added: 1,
                        removed: 0
                    })
                },
                SessionTurnFile {
                    path: "new.bin".into(),
                    old_path: Some("old.bin".into()),
                    lines: None
                },
            ]
        );
    }

    #[test]
    fn turn_patch_requires_both_captures_from_the_same_interval() {
        let repo = repo();
        let home = tempfile::tempdir().unwrap();
        let store = crate::store::opening::open_ephemeral(&home.path().join("store.db")).unwrap();
        let mut session =
            store.test_session("session_pairs", &crate::session_record::new_artifact_key());
        let cwd = repo.path();
        session.cwd = cwd.to_owned();
        let misses = misses_repo(home.path());
        for id in ["first", "second"] {
            capture(cwd, &misses, session.id.clone(), Boundary::Start, Some(id)).unwrap();
            fs::write(cwd.join("tracked"), id).unwrap();
            capture(cwd, &misses, session.id.clone(), Boundary::End, Some(id)).unwrap();
        }
        let (_, snapshots) = checkout_captures(&store, &session).unwrap();
        let patch = |start: usize, end: usize| {
            retained_pair(&store, &session, &snapshots[start].oid, &snapshots[end].oid)
                .unwrap()
                .map(|pair| pair.patch(None).unwrap())
        };
        assert!(patch(0, 3).is_none());
        assert!(patch(0, 2).is_none());
        let patch = String::from_utf8(patch(2, 3).unwrap()).unwrap();
        assert!(patch.contains("-first\n"));
        assert!(patch.contains("+second\n"));
    }

    #[test]
    fn snapshot_of_empty_head_captures_new_source() {
        let repo = tempfile::tempdir().unwrap();
        let cwd = repo.path();
        git_mutation(cwd, &["init", "-q"]).unwrap();
        git_mutation(
            cwd,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.test",
                "commit",
                "--allow-empty",
                "--no-gpg-sign",
                "--no-verify",
                "-qm",
                "empty",
            ],
        )
        .unwrap();
        let session = LfSessionId::from("session_empty_head");
        let misses = cwd.join("unused.git");
        capture(cwd, &misses, session.clone(), Boundary::Start, None).unwrap();
        fs::write(cwd.join("new.txt"), "new source\n").unwrap();
        capture(cwd, &misses, session.clone(), Boundary::End, None).unwrap();

        let mut captures = captures(cwd, &session, OffsetDateTime::now_utc()).unwrap();
        assert_eq!(captures.len(), 2);
        assert!(captures
            .iter()
            .all(|entry| entry.record.missed_reason.is_none()));
        captures.reverse();
        let intervals = intervals(Some(cwd), &captures).unwrap();
        assert_eq!(intervals.len(), 1);
        assert_eq!(intervals[0].diff.files, 1);
        assert_eq!(intervals[0].diff.added, 1);
        assert!(git_stdout(cwd, &["ls-files", "--cached"])
            .unwrap()
            .is_empty());
    }

    #[test]
    fn sparse_checkout_keeps_head_paths_and_captures_ignored_staged_additions() {
        let repo = repo();
        let cwd = repo.path();
        fs::create_dir(cwd.join("hidden")).unwrap();
        fs::write(cwd.join("hidden/file"), "kept\n").unwrap();
        fs::write(cwd.join(".gitignore"), "staged\n").unwrap();
        git_mutation(cwd, &["add", "."]).unwrap();
        git_mutation(
            cwd,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.test",
                "commit",
                "--no-gpg-sign",
                "--no-verify",
                "-qm",
                "sparse base",
            ],
        )
        .unwrap();
        git_mutation(cwd, &["sparse-checkout", "set"]).unwrap();
        assert!(!cwd.join("hidden/file").exists());

        fs::write(cwd.join("staged"), "index\n").unwrap();
        git_mutation(cwd, &["add", "--force", "staged"]).unwrap();
        fs::write(cwd.join("staged"), "working\n").unwrap();
        let session = LfSessionId::from("sparse");
        capture(
            cwd,
            &cwd.join("unused.git"),
            session.clone(),
            Boundary::Start,
            None,
        )
        .unwrap();
        let snapshots = captures(cwd, &session, OffsetDateTime::now_utc()).unwrap();
        let oid = &snapshots[0].oid;
        assert_eq!(
            git_stdout(cwd, &["show", &format!("{oid}:hidden/file")]).unwrap(),
            "kept\n"
        );
        assert_eq!(
            git_stdout(cwd, &["show", &format!("{oid}:staged")]).unwrap(),
            "working\n"
        );
    }

    #[test]
    fn oversized_and_missing_checkouts_keep_receipts_without_patch_endpoints() {
        let repo = repo();
        let cwd = repo.path();
        let home = tempfile::tempdir().unwrap();
        let misses = home.path().join("turn-snapshot-misses.git");
        let session = LfSessionId::from("session_skips");
        capture(cwd, &misses, session.clone(), Boundary::Start, None).unwrap();
        fs::File::create(cwd.join("huge"))
            .unwrap()
            .set_len(MAX_FILE + 1)
            .unwrap();
        capture(cwd, &misses, session.clone(), Boundary::End, None).unwrap();
        let mut snapshots = captures(cwd, &session, OffsetDateTime::now_utc()).unwrap();
        snapshots.reverse();
        let diffs = intervals(Some(cwd), &snapshots).unwrap();
        assert!(diffs[0].diff.before_oid.is_some());
        assert_eq!(diffs[0].diff.after_oid, None);
        assert_eq!(
            diffs[0].diff.missed_reason.as_deref(),
            Some("An untracked file exceeds 2 MiB")
        );

        capture(home.path(), &misses, session.clone(), Boundary::Start, None).unwrap();
        capture(
            &home.path().join("gone"),
            &misses,
            session.clone(),
            Boundary::End,
            None,
        )
        .unwrap();
        let mut snapshots = captures(&misses, &session, OffsetDateTime::now_utc()).unwrap();
        snapshots.reverse();
        let diffs = intervals(None, &snapshots).unwrap();
        assert_eq!(diffs[0].diff.before_oid, None);
        assert_eq!(diffs[0].diff.after_oid, None);
        assert_eq!(
            diffs[0].diff.missed_reason.as_deref(),
            Some("Working directory is missing")
        );
    }

    #[test]
    fn transcript_join_uses_the_same_key_as_the_session_page() {
        let repo = repo();
        let home = tempfile::tempdir().unwrap();
        let store = crate::store::opening::open_ephemeral(&home.path().join("store.db")).unwrap();
        let mut session =
            store.test_session("session_join", &crate::session_record::new_artifact_key());
        session.cwd = repo.path().to_owned();
        store
            .relocate_session(session.id.as_str(), &session.cwd)
            .unwrap();
        let thread = home.path().join("native.jsonl");
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE agent_sessions SET provider='pi', provider_thread=?2 WHERE id=?1",
                rusqlite::params![session.id, thread.to_str().unwrap()],
            )
            .unwrap();

        record(
            &store,
            &session.cwd,
            session.id.clone(),
            Boundary::Start,
            None,
        );
        let stamp = OffsetDateTime::now_utc().format(&Rfc3339).unwrap();
        let user = serde_json::json!({
            "type": "message", "id": "u", "parentId": null, "timestamp": stamp,
            "message": {"role": "user", "content": "Edit the source"}
        });
        let assistant = serde_json::json!({
            "type": "message", "id": "a", "parentId": "u", "timestamp": stamp,
            "message": {"role": "assistant", "stopReason": "stop", "content": [{"type":"text","text":"done"}]}
        });
        fs::write(&thread, format!("{user}\n{assistant}\n")).unwrap();
        fs::write(session.cwd.join("tracked"), "changed\n").unwrap();
        record(
            &store,
            &session.cwd,
            session.id.clone(),
            Boundary::End,
            None,
        );

        let page =
            crate::transcript::session_transcript_page(&store, session.id.as_str(), None).unwrap();
        let TranscriptContent::Read { turns } = page.conversation.unwrap().content else {
            panic!("Pi conversation has no transcript");
        };
        let diffs = session_turn_diffs(&store, &session).unwrap();
        assert_eq!(diffs.len(), 1);
        assert!(diffs[0].turn.is_some());
        assert_eq!(diffs[0].turn, turns[0].key);
    }

    #[test]
    fn retention_keeps_64_for_the_current_session_and_expires_other_sessions() {
        let repo = repo();
        let cwd = repo.path();
        let own = prefix(&LfSessionId::from("current"));
        let now = OffsetDateTime::now_utc();
        let head = git_stdout(cwd, &["rev-parse", "HEAD"]).unwrap();
        let head = head.trim();
        for i in 0..66 {
            let reference = format!("{own}{:020}", now.unix_timestamp_nanos() - i);
            git_mutation(cwd, &["update-ref", &reference, head, ""]).unwrap();
        }
        let oldest = format!("{own}{:020}", now.unix_timestamp_nanos() - 65);
        let recent_other = format!("{PREFIX}other/{:020}", now.unix_timestamp_nanos());
        let expired_other = format!("{PREFIX}other/{:020}", cutoff(now) - 1);
        git_mutation(cwd, &["update-ref", &recent_other, head, ""]).unwrap();
        git_mutation(cwd, &["update-ref", &expired_other, head, ""]).unwrap();
        let collision = git_mutation(cwd, &["update-ref", &recent_other, head, ""]);
        assert!(collision.is_err());

        prune(cwd, &own, now).unwrap();
        let refs = git_stdout(cwd, &["for-each-ref", "--format=%(refname)", PREFIX]).unwrap();
        assert_eq!(
            refs.lines()
                .filter(|reference| reference.starts_with(&own))
                .count(),
            RETAIN
        );
        assert!(!refs
            .lines()
            .any(|reference| reference == oldest || reference == expired_other));
        assert!(refs.lines().any(|reference| reference == recent_other));
    }
}
