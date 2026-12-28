use std::collections::BTreeSet;
use std::io;
use std::path::Path;
use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::git::scratch;
use crate::ops::OpsResult;

const LOCAL_PATH_LIMIT: usize = 2_000;
const MATCH_LIMIT: usize = 100;

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TaskFileInventory {
    pub paths: Vec<String>,
    pub truncated: bool,
}

pub fn task_find(
    worktree: &Path,
    query: Option<&str>,
    limit: Option<usize>,
) -> OpsResult<TaskFileInventory> {
    let inventory = crate::observe::checkout_files(worktree)?;
    Ok(inventory.matches(query.unwrap_or(""), limit))
}

impl TaskFileInventory {
    pub(crate) fn scan(worktree: &Path) -> io::Result<Self> {
        let root = worktree.canonicalize()?;
        crate::observe::record_spawn();
        let output = Command::new("git")
            .args([
                "ls-files",
                "-z",
                "--cached",
                "--others",
                "--exclude-standard",
                "--deduplicate",
            ])
            .current_dir(&root)
            .env("GIT_OPTIONAL_LOCKS", "0")
            .output()?;
        if !output.status.success() {
            return Err(io::Error::other(
                String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            ));
        }
        let (scratch, truncated) = scratch::paths(&root)?;
        let mut paths: BTreeSet<String> = scratch.into_iter().collect();
        for bytes in output
            .stdout
            .split(|byte| *byte == 0)
            .filter(|path| !path.is_empty())
        {
            let Ok(path) = std::str::from_utf8(bytes) else {
                continue;
            };
            paths.insert(path.to_string());
        }
        let mut files = Vec::new();
        for path in paths {
            let absolute = root.join(&path);
            let Ok(target) = absolute.canonicalize() else {
                continue;
            };
            if !target.starts_with(&root) {
                continue;
            }
            if !target.is_file() {
                continue;
            }
            files.push(path);
        }
        Ok(Self {
            paths: files,
            truncated,
        })
    }

    fn matches(&self, query: &str, limit: Option<usize>) -> Self {
        let query = query.to_lowercase();
        let limit = limit.unwrap_or(if query.is_empty() {
            LOCAL_PATH_LIMIT
        } else {
            MATCH_LIMIT
        });
        let (paths, omitted) = if query.is_empty() {
            (
                self.paths.iter().take(limit).cloned().collect(),
                self.paths.len() > limit,
            )
        } else {
            let mut matches: Vec<_> = self
                .paths
                .iter()
                .filter_map(|path| {
                    let lower = path.to_lowercase();
                    let span = match_span(&lower, &query)?;
                    let name = lower.rsplit('/').next().expect("a path has a filename");
                    Some((
                        !Path::new(path).starts_with(scratch::DIRECTORY),
                        !name.contains(&query),
                        span,
                        path,
                    ))
                })
                .collect();
            let omitted = matches.len() > limit;
            if omitted {
                matches.select_nth_unstable(limit);
                matches.truncate(limit);
            }
            matches.sort_unstable();
            (
                matches
                    .into_iter()
                    .map(|(_, _, _, path)| path.clone())
                    .collect(),
                omitted,
            )
        };
        Self {
            paths,
            truncated: self.truncated || omitted,
        }
    }
}

fn match_span(path: &str, query: &str) -> Option<usize> {
    let mut positions = path.char_indices();
    let mut first = None;
    let mut last = 0;
    for ch in query.chars() {
        (last, _) = positions.find(|(_, candidate)| *candidate == ch)?;
        first.get_or_insert(last);
    }
    Some(last - first.unwrap_or(0))
}
