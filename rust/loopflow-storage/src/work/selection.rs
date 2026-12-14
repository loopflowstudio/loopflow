use serde::{Deserialize, Serialize};

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkWorkspaceKind {
    Repository,
    Wave,
    Task,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SelectionState {
    Open,
    /// Session axis: a Task conversation is available for the person's next turn.
    Available,
    /// Session axis: a current Task Session report says it is working.
    Busy,
    Blocked,
    Error,
    /// Task axis: effective lifecycle, including withdrawal of never-started work.
    Unstarted,
    Idle,
    Active,
    Moving,
    /// Board axis: the Task's `TaskSection`.
    Backlog,
    Working,
    Done,
    /// Setting axis: the open Task's auto setting is on.
    Auto,
    /// Graph axis: the open Active Task is parked at a Graph breakpoint.
    Breakpoint,
}
