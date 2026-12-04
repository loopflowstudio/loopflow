//! Working notes in a checkout.
use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{ensure, Context};

use crate::error::GitError;
use crate::git::git_stdout;
use crate::machine::files::{write_file, MovedFile};

pub(crate) const DIRECTORY: &str = ".lf/scratch";
const IGNORE_FILE: &str = ".gitignore";
const ENTRY_LIMIT: usize = 2_000;

#[derive(Debug)]
pub struct ScratchDir {
    checkout: PathBuf,
}

impl ScratchDir {
    pub fn new(checkout: &Path) -> Self {
        Self {
            checkout: checkout.to_path_buf(),
        }
    }

    pub(crate) fn checked_path(&self) -> io::Result<PathBuf> {
        check_directories(&self.checkout, Path::new(DIRECTORY))?;
        Ok(self.path())
    }

    pub fn path(&self) -> PathBuf {
        self.checkout.join(DIRECTORY)
    }

    pub fn contains(&self, path: &Path) -> bool {
        path.starts_with(DIRECTORY)
    }

    pub(crate) fn marker(&self) -> PathBuf {
        Path::new(DIRECTORY).join(IGNORE_FILE)
    }

    pub fn plan(&self) -> PathBuf {
        Path::new(DIRECTORY).join("plan.md")
    }

    /// Create scratch and install its local Git ignore file.
    pub fn ensure(&self) -> io::Result<()> {
        let directory = self.checked_path()?;
        fs::create_dir_all(&directory)?;
        let marker = self.checkout.join(self.marker());
        let read = || match fs::symlink_metadata(&marker) {
            Ok(metadata) if metadata.is_file() => fs::read_to_string(&marker),
            Ok(_) => Err(not_regular(&marker, "a regular file")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
            Err(error) => Err(error),
        };
        let ignores_all = |text: &str| {
            text.lines()
                .rev()
                .find(|line| !line.is_empty() && !line.starts_with('#'))
                == Some("*")
        };
        if ignores_all(&read()?) {
            return Ok(());
        }

        let _lock = crate::config::files::lock(&marker).map_err(io::Error::other)?;
        let mut text = read()?;
        if ignores_all(&text) {
            return Ok(());
        }
        if self
            .tracked_paths()
            .map_err(io::Error::other)?
            .contains(Path::new(IGNORE_FILE))
        {
            return Ok(());
        }
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str("*\n");
        crate::config::files::atomic_write(&marker, &text).map_err(io::Error::other)
    }

    pub(crate) fn paths(&self) -> io::Result<(Vec<String>, bool)> {
        let (files, truncated) = self.files()?;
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

    fn files(&self) -> io::Result<(Vec<PathBuf>, bool)> {
        let root = self.checked_path()?;
        // Bound traversal as well as returned files. Never descend into symlinks.
        let mut pending = vec![root.clone()];
        let mut paths = Vec::new();
        let mut visited = 0;
        while let Some(directory) = pending.pop() {
            match fs::symlink_metadata(&directory) {
                Ok(metadata) if metadata.is_dir() => {}
                Ok(_) => continue,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            }
            let entries = match fs::read_dir(&directory) {
                Ok(entries) => entries,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            for entry in entries {
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                    Err(error) => return Err(error),
                };
                visited += 1;
                if visited > ENTRY_LIMIT {
                    paths.sort();
                    return Ok((paths, true));
                }
                let name = entry.file_name();
                if is_git_metadata(&name) || (directory == root && is_ignore_marker(&name)) {
                    continue;
                }
                let kind = match entry.file_type() {
                    Ok(kind) => kind,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                    Err(error) => return Err(error),
                };
                if kind.is_dir() {
                    pending.push(entry.path());
                } else if kind.is_file() {
                    let path = entry.path();
                    paths.push(
                        path.strip_prefix(&root)
                            .expect("file is under scratch")
                            .to_owned(),
                    );
                }
            }
        }
        paths.sort();
        Ok((paths, false))
    }

    fn tracked_paths(&self) -> Result<HashSet<PathBuf>, GitError> {
        let paths = git_stdout(&self.checkout, &["ls-files", "-z", "--", DIRECTORY])?;
        Ok(paths
            .split_terminator('\0')
            .filter_map(|path| Path::new(path).strip_prefix(DIRECTORY).ok())
            .map(Path::to_path_buf)
            .collect())
    }

    fn untracked_files(&self, tracked: &HashSet<PathBuf>) -> anyhow::Result<Vec<PathBuf>> {
        let (paths, truncated) = self.files()?;
        ensure!(
            !truncated,
            "{} has more than {ENTRY_LIMIT} scratch entries",
            self.path().display()
        );
        Ok(paths
            .into_iter()
            .filter(|path| !tracked.contains(path))
            .collect())
    }

    pub(crate) fn latest_edit(&self) -> Result<Option<SystemTime>, GitError> {
        let (paths, truncated) = self.files()?;
        if truncated {
            // An incomplete scan cannot establish that every note is old.
            return Ok(Some(SystemTime::now()));
        }
        if paths.is_empty() {
            return Ok(None);
        }
        let tracked = self.tracked_paths()?;
        let root = self.path();
        Ok(paths
            .into_iter()
            .filter(|path| !tracked.contains(path))
            .filter_map(|path| fs::symlink_metadata(root.join(path)).ok())
            .filter_map(|metadata| metadata.modified().ok())
            .max())
    }
}

fn is_git_metadata(name: &std::ffi::OsStr) -> bool {
    name.as_encoded_bytes().eq_ignore_ascii_case(b".git")
}

fn is_ignore_marker(name: &std::ffi::OsStr) -> bool {
    name.as_encoded_bytes()
        .eq_ignore_ascii_case(IGNORE_FILE.as_bytes())
}

fn not_regular(path: &Path, expected: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("{} must be {expected}", path.display()),
    )
}

fn check_directories(root: &Path, relative: &Path) -> io::Result<()> {
    let mut path = root.to_path_buf();
    for part in relative.components() {
        path.push(part);
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => return Err(not_regular(&path, "a directory")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => break,
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// Read the untracked regular files, with paths relative to scratch.
pub fn read_scratch(checkout: &Path) -> anyhow::Result<Vec<MovedFile>> {
    let scratch = ScratchDir::new(checkout);
    let root = scratch.path();
    scratch
        .untracked_files(&scratch.tracked_paths()?)?
        .into_iter()
        .map(|path| MovedFile::read(&root, &root.join(path)))
        .collect()
}

/// Replace the destination's untracked scratch with a complete snapshot.
pub(crate) fn write_scratch(checkout: &Path, files: &[MovedFile]) -> anyhow::Result<()> {
    let scratch = ScratchDir::new(checkout);
    let root = scratch.path();
    let tracked = scratch.tracked_paths()?;
    let mut incoming = HashSet::new();
    let mut writes = Vec::new();
    for file in files {
        let path = file.relative()?;
        ensure!(
            !path
                .components()
                .next()
                .is_some_and(|part| is_ignore_marker(part.as_os_str()))
                && !path
                    .components()
                    .any(|part| is_git_metadata(part.as_os_str())),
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
            incoming.insert(path),
            "duplicate moved scratch path {}",
            file.path
        );
        writes.push((path, file.bytes()?));
    }
    for (path, _) in &writes {
        ensure!(
            !path
                .ancestors()
                .skip(1)
                .any(|parent| incoming.contains(parent)),
            "moved scratch path {} has a file as parent",
            path.display()
        );
    }
    let existing = scratch.untracked_files(&tracked)?;
    scratch.ensure()?;
    for path in existing
        .iter()
        .map(PathBuf::as_path)
        .filter(|path| !incoming.contains(path))
    {
        fs::remove_file(root.join(path))?;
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

    for (path, bytes) in writes {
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

    use super::{read_scratch, write_scratch, ScratchDir};

    #[test]
    fn scratch_ignores_itself_without_hiding_repository_scratch() {
        let repo = TestRepo::new();
        let scratch = ScratchDir::new(repo.path());
        scratch.ensure().unwrap();
        scratch.ensure().unwrap();
        repo.create_file(".lf/scratch/plan.md", "# Plan");
        repo.create_file("scratch/catalog.md", "# Catalog");
        repo.create_file("nested/scratch/example.md", "# Example");
        repo.stage_all();

        assert_eq!(
            crate::git::git_stdout(repo.path(), &["diff", "--cached", "--name-only"]).unwrap(),
            "nested/scratch/example.md\nscratch/catalog.md\n"
        );
        assert_eq!(
            fs::read_to_string(scratch.path().join(".gitignore")).unwrap(),
            "*\n"
        );
    }

    #[test]
    fn scratch_keeps_existing_local_ignore_rules() {
        let repo = TestRepo::new();
        repo.create_file(".lf/scratch/.gitignore", "# local rules\n!keep.md");
        let scratch = ScratchDir::new(repo.path());
        scratch.ensure().unwrap();
        scratch.ensure().unwrap();
        repo.create_file(".lf/scratch/keep.md", "working notes");

        assert_eq!(
            fs::read_to_string(scratch.path().join(".gitignore")).unwrap(),
            "# local rules\n!keep.md\n*\n"
        );
        assert!(crate::git::is_clean(repo.path()).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn scratch_leaves_a_symlinked_directory_untouched() {
        let repo = TestRepo::new();
        let outside = tempfile::tempdir().unwrap();
        fs::create_dir_all(repo.path().join(".lf")).unwrap();
        std::os::unix::fs::symlink(outside.path(), repo.path().join(".lf/scratch")).unwrap();

        assert!(ScratchDir::new(repo.path()).ensure().is_err());
        assert!(read_scratch(repo.path()).is_err());
        assert!(!outside.path().join(".gitignore").exists());
    }

    #[test]
    fn scratch_leaves_a_tracked_ignore_file_untouched() {
        let repo = TestRepo::new();
        repo.create_file(".lf/scratch/.gitignore", "*.md\n");
        repo.stage_all();
        repo.commit("Track ignore rules");

        ScratchDir::new(repo.path()).ensure().unwrap();

        assert!(crate::git::is_clean(repo.path()).unwrap());
    }

    #[test]
    fn scratch_snapshot_replaces_untracked_notes_and_keeps_tracked_files() {
        let source = TestRepo::new();
        ScratchDir::new(source.path()).ensure().unwrap();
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
