//! The next recommended Task operation projected from Work, delivery, and controller evidence.

use loopflow_model::delivery::QueuedCompletion;
use serde::{Deserialize, Serialize};

use crate::ops::task_execution::{TaskExecutionSnapshot, TaskExecutionState};
use loopflow_storage::execution::TaskState;
use loopflow_storage::work::task::{
    CiObservation, CiState, PrMergeMode, PrMergeRequest, PrPhase, TaskPr,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum TaskAction {
    Run,
    OpenPr,
    NoAction,
}

impl TaskAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Run => "run",
            Self::OpenPr => "open_pr",
            Self::NoAction => "no_action",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TaskActionModel {
    pub recommended: Option<TaskAction>,
    pub reason: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BreakpointActionEvidence<'a> {
    pub blocked: bool,
    pub sentence: &'a str,
}

impl BreakpointActionEvidence<'_> {
    /// Whether this parked breakpoint owns the Task's execution state: always when
    /// idle, and when blocked if the worker's pending verdict is blocked.
    pub fn owns_execution(self, state: TaskExecutionState) -> bool {
        state == TaskExecutionState::Idle || (state == TaskExecutionState::Blocked && self.blocked)
    }
}

#[derive(Debug)]
pub struct TaskActionEvidence<'a> {
    pub status: TaskState,
    pub hold_reason: Option<&'a str>,
    pub execution: Option<&'a TaskExecutionSnapshot>,
    pub latest_pr_phase: Option<PrPhase>,
    pub latest_pr_merge_request: Option<&'a PrMergeRequest>,
    pub latest_pr_presentation_current: Option<bool>,
    /// The Task's Graph stands at `end`.
    pub at_end: bool,
    pub completion: &'a CompletionReason<'a>,
    /// The Task's Graph is parked at a breakpoint.
    pub breakpoint: Option<BreakpointActionEvidence<'a>>,
    pub open_children: u32,
    pub run_refusal: Option<&'a str>,
    pub ci: Option<&'a CiObservation>,
    pub predecessor_phase: Option<PrPhase>,
    pub launch_refusal: Option<&'a str>,
}

impl<'a> TaskActionEvidence<'a> {
    /// Execution that still determines the next action after a Graph run parks.
    pub fn pending_execution(&self) -> Option<&'a TaskExecutionSnapshot> {
        self.execution.filter(|execution| {
            execution.state != TaskExecutionState::Idle
                && !self
                    .breakpoint
                    .is_some_and(|stop| stop.owns_execution(execution.state))
        })
    }

    /// An open Task can finish its own work while it still conducts children.
    fn finished_reason(&self) -> Option<String> {
        if self.status.is_terminal() || self.breakpoint.is_some() {
            return None;
        }
        let word = match self.latest_pr_phase {
            Some(PrPhase::Merged) => "Merged",
            Some(PrPhase::Working) | None if self.at_end => "Finished",
            _ => return None,
        };
        Some(match self.completion {
            CompletionReason::Queued(sentence) => (*sentence).to_owned(),
            CompletionReason::Refused(reason) => reason.clone(),
            CompletionReason::Clear => match self.open_children {
                0 => format!("{word}; complete the Task"),
                1 => format!("{word} · 1 child open"),
                count => format!("{word} · {count} children open"),
            },
        })
    }
}

#[derive(Debug)]
pub enum CompletionReason<'a> {
    Queued(&'a str),
    Refused(String),
    Clear,
}

impl<'a> CompletionReason<'a> {
    pub fn recorded(
        store: &crate::store::SharedStore,
        pr: Option<&TaskPr>,
        at_end: bool,
        completion: Option<&'a QueuedCompletion>,
    ) -> super::OpsResult<Self> {
        if let Some(queued) = completion {
            return Ok(Self::Queued(&queued.sentence));
        }
        if !at_end {
            return Ok(Self::Clear);
        }
        Ok(super::task::recorded_completion_refusal(store, pr)?.map_or(Self::Clear, Self::Refused))
    }

    pub fn paused_reason(&self, identifier: &str, at_end: bool) -> String {
        if !at_end {
            return loopflow_storage::sqlite::task_pause::paused_sentence(identifier);
        }
        match self {
            Self::Queued(sentence) => (*sentence).to_owned(),
            Self::Refused(reason) => format!("Task is at the end. {reason}."),
            Self::Clear => {
                format!("Task is at the end. `lf work complete {identifier}` finishes it.")
            }
        }
    }
}

/// A live Run or a hold can take priority over the reason a Task is finished.
pub fn derive_task_actions(evidence: &TaskActionEvidence) -> (TaskActionModel, Option<String>) {
    let finished = evidence.finished_reason();
    (recommendation(evidence, finished.as_deref()), finished)
}

fn recommendation(evidence: &TaskActionEvidence, finished: Option<&str>) -> TaskActionModel {
    if let Some(reason) = evidence.hold_reason {
        return action(TaskAction::NoAction, reason);
    }
    if evidence.status.is_terminal() {
        return action(TaskAction::NoAction, "Task is terminal");
    }
    if let Some(execution) = evidence
        .execution
        .filter(|execution| execution.state == TaskExecutionState::Running)
    {
        return action(TaskAction::NoAction, &execution.reason);
    }
    let model = if let Some(reason) = finished {
        action(TaskAction::NoAction, reason)
    } else if let Some(execution) = evidence.pending_execution() {
        return action(TaskAction::NoAction, &execution.reason);
    } else if let Some(refusal) = evidence.launch_refusal {
        return action(TaskAction::NoAction, refusal);
    } else if let Some(breakpoint) = evidence.breakpoint {
        action(
            if breakpoint.blocked {
                TaskAction::NoAction
            } else {
                TaskAction::Run
            },
            breakpoint.sentence,
        )
    } else {
        phase_action(evidence)
    };
    let model = apply_predecessor(model, evidence.predecessor_phase);
    apply_run_refusal(model, evidence.run_refusal)
}

fn phase_action(evidence: &TaskActionEvidence) -> TaskActionModel {
    match evidence.latest_pr_phase {
        Some(PrPhase::Open) if evidence.latest_pr_presentation_current == Some(false) => action(
            TaskAction::Run,
            "refresh the reviewer-facing PR title and body for the current head, then settle it with `lf land`",
        ),
        Some(PrPhase::Open) => match evidence.ci {
            Some(ci) if ci.state == CiState::Failing => {
                action(TaskAction::Run, ci_failure_reason(ci))
            }
            _ if evidence.latest_pr_merge_request.is_none() => action(
                TaskAction::Run,
                "PR is published but settlement is not armed; run `lf land`",
            ),
            Some(ci) if ci.state == CiState::Passing => {
                let request = evidence
                    .latest_pr_merge_request
                    .expect("checked merge request above");
                let short = request.head_sha.chars().take(12).collect::<String>();
                match request.mode {
                    PrMergeMode::User => {
                        action(TaskAction::OpenPr, format!("merge head {short} on GitHub"))
                    }
                    PrMergeMode::Auto => action(
                        TaskAction::NoAction,
                        format!("GitHub auto-merge is settling head {short}"),
                    ),
                }
            }
            Some(_) => action(TaskAction::NoAction, "required checks still running"),
            None => action(
                TaskAction::NoAction,
                "required checks have not been observed",
            ),
        },
        Some(PrPhase::Publishing) => action(TaskAction::Run, "retry publication"),
        Some(PrPhase::Abandoned) => {
            action(TaskAction::NoAction, "PR closed without merge; reopen the same PR or abandon the Task")
        }
        Some(PrPhase::Working) | None => action(
            TaskAction::Run,
            "run the next work with `lf run`; inspect earlier Graphs and independent Sessions first",
        ),
        Some(phase) => action(TaskAction::NoAction, format!("unsupported PR phase: {}", phase.as_str())),
    }
}

fn apply_predecessor(model: TaskActionModel, predecessor: Option<PrPhase>) -> TaskActionModel {
    match predecessor {
        Some(PrPhase::Abandoned) => action(
            TaskAction::Run,
            "parent PR was abandoned; sync or abandon this stack",
        ),
        _ => model,
    }
}

fn apply_run_refusal(model: TaskActionModel, refusal: Option<&str>) -> TaskActionModel {
    if !matches!(model.recommended, Some(TaskAction::Run)) {
        return model;
    }
    match refusal {
        Some(refusal) => action(TaskAction::NoAction, refusal),
        None => model,
    }
}

fn action(recommended: TaskAction, reason: impl Into<String>) -> TaskActionModel {
    TaskActionModel {
        recommended: Some(recommended),
        reason: reason.into(),
    }
}

pub fn ci_failure_reason(ci: &CiObservation) -> String {
    let names = ci
        .failing_checks
        .iter()
        .map(|check| check.name.as_str())
        .collect::<Vec<_>>();
    if names.is_empty() {
        "required checks failed".into()
    } else {
        format!("required checks failed: {}", names.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use time::OffsetDateTime;

    use super::{
        derive_task_actions, BreakpointActionEvidence, CompletionReason, TaskAction,
        TaskActionEvidence,
    };
    use crate::ops::task_execution::{TaskExecutionSnapshot, TaskExecutionState};
    use loopflow_storage::execution::TaskState;
    use loopflow_storage::work::task::{
        CiObservation, CiState, PrMergeMode, PrMergeRequest, PrPhase,
    };

    fn evidence<'a>(phase: PrPhase, ci: Option<&'a CiObservation>) -> TaskActionEvidence<'a> {
        TaskActionEvidence {
            status: TaskState::Idle,
            hold_reason: None,
            execution: None,
            latest_pr_phase: Some(phase),
            latest_pr_merge_request: None,
            latest_pr_presentation_current: Some(true),
            at_end: false,
            completion: &CompletionReason::Clear,
            breakpoint: None,
            open_children: 0,
            run_refusal: None,
            ci,
            predecessor_phase: None,
            launch_refusal: None,
        }
    }

    #[test]
    fn abandoned_parent_never_recommends_resuming_terminal_or_canceling_tasks() {
        for (status, reason) in [
            (TaskState::Done, "Task is terminal"),
            (TaskState::Abandoned, "Task is terminal"),
        ] {
            let mut evidence = evidence(PrPhase::Working, None);
            evidence.status = status;
            evidence.predecessor_phase = Some(PrPhase::Abandoned);
            let (model, _) = derive_task_actions(&evidence);
            assert_eq!(model.recommended, Some(TaskAction::NoAction));
            assert_eq!(model.reason, reason);
        }
    }

    #[test]
    fn active_or_uncertain_execution_never_recommends_another_implementation() {
        for state in [
            TaskExecutionState::Starting,
            TaskExecutionState::Running,
            TaskExecutionState::Unknown,
            TaskExecutionState::Blocked,
        ] {
            let execution = TaskExecutionSnapshot {
                state,
                reason: "Inspect the existing worker".into(),
                step: None,
                captured: None,
                died: None,
            };
            let mut evidence = evidence(PrPhase::Open, None);
            evidence.execution = Some(&execution);
            evidence.launch_refusal = Some("next launch configuration is invalid");
            evidence.latest_pr_presentation_current = Some(false);
            evidence.predecessor_phase = Some(PrPhase::Abandoned);
            let (model, _) = derive_task_actions(&evidence);
            assert_eq!(model.recommended, Some(TaskAction::NoAction));
            assert_eq!(model.reason, execution.reason);
        }
    }

    #[test]
    fn nonresumable_execution_blocker_names_the_user_as_next_owner() {
        let mut evidence = evidence(PrPhase::Working, None);
        evidence.launch_refusal = Some(
            "Task execution boundary is blocked: linked Git index.lock is not writable; correct the filesystem capability before starting a new Session",
        );

        let (model, _) = derive_task_actions(&evidence);

        assert_eq!(model.recommended, Some(TaskAction::NoAction));
        assert_eq!(
            model.reason,
            "Task execution boundary is blocked: linked Git index.lock is not writable; correct the filesystem capability before starting a new Session"
        );
    }

    #[test]
    fn passing_published_pr_requires_settlement_to_be_armed() {
        let ci = CiObservation {
            head_sha: "head".to_string(),
            state: CiState::Passing,
            failing_checks: Vec::new(),
            observed_at: OffsetDateTime::now_utc(),
        };
        let evidence = evidence(PrPhase::Open, Some(&ci));

        let (model, _) = derive_task_actions(&evidence);

        assert_eq!(model.recommended, Some(TaskAction::Run));
        assert_eq!(
            model.reason,
            "PR is published but settlement is not armed; run `lf land`"
        );
    }

    #[test]
    fn stale_or_missing_pr_copy_is_actionable_before_merge_state() {
        let mut evidence = evidence(PrPhase::Open, None);
        evidence.latest_pr_presentation_current = Some(false);

        let (model, _) = derive_task_actions(&evidence);

        assert_eq!(model.recommended, Some(TaskAction::Run));
        assert!(model.reason.contains("reviewer-facing PR title and body"));
    }

    #[test]
    fn a_merged_task_with_open_children_is_not_asked_to_complete() {
        let mut evidence = evidence(PrPhase::Merged, None);
        assert_eq!(
            derive_task_actions(&evidence).0.reason,
            "Merged; complete the Task"
        );
        evidence.open_children = 1;
        assert_eq!(
            derive_task_actions(&evidence).0.reason,
            "Merged · 1 child open"
        );
        // A new Graph pass running on a merged Task reports the live run, not the earlier merge.
        let running = TaskExecutionSnapshot {
            state: TaskExecutionState::Running,
            reason: "code at implement".into(),
            step: Some("implement".into()),
            captured: None,
            died: None,
        };
        evidence.execution = Some(&running);
        assert_eq!(derive_task_actions(&evidence).0.reason, "code at implement");
    }

    #[test]
    fn a_task_with_no_pr_at_the_end_of_its_graph_is_finished() {
        let mut evidence = evidence(PrPhase::Working, None);
        evidence.latest_pr_phase = None;
        assert_eq!(
            derive_task_actions(&evidence).0.recommended,
            Some(TaskAction::Run)
        );
        evidence.at_end = true;
        evidence.open_children = 2;
        let (model, _) = derive_task_actions(&evidence);
        assert_eq!(model.recommended, Some(TaskAction::NoAction));
        assert_eq!(model.reason, "Finished · 2 children open");
        evidence.open_children = 0;
        let (model, _) = derive_task_actions(&evidence);
        assert_eq!(model.recommended, Some(TaskAction::NoAction));
        assert_eq!(model.reason, "Finished; complete the Task");

        evidence.latest_pr_phase = Some(PrPhase::Working);
        assert_eq!(derive_task_actions(&evidence).0, model);
        let refusal = CompletionReason::Refused("INF-456 is stacked on this Task".into());
        evidence.completion = &refusal;
        assert_eq!(
            derive_task_actions(&evidence).0.reason,
            "INF-456 is stacked on this Task"
        );
        evidence.completion = &CompletionReason::Clear;

        // At `end` with a PR still open, the PR is what is left.
        evidence.latest_pr_phase = Some(PrPhase::Open);
        let (model, _) = derive_task_actions(&evidence);
        assert!(model.reason.contains("`lf land`"));
    }

    #[test]
    fn queued_completion_replaces_end_prompts_but_keeps_the_open_pr_action() {
        let mut evidence = evidence(PrPhase::Working, None);
        evidence.completion = &CompletionReason::Queued("queued sentence");
        assert_eq!(
            evidence.completion.paused_reason("INF-123", false),
            CompletionReason::Clear.paused_reason("INF-123", false)
        );
        evidence.at_end = true;
        assert_eq!(
            evidence.completion.paused_reason("INF-123", true),
            "queued sentence"
        );
        for phase in [PrPhase::Working, PrPhase::Merged] {
            evidence.latest_pr_phase = Some(phase);
            let (action, finished) = derive_task_actions(&evidence);
            assert_eq!(action.reason, "queued sentence");
            assert_eq!(finished.as_deref(), Some("queued sentence"));
        }
        evidence.latest_pr_phase = Some(PrPhase::Open);
        let (action, finished) = derive_task_actions(&evidence);
        assert!(finished.is_none());
        assert!(action.reason.contains("`lf land`"));
    }

    #[test]
    fn run_refusal_suppresses_run_during_a_working_pr() {
        let mut evidence = evidence(PrPhase::Working, None);
        evidence.run_refusal = Some("Task worktree is still initializing");

        let (model, _) = derive_task_actions(&evidence);

        assert_eq!(model.recommended, Some(TaskAction::NoAction));
        assert_eq!(model.reason, "Task worktree is still initializing");
    }

    #[test]
    fn user_merge_request_recommends_the_exact_merge() {
        let ci = CiObservation {
            head_sha: "head-1234567890".to_string(),
            state: CiState::Passing,
            failing_checks: Vec::new(),
            observed_at: OffsetDateTime::now_utc(),
        };
        let request = PrMergeRequest {
            mode: PrMergeMode::User,
            requested_at: OffsetDateTime::now_utc(),
            head_sha: ci.head_sha.clone(),
        };
        let mut evidence = evidence(PrPhase::Open, Some(&ci));
        evidence.latest_pr_merge_request = Some(&request);

        let (model, _) = derive_task_actions(&evidence);

        assert_eq!(model.recommended, Some(TaskAction::OpenPr));
        assert_eq!(model.reason, "merge head head-1234567 on GitHub");
    }

    #[test]
    fn auto_merge_request_is_owned_by_github() {
        let ci = CiObservation {
            head_sha: "head".to_string(),
            state: CiState::Passing,
            failing_checks: Vec::new(),
            observed_at: OffsetDateTime::now_utc(),
        };
        let request = PrMergeRequest {
            mode: PrMergeMode::Auto,
            requested_at: OffsetDateTime::now_utc(),
            head_sha: ci.head_sha.clone(),
        };
        let mut evidence = evidence(PrPhase::Open, Some(&ci));
        evidence.latest_pr_merge_request = Some(&request);

        let (model, _) = derive_task_actions(&evidence);

        assert_eq!(model.recommended, Some(TaskAction::NoAction));
        assert_eq!(model.reason, "GitHub auto-merge is settling head head");
    }

    #[test]
    fn repository_named_failure_requires_repair() {
        let ci = CiObservation {
            head_sha: "head".to_string(),
            state: CiState::Failing,
            failing_checks: vec![loopflow_storage::work::task::CiCheck {
                name: "scratch-clear".to_string(),
                url: None,
            }],
            observed_at: OffsetDateTime::now_utc(),
        };
        let request = PrMergeRequest {
            mode: PrMergeMode::User,
            requested_at: OffsetDateTime::now_utc(),
            head_sha: ci.head_sha.clone(),
        };
        let mut evidence = evidence(PrPhase::Open, Some(&ci));
        evidence.latest_pr_merge_request = Some(&request);

        let (model, _) = derive_task_actions(&evidence);

        assert_eq!(model.recommended, Some(TaskAction::Run));
    }

    #[test]
    fn parked_breakpoint_owns_action_across_pr_phases_and_blocked_verdicts() {
        // after-explore with no PR recommends Run with the breakpoint sentence.
        let mut explore = evidence(PrPhase::Working, None);
        explore.latest_pr_phase = None;
        explore.breakpoint = Some(BreakpointActionEvidence {
            blocked: false,
            sentence: "At breakpoint after-explore.",
        });
        let (model, _) = derive_task_actions(&explore);
        assert_eq!(model.recommended, Some(TaskAction::Run));
        assert_eq!(model.reason, "At breakpoint after-explore.");

        // after-ship-review with an open PR does not fall through to `lf land`.
        let mut ship_review = evidence(PrPhase::Open, None);
        ship_review.breakpoint = Some(BreakpointActionEvidence {
            blocked: false,
            sentence: "At breakpoint after-ship-review.",
        });
        let (model, _) = derive_task_actions(&ship_review);
        assert_eq!(model.recommended, Some(TaskAction::Run));
        assert_eq!(model.reason, "At breakpoint after-ship-review.");

        // after-verify with a merged PR still belongs to the breakpoint.
        let mut verify = evidence(PrPhase::Merged, None);
        verify.breakpoint = Some(BreakpointActionEvidence {
            blocked: false,
            sentence: "At breakpoint after-verify.",
        });
        let (model, _) = derive_task_actions(&verify);
        assert_eq!(model.recommended, Some(TaskAction::Run));
        assert_eq!(model.reason, "At breakpoint after-verify.");

        // Blocked worker verdict (auto off -> Idle, auto on / -b -> Blocked) emits NoAction
        // with the breakpoint sentence rather than generic execution error text.
        for state in [TaskExecutionState::Idle, TaskExecutionState::Blocked] {
            let execution = TaskExecutionSnapshot {
                state,
                reason: "blocked: Two incompatible schema migrations".into(),
                step: Some("ship-review".into()),
                captured: None,
                died: None,
            };
            let mut blocked = evidence(PrPhase::Open, None);
            blocked.execution = Some(&execution);
            blocked.breakpoint = Some(BreakpointActionEvidence {
                blocked: true,
                sentence:
                    "At breakpoint after-ship-review. Blocked: Two incompatible schema migrations",
            });
            let (model, _) = derive_task_actions(&blocked);
            assert_eq!(model.recommended, Some(TaskAction::NoAction));
            assert_eq!(
                model.reason,
                "At breakpoint after-ship-review. Blocked: Two incompatible schema migrations"
            );
        }

        // Launch and run refusals still suppress Run at a breakpoint.
        let mut refused = explore;
        refused.run_refusal = Some("Task worktree is still initializing");
        let (model, _) = derive_task_actions(&refused);
        assert_eq!(model.recommended, Some(TaskAction::NoAction));
        assert_eq!(model.reason, "Task worktree is still initializing");

        refused.run_refusal = None;
        refused.launch_refusal = Some("next launch configuration is invalid");
        let (model, _) = derive_task_actions(&refused);
        assert_eq!(model.recommended, Some(TaskAction::NoAction));
        assert_eq!(model.reason, "next launch configuration is invalid");
    }
}
