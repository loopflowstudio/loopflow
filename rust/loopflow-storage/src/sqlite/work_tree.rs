//! Work selection and tree reads shared by the command surfaces.
use loopflow_model::id::{WorkId, WorkSelector};
use loopflow_model::plan::PlanField;
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::Serialize;

use super::repositories::repository_id_in;
use super::{work_records, SqliteStore};
use crate::planning_sync::TrackerKind;
use crate::work::ancestry::{lineage, select_in, subtree};
use crate::{StoreError, StoreResult};

#[derive(Debug, Serialize)]
pub struct WorkRow {
    pub id: WorkId,
    pub parent_id: Option<WorkId>,
    pub short_name: Option<String>,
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
        self.short_name.as_deref().unwrap_or(&self.identifier)
    }
}

#[derive(Debug, Serialize)]
pub struct WorkBranch {
    #[serde(flatten)]
    pub work: WorkRow,
    pub depth: u32,
}

#[derive(Debug, Serialize)]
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
    })
}

fn selected(conn: &Connection, repo: &str, address: Option<&str>) -> StoreResult<Option<WorkId>> {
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

fn at(conn: &Connection, id: &WorkId) -> StoreResult<Option<WorkRow>> {
    Ok(conn
        .prepare_cached(&format!("SELECT {COLUMNS} FROM tasks w WHERE w.id=?1"))?
        .query_row([id], row)
        .optional()?)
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
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        let Some(root) = repository_id_in(&snapshot, repo)? else {
            return Ok(None);
        };
        let Some(id) = select_in(&snapshot, &root, &WorkSelector::parse(address))? else {
            return Ok(None);
        };
        at(&snapshot, &id)
    }

    pub fn work_tree(
        &self,
        repo: &str,
        address: Option<&str>,
        named: bool,
        pinned: bool,
        query: Option<&str>,
    ) -> StoreResult<Vec<WorkBranch>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        let Some(root) = selected(&snapshot, repo, address)? else {
            return Ok(Vec::new());
        };
        let mut statement = snapshot.prepare_cached(&format!(
            "{} SELECT {COLUMNS},b.depth,b.parent
             FROM subtree b CROSS JOIN tasks w ON w.id=b.id
             WHERE (b.depth>0 OR ?2) AND w.planning_deleted_at IS NULL
               AND (b.depth=0 OR (w.abandoned_at IS NULL AND w.planning_completed_at IS NULL))
               AND (NOT ?3 OR w.short_name IS NOT NULL)
               AND (NOT ?4 OR EXISTS(SELECT 1 FROM work_pins p WHERE p.work_id=w.id))
               AND (?5 IS NULL OR instr(lower(COALESCE(w.issue_title,'')),lower(?5))>0
                             OR instr(lower(COALESCE(w.short_name,w.issue_identifier,'')),lower(?5))>0)
             ORDER BY b.depth,w.created_at,w.id",
            subtree("?1"),
        ))?;
        let rows = statement
            .query_map(
                params![root, address.is_some(), named, pinned, query],
                |record| {
                    Ok((
                        WorkBranch {
                            work: row(record)?,
                            depth: record.get(10)?,
                        },
                        record.get::<_, Option<WorkId>>(11)?,
                    ))
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut children = std::collections::HashMap::<_, Vec<_>>::new();
        let mut roots = Vec::new();
        let visible: std::collections::HashSet<_> = rows
            .iter()
            .map(|(entry, _)| entry.work.id.clone())
            .collect();
        for (entry, parent) in rows {
            if let Some(parent) = parent.filter(|parent| visible.contains(parent)) {
                children.entry(parent).or_default().push(entry);
            } else {
                roots.push(entry);
            }
        }
        let mut ordered = Vec::new();
        let mut pending: Vec<_> = roots.into_iter().rev().collect();
        while let Some(branch) = pending.pop() {
            if let Some(descendants) = children.remove(&branch.work.id) {
                pending.extend(descendants.into_iter().rev());
            }
            ordered.push(branch);
        }
        Ok(ordered)
    }

    pub fn work_children(&self, parent: &WorkId) -> StoreResult<Vec<WorkRow>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut query = conn.prepare_cached(&format!(
            "SELECT {COLUMNS} FROM tasks w WHERE w.parent_task_id=?1
             AND w.planning_deleted_at IS NULL ORDER BY w.created_at,w.id",
        ))?;
        let children = query.query_map([parent], row)?;
        Ok(children.collect::<rusqlite::Result<_>>()?)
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
        let transaction = conn.transaction()?;
        work_records::save_work(&transaction, repo, id, fields, tracker)?;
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
        let mut statement = conn.prepare_cached(&format!(
            "{}, links AS (
                 SELECT l.*, row_number() OVER (
                     PARTITION BY l.domain,l.provider,l.external_kind ORDER BY a.depth
                 ) AS nearest
                 FROM lineage a CROSS JOIN work_links l ON l.work_id=a.id
                 WHERE l.unlinked_at IS NULL
             ) SELECT work_id,domain,provider,external_kind,external_id,external_identifier,external_url
               FROM links WHERE nearest=1 ORDER BY domain,provider,external_kind",
            lineage("?1"),
        ))?;
        let links = statement.query_map([id], |row| {
            Ok(WorkLink {
                work_id: row.get(0)?,
                domain: row.get(1)?,
                provider: row.get(2)?,
                kind: row.get(3)?,
                external_id: row.get(4)?,
                identifier: row.get(5)?,
                url: row.get(6)?,
            })
        })?;
        Ok(links.collect::<rusqlite::Result<_>>()?)
    }
}
