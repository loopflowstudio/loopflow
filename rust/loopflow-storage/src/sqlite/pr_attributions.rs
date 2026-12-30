//! Repository-local merge evidence, copied out before walking Git history.
use std::collections::HashMap;

use super::{repositories::repository_id_in, SqliteStore};
use crate::StoreResult;

#[derive(Debug, Clone)]
pub struct MergedPrAttribution {
    pub number: u64,
    pub task: Option<String>,
    pub flow: Option<String>,
}

#[derive(Debug, Default)]
pub struct MergedPrAttributions {
    pub runs_since: Option<i64>,
    pub by_sha: HashMap<String, MergedPrAttribution>,
    pub by_number: HashMap<u64, MergedPrAttribution>,
}

impl SqliteStore {
    pub fn merged_pr_attributions(&self, repo: &str) -> StoreResult<MergedPrAttributions> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        let mut result = MergedPrAttributions::default();
        if let Some(id) = repository_id_in(&snapshot, repo)? {
            result.runs_since = snapshot.query_row(
                "SELECT min(r.updated_at) FROM tasks t JOIN runs r ON r.task_id=t.id
                 WHERE t.sync_channel=?1",
                [id.as_str()],
                |row| row.get(0),
            )?;
            // Prefer a recorded merge, then a local publication, then a synced link.
            let mut query = snapshot.prepare(
                "WITH evidence(number,sha,task_id,local) AS (
                    SELECT p.github_number,p.merge_commit,p.task_id,1
                    FROM workspaces w INDEXED BY workspaces_repo_branch
                    JOIN pull_requests p ON p.workspace_id=w.id
                    WHERE w.repo_id=?1 AND p.github_number IS NOT NULL
                    UNION ALL
                    SELECT json_extract(planning_pull_request,'$.number'),NULL,id,0
                    FROM tasks WHERE sync_channel=?1 AND planning_pull_request IS NOT NULL
                 )
                 SELECT e.number,e.sha,t.id,t.issue_identifier,
                    (SELECT json_extract(r.graph,'$.name') FROM runs r
                     WHERE r.task_id=t.id AND r.is_primary=1
                     ORDER BY r.updated_at DESC,r.run_id DESC LIMIT 1)
                 FROM evidence e LEFT JOIN tasks t ON t.id=e.task_id
                 ORDER BY e.sha IS NOT NULL DESC,e.local DESC,e.task_id",
            )?;
            let mut rows = query.query([id.as_str()])?;
            while let Some(row) = rows.next()? {
                let pr = MergedPrAttribution {
                    number: row.get(0)?,
                    task: match row.get::<_, Option<loopflow_model::id::WorkId>>(2)? {
                        Some(id) => Some(super::children::shorten_task_label(
                            &snapshot,
                            &id,
                            row.get(3)?,
                        )?),
                        None => None,
                    },
                    flow: row.get(4)?,
                };
                if let Some(sha) = row.get::<_, Option<String>>(1)? {
                    result.by_sha.entry(sha).or_insert_with(|| pr.clone());
                }
                result.by_number.entry(pr.number).or_insert(pr);
            }
        }
        snapshot.commit()?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use loopflow_model::id::WorkId;

    use crate::{
        query_plans::{growing_scans, statements},
        test_fixture,
    };

    #[test]
    fn merged_pr_attributions_scope_numbers_and_runs_to_registered_repository() {
        let dir = tempfile::tempdir().unwrap();
        let store = test_fixture::open(&dir.path().join("loopflow.db")).unwrap();
        let first_task = WorkId::parse("11111111-1111-4000-8000-000000000001").unwrap();
        let second_task = WorkId::parse("22222222-2222-4000-8000-000000000002").unwrap();
        for (repo, task) in [("/one", &first_task), ("/two", &second_task)] {
            let id = test_fixture::repository(&store, repo);
            let conn = store.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO tasks(id,repository_id,issue_identifier,created_at,planning_pull_request)
                 VALUES(?1,?2,NULL,1,'{\"number\":9,\"phase\":\"merged\"}')",
                rusqlite::params![task, id.as_str()],
            ).unwrap();
        }
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO runs(task_id,graph,step,updated_at,replaced_at,is_primary) VALUES
                 (?1,'{\"name\":\"first\"}','end',10,11,1),
                 (?1,'{\"name\":\"latest\"}','end',12,NULL,1),
                 (?1,'{\"name\":\"side\"}','end',13,NULL,0)",
                [&first_task],
            )
            .unwrap();
        let traced = statements(&store, || {
            let one = store.merged_pr_attributions("/one").unwrap();
            assert_eq!(one.by_number[&9].task.as_deref(), Some("111111"));
            assert_eq!(one.runs_since, Some(10));
            assert_eq!(one.by_number[&9].flow.as_deref(), Some("latest"));
        });
        let scans = growing_scans(&store, &traced);
        assert!(scans.is_empty(), "{scans:?}");
        let two = store.merged_pr_attributions("/two").unwrap();
        assert_eq!(two.runs_since, None);
        assert_eq!(two.by_number[&9].task.as_deref(), Some("222222"));
        assert_eq!(two.by_number[&9].flow, None);
        assert!(store
            .merged_pr_attributions("/unknown")
            .unwrap()
            .by_number
            .is_empty());
    }
}
