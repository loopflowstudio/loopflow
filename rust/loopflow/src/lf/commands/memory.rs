use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{bail, Context, Result};
use clap::{Args, Subcommand};
use loopflow_execution::ops::{memory, plan_carriers, planning_sync};
use loopflow_execution::store::{SharedStore, Store};
use loopflow_model::durable::{MemoryId, MemoryOwner};
use loopflow_storage::sqlite::work_memories::{MemoryEntry, MemoryList, MemoryRelation};
use loopflow_storage::work::edit::MemoryText;

#[derive(Debug, Args)]
pub struct Target {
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

impl Target {
    async fn resolve(&self, store: &SharedStore, directory: &Path) -> Result<MemoryOwner> {
        memory::select_owner(
            store,
            directory,
            self.task.as_deref(),
            self.wave.as_deref(),
            self.repository,
        )
        .await
    }

    fn explicit(&self) -> bool {
        self.task.is_some() || self.wave.is_some() || self.repository
    }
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
        if body.trim().is_empty() {
            bail!("Memory body is empty");
        }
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
        target: Target,
        #[command(flatten)]
        note: Note,
        #[arg(long)]
        json: bool,
    },
    /// Read notes from this Work and its ancestors.
    List {
        #[command(flatten)]
        target: Target,
        /// Include only notes on the selected Work.
        #[arg(long)]
        local: bool,
        /// Include retired notes.
        #[arg(long)]
        retired: bool,
        #[arg(long)]
        json: bool,
    },
    /// Read a full entry by ID or unique prefix.
    Show {
        id: String,
        #[arg(long)]
        json: bool,
    },
    /// Search note titles and bodies across the repository.
    Search {
        text: String,
        #[command(flatten)]
        target: Target,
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
    /// Move a note to its parent Work or a chosen ancestor.
    Promote {
        id: String,
        #[arg(long, conflicts_with_all = ["to_wave", "to_repository"])]
        to_task: Option<String>,
        #[arg(long, conflicts_with = "to_repository")]
        to_wave: Option<String>,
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

pub fn run(directory: &Path, cmd: &MemoryCommand) -> Result<()> {
    let repo = loopflow_execution::repository::discover(directory)?.to_string();
    let text = match cmd {
        MemoryCommand::Add { note, .. } | MemoryCommand::Edit { note, .. } => {
            Some(note.read(directory)?)
        }
        _ => None,
    };
    loopflow_execution::runtime::block_on(async {
        if !cmd.changes_work() {
            plan_carriers::before_first_read(directory).await;
        }
        let store = if matches!(cmd, MemoryCommand::Add { .. } | MemoryCommand::Sync) {
            Some(planning_sync::planning_store().await?)
        } else {
            loopflow_execution::store::open_existing_store().await?
        };
        let Some(store) = store.map(Arc::new) else {
            return match cmd {
                MemoryCommand::List { target, json, .. }
                | MemoryCommand::Search { target, json, .. }
                    if target.task.is_none() && target.wave.is_none() =>
                {
                    print_list(None, MemoryList::empty(), *json)
                }
                MemoryCommand::Show { id, .. }
                | MemoryCommand::Edit { id, .. }
                | MemoryCommand::Retire { id, .. }
                | MemoryCommand::Promote { id, .. } => {
                    bail!("No memory entry {id} in this repository")
                }
                _ => bail!("No Work is registered in this checkout"),
            };
        };
        let sqlite = &store.sqlite;
        let (id, json) = match cmd {
            MemoryCommand::Add { target, json, .. } => {
                let owner = target.resolve(&store, directory).await?;
                loopflow_execution::repository::location::ensure_repository(sqlite, &repo)?;
                (
                    sqlite.add_memory(
                        &repo,
                        &owner,
                        text.context("read the memory entry")?,
                        &memory::source(),
                    )?,
                    *json,
                )
            }
            MemoryCommand::Edit { id, json, .. } => (
                sqlite.edit_memory(&repo, id, text.context("read the memory entry")?)?,
                *json,
            ),
            MemoryCommand::Retire { id, json } => (sqlite.retire_memory(&repo, id)?, *json),
            MemoryCommand::Promote {
                id,
                to_task,
                to_wave,
                to_repository,
                json,
            } => {
                let target = Target {
                    task: to_task.clone(),
                    wave: to_wave.clone(),
                    repository: *to_repository,
                };
                let destination = if target.explicit() {
                    Some(target.resolve(&store, directory).await?)
                } else {
                    None
                };
                (
                    sqlite.promote_memory(&repo, id, destination.as_ref())?,
                    *json,
                )
            }
            MemoryCommand::List {
                target,
                local,
                retired,
                json,
            } => {
                let owner = target.resolve(&store, directory).await?;
                return print_list(
                    Some(&store),
                    sqlite.list_memory(&repo, &owner, *local, *retired)?,
                    *json,
                );
            }
            MemoryCommand::Search {
                text,
                target,
                retired,
                json,
            } => {
                let owner = if target.explicit() {
                    Some(target.resolve(&store, directory).await?)
                } else {
                    None
                };
                return print_list(
                    Some(&store),
                    sqlite.search_memory(&repo, owner.as_ref(), text, *retired)?,
                    *json,
                );
            }
            MemoryCommand::Show { id, json } => {
                return print_entry(&store, &sqlite.show_memory(&repo, id)?, *json);
            }
            MemoryCommand::Sync => {
                plan_carriers::sync(&store, &repo).await?;
                println!("Memory sync finished. See `lf repo tracker` for carrier status.");
                return Ok(());
            }
        };
        print_saved(&store, &repo, id, json).await;
        Ok(())
    })
}

async fn print_saved(store: &Store, repo: &str, id: MemoryId, json: bool) {
    if let Err(error) = plan_carriers::send(store, repo).await {
        tracing::debug!(%error, "memory exchange pending after save");
        eprintln!("Saved locally. Memory sync is pending. See `lf repo tracker`.");
    }
    if json {
        println!("{}", serde_json::json!({ "id": id }));
    } else {
        println!("{id}");
    }
}

fn owner_name(store: Option<&Store>, owner: &MemoryOwner) -> Result<String> {
    let Some(store) = store else {
        return Ok("repository".into());
    };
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

fn print_list(store: Option<&Store>, reading: MemoryList, json: bool) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(&reading)?);
        return Ok(());
    }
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
            owner_name(store, &entry.owner)?,
            entry.title.as_deref().unwrap_or("—"),
            entry.body
        );
    }
    if reading.unresolved > 0 {
        eprintln!("unresolved: {}", reading.unresolved);
        for pending in reading.waiting_for {
            eprintln!("  {pending}");
        }
    }
    Ok(())
}

fn print_entry(store: &Store, entry: &MemoryEntry, json: bool) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(entry)?);
        return Ok(());
    }
    println!("{}", entry.id);
    println!("Owner: {}", owner_name(Some(store), &entry.owner)?);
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
