use loopflow_model::contract::RetirementCause;
use thiserror::Error;

use crate::error::{CoreError, GitError, LoadError};

pub type OpsResult<T> = Result<T, OpsError>;

pub(super) const MANUAL_SYNC: &str = "Run `lf sync --manual` in the checkout, resolve and stage the conflicts, then run `lf sync --continue` and `lf commit` to push.";

#[derive(Debug, Error)]
pub enum OpsError {
    #[error(transparent)]
    Refused(#[from] crate::engine::Error),
    #[error(transparent)]
    Planning(#[from] crate::linear::LinearBindingError),
    /// A tracker request that failed in the tracker's terms (a rate limit).
    #[error(transparent)]
    Tracker(#[from] crate::ops::tracker::TrackerError),
    #[error(transparent)]
    TaskData(#[from] loopflow_storage::work::task::TaskDataError),
    #[error(transparent)]
    Git(#[from] GitError),
    #[error("core error: {0}")]
    Core(#[from] CoreError),
    #[error("load error: {0}")]
    Load(#[from] LoadError),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("command failed: {command}\n{stderr}")]
    CommandFailed { command: String, stderr: String },
    #[error("parse error: {0}")]
    Parse(String),
    #[error("no Task exists for {0:?}")]
    TaskNotFound(String),
    #[error("{0}")]
    Message(String),
    #[error("{detail}")]
    Retained {
        cause: RetirementCause,
        detail: String,
    },
    #[error("{0}")]
    DeliveryHeld(String),
    /// The commit landed in the checkout; only its push failed.
    #[error("{0}\nThe commit stays local; the next `lf commit` pushes it")]
    PushFailed(String),
    #[error("sync onto {onto} needs judgment: {summary}\n{MANUAL_SYNC}")]
    SyncNeedsJudgment { onto: String, summary: String },
    #[error("sync onto {onto} failed ({detail})")]
    SyncConflict {
        onto: String,
        detail: String,
        recovery: Option<Box<crate::ops::sync::SyncRecovery>>,
    },
    #[error(
        "refusing to sync: recorded base {base} is not an ancestor of HEAD, so \
         the saved comparison cannot identify the child edits. Keep this branch; \
         review its history before changing the stack comparison base"
    )]
    UnsafeSyncBase { base: String },
}

impl OpsError {
    pub(super) fn retained(cause: RetirementCause, detail: impl Into<String>) -> Self {
        Self::Retained {
            cause,
            detail: detail.into(),
        }
    }

    pub(super) fn message(message: impl std::fmt::Display) -> Self {
        Self::Message(message.to_string())
    }
}
