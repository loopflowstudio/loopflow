//! The transactional planning writer for local edits, tracker facts and hub exchange.
use super::tracker_actions::{self, ActionOwner};
use super::work_detail::work_kind_sql;
use crate::planning_sync::TrackerKind;
use crate::work::edit::WorkEdit;
use crate::{StoreError, StoreResult};
use loopflow_model::durable::{DurableDataError, MemoryId, ProjectId};
use loopflow_model::id::{WaveId, WorkId};
use loopflow_model::plan::CommentId;
use loopflow_model::plan::{CommentContent, Disposition, WorkValue};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::{BTreeMap, BTreeSet};

/// Who a planning write comes from, which decides what else it records.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteOrigin {
    /// A person or agent here: queued for delivery.
    Local,
    /// A fact the tracker reported, never echoed back to it.
    Tracker,
    /// A value arriving through the hub protocol.
    Hub,
    /// An upload accepted here, with this repository’s tracker, if any.
    Spoke(Option<TrackerKind>),
}

// Tracker adapters carry the project separately from Task parentage.
pub(super) fn task_parent_sql(id: &str) -> String {
    format!(
        "SELECT CASE WHEN {kind}='task' THEN parent.id END FROM tasks parent WHERE parent.id={id}",
        kind = work_kind_sql("parent")
    )
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum RecordTarget {
    Wave(WaveId),
    Project(ProjectId),
    Task(WorkId),
    Comment(CommentId),
    Memory(MemoryId),
}

fn invalid_data(error: DurableDataError) -> StoreError {
    StoreError::InvalidData(error.to_string())
}

impl RecordTarget {
    fn parse(id: &str, value: &WorkValue) -> StoreResult<Self> {
        Ok(match value {
            WorkValue::WaveName(_) | WorkValue::WaveParent(_) | WorkValue::WaveRetired(_) => {
                Self::Wave(WaveId::parse(id)?)
            }
            WorkValue::MemoryOwner(_)
            | WorkValue::MemoryText(_)
            | WorkValue::MemorySource(_)
            | WorkValue::MemoryCreatedAt(_)
            | WorkValue::MemoryRetiredAt(_) => {
                Self::Memory(MemoryId::parse(id).map_err(invalid_data)?)
            }
            WorkValue::ProjectWave(_)
            | WorkValue::ProjectLinearId(_)
            | WorkValue::ProjectSlug(_)
            | WorkValue::ProjectName(_)
            | WorkValue::ProjectSummary(_)
            | WorkValue::ProjectDescription(_)
            | WorkValue::ProjectStatus(_)
            | WorkValue::ProjectRank(_)
            | WorkValue::ProjectInitiatives(_)
            | WorkValue::ProjectTeams(_) => {
                Self::Project(ProjectId::parse(id).map_err(invalid_data)?)
            }
            WorkValue::TaskProject(_)
            | WorkValue::TaskParent(_)
            | WorkValue::TaskLinearId(_)
            | WorkValue::TaskIdentifier(_)
            | WorkValue::TaskTitle(_)
            | WorkValue::TaskDescription(_)
            | WorkValue::TaskRank(_)
            | WorkValue::TaskAssignee(_)
            | WorkValue::TaskDueDate(_)
            | WorkValue::TaskDeletedAt(_)
            | WorkValue::TaskUrl(_)
            | WorkValue::TaskBranch(_)
            | WorkValue::TaskTeam(_)
            | WorkValue::TaskPullRequest(_)
            | WorkValue::Disposition(_) => Self::Task(WorkId::parse(id)?),
            WorkValue::CommentTask(_) | WorkValue::CommentContent(_) => {
                Self::Comment(CommentId::parse(id).map_err(invalid_data)?)
            }
        })
    }

    // Insert foreign-key parents first, then order each kind by canonical ID.
    fn key(&self) -> (u8, &str) {
        match self {
            Self::Wave(id) => (0, id.as_str()),
            Self::Project(id) => (1, id.as_str()),
            Self::Task(id) => (2, id.as_str()),
            Self::Comment(id) => (3, id.as_str()),
            Self::Memory(id) => (4, id.as_str()),
        }
    }

    fn table(&self) -> &'static str {
        match self {
            Self::Wave(_) => "waves",
            Self::Project(_) => "projects",
            Self::Task(_) => "tasks",
            Self::Comment(_) => "task_comments",
            Self::Memory(_) => "work_memories",
        }
    }
}

impl Ord for RecordTarget {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.key().cmp(&other.key())
    }
}

impl PartialOrd for RecordTarget {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

fn column(value: &WorkValue) -> &'static str {
    match value {
        WorkValue::WaveName(_) => "short_name",
        WorkValue::WaveParent(_) => "parent_task_id",
        WorkValue::WaveRetired(_) => "abandoned_at",
        WorkValue::MemoryRetiredAt(_) => "retired_at",
        WorkValue::MemoryText(_) => "body",
        WorkValue::MemorySource(_) => "source",
        WorkValue::MemoryCreatedAt(_) => "created_at",
        WorkValue::ProjectWave(_) => "wave_id",
        WorkValue::ProjectLinearId(_) => "external_project_id",
        WorkValue::ProjectSlug(_) => "project_slug",
        WorkValue::ProjectName(_) => "project_name",
        WorkValue::ProjectSummary(_) => "project_summary",
        WorkValue::ProjectDescription(_) => "description",
        WorkValue::ProjectStatus(_) => "status",
        WorkValue::ProjectRank(_) => "planning_rank",
        WorkValue::ProjectInitiatives(_) => "planning_initiatives",
        WorkValue::ProjectTeams(_) => "planning_teams",
        WorkValue::TaskProject(_) => "project_id",
        WorkValue::TaskParent(_) => "parent_task_id",
        WorkValue::TaskLinearId(_) => "external_issue_id",
        WorkValue::TaskIdentifier(_) => "issue_identifier",
        WorkValue::TaskTitle(_) => "issue_title",
        WorkValue::TaskDescription(_) => "issue_description",
        WorkValue::TaskRank(_) => "planning_rank",
        WorkValue::TaskAssignee(_) => "planning_assignee",
        WorkValue::TaskDueDate(_) => "planning_due_date",
        WorkValue::TaskDeletedAt(_) => "planning_deleted_at",
        WorkValue::TaskUrl(_) => "planning_url",
        WorkValue::TaskBranch(_) => "planning_branch_name",
        WorkValue::TaskTeam(_) => "planning_team_id",
        WorkValue::TaskPullRequest(_) => "planning_pull_request",
        WorkValue::CommentTask(_) => "task_id",
        WorkValue::Disposition(_) => "disposition",
        WorkValue::CommentContent(_) | WorkValue::MemoryOwner(_) => {
            unreachable!("compound fields")
        }
    }
}

pub(super) fn read(conn: &Connection, target: &RecordTarget) -> StoreResult<Vec<WorkValue>> {
    let (_, id) = target.key();
    let values = match target {
        RecordTarget::Wave(_) => read_record(conn,
            "SELECT short_name,NULLIF(parent_task_id,repository_id),abandoned_at
             FROM tasks WHERE id=?1", id, |row| {
                let mut fields = vec![
                    WorkValue::WaveParent(row.get(1)?),
                    WorkValue::WaveRetired(row.get(2)?),
                ];
                if let Some(name) = row.get(0)? {
                    fields.push(WorkValue::WaveName(name));
                }
                Ok(fields)
        }),
        RecordTarget::Project(_) => read_record(conn, "SELECT wave_id,external_project_id,project_slug,project_name,project_summary,description,status,planning_rank,planning_initiatives,planning_teams FROM projects WHERE id=?1", id, |row| {
                    Ok(vec![
                        WorkValue::ProjectWave(row.get(0)?),
                        WorkValue::ProjectLinearId(row.get(1)?),
                        WorkValue::ProjectSlug(row.get(2)?),
                        WorkValue::ProjectName(row.get(3)?),
                        WorkValue::ProjectSummary(row.get(4)?),
                        WorkValue::ProjectDescription(row.get(5)?),
                        WorkValue::ProjectStatus(serde_json::from_value(
                            row.get::<_, String>(6)?.into(),
                        )?),
                        WorkValue::ProjectRank(row.get(7)?),
                        WorkValue::ProjectInitiatives(serde_json::from_str(
                            &row.get::<_, String>(8)?,
                        )?),
                        WorkValue::ProjectTeams(serde_json::from_str(&row.get::<_, String>(9)?)?),
                    ])
        }),
        RecordTarget::Task(_) => read_record(conn, &format!(
            "SELECT project_id,external_issue_id,issue_identifier,issue_title,issue_description,
                    planning_rank,planning_assignee,planning_due_date,planning_deleted_at,
                    planning_url,planning_branch_name,planning_team_id,planning_state,
                    planning_state IS 'completed',planning_completed_at,
                    ({parent}),planning_pull_request FROM tasks t WHERE id=?1",
            parent = task_parent_sql("t.parent_task_id")
        ), id, |row| {
                    let mut fields = vec![
                        WorkValue::TaskProject(row.get(0)?),
                        WorkValue::TaskLinearId(row.get(1)?),
                        WorkValue::TaskIdentifier(row.get(2)?),
                        WorkValue::TaskTitle(row.get(3)?),
                        WorkValue::TaskDescription(row.get(4)?),
                        WorkValue::TaskRank(row.get(5)?),
                        WorkValue::TaskAssignee(row.get(6)?),
                        WorkValue::TaskDueDate(row.get(7)?),
                        WorkValue::TaskDeletedAt(row.get(8)?),
                        WorkValue::TaskUrl(row.get(9)?),
                        WorkValue::TaskBranch(row.get(10)?),
                        WorkValue::TaskTeam(row.get(11)?),
                        WorkValue::Disposition(Disposition {
                            planning_state: row.get(12)?,
                            planning_completed: i64::from(row.get::<_, bool>(13)?),
                            planning_completed_at: row.get(14)?,
                        }),
                        WorkValue::TaskParent(row.get(15)?),
                    ];
                    if let Some(pr) = row.get::<_, Option<String>>(16)? {
                        fields.push(WorkValue::TaskPullRequest(serde_json::from_str(&pr)?));
                    }
                    Ok(fields)
        }),
        RecordTarget::Comment(_) => read_record(conn, "SELECT task_id,body,author,created_at FROM task_comments WHERE id=?1", id, |row| {
                    Ok(vec![
                        WorkValue::CommentTask(row.get(0)?),
                        WorkValue::CommentContent(CommentContent {
                            body: row.get(1)?,
                            author: serde_json::from_str(&row.get::<_, String>(2)?)?,
                            created_at: row.get(3)?,
                        }),
                    ])
        }),
        RecordTarget::Memory(_) => read_record(conn, "SELECT owner_id,repo,body,source,created_at,retired_at
            FROM work_memories WHERE id=?1", id, |row| {
            let owner = super::work_memories::saved_owner(conn, &row.get::<_, String>(1)?, row.get(0)?)?;
            Ok(vec![
                WorkValue::MemoryOwner(owner),
                WorkValue::MemoryText(row.get(2)?),
                WorkValue::MemorySource(row.get(3)?),
                WorkValue::MemoryCreatedAt(row.get(4)?),
                WorkValue::MemoryRetiredAt(row.get(5)?),
            ])
        }),
    }?;
    for value in &values {
        crate::work::edit::validate(value)?;
    }
    Ok(values)
}

fn read_record(
    conn: &Connection,
    sql: &str,
    id: &str,
    decode: impl FnOnce(&rusqlite::Row<'_>) -> StoreResult<Vec<WorkValue>>,
) -> StoreResult<Vec<WorkValue>> {
    let mut query = conn.prepare_cached(sql)?;
    let mut rows = query.query([id])?;
    decode(rows.next()?.ok_or(StoreError::NotFound)?)
}

/// A tracker learns the fields of a new record from its creation action.
fn write_record(
    conn: &Connection,
    target: &RecordTarget,
    fields: &[WorkValue],
    origin: WriteOrigin,
    created: bool,
) -> StoreResult<bool> {
    let table = target.table();
    let (_, id) = target.key();
    let before = read(conn, target)?;
    let publication = before.iter().find_map(|field| match field {
        WorkValue::TaskPullRequest(pr) => Some(pr),
        _ => None,
    });
    let mut columns = BTreeMap::new();
    let mut changes = Vec::new();
    for edit in fields {
        crate::work::edit::validate(edit)?;
        if before.contains(edit)
            || matches!(edit, WorkValue::TaskPullRequest(pr) if pr.loses_merge_time_from(publication))
        {
            continue;
        }
        if let WorkValue::TaskParent(Some(parent)) | WorkValue::WaveParent(Some(parent)) = edit {
            if let Some(refusal) = parent_refusal(conn, id, parent.as_str())? {
                // Nobody is there to hear a tracker's or another Machine's
                // parent refused: the Task keeps the parent it has.
                if origin != WriteOrigin::Tracker {
                    return Err(refusal);
                }
                continue;
            }
        }
        changes.push(edit);
        match edit {
            // The state says whether a Task is completed; the exchanged
            // boolean only names a completion that carries no state.
            WorkValue::Disposition(disposition) => {
                let state = disposition.planning_state.clone().or_else(|| {
                    (disposition.planning_completed == 1).then(|| "completed".to_owned())
                });
                columns.insert("planning_state".into(), state.into());
                columns.insert(
                    "planning_completed_at".into(),
                    disposition.planning_completed_at.clone().into(),
                );
            }
            WorkValue::WaveRetired(retired) => {
                columns.insert("abandoned_at".into(), (*retired).into());
                if retired.is_none() {
                    columns.insert("abandon_reason".into(), serde_json::Value::Null);
                    columns.insert("superseded_by_id".into(), serde_json::Value::Null);
                }
            }
            WorkValue::MemoryOwner(owner) => {
                let (kind, id) = super::work_records::memory_owner(conn, owner)?;
                columns.insert("owner_kind".into(), kind.into());
                columns.insert("owner_id".into(), id.into());
            }
            WorkValue::CommentContent(_) => {
                columns.extend(edit.value()?.as_object().expect("typed fields").clone());
            }
            _ => {
                columns.insert(column(edit).into(), edit.value()?);
            }
        }
    }
    let previous_identifier = match target {
        RecordTarget::Task(task) if columns.contains_key("issue_identifier") => {
            Some((task, super::children::short_task_id(conn, task)?))
        }
        _ => None,
    };
    let changed = !columns.is_empty();
    if changed {
        let mut assignments = columns
            .keys()
            .map(|key| match (table, key.as_str()) {
                ("waves", "parent_task_id") => {
                    "parent_task_id=COALESCE(json_extract(?2,'$.parent_task_id'),repository_id)"
                        .into()
                }
                _ => format!("{key}=json_extract(?2,'$.{key}')"),
            })
            .collect::<Vec<_>>()
            .join(",");
        let storage = if table == "waves" {
            if columns.contains_key("short_name") {
                assignments.push_str(
                    ",issue_title=CASE WHEN issue_title=short_name
                    THEN json_extract(?2,'$.short_name') ELSE issue_title END",
                );
            }
            if columns.contains_key("abandoned_at") {
                assignments.push_str(
                    ",planning_state=CASE
                    WHEN json_extract(?2,'$.abandoned_at') IS NOT NULL THEN 'canceled'
                    WHEN planning_state='canceled' THEN 'planned' ELSE planning_state END",
                );
            }
            "tasks"
        } else {
            table
        };
        let revision = match storage {
            "tasks" => ",planning_revision=planning_revision+1,updated_at=unixepoch()",
            "projects" => ",updated_at=unixepoch()",
            _ => "",
        };
        conn.execute(
            &format!("UPDATE {storage} SET {assignments}{revision} WHERE id=?1"),
            params![id, serde_json::to_string(&columns)?],
        )?;
        if table == "tasks"
            && origin != WriteOrigin::Tracker
            && (columns
                .get("parent_task_id")
                .is_some_and(serde_json::Value::is_null)
                || (columns.contains_key("project_id")
                    && !columns.contains_key("parent_task_id")
                    && before.contains(&WorkValue::TaskParent(None))))
        {
            // Released local edits still address places by Project handle.
            conn.prepare_cached(
                "UPDATE tasks AS t SET parent_task_id=COALESCE(
                     (SELECT COALESCE(w.superseded_by_id,w.id) FROM projects p JOIN tasks w ON w.id=p.wave_id
                      WHERE p.id=t.project_id AND w.repository_id=t.repository_id),
                     t.repository_id)
                 WHERE id=?1",
            )?.execute([id])?;
        }
    }
    let mirrored_disposition = table == "tasks"
        && columns.contains_key("planning_completed_at")
        && conn
            .prepare_cached(
                "SELECT 1 FROM waves JOIN tasks USING(id) WHERE id=?1 AND short_name IS NOT NULL",
            )?
            .exists([id])?;
    if changed && (table == "waves" || mirrored_disposition) {
        save_released_wave(conn, id)?;
    }
    if table == "projects" && (changed || created || origin == WriteOrigin::Tracker) {
        save_project_work(conn, id, &before, &columns, origin)?;
    }
    if let Some((task, previous)) = previous_identifier {
        super::sessions::repair_task_titles_in(conn, task, previous.as_deref())?;
    }
    if changed || created {
        if table == "work_memories" && !created {
            conn.prepare_cached(
                "UPDATE work_memories SET updated_at=MAX(created_at,unixepoch()) WHERE id=?1",
            )?
            .execute([id])?;
        }
        record_change(conn, table, id, &changes, origin, created)?;
    }
    if matches!(origin, WriteOrigin::Local | WriteOrigin::Spoke(Some(_))) {
        // A new comment is sent on its Task even though the insert already
        // stored its content. Other new records travel in a creation action.
        if created && matches!(target, RecordTarget::Comment(_)) {
            changes = fields.iter().collect();
        }
        let mut current = changes.iter().rev().copied().chain(before.iter());
        let (owner, comment) = match target {
            RecordTarget::Task(task) => (ActionOwner::Task(task.clone()), None),
            RecordTarget::Project(_) if !created => {
                let work = current
                    .find_map(|value| match value {
                        WorkValue::ProjectWave(work) => Some(work),
                        _ => None,
                    })
                    .ok_or_else(missing_identity)?;
                (ActionOwner::Project(work.clone()), None)
            }
            RecordTarget::Comment(comment) => {
                let task = current
                    .find_map(|value| match value {
                        WorkValue::CommentTask(task) => Some(task),
                        _ => None,
                    })
                    .ok_or_else(missing_identity)?;
                (ActionOwner::Task(task.clone()), Some(comment.as_str()))
            }
            _ => return Ok(changed),
        };
        for change in changes {
            match (&owner, change) {
                (ActionOwner::Task(task), WorkValue::TaskPullRequest(pr))
                    if origin == WriteOrigin::Local
                        || pr.phase == loopflow_model::plan::PublishedPrPhase::Open
                        || publication.is_some_and(|old| old.url == pr.url) =>
                {
                    let tracker = match origin {
                        WriteOrigin::Spoke(tracker) => tracker,
                        _ => None,
                    };
                    tracker_actions::queue_pr_link(conn, task, pr, publication, tracker)?;
                }
                _ if !created || comment.is_some() => {
                    tracker_actions::enqueue_edit(conn, &owner, change, comment)?;
                }
                _ => {}
            }
        }
    }
    Ok(changed)
}

fn record_change(
    conn: &Connection,
    table: &str,
    id: &str,
    values: &[&WorkValue],
    origin: WriteOrigin,
    created: bool,
) -> StoreResult<()> {
    use WorkValue::*;
    let owner: Option<String> = match table {
        "projects" => conn
            .prepare_cached("SELECT wave_id FROM projects WHERE id=?1")?
            .query_row([id], |row| row.get(0))
            .optional()?,
        _ => Some(id.to_owned()),
    };
    let Some(owner) = owner else { return Ok(()) };
    if table == "projects" {
        let wave = loopflow_model::id::WaveId::parse(&owner)
            .map_err(|error| StoreError::InvalidData(error.to_string()))?;
        if !super::children::held_wave_project_in(conn, &wave)?
            .is_some_and(|held| held.as_str() == id)
        {
            return Ok(());
        }
    }
    if table == "tasks"
        && (created
            || values.iter().any(|value| {
                matches!(
                    value,
                    TaskLinearId(_) | TaskIdentifier(_) | TaskUrl(_) | TaskTeam(_)
                )
            }))
    {
        super::work_records::save_issue_link(conn, id, origin)?;
    }
    let fields = values
        .iter()
        .flat_map(|value| match value {
            WaveName(_) => &["short_name", "title"][..],
            WaveParent(_) | TaskParent(_) => &["parent_id"],
            TaskProject(_) if origin != WriteOrigin::Tracker => &["parent_id"],
            WaveRetired(_) => &["ended_at", "status", "end_reason", "superseded_by_id"],
            TaskTitle(_) | ProjectSummary(_) => &["title"],
            TaskDescription(_) | ProjectDescription(_) => &["description"],
            TaskRank(_) | ProjectRank(_) => &["rank"],
            TaskAssignee(_) => &["assignee"],
            TaskDueDate(_) => &["due_date"],
            TaskDeletedAt(_) => &["deleted_at"],
            TaskBranch(_) => &["branch"],
            TaskPullRequest(_) => &["pull_request"],
            Disposition(_) => &["status", "ended_at"],
            ProjectStatus(_) => &["status"],
            CommentTask(_) | CommentContent(_) | MemoryOwner(_) | MemoryText(_)
            | MemoryCreatedAt(_) | MemorySource(_) | MemoryRetiredAt(_) => {
                std::slice::from_ref(match value {
                    MemoryOwner(_) => &"memory_owner",
                    MemoryText(_) => &"memory_text",
                    MemoryCreatedAt(_) => &"memory_created_at",
                    MemorySource(_) => &"memory_source",
                    MemoryRetiredAt(_) => &"memory_retired_at",
                    CommentTask(_) => &"comment_task",
                    _ => &"comment_content",
                })
            }
            _ => &[],
        })
        .copied()
        .collect::<Vec<_>>();
    if (created && table != "projects") || !fields.is_empty() {
        let target = if matches!(table, "waves" | "projects") {
            "tasks"
        } else {
            table
        };
        super::plan_carriers::record_change(
            conn,
            target,
            &owner,
            &fields,
            origin,
            created && table != "projects",
        )?;
    }
    Ok(())
}

/// The held Project supplies prose to its named Work and tracker identity to
/// its link. Released Project rows still carry tracker actions.
fn save_project_work(
    conn: &Connection,
    id: &str,
    before: &[WorkValue],
    columns: &BTreeMap<String, serde_json::Value>,
    origin: WriteOrigin,
) -> StoreResult<()> {
    use loopflow_model::id::WaveId;
    let wave: WaveId = conn
        .prepare_cached("SELECT wave_id FROM projects WHERE id=?1")?
        .query_row([id], |row| row.get(0))?;
    if !super::children::held_wave_project_in(conn, &wave)?.is_some_and(|held| held.as_str() == id)
    {
        return Ok(());
    }

    let mut work = BTreeMap::new();
    for (project_field, work_field) in [
        ("project_summary", "issue_title"),
        ("description", "issue_description"),
        ("planning_rank", "planning_rank"),
        ("status", "planning_state"),
    ] {
        if let Some(value) = columns.get(project_field) {
            work.insert(work_field, value);
        }
    }
    if !work.is_empty() {
        conn.prepare_cached(
            "WITH edits(value) AS (VALUES(?2))
             UPDATE tasks SET
                 issue_title=CASE WHEN json_type(value,'$.issue_title') IS NOT NULL
                    THEN COALESCE(NULLIF(json_extract(value,'$.issue_title'),''),short_name)
                    ELSE issue_title END,
                 issue_description=CASE WHEN json_type(value,'$.issue_description') IS NOT NULL
                    THEN json_extract(value,'$.issue_description') ELSE issue_description END,
                 planning_rank=COALESCE(json_extract(value,'$.planning_rank'),planning_rank),
                 planning_state=CASE WHEN abandoned_at IS NULL AND planning_completed_at IS NULL
                    THEN COALESCE(json_extract(value,'$.planning_state'),planning_state)
                    ELSE planning_state END,
                 planning_revision=planning_revision+1,updated_at=unixepoch()
             FROM edits WHERE id=?1",
        )?
        .execute(params![wave, serde_json::to_string(&work)?])?;
    }

    let previous = before.iter().find_map(|value| match value {
        WorkValue::ProjectLinearId(Some(external)) => Some(external.as_str()),
        _ => None,
    });
    if columns.contains_key("external_project_id") {
        if let Some(previous) = previous {
            unlink_project_work(conn, wave.as_str(), previous, origin)?;
        }
    }
    save_project_link(conn, id, &wave, origin)
}

pub(super) fn unlink_project_work(
    conn: &Connection,
    work: &str,
    external: &str,
    origin: WriteOrigin,
) -> StoreResult<()> {
    let mut unlink = conn.prepare_cached(
        "UPDATE work_links SET unlinked_at=unixepoch(),updated_at=unixepoch()
         WHERE work_id=?1 AND domain='tracker' AND external_kind='project'
           AND external_id=?2 AND unlinked_at IS NULL RETURNING id",
    )?;
    let links = unlink
        .query_map(params![work, external], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for id in links {
        super::plan_carriers::record_change(
            conn,
            "work_links",
            &id,
            &["unlinked_at"],
            origin,
            false,
        )?;
    }
    Ok(())
}

fn save_project_link(
    conn: &Connection,
    project: &str,
    wave: &loopflow_model::id::WaveId,
    origin: WriteOrigin,
) -> StoreResult<()> {
    let binding = conn.prepare_cached(
        "WITH binding AS MATERIALIZED (
            SELECT w.repository_id,r.repo,p.external_project_id,p.project_slug,p.project_name,
                   COALESCE(o.tracker,(
                       SELECT l.provider FROM work_links l
                       WHERE l.work_id=w.id AND l.domain='tracker' AND l.external_kind='project'
                         AND l.external_id=p.external_project_id AND l.unlinked_at IS NULL
                       ORDER BY l.updated_at DESC,l.id LIMIT 1
                   ),'linear') AS provider,o.url,o.observed_at
            FROM projects p JOIN tasks w ON w.id=p.wave_id
            JOIN repository_plans r ON r.id=w.repository_id
            LEFT JOIN tracker_projects o ON (o.repo,o.tracker,o.id)=(r.repo,(
                SELECT tracker FROM tracker_projects
                WHERE repo=r.repo AND id=p.external_project_id AND tracker IN ('linear','asana')
                ORDER BY observed_at DESC,tracker LIMIT 1
            ),p.external_project_id)
            WHERE p.id=?1 AND p.external_project_id IS NOT NULL
         )
         SELECT COALESCE(l.id,CASE WHEN first.id IS NULL THEN 'link_' || ?1 ELSE ?3 END),
                b.repo,b.repository_id,b.provider,b.external_project_id,b.project_slug,COALESCE(b.url,l.external_url),
                json_set(COALESCE(l.config_json,'{}'),'$.name',b.project_name),
                COALESCE(b.observed_at,l.synced_at)
         FROM binding b
         LEFT JOIN work_links l ON l.work_id=?2 AND l.domain='tracker' AND l.provider=b.provider
            AND l.external_kind='project' AND l.external_id=b.external_project_id AND l.unlinked_at IS NULL
         LEFT JOIN work_links first ON first.id='link_' || ?1",
    )?
    .query_row(params![project, wave, format!("link_{}", uuid::Uuid::new_v4())], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            loopflow_model::plan::LinkBinding {
                domain: "tracker".into(),
                provider: row.get(3)?,
                external_kind: "project".into(),
                external_id: row.get(4)?,
            },
            row.get(5)?,
            row.get(6)?,
            row.get::<_, String>(7)?,
            row.get::<_, Option<i64>>(8)?,
        ))
    }).optional()?;
    if let Some((id, repo, repository, binding, identifier, url, config, observed_at)) = binding {
        use loopflow_model::plan::PlanField;
        let owner = WorkId::from(wave);
        super::work_records::apply_link_in(
            conn,
            (&repo, &repository),
            &id,
            &[
                PlanField::LinkOwner(owner),
                PlanField::Binding(binding),
                PlanField::ExternalIdentifier(identifier),
                PlanField::ExternalUrl(url),
                PlanField::LinkConfig(Some(serde_json::from_str(&config)?)),
            ],
            origin,
        )?;
        conn.prepare_cached(
            "UPDATE work_links SET synced_at=?2 WHERE id=?1 AND synced_at IS NOT ?2",
        )?
        .execute(params![id, observed_at])?;
    }
    Ok(())
}

/// Task parents belong to the same repository and cannot form a cycle.
pub(super) fn parent_refusal(
    conn: &Connection,
    task: &str,
    parent: &str,
) -> StoreResult<Option<StoreError>> {
    let found: Option<(bool, bool)> = conn
        .prepare_cached(
            "WITH RECURSIVE up(id) AS (
                 SELECT id FROM tasks WHERE id=?2
                 UNION SELECT t.parent_task_id FROM tasks t JOIN up ON up.id=t.id
                 WHERE t.parent_task_id IS NOT NULL
             ) SELECT parent.repository_id IS CASE WHEN child.id=child.repository_id
                   THEN NULL ELSE child.repository_id END, EXISTS(SELECT 1 FROM up WHERE id=?1)
               FROM tasks child JOIN tasks parent ON parent.id=?2 WHERE child.id=?1",
        )?
        .query_row(params![task, parent], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?;
    Ok(match found {
        None => Some(StoreError::InvalidAuthority(
            "parent Work is not known to this Machine".into(),
        )),
        Some((false, _)) => Some(StoreError::InvalidAuthority(
            "parent Work belongs to another repository".into(),
        )),
        Some((true, true)) => Some(StoreError::InvalidData(
            "Work cannot be its own ancestor".into(),
        )),
        Some((true, false)) => None,
    })
}

/// Registration is acquired by the application before the command transaction.
fn registered_repository_in(
    conn: &Connection,
    repo: &str,
) -> StoreResult<loopflow_model::durable::RepositoryId> {
    super::repositories::repository_id_in(conn, repo)?.ok_or(StoreError::NotFound)
}

/// Keep the Wave row used by released queries and foreign keys during the
/// expand migration. Name, parent and retirement come from Work. Repository
/// relocation still owns the released checkout address on an existing row.
pub(super) fn save_released_wave(conn: &Connection, id: &str) -> StoreResult<()> {
    let written = conn.prepare_cached(
        "INSERT INTO waves(id,name,repo,created_at,parent_wave_id,retired_at,superseded_by_wave_id,
                           retirement_reason,work_state,work_terminal_at)
         SELECT w.id,w.short_name,r.repo,w.created_at,parent.id,
                COALESCE(w.abandoned_at,unixepoch(w.planning_completed_at)),
                (SELECT id FROM waves WHERE id=w.superseded_by_id),w.abandon_reason,
                CASE WHEN w.abandoned_at IS NOT NULL THEN 'abandoned'
                     WHEN w.planning_completed_at IS NOT NULL THEN 'done' ELSE 'ready' END,
                COALESCE(w.abandoned_at,unixepoch(w.planning_completed_at))
         FROM tasks w JOIN repository_plans r ON r.id=w.repository_id
         LEFT JOIN waves parent ON parent.id=w.parent_task_id
         WHERE w.id=?1 AND w.short_name IS NOT NULL AND (w.parent_task_id=r.id OR parent.id IS NOT NULL)
         ON CONFLICT(id) DO UPDATE SET
             name=excluded.name,created_at=excluded.created_at,
             parent_wave_id=excluded.parent_wave_id,retired_at=excluded.retired_at,
             superseded_by_wave_id=excluded.superseded_by_wave_id,retirement_reason=excluded.retirement_reason,
             work_state=CASE WHEN excluded.retired_at IS NOT NULL OR waves.retired_at IS NOT NULL
                             THEN excluded.work_state ELSE waves.work_state END,
             work_terminal_at=CASE WHEN excluded.retired_at IS NOT NULL OR waves.retired_at IS NOT NULL
                                   THEN excluded.work_terminal_at ELSE waves.work_terminal_at END",
    )?.execute([id])?;
    if written == 0 {
        // A cleared name or a parent without a released row has no legacy locator.
        // Retain the old row for foreign keys while releasing its address.
        conn.prepare_cached(
            "UPDATE waves SET retired_at=unixepoch() WHERE id=?1 AND retired_at IS NULL",
        )?
        .execute([id])?;
    }
    Ok(())
}

fn missing_identity() -> StoreError {
    StoreError::InvalidData("required planning identity is missing".into())
}

fn ensure_record(
    conn: &Connection,
    repo: &str,
    target: &RecordTarget,
    fields: &[WorkValue],
) -> StoreResult<bool> {
    let (_, id) = target.key();
    let storage = match target {
        RecordTarget::Wave(_) => "tasks",
        _ => target.table(),
    };
    let exists = conn.query_row(
        &format!("SELECT EXISTS(SELECT 1 FROM {storage} WHERE id=?1)"),
        [id],
        |r| r.get::<_, bool>(0),
    )?;
    if exists {
        return Ok(false);
    }
    // The value the edits leave a field with.
    macro_rules! last {
        ($field:ident) => {
            fields.iter().rev().find_map(|field| match field {
                WorkValue::$field(value) => Some(value),
                _ => None,
            })
        };
    }
    match target {
        RecordTarget::Wave(_) => {
            let repository = registered_repository_in(conn, repo)?;
            let name = last!(WaveName).ok_or_else(missing_identity)?;
            let parent = last!(WaveParent).and_then(Option::as_ref);
            let retired = last!(WaveRetired).copied().flatten();
            conn.execute(
                "INSERT INTO tasks(id,repository_id,parent_task_id,short_name,
                                   issue_title,issue_description,abandoned_at,planning_state,created_at,updated_at)
                 VALUES(?1,?2,COALESCE(?4,?2),?3,?3,'',?5,
                        CASE WHEN ?5 IS NULL THEN 'planned' ELSE 'canceled' END,unixepoch(),unixepoch())",
                params![id, repository.as_str(), name, parent, retired],
            )?;
            if let Some(parent) = parent {
                if let Some(refusal) = parent_refusal(conn, id, parent.as_str())? {
                    return Err(refusal);
                }
            }
            save_released_wave(conn, id)?;
        }
        RecordTarget::Project(_) => {
            let wave = last!(ProjectWave).ok_or_else(missing_identity)?;
            conn.execute(
                "INSERT INTO projects(id,wave_id,created_at,updated_at,description) VALUES(?1,?2,unixepoch(),unixepoch(),'')",
                params![id, wave],
            )?;
        }
        RecordTarget::Task(_) => {
            let project = last!(TaskProject).ok_or_else(missing_identity)?;
            let identifier = last!(TaskIdentifier).and_then(Option::as_deref);
            let repository = registered_repository_in(conn, repo)?;
            conn.execute("INSERT INTO tasks(id,project_id,issue_identifier,created_at,updated_at,repository_id) VALUES(?1,?2,?3,unixepoch(),unixepoch(),?4)",params![id,project,identifier,repository.as_str()])?;
        }
        RecordTarget::Comment(_) => {
            let task = last!(CommentTask).ok_or_else(missing_identity)?;
            let content = last!(CommentContent).ok_or_else(missing_identity)?;
            conn.execute("INSERT INTO task_comments(id,task_id,body,author,created_at) VALUES(?1,?2,?3,?4,?5)",params![id,task,content.body,serde_json::to_string(&content.author)?,content.created_at])?;
        }
        RecordTarget::Memory(_) => {
            let owner = last!(MemoryOwner).ok_or_else(missing_identity)?;
            let (kind, owner_id) = super::work_records::memory_owner(conn, owner)?;
            let text = last!(MemoryText).ok_or_else(missing_identity)?;
            let source = last!(MemorySource).ok_or_else(missing_identity)?;
            let created_at = last!(MemoryCreatedAt).ok_or_else(missing_identity)?;
            let retired = last!(MemoryRetiredAt).copied().flatten();
            conn.execute("INSERT INTO work_memories(id,repo,owner_kind,owner_id,body,source,created_at,updated_at,retired_at)
                          VALUES(?1,?2,?3,?4,?5,?6,?7,?7,?8)",
                         params![id,repo,kind,owner_id,text,source,created_at,retired])?;
        }
    }
    Ok(true)
}

fn grouped(edits: &[WorkEdit]) -> StoreResult<BTreeMap<RecordTarget, Vec<WorkValue>>> {
    let mut records = BTreeMap::<_, Vec<_>>::new();
    for edit in edits {
        let target = RecordTarget::parse(&edit.target, &edit.change)?;
        let mut change = edit.change.clone();
        change.canonicalize().map_err(invalid_data)?;
        records.entry(target).or_default().push(change);
    }
    Ok(records)
}

pub(crate) fn write(
    conn: &Connection,
    edits: &[WorkEdit],
    origin: WriteOrigin,
) -> StoreResult<bool> {
    let mut changed = false;
    for (target, values) in grouped(edits)? {
        changed |= write_record(conn, &target, &values, origin, false)?;
    }
    Ok(changed)
}

/// Save local Work in the caller's transaction, with the tracker actions it
/// asks for.
pub(crate) fn local(conn: &Connection, edits: &[WorkEdit]) -> StoreResult<bool> {
    write(conn, edits, WriteOrigin::Local)
}

/// Save what the tracker holds, which it needs no action to learn.
pub(crate) fn tracker(conn: &Connection, edits: &[WorkEdit]) -> StoreResult<bool> {
    write(conn, edits, WriteOrigin::Tracker)
}

/// Create shared records before attaching any machine-local execution data.
pub(crate) fn create(
    conn: &Connection,
    repo: &str,
    edits: &[WorkEdit],
    origin: WriteOrigin,
) -> StoreResult<()> {
    let records = grouped(edits)?;
    let mut created = BTreeSet::new();
    for (target, values) in &records {
        if ensure_record(conn, repo, target, values)? {
            created.insert(target);
        }
    }
    for (target, values) in &records {
        write_record(conn, target, values, origin, created.contains(target))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{create, local};
    use crate::session::{LfSession, TitleSource};
    use crate::sqlite::{SessionCaller, SqliteStore};
    use crate::work::task::NewTask;
    use crate::work::wave::Wave;
    use loopflow_model::durable::ProjectId;
    use loopflow_model::id::{WaveId, WorkId};
    use loopflow_model::plan::{Disposition, WorkValue as Edit};

    fn plan(store: &SqliteStore) -> WorkId {
        let wave = Wave::new(WaveId::new(), "planning".into(), "/repo".into());
        crate::test_fixture::wave(store, &wave);
        let project = ProjectId::for_wave(wave.id());
        {
            let mut conn = store.conn.lock().unwrap();
            let tx = conn.transaction().unwrap();
            create(
                &tx,
                "/repo",
                &crate::work::edit::WorkEdit::for_target(
                    project.as_str(),
                    &[
                        Edit::ProjectWave(wave.id().into()),
                        Edit::ProjectSlug(Some("plan".into())),
                        Edit::ProjectName(Some("Plan".into())),
                    ],
                ),
                super::WriteOrigin::Local,
            )
            .unwrap();
            tx.commit().unwrap();
        }
        let id = WorkId::new();
        store
            .create_task(&NewTask {
                parent_task_id: None,
                repository_id: crate::test_fixture::repository(store, "/repo"),
                id: id.clone(),
                project_id: Some(project),
                title: "Original".into(),
                description: "Brief".into(),
                due_date: None,
            })
            .unwrap();
        id
    }

    #[test]
    fn invalid_target_rejects_the_batch_before_any_write() {
        use crate::work::edit::WorkEdit;
        let (_home, store, id) = crate::test_fixture::store_with_task();
        let mut edits = WorkEdit::for_target(id.as_str(), &[Edit::TaskRank(42)]);
        edits.extend(WorkEdit::for_target(
            "not-a-project",
            &[Edit::ProjectRank(9)],
        ));
        let conn = store.conn.lock().unwrap();
        let before = conn.total_changes();
        assert!(matches!(
            local(&conn, &edits),
            Err(crate::StoreError::InvalidData(_))
        ));
        assert_eq!(conn.total_changes(), before);
    }

    #[test]
    fn local_task_fields_survive_restart() {
        let (_home, store, id) = crate::test_fixture::store_with_task();
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE tasks SET planning_due_date='2026-10-15' WHERE id=?1",
                [id.as_str()],
            )
            .unwrap();
        let before = store.task(&id).unwrap().unwrap();
        let path = std::path::PathBuf::from(store.conn.lock().unwrap().path().unwrap());
        {
            let mut conn = store.conn.lock().unwrap();
            let tx = conn.transaction().unwrap();
            local(
                &tx,
                &crate::work::edit::WorkEdit::for_target(
                    id.as_str(),
                    &[
                        Edit::TaskRank(7),
                        Edit::TaskAssignee(Some("assignee-1".into())),
                        Edit::Disposition(Disposition {
                            planning_state: Some("completed".into()),
                            planning_completed: 1,
                            planning_completed_at: Some("2026-10-10T12:00:00Z".into()),
                        }),
                    ],
                ),
            )
            .unwrap();
            tx.commit().unwrap();
        }
        drop(store);
        let store = crate::test_fixture::open(&path).unwrap();
        let saved = store.task(&id).unwrap().unwrap();
        assert_eq!(saved.rank, 7);
        assert_eq!(saved.assignee.as_deref(), Some("assignee-1"));
        assert_eq!(saved.state.as_deref(), Some("completed"));
        assert_eq!(saved.completed_at.as_deref(), Some("2026-10-10T12:00:00Z"));
        assert_eq!(saved.worktree, before.worktree);
        assert_eq!(saved.branch, before.branch);
        assert_eq!(saved.due_date, before.due_date);
        assert_eq!(saved.rank, 7);
    }

    #[test]
    fn local_identifier_repair_uses_saved_titles_and_attachments() {
        let (_home, store, task) = crate::test_fixture::store_with_task();
        let template = crate::test_fixture::unpublished_conversation(Some(task.clone()), None, 1);
        for (id, title_source) in [
            ("editor", TitleSource::Generated),
            ("other", TitleSource::Generated),
            ("human", TitleSource::Human),
        ] {
            store
                .create_session_prepared(
                    LfSession {
                        id: id.into(),
                        title: "Saved title".into(),
                        title_source,
                        artifact_key: Some(crate::session_record::new_artifact_key()),
                        ..template.clone()
                    },
                    None,
                )
                .unwrap();
        }
        let process = loopflow_model::id::LfProcessId::new();
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO processes(id,trace_id,started_at) VALUES(?1,'saved',1)",
                [&process],
            )
            .unwrap();
        let caller = SessionCaller {
            agent: None,
            capture_key: None,
        };
        let old = store
            .attach_session("editor", None, &process, None, &caller)
            .unwrap();
        store
            .attach_session("editor", Some(&old), &process, None, &caller)
            .unwrap();
        let mut conn = store.conn.lock().unwrap();
        let tx = conn.transaction().unwrap();
        local(
            &tx,
            &crate::work::edit::WorkEdit::for_target(
                task.as_str(),
                &[Edit::TaskIdentifier(Some("ENG-123".into()))],
            ),
        )
        .unwrap();
        tx.commit().unwrap();
        drop(conn);
        for id in ["editor", "other"] {
            assert_eq!(
                store.session(id).unwrap().unwrap().title,
                "ENG-123 Saved title"
            );
        }
        assert_eq!(
            store.session("human").unwrap().unwrap().title,
            "Saved title"
        );
    }

    #[test]
    fn structured_project_fields_survive_restart_without_markdown() {
        let left = tempfile::tempdir().unwrap();
        let path = left.path().join("db");
        let a = crate::test_fixture::open(&path).unwrap();
        let task = plan(&a);
        let project = a.task(&task).unwrap().unwrap().project_id;
        let mut saved = a.project(project.as_ref().unwrap()).unwrap().unwrap();
        // These strings would be interpreted as Markdown by the retired storage path.
        saved.description = "Authored purpose\nworkflow: literal prose\n## KRs\n- [ ] prose".into();
        a.insert_project(&saved).unwrap();
        drop(a);
        let a = crate::test_fixture::open(&path).unwrap();
        assert_eq!(
            a.project(project.as_ref().unwrap()).unwrap().unwrap(),
            saved
        );
    }

    #[test]
    fn task_parent_sql_returns_only_task_parents() {
        let home = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&home.path().join("loopflow.db")).unwrap();
        let repo = crate::test_fixture::repository(&store, "/saved/repository");
        let wave = Wave::new(WaveId::new(), "delivery".into(), "/saved/repository".into());
        crate::test_fixture::wave(&store, &wave);
        let task = WorkId::new();
        store
            .create_task(&NewTask {
                parent_task_id: None,
                repository_id: repo.clone(),
                id: task.clone(),
                project_id: None,
                title: "Parent task".into(),
                description: String::new(),
                due_date: None,
            })
            .unwrap();
        let conn = store.conn.lock().unwrap();
        let read_parent = |parent_id: &str| -> Option<String> {
            conn.query_row(
                &format!("SELECT ({})", super::task_parent_sql("?1")),
                [parent_id],
                |row| row.get(0),
            )
            .unwrap()
        };
        assert_eq!(
            read_parent(loopflow_model::id::WorkId::PERSONAL_ROOT_ID),
            None
        );
        assert_eq!(read_parent(repo.as_str()), None);
        assert_eq!(read_parent(wave.id().as_str()), None);
        assert_eq!(read_parent("missing-parent-id"), None);
        assert_eq!(read_parent(task.as_str()).as_deref(), Some(task.as_str()));
    }
}
