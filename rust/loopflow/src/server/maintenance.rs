//! Store upkeep on the server's clock. Planner statistics: unanalyzed, SQLite
//! guesses every table holds a million rows and can pick a scan over an index;
//! a bounded `PRAGMA optimize` measures the tables that changed, once when the
//! server starts and then about once a day. At startup and every hour, apply
//! the same store, Home file, worktree and build cleanup as `lf doctor --prune`
//! without measuring disk usage.
//! Neither runs per connection or per command. Failures are logged and retried
//! at the next tick.
use std::path::Path;
use std::time::{Duration, SystemTime};

const STATISTICS_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
const RETENTION_EVERY: Duration = Duration::from_secs(60 * 60);
const RETRY_AFTER: Duration = Duration::from_secs(60);

pub(super) fn start() {
    let spawned = std::thread::Builder::new()
        .name("store-maintenance".into())
        .spawn(|| loopflow_execution::journal::request::isolate(maintain));
    if let Err(error) = spawned {
        tracing::warn!(%error, "the store is not maintained by this server");
    }
}

fn maintain() {
    let path = loopflow_execution::store::default_db_path();
    let now = SystemTime::now();
    let mut statistics_due = now;
    let mut retention_due = now;
    loop {
        let now = SystemTime::now();
        if now >= retention_due {
            match retain(&path) {
                Ok(()) => retention_due = SystemTime::now() + RETENTION_EVERY,
                Err(error) => {
                    tracing::warn!(%error, "store retention failed");
                    retention_due = SystemTime::now() + RETRY_AFTER;
                }
            }
        }
        if SystemTime::now() >= statistics_due {
            match refresh(&path) {
                Ok(()) => statistics_due = SystemTime::now() + STATISTICS_EVERY,
                Err(error) => {
                    tracing::warn!(%error, "store statistics refresh failed");
                    statistics_due = SystemTime::now() + RETRY_AFTER;
                }
            }
        }
        let next = retention_due.min(statistics_due);
        if let Ok(wait) = next.duration_since(SystemTime::now()) {
            if !wait.is_zero() {
                std::thread::sleep(wait);
            }
        }
    }
}

fn retain(path: &Path) -> anyhow::Result<()> {
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    let policy = loopflow_execution::store::retention::HistoryPolicy::from_home(
        path.parent().expect("database has a parent"),
    );
    if let Some(warning) = policy.warning {
        tracing::warn!("{warning}");
    }
    if path.exists() {
        let report = loopflow_execution::store::retention::prune(path, now, policy.retention)?;
        tracing::info!(?report, "store retention");
    }
    let files =
        loopflow_execution::store::file_retention::prune(path, now, policy.retention, false)?;
    if files.any() {
        tracing::info!(?files, "file retention");
    }
    if path.exists() {
        let summary = loopflow_execution::disk::prune_checkouts(path);
        for target in summary.removed {
            tracing::info!(path = %target.path.display(), reason = ?target.reason, "pruned worktree");
        }
        for build in summary.builds {
            tracing::info!(path = %build.path.display(), "pruned build output");
        }
        for warning in summary.warnings {
            tracing::warn!("{warning}");
        }
    }
    Ok(())
}

fn refresh(path: &Path) -> anyhow::Result<()> {
    if !path.exists() {
        return Ok(());
    }
    loopflow_execution::store::open_sqlite(path)?.refresh_statistics()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_refresh_measures_a_seeded_store() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("loopflow.db");
        let store = loopflow_execution::store::opening::open_ephemeral(&path).unwrap();
        store
            .conn
            .lock()
            .unwrap()
            .execute_batch(
                "INSERT INTO repository_plans(id,repo,selected)
                 WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i+1 FROM n WHERE i<999)
                 SELECT 'repo_'||printf('%032x',i),'/repo-'||i,0 FROM n",
            )
            .unwrap();
        drop(store);
        super::refresh(&path).unwrap();
        let measured: i64 = rusqlite::Connection::open(&path)
            .unwrap()
            .query_row(
                "SELECT count(*) FROM sqlite_stat1 WHERE tbl='repository_plans'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(measured > 0);
    }
}
