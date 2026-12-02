use std::time::Duration;

use loopflow_storage::sqlite::plan_carriers::PlanCarrier;

/// The retry wait after a carrier operation fails doubles from two minutes to an hour.
const BACKOFF_BASE: Duration = Duration::from_secs(120);
const BACKOFF_MAX: Duration = Duration::from_secs(60 * 60);

fn delay(failures: u32) -> Duration {
    let shift = failures.saturating_sub(1).min(16);
    BACKOFF_BASE.saturating_mul(1 << shift).min(BACKOFF_MAX)
}

fn waiting(attempted_at: Option<i64>, failures: u32, now: i64) -> bool {
    failures > 0 && attempted_at.is_some_and(|at| now < at + delay(failures).as_secs() as i64)
}

pub(in crate::ops) fn incoming(held: &PlanCarrier, now: i64) -> bool {
    waiting(held.inbound_attempted_at, held.inbound_failures, now)
}

pub(in crate::ops) fn publication(held: &PlanCarrier, now: i64) -> bool {
    waiting(
        held.publication_attempted_at,
        held.publication_failures,
        now,
    )
}

#[cfg(test)]
mod tests {
    use super::delay;
    use std::time::Duration;

    #[test]
    fn retry_delay_doubles_until_one_hour() {
        assert_eq!(delay(1), Duration::from_secs(120));
        assert_eq!(delay(2), Duration::from_secs(240));
        assert_eq!(delay(10), Duration::from_secs(3600));
    }
}
