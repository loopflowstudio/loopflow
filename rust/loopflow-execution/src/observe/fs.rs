//! Callers register wanted watches. Only observe-fs touches the OS watcher.
//! The native callback can run while a stream is stopping, so it only queues events.
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, Weak};

use anyhow::Context;

mod macos;
#[cfg(target_os = "macos")]
use macos::native_watcher;
#[cfg(not(target_os = "macos"))]
use notify::{RecommendedWatcher, Watcher};

use super::{scope, stat_stamp, Cache, StatStamp};
use crate::transcript::watch::TranscriptHints;

impl Cache {
    pub(super) fn fs_watcher(self: &Arc<Self>) -> Option<&Arc<FsWatcher>> {
        self.fs_watcher
            .get_or_init(|| FsWatcher::start(Arc::downgrade(self), native_watcher).ok())
            .as_ref()
    }

    fn held_checkouts(&self) -> HashSet<PathBuf> {
        if !self.watch_held_checkouts {
            return HashSet::new();
        }
        self.entries
            .lock()
            .expect("observation cache")
            .values()
            .filter(|slot| slot.is_held())
            .filter_map(|slot| slot.fact.checkout_root().map(Path::to_owned))
            .collect()
    }

    pub(super) fn is_checkout_watched(&self, checkout: &Path) -> bool {
        let Some(watcher) = self.fs_watcher.get().and_then(Option::as_ref) else {
            return false;
        };
        let watches = watcher.watches.lock().expect("fs watches");
        matches!(watches.checkouts.get(checkout), Some(Ok(watch)) if watch.state == WatchState::Installed)
    }

    /// Subscribe a Task files callback to the shared watcher for `checkout` and
    /// its Git metadata directory. Path preparation and worker spawn errors return
    /// before registration. Backend failures after registration arrive through `changed`.
    pub(crate) fn watch_checkout_paths(
        self: &Arc<Self>,
        checkout: &Path,
        changed: impl Fn(PathChanges) + Send + Sync + 'static,
    ) -> anyhow::Result<FsWatchGuard> {
        let paths = WatchPaths::checkout(checkout)?;
        let watcher = self
            .fs_watcher()
            .ok_or_else(|| anyhow::anyhow!("shared filesystem watcher could not start"))?;
        Ok(watcher.register([Watch::new(paths, Sink::Paths(Arc::new(changed)))]))
    }

    /// Watch all existing harness transcript roots through this cache's single
    /// shared filesystem watcher until the returned guard drops.
    pub(crate) fn watch_transcripts(self: &Arc<Self>) -> FsWatchGuard {
        let watches = loopflow_harness::HarnessKind::ALL
            .iter()
            .filter_map(|kind| {
                let harness = kind.harness();
                let home = harness.transcript_home();
                let root = harness.transcript_root(&home).0;
                let store = harness.transcript_watch_store(&home);
                if !root.is_dir() {
                    return None;
                }
                let paths = WatchPaths::root(&root).ok()?;
                Some(Watch::new(paths, Sink::Transcripts { store }))
            })
            .collect::<Vec<_>>();
        if watches.is_empty() {
            return FsWatchGuard::default();
        }
        self.fs_watcher()
            .map(|watcher| watcher.register(watches))
            .unwrap_or_default()
    }
}

/// Holds filesystem watch registrations until its owner drops them.
#[derive(Debug, Default)]
pub struct FsWatchGuard {
    watcher: Weak<FsWatcher>,
    keys: Vec<u64>,
}

impl FsWatchGuard {
    // A replacement at the same path must retire the old native watch even
    // when unregister and re-register coalesce into a single reconcile.
    pub(crate) fn invalidate(&self) {
        if let Some(watcher) = self.watcher.upgrade() {
            let mut watches = watcher.watches.lock().expect("fs watches");
            let FsWatches {
                registrations,
                stale,
                ..
            } = &mut *watches;
            for key in &self.keys {
                if let Some(watch) = registrations.get(key) {
                    stale.extend(watch.paths.roots().cloned());
                }
            }
        }
    }
}

impl Drop for FsWatchGuard {
    fn drop(&mut self) {
        if let Some(watcher) = self.watcher.upgrade() {
            watcher.unregister(&self.keys);
        }
    }
}

#[derive(Debug)]
enum FsEvent {
    Path {
        path: PathBuf,
        created: bool,
    },
    Rescan(Option<PathBuf>),
    #[cfg(not(target_os = "macos"))]
    Error(String),
}

trait RootWatcher {
    fn watch_root(&mut self, path: &Path) -> Result<(), String>;
    fn unwatch_root(&mut self, path: &Path) -> Result<(), String>;
}

#[cfg(not(target_os = "macos"))]
fn native_watcher(queue: Arc<FsEventQueue>) -> Result<RecommendedWatcher, String> {
    notify::recommended_watcher(move |result| enqueue_notify_event(&queue, result))
        .map_err(|error| error.to_string())
}

#[cfg(not(target_os = "macos"))]
fn enqueue_notify_event(queue: &FsEventQueue, result: notify::Result<notify::Event>) {
    match result {
        Err(error) => queue.push(FsEvent::Error(error.to_string())),
        Ok(event) if event.kind.is_access() => {}
        Ok(event) if event.need_rescan() => queue.push(FsEvent::Rescan(None)),
        Ok(event) => {
            let created = event.kind.is_create();
            for path in event.paths {
                queue.push(FsEvent::Path { path, created });
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
impl RootWatcher for RecommendedWatcher {
    fn watch_root(&mut self, path: &Path) -> Result<(), String> {
        self.watch(path, notify::RecursiveMode::Recursive)
            .map_err(|error| error.to_string())
    }

    fn unwatch_root(&mut self, path: &Path) -> Result<(), String> {
        self.unwatch(path).map_err(|error| error.to_string())
    }
}

const FS_EVENT_QUEUE_CAPACITY: usize = 4096;

#[derive(Default, Debug)]
struct FsEventQueue {
    state: Mutex<FsEventQueueState>,
    ready: Condvar,
}

#[derive(Default, Debug)]
struct FsEventQueueState {
    events: Vec<FsEvent>,
    overflowed: bool,
    wanted_changed: bool,
    closed: bool,
    #[cfg(test)]
    processed: Option<std::sync::mpsc::Sender<()>>,
}

impl FsEventQueue {
    fn push(&self, event: FsEvent) {
        let mut state = self.state.lock().expect("fs event queue");
        if state.closed || state.overflowed {
            return;
        }
        if state.events.len() == FS_EVENT_QUEUE_CAPACITY {
            state.events.clear();
            state.overflowed = true;
        } else {
            state.events.push(event);
        }
        self.ready.notify_one();
    }

    fn wait(&self) -> Option<FsEventQueueState> {
        let mut state = self
            .ready
            .wait_while(self.state.lock().expect("fs event queue"), |state| {
                #[cfg(test)]
                if state.processed.is_some() {
                    return false;
                }
                !state.closed
                    && !state.wanted_changed
                    && !state.overflowed
                    && state.events.is_empty()
            })
            .expect("fs event queue");
        (!state.closed).then(|| std::mem::take(&mut *state))
    }
}

#[derive(Debug)]
pub(super) struct FsWatcher {
    queue: Arc<FsEventQueue>,
    watches: Arc<Mutex<FsWatches>>,
    // Accessed only in Drop. The mutex keeps Cache unwind-safe for its callers.
    worker: Mutex<Option<std::thread::JoinHandle<()>>>,
}

#[derive(Default, Debug)]
struct FsWatches {
    checkouts: HashMap<PathBuf, CheckoutWatch>,
    registrations: HashMap<u64, Watch>,
    next_id: u64,
    stale: HashSet<PathBuf>,
}

// On preparation failure remember the checkout and .git stamps. Neighbor
// churn should not run Git again for an unchanged missing checkout.
type CheckoutWatch = Result<Watch, (StatStamp, StatStamp)>;

impl FsWatches {
    fn all(&self) -> impl Iterator<Item = &Watch> {
        self.registrations
            .values()
            .chain(self.checkouts.values().flatten())
    }

    fn all_mut(&mut self) -> impl Iterator<Item = &mut Watch> {
        self.registrations
            .values_mut()
            .chain(self.checkouts.values_mut().flatten())
    }
}

#[derive(Debug)]
struct Watch {
    paths: WatchPaths,
    sink: Sink,
    state: WatchState,
}

#[derive(Debug, PartialEq, Eq)]
enum WatchState {
    Pending,
    Installed,
    Failed,
}

type PathChanges = Result<Vec<String>, String>;
type PathCallback = Arc<dyn Fn(PathChanges) + Send + Sync>;

enum Sink {
    Checkout,
    Transcripts { store: Option<PathBuf> },
    Paths(PathCallback),
}

impl std::fmt::Debug for Sink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Checkout => "Checkout",
            Self::Transcripts { .. } => "Transcripts",
            Self::Paths(_) => "Paths",
        })
    }
}

impl Watch {
    fn new(paths: WatchPaths, sink: Sink) -> Self {
        Self {
            paths,
            sink,
            state: WatchState::Pending,
        }
    }
}

#[derive(Debug)]
struct WatchPath {
    original: PathBuf,
    resolved: PathBuf,
}

impl WatchPath {
    fn new(path: &Path) -> anyhow::Result<Self> {
        let resolved = path
            .canonicalize()
            .with_context(|| format!("resolve filesystem watch path {}", path.display()))?;
        Ok(Self {
            original: path.to_path_buf(),
            resolved,
        })
    }

    fn relative<'a>(&self, path: &'a Path) -> Option<&'a Path> {
        path.strip_prefix(&self.resolved)
            .or_else(|_| path.strip_prefix(&self.original))
            .ok()
    }
}

#[derive(Debug)]
struct WatchPaths {
    root: WatchPath,
    metadata: Option<WatchPath>,
}

impl WatchPaths {
    fn root(root: &Path) -> anyhow::Result<Self> {
        Ok(Self {
            root: WatchPath::new(root)?,
            metadata: None,
        })
    }

    fn checkout(checkout: &Path) -> anyhow::Result<Self> {
        let metadata = scope(None, || crate::git::absolute_git_dir(checkout))?;
        Ok(Self {
            root: WatchPath::new(checkout)?,
            metadata: Some(WatchPath::new(&metadata)?),
        })
    }

    fn roots(&self) -> impl Iterator<Item = &PathBuf> {
        std::iter::once(&self.root.resolved).chain(
            self.metadata
                .as_ref()
                .map(|metadata| &metadata.resolved)
                .filter(|path| !path.starts_with(&self.root.resolved)),
        )
    }

    fn relative(&self, path: &Path) -> Option<String> {
        if let Some(inside) = self
            .metadata
            .as_ref()
            .and_then(|metadata| metadata.relative(path))
        {
            return Some(
                Path::new(".git")
                    .join(inside)
                    .to_string_lossy()
                    .into_owned(),
            );
        }
        self.root
            .relative(path)
            .map(|inside| inside.to_string_lossy().into_owned())
    }

    fn overlaps(&self, path: &Path) -> bool {
        self.matches(path) || self.roots().any(|root| root.starts_with(path))
    }

    fn matches(&self, path: &Path) -> bool {
        self.root.relative(path).is_some()
            || self
                .metadata
                .as_ref()
                .is_some_and(|metadata| metadata.relative(path).is_some())
    }
}

impl FsWatcher {
    fn start<W: RootWatcher>(
        cache: Weak<Cache>,
        backend: impl FnOnce(Arc<FsEventQueue>) -> Result<W, String> + Send + 'static,
    ) -> io::Result<Arc<Self>> {
        let queue = Arc::new(FsEventQueue::default());
        let watches = Arc::new(Mutex::new(FsWatches::default()));
        let worker_queue = queue.clone();
        let worker_watches = watches.clone();
        let worker = std::thread::Builder::new()
            .name("observe-fs".into())
            .spawn(move || {
                let mut backend = backend(worker_queue.clone());
                let mut installed = HashSet::new();
                while let Some(batch) = worker_queue.wait() {
                    route_fs_events(&worker_watches, &cache, batch.events, batch.overflowed);
                    if batch.wanted_changed {
                        reconcile_watches(&worker_watches, &cache, &mut backend, &mut installed);
                    }
                    #[cfg(test)]
                    if let Some(processed) = batch.processed {
                        let _ = processed.send(());
                    }
                }
            })?;
        Ok(Arc::new(Self {
            queue,
            watches,
            worker: Mutex::new(Some(worker)),
        }))
    }

    fn register(self: &Arc<Self>, registrations: impl IntoIterator<Item = Watch>) -> FsWatchGuard {
        let keys = {
            let mut watches = self.watches.lock().expect("fs watches");
            registrations
                .into_iter()
                .map(|watch| {
                    let key = watches.next_id;
                    watches.next_id += 1;
                    watches.registrations.insert(key, watch);
                    key
                })
                .collect::<Vec<_>>()
        };
        self.wanted_changed();
        FsWatchGuard {
            watcher: Arc::downgrade(self),
            keys,
        }
    }

    pub(super) fn wanted_changed(&self) {
        self.queue
            .state
            .lock()
            .expect("fs event queue")
            .wanted_changed = true;
        self.queue.ready.notify_one();
    }

    fn unregister(&self, keys: &[u64]) {
        // Drop callbacks after releasing the lock.
        let removed = {
            let mut watches = self.watches.lock().expect("fs watches");
            keys.iter()
                .filter_map(|key| watches.registrations.remove(key))
                .collect::<Vec<_>>()
        };
        if !removed.is_empty() {
            self.wanted_changed();
        }
    }
}

impl Drop for FsWatcher {
    fn drop(&mut self) {
        self.queue.state.lock().expect("fs event queue").closed = true;
        self.queue.ready.notify_one();
        if let Some(worker) = self.worker.get_mut().expect("worker handle").take() {
            // A worker upgrading the cache's Weak reference may drop the last Arc.
            if worker.thread().id() != std::thread::current().id() {
                let _ = worker.join();
            }
        }
    }
}

fn prepare_checkouts(watches: &Mutex<FsWatches>, cache: &Weak<Cache>) {
    let Some(cache) = cache.upgrade() else { return };
    let held = cache.held_checkouts();
    let missing: Vec<_> = {
        let mut watches = watches.lock().expect("fs watches");
        watches.checkouts.retain(|path, _| held.contains(path));
        held.into_iter()
            .filter_map(|path| match watches.checkouts.get(&path) {
                Some(Ok(_)) => None,
                Some(Err(stamp)) => Some((path, Some(stamp.clone()))),
                None => Some((path, None)),
            })
            .collect()
    };

    // Both stat and Git can block. Keep them off readers and outside all locks.
    let mut prepared = Vec::new();
    for (path, previous) in missing {
        let stamp = (
            stat_stamp(&path, false),
            stat_stamp(&path.join(".git"), true),
        );
        if previous.as_ref() == Some(&stamp) {
            continue;
        }
        let watch = match WatchPaths::checkout(&path) {
            Ok(paths) => Ok(Watch::new(paths, Sink::Checkout)),
            Err(error) => {
                tracing::warn!(root = %path.display(), %error, "Could not prepare checkout watch");
                Err(stamp)
            }
        };
        prepared.push((path, watch));
    }
    if prepared.is_empty() {
        return;
    }
    // Holds may have gone away during preparation. New demand also schedules
    // another reconcile, so only install roots still held from this batch.
    let held = cache.held_checkouts();
    let mut watches = watches.lock().expect("fs watches");
    watches.checkouts.extend(prepared);
    watches.checkouts.retain(|path, _| held.contains(path));
}

#[cfg(any(test, feature = "test-support"))]
pub mod test_support {
    use super::{Arc, HashMap, Mutex, Path, PathBuf};
    use std::sync::LazyLock;

    type BeforeInstall = Arc<dyn Fn() -> Result<(), String> + Send + Sync>;
    static HOOKS: LazyLock<Mutex<HashMap<PathBuf, BeforeInstall>>> =
        LazyLock::new(Default::default);

    #[derive(Debug)]
    pub struct WatchFault(PathBuf);

    impl WatchFault {
        pub fn new(
            path: &Path,
            hook: impl Fn() -> Result<(), String> + Send + Sync + 'static,
        ) -> Self {
            let path = path.canonicalize().unwrap();
            HOOKS.lock().unwrap().insert(path.clone(), Arc::new(hook));
            Self(path)
        }
    }

    impl Drop for WatchFault {
        fn drop(&mut self) {
            HOOKS.lock().unwrap().remove(&self.0);
        }
    }

    pub(super) fn before_install(path: &Path) -> Result<(), String> {
        let hook = HOOKS.lock().unwrap().get(path).cloned();
        hook.map_or(Ok(()), |hook| hook())
    }
}

fn reconcile_watches<W: RootWatcher>(
    watches: &Mutex<FsWatches>,
    cache: &Weak<Cache>,
    backend: &mut Result<W, String>,
    installed: &mut HashSet<PathBuf>,
) {
    prepare_checkouts(watches, cache);
    let (wanted, stale) = {
        let mut watches = watches.lock().expect("fs watches");
        let stale = std::mem::take(&mut watches.stale);
        for watch in watches.all_mut() {
            if watch.paths.roots().any(|root| stale.contains(root)) {
                watch.state = WatchState::Pending;
            }
        }
        let wanted: HashSet<_> = watches
            .all()
            .flat_map(|watch| watch.paths.roots().cloned())
            .collect();
        (wanted, stale)
    };
    let mut failures = HashMap::new();
    match backend {
        Ok(backend) => {
            for path in installed
                .iter()
                .filter(|path| !wanted.contains(*path) || stale.contains(*path))
            {
                if let Err(error) = backend.unwatch_root(path) {
                    tracing::debug!(root = %path.display(), %error, "Could not remove filesystem watch");
                }
            }
            installed.retain(|path| !stale.contains(path));
            for path in wanted.difference(installed) {
                #[cfg(any(test, feature = "test-support"))]
                if let Err(error) = test_support::before_install(path) {
                    failures.insert(path.clone(), error);
                    continue;
                }
                if let Err(error) = backend.watch_root(path) {
                    failures.insert(path.clone(), error);
                }
            }
            *installed = wanted;
            installed.retain(|path| !failures.contains_key(path));
        }
        Err(error) => failures.extend(wanted.into_iter().map(|path| (path, error.clone()))),
    }
    finish_watches(watches, cache, installed, &failures);
}

fn finish_watches(
    watches: &Mutex<FsWatches>,
    cache: &Weak<Cache>,
    installed: &HashSet<PathBuf>,
    failures: &HashMap<PathBuf, String>,
) {
    let mut routed = RoutedEvents::default();
    let mut transcript_roots = Vec::new();
    let mut errors = Vec::new();
    {
        let mut watches = watches.lock().expect("fs watches");
        for watch in watches.all_mut() {
            // An installed watch keeps all its roots until the watch itself is removed.
            if watch.state == WatchState::Installed {
                continue;
            }
            if watch.paths.roots().all(|path| installed.contains(path)) {
                watch.state = WatchState::Installed;
                if matches!(watch.sink, Sink::Transcripts { .. }) {
                    transcript_roots.push(watch.paths.root.original.clone());
                }
                routed.rescan(watch, None);
                continue;
            }
            if watch.state == WatchState::Failed {
                continue;
            }
            // Registrations added during installation may still be pending.
            if let Some((path, error)) = watch
                .paths
                .roots()
                .find_map(|path| failures.get_key_value(path))
            {
                watch.state = WatchState::Failed;
                errors.push((path, error));
                if let Sink::Paths(callback) = &watch.sink {
                    routed.paths.push((callback.clone(), Err(error.clone())));
                }
            }
        }
    }
    for (path, error) in errors {
        tracing::warn!(root = %path.display(), %error, "Could not install filesystem watch");
    }
    for root in transcript_roots {
        loopflow_harness::transcript::register_watched_root(root);
    }
    routed.deliver(cache, true);
}

#[derive(Default)]
struct RoutedEvents {
    paths: Vec<(PathCallback, PathChanges)>,
    checkout: HashSet<PathBuf>,
    rescan_transcripts: bool,
    transcripts: TranscriptHints,
}

impl RoutedEvents {
    fn rescan(&mut self, watch: &Watch, error: Option<&str>) {
        match &watch.sink {
            Sink::Paths(callback) => {
                let result = error.map_or_else(
                    || Ok(vec![String::new()]),
                    |message| Err(message.to_owned()),
                );
                self.paths.push((callback.clone(), result));
            }
            Sink::Transcripts { .. } => self.rescan_transcripts = true,
            Sink::Checkout => {
                self.checkout.insert(watch.paths.root.original.clone());
            }
        }
    }

    fn deliver(self, cache: &Weak<Cache>, immediate: bool) {
        if let Some(cache) = cache.upgrade() {
            if self.rescan_transcripts {
                loopflow_harness::transcript::invalidate_misses(None);
                cache.hint_transcripts(None, true);
            } else {
                self.transcripts.deliver(&cache);
            }
            cache.mark_checkouts_dirty(&self.checkout, immediate);
        }
        for (callback, result) in self.paths {
            callback(result);
        }
    }
}

fn route_fs_events(
    watches: &Mutex<FsWatches>,
    cache: &Weak<Cache>,
    events: Vec<FsEvent>,
    overflowed: bool,
) {
    if events.is_empty() && !overflowed {
        return;
    }
    #[cfg(target_os = "macos")]
    let error = None;
    #[cfg(not(target_os = "macos"))]
    let error = events.iter().find_map(|event| match event {
        FsEvent::Error(error) => Some(error.as_str()),
        _ => None,
    });
    let rescan = overflowed
        || error.is_some()
        || events
            .iter()
            .any(|event| matches!(event, FsEvent::Rescan(None)));
    let scopes: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            FsEvent::Rescan(Some(path)) => Some(path),
            _ => None,
        })
        .collect();
    let paths = events.iter().filter_map(|event| match event {
        FsEvent::Path { path, created } => Some((path, *created)),
        _ => None,
    });
    let mut routed = RoutedEvents::default();
    {
        let watches = watches.lock().expect("fs watches");
        for watch in watches.all() {
            if watch.state != WatchState::Installed {
                continue;
            }
            if rescan || scopes.iter().any(|path| watch.paths.overlaps(path)) {
                routed.rescan(watch, error);
                continue;
            }
            match &watch.sink {
                Sink::Paths(callback) => {
                    let paths: Vec<_> = paths
                        .clone()
                        .filter_map(|(path, _)| watch.paths.relative(path))
                        .collect();
                    if !paths.is_empty() {
                        routed.paths.push((callback.clone(), Ok(paths)));
                    }
                }
                Sink::Transcripts { store } => {
                    for (path, created) in paths.clone() {
                        let root = &watch.paths.root;
                        if let Some(relative) = root.relative(path) {
                            routed.transcripts.record(path, store.as_deref(), created);
                            // Readers may hold the configured path through a symlink.
                            if store.is_none() && !path.starts_with(&root.original) {
                                routed.transcripts.record(
                                    &root.original.join(relative),
                                    None,
                                    created,
                                );
                            }
                        }
                    }
                }
                Sink::Checkout => {
                    if paths.clone().any(|(path, _)| watch.paths.matches(path)) {
                        routed.checkout.insert(watch.paths.root.original.clone());
                    }
                }
            }
        }
    }
    routed.deliver(cache, false);
}

#[cfg(test)]
mod tests;
