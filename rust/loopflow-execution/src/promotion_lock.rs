//! Installation lock serializing `lf` promotion.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use fs2::FileExt;

#[derive(Debug)]
pub struct PromotionLock {
    _file: File,
}

pub fn acquire_exclusive() -> io::Result<PromotionLock> {
    let file = open_lock(&lock_path())?;
    FileExt::lock_exclusive(&file)?;
    Ok(PromotionLock { _file: file })
}

/// A live provider replacement can wait for its next input during promotion.
pub(crate) fn try_acquire_shared() -> io::Result<PromotionLock> {
    let file = open_lock(&lock_path())?;
    FileExt::try_lock_shared(&file)?;
    Ok(PromotionLock { _file: file })
}

fn lock_path() -> PathBuf {
    crate::installation::account_home()
        .expect("resolve OS account home directory for promotion lock")
        .join(".lf/promotion.lock")
}

pub fn require_exclusive_holder() -> io::Result<()> {
    let path = lock_path();
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?;
    match FileExt::try_lock_shared(&file) {
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(()),
        Ok(()) => {
            FileExt::unlock(&file)?;
            Err(io::Error::other(
                "receipt-scoped candidate operation requires an exclusive promotion coordinator",
            ))
        }
        Err(error) => Err(error),
    }
}

fn open_lock(path: &Path) -> io::Result<File> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
}
