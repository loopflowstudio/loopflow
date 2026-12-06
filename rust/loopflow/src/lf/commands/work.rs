//! Commands that operate on Work planning independently of checkout and Graph state.
use std::io::{Read, Write};
use std::path::Path;

use anyhow::{ensure, Context, Result};
use loopflow_execution::command::CommandIo;
use loopflow_execution::ops::{planning_sync, tracker, work};
use loopflow_execution::repository::{discover, location};
use loopflow_execution::runtime::block_on;
use loopflow_execution::store::{read_existing_registry, Store};
use loopflow_model::contract::{Remote, WorkDetail};
use loopflow_model::id::WorkId;
use loopflow_model::plan::PlanField;
use loopflow_storage::planning_sync::TrackerKind;
use loopflow_storage::sqlite::work_tree::WorkRow;
use serde_json::json;

fn read_saved<T>(
    directory: &Path,
    address: &str,
    read: impl FnOnce(Option<&Path>, Option<&Path>, &str) -> Result<Option<T>>,
) -> Result<T> {
    let repo = loopflow_execution::repository::containing(directory)?;
    let checkout = loopflow_execution::git::worktree_root(directory).ok();
    read(
        repo.as_ref().map(|repo| repo.as_path()),
        checkout.as_deref(),
        address,
    )?
    .ok_or_else(|| {
        loopflow_execution::engine::Error::new(
            loopflow_execution::engine::ErrorCode::NotFound,
            format!("Work {address:?} was not found"),
        )
        .with(json!({ "work": address }))
        .into()
    })
}

pub(super) fn detail(directory: &Path, address: &str) -> Result<WorkDetail> {
    read_saved(directory, address, work::detail)
}

pub fn show(directory: &Path, address: &str, json: bool, subscribe: bool) -> Result<()> {
    if subscribe {
        return subscribe_detail(
            directory.to_owned(),
            address.to_owned(),
            loopflow_execution::read_stream::Transport::Stdio,
        )
        .map(drop);
    }
    let detail = detail(directory, address)?;
    if json {
        println!(
            "{}",
            loopflow_execution::read_stream::selected_answer(&detail)?
        );
        return Ok(());
    }
    println!(
        "{} · {}",
        detail
            .work
            .short_name
            .as_deref()
            .unwrap_or(detail.work.id.as_str()),
        detail.work.title
    );
    if !detail.brief.is_empty() && detail.brief.trim() != detail.work.title.trim() {
        println!("{}", detail.brief);
    }
    if let Some(state) = loopflow_execution::ops::machine_state::machine()?
        .works
        .into_iter()
        .find(|state| state.work_id == detail.work.id)
    {
        println!("{}", state.sentence);
        if let Some(run) = state.primary_run {
            println!("  Run {}", run.id);
        }
        for workspace in state.workspaces {
            println!("  Workspace {} · {}", workspace.branch, workspace.path);
            if let Some(pr) = workspace.pull_request {
                if let (Some(number), Some(url)) = (pr.number, pr.url) {
                    println!("  PR #{number} · {} · {url}", pr.phase.as_str());
                }
            }
        }
        for session in state.sessions {
            println!("  Session {} · {}", session.id, session.title);
        }
    } else {
        println!("No live execution recorded here.");
    }
    Ok(())
}

pub(crate) fn subscribe_detail(
    directory: std::path::PathBuf,
    work: String,
    transport: loopflow_execution::read_stream::Transport,
) -> Result<Option<loopflow_execution::read_stream::Subscription>> {
    #[derive(Clone, serde::Deserialize)]
    struct Args {
        work: String,
    }
    use loopflow_execution::read_stream::{start, Watch};
    start(
        Watch::State,
        Args { work },
        move |_, args| {
            let directory = directory.clone();
            async move { detail(&directory, &args.work) }
        },
        transport,
    )
}

pub fn spend(directory: &Path, address: &str, json: bool) -> Result<()> {
    let spend = read_saved(directory, address, work::spend)?;
    if json {
        println!(
            "{}",
            loopflow_execution::read_stream::selected_answer(&spend)?
        );
        return Ok(());
    }
    if spend.machines.is_empty() {
        println!("No recorded spend.");
    }
    for reading in spend.machines {
        match reading {
            Remote::Live { value } | Remote::Cached { value, .. } => {
                let cost = value
                    .cost_usd
                    .map_or_else(|| "unpriced".to_owned(), |cost| format!("${cost:.2}"));
                let tokens = |count: Option<u64>| {
                    count.map_or_else(|| "unknown".to_owned(), |count| count.to_string())
                };
                println!(
                    "{} · {:?} · {cost} · {} in / {} out",
                    value.machine_id,
                    value.completeness,
                    tokens(value.input_tokens),
                    tokens(value.output_tokens)
                );
            }
            Remote::Unreachable {
                machine, reason, ..
            } => println!("{} · {reason}", machine.name()),
            other => anyhow::bail!("Unknown spend evidence: {other:?}"),
        }
    }
    Ok(())
}

pub fn lookup(directory: &Path, address: &str) -> Result<Option<WorkRow>> {
    let Some(store) = read_existing_registry()? else {
        return Ok(None);
    };
    select(&store.sqlite, directory, address, false)
}

pub(super) fn select(
    store: &loopflow_storage::sqlite::SqliteStore,
    directory: &Path,
    address: &str,
    across_repositories: bool,
) -> Result<Option<WorkRow>> {
    let repo = loopflow_execution::repository::containing(directory)?;
    if let Some(repo) = repo {
        let scope = super::work_route::checkout_owner(store, directory)?;
        let selected = store.work_at_from(&repo.to_string(), address, scope.as_ref())?;
        if selected.is_some() || !across_repositories {
            return Ok(selected);
        }
    } else if !across_repositories {
        return Ok(None);
    }
    // A stable ID travels between checkouts. Released issue identifiers also
    // have a registry-wide lookup when the caller did not choose a repository.
    if let Ok(id) = WorkId::parse(address) {
        if let Some(work) = store.work_by_id(&id)? {
            return Ok(Some(work));
        }
    }
    let Some(id) = loopflow_execution::machine::task::resolve_task_id(store, address, None)? else {
        return Ok(None);
    };
    Ok(store.work_by_id(&WorkId::parse(id.as_str())?)?)
}

pub fn label(task: &loopflow_storage::work::task::Task) -> Result<String> {
    let store = read_existing_registry()?.context("no saved Work")?;
    Ok(store.sqlite.work_label(&task.id)?)
}

fn require_work(store: &Store, repo: &str, address: &str) -> Result<WorkRow> {
    store
        .sqlite
        .work_at(repo, address)?
        .with_context(|| format!("unknown Work {address:?}"))
}

pub(crate) fn description(value: &str, stdin: &mut dyn Read) -> Result<String> {
    if value != "-" {
        return Ok(value.to_owned());
    }
    let mut text = String::new();
    stdin.read_to_string(&mut text)?;
    Ok(text)
}

pub(crate) fn create_named(
    directory: &Path,
    name: &str,
    title: Option<&str>,
    description: Option<String>,
    parent: Option<&str>,
    project: bool,
) -> Result<WorkRow> {
    let repo = discover(directory)?;
    block_on(async {
        let store = planning_sync::planning_store().await?;
        let project_tracker = if project {
            Some(
                tracker::local_tracker(&store.sqlite, repo.as_path()).context(
                    "configure the tracker and create the Project on the repository's plan hub",
                )?,
            )
        } else {
            None
        };
        let root = location::ensure_repository(&store.sqlite, &repo.to_string())?;
        let parent = parent
            .filter(|parent| *parent != "none")
            .map(|parent| require_work(&store, &repo.to_string(), parent).map(|work| work.id))
            .transpose()?
            .unwrap_or(WorkId::parse(root.as_str())?);
        let title = title.unwrap_or(name).trim();
        ensure!(!title.is_empty(), "Work title cannot be empty");
        let mut fields = vec![
            PlanField::Parent(Some(parent)),
            PlanField::ShortName(Some(name.to_owned())),
            PlanField::Title(Some(title.to_owned())),
            PlanField::Status(Some("unstarted".into())),
        ];
        if let Some(description) = description {
            fields.push(PlanField::Description(Some(description)));
        }
        let work = work::create(&store.sqlite, &repo.to_string(), &fields)?;
        let work = if let Some(provider) = project_tracker {
            tracker::link_work_project(&store, repo.as_path(), &work, provider, None)
                .await
                .with_context(|| {
                    format!(
                        "Work {} was saved. Retry with `{}`",
                        work.identifier,
                        tracker::make_project_command(&work.identifier, provider)
                    )
                })?;
            require_work(&store, &repo.to_string(), work.id.as_str())?
        } else {
            work
        };
        planning_sync::sync_after_save(&store, &repo.to_string(), None).await;
        Ok(work)
    })
}

pub(crate) fn edited_description(directory: &Path, current: Option<&str>) -> Result<String> {
    let mut draft = tempfile::Builder::new().suffix(".md").tempfile()?;
    draft.write_all(current.unwrap_or_default().as_bytes())?;
    draft.flush()?;
    let editor = loopflow_execution::git::git_stdout(directory, &["var", "GIT_EDITOR"])?;
    let status = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!("{} \"$1\"", editor.trim()))
        .arg("lf work update")
        .arg(draft.path())
        .current_dir(directory)
        .status()?;
    ensure!(status.success(), "editor exited with {status}");
    Ok(std::fs::read_to_string(draft.path())?)
}

pub(crate) fn update(
    directory: &Path,
    id: &WorkId,
    mut fields: Vec<PlanField>,
    parent: Option<&str>,
    rank: Option<u32>,
) -> Result<WorkRow> {
    let repo = discover(directory)?;
    block_on(async {
        let store = planning_sync::planning_store().await?;
        if let Some(parent) = parent {
            let parent = if parent == "none" {
                let id = store
                    .sqlite
                    .repository_id(&repo.to_string())?
                    .context("repository is not registered")?;
                WorkId::parse(id.as_str())?
            } else {
                require_work(&store, &repo.to_string(), parent)?.id
            };
            fields.push(PlanField::Parent(Some(parent)));
        }
        ensure!(
            !fields.is_empty() || rank.is_some(),
            "work update requires --name, --title, --description, --edit, --rank, --assignee or --parent"
        );
        let tracker = tracker::local_tracker(&store.sqlite, repo.as_path());
        let work = work::update(&store.sqlite, &repo.to_string(), id, &fields, tracker, rank)?;
        let owner = loopflow_storage::sqlite::tracker_actions::ActionOwner::Task(
            loopflow_model::durable::TaskId::from_raw(id.as_str()),
        );
        planning_sync::sync_after_save(&store, &repo.to_string(), Some(&owner)).await;
        Ok(work)
    })
}

pub fn links(directory: &Path, address: &str, json: bool) -> Result<()> {
    let repo = discover(directory)?;
    let store = read_existing_registry()?.context("no saved Work")?;
    let work = require_work(&store, &repo.to_string(), address)?;
    let links = store.sqlite.work_links(&work.id)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&links)?);
    } else {
        for link in links {
            let inherited = if link.work_id == work.id {
                ""
            } else {
                " (inherited)"
            };
            println!(
                "{}:{} {}{inherited}",
                link.provider,
                link.kind,
                link.url.unwrap_or(link.external_id)
            );
        }
    }
    Ok(())
}

pub(crate) fn change_project_link(
    directory: &Path,
    address: &str,
    target: &str,
    project: Option<&str>,
    unlink: bool,
) -> Result<WorkRow> {
    let repo = discover(directory)?;
    let (provider, _) = target
        .split_once(':')
        .context("expected provider:project")?;
    let provider = TrackerKind::parse(provider)?;
    block_on(async {
        let store = planning_sync::planning_store().await?;
        let work = require_work(&store, &repo.to_string(), address)?;
        if unlink {
            tracker::unlink_work_project(&store, repo.as_path(), &work.id, provider).await?;
        } else {
            tracker::link_work_project(&store, repo.as_path(), &work, provider, project).await?;
        }
        planning_sync::sync_after_save(&store, &repo.to_string(), None).await;
        require_work(&store, &repo.to_string(), work.id.as_str())
    })
}

pub(crate) fn retire(
    directory: &Path,
    address: &str,
    reason: Option<&str>,
    json: bool,
    io: &mut CommandIo<'_>,
) -> Result<()> {
    let repo = discover(directory)?;
    block_on(async {
        let store = std::sync::Arc::new(planning_sync::planning_store().await?);
        let work = require_work(&store, &repo.to_string(), address)?;
        ensure!(
            !work.id.is_repository(),
            "the repository root has no Work lifecycle"
        );
        let retired = loopflow_execution::ops::task::retire_work(
            &store,
            repo.as_path(),
            &work.id,
            reason.unwrap_or("explicit Work retirement"),
        )
        .await?;
        if json {
            let work = require_work(&store, &repo.to_string(), work.id.as_str())?;
            return print(&work, true, io);
        }
        // The receipt names the address as it was: ending frees the name, so a reread prints the ID.
        let count = retired.children.len();
        if count == 0 {
            writeln!(
                io.output,
                "{}: retired; no open children moved",
                work.identifier
            )?;
        } else {
            let parent = store
                .sqlite
                .work_label(&loopflow_model::durable::TaskId::from_raw(
                    retired.parent.as_str(),
                ))?;
            let unit = if count == 1 { "child" } else { "children" };
            writeln!(
                io.output,
                "{}: retired; moved {count} open {unit} to {parent}",
                work.identifier
            )?;
        }
        Ok(())
    })
}

pub(crate) fn set_open(directory: &Path, address: &str, open: bool) -> Result<Option<i64>> {
    let repo = discover(directory)?;
    block_on(async {
        let store = planning_sync::planning_store().await?;
        let work = require_work(&store, &repo.to_string(), address)?;
        Ok(work::set_open(&store.sqlite, &work.id, open)?)
    })
}

pub(crate) fn print(work: &WorkRow, json: bool, io: &mut CommandIo<'_>) -> Result<()> {
    if json {
        writeln!(
            io.output,
            "{}",
            serde_json::to_string_pretty(
                &json!({ "task": super::task_row::TaskRow::from(work.clone()) })
            )?
        )?;
    } else {
        writeln!(io.output, "{} · {}", work.identifier, work.title)?;
    }
    Ok(())
}
