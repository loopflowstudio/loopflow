//! Rank edits reorder siblings within a Project or the repository's standalone
//! Tasks. A Project's new order is one `order` action: the desired list, which
//! its tracker turns into moves against the tracker's complete list.

use super::planning_write::{self, WriteOrigin};
use super::tracker_actions::{self, ActionKind, ActionOwner};
use super::work_detail::work_kind_sql;
use super::work_records::PROJECT_DESTINATION;
use crate::work::ancestry::{nearest_area, nearest_project_link, placement_subtree};
use loopflow_model::durable::RepositoryId;
use loopflow_model::plan::WorkValue as Edit;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::json;

use crate::work::task::Task;
use crate::{StoreError, StoreResult};
use loopflow_model::id::WorkId;

pub(super) fn reorder_in(conn: &Connection, task: &Task, rank: u32) -> StoreResult<()> {
    let (work, provider) = scope_for_work(conn, &task.id)?;
    let mut order = members_in(conn, work.as_str(), provider.as_deref())?;
    let from = order
        .iter()
        .position(|id| id == task.id.as_str())
        .ok_or(StoreError::NotFound)?;
    let to = (rank as usize).min(order.len() - 1);
    if from != to {
        let moved = order.remove(from);
        order.insert(to, moved);
        if provider.is_some() {
            enqueue_order(conn, &work, &order)?;
        }
        apply_order(conn, &order, WriteOrigin::Local)?;
    }
    Ok(())
}

/// Ranks are sort keys. Every board is a subset of its repository, so one
/// index seek appends to any board, even when its keys have gaps.
pub(super) fn next_rank(conn: &Connection, repository: &RepositoryId) -> StoreResult<u32> {
    Ok(conn
        .prepare_cached("SELECT COALESCE(MAX(planning_rank)+1,0) FROM tasks WHERE sync_channel=?1")?
        .query_row([repository.as_str()], |row| row.get(0))?)
}

fn scope_for_work(conn: &Connection, id: &WorkId) -> StoreResult<(WorkId, Option<String>)> {
    let start = "t.parent_task_id";
    let link = nearest_project_link(start, "NULL");
    let area = nearest_area(start);
    Ok(conn
        .prepare_cached(&format!(
            "SELECT COALESCE(l.work_id,{area},t.repository_id),l.provider
             FROM tasks t LEFT JOIN work_links l ON l.id={link} WHERE t.id=?1",
        ))?
        .query_row([id], |row| Ok((row.get(0)?, row.get(1)?)))?)
}

/// Queue a newly bound Project's local order, which its Tasks may have taken
/// while no tracker held it. One Task has no order to send.
pub(super) fn send_local_order_in(conn: &Connection, project: &WorkId) -> StoreResult<()> {
    if let Some(provider) = super::work_records::project_provider(conn, project)? {
        let order = members_in(conn, project.as_str(), Some(&provider))?;
        if order.len() > 1 {
            enqueue_order(conn, project, &order)?;
        }
    }
    Ok(())
}

/// Queue `order` as `project`'s desired order, against the tracker's.
fn enqueue_order(conn: &Connection, project: &WorkId, order: &[String]) -> StoreResult<()> {
    let base = observed_order(conn, project)?.map(|value| json!({"value": value}));
    tracker_actions::enqueue(
        conn,
        &ActionOwner::Project(project.clone()),
        ActionKind::Order,
        None,
        &json!(order),
        base.as_ref(),
    )?;
    Ok(())
}

fn order_member() -> String {
    format!(
        "t.planning_deleted_at IS NULL AND {}='task'",
        work_kind_sql("t")
    )
}

/// The members in rank order, with id breaking ties.
pub(super) fn members_in(
    conn: &Connection,
    work: &str,
    provider: Option<&str>,
) -> StoreResult<Vec<String>> {
    let placement = placement_subtree("?1", "?2");
    let mut query = conn.prepare_cached(&format!(
        "{placement} SELECT t.id FROM placement member CROSS JOIN tasks t ON t.id=member.id
         WHERE {}
         ORDER BY t.planning_rank,t.id",
        order_member(),
    ))?;
    let rows = query.query_map(params![work, provider], |row| row.get(0))?;
    rows.collect::<Result<_, _>>().map_err(Into::into)
}

/// The tracker's order of a Project's Tasks: their observed items by rank.
/// `None` when the Project has no tracker Project.
pub(super) fn observed_order(
    conn: &Connection,
    project: &WorkId,
) -> StoreResult<Option<Vec<String>>> {
    let bound: Option<(String, String, String, String)> = conn
        .prepare_cached(&format!(
            "WITH binding AS (SELECT l.repo_id,l.provider,l.external_id,l.work_id {PROJECT_DESTINATION})
             SELECT o.repo,o.tracker,o.id,b.work_id FROM binding b
             JOIN repository_plans r ON r.id=b.repo_id
             JOIN tracker_projects o ON (o.repo,o.tracker,o.id)=(r.repo,b.provider,b.external_id)"
        ))?
        .query_row(params![project.as_str(), Option::<String>::None], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .optional()?;
    let Some((repo, tracker, external, work)) = bound else {
        return Ok(None);
    };
    let placement = placement_subtree("?4", "?2");
    let mut query = conn.prepare_cached(&format!(
        "{placement} SELECT t.id FROM placement member CROSS JOIN tasks t ON t.id=member.id
         JOIN tracker_items i ON (i.repo,i.tracker,i.id)=(?1,?2,t.external_issue_id)
         WHERE i.project_id=?3 AND t.planning_deleted_at IS NULL ORDER BY i.rank,i.id",
    ))?;
    let rows = query.query_map(params![repo, tracker, external, work], |row| {
        row.get::<_, String>(0)
    })?;
    Ok(Some(rows.collect::<Result<_, _>>()?))
}

/// Keep newly observed members next to their next known neighbour; retain local
/// members awaiting export. Both projection and delivery use this same merge.
pub fn include_members(desired: &[String], observed: &[String]) -> Vec<String> {
    let mut result = desired.to_vec();
    for (position, id) in observed.iter().enumerate() {
        if !result.contains(id) {
            let before = observed[position + 1..]
                .iter()
                .find_map(|next| result.iter().position(|known| known == next))
                .unwrap_or(result.len());
            result.insert(before, id.clone());
        }
    }
    result
}

pub(crate) fn observe_in(
    conn: &Connection,
    project: &WorkId,
    external: &str,
    observed: &[String],
) -> StoreResult<bool> {
    if let Some(previous) = observed_order(conn, project)? {
        // List omission proves neither deletion nor a completed membership move.
        if previous.iter().any(|id| !observed.contains(id)) {
            return Ok(false);
        }
    }
    // The tracker's complete list answers an attempted order the way the
    // drain's look would; the newest unconfirmed order is local intent.
    let mut pending = None;
    for action in tracker_actions::unconfirmed_for_in(conn, &ActionOwner::Project(project.clone()))?
    {
        if action.kind != ActionKind::Order {
            continue;
        }
        if action
            .project_destination()
            .is_some_and(|destination| destination != external)
        {
            continue;
        }
        if action.phase == tracker_actions::ActionPhase::Sent {
            let seen = crate::planning::rules::Observed {
                order: Some(observed.to_vec()),
                ..Default::default()
            };
            if let crate::planning::rules::Decision::Resolve(resolution) =
                crate::planning::rules::decide(&action, Some(&seen), false)
            {
                tracker_actions::resolve_in(conn, &action.id, &resolution)?;
                continue;
            }
        }
        pending = Some(action);
    }
    if let Some(action) = pending {
        // A previous send may have landed after this reorder was queued.
        // A retry must compare against the order this send will replace.
        if action.phase == tracker_actions::ActionPhase::Queued {
            let base = json!({"value": observed});
            if action.base.as_ref() != Some(&base) {
                conn.execute(
                    "UPDATE tracker_actions SET base_json=?2 WHERE id=?1",
                    params![action.id, base.to_string()],
                )?;
            }
        }
        let desired = current_members(conn, project, serde_json::from_value(action.value)?)?;
        apply_order(
            conn,
            &include_members(&desired, observed),
            WriteOrigin::Tracker,
        )?;
    } else {
        apply_order(conn, observed, WriteOrigin::Tracker)?;
    }
    Ok(true)
}

fn current_members(
    conn: &Connection,
    project: &WorkId,
    mut desired: Vec<String>,
) -> StoreResult<Vec<String>> {
    let members = match super::work_records::project_provider(conn, project)? {
        Some(provider) => members_in(conn, project.as_str(), Some(&provider))?,
        None => Vec::new(),
    }
    .into_iter()
    .collect::<std::collections::HashSet<_>>();
    desired.retain(|id| members.contains(id));
    Ok(desired)
}

// Both the sibling list and the accepted tracker list select current members
// inside the transaction that writes their ranks.
fn apply_order(conn: &Connection, order: &[String], origin: WriteOrigin) -> StoreResult<()> {
    let mut unchanged = conn.prepare_cached("SELECT planning_rank = ?2 FROM tasks WHERE id=?1")?;
    for (rank, id) in order.iter().enumerate() {
        let rank = rank as u32;
        if unchanged.query_row(params![id, rank], |row| row.get::<_, bool>(0))? {
            continue;
        }
        planning_write::write(
            conn,
            &crate::work::edit::WorkEdit::for_target(id, &[Edit::TaskRank(rank)]),
            origin,
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn append_preserves_order_across_named_issues_and_restores() {
        let home = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&home.path().join("db")).unwrap();
        let repo = crate::test_fixture::repository(&store, "/repo");
        let append = || {
            store
                .create_task(&crate::work::task::NewTask {
                    id: WorkId::new(),
                    repository_id: repo.clone(),
                    project_id: None,
                    parent_task_id: None,
                    title: "Append".into(),
                    description: String::new(),
                    due_date: None,
                })
                .unwrap()
        };
        let named = append();
        store.conn.lock().unwrap().execute(
            "UPDATE tasks SET short_name='named',external_issue_id='ticket',planning_rank=42 WHERE id=?1",
            [&named.id],
        ).unwrap();
        let hidden = append();
        assert!(hidden.rank > 42);
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE tasks SET planning_deleted_at=1 WHERE id=?1",
                [&hidden.id],
            )
            .unwrap();
        let last = append();
        assert!(last.rank > hidden.rank);
        let conn = store.conn.lock().unwrap();
        conn.execute(
            "UPDATE tasks SET planning_deleted_at=NULL WHERE id=?1",
            [&hidden.id],
        )
        .unwrap();
        assert_eq!(
            members_in(&conn, repo.as_str(), None).unwrap(),
            [named.id.as_str(), hidden.id.as_str(), last.id.as_str()]
        );
    }

    #[test]
    fn personal_root_is_never_an_order_member() {
        let home = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&home.path().join("loopflow.db")).unwrap();
        crate::test_fixture::repository(&store, "/saved/repository");
        let conn = store.conn.lock().unwrap();
        let member: bool = conn
            .query_row(
                &format!("SELECT {} FROM tasks t WHERE t.id=?1", order_member()),
                [WorkId::personal_root()],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!member);
    }
}
