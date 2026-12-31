//! Shared reads served by the client API server. When a read has an `lf`
//! command, [`Read::argv`] names it and [`Read::read`] returns what it prints.
//! [`Read::subscribe`] opens the local store watches. The server composes
//! those watches with peer streams for `lf machine <read> --subscribe`.
//!
//! A read the command scopes by its working directory names that directory
//! instead: `--cwd <directory>` in its argv, and an explicit path in the server,
//! where concurrent subscriptions cannot change the working directory.
//!
//! Reads only read: they change no Work and leave no journal trace. The app's
//! writes are [`super::write::Write`]s.

use crate::server::catalog::{self, Runs};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::machine::machines;
use super::memory;
use crate::server::HostedSessions;
use loopflow_execution::engine::steer::SteerDeliveryContext;
use loopflow_execution::engine::{Error, ErrorCode};
use loopflow_execution::machine::client::{Connection, Response};
use loopflow_execution::ops::workspace::files;
use loopflow_execution::ops::{machine_state, workspace};
use loopflow_execution::read_stream::{ReadingClock, Subscription, Transport};
use loopflow_execution::session::SessionFilter;
use loopflow_execution::transport::registry::Registry;
use loopflow_model::contract::{
    CheckpointOutcome, FleetState, MachineState, SessionContinuity, SessionLiveTail,
    SessionTurnDiff, SessionTurnFile, TurnSide, WorkExecutionStatus,
};
use loopflow_model::durable::{Machine, MachineId, RepositoryId};
use loopflow_model::id::{LfSessionId, RunStepId, SteerId, WorkId, WorkspaceId};

fn review_argv(work: &WorkId, machine: Option<&MachineId>, detail: &[&str]) -> Vec<String> {
    let mut argv = optional("--machine", machine);
    argv.extend(words(&["work", "review", work.as_str()]));
    argv.extend(words(detail));
    argv.push("--json".into());
    argv
}

fn words(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| word.to_string()).collect()
}

/// `[flag, value]`, or nothing without a value.
fn optional(flag: &str, value: Option<impl ToString>) -> Vec<String> {
    value
        .map(|value| vec![flag.to_owned(), value.to_string()])
        .unwrap_or_default()
}

/// `command` as `lf` spells it for `destination`: the flags
/// `Destination::from_cli` reads back.
pub(crate) fn destination_argv(
    destination: &loopflow_execution::config::files::Destination,
    command: &[&str],
) -> Vec<String> {
    let repository = destination.repository();
    let wave = destination.wave();
    let flag = if destination.is_shared() {
        "--shared"
    } else if repository.is_none() {
        "--global"
    } else {
        "--local"
    };
    let mut argv = match repository {
        Some(repository) => at(repository, command),
        None => words(command),
    };
    if let Some(wave) = wave {
        argv.splice(0..0, ["--work".to_owned(), wave.to_owned()]);
    }
    argv.push(flag.to_owned());
    argv
}

/// `command` as `lf --cwd <directory> …` runs it.
fn at(directory: &Path, command: &[&str]) -> Vec<String> {
    let mut argv = vec!["--cwd".to_owned(), directory.display().to_string()];
    argv.extend(words(command));
    argv
}

/// A read an app serves inside its own process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
/// On the wire each read is a resource-named `kind` (`task.get`).
#[serde(tag = "kind", deny_unknown_fields)]
// Exhaustive on purpose: the equivalence test matches every variant.
pub enum Read {
    /// Models discovered by the Machine that runs the Session.
    #[serde(rename = "harness.catalog")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_model::contract::HarnessCatalog>()))]
    HarnessCatalog {
        #[serde(deserialize_with = "Option::deserialize")]
        work_id: Option<WorkId>,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
        refresh: bool,
    },
    /// A bounded page of a Session's conversation. Only the live tail subscribes.
    #[serde(rename = "session.transcript")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_model::contract::SessionTranscriptPage>()))]
    SessionTranscript {
        session_id: LfSessionId,
        /// The Session's Work: route to the Machine running that Work.
        #[serde(deserialize_with = "Option::deserialize")]
        work_id: Option<WorkId>,
        #[serde(deserialize_with = "Option::deserialize")]
        before: Option<String>,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
    },
    /// Continue reading a text field cut in a transcript page.
    #[serde(rename = "session.transcript.chunk")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_model::contract::TranscriptItemChunk>()))]
    SessionTranscriptChunk {
        session_id: LfSessionId,
        /// The Session's Work: route to the Machine running that Work.
        #[serde(deserialize_with = "Option::deserialize")]
        work_id: Option<WorkId>,
        more: String,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
    },
    /// Checkout changes observed between the Session's turn boundaries.
    #[serde(rename = "session.turn_diffs")]
    #[schemars(extend("x-result" = generator.subschema_for::<Vec<SessionTurnDiff>>()))]
    SessionTurnDiffs {
        session_id: LfSessionId,
        #[serde(deserialize_with = "Option::deserialize")]
        work_id: Option<WorkId>,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
    },
    /// Source files changed between one turn's two retained checkout captures.
    #[serde(rename = "session.turn_changes")]
    #[schemars(extend("x-result" = generator.subschema_for::<Vec<SessionTurnFile>>()))]
    SessionTurnChanges {
        session_id: LfSessionId,
        #[serde(deserialize_with = "Option::deserialize")]
        work_id: Option<WorkId>,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
        before_oid: String,
        after_oid: String,
    },
    /// The patch between one turn's two retained checkout captures.
    #[serde(rename = "session.turn_patch")]
    #[schemars(extend("x-result" = generator.subschema_for::<files::WorkspaceDiffSnapshot>()))]
    SessionTurnPatch {
        session_id: LfSessionId,
        #[serde(deserialize_with = "Option::deserialize")]
        work_id: Option<WorkId>,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
        before_oid: String,
        after_oid: String,
        /// Null reads the whole turn.
        #[serde(deserialize_with = "Option::deserialize")]
        path: Option<String>,
    },
    /// One file from either side of a retained turn.
    #[serde(rename = "session.turn_file")]
    #[schemars(extend("x-result" = generator.subschema_for::<files::WorkspaceFileSnapshot>()))]
    SessionTurnFile {
        session_id: LfSessionId,
        #[serde(deserialize_with = "Option::deserialize")]
        work_id: Option<WorkId>,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
        before_oid: String,
        after_oid: String,
        side: TurnSide,
        path: String,
        #[serde(deserialize_with = "Option::deserialize")]
        max_bytes: Option<usize>,
    },
    /// Live scratch pages, landed Work and follow-ups under this Work.
    #[serde(rename = "work.review")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_model::contract::WorkReview>()))]
    WorkReview {
        work_id: WorkId,
        #[serde(deserialize_with = "Option::deserialize")]
        landed_limit: Option<u32>,
        #[serde(deserialize_with = "Option::deserialize")]
        landed_after: Option<WorkId>,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
    },
    /// Read a Review page retained on this Machine.
    #[serde(rename = "work.review.page")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_model::contract::RetainedReviewPage>()))]
    WorkReviewPage {
        work_id: WorkId,
        path: String,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
    },
    /// Read a landed PR summary, consulting GitHub only for a missing body.
    #[serde(rename = "work.review.pr")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_model::contract::LandedPr>()))]
    WorkReviewPr {
        work_id: WorkId,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
    },
    /// Open descendants and destinations before completing or abandoning Work.
    #[serde(rename = "work.completion")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_model::contract::CompletionPreview>()))]
    WorkCompletion {
        work_ids: Vec<WorkId>,
        ending: loopflow_model::contract::WorkEnding,
    },
    /// Recent verification receipts recorded on the Work's Machine.
    #[serde(rename = "work.proof")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_model::contract::WorkProof>()))]
    WorkProof {
        work_id: WorkId,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
    },
    /// The held draft's metadata and last reading handoff. Never draft text.
    #[serde(rename = "session.continuity")]
    #[schemars(extend("x-result" = generator.subschema_for::<SessionContinuity>()))]
    SessionContinuity {
        session_id: LfSessionId,
        #[serde(deserialize_with = "Option::deserialize")]
        work_id: Option<WorkId>,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
    },
    /// New screen rows from a held interactive Session.
    #[serde(rename = "session.live_tail")]
    #[schemars(extend("x-result" = generator.subschema_for::<SessionLiveTail>()))]
    SessionLiveTail {
        session_id: LfSessionId,
        #[serde(deserialize_with = "Option::deserialize")]
        work_id: Option<WorkId>,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
    },
    /// One Session's status, owner, current provider thread, live viewers and usage.
    #[serde(rename = "session.show")]
    #[schemars(extend("x-result" = generator.subschema_for::<Option<loopflow_model::contract::Session>>()))]
    SessionShow {
        session_id: LfSessionId,
        #[serde(deserialize_with = "Option::deserialize")]
        work_id: Option<WorkId>,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
    },
    /// A saved steer and its delivery. Null when the answering Machine never saved it.
    #[serde(rename = "steer.get")]
    #[schemars(extend("x-result" = generator.subschema_for::<Option<loopflow_model::contract::Steer>>()))]
    SteerGet {
        steer_id: SteerId,
        /// The Work whose Machine holds the delivery.
        #[serde(deserialize_with = "Option::deserialize")]
        work_id: Option<WorkId>,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
    },
    /// Read the exact checkpoint on its origin Machine without answering it.
    #[serde(rename = "checkpoint.get")]
    #[schemars(extend("x-result" = generator.subschema_for::<CheckpointOutcome>()))]
    CheckpointGet {
        run_step_id: RunStepId,
        generation: u64,
        /// The Work the checkpoint belongs to; null reads without a Work check.
        #[serde(deserialize_with = "Option::deserialize")]
        work_id: Option<WorkId>,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
    },
    /// Look up a creation without starting or retrying it. Null confirms absence.
    #[serde(rename = "creation.get")]
    #[schemars(extend("x-result" = generator.subschema_for::<Option<loopflow_storage::sqlite::creation::CreationReceipt>>()))]
    CreationGet {
        creation_id: String,
        /// Look up this Work's current route only if no origin is known.
        #[serde(deserialize_with = "Option::deserialize")]
        work_id: Option<WorkId>,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
    },
    /// `lf work show <work_id> --json`: saved planning and local spend.
    #[serde(rename = "work.show")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_model::contract::WorkDetail>()))]
    WorkShow { work_id: WorkId },

    /// Scoped saved planning tree, including ended Work on request.
    #[serde(rename = "work.ls")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_model::contract::WorkList>()))]
    WorkList {
        #[serde(deserialize_with = "Option::deserialize")]
        root: Option<WorkId>,
        #[serde(deserialize_with = "Option::deserialize")]
        depth: Option<u32>,
        include_ended: bool,
    },
    /// `lf work link ls`: tracker links on this Work and its ancestors.
    #[serde(rename = "work.link.ls")]
    #[schemars(extend("x-result" = generator.subschema_for::<Vec<loopflow_storage::sqlite::work_tree::WorkLink>>()))]
    WorkLinkList { work_id: WorkId },
    /// This Machine's Works, Workspaces and Sessions.
    #[serde(rename = "machine.state")]
    #[schemars(extend("x-result" = generator.subschema_for::<MachineState>()))]
    MachineStateGet {
        #[serde(deserialize_with = "Option::deserialize")]
        status: Option<Vec<WorkExecutionStatus>>,
    },
    /// Execution across registered Machines, optionally filtered by Work status.
    #[serde(rename = "machines.state")]
    #[schemars(extend("x-result" = generator.subschema_for::<FleetState>()))]
    MachinesState {
        #[serde(deserialize_with = "Option::deserialize")]
        status: Option<Vec<WorkExecutionStatus>>,
    },
    /// `lf worktree ls --json`: live managed Workspaces on this Machine.
    #[serde(rename = "workspace.ls")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_model::contract::WorkspaceList>()))]
    WorkspaceList {
        /// Only this Work's Workspaces.
        #[serde(deserialize_with = "Option::deserialize")]
        work_id: Option<WorkId>,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
    },
    /// Changed paths and commits in a Workspace.
    #[serde(rename = "workspace.changes")]
    #[schemars(extend("x-result" = generator.subschema_for::<files::WorkspaceChangesSnapshot>()))]
    WorkspaceChanges {
        workspace_id: WorkspaceId,
        base: String,
        #[serde(deserialize_with = "Option::deserialize")]
        head: Option<String>,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
    },
    /// A Workspace patch, optionally comparing a draft or two commits.
    #[serde(rename = "workspace.diff")]
    #[schemars(extend("x-result" = generator.subschema_for::<files::WorkspaceDiffSnapshot>()))]
    WorkspaceDiff {
        workspace_id: WorkspaceId,
        #[serde(deserialize_with = "Option::deserialize")]
        path: Option<String>,
        base: String,
        #[serde(deserialize_with = "Option::deserialize")]
        draft: Option<String>,
        #[serde(deserialize_with = "Option::deserialize")]
        head: Option<String>,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
    },
    /// One file of a Workspace, or its version at a commit.
    #[serde(rename = "workspace.file.read")]
    #[schemars(extend("x-result" = generator.subschema_for::<files::WorkspaceFileSnapshot>()))]
    WorkspaceFile {
        workspace_id: WorkspaceId,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
        path: String,
        #[serde(deserialize_with = "Option::deserialize")]
        at: Option<String>,
        /// Return metadata only when the file exceeds this many bytes.
        #[serde(deserialize_with = "Option::deserialize")]
        max_bytes: Option<usize>,
    },
    /// One page of a Workspace directory's immediate entries.
    #[serde(rename = "workspace.files.ls")]
    #[schemars(extend("x-result" = generator.subschema_for::<files::WorkspaceDirectory>()))]
    WorkspaceFiles {
        workspace_id: WorkspaceId,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
        path: String,
        #[serde(deserialize_with = "Option::deserialize")]
        cursor: Option<String>,
        show_ignored: bool,
    },
    /// Matching paths across a Workspace.
    #[serde(rename = "workspace.files.find")]
    #[schemars(extend("x-result" = generator.subschema_for::<files::WorkspaceFileInventory>()))]
    WorkspaceFind {
        workspace_id: WorkspaceId,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
        #[serde(deserialize_with = "Option::deserialize")]
        query: Option<String>,
        #[serde(deserialize_with = "Option::deserialize")]
        limit: Option<usize>,
    },
    /// Search a Workspace for literal text.
    #[serde(rename = "workspace.files.grep")]
    #[schemars(extend("x-result" = generator.subschema_for::<files::WorkspaceGrepResults>()))]
    WorkspaceGrep {
        workspace_id: WorkspaceId,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
        query: String,
        whole_word: bool,
    },
    /// Find declarations of a name in a Workspace.
    #[serde(rename = "workspace.files.symbols")]
    #[schemars(extend("x-result" = generator.subschema_for::<files::WorkspaceSymbols>()))]
    WorkspaceSymbols {
        workspace_id: WorkspaceId,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
        name: String,
        #[serde(deserialize_with = "Option::deserialize")]
        path: Option<String>,
    },
    /// Subscribe to changes in a Workspace. A new revision invalidates the file tree.
    #[serde(rename = "workspace.files.watch")]
    #[schemars(extend("x-result" = generator.subschema_for::<files::WorkspaceFilesRevision>()))]
    WorkspaceFilesWatch {
        workspace_id: WorkspaceId,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
    },
    /// `lf run show <run_id> --json`: one Run and every step it took or stopped at.
    #[serde(rename = "run.show")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_model::contract::Run>()))]
    RunShow {
        run_id: loopflow_model::id::RunId,
        #[serde(deserialize_with = "Option::deserialize")]
        work_id: Option<WorkId>,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
    },
    /// `lf run ls [--work <work>]`: recent Runs, newest first, of one Work or
    /// of every Work the Machine records.
    #[serde(rename = "run.ls")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_model::contract::RunList>()))]
    RunList {
        #[serde(deserialize_with = "Option::deserialize")]
        work_id: Option<WorkId>,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
        current: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        after: Option<loopflow_model::id::RunId>,
        limit: u32,
    },
    /// `lf session ls [--work <work>]`: one page of unfinished Sessions, or
    /// with `finished` what Sessions did since `since` (null reads 7 days).
    #[serde(rename = "session.ls")]
    #[schemars(extend("x-result" = (crate::server::schema::either::<loopflow_execution::ops::session::SessionPage, crate::lf::commands::activity::WorkActivitySnapshot>(generator))))]
    SessionInventory {
        #[serde(deserialize_with = "Option::deserialize")]
        work_id: Option<WorkId>,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
        headless: bool,
        finished: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        since: Option<String>,
        /// The previous page's `next`; finished history has no pages.
        #[serde(deserialize_with = "Option::deserialize")]
        after: Option<String>,
        limit: u32,
    },
    /// `lf config catalog --json`: every typed setting and its policies.
    #[serde(rename = "config.catalog")]
    #[schemars(extend("x-result" = generator.subschema_for::<Vec<loopflow_execution::config::catalog::Definition>>()))]
    ConfigCatalog {},
    /// Effective settings and editable declarations for Global, a checkout or a Wave.
    #[serde(rename = "config.scope")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_execution::engine::config::Scope>()))]
    ConfigScope {
        target: loopflow_execution::engine::config::ScopeTarget,
        #[serde(deserialize_with = "Option::deserialize")]
        directory: Option<PathBuf>,
        #[serde(deserialize_with = "Option::deserialize")]
        work_id: Option<WorkId>,
    },
    /// `lf config get <key> <destination flags> --json`: one file's declaration.
    #[serde(rename = "config.get")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_execution::engine::config::Declaration>()))]
    ConfigGet {
        destination: loopflow_execution::config::files::Destination,
        key: String,
    },
    /// `lf config show [--skill|--flow [--step]] --json` in `directory`.
    #[serde(rename = "config.show")]
    #[schemars(extend("x-result" = generator.subschema_for::<Vec<loopflow_execution::engine::config::Inspection>>()))]
    ConfigShow {
        directory: PathBuf,
        #[serde(deserialize_with = "Option::deserialize")]
        skill: Option<String>,
        #[serde(deserialize_with = "Option::deserialize")]
        flow: Option<String>,
        #[serde(deserialize_with = "Option::deserialize")]
        step: Option<String>,
    },
    /// `lf skill show <name> --json` in `directory`.
    #[serde(rename = "skill.show")]
    #[schemars(extend("x-result" = generator.subschema_for::<crate::lf::navigation::Definition>()))]
    SkillShow { directory: PathBuf, name: String },
    /// `lf flow ls --json` in `directory`.
    #[serde(rename = "flow.ls")]
    #[schemars(extend("x-result" = generator.subschema_for::<Vec<loopflow_execution::graph::compiled::GraphCatalogEntry>>()))]
    FlowList { directory: PathBuf },
    /// `lf flow show <name> --json` in `directory`.
    #[serde(rename = "flow.show")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_execution::graph::compiled::GraphCatalogEntry>()))]
    FlowShow { directory: PathBuf, name: String },
    /// `lf memory budget [--work <work>] --json`: size targets and use.
    #[serde(rename = "memory.budget")]
    #[schemars(extend("x-result" = generator.subschema_for::<super::context::ContextReport>()))]
    MemoryBudget {
        directory: PathBuf,
        #[serde(deserialize_with = "Option::deserialize")]
        work_id: Option<WorkId>,
    },
    /// `lf server status`: this Machine's server and its clients.
    #[serde(rename = "server.status")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_execution::machine::client::Status>()))]
    ServerStatus {},
    /// Machine-local repository membership and folder discovery errors.
    #[serde(rename = "repositories.get", alias = "portfolio.get")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_execution::repository::selection::Repositories>()))]
    RepositoriesGet {},
    /// Repository usage over 24 hours, 7 days and 30 days, with Machine coverage.
    #[serde(rename = "usage.repositories")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_model::contract::RepositoryUsageSeries>()))]
    UsageRepositories {
        as_of: loopflow_model::contract::UnixSeconds,
    },
    /// Synced per-Skill usage and Work spend, over a half-open UTC date range.
    #[serde(rename = "usage.report")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_model::contract::UsageReport>()))]
    UsageReport {
        #[serde(deserialize_with = "Option::deserialize")]
        work_id: Option<WorkId>,
        from: String,
        before: String,
    },
    /// `lf config explain <key> <destination flags> --json`: every source's
    /// candidate and the value a launch there resolves.
    #[serde(rename = "config.explain")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_model::contract::ConfigExplain>()))]
    ConfigExplain {
        destination: loopflow_execution::config::files::Destination,
        key: String,
    },
    /// `lf machine list`: your registered Machines.
    #[serde(rename = "machine.ls")]
    #[schemars(extend("x-result" = generator.subschema_for::<Vec<crate::lf::commands::machine::MachineListing>>()))]
    MachineList {},
    /// `lf --cwd <directory> repo tracker`: where the repository's
    /// planning is exchanged. Its subscription exchanges it while it runs.
    #[serde(rename = "repo.tracker")]
    #[schemars(extend("x-result" = generator.subschema_for::<super::tracker::TrackerStatus>()))]
    RepoTracker { directory: PathBuf },
    /// `lf memory list`: active or historical notes on this Work and its ancestors.
    #[serde(rename = "memory.ls")]
    #[schemars(extend("x-result" = generator.subschema_for::<memory::MemoryReading>()))]
    MemoryList {
        repository: RepositoryId,
        work_id: WorkId,
        local: bool,
        retired: bool,
    },
    /// `lf --cwd <directory> open <url> --link`: what a Work address opens.
    #[serde(rename = "work.link.resolve")]
    #[schemars(extend("x-result" = generator.subschema_for::<Vec<crate::lf::commands::open::WorkLink>>()))]
    WorkLinkResolve { directory: PathBuf, url: String },
    /// `lf repo path <id>`: a repository plan's
    /// checkout on this Machine.
    #[serde(rename = "repo.path")]
    #[schemars(extend("x-result" = generator.subschema_for::<String>()))]
    RepoPath { id: RepositoryId },
    /// `lf machine doctor`: the ledger's self-audit.
    #[serde(rename = "machine.doctor")]
    #[schemars(extend("x-result" = generator.subschema_for::<crate::lf::commands::doctor::DoctorReport>()))]
    MachineDoctor {},
    /// File access for a new held agent on this Machine. Null off macOS.
    #[serde(rename = "machine.file_access")]
    #[schemars(extend("x-result" = generator.subschema_for::<Option<loopflow_model::contract::FileAccess>>()))]
    MachineFileAccess {},
    /// `lf repo ci --since <since> [--wave <wave>] [--repo <repo>]`:
    /// how failed CI was detected, repaired and landed on this Machine.
    #[serde(rename = "repo.ci")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_execution::ops::ci::CiReportDto>()))]
    RepoCi {
        since: String,
        #[serde(deserialize_with = "Option::deserialize")]
        wave: Option<String>,
        #[serde(deserialize_with = "Option::deserialize")]
        repo: Option<String>,
    },
    /// `lf --cwd <directory> list [<path>…] --json`: the commands, skills,
    /// graphs and Waves under `path`.
    #[serde(rename = "skill.ls")]
    #[schemars(extend("x-result" = generator.subschema_for::<Vec<loopflow_execution::skills::listing::Entry>>()))]
    SkillList {
        directory: PathBuf,
        path: Vec<String>,
    },
}

/// The `work_id` and `machine` a read is routed by, borrowed as `$read` is.
macro_rules! address_of {
    ($read:expr) => {
        match $read {
            Read::HarnessCatalog {
                work_id, machine, ..
            }
            | Read::CreationGet {
                work_id, machine, ..
            }
            | Read::SessionTranscript {
                work_id, machine, ..
            }
            | Read::SessionTranscriptChunk {
                work_id, machine, ..
            }
            | Read::SessionTurnDiffs {
                work_id, machine, ..
            }
            | Read::SessionTurnChanges {
                work_id, machine, ..
            }
            | Read::SessionTurnPatch {
                work_id, machine, ..
            }
            | Read::SessionTurnFile {
                work_id, machine, ..
            }
            | Read::SessionContinuity {
                work_id, machine, ..
            }
            | Read::SessionLiveTail {
                work_id, machine, ..
            }
            | Read::SessionShow {
                work_id, machine, ..
            }
            | Read::SteerGet {
                work_id, machine, ..
            }
            | Read::RunShow {
                work_id, machine, ..
            }
            | Read::WorkspaceList { work_id, machine }
            | Read::RunList {
                work_id, machine, ..
            }
            | Read::SessionInventory {
                work_id, machine, ..
            } => (work_id.as_ref(), Some(machine)),
            Read::WorkProof { work_id, machine } => (Some::<&WorkId>(work_id), Some(machine)),
            Read::WorkReview { machine, .. }
            | Read::WorkReviewPage { machine, .. }
            | Read::WorkReviewPr { machine, .. }
            | Read::CheckpointGet { machine, .. }
            | Read::WorkspaceDiff { machine, .. }
            | Read::WorkspaceChanges { machine, .. }
            | Read::WorkspaceFile { machine, .. }
            | Read::WorkspaceFiles { machine, .. }
            | Read::WorkspaceFind { machine, .. }
            | Read::WorkspaceGrep { machine, .. }
            | Read::WorkspaceSymbols { machine, .. }
            | Read::WorkspaceFilesWatch { machine, .. } => (None, Some(machine)),
            _ => (None, None),
        }
    };
}

impl Read {
    pub(crate) fn reading_clock(&self) -> ReadingClock {
        match self {
            Self::MachineStateGet { .. } => ReadingClock::Machine,
            Self::MachinesState { .. } => ReadingClock::Fleet,
            _ => ReadingClock::Default,
        }
    }

    /// The equivalent CLI read where one exists, including `--json`.
    pub fn argv(&self) -> Option<Vec<String>> {
        Some(match self {
            Self::HarnessCatalog { .. }
            | Self::MachineStateGet { .. }
            | Self::SteerGet { .. }
            | Self::RepositoriesGet {}
            | Self::UsageRepositories { .. }
            | Self::UsageReport { .. }
            | Self::SessionContinuity { .. }
            | Self::SessionTurnDiffs { .. }
            | Self::SessionTurnChanges { .. }
            | Self::SessionTurnPatch { .. }
            | Self::SessionTurnFile { .. }
            | Self::WorkCompletion { .. }
            | Self::WorkProof { .. }
            | Self::WorkLinkList { .. }
            | Self::SkillList { .. }
            | Self::SessionLiveTail { .. }
            | Self::SessionShow { .. }
            | Self::CheckpointGet { .. } => return None,

            Self::SessionTranscript {
                session_id: id,
                work_id: task,
                before,
                ..
            } => {
                let mut argv = optional("--work", task.as_ref());
                argv.extend(words(&["session", "transcript", id.as_str(), "--json"]));
                argv.extend(optional("--before", before.as_ref()));
                argv
            }
            Self::SessionTranscriptChunk {
                session_id: id,
                work_id: task,
                more,
                ..
            } => {
                let mut argv = optional("--work", task.as_ref());
                argv.extend(words(&[
                    "session",
                    "transcript",
                    id.as_str(),
                    "--json",
                    "--more",
                    more,
                ]));
                argv
            }
            Self::CreationGet {
                creation_id,
                work_id: task,
                machine,
            } => {
                let mut argv = words(&["server", "receipt", creation_id]);
                argv.extend(optional("--task", task.as_ref()));
                argv.extend(optional("--origin-machine", machine.as_ref()));
                argv.push("--json".into());
                argv
            }
            Self::WorkReviewPage {
                work_id,
                machine,
                path,
            } => review_argv(work_id, machine.as_ref(), &["--page", path]),
            Self::WorkReviewPr { work_id, machine } => {
                review_argv(work_id, machine.as_ref(), &["--pr"])
            }
            Self::WorkReview {
                work_id,
                landed_limit,
                landed_after,
                machine,
            } => {
                let mut argv = review_argv(work_id, machine.as_ref(), &[]);
                argv.extend(optional("--limit", landed_limit.as_ref()));
                argv.extend(optional("--after", landed_after.as_ref()));
                argv
            }
            Self::WorkShow { work_id } => words(&["work", "show", work_id.as_str(), "--json"]),
            Self::WorkList { .. } | Self::RunList { .. } | Self::SessionInventory { .. } => {
                return None
            }
            // No command streams it; this is the read each revision repeats.
            Self::MachinesState { status }
                if status.as_deref() == Some(&[WorkExecutionStatus::Waiting]) =>
            {
                words(&["ready", "--json"])
            }
            Self::MachinesState { status: None } => words(&["machine", "state", "--json"]),
            Self::MachinesState { .. } => return None,
            Self::WorkspaceList {
                work_id: None,
                machine: None,
            } => words(&["worktree", "ls", "--json"]),
            Self::WorkspaceList { .. }
            | Self::WorkspaceDiff { .. }
            | Self::WorkspaceChanges { .. }
            | Self::WorkspaceFile { .. }
            | Self::WorkspaceFiles { .. }
            | Self::WorkspaceFind { .. }
            | Self::WorkspaceGrep { .. }
            | Self::WorkspaceSymbols { .. }
            | Self::WorkspaceFilesWatch { .. } => return None,
            Self::RunShow { run_id, .. } => words(&["run", "show", run_id.as_str(), "--json"]),
            Self::ConfigCatalog {} => words(&["config", "catalog", "--json"]),
            Self::ConfigScope { .. } => return None,
            Self::ConfigGet { destination, key } => {
                destination_argv(destination, &["config", "get", key, "--json"])
            }
            Self::ConfigExplain { destination, key } => {
                destination_argv(destination, &["config", "explain", key, "--json"])
            }

            Self::MachineList {} => words(&["machine", "ls", "--json"]),

            Self::RepoTracker { directory } => at(directory, &["repo", "tracker", "--json"]),
            Self::MemoryList {
                work_id,
                local,
                retired,
                ..
            } => {
                let mut argv = words(&["--work", work_id.as_str(), "memory", "ls", "--json"]);
                if *local {
                    argv.push("--local".into());
                }
                if *retired {
                    argv.push("--retired".into());
                }
                argv
            }
            Self::WorkLinkResolve { directory, url } => {
                at(directory, &["open", url, "--link", "--json"])
            }
            Self::RepoPath { id } => words(&["repo", "path", &id.to_string()]),

            Self::MachineFileAccess {} => return None,
            Self::MachineDoctor {} => words(&["machine", "doctor", "--json"]),
            Self::RepoCi { since, wave, repo } => {
                let mut argv = words(&["repo", "ci", "--since", since]);
                if let Some(wave) = wave {
                    argv.extend(words(&["--wave", wave]));
                }
                if let Some(repo) = repo {
                    argv.extend(words(&["--repo", repo]));
                }
                argv.push("--json".into());
                argv
            }
            Self::ConfigShow {
                directory,
                skill,
                flow,
                step,
            } => {
                let mut argv = at(directory, &["config", "show", "--json"]);
                argv.extend(optional("--skill", skill.as_ref()));
                argv.extend(optional("--graph", flow.as_ref()));
                argv.extend(optional("--step", step.as_ref()));
                argv
            }
            Self::SkillShow { directory, name } => {
                at(directory, &["skill", "show", name, "--json"])
            }
            Self::FlowList { directory } => at(directory, &["flow", "ls", "--json"]),
            Self::FlowShow { directory, name } => at(directory, &["flow", "show", name, "--json"]),
            Self::MemoryBudget { directory, work_id } => {
                let mut argv = at(directory, &["memory", "budget", "--json"]);
                argv.extend(optional("--work", work_id.as_ref().map(|id| id.as_str())));
                argv
            }
            Self::ServerStatus {} => words(&["server", "status"]),
        })
    }

    /// What `lf <argv>` prints, as a JSON value, read on the caller's thread.
    /// A Task another Machine runs is read by that Machine's server.
    pub fn read(self) -> anyhow::Result<serde_json::Value> {
        if let Self::MachinesState { status } = &self {
            return crate::server::machines::read_offline(status.as_deref());
        }
        Ok(self.read_with_source()?.1)
    }

    /// Keep a follow-up Workspace read on the Machine that answered the Work lookup.
    pub(super) fn read_with_source(self) -> anyhow::Result<(Option<MachineId>, serde_json::Value)> {
        let mut source = None;
        let value = self.read_with(None, &|| false, |machine, repository, read| {
            source = Some(machine.id.clone());
            Connection::open_peer(machine, None)?.query_in(repository, read, None)
        })?;
        Ok((source, value))
    }

    pub(crate) fn read_with(
        mut self,
        hosted: Option<&HostedSessions>,
        cancelled: &dyn Fn() -> bool,
        query: impl FnOnce(&Machine, Option<RepositoryId>, &Read) -> anyhow::Result<Response>,
    ) -> anyhow::Result<serde_json::Value> {
        if let Some(id) = self.take_machine() {
            if let Some(peer) = super::work_route::explicit_peer(&id)? {
                return Ok(query(&peer, None, &self)?.result);
            }
            return self.read_here_until(hosted, cancelled);
        }
        if let Self::CreationGet { creation_id, .. } = &self {
            if let Some(store) = loopflow_execution::store::read_existing_registry()? {
                if let Some(receipt) = store.sqlite.creation_receipt(creation_id)? {
                    return value(&receipt);
                }
                if let Some(dispatch) = store.sqlite.creation_dispatch(creation_id)? {
                    let origin = &dispatch.destination;
                    // Query the receipt on the origin itself, not its view of
                    // the current Work owner. The Work may no longer be there.
                    let result = || {
                        let peer = super::work_route::owner_machine(origin)?;
                        Ok(query(&peer, None, &self)?.result)
                    };
                    return result().map_err(|error| {
                        super::work_route::creation_outcome_unknown(origin, &error).into()
                    });
                }
            }
        }
        if let Some(route) = self.peer_route()? {
            let machine = super::work_route::owner_machine(&route.machine_id)?;
            let mut result = query(&machine, Some(route.repository_id.clone()), &self)?.result;
            self.localize_peer_reading(&mut result, &machine, &route)?;
            return Ok(result);
        }
        self.read_here_until(hosted, cancelled)
    }

    /// What `machine` answered for this read, as this Machine names it: the
    /// Task by this Machine's repository checkout, the owner by this
    /// Machine's label for it, and Sessions opened with this Machine's
    /// `lf open`. The owner's checkout path stays: it is where the files are.
    /// `reading` may be a selected one; keys it lacks stay absent.
    pub(crate) fn localize_peer_reading(
        &self,
        reading: &mut serde_json::Value,
        machine: &Machine,
        route: &loopflow_execution::durable::TaskExecutionRoute,
    ) -> anyhow::Result<()> {
        match self {
            Self::SessionInventory { .. } => {
                super::ssh::localize_remote_sessions(reading, machine, route)?;
            }
            Self::CreationGet { .. } => {
                // A Reset's receipt carries the Session as the direct answer did.
                let reset = reading["kind"] == "session.new";
                if let Some(session) = reading.get_mut("result").filter(|r| reset && r.is_object())
                {
                    super::ssh::localize_remote_session(session, machine, Some(route))?;
                }
            }

            _ => {}
        }
        Ok(())
    }

    /// The Machine to send this read to as it stands, taken off it. `None`
    /// leaves the read to follow its Work, or to run here.
    pub(crate) fn take_machine(&mut self) -> Option<MachineId> {
        let runs = catalog::of(self).runs;
        let (work, machine) = address_of!(self);
        if runs == Runs::OnWork && work.is_some() {
            return None;
        }
        machine?.take()
    }

    /// The `machine` this read names.
    pub(crate) fn pinned_machine(&self) -> Option<&MachineId> {
        address_of!(self).1.and_then(Option::as_ref)
    }

    /// The Work this read follows to the Machine that runs it.
    pub(crate) fn routing_work(&self) -> Option<&WorkId> {
        address_of!(self).0
    }

    /// The Workspace this read names, which the hosting Machine resolves.
    pub(crate) fn workspace_id(&self) -> Option<&WorkspaceId> {
        match self {
            Self::WorkspaceDiff { workspace_id, .. }
            | Self::WorkspaceChanges { workspace_id, .. }
            | Self::WorkspaceFile { workspace_id, .. }
            | Self::WorkspaceFiles { workspace_id, .. }
            | Self::WorkspaceFind { workspace_id, .. }
            | Self::WorkspaceGrep { workspace_id, .. }
            | Self::WorkspaceSymbols { workspace_id, .. }
            | Self::WorkspaceFilesWatch { workspace_id, .. } => Some(workspace_id),
            _ => None,
        }
    }

    pub(crate) fn peer_route(
        &self,
    ) -> anyhow::Result<Option<loopflow_execution::durable::TaskExecutionRoute>> {
        let (work, machine) = address_of!(self);
        let machine = machine.and_then(Option::as_ref);
        work.map_or(Ok(None), |work| super::work_route::route_to(work, machine))
    }

    /// `read` on this Machine, never sent on: what a request another Machine
    /// sent runs. A command that prints bare text (`config repo --path`) is a
    /// string.
    pub(crate) fn read_here_until(
        &self,
        hosted: Option<&HostedSessions>,
        cancelled: &dyn Fn() -> bool,
    ) -> anyhow::Result<serde_json::Value> {
        match self {
            Self::HarnessCatalog { refresh, .. } => {
                value(&*loopflow_execution::observe::harness_catalog(*refresh))
            }

            Self::SteerGet {
                steer_id: steer, ..
            } => {
                let store = loopflow_execution::store::read_existing_registry()?
                    .ok_or_else(|| anyhow::anyhow!("no Loopflow store exists on this Machine"))?;
                let _snapshot = store.sqlite.read_snapshot()?;
                let steering =
                    hosted.map_or(SteerDeliveryContext::Offline, HostedSessions::steering);
                value(&steering.steer(&store.sqlite, steer)?)
            }
            Self::SessionTranscript {
                session_id: id,
                before,
                ..
            } => value(&super::session_transcript::page(
                id.as_str(),
                before.as_deref(),
            )?),
            Self::SessionTranscriptChunk {
                session_id: id,
                more,
                ..
            } => value(&super::session_transcript::chunk(id.as_str(), more)?),
            Self::SessionTurnDiffs {
                session_id: session,
                ..
            }
            | Self::SessionTurnChanges {
                session_id: session,
                ..
            }
            | Self::SessionTurnPatch {
                session_id: session,
                ..
            }
            | Self::SessionTurnFile {
                session_id: session,
                ..
            } => {
                use loopflow_execution::{git::turn_snapshots, store::read_existing_registry};
                let missing = || {
                    not_found(
                        format!("Session {session} was not found"),
                        serde_json::json!({"id": session}),
                    )
                };
                let store = read_existing_registry()?.ok_or_else(missing)?;
                let _snapshot = store.sqlite.read_snapshot()?;
                let record = store
                    .sqlite
                    .session(session.as_str())?
                    .ok_or_else(missing)?;
                let (Self::SessionTurnChanges {
                    before_oid,
                    after_oid,
                    ..
                }
                | Self::SessionTurnPatch {
                    before_oid,
                    after_oid,
                    ..
                }
                | Self::SessionTurnFile {
                    before_oid,
                    after_oid,
                    ..
                }) = self
                else {
                    return value(&turn_snapshots::session_turn_diffs(&store.sqlite, &record)?);
                };
                let unretained = || {
                    not_found(
                        "This turn's checkout snapshots are not kept on this Machine",
                        serde_json::json!({
                            "session_id": session,
                            "before_oid": before_oid,
                            "after_oid": after_oid,
                        }),
                    )
                };
                let pair =
                    turn_snapshots::retained_pair(&store.sqlite, &record, before_oid, after_oid)?
                        .ok_or_else(unretained)?;
                if let Self::SessionTurnPatch { path, .. } = self {
                    value(&files::WorkspaceDiffSnapshot::from_patch_bytes(
                        before_oid.clone(),
                        after_oid.clone(),
                        path.clone(),
                        &pair.patch(path.as_deref())?,
                    ))
                } else if let Self::SessionTurnFile {
                    side,
                    path,
                    max_bytes,
                    ..
                } = self
                {
                    let commit = match side {
                        TurnSide::Before => before_oid,
                        TurnSide::After => after_oid,
                    };
                    value(&files::read_committed(
                        pair.repo(),
                        commit,
                        path,
                        *max_bytes,
                    )?)
                } else {
                    value(&pair.files()?)
                }
            }
            Self::WorkReview {
                work_id,
                landed_limit,
                landed_after,
                ..
            } => value(&super::work::review(
                None,
                work_id.as_str(),
                *landed_limit,
                landed_after.as_ref(),
            )?),
            Self::WorkReviewPage { work_id, path, .. } => {
                value(&super::work::review_page(None, work_id.as_str(), path)?)
            }
            Self::WorkReviewPr { work_id, .. } => {
                value(&super::work::review_pr(None, work_id.as_str())?)
            }
            Self::WorkCompletion { work_ids, ending } => value(
                &loopflow_execution::ops::work::completion_preview(work_ids, *ending)?,
            ),
            Self::WorkProof { work_id: work, .. } => {
                use loopflow_execution::{store, transcript::proof};
                let missing = || {
                    not_found(
                        format!("Work {work} was not found"),
                        serde_json::json!({"id": work}),
                    )
                };
                let store = store::read_existing_registry()?.ok_or_else(missing)?;
                let _snapshot = store.sqlite.read_snapshot()?;
                let work = store
                    .sqlite
                    .resolve_task_id(work.as_str(), None)?
                    .ok_or_else(missing)?;
                value(&proof::work_proof(&store.sqlite, &work)?)
            }
            Self::WorkLinkList { work_id } => value(&super::work::work_links(work_id)?),
            Self::SessionContinuity {
                session_id: session,
                ..
            } => {
                let hosted = hosted
                    .ok_or_else(|| invalid("Session continuity requires the Machine server"))?;
                value(&hosted.continuity.read(session)?)
            }
            Self::SessionLiveTail {
                session_id: session,
                ..
            } => {
                let hosted = hosted
                    .ok_or_else(|| invalid("Session live tail requires the Machine server"))?;
                value(&hosted.read_live_tail(session)?)
            }
            Self::SessionShow {
                session_id: session,
                ..
            } => {
                let store = loopflow_execution::store::read_existing_registry()?
                    .ok_or_else(|| anyhow::anyhow!("no Loopflow store exists on this Machine"))?;
                let _snapshot = store.sqlite.read_snapshot()?;
                value(&loopflow_execution::ops::session::session_get(
                    &store.sqlite,
                    session.as_str(),
                    hosted.and_then(HostedSessions::terminals),
                )?)
            }
            Self::CreationGet { creation_id, .. } => {
                value(&loopflow_execution::engine::creation::lookup(creation_id)?)
            }
            Self::CheckpointGet {
                run_step_id,
                generation,
                work_id: work,
                ..
            } => {
                use loopflow_storage::{sqlite::runs::CheckpointReading, StoreError};
                let outcome = match loopflow_execution::store::read_existing_registry()? {
                    Some(store) => {
                        match store
                            .sqlite
                            .checkpoint(run_step_id, Some(*generation), work.as_ref())
                        {
                            Ok(CheckpointReading::Waiting { .. }) => CheckpointOutcome::Waiting,
                            Ok(CheckpointReading::Answered(answer)) => {
                                CheckpointOutcome::Answered { answer }
                            }
                            Err(StoreError::Stale(_)) => CheckpointOutcome::Stale,
                            Err(StoreError::NotFound) => CheckpointOutcome::NotFound,
                            Err(error) => return Err(error.into()),
                        }
                    }
                    None => CheckpointOutcome::NotFound,
                };
                value(&outcome)
            }
            Self::WorkShow { work_id } => value(&super::work::detail(None, work_id.as_str())?),
            Self::WorkList {
                root,
                depth,
                include_ended,
            } => value(&loopflow_execution::ops::work::tree(
                root.as_ref(),
                *depth,
                *include_ended,
            )?),
            Self::MachineStateGet { status } => {
                let mut state = machine_state::machine()?;
                if let Some(status) = status {
                    state.filter(status);
                }
                value(&state)
            }
            Self::MachinesState { .. } => {
                Err(invalid("An all-Machines read needs a local client").into())
            }
            Self::WorkspaceList { work_id, .. } => value(&workspace::list(work_id.as_ref())?),
            Self::WorkspaceChanges {
                workspace_id,
                base,
                head,
                ..
            } => value(&files::changes(
                &workspace::live(workspace_id)?,
                base,
                head.as_deref(),
            )?),
            Self::WorkspaceDiff {
                workspace_id,
                path,
                base,
                head,
                draft,
                ..
            } => value(&files::diff(
                &workspace::live(workspace_id)?,
                path.as_deref(),
                base,
                head.as_deref(),
                draft.as_deref(),
            )?),
            Self::WorkspaceFile {
                workspace_id,
                path,
                at,
                max_bytes,
                ..
            } => value(&files::read(
                &workspace::live(workspace_id)?,
                path,
                at.as_deref(),
                *max_bytes,
            )?),
            Self::WorkspaceFind {
                workspace_id,
                query,
                limit,
                ..
            } => value(&files::find(
                &workspace::live(workspace_id)?.path,
                query.as_deref(),
                *limit,
            )?),
            Self::WorkspaceGrep {
                workspace_id,
                query,
                whole_word,
                ..
            } => value(&files::grep(
                &workspace::live(workspace_id)?.path,
                query,
                *whole_word,
                cancelled,
            )?),
            Self::WorkspaceSymbols {
                workspace_id,
                name,
                path,
                ..
            } => value(&files::symbols(
                &workspace::live(workspace_id)?.path,
                name,
                path.as_deref(),
                cancelled,
            )?),
            Self::WorkspaceFiles {
                workspace_id,
                path,
                cursor,
                show_ignored,
                ..
            } => value(&files::list(
                &workspace::live(workspace_id)?.path,
                path,
                cursor.as_deref(),
                *show_ignored,
            )?),
            Self::WorkspaceFilesWatch { .. } => {
                Err(invalid("workspace.files.watch requires a subscription").into())
            }
            Self::RunShow { run_id, .. } => value(&loopflow_execution::ops::run::status(run_id)?),
            Self::RunList {
                work_id,
                current,
                after,
                limit,
                ..
            } => value(&loopflow_execution::ops::run::list(
                None,
                work_id.as_ref().map(WorkId::as_str),
                after.as_ref(),
                page_limit(*limit)?,
                *current,
            )?),
            Self::SessionInventory {
                work_id,
                headless,
                finished: true,
                since,
                after,
                limit,
                ..
            } => {
                if after.is_some() || *headless {
                    return Err(invalid("Finished history takes no `after` or `headless`").into());
                }
                value(&super::activity::finished(
                    since.as_deref(),
                    *limit as usize,
                    work_id.as_ref(),
                )?)
            }
            Self::SessionInventory { .. } => {
                value(&super::session::read_once(&self.inventory_filter()?)?)
            }

            Self::ConfigScope {
                directory,
                work_id,
                target,
            } => value(&loopflow_execution::engine::config::scope(
                directory.as_deref(),
                None,
                work_id.as_ref().map(WorkId::as_str),
                target,
            )?),
            Self::ConfigCatalog {} => value(&loopflow_execution::engine::config::catalog()),
            Self::ConfigShow {
                directory,
                skill,
                flow,
                step,
            } => value(&loopflow_execution::engine::config::settings(
                directory,
                None,
                skill.as_deref(),
                flow.as_deref(),
                step.as_deref(),
            )?),
            Self::SkillShow { directory, name } => value(&crate::lf::navigation::show_skill(
                &loopflow_execution::repo::working_directory_in(directory)?,
                name,
            )?),
            Self::FlowList { directory } => {
                value(&loopflow_execution::graph::compiled::graph_catalog(
                    &loopflow_execution::repo::working_directory_in(directory)?,
                    crate::lf::navigation::command_delivery,
                )?)
            }
            Self::FlowShow { directory, name } => {
                value(&loopflow_execution::graph::compiled::graph_catalog_entry(
                    name,
                    &loopflow_execution::repo::working_directory_in(directory)?,
                    crate::lf::navigation::command_delivery,
                )?)
            }
            Self::MemoryBudget { directory, work_id } => value(&super::context::report(
                directory,
                work_id.as_ref().map(|id| id.as_str()),
            )?),
            Self::ServerStatus {} => value(&loopflow_execution::machine::client::status()?),
            Self::ConfigGet { destination, key } => {
                value(&loopflow_execution::engine::config::get(destination, key)?)
            }
            Self::RepositoriesGet {} => value(&loopflow_execution::repository::selection::read_in(
                Path::new("/"),
            )?),
            Self::UsageRepositories { as_of } => value(
                &loopflow_execution::ops::work::repository_usage_series(*as_of)?,
            ),
            Self::UsageReport {
                work_id,
                from,
                before,
            } => {
                let format = time::format_description::parse_borrowed::<2>("[year]-[month]-[day]")
                    .expect("valid date format");
                let day = |s: &str| {
                    time::Date::parse(s, &format)
                        .map_err(|_| invalid("Usage dates must be UTC days in YYYY-MM-DD format"))
                };
                let (from, before) = (day(from)?, day(before)?);
                if from >= before {
                    return Err(invalid("Usage start day must precede the end day").into());
                }
                value(&loopflow_execution::ops::work::usage_report(
                    work_id.as_ref(),
                    from,
                    before,
                )?)
            }
            Self::ConfigExplain { destination, key } => value(
                &loopflow_execution::engine::config::explain(destination, key)?,
            ),

            Self::MachineList {} => value(&block_on(machines())??),

            Self::RepoTracker { directory } => value(&super::tracker::read_status(directory)?),
            Self::MemoryList {
                repository,
                work_id,
                local,
                retired,
            } => value(&memory::read_by_id(repository, work_id, *local, *retired)?),
            Self::WorkLinkResolve { directory, url } => {
                value(&super::open::url_links(directory, url)?)
            }
            // The command prints the path alone.
            Self::RepoPath { id } => {
                let checkout = super::work_route::repository_path(id)?;
                let repo =
                    loopflow_execution::repository::containing(&checkout)?.ok_or_else(|| {
                        not_found(
                            format!("repository plan {id} has no local checkout"),
                            serde_json::json!({ "repo_id": id }),
                        )
                    })?;
                Ok(repo.to_string().into())
            }

            Self::MachineFileAccess {} => value(&loopflow_execution::file_access::read()),
            Self::MachineDoctor {} => value(&super::doctor::report()?),
            Self::RepoCi { since, wave, repo } => value(&loopflow_execution::engine::repo::ci(
                since,
                wave.as_deref(),
                repo.as_deref(),
            )?),
            Self::SkillList { directory, path } => {
                let repo = loopflow_execution::repo::discover_repo_root(directory)
                    .map_err(|error| Error::refused(&error, ErrorCode::Invalid))?
                    .unwrap_or_else(|| directory.to_owned());
                let entries = super::list::list_children(path, &repo)
                    .map_err(|error| Error::refused(&error, ErrorCode::Unavailable))?;
                value(&entries)
            }
        }
    }

    /// The directory this read is scoped by, which a read another Machine
    /// sent names on that Machine.
    pub(crate) fn directory_mut(&mut self) -> Option<&mut PathBuf> {
        match self {
            Self::ConfigShow { directory, .. }
            | Self::SkillShow { directory, .. }
            | Self::FlowList { directory }
            | Self::FlowShow { directory, .. }
            | Self::MemoryBudget { directory, .. }
            | Self::RepoTracker { directory }
            | Self::WorkLinkResolve { directory, .. }
            | Self::SkillList { directory, .. } => Some(directory),
            Self::ConfigScope { directory, .. } => directory.as_mut(),
            Self::HarnessCatalog { .. }
            | Self::SessionTranscript { .. }
            | Self::SessionTranscriptChunk { .. }
            | Self::SessionContinuity { .. }
            | Self::SessionTurnDiffs { .. }
            | Self::SessionTurnChanges { .. }
            | Self::SessionTurnPatch { .. }
            | Self::SessionTurnFile { .. }
            | Self::WorkReview { .. }
            | Self::WorkReviewPage { .. }
            | Self::WorkReviewPr { .. }
            | Self::WorkCompletion { .. }
            | Self::WorkProof { .. }
            | Self::WorkspaceDiff { .. }
            | Self::WorkspaceChanges { .. }
            | Self::WorkLinkList { .. }
            | Self::SessionLiveTail { .. }
            | Self::SessionShow { .. }
            | Self::SteerGet { .. }
            | Self::CreationGet { .. }
            | Self::CheckpointGet { .. }
            | Self::RunShow { .. }
            | Self::RunList { .. }
            | Self::SessionInventory { .. }
            | Self::MachineStateGet { .. }
            | Self::MachinesState { .. }
            | Self::WorkspaceList { .. }
            | Self::WorkspaceFile { .. }
            | Self::WorkspaceFiles { .. }
            | Self::WorkspaceFind { .. }
            | Self::WorkspaceGrep { .. }
            | Self::WorkspaceSymbols { .. }
            | Self::WorkspaceFilesWatch { .. }
            | Self::ConfigCatalog {}
            | Self::ConfigGet { .. }
            | Self::ConfigExplain { .. }
            | Self::RepositoriesGet {}
            | Self::UsageRepositories { .. }
            | Self::UsageReport { .. }
            | Self::WorkShow { .. }
            | Self::WorkList { .. }
            | Self::MachineList {}
            | Self::MemoryList { .. }
            | Self::RepoPath { .. }
            | Self::MachineFileAccess {}
            | Self::MachineDoctor {}
            | Self::RepoCi { .. }
            | Self::ServerStatus {} => None,
        }
    }

    /// Serve this read's subscription inside this process, as `lf <argv> --subscribe`
    /// prints it. `wake` is called from any thread when a
    /// [`Subscription::pull`] may find a reading or occurrences; dropping the subscription ends
    /// it. A read whose command takes no `--subscribe` is an error.
    pub(crate) fn subscribe(
        self,
        terminals: Option<Arc<Registry>>,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> anyhow::Result<Subscription> {
        let transport = Transport::Pull {
            wake: Box::new(wake),
            clock: self.reading_clock(),
        };
        let subscription = match self {
            Self::ConfigScope {
                directory,
                work_id,
                target,
            } => super::setting::subscribe_scope(
                directory,
                None,
                work_id.map(|id| id.to_string()),
                target,
                transport,
            ),
            Self::SessionInventory {
                finished: false, ..
            } => super::session::subscribe_list(self.inventory_filter()?, transport),
            Self::WorkList {
                root,
                depth,
                include_ended,
            } => super::work::subscribe_tree(root, depth, include_ended, transport),
            Self::WorkShow { work_id } => {
                super::work::subscribe_detail(None, work_id.to_string(), transport)
            }
            Self::SteerGet {
                steer_id: steer, ..
            } => {
                use loopflow_execution::read_stream::{self, Watch};
                read_stream::start(
                    Watch::Database,
                    steer,
                    move |store, steer| {
                        let terminals = terminals.clone();
                        async move {
                            let store = read_stream::require_store(store)?;
                            SteerDeliveryContext::Server(terminals.as_deref())
                                .steer(&store.sqlite, &steer)
                        }
                    },
                    transport,
                )
            }
            Self::SessionTranscript {
                session_id: id,
                before: None,
                ..
            } => super::session_transcript::subscribe(id.into(), transport),
            Self::SessionTranscript { .. } | Self::SessionTranscriptChunk { .. } => {
                return Err(invalid(
                    "Only the live Session transcript tail supports subscriptions",
                )
                .into());
            }
            Self::MemoryList {
                repository,
                work_id,
                local,
                retired,
            } => memory::subscribe_by_id(repository, work_id, local, retired, transport),
            Self::SessionShow {
                session_id: session,
                ..
            } => {
                use loopflow_execution::read_stream::{self, Watch};
                read_stream::start(
                    Watch::History,
                    session,
                    move |store, session| {
                        let terminals = terminals.clone();
                        async move {
                            let store = read_stream::require_store(store)?;
                            loopflow_execution::ops::session::session_get(
                                &store.sqlite,
                                session.as_str(),
                                terminals.as_deref(),
                            )
                        }
                    },
                    transport,
                )
            }
            Self::MachineStateGet { status } => {
                use loopflow_execution::read_stream::{self, Watch};
                read_stream::start(
                    Watch::Machine,
                    status,
                    |store, status| async move {
                        let mut state = machine_state::machine_state(
                            &read_stream::require_store(store)?.sqlite,
                        )?;
                        if let Some(status) = status {
                            state.filter(&status);
                        }
                        Ok(state)
                    },
                    transport,
                )
            }
            Self::RepoTracker { directory } => super::tracker::subscribe_status(
                &super::tracker::status_repository(&directory)?,
                transport,
            ),

            other => {
                let message = match other.argv() {
                    Some(argv) => format!("`lf {}` has no --subscribe", argv.join(" ")),
                    None => "This Desktop read does not support subscriptions".into(),
                };
                return Err(invalid(&message).into());
            }
        }?;
        Ok(subscription.expect("a pulled subscription returns its handle"))
    }

    /// Whether a successful subscription reading ends this read.
    pub fn ends_after(&self, body: &serde_json::Value) -> bool {
        match self {
            Self::SessionShow { .. } => body.is_null(),
            _ => false,
        }
    }

    /// The unfinished Sessions one `session.ls` page selects.
    fn inventory_filter(&self) -> anyhow::Result<SessionFilter> {
        let Self::SessionInventory {
            work_id,
            headless,
            since,
            after,
            limit,
            ..
        } = self
        else {
            unreachable!("session inventory read")
        };
        if since.is_some() {
            return Err(invalid("`since` reads finished history").into());
        }
        Ok(SessionFilter {
            work: work_id.clone(),
            headless: *headless,
            raw: true,
            limit: page_limit(*limit)? as usize,
            after: Some(after.clone().unwrap_or_default()),
            ..Default::default()
        })
    }
}

fn page_limit(limit: u32) -> anyhow::Result<u32> {
    match limit {
        1..=500 => Ok(limit),
        _ => Err(invalid("`limit` is between 1 and 500").into()),
    }
}

/// `future` run to completion on a runtime of its own, as its command does.
fn block_on<F: std::future::Future>(future: F) -> anyhow::Result<F::Output> {
    Ok(loopflow_execution::runtime::block_on(future))
}

fn invalid(message: &str) -> loopflow_execution::engine::Error {
    loopflow_execution::engine::Error::new(loopflow_execution::engine::ErrorCode::Invalid, message)
}

/// A served read's named absence; the CLI prints its message.
fn not_found(
    message: impl Into<String>,
    data: serde_json::Value,
) -> loopflow_execution::engine::Error {
    loopflow_execution::engine::Error::new(loopflow_execution::engine::ErrorCode::NotFound, message)
        .with(data)
}

fn value(value: &impl Serialize) -> anyhow::Result<serde_json::Value> {
    Ok(serde_json::to_value(value)?)
}

#[cfg(test)]
mod tests {
    use super::{Read, WorkId};

    #[test]
    fn protocol_p1_checkpoint_readback_distinguishes_exact_generation_outcomes() {
        use loopflow_execution::store::opening;
        use loopflow_model::{durable::MachineId, id::RunStepId};
        use rusqlite::params;
        use serde_json::json;

        let _lock = loopflow_execution::journal::test_env_lock();
        let _restore = crate::test_ambient::EnvGuard::clear(&["LF_HOME"]);
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("LF_HOME", home.path());
        let path = home.path().join("loopflow.db");
        let store = opening::open_ephemeral(&path).unwrap();
        let machine = store.saved_local_machine().unwrap().id;
        let repo = home.path().to_str().unwrap();
        let work = loopflow_model::id::WorkId::new();
        store
            .create_task(&loopflow_storage::work::task::NewTask {
                id: work.clone(),
                title: "Review".into(),
                description: String::new(),
                repository_id: loopflow_execution::repository::location::ensure_repository(
                    &store, repo,
                )
                .unwrap(),
                project_id: None,
                parent_task_id: None,
                due_date: None,
            })
            .unwrap();
        let step = RunStepId::new();
        let conn = rusqlite::Connection::open(path).unwrap();
        conn.execute(
            "INSERT INTO runs(run_id,task_id,is_primary,graph,step,updated_at)
             VALUES('review-run',?1,0,'{}','review',1)",
            [work.as_str()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO run_steps(id,run_id,started_at,stop_kind,stop_generation,stop_payload)
             VALUES(?1,'review-run',1,'checkpoint',2,json_object('id',?2))",
            params![
                step.as_str(),
                loopflow_model::id::LfProcessId::new().as_str()
            ],
        )
        .unwrap();
        let read = |step: &RunStepId, generation, work: &str| {
            Read::CheckpointGet {
                run_step_id: step.clone(),
                generation,
                work_id: Some(loopflow_model::id::WorkId::parse(work).unwrap()),
                machine: Some(machine.clone()),
            }
            .read_with(None, &|| false, |_, _, _| {
                panic!("a local pin must not forward")
            })
            .unwrap()
        };
        assert_eq!(read(&step, 2, work.as_str()), json!({"kind": "waiting"}));
        assert_eq!(read(&step, 1, work.as_str()), json!({"kind": "stale"}));
        assert_eq!(
            read(&step, u64::MAX, work.as_str()),
            json!({"kind": "stale"})
        );
        assert_eq!(
            read(&RunStepId::new(), 2, work.as_str()),
            json!({"kind": "not_found"})
        );
        assert_eq!(
            read(&step, 2, loopflow_model::id::WorkId::new().as_str()),
            json!({"kind": "not_found"})
        );

        let winner = MachineId::new();
        conn.execute(
            "UPDATE run_steps SET ended_at=3,answered_at=3,answered_from=?2,answered_value='continue' WHERE id=?1",
            params![step.as_str(), winner.as_str()],
        )
        .unwrap();
        let recorded = read(&step, 2, work.as_str());
        assert_eq!(recorded["kind"], "answered");
        assert_eq!(recorded["answer"]["run_step_id"], step.as_str());
        assert_eq!(recorded["answer"]["generation"], 2);
        assert_eq!(recorded["answer"]["answered_from"], winner.as_str());
        assert_eq!(read(&step, 1, work.as_str()), json!({"kind": "stale"}));
    }

    #[test]
    fn peer_lookup_does_not_require_a_gateway_checkout() {
        use loopflow_execution::store::{machines, opening};
        use loopflow_model::durable::{MachineId, RepositoryId};

        let _lock = loopflow_execution::journal::test_env_lock();
        let _restore = crate::test_ambient::EnvGuard::clear(&["LF_HOME"]);
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("LF_HOME", home.path());
        let store = opening::open_ephemeral(&home.path().join("loopflow.db")).unwrap();
        let peer = MachineId::new();
        machines::add_machine(&store, &peer, "peer-ssh", "peer").unwrap();
        let repository = RepositoryId::new();
        let work = WorkId::new();
        assert!(store.repository_path(&repository).unwrap().is_none());
        let machine = super::super::work_route::owner_machine(&peer).unwrap();
        assert_eq!(machine.id, peer);
        let error = super::super::work_route::require_peer_task(&repository, &work).unwrap_err();
        assert_eq!(
            error
                .downcast::<loopflow_execution::engine::Error>()
                .unwrap()
                .code,
            loopflow_execution::engine::ErrorCode::NotFound
        );
    }

    #[test]
    fn machine_status_json_keeps_its_shape() {
        use super::super::machine::MachineStatus;
        use serde_json::{from_value, to_value, Value};

        let fixture: Value = serde_json::from_str(include_str!(
            "../../../../../tests/fixtures/dto/machine_status.json"
        ))
        .unwrap();
        let status: Vec<MachineStatus> = from_value(fixture["status"].clone()).unwrap();
        assert_eq!(to_value(status).unwrap(), fixture["status"]);
    }

    #[test]
    fn checkout_scope_and_checked_edit_share_the_desktop_wire_shape() {
        use loopflow_execution::{config::files::edit::Applied, engine::config::Scope};
        use serde_json::{from_value, to_value, Value};
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../../../tests/fixtures/dto/configuration_scope.json"
        ))
        .unwrap();
        let check = |key: &str, value: Value| assert_eq!(value, fixture[key]);
        check(
            "read",
            to_value(from_value::<Read>(fixture["read"].clone()).unwrap()).unwrap(),
        );
        for name in ["write", "preview", "promote"] {
            check(
                name,
                to_value(
                    from_value::<crate::lf::commands::write::Write>(fixture[name].clone()).unwrap(),
                )
                .unwrap(),
            );
        }
        check(
            "scope",
            to_value(from_value::<Scope>(fixture["scope"].clone()).unwrap()).unwrap(),
        );
        let outcome = from_value::<loopflow_execution::engine::config::promotion::Outcome>(
            fixture["move_result"].clone(),
        )
        .unwrap();
        check("move_result", to_value(outcome).unwrap());
        let mut incomplete = fixture["scope"].clone();
        incomplete["files"][0]
            .as_object_mut()
            .unwrap()
            .remove("editable");
        assert!(from_value::<Scope>(incomplete).is_err());
        check(
            "receipt",
            to_value(from_value::<Applied>(fixture["receipt"].clone()).unwrap()).unwrap(),
        );
    }

    #[test]
    fn receipt_argv_preserves_the_routing_work() {
        let work = WorkId::new();
        let read: Read = serde_json::from_value(serde_json::json!({
            "kind": "creation.get", "creation_id": "reset", "work_id": work, "machine": null
        }))
        .unwrap();
        assert_eq!(read.routing_work(), Some(&work));
        assert_eq!(
            read.argv().unwrap(),
            [
                "server",
                "receipt",
                "reset",
                "--task",
                work.as_str(),
                "--json"
            ]
        );
    }

    #[test]
    fn served_session_lists_include_headless_but_never_completed() {
        let home = tempfile::tempdir().unwrap();
        let store =
            loopflow_execution::store::opening::open_ephemeral(&home.path().join("store.db"))
                .unwrap();
        for id in ["interactive", "headless", "closed", "closed-headless"] {
            store.test_session(id, &loopflow_execution::session_record::new_artifact_key());
        }
        store.conn.lock().unwrap().execute_batch(
            "UPDATE agent_sessions SET interactive=0 WHERE id IN ('headless','closed-headless');
             UPDATE agent_sessions SET completed_at=2 WHERE id IN ('closed','closed-headless');"
        ).unwrap();
        for headless in [false, true] {
            let read = Read::SessionInventory {
                work_id: None,
                machine: None,
                headless,
                finished: false,
                since: None,
                after: None,
                limit: 100,
            };
            let filter = read.inventory_filter().unwrap();
            let sessions = loopflow_execution::store::session_projection::session_summaries(
                &store, &filter, 0,
            )
            .unwrap();
            let mut ids = sessions
                .iter()
                .map(|row| row.id.as_str())
                .collect::<Vec<_>>();
            ids.sort_unstable();
            assert_eq!(
                ids,
                if headless {
                    vec!["headless", "interactive"]
                } else {
                    vec!["interactive"]
                }
            );
        }
    }

    #[test]
    fn a_read_without_a_subscription_cannot_be_subscribed() {
        let error = Read::MachineDoctor {}.subscribe(None, || {}).unwrap_err();
        assert!(error.to_string().contains("--subscribe"), "{error}");
    }

    mod peer_readings {
        use super::Read;
        use loopflow_execution::durable::{TaskExecutionRoute, TaskExecutionSource};
        use loopflow_model::durable::{Machine, MachineId, RepositoryId};
        use loopflow_model::id::WorkId;
        use serde_json::json;

        fn mini() -> Machine {
            Machine {
                label: Some("mini".into()),
                id: MachineId::new(),
                route: "mini.local".into(),
                created_at: time::OffsetDateTime::UNIX_EPOCH,
                observed_at: time::OffsetDateTime::UNIX_EPOCH,
            }
        }

        fn route_on(machine: &Machine) -> TaskExecutionRoute {
            TaskExecutionRoute {
                task_id: WorkId::new(),
                checkout: None,
                // Bound on no Machine this test can see.
                repository_id: RepositoryId::new(),
                machine_id: machine.id.clone(),
                source: TaskExecutionSource::Owner,
            }
        }

        #[test]
        fn a_reset_receipt_opens_its_session_with_this_machines_lf_open() {
            let machine = mini();
            let route = route_on(&machine);
            let mut receipt = json!({
                "kind": "session.new",
                "task_id": null,
                "result": {
                    "id": "abc123",
                    "open_argv": ["/peer/lf", "session", "resume", "abc123"],
                    "action": { "help": "Continue with: lf resume abc123" },
                },
            });
            Read::CreationGet {
                creation_id: "r1".into(),
                work_id: Some(route.task_id.clone()),
                machine: None,
            }
            .localize_peer_reading(&mut receipt, &machine, &route)
            .unwrap();
            assert_eq!(receipt["task_id"], serde_json::Value::Null);
            let argv: Vec<&str> = receipt["result"]["open_argv"]
                .as_array()
                .unwrap()
                .iter()
                .map(|arg| arg.as_str().unwrap())
                .collect();
            assert_eq!(
                argv[1..],
                [
                    "open",
                    "--work",
                    route.task_id.as_str(),
                    "--session",
                    "abc123",
                    "--here"
                ]
            );
            assert_eq!(
                receipt["result"]["action"]["help"],
                format!(
                    "Continue with: lf open --work {} --session abc123",
                    route.task_id
                )
            );
        }
    }
}
