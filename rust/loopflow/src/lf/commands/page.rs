//! Build and open interactive human-comprehension review pages.

use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};

use loopflow_execution::{git::scratch, journal, store};
use loopflow_model::id::LfProcessId;

use crate::lf::{Cli, PageCommand, PageHost};
use crate::server::wire::{Operation, PageUrl, ServerOperation};

mod build;
mod components;
mod controls;
mod diff;
mod html;
pub(crate) mod images;
mod map;
mod operations;
mod panels;

pub fn run(cli: &Cli, cmd: &PageCommand) -> Result<()> {
    match cmd {
        PageCommand::Build {
            source,
            base,
            no_retain,
        } => {
            let output = build::build(cli, source, base.as_deref(), *no_retain)?;
            println!("{}", output.display());
            Ok(())
        }
        PageCommand::Show { page, host, print } => open(page, *host, *print),
    }
}

/// Open a review page in the browser, or print
/// its loopback capability URL when headless or `--print` is passed.
fn open(page: &Path, host: PageHost, print_only: bool) -> Result<()> {
    if is_page_source(page) {
        bail!(
            "{} is a page source; build it first:\n  lf page build {}",
            page.display(),
            page.display()
        );
    }

    let resolved = resolve_existing_file(page)?;
    let caller = journal::agent_caller();
    let open_browser = match (host, &caller) {
        _ if print_only => false,
        (PageHost::Browser, _) | (_, None) => true,
        (PageHost::Auto, Some(agent)) => {
            load_session(&agent.session_id).is_some_and(|session| session.interactive)
        }
    };
    let url = mint_loopback_url(&resolved)?;
    if open_browser {
        loopflow_execution::platform::open_url_checked(&url)
            .with_context(|| format!("Could not open {} in the browser", page.display()))?;
    }
    let origin = caller.map(|agent| agent.origin_lf_process_id);
    if let Err(error) = record_step_page(&resolved, origin) {
        tracing::warn!(%error, "could not record the Run step's review page");
    }
    println!("{url}");
    Ok(())
}

fn record_step_page(page: &Path, origin: Option<LfProcessId>) -> Result<()> {
    if !scratch::is_review_page(page) {
        return Ok(());
    }
    // Direct Flow commands reach page show before journal admission.
    let Some(process) = origin
        .or_else(|| LfProcessId::parse(&std::env::var(journal::LF_EXECUTION_ID_ENV).ok()?).ok())
    else {
        return Ok(());
    };
    let database = store::database_path_from_env()?;
    if !database.try_exists()? {
        return Ok(());
    }
    let sqlite = store::open_sqlite(&database)?;
    let Some(checkout) = sqlite.open_step_checkout(&process)? else {
        return Ok(());
    };
    let root = std::fs::canonicalize(checkout)?;
    if let Some(relative) = page.strip_prefix(root).ok().and_then(Path::to_str) {
        sqlite.record_step_page(&process, relative)?;
    }
    Ok(())
}

pub(super) fn load_session(
    session_id: &loopflow_model::id::LfSessionId,
) -> Option<loopflow_execution::session::LfSession> {
    let store = store::read_existing_registry().ok().flatten()?;
    store.sqlite.session(session_id).ok().flatten()
}

fn is_page_source(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.to_ascii_lowercase().ends_with(".page.html"))
}

pub(crate) fn read_page_file(path: &Path, limit: usize) -> io::Result<Vec<u8>> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > limit as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("expected a regular file no larger than {} MiB", limit >> 20),
        ));
    }
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "file exceeds size limit",
        ));
    }
    Ok(bytes)
}

fn resolve_existing_file(path: &Path) -> Result<PathBuf> {
    let absolute = std::env::current_dir()?.join(path);
    let canonical = std::fs::canonicalize(&absolute)
        .with_context(|| format!("Page not found: {}", path.display()))?;
    if !canonical.is_file() {
        bail!("{} is not a file", path.display());
    }
    Ok(canonical)
}

fn mint_loopback_url(path: &Path) -> Result<String> {
    let mut connection = super::server::connect_or_start()?;
    let answer = connection.request(Operation::Server(ServerOperation::PageUrl {
        path: path.to_path_buf(),
    }))?;
    let reply: PageUrl = serde_json::from_value(answer.result)
        .context("Update the Loopflow server to mint review page URLs")?;
    Ok(reply.url)
}

#[cfg(test)]
mod tests {
    use super::is_page_source;
    use std::path::Path;

    #[test]
    fn rejects_page_source_extension() {
        assert!(is_page_source(Path::new("scratch/ship-review.page.html")));
        assert!(is_page_source(Path::new("scratch/EXPLORE.PAGE.HTML")));
        assert!(!is_page_source(Path::new("scratch/ship-review.html")));
    }
}
