use std::ffi::{CStr, CString};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};

use anyhow::{ensure, Context, Result};
use base64::Engine as _;
use rustix::fs::{linkat, mkdirat, openat, unlinkat, AtFlags, Mode, OFlags};
use rustix::io::Errno;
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
        relative_path(Path::new(&self.path))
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

pub(crate) fn relative_path(path: &Path) -> Result<&Path> {
    ensure!(
        !path
            .as_os_str()
            .as_encoded_bytes()
            .split(|byte| *byte == b'/')
            .any(|part| matches!(part, b"" | b"." | b".."))
            && path
                .components()
                .all(|part| matches!(part, Component::Normal(_))),
        "file path {} leaves its directory",
        path.display()
    );
    Ok(path)
}

/// Pin each directory before opening the next component. Retargeting a symlink
/// during a search or save cannot redirect the open outside the checkout.
pub(crate) fn parent_directory(root: &File, relative: &Path) -> io::Result<(File, CString)> {
    walk_parent(root.try_clone()?, relative, false)
}

fn walk_parent(mut directory: File, relative: &Path, create: bool) -> io::Result<(File, CString)> {
    let flags = OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut components = relative.components().peekable();
    while let Some(Component::Normal(name)) = components.next() {
        let name = CString::new(name.as_encoded_bytes())?;
        if components.peek().is_none() {
            return Ok((directory, name));
        }
        let child = match openat(&directory, &name, flags, Mode::empty()) {
            Err(Errno::NOENT) if create => {
                match mkdirat(&directory, &name, Mode::from_raw_mode(0o755)) {
                    Ok(()) | Err(Errno::EXIST) => {}
                    Err(error) => return Err(error.into()),
                }
                openat(&directory, &name, flags, Mode::empty())?
            }
            result => result?,
        };
        directory = child.into();
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "Expected a checkout-relative file",
    ))
}

pub(crate) fn open_file(parent: &File, name: &CStr) -> io::Result<File> {
    let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    Ok(openat(parent, name, flags, Mode::empty())?.into())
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

pub(crate) fn open_directory(path: &Path) -> io::Result<File> {
    let flags = OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    Ok(rustix::fs::open(path, flags, Mode::empty())?.into())
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum Publish {
    Create,
    Replace(std::time::SystemTime),
}

/// Pin each parent through publication so a symlink swap cannot redirect the write.
pub(crate) fn publish_file(
    root: &File,
    relative: &Path,
    bytes: &[u8],
    mode: Publish,
) -> io::Result<()> {
    let (parent, name) = walk_parent(root.try_clone()?, relative, true)?;
    let temporary = format!(".{}", uuid::Uuid::new_v4().simple());
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC;
    let private = Mode::from_raw_mode(0o600);
    let mut file = File::from(openat(&parent, &temporary, flags, private)?);
    let result = file.write_all(bytes).and_then(|()| {
        if let Publish::Replace(timestamp) = mode {
            file.set_modified(timestamp)?;
            rustix::fs::renameat(&parent, &temporary, &parent, &name)?;
        } else {
            linkat(&parent, &temporary, &parent, &name, AtFlags::empty())?;
        }
        Ok(())
    });
    if result.is_ok() && matches!(mode, Publish::Replace(_)) {
        return result;
    }
    if let Err(error) = unlinkat(&parent, &temporary, AtFlags::empty()) {
        tracing::warn!(%error, "could not remove staged file");
    }
    result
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
    while let Some(directory) = directories.pop() {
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
                return Ok((files, true));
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
    Ok((files, false))
}

fn existing<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}
