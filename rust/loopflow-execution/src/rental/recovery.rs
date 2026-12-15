//! Read-triggered rental recovery and returning Machines after their work drains.
use crate::git::scratch;
use crate::machine_records::CopyCounts;
use crate::ops::work_move::packet::{self, MovedCheckout};
use crate::process::os_process::{
    machine_booted_at, process_identity_evidence, session_agent_evidence,
};
use crate::process::{OsProcess, RecordedProcess};
use crate::rental::sandbox::Sandboxes;
use crate::store::{ProcessIdentityEvidence, Store};
use anyhow::{anyhow, Context};
use loopflow_model::durable::{Machine, MachineId};
use loopflow_storage::rental::{
    self, GiveBack, Holdings, RemoteHoldings, Rental, RentalState, Resolution,
};
use loopflow_storage::sqlite::SqliteStore;
use std::collections::{BTreeSet, HashMap};
use std::ffi::OsStr;
use std::io::{BufReader, Seek};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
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

fn checkout_scratch_with_home(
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

/// Timeout for the remote `lf machine holdings` SSH probe.
const HOLDINGS_TIMEOUT: Duration = Duration::from_secs(30);

/// Inspect every registered repository, live Workspace, linked Git worktree,
/// and live recorded process on this Machine.
pub fn local_holdings(sqlite: &SqliteStore) -> anyhow::Result<RemoteHoldings> {
    local_holdings_with_home(sqlite, dirs::home_dir().as_deref())
}

fn local_holdings_with_home(
    sqlite: &SqliteStore,
    user_home: Option<&Path>,
) -> anyhow::Result<RemoteHoldings> {
    let mut unpushed = Vec::new();
    let mut unknown = Vec::new();
    let live_processes = count_live_processes(sqlite, &mut unknown)?;
    let inventory = discover_checkouts(sqlite, user_home)?;
    unknown.extend(inventory.unknown);

    let mut checked_out_heads: HashMap<PathBuf, BTreeSet<String>> = HashMap::new();
    for checkout in &inventory.checkouts {
        inspect_checkout_status(&checkout.path, &mut unpushed, &mut unknown);
        if let Some(head) = inspect_checkout_head(&checkout.path, &mut unpushed, &mut unknown) {
            if let Some(repo) = &checkout.repo {
                checked_out_heads
                    .entry(repo.clone())
                    .or_default()
                    .insert(head);
            }
        }
    }
    for repo in &inventory.inspected_repositories {
        let heads = checked_out_heads.get(repo);
        inspect_repo_branches(repo, heads, &mut unpushed, &mut unknown);
        inspect_repo_stashes(repo, &mut unpushed, &mut unknown);
        inspect_repo_pruned(repo, &mut unpushed, &mut unknown);
    }

    Ok(RemoteHoldings {
        live_processes,
        unpushed,
        unknown,
    })
}

fn remote_holdings(machine: &Machine) -> anyhow::Result<RemoteHoldings> {
    let args = ["machine", "holdings", "--json"].map(str::to_owned);
    let stdout = crate::runtime::block_on(crate::machine::ssh::request_at(
        &machine.id,
        &machine.route,
        &args,
        None,
        HOLDINGS_TIMEOUT,
        &[],
        false,
    ))?;
    serde_json::from_slice(&stdout).context("invalid holdings response")
}

// ---------------------------------------------------------------------------
// Process liveness
// ---------------------------------------------------------------------------

fn count_live_processes(sqlite: &SqliteStore, unknown: &mut Vec<String>) -> anyhow::Result<usize> {
    let booted_at = machine_booted_at();
    let mut live = 0;

    for owner in sqlite.running_owners()? {
        let before_boot = owner
            .started_at
            .zip(booted_at)
            .is_some_and(|(started_at, booted_at)| started_at < booted_at);
        if before_boot {
            continue;
        }
        match (owner.pid, owner.os_started_at) {
            (Some(pid), Some(os_started_at)) => match process_identity_evidence(pid, os_started_at)
            {
                ProcessIdentityEvidence::Live => live += 1,
                ProcessIdentityEvidence::Dead => {}
                ProcessIdentityEvidence::Unknown => {
                    unknown.push(format!("could not verify process {} (pid {pid})", owner.id));
                }
            },
            (Some(pid), None) => match OsProcess::read(pid) {
                Ok(Some(_)) => live += 1,
                Ok(None) => {}
                Err(error) => {
                    unknown.push(format!(
                        "could not verify process {} (pid {pid}): {error}",
                        owner.id
                    ));
                }
            },
            (None, _) => {
                // Post-boot reserved owner without a recorded PID yet.
                live += 1;
            }
        }
    }

    for identity in sqlite.reserved_session_agents()? {
        if booted_at.is_some_and(|booted| identity.started_at < booted) {
            continue;
        }
        let agent = RecordedProcess {
            ended: false,
            pid: None,
            os_started_at: None,
            started_at: Some(identity.started_at),
        };
        if session_agent_evidence(agent, identity.holder.as_ref()) == ProcessIdentityEvidence::Dead
        {
            continue;
        }
        let Some(holder) = identity.holder.as_ref() else {
            continue;
        };
        match (holder.pid, holder.os_started_at) {
            (Some(pid), Some(os_started_at)) => match process_identity_evidence(pid, os_started_at)
            {
                ProcessIdentityEvidence::Live => live += 1,
                ProcessIdentityEvidence::Dead => {}
                ProcessIdentityEvidence::Unknown => {
                    unknown.push(format!(
                        "could not verify reserved agent {} holder (pid {pid})",
                        identity.id
                    ));
                }
            },
            (Some(pid), None) => match OsProcess::read(pid) {
                Ok(Some(_)) => live += 1,
                Ok(None) => {}
                Err(error) => {
                    unknown.push(format!(
                        "could not verify reserved agent {} holder (pid {pid}): {error}",
                        identity.id
                    ));
                }
            },
            (None, _) => live += 1,
        }
    }

    Ok(live)
}

// ---------------------------------------------------------------------------
// Shared checkout inventory (local_holdings + checkout_scratch)
// ---------------------------------------------------------------------------

struct DiscoveredCheckout {
    repo: Option<PathBuf>,
    path: PathBuf,
    branch: Option<String>,
}

struct CheckoutInventory {
    inspected_repositories: BTreeSet<PathBuf>,
    checkouts: Vec<DiscoveredCheckout>,
    unknown: Vec<String>,
}

struct GitWorktree {
    path: PathBuf,
    branch: Option<String>,
    bare: bool,
    prunable: bool,
}

fn expand_with_home(path: &Path, user_home: Option<&Path>) -> anyhow::Result<PathBuf> {
    if let Ok(suffix) = path.strip_prefix("~") {
        let home = user_home
            .ok_or_else(|| anyhow!("home directory unavailable for {}", path.display()))?;
        Ok(home.join(suffix))
    } else {
        Ok(path.to_path_buf())
    }
}

fn normalize_path(path: &Path) -> PathBuf {
    crate::store::canonicalize_with_missing_tail(path).unwrap_or_else(|_| path.to_path_buf())
}

fn discover_checkouts(
    sqlite: &SqliteStore,
    user_home: Option<&Path>,
) -> anyhow::Result<CheckoutInventory> {
    let registered_repos = sqlite.repository_paths()?;
    let live_workspaces = sqlite.live_workspaces()?;
    let lf_home = sqlite.home_dir()?;

    let mut repositories = BTreeSet::new();
    let mut extra_checkouts = BTreeSet::new();
    let mut unknown = Vec::new();

    for repo in &registered_repos {
        register_candidate(
            repo,
            true,
            &mut repositories,
            &mut extra_checkouts,
            &mut unknown,
        );
    }

    let (configured_repo_root, configured_workspaces_dir) =
        match crate::config::placement::global_settings_at(&lf_home) {
            Ok(config) => (config.repo_root, config.workspaces_dir),
            Err(error) => {
                unknown.push(format!(
                    "could not read global settings at {}: {error:#}",
                    lf_home.display()
                ));
                (None, None)
            }
        };

    let mut repo_roots = BTreeSet::new();
    if let Some(root) = configured_repo_root {
        match expand_with_home(&root, user_home) {
            Ok(path) => {
                repo_roots.insert(normalize_path(&path));
            }
            Err(error) => unknown.push(format!("{error:#}")),
        }
    }
    if let Some(home) = user_home {
        repo_roots.insert(normalize_path(&home.join("src")));
    }

    let mut workspace_roots = BTreeSet::new();
    if let Some(root) = configured_workspaces_dir {
        match expand_with_home(&root, user_home) {
            Ok(path) => {
                workspace_roots.insert(normalize_path(&path));
            }
            Err(error) => unknown.push(format!("{error:#}")),
        }
    }
    workspace_roots.insert(normalize_path(&lf_home.join("workspaces")));
    if let Some(home) = user_home {
        workspace_roots.insert(normalize_path(&home.join(".lf/workspaces")));
    }

    for root in &repo_roots {
        scan_repo_root(root, &mut repositories, &mut extra_checkouts, &mut unknown);
    }
    for root in &workspace_roots {
        scan_workspace_root(root, &mut repositories, &mut extra_checkouts, &mut unknown);
    }

    let mut missing_workspaces = Vec::new();
    for workspace in &live_workspaces {
        match workspace.path.try_exists() {
            Ok(true) => {
                register_candidate(
                    &workspace.path,
                    true,
                    &mut repositories,
                    &mut extra_checkouts,
                    &mut unknown,
                );
            }
            Ok(false) => missing_workspaces.push(workspace),
            Err(error) => {
                unknown.push(format!(
                    "{} could not inspect live Workspace: {error}",
                    workspace.path.display()
                ));
            }
        }
    }

    let mut inspected_repositories = BTreeSet::new();
    let mut prunable_paths = BTreeSet::new();
    let mut seen_checkouts = BTreeSet::new();
    let mut checkouts = Vec::new();

    for repo in &repositories {
        let worktrees = match git_worktree_list(repo) {
            Ok(worktrees) => worktrees,
            Err(error) => {
                unknown.push(format!(
                    "{} git worktree list failed: {error}",
                    repo.display()
                ));
                continue;
            }
        };
        inspected_repositories.insert(repo.clone());
        let legacy_ready = legacy_ready_path(&worktrees);
        for wt in worktrees {
            if wt.bare {
                continue;
            }
            if wt.branch.is_none()
                && (wt.path.file_name() == Some(OsStr::new(".ready"))
                    || legacy_ready.as_deref() == Some(wt.path.as_path()))
            {
                continue;
            }
            if wt.prunable {
                prunable_paths.insert(normalize_path(&wt.path));
                unknown.push(format!("{} prunable worktree", wt.path.display()));
                continue;
            }
            match wt.path.join(".git").try_exists() {
                Ok(true) => {}
                Ok(false) => {
                    prunable_paths.insert(normalize_path(&wt.path));
                    unknown.push(format!("{} missing worktree", wt.path.display()));
                    continue;
                }
                Err(error) => {
                    prunable_paths.insert(normalize_path(&wt.path));
                    unknown.push(format!(
                        "{} could not inspect worktree: {error}",
                        wt.path.display()
                    ));
                    continue;
                }
            }
            let canonical = match wt.path.canonicalize() {
                Ok(path) => path,
                Err(error) => {
                    unknown.push(format!(
                        "{} could not resolve worktree path: {error}",
                        wt.path.display()
                    ));
                    continue;
                }
            };
            if seen_checkouts.insert(canonical.clone()) {
                checkouts.push(DiscoveredCheckout {
                    repo: Some(repo.clone()),
                    path: canonical,
                    branch: wt.branch,
                });
            }
        }
    }

    for extra in extra_checkouts {
        if !seen_checkouts.insert(extra.clone()) {
            continue;
        }
        let repo = git_common_dir_for_holdings(&extra)
            .ok()
            .and_then(|common| main_repo_from_common_dir(&common).ok());
        let branch = crate::git::current_branch(&extra).ok().flatten();
        checkouts.push(DiscoveredCheckout {
            repo,
            path: extra,
            branch,
        });
    }

    for workspace in missing_workspaces {
        let normalized = normalize_path(&workspace.path);
        if prunable_paths.contains(&normalized) {
            continue;
        }
        let repo_inspected = sqlite
            .repository_path(&workspace.repo_id)?
            .map(|path| normalize_path(Path::new(&path)))
            .is_some_and(|repo| inspected_repositories.contains(&repo));
        let cleanly_retired = if repo_inspected {
            match workspace.work_id.as_ref() {
                Some(task) => {
                    if sqlite.task_move_in_flight(task)?.is_some() {
                        false
                    } else {
                        let (here, ownership) = sqlite.saved_task_ownership(task)?;
                        ownership.owner_elsewhere(&here).is_some()
                            || sqlite.task(task)?.is_some_and(|t| t.completed_at.is_some())
                    }
                }
                None => false,
            }
        } else {
            false
        };
        if !cleanly_retired {
            unknown.push(format!(
                "{} missing live Workspace",
                workspace.path.display()
            ));
        }
    }

    Ok(CheckoutInventory {
        inspected_repositories,
        checkouts,
        unknown,
    })
}

fn is_dir_entry(path: &Path, unknown: &mut Vec<String>) -> bool {
    match std::fs::metadata(path) {
        Ok(meta) => meta.is_dir(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => {
            unknown.push(format!(
                "{} could not inspect directory: {error}",
                path.display()
            ));
            false
        }
    }
}

fn scan_repo_root(
    root: &Path,
    repositories: &mut BTreeSet<PathBuf>,
    extra_checkouts: &mut BTreeSet<PathBuf>,
    unknown: &mut Vec<String>,
) {
    match root.try_exists() {
        Ok(false) => return,
        Ok(true) => {}
        Err(error) => {
            unknown.push(format!(
                "{} could not inspect root: {error}",
                root.display()
            ));
            return;
        }
    }
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) => {
            unknown.push(format!(
                "{} could not read directory: {error}",
                root.display()
            ));
            return;
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                unknown.push(format!(
                    "{} could not read directory entry: {error}",
                    root.display()
                ));
                continue;
            }
        };
        let path = entry.path();
        if is_dir_entry(&path, unknown) {
            register_candidate(&path, false, repositories, extra_checkouts, unknown);
        }
    }
}

fn scan_workspace_root(
    root: &Path,
    repositories: &mut BTreeSet<PathBuf>,
    extra_checkouts: &mut BTreeSet<PathBuf>,
    unknown: &mut Vec<String>,
) {
    match root.try_exists() {
        Ok(false) => return,
        Ok(true) => {}
        Err(error) => {
            unknown.push(format!(
                "{} could not inspect root: {error}",
                root.display()
            ));
            return;
        }
    }
    let slots = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) => {
            unknown.push(format!(
                "{} could not read directory: {error}",
                root.display()
            ));
            return;
        }
    };
    for slot_entry in slots {
        let slot_entry = match slot_entry {
            Ok(entry) => entry,
            Err(error) => {
                unknown.push(format!(
                    "{} could not read directory entry: {error}",
                    root.display()
                ));
                continue;
            }
        };
        let slot = slot_entry.path();
        if !is_dir_entry(&slot, unknown) {
            continue;
        }
        if register_candidate(&slot, false, repositories, extra_checkouts, unknown) {
            continue;
        }
        let children = match std::fs::read_dir(&slot) {
            Ok(entries) => entries,
            Err(error) => {
                unknown.push(format!(
                    "{} could not read directory: {error}",
                    slot.display()
                ));
                continue;
            }
        };
        for child_entry in children {
            let child_entry = match child_entry {
                Ok(entry) => entry,
                Err(error) => {
                    unknown.push(format!(
                        "{} could not read directory entry: {error}",
                        slot.display()
                    ));
                    continue;
                }
            };
            let child = child_entry.path();
            if !is_dir_entry(&child, unknown) {
                continue;
            }
            if child.file_name() == Some(OsStr::new(".ready")) && !is_named_branch_checkout(&child)
            {
                // Skip detached or initializing `.ready` warm caches.
                continue;
            }
            register_candidate(&child, false, repositories, extra_checkouts, unknown);
        }
    }
}

fn is_named_branch_checkout(path: &Path) -> bool {
    Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["symbolic-ref", "-q", "HEAD"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn register_candidate(
    path: &Path,
    registered: bool,
    repositories: &mut BTreeSet<PathBuf>,
    extra_checkouts: &mut BTreeSet<PathBuf>,
    unknown: &mut Vec<String>,
) -> bool {
    let dot_git = path.join(".git");
    match std::fs::symlink_metadata(&dot_git) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if registered {
                unknown.push(format!(
                    "{} missing or unreadable git checkout",
                    path.display()
                ));
            }
            return false;
        }
        Err(error) => {
            unknown.push(format!(
                "{} could not inspect .git: {error}",
                path.display()
            ));
            return true;
        }
    }
    let meta = match std::fs::metadata(&dot_git) {
        Ok(meta) => meta,
        Err(error) => {
            unknown.push(format!(
                "{} could not inspect .git: {error}",
                path.display()
            ));
            return true;
        }
    };
    let canonical = match path.canonicalize() {
        Ok(canonical) => canonical,
        Err(error) => {
            unknown.push(format!(
                "{} could not resolve checkout path: {error}",
                path.display()
            ));
            return true;
        }
    };
    if meta.is_dir() {
        repositories.insert(canonical);
    } else if meta.is_file() {
        match git_common_dir_for_holdings(&canonical)
            .and_then(|common| main_repo_from_common_dir(&common))
        {
            Ok(main_repo) => {
                repositories.insert(main_repo);
                extra_checkouts.insert(canonical);
            }
            Err(error) => {
                unknown.push(format!(
                    "{} could not resolve git repository: {error}",
                    path.display()
                ));
            }
        }
    } else {
        unknown.push(format!("{} unsupported .git entry", path.display()));
    }
    true
}

fn git_common_dir_for_holdings(path: &Path) -> Result<PathBuf, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .stdin(Stdio::null())
        .output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(stderr_summary(&output.stderr, output.status));
    }
    let bytes = output.stdout.strip_suffix(b"\n").unwrap_or(&output.stdout);
    let common_dir = PathBuf::from(OsStr::from_bytes(bytes));
    if !common_dir.is_absolute() {
        return Err(format!(
            "git reported non-absolute common dir {}",
            common_dir.display()
        ));
    }
    Ok(common_dir)
}

fn main_repo_from_common_dir(common_dir: &Path) -> Result<PathBuf, String> {
    let candidate = if common_dir.file_name() == Some(OsStr::new(".git")) {
        common_dir.parent().unwrap_or(common_dir)
    } else {
        common_dir
    };
    candidate
        .canonicalize()
        .map_err(|error| format!("{}: {error}", candidate.display()))
}

fn git_worktree_list(repo: &Path) -> Result<Vec<GitWorktree>, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["worktree", "list", "--porcelain", "-z"])
        .stdin(Stdio::null())
        .output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(stderr_summary(&output.stderr, output.status));
    }
    Ok(parse_worktree_list(&output.stdout))
}

fn parse_worktree_list(bytes: &[u8]) -> Vec<GitWorktree> {
    let mut worktrees = Vec::new();
    let mut current: Option<GitWorktree> = None;
    for field in bytes.split(|&b| b == 0) {
        if field.is_empty() {
            if let Some(wt) = current.take() {
                worktrees.push(wt);
            }
            continue;
        }
        if let Some(path) = field.strip_prefix(b"worktree ") {
            if let Some(wt) = current.take() {
                worktrees.push(wt);
            }
            current = Some(GitWorktree {
                path: PathBuf::from(OsStr::from_bytes(path)),
                branch: None,
                bare: false,
                prunable: false,
            });
        } else if let Some(wt) = current.as_mut() {
            if let Some(reference) = field.strip_prefix(b"branch ") {
                let reference = String::from_utf8_lossy(reference);
                let branch = reference
                    .strip_prefix("refs/heads/")
                    .unwrap_or(&reference)
                    .to_owned();
                wt.branch = Some(branch);
            } else if field == b"bare" {
                wt.bare = true;
            } else if field == b"prunable" || field.starts_with(b"prunable ") {
                wt.prunable = true;
            }
        }
    }
    if let Some(wt) = current {
        worktrees.push(wt);
    }
    worktrees
}

fn legacy_ready_path(worktrees: &[GitWorktree]) -> Option<PathBuf> {
    let main = &worktrees.first()?.path;
    let mut parents = worktrees
        .iter()
        .filter(|wt| &wt.path != main && wt.branch.is_some() && wt.path.is_dir())
        .filter_map(|wt| wt.path.parent());
    if let (Some(first), Some(second)) = (parents.next(), parents.next()) {
        if first == second && Some(first) != main.parent() && parents.all(|p| p == first) {
            return Some(first.join("ready"));
        }
    }
    let repo_name = main.file_name().and_then(|n| n.to_str()).unwrap_or("repo");
    Some(
        main.parent()
            .unwrap_or(main)
            .join(format!("{repo_name}.ready")),
    )
}

// ---------------------------------------------------------------------------
// Per-checkout & per-repository git checks
// ---------------------------------------------------------------------------

fn inspect_checkout_status(path: &Path, unpushed: &mut Vec<String>, unknown: &mut Vec<String>) {
    let output = match Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["status", "--porcelain=v1", "-z", "--untracked-files=normal"])
        .stdin(Stdio::null())
        .output()
    {
        Ok(output) => output,
        Err(error) => {
            unknown.push(format!("{} git status failed: {error}", path.display()));
            return;
        }
    };
    if !output.status.success() {
        unknown.push(format!(
            "{} git status failed: {}",
            path.display(),
            stderr_summary(&output.stderr, output.status)
        ));
        return;
    }
    let (dirty, untracked) = match parse_status_z(&output.stdout) {
        Ok(flags) => flags,
        Err(error) => {
            unknown.push(format!(
                "{} git status output invalid: {error}",
                path.display()
            ));
            return;
        }
    };
    if dirty {
        unpushed.push(format!("{} uncommitted changes", path.display()));
    }
    if untracked {
        unpushed.push(format!("{} untracked files", path.display()));
    }
}

fn parse_status_z(bytes: &[u8]) -> Result<(bool, bool), &'static str> {
    let mut dirty = false;
    let mut untracked = false;
    let mut entries = bytes.split(|&b| b == 0);
    while let Some(entry) = entries.next() {
        if entry.is_empty() {
            continue;
        }
        if entry.len() < 3 {
            return Err("truncated porcelain status entry");
        }
        let x = entry[0];
        let y = entry[1];
        if matches!(x, b'R' | b'C') || matches!(y, b'R' | b'C') {
            // Rename/copy emits a second NUL-terminated original path.
            let _ = entries.next();
        }
        if x == b'?' && y == b'?' {
            untracked = true;
        } else if x == b'!' && y == b'!' {
            continue;
        } else {
            dirty = true;
        }
    }
    Ok((dirty, untracked))
}

fn inspect_checkout_head(
    path: &Path,
    unpushed: &mut Vec<String>,
    unknown: &mut Vec<String>,
) -> Option<String> {
    let head = match Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["rev-parse", "--verify", "-q", "HEAD"])
        .stdin(Stdio::null())
        .output()
    {
        Ok(output) => output,
        Err(error) => {
            unknown.push(format!(
                "{} could not resolve HEAD: {error}",
                path.display()
            ));
            return None;
        }
    };
    if !head.status.success() {
        if is_unborn_head(path) {
            return None;
        }
        unknown.push(format!(
            "{} could not resolve HEAD: {}",
            path.display(),
            stderr_summary(&head.stderr, head.status)
        ));
        return None;
    }
    let sha = String::from_utf8_lossy(&head.stdout).trim().to_owned();
    if sha.is_empty() {
        unknown.push(format!("{} empty HEAD revision", path.display()));
        return None;
    }
    match count_rev_list(path, &["HEAD", "--not", "--remotes"]) {
        Ok(0) => {}
        Ok(count) => unpushed.push(format!(
            "{} {count} commit(s) not on a remote",
            path.display()
        )),
        Err(error) => unknown.push(format!("{} git rev-list failed: {error}", path.display())),
    }
    Some(sha)
}

fn is_unborn_head(path: &Path) -> bool {
    let Ok(symref) = Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["symbolic-ref", "-q", "HEAD"])
        .stdin(Stdio::null())
        .output()
    else {
        return false;
    };
    if !symref.status.success() {
        return false;
    }
    let target = String::from_utf8_lossy(&symref.stdout).trim().to_owned();
    if target.is_empty() {
        return false;
    }
    Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["show-ref", "--verify", "-q", &target])
        .stdin(Stdio::null())
        .output()
        .is_ok_and(|output| output.status.code() == Some(1))
}

fn inspect_repo_branches(
    repo: &Path,
    checked_out_heads: Option<&BTreeSet<String>>,
    unpushed: &mut Vec<String>,
    unknown: &mut Vec<String>,
) {
    let mut args: Vec<&str> = vec!["--branches", "--not", "--remotes"];
    if let Some(heads) = checked_out_heads {
        args.extend(heads.iter().map(String::as_str));
    }
    match count_rev_list(repo, &args) {
        Ok(0) => {}
        Ok(count) => unpushed.push(format!(
            "{} {count} commit(s) on local branch(es) not on a remote",
            repo.display()
        )),
        Err(error) => unknown.push(format!(
            "{} could not check local branches: {error}",
            repo.display()
        )),
    }
}

fn inspect_repo_stashes(repo: &Path, unpushed: &mut Vec<String>, unknown: &mut Vec<String>) {
    let check = match Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["show-ref", "--verify", "-q", "refs/stash"])
        .stdin(Stdio::null())
        .output()
    {
        Ok(output) => output,
        Err(error) => {
            unknown.push(format!(
                "{} could not check refs/stash: {error}",
                repo.display()
            ));
            return;
        }
    };
    match check.status.code() {
        Some(1) => return,
        Some(0) => {}
        _ => {
            unknown.push(format!(
                "{} could not check refs/stash: {}",
                repo.display(),
                stderr_summary(&check.stderr, check.status)
            ));
            return;
        }
    }
    match count_rev_list(repo, &["--walk-reflogs", "refs/stash"]) {
        Ok(count) => {
            let count = count.max(1);
            unpushed.push(format!("{} {count} stash(es)", repo.display()));
        }
        Err(error) => unknown.push(format!(
            "{} could not check stashes: {error}",
            repo.display()
        )),
    }
}

fn inspect_repo_pruned(repo: &Path, unpushed: &mut Vec<String>, unknown: &mut Vec<String>) {
    match count_rev_list(repo, &["--glob=refs/lf/pruned/*", "--not", "--remotes"]) {
        Ok(0) => {}
        Ok(count) => unpushed.push(format!(
            "{} {count} commit(s) saved under refs/lf/pruned/",
            repo.display()
        )),
        Err(error) => unknown.push(format!(
            "{} could not check refs/lf/pruned/: {error}",
            repo.display()
        )),
    }
}

fn count_rev_list(repo: &Path, rev_args: &[&str]) -> Result<usize, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .arg("rev-list")
        .arg("--count")
        .args(rev_args)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(stderr_summary(&output.stderr, output.status));
    }
    String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse::<usize>()
        .map_err(|error| format!("invalid commit count: {error}"))
}

fn stderr_summary(stderr: &[u8], status: std::process::ExitStatus) -> String {
    let text = String::from_utf8_lossy(stderr);
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| status.to_string())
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

    fn git(dir: &std::path::Path, args: &[&str]) -> String {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_AUTHOR_NAME", "Fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture@example.com")
            .env("GIT_COMMITTER_NAME", "Fixture")
            .env("GIT_COMMITTER_EMAIL", "fixture@example.com")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?} in {} failed: {}",
            dir.display(),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    struct RepoFixture {
        _root: tempfile::TempDir,
        home: std::path::PathBuf,
        store: SqliteStore,
        repo: std::path::PathBuf,
        repo_id: loopflow_model::durable::RepositoryId,
        worktree: std::path::PathBuf,
    }

    fn repo_with_linked_worktree() -> RepoFixture {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let lf_home = home.join(".lf");
        let origin = root.path().join("origin.git");
        let repo = home.join("src/app");
        let worktree = lf_home.join("workspaces/app-slot/loo-570");
        std::fs::create_dir_all(&lf_home).unwrap();
        std::fs::create_dir_all(repo.parent().unwrap()).unwrap();
        std::fs::create_dir_all(worktree.parent().unwrap()).unwrap();

        std::process::Command::new("git")
            .args(["init", "--bare", "-b", "main"])
            .arg(&origin)
            .status()
            .unwrap();
        std::process::Command::new("git")
            .args(["clone"])
            .arg(&origin)
            .arg(&repo)
            .status()
            .unwrap();
        std::fs::write(repo.join("README.md"), "hello\n").unwrap();
        git(&repo, &["add", "README.md"]);
        git(&repo, &["commit", "-m", "init"]);
        git(&repo, &["push", "-u", "origin", "main"]);
        git(
            &repo,
            &[
                "worktree",
                "add",
                "-b",
                "feature/loo-570",
                worktree.to_str().unwrap(),
            ],
        );
        git(&worktree, &["push", "-u", "origin", "feature/loo-570"]);

        let store = crate::store::opening::open_ephemeral(&lf_home.join("loopflow.db")).unwrap();
        let canonical_repo = repo.canonicalize().unwrap();
        let canonical_wt = worktree.canonicalize().unwrap();
        let repo_id = loopflow_model::durable::RepositoryId::new();
        let inputs = store
            .repository_registration(&canonical_repo.to_string_lossy())
            .unwrap();
        assert!(store
            .register_repository(
                &canonical_repo.to_string_lossy(),
                &inputs,
                &repo_id,
                true,
                None,
            )
            .unwrap());

        RepoFixture {
            _root: root,
            home,
            store,
            repo: canonical_repo,
            repo_id,
            worktree: canonical_wt,
        }
    }

    #[test]
    fn clean_linked_checkout_ignores_scratch_lf_refs_and_detached_ready_cache() {
        let fx = repo_with_linked_worktree();
        // Exclude `.lf/scratch/` the same way Loopflow excludes checkout notes.
        crate::git::exclude(&fx.repo, ".lf/scratch/").unwrap();
        std::fs::create_dir_all(fx.worktree.join(".lf/scratch")).unwrap();
        std::fs::write(fx.worktree.join(".lf/scratch/plan.md"), "notes\n").unwrap();

        // Write an unpushed internal `refs/lf/scratch/*` commit (orphan/local commit).
        let tree = git(&fx.repo, &["rev-parse", "HEAD^{tree}"]);
        let lf_commit = git(
            &fx.repo,
            &["commit-tree", &tree, "-m", "internal scratch snapshot"],
        );
        git(
            &fx.repo,
            &["update-ref", "refs/lf/scratch/loo-570", &lf_commit],
        );

        // Add a detached `.ready` warm checkout under workspaces.
        let ready = fx.worktree.with_file_name(".ready");
        git(
            &fx.repo,
            &[
                "worktree",
                "add",
                "--detach",
                ready.to_str().unwrap(),
                "origin/main",
            ],
        );
        // Add a plain non-git directory beside the repo and workspaces.
        std::fs::create_dir_all(fx.home.join("src/notes-only")).unwrap();

        let holdings = super::local_holdings_with_home(&fx.store, Some(&fx.home)).unwrap();
        assert_eq!(holdings.live_processes, 0);
        assert!(holdings.unpushed.is_empty(), "{holdings:?}");
        assert!(holdings.unknown.is_empty(), "{holdings:?}");

        // Shared inventory also exports `.lf/scratch/` from the discovered linked checkout.
        let exported = super::checkout_scratch_with_home(&fx.store, Some(&fx.home)).unwrap();
        assert_eq!(exported.len(), 1);
        assert_eq!(exported[0].branch, "feature/loo-570");
    }

    #[test]
    fn linked_checkout_dirty_untracked_commits_branches_and_stashes_are_detected() {
        // 1. Dirty tracked edit in linked checkout (main clone stays clean).
        let fx = repo_with_linked_worktree();
        std::fs::write(fx.worktree.join("README.md"), "edited\n").unwrap();
        let holdings = super::local_holdings_with_home(&fx.store, Some(&fx.home)).unwrap();
        assert!(
            holdings
                .unpushed
                .iter()
                .any(|item| item.contains("loo-570") && item.contains("uncommitted changes")),
            "{holdings:?}"
        );
        assert!(holdings.unknown.is_empty(), "{holdings:?}");

        // 2. Untracked file in linked checkout, even with status.showUntrackedFiles=no.
        git(&fx.worktree, &["checkout", "--", "README.md"]);
        git(&fx.repo, &["config", "status.showUntrackedFiles", "no"]);
        std::fs::write(fx.worktree.join("new.txt"), "draft\n").unwrap();
        let holdings = super::local_holdings_with_home(&fx.store, Some(&fx.home)).unwrap();
        assert!(
            holdings
                .unpushed
                .iter()
                .any(|item| item.contains("loo-570") && item.contains("untracked files")),
            "{holdings:?}"
        );

        // 3. Clean linked checkout with a local-only commit on a branch.
        git(&fx.worktree, &["add", "new.txt"]);
        git(&fx.worktree, &["commit", "-m", "local only"]);
        let holdings = super::local_holdings_with_home(&fx.store, Some(&fx.home)).unwrap();
        assert!(
            holdings.unpushed.iter().any(
                |item| item.contains("loo-570") && item.contains("1 commit(s) not on a remote")
            ),
            "{holdings:?}"
        );

        // 4. Clean linked checkout on detached HEAD with a local-only commit.
        let sha = git(&fx.worktree, &["rev-parse", "HEAD"]);
        git(&fx.worktree, &["checkout", "--detach", &sha]);
        git(&fx.repo, &["branch", "-D", "feature/loo-570"]);
        let holdings = super::local_holdings_with_home(&fx.store, Some(&fx.home)).unwrap();
        assert!(
            holdings.unpushed.iter().any(
                |item| item.contains("loo-570") && item.contains("1 commit(s) not on a remote")
            ),
            "{holdings:?}"
        );

        // 5. Unchecked-out local branch with local-only commit.
        git(&fx.repo, &["branch", "unpushed-branch", &sha]);
        git(&fx.worktree, &["checkout", "--detach", "origin/main"]);
        let holdings = super::local_holdings_with_home(&fx.store, Some(&fx.home)).unwrap();
        assert!(
            holdings
                .unpushed
                .iter()
                .any(|item| item.contains("1 commit(s) on local branch(es) not on a remote")),
            "{holdings:?}"
        );
        git(&fx.repo, &["branch", "-D", "unpushed-branch"]);

        // 6. Git stash entry (refs/stash).
        std::fs::write(fx.worktree.join("README.md"), "stashed\n").unwrap();
        git(&fx.worktree, &["stash", "push", "-m", "saved edits"]);
        let holdings = super::local_holdings_with_home(&fx.store, Some(&fx.home)).unwrap();
        assert!(
            holdings
                .unpushed
                .iter()
                .any(|item| item.contains("1 stash(es)")),
            "{holdings:?}"
        );
    }

    #[test]
    fn departed_pruned_workspace_is_clean_while_prunable_and_active_vanished_are_unknown() {
        let fx = repo_with_linked_worktree();
        let head = git(&fx.worktree, &["rev-parse", "HEAD"]);
        let now = time::OffsetDateTime::now_utc();
        let task = loopflow_model::durable::TaskId::new();
        fx.store
            .seed_unplaced_task(&loopflow_storage::work::task::Task {
                parent_task_id: None,
                id: task.clone(),
                revision: 0,
                identifier: "LOO-570".into(),
                title: "Departed task".into(),
                description: String::new(),
                rank: 0,
                assignee: None,
                due_date: None,
                state: None,
                completed_at: None,
                tracker_id: None,
                tracker_synced_at: None,
                tracker_writeback: loopflow_storage::work::task::LinearWritebackState::Current,
                wave_id: None,
                repository_id: fx.repo_id.clone(),
                project_id: None,
                worktree: None,
                workspace_slug: String::new(),
                branch: "feature/loo-570".into(),
                base_commit: head.clone(),
                parent_pr_id: None,
                created_at: now,
                updated_at: now,
                observation: loopflow_storage::work::task::Observation::NotRequired,
            });
        crate::store::ownership::claim_task(&fx.store, &task).unwrap();
        let ws = fx
            .store
            .reserve_workspace(
                &fx.repo_id,
                &fx.worktree,
                "feature/loo-570",
                &head,
                "loo-570",
                None,
            )
            .unwrap();
        fx.store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE workspaces SET work_id=?1 WHERE id=?2",
                rusqlite::params![task.as_str(), ws.id.as_str()],
            )
            .unwrap();

        // Remove worktree cleanly while Task is still owned on this rental -> unknown!
        git(
            &fx.repo,
            &["worktree", "remove", fx.worktree.to_str().unwrap()],
        );
        let holdings = super::local_holdings_with_home(&fx.store, Some(&fx.home)).unwrap();
        assert!(
            holdings
                .unknown
                .iter()
                .any(|item| item.contains("loo-570") && item.contains("missing live Workspace")),
            "{holdings:?}"
        );

        // Move Task to another Machine -> departed pruned Workspace is clean!
        let peer = MachineId::new();
        crate::store::machines::add_machine(&fx.store, &peer, "ssh://peer", "peer").unwrap();
        crate::store::ownership::move_claim(&fx.store, &task, &peer).unwrap();
        let holdings = super::local_holdings_with_home(&fx.store, Some(&fx.home)).unwrap();
        assert!(holdings.unpushed.is_empty(), "{holdings:?}");
        assert!(holdings.unknown.is_empty(), "{holdings:?}");

        // Delete a worktree directory directly (leaving it prunable in Git) -> unknown!
        let second = fx.worktree.with_file_name("loo-571");
        git(
            &fx.repo,
            &[
                "worktree",
                "add",
                "-b",
                "feature/loo-571",
                second.to_str().unwrap(),
            ],
        );
        std::fs::remove_dir_all(&second).unwrap();
        let holdings = super::local_holdings_with_home(&fx.store, Some(&fx.home)).unwrap();
        assert!(
            holdings
                .unknown
                .iter()
                .any(|item| item.contains("loo-571") && item.contains("prunable worktree")),
            "{holdings:?}"
        );
    }

    #[test]
    fn completed_task_with_removed_worktree_returns_clean() {
        let fx = repo_with_linked_worktree();
        let head = git(&fx.worktree, &["rev-parse", "HEAD"]);
        let now = time::OffsetDateTime::now_utc();
        let task = loopflow_model::durable::TaskId::new();
        fx.store
            .seed_unplaced_task(&loopflow_storage::work::task::Task {
                parent_task_id: None,
                id: task.clone(),
                revision: 0,
                identifier: "LOO-572".into(),
                title: "Completed task".into(),
                description: String::new(),
                rank: 0,
                assignee: None,
                due_date: None,
                state: Some("completed".into()),
                completed_at: Some("2026-12-15T15:00:00Z".into()),
                tracker_id: None,
                tracker_synced_at: None,
                tracker_writeback: loopflow_storage::work::task::LinearWritebackState::Current,
                wave_id: None,
                repository_id: fx.repo_id.clone(),
                project_id: None,
                worktree: None,
                workspace_slug: String::new(),
                branch: "feature/loo-570".into(),
                base_commit: head.clone(),
                parent_pr_id: None,
                created_at: now,
                updated_at: now,
                observation: loopflow_storage::work::task::Observation::NotRequired,
            });
        crate::store::ownership::claim_task(&fx.store, &task).unwrap();
        let ws = fx
            .store
            .reserve_workspace(
                &fx.repo_id,
                &fx.worktree,
                "feature/loo-570",
                &head,
                "loo-570",
                None,
            )
            .unwrap();
        fx.store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE workspaces SET work_id=?1 WHERE id=?2",
                rusqlite::params![task.as_str(), ws.id.as_str()],
            )
            .unwrap();
        assert!(fx
            .store
            .task(&task)
            .unwrap()
            .unwrap()
            .completed_at
            .is_some());

        // `lf wt prune` removes the worktree cleanly while leaving `workspaces.ended_at IS NULL` on owned rows.
        git(
            &fx.repo,
            &["worktree", "remove", fx.worktree.to_str().unwrap()],
        );
        let holdings = super::local_holdings_with_home(&fx.store, Some(&fx.home)).unwrap();
        assert!(holdings.unpushed.is_empty(), "{holdings:?}");
        assert!(holdings.unknown.is_empty(), "{holdings:?}");
    }

    #[test]
    fn depth_one_checkout_with_git_submodule_under_workspaces_dir_returns_clean() {
        let fx = repo_with_linked_worktree();
        let sub_origin = fx._root.path().join("sub-origin.git");
        let sub_seed = fx._root.path().join("sub-seed");
        let depth_one = fx.home.join(".lf/workspaces/depth-one-checkout");
        let depth_one_origin = fx._root.path().join("depth-one-origin.git");

        std::process::Command::new("git")
            .args(["init", "--bare", "-b", "main"])
            .arg(&sub_origin)
            .status()
            .unwrap();
        std::process::Command::new("git")
            .args(["clone"])
            .arg(&sub_origin)
            .arg(&sub_seed)
            .status()
            .unwrap();
        std::fs::write(sub_seed.join("lib.txt"), "sub\n").unwrap();
        git(&sub_seed, &["add", "lib.txt"]);
        git(&sub_seed, &["commit", "-m", "init submodule"]);
        git(&sub_seed, &["push", "-u", "origin", "main"]);

        std::process::Command::new("git")
            .args(["init", "--bare", "-b", "main"])
            .arg(&depth_one_origin)
            .status()
            .unwrap();
        std::process::Command::new("git")
            .args(["clone"])
            .arg(&depth_one_origin)
            .arg(&depth_one)
            .status()
            .unwrap();
        std::fs::write(depth_one.join("README.md"), "top\n").unwrap();
        git(&depth_one, &["add", "README.md"]);
        git(&depth_one, &["commit", "-m", "init top"]);
        git(
            &depth_one,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                sub_origin.to_str().unwrap(),
                "vendor-sub",
            ],
        );
        git(&depth_one, &["commit", "-m", "add submodule"]);
        git(&depth_one, &["push", "-u", "origin", "main"]);

        let holdings = super::local_holdings_with_home(&fx.store, Some(&fx.home)).unwrap();
        assert!(holdings.unpushed.is_empty(), "{holdings:?}");
        assert!(holdings.unknown.is_empty(), "{holdings:?}");
    }

    #[test]
    fn refs_lf_pruned_commits_refuse_give_back_while_scratch_and_turns_stay_clean() {
        let fx = repo_with_linked_worktree();
        let tree = git(&fx.repo, &["rev-parse", "HEAD^{tree}"]);
        let scratch_commit = git(&fx.repo, &["commit-tree", &tree, "-m", "scratch snapshot"]);
        let turn_commit = git(&fx.repo, &["commit-tree", &tree, "-m", "turn snapshot"]);
        git(
            &fx.repo,
            &["update-ref", "refs/lf/scratch/loo-570", &scratch_commit],
        );
        git(
            &fx.repo,
            &["update-ref", "refs/lf/turns/loo-570/1", &turn_commit],
        );

        let holdings = super::local_holdings_with_home(&fx.store, Some(&fx.home)).unwrap();
        assert!(holdings.unpushed.is_empty(), "{holdings:?}");
        assert!(holdings.unknown.is_empty(), "{holdings:?}");

        // A `refs/lf/pruned/*` ref pointing at a local-only commit saved by `lf wt prune`
        // must refuse unforced give-back.
        let head = git(&fx.repo, &["rev-parse", "HEAD"]);
        let pruned_commit = git(
            &fx.repo,
            &["commit-tree", &tree, "-p", &head, "-m", "pruned local work"],
        );
        let short = &pruned_commit[..12];
        git(
            &fx.repo,
            &[
                "update-ref",
                &format!("refs/lf/pruned/feature/old-work/{short}"),
                &pruned_commit,
            ],
        );

        let holdings = super::local_holdings_with_home(&fx.store, Some(&fx.home)).unwrap();
        assert!(
            holdings
                .unpushed
                .iter()
                .any(|item| item.contains("1 commit(s) saved under refs/lf/pruned/")),
            "{holdings:?}"
        );
        assert!(holdings.unknown.is_empty(), "{holdings:?}");
    }

    #[test]
    fn broken_git_and_unreadable_directories_record_unknown_inventory() {
        use std::os::unix::fs::PermissionsExt;

        let fx = repo_with_linked_worktree();
        // Corrupt `.git` pointer inside workspaces_dir.
        let broken = fx.home.join(".lf/workspaces/app-slot/broken-wt");
        std::fs::create_dir_all(&broken).unwrap();
        std::fs::write(broken.join(".git"), "gitdir: /nonexistent/path\n").unwrap();

        // Unreadable directory under ~/src.
        let locked = fx.home.join("src/locked-dir");
        std::fs::create_dir_all(&locked).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();

        let holdings = super::local_holdings_with_home(&fx.store, Some(&fx.home)).unwrap();

        // Restore permissions before asserting so tempdir cleanup always succeeds.
        let _ = std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755));

        assert!(
            holdings
                .unknown
                .iter()
                .any(|item| item.contains("broken-wt")),
            "{holdings:?}"
        );
        assert!(
            holdings
                .unknown
                .iter()
                .any(|item| item.contains("locked-dir")),
            "{holdings:?}"
        );
    }

    #[test]
    fn live_processes_count_non_claude_and_reserved_agents_and_skip_dead_owners() {
        let fx = repo_with_linked_worktree();
        let pid = std::process::id();
        let started = crate::process::os_process::process_started_at(pid)
            .unwrap()
            .unwrap();

        // 1. Live non-Claude (`codex`) agent process.
        fx.store
            .test_session("codex-live", &crate::session_record::new_artifact_key());
        let codex_attachment = crate::process::attachment::claim_session_attachment(
            &fx.store,
            "codex-live",
            None,
            &fx.store.test_lf_process(),
        )
        .unwrap();
        fx.store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE agent_sessions SET provider='codex' WHERE id='codex-live'",
                [],
            )
            .unwrap();
        fx.store
            .record_agent_process_identity("codex-live", &codex_attachment, pid, started)
            .unwrap();

        // 2. Post-boot reserved mid-spawn agent with a live `lf` holder (agent_pid IS NULL).
        fx.store
            .test_session("reserved-live", &crate::session_record::new_artifact_key());
        let holder = fx.store.test_lf_process();
        crate::process::attachment::claim_session_attachment(
            &fx.store,
            "reserved-live",
            None,
            &holder,
        )
        .unwrap();
        fx.store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE agent_sessions SET attached_pid=?1, attached_os_started_at=?2 WHERE id='reserved-live'",
                rusqlite::params![pid, started],
            )
            .unwrap();

        // 3. Dead agent process (mismatched os_started_at).
        fx.store
            .test_session("dead-agent", &crate::session_record::new_artifact_key());
        let dead_attachment = crate::process::attachment::claim_session_attachment(
            &fx.store,
            "dead-agent",
            None,
            &fx.store.test_lf_process(),
        )
        .unwrap();
        fx.store
            .record_agent_process_identity("dead-agent", &dead_attachment, pid, started + 60)
            .unwrap();

        let holdings = super::local_holdings_with_home(&fx.store, Some(&fx.home)).unwrap();
        assert_eq!(holdings.live_processes, 2, "{holdings:?}");
        assert!(holdings.unknown.is_empty(), "{holdings:?}");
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
