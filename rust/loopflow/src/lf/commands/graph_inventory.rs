use std::num::NonZeroU32;
use std::path::Path;

use anyhow::{Context, Result};
use clap::Args;

use loopflow_execution::durable::{GraphProcessDetail, GraphProcessFilter, GraphProcessPage};
use loopflow_execution::session::GraphProcessSummaryState;
use loopflow_execution::store::{open_store, storage_config_from_env};

#[derive(Debug, Default, PartialEq, Eq, Args)]
pub struct GraphProcessInventoryArgs {
    /// List Graph runs instead of reusable templates
    #[arg(long)]
    pub runs: bool,
    /// Include every repository and graphs with unknown repository evidence
    #[arg(long)]
    pub all: bool,
    /// Page size (default 100)
    #[arg(long)]
    pub limit: Option<NonZeroU32>,
    /// Previous page's next identity; retain the same filters
    #[arg(long)]
    pub after: Option<String>,
    /// Literal name or identity containment
    #[arg(long)]
    pub search: Option<String>,
    /// Filter runs by state. Breakpoint means waiting at a breakpoint
    #[arg(long, value_enum)]
    pub state: Option<GraphProcessSummaryState>,
    /// Retained Task ID or issue identifier, including completed Tasks
    #[arg(long, conflicts_with = "taskless")]
    pub for_task: Option<String>,
    /// Retained Wave ID or name
    #[arg(long)]
    pub for_wave: Option<String>,
    #[arg(long)]
    pub taskless: bool,
}

impl GraphProcessInventoryArgs {
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

/// Run inventory, shared by the canonical and temporarily retained CLI spellings.
pub fn list_runs(
    directory: &Path,
    work: Option<&str>,
    after: Option<&str>,
    limit: u32,
    current: bool,
    json: bool,
) -> Result<()> {
    let after = after.map(loopflow_model::id::RunId::parse).transpose()?;
    let page =
        loopflow_execution::ops::run::list(Some(directory), work, after.as_ref(), limit, current)?;
    if json {
        println!("{}", serde_json::to_string(&page)?);
    } else {
        for run in page.entries {
            println!("{}  {}", run.run_id, run.sentence);
        }
        if let Some(next) = page.next {
            println!("Continue with --after '{next}' and the same filters");
        }
    }
    Ok(())
}

pub fn list(args: &GraphProcessInventoryArgs, json: bool) -> Result<()> {
    let page = page(&std::env::current_dir()?, args)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&page)?);
    } else {
        for entry in page.entries {
            print_summary(&entry.summary);
        }
        if let Some(next) = page.next {
            println!("Continue with --after '{}' and the same filters", next);
        }
    }
    Ok(())
}

/// `lf graph list --runs`' page, scoped to the repository containing
/// `directory` unless `--all`.
pub fn page(directory: &Path, args: &GraphProcessInventoryArgs) -> Result<GraphProcessPage> {
    loopflow_execution::runtime::block_on(async {
        let store = open_store(&storage_config_from_env()?).await?;
        let repo = if args.all {
            None
        } else {
            loopflow_execution::repository::containing(directory)?.map(|repo| repo.to_string())
        };
        let filter = GraphProcessFilter {
            task_id: args
                .for_task
                .as_deref()
                .map(|task| {
                    loopflow_execution::store::children::resolve_task_id(
                        &store.sqlite,
                        task,
                        repo.as_deref(),
                    )
                    .map_err(anyhow::Error::from)?
                    .context("Task was not found")
                })
                .transpose()?,
            wave_id: args
                .for_wave
                .as_deref()
                .map(|wave| {
                    store
                        .sqlite
                        .resolve_wave_id(wave, repo.as_deref())
                        .map_err(anyhow::Error::from)?
                        .context("Wave was not found")
                })
                .transpose()?,
            state: args.state,
            repo,
            taskless: args.taskless,
            search: args.search.clone(),
        };
        Ok(store
            .graph_inventory(
                &filter,
                args.after.as_deref(),
                args.limit
                    .unwrap_or(NonZeroU32::new(100).expect("100 is nonzero")),
            )
            .await?)
    })
}

/// Show the run the selector names, if one was recorded.
pub fn show_run(selector: &str, json: bool) -> Result<bool> {
    loopflow_execution::runtime::block_on(async {
        let store = open_store(&storage_config_from_env()?).await?;
        let Some(detail) = store.graph_detail(selector).await? else {
            return Ok(false);
        };
        if json {
            println!("{}", serde_json::to_string_pretty(&detail)?);
            return Ok(true);
        }
        let summary = &detail.entry.summary;
        print_summary(summary);
        for step in &detail.steps {
            println!(
                "  {}  {}  {}",
                step.lf_process_id,
                step.position(),
                step.outcome.as_deref().unwrap_or("no recorded exit"),
            );
        }
        if summary.state == GraphProcessSummaryState::Breakpoint
            && store
                .sqlite
                .parked_graph(&summary.id.parse()?)?
                .is_some_and(|run| run.continued_by.is_none())
        {
            if let Some(run) = store.sqlite.run_id_for_attempt(&summary.id.parse()?)? {
                if let Some((_, stop)) = store.sqlite.parked_attempt_for_run(&run)? {
                    println!("Continue with `lf answer {run}@{stop} continue`.");
                }
            }
        }
        Ok(true)
    })
}

fn print_summary(summary: &loopflow_execution::session::GraphProcessSummary) {
    let continuation = summary
        .continued_by
        .as_ref()
        .map(|next| format!(" · continued by {next}"))
        .unwrap_or_default();
    println!(
        "{}  {:?}  {}{continuation}",
        summary.id, summary.state, summary.name
    );
}

/// `lf graph show <selector>`: one Graph that ran, with its steps.
pub fn detail(selector: &str) -> Result<GraphProcessDetail> {
    loopflow_execution::runtime::block_on(async {
        let store = open_store(&storage_config_from_env()?).await?;
        store
            .graph_detail(selector)
            .await?
            .with_context(|| format!("no Graph run {selector} was recorded"))
    })
}
