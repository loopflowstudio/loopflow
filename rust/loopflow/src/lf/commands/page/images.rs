//! Resolve capture URLs relative to the document and pin the bytes all hosts may display.
use std::collections::{btree_map::Entry, BTreeMap};
use std::fs::OpenOptions;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use anyhow::{ensure, Context, Result};
use loopflow_execution::{git::scratch, ops::task::MAX_BINARY_DATA_BYTES};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::html::{escape_html, tags, Source};

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct StampedImage {
    src: String,
    pub(crate) path: PathBuf,
    pub(crate) sha256: String,
    width: u32,
    height: u32,
    mime: String,
}

pub(super) fn expand(
    root: &Path,
    directory: &Path,
    source: &Source,
) -> Result<(Source, Vec<StampedImage>)> {
    let mut images = BTreeMap::new();
    let mut output = Source::default();
    let mut cursor = 0;
    for tag in tags(source).filter(|tag| !tag.closing) {
        let site = tag.site;
        // A picture source could silently replace the capture under its marks.
        if site.name.eq_ignore_ascii_case("source") || site.name.eq_ignore_ascii_case("img") {
            ensure!(
                tag.attribute("srcset").is_none(),
                "{site} needs a single image source, without srcset"
            );
        }
        if !site.name.eq_ignore_ascii_case("img") {
            continue;
        }
        let attrs = tag.attrs();
        let src = attrs
            .get("src")
            .filter(|s| !s.trim().is_empty())
            .with_context(|| format!("{site} missing src"))?;
        if src
            .get(..5)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("data:"))
        {
            continue;
        }
        let image = match images.entry(src.clone()) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let path = resolve(directory, src)
                    .with_context(|| format!("{site} invalid relative image URL {src:?}"))?;
                entry.insert(
                    StampedImage::read(root, src, &path)
                        .with_context(|| format!("{site} cannot embed {src:?}"))?,
                )
            }
        };

        // Defer src until the runtime selects loopback, file or WebKit. Otherwise
        // local WebKit can paint unverified file bytes before the bridge replies.
        let insert = tag.start + 1 + tag.site.name.len();
        output.append(source, cursor..insert);
        output.whole(&Source::component(
            &format!(
                r#" width="{}" height="{}" data-lf-src="{}""#,
                image.width,
                image.height,
                escape_html(src)
            ),
            site.line,
        ));
        cursor = insert;
        let mut remove = ["src", "width", "height", "data-lf-src"]
            .into_iter()
            .filter_map(|name| tag.attribute(name).map(|(range, _)| range))
            .collect::<Vec<_>>();
        remove.sort_by_key(|range| range.start);
        for range in remove {
            output.append(source, cursor..range.start);
            cursor = range.end;
        }
    }
    output.append(source, cursor..source.text.len());
    Ok((output, images.into_values().collect()))
}

fn resolve(directory: &Path, src: &str) -> Result<PathBuf> {
    ensure!(
        src == src.trim()
            && !src.starts_with('/')
            && !src.contains('\\')
            && Url::parse(src).is_err(),
        "expected a relative capture path"
    );
    let base = Url::from_directory_path(directory)
        .map_err(|_| anyhow::anyhow!("invalid page directory"))?;
    base.join(src)?
        .to_file_path()
        .map_err(|_| anyhow::anyhow!("expected a local file"))
}

impl StampedImage {
    pub(crate) fn verified_mime(&self, root: &Path) -> Option<String> {
        let image = Self::read(root, &self.src, &root.join(&self.path)).ok()?;
        (self.path == image.path && self.sha256 == image.sha256 && self.mime == image.mime)
            .then_some(image.mime)
    }

    fn read(root: &Path, src: &str, path: &Path) -> Result<Self> {
        let absolute = path.canonicalize()?;
        ensure!(
            absolute.starts_with(root.join(scratch::DIRECTORY)),
            "image must be inside .lf/scratch/"
        );
        let path = absolute.strip_prefix(root)?.to_owned();
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(absolute)?;
        let metadata = file.metadata()?;
        ensure!(
            metadata.is_file() && metadata.len() <= MAX_BINARY_DATA_BYTES as u64,
            "expected a regular file up to 16 MiB"
        );
        let mut bytes = Vec::new();
        file.take(MAX_BINARY_DATA_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= MAX_BINARY_DATA_BYTES, "image exceeds 16 MiB");
        let (mime, width, height) = dimensions(&bytes)
            .filter(|(_, w, h)| *w > 0 && *h > 0)
            .context("expected a PNG or JPEG image")?;
        Ok(Self {
            src: src.to_owned(),
            path,
            sha256: hex::encode(Sha256::digest(&bytes)),
            width,
            height,
            mime: mime.into(),
        })
    }
}

// Only read dimensions. Pixel decoding belongs to the renderer.
fn dimensions(bytes: &[u8]) -> Option<(&'static str, u32, u32)> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR")
        && bytes.ends_with(b"\0\0\0\0IEND\xaeB`\x82")
    {
        let width = u32::from_be_bytes(bytes.get(16..20)?.try_into().ok()?);
        let height = u32::from_be_bytes(bytes.get(20..24)?.try_into().ok()?);
        return Some(("image/png", width, height));
    }

    let mut rest = bytes
        .strip_prefix(&[0xff, 0xd8])?
        .strip_suffix(&[0xff, 0xd9])?;
    let mut frame = None;
    while let Some(segment) = rest.strip_prefix(&[0xff]) {
        let (&marker, payload) = segment.split_first()?;
        if marker == 0xff {
            rest = payload;
            continue;
        }
        let len = u16::from_be_bytes(payload.get(..2)?.try_into().ok()?) as usize;
        let data = payload.get(2..len)?;
        match marker {
            0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => {
                let height = u16::from_be_bytes(data.get(1..3)?.try_into().ok()?);
                let width = u16::from_be_bytes(data.get(3..5)?.try_into().ok()?);
                frame = Some(("image/jpeg", width.into(), height.into()));
            }
            0xda => return frame,
            _ => {}
        }
        rest = &payload[len..];
    }
    None
}
