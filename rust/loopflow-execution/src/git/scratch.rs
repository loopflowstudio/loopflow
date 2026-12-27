//! Working notes in a checkout.
mod backup;

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{ensure, Context};

use crate::error::GitError;
use crate::git::{run_git, successful_output};
use crate::machine::files::{
    publish_file, regular_files, relative_path, write_file, MovedFile, Publish,
};

pub(crate) use backup::{
    back_up, push_snapshot, reference, restore_if_empty, save_pruned, OriginBackup, Retirement,
};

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

/// Publish a new scratch file and return its path relative to the checkout.
pub(crate) fn save_new(checkout: &Path, path: &Path, bytes: &[u8]) -> anyhow::Result<PathBuf> {
    let path = Path::new(DIRECTORY).join(relative_path(path)?);
    checked_path(checkout)?;
    exclude(checkout)?;
    publish_file(&fs::File::open(checkout)?, &path, bytes, Publish::Create)?;
    Ok(path)
}

pub(crate) fn is_compiled_page(path: &Path) -> bool {
    path.file_name()
        .and_then(OsStr::to_str)
        .is_some_and(|name| {
            let name = name.to_ascii_lowercase();
            name.ends_with(".html") && !name.ends_with(".page.html")
        })
}

pub(crate) const PAGE_BYTES: u64 = 8 << 20;

pub(crate) fn read_compiled_page(
    root: &fs::File,
    path: &Path,
    remaining: u64,
) -> anyhow::Result<(String, SystemTime)> {
    use crate::machine::files;
    use std::io::Read;

    relative_path(path)?;
    ensure!(
        path.starts_with(DIRECTORY) && is_compiled_page(path),
        "expected a compiled scratch page"
    );
    let (parent, name) = files::parent_directory(root, path)?;
    let file = files::open_file(&parent, &name)?;
    let meta = file.metadata()?;
    ensure!(meta.is_file(), "expected a regular file");
    let limit = PAGE_BYTES.min(remaining);
    ensure!(
        meta.len() <= limit,
        "page exceeds {limit} byte budget ({} bytes)",
        meta.len()
    );
    let mut html = String::new();
    file.take(limit + 1).read_to_string(&mut html)?;
    ensure!(html.len() as u64 <= limit, "page grew beyond limit");
    Ok((html, meta.modified()?))
}

pub(crate) fn compiled_pages(root: &Path) -> io::Result<Vec<(String, i64)>> {
    let (files, _) = relative_files(root)?;
    let mut pages = Vec::new();
    for file in files.into_iter().filter(|file| is_compiled_page(file)) {
        let path = Path::new(DIRECTORY).join(file);
        match fs::symlink_metadata(root.join(&path)) {
            Ok(meta) if meta.is_file() => {
                pages.push((path.to_string_lossy().into_owned(), meta.mtime()))
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(pages)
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
    listed_paths(checkout, "--cached")
}

fn listed_paths(checkout: &Path, kind: &str) -> Result<HashSet<PathBuf>, GitError> {
    let args = ["ls-files", "-z", kind, "--", DIRECTORY];
    let paths = successful_output(&args, run_git(checkout, &args)?)?;
    Ok(paths
        .split(|byte| *byte == 0)
        .filter_map(|path| {
            Path::new(OsStr::from_bytes(path))
                .strip_prefix(DIRECTORY)
                .ok()
        })
        .map(Path::to_path_buf)
        .collect())
}

fn untracked_files(checkout: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let (paths, truncated) = relative_files(checkout)?;
    ensure!(
        !truncated,
        "{} has more than {ENTRY_LIMIT} scratch entries",
        checkout.join(DIRECTORY).display()
    );
    if paths.is_empty() {
        return Ok(paths);
    }
    // Let Git resolve index membership using this checkout's filename rules.
    // --others without --exclude-standard includes the ignored scratch files.
    let root = checkout.join(DIRECTORY);
    let mut notes: Vec<_> = listed_paths(checkout, "--others")?
        .into_iter()
        .filter(|path| !reserved(path))
        .filter(|path| fs::symlink_metadata(root.join(path)).is_ok_and(|entry| entry.is_file()))
        .collect();
    notes.sort();
    Ok(notes)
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

pub(crate) fn check_directories(root: &Path, relative: &Path) -> io::Result<()> {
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
    untracked_files(checkout)?
        .into_iter()
        .map(|path| MovedFile::read(&root, &root.join(path)))
        .collect()
}

/// Replace the destination's untracked scratch with a complete snapshot.
pub(crate) fn write_scratch(checkout: &Path, files: &[MovedFile]) -> anyhow::Result<()> {
    let tracked = tracked_paths(checkout)?;
    let incoming = snapshot_paths(
        &tracked,
        files.iter().map(|file| (Path::new(&file.path), file)),
    )?
    .into_iter()
    .map(|(path, file)| Ok((path, file.bytes()?)))
    .collect::<anyhow::Result<BTreeMap<_, _>>>()?;
    let existing = untracked_files(checkout)?;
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
        let target = snapshot_target(&root, path)?;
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

fn snapshot_paths<'a, T>(
    tracked: &HashSet<PathBuf>,
    files: impl Iterator<Item = (&'a Path, T)>,
) -> anyhow::Result<BTreeMap<&'a Path, T>> {
    let mut incoming = BTreeMap::new();
    for (path, file) in files {
        let path = relative_path(path)?;
        ensure!(
            !reserved(path),
            "scratch path {} names reserved metadata",
            path.display()
        );
        if tracked
            .iter()
            .any(|entry| entry.starts_with(path) || path.starts_with(entry))
        {
            continue;
        }
        ensure!(
            incoming.insert(path, file).is_none(),
            "duplicate scratch path {}",
            path.display()
        );
    }
    for path in incoming.keys() {
        ensure!(
            !path
                .ancestors()
                .skip(1)
                .any(|parent| incoming.contains_key(parent)),
            "scratch path {} has a file as parent",
            path.display()
        );
    }
    Ok(incoming)
}

fn snapshot_target(root: &Path, path: &Path) -> anyhow::Result<PathBuf> {
    check_directories(root, path.parent().context("scratch file has no parent")?)?;
    Ok(root.join(path))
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
