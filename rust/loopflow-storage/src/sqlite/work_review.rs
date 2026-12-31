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
    pub bound: bool,
}

const SUBTREE: &str = "WITH RECURSIVE subtree(id,depth) AS (
    SELECT ?1,0
    UNION ALL
    SELECT t.id,st.depth+1 FROM subtree st CROSS JOIN tasks t ON t.parent_task_id=st.id
    WHERE st.depth<64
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

fn workspaces_sql() -> String {
    let binding = "COALESCE(s.bound_at,s.created_at) AS bound_at";
    let listed = super::sessions::listed_sessions_sql(binding, binding);
    // Resolve each Session's Workspace once. Only unbound Workspaces need
    // an owner, chosen from the Sessions in this review's subtree.
    format!(
        "{SUBTREE}, hosted AS MATERIALIZED (
    SELECT bound_at,id,workspace_id,work_id FROM ({listed}) WHERE work_id IN (SELECT id FROM subtree)
),
ranked AS (
    SELECT h.work_id,w.id,w.path,w.branch,
           row_number() OVER (PARTITION BY w.id ORDER BY h.bound_at DESC,h.id DESC) AS n
    FROM hosted h CROSS JOIN workspaces w ON w.id=h.workspace_id
    WHERE w.work_id IS NULL
)
SELECT t.id,COALESCE(t.issue_title,t.id),w.id,w.path,w.branch,1
FROM subtree st CROSS JOIN workspaces w ON w.work_id=st.id CROSS JOIN tasks t ON t.id=st.id
WHERE w.ended_at IS NULL
UNION ALL
SELECT t.id,COALESCE(t.issue_title,t.id),r.id,r.path,r.branch,0
FROM ranked r CROSS JOIN tasks t ON t.id=r.work_id
WHERE r.n=1"
    )
}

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
            .prepare_cached(&workspaces_sql())?
            .query_map([&root], |row| {
                Ok(ReviewWorkspace {
                    work_id: row.get(0)?,
                    title: row.get(1)?,
                    workspace_id: WorkspaceId::from_raw(row.get::<_, String>(2)?),
                    path: PathBuf::from(row.get::<_, String>(3)?),
                    branch: row.get(4)?,
                    bound: row.get(5)?,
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

#[cfg(test)]
mod tests {
    use super::*;

    fn owners(store: &SqliteStore, root: &str) -> Vec<(WorkId, WorkspaceId, bool)> {
        store
            .work_review(None, None, root, None, None)
            .unwrap()
            .unwrap()
            .1
            .into_iter()
            .map(|w| (w.work_id, w.workspace_id, w.bound))
            .collect()
    }

    #[test]
    fn repository_and_wave_sessions_host_pages_until_the_workspace_or_session_ends() {
        let (_dir, store, task, _) = crate::test_fixture::task();
        let repo = task.repository_id;
        let wave = WorkId::parse(task.wave_id.unwrap().as_str()).unwrap();
        let reserve = || {
            store
                .reserve_workspace(&repo, Path::new("/probe"), "probe", "base", "probe", None)
                .unwrap()
                .id
        };
        let ws = reserve();
        let update = |sql: &str| store.conn.lock().unwrap().execute_batch(sql).unwrap();
        update("INSERT INTO agent_sessions(id,title,title_source,created_at,cwd,repo,primary_scope,interactive,input_published)
                VALUES('repo','Repo','human',1,'/probe','/repo','repository',1,1)");
        let repository = WorkId::from(&repo);
        let hosted = [(repository.clone(), ws.clone(), false)];
        assert_eq!(owners(&store, repo.as_str()), hosted);
        assert!(owners(&store, wave.as_str()).is_empty());
        update("UPDATE agent_sessions SET agent_ended_at=2,idle_stopped_at=2 WHERE id='repo'");
        assert_eq!(owners(&store, repo.as_str()), hosted);

        store.conn.lock().unwrap().execute(
            "INSERT INTO agent_sessions(id,title,title_source,created_at,cwd,wave_id,primary_scope,interactive,input_published,agent_ended_at,idle_stopped_at)
             VALUES('wave','Wave','human',3,'/probe/src',?1,'wave',1,1,4,4)", [&wave]
        ).unwrap();
        let expected = [(wave.clone(), ws.clone(), false)];
        assert_eq!(owners(&store, repo.as_str()), expected);
        assert_eq!(owners(&store, wave.as_str()), expected);
        let listed = store.machine_sessions(Some(&wave)).unwrap();
        assert_eq!(listed.len(), 1);
        assert!(listed[0].dormant);
        assert_eq!(listed[0].work.as_ref(), Some(&wave));
        assert_eq!(listed[0].workspace.as_ref(), Some(&ws));

        store.end_unowned_workspace(&ws).unwrap();
        assert!(owners(&store, repo.as_str()).is_empty());
        let replacement = reserve();
        assert_eq!(
            owners(&store, repo.as_str()),
            [(wave, replacement.clone(), false)]
        );
        update("UPDATE agent_sessions SET completed_at=5 WHERE id='wave'");
        assert_eq!(
            owners(&store, repo.as_str()),
            [(repository, replacement, false)]
        );
        update("UPDATE agent_sessions SET completed_at=6 WHERE id='repo'");
        assert!(owners(&store, repo.as_str()).is_empty());
    }

    #[test]
    fn most_recent_binding_in_scope_wins_unless_the_workspace_has_its_own_work() {
        let (_dir, store, task, _) = crate::test_fixture::task();
        let repo = task.repository_id.clone();
        store.seed_unplaced_task(&task);
        let a = task.id.clone();
        let b = WorkId::new();
        store.seed_unplaced_task(&crate::work::task::Task {
            id: b.clone(),
            tracker_id: None,
            ..task
        });
        let ws = store
            .reserve_workspace(&repo, Path::new("/probe"), "probe", "base", "probe", None)
            .unwrap()
            .id;
        let owner = |work: &WorkId| [(work.clone(), ws.clone(), false)];
        let update = |sql: &str, work: &WorkId| {
            store.conn.lock().unwrap().execute(sql, [work]).unwrap();
        };
        update(
            "INSERT INTO agent_sessions(id,title,title_source,created_at,cwd,task_id,bound_at,interactive,input_published)
             VALUES('a','A','human',1,'/probe',?1,5,0,1),
                   ('b','B','human',3,'/probe/src',?1,NULL,0,1)",
            &a,
        );
        assert_eq!(owners(&store, a.as_str()), owner(&a));
        assert!(owners(&store, b.as_str()).is_empty());

        // Equal timestamps break by Session ID within the reviewed subtree.
        update(
            "INSERT INTO agent_sessions(id,title,title_source,created_at,cwd,task_id,interactive,input_published)
             VALUES('c','C','human',5,'/probe',?1,0,1)",
            &b,
        );
        assert_eq!(owners(&store, repo.as_str()), owner(&b));
        assert_eq!(owners(&store, a.as_str()), owner(&a));
        update("UPDATE agent_sessions SET bound_at=6 WHERE task_id=?1", &a);
        assert_eq!(owners(&store, repo.as_str()), owner(&a));

        update(
            "UPDATE agent_sessions SET agent_ended_at=7 WHERE task_id=?1",
            &a,
        );
        assert!(owners(&store, a.as_str()).is_empty());
        assert_eq!(owners(&store, repo.as_str()), owner(&b));

        update("UPDATE workspaces SET work_id=?1 WHERE path='/probe'", &a);
        assert!(owners(&store, b.as_str()).is_empty());
        assert_eq!(owners(&store, repo.as_str()), [(a, ws, true)]);
    }
}
