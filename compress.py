from pathlib import Path
import re
d=Path('rust/loopflow-execution/src/ops')
p=d/'task_actions.rs'
s=p.read_text().replace('use crate::ops::task_execution', 'use crate::ops::task_execution',1)
s=s.replace('use loopflow_storage::work::task::{CiObservation, CiState, PrMergeMode, PrMergeRequest, PrPhase};','use loopflow_storage::work::task::{CiObservation, CiState, PrMergeMode, PrMergeRequest, PrPhase, TaskPr};')
s=s.replace("    pub completion: Option<&'a QueuedCompletion>,\n    pub completion_refusal: Option<&'a str>,", "    pub completion: CompletionReason<'a>,")
a=s.index('\n}\n\npub fn paused_task_reason')
b=s.index('pub fn derive_task_actions',a)
s=s[:a]+'''

    /// An open Task can finish its own work while it still conducts children.
    pub fn finished_reason(&self) -> Option<String> {
        if self.status.is_terminal() || self.breakpoint.is_some() {
            return None;
        }
        let word = match self.latest_pr_phase {
            Some(PrPhase::Merged) => "Merged",
            Some(PrPhase::Working) | None if self.at_end => "Finished",
            _ => return None,
        };
        Some(match &self.completion {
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
        if at_end {
            if let Some(reason) = super::task::recorded_completion_refusal(store, pr)? {
                return Ok(Self::Refused(reason));
            }
        }
        Ok(Self::Clear)
    }

    pub fn paused_reason(&self, identifier: &str, at_end: bool) -> String {
        if !at_end {
            return loopflow_storage::sqlite::task_pause::paused_sentence(identifier);
        }
        match self {
            Self::Queued(sentence) => (*sentence).to_owned(),
            Self::Refused(reason) => format!("Task is at the end. {reason}."),
            Self::Clear => format!("Task is at the end. `lf work complete {identifier}` finishes it."),
        }
    }
}

'''+s[b:]
a=s.index('    let finished = Finished::of(')
b=s.index('    if finished.is_none()',a)
s=s[:a]+'''    let finished = evidence.finished_reason();
'''+s[b:]
a=s.index('        (Some(finished), _) =>')
b=s.index('        (None, Some(breakpoint))',a)
s=s[:a]+'''        (Some(reason), _) => action(TaskAction::NoAction, reason),
'''+s[b:]
a=s.index("/// How an open Task's own work ended.")
b=s.index('fn apply_predecessor',a)
s=s[:a]+s[b:]
s=s.replace('use super::{derive_task_actions, BreakpointActionEvidence, TaskAction, TaskActionEvidence};','use super::{derive_task_actions, BreakpointActionEvidence, CompletionReason, TaskAction, TaskActionEvidence};')
s=s.replace('            completion: None,\n            completion_refusal: None,','            completion: CompletionReason::Clear,').replace('evidence.completion_refusal = Some("INF-456 is stacked on this Task");','evidence.completion = CompletionReason::Refused("INF-456 is stacked on this Task".into());').replace('evidence.completion_refusal = None;', 'evidence.completion = CompletionReason::Clear;')
a=s.index('    fn queued_completion_replaces_a_paused_refusal_only_at_end()')
b=s.index('    #[test]\n    fn run_refusal_suppresses',a)
s=s[:a]+'''    fn a_queued_request_owns_the_paused_end_and_finished_reason_but_keeps_the_open_pr_action() {
        let mut evidence = evidence(PrPhase::Working, None);
        evidence.completion = CompletionReason::Queued("queued sentence");
        assert_eq!(evidence.completion.paused_reason("INF-123", false),
                   CompletionReason::Clear.paused_reason("INF-123", false));
        evidence.at_end = true;
        assert_eq!(evidence.completion.paused_reason("INF-123", true), "queued sentence");
        assert_eq!(derive_task_actions(&evidence).reason, "queued sentence");
        evidence.latest_pr_phase = Some(PrPhase::Merged);
        assert_eq!(derive_task_actions(&evidence).reason, "queued sentence");
        evidence.latest_pr_phase = Some(PrPhase::Open);
        assert!(derive_task_actions(&evidence).reason.contains("`lf land`"));
    }

'''+s[b:]
s=s.replace('is not treated as Finished::Merged.', 'still belongs to the breakpoint.')
p.write_text(s)
p=d/'task/snapshot.rs'
s=p.read_text().replace('derive_task_actions, paused_task_reason,', 'derive_task_actions, CompletionReason,')
a=s.index('        let refusal = if at_end')
b=s.index('        let action_evidence',a)
s=s[:a]+'''        let reason = CompletionReason::recorded(store, pr.as_ref(), at_end, completion.as_ref())?;
        let hold_reason = held.then(|| reason.paused_reason(&task.identifier, at_end));
'''+s[b:]
s=s.replace('            completion: completion.as_ref(),\n            completion_refusal: refusal.as_deref(),','            completion: reason,')
p.write_text(s)
p=d/'task.rs'
s=p.read_text().replace('pub fn recorded_completion_refusal(', 'pub(super) fn recorded_completion_refusal(')
p.write_text(s)
p=Path('rust/loopflow/src/lf/commands/waves.rs')
s=p.read_text().replace('use loopflow_execution::ops::task_actions::{paused_task_reason, BreakpointActionEvidence};','use loopflow_execution::ops::task_actions::{BreakpointActionEvidence, CompletionReason};')
s=s.replace('    /// How the Task\'s own work ended, while it is open. Not on the wire.',"    /// Whether this open Task has finished its own work.").replace('pub(crate) finished: Option<loopflow_execution::ops::task_actions::Finished>,','pub(crate) finished: bool,')
a=s.index('    let refusal = if at_end')
b=s.index('    let run_control =',a)
c=s.index('    let conducting =',a)
conducting=s[c:b]
s=s[:a]+s[b:]
a=s.index('    let hold_reason = held.then(')
b=s.index('    let next_move = if let Some(runs_on)',a)
c=s.index('    let run_refusal = worktree_blocker',b)
e=s.index('    let condition = derive_task_condition(',c)
evidence=s[c:e].replace('        completion,\n        completion_refusal: refusal.as_deref(),','        completion: reason,')
s=s[:a]+'''    let reason = CompletionReason::recorded(store, pr, at_end, completion)?;
    let hold_reason = held.then(|| {
        run_control.unavailable.clone().unwrap_or_else(|| reason.paused_reason(&task.identifier, at_end))
    });
'''+evidence+'''    let finished_reason = action_evidence.finished_reason();
    let finished = finished_reason.is_some();
'''+conducting+s[b:c]+s[e:]
s=s.replace('use loopflow_execution::ops::task_actions::TaskActionEvidence;', 'use loopflow_execution::ops::task_actions::{CompletionReason, TaskActionEvidence};')
s=re.sub(r'completion: None,\n +completion_refusal: None,','completion: CompletionReason::Clear,',s)
p.write_text(s)
p=p.with_name('task_row.rs')
p.write_text(p.read_text().replace('task.finished.is_some()', 'task.finished'))
