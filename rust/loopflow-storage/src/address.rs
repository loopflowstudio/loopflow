use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::{Path, PathBuf};

/// The Machine-local identity of a repository checkout.
///
/// Linked worktrees collapse to their main checkout and symlink spellings
/// collapse to one absolute path. Provider repository identity remains
/// the provider repository ID; this type owns local Wave addressing.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(transparent)]
pub struct CanonicalRepo(PathBuf);

#[derive(Debug, thiserror::Error)]
#[error("cannot canonicalize repository {path}: {message}")]
pub struct CanonicalRepoError {
    pub path: PathBuf,
    pub message: String,
}

impl CanonicalRepo {
    /// Construct an address the caller has already canonicalized.
    pub fn from_canonical_path(path: PathBuf) -> Self {
        Self(path)
    }

    pub fn as_path(&self) -> &Path {
        &self.0
    }
}

impl fmt::Display for CanonicalRepo {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.display().fmt(formatter)
    }
}

/// The Git worktree holding `dir`: its nearest ancestor, `dir` included, with
/// a Git directory or a `.git` file naming one (a linked worktree or
/// submodule). `None` when no ancestor is one, or `dir` is inside `.git`.
/// Walks `dir` as spelled; canonicalize first for the resolved root.
pub fn worktree_root(dir: &Path) -> Option<PathBuf> {
    worktree_root_with(dir, |marker| {
        marker.join("HEAD").is_file()
            || std::fs::read(marker).is_ok_and(|bytes| bytes.starts_with(b"gitdir:"))
    })
}

/// Served reads supply an observed check for each candidate Git marker.
pub fn worktree_root_with(dir: &Path, is_git: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let root = dir.ancestors().find(|dir| is_git(&dir.join(".git")))?;
    (!dir.starts_with(root.join(".git"))).then(|| root.to_path_buf())
}

#[derive(Debug)]
pub struct TemporaryRoots {
    temp: PathBuf,
    resolved: Option<PathBuf>,
}

impl TemporaryRoots {
    /// Served reads supply their observed canonicalization.
    pub fn new(resolve: impl FnOnce(&Path) -> Option<PathBuf>) -> Self {
        let temp = std::env::temp_dir();
        let resolved = resolve(&temp);
        Self { temp, resolved }
    }

    pub fn contains(&self, path: &Path) -> bool {
        if path.starts_with(&self.temp)
            || self
                .resolved
                .as_ref()
                .is_some_and(|root| path.starts_with(root))
        {
            return true;
        }
        // macOS assigns a different TMPDIR to each account.
        ["/tmp", "/private/tmp", "/var/tmp", "/private/var/tmp"]
            .iter()
            .any(|root| path.starts_with(root))
            || ["/var/folders", "/private/var/folders"].iter().any(|base| {
                path.strip_prefix(base)
                    .is_ok_and(|tail| tail.iter().nth(2).is_some_and(|name| name == "T"))
            })
    }

    pub(crate) fn contains_resolving_links(&self, path: &Path) -> bool {
        self.contains(path)
            || crate::copy::canonicalize_with_missing_tail(path)
                .is_ok_and(|resolved| self.contains(&resolved))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temporary_checkout_roots_match_components() {
        let roots = TemporaryRoots::new(|_| Some("/custom/temp".into()));
        for path in [
            "/custom/temp/r",
            "/tmp/r",
            "/private/tmp/r",
            "/var/tmp/r",
            "/private/var/tmp/r",
            "/var/folders/ab/other/T/r",
            "/private/var/folders/ab/other/T/r",
        ] {
            assert!(roots.contains(Path::new(path)), "{path}");
        }
        for path in [
            "/tmp2/r",
            "/var/folders/ab/other/C/r",
            "/var/folders/ab/other/Temp/r",
        ] {
            assert!(!roots.contains(Path::new(path)), "{path}");
        }
    }
}
