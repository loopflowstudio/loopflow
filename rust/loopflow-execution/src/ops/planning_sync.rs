//! Local-save delivery to the repository's tracker or plan carriers, and the planning
//! store and locks every planning command shares.

use std::fs::OpenOptions;
use std::future::Future;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;

use crate::store::{open_store, StorageConfig, Store};
use loopflow_model::id::WaveId;
use loopflow_storage::planning_sync::TrackerKind;
use loopflow_storage::sqlite::tracker_actions::{ActionOwner, PendingSync};

use super::tracker::drain::Scope;
use super::{OpsError, OpsResult};

fn message(error: impl std::fmt::Display) -> OpsError {
    OpsError::Message(error.to_string())
}

/// Resolve a Task from the retained plan.
pub fn find_task(
    store: &Store,
    repo: &str,
    selector: &str,
) -> OpsResult<Option<loopflow_storage::work::task::Task>> {
    crate::store::children::resolve_task_id(&store.sqlite, selector, Some(repo))
        .and_then(|id| id.map(|id| store.sqlite.task(&id)).transpose())
        .map(Option::flatten)
        .map_err(message)
}

pub(crate) fn save_deadline() -> Instant {
    Instant::now() + Duration::from_secs(5)
}

/// A short command saves first, then makes one exchange attempt with the owner
/// it saved ahead of older work. A served command answers first and the attempt
/// runs after its reply; queued actions are durable rows, so a server that
/// stops before it runs loses nothing. Failure leaves its successful local
/// mutation and durable pending state intact.
pub async fn sync_after_save(store: &Store, repo: &str, saved: Option<&ActionOwner>) {
    let (deferred, owner) = (repo.to_owned(), saved.cloned());
    if crate::journal::request::after_reply(move || {
        after_reply(|store| async move {
            sync_saved(&store, &deferred, owner.as_ref(), save_deadline()).await
        })
    })
    .is_some()
    {
        sync_saved(store, repo, saved, save_deadline()).await;
    }
    // A served command reports what is pending at reply time.
    report_pending(store, repo, saved);
}

/// Run `sync` on the Machine's store once a served command has answered.
pub(crate) fn after_reply<F, Fut>(sync: F)
where
    F: FnOnce(crate::store::SharedStore) -> Fut,
    Fut: Future<Output = ()>,
{
    let finished = crate::runtime::block_on(async {
        let store = crate::store::open_existing_store()
            .await
            .map_err(message)?
            .ok_or_else(|| message("no Loopflow store on this Machine"))?;
        sync(Arc::new(store)).await;
        Ok::<_, OpsError>(())
    });
    if let Err(error) = finished {
        tracing::warn!(%error, "planning synchronization after reply did not start");
    }
}

pub(crate) async fn sync_saved(
    store: &Store,
    repo: &str,
    saved: Option<&ActionOwner>,
    until: Instant,
) {
    if super::tracker::local_tracker(&store.sqlite, Path::new(repo)).is_none() {
        return;
    }
    if let Err(error) = super::tracker::drain::drain_repository(
        store,
        repo,
        saved.map_or(Scope::All, Scope::First),
        Some(until),
    )
    .await
    {
        tracing::warn!(%error, "planning synchronization pending after local save");
    }
}

pub(super) fn report_pending(store: &Store, repo: &str, saved: Option<&ActionOwner>) {
    let Some(provider) = super::tracker::queued_tracker(Path::new(repo)) else {
        return;
    };
    match store.sqlite.pending_sync(repo, provider, saved) {
        Ok(None) => return,
        Ok(Some(PendingSync::Task(identifier))) => {
            crate::journal::request::diagnostic(format_args!(
                "Saved locally; pending {} sync. Retry with `lf work link sync {identifier}`.",
                provider.display_name()
            ));
            return;
        }
        Ok(Some(_)) => {}
        Err(error) => tracing::warn!(%error, "could not read pending tracker actions"),
    }
    crate::journal::request::diagnostic(format_args!(
        "Saved locally; planning synchronization pending. See `lf repo tracker`."
    ));
}

/// Provider exit is also a useful boundary for Taskless conversations.
pub(crate) fn check_directory(directory: &Path) -> OpsResult<()> {
    let repo = crate::repository::discover(directory)
        .map_err(message)?
        .to_string();
    crate::runtime::block_on(async {
        let store = planning_store().await?;
        if super::tracker::connected(&repo) {
            super::tracker_events::sync_repository(&store, &repo).await;
        }
        Ok(())
    })
}

/// When a planning refresh reads the Wave's complete Linear inventory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaveInventory {
    IfStale,
    Force,
}

/// Exchange the repository delta and queued saves, then read the Wave's
/// Linear inventory when due or explicitly requested.
pub async fn refresh_wave(
    wave: &crate::work::wave::Wave,
    inventory: WaveInventory,
) -> OpsResult<()> {
    let store = planning_store().await?;
    let Some(tracker) = super::tracker::local_tracker(&store.sqlite, Path::new(wave.repo())) else {
        return Ok(());
    };
    let project = store.sqlite.wave_project(wave.id()).map_err(message)?;
    super::tracker_events::refresh_repository(
        &store,
        wave.repo(),
        Scope::First(&ActionOwner::Project(project)),
    )
    .await;
    if tracker == TrackerKind::Linear {
        super::linear::refresh_wave_inventory(&store, wave, inventory).await?;
    }
    Ok(())
}

pub fn storage_config_from_env() -> OpsResult<crate::store::StorageConfig> {
    #[cfg(any(test, feature = "test-support"))]
    if let Ok(config) =
        super::linear::LINEAR_TEST_CONTEXT.try_with(|ctx| StorageConfig::sqlite(ctx.path.clone()))
    {
        return Ok(config);
    }
    crate::store::storage_config_from_env()
        .map_err(|err| OpsError::Message(format!("failed to resolve planning store: {err}")))
}

pub async fn planning_store() -> OpsResult<Store> {
    open_planning_store(&storage_config_from_env()?).await
}

pub(super) async fn open_planning_store(config: &StorageConfig) -> OpsResult<Store> {
    #[cfg(any(test, feature = "test-support"))]
    if let Ok(store) = super::linear::LINEAR_TEST_CONTEXT
        .try_with(|ctx| Store::from_sqlite_for_test(ctx.store.sqlite.clone()))
    {
        return Ok(store);
    }
    let config = config.clone();
    // Store opening uses synchronous SQLite I/O. Keep it off the deadline's executor.
    crate::journal::request::spawn_blocking(move || {
        tokio::runtime::Handle::current().block_on(open_store(&config))
    })
    .await
    .map_err(|_| message("Could not open the planning store"))?
    .map_err(|err| OpsError::Message(format!("failed to open planning store: {err}")))
}

pub(crate) async fn lock_wave_planning(
    wave: &WaveId,
) -> OpsResult<Arc<crate::store::PlanningLocks>> {
    lock_work_planning(wave.as_str()).await
}

pub(crate) async fn lock_work_planning(work: &str) -> OpsResult<Arc<crate::store::PlanningLocks>> {
    // Keep the existing lock inode namespace shared with already-running callers.
    let path = crate::store::lf_home_dir().join("chapter-locks");
    #[cfg(any(test, feature = "test-support"))]
    let path = super::linear::LINEAR_TEST_CONTEXT
        .try_with(|context| context.path.with_extension("chapter-locks"))
        .unwrap_or(path);
    std::fs::create_dir_all(&path).map_err(|error| OpsError::Message(error.to_string()))?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.join(format!("{work}.lock")))
        .map_err(|error| OpsError::Message(error.to_string()))?;
    // The OS releases the lock if the holder exits.
    for _ in 0..300 {
        match fs2::FileExt::try_lock_exclusive(&file) {
            Ok(()) => return Ok(Arc::new(crate::store::PlanningLocks::new(file))),
            Err(cause) if cause.kind() == std::io::ErrorKind::WouldBlock => {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Err(cause) => return Err(OpsError::Message(cause.to_string())),
        }
    }
    Err(OpsError::Message(
        "another planning operation is active; retry after it finishes".into(),
    ))
}
