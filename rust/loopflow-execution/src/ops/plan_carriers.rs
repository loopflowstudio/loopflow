//! When the Machine exchanges a repository’s plan with its hub.
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Result};

use loopflow_model::durable::{RepositoryId, TaskId};
use loopflow_storage::sqlite::plan_carriers::CarrierScope;
use loopflow_storage::sqlite::planning_scope_checks::ScopeCheck;
use loopflow_storage::sqlite::SqliteStore;

use super::plan_hub::Why;

pub fn scope(repo: &str) -> CarrierScope {
    use crate::config::TrackerConfig;
    match crate::config::load_planning_transport(Path::new(repo)) {
        Ok(Some(TrackerConfig::Linear { .. } | TrackerConfig::Asana { .. })) | Err(_) => {
            CarrierScope::LoopflowOnly
        }
        Ok(_) => CarrierScope::Full,
    }
}

fn exchange(store: &SqliteStore, repo: &str, until: Option<Instant>) -> Result<()> {
    super::plan_hub::exchange(store, repo, until.map_or(Why::Asked, Why::Read))
}

/// Repositories with an open claim on this Machine, each checkout once.
pub(super) fn owned_repositories(store: &SqliteStore) -> Result<BTreeSet<String>> {
    let machine = store.saved_local_machine()?;
    Ok(store
        .held_planning_scope(&machine.id)?
        .repositories
        .into_values()
        .map(|(_, repo)| repo)
        .collect())
}

/// Background exchanges share an attempt across the server and Graphs.
pub(super) async fn poll_owned(
    store: &crate::store::Store,
    repo: &str,
    window: i64,
) -> Result<Option<i64>> {
    if !Path::new(repo).is_dir() || super::plan_hub::hub(&store.sqlite)?.is_none() {
        return Ok(None);
    }
    let now = unix_secs(SystemTime::now());
    let scope = format!("plan:{repo}");
    if let ScopeCheck::Recent { attempted_at } =
        store.sqlite.begin_scope_check(&scope, now, window)?
    {
        return Ok(Some(attempted_at));
    }
    if let Err(error) = read(store, repo).await {
        tracing::debug!(%repo, error = %format!("{error:#}"), "owned plan exchange pending");
    }
    Ok(Some(now))
}

/// Exchange the repository’s records with the hub.
pub async fn sync(store: &crate::store::Store, repo: &str) -> Result<()> {
    sync_until(store, repo, None).await
}

/// Report a carrier failure alongside the tracker command's own result.
pub fn report_pending(exchange: Result<()>) {
    if let Err(error) = exchange {
        crate::journal::request::diagnostic(format_args!(
            "Plan carrier sync is pending. See `lf repo tracker`. {error:#}"
        ));
    }
}

async fn sync_until(store: &crate::store::Store, repo: &str, until: Option<Instant>) -> Result<()> {
    on_thread(store, repo, move |store, repo| exchange(store, repo, until)).await
}

/// A bounded exchange riding on a provider exit.
pub(crate) async fn read(store: &crate::store::Store, repo: &str) -> Result<()> {
    let until = Instant::now() + WAIT;
    on_thread(store, repo, move |store, repo| {
        super::plan_hub::exchange(store, repo, Why::Read(until))
    })
    .await
}

/// Run a carrier exchange on a blocking thread.
pub(super) async fn on_thread(
    store: &crate::store::Store,
    repo: &str,
    carry: impl FnOnce(&SqliteStore, &str) -> Result<()> + Send + 'static,
) -> Result<()> {
    let (sqlite, repo) = (store.sqlite.clone(), repo.to_owned());
    crate::journal::request::spawn_blocking(move || carry(&sqlite, &repo)).await?
}

/// After a save, give the hub a bounded turn to take it.
pub async fn send(store: &crate::store::Store, repo: &str) -> Result<()> {
    let until = Instant::now() + WAIT;
    on_thread(store, repo, move |store, repo| {
        super::plan_hub::exchange(store, repo, Why::Save(until))
    })
    .await
}

/// How long a save, a claim, a first read or a read nobody asked for waits on
/// the carriers.
pub(super) const WAIT: Duration = Duration::from_secs(5);

/// Before this Machine claims `task`, which nobody owns as far as it has
/// seen: [`look_first`], so a claim already made elsewhere is read. Whichever
/// claim was first holds once they meet.
pub(crate) async fn before_claim(store: &crate::store::Store, repo: &Path, task: &TaskId) {
    if matches!(store.sqlite.task_owned(task), Ok(false)) {
        look_first(store, repo).await;
    }
}

/// Before this Machine makes something another may have made already (a
/// claim, a Wave of some name): one exchange by each carrier, so theirs is
/// read first. A carrier that fails or is stopped at [`WAIT`] leaves the
/// command to go ahead.
pub(crate) async fn look_first(store: &crate::store::Store, repo: &Path) {
    let repo = repo.to_string_lossy();
    went_on(
        &repo,
        sync_until(store, &repo, Some(Instant::now() + WAIT)).await,
    );
}

/// How long an offline first read waits before trying again on a later read.
const FIRST_READ_COOLDOWN_SECS: i64 = 60;

/// Read a bound repository’s plan on its first local listing.
pub async fn before_first_read(directory: &Path) {
    if crate::journal::request::active() {
        return;
    }
    let Ok(repo) = crate::repository::discover(directory).map(|r| r.to_string()) else {
        return;
    };
    let Ok(Some(store)) = carried_store() else {
        return;
    };
    let until = Instant::now() + WAIT;
    let read = first_read_at(&store, &repo, until, unix_secs(SystemTime::now())).await;
    went_on(&repo, read);
}

fn unix_secs(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

async fn first_read_at(store: &SqliteStore, repo: &str, until: Instant, now: i64) -> Result<()> {
    let Some(hub) = super::plan_hub::hub(store)? else {
        return Ok(());
    };
    if store.repository_id(repo)?.is_none() {
        return Ok(());
    }
    if let Some(held) = store
        .plan_carrier(repo)?
        .filter(|held| held.peer == hub.id.as_str() && held.scope == scope(repo))
    {
        if held.has_read() {
            return Ok(());
        }
        if held.error.is_some() {
            let scope = format!("plan-first-read:{repo}");
            if matches!(
                store.begin_scope_check(&scope, now, FIRST_READ_COOLDOWN_SECS)?,
                ScopeCheck::Recent { .. }
            ) {
                return Ok(());
            }
        }
    }
    let (store, repo) = (store.clone(), repo.to_owned());
    crate::journal::request::spawn_blocking(move || {
        super::plan_hub::exchange(&store, &repo, Why::Read(until))
    })
    .await?
}

fn carried_store() -> Result<Option<SqliteStore>> {
    let path = crate::store::default_db_path();
    if !path.exists() {
        return Ok(None);
    }
    Ok(Some(crate::store::open_sqlite(&path)?))
}

/// A command that read the plan first goes on without it.
fn went_on(repo: &str, exchanged: Result<()>) {
    if let Err(error) = exchanged {
        tracing::debug!(%repo, error = %format!("{error:#}"), "going on without the plan exchange");
    }
}

/// After a command on this Machine's server answers: one exchange for its
/// repository. Commands arriving while one runs, or within [`QUIET`] of the
/// last, are debounced *before* spawning a task or opening a store.
/// A saved note must be sent even if a read just finished exchanging this plan.
pub fn after_command(directory: PathBuf, saved_memory: bool) {
    let Ok(repo) = crate::repository::discover(&directory).map(|r| r.to_string()) else {
        return;
    };
    {
        let mut turns = TURNS.lock().expect("plan turns are never poisoned");
        let turn = turns.entry(repo.clone()).or_default();
        if turn.running {
            turn.again = true;
            return;
        }
        if !saved_memory && turn.finished.is_some_and(|at| at.elapsed() < QUIET) {
            return;
        }
        turn.running = true;
    }
    crate::runtime::handle().spawn_blocking(move || {
        if let Err(error) = exchange_after_command(&repo) {
            tracing::debug!(error = %format!("{error:#}"), "plan exchange after a command failed");
        }
    });
}

const QUIET: Duration = Duration::from_secs(5);

#[derive(Debug, Default)]
struct Turn {
    running: bool,
    again: bool,
    finished: Option<Instant>,
}

static TURNS: Mutex<BTreeMap<String, Turn>> = Mutex::new(BTreeMap::new());

fn exchange_after_command(repo: &str) -> Result<()> {
    struct FinishGuard<'a> {
        repo: &'a str,
        completed: bool,
    }
    impl Drop for FinishGuard<'_> {
        fn drop(&mut self) {
            if !self.completed {
                let mut turns = TURNS.lock().expect("plan turns are never poisoned");
                let turn = turns.entry(self.repo.to_owned()).or_default();
                turn.running = false;
                turn.again = false;
                turn.finished = Some(Instant::now());
            }
        }
    }
    let mut guard = FinishGuard {
        repo,
        completed: false,
    };
    let Some(store) = carried_store()? else {
        return Ok(());
    };
    loop {
        let result = exchange(&store, repo, None);
        let mut turns = TURNS.lock().expect("plan turns are never poisoned");
        let turn = turns.entry(repo.to_owned()).or_default();
        if std::mem::take(&mut turn.again) && result.is_ok() {
            continue;
        }
        turn.running = false;
        turn.finished = Some(Instant::now());
        guard.completed = true;
        return result;
    }
}

/// One hub exchange per repository at a
/// time, across processes; the next reads what this one wrote. Waits for the
/// one running, until `until` when that is given.
pub(super) fn lock(
    store: &SqliteStore,
    carrier: &str,
    repository: &RepositoryId,
    until: Option<Instant>,
) -> Result<std::fs::File> {
    let path = store
        .home_dir()?
        .join("locks")
        .join(carrier)
        .join(format!("{repository}.lock"));
    std::fs::create_dir_all(path.parent().expect("a lock path has a parent"))?;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)?;
    let Some(until) = until else {
        fs2::FileExt::lock_exclusive(&file)?;
        return Ok(file);
    };
    loop {
        match fs2::FileExt::try_lock_exclusive(&file) {
            Ok(()) => return Ok(file),
            Err(error) if error.kind() != std::io::ErrorKind::WouldBlock => {
                return Err(error.into())
            }
            Err(_) if Instant::now() >= until => {
                bail!("another exchange of this plan was still running")
            }
            Err(_) => std::thread::sleep(Duration::from_millis(20)),
        }
    }
}
