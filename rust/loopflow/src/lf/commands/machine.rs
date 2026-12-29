//! Register Machines and manage their connections.

use anyhow::{anyhow, bail, Context};
use serde::{Deserialize, Serialize};
use std::io::{self, IsTerminal, Write};
use std::process::Command;

use crate::lf::{MachineAuthCommand, MachineCommand, OndemandCommand};
use loopflow_execution::machine::client::{service_is_stopped, Connection};
use loopflow_execution::machine::connection::{
    find_machine, local_machine, pinned_install_command, probe, probe_machine, report_version,
    update_command, verify_identity, ConnectionFailure, FailureKind,
};
use loopflow_execution::machine::login;
use loopflow_execution::machine_route::bounded_ssh_args;
use loopflow_execution::ops::plan_hub;
use loopflow_execution::store::{machines::display_label, Store};
use loopflow_model::contract::{
    CheckpointParty, FleetState, MachineReadingValue, MachineState, WorkExecutionStatus,
};
use loopflow_model::delivery::PrLandingState;
use loopflow_model::durable::{DefaultScope, Machine, MachineDefault, MachineSetting};
use loopflow_storage::sqlite::runs::CheckpointScope;
use loopflow_storage::sqlite::SqliteStore;

use super::read::Read;

pub fn run(cmd: &MachineCommand, batch: bool, args: &[String], json: bool) -> anyhow::Result<()> {
    // Rentals own their runtimes, so they dispatch before this one opens.
    match cmd {
        MachineCommand::Update { label } => return update(label),
        MachineCommand::Pool { cmd } => return super::rental::run_pool(cmd, json),
        MachineCommand::Ondemand {
            cmd: OndemandCommand::End { label, force },
        } => return super::rental::end(label, *force),
        MachineCommand::Ondemand { cmd } => {
            return super::rental::run_ondemand(cmd, batch, args, json)
        }
        MachineCommand::Doctor { prune: true, .. } => return disk(json, true),
        // The exchange drives the shared runtime itself.
        MachineCommand::Hub {
            cmd: Some(crate::lf::HubCommand::Sync),
            ..
        } => {
            let repo = std::env::current_dir()?;
            println!("{}", loopflow_execution::ops::task::sync_plan(&repo)?);
            return Ok(());
        }
        MachineCommand::State { subscribe } => return execution(None, json, *subscribe),
        MachineCommand::Holdings {} => {
            let path = loopflow_execution::store::database_path_from_env()?;
            let sqlite = loopflow_execution::store::opening::open_read_only_validated(&path)?;
            let holdings = loopflow_execution::rental::holdings::local_holdings(&sqlite)?;
            println!("{}", serde_json::to_string(&holdings)?);
            return Ok(());
        }
        // A rental the hub holds signs in with the hub's logins.
        MachineCommand::Auth {
            cmd: MachineAuthCommand::Login { machines, .. },
        } => {
            if let Some(hub) = super::rental::hub_holding(machines)? {
                return super::rental::on_hub(&hub, args);
            }
        }
        _ => {}
    }
    loopflow_execution::runtime::block_on(run_async(cmd, batch, json))
}

/// `lf ready`: checkpoints and blocked landings waiting on a person.
pub fn ready(subscribe: bool, json: bool) -> anyhow::Result<()> {
    execution(Some(vec![WorkExecutionStatus::Waiting]), json, subscribe)
}

pub(super) fn fleet(status: Option<Vec<WorkExecutionStatus>>) -> anyhow::Result<FleetState> {
    let read = Read::MachinesState { status };
    let answer = match Connection::open() {
        Ok(mut connection) => connection.query(&read)?.result,
        Err(error) if service_is_stopped(&error) => read.read()?,
        Err(error) => return Err(error),
    };
    Ok(serde_json::from_value(answer)?)
}

fn execution(
    status: Option<Vec<WorkExecutionStatus>>,
    json: bool,
    subscribe: bool,
) -> anyhow::Result<()> {
    let ready = status.is_some();
    if subscribe {
        return super::server::print_subscription(
            super::server::connect_or_start()?,
            Read::MachinesState { status },
            loopflow_execution::read_stream::selected(),
            |_| {},
        );
    }
    let answer = fleet(status)?;
    if json {
        let answer = loopflow_execution::read_stream::selected_answer(&answer)?;
        println!("{}", serde_json::to_string(&answer)?);
    } else {
        let store = loopflow_execution::store::read_existing_registry()?;
        let local = store
            .as_ref()
            .map(|store| loopflow_execution::store::machines::local_machine(&store.sqlite))
            .transpose()?
            .map(|machine| machine.id);
        for machine in answer.machines {
            let here = store
                .as_ref()
                .filter(|_| local.as_ref() == Some(&machine.machine))
                .map(|store| &store.sqlite);
            let name = if here.is_some() {
                machine.trimmed_label().unwrap_or("this Machine")
            } else {
                machine.display_name()
            };
            match &machine.reading {
                MachineReadingValue::Live { value } => {
                    println!("{name}");
                    print_state(value, ready, here)?;
                }
                MachineReadingValue::Cached { at, value } => {
                    println!(
                        "{name}: as of {}",
                        loopflow_execution::output::format_time(at.0)
                    );
                    print_state(value, ready, here)?;
                }
                MachineReadingValue::Unreachable { reason, .. } => {
                    println!("{name}: unreachable ({reason})");
                }
                _ => {}
            }
        }
    }
    Ok(())
}

fn print_state(
    state: &MachineState,
    ready: bool,
    here: Option<&SqliteStore>,
) -> anyhow::Result<()> {
    for limit in &state.provider_limits {
        println!("  {}", limit.sentence);
    }
    if let Some(disk) = &state.disk {
        println!("  {}", disk.sentence);
    }
    let mut printed_landing = false;
    if !ready {
        for workspace in &state.unbound_workspaces {
            if let Some(landing) = workspace
                .landing
                .as_ref()
                .filter(|l| !l.state.is_terminal())
            {
                println!("  {}: {}", workspace.path, landing.sentence);
                printed_landing = true;
            }
        }
    }
    if state.works.is_empty() && !printed_landing {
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
    for work in &state.works {
        let label = &labels[&work.work_id];
        let attended = if work.attended { " (attended)" } else { "" };
        if !ready {
            println!("  {label}{attended}: {}", super::work::execution_line(work));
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
            let label = shell_word(label);
            println!("    inspect: lf work show {label}");
            let generation = checkpoint.generation;
            let stop = if let Some(store) = here {
                let target = store
                    .checkpoint_step(CheckpointScope::Work(&work.work_id), generation)?
                    .reply_target(&checkpoint.run_step_id, &label);
                format!("{target} --generation {generation}")
            } else {
                // A Run id routes to another Machine without a saved label here.
                format!("{}@{generation}", checkpoint.run_id)
            };
            for option in &checkpoint.options {
                let decision = if option.value == "continue" {
                    String::new()
                } else {
                    format!(" --decision {}", option.value)
                };
                println!("    lf run {stop}{decision}");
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

/// A Work label as one shell argument.
fn shell_word(label: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_./:".contains(c);
    if !label.is_empty() && label.chars().all(plain) {
        label.to_string()
    } else {
        format!("'{}'", label.replace('\'', r"'\''"))
    }
}

pub fn disk(json: bool, apply: bool) -> anyhow::Result<()> {
    use loopflow_execution::disk::{machine_disk, size, Outcome, Verdict};
    let report = machine_disk(apply)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        let total = if apply {
            format!("removed about {}", size(report.reclaimable_allocated_bytes))
        } else {
            format!(
                "--prune reclaims about {}",
                size(report.reclaimable_allocated_bytes)
            )
        };
        match report.volume_free_bytes {
            Some(free) => println!("Home · {} free · {total}", size(free)),
            None => println!("Home · {total}"),
        }
        for entry in &report.home {
            let reclaim = entry
                .reclaimable_bytes
                .filter(|n| *n > 0)
                .map(|n| {
                    format!(
                        " · {} {}",
                        size(n),
                        if apply { "removed" } else { "reclaimable" }
                    )
                })
                .unwrap_or_default();
            println!(
                "  {:>14}  {}{}",
                size(entry.allocated_bytes),
                entry.name,
                reclaim
            );
        }
        if let Some(days) = report.history_policy.retention_days {
            println!(
                "History · {}",
                if days == 0 {
                    "keep forever".into()
                } else {
                    format!("{days} days")
                }
            );
        }
        if let Some(rows) = report.expired_history_rows {
            println!("  {rows} expired rows");
        }
        if let Some(c) = &report.expired_captures {
            println!(
                "  {} expired captures · {}",
                c.count,
                size(c.allocated_bytes)
            );
        }
        if let Some(store) = &report.store {
            println!(
                "  ended {} owners · moved {} observations · converted {} turns · forgot {} rows",
                store.ended_owners,
                store.moved_observations,
                store.converted_turns,
                store.forgotten_history
            );
        }
        for tree in &report.worktrees {
            let (action, reason) = match &tree.verdict {
                Verdict::Keep(reason) => ("keep", reason.to_string()),
                Verdict::Prune(reason) => (
                    match tree.outcome {
                        Some(Outcome::Removed) => "removed",
                        Some(_) => "failed",
                        None => "prune",
                    },
                    reason.to_string(),
                ),
                _ => continue,
            };
            println!(
                "{action}  {} · {} · {} build output · {reason}",
                tree.path.display(),
                size(tree.allocated_bytes),
                size(tree.build_allocated_bytes)
            );
        }
        for build in &report.builds {
            println!(
                "{}  {} · {}",
                build.status,
                build.path.display(),
                build.reason
            );
        }
        for warning in &report.warnings {
            eprintln!("{warning}");
        }
        for failure in &report.failures {
            eprintln!("{failure}");
        }
    }
    if apply && !report.failures.is_empty() {
        anyhow::bail!("Machine cleanup incomplete")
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
    Ok(listings(&store, machines, true).await?.0)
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
) -> anyhow::Result<(Vec<MachineListing>, Vec<MachineDefault>)> {
    let mut defaults = loopflow_execution::store::placement::machine_defaults(&store.sqlite)?;
    let hub = plan_hub::hub(&store.sqlite)?;
    let local = store.local_machine().await?;
    if with_local {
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
                .extract_if(.., |d| d.machine_id == machine.id)
                .collect(),
            tasks,
            machine,
        });
    }
    Ok((listed, defaults))
}

async fn run_async(cmd: &MachineCommand, batch: bool, json: bool) -> anyhow::Result<()> {
    match cmd {
        MachineCommand::Auth { cmd } => return auth(cmd, batch, json).await,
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
                    if let Some(loopflow_model::contract::Stop::Checkpoint(checkpoint)) = &step.stop
                    {
                        print!(" · {} · generation {}", step.id, checkpoint.generation);
                        if let Some(answer) = &checkpoint.answer {
                            print!(" · answered {}", answer.answered_value);
                        }
                    }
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
        MachineCommand::Id {} => {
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
        MachineCommand::Add {
            target,
            label,
            pool,
            cost_usd,
            expires_at,
            slots,
            forward_agent,
        } => {
            let renaming = pool.is_none()
                && cost_usd.is_none()
                && expires_at.is_none()
                && slots.is_none()
                && !forward_agent;
            if let Some(name) = label.as_deref().filter(|_| renaming) {
                let saved = store.machines().await?;
                if saved.iter().any(|m| m.label.as_deref() == Some(target)) {
                    store.rename_machine(target, name).await?;
                    println!("Renamed {target} to {name}");
                    return Ok(());
                }
            }
            let named = label.is_some();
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
                    eprintln!(
                        "Installing lf {} on {target}…",
                        crate::build_info::BUILD_VERSION
                    );
                    let ssh = install_ssh(target)?;
                    let name = label.clone();
                    tokio::task::spawn_blocking(move || super::install::install_bare(ssh, &name))
                        .await?
                        .with_context(|| format!("could not install lf on {target}"))?;
                    probe(target, false).await?
                }
                result => result?,
            };
            let route = if target == "local" {
                "ssh://local"
            } else {
                target
            };
            let id = probe.id?;
            // Adding a Machine again without a name keeps the one it has.
            let saved = store.machines().await?;
            let label = match saved.into_iter().find(|m| m.id == id).and_then(|m| m.label) {
                Some(saved) if !named => saved,
                _ => label,
            };
            let machine = store.add_machine(&id, route, &label).await?;
            report_version(&machine.name(), &probe.version);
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
        MachineCommand::List {
            label,
            check: false,
        } => {
            let machines = selected(&store, label.as_deref()).await?;
            let (listings, unmatched) = listings(&store, machines, label.is_none()).await?;
            if json {
                println!("{}", serde_json::to_string(&listings)?);
            } else {
                for listing in &listings {
                    print_machine(&listing.machine, false)?;
                    if listing.hub {
                        println!("  hub");
                    }
                    for default in &listing.defaults {
                        println!("  {}", default_description(default));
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
                if label.is_none() && !unmatched.is_empty() {
                    let registered =
                        loopflow_execution::store::ownership::machine_names(&store.sqlite)?;
                    let mut missing = unmatched
                        .iter()
                        .filter(|d| !registered.contains_key(&d.machine_id))
                        .peekable();
                    if missing.peek().is_some() {
                        println!("Unregistered defaults");
                        for default in missing {
                            println!("  {}  {}", default_description(default), default.machine_id);
                        }
                    }
                }
            }
        }
        MachineCommand::List { label, check: true } => {
            let mut machines = selected(&store, label.as_deref()).await?;
            if label.is_none() {
                machines.push(store.local_machine().await?);
            }
            let mut statuses = Vec::new();
            for machine in machines {
                // This Machine answers for itself; there is nothing to connect to.
                let status = if machine.route == "local" {
                    local_status(machine)
                } else {
                    connection_status(&store, machine).await?
                };
                if !json {
                    println!("{status}");
                    if let (ConnectionState::Reachable, Some(version)) =
                        (&status.state, &status.remote_version)
                    {
                        report_version(&status.machine.name(), version);
                    }
                }
                statuses.push(status);
            }
            if json {
                println!("{}", serde_json::to_string(&statuses)?);
            }
        }
        MachineCommand::Remove { label } => {
            store.remove_machine(label).await?;
            println!("Removed {label}");
        }
        MachineCommand::Auth { .. }
        | MachineCommand::Credentials { .. }
        | MachineCommand::Id { .. }
        | MachineCommand::Run { .. }
        | MachineCommand::Runs { .. }
        | MachineCommand::State { .. }
        | MachineCommand::Doctor { .. } => {
            unreachable!(
                "credential, identity and doctor commands dispatch before opening the store"
            )
        }
        MachineCommand::Cleanup { .. }
        | MachineCommand::Resync { .. }
        | MachineCommand::Holdings { .. }
        | MachineCommand::Pool { .. }
        | MachineCommand::Ondemand { .. }
        | MachineCommand::Update { .. } => {
            unreachable!(
                "machine cleanup, holdings, pool, ondemand and update dispatch before the store opens"
            )
        }
    }
    Ok(())
}

/// `lf machine auth`: provider sign-in and forwarded files.
async fn auth(cmd: &MachineAuthCommand, batch: bool, json: bool) -> anyhow::Result<()> {
    match cmd {
        MachineAuthCommand::Forward {
            label,
            work,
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
            if let Some(id) = work.as_ref().or(session.as_ref()) {
                let mut args = vec!["machine".into(), "credentials".into(), "restart".into()];
                if work.is_some() {
                    args.push("--task".into());
                }
                args.extend(["--".into(), id.clone()]);
                let reply =
                    loopflow_execution::machine::ssh::request(&machine, &args, None).await?;
                println!("Resuming {} on {label}.", String::from_utf8(reply)?.trim());
            }
            Ok(())
        }
        MachineAuthCommand::Login {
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
            each(targets, "signed in", |machine| async move {
                login::login(
                    &machine,
                    *provider,
                    chrome_profile.as_deref(),
                    *api_key,
                    batch,
                )
                .await
            })
            .await
        }
        MachineAuthCommand::Logout { provider, machines } => {
            each(
                named_or_here(machines).await,
                "signed out",
                |machine| async move { login::logout(&machine, *provider).await },
            )
            .await
        }
        MachineAuthCommand::List { machine } => {
            let machine = match machine {
                Some(target) => {
                    loopflow_execution::machine::connection::resolve_target(target, false).await?
                }
                None => this_machine().await?,
            };
            login::print_logins(&machine, json).await
        }
    }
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

fn default_description(default: &MachineDefault) -> String {
    let scope = match default.scope {
        DefaultScope::Wave(_) => "Wave",
        DefaultScope::Repository(_) => "repository",
    };
    let part = match default.setting {
        MachineSetting::Tasks => "Tasks",
        MachineSetting::Session => "Session",
    };
    format!("{scope} {} {part}", default.name)
}

fn print_machine(machine: &Machine, json: bool) -> anyhow::Result<()> {
    if json {
        println!("{}", serde_json::to_string(machine)?);
    } else {
        println!("{}", machine_line(machine));
    }
    Ok(())
}

fn machine_line(machine: &Machine) -> String {
    let here = if machine.is_local() {
        " (this machine)"
    } else {
        ""
    };
    match display_label(machine) {
        Some(label) => format!("{label}{here}  {}  {}", machine.route, machine.id),
        None if machine.route.is_empty() => machine.id.to_string(),
        None => format!("{}{here}  {}", machine.route, machine.id),
    }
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

async fn connection_status(store: &Store, machine: Machine) -> anyhow::Result<MachineStatus> {
    let rental = store.sqlite.rental_for_machine(&machine.id)?;
    let (state, remote_version, error) = if let Some(ended) = rental_ended(store, &machine.id)? {
        (ConnectionState::EndedRental, None, Some(ended))
    } else {
        match probe_machine(&machine, false, rental.is_some()).await {
            Ok(probe) => {
                let version = Some(probe.version);
                match probe.id.and_then(|id| verify_identity(&machine.id, &id)) {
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
        update_command: update_command(&machine.name()),
        local_version: crate::build_info::BUILD_VERSION.to_owned(),
        machine,
    })
}

fn update(label: &str) -> anyhow::Result<()> {
    use super::install::RemoteTarget;

    let local_only = || anyhow!("run `lf install` to update this Machine");
    if label == "local" {
        return Err(local_only());
    }
    let (machine, private) = loopflow_execution::runtime::block_on(async {
        let store = loopflow_execution::store::read_existing_registry()?.with_context(|| {
            format!("machine {label:?} is not added; run `lf machine add {label}` first")
        })?;
        let local = store.sqlite.saved_local_machine()?.id;
        if local.as_str() == label {
            return Err(local_only());
        }
        let machine = find_machine(&store, label).await?;
        if machine.is_local() || machine.id == local {
            return Err(local_only());
        }
        let rental = store.sqlite.rental_for_machine(&machine.id)?;
        if rental
            .as_ref()
            .is_some_and(|rental| !rental.state.is_live())
        {
            bail!("{}: rental ended", machine.name());
        }
        Ok((machine, rental.is_some()))
    })?;
    let name = machine.name();
    let ssh = install_ssh(&machine.route)?;
    let (target, version) = RemoteTarget::probe_update(ssh(), &machine.id, private)
        .with_context(|| format!("inspect {name} before updating it"))?;
    let local = crate::build_info::BUILD_VERSION;
    let pin = pinned_install_command(&version);
    if version == local && pin.is_some() {
        println!("{name}: already running lf {local}");
        return Ok(());
    }
    println!("{name}: {version} → {local}");
    target.install(ssh(), private).with_context(|| match pin {
        Some(command) => format!(
            "could not update {name}; to install its build on this Machine, run `{command}`"
        ),
        None => format!("could not update {name}; to update this Machine, run `lf install`"),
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

impl std::fmt::Display for MachineStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = display_label(&self.machine).unwrap_or_else(|| self.machine.id.to_string());
        write!(
            f,
            "{name}  {}  remote lf {} / local lf {}",
            self.error.as_deref().unwrap_or("reachable"),
            self.remote_version.as_deref().unwrap_or("unknown"),
            self.local_version
        )
    }
}

fn local_status(machine: Machine) -> MachineStatus {
    let version = crate::build_info::BUILD_VERSION.to_owned();
    MachineStatus {
        state: ConnectionState::Reachable,
        remote_version: Some(version.clone()),
        error: None,
        update_command: update_command(&machine.route),
        local_version: version,
        machine,
    }
}

fn confirm_install(target: &str) -> anyhow::Result<bool> {
    eprint!(
        "No lf on {target}. Install lf {}? [Y/n]: ",
        crate::build_info::BUILD_VERSION
    );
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

fn install_ssh(target: &str) -> anyhow::Result<impl Fn() -> Command + 'static> {
    let args = bounded_ssh_args(target, false)?;
    Ok(move || {
        let mut command = Command::new("ssh");
        command.args(&args);
        command
    })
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
    use super::{default_label, local_status, machine_line, Machine};
    use loopflow_model::durable::MachineId;
    use time::OffsetDateTime;

    #[test]
    fn listings_show_the_route_and_checks_use_the_id_for_unnamed_peers() {
        let id = MachineId::new();
        let host = loopflow_execution::store::ownership::local_label();
        for (label, route, listing, check) in [
            (
                Some(" Mini "),
                "ssh-mini",
                "Mini  ssh-mini".to_owned(),
                "Mini",
            ),
            (None, "ssh-mini", "ssh-mini".to_owned(), id.as_str()),
            (Some("   "), "ssh-mini", "ssh-mini".to_owned(), id.as_str()),
            (
                None,
                "local",
                format!("{host} (this machine)  local"),
                host.as_str(),
            ),
            (
                Some("   "),
                "local",
                format!("{host} (this machine)  local"),
                host.as_str(),
            ),
        ] {
            let machine = Machine {
                id: id.clone(),
                route: route.into(),
                label: label.map(str::to_owned),
                created_at: OffsetDateTime::UNIX_EPOCH,
                observed_at: OffsetDateTime::UNIX_EPOCH,
            };
            assert_eq!(machine_line(&machine), format!("{listing}  {id}"));
            let status = local_status(machine);
            assert!(status
                .to_string()
                .starts_with(&format!("{check}  reachable  ")));
        }
    }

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
