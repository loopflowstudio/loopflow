//! Pair raw NUL-delimited paths with patches in Git's diff order. Paths in
//! patch headers can contain spaces, escape sequences and even " b/".
use std::io::BufRead;
use std::path::Path;
use std::process::Command;

use crate::git::read::{read, record};
use anyhow::{ensure, Context, Result};
use loopflow_storage::sqlite::pr_attributions::{MergedPrAttribution, MergedPrAttributions};

pub(super) struct Commit {
    pub sha: String,
    pub time: i64,
    pub pr: Option<MergedPrAttribution>,
    pub changes: Vec<Change>,
}

pub(super) struct Change {
    pub old: Option<Vec<u8>>,
    pub new: Option<Vec<u8>>,
    pub binary: bool,
    pub hunks: Vec<Hunk>,
}

#[derive(Default)]
pub(super) struct Hunk {
    pub start: usize,
    pub removed: Vec<Vec<u8>>,
    pub added: Vec<Vec<u8>>,
}

pub(super) fn git(repo: &Path, args: &[&str]) -> Result<String> {
    let mut command = Command::new("git");
    command.current_dir(repo).args(args);
    read(command, |input| {
        let mut value = String::new();
        input.read_to_string(&mut value)?;
        Ok(value.trim_end().to_owned())
    })
}

pub(super) fn walk(
    repo: &Path,
    tip: &str,
    attribution: &MergedPrAttributions,
    mut apply: impl FnMut(Commit) -> Result<()>,
) -> Result<()> {
    let mut command = Command::new("git");
    command.current_dir(repo).args([
        "-c",
        "diff.renameLimit=0",
        "log",
        "--first-parent",
        "--reverse",
        "--diff-merges=first-parent",
        "--root",
        "-M",
        "--raw",
        "-z",
        "-p",
        "-U0",
        "--inter-hunk-context=0",
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        "--no-notes",
        "--no-show-signature",
        "--submodule=short",
        "--format=C%H %ct %s",
        tip,
        "--",
    ]);
    read(command, |input| {
        while let Some(header) = record(input, 0, 16 << 20)? {
            let header = String::from_utf8_lossy(&header);
            let mut fields = header
                .strip_prefix('C')
                .context("missing Git commit marker")?
                .splitn(3, ' ');
            let sha = fields.next().context("missing Git SHA")?;
            let time = fields.next().context("missing Git timestamp")?.parse()?;
            let pr = identify(attribution, sha, fields.next().unwrap_or(""));
            let changes = changes(input).with_context(|| format!("reading patch for {sha}"))?;
            apply(Commit {
                sha: sha.to_owned(),
                time,
                pr,
                changes,
            })
            .with_context(|| format!("tracking {sha}"))?;
        }
        Ok(())
    })
}

fn identify(
    records: &MergedPrAttributions,
    sha: &str,
    subject: &str,
) -> Option<MergedPrAttribution> {
    if let Some(pr) = records.by_sha.get(sha) {
        return Some(pr.clone());
    }
    let number = if let Some(rest) = subject.strip_prefix("Merge pull request #") {
        rest.split_whitespace().next()?
    } else {
        subject.strip_suffix(')')?.rsplit_once("(#")?.1
    }
    .parse()
    .ok()?;
    let unmatched = MergedPrAttribution {
        number,
        task: None,
        flow: None,
    };
    Some(records.by_number.get(&number).cloned().unwrap_or(unmatched))
}

fn field(input: &mut dyn BufRead) -> Result<Vec<u8>> {
    record(input, 0, 1 << 20)?.context("missing raw diff field")
}

fn changes(input: &mut dyn BufRead) -> Result<Vec<Change>> {
    let mut changes = Vec::new();
    if input.fill_buf()?.first() != Some(&b'\n') {
        return Ok(changes);
    }
    input.consume(1);
    loop {
        let meta = field(input)?;
        if meta.is_empty() {
            break;
        }
        let kind = *meta
            .rsplit(|b| *b == b' ')
            .next()
            .and_then(|s| s.first())
            .context("missing diff status")?;
        let path = field(input)?;
        let change = |old, new| Change {
            old,
            new,
            binary: false,
            hunks: vec![],
        };
        match kind {
            b'A' => changes.push(change(None, Some(path))),
            b'D' => changes.push(change(Some(path), None)),
            b'R' => changes.push(change(Some(path), Some(field(input)?))),
            b'M' => changes.push(change(Some(path.clone()), Some(path))),
            b'T' => {
                changes.push(change(Some(path.clone()), None));
                changes.push(change(None, Some(path)));
            }
            _ => anyhow::bail!("unexpected Git status {meta:?}"),
        }
    }
    let mut line = Vec::new();
    let mut pending = changes.iter_mut();
    let mut current = None;
    while !matches!(input.fill_buf()?.first(), None | Some(b'C')) {
        line.clear();
        input.read_until(b'\n', &mut line)?;
        if line.starts_with(b"diff --git ") {
            current = Some(pending.next().context("extra patch")?);
            continue;
        }
        let change = current.as_deref_mut().context("missing patch header")?;
        if line.starts_with(b"Binary files ") {
            change.binary = true
        }
        if line.starts_with(b"@@ ") {
            let range = line
                .split(|&b| b == b' ')
                .nth(2)
                .context("missing hunk position")?;
            let mut parts = std::str::from_utf8(range)?
                .trim_start_matches('+')
                .split(',');
            let pos: usize = parts.next().context("missing position")?.parse()?;
            let start = if parts.next() == Some("0") {
                pos
            } else {
                pos.saturating_sub(1)
            };
            change.hunks.push(Hunk {
                start,
                ..Hunk::default()
            });
        } else if let Some(hunk) = change.hunks.last_mut() {
            match line.first() {
                Some(b'+') => hunk.added.push(line[1..].trim_ascii().to_vec()),
                Some(b'-') => hunk.removed.push(line[1..].trim_ascii().to_vec()),
                _ => {}
            }
        }
    }
    ensure!(pending.next().is_none(), "missing patch");
    Ok(changes)
}
