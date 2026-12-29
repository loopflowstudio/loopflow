use std::io::{self, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{bail, Context, Result};
use clap::{Args, Subcommand};
use loopflow_execution::engine::{Error, ErrorCode};
use loopflow_execution::ops::{memory, planning_sync, work};
use loopflow_execution::read_stream::{self, Subscription, Transport, Watch};
use loopflow_execution::repository::location::{checkout_refusal, ensure_repository};
use loopflow_execution::store::SharedStore;
use loopflow_model::durable::{MemoryId, RepositoryId};
use loopflow_model::id::WorkId;
use loopflow_storage::sqlite::plan_carriers::PERSONAL_CHANNEL;
use loopflow_storage::sqlite::work_memories::{MemoryEntry, MemoryLookup, MemoryRepository};
use serde::{Deserialize, Serialize};

#[derive(Debug, Args)]
pub struct TargetArgs {
    /// Select Work by ID, name, path, or tracker identifier.
    #[arg(long, aliases = ["task", "wave"], conflicts_with = "repository")]
    work: Option<String>,
    /// Select the repository itself.
    #[arg(long)]
    repository: bool,
}

impl TargetArgs {
    fn target(&self, directory: &Path, global_work: Option<&str>) -> Result<Target> {
        anyhow::ensure!(
            global_work.is_none() || (self.work.is_none() && !self.repository),
            "select one Work scope"
        );
        if let Some(address) = self.work.as_deref().or(global_work) {
            let work = super::work::lookup(directory, address)?
                .with_context(|| format!("unknown Work {address:?}"))?;
            return Ok(if work.is_repository() {
                Target::Repository
            } else {
                Target::Task(work.id.to_string())
            });
        }
        Ok(if self.repository {
            Target::Repository
        } else {
            Target::Ambient
        })
    }
}

/// Which Work owns or inherits the note. Ambient follows the checkout when one is supplied.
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
    pub fn flags(&self) -> Vec<String> {
        match self {
            Self::Ambient => vec![],
            Self::Repository => vec!["--repository".into()],
            Self::Wave(work) | Self::Task(work) => vec!["--work".into(), work.clone()],
        }
    }

    async fn resolve(
        &self,
        store: &SharedStore,
        directory: Option<&Path>,
        repo: &str,
        repository: RepositoryId,
    ) -> Result<WorkId> {
        match (self, directory) {
            (Self::Ambient, Some(cwd)) => memory::ambient_owner(store, cwd, repository).await,
            (Self::Ambient | Self::Repository, _) => Ok(WorkId::parse(repository.as_str())?),
            (Self::Task(address) | Self::Wave(address), _) => store
                .sqlite
                .work_at(repo, address)?
                .map(|work| work.id)
                .ok_or_else(|| {
                    Error::new(
                        ErrorCode::NotFound,
                        format!("Work {address:?} is not registered"),
                    )
                    .into()
                }),
        }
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
    /// The selected Work, or null when listing across the repository.
    /// Its own notes come first, followed by notes from its ancestors.
    selected: Option<WorkId>,
    /// Notes whose owning Work has not reached this Machine stay out until it does.
    pub(crate) entries: Vec<MemoryEntry>,
    /// The repository's hub delivery status, or `null` if unregistered or unreadable.
    hub: Option<super::tracker::HubCarrier>,
    /// Why the carrier status could not be read while the notes are available.
    plan_error: Option<String>,
}

#[derive(Debug, Serialize, serde::Deserialize, schemars::JsonSchema)]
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
            hub: None,
            plan_error: None,
        });
    };
    let owner = args
        .target
        .resolve(&store, Some(directory), repo, repository)
        .await?;
    let (selected, entries) = if args.target == Target::Ambient
        && !args.local
        && store
            .sqlite
            .work_by_id(&owner)?
            .is_some_and(|work| work.is_repository())
    {
        (
            None,
            store.sqlite.repository_memory(repo, None, args.retired)?,
        )
    } else {
        let (selected, entries) =
            store
                .sqlite
                .list_memory(repo, &owner, args.local, args.retired)?;
        (Some(selected), entries)
    };
    let (hub, plan_error) = match super::tracker::hub_status(&store, repo) {
        Ok(hub) => (Some(hub), None),
        Err(error) => (None, Some(format!("{error:#}"))),
    };
    Ok(MemoryReading {
        selected,
        entries,
        hub,
        plan_error,
    })
}

pub(crate) fn read_list(directory: &Path, args: ListArgs) -> Result<MemoryReading> {
    let repo = loopflow_execution::repository::discover(directory)?.to_string();
    loopflow_execution::runtime::block_on(async {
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

#[derive(Clone, Copy)]
enum Scope<'a> {
    Cli { directory: &'a Path, repo: &'a str },
    Repository(MemoryRepository<'a>),
}

async fn save(store: &SharedStore, scope: Scope<'_>, change: Change<'_>) -> Result<MemorySaved> {
    let sqlite = &store.sqlite;
    let lookup = |prefix| -> Result<MemoryLookup<'_>> {
        let repo = match scope {
            Scope::Repository(repo) => return Ok(MemoryLookup::Prefix(repo, prefix)),
            Scope::Cli { repo, .. } => repo,
        };
        let id = match sqlite.find_memory(repo, prefix)? {
            Some(id) => id,
            None => sqlite
                .find_memory(PERSONAL_CHANNEL, prefix)?
                .with_context(|| format!("No memory entry {prefix} in this repository"))?,
        };
        Ok(MemoryLookup::Id(id))
    };
    let resolve = async |target: &Target| {
        let (directory, path, id) = match scope {
            Scope::Repository(repo) => (None, repo.path, repo.id.clone()),
            Scope::Cli { directory, repo } => {
                let id = match change {
                    Change::Add { .. } => ensure_repository(sqlite, repo)?,
                    _ => sqlite
                        .repository_id(repo)?
                        .context("No Work is registered in this checkout")?,
                };
                (Some(directory), repo, id)
            }
        };
        target.resolve(store, directory, path, id).await
    };
    let id = match change {
        Change::Add {
            target,
            text,
            source,
        } => {
            let owner = resolve(target).await?;
            match scope {
                Scope::Cli { .. } => work::add_memory(sqlite, &owner, text, source)?,
                Scope::Repository(repo) => {
                    work::add_repository_memory(sqlite, repo, &owner, text, source)?
                }
            }
        }
        Change::Edit { id, text } => work::edit_memory(sqlite, lookup(id)?, text)?,
        Change::Retire { id } => work::retire_memory(sqlite, lookup(id)?)?,
        Change::Promote { id, target } => {
            let destination = match target {
                Target::Ambient => None,
                target => Some(resolve(target).await?),
            };
            work::promote_memory(sqlite, lookup(id)?, destination.as_ref())?
        }
    };
    Ok(MemorySaved { id })
}

/// Memory belongs to the registered plan even when its checkout is offline.
pub(crate) fn write_repository(id: &RepositoryId, change: Change<'_>) -> Result<MemorySaved> {
    loopflow_execution::runtime::block_on(async {
        let store = loopflow_execution::store::open_existing_store()
            .await?
            .map(Arc::new);
        let sqlite = store.as_ref().map(|store| &store.sqlite);
        let record = super::work_route::registration(sqlite, id)?;
        let (Some(store), Some(path)) = (
            store.as_ref(),
            record.path.as_deref().filter(|_| !record.removed),
        ) else {
            return Err(checkout_refusal(sqlite, id, &record).into());
        };
        let scope = Scope::Repository(MemoryRepository { path, id });
        save(store, scope, change).await
    })
}

fn write_cli(directory: &Path, change: Change<'_>) -> Result<MemorySaved> {
    let repo = loopflow_execution::repository::discover(directory)?.to_string();
    loopflow_execution::runtime::block_on(async {
        let store = match change.id() {
            Some(id) => loopflow_execution::store::open_existing_store()
                .await?
                .with_context(|| format!("No memory entry {id} in this repository"))?,
            None => planning_sync::planning_store().await?,
        };
        save(
            &Arc::new(store),
            Scope::Cli {
                directory,
                repo: &repo,
            },
            change,
        )
        .await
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
    },
    /// List notes across the repository or on selected Work and its ancestors.
    #[command(name = "ls", alias = "list")]
    List {
        #[command(flatten)]
        target: TargetArgs,
        /// Include only notes on the selected Work.
        #[arg(long)]
        local: bool,
        /// Include retired notes.
        #[arg(long)]
        retired: bool,
        /// Print a JSON line now and each time memory changes, until stdin closes.
        #[arg(short = 's', long)]
        subscribe: bool,
    },
    /// Show memory size targets, their sources, and current usage.
    Budget {
        /// Inspect memory for this Work
        #[arg(long, aliases = ["task", "wave"])]
        work: Option<String>,
    },
    /// Read a full entry by ID or unique prefix.
    Show { id: String },
    /// Search notes across the repository.
    Search {
        text: String,
        #[command(flatten)]
        target: TargetArgs,
        /// Include retired notes.
        #[arg(long)]
        retired: bool,
    },
    /// Replace a note's text.
    Edit {
        id: String,
        #[command(flatten)]
        note: Note,
    },
    /// Stop including a note in default reads and launches.
    Retire { id: String },
    /// Move a note to the selected ancestor, or one step up without a scope flag.
    Promote {
        id: String,
        #[command(flatten)]
        target: TargetArgs,
    },
}

impl MemoryCommand {
    pub(crate) fn changes_work(&self) -> bool {
        !matches!(
            self,
            Self::List { .. } | Self::Show { .. } | Self::Search { .. } | Self::Budget { .. }
        )
    }
}

pub fn run(directory: &Path, cmd: &MemoryCommand, work: Option<&str>, json: bool) -> Result<()> {
    let source;
    let selected;
    let text;
    let change = match cmd {
        MemoryCommand::Add { target, note } => {
            source = memory::source();
            selected = target.target(directory, work)?;
            text = note.read(directory)?;
            Change::Add {
                target: &selected,
                text: &text,
                source: &source,
            }
        }
        MemoryCommand::Budget { .. } => {
            unreachable!("memory budget dispatches before Work binding")
        }
        MemoryCommand::Edit { id, note } => {
            text = note.read(directory)?;
            Change::Edit { id, text: &text }
        }
        MemoryCommand::Retire { id } => Change::Retire { id },
        MemoryCommand::Promote { id, target } => {
            selected = target.target(directory, work)?;
            Change::Promote {
                id,
                target: &selected,
            }
        }
        MemoryCommand::List {
            target,
            local,
            retired,
            subscribe,
        } => {
            let args = ListArgs {
                target: target.target(directory, work)?,
                local: *local,
                retired: *retired,
            };
            if *subscribe {
                return subscribe_list(directory.to_owned(), args, Transport::Stdio).map(drop);
            }
            let reading = read_list(directory, args)?;
            if json {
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
        } => {
            let target = target.target(directory, work)?;
            return loopflow_execution::runtime::block_on(async {
                let repo = loopflow_execution::repository::discover(directory)?.to_string();
                let store = loopflow_execution::store::read_existing_registry()?.map(Arc::new);
                let registered = match store.as_ref() {
                    Some(store) => store.sqlite.repository_id(&repo)?,
                    None => None,
                };
                let entries = if let (Some(store), Some(repository)) = (&store, registered) {
                    let owner = if target == Target::Ambient {
                        None
                    } else {
                        Some(
                            target
                                .resolve(store, Some(directory), &repo, repository)
                                .await?,
                        )
                    };
                    store
                        .sqlite
                        .search_memory(&repo, owner.as_ref(), text, *retired)?
                } else if target.requires_store() {
                    bail!("No Work is registered in this checkout")
                } else {
                    Vec::new()
                };
                if json {
                    println!("{}", serde_json::to_string_pretty(&entries)?);
                } else {
                    print_list(&entries, None);
                }
                Ok(())
            });
        }
        MemoryCommand::Show { id } => {
            let repo = loopflow_execution::repository::discover(directory)?.to_string();
            let store = loopflow_execution::store::read_existing_registry()?
                .with_context(|| format!("No memory entry {id} in this repository"))?;
            let entry = store.sqlite.show_memory(&repo, id)?;
            let mut output = io::stdout().lock();
            return match write_entry(&mut output, &entry, json).and_then(|()| output.flush()) {
                Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
                result => Ok(result?),
            };
        }
    };
    let saved = write_cli(directory, change)?;
    if json {
        println!("{}", serde_json::to_string(&saved)?);
    } else {
        println!("{}", saved.id);
    }
    Ok(())
}

/// One line per note; `lf memory show` prints the whole body. A scoped
/// list marks each note local to the selected Work or inherited.
fn print_list(entries: &[MemoryEntry], selected: Option<&WorkId>) {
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

fn write_entry(output: &mut impl Write, entry: &MemoryEntry, json: bool) -> io::Result<()> {
    if json {
        serde_json::to_writer_pretty(&mut *output, entry)?;
        return writeln!(output);
    }
    writeln!(output, "{}", entry.id)?;
    writeln!(output, "Owner: {}", entry.owner_name)?;
    writeln!(output, "Source: {}", entry.source)?;
    writeln!(
        output,
        "Created: {}",
        loopflow_execution::output::format_time(entry.created_at)
    )?;
    writeln!(
        output,
        "Updated: {}",
        loopflow_execution::output::format_time(entry.updated_at)
    )?;
    if let Some(retired) = entry.retired_at {
        writeln!(
            output,
            "Retired: {}",
            loopflow_execution::output::format_time(retired)
        )?;
    }
    writeln!(output, "\n{}", entry.body)
}
