mod report;
pub use report::*;

// One sentence about this Machine's disk: low free space, or an installed
// hourly cleaner (`scripts/disk_cleanup.py`) that has stopped working.

use std::path::{Path, PathBuf};

use loopflow_model::contract::{DiskCondition, DiskNotice};
use serde::Deserialize;

use crate::observe;
use crate::process::diagnosis::Check;

/// Free space below this many bytes is worth a sentence.
pub const LOW_FREE_BYTES: u64 = 50_000_000_000;
/// A cleaner that runs hourly has missed several runs after this long.
const STALE_SECONDS: i64 = 4 * 3600;
const MAX_RECEIPT_BYTES: usize = 8 * 1024 * 1024;

fn plist_path(home: &Path) -> PathBuf {
    home.join("Library/LaunchAgents/com.loopflow.disk-cleanup.plist")
}

fn receipt_path(home: &Path) -> PathBuf {
    home.join("Library/Logs/loopflow-disk-cleanup.json")
}

/// The fields of the cleaner's receipt this reads; others are ignored so
/// the script can add to it. `python/tests/test_disk_receipt_contract.py`
/// pins these against the script.
#[derive(Debug, Clone, Deserialize)]
struct Receipt {
    dry_run: bool,
    finished_at: f64,
    removed_allocated_bytes: u64,
    target_shortfall_bytes: u64,
}

/// What the cleaner says, for a Machine where it is installed.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Cleaner {
    Unreadable,
    DryRun,
    Stale { finished_at: i64 },
    NoProgress { shortfall: u64 },
    Fine { finished_at: i64 },
}

/// Free bytes on the volume holding `path` (or its nearest existing parent).
pub fn free_bytes(path: &Path) -> std::io::Result<u64> {
    let existing = path
        .ancestors()
        .find(|ancestor| ancestor.exists())
        .unwrap_or(Path::new("/"));
    let stat = rustix::fs::statvfs(existing)?;
    let block = if stat.f_frsize == 0 {
        stat.f_bsize
    } else {
        stat.f_frsize
    };
    Ok(stat.f_bavail.saturating_mul(block))
}

fn read_cleaner(home: &Path) -> Option<Cleaner> {
    if !observe::is_file(&plist_path(home)) {
        return None;
    }
    let receipt = observe::file_bytes(&receipt_path(home), MAX_RECEIPT_BYTES)
        .ok()
        .filter(|(size, _)| *size <= MAX_RECEIPT_BYTES as u64)
        .and_then(|(_, bytes)| serde_json::from_slice::<Receipt>(&bytes).ok())
        .filter(|receipt| receipt.finished_at.is_finite() && receipt.finished_at > 0.0);
    let Some(receipt) = receipt else {
        return Some(Cleaner::Unreadable);
    };
    let finished_at = receipt.finished_at as i64;
    Some(
        if observe::deadline(finished_at.saturating_add(STALE_SECONDS)) {
            Cleaner::Stale { finished_at }
        } else if receipt.dry_run {
            Cleaner::DryRun
        } else if receipt.target_shortfall_bytes > 0 && receipt.removed_allocated_bytes == 0 {
            Cleaner::NoProgress {
                shortfall: receipt.target_shortfall_bytes,
            }
        } else {
            Cleaner::Fine { finished_at }
        },
    )
}

fn gigabytes(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1e9)
}

fn cleaner_sentence(cleaner: &Cleaner) -> Option<(DiskCondition, String)> {
    match cleaner {
        Cleaner::Fine { .. } => None,
        Cleaner::Unreadable => Some((
            DiskCondition::Unknown,
            "Disk cleaner's last run cannot be read.".into(),
        )),
        Cleaner::DryRun => Some((
            DiskCondition::Unknown,
            "Disk cleaner's last run was a dry run.".into(),
        )),
        Cleaner::Stale { finished_at } => Some((
            DiskCondition::Warning,
            format!(
                "Disk cleaner has not finished since {}.",
                crate::output::format_time(*finished_at)
            ),
        )),
        Cleaner::NoProgress { shortfall } => Some((
            DiskCondition::Warning,
            format!(
                "Disk cleaner removed nothing against a {} shortfall.",
                gigabytes(*shortfall)
            ),
        )),
    }
}

/// `low_free` is the free bytes when below the limit. `None` is healthy.
fn assess(low_free: Option<u64>, cleaner: Option<&Cleaner>) -> Option<DiskNotice> {
    let low = low_free.map(|free| format!("Disk is low: {} free.", gigabytes(free)));
    let cleaner = cleaner.and_then(cleaner_sentence);
    match (low, cleaner) {
        (None, None) => None,
        (Some(sentence), None) => Some(DiskNotice {
            condition: DiskCondition::Warning,
            sentence,
        }),
        (None, Some((condition, sentence))) => Some(DiskNotice {
            condition,
            sentence,
        }),
        (Some(low), Some((_, cleaner))) => {
            let mut chars = cleaner.chars();
            let lowered = chars
                .next()
                .map(|first| first.to_lowercase().chain(chars).collect::<String>())
                .unwrap_or_default();
            Some(DiskNotice {
                condition: DiskCondition::Warning,
                sentence: format!("{}; {lowered}", low.trim_end_matches('.')),
            })
        }
    }
}

/// What this Machine's disk has to say, or `None` when healthy. A volume
/// that cannot be read says nothing about space.
pub fn notice(lf_home: &Path, home: Option<&Path>) -> Option<DiskNotice> {
    let key = observe::Derived::DiskNotice {
        lf_home: lf_home.to_path_buf(),
        home: home.map(Path::to_path_buf),
    };
    let notice = observe::derived(key, || {
        let low = existing_ancestor(lf_home)
            .and_then(|path| observe::volume_low_free(&path, LOW_FREE_BYTES).ok())
            .flatten();
        let cleaner = home.and_then(read_cleaner);
        assess(low, cleaner.as_ref())
    });
    (*notice).clone()
}

fn existing_ancestor(path: &Path) -> Option<PathBuf> {
    path.ancestors()
        .find(|ancestor| observe::exists(ancestor))
        .map(Path::to_path_buf)
}

/// The `disk` line of `lf machine doctor`: a warning, never a failure.
pub fn doctor_check(lf_home: &Path, home: Option<&Path>) -> Check {
    if let Some(notice) = notice(lf_home, home) {
        return Check::warn("disk", notice.sentence);
    }
    let free = free_bytes(lf_home)
        .map(|free| format!("{} free", gigabytes(free)))
        .unwrap_or_else(|_| "Free space unknown".into());
    let cleaner = match home.and_then(read_cleaner) {
        Some(Cleaner::Fine { finished_at }) => format!(
            "; disk cleaner last finished {}",
            crate::output::format_time(finished_at)
        ),
        _ => String::new(),
    };
    Check::ok(
        "disk",
        format!(
            "{free} on the volume holding {}{cleaner}.",
            lf_home.display()
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_receipt() -> Receipt {
        serde_json::from_str(include_str!(
            "../../../tests/fixtures/disk_cleanup_receipt.json"
        ))
        .expect("fixture is the cleaner's receipt")
    }

    #[test]
    fn healthy_says_nothing() {
        assert_eq!(assess(None, None), None);
        let fine = Cleaner::Fine { finished_at: 1 };
        assert_eq!(assess(None, Some(&fine)), None);
    }

    #[test]
    fn low_space_alone_warns() {
        let notice = assess(Some(1_700_000_000), None).unwrap();
        assert_eq!(notice.condition, DiskCondition::Warning);
        assert_eq!(notice.sentence, "Disk is low: 1.7 GB free.");
    }

    #[test]
    fn no_progress_names_the_shortfall() {
        let cleaner = Cleaner::NoProgress {
            shortfall: 66_800_000_000,
        };
        let notice = assess(None, Some(&cleaner)).unwrap();
        assert_eq!(notice.condition, DiskCondition::Warning);
        assert_eq!(
            notice.sentence,
            "Disk cleaner removed nothing against a 66.8 GB shortfall."
        );
    }

    #[test]
    fn unreadable_and_dry_run_are_unknown() {
        for cleaner in [Cleaner::Unreadable, Cleaner::DryRun] {
            let notice = assess(None, Some(&cleaner)).unwrap();
            assert_eq!(notice.condition, DiskCondition::Unknown);
        }
    }

    #[test]
    fn low_space_and_cleaner_join_in_one_sentence() {
        let unreadable = assess(Some(1_700_000_000), Some(&Cleaner::Unreadable)).unwrap();
        assert_eq!(unreadable.condition, DiskCondition::Warning);
        assert_eq!(
            unreadable.sentence,
            "Disk is low: 1.7 GB free; disk cleaner's last run cannot be read."
        );
    }

    fn cleaner_home(receipt: Option<&str>) -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(home.path().join("Library/LaunchAgents")).unwrap();
        std::fs::create_dir_all(home.path().join("Library/Logs")).unwrap();
        std::fs::write(plist_path(home.path()), "").unwrap();
        if let Some(receipt) = receipt {
            std::fs::write(receipt_path(home.path()), receipt).unwrap();
        }
        home
    }

    fn receipt_json(dry_run: bool, age: i64, removed: u64, shortfall: u64) -> String {
        let finished = time::OffsetDateTime::now_utc().unix_timestamp() - age;
        format!(
            r#"{{"dry_run": {dry_run}, "finished_at": {finished}.0, "removed_allocated_bytes": {removed}, "target_shortfall_bytes": {shortfall}, "exit_code": 1}}"#
        )
    }

    #[test]
    fn production_reader_covers_every_receipt_case() {
        let cases = [
            (receipt_json(false, 10, 0, 5), "NoProgress"),
            (receipt_json(false, 10, 100, 5), "Fine"),
            (receipt_json(false, 10, 0, 0), "Fine"),
            (receipt_json(false, STALE_SECONDS + 10, 100, 5), "Stale"),
            (receipt_json(true, 10, 0, 5), "DryRun"),
            (receipt_json(true, STALE_SECONDS + 10, 0, 5), "Stale"),
            ("{\"dry_run\": false}".into(), "Unreadable"),
            ("not json".into(), "Unreadable"),
        ];
        for (receipt, expected) in cases {
            let home = cleaner_home(Some(&receipt));
            let cleaner = read_cleaner(home.path()).expect("installed");
            assert!(
                format!("{cleaner:?}").starts_with(expected),
                "{receipt} -> {cleaner:?}, expected {expected}"
            );
        }
    }

    #[test]
    fn missing_receipt_is_unreadable_and_no_plist_is_not_installed() {
        let home = cleaner_home(None);
        assert_eq!(read_cleaner(home.path()), Some(Cleaner::Unreadable));
        std::fs::remove_file(plist_path(home.path())).unwrap();
        assert_eq!(read_cleaner(home.path()), None);
    }

    #[test]
    fn the_shared_receipt_fixture_parses() {
        let receipt = fixture_receipt();
        assert!(receipt.finished_at > 0.0);
    }

    #[test]
    fn doctor_warns_instead_of_failing() {
        let home = cleaner_home(Some(&receipt_json(false, 10, 0, 5)));
        let check = doctor_check(home.path(), Some(home.path()));
        assert_eq!(check.status, crate::process::diagnosis::Status::Warn);
        assert!(check.detail.contains("removed nothing"));
    }
}
