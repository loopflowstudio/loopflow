//! Read, edit and watch files in a Workspace checkout.

mod diff;
mod directory;
mod find;
mod grep;
mod read;
mod save;
mod symbols;
mod watch;

use crate::ops::util::git_output;
use crate::ops::{OpsError, OpsResult};
use std::path::{Component, Path, PathBuf};

pub(in crate::ops) use diff::checkout_summary;
pub use diff::{
    changes, checkout_file_diff, diff, diff_turn, CheckoutDiff, WorkspaceChangedFile,
    WorkspaceChangesSnapshot, WorkspaceCommit, WorkspaceDiffSnapshot,
};
pub use directory::{list, WorkspaceDirectory, WorkspaceFileEntry, WorkspaceFileKind};
pub use find::{find, WorkspaceFileInventory};
pub use grep::{grep, WorkspaceGrepHit, WorkspaceGrepResults};
pub use read::{read, read_turn, WorkspaceFileSnapshot, WorkspaceFileState};
pub use save::{save, WorkspaceFileRecovery, WorkspaceFileSave};
pub use symbols::{symbols, WorkspaceSymbol, WorkspaceSymbols};
pub use watch::{
    WorkspaceFilesReading, WorkspaceFilesRevision, WorkspaceFilesWatch, WorkspaceScratchFile,
};

/// Maximum byte length for Workspace file content, drafts and returned patches.
pub const MAX_FILE_BYTES: usize = 1_000_000;
/// Largest binary file whose bytes a read carries, base64, in `data`.
pub const MAX_BINARY_DATA_BYTES: usize = 16 * 1024 * 1024;

fn resolve_file_base(worktree: &Path, parent: &str, selection: &str) -> OpsResult<String> {
    let reference = match selection {
        "parent" => parent,
        "head" => "HEAD",
        sha if sha.len() == 40 && sha.bytes().all(|byte| byte.is_ascii_hexdigit()) => sha,
        _ => {
            return Err(OpsError::message(
                "A revision must be parent, head, or a resolved commit SHA",
            ))
        }
    };
    Ok(git_output(
        worktree,
        &["rev-parse", "--verify", &format!("{reference}^{{commit}}")],
    )?
    .trim()
    .to_string())
}

fn validate_workspace_relative_path(path: &str) -> OpsResult<String> {
    let path = Path::new(path);
    if path.as_os_str().is_empty() || path.is_absolute() {
        return Err(OpsError::message(
            "File paths must stay relative to the checkout",
        ));
    }
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(value) => normalized.push(value),
            Component::CurDir => {}
            _ => {
                return Err(OpsError::message(
                    "File paths must stay relative to the checkout",
                ))
            }
        }
    }
    if normalized.as_os_str().is_empty() {
        return Err(OpsError::message("Expected a file path"));
    }
    Ok(normalized.to_string_lossy().to_string())
}
