//! `lf pool`, `lf ondemand` and `lf machine end`: owned machines, rented
//! machines, and giving rented ones back.
//!
//! Provider calls block. A rental requested from a spoke runs in the hub's
//! server, and the Machine that rented it keeps its record and route.

use std::io::Seek;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

use anyhow::{anyhow, Context};
use serde::Serialize;
use time::OffsetDateTime;

use super::task_row::{TaskDetail, TaskReading};
use super::work_route::TaskPeer;
use crate::lf::{OndemandCommand, PoolCommand};
use loopflow_execution::command::CommandIo;
use loopflow_execution::engine::{Error, ErrorCode};
use loopflow_execution::installation::{ArtifactIdentity, ArtifactRole};
use loopflow_execution::machine::client::Connection;
use loopflow_execution::machine::ssh::{build_preamble, run_ssh_io, EXPECTED_MACHINE_ID_ENV};
use loopflow_execution::machine::wire::{
    RentalLaunch, RentalPlaced, RentalRented, RentalRoute, ServerOperation,
};
use loopflow_execution::machine::{forward, login};
use loopflow_execution::machine_records::CopyCounts;
use loopflow_execution::machine_route::{self, public_key_fields, RentalEndpoint};
use loopflow_execution::ops::{plan_hub, task_ownership};
use loopflow_execution::provider_auth::Provider as LoginProvider;
use loopflow_execution::rental::recovery::{
    delete_sandbox, end as end_rental, give_back, held_ids, now, open_store, refresh_all,
};
use loopflow_execution::rental::sandbox::Sandboxes;
use loopflow_execution::store::Store;
use loopflow_model::durable::{
    CapacityDefault, Machine, MachineId, OwnershipKind, RepositoryId, TaskOwnershipEntry,
};
use loopflow_storage::rental::{
    self, Hardware, OnDemand, OwnershipUpdate, Pool, PoolMachine, PoolRefusal, Provider, Rental,
    RentalState, Usd,
};
use loopflow_storage::sqlite::SqliteStore;
use loopflow_storage::work::task::Task;

/// An image-built sandbox answers SSH within seconds; RunPod and AWS
/// install the tools on stock Ubuntu first, which takes minutes.
const SSH_WAIT: Duration = Duration::from_secs(20 * 60);

/// Local wall-clock time, as people read deadlines.
fn clock(at: OffsetDateTime) -> String {
    chrono::DateTime::from_timestamp(at.unix_timestamp(), 0)
        .map(|at| at.with_timezone(&chrono::Local).format("%H:%M").to_string())
        .unwrap_or_else(|| at.to_string())
}

// ---------------------------------------------------------------------------
// lf pool
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
struct PoolListing {
    #[serde(flatten)]
    pool: Pool,
    machines: Vec<PoolMachine>,
    /// The Waves and repositories whose new Tasks it takes.
    defaults: Vec<CapacityDefault>,
}

/// The scopes whose new Tasks go to this pool or on-demand.
fn defaults_for(sqlite: &SqliteStore, capacity: &str) -> anyhow::Result<Vec<CapacityDefault>> {
    let mut defaults = loopflow_execution::store::placement::capacity_defaults(sqlite)?;
    defaults.retain(|default| default.capacity == capacity);
    Ok(defaults)
}

fn print_defaults(defaults: &[CapacityDefault]) {
    for default in defaults {
        let scope = match default.scope {
            loopflow_model::durable::DefaultScope::Wave(_) => "Wave",
            loopflow_model::durable::DefaultScope::Repository(_) => "repository",
        };
        println!("  takes new Tasks of {scope} {}", default.name);
    }
}

pub fn run_pool(cmd: &PoolCommand) -> anyhow::Result<()> {
    let store = open_store()?;
    let sqlite = &store.sqlite;
    match cmd {
        PoolCommand::Add { name } => {
            loopflow_execution::store::rentals::add_pool(sqlite, name)?;
            println!("Added pool {name}; `lf machine add <dest> --pool {name}` adds a machine");
        }
        PoolCommand::List { json } => {
            let listings = loopflow_execution::store::rentals::pools(sqlite)?
                .into_iter()
                .map(|pool| {
                    let machines =
                        loopflow_execution::store::machines::pool_machines(sqlite, &pool.name)?;
                    let defaults = defaults_for(sqlite, &pool.name)?;
                    Ok(PoolListing {
                        pool,
                        machines,
                        defaults,
                    })
                })
                .collect::<anyhow::Result<Vec<_>>>()?;
            if *json {
                println!("{}", serde_json::to_string(&listings)?);
                return Ok(());
            }
            let now = now();
            for listing in &listings {
                let off = if listing.pool.off { " (off)" } else { "" };
                println!("{}{off}", listing.pool.name);
                print_defaults(&listing.defaults);
                for machine in &listing.machines {
                    let expiry = match machine.ownership.expires_at {
                        Some(at) if at <= now => "expired".to_string(),
                        Some(at) => format!("expires {}", at.date()),
                        None => "never expires".to_string(),
                    };
                    let held = if machine.tasks.is_empty() {
                        "free".to_string()
                    } else {
                        let tasks = machine.tasks.iter().map(ToString::to_string);
                        format!("holds {}", tasks.collect::<Vec<_>>().join(" "))
                    };
                    let capacity = if machine.ownership.slots > 1 {
                        format!(
                            "{}/{} slots · ",
                            machine.tasks.len(),
                            machine.ownership.slots
                        )
                    } else {
                        String::new()
                    };
                    println!(
                        "  {} · {} · {expiry} · {capacity}{held}",
                        machine.label(),
                        machine.ownership.cost_usd
                    );
                }
            }
        }
        PoolCommand::Slots { machine, slots } => {
            let machine = loopflow_execution::runtime::block_on(
                loopflow_execution::machine::connection::find_machine(&store, machine),
            )?;
            loopflow_execution::store::rentals::set_machine_ownership(
                sqlite,
                &machine.id,
                &OwnershipUpdate {
                    slots: Some(*slots),
                    ..Default::default()
                },
            )?;
            println!("{} holds up to {slots} unfinished Tasks", machine.name());
        }
        PoolCommand::Off { name } => {
            loopflow_execution::store::rentals::set_pool_off(sqlite, name, true)?;
            println!("Pool {name} takes no new work; what it holds stays");
        }
        PoolCommand::On { name } => {
            loopflow_execution::store::rentals::set_pool_off(sqlite, name, false)?;
            println!("Pool {name} takes new work");
        }
        PoolCommand::Remove { name } => {
            loopflow_execution::store::rentals::remove_pool(sqlite, name)?;
            println!("Removed pool {name}; its machines stay added");
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// lf ondemand
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
struct OndemandListing {
    #[serde(flatten)]
    ondemand: OnDemand,
    rentals: Vec<RentalListing>,
    /// The Waves and repositories whose new Tasks it rents for.
    defaults: Vec<CapacityDefault>,
}

#[derive(Debug, Serialize)]
struct RentalListing {
    #[serde(flatten)]
    rental: Rental,
    machine: Option<String>,
    tasks: Vec<loopflow_model::durable::TaskId>,
    /// What has been copied from it, once anything has.
    copied: Option<CopyCounts>,
}

pub fn run_ondemand(cmd: &OndemandCommand, batch: bool, args: &[String]) -> anyhow::Result<()> {
    let store = open_store()?;
    let sqlite = &store.sqlite;
    // An SSH-addressed command manages templates on that Machine, even if it
    // has selected a hub of its own. Paid rent requests use the server below.
    let hub = if std::env::var_os(EXPECTED_MACHINE_ID_ENV).is_some() {
        loopflow_execution::store::machines::local_machine(sqlite)?
    } else {
        plan_hub::hub(sqlite)?
    };
    if !hub.is_local() && !matches!(cmd, OndemandCommand::Rent { .. }) {
        return on_hub(&hub, args);
    }
    match cmd {
        OndemandCommand::Add {
            name,
            provider,
            vcpus,
            memory_gb,
            disk_gb,
            gpu,
            spot,
            reserved,
            hours,
            max,
            max_usd_per_hour,
            logins,
        } => {
            for provider in logins {
                login::require_reach(*provider, Some("a rental"))?;
            }
            let ondemand = OnDemand {
                name: name.clone(),
                provider: *provider,
                hardware: Hardware {
                    vcpus: *vcpus,
                    memory_gb: *memory_gb,
                    disk_gb: *disk_gb,
                    gpu: gpu.clone(),
                    spot: *spot,
                    modal_sizing: reserved.then_some(rental::ModalSizing::Reserved),
                },
                max_machines: *max,
                max_usd_per_hour: *max_usd_per_hour,
                hours: hours.min(rental::MAX_HOURS),
                logins: logins.clone(),
            };
            let price = ondemand.usd_per_hour().map_err(|reason| anyhow!(reason))?;
            loopflow_execution::store::rentals::add_ondemand(sqlite, &ondemand)?;
            let hardware = ondemand.rental_hardware();
            println!(
                "Added on-demand {name}: {} on {} at {}; at most {max} at once, {}h each",
                hardware,
                where_rented(*provider),
                hardware.format_hourly_rate(price),
                ondemand.hours
            );
            if *spot {
                eprintln!(
                    "{provider} may end a spot machine before its deadline; \
                     work not pushed from it is lost"
                );
            }
            if price > *max_usd_per_hour {
                eprintln!(
                    "{price}/h is above its {max_usd_per_hour}/h limit, so it rents nothing yet"
                );
            }
        }
        OndemandCommand::List { json } => {
            // A listing, even one a client polls, never ends a paid machine.
            let unreached = refresh_all(sqlite);
            let listings = loopflow_execution::store::rentals::ondemands(sqlite)?
                .into_iter()
                .map(|ondemand| {
                    let rentals = sqlite
                        .rentals(Some(&ondemand.name))?
                        .into_iter()
                        .map(|rental| listing(sqlite, rental))
                        .collect::<anyhow::Result<Vec<_>>>()?;
                    let defaults = defaults_for(sqlite, &ondemand.name)?;
                    Ok(OndemandListing {
                        ondemand,
                        rentals,
                        defaults,
                    })
                })
                .collect::<anyhow::Result<Vec<_>>>()?;
            if *json {
                println!("{}", serde_json::to_string(&listings)?);
                return Ok(());
            }
            for reason in unreached {
                eprintln!("{reason}; showing recorded states");
            }
            for listing in &listings {
                print_ondemand(listing);
            }
        }
        OndemandCommand::Max { name, max } => {
            loopflow_execution::store::rentals::set_ondemand_max(sqlite, name, *max)?;
            println!("{name} rents at most {max} at once; current machines stay");
        }
        OndemandCommand::Rent {
            name,
            hours,
            max_usd,
            json,
        } => {
            anyhow::ensure!(
                hours.is_none_or(f64::is_finite),
                "rental hours must be finite"
            );
            let RentalRented { label, rental } = if hub.is_local() {
                rent_here(sqlite, name, *hours, *max_usd)?
            } else {
                hub_rental(
                    &hub,
                    &format!("rent from {name}"),
                    ServerOperation::RentalRent {
                        hub: hub.id.clone(),
                        name: name.clone(),
                        hours: *hours,
                        max_usd: *max_usd,
                    },
                )?
            };
            if *json {
                println!("{}", serde_json::to_string(&rental)?);
            } else {
                println!(
                    "Rented {label}: {} at {}, at most {} until {}",
                    rental.hardware,
                    rental.hardware.format_hourly_rate(rental.usd_per_hour),
                    rental.cap_usd,
                    clock(rental.deadline)
                );
                if !batch {
                    println!(
                        "Next: `lf machine login <provider> {label}` for each login it needs; \
                         launches carry `forward`; \
                         `lf machine end {label}` gives it back"
                    );
                }
            }
        }
        OndemandCommand::Remove { name } => {
            loopflow_execution::store::rentals::remove_ondemand(sqlite, name)?;
            println!("Removed on-demand {name}; its rentals' history stays");
        }
    }
    Ok(())
}

/// The provider, and its region where lf rents in one: `aws (eu-west-1, priced as us-east-1)`.
fn where_rented(provider: Provider) -> String {
    match provider.region() {
        Some(region) => format!("{provider} ({region})"),
        None => provider.to_string(),
    }
}

fn require_ondemand(sqlite: &SqliteStore, name: &str) -> anyhow::Result<OnDemand> {
    loopflow_execution::store::rentals::ondemand(sqlite, name)?.ok_or_else(|| {
        anyhow!("no on-demand {name}; `lf ondemand add {name} --provider daytona …` names one")
    })
}

fn listing(sqlite: &SqliteStore, rental: Rental) -> anyhow::Result<RentalListing> {
    let (machine, tasks, copied) = match &rental.machine_id {
        Some(id) => (
            loopflow_execution::store::machines::machine_by_id(sqlite, id)?
                .and_then(|machine| machine.label),
            held_ids(sqlite, id)?,
            Some(sqlite.copy_counts(id)?).filter(|counts| counts.sessions > 0),
        ),
        None => (None, Vec::new(), None),
    };
    Ok(RentalListing {
        rental,
        machine,
        tasks,
        copied,
    })
}

fn print_ondemand(listing: &OndemandListing) {
    let ondemand = &listing.ondemand;
    let hardware = ondemand.rental_hardware();
    let shape = format!("{hardware} on {}", ondemand.provider);
    let live = listing
        .rentals
        .iter()
        .filter(|r| r.rental.state.is_live())
        .count();
    let price = ondemand.usd_per_hour().map_or_else(
        |reason| format!("unpriced ({reason})"),
        |usd| hardware.format_hourly_rate(usd),
    );
    let logins = match ondemand.logins.as_slice() {
        [] => String::new(),
        logins => format!(
            " · signs in {}",
            logins
                .iter()
                .map(|provider| provider.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    };
    println!(
        "{} · {shape} · {live}/{} · {price} ≤ {}/h · {}h{logins}",
        ondemand.name, ondemand.max_machines, ondemand.max_usd_per_hour, ondemand.hours
    );
    print_defaults(&listing.defaults);
    for entry in &listing.rentals {
        let rental = &entry.rental;
        let name = entry.machine.as_deref().unwrap_or(rental.id.as_str());
        let when = match rental.ended_at {
            Some(at) => format!("{} {}", rental.state, clock(at)),
            None => format!("{} until {}", rental.state, clock(rental.deadline)),
        };
        let cost = rental.cost;
        let tasks = entry
            .tasks
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(" ");
        let how = if rental.by_hand { " · by hand" } else { "" };
        let copied = entry
            .copied
            .map_or_else(String::new, |counts| format!(" · {counts} copied"));
        println!(
            "  {name} · {when} · {} · {} · {cost}{how}{}{copied}",
            rental.hardware,
            rental.hardware.format_hourly_rate(rental.usd_per_hour),
            if tasks.is_empty() {
                String::new()
            } else {
                format!(" · {tasks}")
            }
        );
    }
}

// ---------------------------------------------------------------------------
// Renting
// ---------------------------------------------------------------------------

/// Admit, create once, then install lf and add the sandbox as a Machine.
fn rent(
    sqlite: &SqliteStore,
    name: &str,
    hours: Option<f64>,
    max_usd: Option<Usd>,
    by_hand: bool,
) -> anyhow::Result<(Rental, Machine)> {
    let ondemand = require_ondemand(sqlite, name)?;
    let api = Sandboxes::for_machine(sqlite, ondemand.provider)?;
    let public_key = public_key()?;
    let linux_lf = linux_lf()?;
    let rental =
        loopflow_execution::store::rentals::admit_rental(sqlite, name, hours, max_usd, by_hand)?;
    eprintln!(
        "Renting {} on {} at {} until {}",
        rental.hardware,
        where_rented(ondemand.provider),
        rental.hardware.format_hourly_rate(rental.usd_per_hour),
        clock(rental.deadline)
    );
    let sandbox = match api.create(&rental, &public_key) {
        Ok(sandbox) => sandbox,
        Err(error) => {
            loopflow_execution::store::ownership::set_rental_state(
                sqlite,
                &rental.id,
                RentalState::Unconfirmed,
            )?;
            return Err(anyhow!(
                "{error}; it is unknown whether {} created {}. `lf ondemand list` finds it by name \
                 and gives it back",
                ondemand.provider,
                rental.provider_name
            ));
        }
    };
    // A provider that reports what it charges overrides the published price;
    // the guardian shortens the deadline by the same price.
    let usd_per_hour = sandbox.usd_per_hour.unwrap_or(rental.usd_per_hour);
    let rental = sqlite.confirm_rental(&rental.id, &sandbox.id, usd_per_hour)?;
    let route = sandbox.route.expect("a created sandbox has a route");
    let machine = match attach(sqlite, &rental, &route, linux_lf.as_deref()) {
        Ok(machine) => machine,
        Err(error) => {
            // Nothing ran on it yet, so nothing is lost by giving it back now.
            if let Err(cleanup) = delete_sandbox(sqlite, &api, &rental) {
                eprintln!("{}: {cleanup:#}", rental.provider_name);
            }
            return Err(error);
        }
    };
    Ok((sqlite.rental(&rental.id)?, machine))
}

pub(crate) fn rent_here(
    sqlite: &SqliteStore,
    name: &str,
    hours: Option<f64>,
    max_usd: Option<Usd>,
) -> anyhow::Result<RentalRented> {
    let (rental, machine) = rent(sqlite, name, hours, max_usd, true)?;
    Ok(RentalRented {
        label: machine.name(),
        rental,
    })
}

/// Ask this Machine's server to relay a rental request to the hub. A lost
/// answer may follow a paid rental, so it is never retried.
fn hub_rental<T: serde::de::DeserializeOwned>(
    hub: &Machine,
    action: &str,
    operation: ServerOperation,
) -> anyhow::Result<T> {
    use loopflow_execution::engine::{Error, ErrorCode};

    Connection::open()
        .context("ask this Machine's server to reach the hub")?
        .rental(operation)
        .map_err(|error| {
            if Error::refused(&error, ErrorCode::Unavailable).code == ErrorCode::OutcomeUnknown {
                Error::new(
                    ErrorCode::OutcomeUnknown,
                    format!(
                        "{} may already {action}. Check `lf ondemand list` before retrying",
                        hub.name()
                    ),
                )
                .into()
            } else {
                error.context(format!("{action} on {}", hub.name()))
            }
        })
}

/// `LF_RENT_LINUX_BIN`: a Linux `lf` the sandbox runs instead of the published
/// release, so a development build can rent a sandbox running its own code.
fn linux_lf() -> anyhow::Result<Option<std::path::PathBuf>> {
    let Some(path) = std::env::var_os(LINUX_LF_ENV).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let path = std::path::PathBuf::from(path);
    if !path.is_file() {
        return Err(anyhow!("{LINUX_LF_ENV} names no file: {}", path.display()));
    }
    Ok(Some(path))
}

const LINUX_LF_ENV: &str = "LF_RENT_LINUX_BIN";

/// SSH that trusts a sandbox's fresh host key once; Machine routes then
/// check it strictly like any other.
fn first_contact(route: &str, script: &str) -> Command {
    let mut ssh = Command::new("ssh");
    ssh.args([
        "-o",
        "StrictHostKeyChecking=accept-new",
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=10",
        "--",
        route,
        script,
    ])
    .stdin(Stdio::null());
    ssh
}

fn run_bootstrap(
    route: &str,
    script: &str,
    stdin: Stdio,
    has_lease: bool,
) -> anyhow::Result<Vec<u8>> {
    let output = first_contact(route, script).stdin(stdin).output()?;
    // SSH diagnostics can contain Daytona's access token in the destination.
    anyhow::ensure!(output.status.code() != Some(255), "SSH connection failed");
    if has_lease {
        anyhow::ensure!(
            output.status.success(),
            "rental command failed ({})",
            output.status
        );
    }
    anyhow::ensure!(
        output.status.success(),
        "remote command failed ({}): {}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(output.stdout)
}

/// A tunnel port may be reused by a later sandbox with another host key.
fn forget_host_key(route: &str) {
    let Ok(endpoint) = RentalEndpoint::parse(route) else {
        return;
    };
    let _ = Command::new("ssh-keygen")
        .args(["-R", &endpoint.known_host()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

// Source experiments can carry unmerged migrations; keep their disposable home.
// Modal sandboxes set no-new-privileges, so no sudo: the `lf` on PATH is a
// wrapper that gives every SSH command that home.
const INSTALL_PRIVATE_CLI: &str = r#"set -e
mkdir -p ~/.local/bin ~/.local/libexec
candidate=$(mktemp ~/.local/libexec/lf.XXXXXXXX)
wrapper=$(mktemp ~/.local/bin/lf.XXXXXXXX)
trap 'rm -f "$candidate" "$wrapper"' EXIT
cat > "$candidate"
chmod 755 "$candidate"
cat > "$wrapper" <<'WRAPPER'
#!/bin/sh
export LF_HOME="$HOME/.lf-dev" LF_BIN="$HOME/.local/libexec/lf"
exec "$LF_BIN" "$@"
WRAPPER
chmod 755 "$wrapper"
mv "$candidate" ~/.local/libexec/lf
mv "$wrapper" ~/.local/bin/lf"#;

const INSTALL_PACKAGED_CLI: &str = r#"set -e
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
cat > "$dir/lf"
chmod 755 "$dir/lf"
"$dir/lf" install promote --cli-target "$HOME/.local/bin/lf" --sync-skills >&2
"$HOME/.local/bin/lf" install preflight --json"#;

/// Wait for SSH, install lf (published, or `LF_RENT_LINUX_BIN`), then add it
/// as a Machine.
fn attach(
    sqlite: &SqliteStore,
    rental: &Rental,
    route: &str,
    linux_lf: Option<&Path>,
) -> anyhow::Result<Machine> {
    forget_host_key(route);
    let deadline = SystemTime::now() + SSH_WAIT;
    let arch = loop {
        let output = first_contact(route, "uname -m").output()?;
        if output.status.success() {
            break String::from_utf8(output.stdout)?;
        }
        if SystemTime::now() >= deadline {
            return Err(anyhow!(
                "{} does not answer SSH after {} minutes; it is deleted by {}",
                rental.provider_name,
                SSH_WAIT.as_secs() / 60,
                clock(rental.deadline)
            ));
        }
        std::thread::sleep(Duration::from_secs(2));
    };
    let temporary = tempfile::tempdir()?;
    let revision = crate::build_info::source_revision();
    let (binary, script) = match linux_lf {
        Some(path) => (path.to_path_buf(), INSTALL_PRIVATE_CLI),
        None => {
            let binary = super::install::rental_cli(arch.trim(), temporary.path())
                .with_context(|| format!(
                    "could not fetch Linux lf for revision {revision}; set {LINUX_LF_ENV} to its Linux executable"
                ))?;
            (binary, INSTALL_PACKAGED_CLI)
        }
    };
    let expected = ArtifactIdentity::capture(ArtifactRole::Cli, &binary)?;
    let has_lease = rental.provider == Provider::Daytona;
    let output = run_bootstrap(
        route,
        script,
        Stdio::from(std::fs::File::open(&binary)?),
        has_lease,
    )
    .with_context(|| format!("install lf on {}", rental.provider_name))?;
    if linux_lf.is_none() {
        let preflight: super::install::PromotionPreview =
            serde_json::from_slice(&output).context("read the installed Linux build's identity")?;
        anyhow::ensure!(
            preflight.candidate.source_revision == revision,
            "rental installed revision {}, expected {revision}; set {LINUX_LF_ENV} to its Linux executable",
            preflight.candidate.source_revision
        );
    }
    let caller = sqlite.saved_local_machine()?;
    let profile = loopflow_execution::config::remote::outgoing(None, caller.id.as_str())?;
    let mut input = tempfile::tempfile()?;
    serde_json::to_writer(&mut input, &profile)?;
    input.rewind()?;
    let command = format!(
        "{}; exec lf install server --profile-stdin",
        loopflow_execution::machine::ssh::remote_path()
    );
    let output = run_bootstrap(route, &command, Stdio::from(input), has_lease)
        .with_context(|| format!("start the server on {}", rental.provider_name))?;
    let status: loopflow_execution::machine::client::Status =
        serde_json::from_slice(&output).context("read rental server readiness")?;
    anyhow::ensure!(
        status.ready && status.executable_sha256.as_ref() == Some(&expected.sha256),
        "the selected Linux lf is not serving {}",
        rental.provider_name
    );
    let probe = loopflow_execution::runtime::block_on(
        loopflow_execution::machine::connection::probe(route, false),
    )
    .and_then(|probe| probe.id)
    // Daytona puts its access token in the destination. A probe failure can
    // quote that destination, and this error can travel back to a spoke.
    .map_err(|_| {
        anyhow!(
            "could not verify the Machine identity of {}",
            rental.provider_name
        )
    })?;
    let label = next_label(sqlite, &rental.ondemand)?;
    let destination = if has_lease {
        machine_route::pin_rental(None, &probe, route, &rental_host_keys(route)?, true)?
    } else {
        route.to_owned()
    };
    let machine =
        loopflow_execution::store::machines::add_machine(sqlite, &probe, &destination, &label)?;
    sqlite.attach_rental(&rental.id, &machine.id)?;
    Ok(machine)
}

/// `code-1`, `code-2`, …: the first label no machine carries.
fn next_label(sqlite: &SqliteStore, ondemand: &str) -> anyhow::Result<String> {
    let taken = loopflow_execution::store::machines::machines(sqlite)?
        .into_iter()
        .filter_map(|machine| machine.label)
        .collect::<std::collections::HashSet<_>>();
    Ok((1..)
        .map(|n| format!("{ondemand}-{n}"))
        .find(|label| !taken.contains(label))
        .expect("an unbounded range has a free label"))
}

fn public_key() -> anyhow::Result<String> {
    let ssh = dirs::home_dir()
        .ok_or_else(|| anyhow!("no home directory"))?
        .join(".ssh");
    ["id_ed25519.pub", "id_ecdsa.pub", "id_rsa.pub"]
        .iter()
        .find_map(|name| std::fs::read_to_string(ssh.join(name)).ok())
        .filter(|key| !key.trim().is_empty())
        .ok_or_else(|| {
            anyhow!(
                "no SSH public key in {}; `ssh-keygen -t ed25519` makes one",
                ssh.display()
            )
        })
}

/// Look up a live rental this Machine holds and authorize a spoke to reach it.
pub(crate) fn route_here(
    sqlite: &SqliteStore,
    id: &MachineId,
    public_key: Option<&str>,
) -> anyhow::Result<Option<RentalRoute>> {
    let Some(rental) = sqlite
        .rental_for_machine(id)?
        .filter(|rental| rental.state == RentalState::Running && rental.deadline > now())
    else {
        return Ok(None);
    };
    let machine = loopflow_execution::store::machines::machine_by_id(sqlite, id)?
        .with_context(|| format!("no Machine route for rental {id}"))?;
    // Daytona terminates SSH at its gateway and uses a lease instead of the
    // sandbox's authorized_keys.
    let (endpoint, host_keys) = if rental.provider == Provider::Daytona {
        let (endpoint, keys) = machine_route::private_rental_route(&machine.route)?
            .context("Daytona rental has no private SSH configuration")?;
        (Some(endpoint), keys)
    } else {
        (None, rental_host_keys(&machine.route)?)
    };
    anyhow::ensure!(
        !host_keys.is_empty(),
        "{} has no trusted SSH host key on this hub",
        machine.name()
    );
    if endpoint.is_none() {
        let (kind, key) = public_key.and_then(public_key_fields).context(
            "a rental needs an SSH public key from this Machine; `ssh-keygen -t ed25519` makes one",
        )?;
        authorize(&machine, &format!("{kind} {key}"))?;
    }
    Ok(Some(RentalRoute {
        machine,
        host_keys,
        endpoint,
    }))
}

fn rental_host_keys(route: &str) -> anyhow::Result<Vec<String>> {
    let host = RentalEndpoint::parse(route)?.known_host();
    let mut host_keys = Vec::new();
    let ssh = dirs::home_dir().context("no home directory")?.join(".ssh");
    for name in ["known_hosts", "known_hosts2"] {
        let path = ssh.join(name);
        if !path.is_file() {
            continue;
        }
        let output = Command::new("ssh-keygen")
            .args(["-F", &host, "-f"])
            .arg(path)
            .output()?;
        for line in String::from_utf8_lossy(&output.stdout).lines() {
            if let Some((_, fields)) = line
                .split_once(' ')
                .filter(|_| !line.starts_with(['#', '@']))
            {
                if let Some((kind, key)) = public_key_fields(fields) {
                    host_keys.push(format!("{kind} {key}"));
                }
            }
        }
    }
    Ok(host_keys)
}

fn authorize(machine: &Machine, key: &str) -> anyhow::Result<()> {
    use loopflow_execution::machine::ssh::{lf_remote_path, sh_quote};

    let script = format!(
        "{}; set -eu; test \"$(lf machine id)\" = {}; umask 077; mkdir -p ~/.ssh; \
         grep -qxF {} ~/.ssh/authorized_keys 2>/dev/null || \
         printf '\\n%s\\n' {} >> ~/.ssh/authorized_keys",
        lf_remote_path(),
        sh_quote(machine.id.as_str()),
        sh_quote(key),
        sh_quote(key),
    );
    let status = loopflow_execution::runtime::block_on(async {
        let mut ssh = tokio::process::Command::new("ssh");
        ssh.args(machine_route::bounded_ssh_args(&machine.route, false)?)
            .arg(script)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        tokio::time::timeout(Duration::from_secs(20), ssh.status()).await?
    })?;
    anyhow::ensure!(
        status.success(),
        "could not authorize this Machine on {}",
        machine.name()
    );
    Ok(())
}

/// Resolve an unregistered Machine through the selected hub when it holds the
/// live rental. Keep the lease and host keys out of the Machine registry.
pub(super) fn route_from_hub(
    sqlite: &SqliteStore,
    id: &MachineId,
) -> anyhow::Result<Option<Machine>> {
    let hub = plan_hub::hub(sqlite)?;
    if hub.is_local() {
        return Ok(None);
    }
    let answer = Connection::open()
        .context("ask this Machine's server to reach the hub")?
        .query_until(
            ServerOperation::RentalRoute {
                hub: hub.id.clone(),
                machine: id.clone(),
                public_key: public_key().ok(),
            },
            Some(std::time::Instant::now() + Duration::from_secs(30)),
        )
        .with_context(|| format!("read the rental route from {}", hub.name()))?;
    let Some(RentalRoute {
        mut machine,
        host_keys,
        endpoint,
    }) = serde_json::from_value(answer.result)?
    else {
        return Ok(None);
    };
    anyhow::ensure!(
        machine.id == *id,
        "the rental route names a different Machine"
    );
    machine.route = machine_route::pin_rental(
        Some(&hub),
        id,
        endpoint.as_deref().unwrap_or(&machine.route),
        &host_keys,
        endpoint.is_some(),
    )?;
    Ok(Some(machine))
}

// ---------------------------------------------------------------------------
// Placing a Task
// ---------------------------------------------------------------------------

/// Where `lf task run` should take a Task: a free owned machine, else a rented one.
#[derive(Debug, Clone, Copy)]
pub struct Placement<'a> {
    pub pool: Option<&'a str>,
    pub rent: Option<&'a str>,
    /// Say what it would take and cost; place and run nothing.
    pub quote: bool,
}

#[derive(Debug)]
pub enum PlacementOutcome {
    /// A quote or a Task whose owner already took up the run.
    Done,
    Placed(Box<PlacedTask>),
    /// Route normally. This invocation didn't write a claim to take back.
    Unplaced,
}

#[derive(Debug)]
pub struct PlacedTask {
    repo: PathBuf,
    pub(super) machine: Machine,
    sent: TaskOwnershipEntry,
}

fn graph_started(detail: &TaskDetail) -> bool {
    detail.graph.is_some()
        || !detail.graph_processes.is_empty()
        || detail
            .evidence
            .lifecycle
            .is_some_and(|state| state.is_terminal())
}

/// Choose or rent a Machine and hand the Task to it.
pub fn place(
    repo: &std::path::Path,
    issue: &str,
    placement: &Placement<'_>,
    batch: bool,
    launch: RentalLaunch,
) -> anyhow::Result<PlacementOutcome> {
    if placement.pool.is_none() && placement.rent.is_none() {
        return Err(anyhow!("--quote needs --pool or --rent"));
    }
    if placement.quote {
        quote(&open_store()?.sqlite, placement)?;
        return Ok(PlacementOutcome::Done);
    }
    let (store, task) = loopflow_execution::runtime::block_on(
        loopflow_execution::ops::task::resolve_saved_task(repo, None, issue),
    )?;
    let sqlite = &store.sqlite;
    let local = loopflow_execution::store::machines::local_machine(sqlite)?.id;
    let ownership = loopflow_execution::store::ownership::task_ownership(sqlite, &task.id)?;
    if let Some(owner) = ownership.owner_elsewhere(&local) {
        let name = owner.name();
        // Only the owner can tell whether an interrupted launch started its Graph.
        let peer = TaskPeer::resolve(sqlite, &task.id)
            .with_context(|| format!("could not read {issue} on {name}"))?
            .ok_or_else(|| {
                anyhow!("{issue} is owned on {name}; check its move before running it")
            })?;
        let detail = super::waves::owner_detail(&peer, repo, &task)
            .with_context(|| format!("could not read {issue} on {name}"))?;
        if let TaskReading::Unobserved { reason } = &detail.reading {
            return Err(anyhow!("could not read {issue} on {name}: {reason}"));
        }
        eprintln!("{issue} on {name}: {}", detail.evidence.standing());
        return Ok(if graph_started(&detail) {
            PlacementOutcome::Done
        } else {
            PlacementOutcome::Unplaced
        });
    }
    if let Some(pool) = placement.pool {
        let choice = task_ownership::place_in_pool(&store, &task, pool);
        if let Some((machine, sent)) = pool_or_rent(choice, placement)? {
            // The destination may need this exchange to see the claim before
            // SSH. Without a local server it can still answer from its own plan.
            if let Err(error) = plan_hub::sync(sqlite, repo) {
                tracing::debug!(%error, "pool placement has not reached the hub");
            }
            let placed = PlacedTask::new(repo, machine, sent);
            return Ok(PlacementOutcome::Placed(Box::new(placed)));
        }
    }
    let name = placement.rent.expect("checked: a pool or an on-demand");
    let hub = plan_hub::hub(sqlite)?;
    if !hub.is_local() {
        drop(store);
        place_on_hub(&hub, repo, &task, name, launch)?;
        return Ok(PlacementOutcome::Done);
    }
    let placed = place_on_rental(&store, repo, &task, name, batch)?;
    Ok(PlacementOutcome::Placed(Box::new(placed)))
}

fn place_on_rental(
    store: &Store,
    repo: &Path,
    task: &Task,
    name: &str,
    batch: bool,
) -> anyhow::Result<PlacedTask> {
    let sqlite = &store.sqlite;
    let machine = rent_for_task(sqlite, repo, task, name, batch)?;
    let placed = match hand_off(store, repo, task, machine.clone()) {
        Ok(placed) => placed,
        Err(error) => {
            let rental = sqlite
                .rental_for_machine(&machine.id)?
                .expect("a rented Machine has its rental");
            let api = Sandboxes::for_machine(sqlite, rental.provider)?;
            give_back(
                sqlite,
                &api,
                &rental,
                &machine,
                true,
                false,
                crate::server::plan_sync::drain_rental,
            )?;
            return Err(error);
        }
    };
    if let Err(error) = crate::server::plan_sync::drain_rental(sqlite, &machine)
        .context("deliver the Task's placement to the rental")
    {
        release_if_unstarted(&placed);
        loopflow_execution::rental::recovery::settle(
            &machine.id,
            crate::server::plan_sync::drain_rental,
        );
        return Err(error);
    }
    Ok(placed)
}

/// The launch error stays primary. If the owner cannot be read, the next
/// invocation retries on that owner rather than placing a second run.
pub(super) fn release_if_unstarted(placed: &PlacedTask) {
    if let Err(error) = release(placed) {
        eprintln!("{}: {error:#}", placed.machine.name());
    }
}

fn release(placed: &PlacedTask) -> anyhow::Result<()> {
    let store = open_store()?;
    let sqlite = &store.sqlite;
    let Some(task) = sqlite.task(&placed.sent.task_id)? else {
        return Ok(());
    };
    let Some(peer) = TaskPeer::resolve(sqlite, &task.id)?
        .filter(|peer| peer.runs_on.machine.id.as_ref() == Some(&placed.machine.id))
    else {
        return Ok(());
    };
    let unstarted = match super::waves::owner_detail(&peer, &placed.repo, &task) {
        Ok(detail) if !graph_started(&detail) => match detail.reading {
            TaskReading::Owner => true,
            TaskReading::Unobserved { .. } => {
                // The destination still sees us as the owner. It never took up this claim.
                let local = sqlite.saved_local_machine()?.id;
                detail
                    .evidence
                    .runs_on
                    .is_some_and(|runs_on| runs_on.machine.id.as_ref() == Some(&local))
            }
            TaskReading::Here => false,
        },
        Err(error) => Error::refused(&error, ErrorCode::Unavailable).code == ErrorCode::NotFound,
        Ok(_) => false,
    };
    if !unstarted {
        return Ok(());
    }
    let returned = task_ownership::release_placement(&store, &task, &placed.sent)?;
    let name = placed.machine.name();
    match returned.kind {
        OwnershipKind::Unassign => eprintln!("{} did not start on {name}; now unowned", task.id),
        OwnershipKind::Claim => eprintln!(
            "{} did not start on {name}; ownership restored here",
            task.id
        ),
    }
    if sqlite.rental_for_machine(&placed.machine.id)?.is_some() {
        crate::server::plan_sync::drain_rental(sqlite, &placed.machine)
            .context("release saved locally; deliver it to the rental")?;
    } else {
        plan_hub::sync(sqlite, &placed.repo)
            .context("release saved locally; send it to the hub")?;
    }
    Ok(())
}

/// Rent from `name` for `task` and prepare the rental's checkout and plan.
/// A rental that fails before the Task reaches it is given back.
fn rent_for_task(
    sqlite: &SqliteStore,
    repo: &Path,
    task: &loopflow_storage::work::task::Task,
    name: &str,
    batch: bool,
) -> anyhow::Result<Machine> {
    let forwarded = forward::read(repo)?;
    let logins = sign_ins(&require_ondemand(sqlite, name)?.logins)?;
    if !forwarded.carries_env(login::CLAUDE_TOKEN_ENV) && !logins.contains(&LoginProvider::Codex) {
        return Err(anyhow!(
            "a rental from {name} would have no agent login: forward {token} \
             (`lf set --global forward.env '[{token}]'` after `claude setup-token` and \
             `doppler secrets set {token}`), or sign it in to Codex (`lf machine login codex` here)",
            token = login::CLAUDE_TOKEN_ENV,
        ));
    }
    let (rental, machine) = rent(sqlite, name, None, None, false)?;
    let prepared = (|| {
        prepare(&machine, &logins, repo, &task.repository_id, batch)?;
        sqlite.track_rental_repository(&rental.id, &task.repository_id)?;
        crate::server::plan_sync::drain_rental(sqlite, &machine)
    })();
    if let Err(error) = prepared {
        // Nothing ran on it yet, so nothing is lost by giving it back now.
        let cleanup = Sandboxes::for_machine(sqlite, rental.provider)
            .and_then(|api| delete_sandbox(sqlite, &api, &rental));
        if let Err(cleanup) = cleanup {
            eprintln!("{}: {cleanup:#}", machine.name());
        }
        return Err(error);
    }
    Ok(machine)
}

/// The hub's half of `lf task run --rent`: rent with the hub's provider
/// account and logins, place the Task from the hub's checkout, and start it
/// there with what the hub's checkout forwards.
pub(crate) fn place_here(
    repository: &RepositoryId,
    task: &loopflow_model::durable::TaskId,
    name: &str,
    launch: RentalLaunch,
) -> anyhow::Result<RentalPlaced> {
    let store = open_store()?;
    let sqlite = &store.sqlite;
    let repo = loopflow_execution::repository::location::checkout_of(sqlite, repository, None)?;
    let task = sqlite.task(task)?.ok_or_else(|| {
        anyhow!("Task {task} has not reached the hub's plan; `lf task sync` sends it")
    })?;
    let placed = place_on_rental(&store, &repo, &task, name, true)?;
    let label = placed.machine.name();
    let started = (|| {
        super::write::Remote::new(
            placed.machine.clone(),
            repository.clone(),
            super::write::Write::TaskRun {
                directory: repo.clone(),
                issue: task.id.to_string(),
                request: loopflow_execution::engine::task::TaskRunRequest {
                    graph: launch.graph,
                    from: launch.from,
                    agent: launch.agent,
                    approve: false,
                    at_arrival: None,
                    decision: None,
                    reason: None,
                },
            },
            true,
            None,
        )?
        .call::<serde_json::Value>()
        .with_context(|| format!("start {} on {label}", task.id))
    })();
    if started.is_err() {
        release_if_unstarted(&placed);
        loopflow_execution::rental::recovery::settle(
            &placed.machine.id,
            crate::server::plan_sync::drain_rental,
        );
    }
    // The deadline guardian and the periodic check give a placed rental back.
    started.map(|_| RentalPlaced { label })
}

/// Send the Task to the hub, have the hub place and start it, then bring the
/// placement back here.
fn place_on_hub(
    hub: &Machine,
    repo: &Path,
    task: &loopflow_storage::work::task::Task,
    name: &str,
    launch: RentalLaunch,
) -> anyhow::Result<()> {
    let store = open_store()?;
    plan_hub::sync(&store.sqlite, repo).context("send the Task to the hub before renting")?;
    let result = hub_rental(
        hub,
        &format!("rent from {name} for {}", task.id),
        ServerOperation::RentalPlace {
            hub: hub.id.clone(),
            repository: task.repository_id.clone(),
            task: task.id.clone(),
            name: name.to_owned(),
            launch,
        },
    );
    if let Err(error) = plan_hub::sync(&store.sqlite, repo) {
        eprintln!("placement changes reach this Machine with the next exchange: {error:#}");
    }
    let RentalPlaced { label } = result?;
    eprintln!(
        "Running {} on {label} through {}; `lf resume --task {}` opens its Session",
        task.id,
        hub.name(),
        task.id
    );
    Ok(())
}

/// A free owned Machine in the placement's pool. Without one, `None` when an
/// on-demand can be rented instead.
fn free_pool_machine(
    sqlite: &SqliteStore,
    placement: &Placement<'_>,
) -> anyhow::Result<Option<Machine>> {
    let Some(pool) = placement.pool else {
        return Ok(None);
    };
    let record = loopflow_execution::store::rentals::require_pool(sqlite, pool)?;
    let machines = loopflow_execution::store::machines::pool_machines(sqlite, pool)?;
    pool_or_rent(
        rental::free_machine(&record, &machines, now())
            .map(|free| free.machine.clone())
            .map_err(Into::into),
        placement,
    )
}

fn pool_or_rent<T>(
    choice: anyhow::Result<T>,
    placement: &Placement<'_>,
) -> anyhow::Result<Option<T>> {
    match choice {
        Ok(free) => Ok(Some(free)),
        Err(refusal) if placement.rent.is_some() && refusal.is::<PoolRefusal>() => {
            eprintln!("{refusal}; renting instead");
            Ok(None)
        }
        Err(refusal) => Err(refusal),
    }
}

/// Say where the placement would run and what it would cost.
fn quote(sqlite: &SqliteStore, placement: &Placement<'_>) -> anyhow::Result<()> {
    if let Some(machine) = free_pool_machine(sqlite, placement)? {
        let pool = placement.pool.expect("a free pool Machine has a pool");
        println!(
            "would run on {} (pool {pool}, owned); runs nothing",
            machine.name()
        );
        return Ok(());
    }
    let name = placement.rent.expect("checked: a pool or an on-demand");
    let ondemand = require_ondemand(sqlite, name)?;
    let live = sqlite.live_rentals(name)?;
    let admission = rental::admit(&ondemand, live, None, None, now())?;
    println!(
        "would rent {} on {} at {}, ≤ {} until {}; runs nothing",
        admission.hardware,
        where_rented(ondemand.provider),
        admission
            .hardware
            .format_hourly_rate(admission.usd_per_hour),
        admission.cap_usd,
        clock(admission.deadline)
    );
    Ok(())
}

/// The value Git resolves for `key` in `repo`, when one is set.
fn git_config(repo: &std::path::Path, key: &str) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["config", key])
        .output()
        .ok()?;
    let value = String::from_utf8(output.stdout).ok()?.trim().to_string();
    (output.status.success() && !value.is_empty()).then_some(value)
}

/// An unowned Task whose Wave or repository names a pool or on-demand goes
/// there, as `--pool` or `--rent` would send it. Claimed Tasks stay put.
pub fn place_by_default(
    repo: &Path,
    issue: &str,
    batch: bool,
    launch: RentalLaunch,
) -> anyhow::Result<PlacementOutcome> {
    // A Task not saved yet has no scope; the run itself reports why.
    let Ok((store, task)) = loopflow_execution::runtime::block_on(
        loopflow_execution::ops::task::resolve_saved_task(repo, None, issue),
    ) else {
        return Ok(PlacementOutcome::Unplaced);
    };
    let sqlite = &store.sqlite;
    if loopflow_execution::store::ownership::task_ownership(sqlite, &task.id)?
        .owner
        .is_some()
    {
        return Ok(PlacementOutcome::Unplaced);
    }
    let Some(capacity) = loopflow_execution::store::placement::task_capacity(sqlite, &task.id)?
    else {
        return Ok(PlacementOutcome::Unplaced);
    };
    let is_pool = loopflow_execution::store::rentals::pool(sqlite, &capacity)?.is_some();
    if !is_pool && loopflow_execution::store::rentals::ondemand(sqlite, &capacity)?.is_none() {
        return Err(anyhow!(
            "{issue}'s default capacity {capacity} is no pool or on-demand here; \
             `lf set machine <machine>` replaces it"
        ));
    }
    let placement = Placement {
        pool: is_pool.then_some(capacity.as_str()),
        rent: (!is_pool).then_some(capacity.as_str()),
        quote: false,
    };
    drop(store);
    place(repo, issue, &placement, batch, launch)
}

/// Place the Task with one claim naming the destination.
fn hand_off(
    store: &Store,
    repo: &Path,
    task: &Task,
    machine: Machine,
) -> anyhow::Result<PlacedTask> {
    let sent = task_ownership::hand_off(store, task, &machine.id)?;
    Ok(PlacedTask::new(repo, machine, sent))
}

impl PlacedTask {
    fn new(repo: &Path, machine: Machine, sent: TaskOwnershipEntry) -> Self {
        let mut owner = sent.owner();
        owner.machine.label.clone_from(&machine.label);
        eprintln!("Owner: {owner}");
        Self {
            repo: repo.to_owned(),
            machine,
            sent,
        }
    }
}

/// What a rental signs in to at prepare: the template's `logins`, else every
/// provider signed in here, in `sign_in_order`.
fn sign_ins(logins: &[LoginProvider]) -> anyhow::Result<Vec<LoginProvider>> {
    if !logins.is_empty() {
        return Ok(sign_in_order(logins.iter().copied()));
    }
    let here = loopflow_execution::runtime::block_on(
        loopflow_execution::machine::connection::local_machine(),
    )?;
    Ok(sign_in_order(
        loopflow_execution::runtime::block_on(login::logins(&here))?
            .into_iter()
            .filter(|row| row.state == login::LoginState::SignedIn)
            .map(|row| row.provider),
    ))
}

/// Sign in to the selected providers and bind the rental's checkout before
/// its first read of the repository's plan.
fn prepare(
    machine: &Machine,
    logins: &[LoginProvider],
    repo: &Path,
    repository: &RepositoryId,
    batch: bool,
) -> anyhow::Result<()> {
    let (origin, script) = checkout_script(repo, repository)?;
    let github =
        loopflow_execution::git::worktrees::github_nwo(&origin).map(|_| LoginProvider::GitHub);
    let providers = logins
        .iter()
        .copied()
        .filter(|provider| !matches!(provider, LoginProvider::Linear | LoginProvider::Asana));
    for provider in sign_in_order(providers.chain(github)) {
        loopflow_execution::runtime::block_on(login::login(machine, provider, None, false, batch))?;
    }
    let status = Command::new("ssh")
        .args(loopflow_execution::machine_route::bounded_ssh_args(
            &machine.route,
            false,
        )?)
        .arg(script)
        .stdin(Stdio::null())
        .status()
        .context("could not run ssh")?;
    if !status.success() {
        return Err(anyhow!("could not prepare {origin} on {}", machine.name()));
    }
    Ok(())
}

/// The providers a rental signs in to, once each: those that reach another
/// Machine, GitHub first because the checkout clones with it.
fn sign_in_order(providers: impl IntoIterator<Item = LoginProvider>) -> Vec<LoginProvider> {
    let mut order = Vec::new();
    for provider in providers {
        if login::reaches_other_machines(provider) && !order.contains(&provider) {
            order.push(provider);
        }
    }
    order.sort_by_key(|provider| *provider != LoginProvider::GitHub);
    order
}

/// The origin, and the remote script that clones it and binds `repository`.
fn checkout_script(
    repo: &std::path::Path,
    repository: &RepositoryId,
) -> anyhow::Result<(String, String)> {
    let origin = git_config(repo, "remote.origin.url")
        .ok_or_else(|| anyhow!("{} has no origin to clone", repo.display()))?;
    let directory = repo
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| anyhow!("{} has no directory name", repo.display()))?;
    let q = loopflow_execution::machine::ssh::sh_quote;
    // gh clones `owner/name` over HTTPS with the GitHub login just connected;
    // handed an SSH origin it would use SSH, which a fresh machine cannot verify.
    let clone = match loopflow_execution::git::worktrees::github_nwo(&origin) {
        Some((owner, name)) => format!("gh repo clone {}", q(&format!("{owner}/{name}"))),
        None => format!("git clone {}", q(&origin)),
    };
    // Claiming the Task there names its person by Git identity, as here.
    let identity: String = ["user.name", "user.email"]
        .iter()
        .filter_map(|key| {
            Some(format!(
                "git config --global {key} {} && ",
                q(&git_config(repo, key)?)
            ))
        })
        .collect();
    let script = format!(
        "{} && {identity}mkdir -p ~/src && cd ~/src && {{ [ -d {dir} ] || {clone} {dir}; }} && cd {dir} && lf config repo --bind {repository}",
        loopflow_execution::machine::ssh::remote_path(),
        dir = q(directory),
    );
    Ok((origin, script))
}

// ---------------------------------------------------------------------------
// Giving back
// ---------------------------------------------------------------------------

/// `lf machine end`: give a rented machine back now. A rental this Machine
/// does not hold is given back by the hub that does.
pub fn end(label: &str, force: bool) -> anyhow::Result<()> {
    let store = open_store()?;
    let sqlite = &store.sqlite;
    let held_here = match registered(sqlite, label)? {
        Some(machine) => sqlite.rental_for_machine(&machine.id)?.is_some(),
        None => false,
    };
    let hub = plan_hub::hub(sqlite)?;
    if held_here || hub.is_local() {
        return end_here(sqlite, label, force);
    }
    drop(store);
    hub_rental::<serde_json::Value>(
        &hub,
        &format!("give back {label}"),
        ServerOperation::RentalEnd {
            hub: hub.id.clone(),
            label: label.to_owned(),
            force,
        },
    )?;
    println!("{} gave back {label}", hub.name());
    Ok(())
}

/// Run `lf <args>` on the hub, where its rentals and templates live.
pub(crate) fn on_hub(hub: &Machine, args: &[String]) -> anyhow::Result<()> {
    let command = std::iter::once("lf".to_owned())
        .chain(args.iter().cloned())
        .collect::<Vec<_>>();
    let script = build_preamble(&command, &[(EXPECTED_MACHINE_ID_ENV, hub.id.as_str())]);
    run_ssh_io(
        &hub.route,
        false,
        &script,
        false,
        &mut CommandIo {
            input: &mut std::io::empty(),
            output: &mut std::io::stdout(),
            error: &mut std::io::stderr(),
        },
    )
}

/// The hub, when a command names only Machines this one has not added and
/// another Machine is the hub. A command that arrived over SSH runs there.
pub(crate) fn hub_holding(targets: &[String]) -> anyhow::Result<Option<Machine>> {
    if targets.is_empty() || std::env::var_os(EXPECTED_MACHINE_ID_ENV).is_some() {
        return Ok(None);
    }
    let store = open_store()?;
    let hub = plan_hub::hub(&store.sqlite)?;
    for target in targets {
        if hub.is_local() || registered(&store.sqlite, target)?.is_some() {
            return Ok(None);
        }
    }
    Ok(Some(hub))
}

fn registered(sqlite: &SqliteStore, label: &str) -> anyhow::Result<Option<Machine>> {
    Ok(loopflow_execution::store::machines::machines(sqlite)?
        .into_iter()
        .find(|machine| machine.label.as_deref() == Some(label) || machine.id.as_str() == label))
}

pub(crate) fn end_here(sqlite: &SqliteStore, label: &str, force: bool) -> anyhow::Result<()> {
    let machine = registered(sqlite, label)?.ok_or_else(|| {
        anyhow!("machine {label:?} is not added; `lf ondemand list` shows rentals")
    })?;
    let rental = sqlite.rental_for_machine(&machine.id)?.ok_or_else(|| {
        anyhow!("{label} is owned, and owned machines are never deleted; `lf machine remove {label}` forgets it")
    })?;
    if !rental.state.is_live() {
        println!("{label} was already given back ({})", rental.state);
        return Ok(());
    }
    let api = Sandboxes::for_machine(sqlite, rental.provider)?;
    end_rental(
        sqlite,
        &api,
        &rental,
        &machine,
        force,
        crate::server::plan_sync::drain_rental,
    )
}

#[cfg(test)]
mod tests {
    use super::{checkout_script, sign_in_order};
    use loopflow_execution::provider_auth::Provider;

    #[test]
    fn a_rental_signs_in_once_to_each_provider_that_reaches_it_github_first() {
        let signed_in_here = [
            Provider::Claude,
            Provider::Asana,
            Provider::Linear,
            Provider::GitHub,
            Provider::Doppler,
            Provider::Claude,
        ];
        assert_eq!(
            sign_in_order(signed_in_here),
            [Provider::GitHub, Provider::Linear]
        );
    }

    #[test]
    fn a_worktree_checkout_binds_its_tasks_repository_on_a_fresh_home() {
        let _env = loopflow_execution::journal::test_env_lock();
        let dir = tempfile::tempdir().unwrap();
        let main = dir.path().join("loopflow");
        let git = |cwd: &std::path::Path, args: &[&str]| {
            let status = std::process::Command::new("git")
                .arg("-C")
                .arg(cwd)
                .args(args)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        };
        std::fs::create_dir(&main).unwrap();
        git(&main, &["init", "-q"]);
        git(&main, &["config", "user.name", "Jack Heart"]);
        git(&main, &["config", "user.email", "jack@example.com"]);
        git(
            &main,
            &[
                "remote",
                "add",
                "origin",
                "git@github.com:loopflowstudio/loopflow.git",
            ],
        );
        git(&main, &["commit", "-q", "--allow-empty", "-m", "start"]);
        let worktree = dir.path().join("loopflow.task");
        git(
            &main,
            &["worktree", "add", "-q", worktree.to_str().unwrap()],
        );
        // No store records either checkout: the Task alone names the repository.
        let repository = loopflow_model::durable::RepositoryId::new();
        let (_, script) = checkout_script(&worktree, &repository).unwrap();
        assert!(script.ends_with(&format!("lf config repo --bind {repository}")));
        assert!(script.contains("gh repo clone 'loopflowstudio/loopflow'"));
        assert!(script.contains("git config --global user.email 'jack@example.com'"));
    }
}
