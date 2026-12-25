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
    let root = dir.ancestors().find(|dir| {
        let marker = dir.join(".git");
        marker.join("HEAD").is_file()
            || std::fs::read(&marker).is_ok_and(|bytes| bytes.starts_with(b"gitdir:"))
    })?;
    (!dir.starts_with(root.join(".git"))).then(|| root.to_path_buf())
}

/// Include the caller's resolved temp directory so served reads can observe it.
pub fn temporary_roots(resolved_temp: Option<PathBuf>) -> Vec<PathBuf> {
    let mut roots = vec![
        std::env::temp_dir(),
        PathBuf::from("/tmp"),
        PathBuf::from("/private/tmp"),
        PathBuf::from("/var/tmp"),
        PathBuf::from("/private/var/tmp"),
    ];
    roots.extend(resolved_temp);
    roots
}

pub fn is_temporary_path_with_roots(path: &Path, roots: &[PathBuf]) -> bool {
    if roots.iter().any(|root| path.starts_with(root)) {
        return true;
    }
    // macOS assigns a different TMPDIR to each account.
    ["/var/folders", "/private/var/folders"].iter().any(|base| {
        path.strip_prefix(base)
            .is_ok_and(|tail| tail.iter().nth(2).is_some_and(|name| name == "T"))
    })
}

pub fn is_temporary_path(path: &Path) -> bool {
    let roots = temporary_roots(std::env::temp_dir().canonicalize().ok());
    is_temporary_path_with_roots(path, &roots)
        || crate::copy::canonicalize_with_missing_tail(path)
            .is_ok_and(|resolved| is_temporary_path_with_roots(&resolved, &roots))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temporary_checkout_roots_match_components() {
        let roots = temporary_roots(None);
        for path in [
            "/tmp/r",
            "/private/tmp/r",
            "/var/tmp/r",
            "/private/var/tmp/r",
            "/var/folders/ab/other/T/r",
            "/private/var/folders/ab/other/T/r",
        ] {
            assert!(
                is_temporary_path_with_roots(Path::new(path), &roots),
                "{path}"
            );
        }
        for path in [
            "/tmp2/r",
            "/var/folders/ab/other/C/r",
            "/var/folders/ab/other/Temp/r",
        ] {
            assert!(
                !is_temporary_path_with_roots(Path::new(path), &roots),
                "{path}"
            );
        }
    }
}
