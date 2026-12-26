//! Durable intent and claims for pull-request delivery.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::work::task::TaskId;
pub use loopflow_model::delivery::{PrLandingDataError, PrLandingState};
pub use loopflow_model::id::LandingId as PrLandingId;
use loopflow_model::id::WorkspaceId;

pub const SUPERVISOR_STALE_AFTER: time::Duration = time::Duration::minutes(2);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "placement", rename_all = "snake_case")]
pub enum LandingPlacement {
    Local,
}

impl LandingPlacement {
    pub fn storage_str(&self) -> &'static str {
        match self {
            Self::Local => "local",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LandingSupervisor {
    pub placement: LandingPlacement,
    pub process_id: u32,
    pub heartbeat_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepairWait {
    pub on: String,
    pub since: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrLanding {
    pub id: PrLandingId,
    pub repo: String,
    pub pr_number: u32,
    pub worktree: PathBuf,
    pub branch: String,
    pub task_id: Option<TaskId>,
    pub workspace_id: Option<WorkspaceId>,
    pub requested_head_sha: String,
    pub observed_head_sha: String,
    pub merge_commit: Option<String>,
    pub state: PrLandingState,
    pub generation: u64,
    pub supervisor: Option<LandingSupervisor>,
    pub repair_wait: Option<RepairWait>,
    pub blocked_reason: Option<String>,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
    /// The receipt lost its claim to a new landing. Its last GitHub state is unchanged.
    pub superseded_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewPrLanding {
    pub repo: String,
    pub pr_number: u32,
    pub worktree: PathBuf,
    pub branch: String,
    pub task_id: Option<TaskId>,
    pub workspace_id: Option<WorkspaceId>,
    pub requested_head_sha: String,
}

impl PrLanding {
    pub fn new(input: NewPrLanding, now: OffsetDateTime) -> Result<Self, PrLandingDataError> {
        let landing = Self {
            id: PrLandingId::new(),
            repo: input.repo,
            pr_number: input.pr_number,
            worktree: input.worktree,
            branch: input.branch,
            task_id: input.task_id,
            workspace_id: input.workspace_id,
            observed_head_sha: input.requested_head_sha.clone(),
            requested_head_sha: input.requested_head_sha,
            merge_commit: None,
            state: PrLandingState::Watching,
            generation: 1,
            supervisor: None,
            repair_wait: None,
            blocked_reason: None,
            created_at: now,
            updated_at: now,
            superseded_at: None,
        };
        landing.validate()?;
        Ok(landing)
    }

    pub fn validate(&self) -> Result<(), PrLandingDataError> {
        if self.repo.trim().is_empty()
            || self.pr_number == 0
            || self.branch.trim().is_empty()
            || self.requested_head_sha.trim().is_empty()
            || self.observed_head_sha.trim().is_empty()
            || self.generation == 0
        {
            return Err(PrLandingDataError::InvalidInvariant(
                "landing requires repository, PR, branch, heads, and generation".to_string(),
            ));
        }
        if self.state == PrLandingState::Merged && self.merge_commit.is_none() {
            return Err(PrLandingDataError::InvalidInvariant(
                "merged landing requires a merge commit".to_string(),
            ));
        }
        if self.state == PrLandingState::Blocked && self.blocked_reason.is_none() {
            return Err(PrLandingDataError::InvalidInvariant(
                "blocked landing requires a reason".to_string(),
            ));
        }
        if self.state != PrLandingState::Blocked && self.blocked_reason.is_some() {
            return Err(PrLandingDataError::InvalidInvariant(
                "only a blocked landing carries a reason".to_string(),
            ));
        }
        if let Some(wait) = &self.repair_wait {
            if self.state != PrLandingState::Watching || wait.on.trim().is_empty() {
                return Err(PrLandingDataError::InvalidInvariant(
                    "repair waits require a watching landing and a blocker".into(),
                ));
            }
        }
        if let Some(supervisor) = &self.supervisor {
            if supervisor.process_id == 0 {
                return Err(PrLandingDataError::InvalidInvariant(
                    "landing supervisor must name its process".to_string(),
                ));
            }
        }
        Ok(())
    }
}
