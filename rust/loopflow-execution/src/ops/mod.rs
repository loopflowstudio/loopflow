mod abandon;
pub mod branch_prune;
pub mod checkout;
pub mod child;
pub mod ci;
mod commit;
pub mod context;
mod error;
pub(crate) mod git_operation;
pub mod graph_process;
pub mod land;
pub mod linear;
pub mod machine_state;
pub mod memory;
pub mod plan_hub;
pub mod planning_sync;
mod pr;
pub mod pr_landing;
pub mod pr_resync;
mod progress;
mod read_retry;
pub mod recovery;
pub(crate) mod review_evidence;
pub mod run;
pub mod session;
pub mod survival;
pub use run::WORK_DECLARATION_ENV;
mod sync;
pub(crate) mod sync_execution;
pub use sync::landed_at;
pub mod task;
pub mod task_actions;
pub mod task_execution;
#[doc(hidden)]
pub mod task_input;
pub mod task_location;
pub mod task_ownership;
pub mod task_run;
pub mod telemetry;
pub mod trace;
pub mod tracker;
pub mod tracker_events;
pub mod turn_fork;
pub mod util;
pub mod wave_lifecycle;
pub mod work;
pub mod workspace;
pub mod wt;

pub use commit::{
    commit_selected, commit_step, commit_workflow, step_commit_pending, CommitOptions, CommitPush,
    CommitResult,
};
pub use error::{OpsError, OpsResult};
pub use land::{arm, submit, LandOptions};
pub use pr::{current_pr, PrInfo, PrOptions, Published};
pub use progress::{NullProgress, Progress};
pub use run::render_task_context;
#[doc(hidden)]
pub use run::{
    resolve_execution_binding, resolve_work_binding, resolve_work_selection, WorkBinding,
    WorkSelection,
};
pub use sync::{
    abort_sync_for_resolution, continue_sync_for_resolution, plan_sync, recover_sync,
    sync_class_name, sync_strategy_name, sync_with_plan, sync_with_recovery, SyncClass,
    SyncOptions, SyncPlan, SyncRecovery, SyncStrategy, SyncVerification,
};
pub use trace::{hash_prompt, trace_enabled, MockResponses, OpTrace, Tracer};
pub use workspace::publish as create_or_update_pr;

pub mod work_move;

/// The conclusion's shape, enforced natively where the provider supports it.
pub(super) fn conclusion_schema(statuses: [&str; 2]) -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "status": {"type": "string", "enum": statuses},
            "summary": {"type": "string"},
        },
        "required": ["status", "summary"],
        "additionalProperties": false,
    })
}

pub(super) fn parse_conclusion<T: serde::de::DeserializeOwned>(
    skill: &str,
    answer: &str,
) -> Result<T, OpsError> {
    let json = answer.trim();
    let json = json
        .strip_prefix("```json")
        .or_else(|| json.strip_prefix("```"))
        .and_then(|json| json.strip_suffix("```"))
        .unwrap_or(json)
        .trim();
    serde_json::from_str(json).map_err(|error| {
        OpsError::Message(format!(
            "{skill} returned an unreadable result: {error}\n{answer}"
        ))
    })
}
