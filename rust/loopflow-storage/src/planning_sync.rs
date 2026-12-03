//! Tracker actions shown by the CLI and Desktop.

use serde::{Deserialize, Serialize};

use crate::sqlite::tracker_actions::{ActionKind, ActionPhase};

/// A pending field edit and its provider baseline, independent of connection state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlanningChange {
    pub id: String,
    pub value: loopflow_model::plan::WorkValue,
    pub base: Option<PlanningBaseline>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlanningBaseline {
    pub revision: Option<String>,
    /// None retains an explicitly null membership claim; no baseline means omission.
    pub value: Option<loopflow_model::plan::WorkValue>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TaskDeletion {
    pub id: String,
    pub base_revision: Option<String>,
}

/// An owner's open tracker actions read with its repository, before observing
/// whether that repository still names a tracker.
#[derive(Debug, Clone)]
pub struct TrackerActions {
    pub repo: String,
    pub actions: Vec<TrackerActionStatus>,
}

impl TrackerActions {
    /// With no tracker configured, nothing queued will be sent, so only what
    /// was sent and recent retirements stay.
    pub fn status(self, connected: bool) -> TrackerSync {
        TrackerSync {
            actions: self
                .actions
                .into_iter()
                .filter(|action| connected || action.phase != ActionPhase::Queued)
                .collect(),
        }
    }
}

/// A Task's or Project's open actions and recent retirements.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TrackerSync {
    pub actions: Vec<TrackerActionStatus>,
}

/// The hub's tracker configuration and queue, read without contacting the tracker.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TrackerReading {
    #[serde(deserialize_with = "Option::deserialize")]
    pub tracker: Option<TrackerKind>,
    pub actions: Vec<TrackerActionStatus>,
    pub needs_sign_in: bool,
}

/// One tracker action as a person reads it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TrackerActionStatus {
    pub id: String,
    /// Send order across the repository; none for Git, which keeps no queue.
    pub seq: Option<i64>,
    pub owner_kind: ActionOwnerKind,
    pub owner_id: String,
    pub kind: ActionKind,
    /// What changes, as a person names it: `title`, `complete`, `comment`.
    pub change: String,
    /// The field or comment the change addresses.
    pub subject: Option<String>,
    /// An open action or a recently retired send.
    pub phase: ActionPhase,
    pub tracker: TrackerKind,
    /// Why the last request did not confirm it or why the send retired.
    pub error: Option<String>,
    /// The value saved here.
    pub local_value: serde_json::Value,
    /// A retired send is shown for 24 hours after this time.
    #[serde(deserialize_with = "Option::deserialize")]
    pub retired_at: Option<i64>,
}

/// What a tracker action addresses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ActionOwnerKind {
    Task,
    Project,
    Wave,
}

impl ActionOwnerKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Task => "task",
            Self::Project => "project",
            Self::Wave => "wave",
        }
    }
}

/// The tracker a queued planning change goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum TrackerKind {
    Linear,
    Asana,
}

impl TrackerKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Linear => "linear",
            Self::Asana => "asana",
        }
    }

    /// How a person names it: `Linear`, `Asana`.
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Linear => "Linear",
            Self::Asana => "Asana",
        }
    }

    pub fn parse(value: &str) -> crate::StoreResult<Self> {
        match value {
            "linear" => Ok(Self::Linear),
            "asana" => Ok(Self::Asana),
            other => Err(crate::StoreError::InvalidData(format!(
                "unknown tracker {other}"
            ))),
        }
    }
}

pub const RETIREMENT_NOTICE_SECONDS: i64 = 24 * 60 * 60;

impl TrackerActionStatus {
    pub fn visible_at(&self, now: i64) -> bool {
        self.phase != ActionPhase::Retired
            || self
                .retired_at
                .is_some_and(|at| at > now.saturating_sub(RETIREMENT_NOTICE_SECONDS))
    }

    /// Present the action with the reason when it waits or retires.
    pub fn line(&self) -> String {
        let mut line = format!("{} · {}", self.change, self.phase.as_str());
        if self.phase == ActionPhase::Sent {
            line.push_str(&format!(
                ", waiting for {} to confirm",
                self.tracker.as_str()
            ));
        }
        if let Some(error) = &self.error {
            line.push_str(&format!(" · {error}"));
        }
        line
    }
}

impl TrackerSync {
    pub fn lines(&self) -> Vec<String> {
        self.actions.iter().map(TrackerActionStatus::line).collect()
    }
}
