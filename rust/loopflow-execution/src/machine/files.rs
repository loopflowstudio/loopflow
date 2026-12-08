use std::ffi::{CStr, CString};
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::fd::{AsRawFd, FromRawFd};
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
    let mut directory = root.try_clone()?;
    let mut components = relative.components().peekable();
    while let Some(Component::Normal(name)) = components.next() {
        let name = CString::new(name.as_encoded_bytes())?;
        if components.peek().is_none() {
            return Ok((directory, name));
        }
        directory = open_at(&directory, &name, libc::O_DIRECTORY)?;
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "Expected a checkout-relative file",
    ))
}

pub(crate) fn open_file(parent: &File, name: &CStr) -> io::Result<File> {
    open_at(parent, name, libc::O_NONBLOCK)
}

fn open_at(parent: &File, name: &CStr, flags: libc::c_int) -> io::Result<File> {
    // SAFETY: parent and name are live, and openat returns a fresh owned descriptor.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | flags,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the successful openat returned a fresh descriptor owned by this File.
    Ok(unsafe { File::from_raw_fd(fd) })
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

/// Create directories and publish a new file without following symlinks or
/// replacing an existing file. Keep each directory pinned through the write.
pub(crate) fn create_file(root: &Path, relative: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut directory = File::open(root)?;
    let mut components = relative.components().peekable();
    while let Some(Component::Normal(name)) = components.next() {
        let name = CString::new(name.as_encoded_bytes())?;
        if components.peek().is_none() {
            return publish_file(&directory, &name, bytes);
        }
        directory = match open_at(&directory, &name, libc::O_DIRECTORY) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                // SAFETY: the descriptor and the relative name are live.
                if unsafe { libc::mkdirat(directory.as_raw_fd(), name.as_ptr(), 0o755) } < 0 {
                    let error = io::Error::last_os_error();
                    if error.kind() != io::ErrorKind::AlreadyExists {
                        return Err(error);
                    }
                }
                open_at(&directory, &name, libc::O_DIRECTORY)?
            }
            result => result?,
        };
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "Expected a checkout-relative file",
    ))
}

fn publish_file(parent: &File, name: &CStr, bytes: &[u8]) -> io::Result<()> {
    let temporary = CString::new(format!(".{}", uuid::Uuid::new_v4().simple()))?;
    let directory = parent.as_raw_fd();
    // SAFETY: the descriptor and name are live. The open returns a fresh descriptor.
    let fd = unsafe {
        libc::openat(
            directory,
            temporary.as_ptr(),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_CLOEXEC,
            0o600,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the successful openat returned a fresh descriptor owned by this File.
    let mut file = unsafe { File::from_raw_fd(fd) };
    let result = file.write_all(bytes).and_then(|()| {
        // SAFETY: the descriptor and names are live. linkat publishes only to a vacant name.
        if unsafe { libc::linkat(directory, temporary.as_ptr(), directory, name.as_ptr(), 0) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    });
    // SAFETY: the descriptor and name remain live, even on write or publication failure.
    if unsafe { libc::unlinkat(directory, temporary.as_ptr(), 0) } < 0 {
        tracing::warn!(error = %io::Error::last_os_error(), "could not remove staged file");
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
