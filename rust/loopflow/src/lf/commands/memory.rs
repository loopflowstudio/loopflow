use std::collections::{btree_map::Entry, BTreeMap};
use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{bail, Context, Result};
use clap::{ArgGroup, Args, Subcommand};
use loopflow_execution::ops::{memory, plan_carriers, planning_sync};
use loopflow_execution::read_stream::{self, Subscription, Transport, Watch};
use loopflow_execution::store::{SharedStore, Store};
use loopflow_model::durable::MemoryOwner;
use loopflow_model::id::LfSessionId;
use loopflow_storage::sqlite::plan_carriers::IncomingPlan;
use loopflow_storage::sqlite::work_memories::{
    MemoryEntry, MemoryList, MemoryRelation, MemorySaved,
};
use loopflow_storage::work::edit::MemoryText;
use serde::{Deserialize, Serialize};

#[derive(Debug, Args)]
pub struct TargetArgs {
    /// Select a Task by ID or issue identifier.
    #[arg(long, conflicts_with_all = ["wave", "repository"])]
    task: Option<String>,
    /// Select a Wave in this repository.
    #[arg(long, conflicts_with = "repository")]
    wave: Option<String>,
    /// Select the repository itself.
    #[arg(long)]
    repository: bool,
}

impl TargetArgs {
    fn target(&self) -> Target {
        Target::from_flags(self.task.as_deref(), self.wave.as_deref(), self.repository)
    }
}

/// Which Work owns or inherits the note. Ambient scope uses the calling Session in its checkout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(
    tag = "kind",
    content = "id",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Target {
    Ambient,
    Repository,
    Wave(String),
    Task(String),
}

impl Target {
    fn from_flags(task: Option<&str>, wave: Option<&str>, repository: bool) -> Self {
        if let Some(task) = task {
            Self::Task(task.into())
        } else if let Some(wave) = wave {
            Self::Wave(wave.into())
        } else if repository {
            Self::Repository
        } else {
            Self::Ambient
        }
    }

    pub fn flags(&self) -> Vec<String> {
        match self {
            Self::Ambient => vec![],
            Self::Repository => vec!["--repository".into()],
            Self::Wave(wave) => vec!["--wave".into(), wave.clone()],
            Self::Task(task) => vec!["--task".into(), task.clone()],
        }
    }

    async fn resolve(
        &self,
        store: &SharedStore,
        directory: &Path,
        repo: &str,
        caller: Option<&LfSessionId>,
    ) -> Result<MemoryOwner> {
        let (task, wave) = match self {
            Self::Ambient => (None, None),
            Self::Repository => return Ok(MemoryOwner::Repository),
            Self::Wave(wave) => (None, Some(wave.as_str())),
            Self::Task(task) => (Some(task.as_str()), None),
        };
        memory::select_owner(store, directory, repo, task, wave, caller).await
    }

    fn requires_store(&self) -> bool {
        matches!(self, Self::Wave(_) | Self::Task(_))
    }
}

/// The Work to receive the note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(
    tag = "kind",
    content = "id",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum PromotionDestination {
    Repository,
    Wave(String),
    Task(String),
}

impl PromotionDestination {
    pub fn flags(&self) -> Vec<String> {
        match self {
            Self::Repository => vec!["--to-repository".into()],
            Self::Wave(wave) => vec!["--to-wave".into(), wave.clone()],
            Self::Task(task) => vec!["--to-task".into(), task.clone()],
        }
    }

    async fn resolve(
        &self,
        store: &SharedStore,
        directory: &Path,
        repo: &str,
    ) -> Result<MemoryOwner> {
        match self {
            Self::Repository => Ok(MemoryOwner::Repository),
            Self::Wave(wave) => {
                memory::select_owner(store, directory, repo, None, Some(wave), None).await
            }
            Self::Task(task) => {
                memory::select_owner(store, directory, repo, Some(task), None, None).await
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListArgs {
    pub target: Target,
    pub local: bool,
    pub retired: bool,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub(crate) struct MemoryReading {
    /// The Work selected by this reading.
    owner: MemoryOwner,
    entries: Vec<MemoryRow>,
    unresolved: usize,
    waiting_for: Vec<String>,
    /// Names of the selected Work, note owners and promotion destinations, keyed by ID.
    owners: BTreeMap<String, String>,
    /// Notices about the repository's incoming plan checks.
    incoming_notices: Vec<&'static str>,
    /// The repository's Git and hub delivery status, if a store exists.
    plan: Option<super::tracker::PlanCarriers>,
    /// Why the carrier status could not be read while the notes are available.
    plan_error: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub(crate) struct MemoryRow {
    #[serde(flatten)]
    pub(crate) entry: MemoryEntry,
    /// The note owner's next ancestor while the note is active.
    #[serde(deserialize_with = "Option::deserialize")]
    pub(crate) promote_to: Option<MemoryOwner>,
}

/// The same store projection for one-shot CLI, served reads and live watches.
async fn list(
    store: Option<SharedStore>,
    directory: &Path,
    repo: &str,
    args: ListArgs,
    caller: Option<&LfSessionId>,
) -> Result<MemoryReading> {
    let mut owners = BTreeMap::new();
    let Some(store) = store else {
        if args.target.requires_store() {
            bail!("No Work is registered in this checkout");
        }
        return Ok(MemoryReading {
            owner: MemoryOwner::Repository,
            entries: Vec::new(),
            unresolved: 0,
            waiting_for: Vec::new(),
            owners,
            incoming_notices: no_store_notices(repo, false),
            plan: None,
            plan_error: None,
        });
    };
    let owner = args.target.resolve(&store, directory, repo, caller).await?;
    let destinations = plan_carriers::destinations(repo, Some(&store.sqlite));
    let reading = store.sqlite.list_memory(
        repo,
        &owner,
        args.local,
        args.retired,
        &destinations.current(),
    )?;
    for owner in std::iter::once(&reading.owner)
        .chain(reading.notes.entries.iter().map(|entry| &entry.owner))
        .chain(reading.promotion_destinations.values().flatten())
    {
        let id = match owner {
            MemoryOwner::Repository => continue,
            MemoryOwner::Wave(id) => id.as_str(),
            MemoryOwner::Task(id) => id.as_str(),
        };
        if let Entry::Vacant(name) = owners.entry(id.to_owned()) {
            name.insert(owner_name(&store, owner)?);
        }
    }
    let MemoryList {
        entries,
        unresolved,
        waiting_for,
    } = reading.notes;
    let entries = entries
        .into_iter()
        .map(|entry| {
            let promote_to = if entry.retired_at.is_none() {
                reading
                    .promotion_destinations
                    .get(&entry.owner)
                    .cloned()
                    .flatten()
            } else {
                None
            };
            MemoryRow { entry, promote_to }
        })
        .collect();
    let (plan, plan_error) =
        match super::tracker::plan_carriers(&store, repo, &destinations, &reading.plan) {
            Ok(plan) => (Some(plan), None),
            Err(error) => (None, Some(format!("{error:#}"))),
        };
    Ok(MemoryReading {
        owner: reading.owner,
        entries,
        unresolved,
        waiting_for,
        owners,
        incoming_notices: reading.plan.incoming.notices().collect(),
        plan,
        plan_error,
    })
}

pub(crate) fn read_list(
    directory: &Path,
    args: ListArgs,
    caller: Option<&LfSessionId>,
) -> Result<MemoryReading> {
    let repo = loopflow_execution::repository::discover(directory)?.to_string();
    loopflow_execution::runtime::block_on(async {
        let failed = plan_carriers::before_memory_read(&repo).await;
        let store = loopflow_execution::store::read_existing_registry()?.map(Arc::new);
        let missing_store = store.is_none();
        let mut reading = list(store, directory, &repo, args, caller).await?;
        if missing_store {
            reading.incoming_notices = no_store_notices(&repo, failed);
        }
        Ok(reading)
    })
}

pub(crate) fn subscribe_list(
    directory: PathBuf,
    args: ListArgs,
    transport: Transport,
    caller: Option<LfSessionId>,
) -> Result<Option<Subscription>> {
    let repo = loopflow_execution::repository::discover(&directory)?.to_string();
    let sharing = plan_carriers::MemoryWatch::open(repo.clone());
    if matches!(transport, Transport::Stdio) {
        loopflow_execution::runtime::block_on(sharing.wait_for_initial_check());
    }
    let watch = if caller.is_some() {
        Watch::State
    } else {
        Watch::Planning
    };
    read_stream::start(
        watch,
        args,
        move |store, args| {
            let _watch = &sharing;
            let directory = directory.clone();
            let repo = repo.clone();
            let caller = caller.clone();
            async move { list(store, &directory, &repo, args, caller.as_ref()).await }
        },
        transport,
    )
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub(crate) struct SearchReading {
    #[serde(flatten)]
    notes: MemoryList,
    incoming_notices: Vec<&'static str>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub(crate) struct ShowReading {
    #[serde(flatten)]
    entry: Option<MemoryEntry>,
    incoming_notices: Vec<&'static str>,
}

fn no_store_notices(repo: &str, failed: bool) -> Vec<&'static str> {
    let served = loopflow_execution::journal::request::active();
    if !failed && !served {
        return Vec::new();
    }
    let destinations = plan_carriers::destinations(repo, None);
    let plan = destinations.current();
    IncomingPlan {
        failed: failed && !plan.unavailable,
        unavailable: plan.unavailable,
        unchecked: served && plan.git.is_some(),
        ..IncomingPlan::default()
    }
    .notices()
    .collect()
}

pub(crate) fn read_search(
    directory: &Path,
    target: &Target,
    text: &str,
    retired: bool,
    caller: Option<&LfSessionId>,
) -> Result<SearchReading> {
    let repo = loopflow_execution::repository::discover(directory)?.to_string();
    loopflow_execution::runtime::block_on(async {
        let failed = plan_carriers::before_memory_read(&repo).await;
        let Some(store) = loopflow_execution::store::read_existing_registry()?.map(Arc::new) else {
            if target.requires_store() {
                bail!("No Work is registered in this checkout");
            }
            return Ok(SearchReading {
                notes: MemoryList::empty(),
                incoming_notices: no_store_notices(&repo, failed),
            });
        };
        let owner = if *target == Target::Ambient {
            memory::session_owner(&store, directory, caller)?
        } else {
            Some(target.resolve(&store, directory, &repo, caller).await?)
        };
        let destinations = plan_carriers::destinations(&repo, Some(&store.sqlite));
        let reading = store.sqlite.search_memory(
            &repo,
            owner.as_ref(),
            text,
            retired,
            &destinations.current(),
        )?;
        Ok(SearchReading {
            notes: reading.notes,
            incoming_notices: reading.plan.incoming.notices().collect(),
        })
    })
}

pub(crate) fn read_show(directory: &Path, id: &str) -> Result<ShowReading> {
    let repo = loopflow_execution::repository::discover(directory)?.to_string();
    let failed = loopflow_execution::runtime::block_on(plan_carriers::before_memory_read(&repo));
    let Some(store) = loopflow_execution::store::read_existing_registry()? else {
        return Ok(ShowReading {
            entry: None,
            incoming_notices: no_store_notices(&repo, failed),
        });
    };
    let destinations = plan_carriers::destinations(&repo, Some(&store.sqlite));
    let reading = store
        .sqlite
        .show_memory(&repo, id, &destinations.current())?;
    Ok(ShowReading {
        entry: reading.notes,
        incoming_notices: reading.plan.incoming.notices().collect(),
    })
}

#[derive(Debug)]
pub(crate) enum Change<'a> {
    Add {
        target: &'a Target,
        text: MemoryText,
        source: &'a str,
    },
    Edit {
        id: &'a str,
        text: MemoryText,
    },
    Retire {
        id: &'a str,
    },
    Promote {
        id: &'a str,
        destination: &'a PromotionDestination,
    },
}

impl Change<'_> {
    fn id(&self) -> Option<&str> {
        match self {
            Self::Add { .. } => None,
            Self::Edit { id, .. } | Self::Retire { id } | Self::Promote { id, .. } => Some(id),
        }
    }
}

async fn save(
    store: &SharedStore,
    directory: &Path,
    repo: &str,
    change: Change<'_>,
    caller: Option<&LfSessionId>,
) -> Result<MemorySaved> {
    let sqlite = &store.sqlite;
    Ok(match change {
        Change::Add {
            target,
            text,
            source,
        } => {
            let owner = target.resolve(store, directory, repo, caller).await?;
            loopflow_execution::repository::location::ensure_repository(sqlite, repo)?;
            sqlite.add_memory(repo, &owner, text, source)?
        }
        Change::Edit { id, text } => sqlite.edit_memory(repo, id, text)?,
        Change::Retire { id } => sqlite.retire_memory(repo, id)?,
        Change::Promote { id, destination } => {
            let destination = destination.resolve(store, directory, repo).await?;
            sqlite.promote_memory(repo, id, &destination)?
        }
    })
}

pub(crate) fn write(directory: &Path, change: Change<'_>) -> Result<MemorySaved> {
    change_memory(directory, change, false, None)
}

fn change_memory(
    directory: &Path,
    change: Change<'_>,
    send: bool,
    caller: Option<&LfSessionId>,
) -> Result<MemorySaved> {
    let repo = loopflow_execution::repository::discover(directory)?.to_string();
    loopflow_execution::runtime::block_on(async {
        let store = match change.id() {
            Some(id) => loopflow_execution::store::open_existing_store()
                .await?
                .with_context(|| format!("No memory entry {id} in this repository"))?,
            None => planning_sync::planning_store().await?,
        };
        let store = Arc::new(store);
        let saved = save(&store, directory, &repo, change, caller).await?;
        if send {
            if let Err(error) = plan_carriers::send(&store, &repo).await {
                tracing::debug!(%error, "memory exchange pending after save");
                eprintln!("Saved locally. Memory sync is pending. See `lf repo tracker`.");
            }
        }
        Ok(saved)
    })
}

#[derive(Debug, Args)]
pub struct Note {
    #[arg(long)]
    title: Option<String>,
    /// Read the note from this file.
    #[arg(long, conflicts_with = "body")]
    file: Option<PathBuf>,
    /// Note text. Omit to read piped stdin.
    body: Option<String>,
}

impl Note {
    fn read(&self, directory: &Path) -> Result<MemoryText> {
        let body = match (&self.body, &self.file) {
            (Some(body), _) => body.clone(),
            (_, Some(path)) => std::fs::read_to_string(directory.join(path))
                .with_context(|| format!("Read {}", path.display()))?,
            _ if std::io::stdin().is_terminal() => {
                bail!("Supply note text, --file, or piped stdin")
            }
            _ => {
                let mut body = String::new();
                std::io::stdin().read_to_string(&mut body)?;
                body
            }
        };
        Ok(MemoryText {
            title: self.title.clone(),
            body,
        })
    }
}

#[derive(Debug, Subcommand)]
pub enum MemoryCommand {
    /// Save a note for this Work and its descendants.
    Add {
        #[command(flatten)]
        target: TargetArgs,
        #[command(flatten)]
        note: Note,
        #[arg(long)]
        json: bool,
    },
    /// Read notes from this Work and its ancestors.
    List {
        #[command(flatten)]
        target: TargetArgs,
        /// Include only notes on the selected Work.
        #[arg(long)]
        local: bool,
        /// Include retired notes.
        #[arg(long)]
        retired: bool,
        #[arg(long)]
        json: bool,
        /// Print a JSON line now and each time memory changes, until stdin closes.
        #[arg(short = 's', long, requires = "json")]
        subscribe: bool,
    },
    /// Read a full entry by ID or unique prefix.
    Show {
        id: String,
        #[arg(long)]
        json: bool,
    },
    /// Search note titles and bodies. Defaults to the calling Session's Work or the entire repository.
    Search {
        text: String,
        #[command(flatten)]
        target: TargetArgs,
        /// Include retired notes.
        #[arg(long)]
        retired: bool,
        #[arg(long)]
        json: bool,
    },
    /// Replace a note's text. Omit the title to keep it.
    Edit {
        id: String,
        #[command(flatten)]
        note: Note,
        #[arg(long)]
        json: bool,
    },
    /// Stop including a note in default reads and launches.
    Retire {
        id: String,
        #[arg(long)]
        json: bool,
    },
    /// Move a note to the named ancestor.
    #[command(group(ArgGroup::new("destination").required(true).args(["to_task", "to_wave", "to_repository"])))]
    Promote {
        id: String,
        /// Promote to a Task by ID or issue identifier.
        #[arg(long)]
        to_task: Option<String>,
        /// Promote to a Wave by address or ID.
        #[arg(long)]
        to_wave: Option<String>,
        /// Promote to the repository.
        #[arg(long)]
        to_repository: bool,
        #[arg(long)]
        json: bool,
    },
    /// Exchange memory with the repository's Git remote and configured hub.
    Sync,
}

impl MemoryCommand {
    pub(crate) fn changes_work(&self) -> bool {
        !matches!(
            self,
            Self::List { .. } | Self::Show { .. } | Self::Search { .. }
        )
    }
}

pub fn run(directory: &Path, cmd: &MemoryCommand, caller: Option<LfSessionId>) -> Result<()> {
    let source;
    let selected;
    let destination;
    let (change, json) = match cmd {
        MemoryCommand::Add { target, note, json } => {
            source = memory::source();
            selected = target.target();
            (
                Change::Add {
                    target: &selected,
                    text: note.read(directory)?,
                    source: &source,
                },
                json,
            )
        }
        MemoryCommand::Edit { id, note, json } => (
            Change::Edit {
                id,
                text: note.read(directory)?,
            },
            json,
        ),
        MemoryCommand::Retire { id, json } => (Change::Retire { id }, json),
        MemoryCommand::Promote {
            id,
            to_task,
            to_wave,
            to_repository,
            json,
        } => {
            destination = match (to_task, to_wave, to_repository) {
                (Some(task), _, _) => PromotionDestination::Task(task.clone()),
                (_, Some(wave), _) => PromotionDestination::Wave(wave.clone()),
                (_, _, true) => PromotionDestination::Repository,
                _ => bail!("Name the receiving Work with --to-task, --to-wave, or --to-repository"),
            };
            (
                Change::Promote {
                    id,
                    destination: &destination,
                },
                json,
            )
        }
        MemoryCommand::List {
            target,
            local,
            retired,
            json,
            subscribe,
        } => {
            let args = ListArgs {
                target: target.target(),
                local: *local,
                retired: *retired,
            };
            if *subscribe {
                return subscribe_list(directory.to_owned(), args, Transport::Stdio, caller)
                    .map(drop);
            }
            let reading = read_list(directory, args, caller.as_ref())?;
            if *json {
                println!("{}", read_stream::selected_answer(&reading)?);
                return Ok(());
            }
            let name = |owner: &MemoryOwner| {
                let id = match owner {
                    MemoryOwner::Repository => return Ok("repository".into()),
                    MemoryOwner::Wave(id) => id.as_str(),
                    MemoryOwner::Task(id) => id.as_str(),
                };
                Ok(reading.owners[id].clone())
            };
            println!("Memory for {}", name(&reading.owner)?);
            print_list(
                MemoryList {
                    entries: reading.entries.into_iter().map(|row| row.entry).collect(),
                    unresolved: reading.unresolved,
                    waiting_for: reading.waiting_for,
                },
                name,
            )?;
            if let Some(plan) = &reading.plan {
                super::tracker::print_plan(plan);
            }
            if let Some(error) = &reading.plan_error {
                eprintln!("Repository plan status unavailable. {error}");
            }
            print_notices(reading.incoming_notices);
            return Ok(());
        }
        MemoryCommand::Search {
            text,
            target,
            retired,
            json,
        } => {
            let reading =
                read_search(directory, &target.target(), text, *retired, caller.as_ref())?;
            if *json {
                println!("{}", read_stream::selected_answer(&reading)?);
            } else {
                let store = loopflow_execution::store::read_existing_registry()?;
                print_list(reading.notes, |owner| match &store {
                    Some(store) => owner_name(store, owner),
                    None => Ok("repository".into()),
                })?;
                print_notices(reading.incoming_notices);
            }
            return Ok(());
        }
        MemoryCommand::Show { id, json } => {
            let reading = read_show(directory, id)?;
            if *json {
                println!("{}", read_stream::selected_answer(&reading)?);
            } else {
                if let Some(entry) = &reading.entry {
                    let store = loopflow_execution::store::read_existing_registry()?
                        .context("Work memory store is unavailable")?;
                    print_entry(&store, entry)?;
                }
                print_notices(reading.incoming_notices);
            }
            if reading.entry.is_none() {
                bail!("No memory entry {id} in this repository");
            }
            return Ok(());
        }
        MemoryCommand::Sync => {
            let repo = loopflow_execution::repository::discover(directory)?.to_string();
            loopflow_execution::runtime::block_on(async {
                let store = planning_sync::planning_store().await?;
                plan_carriers::sync(&store, &repo).await
            })?;
            println!("Memory sync finished. See `lf repo tracker` for carrier status.");
            return Ok(());
        }
    };
    let saved = change_memory(directory, change, true, caller.as_ref())?;
    if *json {
        println!("{}", serde_json::to_string(&saved)?);
    } else {
        println!("{}", saved.id);
        match saved.owner {
            MemoryOwner::Repository => eprintln!("Owner: repository"),
            MemoryOwner::Wave(id) => eprintln!("Owner: Wave {id}"),
            MemoryOwner::Task(id) => eprintln!("Owner: Task {id}"),
        }
    }
    Ok(())
}

fn owner_name(store: &Store, owner: &MemoryOwner) -> Result<String> {
    Ok(match owner {
        MemoryOwner::Repository => "repository".into(),
        MemoryOwner::Wave(id) => store
            .sqlite
            .get_wave(id)?
            .map_or_else(|| id.to_string(), |wave| wave.slug().to_string()),
        MemoryOwner::Task(id) => store
            .sqlite
            .task(id)?
            .map_or_else(|| id.to_string(), |task| task.identifier),
    })
}

fn print_list(reading: MemoryList, name: impl Fn(&MemoryOwner) -> Result<String>) -> Result<()> {
    for entry in reading.entries {
        let relation = match entry.relation {
            MemoryRelation::Local => "local",
            MemoryRelation::Inherited => "inherited",
        };
        let status = if entry.retired_at.is_some() {
            "  retired"
        } else {
            ""
        };
        println!(
            "{}  {relation}{status}  {}  {}  {}",
            entry.id,
            name(&entry.owner)?,
            entry.title.as_deref().unwrap_or("—"),
            entry.body
        );
    }
    if reading.unresolved > 0 {
        eprintln!(
            "Notes waiting for Work across this repository: {}.",
            reading.unresolved
        );
        for pending in reading.waiting_for {
            eprintln!("  {pending}");
        }
    }
    Ok(())
}

fn print_notices(notices: Vec<&'static str>) {
    for notice in notices {
        println!("{notice}");
    }
}

fn print_entry(store: &Store, entry: &MemoryEntry) -> Result<()> {
    println!("{}", entry.id);
    println!("Owner: {}", owner_name(store, &entry.owner)?);
    println!("Source: {}", entry.source);
    println!(
        "Created: {}",
        loopflow_execution::output::format_time(entry.created_at)
    );
    println!(
        "Updated: {}",
        loopflow_execution::output::format_time(entry.updated_at)
    );
    if let Some(retired) = entry.retired_at {
        println!(
            "Retired: {}",
            loopflow_execution::output::format_time(retired)
        );
    }
    if let Some(title) = &entry.title {
        println!("\n{title}");
    }
    println!("\n{}", entry.body);
    Ok(())
}
