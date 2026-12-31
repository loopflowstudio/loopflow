//! Resolve capture URLs relative to the document and pin the bytes all hosts may display.
use std::collections::{btree_map::Entry, BTreeMap};
use std::path::{Path, PathBuf};

use anyhow::{ensure, Context, Result};
use loopflow_execution::git::scratch::images::StampedImage;
use loopflow_execution::{git::scratch, ops::workspace::files::MAX_BINARY_DATA_BYTES};
use reqwest::Url;

use super::html::{tags, unescape_html_attr, Source};
use super::read_page_file;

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
        let is_image = site.name.eq_ignore_ascii_case("img");
        if !is_image && !site.name.eq_ignore_ascii_case("source") {
            continue;
        }
        let mut src = None;
        let mut remove = Vec::new();
        for (name, value, range) in tag.attributes() {
            match name.to_ascii_lowercase().as_str() {
                "srcset" => anyhow::bail!("{site} needs a single image source, without srcset"),
                "src" => {
                    src.get_or_insert_with(|| unescape_html_attr(value));
                    remove.push(range);
                }
                "width" | "height" | "data-lf-src" => remove.push(range),
                _ => {}
            }
        }
        if !is_image {
            continue;
        }
        let src = src
            .as_ref()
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
                    read(root, src, &path)
                        .with_context(|| format!("{site} cannot embed {src:?}"))?,
                )
            }
        };

        // Defer src until the runtime selects loopback, file or WebKit. Otherwise
        // local WebKit can paint unverified file bytes before the bridge replies.
        let insert = tag.start + 1 + tag.site.name.len();
        output.append(source, cursor..insert);
        output.whole(&Source::component(&image.attributes(), site.line));
        cursor = insert;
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

pub(crate) fn verified_mime(stamp: &StampedImage, root: &Path) -> Option<String> {
    let image = read(root, &stamp.src, &root.join(&stamp.path)).ok()?;
    (stamp.path == image.path && stamp.sha256 == image.sha256 && stamp.mime == image.mime)
        .then_some(image.mime)
}

fn read(root: &Path, src: &str, path: &Path) -> Result<StampedImage> {
    let absolute = path.canonicalize()?;
    ensure!(
        absolute.starts_with(root.join(scratch::DIRECTORY)),
        "image must be inside .lf/scratch/"
    );
    let path = absolute.strip_prefix(root)?.to_owned();
    let bytes = read_page_file(&absolute, MAX_BINARY_DATA_BYTES)?;
    StampedImage::from_bytes(src, path, &bytes)
}
