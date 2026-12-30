//! Claim, move and unassign a Task. Commands already run on the Task's
//! writer: entry dispatch forwards them over `lf --machine` before they arrive.
use std::path::Path;
use tokio::time::Instant;

use crate::ops::{OpsError, OpsResult};
use crate::store::{StoreError, StoreResult};
use loopflow_model::durable::{Machine, MachineId, TaskOwnership, TaskOwnershipEntry, TaskRunsOn};
use loopflow_model::id::WorkId;
use loopflow_storage::sqlite::tracker_actions::ActionOwner;
use loopflow_storage::sqlite::work_moves::{MoveInFlight, MoveStage};
use loopflow_storage::sqlite::SqliteStore;
use loopflow_storage::work::task::Task;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OwnershipChange {
    Claim,
    /// Nobody owns it, and Linear shows no assignee.
    Unassign,
}

fn message(error: impl std::fmt::Display) -> OpsError {
    OpsError::Message(error.to_string())
}

/// A registered Machine label, this Machine's hostname, or a Machine id.
pub fn resolve_machine(store: &SqliteStore, target: &str) -> OpsResult<MachineId> {
    if let Some(machine) = crate::store::machines::machines(store)
        .map_err(message)?
        .into_iter()
        .find(|machine| machine.label.as_deref() == Some(target))
    {
        return Ok(machine.id);
    }
    if target == crate::store::ownership::local_label() {
        return Ok(crate::store::machines::local_machine(store)
            .map_err(message)?
            .id);
    }
    // A handoff needs only the target's identity, not a connection to it.
    MachineId::parse(target).map_err(|_| {
        message(format!(
            "{target} is neither a registered Machine label nor a Machine id; `lf machine add` it"
        ))
    })
}

pub fn change(repo: &Path, issue: &str, change: OwnershipChange) -> OpsResult<TaskOwnership> {
    super::task::block_on_task(async move {
        let (store, task) = super::task::resolve_saved_task(repo, None, issue).await?;
        let repository = super::task::repository_for_task(&store, &task)?;
        match &change {
            OwnershipChange::Claim => {
                crate::store::ownership::claim_task(&store.sqlite, &task.id).map_err(message)?;
            }
            OwnershipChange::Unassign => {
                super::task::unassign::release(&store, &task.id, &repository).await?;
            }
        }
        // The assignee and its sync run after a served answer, as one job.
        let (repo, id) = (repository.clone(), task.id.clone());
        if crate::journal::request::after_reply(move || {
            super::planning_sync::after_reply(|store| async move {
                sync_claim(&store, &repo, &id).await;
            })
        })
        .is_some()
        {
            sync_claim(&store, &repository, &task.id).await;
            super::planning_sync::report_pending(
                &store,
                &repository.to_string_lossy(),
                Some(&ActionOwner::Task(task.id.clone())),
            );
        }
        crate::store::ownership::task_ownership(&store.sqlite, &task.id).map_err(message)
    })
}

/// Place a Task and keep the exact claim, even if planning learns a later one.
pub fn hand_off(
    store: &crate::store::Store,
    task: &Task,
    target: &MachineId,
) -> OpsResult<TaskOwnershipEntry> {
    let repo = super::task::repository_for_task(store, task)?;
    let entry =
        crate::store::ownership::move_claim(&store.sqlite, &task.id, target).map_err(message)?;
    sync_ownership(store, &task.id, &repo);
    Ok(entry)
}

pub fn place_in_pool(
    store: &crate::store::Store,
    task: &Task,
    pool: &str,
) -> anyhow::Result<(Machine, TaskOwnershipEntry)> {
    let repo = super::task::repository_for_task(store, task)?;
    let result = match crate::store::rentals::place_in_pool(&store.sqlite, &task.id, pool) {
        Err(StoreError::Pool(refusal)) => return Err(refusal.into()),
        other => other?,
    };
    sync_ownership(store, &task.id, &repo);
    Ok(result)
}

/// Undo a placement after the destination confirmed nothing started there.
pub fn release_placement(
    store: &crate::store::Store,
    task: &Task,
    sent: &TaskOwnershipEntry,
) -> OpsResult<TaskOwnershipEntry> {
    let repo = super::task::repository_for_task(store, task)?;
    let entry =
        crate::store::ownership::hand_back(&store.sqlite, &task.id, sent).map_err(message)?;
    sync_ownership(store, &task.id, &repo);
    Ok(entry)
}

fn sync_ownership(store: &crate::store::Store, task: &WorkId, repo: &Path) {
    crate::runtime::block_on(super::planning_sync::sync_after_save(
        store,
        &repo.to_string_lossy(),
        Some(&ActionOwner::Task(task.clone())),
    ));
}

pub(crate) async fn sync_claim(store: &crate::store::Store, repository: &Path, task: &WorkId) {
    let until = super::planning_sync::save_deadline();
    assert_assignee(&store.sqlite, repository, task, until).await;
    super::planning_sync::sync_saved(
        store,
        &repository.to_string_lossy(),
        Some(&ActionOwner::Task(task.clone())),
        until,
    )
    .await;
}

/// While this Machine holds an unsuperseded claim, Linear shows its person as
/// assignee. The person is the Linear viewer on this Machine, which is also
/// who this Machine belongs to (`people` id `linear:<viewer>`). Without a viewer
/// the assignee is left alone; ownership is already saved.
pub(crate) async fn assert_assignee(
    store: &SqliteStore,
    repository: &Path,
    task: &WorkId,
    until: Instant,
) {
    if crate::ops::tracker::local_tracker(store, repository)
        != Some(loopflow_storage::planning_sync::TrackerKind::Linear)
    {
        return;
    }
    ensure_linear_viewer(store, repository, until).await;
    if let Err(error) = store.assert_linear_assignee(task) {
        tracing::warn!(%task, %error, "Linear assignee was not queued");
    }
}

pub(super) async fn refresh_linear_viewer(store: &SqliteStore, repository: &Path) {
    ensure_linear_viewer(
        store,
        repository,
        Instant::now() + std::time::Duration::from_secs(5),
    )
    .await;
}

async fn ensure_linear_viewer(store: &SqliteStore, repository: &Path, until: Instant) {
    match store.needs_linear_viewer() {
        Ok(true) => {}
        Ok(false) => return,
        Err(error) => {
            tracing::warn!(%error, "could not check Linear identity");
            return;
        }
    }
    let viewer = tokio::time::timeout_at(until, async {
        super::linear::issue_client(repository)
            .await?
            .viewer_id()
            .await
            .map_err(message)
    })
    .await
    .unwrap_or_else(|_| Err(message("request timed out")));
    match viewer {
        Ok(viewer) => {
            let name = crate::config::participant_name_in(repository)
                .ok()
                .flatten();
            if let Err(error) =
                store.record_local_person(&format!("linear:{viewer}"), name.as_deref())
            {
                tracing::warn!(%error, "the Linear viewer was not recorded as this Machine's person");
            }
        }
        Err(error) => {
            crate::journal::request::diagnostic(format_args!(
                "warning: Linear viewer unavailable ({error}); the assignee is unchanged"
            ));
        }
    }
}

/// `Runs on mini since Nov 12 10:42`.
pub fn runs_elsewhere(runs_on: &TaskRunsOn) -> String {
    format!(
        "Runs on {} since {}",
        runs_on.machine.name(),
        crate::output::format_time(runs_on.since)
    )
}

/// `Not checked out on mini`: this Machine has no checkout of the Task, so it
/// shows no path, whichever Machine runs it.
pub fn not_checked_out_here() -> String {
    format!(
        "Not checked out on {}",
        crate::store::ownership::local_label()
    )
}

/// A move of the Task this Machine began that has not arrived, with the
/// command that carries it on: `Moving to mini since Nov 12 10:42: not sent`
/// or `…: sent, arrival unknown`, since when the move began. `None` when no move
/// is in flight.
pub fn moving_here(task: &WorkId, identifier: &str) -> OpsResult<Option<String>> {
    let Some(store) = crate::store::read_existing_registry().map_err(message)? else {
        return Ok(None);
    };
    let Some(moving) = store.sqlite.task_move_in_flight(task).map_err(message)? else {
        return Ok(None);
    };
    describe_move(&store.sqlite, identifier, &moving)
        .map(Some)
        .map_err(message)
}

/// [`describe_check`], read against this Machine's registry.
pub fn checked_here(task: &WorkId, identifier: &str) -> OpsResult<Option<String>> {
    let Some(store) = crate::store::read_existing_registry().map_err(message)? else {
        return Ok(None);
    };
    describe_check(&store.sqlite, task, identifier).map_err(message)
}

/// A move of the Task another Machine checked with this one, and the command
/// that asks that Machine for it: `Checked move from laptop at Nov 12 10:42`.
/// A past check: the source may have taken the Task back since.
pub(crate) fn describe_check(
    store: &SqliteStore,
    task: &WorkId,
    identifier: &str,
) -> StoreResult<Option<String>> {
    let Some(check) = store.task_move_check(task)? else {
        return Ok(None);
    };
    let from = &check.from_machine_id;
    let from = crate::store::machines::machine_by_id(store, from)?
        .map_or_else(|| from.to_string(), |machine| machine.name());
    Ok(Some(format!(
        "Checked move from {from} at {}\n  retry: lf work move {identifier} --to {}",
        crate::output::format_time(check.at),
        crate::store::ownership::local_label(),
    )))
}

/// [`moving_here`]'s lines for `moving`.
pub(crate) fn describe_move(
    store: &SqliteStore,
    identifier: &str,
    moving: &MoveInFlight,
) -> StoreResult<String> {
    let (place, line) = moving_to(store, moving)?;
    Ok(format!("{line}\n{}", ways_out(identifier, &place)))
}

/// What to run for a move to `place` that has not arrived: the same move
/// again, or, while `place` stays out of reach, claiming the Task here, which
/// asks the target first to resolve a lost arrival acknowledgement. An
/// unreachable target may still be running it.
pub(crate) fn ways_out(identifier: &str, place: &str) -> String {
    format!(
        "  retry: lf work move {identifier} --to {place}\n  take back: lf task claim {identifier}"
    )
}

/// The line a list shows for a Task whose move from here has not arrived,
/// without the retry. `None` when no move is in flight.
pub fn move_line(store: &SqliteStore, task: &WorkId) -> StoreResult<Option<String>> {
    let Some(moving) = store.task_move_in_flight(task)? else {
        return Ok(None);
    };
    Ok(Some(moving_to(store, &moving)?.1))
}

/// The Machine `moving` names and its one line, without the retry:
/// `Moving to mini since Nov 12 10:42: sent, arrival unknown`.
fn moving_to(store: &SqliteStore, moving: &MoveInFlight) -> StoreResult<(String, String)> {
    let to = &moving.to_machine_id;
    let place = crate::store::machines::machine_by_id(store, to)?
        .map_or_else(|| to.to_string(), |machine| machine.name());
    let progress = match moving.stage {
        MoveStage::Leaving { .. } => "not sent",
        MoveStage::Sent { .. } => "sent, arrival unknown",
    };
    let line = format!(
        "Moving to {place} since {}: {progress}",
        crate::output::format_time(moving.at)
    );
    Ok((place, line))
}

pub fn render(ownership: &TaskOwnership) -> String {
    let mut lines = vec![match &ownership.owner {
        Some(owner) => format!("Owner: {owner}"),
        None => "Unowned".to_string(),
    }];
    if let Some(later) = &ownership.superseded_by {
        lines.push(format!("Also claimed later by {later}"));
    }
    for entry in &ownership.log {
        lines.push(format!(
            "  {}  {}  {}",
            crate::output::format_time(entry.at),
            entry.kind.label(),
            entry.owner()
        ));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::render;
    use loopflow_model::durable::{
        MachineId, OwnershipEntryId, OwnershipKind, TaskOwnership, TaskOwnershipEntry,
    };
    use loopflow_model::id::WorkId;

    /// Lee's ownership log holding one `kind` entry on lee-mbp.
    fn lees(kind: OwnershipKind) -> TaskOwnership {
        TaskOwnership {
            owner: None,
            superseded_by: None,
            log: vec![TaskOwnershipEntry {
                id: OwnershipEntryId::new(),
                task_id: WorkId::new(),
                kind,
                person: Some("Lee".into()),
                person_key: None,
                person_id: None,
                machine_id: Some(MachineId::new()),
                machine_label: Some("lee-mbp".into()),
                writer_machine_id: None,
                at: 1_792_600_000,
                order: None,
                seen: None,
            }],
        }
    }

    #[test]
    fn log_lines_read_as_a_time_and_a_person_on_a_named_machine() {
        let rendered = render(&lees(OwnershipKind::Claim));
        let line = rendered.lines().nth(1).unwrap();
        assert!(line.ends_with("  claim  Lee on lee-mbp"), "{line}");
        assert!(!line.contains("1792600000"), "{line}");
    }

    #[test]
    fn an_unassign_reads_as_unassign_and_is_stored_as_released() {
        let ownership = lees(OwnershipKind::Unassign);
        let rendered = render(&ownership);
        let line = rendered.lines().nth(1).unwrap();
        assert!(line.ends_with("  unassign  Lee on lee-mbp"), "{line}");
        let wire = serde_json::to_value(&ownership.log[0]).unwrap();
        assert_eq!(wire["kind"], "unclaim");
    }
}
