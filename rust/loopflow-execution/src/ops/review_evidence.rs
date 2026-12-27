//! A compiled page contains its images. Keep its original bytes and compilation time.
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{ensure, Result};
use loopflow_model::durable::TaskId;
use rustix::fs::{open, Mode, OFlags};

use crate::git::scratch;
use crate::machine::files;

pub(crate) const PAGE_BYTES: u64 = 8 << 20;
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

pub(crate) fn read_page(root: &File, path: &Path, remaining: u64) -> Result<(String, SystemTime)> {
    files::relative_path(path)?;
    ensure!(
        path.starts_with(scratch::DIRECTORY) && scratch::is_compiled_page(path),
        "expected a compiled scratch page"
    );
    let (parent, name) = files::parent_directory(root, path)?;
    let file = files::open_file(&parent, &name)?;
    let meta = file.metadata()?;
    ensure!(meta.is_file(), "expected a regular file");
    ensure!(
        meta.len() <= PAGE_BYTES,
        "page exceeds limit ({} bytes)",
        meta.len()
    );
    ensure!(meta.len() <= remaining, "Work exceeds retained page limit");
    let mut html = String::new();
    file.take(PAGE_BYTES.min(remaining) + 1)
        .read_to_string(&mut html)?;
    ensure!(
        html.len() as u64 <= PAGE_BYTES.min(remaining),
        "page grew beyond limit"
    );
    Ok((html, meta.modified()?))
}

pub(super) fn retain_from_checkout(id: &TaskId, checkout: &Path) {
    if let Err(error) = retain(&crate::store::lf_home_dir(), id.as_str(), checkout) {
        tracing::warn!(%id, %error, "could not retain Review pages");
    }
}

fn retain(home: &Path, id: &str, checkout: &Path) -> Result<()> {
    let pages = scratch::compiled_pages(checkout)?;
    if pages.is_empty() {
        return Ok(());
    }
    let flags = OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let source = File::from(open(checkout, flags, Mode::empty())?);
    let root = work_dir(home, id)?;
    std::fs::create_dir_all(&root)?;
    // Merge and pruning can overlap. Include earlier pages absent from this checkout.
    let destination = File::from(open(&root, flags, Mode::empty())?);
    destination.lock()?;
    let (existing, truncated) = scratch::paths(&root)?;
    ensure!(!truncated, "retained page index exceeds scratch scan limit");
    let mut total = 0;
    for path in existing {
        total += root.join(path).symlink_metadata()?.len();
    }
    for (path, _) in pages {
        let copy = || -> Result<u64> {
            let previous = match root.join(&path).symlink_metadata() {
                Ok(meta) if meta.is_file() => meta.len(),
                Ok(_) => anyhow::bail!("expected a regular destination"),
                Err(error) if error.kind() == io::ErrorKind::NotFound => 0,
                Err(error) => return Err(error.into()),
            };
            let other = total.saturating_sub(previous);
            let (html, modified) =
                read_page(&source, Path::new(&path), WORK_BYTES.saturating_sub(other))?;
            files::publish_file(
                &destination,
                Path::new(&path),
                html.as_bytes(),
                Some(modified),
            )?;
            Ok(other + html.len() as u64)
        };
        match copy() {
            Ok(size) => total = size,
            Err(error) => tracing::warn!(%id, %path, %error, "could not retain Review page"),
        }
    }
    crate::observe::invalidate_scratch_pages(&root);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;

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
            .set_len(PAGE_BYTES + 1)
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
            read_page(&File::open(root).unwrap(), Path::new(path), PAGE_BYTES).unwrap(),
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
                .set_len(PAGE_BYTES)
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
            assert!(read_page(&File::open(root).unwrap(), Path::new(path), PAGE_BYTES).is_err());
        }
    }
}
