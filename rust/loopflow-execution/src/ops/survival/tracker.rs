use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};

use super::{
    classify::{classify, Exclusion},
    history::Commit,
    ExcludedLines, PrFate, PrSurvival,
};
use anyhow::{ensure, Result};

type Owner = u32;
const DIRECT: Owner = u32::MAX;
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct FileId(usize);

struct File {
    id: FileId,
    creator: Owner,
    excluded: Option<Exclusion>,
    lines: Vec<Owner>,
}

struct Entry {
    row: PrSurvival,
    live: usize,
    built_on: bool,
    reverted: Option<(String, Option<u64>)>,
    delta: Delta,
}

impl Entry {
    fn snapshot(&mut self, days: u32) {
        let row = &mut self.row;
        if row.added_lines == 0 {
            return;
        }
        if days > 0 {
            let share = self.live as f64 / row.added_lines as f64;
            match days {
                7 => row.days_7 = Some(share),
                30 => row.days_30 = Some(share),
                90 => row.days_90 = Some(share),
                _ => unreachable!(),
            }
            row.fate_horizon_days = Some(days);
            row.fate = Some(if share < 0.5 {
                PrFate::Rewritten
            } else if self.built_on {
                PrFate::BuiltOn
            } else {
                PrFate::Untouched
            });
        }
        if let Some((sha, number)) = &self.reverted {
            row.fate = Some(PrFate::Reverted);
            row.reverted_by_commit = Some(sha.clone());
            row.reverted_by_pr = *number;
        }
    }
}

// Only deleted text signatures are retained between commits. Git supplies
// the text again when a live line leaves, so files need only owner indices.
#[derive(Default)]
struct Delta {
    files: HashMap<FileId, (usize, usize)>, // net insertions, deletions
    removed: HashMap<(FileId, u64), usize>,
}

const MIN_ADDED: usize = 3;
const UNDO: usize = 80;
const RESTORE: usize = 75;
const RESTORE_PRECISION: usize = 65;
const PURE_UNDO: usize = 85;
const PURE_REPLACEMENT: usize = 15;
const UNDO_PRECISION: usize = 50;

impl Entry {
    fn undone(&self, lost: usize, change: &Delta, added: &HashMap<(FileId, u64), usize>) -> bool {
        let total = self.row.added_lines;
        if total < MIN_ADDED || lost * 100 < UNDO * total || self.reverted.is_some() {
            return false;
        }
        let insertions: usize = self
            .delta
            .files
            .keys()
            .filter_map(|id| change.files.get(id))
            .map(|(plus, _)| plus)
            .sum();
        if self.delta.removed.is_empty() {
            // Without old content to match, a broad deletion can look like
            // an exact inverse in just the files this PR introduced.
            let deletions: usize = change.files.values().map(|(_, minus)| minus).sum();
            return lost * 100 >= PURE_UNDO * total
                && insertions * 100 <= PURE_REPLACEMENT * total
                && lost * 100 >= UNDO_PRECISION * deletions;
        }
        let removed: usize = self.delta.removed.values().sum();
        let restored: usize = self
            .delta
            .removed
            .iter()
            .map(|(key, n)| *n.min(added.get(key).unwrap_or(&0)))
            .sum();
        restored * 100 >= RESTORE * removed && restored * 100 >= RESTORE_PRECISION * insertions
    }
}

struct Line {
    file: FileId,
    hash: u64,
    len: usize,
    first: bool,
    owner: Option<Owner>,
}

impl Line {
    fn new(file: FileId, text: &[u8], first: bool, owner: Option<Owner>) -> Self {
        let mut hasher = DefaultHasher::new();
        text.hash(&mut hasher);
        Self {
            file,
            hash: hasher.finish(),
            len: text.len(),
            first,
            owner,
        }
    }
}

// Match blocks first so their blank lines and braces travel with the code.
// A match consumes its source once, even if the destination has duplicates.
fn moves(removed: &mut [Line], added: &mut [Line]) {
    if removed.is_empty() || added.is_empty() {
        return;
    }
    let mut pairs = HashMap::<_, Vec<usize>>::new();
    for (i, pair) in removed.windows(2).enumerate().rev() {
        if !pair[1].first {
            pairs
                .entry((pair[0].hash, pair[1].hash))
                .or_default()
                .push(i);
        }
    }
    for i in 0..added.len() - 1 {
        if added[i].owner.is_some() || added[i + 1].first {
            continue;
        }
        let key = (added[i].hash, added[i + 1].hash);
        let Some(indices) = pairs.get_mut(&key) else {
            continue;
        };
        let Some(j) = std::iter::from_fn(|| indices.pop())
            .find(|&j| removed[j].owner.is_some() && removed[j + 1].owner.is_some())
        else {
            continue;
        };
        for (n, (src, dst)) in removed[j..].iter_mut().zip(&mut added[i..]).enumerate() {
            if src.owner.is_none() || src.hash != dst.hash || (n > 0 && (src.first || dst.first)) {
                break;
            }
            dst.owner = src.owner.take();
        }
    }
    let mut singles = HashMap::<_, Vec<usize>>::new();
    for (j, line) in removed.iter().enumerate().rev() {
        if line.owner.is_some() && line.len >= 16 {
            singles.entry(line.hash).or_default().push(j)
        }
    }
    for line in added.iter_mut().filter(|line| line.owner.is_none()) {
        if let Some(j) = singles.get_mut(&line.hash).and_then(Vec::pop) {
            line.owner = removed[j].owner.take();
        }
    }
}

#[derive(Default)]
pub(super) struct Tracker {
    next_file: usize,
    files: HashMap<Vec<u8>, File>,
    entries: Vec<Entry>,
    deadlines: BTreeMap<i64, Vec<(Owner, u32)>>,
    watermark: i64,
}

impl Tracker {
    fn snapshot_before(&mut self, time: i64) {
        self.watermark = self.watermark.max(time);
        while self
            .deadlines
            .first_key_value()
            .is_some_and(|(&deadline, _)| deadline < self.watermark)
        {
            for (id, days) in self.deadlines.pop_first().expect("pending horizon").1 {
                self.entries[id as usize].snapshot(days);
            }
        }
    }

    pub fn finish(mut self, as_of: i64) -> Vec<PrSurvival> {
        self.snapshot_before(as_of + 1);
        self.entries
            .into_iter()
            .rev()
            .map(|mut entry| {
                if entry.row.fate_horizon_days.is_none() {
                    entry.snapshot(0)
                }
                entry.row
            })
            .collect()
    }

    pub fn apply(
        &mut self,
        commit: Commit,
        as_of: i64,
        attributes: &HashSet<Vec<u8>>,
    ) -> Result<()> {
        self.snapshot_before(commit.time.min(as_of + 1));
        let owner = if commit.number.is_some() {
            self.entries.len() as Owner
        } else {
            DIRECT
        };
        let mut excluded = ExcludedLines::ZERO;
        // Detach every old path before installing destinations (rename chains).
        let mut staged = Vec::new();
        let mut removed = Vec::new();
        let mut added = Vec::new();
        for change in commit.changes {
            let mut file = match change.old {
                Some(path) => self.files.remove(&path).ok_or_else(|| {
                    anyhow::anyhow!("missing tracked file {}", String::from_utf8_lossy(&path))
                })?,
                None => {
                    self.next_file += 1;
                    let path = change.new.as_ref().expect("new file path");
                    let excluded =
                        classify(path, attributes, change.hunks.iter().flat_map(|h| &h.added));
                    File {
                        id: FileId(self.next_file),
                        creator: owner,
                        excluded,
                        lines: vec![],
                    }
                }
            };
            if change.binary {
                for previous in file.lines.drain(..) {
                    removed.push(Line::new(file.id, b"", true, Some(previous)));
                }
                file.excluded = Some(Exclusion::Generated);
            }
            let mut positions = Vec::new();
            for hunk in change.hunks {
                if let Some(kind) = file.excluded {
                    kind.count(&mut excluded, hunk.added.len());
                    continue;
                }
                let start = hunk.start;
                let end = start + hunk.removed.len();
                ensure!(
                    end <= file.lines.len(),
                    "hunk outside file {:?} ({start}..{end} of {})",
                    change.new,
                    file.lines.len()
                );
                let old = file
                    .lines
                    .splice(start..end, std::iter::repeat_n(owner, hunk.added.len()));
                for (i, (text, previous)) in hunk.removed.iter().zip(old).enumerate() {
                    removed.push(Line::new(file.id, text, i == 0, Some(previous)));
                }
                for (i, text) in hunk.added.iter().enumerate() {
                    positions.push((start + i, added.len()));
                    added.push(Line::new(file.id, text, i == 0, None));
                }
            }
            if let Some(path) = change.new {
                staged.push((path, file, positions));
            }
        }
        moves(&mut removed, &mut added);
        let mut delta = Delta::default();
        let mut lost = HashMap::new();
        for line in removed {
            if let Some(previous) = line.owner {
                delta.files.entry(line.file).or_default().1 += 1;
                if previous != DIRECT {
                    *lost.entry(previous).or_insert(0usize) += 1
                }
                if line.len > 0 && owner != DIRECT {
                    *delta.removed.entry((line.file, line.hash)).or_default() += 1
                }
            }
        }
        let mut insertions = HashMap::new();
        let mut count = 0;
        for line in added.iter().filter(|line| line.owner.is_none()) {
            count += 1;
            delta.files.entry(line.file).or_default().0 += 1;
            if !lost.is_empty() {
                *insertions.entry((line.file, line.hash)).or_default() += 1
            }
        }
        for (previous, n) in lost {
            let entry = &mut self.entries[previous as usize];
            entry.live -= n;
            if entry.undone(n, &delta, &insertions) {
                entry.reverted = Some((commit.sha.clone(), commit.number));
            }
        }
        for (path, mut file, positions) in staged {
            for &(pos, index) in &positions {
                if let Some(previous) = added[index].owner {
                    file.lines[pos] = previous
                }
            }
            for (pos, index) in positions {
                if added[index].owner.is_some() {
                    continue;
                }
                let nearby = &file.lines[pos.saturating_sub(10)..(pos + 11).min(file.lines.len())];
                for &id in nearby.iter().chain([&file.creator]) {
                    if id != DIRECT && id != owner {
                        self.entries[id as usize].built_on = true
                    }
                }
            }
            self.files.insert(path, file);
        }
        if let Some(number) = commit.number {
            for days in [7, 30, 90] {
                let deadline = commit.time + i64::from(days) * 86400;
                if deadline <= as_of {
                    self.deadlines
                        .entry(deadline)
                        .or_default()
                        .push((owner, days))
                }
            }
            let row = PrSurvival {
                number,
                merge_commit: commit.sha,
                merged_at: commit.time,
                task: None,
                flow: None,
                added_lines: count,
                excluded,
                days_7: None,
                days_30: None,
                days_90: None,
                fate: None,
                fate_horizon_days: None,
                reverted_by_commit: None,
                reverted_by_pr: None,
            };
            self.entries.push(Entry {
                row,
                live: count,
                built_on: false,
                reverted: None,
                delta,
            });
        }
        Ok(())
    }
}
