//! Work list and status projections, including the inventory used by Desktop.

use loopflow_execution::store::selections;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};

use super::work_route::TaskPeer;
use crate::lf::commands::session::SessionFacts;
use crate::lf::commands::task_row::{
    RelatedWork, TaskDetail, TaskEvidence, TaskGraphRow, TaskReading, TaskRow, TaskThread,
};
use loopflow_execution::durable::{TaskSection, TaskState};
use loopflow_execution::ops::task_execution::{TaskExecutionSnapshot, TaskExecutionState};
use loopflow_execution::output::Colors;
use loopflow_execution::session_record::SessionHistory;
use loopflow_execution::store::{open_existing_store, SharedStore};
use loopflow_execution::work::wave::Wave;
use loopflow_model::durable::{Machine, TaskRunsOn, WorkRef, WorkStatus};
use loopflow_model::id::WorkId;
use loopflow_model::plan::PublishedPullRequest;
use loopflow_storage::sqlite::selections::{task_selection_states, TaskSelectionReading};
use loopflow_storage::sqlite::work_tree::{WorkLink, WorkRow};
use loopflow_storage::sqlite::TaskPlanLinks;
use loopflow_storage::work::task::{
    CiObservation, CiState, PrMergeMode, PrMergeRequest, PrPhase, Task, TaskPr,
};

/// One entry in Desktop's Wave inventory and plan. Every wire field is required or
/// explicitly Optional, no serde defaults.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WaveSnapshot {
    pub id: String,
    pub name: String,
    /// Current planning lifecycle derived from stable Work and concrete facts.
    pub status: WorkStatus,
    pub goal: String,
    /// Primary repo path.
    pub repo: String,
    /// Non-terminal Tasks owned by this Wave.
    pub active_tasks: u32,
    /// RFC3339 creation time, `null` when the row predates the column.
    pub created_at: Option<String>,
    /// Parent wave id in the chord tree, `null` for a root wave.
    pub parent_wave_id: Option<String>,
    /// Tombstone time for stable-id history; active locator reads exclude it.
    pub retired_at: Option<String>,
    pub superseded_by_wave_id: Option<String>,
    pub retirement_reason: Option<String>,
    /// Local execution placement and its route; absent for unplaced planning.
    pub machine: Option<Machine>,
}

/// Desktop Wave plan with current planning,
/// Task conditions and Session history. Wire type; no defaults.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WaveDetailSnapshot {
    pub wave: WaveSnapshot,
    /// The Wave's one Project; `None` for a Wave that has made none yet.
    pub project: Reading<Option<ProjectSummary>>,
    pub tasks: Evidence<RoadmapTask>,
    /// This Wave's Machine-local Session history, newest first.
    pub history: Evidence<SessionHistory>,
    /// What the Wave's Tasks run, where, and which logins pay, with each source.
    pub setup: loopflow_execution::work::wave::setup::WaveSetup,
}

/// A reading, or the reason there is none. "We looked and found nothing" and
/// "we could not look" are different facts, and an audit surface that renders
/// them the same is lying — so the wire says which.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Evidence<T> {
    /// The source answered. `truncated` says a cap hid older items, so a full
    /// page never reads as "that was all there was".
    Ok { items: Vec<T>, truncated: bool },
    /// The source could not be read. Never rendered as emptiness.
    Unavailable { reason: String },
}

impl<T> Evidence<T> {
    fn complete(items: Vec<T>) -> Self {
        Self::Ok {
            items,
            truncated: false,
        }
    }

    fn from_result(result: Result<(Vec<T>, bool)>) -> Self {
        match result {
            Ok((items, truncated)) => Self::Ok { items, truncated },
            Err(error) => Self::Unavailable {
                reason: error.to_string(),
            },
        }
    }
}

/// One value, or the reason it could not be read: the single-value form of
/// `Evidence`.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Reading<T> {
    Ok {
        value: T,
    },
    /// The source could not be read. Never rendered as absence.
    Unavailable {
        reason: String,
    },
}

impl<T> Reading<T> {
    fn from_result(result: Result<T>) -> Self {
        match result {
            Ok(value) => Self::Ok { value },
            Err(error) => Self::Unavailable {
                reason: error.to_string(),
            },
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TaskSummary {
    #[serde(flatten)]
    pub work: TaskRow,
    #[serde(rename = "repo_id")]
    pub repository_id: String,
    pub repo: String,
    /// Placement in the released Desktop sidebar.
    #[serde(deserialize_with = "Option::deserialize")]
    pub area_id: Option<String>,
    /// Nearest named Work for local board ordering.
    #[serde(deserialize_with = "Option::deserialize")]
    pub rank_area_id: Option<String>,
    pub links: Vec<WorkLink>,
    pub tracker_state: loopflow_execution::store::TrackerState,
    pub sync: loopflow_storage::planning_sync::TrackerSync,
    #[serde(deserialize_with = "Option::deserialize")]
    pub tracker_id: Option<String>,
    pub rank: u32,
    #[serde(deserialize_with = "Option::deserialize")]
    pub due_date: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub assignee: Option<String>,
}

impl std::ops::Deref for TaskSummary {
    type Target = TaskRow;

    fn deref(&self) -> &Self::Target {
        &self.work
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum NextMoveOwner {
    User,
    #[serde(alias = "wave", alias = "task")]
    Work,
    // The condition still distinguishes a handoff from work proceeding here.
    #[serde(skip)]
    #[schemars(skip)]
    OtherWork,
    Ci,
    External,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct NextMove {
    #[serde(serialize_with = "serialize_next_move_owner")]
    pub owner: NextMoveOwner,
    pub reason: String,
}

fn serialize_next_move_owner<S: serde::Serializer>(
    owner: &NextMoveOwner,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match owner {
        NextMoveOwner::OtherWork => NextMoveOwner::Work,
        owner => *owner,
    }
    .serialize(serializer)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TaskRuntimeSnapshot {
    pub work_id: String,
    /// Completion and abandonment are independent of Graph position.
    pub status: TaskState,
    /// A durable completion request awaiting settlement.
    pub completion_pending: Option<String>,
    pub reason: String,
    pub updated_at: String,
    pub provider: Option<String>,
    /// Who owns the Task on which Machine, as this Machine reads the ownership
    /// log; absent when the Task is unowned.
    pub owner: Option<loopflow_model::durable::TaskOwner>,
}

/// A Task's derived operating condition. Sessions own review actions; this state
/// only lets Work surfaces explain whether the Task is clear, waiting on
/// another actor, blocked, or unreadable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TaskConditionState {
    Waiting,
    Blocked,
    Clear,
    Unknown,
}

use loopflow_execution::durable::GraphProcessDetail;
pub use loopflow_execution::ops::task_actions::{
    ci_failure_reason, derive_task_actions, TaskAction, TaskActionEvidence, TaskActionModel,
};
use loopflow_execution::ops::task_actions::{paused_task_reason, BreakpointActionEvidence};
use loopflow_execution::ops::task_run::TaskRunControl;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LocalProgressEvidenceState {
    Observed,
    Missing,
    NotApplicable,
    Unavailable,
}

/// The one definition of unsettled local Task progress. Every constituent is
/// explicit so a popover can explain the fold without running Git again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LocalProgressEvidence {
    pub state: LocalProgressEvidenceState,
    pub unsettled: Option<bool>,
    pub dirty: Option<bool>,
    pub authored_commits: Option<bool>,
    pub recovery_required: Option<bool>,
    pub reason: Option<String>,
}

/// A Task's shared condition and the evidence that proves it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TaskConditionSnapshot {
    pub state: TaskConditionState,
    pub reason: String,
    /// RFC3339 time local workspace evidence was sampled.
    pub observed_at: String,
    /// Age of the durable Work evidence at that sample, if Work exists.
    pub evidence_age_secs: Option<i64>,
    pub local_progress: LocalProgressEvidence,
    /// Started work a finished plan has not settled: the Task is still ready,
    /// its Graph is not idle, or its checkout holds observed unsettled work.
    /// Keeps a terminal Task in the working set.
    pub unresolved_execution: bool,
}

/// Stable references for one Task, shared verbatim by `lf wave status` and
/// `lf plan list`. The issue URL is cached PM evidence. Workspace evidence comes
/// from the durable Task and outlives its execution and final PR.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TaskReferenceSnapshot {
    pub issue_url: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub pull_request: Option<PublishedPullRequest>,
    pub workspace: Option<TaskWorktreeSnapshot>,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TaskWorktreeSnapshot {
    pub machine_id: Option<loopflow_model::durable::MachineId>,
    pub machine_label: Option<String>,
    pub slug: String,
    pub branch: Option<String>,
    pub base_commit: String,
    pub worktree: String,
    /// Existence on the reading Machine; unknown when the filesystem check fails.
    pub local_exists: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PrSnapshot {
    pub id: String,
    pub sequence: u32,
    pub slug: String,
    pub branch: String,
    pub base_commit: String,
    pub phase: PrPhase,
    pub empty: Option<bool>,
    pub publication: Option<PrPublicationSnapshot>,
    pub merge_commit: Option<String>,
    pub abandoned_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PrPublicationSnapshot {
    pub requested_at: String,
    pub presentation: Option<PrPresentationSnapshot>,
    pub github: Option<GithubPrSnapshot>,
    pub merge: Option<PrMergeRequestSnapshot>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PrPresentationSnapshot {
    pub title: String,
    pub body: String,
    pub head_sha: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PrMergeRequestSnapshot {
    pub mode: PrMergeMode,
    pub requested_at: String,
    pub head_sha: String,
}

impl From<&PrMergeRequest> for PrMergeRequestSnapshot {
    fn from(request: &PrMergeRequest) -> Self {
        Self {
            mode: request.mode,
            requested_at: format_time(request.requested_at)
                .expect("PR merge request timestamp formats as RFC 3339"),
            head_sha: request.head_sha.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GithubPrSnapshot {
    pub number: u32,
    pub url: String,
}

impl PrSnapshot {
    fn new(pr: &TaskPr, empty: Option<bool>) -> Self {
        Self {
            id: pr.id.to_string(),
            sequence: pr.sequence,
            slug: pr.slug.clone(),
            branch: pr.branch.clone(),
            base_commit: pr.base_commit.clone(),
            phase: pr.phase(),
            empty,
            publication: pr
                .publication
                .as_ref()
                .map(|publication| PrPublicationSnapshot {
                    requested_at: format_time(publication.requested_at)
                        .expect("PR publication timestamp formats as RFC 3339"),
                    presentation: publication.presentation.as_ref().map(|copy| {
                        PrPresentationSnapshot {
                            title: copy.title.clone(),
                            body: copy.body.clone(),
                            head_sha: copy.head_sha.clone(),
                        }
                    }),
                    github: publication.github.as_ref().map(|github| GithubPrSnapshot {
                        number: github.number,
                        url: github.url.clone(),
                    }),
                    merge: publication.merge.as_ref().map(PrMergeRequestSnapshot::from),
                }),
            merge_commit: pr.merge_commit.clone(),
            abandoned_at: pr.abandoned_at.and_then(format_time),
        }
    }
}

/// `lf plan list` — every Wave's plan joined to durable Work and local delivery
/// evidence, bucketed by planning section.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct RoadmapSnapshot {
    /// Every Task once; each names its Wave.
    pub tasks: Evidence<RoadmapTask>,
    /// RFC3339 time this read was taken.
    pub generated_at: String,
    pub waves: Vec<WaveRoadmap>,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WaveRoadmap {
    /// The graph the Wave's Tasks take up by default.
    pub graph: Option<String>,
    pub wave: WaveSnapshot,
    /// The Wave's one Project; `None` for a Wave that has made none yet.
    pub project: Reading<Option<ProjectSummary>>,
}

impl RoadmapSnapshot {
    /// The Tasks of one Wave, in plan order.
    pub fn wave_tasks<'a>(&'a self, wave: &WaveRoadmap) -> Evidence<&'a RoadmapTask> {
        match &self.tasks {
            Evidence::Ok { items, truncated } => Evidence::Ok {
                items: items
                    .iter()
                    .filter(|task| task.task.area_id.as_deref() == Some(wave.wave.id.as_str()))
                    .collect(),
                truncated: *truncated,
            },
            Evidence::Unavailable { reason } => Evidence::Unavailable {
                reason: reason.clone(),
            },
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ProjectSummary {
    pub sync: loopflow_storage::planning_sync::TrackerSync,
    pub id: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub tracker_id: Option<String>,
    pub slug: String,
    pub name: String,
    pub status: loopflow_model::plan::ProjectStatus,
    /// Where the tracker shows the Project; `None` until a read sees it.
    #[serde(deserialize_with = "Option::deserialize")]
    pub url: Option<String>,
    /// A live Wave's Project the repository's tracker does not hold yet: what
    /// that means and the command that makes it. `None` once bound, for a
    /// removed Wave, or without a tracker.
    #[serde(deserialize_with = "Option::deserialize")]
    pub unbound: Option<String>,
}

async fn project_planning(store: &SharedStore, wave: &Wave) -> Reading<Option<ProjectSummary>> {
    let result = async {
        let Some(project) = store.project_of_wave(wave.id()).await? else {
            return Ok(None);
        };
        let unbound = if project.tracker_id.is_none() && !wave.is_retired() {
            loopflow_execution::ops::tracker::unbound_project(Path::new(wave.repo()), wave.slug())
        } else {
            None
        };
        Ok(Some(ProjectSummary {
            unbound,
            sync: store.project_tracker_sync(&project.id)?,
            url: store.sqlite.project_url(&project.id)?,
            tracker_id: project.tracker_id.map(|id| id.as_str().to_owned()),
            id: project.id.to_string(),
            slug: project.slug,
            name: project.name,
            status: project.status,
        }))
    }
    .await;
    Reading::from_result(result)
}

fn print_project(project: &Reading<Option<ProjectSummary>>) {
    let project = match project {
        Reading::Unavailable { reason } => {
            println!("  project unavailable: {reason}");
            return;
        }
        Reading::Ok { value: None } => {
            println!("  Project   none");
            return;
        }
        Reading::Ok {
            value: Some(project),
        } => project,
    };
    let link = if project.tracker_id.is_some() {
        "linked"
    } else {
        "local"
    };
    println!(
        "  Project   {} ({link}) · {}",
        project.name,
        project.status.as_str()
    );
    if let Some(url) = &project.url {
        println!("            {url}");
    }
    if let Some(unbound) = &project.unbound {
        println!("    {unbound}");
    }
    for line in project.sync.lines() {
        println!("    {line}");
    }
}

/// One saved Task, its local execution evidence, section and active PR.
/// Runtime availability is independent of whether the Task has started.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct RoadmapTask {
    pub task: TaskSummary,
    pub reference: TaskReferenceSnapshot,
    /// Effective lifecycle, including planning withdrawal of never-started work.
    pub lifecycle: TaskState,
    /// The same lifecycle, section and conversation activity states as selections.
    pub selection_states: BTreeSet<loopflow_storage::work::selection::SelectionState>,
    pub runtime: Option<TaskRuntimeSnapshot>,
    pub next_move: NextMove,
    pub condition: TaskConditionSnapshot,
    pub actions: TaskActionModel,
    /// The graph the Task took up, else the one its first `lf work run` takes up.
    pub graph_name: Option<String>,
    /// The layer that chose it: `task`, `personal`, `wave`, `repo`, `global` or `default`.
    pub graph_source: Option<loopflow_execution::config::ConfigSource>,
    pub latest_graph_process: Option<GraphProcessDetail>,
    pub execution: Option<TaskExecutionSnapshot>,
    pub run_control: TaskRunControl,
    #[serde(deserialize_with = "Option::deserialize")]
    pub breakpoint_arrival: Option<loopflow_model::id::LfProcessId>,
    pub pr: Option<PrSnapshot>,
    pub section: TaskSection,
    #[serde(deserialize_with = "Option::deserialize")]
    pub working_group: Option<loopflow_storage::execution::WorkingGroup>,
    /// Whether its owner is you; `false` when nobody owns it.
    pub owned_by_you: bool,
    /// The Machine that runs it when another Machine than this one owns it;
    /// `null` when this Machine owns it or nobody does.
    #[serde(deserialize_with = "Option::deserialize")]
    pub runs_on: Option<loopflow_model::durable::TaskRunsOn>,
    /// The graph step the Task stands at; `None` while a run carries it.
    /// Carried to `lf task status`'s `TaskRow`, not on the wire.
    #[serde(skip)]
    pub(crate) step: Option<String>,
    /// How the Task's own work ended, while it is open. Not on the wire.
    #[serde(skip)]
    pub(crate) finished: Option<loopflow_execution::ops::task_actions::Finished>,
    /// Why a finished Task stays open: it has open children to conduct.
    /// Stands for the reason in `TaskRow` and the lists, not on the wire.
    #[serde(skip)]
    pub(crate) conducting: Option<String>,
}

/// Limit a roadmap to the selected repository unless it spans all repositories.
fn scope_waves_to_repo(waves: Vec<Wave>, directory: &Path, all: bool) -> Result<Vec<Wave>> {
    if all {
        return Ok(waves);
    }
    let Some(scope) = loopflow_execution::repository::containing(directory)? else {
        return Ok(waves);
    };
    Ok(waves
        .into_iter()
        .filter(|wave| {
            loopflow_execution::repository::discover(Path::new(wave.repo()))
                .is_ok_and(|other| other == scope)
        })
        .collect())
}

/// The released Desktop Wave inventory, when this Machine has a registry.
pub async fn desktop_waves() -> Result<Option<Vec<WaveSnapshot>>> {
    let Some(store) = open_existing_store().await?.map(std::sync::Arc::new) else {
        return Ok(None);
    };
    Ok(Some(wave_snapshots(&store).await?))
}

/// Wave rows for Desktop's sidebar.
async fn wave_snapshots(store: &SharedStore) -> Result<Vec<WaveSnapshot>> {
    let waves = store
        .list_waves(None)
        .await
        .map_err(|err| anyhow!("failed to read wave registry: {err}"))?;
    let mut snapshots = Vec::with_capacity(waves.len());
    let mut checkouts = Checkouts::default();
    for wave in waves {
        let checkout = wave_repository(&wave, &mut checkouts)?;
        snapshots.push(snapshot_wave(store, &wave, &checkout).await?);
    }
    snapshots.sort_by(|a, b| a.repo.cmp(&b.repo).then(a.name.cmp(&b.name)));
    Ok(snapshots)
}

/// One Wave's stored plan for Desktop, or None without a registry.
pub fn desktop_status(directory: &Path, wave: &str) -> Result<Option<WaveDetailSnapshot>> {
    loopflow_execution::runtime::block_on(read_status(directory, wave))
}

/// One Wave's status; None without a registry.
async fn read_status(directory: &Path, wave: &str) -> Result<Option<WaveDetailSnapshot>> {
    let Some(store) = open_existing_store().await?.map(std::sync::Arc::new) else {
        return Ok(None);
    };
    let wave =
        loopflow_execution::work::wave::context::resolve_in(&store, directory, Some(wave)).await?;
    Ok(Some(wave_detail(&store, &wave).await?))
}

/// `lf --cwd <directory> task list --closed --wave <wave> [--after <after>]`:
/// one page of a Wave's closed Tasks.
pub fn desktop_closed_tasks(
    directory: &Path,
    wave: &str,
    after: Option<&str>,
) -> Result<ClosedTaskPageSnapshot> {
    let repo = loopflow_execution::repo::working_directory_in(directory)?;
    loopflow_execution::runtime::block_on(async {
        let store = loopflow_execution::store::read_existing_registry()?.map(std::sync::Arc::new);
        read_work_list(
            store.as_ref(),
            &repo,
            &TaskListArgs {
                work: Some(wave.into()),
                query: None,
                project: None,
                state: None,
                named: None,
                pinned: None,
            },
            Some(ClosedWorkArgs {
                since: None,
                after,
                limit: CLOSED_TASK_PAGE,
            }),
        )
        .await
    })
}

/// `lf task list --closed`'s default `--limit`.
pub const CLOSED_TASK_PAGE: usize = 50;

/// One Wave's stored planning and execution evidence.
pub(crate) async fn wave_detail(store: &SharedStore, wave: &Wave) -> Result<WaveDetailSnapshot> {
    let repository_waves = store
        .list_waves(Some(wave.repo()))
        .await
        .map_err(|err| anyhow!("failed to read repository Waves: {err}"))?;
    let mut checkouts = Checkouts::default();
    validate_linear_ownership(store, &repository_waves, &mut checkouts).await?;
    let checkout = wave_repository(wave, &mut checkouts)?;
    let snapshot = snapshot_wave(store, wave, &checkout).await?;
    let shared = SharedTaskReads::read(store).await?;
    let tasks = wave_tasks(store, wave, true, &shared).await?;
    Ok(WaveDetailSnapshot {
        history: Evidence::from_result(
            crate::lf::commands::session_history::collect_recent_history(
                &store.sqlite,
                crate::lf::commands::WorkFilter {
                    wave: Some(wave.slug()),
                    project: None,
                    task: None,
                    ..Default::default()
                },
            ),
        ),
        wave: snapshot,
        project: project_planning(store, wave).await,
        tasks,
        setup: loopflow_execution::work::wave::setup::read_wave_setup(store, wave, &checkout)
            .await?,
    })
}

/// `lf plan list` joins saved planning with execution and delivery evidence.
pub fn show(
    wave: Option<&str>,
    task: Option<&str>,
    json: bool,
    all: bool,
    observe: bool,
) -> Result<()> {
    let directory = std::env::current_dir()?;
    let roadmap = show_snapshot(&directory, wave, task, all, observe)?;
    if json {
        let shown = serde_json::to_value(roadmap)?;
        println!(
            "{}",
            loopflow_execution::read_stream::selected_answer(&shown)?
        );
    } else {
        print_roadmap(&roadmap);
    }
    Ok(())
}

/// What `lf plan list` prints in `directory`.
pub(crate) fn show_snapshot(
    directory: &Path,
    wave: Option<&str>,
    task: Option<&str>,
    all: bool,
    observe: bool,
) -> Result<RoadmapSnapshot> {
    loopflow_execution::observe::reading(|| {
        loopflow_execution::runtime::block_on(async {
            let store =
                loopflow_execution::store::read_existing_registry()?.map(std::sync::Arc::new);
            show_roadmap(store.as_ref(), directory, wave, task, all, observe).await
        })
    })
}

/// `lf plan list --subscribe` in `directory`: `lf plan list --json` now and each
/// time it changes. The subscription reads the store; it does not observe the tracker.
pub fn subscribe_show(
    directory: std::path::PathBuf,
    wave: Option<String>,
    task: Option<String>,
    all: bool,
    transport: loopflow_execution::read_stream::Transport,
) -> Result<Option<loopflow_execution::read_stream::Subscription>> {
    loopflow_execution::read_stream::start(
        loopflow_execution::read_stream::Watch::State,
        (),
        move |store, ()| {
            let (wave, task, directory) = (wave.clone(), task.clone(), directory.clone());
            async move {
                let roadmap = show_roadmap(
                    store.as_ref(),
                    &directory,
                    wave.as_deref(),
                    task.as_deref(),
                    all,
                    false,
                )
                .await?;
                Ok(serde_json::to_value(roadmap)?)
            }
        },
        transport,
    )
}

/// The most recently removed Wave at an explicit address in this repository.
fn removed_wave_at(
    store: &SharedStore,
    repo: Option<&Path>,
    wave: Option<&str>,
) -> Result<Option<loopflow_execution::work::wave::Wave>> {
    let (Some(repo), Some(wave)) = (repo, wave) else {
        return Ok(None);
    };
    let locator = loopflow_execution::work::wave::discover(repo, wave)?;
    Ok(store.sqlite.retired_wave_at(&locator)?)
}

/// What `lf plan list` prints. `observe` first asks the tracker about each
/// repository read.
async fn show_roadmap(
    store: Option<&SharedStore>,
    directory: &Path,
    wave: Option<&str>,
    task: Option<&str>,
    all: bool,
    observe: bool,
) -> Result<RoadmapSnapshot> {
    let include_history = wave.is_some() || task.is_some();
    let evaluation_time = now();
    let Some(store) = store else {
        if task.is_some() {
            anyhow::bail!("Task lookup unavailable: local registry could not be opened");
        }
        return Ok(RoadmapSnapshot {
            generated_at: format_time(evaluation_time)
                .expect("current timestamp formats as RFC 3339"),
            waves: Vec::new(),
            tasks: Evidence::complete(Vec::new()),
        });
    };
    // An explicit all-repositories query must not inherit the Wave of
    // the process that launched the GUI. An explicit --wave still wins.
    let env_wave_id = if all || task.is_some() {
        None
    } else {
        std::env::var(loopflow_execution::work::wave::context::WAVE_ID_ENV).ok()
    };
    let repo = loopflow_execution::repo::discover_repo_root(directory)
        .ok()
        .flatten()
        .or_else(|| (task.is_some() && !all).then(|| directory.to_owned()));
    let waves = match loopflow_execution::work::wave::context::resolve_managed_wave(
        Some(&**store),
        repo.as_deref(),
        wave,
        env_wave_id.as_deref(),
    )
    .await
    {
        Ok(wave) => vec![wave],
        // A removed Wave's address still shows its history until a new Wave takes it.
        Err(
            error @ loopflow_execution::work::wave::context::WaveResolveError::UnknownExplicit(_),
        ) => match removed_wave_at(store, repo.as_deref(), wave)? {
            Some(removed) => vec![removed],
            None => return Err(anyhow!(error)),
        },
        Err(loopflow_execution::work::wave::context::WaveResolveError::NoContext) => {
            let waves = store
                .list_waves(None)
                .await
                .map_err(|err| anyhow!("failed to read wave registry: {err}"))?;
            if task.is_some() && !all {
                // Exact destinations carry a repository even when only its
                // cached registration survives, without Git metadata.
                let scope = loopflow_execution::repository::discover(directory)?;
                waves
                    .into_iter()
                    .filter(|wave| {
                        loopflow_execution::repository::discover(Path::new(wave.repo()))
                            .is_ok_and(|other| other == scope)
                    })
                    .collect()
            } else {
                scope_waves_to_repo(waves, directory, all)?
            }
        }
        Err(other) => return Err(anyhow!(other)),
    };
    if observe {
        let mut checked = std::collections::HashSet::new();
        for wave in &waves {
            if checked.insert(wave.repo()) {
                loopflow_execution::ops::tracker_events::sync_repository(store, wave.repo()).await;
            }
        }
    }
    roadmap_snapshot(
        store,
        waves,
        include_history,
        task,
        if all { None } else { repo.as_deref() },
        evaluation_time,
    )
    .await
}

/// Filters shared by one-shot and subscribed Work lists.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskListArgs {
    pub query: Option<String>,
    #[serde(alias = "wave")]
    pub work: Option<String>,
    pub project: Option<String>,
    pub state: Option<String>,
    pub named: Option<bool>,
    pub pinned: Option<bool>,
}

pub fn list_work(
    repo: &Path,
    args: TaskListArgs,
    json: bool,
    page: Option<ClosedWorkArgs<'_>>,
) -> Result<()> {
    loopflow_execution::runtime::block_on(async {
        let store = loopflow_execution::store::read_existing_registry()?.map(Arc::new);
        let reading = read_work_list(store.as_ref(), repo, &args, page).await?;
        if json {
            if page.is_some() {
                println!("{}", serde_json::to_string(&reading)?);
            } else {
                println!("{}", serde_json::to_string(&reading.tasks)?);
            }
            return Ok(());
        }
        if page.is_some() {
            for row in &reading.tasks {
                let task = &row.task;
                let ended = task
                    .ended_at
                    .map(loopflow_execution::output::format_time)
                    .unwrap_or_else(|| "-".into());
                println!("{} · {ended} · {}", task.identifier, task.title);
            }
            if let Some(next) = reading.next {
                println!("more: lf work list --closed --after {next} (keep the same filters)");
            }
            return Ok(());
        }
        let roots = &reading.tasks;
        let visible: HashSet<&str> = roots.iter().map(|row| row.task.id.as_str()).collect();
        let ordered = task_hierarchy_by(roots, |row| {
            row.task
                .parent_id
                .as_deref()
                .filter(|id| visible.contains(id))
        });
        let Some(store) = store else {
            return Ok(());
        };
        let mut previous_parent = None;
        let mut context = false;
        for (row, mut depth, _) in ordered {
            if depth == 0 {
                let hidden = row
                    .task
                    .parent_id
                    .as_deref()
                    .filter(|id| !id.starts_with("repo_") && !visible.contains(id));
                context = hidden.is_some();
                if let Some(id) = hidden.filter(|_| hidden != previous_parent) {
                    let parent = store
                        .sqlite
                        .work_by_id(&loopflow_model::id::WorkId::parse(id)?)?;
                    if let Some(parent) = parent {
                        let status = if parent.ended_at.is_some() {
                            " (ended)"
                        } else {
                            ""
                        };
                        println!("{}{}", parent.identifier, status);
                    } else {
                        context = false;
                    }
                }
                previous_parent = hidden;
            }
            depth += usize::from(context);
            let indent = "  ".repeat(depth);
            let task = &row.task;
            if row.section == TaskSection::Area {
                println!("{indent}{} · {}", task.identifier, task.title);
                continue;
            }
            let id = loopflow_model::durable::TaskId::from_raw(task.id.as_str());
            let mut owner = owner_text(row.runtime.as_ref()).to_string();
            let place = loopflow_execution::ops::task_ownership::move_line(&store.sqlite, &id)?
                .or_else(|| {
                    row.runs_on
                        .as_ref()
                        .map(loopflow_execution::ops::task_ownership::runs_elsewhere)
                });
            if let Some(place) = place {
                owner = format!("{owner} · {place}");
            }
            if let Some(group) = row.working_group {
                owner.push_str(" · ");
                owner.push_str(group.label());
            }
            let pr = row
                .reference
                .pull_request
                .as_ref()
                .map_or_else(String::new, |pr| {
                    format!(" · #{} {}", pr.number, pr.phase.as_str())
                });
            println!("{indent}{} · {owner} · {}{pr}", task.identifier, task.title);
        }
        Ok(())
    })
}

pub fn subscribe_tasks(repo: &Path, args: TaskListArgs) -> Result<()> {
    loopflow_execution::read_stream::run(
        loopflow_execution::read_stream::Watch::State,
        args,
        |store, args| {
            let repo = repo.to_owned();
            async move {
                Ok(read_work_list(store.as_ref(), &repo, &args, None)
                    .await?
                    .tasks)
            }
        },
    )
}

/// What a `lf task status --subscribe` request can select instead.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskStatusArgs {
    issue: String,
}

/// `lf task status <issue> --subscribe`: `lf task status --json` now and each time
/// it changes. Only the first reading exchanges planning with the tracker.
pub fn subscribe_task_status(
    repo: &Path,
    issue: String,
    transport: loopflow_execution::read_stream::Transport,
) -> Result<Option<loopflow_execution::read_stream::Subscription>> {
    watch_task(repo, issue, transport, |store, status| async move {
        task_detail(&store, status, None).await
    })
}

fn peer_status(repo: &Path, task: &Task) -> super::read::Read {
    super::read::Read::TaskStatus {
        directory: repo.to_owned(),
        issue: task.id.to_string(),
    }
}

pub(super) fn owner_detail(peer: &TaskPeer, repo: &Path, task: &Task) -> Result<TaskDetail> {
    let until = Some(TaskPeer::deadline());
    let mut connection = peer.connect(repo, task, until)?;
    let answer = connection.query_until(
        crate::server::wire::Operation::Read(peer_status(repo, task)),
        until,
    )?;
    let mut detail: TaskDetail = serde_json::from_value(answer.result)?;
    if detail.reading == TaskReading::Here {
        detail.reading = TaskReading::Owner;
        detail.evidence.runs_on = Some(peer.runs_on.clone());
    }
    Ok(detail)
}

/// What `lf task status` still prints here after asking where the Task runs.
pub enum RemoteStatus {
    /// The Machine that runs it answered, or `--json` printed the reading.
    Printed,
    /// It is read here.
    Here,
    /// The claim is remote and its server could not be read.
    Unobserved { runs_on: TaskRunsOn, reason: String },
}

/// `lf task status <issue>` (`--json`, `--subscribe`) for a Task another
/// Machine runs, from that Machine's server.
pub fn print_remote_task_status(
    repo: &Path,
    task: &Task,
    json: bool,
    subscribe: bool,
) -> Result<RemoteStatus> {
    let Some(store) = loopflow_execution::machine::task::read_registry()? else {
        return Ok(RemoteStatus::Here);
    };
    let Some(peer) = TaskPeer::resolve(&store, &task.id)? else {
        return Ok(RemoteStatus::Here);
    };
    if subscribe {
        if peer.registered.is_none() {
            return Ok(RemoteStatus::Here);
        }
        print_remote_readings(
            peer.connect(repo, task, None)?,
            peer_status(repo, task),
            &peer,
        )?;
    } else {
        let detail = match owner_detail(&peer, repo, task) {
            Ok(detail) => detail,
            Err(error) => {
                return Ok(RemoteStatus::Unobserved {
                    runs_on: peer.runs_on,
                    reason: format!("{error:#}"),
                })
            }
        };
        if json {
            print_detail_json(&detail)?;
        } else {
            print_remote_detail(&peer.runs_on, &detail);
        }
    }
    Ok(RemoteStatus::Printed)
}

/// Why this Machine read a Task `runs_on` runs without asking that Machine.
fn unasked(store: &loopflow_storage::sqlite::SqliteStore, runs_on: &TaskRunsOn) -> Result<String> {
    let name = runs_on.machine.name();
    let registered =
        loopflow_execution::store::machines::registered_machine(store, &runs_on.machine)?.is_some();
    Ok(match registered {
        true => format!("this reading does not ask {name}"),
        false => format!("{name} is not registered here"),
    })
}

fn print_remote_detail(runs_on: &TaskRunsOn, detail: &TaskDetail) {
    let task = &detail.task;
    println!("{} · {}", task.title, task.identifier);
    if detail.reading == TaskReading::Owner {
        // A finished Task runs nowhere; its last claim only names who answered.
        match detail
            .evidence
            .lifecycle
            .is_some_and(|state| state.is_terminal())
        {
            true => println!("Read from {}'s server.", runs_on.machine.name()),
            false => println!(
                "{}; read from its server.",
                loopflow_execution::ops::task_ownership::runs_elsewhere(runs_on)
            ),
        }
    }
    if let Some(state) = detail.evidence.lifecycle {
        println!(
            "State: {state}{} · {}",
            detail
                .auto
                .as_ref()
                .map(crate::lf::commands::task_row::auto_phrase)
                .unwrap_or_default(),
            detail.evidence.reason
        );
    } else {
        println!("{}", detail.evidence.reason);
    }
    if let Some(worktree) = &detail.worktree {
        println!("  worktree: {}", worktree.display());
    }
    if let Some(branch) = &detail.branch {
        println!("  branch: {branch}");
    }
    detail.plan.print(task);
    if let Some(graph) = &detail.evidence.position {
        match &graph.step {
            Some(step) => println!("Graph: {} · {step}", graph.name),
            None => println!("Graph: {}", graph.name),
        }
    }
    if let Some(graph) = &detail.graph {
        println!("{}", graph.sentence);
    }
    for session in &detail.sessions {
        println!(
            "  Session: {}  {}  {}",
            session.id,
            session.title,
            session.state.label()
        );
    }
    if let Some(parent) = &detail.parent {
        println!("  parent: {}", parent.work.identifier);
    }
    print_task_children(&detail.children);
    if let Some(pr) = &detail.evidence.pr {
        println!("PR #{}: {}", pr.number, pr.url);
    }
    for process in &detail.graph_processes {
        println!(
            "Graph run {} · {}{}",
            process.id,
            process.name,
            process
                .step
                .as_deref()
                .map(|step| format!(" · {step}"))
                .unwrap_or_default()
        );
    }
    if let Some(next) = &detail.evidence.next {
        println!("Next: {next}");
    }
}

/// The `--subscribe` readings of the Machine's server, one JSON line each.
fn print_remote_readings(
    mut connection: loopflow_execution::machine::client::Connection,
    read: super::read::Read,
    peer: &TaskPeer,
) -> Result<()> {
    use loopflow_execution::{engine::select::select, read_stream};
    use std::io::Write as _;
    use std::sync::atomic::Ordering;
    let selected = read_stream::selected();
    // The peer can report an unobserved Task if its claim changes. Read the
    // source of each frame before projecting the caller's view.
    let peer_paths = selected.clone().map(|mut paths| {
        paths.push("reading.kind".into());
        paths
    });
    let id = connection.subscribe(read, peer_paths)?;
    let owner = serde_json::to_value(TaskReading::Owner)?;
    let runs_on = serde_json::to_value(&peer.runs_on)?;
    // As here, the subscription ends when stdin closes, after its first
    // reading; closing this end of the pipe ends it on the other Machine too.
    let printed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let closed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    {
        let (printed, closed) = (printed.clone(), closed.clone());
        std::thread::spawn(move || {
            let _ = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink());
            closed.store(true, Ordering::SeqCst);
            if printed.load(Ordering::SeqCst) {
                std::process::exit(0);
            }
        });
    }
    let mut stdout = std::io::stdout().lock();
    while let Some(mut frame) = connection.reading(&id)? {
        let body = &mut frame["body"];
        if body.is_object() {
            if body["reading"]["kind"] == "here" {
                body["reading"].clone_from(&owner);
                if let Some(task) = body.get_mut("task") {
                    task["runs_on"].clone_from(&runs_on);
                }
            }
            if let Some(paths) = &selected {
                *body = select(body, paths);
            }
        }
        serde_json::to_writer(&mut stdout, &frame)?;
        if stdout
            .write_all(b"\n")
            .and_then(|()| stdout.flush())
            .is_err()
        {
            break;
        }
        printed.store(true, Ordering::SeqCst);
        if closed.load(Ordering::SeqCst) {
            break;
        }
    }
    Ok(())
}

/// `lf task show <issue> --subscribe`: `lf task show --json` now and each time it
/// changes.
pub fn subscribe_task_pane(
    repo: &Path,
    issue: String,
    transport: loopflow_execution::read_stream::Transport,
) -> Result<Option<loopflow_execution::read_stream::Subscription>> {
    watch_task(repo, issue, transport, |store, status| async move {
        task_pane(&store, status).await
    })
}

fn watch_task<T, F, R>(
    repo: &Path,
    issue: String,
    transport: loopflow_execution::read_stream::Transport,
    reading: F,
) -> Result<Option<loopflow_execution::read_stream::Subscription>>
where
    T: Serialize,
    F: Fn(SharedStore, loopflow_execution::ops::task::TaskStatus) -> R
        + Clone
        + Send
        + Sync
        + 'static,
    R: std::future::Future<Output = Result<T>> + Send,
{
    let repo = repo.to_owned();
    loopflow_execution::read_stream::start(
        loopflow_execution::read_stream::Watch::History,
        TaskStatusArgs { issue },
        move |store, args| {
            let repo = repo.to_owned();
            let reading = reading.clone();
            async move {
                let store = loopflow_execution::read_stream::require_store(store)?;
                let status = loopflow_execution::ops::task::read_task_status(
                    &store,
                    &repo,
                    &args.issue,
                    crate::lf::navigation::command_merges,
                )
                .await?;
                Ok(serde_json::to_value(reading(store, status).await?)?)
            }
        },
        transport,
    )
}

/// Saved plan facts shared by the terminal reading and Desktop pane.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WorkPlan {
    pub links: Vec<loopflow_storage::sqlite::work_tree::WorkLink>,
    pub spend_usd: Option<f64>,
}

impl WorkPlan {
    fn read(store: &loopflow_storage::sqlite::SqliteStore, task: &Task) -> Result<Self> {
        let id = loopflow_model::id::WorkId::parse(task.id.as_str())?;
        Ok(Self {
            links: store.work_links(&id)?,
            spend_usd: store.work_cost(&id)?,
        })
    }

    pub fn print(&self, task: &TaskRow) {
        if let Some(spend) = self.spend_usd {
            println!("Recorded spend: ${spend:.2}");
        }
        if let Some(reason) = &task.end_reason {
            println!("Ended: {reason}");
        }
        if let Some(description) = task
            .description
            .as_ref()
            .filter(|text| !text.is_empty() && text.trim() != task.title.trim())
        {
            println!("{description}");
        }
        for link in &self.links {
            println!(
                "{}:{} {}",
                link.provider,
                link.kind,
                link.url.as_deref().unwrap_or(&link.external_id)
            );
        }
    }
}

/// The full Task reading used by Desktop and terminal Task views, plus the
/// Desktop row that keeps the pane current after the Task leaves the plan.
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct DesktopTaskPane {
    pub task: Option<TaskRow>,
    pub sync: Option<loopflow_storage::planning_sync::TrackerSync>,
    pub tracker_state: loopflow_execution::store::TrackerState,
    pub plan_error: Option<String>,
    pub plan_stale: bool,
    pub execution: Option<loopflow_execution::ops::task::TaskSnapshot>,
    pub ownership: Option<loopflow_model::durable::TaskOwnership>,
    pub overview: Option<loopflow_execution::task_work::TaskOverview>,
    pub graph_processes: Vec<GraphProcessDetail>,
    pub comments: Option<loopflow_model::comment::TaskComments>,
    #[serde(flatten)]
    pub plan: WorkPlan,
    pub row: Option<RoadmapTask>,
    /// The direct tree parent, which may sit above the repository.
    #[serde(deserialize_with = "Option::deserialize")]
    pub parent: Option<RelatedWork>,
    /// The Tasks filed from this one, in filing order.
    pub children: Vec<RelatedWork>,
}

pub(crate) async fn task_pane(
    store: &SharedStore,
    status: loopflow_execution::ops::task::TaskStatus,
) -> Result<DesktopTaskPane> {
    let (task, row, parent, children, plan) = match &status.task {
        Some(task) => {
            let family = task_with_family(store, task).await?;
            let plan = WorkPlan {
                links: family.roadmap.task.links.clone(),
                spend_usd: store.sqlite.work_cost(&WorkId::parse(task.id.as_str())?)?,
            };
            (
                Some(family.roadmap.task.work.clone()),
                Some(family.roadmap),
                family.parent,
                family.children,
                plan,
            )
        }
        None => (
            None,
            None,
            None,
            Vec::new(),
            WorkPlan {
                links: Vec::new(),
                spend_usd: None,
            },
        ),
    };
    Ok(DesktopTaskPane {
        task,
        sync: status.sync,
        tracker_state: status.tracker_state,
        plan_error: status.planning_error,
        plan_stale: status.planning_stale,
        execution: status.execution,
        ownership: status.ownership,
        overview: status.overview,
        graph_processes: status.graph_processes,
        comments: status.comments,
        plan,
        row,
        parent,
        children,
    })
}

/// The rows of `tasks` in the Work projection's shape, as the plan reads
/// them, in one reading.
async fn roadmap_rows(store: &SharedStore, tasks: Vec<&Task>) -> Result<Vec<RoadmapTask>> {
    if tasks.is_empty() {
        return Ok(Vec::new());
    }
    let shared = SharedTaskReads::read(store).await?;
    snapshot_task_details(store, tasks, false, &shared)
}

async fn task_rows(store: &SharedStore, tasks: Vec<&Task>) -> Result<Vec<RelatedWork>> {
    Ok(roadmap_rows(store, tasks)
        .await?
        .iter()
        .map(RelatedWork::from)
        .collect())
}

pub(crate) fn saved_row(
    store: &loopflow_storage::sqlite::SqliteStore,
    id: &str,
) -> Result<TaskRow> {
    store
        .work_by_id(&loopflow_model::id::WorkId::parse(id)?)?
        .map(TaskRow::from)
        .ok_or_else(|| anyhow!("Work {id} is unavailable"))
}

#[derive(Debug)]
pub(crate) struct TaskFamily {
    pub roadmap: RoadmapTask,
    pub parent: Option<RelatedWork>,
    pub children: Vec<RelatedWork>,
}

/// Read the Work, its direct parent, and its children with their execution evidence.
pub(crate) async fn task_with_family(store: &SharedStore, task: &Task) -> Result<TaskFamily> {
    let saved = saved_row(&store.sqlite, task.id.as_str())?;
    let parent_task = match &saved.parent_id {
        Some(parent) => store
            .sqlite
            .task(&loopflow_model::durable::TaskId::from_raw(parent))?,
        None => None,
    };
    let children = store.sqlite.task_children(&task.id)?;
    let tasks = std::iter::once(task)
        .chain(parent_task.iter())
        .chain(&children);
    let mut rows = roadmap_rows(store, tasks.collect()).await?.into_iter();
    let roadmap = rows.next().expect("one Work reads one row");
    let mut family = rows.map(|row| RelatedWork::from(&row));
    let parent = match (parent_task, saved.parent_id) {
        (Some(_), _) => family.next(),
        (None, Some(id)) => Some(RelatedWork {
            work: saved_row(&store.sqlite, &id)?,
            evidence: TaskEvidence {
                lifecycle: None,
                reason: "Work above the repository has no execution state".into(),
                position: None,
                pr: None,
                next: None,
                runs_on: None,
            },
        }),
        (None, None) => None,
    };
    Ok(TaskFamily {
        roadmap,
        parent,
        children: family.collect(),
    })
}

/// `lf task complete --json`: the completed Task and what its completion did
/// with each child. Wire type; no defaults.
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TaskCompleted {
    #[serde(flatten)]
    pub task: Task,
    /// One entry per Task filed from it that was open, in the order the
    /// command prints them.
    pub children: Vec<CompletedChild>,
}

/// One child of a completed Task. Wire type; no defaults.
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct CompletedChild {
    /// The child as it stands now.
    pub task: RelatedWork,
    pub outcome: loopflow_storage::sqlite::children::ChildOutcome,
    /// What becoming done did with its own children.
    pub children: Vec<CompletedChild>,
}

/// Join a completion to the rows its children have now.
pub(crate) fn task_completed(
    completion: loopflow_execution::ops::task::TaskCompletion,
) -> Result<TaskCompleted> {
    use loopflow_storage::sqlite::children::ChildCompletion;

    fn ids<'a>(
        children: &'a [ChildCompletion],
        into: &mut Vec<&'a loopflow_storage::work::task::TaskId>,
    ) {
        for child in children {
            into.push(&child.task.id);
            ids(&child.children, into);
        }
    }
    fn join(
        children: &[ChildCompletion],
        rows: &mut HashMap<String, RelatedWork>,
    ) -> Result<Vec<CompletedChild>> {
        children
            .iter()
            .map(|child| {
                Ok(CompletedChild {
                    task: rows
                        .remove(child.task.id.as_str())
                        .ok_or_else(|| anyhow!("{} has no row", child.task.identifier))?,
                    outcome: child.outcome,
                    children: join(&child.children, rows)?,
                })
            })
            .collect()
    }
    let mut settled = Vec::new();
    ids(&completion.children, &mut settled);
    let mut rows = HashMap::new();
    if !settled.is_empty() {
        loopflow_execution::runtime::block_on(async {
            let store = loopflow_execution::store::read_existing_registry()?
                .map(std::sync::Arc::new)
                .ok_or_else(|| anyhow!("no Loopflow store exists on this Machine"))?;
            // Read after the settlement, so each row shows where its Task stands now.
            let mut tasks = Vec::with_capacity(settled.len());
            for id in settled {
                tasks.extend(store.get_task(id).await?);
            }
            for row in task_rows(&store, tasks.iter().collect()).await? {
                rows.insert(row.work.id.clone(), row);
            }
            anyhow::Ok(())
        })?;
    }
    Ok(TaskCompleted {
        children: join(&completion.children, &mut rows)?,
        task: completion.task,
    })
}

pub fn print_work_plan(task: &Task) -> Result<()> {
    loopflow_execution::runtime::block_on(async {
        let store = loopflow_execution::store::read_existing_registry()?
            .map(Arc::new)
            .ok_or_else(|| anyhow!("no Loopflow store exists on this Machine"))?;
        let family = task_with_family(&store, task).await?;
        if let Some(parent) = family.parent {
            println!("  parent: {}", parent.work.identifier);
        }
        print_task_children(&family.children);
        WorkPlan::read(&store.sqlite, task)?.print(&family.roadmap.task.work);
        Ok(())
    })
}

fn print_task_children(children: &[RelatedWork]) {
    let width = |text: fn(&TaskRow) -> &str| {
        children
            .iter()
            .map(|row| text(&row.work).chars().count())
            .max()
            .unwrap_or(0)
    };
    let (identifier, title) = (width(|row| &row.identifier), width(|row| &row.title));
    for child in children {
        println!(
            "  child: {:identifier$}  {:title$}  {}",
            child.work.identifier,
            child.work.title,
            child.evidence.standing()
        );
    }
}

/// `lf task status --json`.
pub fn print_task_detail(
    status: loopflow_execution::ops::task::TaskStatus,
    unanswered: Option<String>,
) -> Result<()> {
    loopflow_execution::runtime::block_on(async {
        let store = loopflow_execution::store::read_existing_registry()?
            .map(std::sync::Arc::new)
            .ok_or_else(|| anyhow!("no Loopflow store exists on this Machine"))?;
        let detail = task_detail(&store, status, unanswered).await?;
        print_detail_json(&detail)
    })
}

fn print_detail_json(detail: &TaskDetail) -> Result<()> {
    println!(
        "{}",
        serde_json::to_string_pretty(&loopflow_execution::read_stream::selected_answer(detail)?)?
    );
    Ok(())
}

/// `lf --cwd <directory> task status <issue> --json`, read from the store.
pub(crate) fn read_task_detail(
    directory: &Path,
    issue: &str,
    ask_owner: bool,
) -> Result<TaskDetail> {
    let repo = loopflow_execution::ops::task::task_repository(directory, Some(issue))?;
    let store = loopflow_execution::store::read_existing_registry()?
        .map(Arc::new)
        .ok_or_else(|| anyhow!("no Loopflow store exists on this Machine"))?;
    let task = loopflow_execution::ops::task::registered_task(&store.sqlite, &repo, issue)?;
    let mut unanswered = None;
    if ask_owner {
        if let Some(peer) = TaskPeer::resolve(&store.sqlite, &task.id)? {
            match owner_detail(&peer, &repo, &task) {
                Ok(detail) => return Ok(detail),
                Err(error) => unanswered = Some(format!("{error:#}")),
            }
        }
    }
    loopflow_execution::runtime::block_on(async {
        let status = loopflow_execution::ops::task::registered_task_status(
            &store,
            task,
            crate::lf::navigation::command_merges,
        )
        .await?;
        task_detail(&store, status, unanswered).await
    })
}

async fn task_detail(
    store: &SharedStore,
    status: loopflow_execution::ops::task::TaskStatus,
    unanswered: Option<String>,
) -> Result<TaskDetail> {
    let task = status
        .task
        .ok_or_else(|| anyhow!("this Task is not registered in Loopflow"))?;
    let family = task_with_family(store, &task).await?;
    let (overview_sessions, graph) = status
        .overview
        .map(|overview| (overview.sessions, overview.graph))
        .unwrap_or_default();
    let mut sessions = Vec::new();
    for session in overview_sessions {
        if let Some(record) =
            loopflow_execution::ops::human_session::listed(store, session.id.as_str())?
        {
            sessions.push(SessionFacts::of(record));
        }
    }
    let conversation = task_conversation(store, &task.id)?;
    let conversation_id = conversation.as_ref().map(|facts| facts.id.clone());
    if let Some(facts) = conversation {
        if !sessions.iter().any(|session| session.id == facts.id) {
            sessions.insert(0, facts);
        }
    }
    let summary = store.sqlite.task_summary(&task.id)?;
    let mut detail = TaskDetail {
        plan: WorkPlan::read(&store.sqlite, &task)?,
        worktree: task.worktree.clone(),
        branch: status
            .execution
            .as_ref()
            .and_then(|execution| execution.branch.clone()),
        reading: TaskReading::Here,
        summary,
        parent: family.parent,
        children: family.children,
        conversation: conversation_id,
        auto: status
            .execution
            .as_ref()
            .and_then(|execution| execution.auto.clone()),
        stack_parent: status
            .execution
            .and_then(|execution| execution.stack_parent),
        task: family.roadmap.task.work.clone(),
        evidence: TaskEvidence::of(&family.roadmap),
        runtime: family.roadmap.runtime,
        sessions,
        graph,
        graph_processes: status
            .graph_processes
            .into_iter()
            .map(TaskGraphRow::of)
            .collect(),
        comments: status.comments.map(TaskThread::from),
    };
    // A Task another Machine runs is read here only when that Machine is not
    // asked; a move from here that has not arrived is this Machine's to read.
    if let Some(runs_on) =
        detail.evidence.runs_on.as_ref().filter(|_| {
            detail.evidence.lifecycle != Some(TaskState::Moving) || unanswered.is_some()
        })
    {
        let reason = match unanswered {
            Some(reason) => reason,
            None => unasked(&store.sqlite, runs_on)?,
        };
        if detail
            .evidence
            .lifecycle
            .is_none_or(|state| !state.is_terminal())
        {
            detail.evidence.reason = super::task_row::unobserved_reason(runs_on, &reason);
            detail.evidence.lifecycle = None;
            detail.evidence.position = None;
            detail.worktree = None;
            detail.branch = None;
            detail.graph = None;
            detail.runtime = None;
            detail.graph_processes.clear();
            detail.sessions.clear();
            detail.conversation = None;
        }
        detail.reading = TaskReading::Unobserved { reason };
    }
    Ok(detail)
}

/// The Task's conversation, as `lf session list` reads it; `None` before it
/// has one.
fn task_conversation(
    store: &SharedStore,
    task: &loopflow_model::durable::TaskId,
) -> Result<Option<SessionFacts>> {
    let Some(session) =
        store
            .sqlite
            .primary_session(&loopflow_execution::session::PrimaryScope::Task(
                task.clone(),
            ))?
    else {
        return Ok(None);
    };
    Ok(
        loopflow_execution::ops::human_session::listed(store, session.id.as_str())?
            .map(SessionFacts::of),
    )
}

/// `lf task status`'s conversation line for `task`, as the server wrote it;
/// `None` before it has one.
pub fn task_conversation_line(task: &loopflow_model::durable::TaskId) -> Result<Option<String>> {
    let Some(store) = loopflow_execution::store::read_existing_registry()? else {
        return Ok(None);
    };
    Ok(task_conversation(&std::sync::Arc::new(store), task)?.and_then(|facts| facts.status_line))
}

/// A page of closed Work in closing order.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ClosedTaskPageSnapshot {
    pub tasks: Vec<RoadmapTask>,
    pub next: Option<String>,
}

#[derive(Debug, Clone, Copy)]
pub struct ClosedWorkArgs<'a> {
    pub since: Option<&'a str>,
    pub after: Option<&'a str>,
    pub limit: usize,
}

async fn read_work_list(
    store: Option<&SharedStore>,
    repo: &Path,
    args: &TaskListArgs,
    page: Option<ClosedWorkArgs<'_>>,
) -> Result<ClosedTaskPageSnapshot> {
    let mut reading = ClosedTaskPageSnapshot {
        tasks: Vec::new(),
        next: None,
    };
    let Some(store) = store else {
        return Ok(reading);
    };
    let since = page
        .and_then(|page| page.since)
        .map(|since| -> Result<String> {
            let since = loopflow_execution::output::parse_since(since, now())?
                .to_offset(time::UtcOffset::UTC)
                .replace_nanosecond(0)
                .expect("zero nanoseconds are valid");
            Ok(format_time(since).expect("a UTC timestamp formats as RFC 3339"))
        })
        .transpose()?;
    let repo = loopflow_execution::repository::discover(repo)?.to_string();
    let mut entries = store.sqlite.work_list(
        &repo,
        &loopflow_storage::sqlite::children::WorkListQuery {
            scope: args.work.as_deref(),
            text: args.query.as_deref(),
            project: args.project.as_deref(),
            state: args.state.as_deref(),
            named: args.named.unwrap_or(false),
            pinned: args.pinned.unwrap_or(false),
            closed: page.is_some(),
            since: since.as_deref(),
            after: page.and_then(|page| page.after),
            limit: page.map_or(0, |page| page.limit),
        },
    )?;
    if let Some(page) = page.filter(|page| entries.len() > page.limit) {
        entries.truncate(page.limit);
        reading.next = entries.last().map(|task| task.id.to_string());
    }
    let tasks = entries;
    if tasks.is_empty() {
        return Ok(reading);
    }
    let shared = SharedTaskReads::read(store).await?;
    let details = if page.is_some() {
        snapshot_task_details(store, tasks.iter().collect(), false, &shared)?
    } else {
        snapshot_tasks(store, tasks, false, &shared)?
    };
    for row in details {
        if page.is_none()
            && args.state.as_deref().is_some_and(|state| {
                row.lifecycle
                    .observed_here(row.runs_on.is_some())
                    .is_none_or(|observed| observed.label() != state)
            })
        {
            continue;
        }
        reading.tasks.push(row);
    }
    Ok(reading)
}

async fn roadmap_snapshot(
    store: &SharedStore,
    waves: Vec<Wave>,
    include_history: bool,
    task: Option<&str>,
    repo_scope: Option<&Path>,
    evaluation_time: time::OffsetDateTime,
) -> Result<RoadmapSnapshot> {
    // A Wave filter narrows presentation, not repository ownership checks.
    let ownership_waves = if waves.len() == 1 {
        store
            .list_waves(Some(waves[0].repo()))
            .await
            .map_err(|err| anyhow!("failed to read repository Waves: {err}"))?
    } else {
        waves.clone()
    };
    let mut checkouts = Checkouts::default();
    validate_linear_ownership(store, &ownership_waves, &mut checkouts).await?;
    let mut shared = SharedTaskReads::read(store).await?;
    if task.is_none() {
        shared.represented_areas = waves
            .iter()
            .filter(|wave| include_history || !wave.is_retired())
            .map(|wave| wave.id().to_string())
            .collect();
    }
    let repository = repo_scope
        .map(loopflow_execution::repository::discover)
        .transpose()?
        .map(|repo| store.sqlite.repository_id(&repo.to_string()))
        .transpose()?
        .flatten();
    let tasks = if repo_scope.is_some() && repository.is_none() {
        Vec::new()
    } else if let Some(selector) = task {
        // Identifiers may repeat across repositories. Resolve within each owner,
        // including cached repositories whose Git checkout is unavailable.
        let paths: HashSet<_> = match &repository {
            Some(repo) => store.sqlite.repository_path(repo)?.into_iter().collect(),
            None => store
                .sqlite
                .task_identity_candidates(selector)?
                .into_iter()
                .filter_map(|(_, _, repo)| repo)
                .collect(),
        };
        let mut selected = HashSet::new();
        for path in paths {
            selected.extend(loopflow_execution::store::children::resolve_task_id(
                &store.sqlite,
                selector,
                Some(&path),
            )?);
        }
        let mut tasks = Vec::new();
        for id in selected {
            if let Some(task) = store.sqlite.task(&id)? {
                let in_scope = repository
                    .as_ref()
                    .is_none_or(|repo| repo == &task.repository_id);
                if in_scope && !store.sqlite.task_deleted(&task)? {
                    tasks.push(task);
                }
            }
        }
        tasks
    } else {
        store.sqlite.roadmap_work(repository.as_ref())?
    };
    let inventory = snapshot_tasks(store, tasks, false, &shared);
    let tasks: Evidence<RoadmapTask> = Evidence::from_result(inventory.map(|tasks| (tasks, false)));
    let mut roadmaps = Vec::with_capacity(waves.len());
    for wave in &waves {
        // Repository scoping can repair an alias in the registry. Use that
        // refreshed address for Task selection rather than the pre-repair copy.
        let wave = ownership_waves
            .iter()
            .find(|current| current.id() == wave.id())
            .unwrap_or(wave);
        let checkout = wave_repository(wave, &mut checkouts)?;
        let snapshot = snapshot_wave(store, wave, &checkout).await?;
        if !include_history && snapshot.retired_at.is_some() {
            continue;
        }
        if task.is_some()
            && matches!(&tasks, Evidence::Ok { items, .. }
                if !items.iter().any(|task| task.task.area_id.as_deref() == Some(wave.id().as_str())))
        {
            continue;
        }
        roadmaps.push(WaveRoadmap {
            graph: loopflow_execution::work::wave::config::wave_graph(&checkout, wave.slug())?,
            wave: snapshot,
            project: project_planning(store, wave).await,
        });
    }
    roadmaps.sort_by(|a, b| a.wave.name.cmp(&b.wave.name));
    Ok(RoadmapSnapshot {
        generated_at: format_time(evaluation_time).expect("current timestamp formats as RFC 3339"),
        waves: roadmaps,
        tasks,
    })
}

/// What a reading asks once and every Task's detail then shares, so the cost
/// of a plan does not grow by a statement per Task.
#[derive(Debug)]
struct SharedTaskReads {
    machines: Vec<loopflow_model::durable::Machine>,
    local_machine: loopflow_model::durable::MachineId,
    /// The released roadmap presents these areas as Waves, without their Task details.
    represented_areas: HashSet<String>,
    /// One bulk activity and order reading per repository, shared across Waves.
    selections: Mutex<HashMap<loopflow_model::durable::RepositoryId, Arc<TaskSelectionReading>>>,
}

impl SharedTaskReads {
    async fn read(store: &SharedStore) -> Result<Self> {
        let local_machine = store.local_machine().await?.id;
        Ok(Self {
            machines: store.machines().await?,
            local_machine,
            represented_areas: HashSet::new(),
            selections: Default::default(),
        })
    }

    fn selections(
        &self,
        store: &SharedStore,
        repository: &loopflow_model::durable::RepositoryId,
    ) -> Result<Arc<TaskSelectionReading>> {
        let mut selections = self.selections.lock().expect("selection memo poisoned");
        match selections.entry(repository.clone()) {
            std::collections::hash_map::Entry::Occupied(entry) => Ok(entry.get().clone()),
            std::collections::hash_map::Entry::Vacant(entry) => Ok(entry
                .insert(Arc::new(selections::task_selection_reading(
                    &store.sqlite,
                    repository,
                )?))
                .clone()),
        }
    }
}

/// A Wave's open Tasks, in plan order.
async fn wave_tasks(
    store: &SharedStore,
    wave: &Wave,
    probe_pr_empty: bool,
    shared: &SharedTaskReads,
) -> Result<Evidence<RoadmapTask>> {
    let tasks = store.list_open_tasks(Some(wave.id())).await?;
    Ok(Evidence::complete(snapshot_tasks(
        store,
        tasks,
        probe_pr_empty,
        shared,
    )?))
}

fn age_secs(since: &str, now: time::OffsetDateTime) -> Option<i64> {
    let since =
        time::OffsetDateTime::parse(since, &time::format_description::well_known::Rfc3339).ok()?;
    Some((now - since).whole_seconds().max(0))
}

fn now() -> time::OffsetDateTime {
    time::OffsetDateTime::now_utc()
}

// Resolve each recorded repository once per read. Sharing across validation and
// display avoids one Git process per Wave without retaining facts across reads.
/// Checkouts resolved during one reading: each repository address once, and
/// the current directory's checkout once, however many Waves share them.
#[derive(Debug, Default)]
struct Checkouts {
    current: Option<Option<(PathBuf, loopflow_execution::repository::CanonicalRepo)>>,
    repositories: HashMap<String, PathBuf>,
}

fn wave_repository(wave: &Wave, checkouts: &mut Checkouts) -> Result<PathBuf> {
    if let Some(checkout) = checkouts.repositories.get(wave.repo()) {
        return Ok(checkout.clone());
    }
    let checkout = wave_checkout(wave, checkouts)?;
    checkouts
        .repositories
        .insert(wave.repo().to_string(), checkout.clone());
    Ok(checkout)
}

// A registry address identifies the repository, not the checkout's document bytes.
fn wave_checkout(wave: &Wave, checkouts: &mut Checkouts) -> Result<PathBuf> {
    let Ok(main) = loopflow_execution::git::worktrees::main_repo_root(Path::new(wave.repo()))
    else {
        return Ok(PathBuf::from(wave.repo()));
    };
    if checkouts.current.is_none() {
        let current = match loopflow_execution::repo::discover_repo_root(&std::env::current_dir()?)?
        {
            Some(checkout) => {
                let repo = loopflow_execution::repository::discover(&checkout)?;
                Some((checkout, repo))
            }
            None => None,
        };
        checkouts.current = Some(current);
    }
    if let Some(Some((checkout, repo))) = &checkouts.current {
        if main.canonicalize().is_ok_and(|main| main == repo.as_path()) {
            return Ok(checkout.clone());
        }
    }
    Ok(main)
}

/// Read planning and your Machine for the Wave without allocating execution.
async fn snapshot_wave(store: &SharedStore, wave: &Wave, checkout: &Path) -> Result<WaveSnapshot> {
    let repo = wave.repo().to_string();
    let active_tasks = store
        .sqlite
        .open_task_count(wave.id())
        .map_err(|err| anyhow!("failed to count active Tasks: {err}"))?;
    // Only a chosen Machine for the Wave's Tasks is named; unset runs on the reader.
    let (machine_id, source) = store
        .wave_owning_machine(wave.id(), loopflow_model::durable::MachineSetting::Tasks)
        .await
        .map_err(|error| anyhow!("failed to read your Wave Machine: {error}"))?;
    let machine = match source {
        loopflow_execution::durable::OwningMachineSource::ThisMachine => None,
        _ => store
            .machine_by_id(&machine_id)
            .await
            .map_err(|error| anyhow!("failed to read Wave Machine: {error}"))?,
    };
    let status = store
        .work_status(&WorkRef::Wave(wave.id().clone()))
        .await
        .map_err(|error| anyhow!("failed to read Wave Work status: {error}"))?;
    Ok(WaveSnapshot {
        id: wave.id().to_string(),
        name: wave.slug().to_string(),
        status,
        goal: loopflow_execution::work::wave::config::saved_wave_summary(
            &store.sqlite,
            wave,
            checkout,
        )?,
        repo,
        active_tasks,
        created_at: wave.created_at().and_then(format_time),
        parent_wave_id: wave.parent_wave_id().map(ToString::to_string),
        retired_at: wave.retired_at().and_then(format_time),
        superseded_by_wave_id: wave.superseded_by_wave_id().map(ToString::to_string),
        retirement_reason: wave.retirement_reason().map(str::to_string),
        machine,
    })
}

fn snapshot_task_runtime(
    execution: &loopflow_execution::ops::task_execution::TaskExecutionSnapshot,
    task: &Task,
    status: TaskState,
    completion_pending: Option<String>,
    owner: Option<loopflow_model::durable::TaskOwner>,
    provider: Option<String>,
) -> TaskRuntimeSnapshot {
    TaskRuntimeSnapshot {
        work_id: task.id.to_string(),
        reason: if status.is_terminal() {
            status.label().to_string()
        } else {
            execution.reason.clone()
        },
        status,
        completion_pending,
        updated_at: format_time(task.updated_at).unwrap_or_default(),
        provider,
        owner,
    }
}

async fn validate_linear_ownership(
    store: &SharedStore,
    waves: &[Wave],
    checkouts: &mut Checkouts,
) -> Result<()> {
    let mut ownership = HashMap::<PathBuf, Vec<_>>::new();
    for wave in waves {
        let repo = wave_repository(wave, checkouts)?;
        let repo = std::fs::canonicalize(&repo).unwrap_or(repo);
        ownership
            .entry(repo)
            .or_default()
            .push((wave.id(), wave.slug()));
    }
    for (repo, waves) in ownership {
        let expected_team = loopflow_execution::ops::linear::selected_linear_team(&repo)
            .map_err(|error| loopflow_execution::store::StoreError::InvalidData(error.to_string()));
        store
            .sqlite
            .validate_linear_ownership(&waves, expected_team)?;
    }
    Ok(())
}

fn snapshot_tasks(
    store: &SharedStore,
    tasks: Vec<Task>,
    probe_pr_empty: bool,
    shared: &SharedTaskReads,
) -> Result<Vec<RoadmapTask>> {
    let mut details = snapshot_task_details(store, tasks.iter().collect(), probe_pr_empty, shared)?;
    let mut orders = HashMap::new();
    for repository in details
        .iter()
        .map(|task| task.task.repository_id.clone())
        .collect::<HashSet<_>>()
    {
        let id = loopflow_model::durable::RepositoryId::from_raw(repository.as_str());
        orders.insert(repository, shared.selections(store, &id)?);
    }
    let starts = store.sqlite.task_start_times(
        details
            .iter()
            .filter(|task| task.section == TaskSection::Working)
            .map(|task| task.task.id.as_str()),
    )?;
    details.sort_by_cached_key(|task| {
        orders[task.task.repository_id.as_str()].order.key(
            task.task.id.as_str(),
            task.task.rank,
            starts.get(task.task.id.as_str()).copied(),
        )
    });
    Ok(details)
}

/// The details of one reading's Tasks. A bare command reads them as one
/// reading too, so Tasks that share a checkout resolve its settings once.
fn snapshot_task_details(
    store: &SharedStore,
    requests: Vec<&Task>,
    probe_pr_empty: bool,
    shared: &SharedTaskReads,
) -> Result<Vec<RoadmapTask>> {
    loopflow_execution::observe::reading(|| {
        gather_task_details(store, requests, probe_pr_empty, shared)
    })
}

/// Each detail waits on fresh Git observations of its own checkout. Gather
/// them side by side: one after another, those children are most of a
/// roadmap read. Details and the first error keep their request order.
fn gather_task_details(
    store: &SharedStore,
    mut requests: Vec<&Task>,
    probe_pr_empty: bool,
    shared: &SharedTaskReads,
) -> Result<Vec<RoadmapTask>> {
    // `git status` is parallel itself: past four, overlapping children cost
    // more CPU than the wall time they save.
    const MAX_WORKERS: usize = 4;
    let reads = DetailReads::read(store, &mut requests, shared)?;
    let reads = &reads;
    let runtime = tokio::runtime::Handle::current();
    let workers = std::thread::available_parallelism()
        .map_or(1, std::num::NonZero::get)
        .min(MAX_WORKERS)
        .min(requests.len());
    let next = AtomicUsize::new(0);
    let mut details: Vec<_> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                let read = loopflow_execution::observe::inherit(|| {
                    let mut details = Vec::new();
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(task) = requests.get(index) else {
                            return details;
                        };
                        let detail = runtime.block_on(snapshot_task_detail(
                            store,
                            task,
                            probe_pr_empty,
                            reads,
                        ));
                        details.push((index, detail));
                    }
                });
                scope.spawn(read)
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|handle| handle.join().expect("Task detail worker panicked"))
            .collect()
    });
    details.sort_by_key(|(index, _)| *index);
    details.into_iter().map(|(_, detail)| detail).collect()
}

/// Everything the Task details of one reading share: the reading's own
/// reads, the durable facts of exactly these Tasks, and each Task's Workflow.
struct DetailReads<'a> {
    shared: &'a SharedTaskReads,
    selection_readings: HashMap<loopflow_model::durable::RepositoryId, Arc<TaskSelectionReading>>,
    facts: loopflow_storage::sqlite::TaskDetailFacts,
    planning_connections: HashMap<String, bool>,
    /// Each Task's own Workflow, else its Wave's, repository's or the builtin
    /// default, with that source; a default is resolved once per Wave and repository.
    selections: HashMap<
        loopflow_model::durable::TaskId,
        (String, Option<loopflow_execution::config::ConfigSource>),
    >,
    /// Each Task Wave's name, which selects its agent; read once per Wave.
    /// Each repository's checkout, where a Task without a worktree resolves
    /// its agent; read once per repository.
    repositories: HashMap<loopflow_model::durable::RepositoryId, std::path::PathBuf>,
    work_settings:
        HashMap<loopflow_model::durable::TaskId, Vec<loopflow_storage::sqlite::WorkSettings>>,
    /// You in each Task's repository, which recognizes your claims; read once per repository.
    you: HashMap<
        loopflow_model::durable::RepositoryId,
        loopflow_storage::sqlite::task_ownership::You,
    >,
    /// Each Task's latest Graph and what its execution reads, asked once.
    graphs:
        HashMap<loopflow_model::durable::TaskId, loopflow_storage::graph_process::GraphExecution>,
    execution: loopflow_storage::sqlite::GraphExecutionFacts,
}

impl<'a> DetailReads<'a> {
    fn read(
        store: &SharedStore,
        tasks: &mut Vec<&Task>,
        shared: &'a SharedTaskReads,
    ) -> Result<Self> {
        let facts = loopflow_execution::store::ownership::task_detail_facts(
            &store.sqlite,
            tasks,
            crate::lf::navigation::command_merges,
        )?;
        // Do not discover configuration or checkout facts for an area that
        // the Wave inventory already shows. Claimed or finished Work keeps
        // its own row when its lifecycle puts it outside the backlog.
        tasks.retain(|task| {
            if !shared.represented_areas.contains(task.id.as_str())
                || !WorkId::parse(task.id.as_str())
                    .ok()
                    .and_then(|id| facts.work.get(&id))
                    .is_some_and(|work| work.short_name.is_some())
            {
                return true;
            }
            let state = facts
                .states
                .get(&task.id)
                .map(|state| state.lifecycle(task.state.as_deref()));
            let ownership = facts.ownership.get(&task.id);
            let owned = ownership.is_some_and(|ownership| ownership.owner.is_some());
            let remote = ownership
                .is_some_and(|ownership| ownership.runs_on(&shared.local_machine).is_some());
            let held = facts.holds.contains_key(&task.id);
            state.is_none_or(|state| {
                TaskSection::of(state, owned, remote, held) != TaskSection::Backlog
            })
        });
        let mut selection_readings = HashMap::new();
        for repository in tasks
            .iter()
            .map(|task| &task.repository_id)
            .collect::<HashSet<_>>()
        {
            selection_readings.insert(repository.clone(), shared.selections(store, repository)?);
        }
        let mut planning_connections = HashMap::new();
        for open in facts.tracker_actions.values() {
            planning_connections
                .entry(open.repo.clone())
                .or_insert_with(|| loopflow_execution::ops::tracker::connected(&open.repo));
        }
        let ids: Vec<_> = tasks.iter().map(|task| &task.id).collect();
        let work_settings = store.sqlite.work_settings_for(&ids)?;
        let graphs = store.sqlite.latest_task_graphs(&ids)?;
        let execution = store.sqlite.graph_execution_facts(graphs.values(), &ids)?;
        let mut selections = HashMap::new();
        let mut repositories = HashMap::new();
        let mut you = HashMap::new();
        for task in tasks {
            if let std::collections::hash_map::Entry::Vacant(entry) =
                repositories.entry(task.repository_id.clone())
            {
                let repo = loopflow_execution::ops::task::repository_for_task(store, task)?;
                you.insert(
                    task.repository_id.clone(),
                    loopflow_execution::store::ownership::you(
                        &store.sqlite,
                        &task.repository_id,
                        &repo,
                    )?,
                );
                entry.insert(repo);
            }
            let selection = match facts.graph_names.get(&task.id) {
                Some(name) => (name.clone(), None),
                None => {
                    let repo = &repositories[&task.repository_id];
                    let resolved = loopflow_execution::config::resolved_with_work_settings(
                        repo,
                        repo,
                        &work_settings[&task.id],
                    )?;
                    let graph = resolved.settings["graph"]
                        .selected()
                        .expect("built-in Graph");
                    (
                        graph.value.as_str().expect("Graph name").to_owned(),
                        Some(graph.source),
                    )
                }
            };
            selections.insert(task.id.clone(), selection);
        }
        Ok(Self {
            shared,
            selection_readings,
            facts,
            planning_connections,
            selections,
            repositories,
            work_settings,
            you,
            graphs,
            execution,
        })
    }
}

async fn snapshot_task_detail(
    store: &SharedStore,
    task: &Task,
    probe_pr_empty: bool,
    reads: &DetailReads<'_>,
) -> Result<RoadmapTask> {
    let facts = &reads.facts;
    let shared = reads.shared;
    let pr = facts.active_prs.get(&task.id).cloned();
    let active = pr.as_ref().filter(|pr| pr.is_active());
    let observed_at = now();
    let status = *facts
        .states
        .get(&task.id)
        .ok_or_else(|| anyhow!("Task {} has no state", task.id))?;
    let hold = facts.holds.get(&task.id);
    let held = hold.is_some();
    let graph = reads.graphs.get(&task.id);
    let execution = loopflow_execution::ops::task_execution::execution_of_latest_graph(
        &store.sqlite,
        task,
        held,
        graph,
        &reads.execution,
    )?;
    let pending = facts
        .completion_pending
        .get(&task.id)
        .map(|reason| loopflow_execution::ops::task::completion_pending_text(task, reason));
    let ownership = facts.ownership.get(&task.id);
    let owner = ownership.and_then(|ownership| ownership.owner.clone());
    let runs_on = ownership.and_then(|ownership| ownership.runs_on(&shared.local_machine));
    // A Task another Machine runs has no checkout here; one left from before
    // it moved is history, never its workspace or its progress.
    let moved;
    let task = match &runs_on {
        Some(_) => {
            moved = Task {
                worktree: None,
                ..task.clone()
            };
            &moved
        }
        None => task,
    };
    let repo = reads
        .repositories
        .get(&task.repository_id)
        .ok_or_else(|| anyhow!("Task {} has no repository reading", task.id))?;
    let agent = loopflow_execution::config::resolved_with_work_settings(
        task.worktree.as_deref().unwrap_or(repo),
        repo,
        &reads.work_settings[&task.id],
    )
    .and_then(|settings| loopflow_execution::config::Agent::parse(settings.config.agent()?));
    let provider = agent
        .as_ref()
        .ok()
        .map(|agent| agent.harness.as_str().to_owned());
    let runtime = snapshot_task_runtime(&execution, task, status, pending, owner, provider);
    let reference = task_reference(
        facts
            .links
            .get(&task.id)
            .ok_or_else(|| anyhow!("Task {} has no links read", task.id))?,
        task,
        &shared.machines,
        &shared.local_machine,
    );
    let tracker_state = facts
        .tracker_states
        .get(&task.id)
        .cloned()
        .ok_or_else(|| anyhow!("Task {} has no tracker state", task.id))?;
    let latest_event = facts.latest_events.get(&task.id);
    let worktree_blocker =
        loopflow_execution::ops::task::task_worktree_blocker_after(task, latest_event)?;
    let launch_refusal = if worktree_blocker.is_none() {
        agent
            .err()
            .filter(|error| {
                task.worktree.is_some()
                    && !matches!(error, loopflow_execution::error::LoadError::AgentSelection)
            })
            .map(|error| error.to_string())
            .or_else(|| {
                loopflow_execution::ops::task::task_event_process_refusal(latest_event)
                    .map(str::to_string)
            })
            .or_else(|| {
                matches!(
                    tracker_state.state,
                    loopflow_execution::store::PlanningState::Invalid
                        | loopflow_execution::store::PlanningState::Removed
                )
                .then(|| {
                    format!(
                        "Task planning has invalidation or removal evidence; run `lf work sync {}`",
                        task.identifier
                    )
                })
            })
    } else {
        None
    };
    let open_children = facts.open_children.get(&task.id).copied().unwrap_or(0);
    let at_end = facts
        .steps
        .get(&task.id)
        .is_some_and(|step| step == loopflow_execution::task_graph::END);
    // An open Task another Machine runs moves there; this Machine's execution
    // records are what it left behind.
    let lifecycle = status.lifecycle(task.state.as_deref());
    let observed = lifecycle.observed_here(runs_on.is_some());
    let elsewhere = runs_on.as_ref().filter(|_| observed.is_none());
    let sentence;
    let breakpoint = match facts.breakpoints.get(&task.id) {
        Some((step, raw))
            if observed == Some(TaskState::Active)
                && matches!(
                    execution.state,
                    TaskExecutionState::Idle | TaskExecutionState::Blocked
                ) =>
        {
            let arrival: loopflow_execution::store::task_work::BreakpointArrival =
                serde_json::from_str(raw)?;
            sentence = loopflow_execution::task_graph::breakpoint_sentence(step, &arrival);
            let review = BreakpointActionEvidence {
                blocked: arrival.blocked_reason().is_some(),
                sentence: &sentence,
            };
            review
                .owns_execution(execution.state)
                .then_some((arrival.id, review))
        }
        _ => None,
    };
    let finished = loopflow_execution::ops::task_actions::Finished::of(
        status,
        pr.as_ref().map(TaskPr::phase),
        at_end,
        breakpoint.is_some(),
    );
    let conducting = finished
        .filter(|_| {
            !held
                && elsewhere.is_none()
                && open_children > 0
                && execution.state != TaskExecutionState::Running
        })
        .map(|finished| finished.reason(open_children));
    let run_control = loopflow_execution::ops::task_run::task_run_control(
        &loopflow_execution::ops::task_run::TaskRunEvidence {
            status,
            held,
            running_step: execution
                .step
                .as_deref()
                .filter(|_| execution.state == TaskExecutionState::Running),
            pause_cleanup: hold.copied().flatten(),
            // Shared completion withdraws an unstarted Task, never moves its Graph.
            plan_terminal_reason: loopflow_execution::linear::terminal_reason(
                task.state.as_deref(),
            )
            .filter(|_| matches!(status, TaskState::Unstarted)),
            worktree_blocker: worktree_blocker
                .as_ref()
                .map(|blocker| blocker.reason.as_str()),
            launch_refusal: launch_refusal.as_deref(),
        },
    );
    let hold_reason = held.then(|| {
        run_control
            .unavailable
            .clone()
            .unwrap_or_else(|| paused_task_reason(&task.identifier, at_end))
    });
    let next_move = if let Some(runs_on) = elsewhere {
        NextMove {
            owner: NextMoveOwner::Work,
            reason: loopflow_execution::ops::task_ownership::runs_elsewhere(runs_on),
        }
    } else if let Some(reason) = &hold_reason {
        NextMove {
            owner: NextMoveOwner::User,
            reason: reason.clone(),
        }
    } else if unassigned(&runtime) {
        NextMove {
            owner: NextMoveOwner::User,
            reason: "Unassigned; nothing moves it until `lf work claim` or `lf work run`".into(),
        }
    } else if let Some((_, review)) = &breakpoint {
        NextMove {
            owner: NextMoveOwner::User,
            reason: review.sentence.to_owned(),
        }
    } else if execution.state != TaskExecutionState::Idle && !runtime.status.is_terminal() {
        NextMove {
            owner: NextMoveOwner::Work,
            reason: execution.reason.clone(),
        }
    } else if let Some(reason) = conducting.clone() {
        NextMove {
            owner: NextMoveOwner::Work,
            reason,
        }
    } else if let Some(finished) = finished {
        NextMove {
            owner: NextMoveOwner::Work,
            reason: finished.reason(open_children),
        }
    } else {
        next_move_for_task(
            &runtime.status.work_status(),
            active.map(TaskPr::phase),
            active
                .filter(|pr| pr.phase() == PrPhase::Open)
                .map(|pr| pr.presentation().is_some()),
            active.and_then(|pr| pr.fresh_ci()),
            active.and_then(TaskPr::merge_request),
            launch_refusal.as_deref(),
        )
    };
    let local_progress = task_local_progress(
        Some(task),
        Some(&runtime),
        pr.as_ref(),
        worktree_blocker.as_ref(),
    );
    let completion_refusal = if runtime.status != TaskState::Abandoned {
        loopflow_execution::ops::task::completion_refusal(pr.as_ref(), &task.identifier)
    } else {
        None
    };
    let run_refusal = worktree_blocker
        .as_ref()
        .map(|blocker| blocker.reason.clone());
    let predecessor_phase = task
        .parent_pr_id
        .as_ref()
        .and_then(|parent_id| facts.parent_prs.get(parent_id))
        .map(TaskPr::phase);
    let action_evidence = TaskActionEvidence {
        hold_reason: hold_reason.as_deref(),
        status: runtime.status,
        execution: Some(&execution),
        latest_pr_phase: pr.as_ref().map(TaskPr::phase),
        latest_pr_merge_request: pr.as_ref().and_then(TaskPr::merge_request),
        latest_pr_presentation_current: pr
            .as_ref()
            .filter(|pr| pr.phase() == PrPhase::Open)
            .map(|pr| pr.presentation().is_some()),
        at_end,
        breakpoint: breakpoint.as_ref().map(|(_, review)| *review),
        open_children,
        completion_refusal: completion_refusal.as_deref(),
        run_refusal: run_refusal.as_deref(),
        ci: active.and_then(|pr| pr.fresh_ci()),
        predecessor_phase,
        launch_refusal: launch_refusal.as_deref(),
    };
    let condition = derive_task_condition(
        Some(&runtime),
        &next_move,
        local_progress,
        Some(&action_evidence),
        Some(&execution),
        observed_at,
    );
    let actions = if elsewhere.is_some() {
        TaskActionModel {
            recommended: Some(TaskAction::NoAction),
            reason: next_move.reason.clone(),
        }
    } else {
        derive_task_actions(&action_evidence)
    };
    let (graph_name, graph_source) = reads
        .selections
        .get(&task.id)
        .cloned()
        .ok_or_else(|| anyhow!("Task {} has no graph", task.id))?;
    let work_id = WorkId::parse(task.id.as_str())?;
    let work = facts
        .work
        .get(&work_id)
        .ok_or_else(|| anyhow!("Work {work_id} is unavailable"))?;
    let section = match TaskSection::of(lifecycle, runtime.owner.is_some(), runs_on.is_some(), held)
    {
        TaskSection::Backlog if work.short_name.is_some() => TaskSection::Area,
        section => section,
    };
    let owned_by_you = runtime.owner.as_ref().is_some_and(|holder| {
        reads
            .you
            .get(&task.repository_id)
            .is_some_and(|you| you.holds(holder))
    });
    Ok(RoadmapTask {
        task: task_summary(
            task,
            work,
            facts.work_links.get(&work_id).cloned().unwrap_or_default(),
            facts
                .tracker_actions
                .get(&task.id)
                .map(|open| open.clone().status(reads.planning_connections[&open.repo]))
                .ok_or_else(|| anyhow!("Task {} has no tracker actions read", task.id))?,
            tracker_state,
            facts
                .repository_paths
                .get(&task.repository_id)
                .cloned()
                .ok_or_else(|| anyhow!("Task {} repository is unavailable", task.id))?,
        ),
        reference,
        lifecycle,
        working_group: facts.working_groups.get(&task.id).map(|group| {
            if breakpoint.is_some() {
                loopflow_storage::execution::WorkingGroup::Active
            } else {
                *group
            }
        }),
        selection_states: task_selection_states(
            observed,
            section,
            runtime.owner.is_some() || pr.as_ref().is_some_and(|pr| pr.publication.is_some()),
            facts.auto.get(&task.id).copied(),
            breakpoint.is_some(),
            reads.selection_readings[&task.repository_id]
                .activity
                .get(&task.id),
        ),
        runtime: Some(runtime),
        next_move,
        condition,
        actions,
        graph_name: Some(graph_name),
        graph_source,
        latest_graph_process: graph.map(|graph| {
            graph.detail(loopflow_storage::sqlite::entry_of(
                graph,
                task.wave_id.clone(),
            ))
        }),
        execution: Some(execution),
        run_control,
        breakpoint_arrival: breakpoint.map(|(arrival, _)| arrival),
        pr: pr.as_ref().map(|pr| {
            let empty = (probe_pr_empty && pr.is_active())
                .then(|| task_pr_empty(task, pr))
                .flatten();
            PrSnapshot::new(pr, empty)
        }),
        section,
        owned_by_you,
        runs_on,
        step: facts.steps.get(&task.id).cloned(),
        finished,
        conducting,
    })
}

fn task_local_progress(
    task: Option<&Task>,
    runtime: Option<&TaskRuntimeSnapshot>,
    pr: Option<&TaskPr>,
    worktree_blocker: Option<&loopflow_execution::ops::task::TaskWorktreeBlocker>,
) -> LocalProgressEvidence {
    let Some(worktree) = task.and_then(|task| task.worktree.as_deref()) else {
        return LocalProgressEvidence {
            state: LocalProgressEvidenceState::NotApplicable,
            unsettled: Some(false),
            dirty: None,
            authored_commits: None,
            recovery_required: None,
            reason: None,
        };
    };
    let status = runtime
        .map(|runtime| runtime.status.work_status())
        .expect("Task runtime exists when the durable Task exists");
    let unsettled_branch =
        pr.is_some_and(TaskPr::is_active) || (pr.is_none() && !work_status_is_terminal(&status));
    inspect_task_local_progress(
        &status,
        worktree,
        task.filter(|_| unsettled_branch)
            .map(|task| task.base_commit.as_str()),
        worktree_blocker,
    )
}

fn inspect_task_local_progress(
    status: &WorkStatus,
    worktree: &Path,
    active_pr_base: Option<&str>,
    worktree_blocker: Option<&loopflow_execution::ops::task::TaskWorktreeBlocker>,
) -> LocalProgressEvidence {
    let recovery_required = Some(false);
    if let Some(blocker) = worktree_blocker {
        return LocalProgressEvidence {
            state: LocalProgressEvidenceState::Missing,
            unsettled: Some(!blocker.initializing),
            dirty: None,
            authored_commits: None,
            recovery_required: Some(!blocker.initializing),
            reason: Some(blocker.reason.clone()),
        };
    }
    if !loopflow_execution::observe::exists(worktree) {
        if work_status_is_terminal(status) && active_pr_base.is_none() {
            return LocalProgressEvidence {
                state: LocalProgressEvidenceState::NotApplicable,
                unsettled: Some(false),
                dirty: None,
                authored_commits: None,
                recovery_required: Some(false),
                reason: Some("terminal Task delivery is settled; no worktree remains".into()),
            };
        }
        return LocalProgressEvidence {
            state: LocalProgressEvidenceState::Missing,
            unsettled: Some(true),
            dirty: None,
            authored_commits: None,
            recovery_required: Some(true),
            reason: Some(format!("Task worktree is missing: {}", worktree.display())),
        };
    }
    let dirty = match loopflow_execution::git::is_clean(worktree) {
        Ok(clean) => !clean,
        Err(error) => {
            return LocalProgressEvidence {
                state: LocalProgressEvidenceState::Unavailable,
                unsettled: None,
                dirty: None,
                authored_commits: None,
                recovery_required,
                reason: Some(format!("failed to inspect Task worktree: {error}")),
            }
        }
    };
    let authored_commits = match active_pr_base {
        Some(base) => match loopflow_execution::git::rev_parse(worktree, "HEAD") {
            Ok(head) => Some(head != base),
            Err(error) => {
                return LocalProgressEvidence {
                    state: LocalProgressEvidenceState::Unavailable,
                    unsettled: dirty.then_some(true),
                    dirty: Some(dirty),
                    authored_commits: None,
                    recovery_required,
                    reason: Some(format!("failed to inspect Task HEAD: {error}")),
                }
            }
        },
        // Merged or abandoned PR history is settled delivery. With no active
        // PR only new dirty changes can still require local recovery.
        None => Some(false),
    };
    let unsettled = match recovery_required {
        Some(recovery) => Some(dirty || authored_commits == Some(true) || recovery),
        None if dirty || authored_commits == Some(true) => Some(true),
        None => None,
    };
    LocalProgressEvidence {
        state: LocalProgressEvidenceState::Observed,
        unsettled,
        dirty: Some(dirty),
        authored_commits,
        recovery_required,
        reason: None,
    }
}

fn derive_task_condition(
    runtime: Option<&TaskRuntimeSnapshot>,
    next_move: &NextMove,
    local_progress: LocalProgressEvidence,
    action_evidence: Option<&TaskActionEvidence>,
    execution: Option<&TaskExecutionSnapshot>,
    observed_at: time::OffsetDateTime,
) -> TaskConditionSnapshot {
    // A removed historical checkout does not reopen settled work.
    let unresolved_execution = runtime.is_some_and(|runtime| {
        (runtime.owner.is_some() && !runtime.status.is_terminal())
            || action_evidence.is_some_and(|evidence| evidence.completion_refusal.is_some())
            || execution.is_some_and(|execution| {
                execution.state != TaskExecutionState::Idle
                    && !(runtime.status.is_terminal()
                        && execution.state == TaskExecutionState::Blocked)
            })
            || (local_progress.state == LocalProgressEvidenceState::Observed
                && local_progress.unsettled == Some(true))
    });
    let active_pr_phase = action_evidence
        .and_then(|e| e.latest_pr_phase)
        .filter(|phase| phase.is_active());
    let launch_blocked = action_evidence.is_some_and(|evidence| evidence.launch_refusal.is_some());
    let delivery_owned_by_active_pr = local_progress.dirty == Some(false)
        && local_progress.recovery_required == Some(false)
        && local_progress.authored_commits == Some(true)
        && matches!(active_pr_phase, Some(PrPhase::Open | PrPhase::Publishing));
    let breakpoint = action_evidence.and_then(|evidence| evidence.breakpoint);
    // Settled work keeps its retained history without asking anyone to act.
    let settled = runtime
        .map(|runtime| runtime.status)
        .filter(|status| status.is_terminal() && !unresolved_execution);
    let held = action_evidence.is_some_and(|evidence| evidence.hold_reason.is_some());
    let (state, reason) = if held {
        (TaskConditionState::Clear, next_move.reason.clone())
    } else if let Some(status) = settled {
        let reason = match status {
            TaskState::Abandoned => "Task is abandoned",
            _ => "Task is complete",
        };
        (TaskConditionState::Clear, reason.to_string())
    } else if let Some(execution) = action_evidence.and_then(TaskActionEvidence::pending_execution)
    {
        let state = match execution.state {
            TaskExecutionState::Starting
            | TaskExecutionState::Running
            | TaskExecutionState::Waiting => TaskConditionState::Clear,
            TaskExecutionState::Blocked | TaskExecutionState::Stalled => {
                TaskConditionState::Blocked
            }
            TaskExecutionState::Unknown => TaskConditionState::Unknown,
            TaskExecutionState::Idle => unreachable!("idle execution uses local progress"),
        };
        (state, execution.reason.clone())
    } else if launch_blocked {
        (TaskConditionState::Blocked, next_move.reason.clone())
    } else if let Some(breakpoint) = breakpoint {
        (
            if breakpoint.blocked {
                TaskConditionState::Blocked
            } else {
                TaskConditionState::Waiting
            },
            breakpoint.sentence.to_owned(),
        )
    } else if local_progress.state == LocalProgressEvidenceState::Missing
        && local_progress.recovery_required == Some(false)
    {
        (
            TaskConditionState::Clear,
            local_progress
                .reason
                .clone()
                .unwrap_or_else(|| "Task worktree is initializing".into()),
        )
    } else if local_progress.unsettled == Some(true) && !delivery_owned_by_active_pr {
        let reason = if local_progress.dirty == Some(true) {
            "Task has uncommitted work".to_string()
        } else if local_progress.authored_commits == Some(true) {
            match active_pr_phase {
                Some(PrPhase::Open) | Some(PrPhase::Publishing) => next_move.reason.clone(),
                _ => "Task has unsettled commits".to_string(),
            }
        } else if let Some(reason) = &local_progress.reason {
            reason.clone()
        } else {
            "local Task progress requires recovery".to_string()
        };
        (TaskConditionState::Blocked, reason)
    } else if local_progress.unsettled.is_none() {
        (
            TaskConditionState::Unknown,
            local_progress
                .reason
                .clone()
                .unwrap_or_else(|| "local Task progress is unavailable".into()),
        )
    } else if next_move.owner != NextMoveOwner::Work {
        (TaskConditionState::Waiting, next_move.reason.clone())
    } else {
        (TaskConditionState::Clear, next_move.reason.clone())
    };
    TaskConditionSnapshot {
        state,
        reason,
        observed_at: format_time(observed_at)
            .expect("Task condition observation time formats as RFC 3339"),
        evidence_age_secs: runtime.and_then(|runtime| age_secs(&runtime.updated_at, observed_at)),
        local_progress,
        unresolved_execution,
    }
}

/// A checkout left here after a move is absent from the Task's workspace.
fn task_reference(
    links: &TaskPlanLinks,
    task: &Task,
    machines: &[loopflow_model::durable::Machine],
    local_machine: &loopflow_model::durable::MachineId,
) -> TaskReferenceSnapshot {
    let workspace = task.worktree.as_ref().map(|task_worktree| {
        let branch = Some(task.branch.clone());
        // A removed checkout has no root to resolve.
        let worktree = if loopflow_execution::observe::is_dir(task_worktree) {
            loopflow_execution::git::worktree_root(task_worktree)
                .ok()
                .and_then(|root| root.canonicalize().ok())
                .unwrap_or_else(|| task_worktree.clone())
        } else {
            task_worktree.clone()
        };
        TaskWorktreeSnapshot {
            machine_label: machines
                .iter()
                .find(|machine| &machine.id == local_machine)
                .and_then(|machine| machine.label.clone()),
            machine_id: Some(local_machine.clone()),
            slug: task.workspace_slug.clone(),
            branch,
            base_commit: task.base_commit.clone(),
            worktree: worktree.display().to_string(),
            local_exists: loopflow_execution::observe::try_exists(&worktree).ok(),
        }
    });
    TaskReferenceSnapshot {
        issue_url: links.issue_url.clone(),
        pull_request: links.pull_request.clone(),
        workspace,
    }
}

fn task_pr_empty(task: &Task, pr: &TaskPr) -> Option<bool> {
    let worktree = task.worktree.as_ref()?;
    if !loopflow_execution::observe::exists(worktree) {
        return None;
    }
    let clean = loopflow_execution::git::is_clean(worktree).ok()?;
    if !clean {
        return Some(false);
    }
    let head = loopflow_execution::git::rev_parse(worktree, "HEAD").ok()?;
    Some(head == pr.base_commit)
}

fn task_summary(
    task: &Task,
    work: &WorkRow,
    links: Vec<WorkLink>,
    sync: loopflow_storage::planning_sync::TrackerSync,
    tracker_state: loopflow_execution::store::TrackerState,
    repo: String,
) -> TaskSummary {
    TaskSummary {
        work: TaskRow::from(work.clone()),
        repository_id: task.repository_id.to_string(),
        repo,
        area_id: task.wave_id.as_ref().map(ToString::to_string),
        rank_area_id: work.area_id.as_ref().map(ToString::to_string),
        links,
        tracker_state,
        due_date: task.due_date.clone(),
        sync,
        tracker_id: task.tracker_id.as_ref().map(|id| id.as_str().to_string()),
        rank: task.rank,
        assignee: task.assignee.clone(),
    }
}

fn next_move_for_task(
    status: &WorkStatus,
    pr_phase: Option<PrPhase>,
    pr_presentation_current: Option<bool>,
    ci: Option<&CiObservation>,
    merge: Option<&PrMergeRequest>,
    launch_refusal: Option<&str>,
) -> NextMove {
    if let Some(reason) = launch_refusal.filter(|_| !work_status_is_terminal(status)) {
        return NextMove {
            owner: NextMoveOwner::User,
            reason: reason.to_string(),
        };
    }
    if pr_phase == Some(PrPhase::Open) {
        if pr_presentation_current == Some(false) {
            return NextMove {
                owner: NextMoveOwner::OtherWork,
                reason: "refresh reviewer-facing PR copy for the current head before settlement"
                    .to_string(),
            };
        }
        if let Some(ci) = ci {
            let repairable_failure = ci.state == CiState::Failing;
            if repairable_failure {
                return NextMove {
                    owner: NextMoveOwner::Ci,
                    reason: ci_failure_reason(ci),
                };
            }
        }
        if let Some(request) = merge {
            if ci.is_none_or(|ci| ci.state == CiState::Pending) {
                return NextMove {
                    owner: NextMoveOwner::Ci,
                    reason: "required checks have not passed for the requested merge".to_string(),
                };
            }
            let short = request.head_sha.chars().take(12).collect::<String>();
            return match request.mode {
                PrMergeMode::User => NextMove {
                    owner: NextMoveOwner::User,
                    reason: format!("merge pull request head {short} on GitHub"),
                },
                PrMergeMode::Auto => NextMove {
                    owner: NextMoveOwner::External,
                    reason: format!("GitHub auto-merge is settling head {short}"),
                },
            };
        }
        return NextMove {
            owner: NextMoveOwner::OtherWork,
            reason: "PR is published but settlement is not armed with `lf land`".to_string(),
        };
    }
    let owner = NextMoveOwner::OtherWork;
    NextMove {
        owner,
        reason: status.reason().to_string(),
    }
}

fn format_time(ts: time::OffsetDateTime) -> Option<String> {
    ts.format(&time::format_description::well_known::Rfc3339)
        .ok()
}

fn work_status_is_terminal(status: &WorkStatus) -> bool {
    matches!(status, WorkStatus::Done | WorkStatus::Abandoned)
}

fn print_wave_heading(wave: &WaveSnapshot) {
    let colors = Colors::default();
    println!(
        "{bold}{name}{reset}  {status}",
        bold = colors.bold,
        reset = colors.reset,
        name = wave.name,
        status = if wave.retired_at.is_some() {
            "removed"
        } else {
            wave.status.label()
        },
    );
    if let Some(removed_at) = &wave.retired_at {
        println!("  removed at {removed_at}");
    }
    if let Some(successor) = &wave.superseded_by_wave_id {
        println!("  superseded by {successor}");
    }
}

/// One rendered roadmap line, section already decided. Project-loop rows and
/// Task rows share the shape so a section prints them together.
struct RoadmapRow {
    section: TaskSection,
    id: String,
    issue_url: Option<String>,
    title: String,
    rank: Option<u32>,
    age_secs: Option<i64>,
    owner: String,
    next: NextMoveOwner,
    pr: Option<String>,
    workspace: Option<String>,
    condition: Option<TaskConditionState>,
    reason: String,
}

fn task_condition_label(state: TaskConditionState) -> &'static str {
    match state {
        TaskConditionState::Waiting => "waiting",
        TaskConditionState::Blocked => "blocked",
        TaskConditionState::Clear => "clear",
        TaskConditionState::Unknown => "unknown",
    }
}

fn task_roadmap_row(task: &RoadmapTask, now: time::OffsetDateTime) -> RoadmapRow {
    RoadmapRow {
        section: task.section,
        id: task.task.identifier.clone(),
        issue_url: task.reference.issue_url.clone(),
        title: task.task.title.clone(),
        rank: (task.task.rank != u32::MAX).then_some(task.task.rank),
        age_secs: task
            .runtime
            .as_ref()
            .and_then(|runtime| age_secs(&runtime.updated_at, now)),
        owner: owner_text(task.runtime.as_ref()).to_string(),
        next: task.next_move.owner,
        pr: task.pr.as_ref().map(pr_label),
        workspace: task
            .reference
            .workspace
            .as_ref()
            .map(|workspace| workspace.slug.clone()),
        condition: Some(task.condition.state),
        reason: std::iter::once(
            task.conducting
                .clone()
                .unwrap_or_else(|| task.condition.reason.clone()),
        )
        .chain(task.task.sync.lines())
        .collect::<Vec<_>>()
        .join(" · "),
    }
}

fn pr_label(pr: &PrSnapshot) -> String {
    match pr
        .publication
        .as_ref()
        .and_then(|publication| publication.github.as_ref())
    {
        Some(github) => format!("#{}:{}", github.number, pr.slug),
        None => format!("pr:{}", pr.slug),
    }
}

/// Render a fixed-width Task identifier. Terminals that support OSC 8 get the
/// identifier itself as the link; redirected output stays plain and stable.
fn task_identifier_label(
    identifier: &str,
    issue_url: Option<&str>,
    width: usize,
    hyperlinks: bool,
) -> String {
    let label = format!("{:<width$}", truncate(identifier, width));
    let Some(url) = issue_url.filter(|url| {
        (url.starts_with("https://") || url.starts_with("http://"))
            && !url.chars().any(char::is_control)
    }) else {
        return label;
    };
    if !hyperlinks {
        return label;
    }
    format!("\x1b]8;;{url}\x1b\\{label}\x1b]8;;\x1b\\")
}

fn section_label(section: TaskSection) -> &'static str {
    match section {
        TaskSection::Area => "AREAS",
        TaskSection::Backlog => "BACKLOG",
        TaskSection::Working => "WORKING",
        TaskSection::Done => "DONE",
        TaskSection::Abandoned => "ABANDONED",
    }
}

fn task_hierarchy<'a>(
    tasks: impl IntoIterator<Item = &'a RoadmapTask>,
) -> Vec<(&'a RoadmapTask, usize, TaskSection)> {
    let tasks: Vec<_> = tasks.into_iter().collect();
    let open: HashSet<_> = tasks
        .iter()
        .filter(|task| !task.lifecycle.is_terminal())
        .map(|task| task.task.id.as_str())
        .collect();
    task_hierarchy_by(tasks, |task| {
        task.task
            .parent_id
            .as_deref()
            .filter(|id| open.contains(id))
    })
}

fn task_hierarchy_by<'a>(
    tasks: impl IntoIterator<Item = &'a RoadmapTask>,
    parent: impl Fn(&'a RoadmapTask) -> Option<&'a str>,
) -> Vec<(&'a RoadmapTask, usize, TaskSection)> {
    let mut children = HashMap::<_, Vec<_>>::new();
    let mut roots = Vec::new();
    for task in tasks {
        if let Some(parent) = parent(task) {
            children.entry(parent).or_default().push(task);
        } else {
            roots.push((task, 0, task.section));
        }
    }
    let mut ordered = Vec::new();
    let mut stack: Vec<_> = roots.into_iter().rev().collect();
    while let Some((task, depth, section)) = stack.pop() {
        ordered.push((task, depth, section));
        if let Some(children) = children.remove(task.task.id.as_str()) {
            stack.extend(
                children
                    .into_iter()
                    .rev()
                    .map(|child| (child, depth + 1, section)),
            );
        }
    }
    ordered
}

fn print_roadmap(roadmap: &RoadmapSnapshot) {
    if roadmap.waves.is_empty() {
        println!("No waves in the registry.");
        return;
    }
    let now = now();
    for wave in &roadmap.waves {
        print_wave_heading(&wave.wave);
        print_project(&wave.project);
        let tasks = match roadmap.wave_tasks(wave) {
            Evidence::Unavailable { reason } => {
                println!("  tasks unavailable: {reason}");
                continue;
            }
            Evidence::Ok { items, .. } => items,
        };
        let rows: Vec<_> = task_hierarchy(tasks)
            .into_iter()
            .map(|(task, depth, section)| (task_roadmap_row(task, now), depth, section))
            .collect();
        if rows.is_empty() {
            println!("  (no plan rows)");
            continue;
        }
        // Wide enough for an unnamed owner's email key.
        let owner_width = rows
            .iter()
            .map(|(row, _, _)| row.owner.chars().count())
            .max()
            .unwrap_or(0)
            .clamp(12, 32);
        for section in [
            TaskSection::Working,
            TaskSection::Backlog,
            TaskSection::Done,
            TaskSection::Abandoned,
        ] {
            let in_section: Vec<_> = rows
                .iter()
                .filter(|(_, _, root)| *root == section)
                .collect();
            if in_section.is_empty() {
                continue;
            }
            println!("  {}", section_label(section));
            for (row, depth, _) in in_section {
                let indent = "  ".repeat(*depth);
                let nested_section = if row.section == section {
                    String::new()
                } else {
                    format!(" · {}", section_label(row.section))
                };
                println!(
                    "    {indent}{id}  {rank:>4}  {owner:<owner_width$}  next:{next:<8}  {age:>5}  {condition:<7}  {workspace:<20}  {pr:<24}  {title}{nested_section}",
                    id = task_identifier_label(
                        &row.id,
                        row.issue_url.as_deref(),
                        12,
                        std::io::stdout().is_terminal(),
                    ),
                    rank = row
                        .rank
                        .map(|r| r.to_string())
                        .unwrap_or_else(|| "-".into()),
                    owner = truncate(&row.owner, owner_width),
                    next = owner_label(&row.next),
                    age = row
                        .age_secs
                        .map(format_age)
                        .unwrap_or_else(|| "-".to_string()),
                    condition = row
                        .condition
                        .map(task_condition_label)
                        .unwrap_or("-"),
                    workspace = truncate(row.workspace.as_deref().unwrap_or("-"), 20),
                    pr = truncate(row.pr.as_deref().unwrap_or("-"), 24),
                    title = truncate(&row.title, 36),
                );
                println!("      {indent}{}", row.reason);
            }
        }
    }
}

/// A started Task nobody owns: nothing moves it until someone claims it.
fn unassigned(runtime: &TaskRuntimeSnapshot) -> bool {
    runtime.owner.is_none()
        && !runtime.status.is_terminal()
        && runtime.status != TaskState::Unstarted
}

/// Who owns a Task, for text lists: their name, else their key, or "—".
fn owner_text(runtime: Option<&TaskRuntimeSnapshot>) -> &str {
    match runtime.and_then(|runtime| runtime.owner.as_ref()) {
        Some(owner) => owner.who(),
        None => "—",
    }
}

fn owner_label(owner: &NextMoveOwner) -> &'static str {
    match owner {
        NextMoveOwner::User => "user",
        NextMoveOwner::Work | NextMoveOwner::OtherWork => "work",
        NextMoveOwner::Ci => "ci",
        NextMoveOwner::External => "external",
    }
}

fn format_age(secs: i64) -> String {
    let secs = secs.max(0);
    if secs >= 86_400 {
        format!("{}d", secs / 86_400)
    } else if secs >= 3600 {
        format!("{}h", secs / 3600)
    } else if secs >= 60 {
        format!("{}m", secs / 60)
    } else {
        format!("{secs}s")
    }
}

fn truncate(value: &str, width: usize) -> String {
    if value.chars().count() <= width {
        return value.to_string();
    }
    let head: String = value.chars().take(width.saturating_sub(1)).collect();
    format!("{head}\u{2026}")
}

#[cfg(test)]
mod tests {
    use loopflow_execution::process::attachment;

    fn owned() -> loopflow_model::durable::TaskOwner {
        loopflow_model::durable::TaskOwner {
            person: Some("Jack Heart".into()),
            person_key: Some("jack@loopflow.studio".into()),
            person_id: None,
            machine: loopflow_model::durable::MachineRef {
                id: None,
                label: None,
            },
        }
    }

    use crate::test_linear_input::SeedLinear;
    use std::sync::Arc;
    use time::OffsetDateTime;

    use super::{
        derive_task_condition, next_move_for_task, LocalProgressEvidence,
        LocalProgressEvidenceState, NextMove, NextMoveOwner, TaskConditionState,
        TaskRuntimeSnapshot,
    };
    use loopflow_execution::durable::{TaskSection, TaskState};
    use loopflow_execution::ops::task_actions::TaskActionEvidence;
    use loopflow_execution::ops::task_execution::{TaskExecutionSnapshot, TaskExecutionState};
    use loopflow_execution::work::wave::Wave;
    use loopflow_model::durable::WorkStatus;
    use loopflow_storage::work::task::{
        CiObservation, CiState, PrMergeMode, PrMergeRequest, PrPhase,
    };

    #[tokio::test]
    async fn task_concepts_share_lifecycle_activity_membership_and_order() {
        use loopflow_execution::store::selections;
        use loopflow_model::durable::RepositoryId;
        use loopflow_model::program_status::{Records, Report, State};
        use loopflow_storage::work::selection::{Selection, SelectionState};
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("registry.db");
        let store = Arc::new(
            loopflow_execution::store::open_ephemeral_store(
                &loopflow_execution::store::StorageConfig::sqlite(database.clone()),
            )
            .await
            .unwrap(),
        );
        let db = rusqlite::Connection::open(&database).unwrap();
        db.execute_batch(include_str!(
            "../../../../loopflow-execution/tests/fixtures/saved_selection_work.sql"
        ))
        .unwrap();
        let repo = RepositoryId::parse("repo_11111111111111111111111111111111").unwrap();
        let active = "task_22222222222222222222222222222222";
        let other = "task_11111111111111111111111111111111";
        let graph =
            loopflow_execution::task_graph::CapturedGraph::load("feature", directory.path())
                .unwrap()
                .unwrap();
        db.execute(
            "INSERT INTO task_graphs(task_id,graph,step,updated_at) VALUES(?1,?2,'demo',1)",
            rusqlite::params![active, serde_json::to_string(&graph).unwrap()],
        )
        .unwrap();
        db.execute_batch(include_str!("../../../tests/fixtures/task_concepts.sql"))
            .unwrap();
        for (id, bound, cwd, scope) in [
            ("bound", Some(active), "/elsewhere", None),
            ("checkout", Some(active), "/repo/fix-2/nested", None),
            ("unknown", None, "/repo/fix-2", None),
            (
                "repository",
                Some(active),
                "/repo/fix-2",
                Some("repository"),
            ),
            ("wave", Some(active), "/repo/fix-2", Some("wave")),
        ] {
            store
                .sqlite
                .test_session(id, &loopflow_execution::session_record::new_artifact_key());
            db.execute(
                "UPDATE agent_sessions SET repo='/repo',task_id=?2,cwd=?3,primary_scope=?4,
                wave_id='11111111-1111-1111-1111-111111111111' WHERE id=?1",
                rusqlite::params![id, bound, cwd, scope],
            )
            .unwrap();
        }
        fn read<'a>(
            store: &'a loopflow_execution::store::SharedStore,
            name: &'a str,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = serde_json::Value> + 'a>> {
            Box::pin(async move {
                let shared = super::SharedTaskReads::read(store).await.unwrap();
                let tasks = super::snapshot_tasks(
                    store,
                    store.list_tasks(None).await.unwrap(),
                    false,
                    &shared,
                )
                .unwrap();
                let sessions = loopflow_execution::ops::human_session::list(
                    store,
                    &loopflow_execution::session::SessionFilter {
                        repo: Some("/repo".into()),
                        limit: 0,
                        after: Some(String::new()),
                        ..Default::default()
                    },
                )
                .await
                .unwrap();
                serde_json::json!({"name":name,"tasks":tasks,"sessions":sessions})
            })
        }
        let initial = read(&store, "owned_unknown").await;
        let initial_task = initial["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["task"]["id"] == active)
            .unwrap();
        assert_eq!(initial_task["lifecycle"], "active");
        assert_eq!(initial_task["section"], "working");
        assert!(!initial_task["selection_states"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s == "busy" || s == "available"));
        let sessions = initial["sessions"].as_array().unwrap();
        for id in ["bound", "checkout"] {
            let session = sessions.iter().find(|s| s["id"] == id).unwrap();
            assert_eq!(session["task_ids"], serde_json::json!([active]));
        }
        // Membership is the recorded Task; a directory inside a checkout adds none.
        for id in ["unknown", "repository", "wave"] {
            assert_eq!(
                sessions.iter().find(|s| s["id"] == id).unwrap()["task_ids"],
                serde_json::json!([])
            );
        }
        db.execute(
            "INSERT INTO workspaces(work_id,path,repo_id) VALUES(?1,'/repo/fix-1',(SELECT repository_id FROM tasks WHERE id=?1))",
            [other],
        )
        .unwrap();
        let attachment = attachment::claim_session_attachment(
            &store.sqlite,
            "bound",
            None,
            &store.sqlite.test_lf_process(),
        )
        .unwrap();
        store
            .sqlite
            .record_agent_process_identity(
                "bound",
                &attachment,
                std::process::id(),
                loopflow_execution::process::os_process::process_started_at(std::process::id())
                    .unwrap()
                    .unwrap(),
            )
            .unwrap();
        store
            .sqlite
            .begin_program_status("bound", Some(&attachment.agent_process_id), "concepts")
            .unwrap();
        let report = |state| Report {
            state,
            id: Some(format!("{state:?}").to_lowercase()),
            kind: None,
            progress: None,
            app: None,
            title: None,
            msg: None,
        };
        let report_states = |sequence, states: &[State]| {
            store
                .sqlite
                .record_program_status(
                    "bound",
                    Some(&attachment.agent_process_id),
                    "concepts",
                    sequence,
                    &Records {
                        seen: true,
                        records: states.iter().copied().map(report).collect(),
                    },
                )
                .unwrap();
        };
        let check_order = |frame: &serde_json::Value, expected: [&str; 2]| {
            let working: Vec<_> = frame["tasks"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|task| task["section"] == "working")
                .map(|task| task["task"]["id"].as_str().unwrap())
                .collect();
            assert_eq!(working, expected, "roadmap {}", frame["name"]);
            let plans = selections::selection_plans(
                &store.sqlite,
                &repo,
                crate::lf::navigation::command_merges,
            )
            .unwrap();
            for id in [
                "repository-default",
                "wave-default:11111111-1111-1111-1111-111111111111",
            ] {
                let plan = plans.iter().find(|p| p.selection.id.0 == id).unwrap();
                assert_eq!(plan.resolution.task_ids(), expected, "{id}");
            }
            let phone = selections::all_view_plans(
                &store.sqlite,
                Some("kind:task state:working"),
                &["/repo".into()],
                crate::lf::navigation::command_merges,
            )
            .unwrap();
            assert_eq!(phone.len(), 1);
            assert_eq!(phone[0].resolution.task_ids(), expected);
        };
        let check_filters = |available: &[&str], busy: &[&str]| {
            for (query, expected) in [("state:available", available), ("state:busy", busy)] {
                let plan = selections::view_plan(
                    &store.sqlite,
                    &repo,
                    Some(query),
                    crate::lf::navigation::command_merges,
                )
                .unwrap();
                assert_eq!(plan.resolution.task_ids(), expected, "{query}");
            }
        };

        report_states(1, &[State::Idle]);
        let owned_available = read(&store, "owned_available").await;
        check_order(&owned_available, [other, active]);
        check_filters(&[active], &[]);

        report_states(2, &[State::Done, State::Working]);
        let owned_working = read(&store, "owned_working").await;
        check_order(&owned_working, [other, active]);
        check_filters(&[], &[active]);

        report_states(3, &[State::Idle]);
        check_order(&read(&store, "hand_back").await, [other, active]);
        check_filters(&[active], &[]);

        store
            .sqlite
            .reorder_working_task(&repo, active, other, None)
            .unwrap();
        check_order(&read(&store, "after_drag").await, [active, other]);
        report_states(4, &[State::Done, State::Working]);
        db.execute_batch(include_str!(
            "../../../tests/fixtures/task_concepts_unassigned.sql"
        ))
        .unwrap();
        let working = read(&store, "unassigned_working").await;
        let task = working["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["task"]["id"] == active)
            .unwrap();
        assert_eq!(task["task"]["id"], active);
        assert_eq!(task["lifecycle"], "active");
        assert_eq!(task["section"], "backlog");
        assert_eq!(task["runtime"]["owner"], serde_json::Value::Null);
        assert!(task["selection_states"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s == "busy"));
        assert_eq!(
            loopflow_execution::store::selections::resolve_selection(
                &store.sqlite,
                &repo,
                &Selection::parse("state:busy", None).unwrap()
            )
            .unwrap()
            .task_ids(),
            [active]
        );
        db.execute("INSERT INTO task_ownership(id,task_id,kind,person,machine_id,at,ordered_at,writer_machine_id,written_here)
            VALUES('own_55555555555555555555555555555555',?1,'recorded',NULL,NULL,3,3000,(SELECT id FROM machines WHERE is_local=1),1)", [active]).unwrap();
        report_states(5, &[State::Blocked, State::Working]);
        let available = read(&store, "reclaimed_available_and_busy").await;
        let states: std::collections::BTreeSet<SelectionState> =
            serde_json::from_value(available["tasks"][0]["selection_states"].clone()).unwrap();
        assert!(states.contains(&SelectionState::Available));
        assert!(states.contains(&SelectionState::Busy));
        for query in ["state:busy", "state:available", "state:blocked"] {
            assert_eq!(
                loopflow_execution::store::selections::resolve_selection(
                    &store.sqlite,
                    &repo,
                    &Selection::parse(query, None).unwrap()
                )
                .unwrap()
                .task_ids(),
                [active]
            );
        }
        report_states(6, &[State::Working]);
        check_order(&read(&store, "busy_after_drag").await, [active, other]);
        report_states(7, &[State::Done]);
        check_filters(&[active], &[]);
        report_states(8, &[State::Working, State::Idle]);
        check_filters(&[active], &[active]);
        report_states(9, &[State::Working, State::Error]);
        check_filters(&[], &[active]);
        let errors = selections::view_plan(
            &store.sqlite,
            &repo,
            Some("state:error"),
            crate::lf::navigation::command_merges,
        )
        .unwrap();
        assert_eq!(errors.resolution.task_ids(), [active]);
        assert!(errors
            .resolution
            .attention
            .contains(&errors.resolution.members[0].work));
        for id in [active, other] {
            db.execute(
                "INSERT INTO task_auto(task_id,state,set_at,set_by) VALUES(?1,'on',1,json_object('kind','person','name','Ada'))",
                [id],
            ).unwrap();
        }
        db.execute("INSERT INTO task_pauses(task_id,paused_at,paused_by) VALUES(?1,1,json_object('kind','person','name','Ada'))", [other]).unwrap();
        let grouped = read(&store, "shipping_and_paused").await;
        check_order(&grouped, [active, other]);
        let plan = selections::view_plan(
            &store.sqlite,
            &repo,
            Some("kind:task state:working"),
            crate::lf::navigation::command_merges,
        )
        .unwrap();
        for (id, group) in [(active, "shipping"), (other, "active")] {
            let row = grouped["tasks"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["task"]["id"] == id)
                .unwrap();
            assert_eq!(row["working_group"], group);
            let tile = plan
                .contents
                .iter()
                .find(|tile| tile.work.id == id)
                .unwrap();
            assert_eq!(
                serde_json::to_value(tile.working_group).unwrap(),
                row["working_group"]
            );
        }
        report_states(10, &[State::Blocked, State::Working]);
        let fixture =
            serde_json::json!([initial, owned_available, owned_working, working, available]);
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/dto/task_concepts.json");
        if std::env::var_os("UPDATE_TASK_CONCEPT_FIXTURE").is_some() {
            std::fs::write(
                &path,
                format!("{}\n", serde_json::to_string_pretty(&fixture).unwrap()),
            )
            .unwrap();
        }
        let saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        // Compare stable concepts only; process IDs and reading timestamps vary.
        fn concepts(value: &serde_json::Value) -> Vec<serde_json::Value> {
            value
                .as_array()
                .unwrap()
                .iter()
                .map(|phase| {
                    let tasks = phase["tasks"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|task| {
                            serde_json::json!({
                                "id": task["task"]["id"],
                                "lifecycle": task["lifecycle"],
                                "section": task["section"],
                                "working_group": task["working_group"],
                                "states": task["selection_states"],
                                "runtime": task["runtime"]["status"],
                                "owner": task["runtime"]["owner"],
                            })
                        })
                        .collect::<Vec<_>>();
                    let sessions = phase["sessions"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|session| serde_json::json!({"id": session["id"], "tasks": session["task_ids"]}))
                        .collect::<Vec<_>>();
                    serde_json::json!({"name": phase["name"], "tasks": tasks, "sessions": sessions})
                })
                .collect()
        }
        assert_eq!(concepts(&fixture), concepts(&saved));
    }

    #[tokio::test]
    async fn task_reference_names_only_this_machines_checkout() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("registry.db");
        let store = Arc::new(
            loopflow_execution::store::open_ephemeral_store(
                &loopflow_execution::store::StorageConfig::sqlite(database.clone()),
            )
            .await
            .unwrap(),
        );
        let wave = Wave::new(
            loopflow_model::id::WaveId::new(),
            "product".into(),
            directory.path().display().to_string(),
        );
        store.create_wave(&wave).await.unwrap();
        store
            .seed_inventory(
                crate::test_linear_input::InventoryFixture {
                    wave_id: wave.id().clone(),
                    synced_at: 1,
                    snapshot: crate::test_linear_input::task_history_inventory(),
                },
                None,
            )
            .await
            .unwrap();
        let task = store.list_tasks(Some(wave.id())).await.unwrap().remove(0);
        let peer = loopflow_model::durable::MachineId::new();
        store
            .add_machine(&peer, "build-server.invalid", "build-server")
            .await
            .unwrap();
        let shared = super::SharedTaskReads::read(&store).await.unwrap();
        let reads = super::DetailReads::read(&store, &mut vec![&task], &shared).unwrap();
        let detail = super::snapshot_task_detail(&store, &task, false, &reads)
            .await
            .unwrap();
        assert!(detail.reference.workspace.is_none());

        let db = rusqlite::Connection::open(&database).unwrap();
        db.execute(
            "INSERT INTO workspaces(work_id,path,repo_id) VALUES(?1,'/local/checkout',(SELECT repository_id FROM tasks WHERE id=?1))",
            [task.id.as_str()],
        )
        .unwrap();
        let task = store.get_task(&task.id).await.unwrap().unwrap();
        let shared = super::SharedTaskReads::read(&store).await.unwrap();
        let reads = super::DetailReads::read(&store, &mut vec![&task], &shared).unwrap();
        let detail = super::snapshot_task_detail(&store, &task, false, &reads)
            .await
            .unwrap();
        let workspace = detail.reference.workspace.unwrap();
        assert_eq!(
            workspace.machine_id,
            Some(store.local_machine().await.unwrap().id)
        );
        assert_eq!(workspace.worktree, "/local/checkout");
        assert_eq!(workspace.local_exists, Some(false));
        assert_ne!(
            detail.condition.local_progress.state,
            super::LocalProgressEvidenceState::NotApplicable
        );

        db.execute(
            "INSERT INTO task_ownership(id,task_id,kind,machine_id,at,ordered_at,writer_machine_id,written_here)
             VALUES('own_55555555555555555555555555555555',?1,'claim',?2,1,1000,?2,0)",
            [task.id.as_str(), peer.as_str()],
        )
        .unwrap();
        let reads = super::DetailReads::read(&store, &mut vec![&task], &shared).unwrap();
        let detail = super::snapshot_task_detail(&store, &task, false, &reads)
            .await
            .unwrap();
        assert_eq!(
            detail.runtime.unwrap().owner.unwrap().machine.id,
            Some(peer)
        );
        assert!(detail.reference.workspace.is_none());
        // The checkout left here is not the Task's progress either.
        assert_eq!(
            detail.condition.local_progress.state,
            super::LocalProgressEvidenceState::NotApplicable
        );
    }

    #[tokio::test]
    async fn task_history_preserves_canceled_inventory_without_admitting_execution() {
        let directory = tempfile::tempdir().unwrap();
        let store = Arc::new(
            loopflow_execution::store::open_ephemeral_store(
                &loopflow_execution::store::StorageConfig::sqlite(
                    directory.path().join("registry.db"),
                ),
            )
            .await
            .unwrap(),
        );
        let wave = Wave::new(
            loopflow_model::id::WaveId::new(),
            "product".into(),
            directory.path().display().to_string(),
        );
        store.create_wave(&wave).await.unwrap();
        let planning = crate::test_linear_input::task_history_inventory();
        store
            .seed_inventory(
                crate::test_linear_input::InventoryFixture {
                    wave_id: wave.id().clone(),
                    synced_at: 1,
                    snapshot: planning.clone(),
                },
                None,
            )
            .await
            .unwrap();
        let details = super::snapshot_tasks(
            &store,
            store.list_tasks(Some(wave.id())).await.unwrap(),
            false,
            &super::SharedTaskReads::read(&store).await.unwrap(),
        )
        .unwrap();
        assert_eq!(details.len(), planning.items.len());
        for detail in &details {
            let item = planning
                .items
                .iter()
                .find(|item| Some(item.id.as_str()) == detail.task.tracker_id.as_deref())
                .unwrap();
            assert_eq!(detail.task.status, item.state);
            assert_eq!(
                detail.task.ended_at,
                item.completed_at
                    .as_deref()
                    .map(|at| time::OffsetDateTime::parse(
                        at,
                        &time::format_description::well_known::Rfc3339
                    )
                    .unwrap()
                    .unix_timestamp())
            );
            let terminal =
                loopflow_execution::linear::terminal_reason(detail.task.status.as_deref());
            assert_eq!(
                matches!(detail.section, TaskSection::Done | TaskSection::Abandoned),
                terminal.is_some()
            );
            if terminal.is_some() {
                assert!(detail.run_control.unavailable.is_some());
            }
        }
    }

    #[test]
    fn repository_resolution_preserves_aliases_missing_paths_and_fresh_reads() {
        let first = loopflow_test_support::TestRepo::new();
        let second = loopflow_test_support::TestRepo::new();
        let directory = tempfile::tempdir().unwrap();
        let alias = directory.path().join("repo");
        let wave = Wave::new(
            loopflow_model::id::WaveId::new(),
            "proof".into(),
            alias.display().to_string(),
        );
        let resolve = || super::wave_repository(&wave, &mut Default::default()).unwrap();
        assert_eq!(resolve(), alias);
        std::os::unix::fs::symlink(first.path(), &alias).unwrap();
        assert_eq!(resolve(), first.path().canonicalize().unwrap());
        std::fs::remove_file(&alias).unwrap();
        std::os::unix::fs::symlink(second.path(), &alias).unwrap();
        assert_eq!(resolve(), second.path().canonicalize().unwrap());
    }

    #[tokio::test]
    async fn local_ownership_read_does_not_require_repository_files() {
        let directory = tempfile::tempdir().unwrap();
        let store = Arc::new(
            loopflow_execution::store::open_ephemeral_store(
                &loopflow_execution::store::StorageConfig::sqlite(
                    directory.path().join("registry.db"),
                ),
            )
            .await
            .unwrap(),
        );
        let wave = Wave::new(
            loopflow_model::id::WaveId::new(),
            "local".into(),
            directory
                .path()
                .join("missing-checkout")
                .display()
                .to_string(),
        );
        store.create_wave(&wave).await.unwrap();
        super::validate_linear_ownership(&store, &[wave], &mut Default::default())
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn portfolio_ownership_is_scoped_to_repository() {
        let _machine = loopflow_execution::journal::TestLedgerGuard::new();
        let directory = tempfile::tempdir().unwrap();
        let store = loopflow_execution::store::open_ephemeral_store(
            &loopflow_execution::store::StorageConfig::sqlite(directory.path().join("registry.db")),
        )
        .await
        .unwrap();
        let store = Arc::new(store);
        let mut waves = Vec::new();
        for (name, repository) in [("ear", "first"), ("ear", "second"), ("duplicate", "first")] {
            std::fs::create_dir_all(directory.path().join(repository)).unwrap();
            let wave = Wave::new(
                loopflow_model::id::WaveId::new(),
                name.into(),
                directory.path().join(repository).display().to_string(),
            );
            store.create_wave(&wave).await.unwrap();
            store
                .seed_inventory(
                    crate::test_linear_input::InventoryFixture {
                        wave_id: wave.id().clone(),
                        synced_at: 2,
                        snapshot: serde_json::from_value(serde_json::json!({"project":{
                    "id":format!("{repository}-{name}"), "slug":name, "name":name,
                    "summary":"", "workflow":"feature", "status":"started", "team_ids":["team"]
                }, "items":[]}))
                        .unwrap(),
                    },
                    None,
                )
                .await
                .unwrap();
            waves.push(wave);
        }
        // Each Wave's Project links its own tracker Project, across repositories too.
        super::validate_linear_ownership(&store, &waves, &mut Default::default())
            .await
            .unwrap();
        // A malformed Wave must not hide a readable sibling or its local Work.
        rusqlite::Connection::open(directory.path().join("registry.db"))
            .unwrap()
            .execute(
                "UPDATE tracker_projects SET team_ids='not-json' WHERE id='first-ear'",
                [],
            )
            .unwrap();
        super::validate_linear_ownership(&store, &waves, &mut Default::default())
            .await
            .unwrap();
        assert!(store
            .sqlite
            .project_of_wave(waves[0].id())
            .unwrap()
            .is_some());
    }

    #[tokio::test]
    async fn project_deletion_stays_absent_from_wave_and_roadmap_planning() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("registry.db");
        let store = Arc::new(
            loopflow_execution::store::open_ephemeral_store(
                &loopflow_execution::store::StorageConfig::sqlite(database.clone()),
            )
            .await
            .unwrap(),
        );
        let wave = Wave::new(
            loopflow_model::id::WaveId::new(),
            "product".into(),
            directory.path().display().to_string(),
        );
        store.create_wave(&wave).await.unwrap();
        let mut item = loopflow_storage::planning::TrackerItem {
            branch_name: None,
            revision: None,
            id: "removed".into(),
            identifier: "FIX-1".into(),
            url: None,
            name: "Untouched backlog".into(),
            description: String::new(),
            rank: 1,
            completed: false,
            completed_at: None,
            due_date: None,
            state: Some("unstarted".into()),
            project_id: Some("current".into()),
            team_id: Some("team".into()),
            assignee: None,
            parent_id: None,
            parent_observed: true,
        };
        let mut items = vec![item.clone()];
        item.id = "started".into();
        item.identifier = "FIX-2".into();
        item.state = Some("started".into());
        items.push(item);
        let snapshot = crate::test_linear_input::InventoryFixture {
            wave_id: wave.id().clone(),
            synced_at: 1,
            snapshot: serde_json::from_value(serde_json::json!({"project":{
                "id":"current", "slug":"current", "name":"Current project", "summary":"",
                "workflow":"feature", "status":"started", "team_ids":["team"]
            }, "items":items}))
            .unwrap(),
        };
        store.seed_inventory(snapshot.clone(), None).await.unwrap();
        // Old applied abandonment receipts do not imply native deletion.
        let shared = super::SharedTaskReads::read(&store).await.unwrap();
        let before = super::wave_tasks(&store, &wave, false, &shared)
            .await
            .unwrap();
        assert!(matches!(before, super::Evidence::Ok { items, .. } if items.len() == 2));
        let removed = store.get_task_by_issue("FIX-1").await.unwrap().unwrap();
        store.sqlite.delete_task(&removed.id).unwrap();
        store.seed_inventory(snapshot, None).await.unwrap();
        let reopened = Arc::new(
            loopflow_execution::store::open_ephemeral_store(
                &loopflow_execution::store::StorageConfig::sqlite(database.clone()),
            )
            .await
            .unwrap(),
        );
        let detail = super::wave_tasks(&reopened, &wave, false, &shared)
            .await
            .unwrap();
        let super::Evidence::Ok { items, .. } = detail else {
            panic!("planning unavailable");
        };
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].task.tracker_id.as_deref(), Some("started"));
    }

    #[tokio::test]
    async fn wave_reads_owned_plan_and_preserves_invalid_provider_evidence() {
        let directory = tempfile::tempdir().unwrap();
        let store = Arc::new(
            loopflow_execution::store::open_ephemeral_store(
                &loopflow_execution::store::StorageConfig::sqlite(
                    directory.path().join("registry.db"),
                ),
            )
            .await
            .unwrap(),
        );
        let wave = Wave::new(
            loopflow_model::id::WaveId::new(),
            "product".into(),
            directory.path().display().to_string(),
        );
        store.create_wave(&wave).await.unwrap();
        // The Wave's own Project, linked to nothing yet.
        assert!(matches!(
            super::project_planning(&store, &wave).await,
            super::Reading::Ok { value: Some(project) } if project.tracker_id.is_none()
        ));
        store.seed_inventory(crate::test_linear_input::InventoryFixture {
            wave_id: wave.id().clone(), synced_at: 2,
            snapshot: serde_json::from_value(serde_json::json!({"project":{
                "id":"999bdbdd-c045-41a6-8ffc-a97c4a40b0b3", "slug":"first", "name":"First project", "summary":"",
                "workflow":"feature", "status":"started", "team_ids":["team"]
            }, "items":[]})).unwrap(),
        }, None).await.unwrap();
        let super::Reading::Ok {
            value: Some(project),
        } = super::project_planning(&store, &wave).await
        else {
            panic!("Project plan unavailable");
        };
        assert_eq!(project.name, "First project");
        assert_eq!(project.status, loopflow_model::plan::ProjectStatus::Started);
        // Invalid provider evidence cannot erase the owned plan.
        rusqlite::Connection::open(directory.path().join("registry.db"))
            .unwrap()
            .execute("UPDATE tracker_projects SET team_ids='not-json'", [])
            .unwrap();
        let super::Reading::Ok {
            value: Some(project),
        } = super::project_planning(&store, &wave).await
        else {
            panic!("saved Project plan unavailable");
        };
        assert_eq!(project.name, "First project");
        assert_eq!(project.status, loopflow_model::plan::ProjectStatus::Started);
    }

    #[test]
    fn invalid_task_lifecycle_makes_the_user_the_next_owner() {
        let next = next_move_for_task(
            &WorkStatus::Ready,
            Some(PrPhase::Merged),
            None,
            None,
            None,
            Some("abandon INT-10 and start a replacement Task"),
        );

        assert_eq!(next.owner, NextMoveOwner::User);
        assert_eq!(next.reason, "abandon INT-10 and start a replacement Task");
    }

    #[test]
    fn a_finished_task_stays_current_only_while_execution_is_unresolved() {
        let unresolved = |status, execution: Option<&TaskExecutionSnapshot>, state, unsettled| {
            let runtime = TaskRuntimeSnapshot {
                work_id: "task-1".to_string(),
                status,
                reason: "settled".to_string(),
                updated_at: "2026-07-21T00:00:00Z".to_string(),
                provider: Some("codex".to_string()),
                owner: Some(owned()),
                completion_pending: None,
            };
            derive_task_condition(
                Some(&runtime),
                &NextMove {
                    owner: NextMoveOwner::Work,
                    reason: "settled".to_string(),
                },
                LocalProgressEvidence {
                    state,
                    unsettled: Some(unsettled),
                    dirty: None,
                    authored_commits: None,
                    recovery_required: Some(unsettled),
                    reason: None,
                },
                None,
                execution,
                OffsetDateTime::now_utc(),
            )
            .unresolved_execution
        };
        let review = Some(TaskExecutionSnapshot {
            state: TaskExecutionState::Blocked,
            reason: "Release target is unavailable".into(),
            step: None,
            captured: None,
            died: None,
            outlook: None,
        });
        let none = None;
        let missing = LocalProgressEvidenceState::Missing;
        // A removed checkout alone does not reopen settled work.
        assert!(!unresolved(TaskState::Done, none, missing, true));
        assert!(unresolved(TaskState::Moving, none, missing, true));
        // Blocked describes a stopped failed Graph, not a live Process. Later
        // Task completion must not make that retained history current forever.
        assert!(!unresolved(
            TaskState::Done,
            review.as_ref(),
            missing,
            false
        ));
        assert!(unresolved(
            TaskState::Moving,
            review.as_ref(),
            missing,
            false
        ));
        for state in [
            TaskExecutionState::Starting,
            TaskExecutionState::Running,
            TaskExecutionState::Stalled,
            TaskExecutionState::Unknown,
        ] {
            let execution = TaskExecutionSnapshot {
                state,
                reason: "Process evidence remains unresolved".into(),
                step: None,
                captured: None,
                died: None,
                outlook: None,
            };
            assert!(unresolved(
                TaskState::Done,
                Some(&execution),
                missing,
                false
            ));
        }
        assert!(unresolved(
            TaskState::Done,
            none,
            LocalProgressEvidenceState::Observed,
            true
        ));
    }

    #[test]
    fn task_condition_distinguishes_clear_work_from_external_waits() {
        let runtime = TaskRuntimeSnapshot {
            work_id: "task-1".to_string(),
            status: TaskState::Moving,
            reason: "ready".to_string(),
            updated_at: "2026-07-21T00:00:00Z".to_string(),
            provider: Some("codex".to_string()),
            owner: Some(owned()),
            completion_pending: None,
        };
        let next_move = NextMove {
            owner: NextMoveOwner::Work,
            reason: "Task is ready".to_string(),
        };
        let evidence = || LocalProgressEvidence {
            state: LocalProgressEvidenceState::Observed,
            unsettled: Some(false),
            dirty: Some(false),
            authored_commits: Some(false),
            recovery_required: Some(false),
            reason: None,
        };

        let advisory = derive_task_condition(
            Some(&runtime),
            &next_move,
            evidence(),
            None,
            None,
            OffsetDateTime::now_utc(),
        );
        assert_eq!(advisory.state, TaskConditionState::Clear);

        let delegated = derive_task_condition(
            Some(&runtime),
            &NextMove {
                owner: NextMoveOwner::OtherWork,
                reason: "Waiting for Project selection".to_string(),
            },
            evidence(),
            None,
            None,
            OffsetDateTime::now_utc(),
        );
        assert_eq!(delegated.state, TaskConditionState::Waiting);
        assert_eq!(delegated.reason, "Waiting for Project selection");

        let user_handoff = derive_task_condition(
            Some(&runtime),
            &NextMove {
                owner: NextMoveOwner::User,
                reason: "Merge the pull request".to_string(),
            },
            evidence(),
            None,
            None,
            OffsetDateTime::now_utc(),
        );
        assert_eq!(user_handoff.state, TaskConditionState::Waiting);

        let breakpoint_evidence = |blocked, sentence| TaskActionEvidence {
            hold_reason: None,
            status: TaskState::Active,
            execution: None,
            latest_pr_phase: None,
            latest_pr_merge_request: None,
            latest_pr_presentation_current: None,
            at_end: false,
            breakpoint: Some(
                loopflow_execution::ops::task_actions::BreakpointActionEvidence {
                    blocked,
                    sentence,
                },
            ),
            open_children: 0,
            completion_refusal: None,
            run_refusal: None,
            ci: None,
            predecessor_phase: None,
            launch_refusal: None,
        };
        let clear_actions = breakpoint_evidence(false, "At breakpoint after-explore.");
        let clear_at_breakpoint = derive_task_condition(
            Some(&TaskRuntimeSnapshot {
                status: TaskState::Active,
                ..runtime.clone()
            }),
            &next_move,
            evidence(),
            Some(&clear_actions),
            None,
            OffsetDateTime::now_utc(),
        );
        assert_eq!(clear_at_breakpoint.state, TaskConditionState::Waiting);
        assert_eq!(clear_at_breakpoint.reason, "At breakpoint after-explore.");

        let blocked_actions = breakpoint_evidence(
            true,
            "At breakpoint after-ship-review. Blocked: needs a decision",
        );
        let blocked_at_breakpoint = derive_task_condition(
            Some(&TaskRuntimeSnapshot {
                status: TaskState::Active,
                ..runtime
            }),
            &next_move,
            evidence(),
            Some(&blocked_actions),
            None,
            OffsetDateTime::now_utc(),
        );
        assert_eq!(blocked_at_breakpoint.state, TaskConditionState::Blocked);
        assert_eq!(
            blocked_at_breakpoint.reason,
            "At breakpoint after-ship-review. Blocked: needs a decision"
        );
    }

    #[test]
    fn hold_quiets_the_condition_until_run() {
        let failed = TaskExecutionSnapshot {
            state: TaskExecutionState::Blocked,
            reason: "gate failed".into(),
            step: None,
            captured: None,
            died: None,
            outlook: None,
        };
        for (dirty, execution, released_state, released_reason) in [
            (
                false,
                None,
                TaskConditionState::Waiting,
                "Waiting for review",
            ),
            (
                true,
                None,
                TaskConditionState::Blocked,
                "Task has uncommitted work",
            ),
            (
                true,
                Some(&failed),
                TaskConditionState::Blocked,
                "gate failed",
            ),
        ] {
            for (held, state, reason) in [
                (true, TaskConditionState::Clear, "Task is paused"),
                (false, released_state, released_reason),
            ] {
                let status = TaskState::Idle;
                let runtime = TaskRuntimeSnapshot {
                    work_id: "task-1".into(),
                    status,
                    reason: String::new(),
                    updated_at: "2026-07-21T00:00:00Z".into(),
                    provider: None,
                    owner: Some(owned()),
                    completion_pending: None,
                };
                let next_move = NextMove {
                    owner: NextMoveOwner::User,
                    reason: if held {
                        "Task is paused"
                    } else {
                        "Waiting for review"
                    }
                    .into(),
                };
                let condition = derive_task_condition(
                    Some(&runtime),
                    &next_move,
                    LocalProgressEvidence {
                        state: LocalProgressEvidenceState::Observed,
                        unsettled: Some(dirty),
                        dirty: Some(dirty),
                        authored_commits: Some(false),
                        recovery_required: Some(false),
                        reason: None,
                    },
                    Some(&TaskActionEvidence {
                        hold_reason: held.then_some(next_move.reason.as_str()),
                        status,
                        execution,
                        latest_pr_phase: None,
                        latest_pr_merge_request: None,
                        latest_pr_presentation_current: None,
                        at_end: false,
                        breakpoint: None,
                        open_children: 0,
                        completion_refusal: None,
                        run_refusal: None,
                        ci: None,
                        predecessor_phase: None,
                        launch_refusal: None,
                    }),
                    execution,
                    OffsetDateTime::now_utc(),
                );
                assert_eq!(condition.state, state);
                assert_eq!(condition.reason, reason);
                assert_eq!(condition.local_progress.dirty, Some(dirty));
            }
        }
    }

    #[test]
    fn task_condition_uses_execution_evidence_before_dirty_work() {
        for (state, expected) in [
            (TaskExecutionState::Starting, TaskConditionState::Clear),
            (TaskExecutionState::Running, TaskConditionState::Clear),
            (TaskExecutionState::Blocked, TaskConditionState::Blocked),
            (TaskExecutionState::Unknown, TaskConditionState::Unknown),
        ] {
            let execution = TaskExecutionSnapshot {
                state,
                reason: "worker evidence".into(),
                step: None,
                captured: None,
                died: None,
                outlook: None,
            };
            let actions = TaskActionEvidence {
                hold_reason: None,
                status: TaskState::Idle,
                execution: Some(&execution),
                latest_pr_phase: None,
                latest_pr_merge_request: None,
                latest_pr_presentation_current: None,
                at_end: false,
                breakpoint: None,
                open_children: 0,
                completion_refusal: None,
                run_refusal: None,
                ci: None,
                predecessor_phase: None,
                launch_refusal: Some("next launch configuration is invalid"),
            };
            let condition = derive_task_condition(
                None,
                &NextMove {
                    owner: NextMoveOwner::Work,
                    reason: "ready".into(),
                },
                LocalProgressEvidence {
                    state: LocalProgressEvidenceState::Observed,
                    unsettled: Some(true),
                    dirty: Some(true),
                    authored_commits: Some(false),
                    recovery_required: Some(false),
                    reason: None,
                },
                Some(&actions),
                None,
                OffsetDateTime::now_utc(),
            );
            assert_eq!(condition.state, expected);
            assert_eq!(condition.reason, execution.reason);
            if state == TaskExecutionState::Blocked {
                for status in [TaskState::Done, TaskState::Abandoned] {
                    let runtime = TaskRuntimeSnapshot {
                        work_id: "task-1".into(),
                        status,
                        reason: "terminal".into(),
                        updated_at: "2026-07-21T00:00:00Z".into(),
                        provider: Some("codex".into()),
                        owner: Some(owned()),
                        completion_pending: None,
                    };
                    let terminal = derive_task_condition(
                        Some(&runtime),
                        &NextMove {
                            owner: NextMoveOwner::Work,
                            reason: "Task is terminal".into(),
                        },
                        condition.local_progress.clone(),
                        Some(&TaskActionEvidence {
                            status: runtime.status,
                            ..actions
                        }),
                        None,
                        OffsetDateTime::now_utc(),
                    );
                    assert_eq!(terminal.state, TaskConditionState::Blocked);
                    assert_eq!(terminal.reason, execution.reason);
                    let pending_delivery = derive_task_condition(
                        Some(&runtime),
                        &NextMove {
                            owner: NextMoveOwner::Work,
                            reason: "Task is terminal".into(),
                        },
                        LocalProgressEvidence {
                            unsettled: Some(false),
                            dirty: Some(false),
                            ..condition.local_progress.clone()
                        },
                        Some(&TaskActionEvidence {
                            status: runtime.status,
                            execution: None,
                            completion_refusal: Some("Pull request has not merged"),
                            ..actions
                        }),
                        None,
                        OffsetDateTime::now_utc(),
                    );
                    assert!(pending_delivery.unresolved_execution);
                }
            }
        }
    }

    #[test]
    fn settled_tasks_are_clear_with_retained_failed_history() {
        let failed = TaskExecutionSnapshot {
            state: TaskExecutionState::Blocked,
            reason: "gate: process exited with status 1".into(),
            step: None,
            captured: None,
            died: None,
            outlook: None,
        };
        for (status, reason) in [
            (TaskState::Done, "Task is complete"),
            (TaskState::Abandoned, "Task is abandoned"),
        ] {
            let runtime = TaskRuntimeSnapshot {
                work_id: "task-1".into(),
                status,
                reason: "terminal".into(),
                updated_at: "2026-07-21T00:00:00Z".into(),
                provider: Some("codex".into()),
                owner: Some(owned()),
                completion_pending: None,
            };
            let condition = derive_task_condition(
                Some(&runtime),
                &NextMove {
                    owner: NextMoveOwner::Work,
                    reason: "done".into(),
                },
                LocalProgressEvidence {
                    state: LocalProgressEvidenceState::Missing,
                    unsettled: Some(false),
                    dirty: None,
                    authored_commits: None,
                    recovery_required: Some(true),
                    reason: Some("Task worktree is missing".into()),
                },
                Some(&TaskActionEvidence {
                    hold_reason: None,
                    status,
                    execution: Some(&failed),
                    latest_pr_phase: None,
                    latest_pr_merge_request: None,
                    latest_pr_presentation_current: None,
                    at_end: false,
                    breakpoint: None,
                    open_children: 0,
                    completion_refusal: None,
                    run_refusal: None,
                    ci: None,
                    predecessor_phase: None,
                    launch_refusal: Some("worktree is missing"),
                }),
                Some(&failed),
                OffsetDateTime::now_utc(),
            );
            assert_eq!(condition.state, TaskConditionState::Clear);
            assert_eq!(condition.reason, reason);
        }
    }

    #[test]
    fn active_pr_delivery_does_not_turn_a_manual_handoff_into_a_blocker() {
        let local_progress = LocalProgressEvidence {
            state: LocalProgressEvidenceState::Observed,
            unsettled: Some(true),
            dirty: Some(false),
            authored_commits: Some(true),
            recovery_required: Some(false),
            reason: None,
        };
        let action_evidence = TaskActionEvidence {
            hold_reason: None,
            status: TaskState::Idle,
            execution: None,
            latest_pr_phase: Some(PrPhase::Open),
            latest_pr_merge_request: None,
            latest_pr_presentation_current: Some(true),
            at_end: false,
            breakpoint: None,
            open_children: 0,
            completion_refusal: None,
            run_refusal: None,
            ci: None,
            predecessor_phase: None,
            launch_refusal: None,
        };
        let condition = derive_task_condition(
            None,
            &NextMove {
                owner: NextMoveOwner::User,
                reason: "Merge the pull request".to_string(),
            },
            local_progress,
            Some(&action_evidence),
            None,
            OffsetDateTime::now_utc(),
        );

        assert_eq!(condition.state, TaskConditionState::Waiting);
        assert_eq!(condition.reason, "Merge the pull request");
    }

    #[test]
    fn only_an_explicit_merge_request_owns_a_healthy_open_pr() {
        let passing = CiObservation {
            head_sha: "head-1234567890".to_string(),
            state: CiState::Passing,
            failing_checks: Vec::new(),
            observed_at: OffsetDateTime::now_utc(),
        };
        let missing_copy = next_move_for_task(
            &WorkStatus::Ready,
            Some(PrPhase::Open),
            Some(false),
            Some(&passing),
            None,
            None,
        );
        assert!(missing_copy.reason.contains("reviewer-facing PR copy"));

        let published = next_move_for_task(
            &WorkStatus::Ready,
            Some(PrPhase::Open),
            Some(true),
            Some(&passing),
            None,
            None,
        );
        assert_eq!(published.owner, NextMoveOwner::OtherWork);

        for (mode, owner) in [
            (PrMergeMode::User, NextMoveOwner::User),
            (PrMergeMode::Auto, NextMoveOwner::External),
        ] {
            let request = PrMergeRequest {
                mode,
                requested_at: OffsetDateTime::now_utc(),
                head_sha: passing.head_sha.clone(),
            };
            let next = next_move_for_task(
                &WorkStatus::Ready,
                Some(PrPhase::Open),
                Some(true),
                Some(&passing),
                Some(&request),
                None,
            );
            assert_eq!(next.owner, owner);
            assert!(next.reason.contains("head-1234567"));
        }
    }

    #[test]
    fn repository_named_failure_stays_with_ci() {
        let ci = CiObservation {
            head_sha: "head".to_string(),
            state: CiState::Failing,
            failing_checks: vec![loopflow_storage::work::task::CiCheck {
                name: "scratch-clear".to_string(),
                url: None,
            }],
            observed_at: OffsetDateTime::now_utc(),
        };
        let request = PrMergeRequest {
            mode: PrMergeMode::User,
            requested_at: OffsetDateTime::now_utc(),
            head_sha: ci.head_sha.clone(),
        };

        let next = next_move_for_task(
            &WorkStatus::Ready,
            Some(PrPhase::Open),
            Some(true),
            Some(&ci),
            Some(&request),
            None,
        );

        assert_eq!(next.owner, NextMoveOwner::Ci);
    }

    /// A store whose Task state cannot be derived still answers the plan, with
    /// its Tasks unavailable rather than empty, and keeps the Task's Workflow.
    #[test]
    fn planning_failure_keeps_the_stored_workflow_readable() {
        let _ledger = loopflow_execution::journal::TestLedgerGuard::new();
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("released.db");
        let conn = rusqlite::Connection::open(&database).unwrap();
        loopflow_execution::store::migrations::apply_before_migration(&conn, "task_paused");
        let task = loopflow_model::durable::TaskId::new();
        let fixture = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../loopflow-storage/tests/fixtures/migrations/work_stream_released.sql"
        ))
        .replace("{wave}", loopflow_model::id::WaveId::new().as_str())
        .replace(
            "{project}",
            loopflow_model::durable::ProjectId::new().as_str(),
        )
        .replace("{task}", task.as_str())
        .replace("{repo}", directory.path().to_str().unwrap())
        // The upgrade keeps only Workflows standing at `end`.
        .replace("}]}','demo',3)", "}]}','end',3)");
        conn.execute_batch(&fixture).unwrap();
        loopflow_execution::store::migrations::upgrade_from_migration(&conn, "task_paused");
        // Fail the planning inventory's latest-event query.
        conn.execute_batch("DROP TABLE task_events").unwrap();
        let frontier =
            loopflow_execution::store::migrations::latest_applied_version_sqlite(&conn).unwrap();
        let store: loopflow_execution::store::SharedStore =
            Arc::new(loopflow_execution::store::Store {
                sqlite: loopflow_storage::sqlite::SqliteStore::open_read_only(
                    &database,
                    loopflow_execution::store::token_key::encryption_key,
                )
                .unwrap(),
            });
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let roadmap = runtime
            .block_on(super::show_roadmap(
                Some(&store),
                std::path::Path::new("/"),
                None,
                None,
                true,
                false,
            ))
            .unwrap();
        assert_eq!(roadmap.waves.len(), 1);
        let super::Evidence::Unavailable { reason } = roadmap.tasks else {
            panic!(
                "the plan's Tasks are unavailable, not empty: {:?}",
                roadmap.tasks
            );
        };
        assert!(reason.contains("no such table: task_events"), "{reason}");
        let graph = loopflow_execution::store::task_work::task_overview(
            &store.sqlite,
            &task,
            crate::lf::navigation::command_merges,
        )
        .unwrap()
        .0
        .graph
        .unwrap();
        assert_eq!(graph.name, "feature");
        assert!(
            matches!(graph.position, loopflow_execution::task_graph::TaskGraphPosition::At { ref step } if step == "end")
        );
        assert_eq!(
            loopflow_execution::store::migrations::latest_applied_version_sqlite(&conn).unwrap(),
            frontier
        );
    }

    #[test]
    fn blocked_auto_breakpoint_agrees_between_waves_and_selections() {
        let _ledger = loopflow_execution::journal::TestLedgerGuard::new();
        let repo = loopflow_test_support::TestRepo::new();
        let checkout = repo.path().canonicalize().unwrap();
        let database = tempfile::tempdir().unwrap();
        let store: loopflow_execution::store::SharedStore =
            Arc::new(loopflow_execution::store::Store {
                sqlite: loopflow_execution::store::opening::open_ephemeral(
                    &database.path().join("store.db"),
                )
                .unwrap(),
            });
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let repo_id = loopflow_execution::repository::location::ensure_repository(
            &store.sqlite,
            checkout.to_str().unwrap(),
        )
        .unwrap();
        let wave = Wave::new(
            loopflow_model::id::WaveId::new(),
            "product".into(),
            checkout.display().to_string(),
        );
        runtime.block_on(store.create_wave(&wave)).unwrap();
        let task = store
            .sqlite
            .create_task(&loopflow_execution::work::task::NewTask {
                parent_task_id: None,
                repository_id: repo_id.clone(),
                id: loopflow_model::durable::TaskId::new(),
                project_id: None,
                title: "Blocked breakpoint".into(),
                description: String::new(),
                due_date: None,
            })
            .unwrap();
        loopflow_execution::store::ownership::claim_task(&store.sqlite, &task.id).unwrap();
        let graph = loopflow_execution::task_graph::CapturedGraph::load("feature", &checkout)
            .unwrap()
            .unwrap();
        store
            .sqlite
            .take_up_task_graph(&task.id, &serde_json::to_string(&graph).unwrap())
            .unwrap();
        let mut cursor = graph.find("after-ship-review").unwrap().cursor();
        cursor.leaf_mut().progress.verdict =
            Some(loopflow_execution::graph::transitions::GraphVerdict {
                decision: loopflow_execution::graph::transitions::GraphDecision::Blocked,
                summary: "Two incompatible schema migrations".into(),
            });
        let carrier = loopflow_model::id::LfProcessId::new();
        {
            let conn = store.sqlite.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO processes(id,trace_id,started_at) VALUES(?1,?2,1)",
                rusqlite::params![
                    carrier.as_str(),
                    loopflow_model::id::TraceId::new().as_str()
                ],
            )
            .unwrap();
            conn.execute(
                "UPDATE task_graphs SET lf_process_id=?2, run_start='{}', breakpoint=NULL WHERE task_id=?1",
                rusqlite::params![task.id.as_str(), carrier.as_str()],
            )
            .unwrap();
        }
        let arrival = loopflow_execution::store::task_work::BreakpointArrival {
            graph_process: None,
            position: None,
            id: carrier.clone(),
            cursor,
        };
        store
            .sqlite
            .arrive_task_graph(
                &task.id,
                &carrier,
                "after-ship-review",
                Some((&serde_json::to_string(&arrival).unwrap(), "Review ready")),
            )
            .unwrap();
        // Record the non-zero blocked GraphHeld exit that auto:on / -b leaves behind.
        let graph_proc = loopflow_model::id::LfProcessId::new();
        let compiled = loopflow_execution::graph::compiled::compile("feature", &graph.steps);
        store
            .sqlite
            .record_graph(
                &graph_proc,
                &compiled,
                Some(&task.id),
                &loopflow_storage::graph_process::ExecutionStart::reserved(1),
                Some(&checkout.display().to_string()),
                Some(&checkout.display().to_string()),
                None,
                None,
            )
            .unwrap();
        store
            .sqlite
            .finish_run(
                loopflow_storage::graph_process::RunOwner::GraphRun,
                &graph_proc,
                2,
                Some(i32::from(loopflow_execution::process::GraphHeld::EXIT)),
                Some("blocked: Two incompatible schema migrations"),
            )
            .unwrap();

        let roadmap = runtime
            .block_on(super::show_roadmap(
                Some(&store),
                &checkout,
                None,
                None,
                false,
                false,
            ))
            .unwrap();
        let super::Evidence::Ok { items, .. } = roadmap.tasks else {
            panic!("expected available tasks");
        };
        let row = items
            .iter()
            .find(|item| item.task.identifier == task.identifier)
            .unwrap();
        assert!(row
            .selection_states
            .contains(&loopflow_execution::work::selection::SelectionState::Breakpoint));
        assert_eq!(row.breakpoint_arrival.as_ref(), Some(&carrier));
        assert_eq!(row.next_move.owner, NextMoveOwner::User);
        assert_eq!(
            row.next_move.reason,
            "At breakpoint after-ship-review. Blocked: Two incompatible schema migrations"
        );
        assert_eq!(row.condition.state, TaskConditionState::Blocked);
        assert_eq!(
            row.condition.reason,
            "At breakpoint after-ship-review. Blocked: Two incompatible schema migrations"
        );
        assert_eq!(
            row.actions.recommended,
            Some(loopflow_execution::ops::task_actions::TaskAction::NoAction)
        );
        assert_eq!(
            row.actions.reason,
            "At breakpoint after-ship-review. Blocked: Two incompatible schema migrations"
        );

        // Verify sqlite::selections also reports SelectionState::Breakpoint for the same Task.
        let plan = loopflow_execution::store::selections::plan_selection(
            &store.sqlite,
            &repo_id,
            loopflow_execution::store::sqlite::selections::repository_default(),
            |_| false,
        )
        .unwrap();
        let tile = plan
            .contents
            .iter()
            .find(|c| c.work.id == task.id.as_str())
            .unwrap();
        assert!(tile
            .states
            .contains(&loopflow_execution::work::selection::SelectionState::Breakpoint));
    }
}
