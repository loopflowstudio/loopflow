use loopflow_model::{durable::MachineRef, id::SteerId, session::SessionDelivery};
use serde::{Deserialize, Serialize};

/// Belongs to one agent; replacement creates another capability.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SteerAdapter {
    pub session: String,
    pub agent_process_id: loopflow_model::id::AgentProcessId,
    pub capability: String,
}

/// Where a provider context callback fires, which decides whether it may move
/// the Session's selected native conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeBoundary<'a> {
    /// The provider declares the conversation it now runs (Claude/Codex
    /// `SessionStart`: startup, resume, clear, compact).
    Select { source: &'a str },
    /// Fires on every request, including subagents', so it only fills a
    /// missing selection (OpenCode transforms, Pi).
    Activate { source: &'a str },
    /// A main conversation hook follows the live thread without saving it for resume.
    Turn,
    /// A turn that also confirms the live thread has history for resume.
    SavedTurn,
}

impl<'a> NativeBoundary<'a> {
    pub fn of_hook(event: &'a str, source: Option<&'a str>) -> Self {
        match event {
            "SessionStart" => Self::Select {
                source: source.unwrap_or("startup"),
            },
            "UserPromptSubmit" => Self::SavedTurn,
            "OpenCodeMessagesTransform" | "PiContext" | "PiSteer" => {
                Self::Activate { source: event }
            }
            _ => Self::Turn,
        }
    }
}

#[test]
fn hook_selection_authority() {
    use NativeBoundary::*;
    for (event, source, expected) in [
        ("SessionStart", None, Select { source: "startup" }),
        ("SessionStart", Some("clear"), Select { source: "clear" }),
        ("UserPromptSubmit", None, SavedTurn),
        ("PostToolUse", None, Turn),
        ("PostToolUseFailure", None, Turn),
    ] {
        assert_eq!(NativeBoundary::of_hook(event, source), expected);
    }
    for event in ["OpenCodeMessagesTransform", "PiContext", "PiSteer"] {
        assert_eq!(
            NativeBoundary::of_hook(event, None),
            Activate { source: event }
        );
    }
}

/// The live launch and its activity immediately before a native turn hook.
#[derive(Debug, Clone, Copy)]
pub struct NativeTurn {
    /// Other clients can start a turn without the viewer submitting.
    pub shared: bool,
    pub was_active: bool,
}

/// What a steer addressed to a Work is saved on.
#[derive(Debug, Clone)]
pub enum SteerOwner {
    /// This Machine's checkout path of the repository.
    Repository(String),
    Wave(loopflow_model::id::WaveId),
    Task(loopflow_model::id::WorkId),
}

/// Unread direction carried by a moving Task. The Work owns the steer on
/// both Machines, even when its repository has a different checkout path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingSteer {
    pub sender_session_id: Option<loopflow_model::id::LfSessionId>,
    pub work_id: loopflow_model::id::WorkId,
    pub source: String,
    pub revision: String,
    pub author: loopflow_model::durable::Author,
    pub text: String,
    // Older receivers require "delivery" and would ignore work_id, silently
    // promoting ancestor direction to a Task steer. Fail closed there.
    #[serde(rename = "delivery_mode")]
    pub delivery: SteerDeliveryMode,
}

#[derive(Debug, Clone, Copy)]
pub struct SteerMessage<'a> {
    pub sender_session: Option<&'a loopflow_model::id::LfSessionId>,
    pub text: &'a str,
    pub delivery: SteerDeliveryMode,
    pub request: Option<&'a crate::sqlite::steer_receipts::SteerRequest>,
}

impl<'a> SteerMessage<'a> {
    pub fn unkeyed(text: &'a str, delivery: SteerDeliveryMode) -> Self {
        Self {
            text,
            delivery,
            sender_session: None,
            request: None,
        }
    }
}

#[derive(Debug)]
pub enum ScopeAddress<'a> {
    Session(&'a str),
    Wave(&'a loopflow_model::id::WaveId),
    Repository(&'a crate::address::CanonicalRepo),
}

/// When a steer reaches a running conversation: at its next hook, or only
/// once its turn has ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SteerDeliveryMode {
    Immediate,
    AfterTurn,
}

impl SteerDeliveryMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Immediate => "immediate",
            Self::AfterTurn => "after_turn",
        }
    }
}

/// What asking to retract a steer did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "outcome", rename_all = "snake_case")]
#[non_exhaustive]
pub enum SteerRetraction {
    /// No Session had claimed it; none will.
    Retracted { at: i64 },
    /// It was retracted earlier, at `at`.
    AlreadyRetracted { at: i64 },
    /// A Session already claimed or read it.
    Claimed,
}

/// The endpoints a conversation recorded.
#[derive(Debug)]
pub struct Endpoints {
    /// The interactive launch attached to the selected server conversation.
    pub agy_server: bool,
    pub endpoint: Option<std::path::PathBuf>,
    pub inbox: Option<std::path::PathBuf>,
    pub socket: Option<std::path::PathBuf>,
    pub held_terminal: Option<loopflow_model::id::TerminalId>,
}

#[derive(Debug)]
pub struct ConversationCandidate {
    pub adapter: SteerAdapter,
    pub thread: Option<String>,
    pub cwd: std::path::PathBuf,
    pub provider: Option<String>,
    pub endpoints: Endpoints,
    pub identity: Option<(u32, i64)>,
    pub attached_pid: Option<u32>,
}

/// Where code the provider loads takes a message for an idle conversation,
/// as its hook, plugin or extension names it at a boundary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Inbox {
    /// The key file Claude publishes for peers of its cross-session inbox,
    /// `sessions/<pid>.<sha256 of socket>.key` in its configuration
    /// directory; the server reads the key when it sends.
    Claude(std::path::PathBuf),
    /// The Unix socket a plugin, extension or chat launcher listens on.
    Socket(std::path::PathBuf),
}

impl std::fmt::Debug for SteerAdapter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SteerAdapter")
            .field("session", &self.session)
            .field("agent_process_id", &self.agent_process_id)
            .finish_non_exhaustive()
    }
}

/// The saved row; the wire's `Steer` is the contract's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "SteerRecord")]
pub struct Steer {
    pub id: loopflow_model::id::SteerId,
    pub sequence: i64,
    pub source: String,
    pub revision: String,
    pub author: loopflow_model::durable::Author,
    pub text: String,
}

/// A saved steer, its one owner, and whether any Session has claimed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedSteer {
    pub steer: Steer,
    /// The Session it names; `None` for a steer on Work.
    pub session: Option<String>,
    /// The Work that owns it: its Task, Wave or project, or the
    /// repository's Work. `None` for a Session steer, or a repository
    /// steer whose repository has no selected identity here.
    pub work: Option<String>,
    pub retracted_at: Option<i64>,
    /// A Session claimed or read it, so it can no longer be retracted.
    pub claimed: bool,
}

/// One steer as a Session sees it.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SessionSteerStatus {
    pub steer: Steer,
    /// When the Session read it, in Unix seconds; null while it waits.
    #[serde(deserialize_with = "Option::deserialize")]
    pub delivered_at: Option<i64>,
}

/// A bounded page of the steers that apply to a Session or that it read.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SessionSteerPage {
    pub items: Vec<SessionSteerStatus>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub next_after: Option<i64>,
    pub pending: i64,
    /// Why the pending steers are waiting, if any.
    #[serde(deserialize_with = "Option::deserialize")]
    pub waiting: Option<String>,
}

/// A Session that could read a newly saved steer, and its receipt so far.
#[derive(Debug)]
pub struct SteerRecipient {
    pub session: loopflow_model::id::LfSessionId,
    pub interactive: bool,
    pub identity: Option<(u32, i64)>,
    pub idle: bool,
    pub chat: bool,
    pub start_failure: Option<String>,
    /// The steer targets this Session directly or its live Wave or repository primary.
    pub addressed: bool,
    /// The Session is the primary conversation of the steer's Task.
    pub task_conversation: bool,
    /// For an eligible start, whether the watcher has yet to read the steer.
    pub queued_start: Option<bool>,
    pub can_wake: bool,
    pub claimed: bool,
    pub delivered: bool,
    pub finished_batch: bool,
    /// The skill this Session runs, if it was launched with one.
    pub skill: Option<String>,
    /// The Session runs a step of a Graph.
    pub graph_step: bool,
    /// The current worker step's launcher, while its provider is starting.
    pub starting_step: Option<(u32, i64)>,
    pub title: String,
}

impl SteerRecipient {
    /// The steer names this Session directly, through its Work, or as a conductor.
    pub fn named(&self) -> bool {
        self.addressed || self.task_conversation
    }
}

/// Who can read a newly saved steer.
#[derive(Debug)]
pub struct SteerRecipients {
    pub readers: Vec<SteerRecipient>,
    /// The Task a Task steer was saved to, as the steer finds it.
    pub task: Option<SteerTask>,
}

/// The Task of a saved Task steer, read with its readers.
#[derive(Debug)]
pub struct SteerTask {
    pub identifier: String,
    pub state: crate::execution::TaskState,
    /// The Graph whose next step takes the steer: the Task's Graph has not
    /// ended and no worker has read it yet.
    pub next_graph: Option<String>,
}

/// A steer the server read that names `session`, an interactive Session
/// that has not read it; `identity` is its unfinished AgentProcess, if any.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteerWake {
    pub steer: String,
    pub session: String,
    pub identity: Option<(u32, i64)>,
}

/// Where the steer has been saved so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SteerReached {
    Owner,
    Shared,
    Here,
}

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SteerDelivery {
    pub reached: SteerReached,
    #[serde(deserialize_with = "Option::deserialize")]
    pub runs_on: Option<MachineRef>,
    pub sentence: String,
    pub sessions: Vec<SessionDelivery>,
}

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SteerReceipt {
    /// The Task's identifier, when a steer was sent to a Task.
    #[serde(deserialize_with = "Option::deserialize")]
    pub identifier: Option<String>,
    pub steer_id: SteerId,
    pub delivery: SteerDelivery,
}

impl SteerDelivery {
    pub fn saved(steer: &SteerId, delivery: anyhow::Result<Self>) -> Self {
        // Saving succeeded. A failed reading cannot turn it into a refused write.
        match delivery {
            Ok(delivery) => delivery,
            Err(error) => {
                tracing::warn!(%steer, %error, "saved steer delivery unread");
                Self::owner(steer, "delivery status is unavailable", Vec::new())
            }
        }
    }

    pub fn owner(steer: &SteerId, next: &str, sessions: Vec<SessionDelivery>) -> Self {
        Self {
            reached: SteerReached::Owner,
            runs_on: None,
            sentence: format!("Saved {steer} · {next}"),
            sessions,
        }
    }
}
