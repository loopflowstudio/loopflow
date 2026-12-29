//! How the repository's plan travels and what is still unsent.

use std::path::Path;
use std::time::Duration;

use anyhow::{anyhow, Result};

use loopflow_execution::machine::ssh::{self, EXPECTED_MACHINE_ID_ENV};
use loopflow_execution::machine::wire::TrackerSyncTarget;
use loopflow_execution::ops::tracker;
use loopflow_execution::ops::{plan_hub, tracker::configured_tracker};
use loopflow_execution::provider_auth::Provider;
use loopflow_execution::store::planning_sync::{
    ActionOwnerKind, TrackerActionStatus, TrackerKind, TrackerReading,
};
use loopflow_execution::store::sqlite::tracker_actions::ActionPhase;
use loopflow_execution::store::Store;
use loopflow_model::durable::{Machine, MachineId, RepositoryId};
use loopflow_storage::sqlite::SqliteStore;
use loopflow_storage::StoreError;

pub fn connect(directory: &Path, command: &crate::lf::TrackerCommand, json: bool) -> Result<()> {
    use loopflow_execution::ops::tracker::{connect_team, TeamConnect};
    let crate::lf::TrackerCommand::Connect {
        provider,
        team,
        create,
        key,
    } = command;
    let request = match create {
        Some(name) => TeamConnect::Create {
            name,
            key: key.as_deref().expect("--create requires --key"),
        },
        None => TeamConnect::Existing(team.as_deref()),
    };
    let repo = loopflow_execution::repository::discover(directory)?;
    let result =
        loopflow_execution::runtime::block_on(connect_team(repo.as_path(), *provider, request))?;
    if json {
        println!("{}", serde_json::to_string(&result)?);
    } else {
        match result.tracker {
            TrackerKind::Linear => {
                let key = result
                    .key
                    .as_deref()
                    .expect("Linear connect result carries a team key");
                println!(
                    "Claimed Linear Team {key} ({}) for {}.",
                    result.team_id, result.repository
                );
            }
            TrackerKind::Asana => println!(
                "Found Asana team {} ({}).\nTasks sync to its project {:?}.",
                result.team_name, result.team_id, result.repository
            ),
            other => anyhow::bail!("unsupported tracker: {}", other.display_name()),
        }
        if !result.configured {
            println!(
                "Add to .lf/config.yaml and commit in Git:\n\n{}",
                result.config_yaml
            );
        }
    }
    Ok(())
}

/// `lf repo tracker`: the planning status.
pub fn run(json: bool, subscribe: bool) -> Result<()> {
    let directory = std::env::current_dir()?;
    let repo = status_repository(&directory)?;
    if subscribe {
        return subscribe_status(&repo, loopflow_execution::read_stream::Transport::Stdio)
            .map(drop);
    }
    let store = loopflow_execution::runtime::block_on(open_store())?;
    print_status(&store, &repo.to_string_lossy(), json)
}

/// The repository whose planning `directory` reads. A Work folder without Git
/// still has stored planning status.
pub(crate) fn status_repository(directory: &Path) -> Result<std::path::PathBuf> {
    Ok(
        match loopflow_execution::repo::discover_repo_root(directory)
            .ok()
            .flatten()
        {
            Some(root) => loopflow_execution::git::worktrees::main_repo_root(&root)?,
            None => directory.to_owned(),
        },
    )
}

async fn open_store() -> Result<Store> {
    loopflow_execution::store::open_existing_store()
        .await
        .map_err(|error| anyhow!("Machine registry cannot be opened: {error}"))?
        .ok_or_else(|| {
            anyhow!(
                "Machine registry is missing at {}; initialize or restore it before planning setup",
                loopflow_execution::store::default_db_path().display()
            )
        })
}

fn remote_hub(store: &Store) -> Result<Option<Machine>> {
    let hub = plan_hub::hub(&store.sqlite)?;
    if hub.is_local() {
        return Ok(None);
    }
    anyhow::ensure!(
        std::env::var_os(EXPECTED_MACHINE_ID_ENV).is_none(),
        "this Machine uses {} as its plan hub; address the plan hub directly",
        hub.name()
    );
    Ok(Some(hub))
}

fn repository_id(store: &Store, repo: &Path) -> Result<RepositoryId> {
    store
        .sqlite
        .repository_id(&repo.to_string_lossy())?
        .ok_or_else(|| {
            anyhow!(
                "{} has no repository ID; run `lf repo` there",
                repo.display()
            )
        })
}

/// Synchronize the spoke's edits before the hub drains the Task's tracker queue.
pub fn sync_task(directory: &Path, issue: &str) -> Result<String> {
    sync_at_hub(directory, issue, |root, store| {
        if tracker::local_tracker(&store.sqlite, root).is_none() {
            return Ok(tracker::local_report(Some(store), root, issue)?);
        }
        tracker::request_sync(
            root,
            TrackerSyncTarget::Work {
                selector: issue.to_owned(),
            },
        )?
        .ok_or_else(|| anyhow!("Machine server returned no tracker report"))
    })
}

pub(super) fn sync_task_served(directory: &Path, issue: &str) -> Result<String> {
    sync_at_hub(directory, issue, |root, _| {
        Ok(tracker::sync_work(root, issue)?)
    })
}

fn sync_at_hub(
    directory: &Path,
    issue: &str,
    sync: impl FnOnce(&Path, &Store) -> Result<String>,
) -> Result<String> {
    let store = loopflow_execution::store::read_existing_registry()?;
    let path = status_repository(directory)?;
    let Some(store) = store else {
        return Ok(tracker::local_report(None, &path, issue)?);
    };
    if let Some(hub) = remote_hub(&store)? {
        // The first exchange can replace a temporary identifier with the
        // tracker's number. Address a Task we hold by its shared ID.
        let saved = store.sqlite.work_at(&path.to_string_lossy(), issue)?;
        let selector = saved.as_ref().map_or(issue, |task| task.id.as_str());
        plan_hub::sync(&store.sqlite, &path)?;
        let repo = repository_id(&store, &path)?;
        let args = ["work", "link", "sync", selector].map(str::to_owned);
        let output = loopflow_execution::runtime::block_on(ssh::request_at(
            &hub.id,
            &hub.route,
            &args,
            None,
            Duration::from_secs(90),
            &[(ssh::REPO_ID_ENV, repo.as_str())],
            false,
        ))?;
        if let Err(error) = plan_hub::sync(&store.sqlite, &path) {
            loopflow_execution::journal::request::diagnostic(format_args!(
                "Plan carrier sync is pending. See `lf repo tracker`. {error:#}"
            ));
        }
        return Ok(String::from_utf8(output)?.trim_end_matches('\n').to_owned());
    }
    sync(&path, &store)
}

/// `lf repo tracker --subscribe`: `lf repo tracker --json` now and each time
/// it changes. The local store is opened read-only.
pub(crate) fn subscribe_status(
    repo: &Path,
    transport: loopflow_execution::read_stream::Transport,
) -> Result<Option<loopflow_execution::read_stream::Subscription>> {
    let repo_key = repo.to_string_lossy().into_owned();
    loopflow_execution::read_stream::start(
        loopflow_execution::read_stream::Watch::State,
        (),
        move |store, ()| std::future::ready(status(store.as_deref(), &repo_key)),
        transport,
    )
}

/// Tracker actions and hub delivery status for this repository.
#[derive(Debug, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct TrackerStatus {
    /// `linear` or `asana`; `null` when the plan is in Loopflow's store.
    #[serde(deserialize_with = "Option::deserialize")]
    tracker: Option<String>,
    /// The repository's hub delivery status, or `null` without a Machine registry.
    #[serde(deserialize_with = "Option::deserialize")]
    hub: Option<HubCarrier>,
    /// What the tracker has yet to confirm (open: `queued`, `sent`), in send
    /// order, followed by recent retirements.
    actions: Vec<TrackerActionStatus>,
}

/// The hub's line: `Hub mini, failing since Nov 18 14:02, 2 unsent.`
#[derive(Debug, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct HubCarrier {
    /// The hub's name.
    machine: String,
    /// The hub Machine's identity.
    machine_id: MachineId,
    /// Delivery status as displayed by the CLI and Desktop.
    line: String,
    /// Number of local records awaiting delivery to the hub.
    unsent: usize,
    /// The first pending records, by display name.
    records: Vec<String>,
    /// The current exchange error or tracker sign-in command.
    #[serde(deserialize_with = "Option::deserialize")]
    error: Option<String>,
    /// Unix time when the current series of failures began.
    #[serde(deserialize_with = "Option::deserialize")]
    failing_since: Option<i64>,
    /// Records refused on either Machine during the last completed exchange.
    #[serde(deserialize_with = "Option::deserialize")]
    not_taken: Option<loopflow_storage::sqlite::plan_carriers::NotTaken>,
}

/// How many unsent records a line names.
const NAMED: usize = 20;

/// The name a person reads for an action's owner: a Task's identifier, a
/// Project's name.
fn owner_name(store: &Store, action: &TrackerActionStatus) -> Result<String> {
    let id = &action.owner_id;
    Ok(match action.owner_kind {
        ActionOwnerKind::Task => store
            .sqlite
            .task(&loopflow_model::durable::TaskId::from_raw(id))?
            .map_or_else(|| id.clone(), |task| task.identifier),
        ActionOwnerKind::Project => store
            .sqlite
            .work_by_id(&loopflow_model::id::WorkId::parse(id)?)?
            .map_or_else(
                || id.clone(),
                |work| work.short_name.unwrap_or(work.identifier),
            ),
        _ => id.clone(),
    })
}

/// What `lf --cwd <directory> repo tracker --json` prints.
pub(crate) fn read_status(directory: &Path) -> Result<TrackerStatus> {
    let repo = status_repository(directory)?;
    let store = loopflow_execution::runtime::block_on(open_store())?;
    status(Some(&store), &repo.to_string_lossy())
}

fn status(store: Option<&Store>, repo: &str) -> Result<TrackerStatus> {
    let Some(store) = store else {
        return Ok(TrackerStatus {
            tracker: configured_tracker(Path::new(repo))?
                .map(|tracker| tracker.as_str().to_owned()),
            hub: None,
            actions: Vec::new(),
        });
    };
    let hub = plan_hub::hub(&store.sqlite)?;
    let mut carrier = read_hub_status(store, repo, &hub)?;
    let reading = if hub.is_local() {
        if plan_hub::carries_tracker(&store.sqlite, repo)? {
            local_tracker_reading(&store.sqlite, repo)?
        } else {
            empty_tracker_reading()
        }
    } else {
        saved_tracker_reading(&store.sqlite, repo, &mut carrier)?
    };
    let TrackerReading {
        tracker,
        mut actions,
        needs_sign_in,
    } = reading;
    let now = loopflow_storage::rows::now_unix();
    actions.retain(|action| action.visible_at(now));
    actions.sort_by_key(|action| action.phase == ActionPhase::Retired);
    let missing_sign_in = tracker.filter(|_| needs_sign_in);
    if let Some(tracker) = missing_sign_in {
        let provider = tracker.display_name();
        let reason = format!("No {provider} credential found.");
        for action in &mut actions {
            if action
                .error
                .as_ref()
                .is_some_and(|error| error.starts_with(&reason))
            {
                action.error = None;
            }
        }
        let command = format!("doppler run -- lf machine auth login {}", tracker.as_str());
        let sign_in = if hub.is_local() {
            format!("Run `{command}`.")
        } else {
            format!("On {}, run `{command}`.", carrier.machine)
        };
        add_hub_detail(&mut carrier, sign_in);
    }
    carrier
        .line
        .insert_str(0, &hub_line(&carrier, missing_sign_in));
    Ok(TrackerStatus {
        tracker: tracker.map(|tracker| tracker.as_str().to_owned()),
        hub: Some(carrier),
        actions,
    })
}

pub(crate) fn local_tracker_reading(store: &SqliteStore, repo: &str) -> Result<TrackerReading> {
    let Some(tracker) = configured_tracker(Path::new(repo))? else {
        return Ok(empty_tracker_reading());
    };
    let provider: Provider = tracker.as_str().parse()?;
    Ok(TrackerReading {
        tracker: Some(tracker),
        actions: store.repository_tracker_actions(repo)?,
        needs_sign_in: store.provider_auth_snapshot(provider)?.is_none(),
    })
}

fn empty_tracker_reading() -> TrackerReading {
    TrackerReading {
        tracker: None,
        actions: Vec::new(),
        needs_sign_in: false,
    }
}

fn saved_tracker_reading(
    store: &SqliteStore,
    repo: &str,
    carrier: &mut HubCarrier,
) -> Result<TrackerReading> {
    let expected = configured_tracker(Path::new(repo))?;
    let saved = store.hub_tracker_reading(repo, &carrier.machine_id)?;
    let refresh_error = saved.as_ref().and_then(|saved| saved.error.as_deref());
    if let Some(error) = refresh_error {
        add_hub_detail(
            carrier,
            format!("Could not read the hub's tracker queue. {error}"),
        );
    }
    let failing = refresh_error.is_some() || carrier.failing_since.is_some();
    let (reading, at) = saved.and_then(|saved| saved.saved).unzip();
    let reading = reading.unwrap_or_else(empty_tracker_reading);
    if expected.is_some() || reading.tracker.is_some() {
        if let Some(at) = at {
            let now = loopflow_execution::observe::now().unix_timestamp();
            let minutes = now.saturating_sub(at).max(0) / 60;
            if minutes > 0 {
                carrier
                    .line
                    .push_str(&format!(" Tracker queue read {minutes} min ago."));
            } else if failing {
                carrier
                    .line
                    .push_str(" Tracker queue read less than a minute ago.");
            }
        } else {
            carrier
                .line
                .push_str(" Waiting for the hub's tracker queue.");
        }
    }
    if let Some(expected) = expected.filter(|kind| at.is_some() && Some(*kind) != reading.tracker) {
        let configured = reading
            .tracker
            .map_or("no tracker", TrackerKind::display_name);
        carrier.line.push_str(&format!(
            " This checkout uses {}, and {} reports {configured}. On {}, run `git pull` in the repository checkout to update its tracker settings.",
            expected.display_name(),
            carrier.machine,
            carrier.machine,
        ));
    }
    Ok(reading)
}

fn add_hub_detail(carrier: &mut HubCarrier, detail: String) {
    match &mut carrier.error {
        Some(error) => {
            // Transport errors end without a full stop; keep two sentences apart.
            if !error.ends_with(['.', '!', '?']) {
                error.push('.');
            }
            error.push(' ');
            error.push_str(&detail);
        }
        None => carrier.error = Some(detail),
    }
}

pub(crate) fn hub_status(store: &Store, repo: &str) -> Result<HubCarrier> {
    let hub = plan_hub::hub(&store.sqlite)?;
    let mut status = read_hub_status(store, repo, &hub)?;
    status.line = hub_line(&status, None);
    Ok(status)
}

fn read_hub_status(store: &Store, repo: &str, hub: &Machine) -> Result<HubCarrier> {
    let mut status = HubCarrier {
        machine: plan_hub::name(hub),
        machine_id: hub.id.clone(),
        line: String::new(),
        unsent: 0,
        records: Vec::new(),
        error: None,
        failing_since: None,
        not_taken: None,
    };
    let unsent = if hub.is_local() {
        store.sqlite.require_plan_epoch().map(|()| None)
    } else {
        store
            .sqlite
            .plan_unsent(repo, hub.id.as_str(), NAMED)
            .map(Some)
    };
    let unsent = match unsent {
        Ok(unsent) => unsent,
        Err(error @ StoreError::PlanEpochMismatch { .. }) => {
            status.error = Some(error.to_string());
            return Ok(status);
        }
        Err(error) => return Err(error.into()),
    };
    if let Some(unsent) = unsent {
        let peer = status.machine_id.as_str();
        if let Some(held) = store
            .sqlite
            .plan_carrier(repo)?
            .filter(|held| held.peer == peer)
        {
            status.error = held.failing_since.and(held.error);
            status.failing_since = held.failing_since;
            status.not_taken = held.not_taken;
        }
        status.unsent = unsent.count;
        status.records = unsent
            .first
            .iter()
            .map(|(table, id)| record_name(store, table, id))
            .collect::<Result<_>>()?;
    }
    Ok(status)
}

fn print_status(store: &Store, repo: &str, json: bool) -> Result<()> {
    let status = status(Some(store), repo)?;
    if json {
        println!(
            "{}",
            serde_json::to_string(&loopflow_execution::read_stream::selected_answer(&status)?)?
        );
        return Ok(());
    }
    if let Some(tracker) = status.tracker {
        let actions = status.actions;
        let open = actions
            .iter()
            .filter(|action| action.phase != ActionPhase::Retired)
            .count();
        let retired = actions.len() - open;
        if actions.is_empty() {
            println!("Tracker: {tracker}. Nothing open.");
        } else {
            if retired == 0 {
                println!("Tracker: {tracker}. {open} open.");
            } else {
                println!("Tracker: {tracker}. {open} open · {retired} recently retired.");
            }
            print_actions(store, &actions)?;
        }
    }
    if let Some(hub) = &status.hub {
        print_hub(hub);
    }
    Ok(())
}

fn hub_line(hub: &HubCarrier, missing_sign_in: Option<TrackerKind>) -> String {
    let mut line = hub_heading(&hub.machine, missing_sign_in, hub.failing_since);
    if hub.unsent > 0 {
        line.push_str(&format!(", {} unsent", hub.unsent));
    }
    if let Some(not_taken) = &hub.not_taken {
        line.push_str(&format!(", {} not taken", not_taken.count));
    }
    line.push('.');
    line
}

pub(super) fn hub_heading(
    machine: &str,
    missing_sign_in: Option<TrackerKind>,
    failing_since: Option<i64>,
) -> String {
    let mut line = format!("Hub {machine}");
    if let Some(tracker) = missing_sign_in {
        line.push_str(&format!(" needs a sign-in for {}", tracker.display_name()));
    }
    if let Some(since) = failing_since {
        line.push_str(&format!(
            ", failing since {}",
            loopflow_execution::output::format_time(since)
        ));
    }
    line
}

fn print_hub(hub: &HubCarrier) {
    println!("{}", hub.line);
    for record in &hub.records {
        println!("  {record}");
    }
    if hub.unsent > hub.records.len() {
        println!("  and {} more", hub.unsent - hub.records.len());
    }
    if let Some(error) = &hub.error {
        println!("  {error}");
    }
    if let Some(not_taken) = &hub.not_taken {
        println!("  {}", not_taken.reason);
    }
}

/// A Task's identifier, `wave <name>`, `project <name>` or `comment <id>`.
fn record_name(store: &Store, table: &str, id: &str) -> Result<String> {
    Ok(match table {
        "tasks" => store
            .sqlite
            .task(&loopflow_model::durable::TaskId::from_raw(id))?
            .map_or_else(|| id.to_owned(), |task| task.identifier),
        "waves" => format!(
            "wave {}",
            store
                .sqlite
                .get_wave(&loopflow_model::id::WaveId::parse(id)?)?
                .map_or_else(|| id.to_owned(), |wave| wave.name().to_owned())
        ),
        "projects" => format!(
            "project {}",
            store
                .sqlite
                .project(&loopflow_model::durable::ProjectId::from_raw(id))?
                .map_or_else(|| id.to_owned(), |project| project.name)
        ),
        "work_memories" => format!("memory {id}"),
        _ => format!("comment {}", short_id(id)),
    })
}

/// One line per action under its owner's name.
fn print_actions(store: &Store, actions: &[TrackerActionStatus]) -> Result<()> {
    let owners = actions
        .iter()
        .map(|action| owner_name(store, action))
        .collect::<Result<Vec<_>>>()?;
    let width = owners.iter().map(String::len).max().unwrap_or(0);
    for (owner, action) in owners.iter().zip(actions) {
        println!("  {owner:width$}  {}", action.line());
    }
    Ok(())
}

fn short_id(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use loopflow_execution::store::{machines::add_machine, opening::open_ephemeral};
    use loopflow_model::plan::PLAN_PROTOCOL_VERSION;

    #[test]
    fn tracker_status_reports_a_local_epoch_mismatch_without_a_saved_exchange_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db");
        let store = Store {
            sqlite: open_ephemeral(&path).unwrap(),
        };
        let repo = dir.path().to_str().unwrap();
        loopflow_storage::test_fixture::repository(&store.sqlite, repo);
        let hub = add_machine(&store.sqlite, &MachineId::new(), "hub.test", "mini").unwrap();
        plan_hub::set_hub(&store.sqlite, Some(&hub.id)).unwrap();
        let held = store.sqlite.plan_carrier(repo).unwrap().unwrap();
        assert!(held.error.is_none());
        rusqlite::Connection::open(path)
            .unwrap()
            .execute(
                "UPDATE plan_epoch SET protocol_version=?1",
                [PLAN_PROTOCOL_VERSION + 1],
            )
            .unwrap();

        let carrier = status(Some(&store), repo).unwrap().hub.unwrap();
        assert_eq!(carrier.line, "Hub mini.");
        assert_eq!(carrier.error.unwrap(), format!(
            "this store's plan is at protocol v{}; this lf speaks v{PLAN_PROTOCOL_VERSION}; upgrade this Machine",
            PLAN_PROTOCOL_VERSION + 1,
        ));
        assert_eq!(store.sqlite.plan_carrier(repo).unwrap().unwrap(), held);
    }
}
