//! Retain Review HTML with verified captures inlined and the original page mtime.
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use anyhow::{ensure, Result};
use base64::prelude::*;
use loopflow_model::id::WorkId;

use crate::git::scratch::{self, images::StampedImage};
use crate::machine::files;

const WORK_BYTES: u64 = 64 << 20;

pub(super) fn work_dir(home: &Path, id: &str) -> Result<PathBuf> {
    ensure!(
        !id.is_empty()
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')),
        "invalid Work ID"
    );
    let relative = Path::new("review").join(id);
    scratch::check_directories(home, &relative)?;
    Ok(home.join(relative))
}

pub(super) fn retain_from_checkout(id: &WorkId, checkout: &Path) {
    if let Err(error) = retain(&crate::store::lf_home_dir(), id.as_str(), checkout) {
        tracing::warn!(%id, %error, "could not retain Review pages");
    }
}

fn retain(home: &Path, id: &str, checkout: &Path) -> Result<()> {
    let pages = scratch::review_page_paths(checkout)?;
    if pages.is_empty() {
        return Ok(());
    }
    let source = files::open_directory(checkout)?;
    let root = work_dir(home, id)?;
    std::fs::create_dir_all(&root)?;
    // Merge and pruning can overlap. Include earlier pages absent from this checkout.
    let destination = files::open_directory(&root)?;
    destination.lock()?;
    let (existing, truncated) = scratch::paths(&root)?;
    ensure!(!truncated, "retained page index exceeds scratch scan limit");
    let mut total = 0;
    for path in existing {
        total += root.join(path).symlink_metadata()?.len();
    }
    for path in pages {
        let copy = || -> Result<u64> {
            let previous = match root.join(&path).symlink_metadata() {
                Ok(meta) if meta.is_file() => meta.len(),
                Ok(_) => anyhow::bail!("expected a regular destination"),
                Err(error) if error.kind() == io::ErrorKind::NotFound => 0,
                Err(error) => return Err(error.into()),
            };
            let other = total.saturating_sub(previous);
            let limit = scratch::PAGE_BYTES.min(WORK_BYTES.saturating_sub(other));
            let (mut html, modified) = scratch::read_review_page(&source, &path, limit)?;
            inline_captures(&source, id, &path, &mut html, limit);
            files::publish_file(
                &destination,
                &path,
                html.as_bytes(),
                files::Publish::Replace(modified),
            )?;
            Ok(other + html.len() as u64)
        };
        match copy() {
            Ok(size) => total = size,
            Err(error) => {
                tracing::warn!(%id, path = %path.display(), %error, "could not retain Review page")
            }
        }
    }
    crate::observe::invalidate_scratch_pages(&root);
    Ok(())
}

#[derive(serde::Deserialize)]
struct Stamp {
    images: Vec<serde_json::Value>,
}

fn inline_captures(source: &File, id: &str, page: &Path, html: &mut String, limit: u64) {
    const START: &str = r#"<script type="application/json" id="lf-page">"#;
    let Some((body, tail)) = html.rsplit_once(START) else {
        return;
    };
    let Some((json, _)) = tail.split_once("</script>") else {
        return;
    };
    let stamp = match serde_json::from_str::<Stamp>(json) {
        Ok(stamp) if stamp.images.is_empty() => return,
        Ok(stamp) => stamp,
        Err(error) => {
            tracing::warn!(%id, path = %page.display(), %error, "invalid Review image stamp");
            return;
        }
    };

    // Count repeated uses once, then allocate the budget in stamp order.
    static ATTRS: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r#" width="[0-9]+" height="[0-9]+" data-lf-src="[^"]*""#)
            .expect("image attributes")
    });
    let mut counts = HashMap::new();
    for m in ATTRS.find_iter(body) {
        *counts.entry(m.as_str()).or_insert(0usize) += 1;
    }
    let mut size = html.len();
    let mut replacements = HashMap::new();
    for entry in stamp.images {
        let image = match serde_json::from_value::<StampedImage>(entry) {
            Ok(image) => image,
            Err(error) => {
                tracing::warn!(%id, path = %page.display(), %error, "invalid capture stamp");
                continue;
            }
        };
        let attrs = image.attributes();
        let Some(count) = counts.remove(attrs.as_str()) else {
            continue;
        };
        let available = attrs.len() + (limit as usize - size) / count;
        match inline_attributes(source, &image, available) {
            Ok(inline) => {
                size = size - attrs.len() * count + inline.len() * count;
                replacements.insert(attrs, inline);
            }
            Err(error) => {
                tracing::warn!(%id, path = %page.display(), capture = %image.path.display(), %error, "could not inline capture")
            }
        }
    }
    if replacements.is_empty() {
        return;
    }
    let mut output = String::with_capacity(size);
    let mut cursor = 0;
    for m in ATTRS.find_iter(body) {
        if let Some(inline) = replacements.get(m.as_str()) {
            output.push_str(&html[cursor..m.start()]);
            output.push_str(inline);
            cursor = m.end();
        }
    }
    output.push_str(&html[cursor..]);
    *html = output;
}

fn inline_attributes(source: &File, image: &StampedImage, available: usize) -> Result<String> {
    let path = files::relative_path(&image.path)?;
    ensure!(
        path.starts_with(scratch::DIRECTORY),
        "capture outside scratch"
    );
    let (file, meta) = scratch::open_file(source, path)?;
    let mut inline = format!(
        r#"{} src="data:{};base64,"#,
        image.dimension_attributes(),
        image.mime
    );
    let len = meta.len();
    ensure!(
        len <= available as u64 && inline.len() + (len as usize).div_ceil(3) * 4 + 1 <= available,
        "capture exceeds remaining page budget"
    );
    let mut bytes = Vec::new();
    file.take(len + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 == len && image.matches(&bytes),
        "capture does not match stamp"
    );
    BASE64_STANDARD.encode_string(bytes, &mut inline);
    inline.push('"');
    Ok(inline)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self, File};
    use std::os::unix::fs::symlink;

    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";

    fn compiled(images: &[StampedImage]) -> String {
        let mut body = String::new();
        for image in images {
            body.push_str(&format!("<img{}>", image.attributes()));
        }
        let stamp = serde_json::json!({"images": images});
        format!(r#"{body}<script type="application/json" id="lf-page">{stamp}</script>"#)
    }

    #[test]
    fn only_verified_scratch_captures_survive_checkout_removal() {
        let home = tempfile::tempdir().unwrap();
        let checkout = tempfile::tempdir().unwrap();
        let dir = checkout.path().join(scratch::DIRECTORY);
        let shots = dir.join("screenshots");
        fs::create_dir_all(&shots).unwrap();
        let png = BASE64_STANDARD.decode(PNG).unwrap();
        fs::write(shots.join("a&b.png"), &png).unwrap();
        fs::write(checkout.path().join("outside.png"), &png).unwrap();
        symlink(shots.join("a&b.png"), dir.join("link.png")).unwrap();
        symlink(&shots, dir.join("linked")).unwrap();
        let mut changed = png.clone();
        changed[40] ^= 1;
        fs::write(dir.join("changed.png"), changed).unwrap();
        fs::write(dir.join("bad.png"), b"wrong magic").unwrap();
        let mut images = [
            "bad.png",
            "changed.png",
            "missing.png",
            "link.png",
            "linked/a&b.png",
            "../../outside.png",
            "outside.png",
            "screenshots/a&b.png",
        ]
        .map(|src| {
            let path = if src == "outside.png" {
                PathBuf::from(src)
            } else {
                Path::new(scratch::DIRECTORY).join(src)
            };
            StampedImage::from_bytes(src, path, &png).unwrap()
        });
        use sha2::{Digest, Sha256};
        images[0].sha256 = hex::encode(Sha256::digest(b"wrong magic"));
        let html = compiled(&images).replace(r#""images":["#, r#""images":[{}, "#);
        let page = dir.join("qa.html");
        fs::write(&page, &html).unwrap();
        let modified = page.metadata().unwrap().modified().unwrap();
        retain(home.path(), "work", checkout.path()).unwrap();
        drop(checkout);
        let expected = html.replace(
            r#"data-lf-src="screenshots/a&amp;b.png""#,
            &format!(r#"src="data:image/png;base64,{PNG}""#),
        );
        assert_ne!(html, expected);
        let root = File::open(work_dir(home.path(), "work").unwrap()).unwrap();
        assert_eq!(
            scratch::read_review_page(&root, Path::new(".lf/scratch/qa.html"), scratch::PAGE_BYTES)
                .unwrap(),
            (expected, modified)
        );
    }

    #[test]
    fn repeated_captures_must_fit_together_and_leave_room_for_a_smaller_sibling() {
        let checkout = tempfile::tempdir().unwrap();
        let dir = checkout.path().join(scratch::DIRECTORY);
        fs::create_dir_all(&dir).unwrap();
        let png = BASE64_STANDARD.decode(PNG).unwrap();
        let jpeg = b"\xff\xd8\xff\xc0\x00\x07\x08\x00\x01\x00\x01\xff\xda\x00\x02\xff\xd9";
        let images = [("a.png", png.as_slice()), ("b.jpg", jpeg.as_slice())].map(|(src, bytes)| {
            fs::write(dir.join(src), bytes).unwrap();
            StampedImage::from_bytes(src, Path::new(scratch::DIRECTORY).join(src), bytes).unwrap()
        });
        let html = format!("<img{}>{}", images[0].attributes(), compiled(&images));
        for limit in [scratch::PAGE_BYTES, 1024] {
            let home = tempfile::tempdir().unwrap();
            let retained = work_dir(home.path(), "work")
                .unwrap()
                .join(scratch::DIRECTORY);
            fs::create_dir_all(&retained).unwrap();
            if limit < scratch::PAGE_BYTES {
                for n in 0..8 {
                    File::create(retained.join(format!("{n}.html")))
                        .unwrap()
                        .set_len(if n == 0 {
                            scratch::PAGE_BYTES - limit
                        } else {
                            scratch::PAGE_BYTES
                        })
                        .unwrap();
                }
            }
            let input = format!("{html}{}", " ".repeat(limit as usize - 120 - html.len()));
            fs::write(dir.join("qa.html"), &input).unwrap();
            retain(home.path(), "work", checkout.path()).unwrap();
            let output = fs::read_to_string(retained.join("qa.html")).unwrap();
            assert_eq!(output.matches("data-lf-src=").count(), 2);
            assert!(output.contains(&format!(
                "src=\"data:image/jpeg;base64,{}\"",
                BASE64_STANDARD.encode(jpeg)
            )));
            assert!(output.len() <= limit as usize);
        }
    }

    #[test]
    fn review_evidence_survives_checkout_removal_and_refreshes_atomically() {
        let home = tempfile::tempdir().unwrap();
        let checkout = tempfile::tempdir().unwrap();
        let path = ".lf/scratch/demo/qa.html";
        let page = checkout.path().join(path);
        fs::create_dir_all(page.parent().unwrap()).unwrap();
        fs::write(&page, "first").unwrap();
        fs::write(page.with_extension("page.html"), "source").unwrap();
        symlink(&page, page.with_file_name("alias.html")).unwrap();
        File::create(page.with_file_name("large.html"))
            .unwrap()
            .set_len(scratch::PAGE_BYTES + 1)
            .unwrap();
        let refresh = || retain(home.path(), "work-1", checkout.path()).unwrap();
        refresh();
        let root = work_dir(home.path(), "work-1").unwrap();
        let first = File::open(root.join(path)).unwrap();
        let html = "<img src=\"data:image/png;base64,AAAA\">";
        fs::write(&page, html).unwrap();
        let modified = page.metadata().unwrap().modified().unwrap();
        refresh();
        refresh();
        drop(checkout);
        assert_eq!(io::read_to_string(first).unwrap(), "first");
        assert_eq!(
            scratch::paths(&root).unwrap(),
            (vec![path.to_owned()], false)
        );
        assert_eq!(
            scratch::read_review_page(
                &File::open(root).unwrap(),
                Path::new(path),
                scratch::PAGE_BYTES
            )
            .unwrap(),
            (html.to_owned(), modified)
        );
    }

    #[test]
    fn review_evidence_counts_earlier_pages_against_the_work_limit() {
        let home = tempfile::tempdir().unwrap();
        let checkout = tempfile::tempdir().unwrap();
        let root = work_dir(home.path(), "work").unwrap();
        let retained = root.join(scratch::DIRECTORY);
        let source = checkout.path().join(scratch::DIRECTORY);
        fs::create_dir_all(&retained).unwrap();
        fs::create_dir_all(&source).unwrap();
        for index in 0..8 {
            File::create(retained.join(format!("{index}.html")))
                .unwrap()
                .set_len(scratch::PAGE_BYTES)
                .unwrap();
        }
        fs::write(source.join("new.html"), "over budget").unwrap();
        retain(home.path(), "work", checkout.path()).unwrap();
        assert!(!retained.join("new.html").exists());
        fs::write(source.join("0.html"), "replacement").unwrap();
        retain(home.path(), "work", checkout.path()).unwrap();
        assert_eq!(
            fs::read_to_string(retained.join("new.html")).unwrap(),
            "over budget"
        );
    }

    #[test]
    fn review_evidence_rejects_escapes_and_links() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path();
        let scratch = root.join(scratch::DIRECTORY);
        fs::create_dir_all(&scratch).unwrap();
        fs::write(root.join("outside.html"), "private").unwrap();
        symlink(root, scratch.join("link")).unwrap();
        symlink(root.join("outside.html"), scratch.join("alias.html")).unwrap();
        symlink(root, root.join("review")).unwrap();
        assert!(work_dir(root, "work").is_err());
        for id in ["", "../bad", "bad/child", "a.b"] {
            assert!(work_dir(&scratch, id).is_err());
        }
        for path in [
            "outside.html",
            ".lf/scratch/../../outside.html",
            ".lf/scratch/link/outside.html",
            ".lf/scratch/alias.html",
        ] {
            assert!(scratch::read_review_page(
                &File::open(root).unwrap(),
                Path::new(path),
                scratch::PAGE_BYTES
            )
            .is_err());
        }
    }
}
