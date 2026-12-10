//! CLI creation and the released served creation envelope. A retry keeps its ID.
use std::io::IsTerminal;
use std::path::Path;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use super::task_row::{RelatedWork, TaskEvidence, TaskRow, TaskRowGraph};
use crate::lf::TaskCommand;
use loopflow_execution::command::CommandIo;
use loopflow_execution::engine::creation::{self, TaskCreation};
use loopflow_model::durable::TaskId;
use loopflow_storage::graph_process::{Execution, ExecutionResult};
use loopflow_storage::sqlite::SqliteStore;

/// `task.create`'s answer: its receipt, the primary conversation's record, the
/// Task's parent and its row in the Work projection's shape, read when answering, so a
/// client selects the Task and opens the conversation before its planning
/// subscription lists it. The stored receipt holds neither.
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TaskCreated {
    #[serde(flatten)]
    pub receipt: CreationAnswer<CreationTask>,
    pub row: super::waves::RoadmapTask,
}

/// Read the created Task's row after its commit and join it to the answer, as
/// the `row` step of request `id`'s creation.
pub(crate) fn answer(
    id: &str,
    receipt: creation::TaskCreateReceipt,
    session: Option<loopflow_execution::ops::session::SessionRecord>,
) -> Result<TaskCreated> {
    let _creation = tracing::info_span!(target: loopflow_execution::journal::START_TIMING_TARGET, "task_creation", request_id = id).entered();
    creation::step("row", || {
        loopflow_execution::runtime::block_on(async {
            let store = loopflow_execution::store::read_existing_registry()?
                .map(std::sync::Arc::new)
                .context("no Loopflow store exists on this Machine")?;
            let task = store
                .get_task(&receipt.task.id)
                .await?
                .context("created Work is unavailable")?;
            let family = super::waves::task_with_family(&store, &task).await?;
            Ok(TaskCreated {
                receipt: CreationAnswer::from_family(
                    &family,
                    &task,
                    Some(&receipt),
                    session,
                    CreationTask::from,
                ),
                row: family.roadmap,
            })
        })
    })
}

/// The created Work. Its stored receipt retains the recovery envelope.
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct CreationAnswer<T> {
    pub task: T,
    pub graph: Option<String>,
    pub session_id: Option<loopflow_model::id::LfSessionId>,
    pub milestone: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub session: Option<loopflow_execution::ops::session::SessionRecord>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub parent: Option<T>,
    pub worktree: Option<std::path::PathBuf>,
    pub branch: Option<String>,
}

/// The served creation receipt's released Task fields.
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct CreationTask {
    #[serde(flatten)]
    pub task: TaskRow,
    #[serde(deserialize_with = "Option::deserialize")]
    state: Option<loopflow_execution::durable::TaskState>,
    reason: String,
    graph: Option<TaskRowGraph>,
    pr: Option<loopflow_model::plan::PublishedPullRequest>,
    next: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    runs_on: Option<loopflow_model::durable::TaskRunsOn>,
}

impl From<RelatedWork> for CreationTask {
    fn from(row: RelatedWork) -> Self {
        let TaskEvidence {
            lifecycle,
            reason,
            position,
            pr,
            next,
            runs_on,
        } = row.evidence;
        Self {
            task: row.work,
            state: lifecycle,
            reason,
            graph: position,
            pr,
            next,
            runs_on,
        }
    }
}

impl<T> CreationAnswer<T> {
    fn from_family(
        family: &super::waves::TaskFamily,
        task: &loopflow_storage::work::task::Task,
        receipt: Option<&creation::TaskCreateReceipt>,
        session: Option<loopflow_execution::ops::session::SessionRecord>,
        record: impl Fn(RelatedWork) -> T,
    ) -> Self {
        let (graph, session_id, milestone) = match receipt {
            Some(receipt) => (
                receipt.graph.clone(),
                receipt.session_id.clone(),
                receipt.milestone.clone(),
            ),
            None => (None, None, "filed".into()),
        };
        Self {
            task: record(RelatedWork::from(&family.roadmap)),
            graph,
            session_id,
            milestone,
            session,
            parent: family.parent.clone().map(record),
            worktree: task.worktree.clone(),
            branch: (!task.branch.is_empty()).then(|| task.branch.clone()),
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct WorkCreated {
    #[serde(flatten)]
    pub receipt: CreationAnswer<TaskRow>,
    #[serde(flatten)]
    pub evidence: TaskEvidence,
    pub runtime: Option<super::waves::TaskRuntimeSnapshot>,
}

impl WorkCreated {
    fn read(
        id: &TaskId,
        receipt: Option<&creation::TaskCreateReceipt>,
        session: Option<loopflow_execution::ops::session::SessionRecord>,
    ) -> Result<Self> {
        loopflow_execution::runtime::block_on(async {
            let store = loopflow_execution::store::read_existing_registry()?
                .map(std::sync::Arc::new)
                .context("no Loopflow store exists on this Machine")?;
            let task = store
                .get_task(id)
                .await?
                .context("created Work is unavailable")?;
            let family = super::waves::task_with_family(&store, &task).await?;
            Ok(Self {
                receipt: CreationAnswer::from_family(&family, &task, receipt, session, |row| {
                    row.work
                }),
                evidence: TaskEvidence::of(&family.roadmap),
                runtime: family.roadmap.runtime,
            })
        })
    }
}

pub fn create(
    repo: &Path,
    command: &TaskCommand,
    io: &mut CommandIo<'_>,
    approve: bool,
    agent: Option<&str>,
    json: bool,
) -> Result<()> {
    let TaskCommand::Create(crate::lf::TaskCreateArgs {
        session,
        worktree,
        request,
        no_wave,
        wave,
        parent,
        title,
        name,
        project,
        notes,
        run,
        graph,
        request_id,
    }) = command
    else {
        bail!("expected work create");
    };
    let report = match notes.as_deref() {
        Some(text) => Some(super::work::description(text, io.input)?),
        None => match request {
            Some(request) => Some(request.clone()),
            None => read_report(io.input)?,
        },
    };
    if let Some(name) = name {
        let positional_title = request
            .as_deref()
            .and_then(|text| text.lines().map(str::trim).find(|line| !line.is_empty()));
        let brief = report.filter(|text| {
            !text.trim().is_empty()
                && (notes.is_some() || title.is_some() || Some(text.trim()) != positional_title)
        });
        let work = super::work::create_named(
            repo,
            name,
            title.as_deref().or(positional_title),
            brief,
            parent.as_deref(),
            *project,
        )?;
        if json {
            let id = TaskId::from_raw(work.id.as_str());
            let answer = WorkCreated::read(&id, None, None)?;
            writeln!(io.output, "{}", serde_json::to_string_pretty(&answer)?)?;
            return Ok(());
        }
        return print_filed(&work.id, io);
    }
    let title = match (title, notes, report.as_deref()) {
        (None, Some(_), Some(report)) => Some(
            loopflow_execution::ops::task::resolve_task_create_input(None, Some(report))?.title,
        ),
        _ => title.clone(),
    };
    let id = request_id
        .clone()
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let created = creation::create(
        &id,
        TaskCreation {
            directory: repo.into(),
            title,
            request: report,
            wave: if *no_wave { None } else { wave.clone() },
            parent: parent.clone(),
            graph: graph.clone(),
            session: session.clone(),
            worktree: worktree.clone(),
            run: *run,
            agent: agent.map(str::to_owned),
            approve,
        },
    );
    let creation::Created {
        receipt,
        session,
        after,
    } = match created {
        Ok(created) => created,
        Err(error) => {
            if json {
                if let Some(result) = creation::lookup(&id).ok().flatten().and_then(|r| r.result) {
                    writeln!(io.output, "{}", serde_json::to_string_pretty(&result)?)?;
                }
            }
            return Err(error);
        }
    };
    if let Some(provider) = loopflow_execution::ops::tracker::queued_tracker(repo)
        .map(|tracker| tracker.display_name())
        // An admitted creation exchanges planning after its answer.
        .filter(|_| receipt.task.tracker_id.is_none() && after.is_none())
    {
        writeln!(
            io.error,
            "Saved locally; pending {provider} sync. Retry with `lf work link sync {}`.",
            receipt.task.identifier
        )?;
    }
    if json {
        let answer = WorkCreated::read(&receipt.task.id, Some(&receipt), session)?;
        writeln!(io.output, "{}", serde_json::to_string_pretty(&answer)?)?;
    } else {
        print_filed(
            &loopflow_model::id::WorkId::parse(receipt.task.id.as_str())?,
            io,
        )?;
    }
    if *run && approve {
        // The first Graph attempt identifies this launch's carrier. Batch callers
        // wait for that run, including its retries, not just its first attempt.
        if let Some(launch) = creation::lookup(&id)?.and_then(|r| r.launch) {
            if let loopflow_execution::engine::task::TaskRun::Running { graph_process, .. } =
                serde_json::from_value(launch)?
            {
                let store = loopflow_execution::store::read_existing_registry()?
                    .ok_or_else(|| anyhow::anyhow!("Machine registry is unavailable"))?;
                let task = loopflow_execution::store::children::resolve_task_id(
                    &store.sqlite,
                    &receipt.task.identifier,
                    None,
                )?
                .ok_or_else(|| {
                    anyhow::anyhow!("created Work {} is unknown", receipt.task.identifier)
                })?;
                // The carrier stays live between attempts. Successful arrival
                // can clear it before the last Graph records its result.
                let (last, result) = loop {
                    let carrying = store
                        .sqlite
                        .task_graph_row(&task)?
                        .and_then(|row| row.run)
                        .is_some_and(|(_, carrier)| {
                            loopflow_execution::process::os_process::carrier_evidence(&carrier)
                                != loopflow_execution::store::ProcessIdentityEvidence::Dead
                        });
                    if !carrying {
                        let last = store.sqlite.latest_task_graph(&task)?.ok_or_else(|| {
                            anyhow::anyhow!("creation Graph {graph_process} is unavailable")
                        })?;
                        let result = graph_result(&store.sqlite, &last.run)?;
                        if result != ExecutionResult::Running {
                            break (last, result);
                        }
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                };
                if result != ExecutionResult::Succeeded {
                    bail!(
                        "Work run ended: Graph {} {}",
                        last.id(),
                        result.outcome().unwrap_or("running")
                    );
                }
            }
        }
    }
    if *run && !approve && receipt.session_id.is_some() {
        if !json && std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
            let status = std::process::Command::new(std::env::current_exe()?)
                .args(["resume", "--work", &receipt.task.identifier])
                .current_dir(repo)
                .status()?;
            if !status.success() {
                bail!(
                    "open its conversation with `lf resume --work {}`",
                    receipt.task.identifier
                );
            }
        } else if !json {
            writeln!(
                io.output,
                "Open its conversation: lf resume --work {}",
                receipt.task.identifier
            )?;
        }
    }
    // Planning exchange runs after the answer; this process waits for it.
    if let Some(after) = after {
        after.run();
    }
    Ok(())
}

fn print_filed(id: &loopflow_model::id::WorkId, io: &mut CommandIo<'_>) -> Result<()> {
    let store = loopflow_execution::store::read_existing_registry()?
        .context("no Loopflow store exists on this Machine")?;
    let work = super::waves::saved_row(&store.sqlite, id.as_str())?;
    writeln!(io.output, "{} · {}", work.identifier, work.title)?;
    if let Some(parent) = work.parent_id {
        let label = store
            .sqlite
            .work_label(&TaskId::from_raw(parent.as_str()))?;
        writeln!(io.output, "  parent: {label}")?;
    }
    Ok(())
}

fn graph_result(store: &SqliteStore, run: &Execution) -> Result<ExecutionResult> {
    let result = loopflow_execution::process::os_process::observed_result(run);
    if result == ExecutionResult::Unknown && run.ended_at.is_none() {
        // The Graph can record its result and exit between our SQLite and OS reads.
        // Read that same run after observing its exit before reporting it as unknown.
        return Ok(store
            .graph_process(run.id.as_str())?
            .map(|(graph, _)| graph.run.result())
            .filter(|result| *result != ExecutionResult::Running)
            .unwrap_or(ExecutionResult::Unknown));
    }
    Ok(result)
}

pub fn read_report(input: &mut dyn std::io::Read) -> Result<Option<String>> {
    let mut report = String::new();
    input.read_to_string(&mut report)?;
    Ok((!report.trim().is_empty()).then_some(report))
}

#[cfg(test)]
mod tests {
    use std::process::{Command, Stdio};

    use loopflow_model::id::LfProcessId;
    use loopflow_storage::graph::CompiledGraph;
    use loopflow_storage::graph_process::{ExecutionResult, ExecutionStart, RunOwner};
    use loopflow_storage::rows::now_unix;

    #[test]
    fn graph_exit_uses_the_result_written_since_the_last_read() {
        let home = tempfile::tempdir().unwrap();
        let store =
            loopflow_execution::store::opening::open_ephemeral(&home.path().join("db")).unwrap();
        let id = LfProcessId::new();
        let mut child = Command::new("/bin/cat")
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let started_at = now_unix();
        let start = ExecutionStart {
            started_at,
            pid: Some(child.id()),
            os_started_at: Some(
                loopflow_execution::process::os_process::process_started_at(child.id())
                    .unwrap()
                    .unwrap(),
            ),
            caller_session: None,
        };
        store
            .record_graph(
                &id,
                &CompiledGraph {
                    name: "gate".into(),
                    steps: vec![],
                },
                None,
                &start,
                None,
                None,
                None,
                None,
            )
            .unwrap();
        let (graph, _) = store.graph_process(id.as_str()).unwrap().unwrap();
        store
            .finish_run(RunOwner::GraphRun, &id, now_unix(), Some(0), None)
            .unwrap();
        assert!(child.wait().unwrap().success());

        assert_eq!(
            loopflow_execution::process::os_process::observed_result(&graph.run),
            ExecutionResult::Unknown
        );
        assert_eq!(
            super::graph_result(&store, &graph.run).unwrap(),
            ExecutionResult::Succeeded
        );
    }
}
