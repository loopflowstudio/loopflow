//! How the repository's plan travels and what is still unsent.

use std::path::Path;

use anyhow::{anyhow, Result};

use crate::lf::RepoTrackerCommand;
use loopflow_execution::ops::plan_hub;
use loopflow_execution::store::planning_sync::{
    ActionOwnerKind, LostAnswer, TrackerActionStatus, TrackerKind,
};
use loopflow_execution::store::sqlite::tracker_actions::ActionPhase;
use loopflow_execution::store::Store;
use loopflow_model::durable::MachineId;

/// `lf repo tracker [answer]`; bare, the planning status.
pub fn run(cmd: Option<&RepoTrackerCommand>, json: bool, subscribe: bool) -> Result<()> {
    let directory = std::env::current_dir()?;
    if let Some(RepoTrackerCommand::Answer {
        id,
        keep_theirs,
        json,
        ..
    }) = cmd
    {
        return answer(&directory, id, *keep_theirs, *json);
    }
    let repo = status_repository(&directory)?;
    if cmd.is_none() && subscribe {
        return subscribe_status(&repo, loopflow_execution::read_stream::Transport::Stdio)
            .map(drop);
    }
    loopflow_execution::runtime::block_on(run_async(&repo, cmd, json))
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

async fn run_async(repo: &Path, cmd: Option<&RepoTrackerCommand>, status_json: bool) -> Result<()> {
    let store = open_store().await?;
    let repo_key = repo.to_string_lossy();
    match cmd {
        None => print_status(&store, &repo_key, status_json).await?,
        Some(RepoTrackerCommand::Answer { .. }) => {
            unreachable!("answering runs before the status read")
        }
    }
    Ok(())
}

/// `lf repo tracker answer <id> --keep-theirs | --use-mine`.
fn answer(directory: &Path, id: &str, keep_theirs: bool, json: bool) -> Result<()> {
    let answer = if keep_theirs {
        LostAnswer::KeepTheirs
    } else {
        LostAnswer::UseMine
    };
    let line = loopflow_execution::ops::planning_sync::answer_lost(directory, id, answer)?;
    if json {
        println!("{}", serde_json::to_string(&line)?);
    } else if answer == LostAnswer::KeepTheirs {
        println!("Kept {}'s {}.", line.tracker.display_name(), line.change);
    } else {
        println!("Saved your {} again.", line.change);
    }
    Ok(())
}

/// `lf repo tracker --subscribe`: `lf repo tracker --json` now and each time
/// it changes. It reads the store only; the store is opened read-only.
pub(crate) fn subscribe_status(
    repo: &Path,
    transport: loopflow_execution::read_stream::Transport,
) -> Result<Option<loopflow_execution::read_stream::Subscription>> {
    let repo_key = repo.to_string_lossy().into_owned();
    loopflow_execution::read_stream::start(
        loopflow_execution::read_stream::Watch::State,
        (),
        move |store, ()| {
            let repo_key = repo_key.clone();
            async move { status(store.as_deref(), &repo_key) }
        },
        transport,
    )
}

/// Tracker actions and hub delivery status for this repository.
#[derive(Debug, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct TrackerStatus {
    /// `linear` or `asana`; `null` when the plan is in Loopflow's store.
    tracker: Option<String>,
    /// The repository's hub delivery status, or `null` without a Machine registry.
    hub: Option<HubCarrier>,
    /// What the tracker has yet to confirm (open: `queued`, `sent`), in send
    /// order, and each value it kept over a local one (lost: `conflicted`)
    /// until it is answered.
    actions: Vec<TrackerActionStatus>,
}

/// The hub's line: `Hub mini, failing since Nov 18 14:02, 2 unsent.`
#[derive(Debug, serde::Serialize, schemars::JsonSchema)]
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
    /// The current exchange error.
    error: Option<String>,
    /// Unix time when the current series of failures began.
    failing_since: Option<i64>,
    /// Records refused on either Machine during the last completed exchange.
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
            .project(&loopflow_model::durable::ProjectId::from_raw(id))?
            .map_or_else(|| id.clone(), |project| project.name),
        _ => id.clone(),
    })
}

fn remote_transport(repo: &str) -> Result<Option<TrackerKind>> {
    let config =
        loopflow_execution::config::load_config(Some(Path::new(repo)))?.unwrap_or_default();
    Ok(config
        .planning_transport()
        .map(|tracker| TrackerKind::parse(&tracker.name().to_ascii_lowercase()))
        .transpose()?)
}

/// What `lf --cwd <directory> repo tracker --json` prints.
pub(crate) fn read_status(directory: &Path) -> Result<TrackerStatus> {
    let repo = status_repository(directory)?;
    loopflow_execution::runtime::block_on(async {
        let store = open_store().await?;
        status(Some(&store), &repo.to_string_lossy())
    })
}

fn status(store: Option<&Store>, repo: &str) -> Result<TrackerStatus> {
    let tracker = remote_transport(repo)?;
    let Some(store) = store else {
        return Ok(TrackerStatus {
            tracker: tracker.map(|tracker| tracker.as_str().to_owned()),
            hub: None,
            actions: Vec::new(),
        });
    };
    Ok(TrackerStatus {
        tracker: tracker.map(|tracker| tracker.as_str().to_owned()),
        hub: Some(hub_status(store, repo)?),
        actions: if tracker.is_some() {
            store.sqlite.repository_tracker_actions(repo)?
        } else {
            Vec::new()
        },
    })
}

pub(crate) fn hub_status(store: &Store, repo: &str) -> Result<HubCarrier> {
    let hub = plan_hub::hub(&store.sqlite)?;
    let local = hub.is_local();
    let mut status = HubCarrier {
        machine: plan_hub::name(&hub),
        machine_id: hub.id,
        line: String::new(),
        unsent: 0,
        records: Vec::new(),
        error: None,
        failing_since: None,
        not_taken: None,
    };
    if !local {
        let scope = plan_hub::scope(repo);
        let peer = status.machine_id.as_str();
        if let Some(held) = store
            .sqlite
            .plan_carrier(repo)?
            .filter(|held| held.peer == peer && held.scope == scope)
        {
            status.error = held.failing_since.and(held.error);
            status.failing_since = held.failing_since;
            status.not_taken = held.not_taken;
        }
        let unsent = store.sqlite.plan_unsent(repo, peer, scope, NAMED)?;
        status.unsent = unsent.count;
        status.records = unsent
            .first
            .iter()
            .map(|(table, id)| record_name(store, table, id))
            .collect::<Result<_>>()?;
    }
    status.line = hub_line(&status);
    Ok(status)
}

async fn print_status(store: &Store, repo: &str, json: bool) -> Result<()> {
    let status = status(Some(store), repo)?;
    if json {
        println!(
            "{}",
            serde_json::to_string(&loopflow_execution::read_stream::selected_answer(&status)?)?
        );
        return Ok(());
    }
    if let Some(tracker) = status.tracker {
        let mut actions = status.actions;
        let open = actions
            .iter()
            .filter(|action| action.phase != ActionPhase::Conflicted)
            .count();
        let lost = actions.len() - open;
        if actions.is_empty() {
            println!("Tracker: {tracker}. Nothing open.");
        } else {
            println!("Tracker: {tracker}. {open} open · {lost} lost.");
            // Open lines in send order, then lost ones.
            actions.sort_by_key(|action| action.phase == ActionPhase::Conflicted);
            print_actions(store, &actions)?;
        }
    }
    if let Some(hub) = &status.hub {
        print_hub(hub);
    }
    Ok(())
}

fn hub_line(hub: &HubCarrier) -> String {
    let mut line = format!("Hub {}", hub.machine);
    if let Some(since) = hub.failing_since {
        line.push_str(&format!(
            ", failing since {}",
            loopflow_execution::output::format_time(since)
        ));
    }
    if hub.unsent > 0 {
        line.push_str(&format!(", {} unsent", hub.unsent));
    }
    if let Some(not_taken) = &hub.not_taken {
        line.push_str(&format!(", {} not taken", not_taken.count));
    }
    line.push('.');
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

/// One line per action under its owner's name, and how to answer a lost one.
fn print_actions(store: &Store, actions: &[TrackerActionStatus]) -> Result<()> {
    let owners = actions
        .iter()
        .map(|action| owner_name(store, action))
        .collect::<Result<Vec<_>>>()?;
    let width = owners.iter().map(String::len).max().unwrap_or(0);
    for (owner, action) in owners.iter().zip(actions) {
        let id = match action.phase {
            ActionPhase::Conflicted => short_id(&action.id),
            _ => "",
        };
        println!("  {owner:width$}  {id:8}  {}", action.line());
    }
    if actions
        .iter()
        .any(|action| action.phase == ActionPhase::Conflicted)
    {
        println!("Answer a lost line: lf repo tracker answer <id> --keep-theirs, or --use-mine.");
    }
    Ok(())
}

/// The prefix `lf repo tracker answer` accepts for a line.
fn short_id(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}
