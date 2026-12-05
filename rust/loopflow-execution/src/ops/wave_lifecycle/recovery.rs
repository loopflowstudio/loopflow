//! Serialize Wave lifecycle operations against the same main checkout.
use std::fs::{File, OpenOptions};
use std::path::Path;

use crate::ops::OpsResult;
use crate::store::Store;
use crate::work::wave::lifecycle::Operation;

use super::lifecycle_error;

pub fn save(operation: &Operation, store: &Store) -> OpsResult<()> {
    store
        .sqlite
        .save_wave_operation(operation)
        .map_err(lifecycle_error)
}

pub(crate) async fn lock_async(main: &Path) -> OpsResult<File> {
    let main = main.to_owned();
    crate::journal::request::spawn_blocking(move || lock(&main))
        .await
        .map_err(lifecycle_error)?
}

pub fn lock(main: &Path) -> OpsResult<File> {
    let git = crate::git::git_stdout(main, &["rev-parse", "--absolute-git-dir"])
        .map_err(lifecycle_error)?;
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(Path::new(git.trim()).join("lf-wave-lifecycle.lock"))?;
    fs2::FileExt::lock_exclusive(&file)?;
    Ok(file)
}
