use thiserror::Error;

use serde::Serialize;

#[derive(Debug, Clone, Error)]
pub enum LoadError {
    #[error("No agent selected. Use -a <harness> for this command or lf set --global default_agent <harness> to save a preference (claude, codex, opencode, pi, agy). Without a preference, exactly one supported harness must be installed.")]
    AgentSelection,
    #[error("{0}")]
    HarnessUnavailable(String),
    #[error("unsupported agent: {0}; choose claude, codex, opencode, pi, or agy")]
    InvalidAgent(String),
    #[error("skill or flow not found: {0}. Run `lf skill ls` or `lf flow ls` to discover definitions, or `lf : <message>` to send a message")]
    TargetNotFound(String),
    #[error("graph not found: {0}. For a skill, use `lf skill run {0}`")]
    GraphNotFound(String),
    #[error("skill not found: {0}")]
    SkillNotFound(String),
    #[error("invalid graph: {0}")]
    InvalidGraph(String),
    #[error("invalid skill: {0}")]
    InvalidSkill(String),
    /// A setting key, value or destination the catalog refuses; the message names the key.
    #[error("{0}")]
    InvalidSetting(String),
    #[error("io error: {0}")]
    Io(String),
}

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("graph not found: {0}")]
    GraphNotFound(String),
    #[error("skill not found: {0}")]
    SkillNotFound(String),
    #[error("invalid graph: {0}")]
    InvalidGraph(String),
    #[error("execution failed: {0}")]
    ExecutionFailed(String),
    #[error("io error: {0}")]
    IoError(String),
}

#[derive(Debug, Error, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum GitError {
    #[error(
        "remove worktree: Session {session} is running in this worktree; stop it before removing"
    )]
    RunningSession { session: String },
    #[error("{command}: {stderr}")]
    CommandFailed { command: String, stderr: String },
    #[error("io error: {0}")]
    Io(String),
}

impl From<LoadError> for CoreError {
    fn from(err: LoadError) -> Self {
        match err {
            LoadError::GraphNotFound(name) => CoreError::GraphNotFound(name),
            LoadError::SkillNotFound(name) => CoreError::SkillNotFound(name),
            LoadError::InvalidGraph(msg) => CoreError::InvalidGraph(msg),
            other => CoreError::ExecutionFailed(other.to_string()),
        }
    }
}

impl From<std::io::Error> for CoreError {
    fn from(err: std::io::Error) -> Self {
        CoreError::IoError(err.to_string())
    }
}

impl From<GitError> for CoreError {
    fn from(err: GitError) -> Self {
        CoreError::ExecutionFailed(err.to_string())
    }
}

impl From<std::io::Error> for GitError {
    fn from(err: std::io::Error) -> Self {
        GitError::Io(err.to_string())
    }
}

impl From<std::io::Error> for LoadError {
    fn from(err: std::io::Error) -> Self {
        LoadError::Io(err.to_string())
    }
}

impl From<crate::work_context::WorkContextError> for LoadError {
    fn from(err: crate::work_context::WorkContextError) -> Self {
        Self::InvalidSetting(err.to_string())
    }
}
