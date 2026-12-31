use anyhow::{Context, Result};

pub fn graph_log_path(id: &str) -> std::path::PathBuf {
    crate::store::lf_home_dir()
        .join("logs")
        .join(format!("graph-{id}.log"))
}

/// A detached launch's output after releasing its launcher.
#[derive(Debug)]
pub struct PendingLog {
    pub file: std::fs::File,
    pub path: std::path::PathBuf,
}

impl PendingLog {
    pub fn open(name: &str) -> Result<Self> {
        use std::os::unix::fs::OpenOptionsExt;
        let path = graph_log_path(name);
        std::fs::create_dir_all(path.parent().expect("graph logs live in a directory"))?;
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&path)
            .with_context(|| format!("could not open the Graph log {}", path.display()))?;
        Ok(Self { file, path })
    }
}

/// Hand the launcher its last lines, keep this run's own output in the log
/// from here on, and let the launcher go.
pub fn release_launcher(log: &std::fs::File) -> Result<()> {
    use std::io::Write;
    std::io::stdout().flush()?;
    std::io::stderr().flush()?;
    crate::terminal_output::redirect(log, 1)?;
    crate::terminal_output::redirect(log, 2)?;
    crate::os_process::detached::release();
    Ok(())
}
