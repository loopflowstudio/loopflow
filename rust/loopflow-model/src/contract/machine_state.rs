use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{
    Checkpoint, MachineReading, MachineReadingValue, QueuedCompletion, RunStatus, SessionStatus,
    UnixSeconds, Workspace,
};
use crate::durable::MachineId;
use crate::id::{LfSessionId, WorkId};
use crate::revisions::Revisions;

/// What `work.auto` answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkAutoChange {
    pub machine_id: MachineId,
    /// Auto was on before this.
    pub was_on: bool,
    pub execution: WorkExecution,
}

/// What `work.attend` answers: the Machine that was changed and what it now
/// shows. The envelope's `revisions` say what a reading must have seen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkAttendance {
    pub machine_id: MachineId,
    pub execution: WorkExecution,
}

/// Evidence about a checkout on one Machine, independent of activity on other Machines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum RegistrationStanding {
    Current,
    EarlierId,
    NotSelected,
    CheckoutMissing,
    Temporary,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RepositoryRegistration {
    pub repository_id: WorkId,
    pub path: String,
    pub standing: RegistrationStanding,
    /// Whether launch can use this registration at the time of the reading.
    pub launchable: bool,
    /// Canonical checkouts whose Git locator matches this missing registration.
    pub found_at: Vec<String>,
    pub sentence: String,
}

/// What `machines.state` answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FleetState {
    pub machines: Vec<MachineReading<MachineState>>,
    pub set_aside: SetAside,
}

impl FleetState {
    /// Filtering execution leaves the full fleet's set-aside decision intact.
    pub fn filter(&mut self, status: &[WorkExecutionStatus]) {
        for machine in &mut self.machines {
            if let MachineReadingValue::Live { value } | MachineReadingValue::Cached { value, .. } =
                &mut machine.reading
            {
                value.filter(status);
            }
        }
    }
}

/// The fleet sets aside repositories when no Machine reports a current
/// checkout or execution under them.
/// A missing Machine reading is unknown, never an empty list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum SetAside {
    /// Every Machine has a reading. Repository Work IDs, sorted.
    Known { repositories: Vec<WorkId> },
    /// The sentence lists unread Machines and groups unnamed peers.
    Unknown { sentence: String },
}

/// One Machine's execution side of the planning and execution join.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MachineState {
    pub observed_at: UnixSeconds,
    /// The `planning` revision this reading saw, from its own read snapshot.
    /// A fleet reading holds several Machines, so each carries its own.
    pub read_at: Revisions,
    pub repositories: Vec<RepositoryRegistration>,
    pub works: Vec<WorkExecution>,
    pub unbound_workspaces: Vec<Workspace>,
    pub unbound_sessions: Vec<SessionStatus>,
    pub provider_limits: Vec<ProviderLimit>,
    /// Present only when this Machine's disk has something to say; `null` is health.
    #[serde(deserialize_with = "Option::deserialize")]
    pub disk: Option<DiskNotice>,
}

impl MachineState {
    pub fn filter(&mut self, status: &[WorkExecutionStatus]) {
        self.works.retain(|work| status.contains(&work.status));
        self.unbound_workspaces.clear();
        self.unbound_sessions.clear();
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkExecution {
    pub work_id: WorkId,
    /// Attending routes checkpoints to the person on this Machine.
    pub attended: bool,
    /// Auto runs the Task through checkpoints and merges with nobody waited for.
    pub auto: bool,
    pub status: WorkExecutionStatus,
    /// A stopped Run failed or an active Workspace has a CI incident.
    pub failed: bool,
    /// Display word for the Run status, null while idle.
    #[serde(deserialize_with = "Option::deserialize")]
    pub status_word: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub completion: Option<QueuedCompletion>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub primary_run: Option<RunStatus>,
    /// The live agent running the primary Run's current step on this Machine while this Work is working.
    #[serde(deserialize_with = "Option::deserialize")]
    pub agent: Option<WorkAgent>,
    pub checkpoints: Vec<Checkpoint>,
    pub workspaces: Vec<Workspace>,
    pub sessions: Vec<SessionStatus>,
    /// The Work's saved primary conversation. It outlives a stopped
    /// terminal, so `sessions` need not list it.
    #[serde(deserialize_with = "Option::deserialize")]
    pub primary_session_id: Option<LfSessionId>,
    pub sentence: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkAgent {
    pub session_id: LfSessionId,
    pub harness: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub model: Option<String>,
    pub label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkExecutionStatus {
    Waiting,
    Working,
    Stopped,
    Idle,
}

impl WorkExecutionStatus {
    pub const fn word(self, failed: bool) -> Option<&'static str> {
        match self {
            Self::Waiting => Some("Waiting"),
            Self::Working => Some("Working"),
            Self::Stopped if failed => Some("Failed"),
            Self::Stopped => Some("Stopped"),
            Self::Idle => None,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Working => "working",
            Self::Stopped => "stopped",
            Self::Idle => "idle",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProviderLimit {
    pub provider: String,
    pub reason: String,
    pub retry_at: UnixSeconds,
    pub sentence: String,
}

/// One sentence about a Machine's free space or its disk cleaner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DiskNotice {
    pub condition: DiskCondition,
    pub sentence: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum DiskCondition {
    Warning,
    Unknown,
}
