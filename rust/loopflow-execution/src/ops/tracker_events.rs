//! Turn a tracker read into durable Task direction.
//!
//! Someone editing a tracker item's title or description or adding a comment
//! appends an ordered Steer. This module maps one event onto that input
//! spine, and [`Store::apply_tracker_event`] persists it atomically.
//! Exactly-once, the baseline, and the monotonic-revision guard all live in the
//! store; refresh supplies events without proposing a second write.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, SystemTime};

use futures_util::{stream, StreamExt};
use sha2::{Digest, Sha256};
use time::OffsetDateTime;

use super::tracker::{drain::Scope, message};
use super::OpsResult;
use crate::store::{SharedStore, Store};
use loopflow_model::durable::TaskId;
use loopflow_storage::sqlite::planning_scope_checks::ScopeCheck;
use loopflow_storage::work::task::Task;

pub(crate) async fn refresh_task_comments(store: &SharedStore, task: &Task) -> OpsResult<()> {
    // A command can outlive export or a mapping change. Observe the current link;
    // pending outbound writes do not own or pause this input stream.
    let task = store
        .get_task(&task.id)
        .await
        .map_err(message)?
        .ok_or_else(|| message(format!("Task {} is missing", task.id)))?;
    let Some(issue) = &task.tracker_id else {
        return Ok(());
    };
    let repository = super::task::repository_for_task(store, &task)?;
    let tracker = super::tracker::local_tracker(&store.sqlite, &repository);
    if tracker.is_none() {
        return Ok(());
    }
    // The Team delta carries this issue's new comments; a current one needs no
    // per-issue read.
    if team_current(store, &repository.to_string_lossy()).await {
        return Ok(());
    }
    let client = super::tracker::Tracker::for_items(store, &repository).await?;
    // A coworker deleted the item: remove the Task from the plan, keeping its work.
    if client.removed(issue.as_str()).await.map_err(message)? {
        store
            .sqlite
            .record_tracker_event(issue.as_str(), None, true)
            .map_err(message)?;
        return Ok(());
    }
    if tracker == Some(loopflow_storage::planning_sync::TrackerKind::Linear) {
        super::task_ownership::refresh_linear_viewer(&store.sqlite, &repository).await;
    }
    let mut event = client.fetch_issue(issue.as_str()).await.map_err(message)?;
    exclude_asana_echoes(store, &task, &client, &mut event)?;
    // Linear's team feed accepts tracker edits into Work. Asana has
    // none, so an exact Asana read applies the change: a renamed or completed task
    // updates the Task while queued edits remain ready to send.
    if !matches!(client, super::tracker::Tracker::Linear(_)) {
        if let Some((item, project)) = client
            .issue_ownership(issue.as_str())
            .await
            .map_err(message)?
        {
            super::tracker::ingest_task(
                store,
                &repository,
                &item,
                project.as_ref(),
                OffsetDateTime::now_utc().unix_timestamp(),
            )
            .await?;
        }
    }
    store
        .apply_tracker_event(&task.id, event, OffsetDateTime::now_utc(), tracker)
        .await
        .map_err(message)?;
    Ok(())
}

/// Leave confirmed stories on their original local comments, including hidden
/// markers. Possible echoes without a story ID cannot safely steer the Task
/// or settle a send. A matching queued comment has never left this Machine.
fn exclude_asana_echoes(
    store: &Store,
    task: &Task,
    client: &super::tracker::Tracker,
    event: &mut loopflow_storage::planning::TrackerEvent,
) -> OpsResult<()> {
    if event.comments.is_empty() || !matches!(client, super::tracker::Tracker::Asana(_)) {
        return Ok(());
    }
    let receipts = store
        .sqlite
        .asana_comment_receipts(&task.id)
        .map_err(message)?;
    let possible_echoes: HashSet<_> = receipts
        .unidentified_bodies
        .iter()
        .map(|body| crate::asana::comment_markdown(body))
        .collect();
    event.comments.retain(|story| {
        !receipts.story_ids.contains(&story.id) && !possible_echoes.contains(&story.body)
    });
    Ok(())
}

/// Bring the repository's planning scope (a Linear Team or Asana project) up
/// to date: items people created or edited there become or
/// update Tasks. Freshness belongs to the scope, even when several repositories
/// or processes share it.
#[cfg(test)]
pub(crate) async fn check_repository(store: &Store, repository: &str) -> OpsResult<bool> {
    check_scope(store, repository, fresh_for(repository)).await
}

/// `check_repository` unless a check started within `fresh_for` seconds.
async fn check_scope(store: &Store, repository: &str, fresh_for: i64) -> OpsResult<bool> {
    let planning_connected =
        super::tracker::local_tracker(&store.sqlite, Path::new(repository)).is_some();
    if !planning_connected {
        return Ok(false);
    }
    let repo = Path::new(repository);
    let scope = super::tracker::delta_scope(repo)?;
    let key = format!("{:x}", Sha256::digest(scope.as_bytes()));
    let path = store
        .sqlite
        .home_dir()
        .map_err(message)?
        .join("locks/linear-teams")
        .join(key);
    let Some(_lock) = super::tracker::drain::lock_delivery(&path)? else {
        return Ok(false);
    };
    let now = OffsetDateTime::now_utc();
    let ScopeCheck::Started { since } = store
        .sqlite
        .begin_scope_check(&scope, now.unix_timestamp(), fresh_for)
        .map_err(message)?
    else {
        return Ok(false);
    };
    let mut scope_matches = HashMap::from([(repo.to_path_buf(), true)]);
    let mut same_scope = |repo: &Path| {
        *scope_matches.entry(repo.to_path_buf()).or_insert_with(|| {
            super::tracker::local_tracker(&store.sqlite, repo).is_some()
                && super::tracker::delta_scope(repo).is_ok_and(|other| other == scope)
        })
    };
    let mut live = Vec::new();
    let mut finished = Vec::new();
    let tracker = super::tracker::queued_tracker(repo)
        .ok_or_else(|| message("tracker configuration changed during refresh"))?;
    let mut project_repos = HashMap::new();
    let mut linear_repos = Vec::new();
    let repositories = store.sqlite.tracked_repositories().map_err(message)?;
    for path in std::iter::once(repository).chain(
        repositories
            .iter()
            .map(String::as_str)
            .filter(|path| *path != repository),
    ) {
        if same_scope(Path::new(path)) {
            if tracker == loopflow_storage::planning_sync::TrackerKind::Linear {
                linear_repos.push(path);
            }
            let (open, closed) = store.sqlite.tracked_issue_ids(path).map_err(message)?;
            live.extend(open);
            finished.extend(closed);
            for external in store
                .sqlite
                .linked_projects(path, tracker)
                .map_err(message)?
            {
                project_repos.entry(external).or_insert(path);
            }
        }
    }
    let through = now
        .format(&time::format_description::well_known::Rfc3339)
        .map_err(message)?;
    let client = super::tracker::Tracker::for_items(store, repo).await?;
    let (changes, watermark) = client
        .changes(&scope, since.as_deref(), &through, &live, &finished)
        .await
        .map_err(message)?;
    if tracker == loopflow_storage::planning_sync::TrackerKind::Linear {
        super::task_ownership::refresh_linear_viewer(&store.sqlite, repo).await;
    }
    let changed = !changes.is_empty();
    for (issue, project, event) in changes {
        // Provider filters limit traffic; the current local decision still wins
        // when completion races the request.
        let existing = store.get_task_by_issue(&issue.id).await.map_err(message)?;
        if let Some(task) = &existing {
            if store
                .task_state(&task.id)
                .await
                .map_err(message)?
                .is_terminal()
            {
                continue;
            }
        }
        let owner = if let Some(task) = &existing {
            super::task::repository_for_task(store, task)?
                .display()
                .to_string()
        } else {
            issue
                .project_id
                .as_ref()
                .and_then(|id| project_repos.get(id).copied())
                .unwrap_or(repository)
                .to_owned()
        };
        super::tracker::ingest_task_readback(
            store,
            std::path::Path::new(&owner),
            &issue,
            project.as_ref(),
            now.unix_timestamp(),
            loopflow_storage::sqlite::linear_events::IssueRead::TeamDelta,
        )
        .await?;
        if let Some(task) = store.get_task_by_issue(&issue.id).await.map_err(message)? {
            let mut event = event;
            exclude_asana_echoes(store, &task, &client, &mut event)?;
            store
                .apply_tracker_event(&task.id, event, now, Some(tracker))
                .await
                .map_err(message)?;
        }
    }
    store
        .sqlite
        .finish_scope_check(&scope, &watermark, &linear_repos)
        .map_err(message)?;
    Ok(changed)
}

/// Seconds a finished scope delta answers reads. Linear's stretches as its
/// shared budget falls; Asana keeps the healthy window.
fn fresh_for(repository: &str) -> i64 {
    if crate::ops::tracker::queued_tracker(std::path::Path::new(repository))
        == Some(loopflow_storage::planning_sync::TrackerKind::Linear)
    {
        crate::linear::delta_fresh_secs()
    } else {
        crate::linear::HEALTHY_FRESH_SECS
    }
}

/// The owner checks for incoming direction even between provider boundaries.
const OWNER_CHECK_INTERVAL: Duration = Duration::from_secs(30);

/// Check the server's owned work, or a Graph's one Task for the life of
/// its agent step. A busy database must leave the Graph free to interrupt
/// its child. Only the bounded check occupies a blocking thread.
pub async fn watch_owned_work(graph_task: Option<TaskId>) {
    if graph_task.is_some() {
        // The Graph already refreshed planning before launching this step.
        tokio::time::sleep(OWNER_CHECK_INTERVAL).await;
    }
    loop {
        let task = graph_task.clone();
        let checked = crate::journal::request::spawn_blocking(move || {
            tokio::runtime::Handle::current().block_on(async move {
                match crate::store::open_existing_store().await.map_err(message)? {
                    Some(store) => check_owned_work(&store, task.as_ref()).await,
                    None => Ok(SystemTime::now() + OWNER_CHECK_INTERVAL),
                }
            })
        })
        .await;
        let delay = match checked {
            Ok(Ok(due)) => due.duration_since(SystemTime::now()).unwrap_or_default(),
            failed => {
                tracing::warn!(?failed, "could not check owned work for incoming direction");
                OWNER_CHECK_INTERVAL
            }
        };
        tokio::time::sleep(delay).await;
    }
}

/// Read the plan for this Machine's open work. A running Graph needs only
/// its Task's repository. All readers share the scope lock and last attempt.
pub(crate) async fn check_owned_work(
    store: &Store,
    task: Option<&TaskId>,
) -> OpsResult<SystemTime> {
    let next_inventory = SystemTime::now() + OWNER_CHECK_INTERVAL;
    let repositories = if let Some(task) = task {
        if !store.sqlite.task_claimed_here(task).map_err(message)?
            || store.task_state(task).await.map_err(message)?.is_terminal()
        {
            return Ok(next_inventory);
        }
        let scope = store.sqlite.task_scope(task).map_err(message)?;
        store
            .sqlite
            .repository_path(&scope.repository)
            .map_err(message)?
            .into_iter()
            .collect::<BTreeSet<_>>()
    } else {
        let machine = store.sqlite.saved_local_machine().map_err(message)?;
        store
            .sqlite
            .held_planning_scope(&machine.id)
            .map_err(message)?
            .repositories
            .into_values()
            .map(|(_, repo)| repo)
            .collect()
    };
    let next_check = stream::iter(repositories)
        .map(|repo| async move {
            let window = fresh_for(&repo).max(OWNER_CHECK_INTERVAL.as_secs() as i64);
            if super::tracker::local_tracker(&store.sqlite, Path::new(&repo)).is_none() {
                return next_inventory;
            }
            try_check_scope(store, &repo, window).await;
            let next = super::tracker::delta_scope(Path::new(&repo))
                .and_then(|scope| store.sqlite.last_scope_attempt(&scope).map_err(message));
            // Wake when the shared attempt expires, even if another reader made it.
            match next {
                Ok(Some(at)) => OffsetDateTime::from_unix_timestamp(at.saturating_add(window))
                    .ok()
                    .map(SystemTime::from)
                    .filter(|due| *due > SystemTime::now())
                    .unwrap_or(next_inventory),
                Ok(None) => next_inventory,
                Err(error) => {
                    tracing::debug!(%repo, %error, "plan check time unavailable");
                    next_inventory
                }
            }
        })
        .buffer_unordered(4)
        .fold(next_inventory, |earliest, due| {
            std::future::ready(earliest.min(due))
        })
        .await;
    Ok(next_check)
}

/// The one freshness check for Linear reads: bring the repository's Team
/// delta up to date (a no-op inside its window), then report whether local
/// state is current enough to answer in place of a per-item read.
pub(crate) async fn team_current(store: &Store, repository: &str) -> bool {
    if super::tracker::local_tracker(&store.sqlite, Path::new(repository))
        != Some(loopflow_storage::planning_sync::TrackerKind::Linear)
    {
        return false;
    }
    try_check_scope(store, repository, fresh_for(repository)).await;
    let Ok(scope) = super::tracker::delta_scope(std::path::Path::new(repository)) else {
        return false;
    };
    store
        .sqlite
        .linear_team_current(
            &scope,
            OffsetDateTime::now_utc().unix_timestamp(),
            crate::linear::delta_fresh_secs(),
        )
        .unwrap_or(false)
}

/// A failed scope check leaves the saved plan available.
pub(super) async fn try_check_scope(store: &Store, repository: &str, fresh_for: i64) -> bool {
    match check_scope(store, repository, fresh_for).await {
        Ok(changed) => changed,
        Err(error) => {
            tracing::debug!(%repository, %error, "tracker check pending");
            false
        }
    }
}

/// Exchange changes and retain local planning when the tracker is unavailable.
pub async fn sync_repository(store: &Store, repository: &str) -> bool {
    sync_scope(store, repository, fresh_for(repository), Scope::All).await
}

/// An explicit planning refresh: the scope delta, however recently a check
/// started, then pending deliveries. It runs before the Wave inventory, which
/// would otherwise learn a remote completion first and leave the delta skipping
/// that finished Task's other changes, such as a comment made alongside it.
pub(crate) async fn refresh_repository(store: &Store, repository: &str, scope: Scope<'_>) -> bool {
    sync_scope(store, repository, 0, scope).await
}

async fn sync_scope(store: &Store, repository: &str, fresh_for: i64, scope: Scope<'_>) -> bool {
    let changed = try_check_scope(store, repository, fresh_for).await;
    if let Err(error) =
        super::tracker::drain::drain_repository(store, repository, scope, None).await
    {
        tracing::debug!(%error, "tracker actions pending");
    }
    changed
}
