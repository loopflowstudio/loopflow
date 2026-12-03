use std::fs;
use std::io::Write;
use std::path::{Component, Path};

use anyhow::{ensure, Context, Result};
use base64::Engine as _;
use serde::{Deserialize, Serialize};

/// A checkout note or transcript file sent to another Machine.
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
