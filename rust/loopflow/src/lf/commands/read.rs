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

use std::path::{Path, PathBuf};
use std::sync::Arc;

use clap::{Args, FromArgMatches};
use serde::{Deserialize, Serialize};

use super::activity::HistoryWindow;
use super::graph_inventory;
use super::machine::machines;
use super::memory::{self, ListArgs};
use super::usage;
use super::waves::desktop_waves;
use crate::lf::SessionListArgs;
use crate::server::HostedSessions;
use loopflow_execution::engine::steer::SteerDeliveryContext;
use loopflow_execution::engine::{Error, ErrorCode};
use loopflow_execution::machine::client::{Connection, Response};
use loopflow_execution::machine::connection::local_machine;
use loopflow_execution::machine::wire::{Secrets, Selection, Sender};
use loopflow_execution::ops::machine_state;
use loopflow_execution::ops::task::{
    task_changes, task_diff, task_file, task_files, task_find, task_grep, task_symbols,
};
use loopflow_execution::read_stream::{ReadingClock, Subscription, Transport};
use loopflow_execution::session::SessionFilter;
use loopflow_execution::transport::registry::Registry;
use loopflow_model::contract::{
    CheckpointOutcome, MachineReading, MachineState, SessionContinuity, SessionLiveTail,
    SessionTurnDiff, WorkExecutionStatus,
};
use loopflow_model::durable::{Machine, MachineId, RepositoryId};
use loopflow_model::id::{LfSessionId, RunStepId, SteerId, WorkId, WorkspaceId};

fn diff_argv(
    work: &str,
    path: &Option<String>,
    base: &str,
    head: &Option<String>,
    draft: &Option<String>,
) -> Vec<String> {
    let mut argv: Vec<String> = words(&["work", "diff", work]);
    argv.extend(path.clone());
    argv.extend(["--base".into(), base.into(), "--json".into()]);
    argv.extend(optional("--head", head.as_ref()));
    if draft.is_some() {
        argv.push("--draft".into());
    }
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
/// On the wire each read is a resource-named `kind` (`task.get`); `desktop.*`
/// reads are Desktop's own arrangement state.
#[serde(tag = "kind", deny_unknown_fields)]
// Exhaustive on purpose: the equivalence test matches every variant.
pub enum Read {
    /// Models discovered by the Machine that runs the Session.
    #[serde(rename = "harness.catalog")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_model::contract::HarnessCatalog>()))]
    HarnessCatalog {
        #[serde(deserialize_with = "Option::deserialize")]
        work_id: Option<String>,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
        refresh: bool,
    },
    /// `lf session show <id> --history`: one Session's history, as display text.
    #[serde(rename = "session.history.get")]
    #[schemars(extend("x-result" = generator.subschema_for::<String>()))]
    SessionHistoryGet { id: String },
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
        work_id: Option<String>,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
    },
    /// `lf --cwd <directory> desktop view list`: the plans a repository window shows.
    #[serde(rename = "desktop.view.list")]
    #[schemars(extend("x-result" = generator.subschema_for::<Vec<loopflow_storage::work::selection::ViewPlan>>()))]
    DesktopViewList { directory: PathBuf },
    /// `lf desktop view list --all [--expression <expression>]`: one selection
    /// across the portfolio repositories, as the phone lists open Tasks.
    #[serde(rename = "view.select")]
    #[schemars(extend("x-result" = generator.subschema_for::<Vec<loopflow_storage::work::selection::ViewPlan>>()))]
    ViewSelect { expression: Option<String> },
    /// `lf --cwd <directory> session list`, with `--headless`
    /// when `headless` Sessions are shown too: every row, or with a `limit`
    /// one page (`--page --limit <limit> [--after <after>]`). Only the whole
    /// list has a subscription.
    #[serde(rename = "session.list")]
    #[schemars(extend("x-result" = (crate::server::schema::either::<Vec<loopflow_execution::ops::session::SessionRecord>, loopflow_execution::ops::session::SessionPage>(generator))))]
    SessionList {
        directory: PathBuf,
        headless: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        after: Option<String>,
        #[serde(deserialize_with = "Option::deserialize")]
        limit: Option<u32>,
        /// Only the Sessions of this Task, as `--task <task>` filters them.
        #[serde(deserialize_with = "Option::deserialize")]
        task: Option<String>,
    },
    /// `lf plan board`: compact Task rows for a board.
    #[serde(rename = "plan.board")]
    #[schemars(extend("x-result" = generator.subschema_for::<super::screens::PlanBoard>()))]
    PlanBoard {
        directory: PathBuf,
        wave: Option<String>,
        task: Option<String>,
        all: bool,
    },
    /// `lf task detail <issue>`: one Task and its supporting detail.
    #[serde(rename = "task.detail")]
    #[schemars(extend("x-result" = generator.subschema_for::<super::screens::TaskDetail>()))]
    TaskDetail { directory: PathBuf, issue: String },
    /// `lf session show <id>`: a passive reading of one recorded Session.
    #[serde(rename = "session.card")]
    #[schemars(extend("x-result" = generator.subschema_for::<super::screens::SessionCard>()))]
    SessionCard { id: String },
    /// `lf --cwd <directory> task pane <issue>`: the Task pane.
    #[serde(rename = "task.get")]
    #[schemars(extend("x-result" = generator.subschema_for::<crate::lf::commands::waves::DesktopTaskPane>()))]
    TaskGet { directory: PathBuf, issue: String },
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
    /// `lf work sync-status --json`: delivery for the Personal and repository channels.
    #[serde(rename = "sync.status")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_model::contract::SyncStatus>()))]
    SyncStatus,
    /// `lf --cwd <directory> task status <issue> --json`: one Task's status
    /// and its planning.
    #[serde(rename = "task.status")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_execution::machine::schema::Untyped>()))]
    TaskStatus { directory: PathBuf, issue: String },
    /// `lf work diff <issue> --files --base <base> [--head <head>]`: a Task's changed files.
    #[serde(rename = "task.changes")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_execution::ops::task::TaskChangesSnapshot>()))]
    TaskChanges {
        issue: String,
        base: String,
        head: Option<String>,
    },
    /// `lf work diff <issue> [path] --base <base>`, or with `--draft` and the
    /// draft on stdin: one Task's patch.
    #[serde(rename = "task.diff")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_execution::ops::task::TaskDiffSnapshot>()))]
    TaskDiff {
        issue: String,
        path: Option<String>,
        base: String,
        draft: Option<String>,
        head: Option<String>,
    },
    /// `lf work diff <work> [path] --base <base>`, read where the Work runs.
    /// `lf work diff <work> --files --base <base> --json`: what the Work's
    /// checkout changed, without the patches.
    #[serde(rename = "work.changes")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_execution::ops::task::TaskChangesSnapshot>()))]
    WorkChanges {
        work_id: WorkId,
        base: String,
        #[serde(deserialize_with = "Option::deserialize")]
        head: Option<String>,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
    },
    #[serde(rename = "work.diff")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_execution::ops::task::TaskDiffSnapshot>()))]
    WorkDiff {
        work_id: WorkId,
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
    /// `lf work link ls`: tracker links on this Work and its ancestors.
    #[serde(rename = "work.link.ls")]
    #[schemars(extend("x-result" = generator.subschema_for::<Vec<loopflow_storage::sqlite::work_tree::WorkLink>>()))]
    WorkLinkList { work_id: WorkId },
    /// `lf task file <issue> <path> [--at <rev>]`: one file of a Task's
    /// checkout, or its version at a commit.
    #[serde(rename = "task.file")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_execution::ops::task::TaskFileSnapshot>()))]
    TaskFile {
        issue: String,
        path: String,
        #[serde(deserialize_with = "Option::deserialize")]
        at: Option<String>,
        /// Return metadata only when the file exceeds this many bytes.
        #[serde(skip_serializing_if = "Option::is_none")]
        max_bytes: Option<usize>,
    },
    /// Find declarations of a name in the Task checkout.
    #[serde(rename = "task.files.symbols")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_execution::ops::task::TaskSymbols>()))]
    TaskSymbols {
        issue: String,
        name: String,
        #[serde(deserialize_with = "Option::deserialize")]
        path: Option<String>,
    },
    /// Search the Task checkout for literal text.
    #[serde(rename = "task.files.grep")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_execution::ops::task::TaskGrepResults>()))]
    TaskGrep {
        issue: String,
        query: String,
        whole_word: bool,
    },
    /// `lf task find <issue> [query]`: matching paths across the Task checkout.
    #[serde(rename = "task.files.find")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_execution::ops::task::TaskFileInventory>()))]
    TaskFind {
        issue: String,
        #[serde(deserialize_with = "Option::deserialize")]
        query: Option<String>,
        #[serde(deserialize_with = "Option::deserialize")]
        limit: Option<usize>,
    },
    /// `lf task files <issue> <path> [--cursor <cursor>] [--show-ignored]`:
    /// one page of a Task checkout directory's immediate entries.
    #[serde(rename = "task.files")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_execution::ops::task::TaskDirectory>()))]
    TaskFiles {
        issue: String,
        path: String,
        cursor: Option<String>,
        show_ignored: bool,
    },
    /// Subscribe to changes in a Task checkout. A new revision invalidates the file tree.
    #[serde(rename = "task.files.watch")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_execution::ops::task::TaskFilesRevision>()))]
    TaskFilesWatch { issue: String },
    /// The Machine-wide Desktop Wave inventory, excluding removed areas.
    #[serde(rename = "wave.list")]
    #[schemars(extend("x-result" = generator.subschema_for::<Vec<crate::lf::commands::waves::WaveSnapshot>>()))]
    WaveList,
    /// This Machine's Works, Workspaces and Sessions.
    #[serde(rename = "machine.state")]
    #[schemars(extend("x-result" = generator.subschema_for::<MachineState>()))]
    MachineStateGet {
        #[serde(deserialize_with = "Option::deserialize")]
        status: Option<Vec<WorkExecutionStatus>>,
    },
    /// Execution across registered Machines, optionally filtered by Work status.
    #[serde(rename = "machines.state")]
    #[schemars(extend("x-result" = generator.subschema_for::<Vec<MachineReading<MachineState>>>()))]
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
    /// One file of a Workspace, or its version at a commit.
    #[serde(rename = "workspace.file.read")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_execution::ops::task::TaskFileSnapshot>()))]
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
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_execution::ops::task::TaskDirectory>()))]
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
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_execution::ops::task::TaskFileInventory>()))]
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
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_execution::ops::task::TaskGrepResults>()))]
    WorkspaceGrep {
        workspace_id: WorkspaceId,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
        query: String,
        whole_word: bool,
    },
    /// Find declarations of a name in a Workspace.
    #[serde(rename = "workspace.files.symbols")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_execution::ops::task::TaskSymbols>()))]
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
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_execution::ops::task::TaskFilesRevision>()))]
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
    /// `lf machine id`: this Machine's identity.
    #[serde(rename = "machine.self")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_model::durable::Machine>()))]
    MachineSelf,
    /// `lf desktop portfolio`: the repositories this Machine's windows show.
    #[serde(rename = "desktop.portfolio")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_execution::portfolio::Portfolio>()))]
    DesktopPortfolio,
    /// `lf config catalog --json`: every typed setting and its policies.
    #[serde(rename = "config.catalog")]
    #[schemars(extend("x-result" = generator.subschema_for::<Vec<loopflow_execution::config::catalog::Definition>>()))]
    ConfigCatalog {},
    /// `lf --cwd <directory> [--work <work>] config settings [--skill|--graph
    /// [--step]] --json`: effective settings and their sources.
    #[serde(rename = "config.settings")]
    #[schemars(extend("x-result" = generator.subschema_for::<Vec<loopflow_execution::engine::config::Inspection>>()))]
    ConfigSettings {
        directory: PathBuf,
        wave: Option<String>,
        skill: Option<String>,
        flow: Option<String>,
        step: Option<String>,
    },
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
        work_id: Option<loopflow_model::id::WorkId>,
    },
    /// `lf server status`: this Machine's server and its clients.
    #[serde(rename = "server.status")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_execution::machine::client::Status>()))]
    ServerStatus {},
    /// Synced per-Skill usage and Work spend, over a half-open UTC date range.
    #[serde(rename = "usage.report")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_model::contract::UsageReport>()))]
    UsageReport {
        #[serde(deserialize_with = "Option::deserialize")]
        work_id: Option<loopflow_model::id::WorkId>,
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
    /// `lf --cwd <directory> desktop layout query:<id>`: a Dashboard's slots.
    #[serde(rename = "desktop.layout")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_storage::work::selection::Dashboard>()))]
    DesktopLayout { directory: PathBuf, work: String },
    /// `lf --cwd <directory> desktop view show [expression]`: what a view
    /// shows; no expression is the repository's own.
    #[serde(rename = "desktop.view.get")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_storage::work::selection::ViewPlan>()))]
    DesktopViewGet {
        directory: PathBuf,
        #[serde(deserialize_with = "Option::deserialize")]
        expression: Option<String>,
    },
    /// `lf --cwd <directory> task runs <task> [--after <after>]`: one page of
    /// the Graphs that ran for a Task.
    #[serde(rename = "task.runs")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_execution::durable::GraphProcessPage>()))]
    TaskRuns {
        directory: PathBuf,
        task: String,
        after: Option<String>,
    },
    /// `lf graph show <id>`: one Graph that ran, with its steps.
    #[serde(rename = "graph.run.get")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_execution::durable::GraphProcessDetail>()))]
    GraphRunGet { id: String },
    /// `lf usage --days <days> [--wave|--project|--task …]`: the Session
    /// inputs recorded in that window, by Work.
    #[serde(rename = "session.usage")]
    #[schemars(extend("x-result" = generator.subschema_for::<Vec<loopflow_execution::session_record::SessionHistory>>()))]
    SessionUsage {
        days: u32,
        wave: Option<String>,
        project: Option<String>,
        task: Option<String>,
    },
    /// `lf usage <task> --context`: what each of that Task's Session inputs was
    /// made of.
    #[serde(rename = "task.context")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_execution::context_usage::ContextReport>()))]
    TaskContext { task: String },
    /// One Wave's saved planning and execution evidence for Desktop.
    #[serde(rename = "wave.plan")]
    #[schemars(extend("x-result" = generator.subschema_for::<Option<crate::lf::commands::waves::WaveDetailSnapshot>>()))]
    WavePlan { directory: PathBuf, wave: String },
    /// One page of a Wave's closed Tasks for the released Desktop. Only `closed` lists
    /// exist; open Tasks are `plan.list`'s.
    #[serde(rename = "task.list")]
    #[schemars(extend("x-result" = generator.subschema_for::<crate::lf::commands::waves::ClosedTaskPageSnapshot>()))]
    TaskList {
        directory: PathBuf,
        wave: String,
        after: Option<String>,
        closed: bool,
    },
    /// `lf machine list`: your registered Machines.
    #[serde(rename = "machine.ls")]
    #[schemars(extend("x-result" = generator.subschema_for::<Vec<crate::lf::commands::machine::MachineListing>>()))]
    MachineList {},
    /// Check one registered connection by its durable identity.
    #[serde(rename = "machine.status")]
    #[schemars(extend("x-result" = generator.subschema_for::<Vec<super::machine::MachineStatus>>()))]
    MachineStatus {
        machine: loopflow_model::durable::MachineId,
    },
    /// `lf session ls --finished`: what Sessions did, by Work.
    #[serde(rename = "session.history")]
    #[schemars(extend("x-result" = generator.subschema_for::<crate::lf::commands::activity::WorkActivitySnapshot>()))]
    SessionHistory(HistoryWindow),
    /// `lf --cwd <directory> plan list [wave] [--task <task>] [--all]`:
    /// Waves and Tasks. Read once, it first asks the tracker about each
    /// repository read; its subscription reads the store.
    #[serde(rename = "plan.list")]
    #[schemars(extend("x-result" = generator.subschema_for::<crate::lf::commands::waves::RoadmapSnapshot>()))]
    PlanList {
        directory: PathBuf,
        wave: Option<String>,
        task: Option<String>,
        all: bool,
    },
    /// `lf --cwd <directory> repo tracker`: where the repository's
    /// planning is exchanged. Its subscription exchanges it while it runs.
    #[serde(rename = "repo.tracker")]
    #[schemars(extend("x-result" = generator.subschema_for::<super::tracker::TrackerStatus>()))]
    RepoTracker { directory: PathBuf },
    /// `lf memory list`: active or historical notes on this Work and its ancestors.
    #[serde(rename = "memory.ls")]
    #[schemars(extend("x-result" = generator.subschema_for::<memory::MemoryReading>()))]
    MemoryList { directory: PathBuf, args: ListArgs },
    /// `lf --cwd <directory> open <url> --link`: what a Work address opens.
    #[serde(rename = "work.link.resolve")]
    #[schemars(extend("x-result" = generator.subschema_for::<Vec<crate::lf::commands::open::WorkLink>>()))]
    WorkLinkResolve { directory: PathBuf, url: String },
    /// `lf repo path <id>`: a repository plan's
    /// checkout on this Machine.
    #[serde(rename = "repo.path")]
    #[schemars(extend("x-result" = generator.subschema_for::<String>()))]
    RepoPath { id: RepositoryId },
    /// The graph a new Task in the selected Wave or repository would take up.
    #[serde(rename = "wave.graph")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_execution::ops::task::WaveGraph>()))]
    WaveGraph {
        directory: PathBuf,
        wave: Option<String>,
    },
    /// `lf machine doctor --retention`: how much Session history providers keep.
    #[serde(rename = "session.retention")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_execution::transcript::summary::RetentionSummary>()))]
    SessionRetention,
    /// `lf machine doctor`: the ledger's self-audit.
    #[serde(rename = "machine.doctor")]
    #[schemars(extend("x-result" = generator.subschema_for::<crate::lf::commands::doctor::DoctorReport>()))]
    MachineDoctor {},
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
    /// `lf task wait <issue> --until <until> --timeout 0s --json`: the Task now
    /// and whether it reached `until`. Wake, it reads on each change and
    /// ends after the reading that reached it.
    #[serde(rename = "task.wait")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_execution::engine::task::Waited>()))]
    TaskWait {
        issue: String,
        until: loopflow_execution::ops::task::TaskWaitUntil,
    },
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
            | Self::WaveList
            | Self::MachineStateGet { .. }
            | Self::WavePlan { .. }
            | Self::WaveGraph { .. }
            | Self::SteerGet { .. }
            | Self::UsageReport { .. }
            | Self::SessionContinuity { .. }
            | Self::SessionTurnDiffs { .. }
            | Self::WorkProof { .. }
            | Self::WorkLinkList { .. }
            | Self::SkillList { .. }
            | Self::SessionLiveTail { .. }
            | Self::SessionShow { .. }
            | Self::CheckpointGet { .. } => return None,
            Self::SessionHistoryGet { id } => words(&["session", "show", id, "--history"]),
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
            Self::DesktopViewList { directory } => {
                at(directory, &["desktop", "view", "list", "--json"])
            }
            Self::ViewSelect { expression } => {
                let mut argv = words(&["desktop", "view", "list", "--all", "--json"]);
                argv.extend(optional("--expression", expression.as_ref()));
                argv
            }
            Self::SessionList { directory, .. } => {
                let mut argv = at(directory, &["session", "list", "--json"]);
                argv.extend(self.session_list_flags());
                argv
            }
            Self::TaskDetail { directory, issue } => {
                at(directory, &["task", "detail", issue, "--json"])
            }
            Self::SessionCard { id } => words(&["session", "show", id, "--json"]),
            Self::PlanBoard {
                directory,
                wave,
                task,
                all,
            } => {
                let mut argv = at(directory, &["plan", "board"]);
                argv.extend(wave.clone());
                argv.extend(optional("--task", task.as_ref()));
                if *all {
                    argv.push("--all".into());
                }
                argv.push("--json".into());
                argv
            }
            Self::TaskGet { directory, issue } => at(directory, &["task", "pane", issue, "--json"]),
            Self::WorkShow { work_id } => words(&["work", "show", work_id.as_str(), "--json"]),
            Self::WorkList { .. } | Self::RunList { .. } | Self::SessionInventory { .. } => {
                return None
            }
            Self::SyncStatus => words(&["work", "sync-status", "--json"]),
            Self::TaskStatus { directory, issue } => {
                at(directory, &["task", "status", issue, "--json"])
            }
            Self::TaskChanges { issue, base, head } => {
                let mut argv = words(&["work", "diff", issue, "--files", "--base", base, "--json"]);
                argv.extend(optional("--head", head.as_ref()));
                argv
            }
            Self::WorkChanges {
                work_id,
                base,
                head,
                ..
            } => {
                let mut argv = words(&[
                    "work",
                    "diff",
                    work_id.as_str(),
                    "--files",
                    "--base",
                    base,
                    "--json",
                ]);
                argv.extend(optional("--head", head.as_ref()));
                argv
            }
            Self::TaskDiff {
                issue,
                path,
                base,
                head,
                draft,
            } => diff_argv(issue, path, base, head, draft),
            Self::WorkDiff {
                work_id,
                path,
                base,
                head,
                draft,
                ..
            } => diff_argv(work_id.as_str(), path, base, head, draft),
            Self::TaskFile {
                issue,
                path,
                at,
                max_bytes,
            } => {
                let mut argv = words(&["task", "file", issue, path, "--json"]);
                argv.extend(optional("--at", at.as_ref()));
                argv.extend(optional("--max-bytes", *max_bytes));
                argv
            }
            Self::TaskSymbols { issue, name, path } => {
                let mut argv = words(&["task", "symbols", issue, "--json"]);
                argv.extend(optional("--path", path.as_ref()));
                argv.extend(words(&["--", name]));
                argv
            }
            Self::TaskGrep {
                issue,
                query,
                whole_word,
            } => {
                let mut argv = words(&["task", "grep", issue, "--json"]);
                if *whole_word {
                    argv.push("--whole-word".into());
                }
                argv.extend(["--".into(), query.clone()]);
                argv
            }
            Self::TaskFind {
                issue,
                query,
                limit,
            } => {
                let mut argv = words(&["task", "find", issue, "--json"]);
                if let Some(limit) = limit {
                    argv.extend(["--limit".into(), limit.to_string()]);
                }
                if let Some(query) = query {
                    argv.extend(["--".into(), query.clone()]);
                }
                argv
            }
            Self::TaskFiles {
                issue,
                path,
                cursor,
                show_ignored,
            } => {
                let mut argv = words(&["task", "files", issue, path, "--json"]);
                argv.extend(optional("--cursor", cursor.as_ref()));
                if *show_ignored {
                    argv.push("--show-ignored".into());
                }
                argv
            }
            // No command streams it; this is the read each revision repeats.
            Self::TaskFilesWatch { issue } => words(&["task", "files", issue, ".", "--json"]),
            Self::MachineSelf => words(&["machine", "self", "--json"]),
            Self::MachinesState { status }
                if status.as_deref() == Some(&[WorkExecutionStatus::Ready]) =>
            {
                words(&["machine", "ready", "--json"])
            }
            Self::MachinesState { status: None } => words(&["machine", "state", "--json"]),
            Self::MachinesState { .. } => return None,
            Self::WorkspaceList {
                work_id: None,
                machine: None,
            } => words(&["worktree", "ls", "--json"]),
            Self::WorkspaceList { .. }
            | Self::WorkspaceFile { .. }
            | Self::WorkspaceFiles { .. }
            | Self::WorkspaceFind { .. }
            | Self::WorkspaceGrep { .. }
            | Self::WorkspaceSymbols { .. }
            | Self::WorkspaceFilesWatch { .. } => return None,
            Self::RunShow { run_id, .. } => words(&["run", "show", run_id.as_str(), "--json"]),
            Self::DesktopPortfolio => words(&["desktop", "portfolio", "--json"]),
            Self::ConfigCatalog {} => words(&["config", "catalog", "--json"]),
            Self::ConfigScope {
                directory,
                work_id,
                target,
            } => {
                let mut argv = Vec::new();
                if let Some(work_id) = work_id {
                    argv.extend(words(&["--work", work_id.as_str()]));
                }
                argv.extend(directory.as_ref().map_or_else(
                    || words(&["config", "scope", "--global", "--json"]),
                    |dir| at(dir, &["config", "scope", "--json"]),
                ));
                use loopflow_execution::engine::config::ScopeTarget;
                match target {
                    ScopeTarget::General => {}
                    ScopeTarget::Skill { name } => argv.extend(words(&["--skill", name])),
                    ScopeTarget::Step { graph, step } => {
                        argv.extend(words(&["--graph", graph, "--step", step]))
                    }
                }
                argv
            }
            Self::ConfigGet { destination, key } => {
                destination_argv(destination, &["config", "get", key, "--json"])
            }
            Self::ConfigExplain { destination, key } => {
                destination_argv(destination, &["config", "explain", key, "--json"])
            }
            Self::ConfigSettings {
                directory,
                wave,
                skill,
                flow: graph,
                step,
            } => {
                let mut argv = optional("--work", wave.as_ref());
                argv.extend(at(directory, &["config", "settings", "--json"]));
                argv.extend(optional("--skill", skill.as_ref()));
                argv.extend(optional("--graph", graph.as_ref()));
                argv.extend(optional("--step", step.as_ref()));
                argv
            }
            // `desktop layout` always prints JSON.
            Self::DesktopLayout { directory, work } => at(directory, &["desktop", "layout", work]),
            Self::DesktopViewGet {
                directory,
                expression,
            } => {
                let mut argv = at(directory, &["desktop", "view", "show"]);
                argv.extend(expression.clone());
                argv.push("--json".into());
                argv
            }
            Self::TaskRuns {
                directory,
                task,
                after,
            } => {
                let mut argv = at(directory, &["graph", "list", "--runs", "--for-task", task]);
                argv.extend(optional("--after", after.as_ref()));
                argv.push("--json".into());
                argv
            }
            Self::GraphRunGet { id } => words(&["graph", "show", id, "--json"]),
            Self::SessionUsage {
                days,
                wave,
                project,
                task,
            } => {
                let mut argv = words(&["usage", "--days", &days.to_string()]);
                // One Work names the scope; a Task is narrower than its Wave.
                argv.extend(optional("--work", task.as_ref().or(wave.as_ref())));
                argv.extend(optional("--project", project.as_ref()));
                argv.push("--json".into());
                argv
            }
            Self::TaskContext { task } => {
                words(&["usage", task, "--context", "--days", "0", "--json"])
            }
            Self::TaskList {
                directory,
                wave,
                after,
                ..
            } => {
                let mut argv = at(directory, &["work", "closed-tasks", wave, "--json"]);
                argv.extend(optional("--after", after.as_ref()));
                argv
            }
            Self::MachineStatus { machine } => {
                words(&["machine", "status", machine.as_str(), "--json"])
            }
            Self::MachineList {} => words(&["machine", "list", "--json"]),
            Self::SessionHistory(window) => {
                let mut argv = window.argv();
                argv.push("--json".into());
                argv
            }
            Self::PlanList {
                directory,
                wave,
                task,
                all,
            } => {
                let mut argv = at(directory, &["plan", "list"]);
                argv.extend(wave.clone());
                argv.extend(optional("--task", task.as_ref()));
                if *all {
                    argv.push("--all".into());
                }
                argv.push("--json".into());
                argv
            }
            Self::RepoTracker { directory } => at(directory, &["repo", "tracker", "--json"]),
            Self::MemoryList { directory, args } => {
                let mut argv = at(directory, &["memory", "list", "--json"]);
                argv.extend(args.target.flags());
                if args.local {
                    argv.push("--local".into());
                }
                if args.retired {
                    argv.push("--retired".into());
                }
                argv
            }
            Self::WorkLinkResolve { directory, url } => {
                at(directory, &["open", url, "--link", "--json"])
            }
            Self::RepoPath { id } => words(&["repo", "path", &id.to_string()]),
            Self::SessionRetention => words(&["machine", "doctor", "--retention", "--json"]),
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
            Self::TaskWait { issue, until } => {
                let until = match until {
                    loopflow_execution::ops::task::TaskWaitUntil::Breakpoint => "breakpoint",
                    loopflow_execution::ops::task::TaskWaitUntil::Open => "submitted",
                    loopflow_execution::ops::task::TaskWaitUntil::Terminal => "terminal",
                };
                words(&[
                    "task",
                    "wait",
                    issue,
                    "--until",
                    until,
                    "--timeout",
                    "0s",
                    "--json",
                ])
            }
        })
    }

    /// What the command reads from stdin.
    pub fn input(&self) -> Option<&str> {
        match self {
            Self::TaskDiff { draft, .. } | Self::WorkDiff { draft, .. } => draft.as_deref(),
            _ => None,
        }
    }

    /// What `lf <argv>` prints, as a JSON value, read on the caller's thread.
    /// A Task another Machine runs is read by that Machine's server.
    pub fn read(self) -> anyhow::Result<serde_json::Value> {
        if let Self::MachinesState { status } = &self {
            return crate::server::machines::read_offline(status.as_deref());
        }
        self.read_with(None, &|| false, |machine, sender, read| match sender {
            Some(sender) => Connection::open_on(machine, sender, None)?.query(read),
            None => Connection::open_peer(machine, None)?.query(read),
        })
    }

    pub(crate) fn read_with(
        mut self,
        hosted: Option<&HostedSessions>,
        cancelled: &dyn Fn() -> bool,
        query: impl FnOnce(&Machine, Option<Sender>, &Read) -> anyhow::Result<Response>,
    ) -> anyhow::Result<serde_json::Value> {
        // A status asks whichever Machine claims the Task and reads here
        // when that Machine cannot answer.
        if let Self::TaskStatus { directory, issue } = &self {
            return value(&super::waves::read_task_detail(directory, issue, true)?);
        }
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
            let (machine, sender) = self.address_peer(route.clone())?;
            let mut result = query(&machine, Some(sender), &self)?.result;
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
        let label = serde_json::Value::from(machine.label.clone());
        match self {
            Self::SessionList { .. } | Self::SessionInventory { .. } => {
                super::ssh::localize_remote_sessions(reading, machine, route)?;
            }
            Self::TaskGet { .. } | Self::TaskStatus { .. } | Self::TaskDetail { .. } => {
                // Unbound here, the owner's path is the only one there is.
                if let Ok(repo) = super::work_route::repository_path(&route.repository_id) {
                    let repo = serde_json::Value::from(repo.display().to_string());
                    for pointer in ["/task/repo", "/row/task/repo"] {
                        replace_present(reading, pointer, &repo);
                    }
                }
                replace_present(reading, "/row/reference/workspace/machine_label", &label);
                // The owner names itself by its own hostname; here it has this Machine's label.
                for pointer in ["/row/runtime/owner/machine", "/ownership/owner/machine"] {
                    if let Some(owner) = reading
                        .pointer_mut(pointer)
                        .filter(|owner| owner["id"] == machine.id.as_str())
                    {
                        owner["label"] = label.clone();
                    }
                }
                if let Some(session) = reading.pointer_mut("/current_session") {
                    super::ssh::localize_remote_session(session, machine, Some(route))?;
                }
            }
            Self::CreationGet { .. } => {
                // A Reset's receipt carries the Session as the direct answer did.
                let reset = reading["kind"] == "session.new";
                if let Some(session) = reading.get_mut("result").filter(|r| reset && r.is_object())
                {
                    super::ssh::localize_remote_session(session, machine, Some(route))?;
                }
            }
            Self::TaskFilesWatch { .. } => {
                replace_present(reading, "/machine_label", &label);
            }
            _ => {}
        }
        Ok(())
    }

    pub(crate) fn take_machine(&mut self) -> Option<MachineId> {
        match self {
            Self::HarnessCatalog { machine, .. }
            | Self::RunShow { machine, .. }
            | Self::SessionTranscript { machine, .. }
            | Self::SessionTranscriptChunk { machine, .. }
            | Self::SessionContinuity { machine, .. }
            | Self::SessionTurnDiffs { machine, .. }
            | Self::SessionLiveTail { machine, .. }
            | Self::SessionShow { machine, .. }
            | Self::SteerGet { machine, .. }
            | Self::RunList {
                work_id: None,
                machine,
                ..
            }
            | Self::SessionInventory {
                work_id: None,
                machine,
                ..
            }
            | Self::CreationGet { machine, .. }
            | Self::CheckpointGet { machine, .. }
            | Self::WorkspaceList {
                work_id: None,
                machine,
            }
            | Self::WorkspaceFile { machine, .. }
            | Self::WorkspaceFiles { machine, .. }
            | Self::WorkspaceFind { machine, .. }
            | Self::WorkspaceGrep { machine, .. }
            | Self::WorkspaceSymbols { machine, .. }
            | Self::WorkspaceFilesWatch { machine, .. } => machine.take(),
            _ => None,
        }
    }

    /// The Workspace this read names, which the hosting Machine resolves.
    pub(crate) fn workspace_id(&self) -> Option<&WorkspaceId> {
        match self {
            Self::WorkspaceFile { workspace_id, .. }
            | Self::WorkspaceFiles { workspace_id, .. }
            | Self::WorkspaceFind { workspace_id, .. }
            | Self::WorkspaceGrep { workspace_id, .. }
            | Self::WorkspaceSymbols { workspace_id, .. }
            | Self::WorkspaceFilesWatch { workspace_id, .. } => Some(workspace_id),
            _ => None,
        }
    }

    /// A `workspace.*` file read as its `task.*` twin reads it.
    fn task_read(&self) -> anyhow::Result<Read> {
        let issue =
            |id| loopflow_execution::ops::workspace::task_of(id).map(|task| task.to_string());
        Ok(match self.clone() {
            Self::WorkspaceFile {
                workspace_id,
                path,
                at,
                max_bytes,
                ..
            } => Self::TaskFile {
                issue: issue(&workspace_id)?,
                path,
                at,
                max_bytes,
            },
            Self::WorkspaceFiles {
                workspace_id,
                path,
                cursor,
                show_ignored,
                ..
            } => Self::TaskFiles {
                issue: issue(&workspace_id)?,
                path,
                cursor,
                show_ignored,
            },
            Self::WorkspaceFind {
                workspace_id,
                query,
                limit,
                ..
            } => Self::TaskFind {
                issue: issue(&workspace_id)?,
                query,
                limit,
            },
            Self::WorkspaceGrep {
                workspace_id,
                query,
                whole_word,
                ..
            } => Self::TaskGrep {
                issue: issue(&workspace_id)?,
                query,
                whole_word,
            },
            Self::WorkspaceSymbols {
                workspace_id,
                name,
                path,
                ..
            } => Self::TaskSymbols {
                issue: issue(&workspace_id)?,
                name,
                path,
            },
            _ => unreachable!("only a Workspace file read has a Task twin"),
        })
    }

    pub(crate) fn follows_task(&self) -> bool {
        matches!(
            self,
            Self::TaskGet { .. }
                | Self::TaskStatus { .. }
                | Self::TaskFilesWatch { .. }
                | Self::SteerGet {
                    work_id: Some(_),
                    machine: None,
                    ..
                }
                | Self::SessionContinuity {
                    work_id: Some(_),
                    machine: None,
                    ..
                }
                | Self::SessionLiveTail {
                    work_id: Some(_),
                    machine: None,
                    ..
                }
                | Self::SessionShow {
                    work_id: Some(_),
                    machine: None,
                    ..
                }
                | Self::SessionTranscript {
                    work_id: Some(_),
                    before: None,
                    machine: None,
                    ..
                }
        )
    }

    /// The Work a Session, Run or Steer read names. Without a named Machine
    /// the read follows that Work's Run.
    pub(crate) fn addressed_work(&self) -> Option<&WorkId> {
        match self {
            Self::SessionTranscript { work_id, .. }
            | Self::SessionTranscriptChunk { work_id, .. }
            | Self::SessionTurnDiffs { work_id, .. }
            | Self::SessionContinuity { work_id, .. }
            | Self::SessionLiveTail { work_id, .. }
            | Self::SessionShow { work_id, .. }
            | Self::SteerGet { work_id, .. }
            | Self::RunShow { work_id, .. } => work_id.as_ref(),
            _ => None,
        }
    }

    pub(crate) fn workspace_task_mut(&mut self) -> Option<&mut String> {
        match self {
            Self::TaskGet { issue, .. }
            | Self::TaskDetail { issue, .. }
            | Self::TaskRuns { task: issue, .. }
            | Self::SessionList {
                task: Some(issue), ..
            }
            | Self::HarnessCatalog {
                work_id: Some(issue),
                ..
            }
            | Self::CreationGet {
                work_id: Some(issue),
                ..
            }
            | Self::TaskChanges { issue, .. }
            | Self::TaskDiff { issue, .. }
            | Self::TaskFile { issue, .. }
            | Self::TaskFilesWatch { issue }
            | Self::TaskFiles { issue, .. }
            | Self::TaskFind { issue, .. }
            | Self::TaskGrep { issue, .. }
            | Self::TaskSymbols { issue, .. }
            | Self::TaskStatus { issue, .. } => Some(issue),
            _ => None,
        }
    }

    /// The Work whose checkout answers this read, on the Machine that runs it
    /// or the one named.
    pub(crate) fn checkout_work(&self) -> Option<(&WorkId, Option<&MachineId>)> {
        match self {
            Self::WorkProof { work_id, machine }
            | Self::WorkspaceList {
                work_id: Some(work_id),
                machine,
            }
            | Self::WorkDiff {
                work_id, machine, ..
            }
            | Self::WorkChanges {
                work_id, machine, ..
            }
            | Self::RunList {
                work_id: Some(work_id),
                machine,
                ..
            }
            | Self::SessionInventory {
                work_id: Some(work_id),
                machine,
                ..
            } => Some((work_id, machine.as_ref())),
            _ => None,
        }
    }

    pub(crate) fn peer_route(
        &mut self,
    ) -> anyhow::Result<Option<loopflow_execution::durable::TaskExecutionRoute>> {
        use loopflow_execution::machine::task;
        if let Some((work, machine)) = self.checkout_work() {
            return super::work_route::route_to(work.as_str(), machine);
        }
        if let Some(work) = self.addressed_work() {
            return task::remote_task(work.as_str(), None);
        }
        let status = matches!(self, Self::TaskStatus { .. });
        let directory = self.directory_mut().cloned();
        let Some(issue) = self.workspace_task_mut() else {
            return Ok(None);
        };
        // While a move is in flight the source still reports its progress. File
        // operations always follow the execution route, even if that peer is down.
        if status {
            task::remote_ownership_writer(issue, directory.as_deref())
        } else {
            task::remote_task(issue, directory.as_deref())
        }
    }

    pub(crate) fn address_peer(
        &mut self,
        route: loopflow_execution::durable::TaskExecutionRoute,
    ) -> anyhow::Result<(Machine, Sender)> {
        let (machine, sender) = peer_of(&route)?;
        // A read by Work ID already names exactly what the owner holds.
        if let Some(selector) = self.workspace_task_mut() {
            *selector = route.task_id.to_string();
        }
        Ok((machine, sender))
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
            Self::SessionHistoryGet { id } => value(&super::history::render(
                id,
                false,
                None,
                super::session_history::SessionView::Summary,
            )?),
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
                value(&turn_snapshots::session_turn_diffs(&store.sqlite, &record)?)
            }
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
            Self::WorkDiff {
                work_id,
                path,
                base,
                head,
                draft,
                ..
            } => value(&task_diff(
                work_id.as_str(),
                path.as_deref(),
                base,
                head.as_deref(),
                draft.as_deref(),
            )?),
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
            Self::PlanBoard {
                directory,
                wave,
                task,
                all,
            } => value(&super::screens::board(
                directory,
                wave.as_deref(),
                task.as_deref(),
                *all,
            )?),
            Self::TaskDetail { directory, issue } => {
                value(&super::screens::task_detail(directory, issue)?)
            }
            Self::SessionCard { id } => value(&super::screens::session_card(id)?),
            Self::DesktopViewList { directory } => {
                value(&super::desktop::read_plans(None, directory)?)
            }
            Self::ViewSelect { expression } => {
                value(&super::desktop::read_all_view_plans(expression.as_deref())?)
            }
            Self::SessionList {
                directory,
                after,
                limit,
                ..
            } => {
                if after.is_some() && limit.is_none() {
                    return Err(invalid("`after` pages a list: name its `limit` too").into());
                }
                value(&super::session::read_once(
                    &self.session_filter(directory)?,
                )?)
            }
            Self::TaskGet { directory, issue } => {
                value(&super::desktop::read_task_pane(directory, issue)?)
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
            Self::SyncStatus => value(&loopflow_execution::ops::work::sync_status()?),
            Self::TaskStatus { directory, issue } => {
                value(&super::waves::read_task_detail(directory, issue, false)?)
            }
            Self::TaskChanges { issue, base, head } => {
                value(&task_changes(issue, base, head.as_deref())?)
            }
            Self::WorkChanges {
                work_id,
                base,
                head,
                ..
            } => value(&task_changes(work_id.as_str(), base, head.as_deref())?),
            Self::TaskDiff {
                issue,
                path,
                base,
                head,
                draft,
            } => value(&task_diff(
                issue,
                path.as_deref(),
                base,
                head.as_deref(),
                draft.as_deref(),
            )?),
            Self::TaskFile {
                issue,
                path,
                at,
                max_bytes,
            } => value(&task_file(issue, path, at.as_deref(), *max_bytes, false)?),
            Self::TaskFind {
                issue,
                query,
                limit,
            } => value(&task_find(issue, query.as_deref(), *limit)?),
            Self::TaskGrep {
                issue,
                query,
                whole_word,
            } => value(&task_grep(issue, query, *whole_word, cancelled)?),
            Self::TaskSymbols { issue, name, path } => {
                value(&task_symbols(issue, name, path.as_deref(), cancelled)?)
            }
            Self::TaskFiles {
                issue,
                path,
                cursor,
                show_ignored,
            } => value(&task_files(issue, path, cursor.as_deref(), *show_ignored)?),
            Self::TaskFilesWatch { .. } => {
                Err(invalid("task.files.watch requires a subscription").into())
            }
            Self::WaveList => {
                let waves = block_on(desktop_waves())??;
                value(&waves.unwrap_or_default())
            }
            Self::MachineSelf => value(&block_on(local_machine())??),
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
            Self::WorkspaceList { work_id, .. } => {
                let mut list = loopflow_execution::ops::workspace::list()?;
                if work_id.is_some() {
                    list.workspaces
                        .retain(|workspace| &workspace.work_id == work_id);
                }
                value(&list)
            }
            Self::WorkspaceFile { .. }
            | Self::WorkspaceFiles { .. }
            | Self::WorkspaceFind { .. }
            | Self::WorkspaceGrep { .. }
            | Self::WorkspaceSymbols { .. } => self.task_read()?.read_here_until(hosted, cancelled),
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
            Self::SessionInventory {
                work_id,
                headless,
                since,
                after,
                limit,
                ..
            } => {
                if since.is_some() {
                    return Err(invalid("`since` reads finished history").into());
                }
                value(&super::session::read_once(&SessionFilter {
                    work: work_id.clone(),
                    headless: *headless,
                    raw: true,
                    limit: page_limit(*limit)? as usize,
                    after: Some(after.clone().unwrap_or_default()),
                    ..Default::default()
                })?)
            }
            Self::DesktopPortfolio => value(&loopflow_execution::portfolio::read()?),
            Self::ConfigSettings {
                directory,
                wave,
                skill,
                flow: graph,
                step,
            } => value(&loopflow_execution::engine::config::settings(
                directory,
                wave.as_deref(),
                skill.as_deref(),
                graph.as_deref(),
                step.as_deref(),
            )?),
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
                )?)
            }
            Self::FlowShow { directory, name } => {
                value(&loopflow_execution::graph::compiled::graph_catalog_entry(
                    name,
                    &loopflow_execution::repo::working_directory_in(directory)?,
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
            Self::DesktopLayout { directory, work } => {
                super::desktop::saved_layout(None, directory, work)
            }
            Self::DesktopViewGet {
                directory,
                expression,
            } => {
                let plan = super::desktop::plan_view(None, directory, expression.as_deref())?;
                // The command prints this plan, then exits 3.
                if plan.resolution.members.is_empty() && !plan.resolution.unavailable.is_empty() {
                    return Err(not_found(
                        plan.resolution.unavailable.join("; "),
                        serde_json::json!({ "expression": expression }),
                    )
                    .into());
                }
                value(&plan)
            }
            Self::TaskRuns {
                directory,
                task,
                after,
            } => value(&graph_inventory::page(
                directory,
                &graph_inventory::GraphProcessInventoryArgs {
                    runs: true,
                    for_task: Some(task.clone()),
                    after: after.clone(),
                    ..Default::default()
                },
            )?),
            Self::GraphRunGet { id } => value(&graph_inventory::detail(id)?),
            Self::SessionUsage {
                days,
                wave,
                project,
                task,
            } => value(&usage::sessions(
                *days,
                super::WorkFilter {
                    wave: wave.as_deref(),
                    project: project.as_deref(),
                    task: task.as_deref(),
                    ..Default::default()
                },
                None,
            )?),
            Self::TaskContext { task } => {
                let filter = super::WorkFilter {
                    wave: None,
                    project: None,
                    task: Some(task),
                    ..Default::default()
                };
                value(&usage::context_report(&usage::sessions(0, filter, None)?)?)
            }
            Self::WavePlan { directory, wave } => {
                value(&super::waves::desktop_status(directory, wave)?)
            }
            Self::TaskList { closed: false, .. } => {
                Err(invalid("only closed Tasks are listed; read plan.list for open ones").into())
            }
            Self::TaskList {
                directory,
                wave,
                after,
                closed: true,
            } => value(&super::waves::desktop_closed_tasks(
                directory,
                wave,
                after.as_deref(),
            )?),
            Self::MachineStatus { machine } => {
                value(&block_on(super::machine::status_by_id(machine))??)
            }
            Self::MachineList {} => value(&block_on(machines())??),
            Self::SessionHistory(window) => value(&super::activity::snapshot(window)?),
            Self::PlanList {
                directory,
                wave,
                task,
                all,
            } => value(&super::waves::show_snapshot(
                directory,
                wave.as_deref(),
                task.as_deref(),
                *all,
                false,
            )?),
            Self::RepoTracker { directory } => value(&super::tracker::read_status(directory)?),
            Self::MemoryList { directory, args } => {
                value(&memory::read_list(directory, args.clone())?)
            }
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
            Self::WaveGraph { directory, wave } => {
                let repo = loopflow_execution::repo::working_directory_in(directory)?;
                value(&block_on(loopflow_execution::ops::task::wave_graph(
                    &repo,
                    wave.as_deref(),
                    wave.is_some(),
                ))??)
            }
            Self::SessionRetention => value(
                &super::history_transcript::retention_summary()?.ok_or_else(|| {
                    not_found(
                        "No Sessions recorded.",
                        serde_json::json!({ "resource": "sessions" }),
                    )
                })?,
            ),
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
            Self::TaskWait { issue, until } => value(&loopflow_execution::engine::task::waited(
                issue,
                *until,
                crate::lf::navigation::command_merges,
            )?),
        }
    }

    /// The directory this read is scoped by, which a read another Machine
    /// sent names on that Machine.
    pub(crate) fn directory_mut(&mut self) -> Option<&mut PathBuf> {
        match self {
            Self::DesktopViewList { directory }
            | Self::SessionList { directory, .. }
            | Self::PlanBoard { directory, .. }
            | Self::TaskDetail { directory, .. }
            | Self::TaskGet { directory, .. }
            | Self::TaskStatus { directory, .. }
            | Self::ConfigSettings { directory, .. }
            | Self::DesktopLayout { directory, .. }
            | Self::ConfigShow { directory, .. }
            | Self::SkillShow { directory, .. }
            | Self::FlowList { directory }
            | Self::FlowShow { directory, .. }
            | Self::MemoryBudget { directory, .. }
            | Self::DesktopViewGet { directory, .. }
            | Self::TaskRuns { directory, .. }
            | Self::WavePlan { directory, .. }
            | Self::TaskList { directory, .. }
            | Self::PlanList { directory, .. }
            | Self::RepoTracker { directory }
            | Self::MemoryList { directory, .. }
            | Self::WorkLinkResolve { directory, .. }
            | Self::WaveGraph { directory, .. }
            | Self::SkillList { directory, .. } => Some(directory),
            Self::ConfigScope { directory, .. } => directory.as_mut(),
            Self::HarnessCatalog { .. }
            | Self::SessionHistoryGet { .. }
            | Self::SessionTranscript { .. }
            | Self::SessionTranscriptChunk { .. }
            | Self::SessionContinuity { .. }
            | Self::SessionTurnDiffs { .. }
            | Self::WorkProof { .. }
            | Self::WorkDiff { .. }
            | Self::WorkChanges { .. }
            | Self::WorkLinkList { .. }
            | Self::SessionLiveTail { .. }
            | Self::SessionShow { .. }
            | Self::SteerGet { .. }
            | Self::CreationGet { .. }
            | Self::CheckpointGet { .. }
            | Self::ViewSelect { .. }
            | Self::SessionCard { .. }
            | Self::TaskChanges { .. }
            | Self::TaskDiff { .. }
            | Self::TaskFile { .. }
            | Self::TaskFind { .. }
            | Self::TaskGrep { .. }
            | Self::TaskSymbols { .. }
            | Self::TaskFilesWatch { .. }
            | Self::TaskFiles { .. }
            | Self::WaveList
            | Self::MachineSelf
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
            | Self::DesktopPortfolio
            | Self::ConfigCatalog {}
            | Self::ConfigGet { .. }
            | Self::ConfigExplain { .. }
            | Self::UsageReport { .. }
            | Self::WorkShow { .. }
            | Self::WorkList { .. }
            | Self::SyncStatus
            | Self::GraphRunGet { .. }
            | Self::SessionUsage { .. }
            | Self::TaskContext { .. }
            | Self::MachineList {}
            | Self::MachineStatus { .. }
            | Self::SessionHistory(_)
            | Self::RepoPath { .. }
            | Self::SessionRetention
            | Self::MachineDoctor {}
            | Self::RepoCi { .. }
            | Self::ServerStatus {}
            | Self::TaskWait { .. } => None,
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
        let events = matches!(
            self,
            Self::TaskGet { .. }
                | Self::TaskStatus { .. }
                | Self::TaskWait { .. }
                | Self::PlanList { .. }
                | Self::DesktopViewList { .. }
        );
        let transport = Transport::Pull {
            wake: Box::new(wake),
            events,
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
            Self::DesktopViewList { directory } => {
                super::desktop::subscribe_plans(None, directory, transport)
            }
            Self::DesktopViewGet {
                directory,
                expression,
            } => super::desktop::subscribe_view_plan(directory, expression, transport),
            Self::ViewSelect { expression } => {
                super::desktop::subscribe_all_view_plans(expression, transport)
            }
            Self::SessionList {
                ref directory,
                limit: None,
                after: None,
                ..
            } => super::session::subscribe_list(self.session_filter(directory)?, transport),
            Self::TaskGet { directory, issue } => {
                super::desktop::subscribe_task_pane(&directory, &issue, transport)
            }
            Self::WorkList {
                root,
                depth,
                include_ended,
            } => super::work::subscribe_tree(root, depth, include_ended, transport),
            Self::WorkShow { work_id } => {
                super::work::subscribe_detail(None, work_id.to_string(), transport)
            }
            Self::TaskStatus { directory, issue } => {
                super::waves::subscribe_task_status(&directory, issue, transport)
            }
            Self::SessionHistory(window) => super::activity::subscribe(window, transport),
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
            Self::PlanList {
                directory,
                wave,
                task,
                all,
            } => super::waves::subscribe_show(directory, wave, task, all, transport),
            Self::MemoryList { directory, args } => {
                memory::subscribe_list(directory, args, transport)
            }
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
            Self::TaskWait { issue, until } => loopflow_execution::engine::task::subscribe_wait(
                issue,
                until,
                crate::lf::navigation::command_merges,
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
            Self::TaskWait { .. } => body["reached"] == serde_json::Value::Bool(true),
            Self::SessionShow { .. } => body.is_null(),
            _ => false,
        }
    }

    /// The body paths [`Self::ends_after`] reads.
    pub(super) fn ending_paths(&self) -> &'static [&'static str] {
        match self {
            Self::TaskWait { .. } => &["reached"],
            _ => &[],
        }
    }

    // The RPC and CLI select the same Sessions. Output format is not a filter.
    fn session_list_flags(&self) -> Vec<String> {
        let Self::SessionList {
            headless,
            after,
            limit,
            task,
            ..
        } = self
        else {
            unreachable!("session list read")
        };
        let mut flags = words(session_flags(*headless));
        if let Some(limit) = limit {
            flags.extend(words(&["--page", "--limit", &limit.to_string()]));
            flags.extend(optional("--after", after.as_ref()));
        } else {
            flags.extend(words(&["--limit", "0"]));
        }
        flags.extend(optional("--task", task.as_ref()));
        flags
    }

    fn session_filter(&self, directory: &Path) -> anyhow::Result<SessionFilter> {
        let flags = std::iter::once("sessions".to_owned()).chain(self.session_list_flags());
        let command = SessionListArgs::augment_args(clap::Command::new("sessions"));
        let args = SessionListArgs::from_arg_matches(&command.try_get_matches_from(flags)?)?;
        super::session::list_filter(&args, directory)
    }
}

fn page_limit(limit: u32) -> anyhow::Result<u32> {
    match limit {
        1..=500 => Ok(limit),
        _ => Err(invalid("`limit` is between 1 and 500").into()),
    }
}

fn session_flags(headless: bool) -> &'static [&'static str] {
    if headless {
        &["--headless"]
    } else {
        &[]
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

/// Set `pointer` in `reading` to `value` when `reading` carries it.
fn replace_present(reading: &mut serde_json::Value, pointer: &str, value: &serde_json::Value) {
    if let Some(slot) = reading.pointer_mut(pointer) {
        *slot = value.clone();
    }
}

/// The Machine a Task route names and the sender its repository sends as.
pub(crate) fn peer_of(
    route: &loopflow_execution::durable::TaskExecutionRoute,
) -> anyhow::Result<(Machine, Sender)> {
    let machine = super::work_route::owner_machine(&route.machine_id)?;
    let sender = Sender {
        repository: route.repository_id.clone(),
        selection: Selection::resident_read()?,
        secrets: Secrets::default(),
    };
    Ok((machine, sender))
}

#[cfg(test)]
mod tests {
    use super::Read;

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
        let work = loopflow_model::durable::TaskId::new();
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
    fn protocol_p1_addresses_a_pathless_peer_read_without_a_gateway_checkout() {
        use loopflow_execution::durable::{TaskExecutionRoute, TaskExecutionSource};
        use loopflow_execution::store::{machines, opening};
        use loopflow_model::durable::{MachineId, RepositoryId, TaskId};

        let _lock = loopflow_execution::journal::test_env_lock();
        let _restore = crate::test_ambient::EnvGuard::clear(&["LF_HOME"]);
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("LF_HOME", home.path());
        let store = opening::open_ephemeral(&home.path().join("loopflow.db")).unwrap();
        let peer = MachineId::new();
        machines::add_machine(&store, &peer, "peer-ssh", "peer").unwrap();
        let repository = RepositoryId::new();
        let work = TaskId::new();
        assert!(store.repository_path(&repository).unwrap().is_none());
        let route = TaskExecutionRoute {
            machine_id: peer.clone(),
            repository_id: repository.clone(),
            task_id: work.clone(),
            checkout: None,
            source: TaskExecutionSource::Owner,
        };
        let mut read: Read = serde_json::from_value(serde_json::json!({
            "kind": "session.transcript", "session_id": "session_00000000000040008000000000000001", "work_id": work,
            "before": null, "machine": null,
        })).unwrap();
        // One-shot requests and subscriptions both use this address step.
        let (machine, sender) = read.address_peer(route).unwrap();
        assert_eq!(machine.id, peer);
        assert_eq!(sender.repository, repository);
        assert!(sender.selection.settings.is_none());
        let error =
            super::super::work_route::require_peer_task(&repository, work.as_str()).unwrap_err();
        assert_eq!(
            error
                .downcast::<loopflow_execution::engine::Error>()
                .unwrap()
                .code,
            loopflow_execution::engine::ErrorCode::NotFound
        );
    }

    #[test]
    fn machine_status_shares_the_desktop_wire_shape() {
        use super::super::machine::MachineStatus;
        use serde_json::{from_value, to_value, Value};

        let fixture: Value = serde_json::from_str(include_str!(
            "../../../../../tests/fixtures/dto/machine_status.json"
        ))
        .unwrap();
        let read: Read = from_value(fixture["read"].clone()).unwrap();
        assert_eq!(to_value(read).unwrap(), fixture["read"]);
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
        for name in ["write", "preview", "promote", "dismiss"] {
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
        for name in ["move_result", "dismissed"] {
            let outcome = from_value::<loopflow_execution::engine::config::promotion::Outcome>(
                fixture[name].clone(),
            )
            .unwrap();
            check(name, to_value(outcome).unwrap());
        }
        check(
            "receipt",
            to_value(from_value::<Applied>(fixture["receipt"].clone()).unwrap()).unwrap(),
        );
    }

    /// The JSON Desktop's `ServedRead` encodes.
    #[test]
    fn desktop_encodings_name_their_reads() {
        let read = |json: &str| serde_json::from_str::<Read>(json).unwrap().argv().unwrap();
        assert_eq!(
            read(
                r#"{"kind":"task.file","issue":"FIX-1","path":".lf/scratch/explore.html","at":null,"max_bytes":262144}"#
            ),
            [
                "task",
                "file",
                "FIX-1",
                ".lf/scratch/explore.html",
                "--json",
                "--max-bytes",
                "262144"
            ]
        );
        assert_eq!(
            read(
                r#"{"kind":"session.history","since":"7d","limit":50,"wave":null,"project":"p","task":null}"#
            ),
            [
                "session",
                "ls",
                "--finished",
                "--since",
                "7d",
                "--limit",
                "50",
                "--project",
                "p",
                "--json"
            ]
        );
        assert_eq!(
            read(
                r#"{"kind":"session.list","directory":"/r","headless":true,"after":null,"limit":null,"task":null}"#
            ),
            [
                "--cwd",
                "/r",
                "session",
                "list",
                "--json",
                "--headless",
                "--limit",
                "0"
            ]
        );
        assert_eq!(
            read(
                r#"{"kind":"task.diff","issue":"FIX-1","path":null,"base":"parent","draft":null}"#
            ),
            ["work", "diff", "FIX-1", "--base", "parent", "--json"]
        );
        assert_eq!(
            read(r#"{"kind":"desktop.view.get","directory":"/r","expression":"state:backlog"}"#),
            [
                "--cwd",
                "/r",
                "desktop",
                "view",
                "show",
                "state:backlog",
                "--json"
            ]
        );
        assert_eq!(
            read(
                r#"{"kind":"creation.get","creation_id":"reset","work_id":"LOO-1","machine":null}"#
            ),
            ["server", "receipt", "reset", "--task", "LOO-1", "--json"]
        );
    }

    #[test]
    fn session_subscription_keeps_conversations_beyond_the_first_hundred() {
        let home = tempfile::tempdir().unwrap();
        let store =
            loopflow_execution::store::opening::open_ephemeral(&home.path().join("store.db"))
                .unwrap();
        for index in 0..101 {
            store.test_session(
                &format!("session-{index:03}"),
                &loopflow_execution::session_record::new_artifact_key(),
            );
        }
        let read = Read::SessionList {
            directory: home.path().into(),
            headless: false,
            after: None,
            limit: None,
            task: None,
        };
        let filter = read.session_filter(home.path()).unwrap();
        let sessions =
            loopflow_execution::store::session_projection::session_summaries(&store, &filter, 0)
                .unwrap();
        assert_eq!(sessions.len(), 101);
        assert!(sessions.iter().any(|session| session.id == "session-100"));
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
        for limit in [None, Some(100)] {
            for headless in [false, true] {
                let read = Read::SessionList {
                    directory: home.path().into(),
                    headless,
                    after: None,
                    limit,
                    task: None,
                };
                let filter = read.session_filter(home.path()).unwrap();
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
    }

    #[test]
    fn a_read_without_a_subscription_cannot_be_subscribed() {
        let error = Read::MachineDoctor {}.subscribe(None, || {}).unwrap_err();
        assert!(error.to_string().contains("--subscribe"), "{error}");
    }

    mod peer_readings {
        use super::Read;
        use loopflow_execution::durable::{TaskExecutionRoute, TaskExecutionSource};
        use loopflow_model::durable::{Machine, MachineId, RepositoryId, TaskId};
        use serde_json::json;
        use std::path::PathBuf;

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
                task_id: TaskId::new(),
                checkout: None,
                // Bound on no Machine this test can see.
                repository_id: RepositoryId::from_raw("github.com/acme/unbound"),
                machine_id: machine.id.clone(),
                source: TaskExecutionSource::Owner,
            }
        }

        fn task_get() -> Read {
            Read::TaskGet {
                directory: PathBuf::from("/src/app"),
                issue: "LOO-7".into(),
            }
        }

        #[test]
        fn a_task_pane_names_the_task_and_owner_as_this_machine_does() {
            let machine = mini();
            let route = route_on(&machine);
            let mut pane = json!({
                "task": { "id": route.task_id.as_str(), "identifier": "LOO-7" },
                "row": {
                    "task": { "id": route.task_id.as_str(), "repo": "/workspace/app" },
                    "runtime": {
                        "work_id": route.task_id.as_str(),
                        "owner": { "machine": { "id": machine.id.as_str(), "label": "self" } },
                    },
                    "reference": { "workspace": { "machine_label": "self", "worktree": "/workspace/app.loo-7" } },
                },
                "ownership": { "owner": { "machine": { "id": "home_other", "label": "other" } } },
            });
            task_get()
                .localize_peer_reading(&mut pane, &machine, &route)
                .unwrap();
            let local = route.task_id.to_string();
            assert_eq!(pane["task"]["id"], local.as_str());
            assert_eq!(pane["row"]["task"]["id"], local.as_str());
            assert_eq!(pane["row"]["runtime"]["work_id"], local.as_str());
            assert_eq!(
                pane["row"]["reference"]["workspace"]["machine_label"],
                "mini"
            );
            assert_eq!(pane["row"]["runtime"]["owner"]["machine"]["label"], "mini");
            // A Machine other than the route's keeps the label it came with.
            assert_eq!(pane["ownership"]["owner"]["machine"]["label"], "other");
            // The files live in the owner's checkout; an unbound repository
            // has no path here but the owner's.
            assert_eq!(
                pane["row"]["reference"]["workspace"]["worktree"],
                "/workspace/app.loo-7"
            );
            assert_eq!(pane["row"]["task"]["repo"], "/workspace/app");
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
                work_id: Some("LOO-7".into()),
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

        #[test]
        fn a_selected_reading_gains_no_keys() {
            let machine = mini();
            let route = route_on(&machine);
            let mut selected =
                json!({ "row": { "task": { "identifier": "LOO-7" } }, "task": null });
            task_get()
                .localize_peer_reading(&mut selected, &machine, &route)
                .unwrap();
            assert_eq!(
                selected,
                json!({ "row": { "task": { "identifier": "LOO-7" } }, "task": null })
            );
        }

        #[test]
        fn a_task_detail_opens_its_current_session_with_this_machines_lf_open() {
            let machine = mini();
            let route = route_on(&machine);
            let mut detail = json!({
                "task": { "id": route.task_id.as_str() },
                "current_session": {
                    "id": "session_1",
                    "task_ids": [route.task_id.as_str()],
                    "outlook": { "command": "lf resume --work LOO-7" },
                },
            });
            Read::TaskDetail {
                directory: PathBuf::from("/src/app"),
                issue: "LOO-7".into(),
            }
            .localize_peer_reading(&mut detail, &machine, &route)
            .unwrap();
            let local = route.task_id.to_string();
            assert_eq!(detail["task"]["id"], local.as_str());
            assert_eq!(
                detail["current_session"]["outlook"]["command"],
                format!("lf open --work {}", route.task_id)
            );
            assert_eq!(detail["current_session"]["task_ids"][0], local.as_str());
        }

        #[test]
        fn a_files_watch_names_the_owner_by_this_machines_label() {
            let machine = mini();
            let route = route_on(&machine);
            let mut files = json!({ "task_id": route.task_id.as_str(), "machine_label": null, "root": "/workspace/app.loo-7" });
            Read::TaskFilesWatch {
                issue: "LOO-7".into(),
            }
            .localize_peer_reading(&mut files, &machine, &route)
            .unwrap();
            assert_eq!(
                files,
                json!({ "task_id": route.task_id.to_string(), "machine_label": "mini", "root": "/workspace/app.loo-7" })
            );
        }
    }
}
