//! Read-triggered rental recovery and returning Machines after their work drains.
use super::holdings::{discover_checkouts, remote_holdings};
use crate::git::scratch;
use crate::machine_records::CopyCounts;
use crate::ops::work_move::packet::{self, MovedCheckout};
use crate::rental::sandbox::Sandboxes;
use crate::store::Store;
use anyhow::{anyhow, Context};
use loopflow_model::durable::{Machine, MachineId};
use loopflow_storage::rental::{
    self, GiveBack, Holdings, RemoteHoldings, Rental, RentalState, Resolution,
};
use loopflow_storage::sqlite::SqliteStore;
use std::collections::HashMap;
use std::io::{BufReader, Seek};
use std::path::Path;
use std::process::{Command, Stdio};
use time::OffsetDateTime;

pub fn open_store() -> anyhow::Result<Store> {
    crate::runtime::block_on(crate::store::open_existing_store())?
        .ok_or_else(|| anyhow!("this command needs an initialized local store"))
}

pub fn now() -> OffsetDateTime {
    OffsetDateTime::now_utc()
}

pub fn held_ids(
    sqlite: &SqliteStore,
    machine: &MachineId,
) -> anyhow::Result<Vec<loopflow_model::durable::TaskId>> {
    let held = sqlite.tasks_held_by(machine)?;
    Ok(held.into_iter().map(|(task, _)| task).collect())
}

pub fn live_rentals(sqlite: &SqliteStore) -> anyhow::Result<Vec<Rental>> {
    Ok(sqlite.open_rentals()?)
}

pub type DrainPlan = fn(&SqliteStore, &Machine) -> anyhow::Result<()>;

/// Bring every live rental up to date with its provider, ending none.
/// Returns why some could not be asked.
pub fn refresh_all(sqlite: &SqliteStore) -> Vec<String> {
    let mut unreached = Vec::new();
    let rentals = match live_rentals(sqlite) {
        Ok(rentals) => rentals,
        Err(error) => return vec![format!("{error:#}")],
    };
    for rental in rentals {
        let result = Sandboxes::for_machine(sqlite, rental.provider)
            .and_then(|api| refresh(sqlite, &api, &rental).map(|_| ()));
        if let Err(error) = result {
            unreached.push(format!("{}: {error:#}", rental.provider_name));
        }
    }
    unreached
}

/// Refresh one rental, then give it back if it is a Task rental whose work
/// has drained or whose soft deadline came.
fn reconcile(
    sqlite: &SqliteStore,
    api: &Sandboxes,
    rental: &Rental,
    drain: DrainPlan,
) -> anyhow::Result<()> {
    let Some(rental) = refresh(sqlite, api, rental)? else {
        return Ok(());
    };
    let Some(machine_id) = &rental.machine_id else {
        if rental.boot_abandoned(now()) {
            delete_sandbox(sqlite, api, &rental)?;
        }
        return Ok(());
    };
    let Some(machine) = crate::store::machines::machine_by_id(sqlite, machine_id)? else {
        return Ok(());
    };
    give_back(sqlite, api, &rental, &machine, false, false, drain)
}

/// Settle an unconfirmed create, notice a sandbox already gone, and update
/// cost. Returns the rental when its sandbox is still there and usable.
fn refresh(
    sqlite: &SqliteStore,
    api: &Sandboxes,
    rental: &Rental,
) -> anyhow::Result<Option<Rental>> {
    // Background settlement may have ended it since the caller read it; its
    // recorded cost stands.
    let rental = &sqlite.rental(&rental.id)?;
    if !rental.state.is_live() {
        return Ok(None);
    }
    let id = match &rental.provider_id {
        // Requested or unconfirmed: only the name can find it. A sandbox whose
        // create never answered has no route, so it is given back unused.
        None => match rental::resolve_unconfirmed(
            api.named(&rental.provider_name)?,
            rental.created_at,
            now(),
        ) {
            Resolution::Adopt(sandbox) => {
                sqlite.confirm_rental(&rental.id, &sandbox.id, rental.usd_per_hour)?;
                delete_sandbox(sqlite, api, &sqlite.rental(&rental.id)?)?;
                return Ok(None);
            }
            Resolution::Lost => {
                crate::store::ownership::set_rental_state(sqlite, &rental.id, RentalState::Lost)?;
                return Ok(None);
            }
            Resolution::Wait => return Ok(None),
        },
        Some(id) => id,
    };
    match api.get(id)? {
        Some(sandbox) if !sandbox.gone => {}
        // Its lifetime passed, or someone deleted it.
        ended => {
            // What an ended machine leaves behind (an exited pod's disk) still bills until it is deleted.
            if ended.is_some() {
                api.delete(id)?;
            }
            sqlite.set_rental_cost(&rental.id, rental.cost_until(rental.deadline.min(now())))?;
            mark_ended(sqlite, rental)?;
            return Ok(None);
        }
    }
    sqlite.set_rental_cost(&rental.id, rental.cost_until(now()))?;
    Ok(Some(sqlite.rental(&rental.id)?))
}

/// `lf machine ondemand end`: settle a sandbox its provider already ended, without
/// asking it over SSH; give back one that still runs.
///
/// # Errors
/// When the provider or the store cannot be read, or a live sandbox holds the
/// only copy of unpushed work and `force` is not set.
pub fn end(
    sqlite: &SqliteStore,
    api: &Sandboxes,
    rental: &Rental,
    machine: &Machine,
    force: bool,
    drain: DrainPlan,
) -> anyhow::Result<()> {
    if let Some(running) = refresh(sqlite, api, rental)? {
        return give_back(sqlite, api, &running, machine, true, force, drain);
    }
    let label = machine.label.as_deref().unwrap_or(machine.id.as_str());
    let settled = sqlite.rental(&rental.id)?;
    if settled.state.is_live() {
        println!("{label} is still {}; nothing was ended", settled.state);
    } else {
        println!(
            "{label} was already gone ({}; {})",
            settled.state, settled.cost
        );
    }
    Ok(())
}

pub fn give_back(
    sqlite: &SqliteStore,
    api: &Sandboxes,
    rental: &Rental,
    machine: &Machine,
    explicit: bool,
    force: bool,
    drain: DrainPlan,
) -> anyhow::Result<()> {
    let label = machine.label.as_deref().unwrap_or(machine.id.as_str());
    let tasks = held_ids(sqlite, &machine.id)?;
    let placed = sqlite.machine_ever_held(&machine.id)?;
    let finished_at = sqlite.work_finished_at(&machine.id)?;
    let at = now();
    if let Some(reason) = rental::keep_locally(rental, placed, &tasks, finished_at, explicit, at) {
        if explicit {
            println!("{label} stays: {reason}");
        }
        return Ok(());
    }
    let remote = remote_holdings(machine).unwrap_or_else(|error| {
        eprintln!("{label}: {error:#}");
        RemoteHoldings {
            live_processes: 0,
            unpushed: Vec::new(),
            unknown: vec![format!("could not read holdings: {error:#}")],
        }
    });
    let holdings = Holdings {
        placed,
        tasks,
        finished_at,
        remote,
    };
    match rental::give_back(rental, &holdings, explicit, force, at) {
        GiveBack::Keep(reason) => {
            if explicit {
                println!("{label} stays: {reason}");
            }
            Ok(())
        }
        GiveBack::Refuse { unpushed, unknown } => {
            let message = refusal_message(label, &unpushed, &unknown);
            if explicit {
                Err(anyhow!(message))
            } else {
                eprintln!("{message}");
                Ok(())
            }
        }
        GiveBack::End => {
            let final_copy = copy_up(sqlite, rental, machine, true)
                .context("Session records or checkout notes could not be copied")
                .and_then(|counts| {
                    drain(sqlite, machine).context("drain unsent plan records")?;
                    Ok(counts)
                });
            let copied = match final_copy {
                Ok(counts) => Some(counts),
                Err(error) if !force => {
                    let message = format!(
                        "{label} stays: final copy failed ({error:#}); \
                         `lf machine ondemand end {label} --force` deletes it anyway"
                    );
                    return if explicit {
                        Err(anyhow!(message))
                    } else {
                        eprintln!("{message}");
                        Ok(())
                    };
                }
                Err(error) => {
                    eprintln!("Discarded on {label}: {error:#}");
                    None
                }
            };
            delete_sandbox(sqlite, api, rental)?;
            if force {
                if !holdings.remote.unpushed.is_empty() {
                    eprintln!(
                        "Discarded on {label}: {}",
                        holdings.remote.unpushed.join(", ")
                    );
                }
                if !holdings.remote.unknown.is_empty() {
                    eprintln!(
                        "Unverified on {label} (discarded with --force): {}",
                        holdings.remote.unknown.join(", ")
                    );
                }
            }
            let ended = sqlite.rental(&rental.id)?;
            println!(
                "Returned {label} ({}{})",
                copied.map_or_else(String::new, |counts| format!("{counts} copied; ")),
                ended.cost
            );
            Ok(())
        }
    }
}

fn refusal_message(label: &str, unpushed: &[String], unknown: &[String]) -> String {
    match (unpushed.is_empty(), unknown.is_empty()) {
        (false, true) => format!(
            "{label} holds the only copy of: {}; push it, or `lf machine ondemand end {label} --force` discards it",
            unpushed.join(", ")
        ),
        (true, false) => format!(
            "{label} could not verify clean inventory: {}; check it, or `lf machine ondemand end {label} --force` discards it",
            unknown.join(", ")
        ),
        (false, false) => format!(
            "{label} holds the only copy of: {} (and could not verify: {}); push or check it, or `lf machine ondemand end {label} --force` discards it",
            unpushed.join(", "),
            unknown.join(", ")
        ),
        (true, true) => unreachable!("refusal always names unpushed or unknown items"),
    }
}

pub fn delete_sandbox(
    sqlite: &SqliteStore,
    api: &Sandboxes,
    rental: &Rental,
) -> anyhow::Result<()> {
    crate::store::ownership::set_rental_state(sqlite, &rental.id, RentalState::Ending)?;
    let id = rental
        .provider_id
        .as_deref()
        .ok_or_else(|| anyhow!("rental {} has no confirmed sandbox", rental.id))?;
    api.delete(id)?;
    sqlite.set_rental_cost(&rental.id, rental.cost_until(now()))?;
    mark_ended(sqlite, rental)
}

/// Every path to `ended` comes here: the Tasks the Machine still owns come
/// back to this one, so the next `lf task run` runs here, not on a gone sandbox.
fn mark_ended(sqlite: &SqliteStore, rental: &Rental) -> anyhow::Result<()> {
    let (_, returned) =
        crate::store::ownership::set_rental_state(sqlite, &rental.id, RentalState::Ended)?;
    let here = crate::store::ownership::local_label();
    for task in returned {
        let name = sqlite
            .task(&task)?
            .map_or_else(|| task.to_string(), |task| task.identifier);
        println!("{name} back on {here}");
    }
    Ok(())
}

/// Pull the machine's records since its rental began (`lf session export`).
fn copy_up(
    sqlite: &SqliteStore,
    rental: &Rental,
    machine: &Machine,
    final_copy: bool,
) -> anyhow::Result<CopyCounts> {
    let home = crate::store::lf_home_dir();
    let root = crate::machine_records::copies_home(&home, &machine.id);
    std::fs::create_dir_all(&root)?;
    let lock = std::fs::File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("collection.lock"))?;
    fs2::FileExt::lock_exclusive(&lock)?;
    // On give-back revisit even closed Sessions: a provider or capture file can
    // finish writing after its Session's last database change.
    let after = if final_copy {
        None
    } else {
        sqlite.copied_cursor(&machine.id)?
    };
    // An hour early absorbs clock skew between the laptop and the sandbox.
    let since = (rental.created_at - time::Duration::hours(1))
        .format(&time::format_description::well_known::Rfc3339)?;
    let mut args = vec![
        "lf".into(),
        "session".into(),
        "export".into(),
        "--since".into(),
        since,
    ];
    if let Some(after) = after {
        args.extend(["--after".into(), serde_json::to_string(&after)?]);
    }
    // Git holdings omit working notes. The final export must install their
    // snapshots before give-back can delete the sandbox.
    let request_scratch = [(crate::machine_records::CHECKOUT_SCRATCH_ENV, "1")];
    let environment: &[_] = if final_copy { &request_scratch } else { &[] };
    let script = crate::machine::ssh::build_preamble(&args, environment);
    // A disconnected SSH may leave valid-looking JSON lines. Only import a
    // successful command; spool stdout so the rental's size does not set RAM.
    let mut spool = tempfile::tempfile()?;
    let output = Command::new("ssh")
        .args(crate::machine_route::bounded_ssh_args(
            &machine.route,
            false,
        )?)
        .arg(script)
        .stdin(Stdio::null())
        .stdout(spool.try_clone()?)
        .stderr(Stdio::piped())
        .output()
        .context("could not run ssh")?;
    if !output.status.success() {
        anyhow::bail!(
            "Session history export on {} exited with {}",
            machine.name(),
            output.status
        );
    }
    spool.rewind()?;
    crate::machine_records::import(sqlite, &home, &machine.id, BufReader::new(spool))
}

/// Export scratch in the rental's checkouts, including an empty snapshot for
/// each Task it still owns so deletions travel back too.
pub(crate) fn checkout_scratch(sqlite: &SqliteStore) -> anyhow::Result<Vec<MovedCheckout>> {
    checkout_scratch_with_home(sqlite, dirs::home_dir().as_deref())
}

pub(super) fn checkout_scratch_with_home(
    sqlite: &SqliteStore,
    user_home: Option<&Path>,
) -> anyhow::Result<Vec<MovedCheckout>> {
    let tasks: HashMap<_, _> = sqlite
        .task_checkout_paths()?
        .into_iter()
        .map(|(task, path)| (path.canonicalize().unwrap_or(path), task))
        .collect();
    let inventory = discover_checkouts(sqlite, user_home)?;
    let mut checkouts = Vec::new();
    for checkout in inventory.checkouts {
        let task = tasks.get(&checkout.path);
        if let Some(task) = task {
            let (here, ownership) = sqlite.saved_task_ownership(task)?;
            if ownership.owner.and_then(|owner| owner.machine.id).as_ref() != Some(&here) {
                anyhow::ensure!(
                    sqlite.task_move_in_flight(task)?.is_none(),
                    "finish moving {} before giving back this checkout",
                    checkout.path.display()
                );
                continue;
            }
        }
        let scratch = scratch::read_scratch(&checkout.path)?;
        if scratch.is_empty() && task.is_none() {
            continue;
        }
        let repository = checkout
            .repo
            .as_ref()
            .map(|repo| sqlite.repository_id(&repo.to_string_lossy()))
            .transpose()?
            .flatten()
            .with_context(|| {
                format!(
                    "{} has notes but no registered repository",
                    checkout.path.display()
                )
            })?;
        let branch = checkout
            .branch
            .with_context(|| format!("{} has notes on a detached HEAD", checkout.path.display()))?;
        checkouts.push(MovedCheckout::read(
            &checkout.path,
            repository,
            branch,
            scratch,
        )?);
    }
    Ok(checkouts)
}

pub(crate) fn place_checkout_scratch(
    sqlite: &SqliteStore,
    checkout: &MovedCheckout,
) -> anyhow::Result<()> {
    let Some(scratch) = &checkout.scratch else {
        return Ok(());
    };
    let repo = sqlite.repository_path(&checkout.repository_id)?;
    let existing = repo
        .as_deref()
        .map(|repo| crate::git::find_worktree_for_branch(Path::new(repo), &checkout.branch))
        .transpose()?
        .flatten()
        .filter(|path| path.join(".git").exists());
    if let Some(worktree) = existing {
        scratch::write_scratch(&worktree, scratch)?;
    } else if !scratch.is_empty() {
        let repo =
            repo.with_context(|| format!("no checkout for notes from {}", checkout.origin))?;
        packet::check_out(sqlite, Path::new(&repo), checkout)?;
    }
    Ok(())
}

/// After a run forwarded to `machine` returns: if it is a live rental, give
/// it back when its work has drained. Problems are reported, never raised;
/// `lf machine ondemand end` or the periodic Task check gives it back later.
pub fn settle(machine: &MachineId, drain: DrainPlan) {
    let result = (|| -> anyhow::Result<()> {
        let store = open_store()?;
        let sqlite = &store.sqlite;
        let Some(rental) = sqlite.rental_for_machine(machine)? else {
            return Ok(());
        };
        if !rental.state.is_live() {
            return Ok(());
        }
        let api = Sandboxes::for_machine(sqlite, rental.provider)
            .context("`lf machine ondemand end` gives it back once its provider can be reached")?;
        reconcile(sqlite, &api, &rental, drain)
    })();
    if let Err(error) = result {
        eprintln!("{machine}: {error:#}");
    }
}

/// SSH collection can run even when the server has no provider API credentials.
fn collect_running(sqlite: &SqliteStore, rental: &Rental) -> anyhow::Result<()> {
    if let Some(id) = &rental.machine_id {
        if let Some(machine) = crate::store::machines::machine_by_id(sqlite, id)? {
            copy_up(sqlite, rental, &machine, false)?;
        }
    }
    Ok(())
}

/// The server recovery pass's give-back. A rental whose provider this process
/// cannot reach is reported only once its soft deadline passes; its provider
/// deletes it at the hard deadline either way.
///
/// # Errors
/// When the store cannot be read, or a due rental's provider cannot be reached.
pub fn check(drain: DrainPlan) -> anyhow::Result<()> {
    let store = open_store()?;
    let sqlite = &store.sqlite;
    let mut due = Vec::new();
    for rental in live_rentals(sqlite)? {
        if let Err(error) = collect_running(sqlite, &rental) {
            tracing::warn!(rental=%rental.id, "rental history collection: {error:#}");
        }
        let api = match Sandboxes::for_machine(sqlite, rental.provider) {
            Ok(api) => api,
            Err(error) => {
                if now() >= rental.soft_deadline() {
                    due.push(format!("{}: {error:#}", rental.provider_name));
                }
                continue;
            }
        };
        if let Err(error) = reconcile(sqlite, &api, &rental, drain) {
            eprintln!("{}: {error:#}", rental.provider_name);
        }
    }
    anyhow::ensure!(
        due.is_empty(),
        "past the soft deadline: {}; `lf machine ondemand end` gives each back, or its provider deletes it at the deadline",
        due.join("; ")
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::{end, reconcile, refresh};
    use crate::rental::sandbox::Sandboxes;
    use loopflow_model::durable::MachineId;
    use loopflow_storage::rental::{
        Hardware, OnDemand, Provider, Rental, RentalCost, RentalState, Usd, BOOT_SECONDS,
    };
    use loopflow_storage::sqlite::SqliteStore;

    type Log = Rc<RefCell<Vec<String>>>;

    /// A running rental of `code-1` and a provider that knows its sandbox.
    /// Created and confirmed, with no Machine yet: what a boot leaves.
    fn booting(dir: &std::path::Path) -> (SqliteStore, Rental, Sandboxes, Log) {
        let store = crate::store::opening::open_ephemeral(&dir.join("db")).unwrap();
        crate::store::rentals::add_ondemand(
            &store,
            &OnDemand {
                name: "code".into(),
                provider: Provider::Daytona,
                hardware: Hardware {
                    vcpus: 4,
                    memory_gb: 8,
                    disk_gb: 10,
                    gpu: None,
                    spot: false,
                    modal_sizing: None,
                },
                max_machines: 1,
                max_usd_per_hour: Usd::parse("0.40").unwrap(),
                hours: 4.0,
                logins: Vec::new(),
            },
        )
        .unwrap();
        let rental =
            crate::store::rentals::admit_rental(&store, "code", None, None, false).unwrap();
        let rental = store
            .confirm_rental(&rental.id, "sb-1", rental.usd_per_hour)
            .unwrap();
        let log: Log = Rc::default();
        let kept = log.clone();
        let api = Sandboxes::with_call(
            Provider::Daytona,
            Box::new(move |op, _| {
                kept.borrow_mut().push(op.to_string());
                Ok(br#"{"id": "sb-1", "gone": false, "route": null}"#.to_vec())
            }),
        );
        (store, rental, api, log)
    }

    fn running(dir: &std::path::Path) -> (SqliteStore, Rental, Sandboxes, Log) {
        let (store, rental, api, log) = booting(dir);
        let machine = MachineId::new();
        crate::store::machines::add_machine(
            &store,
            &machine,
            "ssh://lf@203.0.113.7:40022",
            "code-1",
        )
        .unwrap();
        let rental = store.attach_rental(&rental.id, &machine).unwrap();
        (store, rental, api, log)
    }

    fn deleted(log: &Log) -> bool {
        log.borrow().iter().any(|op| op == "delete")
    }

    #[test]
    fn refreshing_a_drained_rental_leaves_it_and_its_sandbox() {
        let dir = tempfile::tempdir().unwrap();
        let (store, rental, api, log) = running(dir.path());
        // Rented for a Task, holding none, with its sandbox still billing: drained.
        assert!(!rental.by_hand);
        assert!(refresh(&store, &api, &rental).unwrap().is_some());
        assert!(!deleted(&log));
        assert_eq!(
            store.rental(&rental.id).unwrap().state,
            RentalState::Running
        );
    }

    #[test]
    fn a_boot_whose_lf_died_is_given_back_once_its_window_passes() {
        let dir = tempfile::tempdir().unwrap();
        let (store, rental, api, log) = booting(dir.path());
        assert_eq!(rental.state, RentalState::Booting);
        reconcile(&store, &api, &rental, |_, _| Ok(())).unwrap();
        assert!(!deleted(&log), "a fresh boot may still be running");
        let later = rental.created_at + time::Duration::seconds(BOOT_SECONDS);
        assert!(rental.boot_abandoned(later));
    }

    #[test]
    fn refreshing_an_ended_machine_deletes_what_it_left() {
        let dir = tempfile::tempdir().unwrap();
        let (store, rental, _, _) = running(dir.path());
        let log: Log = Rc::default();
        let kept = log.clone();
        // An exited pod still holds its disk.
        let api = Sandboxes::with_call(
            Provider::Runpod,
            Box::new(move |op, _| {
                kept.borrow_mut().push(op.to_string());
                Ok(br#"{"id": "sb-1", "gone": true, "route": null}"#.to_vec())
            }),
        );
        assert!(refresh(&store, &api, &rental).unwrap().is_none());
        assert!(deleted(&log));
        assert_eq!(store.rental(&rental.id).unwrap().state, RentalState::Ended);
    }

    /// A provider whose `get` answers `reply`, logging each operation.
    fn answering(reply: &'static str) -> (Sandboxes, Log) {
        let log: Log = Rc::default();
        let kept = log.clone();
        let api = Sandboxes::with_call(
            Provider::Daytona,
            Box::new(move |op, _| {
                kept.borrow_mut().push(op.to_string());
                Ok(if op == "get" { reply } else { "null" }.as_bytes().to_vec())
            }),
        );
        (api, log)
    }

    fn machine(store: &SqliteStore, rental: &Rental) -> loopflow_model::durable::Machine {
        let id = rental.machine_id.as_ref().unwrap();
        crate::store::machines::machine_by_id(store, id)
            .unwrap()
            .unwrap()
    }

    #[test]
    fn ending_a_sandbox_its_provider_already_ended_settles_without_ssh_or_force() {
        let _env = crate::journal::test_env_lock();
        let dir = tempfile::tempdir().unwrap();
        let _home =
            crate::config::environment::EnvVarGuard::set("LF_HOME", dir.path().to_str().unwrap());
        // Its route is unroutable: asking it over SSH would refuse without `--force`.
        let (store, rental, _, _) = running(dir.path());
        let task = crate::store::rental_lifecycle_tests::open_task(&store);
        crate::store::ownership::claim_task(&store, &task).unwrap();
        crate::store::ownership::move_claim(&store, &task, rental.machine_id.as_ref().unwrap())
            .unwrap();
        let (api, log) = answering("null");

        end(
            &store,
            &api,
            &rental,
            &machine(&store, &rental),
            false,
            |_, _| Ok(()),
        )
        .unwrap();

        assert_eq!(*log.borrow(), ["get"]);
        let settled = store.rental(&rental.id).unwrap();
        assert_eq!(settled.state, RentalState::Ended);
        assert!(settled.ended_at.is_some());
        let local = crate::store::machines::local_machine(&store).unwrap().id;
        let owner = crate::store::ownership::task_ownership(&store, &task)
            .unwrap()
            .owner
            .unwrap();
        assert_eq!(owner.machine.id, Some(local));
    }

    #[test]
    fn ending_after_background_settlement_keeps_what_it_recorded() {
        let dir = tempfile::tempdir().unwrap();
        let (store, rental, _, _) = running(dir.path());
        // The server's pass settled it between the command's read and its refresh.
        store
            .set_rental_cost(&rental.id, Usd::parse("0.17").unwrap())
            .unwrap();
        crate::store::ownership::set_rental_state(&store, &rental.id, RentalState::Ended).unwrap();
        let (api, log) = answering("null");

        end(
            &store,
            &api,
            &rental,
            &machine(&store, &rental),
            false,
            |_, _| Ok(()),
        )
        .unwrap();

        assert!(log.borrow().is_empty(), "the provider was asked again");
        let settled = store.rental(&rental.id).unwrap();
        assert_eq!(settled.state, RentalState::Ended);
        assert_eq!(
            settled.cost,
            RentalCost::CostUsd(Some(Usd::parse("0.17").unwrap()))
        );
    }

    #[test]
    fn ending_a_running_sandbox_ssh_cannot_reach_still_asks_for_force() {
        let dir = tempfile::tempdir().unwrap();
        let (store, rental, _, _) = booting(dir.path());
        let id = MachineId::new();
        // Nothing listens on port 1: SSH fails at once.
        crate::store::machines::add_machine(&store, &id, "ssh://lf@127.0.0.1:1", "code-1").unwrap();
        let rental = store.attach_rental(&rental.id, &id).unwrap();
        let (api, log) = answering(r#"{"id": "sb-1", "gone": false, "route": null}"#);

        let error = end(
            &store,
            &api,
            &rental,
            &machine(&store, &rental),
            false,
            |_, _| Ok(()),
        )
        .unwrap_err();

        assert!(format!("{error:#}").contains("--force"), "{error:#}");
        assert!(!deleted(&log));
        assert_eq!(
            store.rental(&rental.id).unwrap().state,
            RentalState::Running
        );
    }

    #[test]
    fn reconcile_keeps_by_hand_rental_before_soft_deadline_without_ssh() {
        let dir = tempfile::tempdir().unwrap();
        let (store, rental, _, _) = booting(dir.path());
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE rentals SET by_hand=1 WHERE id=?1",
                [rental.id.as_str()],
            )
            .unwrap();
        let id = MachineId::new();
        // Port 1 refuses immediately; if reconcile opened SSH, it would log/refuse.
        crate::store::machines::add_machine(&store, &id, "ssh://lf@127.0.0.1:1", "code-1").unwrap();
        let rental = store.attach_rental(&rental.id, &id).unwrap();
        let (api, log) = answering(r#"{"id": "sb-1", "gone": false, "route": null}"#);

        reconcile(&store, &api, &rental, |_, _| Ok(())).unwrap();
        assert!(!deleted(&log));
        assert_eq!(
            store.rental(&rental.id).unwrap().state,
            RentalState::Running
        );
    }
}
