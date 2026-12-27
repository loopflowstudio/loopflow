//! Synced landings, this Machine's links and the live checkouts to inspect after the read.
use std::path::{Path, PathBuf};

use loopflow_model::contract::{FollowUp, LandedRow, UnixSeconds, WorkReview};
use loopflow_model::id::{WorkId, WorkspaceId};
use rusqlite::{params, Connection};

use super::SqliteStore;
use crate::StoreResult;

#[derive(Debug)]
pub struct ReviewWorkspace {
    pub work_id: WorkId,
    pub title: String,
    pub workspace_id: WorkspaceId,
    pub path: PathBuf,
    pub branch: String,
}

const SUBTREE: &str = "WITH RECURSIVE subtree(id,depth) AS (
    SELECT ?1,0
    UNION ALL
    SELECT t.id,s.depth+1 FROM subtree s CROSS JOIN tasks t ON t.parent_task_id=s.id
    WHERE s.depth<64
)";

// Every Machine must page the same Work, even when only one has a PR's
// exact merge time. Rank by synced completion (undated last), then Work ID.
// Fetch local detail and large bodies only for the requested window.
const LANDED: &str = ", merged AS MATERIALIZED (
    SELECT t.id,COALESCE(unixepoch(t.planning_completed_at),0) AS completed
    FROM subtree s CROSS JOIN tasks t ON t.id=s.id
    WHERE json_extract(t.planning_pull_request,'$.phase')='merged'
), page AS MATERIALIZED (
    SELECT * FROM merged
    WHERE ?2 IS NULL OR (completed,id)<(SELECT completed,id FROM merged WHERE id=?2)
    ORDER BY completed DESC,id DESC LIMIT ?3
)
SELECT t.id,t.sync_channel,t.parent_task_id,json_extract(t.planning_pull_request,'$.number'),
       json_extract(t.planning_pull_request,'$.url'),
       COALESCE(NULLIF(trim(p.pr_title),''),t.issue_title,t.id),
       t.issue_description,NULLIF(p.pr_body,''),p.merge_commit,
       COALESCE(p.merged_at,unixepoch(t.planning_completed_at),t.updated_at)
FROM page CROSS JOIN tasks t ON t.id=page.id
LEFT JOIN pull_requests p ON p.id=(
    SELECT id FROM pull_requests WHERE task_id=t.id
      AND github_number=json_extract(t.planning_pull_request,'$.number')
    ORDER BY sequence DESC LIMIT 1)
ORDER BY page.completed DESC,page.id DESC";

const WORKSPACES: &str = "
SELECT t.id,COALESCE(t.issue_title,t.id),w.id,w.path,w.branch
FROM subtree s CROSS JOIN workspaces w ON w.work_id=s.id CROSS JOIN tasks t ON t.id=s.id
WHERE w.ended_at IS NULL";

impl SqliteStore {
    pub fn work_review(
        &self,
        repo: Option<&str>,
        checkout: Option<&Path>,
        address: &str,
        limit: Option<u32>,
        after: Option<&WorkId>,
    ) -> StoreResult<Option<(WorkReview, Vec<ReviewWorkspace>)>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        let Some(root) = super::work_tree::select_anywhere(&snapshot, repo, checkout, address)?
        else {
            return Ok(None);
        };
        let workspaces = snapshot
            .prepare_cached(&format!("{SUBTREE}{WORKSPACES}"))?
            .query_map([&root], |row| {
                Ok(ReviewWorkspace {
                    work_id: row.get(0)?,
                    title: row.get(1)?,
                    workspace_id: WorkspaceId::from_raw(row.get::<_, String>(2)?),
                    path: PathBuf::from(row.get::<_, String>(3)?),
                    branch: row.get(4)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let limit = limit.unwrap_or(50).clamp(1, 200) as usize;
        let mut landed = snapshot
            .prepare_cached(&format!("{SUBTREE}{LANDED}"))?
            .query_map(params![root, after, limit + 1], |row| {
                Ok(LandedRow {
                    work_id: row.get(0)?,
                    repository_id: row.get(1)?,
                    parent_id: row.get(2)?,
                    number: row.get(3)?,
                    url: row.get(4)?,
                    title: row.get(5)?,
                    brief: row.get(6)?,
                    body: row.get(7)?,
                    merge_commit: row.get(8)?,
                    landed_at: UnixSeconds(row.get(9)?),
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let landed_next = (landed.len() > limit).then(|| landed[limit - 1].work_id.clone());
        landed.truncate(limit);
        let follow_ups = follow_ups(&snapshot, &landed)?;
        Ok(Some((
            WorkReview {
                pages: Vec::new(),
                landed,
                landed_next,
                follow_ups,
            },
            workspaces,
        )))
    }
}

fn follow_ups(conn: &Connection, landed: &[LandedRow]) -> StoreResult<Vec<FollowUp>> {
    // The read-only Work reader can open a store before its first migrated write.
    if landed.is_empty()
        || !conn
            .prepare_cached(
                "SELECT 1 FROM sqlite_schema WHERE name='work_follow_ups' AND type='table'",
            )?
            .exists([])?
    {
        return Ok(Vec::new());
    }
    let ids = super::children::ids_json(landed.iter().map(|row| row.work_id.as_str()));
    let mut stmt = conn.prepare_cached(
        "SELECT f.follows_work_id,t.id,COALESCE(t.issue_title,t.id),json_quote(f.kind),t.planning_pull_request
         FROM json_each(?1) ids CROSS JOIN work_follow_ups f ON f.follows_work_id=ids.value
         CROSS JOIN tasks t ON t.id=f.work_id ORDER BY f.created_at,t.id")?;
    let mut rows = stmt.query([ids])?;
    let mut links = Vec::new();
    while let Some(row) = rows.next()? {
        links.push(FollowUp {
            follows: row.get(0)?,
            work_id: row.get(1)?,
            title: row.get(2)?,
            kind: serde_json::from_str(&row.get::<_, String>(3)?)?,
            pull_request: row
                .get::<_, Option<String>>(4)?
                .as_deref()
                .map(serde_json::from_str)
                .transpose()?,
        });
    }
    Ok(links)
}
