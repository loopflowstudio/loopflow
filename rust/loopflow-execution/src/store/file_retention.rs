//! Bounded files in a Loopflow home: diagnostic log rotation and pruning of
//! expired captures, terminal snapshots, process logs, deliveries, backups and locks.

use super::retention::HistoryRetention;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use loopflow_storage::lock_file;
use loopflow_storage::migration_runner;
use loopflow_storage::sqlite::ActiveFileOwners;
use sha2::{Digest, Sha256};

use crate::store::StoreResult;

pub const LF_LOG_MAX_BYTES: u64 = 32 * 1024 * 1024;
/// Active `lf.log` plus `lf.log.1..=lf.log.3` (4 files total).
pub const LF_LOG_KEEP_FILES: usize = 4;
pub const PROCESS_LOG_MAX_AGE_SECS: i64 = 30 * 24 * 60 * 60;
pub const DELIVERY_MAX_AGE_SECS: i64 = 7 * 24 * 60 * 60;
pub const BACKUP_FRONTIER_AGE_SECS: i64 = 7 * 24 * 60 * 60;
/// Grace window so brand-new transient locks whose owner row has not committed
/// yet are left untouched even if momentarily unlocked.
const TRANSIENT_LOCK_GRACE_SECS: i64 = 5 * 60;
/// Grace margin when comparing a delivery's mtime against a live agent's start.
const LIVE_DELIVERY_GRACE_SECS: i64 = 60;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct FileRetentionReport {
    pub captures_removed: usize,
    pub capture_allocated_bytes: u64,
    pub review_pages_removed: usize,
    pub screens_removed: usize,
    pub by_entry: HashMap<PathBuf, u64>,
    pub warnings: Vec<String>,
    pub truncated: bool,
    pub log_rotated: bool,
    pub process_logs_removed: usize,
    pub deliveries_removed: usize,
    pub backups_removed: usize,
    pub lock_files_removed: usize,
}

impl FileRetentionReport {
    pub fn any(&self) -> bool {
        !self.warnings.is_empty()
            || self.captures_removed > 0
            || self.review_pages_removed > 0
            || self.screens_removed > 0
            || self.log_rotated
            || self.process_logs_removed > 0
            || self.deliveries_removed > 0
            || self.backups_removed > 0
            || self.lock_files_removed > 0
    }
}

/// Rotate `logs/lf.log` and prune stale files for the home owning `database`.
pub fn prune(
    database: &Path,
    now: i64,
    retention: HistoryRetention,
    dry_run: bool,
) -> StoreResult<FileRetentionReport> {
    prune_with_budget(database, now, retention, dry_run, &mut ScanBudget::new())
}

pub(crate) struct ScanBudget {
    pub remaining: usize,
    start: std::time::SystemTime,
    max_duration: std::time::Duration,
}

impl ScanBudget {
    pub fn new() -> Self {
        Self::with_limits(2_000_000, std::time::Duration::from_secs(120))
    }

    pub fn with_limits(remaining: usize, max_duration: std::time::Duration) -> Self {
        Self {
            remaining,
            max_duration,
            start: std::time::SystemTime::now(),
        }
    }

    pub fn expired(&self) -> bool {
        self.start.elapsed().is_ok_and(|t| t >= self.max_duration)
    }

    pub fn visit(&mut self) -> bool {
        if self.remaining == 0 || self.expired() {
            return false;
        }
        self.remaining -= 1;
        true
    }
}

pub(crate) fn prune_with_budget(
    database: &Path,
    now: i64,
    retention: HistoryRetention,
    dry_run: bool,
    budget: &mut ScanBudget,
) -> StoreResult<FileRetentionReport> {
    let Some(home) = database.parent() else {
        return Ok(FileRetentionReport::default());
    };
    let mut cleanup = Cleanup::new(home, dry_run, budget);
    match rotate(&mut cleanup, LF_LOG_MAX_BYTES, LF_LOG_KEEP_FILES) {
        Ok(rotated) => cleanup.report.log_rotated = rotated,
        Err(error) => cleanup
            .report
            .warnings
            .push(format!("diagnostic log rotation failed: {error}")),
    }
    if !database.exists() {
        return Ok(cleanup.report);
    }
    let store = crate::store::opening::open_read_only_validated(database)?;
    let owners = store.active_file_owners()?;
    drop(store);

    cleanup.report.process_logs_removed = prune_process_logs(&mut cleanup, &owners, now);
    cleanup.report.deliveries_removed = prune_context_deliveries(&mut cleanup, &owners, now);
    cleanup.report.backups_removed = prune_backups(&mut cleanup, database, &owners, now);
    cleanup.report.lock_files_removed = prune_lock_files(&mut cleanup, database, &owners, now);
    cleanup.screens(&owners, now);
    cleanup.track(&home.join("review"));
    cleanup.track(&home.join("runs"));
    let machines = home.join("machines");
    cleanup.track(&machines);
    if let Some(cutoff) = retention.cutoff(now) {
        cleanup.review_pages(cutoff);
        cleanup.captures(home, &owners, cutoff);
        for origin in directories(&machines) {
            cleanup.captures(&origin, &owners, cutoff);
        }
    }
    Ok(cleanup.report)
}

struct Cleanup<'a> {
    home: &'a Path,
    dry_run: bool,
    report: FileRetentionReport,
    seen: HashSet<(u64, u64)>,
    budget: &'a mut ScanBudget,
}

fn directory(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.is_dir())
}

fn entries(path: &Path) -> impl Iterator<Item = fs::DirEntry> {
    directory(path)
        .then(|| fs::read_dir(path).ok())
        .flatten()
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
}

fn directories(path: &Path) -> impl Iterator<Item = PathBuf> {
    entries(path)
        .map(|e| e.path())
        .filter(|path| directory(path))
}

impl<'a> Cleanup<'a> {
    fn new(home: &'a Path, dry_run: bool, budget: &'a mut ScanBudget) -> Self {
        Self {
            home,
            dry_run,
            report: FileRetentionReport::default(),
            seen: HashSet::new(),
            budget,
        }
    }

    // A covered entry with no removals reports zero. Unmanaged entries stay null.
    fn track(&mut self, path: &Path) {
        if let Ok(relative) = path.strip_prefix(self.home) {
            self.report.by_entry.entry(relative.into()).or_default();
        }
    }

    fn credit(&mut self, path: &Path, meta: &fs::Metadata) -> u64 {
        if !self.seen.insert((meta.dev(), meta.ino())) {
            return 0;
        }
        let bytes = meta.blocks() * 512;
        if let Some(name) = path
            .strip_prefix(self.home)
            .ok()
            .and_then(|p| p.iter().next())
        {
            *self.report.by_entry.entry(name.into()).or_default() += bytes;
        }
        bytes
    }

    fn remove(&mut self, path: &Path, lock: bool) -> bool {
        let Ok(meta) = path.symlink_metadata() else {
            return false;
        };
        if !meta.is_file() {
            return false;
        }
        let result = if lock {
            lock_file::try_remove_if_unlocked(path, self.dry_run)
        } else if self.dry_run {
            Ok(true)
        } else {
            fs::remove_file(path).map(|_| true)
        };
        match result {
            Ok(true) => {
                self.credit(path, &meta);
                true
            }
            Ok(false) => false,
            Err(err) => {
                self.report
                    .warnings
                    .push(format!("{}: {err}", path.display()));
                false
            }
        }
    }

    fn review_pages(&mut self, cutoff: i64) {
        for work in entries(&self.home.join("review")) {
            let root = work.path();
            if !self.budget.visit() {
                self.report.truncated = true;
                break;
            }
            if !directory(&root) {
                continue;
            }
            // Keep the age check and unlink together across a concurrent refresh.
            let _lock = match crate::machine::files::open_directory(&root).and_then(|dir| {
                dir.lock()?;
                Ok(dir)
            }) {
                Ok(lock) => lock,
                Err(error) => {
                    self.report
                        .warnings
                        .push(format!("{}: {error}", root.display()));
                    continue;
                }
            };
            let before = self.report.review_pages_removed;
            let mut pending = vec![root.clone()];
            'walk: while let Some(dir) = pending.pop() {
                for entry in entries(&dir) {
                    if !self.budget.visit() {
                        self.report.truncated = true;
                        break 'walk;
                    }
                    let path = entry.path();
                    if directory(&path) {
                        pending.push(path);
                    } else if crate::git::scratch::is_review_page(&path)
                        && modified_unix(&path).is_some_and(|time| time < cutoff)
                        && self.remove(&path, false)
                    {
                        self.report.review_pages_removed += 1;
                    }
                }
            }
            if !self.dry_run && before != self.report.review_pages_removed {
                crate::observe::invalidate_scratch_pages(&root);
            }
            if self.report.truncated {
                break;
            }
        }
    }

    fn screens(&mut self, owners: &ActiveFileOwners, now: i64) {
        let dir = self.home.join("screens");
        self.track(&dir);
        for entry in entries(&dir) {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            let Some(mtime) = modified_unix(&path) else {
                continue;
            };
            let age = now.saturating_sub(mtime);
            let expired = name.ends_with(".ghostsnp")
                || (name.ends_with(".screen.draft") && age >= TRANSIENT_LOCK_GRACE_SECS)
                || name.strip_suffix(".screen").is_some_and(|id| {
                    age >= PROCESS_LOG_MAX_AGE_SECS
                        && !owners.active_session_ids.contains(id)
                        && !owners.active_shell_terminals.contains(id)
                });
            if expired && self.remove(&path, false) {
                self.report.screens_removed += 1;
            }
        }
    }

    fn captures(&mut self, root: &Path, owners: &ActiveFileOwners, cutoff: i64) {
        for shard in directories(&root.join("runs")) {
            let mut removed = false;
            for path in directories(&shard) {
                if self.report.truncated {
                    return;
                }
                let Some(key) = path.file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                if owners.active_artifact_keys.contains(key)
                    || crate::session_record::record_dir(root, key).as_ref() != Some(&path)
                {
                    continue;
                }
                match self.expire_capture(&path, cutoff) {
                    Ok(true) => removed = true,
                    Ok(false) => {}
                    Err(err) => self
                        .report
                        .warnings
                        .push(format!("{}: {err}", path.display())),
                }
            }
            if removed && !self.dry_run {
                let _ = fs::remove_dir(&shard);
            }
        }
    }

    fn expire_capture(&mut self, path: &Path, cutoff: i64) -> std::io::Result<bool> {
        // A finite policy is at least one day, so this also covers launch grace.
        let mut pending = vec![path.to_path_buf()];
        let mut files = Vec::new();
        while let Some(item) = pending.pop() {
            if !self.budget.visit() {
                self.report.truncated = true;
                self.report
                    .warnings
                    .push("Capture scan reached its limit".into());
                return Ok(false);
            }
            let meta = item.symlink_metadata()?;
            if meta.mtime() >= cutoff || meta.is_symlink() {
                return Ok(false);
            }
            if meta.is_dir() {
                for entry in fs::read_dir(&item)? {
                    if pending.len() >= self.budget.remaining {
                        self.report.truncated = true;
                        return Err(std::io::Error::other("capture exceeds scan limit"));
                    }
                    pending.push(entry?.path());
                }
            } else if !meta.is_file() {
                return Ok(false);
            }
            files.push(meta);
        }
        if !self.dry_run {
            fs::remove_dir_all(path)?;
        }
        for meta in files {
            self.report.capture_allocated_bytes += self.credit(path, &meta);
        }
        self.report.captures_removed += 1;
        Ok(true)
    }
}

/// Rotate `<home>/logs/lf.log` when it reaches `max_bytes`, keeping at most
/// `keep_files` total files (`lf.log` plus `lf.log.1..lf.log.<keep_files-1>`).
///
/// Uses atomic renames (never truncating in place): writers that open per event
/// create a fresh `lf.log` on their next line, and any writer holding an open
/// descriptor finishes writing cleanly into `lf.log.1`.
fn rotate(cleanup: &mut Cleanup<'_>, max_bytes: u64, keep_files: usize) -> std::io::Result<bool> {
    let logs = cleanup.home.join("logs");
    cleanup.track(&logs);
    if !directory(&logs) {
        return Ok(false);
    }
    let active = logs.join("lf.log");
    let size = match fs::symlink_metadata(&active) {
        Ok(meta) if meta.is_file() => meta.len(),
        Ok(_) => return Ok(false),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    if size < max_bytes {
        return Ok(false);
    }
    let max_rotated = keep_files.saturating_sub(1);
    if max_rotated == 0 {
        cleanup.remove(&active, false);
        return Ok(true);
    }
    // Remove any excess rotated generations first.
    if let Ok(entries) = fs::read_dir(&logs) {
        for entry in entries.filter_map(Result::ok) {
            let name = entry.file_name();
            if let Some(index) = name
                .to_str()
                .and_then(|s| s.strip_prefix("lf.log."))
                .and_then(|n| n.parse::<usize>().ok())
            {
                if index >= max_rotated {
                    cleanup.remove(&entry.path(), false);
                }
            }
        }
    }
    if cleanup.dry_run {
        return Ok(true);
    }
    for idx in (1..max_rotated).rev() {
        let from = logs.join(format!("lf.log.{idx}"));
        let to = logs.join(format!("lf.log.{}", idx + 1));
        if from.symlink_metadata().is_ok_and(|m| m.is_file()) {
            fs::rename(&from, &to)?;
        }
    }
    fs::rename(&active, logs.join("lf.log.1"))?;
    Ok(true)
}

fn modified_unix(path: &Path) -> Option<i64> {
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    let modified = meta.modified().ok()?;
    let duration = modified.duration_since(UNIX_EPOCH).ok()?;
    i64::try_from(duration.as_secs()).ok()
}

fn process_id_active(stem: &str, active: &HashSet<String>) -> bool {
    if active.contains(stem) {
        return true;
    }
    // Graph logs can carry a prefix before the UUID, e.g. `repository-release-<uuid>`.
    // Check the ASCII `-` byte before slicing so non-ASCII filenames cannot split a UTF-8 char.
    if stem.len() > 36 && stem.as_bytes()[stem.len() - 37] == b'-' {
        let tail = &stem[stem.len() - 36..];
        if active.contains(tail) {
            return true;
        }
    }
    false
}

fn prune_process_logs(cleanup: &mut Cleanup<'_>, owners: &ActiveFileOwners, now: i64) -> usize {
    let logs = cleanup.home.join("logs");
    let mut removed = 0;
    for entry in entries(&logs) {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Some(stem) = name
            .strip_prefix("terminal-")
            .or_else(|| name.strip_prefix("graph-"))
            .and_then(|rest| rest.strip_suffix(".log"))
        else {
            continue;
        };
        let path = entry.path();
        let Some(mtime) = modified_unix(&path) else {
            continue;
        };
        if now.saturating_sub(mtime) < PROCESS_LOG_MAX_AGE_SECS {
            continue;
        }
        if process_id_active(stem, &owners.active_process_ids) {
            continue;
        }
        if cleanup.remove(&path, false) {
            removed += 1;
        }
    }
    removed
}

#[derive(serde::Deserialize)]
struct DeliveryIdentityOnly {
    identity: Option<DeliverySessionOnly>,
}

#[derive(serde::Deserialize)]
struct DeliverySessionOnly {
    session: String,
}

fn prune_context_deliveries(
    cleanup: &mut Cleanup<'_>,
    owners: &ActiveFileOwners,
    now: i64,
) -> usize {
    let dir = cleanup.home.join("context-deliveries");
    cleanup.track(&dir);
    let mut removed = 0;
    for entry in entries(&dir) {
        let path = entry.path();
        // `.thread` and `.store-gap` markers carry state and stay.
        let agent = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_prefix("agy-")?.strip_suffix(".env"));
        if agent.is_none() && path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let Some(mtime) = modified_unix(&path) else {
            continue;
        };
        if now.saturating_sub(mtime) < DELIVERY_MAX_AGE_SECS {
            continue;
        }
        if let Some(agent) = agent {
            // A crash may leave a private launch environment behind.
            if !owners.active_process_ids.contains(agent) && cleanup.remove(&path, false) {
                removed += 1;
            }
            continue;
        }
        let launch_active = fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<DeliveryIdentityOnly>(&bytes).ok())
            .and_then(|delivery| delivery.identity)
            .is_some_and(|identity| {
                owners
                    .live_session_agents
                    .get(&identity.session)
                    .is_some_and(|started_at| {
                        started_at.is_none_or(|started| {
                            mtime >= started.saturating_sub(LIVE_DELIVERY_GRACE_SECS)
                        })
                    })
            });
        if launch_active {
            continue;
        }
        if cleanup.remove(&path, false) {
            removed += 1;
        }
    }
    removed
}

fn prune_backups(
    cleanup: &mut Cleanup<'_>,
    database: &Path,
    owners: &ActiveFileOwners,
    now: i64,
) -> usize {
    let before = migration_runner::migration_backups(database);
    if before.is_empty() {
        return 0;
    }
    let Some(applied_at) = owners.latest_migration_applied_at else {
        return 0;
    };
    let kept = if now.saturating_sub(applied_at) >= BACKUP_FRONTIER_AGE_SECS {
        0
    } else if before.len() > 1 {
        1
    } else {
        return 0;
    };
    before
        .iter()
        .take(before.len() - kept)
        .filter(|path| {
            if !cleanup.remove(path, false) {
                return false;
            }
            for suffix in ["-shm", "-wal"] {
                let mut sidecar = path.as_os_str().to_owned();
                sidecar.push(suffix);
                cleanup.remove(Path::new(&sidecar), false);
            }
            true
        })
        .count()
}

fn prune_lock_files(
    cleanup: &mut Cleanup<'_>,
    database: &Path,
    owners: &ActiveFileOwners,
    now: i64,
) -> usize {
    let mut removed = 0;
    let canonical_db = database
        .canonicalize()
        .unwrap_or_else(|_| database.to_path_buf());

    let active = owners
        .active_retirements
        .iter()
        .map(|id| format!("{id}.lock"))
        .collect();
    removed += prune_lock_dir(
        cleanup,
        &cleanup.home.join("workspace-locks"),
        &active,
        |name| name.ends_with(".lock"),
        Some(TRANSIENT_LOCK_GRACE_SECS),
        now,
    );

    // 1. `<db>.session-locks/<sha256(fence_locator)>`
    let active_fences: HashSet<String> = owners
        .active_fence_locators
        .iter()
        .map(|locator| hex::encode(Sha256::digest(locator.as_bytes())))
        .collect();
    removed += prune_lock_dir(
        cleanup,
        &canonical_db.with_extension("session-locks"),
        &active_fences,
        |_| true,
        None,
        now,
    );

    // 2. `<home>/human-sessions/.<sha256(session_id)[..16]>.launch.lock`
    let active_human_locks: HashSet<String> = owners
        .active_session_ids
        .iter()
        .map(|id| {
            let digest = hex::encode(&Sha256::digest(id.as_bytes())[..16]);
            format!(".{digest}.launch.lock")
        })
        .collect();
    removed += prune_lock_dir(
        cleanup,
        &cleanup.home.join("human-sessions"),
        &active_human_locks,
        |name| name.starts_with('.') && name.ends_with(".launch.lock"),
        None,
        now,
    );

    // 3. `<home>/creation-locks/<sha256(request_id)>`
    let active_creations: HashSet<String> = owners
        .active_creation_requests
        .iter()
        .map(|id| hex::encode(Sha256::digest(id.as_bytes())))
        .collect();
    removed += prune_lock_dir(
        cleanup,
        &cleanup.home.join("creation-locks"),
        &active_creations,
        |_| true,
        Some(TRANSIENT_LOCK_GRACE_SECS),
        now,
    );

    // 4. `<db>.admission/<sha256(checkout_or_ancestor)>`
    let mut active_admissions = HashSet::new();
    for checkout in &owners.active_checkouts {
        let canonical = crate::store::canonicalize_with_missing_tail(checkout)
            .unwrap_or_else(|_| checkout.to_path_buf());
        for path in canonical.ancestors() {
            active_admissions.insert(hex::encode(Sha256::digest(
                path.as_os_str().as_encoded_bytes(),
            )));
        }
    }
    removed += prune_lock_dir(
        cleanup,
        &canonical_db.with_extension("admission"),
        &active_admissions,
        |_| true,
        Some(TRANSIENT_LOCK_GRACE_SECS),
        now,
    );

    removed
}

fn prune_lock_dir(
    cleanup: &mut Cleanup<'_>,
    dir: &Path,
    active_names: &HashSet<String>,
    matches_name: impl Fn(&str) -> bool,
    grace_secs: Option<i64>,
    now: i64,
) -> usize {
    cleanup.track(dir);
    let mut removed = 0;
    for entry in entries(dir) {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !matches_name(name) || active_names.contains(name) {
            continue;
        }
        let path = entry.path();
        if let Some(grace) = grace_secs {
            if modified_unix(&path).is_some_and(|mtime| now.saturating_sub(mtime) < grace) {
                continue;
            }
        }
        if cleanup.remove(&path, true) {
            removed += 1;
        }
    }
    removed
}

#[cfg(test)]
fn set_mtime(path: &Path, unix_secs: i64) {
    let secs = u64::try_from(unix_secs.max(0)).unwrap();
    let time = UNIX_EPOCH + std::time::Duration::from_secs(secs);
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(time)
        .unwrap();
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Write;
    use std::path::PathBuf;

    use loopflow_model::id::{AgentProcessId, LfProcessId};
    use loopflow_storage::graph_process::ExecutionStart;
    use loopflow_storage::lock_file;
    use sha2::{Digest, Sha256};

    use super::{
        prune, set_mtime, BACKUP_FRONTIER_AGE_SECS, DELIVERY_MAX_AGE_SECS, PROCESS_LOG_MAX_AGE_SECS,
    };
    use crate::context_block::{ContextDelivery, SessionIdentity};

    #[test]
    fn diagnostic_log_rotates_keeps_cap_and_open_writers_finish_cleanly() {
        let home = tempfile::tempdir().unwrap();
        let logs = home.path().join("logs");
        fs::create_dir_all(&logs).unwrap();
        let active = logs.join("lf.log");

        // Hold an open O_APPEND descriptor across rotation to prove it stays writable
        // and its bytes land in `lf.log.1`, while new appends start a fresh `lf.log`.
        fs::write(&active, "first-generation-payload\n").unwrap();
        let mut open_writer = fs::OpenOptions::new().append(true).open(&active).unwrap();

        let mut budget = super::ScanBudget::new();
        let mut cleanup = super::Cleanup::new(home.path(), false, &mut budget);
        assert!(!super::rotate(&mut cleanup, 1024, 4).unwrap());
        assert!(super::rotate(&mut cleanup, 10, 4).unwrap());

        writeln!(open_writer, "late-line-on-old-fd").unwrap();
        drop(open_writer);

        let rotated1 = fs::read_to_string(logs.join("lf.log.1")).unwrap();
        assert!(rotated1.contains("first-generation-payload"));
        assert!(rotated1.contains("late-line-on-old-fd"));
        assert!(!active.exists());

        // New writers create a fresh lf.log; rotating 4 more times keeps only 3 rotated + active (4 files).
        for gen in 2..=6 {
            fs::write(&active, format!("generation-{gen}-payload\n")).unwrap();
            assert!(super::rotate(&mut cleanup, 10, 4).unwrap());
        }
        fs::write(&active, "current-active\n").unwrap();

        assert!(logs.join("lf.log").exists());
        assert!(logs.join("lf.log.1").exists());
        assert!(logs.join("lf.log.2").exists());
        assert!(logs.join("lf.log.3").exists());
        assert!(!logs.join("lf.log.4").exists());
        assert_eq!(
            fs::read_to_string(logs.join("lf.log.1")).unwrap(),
            "generation-6-payload\n"
        );
        assert_eq!(
            fs::read_to_string(logs.join("lf.log.3")).unwrap(),
            "generation-4-payload\n"
        );
    }

    #[test]
    fn review_evidence_expires_with_history_and_respects_scan_budget() {
        use super::HistoryRetention::{Days, Forever};
        let home = tempfile::tempdir().unwrap();
        let db = home.path().join("loopflow.db");
        drop(crate::store::opening::open_ephemeral(&db).unwrap());
        let dir = home.path().join("review/work/.lf/scratch/nested");
        fs::create_dir_all(&dir).unwrap();
        let old = dir.join("old.html");
        let recent = dir.join("recent.html");
        let outside = home.path().join("outside.html");
        for path in [&old, &recent, &outside] {
            fs::write(path, "html").unwrap();
        }
        std::os::unix::fs::symlink(home.path(), dir.join("linked")).unwrap();
        let now = time::OffsetDateTime::now_utc().unix_timestamp();
        set_mtime(&old, now - 45 * 86400);
        set_mtime(&outside, now - 45 * 86400);
        assert_eq!(
            prune(&db, now, Forever, false)
                .unwrap()
                .review_pages_removed,
            0
        );
        let mut budget = super::ScanBudget::new();
        budget.remaining = 1;
        assert!(
            super::prune_with_budget(&db, now, Days(30), false, &mut budget)
                .unwrap()
                .truncated
        );
        let preview = prune(&db, now, Days(30), true).unwrap();
        assert_eq!(preview.review_pages_removed, 1);
        assert!(preview
            .by_entry
            .contains_key(std::path::Path::new("review")));
        assert!(old.exists());
        assert_eq!(preview, prune(&db, now, Days(30), false).unwrap());
        assert!(!old.exists());
        assert!(recent.exists() && outside.exists());
    }

    #[test]
    fn preview_and_prune_preserve_owned_recent_and_linked_captures() {
        use super::HistoryRetention::{Days, Forever};
        use crate::session_record::{new_artifact_key, record_dir};
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let db = home.join("loopflow.db");
        let store = crate::store::opening::open_ephemeral(&db).unwrap();
        let now = time::OffsetDateTime::now_utc().unix_timestamp() + 45 * 86400;
        let capture = |root: &std::path::Path| {
            let key = new_artifact_key();
            let path = record_dir(root, &key).unwrap();
            fs::create_dir_all(&path).unwrap();
            fs::write(path.join("manifest"), "capture").unwrap();
            (key, path)
        };
        let (key, live) = capture(home);
        let (idle_key, idle) = capture(home);
        let (_, old) = capture(home);
        let (_, remote) = capture(&home.join("machines/origin"));
        let (_, recent) = capture(home);
        set_mtime(&recent.join("manifest"), now - 10 * 86400);
        let outside = tempfile::tempdir().unwrap();
        let (_, external) = capture(outside.path());
        symlink(outside.path(), home.join("machines/linked")).unwrap();
        let (_, linked) = capture(home);
        symlink(&external, linked.join("link")).unwrap();
        store.test_session("live", &key);
        store.test_session("idle", &idle_key);
        store.conn.lock().unwrap().execute_batch(
            "UPDATE agent_sessions SET agent_process_id='agent',attachment_token='agent',agent_started_at=1 WHERE id='live';
             UPDATE agent_sessions SET interactive=1,agent_started_at=1,idle_stopped_at=2,agent_ended_at=2 WHERE id='idle';"
        ).unwrap();
        assert_eq!(
            store.active_file_owners().unwrap().active_artifact_keys,
            std::collections::HashSet::from([key, idle_key])
        );
        assert_eq!(
            super::modified_unix(&recent.join("manifest")),
            Some(now - 10 * 86400)
        );
        drop(store);
        let screens = home.join("screens");
        let locks = home.join("workspace-locks");
        fs::create_dir(&screens).unwrap();
        fs::create_dir(&locks).unwrap();
        for name in [
            "live.screen",
            "ended.screen",
            "old.ghostsnp",
            "old.screen.draft",
        ] {
            fs::write(screens.join(name), "screen").unwrap();
        }
        let busy = lock_file::lock_exclusive_verified(&locks.join("busy.lock")).unwrap();
        fs::write(locks.join("old.lock"), "").unwrap();
        let forever = prune(&db, now, Forever, true).unwrap();
        assert_eq!(forever.captures_removed, 0);
        for name in ["runs", "machines"] {
            assert_eq!(forever.by_entry[std::path::Path::new(name)], 0);
        }
        let preview = prune(&db, now, Days(30), true).unwrap();
        assert!(old.exists() && remote.exists() && locks.join("old.lock").exists());

        assert!(preview.capture_allocated_bytes > 0);
        assert_eq!(preview.screens_removed, 3);
        assert_eq!(preview.lock_files_removed, 1);
        assert_eq!(preview, prune(&db, now, Days(30), false).unwrap());
        assert!(!old.exists() && !remote.exists() && !locks.join("old.lock").exists());
        assert!(locks.join("busy.lock").exists() && screens.join("live.screen").exists());
        drop(busy);
        assert!(live.exists(), "live");
        assert!(idle.exists(), "idle");
        assert!(recent.exists(), "recent");
        assert!(linked.exists(), "linked");
        assert!(external.exists(), "external");
        assert_eq!(preview.captures_removed, 2);
    }

    #[test]
    fn prune_removes_ended_logs_deliveries_backups_and_locks_while_preserving_active_ones() {
        let home = tempfile::tempdir().unwrap();
        let db = home.path().join("loopflow.db");
        let store = crate::store::opening::open_ephemeral(&db).unwrap();
        let now = 2_000_000_000_i64;

        // Seed one active Graph and one ended Graph, one active Session with live agent and one ended Session.
        let active_graph = LfProcessId::new();
        let ended_graph = LfProcessId::new();
        for (id, started, cwd) in [
            (&active_graph, now - 100, "/active/checkout"),
            (&ended_graph, now - 500, "/ended/checkout"),
        ] {
            let mut launch = loopflow_storage::test_fixture::graph_launch(id, "probe");
            launch.started = ExecutionStart::reserved(started);
            launch.cwd = Some(cwd.into());
            store.record_graph(&launch, None, None).unwrap();
        }
        store
            .finish_run(
                loopflow_storage::graph_process::RunOwner::GraphRun,
                &ended_graph,
                now - 400,
                Some(0),
                None,
            )
            .unwrap();

        let active_session = "session_00000000000000000000000000000001";
        let ended_session = "session_00000000000000000000000000000002";
        let active_agent = AgentProcessId::new();
        {
            let conn = store.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO agent_sessions(id, title, title_source, fence_locator, created_at, input_published, cwd, completed_at, agent_process_id, agent_started_at, agent_ended_at)
                 VALUES (?1, 'Active', 'human', 'fence-active', ?2, 0, '/active/checkout', NULL, ?3, ?4, NULL)",
                rusqlite::params![active_session, now - 1000, active_agent.as_str(), now - DELIVERY_MAX_AGE_SECS - 100],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO agent_sessions(id, title, title_source, fence_locator, created_at, input_published, cwd, completed_at, agent_process_id, agent_started_at, agent_ended_at)
                 VALUES (?1, 'Ended', 'human', 'fence-ended', ?2, 0, '/ended/checkout', ?3, NULL, NULL, ?3)",
                rusqlite::params![ended_session, now - 2000, now - 1000],
            )
            .unwrap();
            // Mark migrations as applied 8 days ago so the backup is eligible for removal.
            conn.execute(
                "UPDATE schema_migrations SET applied_at = ?1",
                [now - BACKUP_FRONTIER_AGE_SECS - 3600],
            )
            .unwrap();
        }
        drop(store);

        // 1. Process logs (30-day threshold + active-owner guard).
        let logs = home.path().join("logs");
        fs::create_dir_all(&logs).unwrap();
        let old_ended_log = logs.join(format!("graph-{ended_graph}.log"));
        let old_active_log = logs.join(format!("graph-{active_graph}.log"));
        let recent_ended_log = logs.join(format!("terminal-{ended_graph}.log"));
        let old_prefixed_active_log =
            logs.join(format!("graph-repository-release-{active_graph}.log"));
        let old_non_ascii_log = logs.join("graph-日本語ログファイル名テスト用の長い名前.log");
        for p in [
            &old_ended_log,
            &old_active_log,
            &recent_ended_log,
            &old_prefixed_active_log,
            &old_non_ascii_log,
        ] {
            fs::write(p, "log\n").unwrap();
        }
        set_mtime(&old_ended_log, now - PROCESS_LOG_MAX_AGE_SECS - 60);
        set_mtime(&old_active_log, now - PROCESS_LOG_MAX_AGE_SECS - 60);
        set_mtime(
            &old_prefixed_active_log,
            now - PROCESS_LOG_MAX_AGE_SECS - 60,
        );
        set_mtime(&old_non_ascii_log, now - PROCESS_LOG_MAX_AGE_SECS - 60);
        set_mtime(&recent_ended_log, now - 60);

        // 2. Context deliveries (7-day threshold + live launch guard + keep .thread / .store-gap).
        let deliveries = home.path().join("context-deliveries");
        fs::create_dir_all(&deliveries).unwrap();
        let write_delivery = |name: &str, session: Option<&str>, mtime: i64| {
            let path = deliveries.join(name);
            let delivery = ContextDelivery {
                capture_key: None,
                identity: session.map(|s| SessionIdentity {
                    session: s.to_owned(),
                    task: None,
                }),
                repository: None,
                repo: PathBuf::from("/tmp/repo"),
                wave: None,
                skill_file: None,
                references: Vec::new(),
                submitted_docs: None,
                home: home.path().to_path_buf(),
            };
            delivery.save(&path).unwrap();
            set_mtime(&path, mtime);
            path
        };
        let old_ended_delivery = write_delivery(
            "ended.json",
            Some(ended_session),
            now - DELIVERY_MAX_AGE_SECS - 60,
        );
        let old_active_delivery = write_delivery(
            "active.json",
            Some(active_session),
            now - DELIVERY_MAX_AGE_SECS - 60,
        );
        let active_env = deliveries.join(format!("agy-{active_agent}.env"));
        let ended_env = deliveries.join(format!("agy-{}.env", AgentProcessId::new()));
        for path in [&active_env, &ended_env] {
            fs::write(path, "").unwrap();
            set_mtime(path, now - DELIVERY_MAX_AGE_SECS - 60);
        }
        let thread_marker = deliveries.join("ended.thread");
        let gap_marker = deliveries.join("ended.store-gap");
        fs::write(&thread_marker, "thread-1").unwrap();
        fs::write(&gap_marker, "gap").unwrap();
        set_mtime(&thread_marker, now - DELIVERY_MAX_AGE_SECS - 60);
        set_mtime(&gap_marker, now - DELIVERY_MAX_AGE_SECS - 60);

        // 3. Migration backup older than 7-day frontier age.
        let backup = home
            .path()
            .join("loopflow.db.backup-0.15.0-0123456789abcdef");
        fs::write(&backup, "backup-bytes").unwrap();

        // 4. Lock files: ended unlocked goes, active stays, ended-but-held stays.
        let canonical_db = db.canonicalize().unwrap();
        let session_locks = canonical_db.with_extension("session-locks");
        fs::create_dir_all(&session_locks).unwrap();
        let active_fence_file = session_locks.join(hex::encode(Sha256::digest(b"fence-active")));
        let ended_fence_file = session_locks.join(hex::encode(Sha256::digest(b"fence-ended")));
        let busy_ended_file = session_locks.join(hex::encode(Sha256::digest(b"fence-busy-ended")));
        fs::write(&active_fence_file, "").unwrap();
        fs::write(&ended_fence_file, "").unwrap();
        let _busy_guard = lock_file::lock_exclusive_verified(&busy_ended_file).unwrap();

        let human_locks = home.path().join("human-sessions");
        fs::create_dir_all(&human_locks).unwrap();
        let ended_human = human_locks.join(format!(
            ".{}.launch.lock",
            hex::encode(&Sha256::digest(ended_session.as_bytes())[..16])
        ));
        let active_human = human_locks.join(format!(
            ".{}.launch.lock",
            hex::encode(&Sha256::digest(active_session.as_bytes())[..16])
        ));
        fs::write(&ended_human, "").unwrap();
        fs::write(&active_human, "").unwrap();

        let creation_locks = home.path().join("creation-locks");
        fs::create_dir_all(&creation_locks).unwrap();
        let stale_creation = creation_locks.join(hex::encode(Sha256::digest(b"finished-req")));
        fs::write(&stale_creation, "").unwrap();
        set_mtime(&stale_creation, now - 600);

        let admission_locks = canonical_db.with_extension("admission");
        fs::create_dir_all(&admission_locks).unwrap();
        let stale_admission = admission_locks.join(hex::encode(Sha256::digest(b"/ended/checkout")));
        let active_admission =
            admission_locks.join(hex::encode(Sha256::digest(b"/active/checkout")));
        fs::write(&stale_admission, "").unwrap();
        fs::write(&active_admission, "").unwrap();
        set_mtime(&stale_admission, now - 600);
        set_mtime(&active_admission, now - 600);

        let preview = prune(&db, now, super::HistoryRetention::Days(30), true).unwrap();
        assert!(old_ended_log.exists() && backup.exists() && stale_creation.exists());
        let report = prune(&db, now, super::HistoryRetention::Days(30), false).unwrap();
        assert_eq!(preview, report);
        assert_eq!(report.process_logs_removed, 2);
        assert_eq!(report.deliveries_removed, 2);
        assert_eq!(report.backups_removed, 1);
        assert_eq!(report.lock_files_removed, 4);

        assert!(!old_ended_log.exists());
        assert!(!old_non_ascii_log.exists());
        assert!(old_active_log.exists());
        assert!(old_prefixed_active_log.exists());
        assert!(recent_ended_log.exists());

        assert!(!old_ended_delivery.exists());
        assert!(old_active_delivery.exists());
        assert!(active_env.exists());
        assert!(!ended_env.exists());
        assert!(thread_marker.exists());
        assert!(gap_marker.exists());

        assert!(!backup.exists());

        assert!(active_fence_file.exists());
        assert!(!ended_fence_file.exists());
        assert!(busy_ended_file.exists());
        assert!(active_human.exists());
        assert!(!ended_human.exists());
        assert!(!stale_creation.exists());
        assert!(!stale_admission.exists());
        assert!(active_admission.exists());
    }
}
