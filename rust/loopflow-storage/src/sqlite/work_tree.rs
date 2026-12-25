//! Work selection and tree reads shared by the command surfaces.
use std::collections::HashMap;
use std::path::Path;

use loopflow_model::durable::{RepositoryId, TaskId, TaskOwner, TaskRunsOn};
use loopflow_model::id::{WorkId, WorkSelector};
use loopflow_model::plan::PlanField;
use loopflow_model::plan::PublishedPullRequest;
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};

use super::repositories::repository_id_in;
use super::work_detail::WORK_COLUMNS;
use super::{work_records, SqliteStore};
use crate::execution::TaskState;
use crate::planning_sync::TrackerKind;
use crate::work::ancestry::{select_in, select_in_scope, select_personal_name};
use crate::{StoreError, StoreResult};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkRow {
    pub id: WorkId,
    pub repository_id: Option<RepositoryId>,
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
    pub fn is_repository(&self) -> bool {
        self.repository_id.is_some()
    }
}

/// Filters for the Work tree and, for closed Work, its page cursor.
#[derive(Debug, Default)]
pub struct WorkListQuery<'a> {
    pub scope: Option<&'a str>,
    pub text: Option<&'a str>,
    pub project: Option<&'a str>,
    pub named: bool,
    pub pinned: bool,
    pub closed: bool,
    pub since: Option<&'a str>,
    pub after: Option<&'a str>,
    pub state: Option<&'a str>,
    pub limit: usize,
    pub depth: Option<u32>,
}

/// When a closed Task closed, as RFC 3339 text: abandonment, else completion,
/// else its last update. Orders the closed-Task pages.
const TASK_CLOSED_AT: &str = "CASE WHEN w.abandoned_at IS NOT NULL
    THEN strftime('%Y-%m-%dT%H:%M:%SZ',w.abandoned_at,'unixepoch')
    ELSE COALESCE(w.planning_completed_at,strftime('%Y-%m-%dT%H:%M:%SZ',w.updated_at,'unixepoch')) END";

#[derive(Debug)]
pub struct ContextParent {
    pub label: String,
    pub title: String,
    pub ended: bool,
}

/// The planning facts and recorded claim behind one Work inventory row.
#[derive(Debug)]
pub struct ListedWork {
    pub work: WorkRow,
    pub closed: Option<TaskState>,
    pub context_parent: Option<ContextParent>,
    pub held: bool,
    pub owner: Option<TaskOwner>,
    pub runs_on: Option<TaskRunsOn>,
    pub pr: Option<PublishedPullRequest>,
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

impl WorkLink {
    pub(super) fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            work_id: row.get("work_id")?,
            domain: row.get("domain")?,
            provider: row.get("provider")?,
            kind: row.get("external_kind")?,
            external_id: row.get("external_id")?,
            identifier: row.get("external_identifier")?,
            url: row.get("external_url")?,
        })
    }
}

const LIST_COLUMNS: &str = "COALESCE(w.issue_identifier,w.id),
    w.issue_description,w.planning_state,COALESCE(w.abandoned_at,unixepoch(w.planning_completed_at)),
    EXISTS(SELECT 1 FROM work_local p WHERE p.work_id=w.id AND p.open_at IS NOT NULL),w.abandon_reason,
    CASE WHEN w.id=w.repository_id THEN w.repository_id END";

fn work_row(row: &Row<'_>) -> rusqlite::Result<WorkRow> {
    Ok(WorkRow {
        id: row.get(0)?,
        parent_id: row.get(1)?,
        short_name: row.get(2)?,
        identifier: row.get(4)?,
        title: row.get(3)?,
        description: row.get(5)?,
        status: row.get(6)?,
        ended_at: row.get(7)?,
        pinned: row.get(8)?,
        end_reason: row.get(9)?,
        repository_id: row
            .get::<_, Option<String>>(10)?
            .map(RepositoryId::from_raw),
        area_id: row.get(11)?,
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

pub(super) fn select_anywhere(
    conn: &Connection,
    repo: Option<&str>,
    checkout: Option<&Path>,
    address: &str,
) -> StoreResult<Option<WorkId>> {
    let selector = WorkSelector::parse(address);
    if let Some(repo) = repo {
        if let Some(repository) = repository_id_in(conn, repo)? {
            let scope = checkout
                .map(|root| super::task_work::checkout_owner_in(conn, root, Some(&repository)))
                .transpose()?
                .flatten();
            if let Some(id) = select_in_scope(
                conn,
                &repository,
                &selector,
                scope.as_ref().map(TaskId::as_str),
            )? {
                return Ok(Some(id));
            }
        }
    }
    let exact = if address.eq_ignore_ascii_case("My Work") {
        Some(WorkId::personal_root())
    } else {
        selector.exact_id.clone()
    };
    if let Some(id) = exact {
        if conn
            .prepare_cached("SELECT 1 FROM tasks WHERE id=?1")?
            .exists([&id])?
        {
            return Ok(Some(id));
        }
    }
    if let Some(id) = select_personal_name(conn, &selector)? {
        return Ok(Some(id));
    }
    super::children::resolve_task_id_in(conn, address, None, None)?
        .map(|id| {
            WorkId::parse(id.as_str()).map_err(|error| StoreError::InvalidData(error.to_string()))
        })
        .transpose()
}

pub(super) fn label(conn: &Connection, id: &WorkId) -> StoreResult<String> {
    let address = named_address();
    let mut query =
        conn.prepare_cached(&format!("SELECT {address} FROM tasks w WHERE w.id=?1",))?;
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

fn named_address() -> String {
    let path = crate::work::ancestry::work_path("w.id");
    format!(
        "CASE WHEN w.id=w.repository_id THEN 'repository'
              WHEN w.short_name IS NOT NULL THEN {path} END"
    )
}

fn at(conn: &Connection, id: &WorkId) -> StoreResult<Option<WorkRow>> {
    let area = crate::work::ancestry::nearest_area("w.id");
    let mut work = conn
        .prepare_cached(&format!(
            "SELECT {WORK_COLUMNS},{LIST_COLUMNS},{area} FROM tasks w WHERE w.id=?1"
        ))?
        .query_row([id], work_row)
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
    /// A page of the selected Work subtree, including named rows and traversing
    /// ended ancestors. Live execution is joined by the caller, never inferred here.
    pub fn work_list(&self, repo: &str, query: &WorkListQuery<'_>) -> StoreResult<Vec<ListedWork>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let conn = conn.savepoint()?;
        let Some(root) = selected(&conn, repo, query.scope)? else {
            return Ok(Vec::new());
        };
        let after = query
            .after
            .map(|after| selected(&conn, repo, Some(after))?.ok_or(StoreError::NotFound))
            .transpose()?;
        let open = super::durable::task_open_sql("w");
        let parent_open = super::durable::task_open_sql("parent");
        let project_filter = query
            .project
            .map(|_| {
                let link = crate::work::ancestry::nearest_project_link("w.id", "NULL");
                let area = crate::work::ancestry::nearest_area("w.id");
                format!(
                    "AND (EXISTS(SELECT 1 FROM work_links l WHERE l.id={link}
                    AND (?5 IN (l.external_id,l.external_identifier)
                         OR lower(json_extract(l.config_json,'$.name'))=lower(?5)))
                 OR EXISTS(SELECT 1 FROM tasks area WHERE area.id={area}
                    AND (?5 IN (area.id,area.short_name)
                    OR EXISTS(SELECT 1 FROM projects p WHERE p.id=?5 AND p.wave_id=area.id))))"
                )
            })
            .unwrap_or_else(|| "AND ?5 IS NULL".into());
        let closed = if query.closed {
            format!(
                "AND NOT {open}
             AND (?7 IS NULL OR ({TASK_CLOSED_AT},w.id) < (
                SELECT {TASK_CLOSED_AT},w.id FROM tasks w WHERE w.id=?7))
             AND (?8 IS NULL OR {TASK_CLOSED_AT}>=?8)
             AND (?9 IS NULL OR {}=?9)
             ORDER BY {TASK_CLOSED_AT} DESC,w.id DESC LIMIT ?10",
                "CASE WHEN w.abandoned_at IS NOT NULL THEN 'abandoned' ELSE 'done' END",
            )
        } else {
            format!("AND {open} AND ?7 IS NULL AND ?8 IS NULL AND ?9 IS NULL AND ?10 IS NULL ORDER BY w.planning_rank,w.id")
        };
        let address = named_address();
        let area = crate::work::ancestry::nearest_area("w.id");
        let text = query.text.unwrap_or_default();
        let id_prefix = if text.is_ascii() {
            super::children::work_hex(text)
        } else {
            String::new()
        };
        // Unlinked identifiers are synthetic lf- or work: labels containing the ID.
        // Match those rows by the ID itself, before paging closed Work.
        let sql = format!(
            "{} SELECT {WORK_COLUMNS},{LIST_COLUMNS},{area},{address} AS named_address,
                    w.abandoned_at IS NOT NULL AS abandoned,
                    parent.id IS NOT parent.repository_id AND
                        (NOT {parent_open} OR (?3 AND parent.short_name IS NULL)) AS context_parent,
                    NOT {parent_open} AS ended_parent,
                    COALESCE(parent.short_name,parent.issue_identifier) AS parent_label,
                    COALESCE(parent.issue_title,parent.issue_identifier) AS parent_title,
                    w.planning_pull_request,
                    EXISTS(SELECT 1 FROM work_local p WHERE p.work_id=w.id AND p.paused_at IS NOT NULL) AS held
             FROM subtree b CROSS JOIN tasks w ON w.id=b.id
             LEFT JOIN tasks parent ON parent.id=w.parent_task_id
             WHERE (b.depth>0 OR ?2) AND (?11 IS NULL OR b.depth<=?11)
             AND w.id<>w.repository_id AND w.planning_deleted_at IS NULL
             AND (NOT ?3 OR w.short_name IS NOT NULL)
             AND (NOT ?4 OR EXISTS(SELECT 1 FROM work_local p WHERE p.work_id=w.id AND p.open_at IS NOT NULL))
             AND (?6='' OR instr(lower(w.issue_title),?6) OR instr(lower(w.short_name),?6)
                OR (w.external_issue_id IS NOT NULL AND instr(lower(w.issue_identifier),?6))
                OR (?12<>'' AND substr(replace(lower(w.id),'-',''),
                    CASE WHEN lower(substr(w.id,1,5)) IN ('repo_','proj_','task_') THEN 6 ELSE 1 END,
                    length(?12))=?12))
             {project_filter} {closed}",
            crate::work::ancestry::subtree("?1"),
        );
        let mut statement = conn.prepare_cached(&sql)?;
        let rows = statement
            .query_map(
                params![
                    root,
                    query.scope.is_some(),
                    query.named,
                    query.pinned,
                    query.project,
                    text.to_lowercase(),
                    after,
                    query.since,
                    query.closed.then_some(query.state).flatten(),
                    query.closed.then_some(
                        i64::try_from(query.limit.saturating_add(1)).unwrap_or(i64::MAX)
                    ),
                    query.depth,
                    id_prefix,
                ],
                |row| {
                    Ok((
                        work_row(row)?,
                        row.get::<_, Option<String>>("named_address")?,
                        row.get::<_, bool>("abandoned")?,
                        if row.get::<_, bool>("context_parent")? {
                            Some(ContextParent {
                                label: row.get("parent_label")?,
                                title: row.get("parent_title")?,
                                ended: row.get("ended_parent")?,
                            })
                        } else {
                            None
                        },
                        row.get::<_, Option<String>>("planning_pull_request")?,
                        row.get::<_, bool>("held")?,
                    ))
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        let ids: Vec<_> = rows
            .iter()
            .map(|(row, ..)| TaskId::from_raw(row.id.as_str()))
            .collect();
        let (local, mut owners) = super::task_ownership::ownerships_in(&conn, &ids)?;
        rows.into_iter()
            .zip(ids)
            .map(
                |((mut work, address, abandoned, mut context_parent, pr, held), id)| {
                    work.identifier = match address {
                        Some(address) => address,
                        None => super::children::shorten_task_label(&conn, &id, work.identifier)?,
                    };
                    if let (Some(parent), Some(parent_id)) = (&mut context_parent, &work.parent_id)
                    {
                        parent.label = super::children::shorten_task_label(
                            &conn,
                            &TaskId::from_raw(parent_id.as_str()),
                            std::mem::take(&mut parent.label),
                        )?;
                    }
                    let ownership = owners.remove(&id);
                    Ok(ListedWork {
                        work,
                        closed: query.closed.then_some(if abandoned {
                            TaskState::Abandoned
                        } else {
                            TaskState::Done
                        }),
                        context_parent,
                        held,
                        runs_on: ownership
                            .as_ref()
                            .and_then(|ownership| ownership.runs_on(&local)),
                        owner: ownership.and_then(|ownership| ownership.owner),
                        pr: pr.map(|pr| serde_json::from_str(&pr)).transpose()?,
                    })
                },
            )
            .collect()
    }

    pub fn work_at(&self, repo: &str, address: &str) -> StoreResult<Option<WorkRow>> {
        self.work_at_from(repo, address, None)
    }

    /// Prefer the current repository, then resolve in the Machine's saved tree.
    pub fn select_work_anywhere(
        &self,
        repo: Option<&str>,
        checkout: Option<&Path>,
        address: &str,
    ) -> StoreResult<Option<WorkId>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        select_anywhere(&snapshot, repo, checkout, address)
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

    pub fn work_cost(&self, id: &WorkId) -> StoreResult<Option<f64>> {
        Ok(self
            .work_spend(id)?
            .machines
            .into_iter()
            .filter_map(|row| row.usage.cost_usd)
            .reduce(|left, right| left + right))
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
        work_records::save_work(&transaction, id, fields, tracker)?;
        let work = at(&transaction, id)?.ok_or(StoreError::NotFound)?;
        transaction.commit()?;
        Ok(work)
    }

    /// Save fields and any requested repositioning on the board together.
    pub fn update_work(
        &self,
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
        let repo = super::plan_carriers::owner_repo(&transaction, "tasks", id.as_str())?
            .ok_or(StoreError::NotFound)?;
        let task = TaskId::from_raw(id.as_str());
        if repo == super::plan_carriers::PERSONAL_CHANNEL {
            if rank.is_some() {
                return Err(StoreError::InvalidData(
                    "only repository Work has a board rank".into(),
                ));
            }
        } else {
            let before =
                super::children::task_on(&transaction, &task)?.ok_or(StoreError::NotFound)?;
            super::children::require_task_not_deleted(&transaction, &before)?;
        }
        work_records::save_work(&transaction, id, fields, tracker)?;
        if let Some(rank) = rank {
            let current =
                super::children::task_on(&transaction, &task)?.ok_or(StoreError::NotFound)?;
            super::planning_order::reorder_in(&transaction, &current, rank)?;
        }
        let work = at(&transaction, id)?.ok_or(StoreError::NotFound)?;
        transaction.commit()?;
        Ok(work)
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
    let address = named_address();
    let area = crate::work::ancestry::nearest_area("w.id");
    let mut statement = conn.prepare_cached(&format!(
        "SELECT {WORK_COLUMNS},{LIST_COLUMNS},{area}, {address}
         FROM json_each(?1) ids CROSS JOIN tasks w ON w.id=ids.value"
    ))?;
    let rows = statement.query_map([ids], |record| {
        let mut work = work_row(record)?;
        work.identifier = record
            .get::<_, Option<String>>(12)?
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
    let rows = statement.query_map([ids], |row| Ok((row.get(0)?, WorkLink::read(row)?)))?;
    let mut links = HashMap::<_, Vec<_>>::new();
    for row in rows {
        let (id, link) = row?;
        links.entry(id).or_default().push(link);
    }
    Ok(links)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::work::task::NewTask;

    #[test]
    fn work_list_searches_ids_by_prefix_and_tracker_identifiers_anywhere() {
        #[derive(Deserialize, Debug)]
        struct Case {
            id: WorkId,
            term: String,
            matches: bool,
        }
        let cases: Vec<Case> = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/work_id_search.json"
        ))
        .unwrap();
        let (_dir, store, tracked, pr) = crate::test_fixture::task();
        store.seed_task(&tracked, &pr, None).unwrap();
        let mut inserted = std::collections::HashSet::new();
        for case in &cases {
            if inserted.insert(&case.id) {
                store
                    .create_task(&NewTask {
                        id: TaskId::from_raw(case.id.as_str()),
                        repository_id: tracked.repository_id.clone(),
                        project_id: None,
                        parent_task_id: None,
                        title: "Queue".into(),
                        description: String::new(),
                        due_date: None,
                    })
                    .unwrap();
            }
        }
        let finds = |term: &str, id: &str| {
            store
                .work_list(
                    "/repo",
                    &WorkListQuery {
                        text: Some(term),
                        ..Default::default()
                    },
                )
                .unwrap()
                .iter()
                .any(|row| row.work.id.as_str() == id)
        };
        for case in &cases {
            assert_eq!(
                finds(&case.term, case.id.as_str()),
                case.matches,
                "{case:?}"
            );
        }
        assert!(finds("obe-1", tracked.id.as_str()));
        assert!(finds("xecu", tracked.id.as_str()));

        // Migrated Areas use a second synthetic identifier format.
        let area = tracked.wave_id.unwrap();
        store.conn.lock().unwrap().execute(
            "UPDATE tasks SET issue_identifier='work:' || id, external_issue_id=NULL WHERE id=?1",
            [area.as_str()],
        ).unwrap();
        assert!(!finds("work:", area.as_str()));
        assert!(finds("rob", area.as_str()));
    }
}
