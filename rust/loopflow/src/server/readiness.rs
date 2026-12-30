//! One in-flight check per server, even when a timed-out check never returns.
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use loopflow_execution::{observe::Cache, store::opening::open_read_only_validated};
use tokio::sync::watch;

use super::wire::{WorkReadiness, WorkReadinessState};

const TIMEOUT: Duration = Duration::from_secs(2);

pub(super) struct WorkProbe {
    check: Arc<dyn Fn() -> Result<()> + Send + Sync>,
    pending: Mutex<Option<watch::Receiver<Option<WorkReadiness>>>>,
}

impl WorkProbe {
    pub(super) fn new(home: PathBuf, observations: Arc<Cache>) -> Self {
        let db = home.join("loopflow.db");
        Self::checking(move || {
            observations.probe();
            if db.try_exists()? {
                open_read_only_validated(&db)?.revisions()?;
            }
            Ok(())
        })
    }

    pub(super) fn checking(check: impl Fn() -> Result<()> + Send + Sync + 'static) -> Self {
        Self {
            check: Arc::new(check),
            pending: Mutex::new(None),
        }
    }

    fn start(&self) -> Result<watch::Receiver<Option<WorkReadiness>>> {
        let mut pending = super::service::lock(&self.pending);
        if let Some(rx) = pending.as_ref() {
            // A closed channel also clears a panicking worker on the next call.
            if matches!(rx.has_changed(), Ok(false)) {
                return Ok(rx.clone());
            }
        }
        let (tx, rx) = watch::channel(None);
        let check = self.check.clone();
        std::thread::Builder::new()
            .name("lf-work-probe".into())
            .spawn(move || {
                let result = match check() {
                    Ok(()) => WorkReadiness {
                        state: WorkReadinessState::Ready,
                        error: None,
                    },
                    Err(error) => unavailable(format!("{error:#}")),
                };
                let _ = tx.send(Some(result));
            })?;
        *pending = Some(rx.clone());
        Ok(rx)
    }

    pub(super) async fn read(&self) -> WorkReadiness {
        let mut result = match self.start() {
            Ok(result) => result,
            Err(error) => return unavailable(error.to_string()),
        };
        // Each confirmation waits its own full window on the same worker.
        match tokio::time::timeout(TIMEOUT, result.changed()).await {
            Ok(Ok(())) => result.borrow().clone().expect("probe published its result"),
            Ok(Err(_)) => unavailable("Work readiness probe panicked".into()),
            Err(_) => WorkReadiness {
                state: WorkReadinessState::Stalled,
                error: Some(format!("Work readiness probe timed out after {TIMEOUT:?}")),
            },
        }
    }
}

fn unavailable(error: String) -> WorkReadiness {
    WorkReadiness {
        state: WorkReadinessState::Unavailable,
        error: Some(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn work_readiness_does_not_initialize_a_home_or_hide_a_broken_store() {
        let home = tempfile::tempdir().unwrap();
        let probe = WorkProbe::new(home.path().into(), Arc::new(Cache::default()));
        assert_eq!(probe.read().await.state, WorkReadinessState::Ready);
        let db = home.path().join("loopflow.db");
        assert!(!db.exists());
        std::fs::write(db, b"not a sqlite database").unwrap();
        let broken = probe.read().await;
        assert_eq!(broken.state, WorkReadinessState::Unavailable);
        assert!(broken.error.is_some());
    }

    #[tokio::test]
    async fn work_readiness_recovers_from_a_panicking_check() {
        let attempts = AtomicUsize::new(0);
        let probe = WorkProbe::checking(move || {
            assert_ne!(attempts.fetch_add(1, Ordering::Relaxed), 0);
            Ok(())
        });
        assert_eq!(probe.read().await.state, WorkReadinessState::Unavailable);
        assert_eq!(probe.read().await.state, WorkReadinessState::Ready);
    }

    #[tokio::test(start_paused = true)]
    async fn work_readiness_each_confirmation_waits_on_the_same_check() {
        let (release, wait) = std::sync::mpsc::channel();
        let wait = Mutex::new(wait);
        let probe = WorkProbe::checking(move || {
            wait.lock().unwrap().recv()?;
            Ok(())
        });
        let first = probe.start().unwrap();
        let began = tokio::time::Instant::now();
        for _ in 0..2 {
            assert_eq!(probe.read().await.state, WorkReadinessState::Stalled);
            assert!(first.same_channel(&probe.start().unwrap()));
        }
        assert!(began.elapsed() >= TIMEOUT * 2);
        release.send(()).unwrap();
        let mut completed = first;
        completed.changed().await.unwrap();
        assert_eq!(
            completed.borrow().as_ref().unwrap().state,
            WorkReadinessState::Ready
        );
    }
}
