use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::{
    file_snapshot, git_output, task_error, validate_workspace_relative_path, WorkspaceFileSnapshot,
    WorkspaceFileState, MAX_FILE_BYTES,
};
use crate::machine::files::{open_file, parent_directory};
use crate::ops::error::OpsResult;

#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct WorkspaceFileRecovery {
    pub directory: String,
    pub changed: bool,
}

#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct WorkspaceFileSave {
    pub file: WorkspaceFileSnapshot,
    pub published: bool,
    pub message: String,
    /// The exchange made by this save, or null if refused before exchange.
    #[serde(deserialize_with = "Option::deserialize")]
    pub recovery: Option<WorkspaceFileRecovery>,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct Receipt {
    path: String,
    expected_revision: String,
    draft_revision: String,
}

fn recovery_root(worktree: &Path, path: &str) -> OpsResult<PathBuf> {
    let git_dir = git_output(worktree, &["rev-parse", "--absolute-git-dir"])?;
    Ok(Path::new(git_dir.trim())
        .join("loopflow-file-recovery")
        .join(hex::encode(Sha256::digest(path.as_bytes()))))
}

fn inspect_recovery(directory: &Path, path: &str) -> WorkspaceFileRecovery {
    let receipt = fs::read(directory.join("receipt.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Receipt>(&bytes).ok());
    let unchanged = receipt.is_some_and(|receipt| {
        receipt.path == path
            && revision_at(&directory.join("displaced"))
                .is_ok_and(|revision| revision == receipt.expected_revision)
    });
    WorkspaceFileRecovery {
        directory: directory.to_string_lossy().into_owned(),
        changed: !unchanged,
    }
}

fn revision_at(path: &Path) -> OpsResult<String> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    revision_of(file)
}

fn revision_of(file: File) -> OpsResult<String> {
    if !file.metadata()?.is_file() {
        return Err(task_error("Expected a regular file"));
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_FILE_BYTES {
        return Err(task_error("File exceeds 1 MB"));
    }
    Ok(hex::encode(Sha256::digest(bytes)))
}

pub fn workspace_file_save(
    worktree: &Path,
    path: &str,
    revision: &str,
    content: &str,
) -> OpsResult<WorkspaceFileSave> {
    let path = validate_workspace_relative_path(path)?;
    if Path::new(&path)
        .components()
        .any(|part| part.as_os_str() == ".git")
    {
        return Err(task_error("Git metadata is not editable"));
    }
    if content.len() > MAX_FILE_BYTES || content.contains('\0') {
        return Err(task_error("Save requires complete UTF-8 text at most 1 MB"));
    }
    let refused = |file| WorkspaceFileSave {
        file,
        published: false,
        message: "The file changed on disk. Keep your draft and reload the file.".into(),
        recovery: None,
    };
    let current = file_snapshot(worktree, &path, None)?;
    if current.state != WorkspaceFileState::Text || current.revision.as_deref() != Some(revision) {
        return Ok(refused(current));
    }
    let (parent, name) = parent_directory(&File::open(worktree)?, Path::new(&path))?;
    let original = open_file(&parent, &name)?;
    let permissions = original.metadata()?.permissions();
    if revision_of(original)? != revision {
        return Ok(refused(file_snapshot(worktree, &path, None)?));
    }

    let receipt = Receipt {
        path: path.clone(),
        expected_revision: revision.into(),
        draft_revision: hex::encode(Sha256::digest(content.as_bytes())),
    };
    let (directory, recovery) = stage_exchange(worktree, &receipt, content, permissions)?;
    #[cfg(any(test, feature = "test-support"))]
    BEFORE_EXCHANGE.with(|hook| {
        if let Some(hook) = hook.borrow_mut().take() {
            hook();
        }
    });
    if let Err(error) =
        crate::platform::file_exchange::exchange(&parent, &name, &recovery, c"displaced")
    {
        return Err(task_error(format!(
            "Save failed: {error}. Draft and recovery retained at {}",
            directory.display()
        )));
    }
    // Any failure after exchange must leave a discoverable receipt and both files.
    let after_exchange_error = |error| {
        task_error(format!(
            "Save exchanged files but could not confirm completion: {error}. Inspect recovery at {}",
            directory.display()
        ))
    };
    parent.sync_all().map_err(after_exchange_error)?;
    recovery.sync_all().map_err(after_exchange_error)?;
    // Saving inspects only this exchange, independent of retained history size.
    let retained = inspect_recovery(&directory, &path);
    let file = file_snapshot(worktree, &path, None).map_err(|error| {
        task_error(format!(
            "Save exchanged files but readback failed: {error}. Inspect recovery at {}",
            directory.display()
        ))
    })?;
    let published = file.revision.as_deref() == Some(&receipt.draft_revision);
    let message = if retained.changed {
        "Concurrent change retained in recovery. Inspect recovery; no automatic restore was attempted."
    } else if !published {
        "File changed again during Save. Submitted draft and previous file remain in recovery."
    } else {
        "Saved. Previous file retained in recovery."
    };
    Ok(WorkspaceFileSave {
        file,
        published,
        message: message.into(),
        recovery: Some(retained),
    })
}

fn stage_exchange(
    worktree: &Path,
    receipt: &Receipt,
    content: &str,
    permissions: fs::Permissions,
) -> OpsResult<(PathBuf, File)> {
    let root = recovery_root(worktree, &receipt.path)?;
    fs::create_dir_all(&root)?;
    let directory = root.join(format!(
        "{}-{}",
        time::OffsetDateTime::now_utc().unix_timestamp_nanos(),
        uuid::Uuid::new_v4()
    ));
    fs::create_dir(&directory)?;
    // Persist intent and an independent draft before exchange. Never unlink the
    // displaced inode: an arbitrary writer can still hold an open descriptor.
    write_new(
        &directory.join("receipt.json"),
        &serde_json::to_vec_pretty(receipt).map_err(|error| task_error(error.to_string()))?,
    )?;
    write_new(&directory.join("draft"), content.as_bytes())?;
    let displaced = directory.join("displaced");
    write_new(&displaced, content.as_bytes())?;
    fs::set_permissions(&displaced, permissions)?;
    File::open(&displaced)?.sync_all()?;
    let recovery = File::open(&directory)?;
    recovery.sync_all()?;
    File::open(root)?.sync_all()?;
    Ok((directory, recovery))
}

fn write_new(path: &Path, bytes: &[u8]) -> OpsResult<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static BEFORE_EXCHANGE: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
mod tests {
    use std::fs::{self, OpenOptions};
    use std::io::Write;
    use std::os::unix::fs::{symlink, PermissionsExt};
    use std::path::Path;

    use super::{inspect_recovery, recovery_root, workspace_file_save, BEFORE_EXCHANGE};
    use crate::ops::task::{file_snapshot, git_output};

    #[test]
    fn workspace_file_save_retains_late_descriptor_writes_and_refuses_stale_revision() {
        let repo = tempfile::tempdir().unwrap();
        git_output(repo.path(), &["init", "-q"]).unwrap();
        let worktree = repo.path();
        let path = repo.path().join("notes.txt");
        fs::write(&path, "\u{feff}notes\r\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        let original = file_snapshot(worktree, "notes.txt", None).unwrap();
        let mut writer = OpenOptions::new().write(true).open(&path).unwrap();
        let saved = workspace_file_save(
            worktree,
            "notes.txt",
            original.revision.as_ref().unwrap(),
            "\u{feff}draft\r\n",
        )
        .unwrap();
        assert!(saved.published);
        assert_eq!(saved.file.content.as_deref(), Some("\u{feff}draft\r\n"));
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o640
        );
        let recovery = saved.recovery.unwrap();
        assert!(!recovery.changed);
        let directory = Path::new(&recovery.directory);
        assert_eq!(
            fs::read_to_string(directory.join("displaced")).unwrap(),
            "\u{feff}notes\r\n"
        );
        writer.set_len(0).unwrap();
        writer.write_all(b"late writer\n").unwrap();
        writer.sync_all().unwrap();
        drop(writer);
        assert_eq!(
            fs::read_to_string(directory.join("displaced")).unwrap(),
            "late writer\n"
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "\u{feff}draft\r\n");
        assert!(inspect_recovery(directory, "notes.txt").changed);
        let refused = workspace_file_save(
            worktree,
            "notes.txt",
            original.revision.as_ref().unwrap(),
            "stale",
        )
        .unwrap();
        assert!(!refused.published);
        assert!(refused.recovery.is_none());
        assert_eq!(fs::read_to_string(&path).unwrap(), "\u{feff}draft\r\n");
        assert_eq!(
            fs::read_to_string(directory.join("draft")).unwrap(),
            "\u{feff}draft\r\n"
        );
    }

    #[test]
    fn workspace_file_save_preserves_racing_replacements_deletion_rename_and_symlink() {
        for schedule in ["in_place", "atomic", "delete", "rename", "symlink"] {
            let repo = tempfile::tempdir().unwrap();
            git_output(repo.path(), &["init", "-q"]).unwrap();
            let worktree = repo.path();
            let path = repo.path().join("notes.txt");
            fs::write(&path, "original").unwrap();
            let original = file_snapshot(worktree, "notes.txt", None).unwrap();
            let root = repo.path().to_owned();
            BEFORE_EXCHANGE.with(|hook| {
                *hook.borrow_mut() = Some(Box::new(move || {
                    let path = root.join("notes.txt");
                    match schedule {
                        "in_place" => fs::write(path, "external").unwrap(),
                        "atomic" => {
                            fs::write(root.join("new"), "external").unwrap();
                            fs::rename(root.join("new"), path).unwrap();
                        }
                        "delete" => fs::remove_file(path).unwrap(),
                        "rename" => fs::rename(path, root.join("moved")).unwrap(),
                        "symlink" => {
                            fs::write(root.join("destination"), "external").unwrap();
                            fs::remove_file(&path).unwrap();
                            symlink(root.join("destination"), path).unwrap();
                        }
                        _ => unreachable!(),
                    }
                }))
            });
            let result = workspace_file_save(
                worktree,
                "notes.txt",
                original.revision.as_ref().unwrap(),
                "draft",
            );
            let root = recovery_root(worktree, "notes.txt").unwrap();
            let mut entries = fs::read_dir(root).unwrap();
            let directory = entries.next().unwrap().unwrap().path();
            assert!(entries.next().is_none());
            assert!(inspect_recovery(&directory, "notes.txt").changed);
            assert_eq!(
                fs::read_to_string(directory.join("draft")).unwrap(),
                "draft"
            );
            match schedule {
                "delete" | "rename" => {
                    assert!(result.is_err());
                    assert!(!path.exists());
                    if schedule == "rename" {
                        assert_eq!(
                            fs::read_to_string(repo.path().join("moved")).unwrap(),
                            "original"
                        );
                    }
                }
                "symlink" => {
                    let saved = result.unwrap();
                    assert!(saved.published);
                    assert!(saved.recovery.unwrap().changed);
                    assert!(fs::symlink_metadata(directory.join("displaced"))
                        .unwrap()
                        .is_symlink());
                    assert_eq!(
                        fs::read_to_string(repo.path().join("destination")).unwrap(),
                        "external"
                    );
                }
                _ => {
                    let saved = result.unwrap();
                    assert!(saved.published);
                    assert!(saved.recovery.unwrap().changed);
                    assert_eq!(
                        fs::read_to_string(directory.join("displaced")).unwrap(),
                        "external"
                    );
                }
            }
        }
    }

    #[test]
    fn workspace_file_save_rejects_symlink_parents_and_nontext_without_writing() {
        let repo = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        git_output(repo.path(), &["init", "-q"]).unwrap();
        let worktree = repo.path();
        fs::write(outside.path().join("notes"), "external").unwrap();
        symlink(outside.path(), repo.path().join("link")).unwrap();
        assert!(workspace_file_save(worktree, "link/notes", "revision", "draft").is_err());
        assert_eq!(
            fs::read_to_string(outside.path().join("notes")).unwrap(),
            "external"
        );
        fs::write(repo.path().join("binary"), [0, 255]).unwrap();
        let refused = workspace_file_save(worktree, "binary", "revision", "draft").unwrap();
        assert!(!refused.published);
        assert!(refused.recovery.is_none());
        assert_eq!(fs::read(repo.path().join("binary")).unwrap(), [0, 255]);
        assert!(workspace_file_save(worktree, ".git/config", "revision", "draft").is_err());
    }
}
