//! Every Work this Machine is carrying or showing, read in one snapshot.

use loopflow_model::contract::Checkpoint;
use loopflow_model::durable::TaskId;
use loopflow_model::id::{RunId, RunStepId};
use rusqlite::{params, Connection, OptionalExtension};

use super::runs::{PrimaryPosition, WaitingCheckpoint};
use super::workspaces::WorkspaceRecord;
use super::SqliteStore;
use crate::pr_landing::PrLanding;
use crate::work::task::TaskPr;
use crate::{StoreError, StoreResult};

/// A live Workspace with the PR, landing and CI incident it carries now.
#[derive(Debug)]
pub struct WorkspaceFacts {
    pub workspace: WorkspaceRecord,
    pub pr: Option<TaskPr>,
    pub landing: Option<PrLanding>,
    /// Identity, failed head and failing checks of the landing's open incident.
    pub incident: Option<(String, String, Vec<String>)>,
    pub primary_run_id: Option<RunId>,
}

#[derive(Debug)]
pub struct WorkFacts {
    pub work: TaskId,
    pub open: bool,
    pub held: bool,
    pub primary: Option<(RunId, PrimaryPosition)>,
    /// The primary Run's newest unended step, and whether it is a stop.
    pub current_step: Option<(RunStepId, bool)>,
    pub workspaces: Vec<WorkspaceFacts>,
}

#[derive(Debug)]
pub struct MachineFacts {
    /// Work carried here by a Run, Workspace, Session, open view, or hold.
    pub works: Vec<WorkFacts>,
    pub unbound_workspaces: Vec<WorkspaceFacts>,
    pub checkpoints: Vec<WaitingCheckpoint>,
    pub provider_waits: Vec<ProviderWait>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ProviderWait {
    pub provider: String,
    pub reason: String,
    pub retry_at: i64,
}

fn provider_waits_in(conn: &Connection) -> StoreResult<Vec<ProviderWait>> {
    let mut query = conn.prepare_cached(
        "WITH waiting AS (
             SELECT provider,reason,retry_at,row_number() OVER (
                 PARTITION BY provider ORDER BY retry_at DESC,updated_at DESC,lf_process_id
             ) AS latest
             FROM agent_limit_recoveries WHERE retry_at>unixepoch()
         )
         SELECT provider,reason,retry_at FROM waiting WHERE latest=1 ORDER BY provider",
    )?;
    let waits = query
        .query_map([], |row| {
            Ok(ProviderWait {
                provider: row.get(0)?,
                reason: row.get(1)?,
                retry_at: row.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(waits)
}

/// The PR, landing, and incident on this Workspace.
pub(super) fn workspace_facts_in(
    conn: &Connection,
    workspace: WorkspaceRecord,
) -> StoreResult<WorkspaceFacts> {
    let pr = super::workspaces::workspace_task_pr_in(conn, &workspace.id)?;
    let number = pr.as_ref().and_then(TaskPr::github).map(|p| p.number);
    let landing = number
        .map(|number| super::pr_landings::workspace_landing_in(conn, &workspace.id, number))
        .transpose()?
        .flatten();
    let incident = match &landing {
        Some(landing) => conn
            .prepare_cached(
                "SELECT identity,failed_head_sha,failure_set_json FROM ci_incidents
                 WHERE landing_id=?1 AND claimed_landing_generation=?2 AND green_at IS NULL
                   AND merged_at IS NULL ORDER BY created_at DESC LIMIT 1",
            )?
            .query_row(
                params![landing.id.as_str(), landing.generation as i64],
                |row| Ok((row.get(0)?, row.get(1)?, row.get::<_, String>(2)?)),
            )
            .optional()?
            .map(|(id, head, checks)| {
                Ok::<_, StoreError>((id, head, serde_json::from_str(&checks)?))
            })
            .transpose()?,
        None => None,
    };
    let primary_run_id = conn
        .prepare_cached(
            "SELECT run_id FROM runs WHERE workspace_id=?1 AND is_primary=1 AND replaced_at IS NULL",
        )?
        .query_row([workspace.id.as_str()], |row| row.get::<_, String>(0))
        .optional()?
        .map(RunId::from_raw);
    Ok(WorkspaceFacts {
        workspace,
        pr,
        landing,
        incident,
        primary_run_id,
    })
}

impl SqliteStore {
    pub fn live_workspace_facts(&self) -> StoreResult<Vec<WorkspaceFacts>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.savepoint()?;
        super::workspaces::all_live_workspaces_in(&tx)?
            .into_iter()
            .map(|workspace| workspace_facts_in(&tx, workspace))
            .collect()
    }

    pub fn work_execution_facts(&self, work: TaskId) -> StoreResult<(WorkFacts, Vec<Checkpoint>)> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.savepoint()?;
        let facts = work_facts_in(&tx, work)?;
        let checkpoints = match &facts.primary {
            Some((run, _)) => super::runs::waiting_checkpoints_in(&tx, Some(run))?
                .into_iter()
                .map(|waiting| waiting.checkpoint)
                .collect(),
            None => Vec::new(),
        };
        Ok((facts, checkpoints))
    }

    /// `also` adds Works known to the caller, such as those with a live Session.
    pub fn machine_facts(&self, also: &[TaskId]) -> StoreResult<MachineFacts> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.savepoint()?;
        let checkpoints = super::runs::waiting_checkpoints_in(&tx, None)?;
        let works = tx
            .prepare_cached(
                "SELECT task_id FROM runs WHERE ended_at IS NULL AND is_primary=1
                 UNION SELECT work_id FROM workspaces WHERE ended_at IS NULL AND work_id IS NOT NULL
                 UNION SELECT work_id FROM work_local INDEXED BY work_local_open WHERE open_at IS NOT NULL
                 UNION SELECT work_id FROM work_local INDEXED BY work_local_paused WHERE paused_at IS NOT NULL",
            )?
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<std::collections::BTreeSet<_>>>()?;
        let works = works
            .into_iter()
            .chain(also.iter().map(|work| work.as_str().to_owned()))
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .map(|work| work_facts_in(&tx, TaskId::from_raw(work)))
            .collect::<StoreResult<_>>()?;
        let unbound_workspaces = super::workspaces::live_workspaces_in(&tx, None)?
            .into_iter()
            .map(|workspace| workspace_facts_in(&tx, workspace))
            .collect::<StoreResult<_>>()?;
        Ok(MachineFacts {
            works,
            unbound_workspaces,
            checkpoints,
            provider_waits: provider_waits_in(&tx)?,
        })
    }
}

fn work_facts_in(conn: &Connection, work: TaskId) -> StoreResult<WorkFacts> {
    let (open, held) = conn
        .prepare_cached(
            "SELECT open_at IS NOT NULL,paused_at IS NOT NULL FROM work_local WHERE work_id=?1",
        )?
        .query_row([work.as_str()], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?
        .unwrap_or_default();
    let primary = super::runs::primary_position_in(conn, &work)?
        .map(|primary| (primary.saved.run_id.clone(), primary));
    let current_step = match &primary {
        Some((run, _)) => conn
            .prepare_cached(
                "SELECT id,stop_kind IS NOT NULL FROM run_steps
                 WHERE run_id=?1 AND ended_at IS NULL ORDER BY seq DESC LIMIT 1",
            )?
            .query_row([run.as_str()], |row| {
                Ok((RunStepId::from_raw(row.get::<_, String>(0)?), row.get(1)?))
            })
            .optional()?,
        None => None,
    };
    let workspaces = super::workspaces::live_workspaces_in(conn, Some(&work))?
        .into_iter()
        .map(|workspace| workspace_facts_in(conn, workspace))
        .collect::<StoreResult<_>>()?;
    Ok(WorkFacts {
        work,
        open,
        held,
        primary,
        current_step,
        workspaces,
    })
}

#[cfg(test)]
mod tests {
    use loopflow_model::durable::TaskId;

    use crate::process::Starter;
    use crate::{test_fixture, StoreError};

    #[test]
    fn machine_facts_cover_live_work_and_unowned_workspaces_by_search() {
        let home = tempfile::tempdir().unwrap();
        let store = test_fixture::open(&home.path().join("store.db")).unwrap();
        let [running, open, ended, also, held] = [(); 5].map(|_| TaskId::new());
        let repo = "repo_00000000000040008000000000000001";
        store
            .conn
            .lock()
            .unwrap()
            .execute_batch(&format!(
                "INSERT INTO repository_plans(id,repo,selected) VALUES('{repo}','/repo',1);
                 INSERT INTO tasks(id,repository_id,issue_identifier,created_at) VALUES
                     ('{running}','{repo}','M-1',1),('{open}','{repo}','M-2',1),
                     ('{ended}','{repo}','M-3',1),('{also}','{repo}','M-4',1),('{held}','{repo}','M-5',1);
                 INSERT INTO workspaces(id,work_id,repo_id,path) VALUES
                     ('ws_00000000000000000000000000000001','{running}','{repo}','/repo/running');
                 INSERT INTO workspaces(id,work_id,repo_id,path,ended_at) VALUES
                     ('ws_00000000000000000000000000000003','{ended}','{repo}','/repo/ended',4);
                 INSERT INTO workspaces(id,repo_id,path,branch,base_commit) VALUES
                     ('ws_00000000000000000000000000000002','{repo}','/repo/loose','loose','abc');
                 INSERT INTO pull_requests(id,workspace_id,sequence,slug,branch,base_commit,
                     github_number,github_url,publication_requested_at,created_at,updated_at)
                 VALUES('pr_00000000000000000000000000000002','ws_00000000000000000000000000000002',
                     1,'loose','loose','abc',7,'https://example.com/pull/7',1,1,1);
                 INSERT INTO runs(run_id,task_id,workspace_id,graph,step,updated_at)
                 VALUES('run_1','{running}','ws_00000000000000000000000000000001','{{}}','review',2);
                 INSERT INTO run_steps(id,run_id,started_at,stop_kind,stop_generation,stop_payload)
                 VALUES('step_00000000000000000000000000000001','run_1',2,'checkpoint',1,'{{}}');
                 INSERT INTO work_local(work_id,open_at) VALUES('{open}',5),('{ended}',NULL);
                 INSERT INTO run_attempts(lf_process_id,run_id,graph,compiled,started_at,ended_at)
                 VALUES('limit_attempt','run_1','review','{{}}',1,2);
                 INSERT INTO run_steps(id,run_id,started_at,ended_at,graph_lf_process_id,
                                       node,iterations,lf_process_id)
                 VALUES('step_00000000000000000000000000000002','run_1',1,2,'limit_attempt',0,'[]','limit_old'),
                       ('step_00000000000000000000000000000003','run_1',1,2,'limit_attempt',0,'[]','limit_latest'),
                       ('step_00000000000000000000000000000004','run_1',1,2,'limit_attempt',0,'[]','limit_expired'),
                       ('step_00000000000000000000000000000005','run_1',1,2,'limit_attempt',0,'[]','limit_switched');
                 INSERT INTO agent_limit_recoveries(lf_process_id,provider,reason,retry_at,updated_at)
                 VALUES('limit_old','codex','short wait',unixepoch()+60,1),
                       ('limit_latest','codex','long wait',unixepoch()+3600,1),
                       ('limit_expired','claude','expired',1,1),
                       ('limit_switched','opencode','switched login',NULL,1);"
            ))
            .unwrap();
        super::super::work_local::set_pause_in(
            &store.conn.lock().unwrap(),
            &held,
            6,
            &serde_json::to_string(&Starter::Person { name: None }).unwrap(),
            None,
        )
        .unwrap();
        let mut facts = None;
        let statements = crate::query_plans::statements(&store, || {
            facts = Some(store.machine_facts(std::slice::from_ref(&also)).unwrap());
        });
        let facts = facts.unwrap();
        let mut works = facts
            .works
            .iter()
            .map(|work| (work.work.as_str().to_owned(), work.open, work.held))
            .collect::<Vec<_>>();
        works.sort();
        let mut expected = vec![
            (running.as_str().to_owned(), false, false),
            (open.as_str().to_owned(), true, false),
            (also.as_str().to_owned(), false, false),
            (held.as_str().to_owned(), false, true),
        ];
        expected.sort();
        assert_eq!(works, expected, "an ended Workspace keeps no Work here");
        let carried = facts
            .works
            .iter()
            .find(|work| work.work == running)
            .unwrap();
        assert_eq!(carried.primary.as_ref().unwrap().0.as_str(), "run_1");
        let (step, stop) = carried.current_step.as_ref().unwrap();
        assert_eq!(
            (step.as_str(), *stop),
            ("step_00000000000000000000000000000001", true)
        );
        assert_eq!(carried.workspaces.len(), 1);
        assert_eq!(
            carried.workspaces[0]
                .primary_run_id
                .as_ref()
                .map(|run| run.as_str()),
            Some("run_1")
        );
        assert_eq!(facts.checkpoints.len(), 1);
        let [wait] = facts.provider_waits.as_slice() else {
            panic!("only the current provider wait: {:?}", facts.provider_waits);
        };
        assert_eq!(wait.provider, "codex");
        assert_eq!(wait.reason, "long wait");
        let [loose] = facts.unbound_workspaces.as_slice() else {
            panic!("one unowned Workspace: {:?}", facts.unbound_workspaces);
        };
        assert_eq!(
            loose
                .pr
                .as_ref()
                .and_then(|pr| pr.github())
                .map(|pr| pr.number),
            Some(7)
        );
        assert!(loose.primary_run_id.is_none());
        let mut listed = Vec::new();
        let list_statements = crate::query_plans::statements(&store, || {
            listed = store.live_workspace_facts().unwrap();
        });
        let [owned, unowned] = listed.as_slice() else {
            panic!("only live Workspaces should be listed: {listed:?}");
        };
        assert_eq!(owned.workspace.id, carried.workspaces[0].workspace.id);
        assert_eq!(owned.primary_run_id, carried.workspaces[0].primary_run_id);
        assert_eq!(unowned.workspace.id, loose.workspace.id);
        assert_eq!(
            unowned.pr.as_ref().unwrap().id,
            loose.pr.as_ref().unwrap().id
        );
        let scans =
            crate::query_plans::growing_scans(&store, &[statements, list_statements].concat());
        assert!(scans.is_empty(), "{scans:#?}");
    }
    #[test]
    fn replacement_workspace_does_not_inherit_a_retired_workspaces_pr() {
        let (_home, store, work) = crate::test_fixture::unowned_task();
        let old = loopflow_model::id::WorkspaceId::new();
        let fresh = loopflow_model::id::WorkspaceId::new();
        {
            let conn = store.conn.lock().unwrap();
            conn.execute_batch(&format!(
                "INSERT INTO workspaces(id,work_id,repo_id,path,branch,base_commit)
                 SELECT '{old}',id,repository_id,'/old','old','abc' FROM tasks WHERE id='{work}';
                 INSERT INTO pull_requests(id,workspace_id,task_id,sequence,slug,branch,base_commit,
                      github_number,github_url,publication_requested_at,created_at,updated_at)
                 VALUES('pr_00000000000000000000000000000001','{old}','{work}',1,'old','old','abc',7,'https://example.com/pull/7',1,1,1);
                 UPDATE workspaces SET ended_at=4 WHERE id='{old}';
                 INSERT INTO workspaces(id,work_id,repo_id,path,branch,base_commit)
                 SELECT '{fresh}',id,repository_id,'/fresh','fresh','abc' FROM tasks WHERE id='{work}';"
            )).unwrap();
            let seek: String = conn.query_row(
                "EXPLAIN QUERY PLAN SELECT id FROM pull_requests WHERE workspace_id=?1 AND historical=0",
                [fresh.as_str()], |row| row.get(3),
            ).unwrap();
            assert!(
                seek.contains("SEARCH") && seek.contains("pull_requests_current_workspace"),
                "{seek}"
            );
        }

        let facts = store.live_workspace_facts().unwrap();
        let [workspace] = facts.as_slice() else {
            panic!("expected one live Workspace: {facts:?}");
        };
        assert_eq!(workspace.workspace.id, fresh);
        assert!(workspace.pr.is_none());
        assert!(workspace.landing.is_none());
        assert!(workspace.incident.is_none());
        assert!(matches!(
            store.reserve_workspace_pr(&fresh, time::OffsetDateTime::UNIX_EPOCH),
            Err(StoreError::InvalidAuthority(message)) if message.contains("#7, https://example.com/pull/7")
        ));
    }
}
