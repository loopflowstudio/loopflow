//! The filtered terminal replay a Session leaves behind on exit.

use std::io::Read;
use std::path::PathBuf;

use anyhow::{Context, Result};

use super::output::Output;
use loopflow_model::id::TerminalId;
use loopflow_terminal::EXIT_SNAPSHOT_BYTES;

const HEADER: &[u8] = b"lf-terminal-screen/1\n";

fn path(session: &str) -> PathBuf {
    crate::store::lf_home_dir().join("screens").join(format!(
        "{}.screen",
        loopflow_model::id::canonical_session(session)
    ))
}

/// Encode a preview without touching disk or SQLite on the relay thread.
pub(super) fn encode(output: &Output) -> Option<Vec<u8>> {
    let screen = output.terminal()?;
    let mut bytes = HEADER.to_vec();
    bytes.extend(screen.exit_snapshot(&output.state()));
    Some(bytes)
}

/// Write pre-encoded snapshot bytes for whoever reopens the terminal's Session.
/// Runs off the held-terminal relay thread.
pub(super) fn write_encoded(terminal: &TerminalId, bytes: Vec<u8>) {
    let written = || -> Result<Option<PathBuf>> {
        let store = crate::journal::process_ledger()?;
        let session = if store.is_shell_terminal(terminal)? {
            terminal.to_string()
        } else if let Some(session) = store.terminal_session(terminal)? {
            session
        } else {
            return Ok(None);
        };
        write_bytes(&session, &bytes).map(Some)
    };
    match written() {
        Ok(Some(path)) => {
            tracing::info!(%terminal, path = %path.display(), "Terminal snapshot written")
        }
        Ok(None) => tracing::debug!(%terminal, "No Session to leave a terminal snapshot for"),
        Err(error) => tracing::warn!(%error, %terminal, "Terminal snapshot not written"),
    }
}

fn write_bytes(session: &str, bytes: &[u8]) -> Result<PathBuf> {
    let path = path(session);
    std::fs::create_dir_all(path.parent().expect("snapshot path has a parent"))?;
    let draft = path.with_extension("screen.draft");
    std::fs::write(&draft, bytes).with_context(|| format!("Write {}", draft.display()))?;
    std::fs::rename(&draft, &path).with_context(|| format!("Write {}", path.display()))?;
    let _ = std::fs::remove_file(path.with_extension("ghostsnp"));
    Ok(path)
}

/// Display bytes from a supported, size-bounded snapshot.
pub(super) fn last_screen(session: &str) -> Option<Vec<u8>> {
    let path = path(session);
    let limit = HEADER.len() + EXIT_SNAPSHOT_BYTES;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > limit || !bytes.starts_with(HEADER) {
        return None;
    }
    bytes.drain(..HEADER.len());
    Some(bytes)
}

#[cfg(test)]
mod tests {
    #[test]
    fn legacy_preview_reads_as_absent() {
        let _ledger = crate::journal::TestLedgerGuard::new();
        let session = "session_9012abcdef9012abcdef9012abcdef00";
        let path = super::path(session).with_extension("ghostsnp");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"legacy preview").unwrap();
        assert_eq!(super::last_screen(session), None);
        assert!(path.is_file());
    }
}
