use super::{
    resolve_file_base, validate_workspace_relative_path, MAX_BINARY_DATA_BYTES, MAX_FILE_BYTES,
};
use crate::engine::{Error, ErrorCode};
use crate::git::turn_snapshots::RetainedPair;
use crate::ops::util::git_output_bytes;
use crate::ops::{OpsError, OpsResult};
use base64::Engine as _;
use loopflow_model::contract::TurnSide;
use sha2::{Digest, Sha256};
use std::path::Path;
use std::process::Command;

#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceFileState {
    Text,
    Binary,
    UnsupportedEncoding,
    Truncated,
    Missing,
}

#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct WorkspaceFileSnapshot {
    pub path: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub content: Option<String>,
    /// A `binary` file's bytes, base64, up to `MAX_BINARY_DATA_BYTES`.
    #[serde(deserialize_with = "Option::deserialize")]
    pub data: Option<String>,
    pub state: WorkspaceFileState,
    #[serde(deserialize_with = "Option::deserialize")]
    pub revision: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub read_only_reason: Option<String>,
    pub size_bytes: u64,
}

/// Prefix sniffed for NUL bytes before reading an oversize (>1 MB) file into `observe::Cache`.
const BINARY_SNIFF_BYTES: usize = 8_192;

/// One file of a Workspace: the working tree, or the version at `at` (`parent`,
/// `head` or a resolved commit SHA), which is read-only.
pub fn read(
    record: &loopflow_storage::sqlite::workspaces::WorkspaceRecord,
    path: &str,
    at: Option<&str>,
    max_bytes: Option<usize>,
) -> OpsResult<WorkspaceFileSnapshot> {
    if let Some(at) = at {
        let commit = resolve_file_base(&record.path, &record.base_commit, at)?;
        return committed_file_snapshot(&record.path, &commit, path, max_bytes);
    }
    file_snapshot(&record.path, path, max_bytes)
}

fn missing_snapshot(path: String) -> WorkspaceFileSnapshot {
    WorkspaceFileSnapshot {
        path,
        content: None,
        data: None,
        state: WorkspaceFileState::Missing,
        revision: None,
        read_only_reason: None,
        size_bytes: 0,
    }
}

pub(super) fn file_snapshot(
    worktree: &Path,
    path: &str,
    max_bytes: Option<usize>,
) -> OpsResult<WorkspaceFileSnapshot> {
    let relative = validate_workspace_relative_path(path)?;
    let root = worktree.canonicalize().map_err(|error| {
        OpsError::Message(format!("cannot resolve Workspace checkout: {error}"))
    })?;
    let mut snapshot = missing_snapshot(relative.clone());
    let absolute = match root.join(&relative).canonicalize() {
        Ok(path) => path,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(snapshot),
        Err(error) => {
            return Err(OpsError::Message(format!(
                "cannot open Workspace file {relative:?}: {error}"
            )))
        }
    };
    let not_a_file = || {
        OpsError::Message(format!(
            "Workspace file {relative:?} does not resolve to a file inside the Workspace checkout"
        ))
    };
    if !absolute.starts_with(&root) {
        return Err(not_a_file());
    }
    let metadata = absolute.metadata().map_err(|_| not_a_file())?;
    if metadata.is_dir() {
        return Err(Error::new(
            ErrorCode::Invalid,
            format!("Workspace file {relative:?} is a directory."),
        )
        .with(serde_json::json!({ "reason": "directory" }))
        .into());
    }
    if !metadata.is_file() {
        return Err(not_a_file());
    }
    let mut component_path = root;
    for component in Path::new(&relative).components() {
        component_path.push(component);
        if std::fs::symlink_metadata(&component_path)?
            .file_type()
            .is_symlink()
        {
            snapshot.read_only_reason =
                Some("Files reached through a symlink are read-only.".into());
            break;
        }
    }
    if Path::new(&relative)
        .components()
        .any(|part| part.as_os_str() == ".git")
    {
        snapshot.read_only_reason = Some("Git metadata is read-only.".into());
    }
    let read = |limit: usize| {
        let limit = max_bytes.map_or(limit, |max| limit.min(max.saturating_add(1)));
        crate::observe::file_bytes(&absolute, limit).map_err(|error| {
            OpsError::Message(format!("cannot read Workspace file {relative:?}: {error}"))
        })
    };
    if max_bytes.is_some_and(|max| metadata.len() > max as u64) {
        // Check the opened file's length in case it was replaced since stat.
        let (size, _) = read(0)?;
        if max_bytes.is_some_and(|max| size > max as u64) {
            snapshot.size_bytes = size;
            snapshot.state = WorkspaceFileState::Truncated;
            return Ok(snapshot);
        }
    }
    // Sniff only a short prefix for >1 MB files so oversize text never buffers 1 MB in observe::Cache.
    let (size, bytes) = if metadata.len() > MAX_FILE_BYTES as u64 {
        let (size, prefix) = read(BINARY_SNIFF_BYTES)?;
        if size > MAX_FILE_BYTES as u64 {
            (size, prefix)
        } else {
            read(MAX_FILE_BYTES + 1)?
        }
    } else {
        read(MAX_FILE_BYTES + 1)?
    };
    snapshot.size_bytes = size;
    read_contents(&mut snapshot, bytes, max_bytes, || {
        read(MAX_BINARY_DATA_BYTES + 1)
    })?;
    Ok(snapshot)
}

pub fn read_turn(
    pair: &RetainedPair<'_>,
    side: TurnSide,
    path: &str,
    max_bytes: Option<usize>,
) -> OpsResult<WorkspaceFileSnapshot> {
    let (repo, commit) = pair.side(side);
    committed_file_snapshot(repo, commit, path, max_bytes)
}

fn committed_file_snapshot(
    worktree: &Path,
    commit: &str,
    path: &str,
    max_bytes: Option<usize>,
) -> OpsResult<WorkspaceFileSnapshot> {
    let relative = validate_workspace_relative_path(path)?;
    let mut snapshot = missing_snapshot(relative.clone());
    snapshot.read_only_reason = Some("A committed version is read-only.".into());
    // `<mode> <type> <object> <size>\t<path>`; nothing when the commit has no such path.
    let listing = git_output_bytes(
        worktree,
        &[
            "--literal-pathspecs",
            "ls-tree",
            "-lz",
            commit,
            "--",
            &relative,
        ],
    )?;
    if listing.is_empty() {
        return Ok(snapshot);
    }
    let header = String::from_utf8_lossy(&listing);
    let header = header.split_once('\t').map_or("", |(header, _)| header);
    let fields = header.split_whitespace().collect::<Vec<_>>();
    let [_, "blob", object, size] = fields[..] else {
        return Err(OpsError::Message(format!(
            "Workspace file {relative:?} is not a file at {commit}"
        )));
    };
    snapshot.size_bytes = size
        .parse()
        .map_err(|_| OpsError::Message(format!("Git listed no size for {relative:?}")))?;
    if max_bytes.is_some_and(|max| snapshot.size_bytes > max as u64) {
        snapshot.state = WorkspaceFileState::Truncated;
        return Ok(snapshot);
    }
    let limit = if snapshot.size_bytes > MAX_FILE_BYTES as u64 {
        BINARY_SNIFF_BYTES
    } else {
        MAX_FILE_BYTES + 1
    };
    let bytes = git_blob_prefix(worktree, object, limit)?;
    let committed_size = snapshot.size_bytes;
    read_contents(&mut snapshot, bytes, max_bytes, || {
        Ok((
            committed_size,
            git_output_bytes(worktree, &["cat-file", "blob", object])?,
        ))
    })?;
    Ok(snapshot)
}

/// Classifies a file from its prefix (`BINARY_SNIFF_BYTES` when `size_bytes > MAX_FILE_BYTES`,
/// else at most `MAX_FILE_BYTES + 1`). `whole` reads a binary file small enough to carry in `data`.
fn read_contents(
    snapshot: &mut WorkspaceFileSnapshot,
    bytes: Vec<u8>,
    max_bytes: Option<usize>,
    whole: impl FnOnce() -> OpsResult<(u64, Vec<u8>)>,
) -> OpsResult<()> {
    if max_bytes.is_some_and(|max| snapshot.size_bytes > max as u64 || bytes.len() > max) {
        snapshot.state = WorkspaceFileState::Truncated;
    } else if bytes.contains(&0) {
        snapshot.state = WorkspaceFileState::Binary;
        if snapshot.size_bytes > MAX_BINARY_DATA_BYTES as u64 {
            return Ok(());
        }
        let bytes = if (bytes.len() as u64) < snapshot.size_bytes {
            let (size, full) = whole()?;
            snapshot.size_bytes = size;
            if max_bytes.is_some_and(|max| size > max as u64 || full.len() > max) {
                snapshot.state = WorkspaceFileState::Truncated;
                return Ok(());
            }
            if size > MAX_BINARY_DATA_BYTES as u64 || full.len() > MAX_BINARY_DATA_BYTES {
                return Ok(());
            }
            full
        } else {
            bytes
        };
        snapshot.data = Some(base64::engine::general_purpose::STANDARD.encode(bytes));
    } else if snapshot.size_bytes > MAX_FILE_BYTES as u64 || bytes.len() > MAX_FILE_BYTES {
        snapshot.state = WorkspaceFileState::Truncated;
    } else if let Ok(content) = String::from_utf8(bytes) {
        snapshot.revision = Some(hex::encode(Sha256::digest(content.as_bytes())));
        snapshot.content = Some(content);
        snapshot.state = WorkspaceFileState::Text;
    } else {
        snapshot.state = WorkspaceFileState::UnsupportedEncoding;
    }
    Ok(())
}

/// The first `limit` bytes of a blob, without reading a large one whole.
fn git_blob_prefix(worktree: &Path, object: &str, limit: usize) -> OpsResult<Vec<u8>> {
    use std::io::Read as _;
    let mut child = Command::new("git")
        .current_dir(worktree)
        .args(["cat-file", "blob", object])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    let mut bytes = Vec::new();
    child
        .stdout
        .take()
        .expect("stdout is piped")
        .take(limit as u64)
        .read_to_end(&mut bytes)?;
    // A blob longer than the limit leaves git blocked on a full pipe.
    let truncated = bytes.len() >= limit;
    if truncated {
        let _ = child.kill();
    }
    let status = child.wait()?;
    if !truncated && !status.success() {
        return Err(OpsError::Message(format!(
            "git cat-file blob {object} exited with {status}"
        )));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::{committed_file_snapshot, file_snapshot, WorkspaceFileState, MAX_FILE_BYTES};
    use crate::engine::{Error, ErrorCode};
    use crate::ops::error::OpsError;

    #[test]
    fn file_reads_distinguish_directories_from_missing_paths() {
        let dir = tempfile::tempdir().unwrap();
        let worktree = dir.path();
        std::fs::create_dir(dir.path().join("folder")).unwrap();

        let is_directory_refusal = |path| {
            matches!(
                file_snapshot(worktree, path, None),
                Err(OpsError::Refused(Error { code: ErrorCode::Invalid, data: Some(data), .. }))
                    if data == serde_json::json!({ "reason": "directory" })
            )
        };
        assert!(is_directory_refusal("folder"));
        assert_eq!(
            file_snapshot(worktree, "missing", None).unwrap().state,
            WorkspaceFileState::Missing
        );
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("folder", dir.path().join("alias")).unwrap();
            assert!(is_directory_refusal("alias"));
            std::os::unix::fs::symlink(dir.path().parent().unwrap(), dir.path().join("outside"))
                .unwrap();
            assert!(matches!(
                file_snapshot(worktree, "outside", None),
                Err(OpsError::Message(_))
            ));
        }
    }

    #[test]
    fn oversize_files_classify_from_prefix_without_buffering_text() {
        let dir = tempfile::tempdir().unwrap();
        let worktree = dir.path();

        let large_text = dir.path().join("large.log");
        std::fs::write(&large_text, vec![b'a'; MAX_FILE_BYTES + 10_000]).unwrap();
        let text_snap = file_snapshot(worktree, "large.log", None).unwrap();
        assert_eq!(text_snap.state, WorkspaceFileState::Truncated);
        assert_eq!(text_snap.size_bytes, (MAX_FILE_BYTES + 10_000) as u64);
        assert!(text_snap.content.is_none());
        assert!(text_snap.data.is_none());

        let mut binary = vec![b'x'; MAX_FILE_BYTES + 10_000];
        binary[16] = 0;
        let large_bin = dir.path().join("large.bin");
        std::fs::write(&large_bin, &binary).unwrap();
        let bin_snap = file_snapshot(worktree, "large.bin", None).unwrap();
        assert_eq!(bin_snap.state, WorkspaceFileState::Binary);
        assert_eq!(bin_snap.size_bytes, binary.len() as u64);
        assert!(bin_snap.data.is_some());
    }

    #[test]
    fn working_tree_reads_classify_content_and_restrict_symlinks() {
        let repo = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(repo.path().join(".lf/scratch/nested")).unwrap();
        std::fs::write(
            repo.path().join(".lf/scratch/nested/notes.md"),
            "\u{feff}notes\r\n",
        )
        .unwrap();
        let file = file_snapshot(repo.path(), ".lf/scratch/nested/notes.md", None).unwrap();
        assert_eq!(file.content.as_deref(), Some("\u{feff}notes\r\n"));
        assert_eq!(file.revision.as_ref().unwrap().len(), 64);
        for (bytes, state) in [
            (vec![0], WorkspaceFileState::Binary),
            (vec![255], WorkspaceFileState::UnsupportedEncoding),
            (
                vec![b'a'; MAX_FILE_BYTES + 1],
                WorkspaceFileState::Truncated,
            ),
        ] {
            std::fs::write(repo.path().join("edge"), bytes).unwrap();
            let file = file_snapshot(repo.path(), "edge", None).unwrap();
            assert_eq!(file.state, state);
            assert!(file.content.is_none());
            assert!(file.revision.is_none());
        }
        assert!(file_snapshot(repo.path(), "../outside", None).is_err());
        #[cfg(unix)]
        {
            std::fs::write(repo.path().join("new.txt"), "rename me\n").unwrap();
            let before = file_snapshot(repo.path(), "new.txt", None).unwrap();
            assert!(before.read_only_reason.is_none());
            std::fs::rename(repo.path().join("new.txt"), repo.path().join("target.txt")).unwrap();
            std::os::unix::fs::symlink("target.txt", repo.path().join("new.txt")).unwrap();
            let after = file_snapshot(repo.path(), "new.txt", None).unwrap();
            assert_eq!(before.revision, after.revision);
            assert_eq!(before.content, after.content);
            assert!(after.read_only_reason.is_some());
            std::os::unix::fs::symlink("nested", repo.path().join(".lf/scratch/alias")).unwrap();
            let nested = file_snapshot(repo.path(), ".lf/scratch/alias/notes.md", None).unwrap();
            assert_eq!(nested.content, file.content);
            assert!(nested.read_only_reason.is_some());
            let outside = tempfile::tempdir().unwrap();
            std::fs::write(outside.path().join("private"), "outside").unwrap();
            std::os::unix::fs::symlink(outside.path(), repo.path().join(".lf/scratch/link"))
                .unwrap();
            assert_eq!(
                crate::git::scratch::paths(repo.path()).unwrap().0,
                [".lf/scratch/nested/notes.md"]
            );
            assert!(file_snapshot(repo.path(), ".lf/scratch/link/private", None).is_err());
        }
    }

    #[test]
    fn read_committed_versions_and_carry_binary_bytes() {
        use base64::Engine as _;
        let repo = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            crate::ops::util::git_output(repo.path(), args)
                .unwrap()
                .trim()
                .to_string()
        };
        git(&["init", "-q", "-b", "main"]);
        let image = [b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".as_slice(), &[7; 1_500_000]].concat();
        std::fs::write(repo.path().join("notes.md"), "first\n").unwrap();
        std::fs::write(repo.path().join("image.png"), &image).unwrap();
        let page_cap = 256 * 1024;
        let html = "x".repeat(page_cap);
        std::fs::write(repo.path().join("review.html"), &html).unwrap();
        git(&["add", "."]);
        git(&[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-qm",
            "fixture",
        ]);
        let parent = git(&["rev-parse", "HEAD"]);
        std::fs::write(repo.path().join("notes.md"), "second\n").unwrap();
        std::fs::remove_file(repo.path().join("image.png")).unwrap();
        let worktree = repo.path();

        let old = committed_file_snapshot(worktree, &parent, "notes.md", None).unwrap();
        assert_eq!(old.content.as_deref(), Some("first\n"));
        assert_eq!(old.state, WorkspaceFileState::Text);
        assert_eq!(
            old.read_only_reason.as_deref(),
            Some("A committed version is read-only.")
        );
        let current = file_snapshot(worktree, "notes.md", None).unwrap();
        assert_eq!(current.content.as_deref(), Some("second\n"));
        assert!(current.read_only_reason.is_none());

        // A binary file past the 1 MB text limit still carries its bytes, at a commit and on disk.
        let committed = committed_file_snapshot(worktree, &parent, "image.png", None).unwrap();
        assert_eq!(committed.state, WorkspaceFileState::Binary);
        assert_eq!(committed.size_bytes, image.len() as u64);
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(committed.data.unwrap())
            .unwrap();
        assert_eq!(decoded, image);
        assert_eq!(
            file_snapshot(worktree, "image.png", None).unwrap().state,
            WorkspaceFileState::Missing
        );
        std::fs::write(repo.path().join("image.png"), &image).unwrap();
        let on_disk = file_snapshot(worktree, "image.png", None).unwrap();
        assert_eq!(on_disk.state, WorkspaceFileState::Binary);
        assert_eq!(
            on_disk.data,
            Some(base64::engine::general_purpose::STANDARD.encode(&image))
        );

        for at in [None, Some(parent.as_str())] {
            let read = |path, cap| match at {
                Some(commit) => committed_file_snapshot(worktree, commit, path, cap),
                None => file_snapshot(worktree, path, cap),
            };
            let exact = read("review.html", Some(page_cap)).unwrap();
            assert_eq!(exact.content.as_deref(), Some(html.as_str()));
            for (path, cap, size) in [
                ("review.html", page_cap - 1, page_cap),
                ("image.png", page_cap, image.len()),
            ] {
                let capped = read(path, Some(cap)).unwrap();
                assert_eq!(capped.state, WorkspaceFileState::Truncated);
                assert_eq!(capped.size_bytes, size as u64);
                assert!(
                    capped.content.is_none() && capped.data.is_none() && capped.revision.is_none()
                );
            }
        }

        let absent = committed_file_snapshot(worktree, &parent, "new.md", None).unwrap();
        assert_eq!(absent.state, WorkspaceFileState::Missing);
        assert!(absent.data.is_none());
        assert!(committed_file_snapshot(worktree, &parent, "../outside", None).is_err());
    }
}
