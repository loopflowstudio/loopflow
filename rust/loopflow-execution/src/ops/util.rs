use super::{OpsError, OpsResult};
use std::path::Path;
use std::process::{Command, Output};

pub fn command_exists(name: &str) -> bool {
    Command::new(name)
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

pub fn stderr_from_output(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).trim().to_string()
}

pub(super) fn git_output(worktree: &Path, args: &[&str]) -> OpsResult<String> {
    Ok(String::from_utf8_lossy(&git_output_bytes(worktree, args)?).into_owned())
}

pub(super) fn git_output_bytes(worktree: &Path, args: &[&str]) -> OpsResult<Vec<u8>> {
    let output = crate::observe::git(worktree, args).map_err(|error| {
        OpsError::Message(format!("failed to run git {}: {error}", args.join(" ")))
    })?;
    if !output.status.success() {
        return Err(OpsError::Message(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(output.stdout)
}

/// Read paths or status fields from a Git command using `-z`.
pub(super) fn git_paths(worktree: &Path, args: &[&str]) -> OpsResult<Vec<String>> {
    Ok(git_output_bytes(worktree, args)?
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| String::from_utf8_lossy(path).into_owned())
        .collect())
}
