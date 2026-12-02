use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use loopflow_storage::sqlite::plan_carriers::CarrierDestination;

/// The retry wait after a carrier operation fails doubles from two minutes to an hour.
const BACKOFF_BASE: Duration = Duration::from_secs(120);
const BACKOFF_MAX: Duration = Duration::from_secs(60 * 60);

#[derive(Debug)]
struct RepoBackoff {
    destination: CarrierDestination,
    failures: u32,
    next_attempt: SystemTime,
}

impl RepoBackoff {
    fn delay(failures: u32) -> Duration {
        let shift = failures.saturating_sub(1).min(16);
        BACKOFF_BASE.saturating_mul(1 << shift).min(BACKOFF_MAX)
    }
}

#[derive(Default)]
pub(in crate::ops) struct Backoff(Mutex<HashMap<String, RepoBackoff>>);

impl Backoff {
    pub(in crate::ops) fn waiting(
        &self,
        repo: &str,
        destination: &CarrierDestination,
        now: SystemTime,
        failed: bool,
    ) -> bool {
        let mut retries = self.0.lock().expect("plan carrier backoff lock");
        let Some(state) = retries
            .get(repo)
            .filter(|state| state.destination == *destination)
        else {
            return false;
        };
        if !failed {
            retries.remove(repo);
            return false;
        }
        now < state.next_attempt
    }

    pub(in crate::ops) fn record(
        &self,
        repo: &str,
        destination: &CarrierDestination,
        now: SystemTime,
        error: Option<&str>,
    ) {
        let mut retries = self.0.lock().expect("plan carrier backoff lock");
        let Some(error) = error else {
            if retries
                .get(repo)
                .is_some_and(|state| state.destination == *destination)
            {
                retries.remove(repo);
            }
            return;
        };
        let failures = retries
            .get(repo)
            .filter(|state| state.destination == *destination)
            .map_or(1, |state| state.failures.saturating_add(1));
        let wait = RepoBackoff::delay(failures);
        retries.insert(
            repo.to_owned(),
            RepoBackoff {
                destination: destination.clone(),
                failures,
                next_attempt: now + wait,
            },
        );
        tracing::debug!(
            %repo, carrier = ?destination.carrier, failures, retry_in_secs = wait.as_secs(),
            %error, "plan retry scheduled"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::RepoBackoff;
    use std::time::Duration;

    #[test]
    fn retry_delay_doubles_until_one_hour() {
        assert_eq!(RepoBackoff::delay(1), Duration::from_secs(120));
        assert_eq!(RepoBackoff::delay(2), Duration::from_secs(240));
        assert_eq!(RepoBackoff::delay(10), Duration::from_secs(3600));
    }
}
