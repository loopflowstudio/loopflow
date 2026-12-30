//! The tracker queue and recent retirements on a repository or Work item.
use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension};

use super::children::ids_json;
use super::tracker_actions::{read_action, COLUMNS, IN_REPO, PROJECT_ACTION};

use super::SqliteStore;
use crate::planning_sync::{TrackerActionStatus, TrackerActions, RETIREMENT_NOTICE_SECONDS};
use crate::StoreResult;
use loopflow_model::durable::ProjectId;
use loopflow_model::id::WorkId;

// Creations already bound wait only to be resolved.
fn shown() -> String {
    format!("NOT (e.kind='create' AND (EXISTS(SELECT 1 FROM tasks t WHERE t.id=e.task_id AND t.external_issue_id IS NOT NULL)
        OR ({PROJECT_ACTION} AND EXISTS(SELECT 1 FROM work_links l WHERE l.work_id=e.work_id
            AND l.domain='tracker' AND l.external_kind='project' AND l.provider=e.tracker AND l.unlinked_at IS NULL))))")
}

impl SqliteStore {
    pub fn task_tracker_actions(&self, task: &WorkId) -> StoreResult<TrackerActions> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.savepoint()?;
        let actions = task_tracker_actions_in(&tx, std::slice::from_ref(task))?
            .remove(task)
            .ok_or(crate::StoreError::NotFound)?;
        tx.commit()?;
        Ok(actions)
    }

    pub fn project_tracker_actions(&self, project: &ProjectId) -> StoreResult<TrackerActions> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.savepoint()?;
        let repo = super::plan_carriers::owner_repo(&tx, "projects", project.as_str())?
            .ok_or(crate::StoreError::NotFound)?;
        let work: String = tx.query_row(
            "SELECT wave_id FROM projects WHERE id=?1",
            [project.as_str()],
            |row| row.get(0),
        )?;
        let ids = ids_json([work.as_str()]);
        let actions = owned_actions(&tx, "work_id", &ids, false)?
            .remove(&work)
            .unwrap_or_default();
        tx.commit()?;
        Ok(TrackerActions { repo, actions })
    }

    /// Where the tracker shows the Project, once a read of it saw a URL.
    pub fn project_url(&self, project: &ProjectId) -> StoreResult<Option<String>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut statement =
            conn.prepare_cached("SELECT l.external_url FROM work_links l WHERE l.work_id=(SELECT wave_id FROM projects WHERE id=?1) AND l.domain='tracker' AND l.external_kind='project' AND l.unlinked_at IS NULL ORDER BY l.provider LIMIT 1")?;
        Ok(statement
            .query_row([project.as_str()], |row| row.get(0))
            .optional()?
            .flatten())
    }

    /// What `lf repo tracker` lists: open and recently retired actions in send order.
    pub fn repository_tracker_actions(&self, repo: &str) -> StoreResult<Vec<TrackerActionStatus>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let shown = shown();
        // Sort the small result after each arm reads its own partial index.
        let mut query = conn.prepare(&format!(
            "WITH visible AS MATERIALIZED (
                SELECT {COLUMNS} FROM tracker_actions e
                WHERE e.phase IN ('queued','sent') AND {IN_REPO} AND {shown}
                UNION ALL
                SELECT {COLUMNS} FROM tracker_actions e
                WHERE e.phase='retired' AND e.retired_at>?2 AND {IN_REPO}
             )
             SELECT {COLUMNS} FROM visible e ORDER BY seq"
        ))?;
        let since = crate::rows::now_unix() - RETIREMENT_NOTICE_SECONDS;
        let rows = query.query_and_then(rusqlite::params![repo, since], read_action)?;
        let mut actions = Vec::new();
        for row in rows {
            if let Ok(action) = row? {
                actions.push(action.status());
            }
        }
        Ok(actions)
    }
}

/// Each Task's open and recently retired tracker actions, in one statement per kind
/// across all repositories.
pub(super) fn task_tracker_actions_in(
    conn: &Connection,
    tasks: &[WorkId],
) -> StoreResult<HashMap<WorkId, TrackerActions>> {
    let ids = ids_json(tasks.iter().map(WorkId::as_str));
    let link = crate::work::ancestry::inherited_project_link("t.id", "NULL");
    let mut statement = conn.prepare_cached(&format!(
        "SELECT t.id,w.repo,l.work_id
         FROM tasks t JOIN repository_plans w ON w.id=t.repository_id
         LEFT JOIN work_links l ON l.id={link} WHERE t.id IN (SELECT value FROM json_each(?1))",
    ))?;
    let owners = statement
        .query_map([ids], |row| {
            Ok((
                row.get::<_, WorkId>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let task_ids = ids_json(owners.iter().map(|(task, _, _)| task.as_str()));
    let project_ids = ids_json(
        owners
            .iter()
            .filter_map(|(_, _, project)| project.as_deref()),
    );
    let mut task_actions = owned_actions(conn, "task_id", &task_ids, false)?;
    let mut own = owned_actions(conn, "work_id", &task_ids, false)?;
    let project_actions = owned_actions(conn, "work_id", &project_ids, true)?;
    let mut open = HashMap::new();
    for (task, repo, project) in owners {
        let mut actions = task_actions.remove(task.as_str()).unwrap_or_default();
        actions.extend(own.remove(task.as_str()).unwrap_or_default());
        if let Some(order) = project
            .as_ref()
            .and_then(|project| project_actions.get(project))
        {
            actions.extend(order.iter().cloned());
        }
        actions.sort_by_key(|a| a.seq);
        open.insert(task, TrackerActions { repo, actions });
    }
    Ok(open)
}

/// Open and recently retired actions of every owner in `ids` (a JSON array), by owner id.
fn owned_actions(
    conn: &Connection,
    owner: &str,
    ids: &str,
    order_only: bool,
) -> StoreResult<HashMap<String, Vec<TrackerActionStatus>>> {
    let shown = shown();
    let project = if owner == "work_id" {
        format!("AND {PROJECT_ACTION}")
    } else {
        String::new()
    };
    let filter = if order_only { "AND e.kind='order'" } else { "" };
    let mut query = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM tracker_actions e
         WHERE e.{owner} IN (SELECT value FROM json_each(?1)) {project} {filter}
         AND ((e.phase IN ('queued','sent') AND {shown})
           OR (e.phase='retired' AND e.retired_at>?2)) ORDER BY e.seq"
    ))?;
    let mut owners = HashMap::<_, Vec<_>>::new();
    let since = crate::rows::now_unix() - RETIREMENT_NOTICE_SECONDS;
    for row in query.query_and_then(rusqlite::params![ids, since], read_action)? {
        if let Ok(action) = row? {
            owners
                .entry(action.owner.id().to_owned())
                .or_default()
                .push(action.status());
        }
    }
    Ok(owners)
}
