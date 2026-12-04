//! Accept supplied Linear facts and canonical Work in one SQL transaction.

use super::tracker_actions::{self, ActionKind, TrackerAction};
use super::{self as sqlite, planning_write, SqliteStore};
use crate::planning::{
    revision_nanos, ProjectInventory, StateHistory, TrackerItem, TrackerProject,
};
use crate::planning_sync::TrackerKind;
use crate::{StoreError, StoreResult};
use loopflow_model::durable::ProjectId;
use loopflow_model::id::WaveId;
use loopflow_model::plan::{Disposition, WorkValue as Edit};
use rusqlite::{named_params, params, Connection, OptionalExtension, Transaction};

/// When the Wave's complete Linear Project inventory was last acquired.
pub fn linear_inventory_at(store: &SqliteStore, wave: &WaveId) -> StoreResult<Option<i64>> {
    let conn = store.conn.lock().expect("store mutex poisoned");
    let mut query = conn.prepare_cached(
        "SELECT synced_at FROM tracker_wave_sync WHERE wave_id=?1 AND tracker='linear'",
    )?;
    Ok(query.query_row([wave], |row| row.get(0)).optional()?)
}

/// Accept a tracker Project as `wave`'s: the Wave's Project links it. A
/// Project that was unbound sends the order its Tasks took meanwhile.
pub fn accept_linear_project_in(
    store: &SqliteStore,
    wave: &WaveId,
    project: &TrackerProject,
    observed_at: i64,
    tracker: TrackerKind,
) -> StoreResult<()> {
    let tracker = tracker.as_str();
    let mut conn = store.conn.lock().expect("store mutex poisoned");
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let repo: String = tx.query_row("SELECT repo FROM waves WHERE id=?1", [wave], |row| {
        row.get(0)
    })?;
    let unbound = match sqlite::children::held_wave_project_in(&tx, wave)? {
        Some(own)
            if sqlite::children::project_in(&tx, &own)?
                .tracker_id
                .is_none() =>
        {
            Some(own)
        }
        _ => None,
    };
    accept_project(&tx, &repo, project, observed_at, Some(wave), tracker)?;
    if let Some(own) = unbound {
        super::planning_order::send_local_order_in(&tx, &own)?;
    }
    tx.commit()?;
    Ok(())
}

/// Check the named Project before registering a Wave. Linking repeats this check
/// inside the transaction that claims the Project.
pub fn check_project_link(store: &SqliteStore, project: &str) -> StoreResult<()> {
    let conn = store.conn.lock().expect("store mutex poisoned");
    check_project_link_in(&conn, project)
}

fn check_project_link_in(conn: &Connection, project: &str) -> StoreResult<()> {
    let owner: Option<String> = conn
        .query_row(
            "WITH RECURSIVE owner(slug,parent) AS (
                 SELECT w.name,w.parent_wave_id FROM projects p JOIN waves w ON w.id=p.wave_id
                 WHERE p.external_project_id=?1 AND w.retired_at IS NULL
                 UNION ALL
                 SELECT w.name || '/' || owner.slug,w.parent_wave_id
                 FROM owner JOIN waves w ON w.id=owner.parent
             ) SELECT slug FROM owner WHERE parent IS NULL",
            [project],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(owner) = owner {
        return Err(StoreError::InvalidData(format!(
            "Tracker Project {project} is already linked to wave/{owner}"
        )));
    }
    Ok(())
}

/// Adopt an existing tracker Project and retire edits intended for the old link.
pub fn link_wave_project_in(
    store: &SqliteStore,
    wave: &WaveId,
    project: &TrackerProject,
    observed_at: i64,
    tracker: TrackerKind,
) -> StoreResult<()> {
    let tracker = tracker.as_str();
    let mut conn = store.conn.lock().expect("store mutex poisoned");
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let repo: String = tx.query_row(
        "SELECT repo FROM waves WHERE id=?1 AND retired_at IS NULL",
        [wave],
        |row| row.get(0),
    )?;
    let own = sqlite::children::wave_project_in(&tx, wave)?;
    let linked: Option<String> = tx.query_row(
        "SELECT external_project_id FROM projects WHERE id=?1",
        [own.as_str()],
        |row| row.get(0),
    )?;
    if linked.as_deref() != Some(project.id.as_str()) {
        check_project_link_in(&tx, &project.id)?;
        let unresolved: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM tracker_actions WHERE project_id=?1
             AND phase='sent')",
            [own.as_str()],
            |row| row.get(0),
        )?;
        if unresolved {
            return Err(StoreError::InvalidData(format!(
                "Wave {wave}'s Project has an unresolved tracker action; resolve it before linking"
            )));
        }
        if let Some(linked) = linked {
            let tracked: i64 = tx.query_row(
                "SELECT count(*) FROM tasks WHERE project_id=?1 AND external_issue_id IS NOT NULL",
                [own.as_str()],
                |row| row.get(0),
            )?;
            if tracked > 0 {
                return Err(StoreError::InvalidData(format!(
                    "Wave {wave}'s Project links tracker Project {linked}, which holds {tracked} of its Tasks; move them to {} in the tracker first",
                    project.id
                )));
            }
            tx.execute(
                "UPDATE projects SET external_project_id=NULL WHERE id=?1",
                [own.as_str()],
            )?;
            planning_write::unlink_project_work(
                &tx,
                wave,
                &linked,
                planning_write::WriteOrigin::Tracker,
            )?;
        }
        // The live-owner check above leaves only a retired owner to release;
        // its Tasks that never reached the tracker now never will.
        let released = tx
            .prepare_cached(
                "UPDATE projects SET external_project_id=NULL WHERE external_project_id=?1
                 RETURNING wave_id",
            )?
            .query_map([&project.id], |row| row.get::<_, WaveId>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        for released in released {
            planning_write::unlink_project_work(
                &tx,
                &released,
                &project.id,
                planning_write::WriteOrigin::Tracker,
            )?;
            tracker_actions::retire_stranded_tasks_in(&tx, released.as_str())?;
        }
        tx.execute(
            "UPDATE tracker_actions SET phase='retired',error='linked to an existing tracker Project'
             WHERE project_id=?1 AND phase='queued'",
            [own.as_str()],
        )?;
    }
    accept_project(&tx, &repo, project, observed_at, Some(wave), tracker)?;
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
    let repo: String = tx.query_row("SELECT repo FROM waves WHERE id=?1", [wave], |row| {
        row.get(0)
    })?;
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
    accept_project(&tx, &repo, project, observed_at, Some(wave), tracker)?;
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
    accept_issue_readback(store, repo, issue, project, observed_at, tracker, None)
}

/// Accept tracker detail and, for one attempted state change, its history since sending.
pub fn accept_issue_readback(
    store: &SqliteStore,
    repo: &str,
    issue: &TrackerItem,
    project: Option<&TrackerProject>,
    observed_at: i64,
    tracker: TrackerKind,
    state_history: Option<(&str, StateHistory)>,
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
        accept_project(&tx, repo, project, observed_at, None, tracker)?;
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
        None,
        tracker,
        state_history.filter(|_| accepted),
    )?;
    tx.commit()?;
    Ok(())
}

/// A Wave's whole tracker inventory: the Project its Project links and that
/// Project's issues.
pub fn accept_linear_inventory_in(
    store: &SqliteStore,
    wave: &WaveId,
    inventory: &ProjectInventory,
    observed_at: i64,
) -> StoreResult<()> {
    // Linear-only: Teams and ordered issues.
    let tracker = TrackerKind::Linear.as_str();
    let mut conn = store.conn.lock().expect("store mutex poisoned");
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let repo: String = tx.query_row("SELECT repo FROM waves WHERE id=?1", [wave], |row| {
        row.get(0)
    })?;
    let ProjectInventory { project, items } = inventory;
    for item in items {
        put_item(&tx, &repo, observed_at, item, tracker)?;
    }
    tx.execute(
        "INSERT INTO tracker_wave_sync(wave_id,tracker,initiative,synced_at) VALUES(?1,?2,'',?3)
         ON CONFLICT(wave_id) DO UPDATE SET tracker=excluded.tracker,
         synced_at=MAX(tracker_wave_sync.synced_at,excluded.synced_at)",
        params![wave, tracker, observed_at],
    )?;
    accept_project(&tx, &repo, project, observed_at, Some(wave), tracker)?;
    apply_items(&tx, &repo, items, Some(wave), tracker, None)?;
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
    apply_items(&tx, repo, items, None, tracker, None)?;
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
        conn.execute(
            "DELETE FROM task_completion_requests WHERE task_id=(
                 SELECT t.id FROM tasks t JOIN repository_plans r ON r.id=t.repository_id
                 WHERE t.external_issue_id=?1 AND r.repo=?2
             )",
            params![item.id, repo],
        )?;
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
    let work: Option<WaveId> = conn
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
    let Some(project) = sqlite::children::held_wave_project_in(conn, &work)? else {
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
    let accepted = sqlite::planning_order::observe_in(conn, &project, external, &observed)?;
    Ok(accepted.then_some(observed))
}

// A detail read follows the stored link. A Wave refresh supplies its Wave ID in ?4.
const ACCEPTED_WAVE_PROJECTS: &str = "
    SELECT p.id, p.observed_at, p.revision, p.slug, p.name, p.summary, p.status,
        p.team_ids, p.description_revision, p.description, w.id AS wave_id
    FROM tracker_projects p
    LEFT JOIN projects l ON l.external_project_id=p.id
    JOIN waves w ON w.id=COALESCE(?4,l.wave_id) AND w.repo=p.repo AND w.retired_at IS NULL
    WHERE p.repo=?1 AND p.tracker=?2 AND p.archived=0";

/// Apply the retained revision, which can be newer than this observation.
fn accept_project(
    tx: &Transaction<'_>,
    repo: &str,
    project: &TrackerProject,
    observed_at: i64,
    linking: Option<&WaveId>,
    tracker: &str,
) -> StoreResult<()> {
    put_project(tx, repo, observed_at, project, tracker)?;
    let external = &project.id;
    let (wave_id, observed_at, revision, mut edits) = {
        let mut query = tx.prepare(&format!(
            "WITH accepted AS ({ACCEPTED_WAVE_PROJECTS})
             SELECT wave_id, observed_at, revision, slug, name, summary, json_quote(status),
                    team_ids, CASE WHEN description_revision IS revision THEN description END
             FROM accepted WHERE id=?3"
        ))?;
        let mut rows = query.query(params![repo, tracker, external, linking])?;
        let Some(row) = rows.next()? else {
            return Ok(());
        };
        let wave: WaveId = row.get(0)?;
        let mut edits = vec![
            Edit::ProjectWave(wave.to_string()),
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
            wave,
            row.get::<_, i64>(1)?,
            row.get::<_, Option<String>>(2)?,
            edits,
        )
    };
    let existing: Option<(String, WaveId)> = tx
        .query_row(
            "SELECT id,wave_id FROM projects WHERE external_project_id=?1",
            [external],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let id = match existing {
        Some((_, owner)) if owner != wave_id => {
            return Err(StoreError::InvalidData(format!(
                "Project {external} changed Wave ownership"
            )));
        }
        Some((id, _)) => {
            ProjectId::parse(&id).map_err(|error| StoreError::InvalidData(error.to_string()))?
        }
        // A Wave is exactly one Project. A tracker Project no Wave links
        // becomes the Wave's when its Project links none yet.
        None => {
            let own = sqlite::children::held_wave_project_in(tx, &wave_id)?
                .unwrap_or_else(|| ProjectId::for_wave(&wave_id));
            let linked: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1 AND external_project_id IS NOT NULL)",
                [own.as_str()],
                |row| row.get(0),
            )?;
            if linked {
                return Ok(());
            }
            own
        }
    };
    tracker_actions::reconcile_in(
        tx,
        &tracker_actions::ActionOwner::Project(id.clone()),
        revision.as_deref(),
        &mut edits,
        None,
    )?;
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
    linking: Option<&WaveId>,
    tracker: &str,
    state_history: Option<(&str, StateHistory)>,
) -> StoreResult<()> {
    for item in items {
        tracker_actions::attach_in(tx, repo, tracker, &item.id)?;
    }
    let item_ids = serde_json::to_string(&items.iter().map(|item| &item.id).collect::<Vec<_>>())?;
    // Admission and refresh share one accepted observation. A Linear issue
    // determines its Task ID. An Asana item can be attached to a Task created here.
    let mut query = tx.prepare(&format!(
        "WITH accepted AS ({ACCEPTED_WAVE_PROJECTS})
         SELECT target.id,i.observed_at,p.id,i.id,
             i.revision,i.identifier,
             i.name,i.description,
             i.rank,i.url,
             i.branch_name,i.team_id,
             i.assignee,i.due_date,
             i.state,i.completed,
             i.completed_at FROM tracker_items i
         LEFT JOIN projects p ON p.external_project_id=i.project_id
         LEFT JOIN tasks target ON target.external_issue_id=i.id
         WHERE i.repo=?1 AND i.tracker=?2 AND i.needs_refresh=0
         AND i.id IN (SELECT value FROM json_each(?3))
         AND (EXISTS(SELECT 1 FROM accepted a WHERE a.id=i.project_id AND a.wave_id=p.wave_id)
              OR (i.project_id_observed=1 AND i.claimed_project_id IS NULL))
         AND (target.id IS NULL OR target.repository_id=(SELECT id FROM repository_plans WHERE repo=?1 AND selected=1))
         AND NOT EXISTS(SELECT 1 FROM tracker_events c WHERE c.issue_id=i.id
             AND c.removed=1)"
    ))?;
    let observations = query
        .query_map(params![repo, tracker, item_ids, linking], |row| {
            Ok((
                row.get::<_, Option<String>>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(3)?,
                row.get::<_, Option<String>>(4)?,
                vec![
                    Edit::TaskProject(row.get(2)?),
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
    for (existing, observed_at, external, revision, mut edits, disposition) in observations {
        let id = match existing.as_ref() {
            Some(local) if tracker == TrackerKind::Asana.as_str() => {
                loopflow_model::durable::TaskId::from_raw(local)
            }
            _ => loopflow_model::durable::TaskId::from_issue(&external),
        };
        edits.push(Edit::Disposition(disposition.clone()));
        if existing.is_some() {
            let retired = tracker_actions::reconcile_in(
                tx,
                &tracker_actions::ActionOwner::Task(id.clone()),
                revision.as_deref(),
                &mut edits,
                state_history,
            )?;
            record_retirements(tx, &id, &retired, Some(&disposition))?;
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
    }
    observe_parents(tx, repo, tracker, &item_ids)
}

/// Apply observed parent links after both Tasks have arrived, in either order.
/// A tracker can clear a link only after the parent has a tracker item.
fn observe_parents(
    tx: &Transaction<'_>,
    repo: &str,
    tracker: &str,
    item_ids: &str,
) -> StoreResult<()> {
    let mut query = tx.prepare_cached(
        "WITH arriving AS (SELECT value FROM json_each(?3))
         SELECT t.id, parent.id, i.revision FROM tracker_items i
         JOIN tasks t ON t.external_issue_id=i.id
         LEFT JOIN tasks parent ON parent.external_issue_id=i.parent_id
         LEFT JOIN tasks held ON held.id=t.parent_task_id
         WHERE i.repo=?1 AND i.tracker=?2 AND i.needs_refresh=0 AND i.parent_id_observed=1
         AND i.id IN (
             SELECT value FROM arriving UNION
             SELECT id FROM tracker_items WHERE repo=?1 AND tracker=?2 AND parent_id IN arriving
         )
         AND t.repository_id=(SELECT id FROM repository_plans WHERE repo=?1 AND selected=1)
         AND t.parent_task_id IS NOT parent.id
         AND (parent.id IS NOT NULL
              OR (i.parent_id IS NULL AND held.external_issue_id IS NOT NULL))",
    )?;
    let moved = query
        .query_map(params![repo, tracker, item_ids], |row| {
            Ok((
                loopflow_model::durable::TaskId::from_raw(row.get::<_, String>(0)?),
                Edit::TaskParent(row.get(1)?),
                row.get::<_, Option<String>>(2)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    drop(query);
    for (id, parent, revision) in moved {
        let mut edits = [parent];
        let retired = tracker_actions::reconcile_in(
            tx,
            &tracker_actions::ActionOwner::Task(id.clone()),
            revision.as_deref(),
            &mut edits,
            None,
        )?;
        record_retirements(tx, &id, &retired, None)?;
        planning_write::tracker(
            tx,
            &crate::work::edit::WorkEdit::for_target(id.as_str(), &edits),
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
        issue.id = task
            .as_str()
            .strip_prefix("task_")
            .unwrap()
            .parse::<uuid::Uuid>()
            .unwrap()
            .to_string();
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
        super::accept_linear_inventory_in(&laptop, &project.wave_id, &inventory, 1).unwrap();

        let mut records = laptop
            .plan_records_since(repo, 0, usize::MAX)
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
            repository: hub.repository_id(repo).unwrap().unwrap(),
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
        super::accept_linear_inventory_in(&hub, &project.wave_id, &inventory, 2).unwrap();
        assert_eq!(hub.list_tasks(None).unwrap()[0].id, task);
        request.sender_seq = 2;
        request.records = task_records;
        receive(&request);
        crate::test_fixture::exchange(&laptop, repo, &hub, repo);

        for store in [&laptop, &hub] {
            let tasks = store.list_tasks(None).unwrap();
            assert_eq!(tasks.len(), 1);
            assert_eq!(tasks[0].id, task);
            assert_eq!(tasks[0].project_id.as_ref(), Some(&project.id));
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
                .stage_plan_upload(repo, &request.repository, &held.peer, None, usize::MAX)
                .unwrap()
                .unwrap();
            receive(&page);
            // Losing the receipt and retrying cannot queue another action.
            receive(&page);
            laptop
                .acknowledge_plan_upload(repo, &page.repository, &held.peer, page.sender_seq, &[])
                .unwrap();
        };
        // The manual pages claimed sequence 1 and 2 for this sender.
        {
            let conn = laptop.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO plan_outgoing(repository_id,hub_id,seq) VALUES(?1,'hub',2)
                 ON CONFLICT(repository_id) DO UPDATE SET seq=2,page=NULL",
                [request.repository.as_str()],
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
        super::accept_linear_inventory_in(&hub, &project.wave_id, &inventory, 3).unwrap();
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
        assert!(error.to_string().contains("wave/billing"));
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
                .tracker_actions_for(&ActionOwner::Project(project.clone()))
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
            .open_tasks_matching(&root, "", None, Some(&remote.id))
            .unwrap();
        assert_eq!(
            listed
                .into_iter()
                .map(|task| task.id)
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
            .tracker_actions_for(&ActionOwner::Project(platform.id.clone()))
            .unwrap();
        assert_eq!(orders.len(), 1);
        assert_eq!(orders[0].kind, ActionKind::Order);
        assert_eq!(
            orders[0].value,
            serde_json::json!([child.id.as_str(), parent.id.as_str()])
        );

        store.enqueue_tracker_creations(repo, Linear).unwrap();
        let actions = store
            .tracker_actions_for(&ActionOwner::Task(child.id))
            .unwrap();
        assert_eq!(actions[0].kind, ActionKind::Create);
        assert!(actions[0]
            .value
            .as_array()
            .unwrap()
            .contains(&serde_json::json!({
                "field": "task_project",
                "value": platform.id.as_str(),
            })));

        let create = store
            .tracker_actions_for(&ActionOwner::Task(parent.id.clone()))
            .unwrap()
            .into_iter()
            .find(|action| action.kind == ActionKind::Create)
            .unwrap();
        assert!(store.attempt_tracker_action(&create).unwrap());
        let mut issue = inventory().items.remove(0);
        issue.id = parent
            .id
            .as_str()
            .strip_prefix("task_")
            .unwrap()
            .parse::<uuid::Uuid>()
            .unwrap()
            .to_string();
        issue.project_id = Some(remote.id.clone());
        super::accept_linear_issue_in(&store, repo, &issue, Some(&remote), 2, Linear).unwrap();
        assert_eq!(
            store.task(&parent.id).unwrap().unwrap().wave_id,
            parent.wave_id
        );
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
            .tracker_actions_for(&ActionOwner::Project(local.id.clone()))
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
            store.project_destination(&local.id, Linear).unwrap(),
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
            .tracker_actions_for(&ActionOwner::Project(local.id.clone()))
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
                identifier: format!("FIX-{id}"),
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
            matches!(&refused, Err(crate::StoreError::InvalidAuthority(why)) if why.contains("own ancestor")),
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
            conn.query_row("SELECT count(*) FROM tasks", [], |row| row.get::<_, i64>(0))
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
