use std::io::{self, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{bail, Context, Result};
use clap::{Args, Subcommand};
use loopflow_execution::engine::{Error, ErrorCode};
use loopflow_execution::ops::{memory, planning_sync, work};
use loopflow_execution::read_stream::{self, Subscription, Transport, Watch};
use loopflow_execution::repository::location::{checkout_refusal, ensure_repository};
use loopflow_execution::runtime::block_on;
use loopflow_execution::store::{self, SharedStore, Store, StoreError, StoreResult};
use loopflow_model::durable::{MemoryId, RepositoryId};
use loopflow_model::id::WorkId;
use loopflow_storage::sqlite::plan_carriers::PERSONAL_CHANNEL;
use loopflow_storage::sqlite::work_memories::{MemoryEntry, MemoryLookup, MemoryRepository};
use loopflow_storage::sqlite::work_tree::WorkAccess;
use loopflow_storage::sqlite::SqliteStore;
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
    fn select(
        &self,
        directory: &Path,
        global_work: Option<&str>,
        access: WorkAccess,
    ) -> Result<Target> {
        anyhow::ensure!(
            global_work.is_none() || (self.work.is_none() && !self.repository),
            "select one Work scope"
        );
        if let Some(address) = self.work.as_deref().or(global_work) {
            let work = match access {
                WorkAccess::Read => super::work::lookup(directory, address)?,
                WorkAccess::Edit => super::work::lookup_for_edit(directory, address)?,
            }
            .with_context(|| format!("unknown Work {address:?}"))?;
            return Ok(if work.is_repository() {
                Target::Repository
            } else {
                Target::Work(work.id)
            });
        }
        Ok(if self.repository {
            Target::Repository
        } else {
            Target::Ambient
        })
    }
}

#[derive(Clone, PartialEq, Deserialize)]
#[serde(
    tag = "kind",
    content = "id",
    rename_all = "snake_case",
    deny_unknown_fields
)]
enum Target {
    Ambient,
    Repository,
    Work(WorkId),
}

impl Target {
    fn registered(
        &self,
        store: Option<SharedStore>,
        repo: &str,
    ) -> Result<Option<(SharedStore, RepositoryId)>> {
        if let Some(store) = store {
            if let Some(id) = store.sqlite.repository_id(repo)? {
                return Ok(Some((store, id)));
            }
        }
        if matches!(self, Self::Work(_)) {
            bail!("No Work is registered in this checkout");
        }
        Ok(None)
    }

    async fn resolve(
        &self,
        store: &SharedStore,
        directory: &Path,
        repository: RepositoryId,
    ) -> Result<WorkId> {
        match self.explicit(&repository) {
            Some(owner) => Ok(owner),
            None => memory::ambient_owner(store, directory, repository).await,
        }
    }

    fn explicit(&self, repository: &RepositoryId) -> Option<WorkId> {
        match self {
            Self::Ambient => None,
            Self::Repository => Some(WorkId::from(repository)),
            Self::Work(id) => Some(id.clone()),
        }
    }
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ListArgs {
    target: Target,
    local: bool,
    retired: bool,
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

async fn list(
    store: Option<SharedStore>,
    directory: &Path,
    repo: &str,
    args: ListArgs,
) -> Result<MemoryReading> {
    let Some((store, repository)) = args.target.registered(store, repo)? else {
        return Ok(MemoryReading {
            selected: None,
            entries: Vec::new(),
            hub: None,
            plan_error: None,
        });
    };
    let owner = args
        .target
        .resolve(&store, directory, repository.clone())
        .await?;
    let (selected, entries) =
        if args.target == Target::Ambient && !args.local && owner.as_str() == repository.as_str() {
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
    Ok(reading(&store, repo, selected, entries))
}

fn reading(
    store: &Store,
    repo: &str,
    selected: Option<WorkId>,
    entries: Vec<MemoryEntry>,
) -> MemoryReading {
    let (hub, plan_error) = match super::tracker::hub_status(store, repo) {
        Ok(hub) => (Some(hub), None),
        Err(error) => (None, Some(format!("{error:#}"))),
    };
    MemoryReading {
        selected,
        entries,
        hub,
        plan_error,
    }
}

/// Resolve the registration on every pull. The checkout itself can be offline.
fn in_repository<T>(
    store: Option<&Store>,
    id: &RepositoryId,
    run: impl FnOnce(&Store, MemoryRepository<'_>) -> StoreResult<T>,
) -> Result<T> {
    let sqlite = store.map(|store| &store.sqlite);
    let record = super::work_route::registration(sqlite, id)?;
    let (Some(store), Some(path)) = (store, record.path.as_deref().filter(|_| !record.removed))
    else {
        return Err(checkout_refusal(sqlite, id, &record).into());
    };
    run(store, MemoryRepository { path, id }).map_err(|err| match err {
        StoreError::InvalidData(message) | StoreError::InvalidAuthority(message) => {
            Error::new(ErrorCode::Invalid, message).into()
        }
        _ => err.into(),
    })
}

fn list_by_id(
    store: Option<&Store>,
    id: &RepositoryId,
    work: &WorkId,
    local: bool,
    retired: bool,
) -> Result<MemoryReading> {
    in_repository(store, id, |store, repo| {
        let (selected, entries) = store
            .sqlite
            .list_repository_memory(repo, work, local, retired)?;
        Ok(reading(store, repo.path, Some(selected), entries))
    })
}

pub(super) fn read_by_id(
    id: &RepositoryId,
    work: &WorkId,
    local: bool,
    retired: bool,
) -> Result<MemoryReading> {
    let store = store::read_existing_registry()?;
    list_by_id(store.as_ref(), id, work, local, retired)
}

pub(super) fn subscribe_by_id(
    id: RepositoryId,
    work: WorkId,
    local: bool,
    retired: bool,
    transport: Transport,
) -> Result<Option<Subscription>> {
    read_stream::start(
        Watch::Planning,
        (id, work),
        move |store, (id, work)| async move { list_by_id(store.as_deref(), &id, &work, local, retired) },
        transport,
    )
}

pub(super) fn write_repository(
    id: &RepositoryId,
    write: impl FnOnce(&SqliteStore, MemoryRepository<'_>) -> StoreResult<MemoryId>,
) -> Result<MemorySaved> {
    let store = block_on(store::open_existing_store())?;
    let id = in_repository(store.as_ref(), id, |store, repo| write(&store.sqlite, repo))?;
    Ok(MemorySaved { id })
}

/// Only the CLI can fall back to personal notes.
fn existing_note(repo: &str, prefix: &str) -> Result<(SqliteStore, MemoryLookup<'static>)> {
    let missing = || format!("No memory entry {prefix} in this repository");
    let sqlite = block_on(store::open_existing_store())?
        .with_context(missing)?
        .sqlite;
    let id = match sqlite.find_memory(repo, prefix)? {
        Some(id) => id,
        None => sqlite
            .find_memory(PERSONAL_CHANNEL, prefix)?
            .with_context(missing)?,
    };
    Ok((sqlite, MemoryLookup::Id(id)))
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
    let repo = loopflow_execution::repository::discover(directory)?.to_string();
    let id = match cmd {
        MemoryCommand::Budget { .. } => {
            unreachable!("memory budget dispatches before Work binding")
        }
        MemoryCommand::List {
            target,
            local,
            retired,
            subscribe,
        } => {
            let args = ListArgs {
                target: target.select(directory, work, WorkAccess::Read)?,
                local: *local,
                retired: *retired,
            };
            if *subscribe {
                return read_stream::run(Watch::Planning, args, |store, args| {
                    list(store, directory, &repo, args)
                });
            }
            let store = store::read_existing_registry()?.map(Arc::new);
            let reading = block_on(list(store, directory, &repo, args))?;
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
            let target = target.select(directory, work, WorkAccess::Read)?;
            let store = store::read_existing_registry()?.map(Arc::new);
            let entries = match target.registered(store, &repo)? {
                Some((store, repository)) => {
                    let owner = target.explicit(&repository);
                    store
                        .sqlite
                        .search_memory(&repo, owner.as_ref(), text, *retired)?
                }
                None => Vec::new(),
            };
            if json {
                println!("{}", serde_json::to_string_pretty(&entries)?);
            } else {
                print_list(&entries, None);
            }
            return Ok(());
        }
        MemoryCommand::Show { id } => {
            let store = store::read_existing_registry()?
                .with_context(|| format!("No memory entry {id} in this repository"))?;
            let entry = store.sqlite.show_memory(&repo, id)?;
            let mut output = io::stdout().lock();
            return match write_entry(&mut output, &entry, json).and_then(|()| output.flush()) {
                Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
                result => Ok(result?),
            };
        }
        MemoryCommand::Add { target, note } => {
            let target = target.select(directory, work, WorkAccess::Edit)?;
            let text = note.read(directory)?;
            let store = Arc::new(block_on(planning_sync::planning_store())?);
            let repository = ensure_repository(&store.sqlite, &repo)?;
            let owner = block_on(target.resolve(&store, directory, repository))?;
            work::add_memory(&store.sqlite, &owner, &text, &memory::source())?
        }
        MemoryCommand::Edit { id, note } => {
            let text = note.read(directory)?;
            let (sqlite, note) = existing_note(&repo, id)?;
            work::edit_memory(&sqlite, note, &text)?
        }
        MemoryCommand::Retire { id } => {
            let (sqlite, note) = existing_note(&repo, id)?;
            work::retire_memory(&sqlite, note)?
        }
        MemoryCommand::Promote { id, target } => {
            let target = target.select(directory, work, WorkAccess::Edit)?;
            let (sqlite, note) = existing_note(&repo, id)?;
            let destination = match target {
                Target::Ambient => None,
                _ => {
                    let repository = sqlite
                        .repository_id(&repo)?
                        .context("No Work is registered in this checkout")?;
                    target.explicit(&repository)
                }
            };
            work::promote_memory(&sqlite, note, destination.as_ref())?
        }
    };
    let saved = MemorySaved { id };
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
