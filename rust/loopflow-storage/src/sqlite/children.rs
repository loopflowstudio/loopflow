//! SQLite persistence for Project and Tasks.

use super::planning_write;

use crate::work::edit::WorkEdit;
use loopflow_model::plan::{PublishedPrPhase, PublishedPullRequest, WorkValue as Edit};
use std::collections::HashMap;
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
use crate::work::project::{Project, ProjectId};
use crate::work::task::NewTask;
use crate::work::task::{
    CiObservation, GithubObservation, GithubPr, LinearWritebackState, PrMergeRequest, PrPhase,
    PrPresentation, PrPublication, Task, TaskEvent, TaskEventKind, TaskId, TaskPr, TaskPrId,
    TaskTrackerCursor, TrackerEventOutcome,
};
use crate::{PlanningState, StoreError, StoreResult};
use loopflow_model::durable::{Author, RepositoryId};
use loopflow_model::id::{WaveId, WorkSelector};

use super::{SqliteStore, TaskCheckout};

/// What completing a parent does with its open children. A parent with open
/// children completes only once someone picks one.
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

/// What completing a parent did with one child, in the order they are reported.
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

/// What completing a Task now did with its open children.
#[derive(Debug, Default)]
pub struct ParentCompletion {
    pub children: Vec<ChildCompletion>,
    /// Where rehomed children moved; `None` when they became top-level.
    pub rehomed_to: Option<Task>,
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

fn write_task_checkout_in(conn: &Connection, task: &Task) -> StoreResult<()> {
    let Some(path) = task.worktree.as_ref() else {
        return Ok(());
    };
    let changed = conn.execute(
        "INSERT INTO workspaces(work_id,repo_id,path,branch,base_commit,parent_pr_id,slug,
                                stack_parent_work_id,stack_parent_branch)
         SELECT ?1,?2,?3,?4,?5,?6,?7,p.task_id,p.branch
         FROM (SELECT 1) LEFT JOIN pull_requests p ON p.id=?6
         ON CONFLICT(path) WHERE ended_at IS NULL DO UPDATE SET
             work_id=excluded.work_id, base_commit=excluded.base_commit,
             parent_pr_id=excluded.parent_pr_id, slug=excluded.slug,
             stack_parent_work_id=excluded.stack_parent_work_id,
             stack_parent_branch=excluded.stack_parent_branch
         WHERE workspaces.repo_id=excluded.repo_id AND workspaces.branch=excluded.branch
           AND (workspaces.work_id IS NULL OR workspaces.work_id=excluded.work_id)",
        params![
            task.id.as_str(),
            task.repository_id.as_str(),
            path.to_string_lossy(),
            task.branch,
            task.base_commit,
            task.parent_pr_id.as_ref().map(TaskPrId::as_str),
            task.workspace_slug,
        ],
    )?;
    if changed == 0 {
        return Err(StoreError::InvalidAuthority(format!(
            "Workspace path {} is already reserved for another checkout",
            path.display()
        )));
    }
    Ok(())
}

fn task_creation_in(conn: &Connection, task: &TaskId) -> StoreResult<Option<NewTask>> {
    conn.query_row(
        "SELECT project_id,title,description,due_date,repository_id,parent_task_id FROM task_creation_intents WHERE task_id=?1",
        [task.as_str()],
        |row| {
            Ok(NewTask {
                parent_task_id: row.get::<_, Option<String>>(5)?.map(TaskId::from_raw),
                due_date: row.get(3)?,
                id: task.clone(),
                project_id: row.get::<_, Option<String>>(0)?.map(ProjectId::from_raw),
                repository_id: loopflow_model::durable::RepositoryId::parse(&row.get::<_, String>(4)?).map_err(|error| invalid_column(4, error))?,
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
    let parent = input
        .parent_task_id
        .as_ref()
        .map(TaskId::as_str)
        .or_else(|| wave_id.as_ref().map(WaveId::as_str))
        .unwrap_or(input.repository_id.as_str());
    let parent_task_id = (parent != input.repository_id.as_str()).then(|| TaskId::from_raw(parent));
    let rank = super::planning_order::next_rank(conn, parent)?;
    let now = OffsetDateTime::now_utc();
    let task = Task {
        id: input.id.clone(),

        revision: 0,
        tracker_id: None,
        identifier: format!("lf-{}", work_hex(input.id.as_str())),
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
            input.parent_task_id.as_ref().map(TaskId::as_str)
        ],
    )?;
    task_on(conn, &input.id)?.ok_or(StoreError::NotFound)
}

/// The plan carries the Task's branch, so whoever runs it next checks out
/// the same branch and finds the same PR. Remote trackers supply their branch
/// when the Task is fetched. An already-recorded branch writes nothing.
fn record_task_branch_in(
    tx: &Connection,
    task: &TaskId,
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

pub(super) fn place_task_in(
    conn: &Connection,
    task_id: &TaskId,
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

/// Placement can give already published unowned work a Task. Keep the
/// existing reservation and PR ID rather than opening a second local delivery.
fn claim_workspace_pr(conn: &Connection, task: &Task, discovered: &TaskPr) -> StoreResult<bool> {
    let existing = conn
        .query_row(
            "SELECT p.id,p.github_number,p.github_url FROM workspaces w
         JOIN pull_requests p ON p.workspace_id=w.id AND p.workspace_id IS NOT NULL
         WHERE w.work_id=?1 AND w.repo_id=?2 AND w.ended_at IS NULL
           AND p.historical=0 AND p.task_id IS NULL",
            params![task.id.as_str(), task.repository_id.as_str()],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<u32>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            },
        )
        .optional()?;
    let Some((id, number, url)) = existing else {
        return Ok(false);
    };
    let github = discovered.github();
    if let (Some(number), Some(github)) = (number, github) {
        if number != github.number || url.as_deref() != Some(github.url.as_str()) {
            return Err(StoreError::InvalidAuthority(
                "The checkout already owns a different PR; reconcile its publication before placing the Task".into(),
            ));
        }
    }
    conn.execute(
        "UPDATE pull_requests SET task_id=?2,sequence=?3,
             github_number=COALESCE(?4,github_number),github_url=COALESCE(?5,github_url),
             github_head_sha=COALESCE(?6,github_head_sha),updated_at=unixepoch()
         WHERE id=?1",
        params![
            id,
            task.id.as_str(),
            next_task_pr_sequence_in(conn, &task.id)?,
            github.map(|pr| pr.number),
            github.map(|pr| &pr.url),
            github.and_then(|pr| pr.head_sha.as_deref())
        ],
    )?;
    if let Some(pr) = task_pr_on(conn, &TaskPrId::from_raw(id))?.and_then(|pr| published_pr(&pr)) {
        write_published_pr(conn, &task.id, pr)?;
    }
    Ok(true)
}

/// Take up the admitted Graph unless the Task has one, and record its
/// primary conversation. Returns the Graph's name and the conversation.
fn admit_in(
    conn: &Connection,
    task_id: &TaskId,
    admission: &super::creation::TaskAdmission,
) -> StoreResult<(String, crate::session::LfSession)> {
    if let Some(graph) = &admission.graph {
        super::task_work::admit_run_in(conn, task_id, graph, super::task_work::START, false)?;
    }
    let graph: String = conn
        .query_row(
            "SELECT json_extract(graph,'$.name') FROM task_graphs WHERE task_id=?1",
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
        task_id: &TaskId,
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
        task_id: &TaskId,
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
            super::creation::insert_in(
                &tx,
                &receipt.identity,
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

    pub fn task_checkout(&self, task: &TaskId) -> StoreResult<Option<TaskCheckout>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let conn = conn.savepoint()?;
        task_checkout_in(&conn, task)
    }

    pub fn task_checkout_paths(&self) -> StoreResult<Vec<(TaskId, PathBuf)>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut statement = conn.prepare_cached(
            "SELECT work_id, path FROM workspaces WHERE ended_at IS NULL AND work_id IS NOT NULL",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                TaskId::from_raw(row.get::<_, String>(0)?),
                PathBuf::from(row.get::<_, String>(1)?),
            ))
        })?;
        rows.collect::<rusqlite::Result<_>>().map_err(Into::into)
    }

    pub fn request_task_completion(
        &self,
        task: &TaskId,
        note: Option<&str>,
    ) -> StoreResult<Option<i64>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let request = request_completion_in(&tx, task, note)?;
        tx.commit()?;
        Ok(request)
    }

    /// Open Tasks under `parent`, each with its own, in filing order.
    pub fn open_descendants(&self, parent: &TaskId) -> StoreResult<Vec<OpenDescendant>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.savepoint()?;
        let descendants = open_descendants_in(&tx, parent)?;
        tx.commit()?;
        Ok(descendants)
    }

    /// Where `--children rehome` moves `parent`'s open children.
    pub fn rehome_destination(&self, parent: &TaskId) -> StoreResult<Option<Task>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.savepoint()?;
        let destination = rehome_destination_in(&tx, parent)?;
        tx.commit()?;
        Ok(destination)
    }

    pub fn open_task_child_count(&self, task: &TaskId) -> StoreResult<u32> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        open_task_child_count(&conn, task)
    }

    pub fn task_completion_pending(&self, task: &TaskId) -> StoreResult<Option<(i64, String)>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(conn.query_row(
            "SELECT request,COALESCE(error,'Completion requested') FROM task_completion_requests WHERE task_id=?1",
            [task.as_str()], |row| Ok((row.get(0)?,row.get(1)?))).optional()?)
    }

    /// Whether the Task completed at or after `since` (Unix seconds), even if
    /// it was reopened afterwards.
    pub fn task_completed_since(&self, task: &TaskId, since: i64) -> StoreResult<bool> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM task_events WHERE task_id=?1
             AND json_extract(kind_json,'$.kind')='completed' AND created_at>=?2)",
            params![task.as_str(), since],
            |row| row.get(0),
        )?)
    }

    pub fn fail_task_completion(
        &self,
        task: &TaskId,
        request: i64,
        error: &str,
    ) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "UPDATE task_completion_requests SET error=?3 WHERE task_id=?1 AND request=?2",
            params![task.as_str(), request, error],
        )?;
        Ok(())
    }

    /// Settle one completion request without changing execution.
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
        let current_pr = active_task_pr_on(&tx, &task.id)?;
        if current_pr.is_some_and(|pr| pr.phase() != PrPhase::Merged) {
            return Err(StoreError::InvalidAuthority(
                "Task requires a verified merge".into(),
            ));
        }
        if state == TaskState::Abandoned {
            return Err(StoreError::InvalidData(format!(
                "Task {} is abandoned and cannot be completed",
                task.id
            )));
        }
        // A pending request never settles children: that is a person's choice.
        if open_task_child_count(&tx, &task.id)? > 0 {
            clear_completion_request(&tx, &task.id)?;
            tx.commit()?;
            return Ok(CompletionSettlement::WaitingForChildren);
        }
        record_task_completion(&tx, &task.id, None)?;
        tx.commit()?;
        Ok(CompletionSettlement::Settled)
    }

    /// Complete the Task now and settle its open children by `children`.
    /// Refuses, writing nothing, while its PR is unmerged or while children
    /// are open and no policy was given.
    pub fn complete_task_now(
        &self,
        task: &Task,
        note: Option<&str>,
        children: Option<ChildPolicy>,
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
        if active_task_pr_on(&tx, &task.id)?.is_some_and(|pr| pr.phase() != PrPhase::Merged) {
            return Err(StoreError::InvalidAuthority(
                "Task requires a verified merge".into(),
            ));
        }
        if children.is_none() && open_task_child_count(&tx, &task.id)? > 0 {
            return Err(StoreError::InvalidData(format!(
                "{} has open children; pass --children rehome or --children abandon",
                task.identifier
            )));
        }
        record_task_completion(&tx, &task.id, note)?;
        // Both policies touch only open children, so with none they settle nothing.
        let settled = match children {
            None => ParentCompletion::default(),
            Some(ChildPolicy::Abandon) => ParentCompletion {
                children: complete_children(&tx, &task.id)?,
                rehomed_to: None,
            },
            Some(ChildPolicy::Rehome) => rehome_children(&tx, &task.id)?,
        };
        tx.commit()?;
        Ok(settled)
    }

    /// End Work and lift its open children together with their own subtrees.
    pub fn retire_work(
        &self,
        work: &loopflow_model::id::WorkId,
        reason: &str,
    ) -> StoreResult<WorkRetirement> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let task = TaskId::from_raw(work.as_str());
        let (repo, parent): (String, Option<loopflow_model::id::WorkId>) = tx.prepare_cached(
            "SELECT r.repo,w.parent_task_id FROM tasks w JOIN repository_plans r ON r.id=w.repository_id
             WHERE w.id=?1 AND r.selected=1 AND w.planning_deleted_at IS NULL",
        )?.query_row([work], |row| Ok((row.get(0)?, row.get(1)?)))?;
        let parent = parent.ok_or_else(|| {
            StoreError::InvalidAuthority("the repository root has no Work lifecycle".into())
        })?;
        let mut children = Vec::new();
        if super::durable::abandon_task_in(&tx, &task, reason, now_unix())? {
            clear_completion_request(&tx, &task)?;
            for child in children_where(&tx, &task, &open_task_children_where())? {
                place_work_child(&tx, &repo, child.id.clone(), &parent)?;
                children.push(child.id);
            }
            if let Ok(wave) = loopflow_model::id::WaveId::parse(work.as_str()) {
                super::tracker_actions::retire_wave_in(&tx, &wave)?;
            }
        }
        tx.commit()?;
        Ok(WorkRetirement { parent, children })
    }

    pub fn reopen_task(&self, id: &TaskId, note: Option<&str>) -> StoreResult<Task> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let task = task_on(&tx, id)?.ok_or(StoreError::NotFound)?;
        require_task_not_deleted(&tx, &task)?;
        let (completed, abandoned, pending): (bool, bool, bool) = tx.query_row(
            "SELECT planning_state IS 'completed',
                    abandoned_at IS NOT NULL OR planning_state IS 'canceled',
                    EXISTS(SELECT 1 FROM task_completion_requests WHERE task_id=?1)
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
            clear_completion_request(&tx, id)?;
            // Ended Workspaces still count as prior work.
            let target = if has_prior_work(&tx, id)? {
                "started"
            } else {
                "unstarted"
            };
            if abandoned {
                tx.execute(
                    "UPDATE pull_requests SET historical=1
                     WHERE task_id=?1 AND historical=0 AND abandoned_at IS NOT NULL",
                    [id.as_str()],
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

    pub fn task_tracker_state(&self, id: &TaskId) -> StoreResult<crate::TrackerState> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.savepoint()?;
        let task = task_on(&tx, id)?.ok_or(StoreError::NotFound)?;
        let result = task_tracker_state_in(&tx, &task, true)?;
        tx.commit()?;
        Ok(result)
    }

    pub fn task(&self, task_id: &TaskId) -> StoreResult<Option<Task>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let conn = conn.savepoint()?;
        task_on(&conn, task_id)
    }

    pub fn task_issue_url(&self, id: &TaskId) -> StoreResult<Option<String>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(conn.query_row(
            "SELECT planning_url FROM tasks WHERE id=?1",
            [id.as_str()],
            |row| row.get(0),
        )?)
    }

    pub fn task_issue_branch(&self, id: &TaskId) -> StoreResult<Option<String>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(conn.query_row(
            "SELECT planning_branch_name FROM tasks WHERE id=?1",
            [id.as_str()],
            |row| row.get(0),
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
    ) -> StoreResult<Vec<(TaskId, String, Option<String>)>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        task_candidates_in(&conn, &WorkSelector::parse(issue))
    }

    /// Whether this repository holds the exact Task named by a peer.
    pub fn repository_has_task(
        &self,
        repository: &RepositoryId,
        task: &TaskId,
    ) -> StoreResult<bool> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM tasks WHERE id=?1 AND repository_id=?2)",
            params![task.as_str(), repository.as_str()],
            |row| row.get(0),
        )?)
    }

    /// Resolve from one saved snapshot, retrying changed scope above SQL.
    pub fn resolve_task_id(
        &self,
        issue: &str,
        scope: Option<&TaskRepositoryScope>,
    ) -> StoreResult<Option<TaskId>> {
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
            .query_map([branch], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        match ids.as_slice() {
            [] => Ok(None),
            [id] => task_on(
                &snapshot,
                &TaskId::parse(id).map_err(|error| StoreError::InvalidData(error.to_string()))?,
            ),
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
        let scope = task_wave_scope(wave_id, "?1");
        list_tasks_in(
            &conn,
            wave_id.map(WaveId::as_str),
            &format!("{scope} AND {open} AND {TASK_VISIBLE}"),
        )
    }

    /// The Desktop inventory includes open named Work with execution.
    pub fn roadmap_work(&self, repository: Option<&RepositoryId>) -> StoreResult<Vec<Task>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        let lifecycle = super::durable::task_open_sql("t");
        let scope = repository.map_or("?1 IS NULL", |_| "t.repository_id=?1");
        list_tasks_in(
            &snapshot,
            repository.map(RepositoryId::as_str),
            &format!(
                "{scope} AND t.planning_deleted_at IS NULL AND t.id<>t.repository_id AND {lifecycle}"
            ),
        )
    }

    /// The Tasks filed from `parent`, in filing order, open or closed.
    pub fn task_children(&self, parent: &TaskId) -> StoreResult<Vec<Task>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let conn = conn.savepoint()?;
        children_where(&conn, parent, "t.planning_deleted_at IS NULL")
    }

    /// A page of the selected Work subtree, including named rows and traversing
    /// ended ancestors. Execution-state filtering uses the same facts as the rows.
    pub fn work_list(&self, repo: &str, query: &WorkListQuery<'_>) -> StoreResult<Vec<Task>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let conn = conn.savepoint()?;
        let Some(root) = super::work_tree::selected(&conn, repo, query.scope)? else {
            return Ok(Vec::new());
        };
        let after = query
            .after
            .map(|after| {
                super::work_tree::selected(&conn, repo, Some(after))?.ok_or(StoreError::NotFound)
            })
            .transpose()?;
        let open = super::durable::task_open_sql("t");
        let project_filter = query
            .project
            .map(|_| {
                let link = crate::work::ancestry::nearest_project_link("t.id", "NULL");
                let area = crate::work::ancestry::nearest_area("t.id");
                format!(
                    "AND (EXISTS(SELECT 1 FROM work_links l WHERE l.id={link}
                    AND (?5 IN (l.external_id,l.external_identifier)
                         OR lower(json_extract(l.config_json,'$.name'))=lower(?5)))
                 OR EXISTS(SELECT 1 FROM tasks w WHERE w.id={area}
                    AND (?5 IN (w.id,w.short_name)
                    OR EXISTS(SELECT 1 FROM projects p WHERE p.id=?5 AND p.wave_id=w.id))))"
                )
            })
            .unwrap_or_else(|| "AND ?5 IS NULL".into());
        let closed = if query.closed {
            format!(
                "AND NOT {open}
             AND (?7 IS NULL OR ({TASK_CLOSED_AT},t.id) < (
                SELECT {TASK_CLOSED_AT},t.id FROM tasks t WHERE t.id=?7))
             AND (?8 IS NULL OR {TASK_CLOSED_AT}>=?8)
             AND (?9 IS NULL OR {}=?9)
             ORDER BY {TASK_CLOSED_AT} DESC,t.id DESC LIMIT ?10",
                super::durable::task_state_sql("t"),
            )
        } else {
            format!("AND {open} AND ?7 IS NULL AND ?8 IS NULL AND ?9 IS NULL AND ?10 IS NULL")
        };
        let sql = format!(
            "{} {columns}
             FROM subtree b CROSS JOIN tasks t ON t.id=b.id {TASK_JOINS}
             WHERE (b.depth>0 OR ?2) AND t.id<>t.repository_id AND t.planning_deleted_at IS NULL
             AND (NOT ?3 OR t.short_name IS NOT NULL)
             AND (NOT ?4 OR EXISTS(SELECT 1 FROM work_pins p WHERE p.work_id=t.id))
             AND (?6='' OR instr(lower(t.issue_title),?6) OR instr(lower(t.issue_identifier),?6)
                OR instr(lower(t.short_name),?6) OR instr(lower(t.id),?6))
             {project_filter} {closed}",
            crate::work::ancestry::subtree("?1"),
            columns = *TASK_SELECT,
        );
        let mut statement = conn.prepare_cached(&sql)?;
        let rows = statement.query_map(
            params![
                root,
                query.scope.is_some(),
                query.named,
                query.pinned,
                query.project,
                query.text.unwrap_or_default().to_lowercase(),
                after,
                query.since,
                query.closed.then_some(query.state).flatten(),
                query.closed.then_some(query.limit.saturating_add(1) as i64),
            ],
            |row| map_task_row(&conn, row),
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// How many Tasks in a Wave's subtree are open, in one statement.
    pub fn open_task_count(&self, wave_id: &WaveId) -> StoreResult<u32> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let open = super::durable::task_open_sql("t");
        let scope = task_wave_scope(Some(wave_id), "?1");
        Ok(conn.query_row(
            &format!("SELECT count(*) FROM tasks t WHERE {scope} AND {open} AND {TASK_VISIBLE}"),
            [wave_id.as_str()],
            |row| row.get(0),
        )?)
    }

    pub fn sync_task_placement(
        &self,
        task_id: &TaskId,
        new_base: &str,
        parent_pr_id: Option<&TaskPrId>,
        updated_at: OffsetDateTime,
    ) -> StoreResult<()> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = tx.execute(
            "UPDATE workspaces SET base_commit=?2, parent_pr_id=?3,
                (stack_parent_work_id,stack_parent_branch)=(SELECT task_id,branch FROM pull_requests WHERE id=?3)
             WHERE work_id=?1 AND ended_at IS NULL",
            params![
                task_id.as_str(),
                new_base,
                parent_pr_id.map(TaskPrId::as_str)
            ],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound);
        }
        tx.execute(
            "UPDATE tasks SET updated_at=?2 WHERE id=?1",
            params![task_id.as_str(), updated_at.unix_timestamp()],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Select a dependency and its comparison fork without moving Git or GitHub.
    pub fn stack_task_placement(
        &self,
        expected: &Task,
        parent_id: &TaskPrId,
        base_commit: &str,
    ) -> StoreResult<()> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let child = task_on(&tx, &expected.id)?.ok_or(StoreError::NotFound)?;
        if child.base_commit != expected.base_commit {
            return Err(StoreError::InvalidAuthority(
                "Task placement changed; retry preparation".into(),
            ));
        }
        if child.parent_pr_id.as_ref() == Some(parent_id) {
            return Ok(());
        }
        if child.parent_pr_id != expected.parent_pr_id {
            return Err(StoreError::InvalidAuthority(
                "Task parent changed; retry preparation".into(),
            ));
        }
        if active_task_pr_on(&tx, &child.id)?
            .as_ref()
            .and_then(|pr| pr.publication.as_ref())
            .is_some_and(|publication| publication.merge.is_some())
        {
            return Err(StoreError::InvalidAuthority(
                "Task PR has a merge request; cancel its delivery before selecting a parent".into(),
            ));
        }
        if super::durable::task_state_in(&tx, &child.id)?.is_terminal() {
            return Err(StoreError::InvalidAuthority(
                "Task must be ready before selecting a parent".into(),
            ));
        }
        let parent = task_pr_on(&tx, parent_id)?.ok_or(StoreError::NotFound)?;
        if parent.is_settled() {
            return Err(StoreError::InvalidAuthority(
                "stack parent PR has merged or closed; it has no live branch to stack on".into(),
            ));
        }
        let same_repo: bool = tx.query_row(
            "SELECT c.repository_id=p.repository_id FROM tasks c
             JOIN tasks p ON p.id=?2
             WHERE c.id=?1",
            params![child.id.as_str(), parent.task_id.as_str()],
            |row| row.get(0),
        )?;
        if !same_repo {
            return Err(StoreError::InvalidAuthority(
                "stack parent belongs to another repository".into(),
            ));
        }
        let mut ancestor = Some(parent);
        let mut seen = std::collections::HashSet::new();
        while let Some(pr) = ancestor {
            if pr.task_id == child.id || !seen.insert(pr.id.clone()) {
                return Err(StoreError::InvalidAuthority(
                    "stack parent would create a dependency cycle".into(),
                ));
            }
            ancestor = match pr.parent_pr_id {
                Some(id) => Some(task_pr_on(&tx, &id)?.ok_or(StoreError::NotFound)?),
                None => None,
            };
        }
        if tx.execute(
            "UPDATE workspaces SET parent_pr_id=?2, base_commit=?3,
                (stack_parent_work_id,stack_parent_branch)=(SELECT task_id,branch FROM pull_requests WHERE id=?2)
             WHERE work_id=?1 AND ended_at IS NULL",
            params![child.id.as_str(), parent_id.as_str(), base_commit],
        )? == 0
        {
            return Err(StoreError::InvalidAuthority(
                "Task is not checked out on this Machine; stack it where it runs".into(),
            ));
        }
        tx.execute(
            "UPDATE tasks SET updated_at=?2 WHERE id=?1",
            params![child.id.as_str(), now_unix()],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn insert_task_pr(&self, pr: &TaskPr) -> StoreResult<()> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(previous) = active_task_pr_on(&tx, &pr.task_id)? {
            if previous.is_settled() && pr.sequence > previous.sequence {
                tx.execute(
                    "UPDATE pull_requests SET historical=1 WHERE id=?1",
                    [previous.id.as_str()],
                )?;
                clear_completion_request(&tx, &pr.task_id)?;
                // A new PR respects completion; only `lf task reopen` uncompletes.
            }
        }
        insert_task_pr(&tx, pr)?;
        tx.commit()?;
        Ok(())
    }

    pub fn update_task_pr(&self, pr: &TaskPr) -> StoreResult<()> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = update_task_pr(&tx, pr)?;
        if changed == 0 {
            return Err(StoreError::NotFound);
        }
        tx.commit()?;
        Ok(())
    }

    pub fn next_task_pr_sequence(&self, task: &TaskId) -> StoreResult<u32> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        next_task_pr_sequence_in(&conn, task)
    }

    pub fn task_prs(&self, task_id: &TaskId) -> StoreResult<Vec<TaskPr>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut statement = conn.prepare(&format!(
            "{TASK_PR_COLUMNS} WHERE task_id=?1 ORDER BY sequence"
        ))?;
        let rows = statement.query_map(params![task_id.as_str()], map_task_pr_row)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn task_pr(&self, pr_id: &TaskPrId) -> StoreResult<Option<TaskPr>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        task_pr_on(&conn, pr_id)
    }

    pub fn active_task_pr(&self, task_id: &TaskId) -> StoreResult<Option<TaskPr>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        active_task_pr_on(&conn, task_id)
    }

    pub fn settle_task_pr(&self, settled: &TaskPr) -> StoreResult<()> {
        validate_task_pr_settlement(settled)?;
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        settle_task_pr_on(&transaction, settled)?;
        transaction.commit()?;
        Ok(())
    }

    pub fn settle_task_pr_merged(
        &self,
        settled: &TaskPr,
        merged_at: Option<OffsetDateTime>,
    ) -> StoreResult<crate::TaskPrMergeEvidenceOutcome> {
        validate_task_pr_settlement(settled)?;
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let outcome = settle_task_pr_merged_in(&transaction, settled, merged_at)?;
        transaction.commit()?;
        Ok(outcome)
    }

    pub fn task_tracker_cursor(&self, task_id: &TaskId) -> StoreResult<Option<TaskTrackerCursor>> {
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
        task_id: &TaskId,
        event: &crate::planning::TrackerEvent,
        observed_at: OffsetDateTime,
        planning_connected: bool,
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
            if !super::task_comments::ingest_task_comment(
                &transaction,
                task_id,
                comment,
                machine_names,
            )? {
                continue;
            }
            if !loopflow_model::comment::is_direction_comment(
                &comment.body,
                comment.author_id.as_deref(),
            ) {
                continue;
            }
            let comment_id = loopflow_model::comment::comment_revision_id(
                &comment.id,
                comment.revision.as_deref(),
            );
            let text = loopflow_model::comment::render_comment(
                &comment.id,
                &comment.body,
                comment.author_id.as_deref(),
                comment.author_name.as_deref(),
            );
            if let Some(id) = ingest_linear_comment(
                &transaction,
                task_id.as_str(),
                &comment_id,
                comment.author_name.as_deref(),
                &text,
                observed_at,
            )? {
                follow_ups_created.push(id);
            }
        }
        super::task_ownership::reassert_in(&transaction, task_id, planning_connected)?;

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
            Self::save_task_steer_in(
                &transaction,
                task_id,
                &Author::User,
                &text,
                &format!("task-definition:{task_id}"),
                &event.revision,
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
    pub fn mark_task_linear_degraded(&self, task_id: &TaskId, reason: &str) -> StoreResult<()> {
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
        task_id: &TaskId,
        kind: &TaskEventKind,
    ) -> StoreResult<TaskEvent> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let event = insert_task_event_in(&transaction, task_id, kind)?;
        transaction.commit()?;
        Ok(event)
    }

    /// Whether the latest checkout finished placement, including older PR-backed checkouts.
    pub fn task_checkout_ready(&self, task: &TaskId) -> StoreResult<bool> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(conn.query_row(
            "SELECT kind IN ('checkout_ready','pr_started') FROM
                (SELECT json_extract(kind_json,'$.kind') AS kind FROM task_events
                 WHERE task_id=?1 AND kind IN ('checkout_initializing','checkout_ready','pr_started')
                 ORDER BY id DESC LIMIT 1)",
            [task.as_str()],
            |row| row.get(0),
        ).optional()?.unwrap_or(false))
    }

    pub fn task_events_after(&self, task_id: &TaskId, cursor: i64) -> StoreResult<Vec<TaskEvent>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        task_events_after_in(&conn, task_id, cursor)
    }

    pub fn task_event(&self, task_id: &TaskId, event_id: i64) -> StoreResult<Option<TaskEvent>> {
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
    pub fn latest_task_event_at(&self, task_id: &TaskId) -> StoreResult<Option<OffsetDateTime>> {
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
    pub fn recent_task_events(&self, task_id: &TaskId, limit: u32) -> StoreResult<Vec<TaskEvent>> {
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

    pub fn latest_task_event(&self, task_id: &TaskId) -> StoreResult<Option<TaskEvent>> {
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
                    Edit::ProjectWave(project.wave_id.to_string()),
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
        let handle = super::work_records::project_handle("l.work_id");
        let project = conn
            .prepare_cached(&format!(
                "{PROJECT_COLUMNS} WHERE p.id=(
                     SELECT {handle} FROM repository_plans r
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
    pub fn observed_project_id(
        &self,
        repo: &str,
        tracker: crate::planning_sync::TrackerKind,
        external: &str,
    ) -> StoreResult<String> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let handle = super::work_records::project_handle("l.work_id");
        let mut query = conn.prepare_cached(&format!(
            "SELECT COALESCE((
                 SELECT {handle} FROM repository_plans r JOIN work_links l ON l.repo_id=r.id
                 WHERE r.repo=?1 AND r.selected=1 AND l.provider=?2 AND l.external_id=?3
                   AND l.domain='tracker' AND l.external_kind='project' AND l.unlinked_at IS NULL
             ),?4)"
        ))?;
        Ok(query.query_row(
            params![
                repo,
                tracker.as_str(),
                loopflow_model::id::canonical_uuid(external),
                external
            ],
            |row| row.get(0),
        )?)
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
        match held_wave_project_in(&conn, wave)? {
            Some(id) => Ok(Some(project_in(&conn, &id)?)),
            None => Ok(None),
        }
    }

    pub fn list_projects(&self) -> StoreResult<Vec<Project>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut statement =
            conn.prepare(&format!("{PROJECT_COLUMNS} ORDER BY wave_id,created_at,id"))?;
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

fn validate_task_pr(pr: &TaskPr) -> StoreResult<()> {
    pr.validate()
        .map_err(|error| StoreError::InvalidData(error.to_string()))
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
        "SELECT EXISTS(SELECT 1 FROM task_graphs WHERE task_id=?1 \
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
            "Task planning has invalid ownership, invalidation or removal evidence; run `lf task sync {}`",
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
) -> StoreResult<HashMap<TaskId, crate::TrackerState>> {
    let ids = ids_json(tasks.iter().map(|task| task.id.as_str()));
    let linear: std::collections::HashSet<&TaskId> = tasks
        .iter()
        .filter(|task| task.tracker_id.is_some())
        .map(|task| &task.id)
        .collect();
    let link = crate::work::ancestry::nearest_project_link("t.id", "i.tracker");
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
            TaskId::from_raw(row.get::<_, String>(0)?),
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
    serde_json::Value::Array(
        ids.into_iter()
            .map(|id| serde_json::Value::String(id.to_owned()))
            .collect(),
    )
    .to_string()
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
                Edit::TaskProject(task.project_id.as_ref().map(ToString::to_string)),
                Edit::TaskParent(task.parent_task_id.as_ref().map(ToString::to_string)),
                Edit::TaskLinearId(task.tracker_id.as_ref().map(|id| id.as_str().to_owned())),
                Edit::TaskIdentifier(task.identifier.clone()),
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
    task: &TaskId,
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
pub(super) fn short_task_id(conn: &Connection, id: &TaskId) -> StoreResult<Option<String>> {
    let mut query = conn.prepare_cached("SELECT issue_identifier FROM tasks WHERE id=?1")?;
    let identifier: Option<String> = query
        .query_row([id.as_str()], |row| row.get(0))
        .optional()?;
    let Some(identifier) = identifier else {
        return Ok(None);
    };
    let hex = work_hex(id.as_str());
    if hex.len() < 6 || identifier != format!("lf-{hex}") {
        return Ok(Some(identifier));
    }
    // Both Work ID spellings share the same prefix space.
    let prefix = &hex[..6];
    let legacy = format!("task_{prefix}");
    let mut query = conn.prepare_cached(
        "SELECT id FROM tasks WHERE id!=?1 AND
         ((id>=?2 AND id<?2||'~') OR (id>=?3 AND id<?3||'~'))",
    )?;
    let others = query
        .query_map(params![id.as_str(), prefix, legacy], |row| {
            Ok(work_hex(&row.get::<_, String>(0)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(Some(shortest_unique_prefix(&hex, &others)))
}

fn work_hex(id: &str) -> String {
    id.trim_start_matches("task_")
        .replace('-', "")
        .to_ascii_lowercase()
}

/// The local hex prefix, six characters or more, that tells `hex` apart from
/// every other Task sharing its first six.
fn shortest_unique_prefix(hex: &str, others: &[String]) -> String {
    // Distinguish every collision with one character beyond its shared prefix.
    let mut length = 6;
    for other in others {
        let shared = hex
            .bytes()
            .zip(other.bytes())
            .take_while(|(a, b)| a == b)
            .count();
        length = length.max(shared + 1).min(hex.len());
    }
    hex[..length].to_string()
}

/// Every Task's short identifier, read in one statement for list reads.
#[derive(Debug)]
pub(super) struct TaskIdentifiers {
    issue_identifiers: HashMap<String, String>,
    by_prefix: HashMap<String, Vec<String>>,
}

impl TaskIdentifiers {
    pub(super) fn read(conn: &Connection) -> StoreResult<Self> {
        let mut statement =
            conn.prepare_cached("SELECT id,issue_identifier FROM tasks WHERE id<>repository_id")?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut by_prefix = HashMap::<String, Vec<String>>::new();
        for (id, _) in &rows {
            let hex = work_hex(id);
            if hex.len() >= 6 {
                by_prefix.entry(hex[..6].to_string()).or_default().push(hex);
            }
        }
        Ok(Self {
            issue_identifiers: rows.into_iter().collect(),
            by_prefix,
        })
    }

    /// What `short_task_id` answers for `id`, without another statement.
    pub(super) fn short(&self, id: &TaskId) -> Option<String> {
        let hex = work_hex(id.as_str());
        let identifier = self.issue_identifiers.get(id.as_str())?;
        if hex.len() < 6 || *identifier != format!("lf-{hex}") {
            return Some(identifier.clone());
        }
        let others: Vec<String> = self
            .by_prefix
            .get(&hex[..6])
            .into_iter()
            .flatten()
            .filter(|other| **other != hex)
            .cloned()
            .collect();
        Some(shortest_unique_prefix(&hex, &others))
    }
}

pub(super) fn cached_short_task_id(
    conn: &Connection,
    labels: &mut HashMap<TaskId, Option<String>>,
    id: &TaskId,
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
pub(super) const TASK_PR_COLUMNS: &str = "SELECT
    id, task_id, sequence, slug, branch, base_commit,
    publication_requested_at, github_number, github_url,
    merge_commit, abandoned_at, created_at, updated_at,
    github_head_sha, ci_observation, parent_pr_id, github_observation,
    linear_attachment_id, linear_comment_id, linear_link_error,
    merge_mode, merge_requested_at, merge_head_sha,
    pr_title, pr_body, pr_copy_head_sha
    FROM pull_requests";
const TASK_PR_SELECT: &str = "SELECT
    id, task_id, sequence, slug, branch, base_commit,
    publication_requested_at, github_number, github_url,
    merge_commit, abandoned_at, created_at, updated_at,
    github_head_sha, ci_observation, parent_pr_id, github_observation,
    linear_attachment_id, linear_comment_id, linear_link_error,
    merge_mode, merge_requested_at, merge_head_sha,
    pr_title, pr_body, pr_copy_head_sha
    FROM pull_requests WHERE id=?1 AND task_id IS NOT NULL";
/// Persist one Linear comment as a Steer exactly once. The insert
/// into `task_linear_ingested_comments` is the guard — the command is written
/// only when the comment revision is new to the ledger. Overlapping observations
/// cannot deliver it twice, and a local comment echo adds no direction.
fn ingest_linear_comment(
    conn: &rusqlite::Transaction<'_>,
    task_id: &str,
    comment_id: &str,
    author_name: Option<&str>,
    text: &str,
    observed_at: i64,
) -> StoreResult<Option<i64>> {
    if let Some((id, _)) = comment_id.split_once('@') {
        let prefix = format!("{id}@");
        let latest: Option<String> = conn.query_row(
            "SELECT MAX(comment_id) FROM task_linear_ingested_comments WHERE task_id=?1 AND substr(comment_id, 1, length(?2))=?2",
            params![task_id, prefix], |row| row.get(0),
        )?;
        if latest.as_deref().is_some_and(|latest| latest > comment_id) {
            return Ok(None);
        }
    }
    let inserted = conn.execute(
        "INSERT OR IGNORE INTO task_linear_ingested_comments
            (task_id, comment_id, ingested_at) VALUES (?1, ?2, ?3)",
        params![task_id, comment_id, observed_at],
    )?;
    let id = comment_id.split_once('@').map_or(comment_id, |(id, _)| id);
    let own_echo: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM task_comments c JOIN tracker_actions e
         ON e.task_id=c.task_id AND e.subject=c.id AND e.kind='comment' WHERE c.id=?1 AND c.task_id=?2
         AND e.phase='confirmed'
         AND json_extract(e.value_json,'$.value.body')=c.body)",
        params![id, task_id], |row| row.get(0),
    )?;
    if inserted == 1 && !own_echo {
        let steer = SqliteStore::save_task_steer_in(
            conn,
            &TaskId::from_raw(task_id),
            &author_name
                .map(|name| Author::Named(name.into()))
                .unwrap_or(Author::User),
            text,
            &format!("comment:{id}"),
            comment_id
                .split_once('@')
                .map_or("local", |(_, revision)| revision),
        )?;
        Ok(Some(steer.sequence))
    } else {
        Ok(None)
    }
}

fn next_task_pr_sequence_in(conn: &Connection, task: &TaskId) -> StoreResult<u32> {
    Ok(conn.query_row(
        "SELECT COALESCE(MAX(sequence),0)+1 FROM pull_requests WHERE task_id=?1",
        [task.as_str()],
        |row| row.get(0),
    )?)
}

fn published_pr(pr: &TaskPr) -> Option<PublishedPullRequest> {
    let github = pr.github()?;
    Some(PublishedPullRequest {
        number: github.number,
        url: github.url.clone(),
        phase: match pr.phase() {
            PrPhase::Abandoned => PublishedPrPhase::Abandoned,
            PrPhase::Merged => PublishedPrPhase::Merged,
            _ => PublishedPrPhase::Open,
        },
    })
}

fn write_published_pr(
    conn: &Connection,
    task: &TaskId,
    pr: PublishedPullRequest,
) -> StoreResult<()> {
    planning_write::local(
        conn,
        &[WorkEdit {
            target: task.to_string(),
            change: Edit::TaskPullRequest(pr),
        }],
    )?;
    Ok(())
}

fn insert_task_pr(conn: &Connection, pr: &TaskPr) -> StoreResult<()> {
    validate_task_pr(pr)?;
    let publication = pr.publication.as_ref();
    let presentation = publication.and_then(|publication| publication.presentation.as_ref());
    let github = publication.and_then(|publication| publication.github.as_ref());
    let merge = publication.and_then(|publication| publication.merge.as_ref());
    conn.execute(
        "INSERT INTO pull_requests (
            id, task_id, sequence, slug, branch, base_commit, workspace_id,
            publication_requested_at,
            github_number, github_url, merge_commit, abandoned_at,
            created_at, updated_at, github_head_sha, ci_observation, parent_pr_id,
            github_observation,
            linear_attachment_id, linear_comment_id, linear_link_error,
            merge_mode, merge_requested_at, merge_head_sha,
            pr_title, pr_body, pr_copy_head_sha
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6,
            (SELECT id FROM workspaces WHERE work_id=?2 AND ended_at IS NULL
                AND repo_id=(SELECT repository_id FROM tasks WHERE id=?2)),
            ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26)",
        params![
            pr.id.as_str(),
            pr.task_id.as_str(),
            i64::from(pr.sequence),
            pr.slug,
            pr.branch,
            pr.base_commit,
            publication.map(|publication| publication.requested_at.unix_timestamp()),
            github.map(|github| i64::from(github.number)),
            github.map(|github| github.url.as_str()),
            pr.merge_commit,
            pr.abandoned_at.map(OffsetDateTime::unix_timestamp),
            pr.created_at.unix_timestamp(),
            pr.updated_at.unix_timestamp(),
            github.and_then(|github| github.head_sha.as_deref()),
            task_pr_ci_json(pr)?,
            pr.parent_pr_id.as_ref().map(TaskPrId::as_str),
            task_pr_github_observation_json(pr)?,
            pr.linear_attachment_id.as_deref(),
            pr.linear_comment_id.as_deref(),
            pr.linear_link_error.as_deref(),
            merge.map(|request| request.mode.as_str()),
            merge.map(|request| request.requested_at.unix_timestamp()),
            merge.map(|request| request.head_sha.as_str()),
            presentation.map(|copy| copy.title.as_str()),
            presentation.map(|copy| copy.body.as_str()),
            presentation.map(|copy| copy.head_sha.as_str()),
        ],
    )?;
    if let Some(published) = published_pr(pr) {
        write_published_pr(conn, &pr.task_id, published)?;
    }
    Ok(())
}

fn update_task_pr(conn: &Connection, pr: &TaskPr) -> StoreResult<usize> {
    validate_task_pr(pr)?;
    let publication = pr.publication.as_ref();
    let presentation = publication.and_then(|publication| publication.presentation.as_ref());
    let github = publication.and_then(|publication| publication.github.as_ref());
    let merge = publication.and_then(|publication| publication.merge.as_ref());
    // Compare with the previous local observation. Updating CI or the PR's
    // head must not overwrite a publication state already read from the hub.
    let publication_changed = conn
        .prepare_cached(
            "SELECT historical=0 AND (
            github_number IS NOT ?2 OR github_url IS NOT ?3 OR
            (github_number IS NOT NULL AND
             ((merge_commit IS NOT NULL) IS NOT ?4 OR (abandoned_at IS NOT NULL) IS NOT ?5))
         ) FROM pull_requests WHERE id=?1",
        )?
        .query_row(
            params![
                pr.id.as_str(),
                github.map(|github| github.number),
                github.map(|github| &github.url),
                pr.merge_commit.is_some(),
                pr.abandoned_at.is_some(),
            ],
            |row| row.get::<_, bool>(0),
        )
        .optional()?
        .unwrap_or(false);
    let changed = conn.execute(
        "UPDATE pull_requests SET
            publication_requested_at=?7,
            github_number=?8, github_url=?9, merge_commit=?10,
            abandoned_at=?11, updated_at=?13, github_head_sha=?14,
            ci_observation=?15, github_observation=?17,
            linear_attachment_id=?18, linear_comment_id=?19, linear_link_error=?20,
            merge_mode=?21, merge_requested_at=?22, merge_head_sha=?23,
            pr_title=?24, pr_body=?25, pr_copy_head_sha=?26
         WHERE id=?1 AND task_id=?2 AND sequence=?3 AND slug=?4
           AND branch=?5 AND base_commit=?6 AND created_at=?12",
        params![
            pr.id.as_str(),
            pr.task_id.as_str(),
            i64::from(pr.sequence),
            pr.slug,
            pr.branch,
            pr.base_commit,
            publication.map(|publication| publication.requested_at.unix_timestamp()),
            github.map(|github| i64::from(github.number)),
            github.map(|github| github.url.as_str()),
            pr.merge_commit,
            pr.abandoned_at.map(OffsetDateTime::unix_timestamp),
            pr.created_at.unix_timestamp(),
            pr.updated_at.unix_timestamp(),
            github.and_then(|github| github.head_sha.as_deref()),
            task_pr_ci_json(pr)?,
            pr.parent_pr_id.as_ref().map(TaskPrId::as_str),
            task_pr_github_observation_json(pr)?,
            pr.linear_attachment_id.as_deref(),
            pr.linear_comment_id.as_deref(),
            pr.linear_link_error.as_deref(),
            merge.map(|request| request.mode.as_str()),
            merge.map(|request| request.requested_at.unix_timestamp()),
            merge.map(|request| request.head_sha.as_str()),
            presentation.map(|copy| copy.title.as_str()),
            presentation.map(|copy| copy.body.as_str()),
            presentation.map(|copy| copy.head_sha.as_str()),
        ],
    )?;
    if changed != 0 && publication_changed {
        if let Some(published) = published_pr(pr) {
            write_published_pr(conn, &pr.task_id, published)?;
        }
    }
    Ok(changed)
}

/// Serialize a Task PR's CI observation to JSON for the `ci_observation` column,
/// or `None` when the head has not been observed.
fn task_pr_ci_json(pr: &TaskPr) -> StoreResult<Option<String>> {
    pr.ci_observation
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(StoreError::from)
}

fn task_pr_github_observation_json(pr: &TaskPr) -> StoreResult<Option<String>> {
    pr.github_observation
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(StoreError::from)
}

// Keep physical lookup, correspondence validation and record hydration in the
// caller's read snapshot. A concurrent mapping change cannot mix generations.
#[derive(Debug)]
pub struct TaskRepositoryScope {
    pub saved: Vec<(TaskId, String, Option<String>)>,
    pub matching: Vec<String>,
}

fn task_candidates_in(
    conn: &Connection,
    selector: &WorkSelector<'_>,
) -> StoreResult<Vec<(TaskId, String, Option<String>)>> {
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
                selector.id(),
                selector.local_prefix,
                selector.external_id,
                selector.external_identifier,
                selector.uuid_prefix(),
            ],
            |row| {
                Ok((
                    TaskId::from_raw(row.get::<_, String>(0)?),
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
    expected: Option<&[(TaskId, String, Option<String>)]>,
) -> StoreResult<Option<TaskId>> {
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
        if let Some((id, _, _)) = tasks
            .iter()
            .find(|(id, _, _)| id.as_str() == exact.as_str())
        {
            return Ok(Some(id.clone()));
        }
    }
    unique_task_id(issue, tasks)
}

fn unique_task_id(
    issue: &str,
    mut tasks: Vec<(TaskId, String, Option<String>)>,
) -> StoreResult<Option<TaskId>> {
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

pub(super) fn task_on(conn: &Connection, task_id: &TaskId) -> StoreResult<Option<Task>> {
    let mut query = conn.prepare_cached(&format!("{cols} WHERE t.id=?1", cols = *TASK_COLUMNS))?;
    query
        .query_row([task_id.as_str()], |row| map_task_row(conn, row))
        .optional()
        .map_err(StoreError::from)
}

pub(super) fn task_pr_on(conn: &Connection, pr_id: &TaskPrId) -> StoreResult<Option<TaskPr>> {
    conn.query_row(TASK_PR_SELECT, params![pr_id.as_str()], map_task_pr_row)
        .optional()
        .map_err(StoreError::from)
}

pub(super) fn active_task_pr_on(
    conn: &Connection,
    task_id: &TaskId,
) -> StoreResult<Option<TaskPr>> {
    let query = format!(
        "{TASK_PR_COLUMNS}
         WHERE task_id=?1 AND historical=0 ORDER BY sequence DESC LIMIT 1"
    );
    conn.query_row(&query, [task_id.as_str()], map_task_pr_row)
        .optional()
        .map_err(StoreError::from)
}

fn settle_task_pr_on(conn: &Connection, settled: &TaskPr) -> StoreResult<()> {
    let current = task_pr_on(conn, &settled.id)?.ok_or(StoreError::NotFound)?;
    if current.is_settled() {
        if !same_task_pr(&current, settled) {
            return Err(StoreError::InvalidData(format!(
                "Task PR {} is already settled differently",
                settled.id
            )));
        }
    } else if update_task_pr(conn, settled)? == 0 {
        return Err(StoreError::NotFound);
    }
    Ok(())
}

fn validate_task_pr_settlement(settled: &TaskPr) -> StoreResult<()> {
    validate_task_pr(settled)?;
    if !settled.is_settled() {
        return Err(StoreError::InvalidData(
            "Task PR transition requires a settled PR".to_string(),
        ));
    }
    Ok(())
}

fn settle_task_pr_merged_in(
    conn: &Connection,
    settled: &TaskPr,
    merged_at: Option<OffsetDateTime>,
) -> StoreResult<crate::TaskPrMergeEvidenceOutcome> {
    let accepted_at = conn.query_row(
        "SELECT merged_at FROM pull_requests WHERE id=?1",
        [settled.id.as_str()],
        |row| row.get::<_, Option<i64>>(0),
    )?;
    let observed_at = merged_at.map(OffsetDateTime::unix_timestamp);
    let outcome = match (accepted_at, observed_at) {
        (None, Some(_)) => crate::TaskPrMergeEvidenceOutcome::Accepted,
        (Some(accepted), Some(observed)) if accepted == observed => {
            crate::TaskPrMergeEvidenceOutcome::Repeated
        }
        (Some(accepted), Some(_)) => crate::TaskPrMergeEvidenceOutcome::Conflict {
            accepted_at: accepted,
        },
        (_, None) => crate::TaskPrMergeEvidenceOutcome::Missing,
    };

    settle_task_pr_on(conn, settled)?;
    if let crate::TaskPrMergeEvidenceOutcome::Conflict { accepted_at } = outcome {
        let checked_at = settled
            .github_observation
            .as_ref()
            .map(|observation| observation.checked_at)
            .unwrap_or_else(OffsetDateTime::now_utc);
        let observation = GithubObservation {
            checked_at,
            result: crate::work::task::GithubObservationResult::Partial {
                reason: format!(
                    "GitHub merged_at conflicts with first accepted value {accepted_at}"
                ),
            },
        };
        conn.execute(
            "UPDATE pull_requests SET github_observation=?2 WHERE id=?1",
            params![settled.id.as_str(), serde_json::to_string(&observation)?],
        )?;
    }
    if let Some(observed_at) = observed_at {
        conn.execute(
            "UPDATE pull_requests SET merged_at=COALESCE(merged_at, ?2) WHERE id=?1",
            params![settled.id.as_str(), observed_at],
        )?;
    }
    Ok(outcome)
}

fn same_task_pr(left: &TaskPr, right: &TaskPr) -> bool {
    left.id == right.id
        && left.task_id == right.task_id
        && left.sequence == right.sequence
        && left.slug == right.slug
        && left.branch == right.branch
        && left.base_commit == right.base_commit
        && left.publication == right.publication
        && left.merge_commit == right.merge_commit
        && same_settle_instant(left.abandoned_at, right.abandoned_at)
}

/// The column stores unix seconds, so a settle re-presented with the same
/// wall-clock instant but nanosecond precision is the same settle, not a
/// conflicting one.
fn same_settle_instant(
    left: Option<time::OffsetDateTime>,
    right: Option<time::OffsetDateTime>,
) -> bool {
    left.map(time::OffsetDateTime::unix_timestamp)
        == right.map(time::OffsetDateTime::unix_timestamp)
}

pub(super) fn invalid_column(
    index: usize,
    error: impl std::error::Error + Send + Sync + 'static,
) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(index, rusqlite::types::Type::Text, Box::new(error))
}

fn map_task_row(conn: &Connection, row: &rusqlite::Row<'_>) -> rusqlite::Result<Task> {
    let id = TaskId::from_raw(row.get::<_, String>(0)?);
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
    let id = TaskId::from_raw(row.get::<_, String>(0)?);
    let identifier = identifiers
        .short(&id)
        .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
    map_task_columns(row, id, identifier)
}

fn map_task_columns(
    row: &rusqlite::Row<'_>,
    id: TaskId,
    identifier: String,
) -> rusqlite::Result<Task> {
    Ok(Task {
        id,

        revision: row.get::<_, i64>(12)? as u64,
        tracker_id: row
            .get::<_, Option<String>>(1)?
            .map(LinearIssueId::from_raw),
        identifier,
        title: row.get(2)?,
        description: row.get(3)?,
        tracker_synced_at: row.get(9)?,

        tracker_writeback: serde_json::from_str(&row.get::<_, String>(10)?)
            .map_err(|error| invalid_column(10, error))?,
        wave_id: row.get(4)?,
        project_id: row.get::<_, Option<String>>(11)?.map(ProjectId::from_raw),
        parent_task_id: row.get::<_, Option<String>>(22)?.map(TaskId::from_raw),
        repository_id: loopflow_model::durable::RepositoryId::parse(&row.get::<_, String>(21)?)
            .map_err(|error| invalid_column(21, error))?,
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

pub(super) fn map_task_pr_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TaskPr> {
    let publication_requested_at = row.get::<_, Option<i64>>(6)?;
    let github_number = row.get::<_, Option<i64>>(7)?.map(|number| number as u32);
    let github_url = row.get::<_, Option<String>>(8)?;
    let github_head_sha = row.get::<_, Option<String>>(13)?;
    let ci_observation = row
        .get::<_, Option<String>>(14)?
        .map(|json| serde_json::from_str::<CiObservation>(&json))
        .transpose()
        .map_err(|error| invalid_column(14, error))?;
    let github_observation = row
        .get::<_, Option<String>>(16)?
        .map(|json| serde_json::from_str::<GithubObservation>(&json))
        .transpose()
        .map_err(|error| invalid_column(16, error))?;
    let merge = match (
        row.get::<_, Option<String>>(20)?,
        row.get::<_, Option<i64>>(21)?,
        row.get::<_, Option<String>>(22)?,
    ) {
        (Some(mode), Some(requested_at), Some(head_sha)) => Some(PrMergeRequest {
            mode: mode.parse().map_err(|error| invalid_column(20, error))?,
            requested_at: crate::rows::unix_to_datetime(requested_at),
            head_sha,
        }),
        (None, None, None) => None,
        _ => {
            return Err(invalid_column(
                20,
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "PR merge request fields must all be present or absent",
                ),
            ))
        }
    };
    let presentation = match (
        row.get::<_, Option<String>>(23)?,
        row.get::<_, Option<String>>(24)?,
        row.get::<_, Option<String>>(25)?,
    ) {
        (Some(title), Some(body), Some(head_sha)) => Some(PrPresentation {
            title,
            body,
            head_sha,
        }),
        (None, None, None) => None,
        _ => {
            return Err(invalid_column(
                23,
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "PR presentation fields must all be present or absent",
                ),
            ))
        }
    };
    let publication = match publication_requested_at {
        Some(requested_at) => Some(PrPublication {
            requested_at: crate::rows::unix_to_datetime(requested_at),
            presentation,
            github: match (github_number, github_url) {
                (Some(number), Some(url)) => Some(GithubPr {
                    number,
                    url,
                    head_sha: github_head_sha,
                }),
                (None, None) => None,
                _ => {
                    return Err(invalid_column(
                        7,
                        std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "GitHub PR number and URL must both be present or absent",
                        ),
                    ))
                }
            },
            merge,
        }),
        None => None,
    };
    let pr = TaskPr {
        id: TaskPrId::from_raw(row.get::<_, String>(0)?),
        task_id: TaskId::from_raw(row.get::<_, String>(1)?),
        sequence: row.get::<_, i64>(2)? as u32,
        slug: row.get(3)?,
        branch: row.get(4)?,
        base_commit: row.get(5)?,
        parent_pr_id: row.get::<_, Option<String>>(15)?.map(TaskPrId::from_raw),
        publication,
        merge_commit: row.get(9)?,
        abandoned_at: row
            .get::<_, Option<i64>>(10)?
            .map(crate::rows::unix_to_datetime),
        ci_observation,
        github_observation,
        linear_attachment_id: row.get::<_, Option<String>>(17)?,
        linear_comment_id: row.get::<_, Option<String>>(18)?,
        linear_link_error: row.get::<_, Option<String>>(19)?,
        created_at: crate::rows::unix_to_datetime(row.get(11)?),
        updated_at: crate::rows::unix_to_datetime(row.get(12)?),
    };
    pr.validate_persisted()
        .map_err(|error| invalid_column(6, error))?;
    Ok(pr)
}

fn map_task_tracker_cursor_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TaskTrackerCursor> {
    let last_success_at = OffsetDateTime::from_unix_timestamp(row.get::<_, i64>(4)?)
        .map_err(|error| invalid_column(4, error))?;
    let updated_at = OffsetDateTime::from_unix_timestamp(row.get::<_, i64>(6)?)
        .map_err(|error| invalid_column(6, error))?;
    Ok(TaskTrackerCursor {
        task_id: TaskId::from_raw(row.get::<_, String>(0)?),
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
        task_id: TaskId::from_raw(row.get::<_, String>(1)?),
        kind,
        created_at: crate::rows::unix_to_datetime(row.get(3)?),
    })
}

pub(super) fn task_events_after_in(
    conn: &Connection,
    task_id: &TaskId,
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
                Edit::ProjectWave(wave.to_string()),
                Edit::ProjectSlug(Some(name.clone())),
                Edit::ProjectName(Some(name)),
                Edit::ProjectStatus(loopflow_model::plan::ProjectStatus::Started),
            ],
        ),
        planning_write::WriteOrigin::Local,
    )?;
    Ok(id)
}

/// The Wave's Project, once one is made. A released writer can still add a
/// second Project to a Wave until the unique index on `projects.wave_id`
/// ships; the Wave's own record (`ProjectId::for_wave`) wins, else the oldest.
pub(crate) fn held_wave_project_in(
    conn: &Connection,
    wave: &WaveId,
) -> StoreResult<Option<ProjectId>> {
    Ok(conn
        .prepare_cached(
            "SELECT id FROM projects WHERE wave_id=?1
             ORDER BY id=?2 DESC, created_at, id LIMIT 1",
        )?
        .query_row(params![wave, ProjectId::for_wave(wave).as_str()], |row| {
            Ok(ProjectId::from_raw(row.get::<_, String>(0)?))
        })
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
        id: ProjectId::from_raw(row.get::<_, String>(0)?),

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
    task_id: &TaskId,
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

pub(super) fn open_task_child_count(conn: &Connection, task: &TaskId) -> StoreResult<u32> {
    Ok(conn.query_row(
        &format!(
            "SELECT COUNT(*) FROM tasks t WHERE t.parent_task_id=?1 AND {}",
            open_task_children_where()
        ),
        [task.as_str()],
        |row| row.get(0),
    )?)
}

fn completion_request(conn: &Connection, task: &TaskId) -> StoreResult<(Option<i64>, bool)> {
    Ok(conn.query_row(
        "SELECT r.request,t.planning_state IS 'completed' FROM tasks t
         LEFT JOIN task_completion_requests r ON r.task_id=t.id WHERE t.id=?1",
        [task.as_str()],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?)
}

pub(super) fn request_completion_in(
    conn: &Connection,
    task: &TaskId,
    note: Option<&str>,
) -> StoreResult<Option<i64>> {
    let (pending, completed) = completion_request(conn, task)?;
    if pending.is_some() {
        return Ok(pending);
    }
    if completed || open_task_child_count(conn, task)? > 0 {
        return Ok(None);
    }
    let event = TaskEventKind::CompletionRequested {
        reason: note.map(str::to_string),
    };
    insert_task_event_in(conn, task, &event)?;
    let request = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO task_completion_requests(task_id,request) VALUES(?1,?2)",
        params![task.as_str(), request],
    )?;
    Ok(Some(request))
}

fn clear_completion_request(conn: &Connection, task: &TaskId) -> StoreResult<()> {
    conn.execute(
        "DELETE FROM task_completion_requests WHERE task_id=?1",
        [task.as_str()],
    )?;
    Ok(())
}

fn record_task_completion(conn: &Connection, task: &TaskId, note: Option<&str>) -> StoreResult<()> {
    super::task_pause::clear_in(conn, task)?;
    clear_completion_request(conn, task)?;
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
fn children_where(conn: &Connection, parent: &TaskId, filter: &str) -> StoreResult<Vec<Task>> {
    let mut statement = conn.prepare(&format!(
        "{cols} WHERE t.parent_task_id=?1 AND {filter} ORDER BY t.created_at,t.rowid",
        cols = *TASK_COLUMNS
    ))?;
    // A few rows: each reads its own identifier, not every Task's.
    let children = statement
        .query_map([parent.as_str()], |row| map_task_row(conn, row))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(children)
}

/// Completing a Task means one thing by any path: a child closed here, done
/// or abandoned, settles its own children by the same rule.
fn complete_children(conn: &Connection, parent: &TaskId) -> StoreResult<Vec<ChildCompletion>> {
    let children = children_where(conn, parent, &open_task_children_where())?;
    let mut completions = Vec::with_capacity(children.len());
    for task in children {
        let pr = active_task_pr_on(conn, &task.id)?;
        let outcome = if pr.as_ref().is_some_and(|pr| pr.phase() == PrPhase::Merged) {
            record_task_completion(conn, &task.id, None)?;
            ChildOutcome::Done
        } else {
            super::durable::abandon_task_in(conn, &task.id, "parent Task completed", now_unix())?;
            ChildOutcome::Abandoned
        };
        let children = complete_children(conn, &task.id)?;
        let step = parked_step(conn, &task.id)?;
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
fn rehome_children(conn: &Connection, parent: &TaskId) -> StoreResult<ParentCompletion> {
    let open = children_where(conn, parent, &open_task_children_where())?;
    if open.is_empty() {
        return Ok(ParentCompletion::default());
    }
    let destination = rehome_destination_in(conn, parent)?;
    let parent_id = destination
        .as_ref()
        .map(|task| task.id.as_str())
        .unwrap_or_else(|| open[0].repository_id.as_str());
    let parent_id = loopflow_model::id::WorkId::parse(parent_id)
        .map_err(|error| StoreError::InvalidData(error.to_string()))?;
    let repo: String = conn
        .prepare_cached("SELECT repo FROM repository_plans WHERE id=?1")?
        .query_row([open[0].repository_id.as_str()], |row| row.get(0))?;
    let mut children = Vec::with_capacity(open.len());
    for child in open {
        place_work_child(conn, &repo, child.id.clone(), &parent_id)?;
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

fn place_work_child(
    conn: &Connection,
    repo: &str,
    child: TaskId,
    destination: &loopflow_model::id::WorkId,
) -> StoreResult<()> {
    let id = loopflow_model::id::WorkId::parse(child.as_str())
        .map_err(|error| StoreError::InvalidData(error.to_string()))?;
    let tracker = super::tracker_actions::owner_tracker(
        conn,
        &super::tracker_actions::ActionOwner::Task(child),
    )?;
    super::work_records::save_work(
        conn,
        repo,
        &id,
        &[loopflow_model::plan::PlanField::Parent(Some(
            destination.clone(),
        ))],
        tracker,
    )
}

/// Follow visible parents past closed Tasks, stopping where the tree ends.
fn rehome_destination_in(conn: &Connection, parent: &TaskId) -> StoreResult<Option<Task>> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT t.id, {} FROM tasks child JOIN tasks t ON t.id=child.parent_task_id
         WHERE child.id=?1 AND t.id<>t.repository_id AND t.planning_deleted_at IS NULL",
        super::durable::task_open_sql("t")
    ))?;
    let mut current = parent.clone();
    // Parent links never form a cycle: `parent_refusal` refuses one.
    while let Some((ancestor, open)) = statement
        .query_row([current.as_str()], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?))
        })
        .optional()?
    {
        current = TaskId::from_raw(ancestor);
        if open {
            return task_on(conn, &current);
        }
    }
    Ok(None)
}

fn open_descendants_in(conn: &Connection, parent: &TaskId) -> StoreResult<Vec<OpenDescendant>> {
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
fn parked_step(conn: &Connection, task: &TaskId) -> StoreResult<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT step FROM task_graphs WHERE task_id=?1 AND run_start IS NULL",
            [task.as_str()],
            |row| row.get(0),
        )
        .optional()?)
}

fn has_prior_work(conn: &Connection, task: &TaskId) -> StoreResult<bool> {
    if super::task_started::task_begun_in(conn, task)? {
        return Ok(true);
    }
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pull_requests WHERE task_id=?1)
            OR EXISTS(SELECT 1 FROM graph_processes WHERE task_id=?1)
            OR EXISTS(SELECT 1 FROM workspaces WHERE work_id=?1)
            OR EXISTS(SELECT 1 FROM agent_sessions WHERE task_id=?1)",
        [task.as_str()],
        |row| row.get(0),
    )?)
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

fn task_wave_scope(wave: Option<&WaveId>, parameter: &str) -> String {
    match wave {
        Some(_) => {
            let subtree = crate::work::ancestry::wave_work_subtree(parameter);
            format!("t.id IN (SELECT id FROM ({subtree}) WHERE is_task)")
        }
        None => format!("{parameter} IS NULL"),
    }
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

/// When a closed Task closed, as RFC 3339 text: abandonment, else completion,
/// else its last update. Orders the closed-Task pages.
const TASK_CLOSED_AT: &str = "CASE WHEN t.abandoned_at IS NOT NULL
    THEN strftime('%Y-%m-%dT%H:%M:%SZ',t.abandoned_at,'unixepoch')
    ELSE COALESCE(t.planning_completed_at,strftime('%Y-%m-%dT%H:%M:%SZ',t.updated_at,'unixepoch')) END";

#[derive(Debug)]
pub struct WorkRetirement {
    pub parent: loopflow_model::id::WorkId,
    pub children: Vec<TaskId>,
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
}

#[cfg(any(test, feature = "test-support"))]
impl SqliteStore {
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

    use loopflow_model::durable::{ProjectId, TaskId};
    use loopflow_model::id::WaveId;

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
                    id: TaskId::new(),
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
                    id: TaskId::new(),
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
        let tasks: Vec<TaskId> = [&oldest, &kept, &newest]
            .into_iter()
            .map(|project| {
                let task = TaskId::new();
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
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&actions).unwrap(),
            serde_json::json!([
                ["create", "queued", [unknown, desired], null, null, null],
                ["move", "sent", desired, old_remote, old_remote, null],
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
            let task = TaskId::new();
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
