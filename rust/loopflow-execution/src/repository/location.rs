//! A Git common directory carries a locator for its existing planning identity.
//! Ordinary clones do not copy it; remotes and directory names never identify Work.

use std::collections::{BTreeSet, HashMap};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};

use crate::observe;
use crate::repository::{selection, CanonicalRepo};
use loopflow_model::durable::{MachineId, RepositoryId};
use loopflow_model::id::WorkId;
use loopflow_storage::sqlite::{repositories::RepositoryCheckoutRecord, SqliteStore};

const LOCATOR: &str = "loopflow-repository";

pub(crate) fn locator_directory(common: &Path, machine: &MachineId) -> PathBuf {
    common.join("loopflow").join(machine.as_str())
}

pub(crate) fn read_locator(common: &Path) -> Result<Option<RepositoryId>> {
    match fs::read_to_string(common.join(LOCATOR)) {
        Ok(value) => Ok(Some(RepositoryId::parse(value.trim())?)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).context("read repository locator"),
    }
}

pub(crate) fn write_locator(common: &Path, id: &RepositoryId) -> Result<()> {
    fs::create_dir_all(common)?;
    let mut file = tempfile::NamedTempFile::new_in(common)?;
    writeln!(file, "{id}")?;
    file.as_file().sync_all()?;
    file.persist(common.join(LOCATOR))?;
    Ok(())
}

fn invalid(error: impl std::fmt::Display) -> crate::store::StoreError {
    crate::store::StoreError::InvalidData(error.to_string())
}

fn git_locator(repo: &str, machine: &MachineId) -> crate::store::StoreResult<Option<PathBuf>> {
    let root = Path::new(repo);
    // Historical symlink spellings never replace the canonical Git locator.
    if root.canonicalize().ok().as_deref() != Some(root) {
        return Ok(None);
    }
    let common = root.join(".git");
    let common = if common.is_dir() {
        common
    } else if common.is_file() {
        let canonical = crate::repository::discover(root).map_err(invalid)?;
        if canonical.as_path() != root {
            return Ok(None);
        }
        crate::git::worktrees::git_common_dir(root).map_err(invalid)?
    } else {
        return Ok(None);
    };
    Ok(Some(locator_directory(&common, machine)))
}

fn retained_checkout_matches(
    repo: &str,
    retained: &[(String, String)],
) -> crate::store::StoreResult<bool> {
    if retained.is_empty() {
        return Ok(false);
    }
    let Ok(observed) = crate::git::worktrees::list_porcelain(Path::new(repo)) else {
        return Ok(false);
    };
    let canonical = crate::repository::discover(Path::new(repo)).map_err(invalid)?;
    Ok(retained.iter().any(|(path, branch)| {
        let Ok(path) = Path::new(path).canonicalize() else {
            return false;
        };
        path.join(".git").is_file()
            && crate::repository::discover(&path).is_ok_and(|other| other == canonical)
            && observed.iter().any(|(checkout, observed_branch)| {
                checkout.canonicalize().ok().as_ref() == Some(&path)
                    && observed_branch.as_deref() == Some(branch.as_str())
            })
    }))
}

fn lock_locator(common: &Path) -> Result<fs::File> {
    fs::create_dir_all(common)?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(common.join("loopflow-repository.lock"))?;
    fs2::FileExt::lock_exclusive(&lock)?;
    Ok(lock)
}

/// Discover and publish the Git locator outside SQL, then conditionally register it.
/// A locator survives a failed commit so retry retains the same identity.
pub fn ensure_repository(
    store: &SqliteStore,
    repo: &str,
) -> crate::store::StoreResult<RepositoryId> {
    let identity = register(store, repo, None, false)?;
    export_settings(store, Path::new(repo), &identity);
    Ok(identity)
}

pub(crate) fn export_settings(store: &SqliteStore, repo: &Path, identity: &RepositoryId) {
    if let Err(error) = crate::config::files::export_local_settings(store, repo, identity) {
        tracing::warn!(%error, %identity, "kept staged Machine-local settings after a failed export");
    }
}

/// Explicitly select a repository identity, retaining prior IDs as local locators.
pub fn bind_repository(
    store: &SqliteStore,
    repo: &str,
    id: &RepositoryId,
) -> crate::store::StoreResult<()> {
    register(store, repo, Some(id), false).map(|_| ())
}

/// The configured origin, with HTTP credentials left to the Machine doing the clone.
pub fn clone_origin(repo: &Path) -> Option<String> {
    let origin = crate::git::git_stdout(repo, &["config", "--get", "remote.origin.url"]).ok()?;
    without_http_credentials(&origin)
}

fn without_http_credentials(origin: &str) -> Option<String> {
    let origin = origin.trim();
    if origin.is_empty() {
        return None;
    }
    if origin.split_once("://").is_some_and(|(scheme, _)| {
        scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
    }) {
        let mut url = reqwest::Url::parse(origin).ok()?;
        url.set_username("").ok()?;
        url.set_password(None).ok()?;
        url.set_query(None);
        url.set_fragment(None);
        return Some(url.into());
    }
    Some(origin.to_owned())
}

/// Discovery checks main checkouts only. Linked worktrees have a .git file.
fn observed_locator(checkout: &Path, machine: &MachineId) -> Option<RepositoryId> {
    const LIMIT: usize = 128;
    let git = checkout.join(".git");
    let path = locator_directory(&git, machine).join(LOCATOR);
    if !observe::is_dir(&git) || !observe::is_file(&path) {
        return None;
    }
    let (size, bytes) = observe::file_bytes(&path, LIMIT).ok()?;
    if size > LIMIT as u64 {
        return None;
    }
    RepositoryId::parse(std::str::from_utf8(&bytes).ok()?.trim()).ok()
}

pub(crate) fn moved_checkouts<'a>(
    machine: &MachineId,
    home: &Path,
    config: &serde_yaml_ng::Value,
    registrations: impl Iterator<Item = (&'a str, &'a str)>,
    mut seen: BTreeSet<PathBuf>,
) -> Result<HashMap<String, Vec<String>>> {
    let root = selection::discovery_root(config, home)?;
    let entries = selection::discovery_entries(&root)?;
    let mut found = HashMap::<String, Vec<String>>::new();
    // The Git locator may still name an earlier ID at the same saved path.
    let mut addresses = HashMap::new();
    for (id, path) in registrations {
        addresses.insert(id, path);
        if seen.insert(PathBuf::from(path)) {
            seen.extend(observe::try_canonicalize(Path::new(path)).ok().flatten());
        }
    }
    for entry in entries {
        if seen.contains(&entry) {
            continue;
        }
        let Ok(Some(path)) = observe::try_canonicalize(&entry) else {
            continue;
        };
        if !seen.insert(path.clone()) {
            continue;
        }
        let Some(&source) =
            observed_locator(&path, machine).and_then(|id| addresses.get(id.as_str()))
        else {
            continue;
        };
        if let Ok(path) = path.into_os_string().into_string() {
            found.entry(source.to_owned()).or_default().push(path);
        }
    }
    for paths in found.values_mut() {
        paths.sort_unstable();
    }
    Ok(found)
}

pub(crate) fn found_at_suffix(found_at: &[String]) -> String {
    match found_at {
        [] => String::new(),
        [only] => format!(" Found at {only}."),
        [others @ .., last] => format!(" Found at {} and {last}.", others.join(", ")),
    }
}

pub(crate) fn removed_sentence(path: &str) -> String {
    format!("Removed from Repositories ({path}).")
}

pub(crate) fn live_checkout(canonical: Option<&Path>) -> io::Result<Option<CanonicalRepo>> {
    let Some(canonical) = canonical else {
        return Ok(None);
    };
    // An inaccessible marker is not evidence that the checkout is gone.
    if !observe::try_exists(&canonical.join(".git"))? {
        return Ok(None);
    }
    // Git also discovers enclosing repositories and linked worktrees.
    Ok(crate::git::worktrees::main_repo_root(canonical)
        .ok()
        .filter(|root| *root == canonical)
        .map(CanonicalRepo::from_canonical_path))
}

pub(crate) struct CheckoutObservation {
    pub canonical: Option<PathBuf>,
    pub live: io::Result<Option<CanonicalRepo>>,
}

impl CheckoutObservation {
    pub(crate) fn sentence(&self, path: &str) -> String {
        match self.live {
            Ok(Some(_)) => format!("Checkout at {path}."),
            Ok(None) => format!("Checkout missing at {path}."),
            Err(_) => format!("Checkout unreadable at {path}."),
        }
    }
}

pub(crate) fn observe_checkout(path: &str) -> CheckoutObservation {
    match observe::try_canonicalize(Path::new(path)) {
        Ok(canonical) => CheckoutObservation {
            live: live_checkout(canonical.as_deref()),
            canonical,
        },
        Err(error) => CheckoutObservation {
            canonical: None,
            live: Err(error),
        },
    }
}

fn observe_registration(record: &RepositoryCheckoutRecord) -> Option<CheckoutObservation> {
    if record.removed {
        return None;
    }
    record.path.as_deref().map(observe_checkout)
}

pub(crate) fn registered_checkout(record: &RepositoryCheckoutRecord) -> Option<CanonicalRepo> {
    observe_registration(record)?.live.ok().flatten()
}

pub fn checkout_refusal(
    store: Option<&SqliteStore>,
    id: &RepositoryId,
    record: &RepositoryCheckoutRecord,
) -> crate::engine::Error {
    checkout_refusal_in(store, &crate::store::lf_home_dir(), id, record, None)
}

fn checkout_refusal_in(
    store: Option<&SqliteStore>,
    home: &Path,
    id: &RepositoryId,
    record: &RepositoryCheckoutRecord,
    observed: Option<CheckoutObservation>,
) -> crate::engine::Error {
    use crate::engine::{Error, ErrorCode};

    let machine = store
        .and_then(|store| store.saved_local_machine().ok())
        .map(|m| m.id);
    let refusal = |message: String| {
        Error::new(ErrorCode::NotFound, message).with(serde_json::json!({
            "reason": "checkout_missing",
            "repository_id": id,
            "machine_id": machine,
        }))
    };
    let matches = |path: &str| {
        let store = store?;
        let config = crate::config::files::read(&home.join("config.yaml")).ok()?;
        let plans = store.repository_plan_facts().ok()?;
        let addresses = plans
            .iter()
            .map(|plan| (plan.id.as_str(), plan.path.as_str()));
        moved_checkouts(machine.as_ref()?, home, &config, addresses, BTreeSet::new())
            .ok()?
            .remove(path)
    };
    let (standing, action, command, found_at) = match record.path.as_deref() {
        None => (
            "No checkout of this repository on this Machine.".to_owned(),
            "Add repo",
            "bind",
            vec![],
        ),
        Some(path) if record.removed => (removed_sentence(path), "Add repo", "relocate", vec![]),
        Some(path) => {
            let checkout = observed.unwrap_or_else(|| observe_checkout(path));
            let standing = checkout.sentence(path);
            if let Err(error) = &checkout.live {
                return refusal(format!(
                    "{standing} Fix the path or run lf repo --relocate {id} from another checkout."
                ))
                .because(error.to_string());
            }
            let paths = matches(path).unwrap_or_default();
            let action = if paths.is_empty() {
                "Locate…"
            } else {
                "Reconnect"
            };
            (
                standing + &found_at_suffix(&paths),
                action,
                "relocate",
                paths,
            )
        }
    };
    let fix = format!("lf repo --{command} {id}");
    let from = match found_at.as_slice() {
        [] => "the checkout",
        [only] => only,
        _ => "the one to keep",
    };
    let mut message =
        format!("{standing} Choose {action} in Repositories or run {fix} from {from}.");
    if let Some(url) = record
        .remote_url
        .as_deref()
        .filter(|_| found_at.is_empty())
        .and_then(|url| shlex::try_quote(url).ok())
    {
        message.push_str(&format!(
            " To clone it, run git clone {url} and then {fix} from the new checkout."
        ));
    }
    refusal(message)
}

/// Resolve a launch directory without registering, restoring or cloning anything.
pub fn require_checkout(store: &SqliteStore, id: &RepositoryId) -> Result<CanonicalRepo> {
    let record = store.repository_checkout_record(id)?;
    require_registered_checkout(store, id, &record)
}

fn require_registered_checkout(
    store: &SqliteStore,
    id: &RepositoryId,
    record: &RepositoryCheckoutRecord,
) -> Result<CanonicalRepo> {
    let observed = observe_registration(record);
    if let Some(CheckoutObservation {
        live: Ok(Some(repo)),
        ..
    }) = observed
    {
        return Ok(repo);
    }
    Err(checkout_refusal_in(
        Some(store),
        &crate::store::lf_home_dir(),
        id,
        record,
        observed,
    )
    .into())
}

pub fn task_checkout(store: &SqliteStore, id: &WorkId) -> Result<CanonicalRepo> {
    use crate::engine::{Error, ErrorCode};
    let task = store
        .task(id)?
        .ok_or_else(|| Error::new(ErrorCode::NotFound, format!("Work {id} was not found")))?;
    require_checkout(store, &task.repository_id)
}

/// Only explicit arrival with an origin may restore a removed registration.
pub fn checkout_of(
    store: &SqliteStore,
    repository: &RepositoryId,
    origin: Option<&str>,
) -> Result<PathBuf> {
    let record = store.repository_checkout_record(repository)?;
    let Some(origin) = origin.filter(|_| record.removed || record.path.is_none()) else {
        let repo = require_registered_checkout(store, repository, &record)?;
        return Ok(repo.as_path().to_owned());
    };
    if let Some(repo) = record
        .path
        .as_deref()
        .and_then(|path| observe_checkout(path).live.ok().flatten())
    {
        reconcile(store, &repo, None, Some(repository))?;
        return Ok(repo.as_path().to_owned());
    }
    prepare_arrival(
        store,
        repository,
        origin,
        &crate::repo::checkouts_root()?,
        record.removed,
    )
}

fn prepare_arrival(
    store: &SqliteStore,
    repository: &RepositoryId,
    origin: &str,
    root: &Path,
    removed: bool,
) -> Result<PathBuf> {
    let name = origin
        .trim_end_matches('/')
        .rsplit(['/', ':'])
        .next()
        .map(|name| name.trim_end_matches(".git"))
        .filter(|name| !matches!(*name, "" | "." | ".."))
        .ok_or_else(|| anyhow!("cannot name a checkout for {origin}"))?;
    let path = root.join(name);
    if !path.exists() {
        fs::create_dir_all(root)?;
        // A failed or interrupted clone leaves the destination free for retry.
        let staging = tempfile::tempdir_in(root)?;
        let output = crate::os_process::bounded_output(
            Command::new("git")
                .current_dir(root)
                .env("GIT_TERMINAL_PROMPT", "0")
                .args(["clone", "-q", "--", origin])
                .arg(staging.path()),
            Duration::from_secs(60),
        )
        .with_context(|| format!("clone {origin}"))?;
        anyhow::ensure!(
            output.status.success(),
            "could not clone {origin}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
        if let Err(error) = fs::rename(staging.path(), &path) {
            // Another preparation may have installed the checkout while Git ran.
            if !path.is_dir() {
                return Err(error)
                    .with_context(|| format!("install checkout at {}", path.display()));
            }
        }
    }

    let path = path.canonicalize()?;
    let repo = path.to_string_lossy();
    let machine = crate::store::machines::local_machine(store)?.id;
    let common = git_locator(&repo, &machine)?.ok_or_else(|| {
        anyhow!(
            "{} is occupied; choose a checkout for repository {repository}",
            path.display()
        )
    })?;
    let _lock = lock_locator(&common)?;
    // Use the same lock as explicit binds and local Work creation, including
    // when a previous registration wrote the locator but could not commit SQL.
    let selected = store.repository_id(&repo)?;
    let locator = read_locator(&common)?;
    for existing in selected.iter().chain(locator.iter()) {
        anyhow::ensure!(
            existing == repository,
            "{} already has repository {existing}; to share its plan, run `lf repo --bind {existing}` on the Machine naming this hub",
            path.display()
        );
    }
    if locator.is_none() && selected.is_none() {
        anyhow::ensure!(
            clone_origin(&path).is_some_and(|saved| without_http_credentials(origin).as_ref() == Some(&saved)),
            "{} has a different origin; choose the checkout of repository {repository} and run `lf repo --bind {repository}` there",
            path.display()
        );
    }
    if removed {
        let checkout = live_checkout(Some(&path))
            .ok()
            .flatten()
            .ok_or_else(|| anyhow!("{} is not a main checkout", path.display()))?;
        reconcile_locked(store, &checkout, None, Some(repository), &machine, &common)?;
    } else {
        register(store, &repo, Some(repository), true)?;
    }
    Ok(path)
}

#[derive(Debug)]
pub(crate) struct PreparedRegistration {
    pub inputs: loopflow_storage::sqlite::repositories::RepositoryRegistration,
    pub id: RepositoryId,
    _lock: Option<fs::File>,
}

fn register(
    store: &SqliteStore,
    repo: &str,
    bind: Option<&RepositoryId>,
    locked: bool,
) -> crate::store::StoreResult<RepositoryId> {
    let root = Path::new(repo);
    let remote = (bind.is_none() && root.join(".git").exists())
        .then(|| clone_origin(root))
        .flatten();
    loop {
        let prepared = prepare_registration(store, repo, bind, locked)?;
        if crate::ops::work::register_repository(
            store,
            repo,
            &prepared.inputs,
            &prepared.id,
            bind.is_some(),
            remote.as_deref(),
        )? {
            return Ok(prepared.id);
        }
    }
}

/// Acquire the locator without committing a row: Wave creation keeps registration
/// in its own transaction. The locator and its lock survive until that write ends.
pub(crate) fn prepare_registration(
    store: &SqliteStore,
    repo: &str,
    bind: Option<&RepositoryId>,
    locked: bool,
) -> crate::store::StoreResult<PreparedRegistration> {
    loop {
        let inputs = store.repository_registration(repo)?;
        let common = git_locator(repo, &inputs.machine)?;
        let _lock = common
            .as_deref()
            .filter(|_| !locked)
            .map(lock_locator)
            .transpose()
            .map_err(invalid)?;
        if store.repository_registration(repo)? != inputs {
            continue;
        }
        let locator = common
            .as_deref()
            .map(read_locator)
            .transpose()
            .map_err(invalid)?
            .flatten();
        let id = match bind {
            Some(id) => id.clone(),
            None => match &inputs.selected {
                Some(id) => {
                    if common.is_some()
                        && locator.is_none()
                        && !retained_checkout_matches(repo, &inputs.checkouts)?
                    {
                        return Err(invalid(format!(
                            "{repo} retains repository {id} but has no Git locator; establish the original checkout with `lf repo --bind {id}`, or recover the moved checkout with `lf repo --relocate {id}`"
                        )));
                    }
                    if locator
                        .as_ref()
                        .is_some_and(|id| !inputs.identities.contains(id))
                    {
                        return Err(invalid(format!(
                                "Git locator conflicts with retained Work. If this is the original checkout, run `lf repo --bind {id}`"
                            )));
                    }
                    id.clone()
                }
                None => locator.clone().unwrap_or_else(RepositoryId::new),
            },
        };
        // Check a locator registered at another address before publishing anything.
        if store.repository_path(&id)?.is_some_and(|path| path != repo) {
            return Err(invalid(format!(
                "repository identity {id} already locates another local checkout. If that checkout moved here, run `lf repo --relocate {id}`"
            )));
        }
        if let Some(common) = &common {
            // A selected identity can retain an older, valid local locator.
            if bind.is_some() || locator.is_none() {
                write_locator(common, &id).map_err(invalid)?;
            }
        }
        return Ok(PreparedRegistration { inputs, id, _lock });
    }
}

#[derive(Debug)]
pub struct Reconciled {
    pub id: RepositoryId,
    pub moved_from: Option<PathBuf>,
}

/// Register or reconnect a repository. `relocate` is explicit recovery for a
/// directory moved before its locator was recorded.
pub fn reconcile(
    store: &SqliteStore,
    repo: &CanonicalRepo,
    bind: Option<&RepositoryId>,
    relocate: Option<&RepositoryId>,
) -> Result<Reconciled> {
    let common = crate::git::worktrees::git_common_dir(repo.as_path())?;
    let machine = crate::store::machines::local_machine(store)?.id;
    let common = locator_directory(&common, &machine);
    let _lock = lock_locator(&common)?;
    reconcile_locked(store, repo, bind, relocate, &machine, &common)
}

fn reconcile_locked(
    store: &SqliteStore,
    repo: &CanonicalRepo,
    bind: Option<&RepositoryId>,
    relocate: Option<&RepositoryId>,
    machine: &MachineId,
    common: &Path,
) -> Result<Reconciled> {
    let mut moved_from = None;
    let locator = read_locator(common)?;
    let destination = repo.to_string();
    if locator.is_none()
        && bind.is_none()
        && relocate.is_none()
        && store.repository_id(&destination)?.is_some()
    {
        return Ok(Reconciled {
            id: register(store, &destination, None, true)?,
            moved_from,
        });
    }
    if let Some(id) = relocate.or(locator.as_ref()).filter(|_| bind.is_none()) {
        if let Some(source) = store.repository_path(id)? {
            let at_source = |other: &RepositoryId| -> Result<bool> {
                Ok(other == id || store.repository_path(other)?.as_ref() == Some(&source))
            };
            if let Some(other) = &locator {
                anyhow::ensure!(
                    at_source(other)?,
                    "this Git directory already retains {other}; no Work was moved"
                );
            }
            if source != destination {
                if let Ok(current) = crate::repository::discover(Path::new(&source)) {
                    if current != *repo {
                        let source_locator =
                            crate::git::worktrees::git_common_dir(current.as_path())
                                .ok()
                                .map(|common| read_locator(&locator_directory(&common, machine)))
                                .transpose()?
                                .flatten();
                        match source_locator {
                            Some(other) if at_source(&other)? => return Err(anyhow!("repository {id} still locates the Git directory at {source}; a copy cannot replace its retained Work")),
                            None if relocate.is_none() => return Err(anyhow!("the old address {source} is occupied without a Git locator; for a verified move, run `lf repo --relocate {id}` from its new location")),
                            _ => {}
                        }
                    }
                }
                // Repair Git first. If SQLite cannot commit, retry repeats this
                // idempotent operation against the same common directory.
                let nested = crate::git::worktrees::list_porcelain(repo.as_path())?
                    .into_iter()
                    .filter_map(|(path, _)| {
                        path.strip_prefix(&source)
                            .ok()
                            .map(|relative| repo.as_path().join(relative))
                    })
                    .filter(|path| path != repo.as_path() && path.join(".git").is_file())
                    .collect::<Vec<_>>();
                let repaired = Command::new("git")
                    .current_dir(repo.as_path())
                    .args(["worktree", "repair"])
                    .args(nested)
                    .output()?;
                anyhow::ensure!(
                    repaired.status.success(),
                    "repair moved repository worktrees: {}",
                    String::from_utf8_lossy(&repaired.stderr)
                );
                moved_from = Some(source.into());
            }
            // Restoring a forgotten checkout in place needs no Git repair.
            store.relocate_repository(id, &destination)?;
        } else if relocate.is_some() {
            return Err(anyhow!(
                "repository {id} has no retained local Work to relocate"
            ));
        } else {
            if let Some(existing) = store.repository_id(&destination)? {
                return Err(anyhow!("Git locator {id} conflicts with retained repository {existing}; use `lf repo --bind {existing}` only after checking this checkout"));
            }
            register(store, &destination, Some(id), true)?;
        }
    }
    if let Some(id) = bind {
        register(store, &destination, Some(id), true)?;
    }
    let selected = match store.repository_id(&destination)? {
        Some(id) => id,
        // An unselected peer locator can be the only retained identity.
        // Explicit recovery must select it even before Git has a locator.
        None => register(store, &destination, relocate, true)?,
    };
    if locator.as_ref() != Some(&selected) {
        write_locator(common, &selected)?;
    }
    Ok(Reconciled {
        id: selected,
        moved_from,
    })
}

/// Ordinary reads reconnect enrolled directories and enroll retained identities
/// witnessed by linked Task checkouts. They never invent an identity.
pub fn reconnect_current() -> Result<()> {
    // Most commands are unrelated to relocation. Inspect only the enclosing
    // Git locator before adding any Git subprocesses or database reads.
    let cwd = std::env::current_dir()?;
    let Some(git) = cwd
        .ancestors()
        .map(|path| path.join(".git"))
        .find(|path| path.exists())
    else {
        return Ok(());
    };
    let common = if git.is_dir() {
        git
    } else {
        let text = fs::read_to_string(&git)?;
        let Some(directory) = text.trim().strip_prefix("gitdir: ") else {
            return Ok(());
        };
        let directory = git.parent().expect("Git file has parent").join(directory);
        match fs::read_to_string(directory.join("commondir")) {
            Ok(relative) => directory.join(relative.trim()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => directory,
            Err(error) => return Err(error).context("read Git common directory"),
        }
    };
    let Some(store) = crate::store::read_existing_registry()? else {
        return Ok(());
    };
    let root = common.canonicalize()?.parent().map(Path::to_path_buf);
    let common = locator_directory(
        &common,
        &crate::store::machines::local_machine(&store.sqlite)?.id,
    );
    let locator = read_locator(&common)?;
    let registered = locator
        .as_ref()
        .map(|id| store.sqlite.repository_path(id))
        .transpose()?
        .flatten();
    if registered.as_deref().map(Path::new) == root.as_deref() && registered.is_some() {
        return Ok(());
    }
    let Some(repo) = crate::repository::current()? else {
        return Ok(());
    };
    let needs_enrollment =
        locator.is_none() && store.sqlite.repository_id(&repo.to_string())?.is_some();
    if needs_enrollment || registered.is_some_and(|path| path != repo.to_string()) {
        let store = crate::runtime::block_on(crate::store::open_store(
            &crate::store::storage_config_from_env()?,
        ))?;
        reconcile(&store.sqlite, &repo, None, None)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{bind_repository, ensure_repository, git_locator, read_locator, reconcile};

    use loopflow_model::durable::RepositoryId;
    use loopflow_test_support::TestRepo;

    #[test]
    fn live_checkout_requires_a_main_checkout_at_the_resolved_path() {
        use super::{live_checkout, observe_checkout};
        use std::{fs, os::unix::fs::symlink};

        let repo = TestRepo::new();
        let root = repo.path().canonicalize().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        fs::create_dir(base.join("empty")).unwrap();
        fs::write(base.join("file"), "occupied").unwrap();
        fs::create_dir_all(base.join("incomplete/.git")).unwrap();
        fs::create_dir(root.join("child")).unwrap();
        symlink(&root, base.join("alias")).unwrap();
        symlink("empty", base.join("other")).unwrap();

        let linked = repo.create_named_worktree("linked");
        let before = crate::observe::thread_spawns();
        for path in [
            base.join("missing"),
            base.join("empty"),
            base.join("file"),
            base.join("incomplete"),
            base.join("other"),
            root.join("child"),
            linked,
        ] {
            let canonical = crate::observe::try_canonicalize(&path).unwrap();
            assert!(
                live_checkout(canonical.as_deref()).unwrap().is_none(),
                "{}",
                path.display()
            );
        }
        let alias = base.join("alias");
        assert_eq!(
            observe_checkout(alias.to_str().unwrap())
                .live
                .unwrap()
                .unwrap()
                .as_path(),
            root
        );
        assert_eq!(crate::observe::thread_spawns(), before);
    }

    #[test]
    fn checkout_missing_lists_copies_with_an_earlier_locator_and_falls_back_without_a_scan() {
        use super::{checkout_refusal_in, locator_directory, write_locator};
        use std::fs;

        let home = tempfile::tempdir().unwrap();
        let root = home.path().canonicalize().unwrap();
        let store = crate::store::opening::open_ephemeral(&root.join("store.db")).unwrap();
        let saved = root.join("old");
        let saved = saved.to_str().unwrap();
        let id = ensure_repository(&store, saved).unwrap();
        let earlier = RepositoryId::new();
        assert!(store.locate_repository(saved, &earlier).unwrap());
        let machine = store.saved_local_machine().unwrap().id;
        let mut record = store.repository_checkout_record(&id).unwrap();
        record.remote_url = Some("git@github.com:acme/payments.git".into());
        let refusal = || checkout_refusal_in(Some(&store), &root, &id, &record, None);
        let config = root.join("config.yaml");
        fs::write(&config, "repo_root: src\n").unwrap();
        let unavailable = refusal().sentence.unwrap();
        assert!(unavailable.contains("Choose Locate…"));
        assert!(unavailable.contains("git clone"));

        let a = root.join("src/a");
        let b = root.join("src/b");
        for path in [&b, &a] {
            let directory = locator_directory(&path.join(".git"), &machine);
            fs::create_dir_all(&directory).unwrap();
            write_locator(&directory, &earlier).unwrap();
        }
        let before = crate::observe::thread_spawns();
        assert_eq!(
            refusal().sentence.unwrap(),
            format!(
                "Checkout missing at {saved}. Found at {} and {}. Choose Reconnect in Repositories or run lf repo --relocate {id} from the one to keep.",
                a.display(), b.display()
            )
        );
        assert_eq!(crate::observe::thread_spawns(), before);
        assert_eq!(store.repository_path(&id).unwrap().as_deref(), Some(saved));

        // The same copies and clone URL are irrelevant when the saved path is unreadable.
        std::os::unix::fs::symlink(saved, saved).unwrap();
        let cache = std::sync::Arc::new(crate::observe::Cache::default());
        let (message, dependencies) = cache.capture(refusal);
        let error = fs::canonicalize(saved).unwrap_err();
        assert_eq!(message.machine, Some(error.to_string()));
        assert_eq!(message.sentence.unwrap(), format!(
            "Checkout unreadable at {saved}. Fix the path or run lf repo --relocate {id} from another checkout."
        ));
        assert_eq!(crate::observe::thread_spawns(), before);
        fs::remove_dir_all(&a).unwrap();
        cache.refresh_all();
        assert!(!dependencies.changed());
    }

    #[test]
    fn checkout_missing_distinguishes_absent_moved_and_removed() {
        use super::{checkout_of, require_checkout};
        use crate::engine::{Error, ErrorCode};

        let home = tempfile::tempdir().unwrap();
        let store = crate::store::opening::open_ephemeral(&home.path().join("store.db")).unwrap();
        let refusal = |id: &RepositoryId| {
            let error = require_checkout(&store, id)
                .unwrap_err()
                .downcast::<Error>()
                .unwrap();
            assert_eq!(error.code, ErrorCode::NotFound);
            assert_eq!(
                error.data,
                Some(serde_json::json!({
                    "reason": "checkout_missing",
                    "repository_id": id,
                    "machine_id": store.saved_local_machine().unwrap().id,
                }))
            );
            assert!(error.machine.is_none());
            error.sentence.unwrap()
        };
        let absent = RepositoryId::new();
        let message = refusal(&absent);
        assert!(message.contains(&format!("lf repo --bind {absent}")));
        assert!(!message.contains("git clone"));

        let checkout = TestRepo::new();
        let path = checkout.path().canonicalize().unwrap();
        let saved = path.to_str().unwrap();
        let origin = checkout.path().to_str().unwrap();
        let id = ensure_repository(&store, saved).unwrap();
        assert_eq!(require_checkout(&store, &id).unwrap().as_path(), path);
        let moved = home.path().join("moved");
        std::fs::rename(&path, &moved).unwrap();
        let message = refusal(&id);
        assert_eq!(
            checkout_of(&store, &id, Some(origin))
                .unwrap_err()
                .to_string(),
            message
        );
        std::fs::create_dir(&path).unwrap();
        assert_eq!(refusal(&id), message);
        assert!(store.remove_registration(saved).unwrap());
        let removed = refusal(&id);
        assert!(removed.contains("Removed from Repositories"));
        assert!(removed.contains("Add repo"));
        std::fs::remove_dir(&path).unwrap();
        assert_eq!(refusal(&id), removed);
        std::fs::rename(&moved, &path).unwrap();
        assert_eq!(
            checkout_of(&store, &id, None).unwrap_err().to_string(),
            removed
        );
        assert_eq!(store.repository_path(&id).unwrap().as_deref(), Some(saved));
        assert_eq!(checkout_of(&store, &id, Some(origin)).unwrap(), path);
        assert_eq!(require_checkout(&store, &id).unwrap().as_path(), path);
    }

    #[test]
    fn arrival_reattaches_a_clone_to_removed_work() {
        let home = tempfile::tempdir().unwrap();
        let store = crate::store::opening::open_ephemeral(&home.path().join("store.db")).unwrap();
        let old = home.path().join("old");
        let saved = old.to_str().unwrap();
        let id = ensure_repository(&store, saved).unwrap();
        assert!(store.remove_registration(saved).unwrap());
        let origin = TestRepo::new();
        let root = home.path().join("checkouts");
        let path =
            super::prepare_arrival(&store, &id, origin.path().to_str().unwrap(), &root, true)
                .unwrap();
        assert!(path.starts_with(root.canonicalize().unwrap()));
        assert_eq!(
            store.repository_id(path.to_str().unwrap()).unwrap(),
            Some(id.clone())
        );
        assert_eq!(
            super::require_checkout(&store, &id).unwrap().as_path(),
            path
        );
        let common = git_locator(
            path.to_str().unwrap(),
            &crate::store::machines::local_machine(&store).unwrap().id,
        )
        .unwrap()
        .unwrap();
        assert_eq!(read_locator(&common).unwrap(), Some(id));
    }

    #[test]
    fn reconcile_restores_a_forgotten_checkout_at_its_original_path() {
        let home = tempfile::tempdir().unwrap();
        let store = crate::store::opening::open_ephemeral(&home.path().join("store.db")).unwrap();
        let checkout = TestRepo::new();
        let repo = crate::repository::discover(checkout.path()).unwrap();
        let id = reconcile(&store, &repo, None, None).unwrap().id;
        let moved = home.path().join("moved");
        for requested in [Some(&id), None] {
            std::fs::rename(repo.as_path(), &moved).unwrap();
            assert!(store.remove_registration(&repo.to_string()).unwrap());
            std::fs::rename(&moved, repo.as_path()).unwrap();
            assert_eq!(reconcile(&store, &repo, None, requested).unwrap().id, id);
            assert!(store.repository_plan_facts().unwrap()[0]
                .removed_at
                .is_none());
        }
    }

    #[test]
    fn registration_retry_reuses_the_locator_published_before_a_failed_commit() {
        let home = tempfile::tempdir().unwrap();
        let repo = TestRepo::new();
        let path = repo.path().canonicalize().unwrap();
        let path = path.to_str().unwrap();
        let store = crate::store::opening::open_ephemeral(&home.path().join("store.db")).unwrap();
        store
            .conn
            .lock()
            .unwrap()
            .execute_batch(
                "CREATE TEMP TRIGGER fail_registration BEFORE INSERT ON repository_plans
             BEGIN SELECT RAISE(ABORT,'registration failed'); END;",
            )
            .unwrap();
        assert!(ensure_repository(&store, path).is_err());
        assert!(store.repository_id(path).unwrap().is_none());
        let directory = git_locator(path, &store.repository_registration(path).unwrap().machine)
            .unwrap()
            .unwrap();
        let original = read_locator(&directory).unwrap().unwrap();
        store
            .conn
            .lock()
            .unwrap()
            .execute_batch("DROP TRIGGER fail_registration")
            .unwrap();
        assert_eq!(ensure_repository(&store, path).unwrap(), original);
        assert_eq!(read_locator(&directory).unwrap(), Some(original));
    }

    #[test]
    fn failed_wave_creation_keeps_registration_in_the_wave_transaction() {
        use crate::work::wave::Wave;
        use loopflow_model::id::WaveId;

        let home = tempfile::tempdir().unwrap();
        let repo = TestRepo::new();
        let path = repo.path().canonicalize().unwrap();
        let path = path.to_str().unwrap();
        let store = crate::store::opening::open_ephemeral(&home.path().join("store.db")).unwrap();
        let invalid = Wave::new(WaveId::new(), "invalid/name".into(), path.into());
        assert!(crate::work::wave::bootstrap::upsert_wave(&store, &invalid).is_err());
        assert!(store.repository_id(path).unwrap().is_none());
        let directory = git_locator(path, &store.repository_registration(path).unwrap().machine)
            .unwrap()
            .unwrap();
        let original = read_locator(&directory).unwrap().unwrap();
        crate::work::wave::bootstrap::upsert_wave(
            &store,
            &Wave::new(WaveId::new(), "valid".into(), path.into()),
        )
        .unwrap();
        assert_eq!(store.repository_id(path).unwrap(), Some(original));
    }

    #[test]
    fn changed_registration_inputs_cannot_replace_a_later_binding() {
        let home = tempfile::tempdir().unwrap();
        let store = crate::store::opening::open_ephemeral(&home.path().join("store.db")).unwrap();
        let inputs = store.repository_registration("/repo").unwrap();
        let later = RepositoryId::new();
        bind_repository(&store, "/repo", &later).unwrap();
        assert!(!store
            .register_repository("/repo", &inputs, &RepositoryId::new(), false, None)
            .unwrap());
        assert_eq!(ensure_repository(&store, "/repo").unwrap(), later);
    }

    #[test]
    fn registration_uses_indexed_checkout_evidence_and_an_unchanged_identity_only_reads() {
        use loopflow_storage::query_plans::{assert_no_empty_writes, growing_scans, statements};

        let home = tempfile::tempdir().unwrap();
        let store = crate::store::opening::open_ephemeral(&home.path().join("store.db")).unwrap();
        let id = ensure_repository(&store, "/repo").unwrap();
        let history = ensure_repository(&store, "/history").unwrap();
        store
            .conn
            .lock()
            .unwrap()
            .execute_batch(&format!(
                "WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<10000)
             INSERT INTO tasks(id,repository_id,issue_identifier,created_at)
             SELECT printf('task_%032x',x),'{history}',printf('H-%d',x),1 FROM n;
             INSERT INTO workspaces(work_id,repo_id,path,branch)
             SELECT id,repository_id,'/history/' || id,'main' FROM tasks WHERE repository_id='{history}';"
            ))
            .unwrap();
        let traced = statements(&store, || {
            assert_no_empty_writes(&store, || {
                assert_eq!(ensure_repository(&store, "/repo").unwrap(), id);
                store.repository_checkout_record(&id).unwrap();
            });
        });
        let scans = growing_scans(&store, &traced);
        assert!(scans.is_empty(), "{}", scans.join("\n"));
    }

    #[test]
    fn concurrent_registration_retains_one_locator_and_one_identity() {
        let home = tempfile::tempdir().unwrap();
        let repo = TestRepo::new();
        let path = repo.path().canonicalize().unwrap();
        let path = path.to_str().unwrap();
        let first = crate::store::opening::open_ephemeral(&home.path().join("store.db")).unwrap();
        let second = crate::store::opening::open_ephemeral(&home.path().join("store.db")).unwrap();
        let start = std::sync::Barrier::new(2);
        let ids = std::thread::scope(|scope| {
            let other = scope.spawn(|| {
                start.wait();
                ensure_repository(&second, path).unwrap()
            });
            start.wait();
            let id = ensure_repository(&first, path).unwrap();
            (id, other.join().unwrap())
        });
        assert_eq!(ids.0, ids.1);
        let directory = git_locator(path, &first.repository_registration(path).unwrap().machine)
            .unwrap()
            .unwrap();
        assert_eq!(read_locator(&directory).unwrap(), Some(ids.0));
    }
}
