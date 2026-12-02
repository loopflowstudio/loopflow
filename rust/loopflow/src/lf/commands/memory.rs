use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{bail, Context, Result};
use clap::{Args, Subcommand};
use loopflow_execution::ops::{memory, plan_carriers, planning_sync};
use loopflow_execution::read_stream::{self, Subscription, Transport, Watch};
use loopflow_execution::store::SharedStore;
use loopflow_model::durable::{MemoryId, RepositoryId, WorkRef};
use loopflow_storage::sqlite::work_memories::MemoryEntry;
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

/// Which Work owns or inherits the note. Ambient scope follows the checkout.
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
        repository: RepositoryId,
    ) -> Result<WorkRef> {
        let (task, wave) = match self {
            Self::Ambient => (None, None),
            Self::Repository => return Ok(WorkRef::Repository(repository)),
            Self::Wave(wave) => (None, Some(wave.as_str())),
            Self::Task(task) => (Some(task.as_str()), None),
        };
        memory::select_owner(store, directory, repo, repository, task, wave).await
    }

    fn requires_store(&self) -> bool {
        matches!(self, Self::Wave(_) | Self::Task(_))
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
    /// The selected Work, or null before this checkout is registered.
    /// Its own notes come first, followed by notes from its ancestors.
    selected: Option<WorkRef>,
    /// Notes whose Wave or Task has not reached this Machine stay out until it does.
    pub(crate) entries: Vec<MemoryEntry>,
    /// The repository's Git and hub delivery status, if a store exists.
    plan: Option<super::tracker::PlanCarriers>,
    /// Why the carrier status could not be read while the notes are available.
    plan_error: Option<String>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub(crate) struct MemorySaved {
    pub(crate) id: MemoryId,
}

/// The same store projection for one-shot CLI, served reads and live watches.
async fn list(
    store: Option<SharedStore>,
    directory: &Path,
    repo: &str,
    args: ListArgs,
) -> Result<MemoryReading> {
    let registered = match store.as_ref() {
        Some(store) => store.sqlite.repository_id(repo)?,
        None => None,
    };
    let (Some(store), Some(repository)) = (store, registered) else {
        if args.target.requires_store() {
            bail!("No Work is registered in this checkout");
        }
        return Ok(MemoryReading {
            selected: None,
            entries: Vec::new(),
            plan: None,
            plan_error: None,
        });
    };
    let owner = args
        .target
        .resolve(&store, directory, repo, repository)
        .await?;
    let (selected, entries) = store
        .sqlite
        .list_memory(repo, &owner, args.local, args.retired)?;
    let (plan, plan_error) = match super::tracker::plan_carriers(&store, repo) {
        Ok(plan) => (Some(plan), None),
        Err(error) => (None, Some(format!("{error:#}"))),
    };
    Ok(MemoryReading {
        selected: Some(selected),
        entries,
        plan,
        plan_error,
    })
}

pub(crate) fn read_list(directory: &Path, args: ListArgs) -> Result<MemoryReading> {
    let repo = loopflow_execution::repository::discover(directory)?.to_string();
    loopflow_execution::runtime::block_on(async {
        plan_carriers::before_first_read(directory).await;
        let store = loopflow_execution::store::read_existing_registry()?.map(Arc::new);
        list(store, directory, &repo, args).await
    })
}

pub(crate) fn subscribe_list(
    directory: PathBuf,
    args: ListArgs,
    transport: Transport,
) -> Result<Option<Subscription>> {
    let repo = loopflow_execution::repository::discover(&directory)?.to_string();
    if matches!(transport, Transport::Stdio) {
        loopflow_execution::runtime::block_on(plan_carriers::before_first_read(&directory));
    }
    read_stream::start(
        Watch::Planning,
        args,
        move |store, args| {
            let directory = directory.clone();
            let repo = repo.clone();
            async move { list(store, &directory, &repo, args).await }
        },
        transport,
    )
}

#[derive(Debug)]
pub(crate) enum Change<'a> {
    Add {
        target: &'a Target,
        text: &'a str,
        source: &'a str,
    },
    Edit {
        id: &'a str,
        text: &'a str,
    },
    Retire {
        id: &'a str,
    },
    /// `Target::Ambient` moves the note one step up.
    Promote {
        id: &'a str,
        target: &'a Target,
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
) -> Result<MemorySaved> {
    let sqlite = &store.sqlite;
    let id = match change {
        Change::Add {
            target,
            text,
            source,
        } => {
            let repository =
                loopflow_execution::repository::location::ensure_repository(sqlite, repo)?;
            let owner = target.resolve(store, directory, repo, repository).await?;
            sqlite.add_memory(repo, &owner, text, source)?
        }
        Change::Edit { id, text } => sqlite.edit_memory(repo, id, text)?,
        Change::Retire { id } => sqlite.retire_memory(repo, id)?,
        Change::Promote { id, target } => {
            let destination = match target {
                Target::Ambient => None,
                target => {
                    let repository = sqlite
                        .repository_id(repo)?
                        .context("No Work is registered in this checkout")?;
                    Some(target.resolve(store, directory, repo, repository).await?)
                }
            };
            sqlite.promote_memory(repo, id, destination.as_ref())?
        }
    };
    Ok(MemorySaved { id })
}

pub(crate) fn write(directory: &Path, change: Change<'_>) -> Result<MemorySaved> {
    change_memory(directory, change, false)
}

fn change_memory(directory: &Path, change: Change<'_>, send: bool) -> Result<MemorySaved> {
    let repo = loopflow_execution::repository::discover(directory)?.to_string();
    loopflow_execution::runtime::block_on(async {
        let store = match change.id() {
            Some(id) => loopflow_execution::store::open_existing_store()
                .await?
                .with_context(|| format!("No memory entry {id} in this repository"))?,
            None => planning_sync::planning_store().await?,
        };
        let store = Arc::new(store);
        let saved = save(&store, directory, &repo, change).await?;
        if send {
            if let Err(error) = plan_carriers::send(&store, &repo).await {
                tracing::warn!(%error, "memory exchange pending after save");
                eprintln!("Saved locally. Memory sync is pending. See `lf repo tracker`.");
            }
        }
        Ok(saved)
    })
}

/// A note is its text; its first line reads as the heading.
#[derive(Debug, Args)]
pub struct Note {
    /// Read the note from this file.
    #[arg(long, conflicts_with = "body")]
    file: Option<PathBuf>,
    /// Note text. Omit to read piped stdin.
    body: Option<String>,
}

impl Note {
    fn read(&self, directory: &Path) -> Result<String> {
        Ok(match (&self.body, &self.file) {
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
    /// Search notes across the repository.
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
    /// Replace a note's text.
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
    /// Move a note to the selected ancestor, or one step up without a scope flag.
    Promote {
        id: String,
        #[command(flatten)]
        target: TargetArgs,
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

pub fn run(directory: &Path, cmd: &MemoryCommand) -> Result<()> {
    let source;
    let selected;
    let text;
    let (change, json) = match cmd {
        MemoryCommand::Add { target, note, json } => {
            source = memory::source();
            selected = target.target();
            text = note.read(directory)?;
            (
                Change::Add {
                    target: &selected,
                    text: &text,
                    source: &source,
                },
                json,
            )
        }
        MemoryCommand::Edit { id, note, json } => {
            text = note.read(directory)?;
            (Change::Edit { id, text: &text }, json)
        }
        MemoryCommand::Retire { id, json } => (Change::Retire { id }, json),
        MemoryCommand::Promote { id, target, json } => {
            selected = target.target();
            (
                Change::Promote {
                    id,
                    target: &selected,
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
                return subscribe_list(directory.to_owned(), args, Transport::Stdio).map(drop);
            }
            let reading = read_list(directory, args)?;
            if *json {
                println!("{}", read_stream::selected_answer(&reading)?);
                return Ok(());
            }
            print_list(&reading.entries, reading.selected.as_ref());
            return Ok(());
        }
        MemoryCommand::Search {
            text,
            target,
            retired,
            json,
        } => {
            let target = target.target();
            return loopflow_execution::runtime::block_on(async {
                let repo = loopflow_execution::repository::discover(directory)?.to_string();
                plan_carriers::before_first_read(directory).await;
                let store = loopflow_execution::store::read_existing_registry()?.map(Arc::new);
                let registered = match store.as_ref() {
                    Some(store) => store.sqlite.repository_id(&repo)?,
                    None => None,
                };
                let entries = if let (Some(store), Some(repository)) = (&store, registered) {
                    let owner = if target == Target::Ambient {
                        None
                    } else {
                        Some(target.resolve(store, directory, &repo, repository).await?)
                    };
                    store
                        .sqlite
                        .search_memory(&repo, owner.as_ref(), text, *retired)?
                } else if target.requires_store() {
                    bail!("No Work is registered in this checkout")
                } else {
                    Vec::new()
                };
                if *json {
                    println!("{}", serde_json::to_string_pretty(&entries)?);
                } else {
                    print_list(&entries, None);
                }
                Ok(())
            });
        }
        MemoryCommand::Show { id, json } => {
            let repo = loopflow_execution::repository::discover(directory)?.to_string();
            loopflow_execution::runtime::block_on(plan_carriers::before_first_read(directory));
            let store = loopflow_execution::store::read_existing_registry()?
                .with_context(|| format!("No memory entry {id} in this repository"))?;
            return print_entry(&store.sqlite.show_memory(&repo, id)?, *json);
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
    let saved = change_memory(directory, change, true)?;
    if *json {
        println!("{}", serde_json::to_string(&saved)?);
    } else {
        println!("{}", saved.id);
    }
    Ok(())
}

/// One line per note; `lf memory show` prints the whole body. A scoped
/// list marks each note local to the selected Work or inherited.
fn print_list(entries: &[MemoryEntry], selected: Option<&WorkRef>) {
    for entry in entries {
        let relation = match selected {
            Some(selected) if *selected == entry.owner => "  local",
            Some(_) => "  inherited",
            None => "",
        };
        let status = if entry.retired_at.is_some() {
            "  retired"
        } else {
            ""
        };
        let mut lines = entry.body.lines().filter(|line| !line.trim().is_empty());
        let first = lines.next().unwrap_or_default().trim();
        let more = if lines.next().is_some() { " …" } else { "" };
        println!(
            "{}{relation}{status}  {}  {first}{more}",
            entry.id, entry.owner_name
        );
    }
}

fn print_entry(entry: &MemoryEntry, json: bool) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(entry)?);
        return Ok(());
    }
    println!("{}", entry.id);
    println!("Owner: {}", entry.owner_name);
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
    println!("\n{}", entry.body);
    Ok(())
}
