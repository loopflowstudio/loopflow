//! This Machine's execution readings, derived from its store in one snapshot
//! and never kept as a separate queue.

use std::collections::{BTreeMap, HashMap};

use loopflow_model::contract::{
    CheckpointParty, MachineState, ProviderLimit, RunState, RunStatus, SessionStatus, UnixSeconds,
    WorkExecution, WorkExecutionStatus,
};
use loopflow_model::delivery::PrLandingState;
use loopflow_model::durable::TaskId;
use loopflow_model::id::WorkId;
use loopflow_model::session::SessionState;
use loopflow_storage::sqlite::machine_state::WorkFacts;
use loopflow_storage::sqlite::SqliteStore;

/// This Machine's Works, Workspaces and Sessions, from its store.
pub fn machine() -> anyhow::Result<MachineState> {
    let store = local_store()?;
    let _snapshot = store.read_snapshot()?;
    machine_state(&store)
}

/// How a person names each of `works` here: its path, else its short ID.
pub fn work_labels<'a>(
    works: impl IntoIterator<Item = &'a WorkId>,
) -> anyhow::Result<HashMap<WorkId, String>> {
    let store = local_store()?;
    works
        .into_iter()
        .map(|work| {
            let label = store.work_label(&TaskId::from_raw(work.as_str()))?;
            Ok((work.clone(), label))
        })
        .collect()
}

pub(super) fn local_store() -> anyhow::Result<SqliteStore> {
    let path = crate::store::database_path_from_env()?;
    Ok(crate::store::opening::open_read_only_validated(&path)?)
}

/// Every Work with a live primary Run, a live Workspace, a live Session or
/// a person's open view here. A closed Session is history, not state, except
/// a dormant one, which reads `Closed` so a client can still wake it.
pub fn machine_state(store: &SqliteStore) -> anyhow::Result<MachineState> {
    let observed_at = loopflow_storage::rows::now_unix();
    let mut sessions = sessions(store, None, observed_at)?;
    let unbound_sessions = sessions.remove(&None).unwrap_or_default();
    let also = sessions
        .keys()
        .flatten()
        .map(|work| TaskId::from_raw(work.clone()))
        .collect::<Vec<_>>();
    let facts = store.machine_facts(&also)?;
    let works = facts
        .works
        .into_iter()
        .map(|work| {
            let sessions = sessions
                .remove(&Some(work.work.to_string()))
                .unwrap_or_default();
            work_execution(work, sessions)
        })
        .collect::<anyhow::Result<_>>()?;
    Ok(MachineState {
        observed_at: UnixSeconds(observed_at),
        works,
        unbound_workspaces: facts
            .unbound_workspaces
            .into_iter()
            .map(super::workspace::project)
            .collect::<anyhow::Result<_>>()?,
        unbound_sessions,
        provider_limits: facts
            .provider_waits
            .into_iter()
            .filter(|wait| !crate::observe::deadline(wait.retry_at))
            .map(|wait| ProviderLimit {
                sentence: format!(
                    "{}: {}. Retrying at {}.",
                    wait.provider,
                    wait.reason.trim_end_matches('.'),
                    crate::output::format_time(wait.retry_at)
                ),
                provider: wait.provider,
                reason: wait.reason,
                retry_at: UnixSeconds(wait.retry_at),
            })
            .collect(),
        disk: crate::disk::notice(&crate::store::lf_home_dir(), dirs::home_dir().as_deref()),
    })
}

pub(super) fn execution(store: &SqliteStore, work: &WorkId) -> anyhow::Result<WorkExecution> {
    let _snapshot = store.read_snapshot()?;
    let (facts, sessions) = work_reading(store, work)?;
    work_execution(facts, sessions)
}

/// Like Machine state, omit Work with only historical records. The caller
/// holds the snapshot across this and the planning read.
pub(super) fn observed_execution(
    store: &SqliteStore,
    work: &WorkId,
) -> anyhow::Result<Option<WorkExecution>> {
    let (facts, sessions) = work_reading(store, work)?;
    if !facts.open
        && !facts.held
        && !facts.primary_unended
        && facts.workspaces.is_empty()
        && sessions.is_empty()
    {
        return Ok(None);
    }
    work_execution(facts, sessions).map(Some)
}

fn work_reading(
    store: &SqliteStore,
    work: &WorkId,
) -> anyhow::Result<(WorkFacts, Vec<SessionStatus>)> {
    let task = TaskId::from_raw(work.as_str());
    let facts = store.work_execution_facts(task)?;
    let mut sessions = sessions(store, Some(work), loopflow_storage::rows::now_unix())?;
    Ok((
        facts,
        sessions.remove(&Some(work.to_string())).unwrap_or_default(),
    ))
}

fn sessions(
    store: &SqliteStore,
    work: Option<&WorkId>,
    observed_at: i64,
) -> anyhow::Result<BTreeMap<Option<String>, Vec<SessionStatus>>> {
    let filter = crate::session::SessionFilter {
        bound_work: work.cloned(),
        headless: true,
        raw: false,
        limit: 0,
        ..Default::default()
    };
    let mut sessions: BTreeMap<Option<String>, Vec<SessionStatus>> = BTreeMap::new();
    for summary in crate::store::session_projection::session_summaries(store, &filter, observed_at)?
    {
        let state = super::session::session_state(&summary);
        if state == SessionState::Closed && !super::session::is_dormant(&summary) {
            continue;
        }
        let work = summary
            .task_id
            .as_ref()
            .map(|task| task.as_str().to_owned())
            .or_else(|| {
                summary
                    .wave_id
                    .as_ref()
                    .map(|wave| wave.as_str().to_owned())
            });
        sessions.entry(work).or_default().push(SessionStatus {
            availability: super::session::session_availability(&summary),
            id: summary.id,
            title: summary.title,
            state,
        });
    }
    Ok(sessions)
}

fn work_execution(facts: WorkFacts, sessions: Vec<SessionStatus>) -> anyhow::Result<WorkExecution> {
    let primary_run = facts
        .primary
        .map(|primary| -> anyhow::Result<_> {
            let (state, sentence) = super::run::primary_state(&primary)?;
            let current_step_id = facts
                .current_step
                .filter(|(_, stop)| *stop || state == RunState::Running)
                .map(|(step, _)| step);
            Ok((
                RunStatus {
                    id: primary.saved.run_id,
                    state,
                    current_step_id,
                },
                sentence,
            ))
        })
        .transpose()?;
    let workspaces = facts
        .workspaces
        .into_iter()
        .map(super::workspace::project)
        .collect::<anyhow::Result<Vec<_>>>()?;
    let person_checkpoint = facts
        .checkpoints
        .iter()
        .find(|checkpoint| checkpoint.addressee == CheckpointParty::Person);
    let blocked_landing = workspaces
        .iter()
        .filter_map(|workspace| workspace.landing.as_ref())
        .find(|landing| landing.state == PrLandingState::Blocked);
    let (status, sentence) = match (facts.held, person_checkpoint, blocked_landing) {
        (true, _, _) => (WorkExecutionStatus::Held, "Held here.".into()),
        (false, Some(checkpoint), Some(landing)) => (
            WorkExecutionStatus::Ready,
            format!(
                "Waiting for your reply at {}; landing blocked: {}",
                checkpoint.question, landing.sentence
            ),
        ),
        (false, Some(checkpoint), None) => (
            WorkExecutionStatus::Ready,
            format!(
                "Waiting for your reply at {}{}",
                checkpoint.question,
                if checkpoint.question.ends_with('?') {
                    ""
                } else {
                    "."
                }
            ),
        ),
        (false, None, Some(landing)) => (
            WorkExecutionStatus::Ready,
            format!("Landing blocked: {}", landing.sentence),
        ),
        (false, None, None) => match (&primary_run, workspaces.first()) {
            (Some((run, sentence)), _) => {
                let status = match run.state {
                    RunState::Running => WorkExecutionStatus::Running,
                    RunState::Waiting => WorkExecutionStatus::Waiting,
                    _ => WorkExecutionStatus::Idle,
                };
                (status, sentence.clone())
            }
            (None, Some(workspace)) => (
                WorkExecutionStatus::Idle,
                format!("Checked out at {}.", workspace.path),
            ),
            (None, None) if !sessions.is_empty() => {
                (WorkExecutionStatus::Idle, "A Session is here.".into())
            }
            (None, None) if facts.open => (
                WorkExecutionStatus::Idle,
                "Watching here with nothing running.".into(),
            ),
            (None, None) => (WorkExecutionStatus::Idle, "Idle here.".into()),
        },
    };
    Ok(WorkExecution {
        work_id: WorkId::parse(facts.work.as_str())?,
        watching: facts.open,
        status,
        primary_run: primary_run.map(|(status, _)| status),
        checkpoints: facts.checkpoints,
        workspaces,
        sessions,
        sentence,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::task_work::{place_moved_task_graph, BreakpointArrival, TaskGraphRecord};
    use crate::task_graph::CapturedGraph;
    use loopflow_model::id::{LfProcessId, WorkspaceId};
    use rusqlite::Connection;

    #[test]
    fn ready_work_names_the_checkpoint_and_the_blocked_landing() {
        let (home, store, task) = loopflow_storage::test_fixture::unowned_task();
        let work = WorkId::parse(task.as_str()).unwrap();
        let workspace = WorkspaceId::new();
        let conn = Connection::open(store.path().unwrap()).unwrap();
        conn.execute_batch(&format!(
            "INSERT INTO workspaces(id,work_id,repo_id,path,branch,base_commit)
             SELECT '{workspace}',id,repository_id,'/work','topic','abc' FROM tasks WHERE id='{task}';
             INSERT INTO pull_requests(id,workspace_id,task_id,sequence,slug,branch,base_commit,
                  github_number,github_url,publication_requested_at,created_at,updated_at)
             VALUES('pr_00000000000000000000000000000001','{workspace}','{task}',1,'topic','topic','abc',7,'https://example.com/pull/7',1,1,1);
             INSERT INTO pr_landings(id,repo,pr_number,worktree,branch,task_id,
                  requested_head_sha,observed_head_sha,state,generation,blocked_reason,
                  created_at,updated_at,workspace_id)
             VALUES('landing_00000000000000000000000000000001','/repo',7,'/work','topic','{task}',
                  'abc','abc','blocked',1,'Branch protection requires review.',1,1,'{workspace}');"
        )).unwrap();
        let read_ready = || {
            let row = execution(&store, &work).unwrap();
            assert_eq!(row.status, WorkExecutionStatus::Ready);
            row.sentence
        };
        assert_eq!(
            read_ready(),
            "Landing blocked: Branch protection requires review."
        );

        let graph = CapturedGraph::load("feature", home.path())
            .unwrap()
            .unwrap();
        let arrival = BreakpointArrival {
            id: LfProcessId::new(),
            cursor: graph.find("after-explore").unwrap().cursor(),
            graph_process: None,
            position: None,
        };
        place_moved_task_graph(
            &store,
            &task,
            &TaskGraphRecord {
                graph,
                step: "Review?".into(),
                breakpoint: Some(arrival),
                run_start: None,
            },
            None,
        )
        .unwrap();
        assert_eq!(
            read_ready(),
            "Waiting for your reply at Review?; landing blocked: Branch protection requires review."
        );

        conn.execute(
            "UPDATE pr_landings SET state='watching',blocked_reason=NULL WHERE workspace_id=?1",
            [workspace.as_str()],
        )
        .unwrap();
        assert_eq!(read_ready(), "Waiting for your reply at Review?");
    }
}
