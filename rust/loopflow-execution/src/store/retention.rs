//! Observe running owners before synchronous retention compares and ends them.
use super::{sqlite::retention, StoreResult};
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
    let booted_at = crate::process::os_process::machine_booted_at();
    let mut dead = Vec::new();
    for owner in retention::running_owners(database)? {
        let before_boot = owner
            .started_at
            .zip(booted_at)
            .is_some_and(|(started_at, booted_at)| started_at < booted_at);
        let gone = before_boot
            || owner.pid.is_some_and(|pid| match owner.os_started_at {
                Some(started_at) => {
                    crate::process::os_process::process_identity_evidence(pid, started_at)
                        == crate::store::ProcessIdentityEvidence::Dead
                }
                // Without its OS start, only an absent pid says it exited.
                None => matches!(crate::process::OsProcess::read(pid), Ok(None)),
            });
        if !gone {
            continue;
        }
        let at = booted_at.filter(|_| before_boot).unwrap_or(now);
        dead.push((owner, at));
    }
    retention::prune(database, &dead, now, policy)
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
