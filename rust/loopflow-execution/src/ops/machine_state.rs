//! This Machine's execution readings, derived from its store in one snapshot
//! and never kept as a separate queue.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use loopflow_harness::named_model;
use loopflow_model::contract::{
    CheckpointParty, MachineState, ProviderLimit, QueuedCompletionStatus, RegistrationStanding,
    RepositoryRegistration, RunState, RunStatus, SessionStatus, UnixSeconds, WorkAgent,
    WorkExecution, WorkExecutionStatus,
};
use loopflow_model::delivery::PrLandingState;

use loopflow_model::id::WorkId;
use loopflow_model::session::{SessionAvailability, SessionState};
use loopflow_storage::address::TemporaryRoots;
use loopflow_storage::sqlite::machine_state::{
    CurrentStepFacts, ProviderWait, WorkFacts, WorkspaceFacts,
};
use loopflow_storage::sqlite::{Revisions, SqliteStore};

use crate::repository::location;
use crate::store::{session_projection, ProcessIdentityEvidence};
use crate::{observe, repository::selection};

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
            let label = store.work_label(work)?;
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
    use RegistrationStanding::*;
    let plans = store.repository_plan_facts()?;
    let config = crate::config::files::read(&home.join("config.yaml")).ok();
    let manual = config.as_ref().and_then(selection::manual_paths);
    let roots = TemporaryRoots::new(|path| observe::try_canonicalize(path).ok().flatten());
    let mut registered = BTreeSet::new();
    // Several retained IDs can name the same checkout.
    let mut checkouts = HashMap::new();
    let mut rows: Vec<_> = plans
        .iter()
        .map(|plan| {
            let path = &plan.path;
            let checkout = plan.removed_at.is_none().then(|| {
                checkouts
                    .entry(path)
                    .or_insert_with(|| location::observe_checkout(path))
            });
            let launchable = checkout
                .as_ref()
                .is_some_and(|c| matches!(c.live, Ok(Some(_))));
            let (standing, sentence) = match (&plan.selected_instead, checkout) {
                (Some(id), _) => (
                    EarlierId,
                    format!("Earlier ID at {path}. Checkout selects {id}."),
                ),
                (None, None) => (NotSelected, location::removed_sentence(path)),
                (None, Some(checkout)) => {
                    registered.insert(PathBuf::from(path));
                    if let Some(canonical) = &checkout.canonical {
                        registered.insert(canonical.clone());
                    }
                    checkout_standing(path, checkout, manual.as_ref(), &roots)
                }
            };
            RepositoryRegistration {
                repository_id: plan.id.clone(),
                path: path.clone(),
                standing,
                launchable,
                found_at: Vec::new(),
                sentence,
            }
        })
        .collect();
    if !rows.iter().any(|row| row.standing == CheckoutMissing) {
        return Ok(rows);
    }
    let addresses = rows
        .iter()
        .map(|row| (row.repository_id.as_str(), row.path.as_str()));
    let Some(found) = config.and_then(|config| {
        let machine = store.saved_local_machine().ok()?;
        location::moved_checkouts(&machine.id, home, &config, addresses, registered).ok()
    }) else {
        return Ok(rows);
    };
    for row in rows
        .iter_mut()
        .filter(|row| row.standing == CheckoutMissing)
    {
        if let Some(paths) = found.get(&row.path) {
            row.found_at.clone_from(paths);
            row.sentence.push_str(&location::found_at_suffix(paths));
        }
    }
    Ok(rows)
}

fn checkout_standing(
    path: &str,
    checkout: &location::CheckoutObservation,
    manual: Option<&BTreeSet<PathBuf>>,
    temp_roots: &TemporaryRoots,
) -> (RegistrationStanding, String) {
    use RegistrationStanding::*;
    let raw = Path::new(path);
    let canonical = checkout.canonical.as_deref();
    let missing = matches!(checkout.live, Ok(None));
    if let Some(paths) = manual {
        let listed = paths.contains(raw) || canonical.is_some_and(|path| paths.contains(path));
        if !missing && !listed {
            return (NotSelected, format!("Not in the manual list ({path})."));
        }
    }
    match canonical {
        None if missing && temp_roots.contains(raw) => {
            return (Temporary, format!("Temporary checkout at {path} is gone."));
        }
        Some(canonical) if temp_roots.contains(raw) || temp_roots.contains(canonical) => {
            return (Temporary, format!("Temporary checkout at {path}."));
        }
        _ => {}
    }
    let standing = if missing { CheckoutMissing } else { Current };
    (standing, checkout.sentence(path))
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
    let also = sessions.keys().flatten().cloned().collect::<Vec<_>>();
    let facts = store.machine_facts(&also)?;
    let works = facts
        .works
        .into_iter()
        .map(|work| {
            let sessions = sessions
                .remove(&Some(work.work.clone()))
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
        && facts.completion.is_none()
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
    let facts = store.work_execution_facts(work.clone())?;
    let mut sessions = sessions(store, Some(work), loopflow_storage::rows::now_unix())?;
    Ok((
        facts,
        sessions.remove(&Some(work.clone())).unwrap_or_default(),
    ))
}

fn sessions(
    store: &SqliteStore,
    work: Option<&WorkId>,
    observed_at: i64,
) -> anyhow::Result<HashMap<Option<WorkId>, Vec<SessionStatus>>> {
    let mut sessions: HashMap<Option<WorkId>, Vec<SessionStatus>> = HashMap::new();
    for session in store.machine_sessions(work)? {
        let evidence = if session.dormant {
            ProcessIdentityEvidence::Dead
        } else {
            session.agent.as_ref().map_or(
                ProcessIdentityEvidence::Unknown,
                session_projection::agent_evidence,
            )
        };
        let state = super::session::session_state_from_evidence(
            evidence,
            session.interactive,
            session.unviewed,
        );
        if state == SessionState::Closed && !session.dormant {
            continue;
        }
        let available = evidence == ProcessIdentityEvidence::Live
            && session.available_at.is_some_and(|at| {
                at <= observed_at || (crate::observe::active() && crate::observe::deadline(at))
            });
        sessions
            .entry(session.work)
            .or_default()
            .push(SessionStatus {
                availability: available.then_some(SessionAvailability::Available),
                id: session.id,
                workspace_id: session.workspace,
                title: session.title,
                state,
            });
    }
    Ok(sessions)
}

/// Titles need the same status and step, without loading every conversation.
pub(crate) fn title_standing(
    store: &SqliteStore,
    task: &WorkId,
) -> anyhow::Result<(Option<String>, Option<String>)> {
    let facts = store.work_execution_facts(task.clone())?;
    let (execution, step) = project_execution(facts, Vec::new())?;
    Ok((execution.status_word, step))
}

fn work_execution(facts: WorkFacts, sessions: Vec<SessionStatus>) -> anyhow::Result<WorkExecution> {
    project_execution(facts, sessions).map(|(execution, _)| execution)
}

fn project_execution(
    facts: WorkFacts,
    sessions: Vec<SessionStatus>,
) -> anyhow::Result<(WorkExecution, Option<String>)> {
    let (primary_run, run_sentence, step_name) = if let Some(primary) = facts.primary {
        let (state, sentence, name) = super::run::primary_state(&primary)?;
        let run = RunStatus {
            id: primary.run_id,
            state,
            current_step_id: facts
                .current_step
                .as_ref()
                .filter(|step| step.stop || state == RunState::Running)
                .map(|step| step.id.clone()),
        };
        (Some(run), Some(sentence), name)
    } else {
        (None, None, None)
    };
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
    let run_state = primary_run.as_ref().map(|run| run.state);
    let completion = facts
        .completion
        .as_ref()
        .filter(|_| matches!(run_state, None | Some(RunState::Ended)));
    let failed_completion = completion.filter(|c| c.status == QueuedCompletionStatus::Failed);
    let (status, failed) = work_status(
        facts.held,
        person_checkpoint.is_some() || blocked_landing.is_some() || failed_completion.is_some(),
        run_state,
        workspaces
            .iter()
            .any(|workspace| workspace.ended_at.is_none() && workspace.ci_incident.is_some()),
    );
    let agent = match (status, run_state, facts.current_step) {
        (WorkExecutionStatus::Working, Some(RunState::Running), Some(step)) if !step.stop => {
            work_agent(step, &sessions)
        }
        _ => None,
    };
    let progress = failed_completion
        .map(|c| c.sentence.clone())
        .or(repair)
        .or_else(|| completion.map(|c| c.sentence.clone()))
        .or(run_sentence);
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
        (false, None, None) => match (progress, workspaces.first()) {
            (Some(sentence), _) => sentence,
            (None, Some(workspace)) => format!("Checked out at {}.", workspace.path),
            (None, None) if !sessions.is_empty() => "A Session is here.".into(),
            (None, None) if facts.open => "Attending here with nothing running.".into(),
            (None, None) => "Idle here.".into(),
        },
    };
    Ok((
        WorkExecution {
            work_id: facts.work,
            attended: facts.open,
            auto: facts.auto,
            status,
            failed,
            status_word: status.word(failed).map(str::to_owned),
            completion: facts.completion,
            primary_run,
            agent,
            checkpoints: facts.checkpoints,
            workspaces,
            sessions,
            primary_session_id: facts.primary_session,
            sentence,
        },
        step_name,
    ))
}

fn work_agent(step: CurrentStepFacts, sessions: &[SessionStatus]) -> Option<WorkAgent> {
    let session_id = step.session_id?;
    if !sessions
        .iter()
        .any(|s| s.id == session_id && super::session::is_running(s.state))
    {
        return None;
    }
    let agent = named_model(step.provider.as_deref(), step.model.as_deref())?;
    Some(WorkAgent {
        session_id,
        harness: agent.harness,
        model: agent.model,
        label: agent.label,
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
    use loopflow_model::contract::{MachineReading, MachineReadingValue, SetAside};
    use loopflow_model::durable::MachineId;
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

    fn main_checkout(path: &Path) {
        let git = path.join(".git");
        std::fs::create_dir_all(git.join("objects")).unwrap();
        std::fs::create_dir_all(git.join("refs")).unwrap();
        std::fs::write(git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    }

    #[test]
    fn registration_launchability_matches_launch_across_standings() {
        use loopflow_model::durable::RepositoryId;
        use loopflow_storage::test_fixture::{open, persistent_home, repository};
        use RegistrationStanding::*;

        let _lock = crate::journal::test_env_lock();
        let home = SessionHome::new();
        let Some(root) = persistent_home() else {
            return;
        };
        let store = open(&home.path().join("db")).unwrap();
        let app = root.path().join("app");
        let removed = root.path().join("removed");
        let unlisted = root.path().join("other");
        let temporary = home.path().join("temporary");
        let unreadable = root.path().join("loop");
        let missing = root.path().join("missing");
        for path in [&app, &removed, &unlisted, &temporary] {
            main_checkout(path);
        }
        std::os::unix::fs::symlink(&unreadable, &unreadable).unwrap();
        let register = |path: &Path| repository(&store, path.to_str().unwrap());
        let selected = register(&app);
        let earlier = RepositoryId::new();
        assert!(store
            .locate_repository(app.to_str().unwrap(), &earlier)
            .unwrap());
        let cases = [
            (selected, Current, true),
            (earlier, EarlierId, true),
            (register(&unlisted), NotSelected, true),
            (register(&removed), NotSelected, false),
            (register(&temporary), Temporary, true),
            (register(&unreadable), Current, false),
            (register(&missing), CheckoutMissing, false),
        ];
        assert!(store
            .remove_registration(removed.to_str().unwrap())
            .unwrap());
        let paths = [&app, &removed, &temporary, &unreadable, &missing];
        std::fs::write(
            home.path().join("config.yaml"),
            serde_json::json!({"repositories": {"mode": "manual", "paths": paths}}).to_string(),
        )
        .unwrap();

        let rows = repository_registrations(&store, home.path()).unwrap();
        assert_eq!(rows.len(), cases.len());
        for (id, standing, launchable) in cases {
            let row = rows
                .iter()
                .find(|r| r.repository_id.as_str() == id.as_str())
                .unwrap();
            assert_eq!(
                (row.standing, row.launchable),
                (standing, launchable),
                "{row:?}"
            );
            assert_eq!(
                row.launchable,
                location::require_checkout(&store, &id).is_ok(),
                "{row:?}"
            );
        }
    }

    #[test]
    fn registration_launchability_reports_unreadable_checkout_on_both_launch_paths() {
        use crate::engine::{Error, ErrorCode};
        use loopflow_storage::test_fixture::{open, persistent_home, repository};
        use std::fs;
        use std::os::unix::fs::{symlink, PermissionsExt};

        let _lock = crate::journal::test_env_lock();
        let home = SessionHome::new();
        let Some(root) = persistent_home() else {
            return;
        };
        let store = open(&home.path().join("db")).unwrap();
        let path = root.path().join("app");
        let saved = path.to_str().unwrap();
        let id = repository(&store, saved);
        let check = |error: std::io::Error| {
            let rows = repository_registrations(&store, home.path()).unwrap();
            let row = &rows[0];
            assert_eq!(row.standing, RegistrationStanding::Current);
            assert!(!row.launchable);
            assert_eq!(row.sentence, format!("Checkout unreadable at {saved}."));
            for refusal in [
                location::require_checkout(&store, &id).unwrap_err(),
                location::checkout_of(&store, &id, Some(saved)).unwrap_err(),
            ] {
                let refusal = refusal.downcast::<Error>().unwrap();
                assert_eq!(refusal.code, ErrorCode::NotFound);
                assert_eq!(refusal.data.unwrap()["reason"], "checkout_missing");
                assert_eq!(refusal.machine, Some(error.to_string()));
                assert_eq!(
                    refusal.sentence.unwrap(),
                    format!(
                        "{} Fix the path or run lf repo --relocate {id} from another checkout.",
                        row.sentence
                    )
                );
            }
        };
        symlink(&path, &path).unwrap();
        check(path.canonicalize().unwrap_err());
        fs::remove_file(&path).unwrap();
        main_checkout(&path);
        let permissions = fs::metadata(&path).unwrap().permissions();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
        if let Err(error) = fs::metadata(path.join(".git")) {
            assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
            check(error);
        }
        fs::set_permissions(&path, permissions).unwrap();
        assert!(location::require_checkout(&store, &id).is_ok());
    }

    #[test]
    fn empty_manual_list_reports_moved_and_deleted_temporary_checkouts() {
        use loopflow_model::durable::RepositoryId;
        use loopflow_storage::test_fixture::{open, persistent_home, repository};
        use std::fs;
        use RegistrationStanding::*;

        let _lock = crate::journal::test_env_lock();
        let home = SessionHome::new();
        let Some(fixture) = persistent_home() else {
            return;
        };
        let root = fixture.path().canonicalize().unwrap();
        let store = open(&home.path().join("db")).unwrap();
        let old = root.join("old");
        let new = root.join("new");
        main_checkout(&old);
        let id = RepositoryId::new();
        location::bind_repository(&store, old.to_str().unwrap(), &id).unwrap();
        fs::rename(&old, &new).unwrap();
        let temp = home.path().join("gone");
        repository(&store, temp.to_str().unwrap());
        fs::write(
            home.path().join("config.yaml"),
            serde_json::json!({"repo_root": root, "repositories": {"mode": "manual", "paths": []}})
                .to_string(),
        )
        .unwrap();

        let rows = repository_registrations(&store, home.path()).unwrap();
        let row = |path: &Path| {
            rows.iter()
                .find(|row| Path::new(&row.path) == path)
                .unwrap()
        };
        let moved = row(&old);
        assert_eq!(moved.standing, CheckoutMissing);
        assert!(!moved.launchable);
        assert_eq!(moved.found_at, [new.to_str().unwrap()]);
        assert_eq!(
            moved.sentence,
            format!(
                "Checkout missing at {}. Found at {}.",
                old.display(),
                new.display()
            )
        );
        let refusal = location::require_checkout(&store, &id).unwrap_err();
        assert!(
            refusal.to_string().starts_with(&moved.sentence),
            "{refusal}"
        );

        let gone = row(&temp);
        assert_eq!(gone.standing, Temporary);
        assert!(!gone.launchable);
        assert!(gone.found_at.is_empty());
        assert_eq!(
            gone.sentence,
            format!("Temporary checkout at {} is gone.", temp.display())
        );
    }

    #[test]
    fn forgetting_a_missing_checkout_hides_it_until_explicitly_restored() {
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
        let config = home.path().join("config.yaml");
        std::fs::write(&config, "repositories: {mode: manual, paths: []}").unwrap();
        assert_eq!(read().standing, CheckoutMissing);

        assert!(store.remove_registration(path).unwrap());
        let removed = read();
        assert_eq!(removed.standing, NotSelected);
        assert_eq!(
            removed.sentence,
            format!("Removed from Repositories ({path}).")
        );
        std::fs::remove_file(config).unwrap();
        main_checkout(&missing);
        assert_eq!(read().standing, NotSelected);
        store.relocate_repository(&id, path).unwrap();
        assert_eq!(read().standing, Current);
    }

    #[test]
    fn missing_registrations_observe_only_unregistered_main_checkouts_without_git() {
        use loopflow_model::contract::RegistrationStanding::CheckoutMissing;
        use loopflow_model::durable::RepositoryId;
        use loopflow_storage::test_fixture::{open, persistent_home, repository};
        use std::{fs, os::unix::fs::symlink, sync::Arc};

        let Some(fixture) = persistent_home() else {
            return;
        };
        let home = fixture.path().canonicalize().unwrap();
        let root = home.join("src");
        fs::create_dir(&root).unwrap();
        fs::write(
            home.join("config.yaml"),
            format!("repo_root: {}", root.display()),
        )
        .unwrap();
        let store = open(&home.join("state.db")).unwrap();
        let machine = store.saved_local_machine().unwrap().id;
        let old = root.join("old");
        let id = repository(&store, old.to_str().unwrap());
        let checkout = |name: &str, value: &str| {
            let path = root.join(name);
            main_checkout(&path);
            let dir = location::locator_directory(&path.join(".git"), &machine);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("loopflow-repository"), value).unwrap();
            path
        };
        let registered = checkout("registered", id.as_str());
        let alias = root.join("registered-alias");
        symlink(&registered, &alias).unwrap();
        repository(&store, alias.to_str().unwrap());
        symlink("loop", root.join("loop")).unwrap();
        checkout(".hidden", id.as_str());
        checkout("nested/child", id.as_str());
        checkout("bad", "garbage");
        checkout("large", &format!("{:<140}", id.as_str()));
        checkout("unrelated", RepositoryId::new().as_str());
        let linked = root.join("linked");
        fs::create_dir(&linked).unwrap();
        fs::write(
            linked.join(".git"),
            "gitdir: ../registered/.git/worktrees/linked",
        )
        .unwrap();

        let cache = Arc::new(observe::Cache::default());
        let read = || {
            cache.capture(|| {
                let before = observe::thread_spawns();
                let rows = repository_registrations(&store, &home).unwrap();
                assert_eq!(observe::thread_spawns(), before);
                assert!(rows
                    .iter()
                    .all(|row| row.found_at.is_empty() || !row.launchable));
                let row = rows
                    .into_iter()
                    .find(|row| row.standing == CheckoutMissing)
                    .unwrap();
                assert_eq!(row.repository_id.as_str(), id.as_str());
                row
            })
        };
        let (initial, dependencies) = read();
        assert!(initial.found_at.is_empty());
        let a = checkout("alpha", id.as_str());
        let b = checkout("beta", id.as_str());
        symlink(&a, root.join("alias")).unwrap();
        cache.refresh_all();
        assert!(dependencies.changed());
        let (copies, dependencies) = read();
        assert_eq!(copies.found_at, [a.to_str().unwrap(), b.to_str().unwrap()]);
        assert_eq!(
            copies.sentence,
            format!(
                "Checkout missing at {}. Found at {} and {}.",
                old.display(),
                a.display(),
                b.display()
            )
        );

        let c = root.join("gamma");
        fs::rename(&b, &c).unwrap();
        cache.refresh_all();
        assert!(dependencies.changed());
        let (renamed, dependencies) = read();
        assert_eq!(renamed.found_at, [a.to_str().unwrap(), c.to_str().unwrap()]);
        checkout("gamma", "invalid");
        cache.refresh_all();
        assert!(dependencies.changed());
        assert_eq!(read().0.found_at, [a.to_str().unwrap()]);
        fs::create_dir(&old).unwrap();
        cache.refresh_all();
        assert_eq!(read().0.found_at, [a.to_str().unwrap()]);
        main_checkout(&old);
        let other = root.join("other");
        let saved = other.to_str().unwrap();
        let retained = RepositoryId::new();
        assert!(store.locate_repository(saved, &retained).unwrap());
        let rows = repository_registrations(&store, &home).unwrap();
        assert!(rows.iter().all(|row| row.found_at.is_empty()));

        // Until one ID is selected, both retained IDs report the same missing path.
        assert!(store
            .locate_repository(saved, &RepositoryId::new())
            .unwrap());
        let moved = checkout("moved", retained.as_str());
        let rows = repository_registrations(&store, &home).unwrap();
        let shared: Vec<_> = rows.iter().filter(|row| row.path == saved).collect();
        assert_eq!(shared.len(), 2);
        for row in shared {
            assert_eq!(row.found_at, [moved.to_str().unwrap()]);
        }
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
        main_checkout(&checkout);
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
                "repositories:\n  mode: manual\n  paths: ['{}']\n",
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
            std::fs::write(
                &config,
                format!("repositories: {{mode: {mode}, paths: []}}"),
            )
            .unwrap();
            cache.refresh_all();
            assert_eq!(read().0, Current);
        }
        let (_, dependencies) = read();
        std::fs::remove_dir_all(checkout.join(".git")).unwrap();
        cache.refresh_all();
        assert!(dependencies.changed());
        let (missing, dependencies) = read();
        assert_eq!(missing, CheckoutMissing);
        main_checkout(&checkout);
        cache.refresh_all();
        assert!(dependencies.changed());
        assert_eq!(read().0, Current);
    }

    #[test]
    fn checkout_standing_needs_positive_evidence_to_hide_an_existing_path() {
        use RegistrationStanding::*;
        let Some(home) = loopflow_storage::test_fixture::persistent_home() else {
            return;
        };
        let checkout = home.path().join("test-repo");
        main_checkout(&checkout);
        let alias = home.path().join("alias");
        std::os::unix::fs::symlink(&checkout, &alias).unwrap();
        let path = alias.to_str().unwrap();
        let canonical = checkout.canonicalize().unwrap();
        let standing = |manual, roots: TemporaryRoots| {
            checkout_standing(path, &location::observe_checkout(path), manual, &roots)
        };
        let manual = BTreeSet::from([canonical.clone()]);
        assert_eq!(
            standing(Some(&manual), TemporaryRoots::new(|_| None)).0,
            Current
        );
        let roots = TemporaryRoots::new(|_| Some(canonical));
        assert_eq!(standing(None, roots).0, Temporary);

        // A symlink loop returns an error even when tests run as root.
        std::fs::remove_file(&alias).unwrap();
        std::os::unix::fs::symlink(&alias, &alias).unwrap();
        assert_eq!(
            standing(None, TemporaryRoots::new(|_| Some(home.path().into()))),
            (Current, format!("Checkout unreadable at {path}."))
        );
        assert_eq!(
            standing(Some(&manual), TemporaryRoots::new(|_| None)),
            (NotSelected, format!("Not in the manual list ({path})."))
        );
    }

    #[test]
    fn work_status_distinguishes_holds_failures_and_person_waits() {
        use WorkExecutionStatus::*;
        let stopped = (Stopped, false, Some("Stopped"));
        let failed = (Stopped, true, Some("Failed"));
        let waiting = (Waiting, false, Some("Waiting"));
        let working = (Working, false, Some("Working"));
        let idle = (Idle, false, None);
        for (held, person_wait, run, ci_failed, expected) in [
            (true, true, Some(RunState::Failed), true, stopped),
            (false, true, Some(RunState::Running), true, waiting),
            (false, false, Some(RunState::Running), true, working),
            (false, false, Some(RunState::Waiting), false, working),
            (false, false, Some(RunState::Failed), false, failed),
            (false, false, Some(RunState::Interrupted), false, stopped),
            (false, false, Some(RunState::Interrupted), true, failed),
            (false, false, Some(RunState::Ended), true, failed),
            (false, false, Some(RunState::Ended), false, idle),
            (false, false, None, false, idle),
        ] {
            let (status, failed) = work_status(held, person_wait, run, ci_failed);
            assert_eq!((status, failed, status.word(failed)), expected);
        }
    }

    fn set_aside(store: &SqliteStore, value: MachineState) -> SetAside {
        let reading = MachineReading {
            machine: MachineId::new(),
            label: Some("Local".into()),
            reading: MachineReadingValue::Live { value },
        };
        crate::set_aside::fold(&[reading], |works| store.repository_ancestors(works)).unwrap()
    }

    #[test]
    fn observed_execution_and_machine_state_protect_the_same_repositories() {
        use loopflow_storage::test_fixture::{open, persistent_home, repository};

        let _lock = crate::journal::test_env_lock();
        let home = SessionHome::new();
        let Some(checkout_parent) = persistent_home() else {
            return;
        };
        let missing = checkout_parent.path().join("missing");
        let task = WorkId::new();
        let pid = std::process::id();
        let started = crate::process::os_process::process_started_at(pid)
            .unwrap()
            .unwrap();
        let process = LfProcessId::new();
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
            "{run} UPDATE runs SET run_start='{}',lf_process_id='{process}';
             INSERT INTO run_attempts(run_id,task_id,lf_process_id,graph,compiled,started_at,pid,os_started_at)
             SELECT run_id,task_id,'{process}','feature','{{}}',{started},{pid},{started} FROM runs;",
            serde_json::to_string(&cursor).unwrap()
        );
        let waiting = format!(
            "{run} INSERT INTO run_steps(run_id,started_at,stop_kind,stop_generation,stop_payload)
             SELECT run_id,2,'checkpoint',1,'{stop}' FROM runs;"
        );
        let reserved = format!(
            "{session}
             INSERT INTO processes(id,trace_id,started_at,pid,os_started_at)
             VALUES('{process}','{process}',{started},{pid},{started});
             INSERT INTO processes(id,trace_id,kind,started_at,agent_session_id,attached_lf_process_id)
             VALUES('{agent}','{process}','agent',{started},'s','{process}');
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
            let observed = observed_execution(&store, &task).unwrap();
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
                vec![WorkId::from(&repo)]
            };
            let result = set_aside(&store, value);
            assert_eq!(result, SetAside::Known { repositories }, "{name}");
        }
    }

    #[test]
    fn queued_completion_replaces_run_end_until_reopened() {
        use loopflow_model::contract::QueuedCompletionStatus::{Failed, Waiting};

        let (home, store, task) = loopflow_storage::test_fixture::unowned_task();
        let conn = Connection::open(store.path().unwrap()).unwrap();
        let workspace = WorkspaceId::new();
        conn.execute_batch(&format!(
            "UPDATE tasks SET issue_identifier='LOO-12' WHERE id='{task}';
             INSERT INTO workspaces(id,work_id,repo_id,path,branch,base_commit)
             SELECT '{workspace}',id,repository_id,'/work','topic','abc' FROM tasks WHERE id='{task}';
             INSERT INTO pull_requests(id,workspace_id,task_id,sequence,slug,branch,base_commit,
                  github_number,github_url,publication_requested_at,created_at,updated_at)
             VALUES('pr_00000000000000000000000000000001','{workspace}','{task}',1,'topic','topic','abc',1979,'https://example.com/pull/1979',1,1,1);"
        )).unwrap();
        crate::test_support::task_graph::live_codex_step(&store, &task, home.path());
        let read = || {
            let row = execution(&store, &task).unwrap();
            assert_eq!(
                machine_state(&store).unwrap().works,
                std::slice::from_ref(&row)
            );
            row
        };
        let running = read();
        store.request_task_completion(&task, None).unwrap().unwrap();
        let queued = read();
        assert_eq!(queued.status, WorkExecutionStatus::Working);
        assert_eq!(queued.sentence, running.sentence);
        assert_eq!(queued.completion.as_ref().unwrap().status, Waiting);

        let close_pr = || {
            conn.execute(
                "UPDATE pull_requests SET abandoned_at=3 WHERE github_number=1979",
                [],
            )
            .unwrap()
        };
        close_pr();
        let repairing = read();
        assert_eq!(repairing.completion.unwrap().status, Failed);
        assert_eq!(repairing.status, WorkExecutionStatus::Working);
        assert_eq!(repairing.sentence, running.sentence);
        conn.execute("UPDATE pull_requests SET abandoned_at=NULL", [])
            .unwrap();

        conn.execute_batch(
            "UPDATE run_attempts SET ended_at=2,pid=NULL,os_started_at=NULL,exit_code=0;
             UPDATE runs SET step='end',run_start=NULL,lf_process_id=NULL;",
        )
        .unwrap();
        let ended = read();
        assert_eq!(ended.status, WorkExecutionStatus::Idle);
        assert_eq!(ended.status_word, None);
        assert_eq!(ended.completion, queued.completion);
        assert_eq!(ended.sentence, "LOO-12 will complete when PR #1979 merges");
        assert_eq!(ended.sentence, ended.completion.unwrap().sentence);

        close_pr();
        let closed = read();
        assert_eq!(closed.status, WorkExecutionStatus::Waiting);
        assert_eq!(closed.status_word.as_deref(), Some("Waiting"));
        assert!(!closed.failed);
        assert_eq!(closed.completion.unwrap().status, Failed);
        assert_eq!(
            closed.sentence,
            "PR #1979 was closed without merging; publish again or abandon the Task"
        );

        // The landing watcher may still be reporting a repair when closure arrives.
        conn.execute_batch(&format!(
            "INSERT INTO pr_landings(id,repo,pr_number,worktree,branch,task_id,
                  requested_head_sha,observed_head_sha,state,generation,created_at,updated_at,
                  workspace_id,repair_waiting_on,repair_waiting_since)
             VALUES('landing_00000000000000000000000000000001','/repo',1979,'/work','topic','{task}',
                  'abc','abc','watching',1,1,1,'{workspace}','Graph run example',unixepoch());"
        )).unwrap();
        let repairing = execution(&store, &task).unwrap();
        assert!(repairing.workspaces[0]
            .landing
            .as_ref()
            .unwrap()
            .sentence
            .contains("Graph run example"));
        assert_eq!(repairing.sentence, closed.sentence);
        conn.execute("DELETE FROM pr_landings", []).unwrap();

        store.reopen_task(&task, None).unwrap();
        let reopened = read();
        assert_eq!(reopened.status, WorkExecutionStatus::Idle);
        assert_eq!(reopened.completion, None);
        assert!(reopened.sentence.starts_with("Reached the end of "));
    }

    #[test]
    fn observed_execution_retains_a_request_without_a_workspace_or_run() {
        let (_home, store, task) = loopflow_storage::test_fixture::unowned_task();
        let read = || observed_execution(&store, &task).unwrap();
        assert!(read().is_none());
        let request = store.request_task_completion(&task, None).unwrap().unwrap();
        let ready = read().unwrap();
        assert_eq!(ready.status, WorkExecutionStatus::Idle);
        assert_eq!(ready.completion.unwrap().word, "Ready to complete");
        store
            .set_completion_error(&task, request, Some("blocked"))
            .unwrap();
        let stuck = read().unwrap();
        assert_eq!(stuck.completion.as_ref().unwrap().word, "Completion failed");
        assert!(stuck.sentence.contains("could not complete: blocked"));
        assert_eq!(stuck.status, WorkExecutionStatus::Waiting);
        assert_eq!(stuck.status_word.as_deref(), Some("Waiting"));
        assert!(!stuck.failed);

        assert_eq!(machine_state(&store).unwrap().works, [stuck]);
    }

    #[test]
    fn only_the_live_agent_of_the_running_step_appears_on_work() {
        let (home, store, task) = loopflow_storage::test_fixture::unowned_task();
        let conn = Connection::open(store.path().unwrap()).unwrap();
        let started = crate::test_support::task_graph::live_codex_step(&store, &task, home.path());

        let read = || {
            let row = execution(&store, &task).unwrap();
            assert_eq!(
                machine_state(&store).unwrap().works,
                std::slice::from_ref(&row)
            );
            row
        };
        assert_eq!(
            read().agent,
            Some(WorkAgent {
                session_id: "step".into(),
                harness: "codex".into(),
                model: Some("gpt-6.2-sol".into()),
                label: "Codex · gpt-6.2-sol".into(),
            })
        );
        conn.execute("UPDATE agent_sessions SET model=NULL WHERE id='step'", [])
            .unwrap();
        let default = read().agent.unwrap();
        assert_eq!(default.model, None);
        assert_eq!(default.label, "Codex");

        let set_step_start = |time: Option<i64>| {
            conn.execute(
                "UPDATE agent_sessions SET agent_os_started_at=?1 WHERE id='step'",
                [time],
            )
            .unwrap();
        };
        set_step_start(None);
        let unknown = read();
        assert_eq!(unknown.sessions.len(), 2);
        assert_eq!(unknown.agent, None);

        // The PID has been reused. The primary conversation is still live.
        set_step_start(Some(started - 60));
        let dead = read();
        assert_eq!(dead.status, WorkExecutionStatus::Working);
        assert_eq!(dead.sessions.len(), 1);
        assert_eq!(dead.sessions[0].id.as_str(), "conversation");
        assert_eq!(dead.agent, None);

        // An unended step and a live agent can outlast the Run.
        set_step_start(Some(started));
        conn.execute_batch(
            "UPDATE run_attempts SET ended_at=2,pid=NULL,os_started_at=NULL,exit_code=130;
             UPDATE runs SET run_start=NULL,lf_process_id=NULL;",
        )
        .unwrap();
        let stopped = read();
        assert_eq!(stopped.status, WorkExecutionStatus::Stopped);
        assert_eq!(stopped.sessions.len(), 2);
        assert_eq!(stopped.agent, None);
    }

    #[test]
    fn machine_and_work_read_only_sessions_that_may_still_be_here() {
        let (_home, store, task) = loopflow_storage::test_fixture::unowned_task();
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

        let repository = store.task(&task).unwrap().unwrap().repository_id;
        let checkout = store
            .reserve_workspace(&repository, "/repo".as_ref(), "here", "base", "here", None)
            .unwrap();
        let before_quiet = sessions(&store, Some(&task), 500).unwrap();
        assert_eq!(before_quiet[&Some(task.clone())][1].availability, None);
        let after_quiet = 500 + crate::session::AVAILABILITY_QUIET_SECONDS;
        let quiet = sessions(&store, Some(&task), after_quiet).unwrap();
        assert_eq!(
            quiet[&Some(task.clone())][1].availability,
            Some(SessionAvailability::Available),
        );

        let machine = machine_state(&store).unwrap();
        let [on_machine] = machine.works.as_slice() else {
            panic!("the bound Sessions should bring their Work into Machine state");
        };
        assert_eq!(
            on_machine.sessions,
            execution(&store, &task).unwrap().sessions
        );
        for row in &on_machine.sessions {
            let served = crate::ops::session::session_get(&store, row.id.as_str(), None)
                .unwrap()
                .expect("a Session on Machine state is gettable");
            assert_eq!(row.workspace_id.as_ref(), Some(&checkout.id));
            assert_eq!(row, &served.status);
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
    fn repository_conversation_keeps_its_work_visible_even_when_parked() {
        use loopflow_storage::test_fixture::{open, repository};

        let home = tempfile::tempdir().unwrap();
        let store = open(&home.path().join("loopflow.db")).unwrap();
        let missing = home.path().join("missing");
        let path = missing.to_str().unwrap();
        let work = WorkId::from(repository(&store, path));
        let db = Connection::open(store.path().unwrap()).unwrap();
        db.execute(
            "INSERT INTO agent_sessions(id,title,title_source,created_at,cwd,repo,primary_scope,interactive,input_published)
             VALUES('repo','Repository','human',1,?1,?1,'repository',1,1),
                   ('plain','Plain','human',1,?1,?1,NULL,1,1)",
            [path],
        ).unwrap();
        let check = |state: Option<SessionState>| {
            let _snapshot = store.read_snapshot().unwrap();
            let value = machine_state(&store).unwrap();
            let observed = observed_execution(&store, &work).unwrap();
            assert_eq!(value.works, observed.as_slice());
            assert_eq!(value.unbound_sessions.len(), 1);
            assert_eq!(value.unbound_sessions[0].id.as_str(), "plain");
            let repositories = if let Some(state) = state {
                let row = observed.unwrap();
                assert_eq!(row.work_id, work);
                assert_eq!(row.status, WorkExecutionStatus::Idle);
                assert_eq!(row.sessions.len(), 1);
                assert_eq!(row.sessions[0].id.as_str(), "repo");
                assert_eq!(row.sessions[0].state, state);
                vec![]
            } else {
                assert!(observed.is_none());
                vec![work.clone()]
            };
            let result = set_aside(&store, value);
            assert_eq!(result, SetAside::Known { repositories });
        };
        check(Some(SessionState::Unknown));
        db.execute(
            "UPDATE agent_sessions SET agent_ended_at=2,idle_stopped_at=2 WHERE id='repo'",
            [],
        )
        .unwrap();
        check(Some(SessionState::Closed));
        db.execute(
            "UPDATE agent_sessions SET completed_at=3 WHERE id='repo'",
            [],
        )
        .unwrap();
        check(None);
    }

    #[test]
    fn machine_state_keeps_only_wanted_dormant_sessions() {
        let (_home, store, task) = loopflow_storage::test_fixture::unowned_task();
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
                .find(|entry| entry.work_id == task)
                .expect("work appears in machine state");
            assert_eq!(
                on_machine.sessions,
                execution(&store, &task).unwrap().sessions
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
            execution(&store, &task).unwrap().primary_session_id,
            Some("task-primary".into()),
            "the saved primary is named after its conversation leaves the rows"
        );
        conn.execute(
            "UPDATE agent_sessions SET completed_at=7 WHERE id='task-primary'",
            [],
        )
        .unwrap();
        assert_eq!(execution(&store, &task).unwrap().primary_session_id, None);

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
            let row = execution(&store, &task).unwrap();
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
