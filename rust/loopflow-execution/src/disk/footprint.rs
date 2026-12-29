use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::time::Duration;

use super::report::{allocated_bytes, Scan};
use super::size;
use crate::process::diagnosis::Check;
use crate::store::file_retention::ScanBudget;

const GIB: u64 = 1 << 30;
pub const FOOTPRINT_WARNING_BYTES: u64 = 10 * GIB;

#[derive(Debug, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct Footprint {
    pub store_bytes: u64,
    pub wal_bytes: u64,
    pub migration_backups_bytes: u64,
    pub captures_bytes: u64,
    pub binaries_bytes: u64,
    pub total_bytes: u64,
    pub warning_threshold_bytes: u64,
    pub truncated: bool,
    pub unreadable_paths: usize,
}

impl Footprint {
    pub fn check(&self) -> Check {
        let mut detail = format!(
            "{} of a {} GiB limit: store {}, WAL {}, migration backups {}, Session captures {}, binaries {}. Checkouts and build output are not counted: lf doctor --disk.",
            size(self.total_bytes), self.warning_threshold_bytes / GIB,
            size(self.store_bytes), size(self.wal_bytes), size(self.migration_backups_bytes),
            size(self.captures_bytes), size(self.binaries_bytes)
        );
        let over = self.total_bytes > self.warning_threshold_bytes;
        if self.truncated {
            detail.push_str(" Partial scan reached the time or entry limit.");
        }
        if self.unreadable_paths > 0 {
            detail.push_str(&format!(" Unreadable paths: {}.", self.unreadable_paths));
        }
        if over {
            detail.push_str(" lf doctor --prune removes expired captures and old backups.");
        }
        if over || self.truncated || self.unreadable_paths > 0 {
            Check::warn("footprint", detail)
        } else {
            Check::ok("footprint", detail)
        }
    }
}

impl Scan {
    fn metadata(&mut self, path: &Path) -> Option<fs::Metadata> {
        match path.symlink_metadata() {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            result => self.note(path, result),
        }
    }

    fn file(&mut self, path: &Path, seen: &mut HashSet<(u64, u64)>) -> u64 {
        self.metadata(path)
            .filter(fs::Metadata::is_file)
            .and_then(|meta| allocated_bytes(&meta, seen))
            .unwrap_or(0)
    }

    fn tree(&mut self, path: &Path, seen: &mut HashSet<(u64, u64)>) -> u64 {
        if !self.truncated && self.metadata(path).is_some_and(|m| m.is_dir()) {
            self.allocated(path, seen)
        } else {
            0
        }
    }

    fn sum_entries(
        &mut self,
        dir: &Path,
        mut measure: impl FnMut(&mut Self, fs::DirEntry) -> u64,
    ) -> u64 {
        if self.truncated || !self.metadata(dir).is_some_and(|m| m.is_dir()) {
            return 0;
        }
        let Some(entries) = self.note(dir, fs::read_dir(dir)) else {
            return 0;
        };
        let mut bytes = 0;
        for entry in entries {
            if self.truncated || !self.budget.visit() {
                self.truncated = true;
                break;
            }
            if let Some(entry) = self.note(dir, entry) {
                bytes += measure(self, entry);
            }
        }
        bytes
    }
}

pub(crate) fn footprint(database: &Path, install: Option<&Path>) -> Footprint {
    footprint_with_budget(
        database,
        install,
        ScanBudget::with_limits(200_000, Duration::from_secs(2)),
    )
}

fn footprint_with_budget(database: &Path, install: Option<&Path>, budget: ScanBudget) -> Footprint {
    let home = database.parent().expect("database has a parent");
    let mut scan = Scan::new(budget);
    let mut seen = HashSet::new();
    let history = loopflow_storage::history::history_path(database);
    let store_bytes = scan.file(database, &mut seen) + scan.file(&history, &mut seen);
    let mut wal_bytes = 0;
    for db in [database, &history] {
        for suffix in ["-wal", "-shm"] {
            let mut path = db.as_os_str().to_owned();
            path.push(suffix);
            wal_bytes += scan.file(Path::new(&path), &mut seen);
        }
    }
    let mut prefix = database.file_name().expect("database filename").to_owned();
    prefix.push(".backup-");
    let migration_backups_bytes = scan.sum_entries(home, |scan, entry| {
        if entry
            .file_name()
            .as_encoded_bytes()
            .starts_with(prefix.as_encoded_bytes())
        {
            scan.file(&entry.path(), &mut seen)
        } else {
            0
        }
    });
    let mut binaries_bytes = scan.tree(&home.join("bin"), &mut seen);
    if let Some(root) = install {
        for dir in ["artifacts", "gates"] {
            binaries_bytes += scan.tree(&root.join(dir), &mut seen);
        }
    }
    // Captures can exhaust the budget. Measure the smaller buckets first.
    let captures_bytes = scan.tree(&home.join("runs"), &mut seen)
        + scan.sum_entries(&home.join("machines"), |scan, entry| {
            if scan
                .note(&entry.path(), entry.file_type())
                .is_some_and(|t| t.is_dir())
            {
                scan.tree(&entry.path().join("runs"), &mut seen)
            } else {
                0
            }
        });
    Footprint {
        store_bytes,
        wal_bytes,
        migration_backups_bytes,
        captures_bytes,
        binaries_bytes,
        total_bytes: store_bytes
            + wal_bytes
            + migration_backups_bytes
            + binaries_bytes
            + captures_bytes,
        warning_threshold_bytes: FOOTPRINT_WARNING_BYTES,
        truncated: scan.truncated,
        unreadable_paths: scan.warnings.len(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::diagnosis::Status;
    use std::os::unix::fs::{symlink, MetadataExt};

    fn bytes(path: &Path) -> u64 {
        path.symlink_metadata().unwrap().blocks() * 512
    }

    #[test]
    fn counts_allocated_blocks_once_across_buckets_without_following_links() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let db = home.join("loopflow.db");
        fs::write(&db, b"corrupt").unwrap();
        fs::File::options()
            .write(true)
            .open(&db)
            .unwrap()
            .set_len(1 << 30)
            .unwrap();
        assert!(bytes(&db) < 1 << 30);
        for name in [
            "history.db",
            "history.db-shm",
            "loopflow.db-wal",
            "loopflow.db.backup-old",
            "loopflow.db.backup-new.tmp-1",
            "bin/lf",
            "runs/log",
            "machines/a/runs/log",
            "install/artifacts/app",
            "install/gates/lf",
            "workspaces/ignored",
        ] {
            let path = home.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, [1; 8192]).unwrap();
        }
        fs::hard_link(&db, home.join("runs/duplicate")).unwrap();
        symlink(home, home.join("runs/loop")).unwrap();
        symlink(home, home.join("machines/link")).unwrap();
        let sum = |names: &[&str]| {
            names
                .iter()
                .map(|name| bytes(&home.join(name)))
                .sum::<u64>()
        };
        let report = footprint(&db, None);
        assert_eq!(report.store_bytes, sum(&["loopflow.db", "history.db"]));
        assert_eq!(
            report.wal_bytes,
            sum(&["history.db-shm", "loopflow.db-wal"])
        );
        assert_eq!(
            report.migration_backups_bytes,
            sum(&["loopflow.db.backup-old", "loopflow.db.backup-new.tmp-1"])
        );
        assert_eq!(
            report.captures_bytes,
            sum(&[
                "runs",
                "runs/log",
                "runs/loop",
                "machines/a/runs",
                "machines/a/runs/log"
            ])
        );
        assert_eq!(report.binaries_bytes, sum(&["bin", "bin/lf"]));
        let installed = footprint(&db, Some(&home.join("install")));
        assert_eq!(
            installed.binaries_bytes,
            report.binaries_bytes
                + sum(&[
                    "install/artifacts",
                    "install/artifacts/app",
                    "install/gates",
                    "install/gates/lf"
                ])
        );
        assert_eq!(installed.check().status, Status::Ok);
    }

    #[test]
    fn warns_only_above_limit_and_on_incomplete_measurements() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("absent");
        let db = home.join("loopflow.db");
        let mut report = footprint(&db, None);
        assert!(!home.exists());
        assert_eq!(report.total_bytes, 0);
        assert_eq!(report.check().status, Status::Ok);
        report.total_bytes = 10 * GIB;
        assert_eq!(report.check().status, Status::Ok);
        report.total_bytes += 1;
        assert_eq!(report.check().status, Status::Warn);
        assert!(report.check().detail.contains("lf doctor --prune"));

        fs::create_dir_all(home.join("runs")).unwrap();
        fs::write(&db, b"store").unwrap();
        fs::write(home.join("runs/log"), b"capture").unwrap();
        let partial = footprint_with_budget(
            &db,
            None,
            ScanBudget::with_limits(3, Duration::from_secs(2)),
        );
        assert!(partial.truncated);
        assert_eq!(partial.store_bytes, bytes(&db));
        assert_eq!(partial.check().status, Status::Warn);

        // ENOTDIR works even under root, where chmod cannot force EACCES.
        let failed = footprint(&db, Some(&db));
        assert_eq!(failed.unreadable_paths, 2);
        assert_eq!(failed.check().status, Status::Warn);
        assert!(!failed.check().detail.contains(home.to_str().unwrap()));
    }
}
