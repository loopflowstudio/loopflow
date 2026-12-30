use std::{io, path::Path};

use anyhow::Result;
use base64::Engine as _;
use loopflow_model::contract::{ImageBase64, SessionImageSaved};
use loopflow_model::id::LfSessionId;
use loopflow_storage::sqlite::SqliteStore;
use uuid::Uuid;

use crate::engine::{Error, ErrorCode};
use crate::git;

pub const MAX_BYTES: usize = 20 * 1024 * 1024;
const MAX_BASE64_BYTES: usize = MAX_BYTES.div_ceil(3) * 4;
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
const JPEG: &[u8] = b"\xff\xd8\xff";

pub fn save(
    store: &SqliteStore,
    id: &LfSessionId,
    name: &str,
    content: ImageBase64,
) -> Result<SessionImageSaved> {
    let session = store
        .session(id)?
        .ok_or_else(|| Error::refused(&super::session_not_found(id), ErrorCode::NotFound))?;
    if session.completed_at.is_some() {
        return Err(Error::new(
            ErrorCode::Conflict,
            format!("Session {id} is already complete"),
        )
        .into());
    }
    if let Some(owner) = crate::ops::work_move::packet::other_machine(store, id)? {
        return Err(Error::new(ErrorCode::Conflict, format!("Session {id} is on {owner}")).into());
    }
    if !session.cwd.is_absolute() || !session.cwd.is_dir() {
        return Err(Error::new(
            ErrorCode::NotFound,
            format!("Session {id} checkout is unavailable"),
        )
        .into());
    }
    let checkout = git::worktree_root(&session.cwd).unwrap_or(session.cwd);
    Ok(save_in(&checkout, name, content)?)
}

fn save_in(checkout: &Path, name: &str, content: ImageBase64) -> Result<SessionImageSaved, Error> {
    if content.0.len() > MAX_BASE64_BYTES {
        return Err(oversized());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(content.0)
        .map_err(|_| Error::new(ErrorCode::Invalid, "Expected standard base64 image data"))?;
    save_bytes_in(checkout, name, &bytes)
}

/// Save a new attachment, returning its checkout-relative path.
pub fn save_bytes_in(
    checkout: &Path,
    name: &str,
    bytes: &[u8],
) -> Result<SessionImageSaved, Error> {
    if bytes.len() > MAX_BYTES {
        return Err(oversized());
    }
    let extension = if bytes.starts_with(PNG) {
        "png"
    } else if bytes.starts_with(JPEG) {
        "jpg"
    } else {
        return Err(Error::new(
            ErrorCode::Invalid,
            "Expected a PNG or JPEG image",
        ));
    };
    let suffix = Uuid::new_v4().simple().to_string();
    let filename = format!("{}-{}.{extension}", safe_stem(name), &suffix[..8]);
    let relative = Path::new("attachments").join(filename);
    let path = git::scratch::save_new(checkout, &relative, bytes).map_err(storage_error)?;
    Ok(SessionImageSaved {
        path: path.to_string_lossy().into_owned(),
        byte_count: bytes.len(),
    })
}

fn storage_error(error: anyhow::Error) -> Error {
    if error.downcast_ref::<io::Error>().is_some_and(|cause| {
        cause.kind() == io::ErrorKind::InvalidInput
            || matches!(cause.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR))
    }) {
        Error::new(
            ErrorCode::Invalid,
            "The scratch attachment path must use real directories",
        )
    } else {
        Error::refused(&error, ErrorCode::Unavailable)
    }
}

fn oversized() -> Error {
    Error::new(ErrorCode::Invalid, "Images can be up to 20 MiB.")
}

fn safe_stem(name: &str) -> String {
    let ascii: String = name
        .bytes()
        .take(64)
        .map(|byte| match byte {
            b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z' | b'-' | b'_' => byte as char,
            _ => '-',
        })
        .collect();
    let stem = ascii.trim_matches(['-', '_']);
    if stem.is_empty() { "image" } else { stem }.to_owned()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use loopflow_test_support::TestRepo;

    use super::*;

    fn upload(bytes: &[u8]) -> ImageBase64 {
        ImageBase64(base64::engine::general_purpose::STANDARD.encode(bytes))
    }

    #[test]
    fn stored_names_follow_the_bytes_and_cannot_clobber_a_paste() {
        let repo = TestRepo::new();
        let png = save_in(repo.path(), "../my image/jpg\0", upload(PNG)).unwrap();
        let second = save_in(repo.path(), "../my image/jpg\0", upload(PNG)).unwrap();
        let jpeg = save_in(repo.path(), "🖼️", upload(JPEG)).unwrap();
        assert_ne!(png.path, second.path);
        assert!(png
            .path
            .starts_with(".lf/scratch/attachments/my-image-jpg-"));
        assert!(png.path.ends_with(".png"));
        assert!(jpeg.path.starts_with(".lf/scratch/attachments/image-"));
        assert!(jpeg.path.ends_with(".jpg"));
        let relative = Path::new(&png.path)
            .strip_prefix(git::scratch::DIRECTORY)
            .unwrap();
        let collision = git::scratch::save_new(repo.path(), relative, JPEG).unwrap_err();
        assert_eq!(
            collision.downcast_ref::<io::Error>().unwrap().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(repo.path().join(png.path)).unwrap(), PNG);
        assert_eq!(fs::read(repo.path().join(jpeg.path)).unwrap(), JPEG);
        assert_eq!(jpeg.byte_count, JPEG.len());
        assert_eq!(
            fs::read_dir(repo.path().join(".lf/scratch/attachments"))
                .unwrap()
                .count(),
            3
        );
        assert_eq!(safe_stem(&"x".repeat(80)), "x".repeat(64));
        assert!(git::is_clean(repo.path()).unwrap());
    }

    #[test]
    fn links_at_every_scratch_component_refuse_the_write() {
        for path in [".lf", ".lf/scratch", ".lf/scratch/attachments"] {
            for dangling in [false, true] {
                let repo = TestRepo::new();
                let outside = tempfile::tempdir().unwrap();
                let target = if dangling {
                    outside.path().join("missing")
                } else {
                    outside.path().to_path_buf()
                };
                let link = repo.path().join(path);
                fs::create_dir_all(link.parent().unwrap()).unwrap();
                std::os::unix::fs::symlink(target, &link).unwrap();
                let error = save_in(repo.path(), "screenshot", upload(PNG)).unwrap_err();
                assert_eq!(error.code, ErrorCode::Invalid);
                assert!(fs::symlink_metadata(link).unwrap().is_symlink());
                assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
            }
        }
    }

    #[test]
    fn only_bounded_png_and_jpeg_data_are_accepted() {
        let repo = TestRepo::new();
        let save = |input| save_in(repo.path(), "upload", input);
        for input in [upload(b"text"), upload(b""), ImageBase64("???".into())] {
            assert_eq!(save(input).unwrap_err().code, ErrorCode::Invalid);
        }
        let mut bytes = PNG.to_vec();
        bytes.resize(MAX_BYTES + 2, 0);
        assert_eq!(
            save(upload(&bytes[..MAX_BYTES])).unwrap().byte_count,
            MAX_BYTES
        );
        // Padding can make an oversized decoded body the same encoded length as a valid body.
        assert_eq!(upload(&bytes[..MAX_BYTES + 1]).0.len(), MAX_BASE64_BYTES);
        assert_eq!(
            save(upload(&bytes[..MAX_BYTES + 1]))
                .unwrap_err()
                .sentence
                .unwrap(),
            "Images can be up to 20 MiB."
        );
        assert_eq!(
            save(upload(&bytes)).unwrap_err().sentence.unwrap(),
            "Images can be up to 20 MiB."
        );
    }
}
