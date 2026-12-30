//! Task interrupt receipts and live delivery.

use crate::store::SharedStore;
use loopflow_model::durable::WorkRef;
use loopflow_model::id::WorkId;

#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorkControlReceipt {
    /// An interrupt was recorded; `target` says what it reached and how.
    Interrupt { work: WorkRef, target: String },
    /// Nothing was live, so nothing was recorded.
    NoLiveRun { work: WorkRef },
}

impl WorkControlReceipt {
    pub fn summary(&self, issue: &str) -> String {
        match self {
            Self::Interrupt { target, .. } => format!("{issue}: {target}"),
            Self::NoLiveRun { .. } => {
                format!("{issue} has no live run; nothing to stop. Scheduled automation is off.")
            }
        }
    }
}

/// End the current turn if an interrupt was requested after `*cursor`. The
/// interrupt is a one-time durable event, so the cursor only advances (a turn
/// boundary never resets it) — a request is acted on exactly once per run.
pub(crate) async fn observe_interrupt(
    store: &SharedStore,
    task: &WorkId,
    harness: &mut dyn crate::harness::Driver,
    cursor: &mut i64,
) {
    match store.latest_interrupt_id(task).await {
        Ok(id) if id > *cursor => {
            *cursor = id;
            if let Err(error) = harness.interrupt().await {
                tracing::warn!(%error, "interrupt request failed to reach the provider");
            }
        }
        Ok(_) => {}
        Err(error) => tracing::warn!(%error, "failed to read interrupt requests"),
    }
}
