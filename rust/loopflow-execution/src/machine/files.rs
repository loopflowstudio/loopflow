use std::fs;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};

use anyhow::{ensure, Context, Result};
use base64::Engine as _;
use serde::{Deserialize, Serialize};

/// A file carried between Machines in checkout notes, provider history, or a Session capture.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MovedFile {
    pub path: String,
    /// Base64 of the file's bytes.
    pub content: String,
}

impl MovedFile {
    pub(crate) fn read(base: &Path, path: &Path) -> Result<Self> {
        let bytes = fs::read(path).with_context(|| format!("read {}", path.display()))?;
        let relative = path.strip_prefix(base)?;
        Ok(Self {
            path: relative
                .to_str()
                .with_context(|| format!("{} has a non-UTF-8 filename", path.display()))?
                .to_owned(),
            content: base64::engine::general_purpose::STANDARD.encode(bytes),
        })
    }

    pub(crate) fn relative(&self) -> Result<&Path> {
        let path = Path::new(&self.path);
        ensure!(
            !self.path.is_empty()
                && path
                    .components()
                    .all(|part| matches!(part, Component::Normal(_))),
            "moved file path {} leaves its directory",
            self.path
        );
        Ok(path)
    }

    pub(crate) fn bytes(&self) -> Result<Vec<u8>> {
        base64::engine::general_purpose::STANDARD
            .decode(&self.content)
            .with_context(|| format!("decode moved file {}", self.path))
    }

    pub(crate) fn write(&self, base: &Path) -> Result<()> {
        write_file(&base.join(self.relative()?), &self.bytes()?)
    }
}

pub(crate) fn write_file(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().context("moved file has no directory")?;
    fs::create_dir_all(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(bytes)?;
    file.persist(path)
        .with_context(|| format!("write {}", path.display()))?;
    Ok(())
}

/// Regular files relative to the root. Count directories and excluded entries
/// toward the limit. Open one directory at a time so a deep tree never forces
/// us to buffer an ancestor's remaining entries before checking the limit.
pub(crate) fn regular_files(
    root: &Path,
    entry_limit: usize,
    exclude: impl Fn(&Path) -> bool,
) -> io::Result<(Vec<PathBuf>, bool)> {
    let mut directories = vec![PathBuf::new()];
    let mut files = Vec::new();
    let mut visited = 0;
    let mut truncated = false;
    'scan: while let Some(directory) = directories.pop() {
        let absolute = root.join(&directory);
        if !directory.as_os_str().is_empty()
            && !existing(fs::symlink_metadata(&absolute))?.is_some_and(|meta| meta.is_dir())
        {
            continue;
        }
        let Some(entries) = existing(fs::read_dir(absolute))? else {
            continue;
        };
        for entry in entries {
            let Some(entry) = existing(entry)? else {
                continue;
            };
            if visited == entry_limit {
                truncated = true;
                break 'scan;
            }
            visited += 1;
            let path = directory.join(entry.file_name());
            if exclude(&path) {
                continue;
            }
            let Some(kind) = existing(entry.file_type())? else {
                continue;
            };
            if kind.is_dir() {
                directories.push(path);
            } else if kind.is_file() {
                files.push(path);
            }
        }
    }
    Ok((files, truncated))
}

fn existing<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}
