use std::path::Path;

use serde::{Deserialize, Serialize};

use super::validate_workspace_relative_path;
use crate::ops::{OpsError, OpsResult};

const PAGE_SIZE: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceFileKind {
    File,
    Directory,
    Symlink,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WorkspaceFileEntry {
    pub path: String,
    pub kind: WorkspaceFileKind,
}

impl WorkspaceFileEntry {
    fn sort_key(&self) -> (bool, &str) {
        (self.kind != WorkspaceFileKind::Directory, &self.path)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WorkspaceDirectory {
    pub path: String,
    pub entries: Vec<WorkspaceFileEntry>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Cursor {
    directory: String,
    show_ignored: bool,
    last: WorkspaceFileEntry,
}

pub fn workspace_files(
    worktree: &Path,
    directory: &str,
    cursor: Option<&str>,
    show_ignored: bool,
) -> OpsResult<WorkspaceDirectory> {
    let directory = if directory == "." || directory.is_empty() {
        String::new()
    } else {
        validate_workspace_relative_path(directory)?
    };
    if Path::new(&directory)
        .components()
        .any(|part| part.as_os_str() == ".git")
    {
        return Err(OpsError::message(
            "Git metadata is not a Workspace directory",
        ));
    }
    let cursor: Option<Cursor> = cursor
        .map(|value| {
            let bytes =
                hex::decode(value).map_err(|_| OpsError::message("Invalid directory cursor"))?;
            serde_json::from_slice(&bytes)
                .map_err(|_| OpsError::message("Invalid directory cursor"))
        })
        .transpose()?;
    if cursor
        .as_ref()
        .is_some_and(|cursor| cursor.directory != directory || cursor.show_ignored != show_ignored)
    {
        return Err(OpsError::message(
            "Directory cursor belongs to another directory or ignored-file selection",
        ));
    }
    let root = worktree.canonicalize()?;
    let absolute = root.join(&directory).canonicalize()?;
    if !absolute.starts_with(&root) || !absolute.is_dir() {
        return Err(OpsError::message(
            "Directory must remain inside the Workspace",
        ));
    }
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(&absolute)? {
        let entry = entry?;
        if entry.file_name() == ".git" {
            continue;
        }
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| OpsError::message("Workspace directory contains a non-UTF-8 filename"))?;
        let kind = entry.file_type()?;
        let kind = if kind.is_symlink() {
            WorkspaceFileKind::Symlink
        } else if kind.is_dir() {
            WorkspaceFileKind::Directory
        } else if kind.is_file() {
            WorkspaceFileKind::File
        } else {
            continue;
        };
        let path = if directory.is_empty() {
            name
        } else {
            format!("{directory}/{name}")
        };
        entries.push(WorkspaceFileEntry { path, kind });
    }
    if !show_ignored && !entries.is_empty() {
        let ignored =
            crate::git::ignored_paths(&root, entries.iter().map(|entry| entry.path.as_str()))
                .map_err(OpsError::message)?;
        entries.retain(|entry| {
            !ignored.contains(&entry.path) || crate::git::scratch::overlaps(Path::new(&entry.path))
        });
    }
    entries.sort_by(|left, right| left.sort_key().cmp(&right.sort_key()));
    if let Some(cursor) = &cursor {
        entries.retain(|entry| entry.sort_key() > cursor.last.sort_key());
    }
    let has_more = entries.len() > PAGE_SIZE;
    entries.truncate(PAGE_SIZE);
    let next_cursor = if has_more {
        Some(hex::encode(
            serde_json::to_vec(&Cursor {
                directory: directory.clone(),
                show_ignored,
                last: entries.last().expect("full page has entries").clone(),
            })
            .map_err(OpsError::message)?,
        ))
    } else {
        None
    };
    Ok(WorkspaceDirectory {
        path: directory,
        entries,
        next_cursor,
    })
}

#[cfg(test)]
mod tests {
    use super::{workspace_files, WorkspaceFileKind};

    #[test]
    fn workspace_files_lists_scratch_notes_even_when_git_ignores_them() {
        let repo = loopflow_test_support::TestRepo::new();
        repo.create_file(".gitignore", ".lf/\n");
        repo.create_file(".lf/scratch/nested/notes.md", "notes\n");
        for (directory, path) in [
            ("", ".lf"),
            (".lf", ".lf/scratch"),
            (".lf/scratch/nested", ".lf/scratch/nested/notes.md"),
        ] {
            let snapshot = workspace_files(repo.path(), directory, None, false).unwrap();
            assert!(
                snapshot.entries.iter().any(|entry| entry.path == path),
                "missing {path} from {snapshot:?}"
            );
        }
    }

    #[test]
    fn workspace_files_pages_include_unchanged_untracked_and_bounded_links() {
        let repo = loopflow_test_support::TestRepo::new();
        let worktree = repo.path();
        std::fs::write(repo.path().join(".gitignore"), "ignored/\n").unwrap();
        for directory in ["nested", "ignored"] {
            std::fs::create_dir(repo.path().join(directory)).unwrap();
        }
        for index in 0..505 {
            std::fs::write(repo.path().join(format!("file-{index:03}")), "").unwrap();
        }
        std::os::unix::fs::symlink("nested", repo.path().join("link")).unwrap();
        let first = workspace_files(worktree, "", None, false).unwrap();
        assert_eq!(first.entries.len(), 500);
        assert_eq!(first.entries[0].path, "nested");
        assert!(!first
            .entries
            .iter()
            .any(|entry| entry.path == ".git" || entry.path == "ignored"));
        let second = workspace_files(worktree, "", first.next_cursor.as_deref(), false).unwrap();
        assert!(second.next_cursor.is_none());
        assert!(second
            .entries
            .iter()
            .any(|entry| entry.path == "link" && entry.kind == WorkspaceFileKind::Symlink));
        assert!(first
            .entries
            .iter()
            .all(|entry| !second.entries.contains(entry)));
        let visible = workspace_files(worktree, "", None, true).unwrap();
        assert!(visible.entries.iter().any(|entry| entry.path == "ignored"));
        assert!(workspace_files(worktree, "nested", first.next_cursor.as_deref(), false).is_err());
        assert!(workspace_files(worktree, "", first.next_cursor.as_deref(), true).is_err());
        assert!(workspace_files(worktree, ".git", None, true).is_err());
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), repo.path().join("outside")).unwrap();
        assert!(workspace_files(worktree, "outside", None, true).is_err());
    }
}
