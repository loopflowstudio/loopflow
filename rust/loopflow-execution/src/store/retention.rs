//! Observe running owners before synchronous retention compares and ends them.
use super::ProcessIdentityEvidence;
use super::{sqlite::retention, StoreResult};
use crate::process::os_process::{machine_booted_at, RecordedProcess};
use loopflow_storage::graph_process::RunOwner;
use retention::{Owner, RunningOwner};
use std::collections::HashSet;
use std::path::Path;

pub use retention::HistoryRetention;

#[derive(Debug)]
pub struct HistoryPolicy {
    pub retention: HistoryRetention,
    pub warning: Option<String>,
}

impl HistoryPolicy {
    pub fn from_home(home: &Path) -> Self {
        // The normal preferences reader recovers by skipping malformed settings.
        // Skipping a keep-forever setting here would silently delete history.
        #[derive(serde::Deserialize, Default)]
        struct Preferences {
            #[serde(default)]
            history: crate::config::catalog::HistoryConfig,
        }
        let path = home.join("config.yaml");
        let result = match crate::observe::read_to_string(&path) {
            Ok(text) if text.trim().is_empty() => Ok(Preferences::default()),
            Ok(text) => serde_yaml_ng::from_str::<Preferences>(&text)
                .map_err(|_| "invalid YAML or history.retention_days".to_owned()),
            Err(err)
                if err.kind() == std::io::ErrorKind::NotFound
                    && !crate::observe::is_symlink(&path) =>
            {
                Ok(Preferences::default())
            }
            Err(err) => Err(err.to_string()),
        };
        match result {
            Ok(config) => Self {
                retention: match config.history.retention_days {
                    0 => HistoryRetention::Forever,
                    days => HistoryRetention::Days(days),
                },
                warning: None,
            },
            Err(reason) => Self {
                retention: HistoryRetention::Forever,
                warning: Some(format!(
                    "{}: {reason}. History expiry paused.",
                    path.display()
                )),
            },
        }
    }
}

pub fn prune(
    database: &Path,
    now: i64,
    policy: HistoryRetention,
) -> StoreResult<retention::RetentionReport> {
    let dead = dead_owners(retention::running_owners(database)?, now);
    retention::prune(database, &dead, now, policy)
}

pub(crate) fn settle_dead_runs(database: &Path, now: i64) -> StoreResult<u64> {
    let store = super::open_sqlite(database)?;
    // Agent recovery also checks the launcher holding the turn.
    let runs = store
        .running_owners()?
        .into_iter()
        .filter(|o| matches!(o.owner, Owner::Run(_)));
    store.end_dead_owners(&dead_owners(runs, now))
}

fn dead_owners(
    owners: impl IntoIterator<Item = RunningOwner>,
    now: i64,
) -> Vec<(RunningOwner, i64)> {
    let booted_at = machine_booted_at();
    let mut carriers = HashSet::new();
    let mut graphs = HashSet::new();
    let mut dead = Vec::new();
    for owner in owners {
        let process = RecordedProcess {
            ended: false,
            pid: owner.pid,
            os_started_at: owner.os_started_at,
            started_at: owner.started_at,
        };
        // An unspawned step reservation can only be filled by its Graph.
        let reserved = owner.owner == Owner::Run(RunOwner::GraphStep) && owner.pid.is_none();
        if !reserved && process.evidence() != ProcessIdentityEvidence::Dead {
            match owner.owner {
                Owner::Run(RunOwner::TaskCarrier) => {
                    carriers.insert(owner.id);
                }
                Owner::Run(RunOwner::GraphRun) => {
                    graphs.insert(owner.id);
                }
                _ => {}
            }
            continue;
        }
        let at = booted_at
            .filter(|boot| owner.started_at.is_some_and(|at| at < *boot))
            .unwrap_or(now);
        dead.push((owner, at));
    }

    // A spawner can still write the real exit after its child disappears.
    // Protect the entire subtree until the carrier records the Graph's exit.
    dead.retain(|(owner, _)| {
        if owner.owner == Owner::Run(RunOwner::GraphRun)
            && owner
                .parent
                .as_ref()
                .is_some_and(|id| carriers.contains(id))
        {
            graphs.insert(owner.id.clone());
            return false;
        }
        true
    });
    dead.retain(|(owner, _)| {
        owner.owner != Owner::Run(RunOwner::GraphStep)
            || !owner.parent.as_ref().is_some_and(|id| graphs.contains(id))
    });
    dead
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_expiry_requires_a_readable_policy() {
        let home = tempfile::tempdir().unwrap();
        let read = || HistoryPolicy::from_home(home.path());
        assert_eq!(read().retention, HistoryRetention::Days(90));
        let path = home.path().join("config.yaml");
        for (yaml, expected) in [
            ("agent: codex", HistoryRetention::Days(90)),
            ("history: {retention_days: 30}", HistoryRetention::Days(30)),
            ("history: {retention_days: 0}", HistoryRetention::Forever),
        ] {
            std::fs::write(&path, yaml).unwrap();
            assert_eq!(read().retention, expected);
            assert!(read().warning.is_none());
        }
        for yaml in [
            "history: [",
            "history: {retention_days: -1}",
            "history: {retention_days: nope}",
            "history: {retention_day: 10}",
        ] {
            std::fs::write(&path, yaml).unwrap();
            assert_eq!(read().retention, HistoryRetention::Forever);
            assert!(read().warning.is_some());
        }
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(path).unwrap();
        assert!(read().warning.is_some());
    }
}
