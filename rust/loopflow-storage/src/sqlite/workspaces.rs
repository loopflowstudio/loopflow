//! The Machine-local workspace registry. Git facts are checked by the caller.

use std::path::{Path, PathBuf};

use loopflow_model::durable::{RepositoryId, TaskId};
use loopflow_model::id::WorkspaceId;
use rusqlite::{params, Connection, OptionalExtension};

use super::SqliteStore;
use crate::{StoreError, StoreResult};

#[derive(Debug)]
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
