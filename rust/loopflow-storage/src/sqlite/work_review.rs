//! Synced landings, follow-ups and the live checkouts to inspect after the read.
use std::path::{Path, PathBuf};

use loopflow_model::contract::{FollowUp, LandedRow, UnixSeconds, WorkReview};
use loopflow_model::id::{WorkId, WorkspaceId};
use rusqlite::{params, Connection, OptionalExtension};

use super::{work_detail::WORK_OPEN, work_tree::PUBLICATION, SqliteStore};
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

const LOCAL_PR: &str = "LEFT JOIN pull_requests p ON p.id=(
    SELECT id FROM pull_requests WHERE task_id=t.id
      AND github_number=json_extract(t.planning_pull_request,'$.number')
    ORDER BY sequence DESC LIMIT 1)";

const MERGED_AT: &str =
    "COALESCE(CAST(json_extract(t.planning_pull_request,'$.merged_at') AS INTEGER),p.merged_at)";

// Page by synced fields before joining local PR details.
fn landed_sql() -> String {
    format!(
        "{SUBTREE}, merged AS MATERIALIZED (
    SELECT w.id,CASE WHEN {WORK_OPEN} AND w.planning_state NOT IN ('completed','canceled')
        THEN 1 ELSE 0 END AS is_open,
        COALESCE(CAST(json_extract(w.planning_pull_request,'$.merged_at') AS INTEGER),
                 unixepoch(w.planning_completed_at),0) AS rank
    FROM subtree s CROSS JOIN tasks w ON w.id=s.id
    WHERE json_extract(w.planning_pull_request,'$.phase')='merged'
), page AS MATERIALIZED (
    SELECT id,is_open,rank FROM merged
    WHERE ?2 IS NULL OR (is_open,rank,id)<(SELECT is_open,rank,id FROM merged WHERE id=?2)
    ORDER BY is_open DESC,rank DESC,id DESC LIMIT ?3
)
SELECT t.id,t.sync_channel,t.parent_task_id,json_extract(t.planning_pull_request,'$.number'),
       json_extract(t.planning_pull_request,'$.url'),
       COALESCE(NULLIF(trim(p.pr_title),''),t.issue_title,t.id),
       t.issue_description,p.pr_body,p.merge_commit,
       COALESCE({MERGED_AT},unixepoch(t.planning_completed_at),t.updated_at),page.is_open
FROM page CROSS JOIN tasks t ON t.id=page.id
{LOCAL_PR}
ORDER BY page.is_open DESC,page.rank DESC,page.id DESC"
    )
}

const WORKSPACES: &str = "
SELECT t.id,COALESCE(t.issue_title,t.id),w.id,w.path,w.branch
FROM subtree s CROSS JOIN workspaces w ON w.work_id=s.id CROSS JOIN tasks t ON t.id=s.id
WHERE w.ended_at IS NULL";

fn local_body(body: Option<String>) -> Option<String> {
    body.filter(|text| !text.trim().is_empty())
}

impl SqliteStore {
    pub fn landed_pr(
        &self,
        repo: Option<&str>,
        checkout: Option<&Path>,
        address: &str,
    ) -> StoreResult<Option<(u32, String, loopflow_model::contract::LandedPr)>> {
        use loopflow_model::contract::{LandedPr, PrBody};
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        let Some(id) = super::work_tree::select_anywhere(&snapshot, repo, checkout, address)?
        else {
            return Ok(None);
        };
        let mut stmt = snapshot.prepare_cached(&format!(
            "SELECT json_extract(t.planning_pull_request,'$.number'),
                    json_extract(t.planning_pull_request,'$.url'),
                    COALESCE(NULLIF(trim(p.pr_title),''),t.issue_title,t.id),
                    p.pr_body,p.merge_commit,{MERGED_AT}
             FROM tasks t {LOCAL_PR}
             WHERE t.id=?1 AND json_extract(t.planning_pull_request,'$.phase')='merged'"
        ))?;
        Ok(stmt
            .query_row([id], |row| {
                let body = local_body(row.get(3)?)
                    .map_or(PrBody::Empty, |text| PrBody::Available { text });
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    LandedPr {
                        title: row.get(2)?,
                        body,
                        merge_commit: row.get(4)?,
                        merged_at: row.get::<_, Option<i64>>(5)?.map(UnixSeconds),
                    },
                ))
            })
            .optional()?)
    }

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
            .prepare_cached(&landed_sql())?
            .query_map(params![root, after, limit + 1], |row| {
                Ok(LandedRow {
                    work_id: row.get(0)?,
                    repository_id: row.get(1)?,
                    parent_id: row.get(2)?,
                    number: row.get(3)?,
                    url: row.get(4)?,
                    title: row.get(5)?,
                    brief: row.get(6)?,
                    body: local_body(row.get(7)?),
                    pages: Vec::new(),
                    merge_commit: row.get(8)?,
                    landed_at: UnixSeconds(row.get(9)?),
                    open: row.get(10)?,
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
    if landed.is_empty() || !conn.table_exists(Some("main"), "work_follow_ups")? {
        return Ok(Vec::new());
    }
    let ids = super::children::ids_json(landed.iter().map(|row| row.work_id.as_str()));
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT f.follows_work_id,w.id,COALESCE(w.issue_title,w.id),f.kind,{PUBLICATION}
         FROM json_each(?1) ids CROSS JOIN work_follow_ups f ON f.follows_work_id=ids.value
         CROSS JOIN tasks w ON w.id=f.work_id ORDER BY f.created_at,w.id"
    ))?;
    let links = stmt.query_and_then([ids], |row| {
        Ok(FollowUp {
            follows: row.get(0)?,
            work_id: row.get(1)?,
            title: row.get(2)?,
            kind: serde_json::from_value(serde_json::Value::String(row.get(3)?))?,
            pull_request: row
                .get::<_, Option<String>>(4)?
                .as_deref()
                .map(serde_json::from_str)
                .transpose()?,
        })
    })?;
    links.collect()
}
