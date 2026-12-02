use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{bail, Context, Result};
use clap::{Args, Subcommand};
use loopflow_execution::ops::{memory, plan_carriers, planning_sync};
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

#[derive(Debug, Subcommand)]
pub enum MemoryCommand {
    /// Save a note. It travels to this repository's Git remote and hub and enters descendant agents' context.
    Add {
        #[command(flatten)]
        target: Target,
        #[arg(long)]
        title: Option<String>,
        /// Read the note from this file.
        #[arg(long, conflicts_with = "body")]
        file: Option<PathBuf>,
        /// Note text. Omit to read piped stdin.
        body: Option<String>,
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
}

pub fn run(directory: &Path, cmd: &MemoryCommand) -> Result<()> {
    let repo = loopflow_execution::repository::discover(directory)?.to_string();
    let (target, body) = match cmd {
        MemoryCommand::List { target, .. } => (target, None),
        MemoryCommand::Add {
            target, body, file, ..
        } => (target, Some(read_body(body.as_deref(), file.as_deref())?)),
    };
    loopflow_execution::runtime::block_on(async {
        if body.is_none() {
            plan_carriers::before_first_read(directory).await;
        }
        let store = if body.is_some() {
            Some(planning_sync::planning_store().await?)
        } else {
            loopflow_execution::store::open_existing_store().await?
        }
        .map(Arc::new);
        let owner = if let Some(store) = &store {
            memory::select_owner(
                store,
                directory,
                target.task.as_deref(),
                target.wave.as_deref(),
                target.repository,
            )
            .await?
        } else {
            if target.task.is_some() || target.wave.is_some() {
                bail!("No Work is registered in this checkout");
            }
            loopflow_model::durable::MemoryOwner::Repository
        };
        match cmd {
            MemoryCommand::Add { title, json, .. } => {
                let store = store.context("open the memory store")?;
                loopflow_execution::repository::location::ensure_repository(&store.sqlite, &repo)?;
                let id = store.sqlite.add_memory(
                    &repo,
                    &owner,
                    MemoryText {
                        title: title.clone(),
                        body: body.context("read the memory entry")?,
                    },
                    &memory::source(),
                )?;
                if let Err(error) = plan_carriers::send(&store, &repo).await {
                    tracing::debug!(%error, "memory exchange pending after save");
                    eprintln!("Saved locally. Memory sync is pending.");
                }
                if *json {
                    println!("{}", serde_json::json!({ "id": id }));
                } else {
                    println!("{id}");
                }
            }
            MemoryCommand::List {
                local,
                retired,
                json,
                ..
            } => {
                let reading = store
                    .map(|store| store.sqlite.list_memory(&repo, &owner, *local, *retired))
                    .transpose()?
                    .unwrap_or_else(loopflow_storage::sqlite::work_memories::MemoryList::empty);
                if *json {
                    println!("{}", serde_json::to_string_pretty(&reading)?);
                } else {
                    for entry in reading.entries {
                        let relation = match entry.relation {
                            loopflow_storage::sqlite::work_memories::MemoryRelation::Local => {
                                "local"
                            }
                            loopflow_storage::sqlite::work_memories::MemoryRelation::Inherited => {
                                "inherited"
                            }
                        };
                        let owner = match entry.owner {
                            loopflow_model::durable::MemoryOwner::Repository => "repository".into(),
                            loopflow_model::durable::MemoryOwner::Wave(id) => id.to_string(),
                            loopflow_model::durable::MemoryOwner::Task(id) => id.to_string(),
                        };
                        println!(
                            "{}  {relation}  {owner}  {}  {}",
                            entry.id,
                            entry.title.as_deref().unwrap_or("—"),
                            entry.body
                        );
                    }
                    for pending in reading.waiting_for {
                        eprintln!("{pending}");
                    }
                }
            }
        }
        Ok(())
    })
}

fn read_body(body: Option<&str>, file: Option<&Path>) -> Result<String> {
    let body = match (body, file) {
        (Some(body), _) => body.to_owned(),
        (_, Some(path)) => {
            std::fs::read_to_string(path).with_context(|| format!("Read {}", path.display()))?
        }
        _ if std::io::stdin().is_terminal() => bail!("Supply note text, --file, or piped stdin"),
        _ => {
            let mut body = String::new();
            std::io::stdin().read_to_string(&mut body)?;
            body
        }
    };
    if body.trim().is_empty() {
        bail!("Memory body is empty");
    }
    Ok(body)
}
