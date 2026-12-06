//! The Machine-local workspace registry. Git facts are checked by the caller.

use std::path::{Path, PathBuf};

use loopflow_model::durable::{RepositoryId, TaskId};
use loopflow_model::id::WorkspaceId;
use rusqlite::{params, Connection, OptionalExtension};

use super::SqliteStore;
use crate::work::task::{GithubPr, PrPresentation, TaskPrId};
use crate::{StoreError, StoreResult};

#[derive(Debug, Clone)]
pub struct WorkspaceRecord {
    pub id: WorkspaceId,
    pub work_id: Option<TaskId>,
    pub repo_id: RepositoryId,
    pub path: PathBuf,
    pub branch: String,
    pub base_commit: String,
    pub stack_parent_work_id: Option<TaskId>,
    pub stack_parent_branch: Option<String>,
}

const COLUMNS: &str =
    "id,work_id,repo_id,path,branch,base_commit,stack_parent_work_id,stack_parent_branch";

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<WorkspaceRecord> {
    Ok(WorkspaceRecord {
        id: WorkspaceId::from_raw(r.get::<_, String>(0)?),
        work_id: r.get::<_, Option<String>>(1)?.map(TaskId::from_raw),
        repo_id: RepositoryId::from_raw(r.get::<_, String>(2)?),
        path: PathBuf::from(r.get::<_, String>(3)?),
        branch: r.get(4)?,
        base_commit: r.get(5)?,
        stack_parent_work_id: r.get::<_, Option<String>>(6)?.map(TaskId::from_raw),
        stack_parent_branch: r.get(7)?,
    })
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

impl SqliteStore {
    pub fn live_workspace(&self, id: &WorkspaceId) -> StoreResult<Option<WorkspaceRecord>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        live_workspace_in(&conn, id)
    }

    pub fn workspace_at(&self, path: &Path) -> StoreResult<Option<WorkspaceRecord>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM workspaces WHERE path=?1 AND ended_at IS NULL"),
                [path.to_string_lossy()],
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
                path.to_string_lossy(),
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

    pub fn record_unowned_sync(
        &self,
        id: &WorkspaceId,
        base: &str,
        clear_stack: bool,
    ) -> StoreResult<()> {
        let changed = self.conn.lock().expect("store mutex poisoned").execute(
            "UPDATE workspaces SET base_commit=?2,
                stack_parent_branch=CASE WHEN ?3 THEN NULL ELSE stack_parent_branch END
             WHERE id=?1 AND work_id IS NULL AND ended_at IS NULL",
            params![id.as_str(), base, clear_stack],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    pub fn unowned_pr_number(&self, id: &WorkspaceId) -> StoreResult<Option<u32>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(conn
            .query_row(
                "SELECT github_number FROM pull_requests WHERE workspace_id=?1
             AND historical=0 AND workspace_id IS NOT NULL AND task_id IS NULL",
                [id.as_str()],
                |row| row.get::<_, Option<u32>>(0),
            )
            .optional()?
            .flatten())
    }

    /// Reserve before the create; a retry uses the same row even without a
    /// provider number. The partial index includes the pre-network intent.
    pub fn reserve_unowned_pr(&self, id: &WorkspaceId) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let changed = conn.execute(
            "INSERT INTO pull_requests(id,workspace_id,sequence,slug,branch,base_commit,parent_pr_id,
                 publication_requested_at,created_at,updated_at)
             SELECT ?2,id,1,slug,branch,base_commit,parent_pr_id,unixepoch(),unixepoch(),unixepoch()
             FROM workspaces WHERE id=?1 AND work_id IS NULL AND ended_at IS NULL
             ON CONFLICT(workspace_id) WHERE historical=0 AND workspace_id IS NOT NULL
             DO UPDATE SET updated_at=unixepoch() WHERE pull_requests.task_id IS NULL",
            params![id.as_str(), TaskPrId::new().as_str()],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    pub fn attach_unowned_pr(&self, id: &WorkspaceId, github: &GithubPr) -> StoreResult<()> {
        let changed = self.conn.lock().expect("store mutex poisoned").execute(
            "UPDATE pull_requests SET github_number=?2,github_url=?3,github_head_sha=?4,updated_at=unixepoch()
             WHERE workspace_id=?1 AND historical=0 AND task_id IS NULL
                AND (github_number IS NULL OR (github_number=?2 AND github_url=?3))
                AND EXISTS(SELECT 1 FROM workspaces WHERE id=?1 AND ended_at IS NULL AND work_id IS NULL)",
            params![id.as_str(), github.number, github.url, github.head_sha],
        )?;
        if changed == 0 {
            return Err(StoreError::InvalidAuthority(
                "Workspace does not own this pull request".into(),
            ));
        }
        Ok(())
    }

    pub fn record_unowned_pr_copy(
        &self,
        id: &WorkspaceId,
        copy: &PrPresentation,
    ) -> StoreResult<()> {
        let changed = self.conn.lock().expect("store mutex poisoned").execute(
            "UPDATE pull_requests SET pr_title=?2,pr_body=?3,pr_copy_head_sha=?4,updated_at=unixepoch()
             WHERE workspace_id=?1 AND historical=0 AND task_id IS NULL
                AND EXISTS(SELECT 1 FROM workspaces WHERE id=?1 AND ended_at IS NULL AND work_id IS NULL)",
            params![id.as_str(),copy.title,copy.body,copy.head_sha],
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
pub fn read_workspace_ids(
    database: &Path,
    paths: &[PathBuf],
) -> StoreResult<std::collections::HashMap<PathBuf, WorkspaceId>> {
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
    let mut query =
        snapshot.prepare_cached("SELECT id FROM workspaces WHERE path=?1 AND ended_at IS NULL")?;
    let mut ids = std::collections::HashMap::new();
    for path in paths {
        if let Some(id) = query
            .query_row([path.to_string_lossy()], |r| r.get::<_, String>(0))
            .optional()?
        {
            ids.insert(path.clone(), WorkspaceId::from_raw(id));
        }
    }
    Ok(ids)
}

pub fn read_repository_id(database: &Path, repo: &str) -> StoreResult<Option<RepositoryId>> {
    if !database
        .try_exists()
        .map_err(|err| StoreError::InvalidData(format!("{}: {err}", database.display())))?
    {
        return Ok(None);
    }
    let conn = super::open_unmigrated(database)?;
    if !super::has_workspaces(&conn)? {
        return Ok(None);
    }
    super::repositories::repository_id_in(&conn, repo)
}

#[cfg(test)]
mod tests {
    use super::*;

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
        store.reserve_unowned_pr(&row.id).unwrap();
        let github = GithubPr {
            number: 7,
            url: "https://example.test/pull/7".into(),
            head_sha: Some("head".into()),
        };
        store.attach_unowned_pr(&row.id, &github).unwrap();
        let reserved: String = store
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT id FROM pull_requests WHERE workspace_id=?1",
                [row.id.as_str()],
                |r| r.get(0),
            )
            .unwrap();
        let me = crate::test_fixture::ownership(
            &store,
            store
                .new_task_scope(&task.repository_id, task.project_id.as_ref())
                .unwrap(),
        );
        store
            .place_task_prepared(&task.id, path, &placement.slug, &placement, &me)
            .unwrap();
        let prs = store.task_prs(&task.id).unwrap();
        assert_eq!(prs.len(), 1);
        assert_eq!(prs[0].id.as_str(), reserved);
        assert_eq!(prs[0].github(), Some(&github));
        assert_eq!(store.workspace_at(path).unwrap().unwrap().id, row.id);
    }
}
