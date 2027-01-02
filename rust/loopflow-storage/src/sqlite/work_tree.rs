//! Work selection and tree reads shared by the command surfaces.
use std::collections::HashMap;
use std::path::Path;

use loopflow_model::durable::{RepositoryId, TaskOwner, TaskRunsOn};
use loopflow_model::id::{WorkId, WorkSelector};
use loopflow_model::plan::PlanField;
use loopflow_model::plan::PublishedPullRequest;
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};

use super::repositories::{repository_id_in, repository_ids_in};
use super::work_detail::WORK_COLUMNS;
use super::{work_records, SqliteStore};
use crate::execution::TaskState;
use crate::planning_sync::TrackerKind;
use crate::work::ancestry::{select_in_scope, select_personal_name};
use crate::{StoreError, StoreResult};

// Read-only commands can open v5 stores before the first migrated write.
// Supply the required nullable key here so wire decoding stays strict.
pub(super) const PUBLICATION: &str = "json_insert(w.planning_pull_request,'$.merged_at',NULL)";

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
    pub earlier_id: Option<RepositoryId>,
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

const LIST_COLUMNS: &str = "w.issue_identifier,
    w.issue_description,w.planning_state,COALESCE(w.abandoned_at,unixepoch(w.planning_completed_at)),
    EXISTS(SELECT 1 FROM work_local p WHERE p.work_id=w.id AND p.open_at IS NOT NULL),w.abandon_reason,
    CASE WHEN w.id=w.repository_id THEN w.repository_id END";

fn work_row(row: &Row<'_>, id: WorkId, identifier: String) -> rusqlite::Result<WorkRow> {
    Ok(WorkRow {
        id,
        parent_id: row.get(1)?,
        short_name: row.get(2)?,
        title: row
            .get::<_, Option<String>>(3)?
            .unwrap_or_else(|| identifier.clone()),
        identifier,
        description: row.get(5)?,
        status: row.get(6)?,
        ended_at: row.get(7)?,
        pinned: row.get(8)?,
        end_reason: row.get(9)?,
        repository_id: row.get(10)?,
        area_id: row.get(11)?,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkAccess {
    Read,
    Edit,
}

/// Only a retained, unselected local plan prevents new work.
/// Removing a checkout retains the selected plan. Personal Work has no plan.
pub(super) fn require_selected_plan_in(conn: &Connection, id: &WorkId) -> StoreResult<()> {
    let earlier: Option<RepositoryId> = conn
        .query_row(
            "SELECT r.id FROM tasks t JOIN repository_plans r ON r.id=t.repository_id
         WHERE t.id=?1 AND r.selected=0",
            [id],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(repository) = earlier {
        return Err(StoreError::EarlierPlan {
            address: label(conn, id)?,
            repository,
        });
    }
    Ok(())
}

fn select_in_repo(
    conn: &Connection,
    plans: &[(RepositoryId, bool)],
    selector: &WorkSelector<'_>,
    checkout: Option<&Path>,
    access: WorkAccess,
) -> StoreResult<Option<WorkId>> {
    let mut earlier = None;
    for (repository, selected) in plans {
        let owner = checkout
            .map(|root| super::task_work::checkout_owner_in(conn, root, Some(repository)))
            .transpose()?
            .flatten();
        if let Some(id) = select_in_scope(
            conn,
            repository,
            selector,
            owner.as_ref().map(WorkId::as_str),
        )? {
            if *selected {
                return Ok(Some(id));
            }
            if earlier.is_some() {
                return Err(StoreError::InvalidData(format!(
                    "Work {:?} is ambiguous; use its ID",
                    selector.input
                )));
            }
            earlier = Some(id);
        }
    }
    if let (Some(id), WorkAccess::Edit) = (&earlier, access) {
        require_selected_plan_in(conn, id)?;
    }
    Ok(earlier)
}

pub(super) fn require_in_repo(
    conn: &Connection,
    plans: &[(RepositoryId, bool)],
    address: &str,
    checkout: Option<&Path>,
) -> StoreResult<WorkId> {
    select_in_repo(
        conn,
        plans,
        &WorkSelector::parse(address),
        checkout,
        WorkAccess::Read,
    )?
    .ok_or_else(|| StoreError::InvalidData(format!("unknown Work {address:?}")))
}

pub(super) fn checkout_subtree<'a>(repo: &'a str, root: Option<&'a WorkId>) -> (String, &'a str) {
    use crate::work::ancestry::subtree;
    match root {
        Some(id) => (subtree("?1"), id.as_str()),
        None => (subtree(super::repositories::CHECKOUT_PLANS), repo),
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
        let plans = repository_ids_in(conn, repo)?;
        if let Some(id) = select_in_repo(conn, &plans, &selector, checkout, WorkAccess::Read)? {
            return Ok(Some(id));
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
    super::children::resolve_task_id_in(conn, address, None, None)
}

pub(super) fn label(conn: &Connection, id: &WorkId) -> StoreResult<String> {
    let mut query = conn.prepare_cached(&format!(
        "SELECT {} FROM tasks w WHERE w.id=?1",
        label_sql()
    ))?;
    match query.query_row([id], |row| row.get(0)).optional()? {
        Some(label) => super::children::shorten_task_label(conn, id, label),
        None => Ok(id.to_string()),
    }
}

/// Null asks for the shortest unique local ID.
pub(super) fn label_sql() -> String {
    format!("COALESCE({}, w.issue_identifier)", named_address())
}

fn named_address() -> String {
    let path = crate::work::ancestry::work_path("w.id");
    format!(
        "CASE WHEN w.id=w.repository_id THEN 'repository'
              WHEN w.id='{}' THEN 'My Work'
              WHEN w.short_name IS NOT NULL THEN {path} END",
        WorkId::PERSONAL_ROOT_ID
    )
}

fn at(conn: &Connection, id: &WorkId) -> StoreResult<Option<WorkRow>> {
    let area = crate::work::ancestry::nearest_area("w.id");
    let address = named_address();
    let mut statement = conn.prepare_cached(&format!(
        "SELECT {WORK_COLUMNS},{LIST_COLUMNS},{area},{address} FROM tasks w WHERE w.id=?1"
    ))?;
    let mut rows = statement.query([id])?;
    rows.next()?.map(|row| read_work(conn, row)).transpose()
}

fn read_work(conn: &Connection, row: &Row<'_>) -> StoreResult<WorkRow> {
    let id = row.get(0)?;
    let identifier = match row.get::<_, Option<String>>(12)? {
        Some(address) => address,
        None => super::children::shorten_task_label(conn, &id, row.get(4)?)?,
    };
    Ok(work_row(row, id, identifier)?)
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
        let plans = repository_ids_in(&conn, repo)?;
        if plans.is_empty() {
            return Ok(Vec::new());
        }
        let resolve = |address: &str| require_in_repo(&conn, &plans, address, None);
        let scope = query.scope.map(resolve).transpose()?;
        let (subtree, root) = checkout_subtree(repo, scope.as_ref());
        let after = query.after.map(resolve).transpose()?;
        let selected = plans
            .first()
            .and_then(|(id, selected)| selected.then_some(id));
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
        let lower = text.to_lowercase();
        let id_prefix = text.is_ascii().then(|| {
            ["task_", "repo_", "proj_", "lf-"]
                .into_iter()
                .find_map(|prefix| lower.strip_prefix(prefix))
                .unwrap_or(&lower)
                .replace('-', "")
        });
        let id_body = "CASE WHEN lower(substr(w.id,1,5)) IN ('repo_','proj_','task_')
                            THEN substr(w.id,6) ELSE w.id END";
        let sql = format!(
            "{subtree} SELECT {WORK_COLUMNS},{LIST_COLUMNS},{area},{address} AS named_address,
                    w.abandoned_at IS NOT NULL AS abandoned,
                    parent.id IS NOT parent.repository_id AND
                        (NOT {parent_open} OR (?3 AND parent.short_name IS NULL)) AS context_parent,
                    NOT {parent_open} AS ended_parent,
                    COALESCE(parent.short_name,parent.issue_identifier) AS parent_label,
                    COALESCE(parent.issue_title,parent.short_name,parent.issue_identifier) AS parent_title,
                    {PUBLICATION} AS planning_pull_request,
                    EXISTS(SELECT 1 FROM work_local p WHERE p.work_id=w.id AND p.paused_at IS NOT NULL) AS held,
                    NULLIF(w.repository_id,?13) AS earlier_id
             FROM subtree b CROSS JOIN tasks w ON w.id=b.id
             LEFT JOIN tasks parent ON parent.id=w.parent_task_id
             WHERE (b.depth>0 OR ?2) AND (?11 IS NULL OR b.depth<=?11)
             AND w.id<>w.repository_id AND w.planning_deleted_at IS NULL
             AND (NOT ?3 OR w.short_name IS NOT NULL)
             AND (NOT ?4 OR EXISTS(SELECT 1 FROM work_local p WHERE p.work_id=w.id AND p.open_at IS NOT NULL))
             AND (?6='' OR instr(lower(w.issue_title),?6) OR instr(lower(w.short_name),?6)
                OR instr(lower(w.issue_identifier),?6)
                OR (?12<>'' AND instr(replace(lower({id_body}),'-',''),?12)=1))
             {project_filter} {closed}",
        );
        let mut statement = conn.prepare_cached(&sql)?;
        let rows = statement
            .query_and_then(
                params![
                    root,
                    query.scope.is_some(),
                    query.named,
                    query.pinned,
                    query.project,
                    lower,
                    after,
                    query.since,
                    query.closed.then_some(query.state).flatten(),
                    query.closed.then_some(
                        i64::try_from(query.limit.saturating_add(1)).unwrap_or(i64::MAX)
                    ),
                    query.depth,
                    id_prefix,
                    selected,
                ],
                |row| {
                    let work = read_work(&conn, row)?;
                    let parent = if let (true, Some(id)) =
                        (row.get::<_, bool>("context_parent")?, &work.parent_id)
                    {
                        let label = super::children::shorten_task_label(
                            &conn,
                            id,
                            row.get("parent_label")?,
                        )?;
                        Some(ContextParent {
                            title: row
                                .get::<_, Option<String>>("parent_title")?
                                .unwrap_or_else(|| label.clone()),
                            label,
                            ended: row.get("ended_parent")?,
                        })
                    } else {
                        None
                    };
                    Ok((
                        work,
                        row.get::<_, bool>("abandoned")?,
                        parent,
                        row.get::<_, Option<String>>("planning_pull_request")?,
                        row.get::<_, bool>("held")?,
                        row.get("earlier_id")?,
                    ))
                },
            )?
            .collect::<StoreResult<Vec<_>>>()?;
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        let ids = super::children::ids_json(rows.iter().map(|(row, ..)| row.id.as_str()));
        let (local, mut owners) = super::task_ownership::ownerships_in(&conn, &ids)?;
        rows.into_iter()
            .map(|(work, abandoned, context_parent, pr, held, earlier_id)| {
                let ownership = owners.remove(&work.id);
                Ok(ListedWork {
                    earlier_id,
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
            })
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

    pub fn require_selected_plan(&self, id: &WorkId) -> StoreResult<()> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        require_selected_plan_in(&snapshot, id)
    }

    /// Resolve a checkout address, explaining retained matches before an edit
    /// can fall through to tracker or global resolution.
    pub fn work_in_checkout(
        &self,
        repo: &str,
        address: &str,
        checkout: Option<&Path>,
        access: WorkAccess,
    ) -> StoreResult<Option<WorkRow>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        let plans = repository_ids_in(&snapshot, repo)?;
        let selector = WorkSelector::parse(address);
        let Some(id) = select_in_repo(&snapshot, &plans, &selector, checkout, access)? else {
            return Ok(None);
        };
        at(&snapshot, &id)
    }

    pub fn work_at_from(
        &self,
        repo: &str,
        address: &str,
        scope: Option<&WorkId>,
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
            scope.map(WorkId::as_str),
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

    pub fn work_label(&self, id: &WorkId) -> StoreResult<String> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        label(&snapshot, id)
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
        if repo == super::plan_carriers::PERSONAL_CHANNEL {
            if rank.is_some() {
                return Err(StoreError::InvalidData(
                    "only repository Work has a board rank".into(),
                ));
            }
        } else {
            let before = super::children::task_on(&transaction, id)?.ok_or(StoreError::NotFound)?;
            super::children::require_task_not_deleted(&transaction, &before)?;
        }
        work_records::save_work(&transaction, id, fields, tracker)?;
        if let Some(rank) = rank {
            let current =
                super::children::task_on(&transaction, id)?.ok_or(StoreError::NotFound)?;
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
    ids: &str,
) -> StoreResult<HashMap<WorkId, WorkRow>> {
    let identifiers: HashMap<_, _> = tasks
        .iter()
        .map(|task| (&task.id, task.identifier.as_str()))
        .collect();
    let address = named_address();
    let area = crate::work::ancestry::nearest_area("w.id");
    let mut statement = conn.prepare_cached(&format!(
        "SELECT {WORK_COLUMNS},{LIST_COLUMNS},{area}, {address}
         FROM json_each(?1) ids CROSS JOIN tasks w ON w.id=ids.value"
    ))?;
    let rows = statement.query_map([ids], |record| {
        let id: WorkId = record.get(0)?;
        let identifier = record
            .get::<_, Option<String>>(12)?
            .unwrap_or_else(|| identifiers[&id].to_owned());
        Ok((id.clone(), work_row(record, id, identifier)?))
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
    fn rebound_checkout_resolves_selected_then_unique_earlier_names() {
        let home = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&home.path().join("db")).unwrap();
        let repo = "/repo";
        let first = crate::test_fixture::repository(&store, repo);
        let area = |parent: WorkId, name: &str| {
            let id = WorkId::new();
            store
                .save_work(
                    &id,
                    &[
                        PlanField::Parent(Some(parent)),
                        PlanField::ShortName(Some(name.into())),
                        PlanField::Title(Some(name.into())),
                    ],
                    None,
                )
                .unwrap();
            id
        };
        let old = area((&first).into(), "billing");
        let second = crate::test_fixture::rebind_repository(&store, repo);
        let resolve = || store.select_work_anywhere(Some(repo), None, "billing");
        let list = |scope: &str| {
            store.work_list(
                repo,
                &WorkListQuery {
                    scope: Some(scope),
                    ..Default::default()
                },
            )
        };
        assert_eq!(resolve().unwrap(), Some(old.clone()));
        let history = |scope| store.work_history_scope(repo, scope, None).unwrap();
        assert!(history(Some("billing")).contains(Some(old.as_str()), None, None));
        assert_eq!(list("billing").unwrap()[0].earlier_id, Some(first));
        assert!(store.work_at(repo, "billing").unwrap().is_none());
        let new = area(area(second.into(), "finance"), "billing");
        assert_eq!(resolve().unwrap(), Some(new.clone()));
        let all = history(None);
        assert!(all.contains(Some(old.as_str()), None, None));
        assert!(all.contains(Some(new.as_str()), None, None));
        assert!(!history(Some("billing")).contains(Some(old.as_str()), None, None));
        assert_eq!(list("billing").unwrap()[0].work.id, new);
        assert_eq!(list(old.as_str()).unwrap()[0].work.id, old);
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE tasks SET planning_state='completed',planning_completed_at=CASE id
             WHEN ?1 THEN '2026-01-02T00:00:00Z' ELSE '2026-01-01T00:00:00Z' END
             WHERE id IN (?1,?2)",
                params![old, new],
            )
            .unwrap();
        let page = |after: Option<&str>| {
            store
                .work_list(
                    repo,
                    &WorkListQuery {
                        closed: true,
                        limit: 1,
                        after,
                        ..Default::default()
                    },
                )
                .unwrap()
        };
        assert_eq!(page(None)[0].work.id, old);
        assert_eq!(page(Some(old.as_str()))[0].work.id, new);
        crate::test_fixture::rebind_repository(&store, repo);
        assert!(resolve().unwrap_err().to_string().contains("ambiguous"));
        assert!(list("billing")
            .unwrap_err()
            .to_string()
            .contains("ambiguous"));
    }

    #[test]
    fn unlinked_tasks_share_short_labels_across_work_and_session_reads() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("db")).unwrap();
        let repo = "/repo";
        let repository_id = crate::test_fixture::repository(&store, repo);
        let id = WorkId::parse("639e1319-b28b-42a1-9d97-ede612e870a2").unwrap();
        let task = store
            .create_task(&NewTask {
                id: id.clone(),
                repository_id,
                project_id: None,
                parent_task_id: None,
                title: "Queue".into(),
                description: String::new(),
                due_date: None,
            })
            .unwrap();
        assert_eq!(task.identifier, "639e13");
        let session = crate::test_fixture::unpublished_conversation(Some(id.clone()), None, 1);
        store.create_session_prepared(session, None).unwrap();
        for selector in ["639e13", "lf-639e13"] {
            let filter = crate::session::SessionFilter {
                task: Some(selector.into()),
                headless: true,
                ..Default::default()
            };
            assert_eq!(
                store
                    .projected_sessions(&filter, None, 1, "[]")
                    .unwrap()
                    .unwrap()
                    .len(),
                1
            );
            let detail = store
                .work_detail(Some(repo), None, selector)
                .unwrap()
                .unwrap();
            assert_eq!(detail.work.id.as_str(), id.as_str());
        }
        let conn = store.conn.lock().unwrap();
        assert_eq!(
            conn.query_row("SELECT count(issue_identifier) FROM tasks", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
        conn.execute(
            "UPDATE tasks SET issue_title=NULL WHERE id=?1",
            [id.as_str()],
        )
        .unwrap();
        conn.execute("INSERT INTO tasks(id,repository_id,created_at) SELECT 'task_639e1320000000000000000000000000',repository_id,1 FROM tasks WHERE id=?1", [id.as_str()]).unwrap();
        drop(conn);
        let short = "639e131";
        assert_eq!(store.work_label(&id).unwrap(), short);
        let task = store.task(&id).unwrap().unwrap();
        assert_eq!(task.identifier, short);
        assert_eq!(task.title, short);
        assert!(store
            .work_identities()
            .unwrap()
            .iter()
            .any(|identity| identity.work == id && identity.subject == short));
        let detail = store.work_detail(Some(repo), None, short).unwrap().unwrap();
        assert_eq!(detail.work.title, short);
        let list = store.work_list(repo, &WorkListQuery::default()).unwrap();
        let row = &list
            .iter()
            .find(|row| row.work.id == detail.work.id)
            .unwrap()
            .work;
        assert_eq!(row.identifier, short);
        assert_eq!(row.title, short);
    }

    #[test]
    fn work_list_searches_ids_by_prefix_and_tracker_identifiers_anywhere() {
        let (_dir, store, tracked, pr) = crate::test_fixture::task();
        store.seed_task(&tracked, &pr, None).unwrap();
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

        let cases: HashMap<WorkId, HashMap<String, bool>> = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/work_id_search.json"
        ))
        .unwrap();
        for (id, terms) in cases {
            store
                .create_task(&NewTask {
                    id: id.clone(),
                    repository_id: tracked.repository_id.clone(),
                    project_id: None,
                    parent_task_id: None,
                    title: "Queue".into(),
                    description: String::new(),
                    due_date: None,
                })
                .unwrap();
            for (term, expected) in terms {
                assert_eq!(finds(&term, id.as_str()), expected, "{term:?} in {id}");
            }
        }

        assert!(finds("obe-1", tracked.id.as_str()));
        assert!(finds("xecu", tracked.id.as_str()));

        let area = tracked.wave_id.unwrap();
        assert!(finds("rob", area.as_str()));
    }
}
