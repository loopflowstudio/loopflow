//! Accept supplied Linear facts and canonical Work in one SQL transaction.

use super::tracker_actions::{self, ActionKind, TrackerAction, PROJECT_ACTION};
use super::work_tree::project_binding;
use super::{self as sqlite, planning_write, SqliteStore};
use crate::planning::{
    revision_nanos, ProjectInventory, StateHistory, TrackerItem, TrackerProject,
};
use crate::planning_sync::TrackerKind;
use crate::{StoreError, StoreResult};
use loopflow_model::durable::TaskId;
use loopflow_model::id::{WaveId, WorkId};
use loopflow_model::plan::{Disposition, LinkBinding, PlanField, WorkValue as Edit};
use rusqlite::{named_params, params, Connection, OptionalExtension, Transaction};

fn work_repo(conn: &Connection, work: &str) -> StoreResult<String> {
    Ok(conn
        .prepare_cached(
            "SELECT r.repo FROM tasks w JOIN repository_plans r ON r.id=w.repository_id
             WHERE w.id=?1 AND r.selected=1",
        )?
        .query_row([work], |row| row.get(0))?)
}

pub fn accept_linear_project_in(
    store: &SqliteStore,
    wave: &WaveId,
    project: &TrackerProject,
    observed_at: i64,
    tracker: TrackerKind,
) -> StoreResult<()> {
    save_work_project(store, wave.as_str(), project, observed_at, tracker, false)
}

pub fn link_work_project(
    store: &SqliteStore,
    work: &WorkId,
    project: &TrackerProject,
    observed_at: i64,
    tracker: TrackerKind,
    existing: bool,
) -> StoreResult<()> {
    save_work_project(
        store,
        work.as_str(),
        project,
        observed_at,
        tracker,
        existing,
    )
}

/// Refresh a Project through its current link. A delayed reply cannot bind Work.
pub fn accept_project_readback(
    store: &SqliteStore,
    repo: &str,
    project: &TrackerProject,
    observed_at: i64,
    tracker: TrackerKind,
) -> StoreResult<()> {
    let mut conn = store.conn.lock().expect("store mutex poisoned");
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    accept_project(&tx, repo, project, observed_at, tracker.as_str())?;
    tx.commit()?;
    Ok(())
}

/// Check the named Project before registering a Wave. Linking repeats this check
/// inside the transaction that claims the Project.
pub fn check_project_link(store: &SqliteStore, repo: &str, project: &str) -> StoreResult<()> {
    let conn = store.conn.lock().expect("store mutex poisoned");
    check_project_link_in(&conn, repo, TrackerKind::Linear.as_str(), project)
}

fn check_project_link_in(
    conn: &Connection,
    repo: &str,
    tracker: &str,
    project: &str,
) -> StoreResult<()> {
    let owner: Option<String> = conn
        .query_row(
            "SELECT w.id
             FROM repository_plans r JOIN work_links l ON l.repo_id=r.id
             JOIN tasks w ON w.id=l.work_id
             WHERE r.repo=?1 AND r.selected=1 AND l.external_id=?2 AND l.provider=?3
               AND l.domain='tracker' AND l.external_kind='project'
               AND l.unlinked_at IS NULL AND w.abandoned_at IS NULL",
            params![repo, project, tracker],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(owner) = owner {
        let id =
            WorkId::parse(&owner).map_err(|error| StoreError::InvalidData(error.to_string()))?;
        let label = super::work_tree::label(conn, &id)?;
        return Err(StoreError::InvalidData(format!(
            "Tracker Project {project} is already linked to {label}"
        )));
    }
    Ok(())
}

pub fn link_wave_project_in(
    store: &SqliteStore,
    wave: &WaveId,
    project: &TrackerProject,
    observed_at: i64,
    tracker: TrackerKind,
) -> StoreResult<()> {
    save_work_project(store, wave.as_str(), project, observed_at, tracker, true)
}

/// Bind a Project, keeping the old destination of any action already sent.
fn save_work_project(
    store: &SqliteStore,
    work: &str,
    project: &TrackerProject,
    observed_at: i64,
    tracker: TrackerKind,
    existing: bool,
) -> StoreResult<()> {
    use planning_write::WriteOrigin;

    let mut conn = store.conn.lock().expect("store mutex poisoned");
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let repo = work_repo(&tx, work)?;
    let id = WorkId::parse(work).map_err(|error| StoreError::InvalidData(error.to_string()))?;
    let label = super::work_tree::label(&tx, &id)?;
    let provider = tracker.as_str();
    let linked = project_binding(&tx, work, provider)?;
    if linked.as_deref() != Some(project.id.as_str()) {
        check_project_link_in(&tx, &repo, provider, &project.id)?;
        let different_kind = tx
            .prepare_cached(
                "SELECT 1 FROM repository_plans r JOIN work_links l ON l.repo_id=r.id
             WHERE r.repo=?1 AND r.selected=1 AND l.external_id=?2 AND l.provider=?3
               AND l.domain='tracker' AND l.external_kind<>'project' AND l.unlinked_at IS NULL",
            )?
            .exists(params![repo, project.id, provider])?;
        if different_kind {
            return Err(StoreError::InvalidData(format!(
                "Tracker object {} is already linked as another kind",
                project.id
            )));
        }
        if !tx
            .prepare_cached(
                "SELECT 1 FROM tasks WHERE id=?1 AND planning_deleted_at IS NULL
             AND abandoned_at IS NULL AND planning_completed_at IS NULL",
            )?
            .exists([work])?
        {
            return Err(StoreError::InvalidData(format!("Work {label} has ended")));
        }
        if existing {
            let unresolved = tx
                .prepare_cached(&format!(
                    "SELECT 1 FROM tracker_actions WHERE work_id=?1 AND tracker=?2
                 AND {PROJECT_ACTION} AND phase='sent'"
                ))?
                .exists(params![work, provider])?;
            if unresolved {
                return Err(StoreError::InvalidData(format!(
                    "Work {label}'s Project has an unresolved tracker action; sync it before linking"
                )));
            }
            if let Some(linked) = &linked {
                let placement = crate::work::ancestry::placement_subtree("?1", "?2");
                let tracked: i64 = tx.query_row(
                    &format!(
                        "{placement}
                        SELECT count(*) FROM placement m CROSS JOIN tasks t ON t.id=m.id
                        WHERE t.external_issue_id IS NOT NULL"
                    ),
                    params![work, provider],
                    |row| row.get(0),
                )?;
                if tracked > 0 {
                    return Err(StoreError::InvalidData(format!(
                        "Work {label}'s Project links tracker Project {linked}, which holds {tracked} of its Tasks; move them to {} in the tracker first",
                        project.id
                    )));
                }
            }
            tx.execute(
                &format!("UPDATE tracker_actions SET phase='retired',error='linked to an existing tracker Project'
                 WHERE work_id=?1 AND tracker=?2 AND {PROJECT_ACTION} AND phase='queued'"),
                params![work, provider],
            )?;
        } else if linked.is_some() {
            return Err(StoreError::InvalidData(format!(
                "Work {work} already has a {provider} Project"
            )));
        }
        let released: Option<String> = tx.prepare_cached(
            "SELECT l.work_id FROM repository_plans r
             JOIN work_links l ON l.repo_id=r.id JOIN tasks w ON w.id=l.work_id
             WHERE r.repo=?1 AND r.selected=1 AND l.external_id=?2 AND l.provider=?3 AND l.domain='tracker'
               AND l.external_kind='project' AND l.unlinked_at IS NULL
               AND w.abandoned_at IS NOT NULL",
        )?.query_row(params![repo, project.id, provider], |row| row.get(0)).optional()?;
        let binding = PlanField::Binding(LinkBinding {
            domain: "tracker".into(),
            provider: provider.into(),
            external_kind: "project".into(),
            external_id: project.id.clone(),
        });
        let url = PlanField::ExternalUrl(project.url.clone());
        super::work_records::validate(&binding)?;
        super::work_records::validate(&url)?;
        super::work_records::apply_link(
            &tx,
            &repo,
            &format!("link_{}", uuid::Uuid::new_v4()),
            &[
                PlanField::LinkOwner(
                    WorkId::parse(work)
                        .map_err(|error| StoreError::InvalidData(error.to_string()))?,
                ),
                binding,
                url,
            ],
            WriteOrigin::Tracker,
        )?;
        tracker_actions::queue_membership(&tx, work, tracker, Some(&project.id), false)?;
        if let Some(released) = released {
            tracker_actions::retire_stranded_tasks_in(&tx, &released)?;
        }
    }
    accept_project(&tx, &repo, project, observed_at, provider)?;
    if !existing && linked.is_none() && tracker == TrackerKind::Linear {
        let id = WorkId::parse(work).map_err(|e| StoreError::InvalidData(e.to_string()))?;
        super::planning_order::send_local_order_in(&tx, &id)?;
    }
    tx.commit()?;
    Ok(())
}

pub fn unlink_work_project(
    store: &SqliteStore,
    work: &WorkId,
    tracker: TrackerKind,
) -> StoreResult<()> {
    let mut conn = store.conn.lock().expect("store mutex poisoned");
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let repo = work_repo(&tx, work.as_str())?;
    let provider = tracker.as_str();
    let link: Option<String> = tx
        .prepare_cached(
            "SELECT id FROM work_links WHERE work_id=?1 AND domain='tracker'
         AND provider=?2 AND external_kind='project' AND unlinked_at IS NULL",
        )?
        .query_row(params![work, provider], |row| row.get(0))
        .optional()?;
    if let Some(link) = link {
        super::work_records::apply_link(
            &tx,
            &repo,
            &link,
            &[PlanField::UnlinkedAt(Some(crate::rows::now_unix()))],
            planning_write::WriteOrigin::Local,
        )?;
        tx.execute(
            &format!("UPDATE tracker_actions SET phase='retired',error='the tracker Project was unlinked'
             WHERE work_id=?1 AND tracker=?2 AND {PROJECT_ACTION} AND phase='queued'"),
            params![work, provider],
        )?;
    }
    tx.commit()?;
    Ok(())
}

pub fn reconcile_linear_project_teams_in(
    store: &SqliteStore,
    wave: &WaveId,
    project: &TrackerProject,
    observed_at: i64,
) -> StoreResult<()> {
    // Linear-only: Teams and ordered issues.
    let tracker = TrackerKind::Linear.as_str();
    let mut conn = store.conn.lock().expect("store mutex poisoned");
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let repo = work_repo(&tx, wave.as_str())?;
    // Reteam orders Team relationships only. Retain independently newer entity facts.
    tx.execute(
        "UPDATE tracker_projects SET team_ids=?4 WHERE repo=?1 AND tracker=?2 AND id=?3",
        params![
            repo,
            tracker,
            project.id,
            serde_json::to_string(&project.team_ids)?
        ],
    )?;
    accept_project(&tx, &repo, project, observed_at, tracker)?;
    tx.commit()?;
    Ok(())
}

pub fn accept_linear_issue_in(
    store: &SqliteStore,
    repo: &str,
    issue: &TrackerItem,
    project: Option<&TrackerProject>,
    observed_at: i64,
    tracker: TrackerKind,
) -> StoreResult<()> {
    accept_issue_readback(
        store,
        repo,
        issue,
        project,
        observed_at,
        tracker,
        IssueRead::Snapshot,
    )
}

/// Team deltas deliver ownership markers with the issue. Reassert only after
/// the event has imported those comments, so a takeover wins in the same read.
#[derive(Debug)]
#[non_exhaustive]
pub enum IssueRead {
    Snapshot,
    StateHistory(String, StateHistory),
    TeamDelta,
}

/// Accept tracker detail and, for one attempted state change, its history since sending.
pub fn accept_issue_readback(
    store: &SqliteStore,
    repo: &str,
    issue: &TrackerItem,
    project: Option<&TrackerProject>,
    observed_at: i64,
    tracker: TrackerKind,
    read: IssueRead,
) -> StoreResult<()> {
    let tracker = tracker.as_str();
    let mut conn = store.conn.lock().expect("store mutex poisoned");
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let mut item = issue.clone();
    // Detail queries do not observe relative list order.
    if let Some(rank) = tx.query_row(
        "SELECT rank FROM tracker_items WHERE repo=?1 AND tracker=?2 AND id=?3 AND project_id IS ?4",
        params![repo,tracker,item.id,item.project_id], |row| row.get::<_,u32>(0),
    ).optional()? {
        item.rank = rank;
    }
    // Project revisions are independent of the issue revision and request age.
    if let Some(project) = project {
        accept_project(&tx, repo, project, observed_at, tracker)?;
    }
    let accepted = put_item(&tx, repo, observed_at, &item, tracker)?;
    if accepted {
        tx.execute(
            "UPDATE tracker_items SET needs_refresh=0 WHERE repo=?1 AND tracker=?2 AND id=?3",
            params![repo, tracker, issue.id],
        )?;
    }
    apply_items(
        &tx,
        repo,
        std::slice::from_ref(issue),
        tracker,
        match read {
            IssueRead::StateHistory(..) if !accepted => IssueRead::Snapshot,
            other => other,
        },
    )?;
    tx.commit()?;
    Ok(())
}

/// Accept the linked Linear Project and the complete list of its issues.
pub fn accept_linear_inventory_in(
    store: &SqliteStore,
    work: &str,
    inventory: &ProjectInventory,
    observed_at: i64,
) -> StoreResult<()> {
    // Linear-only: Teams and ordered issues.
    let tracker = TrackerKind::Linear.as_str();
    let mut conn = store.conn.lock().expect("store mutex poisoned");
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let repo = work_repo(&tx, work)?;
    let ProjectInventory { project, items } = inventory;
    if project_binding(&tx, work, tracker)?.is_some_and(|held| held != project.id) {
        return Err(StoreError::InvalidData(format!(
            "Project {} is no longer linked to Work {work}",
            project.id
        )));
    }
    for item in items {
        put_item(&tx, &repo, observed_at, item, tracker)?;
    }
    tx.execute(
        "INSERT INTO tracker_wave_sync(wave_id,tracker,initiative,synced_at) SELECT id,?2,'',?3 FROM waves WHERE id=?1
         ON CONFLICT(wave_id) DO UPDATE SET tracker=excluded.tracker,
         synced_at=MAX(tracker_wave_sync.synced_at,excluded.synced_at)",
        params![work, tracker, observed_at],
    )?;
    accept_project(&tx, &repo, project, observed_at, tracker)?;
    apply_items(&tx, &repo, items, tracker, IssueRead::Snapshot)?;
    // A list can include an issue that just moved. Only members set this Project's order.
    let members = items
        .iter()
        .filter(|item| item.project_id.as_deref() == Some(&project.id));
    observe_order(&tx, &repo, &project.id, members, tracker)?;
    tx.commit()?;
    Ok(())
}

/// Return the complete observed order as local Task ids from the same transaction.
pub fn accept_linear_project_order_in(
    store: &SqliteStore,
    repo: &str,
    project: &str,
    items: &[TrackerItem],
) -> StoreResult<Option<Vec<String>>> {
    // Linear-only: Teams and ordered issues.
    let tracker = TrackerKind::Linear.as_str();
    let mut conn = store.conn.lock().expect("store mutex poisoned");
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let now = crate::rows::now_unix();
    for item in items {
        put_item(&tx, repo, now, item, tracker)?;
    }
    apply_items(&tx, repo, items, tracker, IssueRead::Snapshot)?;
    let accepted = observe_order(&tx, repo, project, items.iter(), tracker)?;
    tx.commit()?;
    Ok(accepted)
}

fn put_project(
    conn: &Connection,
    repo: &str,
    observed_at: i64,
    project: &TrackerProject,
    tracker: &str,
) -> StoreResult<()> {
    let team_ids = serde_json::to_string(&project.team_ids)?;
    let status = project.status.as_str();
    let values = named_params! {
        ":repo": repo, ":tracker": tracker, ":id": &project.id,
        ":observed_at": observed_at,
        ":slug": &project.slug,
        ":name": &project.name,
        ":summary": &project.summary,
        ":status": &status,
        ":team_ids": &team_ids,
        ":description": &project.description,
        ":revision": &project.revision,
        ":url": &project.url,
    };
    let revision = revision_nanos(project.revision.as_deref())?;
    let previous = conn
        .query_row(
            "SELECT revision,observed_at,archived FROM tracker_projects
             WHERE repo=?1 AND tracker=?2 AND id=?3",
            params![repo, tracker, project.id],
            |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, bool>(2)?,
                ))
            },
        )
        .optional()?;
    if let Some((previous, acquired, archived)) = previous {
        // Reads order like issues: by revision, then by read time. A read
        // without a revision sorts below one that has it.
        if archived || (revision, observed_at) < (revision_nanos(previous.as_deref())?, acquired) {
            return Ok(());
        }
    }
    conn.execute(
        "INSERT INTO tracker_projects(repo,tracker,id,observed_at,slug,name,summary,status,team_ids,description,revision,url,description_revision,description_observed_at)
         VALUES(:repo,:tracker,:id,:observed_at,:slug,:name,:summary,:status,:team_ids,:description,:revision,:url,
             CASE WHEN :description IS NOT NULL THEN :revision END,
             CASE WHEN :description IS NOT NULL THEN :observed_at END)
         ON CONFLICT(repo,tracker,id) DO UPDATE SET
         observed_at=excluded.observed_at,revision=excluded.revision,
         slug=excluded.slug,name=excluded.name,summary=excluded.summary,status=excluded.status,team_ids=excluded.team_ids,
         url=COALESCE(excluded.url,tracker_projects.url),
         description=COALESCE(excluded.description,tracker_projects.description),
         description_revision=CASE WHEN excluded.description IS NOT NULL THEN excluded.revision ELSE description_revision END,
         description_observed_at=COALESCE(excluded.description_observed_at,description_observed_at)", values,
    )?;
    Ok(())
}

fn put_item(
    conn: &Connection,
    repo: &str,
    observed_at: i64,
    item: &TrackerItem,
    tracker: &str,
) -> StoreResult<bool> {
    let revision = revision_nanos(item.revision.as_deref())?;
    let change: Option<(Option<i64>, bool)> = conn
        .query_row(
            "SELECT revision_ns,removed FROM tracker_events WHERE issue_id=?1",
            [&item.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    if change.is_some_and(|(floor, removed)| removed || revision < floor) {
        return Ok(false);
    }
    let previous = conn
        .query_row(
            "SELECT revision,observed_at,state IS NOT :state OR completed IS NOT :completed
             FROM tracker_items WHERE repo=:repo AND tracker=:tracker AND id=:id",
            named_params! { ":repo": repo, ":tracker": tracker, ":id": &item.id,
                ":completed": &item.completed,
                ":state": &item.state,
            },
            |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, bool>(2)?,
                ))
            },
        )
        .optional()?;
    let mut status_changed = previous.is_none();
    if let Some((previous, acquired, changed)) = previous {
        // Linear changes some fields without moving `updatedAt`, so one revision
        // can carry different facts: reads order by revision, then by read time.
        if (revision, observed_at) < (revision_nanos(previous.as_deref())?, acquired) {
            return Ok(false);
        }
        status_changed = changed;
    }
    conn.execute(
        "INSERT INTO tracker_items(repo,tracker,id,observed_at,identifier,project_id,revision,branch_name,url,name,description,rank,completed,completed_at,due_date,state,team_id,assignee,claimed_project_id,completed_at_observed,due_date_observed,project_id_observed,assignee_observed,parent_id,parent_id_observed)
         VALUES(:repo,:tracker,:id,:observed_at,:identifier,:project_id,:revision,:branch_name,:url,:name,:description,:rank,:completed,:completed_at,:due_date,:state,:team_id,:assignee,:project_id,1,1,1,1,:parent_id,:parent_observed)
         ON CONFLICT(repo,tracker,id) DO UPDATE SET observed_at=excluded.observed_at,
         identifier=excluded.identifier,project_id=excluded.project_id,revision=excluded.revision,branch_name=excluded.branch_name,url=excluded.url,name=excluded.name,description=excluded.description,rank=excluded.rank,completed=excluded.completed,completed_at=excluded.completed_at,due_date=excluded.due_date,state=excluded.state,team_id=excluded.team_id,assignee=excluded.assignee,
         claimed_project_id=excluded.claimed_project_id,completed_at_observed=1,due_date_observed=1,project_id_observed=1,assignee_observed=1,
         parent_id=excluded.parent_id,parent_id_observed=excluded.parent_id_observed",
        named_params! { ":repo": repo, ":tracker": tracker, ":id": &item.id,
            ":observed_at": observed_at, ":rank": item.rank, ":revision": &item.revision,
            ":identifier": &item.identifier,
            ":project_id": &item.project_id,
            ":branch_name": &item.branch_name,
            ":url": &item.url,
            ":name": &item.name,
            ":description": &item.description,
            ":completed": &item.completed,
            ":completed_at": &item.completed_at,
            ":due_date": &item.due_date,
            ":state": &item.state,
            ":team_id": &item.team_id,
            ":assignee": &item.assignee,
            ":parent_id": &item.parent_id,
            ":parent_observed": item.parent_observed,
        },
    )?;
    if status_changed {
        // A newer authored status supersedes an old end trigger or writeback.
        // Execution and delivery evidence are deliberately untouched.
        if item.is_complete() {
            conn.execute(
                "INSERT INTO task_events(task_id,kind_json,created_at)
                 SELECT t.id,json_object('kind','completed','summary','Completion observed in Linear'),?3
                 FROM tasks t JOIN repository_plans w ON w.id=t.repository_id
                 WHERE t.external_issue_id=?1 AND w.repo=?2 AND t.planning_state IS NOT 'completed'",
                params![item.id,repo,observed_at])?;
        }
        let task: Option<TaskId> = conn
            .query_row(
                "SELECT t.id FROM tasks t JOIN repository_plans r ON r.id=t.repository_id
             WHERE t.external_issue_id=?1 AND r.repo=?2",
                params![item.id, repo],
                |row| row.get::<_, String>(0).map(TaskId::from_raw),
            )
            .optional()?;
        if let Some(task) = task {
            super::work_local::clear_completion_in(conn, &task)?;
        }
    }
    Ok(true)
}

fn observe_order<'a>(
    conn: &Connection,
    repo: &str,
    external: &str,
    items: impl Iterator<Item = &'a TrackerItem>,
    tracker: &str,
) -> StoreResult<Option<Vec<String>>> {
    let work: Option<WorkId> = conn
        .query_row(
            "SELECT l.work_id FROM repository_plans r
             JOIN work_links l ON l.repo_id=r.id
             JOIN tasks w ON w.id=l.work_id
             WHERE r.repo=?2 AND r.selected=1 AND l.external_id=?1 AND l.provider=?3
               AND l.domain='tracker' AND l.external_kind='project' AND l.unlinked_at IS NULL
               AND w.abandoned_at IS NULL",
            params![external, repo, tracker],
            |row| row.get(0),
        )
        .optional()?;
    let Some(work) = work else {
        return Ok(None);
    };
    let members = sqlite::planning_order::members_in(conn, work.as_str(), Some(tracker))?
        .into_iter()
        .collect::<std::collections::HashSet<_>>();
    let mut items = items.collect::<Vec<_>>();
    items.sort_by_key(|i| i.rank);
    // An older list must not order a mixture of old and retained newer facts.
    let mut retained = conn.prepare_cached(
        "SELECT t.id FROM tracker_items i JOIN tasks t ON t.external_issue_id=i.id
         WHERE i.repo=?1 AND i.tracker=?2 AND i.id=?3 AND i.needs_refresh=0
           AND i.revision IS ?4 AND i.rank=?5 AND i.project_id IS ?6",
    )?;
    let mut observed = Vec::with_capacity(items.len());
    for item in items {
        let id = retained
            .query_row(
                params![
                    repo,
                    tracker,
                    item.id,
                    item.revision,
                    item.rank,
                    item.project_id
                ],
                |row| row.get(0),
            )
            .optional()?;
        let Some(id) = id.filter(|id: &String| members.contains(id)) else {
            return Ok(None);
        };
        observed.push(id);
    }
    let accepted = sqlite::planning_order::observe_in(conn, &work, external, &observed)?;
    Ok(accepted.then_some(observed))
}

/// Apply the retained revision, which can be newer than this observation.
fn accept_project(
    tx: &Transaction<'_>,
    repo: &str,
    project: &TrackerProject,
    observed_at: i64,
    tracker: &str,
) -> StoreResult<()> {
    let external = &project.id;
    let previous_description: Option<String> = tx
        .prepare_cached(
            "SELECT description FROM tracker_projects WHERE (repo,tracker,id)=(?1,?2,?3)",
        )?
        .query_row(params![repo, tracker, external], |row| row.get(0))
        .optional()?
        .flatten();
    put_project(tx, repo, observed_at, project, tracker)?;
    let (work, observed_at, revision, link, url, keep_brief, mut edits) = {
        let mut query = tx.prepare_cached(
            "SELECT w.id,p.observed_at,p.revision,p.slug,p.name,p.summary,json_quote(p.status),
                    p.team_ids,CASE WHEN p.description_revision IS p.revision THEN p.description END,
                    l.id,p.url,
                    NULLIF(w.issue_description,'') IS NOT NULL
                    AND w.issue_description IS NOT ?4 AND EXISTS(
                        SELECT 1 FROM legacy_wave_imports imports WHERE imports.work_id=w.id)
                    AND NOT EXISTS(
                        SELECT 1 FROM tracker_actions a WHERE a.work_id=w.id AND a.tracker=p.tracker
                            AND a.remote_id=p.id AND a.subject='project_description' AND a.phase='confirmed')
             FROM repository_plans r
             JOIN tracker_projects p ON (p.repo,p.tracker,p.id)=(r.repo,?2,?3)
             JOIN work_links l ON l.repo_id=r.id AND l.external_id=p.id AND l.provider=p.tracker
                AND l.domain='tracker' AND l.external_kind='project' AND l.unlinked_at IS NULL
             JOIN tasks w ON w.id=l.work_id AND w.repository_id=r.id
             WHERE r.repo=?1 AND r.selected=1 AND p.archived=0 AND w.abandoned_at IS NULL",
        )?;
        let mut rows = query.query(params![repo, tracker, external, previous_description])?;
        let Some(row) = rows.next()? else {
            return Ok(());
        };
        let work: String = row.get(0)?;
        let mut edits = vec![
            Edit::ProjectWave(work.clone()),
            Edit::ProjectLinearId(Some(external.clone())),
            Edit::ProjectSlug(Some(row.get(3)?)),
            Edit::ProjectName(Some(row.get(4)?)),
            Edit::ProjectSummary(row.get(5)?),
            Edit::ProjectStatus(serde_json::from_str(&row.get::<_, String>(6)?)?),
            Edit::ProjectTeams(serde_json::from_str(&row.get::<_, String>(7)?)?),
        ];
        if let Some(description) = row.get::<_, Option<String>>(8)? {
            edits.push(Edit::ProjectDescription(Some(description)));
        }
        (
            work,
            row.get::<_, i64>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, String>(9)?,
            row.get::<_, Option<String>>(10)?,
            row.get::<_, bool>(11)?,
            edits,
        )
    };
    let handle = super::work_records::project_handle("?1");
    let id: Option<String> = tx
        .prepare_cached(&format!("SELECT {handle}"))?
        .query_row([&work], |row| row.get(0))?;
    let owner = WorkId::parse(&work).map_err(|e| StoreError::InvalidData(e.to_string()))?;
    let retired = tracker_actions::reconcile_in(
        tx,
        &tracker_actions::ActionOwner::Project(owner),
        revision.as_deref(),
        &mut edits,
        None,
    )?;
    // The checkout's charter stays local until publishing it is a deliberate edit.
    // Once the tracker holds the brief, its next edit can replace that shared value.
    if keep_brief
        && !retired
            .iter()
            .any(|edit| edit.subject.as_deref() == Some("project_description"))
    {
        edits.retain(|edit| !matches!(edit, Edit::ProjectDescription(_)));
    }
    let Some(id) = id else {
        return super::work_records::read_project(tx, repo, &work, &link, observed_at, url, &edits);
    };
    planning_write::create(
        tx,
        repo,
        &crate::work::edit::WorkEdit::for_target(id.as_str(), &edits),
        crate::sqlite::planning_write::WriteOrigin::Tracker,
    )?;
    tx.execute(
        "UPDATE projects SET pm_snapshot_synced_at=?2 WHERE id=?1",
        params![id.as_str(), observed_at],
    )?;
    Ok(())
}

fn apply_items(
    tx: &Transaction<'_>,
    repo: &str,
    items: &[TrackerItem],
    tracker: &str,
    read: IssueRead,
) -> StoreResult<()> {
    for item in items {
        tracker_actions::attach_in(tx, repo, tracker, &item.id)?;
    }
    let item_ids = serde_json::to_string(&items.iter().map(|item| &item.id).collect::<Vec<_>>())?;
    // Admission and refresh share one accepted observation. Linear sends the
    // issue UUID. Asana sends its external UUID after acquisition.
    let mut query = tx.prepare_cached(
        "WITH arriving AS (SELECT DISTINCT value FROM json_each(?3))
         SELECT target.id,i.observed_at,binding.work_id,i.id,
             i.revision,i.identifier,
             i.name,i.description,
             i.rank,i.url,
             i.branch_name,i.team_id,
             i.assignee,i.due_date,
             i.state,i.completed,
             i.completed_at FROM arriving a
         CROSS JOIN tracker_items i ON (i.repo,i.tracker,i.id)=(?1,?2,a.value)
         JOIN repository_plans r ON r.repo=i.repo AND r.selected=1
         LEFT JOIN work_links binding ON binding.repo_id=r.id AND binding.external_id=i.project_id
            AND binding.domain='tracker' AND binding.provider=i.tracker
            AND binding.external_kind='project' AND binding.unlinked_at IS NULL
         LEFT JOIN tasks area ON area.id=binding.work_id
         LEFT JOIN tracker_projects p ON (p.repo,p.tracker,p.id)=(i.repo,i.tracker,i.project_id)
         LEFT JOIN tasks target ON target.external_issue_id=i.id
         WHERE i.needs_refresh=0
         AND ((area.id IS NOT NULL AND area.abandoned_at IS NULL AND COALESCE(p.archived,0)=0)
              OR (i.project_id_observed=1 AND i.claimed_project_id IS NULL))
         AND (target.id IS NULL OR target.repository_id=r.id)
         AND NOT EXISTS(SELECT 1 FROM tracker_events c WHERE c.issue_id=i.id
             AND c.removed=1)",
    )?;
    let observations = query
        .query_map(params![repo, tracker, item_ids], |row| {
            Ok((
                row.get::<_, Option<String>>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<String>>(2)?,
                vec![
                    Edit::TaskLinearId(Some(row.get(3)?)),
                    Edit::TaskIdentifier(row.get(5)?),
                    Edit::TaskTitle(Some(row.get(6)?)),
                    Edit::TaskDescription(Some(row.get(7)?)),
                    Edit::TaskRank(row.get(8)?),
                    Edit::TaskUrl(row.get(9)?),
                    Edit::TaskBranch(row.get(10)?),
                    Edit::TaskTeam(row.get(11)?),
                    Edit::TaskAssignee(row.get(12)?),
                    Edit::TaskDueDate(row.get(13)?),
                ],
                Disposition {
                    planning_state: row.get(14)?,
                    planning_completed: i64::from(row.get::<_, bool>(15)?),
                    planning_completed_at: row.get(16)?,
                },
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    drop(query);
    let handle = super::work_records::project_handle("?1");
    let mut project_handle = tx.prepare_cached(&format!("SELECT {handle}"))?;
    let state_history = match &read {
        IssueRead::StateHistory(id, history) => Some((id.as_str(), *history)),
        _ => None,
    };
    let mut applied = Vec::new();
    for (existing, observed_at, external, revision, project, mut edits, disposition) in observations
    {
        let id = existing.as_ref().map_or_else(
            || loopflow_model::durable::TaskId::from_issue(&external),
            loopflow_model::durable::TaskId::from_raw,
        );
        edits.push(Edit::Disposition(disposition.clone()));
        edits.push(Edit::TaskProject(project));
        if existing.is_some() {
            let retired = tracker_actions::reconcile_in(
                tx,
                &tracker_actions::ActionOwner::Task(id.clone()),
                revision.as_deref(),
                &mut edits,
                state_history,
            )?;
            record_retirements(tx, &id, &retired, Some(&disposition))?;
        }
        // Reconcile against Work IDs, then write the matching legacy foreign key.
        let Some(Edit::TaskProject(project)) = edits.last_mut() else {
            unreachable!("membership reconciliation preserves the field");
        };
        *project = project_handle.query_row([project.as_deref()], |row| row.get(0))?;
        if existing.is_some() {
            edits.retain(|edit| !matches!(edit, Edit::TaskRank(_)));
        }
        planning_write::create(
            tx,
            repo,
            &crate::work::edit::WorkEdit::for_target(id.as_str(), &edits),
            crate::sqlite::planning_write::WriteOrigin::Tracker,
        )?;
        tx.execute(
            "UPDATE tasks SET pm_snapshot_synced_at=?2 WHERE id=?1",
            params![id.as_str(), observed_at],
        )?;
        if existing.is_some() && tracker == "linear" && !matches!(read, IssueRead::TeamDelta) {
            applied.push(id);
        }
    }
    super::task_ownership::reassert_in(tx, &applied, true, Some(TrackerKind::Linear))?;
    observe_placement(tx, repo, tracker, &item_ids)
}

/// Place Work after the items have arrived, so a parent can arrive after its
/// child or in a different Project. A matching Project confirms local nesting.
fn observe_placement(
    tx: &Transaction<'_>,
    repo: &str,
    tracker: &str,
    item_ids: &str,
) -> StoreResult<()> {
    let inherited = crate::work::ancestry::inherited_project_link("t.id", "i.tracker");
    let mut query = tx.prepare_cached(&format!(
        "WITH arriving AS (SELECT value FROM json_each(?3)), affected AS (
             SELECT value FROM arriving UNION
             SELECT child.id FROM arriving a CROSS JOIN tracker_items child
               ON (child.repo,child.tracker,child.parent_id)=(?1,?2,a.value)
         )
         SELECT t.id,t.parent_task_id,parent.id,i.revision,
                i.parent_id_observed AND (parent.id IS NOT NULL OR
                    (i.parent_id IS NULL AND held.external_issue_id IS NOT NULL)),
                CASE WHEN i.project_id_observed AND NOT EXISTS(
                    SELECT 1 FROM tracker_actions e WHERE e.task_id=t.id AND e.tracker=i.tracker
                    AND e.subject='task_project' AND e.kind='field' AND e.phase IN ('queued','sent'))
                THEN CASE WHEN area.id IS NOT NULL AND area.abandoned_at IS NULL
                               AND COALESCE(p.archived,0)=0 THEN area.id
                          WHEN i.claimed_project_id IS NULL THEN t.repository_id END END,
                {inherited} IS binding.id OR (held.external_issue_id IS NOT NULL
                   AND (NOT i.parent_id_observed OR i.parent_id IS NOT NULL))
         FROM affected a CROSS JOIN tracker_items i ON (i.repo,i.tracker,i.id)=(?1,?2,a.value)
         JOIN repository_plans r ON r.repo=i.repo AND r.selected=1
         JOIN tasks t ON t.external_issue_id=i.id AND t.repository_id=r.id
         LEFT JOIN tasks parent ON parent.external_issue_id=i.parent_id AND parent.repository_id=r.id
         LEFT JOIN tasks held ON held.id=t.parent_task_id
         LEFT JOIN work_links binding ON binding.repo_id=r.id AND binding.external_id=i.project_id
            AND binding.domain='tracker' AND binding.provider=i.tracker
            AND binding.external_kind='project' AND binding.unlinked_at IS NULL
         LEFT JOIN tasks area ON area.id=binding.work_id
         LEFT JOIN tracker_projects p ON (p.repo,p.tracker,p.id)=(i.repo,i.tracker,i.project_id)
         WHERE i.needs_refresh=0 AND NOT EXISTS(
            SELECT 1 FROM tracker_events e WHERE e.issue_id=i.id AND e.removed=1)"
    ))?;
    struct Placement {
        work: loopflow_model::durable::TaskId,
        held_parent: Option<String>,
        observed_parent: Option<Option<String>>,
        revision: Option<String>,
        project_parent: Option<String>,
        keep_parent: bool,
    }
    let placements = query
        .query_map(params![repo, tracker, item_ids], |row| {
            Ok(Placement {
                work: loopflow_model::durable::TaskId::from_raw(row.get::<_, String>(0)?),
                held_parent: row.get(1)?,
                observed_parent: row.get::<_, bool>(4)?.then(|| row.get(2)).transpose()?,
                revision: row.get(3)?,
                project_parent: row.get(5)?,
                keep_parent: row.get(6)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    drop(query);
    for placement in placements {
        let id = placement.work;
        if placement.project_parent.as_deref() == Some(id.as_str()) {
            tracker_actions::enqueue_change(tx, "tasks", id.as_str(), &Edit::TaskProject(None))?;
            continue;
        }
        let parent = if let Some(observed) = placement.observed_parent {
            let mut edits = [Edit::TaskParent(observed)];
            let retired = tracker_actions::reconcile_in(
                tx,
                &tracker_actions::ActionOwner::Task(id.clone()),
                placement.revision.as_deref(),
                &mut edits,
                None,
            )?;
            record_retirements(tx, &id, &retired, None)?;
            let [Edit::TaskParent(parent)] = edits else {
                unreachable!("parent reconciliation preserves the field")
            };
            parent.or(placement.project_parent)
        } else if placement.keep_parent {
            None
        } else {
            placement.project_parent
        };
        let Some(parent) = parent.filter(|parent| Some(parent) != placement.held_parent.as_ref())
        else {
            continue;
        };
        planning_write::tracker(
            tx,
            &crate::work::edit::WorkEdit::for_target(
                id.as_str(),
                &[Edit::TaskParent(Some(parent))],
            ),
        )?;
    }
    Ok(())
}

/// What acceptance resolved against local intent and the Task shows for it: an
/// adopted state is a Task event; a removal the tracker undid restores the Task.
fn record_retirements(
    tx: &Transaction<'_>,
    task: &loopflow_model::durable::TaskId,
    retired: &[TrackerAction],
    observed_state: Option<&Disposition>,
) -> StoreResult<()> {
    for action in retired {
        match action.kind {
            ActionKind::State => {
                if let Some(observed) = observed_state {
                    let remote = observed.planning_state.as_deref().unwrap_or("unknown");
                    let local = action.value["value"]["planning_state"]
                        .as_str()
                        .unwrap_or("unknown");
                    let tracker = action.tracker.display_name();
                    let id = &action.id;
                    sqlite::children::insert_task_event_in(
                        tx, task, &crate::work::task::TaskEventKind::Progress {
                            summary: format!("Adopted {tracker} state {remote}; local intention {local} remains in action {id}. Local Workflow unchanged."),
                        },
                    )?;
                }
            }
            ActionKind::Delete => {
                planning_write::tracker(
                    tx,
                    &crate::work::edit::WorkEdit::for_target(
                        task.as_str(),
                        &[Edit::TaskDeletedAt(None)],
                    ),
                )?;
            }
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::planning::{ProjectInventory, TrackerItem, TrackerProject};
    use rusqlite::{params, Connection};

    fn inventory() -> ProjectInventory {
        serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/dto/task_history_planning.json"
        )))
        .unwrap()
    }

    #[test]
    fn a_creation_in_an_unlinked_project_rebases_the_next_edit_on_accepted_prose() {
        use crate::planning_sync::TrackerKind::Linear;
        use crate::sqlite::tracker_actions::{ActionKind, ActionOwner, ActionPhase};
        use loopflow_model::durable::TaskId;
        use loopflow_model::plan::WorkValue;

        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("db")).unwrap();
        let repo = "/repo";
        let task = TaskId::new();
        store
            .create_task(&crate::work::task::NewTask {
                id: task.clone(),
                repository_id: crate::test_fixture::repository(&store, repo),
                project_id: None,
                parent_task_id: None,
                title: "Created here".into(),
                description: "- First\n".into(),
                due_date: None,
            })
            .unwrap();
        store.enqueue_tracker_creations(repo, Linear).unwrap();
        let owner = ActionOwner::Task(task.clone());
        let create = store.tracker_actions_for(&owner).unwrap().pop().unwrap();
        assert!(store.attempt_tracker_action(&create).unwrap());
        crate::test_fixture::edit(
            &store,
            task.as_str(),
            &[WorkValue::TaskDescription(Some("Next edit".into()))],
        )
        .unwrap();

        let mut issue = inventory().items.remove(0);
        issue.id = task.to_string();
        issue.project_id = Some(uuid::Uuid::new_v4().to_string());
        issue.description = "* First".into();
        super::accept_linear_issue_in(&store, repo, &issue, None, 1, Linear).unwrap();

        assert_eq!(
            store.tracker_action(&create.id).unwrap().unwrap().phase,
            ActionPhase::Confirmed
        );
        let actions = store.tracker_actions_for(&owner).unwrap();
        let edit = actions
            .iter()
            .find(|action| action.kind == ActionKind::Field)
            .unwrap();
        assert_eq!(edit.base.as_ref().unwrap()["value"]["value"], "* First");
        assert_eq!(store.task(&task).unwrap().unwrap().description, "Next edit");
    }

    #[test]
    fn tracker_only_replay_preserves_new_and_released_filing_ids() {
        use crate::planning_sync::TrackerKind::{Asana, Linear};
        use crate::sqlite::tracker_actions::{ActionOwner, ActionPhase};
        use crate::work::task::NewTask;
        use loopflow_model::durable::TaskId;
        use uuid::Uuid;

        for tracker in [Linear, Asana] {
            for task in [TaskId::new(), TaskId::from(Uuid::new_v4())] {
                let dir = tempfile::tempdir().unwrap();
                let sender = crate::test_fixture::open(&dir.path().join("sender")).unwrap();
                let receiver = crate::test_fixture::open(&dir.path().join("receiver")).unwrap();
                let repo = "/repo";
                sender
                    .create_task(&NewTask {
                        id: task.clone(),
                        repository_id: crate::test_fixture::repository(&sender, repo),
                        project_id: None,
                        parent_task_id: None,
                        title: "File from the first Machine".into(),
                        description: String::new(),
                        due_date: None,
                    })
                    .unwrap();
                crate::test_fixture::repository(&receiver, repo);
                sender.enqueue_tracker_creations(repo, tracker).unwrap();
                let action = sender
                    .tracker_actions_for(&ActionOwner::Task(task.clone()))
                    .unwrap()
                    .remove(0);
                assert!(sender.attempt_tracker_action(&action).unwrap());

                let mut item = inventory().items.remove(0);
                let raw = task.as_str().strip_prefix("task_").unwrap_or(task.as_str());
                item.id = Uuid::parse_str(raw).unwrap().to_string();
                item.project_id = None;
                for store in [&sender, &receiver] {
                    for at in [1, 2] {
                        super::accept_linear_issue_in(store, repo, &item, None, at, tracker)
                            .unwrap();
                    }
                    let tasks = store.list_tasks(None).unwrap();
                    assert_eq!(tasks.len(), 1, "{tracker:?}");
                    assert_eq!(tasks[0].id, task);
                    assert_eq!(tasks[0].tracker_id.as_ref().unwrap().as_str(), item.id);
                }
                assert_eq!(
                    sender.tracker_action(&action.id).unwrap().unwrap().phase,
                    ActionPhase::Confirmed
                );
            }
        }
    }

    #[test]
    fn linear_and_a_spoke_upload_admit_one_task() {
        use crate::planning_sync::TrackerKind::Linear;
        use crate::sqlite::tracker_actions::{ActionKind, ActionOwner, ActionPhase};
        use loopflow_model::durable::TaskId;
        use loopflow_model::plan::WorkValue;
        use loopflow_model::plan::{PlanApplyRequest, PlanRecordKind, PLAN_PROTOCOL_VERSION};

        let laptop_dir = tempfile::tempdir().unwrap();
        let hub_dir = tempfile::tempdir().unwrap();
        let laptop = crate::test_fixture::open(&laptop_dir.path().join("db")).unwrap();
        let hub = crate::test_fixture::open(&hub_dir.path().join("db")).unwrap();
        let repo = "/repo";
        let project = crate::test_fixture::project(&laptop, repo, "payments");
        crate::test_fixture::bind_repository(
            &hub,
            repo,
            &laptop.repository_id(repo).unwrap().unwrap(),
        );

        let mut inventory = inventory();
        inventory.project.id = uuid::Uuid::new_v4().to_string();
        inventory.items.truncate(1);
        let issue = &mut inventory.items[0];
        issue.id = uuid::Uuid::new_v4().to_string();
        issue.project_id = Some(inventory.project.id.clone());
        issue.revision = Some("2026-11-01T00:00:01Z".into());
        let task = TaskId::from_issue(&issue.id);
        super::accept_linear_project_in(&laptop, &project.wave_id, &inventory.project, 1, Linear)
            .unwrap();
        super::accept_linear_inventory_in(&laptop, project.wave_id.as_str(), &inventory, 1)
            .unwrap();

        let mut records = laptop
            .plan_records_since(
                repo,
                &laptop.plan_scope(repo).unwrap().unwrap(),
                0,
                usize::MAX,
            )
            .unwrap()
            .records;
        assert!(records
            .iter()
            .any(|record| record.kind == PlanRecordKind::Work && record.id == task.as_str()));
        let task_records = records
            .extract_if(.., |record| {
                record.id == task.as_str() || record.id == format!("link_{task}")
            })
            .collect();
        let mut request = PlanApplyRequest {
            protocol_version: PLAN_PROTOCOL_VERSION,
            scope: hub.plan_scope(repo).unwrap().unwrap(),
            sender_machine: laptop.saved_local_machine().unwrap().id,
            sender_seq: 1,
            records,
        };
        let receive = |request: &PlanApplyRequest| {
            let refused = hub
                .receive_plan_upload(repo, request, &Default::default(), Some(Linear))
                .unwrap();
            assert!(refused.is_empty(), "{refused:?}");
        };
        receive(&request);
        assert!(hub.task(&task).unwrap().is_none());

        // The hub learns the issue from Linear before the spoke's Task page arrives.
        super::accept_linear_inventory_in(&hub, project.wave_id.as_str(), &inventory, 2).unwrap();
        assert_eq!(hub.list_tasks(None).unwrap()[0].id, task);
        request.sender_seq = 2;
        request.records = task_records;
        receive(&request);
        crate::test_fixture::exchange(&laptop, repo, &hub, repo);

        for store in [&laptop, &hub] {
            let tasks = store.list_tasks(None).unwrap();
            assert_eq!(tasks.len(), 1);
            assert_eq!(tasks[0].id, task);
            let id = loopflow_model::id::WorkId::parse(task.as_str()).unwrap();
            let placement = store.work_by_id(&id).unwrap().unwrap();
            assert_eq!(
                placement
                    .parent_id
                    .as_ref()
                    .map(loopflow_model::id::WorkId::as_str),
                Some(project.wave_id.as_str())
            );
        }
        assert!(laptop
            .plan_carrier(repo)
            .unwrap()
            .unwrap()
            .not_taken
            .is_none());

        let update = |title: &str| {
            crate::test_fixture::edit(
                &laptop,
                task.as_str(),
                &[WorkValue::TaskTitle(Some(title.into()))],
            )
            .unwrap();
            assert!(laptop.unconfirmed_tracker_actions(repo).unwrap().is_empty());
            let held = laptop.plan_carrier(repo).unwrap().unwrap();
            let (page, _) = laptop
                .stage_plan_upload(
                    repo,
                    &laptop.plan_scope(repo).unwrap().unwrap(),
                    &held.peer,
                    None,
                    usize::MAX,
                )
                .unwrap()
                .unwrap();
            receive(&page);
            // Losing the receipt and retrying cannot queue another action.
            receive(&page);
            laptop
                .acknowledge_plan_upload(repo, &page.scope, &held.peer, page.sender_seq, &[])
                .unwrap();
        };
        // The manual pages claimed sequence 1 and 2 for this sender.
        {
            let conn = laptop.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO plan_outgoing(repository_id,hub_id,seq) VALUES(?1,'hub',2)
                 ON CONFLICT(repository_id) DO UPDATE SET seq=2,page=NULL",
                [request.scope.channel_id()],
            )
            .unwrap();
        }
        update("Spoke title");
        let actions = hub
            .tracker_actions_for(&ActionOwner::Task(task.clone()))
            .unwrap();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].kind, ActionKind::Field);
        assert_eq!(
            actions[0].value,
            serde_json::to_value(WorkValue::TaskTitle(Some("Spoke title".into()))).unwrap()
        );
        assert_eq!(hub.task(&task).unwrap().unwrap().title, "Spoke title");

        assert!(hub.attempt_tracker_action(&actions[0]).unwrap());
        let issue = &mut inventory.items[0];
        issue.name = "Linear title".into();
        issue.revision = Some("2026-11-01T00:00:02Z".into());
        super::accept_linear_inventory_in(&hub, project.wave_id.as_str(), &inventory, 3).unwrap();
        crate::test_fixture::exchange(&laptop, repo, &hub, repo);
        assert_eq!(laptop.task(&task).unwrap().unwrap().title, "Linear title");
        let notices = hub.repository_tracker_actions(repo).unwrap();
        assert_eq!(notices.len(), 1, "{notices:?}");
        assert_eq!(notices[0].id, actions[0].id);
        assert_eq!(notices[0].phase, ActionPhase::Retired);
    }

    #[test]
    fn reclaiming_a_removed_waves_project_keeps_completed_history_available() {
        use crate::planning_sync::TrackerKind::Linear;
        use loopflow_model::id::WaveId;

        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("db")).unwrap();
        let old = crate::test_fixture::project(&store, "/repo", "billing");
        let next = crate::test_fixture::project(&store, "/repo", "payments");
        let snapshot = inventory();
        let project = &snapshot.project;
        let mut done = snapshot.items[0].clone();
        done.completed = true;
        done.state = Some("completed".into());
        let arriving = &snapshot.items[1];
        let link = |wave| super::link_wave_project_in(&store, wave, project, 1, Linear);
        let observe = |issue| {
            super::accept_linear_issue_in(&store, "/repo", issue, Some(project), 2, Linear).unwrap()
        };

        link(&old.wave_id).unwrap();
        let error = link(&next.wave_id).unwrap_err();
        assert!(error.to_string().contains("already linked to billing"));
        observe(&done);
        let task = store.task_by_issue(&done.id).unwrap().unwrap().id;
        // Done here before its issue was sent: the reclaim leaves it nowhere to go.
        let unsent = loopflow_model::durable::TaskId::new();
        store
            .create_task(&crate::work::task::NewTask {
                parent_task_id: None,
                repository_id: crate::test_fixture::repository(&store, "/repo"),
                id: unsent.clone(),
                project_id: Some(old.id.clone()),
                title: "Unsent".into(),
                description: String::new(),
                due_date: None,
            })
            .unwrap();
        store.enqueue_tracker_creations("/repo", Linear).unwrap();

        store
            .retire_waves(std::slice::from_ref(&old.wave_id), "removed")
            .unwrap();
        assert!(store.project_by_tracker_id(&project.id).unwrap().is_none());
        observe(arriving);
        assert!(store.task_by_issue(&arriving.id).unwrap().is_none());
        assert!(
            super::accept_linear_project_order_in(&store, "/repo", &project.id, &[])
                .unwrap()
                .is_none()
        );

        link(&next.wave_id).unwrap();
        assert!(store
            .project(&old.id)
            .unwrap()
            .unwrap()
            .tracker_id
            .is_none());
        assert_eq!(store.task(&task).unwrap().unwrap().project_id, Some(old.id));
        assert!(store
            .unconfirmed_tracker_actions("/repo")
            .unwrap()
            .iter()
            .all(
                |action| action.owner != super::tracker_actions::ActionOwner::Task(unsent.clone())
            ));
        assert_eq!(
            store.task_tracker_state(&task).unwrap().state,
            crate::PlanningState::Available
        );
        observe(arriving);
        assert_eq!(
            store.task_by_issue(&arriving.id).unwrap().unwrap().wave_id,
            Some(next.wave_id.clone())
        );
        let conn = store.conn.lock().unwrap();
        let links = conn
            .prepare(
                "SELECT work_id,unlinked_at IS NOT NULL FROM work_links
                 WHERE external_id=?1 AND domain='tracker' AND external_kind='project'
                 ORDER BY unlinked_at IS NULL",
            )
            .unwrap()
            .query_map([&project.id], |row| {
                Ok((row.get::<_, WaveId>(0)?, row.get::<_, bool>(1)?))
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(links, [(old.wave_id, true), (next.wave_id, false)]);
    }

    #[test]
    fn binding_an_unbound_project_queues_the_order_its_tasks_took() {
        use super::tracker_actions::{ActionKind, ActionOwner};
        use crate::planning_sync::TrackerKind::Linear;

        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("db")).unwrap();
        let repository = crate::test_fixture::repository(&store, "/repo");
        let task_in = |project: &loopflow_model::durable::ProjectId| {
            let id = loopflow_model::durable::TaskId::new();
            store
                .create_task(&crate::work::task::NewTask {
                    parent_task_id: None,
                    repository_id: repository.clone(),
                    id: id.clone(),
                    project_id: Some(project.clone()),
                    title: "Local".into(),
                    description: String::new(),
                    due_date: None,
                })
                .unwrap();
            id
        };
        let orders = |project: &loopflow_model::durable::ProjectId| {
            store
                .tracker_actions_for(&ActionOwner::Project(store.project_work(project)))
                .unwrap()
                .into_iter()
                .filter(|action| action.kind == ActionKind::Order)
                .map(|action| action.value)
                .collect::<Vec<_>>()
        };
        let billing = crate::test_fixture::project(&store, "/repo", "billing");
        let first = task_in(&billing.id);
        let second = task_in(&billing.id);
        let revision = store.task(&second).unwrap().unwrap().revision;
        store
            .edit_task(
                &second,
                revision,
                &crate::work::task::TaskUpdate {
                    rank: Some(0),
                    ..Default::default()
                },
            )
            .unwrap();
        // Unbound: nothing carries the reorder yet.
        assert!(orders(&billing.id).is_empty());
        let observed = inventory().project;
        super::accept_linear_project_in(&store, &billing.wave_id, &observed, 1, Linear).unwrap();
        assert_eq!(
            orders(&billing.id),
            [serde_json::json!([second.as_str(), first.as_str()])]
        );
        // A later observation of the bound Project queues no second order.
        super::accept_linear_project_in(&store, &billing.wave_id, &observed, 2, Linear).unwrap();
        assert_eq!(orders(&billing.id).len(), 1);

        let solo = crate::test_fixture::project(&store, "/repo", "solo");
        task_in(&solo.id);
        let other = TrackerProject {
            id: "solo".into(),
            ..observed
        };
        super::accept_linear_project_in(&store, &solo.wave_id, &other, 1, Linear).unwrap();
        assert!(orders(&solo.id).is_empty());
    }

    #[test]
    fn project_board_and_order_follow_the_work_tree() {
        use crate::planning_sync::TrackerKind::Linear;
        use crate::sqlite::tracker_actions::{ActionKind, ActionOwner};
        use crate::work::{task::NewTask, wave::Wave};
        use loopflow_model::{durable::TaskId, id::WaveId};

        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("db")).unwrap();
        let repo = "/repo";
        let root = crate::test_fixture::repository(&store, repo);
        let platform = crate::test_fixture::project(&store, repo, "platform");
        let area = |name: &str| {
            let wave = Wave::new(WaveId::new(), name.into(), repo.into())
                .with_parent(platform.wave_id.clone());
            crate::test_fixture::wave(&store, &wave);
            store.wave_project(wave.id()).unwrap()
        };
        let runtime = area("runtime");
        let release = area("release");
        let remote = inventory().project;
        super::accept_linear_project_in(&store, &platform.wave_id, &remote, 1, Linear).unwrap();
        let separate = TrackerProject {
            id: "releases".into(),
            slug: "releases".into(),
            name: "Releases".into(),
            ..remote.clone()
        };
        let release_wave = store.project(&release).unwrap().unwrap().wave_id;
        super::accept_linear_project_in(&store, &release_wave, &separate, 1, Linear).unwrap();
        let file = |name: &str, project, parent_task_id| {
            store
                .create_task(&NewTask {
                    id: TaskId::new(),
                    repository_id: root.clone(),
                    project_id: Some(project),
                    parent_task_id,
                    due_date: None,
                    title: name.into(),
                    description: String::new(),
                })
                .unwrap()
        };
        let parent = file("Runtime", runtime, None);
        let child = file("Follow-up", release.clone(), Some(parent.id.clone()));
        let separate = file("Release", release, None);
        let listed = store
            .work_list(
                repo,
                &super::super::work_tree::WorkListQuery {
                    project: Some(&remote.id),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(
            listed
                .into_iter()
                .filter(|row| row.work.short_name.is_none())
                .map(|row| TaskId::from_raw(row.work.id.as_str()))
                .collect::<std::collections::HashSet<_>>(),
            [parent.id.clone(), child.id.clone()].into_iter().collect()
        );
        assert_eq!((parent.rank, child.rank, separate.rank), (0, 1, 0));
        store
            .edit_task(
                &child.id,
                child.revision,
                &crate::work::task::TaskUpdate {
                    rank: Some(0),
                    ..Default::default()
                },
            )
            .unwrap();
        let orders = store
            .tracker_actions_for(&ActionOwner::Project(store.project_work(&platform.id)))
            .unwrap();
        assert_eq!(orders.len(), 1);
        assert_eq!(orders[0].kind, ActionKind::Order);
        assert_eq!(
            orders[0].value,
            serde_json::json!([child.id.as_str(), parent.id.as_str()])
        );

        store.enqueue_tracker_creations(repo, Linear).unwrap();
        assert_eq!(
            store.issue_project(&child.id, Linear).unwrap().as_deref(),
            Some(remote.id.as_str())
        );

        let create = store
            .tracker_actions_for(&ActionOwner::Task(parent.id.clone()))
            .unwrap()
            .into_iter()
            .find(|action| action.kind == ActionKind::Create)
            .unwrap();
        assert!(store.attempt_tracker_action(&create).unwrap());
        let mut issue = inventory().items.remove(0);
        issue.id = parent.id.to_string();
        issue.project_id = Some(remote.id.clone());
        super::accept_linear_issue_in(&store, repo, &issue, Some(&remote), 2, Linear).unwrap();
        assert_eq!(
            store.task(&parent.id).unwrap().unwrap().wave_id,
            parent.wave_id
        );
    }

    #[test]
    fn membership_stops_below_nested_project_owners_and_repairs_self_placement() {
        use crate::planning_sync::TrackerKind::{Asana, Linear};
        use crate::sqlite::tracker_actions::{ActionOwner, ActionPhase};
        use loopflow_model::{
            durable::TaskId,
            id::WorkId,
            plan::{PlanField, WorkValue},
        };

        for tracker in [Linear, Asana] {
            let dir = tempfile::tempdir().unwrap();
            let store = crate::test_fixture::open(&dir.path().join("db")).unwrap();
            let repo = "/repo";
            let root = crate::test_fixture::repository(&store, repo);
            let observe = |id: &WorkId, project: Option<&str>, at| {
                let mut issue = inventory().items.remove(0);
                issue.id = id.to_string();
                issue.identifier = (tracker == Linear).then(|| format!("FIX-{id}"));
                issue.state = Some("unstarted".into());
                issue.project_id = project.map(str::to_owned);
                super::accept_linear_issue_in(&store, repo, &issue, None, at, tracker).unwrap();
            };
            let file = |parent: &WorkId| {
                let id = WorkId::parse(TaskId::new().as_str()).unwrap();
                observe(&id, None, 1);
                store
                    .save_work(
                        &id,
                        &[PlanField::Parent(Some(parent.clone()))],
                        Some(tracker),
                    )
                    .unwrap();
                id
            };
            let root = WorkId::parse(root.as_str()).unwrap();
            let outer = file(&root);
            let keys = store
                .conn
                .lock()
                .unwrap()
                .query_row(
                    "SELECT t.issue_identifier, i.identifier, l.external_identifier
                 FROM tasks t JOIN work_links l ON l.work_id=t.id
                 JOIN tracker_items i ON i.id=l.external_id AND i.tracker=l.provider
                 WHERE t.id=?1",
                    [&outer],
                    |row| Ok([row.get::<_, Option<String>>(0)?, row.get(1)?, row.get(2)?]),
                )
                .unwrap();
            let key = (tracker == Linear).then(|| format!("FIX-{outer}"));
            assert_eq!(keys.each_ref().map(Option::as_deref), [key.as_deref(); 3]);
            let sibling = file(&root);
            store
                .update_work(
                    &outer,
                    &[PlanField::ShortName(Some("outer".into()))],
                    Some(tracker),
                    Some(1),
                )
                .unwrap();
            let inner = file(&outer);
            let child = file(&inner);
            let link = |work, external: &str| {
                let mut remote = inventory().project;
                remote.id = external.into();
                super::link_work_project(&store, work, &remote, 2, tracker, true).unwrap();
            };
            link(&inner, "inside");
            link(&outer, "outside");
            store
                .save_work(&outer, &[PlanField::ShortName(None)], Some(tracker))
                .unwrap();
            assert!(store
                .tracker_actions_for(&ActionOwner::Project(outer.clone()))
                .unwrap()
                .iter()
                .all(|action| action.subject.as_deref() != Some("project_name")));
            let queued = |id: &WorkId| {
                store
                    .tracker_actions_for(&ActionOwner::Task(TaskId::from_raw(id.as_str())))
                    .unwrap()
                    .into_iter()
                    .filter(|a| {
                        a.subject.as_deref() == Some("task_project")
                            && a.phase == ActionPhase::Queued
                    })
                    .collect::<Vec<_>>()
            };
            let moves = |id: &WorkId| {
                queued(id)
                    .into_iter()
                    .map(|a| {
                        let mut value: WorkValue = serde_json::from_value(a.value).unwrap();
                        value.canonicalize().unwrap();
                        let WorkValue::TaskProject(Some(work)) = value else {
                            panic!("missing destination")
                        };
                        store
                            .work_project(&WorkId::parse(&work).unwrap(), tracker)
                            .unwrap()
                            .unwrap()
                    })
                    .collect::<Vec<_>>()
            };
            assert!(moves(&outer).is_empty());
            assert_eq!(moves(&inner), ["outside"]);
            assert_eq!(moves(&child), ["inside"]);
            assert!(store.attempt_tracker_action(&queued(&inner)[0]).unwrap());
            observe(&inner, Some("outside"), 3);
            assert!(moves(&inner).is_empty());
            observe(&inner, Some("inside"), 4);
            assert_eq!(
                store.work_by_id(&inner).unwrap().unwrap().parent_id,
                Some(outer.clone())
            );
            assert_eq!(moves(&inner), ["outside"]);
            store
                .save_work(
                    &sibling,
                    &[PlanField::Parent(Some(outer.clone()))],
                    Some(tracker),
                )
                .unwrap();
            assert_eq!(moves(&sibling), ["outside"]);
        }
    }

    #[test]
    fn tracker_deltas_place_issues_by_work_link_and_parent() {
        use crate::planning_sync::TrackerKind::{Asana, Linear};
        use crate::test_fixture;
        use crate::work::{task::NewTask, wave::Wave};
        use loopflow_model::{durable::TaskId, id::WaveId};

        for tracker in [Linear, Asana] {
            let dir = tempfile::tempdir().unwrap();
            let store = test_fixture::open(&dir.path().join("db")).unwrap();
            let repo = "/repo";
            let root = test_fixture::repository(&store, repo);
            let platform = test_fixture::project(&store, repo, "platform");
            let release = test_fixture::project(&store, repo, "release");
            let nested = Wave::new(WaveId::new(), "sync".into(), repo.into())
                .with_parent(platform.wave_id.clone());
            test_fixture::wave(&store, &nested);
            let platform_remote = inventory().project;
            let release_remote = TrackerProject {
                id: "releases".into(),
                ..platform_remote.clone()
            };
            for (local, remote) in [(&platform, &platform_remote), (&release, &release_remote)] {
                super::accept_linear_project_in(&store, &local.wave_id, remote, 1, tracker)
                    .unwrap();
            }
            // A different compatibility value cannot hide the Work link from delta ingestion.
            store
                .conn
                .lock()
                .unwrap()
                .execute("UPDATE projects SET external_project_id=NULL", [])
                .unwrap();

            let task = store
                .create_task(&NewTask {
                    id: TaskId::new(),
                    repository_id: root,
                    project_id: Some(store.wave_project(nested.id()).unwrap()),
                    parent_task_id: None,
                    title: "Sync transport".into(),
                    description: String::new(),
                    due_date: None,
                })
                .unwrap();
            assert_eq!(
                store.issue_project(&task.id, tracker).unwrap().as_deref(),
                Some(platform_remote.id.as_str())
            );
            store.enqueue_tracker_creations(repo, tracker).unwrap();
            let creation = store
                .tracker_actions_for(&super::tracker_actions::ActionOwner::Task(task.id.clone()))
                .unwrap()
                .remove(0);
            assert!(store.attempt_tracker_action(&creation).unwrap());
            let mut issue = inventory().items.remove(0);
            issue.id = task.id.to_string();
            issue.project_id = Some(platform_remote.id.clone());
            issue.parent_observed = true;
            let observe = |issue: &TrackerItem, at| {
                super::accept_linear_issue_in(&store, repo, issue, None, at, tracker).unwrap()
            };
            observe(&issue, 2);
            let saved = || store.task(&task.id).unwrap().unwrap();
            assert_eq!(saved().wave_id.as_ref(), Some(nested.id()), "{tracker:?}");

            issue.project_id = Some(release_remote.id.clone());
            issue.parent_id = Some("parent".into());
            observe(&issue, 3);
            assert_eq!(
                saved().wave_id.as_ref(),
                Some(&release.wave_id),
                "{tracker:?}"
            );
            let parent = TrackerItem {
                id: "parent".into(),
                identifier: Some("FIX-parent".into()),
                project_id: Some(platform_remote.id.clone()),
                parent_id: None,
                ..issue.clone()
            };
            observe(&parent, 4);
            assert_eq!(saved().parent_task_id, Some(TaskId::from_issue(&parent.id)));
            assert_eq!(saved().wave_id.as_ref(), Some(&platform.wave_id));

            issue.parent_id = None;
            observe(&issue, 5);
            assert_eq!(saved().parent_task_id, None);
            assert_eq!(saved().wave_id.as_ref(), Some(&release.wave_id));
            issue.project_id = None;
            observe(&issue, 6);
            assert_eq!(saved().wave_id, None);
            assert!(saved().tracker_id.is_some());
        }
    }

    #[test]
    fn an_imported_brief_survives_linked_project_readback() {
        use crate::planning_sync::TrackerKind::Linear;
        use crate::sqlite::work_records::LegacyWaveImport;

        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("db")).unwrap();
        let repo = "/repo";
        let platform = crate::test_fixture::project(&store, repo, "platform");
        let mut snapshot = inventory();
        snapshot.project.description = Some("Previous tracker description".into());
        super::accept_linear_project_in(&store, &platform.wave_id, &snapshot.project, 1, Linear)
            .unwrap();
        let brief = "Keep provider state opaque";
        let inputs = store
            .wave_bootstrap_inputs(repo, std::slice::from_ref(&platform.wave_id))
            .unwrap();
        assert!(store
            .commit_wave_bootstrap(
                repo,
                &inputs,
                None,
                &[],
                &[LegacyWaveImport {
                    path: "platform".into(),
                    id: platform.wave_id.clone(),
                    description: Some(brief.into()),
                    settings: Default::default(),
                    initiative: None,
                }],
                None,
            )
            .unwrap());
        super::accept_linear_inventory_in(&store, platform.wave_id.as_str(), &snapshot, 2).unwrap();
        let brief_in_store = || {
            store
                .conn
                .lock()
                .unwrap()
                .query_row(
                    "SELECT issue_description FROM tasks WHERE id=?1",
                    [&platform.wave_id],
                    |row| row.get::<_, String>(0),
                )
                .unwrap()
        };
        assert_eq!(brief_in_store(), brief);
        assert!(store
            .tracker_actions_for(&super::tracker_actions::ActionOwner::Project(
                store.project_work(&platform.id)
            ))
            .unwrap()
            .is_empty());
        // Deliberately publishing a description returns it to ordinary two-way sync.
        let shared = "Publish the brief in Linear";
        store
            .edit_project_fields(
                &platform.id,
                &[super::Edit::ProjectDescription(Some(shared.into()))],
            )
            .unwrap();
        let edits = store
            .tracker_actions_for(&super::tracker_actions::ActionOwner::Project(
                store.project_work(&platform.id),
            ))
            .unwrap();
        let edit = edits
            .iter()
            .find(|edit| edit.kind == super::ActionKind::Field)
            .unwrap();
        assert_eq!(edit.value["value"], shared);
        assert!(store.attempt_tracker_action(edit).unwrap());
        snapshot.project.description = Some(shared.into());
        super::accept_project_readback(&store, repo, &snapshot.project, 3, Linear).unwrap();
        assert_eq!(brief_in_store(), shared);
        assert_eq!(
            store.tracker_action(&edit.id).unwrap().unwrap().phase,
            crate::sqlite::tracker_actions::ActionPhase::Confirmed
        );
        snapshot.project.description = Some("Later tracker edit".into());
        super::accept_project_readback(&store, repo, &snapshot.project, 4, Linear).unwrap();
        assert_eq!(brief_in_store(), "Later tracker edit");
    }

    #[test]
    fn a_work_project_keeps_a_newer_order_when_the_previous_send_arrives() {
        use crate::planning_sync::TrackerKind::Linear;
        use crate::sqlite::tracker_actions::{ActionOwner, ActionPhase};
        use loopflow_model::{durable::TaskId, id::WorkId, plan::PlanField};
        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("db")).unwrap();
        let repo = "/repo";
        let root = crate::test_fixture::repository(&store, repo);
        let id = WorkId::new();
        store
            .save_work(
                &id,
                &[
                    PlanField::Parent(Some(root.as_str().parse().unwrap())),
                    PlanField::ShortName(Some("board".into())),
                ],
                None,
            )
            .unwrap();
        let mut board = inventory();
        super::link_work_project(&store, &id, &board.project, 1, Linear, true).unwrap();
        let [first, second] = [TaskId::new(), TaskId::new()];
        board.items = [&first, &second]
            .into_iter()
            .enumerate()
            .map(|(rank, task)| {
                let mut item = inventory().items.remove(0);
                item.id = task.to_string();
                item.identifier = Some(format!("FIX-{rank}"));
                item.project_id = Some(board.project.id.clone());
                item.rank = rank as u32;
                item.state = Some("unstarted".into());
                item
            })
            .collect();
        let read = |board: &ProjectInventory, at| {
            super::accept_linear_inventory_in(&store, id.as_str(), board, at).unwrap()
        };
        read(&board, 2);
        let owner = ActionOwner::Project(id.clone());
        let move_first = |rank| {
            store
                .update_work(
                    &first.as_str().parse().unwrap(),
                    &[],
                    Some(Linear),
                    Some(rank),
                )
                .unwrap();
            store.tracker_actions_for(&owner).unwrap().pop().unwrap()
        };
        let sent = move_first(1);
        assert!(store.attempt_tracker_action(&sent).unwrap());
        let queued = move_first(0);
        board.items.reverse();
        board.items[0].rank = 0;
        board.items[1].rank = 1;
        read(&board, 3);
        assert_eq!(
            store.tracker_action(&sent.id).unwrap().unwrap().phase,
            ActionPhase::Confirmed
        );
        let queued = store.tracker_action(&queued.id).unwrap().unwrap();
        assert_eq!(queued.phase, ActionPhase::Queued);
        assert_eq!(queued.base.as_ref().unwrap()["value"], sent.value);
        assert!(store.attempt_tracker_action(&queued).unwrap());
        read(&board, 4);
        assert_eq!(
            store.tracker_action(&queued.id).unwrap().unwrap().phase,
            ActionPhase::Sent
        );
        assert_eq!(store.task(&first).unwrap().unwrap().rank, 0);
        assert_eq!(store.task(&second).unwrap().unwrap().rank, 1);
    }

    #[test]
    fn work_project_rebases_a_newer_edit_after_a_lost_reply_and_syncs_the_spoke() {
        use crate::planning_sync::TrackerKind::Linear;
        use crate::sqlite::tracker_actions::{ActionOwner, ActionPhase};
        use crate::test_fixture::{bind_repository, exchange, open, repository};
        use loopflow_model::{durable::TaskId, id::WorkId, plan::PlanField};

        let dir = tempfile::tempdir().unwrap();
        let hub = open(&dir.path().join("hub")).unwrap();
        let spoke = open(&dir.path().join("spoke")).unwrap();
        let repo = "/repo";
        let root = repository(&hub, repo);
        bind_repository(&spoke, repo, &root);
        let id = WorkId::new();
        hub.save_work(
            &id,
            &[
                PlanField::Parent(Some(root.as_str().parse().unwrap())),
                PlanField::ShortName(Some("release".into())),
                PlanField::Title(Some("First".into())),
            ],
            None,
        )
        .unwrap();
        let mut project = inventory().project;
        project.summary = "First".into();
        super::link_work_project(&hub, &id, &project, 1, Linear, true).unwrap();
        exchange(&spoke, repo, &hub, repo);
        let edit =
            |title: &str| {
                hub.save_work(&id, &[PlanField::Title(Some(title.into()))], Some(Linear))
                    .unwrap();
                let actions = hub
                    .task_tracker_actions(&TaskId::from_raw(id.as_str()))
                    .unwrap();
                assert!(actions.actions.iter().any(|a| a.owner_id == id.as_str()
                    && a.subject.as_deref() == Some("project_summary")));
                hub.tracker_actions_for(&ActionOwner::Project(id.clone()))
                    .unwrap()
                    .pop()
                    .unwrap()
            };
        let first = edit("Second");
        assert_eq!(first.project_destination(), Some(project.id.as_str()));
        assert!(hub.attempt_tracker_action(&first).unwrap());
        let next = edit("Third");
        project.summary = "Second".into();
        super::accept_project_readback(&hub, repo, &project, 2, Linear).unwrap();
        assert_eq!(
            hub.tracker_action(&first.id).unwrap().unwrap().phase,
            ActionPhase::Confirmed
        );
        let next = hub.tracker_action(&next.id).unwrap().unwrap();
        assert_eq!(next.phase, ActionPhase::Queued);
        assert_eq!(next.base.as_ref().unwrap()["value"]["value"], "Second");
        assert!(hub.attempt_tracker_action(&next).unwrap());
        project.summary = "Third".into();
        super::accept_project_readback(&hub, repo, &project, 3, Linear).unwrap();
        assert_eq!(
            hub.tracker_action(&next.id).unwrap().unwrap().phase,
            ActionPhase::Confirmed
        );
        exchange(&spoke, repo, &hub, repo);
        for store in [&hub, &spoke] {
            assert_eq!(store.work_by_id(&id).unwrap().unwrap().title, "Third");
            assert!(store.unconfirmed_tracker_actions(repo).unwrap().is_empty());
        }
    }

    #[test]
    fn project_readback_can_address_work_with_no_released_project() {
        use crate::planning_sync::TrackerKind::Linear;

        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("db")).unwrap();
        let repo = "/repo";
        let root = crate::test_fixture::repository(&store, repo);
        let mut project = inventory().project;
        project.description = Some("Repository plan".into());
        {
            let conn = store.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO work_links(id,repo_id,work_id,domain,provider,external_kind,external_id,
                    config_json,created_at,updated_at)
                 VALUES('link_root',?1,?1,'tracker','linear','project',?2,'{\"keep\":true}',1,1)",
                params![root.as_str(), project.id],
            )
            .unwrap();
        }
        super::accept_project_readback(&store, repo, &project, 2, Linear).unwrap();
        let conn = store.conn.lock().unwrap();
        let (description, name, keep): (String, String, bool) = conn
            .query_row(
                "SELECT t.issue_description,json_extract(l.config_json,'$.name'),
                        json_extract(l.config_json,'$.keep')
                 FROM tasks t JOIN work_links l ON l.work_id=t.id
                 WHERE t.id=?1 AND l.id='link_root'",
                [root.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(description, "Repository plan");
        assert_eq!(name, project.name);
        assert!(keep);
        assert!(conn
            .query_row("SELECT NOT EXISTS(SELECT 1 FROM projects)", [], |row| row
                .get::<_, bool>(
                0
            ))
            .unwrap());
    }

    #[test]
    fn a_replacement_link_does_not_answer_a_sent_project_edit() {
        use crate::planning_sync::TrackerKind::Linear;
        use crate::sqlite::planning_write::WriteOrigin;
        use crate::sqlite::tracker_actions::{ActionOwner, ActionPhase};
        use loopflow_model::plan::{LinkBinding, PlanField, WorkValue};

        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("db")).unwrap();
        let local = crate::test_fixture::project(&store, "/repo", "billing");
        let original = inventory().project;
        super::accept_linear_project_in(&store, &local.wave_id, &original, 1, Linear).unwrap();
        store
            .edit_project_fields(&local.id, &[WorkValue::ProjectName(Some("Renamed".into()))])
            .unwrap();
        let edit = store
            .tracker_actions_for(&ActionOwner::Project(store.project_work(&local.id)))
            .unwrap()
            .pop()
            .unwrap();
        assert!(store.attempt_tracker_action(&edit).unwrap());

        let replacement = TrackerProject {
            id: "replacement".into(),
            name: "Renamed".into(),
            ..original.clone()
        };
        crate::sqlite::work_records::apply_link(
            &store.conn.lock().unwrap(),
            "/repo",
            &format!("link_{}", uuid::Uuid::new_v4()),
            &[
                PlanField::LinkOwner(local.wave_id.as_str().parse().unwrap()),
                PlanField::Binding(LinkBinding {
                    domain: "tracker".into(),
                    provider: "linear".into(),
                    external_kind: "project".into(),
                    external_id: replacement.id.clone(),
                }),
            ],
            WriteOrigin::Hub,
        )
        .unwrap();
        super::accept_linear_project_in(&store, &local.wave_id, &replacement, 2, Linear).unwrap();
        let pending = store.tracker_action(&edit.id).unwrap().unwrap();
        assert_eq!(pending.phase, ActionPhase::Sent);
        assert_eq!(pending.project_destination(), Some(original.id.as_str()));
        assert_eq!(
            store
                .work_project(&store.project_work(&local.id), Linear)
                .unwrap(),
            Some(replacement.id)
        );
    }

    #[test]
    fn a_second_project_a_released_writer_adds_never_becomes_the_waves() {
        use crate::planning_sync::TrackerKind::Linear;

        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("db")).unwrap();
        let own = crate::test_fixture::project(&store, "/repo", "billing");
        // A released build makes a Project per chapter; this one is older.
        let chapter = loopflow_model::durable::ProjectId::new();
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO projects(id,wave_id,created_at,updated_at,description,project_name,project_slug)
                 VALUES(?1,?2,0,0,'','billing — Chapter 2','billing-2')",
                params![chapter.as_str(), own.wave_id],
            )
            .unwrap();

        let wave_project = || store.project_of_wave(&own.wave_id).unwrap().unwrap().id;
        assert_eq!(wave_project(), own.id);
        assert_eq!(store.wave_project(&own.wave_id).unwrap(), own.id);
        let task = loopflow_model::durable::TaskId::new();
        let repository = crate::test_fixture::repository(&store, "/repo");
        {
            let mut conn = store.conn.lock().unwrap();
            let tx = conn.transaction().unwrap();
            crate::sqlite::children::create_task_in(
                &tx,
                &crate::work::task::NewTask {
                    parent_task_id: None,
                    repository_id: repository,
                    id: task.clone(),
                    project_id: None,
                    title: "Local".into(),
                    description: String::new(),
                    due_date: None,
                },
                Some(&own.wave_id),
            )
            .unwrap();
            tx.commit().unwrap();
        }
        assert_eq!(
            store.task(&task).unwrap().unwrap().project_id,
            Some(own.id.clone())
        );

        let snapshot = inventory();
        super::link_wave_project_in(&store, &own.wave_id, &snapshot.project, 1, Linear).unwrap();
        assert_eq!(
            store
                .project_by_tracker_id(&snapshot.project.id)
                .unwrap()
                .unwrap()
                .id,
            own.id
        );
        let issue = &snapshot.items[0];
        super::accept_linear_issue_in(&store, "/repo", issue, Some(&snapshot.project), 2, Linear)
            .unwrap();
        assert_eq!(
            store.task_by_issue(&issue.id).unwrap().unwrap().project_id,
            Some(own.id.clone())
        );
        assert!(store
            .project(&chapter)
            .unwrap()
            .unwrap()
            .tracker_id
            .is_none());
    }

    #[test]
    fn relinking_waits_for_a_sent_edit_to_retire() {
        use super::tracker_actions::{ActionOwner, ActionPhase, Resolution};
        use crate::planning_sync::TrackerKind::Linear;
        use loopflow_model::plan::WorkValue;

        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("db")).unwrap();
        let local = crate::test_fixture::project(&store, "/repo", "billing");
        let first = inventory().project;
        let second = TrackerProject {
            id: "second".into(),
            name: "Second".into(),
            ..first.clone()
        };
        let link = |project: &TrackerProject| {
            super::link_wave_project_in(&store, &local.wave_id, project, 1, Linear)
        };
        link(&first).unwrap();
        store
            .edit_project_fields(&local.id, &[WorkValue::ProjectName(Some("Renamed".into()))])
            .unwrap();
        let edit = store
            .tracker_actions_for(&ActionOwner::Project(store.project_work(&local.id)))
            .unwrap()
            .into_iter()
            .find(|a| a.subject.as_deref() == Some("project_name"))
            .unwrap();
        link(&first).unwrap();
        assert!(store.attempt_tracker_action(&edit).unwrap());
        assert!(link(&second).is_err());
        assert_eq!(
            store.project_by_tracker_id(&first.id).unwrap().unwrap().id,
            local.id
        );
        store
            .resolve_tracker_action(
                &edit.id,
                &Resolution::Retire {
                    reason: "the tracker kept a different value".into(),
                },
            )
            .unwrap();
        link(&second).unwrap();
        assert_eq!(
            store.tracker_action(&edit.id).unwrap().unwrap().phase,
            ActionPhase::Retired
        );
        assert_eq!(store.project(&local.id).unwrap().unwrap().name, second.name);
    }

    #[test]
    fn project_reads_at_one_revision_keep_the_later_one() {
        // "Customer requests" stands for both a projected prefixed name and a
        // verbatim plain tracker name; Linear may re-render either at the same
        // `updatedAt`.
        for historical_name in ["Customer requests", "Product — Customer requests"] {
            let conn = Connection::open_in_memory().unwrap();
            crate::migration_runner::apply_before_migration(
                &crate::test_fixture::observers(),
                &crate::test_fixture::build(),
                &conn,
                "planning_peers",
            );
            let mut project = inventory().project;
            project.revision = Some("2026-10-05T12:00:00Z".into());
            project.name = historical_name.into();
            project.slug = crate::planning::project_slug(historical_name);
            conn.execute(
                "INSERT INTO pm_projects(repo,provider,id,observed_at,body)
                VALUES('/repo','linear',?1,10,?2)",
                params![project.id, serde_json::to_string(&project).unwrap()],
            )
            .unwrap();
            crate::migration_runner::upgrade_from_migration(
                &crate::test_fixture::observers(),
                &crate::test_fixture::build(),
                &conn,
                "planning_peers",
            );
            let stored = |conn: &Connection| -> (String, String, Option<String>) {
                conn.query_row(
                    "SELECT name,summary,description FROM tracker_projects",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .unwrap()
            };
            let original = stored(&conn);

            project.name = "Product — Customer requests".into();
            project.slug = crate::planning::project_slug(&project.name);
            project.summary.push_str(" re-rendered");
            super::put_project(&conn, "/repo", 9, &project, "linear").unwrap();
            assert_eq!(stored(&conn), original, "an earlier read is ignored");

            project.description = None;
            super::put_project(&conn, "/repo", 11, &project, "linear").unwrap();
            assert_eq!(
                stored(&conn),
                (
                    project.name.clone(),
                    project.summary.clone(),
                    original.2.clone()
                ),
                "a later read wins; a read without a description keeps the stored one"
            );

            project.name = "Another name".into();
            super::put_project(&conn, "/repo", 12, &project, "linear").unwrap();
            assert_eq!(stored(&conn).0, "Another name");

            project.revision = None;
            project.name = "Unrevisioned".into();
            super::put_project(&conn, "/repo", 13, &project, "linear").unwrap();
            assert_eq!(
                stored(&conn).0,
                "Another name",
                "a revisioned read outranks one without"
            );
        }
    }

    #[test]
    fn a_trackers_parent_becomes_the_tasks_and_never_makes_a_task_its_own_ancestor() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("db")).unwrap();
        crate::test_fixture::repository(&store, "/repo");
        let observe = |at: i64, id: &str, parent: Option<&str>| {
            let item = TrackerItem {
                revision: None,
                id: id.into(),
                identifier: Some(format!("FIX-{id}")),
                branch_name: None,
                url: None,
                name: id.into(),
                description: String::new(),
                rank: 0,
                completed: false,
                completed_at: None,
                due_date: None,
                state: Some("unstarted".into()),
                project_id: None,
                team_id: Some("team".into()),
                assignee: None,
                parent_id: parent.map(Into::into),
                parent_observed: true,
            };
            super::accept_linear_issue_in(
                &store,
                "/repo",
                &item,
                None,
                at,
                crate::planning_sync::TrackerKind::Linear,
            )
            .unwrap();
        };
        let parent_of = |id: &str| {
            let task = store.task_by_issue(&format!("FIX-{id}")).unwrap().unwrap();
            task.parent_task_id
                .map(|parent| store.task(&parent).unwrap().unwrap().title)
        };
        observe(1, "b", Some("a"));
        assert_eq!(parent_of("b"), None);
        observe(2, "a", None);
        observe(3, "c", Some("b"));
        assert_eq!(parent_of("b").as_deref(), Some("a"));
        assert_eq!(parent_of("c").as_deref(), Some("b"));

        // A sub-issue of its own grandchild: the Task keeps the parent it has.
        observe(4, "a", Some("c"));
        assert_eq!(parent_of("a"), None);
        assert_eq!(parent_of("c").as_deref(), Some("b"));

        // Moved and detached in the tracker, so moved and detached here.
        observe(5, "c", Some("a"));
        assert_eq!(parent_of("c").as_deref(), Some("a"));
        observe(6, "b", None);
        assert_eq!(parent_of("b"), None);

        // A local save that would close the loop is refused outright.
        let (a, c) = (
            store.task_by_issue("FIX-a").unwrap().unwrap().id,
            store.task_by_issue("FIX-c").unwrap().unwrap().id,
        );
        let mut conn = store.conn.lock().unwrap();
        let tx = conn.transaction().unwrap();
        let refused = crate::sqlite::planning_write::local(
            &tx,
            &crate::work::edit::WorkEdit::for_target(
                a.as_str(),
                &[loopflow_model::plan::WorkValue::TaskParent(Some(
                    c.to_string(),
                ))],
            ),
        );
        assert!(
            matches!(&refused, Err(crate::StoreError::InvalidData(why)) if why.contains("own ancestor")),
            "{refused:?}"
        );
    }

    #[test]
    fn confirming_refresh_uses_released_claim_instead_of_membership_index() {
        let conn = Connection::open_in_memory().unwrap();
        crate::migration_runner::apply_before_migration(
            &crate::test_fixture::observers(),
            &crate::test_fixture::build(),
            &conn,
            "planning_peers",
        );
        let snapshot = inventory();
        let item = &snapshot.items[0];
        conn.execute(
            "INSERT INTO pm_items(repo,provider,id,identifier,project_id,observed_at,body)
             VALUES('/repo','linear',?1,?2,'contradictory-index',17,?3)",
            params![
                item.id,
                item.identifier,
                serde_json::to_string(item).unwrap()
            ],
        )
        .unwrap();
        crate::migration_runner::upgrade_from_migration(
            &crate::test_fixture::observers(),
            &crate::test_fixture::build(),
            &conn,
            "planning_peers",
        );
        assert!(!super::put_item(&conn, "/repo", 16, item, "linear").unwrap());
        let read = || {
            conn.query_row(
                "SELECT project_id,claimed_project_id,observed_at FROM tracker_items",
                [],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, i64>(2)?,
                    ))
                },
            )
            .unwrap()
        };
        assert_eq!(
            read(),
            (
                Some("contradictory-index".into()),
                item.project_id.clone(),
                17
            )
        );
        assert!(super::put_item(&conn, "/repo", 18, item, "linear").unwrap());
        assert_eq!(
            read(),
            (item.project_id.clone(), item.project_id.clone(), 18)
        );
        assert_eq!(
            conn.query_row(
                "SELECT count(*) FROM tasks WHERE repository_id IS NOT NULL",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
    }

    #[test]
    fn task_history_enriches_absent_completion_dates_and_follows_later_reads() {
        let conn = Connection::open_in_memory().unwrap();
        crate::migration_runner::apply_before_migration(
            &crate::test_fixture::observers(),
            &crate::test_fixture::build(),
            &conn,
            "planning_peers",
        );
        let planning = inventory();
        let mut item = planning
            .items
            .iter()
            .find(|item| item.id == "recent")
            .unwrap()
            .clone();
        let mut old = serde_json::to_value(&item).unwrap();
        old.as_object_mut().unwrap().remove("completed_at");
        conn.execute(
            "INSERT INTO pm_items(repo,provider,id,identifier,project_id,observed_at,body) VALUES('/repo','linear',?1,?2,?3,1,?4)",
            params![item.id, item.identifier, item.project_id, old.to_string()],
        )
        .unwrap();
        crate::migration_runner::upgrade_from_migration(
            &crate::test_fixture::observers(),
            &crate::test_fixture::build(),
            &conn,
            "planning_peers",
        );
        assert!(super::put_item(&conn, "/repo", 2, &item, "linear").unwrap());
        let observed: Option<String> = conn
            .query_row("SELECT completed_at FROM tracker_items", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(observed, item.completed_at);
        item.completed_at = None;
        assert!(super::put_item(&conn, "/repo", 3, &item, "linear").unwrap());
        item.revision = Some("2026-10-01T12:00:00Z".into());
        assert!(!super::put_item(&conn, "/repo", 4, &item, "linear").unwrap());
        item.revision = Some("2026-10-03T12:00:00Z".into());
        assert!(super::put_item(&conn, "/repo", 5, &item, "linear").unwrap());
        item.completed_at = Some("2026-10-01T12:00:00Z".into());
        assert!(super::put_item(&conn, "/repo", 6, &item, "linear").unwrap());
        let observed: Option<String> = conn
            .query_row("SELECT completed_at FROM tracker_items", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(observed, item.completed_at);
    }

    #[test]
    fn due_dates_enrich_absent_history_and_follow_later_reads_at_equal_revision() {
        let conn = Connection::open_in_memory().unwrap();
        crate::migration_runner::apply_before_migration(
            &crate::test_fixture::observers(),
            &crate::test_fixture::build(),
            &conn,
            "planning_peers",
        );
        let planning = inventory();
        let mut item = planning.items[0].clone();
        let mut old = serde_json::to_value(&item).unwrap();
        old.as_object_mut().unwrap().remove("due_date");
        conn.execute(
            "INSERT INTO pm_items(repo,provider,id,identifier,project_id,observed_at,body) VALUES('/repo','linear',?1,?2,?3,1,?4)",
            params![item.id, item.identifier, item.project_id, old.to_string()],
        )
        .unwrap();
        crate::migration_runner::upgrade_from_migration(
            &crate::test_fixture::observers(),
            &crate::test_fixture::build(),
            &conn,
            "planning_peers",
        );
        item.due_date = Some("2026-10-08".into());
        assert!(super::put_item(&conn, "/repo", 2, &item, "linear").unwrap());
        let observed: Option<String> = conn
            .query_row("SELECT due_date FROM tracker_items", [], |row| row.get(0))
            .unwrap();
        assert_eq!(observed, item.due_date);
        item.due_date = None;
        assert!(super::put_item(&conn, "/repo", 3, &item, "linear").unwrap());
        let observed: Option<String> = conn
            .query_row("SELECT due_date FROM tracker_items", [], |row| row.get(0))
            .unwrap();
        assert_eq!(observed, None);
    }

    #[test]
    fn shortened_branch_name_at_the_same_revision_replaces_the_stored_one() {
        // Between 2026-11-06 and 2026-11-08 Linear cut `branchName` to 60
        // characters without moving `updatedAt`; LOO-403's read then wedged.
        let home = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&home.path().join("store.db")).unwrap();
        let conn = store.conn.lock().unwrap();
        let planning = inventory();
        let mut item = planning.items[0].clone();
        let long = "jack/loo-403-make-the-mac-apps-shortcuts-findable-and-put-commands-in-the";
        item.branch_name = Some(long.into());
        assert!(super::put_item(&conn, "/repo", 1, &item, "linear").unwrap());
        let branch = || -> Option<String> {
            conn.query_row("SELECT branch_name FROM tracker_items", [], |row| {
                row.get(0)
            })
            .unwrap()
        };
        item.branch_name = Some("jack/loo-403-make-the-mac-apps-shortcuts-findable-and-put".into());
        assert!(super::put_item(&conn, "/repo", 2, &item, "linear").unwrap());
        assert_eq!(branch(), item.branch_name);
        // A read that started before the stored one cannot bring the old name back.
        let mut delayed = item.clone();
        delayed.branch_name = Some(long.into());
        assert!(!super::put_item(&conn, "/repo", 1, &delayed, "linear").unwrap());
        assert_eq!(branch(), item.branch_name);
    }
}
