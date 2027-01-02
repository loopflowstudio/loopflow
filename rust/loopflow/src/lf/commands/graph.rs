use crate::lf::Cli;
use anyhow::{Context, Result};
use async_trait::async_trait;
use loopflow_execution::config::environment::EnvVarGuard;
use loopflow_execution::engine::task::TaskRun;
use loopflow_execution::git::scratch;
use loopflow_execution::graph::compile_graph;
use loopflow_execution::graph::compiled::{location, GraphPosition};
use loopflow_execution::graph::output::GraphOutput;
use loopflow_execution::graph::return_target;
use loopflow_execution::graph::runner::ExecutionCursor;
use loopflow_execution::graph::runner::GraphOutcome;
use loopflow_execution::graph::runner::GraphRunner;
use loopflow_execution::graph::runner::SkillExecutor;
use loopflow_execution::graph::runner::SkillOutcome;
use loopflow_execution::graph::transitions::GraphDecision;
use loopflow_execution::graph::ConcreteSkill;
use loopflow_execution::graph::ConcreteStep;
use loopflow_execution::graph::ConcreteXor;
use loopflow_execution::graph::GraphDefinition;
use loopflow_execution::journal::{self, LfEventFields, LfEventType, LfNode};
use loopflow_execution::ops::task::TaskRunStart;
use loopflow_execution::ops::task_execution::TASK_RUN_ATTEMPTS;
use loopflow_execution::ops::WorkBinding;
use loopflow_execution::ops::{graph_process, tracker_events};
use loopflow_execution::output::Colors;
use loopflow_execution::process::launch_log::LaunchLog;
use loopflow_execution::process::GraphHeld;
use loopflow_execution::store::SharedStore;
use loopflow_execution::task_graph::CapturedGraph;
use loopflow_model::contract::RunAdmitRequest;
use loopflow_model::durable::WorkRef;
use loopflow_model::id::LfProcessId;
use loopflow_storage::graph_process::RunOwner;
use loopflow_storage::sqlite::task_work::BreakpointHandoff;
use loopflow_storage::sqlite::{AutoState, SqliteStore};
use loopflow_storage::work::task::Task;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// Run a graph: print pipeline header, then execute each skill sequentially.
pub fn run(
    graph: &GraphDefinition,
    items: &[ConcreteStep],
    message: Option<&str>,
    cli: &Cli,
    repo: &Path,
    binding: Option<&WorkBinding>,
) -> Result<()> {
    // A named Graph runs here with the checkout's context; only `task run`
    // advances the Task's Graph and requires admission to start Task work.
    print_pipeline_header(&graph.name, items);
    let bound_message = binding
        .filter(|binding| !matches!(binding.work, WorkRef::Task(_)))
        .map(|binding| crate::lf::commands::run::bound_message(binding, message));
    execute(
        &graph.name,
        items,
        ExecutionCursor::default(),
        bound_message.as_deref().or(message),
        cli,
        repo,
        binding,
        None,
    )
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct GraphCheckpoint {
    graph: CapturedGraph,
    cursor: ExecutionCursor,
    message: Option<String>,
    position: Option<GraphPosition>,
}

#[derive(Debug)]
pub struct StandaloneContinuation {
    pub cwd: PathBuf,
    previous: LfProcessId,
    checkpoint: GraphCheckpoint,
}

impl StandaloneContinuation {
    pub(super) fn read(
        previous: LfProcessId,
        cwd: PathBuf,
        saved: &str,
        waiting: bool,
        decision: Option<GraphDecision>,
        reason: Option<&str>,
    ) -> Result<Self> {
        let mut checkpoint: GraphCheckpoint =
            serde_json::from_str(saved).context("Cannot read the saved Flow position")?;
        let reason = reason.filter(|text| !text.trim().is_empty());
        if waiting {
            checkpoint.cursor = checkpoint.cursor.continue_from_breakpoint(
                &checkpoint.graph.steps,
                decision,
                reason,
                None,
            )?;
        } else if let Some(reason) = reason {
            let handoff = checkpoint
                .cursor
                .leaf_mut()
                .progress
                .handoff
                .get_or_insert_default();
            if !handoff.is_empty() {
                handoff.push_str("\n\n");
            }
            handoff.push_str(reason);
        }
        Ok(Self {
            cwd,
            previous,
            checkpoint,
        })
    }

    pub fn run(self, cli: &Cli) -> Result<()> {
        use loopflow_execution::engine::Error;
        let binding = crate::lf::commands::run::implicit_binding(cli).map_err(Error::preflight)?;
        let GraphCheckpoint {
            graph,
            cursor,
            message,
            ..
        } = self.checkpoint;
        if let Some(place) = graph.place_of(&cursor) {
            let skills = loopflow_execution::task_graph::reachable_skills(&graph.steps, &place)
                .map_err(Error::preflight)?;
            super::run::check_launch_agents(cli, &self.cwd, binding.as_ref(), &skills)
                .map_err(Error::preflight)?;
        }
        loopflow_execution::engine::graph::carry(&graph.name)?;
        print_pipeline_header(&graph.name, &graph.steps);
        execute(
            &graph.name,
            &graph.steps,
            cursor,
            message.as_deref(),
            cli,
            &self.cwd,
            binding.as_ref(),
            Some(&self.previous),
        )
    }
}

/// What `lf flow customize` wrote.
#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct Customized {
    /// The repository file that defines the Graph.
    pub path: std::path::PathBuf,
}

/// `lf flow customize <name>` in `directory`'s repository.
pub fn customize(name: &str, directory: &Path) -> Result<Customized> {
    let repo = loopflow_execution::repo::working_directory_in(directory)?;
    Ok(Customized {
        path: loopflow_execution::graph::customize(name, &repo)?,
    })
}

pub fn show(name: &str, repo: &Path, json: bool) -> Result<()> {
    use loopflow_execution::error::LoadError;
    let error = |error| match error {
        LoadError::GraphNotFound(missing) => {
            anyhow::anyhow!(
                "{}",
                loopflow_execution::task_graph::missing_graph(&missing, repo)
            )
        }
        other => other.into(),
    };
    if json {
        let entry = loopflow_execution::graph::compiled::graph_catalog_entry(
            name,
            repo,
            crate::lf::navigation::command_delivery,
        )
        .map_err(error)?;
        println!("{}", serde_json::to_string(&entry)?);
    } else {
        let graph = loopflow_execution::graph::load_authored_graph(name, repo).map_err(error)?;
        let items = compile_graph(&graph, repo)?;
        for line in render_pipeline_lines(&items) {
            println!("{line}");
        }
    }
    Ok(())
}

/// `lf flow ls [--json]` — Flow definitions with the topology each would capture.
pub fn list(repo: &Path, json: bool) -> Result<()> {
    let catalog = loopflow_execution::graph::compiled::graph_catalog(
        repo,
        crate::lf::navigation::command_delivery,
    )?;
    if json {
        println!("{}", serde_json::to_string(&catalog)?);
        return Ok(());
    }
    println!(
        "# reading {}/",
        loopflow_execution::graph::flow_directory(repo)
    );
    for line in catalog_lines(&catalog) {
        println!("{line}");
    }
    Ok(())
}

/// One line per Graph: its name, then its description or why it can't load.
fn catalog_lines(
    catalog: &[loopflow_execution::graph::compiled::GraphCatalogEntry],
) -> Vec<String> {
    let width = catalog
        .iter()
        .map(|entry| entry.name.len())
        .max()
        .unwrap_or(0);
    catalog
        .iter()
        .map(|entry| {
            let detail = match (&entry.unavailable, &entry.description) {
                (Some(reason), _) => format!("(unavailable: {reason})"),
                (None, Some(description)) => description.clone(),
                (None, None) => String::new(),
            };
            use loopflow_execution::task_graph::GraphDelivery;
            let delivery = match entry.workflow.as_ref().and_then(|outline| outline.delivery) {
                Some(GraphDelivery::Land) => "lands",
                Some(GraphDelivery::Publish) => "publishes",
                _ => "",
            };
            format!("{:width$}  {delivery:9}  {detail}", entry.name)
                .trim_end()
                .to_owned()
        })
        .collect()
}

/// Keep the failure tied to this invocation, even when a previous try launched
/// an agent at exactly the same cursor.
#[derive(Debug, thiserror::Error)]
#[error("{message}")]
struct FailedStep {
    id: LfProcessId,
    unlaunched: bool,
    message: String,
}

impl FailedStep {
    /// Return the cause to compare across tries, or the reason to stop here.
    fn retry_cause(
        &self,
        sqlite: &SqliteStore,
        task: &Task,
        run: &str,
        step: &str,
    ) -> Result<String> {
        let cause = sqlite
            .execution(RunOwner::GraphStep, &self.id)?
            .and_then(|step| step.error)
            .unwrap_or_else(|| self.message.clone());
        let issue = &task.identifier;
        if self.unlaunched {
            anyhow::bail!("the run of {run} stopped before any agent started, and `lf run {issue}` starts it again there: {cause}");
        }
        if let Some(question) = sqlite.step_unanswered_question(&self.id)? {
            let advice = loopflow_execution::ops::task_execution::question_advice(issue);
            anyhow::bail!("the run of {run} stopped at {step}: {question}; {advice}");
        }
        if let Some(recovery) = sqlite.agent_limit_recovery(&self.id)? {
            if let Some(retry_at) = recovery
                .retry_at
                .filter(|at| *at > loopflow_storage::rows::now_unix())
            {
                anyhow::bail!("The run of {run} is waiting on a limit until {}; it starts again at {step} then.",
                        loopflow_execution::output::format_time(retry_at));
            }
            if let Some(cause) = loopflow_execution::ops::task_execution::limit_stop(&recovery) {
                anyhow::bail!("the run of {run} stopped after a provider refusal at {step}: {cause}; `lf run {issue}` starts the run again at it");
            }
        }
        Ok(cause)
    }
}

fn drive_primary_graph(
    cli: &Cli,
    task: &Task,
    run: &str,
    interrupt: i64,
    announce: impl FnOnce(&SqliteStore, &LfProcessId, Option<&Path>) -> Result<()>,
) -> Result<()> {
    let store = block_on(open_graph_store())?;
    let process =
        journal::current_lf_process_id().context("a Task run requires a registered Process")?;
    let checkout = task.worktree()?;
    let log = lets_launcher_go(cli)
        .then(|| LaunchLog::open(process.as_str()))
        .transpose()?;
    announce(
        &store.sqlite,
        &process,
        log.as_ref().map(|log| log.path.as_path()),
    )?;
    if let Some(log) = log {
        log.release_launcher()?;
    }
    let mut repeated = None;
    for attempt in 1..=TASK_RUN_ATTEMPTS {
        let row = loopflow_execution::store::task_work::task_graph_row(&store.sqlite, &task.id)?
            .context("the Task's Run disappeared")?;
        let Some((mut cursor, _)) = row.run.filter(|(_, owner)| *owner == process) else {
            return Err(loopflow_execution::process::CommandExit(130).into());
        };
        let running = RunningGraph {
            store: store.clone(),
            process: process.clone(),
            graph: &row.graph.name,
            steps: &row.graph.steps,
            message: None,
            cwd: checkout,
            launcher: cli,
            task: Some(task.id.clone()),
            primary: true,
            interrupt: Some(interrupt),
        };
        print_pipeline_header(running.graph, running.steps);
        let error = match block_on(drive(&running, &mut cursor)) {
            Ok(outcome) => return block_on(running.finish_primary(task, cursor, outcome)),
            Err(error) => error,
        };
        if loopflow_execution::agent::interrupted()
            || store.sqlite.task_graph_stopped_since(&task.id, interrupt)?
        {
            eprintln!("Task run interrupted; not starting it again.");
            return Err(loopflow_execution::process::CommandExit(130).into());
        }
        eprintln!("Error: {error:#}");
        if let Some(stash) = loopflow_execution::ops::checkout::retained_edits(checkout)? {
            anyhow::bail!("The run of {run} failed with the checkout's edits retained in stash {stash}; this Task run stops here. Restore them with `git stash apply --index {stash}`.");
        }
        let step = row
            .graph
            .step_name_of(&cursor)
            .unwrap_or_else(|| "its step".into());
        let cause = match error.downcast_ref::<FailedStep>() {
            Some(failed) => failed.retry_cause(&store.sqlite, task, run, &step)?,
            None => error.to_string(),
        };
        repeated = (attempt == 1 || repeated.as_ref() == Some(&cause)).then_some(cause);
        if attempt < TASK_RUN_ATTEMPTS {
            eprintln!("The run of {run} failed (attempt {attempt} of {TASK_RUN_ATTEMPTS}); starting it again at {step}.");
        }
    }
    if let Some(cause) = repeated {
        anyhow::bail!("the run of {run} failed {TASK_RUN_ATTEMPTS} times with the same error; this Task run stops here: {cause}");
    }
    anyhow::bail!("The run of {run} failed {TASK_RUN_ATTEMPTS} times; this Task run stops here.");
}

/// Both adapters use the same detached Run and typed answer.
pub fn admit_task_run(cli: &Cli, request: RunAdmitRequest, json: bool) -> Result<()> {
    use loopflow_execution::{engine::launch, ops::task};
    if !launch::expected() {
        let super::write::WriteResult::RunAdmit(reply) =
            super::write::Write::RunAdmit(request).run()?
        else {
            unreachable!("run.admit answers with a RunAdmitResult")
        };
        if json {
            println!("{}", serde_json::to_string(&reply)?);
        } else {
            println!("{}", reply.sentence);
        }
        return Ok(());
    }
    let admission = task::admit_task_run(&request, crate::lf::navigation::command_merges)?;
    let Some((label, cursor)) = admission.start.clone() else {
        launch::report(Ok(&admission.answer()?));
        return Ok(());
    };
    let task = admission.task.clone();
    drive_primary_graph(cli, &task, &label, cursor, move |_, _, _| {
        launch::report(Ok(&admission.complete()?));
        Ok(())
    })
}

pub(super) const ANSWERED_REASON_ENV: &str = "LF_ANSWERED_REASON";
pub(super) const ANSWERED_FROM_ENV: &str = "LF_ANSWERED_FROM";

// A literal "-" in a carried answer is text, and no child should inherit it.
fn take_answered_reason() -> Option<String> {
    let reason = std::env::var(ANSWERED_REASON_ENV).ok();
    std::env::remove_var(ANSWERED_REASON_ENV);
    reason.filter(|text| !text.is_empty())
}

/// Report a winning reply once this process has claimed the next step.
pub fn reply_checkpoint(
    cli: &Cli,
    directory: &Path,
    args: &crate::lf::CheckpointAnswerArgs,
) -> Result<()> {
    use loopflow_execution::{engine::launch, ops::task};
    use loopflow_model::{contract::CheckpointReplyRequest, durable::MachineId};

    // run.answer carries an explicit party and cannot represent a batch stand-in.
    if cli.batch {
        return Err(clap::Error::raw(
            clap::error::ErrorKind::ArgumentConflict,
            "a fenced reply cannot take -b. Use `lf -b run <WORK>` for batch continuation.\n",
        )
        .into());
    }
    let reason = if launch::expected() {
        take_answered_reason()
    } else {
        super::work::reason_or_stdin(args.reason.as_deref())?
    };
    let super::run_target::Resolved {
        step,
        generation,
        work: resolved_work,
    } = super::run_target::resolve(
        directory,
        args.target
            .as_deref()
            .or(cli.task.as_deref())
            .context("No Work selected. Name the Work or run from its checkout.")?,
        args.generation,
    )?;
    let request = CheckpointReplyRequest {
        reason,
        run_step_id: step,
        generation: Some(generation),
        value: args
            .decision
            .map_or(task::CONTINUE, |decision| decision.as_str())
            .into(),
    };
    let work = match args.work.as_deref() {
        Some(address) => Some(
            super::run_target::work_id(directory, address)?
                .with_context(|| format!("unknown Work {address:?}"))?,
        ),
        None => resolved_work,
    };
    let session = args.session.clone();
    if !launch::expected() {
        // Asked from inside an agent's conversation, that Session answers.
        let session = session.or_else(loopflow_execution::journal::caller_session_id);
        let super::write::WriteResult::RunAnswer(reply) = super::write::Write::RunAnswer {
            work_id: work,
            machine: None,
            reply: request,
            session_id: session,
        }
        .run()?
        else {
            unreachable!("run.answer answers with a CheckpointReplyResult")
        };
        if cli.json {
            println!("{}", serde_json::to_string(&reply)?);
        } else {
            use loopflow_model::contract::CheckpointReplyResult::*;
            match &*reply {
                Accepted { answer } => println!("Answered {}.", answer.answered_value),
                AlreadyAnswered { answer } => {
                    println!("Already answered {}.", answer.answered_value)
                }
                _ => println!("{}", serde_json::to_string(&reply)?),
            }
        }
        return Ok(());
    }
    let from = std::env::var(ANSWERED_FROM_ENV)
        .ok()
        .filter(|value| !value.is_empty())
        .map(|value| MachineId::parse(&value))
        .transpose()?;
    let reply = task::reply_checkpoint(
        &request,
        work.as_ref(),
        from,
        session.as_ref(),
        crate::lf::navigation::command_merges,
    )?;
    let Some((task, label, cursor)) = reply.start else {
        launch::report(Ok(&reply.result));
        return Ok(());
    };
    drive_primary_graph(cli, &task, &label, cursor, |_, _, _| {
        launch::report(Ok(&reply.result));
        Ok(())
    })
}

/// Place the Task and report the launch before driving its primary Run.
pub fn run_task(
    cli: &Cli,
    repo: &Path,
    issue: &str,
    options: loopflow_execution::ops::task::TaskProcessOptions,
    json: bool,
) -> Result<()> {
    let (task, start) = loopflow_execution::ops::task::task_place(
        repo,
        issue,
        options,
        cli.task_run_mode(),
        crate::lf::navigation::command_merges,
    )?;
    if !cli.interactive {
        loopflow_execution::ops::task::prepare_conversation_beside(&task);
    }
    let issue = task.identifier.clone();
    let announce = |run: &TaskRun| -> Result<()> {
        loopflow_execution::engine::launch::report(Ok(run));
        if json {
            println!("{}", serde_json::to_string(run)?);
        } else if let Some(text) = run.render() {
            println!("{text}");
        }
        Ok(())
    };
    let (step, merges, cursor) = match start {
        TaskRunStart::Run {
            step,
            merges,
            interrupt_cursor,
        } => (step, merges, interrupt_cursor),
        TaskRunStart::Waiting(step) => return announce(&TaskRun::Waiting { issue, step }),
        TaskRunStart::Ended => return announce(&TaskRun::Ended { issue }),
    };
    drive_primary_graph(cli, &task, &step, cursor, |store, graph, log| {
        let run_id = store
            .run_id_for_attempt(graph)?
            .context("the registered attempt must belong to a Run")?;
        announce(&TaskRun::Running {
            issue,
            run: step.clone(),
            merges,
            run_id,
            graph_process: graph.clone(),
            log: log.map(Path::to_path_buf),
        })
    })
}

/// The step normally records its own end. Fill it in if spawn failed or the
/// child died before it could write the result.
fn record_step_end(
    store: &SqliteStore,
    step: &LfProcessId,
    exit_code: Option<i32>,
    error: Option<&str>,
) {
    if let Err(error) = store.finish_run(
        RunOwner::GraphStep,
        step,
        loopflow_storage::rows::now_unix(),
        exit_code,
        error,
    ) {
        tracing::warn!(%error, %step, "could not record the end of a Graph step");
    }
}

/// A detached run releases its launcher once it is underway.
fn lets_launcher_go(cli: &Cli) -> bool {
    !cli.batch && !cli.interactive && loopflow_execution::os_process::detached::launched()
}

/// A standalone Graph registers itself and saves its own continuation.
#[allow(clippy::too_many_arguments)]
fn execute(
    graph_name: &str,
    items: &[ConcreteStep],
    mut cursor: ExecutionCursor,
    message: Option<&str>,
    cli: &Cli,
    repo: &Path,
    binding: Option<&WorkBinding>,
    continuation: Option<&LfProcessId>,
) -> Result<()> {
    report_outcome(block_on(async {
        let store = open_graph_store().await?;
        let task = binding.and_then(|binding| match &binding.work {
            WorkRef::Task(id) => Some(id.clone()),
            _ => None,
        });
        let interrupt = match &task {
            Some(task) => Some(
                store
                    .latest_task_event(task)
                    .await?
                    .map_or(0, |event| event.id),
            ),
            None => None,
        };
        let launch = graph_process::launch(graph_name, items, journal::current_repo(), repo)?;
        let admission = loopflow_execution::store::admission::lock_task_checkouts(
            &store.sqlite,
            &[repo],
            task.as_ref(),
        )?;
        store
            .sqlite
            .record_graph(&launch, task.as_ref(), continuation)
            .context("could not record the Graph; no steps launched")?;
        drop(admission);
        let running = RunningGraph {
            store,
            process: launch.id,
            graph: graph_name,
            steps: items,
            message,
            cwd: repo,
            launcher: cli,
            task,
            primary: false,
            interrupt,
        };
        running.save_position(&cursor)?;
        let result = drive(&running, &mut cursor).await;
        if !matches!(
            result,
            Ok(GraphOutcome::Completed | GraphOutcome::StoppedAt(_))
        ) {
            if let (Some(step), Ok(Some(run))) = (
                cursor.current_step(items),
                running.store.sqlite.run_id_for_attempt(&running.process),
            ) {
                let step = loopflow_execution::task_graph::step_name(step);
                eprintln!("Retry at {step} with `lf run {run}`.");
            }
        }
        let outcome = result?;
        if let (GraphOutcome::Completed, Some(task)) = (&outcome, &running.task) {
            running.schedule_retirement(task).await?;
        }
        Ok(outcome)
    })?)
}

/// Run `future` to completion from this synchronous command.
fn block_on<T>(future: impl std::future::Future<Output = Result<T>>) -> Result<T> {
    loopflow_execution::runtime::block_on(future)
}

async fn open_graph_store() -> Result<SharedStore> {
    let config = loopflow_execution::store::storage_config_from_env()?;
    Ok(std::sync::Arc::new(
        loopflow_execution::store::open_store(&config).await?,
    ))
}

fn report_outcome(outcome: GraphOutcome) -> Result<()> {
    match outcome {
        // Each stop printed why as it stopped.
        GraphOutcome::Completed | GraphOutcome::StoppedAt(_) => Ok(()),
        GraphOutcome::Interrupted => Err(loopflow_execution::process::CommandExit(130).into()),
        GraphOutcome::Waiting => Err(GraphHeld(
            "Graph stopped before its last step; inspect its history and effects".into(),
        )
        .into()),
        GraphOutcome::Blocked(reason) => {
            Err(GraphHeld(format!("{} {reason}", GraphHeld::BLOCKED_PREFIX)).into())
        }
    }
}

/// Run every step from the first until the Graph completes, stops or blocks.
/// Each retry starts from the last saved cursor.
async fn drive(running: &RunningGraph<'_>, cursor: &mut ExecutionCursor) -> Result<GraphOutcome> {
    let fields = |extra: LfEventFields| LfEventFields {
        graph: Some(running.graph.to_owned()),
        ..extra
    };
    journal::emit(
        running.cwd,
        LfNode::Graph,
        LfEventType::Started,
        fields(LfEventFields::default()),
    );
    let result = {
        let _graph_env = EnvVarGuard::set("LOOPFLOW_GRAPH_NAME", running.graph);
        GraphRunner::new(running)
            .run_with_cursor(running.steps, cursor)
            .await
    };
    let (event, error) = match &result {
        Ok(GraphOutcome::Completed | GraphOutcome::StoppedAt(_)) => (LfEventType::Completed, None),
        Ok(_) => (LfEventType::Escalated, None),
        Err(error) => (LfEventType::Errored, Some(error.to_string())),
    };
    journal::emit(
        running.cwd,
        LfNode::Graph,
        event,
        fields(LfEventFields {
            error,
            ..Default::default()
        }),
    );
    result
}

fn print_pipeline_header(graph_name: &str, items: &[ConcreteStep]) {
    let colors = Colors::new();
    let pipeline = render_pipeline_lines(items)
        .into_iter()
        .map(|line| {
            format!(
                "  {dim}{line}{reset}",
                dim = colors.dim,
                reset = colors.reset
            )
        })
        .collect::<Vec<_>>()
        .join("\n");

    eprintln!(
        "\n{dim}\u{2500}\u{2500} graph {reset}{bold}{name}{reset}\n{pipeline}\n",
        dim = colors.dim,
        reset = colors.reset,
        bold = colors.bold,
        name = graph_name,
        pipeline = pipeline,
    );
}

fn render_pipeline_lines(items: &[ConcreteStep]) -> Vec<String> {
    let mut lines = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let suffix = return_target(items, index).map(|target| {
            format!(
                " (returns to {})",
                loopflow_execution::task_graph::step_name(&items[target])
            )
        });
        let suffix = suffix.as_deref().unwrap_or("");
        match item {
            ConcreteStep::Skill(skill) => lines.push(format!("{}{suffix}", skill.skill.name())),
            ConcreteStep::Breakpoint(stop) => {
                lines.push(format!("checkpoint: {}{suffix}", stop.name))
            }
            ConcreteStep::Command(command) => lines.push(command.item.to_string()),
            ConcreteStep::Xor(branch) => lines.extend(render_branch_lines(branch)),
        }
    }
    lines
}

fn render_branch_lines(branch: &ConcreteXor) -> Vec<String> {
    let mut lines = vec![format!("[xor via {}]", branch.router.name())];
    let paths = &branch.paths;
    for (index, (key, path)) in paths.iter().enumerate() {
        let nested = render_pipeline_lines(&path.steps);
        let branch_prefix = tree_prefix(index, paths.len());
        if nested.is_empty() {
            lines.push(format!("{branch_prefix} {key}"));
            continue;
        }

        let nested_chain = nested.join(" → ");
        lines.push(format!("{branch_prefix} {key} → {nested_chain}"));
    }

    lines
}

fn tree_prefix(index: usize, total: usize) -> &'static str {
    if index + 1 == total {
        "└─"
    } else {
        "├─"
    }
}

/// The executor records the Graph and its steps. Each step
/// is an ordinary command run as a child process; its result is read from the
/// Process that child registered.
struct RunningGraph<'a> {
    store: SharedStore,
    process: loopflow_model::id::LfProcessId,
    graph: &'a str,
    steps: &'a [ConcreteStep],
    message: Option<&'a str>,
    cwd: &'a Path,
    launcher: &'a Cli,
    task: Option<loopflow_model::id::WorkId>,
    /// Only the primary Graph moves the Task's cursor.
    primary: bool,
    /// The Task's latest interrupt when its run began; a later one stops the Graph.
    interrupt: Option<i64>,
}

/// How a step's process ended, before any answer is read.
enum StepExit {
    Finished,
    /// Held for a person or a watcher: the Graph stops here without a retry.
    Held,
    /// Someone interrupted the Task: the Graph starts nothing further.
    Interrupted,
}

/// What a child of the Graph process is: whether an interrupted Task may end
/// it early, and whether it is a step at all.
#[derive(Clone, Copy)]
enum StepKind<'a> {
    /// An agent turn ends at once; its Session records the interruption.
    Agent(&'a ExecutionCursor),
    /// An operation always finishes: stopping one midway strands its work.
    Operation(&'a ExecutionCursor),
    /// The commit after a skill step always finishes too, and is no step:
    /// the Graph's steps stay the ones it declares.
    Commit,
}

impl RunningGraph<'_> {
    async fn schedule_retirement(&self, task: &loopflow_model::id::WorkId) -> Result<()> {
        let task = self
            .store
            .get_task(task)
            .await?
            .context("Graph Task disappeared")?;
        loopflow_execution::ops::task::retirement::schedule(&self.store, &task).await?;
        Ok(())
    }

    async fn finish_primary(
        &self,
        task: &Task,
        cursor: ExecutionCursor,
        outcome: GraphOutcome,
    ) -> Result<()> {
        let current = cursor.current_step(self.steps);
        let step = match (&outcome, current) {
            (GraphOutcome::Completed, _) => loopflow_execution::task_graph::END,
            (GraphOutcome::StoppedAt(step), _) => step.as_str(),
            (GraphOutcome::Blocked(_), Some(ConcreteStep::Breakpoint(stop))) => &stop.name,
            _ => return report_outcome(outcome),
        };
        let review = matches!(current, Some(ConcreteStep::Breakpoint(_)))
            .then(|| self.breakpoint_handoff(step, cursor))
            .transpose()?;
        if let Some(steer) =
            self.store
                .sqlite
                .arrive_task_graph(&task.id, &self.process, step, review)?
        {
            eprintln!("{}", steer.text);
        }
        let completed = matches!(outcome, GraphOutcome::Completed);
        report_outcome(outcome)?;
        // A later failure settling the Task cannot undo a successful Run.
        self.store.sqlite.finish_run(
            RunOwner::GraphRun,
            &self.process,
            loopflow_storage::rows::now_unix(),
            Some(0),
            None,
        )?;
        if completed {
            self.schedule_retirement(&task.id).await?;
        }
        loopflow_execution::ops::task::settle_pending_completion(&self.store, &mut task.clone())
            .await?;
        Ok(())
    }

    fn position(&self, cursor: &ExecutionCursor) -> Result<String> {
        Ok(serde_json::to_string(&GraphCheckpoint {
            graph: CapturedGraph {
                name: self.graph.to_owned(),
                steps: self.steps.to_vec(),
                ephemeral: false,
                leaves_work_open: false,
            },
            cursor: cursor.clone(),
            message: self.message.map(str::to_owned),
            position: (cursor.index < self.steps.len())
                .then(|| location(self.steps, cursor))
                .transpose()?,
        })?)
    }

    fn save_position(&self, cursor: &ExecutionCursor) -> Result<()> {
        self.store
            .sqlite
            .save_standalone_position(&self.process, &self.position(cursor)?)?;
        Ok(())
    }

    /// Reserve the step about to spawn under the id minted for it, so the
    /// step finds its row however fast it ends.
    fn reserve_step(&self, step: &LfProcessId, cursor: &ExecutionCursor) -> Result<()> {
        let position = location(self.steps, cursor)?;
        let start = loopflow_storage::graph_process::ExecutionStart::reserved(
            loopflow_storage::rows::now_unix(),
        );
        self.store
            .sqlite
            .record_graph_step(&self.process, step, &position, &start)?;
        Ok(())
    }

    async fn before_step(
        &self,
        cursor: &ExecutionCursor,
        label: &str,
    ) -> Result<Option<SkillOutcome>> {
        if let Some(step) = self.stopped_landing(cursor)? {
            return Ok(Some(SkillOutcome::StopsAt(step)));
        }
        if self.interrupted() {
            eprintln!("Graph {} interrupted before {label}.", self.graph);
            return Ok(Some(SkillOutcome::Interrupted));
        }
        tracker_events::sync_repository(&self.store, &self.cwd.to_string_lossy()).await;
        Ok(None)
    }

    /// Where a Task run waits instead of merging: the step about to run merges
    /// and the current off mark still needs a review. Read when the step is reached, so a stop
    /// made mid-run counts; an unreadable mark fails the step.
    fn stopped_landing(&self, cursor: &ExecutionCursor) -> Result<Option<String>> {
        let Some(task) = self.task.as_ref().filter(|_| self.primary) else {
            return Ok(None);
        };
        let Some(step) = cursor.current_step(self.steps).and_then(|step| {
            loopflow_execution::task_graph::landing_name(
                step,
                crate::lf::navigation::command_merges,
            )
        }) else {
            return Ok(None);
        };
        let Some(stop) = self
            .store
            .sqlite
            .task_auto(task)?
            .filter(|mark| cursor.stops_at_landing(Some(mark)))
        else {
            return Ok(None);
        };
        let issue = self
            .store
            .sqlite
            .task(task)?
            .map(|task| task.identifier)
            .ok_or_else(|| anyhow::anyhow!("Task {task} is not recorded"))?;
        eprintln!(
            "{}",
            loopflow_execution::ops::task::auto::landing_wait(
                &step,
                &stop,
                &issue,
                loopflow_execution::task_graph::review_before_landing(self.steps, &step)
            )
        );
        Ok(Some(step))
    }

    /// Whether someone interrupted this Graph's Task after its run began.
    fn interrupted(&self) -> bool {
        let (Some(task), Some(cursor)) = (&self.task, self.interrupt) else {
            return false;
        };
        match self.store.sqlite.task_graph_stopped_since(task, cursor) {
            Ok(stopped) => stopped,
            Err(error) => {
                tracing::warn!(%error, "failed to read Task interrupts");
                false
            }
        }
    }

    /// Run `lf <args>` as a child and record its Process as this Graph's next
    /// step, unless it is the commit that follows one.
    async fn spawn(
        &self,
        label: &str,
        kind: StepKind<'_>,
        args: &[String],
    ) -> Result<(StepExit, Option<loopflow_model::id::LfProcessId>)> {
        if self.interrupted() {
            eprintln!("Graph {} interrupted before {label}.", self.graph);
            return Ok((StepExit::Interrupted, None));
        }
        static STEP_PID: AtomicU32 = AtomicU32::new(0);
        static CLEANUP: std::sync::Once = std::sync::Once::new();
        CLEANUP.call_once(|| {
            loopflow_execution::agent::register_interrupt_cleanup(|| {
                let pid = STEP_PID.load(Ordering::Acquire);
                if pid != 0 {
                    loopflow_execution::platform::kill_process(pid);
                }
            })
        });
        // The absolute selected path becomes argv[0] in the child's Process record.
        let mut command =
            tokio::process::Command::new(loopflow_execution::os_process::resolve_lf_binary()?);
        command.current_dir(self.cwd);
        if let Some(task) = self.task.as_ref().filter(|_| self.primary) {
            // A Run can be started from another Task's conversation.
            command.env(
                loopflow_execution::ops::WORK_DECLARATION_ENV,
                format!("task:{task}"),
            );
            command.env_remove(loopflow_execution::ops::task::TASK_SOURCE_ENV);
        }
        command.env(graph_process::GRAPH_ID_ENV, self.process.as_str());
        // The step runs as the id this Graph mints and records for it.
        let run = LfProcessId::default();
        command.env(
            loopflow_execution::journal::LF_EXECUTION_ID_ENV,
            run.as_str(),
        );
        let agent = matches!(kind, StepKind::Agent(_));
        command.env(
            loopflow_execution::journal::GRAPH_STEP_ENV,
            if self.primary { "worker" } else { "bare" },
        );
        command.env_remove(graph_process::TASK_RECOVERY_RUN_ENV);
        if self.launcher.verbose {
            command.arg("--verbose");
        }
        command.args(args);
        let step = match kind {
            StepKind::Agent(cursor) | StepKind::Operation(cursor) => {
                self.reserve_step(&run, cursor)?;
                Some(run)
            }
            StepKind::Commit => {
                loopflow_execution::config::settings::independent_agent(command.as_std_mut())?;
                None
            }
        };
        let configured_jobs = loopflow_execution::config::load_config_or_default(Some(self.cwd))
            .machine
            .jobs;
        let running_steps = self
            .store
            .sqlite
            .running_graph_step_count()
            .unwrap_or(1)
            .max(1);
        let jobs = compute_step_jobs(available_cores(), running_steps, configured_jobs);
        apply_step_resource_budget(&mut command, jobs);
        // Once reserved, the step ends with whatever stopped it from starting.
        let spawned = (|| -> Result<_> {
            let admission = loopflow_execution::store::admission::lock_task_checkouts(
                &self.store.sqlite,
                &[self.cwd],
                self.task.as_ref(),
            )?;
            let output = loopflow_execution::terminal_output::TerminalOutput::for_child(
                command.as_std_mut(),
            )?;
            let child = command.spawn().context("could not execute Graph step")?;
            Ok((admission, output, child))
        })();
        let (admission, output, mut child) = match spawned {
            Ok(spawned) => spawned,
            Err(error) => {
                if let Some(id) = step {
                    let message = format!("{error:#}");
                    record_step_end(&self.store.sqlite, &id, None, Some(&message));
                    return Err(FailedStep {
                        id,
                        unlaunched: agent,
                        message,
                    }
                    .into());
                }
                return Err(error);
            }
        };
        STEP_PID.store(child.id().unwrap_or_default(), Ordering::Release);
        drop(admission);
        if let (Some(step), Some(pid)) = (&step, child.id()) {
            let birth = loopflow_execution::process::os_process::process_started_at(pid)
                .ok()
                .flatten();
            // Once spawned, wait for the child even if recording its PID fails.
            // Returning early here would retry while the first child still runs.
            if let Err(error) = self.store.sqlite.record_graph_step_pid(step, pid, birth) {
                tracing::warn!(%error, %step, "could not record the Graph step PID");
            }
        }
        let mut watch = tokio::time::interval(std::time::Duration::from_secs(1));
        watch.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let directions = tracker_events::watch_owned_work(self.task.clone());
        tokio::pin!(directions);
        let mut signalled = false;
        let status = loop {
            tokio::select! {
                status = child.wait() => break status,
                _ = &mut directions, if agent && self.task.is_some() => {},
                _ = watch.tick(), if agent && !signalled => {
                    if self.interrupted() {
                        if let Some(pid) = child.id() {
                            loopflow_execution::platform::kill_process(pid);
                        }
                        signalled = true;
                    }
                }
            }
        };
        STEP_PID.store(0, Ordering::Release);
        drop(output);
        // A step that died before writing its end leaves what this Graph saw.
        if let Some(step) = &step {
            let (code, error) = match &status {
                Ok(status) => (status.code(), None),
                Err(error) => (
                    None,
                    Some(format!("could not wait for Graph step: {error}")),
                ),
            };
            record_step_end(&self.store.sqlite, step, code, error.as_deref());
        }
        // A new installation can select a newer child. Never read its result
        // through an older schema.
        self.store
            .sqlite
            .validate_current_schema(&loopflow_execution::store::migrations::build())
            .with_context(|| {
                format!(
                    "this Graph run cannot read the result of {label}; inspect the step and its effects with a compatible lf before launching further work"
                )
            })?;
        let status = status.context("could not execute Graph step")?;
        // An interrupted agent ends at once; a draining operation finishes and
        // records its own exit so the runner advances past it before stopping.
        if signalled || (agent && self.interrupted()) {
            eprintln!("Graph {} interrupted at {label}.", self.graph);
            // Someone stopped it: a wait it was in no longer starts it again.
            if let Some(step) = &step {
                self.store.sqlite.end_agent_limit_wait(step)?;
            }
            return Ok((StepExit::Interrupted, step));
        }
        match status.code() {
            Some(0) => Ok((StepExit::Finished, step)),
            Some(130) if !agent => Ok((StepExit::Interrupted, step)),
            // A turn someone else interrupted, such as a native takeover, is held.
            Some(3 | 130) => Ok((StepExit::Held, step)),
            _ => {
                let mut message = format!("{label} process exited with {status}");
                let Some(id) = step else {
                    anyhow::bail!(message)
                };
                let captured = self.store.sqlite.process_input(&id)?;
                let unlaunched = agent && captured.is_none();
                if let Some((_, input, _)) = captured {
                    if let Some(end) = self.store.sqlite.input_turn_end(&input)? {
                        if end.status.as_deref() == Some("interrupted") {
                            return Ok((StepExit::Held, Some(id)));
                        }
                        if let Some(error) = end.error {
                            message = format!("{label}: {error}");
                        }
                    }
                }
                Err(FailedStep {
                    id,
                    unlaunched,
                    message,
                }
                .into())
            }
        }
    }

    fn breakpoint_controls(&self, cursor: &ExecutionCursor) -> Option<String> {
        let work = self.task.as_ref()?;
        let page = self
            .store
            .sqlite
            .step_page_path(cursor.producer.as_ref()?)
            .inspect_err(
                |error| tracing::warn!(%work, %error, "could not locate breakpoint Review page"),
            )
            .ok()??;
        super::work::review_controls(work, self.cwd, &page)
    }

    fn breakpoint_handoff(&self, step: &str, cursor: ExecutionCursor) -> Result<BreakpointHandoff> {
        let mut text = self.breakpoint_review(step, &cursor)?;
        text.push_str("\nPresent the result, links, proposed next action and questions in this conversation. Discuss questions here.");
        let mut suffix = if let Some(lines) = self.breakpoint_controls(&cursor) {
            text.push_str(&format!("\n    Open review controls\n      {lines}\nWhen the person chooses, send the chosen lines with `"));
            String::from(" --reason - <<'EOF'`. Put rationale on a separate line and close with EOF on its own line.")
        } else {
            text.push_str(" When the person chooses, continue with `");
            String::from(" --reason <their-reply-and-selected-option>`.")
        };
        let (body, leaf) = cursor.current_body(self.steps);
        if return_target(body, leaf.index).is_some() {
            suffix.push_str(" To change the loop decision, include `--decision advance` or `--decision iterate`.");
        }
        let position = location(self.steps, &cursor)?;
        let arrival = loopflow_execution::store::task_work::BreakpointArrival {
            id: self.process.clone(),
            cursor,
            graph_process: Some(self.process.clone()),
            position: Some(position),
        };
        Ok(BreakpointHandoff {
            record: serde_json::to_string(&arrival)?,
            before_command: text,
            after_command: suffix,
        })
    }

    fn breakpoint_review(&self, name: &str, cursor: &ExecutionCursor) -> Result<String> {
        let mut lines = vec![format!("Breakpoint {name}")];
        let body = if let Some(verdict) = &cursor.leaf().progress.verdict {
            // A blocked verdict's summary is its reason, which the `Blocked:`
            // line below states.
            (verdict.decision != GraphDecision::Blocked).then(|| verdict.summary.clone())
        } else if let Some(process) = &cursor.producer {
            let result = match self.store.sqlite.process_input(process)? {
                Some((_, input, _)) => {
                    match loopflow_execution::transcript::answer::input_final_answer_for_people(
                        &self.store.sqlite,
                        &input,
                    ) {
                        Ok(Some(answer)) => answer,
                        Ok(None) => format!("Step {process} finished without a recorded answer."),
                        Err(error) => format!("Answer unavailable for {input}: {error}"),
                    }
                }
                None => self.recorded_step_result(process)?,
            };
            Some(result)
        } else {
            None
        };
        if let Some(body) = body {
            let artifacts = resolve_artifact_links(self.cwd, &body);
            lines.push(body);
            lines.extend(artifacts);
        }
        let mut blocked_links = Vec::new();
        lines.push(match cursor.clone().after_step(self.steps) {
            Ok(next) if next.index == self.steps.len() => "Continuing finishes the Graph.".into(),
            Ok(next) => {
                let (body, leaf) = next.current_body(self.steps);
                match &body[leaf.index] {
                    ConcreteStep::Breakpoint(stop) => {
                        format!("Continuing reaches breakpoint {}.", stop.name)
                    }
                    step => format!(
                        "Continuing runs {}.",
                        loopflow_execution::task_graph::step_name(step)
                    ),
                }
            }
            Err(error) => {
                let reason = format!("Blocked: {error}");
                blocked_links = resolve_artifact_links(self.cwd, &reason);
                reason
            }
        });
        lines.extend(blocked_links);
        Ok(lines.join("\n"))
    }

    fn recorded_step_result(&self, process: &LfProcessId) -> Result<String> {
        let Some((graph_id, detail)) = self.store.sqlite.graph_step_detail(process)? else {
            return Ok(format!("Step {process} completed."));
        };
        let label = if detail.label.is_empty() {
            format!("Step {process}")
        } else {
            format!("{} ({process})", detail.label)
        };
        let outcome = detail.outcome.as_deref().unwrap_or("completed");
        let exit = detail
            .exit_code
            .map_or_else(String::new, |code| format!(" (exit {code})"));
        let mut result = format!("{label} · {outcome}{exit}.");
        if let Some(error) = &detail.error {
            result.push(' ');
            result.push_str(error);
        }
        let log = loopflow_execution::process::launch_log::graph_log_path(graph_id.as_str());
        if log.is_file() {
            result.push_str(&format!("\nLog: {}", log.display()));
        }
        Ok(result)
    }

    /// The Session a step's Process opened and the answer its turn returned.
    fn answer(
        &self,
        label: &str,
        step: Option<&loopflow_model::id::LfProcessId>,
    ) -> Result<(String, Option<String>)> {
        let step = step.with_context(|| format!("{label} registered no step"))?;
        let (session, input, _) =
            self.store.sqlite.process_input(step)?.with_context(|| {
                format!("{label} step {} captured no Session input", step.as_str())
            })?;
        let answer =
            loopflow_execution::transcript::answer::input_final_answer(&self.store.sqlite, &input)?;
        Ok((session, answer))
    }
}

/// Resolve scratch artifact references on the execution Machine.
/// When a referenced file is missing, report what is available instead.
fn resolve_artifact_links(cwd: &Path, text: &str) -> Vec<String> {
    if !text.contains(scratch::DIRECTORY) {
        return Vec::new();
    }
    let root = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
    let referenced = extract_scratch_paths(&root, text);
    if referenced.is_empty() {
        return Vec::new();
    }
    let link = |rel: &str| format!("- {rel} ({})", root.join(rel).display());
    let mut existing = Vec::new();
    let mut missing = Vec::new();
    for rel in referenced {
        if root.join(rel).is_file() {
            existing.push(link(rel));
        } else {
            missing.push(rel);
        }
    }
    let mut sections = Vec::new();
    if !existing.is_empty() {
        sections.push(format!("Artifacts:\n{}", existing.join("\n")));
    }
    if !missing.is_empty() {
        sections.push(format!("Missing artifacts: {}", missing.join(", ")));
        let available = available_scratch_artifacts(&root, 20);
        if available.is_empty() {
            sections.push(format!(
                "No artifacts exist under {}/ yet.",
                scratch::DIRECTORY
            ));
        } else {
            let listing = available
                .into_iter()
                .map(|rel| link(&rel))
                .collect::<Vec<_>>()
                .join("\n");
            sections.push(format!("Available in {}/:\n{listing}", scratch::DIRECTORY));
        }
    }
    sections
}

fn extract_scratch_paths<'a>(root: &Path, text: &'a str) -> Vec<&'a str> {
    let mut paths = Vec::new();
    for token in text.split(|ch: char| {
        ch.is_whitespace() || matches!(ch, '`' | '"' | '\'' | '(' | ')' | '[' | ']' | '<' | '>')
    }) {
        let token = token.trim_end_matches(['.', ',', ';', ':']);
        let path = Path::new(token);
        let path = if path.is_absolute() {
            let Ok(relative) = path.strip_prefix(root) else {
                continue;
            };
            relative
        } else {
            path.strip_prefix(".").unwrap_or(path)
        };
        let Ok(artifact) = path.strip_prefix(scratch::DIRECTORY) else {
            continue;
        };
        let Some(relative) = path.to_str() else {
            continue;
        };
        if !token.ends_with('/')
            && artifact.file_name().is_some()
            && artifact
                .components()
                .all(|component| matches!(component, std::path::Component::Normal(_)))
            && !paths.contains(&relative)
        {
            paths.push(relative);
        }
    }
    paths
}

fn available_scratch_artifacts(root: &Path, limit: usize) -> Vec<String> {
    // Scratch is normally gitignored. Follow artifact links while the walker skips cycles.
    let mut found: Vec<_> = ignore::WalkBuilder::new(root.join(scratch::DIRECTORY))
        .standard_filters(false)
        .hidden(true)
        .follow_links(true)
        .build()
        .skip(1)
        .flatten()
        .filter(|entry| entry.file_type().is_some_and(|kind| kind.is_file()))
        .filter_map(|entry| {
            let relative = entry.path().strip_prefix(root).ok()?;
            relative.to_str().map(str::to_owned)
        })
        .collect();
    found.sort();
    found.truncate(limit);
    found
}

/// The JSON value a final answer carries: the answer itself, or the object
/// inside the prose or code fence a provider wrapped it in.
fn answer_value(text: &str) -> Result<serde_json::Value, String> {
    let invalid = || "final output must be JSON".to_owned();
    serde_json::from_str(text.trim()).or_else(|_| {
        let start = text.find('{').ok_or_else(invalid)?;
        let end = text.rfind('}').ok_or_else(invalid)?;
        serde_json::from_str(text.get(start..=end).ok_or_else(invalid)?).map_err(|_| invalid())
    })
}

#[cfg(test)]
static TEST_AVAILABLE_CORES: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

fn available_cores() -> usize {
    #[cfg(test)]
    {
        let override_cores = TEST_AVAILABLE_CORES.load(std::sync::atomic::Ordering::Relaxed);
        if override_cores > 0 {
            return override_cores;
        }
    }
    std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(1)
}

fn compute_step_jobs(cores: usize, running_steps: usize, configured_jobs: Option<usize>) -> usize {
    if let Some(cap) = configured_jobs {
        return cap.max(1);
    }
    (cores / running_steps.max(1)).max(2)
}

fn apply_step_resource_budget(command: &mut tokio::process::Command, jobs: usize) {
    let jobs_text = jobs.to_string();
    for (key, value) in [
        ("CARGO_BUILD_JOBS", jobs_text.as_str()),
        ("NEXTEST_TEST_THREADS", jobs_text.as_str()),
        ("LF_JOBS", jobs_text.as_str()),
    ] {
        if std::env::var_os(key).is_none() {
            command.env(key, value);
        }
    }
    if std::env::var_os("MAKEFLAGS").is_none() {
        command.env("MAKEFLAGS", format!("-j{jobs}"));
    }
    #[cfg(unix)]
    {
        // SAFETY: getpriority and setpriority are async-signal-safe syscalls.
        unsafe {
            command.pre_exec(|| {
                const TARGET_NICE: libc::c_int = 5;
                #[cfg(target_os = "macos")]
                let errno_ptr = libc::__error();
                #[cfg(target_os = "linux")]
                let errno_ptr = libc::__errno_location();
                *errno_ptr = 0;
                let current = libc::getpriority(libc::PRIO_PROCESS, 0);
                if *errno_ptr != 0 || current < TARGET_NICE {
                    let _ = libc::setpriority(libc::PRIO_PROCESS, 0, TARGET_NICE);
                }
                Ok(())
            });
        }
    }
}

impl RunningGraph<'_> {
    /// Every skill step's edits become one commit, written and pushed by a
    /// child `lf commit --step` (which also pushes commits the skill made
    /// itself), so its message-writing agent runs in a Process of its own.
    /// The commit is no step: it adds none to the Graph's record. A Graph
    /// contributing to a Task that another run carries leaves the checkout's
    /// edits to that run. Best-effort: the next step runs either way.
    async fn commit_step(&self, step: &str) {
        let contribution = self.task.is_some() && !self.primary;
        if contribution
            || !matches!(
                loopflow_execution::git::intervention_state(self.cwd),
                Ok(None)
            )
            || !loopflow_execution::ops::step_commit_pending(self.cwd)
        {
            return;
        }
        let args = ["commit", "--step", step].map(str::to_owned);
        if let Err(error) = self.spawn("commit", StepKind::Commit, &args).await {
            tracing::warn!(%step, %error, "could not commit the step's edits");
        }
    }
}

#[async_trait]
impl SkillExecutor for &RunningGraph<'_> {
    fn continue_at_breakpoint(
        &self,
        stop: &loopflow_execution::graph::Breakpoint,
        cursor: &ExecutionCursor,
    ) -> Result<bool> {
        if self.launcher.batch {
            return Ok(true);
        }
        if let Some(task) = self.task.as_ref().filter(|_| self.primary) {
            return Ok(self
                .store
                .sqlite
                .task_auto(task)?
                .is_some_and(|mark| mark.state == AutoState::On));
        }
        let review = self.breakpoint_review(&stop.name, cursor)?;
        self.store
            .sqlite
            .park_graph(&self.process, &self.position(cursor)?)?;
        eprintln!("{review}");
        let run = self
            .store
            .sqlite
            .run_id_for_attempt(&self.process)?
            .context("a parked attempt belongs to a Run")?;
        let stop = self.store.sqlite.standalone_generation(&run)?;
        eprintln!("Continue with `lf run {run}@{stop}`.");
        let (body, leaf) = cursor.current_body(self.steps);
        if return_target(body, leaf.index).is_some() {
            eprintln!(
                "Answer `advance` or `iterate` in place of `continue` to change the loop decision."
            );
        }
        eprintln!("Add `--reason <direction>` to pass feedback.");
        Ok(false)
    }

    async fn checkpoint(&self, cursor: &ExecutionCursor) -> Result<()> {
        // A Task run that fails starts again here, not where it began. A stale
        // cursor reruns finished steps; that beats failing a finished step.
        if let Some(task) = self.task.as_ref().filter(|_| self.primary) {
            if let Err(error) = loopflow_execution::store::task_work::advance_task_graph_run(
                &self.store.sqlite,
                task,
                &self.process,
                cursor,
            ) {
                tracing::warn!(%task, %error, "could not record where the Task run goes on");
            }
        } else if let Err(error) = self.save_position(cursor) {
            tracing::warn!(%error, "could not save standalone Flow position");
        }
        Ok(())
    }

    async fn run_skill(
        &self,
        skill: &ConcreteSkill,
        cursor: &ExecutionCursor,
    ) -> Result<(SkillOutcome, Option<loopflow_model::id::LfProcessId>)> {
        let name = skill.skill.name();
        if let Some(outcome) = self.before_step(cursor, name).await? {
            return Ok((outcome, None));
        }
        print_step_progress(cursor, self.steps.len(), name);
        let mut message = self.message.unwrap_or_default().to_owned();
        let (body, leaf) = cursor.current_body(self.steps);
        if let Some((edge, start)) = loopflow_execution::graph::decision_edge(body, leaf.index)
            .and_then(|edge| return_target(body, edge).map(|start| (edge, start)))
        {
            let traversals = leaf.progress.repeats.get(&edge.to_string());
            let pass = u64::from(traversals.copied().unwrap_or(0)) + 1;
            let steps = leaf.index - start + 1;
            let target = loopflow_execution::task_graph::step_name(&body[start]);
            message.push_str(&format!(
                "\n\nDecision pass {pass}. Iterating repeats {steps} steps, back to {target}."
            ));
            if pass > 1 {
                message.push_str("\nCompare what the preceding pass set out to do with what changed or was learned. Say when earlier results are missing.");
            }
        }
        if let Some(direction) = leaf.progress.step_direction() {
            message.push_str(&format!(
                "\n\nPrevious step feedback or iteration direction:\n{direction}"
            ));
        }
        let output = GraphOutput::append_step_instructions(body, leaf.index, &mut message);
        let mut step_cli = self.launcher.process_options();
        // spawn carries verbosity for skills, operations, and correction turns.
        step_cli.verbose = false;
        step_cli.interactive = false;
        step_cli.batch = true;
        // The child receives this occurrence's captured source, not a later
        // catalog selection. Keep the file alive through every child/readback.
        let mut input = tempfile::NamedTempFile::new()?;
        serde_json::to_writer(
            &mut input,
            &loopflow_execution::skills::invocation::SkillInvocation {
                skill: skill.skill.resolved()?,
                arguments: self.message.unwrap_or_default().to_string(),
            },
        )?;
        let mut args = step_cli.step_args();
        // A Task run's step is the Task's own conversation, not a bare `lf`
        // in its checkout, so it names the Task.
        if let Some(task) = self.task.as_ref().filter(|_| self.primary) {
            args.extend(["--work".to_owned(), task.to_string()]);
        }
        args.extend(
            loopflow_execution::engine::graph::run_argv(
                loopflow_execution::definition::DefinitionKind::Skill,
                name,
                (!message.trim().is_empty()).then_some(message.as_str()),
            )
            .into_iter()
            .map(str::to_owned),
        );
        let mut args = loopflow_execution::graph::step_command(
            Some(input.path()),
            output.as_ref().map(GraphOutput::schema).as_ref(),
            args,
        );
        // An invalid answer is corrected in the same conversation, twice at most.
        for turn in 1.. {
            let (exit, step) = self.spawn(name, StepKind::Agent(cursor), &args).await?;
            match exit {
                StepExit::Finished => {}
                StepExit::Held => return Ok((SkillOutcome::Waiting, None)),
                StepExit::Interrupted => return Ok((SkillOutcome::Interrupted, None)),
            }
            self.commit_step(name).await;
            let Some(output) = &output else {
                return Ok((SkillOutcome::Completed, step));
            };
            let (conversation, answer) = self.answer(name, step.as_ref())?;
            let error = match answer {
                None => "final output is absent".to_owned(),
                Some(text) => match answer_value(&text).and_then(|value| output.decode(&value)) {
                    Ok(outcome) => return Ok((outcome, step)),
                    Err(error) => error,
                },
            };
            anyhow::ensure!(
                turn < 3,
                "structured output validation exhausted after {turn} successful turns: {error}"
            );
            args = loopflow_execution::graph::step_command(None, Some(&output.schema()), [
                "--batch".to_owned(),
                "steer".to_owned(),
                conversation,
                format!("The previous final output was invalid: {error}. Return a corrected value using the declared schema; preserve the preceding work.{}", output.instructions()),
            ]);
        }
        unreachable!("the correction loop returns or fails")
    }

    /// The operation is its own `lf` command; the Graph process reads how it ended.
    async fn run_command(
        &self,
        ops: &loopflow_execution::graph::ConcreteCommand,
        cursor: &ExecutionCursor,
    ) -> Result<(SkillOutcome, Option<loopflow_model::id::LfProcessId>)> {
        let label = ops.item.display_name();
        if let Some(outcome) = self.before_step(cursor, &label).await? {
            return Ok((outcome, None));
        }
        eprintln!("op: {label}");
        let argv = ops.item.argv();
        let args: Vec<String> = argv.into_iter().skip(1).collect();
        let (exit, process) = self
            .spawn(&label, StepKind::Operation(cursor), &args)
            .await?;
        match exit {
            StepExit::Finished => {}
            StepExit::Held => return Ok((SkillOutcome::Waiting, None)),
            StepExit::Interrupted => return Ok((SkillOutcome::Interrupted, None)),
        }
        Ok((SkillOutcome::Completed, process))
    }
}

fn print_step_progress(cursor: &ExecutionCursor, total: usize, name: &str) {
    let index = cursor.child.is_none().then_some(cursor.index);
    loopflow_execution::transport::report(loopflow_model::program_status::State::Clear, true, None);
    loopflow_execution::transport::report(
        loopflow_model::program_status::State::Working,
        true,
        index.map(|index| (index * 100 / total.max(1)) as u8),
    );
    let position = match index {
        Some(index) => format!("{}/{total}", index + 1),
        None => "*".to_owned(),
    };
    let colors = Colors::new();
    eprintln!(
        "{dim}[{position}]{reset} {bold}{name}{reset}",
        dim = colors.dim,
        reset = colors.reset,
        bold = colors.bold,
    );
}

#[cfg(test)]
mod tests {
    use super::render_pipeline_lines;
    use loopflow_execution::graph::ConcreteStep;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn checkpoint_reason_is_consumed_before_launching_steps() {
        use super::{take_answered_reason, ANSWERED_REASON_ENV};
        let _env = crate::test_ambient::EnvGuard::clear(&[ANSWERED_REASON_ENV]);
        std::env::set_var(ANSWERED_REASON_ENV, "-");
        assert_eq!(take_answered_reason().as_deref(), Some("-"));
        assert!(std::env::var_os(ANSWERED_REASON_ENV).is_none());
    }

    /// Record the Graph run `execute` writes before any step, which each
    /// step's row references.
    fn record_run(running: &super::RunningGraph<'_>) {
        let mut launch =
            loopflow_storage::test_fixture::graph_launch(&running.process, running.graph);
        launch.compiled =
            loopflow_execution::graph::compiled::compile(running.graph, running.steps);
        launch.started.started_at = 0;
        running
            .store
            .sqlite
            .record_graph(&launch, running.task.as_ref(), None)
            .unwrap();
    }

    #[test]
    fn linear_on_demand_graph_steps_acquire_before_spawning() {
        use crate::lf::Cli;
        use clap::Parser;
        use loopflow_execution::graph::runner::{ExecutionCursor, SkillExecutor, SkillOutcome};
        use loopflow_execution::graph::{
            compile_graph, parse_inline_graph, Command, ConcreteCommand,
        };
        use loopflow_execution::test_support::planning_tasks::{
            mark_issue_updated, with_planning_task,
        };
        use std::os::unix::fs::PermissionsExt;

        with_planning_task(|runtime, fixture, repo, task, state| {
            let _env = crate::test_ambient::EnvGuard::clear(&["LF_BIN"]);
            let child = fixture.directory.path().join("lf-step");
            fs::write(
                &child,
                format!(
                    r#"#!/usr/bin/env python3
import json, sqlite3, sys
if '__step' in sys.argv:
    with open(sys.argv[sys.argv.index('--skill-input') + 1]) as stream:
        invocation = json.load(stream)
    skill = invocation['skill']
    assert skill['content'].strip().endswith('Saved addition')
    assert skill['content'].strip() != 'Saved addition'
    assert skill['action_style'] == 'exploratory'
    assert skill['occurrence']['values']['action_style'] == 'exploratory'
    assert invocation['arguments'] == 'original request'
    assert any('follow-up' in arg for arg in sys.argv)
with sqlite3.connect({}) as db:
    title, = db.execute('SELECT issue_title FROM tasks WHERE id=?', ({},)).fetchone()
assert title == 'Acquired before step', title
"#,
                    serde_json::to_string(&fixture.database).unwrap(),
                    serde_json::to_string(task.id.as_str()).unwrap(),
                ),
            )
            .unwrap();
            fs::set_permissions(&child, fs::Permissions::from_mode(0o755)).unwrap();
            std::env::set_var("LF_BIN", &child);
            let cli = Cli::try_parse_from(["lf", "--batch"]).unwrap();
            let skills = repo.join(".lf/skills");
            fs::create_dir_all(&skills).unwrap();
            let path = skills.join("probe.md");
            fs::write(&path, "---\nextends: lf:implement\n---\nSaved addition").unwrap();
            let graph =
                parse_inline_graph("- step: {name: probe, action_style: exploratory}", repo)
                    .unwrap();
            let [ConcreteStep::Skill(skill)] = &compile_graph(&graph, repo).unwrap()[..] else {
                panic!("expected skill")
            };
            fs::remove_file(path).unwrap();
            let command = ConcreteCommand {
                item: Command {
                    command: "context".into(),
                    args: Vec::new(),
                },
                sources: Vec::new(),
            };
            let steps = [
                ConcreteStep::Skill(skill.clone()),
                ConcreteStep::Command(command.clone()),
            ];
            let running = super::RunningGraph {
                store: fixture.store.clone(),
                process: loopflow_model::id::LfProcessId::new(),
                graph: "probe",
                steps: &steps,
                message: Some("original request"),
                cwd: repo,
                launcher: &cli,
                task: None,
                primary: false,
                interrupt: None,
            };
            record_run(&running);
            runtime.block_on(async {
                let conn = rusqlite::Connection::open(&fixture.database).unwrap();
                for index in 0..2 {
                    conn.execute("DELETE FROM planning_scope_checks", [])
                        .unwrap();
                    conn.execute(
                        "UPDATE tasks SET issue_title='Old title' WHERE id=?1",
                        [task.id.as_str()],
                    )
                    .unwrap();
                    {
                        let mut provider = state.lock().await;
                        provider.requests = 0;
                        provider.issues[0]["title"] = serde_json::json!("Acquired before step");
                        mark_issue_updated(&mut provider.issues[0]);
                    }
                    let mut cursor = ExecutionCursor {
                        index,
                        ..Default::default()
                    };
                    cursor.progress.direction = Some("follow-up".into());
                    let outcome = if index == 0 {
                        (&running).run_skill(skill, &cursor).await
                    } else {
                        (&running).run_command(&command, &cursor).await
                    }
                    .unwrap();
                    assert_eq!(outcome.0, SkillOutcome::Completed);
                    // One delta, then the Project its changed issue names.
                    assert_eq!(state.lock().await.requests, 2);
                }
            });
        });
    }

    #[test]
    fn an_interrupt_ends_the_running_agent_step_and_starts_nothing_further() {
        use crate::lf::Cli;
        use clap::Parser;
        use loopflow_execution::graph::runner::{GraphOutcome, GraphRunner};
        use loopflow_execution::graph::{CapturedSkill, ConcreteSkill};
        use loopflow_execution::test_support::planning_tasks::with_planning_task;
        use std::os::unix::fs::PermissionsExt;

        with_planning_task(|runtime, fixture, repo, task, _| {
            let _env = crate::test_ambient::EnvGuard::clear(&["LF_BIN"]);
            let started = fixture.directory.path().join("started");
            // With no writer, the fixture agent stays alive until the Graph stops it.
            let hold = fixture.directory.path().join("hold");
            assert!(std::process::Command::new("mkfifo")
                .arg(&hold)
                .status()
                .unwrap()
                .success());
            let child = fixture.directory.path().join("lf-step");
            fs::write(
                &child,
                format!(
                    "#!/bin/sh\necho >> '{}'\nread -r unused < '{}'\n",
                    started.display(),
                    hold.display(),
                ),
            )
            .unwrap();
            fs::set_permissions(&child, fs::Permissions::from_mode(0o755)).unwrap();
            std::env::set_var("LF_BIN", &child);
            let cli = Cli::try_parse_from(["lf", "--batch"]).unwrap();
            let skill = ConcreteStep::Skill(ConcreteSkill {
                skill: CapturedSkill::builtin("implement"),
                id: None,
                returns: None,
                sources: Vec::new(),
            });
            let steps = [skill.clone(), skill];
            let running = super::RunningGraph {
                store: fixture.store.clone(),
                process: loopflow_model::id::LfProcessId::new(),
                graph: "probe",
                steps: &steps,
                message: None,
                cwd: repo,
                launcher: &cli,
                task: Some(task.id.clone()),
                primary: false,
                interrupt: Some(
                    fixture
                        .store
                        .sqlite
                        .latest_task_event(&task.id)
                        .unwrap()
                        .map_or(0, |event| event.id),
                ),
            };
            record_run(&running);
            let outcome = runtime.block_on(async {
                let wait_for_start = async {
                    while !fs::metadata(&started).is_ok_and(|file| file.len() > 0) {
                        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                    }
                };
                let runner = GraphRunner::new(&running);
                let outcome = runner.run(&steps, 0);
                tokio::pin!(outcome);
                tokio::select! {
                    result = &mut outcome => panic!("Graph returned before its agent started: {result:?}"),
                    () = wait_for_start => {}
                }
                fixture.store.append_interrupt(&task.id).await.unwrap();
                outcome.await.unwrap()
            });
            assert_eq!(outcome, GraphOutcome::Interrupted);
            assert_eq!(fs::read_to_string(&started).unwrap().lines().count(), 1);
        });
    }

    #[test]
    fn a_draining_command_preserves_failure_and_advances_when_it_exits_zero() {
        use crate::lf::Cli;
        use clap::Parser;
        use loopflow_execution::graph::runner::{ExecutionCursor, GraphOutcome, GraphRunner};
        use loopflow_execution::graph::{Command, ConcreteCommand};
        use loopflow_execution::test_support::planning_tasks::with_planning_task;
        use std::os::unix::fs::PermissionsExt;

        with_planning_task(|runtime, fixture, repo, task, _| {
            let _env = crate::test_ambient::EnvGuard::clear(&["LF_BIN"]);
            let cli = Cli::try_parse_from(["lf", "--batch"]).unwrap();
            let op = |name: &str| {
                ConcreteStep::Command(ConcreteCommand {
                    item: Command {
                        command: name.into(),
                        args: Vec::new(),
                    },
                    sources: Vec::new(),
                })
            };
            let run_draining = |tag: &str, exit_code: i32, steps: &[ConcreteStep]| {
                let started = fixture.directory.path().join(format!("started-{tag}"));
                let release = fixture.directory.path().join(format!("release-{tag}"));
                let child = fixture.directory.path().join(format!("lf-{tag}"));
                fs::write(
                    &child,
                    format!(
                        "#!/bin/sh\n: > '{}'\nwhile [ ! -f '{}' ]; do sleep 0.02; done\nexit {exit_code}\n",
                        started.display(),
                        release.display()
                    ),
                )
                .unwrap();
                fs::set_permissions(&child, fs::Permissions::from_mode(0o755)).unwrap();
                std::env::set_var("LF_BIN", &child);
                let running = super::RunningGraph {
                    store: fixture.store.clone(),
                    process: loopflow_model::id::LfProcessId::new(),
                    graph: tag,
                    steps,
                    message: None,
                    cwd: repo,
                    launcher: &cli,
                    task: Some(task.id.clone()),
                    primary: false,
                    interrupt: Some(
                        fixture
                            .store
                            .sqlite
                            .latest_task_event(&task.id)
                            .unwrap()
                            .map_or(0, |event| event.id),
                    ),
                };
                record_run(&running);
                let mut cursor = ExecutionCursor::default();
                let result = runtime.block_on(async {
                    let interrupt = async {
                        while !started.exists() {
                            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                        }
                        fixture.store.append_interrupt(&task.id).await.unwrap();
                        fs::write(&release, "").unwrap();
                    };
                    let runner = GraphRunner::new(&running);
                    let (result, ()) =
                        tokio::join!(runner.run_with_cursor(steps, &mut cursor), interrupt);
                    result
                });
                (result, cursor)
            };

            // A draining command that exits non-zero fails instead of reading Interrupted.
            let (failed, _) = run_draining("drain-fail", 1, &[op("first"), op("second")]);
            assert!(
                failed.is_err(),
                "a non-zero draining command must fail, not read Interrupted: {failed:?}"
            );

            // A draining final command that exits 0 completes the Graph.
            let (completed, cursor) = run_draining("drain-last", 0, &[op("final")]);
            assert_eq!(completed.unwrap(), GraphOutcome::Completed);
            assert_eq!(cursor.index, 1);
        });
    }

    #[test]
    fn render_pipeline_lines_expands_xor_paths_on_separate_lines() {
        let temp = tempdir().unwrap();
        let skills = temp.path().join(".lf/skills/tend");
        fs::create_dir_all(&skills).unwrap();
        for name in ["scan-waves", "assess", "play-chord", "review-chord"] {
            fs::write(skills.join(format!("{name}.md")), format!("Fixture {name}")).unwrap();
        }
        let graphs_dir = temp.path().join(".lf/graphs/tend");
        fs::create_dir_all(&graphs_dir).unwrap();
        fs::write(
            graphs_dir.join("tune.yaml"),
            "- tend/play-chord\n- tend/review-chord\n",
        )
        .unwrap();

        fs::write(
            temp.path().join(".lf/graphs/tend.yaml"),
            "- step: tend/scan-waves\n- xor:\n    router: tend/assess\n    paths:\n      tune:\n        graph: tend/tune\n        description: Adjust the chord\n      silence:\n        description: No-op\n",
        ).unwrap();
        let graph = loopflow_execution::graph::load_graph("tend", temp.path()).unwrap();

        let items = loopflow_execution::graph::compile_graph(&graph, temp.path()).unwrap();
        let lines = render_pipeline_lines(&items);

        assert_eq!(
            lines,
            vec![
                "tend/scan-waves".to_string(),
                "[xor via tend/assess]".to_string(),
                "├─ silence".to_string(),
                "└─ tune → tend/play-chord → tend/review-chord".to_string(),
            ]
        );

        assert!(matches!(items[1], ConcreteStep::Xor(_)));
    }

    #[test]
    fn pipeline_lines_mark_breakpoints_in_xor_paths() {
        let repo = tempdir().unwrap();
        let graphs = repo.path().join(".lf/graphs");
        fs::create_dir_all(&graphs).unwrap();
        fs::write(
            graphs.join("choice.yaml"),
            "- xor:\n    paths:\n      review:\n        description: Review it\n        steps:\n          - step:\n              id: revise_choice\n              name: implement\n          - interactive:\n              id: review_choice\n              name: explore\n",
        )
        .unwrap();
        let graph = loopflow_execution::graph::load_graph("choice", repo.path()).unwrap();
        let items = loopflow_execution::graph::compile_graph(&graph, repo.path()).unwrap();
        assert!(render_pipeline_lines(&items)
            .iter()
            .any(|line| line.contains("explore → checkpoint: after-review_choice")));

        let research = loopflow_execution::graph::load_graph("research", repo.path()).unwrap();
        let research_items =
            loopflow_execution::graph::compile_graph(&research, repo.path()).unwrap();
        assert_eq!(
            render_pipeline_lines(&research_items),
            vec![
                "research".to_string(),
                "checkpoint: after-research (returns to research)".to_string(),
            ]
        );
    }

    #[test]
    fn breakpoint_review_reads_commands_resolves_artifacts_and_handles_missing_sources() {
        use crate::lf::Cli;
        use clap::Parser;
        use loopflow_execution::graph::runner::ExecutionCursor;
        use loopflow_execution::graph::transitions::{GraphDecision, GraphVerdict};
        use loopflow_execution::graph::{
            Breakpoint, CapturedSkill, Command, ConcreteCommand, ConcreteSkill, ConcreteStep,
        };
        use loopflow_model::id::LfProcessId;
        use loopflow_storage::graph_process::{ExecutionStart, RunOwner};

        let home = tempdir().unwrap();
        let _env = crate::test_ambient::EnvGuard::clear(&["LF_HOME"]);
        std::env::set_var("LF_HOME", home.path());
        let repo = tempdir().unwrap();
        let store = std::sync::Arc::new(loopflow_execution::store::Store {
            sqlite: loopflow_execution::store::opening::open_ephemeral(
                &home.path().join("store.db"),
            )
            .unwrap(),
        });
        let cli = Cli::try_parse_from(["lf"]).unwrap();
        let cmd = ConcreteStep::Command(ConcreteCommand {
            item: Command {
                command: "flow".into(),
                args: vec!["show".into(), "research".into()],
            },
            sources: Vec::new(),
        });
        let brk = |name: &str| {
            ConcreteStep::Breakpoint(Breakpoint {
                name: name.into(),
                returns: None,
                sources: Vec::new(),
            })
        };
        let work = ConcreteStep::Skill(ConcreteSkill {
            skill: CapturedSkill::builtin("work"),
            id: None,
            returns: None,
            sources: Vec::new(),
        });
        let steps = [cmd, brk("after-cmd"), brk("second"), work, brk("last")];
        let graph_id = LfProcessId::new();
        let running = super::RunningGraph {
            store: store.clone(),
            process: graph_id.clone(),
            graph: "review-probe",
            steps: &steps,
            message: None,
            cwd: repo.path(),
            launcher: &cli,
            task: None,
            primary: false,
            interrupt: None,
        };
        record_run(&running);

        // 1. Command step recorded result + log path.
        let cmd_proc = LfProcessId::new();
        store
            .sqlite
            .record_graph_step(
                &graph_id,
                &cmd_proc,
                &super::GraphPosition::default(),
                &ExecutionStart::reserved(10),
            )
            .unwrap();
        store
            .sqlite
            .finish_run(RunOwner::GraphStep, &cmd_proc, 12, Some(0), None)
            .unwrap();
        let log_path = loopflow_execution::process::launch_log::graph_log_path(graph_id.as_str());
        fs::create_dir_all(log_path.parent().unwrap()).unwrap();
        fs::write(&log_path, "command output\n").unwrap();
        let cursor = ExecutionCursor {
            index: 1,
            producer: Some(cmd_proc.clone()),
            ..ExecutionCursor::default()
        };
        let review = running.breakpoint_review("after-cmd", &cursor).unwrap();
        assert!(review.contains("flow show research"), "{review}");
        assert!(review.contains(cmd_proc.as_str()), "{review}");
        assert!(review.contains("succeeded (exit 0)"), "{review}");
        assert!(review.contains(&log_path.display().to_string()), "{review}");
        assert!(
            review.contains("Continuing reaches breakpoint second."),
            "{review}"
        );

        // 2. Leading / adjacent / terminal break without producer.
        let adjacent = ExecutionCursor {
            index: 2,
            ..ExecutionCursor::default()
        };
        let review = running.breakpoint_review("second", &adjacent).unwrap();
        assert_eq!(review, "Breakpoint second\nContinuing runs work.");
        let terminal = ExecutionCursor {
            index: 4,
            ..ExecutionCursor::default()
        };
        let review = running.breakpoint_review("last", &terminal).unwrap();
        assert_eq!(review, "Breakpoint last\nContinuing finishes the Graph.");

        // 3. Artifact link resolution on the execution Machine + missing artifact fallback.
        fs::create_dir_all(repo.path().join(".lf/scratch")).unwrap();
        fs::write(
            repo.path().join(".lf/scratch/explore.html"),
            "<h1>Visions</h1>",
        )
        .unwrap();
        fs::write(repo.path().join(".lf/scratch/notes.md"), "notes").unwrap();
        fs::write(repo.path().join(".lf/scratch/.draft"), "draft").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(".", repo.path().join(".lf/scratch/again")).unwrap();
        let resolved_explore = repo
            .path()
            .canonicalize()
            .unwrap()
            .join(".lf/scratch/explore.html");
        let resolved_notes = repo
            .path()
            .canonicalize()
            .unwrap()
            .join(".lf/scratch/notes.md");
        let mut with_verdict = ExecutionCursor {
            index: 4,
            ..ExecutionCursor::default()
        };
        with_verdict.progress.verdict = Some(GraphVerdict {
            decision: GraphDecision::Advance,
            summary: format!(
                "See [the layouts](./.lf/scratch/explore.html), `{}`, and .lf/scratch/missing.md.",
                resolved_explore.display()
            ),
        });
        let review = running.breakpoint_review("last", &with_verdict).unwrap();
        assert!(
            review.contains(&format!(
                "- .lf/scratch/explore.html ({})",
                resolved_explore.display()
            )),
            "{review}"
        );
        assert!(
            review.contains("Missing artifacts: .lf/scratch/missing.md"),
            "{review}"
        );
        assert!(
            review.contains(&format!(
                "- .lf/scratch/notes.md ({})",
                resolved_notes.display()
            )),
            "{review}"
        );

        assert_eq!(
            review
                .split("Missing artifacts:")
                .next()
                .unwrap()
                .matches("- .lf/scratch/explore.html")
                .count(),
            1
        );
        assert!(super::resolve_artifact_links(
            repo.path(),
            "Unrelated: scratch/explore.html, other/.lf/scratch/explore.html, .lf/scratch/../plan.md"
        )
        .is_empty());
        assert!(!review.contains(".lf/scratch/.draft"));
        assert!(!review.contains(".lf/scratch/again"));

        // A blocked verdict states its reason once, with its artifacts.
        with_verdict.progress.verdict = Some(GraphVerdict {
            decision: GraphDecision::Blocked,
            summary: "Two migrations disagree; see .lf/scratch/notes.md".into(),
        });
        let review = running.breakpoint_review("last", &with_verdict).unwrap();
        assert_eq!(
            review,
            format!(
                "Breakpoint last\nBlocked: Two migrations disagree; see .lf/scratch/notes.md\nArtifacts:\n- .lf/scratch/notes.md ({})",
                resolved_notes.display()
            )
        );

        // 4. Missing provider transcript falls back to retained answer, and absent retained
        //    answer reports cleanly instead of failing the review.
        let worker_proc = LfProcessId::new();
        let input = loopflow_execution::session_record::new_artifact_key();
        let mut prepared = loopflow_storage::test_fixture::unpublished_conversation(None, None, 1);
        prepared.id = "worker-retained".into();
        prepared.artifact_key = Some(input.clone());
        prepared.input_published = true;
        prepared.provider = Some("codex".into());
        prepared.interactive = false;
        let session = store
            .sqlite
            .create_session_prepared(prepared, Some(&worker_proc))
            .unwrap();
        loopflow_storage::test_fixture::record_captured_start(&store.sqlite, &session.id, "turn-1");
        let captured = store
            .sqlite
            .session(&session.id)
            .unwrap()
            .unwrap()
            .captured
            .unwrap();
        store
            .sqlite
            .record_answered_turn_end(
                captured,
                &"missing-thread".into(),
                "turn-1",
                1,
                &serde_json::json!({"status": "completed"}),
            )
            .unwrap();
        let missing_cursor = ExecutionCursor {
            index: 4,
            producer: Some(worker_proc.clone()),
            ..ExecutionCursor::default()
        };
        let unavailable = running.breakpoint_review("last", &missing_cursor).unwrap();
        assert!(
            unavailable.contains("Answer unavailable for"),
            "{unavailable}"
        );
        store.sqlite.record_turn_final_message(
            &session.id,
            &"missing-thread".into(),
            "turn-1",
            "Retained summary in .lf/scratch/explore.html.",
        );
        let fallback = running.breakpoint_review("last", &missing_cursor).unwrap();
        assert!(
            fallback.contains("Retained summary in .lf/scratch/explore.html."),
            "{fallback}"
        );
        assert!(
            fallback.contains(&resolved_explore.display().to_string()),
            "{fallback}"
        );
    }

    #[test]
    fn graph_steps_share_cores_and_run_niced_while_keeping_preset_env() {
        use crate::lf::Cli;
        use clap::Parser;
        use loopflow_execution::graph::runner::ExecutionCursor;
        use loopflow_execution::graph::{CapturedSkill, ConcreteSkill};
        use loopflow_execution::test_support::planning_tasks::with_planning_task;
        use std::os::unix::fs::PermissionsExt;
        use std::sync::atomic::Ordering;

        struct CoresGuard;
        impl Drop for CoresGuard {
            fn drop(&mut self) {
                super::TEST_AVAILABLE_CORES.store(0, Ordering::Relaxed);
            }
        }

        with_planning_task(|runtime, fixture, repo, _, _| {
            let _env = crate::test_ambient::EnvGuard::clear(&[
                "LF_BIN",
                "CARGO_BUILD_JOBS",
                "NEXTEST_TEST_THREADS",
                "MAKEFLAGS",
                "LF_JOBS",
            ]);
            super::TEST_AVAILABLE_CORES.store(16, Ordering::Relaxed);
            let _cores = CoresGuard;

            let report_path = fixture.directory.path().join("step-env.json");
            let hold_gate = fixture.directory.path().join("release-holder");
            let holder_ready = fixture.directory.path().join("holder-ready");
            let child = fixture.directory.path().join("lf-step-probe");
            fs::write(
                &child,
                format!(
                    concat!(
                        "#!/usr/bin/env python3\n",
                        "import json, os, sys, time\n",
                        "if 'hold' in sys.argv:\n",
                        "    open({ready}, 'w').write('ok')\n",
                        "    while not os.path.exists({gate}):\n",
                        "        time.sleep(0.02)\n",
                        "data = {{\n",
                        "    'CARGO_BUILD_JOBS': os.environ.get('CARGO_BUILD_JOBS'),\n",
                        "    'NEXTEST_TEST_THREADS': os.environ.get('NEXTEST_TEST_THREADS'),\n",
                        "    'MAKEFLAGS': os.environ.get('MAKEFLAGS'),\n",
                        "    'LF_JOBS': os.environ.get('LF_JOBS'),\n",
                        "    'nice': os.nice(0),\n",
                        "}}\n",
                        "out = sys.argv[-1]\n",
                        "open(out, 'w').write(json.dumps(data))\n",
                    ),
                    ready = serde_json::to_string(&holder_ready).unwrap(),
                    gate = serde_json::to_string(&hold_gate).unwrap(),
                ),
            )
            .unwrap();
            fs::set_permissions(&child, fs::Permissions::from_mode(0o755)).unwrap();
            std::env::set_var("LF_BIN", &child);

            let cli = Cli::try_parse_from(["lf", "--batch"]).unwrap();
            let skill = ConcreteStep::Skill(ConcreteSkill {
                skill: CapturedSkill::builtin("probe"),
                id: None,
                returns: None,
                sources: Vec::new(),
            });
            let steps = [skill];
            let graph_a = super::RunningGraph {
                store: fixture.store.clone(),
                process: loopflow_model::id::LfProcessId::new(),
                graph: "probe-a",
                steps: &steps,
                message: None,
                cwd: repo,
                launcher: &cli,
                task: None,
                primary: false,
                interrupt: None,
            };
            let graph_b = super::RunningGraph {
                store: fixture.store.clone(),
                process: loopflow_model::id::LfProcessId::new(),
                graph: "probe-b",
                steps: &steps,
                message: None,
                cwd: repo,
                launcher: &cli,
                task: None,
                primary: false,
                interrupt: None,
            };
            record_run(&graph_a);
            record_run(&graph_b);

            runtime.block_on(async {
                let report_a = fixture.directory.path().join("report-a.json");
                let report_b = fixture.directory.path().join("report-b.json");
                let hold_args = vec!["hold".into(), report_a.display().to_string()];
                let probe_b_args = vec![report_b.display().to_string()];

                // Start graph_a's holding step, then spawn graph_b's step beside it so
                // two steps are active on the 16-core fixture.
                let cursor = ExecutionCursor::default();
                let run_a = graph_a.spawn("probe-a", super::StepKind::Agent(&cursor), &hold_args);
                let run_b = async {
                    while !holder_ready.exists() {
                        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                    }
                    let res = graph_b
                        .spawn("probe-b", super::StepKind::Agent(&cursor), &probe_b_args)
                        .await
                        .unwrap();
                    fs::write(&hold_gate, "go").unwrap();
                    res
                };
                let (res_a, _) = tokio::join!(run_a, run_b);
                res_a.unwrap();

                let b: serde_json::Value =
                    serde_json::from_str(&fs::read_to_string(&report_b).unwrap()).unwrap();
                assert_eq!(b["CARGO_BUILD_JOBS"], "8");
                assert_eq!(b["NEXTEST_TEST_THREADS"], "8");
                assert_eq!(b["MAKEFLAGS"], "-j8");
                assert_eq!(b["LF_JOBS"], "8");
                assert!(b["nice"].as_i64().unwrap() >= 5, "expected nice >= 5: {b}");

                // Preset environment variables are left alone.
                std::env::set_var("CARGO_BUILD_JOBS", "3");
                let preset_args = vec![report_path.display().to_string()];
                graph_a
                    .spawn("preset", super::StepKind::Agent(&cursor), &preset_args)
                    .await
                    .unwrap();
                std::env::remove_var("CARGO_BUILD_JOBS");
                let preset: serde_json::Value =
                    serde_json::from_str(&fs::read_to_string(&report_path).unwrap()).unwrap();
                assert_eq!(preset["CARGO_BUILD_JOBS"], "3");
                assert_eq!(preset["NEXTEST_TEST_THREADS"], "16");
                assert_eq!(preset["MAKEFLAGS"], "-j16");
                assert_eq!(preset["LF_JOBS"], "16");
                assert!(preset["nice"].as_i64().unwrap() >= 5);

                // machine.jobs in ~/.lf/config.yaml overrides automatic sharing.
                let config_path = loopflow_execution::store::lf_home_dir().join("config.yaml");
                fs::write(&config_path, "machine:\n  jobs: 4\n").unwrap();
                graph_a
                    .spawn("override", super::StepKind::Agent(&cursor), &preset_args)
                    .await
                    .unwrap();
                let overridden: serde_json::Value =
                    serde_json::from_str(&fs::read_to_string(&report_path).unwrap()).unwrap();
                assert_eq!(overridden["CARGO_BUILD_JOBS"], "4");
                assert_eq!(overridden["NEXTEST_TEST_THREADS"], "4");
                assert_eq!(overridden["MAKEFLAGS"], "-j4");
                assert_eq!(overridden["LF_JOBS"], "4");
            });
        });
    }
}
