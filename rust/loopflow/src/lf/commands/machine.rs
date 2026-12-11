//! Register Machines and manage their connections.

use anyhow::{anyhow, Context};
use serde::{Deserialize, Serialize};
use std::io::{self, IsTerminal, Write};
use std::process::Stdio;

use crate::lf::MachineCommand;
use loopflow_execution::machine::client::{service_is_stopped, Connection};
use loopflow_execution::machine::connection::{
    find_machine, install_command, local_machine, probe, report_version, update_command,
    verify_identity, ConnectionFailure, FailureKind, INSTALL_COMMAND,
};
use loopflow_execution::machine::login;
use loopflow_execution::machine::ssh::remote_path;
use loopflow_execution::ops::plan_hub;
use loopflow_execution::store::Store;
use loopflow_model::contract::{
    CheckpointParty, MachineReading, MachineReadingValue, MachineState, WorkExecutionStatus,
};
use loopflow_model::delivery::PrLandingState;
use loopflow_model::durable::{DefaultScope, Machine, MachineDefault, MachineSetting};

use super::read::Read;

pub fn run(cmd: &MachineCommand, batch: bool, args: &[String], json: bool) -> anyhow::Result<()> {
    // Rentals own their runtimes, so they dispatch before this one opens.
    match cmd {
        MachineCommand::End { label, force } => return super::rental::end(label, *force),
        MachineCommand::Pool { cmd } => return super::rental::run_pool(cmd, json),
        MachineCommand::Ondemand { cmd } => {
            return super::rental::run_ondemand(cmd, batch, args, json)
        }
        MachineCommand::Prune {} => return prune(json),
        // The exchange drives the shared runtime itself.
        MachineCommand::Hub {
            cmd: Some(crate::lf::HubCommand::Sync),
            ..
        } => {
            let repo = std::env::current_dir()?;
            println!("{}", loopflow_execution::ops::task::sync_plan(&repo)?);
            return Ok(());
        }
        MachineCommand::Ready { subscribe, .. } => {
            return execution(Some(vec![WorkExecutionStatus::Ready]), json, *subscribe)
        }
        MachineCommand::State { subscribe, .. } => return execution(None, json, *subscribe),
        // A rental the hub holds signs in with the hub's logins.
        MachineCommand::Login { machines, .. } => {
            if let Some(hub) = super::rental::hub_holding(machines)? {
                return super::rental::on_hub(&hub, args);
            }
        }
        _ => {}
    }
    loopflow_execution::runtime::block_on(run_async(cmd, batch, json))
}

fn execution(
    status: Option<Vec<WorkExecutionStatus>>,
    json: bool,
    subscribe: bool,
) -> anyhow::Result<()> {
    let ready = status.is_some();
    let read = Read::MachinesState { status };
    if subscribe {
        return super::server::print_subscription(
            super::server::connect_or_start()?,
            read,
            loopflow_execution::read_stream::selected(),
            |_| {},
        );
    }
    let answer = match Connection::open() {
        Ok(mut connection) => connection.query(&read)?.result,
        Err(error) if service_is_stopped(&error) => read.clone().read()?,
        Err(error) => return Err(error),
    };
    if json {
        let answer = loopflow_execution::read_stream::selected_answer(&answer)?;
        println!("{}", serde_json::to_string(&answer)?);
    } else {
        for machine in serde_json::from_value::<Vec<MachineReading<MachineState>>>(answer)? {
            match machine.reading {
                MachineReadingValue::Live { value } => {
                    println!("{}", machine.label);
                    print_state(value, ready)?;
                }
                MachineReadingValue::Cached { at, value } => {
                    println!(
                        "{}: as of {}",
                        machine.label,
                        loopflow_execution::output::format_time(at.0)
                    );
                    print_state(value, ready)?;
                }
                MachineReadingValue::Unreachable { reason, .. } => {
                    println!("{}: unreachable ({reason})", machine.label);
                }
                _ => {}
            }
        }
    }
    Ok(())
}

fn print_state(state: MachineState, ready: bool) -> anyhow::Result<()> {
    for limit in state.provider_limits {
        println!("  {}", limit.sentence);
    }
    if let Some(disk) = state.disk {
        println!("  {}", disk.sentence);
    }
    if state.works.is_empty() {
        println!(
            "{}",
            if ready {
                "  Nothing waits for you on this Machine."
            } else {
                "  No Work on this Machine."
            }
        );
    }
    let labels = loopflow_execution::ops::machine_state::work_labels(
        state.works.iter().map(|work| &work.work_id),
    )?;
    for work in state.works {
        let label = &labels[&work.work_id];
        let attended = if work.attended { " (attended)" } else { "" };
        if !ready {
            println!("  {label}{attended}: {}", work.sentence);
            continue;
        }
        for checkpoint in work
            .checkpoints
            .iter()
            .filter(|stop| stop.addressee == CheckpointParty::Person)
        {
            println!(
                "  {label}{attended}: {} is waiting for your answer.",
                checkpoint.question
            );
            for option in &checkpoint.options {
                println!(
                    "    lf answer {}@{} {}",
                    checkpoint.run_id, checkpoint.generation, option.value
                );
            }
        }
        for landing in work
            .workspaces
            .iter()
            .filter_map(|workspace| workspace.landing.as_ref())
        {
            if landing.state == PrLandingState::Blocked {
                println!("  {label}{attended}: {}", landing.sentence);
            }
        }
    }
    Ok(())
}

/// `lf machine prune`: store retention, as the Machine server runs it hourly.
fn prune(json: bool) -> anyhow::Result<()> {
    let database = loopflow_execution::store::database_path_from_env()?;
    if !database.exists() {
        anyhow::bail!("no store at {}", database.display());
    }
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    let report = loopflow_execution::store::retention::prune(&database, now)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!(
            "ended {} runs and agents nobody saw exit · moved {} observations · converted {} turns · forgot {} history rows{}",
            report.ended_owners,
            report.moved_observations,
            report.converted_turns,
            report.forgotten_history,
            if report.vacuumed { " · vacuumed" } else { "" },
        );
    }
    Ok(())
}

/// This Machine, for signing it in: a fresh home gets its store here.
async fn this_machine() -> anyhow::Result<Machine> {
    let config = loopflow_execution::store::storage_config_from_env()?;
    let store = loopflow_execution::store::open_store(&config).await?;
    Ok(store.local_machine().await?)
}

async fn existing_store() -> anyhow::Result<Store> {
    loopflow_execution::store::open_existing_store()
        .await?
        .ok_or_else(|| anyhow!("machine commands need an initialized local store"))
}

/// `lf machine list`: your registered Machines with the defaults naming them,
/// ended rentals included and marked.
pub async fn machines() -> anyhow::Result<Vec<MachineListing>> {
    let store = existing_store().await?;
    let machines = store.machines().await?;
    listings(&store, machines, true).await
}

/// The Machines a command reads: the one labelled, else every registered
/// Machine but rentals already given back, whose routes lead nowhere.
async fn selected(store: &Store, label: Option<&str>) -> anyhow::Result<Vec<Machine>> {
    if let Some(label) = label {
        return Ok(vec![find_machine(store, label).await?]);
    }
    let mut live = Vec::new();
    for machine in store.machines().await? {
        let ended = store
            .sqlite
            .rental_for_machine(&machine.id)?
            .is_some_and(|rental| !rental.state.is_live());
        if !ended {
            live.push(machine);
        }
    }
    Ok(live)
}

async fn listings(
    store: &Store,
    mut machines: Vec<Machine>,
    with_local: bool,
) -> anyhow::Result<Vec<MachineListing>> {
    let defaults = loopflow_execution::store::placement::machine_defaults(&store.sqlite)?;
    let hub = plan_hub::hub(&store.sqlite)?;
    let local = store.local_machine().await?;
    if with_local && (hub.is_local() || defaults.iter().any(|d| d.machine_id == local.id)) {
        machines.push(local);
    }
    let mut listed = Vec::new();
    for machine in machines {
        let mut tasks = Vec::new();
        for (task, since) in store.sqlite.tasks_held_by(&machine.id)? {
            if let Some(saved) = store.sqlite.task(&task)? {
                tasks.push(HeldTask {
                    id: task,
                    identifier: saved.identifier,
                    since,
                });
            }
        }
        listed.push(MachineListing {
            rental_ended: rental_ended(store, &machine.id)?,
            hub: hub.id == machine.id,
            defaults: defaults
                .iter()
                .filter(|d| d.machine_id == machine.id)
                .cloned()
                .collect(),
            tasks,
            machine,
        });
    }
    Ok(listed)
}

async fn run_async(cmd: &MachineCommand, batch: bool, json: bool) -> anyhow::Result<()> {
    match cmd {
        MachineCommand::Forward {
            label,
            task,
            session,
        } => {
            let machine =
                loopflow_execution::machine::connection::find_registered_machine(label).await?;
            let count = loopflow_execution::machine::forward::refresh_files(
                &std::env::current_dir()?,
                &machine,
            )?;
            let files = if count == 1 { "file" } else { "files" };
            println!("Refreshed {count} {files} on {label}.");
            if let Some(id) = task.as_ref().or(session.as_ref()) {
                let mut args = vec!["machine".into(), "credentials".into(), "restart".into()];
                if task.is_some() {
                    args.push("--task".into());
                }
                args.extend(["--".into(), id.clone()]);
                let reply =
                    loopflow_execution::machine::ssh::request(&machine, &args, None).await?;
                println!("Resuming {} on {label}.", String::from_utf8(reply)?.trim());
            }
            return Ok(());
        }
        MachineCommand::Login {
            provider,
            machines,
            chrome_profile,
            api_key,
            refused,
        } => {
            if *refused || !machines.is_empty() {
                login::require_reach(*provider, machines.first().map(String::as_str))?;
            }
            let targets = if *refused {
                let targets = login::refused(*provider).await?;
                if targets.is_empty() {
                    println!("No Machine needs a {} login", provider.display_name());
                }
                targets
            } else {
                named_or_here(machines).await
            };
            return each(targets, "signed in", |machine| async move {
                login::login(
                    &machine,
                    *provider,
                    chrome_profile.as_deref(),
                    *api_key,
                    batch,
                )
                .await
            })
            .await;
        }
        MachineCommand::Logout { provider, machines } => {
            return each(
                named_or_here(machines).await,
                "signed out",
                |machine| async move { login::logout(&machine, *provider).await },
            )
            .await;
        }
        MachineCommand::Logins { machine } => {
            let machine = match machine {
                Some(target) => {
                    loopflow_execution::machine::connection::resolve_target(target, false).await?
                }
                None => this_machine().await?,
            };
            return login::print_logins(&machine, json).await;
        }
        MachineCommand::Credentials { cmd } => {
            return super::machine_credentials::receive(cmd).await
        }
        MachineCommand::Run { run_id } => {
            let run = loopflow_execution::ops::run::status_for_selector(run_id)?;
            if json {
                println!("{}", serde_json::to_string(&run)?);
            } else {
                println!("{}", run.sentence);
                for step in &run.steps {
                    print!(
                        "{:>3}. {} ({:?})",
                        step.execution_ordinal, step.name, step.state
                    );
                    if let Some(session) = &step.session_id {
                        print!(" · Session {session}");
                    }
                    if let Some(code) = step.exit_code {
                        print!(" · exit {code}");
                    }
                    println!();
                    if let Some(error) = &step.error {
                        for line in error.lines() {
                            println!("     {line}");
                        }
                    }
                }
            }
            return Ok(());
        }
        MachineCommand::Runs {
            issue,
            current,
            limit,
            after,
        } => {
            return super::graph_inventory::list_runs(
                &std::env::current_dir()?,
                issue.as_deref(),
                after.as_deref(),
                *limit,
                *current,
                json,
            );
        }
        MachineCommand::Self_ {} => {
            let machine = local_machine().await?;
            if json {
                println!("{}", serde_json::to_string(&machine)?);
            } else {
                println!("{}", machine.id);
            }
            return Ok(());
        }
        _ => {}
    }
    // Changes to the registry start it on a fresh home.
    let store = loopflow_execution::store::open_store(
        &loopflow_execution::store::storage_config_from_env()?,
    )
    .await?;
    match cmd {
        MachineCommand::Public { name } => {
            let name = (name != "off").then_some(name.as_str());
            store.sqlite.set_local_public_name(name)?;
            match name {
                Some(name) => println!("This Machine is public as {name}"),
                None => println!("This Machine is private"),
            }
        }
        MachineCommand::Add {
            target,
            label,
            pool,
            cost_usd,
            expires_at,
            slots,
            forward_agent,
        } => {
            let label = label.clone().unwrap_or_else(|| default_label(target));
            if label.trim().is_empty() {
                return Err(anyhow!("label must be nonempty"));
            }
            let ownership = loopflow_storage::rental::OwnershipUpdate {
                pool: pool.clone(),
                cost_usd: *cost_usd,
                expires_at: expires_at
                    .as_deref()
                    .map(|at| {
                        time::OffsetDateTime::parse(
                            at,
                            &time::format_description::well_known::Rfc3339,
                        )
                        .map_err(|error| anyhow!("--expires-at {at:?}: {error}"))
                    })
                    .transpose()?,
                slots: *slots,
            };
            if let Some(pool) = pool {
                loopflow_execution::store::rentals::require_pool(&store.sqlite, pool)?;
            }
            let probe = match probe(target, false).await {
                Err(error)
                    if error
                        .downcast_ref::<ConnectionFailure>()
                        .is_some_and(|failure| failure.kind == FailureKind::MissingLf)
                        && !batch
                        && !json
                        && io::stdin().is_terminal()
                        && io::stderr().is_terminal() =>
                {
                    if !confirm_install(target)? {
                        return Err(error);
                    }
                    install_remote(target).await?;
                    probe(target, false).await?
                }
                result => result?,
            };
            report_version(target, &probe.version);
            let route = if target == "local" {
                "ssh://local"
            } else {
                target
            };
            let machine = store.add_machine(&probe.id?, route, &label).await?;
            if pool.is_some() || cost_usd.is_some() || expires_at.is_some() || slots.is_some() {
                loopflow_execution::store::rentals::set_machine_ownership(
                    &store.sqlite,
                    &machine.id,
                    &ownership,
                )?;
            }
            if *forward_agent {
                loopflow_execution::config::placement::forward_agent_to(
                    &store.sqlite.home_dir()?,
                    &machine.id,
                )?;
            }
            print_machine(&machine, json)?;
        }
        MachineCommand::Hub { machine, clear, .. } => {
            if let Some(machine) = machine {
                let selected = find_machine(&store, machine).await?;
                plan_hub::set_hub(&store.sqlite, Some(&selected.id))?;
                plan_hub::wake();
            } else if *clear {
                let previous = plan_hub::hub(&store.sqlite).and_then(|hub| {
                    let queues = store.sqlite.saved_hub_queues(&hub.id)?;
                    Ok((hub, queues))
                });
                plan_hub::set_hub(&store.sqlite, None)?;
                plan_hub::wake();
                match previous {
                    Ok((hub, queues)) => {
                        let name = plan_hub::name(&hub);
                        for (tracker, count) in queues {
                            let tracker = tracker.display_name();
                            let edits = if count == 1 {
                                "edit stays"
                            } else {
                                "edits stay"
                            };
                            println!(
                                "{count} tracker {edits} queued on {name} for {tracker} as of the last read."
                            );
                        }
                    }
                    Err(error) => {
                        eprintln!("Could not read the previous hub's tracker queue. {error:#}")
                    }
                }
            }
            let hub = plan_hub::hub(&store.sqlite)?;
            let name = plan_hub::name(&hub);
            if hub.is_local() || machine.is_some() {
                println!("Hub {name}.");
            } else {
                let delivery = store.sqlite.hub_delivery(&hub.id)?;
                let mut line = super::tracker::hub_heading(&name, None, delivery.failing_since);
                if delivery.unsent > 0 {
                    let count = delivery.repositories_with_unsent;
                    let repositories = if count == 1 {
                        "repository"
                    } else {
                        "repositories"
                    };
                    line.push_str(&format!(
                        ", {} unsent in {count} {repositories}",
                        delivery.unsent
                    ));
                }
                println!("{line}.");
            }
        }
        MachineCommand::List { label } => {
            let machines = selected(&store, label.as_deref()).await?;
            let listings = listings(&store, machines, label.is_none()).await?;
            if json {
                println!("{}", serde_json::to_string(&listings)?);
            } else {
                if listings.is_empty() {
                    println!("No Machines.");
                }
                for listing in &listings {
                    print_machine(&listing.machine, false)?;
                    if listing.hub {
                        println!("  hub");
                    }
                    for default in &listing.defaults {
                        let scope = match &default.scope {
                            DefaultScope::Wave(_) => "Wave",
                            DefaultScope::Repository(_) => "repository",
                        };
                        let part = match default.setting {
                            MachineSetting::Tasks => "Tasks",
                            MachineSetting::Session => "Session",
                        };
                        println!("  {scope} {} {part}", default.name);
                    }
                    for task in &listing.tasks {
                        // A move that has not arrived reads as that, as in `lf task status`.
                        let place = loopflow_execution::ops::task_ownership::move_line(
                            &store.sqlite,
                            &task.id,
                        )?
                        .unwrap_or_else(|| {
                            format!(
                                "since {}",
                                loopflow_execution::output::format_time(task.since)
                            )
                        });
                        println!("  {} {place}", task.identifier);
                    }
                }
            }
        }
        MachineCommand::Status { label } => {
            let machines = selected(&store, label.as_deref()).await?;
            if machines.is_empty() && !json {
                println!("No Machines.");
            }
            let mut statuses = Vec::new();
            for machine in machines {
                let status = connection_status(&store, machine).await?;
                if !json {
                    println!(
                        "{}  {}  remote lf {} / local lf {}",
                        status.machine.label.as_deref().unwrap_or(""),
                        status.error.as_deref().unwrap_or("reachable"),
                        status.remote_version.as_deref().unwrap_or("unknown"),
                        status.local_version
                    );
                    if let Some(version) = &status.remote_version {
                        report_version(&status.machine.route, version);
                    }
                }
                statuses.push(status);
            }
            if json {
                println!("{}", serde_json::to_string(&statuses)?);
            }
        }
        MachineCommand::Rename { label, name } => {
            store.rename_machine(label, name).await?;
            println!("Renamed {label} to {name}");
        }
        MachineCommand::Remove { label } => {
            store.remove_machine(label).await?;
            println!("Removed {label}");
        }
        MachineCommand::Forward { .. }
        | MachineCommand::Login { .. }
        | MachineCommand::Logout { .. }
        | MachineCommand::Logins { .. }
        | MachineCommand::Credentials { .. }
        | MachineCommand::Self_ { .. }
        | MachineCommand::Ready { .. }
        | MachineCommand::Run { .. }
        | MachineCommand::Runs { .. }
        | MachineCommand::State { .. }
        | MachineCommand::Doctor { .. } => {
            unreachable!(
                "credential, identity and doctor commands dispatch before opening the store"
            )
        }
        MachineCommand::End { .. }
        | MachineCommand::Prune { .. }
        | MachineCommand::Cleanup { .. }
        | MachineCommand::Pool { .. }
        | MachineCommand::Ondemand { .. } => {
            unreachable!("machine end, pool and ondemand dispatch before the store opens")
        }
    }
    Ok(())
}

/// Each named Machine in turn, or this one; one Machine failing leaves the rest to try.
async fn named_or_here(targets: &[String]) -> Vec<(String, anyhow::Result<Machine>)> {
    if targets.is_empty() {
        return vec![("this Machine".to_string(), this_machine().await)];
    }
    let mut resolved = Vec::new();
    for target in targets {
        let machine = loopflow_execution::machine::connection::resolve_target(target, false).await;
        resolved.push((target.clone(), machine));
    }
    resolved
}

/// Runs `act` on every Machine, then names each that was not `done`. A single
/// Machine's error is the whole error.
async fn each<F, Fut>(
    targets: Vec<(String, anyhow::Result<Machine>)>,
    done: &str,
    act: F,
) -> anyhow::Result<()>
where
    F: Fn(Machine) -> Fut,
    Fut: std::future::Future<Output = anyhow::Result<()>>,
{
    let single = targets.len() == 1;
    let mut failed = Vec::new();
    for (name, machine) in targets {
        let result = match machine {
            Ok(machine) => act(machine).await,
            Err(error) => Err(error),
        };
        if let Err(error) = result {
            if single {
                return Err(error);
            }
            eprintln!("{name}: {error:#}");
            failed.push(name);
        }
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(anyhow!("not {done}: {}", failed.join(", ")))
    }
}

fn print_machine(machine: &Machine, json: bool) -> anyhow::Result<()> {
    if json {
        println!("{}", serde_json::to_string(machine)?);
    } else {
        let label = match (&machine.label, machine.route.as_str()) {
            (Some(label), _) => label.clone(),
            (None, "local") => format!(
                "{} (this Machine)",
                loopflow_execution::store::ownership::local_label()
            ),
            (None, _) => String::new(),
        };
        println!("{label}  {}  {}", machine.route, machine.id);
    }
    Ok(())
}

/// A Machine with your Wave and repository defaults that name it.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct MachineListing {
    #[serde(flatten)]
    machine: Machine,
    defaults: Vec<MachineDefault>,
    /// This Machine's hub (`lf machine hub`).
    hub: bool,
    /// Unfinished Tasks it owns, as this Machine reads their ownership.
    tasks: Vec<HeldTask>,
    /// Set once the rental behind this Machine was given back.
    #[serde(deserialize_with = "Option::deserialize")]
    rental_ended: Option<String>,
}

/// "rental ended <time>" for a Machine whose rental is over.
fn rental_ended(
    store: &Store,
    id: &loopflow_model::durable::MachineId,
) -> anyhow::Result<Option<String>> {
    let rental = store.sqlite.rental_for_machine(id)?;
    Ok(rental
        .filter(|rental| !rental.state.is_live())
        .map(|rental| {
            let when = rental.ended_at.map_or_else(String::new, |at| {
                format!(
                    " {}",
                    loopflow_execution::output::format_time(at.unix_timestamp())
                )
            });
            format!("rental ended{when}")
        }))
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
struct HeldTask {
    id: loopflow_model::durable::TaskId,
    identifier: String,
    /// Unix seconds when the Task's claim reached the Machine.
    since: i64,
}

/// Health of a registered connection, using the CLI's identity check and deadline.
pub(super) async fn status_by_id(
    id: &loopflow_model::durable::MachineId,
) -> anyhow::Result<Vec<MachineStatus>> {
    static PROBES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
    let _permit = PROBES.acquire().await?;
    let store = existing_store().await?;
    let machine = loopflow_execution::store::machines::machine_by_id(&store.sqlite, id)?
        .filter(|machine| machine.label.is_some())
        .ok_or_else(|| anyhow!("Machine {id} is no longer registered"))?;
    Ok(vec![connection_status(&store, machine).await?])
}

async fn connection_status(store: &Store, machine: Machine) -> anyhow::Result<MachineStatus> {
    let (state, remote_version, error) = if let Some(ended) = rental_ended(store, &machine.id)? {
        (ConnectionState::EndedRental, None, Some(ended))
    } else {
        match probe(&machine.route, false).await {
            Ok(probe) => {
                let version = Some(probe.version);
                match probe.id.and_then(|id| verify_identity(&machine.id, id)) {
                    Ok(()) => (ConnectionState::Reachable, version, None),
                    Err(error) => (ConnectionState::Error, version, Some(error.to_string())),
                }
            }
            Err(error) => (ConnectionState::Error, None, Some(error.to_string())),
        }
    };
    Ok(MachineStatus {
        state,
        remote_version,
        error,
        update_command: update_command(&machine.route),
        local_version: crate::build_info::BUILD_VERSION.to_owned(),
        machine,
    })
}

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
enum ConnectionState {
    Reachable,
    Error,
    EndedRental,
}

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub(super) struct MachineStatus {
    state: ConnectionState,
    machine: Machine,
    local_version: String,
    #[serde(deserialize_with = "Option::deserialize")]
    remote_version: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    error: Option<String>,
    update_command: String,
}

fn confirm_install(target: &str) -> anyhow::Result<bool> {
    eprint!("No lf on {target}. Install it with the published installer? [Y/n]: ");
    io::stderr().flush()?;
    let mut answer = String::new();
    if io::stdin().read_line(&mut answer)? == 0 {
        return Ok(false);
    }
    Ok(matches!(
        answer.trim().to_ascii_lowercase().as_str(),
        "" | "y" | "yes"
    ))
}

async fn install_remote(target: &str) -> anyhow::Result<()> {
    // Recheck on the target: another add may have installed it while we asked.
    let command = format!(
        "{}; if ! command -v lf >/dev/null 2>&1; then {INSTALL_COMMAND}; fi",
        remote_path()
    );
    let status = tokio::process::Command::new("ssh")
        .args(loopflow_execution::machine_route::bounded_ssh_args(
            target, false,
        )?)
        .arg(command)
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .status()
        .await
        .context("could not run remote installer")?;
    if !status.success() {
        return Err(anyhow!(
            "remote installer failed on {target:?}; retry with `{}`",
            install_command(target)
        ));
    }
    Ok(())
}

fn default_label(target: &str) -> String {
    let host = target
        .strip_prefix("ssh://")
        .unwrap_or(target)
        .rsplit('@')
        .next()
        .unwrap_or(target);
    if let Some(host) = host.strip_prefix('[') {
        return host.split(']').next().unwrap_or(host).to_string();
    }
    if host.matches(':').count() == 1 {
        return host.split(':').next().unwrap_or(host).to_string();
    }
    host.to_string()
}

fn validate_expected_machine(local: &loopflow_model::durable::MachineId) -> anyhow::Result<()> {
    let Ok(raw) = std::env::var(loopflow_execution::machine::ssh::EXPECTED_MACHINE_ID_ENV) else {
        return Ok(());
    };
    let expected = loopflow_model::durable::MachineId::parse(&raw)
        .map_err(|error| anyhow!("invalid expected Machine id: {error}"))?;
    if expected != *local {
        return Err(anyhow!(
            "refusing Machine-addressed command: expected Machine {expected}, local Machine is {local}"
        ));
    }
    Ok(())
}

pub fn validate_expected_machine_process() -> anyhow::Result<()> {
    if std::env::var_os(loopflow_execution::machine::ssh::EXPECTED_MACHINE_ID_ENV).is_none() {
        return Ok(());
    }
    let store = loopflow_execution::store::read_existing_registry()
        .context("Machine identity unavailable")?
        .ok_or_else(|| anyhow!("Machine identity unavailable: local registry is absent"))?;
    let local = loopflow_execution::store::machines::local_machine(&store.sqlite)?;
    validate_expected_machine(&local.id)
}

#[cfg(test)]
mod tests {
    use super::default_label;

    #[test]
    fn labels_follow_ssh_hosts_without_restricting_destinations() {
        for (target, label) in [
            ("mini", "mini"),
            ("jack@mini", "mini"),
            ("ssh://jack@mini:2222", "mini"),
            ("ssh://jack@[::1]:2222", "::1"),
            ("::1", "::1"),
        ] {
            assert_eq!(default_label(target), label);
        }
    }
}
