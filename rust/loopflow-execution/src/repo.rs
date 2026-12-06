//! Repository-root discovery shared across architectural layers.

use anyhow::{anyhow, Context, Result};
use std::path::{Path, PathBuf};

pub fn discover_repo_root(cwd: &Path) -> Result<Option<PathBuf>> {
    let has_git_context = std::env::var_os("GIT_DIR").is_some()
        || cwd
            .ancestors()
            .any(|path| path.join(".git").symlink_metadata().is_ok());
    let output = match std::process::Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .env("LC_ALL", "C")
        .current_dir(cwd)
        .output()
    {
        Ok(output) => output,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && !has_git_context => {
            std::fs::metadata(cwd).context("read the working directory")?;
            return Ok(None);
        }
        Err(error) => return Err(error).context("discover the current Git repository"),
    };
    if output.status.success() {
        return Ok(Some(PathBuf::from(
            String::from_utf8(output.stdout)?.trim(),
        )));
    }
    let error = String::from_utf8_lossy(&output.stderr);
    if !has_git_context && error.contains("not a git repository") {
        return Ok(None);
    }
    if error.contains("this operation must be run in a work tree")
        && crate::git::git_stdout(cwd, &["rev-parse", "--is-bare-repository"])
            .is_ok_and(|value| value.trim() == "true")
    {
        return Err(anyhow!(
            "{} is a bare Git repository; clone a working checkout and run the command there",
            cwd.display()
        ));
    }
    Err(anyhow!(
        "cannot discover Git repository in {}: {}",
        cwd.display(),
        error.trim()
    ))
}

pub fn require_repo_root(cwd: &Path, operation: &str) -> Result<PathBuf> {
    discover_repo_root(cwd)?
        .ok_or_else(|| anyhow!("Run {operation} from a Git repository you want to update."))
}

/// Resolve directory-scoped context without requiring Git metadata.
pub fn working_directory() -> Result<PathBuf> {
    working_directory_in(&std::env::current_dir()?)
}

/// The repository containing `directory`, else `directory` itself.
pub fn working_directory_in(directory: &Path) -> Result<PathBuf> {
    Ok(discover_repo_root(directory)?.unwrap_or_else(|| directory.to_owned()))
}

pub fn find_repo_root() -> Result<PathBuf> {
    require_repo_root(&std::env::current_dir()?, "this command")
}

/// Resolve an explicit CLI repository selection on the executing Machine.
/// Retain the selected checkout; CanonicalRepo owns common-directory identity.
pub fn resolve_selection(selection: &str) -> Result<PathBuf> {
    let selected = Path::new(selection);
    let path = if selected.is_absolute()
        || selection == "."
        || selection == ".."
        || selection.starts_with("./")
        || selection.starts_with("../")
        || selection == "~"
        || selection.starts_with("~/")
    {
        expand_home(selected)?
    } else {
        anyhow::ensure!(
            !selection.is_empty() && !selection.contains('/'),
            "repository names must be a single name; use ./ or an absolute path for {selection:?}"
        );
        checkouts_root()?.join(selection)
    };
    let path = if path.is_absolute() {
        path
    } else {
        std::env::current_dir()?.join(path)
    };
    discover_repo_root(&path)
        .with_context(|| format!("resolve repository {}", path.display()))?
        .ok_or_else(|| anyhow!("not a Git repository: {}", path.display()))
}

/// Where named checkouts live: `repo_root`, else `~/src`.
pub fn checkouts_root() -> Result<PathBuf> {
    let root = crate::config::repository_root()?.unwrap_or_else(|| "~/src".into());
    let root = expand_home(&root)?;
    anyhow::ensure!(
        root.is_absolute(),
        "repo_root must be absolute or start with ~/: {}",
        root.display()
    );
    Ok(root)
}

pub(crate) fn expand_home(path: &Path) -> Result<PathBuf> {
    if let Ok(suffix) = path.strip_prefix("~") {
        let home = dirs::home_dir()
            .ok_or_else(|| anyhow!("home directory unavailable for {}", path.display()))?;
        Ok(home.join(suffix))
    } else {
        Ok(path.to_path_buf())
    }
}
