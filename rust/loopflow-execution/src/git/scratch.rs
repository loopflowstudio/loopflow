//! Working notes in a checkout.
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{ensure, Context};

use crate::error::GitError;
use crate::git::git_stdout;
use crate::machine::files::{regular_files, write_file, MovedFile};

pub const DIRECTORY: &str = ".lf/scratch";
const ENTRY_LIMIT: usize = 2_000;

/// A change here can affect the notes, including replacement of a parent directory.
pub(crate) fn overlaps(path: &Path) -> bool {
    path.starts_with(DIRECTORY) || Path::new(DIRECTORY).starts_with(path)
}

pub(crate) fn checked_path(checkout: &Path) -> io::Result<PathBuf> {
    check_directories(checkout, Path::new(DIRECTORY))?;
    Ok(checkout.join(DIRECTORY))
}

/// Install the clone-wide rule without touching the worktree.
pub fn exclude(checkout: &Path) -> io::Result<()> {
    super::exclude(checkout, &format!("/{DIRECTORY}/"))
}

/// Prepare the directory for a note writer.
pub fn ensure(checkout: &Path) -> io::Result<PathBuf> {
    let directory = checked_path(checkout)?;
    exclude(checkout)?;
    fs::create_dir_all(&directory)?;
    Ok(directory)
}

pub(crate) fn paths(checkout: &Path) -> io::Result<(Vec<String>, bool)> {
    let (files, truncated) = relative_files(checkout)?;
    let paths = files
        .into_iter()
        .map(|path| {
            Path::new(DIRECTORY)
                .join(path)
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    Ok((paths, truncated))
}

fn relative_files(checkout: &Path) -> io::Result<(Vec<PathBuf>, bool)> {
    let (mut paths, truncated) = regular_files(&checked_path(checkout)?, ENTRY_LIMIT, reserved)?;
    paths.sort();
    Ok((paths, truncated))
}

fn tracked_paths(checkout: &Path) -> Result<HashSet<PathBuf>, GitError> {
    let paths = git_stdout(checkout, &["ls-files", "-z", "--", DIRECTORY])?;
    Ok(paths
        .split_terminator('\0')
        .filter_map(|path| Path::new(path).strip_prefix(DIRECTORY).ok())
        .map(Path::to_path_buf)
        .collect())
}

fn untracked_files(checkout: &Path, tracked: &HashSet<PathBuf>) -> anyhow::Result<Vec<PathBuf>> {
    let (paths, truncated) = relative_files(checkout)?;
    ensure!(
        !truncated,
        "{} has more than {ENTRY_LIMIT} scratch entries",
        checkout.join(DIRECTORY).display()
    );
    Ok(paths
        .into_iter()
        .filter(|path| !tracked.contains(path))
        .collect())
}

pub(crate) fn latest_edit(checkout: &Path) -> Result<Option<SystemTime>, GitError> {
    let (paths, truncated) = relative_files(checkout)?;
    if truncated {
        // An incomplete scan cannot establish that every note is old.
        return Ok(Some(SystemTime::now()));
    }
    if paths.is_empty() {
        return Ok(None);
    }
    let tracked = tracked_paths(checkout)?;
    let root = checkout.join(DIRECTORY);
    Ok(paths
        .into_iter()
        .filter(|path| !tracked.contains(path))
        .filter_map(|path| fs::symlink_metadata(root.join(path)).ok())
        .filter_map(|metadata| metadata.modified().ok())
        .max())
}

fn reserved(path: &Path) -> bool {
    path.components().any(|part| {
        part.as_os_str()
            .as_encoded_bytes()
            .eq_ignore_ascii_case(b".git")
    })
}

fn check_directories(root: &Path, relative: &Path) -> io::Result<()> {
    let mut path = root.to_path_buf();
    for part in relative.components() {
        path.push(part);
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("{} must be a directory", path.display()),
                ))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => break,
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// Read the untracked regular files, with paths relative to scratch.
pub fn read_scratch(checkout: &Path) -> anyhow::Result<Vec<MovedFile>> {
    let root = checkout.join(DIRECTORY);
    untracked_files(checkout, &tracked_paths(checkout)?)?
        .into_iter()
        .map(|path| MovedFile::read(&root, &root.join(path)))
        .collect()
}

/// Replace the destination's untracked scratch with a complete snapshot.
pub(crate) fn write_scratch(checkout: &Path, files: &[MovedFile]) -> anyhow::Result<()> {
    let tracked = tracked_paths(checkout)?;
    let mut incoming = BTreeMap::new();
    for file in files {
        let path = file.relative()?;
        ensure!(
            !reserved(path),
            "moved scratch path {} names reserved metadata",
            file.path
        );
        if tracked
            .iter()
            .any(|entry| entry.starts_with(path) || path.starts_with(entry))
        {
            continue;
        }
        ensure!(
            incoming.insert(path, file.bytes()?).is_none(),
            "duplicate moved scratch path {}",
            file.path
        );
    }
    for path in incoming.keys() {
        ensure!(
            !path
                .ancestors()
                .skip(1)
                .any(|parent| incoming.contains_key(parent)),
            "moved scratch path {} has a file as parent",
            path.display()
        );
    }
    let existing = untracked_files(checkout, &tracked)?;
    let root = ensure(checkout)?;
    for path in existing {
        if incoming.contains_key(path.as_path()) {
            continue;
        }
        fs::remove_file(root.join(&path))?;
        for parent in path
            .ancestors()
            .skip(1)
            .filter(|path| !path.as_os_str().is_empty())
        {
            if fs::remove_dir(root.join(parent)).is_err() {
                break;
            }
        }
    }

    for (path, bytes) in incoming {
        let parent = path.parent().context("scratch file has no parent")?;
        check_directories(&root, parent)?;
        let target = root.join(path);
        if let Ok(metadata) = fs::symlink_metadata(&target) {
            ensure!(
                metadata.is_file(),
                "scratch path {} is not a file",
                target.display()
            );
        }
        write_file(&target, &bytes)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use loopflow_test_support::TestRepo;

    use super::{ensure, read_scratch, write_scratch};

    #[test]
    fn scratch_exclusion_applies_to_plain_git_worktrees_and_keeps_project_scratch() {
        let repo = TestRepo::new();
        let worktrees = tempfile::tempdir().unwrap();
        let linked = worktrees.path().join("linked");
        let git = crate::git::git_stdout;
        git(
            repo.path(),
            &["worktree", "add", "--detach", linked.to_str().unwrap()],
        )
        .unwrap();
        let exclude = repo.path().join(".git/info/exclude");
        fs::write(&exclude, b"# Local rules\n/local-output/").unwrap();
        ensure(repo.path()).unwrap();
        ensure(repo.path()).unwrap();
        repo.create_file(".lf/scratch/plan.md", "# Plan");
        repo.create_file("scratch/catalog.md", "# Catalog");
        repo.create_file("nested/scratch/example.md", "# Example");
        let scratch = linked.join(super::DIRECTORY);
        fs::create_dir_all(&scratch).unwrap();
        fs::write(scratch.join("plan.md"), "# Linked plan").unwrap();
        git(&linked, &["add", "-A"]).unwrap();
        repo.stage_all();

        assert_eq!(
            git(repo.path(), &["diff", "--cached", "--name-only"]).unwrap(),
            "nested/scratch/example.md\nscratch/catalog.md\n"
        );
        assert!(crate::git::is_clean(&linked).unwrap());
        assert_eq!(
            fs::read_to_string(exclude).unwrap(),
            "# Local rules\n/local-output/\n/.lf/scratch/\n"
        );
        assert!(!scratch.join(".gitignore").exists());
    }

    #[cfg(unix)]
    #[test]
    fn scratch_leaves_a_symlinked_directory_untouched() {
        let repo = TestRepo::new();
        let outside = tempfile::tempdir().unwrap();
        fs::create_dir_all(repo.path().join(".lf")).unwrap();
        std::os::unix::fs::symlink(outside.path(), repo.path().join(".lf/scratch")).unwrap();

        assert!(ensure(repo.path()).is_err());
        assert!(read_scratch(repo.path()).is_err());
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_truncated_scan_never_sends_an_empty_snapshot() {
        let repo = TestRepo::new();
        let directory = ensure(repo.path()).unwrap();
        for index in 0..=super::ENTRY_LIMIT {
            fs::create_dir(directory.join(index.to_string())).unwrap();
        }
        assert_eq!(super::paths(repo.path()).unwrap(), (Vec::new(), true));
        assert!(read_scratch(repo.path()).is_err());
        assert!(super::latest_edit(repo.path()).unwrap().is_some());
    }

    #[test]
    fn conflicting_snapshot_paths_leave_the_existing_notes_in_place() {
        let repo = TestRepo::new();
        let directory = ensure(repo.path()).unwrap();
        repo.create_file(".lf/scratch/plan.md", "current plan");
        let note = |path: &str| crate::machine::files::MovedFile {
            path: path.into(),
            content: String::new(),
        };
        for conflict in ["review", "review/page.html"] {
            assert!(write_scratch(repo.path(), &[note("review"), note(conflict)]).is_err());
            assert_eq!(
                fs::read_to_string(directory.join("plan.md")).unwrap(),
                "current plan"
            );
            assert!(!directory.join("review").exists());
        }
    }

    #[test]
    fn scratch_snapshot_replaces_untracked_notes_and_keeps_tracked_files() {
        let source = TestRepo::new();
        ensure(source.path()).unwrap();
        source.create_file(".lf/scratch/tracked.md", "a private note");
        source.create_file(
            ".lf/scratch/shared/nested.md",
            "a note under a path tracked as a file",
        );
        source.create_file(".lf/scratch/keep.md", "a transferable note");
        let target = TestRepo::new();
        target.create_file(".lf/scratch/tracked.md", "tracked");
        target.create_file(".lf/scratch/shared", "tracked file");
        target.stage_all();
        target.commit("Track repository files under scratch");
        target.create_file(".lf/scratch/old.md", "removed at source");

        let snapshot = read_scratch(source.path()).unwrap();
        assert_eq!(
            snapshot
                .iter()
                .map(|file| file.path.as_str())
                .collect::<Vec<_>>(),
            ["keep.md", "shared/nested.md", "tracked.md"]
        );
        write_scratch(target.path(), &snapshot).unwrap();

        assert_eq!(
            fs::read(target.path().join(".lf/scratch/tracked.md")).unwrap(),
            b"tracked"
        );
        assert_eq!(
            fs::read(target.path().join(".lf/scratch/shared")).unwrap(),
            b"tracked file"
        );
        assert_eq!(
            fs::read(target.path().join(".lf/scratch/keep.md")).unwrap(),
            b"a transferable note"
        );
        assert!(!target.path().join(".lf/scratch/old.md").exists());
        assert!(crate::git::is_clean(target.path()).unwrap());
    }
}
