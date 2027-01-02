//! SQLite persistence for Project and Tasks.

use super::planning_write;

use loopflow_model::contract::{CompletionParent, CompletionPreview, WorkEnding};
use loopflow_model::plan::WorkValue as Edit;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

// Product writes read before they write (for example, validating parent Work),
// so a deferred transaction has to upgrade its read lock to a write
// lock. Under WAL, SQLite fails that upgrade immediately rather than waiting —
// `busy_timeout` is never consulted, because waiting on an upgrade can deadlock
// two upgraders. Beginning IMMEDIATE takes the write lock up front, where
// `busy_timeout` does apply, so a second `lf` process queues instead of dying
// with `database is locked`.
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use time::OffsetDateTime;

use crate::execution::TaskState;
use crate::planning::{LinearIssueId, LinearProjectId};
use crate::rows::now_unix;
use crate::steer::{SteerDeliveryMode, SteerMessage, SteerOwner};
use crate::work::project::{Project, ProjectId};
use crate::work::task::NewTask;
use crate::work::task::{
    LinearWritebackState, PrPhase, Task, TaskEvent, TaskEventKind, TaskPr, TaskPrId,
    TaskTrackerCursor, TrackerEventOutcome,
};
use crate::{PlanningState, StoreError, StoreResult};
use loopflow_model::durable::{Author, RepositoryId, WorkRef};
use loopflow_model::id::{WaveId, WorkId, WorkSelector};

use super::workspaces::{
    active_task_pr_on, archive_abandoned_prs, claim_workspace_pr, insert_task_pr,
    next_task_pr_sequence_in, validate_task_pr, write_task_checkout_in,
};
use super::{SqliteStore, TaskCheckout};

/// What happens to open children when their parent ends.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
    clap::ValueEnum,
)]
#[serde(rename_all = "snake_case")]
pub enum ChildPolicy {
    /// Direct open children move up to the nearest open ancestor, or become
    /// top-level, and stay open.
    Rehome,
    /// Open descendants whose PR merged are done; the rest are abandoned.
    Abandon,
}

#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct ChildChoice {
    pub policy: ChildPolicy,
    /// Descendants shown before choosing. Null accepts whatever is open.
    #[serde(deserialize_with = "Option::deserialize")]
    pub seen: Option<Vec<WorkId>>,
}

impl ChildChoice {
    pub fn any(policy: ChildPolicy) -> Self {
        Self { policy, seen: None }
    }
}

/// What ending a parent did with one child, in the order they are reported.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ChildOutcome {
    /// Its PR had merged.
    Done,
    /// It was not merged and was canceled with its parent.
    Abandoned,
    /// It stays open, moved up to its parent's nearest open ancestor.
    Rehomed,
}

#[derive(Debug)]
pub struct ChildCompletion {
    pub task: Task,
    pub outcome: ChildOutcome,
    pub pr: Option<TaskPr>,
    pub step: Option<String>,
    /// What settling this child did with its own children.
    pub children: Vec<ChildCompletion>,
}

/// One open Task under a parent, with its own open children.
#[derive(Debug)]
pub struct OpenDescendant {
    pub task: Task,
    pub state: TaskState,
    pub pr: Option<TaskPr>,
    pub step: Option<String>,
    pub children: Vec<OpenDescendant>,
}

impl OpenDescendant {
    pub fn merged(&self) -> bool {
        merged(self.pr.as_ref())
    }
}

fn merged(pr: Option<&TaskPr>) -> bool {
    pr.is_some_and(|pr| pr.phase() == PrPhase::Merged)
}

/// What completing a Task now did with its open children.
#[derive(Debug, Default)]
pub struct ParentCompletion {
    pub children: Vec<ChildCompletion>,
    /// Where rehomed children moved; `None` when they became top-level.
    pub rehomed_to: Option<WorkId>,
}

#[derive(Debug)]
pub enum CompletionSettlement {
    Settled,
    WaitingForChildren,
    Superseded,
}

const BRANCH_TASK_IDS: &str = "SELECT work_id AS task_id FROM workspaces
    WHERE branch=?1 AND ended_at IS NULL AND work_id IS NOT NULL
    UNION SELECT task_id FROM pull_requests WHERE branch=?1 AND task_id IS NOT NULL";

fn task_creation_in(conn: &Connection, task: &WorkId) -> StoreResult<Option<NewTask>> {
    conn.query_row(
        "SELECT project_id,title,description,due_date,repository_id,parent_task_id FROM task_creation_intents WHERE task_id=?1",
        [task.as_str()],
        |row| {
            Ok(NewTask {
                parent_task_id: row.get(5)?,
                due_date: row.get(3)?,
                id: task.clone(),
                project_id: row.get(0)?,
                repository_id: row.get(4)?,
                title: row.get(1)?,
                description: row.get(2)?,
            })
        },
    )
    .optional()
    .map_err(StoreError::from)
}

// Shared writer for new Tasks and durable filing reservations.
/// `wave`: the Wave the Task is filed in, whose Project it joins.
pub(super) fn create_task_in(
    conn: &Connection,
    input: &NewTask,
    wave: Option<&WaveId>,
) -> StoreResult<Task> {
    if let Some(intent) = task_creation_in(conn, &input.id)? {
        if intent != *input {
            return Err(StoreError::InvalidData(
                "creation identity already belongs to a different request".into(),
            ));
        }
        return task_on(conn, &input.id)?.ok_or(StoreError::NotFound);
    }
    if input.title.trim().is_empty() {
        return Err(StoreError::InvalidData("Task title cannot be empty".into()));
    }
    let (project_id, wave_id) = match (wave, &input.project_id) {
        (Some(wave), _) => (held_wave_project_in(conn, wave)?, Some(wave.clone())),
        (None, Some(project)) => {
            let wave = conn
                .prepare_cached("SELECT wave_id FROM projects WHERE id=?1")?
                .query_row([project.as_str()], |row| row.get(0))
                .optional()?;
            (Some(project.clone()), wave)
        }
        (None, None) => (None, None),
    };
    let parent_task_id = match &input.parent_task_id {
        Some(id) if id.as_str() == input.repository_id.as_str() => None,
        Some(id) => Some(id.clone()),
        None => wave_id.as_ref().map(WorkId::from),
    };
    let rank = super::planning_order::next_rank(conn, &input.repository_id)?;
    let now = OffsetDateTime::now_utc();
    let task = Task {
        id: input.id.clone(),

        revision: 0,
        tracker_id: None,
        identifier: String::new(),
        title: input.title.clone(),
        description: input.description.clone(),
        tracker_synced_at: None,

        tracker_writeback: LinearWritebackState::Current,
        wave_id,
        repository_id: input.repository_id.clone(),
        project_id,
        parent_task_id,
        worktree: None,
        workspace_slug: String::new(),
        branch: String::new(),
        base_commit: String::new(),
        parent_pr_id: None,
        created_at: now,
        updated_at: now,
        rank,
        assignee: None,
        due_date: input.due_date.clone(),
        state: Some("unstarted".into()),
        completed_at: None,
        observation: crate::work::task::Observation::NotRequired,
    };
    validate_task(&task)?;
    insert_task_row(conn, &task)?;
    conn.execute(
        "INSERT INTO task_creation_intents(task_id, project_id, title, description, due_date, repository_id, parent_task_id)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            input.id.as_str(),
            input.project_id.as_ref().map(ProjectId::as_str),
            input.title,
            input.description,
            input.due_date,
            input.repository_id.as_str(),
            input.parent_task_id.as_ref().map(WorkId::as_str)
        ],
    )?;
    task_on(conn, &input.id)?.ok_or(StoreError::NotFound)
}

/// The plan carries the Task's branch, so whoever runs it next checks out
/// the same branch and finds the same PR. Remote trackers supply their branch
/// when the Task is fetched. An already-recorded branch writes nothing.
fn record_task_branch_in(
    tx: &Connection,
    task: &WorkId,
    branch: &str,
    planning_connected: bool,
) -> StoreResult<()> {
    let recorded: Option<String> = tx.query_row(
        "SELECT planning_branch_name FROM tasks WHERE id=?1",
        [task.as_str()],
        |row| row.get(0),
    )?;
    if recorded.as_deref() == Some(branch) || planning_connected {
        return Ok(());
    }
    super::planning_write::local(
        tx,
        &crate::work::edit::WorkEdit::for_target(
            task.as_str(),
            &[loopflow_model::plan::WorkValue::TaskBranch(Some(
                branch.into(),
            ))],
        ),
    )?;
    Ok(())
}

pub(super) fn task_checkout_ready_in(conn: &Connection, task: &WorkId) -> StoreResult<bool> {
    Ok(conn
        .query_row(
            "SELECT kind IN ('checkout_ready','pr_started') FROM
                (SELECT json_extract(kind_json,'$.kind') AS kind FROM task_events
                 WHERE task_id=?1 AND kind IN ('checkout_initializing','checkout_ready','pr_started')
                 ORDER BY id DESC LIMIT 1)",
            [task.as_str()],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(false))
}

pub(super) fn place_task_in(
    conn: &Connection,
    task_id: &WorkId,
    worktree: &Path,
    workspace_slug: &str,
    pr: &TaskPr,
    me: &super::task_ownership::OwnershipFacts,
) -> StoreResult<()> {
    let mut task = task_on(conn, task_id)?.ok_or(StoreError::NotFound)?;
    if task.worktree.is_some() {
        return Ok(());
    }
    if super::durable::task_state_in(conn, task_id)?.is_terminal() {
        return Err(StoreError::InvalidAuthority(
            "terminal Task cannot allocate a checkout".into(),
        ));
    }
    require_task_planning(conn, &task)?;
    // Allocating a checkout is the actual work reservation: it claims an
    // unowned Task, and refuses one owned on another Machine.
    super::task_ownership::claim_in(conn, task_id, me)?;
    record_task_branch_in(conn, task_id, &pr.branch, me.planning_connected())?;
    task.worktree = Some(worktree.to_path_buf());
    task.workspace_slug = workspace_slug.to_string();
    task.branch = pr.branch.clone();
    task.base_commit = pr.base_commit.clone();
    task.parent_pr_id = pr.parent_pr_id.clone();
    validate_placement_pr(&task, pr)?;
    conn.execute(
        "UPDATE tasks SET updated_at=?2 WHERE id=?1",
        params![task_id.as_str(), now_unix()],
    )?;
    write_task_checkout_in(conn, &task)?;
    if !claim_workspace_pr(conn, &task, pr)? && pr.publication.is_some() {
        let mut discovered = pr.clone();
        discovered.sequence = next_task_pr_sequence_in(conn, task_id)?;
        insert_task_pr(conn, &discovered)?;
    }
    seed_task_tracker_cursor(conn, &task)?;
    insert_task_event_in(
        conn,
        task_id,
        &TaskEventKind::CheckoutInitializing {
            branch: pr.branch.clone(),
            path: worktree.display().to_string(),
            base_commit: pr.base_commit.clone(),
        },
    )?;
    Ok(())
}

/// Take up the admitted Graph unless the Task has one, and record its
/// primary conversation. Returns the Graph's name and the conversation.
fn admit_in(
    conn: &Connection,
    task_id: &WorkId,
    admission: &super::creation::TaskAdmission,
) -> StoreResult<(String, crate::session::LfSession)> {
    if let Some(graph) = &admission.graph {
        super::runs::admit_in(conn, task_id, graph, super::task_work::START, false)?;
    }
    let graph: String = conn
        .query_row(
            "SELECT json_extract(graph,'$.name') FROM primary_runs WHERE task_id=?1",
            [task_id.as_str()],
            |row| row.get(0),
        )
        .optional()?
        .ok_or_else(|| StoreError::InvalidData("admitted Task has no Graph".into()))?;
    let session = super::sessions::admit_task_primary_in(
        conn,
        task_id,
        &admission.session,
        admission.caller.as_ref(),
    )?;
    Ok((graph, session))
}

#[derive(Debug)]
pub struct TaskBranch {
    pub suggested: Option<String>,
    pub released: Option<String>,
    pub lookup: Option<u32>,
}

impl SqliteStore {
    /// Apply the placement transaction's admission rule before preparing Git work.
    pub fn validate_task_planning(&self, task: &Task) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        require_task_planning(&conn, task)
    }

    pub fn task_deleted(&self, task: &Task) -> StoreResult<bool> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        task_deleted_on(&conn, task)
    }

    pub fn place_task_prepared(
        &self,
        task_id: &WorkId,
        worktree: &std::path::Path,
        workspace_slug: &str,
        pr: &TaskPr,
        me: &super::task_ownership::OwnershipFacts,
    ) -> StoreResult<Option<Task>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !me.matches_task_in(&tx, task_id)? {
            return Ok(None);
        }
        place_task_in(&tx, task_id, worktree, workspace_slug, pr, me)?;
        let task = task_on(&tx, task_id)?.ok_or(StoreError::NotFound)?;
        tx.commit()?;
        Ok(Some(task))
    }

    /// Commit promotion as one local effect. The caller holds checkout admission
    /// across source resolution and this write; no provider or filesystem is changed.
    #[allow(clippy::too_many_arguments)] // These effects share the promotion transaction.
    pub fn promote_task_prepared(
        &self,
        task_id: &WorkId,
        creation: Option<(&NewTask, Option<&WaveId>)>,
        placement: Option<&(PathBuf, TaskPr)>,
        session: Option<&crate::session::LfSession>,
        receipt: Option<&super::creation::TaskCreationRecord>,
        me: &super::task_ownership::OwnershipFacts,
        caller: &super::SessionCaller,
    ) -> StoreResult<Option<Task>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let matches = match creation {
            Some((input, wave)) => me.matches_promotion_in(&tx, input, wave)?,
            None => me.matches_task_in(&tx, task_id)?,
        };
        if !matches {
            return Ok(None);
        }
        if let Some(session) = session {
            super::sessions::require_current_actor_in(&tx, &session.id, caller)?;
        }
        if let Some((input, wave)) = creation {
            create_task_in(&tx, input, wave)?;
        }
        if let Some((path, pr)) = placement {
            let current = task_on(&tx, task_id)?.ok_or(StoreError::NotFound)?;
            if current
                .worktree
                .as_ref()
                .is_some_and(|existing| existing != path)
            {
                return Err(StoreError::InvalidAuthority(
                    "Task acquired another checkout before promotion; existing work is unchanged"
                        .into(),
                ));
            }
            // Completion may have arrived after source preparation. Binding still
            // selects the conversation, without allocating or reopening work.
            if !super::durable::task_state_in(&tx, task_id)?.is_terminal() {
                place_task_in(&tx, task_id, path, &pr.slug, pr, me)?;
                insert_task_event_in(
                    &tx,
                    task_id,
                    &TaskEventKind::CheckoutReady {
                        branch: pr.branch.clone(),
                        base_commit: pr.base_commit.clone(),
                    },
                )?;
            }
        }
        let admission = receipt.and_then(|receipt| receipt.admission.as_ref());
        if session.is_some() || admission.is_some() {
            super::task_ownership::claim_in(&tx, task_id, me)?;
        }
        if let Some(session) = session {
            // Transfer only the selected conversation out of its shared primary
            // scope. The checkout and historical captures retain their owners.
            tx.execute(
                "UPDATE agent_sessions SET primary_scope=NULL,
                 wave_id=CASE WHEN task_id IS NULL THEN NULL ELSE wave_id END
                 WHERE id=?1 AND primary_scope IN ('repository','wave')",
                [session.id.as_str()],
            )?;
            // Re-read the capture under the transaction: promotion changes only
            // prospective ownership, so a concurrent input need not be replayed.
            let current =
                super::sessions::session_in(&tx, &session.id)?.ok_or(StoreError::NotFound)?;
            if current.cwd != session.cwd {
                return Err(StoreError::InvalidAuthority(
                    "Session workspace changed before binding".into(),
                ));
            }
            super::sessions::bind_session_in(&tx, &current, task_id)?;
            super::sessions::choose_task_primary_in(&tx, task_id, &session.id)?;
        }
        let admitted = admission
            .map(|admission| admit_in(&tx, task_id, admission))
            .transpose()?;
        let task = task_on(&tx, task_id)?.ok_or(StoreError::NotFound)?;
        if let Some(receipt) = receipt {
            let (graph, session_id, milestone) = match admitted {
                Some((graph, conversation)) => (Some(graph), Some(conversation.id), "admitted"),
                None => (None, session.map(|s| s.id.clone()), "filed"),
            };
            let result = crate::sqlite::creation::TaskCreateReceipt {
                task: task.clone(),
                graph,
                session_id: session_id.clone(),
                milestone: milestone.into(),
            }
            .stored_result()?;
            if let Some(link) = &receipt.filing.follows {
                super::work_records::save_work(
                    &tx,
                    task_id,
                    &[loopflow_model::plan::PlanField::Follows(link.clone())],
                    None,
                )?;
            }
            super::creation::insert_in(
                &tx,
                &receipt.filing.identity,
                Some(task_id.as_str()),
                session_id.as_ref().map(|id| id.as_str()),
                None,
                milestone,
                Some(&result),
            )?;
        }
        tx.commit()?;
        Ok(Some(task))
    }

    pub fn create_task(&self, input: &NewTask) -> StoreResult<Task> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let task = create_task_in(&tx, input, None)?;
        tx.commit()?;
        Ok(task)
    }

    pub fn task_checkout(&self, task: &WorkId) -> StoreResult<Option<TaskCheckout>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let conn = conn.savepoint()?;
        task_checkout_in(&conn, task)
    }

    pub fn task_checkout_paths(&self) -> StoreResult<Vec<(WorkId, PathBuf)>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut statement = conn.prepare_cached(
            "SELECT work_id, path FROM workspaces WHERE ended_at IS NULL AND work_id IS NOT NULL",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, WorkId>(0)?,
                PathBuf::from(row.get::<_, String>(1)?),
            ))
        })?;
        rows.collect::<rusqlite::Result<_>>().map_err(Into::into)
    }

    /// Create or reuse a request only while the Task is an unfinished leaf.
    pub fn request_task_completion(
        &self,
        task: &WorkId,
        note: Option<&str>,
    ) -> StoreResult<Option<i64>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let request = request_completion_in(&tx, task, note)?;
        tx.commit()?;
        Ok(request)
    }

    pub fn stacked_completion_refusal(&self, pr: Option<&TaskPr>) -> StoreResult<Option<String>> {
        let Some(pr) = unpublished_pr(pr) else {
            return Ok(None);
        };
        let conn = self.conn.lock().expect("store mutex poisoned");
        stacked_completion_refusal(&conn, pr)
    }

    /// Preview one selection in the same snapshot as its projected Work rows.
    pub fn completion_preview(
        &self,
        work_ids: &[WorkId],
        ending: WorkEnding,
    ) -> StoreResult<CompletionPreview> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.savepoint()?;
        let mut eligible = tx.prepare_cached(&format!(
            "SELECT 1 FROM tasks t WHERE t.id=?1 AND t.id IS NOT t.sync_channel
             AND t.id<>?2 AND {}",
            open_task_children_where()
        ))?;
        let mut child_ids = tx.prepare_cached(&format!(
            "SELECT t.id FROM tasks t WHERE t.parent_task_id=?1 AND {}
             ORDER BY t.created_at,t.rowid",
            open_task_children_where()
        ))?;
        let mut selected = HashSet::new();
        let mut ordered = Vec::new();
        for id in work_ids {
            if selected.insert(id.clone()) {
                ordered.push(id);
            }
        }
        let mut groups = Vec::new();
        let mut projected = HashSet::new();
        let mut descendants = Vec::new();
        for id in ordered {
            if !eligible.exists(params![id, WorkId::PERSONAL_ROOT_ID])? {
                continue;
            }
            let children = preview_children(&mut child_ids, id, &selected)?;
            // The write checks for a recent merge before asking about these children.
            if children.is_empty()
                || (ending == WorkEnding::Complete && completion_blocker(&tx, id)?.is_some())
            {
                continue;
            }
            preview_descendants(&mut child_ids, &children, &selected, &mut descendants)?;
            let destination = rehome_destination_in(&tx, id, &selected)?;
            projected.insert(id.clone());
            projected.extend(children.iter().chain(&destination).cloned());
            groups.push((id, children, destination));
        }
        let mut all_merged = !descendants.is_empty();
        for id in &descendants {
            if !merged(active_task_pr_on(&tx, id)?.as_ref()) {
                all_merged = false;
                break;
            }
        }
        let works = super::work_detail::works_by_ids(&tx, &projected)?;
        let work = |id: &WorkId| works.get(id).cloned().ok_or(StoreError::NotFound);
        let parents: Vec<_> = groups
            .into_iter()
            .map(|(id, children, destination)| {
                Ok(CompletionParent {
                    work: work(id)?,
                    children: children.iter().map(work).collect::<StoreResult<_>>()?,
                    destination: destination.as_ref().map(work).transpose()?,
                })
            })
            .collect::<StoreResult<_>>()?;
        Ok(CompletionPreview {
            open_grandchildren: descendants.len()
                > parents.iter().map(|p| p.children.len()).sum::<usize>(),
            parents,
            descendants,
            all_merged,
        })
    }

    /// Open Tasks under `parent`, each with its own, in filing order.
    pub fn open_descendants(&self, parent: &WorkId) -> StoreResult<Vec<OpenDescendant>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.savepoint()?;
        let descendants = open_descendants_in(&tx, parent)?;
        tx.commit()?;
        Ok(descendants)
    }

    /// Where `--children rehome` moves `parent`'s open children.
    pub fn rehome_destination(&self, parent: &WorkId) -> StoreResult<Option<WorkId>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.savepoint()?;
        let destination = rehome_destination_in(&tx, parent, &HashSet::new())?;
        tx.commit()?;
        Ok(destination)
    }

    pub fn open_task_child_count(&self, task: &WorkId) -> StoreResult<u32> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        open_task_child_count(&conn, task)
    }

    pub fn task_completion_pending(
        &self,
        task: &WorkId,
    ) -> StoreResult<Option<(i64, Option<String>)>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(conn
            .query_row(
                "SELECT completion_request,completion_error FROM work_local
                 WHERE work_id=?1 AND completion_request IS NOT NULL",
                [task.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }

    /// Whether the Task completed at or after `since` (Unix seconds), even if
    /// it was reopened afterwards.
    pub fn task_completed_since(&self, task: &WorkId, since: i64) -> StoreResult<bool> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM task_events WHERE task_id=?1
             AND json_extract(kind_json,'$.kind')='completed' AND created_at>=?2)",
            params![task.as_str(), since],
            |row| row.get(0),
        )?)
    }

    pub fn set_completion_error(
        &self,
        task: &WorkId,
        request: i64,
        error: Option<&str>,
    ) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        super::work_local::set_completion_error_in(&conn, task, request, error)
    }

    /// Settle one completion request, keeping the Run's cursor and history.
    pub fn complete_task(&self, task: &Task, request: i64) -> StoreResult<CompletionSettlement> {
        validate_task(task)?;
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let state = super::durable::task_state_in(&tx, &task.id)?;
        if state == TaskState::Done {
            return Ok(CompletionSettlement::Settled);
        }
        let (current, _) = completion_request(&tx, &task.id)?;
        if current != Some(request) {
            return Ok(CompletionSettlement::Superseded);
        }
        require_delivery(&tx, &task.id)?;
        if state == TaskState::Abandoned {
            return Err(StoreError::InvalidData(format!(
                "Task {} is abandoned and cannot be completed",
                task.id
            )));
        }
        // A pending request never settles children: that is a person's choice.
        if open_task_child_count(&tx, &task.id)? > 0 {
            super::work_local::clear_completion_in(&tx, &task.id)?;
            tx.commit()?;
            return Ok(CompletionSettlement::WaitingForChildren);
        }
        record_task_completion(&tx, &task.id, None)?;
        tx.commit()?;
        Ok(CompletionSettlement::Settled)
    }

    /// Check the choice before checking for live work. Repeat under the write lock.
    pub fn check_completion_children(
        &self,
        parent: &WorkId,
        choice: Option<&ChildChoice>,
    ) -> StoreResult<bool> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        check_completion_children(&snapshot, parent, choice)
    }

    /// Complete the Task now and settle its open children by `children`.
    /// Refuses, writing nothing, while its PR is unmerged or while children
    /// are open and no policy was given.
    pub fn complete_task_now(
        &self,
        task: &Task,
        note: Option<&str>,
        children: Option<&ChildChoice>,
    ) -> StoreResult<ParentCompletion> {
        validate_task(task)?;
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        match super::durable::task_state_in(&tx, &task.id)? {
            TaskState::Done => return Ok(ParentCompletion::default()),
            TaskState::Abandoned => {
                return Err(StoreError::InvalidData(format!(
                    "Task {} is abandoned and cannot be completed",
                    task.identifier
                )))
            }
            _ => {}
        }
        require_delivery(&tx, &task.id)?;
        let policy = checked_child_policy(&tx, &task.id, children)?;
        record_task_completion(&tx, &task.id, note)?;
        let settled = settle_children_in(&tx, &task.id, policy, "parent Task completed")?;
        tx.commit()?;
        Ok(settled)
    }

    /// A repeat can settle children left open by an earlier abandonment.
    pub fn abandon_task_now(
        &self,
        task: &WorkId,
        reason: &str,
        children: Option<&ChildChoice>,
    ) -> StoreResult<ParentCompletion> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if super::durable::task_state_in(&tx, task)? == TaskState::Done {
            return Err(StoreError::InvalidAuthority(format!("Task {task} is done")));
        }
        let policy = checked_child_policy(&tx, task, children)?;
        super::durable::abandon_in(&tx, &WorkRef::Task(task.clone()), reason)?;
        let settled = settle_children_in(&tx, task, policy, "parent Task abandoned")?;
        tx.commit()?;
        Ok(settled)
    }

    pub fn reopen_task(&self, id: &WorkId, note: Option<&str>) -> StoreResult<Task> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let task = task_on(&tx, id)?.ok_or(StoreError::NotFound)?;
        require_task_not_deleted(&tx, &task)?;
        let (completed, abandoned, pending): (bool, bool, bool) = tx.query_row(
            "SELECT planning_state IS 'completed',
                    abandoned_at IS NOT NULL OR planning_state IS 'canceled',
                    EXISTS(SELECT 1 FROM work_local WHERE work_id=?1 AND completion_request IS NOT NULL)
             FROM tasks WHERE id=?1",
            [id.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        super::task_pause::clear_in(&tx, id)?;
        if completed || abandoned || pending {
            tx.execute(
                "UPDATE tasks SET abandoned_at=NULL,abandon_reason=NULL WHERE id=?1",
                [id.as_str()],
            )?;
            super::work_local::clear_completion_in(&tx, id)?;
            // A released claim leaves history, but no execution to resume.
            let target = if super::task_ownership::owned_in(&tx, id)? {
                "started"
            } else {
                "unstarted"
            };
            if abandoned {
                archive_abandoned_prs(&tx, id)?;
                super::plan_carriers::record_change(
                    &tx,
                    "tasks",
                    id.as_str(),
                    &["end_reason"],
                    planning_write::WriteOrigin::Local,
                    false,
                )?;
            }
            super::task_state::decide_in(&tx, id, target)?;
            // Reopening clears auto: it ended with the Task.
            tx.execute("DELETE FROM task_auto WHERE task_id=?1", [id.as_str()])?;
            insert_task_event_in(
                &tx,
                id,
                &TaskEventKind::Progress {
                    summary: note.map_or_else(
                        || "Task reopened; Workflow unchanged".into(),
                        |note| format!("Task reopened; Workflow unchanged: {note}"),
                    ),
                },
            )?;
        }
        let task = task_on(&tx, id)?.ok_or(StoreError::NotFound)?;
        tx.commit()?;
        Ok(task)
    }

    pub fn task_tracker_state(&self, id: &WorkId) -> StoreResult<crate::TrackerState> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.savepoint()?;
        let task = task_on(&tx, id)?.ok_or(StoreError::NotFound)?;
        let result = task_tracker_state_in(&tx, &task, true)?;
        tx.commit()?;
        Ok(result)
    }

    pub fn task(&self, task_id: &WorkId) -> StoreResult<Option<Task>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let conn = conn.savepoint()?;
        task_on(&conn, task_id)
    }

    pub fn task_issue_url(&self, id: &WorkId) -> StoreResult<Option<String>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(conn.query_row(
            "SELECT planning_url FROM tasks WHERE id=?1",
            [id.as_str()],
            |row| row.get(0),
        )?)
    }

    pub fn task_issue_branch(&self, id: &WorkId) -> StoreResult<TaskBranch> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        // A fresh --name checkout may have no PR row. Only reuse the
        // published head if the latest Workspace still used that branch.
        Ok(conn.query_row(
            "SELECT t.planning_branch_name,
                    CASE WHEN json_extract(t.planning_pull_request,'$.phase')='open'
                         AND p.merge_commit IS NULL AND p.abandoned_at IS NULL
                         AND p.branch=w.branch THEN p.branch END,
                    CASE WHEN p.id IS NULL AND json_extract(t.planning_pull_request,'$.phase')='open'
                         THEN json_extract(t.planning_pull_request,'$.number') END
             FROM tasks t
             LEFT JOIN workspaces w ON w.rowid=(
                 SELECT rowid FROM workspaces WHERE work_id=?1 ORDER BY rowid DESC LIMIT 1)
             LEFT JOIN pull_requests p ON p.id=(
                 SELECT id FROM pull_requests WHERE task_id=?1
                   AND github_number=json_extract(t.planning_pull_request,'$.number')
                 ORDER BY sequence DESC LIMIT 1)
             WHERE t.id=?1",
            [id.as_str()],
            |row| Ok(TaskBranch { suggested: row.get(0)?, released: row.get(1)?, lookup: row.get(2)? }),
        )?)
    }

    pub fn task_by_issue(&self, issue: &str) -> StoreResult<Option<Task>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        match resolve_task_id_in(&snapshot, issue, None, None)? {
            Some(id) => task_on(&snapshot, &id),
            None => Ok(None),
        }
    }

    pub fn task_identity_candidates(
        &self,
        issue: &str,
    ) -> StoreResult<Vec<(WorkId, String, Option<String>)>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        task_candidates_in(&conn, &WorkSelector::parse(issue))
    }

    /// Repository roots have rows in tasks but do not follow Task ownership.
    pub fn is_routable_task(&self, work: &WorkId) -> StoreResult<bool> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut statement = conn.prepare_cached(
            "SELECT 1 FROM tasks t JOIN repository_plans w ON w.id=t.repository_id
             WHERE t.id=?1 AND t.id<>t.repository_id",
        )?;
        Ok(statement.exists([work])?)
    }

    /// Repository of an exact Work row, including the repository root itself.
    pub fn work_repository_id(&self, work: &WorkId) -> StoreResult<Option<RepositoryId>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(conn
            .query_row(
                "SELECT repository_id FROM tasks WHERE id=?1 AND repository_id IS NOT NULL",
                [work],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Resolve from one saved snapshot, retrying changed scope above SQL.
    pub fn resolve_task_id(
        &self,
        issue: &str,
        scope: Option<&TaskRepositoryScope>,
    ) -> StoreResult<Option<WorkId>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        resolve_task_id_in(
            &snapshot,
            issue,
            scope.map(|scope| scope.matching.as_slice()),
            scope.map(|scope| scope.saved.as_slice()),
        )
    }

    pub fn task_by_branch(&self, branch: &str) -> StoreResult<Option<Task>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let conn = conn.savepoint()?;
        let query = format!("{cols} WHERE c.branch=?1", cols = *TASK_COLUMNS);
        let mut statement = conn.prepare(&query)?;
        let tasks = statement
            .query_map(params![branch], |row| map_task_row(&conn, row))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        resolve_current_task(branch, tasks)
    }

    /// Match current checkout or retained delivery branches without hydrating unrelated history.
    pub fn historical_branch_task(&self, branch: &str) -> StoreResult<Option<Task>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        let ids = snapshot
            .prepare(BRANCH_TASK_IDS)?
            .query_map([branch], |row| row.get::<_, WorkId>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        match ids.as_slice() {
            [] => Ok(None),
            [id] => task_on(&snapshot, id),
            _ => Err(StoreError::InvalidData(format!(
                "branch {branch:?} belongs to multiple Tasks; use an issue ID"
            ))),
        }
    }

    pub fn list_tasks(&self, wave_id: Option<&WaveId>) -> StoreResult<Vec<Task>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let conn = conn.savepoint()?;
        tasks_in(&conn, wave_id)
    }

    /// Tasks that are neither done nor abandoned: the live plan.
    pub fn list_open_tasks(&self, wave_id: Option<&WaveId>) -> StoreResult<Vec<Task>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let conn = conn.savepoint()?;
        let open = super::durable::task_open_sql("t");
        let scope = wave_id.map_or_else(|| "?1 IS NULL".into(), |_| task_wave_scope("?1"));
        list_tasks_in(
            &conn,
            wave_id.map(WaveId::as_str),
            &format!("{scope} AND {open} AND {TASK_VISIBLE}"),
        )
    }

    /// The Desktop inventory includes open named Work with execution.
    pub fn roadmap_work(&self, repo: Option<&str>) -> StoreResult<Vec<Task>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        let lifecycle = super::durable::task_open_sql("t");
        let open =
            format!("t.planning_deleted_at IS NULL AND t.id<>t.repository_id AND {lifecycle}");
        let Some(repo) = repo else {
            return list_tasks_in(&snapshot, None, &format!("?1 IS NULL AND {open}"));
        };
        let mut statement = snapshot.prepare(&format!(
            "{} FROM {} {TASK_JOINS} WHERE {open} ORDER BY t.updated_at DESC",
            *TASK_SELECT,
            super::repositories::checkout_tasks()
        ))?;
        let rows = statement.query_map([repo], |row| map_task_row(&snapshot, row))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The Tasks filed from `parent`, in filing order, open or closed.
    pub fn task_children(&self, parent: &WorkId) -> StoreResult<Vec<Task>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let conn = conn.savepoint()?;
        children_where(&conn, parent, "t.planning_deleted_at IS NULL")
    }

    /// How many Tasks in a Wave's subtree are open, in one statement.
    pub fn open_task_count(&self, wave_id: &WaveId) -> StoreResult<u32> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let open = super::durable::task_open_sql("t");
        let scope = task_wave_scope("?1");
        Ok(conn.query_row(
            &format!("SELECT count(*) FROM tasks t WHERE {scope} AND {open} AND {TASK_VISIBLE}"),
            [wave_id.as_str()],
            |row| row.get(0),
        )?)
    }

    pub fn task_tracker_cursor(&self, task_id: &WorkId) -> StoreResult<Option<TaskTrackerCursor>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.query_row(
            "SELECT task_id, last_revision, last_title, last_description,
                    last_success_at, degraded_reason, updated_at
             FROM task_linear_observations WHERE task_id=?1",
            params![task_id.as_str()],
            map_task_tracker_cursor_row,
        )
        .optional()
        .map_err(StoreError::from)
    }

    /// Persist one Linear observation as Task direction, atomically. Exactly-once
    /// comments are imported on the first read and deduplicated by revision.
    /// Issue revisions guard definition changes independently of comments.
    pub fn apply_tracker_event_prepared(
        &self,
        task_id: &WorkId,
        event: &crate::planning::TrackerEvent,
        observed_at: OffsetDateTime,
        tracker: Option<crate::planning_sync::TrackerKind>,
        machine_names: &std::collections::HashMap<loopflow_model::durable::MachineId, String>,
    ) -> StoreResult<TrackerEventOutcome> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        let existing = transaction
            .query_row(
                "SELECT last_revision, last_title, last_description
                 FROM task_linear_observations WHERE task_id=?1",
                params![task_id.as_str()],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()?;

        let observed_at = observed_at.unix_timestamp();
        let mut follow_ups_created = Vec::new();
        for comment in &event.comments {
            let Some(author) = super::task_comments::ingest_task_comment(
                &transaction,
                task_id,
                comment,
                machine_names,
            )?
            else {
                continue;
            };
            if let Some(id) =
                ingest_linear_comment(&transaction, task_id, comment, &author, observed_at)?
            {
                follow_ups_created.push(id);
            }
        }
        super::task_ownership::reassert_in(
            &transaction,
            std::slice::from_ref(task_id),
            tracker.is_some(),
            tracker,
        )?;

        let Some((last_revision, last_title, last_description)) = existing else {
            // Baseline the definition; existing comments were imported above.
            transaction.execute(
                "INSERT INTO task_linear_observations (
                    task_id, last_revision, last_title, last_description,
                    last_success_at, degraded_reason, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?5)",
                params![
                    task_id.as_str(),
                    event.revision,
                    event.title,
                    event.description,
                    observed_at,
                ],
            )?;
            transaction.commit()?;
            return Ok(TrackerEventOutcome {
                baselined: true,
                content_steer_applied: false,
                follow_ups_created,
            });
        };

        // Monotonic guard: an out-of-order response older than what we have
        // carries stale content, so drop it rather than let it revert direction.
        if event.revision.as_str() < last_revision.as_str() {
            transaction.commit()?;
            return Ok(TrackerEventOutcome {
                baselined: false,
                content_steer_applied: false,
                follow_ups_created,
            });
        }

        let content_steer_applied =
            last_title != event.title || last_description != event.description;
        if content_steer_applied {
            let text = format!(
                "The linked planning task was edited; use this current definition.\n\n\
                 Title: {}\n\n{}",
                event.title, event.description,
            );
            SteerOwner::Task(task_id.clone()).save(
                &transaction,
                &format!("task-definition:{task_id}"),
                &event.revision,
                &Author::User,
                SteerMessage::unkeyed(&text, SteerDeliveryMode::Immediate),
            )?;
        }

        transaction.execute(
            "UPDATE task_linear_observations
             SET last_revision=?2, last_title=?3, last_description=?4,
                 last_success_at=?5, degraded_reason=NULL, updated_at=?5
             WHERE task_id=?1",
            params![
                task_id.as_str(),
                event.revision,
                event.title,
                event.description,
                observed_at,
            ],
        )?;
        transaction.commit()?;
        Ok(TrackerEventOutcome {
            baselined: false,
            content_steer_applied,
            follow_ups_created,
        })
    }

    /// Record that the latest event failed, without moving the cursor. A
    /// Task with no baseline yet has no row to mark, which is fine — status
    /// then simply shows no event.
    pub fn mark_task_linear_degraded(&self, task_id: &WorkId, reason: &str) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "UPDATE task_linear_observations SET degraded_reason=?2, updated_at=?3
             WHERE task_id=?1",
            params![task_id.as_str(), reason, now_unix()],
        )?;
        Ok(())
    }

    pub fn append_task_event(
        &self,
        task_id: &WorkId,
        kind: &TaskEventKind,
    ) -> StoreResult<TaskEvent> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let event = insert_task_event_in(&transaction, task_id, kind)?;
        transaction.commit()?;
        Ok(event)
    }

    /// Whether the latest checkout finished placement, including older PR-backed checkouts.
    pub fn task_checkout_ready(&self, task: &WorkId) -> StoreResult<bool> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        task_checkout_ready_in(&conn, task)
    }

    pub fn task_events_after(&self, task_id: &WorkId, cursor: i64) -> StoreResult<Vec<TaskEvent>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        task_events_after_in(&conn, task_id, cursor)
    }

    pub fn task_event(&self, task_id: &WorkId, event_id: i64) -> StoreResult<Option<TaskEvent>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.query_row(
            "SELECT id, task_id, kind_json, created_at
             FROM task_events WHERE task_id = ?1 AND id = ?2",
            params![task_id.as_str(), event_id],
            map_task_event_row,
        )
        .optional()
        .map_err(StoreError::from)
    }

    /// When this Task last appended a durable event. This is the progress
    /// signal the body observation reads: a live body that has written nothing to
    /// its event log past the stall deadline is stalled, not working. `None` means
    /// no events yet (the status change is the only progress the caller can use).
    pub fn latest_task_event_at(&self, task_id: &WorkId) -> StoreResult<Option<OffsetDateTime>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let seconds: Option<i64> = conn.query_row(
            "SELECT MAX(created_at) FROM task_events WHERE task_id = ?1",
            params![task_id.as_str()],
            |row| row.get(0),
        )?;
        Ok(seconds.map(crate::rows::unix_to_datetime))
    }

    /// The newest `limit` events, newest first. Recovery reads a bounded window
    /// rather than the whole log: a long-lived Task accumulates thousands of
    /// events, and the attempt count only ever looks at the recent tail.
    pub fn recent_task_events(&self, task_id: &WorkId, limit: u32) -> StoreResult<Vec<TaskEvent>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut statement = conn.prepare_cached(
            "SELECT id, task_id, kind_json, created_at
             FROM task_events WHERE task_id = ?1 ORDER BY id DESC LIMIT ?2",
        )?;
        let rows = statement.query_map(params![task_id.as_str(), limit], map_task_event_row)?;
        let mut events = Vec::new();
        for row in rows {
            events.push(row?);
        }
        Ok(events)
    }

    pub fn latest_task_event(&self, task_id: &WorkId) -> StoreResult<Option<TaskEvent>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.query_row(
            "SELECT id, task_id, kind_json, created_at
             FROM task_events WHERE task_id = ?1 ORDER BY id DESC LIMIT 1",
            params![task_id.as_str()],
            map_task_event_row,
        )
        .optional()
        .map_err(StoreError::from)
    }

    // Projects group a Wave's Tasks and deliberately own no worktree.

    /// Save `project` as the store holds it, the Wave's own Project included;
    /// nothing is queued for the tracker. Fixtures seed saved Projects this way.
    #[cfg(any(test, feature = "test-support"))]
    pub fn insert_project(&self, project: &Project) -> StoreResult<()> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        planning_write::create(
            &transaction,
            "",
            &crate::work::edit::WorkEdit::for_target(
                project.id.as_str(),
                &[
                    Edit::ProjectWave((&project.wave_id).into()),
                    Edit::ProjectLinearId(
                        project.tracker_id.as_ref().map(|id| id.as_str().to_owned()),
                    ),
                    Edit::ProjectSlug(Some(project.slug.clone())),
                    Edit::ProjectName(Some(project.name.clone())),
                    Edit::ProjectSummary(project.summary.clone()),
                    Edit::ProjectDescription(Some(project.description.clone())),
                    Edit::ProjectStatus(project.status),
                ],
            ),
            crate::sqlite::planning_write::WriteOrigin::Tracker,
        )?;
        transaction.execute(
            "UPDATE projects SET pm_snapshot_synced_at=?2,created_at=?3,updated_at=?4 WHERE id=?1",
            params![
                project.id.as_str(),
                project.tracker_synced_at,
                project.created_at.unix_timestamp(),
                project.updated_at.unix_timestamp()
            ],
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub fn project(&self, project_id: &ProjectId) -> StoreResult<Option<Project>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(project_in(&conn, project_id).optional()?)
    }

    pub fn project_by_tracker_id(&self, external: &str) -> StoreResult<Option<Project>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let project = conn
            .prepare_cached(&format!(
                "{PROJECT_COLUMNS} WHERE p.wave_id=(
                     SELECT l.work_id FROM repository_plans r
                     CROSS JOIN work_links l ON l.repo_id=r.id JOIN tasks w ON w.id=l.work_id
                     WHERE l.external_id=?1 AND l.domain='tracker' AND l.external_kind='project'
                       AND l.unlinked_at IS NULL AND w.abandoned_at IS NULL AND r.selected=1
                 )"
            ))?
            .query_row(
                [loopflow_model::id::canonical_uuid(external)],
                map_project_row,
            )
            .optional()?;
        Ok(project)
    }

    /// Tracker actions compare membership by local Project ID (even after retirement)
    /// or, for a Project never linked here, by the observed ID.
    pub fn observed_project(
        &self,
        repo: &str,
        tracker: crate::planning_sync::TrackerKind,
        external: &str,
    ) -> StoreResult<crate::planning::rules::ObservedProject> {
        use crate::planning::rules::ObservedProject;
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut query = conn.prepare_cached(
            "SELECT l.work_id FROM repository_plans r JOIN work_links l ON l.repo_id=r.id
             WHERE r.repo=?1 AND r.selected=1 AND l.provider=?2 AND l.external_id=?3
               AND l.domain='tracker' AND l.external_kind='project' AND l.unlinked_at IS NULL",
        )?;
        let work = query
            .query_row(
                params![
                    repo,
                    tracker.as_str(),
                    loopflow_model::id::canonical_uuid(external)
                ],
                |row| row.get(0),
            )
            .optional()?;
        Ok(work
            .map(ObservedProject::Work)
            .unwrap_or_else(|| ObservedProject::Unlinked(external.to_owned())))
    }

    /// The Wave's Project, which its Tasks are in; for a Wave whose Project
    /// row is not recorded yet, the id that Project is made with.
    pub fn wave_project(&self, wave: &WaveId) -> StoreResult<ProjectId> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(held_wave_project_in(&conn, wave)?.unwrap_or_else(|| ProjectId::for_wave(wave)))
    }

    /// The Wave's Project record, once one has been made.
    pub fn project_of_wave(&self, wave: &WaveId) -> StoreResult<Option<Project>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut query = conn.prepare_cached(&format!("{PROJECT_COLUMNS} WHERE wave_id=?1"))?;
        Ok(query.query_row([wave], map_project_row).optional()?)
    }

    pub fn list_projects(&self) -> StoreResult<Vec<Project>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut statement = conn.prepare(&format!("{PROJECT_COLUMNS} ORDER BY wave_id"))?;
        let projects = statement
            .query_map([], map_project_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(projects)
    }
}

fn validate_task(task: &Task) -> StoreResult<()> {
    task.validate()
        .map_err(|error| StoreError::InvalidData(error.to_string()))
}

fn resolve_current_task(key: &str, mut tasks: Vec<Task>) -> StoreResult<Option<Task>> {
    if tasks.len() > 1 {
        return Err(StoreError::InvalidData(format!(
            "multiple stable Tasks resolve to {key:?}"
        )));
    }
    Ok(tasks.pop())
}

fn validate_placement_pr(task: &Task, pr: &TaskPr) -> StoreResult<()> {
    validate_task_pr(pr)?;
    if pr.task_id != task.id || !pr.is_active() {
        return Err(StoreError::InvalidData(
            "Task placement requires its own active PR".to_string(),
        ));
    }
    Ok(())
}

pub(super) fn require_task_not_deleted(conn: &Connection, task: &Task) -> StoreResult<()> {
    if task_deleted_on(conn, task)? {
        return Err(StoreError::InvalidAuthority(format!(
            "Task {} was deleted; create a new Task",
            task.identifier
        )));
    }
    Ok(())
}

/// Saved planning admits work without acquisition. Retained contrary provider
/// evidence still applies; missing inventory cannot erase the saved Task.
pub(super) fn require_task_planning(conn: &Connection, task: &Task) -> StoreResult<()> {
    super::work_tree::require_selected_plan_in(conn, &task.id)?;
    require_task_planning_identity(conn, task)?;
    let state: Option<String> = conn.query_row(
        "SELECT planning_state FROM tasks WHERE id=?1",
        [task.id.as_str()],
        |row| row.get(0),
    )?;
    // Upstream cancellation stops a Task that hasn't set out; one under way keeps going.
    if crate::planning::terminal_reason(state.as_deref()).is_some() && !under_way(conn, task)? {
        return Err(StoreError::InvalidAuthority(
            "terminal planning state cannot start work; its execution history is preserved".into(),
        ));
    }
    Ok(())
}

/// Open and past its Graph's `start`.
fn under_way(conn: &Connection, task: &Task) -> StoreResult<bool> {
    Ok(!matches!(
        super::durable::task_state_in(conn, &task.id)?,
        TaskState::Done | TaskState::Abandoned
    ) && conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM primary_runs WHERE task_id=?1 \
             AND NOT (step='start' AND lf_process_id IS NULL))",
        [task.id.as_str()],
        |row| row.get(0),
    )?)
}

/// Planning ownership remains relevant when finishing already completed work.
pub(super) fn require_task_planning_identity(conn: &Connection, task: &Task) -> StoreResult<()> {
    require_task_not_deleted(conn, task)?;
    if matches!(
        task_tracker_state_in(conn, task, false)?.state,
        PlanningState::Invalid | PlanningState::Removed
    ) {
        return Err(StoreError::InvalidAuthority(format!(
            "Task planning has invalid ownership, invalidation or removal evidence; run `lf work link sync {}`",
            task.identifier
        )));
    }
    Ok(())
}

// Read only the retained facts that affect admission. Content belongs to Work;
// an unrelated malformed provider content field cannot erase membership or age.
fn task_tracker_state_in(
    conn: &Connection,
    task: &Task,
    allow_pending_membership: bool,
) -> StoreResult<crate::TrackerState> {
    tracker_states_in(conn, &[task], allow_pending_membership)?
        .remove(&task.id)
        .ok_or(StoreError::NotFound)
}

/// Each Task's tracker state, in one statement.
pub(super) fn tracker_states_in(
    conn: &Connection,
    tasks: &[&Task],
    allow_pending_membership: bool,
) -> StoreResult<HashMap<WorkId, crate::TrackerState>> {
    let ids = ids_json(tasks.iter().map(|task| task.id.as_str()));
    let linear: std::collections::HashSet<&WorkId> = tasks
        .iter()
        .filter(|task| task.tracker_id.is_some())
        .map(|task| &task.id)
        .collect();
    let link = crate::work::ancestry::inherited_project_link("t.id", "i.tracker");
    let local_area = crate::work::ancestry::nearest_area("t.id");
    let mut statement = conn.prepare_cached(&format!(
            "SELECT t.id,i.observed_at,
         COALESCE(i.needs_refresh,0) OR COALESCE(observed.archived,0)
         OR COALESCE(parent.archived,0)
         OR CASE WHEN i.id IS NULL THEN 0 ELSE
             -- A pending membership move is sent last, so it wins over the
             -- observed Project and its team until delivery.
             (NOT (?2 AND EXISTS(
                 SELECT 1 FROM tracker_actions e WHERE e.task_id=t.id AND e.subject='task_project'
                 AND e.kind='field' AND e.phase IN ('queued','sent')))
              AND ((area.abandoned_at IS NULL AND i.project_id IS NOT binding.external_id)
                   OR CASE WHEN parent.id IS NOT NULL AND i.team_id IS NOT NULL THEN
                          NOT EXISTS(SELECT 1 FROM json_each(
                              CASE WHEN json_valid(parent.team_ids) THEN parent.team_ids END
                          ) WHERE value=i.team_id)
                      ELSE 0 END))
             OR NOT i.project_id_observed OR i.claimed_project_id IS NOT i.project_id
             OR CASE WHEN observed.id IS NULL THEN 0
                WHEN NOT json_valid(observed.team_ids) THEN 1
                WHEN json_type(observed.team_ids) IS NOT 'array' THEN 1
                ELSE NOT EXISTS(SELECT 1 FROM json_each(observed.team_ids)
                                WHERE value=i.team_id) END
             END,
         t.planning_deleted_at IS NOT NULL OR COALESCE(changes.removed,0),
         changes.issue_id IS NOT NULL
         FROM tasks t JOIN repository_plans w ON w.id=t.repository_id
         LEFT JOIN tracker_items i ON i.repo=w.repo AND i.tracker IN ('linear','asana') AND i.id=t.external_issue_id
         LEFT JOIN work_links binding ON binding.id={link}
         LEFT JOIN tasks area ON area.id=COALESCE(binding.work_id,{local_area})
         LEFT JOIN tracker_projects parent ON (parent.repo,parent.tracker,parent.id)=(w.repo,binding.provider,binding.external_id)
         LEFT JOIN tracker_projects observed ON observed.repo=i.repo AND observed.tracker=i.tracker
                                       AND observed.id=i.project_id
         LEFT JOIN tracker_events changes ON changes.issue_id=t.external_issue_id
         WHERE t.id IN (SELECT value FROM json_each(?1))",
    ))?;
    let rows = statement.query_map(params![ids, allow_pending_membership], |row| {
        Ok((
            row.get::<_, WorkId>(0)?,
            row.get::<_, Option<i64>>(1)?,
            row.get::<_, bool>(2)?,
            row.get::<_, bool>(3)?,
            row.get::<_, bool>(4)?,
        ))
    })?;
    rows.map(|row| {
        let (id, observed_at, invalid, removed, changed) = row?;
        let state = if removed {
            PlanningState::Removed
        } else if invalid || (observed_at.is_none() && changed) {
            PlanningState::Invalid
        } else if observed_at.is_some() || !linear.contains(&id) {
            PlanningState::Available
        } else {
            PlanningState::Unavailable
        };
        Ok((
            id,
            crate::TrackerState {
                state,
                synced_at: observed_at,
            },
        ))
    })
    .collect()
}

/// IDs as the JSON array batch reads expand with `json_each(?1)`.
pub(super) fn ids_json<'a>(ids: impl IntoIterator<Item = &'a str>) -> String {
    serde_json::to_string(&ids.into_iter().collect::<Vec<_>>()).expect("string IDs serialize")
}

/// The receipt applies regardless of planning ownership.
fn task_deleted_on(conn: &Connection, task: &Task) -> StoreResult<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM tasks WHERE id=?1 AND planning_deleted_at IS NOT NULL)",
        [task.id.as_str()],
        |row| row.get(0),
    )?)
}

fn insert_task_row(conn: &Connection, task: &Task) -> StoreResult<()> {
    let repo: String = conn.query_row(
        "SELECT repo FROM repository_plans WHERE id=?1",
        [task.repository_id.as_str()],
        |row| row.get(0),
    )?;
    planning_write::create(
        conn,
        &repo,
        &crate::work::edit::WorkEdit::for_target(
            task.id.as_str(),
            &[
                Edit::TaskProject(task.project_id.as_ref().map(WorkId::from)),
                Edit::TaskParent(task.parent_task_id.clone()),
                Edit::TaskLinearId(task.tracker_id.as_ref().map(|id| id.as_str().to_owned())),
                Edit::TaskIdentifier(task.tracker_id.as_ref().map(|_| task.identifier.clone())),
                Edit::TaskTitle(Some(task.title.clone())),
                Edit::TaskDescription(
                    (!task.description.is_empty()).then(|| task.description.clone()),
                ),
                Edit::TaskRank(task.rank),
                Edit::TaskAssignee(task.assignee.clone()),
                Edit::TaskDueDate(task.due_date.clone()),
                Edit::Disposition(loopflow_model::plan::Disposition {
                    planning_state: task.state.clone(),
                    planning_completed: i64::from(task.state.as_deref() == Some("completed")),
                    planning_completed_at: task.completed_at.clone(),
                }),
            ],
        ),
        crate::sqlite::planning_write::WriteOrigin::Local,
    )?;
    conn.execute(
        "UPDATE tasks SET pm_snapshot_synced_at=?2,created_at=?3,updated_at=?4 WHERE id=?1",
        params![
            task.id.as_str(),
            task.tracker_synced_at,
            task.created_at.unix_timestamp(),
            task.updated_at.unix_timestamp()
        ],
    )?;
    write_task_checkout_in(conn, task)
}

/// Seed the Linear observation cursor from the planning directive, in the Task's
/// creation transaction, so the first observed edit becomes direction rather than
/// a baseline. The empty revision lets any Linear `updatedAt` advance the cursor.
fn seed_task_tracker_cursor(conn: &Connection, task: &Task) -> StoreResult<()> {
    conn.execute(
        "INSERT OR IGNORE INTO task_linear_observations (
            task_id, last_revision, last_title, last_description,
            last_success_at, degraded_reason, updated_at
         ) VALUES (?1, '', ?2, ?3, ?4, NULL, ?4)",
        params![task.id.as_str(), task.title, task.description, now_unix(),],
    )?;
    Ok(())
}

#[cfg(any(test, feature = "test-support"))]
fn validate_task_project(conn: &Connection, task: &Task) -> StoreResult<()> {
    let wave: Option<WaveId> = match &task.project_id {
        Some(project) => conn.query_row(
            "SELECT p.wave_id FROM projects p JOIN waves w ON w.id=p.wave_id JOIN repository_plans r ON r.repo=w.repo WHERE p.id=?1 AND r.id=?2",
            params![project.as_str(), task.repository_id.as_str()], |row| row.get(0),
        )?,
        None => None,
    };
    if wave != task.wave_id {
        return Err(StoreError::InvalidData(format!(
            "Task {} has inconsistent Project/Wave membership",
            task.id
        )));
    }
    Ok(())
}

pub(super) fn task_checkout_in(
    conn: &Connection,
    task: &WorkId,
) -> StoreResult<Option<TaskCheckout>> {
    let path: Option<String> = conn
        .query_row(
            "SELECT path FROM workspaces WHERE work_id=?1 AND ended_at IS NULL",
            [task.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    let Some(path) = path else {
        return Ok(None);
    };
    Ok(Some(TaskCheckout {
        task_id: task.clone(),
        issue_identifier: short_task_id(conn, task)?.ok_or(StoreError::NotFound)?,
        worktree: path.into(),
    }))
}

pub(super) const TASK_VISIBLE: &str =
    "t.planning_deleted_at IS NULL AND t.id<>t.repository_id AND t.short_name IS NULL";
/// Present locally known Linear identity, otherwise the shortest unique local hex prefix.
pub(super) fn short_task_id(conn: &Connection, id: &WorkId) -> StoreResult<Option<String>> {
    let mut query = conn.prepare_cached("SELECT issue_identifier FROM tasks WHERE id=?1")?;
    let identifier: Option<Option<String>> = query
        .query_row([id.as_str()], |row| row.get(0))
        .optional()?;
    identifier
        .map(|identifier| shorten_task_label(conn, id, identifier))
        .transpose()
}

pub(super) fn shorten_task_label(
    conn: &Connection,
    id: &WorkId,
    identifier: Option<String>,
) -> StoreResult<String> {
    if let Some(key) = identifier {
        return Ok(key);
    }
    Ok(short_task_prefixes(conn, [id])?
        .remove(id)
        .unwrap_or_else(|| id.to_string()))
}

/// Check collisions for a batch of unnamed, unlinked Tasks. Both spellings
/// share a prefix space, including Tasks outside the requested set.
pub(super) fn short_task_prefixes<'a>(
    conn: &Connection,
    ids: impl IntoIterator<Item = &'a WorkId>,
) -> StoreResult<HashMap<WorkId, String>> {
    let mut labels = HashMap::new();
    let mut ranges = Vec::new();
    for id in ids {
        if let Some(hex) = shortenable_hex(id.as_str()) {
            let prefix = &hex[..6];
            ranges.push((id, prefix.to_owned()));
            ranges.push((id, format!("task_{prefix}")));
            labels.insert(id.clone(), prefix.to_owned());
        }
    }
    if ranges.is_empty() {
        return Ok(labels);
    }
    let mut query = conn.prepare_cached(
        "SELECT value->>0, t.id FROM json_each(?1)
         CROSS JOIN tasks t ON t.id>=value->>1 AND t.id<(value->>1)||'~'
         WHERE t.id!=value->>0",
    )?;
    let mut rows = query.query([serde_json::to_string(&ranges)?])?;
    while let Some(row) = rows.next()? {
        let id: WorkId = row.get(0)?;
        let hex = work_hex(id.as_str());
        let other = work_hex(&row.get::<_, String>(1)?);
        let length = distinguishing_length(&hex, &other);
        if length > labels[&id].len() {
            labels.insert(id, hex[..length].to_owned());
        }
    }
    Ok(labels)
}

fn work_hex(id: &str) -> String {
    id.trim_start_matches("task_")
        .replace('-', "")
        .to_ascii_lowercase()
}

fn shortenable_hex(id: &str) -> Option<String> {
    let hex = work_hex(id);
    (hex.len() >= 6 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then_some(hex)
}

/// A collision needs one character beyond the shared prefix.
fn distinguishing_length(hex: &str, other: &str) -> usize {
    let shared = hex
        .bytes()
        .zip(other.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    (shared + 1).min(hex.len())
}

/// Every Task's short identifier, read in one statement for list reads.
#[derive(Debug)]
pub(super) struct TaskIdentifiers {
    issue_identifiers: HashMap<String, Option<String>>,
    by_prefix: HashMap<String, Vec<String>>,
}

impl TaskIdentifiers {
    pub(super) fn read(conn: &Connection) -> StoreResult<Self> {
        let mut statement =
            conn.prepare_cached("SELECT id,issue_identifier FROM tasks WHERE id<>repository_id")?;
        let issue_identifiers = statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<HashMap<String, _>>>()?;
        let mut by_prefix = HashMap::<String, Vec<String>>::new();
        for id in issue_identifiers.keys() {
            if let Some(hex) = shortenable_hex(id) {
                by_prefix.entry(hex[..6].to_string()).or_default().push(hex);
            }
        }
        Ok(Self {
            issue_identifiers,
            by_prefix,
        })
    }

    /// What `short_task_id` answers for `id`, without another statement.
    pub(super) fn short(&self, id: &WorkId) -> Option<String> {
        if let Some(key) = self.issue_identifiers.get(id.as_str())? {
            return Some(key.clone());
        }
        let Some(hex) = shortenable_hex(id.as_str()) else {
            return Some(id.to_string());
        };
        let length = self.by_prefix[&hex[..6]]
            .iter()
            .filter(|other| **other != hex)
            .map(|other| distinguishing_length(&hex, other))
            .max()
            .unwrap_or(6);
        Some(hex[..length].to_owned())
    }
}

pub(super) fn cached_short_task_id(
    conn: &Connection,
    labels: &mut HashMap<WorkId, Option<String>>,
    id: &WorkId,
) -> StoreResult<Option<String>> {
    if let Some(label) = labels.get(id) {
        return Ok(label.clone());
    }
    let label = short_task_id(conn, id)?;
    labels.insert(id.clone(), label.clone());
    Ok(label)
}

pub(super) static NEAREST_AREA: std::sync::LazyLock<String> =
    std::sync::LazyLock::new(|| crate::work::ancestry::nearest_released_wave("t.id"));

const TASK_JOINS: &str = "LEFT JOIN tasks parent ON parent.id=t.parent_task_id
    LEFT JOIN workspaces c ON c.work_id=t.id AND c.repo_id=t.repository_id AND c.ended_at IS NULL";
static TASK_COLUMNS: std::sync::LazyLock<String> =
    std::sync::LazyLock::new(|| format!("{} FROM tasks t {TASK_JOINS}", *TASK_SELECT));
static TASK_SELECT: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    format!("SELECT t.id,t.external_issue_id,
    t.issue_title, COALESCE(t.issue_description,''),
    {}, c.path, COALESCE(c.slug,''),
    t.created_at, t.updated_at, t.pm_snapshot_synced_at,
    COALESCE((SELECT json_object('state','pending','operation',
        CASE json_extract(e.value_json,'$.value.planning_state') WHEN 'completed' THEN 'complete_task' WHEN 'canceled' THEN 'cancel_task' ELSE 'reopen_task' END,
        'error',COALESCE(e.error,'Saved locally; pending planning synchronization'))
        FROM tracker_actions e WHERE e.task_id=t.id AND e.subject IS NULL AND e.kind='state'
            AND e.phase IN ('queued','sent') AND t.external_issue_id IS NOT NULL
        ORDER BY e.seq DESC LIMIT 1),
        json_object('state','current')),
    t.project_id, t.planning_revision, COALESCE(c.branch,''), COALESCE(c.base_commit,''), c.parent_pr_id,
    t.planning_rank,t.planning_assignee,t.planning_due_date,t.planning_state,t.planning_completed_at,t.repository_id,
    CASE WHEN parent.id<>t.repository_id AND parent.short_name IS NULL THEN parent.id END", *NEAREST_AREA)
});
/// Persist one Linear comment as a Steer exactly once. The insert
/// into `task_linear_ingested_comments` is the guard — the command is written
/// only when the comment revision is new to the ledger. Overlapping observations
/// cannot deliver it twice, and a local comment echo adds no direction.
fn ingest_linear_comment(
    conn: &rusqlite::Transaction<'_>,
    task: &WorkId,
    comment: &crate::planning::TrackerComment,
    author: &loopflow_model::comment::TaskCommentAuthor,
    observed_at: i64,
) -> StoreResult<Option<i64>> {
    use loopflow_model::comment::{comment_revision_id, is_direction_comment, render_comment};
    if !is_direction_comment(&comment.body, comment.author_id.as_deref()) {
        return Ok(None);
    }
    let task_id = task.as_str();
    let comment_id = comment_revision_id(&comment.id, comment.revision.as_deref());
    let (id, revision) = if let Some((id, revision)) = comment_id.split_once('@') {
        let prefix = format!("{id}@");
        let latest: Option<String> = conn.query_row(
            "SELECT MAX(comment_id) FROM task_linear_ingested_comments WHERE task_id=?1 AND substr(comment_id, 1, length(?2))=?2",
            params![task_id, prefix], |row| row.get(0),
        )?;
        if latest.is_some_and(|latest| latest > comment_id) {
            return Ok(None);
        }
        (id, revision)
    } else {
        (comment_id.as_str(), "local")
    };
    let inserted = conn.execute(
        "INSERT OR IGNORE INTO task_linear_ingested_comments
            (task_id, comment_id, ingested_at) VALUES (?1, ?2, ?3)",
        params![task_id, comment_id, observed_at],
    )?;
    if inserted == 0 {
        return Ok(None);
    }
    let own_echo: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM task_comments c JOIN tracker_actions e
         ON e.task_id=c.task_id AND e.subject=c.id AND e.kind='comment' WHERE c.id=?1 AND c.task_id=?2
         AND e.phase='confirmed'
         AND json_extract(e.value_json,'$.value.body')=c.body)",
        params![id, task_id], |row| row.get(0),
    )?;
    if own_echo {
        return Ok(None);
    }
    let text = render_comment(
        &comment.id,
        &comment.body,
        comment.author_id.as_deref(),
        comment.author_name.as_deref(),
    );
    let steer = SteerOwner::Task(task.clone()).save(
        conn,
        &format!("comment:{id}"),
        revision,
        &comment
            .author_name
            .clone()
            .map(Author::Named)
            .unwrap_or(Author::User),
        SteerMessage {
            sender_session: author.sender_session().as_ref(),
            ..SteerMessage::unkeyed(&text, SteerDeliveryMode::Immediate)
        },
    )?;
    Ok(Some(steer.sequence))
}

// Keep physical lookup, correspondence validation and record hydration in the
// caller's read snapshot. A concurrent mapping change cannot mix generations.
#[derive(Debug)]
pub struct TaskRepositoryScope {
    pub saved: Vec<(WorkId, String, Option<String>)>,
    pub matching: Vec<String>,
}

fn task_candidates_in(
    conn: &Connection,
    selector: &WorkSelector<'_>,
) -> StoreResult<Vec<(WorkId, String, Option<String>)>> {
    let mut statement = conn.prepare_cached(
        "WITH matched(id) AS (
             SELECT id FROM tasks WHERE id=?1
             UNION
             SELECT id FROM tasks WHERE external_issue_id=?3
             UNION
             SELECT id FROM tasks WHERE issue_identifier=?4
             UNION
             SELECT id FROM tasks WHERE id >= 'task_'||?2 AND id < 'task_'||?2||'~'
             UNION
             SELECT id FROM tasks WHERE id >= ?5 AND id < ?5||'~'
             UNION
             -- A Task created here is sent with its own uuid as the provider id.
             SELECT id FROM tasks WHERE id='task_'||replace(lower(?3),'-','')
         )
         SELECT t.id, COALESCE(t.issue_title, t.issue_identifier, t.id), w.repo
         FROM matched m
         CROSS JOIN tasks t ON t.id=m.id
         JOIN repository_plans w ON w.id=t.repository_id
         WHERE t.id<>t.repository_id
           AND (t.id=?1 OR t.short_name IS NULL OR t.external_issue_id IS NOT NULL
                    OR EXISTS(SELECT 1 FROM workspaces c WHERE c.work_id=t.id AND c.ended_at IS NULL))
         ORDER BY t.id",
    )?;
    let tasks = statement
        .query_map(
            params![
                selector.exact_id.as_ref(),
                selector.local_prefix,
                selector.external_id,
                selector.external_identifier,
                selector.uuid_prefix(),
            ],
            |row| {
                Ok((
                    row.get::<_, WorkId>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            },
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(tasks)
}

pub(super) fn resolve_task_id_in(
    conn: &Connection,
    issue: &str,
    repositories: Option<&[String]>,
    expected: Option<&[(WorkId, String, Option<String>)]>,
) -> StoreResult<Option<WorkId>> {
    let selector = WorkSelector::parse(issue);
    let mut tasks = task_candidates_in(conn, &selector)?;
    if expected.is_some_and(|expected| tasks != expected) {
        return Err(StoreError::Stale("Task identity candidates changed".into()));
    }
    if let Some(repositories) = repositories {
        tasks.retain(|(_, _, owner)| {
            owner
                .as_ref()
                .is_some_and(|owner| repositories.contains(owner))
        });
    }
    if let Some(exact) = &selector.exact_id {
        if let Some((id, _, _)) = tasks.iter().find(|(id, _, _)| id == exact) {
            return Ok(Some(id.clone()));
        }
    }
    unique_task_id(issue, tasks)
}

fn unique_task_id(
    issue: &str,
    mut tasks: Vec<(WorkId, String, Option<String>)>,
) -> StoreResult<Option<WorkId>> {
    if tasks.len() > 1 {
        let candidates = tasks
            .iter()
            .map(|(id, title, _)| format!("  {id} ({title})"))
            .collect::<Vec<_>>()
            .join("\n");
        return Err(StoreError::InvalidData(format!(
            "multiple stable Tasks resolve to {issue:?}; use a longer Task ID:\n{candidates}"
        )));
    }
    if let Some((id, _, _)) = tasks.pop() {
        return Ok(Some(id));
    }
    Ok(None)
}

pub(super) fn task_on(conn: &Connection, task_id: &WorkId) -> StoreResult<Option<Task>> {
    let mut query = conn.prepare_cached(&format!(
        "{cols} WHERE t.id=?1 AND t.repository_id IS NOT NULL",
        cols = *TASK_COLUMNS
    ))?;
    query
        .query_row([task_id.as_str()], |row| map_task_row(conn, row))
        .optional()
        .map_err(StoreError::from)
}

pub(super) fn invalid_column(
    index: usize,
    error: impl std::error::Error + Send + Sync + 'static,
) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(index, rusqlite::types::Type::Text, Box::new(error))
}

fn map_task_row(conn: &Connection, row: &rusqlite::Row<'_>) -> rusqlite::Result<Task> {
    let id = row.get::<_, WorkId>(0)?;
    let identifier = short_task_id(conn, &id)
        .map_err(|error| invalid_column(0, error))?
        .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
    map_task_columns(row, id, identifier)
}

/// A Task row whose identifier comes from the list's one identifier read.
fn map_listed_task_row(
    identifiers: &TaskIdentifiers,
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<Task> {
    let id = row.get::<_, WorkId>(0)?;
    let identifier = identifiers
        .short(&id)
        .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
    map_task_columns(row, id, identifier)
}

fn map_task_columns(
    row: &rusqlite::Row<'_>,
    id: WorkId,
    identifier: String,
) -> rusqlite::Result<Task> {
    Ok(Task {
        id,

        revision: row.get::<_, i64>(12)? as u64,
        tracker_id: row
            .get::<_, Option<String>>(1)?
            .map(LinearIssueId::from_raw),
        title: row
            .get::<_, Option<String>>(2)?
            .unwrap_or_else(|| identifier.clone()),
        identifier,
        description: row.get(3)?,
        tracker_synced_at: row.get(9)?,

        tracker_writeback: serde_json::from_str(&row.get::<_, String>(10)?)
            .map_err(|error| invalid_column(10, error))?,
        wave_id: row.get(4)?,
        project_id: row.get(11)?,
        parent_task_id: row.get(22)?,
        repository_id: row.get(21)?,
        worktree: row.get::<_, Option<String>>(5)?.map(PathBuf::from),
        workspace_slug: row.get(6)?,
        branch: row.get(13)?,
        base_commit: row.get(14)?,
        parent_pr_id: row.get::<_, Option<String>>(15)?.map(TaskPrId::from_raw),
        created_at: crate::rows::unix_to_datetime(row.get(7)?),
        updated_at: crate::rows::unix_to_datetime(row.get(8)?),
        rank: row.get(16)?,
        assignee: row.get(17)?,
        due_date: row.get(18)?,
        state: row.get(19)?,
        completed_at: row.get(20)?,
        // Runtime freshness is derived when reconciliation decides whether the
        // durable GitHub observation can be reused.
        observation: crate::work::task::Observation::NotRequired,
    })
}

fn map_task_tracker_cursor_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TaskTrackerCursor> {
    let last_success_at = OffsetDateTime::from_unix_timestamp(row.get::<_, i64>(4)?)
        .map_err(|error| invalid_column(4, error))?;
    let updated_at = OffsetDateTime::from_unix_timestamp(row.get::<_, i64>(6)?)
        .map_err(|error| invalid_column(6, error))?;
    Ok(TaskTrackerCursor {
        task_id: row.get(0)?,
        last_revision: row.get(1)?,
        last_title: row.get(2)?,
        last_description: row.get(3)?,
        last_success_at,
        degraded_reason: row.get(5)?,
        updated_at,
    })
}

pub(super) fn map_task_event_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TaskEvent> {
    let kind_json: String = row.get(2)?;
    let kind: TaskEventKind =
        serde_json::from_str(&kind_json).map_err(|error| invalid_column(2, error))?;
    Ok(TaskEvent {
        id: row.get(0)?,
        task_id: row.get(1)?,
        kind,
        created_at: crate::rows::unix_to_datetime(row.get(3)?),
    })
}

pub(super) fn task_events_after_in(
    conn: &Connection,
    task_id: &WorkId,
    cursor: i64,
) -> StoreResult<Vec<TaskEvent>> {
    let mut statement = conn.prepare_cached(
        "SELECT id, task_id, kind_json, created_at
         FROM task_events WHERE task_id=?1 AND id>?2 ORDER BY id",
    )?;
    let rows = statement.query_map(params![task_id.as_str(), cursor], map_task_event_row)?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(StoreError::from)
}

/// The Wave's one Project, made named for the Wave when it has none. Its id
/// comes from the Wave's, so Machines that each make it make the same record.
pub(crate) fn wave_project_in(conn: &Connection, wave: &WaveId) -> StoreResult<ProjectId> {
    if let Some(id) = held_wave_project_in(conn, wave)? {
        return Ok(id);
    }
    let name: String = conn.query_row("SELECT name FROM waves WHERE id=?1", [wave], |row| {
        row.get(0)
    })?;
    let id = ProjectId::for_wave(wave);
    planning_write::create(
        conn,
        "",
        &crate::work::edit::WorkEdit::for_target(
            id.as_str(),
            &[
                Edit::ProjectWave(wave.into()),
                Edit::ProjectSlug(Some(name.clone())),
                Edit::ProjectName(Some(name)),
                Edit::ProjectStatus(loopflow_model::plan::ProjectStatus::Started),
            ],
        ),
        planning_write::WriteOrigin::Local,
    )?;
    Ok(id)
}

pub(super) const PROJECT_BY_WAVE: &str = "SELECT id FROM projects WHERE wave_id=?1";

pub(crate) fn held_wave_project_in(
    conn: &Connection,
    wave: &WaveId,
) -> StoreResult<Option<ProjectId>> {
    Ok(conn
        .prepare_cached(PROJECT_BY_WAVE)?
        .query_row([wave], |row| row.get(0))
        .optional()?)
}

const PROJECT_COLUMNS: &str = "SELECT
    p.id, p.external_project_id, p.project_slug, p.project_name, p.description,
    p.wave_id, p.pm_snapshot_synced_at,
    p.created_at, p.updated_at, p.status, p.project_summary
    FROM projects p";
pub(crate) fn project_in(conn: &Connection, id: &ProjectId) -> rusqlite::Result<Project> {
    conn.prepare_cached(&format!("{PROJECT_COLUMNS} WHERE id=?1"))?
        .query_row([id.as_str()], map_project_row)
}

fn map_project_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Project> {
    Ok(Project {
        id: row.get(0)?,

        summary: row.get(10)?,
        tracker_id: row
            .get::<_, Option<String>>(1)?
            .map(LinearProjectId::from_raw),
        slug: row.get(2)?,
        name: row.get(3)?,
        description: row.get(4)?,
        tracker_synced_at: row.get(6)?,
        status: serde_json::from_value(serde_json::Value::String(row.get(9)?))
            .map_err(|error| invalid_column(9, error))?,

        wave_id: row.get(5)?,
        created_at: crate::rows::unix_to_datetime(row.get(7)?),
        updated_at: crate::rows::unix_to_datetime(row.get(8)?),
    })
}

pub(super) fn insert_task_event_in(
    conn: &Connection,
    task_id: &WorkId,
    kind: &TaskEventKind,
) -> StoreResult<TaskEvent> {
    let created_at = now_unix();
    if conn.execute(
        "INSERT INTO task_events (task_id, kind_json, created_at)
         SELECT id,?2,?3 FROM tasks WHERE id=?1",
        params![task_id.as_str(), serde_json::to_string(kind)?, created_at],
    )? == 0
    {
        return Err(StoreError::NotFound);
    }
    let event_id = conn.last_insert_rowid();
    Ok(TaskEvent {
        id: event_id,
        task_id: task_id.clone(),
        kind: kind.clone(),
        created_at: crate::rows::unix_to_datetime(created_at),
    })
}

pub(super) fn open_task_children_where() -> String {
    format!(
        "{} AND t.planning_deleted_at IS NULL",
        super::durable::task_open_sql("t")
    )
}

pub(super) fn open_task_child_count(conn: &Connection, task: &WorkId) -> StoreResult<u32> {
    Ok(conn.query_row(
        &format!(
            "SELECT COUNT(*) FROM tasks t WHERE t.parent_task_id=?1 AND {}",
            open_task_children_where()
        ),
        [task.as_str()],
        |row| row.get(0),
    )?)
}

/// Read only IDs while holding the write lock. Moving a child keeps its
/// subtree intact, so only abandonment needs to descend beyond direct children.
fn check_completion_children(
    conn: &Connection,
    parent: &WorkId,
    choice: Option<&ChildChoice>,
) -> StoreResult<bool> {
    let Some(ChildChoice {
        policy,
        seen: Some(seen),
    }) = choice
    else {
        return Ok(open_task_child_count(conn, parent)? > 0);
    };
    let seen: HashSet<_> = seen.iter().collect();
    let mut statement = conn.prepare_cached(&format!(
        "WITH RECURSIVE affected(id) AS (
           SELECT t.id FROM tasks t WHERE t.parent_task_id=?1 AND {open}
           UNION ALL
           SELECT t.id FROM affected a JOIN tasks t ON t.parent_task_id=a.id
           WHERE ?2 AND {open}
         ) SELECT id FROM affected",
        open = open_task_children_where()
    ))?;
    let mut rows = statement.query(params![parent.as_str(), *policy == ChildPolicy::Abandon])?;
    let mut open = false;
    while let Some(row) = rows.next()? {
        open = true;
        if !seen.contains(&row.get::<_, WorkId>(0)?) {
            return Err(StoreError::OpenChildren(format!(
                "{} has open children that were not shown. Look again and choose.",
                super::work_tree::label(conn, parent)?
            )));
        }
    }
    Ok(open)
}

fn unpublished_pr(pr: Option<&TaskPr>) -> Option<&TaskPrId> {
    pr.filter(|pr| pr.phase() == PrPhase::Working)
        .map(|pr| &pr.id)
}

fn stacked_completion_refusal(conn: &Connection, pr: &TaskPrId) -> StoreResult<Option<String>> {
    let stacked: Option<String> = conn
        .query_row(
            &format!(
                "SELECT COALESCE(t.issue_identifier,t.id) FROM workspaces w
                 JOIN tasks t ON t.id=w.work_id
                 WHERE w.parent_pr_id=?1 AND w.ended_at IS NULL AND {} LIMIT 1",
                open_task_children_where()
            ),
            [pr.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(stacked.map(|id| {
        format!(
            "{id} is stacked on this Task; run `lf sync main` in its Workspace \
             or publish and merge this Task's PR"
        )
    }))
}

fn completion_blocker(conn: &Connection, task: &WorkId) -> StoreResult<Option<String>> {
    let pr = active_task_pr_on(conn, task)?;
    if pr.as_ref().is_some_and(TaskPr::blocks_completion) {
        return Ok(Some("Task requires a verified merge".into()));
    }
    match unpublished_pr(pr.as_ref()) {
        Some(id) => stacked_completion_refusal(conn, id),
        None => Ok(None),
    }
}

fn require_delivery(conn: &Connection, task: &WorkId) -> StoreResult<()> {
    if let Some(reason) = completion_blocker(conn, task)? {
        return Err(StoreError::InvalidAuthority(reason));
    }
    Ok(())
}

fn completion_request(conn: &Connection, task: &WorkId) -> StoreResult<(Option<i64>, bool)> {
    Ok(conn.query_row(
        &format!(
            "SELECT r.completion_request,{} FROM tasks t
             LEFT JOIN work_local r ON r.work_id=t.id WHERE t.id=?1",
            super::durable::task_open_sql("t")
        ),
        [task.as_str()],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?)
}

pub(super) fn request_completion_in(
    conn: &Connection,
    task: &WorkId,
    note: Option<&str>,
) -> StoreResult<Option<i64>> {
    let (pending, open) = completion_request(conn, task)?;
    if !open || open_task_child_count(conn, task)? > 0 {
        return Ok(None);
    }
    if let Some(request) = pending {
        super::work_local::set_completion_error_in(conn, task, request, None)?;
        return Ok(pending);
    }
    let event = TaskEventKind::CompletionRequested {
        reason: note.map(str::to_string),
    };
    insert_task_event_in(conn, task, &event)?;
    let request = conn.last_insert_rowid();
    super::work_local::request_completion_in(conn, task, request)?;
    Ok(Some(request))
}

fn record_task_completion(conn: &Connection, task: &WorkId, note: Option<&str>) -> StoreResult<()> {
    super::task_pause::require_settled_in(conn, task)?;
    super::task_state::decide_in(conn, task, "completed")?;
    insert_task_event_in(
        conn,
        task,
        &TaskEventKind::Completed {
            summary: note.map_or_else(
                || "Task completed".into(),
                |note| format!("Task completed: {note}"),
            ),
        },
    )?;
    super::task_summaries::write_in(conn, task, super::task_summaries::TaskEnd::Done)
}

/// The Tasks filed from `parent` that `filter` admits, in filing order.
fn children_where(conn: &Connection, parent: &WorkId, filter: &str) -> StoreResult<Vec<Task>> {
    let mut statement = conn.prepare_cached(&format!(
        "{cols} WHERE t.parent_task_id=?1 AND {filter} ORDER BY t.created_at,t.rowid",
        cols = *TASK_COLUMNS
    ))?;
    // A few rows: each reads its own identifier, not every Task's.
    let children = statement
        .query_map([parent.as_str()], |row| map_task_row(conn, row))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(children)
}

fn checked_child_policy(
    conn: &Connection,
    parent: &WorkId,
    choice: Option<&ChildChoice>,
) -> StoreResult<Option<ChildPolicy>> {
    if !check_completion_children(conn, parent, choice)? {
        return Ok(None);
    }
    let Some(choice) = choice else {
        return Err(StoreError::OpenChildren(format!(
            "{} has open children; pass --children rehome or --children abandon",
            super::work_tree::label(conn, parent)?
        )));
    };
    Ok(Some(choice.policy))
}

fn settle_children_in(
    conn: &Connection,
    parent: &WorkId,
    policy: Option<ChildPolicy>,
    reason: &str,
) -> StoreResult<ParentCompletion> {
    match policy {
        None => Ok(ParentCompletion::default()),
        Some(ChildPolicy::Abandon) => Ok(ParentCompletion {
            children: complete_children(conn, parent, reason)?,
            rehomed_to: None,
        }),
        Some(ChildPolicy::Rehome) => rehome_children(conn, parent),
    }
}

/// Completing a Task means one thing by any path: a child closed here, done
/// or abandoned, settles its own children by the same rule.
fn complete_children(
    conn: &Connection,
    parent: &WorkId,
    reason: &str,
) -> StoreResult<Vec<ChildCompletion>> {
    let children = children_where(conn, parent, &open_task_children_where())?;
    let mut completions = Vec::with_capacity(children.len());
    for task in children {
        let pr = active_task_pr_on(conn, &task.id)?;
        let step = parked_step(conn, &task.id)?;
        let outcome = if merged(pr.as_ref()) {
            record_task_completion(conn, &task.id, None)?;
            ChildOutcome::Done
        } else {
            super::durable::abandon_task_in(conn, &task.id, reason, now_unix())?;
            ChildOutcome::Abandoned
        };
        let children = complete_children(conn, &task.id, reason)?;
        completions.push(ChildCompletion {
            task,
            outcome,
            pr,
            step,
            children,
        });
    }
    completions.sort_by_key(|child| child.outcome);
    Ok(completions)
}

/// Rehoming moves only direct children; each brings its own subtree along.
/// Closed children keep their link as history.
fn rehome_children(conn: &Connection, parent: &WorkId) -> StoreResult<ParentCompletion> {
    let open = children_where(conn, parent, &open_task_children_where())?;
    if open.is_empty() {
        return Ok(ParentCompletion::default());
    }
    let destination = rehome_destination_in(conn, parent, &HashSet::new())?;
    let parent_id = destination
        .clone()
        .unwrap_or_else(|| WorkId::from(&open[0].repository_id));
    let mut children = Vec::with_capacity(open.len());
    for child in open {
        place_work_child(conn, &child.id, &parent_id)?;
        children.push(ChildCompletion {
            pr: None,
            step: None,
            task: task_on(conn, &child.id)?.ok_or(StoreError::NotFound)?,
            outcome: ChildOutcome::Rehomed,
            children: Vec::new(),
        });
    }
    Ok(ParentCompletion {
        children,
        rehomed_to: destination,
    })
}

fn place_work_child(conn: &Connection, child: &WorkId, destination: &WorkId) -> StoreResult<()> {
    let tracker = super::tracker_actions::owner_tracker(
        conn,
        &super::tracker_actions::ActionOwner::Task(child.clone()),
    )?;
    super::work_records::save_work(
        conn,
        child,
        &[loopflow_model::plan::PlanField::Parent(Some(
            destination.clone(),
        ))],
        tracker,
    )
}

/// Follow visible parents past closed Tasks, stopping where the tree ends.
fn rehome_destination_in(
    conn: &Connection,
    parent: &WorkId,
    skipping: &HashSet<WorkId>,
) -> StoreResult<Option<WorkId>> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT t.id, {} FROM tasks child JOIN tasks t ON t.id=child.parent_task_id
         WHERE child.id=?1 AND t.id<>t.repository_id AND t.planning_deleted_at IS NULL",
        super::durable::task_open_sql("t")
    ))?;
    let mut current = parent.clone();
    // Parent links never form a cycle: `parent_refusal` refuses one.
    while let Some((ancestor, open)) = statement
        .query_row([current.as_str()], |row| {
            Ok((row.get::<_, WorkId>(0)?, row.get::<_, bool>(1)?))
        })
        .optional()?
    {
        current = ancestor;
        if open && !skipping.contains(&current) {
            return Ok(Some(current));
        }
    }
    Ok(None)
}

/// Only IDs are needed below the direct children. A selected child answers
/// for its own subtree and stays outside `seen` if its write fails.
fn preview_children(
    query: &mut rusqlite::Statement<'_>,
    parent: &WorkId,
    selected: &HashSet<WorkId>,
) -> StoreResult<Vec<WorkId>> {
    let mut children = Vec::new();
    for id in query.query_map([parent], |row| row.get::<_, WorkId>(0))? {
        let id = id?;
        if !selected.contains(&id) {
            children.push(id);
        }
    }
    Ok(children)
}

fn preview_descendants(
    query: &mut rusqlite::Statement<'_>,
    children: &[WorkId],
    selected: &HashSet<WorkId>,
    descendants: &mut Vec<WorkId>,
) -> StoreResult<()> {
    for id in children {
        descendants.push(id.clone());
        let next = preview_children(query, id, selected)?;
        preview_descendants(query, &next, selected, descendants)?;
    }
    Ok(())
}

fn open_descendants_in(conn: &Connection, parent: &WorkId) -> StoreResult<Vec<OpenDescendant>> {
    children_where(conn, parent, &open_task_children_where())?
        .into_iter()
        .map(|task| {
            Ok(OpenDescendant {
                state: super::durable::task_state_in(conn, &task.id)?,
                pr: active_task_pr_on(conn, &task.id)?,
                step: parked_step(conn, &task.id)?,
                children: open_descendants_in(conn, &task.id)?,
                task,
            })
        })
        .collect()
}

/// The step a Task's Graph stands at between runs.
fn parked_step(conn: &Connection, task: &WorkId) -> StoreResult<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT step FROM primary_runs WHERE task_id=?1 AND run_start IS NULL",
            [task.as_str()],
            |row| row.get(0),
        )
        .optional()?)
}

pub(super) fn tasks_in(conn: &Connection, wave_id: Option<&WaveId>) -> StoreResult<Vec<Task>> {
    // This inventory is the area's own board, including descendants of its
    // Tasks. The open and closed summaries span nested areas too.
    let filter = if wave_id.is_some() {
        let placement = crate::work::ancestry::placement_subtree("?1", "NULL");
        format!("t.id IN ({placement} SELECT id FROM placement)")
    } else {
        "?1 IS NULL".into()
    };
    list_tasks_in(
        conn,
        wave_id.map(WaveId::as_str),
        &format!("{filter} AND {TASK_VISIBLE}"),
    )
}

pub(super) fn task_wave_scope(parameter: &str) -> String {
    let subtree = crate::work::ancestry::wave_work_subtree(parameter);
    format!("t.id IN (SELECT id FROM ({subtree}) WHERE is_task)")
}

fn list_tasks_in(
    conn: &Connection,
    scope: Option<&str>,
    condition: &str,
) -> StoreResult<Vec<Task>> {
    let query = format!(
        "{cols} WHERE ({condition}) ORDER BY t.updated_at DESC",
        cols = *TASK_COLUMNS
    );
    let identifiers = TaskIdentifiers::read(conn)?;
    let mut statement = conn.prepare(&query)?;
    let rows = statement.query_map([scope], |row| map_listed_task_row(&identifiers, row))?;
    rows.collect::<rusqlite::Result<_>>()
        .map_err(StoreError::from)
}

#[cfg(any(test, feature = "test-support"))]
impl SqliteStore {
    pub fn seed_open_child(&self, parent: &Task, identifier: &str) -> WorkId {
        let child = Task {
            id: WorkId::new(),
            identifier: identifier.into(),
            tracker_id: None,
            parent_task_id: Some(parent.id.clone()),
            ..parent.clone()
        };
        self.seed_unplaced_task(&child);
        child.id
    }

    pub fn seed_unplaced_task(&self, task: &Task) {
        let mut task = task.clone();
        task.worktree = None;
        task.workspace_slug.clear();
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction().unwrap();
        insert_task_row(&tx, &task).unwrap();
        tx.commit().unwrap();
    }

    pub fn seed_task(
        &self,
        task: &Task,
        pr: &TaskPr,
        me: Option<&super::task_ownership::OwnershipFacts>,
    ) -> StoreResult<Task> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        validate_task(task)?;
        validate_task_project(&tx, task)?;
        if task_on(&tx, &task.id)?.is_none() {
            insert_task_row(&tx, task)?;
        } else {
            write_task_checkout_in(&tx, task)?;
        }
        insert_task_pr(&tx, pr)?;
        // A seeded checkout is placed work, which claims the Task like `place_task`.
        if let Some(me) = me {
            super::task_ownership::claim_in(&tx, &task.id, me)?;
        }
        seed_task_tracker_cursor(&tx, task)?;
        let saved = task_on(&tx, &task.id)?.ok_or(StoreError::NotFound)?;
        tx.commit()?;
        Ok(saved)
    }
}

#[cfg(test)]
mod local_planning_tests {

    use rusqlite::params;

    use loopflow_model::durable::ProjectId;
    use loopflow_model::id::{WaveId, WorkId};

    #[test]
    fn task_list_rejects_a_malformed_saved_id() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("db")).unwrap();
        let repository = crate::test_fixture::repository(&store, "/invalid-id");
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO tasks(id,repository_id,issue_title,created_at,updated_at)
             VALUES ('LOO-1',?1,'Invalid',1,1)",
                [repository.as_str()],
            )
            .unwrap();
        assert!(matches!(
            store.list_tasks(None),
            Err(crate::StoreError::Sqlite(
                rusqlite::Error::FromSqlConversionFailure(..)
            ))
        ));
    }

    #[test]
    fn task_list_keeps_labels_by_saved_id_not_normalized_uuid() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("db")).unwrap();
        let repository = crate::test_fixture::repository(&store, "/label-fixture");
        let legacy = "task_639e1319b28b42a19d97ede612e870a2";
        let work = "639e1319-b28b-42a1-9d97-ede612e870a2";
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO tasks(id,repository_id,issue_identifier,issue_title,created_at,updated_at) VALUES
                 (?2,?1,'ENG-1','Legacy',1,1), (?3,?1,'ENG-2','Work',1,1)",
                params![repository.as_str(), legacy, work],
            )
            .unwrap();

        let mut tasks: Vec<_> = store
            .list_tasks(None)
            .unwrap()
            .into_iter()
            .map(|task| (task.id.to_string(), task.identifier))
            .collect();
        tasks.sort();
        assert_eq!(
            tasks,
            [
                (work.into(), "ENG-2".into()),
                (legacy.into(), "ENG-1".into())
            ]
        );
    }

    #[test]
    fn a_saved_work_id_wins_over_an_external_id_in_the_selected_repository() {
        use super::TaskRepositoryScope;
        use crate::work::task::NewTask;

        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("db")).unwrap();
        let create = |repo| {
            let repository_id = crate::test_fixture::repository(&store, repo);
            store
                .create_task(&NewTask {
                    id: WorkId::new(),
                    repository_id,
                    project_id: None,
                    parent_task_id: None,
                    title: "Saved work".into(),
                    description: String::new(),
                    due_date: None,
                })
                .unwrap()
        };
        let exact = create("/repo");
        let external = create("/other");
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE tasks SET external_issue_id=?1 WHERE id=?2",
                params![exact.id.as_str(), external.id.as_str()],
            )
            .unwrap();

        let id = exact.id.as_str();
        assert_eq!(
            store.resolve_task_id(id, None).unwrap(),
            Some(exact.id.clone())
        );
        let scope = TaskRepositoryScope {
            saved: store.task_identity_candidates(id).unwrap(),
            matching: vec!["/other".into()],
        };
        assert_eq!(
            store.resolve_task_id(id, Some(&scope)).unwrap(),
            Some(external.id)
        );
    }

    #[test]
    fn a_wave_is_made_with_one_project_and_its_tasks_are_in_it() {
        use crate::work::task::NewTask;
        use crate::work::wave::Wave;
        use loopflow_model::plan::ProjectStatus;
        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("db")).unwrap();
        let billing = Wave::new(WaveId::new(), "billing".into(), "/repo".into());
        let refunds = Wave::new(WaveId::new(), "refunds".into(), "/repo".into())
            .with_parent(billing.id().clone());
        for wave in [&billing, &refunds] {
            crate::test_fixture::wave(&store, wave);
        }
        let project = |wave: &Wave| store.project_of_wave(wave.id()).unwrap().unwrap();
        let refunds_project = project(&refunds);
        assert_eq!(refunds_project.name, "refunds");
        assert_eq!(refunds_project.status, ProjectStatus::Started);
        assert_eq!(refunds_project.id, ProjectId::for_wave(refunds.id()));
        let billing_project = project(&billing).id;

        let repository = crate::test_fixture::repository(&store, "/repo");
        let task = {
            let mut conn = store.conn.lock().unwrap();
            let tx = conn.transaction().unwrap();
            let task = super::create_task_in(
                &tx,
                &NewTask {
                    due_date: None,
                    id: WorkId::new(),
                    repository_id: repository.clone(),
                    project_id: None,
                    parent_task_id: None,
                    title: "x".into(),
                    description: String::new(),
                },
                Some(refunds.id()),
            )
            .unwrap();
            tx.commit().unwrap();
            task
        };
        let listed = |wave: &Wave| store.list_tasks(Some(wave.id())).unwrap().len();
        assert_eq!(task.project_id.as_ref(), Some(&refunds_project.id));
        assert_eq!(task.wave_id.as_ref(), Some(refunds.id()));
        assert_eq!((listed(&refunds), listed(&billing)), (1, 0));

        // An ended Project is still the Wave's; new Tasks join it.
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE projects SET status='completed' WHERE id=?1",
                [refunds_project.id.as_str()],
            )
            .unwrap();
        assert_eq!(
            store.wave_project(refunds.id()).unwrap(),
            refunds_project.id
        );

        // A move takes the Task to the new Wave's Project, and out of every
        // Wave with none.
        store
            .move_task(&task.id, Some(&refunds_project.id), Some(billing.id()))
            .unwrap();
        let moved = store.task(&task.id).unwrap().unwrap();
        assert_eq!(
            (moved.wave_id.as_ref(), moved.project_id.as_ref()),
            (Some(billing.id()), Some(&billing_project))
        );
        assert_eq!((listed(&refunds), listed(&billing)), (0, 1));
        store
            .move_task(&task.id, Some(&billing_project), None)
            .unwrap();
        let moved = store.task(&task.id).unwrap().unwrap();
        assert_eq!((moved.wave_id, moved.project_id), (None, None));
    }

    #[test]
    fn tracker_project_lookup_requires_the_external_id() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("db")).unwrap();
        let wave = crate::work::wave::Wave::new(WaveId::new(), "billing".into(), "/repo".into());
        crate::test_fixture::wave(&store, &wave);
        let mut project = store.project_of_wave(wave.id()).unwrap().unwrap();
        project.tracker_id = Some(crate::planning::LinearProjectId::from_raw(
            wave.id().as_str(),
        ));
        store.insert_project(&project).unwrap();

        let lookup = |id| store.project_by_tracker_id(id).unwrap().map(|p| p.id);
        assert_eq!(lookup(&project.slug), None);
        assert_eq!(lookup(project.id.as_str()), None);
        assert_eq!(
            lookup(&wave.id().to_string().to_uppercase()),
            Some(project.id)
        );
    }

    #[test]
    fn the_migration_leaves_every_live_wave_one_project_with_its_tasks() {
        use crate::migration_runner::{apply_before_migration, upgrade_from_migration};
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        let (observers, build) = (
            crate::test_fixture::observers(),
            crate::test_fixture::build(),
        );
        apply_before_migration(&observers, &build, &conn, "remove_chapters");
        let (coverage, empty, retired) = (WaveId::new(), WaveId::new(), WaveId::new());
        let repository = loopflow_model::durable::RepositoryId::new();
        conn.execute(
            "INSERT INTO repository_plans(id,repo,selected) VALUES(?1,'/repo',1)",
            [repository.as_str()],
        )
        .unwrap();
        for (wave, name, retired_at) in [
            (&coverage, "coverage", None),
            (&empty, "empty", None),
            (&retired, "retired", Some(5)),
        ] {
            conn.execute(
                "INSERT INTO waves(id,name,repo,created_at,retired_at) VALUES(?1,?2,'/repo',1,?3)",
                params![wave, name, retired_at],
            )
            .unwrap();
        }
        // Newest is completed; the newest started one is kept.
        let (oldest, kept, newest) = (ProjectId::new(), ProjectId::new(), ProjectId::new());
        for (project, status, at) in [
            (&oldest, "started", 1),
            (&kept, "started", 2),
            (&newest, "completed", 3),
        ] {
            conn.execute(
                "INSERT INTO projects(id,wave_id,created_at,updated_at,description,status) VALUES(?1,?2,?3,?3,'',?4)",
                params![project.as_str(), coverage, at, status],
            )
            .unwrap();
        }
        let tasks: Vec<WorkId> = [&oldest, &kept, &newest]
            .into_iter()
            .map(|project| {
                let task = WorkId::new();
                conn.execute(
                    "INSERT INTO tasks(id,repository_id,project_id,issue_identifier,created_at) VALUES(?1,?2,?3,?1,1)",
                    params![task.as_str(), repository.as_str(), project.as_str()],
                )
                .unwrap();
                task
            })
            .collect();
        let old_remote = "former-chapter";
        conn.execute(
            "UPDATE projects SET external_project_id=?1 WHERE id=?2",
            params![old_remote, oldest.as_str()],
        )
        .unwrap();
        let membership =
            |project: &str| serde_json::json!({"field":"task_project","value":project});
        let unknown =
            serde_json::json!({"field":"future_field","value":{"chapter":oldest.as_str()}});
        let creation = serde_json::json!([unknown, membership(oldest.as_str())]);
        let observed = serde_json::json!({"revision":"r1","value":membership(oldest.as_str())});
        for (id, phase, kind, value) in [
            ("create", "queued", "create", &creation),
            ("move", "sent", "field", &membership(oldest.as_str())),
            ("lost", "conflicted", "field", &membership(newest.as_str())),
        ] {
            conn.execute(
                "INSERT INTO tracker_actions(id,task_id,subject,kind,value_json,phase,tracker,base_json,conflict_json)
                 VALUES(?1,?2,CASE WHEN ?3='field' THEN 'task_project' END,?3,?4,?5,'linear',
                 CASE WHEN ?3='field' THEN ?6 END,CASE WHEN ?5='conflicted' THEN ?6 END)",
                params![id, tasks[0].as_str(), kind, value.to_string(), phase, observed.to_string()],
            ).unwrap();
        }
        // A Project create released lf queued: the command that makes,
        // connects or syncs the Wave creates its Project now.
        conn.execute(
            "INSERT INTO tracker_actions(id,project_id,kind,value_json,phase,tracker)
             VALUES('made',?1,'create','[]','queued','linear')",
            [kept.as_str()],
        )
        .unwrap();
        upgrade_from_migration(&observers, &build, &conn, "remove_chapters");
        let made: String = conn
            .query_row(
                "SELECT phase FROM tracker_actions WHERE id='made'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(made, "retired");

        let actions: String = conn
            .query_row(
                "SELECT json_group_array(json_array(id,phase,json(value_json),
                 json_extract(base_json,'$.sent_project'),json_extract(base_json,'$.value.value'),
                 json_extract(conflict_json,'$.value.value')) ORDER BY seq)
             FROM tracker_actions WHERE task_id=?1",
                [tasks[0].as_str()],
                |row| row.get(0),
            )
            .unwrap();
        let desired = membership(kept.as_str());
        let work_membership = membership(coverage.as_str());
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&actions).unwrap(),
            serde_json::json!([
                ["create", "queued", [unknown, desired], null, null, null],
                [
                    "move",
                    "sent",
                    work_membership,
                    old_remote,
                    old_remote,
                    null
                ],
                ["lost", "retired", desired, null, old_remote, old_remote],
            ])
        );

        let projects = |wave: &WaveId| -> Vec<String> {
            let mut query = conn
                .prepare("SELECT id FROM projects WHERE wave_id=?1")
                .unwrap();
            query
                .query_map([wave], |row| row.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        assert_eq!(projects(&coverage), [kept.to_string()]);
        for task in &tasks {
            let project: String = conn
                .query_row(
                    "SELECT project_id FROM tasks WHERE id=?1",
                    [task.as_str()],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(project, kept.to_string());
        }
        assert_eq!(projects(&empty), [ProjectId::for_wave(&empty).to_string()]);
        let name: String = conn
            .query_row(
                "SELECT project_name FROM projects WHERE wave_id=?1",
                [&empty],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(name, "empty");
        assert!(projects(&retired).is_empty());
    }

    #[test]
    fn retired_branch_lookup_preserves_history_without_full_scans() {
        use crate::migration_runner::{apply_before_migration, migration_section_sql};

        let conn = rusqlite::Connection::open_in_memory().unwrap();
        apply_before_migration(
            &crate::test_fixture::observers(),
            &crate::test_fixture::build(),
            &conn,
            "retired_work_lookup",
        );
        let wave = WaveId::new();
        let project = ProjectId::new();
        conn.execute(
            "INSERT INTO waves(id,name,repo,created_at) VALUES(?1,'proof','/repo',1)",
            [&wave],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO projects(id,wave_id,created_at) VALUES(?1,?2,1)",
            params![project.as_str(), wave],
        )
        .unwrap();
        let mut first = None;
        for n in 0..2_000 {
            let task = WorkId::new();
            first.get_or_insert_with(|| task.to_string());
            let branch = format!("retired-{n}");
            conn.execute(
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/migrations/retired_work_lookup_task.sql"
                )),
                params![task.as_str(), project.as_str(), branch],
            )
            .unwrap();
            conn.execute("INSERT INTO task_prs(id,task_id,sequence,slug,branch,base_commit,created_at,updated_at)
                VALUES(?1,?2,1,?3,?3,'base',1,1)", params![format!("pr-{n}"),task.as_str(),branch]).unwrap();
        }
        let read = || {
            // The lookup as `retired_work_lookup` shipped, before `task_checkouts`.
            let mut query = conn
                .prepare(
                    "SELECT id FROM tasks WHERE branch=?1
                     UNION SELECT task_id FROM task_prs WHERE branch=?1",
                )
                .unwrap();
            let ids = query
                .query_map(["retired-0"], |row| row.get::<_, String>(0))
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap();
            assert_eq!(ids, vec![first.clone().unwrap()]);
            query.get_status(rusqlite::StatementStatus::FullscanStep)
        };
        let before = read();
        conn.execute_batch(&migration_section_sql("retired_work_lookup"))
            .unwrap();
        let after = read();
        eprintln!("branch full-scan steps: {before} → {after}");
        assert!(
            before >= 3_998,
            "fixture did not reproduce historical scans: {before}"
        );
        assert_eq!(after, 0);
        assert_eq!(
            conn.query_row("SELECT count(*) FROM task_prs", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            2_000
        );
        assert_eq!(
            conn.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "ok"
        );
    }
}

#[cfg(test)]
mod completion_tests {
    use super::*;

    fn file(store: &SqliteStore, parent: Option<&Task>, title: &str) -> Task {
        store
            .create_task(&NewTask {
                id: WorkId::new(),
                repository_id: crate::test_fixture::repository(store, "/repo"),
                parent_task_id: parent.map(|task| task.id.clone()),
                project_id: None,
                title: title.into(),
                description: String::new(),
                due_date: None,
            })
            .unwrap()
    }

    #[test]
    fn preview_prunes_selected_subtrees_and_skips_selected_destinations() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("db")).unwrap();
        let top = file(&store, None, "Top");
        let parent = file(&store, Some(&top), "Parent");
        let child = file(&store, Some(&parent), "Child");
        let grandchild = file(&store, Some(&child), "Grandchild");
        let sibling = file(&store, Some(&parent), "Sibling");
        let preview = store
            .completion_preview(
                &[
                    child.id.clone(),
                    parent.id.clone(),
                    child.id.clone(),
                    WorkId::new(),
                    WorkId::from(&parent.repository_id),
                    WorkId::personal_root(),
                ],
                WorkEnding::Complete,
            )
            .unwrap();
        assert_eq!(preview.parents.len(), 2);
        assert_eq!(preview.parents[0].work.id, child.id);
        assert_eq!(preview.parents[1].work.id, parent.id);
        assert_eq!(
            preview.descendants,
            [grandchild.id.clone(), sibling.id.clone()]
        );
        for group in &preview.parents {
            assert_eq!(group.destination.as_ref().unwrap().id, top.id);
            assert_eq!(group.children.len(), 1);
        }
        assert!(!preview.open_grandchildren);
        assert!(!preview.all_merged);
        let choice = ChildChoice {
            policy: ChildPolicy::Rehome,
            seen: Some(preview.descendants),
        };
        let moved = store
            .complete_task_now(&child, None, Some(&choice))
            .unwrap();
        assert_eq!(moved.rehomed_to.unwrap(), parent.id);
        let moved = store
            .complete_task_now(&parent, None, Some(&choice))
            .unwrap();
        assert_eq!(moved.children.len(), 2);
        assert_eq!(moved.rehomed_to.unwrap(), top.id);
        let empty = store
            .completion_preview(&[parent.id, sibling.id], WorkEnding::Complete)
            .unwrap();
        assert!(empty.parents.is_empty() && empty.descendants.is_empty());
        assert!(!empty.all_merged && !empty.open_grandchildren);
    }

    #[test]
    fn preview_skips_ended_parents_and_uses_the_same_ancestor_as_rehome() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("db")).unwrap();
        let top = file(&store, None, "Top");
        let ended = file(&store, Some(&top), "Ended");
        let parent = file(&store, Some(&ended), "Parent");
        let child = file(&store, Some(&parent), "Child");
        store
            .abandon(
                &loopflow_model::durable::WorkRef::Task(ended.id.clone()),
                "ended elsewhere",
            )
            .unwrap();
        let preview = store
            .completion_preview(&[ended.id, parent.id.clone()], WorkEnding::Complete)
            .unwrap();
        assert_eq!(preview.parents.len(), 1);
        assert_eq!(preview.parents[0].destination.as_ref().unwrap().id, top.id);
        assert_eq!(preview.descendants, [child.id]);
        let moved = store
            .complete_task_now(
                &parent,
                None,
                Some(&ChildChoice {
                    policy: ChildPolicy::Rehome,
                    seen: Some(preview.descendants),
                }),
            )
            .unwrap();
        assert_eq!(moved.rehomed_to.unwrap(), top.id);
    }

    fn publication(number: u32) -> crate::work::task::PrPublication {
        use crate::work::task::{GithubPr, PrPublication};
        PrPublication {
            requested_at: OffsetDateTime::now_utc(),
            presentation: None,
            github: Some(GithubPr {
                number,
                url: format!("https://example.test/{number}"),
                head_sha: None,
            }),
            merge: None,
        }
    }

    fn merge(store: &SqliteStore, task: &Task, number: u32) {
        let mut pr = crate::test_fixture::task_pr(task.id.clone(), OffsetDateTime::now_utc());
        pr.publication = Some(publication(number));
        pr.merge_commit = Some("deadbeef".into());
        store.insert_task_pr(&pr).unwrap();
    }

    #[test]
    fn unpublished_completion_waits_only_for_live_stacks() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("db")).unwrap();
        let parent = file(&store, None, "Parent");
        let child = file(&store, Some(&parent), "Child");
        let mut dependent = file(&store, None, "Stacked");
        let pr = crate::test_fixture::task_pr(parent.id.clone(), OffsetDateTime::now_utc());
        store.insert_task_pr(&pr).unwrap();
        dependent.worktree = Some(dir.path().join("stack"));
        dependent.workspace_slug = "stack".into();
        dependent.branch = "test/stack".into();
        dependent.base_commit = "deadbeef".into();
        dependent.parent_pr_id = Some(pr.id.clone());
        write_task_checkout_in(&store.conn.lock().unwrap(), &dependent).unwrap();
        let preview = || {
            store
                .completion_preview(std::slice::from_ref(&parent.id), WorkEnding::Complete)
                .unwrap()
        };
        assert!(preview().parents.is_empty());
        let error = store.complete_task_now(&parent, None, None).unwrap_err();
        assert!(error.to_string().contains(dependent.id.as_str()), "{error}");
        store.complete_task_now(&dependent, None, None).unwrap();
        assert_eq!(preview().descendants, std::slice::from_ref(&child.id));
        store.complete_task_now(&child, None, None).unwrap();
        store.complete_task_now(&parent, None, None).unwrap();
        assert_eq!(store.active_task_pr(&parent.id).unwrap().unwrap().id, pr.id);
    }

    #[test]
    fn preview_excludes_a_blocked_subtree_until_the_parent_pr_merges() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("db")).unwrap();
        let parent = file(&store, None, "Parent");
        let child = file(&store, Some(&parent), "Child");
        let grandchild = file(&store, Some(&child), "Grandchild");
        let other = file(&store, None, "No PR");
        let finished = file(&store, Some(&other), "Merged child");
        merge(&store, &finished, 1);
        let mut pr = crate::test_fixture::task_pr(parent.id.clone(), OffsetDateTime::now_utc());
        store.insert_task_pr(&pr).unwrap();
        let preview = || {
            store
                .completion_preview(std::slice::from_ref(&parent.id), WorkEnding::Complete)
                .unwrap()
        };
        let working = preview();
        assert_eq!(
            working.descendants,
            [child.id.clone(), grandchild.id.clone()]
        );
        assert!(!working.all_merged && working.open_grandchildren);

        pr.publication = Some(publication(2));
        store.update_task_pr(&pr).unwrap();
        let mixed = store
            .completion_preview(&[parent.id.clone(), other.id.clone()], WorkEnding::Complete)
            .unwrap();
        assert_eq!(mixed.parents.len(), 1);
        assert_eq!(mixed.parents[0].work.id, other.id);
        assert_eq!(mixed.descendants, [finished.id]);
        assert!(mixed.all_merged && !mixed.open_grandchildren);
        let abandon = store
            .completion_preview(std::slice::from_ref(&parent.id), WorkEnding::Abandon)
            .unwrap();
        assert_eq!(abandon, working);

        pr.merge_commit = Some("deadbeef".into());
        store.update_task_pr(&pr).unwrap();
        let merged = preview();
        assert_eq!(merged.parents[0].work.id, parent.id);
        assert_eq!(merged.descendants, [child.id, grandchild.id]);
        assert!(!merged.all_merged && merged.open_grandchildren);
    }

    #[test]
    fn finish_requires_every_unselected_descendant_to_have_merged() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("db")).unwrap();
        let parent = file(&store, None, "Parent");
        let child = file(&store, Some(&parent), "Child");
        let grandchild = file(&store, Some(&child), "Grandchild");
        merge(&store, &child, 1);
        let preview = || {
            store
                .completion_preview(std::slice::from_ref(&parent.id), WorkEnding::Complete)
                .unwrap()
        };
        let mixed = preview();
        assert!(!mixed.all_merged);
        assert!(mixed.open_grandchildren);
        assert!(mixed.parents[0].destination.is_none());
        let pruned = store
            .completion_preview(
                &[parent.id.clone(), grandchild.id.clone()],
                WorkEnding::Complete,
            )
            .unwrap();
        assert_eq!(pruned.descendants, [child.id]);
        assert!(pruned.all_merged && !pruned.open_grandchildren);
        merge(&store, &grandchild, 2);
        let finish = preview();
        assert!(finish.all_merged && finish.open_grandchildren);
        let settled = store
            .complete_task_now(
                &parent,
                None,
                Some(&ChildChoice {
                    policy: ChildPolicy::Abandon,
                    seen: Some(finish.descendants),
                }),
            )
            .unwrap();
        assert_eq!(settled.children[0].outcome, ChildOutcome::Done);
        assert_eq!(settled.children[0].children[0].outcome, ChildOutcome::Done);
    }

    #[test]
    fn abandon_rechecks_seen_and_rolls_back_if_a_child_cannot_settle() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("db")).unwrap();
        let parent = file(&store, None, "Parent");
        let child = file(&store, Some(&parent), "Child");
        let mut choice = ChildChoice {
            policy: ChildPolicy::Abandon,
            seen: Some(vec![child.id.clone()]),
        };
        let grandchild = file(&store, Some(&child), "Grandchild");
        let abandon = |answer| store.abandon_task_now(&parent.id, "Canceled", answer);
        for answer in [None, Some(&choice)] {
            assert!(matches!(abandon(answer), Err(StoreError::OpenChildren(_))));
        }
        let still_open = || {
            for task in [&parent, &child, &grandchild] {
                assert!(!store.task_state(&task.id).unwrap().is_terminal());
            }
        };
        still_open();
        choice.seen = Some(vec![child.id.clone(), grandchild.id.clone()]);
        store
            .conn
            .lock()
            .unwrap()
            .execute_batch(
                "CREATE TEMP TRIGGER refuse_child BEFORE UPDATE OF abandoned_at ON tasks
             WHEN OLD.issue_title='Grandchild' BEGIN SELECT RAISE(ABORT,'cannot settle'); END;",
            )
            .unwrap();
        let error = store
            .abandon_task_now(&parent.id, "Canceled", Some(&choice))
            .unwrap_err();
        assert!(error.to_string().contains("cannot settle"), "{error}");
        still_open();

        choice.policy = ChildPolicy::Rehome;
        choice.seen = Some(vec![child.id.clone()]);
        let moved = store
            .abandon_task_now(&parent.id, "Canceled", Some(&choice))
            .unwrap();
        assert_eq!(store.task_state(&parent.id).unwrap(), TaskState::Abandoned);
        assert_eq!(moved.children[0].outcome, ChildOutcome::Rehomed);
        assert_eq!(store.open_task_child_count(&parent.id).unwrap(), 0);
        assert_eq!(store.open_task_child_count(&child.id).unwrap(), 1);
    }

    #[test]
    fn repeat_abandon_settles_lingering_children_and_preserves_the_original_reason() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("db")).unwrap();
        let parent = file(&store, None, "Parent");
        let child = file(&store, Some(&parent), "Child");
        store
            .request_task_completion(&child.id, None)
            .unwrap()
            .unwrap();
        let merged = file(&store, Some(&parent), "Merged");
        merge(&store, &merged, 1);
        let work = WorkRef::Task(parent.id.clone());
        store.abandon(&work, "Original").unwrap();
        let mut choice = ChildChoice {
            policy: ChildPolicy::Abandon,
            seen: Some(vec![child.id.clone()]),
        };
        assert!(matches!(
            store.abandon_task_now(&parent.id, "Repeat", Some(&choice)),
            Err(StoreError::OpenChildren(_))
        ));
        assert_eq!(store.open_task_child_count(&parent.id).unwrap(), 2);
        choice.seen = Some(vec![child.id.clone(), merged.id.clone()]);
        store
            .abandon_task_now(&parent.id, "Repeat", Some(&choice))
            .unwrap();
        assert_eq!(store.task_state(&merged.id).unwrap(), TaskState::Done);
        assert_eq!(store.task_state(&child.id).unwrap(), TaskState::Abandoned);
        assert_eq!(store.task_completion_pending(&child.id).unwrap(), None);
        assert_eq!(store.abandon(&work, "Again").unwrap().reason, "Original");
        assert_eq!(
            store
                .abandon(&WorkRef::Task(child.id), "Again")
                .unwrap()
                .reason,
            "parent Task abandoned"
        );

        let done = file(&store, None, "Done");
        let other = file(&store, Some(&done), "Other");
        store
            .complete_task_now(&done, None, Some(&ChildChoice::any(ChildPolicy::Abandon)))
            .unwrap();
        assert_eq!(
            store
                .abandon(&WorkRef::Task(other.id), "Again")
                .unwrap()
                .reason,
            "parent Task completed"
        );
        assert!(matches!(
            store.abandon_task_now(&done.id, "Canceled", None),
            Err(StoreError::InvalidAuthority(_))
        ));
    }

    #[test]
    fn completion_rechecks_the_affected_children_under_the_write_lock() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("db")).unwrap();
        let parent = file(&store, None, "Parent");
        let child = file(&store, Some(&parent), "Child");
        let mut choice = ChildChoice {
            policy: ChildPolicy::Abandon,
            seen: Some(vec![child.id.clone()]),
        };
        assert!(store
            .check_completion_children(&parent.id, Some(&choice))
            .unwrap());

        // Filed while the parent's PR is being reconciled.
        let grandchild = file(&store, Some(&child), "Grandchild");
        let refuse = |choice: Option<&ChildChoice>| {
            assert!(matches!(
                store.complete_task_now(&parent, None, choice),
                Err(StoreError::OpenChildren(_))
            ));
            for task in [&parent, &child, &grandchild] {
                assert!(!store.task_state(&task.id).unwrap().is_terminal());
            }
        };
        refuse(None);
        refuse(Some(&choice));
        refuse(Some(&ChildChoice {
            policy: ChildPolicy::Rehome,
            seen: Some(vec![]),
        }));
        choice.policy = ChildPolicy::Rehome;

        let moved = store
            .complete_task_now(&parent, None, Some(&choice))
            .unwrap();
        assert_eq!(moved.children.len(), 1);
        assert_eq!(moved.children[0].task.id, child.id);
        assert_eq!(moved.children[0].outcome, ChildOutcome::Rehomed);
        assert_eq!(store.open_task_child_count(&child.id).unwrap(), 1);
    }
}
