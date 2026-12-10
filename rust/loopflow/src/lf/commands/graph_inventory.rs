use std::num::NonZeroU32;
use std::path::Path;

use anyhow::{Context, Result};

use loopflow_execution::durable::{GraphProcessDetail, GraphProcessFilter, GraphProcessPage};
use loopflow_execution::session::GraphProcessSummaryState;
use loopflow_execution::store::{open_store, storage_config_from_env};

/// Which Graphs that ran one page holds.
#[derive(Debug, Default)]
pub struct GraphProcessInventoryArgs {
    pub all: bool,
    pub limit: Option<NonZeroU32>,
    pub after: Option<String>,
    pub search: Option<String>,
    pub state: Option<GraphProcessSummaryState>,
    /// Retained Task ID or issue identifier, including completed Tasks
    pub for_task: Option<String>,
    /// Retained Wave ID or name
    pub for_wave: Option<String>,
    pub taskless: bool,
}

/// Print one page of Runs.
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

/// One page of Graphs that ran, scoped to the repository containing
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

/// One Graph that ran, with its steps.
pub fn detail(selector: &str) -> Result<GraphProcessDetail> {
    loopflow_execution::runtime::block_on(async {
        let store = open_store(&storage_config_from_env()?).await?;
        store
            .graph_detail(selector)
            .await?
            .with_context(|| format!("no Graph run {selector} was recorded"))
    })
}
