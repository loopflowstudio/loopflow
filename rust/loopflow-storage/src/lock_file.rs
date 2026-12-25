//! Advisory lock files that stay safe under concurrent unlinking.
//!
//! Taking a lock always verifies that the locked descriptor still refers to the
//! path's current inode (`fstat` == `stat(path)`), retrying if a pruner unlinked
//! the file while we waited. Removing a lock file always holds the exclusive
//! lock on that verified inode across `remove_file`, so waiters can never split
//! onto two different inodes.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

use fs2::FileExt;

fn open_lock(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
}

#[cfg(unix)]
fn same_inode(file: &File, path: &Path) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let fd_meta = file.metadata()?;
    let path_meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    Ok(fd_meta.dev() == path_meta.dev() && fd_meta.ino() == path_meta.ino())
}

#[cfg(not(unix))]
fn same_inode(_file: &File, path: &Path) -> io::Result<bool> {
    Ok(path.exists())
}

fn lock_verified(
    path: &Path,
    mut acquire: impl FnMut(&File) -> io::Result<bool>,
) -> io::Result<File> {
    loop {
        let file = open_lock(path)?;
        if acquire(&file)? && same_inode(&file, path)? {
            return Ok(file);
        }
    }
}

/// Acquire an exclusive lock on `path`, verifying the locked inode still lives at `path`.
pub fn lock_exclusive_verified(path: &Path) -> io::Result<File> {
    lock_verified(path, |file| {
        file.lock_exclusive()?;
        Ok(true)
    })
}

/// Try to acquire an exclusive lock without waiting, verifying the inode still lives at `path`.
pub fn try_lock_exclusive_verified(path: &Path) -> io::Result<Option<File>> {
    loop {
        let file = open_lock(path)?;
        match file.try_lock_exclusive() {
            Ok(()) => {
                if same_inode(&file, path)? {
                    return Ok(Some(file));
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(None),
            Err(error) => return Err(error),
        }
    }
}

/// Acquire an exclusive or shared lock on `path` up to `timeout`, verifying the inode.
pub fn lock_with_timeout_verified(
    path: &Path,
    exclusive: bool,
    timeout: Duration,
    poll: Duration,
) -> io::Result<File> {
    let deadline = Instant::now() + timeout;
    lock_verified(path, |file| {
        let locked = if exclusive {
            file.try_lock_exclusive()
        } else {
            FileExt::try_lock_shared(file)
        };
        match locked {
            Ok(()) => Ok(true),
            Err(error)
                if error.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                std::thread::sleep(poll);
                Ok(false)
            }
            Err(error) => Err(error),
        }
    })
}

/// Remove `path` only while holding its exclusive lock on the current inode.
/// Returns `Ok(true)` if removed (or removable in a dry run), `Ok(false)` if missing, busy, or already replaced.
pub fn try_remove_if_unlocked(path: &Path, dry_run: bool) -> io::Result<bool> {
    let file = match OpenOptions::new().read(true).write(true).open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    match file.try_lock_exclusive() {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(false),
        Err(error) => return Err(error),
    }
    if !same_inode(&file, path)? {
        return Ok(false);
    }
    if dry_run {
        return Ok(true);
    }
    match std::fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::{lock_exclusive_verified, try_remove_if_unlocked};

    #[test]
    fn remove_skips_held_lock_and_removes_released_lock() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("owner.lock");
        let held = lock_exclusive_verified(&path).unwrap();
        assert!(!try_remove_if_unlocked(&path, false).unwrap());
        assert!(path.exists());
        drop(held);
        assert!(try_remove_if_unlocked(&path, false).unwrap());
        assert!(!path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn reopens_a_replaced_lock_file_before_returning() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("race.lock");

        let mut replace = true;
        let acquired = super::lock_verified(&path, |file| {
            // Replace the path after the waiter opens it and before it acquires the lock.
            if replace {
                assert!(try_remove_if_unlocked(&path, false)?);
                drop(super::open_lock(&path)?);
                replace = false;
            }
            fs2::FileExt::try_lock_exclusive(file)?;
            Ok(true)
        })
        .unwrap();
        assert!(super::same_inode(&acquired, &path).unwrap());
        assert!(super::try_lock_exclusive_verified(&path).unwrap().is_none());
    }
}
