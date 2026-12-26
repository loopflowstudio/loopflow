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
use loopflow_execution::process::launch_log::{release_launcher, PendingLog};
use loopflow_execution::process::GraphHeld;
use loopflow_execution::store::SharedStore;
use loopflow_execution::task_graph::CapturedGraph;
use loopflow_model::contract::RunAdmitRequest;
use loopflow_model::durable::WorkRef;
use loopflow_model::id::LfProcessId;
use loopflow_storage::graph_process::{GraphContinuation, RunOwner};
use loopflow_storage::sqlite::{AutoState, SqliteStore};
use loopflow_storage::work::task::Task;
use std::path::{Path, PathBuf};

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

/// `lf --work ISSUE flow run`: carry the Task's Graph from the cursor its
/// `lf task run`, this process's parent, recorded: where the run began, then
/// the step after each one finished. The Graph writes where it left the Task:
/// at its breakpoint or at `end`.
pub fn run_task_graph(cli: &Cli, repo: &Path, binding: Option<&WorkBinding>) -> Result<()> {
    let Some(WorkRef::Task(task)) = binding.map(|binding| &binding.work) else {
        anyhow::bail!("`lf __run` carries a Task's Flow; `lf run` starts it");
    };
    let store = block_on(open_graph_store())?;
    store.sqlite.require_task_launch(task)?;
    let row = loopflow_execution::store::task_work::task_graph_row(&store.sqlite, task)?;
    let Some((graph, (start, carrier))) = row.and_then(|row| row.run.map(|run| (row.graph, run)))
    else {
        anyhow::bail!("the Task is not on a run; `lf run` starts one");
    };
    let parent = journal::current_parent_lf_process_id();
    anyhow::ensure!(
        parent.as_ref() == Some(&carrier.id),
        "the Task's run is carried by another `lf run`; read `lf work show {task}`"
    );
    print_pipeline_header(&graph.name, &graph.steps);
    execute(
        &graph.name,
        &graph.steps,
        start,
        None,
        cli,
        repo,
        binding,
        Some(GraphContinuation::TaskCarrier(&carrier.id)),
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
            let skills = loopflow_execution::task_graph::reachable_skills(&graph.steps, &place);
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
            Some(GraphContinuation::Standalone(&self.previous)),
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

/// A Task run that must stop rather than retry, auto on or not.
#[derive(Debug, thiserror::Error)]
enum TaskRunStopped {
    #[error("the run of {run} failed {TASK_RUN_ATTEMPTS} times with the same error; this Task run stops here: {cause}")]
    Repeated { run: String, cause: String },
    #[error(
        "the run of {run} stopped before any agent started, and `lf run {issue}` starts it again there: {cause}"
    )]
    Unlaunched {
        issue: String,
        run: String,
        cause: String,
    },
    #[error(
        "the run of {run} stopped after a provider refusal at {step}: {cause}; `lf run {issue}` starts the run again at it"
    )]
    Limit {
        issue: String,
        run: String,
        step: String,
        cause: String,
    },
    #[error(
        "the run of {run} stopped at {step}: {cause}; {}",
        loopflow_execution::ops::task_execution::question_advice(.issue)
    )]
    Question {
        issue: String,
        run: String,
        step: String,
        cause: String,
    },
}

impl TaskRunStopped {
    /// Auto stays as it was: the next `lf task run` stands in again.
    fn stop(self, status: std::process::ExitStatus) -> Result<()> {
        // Render before the detached run's log closes when its process exits.
        eprintln!("{self}");
        Err(anyhow::Error::new(exit_of(status)).context(self))
    }
}

/// Carry one Task run: start the Task's Graph as a child Graph process, and
/// retry failed Graphs unless a provider refusal stopped them, a skill step
/// failed before its agent started, or its agent asked a question nobody was
/// there to answer. Each attempt records
/// its own GraphExecution beneath this process and sets out at the step the last
/// one failed at. A Graph held for a person or a
/// watcher, an interrupted one, and a launch refused before any Graph started
/// are returned as they ended. Once someone interrupts the Task, nothing is
/// started again.
/// `run` names the graph and where the run set out, for messages.
///
/// A bare run inside its execution owner lets its launcher go once the first
/// attempt has registered, and carries on with its output in that attempt's
/// log. `announce` hears the first registered Graph process and that log,
/// before the launcher goes.
pub fn run_task_graph_for(
    cli: &Cli,
    task: &Task,
    run: &str,
    cursor: i64,
    announce: &mut dyn FnMut(&LfProcessId, Option<&Path>) -> Result<()>,
) -> Result<()> {
    let checkout = task.worktree()?;
    let args = task_run_args(cli, task.id.as_str(), &["__run"]);
    let store = block_on(open_graph_store())?;
    let store = &store.sqlite;
    let process =
        journal::current_lf_process_id().context("a Task run requires a registered Process")?;
    let letting_go = lets_launcher_go(cli);
    let mut released = false;
    let mut attempt = 1;
    // The error every failed attempt so far shared, if they all shared one.
    let mut repeated: Option<String> = None;
    loop {
        // This process mints the attempt's Graph run id; the child runs as it.
        let graph_run = LfProcessId::default();
        let mut log = letting_go
            .then(|| PendingLog::open(&format!("pending-{process}-{attempt}")))
            .transpose()?;
        let sink = log.as_ref().map(|log| log.file.try_clone()).transpose()?;
        let status = spawn_task_child(&args, checkout, sink, Some(cursor), &graph_run, |child| {
            let registered = registration(store, &graph_run, child)?;
            match (registered, log.take()) {
                (true, Some(mut log)) => {
                    log.settle(&graph_run)?;
                    if !released {
                        announce(&graph_run, Some(&log.path))?;
                        release_launcher(&log.file)?;
                        released = true;
                    }
                }
                (true, None) if !released => {
                    announce(&graph_run, None)?;
                    released = true;
                }
                (false, Some(log)) => log.replay(),
                _ => {}
            }
            Ok(())
        })?;
        // A child that died before writing its end leaves what this process saw.
        record_spawner_end(store, RunOwner::GraphRun, &graph_run, status.code(), None);
        if status.success() {
            return Ok(());
        }
        if store.task_graph_stopped_since(&task.id, cursor)? {
            eprintln!("Task run interrupted; not starting it again.");
            return Err(loopflow_execution::process::CommandExit(130).into());
        }
        // Only a Graph process that failed, or that a signal nobody sends to
        // stop it killed, is started again.
        let failed = (status.code() == Some(1)
            || (status.code().is_none() && !interrupted(status)))
            && store.graph_run_recorded(&graph_run)?;
        if failed {
            if let Some(stash) = loopflow_execution::ops::checkout::retained_edits(checkout)? {
                eprintln!(
                    "The run of {run} failed with the checkout's edits retained in stash {stash}; this Task run stops here. Restore them with `git stash apply --index {stash}`."
                );
                return Err(loopflow_execution::process::CommandExit(1).into());
            }
            let cause = store
                .graph_failure_cause(&graph_run)?
                .map(|(_, cause)| cause);
            // A launch lf refused would be refused again: the next attempt
            // has nothing to retry.
            if store.graph_failed_before_its_agent(&graph_run)? {
                let stop = TaskRunStopped::Unlaunched {
                    issue: task.identifier.clone(),
                    run: run.to_string(),
                    cause: cause.unwrap_or_else(|| "it failed".into()),
                };
                return stop.stop(status);
            }
            // A question nobody answered would only be asked again.
            if let Some(question) = store.graph_unanswered_question(&graph_run)? {
                let stop = TaskRunStopped::Question {
                    issue: task.identifier.clone(),
                    run: run.to_string(),
                    step: stopped_step(store, task)?.unwrap_or_else(|| "its step".into()),
                    cause: question,
                };
                return stop.stop(status);
            }
            repeated = cause.filter(|cause| attempt == 1 || repeated.as_ref() == Some(cause));
            if let Some((step, recovery)) =
                loopflow_execution::ops::task::limit_recovery::ended_step_recovery(store, &task.id)?
            {
                // The recovery sweep restarts a wait at its reset, not now.
                if let Some(retry_at) = recovery
                    .retry_at
                    .filter(|at| *at > loopflow_storage::rows::now_unix())
                {
                    eprintln!(
                        "The run of {run} is waiting on a limit until {}; it starts again at {step} then.",
                        loopflow_execution::output::format_time(retry_at),
                    );
                    return Err(exit_of(status).into());
                }
                if let Some(cause) = loopflow_execution::ops::task_execution::limit_stop(&recovery)
                {
                    let stop = TaskRunStopped::Limit {
                        issue: task.identifier.clone(),
                        run: run.to_string(),
                        step,
                        cause,
                    };
                    return stop.stop(status);
                }
            }
        }
        if !failed || attempt == TASK_RUN_ATTEMPTS {
            if failed {
                if let Some(cause) = repeated {
                    let repeated = TaskRunStopped::Repeated {
                        run: run.to_string(),
                        cause,
                    };
                    return repeated.stop(status);
                }
                eprintln!("The run of {run} failed {attempt} times; this Task run stops here.");
            }
            return Err(exit_of(status).into());
        }
        let again =
            stopped_step(store, task)?.map_or_else(String::new, |step| format!(" at {step}"));
        eprintln!(
            "The run of {run} failed (attempt {attempt} of {TASK_RUN_ATTEMPTS}); starting it again{again}."
        );
        attempt += 1;
    }
}

/// The step the Task's Graph stopped at: a failed Graph checkpointed after
/// each step it finished.
fn stopped_step(store: &SqliteStore, task: &Task) -> Result<Option<String>> {
    Ok(
        loopflow_execution::store::task_work::task_graph_row(store, &task.id)?
            .and_then(|row| row.graph.step_name_of(&row.run?.0)),
    )
}

/// Both adapters use the same detached CLI carrier and typed answer.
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
    let mut pending = Some(admission);
    run_task_graph_for(cli, &task, &label, cursor, &mut |_, _| {
        let admission = pending.take().expect("one first Graph registration");
        launch::report(Ok(&admission.registered()?));
        Ok(())
    })?;
    Ok(loopflow_execution::ops::task::task_run_finished(&task)?)
}

pub(super) const ANSWERED_FROM_ENV: &str = "LF_ANSWERED_FROM";

/// A fenced `lf run` goes through this process so an advanced run has
/// its carrier: the winning reply is reported once its Graph registers.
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
    if args.reason.is_some() {
        return Err(clap::Error::raw(
            clap::error::ErrorKind::ArgumentConflict,
            "a fenced reply takes no --reason; drop the generation, or use `lf steer <WORK>`\n",
        )
        .into());
    }
    let super::run_target::Resolved {
        step,
        generation,
        work: resolved_work,
    } = super::run_target::resolve(directory, &args.target, args.generation)?;
    let request = CheckpointReplyRequest {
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
    let mut pending = Some(reply.result);
    run_task_graph_for(cli, &task, &label, cursor, &mut |_, _| {
        let result = pending.take().expect("one first Graph registration");
        launch::report(Ok(&result));
        Ok(())
    })?;
    Ok(loopflow_execution::ops::task::task_run_finished(&task)?)
}

/// `lf task run`: place the Task and carry its run in this process. What the
/// run set out to do is announced once, as `task.run` returns it: printed,
/// and reported to the launcher that started this process detached.
pub fn carry_task_run(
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
    carry_placed_task(cli, task, start, json)
}

fn carry_placed_task(cli: &Cli, task: Task, start: TaskRunStart, json: bool) -> Result<()> {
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
    let announce_running = |run, merges, graph_process: LfProcessId, log| {
        let store = block_on(open_graph_store())?;
        let run_id = store
            .sqlite
            .run_id_for_attempt(&graph_process)?
            .context("the registered attempt must belong to a Run")?;
        announce(&TaskRun::Running {
            issue: issue.clone(),
            run,
            merges,
            run_id,
            graph_process,
            log,
        })
    };
    let (step, merges, cursor) = match start {
        TaskRunStart::Run {
            step,
            merges,
            interrupt_cursor,
        } => (step, merges, interrupt_cursor),
        TaskRunStart::Waiting(step) => return announce(&TaskRun::Waiting { issue, step }),
        TaskRunStart::Live {
            run,
            merges,
            graph_process,
        } => {
            let log =
                loopflow_execution::process::launch_log::graph_log_path(graph_process.as_str());
            return announce_running(run, merges, graph_process, Some(log));
        }
        TaskRunStart::Ended => return announce(&TaskRun::Ended { issue }),
    };
    // This process carries the run; its Graph process writes where the
    // Task stopped. A run that never arrives leaves the Task to start it again.
    run_task_graph_for(cli, &task, &step, cursor, &mut |graph, log| {
        announce_running(
            step.clone(),
            merges,
            graph.clone(),
            log.map(Path::to_path_buf),
        )
    })?;
    Ok(loopflow_execution::ops::task::task_run_finished(&task)?)
}

/// Whether a Graph process ended on a signal people and lf send to stop one:
/// ctrl-C, `lf task interrupt`, or its terminal closing. Any other signal,
/// such as a SIGKILL, killed it.
fn interrupted(status: std::process::ExitStatus) -> bool {
    use std::os::unix::process::ExitStatusExt;
    matches!(
        status.signal(),
        Some(libc::SIGINT | libc::SIGTERM | libc::SIGHUP)
    )
}

fn exit_of(status: std::process::ExitStatus) -> loopflow_execution::process::CommandExit {
    let code = match status.code().and_then(|code| u8::try_from(code).ok()) {
        Some(code) => code,
        None if interrupted(status) => 130,
        None => 1,
    };
    loopflow_execution::process::CommandExit(code)
}

/// What a spawner saw of a run that may have died before writing its end.
/// Best-effort: a busy store must not fail a run whose child succeeded or
/// replace the error that stopped it; the child's own write and the liveness
/// read cover a missed one.
fn record_spawner_end(
    store: &SqliteStore,
    owner: RunOwner,
    run: &LfProcessId,
    exit_code: Option<i32>,
    error: Option<&str>,
) {
    if let Err(store_error) = store.finish_run(
        owner,
        run,
        loopflow_storage::rows::now_unix(),
        exit_code,
        error,
    ) {
        tracing::warn!(error = %store_error, %run, "could not record the end of a run this process spawned");
    }
}

/// Start `lf <args>` in `checkout` and wait for it, writing to `log` when given
/// and to this terminal otherwise. A Graph child receives the Task's interrupt
/// cursor; a skill's agent shell must never inherit it. `started` runs once the
/// child is up. An interrupted caller takes the running child with it.
fn spawn_task_child(
    args: &[String],
    checkout: &Path,
    log: Option<std::fs::File>,
    interrupt: Option<i64>,
    graph_run: &LfProcessId,
    started: impl FnOnce(&mut std::process::Child) -> Result<()>,
) -> Result<std::process::ExitStatus> {
    static ATTEMPT_PID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    loopflow_execution::agent::register_interrupt_cleanup(|| {
        let pid = ATTEMPT_PID.load(std::sync::atomic::Ordering::Acquire);
        if pid != 0 {
            loopflow_execution::platform::kill_process(pid);
        }
    });
    let lf = loopflow_execution::os_process::resolve_lf_binary()?;
    let mut command = std::process::Command::new(&lf);
    command.args(args).current_dir(checkout);
    command.env_remove(graph_process::TASK_RECOVERY_RUN_ENV);
    command.env(
        loopflow_execution::journal::LF_EXECUTION_ID_ENV,
        graph_run.as_str(),
    );
    if let Some(cursor) = interrupt {
        command.env(graph_process::TASK_INTERRUPT_CURSOR_ENV, cursor.to_string());
    }
    let output = match log {
        Some(log) => {
            command
                .stdin(std::process::Stdio::null())
                .stdout(log.try_clone()?)
                .stderr(log);
            None
        }
        None => loopflow_execution::terminal_output::TerminalOutput::for_child(&mut command)?,
    };
    let mut child = command.spawn().context("could not start the Task's step")?;
    ATTEMPT_PID.store(child.id(), std::sync::atomic::Ordering::Release);
    started(&mut child)?;
    let status = child.wait();
    drop(output);
    ATTEMPT_PID.store(0, std::sync::atomic::Ordering::Release);
    status.context("could not wait for the Task's step")
}

/// Whether the attempt recorded its Graph run before it ended, so a Task run
/// that lets its launcher go can settle its output. No deadline: the child's
/// own exit bounds the wait.
fn registration(
    store: &SqliteStore,
    graph_run: &LfProcessId,
    child: &mut std::process::Child,
) -> Result<bool> {
    loop {
        if store.graph_run_recorded(graph_run)? {
            return Ok(true);
        }
        if child.try_wait()?.is_some() {
            return Ok(false);
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// A detached run releases its launcher once it is underway.
pub(crate) fn lets_launcher_go(cli: &Cli) -> bool {
    !cli.batch && !cli.interactive && loopflow_execution::os_process::detached::launched()
}

/// The child a Task run starts: this launcher's options, the Task, then `tail`.
pub(crate) fn task_run_args(cli: &Cli, issue: &str, tail: &[&str]) -> Vec<String> {
    let mut args = cli.step_args();
    args.extend(["--work", issue].map(str::to_owned));
    args.extend(tail.iter().map(|arg| arg.to_string()));
    args
}

/// Drive the Graph in this process from `start`, bracketed by graph journal events.
#[allow(clippy::too_many_arguments)]
fn execute(
    graph_name: &str,
    items: &[ConcreteStep],
    mut cursor: ExecutionCursor,
    message: Option<&str>,
    cli: &Cli,
    repo: &Path,
    binding: Option<&WorkBinding>,
    continuation: Option<GraphContinuation<'_>>,
) -> Result<()> {
    let task_run = match continuation {
        Some(GraphContinuation::TaskCarrier(carrier)) => Some(carrier),
        _ => None,
    };
    report_outcome(block_on(async {
        let store = open_graph_store().await?;
        let task = binding.and_then(|binding| match &binding.work {
            WorkRef::Task(id) => Some(id.clone()),
            _ => None,
        });
        let interrupt = match &task {
            Some(task) => Some(interrupt_cursor(&store, task).await?),
            None => None,
        };
        let running = RunningGraph {
            store,
            process: journal::current_lf_process_id()
                .context("a Graph requires a registered Process")?,
            graph: graph_name,
            steps: items,
            message,
            cwd: repo,
            launcher: cli,
            task,
            task_run: task_run.cloned(),
            interrupt,
        };
        let admission = loopflow_execution::store::admission::lock_task_checkouts(
            &running.store.sqlite,
            &[running.cwd],
            running.task.as_ref(),
        )?;
        // The Graph process's one record of its Graph, written before any step runs.
        running
            .store
            .sqlite
            .record_graph(
                &running.process,
                &loopflow_execution::graph::compiled::compile(graph_name, items),
                running.task.as_ref(),
                &journal::current_execution_start()
                    .context("a Graph requires a registered Process")?,
                journal::current_repo().as_deref(),
                Some(&running.cwd.display().to_string()),
                loopflow_execution::transport::held_in().as_ref(),
                continuation,
            )
            .context("could not record the Graph; no steps launched")?;
        journal::mark_run_owner(RunOwner::GraphRun);
        drop(admission);
        if task_run.is_none() {
            running.save_position(&cursor)?;
        }
        let result = drive(&running, &mut cursor).await;
        if task_run.is_none()
            && !matches!(
                result,
                Ok(GraphOutcome::Completed | GraphOutcome::StoppedAt(_))
            )
        {
            if let (Some(step), Ok(Some(run))) = (
                cursor.current_step(items),
                running.store.sqlite.run_id_for_attempt(&running.process),
            ) {
                let step = loopflow_execution::task_graph::step_name(step);
                eprintln!("Retry at {step} with `lf run {run}`.");
            }
        }
        let outcome = result?;
        if let (Some(carrier), Some(task)) = (task_run, &running.task) {
            let current = cursor.current_step(items);
            let step = match (&outcome, current) {
                (GraphOutcome::Completed, _) => Some(loopflow_execution::task_graph::END),
                (GraphOutcome::StoppedAt(step), _) => Some(step.as_str()),
                (GraphOutcome::Blocked(_), Some(ConcreteStep::Breakpoint(stop))) => {
                    Some(stop.name.as_str())
                }
                _ => None,
            };
            if let Some(step) = step {
                let review = matches!(current, Some(ConcreteStep::Breakpoint(_)))
                    .then(|| running.breakpoint_handoff(step, carrier, cursor))
                    .transpose()?;
                running.store.sqlite.arrive_task_graph(
                    task,
                    carrier,
                    step,
                    review
                        .as_ref()
                        .map(|(record, text)| (record.as_str(), text.as_str())),
                )?;
            }
        }
        // A step that completed its Task could not clean up under its own live
        // Graph; the finished Graph can.
        if let (GraphOutcome::Completed, Some(task)) = (&outcome, &running.task) {
            let task = running
                .store
                .get_task(task)
                .await?
                .context("Graph Task disappeared")?;
            loopflow_execution::ops::task::retirement::schedule(&running.store, &task).await?;
        }
        Ok(outcome)
    })?)
}

/// The interrupt cursor of the Task run this Graph belongs to, or its own when
/// it was started directly.
async fn interrupt_cursor(
    store: &SharedStore,
    task: &loopflow_model::durable::TaskId,
) -> Result<i64> {
    if let Some(cursor) = std::env::var(graph_process::TASK_INTERRUPT_CURSOR_ENV)
        .ok()
        .and_then(|value| value.parse().ok())
    {
        return Ok(cursor);
    }
    Ok(store
        .latest_task_event(task)
        .await?
        .map_or(0, |event| event.id))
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
/// A Graph process that dies leaves its Processes as history; nothing resumes it.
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
            ConcreteStep::Skill(skill) => lines.push(format!("{}{suffix}", skill.skill.name)),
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
    let mut lines = vec![format!("[xor via {}]", branch.router.name)];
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
    task: Option<loopflow_model::durable::TaskId>,
    /// The `lf task run` this Graph carries its Task for: a stop keeps it from
    /// merging, and each checkpoint is where that run's next attempt sets out.
    task_run: Option<LfProcessId>,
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
        let Some(task) = self.task.as_ref().filter(|_| self.task_run.is_some()) else {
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
        // The absolute selected path becomes argv[0] in the child's Process record.
        let mut command =
            tokio::process::Command::new(loopflow_execution::os_process::resolve_lf_binary()?);
        command.current_dir(self.cwd);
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
            if self.task_run.is_some() {
                "worker"
            } else {
                "bare"
            },
        );
        command.env_remove(graph_process::TASK_INTERRUPT_CURSOR_ENV);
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
                if let Some(step) = &step {
                    record_spawner_end(
                        &self.store.sqlite,
                        RunOwner::GraphStep,
                        step,
                        None,
                        Some(&format!("{error:#}")),
                    );
                }
                return Err(error);
            }
        };
        drop(admission);
        if let (Some(step), Some(pid)) = (&step, child.id()) {
            let birth = loopflow_execution::process::os_process::process_started_at(pid)
                .ok()
                .flatten();
            self.store.sqlite.record_graph_step_pid(step, pid, birth)?;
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
            record_spawner_end(
                &self.store.sqlite,
                RunOwner::GraphStep,
                step,
                code,
                error.as_deref(),
            );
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
                // The step's input says how its last turn ended.
                if let Some((_, input)) = self.captured(step.as_ref())? {
                    if let Some(end) = self.store.sqlite.input_turn_end(&input)? {
                        if end.status.as_deref() == Some("interrupted") {
                            return Ok((StepExit::Held, step));
                        }
                        if let Some(error) = end.error {
                            anyhow::bail!("{label}: {error}");
                        }
                    }
                }
                anyhow::bail!("{label} process exited with {status}")
            }
        }
    }

    /// The conversation and input a step's Process captured; none for an operation.
    fn captured(
        &self,
        step: Option<&loopflow_model::id::LfProcessId>,
    ) -> Result<Option<(String, String)>> {
        let Some(step) = step else { return Ok(None) };
        Ok(self
            .store
            .sqlite
            .process_input(step)?
            .map(|(session, input, _)| (session, input)))
    }

    fn breakpoint_handoff(
        &self,
        step: &str,
        carrier: &LfProcessId,
        cursor: ExecutionCursor,
    ) -> Result<(String, String)> {
        let mut text = self.breakpoint_review(step, &cursor)?;
        let (body, leaf) = cursor.current_body(self.steps);
        text.push_str(&format!("\nPresent the result, links, proposed next action and questions in this conversation. Discuss questions here. When the person chooses, continue with `lf run --at-arrival {carrier} --reason <their-reply-and-selected-option>`."));
        if return_target(body, leaf.index).is_some() {
            text.push_str(
                " To change the loop decision, include `--decision advance` or `--decision iterate`.",
            );
        }
        eprintln!("{text}");
        let position = location(self.steps, &cursor)?;
        let arrival = loopflow_execution::store::task_work::BreakpointArrival {
            id: carrier.clone(),
            cursor,
            graph_process: Some(self.process.clone()),
            position: Some(position),
        };
        Ok((serde_json::to_string(&arrival)?, text))
    }

    fn breakpoint_review(&self, name: &str, cursor: &ExecutionCursor) -> Result<String> {
        let mut lines = vec![format!("Breakpoint {name}")];
        let body = if let Some(verdict) = &cursor.leaf().progress.verdict {
            // A blocked verdict's summary is its reason, which the `Blocked:`
            // line below states.
            (verdict.decision != GraphDecision::Blocked).then(|| verdict.summary.clone())
        } else if let Some(process) = &cursor.producer {
            let result = match self.captured(Some(process))? {
                Some((_, input)) => {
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
        let (session, input) = self
            .captured(Some(step))?
            .with_context(|| format!("{label} step {} captured no Session input", step.as_str()))?;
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
        let contribution = self.task.is_some() && self.task_run.is_none();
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
        if let Some(task) = self.task.as_ref().filter(|_| self.task_run.is_some()) {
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
        if let (Some(task), Some(carrier)) = (&self.task, &self.task_run) {
            if let Err(error) = loopflow_execution::store::task_work::advance_task_graph_run(
                &self.store.sqlite,
                task,
                carrier,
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
        let name = &skill.skill.name;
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
                skill: skill.skill.clone(),
                arguments: self.message.unwrap_or_default().to_string(),
            },
        )?;
        let mut args = step_cli.step_args();
        // A Task run's step is the Task's own conversation, not a bare `lf`
        // in its checkout, so it names the Task.
        if let Some(task) = self.task.as_ref().filter(|_| self.task_run.is_some()) {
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
    use super::{render_pipeline_lines, task_run_args};
    use loopflow_execution::graph::ConcreteStep;
    use std::fs;
    use tempfile::tempdir;

    /// Record the Graph run `execute` writes before any step, which each
    /// step's row references.
    fn record_run(running: &super::RunningGraph<'_>) {
        running
            .store
            .sqlite
            .record_graph(
                &running.process,
                &loopflow_execution::graph::compiled::compile(running.graph, running.steps),
                running.task.as_ref(),
                &loopflow_storage::graph_process::ExecutionStart::reserved(0),
                None,
                None,
                None,
                None,
            )
            .unwrap();
    }

    #[test]
    fn linear_on_demand_graph_steps_acquire_before_spawning() {
        use crate::lf::Cli;
        use clap::Parser;
        use loopflow_execution::graph::runner::{ExecutionCursor, SkillExecutor, SkillOutcome};
        use loopflow_execution::graph::{Command, ConcreteCommand, ConcreteSkill, Skill};
        use loopflow_execution::test_support::planning_tasks::{
            mark_issue_updated, with_planning_task,
        };
        use std::os::unix::fs::PermissionsExt;

        with_planning_task(|runtime, fixture, repo, task, state| {
            let _env = crate::test_ambient::EnvGuard::clear(&["LF_BIN"]);
            let child = fixture.directory.path().join("lf-step");
            fs::write(&child, format!(
                "#!/usr/bin/env python3\nimport sqlite3\nwith sqlite3.connect({}) as db:\n    title, = db.execute('SELECT issue_title FROM tasks WHERE id=?', ({},)).fetchone()\nassert title == 'Acquired before step', title\n",
                serde_json::to_string(&fixture.database).unwrap(),
                serde_json::to_string(task.id.as_str()).unwrap(),
            )).unwrap();
            fs::set_permissions(&child, fs::Permissions::from_mode(0o755)).unwrap();
            std::env::set_var("LF_BIN", &child);
            let cli = Cli::try_parse_from(["lf", "--batch"]).unwrap();
            let skill = ConcreteSkill {
                skill: Skill::named("probe"),
                id: None,
                interactive: false,
                interactive_name: None,
                returns: None,
                sources: Vec::new(),
            };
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
                message: None,
                cwd: repo,
                launcher: &cli,
                task: None,
                task_run: None,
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
                    let cursor = ExecutionCursor {
                        index,
                        ..Default::default()
                    };
                    let outcome = if index == 0 {
                        (&running).run_skill(&skill, &cursor).await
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
        use loopflow_execution::graph::{ConcreteSkill, Skill};
        use loopflow_execution::test_support::planning_tasks::with_planning_task;
        use std::os::unix::fs::PermissionsExt;

        with_planning_task(|runtime, fixture, repo, task, _| {
            let _env = crate::test_ambient::EnvGuard::clear(&["LF_BIN"]);
            let started = fixture.directory.path().join("started");
            let child = fixture.directory.path().join("lf-step");
            fs::write(
                &child,
                format!(
                    "#!/bin/sh\necho >> '{}'\nexec sleep 30\n",
                    started.display()
                ),
            )
            .unwrap();
            fs::set_permissions(&child, fs::Permissions::from_mode(0o755)).unwrap();
            std::env::set_var("LF_BIN", &child);
            let cli = Cli::try_parse_from(["lf", "--batch"]).unwrap();
            let skill = ConcreteStep::Skill(ConcreteSkill {
                skill: Skill::named("probe"),
                id: None,
                interactive: false,
                interactive_name: None,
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
                task_run: None,
                interrupt: Some(
                    runtime
                        .block_on(super::interrupt_cursor(&fixture.store, &task.id))
                        .unwrap(),
                ),
            };
            record_run(&running);
            let begun = std::time::Instant::now();
            let outcome = runtime.block_on(async {
                let interrupt = async {
                    while !started.exists() {
                        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                    }
                    fixture.store.append_interrupt(&task.id).await.unwrap();
                };
                let runner = GraphRunner::new(&running);
                let (outcome, ()) = tokio::join!(runner.run(&steps, 0), interrupt);
                outcome.unwrap()
            });
            assert_eq!(outcome, GraphOutcome::Interrupted);
            assert!(begun.elapsed() < std::time::Duration::from_secs(10));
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
                    task_run: None,
                    interrupt: Some(
                        runtime
                            .block_on(super::interrupt_cursor(&fixture.store, &task.id))
                            .unwrap(),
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
    fn task_run_children_carry_only_the_launch_override() {
        use clap::Parser;
        let mode = |argv: &[&str]| {
            let cli = crate::lf::Cli::try_parse_from(argv).unwrap();
            let args = task_run_args(&cli, "INF-1", &["__run"]);
            assert!(args.ends_with(&["--work", "INF-1", "__run"].map(String::from)));
            (
                args.contains(&"--batch".to_owned()),
                args.contains(&"--interactive".to_owned()),
            )
        };
        assert_eq!(mode(&["lf", "task", "run", "INF-1"]), (false, false));
        assert_eq!(mode(&["lf", "-b", "task", "run", "INF-1"]), (true, false));
        assert_eq!(mode(&["lf", "-i", "task", "run", "INF-1"]), (false, true));
    }

    #[test]
    fn breakpoint_review_reads_commands_resolves_artifacts_and_handles_missing_sources() {
        use crate::lf::Cli;
        use clap::Parser;
        use loopflow_execution::graph::runner::ExecutionCursor;
        use loopflow_execution::graph::transitions::{GraphDecision, GraphVerdict};
        use loopflow_execution::graph::{
            Breakpoint, Command, ConcreteCommand, ConcreteSkill, ConcreteStep, Skill,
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
            skill: Skill::named("work"),
            id: None,
            interactive: false,
            interactive_name: None,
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
            task_run: None,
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
        use loopflow_execution::graph::{ConcreteSkill, Skill};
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
                skill: Skill::named("probe"),
                id: None,
                interactive: false,
                interactive_name: None,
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
                task_run: None,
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
                task_run: None,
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
