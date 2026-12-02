//! Which plan records the hub carries alongside a tracker.
use std::path::Path;

use loopflow_storage::sqlite::plan_carriers::CarrierScope;

pub fn scope(repo: &str) -> CarrierScope {
    use crate::config::TrackerConfig;
    match crate::config::load_planning_transport(Path::new(repo)) {
        Ok(Some(TrackerConfig::Linear { .. } | TrackerConfig::Asana { .. })) | Err(_) => {
            CarrierScope::LoopflowOnly
        }
        Ok(_) => CarrierScope::Full,
    }
}
