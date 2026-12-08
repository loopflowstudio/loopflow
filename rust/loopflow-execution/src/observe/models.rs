//! Machine-wide model discovery has a time-based lifetime.

use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime};

use loopflow_model::contract::HarnessCatalog;
use tokio::sync::Mutex;

use crate::runtime;

const MAX_AGE: Duration = Duration::from_secs(300);

static CATALOG: CatalogCache = CatalogCache {
    answer: RwLock::new(None),
    refreshing: Mutex::const_new(()),
};

struct CatalogCache {
    answer: RwLock<Option<(SystemTime, Arc<HarnessCatalog>)>>,
    refreshing: Mutex<()>,
}

pub fn harness_catalog(refresh: bool) -> Arc<HarnessCatalog> {
    runtime::block_on(CATALOG.read(refresh))
}

impl CatalogCache {
    async fn read(&'static self, refresh: bool) -> Arc<HarnessCatalog> {
        let before = self.answer.read().expect("catalog answer").clone();
        if let Some((at, answer)) = &before {
            if !refresh {
                if at.elapsed().unwrap_or_default() >= MAX_AGE {
                    if let Ok(refreshing) = self.refreshing.try_lock() {
                        tokio::spawn(async move {
                            let _refreshing = refreshing;
                            self.probe().await;
                        });
                    }
                }
                return answer.clone();
            }
        }
        let _refreshing = self.refreshing.lock().await;
        if let Some((_, latest)) = self.answer.read().expect("catalog answer").as_ref() {
            if before
                .as_ref()
                .is_none_or(|(_, previous)| !Arc::ptr_eq(previous, latest))
            {
                return latest.clone();
            }
        }
        self.probe().await
    }

    async fn probe(&self) -> Arc<HarnessCatalog> {
        let answer = Arc::new(crate::harness::models::discover().await);
        *self.answer.write().expect("catalog answer") = Some((SystemTime::now(), answer.clone()));
        answer
    }
}
