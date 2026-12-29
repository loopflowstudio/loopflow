//! Retire idle held providers after the last viewer leaves. The registry owns
//! the final viewer and draft check; SQLite owns the activity and exit facts.
use std::time::{Duration, SystemTime};

use anyhow::Result;
use loopflow_execution::config::{self, SessionConfig};
use loopflow_execution::ops::session;
use loopflow_execution::transport::registry::Registry;
use loopflow_model::revisions::StoreRevisions;
use loopflow_storage::sqlite::session_idle::ResidentSession;
use loopflow_storage::sqlite::SqliteStore;

const UNSIGNALLED: Duration = Duration::from_secs(60);
const MIN_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(super) struct Watcher {
    seen: Option<((i64, i64, i64), SystemTime)>,
    next_at: Option<i64>,
}

impl Watcher {
    pub(super) fn wait(&self, now: SystemTime) -> Duration {
        let next = self.next_at.map_or(UNSIGNALLED, |at| {
            Duration::from_secs(at.saturating_sub(unix(now)).max(0) as u64)
        });
        let earliest = self
            .seen
            .and_then(|(_, read)| (read + MIN_INTERVAL).duration_since(now).ok())
            .unwrap_or_default();
        next.min(UNSIGNALLED).max(earliest)
    }

    pub(super) fn read(&mut self, store: &SqliteStore, terminals: &Registry) {
        if let Err(error) = self.read_pass(store, terminals, SystemTime::now()) {
            tracing::warn!(error = %format!("{error:#}"), "idle Session shutdown sweep failed");
        }
    }

    fn begin_pass(&mut self, revisions: StoreRevisions, now: SystemTime) -> bool {
        // Viewer holds live on held_terminals, which advances processes.
        let revisions = (revisions.planning, revisions.sessions, revisions.processes);
        let at = unix(now);
        if self.seen.is_some_and(|(seen, read)| {
            now.duration_since(read).is_ok_and(|elapsed| {
                elapsed < MIN_INTERVAL
                    || (elapsed < UNSIGNALLED
                        && seen == revisions
                        && self.next_at.is_none_or(|next| at < next))
            })
        }) {
            // A commit within the rate limit must get another pass even if
            // nothing else writes after it.
            if self.seen.is_some_and(|(seen, _)| seen != revisions) {
                self.next_at = Some(at);
            }
            return false;
        }
        self.seen = Some((revisions, now));
        self.next_at = None;
        true
    }

    fn read_pass(
        &mut self,
        store: &SqliteStore,
        terminals: &Registry,
        now: SystemTime,
    ) -> Result<()> {
        if !self.begin_pass(store.revisions()?, now) {
            return Ok(());
        }
        let at = unix(now);
        let settings = config::resolved(None, None)?;
        let policy = &settings.config.session;
        if policy.idle_shutdown_seconds == 0 && policy.max_resident.is_none() {
            return Ok(());
        }
        let residents = store.resident_sessions(&terminals.hosted_session_terminals())?;
        self.next_at = reclaim(policy, at, residents, |candidate, cutoff| {
            let Some(_launch) = session::try_lock_session_process(&candidate.session)? else {
                return Ok(false);
            };
            if !store
                .resident_sessions(std::slice::from_ref(&candidate.terminal))?
                .contains(candidate)
                || store.has_steers_to_wake(&candidate.session, false)?
            {
                return Ok(false);
            }
            terminals.end_for_idle(candidate, cutoff)
        });
        Ok(())
    }
}

fn reclaim(
    policy: &SessionConfig,
    now: i64,
    mut residents: Vec<ResidentSession>,
    mut end: impl FnMut(&ResidentSession, Option<i64>) -> Result<bool>,
) -> Option<i64> {
    let mut excess = residents
        .len()
        .saturating_sub(policy.max_resident.unwrap_or(usize::MAX));
    let delay = i64::try_from(policy.idle_shutdown_seconds).unwrap_or(i64::MAX);
    let cutoff = (delay > 0).then(|| now.saturating_sub(delay));
    residents
        .sort_unstable_by(|a, b| (a.observed_at, &a.session).cmp(&(b.observed_at, &b.session)));
    let mut next = None;
    for candidate in &residents {
        let Some(observed) = candidate.observed_at else {
            continue;
        };
        let idle_since = observed.max(candidate.viewer_absent_at);
        let timed_out = cutoff.is_some_and(|cutoff| idle_since <= cutoff);
        let stop = excess > 0 || timed_out;
        if stop {
            let cutoff = if excess > 0 { None } else { cutoff };
            match end(candidate, cutoff) {
                Ok(true) => {
                    excess = excess.saturating_sub(1);
                    continue;
                }
                Ok(false) => {}
                Err(error) => {
                    tracing::warn!(session = %candidate.session, %error, "could not stop idle Session");
                }
            }
        }
        if delay > 0 && !timed_out {
            let deadline = idle_since.saturating_add(delay);
            next = Some(next.map_or(deadline, |at: i64| at.min(deadline)));
        }
    }
    next
}

fn unix(now: SystemTime) -> i64 {
    now.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resident(name: &str, observed: Option<i64>, detached: i64) -> ResidentSession {
        ResidentSession {
            session: name.into(),
            terminal: loopflow_model::id::TerminalId::new(),
            agent: loopflow_model::id::AgentProcessId::new(),
            attached_pid: None,
            observed_at: observed,
            viewer_absent_at: detached,
        }
    }

    #[test]
    fn viewer_changes_wake_idle_shutdown_but_task_updates_and_history_do_not() {
        let mut watcher = Watcher::default();
        let mut revisions = loopflow_model::revisions::Revisions::default().to_store_revisions();
        let start = SystemTime::UNIX_EPOCH;
        assert!(watcher.begin_pass(revisions, start));

        let now = start + MIN_INTERVAL;
        revisions.task_updates += 1;
        assert!(!watcher.begin_pass(revisions, now));
        revisions.history += 1;
        assert!(!watcher.begin_pass(revisions, now));

        revisions.processes += 1;
        assert!(watcher.begin_pass(revisions, now));

        // A second viewer change during the rate limit still schedules a pass.
        revisions.processes += 1;
        assert!(!watcher.begin_pass(revisions, now));
        assert_eq!(watcher.wait(now), MIN_INTERVAL);
        assert!(watcher.begin_pass(revisions, now + MIN_INTERVAL));
    }

    #[test]
    fn time_counts_from_the_later_of_activity_and_detach() {
        let policy = SessionConfig::default();
        let mut stopped = Vec::new();
        let deadline = reclaim(
            &policy,
            2000,
            vec![
                resident("never-viewed", Some(100), 0),
                resident("back-from-tui", Some(100), 201),
                resident("new-turn", Some(210), 100),
                resident("starting", None, 0),
            ],
            |entry, cutoff| {
                assert_eq!(cutoff, Some(200));
                stopped.push(entry.session.to_string());
                Ok(true)
            },
        );
        assert_eq!(stopped, ["never-viewed"]);
        assert_eq!(deadline, Some(2001));
    }

    #[test]
    fn cap_counts_active_sessions_and_skips_pinned_terminals_in_lru_order() {
        let policy = serde_yaml_ng::from_str("idle_shutdown_seconds: 0\nmax_resident: 3").unwrap();
        let mut checked = Vec::new();
        let deadline = reclaim(
            &policy,
            100,
            vec![
                resident("younger-idle", Some(3), 0),
                resident("oldest-but-viewed", Some(1), 0),
                resident("still-working", None, 0),
                resident("oldest-eligible", Some(2), 100),
            ],
            |entry, cutoff| {
                assert_eq!(cutoff, None);
                checked.push(entry.session.to_string());
                Ok(entry.session.as_str() != "oldest-but-viewed")
            },
        );
        assert_eq!(checked, ["oldest-but-viewed", "oldest-eligible"]);
        assert_eq!(deadline, None);
    }
}
