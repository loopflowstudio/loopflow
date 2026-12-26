//! This Machine's execution readings, derived from its store in one snapshot
//! and never kept as a separate queue.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use loopflow_model::contract::{
    CheckpointParty, MachineState, ProviderLimit, RegistrationStanding, RepositoryRegistration,
    RunState, RunStatus, SessionStatus, UnixSeconds, WorkExecution, WorkExecutionStatus,
};
use loopflow_model::delivery::PrLandingState;
use loopflow_model::durable::TaskId;
use loopflow_model::id::WorkId;
use loopflow_model::session::{SessionAvailability, SessionState};
use loopflow_storage::address::TemporaryRoots;
use loopflow_storage::sqlite::machine_state::{ProviderWait, WorkFacts, WorkspaceFacts};
use loopflow_storage::sqlite::{Revisions, SqliteStore};

use crate::repository::location;
use crate::store::{session_projection, ProcessIdentityEvidence};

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

/// Report Work with an open view, a hold, an unended primary Run, a live
/// Workspace, or a live or wanted dormant Session. Dormant Sessions read
/// as `Closed` so a client can still wake them.
pub fn machine_state(store: &SqliteStore) -> anyhow::Result<MachineState> {
    let activity = activity(store)?;
    let home = crate::store::lf_home_dir();
    Ok(MachineState {
        observed_at: UnixSeconds(activity.observed_at),
        // Fence attendance and Task controls without sending a new reading on every turn.
        read_at: Revisions::planning(store.planning_revision()?),
        repositories: repository_registrations(store, &home)?,
        works: activity.works,
        unbound_workspaces: activity
            .unbound_workspaces
            .into_iter()
            .map(super::workspace::project)
            .collect::<anyhow::Result<_>>()?,
        unbound_sessions: activity.unbound_sessions,
        provider_limits: activity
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
        disk: crate::disk::notice(&home, dirs::home_dir().as_deref()),
    })
}

pub(crate) fn repository_registrations(
    store: &SqliteStore,
    home: &Path,
) -> anyhow::Result<Vec<RepositoryRegistration>> {
    let plans = store.repository_plan_facts()?;
    let config = crate::config::files::read(&home.join("config.yaml")).ok();
    let manual = config.as_ref().and_then(crate::portfolio::manual_paths);
    let roots = TemporaryRoots::new(|path| crate::observe::try_canonicalize(path).ok().flatten());
    let mut rows: Vec<_> = plans
        .into_iter()
        .map(|plan| {
            let path = plan.path;
            let (standing, sentence) = match plan.selected_instead {
                Some(id) => (
                    RegistrationStanding::EarlierId,
                    format!("Earlier ID at {path}. Checkout selects {id}."),
                ),
                None if plan.removed_at.is_some() => (
                    RegistrationStanding::NotSelected,
                    location::removed_sentence(&path),
                ),
                None => checkout_standing(&path, manual.as_ref(), &roots),
            };
            RepositoryRegistration {
                repository_id: plan.id,
                path,
                standing,
                found_at: Vec::new(),
                sentence,
            }
        })
        .collect();
    let missing =
        |row: &RepositoryRegistration| row.standing == RegistrationStanding::CheckoutMissing;
    if !rows.iter().any(missing) {
        return Ok(rows);
    }
    let entries = config
        .as_ref()
        .and_then(|config| crate::portfolio::discovery_root(config, home).ok())
        .and_then(|root| crate::portfolio::discovery_entries(&root).ok());
    let (Some(entries), Ok(machine)) = (entries, store.saved_local_machine()) else {
        return Ok(rows);
    };
    let found = location::moved_checkouts(entries, &machine.id, &rows);
    for row in rows.iter_mut().filter(|row| missing(row)) {
        if let Some(paths) = found.get(&row.path) {
            row.found_at = paths.iter().cloned().collect();
            row.sentence = location::missing_sentence(&row.path, &row.found_at);
        }
    }
    Ok(rows)
}

fn checkout_standing(
    path: &str,
    manual: Option<&BTreeSet<PathBuf>>,
    temp_roots: &TemporaryRoots,
) -> (RegistrationStanding, String) {
    use RegistrationStanding::*;
    let raw = Path::new(path);
    let resolved = crate::observe::try_canonicalize(raw);
    if let Some(paths) = manual {
        let canonical = resolved.as_ref().ok().and_then(Option::as_deref);
        if !paths.contains(raw) && !canonical.is_some_and(|path| paths.contains(path)) {
            return (
                NotSelected,
                format!("Not in this Machine's portfolio ({path})."),
            );
        }
    }
    match resolved {
        Ok(None) if temp_roots.contains(raw) => {
            (Temporary, format!("Temporary checkout at {path} is gone."))
        }
        Ok(None) => (CheckoutMissing, location::missing_sentence(path, &[])),
        Err(_) => (Current, format!("Checkout unreadable at {path}.")),
        Ok(Some(canonical)) if temp_roots.contains(raw) || temp_roots.contains(&canonical) => {
            (Temporary, format!("Temporary checkout at {path}."))
        }
        Ok(Some(_)) => (Current, format!("Checkout at {path}.")),
    }
}

/// The inventory needs execution without observing every checkout and the disk.
#[derive(Debug)]
pub(super) struct MachineActivity {
    observed_at: i64,
    pub(super) works: Vec<WorkExecution>,
    unbound_sessions: Vec<SessionStatus>,
    unbound_workspaces: Vec<WorkspaceFacts>,
    provider_waits: Vec<ProviderWait>,
}

pub(super) fn activity(store: &SqliteStore) -> anyhow::Result<MachineActivity> {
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
    Ok(MachineActivity {
        observed_at,
        works,
        unbound_sessions,
        unbound_workspaces: facts.unbound_workspaces,
        provider_waits: facts.provider_waits,
    })
}

pub fn execution(store: &SqliteStore, work: &WorkId) -> anyhow::Result<WorkExecution> {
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
    let mut sessions: BTreeMap<Option<String>, Vec<SessionStatus>> = BTreeMap::new();
    for session in store.machine_sessions(work)? {
        if session.dormant {
            let work = session.work.map(|work| work.to_string());
            sessions.entry(work).or_default().push(SessionStatus {
                availability: None,
                id: session.id,
                title: session.title,
                state: SessionState::Closed,
            });
            continue;
        }
        let evidence = session.agent.as_ref().map_or(
            ProcessIdentityEvidence::Unknown,
            session_projection::agent_evidence,
        );
        let state = super::session::session_state_from_evidence(
            evidence,
            session.interactive,
            session.unviewed,
        );
        if state == SessionState::Closed {
            continue;
        }
        let available = evidence == ProcessIdentityEvidence::Live
            && session.available_at.is_some_and(|at| {
                at <= observed_at || (crate::observe::active() && crate::observe::deadline(at))
            });
        let work = session.work.map(|work| work.to_string());
        sessions.entry(work).or_default().push(SessionStatus {
            availability: available.then_some(SessionAvailability::Available),
            id: session.id,
            title: session.title,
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
    let mut repair = None;
    let mut workspaces = Vec::with_capacity(facts.workspaces.len());
    for facts in facts.workspaces {
        let (workspace, sentence) = super::workspace::project_with_repair(facts)?;
        repair = repair.or(sentence);
        workspaces.push(workspace);
    }
    let person_checkpoint = facts.checkpoints.iter().find(|checkpoint| {
        checkpoint.addressee == CheckpointParty::Person && checkpoint.answer.is_none()
    });
    let blocked_landing = workspaces
        .iter()
        .filter(|workspace| workspace.ended_at.is_none())
        .filter_map(|workspace| workspace.landing.as_ref())
        .find(|landing| landing.state == PrLandingState::Blocked);
    let (status, failed) = work_status(
        facts.held,
        person_checkpoint.is_some() || blocked_landing.is_some(),
        primary_run.as_ref().map(|(run, _)| run.state),
        workspaces
            .iter()
            .any(|workspace| workspace.ended_at.is_none() && workspace.ci_incident.is_some()),
    );
    let sentence = match (facts.held, person_checkpoint, blocked_landing) {
        (true, _, _) => "Held here.".into(),
        (false, Some(checkpoint), Some(landing)) => format!(
            "Waiting for your reply at {}; landing blocked: {}",
            checkpoint.question, landing.sentence
        ),
        (false, Some(checkpoint), None) => format!(
            "Waiting for your reply at {}{}",
            checkpoint.question,
            if checkpoint.question.ends_with('?') {
                ""
            } else {
                "."
            }
        ),
        (false, None, Some(landing)) => format!("Landing blocked: {}", landing.sentence),
        (false, None, None) => match (repair, &primary_run, workspaces.first()) {
            (Some(sentence), _, _) => sentence,
            (_, Some((_, sentence)), _) => sentence.clone(),
            (_, None, Some(workspace)) => format!("Checked out at {}.", workspace.path),
            (_, None, None) if !sessions.is_empty() => "A Session is here.".into(),
            (_, None, None) if facts.open => "Attending here with nothing running.".into(),
            (_, None, None) => "Idle here.".into(),
        },
    };
    Ok(WorkExecution {
        work_id: WorkId::parse(facts.work.as_str())?,
        attended: facts.open,
        auto: facts.auto,
        status,
        failed,
        primary_run: primary_run.map(|(status, _)| status),
        checkpoints: facts.checkpoints,
        workspaces,
        sessions,
        primary_session_id: facts.primary_session,
        sentence,
    })
}

fn work_status(
    held: bool,
    waiting_for_person: bool,
    run: Option<RunState>,
    ci_failed: bool,
) -> (WorkExecutionStatus, bool) {
    use WorkExecutionStatus::*;
    match run {
        _ if held => (Stopped, false),
        _ if waiting_for_person => (Waiting, false),
        Some(RunState::Running | RunState::Waiting) => (Working, false),
        Some(RunState::Failed) => (Stopped, true),
        _ if ci_failed => (Stopped, true),
        Some(RunState::Interrupted) => (Stopped, false),
        _ => (Idle, false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::task_work::{place_moved_task_graph, BreakpointArrival, TaskGraphRecord};
    use crate::task_graph::CapturedGraph;
    use crate::test_support::session::SessionHome;
    use loopflow_model::id::{
        AgentProcessId, AttachmentToken, LfProcessId, TerminalId, WorkspaceId,
    };
    use rusqlite::Connection;

    #[test]
    fn machine_keeps_each_registration_and_its_selected_identity_across_filters() {
        use loopflow_model::durable::RepositoryId;
        use loopflow_storage::test_fixture::{open, repository};
        use RegistrationStanding::*;

        let _lock = crate::journal::test_env_lock();
        let home = SessionHome::new();
        let store = open(&home.path().join("db")).unwrap();
        let temp = home.path().canonicalize().unwrap();
        let path = temp.to_str().unwrap();
        let selected = repository(&store, path);
        let earlier = RepositoryId::new();
        assert!(store.locate_repository(path, &earlier).unwrap());
        let missing = temp.join("missing");
        let locator = RepositoryId::new();
        assert!(store
            .locate_repository(missing.to_str().unwrap(), &locator)
            .unwrap());

        let mut state = machine_state(&store).unwrap();
        let rows = &state.repositories;
        assert_eq!(rows.len(), 3);
        let find = |id: &RepositoryId| {
            rows.iter()
                .find(|r| r.repository_id.as_str() == id.as_str())
                .unwrap()
        };
        assert_eq!(find(&selected).standing, Temporary);
        assert_eq!(find(&earlier).standing, EarlierId);
        assert!(find(&earlier).sentence.contains(selected.as_str()));
        assert_eq!(find(&locator).standing, Temporary);
        assert_eq!(
            find(&locator).sentence,
            format!("Temporary checkout at {} is gone.", missing.display())
        );
        assert_eq!(find(&locator).path, missing.to_str().unwrap());
        let before = state.repositories.clone();
        state.filter(&[WorkExecutionStatus::Waiting]);
        assert_eq!(state.repositories, before);
        assert_eq!(store.repository_id(path).unwrap(), Some(selected));
    }

    #[test]
    fn forgotten_locator_takes_precedence_over_manual_membership_until_restored() {
        use loopflow_model::durable::RepositoryId;
        use RegistrationStanding::*;

        let Some(home) = loopflow_storage::test_fixture::persistent_home() else {
            return;
        };
        let store = loopflow_storage::test_fixture::open(&home.path().join("db")).unwrap();
        let missing = home.path().join("missing");
        let path = missing.to_str().unwrap();
        let id = RepositoryId::new();
        assert!(store.locate_repository(path, &id).unwrap());
        let read = || {
            repository_registrations(&store, home.path())
                .unwrap()
                .pop()
                .unwrap()
        };
        assert_eq!(read().standing, CheckoutMissing);
        assert!(store.remove_registration(path).unwrap());
        assert_eq!(read().standing, NotSelected);
        let config = home.path().join("config.yaml");
        std::fs::write(&config, "portfolio: {mode: manual, paths: []}").unwrap();
        assert_eq!(
            read().sentence,
            format!("Removed from this Machine's portfolio ({path}).")
        );
        std::fs::remove_file(config).unwrap();
        std::fs::create_dir(&missing).unwrap();
        assert_eq!(read().standing, NotSelected);
        store.relocate_repository(&id, path).unwrap();
        assert_eq!(read().standing, Current);
    }

    #[test]
    fn registration_observes_manual_membership_and_symlink_changes() {
        use loopflow_storage::test_fixture::{open, repository};
        use std::os::unix::fs::symlink;
        use RegistrationStanding::*;

        let Some(home) = loopflow_storage::test_fixture::persistent_home() else {
            return;
        };
        let store = open(&home.path().join("db")).unwrap();
        let checkout = home.path().join("app");
        let alias = home.path().join("alias");
        let config = home.path().join("config.yaml");
        std::fs::create_dir(&checkout).unwrap();
        symlink(&checkout, &alias).unwrap();
        repository(&store, checkout.to_str().unwrap());
        let cache = std::sync::Arc::new(crate::observe::Cache::default());
        let read =
            || cache.capture(|| repository_registrations(&store, home.path()).unwrap()[0].standing);
        let (initial, dependencies) = read();
        assert_eq!(initial, Current);

        std::fs::write(
            &config,
            format!(
                "portfolio:\n  mode: manual\n  paths: ['{}']\n",
                alias.display()
            ),
        )
        .unwrap();
        cache.refresh_all();
        assert!(dependencies.changed());
        let (included, dependencies) = read();
        assert_eq!(included, Current);
        std::fs::remove_file(&alias).unwrap();
        symlink(home.path(), &alias).unwrap();
        cache.refresh_all();
        assert!(dependencies.changed());
        assert_eq!(read().0, NotSelected);

        for mode in ["folder", "invalid"] {
            std::fs::write(&config, format!("portfolio: {{mode: {mode}, paths: []}}")).unwrap();
            cache.refresh_all();
            assert_eq!(read().0, Current);
        }
        std::fs::remove_dir(&checkout).unwrap();
        cache.refresh_all();
        assert_eq!(read().0, CheckoutMissing);
    }

    #[test]
    fn checkout_standing_needs_positive_evidence_to_hide_an_existing_path() {
        use RegistrationStanding::*;
        let Some(home) = loopflow_storage::test_fixture::persistent_home() else {
            return;
        };
        let checkout = home.path().join("test-repo");
        std::fs::create_dir(&checkout).unwrap();
        let alias = home.path().join("alias");
        std::os::unix::fs::symlink(&checkout, &alias).unwrap();
        let path = alias.to_str().unwrap();
        let canonical = checkout.canonicalize().unwrap();
        let manual = BTreeSet::from([canonical.clone()]);
        assert_eq!(
            checkout_standing(path, Some(&manual), &TemporaryRoots::new(|_| None)).0,
            Current
        );
        let roots = TemporaryRoots::new(|_| Some(canonical));
        assert_eq!(checkout_standing(path, None, &roots).0, Temporary);

        // A symlink loop returns an error even when tests run as root.
        std::fs::remove_file(&alias).unwrap();
        std::os::unix::fs::symlink(&alias, &alias).unwrap();
        assert_eq!(
            checkout_standing(
                path,
                None,
                &TemporaryRoots::new(|_| Some(home.path().into()))
            ),
            (Current, format!("Checkout unreadable at {path}."))
        );
    }

    #[test]
    fn work_status_distinguishes_holds_failures_and_person_waits() {
        use WorkExecutionStatus::*;
        for (held, waiting, run, ci_failed, expected) in [
            (true, true, Some(RunState::Failed), true, (Stopped, false)),
            (false, true, Some(RunState::Running), true, (Waiting, false)),
            (
                false,
                false,
                Some(RunState::Running),
                true,
                (Working, false),
            ),
            (
                false,
                false,
                Some(RunState::Waiting),
                false,
                (Working, false),
            ),
            (false, false, Some(RunState::Failed), false, (Stopped, true)),
            (
                false,
                false,
                Some(RunState::Interrupted),
                false,
                (Stopped, false),
            ),
            (
                false,
                false,
                Some(RunState::Interrupted),
                true,
                (Stopped, true),
            ),
            (false, false, Some(RunState::Ended), true, (Stopped, true)),
            (false, false, Some(RunState::Ended), false, (Idle, false)),
            (false, false, None, false, (Idle, false)),
        ] {
            assert_eq!(work_status(held, waiting, run, ci_failed), expected);
        }
    }

    #[test]
    fn observed_execution_and_machine_state_protect_the_same_repositories() {
        use loopflow_model::contract::{MachineReading, MachineReadingValue, SetAside};
        use loopflow_model::durable::MachineId;
        use loopflow_storage::test_fixture::{open, persistent_home, repository};

        let _lock = crate::journal::test_env_lock();
        let home = SessionHome::new();
        let Some(checkout_parent) = persistent_home() else {
            return;
        };
        let missing = checkout_parent.path().join("missing");
        let task = TaskId::new();
        let work = WorkId::parse(task.as_str()).unwrap();
        let pid = std::process::id();
        let started = crate::process::os_process::process_started_at(pid)
            .unwrap()
            .unwrap();
        let carrier = LfProcessId::new();
        let agent = AgentProcessId::new();
        let session = format!(
            "INSERT INTO agent_sessions(id,title,title_source,created_at,cwd,task_id,interactive,input_published)
             VALUES('s','Session','human',1,'/repo','{task}',1,0);"
        );
        let dormant = format!("{session} UPDATE agent_sessions SET primary_scope='wave',agent_ended_at=5,idle_stopped_at=5;");
        let workspace = format!(
            "INSERT INTO workspaces(id,work_id,repo_id,path)
             SELECT '{}',id,repository_id,'/work' FROM tasks WHERE id='{task}';",
            WorkspaceId::new()
        );
        let graph = CapturedGraph::load("feature", home.path())
            .unwrap()
            .unwrap();
        let cursor = graph.find("after-explore").unwrap().cursor();
        let run = format!(
            "INSERT INTO runs(task_id,graph,step,updated_at) VALUES('{task}','{}','review',1);",
            serde_json::to_string(&graph).unwrap().replace('\'', "''")
        );
        let stop = serde_json::to_string(&BreakpointArrival {
            id: LfProcessId::new(),
            cursor: cursor.clone(),
            graph_process: None,
            position: None,
        })
        .unwrap();

        let running = format!(
            "{run} UPDATE runs SET run_start='{}',lf_process_id='{carrier}',
             run_pid={pid},run_os_started_at={started};",
            serde_json::to_string(&cursor).unwrap()
        );
        let waiting = format!(
            "{run} INSERT INTO run_steps(run_id,started_at,stop_kind,stop_generation,stop_payload)
             SELECT run_id,2,'checkpoint',1,'{stop}' FROM runs;"
        );
        let reserved = format!(
            "{session}
             INSERT INTO processes(id,trace_id,started_at,pid,os_started_at)
             VALUES('{carrier}','{carrier}',{started},{pid},{started});
             INSERT INTO processes(id,trace_id,kind,started_at,agent_session_id,attached_lf_process_id)
             VALUES('{agent}','{carrier}','agent',{started},'s','{carrier}');
             UPDATE agent_sessions SET agent_process_id='{agent}';"
        );
        let held = format!(
            r#"INSERT INTO work_local(work_id,paused_at,paused_by)
               VALUES('{task}',1,'{{"kind":"person"}}')"#
        );
        let auto = format!(
            r#"INSERT INTO task_auto(task_id,state,set_at,set_by)
               VALUES('{task}','on',2,'{{"kind":"person"}}')"#
        );
        let parked = format!(
            "{session} UPDATE agent_sessions SET agent_ended_at=5,idle_stopped_at=5;
             INSERT INTO task_primary_sessions(task_id,session_id) VALUES('{task}','s')"
        );

        type Case<'a> = (&'a str, &'a str, Option<fn(&WorkExecution) -> bool>);
        let cases: &[Case] = &[
            (
                "attended",
                &format!("INSERT INTO work_local(work_id,open_at) VALUES('{task}',1)"),
                Some(|row| row.attended),
            ),
            (
                "held",
                &held,
                Some(|row| row.status == WorkExecutionStatus::Stopped),
            ),
            (
                "running",
                &running,
                Some(|row| row.primary_run.as_ref().unwrap().state == RunState::Running),
            ),
            (
                "waiting",
                &waiting,
                Some(|row| row.primary_run.as_ref().unwrap().state == RunState::Waiting),
            ),
            (
                "interrupted",
                &run,
                Some(|row| row.primary_run.as_ref().unwrap().state == RunState::Interrupted),
            ),
            (
                "workspace",
                &workspace,
                Some(|row| !row.workspaces.is_empty()),
            ),
            ("reserved", &reserved, Some(|row| !row.sessions.is_empty())),
            (
                "dormant",
                &dormant,
                Some(|row| row.sessions[0].state == SessionState::Closed),
            ),
            ("unstarted", "", None),
            ("auto", &auto, None),
            (
                "ended-run",
                &format!("{run} UPDATE runs SET step='end'"),
                None,
            ),
            (
                "replaced-run",
                &format!("{run} UPDATE runs SET replaced_at=2"),
                None,
            ),
            (
                "ended-workspace",
                &format!("{workspace} UPDATE workspaces SET ended_at=2"),
                None,
            ),
            (
                "completed",
                &format!("{dormant} UPDATE agent_sessions SET completed_at=6"),
                None,
            ),
            (
                "ended-session",
                &format!("{session} UPDATE agent_sessions SET agent_ended_at=5"),
                None,
            ),
            ("parked", &parked, None),
        ];
        for &(name, sql, evidence) in cases {
            let store = open(&home.path().join(name)).unwrap();
            let repo = repository(&store, missing.to_str().unwrap());
            let conn = Connection::open(store.path().unwrap()).unwrap();
            conn.execute(
                "INSERT INTO tasks(id,repository_id,issue_identifier,created_at)
                 VALUES(?1,?2,'M-1',1)",
                [task.as_str(), repo.as_str()],
            )
            .unwrap();
            conn.execute_batch(sql)
                .unwrap_or_else(|err| panic!("{name}: {err}"));

            let _snapshot = store.read_snapshot().unwrap();
            let observed = observed_execution(&store, &work).unwrap();
            let value = machine_state(&store).unwrap();
            assert_eq!(value.works, observed.as_slice(), "{name}");
            assert_eq!(
                value.repositories[0].standing,
                RegistrationStanding::CheckoutMissing,
                "{name}"
            );
            let repositories = if let Some(evidence) = evidence {
                let row = observed.as_ref().expect(name);
                assert!(evidence(row), "{name}: {row:?}");
                vec![]
            } else {
                assert_eq!(observed, None, "{name}");
                vec![WorkId::parse(repo.as_str()).unwrap()]
            };
            let reading = MachineReading {
                machine: MachineId::new(),
                label: "Local".into(),
                reading: MachineReadingValue::Live { value },
            };
            let result =
                crate::set_aside::fold(&[reading], |works| store.repository_ancestors(works))
                    .unwrap();
            assert_eq!(result, SetAside::Known { repositories }, "{name}");
        }
    }

    #[test]
    fn machine_and_work_read_only_sessions_that_may_still_be_here() {
        let (_home, store, task) = loopflow_storage::test_fixture::unowned_task();
        let work = WorkId::parse(task.as_str()).unwrap();
        let conn = Connection::open(store.path().unwrap()).unwrap();
        let terminal = TerminalId::new();
        let agent = AgentProcessId::new();
        let reserved = AgentProcessId::new();
        let released = AgentProcessId::new();
        let holder = LfProcessId::new();
        let attachment = AttachmentToken::new();
        let pid = std::process::id();
        let started = crate::process::os_process::process_started_at(pid)
            .unwrap()
            .unwrap();
        conn.execute_batch(&format!(
            "INSERT INTO held_terminals(id,holder_build,created_at,viewed)
                 VALUES('{terminal}','fixture',1,0);
             INSERT INTO agent_sessions(id,title,title_source,created_at,cwd,task_id,interactive,input_published)
                 VALUES('live','B live','human',1,'/repo','{task}',1,0),
                       ('reserved','A reserved','human',1,'/repo','{task}',1,0),
                       ('released','C released','human',1,'/repo','{task}',1,0),
                       ('exited','Exited','human',1,'/repo','{task}',1,0),
                       ('completed','Completed','human',1,'/repo','{task}',1,0),
                       ('unbound','Unbound','human',1,'/repo',NULL,0,0);
             UPDATE agent_sessions SET completed_at=1 WHERE id='completed';
             UPDATE agent_sessions SET agent_ended_at=1 WHERE id='exited';
             INSERT INTO processes(id,trace_id,started_at,pid,os_started_at)
                 VALUES('{holder}','{holder}',{started},{pid},{started});
             INSERT INTO processes(id,trace_id,kind,started_at,agent_session_id,
                 attached_lf_process_id,attachment_token,pid,os_started_at)
                 VALUES('{reserved}','{holder}','agent',{started},'reserved','{holder}',NULL,NULL,NULL),
                       ('{released}','{holder}','agent',{started},'released',NULL,NULL,NULL,NULL),
                       ('{agent}','{holder}','agent',{started},'live',NULL,'{attachment}',{pid},{started});
             UPDATE agent_sessions SET agent_process_id='{released}' WHERE id='released';
             UPDATE agent_sessions SET agent_process_id='{reserved}' WHERE id='reserved';
             UPDATE agent_sessions SET agent_process_id='{agent}',held_terminal_id='{terminal}' WHERE id='live';
             INSERT INTO session_activity(session_id,agent_process_id,attachment_token,
                 observed_at,open_tools,pending_input,yielded)
                 VALUES('live','{agent}','{attachment}',500,0,0,0);"
        )).unwrap();

        let before_quiet = sessions(&store, Some(&work), 500).unwrap();
        assert_eq!(before_quiet[&Some(work.to_string())][1].availability, None);
        let after_quiet = 500 + crate::session::AVAILABILITY_QUIET_SECONDS;
        let quiet = sessions(&store, Some(&work), after_quiet).unwrap();
        assert_eq!(
            quiet[&Some(work.to_string())][1].availability,
            Some(SessionAvailability::Available),
        );

        let machine = machine_state(&store).unwrap();
        let [on_machine] = machine.works.as_slice() else {
            panic!("the bound Sessions should bring their Work into Machine state");
        };
        assert_eq!(
            on_machine.sessions,
            execution(&store, &work).unwrap().sessions
        );
        for row in &on_machine.sessions {
            let served = crate::ops::session::session_get(&store, row.id.as_str(), None)
                .unwrap()
                .expect("a Session on Machine state is gettable");
            assert_eq!(
                row.availability, served.status.availability,
                "machine.state and session.show must agree on availability of {}",
                row.id
            );
        }
        let rows = |rows: &[SessionStatus]| {
            rows.iter()
                .map(|row| (row.id.to_string(), row.state))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            rows(&on_machine.sessions),
            [
                ("reserved".into(), SessionState::Unknown),
                ("live".into(), SessionState::Detached),
            ]
        );
        assert_eq!(
            rows(&machine.unbound_sessions),
            [("unbound".into(), SessionState::Unknown)],
        );
    }

    #[test]
    fn machine_state_keeps_only_wanted_dormant_sessions() {
        let (_home, store, task) = loopflow_storage::test_fixture::unowned_task();
        let work = WorkId::parse(task.as_str()).unwrap();
        let conn = Connection::open(store.path().unwrap()).unwrap();
        conn.execute_batch(&format!(
            "INSERT INTO work_local(work_id,open_at) VALUES('{task}',1);
             INSERT INTO agent_sessions(
                 id,title,title_source,created_at,cwd,task_id,interactive,input_published,
                 primary_scope,agent_ended_at,idle_stopped_at,completed_at)
             VALUES
                 ('task-primary','A task primary','human',1,'/repo','{task}',1,0,NULL,5,5,NULL),
                 ('wave-primary','B wave primary','human',1,'/repo','{task}',1,0,'wave',5,5,NULL),
                 ('ended-not-parked','C ended','human',1,'/repo','{task}',1,0,'wave',5,NULL,NULL),
                 ('completed','D completed','human',1,'/repo','{task}',1,0,'wave',5,5,6),
                 ('headless','E headless','human',1,'/repo','{task}',0,0,'wave',5,5,NULL);
             INSERT INTO task_primary_sessions(task_id,session_id) VALUES('{task}','task-primary');"
        ))
        .unwrap();

        let visible = || {
            let machine = machine_state(&store).unwrap();
            let on_machine = machine
                .works
                .iter()
                .find(|entry| entry.work_id == work)
                .expect("work appears in machine state");
            assert_eq!(
                on_machine.sessions,
                execution(&store, &work).unwrap().sessions
            );
            on_machine
                .sessions
                .iter()
                .map(|row| (row.id.to_string(), row.state, row.availability))
                .collect::<Vec<_>>()
        };

        assert_eq!(
            visible(),
            [
                ("task-primary".into(), SessionState::Closed, None),
                ("wave-primary".into(), SessionState::Closed, None),
            ]
        );

        // Closing the Task drops its parked primary conversation, while the Wave primary stays.
        conn.execute(
            "UPDATE work_local SET open_at=NULL WHERE work_id=?1",
            [task.as_str()],
        )
        .unwrap();
        assert_eq!(
            visible(),
            [("wave-primary".into(), SessionState::Closed, None)],
            "closed Task's parked conversation is history"
        );
        assert_eq!(
            execution(&store, &work).unwrap().primary_session_id,
            Some("task-primary".into()),
            "the saved primary is named after its conversation leaves the rows"
        );
        conn.execute(
            "UPDATE agent_sessions SET completed_at=7 WHERE id='task-primary'",
            [],
        )
        .unwrap();
        assert_eq!(execution(&store, &work).unwrap().primary_session_id, None);

        // Reopening with auto enabled also treats the Task's parked primary as history.
        conn.execute(
            "UPDATE work_local SET open_at=2 WHERE work_id=?1",
            [task.as_str()],
        )
        .unwrap();
        conn.execute(
            r#"INSERT INTO task_auto(task_id,state,set_at,set_by) VALUES(?1,'on',2,'{"kind":"person"}')"#,
            [task.as_str()],
        )
        .unwrap();
        assert_eq!(
            visible(),
            [("wave-primary".into(), SessionState::Closed, None)],
            "auto Task's parked conversation is history"
        );
    }

    #[test]
    fn waiting_work_names_the_checkpoint_and_the_blocked_landing() {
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
        let read_waiting = || {
            let row = execution(&store, &work).unwrap();
            assert_eq!(row.status, WorkExecutionStatus::Waiting);
            assert!(!row.failed);
            row.sentence
        };
        assert_eq!(
            read_waiting(),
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
            read_waiting(),
            "Waiting for your reply at Review?; landing blocked: Branch protection requires review."
        );

        conn.execute(
            "UPDATE pr_landings SET state='watching',blocked_reason=NULL,
                repair_waiting_on='Graph run example',repair_waiting_since=unixepoch() WHERE workspace_id=?1",
            [workspace.as_str()],
        )
        .unwrap();
        assert_eq!(read_waiting(), "Waiting for your reply at Review?");
    }
}
