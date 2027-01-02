//! The Machine-local workspace registry. Git facts are checked by the caller.

use std::path::{Path, PathBuf};

use loopflow_model::durable::RepositoryId;
use loopflow_model::id::{WorkId, WorkspaceId};
use loopflow_model::plan::{PublishedPrPhase, PublishedPullRequest, WorkValue as Edit};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use time::OffsetDateTime;

use super::children::{invalid_column, task_on};
use super::{planning_write, SqliteStore};
use crate::work::edit::WorkEdit;
use crate::work::task::{
    CiObservation, GithubObservation, GithubPr, PrMergeRequest, PrPhase, PrPresentation,
    PrPublication, Task, TaskPr, TaskPrId,
};
use crate::{StoreError, StoreResult};

#[derive(Debug, Clone)]
pub struct WorkspaceRecord {
    pub id: WorkspaceId,
    pub work_id: Option<WorkId>,
    pub repo_id: RepositoryId,
    pub path: PathBuf,
    pub branch: String,
    pub base_commit: String,
    pub stack_parent_work_id: Option<WorkId>,
    pub stack_parent_branch: Option<String>,
    pub ended_at: Option<i64>,
}

#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub enum WorkspaceSyncParent<'a> {
    Keep,
    Clear,
    TaskPr(&'a TaskPrId),
}

#[derive(Debug)]
pub struct CurrentPr {
    pub github: Option<GithubPr>,
    pub merge: Option<PrMergeRequest>,
    pub active: bool,
}

#[derive(Debug)]
pub struct AttachedPr {
    pub id: TaskPrId,
    pub sequence: u32,
    pub opened: bool,
}

const COLUMNS: &str =
    "id,work_id,repo_id,path,branch,base_commit,stack_parent_work_id,stack_parent_branch,ended_at";

pub(crate) const WORKSPACE_PR: &str =
    "SELECT github_number,github_url,github_head_sha,merge_mode,merge_requested_at,merge_head_sha,
            merge_commit IS NULL AND abandoned_at IS NULL
     FROM pull_requests WHERE workspace_id=?1 AND historical=0";

pub(crate) const RESERVE_WORKSPACE_PR: &str =
    "UPDATE pull_requests SET publication_requested_at=COALESCE(publication_requested_at,?2),
            updated_at=?2
     WHERE workspace_id=?1 AND historical=0
        AND merge_commit IS NULL AND abandoned_at IS NULL";

pub(crate) const ATTACH_WORKSPACE_PR: &str =
    "UPDATE pull_requests SET github_number=?2,github_url=?3,github_head_sha=?4,
            publication_requested_at=COALESCE(publication_requested_at,?5),updated_at=?5,
            merge_mode=CASE WHEN NOT ?6 THEN merge_mode END,
            merge_requested_at=CASE WHEN NOT ?6 THEN merge_requested_at END,
            merge_head_sha=CASE WHEN NOT ?6 THEN merge_head_sha END
     WHERE workspace_id=?1 AND historical=0
        AND merge_commit IS NULL AND abandoned_at IS NULL
        AND (github_number IS NULL OR (github_number=?2 AND github_url=?3))
        AND (?6 OR merge_head_sha IS NULL OR merge_head_sha=?4)
        AND EXISTS(SELECT 1 FROM workspaces WHERE id=?1 AND ended_at IS NULL)
     RETURNING id,sequence,task_id";

pub(crate) const RECORD_WORKSPACE_PR_COPY: &str =
    "UPDATE pull_requests SET pr_title=?2,pr_body=?3,pr_copy_head_sha=?4,updated_at=?5
     WHERE workspace_id=?1 AND historical=0
        AND publication_requested_at IS NOT NULL AND merge_commit IS NULL AND abandoned_at IS NULL
        AND (task_id IS NULL OR ?6)
        AND (merge_head_sha IS NULL OR merge_head_sha=?4)
        AND EXISTS(SELECT 1 FROM workspaces WHERE id=?1 AND ended_at IS NULL)";

// Keep the registry key identical to the directory prefixes used by Session reads.
fn path_key(path: &Path) -> std::borrow::Cow<'_, str> {
    path.components().as_path().to_string_lossy()
}

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<WorkspaceRecord> {
    Ok(WorkspaceRecord {
        id: WorkspaceId::from_raw(r.get::<_, String>(0)?),
        work_id: r.get(1)?,
        repo_id: r.get(2)?,
        path: PathBuf::from(r.get::<_, String>(3)?),
        branch: r.get(4)?,
        base_commit: r.get(5)?,
        stack_parent_work_id: r.get(6)?,
        stack_parent_branch: r.get(7)?,
        ended_at: r.get(8)?,
    })
}

pub(super) fn workspace_in(
    conn: &Connection,
    id: &WorkspaceId,
) -> StoreResult<Option<WorkspaceRecord>> {
    Ok(conn
        .prepare_cached(&format!("SELECT {COLUMNS} FROM workspaces WHERE id=?1"))?
        .query_row([id.as_str()], row)
        .optional()?)
}

pub(super) fn live_workspace_in(
    conn: &Connection,
    id: &WorkspaceId,
) -> StoreResult<Option<WorkspaceRecord>> {
    Ok(conn
        .query_row(
            &format!("SELECT {COLUMNS} FROM workspaces WHERE id=?1 AND ended_at IS NULL"),
            [id.as_str()],
            row,
        )
        .optional()?)
}

/// Live Workspaces of a single Work.
pub(super) fn live_workspaces_in(
    conn: &Connection,
    work: &WorkId,
) -> StoreResult<Vec<WorkspaceRecord>> {
    let mut query = conn.prepare_cached(&format!(
        "SELECT {COLUMNS} FROM workspaces WHERE ended_at IS NULL AND work_id=?1 ORDER BY id"
    ))?;
    let rows = query.query_map([work.as_str()], row)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub(super) fn listed_workspaces_in(
    conn: &Connection,
    work: Option<&WorkId>,
) -> StoreResult<Vec<WorkspaceRecord>> {
    let filter = if work.is_some() { "AND work_id=?1" } else { "" };
    let mut query = conn.prepare_cached(&format!(
        "SELECT {COLUMNS} FROM workspaces WHERE ended_at IS NULL {filter} ORDER BY branch, path"
    ))?;
    let rows = query.query_map(rusqlite::params_from_iter(work.map(WorkId::as_str)), row)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn workspace_pr_in(conn: &Connection, id: &WorkspaceId) -> StoreResult<Option<CurrentPr>> {
    Ok(conn
        .prepare_cached(WORKSPACE_PR)?
        .query_row([id.as_str()], |row| {
            Ok(CurrentPr {
                github: read_github_pr(row, 0, 1, 2)?,
                merge: read_merge_request(row, 3, 4, 5)?,
                active: row.get(6)?,
            })
        })
        .optional()?)
}

fn task_workspace_id(conn: &Connection, task_id: &WorkId) -> StoreResult<WorkspaceId> {
    conn.query_row(
        "SELECT id FROM workspaces WHERE work_id=?1 AND ended_at IS NULL
            AND repo_id=(SELECT repository_id FROM tasks WHERE id=?1)",
        [task_id.as_str()],
        |row| Ok(WorkspaceId::from_raw(row.get::<_, String>(0)?)),
    )
    .optional()?
    .ok_or(StoreError::NotFound)
}

fn sync_workspace_in(
    conn: &Connection,
    id: &WorkspaceId,
    base: &str,
    parent: WorkspaceSyncParent<'_>,
    updated_at: OffsetDateTime,
) -> StoreResult<()> {
    let owner: Option<String> = conn
        .query_row(
            "UPDATE workspaces SET base_commit=?2,
                parent_pr_id=CASE WHEN ?3 THEN parent_pr_id ELSE ?4 END,
                stack_parent_work_id=CASE WHEN ?3 THEN stack_parent_work_id
                     ELSE (SELECT task_id FROM pull_requests WHERE id=?4) END,
                stack_parent_branch=CASE WHEN ?3 THEN stack_parent_branch
                     ELSE (SELECT branch FROM pull_requests WHERE id=?4) END
             WHERE id=?1 AND ended_at IS NULL RETURNING work_id",
            params![
                id.as_str(),
                base,
                matches!(parent, WorkspaceSyncParent::Keep),
                match parent {
                    WorkspaceSyncParent::TaskPr(id) => Some(id.as_str()),
                    _ => None,
                },
            ],
            |row| row.get(0),
        )
        .optional()?
        .ok_or(StoreError::NotFound)?;
    if let Some(owner) = owner {
        conn.execute(
            "UPDATE tasks SET updated_at=?2 WHERE id=?1",
            params![owner, updated_at.unix_timestamp()],
        )?;
    }
    Ok(())
}

impl SqliteStore {
    pub fn live_workspaces(&self) -> StoreResult<Vec<WorkspaceRecord>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        listed_workspaces_in(&conn, None)
    }

    pub fn live_workspace(&self, id: &WorkspaceId) -> StoreResult<Option<WorkspaceRecord>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        live_workspace_in(&conn, id)
    }

    pub fn live_task_workspace(
        &self,
        task: &WorkId,
        repo: &RepositoryId,
    ) -> StoreResult<Option<WorkspaceRecord>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut query = conn.prepare_cached(&format!(
            "SELECT {COLUMNS} FROM workspaces WHERE work_id=?1 AND repo_id=?2 AND ended_at IS NULL"
        ))?;
        Ok(query
            .query_row(params![task.as_str(), repo.as_str()], row)
            .optional()?)
    }

    pub fn workspace_at(&self, path: &Path) -> StoreResult<Option<WorkspaceRecord>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM workspaces WHERE path=?1 AND ended_at IS NULL"),
                [path_key(path)],
                row,
            )
            .optional()?)
    }

    pub fn workspaces_on_branch(
        &self,
        repo: &RepositoryId,
        branch: &str,
    ) -> StoreResult<Vec<WorkspaceRecord>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut query = conn.prepare_cached(&format!(
            "SELECT {COLUMNS} FROM workspaces WHERE repo_id=?1 AND branch=?2 AND ended_at IS NULL"
        ))?;
        let records = query.query_map(params![repo.as_str(), branch], row)?;
        Ok(records.collect::<Result<_, _>>()?)
    }

    pub fn reserve_workspace(
        &self,
        repo: &RepositoryId,
        path: &Path,
        branch: &str,
        base_commit: &str,
        slug: &str,
        stack_parent_branch: Option<&str>,
    ) -> StoreResult<WorkspaceRecord> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.query_row(
            &format!(
                "INSERT INTO workspaces(repo_id,path,branch,base_commit,slug,stack_parent_branch)
             VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(path) WHERE ended_at IS NULL DO NOTHING
             RETURNING {COLUMNS}"
            ),
            params![
                repo.as_str(),
                path_key(path),
                branch,
                base_commit,
                slug,
                stack_parent_branch
            ],
            row,
        )
        .optional()?
        .ok_or_else(|| {
            StoreError::InvalidAuthority(format!(
                "Workspace path {} is already reserved",
                path.display()
            ))
        })
    }

    pub fn sync_workspace(
        &self,
        id: &WorkspaceId,
        base: &str,
        parent: WorkspaceSyncParent<'_>,
        updated_at: OffsetDateTime,
    ) -> StoreResult<()> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        sync_workspace_in(&tx, id, base, parent, updated_at)?;
        tx.commit()?;
        Ok(())
    }

    pub fn workspace_pr(&self, id: &WorkspaceId) -> StoreResult<Option<CurrentPr>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        workspace_pr_in(&conn, id)
    }

    /// Reserve before the create; a retry uses the same row even without a
    /// provider number. The partial index includes the pre-network intent.
    pub fn reserve_workspace_pr(&self, id: &WorkspaceId, now: OffsetDateTime) -> StoreResult<()> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let owner: Option<WorkId> = tx
            .query_row(
                "SELECT work_id FROM workspaces WHERE id=?1 AND ended_at IS NULL",
                [id.as_str()],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(StoreError::NotFound)?;
        let now = now.unix_timestamp();
        if let Some(owner) = &owner {
            let conflict = tx
                .query_row(
                    "SELECT id,github_number,github_url FROM pull_requests
                     WHERE task_id=?1 AND historical=0 AND workspace_id IS NOT ?2
                       AND merge_commit IS NULL AND abandoned_at IS NULL
                     ORDER BY sequence DESC LIMIT 1",
                    params![owner, id.as_str()],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, Option<u32>>(1)?,
                            row.get::<_, Option<String>>(2)?,
                        ))
                    },
                )
                .optional()?;
            if let Some((pr, number, url)) = conflict {
                let reference = match (number, url) {
                    (Some(number), Some(url)) => format!("#{number}, {url}"),
                    (Some(number), None) => format!("#{number}"),
                    (None, _) => pr,
                };
                return Err(StoreError::InvalidAuthority(format!(
                    "Work has an unsettled pull request outside this Workspace ({reference})"
                )));
            }
        }
        if tx.execute(RESERVE_WORKSPACE_PR, params![id.as_str(), now])? != 0 {
            tx.commit()?;
            return Ok(());
        }
        let sequence = match owner {
            Some(owner) => {
                let archived = tx.execute(
                    "UPDATE pull_requests SET historical=1 WHERE task_id=?1 AND historical=0
                        AND (merge_commit IS NOT NULL OR abandoned_at IS NOT NULL)",
                    [owner.as_str()],
                )?;
                if archived != 0 {
                    super::work_local::clear_completion_in(&tx, &owner)?;
                }
                next_task_pr_sequence_in(&tx, &owner)?
            }
            None => 1,
        };
        tx.execute(
            "INSERT INTO pull_requests(id,workspace_id,task_id,sequence,slug,branch,base_commit,
                 parent_pr_id,publication_requested_at,created_at,updated_at)
             SELECT ?2,id,work_id,?3,slug,branch,base_commit,parent_pr_id,?4,?4,?4
             FROM workspaces WHERE id=?1",
            params![id.as_str(), TaskPrId::new().as_str(), sequence, now],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn attach_workspace_pr(
        &self,
        id: &WorkspaceId,
        github: &GithubPr,
        clear_merge: bool,
        now: OffsetDateTime,
    ) -> StoreResult<AttachedPr> {
        if github.url.trim().is_empty() {
            return Err(StoreError::InvalidData(
                "GitHub PR URL cannot be empty".into(),
            ));
        }
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = workspace_pr_in(&tx, id)?;
        let (pr_id, sequence, owner) = tx
            .query_row(
                ATTACH_WORKSPACE_PR,
                params![
                    id.as_str(),
                    github.number,
                    github.url,
                    github.head_sha,
                    now.unix_timestamp(),
                    clear_merge
                ],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get(1)?,
                        row.get::<_, Option<WorkId>>(2)?,
                    ))
                },
            )
            .optional()?
            .ok_or_else(|| {
                StoreError::InvalidAuthority(
                    "Workspace cannot attach this pull request or change its armed head".into(),
                )
            })?;
        let opened = current.is_some_and(|pr| pr.github.is_none());
        if let Some(owner) = owner.filter(|_| opened) {
            write_published_pr(
                &tx,
                &owner,
                PublishedPullRequest {
                    merged_at: None,
                    number: github.number,
                    url: github.url.clone(),
                    phase: PublishedPrPhase::Open,
                },
            )?;
        }
        tx.commit()?;
        Ok(AttachedPr {
            id: TaskPrId::from_raw(pr_id),
            sequence,
            opened,
        })
    }

    pub fn record_workspace_pr_copy(
        &self,
        id: &WorkspaceId,
        copy: &PrPresentation,
        now: OffsetDateTime,
    ) -> StoreResult<()> {
        let complete = [&copy.title, &copy.body, &copy.head_sha]
            .into_iter()
            .all(|value| !value.trim().is_empty());
        let changed = self.conn.lock().expect("store mutex poisoned").execute(
            RECORD_WORKSPACE_PR_COPY,
            params![
                id.as_str(),
                copy.title,
                copy.body,
                copy.head_sha,
                now.unix_timestamp(),
                complete
            ],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    pub fn settle_unowned_pr(
        &self,
        id: &WorkspaceId,
        number: u32,
        merge: Option<&str>,
    ) -> StoreResult<()> {
        let changed = self.conn.lock().expect("store mutex poisoned").execute(
            "UPDATE pull_requests SET merge_commit=?3,
                abandoned_at=CASE WHEN ?3 IS NULL THEN unixepoch() END,
                historical=1,updated_at=unixepoch()
             WHERE workspace_id=?1 AND historical=0 AND task_id IS NULL AND github_number=?2",
            params![id.as_str(), number, merge],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    pub fn end_pruned_workspace(&self, id: &WorkspaceId) -> StoreResult<()> {
        self.conn.lock().expect("store mutex poisoned").execute(
            &format!(
                "UPDATE workspaces SET ended_at=unixepoch()
             WHERE id=?1 AND ended_at IS NULL AND (work_id IS NULL OR EXISTS (
             SELECT 1 FROM tasks t WHERE t.id=workspaces.work_id AND NOT {}))",
                super::durable::task_open_sql("t")
            ),
            [id.as_str()],
        )?;
        Ok(())
    }

    pub fn end_unowned_workspace(&self, id: &WorkspaceId) -> StoreResult<bool> {
        let changed = self.conn.lock().expect("store mutex poisoned").execute(
            "UPDATE workspaces SET ended_at=unixepoch()
             WHERE id=?1 AND work_id IS NULL AND ended_at IS NULL",
            [id.as_str()],
        )?;
        Ok(changed == 1)
    }
}

/// Inspection must not initialize or migrate a registry.
pub fn read_workspaces_at(
    database: &Path,
    paths: &[PathBuf],
) -> StoreResult<std::collections::HashMap<PathBuf, WorkspaceRecord>> {
    if !database
        .try_exists()
        .map_err(|err| StoreError::InvalidData(format!("{}: {err}", database.display())))?
    {
        return Ok(Default::default());
    }
    let mut conn = super::open_unmigrated(database)?;
    let snapshot = conn.savepoint()?;
    if !super::has_workspaces(&snapshot)? {
        return Ok(Default::default());
    }
    let mut query = snapshot.prepare_cached(&format!(
        "SELECT {COLUMNS} FROM workspaces WHERE path=?1 AND ended_at IS NULL"
    ))?;
    let mut workspaces = std::collections::HashMap::new();
    for path in paths {
        if let Some(workspace) = query.query_row([path_key(path)], row).optional()? {
            workspaces.insert(path.clone(), workspace);
        }
    }
    Ok(workspaces)
}

/// Read only enough registration to preview placement without preparing the store.
pub fn read_placement_registration(
    database: &Path,
    repo: &str,
) -> StoreResult<(Option<RepositoryId>, Vec<PathBuf>)> {
    if !database
        .try_exists()
        .map_err(|err| StoreError::InvalidData(format!("{}: {err}", database.display())))?
    {
        return Ok((None, Vec::new()));
    }
    let mut conn = super::open_unmigrated(database)?;
    let snapshot = conn.savepoint()?;
    if !super::has_workspaces(&snapshot)? {
        return Ok((None, Vec::new()));
    }
    let id = super::repositories::repository_id_in(&snapshot, repo)?;
    let paths = if id.is_none() {
        super::repositories::repository_paths_in(&snapshot)?
    } else {
        Vec::new()
    };
    Ok((id, paths))
}

impl SqliteStore {
    pub fn sync_task_placement(
        &self,
        task_id: &WorkId,
        new_base: &str,
        parent_pr_id: Option<&TaskPrId>,
        updated_at: OffsetDateTime,
    ) -> StoreResult<()> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let id = task_workspace_id(&tx, task_id)?;
        sync_workspace_in(
            &tx,
            &id,
            new_base,
            parent_pr_id.map_or(WorkspaceSyncParent::Clear, WorkspaceSyncParent::TaskPr),
            updated_at,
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
        if !parent.is_active() {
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
        let id = task_workspace_id(&tx, &child.id).map_err(|err| match err {
            StoreError::NotFound => StoreError::InvalidAuthority(
                "Task is not checked out on this Machine; stack it where it runs".into(),
            ),
            err => err,
        })?;
        sync_workspace_in(
            &tx,
            &id,
            base_commit,
            WorkspaceSyncParent::TaskPr(parent_id),
            OffsetDateTime::now_utc(),
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn insert_task_pr(&self, pr: &TaskPr) -> StoreResult<()> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(previous) = active_task_pr_on(&tx, &pr.task_id)? {
            if !previous.is_active() && pr.sequence > previous.sequence {
                tx.execute(
                    "UPDATE pull_requests SET historical=1 WHERE id=?1",
                    [previous.id.as_str()],
                )?;
                super::work_local::clear_completion_in(&tx, &pr.task_id)?;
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
        update_task_pr(&tx, pr)?;
        tx.commit()?;
        Ok(())
    }

    pub fn next_task_pr_sequence(&self, task: &WorkId) -> StoreResult<u32> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        next_task_pr_sequence_in(&conn, task)
    }

    pub fn task_prs(&self, task_id: &WorkId) -> StoreResult<Vec<TaskPr>> {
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

    /// A closed, unmerged stack parent follows its Task's current PR.
    pub fn current_parent_pr(&self, id: &TaskPrId) -> StoreResult<Option<TaskPr>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.savepoint()?;
        let Some(parent) = task_pr_on(&tx, id)? else {
            return Ok(None);
        };
        if parent.abandoned_at.is_some() && parent.merge_commit.is_none() {
            return Ok(Some(
                active_task_pr_on(&tx, &parent.task_id)?.unwrap_or(parent),
            ));
        }
        Ok(Some(parent))
    }

    pub fn active_task_pr(&self, task_id: &WorkId) -> StoreResult<Option<TaskPr>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        active_task_pr_on(&conn, task_id)
    }

    pub fn settle_task_pr_merged(
        &self,
        settled: &TaskPr,
        merged_at: Option<OffsetDateTime>,
    ) -> StoreResult<crate::TaskPrMergeEvidenceOutcome> {
        validate_task_pr(settled)?;
        if settled.phase() != PrPhase::Merged {
            return Err(StoreError::InvalidData(
                "Task PR merge transition requires a merged PR".into(),
            ));
        }
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let outcome = settle_task_pr_merged_in(&transaction, settled, merged_at)?;
        transaction.commit()?;
        Ok(outcome)
    }
}

pub(super) fn write_task_checkout_in(conn: &Connection, task: &Task) -> StoreResult<()> {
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
            path_key(path),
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

/// Placement can give already published unowned work a Task. Keep the
/// existing reservation and PR ID rather than opening a second local delivery.
pub(super) fn claim_workspace_pr(
    conn: &Connection,
    task: &Task,
    discovered: &TaskPr,
) -> StoreResult<bool> {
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
    if let Some(pr) = task_pr_on(conn, &TaskPrId::from_raw(id))? {
        publish_task_pr(conn, &pr)?;
    }
    Ok(true)
}

pub(super) fn validate_task_pr(pr: &TaskPr) -> StoreResult<()> {
    pr.validate()
        .map_err(|error| StoreError::InvalidData(error.to_string()))
}

pub(super) fn release_task_workspace_in(tx: &Connection, task: &WorkId) -> StoreResult<()> {
    let id = [task.as_str()];
    tx.execute(
        "UPDATE workspaces SET ended_at=unixepoch() WHERE work_id=?1 AND ended_at IS NULL",
        id,
    )?;
    tx.execute(
        "UPDATE pull_requests SET historical=1 WHERE task_id=?1 AND historical=0
         AND workspace_id IS NOT NULL AND merge_commit IS NULL AND abandoned_at IS NULL",
        id,
    )?;
    Ok(())
}

pub(super) fn archive_abandoned_prs(conn: &Connection, task: &WorkId) -> StoreResult<()> {
    conn.execute(
        "UPDATE pull_requests SET historical=1
         WHERE task_id=?1 AND historical=0 AND abandoned_at IS NOT NULL",
        [task.as_str()],
    )?;
    Ok(())
}

/// An offline identity repair changes the plan of both ended and live
/// Workspaces. Their paths, Work IDs and pull requests stay put.
pub(crate) fn reconcile_repository(
    conn: &Connection,
    source: &str,
    target: &str,
) -> rusqlite::Result<usize> {
    conn.execute(
        "UPDATE workspaces SET repo_id=?2 WHERE repo_id=?1",
        [source, target],
    )
}

// Keep checkout paths in the same relocation transaction as their repository.
pub(super) fn relocate_workspaces(
    conn: &Connection,
    source: &str,
    destination: &str,
) -> StoreResult<()> {
    conn.execute(
        "UPDATE workspaces SET path=?2 || substr(path,length(?1)+1)
         WHERE ended_at IS NULL AND repo_id IN (SELECT id FROM repository_plans WHERE repo=?2)
           AND (path=?1 OR instr(path,?1||'/')=1)",
        params![source, destination],
    )?;
    Ok(())
}

pub(super) const TASK_PR_COLUMNS: &str = "SELECT
    id, task_id, sequence, slug, branch, base_commit,
    publication_requested_at, github_number, github_url,
    merge_commit, abandoned_at, created_at, updated_at,
    github_head_sha, ci_observation, parent_pr_id, github_observation,
    linear_attachment_id, linear_comment_id, linear_link_error,
    merge_mode, merge_requested_at, merge_head_sha,
    pr_title, pr_body, pr_copy_head_sha, workspace_id
    FROM pull_requests";
pub(super) fn next_task_pr_sequence_in(conn: &Connection, task: &WorkId) -> StoreResult<u32> {
    Ok(conn.query_row(
        "SELECT COALESCE(MAX(sequence),0)+1 FROM pull_requests WHERE task_id=?1",
        [task.as_str()],
        |row| row.get(0),
    )?)
}

fn publish_task_pr(conn: &Connection, pr: &TaskPr) -> StoreResult<()> {
    let Some(github) = pr.github() else {
        return Ok(());
    };
    let phase = match pr.phase() {
        PrPhase::Abandoned => PublishedPrPhase::Abandoned,
        PrPhase::Merged => PublishedPrPhase::Merged,
        _ => PublishedPrPhase::Open,
    };
    let merged_at = if phase == PublishedPrPhase::Merged {
        conn.query_row(
            "SELECT merged_at FROM pull_requests WHERE id=?1",
            [pr.id.as_str()],
            |row| row.get(0),
        )?
    } else {
        None
    };
    write_published_pr(
        conn,
        &pr.task_id,
        PublishedPullRequest {
            merged_at,
            number: github.number,
            url: github.url.clone(),
            phase,
        },
    )
}

fn write_published_pr(
    conn: &Connection,
    task: &WorkId,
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

pub(super) fn insert_task_pr(conn: &Connection, pr: &TaskPr) -> StoreResult<()> {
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
    publish_task_pr(conn, pr)
}

fn update_task_pr(conn: &Connection, pr: &TaskPr) -> StoreResult<()> {
    validate_task_pr(pr)?;
    let publication = pr.publication.as_ref();
    let presentation = publication.and_then(|publication| publication.presentation.as_ref());
    let github = publication.and_then(|publication| publication.github.as_ref());
    let merge = publication.and_then(|publication| publication.merge.as_ref());
    // Compare with the previous local observation. Updating CI or the PR's
    // head must not overwrite a publication state already read from the hub.
    let (already_merged, publication_changed) = conn
        .prepare_cached(
            "SELECT merge_commit IS NOT NULL, historical=0 AND (
            github_number IS NOT ?2 OR github_url IS NOT ?3 OR
            (github_number IS NOT NULL AND
             ((merge_commit IS NOT NULL) IS NOT ?4 OR (abandoned_at IS NOT NULL) IS NOT ?5))
         ) FROM pull_requests WHERE id=?1 AND task_id IS NOT NULL",
        )?
        .query_row(
            params![
                pr.id.as_str(),
                github.map(|github| github.number),
                github.map(|github| &github.url),
                pr.merge_commit.is_some(),
                pr.abandoned_at.is_some(),
            ],
            |row| Ok((row.get::<_, bool>(0)?, row.get::<_, bool>(1)?)),
        )
        .optional()?
        .ok_or(StoreError::NotFound)?;
    // GitHub can reopen a closed PR. Only a merge is final.
    if already_merged {
        let current = task_pr_on(conn, &pr.id)?.ok_or(StoreError::NotFound)?;
        if same_task_pr(&current, pr) {
            return Ok(());
        }
        return Err(StoreError::InvalidData(format!(
            "Task PR {} is already merged",
            pr.id
        )));
    }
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
    if changed == 0 {
        return Err(StoreError::NotFound);
    }
    if publication_changed {
        publish_task_pr(conn, pr)?;
    }
    Ok(())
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

pub(super) fn task_pr_on(conn: &Connection, pr_id: &TaskPrId) -> StoreResult<Option<TaskPr>> {
    conn.prepare_cached(&format!(
        "{TASK_PR_COLUMNS} WHERE id=?1 AND task_id IS NOT NULL"
    ))?
    .query_row(params![pr_id.as_str()], map_task_pr_row)
    .optional()
    .map_err(StoreError::from)
}

pub(super) fn workspace_task_prs_in(
    conn: &Connection,
    ids: &str,
) -> StoreResult<std::collections::HashMap<WorkspaceId, super::machine_state::WorkspacePr>> {
    let mut query = conn.prepare_cached(&format!(
        "{TASK_PR_COLUMNS} WHERE workspace_id IN (SELECT value FROM json_each(?1)) AND historical=0"
    ))?;
    let rows = query.query_map([ids], |row| {
        Ok((
            WorkspaceId::from_raw(row.get::<_, String>("workspace_id")?),
            map_task_pr_row(row)?,
        ))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub(super) fn active_task_pr_on(
    conn: &Connection,
    task_id: &WorkId,
) -> StoreResult<Option<TaskPr>> {
    let query = format!(
        "{TASK_PR_COLUMNS}
         WHERE task_id=?1 AND historical=0 ORDER BY sequence DESC LIMIT 1"
    );
    conn.query_row(&query, [task_id.as_str()], map_task_pr_row)
        .optional()
        .map_err(StoreError::from)
}

fn settle_task_pr_merged_in(
    conn: &Connection,
    settled: &TaskPr,
    merged_at: Option<OffsetDateTime>,
) -> StoreResult<crate::TaskPrMergeEvidenceOutcome> {
    let (accepted_at, already_merged) = conn
        .query_row(
            "SELECT merged_at,merge_commit IS NOT NULL FROM pull_requests WHERE id=?1",
            [settled.id.as_str()],
            |row| Ok((row.get::<_, Option<i64>>(0)?, row.get::<_, bool>(1)?)),
        )
        .optional()?
        .ok_or(StoreError::NotFound)?;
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

    // The first settlement publishes the PR as part of update_task_pr.
    if outcome == crate::TaskPrMergeEvidenceOutcome::Accepted {
        conn.execute(
            "UPDATE pull_requests SET merged_at=?2 WHERE id=?1",
            params![settled.id.as_str(), observed_at],
        )?;
    }
    update_task_pr(conn, settled)?;
    // Late evidence can belong to a PR since replaced locally or on another Machine.
    if already_merged && outcome == crate::TaskPrMergeEvidenceOutcome::Accepted {
        let current: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pull_requests p JOIN tasks t ON t.id=p.task_id
             WHERE p.id=?1 AND json_extract(t.planning_pull_request,'$.phase')='merged'
             AND json_extract(t.planning_pull_request,'$.number')=p.github_number
             AND json_extract(t.planning_pull_request,'$.url')=p.github_url)",
            [settled.id.as_str()],
            |row| row.get(0),
        )?;
        if current {
            publish_task_pr(conn, settled)?;
        }
    }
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
}

fn read_github_pr(
    row: &rusqlite::Row<'_>,
    number: usize,
    url: usize,
    head: usize,
) -> rusqlite::Result<Option<GithubPr>> {
    match (row.get(number)?, row.get(url)?) {
        (Some(number), Some(url)) => Ok(Some(GithubPr {
            number,
            url,
            head_sha: row.get(head)?,
        })),
        (None, None) => Ok(None),
        _ => Err(invalid_column(
            number,
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "GitHub PR number and URL must both be present or absent",
            ),
        )),
    }
}

fn read_merge_request(
    row: &rusqlite::Row<'_>,
    mode: usize,
    requested_at: usize,
    head: usize,
) -> rusqlite::Result<Option<PrMergeRequest>> {
    match (
        row.get::<_, Option<String>>(mode)?,
        row.get::<_, Option<i64>>(requested_at)?,
        row.get::<_, Option<String>>(head)?,
    ) {
        (Some(value), Some(requested_at), Some(head_sha)) => Ok(Some(PrMergeRequest {
            mode: value.parse().map_err(|error| invalid_column(mode, error))?,
            requested_at: crate::rows::unix_to_datetime(requested_at),
            head_sha,
        })),
        (None, None, None) => Ok(None),
        _ => Err(invalid_column(
            mode,
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "PR merge request fields must all be present or absent",
            ),
        )),
    }
}

pub(super) fn map_task_pr_row<Owner: rusqlite::types::FromSql>(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<TaskPr<Owner>> {
    let publication_requested_at = row.get::<_, Option<i64>>(6)?;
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
    let merge = read_merge_request(row, 20, 21, 22)?;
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
            github: read_github_pr(row, 7, 8, 13)?,
            merge,
        }),
        None => None,
    };
    let pr = TaskPr {
        id: TaskPrId::from_raw(row.get::<_, String>(0)?),
        task_id: row.get(1)?,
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

#[cfg(test)]
pub(crate) fn seed_v5_merged_pr(conn: &Connection, task: &str, merged_at: i64) {
    conn.execute(
        "INSERT INTO pull_requests(
            id,task_id,sequence,slug,branch,base_commit,publication_requested_at,
            github_number,github_url,merge_commit,merged_at,created_at,updated_at
         ) VALUES('pr_11111111111111111111111111111111',?1,1,'pr','branch','base',1,
                  1,'https://github.com/a/b/pull/1','merged',?2,1,1)",
        params![task, merged_at],
    )
    .unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn github() -> GithubPr {
        GithubPr {
            number: 7,
            url: "https://example.test/pull/7".into(),
            head_sha: Some("head".into()),
        }
    }

    fn copy() -> PrPresentation {
        PrPresentation {
            title: "A single Workspace".into(),
            body: "Keep its pull request in one place.".into(),
            head_sha: "head".into(),
        }
    }

    fn place(store: &SqliteStore, task: &Task, placement: &TaskPr, path: &Path) -> WorkspaceRecord {
        let me = crate::test_fixture::ownership(
            store,
            store
                .new_task_scope(&task.repository_id, task.project_id.as_ref())
                .unwrap(),
        );
        store
            .place_task_prepared(&task.id, path, &placement.slug, placement, &me)
            .unwrap()
            .unwrap();
        store.workspace_at(path).unwrap().unwrap()
    }

    #[test]
    fn unowned_workspace_reuses_a_reservation_until_settlement() {
        let (_dir, store, task, _) = crate::test_fixture::task();
        let row = store
            .reserve_workspace(
                &task.repository_id,
                Path::new("/repo.loose"),
                "loose",
                "initial-base",
                "loose",
                Some("stack-parent"),
            )
            .unwrap();
        let (id, now, github, copy) = (&row.id, OffsetDateTime::now_utc(), github(), copy());
        assert!(store.workspace_pr(id).unwrap().is_none());
        assert!(matches!(
            store.attach_workspace_pr(id, &github, false, now),
            Err(StoreError::InvalidAuthority(_))
        ));
        assert!(matches!(
            store.record_workspace_pr_copy(id, &copy, now),
            Err(StoreError::NotFound)
        ));

        store.reserve_workspace_pr(id, now).unwrap();
        let first = store.attach_workspace_pr(id, &github, false, now).unwrap();
        assert!(first.opened);
        store.reserve_workspace_pr(id, now).unwrap();
        let retry = store.attach_workspace_pr(id, &github, false, now).unwrap();
        assert_eq!(retry.id, first.id);
        assert!(!retry.opened);
        let another = GithubPr {
            number: 8,
            ..github.clone()
        };
        assert!(matches!(
            store.attach_workspace_pr(id, &another, false, now),
            Err(StoreError::InvalidAuthority(_))
        ));
        store.record_workspace_pr_copy(id, &copy, now).unwrap();
        store
            .sync_workspace(id, "new-base", WorkspaceSyncParent::Keep, now)
            .unwrap();
        let synced = store.live_workspace(id).unwrap().unwrap();
        assert_eq!(synced.stack_parent_branch.as_deref(), Some("stack-parent"));
        store
            .sync_workspace(id, "new-base", WorkspaceSyncParent::Clear, now)
            .unwrap();
        let synced = store.live_workspace(id).unwrap().unwrap();
        assert!(synced.stack_parent_branch.is_none());

        store
            .settle_unowned_pr(id, github.number, Some("merged"))
            .unwrap();
        assert!(store.workspace_pr(id).unwrap().is_none());
        store.reserve_workspace_pr(id, now).unwrap();
        let second = store.attach_workspace_pr(id, &another, false, now).unwrap();
        assert_ne!(second.id, first.id);
        assert_eq!(second.sequence, 1);
        let conn = store.conn.lock().unwrap();
        let history: (bool, String, String) = conn
            .query_row(
                "SELECT historical, pr_title, base_commit FROM pull_requests WHERE id=?1",
                [first.id.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(history, (true, copy.title, "new-base".into()));
    }

    fn open_pr(now: OffsetDateTime) -> (tempfile::TempDir, SqliteStore, TaskPr) {
        let (dir, store, task, placement) = crate::test_fixture::task();
        store.seed_unplaced_task(&task);
        let row = place(&store, &task, &placement, task.worktree().unwrap());
        store.reserve_workspace_pr(&row.id, now).unwrap();
        store
            .attach_workspace_pr(&row.id, &github(), false, now)
            .unwrap();
        let pr = store.active_task_pr(&task.id).unwrap().unwrap();
        (dir, store, pr)
    }

    #[test]
    fn abandoned_pr_can_settle_as_merged_but_cannot_then_be_closed() {
        let now = OffsetDateTime::now_utc();
        let (_dir, store, open) = open_pr(now);
        let mut closed = open.clone();
        closed.abandoned_at = Some(now);
        store.update_task_pr(&closed).unwrap();
        store.update_task_pr(&open).expect("reopen");
        assert_eq!(
            store.task_pr(&open.id).unwrap().unwrap().phase(),
            PrPhase::Open
        );
        store.update_task_pr(&closed).unwrap();

        let mut merged = open.clone();
        merged.merge_commit = Some("abc".into());
        store.update_task_pr(&merged).unwrap();
        store.update_task_pr(&merged).expect("repeat merge");
        let mut different_commit = merged.clone();
        different_commit.merge_commit = Some("def".into());
        assert!(matches!(
            store.settle_task_pr_merged(&different_commit, Some(now - time::Duration::SECOND)),
            Err(StoreError::InvalidData(_))
        ));
        let mut different_publication = merged.clone();
        different_publication
            .publication
            .as_mut()
            .unwrap()
            .presentation = Some(copy());
        for rejected in [open, closed, different_commit, different_publication] {
            assert!(matches!(
                store.update_task_pr(&rejected),
                Err(StoreError::InvalidData(_))
            ));
        }

        let saved = store.task_pr(&merged.id).unwrap().unwrap();
        assert_eq!(saved, merged);
        store.settle_task_pr_merged(&merged, Some(now)).unwrap();
        store
            .settle_task_pr_merged(&merged, Some(now))
            .expect("repeat merge evidence");
        let (number, _, detail) = store
            .landed_pr(None, None, merged.task_id.as_str())
            .unwrap()
            .unwrap();
        assert_eq!(number, github().number);
        assert_eq!(detail.merged_at.unwrap().0, now.unix_timestamp());
    }

    #[test]
    fn merge_evidence_requires_an_existing_pr_and_a_merge_commit() {
        let now = OffsetDateTime::now_utc();
        let (_dir, store, mut pr) = open_pr(now);
        for abandoned_at in [None, Some(now)] {
            pr.abandoned_at = abandoned_at;
            assert!(matches!(
                store.settle_task_pr_merged(&pr, Some(now)),
                Err(StoreError::InvalidData(_))
            ));
        }
        pr.id = TaskPrId::new();
        pr.abandoned_at = None;
        pr.merge_commit = Some("abc".into());
        assert!(matches!(
            store.settle_task_pr_merged(&pr, Some(now)),
            Err(StoreError::NotFound)
        ));
    }

    #[test]
    fn late_merge_time_does_not_replace_a_newer_publication() {
        let now = OffsetDateTime::now_utc();
        let (_dir, store, mut first) = open_pr(now);
        first.merge_commit = Some("abc".into());
        store.settle_task_pr_merged(&first, None).unwrap();
        let newer = PublishedPullRequest {
            number: 8,
            url: "https://example.test/pull/8".into(),
            phase: PublishedPrPhase::Merged,
            merged_at: Some(200),
        };
        crate::test_fixture::edit(
            &store,
            first.task_id.as_str(),
            &[Edit::TaskPullRequest(newer.clone())],
        )
        .unwrap();
        assert_eq!(
            store.settle_task_pr_merged(&first, Some(now)).unwrap(),
            crate::TaskPrMergeEvidenceOutcome::Accepted
        );
        let (number, _, detail) = store
            .landed_pr(None, None, first.task_id.as_str())
            .unwrap()
            .unwrap();
        assert_eq!(number, newer.number);
        assert_eq!(detail.merged_at.unwrap().0, 200);
    }

    #[test]
    fn owned_workspace_records_publication_and_releases_the_settled_reservation() {
        let (_dir, store, task, placement) = crate::test_fixture::task();
        store.seed_unplaced_task(&task);
        let row = place(&store, &task, &placement, task.worktree().unwrap());
        let (id, now, github, copy) = (&row.id, OffsetDateTime::now_utc(), github(), copy());
        store.reserve_workspace_pr(id, now).unwrap();
        let attached = store.attach_workspace_pr(id, &github, false, now).unwrap();
        assert!(attached.opened);
        let published: String = store
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT planning_pull_request FROM tasks WHERE id=?1",
                [task.id.as_str()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            serde_json::from_str::<PublishedPullRequest>(&published).unwrap(),
            PublishedPullRequest {
                merged_at: None,
                number: github.number,
                url: github.url.clone(),
                phase: PublishedPrPhase::Open,
            }
        );
        store.record_workspace_pr_copy(id, &copy, now).unwrap();
        store
            .sync_task_placement(&task.id, "advanced-base", None, now)
            .unwrap();
        store
            .request_task_completion(&task.id, None)
            .unwrap()
            .unwrap();

        let mut first = store.active_task_pr(&task.id).unwrap().unwrap();
        assert_eq!(first.id, attached.id);
        assert_eq!(first.presentation(), Some(&copy));
        assert_eq!(first.base_commit, "advanced-base");
        first.abandoned_at = Some(now);
        store.update_task_pr(&first).unwrap();
        assert!(!store.workspace_pr(id).unwrap().unwrap().active);
        assert!(store.task_completion_pending(&task.id).unwrap().is_some());

        store.reserve_workspace_pr(id, now).unwrap();
        let next = store.active_task_pr(&task.id).unwrap().unwrap();
        assert_eq!(next.sequence, 2);
        assert_eq!(next.phase(), PrPhase::Publishing);
        assert!(store.task_completion_pending(&task.id).unwrap().is_none());
        assert_eq!(store.task_prs(&task.id).unwrap().len(), 2);
        assert!(!store.task_pr(&first.id).unwrap().unwrap().is_active());
    }

    #[test]
    fn reservation_on_a_new_workspace_requires_the_previous_pr_to_settle() {
        let (_dir, store, task, placement) = crate::test_fixture::task();
        store.seed_unplaced_task(&task);
        let old = place(&store, &task, &placement, task.worktree().unwrap());
        let now = OffsetDateTime::now_utc();
        store.reserve_workspace_pr(&old.id, now).unwrap();
        store
            .attach_workspace_pr(&old.id, &github(), false, now)
            .unwrap();
        // Seed the checkout left behind by retirement without invoking filesystem cleanup.
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE workspaces SET ended_at=?2 WHERE id=?1",
                params![old.id.as_str(), now.unix_timestamp()],
            )
            .unwrap();
        let new = place(&store, &task, &placement, Path::new("/repo.reopened"));
        assert!(matches!(
            store.reserve_workspace_pr(&old.id, now),
            Err(StoreError::NotFound)
        ));
        assert!(matches!(
            store.reserve_workspace_pr(&new.id, now),
            Err(StoreError::InvalidAuthority(_))
        ));
        assert!(store.workspace_pr(&new.id).unwrap().is_none());
        let mut previous = store.active_task_pr(&task.id).unwrap().unwrap();
        previous.merge_commit = Some("merged".into());
        store.update_task_pr(&previous).unwrap();
        store.reserve_workspace_pr(&new.id, now).unwrap();
        assert!(store.workspace_pr(&old.id).unwrap().is_none());
        assert_eq!(store.active_task_pr(&task.id).unwrap().unwrap().sequence, 2);
        assert_eq!(store.task_prs(&task.id).unwrap().len(), 2);
    }

    #[test]
    fn workspace_attachment_keeps_an_armed_merge_until_revocation() {
        let (_dir, store, task, placement) = crate::test_fixture::task();
        store.seed_unplaced_task(&task);
        let workspace = place(&store, &task, &placement, task.worktree().unwrap());
        let (id, now, github) = (&workspace.id, OffsetDateTime::now_utc(), github());
        store.reserve_workspace_pr(id, now).unwrap();
        store.attach_workspace_pr(id, &github, false, now).unwrap();
        store.record_workspace_pr_copy(id, &copy(), now).unwrap();
        let mut armed = store.active_task_pr(&task.id).unwrap().unwrap();
        armed.publication.as_mut().unwrap().merge = Some(PrMergeRequest {
            mode: crate::work::task::PrMergeMode::Auto,
            requested_at: now,
            head_sha: "head".into(),
        });
        store.update_task_pr(&armed).unwrap();
        for head_sha in [Some("new-head".into()), None] {
            let changed = GithubPr {
                head_sha,
                ..github.clone()
            };
            assert!(store.attach_workspace_pr(id, &changed, false, now).is_err());
            let current = store.workspace_pr(id).unwrap().unwrap();
            assert!(current.merge.is_some());
            assert_eq!(current.github, Some(github.clone()));
        }
        let changed = GithubPr {
            head_sha: Some("new-head".into()),
            ..github
        };
        assert!(
            !store
                .attach_workspace_pr(id, &changed, true, now)
                .unwrap()
                .opened
        );
        let current = store.workspace_pr(id).unwrap().unwrap();
        assert!(current.merge.is_none());
        assert_eq!(current.github, Some(changed));
    }

    #[test]
    fn workspace_delivery_keeps_the_pr_when_a_task_claims_the_checkout() {
        let (_dir, store, task, placement) = crate::test_fixture::task();
        let path = task.worktree().unwrap();
        store.seed_unplaced_task(&task);
        let row = store
            .reserve_workspace(
                &task.repository_id,
                path,
                &placement.branch,
                &placement.base_commit,
                &placement.slug,
                None,
            )
            .unwrap();
        let (now, github) = (OffsetDateTime::now_utc(), github());
        store.reserve_workspace_pr(&row.id, now).unwrap();
        let reserved = store
            .attach_workspace_pr(&row.id, &github, false, now)
            .unwrap();
        assert_eq!(place(&store, &task, &placement, path).id, row.id);
        let prs = store.task_prs(&task.id).unwrap();
        assert_eq!(prs.len(), 1);
        assert_eq!(prs[0].id, reserved.id);
        assert_eq!(prs[0].github(), Some(&github));
    }
}
