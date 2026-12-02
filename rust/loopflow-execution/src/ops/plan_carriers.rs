//! Work travels by a hub ([`super::plan_hub`]), a
//! Git remote ([`super::plan_git`]) or both. This is when the two run
//! together. [`send`] follows a save: each carrier publishes and catches up
//! when its incoming records need attention.
//! [`sync`] reads and sends: when asked, before a claim or a new Wave, and
//! after a command the Machine server answers. [`read`] asks the hub alone,
//! for a read nobody asked for.
pub(super) mod backoff;

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, bail, Result};
use tokio::sync::watch;
use tokio::task::AbortHandle;

use crate::context_block::LaunchExchangeNotice;
use loopflow_model::durable::{RepositoryId, TaskId};
use loopflow_storage::sqlite::plan_carriers::{CarrierScope, CurrentPlan, NotTaken, PlanCarrier};
use loopflow_storage::sqlite::planning_scope_checks::ScopeCheck;
use loopflow_storage::sqlite::SqliteStore;

use super::plan_git::{self, GitDestination};
use super::plan_hub::{self, HubDestination, Why};

pub(super) fn scope(repo: &str) -> CarrierScope {
    resolved_scope(repo).unwrap_or(CarrierScope::LoopflowOnly)
}

pub(super) fn resolved_scope(repo: &str) -> Result<CarrierScope> {
    use crate::config::TrackerConfig;
    Ok(
        match crate::config::load_planning_transport(Path::new(repo))? {
            Some(TrackerConfig::Linear { .. } | TrackerConfig::Asana { .. }) => {
                CarrierScope::LoopflowOnly
            }
            _ => CarrierScope::Full,
        },
    )
}

/// Resolve sharing once for a read. Each configured carrier can fail
/// independently while the local notes and the other carrier remain readable.
#[derive(Debug)]
pub struct Destinations {
    pub git: Result<Option<GitDestination>>,
    pub hub: Result<Option<HubDestination>>,
}

impl Destinations {
    pub fn current(&self) -> CurrentPlan<'_> {
        CurrentPlan {
            git: self
                .git
                .as_ref()
                .ok()
                .and_then(Option::as_ref)
                .map(|git| &git.state),
            hub: self
                .hub
                .as_ref()
                .ok()
                .and_then(Option::as_ref)
                .map(|hub| &hub.state),
            unavailable: self.git.is_err() || self.hub.is_err(),
        }
    }
}

pub fn destinations(repo: &str, store: Option<&SqliteStore>) -> Destinations {
    match resolved_scope(repo) {
        Ok(scope) => Destinations {
            git: plan_git::destination(Path::new(repo), scope),
            hub: store.map_or(Ok(None), |store| plan_hub::destination(store, scope)),
        },
        Err(error) => Destinations {
            git: Err(error),
            hub: Ok(None),
        },
    }
}

/// One exchange for `repo` by each carrier it has: the hub first, since it
/// answers in less time than a fetch and what it gives goes out by Git in the
/// same turn. Git runs whether or not the hub answered; the first failure is
/// returned. With `until`, both are over by then.
fn exchange(store: &SqliteStore, repo: &str, until: Option<Instant>) -> Result<()> {
    let why = until.map_or(Why::Asked, Why::Read);
    let by_hub = super::plan_hub::exchange(store, repo, why);
    super::plan_git::exchange(store, repo, until).and(by_hub)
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

/// The server and Graphs share one attempt for a repository with a local claim.
pub(super) async fn poll_owned(
    store: &crate::store::Store,
    repo: &str,
    window: i64,
) -> Result<Option<i64>> {
    let until = Instant::now() + WAIT;
    poll_owned_with(
        store,
        repo,
        window,
        SystemTime::now(),
        plan_hub::destination(&store.sqlite, resolved_scope(repo)?).unwrap_or_else(|error| {
            tracing::debug!(%repo, %error, "plan hub lookup failed");
            None
        }),
        |hub, only_new| {
            on_thread(store, repo, move |sqlite, repo| {
                plan_hub::exchange_to(sqlite, repo, &hub, Why::Owned(until), only_new)
            })
        },
        |git, now, only_new| {
            on_thread(store, repo, move |sqlite, repo| {
                plan_git::exchange_background(sqlite, repo, &git, until, now, only_new)
            })
        },
    )
    .await
}

async fn poll_owned_with<FH, FG>(
    store: &crate::store::Store,
    repo: &str,
    window: i64,
    now: SystemTime,
    hub: Option<HubDestination>,
    run_hub: impl FnOnce(HubDestination, bool) -> FH,
    run_git: impl FnOnce(GitDestination, SystemTime, bool) -> FG,
) -> Result<Option<i64>>
where
    FH: Future<Output = Result<()>>,
    FG: Future<Output = Result<()>>,
{
    if !Path::new(repo).is_dir() {
        return Ok(None);
    }
    let scope = resolved_scope(repo)?;
    let git = plan_git::destination(Path::new(repo), scope).unwrap_or_else(|error| {
        tracing::debug!(%repo, %error, "Git plan remote lookup failed");
        None
    });
    let git_held = git
        .as_ref()
        .map(|git| store.sqlite.current_carrier(repo, &git.state))
        .transpose()?
        .flatten();
    let git = git.filter(|git| {
        !git_held
            .as_ref()
            .is_some_and(|held| plan_git::incoming_is_backed_off(repo, git, held, now))
    });
    if hub.is_none() && git.is_none() {
        return Ok(None);
    }
    let now_ts = unix_secs(now);
    let check = {
        let (sqlite, repo) = (store.sqlite.clone(), repo.to_owned());
        crate::journal::request::spawn_blocking(move || {
            sqlite.begin_scope_check(&format!("plan:{repo}"), now_ts, window)
        })
        .await??
    };
    let only_new = matches!(check, ScopeCheck::Recent { .. });
    let hub = async {
        if let Some(hub) = hub {
            run_hub(hub, only_new).await
        } else {
            Ok(())
        }
    };
    let git = async {
        if let Some(git) = git.filter(|_| !only_new || git_held.is_none()) {
            run_git(git, now, only_new).await
        } else {
            Ok(())
        }
    };
    let (hub, git) = tokio::join!(hub, git);
    for result in [hub, git] {
        if let Err(error) = result {
            tracing::debug!(%repo, error = %format!("{error:#}"), "plan exchange pending");
        }
    }
    Ok(Some(match check {
        ScopeCheck::Recent { attempted_at } => attempted_at,
        ScopeCheck::Started { .. } => now_ts,
    }))
}

/// Cadence for repositories without a local claim.
pub const UNOWNED_POLL_INTERVAL: Duration = Duration::from_secs(60);

/// Exchange the repository's carried records with Git and the hub.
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

/// A read nobody asked for, riding on a provider exit: the hub only, for
/// [`WAIT`] at most. A fetch would cost the exit too long; Git is read by
/// [`sync`].
pub(crate) async fn read(store: &crate::store::Store, repo: &str) -> Result<()> {
    read_until(store, repo, Instant::now() + WAIT).await
}

async fn read_until(store: &crate::store::Store, repo: &str, until: Instant) -> Result<()> {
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

/// After a save in `repo`, each carrier takes
/// the records past its cursor, the two at once and for [`WAIT`] at most.
/// A carrier that fails or runs out of time keeps its
/// records unsent for the next [`sync`]; the first failure is returned.
pub async fn send(store: &crate::store::Store, repo: &str) -> Result<()> {
    let until = Instant::now() + WAIT;
    let hub = {
        let (sqlite, repo) = (store.sqlite.clone(), repo.to_owned());
        crate::journal::request::spawn_blocking(move || {
            super::plan_hub::exchange(&sqlite, &repo, Why::Save(until))
        })
    };
    let git = {
        let (sqlite, repo) = (store.sqlite.clone(), repo.to_owned());
        crate::journal::request::spawn_blocking(move || {
            super::plan_git::send(&sqlite, &repo, until)
        })
    };
    let (hub, git) = tokio::time::timeout(WAIT, async { tokio::join!(hub, git) })
        .await
        .map_err(|_| anyhow!("the plan was still being sent after {} s", WAIT.as_secs()))?;
    git?.and(hub?)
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

/// The carrier's own failure in `result`, for `lf repo tracker`. Records it
/// brought that this Machine could not write are not one: the carrier worked.
pub(super) fn carrier_error(error: Option<&anyhow::Error>) -> Option<String> {
    error
        .filter(|error| !error.is::<NotTaken>())
        .map(|error| format!("{error:#}"))
}

/// How long an offline first read waits before trying again on a later read.
const FIRST_READ_COOLDOWN_SECS: i64 = 60;

/// A clone that has not read its plan from either current carrier reads it when
/// a non-subscribing CLI command first asks what the plan is (`lf task list`,
/// `lf repo tracker`, `lf plan list`, `lf plan board`, `lf wave list`,
/// `lf wave show`, `lf wave status`, `lf wave plan`), before the command opens
/// the store it reads. Served requests skip this and exchange after replying.
pub async fn before_first_read(directory: &Path) {
    if crate::journal::request::active() {
        return;
    }
    let Ok(repo) = crate::repository::discover(directory).map(|r| r.to_string()) else {
        return;
    };
    went_on(&repo, read_plan(&repo, ReadPlan::First).await);
}

/// CLI Memory reads can discover notes even in a repository the server skips.
pub async fn before_memory_read(repo: &str) -> bool {
    if crate::journal::request::active() {
        return false;
    }
    let result = read_plan(repo, ReadPlan::Memory).await;
    let failed = carrier_error(result.as_ref().err()).is_some();
    went_on(repo, result);
    failed
}

/// Discover shared Work and memory before a Session, joining incoming checks
/// that are already running within the same budget.
pub async fn before_session_launch(directory: &Path) -> Option<LaunchExchangeNotice> {
    let Ok(repo) = crate::repository::discover(directory).map(|r| r.to_string()) else {
        return None;
    };
    let until = Instant::now() + WAIT;
    let check = SessionCheck::new(until);
    let result = tokio::time::timeout_at(
        until.into(),
        read_plan(&repo, ReadPlan::Session(check.clone())),
    )
    .await
    .unwrap_or_else(|_| Err(anyhow!("the incoming plan check did not finish in time")));
    let notice = if check.git.pending() || check.hub.pending() {
        Some(LaunchExchangeNotice::Pending)
    } else {
        carrier_error(result.as_ref().err()).map(|_| LaunchExchangeNotice::Failed)
    };
    went_on(&repo, result);
    notice
}

#[derive(Clone)]
struct SessionCheck {
    until: Instant,
    git: IncomingCheck,
    hub: IncomingCheck,
}

impl SessionCheck {
    fn new(until: Instant) -> Self {
        let now = unix_millis(SystemTime::now());
        Self {
            until,
            git: IncomingCheck::new(now),
            hub: IncomingCheck::new(now),
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct IncomingCheck {
    pub(super) requested_at: i64,
    status: watch::Sender<CheckStatus>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CheckStatus {
    Checking,
    WaitingForTurn,
    Settled,
}

impl IncomingCheck {
    pub(super) fn new(requested_at: i64) -> Self {
        Self {
            requested_at,
            status: watch::channel(CheckStatus::Checking).0,
        }
    }

    pub(super) fn pending(&self) -> bool {
        *self.status.borrow() == CheckStatus::WaitingForTurn
    }

    pub(super) fn wait_for_turn(&self, repository: &RepositoryId) {
        if !self.pending() {
            self.status.send_replace(CheckStatus::WaitingForTurn);
            tracing::debug!(%repository, "waiting for the current plan check");
        }
    }

    pub(super) fn check_started(&self) {
        self.status.send_replace(CheckStatus::Checking);
    }

    pub(super) fn settled(&self) {
        self.status.send_replace(CheckStatus::Settled);
    }

    pub(super) async fn wait(&self, exchange: impl Future<Output = Result<()>>) -> Result<()> {
        let mut status = self.status.subscribe();
        tokio::select! {
            _ = status.wait_for(|status| *status == CheckStatus::Settled) => Ok(()),
            result = exchange => {
                if *self.status.borrow() == CheckStatus::Settled {
                    Ok(())
                } else {
                    result
                }
            }
        }
    }
}

/// Let a served Memory list answer from the store while its exchange runs.
pub fn after_memory_read(directory: &Path) {
    let Ok(repo) = crate::repository::discover(directory).map(|r| r.to_string()) else {
        return;
    };
    crate::runtime::handle().spawn(async move {
        went_on(&repo, read_plan(&repo, ReadPlan::Memory).await);
    });
}

/// Keep checking a repository while any local Memory list watches it.
#[derive(Debug)]
pub struct MemoryWatch {
    repo: String,
}

#[derive(Debug)]
struct MemoryPoll {
    watches: usize,
    task: AbortHandle,
    initial: watch::Receiver<()>,
}

static MEMORY_POLLS: Mutex<BTreeMap<String, MemoryPoll>> = Mutex::new(BTreeMap::new());

impl MemoryWatch {
    pub fn open(repo: String) -> Self {
        let mut polls = MEMORY_POLLS
            .lock()
            .expect("Memory polls are never poisoned");
        let poll = polls.entry(repo.clone()).or_insert_with(|| {
            let (initial, checked) = watch::channel(());
            let repo = repo.clone();
            let task = crate::runtime::handle().spawn(async move {
                went_on(&repo, read_plan(&repo, ReadPlan::Memory).await);
                drop(initial);
                loop {
                    tokio::time::sleep(UNOWNED_POLL_INTERVAL).await;
                    went_on(&repo, read_plan(&repo, ReadPlan::Memory).await);
                }
            });
            MemoryPoll {
                watches: 0,
                task: task.abort_handle(),
                initial: checked,
            }
        });
        poll.watches += 1;
        Self { repo }
    }

    /// Stdio has always caught up before printing its first reading.
    pub async fn wait_for_initial_check(&self) {
        let mut initial = MEMORY_POLLS
            .lock()
            .expect("Memory polls are never poisoned")[&self.repo]
            .initial
            .clone();
        let _ = initial.changed().await;
    }
}

impl Drop for MemoryWatch {
    fn drop(&mut self) {
        let mut polls = MEMORY_POLLS
            .lock()
            .expect("Memory polls are never poisoned");
        let poll = polls.get_mut(&self.repo).expect("an open watch has a poll");
        poll.watches -= 1;
        if poll.watches == 0 {
            poll.task.abort();
            polls.remove(&self.repo);
        }
    }
}

#[derive(Clone)]
enum ReadPlan {
    First,
    Memory,
    Session(SessionCheck),
}

impl ReadPlan {
    fn session(&self) -> Option<&SessionCheck> {
        match self {
            Self::Session(check) => Some(check),
            _ => None,
        }
    }

    fn deadline(&self) -> Instant {
        match self {
            Self::Session(check) => check.until,
            _ => Instant::now() + WAIT,
        }
    }
}

async fn read_plan(repo: &str, reading: ReadPlan) -> Result<()> {
    let path = crate::store::default_db_path();
    if !path.exists() {
        let repo = repo.to_owned();
        let check = reading.session().map(|check| check.git.clone());
        let git = crate::journal::request::spawn_blocking(move || {
            let Some(destination) =
                plan_git::destination(Path::new(&repo), resolved_scope(&repo)?)?
            else {
                return Ok(());
            };
            let seen = plan_git::fetch_seen(
                Path::new(&repo),
                &destination.remote,
                Some(reading.deadline()),
            )?;
            if seen.is_empty() {
                return Ok(());
            }
            // Ordinary reads give the import a fresh budget after schema setup.
            // Session launch shares one deadline across fetch and import.
            let store = crate::store::open_sqlite(&path)?;
            super::plan_git::exchange_seen(
                &store,
                &repo,
                &destination,
                seen,
                reading.deadline(),
                reading.session().map(|check| &check.git),
            )
        });
        let git = async { git.await? };
        return match check {
            Some(check) => check.wait(git).await,
            None => git.await,
        };
    }
    let (store, active, hub) = {
        let repo = repo.to_owned();
        let launching = reading.session().is_some();
        let polling = !matches!(reading, ReadPlan::First);
        crate::journal::request::spawn_blocking(move || {
            let store = crate::store::open_sqlite(&path)?;
            let active = launching && store.has_active_plan(&repo)?;
            let hub = if polling {
                resolved_scope(&repo).and_then(|scope| plan_hub::destination(&store, scope))
            } else {
                Ok(None)
            };
            Ok::<_, anyhow::Error>((store, active, hub))
        })
        .await??
    };
    if !matches!(reading, ReadPlan::First) {
        let until = reading.deadline();
        let store = crate::store::Store { sqlite: store };
        let check = reading.session();
        let git = async {
            let launch = check.map(|check| check.git.clone());
            let git = on_thread(&store, repo, move |sqlite, repo| {
                super::plan_git::poll_unowned(
                    sqlite,
                    repo,
                    until,
                    launch.as_ref().map(|check| (check, active)),
                )
            });
            match check {
                Some(check) => check.git.wait(git).await,
                None => git.await,
            }
        };
        let hub = async {
            let Some(destination) = hub? else {
                return Ok(());
            };
            let session = check.map(|check| check.hub.clone());
            let hub = on_thread(&store, repo, move |sqlite, repo| {
                plan_hub::exchange_to(
                    sqlite,
                    repo,
                    &destination,
                    Why::Poll { until, session },
                    false,
                )
            });
            match check {
                Some(check) => check.hub.wait(hub).await,
                None => hub.await,
            }
        };
        let (git, hub) = tokio::join!(git, hub);
        return git.and(hub);
    }
    first_read_at(
        &store,
        repo,
        Instant::now() + WAIT,
        unix_secs(SystemTime::now()),
    )
    .await
    .map(drop)
}

fn unix_secs(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub(super) fn unix_millis(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

pub(super) async fn first_read_at(
    store: &SqliteStore,
    repo: &str,
    until: Instant,
    now: i64,
) -> Result<bool> {
    first_read_with(
        store,
        repo,
        until,
        now,
        |store, repo, until, git| {
            let (store, repo) = (store.clone(), repo.to_owned());
            async move {
                crate::journal::request::spawn_blocking(move || {
                    plan_git::exchange_to(&store, &repo, &git, Some(until))
                })
                .await?
            }
        },
        |store, repo, until, hub| {
            let (store, repo) = (store.clone(), repo.to_owned());
            async move {
                crate::journal::request::spawn_blocking(move || {
                    plan_hub::exchange_to(&store, &repo, &hub, Why::Read(until), false)
                })
                .await?
            }
        },
    )
    .await
}

pub(super) async fn first_read_with<FG, FH>(
    store: &SqliteStore,
    repo: &str,
    until: Instant,
    now: i64,
    run_git: impl FnOnce(&SqliteStore, &str, Instant, GitDestination) -> FG,
    run_hub: impl FnOnce(&SqliteStore, &str, Instant, HubDestination) -> FH,
) -> Result<bool>
where
    FG: Future<Output = Result<()>>,
    FH: Future<Output = Result<()>>,
{
    let destinations = destinations(repo, Some(store));
    let git_destination = destinations.git.unwrap_or_else(|error| {
        tracing::debug!(%repo, %error, "first read Git destination lookup failed");
        None
    });
    let hub_destination = destinations.hub.unwrap_or_else(|error| {
        tracing::debug!(%repo, %error, "first read hub destination lookup failed");
        None
    });
    let hub_destination = if store.repository_id(repo)?.is_some() {
        hub_destination
    } else {
        None
    };
    let git_row = git_destination
        .as_ref()
        .map(|git| store.current_carrier(repo, &git.state))
        .transpose()?
        .flatten();
    let hub_row = hub_destination
        .as_ref()
        .map(|hub| store.current_carrier(repo, &hub.state))
        .transpose()?
        .flatten();
    let (has_git, has_hub) = (git_destination.is_some(), hub_destination.is_some());

    if (!has_git && !has_hub)
        || git_row.as_ref().is_some_and(PlanCarrier::has_read)
        || hub_row.as_ref().is_some_and(PlanCarrier::has_read)
    {
        return Ok(false);
    }

    let scope = format!("plan-first-read:{repo}");
    let all_errored = (!has_git || git_row.as_ref().is_some_and(|held| held.error().is_some()))
        && (!has_hub || hub_row.as_ref().is_some_and(|held| held.error().is_some()));
    let mut stamped = false;
    if all_errored {
        match store.begin_scope_check(&scope, now, FIRST_READ_COOLDOWN_SECS)? {
            ScopeCheck::Recent { .. } => return Ok(false),
            ScopeCheck::Started { .. } => stamped = true,
        }
    }

    let git = async { Some(run_git(store, repo, until, git_destination?).await) };
    let hub = async { Some(run_hub(store, repo, until, hub_destination?).await) };
    let (git, hub) = tokio::join!(git, hub);

    let mut succeeded = false;
    let mut first_error = None;
    for result in [git, hub].into_iter().flatten() {
        match result {
            Ok(()) => succeeded = true,
            Err(error) if error.is::<NotTaken>() => {
                succeeded = true;
                went_on(repo, Err(error));
            }
            Err(error) => {
                if first_error.is_none() {
                    first_error = Some(error);
                } else {
                    went_on(repo, Err(error));
                }
            }
        }
    }
    if succeeded {
        if let Some(error) = first_error {
            went_on(repo, Err(error));
        }
        return Ok(true);
    }
    if !stamped {
        let _ = store.begin_scope_check(&scope, now, 0);
    }
    Err(first_error.expect("at least one carrier ran"))
}

/// The store for a repository with a remote or an existing local registry.
fn carried_store(repo: &str) -> Result<Option<SqliteStore>> {
    let path = crate::store::default_db_path();
    if !path.exists() && plan_git::destination(Path::new(repo), resolved_scope(repo)?)?.is_none() {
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

/// After a served memory write commits, send it in the background with the
/// same budget as a CLI save. The next exchange can retry unsent records.
pub fn after_memory_save(directory: PathBuf) {
    crate::runtime::handle().spawn(async move {
        let result = async {
            let repo = crate::repository::discover(&directory)?.to_string();
            if let Some(store) = crate::store::open_existing_store().await? {
                send(&store, &repo).await?;
            }
            Ok::<_, anyhow::Error>(())
        }
        .await;
        if let Err(error) = result {
            tracing::debug!(error = %format!("{error:#}"), "memory exchange pending after save");
        }
    });
}

/// After a command on this Machine's server answers: one exchange for its
/// repository. Commands arriving while one runs, or within [`QUIET`] of the
/// last, are debounced *before* spawning a task or opening a store.
pub fn after_command(directory: PathBuf) {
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
        if turn.finished.is_some_and(|at| at.elapsed() < QUIET) {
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
    let Some(store) = carried_store(repo)? else {
        return Ok(());
    };
    loop {
        // Preserve the hub-to-Git relay and give each transport its own budget.
        let hub = plan_hub::exchange(&store, repo, Why::Read(Instant::now() + WAIT));
        let result = plan_git::exchange(&store, repo, Some(Instant::now() + WAIT)).and(hub);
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

/// One exchange per carrier (`plan-hub`, `plan-git`) and repository at a
/// time, across processes; the next reads what this one wrote. Waits for the
/// one running, until `until` when that is given.
pub(super) fn lock(
    store: &SqliteStore,
    carrier: &str,
    repository: &RepositoryId,
    until: Option<Instant>,
    mut already_checked: impl FnMut() -> Result<bool>,
) -> Result<Option<std::fs::File>> {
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
        return Ok(Some(file));
    };
    loop {
        match fs2::FileExt::try_lock_exclusive(&file) {
            Ok(()) => return Ok(Some(file)),
            Err(error) if error.kind() != std::io::ErrorKind::WouldBlock => {
                return Err(error.into())
            }
            Err(_) => {
                if already_checked()? {
                    return Ok(None);
                }
                let left = until.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    bail!("another exchange of this plan was still running")
                }
                std::thread::sleep(Duration::from_millis(20).min(left));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{poll_owned, poll_owned_with, WAIT};
    use loopflow_test_support::TestRepo;
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    fn git(dir: &Path, args: &[&str]) {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[tokio::test]
    async fn memory_watches_share_one_poll_until_the_last_watch_closes() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().to_str().unwrap().to_owned();
        let first = super::MemoryWatch::open(repo.clone());
        let second = super::MemoryWatch::open(repo.clone());
        let task = || {
            super::MEMORY_POLLS
                .lock()
                .unwrap()
                .get(&repo)
                .map(|poll| poll.task.id())
        };
        let running = task().unwrap();
        drop(first);
        assert_eq!(task(), Some(running));
        drop(second);
        assert_eq!(task(), None);
    }

    #[tokio::test]
    async fn poll_owned_skips_local_only_repository_without_writing_scope_check() {
        let root = tempfile::tempdir().unwrap();
        let repo_dir = root.path().join("local-only");
        std::fs::create_dir_all(&repo_dir).unwrap();
        git(&repo_dir, &["init", "-q"]);
        let repo = repo_dir
            .canonicalize()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let sqlite =
            crate::store::opening::open_ephemeral(&root.path().join("loopflow.db")).unwrap();
        let store = crate::store::Store { sqlite };

        let spawns_before = crate::observe::thread_spawns();
        let attempted = poll_owned(&store, &repo, 30).await.unwrap();
        let spawns_after = crate::observe::thread_spawns();

        assert_eq!(attempted, None);
        assert_eq!(
            spawns_after - spawns_before,
            0,
            "local-only poll_owned must spawn nothing"
        );
        assert_eq!(
            store
                .sqlite
                .last_scope_attempt(&format!("plan:{repo}"))
                .unwrap(),
            None,
            "local-only poll_owned must not write planning_scope_checks"
        );

        // Missing directory also writes nothing.
        let missing = root
            .path()
            .join("deleted-repo")
            .to_string_lossy()
            .into_owned();
        assert_eq!(poll_owned(&store, &missing, 30).await.unwrap(), None);
        assert_eq!(
            store
                .sqlite
                .last_scope_attempt(&format!("plan:{missing}"))
                .unwrap(),
            None
        );

        // Adding a remote is observed immediately on the next poll.
        let origin = TestRepo::new();
        git(
            &repo_dir,
            &[
                "remote",
                "add",
                "origin",
                origin.bare_path().to_str().unwrap(),
            ],
        );
        let attempted = poll_owned(&store, &repo, 30).await.unwrap();
        assert!(attempted.is_some());
        assert_eq!(
            store
                .sqlite
                .last_scope_attempt(&format!("plan:{repo}"))
                .unwrap(),
            attempted
        );
    }

    #[tokio::test]
    async fn poll_owned_backs_off_unreachable_git_without_blocking_hub() {
        let root = tempfile::tempdir().unwrap();
        let origin = TestRepo::new();
        let clone = root.path().join("clone");
        git(
            root.path(),
            &[
                "clone",
                "-q",
                origin.bare_path().to_str().unwrap(),
                clone.to_str().unwrap(),
            ],
        );
        let repo = clone.canonicalize().unwrap().to_string_lossy().into_owned();
        let sqlite =
            crate::store::opening::open_ephemeral(&root.path().join("loopflow.db")).unwrap();
        let store = crate::store::Store { sqlite };

        // Make the remote unreachable.
        let away = origin.bare_path().with_extension("away");
        std::fs::rename(origin.bare_path(), &away).unwrap();

        let hub_calls = Arc::new(AtomicUsize::new(0));
        let git_calls = Arc::new(AtomicUsize::new(0));
        let t0 = UNIX_EPOCH + Duration::from_secs(1_000);

        let run_once = |now: SystemTime, has_hub: bool| {
            let store_ref = &store;
            let repo_str = repo.clone();
            let hub_calls = Arc::clone(&hub_calls);
            let git_calls = Arc::clone(&git_calls);
            async move {
                poll_owned_with(
                    store_ref,
                    &repo_str,
                    0,
                    now,
                    has_hub.then(|| {
                        super::HubDestination::new(
                            crate::store::machines::local_machine(&store_ref.sqlite).unwrap(),
                            loopflow_storage::sqlite::plan_carriers::CarrierScope::Full,
                        )
                    }),
                    |_, _| {
                        hub_calls.fetch_add(1, Ordering::SeqCst);
                        async { Ok(()) }
                    },
                    |destination, now, only_new| {
                        git_calls.fetch_add(1, Ordering::SeqCst);
                        let sqlite = store_ref.sqlite.clone();
                        let repo_inner = repo_str.clone();
                        async move {
                            super::super::plan_git::exchange_background(
                                &sqlite,
                                &repo_inner,
                                &destination,
                                Instant::now() + WAIT,
                                now,
                                only_new,
                            )
                        }
                    },
                )
                .await
            }
        };

        // Tick 1: both hub and Git run; Git fails -> 2-minute backoff.
        assert!(run_once(t0, true).await.unwrap().is_some());
        assert_eq!(hub_calls.load(Ordering::SeqCst), 1);
        assert_eq!(git_calls.load(Ordering::SeqCst), 1);

        // Tick 2 (+30 s): Git is backed off, but hub still runs.
        assert!(run_once(t0 + Duration::from_secs(30), true)
            .await
            .unwrap()
            .is_some());
        assert_eq!(hub_calls.load(Ordering::SeqCst), 2);
        assert_eq!(git_calls.load(Ordering::SeqCst), 1);

        // Tick 3 (+60 s, no hub): Git backed off and no hub -> skipped completely,
        // no planning_scope_checks update.
        assert_eq!(
            run_once(t0 + Duration::from_secs(60), false).await.unwrap(),
            None
        );
        assert_eq!(
            store
                .sqlite
                .last_scope_attempt(&format!("plan:{repo}"))
                .unwrap(),
            Some(1_030)
        );
        assert_eq!(git_calls.load(Ordering::SeqCst), 1);

        // Tick 4 (+120 s): 2-minute backoff elapsed -> Git retries and fails -> 4-minute backoff.
        let t1 = t0 + Duration::from_secs(120);
        assert!(run_once(t1, true).await.unwrap().is_some());
        assert_eq!(hub_calls.load(Ordering::SeqCst), 3);
        assert_eq!(git_calls.load(Ordering::SeqCst), 2);

        // Tick 5 (+239 s after t1): still inside 4-minute backoff; hub still runs.
        assert!(run_once(t1 + Duration::from_secs(239), true)
            .await
            .unwrap()
            .is_some());
        assert_eq!(hub_calls.load(Ordering::SeqCst), 4);
        assert_eq!(git_calls.load(Ordering::SeqCst), 2);

        // Restoring the remote and running an explicit exchange bypasses and clears backoff.
        std::fs::rename(&away, origin.bare_path()).unwrap();
        super::super::plan_git::exchange(&store.sqlite, &repo, None).unwrap();

        // Next background poll even 1 s later sees backoff cleared and runs Git.
        assert!(
            run_once(t1 + Duration::from_secs(240) - Duration::from_secs(1), true)
                .await
                .unwrap()
                .is_some()
        );
        assert_eq!(hub_calls.load(Ordering::SeqCst), 5);
        assert_eq!(git_calls.load(Ordering::SeqCst), 3);
    }
}
