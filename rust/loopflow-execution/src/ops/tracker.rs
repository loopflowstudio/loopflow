//! The repository's tracker, selected in `.lf/config.yaml` the way an agent
//! harness is. A tracker carries the store's queued actions out (`send`), reads
//! an owner back after a lost reply (`look`), and answers what people changed
//! there (`changes`, `fetch_issue`), always in store words. Linear GraphQL
//! lives in `linear/actions.rs`, Asana REST in `asana/actions.rs`. The drain
//! owns pacing; `planning::rules` owns resolution.

pub mod drain;

use std::path::Path;

use super::task::{fetch_from_tracker, task_not_found};
use crate::asana::AsanaClient;
use crate::config::TrackerConfig;
use crate::linear::LinearClient;
use crate::machine::wire::{ServerOperation, TrackerSyncTarget};
use crate::store::{lf_home_dir, Store};
use anyhow::Context;
use loopflow_model::id::{WaveId, WorkId};
use loopflow_model::plan::{Disposition, ProjectStatus, WorkValue};
use loopflow_storage::planning::rules::{Observed, ObservedProject};
use loopflow_storage::planning::{TrackerEvent, TrackerItem, TrackerProject};
use loopflow_storage::planning_sync::TrackerKind;
use loopflow_storage::sqlite::linear_events::IssueRead;
use loopflow_storage::sqlite::tracker_actions::{ActionKind, ActionOwner, TrackerAction};
use loopflow_storage::sqlite::work_tree::WorkRow;
use loopflow_storage::sqlite::SqliteStore;
use loopflow_storage::work::task::Task;

use super::{OpsError, OpsResult};
use serde::{Deserialize, Serialize};

pub(super) fn repository_tracker(repo: &Path) -> OpsResult<Option<TrackerConfig>> {
    // The team is repository identity even when a personal preference selects
    // another synchronization transport. Connecting must retain that binding.
    let transport = crate::config::load_repo_config(repo)
        .map_err(|error| {
            OpsError::Message(format!("failed to read planning configuration: {error}"))
        })?
        .unwrap_or_default()
        .planning_transport();
    Ok(transport)
}

#[derive(Debug)]
pub enum TeamConnect<'a> {
    Existing(Option<&'a str>),
    Create { name: &'a str, key: &'a str },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrackerConnectResult {
    pub tracker: TrackerKind,
    pub team_id: String,
    pub team_name: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub key: Option<String>,
    pub repository: String,
    pub configured: bool,
    pub config_yaml: String,
}

pub(super) fn team_config(tracker: TrackerKind, team_id: &str) -> String {
    format!(
        "repo:\n  tracker:\n    {}:\n      team: {team_id:?}",
        tracker.as_str()
    )
}

pub async fn connect_team(
    repo: &Path,
    provider: Option<TrackerKind>,
    request: TeamConnect<'_>,
) -> OpsResult<TrackerConnectResult> {
    let (bound, team) = match repository_tracker(repo)? {
        Some(TrackerConfig::Linear { team }) => (Some(TrackerKind::Linear), team),
        Some(TrackerConfig::Asana { team }) => (Some(TrackerKind::Asana), Some(team)),
        _ => (None, None),
    };
    let tracker = provider.or(bound).ok_or_else(|| message(
        "Run `lf repo tracker connect linear LOO` or `lf repo tracker connect asana <team-url-or-gid>`."
    ))?;
    if let Some(other) = bound.filter(|kind| *kind != tracker) {
        return Err(message(format!(
            "This repository is already bound to {}. Edit .lf/config.yaml in Git to switch.",
            other.display_name()
        )));
    }
    let team = team.filter(|id| !id.trim().is_empty());
    let configured = team.is_some();
    let (team_id, team_name, key, repository) = match tracker {
        TrackerKind::Linear => {
            let repository = super::linear::repository_id(repo)?;
            let (binding, _) =
                super::linear::claim_team_async(repo, &repository, team, request).await?;
            (
                binding.id,
                binding.name,
                Some(binding.key),
                repository.to_string(),
            )
        }
        TrackerKind::Asana => {
            let TeamConnect::Existing(selector) = request else {
                return Err(message(
                    "--create is Linear-only. Create the team in Asana and pass its URL or GID.",
                ));
            };
            let gid = selector
                .or(team.as_deref())
                .and_then(crate::asana::numeric_team_gid)
                .ok_or_else(|| {
                    message(
                        "Pass a numeric Asana team GID or open the team in Asana and copy its URL.",
                    )
                })?;
            if let Some(bound) = team
                .as_deref()
                .map(crate::asana::team_gid)
                .filter(|id| id != gid)
            {
                return Err(message(format!(
                    "This repository is already bound to Asana team {bound}. Edit .lf/config.yaml in Git to switch."
                )));
            }
            let store = super::planning_sync::planning_store().await?;
            require_authority(&store, repo)?;
            let token =
                super::linear::resolve_planning_token(crate::provider_auth::Provider::Asana)
                    .await?;
            let repository = repository_name(repo);
            let binding = AsanaClient::new(token, gid, repository.clone())
                .read_team()
                .await?;
            (binding.gid, binding.name, None, repository)
        }
        _ => return Err(message("Unsupported tracker")),
    };
    Ok(TrackerConnectResult {
        tracker,
        config_yaml: team_config(tracker, &team_id),
        team_id,
        team_name,
        key,
        repository,
        configured,
    })
}

/// What one send did.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Sent {
    Acknowledged {
        revision: Option<String>,
        remote_id: Option<String>,
        reply: Option<MutationReply>,
    },
    /// The tracker refused before acting (validation, rate limit): safe to
    /// send again.
    Rejected(String),
    /// No reply: the tracker may or may not have acted.
    Unknown(String),
    /// The tracker has no form for this action; it retires with the reason.
    Unsupported(String),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum MutationReply {
    Task(Box<TrackerItem>, Option<Box<TrackerProject>>),
    Project(Box<TrackerProject>),
}

impl Sent {
    pub(crate) fn acknowledged(revision: Option<String>, remote_id: Option<String>) -> Self {
        Self::Acknowledged {
            revision,
            remote_id,
            reply: None,
        }
    }

    /// A failed request: a rate limit refused it; anything else may have landed.
    pub(crate) fn failed(error: impl Into<TrackerError>) -> Self {
        match error.into() {
            error @ TrackerError::RateLimited { .. } => Self::Rejected(error.to_string()),
            error => Self::Unknown(error.to_string()),
        }
    }
}

pub(crate) fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(5))
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .expect("build pooled HTTP client for tracker requests")
}

pub(crate) fn http_error(context: &str, error: reqwest::Error) -> String {
    if error.is_timeout() {
        format!("{context}: request timed out")
    } else {
        format!("{context}: {error}")
    }
}

/// A tracker request that failed, in the tracker's terms. Saved delivery errors
/// show this text, so it stays the same across retries.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TrackerError {
    /// Refused before acting; the reset time is logged where it is first seen.
    #[error("{tracker} rate limit reached; saved changes retry after it resets")]
    RateLimited {
        tracker: &'static str,
        reset_at_ms: i64,
    },
    #[error("{0}")]
    Message(String),
}

pub type TrackerResult<T> = Result<T, TrackerError>;

impl From<crate::linear::LinearError> for TrackerError {
    fn from(error: crate::linear::LinearError) -> Self {
        match error {
            crate::linear::LinearError::RateLimited { reset_at_ms } => Self::RateLimited {
                tracker: "Linear",
                reset_at_ms,
            },
            crate::linear::LinearError::Message(text) => Self::Message(text),
        }
    }
}

/// The repository's planning selection. Unreadable configuration selects none:
/// routing is configuration, never availability.
fn transport(store: &Store, repo: &Path) -> Option<TrackerConfig> {
    crate::config::load_planning_transport(repo, &store.sqlite.home_dir().ok()?)
        .ok()
        .flatten()
}

/// The tracker configured to receive this repository's queued changes.
pub fn configured_tracker(
    repo: &Path,
    home: &Path,
) -> Result<Option<TrackerKind>, crate::error::LoadError> {
    Ok(match crate::config::load_planning_transport(repo, home)? {
        Some(TrackerConfig::Linear { .. }) => Some(TrackerKind::Linear),
        Some(TrackerConfig::Asana { .. }) => Some(TrackerKind::Asana),
        _ => None,
    })
}

pub fn queued_tracker(store: &SqliteStore, repo: &Path) -> Option<TrackerKind> {
    configured_tracker(repo, &store.home_dir().ok()?)
        .ok()
        .flatten()
}

pub fn connected(store: &SqliteStore, repo: &str) -> bool {
    queued_tracker(store, Path::new(repo)).is_some()
}

pub fn request_sync(directory: &Path, target: TrackerSyncTarget) -> anyhow::Result<Option<String>> {
    let response = crate::machine::client::Connection::open_at(&crate::machine::socket_path()?)
        .context("only the Machine server syncs with the tracker")?
        .request(ServerOperation::TrackerSync {
            directory: directory.to_owned(),
            target,
        })?;
    Ok(serde_json::from_value(response.result)?)
}

pub fn sync_target(directory: &Path, target: TrackerSyncTarget) -> OpsResult<Option<String>> {
    match target {
        TrackerSyncTarget::Work { selector } => sync_work(directory, &selector).map(Some),
        TrackerSyncTarget::Claim { work_id } => crate::runtime::block_on(async {
            let store = super::task::task_store().await?;
            super::task_ownership::sync_claim(&store, directory, &work_id).await;
            Ok(None)
        }),
    }
}

pub fn fresh_home_error(root: &Path, issue: &str) -> OpsError {
    match configured_tracker(root, &lf_home_dir()) {
        Ok(Some(tracker)) => tracker
            .as_str()
            .parse()
            .map_or_else(message, super::linear::missing_credential),
        Ok(None) => task_not_found(issue),
        Err(error) => message(error),
    }
}

pub fn local_report(store: &Store, root: &Path, issue: &str) -> OpsResult<String> {
    let work = store
        .sqlite
        .work_at(&root.to_string_lossy(), issue)
        .map_err(message)?
        .ok_or_else(|| task_not_found(issue))?;
    Ok(format!("{}: nothing unsent", work.identifier))
}

/// `lf work link sync` on the hub: exchange the Task with its tracker now. Linear
/// and Asana look for every sent action and resend what the tracker lacks.
pub fn sync_work(repo: &Path, issue: &str) -> OpsResult<String> {
    crate::runtime::block_on(async move {
        let repository = crate::repository::discover(repo).map_err(message)?;
        let root = repository.as_path();
        let store = super::task::task_store().await?;
        let Some(tracker) = local_tracker(&store.sqlite, root) else {
            return local_report(&store, root, issue);
        };

        let repo = root.to_string_lossy();
        let lookup = || store.sqlite.work_at(&repo, issue).map_err(message);
        let work = match lookup()? {
            Some(work) => work,
            None => {
                fetch_from_tracker(root, issue, super::linear::LinearRefresh::Force).await?;
                lookup()?.ok_or_else(|| task_not_found(issue))?
            }
        };
        let id = work.id;
        let task = store
            .sqlite
            .task(&id)
            .map_err(message)?
            .ok_or_else(|| message("Task is missing"))?;
        let owns_project = store
            .sqlite
            .work_project(&id, tracker)
            .map_err(message)?
            .is_some();
        let area = task.tracker_id.is_none() && work.short_name.is_some();
        if owns_project || area {
            super::tracker_events::refresh_repository(
                &store,
                &repo,
                drain::Scope::First(&ActionOwner::Project(id.clone())),
            )
            .await;
            if owns_project && tracker == TrackerKind::Linear {
                super::linear::refresh_work_inventory(&store, &repo, id).await?;
            }
            if area {
                return Ok(format!("{}: refreshed planning", task.identifier));
            }
        } else if tracker == TrackerKind::Linear {
            // A held issue can need a new assignee write even with an empty queue.
            let (local, ownership) = store
                .sqlite
                .saved_task_ownership(&task.id)
                .map_err(message)?;
            if ownership
                .owner
                .is_some_and(|holder| holder.machine.id == Some(local))
            {
                super::tracker_events::try_check_scope(&store, &repo, 0).await;
            }
        }
        sync_tracked_task(&store, &repo, &task, tracker).await
    })
}

async fn sync_tracked_task(
    store: &Store,
    repo: &str,
    task: &Task,
    tracker: TrackerKind,
) -> OpsResult<String> {
    let project = store
        .sqlite
        .inherited_project(&task.id, tracker)
        .map_err(message)?
        .map(ActionOwner::Project);
    let owner = ActionOwner::Task(task.id.clone());
    for owner in project.iter().chain([&owner]) {
        drain::drain_repository(store, repo, drain::Scope::Only(owner), None).await?;
    }
    let saved = store
        .get_task(&task.id)
        .await
        .map_err(message)?
        .ok_or_else(|| message("Task is missing"))?;
    let sync = store.task_tracker_sync(&saved.id).map_err(message)?;
    if saved.tracker_id.is_none() {
        let reason = sync
            .actions
            .iter()
            .find_map(|action| action.error.as_deref())
            .map(|error| format!(": {error}"))
            .unwrap_or_default();
        return Err(message(format!(
            "Task publication to {} remains pending{reason}",
            tracker.display_name()
        )));
    }
    let open = sync.lines();
    Ok(if open.is_empty() {
        format!("{}: nothing open", saved.identifier)
    } else {
        format!("{}: {}", saved.identifier, open.join("\n"))
    })
}

/// The checkout's tracker, when this Machine carries its plan.
pub fn local_tracker(store: &SqliteStore, repo: &Path) -> Option<TrackerKind> {
    if !super::plan_hub::carries_tracker(store, &repo.to_string_lossy()).ok()? {
        return None;
    }
    queued_tracker(store, repo)
}

pub(super) fn require_authority(store: &Store, repo: &Path) -> OpsResult<()> {
    if !super::plan_hub::carries_tracker(&store.sqlite, &repo.to_string_lossy()).map_err(message)? {
        return Err(message("run this tracker operation on the plan hub"));
    }
    Ok(())
}

/// The command that explicitly makes a Work's Project.
pub fn make_project_command(work: &str, tracker: TrackerKind) -> String {
    format!("lf work link add {work} {}:project", tracker.as_str())
}

pub fn unbound_project(store: &SqliteStore, repo: &Path, work: &str) -> Option<String> {
    let tracker = queued_tracker(store, repo)?;
    Some(format!(
        "not in {} yet; `{}` makes it",
        tracker.display_name(),
        make_project_command(work, tracker)
    ))
}

/// Compatibility entry point used by Wave commands.
pub async fn create_wave_project(store: &Store, repo: &Path, wave: &WaveId) -> OpsResult<bool> {
    let Some(tracker) = local_tracker(&store.sqlite, repo) else {
        return Ok(false);
    };
    let work = store
        .sqlite
        .work_at(&repo.to_string_lossy(), wave.as_str())
        .map_err(message)?
        .ok_or_else(|| message("Work is missing"))?;
    link_work_project(store, repo, &work, tracker, None).await
}

/// Bind existing Work to a named Project, or create the Project under the Work's UUID.
pub async fn link_work_project(
    store: &Store,
    repo: &Path,
    work: &WorkRow,
    provider: TrackerKind,
    existing: Option<&str>,
) -> OpsResult<bool> {
    require_project_tracker(store, repo, provider)?;
    let _lock = super::planning_sync::lock_work_planning(work.id.as_str()).await?;
    if work.ended_at.is_some() {
        return Err(message(format!("Work {} has ended", work.identifier)));
    }
    if existing.is_none()
        && store
            .sqlite
            .work_project(&work.id, provider)
            .map_err(message)?
            .is_some()
    {
        return Ok(false);
    }
    let tracker = Tracker::for_repository(store, repo).await?;
    let team = repository_scope(store, repo)?;
    let project = match existing {
        Some(key) => tracker.named_project(key).await?.ok_or_else(|| {
            message(format!(
                "no {} Project matches {key:?}",
                provider.display_name()
            ))
        })?,
        None => {
            let id = creation_id(work.id.as_str())?;
            let carries_issue = !work.is_repository()
                && (work.short_name.is_none()
                    || store
                        .sqlite
                        .work_links(&work.id)
                        .map_err(message)?
                        .iter()
                        .any(|link| {
                            link.work_id == work.id
                                && link.provider == provider.as_str()
                                && matches!(link.kind.as_str(), "issue" | "task")
                        }));
            // Tracker links share an external ID namespace within the repository.
            let id = if carries_issue {
                uuid::Uuid::new_v5(
                    &uuid::Uuid::NAMESPACE_URL,
                    format!("loopflow/work/{id}/project").as_bytes(),
                )
                .to_string()
            } else {
                id
            };
            let status = work
                .status
                .as_deref()
                .and_then(|status| serde_json::from_value(serde_json::Value::from(status)).ok())
                .unwrap_or(ProjectStatus::Planned);
            tracker.create_project(&id, &team, work, status).await?
        }
    };
    if project.team_ids.as_slice() != [team.as_str()] {
        return Err(message(format!(
            "Project {} must belong to repository Team {team}",
            project.id
        )));
    }
    let work = work.id.clone();
    let existing = existing.is_some();
    crate::store::run_sqlite(&store.sqlite, move |sqlite| {
        super::work::link_project(&sqlite, &work, &project, now(), provider, existing)
    })
    .await
    .map_err(message)?;
    Ok(true)
}

pub async fn unlink_work_project(
    store: &Store,
    repo: &Path,
    work: &WorkId,
    tracker: TrackerKind,
) -> OpsResult<()> {
    require_authority(store, repo)?;
    let _lock = super::planning_sync::lock_work_planning(work.as_str()).await?;
    let work = work.clone();
    crate::store::run_sqlite(&store.sqlite, move |sqlite| {
        super::work::unlink_project(&sqlite, &work, tracker)
    })
    .await
    .map_err(message)
}

fn require_project_tracker(store: &Store, repo: &Path, provider: TrackerKind) -> OpsResult<()> {
    require_authority(store, repo)?;
    match configured_tracker(repo, &store.sqlite.home_dir().map_err(message)?).map_err(message)? {
        Some(tracker) if tracker == provider => Ok(()),
        _ => Err(message(format!(
            "configure {} for this repository first",
            provider.display_name()
        ))),
    }
}

/// The team every repository Task belongs to: a Linear Team or an Asana team.
pub fn repository_scope(store: &Store, repo: &Path) -> OpsResult<String> {
    match transport(store, repo) {
        Some(TrackerConfig::Asana { team }) => Ok(crate::asana::team_gid(&team)),
        _ => super::linear::repository_team_id(repo),
    }
}

/// The configured delta feed. Asana resolves this exact (team, project name)
/// pair to one gid; checking freshness must not itself contact Asana.
pub(super) fn delta_scope(store: &Store, repo: &Path) -> OpsResult<String> {
    match transport(store, repo) {
        Some(TrackerConfig::Asana { team }) => Ok(format!(
            "asana:{}/{}",
            crate::asana::team_gid(&team),
            repository_name(repo)
        )),
        _ => super::linear::repository_team_id(repo),
    }
}

/// The repository's name, which names its Asana team project: the origin's
/// repository name, else the main checkout's directory.
fn repository_name(repo: &Path) -> String {
    if let Ok(id) = crate::repository::RepoId::discover(repo) {
        return id.name().to_string();
    }
    let main = crate::git::worktrees::main_repo_root(repo).unwrap_or_else(|_| repo.to_path_buf());
    main.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "loopflow".into())
}

/// The configured Linear or Asana tracker for one repository.
#[derive(Debug)]
#[non_exhaustive]
pub enum Tracker {
    Linear(LinearClient),
    Asana(AsanaClient),
    #[cfg(test)]
    Fake(std::sync::Arc<fake::Fake>),
}

impl Tracker {
    /// Repository-scoped access; Linear validates the repository's Team claim.
    pub(crate) async fn for_repository(store: &Store, repo: &Path) -> OpsResult<Self> {
        match transport(store, repo) {
            Some(TrackerConfig::Asana { team }) => asana(store, repo, &team).await,
            _ => Ok(Self::Linear(super::linear::linear_client(repo).await?)),
        }
    }

    /// Exact-item access for a Task that already names its planning identity.
    pub(crate) async fn for_items(store: &Store, repo: &Path) -> OpsResult<Self> {
        match transport(store, repo) {
            Some(TrackerConfig::Asana { team }) => asana(store, repo, &team).await,
            _ => Ok(Self::Linear(
                super::linear::issue_client(repo)
                    .await?
                    .for_repository(repo),
            )),
        }
    }

    /// A send carrying our own id cannot duplicate, so a lost reply repeats
    /// it: Linear comments take the id we give them, a relation reads what
    /// the tracker holds before adding one, and a PR link updates the
    /// attachment it recorded or finds the one Linear already has.
    pub fn idempotent(&self, kind: ActionKind) -> bool {
        match self {
            Self::Linear(_) => matches!(kind, ActionKind::Comment | ActionKind::Link),
            Self::Asana(_) => kind == ActionKind::Link,
            #[cfg(test)]
            Self::Fake(fake) => fake.idempotent.contains(&kind),
        }
    }

    pub(crate) async fn send(&self, store: &Store, repo: &Path, action: &TrackerAction) -> Sent {
        match self {
            Self::Linear(client) => client.send_action(store, repo, action).await,
            Self::Asana(client) => client.send_action(store, repo, action).await,
            #[cfg(test)]
            Self::Fake(fake) => fake.send(action).await,
        }
    }

    /// Read back the owner an action addresses, accepting what the tracker
    /// holds into the store. `Ok(None)`: the tracker has no such object.
    pub async fn look(
        &self,
        store: &Store,
        repo: &Path,
        action: &TrackerAction,
    ) -> Result<Option<Observed>, String> {
        match self {
            Self::Linear(client) => client.look_action(store, repo, action).await,
            Self::Asana(client) => client.look_action(store, repo, action).await,
            #[cfg(test)]
            Self::Fake(fake) => fake.look(action).await,
        }
    }

    async fn named_project(&self, key: &str) -> OpsResult<Option<TrackerProject>> {
        match self {
            Self::Linear(client) => client.named_project(key).await.map_err(message),
            Self::Asana(client) => client.named_project(key).await.map_err(message),
            #[cfg(test)]
            Self::Fake(_) => Ok(None),
        }
    }

    async fn create_project(
        &self,
        id: &str,
        team: &str,
        work: &WorkRow,
        status: ProjectStatus,
    ) -> OpsResult<TrackerProject> {
        match self {
            Self::Linear(client) => client.create_project(id, team, work, status).await,
            Self::Asana(client) => client.create_project(id, team, work, status).await,
            #[cfg(test)]
            Self::Fake(_) => Err(message("fake tracker creates no Projects")),
        }
    }

    pub(crate) async fn issue_ownership(
        &self,
        id: &str,
    ) -> TrackerResult<Option<(TrackerItem, Option<TrackerProject>)>> {
        match self {
            Self::Linear(client) => Ok(client.issue_ownership(id).await?),
            Self::Asana(client) => Ok(client.task(id).await?.map(|task| (task, None))),
            #[cfg(test)]
            Self::Fake(_) => Ok(None),
        }
    }

    /// Whether the tracker positively reports the item deleted: Linear's trash,
    /// Asana's missing task. A lookup that merely finds nothing is not evidence.
    pub async fn removed(&self, id: &str) -> TrackerResult<bool> {
        match self {
            Self::Linear(client) => Ok(client
                .issue_trash(id)
                .await?
                .is_some_and(|(trashed, _)| trashed)),
            Self::Asana(client) => Ok(client.task(id).await?.is_none()),
            #[cfg(test)]
            Self::Fake(_) => Ok(false),
        }
    }

    /// Items in the repository's planning scope changed since `since`: new items
    /// people created there and edits to known ones, with their events.
    pub(super) async fn changes(
        &self,
        scope: &str,
        since: Option<&str>,
        through: &str,
        live: &[String],
        finished: &[String],
    ) -> TrackerResult<(
        Vec<(TrackerItem, Option<TrackerProject>, TrackerEvent)>,
        String,
    )> {
        match self {
            Self::Linear(client) => Ok((
                client
                    .team_changes(scope, since, through, live, finished)
                    .await?,
                through.to_owned(),
            )),
            Self::Asana(client) => {
                let (changes, watermark) = client.changes(since, through, live, finished).await?;
                Ok((
                    changes
                        .into_iter()
                        .map(|(issue, event)| (issue, None, event))
                        .collect(),
                    watermark,
                ))
            }
            #[cfg(test)]
            Self::Fake(_) => Ok((Vec::new(), through.to_owned())),
        }
    }

    pub(crate) async fn fetch_issue(&self, id: &str) -> TrackerResult<TrackerEvent> {
        match self {
            Self::Linear(client) => Ok(client.fetch_issue(id).await?),
            Self::Asana(client) => client.fetch_issue(id).await,
            #[cfg(test)]
            Self::Fake(_) => Err(TrackerError::Message("fake tracker".into())),
        }
    }
}

async fn asana(store: &Store, repo: &Path, team: &str) -> OpsResult<Tracker> {
    let token =
        super::linear::resolve_planning_token(crate::provider_auth::Provider::Asana).await?;
    let repository = repository_name(repo);
    let path = repo.to_string_lossy().into_owned();
    let links = crate::store::run_sqlite(&store.sqlite, move |sqlite| {
        sqlite.linked_projects(&path, TrackerKind::Asana)
    })
    .await
    .map_err(message)?;
    #[cfg(any(test, feature = "test-support"))]
    if let Ok(url) =
        super::linear::LINEAR_TEST_CONTEXT.try_with(|context| context.graphql_url.clone())
    {
        return Ok(Tracker::Asana(
            AsanaClient::with_base_url(token, team, repository, url).with_project_links(links),
        ));
    }
    Ok(Tracker::Asana(
        AsanaClient::new(token, team, repository).with_project_links(links),
    ))
}

// ---- Shared by both trackers: owners and events in store words ----

pub(crate) fn message(error: impl std::fmt::Display) -> OpsError {
    OpsError::Message(error.to_string())
}

/// The value a `field` or `state` action sets.
pub(crate) fn value(action: &TrackerAction) -> OpsResult<WorkValue> {
    serde_json::from_value(action.value.clone()).map_err(message)
}

/// The values a `create` action starts its tracker object with.
pub(crate) fn values(action: &TrackerAction) -> OpsResult<Vec<WorkValue>> {
    loopflow_storage::work::edit::known_values(action.value.clone()).map_err(message)
}

/// The state a `state` action moves its Task to.
pub(crate) fn target_state(action: &TrackerAction) -> OpsResult<String> {
    let WorkValue::Disposition(disposition) = value(action)? else {
        return Err(message("state action holds no Disposition"));
    };
    disposition
        .planning_state
        .ok_or_else(|| message("state action names no state"))
}

/// The state a Task's tracker item is created in: the Task's own, else open.
pub(crate) async fn opening_state(store: &Store, task: &WorkId) -> OpsResult<String> {
    Ok(store
        .get_task(task)
        .await
        .map_err(message)?
        .and_then(|task| task.state)
        .unwrap_or_else(|| "unstarted".into()))
}

/// The uuid a creation carries as the tracker id: the owner's own.
pub(crate) fn creation_id(local: &str) -> OpsResult<String> {
    let raw = local.split_once('_').map_or(local, |(_, id)| id);
    Ok(uuid::Uuid::parse_str(raw).map_err(message)?.to_string())
}

/// The tracker id of a bound Task.
pub(crate) async fn remote_task(store: &Store, task: &WorkId) -> OpsResult<String> {
    let task = store
        .get_task(task)
        .await
        .map_err(message)?
        .ok_or_else(|| message("Task is missing"))?;
    Ok(task.tracker_id()?.as_str().to_owned())
}

/// The tracker id of the Task a creation or a parent edit names as parent.
/// `None` when it names none, or one the tracker does not hold: another
/// repository's, or one no tracker was ever sent.
pub(crate) async fn remote_parent(
    store: &Store,
    parent: Option<&WorkId>,
) -> OpsResult<Option<String>> {
    let Some(parent) = parent else {
        return Ok(None);
    };
    Ok(store
        .get_task(parent)
        .await
        .map_err(message)?
        .and_then(|task| task.tracker_id)
        .map(|id| id.as_str().to_owned()))
}

/// The tracker id of a bound Project.
pub(crate) async fn remote_project(
    store: &Store,
    work: &WorkId,
    tracker: TrackerKind,
) -> OpsResult<String> {
    let work = work.clone();
    crate::store::run_sqlite(&store.sqlite, move |sqlite| {
        sqlite.work_project(&work, tracker)
    })
    .await
    .map_err(message)?
    .ok_or_else(|| message("Project has no tracker link"))
}

/// Resolve current placement at send time, including queued issues from before
/// a Project was explicitly linked or unlinked.
pub(crate) async fn issue_project(
    store: &Store,
    task: &WorkId,
    tracker: TrackerKind,
) -> OpsResult<Option<String>> {
    let task = task.clone();
    crate::store::run_sqlite(&store.sqlite, move |sqlite| {
        sqlite.issue_project(&task, tracker)
    })
    .await
    .map_err(message)
}

/// What the tracker holds for a Task, as the values a Task action compares.
pub(crate) async fn observed_task(
    store: &Store,
    repo: &Path,
    tracker: TrackerKind,
    item: &TrackerItem,
) -> OpsResult<Observed> {
    let project = match &item.project_id {
        Some(external) => {
            let external = external.clone();
            let repo = repo.to_string_lossy().into_owned();
            crate::store::run_sqlite(&store.sqlite, move |sqlite| {
                sqlite.observed_project(&repo, tracker, &external)
            })
            .await
            .map_err(message)?
        }
        None => ObservedProject::Absent,
    };
    let parent = match &item.parent_id {
        Some(external) => store
            .get_task_by_issue(external)
            .await
            .ok()
            .flatten()
            .map(|task| task.id),
        None => None,
    };
    let mut values = vec![
        WorkValue::TaskTitle(Some(item.name.clone())),
        WorkValue::TaskDescription(Some(item.description.clone())),
        WorkValue::TaskAssignee(item.assignee.clone()),
        WorkValue::Disposition(Disposition {
            planning_state: item.state.clone(),
            planning_completed: i64::from(item.completed),
            planning_completed_at: item.completed_at.clone(),
        }),
    ];
    if item.parent_observed {
        values.push(WorkValue::TaskParent(parent));
    }
    Ok(Observed {
        remote_id: Some(item.id.clone()),
        revision: item.revision.clone(),
        project: Some(project),
        values,
        ..Observed::default()
    })
}

/// What the tracker holds for a Project.
pub(crate) fn observed_project(project: &TrackerProject) -> Observed {
    Observed {
        remote_id: Some(project.id.clone()),
        revision: project.revision.clone(),
        values: vec![
            WorkValue::ProjectName(Some(project.name.clone())),
            WorkValue::ProjectSummary(project.summary.clone()),
            WorkValue::ProjectDescription(project.description.clone()),
            WorkValue::ProjectStatus(project.status),
        ],
        ..Observed::default()
    }
}

async fn ingest_reply(
    store: &Store,
    repo: &Path,
    tracker: TrackerKind,
    reply: MutationReply,
) -> OpsResult<()> {
    let observed_at = now();
    match reply {
        MutationReply::Task(item, project) => {
            ingest_task(store, repo, &item, project.as_deref(), observed_at).await
        }
        MutationReply::Project(project) => {
            ingest_project_readback(store, repo, *project, observed_at, tracker).await
        }
    }
}

/// Accept a tracker's copy of one item into Work. Exact detail can establish
/// the saved Project's association without claiming a complete inventory
/// refresh; creation, readback and refresh share this path.
pub(crate) async fn ingest_task(
    store: &Store,
    repo: &Path,
    issue: &TrackerItem,
    project: Option<&TrackerProject>,
    observed_at: i64,
) -> OpsResult<()> {
    ingest_task_readback(
        store,
        repo,
        issue,
        project,
        observed_at,
        IssueRead::Snapshot,
    )
    .await
}

pub(crate) async fn ingest_task_readback(
    store: &Store,
    repo: &Path,
    issue: &TrackerItem,
    project: Option<&TrackerProject>,
    observed_at: i64,
    read: IssueRead,
) -> OpsResult<()> {
    let team = repository_scope(store, repo)?;
    if issue.team_id.as_deref() != Some(team.as_str()) {
        return Err(message(format!(
            "Task {} must belong to repository Team {team}",
            issue.identifier.as_deref().unwrap_or(&issue.id)
        )));
    }
    let tracker = queued_tracker(&store.sqlite, repo).unwrap_or(TrackerKind::Linear);
    let repo = repo.to_string_lossy().into_owned();
    let (issue, project) = (issue.clone(), project.cloned());
    crate::store::run_sqlite(&store.sqlite, move |sqlite| {
        loopflow_storage::sqlite::linear_events::accept_issue_readback(
            &sqlite,
            &repo,
            &issue,
            project.as_ref(),
            observed_at,
            tracker,
            read,
        )
    })
    .await
    .map_err(message)
}

pub(crate) async fn ingest_project_readback(
    store: &Store,
    repo: &Path,
    project: TrackerProject,
    observed_at: i64,
    tracker: TrackerKind,
) -> OpsResult<()> {
    let repo = repo.to_string_lossy().into_owned();
    crate::store::run_sqlite(&store.sqlite, move |sqlite| {
        loopflow_storage::sqlite::linear_events::accept_project_readback(
            &sqlite,
            &repo,
            &project,
            observed_at,
            tracker,
        )
    })
    .await
    .map_err(message)
}

pub(crate) fn now() -> i64 {
    time::OffsetDateTime::now_utc().unix_timestamp()
}

#[cfg(test)]
pub(crate) mod fake {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    use loopflow_storage::planning::rules::Observed;
    use loopflow_storage::sqlite::tracker_actions::{ActionKind, TrackerAction};

    use super::Sent;

    /// A tracker that confirms every send and answers looks from `held`.
    #[derive(Debug)]
    pub struct Fake {
        pub delay: std::time::Duration,
        pub idempotent: Vec<ActionKind>,
        pub held: Mutex<Option<Observed>>,
        pub requests: AtomicUsize,
    }

    impl Fake {
        pub fn new() -> Self {
            Self {
                delay: std::time::Duration::ZERO,
                idempotent: Vec::new(),
                held: Mutex::new(None),
                requests: AtomicUsize::new(0),
            }
        }

        pub fn requests(&self) -> usize {
            self.requests.load(Ordering::SeqCst)
        }

        async fn request(&self) {
            self.requests.fetch_add(1, Ordering::SeqCst);
            if !self.delay.is_zero() {
                tokio::time::sleep(self.delay).await;
            }
        }

        pub(super) async fn send(&self, action: &TrackerAction) -> Sent {
            self.request().await;
            Sent::acknowledged(
                Some("2026-11-16T00:00:00Z".into()),
                Some(format!("remote-{}", action.id)),
            )
        }

        pub(super) async fn look(
            &self,
            _action: &TrackerAction,
        ) -> Result<Option<Observed>, String> {
            self.request().await;
            Ok(self.held.lock().unwrap().clone())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::creation_id;

    use loopflow_model::id::WorkId;

    #[test]
    fn a_spoke_skips_checkout_settings_during_tracker_polling() {
        use crate::observe::thread_spawns;
        use crate::ops::plan_hub;
        use loopflow_model::durable::MachineId;

        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let home = tempfile::tempdir().unwrap();
        let _home =
            crate::config::environment::EnvVarGuard::set("LF_HOME", home.path().to_str().unwrap());
        let store =
            crate::store::opening::open_ephemeral(&home.path().join("loopflow.db")).unwrap();
        let repo = home.path().join("bare.git");
        crate::git::git_stdout(home.path(), &["init", "--bare", "bare.git"]).unwrap();

        // Discovering this repository requires Git when we carry its tracker.
        let before = thread_spawns();
        super::local_tracker(&store, &repo);
        assert!(thread_spawns() > before);

        plan_hub::set_hub(&store, Some(&MachineId::from_raw("peer"))).unwrap();
        assert!(!plan_hub::carries_tracker(&store, &repo.to_string_lossy()).unwrap());
        let before = thread_spawns();
        assert_eq!(super::local_tracker(&store, &repo), None);
        assert_eq!(thread_spawns(), before);
    }

    /// Linear and Asana carry the creation ID as the issue's identity, and
    /// every Machine imports an issue as `WorkId::from_issue`: a Task created
    /// here keeps its ID, and its notes, on every other Machine.
    #[test]
    fn a_created_task_imports_under_its_own_id() {
        for task in [WorkId::new(), WorkId::from_issue_uuid(uuid::Uuid::new_v4())] {
            assert_eq!(
                WorkId::from_issue(&creation_id(task.as_str()).unwrap()),
                task
            );
        }
    }
}
