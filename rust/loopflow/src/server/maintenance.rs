//! Store upkeep on the server's clock. Planner statistics: unanalyzed, SQLite
//! guesses every table holds a million rows and can pick a scan over an index;
//! a bounded `PRAGMA optimize` measures the tables that changed, once when the
//! server starts and then about once a day. Retention: the store prune that
//! `lf machine prune` runs, at start and then every hour, so `history.db`
//! keeps 90 days and history an earlier lf wrote into `loopflow.db` moves out.
//! Neither runs per connection or per command. Failures are logged and retried
//! at the next tick. Once a minute, the plan clock checks Git for active or
//! unsent Work without a local claim and retries pending hub publication.
use std::path::Path;
use std::time::{Duration, SystemTime};

use loopflow_execution::ops::plan_carriers::UNOWNED_POLL_INTERVAL as PLAN_EVERY;
use loopflow_execution::ops::{plan_git, plan_hub};

const STATISTICS_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
const RETENTION_EVERY: Duration = Duration::from_secs(60 * 60);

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
    let mut plan_due = now + PLAN_EVERY;
    loop {
        let now = SystemTime::now();
        if now >= retention_due {
            match retain(&path) {
                Ok(()) => retention_due = SystemTime::now() + RETENTION_EVERY,
                Err(error) => {
                    tracing::warn!(%error, "store retention failed");
                    retention_due = SystemTime::now() + PLAN_EVERY;
                }
            }
        }
        if SystemTime::now() >= statistics_due {
            match refresh(&path) {
                Ok(()) => statistics_due = SystemTime::now() + STATISTICS_EVERY,
                Err(error) => {
                    tracing::warn!(%error, "store statistics refresh failed");
                    statistics_due = SystemTime::now() + PLAN_EVERY;
                }
            }
        }
        if SystemTime::now() >= plan_due {
            if let Err(error) = exchange_plan(&path) {
                tracing::warn!(error = %format!("{error:#}"), "plan exchange could not open the store");
            }
            plan_due = SystemTime::now() + PLAN_EVERY;
        }
        let next = retention_due.min(statistics_due).min(plan_due);
        if let Ok(wait) = next.duration_since(SystemTime::now()) {
            if !wait.is_zero() {
                std::thread::sleep(wait);
            }
        }
    }
}

fn exchange_plan(path: &Path) -> anyhow::Result<()> {
    if !path.exists() {
        return Ok(());
    }
    let store = loopflow_execution::store::open_sqlite(path)?;
    if let Err(error) = plan_hub::exchange_pending(&store) {
        tracing::warn!(error = %format!("{error:#}"), "hub plan exchange did not run");
    }
    if let Err(error) = plan_git::exchange_unowned(&store) {
        tracing::warn!(error = %format!("{error:#}"), "Git plan exchange did not run");
    }
    Ok(())
}

fn retain(path: &Path) -> anyhow::Result<()> {
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    if path.exists() {
        let report = loopflow_execution::store::retention::prune(path, now)?;
        tracing::info!(?report, "store retention");
    }
    let files = loopflow_execution::store::file_retention::prune(path, now)?;
    if files.any() {
        tracing::info!(?files, "file retention");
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
    fn the_first_git_send_can_carry_only_a_retirement() {
        use loopflow_execution::{ops::plan_git, store::opening::open_ephemeral};
        use loopflow_model::durable::MemoryOwner;
        use loopflow_storage::sqlite::plan_carriers::{Carrier, CurrentPlan};
        use loopflow_storage::work::edit::MemoryText;
        use std::process::Command;

        let lab = tempfile::tempdir().unwrap();
        let path = lab.path().join("loopflow.db");
        let sender = open_ephemeral(&path).unwrap();
        let origin = loopflow_test_support::TestRepo::new();
        let directory = origin.path().canonicalize().unwrap();
        let repo = directory.to_str().unwrap();
        let git = |args: &[&str]| {
            let output = Command::new("git")
                .current_dir(&directory)
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
        };
        git(&["remote", "remove", "origin"]);
        loopflow_execution::repository::location::ensure_repository(&sender, repo).unwrap();
        let id = sender
            .add_memory(
                repo,
                &MemoryOwner::Repository,
                MemoryText {
                    title: None,
                    body: "Retired before the first send.".into(),
                },
                "test",
            )
            .unwrap()
            .id;
        sender.retire_memory(repo, id.as_str()).unwrap();
        super::exchange_plan(&path).unwrap();
        assert!(sender.plan_carrier(repo, Carrier::Git).unwrap().is_none());

        git(&[
            "remote",
            "add",
            "origin",
            origin.bare_path().to_str().unwrap(),
        ]);
        super::exchange_plan(&path).unwrap();

        let clone = lab.path().join("follower");
        git(&[
            "clone",
            "-q",
            origin.bare_path().to_str().unwrap(),
            clone.to_str().unwrap(),
        ]);
        let follower = open_ephemeral(&lab.path().join("follower.db")).unwrap();
        let clone = clone.canonicalize().unwrap();
        let clone = clone.to_str().unwrap();
        plan_git::exchange(&follower, clone, None).unwrap();
        let received = follower
            .show_memory(clone, id.as_str(), &CurrentPlan::default())
            .unwrap()
            .notes
            .expect("maintenance sent the note on its first tick with a remote");
        assert!(received.retired_at.is_some());
        assert!(!sender.has_active_plan(repo).unwrap());
    }

    #[test]
    fn the_git_clock_sends_retired_memory_to_a_replacement_remote() {
        use loopflow_execution::{ops::plan_git, store::opening::open_ephemeral};
        use loopflow_model::durable::MemoryOwner;
        use loopflow_storage::sqlite::plan_carriers::{Carrier, CurrentPlan};
        use loopflow_storage::work::edit::MemoryText;
        use std::process::Command;

        let lab = tempfile::tempdir().unwrap();
        let path = lab.path().join("loopflow.db");
        let sender = open_ephemeral(&path).unwrap();
        let origin = loopflow_test_support::TestRepo::new();
        let directory = origin.path().canonicalize().unwrap();
        let repo = directory.to_str().unwrap();
        let git = |args: &[&str]| {
            let output = Command::new("git")
                .current_dir(&directory)
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
        };
        loopflow_execution::repository::location::ensure_repository(&sender, repo).unwrap();
        let id = sender
            .add_memory(
                repo,
                &MemoryOwner::Repository,
                MemoryText {
                    title: None,
                    body: "Retired on the old origin.".into(),
                },
                "test",
            )
            .unwrap()
            .id;
        sender.retire_memory(repo, id.as_str()).unwrap();
        plan_git::exchange(&sender, repo, None).unwrap();

        let attempted = || {
            sender
                .plan_carrier(repo, Carrier::Git)
                .unwrap()
                .unwrap()
                .inbound_attempted_at
        };
        super::exchange_plan(&path).unwrap();
        assert_eq!(attempted(), None, "a caught-up idle origin stays quiet");

        let replacement = loopflow_test_support::TestRepo::new();
        git(&[
            "remote",
            "set-url",
            "origin",
            replacement.bare_path().to_str().unwrap(),
        ]);
        super::exchange_plan(&path).unwrap();
        assert!(attempted().is_some());

        let follower = open_ephemeral(&lab.path().join("follower.db")).unwrap();
        let clone = replacement.path().canonicalize().unwrap();
        let clone = clone.to_str().unwrap();
        plan_git::exchange(&follower, clone, None).unwrap();
        let received = follower
            .show_memory(clone, id.as_str(), &CurrentPlan::default())
            .unwrap()
            .notes
            .expect("the replacement received the entire plan on the next tick");
        assert!(received.retired_at.is_some());
    }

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
