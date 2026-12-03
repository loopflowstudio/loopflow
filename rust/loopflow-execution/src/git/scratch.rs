//! Working notes in a checkout and cleanup for branches that committed them.
use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use anyhow::{ensure, Context};
use std::process::Command;

use crate::error::GitError;
use crate::git::{ensure_scratch_excluded, git_stdout, git_stdout_inheriting, merge_base};
use crate::machine::files::MovedFile;

pub fn base(repo: &Path) -> Result<String, GitError> {
    let target = crate::git::integration_base(repo)?;
    merge_base(repo, "HEAD", &target)
}

/// Renames retain existing content; .gitkeep is never a disposable note.
pub fn added(repo: &Path, base: &str, tree: &str) -> Result<Vec<String>, GitError> {
    let paths = git_stdout(
        repo,
        &[
            "diff",
            "--name-only",
            "--diff-filter=A",
            "--find-renames",
            "-z",
            base,
            tree,
        ],
    )?;
    Ok(paths
        .split('\0')
        // Detect renames across the whole tree before selecting scratch paths.
        .filter(|path| path.starts_with("scratch/") && *path != "scratch/.gitkeep")
        .map(str::to_owned)
        .collect())
}

pub(crate) fn untrack(
    repo: &Path,
    paths: &[&str],
    inherit: &impl Fn(&mut Command),
) -> Result<(), GitError> {
    ensure_scratch_excluded(repo)?;
    let mut args = vec!["--literal-pathspecs", "rm", "--cached", "-f", "--"];
    args.extend_from_slice(paths);
    git_stdout_inheriting(repo, &args, inherit)?;
    Ok(())
}

pub(crate) fn paths(root: &Path) -> std::io::Result<(Vec<String>, bool)> {
    // Bound traversal as well as returned files. Never descend into symlinks.
    let mut pending = vec![root.join("scratch")];
    let mut paths = Vec::new();
    let mut visited = 0;
    while let Some(directory) = pending.pop() {
        match fs::symlink_metadata(&directory) {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => continue,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        }
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            visited += 1;
            if visited > 2_000 {
                paths.sort();
                return Ok((paths, true));
            }
            if entry.file_name() == ".git" {
                continue;
            }
            let kind = match entry.file_type() {
                Ok(kind) => kind,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            if kind.is_dir() {
                pending.push(entry.path());
            } else if kind.is_file() {
                paths.push(
                    entry
                        .path()
                        .strip_prefix(root)
                        .expect("scratch is under worktree")
                        .to_string_lossy()
                        .into_owned(),
                );
            }
        }
    }
    paths.sort();
    Ok((paths, false))
}

/// Clean outside untracked scratch, including in checkouts opened by older lf.
pub(crate) fn source_is_clean(repo: &Path) -> Result<bool, GitError> {
    let status = git_stdout(
        repo,
        &[
            "status",
            "--porcelain",
            "-z",
            "--untracked-files=normal",
            "--no-renames",
        ],
    )?;
    Ok(status
        .split_terminator('\0')
        .all(|entry| entry.starts_with("?? scratch/")))
}

fn tracked_paths(repo: &Path) -> Result<HashSet<PathBuf>, GitError> {
    let paths = git_stdout(repo, &["ls-files", "-z", "--", "scratch"])?;
    Ok(paths.split_terminator('\0').map(PathBuf::from).collect())
}

fn untracked_paths(repo: &Path, tracked: &HashSet<PathBuf>) -> anyhow::Result<Vec<String>> {
    let (paths, truncated) = paths(repo)?;
    ensure!(
        !truncated,
        "{} has more than 2,000 scratch entries",
        repo.display()
    );
    Ok(paths
        .into_iter()
        .filter(|path| !tracked.contains(Path::new(path)))
        .collect())
}

/// Read the untracked regular files, including those Git ignores.
pub fn read_notes(repo: &Path) -> anyhow::Result<Vec<MovedFile>> {
    let tracked = tracked_paths(repo)?;
    untracked_paths(repo, &tracked)?
        .iter()
        .map(|path| MovedFile::read(repo, &repo.join(path)))
        .collect()
}

/// Replace the destination's untracked notes with a complete snapshot.
pub(crate) fn write_notes(repo: &Path, files: &[MovedFile]) -> anyhow::Result<()> {
    let tracked = tracked_paths(repo)?;
    let mut incoming = HashSet::new();
    let mut writes = Vec::new();
    for file in files {
        let path = file.relative()?;
        ensure!(
            path.starts_with("scratch")
                && path != Path::new("scratch")
                && !path
                    .components()
                    .any(|part| part == Component::Normal(".git".as_ref())),
            "moved note {} is outside scratch",
            file.path
        );
        if tracked
            .iter()
            .any(|entry| entry.starts_with(path) || path.starts_with(entry))
        {
            continue;
        }
        ensure!(incoming.insert(path), "duplicate moved note {}", file.path);
        writes.push((path, file.bytes()?));
    }
    let existing = untracked_paths(repo, &tracked)?;
    ensure_scratch_excluded(repo)?;
    for path in existing
        .iter()
        .map(Path::new)
        .filter(|path| !incoming.contains(path))
    {
        fs::remove_file(repo.join(path))?;
        for parent in path
            .ancestors()
            .skip(1)
            .take_while(|path| *path != Path::new("scratch"))
        {
            if fs::remove_dir(repo.join(parent)).is_err() {
                break;
            }
        }
    }

    for (path, bytes) in writes {
        let target = repo.join(path);
        let mut parents: Vec<_> = path
            .ancestors()
            .skip(1)
            .filter(|path| !path.as_os_str().is_empty())
            .collect();
        while let Some(parent) = parents.pop() {
            let parent = repo.join(parent);
            match fs::symlink_metadata(&parent) {
                Ok(metadata) => ensure!(
                    metadata.is_dir(),
                    "{} is not a note directory",
                    parent.display()
                ),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    fs::create_dir(&parent)?
                }
                Err(error) => return Err(error.into()),
            }
        }
        if let Ok(metadata) = fs::symlink_metadata(&target) {
            ensure!(
                metadata.is_file(),
                "{} is not a note file",
                target.display()
            );
        }
        let mut file =
            tempfile::NamedTempFile::new_in(target.parent().context("note has no parent")?)?;
        file.write_all(&bytes)?;
        file.persist(&target)
            .with_context(|| format!("write {}", target.display()))?;
    }
    Ok(())
}

pub(crate) fn latest_note(repo: &Path) -> Result<Option<std::time::SystemTime>, GitError> {
    let (paths, truncated) = paths(repo)?;
    if truncated {
        // An incomplete scan cannot establish that every note is old.
        return Ok(Some(std::time::SystemTime::now()));
    }
    if paths.is_empty() {
        return Ok(None);
    }
    let tracked = tracked_paths(repo)?;
    Ok(paths
        .iter()
        .map(Path::new)
        .filter(|path| !tracked.contains(*path))
        .filter_map(|path| fs::symlink_metadata(repo.join(path)).ok())
        .filter_map(|metadata| metadata.modified().ok())
        .max())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use loopflow_test_support::TestRepo;

    use super::{read_notes, write_notes};

    #[test]
    fn checkout_notes_do_not_replace_paths_tracked_at_the_destination() {
        let source = TestRepo::new();
        source.create_file("scratch/tracked.md", "a private note");
        source.create_file(
            "scratch/shared/nested.md",
            "a note under a path tracked as a file",
        );
        source.create_file("scratch/keep.md", "a transferable note");
        let target = TestRepo::new();
        target.create_file("scratch/tracked.md", "tracked");
        target.create_file("scratch/shared", "tracked file");
        target.stage_all();
        target.commit("Track repository files under scratch");
        target.create_file("scratch/old.md", "removed at source");

        write_notes(target.path(), &read_notes(source.path()).unwrap()).unwrap();

        assert_eq!(
            fs::read(target.path().join("scratch/tracked.md")).unwrap(),
            b"tracked"
        );
        assert_eq!(
            fs::read(target.path().join("scratch/shared")).unwrap(),
            b"tracked file"
        );
        assert_eq!(
            fs::read(target.path().join("scratch/keep.md")).unwrap(),
            b"a transferable note"
        );
        assert!(!target.path().join("scratch/old.md").exists());
        assert!(crate::git::is_clean(target.path()).unwrap());
    }
}
