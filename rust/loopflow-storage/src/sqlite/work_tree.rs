//! Work selection and tree reads shared by the command surfaces.
use std::collections::HashMap;

use loopflow_model::durable::TaskId;
use loopflow_model::id::{WorkId, WorkSelector};
use loopflow_model::plan::PlanField;
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};

use super::repositories::repository_id_in;
use super::{work_records, SqliteStore};
use crate::planning_sync::TrackerKind;
use crate::work::ancestry::select_in;
use crate::{StoreError, StoreResult};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkRow {
    pub id: WorkId,
    pub parent_id: Option<WorkId>,
    pub short_name: Option<String>,
    pub area_id: Option<WorkId>,
    pub identifier: String,
    pub title: String,
    pub description: Option<String>,
    pub status: Option<String>,
    pub ended_at: Option<i64>,
    pub end_reason: Option<String>,
    pub pinned: bool,
}

impl WorkRow {
    pub fn label(&self) -> &str {
        &self.identifier
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WorkLink {
    pub work_id: WorkId,
    pub domain: String,
    pub provider: String,
    pub kind: String,
    pub external_id: String,
    pub identifier: Option<String>,
    pub url: Option<String>,
}

const COLUMNS: &str = "w.id,w.parent_task_id,w.short_name,
    COALESCE(w.issue_identifier,w.id),COALESCE(w.issue_title,w.issue_identifier,w.id),
    w.issue_description,w.planning_state,COALESCE(w.abandoned_at,unixepoch(w.planning_completed_at)),
    EXISTS(SELECT 1 FROM work_pins p WHERE p.work_id=w.id),w.abandon_reason";

fn row(row: &Row<'_>) -> rusqlite::Result<WorkRow> {
    Ok(WorkRow {
        id: row.get(0)?,
        parent_id: row.get(1)?,
        short_name: row.get(2)?,
        identifier: row.get(3)?,
        title: row.get(4)?,
        description: row.get(5)?,
        status: row.get(6)?,
        ended_at: row.get(7)?,
        pinned: row.get(8)?,
        end_reason: row.get(9)?,
        area_id: row.get(10)?,
    })
}

pub(super) fn selected(
    conn: &Connection,
    repo: &str,
    address: Option<&str>,
) -> StoreResult<Option<WorkId>> {
    let Some(root) = repository_id_in(conn, repo)? else {
        return Ok(None);
    };
    match address {
        Some(address) => select_in(conn, &root, &WorkSelector::parse(address))?
            .map(Some)
            .ok_or_else(|| StoreError::InvalidData(format!("unknown Work {address:?}"))),
        None => WorkId::parse(root.as_str())
            .map(Some)
            .map_err(|error| StoreError::InvalidData(error.to_string())),
    }
}

pub(super) fn label(conn: &Connection, id: &WorkId) -> StoreResult<String> {
    let path = crate::work::ancestry::work_path("?1");
    let mut query = conn.prepare_cached(&format!(
        "SELECT CASE WHEN parent_task_id IS NULL THEN 'repository'
                     WHEN short_name IS NOT NULL THEN {path} END
         FROM tasks WHERE id=?1",
    ))?;
    let named = query
        .query_row([id], |row| row.get::<_, Option<String>>(0))
        .optional()?;
    if let Some(Some(path)) = named {
        return Ok(path);
    }
    Ok(
        super::children::short_task_id(conn, &TaskId::from_raw(id.as_str()))?
            .unwrap_or_else(|| id.to_string()),
    )
}

fn at(conn: &Connection, id: &WorkId) -> StoreResult<Option<WorkRow>> {
    let area = crate::work::ancestry::nearest_area("w.id");
    let mut work = conn
        .prepare_cached(&format!(
            "SELECT {COLUMNS}, {area} FROM tasks w WHERE w.id=?1"
        ))?
        .query_row([id], row)
        .optional()?;
    if let Some(work) = &mut work {
        work.identifier = label(conn, id)?;
    }
    Ok(work)
}

pub(super) fn project_binding(
    conn: &Connection,
    work: &str,
    tracker: &str,
) -> StoreResult<Option<String>> {
    let mut query = conn.prepare_cached(
        "SELECT external_id FROM work_links WHERE work_id=?1 AND domain='tracker'
         AND provider=?2 AND external_kind='project' AND unlinked_at IS NULL",
    )?;
    Ok(query
        .query_row(params![work, tracker], |row| row.get(0))
        .optional()?)
}

impl SqliteStore {
    pub fn work_at(&self, repo: &str, address: &str) -> StoreResult<Option<WorkRow>> {
        self.work_at_from(repo, address, None)
    }

    pub fn work_at_from(
        &self,
        repo: &str,
        address: &str,
        scope: Option<&TaskId>,
    ) -> StoreResult<Option<WorkRow>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        let Some(root) = repository_id_in(&snapshot, repo)? else {
            return Ok(None);
        };
        let Some(id) = crate::work::ancestry::select_in_scope(
            &snapshot,
            &root,
            &WorkSelector::parse(address),
            scope.map(TaskId::as_str),
        )?
        else {
            return Ok(None);
        };
        at(&snapshot, &id)
    }

    pub fn work_by_id(&self, id: &WorkId) -> StoreResult<Option<WorkRow>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        at(&snapshot, id)
    }

    /// Read the saved rows for an already selected family. The caller holds
    /// each unnamed row's short identifier from the same task projection.
    pub fn work_rows(
        &self,
        tasks: &[&crate::work::task::Task],
    ) -> StoreResult<HashMap<WorkId, WorkRow>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        work_rows_in(&conn, tasks)
    }

    pub fn work_cost(&self, id: &WorkId) -> StoreResult<Option<f64>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let subtree = crate::work::ancestry::subtree("?1");
        // Strip the CTE column's affinity so SQLite can seek the expression index.
        Ok(conn.query_row(
            &format!(
                "{subtree}, owners(id) AS (
                     SELECT id FROM subtree
                     UNION ALL
                     SELECT r.repo FROM subtree b
                     CROSS JOIN repository_plans r ON r.id=b.repository AND r.selected=1
                     WHERE b.depth=0 AND b.parent IS NULL
                 )
                 SELECT SUM(cost_usd) FROM history.turns
                 WHERE cost_usd IS NOT NULL
                   AND COALESCE(task_id,wave_id,repository) IN (SELECT +id FROM owners)"
            ),
            [id],
            |row| row.get(0),
        )?)
    }

    pub fn work_label(&self, id: &TaskId) -> StoreResult<String> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        label(
            &snapshot,
            &WorkId::parse(id.as_str())
                .map_err(|error| StoreError::InvalidData(error.to_string()))?,
        )
    }

    pub fn save_work(
        &self,
        repo: &str,
        id: &WorkId,
        fields: &[PlanField],
        tracker: Option<TrackerKind>,
    ) -> StoreResult<WorkRow> {
        for field in fields {
            work_records::validate(field)?;
        }
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let transaction =
            conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        work_records::save_work(&transaction, repo, id, fields, tracker)?;
        let work = at(&transaction, id)?.ok_or(StoreError::NotFound)?;
        transaction.commit()?;
        Ok(work)
    }

    /// Save fields and any requested repositioning on the board together.
    pub fn update_work(
        &self,
        repo: &str,
        id: &WorkId,
        fields: &[PlanField],
        tracker: Option<TrackerKind>,
        rank: Option<u32>,
    ) -> StoreResult<WorkRow> {
        for field in fields {
            work_records::validate(field)?;
        }
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let transaction =
            conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let task = TaskId::from_raw(id.as_str());
        let before = super::children::task_on(&transaction, &task)?.ok_or(StoreError::NotFound)?;
        super::children::require_task_not_deleted(&transaction, &before)?;
        work_records::save_work(&transaction, repo, id, fields, tracker)?;
        if let Some(rank) = rank {
            let current =
                super::children::task_on(&transaction, &task)?.ok_or(StoreError::NotFound)?;
            super::planning_order::reorder_in(&transaction, &current, rank)?;
        }
        let work = at(&transaction, id)?.ok_or(StoreError::NotFound)?;
        transaction.commit()?;
        Ok(work)
    }

    pub fn set_work_pin(&self, id: &WorkId, pinned: bool) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        if pinned {
            conn.prepare_cached(
                "INSERT OR IGNORE INTO work_pins(work_id,pinned_at) VALUES(?1,unixepoch())",
            )?
            .execute([id])?;
        } else {
            conn.prepare_cached("DELETE FROM work_pins WHERE work_id=?1")?
                .execute([id])?;
        }
        Ok(())
    }

    /// The live Work that owns a tracker Project in the selected repository.
    pub fn work_for_project(
        &self,
        repo: &str,
        tracker: TrackerKind,
        external: &str,
    ) -> StoreResult<Option<WorkId>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut query = conn.prepare_cached(
            "SELECT l.work_id FROM repository_plans r
             JOIN work_links l ON l.repo_id=r.id
             JOIN tasks w ON w.id=l.work_id
             WHERE r.repo=?1 AND r.selected=1 AND l.external_id=?2 AND l.provider=?3
               AND l.domain='tracker' AND l.external_kind='project' AND l.unlinked_at IS NULL
               AND w.abandoned_at IS NULL AND w.planning_deleted_at IS NULL",
        )?;
        Ok(query
            .query_row(
                params![
                    repo,
                    loopflow_model::id::canonical_uuid(external),
                    tracker.as_str()
                ],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn work_project(&self, id: &WorkId, tracker: TrackerKind) -> StoreResult<Option<String>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        project_binding(&conn, id.as_str(), tracker.as_str())
    }

    pub fn tracker_project_name(
        &self,
        repo: &str,
        tracker: TrackerKind,
        id: &str,
    ) -> StoreResult<Option<String>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut query = conn.prepare_cached(
            "SELECT name FROM tracker_projects WHERE (repo,tracker,id)=(?1,?2,?3)",
        )?;
        Ok(query
            .query_row(params![repo, tracker.as_str(), id], |row| row.get(0))
            .optional()?)
    }

    pub fn linked_projects(&self, repo: &str, tracker: TrackerKind) -> StoreResult<Vec<String>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut query = conn.prepare_cached(
            "SELECT l.external_id FROM repository_plans r JOIN work_links l ON l.repo_id=r.id
             WHERE r.repo=?1 AND r.selected=1 AND l.domain='tracker'
               AND l.provider=?2 AND l.external_kind='project' AND l.unlinked_at IS NULL",
        )?;
        let projects = query.query_map(params![repo, tracker.as_str()], |row| row.get(0))?;
        Ok(projects.collect::<rusqlite::Result<_>>()?)
    }

    pub fn work_links(&self, id: &WorkId) -> StoreResult<Vec<WorkLink>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let ids = super::children::ids_json([id.as_str()]);
        Ok(work_links_in(&conn, &ids)?.remove(id).unwrap_or_default())
    }
}

/// Read the saved rows for a selected family using the same snapshot as its links.
pub(super) fn work_rows_in(
    conn: &Connection,
    tasks: &[&crate::work::task::Task],
) -> StoreResult<HashMap<WorkId, WorkRow>> {
    let identifiers: HashMap<_, _> = tasks
        .iter()
        .map(|task| (task.id.as_str(), task.identifier.as_str()))
        .collect();
    let ids = super::children::ids_json(identifiers.keys().copied());
    let path = crate::work::ancestry::work_path("w.id");
    let area = crate::work::ancestry::nearest_area("w.id");
    let mut statement = conn.prepare_cached(&format!(
        "SELECT {COLUMNS}, {area}, CASE WHEN w.parent_task_id IS NULL THEN 'repository'
             WHEN w.short_name IS NOT NULL THEN {path} END
         FROM json_each(?1) ids CROSS JOIN tasks w ON w.id=ids.value"
    ))?;
    let rows = statement.query_map([ids], |record| {
        let mut work = row(record)?;
        work.identifier = record
            .get::<_, Option<String>>(11)?
            .unwrap_or_else(|| identifiers[work.id.as_str()].to_owned());
        Ok((work.id.clone(), work))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Read effective links for a set of Work rows without scanning other subtrees.
pub(super) fn work_links_in(
    conn: &Connection,
    ids: &str,
) -> StoreResult<HashMap<WorkId, Vec<WorkLink>>> {
    let mut statement = conn.prepare_cached(
        "WITH RECURSIVE lineage(root,id,parent,repo,depth) AS (
             SELECT w.id,w.id,w.parent_task_id,w.repository_id,0
             FROM json_each(?1) ids CROSS JOIN tasks w ON w.id=ids.value
             UNION ALL
             SELECT a.root,w.id,w.parent_task_id,a.repo,a.depth+1
             FROM lineage a CROSS JOIN tasks w ON w.id=a.parent AND w.repository_id=a.repo
         ), links AS (
             SELECT a.root,a.depth,l.work_id,l.domain,l.provider,l.external_kind,l.external_id,
                    l.external_identifier,l.external_url,row_number() OVER (
                 PARTITION BY a.root,l.domain,l.provider,l.external_kind ORDER BY a.depth,l.id
             ) AS nearest
             FROM lineage a CROSS JOIN work_links l ON l.work_id=a.id
             WHERE l.unlinked_at IS NULL
         ) SELECT root,work_id,domain,provider,external_kind,external_id,external_identifier,external_url
           FROM links WHERE nearest=1 ORDER BY root,depth,domain,provider,external_kind",
    )?;
    let rows = statement.query_map([ids], |row| {
        Ok((
            row.get(0)?,
            WorkLink {
                work_id: row.get(1)?,
                domain: row.get(2)?,
                provider: row.get(3)?,
                kind: row.get(4)?,
                external_id: row.get(5)?,
                identifier: row.get(6)?,
                url: row.get(7)?,
            },
        ))
    })?;
    let mut links = HashMap::<_, Vec<_>>::new();
    for row in rows {
        let (id, link) = row?;
        links.entry(id).or_default().push(link);
    }
    Ok(links)
}
