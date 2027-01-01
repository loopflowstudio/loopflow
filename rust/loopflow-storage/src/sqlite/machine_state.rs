//! Every Work this Machine is carrying or showing, read in one snapshot.

use std::collections::HashMap;

use loopflow_model::contract::{Checkpoint, QueuedCompletion, RetirementCause};

use loopflow_model::id::{LfSessionId, RunId, RunStepId, WorkId, WorkspaceId};
use rusqlite::{Connection, Params};

use super::graph_inventory::run_columns;
use super::runs::{LATEST_PRIMARY_ATTEMPT, PRIMARY_EXTERNAL_WAIT};
use super::task_work::{read_saved_graph, SavedTaskGraphRow, SAVED_GRAPH_COLUMNS};
use super::workspaces::WorkspaceRecord;
use super::SqliteStore;
use crate::pr_landing::{PrLanding, PrLandingId};
use crate::work::task::TaskPr;
use crate::StoreResult;

/// A Workspace can publish a PR before it belongs to any Work.
pub type WorkspacePr = TaskPr<Option<WorkId>>;

/// A live Workspace with the PR, landing and CI incident it carries now.
#[derive(Debug)]
pub struct WorkspaceFacts {
    pub workspace: WorkspaceRecord,
    pub retirement: Option<RetirementFacts>,
    pub pr: Option<WorkspacePr>,
    pub landing: Option<PrLanding>,
    pub incident: Option<IncidentFacts>,
    pub primary_run_id: Option<RunId>,
}

#[derive(Debug)]
pub struct RetirementFacts {
    pub cause: Option<RetirementCause>,
    pub detail: Option<String>,
    pub due_at: Option<i64>,
    pub retry_at: Option<i64>,
    pub failures: u32,
    pub selector: String,
}

#[derive(Debug)]
pub struct IncidentFacts {
    pub identity: String,
    pub failed_head_sha: String,
    pub failing_checks: Vec<String>,
    pub handoff: Option<(LfSessionId, i64)>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct CurrentStepFacts {
    pub id: RunStepId,
    pub stop: bool,
    pub session_id: Option<LfSessionId>,
    pub provider: Option<String>,
    pub model: Option<String>,
}

#[derive(Debug)]
pub struct WorkFacts {
    pub work: WorkId,
    pub open: bool,
    /// The Task's auto setting is on.
    pub auto: bool,
    pub held: bool,
    pub completion: Option<QueuedCompletion>,
    /// The Task's saved primary conversation, until it is completed.
    pub primary_session: Option<LfSessionId>,
    pub primary: Option<SavedTaskGraphRow>,
    pub primary_unended: bool,
    /// The primary Run's newest unended step.
    pub current_step: Option<CurrentStepFacts>,
    pub checkpoints: Vec<Checkpoint>,
    pub workspaces: Vec<WorkspaceFacts>,
}

#[derive(Debug)]
pub struct RepositoryPlanFacts {
    pub id: WorkId,
    pub path: String,
    pub selected_instead: Option<WorkId>,
    pub removed_at: Option<i64>,
}

#[derive(Debug)]
pub struct MachineFacts {
    /// Work carried here by a Run, Workspace, Session, open view, or hold.
    pub works: Vec<WorkFacts>,
    pub unbound_workspaces: Vec<WorkspaceFacts>,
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

fn workspace_retirements_in(
    conn: &Connection,
    ids: &str,
) -> StoreResult<HashMap<WorkspaceId, RetirementFacts>> {
    // The same Work can have checkouts in multiple repositories. Only the
    // exact checkout pinned at closure carries this intent.
    let mut query = conn.prepare_cached(
        "SELECT w.id,r.task_id,r.cause,r.reason,r.due_at,r.retry_at,r.failures
         FROM json_each(?1) j
         CROSS JOIN workspaces w ON w.id=j.value
         CROSS JOIN task_retirements r ON r.task_id=w.work_id AND r.checkout=w.path
         WHERE r.phase!='retired'",
    )?;
    let mut rows = query.query([ids])?;
    let mut matched = Vec::new();
    while let Some(row) = rows.next()? {
        let id = WorkspaceId::from_raw(row.get::<_, String>(0)?);
        let work: WorkId = row.get(1)?;
        let facts = RetirementFacts {
            selector: work.to_string(),
            cause: row
                .get::<_, Option<String>>(2)?
                .map(|value| serde_json::from_value(value.into()))
                .transpose()?,
            detail: row.get(3)?,
            due_at: row.get(4)?,
            retry_at: row.get(5)?,
            failures: row.get(6)?,
        };
        matched.push((id, work, facts));
    }
    // Only the discard command needs a short, unambiguous Work selector.
    let dirty = matched.iter().filter_map(|(_, work, facts)| {
        (facts.cause == Some(RetirementCause::UncommittedChanges)).then_some(work)
    });
    let mut prefixes = super::children::short_task_prefixes(conn, dirty)?;
    let mut retirements = HashMap::new();
    for (id, work, mut facts) in matched {
        if let Some(prefix) = prefixes.remove(&work) {
            facts.selector = prefix;
        }
        retirements.insert(id, facts);
    }
    Ok(retirements)
}

/// Read delivery and Run facts only for the selected Workspaces, preserving
/// the order of the input. Each history lookup starts from a selected ID.
pub(super) fn workspace_facts_in(
    conn: &Connection,
    workspaces: Vec<WorkspaceRecord>,
) -> StoreResult<Vec<WorkspaceFacts>> {
    if workspaces.is_empty() {
        return Ok(Vec::new());
    }
    let ids = serde_json::to_string(&workspaces.iter().map(|ws| &ws.id).collect::<Vec<_>>())?;
    let mut retirements = workspace_retirements_in(conn, &ids)?;
    let mut prs = super::workspaces::workspace_task_prs_in(conn, &ids)?;
    let published = prs
        .iter()
        .filter_map(|(id, pr)| Some((id.clone(), pr.github()?.number)))
        .collect::<Vec<_>>();
    let mut landings = super::pr_landings::workspace_landings_in(conn, &published)?;
    let generations = landings
        .values()
        .map(|landing| (&landing.id, landing.generation as i64))
        .collect::<Vec<_>>();
    let mut incidents = conn.prepare_cached(
        "SELECT landing_id,identity,failed_head_sha,failure_set_json,
                CASE WHEN repair_lf_process_id IS NULL THEN repair_session_id END,
                repair_started_at FROM ci_incidents
         WHERE rowid IN (
             SELECT (SELECT rowid FROM ci_incidents
                     WHERE landing_id=json_extract(value,'$[0]')
                       AND claimed_landing_generation=json_extract(value,'$[1]')
                       AND green_at IS NULL AND merged_at IS NULL
                       AND (repair_session_id IS NULL OR repair_lf_process_id IS NOT NULL
                            OR repair_finished_at IS NULL)
                     ORDER BY created_at DESC LIMIT 1)
             FROM json_each(?1)
         )",
    )?;
    let mut rows = incidents.query([serde_json::to_string(&generations)?])?;
    let mut incidents = HashMap::new();
    while let Some(row) = rows.next()? {
        incidents.insert(
            PrLandingId::from_raw(row.get::<_, String>(0)?),
            IncidentFacts {
                identity: row.get(1)?,
                failed_head_sha: row.get(2)?,
                failing_checks: serde_json::from_str(&row.get::<_, String>(3)?)?,
                handoff: row.get::<_, Option<LfSessionId>>(4)?.zip(row.get(5)?),
            },
        );
    }
    let mut query = conn.prepare_cached(
        "SELECT value,(SELECT run_id FROM runs
                       WHERE workspace_id=value AND is_primary=1 AND replaced_at IS NULL LIMIT 1)
         FROM json_each(?1)",
    )?;
    let mut primary_runs = query
        .query_map([ids], |row| {
            Ok((
                WorkspaceId::from_raw(row.get::<_, String>(0)?),
                row.get::<_, Option<String>>(1)?.map(RunId::from_raw),
            ))
        })?
        .collect::<rusqlite::Result<HashMap<_, _>>>()?;
    Ok(workspaces
        .into_iter()
        .map(|workspace| {
            let id = &workspace.id;
            let pr = prs.remove(id);
            let landing = landings.remove(id);
            let incident = landing.as_ref().and_then(|l| incidents.remove(&l.id));
            let primary_run_id = primary_runs.remove(id).flatten();
            WorkspaceFacts {
                retirement: retirements.remove(id),
                workspace,
                pr,
                landing,
                incident,
                primary_run_id,
            }
        })
        .collect())
}

impl SqliteStore {
    /// A locator alone does not establish that a checkout selected another ID.
    pub fn repository_plan_facts(&self) -> StoreResult<Vec<RepositoryPlanFacts>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut query = conn.prepare_cached(
            "SELECT p.id,p.repo,s.id,p.removed_at FROM repository_plans p
             LEFT JOIN repository_plans s ON p.selected=0 AND s.repo=p.repo AND s.selected=1
             ORDER BY p.id",
        )?;
        let rows = query.query_map([], |row| {
            Ok(RepositoryPlanFacts {
                id: row.get(0)?,
                path: row.get(1)?,
                selected_instead: row.get(2)?,
                removed_at: row.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn live_workspace_facts(&self, work: Option<&WorkId>) -> StoreResult<Vec<WorkspaceFacts>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.savepoint()?;
        let rows = super::workspaces::listed_workspaces_in(&tx, work)?;
        workspace_facts_in(&tx, rows)
    }

    pub fn work_execution_facts(&self, work: WorkId) -> StoreResult<WorkFacts> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.savepoint()?;
        let mut facts = work_facts_in(&tx, "SELECT ?1", [work.as_str()])?
            .pop()
            .expect("one reading for the requested Work");
        facts.workspaces =
            workspace_facts_in(&tx, super::workspaces::live_workspaces_in(&tx, &work)?)?;
        Ok(facts)
    }

    /// `also` adds Works known to the caller, such as those with a live Session.
    pub fn machine_facts(&self, also: &[WorkId]) -> StoreResult<MachineFacts> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.savepoint()?;
        let mut works = work_facts_in(
            &tx,
            "SELECT task_id FROM runs WHERE ended_at IS NULL AND is_primary=1
             UNION SELECT work_id FROM workspaces WHERE ended_at IS NULL AND work_id IS NOT NULL
             UNION SELECT work_id FROM work_local INDEXED BY work_local_open WHERE open_at IS NOT NULL
             UNION SELECT work_id FROM work_local INDEXED BY work_local_paused WHERE paused_at IS NOT NULL
             UNION SELECT work_id FROM work_local INDEXED BY work_local_completion WHERE completion_request IS NOT NULL
             UNION SELECT value FROM json_each(?1)",
            [serde_json::to_string(also)?],
        )?;
        let mut workspaces =
            workspace_facts_in(&tx, super::workspaces::listed_workspaces_in(&tx, None)?)?;
        // The list command orders by branch and path. Machine state has always
        // ordered each Work's Workspaces, including unbound ones, by ID.
        workspaces.sort_unstable_by(|a, b| a.workspace.id.as_str().cmp(b.workspace.id.as_str()));
        let mut by_work: HashMap<Option<WorkId>, Vec<_>> = HashMap::new();
        for workspace in workspaces {
            by_work
                .entry(workspace.workspace.work_id.clone())
                .or_default()
                .push(workspace);
        }
        for facts in &mut works {
            facts.workspaces = by_work
                .remove(&Some(facts.work.clone()))
                .unwrap_or_default();
        }
        Ok(MachineFacts {
            works,
            unbound_workspaces: by_work.remove(&None).unwrap_or_default(),
            provider_waits: provider_waits_in(&tx)?,
        })
    }
}

fn work_facts_in(
    conn: &Connection,
    carried: &str,
    args: impl Params,
) -> StoreResult<Vec<WorkFacts>> {
    let mut query = conn.prepare_cached(&format!(
        "WITH carried(work_id) AS ({carried})
         SELECT {attempt}, {SAVED_GRAPH_COLUMNS}, c.work_id,
                l.open_at IS NOT NULL AS open,l.paused_at IS NOT NULL AS held,
                l.completion_request IS NOT NULL AS queued,
                EXISTS(SELECT 1 FROM task_auto m WHERE m.task_id=c.work_id AND m.state='on') AS auto,
                (p.run_id IS NOT NULL AND p.ended_at IS NULL) AS primary_unended,
                (SELECT ps.id FROM task_primary_sessions tp
                 JOIN agent_sessions ps ON ps.id=tp.session_id
                 WHERE tp.task_id=c.work_id AND ps.completed_at IS NULL) AS primary_session,
                s.id AS step_id,s.stop_kind IS NOT NULL AS step_is_stop,s.session_id AS step_session,
                agent.provider AS step_provider,agent.model AS step_model,
                {PRIMARY_EXTERNAL_WAIT}
         FROM carried c
         LEFT JOIN work_local l ON l.work_id=c.work_id
         LEFT JOIN primary_runs p ON p.task_id=c.work_id
         LEFT JOIN task_auto a ON a.task_id=p.task_id
         {LATEST_PRIMARY_ATTEMPT}
         LEFT JOIN run_steps s ON s.seq=(
             SELECT seq FROM run_steps WHERE run_id=p.run_id AND ended_at IS NULL
             ORDER BY seq DESC LIMIT 1
         )
         LEFT JOIN agent_sessions agent ON agent.id=s.session_id
         ORDER BY c.work_id",
        attempt = run_columns("g"),
    ))?;
    let mut rows = query.query(args)?;
    let processes = super::runs::open_processes(conn)?;
    let mut works = Vec::new();
    let mut queued = Vec::new();
    while let Some(row) = rows.next()? {
        let primary = if row.get::<_, Option<String>>("run_id")?.is_some() {
            Some(read_saved_graph(&processes, row)?)
        } else {
            None
        };
        let current_step = match row.get::<_, Option<String>>("step_id")? {
            Some(id) => Some(CurrentStepFacts {
                id: RunStepId::from_raw(id),
                stop: row.get("step_is_stop")?,
                session_id: row.get("step_session")?,
                provider: row.get("step_provider")?,
                model: row.get("step_model")?,
            }),
            None => None,
        };
        let work: WorkId = row.get("work_id")?;
        if row.get("queued")? {
            queued.push(work.clone());
        }
        works.push(WorkFacts {
            work,
            completion: None,
            open: row.get("open")?,
            auto: row.get("auto")?,
            primary_session: row
                .get::<_, Option<String>>("primary_session")?
                .map(LfSessionId::from),
            held: row.get("held")?,
            primary,
            primary_unended: row.get("primary_unended")?,
            current_step,
            checkpoints: Vec::new(),
            workspaces: Vec::new(),
        });
    }
    if !queued.is_empty() {
        let ids = super::children::ids_json(queued.iter().map(WorkId::as_str));
        let mut deliveries = super::task_details::task_deliveries_in(conn, &ids)?;
        for facts in &mut works {
            facts.completion = deliveries.remove(&facts.work).and_then(|d| d.completion);
        }
    }
    let stopped: Vec<_> = works
        .iter()
        .filter_map(|facts| {
            let primary = facts.primary.as_ref()?;
            primary.breakpoint.as_ref()?;
            Some(&primary.run_id)
        })
        .collect();
    if !stopped.is_empty() {
        let mut checkpoints: HashMap<RunId, Vec<_>> = HashMap::new();
        let run_ids = serde_json::to_string(&stopped)?;
        for checkpoint in super::runs::waiting_checkpoints_in(conn, Some(&run_ids))? {
            checkpoints
                .entry(checkpoint.run_id.clone())
                .or_default()
                .push(checkpoint);
        }
        for facts in &mut works {
            if let Some(primary) = &facts.primary {
                facts.checkpoints = checkpoints.remove(&primary.run_id).unwrap_or_default();
            }
        }
    }
    Ok(works)
}

#[cfg(test)]
mod tests {
    use loopflow_model::contract::QueuedCompletion;
    use loopflow_model::id::{LfProcessId, RunId, WorkId, WorkspaceId};

    use crate::process::Starter;
    use crate::{test_fixture, StoreError};

    #[test]
    fn machine_facts_cover_live_work_and_unowned_workspaces_by_search() {
        let home = tempfile::tempdir().unwrap();
        let store = test_fixture::open(&home.path().join("store.db")).unwrap();
        store.test_session("session_holder", &crate::session_record::new_artifact_key());
        let [running, open, ended, also, held] = [(); 5].map(|_| WorkId::new());
        let [latest, previous, other, survivor] = [(); 4].map(|_| LfProcessId::new());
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
                 INSERT INTO pr_landings(id,repo,pr_number,worktree,branch,requested_head_sha,
                                         observed_head_sha,state,generation,created_at,updated_at,
                                         workspace_id,superseded_at)
                 VALUES('land-current','/repo',7,'/repo/loose','loose','abc','abc','watching',2,2,2,
                        'ws_00000000000000000000000000000002',NULL),
                       ('land-retired','/repo',7,'/repo/loose','loose','abc','abc','closed',1,1,3,
                        'ws_00000000000000000000000000000002',3);
                 INSERT INTO ci_incidents(identity,landing_id,repo,pr_number,failed_head_sha,
                                          failure_set_json,poll_observed_at,claimed_landing_generation,
                                          green_at,created_at,updated_at)
                 VALUES('current','land-current','/repo',7,'abc','[\"tests\"]',2,2,NULL,2,2),
                       ('stale','land-current','/repo',7,'old','[]',3,1,NULL,3,3),
                       ('green','land-current','/repo',7,'fixed','[]',4,2,4,4,4);
                 INSERT INTO ci_incidents(identity,landing_id,repo,pr_number,failed_head_sha,
                     failure_set_json,poll_observed_at,claimed_landing_generation,created_at,updated_at,
                     repair_session_id,repair_started_at,repair_finished_at)
                 VALUES('finished','land-current','/repo',7,'old','[]',5,2,5,6,'session_holder',5,6);
                 UPDATE ci_incidents SET repair_session_id='session_holder',repair_started_at=2
                     WHERE identity='current';
                 INSERT INTO runs(run_id,task_id,workspace_id,graph,step,updated_at)
                 VALUES('run_1','{running}','ws_00000000000000000000000000000001','{{}}','review',2),
                       ('run_ended','{open}',NULL,'{{}}','end',3),
                       ('run_wait','{held}',NULL,'{{}}','wait',3);
                 UPDATE runs SET run_start=json_quote('cursor'),lf_process_id='{latest}' WHERE run_id='run_1';
                 INSERT INTO work_local(work_id,open_at) VALUES('{open}',5),('{ended}',NULL);
                 UPDATE tasks SET issue_identifier=NULL WHERE id='{open}';
                 UPDATE work_local SET completion_request=1 WHERE work_id='{open}';
                 INSERT INTO run_attempts(lf_process_id,run_id,graph,compiled,started_at,ended_at)
                 VALUES('limit_attempt','run_1','review','{{}}',1,2);
                 INSERT INTO run_attempts(lf_process_id,run_id,graph,compiled,started_at,ended_at,
                                          task_id)
                 VALUES('{previous}','run_1','review','{{}}',1,2,'{running}'),
                       ('{latest}','run_1','review','{{}}',2,3,'{running}'),
                       ('{other}','run_1','review','{{}}',4,5,'{running}');
                 INSERT INTO run_steps(id,run_id,started_at,ended_at,graph_lf_process_id,
                                       node,iterations,lf_process_id)
                 VALUES('step_00000000000000000000000000000002','run_1',1,2,'limit_attempt',0,'[]','limit_old'),
                       ('step_00000000000000000000000000000003','run_1',1,2,'limit_attempt',0,'[]','limit_latest'),
                       ('step_00000000000000000000000000000004','run_1',1,2,'limit_attempt',0,'[]','limit_expired'),
                       ('step_00000000000000000000000000000005','run_1',1,2,'limit_attempt',0,'[]','limit_switched');
                 INSERT INTO run_steps(run_id,started_at,graph_lf_process_id,node,iterations,lf_process_id,pid)
                 VALUES('run_1',1,'{previous}',0,'[]','{survivor}',123);
                 INSERT INTO run_steps(id,run_id,started_at,stop_kind,stop_generation,stop_payload)
                 VALUES('step_00000000000000000000000000000001','run_1',2,'checkpoint',1,'{{}}'),
                       ('step_00000000000000000000000000000006','run_wait',3,'external_wait',1,'{{}}');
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
            facts = Some(crate::query_plans::assert_no_empty_writes(&store, || {
                store
                    .machine_facts(&[also.clone(), running.clone()])
                    .unwrap()
            }));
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
        let watched = facts.works.iter().find(|work| work.work == open).unwrap();
        let label = store.work_label(&open).unwrap();
        assert_eq!(
            watched.completion,
            Some(QueuedCompletion::of(&label, None, None))
        );
        assert_eq!(
            watched.primary.as_ref().unwrap().run_id.as_str(),
            "run_ended"
        );
        assert!(watched.current_step.is_none());
        let waiting = facts.works.iter().find(|work| work.work == held).unwrap();
        assert!(waiting.primary.as_ref().unwrap().external_wait);
        assert!(waiting.checkpoints.is_empty());
        let carried = facts
            .works
            .iter()
            .find(|work| work.work == running)
            .unwrap();
        assert_eq!(carried.primary.as_ref().unwrap().run_id.as_str(), "run_1");
        let attempt = carried
            .primary
            .as_ref()
            .unwrap()
            .latest_attempt
            .as_ref()
            .unwrap();
        assert_eq!(attempt.id, latest);
        let run = store.run(&RunId::from_raw("run_1")).unwrap().unwrap();
        let super::super::runs::RunPosition::Primary(position) = run.header.position else {
            panic!("expected the standing Run");
        };
        assert_eq!(position.latest_attempt.unwrap().id, latest);
        assert_eq!(position.open_processes.len(), 1);
        assert_eq!(position.open_processes[0].id, survivor);
        assert_eq!(
            carried.primary.as_ref().unwrap().open_processes,
            position.open_processes
        );
        let step = carried.current_step.as_ref().unwrap();
        assert_eq!(
            (step.id.as_str(), step.stop),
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
        assert_eq!(carried.checkpoints.len(), 1);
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
        assert_eq!(loose.pr.as_ref().unwrap().task_id, None);
        assert!(loose.primary_run_id.is_none());
        assert_eq!(loose.landing.as_ref().unwrap().id.as_str(), "land-current");
        let incident = loose.incident.as_ref().unwrap();
        assert_eq!(incident.handoff, Some(("session_holder".into(), 2)));
        assert_eq!(
            (
                incident.identity.as_str(),
                incident.failed_head_sha.as_str(),
                incident.failing_checks.as_slice()
            ),
            ("current", "abc", &["tests".to_owned()][..])
        );
        let filtered = crate::query_plans::statements(&store, || {
            let listed = store.live_workspace_facts(Some(&running)).unwrap();
            assert_eq!(listed.len(), 1);
            assert_eq!(listed[0].workspace.id, carried.workspaces[0].workspace.id);
        });
        let single = store.work_execution_facts(running).unwrap();
        assert_eq!(single.current_step, carried.current_step);
        assert_eq!(single.checkpoints, carried.checkpoints);
        assert_eq!(
            single.workspaces[0].workspace.id,
            carried.workspaces[0].workspace.id
        );
        let mut listed = Vec::new();
        let list_statements = crate::query_plans::statements(&store, || {
            listed = store.live_workspace_facts(None).unwrap();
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
        let scans = crate::query_plans::growing_scans(
            &store,
            &[statements.clone(), list_statements.clone(), filtered].concat(),
        );
        assert!(scans.is_empty(), "{scans:#?}");

        {
            let conn = store.conn.lock().unwrap();
            for i in 0..40 {
                let work = WorkId::new();
                let workspace = WorkspaceId::new();
                conn.execute(
                    "INSERT INTO tasks(id,repository_id,created_at) VALUES(?1,?2,9)",
                    rusqlite::params![work.as_str(), repo],
                )
                .unwrap();
                super::super::work_local::request_completion_in(&conn, &work, 1).unwrap();
                conn.execute(
                    "INSERT INTO workspaces(id,work_id,repo_id,path) VALUES(?1,?2,?3,?4)",
                    rusqlite::params![
                        workspace.as_str(),
                        work.as_str(),
                        repo,
                        format!("/repo/extra-{i}")
                    ],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO runs(run_id,task_id,workspace_id,graph,step,updated_at)
                     VALUES(?1,?2,?3,'{}','review',9)",
                    rusqlite::params![RunId::new().as_str(), work.as_str(), workspace.as_str()],
                )
                .unwrap();
            }
        }
        let with_more = crate::query_plans::statements(&store, || {
            let facts = store.machine_facts(&[]).unwrap();
            assert_eq!(facts.unbound_workspaces.len(), 1);
            assert_eq!(facts.works.len(), 43);
            assert_eq!(
                facts
                    .works
                    .iter()
                    .filter(|w| w.completion.is_some())
                    .count(),
                41
            );
        });
        assert_eq!(
            with_more.len(),
            statements.len(),
            "Workspace fan-out added queries"
        );
        let with_more = crate::query_plans::statements(&store, || {
            assert_eq!(store.live_workspace_facts(None).unwrap().len(), 42);
        });
        assert_eq!(
            with_more.len(),
            list_statements.len(),
            "listing added queries"
        );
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

        let facts = store.live_workspace_facts(None).unwrap();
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
