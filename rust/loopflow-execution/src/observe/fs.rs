//! Callers register wanted watches. Only observe-fs touches the OS watcher.
//! The native callback can run while a stream is stopping, so it only queues events.
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, Weak};

use anyhow::Context;
use notify::{RecursiveMode, Watcher};

use super::{scope, Cache, SharedSlot};
use crate::transcript::watch::TranscriptHints;

impl Cache {
    fn fs_watcher(self: &Arc<Self>) -> Option<&Arc<FsWatcher>> {
        self.fs_watcher
            .get_or_init(|| FsWatcher::new(Arc::downgrade(self)).ok())
            .as_ref()
    }

    pub(super) fn hold_checkout_watches(self: &Arc<Self>, slots: &[SharedSlot]) -> FsWatchGuard {
        if self.watch_held_checkouts {
            let checkouts: HashSet<_> = slots
                .iter()
                .filter_map(|slot| slot.fact.checkout_root().map(Path::to_owned))
                .collect();
            if !checkouts.is_empty() {
                if let Some(watcher) = self.fs_watcher() {
                    return watcher.acquire_checkouts(checkouts);
                }
            }
        }
        FsWatchGuard::default()
    }

    pub(super) fn is_checkout_watched(&self, checkout: &Path) -> bool {
        self.watch_held_checkouts
            && self
                .fs_watcher
                .get()
                .and_then(Option::as_ref)
                .is_some_and(|watcher| {
                    watcher
                        .watches
                        .lock()
                        .expect("fs watches")
                        .by_key
                        .get(&WatchKey::Checkout(checkout.to_path_buf()))
                        .is_some_and(|watch| watch.state == WatchState::Installed)
                })
    }

    /// Subscribe a Task files callback to the shared watcher for `checkout` and
    /// its Git metadata directory. Path preparation and worker spawn errors return
    /// before registration. Backend failures after registration arrive through `changed`.
    pub(crate) fn watch_checkout_paths(
        self: &Arc<Self>,
        checkout: &Path,
        changed: impl Fn(notify::Result<Vec<String>>) + Send + Sync + 'static,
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
    keys: Vec<WatchKey>,
}

impl Drop for FsWatchGuard {
    fn drop(&mut self) {
        if let Some(watcher) = self.watcher.upgrade() {
            watcher.unregister(&self.keys);
        }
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
    events: Vec<notify::Result<notify::Event>>,
    overflowed: bool,
    wanted_changed: bool,
    closed: bool,
    #[cfg(test)]
    processed: Option<std::sync::mpsc::Sender<()>>,
}

impl FsEventQueue {
    fn push_batch(&self, events: impl IntoIterator<Item = notify::Result<notify::Event>>) {
        let mut events = events
            .into_iter()
            .filter(|event| !event.as_ref().is_ok_and(|event| event.kind.is_access()))
            .peekable();
        if events.peek().is_none() {
            return;
        }
        let mut state = self.state.lock().expect("fs event queue");
        if state.closed || state.overflowed {
            return;
        }
        for event in events {
            if state.events.len() == FS_EVENT_QUEUE_CAPACITY {
                state.events.clear();
                state.overflowed = true;
                break;
            }
            state.events.push(event);
        }
        self.ready.notify_one();
    }

    fn wanted_changed(&self) {
        self.state.lock().expect("fs event queue").wanted_changed = true;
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
    by_key: HashMap<WatchKey, Watch>,
    next_id: u64,
}

impl FsWatches {
    fn retain_checkout(&mut self, key: &WatchKey) -> bool {
        if let Some(Watch {
            sink: Sink::Checkout { holders },
            ..
        }) = self.by_key.get_mut(key)
        {
            *holders += 1;
            return true;
        }
        false
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum WatchKey {
    Checkout(PathBuf),
    Registration(u64),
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

type PathCallback = Arc<dyn Fn(notify::Result<Vec<String>>) + Send + Sync>;

enum Sink {
    Checkout { holders: usize },
    Transcripts { store: Option<PathBuf> },
    Paths(PathCallback),
}

impl std::fmt::Debug for Sink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Checkout { .. } => "Checkout",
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
        // notify's FSEvents implementation assumes UTF-8 path strings.
        anyhow::ensure!(
            !cfg!(target_os = "macos") || resolved.to_str().is_some(),
            "FSEvents requires a UTF-8 path: {}",
            resolved.display()
        );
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

    fn matches(&self, path: &Path) -> bool {
        self.root.relative(path).is_some()
            || self
                .metadata
                .as_ref()
                .is_some_and(|metadata| metadata.relative(path).is_some())
    }
}

impl FsWatcher {
    fn new(cache: Weak<Cache>) -> io::Result<Arc<Self>> {
        Self::start(cache, |queue| {
            notify::recommended_watcher(move |event| queue.push_batch([event]))
        })
    }

    fn start<W: Watcher>(
        cache: Weak<Cache>,
        backend: impl FnOnce(Arc<FsEventQueue>) -> notify::Result<W> + Send + 'static,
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
                    watches.by_key.insert(WatchKey::Registration(key), watch);
                    WatchKey::Registration(key)
                })
                .collect::<Vec<_>>()
        };
        self.queue.wanted_changed();
        FsWatchGuard {
            watcher: Arc::downgrade(self),
            keys,
        }
    }

    fn acquire_checkouts(self: &Arc<Self>, checkouts: HashSet<PathBuf>) -> FsWatchGuard {
        let mut keys = Vec::new();
        let mut missing = Vec::new();
        {
            let mut watches = self.watches.lock().expect("fs watches");
            for checkout in checkouts {
                let key = WatchKey::Checkout(checkout.clone());
                if watches.retain_checkout(&key) {
                    keys.push(key);
                } else {
                    missing.push(checkout);
                }
            }
        }
        // Git and canonicalization run unlocked. Another holder can arrive during preparation.
        let prepared: Vec<_> = missing
            .iter()
            .filter_map(|path| WatchPaths::checkout(path).ok())
            .collect();
        let mut added = false;
        if !prepared.is_empty() {
            let mut watches = self.watches.lock().expect("fs watches");
            for paths in prepared {
                let key = WatchKey::Checkout(paths.root.original.clone());
                if !watches.retain_checkout(&key) {
                    watches.by_key.insert(
                        key.clone(),
                        Watch::new(paths, Sink::Checkout { holders: 1 }),
                    );
                    added = true;
                }
                keys.push(key);
            }
        }
        if added {
            self.queue.wanted_changed();
        }
        FsWatchGuard {
            watcher: Arc::downgrade(self),
            keys,
        }
    }

    fn unregister(&self, keys: &[WatchKey]) {
        let removed = {
            let mut watches = self.watches.lock().expect("fs watches");
            let mut removed = Vec::new();
            for key in keys {
                if let Some(Watch {
                    sink: Sink::Checkout { holders },
                    ..
                }) = watches.by_key.get_mut(key)
                {
                    *holders -= 1;
                    if *holders > 0 {
                        continue;
                    }
                }
                removed.extend(watches.by_key.remove(key));
            }
            removed
        };
        if !removed.is_empty() {
            self.queue.wanted_changed();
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

fn reconcile_watches<W: Watcher>(
    watches: &Mutex<FsWatches>,
    cache: &Weak<Cache>,
    backend: &mut notify::Result<W>,
    installed: &mut HashSet<PathBuf>,
) {
    let wanted: HashSet<_> = watches
        .lock()
        .expect("fs watches")
        .by_key
        .values()
        .flat_map(|watch| watch.paths.roots().cloned())
        .collect();
    let mut failures = HashMap::new();
    let restarted = match backend {
        // A new registration can share an already installed root.
        _ if wanted == *installed => false,
        Ok(backend) => {
            let mut paths = backend.paths_mut();
            for path in installed.difference(&wanted) {
                if let Err(error) = paths.remove(path) {
                    tracing::debug!(root = %path.display(), %error, "Could not remove filesystem watch");
                }
            }
            for path in wanted.difference(installed) {
                if let Err(error) = paths.add(path, RecursiveMode::Recursive) {
                    failures.insert(path.clone(), error.to_string());
                }
            }
            *installed = wanted;
            installed.retain(|path| !failures.contains_key(path));
            // FSEvents stops the stream when paths_mut opens, including when add fails.
            if let Err(error) = paths.commit() {
                for path in installed.drain() {
                    failures.insert(path, error.to_string());
                }
            }
            W::kind() == notify::WatcherKind::Fsevent
        }
        Err(error) => {
            failures.extend(wanted.into_iter().map(|path| (path, error.to_string())));
            false
        }
    };
    finish_watches(watches, cache, installed, &failures, restarted);
}

fn finish_watches(
    watches: &Mutex<FsWatches>,
    cache: &Weak<Cache>,
    installed: &HashSet<PathBuf>,
    failures: &HashMap<PathBuf, String>,
    restarted: bool,
) {
    let mut routed = RoutedEvents::default();
    let mut transcript_roots = Vec::new();
    let mut errors = Vec::new();
    {
        let mut watches = watches.lock().expect("fs watches");
        for watch in watches.by_key.values_mut() {
            let was_installed = watch.state == WatchState::Installed;
            if watch.paths.roots().all(|path| installed.contains(path)) {
                watch.state = WatchState::Installed;
                if !was_installed && matches!(watch.sink, Sink::Transcripts { .. }) {
                    transcript_roots.push(watch.paths.root.original.clone());
                }
                if restarted || !was_installed {
                    routed.rescan(watch, None);
                }
            } else if let Some((path, error)) = watch
                .paths
                .roots()
                .find_map(|path| failures.get(path).map(|error| (path, error)))
            {
                if watch.state != WatchState::Failed {
                    errors.push((path.clone(), error.clone()));
                    if let Sink::Paths(callback) = &watch.sink {
                        routed
                            .paths
                            .push((callback.clone(), Err(notify::Error::generic(error))));
                    }
                }
                watch.state = WatchState::Failed;
                if was_installed && matches!(watch.sink, Sink::Checkout { .. }) {
                    routed.checkout.insert(watch.paths.root.original.clone());
                }
            } else {
                watch.state = WatchState::Pending;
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
    paths: Vec<(PathCallback, notify::Result<Vec<String>>)>,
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
                    |message| Err(notify::Error::generic(message)),
                );
                self.paths.push((callback.clone(), result));
            }
            Sink::Transcripts { .. } => self.rescan_transcripts = true,
            Sink::Checkout { .. } => {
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
    events: Vec<notify::Result<notify::Event>>,
    overflowed: bool,
) {
    if events.is_empty() && !overflowed {
        return;
    }
    let error = events
        .iter()
        .find_map(|event| event.as_ref().err())
        .map(ToString::to_string);
    let rescan =
        overflowed || error.is_some() || events.iter().flatten().any(notify::Event::need_rescan);
    let mut routed = RoutedEvents::default();
    {
        let watches = watches.lock().expect("fs watches");
        for watch in watches.by_key.values() {
            if rescan {
                routed.rescan(watch, error.as_deref());
                continue;
            }
            let events = events.iter().flatten();
            match &watch.sink {
                Sink::Paths(callback) => {
                    let paths: Vec<_> = events
                        .flat_map(|event| &event.paths)
                        .filter_map(|path| watch.paths.relative(path))
                        .collect();
                    if !paths.is_empty() {
                        routed.paths.push((callback.clone(), Ok(paths)));
                    }
                }
                Sink::Transcripts { store } => {
                    for event in events {
                        for path in &event.paths {
                            let root = &watch.paths.root;
                            if let Some(relative) = root.relative(path) {
                                let created = event.kind.is_create();
                                routed.transcripts.record(path, store.as_deref(), created);
                                // The backend watches the resolved root, but readers can
                                // hold the path through the configured transcript home.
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
                }
                Sink::Checkout { .. } => {
                    if events
                        .flat_map(|event| &event.paths)
                        .any(|path| watch.paths.matches(path))
                    {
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
