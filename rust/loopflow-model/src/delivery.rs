use std::str::FromStr;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PrPhase {
    Working,
    Publishing,
    Open,
    Merged,
    Abandoned,
}

/// How a published PR holds up completion. Only a live publication can wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionHold {
    Opening,
    Open(Option<u32>),
    Closed(Option<u32>),
}

impl CompletionHold {
    pub fn wait(self, label: &str) -> Option<String> {
        Some(match self {
            Self::Opening => {
                format!("{label} will complete when its pull request opens and merges")
            }
            Self::Open(Some(number)) => format!("{label} will complete when PR #{number} merges"),
            Self::Open(None) => format!("{label} will complete when its pull request merges"),
            Self::Closed(_) => return None,
        })
    }

    pub fn refusal(self) -> String {
        let describe = |number, reason: &str| match number {
            Some(number) => format!("PR #{number} {reason}"),
            None => format!("The pull request {reason}"),
        };
        match self {
            Self::Opening => {
                "The pull request has not opened; merge it once it does, or abandon the Task".into()
            }
            Self::Closed(number) => describe(
                number,
                "was closed without merging; publish again or abandon the Task",
            ),
            Self::Open(number) => describe(number, "has not merged; merge it or abandon the Task"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum QueuedCompletionStatus {
    Waiting,
    Failed,
}

/// A standing request on this Machine, independent of the Run's status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QueuedCompletion {
    pub status: QueuedCompletionStatus,
    pub word: String,
    pub sentence: String,
}

impl QueuedCompletion {
    /// A current PR hold takes precedence over an earlier settlement error.
    pub fn of(label: &str, hold: Option<CompletionHold>, error: Option<&str>) -> Self {
        use QueuedCompletionStatus::{Failed, Waiting};
        let (status, word, sentence) = match (hold, error) {
            (Some(hold), _) => match hold.wait(label) {
                Some(wait) => (Waiting, "Completes on merge", wait),
                None => (Failed, "Completion failed", hold.refusal()),
            },
            (None, Some(reason)) => (
                Failed,
                "Completion failed",
                format!("{label} could not complete: {reason}. Retry: lf work complete {label}"),
            ),
            (None, None) => (
                Waiting,
                "Ready to complete",
                format!("{label} is ready to complete; run lf work complete {label}"),
            ),
        };
        Self {
            status,
            word: word.into(),
            sentence,
        }
    }
}

impl PrPhase {
    pub fn completion_hold(self, number: Option<u32>) -> Option<CompletionHold> {
        match self {
            Self::Working | Self::Merged => None,
            Self::Publishing => Some(CompletionHold::Opening),
            Self::Open => Some(CompletionHold::Open(number)),
            Self::Abandoned => Some(CompletionHold::Closed(number)),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::Publishing => "publishing",
            Self::Open => "open",
            Self::Merged => "merged",
            Self::Abandoned => "abandoned",
        }
    }

    pub fn is_active(self) -> bool {
        matches!(self, Self::Working | Self::Publishing | Self::Open)
    }

    pub fn is_settled(self) -> bool {
        matches!(self, Self::Merged | Self::Abandoned)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PrLandingDataError {
    #[error("invalid PR landing: {0}")]
    InvalidInvariant(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PrLandingState {
    Watching,
    Repairing,
    Merged,
    Closed,
    Blocked,
}

impl PrLandingState {
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Merged | Self::Closed)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Watching => "watching",
            Self::Repairing => "repairing",
            Self::Merged => "merged",
            Self::Closed => "closed",
            Self::Blocked => "blocked",
        }
    }
}

impl FromStr for PrLandingState {
    type Err = PrLandingDataError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "watching" => Ok(Self::Watching),
            "repairing" => Ok(Self::Repairing),
            "merged" => Ok(Self::Merged),
            "closed" => Ok(Self::Closed),
            "blocked" => Ok(Self::Blocked),
            _ => Err(PrLandingDataError::InvalidInvariant(format!(
                "invalid stored landing state: {value}"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use QueuedCompletionStatus::{Failed, Waiting};

    #[test]
    fn queued_completion_follows_the_current_pr_before_an_old_error() {
        for (hold, status, word, sentence) in [
            (
                CompletionHold::Opening,
                Waiting,
                "Completes on merge",
                "LOO-12 will complete when its pull request opens and merges",
            ),
            (
                CompletionHold::Open(Some(1979)),
                Waiting,
                "Completes on merge",
                "LOO-12 will complete when PR #1979 merges",
            ),
            (
                CompletionHold::Closed(Some(1979)),
                Failed,
                "Completion failed",
                "PR #1979 was closed without merging; publish again or abandon the Task",
            ),
        ] {
            let queued = QueuedCompletion::of("LOO-12", Some(hold), Some("old error"));
            assert_eq!(
                (
                    queued.status,
                    queued.word.as_str(),
                    queued.sentence.as_str()
                ),
                (status, word, sentence)
            );
        }
    }

    #[test]
    fn queued_completion_distinguishes_ready_from_failed_settlement() {
        let ready = QueuedCompletion::of("WORK-1", None, None);
        assert_eq!(ready.status, Waiting);
        assert_eq!(ready.word, "Ready to complete");
        assert_eq!(
            ready.sentence,
            "WORK-1 is ready to complete; run lf work complete WORK-1"
        );
        let failed = QueuedCompletion::of("WORK-1", None, Some("blocked"));
        assert_eq!(failed.status, Failed);
        assert_eq!(failed.word, "Completion failed");
        assert_eq!(
            failed.sentence,
            "WORK-1 could not complete: blocked. Retry: lf work complete WORK-1"
        );
    }
}
