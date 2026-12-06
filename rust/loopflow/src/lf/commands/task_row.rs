//! Saved Work and the execution evidence that accompanies a status read.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use super::session::SessionFacts;
use super::waves::RoadmapTask;
use loopflow_execution::durable::{GraphProcessDetail, TaskState};
use loopflow_execution::session::GraphProcessSummaryState;
use loopflow_model::comment::{TaskComment, TaskComments};
use loopflow_model::durable::TaskRunsOn;
use loopflow_model::plan::PublishedPullRequest;
use loopflow_storage::rows::unix_to_datetime;
use loopflow_storage::sqlite::work_tree::WorkRow;

/// Saved Work with execution evidence when the read includes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TaskRow {
    pub id: String,
    pub identifier: String,
    pub title: String,
    /// The flat name segment, when this Work has one.
    #[serde(deserialize_with = "Option::deserialize")]
    pub short_name: Option<String>,
    /// The direct tree parent. Only the Personal Root has no parent.
    #[serde(deserialize_with = "Option::deserialize")]
    pub parent_id: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub description: Option<String>,
    /// The saved planning status, independent of execution state.
    #[serde(deserialize_with = "Option::deserialize")]
    pub status: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub ended_at: Option<i64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub end_reason: Option<String>,
    /// Sidebar preference on the answering Machine.
    pub pinned: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TaskEvidence {
    /// Null when execution on the owning Machine was not observed.
    #[serde(deserialize_with = "Option::deserialize")]
    pub lifecycle: Option<TaskState>,
    /// Why it is in that state, or what it waits on.
    pub reason: String,
    pub position: Option<TaskRowGraph>,
    /// Its published pull request.
    pub pr: Option<PublishedPullRequest>,
    /// The command that moves it on; `null` while it moves by itself, runs on
    /// another Machine or is closed.
    pub next: Option<String>,
    /// The Machine that runs it when another Machine than this one owns it;
    /// `null` when this Machine owns it or nobody does.
    #[serde(deserialize_with = "Option::deserialize")]
    pub runs_on: Option<TaskRunsOn>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TaskRowGraph {
    pub name: String,
    /// The step it stands at (`start`, `end`, a breakpoint or a landing wait); `null` while a run carries it.
    pub step: Option<String>,
}

/// `lf task status`: one Task with its Sessions, Graph processes and comments.
/// The enclosing Task names each one's Task and Wave. Wire type; no defaults.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskDetail {
    #[serde(flatten)]
    pub plan: super::waves::WorkPlan,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worktree: Option<std::path::PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub task: TaskRow,
    #[serde(flatten)]
    pub evidence: TaskEvidence,
    pub runtime: Option<super::waves::TaskRuntimeSnapshot>,
    /// Whose store answered for the Task's Graph, Sessions and Graph processes.
    pub reading: TaskReading,
    /// As `lf session list` lists them, joined by `id`.
    pub sessions: Vec<SessionFacts>,
    /// Which of `sessions` is the Task's conversation, the one the server
    /// starts again when it dies; `null` before the Task has one.
    #[serde(deserialize_with = "Option::deserialize")]
    pub conversation: Option<loopflow_model::id::LfSessionId>,
    /// The Graph the Task took up and where it stands on it, as the workflow
    /// line reads it; `null` before it takes one up.
    #[serde(deserialize_with = "Option::deserialize")]
    pub graph: Option<loopflow_execution::task_graph::TaskGraph>,
    pub graph_processes: Vec<TaskGraphRow>,
    pub comments: Option<TaskThread>,
    /// What the Task's run came to, written when it completed or was
    /// abandoned; `null` while it never has.
    #[serde(deserialize_with = "Option::deserialize")]
    pub summary: Option<loopflow_storage::sqlite::task_summaries::TaskSummary>,
    /// The Task's auto setting: on or off, and who set it when; `null`
    /// when nobody has.
    #[serde(deserialize_with = "Option::deserialize")]
    pub auto: Option<loopflow_storage::sqlite::Auto>,
    /// The Task this one is stacked on; `null` when it builds on the default branch.
    #[serde(deserialize_with = "Option::deserialize")]
    pub stack_parent: Option<loopflow_execution::ops::task::TaskStackParent>,
    /// The direct tree parent, which may sit above the repository.
    #[serde(deserialize_with = "Option::deserialize")]
    pub parent: Option<RelatedWork>,
    /// The Tasks filed from this one, in filing order.
    pub children: Vec<RelatedWork>,
}

/// Whose store a `lf task status` reading of the Task's Graph and Sessions
/// came from. Wire type; no defaults.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TaskReading {
    /// This Machine, which owns the Task or where nobody does.
    Here,
    /// The server of the Machine in `runs_on`.
    Owner,
    /// Neither: the Task runs on `runs_on`, and `reason` says why that
    /// Machine was not read.
    Unobserved { reason: String },
}

/// `Runs on mini since Nov 12 10:42; mini is not registered here, so its
/// Graph and Sessions are not read here`.
pub fn unobserved_reason(runs_on: &TaskRunsOn, reason: &str) -> String {
    format!(
        "{}; {reason}, so its Graph and Sessions are not read here",
        loopflow_execution::ops::task_ownership::runs_elsewhere(runs_on)
    )
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct RelatedWork {
    #[serde(flatten)]
    pub work: TaskRow,
    #[serde(flatten)]
    pub evidence: TaskEvidence,
}

impl From<&RoadmapTask> for RelatedWork {
    fn from(row: &RoadmapTask) -> Self {
        Self {
            work: row.task.work.clone(),
            evidence: TaskEvidence::of(row),
        }
    }
}

impl TaskEvidence {
    /// Where the Task stands, in a few words: "idle at ship-review · #12 open".
    pub fn standing(&self) -> String {
        let open = self.lifecycle.is_none_or(|state| !state.is_terminal());
        let mut standing = match self.lifecycle {
            Some(state) => match self
                .position
                .as_ref()
                .and_then(|graph| graph.step.as_deref())
            {
                Some(step) if open => format!("{state} at {step}"),
                _ => state.to_string(),
            },
            None => self.reason.clone(),
        };
        if let Some(pr) = self.pr.as_ref().filter(|_| open) {
            standing.push_str(&format!(" · #{} {}", pr.number, pr.phase.as_str()));
        }
        standing
    }
}

/// What `lf task status` adds to a Task's state line: " · auto: on by Maya, Nov 18 09:04".
pub fn auto_phrase(auto: &loopflow_storage::sqlite::Auto) -> String {
    use loopflow_storage::process::Starter;
    // A mark an earlier lf wrote may name nobody.
    let by = match &auto.by {
        Starter::Person { name: None } => String::new(),
        by => format!(" by {by}"),
    };
    let state = auto.state.as_str();
    let at = loopflow_execution::output::format_time(auto.at);
    format!(" · auto: {state}{by}, {at}")
}

/// One of the Task's Graph runs; `lf graph show <id>` draws it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskGraphRow {
    /// The Graph run.
    pub id: String,
    pub name: String,
    pub state: GraphProcessSummaryState,
    #[serde(deserialize_with = "Option::deserialize")]
    pub continued_by: Option<loopflow_model::id::LfProcessId>,
    /// The current or last step's position, "implement · pass 2"; `null` before a first step.
    pub step: Option<String>,
    /// When its latest step started, or its Graph process exited.
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
}

impl TaskGraphRow {
    pub(crate) fn of(detail: GraphProcessDetail) -> Self {
        let summary = detail.entry.summary;
        Self {
            step: detail.steps.last().map(|step| step.position()),
            updated_at: unix_to_datetime(summary.updated_at),
            id: summary.id,
            name: summary.name,
            state: summary.state,
            continued_by: summary.continued_by,
        }
    }
}

/// The Task's comment thread, as `lf steer` and `lf task report` keep it, without restating
/// the Task's identifier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskThread {
    pub comments: Vec<TaskComment>,
    pub pending_sync: Vec<String>,
    /// Losing local comment bodies; the thread contains the adopted Linear values.
    pub conflicts: std::collections::BTreeMap<String, String>,
    pub refresh_error: Option<String>,
}

impl From<TaskComments> for TaskThread {
    fn from(thread: TaskComments) -> Self {
        Self {
            comments: thread.comments,
            pending_sync: thread.pending_sync,
            conflicts: thread.conflicts,
            refresh_error: thread.refresh_error,
        }
    }
}

impl From<WorkRow> for TaskRow {
    fn from(work: WorkRow) -> Self {
        Self {
            id: work.id.to_string(),
            identifier: work.identifier,
            title: work.title,
            short_name: work.short_name,
            parent_id: work.parent_id.map(Into::into),
            description: work.description,
            status: work.status,
            ended_at: work.ended_at,
            end_reason: work.end_reason,
            pinned: work.pinned,
        }
    }
}

impl TaskEvidence {
    pub(crate) fn of(row: &RoadmapTask) -> Self {
        let lifecycle = row.lifecycle.observed_here(row.runs_on.is_some());
        Self {
            lifecycle,
            next: next_command(&row.task.identifier, row),
            reason: row
                .conducting
                .as_ref()
                .unwrap_or(&row.next_move.reason)
                .clone(),
            position: row
                .graph_name
                .clone()
                .filter(|_| lifecycle.is_some())
                .map(|name| TaskRowGraph {
                    name,
                    step: row.step.clone(),
                }),
            pr: row.reference.pull_request.clone(),
            runs_on: row.runs_on.clone(),
        }
    }
}

fn next_command(id: &str, task: &RoadmapTask) -> Option<String> {
    match task.lifecycle {
        TaskState::Done | TaskState::Abandoned | TaskState::Moving => None,
        _ if task.run_control.held || task.runs_on.is_some() => None,
        _ if task.finished.is_some() => task
            .conducting
            .is_none()
            .then(|| format!("lf work complete {id}")),
        _ if task.run_control.unavailable.is_none() => Some(format!("lf work run {id}")),
        _ => None,
    }
}
