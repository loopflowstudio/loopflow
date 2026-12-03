use std::num::NonZeroU32;
use std::path::Path;

use anyhow::{Context, Result};
use clap::Args;

use loopflow_execution::durable::{GraphProcessDetail, GraphProcessFilter, GraphProcessPage};
use loopflow_execution::session::GraphProcessSummaryState;
use loopflow_execution::store::{open_store, storage_config_from_env};

#[derive(Debug, Default, Args)]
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
    /// Filter runs by state. Breakpoint lists those still waiting for continuation
    #[arg(long, value_parser = ["current", "completed", "breakpoint", "stopped"])]
    pub state: Option<String>,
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
        !self.runs
            && !self.all
            && self.limit.is_none()
            && self.after.is_none()
            && self.search.is_none()
            && self.state.is_none()
            && self.for_task.is_none()
            && self.for_wave.is_none()
            && !self.taskless
    }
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
            state: args.state.as_deref().map(|state| match state {
                "completed" => GraphProcessSummaryState::Completed,
                "breakpoint" => GraphProcessSummaryState::Breakpoint,
                "stopped" => GraphProcessSummaryState::Stopped,
                _ => GraphProcessSummaryState::Current,
            }),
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

/// Prints one Graph that ran, with each step and how it exited.
pub fn print(detail: &GraphProcessDetail, json: bool) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(detail)?);
        return Ok(());
    }
    print_summary(&detail.entry.summary);
    for step in &detail.steps {
        println!(
            "  {}  {}  {}",
            step.lf_process_id,
            step.position(),
            step.outcome.as_deref().unwrap_or("no recorded exit"),
        );
    }
    Ok(())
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
    find(selector)?.with_context(|| format!("no Graph run {selector} was recorded"))
}

/// The Graph run `selector` names, if one was recorded.
pub fn find(selector: &str) -> Result<Option<GraphProcessDetail>> {
    loopflow_execution::runtime::block_on(async {
        let store = open_store(&storage_config_from_env()?).await?;
        Ok(store.graph_detail(selector).await?)
    })
}
