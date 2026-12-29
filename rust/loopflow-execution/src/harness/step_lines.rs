//! Step lines: each step a Task's Graph runs started or ended, and
//! the run's own end, as one plain line its open work sessions show without a
//! model turn. A line's key names its run, step and phase, so a receiver drops
//! the lines it holds and nobody stores what was sent.
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::process::os_process;
use crate::store::{ProcessIdentityEvidence, StoreResult};
use loopflow_model::durable::TaskId;
use loopflow_storage::graph_process::{Execution, ExecutionResult, GraphExecution};
use loopflow_storage::sqlite::SqliteStore;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepLine {
    /// `<run>/<step process>/<started|ended>` or `<run>/ended`.
    pub key: String,
    pub text: String,
}

/// Where the Machine server keeps step files.
pub fn directory(home: &Path) -> PathBuf {
    home.join("steps")
}

/// The newest step line of the provider process's Task, which the Machine
/// server keeps for a harness that shows it live (Claude's status line).
pub fn file(home: &Path, process: &loopflow_model::id::AgentProcessId) -> PathBuf {
    directory(home).join(process.as_str())
}

/// One Graph run as its open work sessions show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunLines {
    /// Each step's start, then its end once it ended, then the run's end,
    /// worded as the settle update words it; oldest first.
    pub lines: Vec<StepLine>,
    /// When the run wrote its end. A run whose process died without writing
    /// it has none, so every open conversation shows its ending.
    pub ended_at: Option<i64>,
}

impl RunLines {
    pub fn visible_to(&self, started_at: i64) -> bool {
        self.ended_at.is_none_or(|ended| ended >= started_at)
    }
}

/// Launch order keeps a recovered run's ending ahead of its retry.
pub fn task_runs(store: &SqliteStore, task: &TaskId) -> StoreResult<Vec<RunLines>> {
    let Some(row) = store.task(task)? else {
        return Ok(Vec::new());
    };
    store
        .task_graphs(task)?
        .iter()
        .map(|graph| run_lines(store, &row.identifier, graph))
        .collect()
}

fn run_lines(
    store: &SqliteStore,
    identifier: &str,
    graph: &GraphExecution,
) -> StoreResult<RunLines> {
    let observed = os_process::observed_result(&graph.run);
    // A live Graph may still reap its steps and record their real exits.
    let mut dead_steps = Vec::new();
    if observed != ExecutionResult::Running {
        for step in &graph.steps {
            if step.run.ended_at.is_none()
                && os_process::step_evidence(&step.run, &graph.run) == ProcessIdentityEvidence::Dead
            {
                dead_steps.push(&step.run.id);
            }
        }
    }
    // Pi keeps the first ending for each key. Pick up exits written between
    // the Task snapshot and the OS checks before publishing any unknowns.
    let died = observed == ExecutionResult::Unknown && graph.run.ended_at.is_none();
    let refreshed = if died || !dead_steps.is_empty() {
        store
            .graph_process(graph.id().as_str(), Execution::result)?
            .map(|(current, _)| current)
    } else {
        None
    };
    let graph = refreshed.as_ref().unwrap_or(graph);
    let result = match graph.run.result() {
        ExecutionResult::Running => observed,
        recorded => recorded,
    };
    let run = graph.id();
    let prefix = format!("{identifier} · {} ({run})", graph.name);
    let mut lines = Vec::new();
    for step in &graph.steps {
        let detail = step.detail(&graph.compiled);
        let position = detail.position();
        let id = &detail.lf_process_id;
        lines.push(StepLine {
            key: format!("{run}/{id}/started"),
            text: format!("{prefix} · {position} started"),
        });
        let ending = match (detail.completed_at, detail.outcome.as_deref()) {
            (Some(ended), Some(outcome)) => {
                format!("{outcome} · {}", took(detail.started_at, ended))
            }
            (None, _) if dead_steps.contains(&id) => "unknown".to_owned(),
            _ => continue,
        };
        lines.push(StepLine {
            key: format!("{run}/{id}/ended"),
            text: format!("{prefix} · {position} {ending}"),
        });
    }
    let Some(outcome) = result.outcome() else {
        return Ok(RunLines {
            lines,
            ended_at: None,
        });
    };
    let step = graph.latest().map(|step| step.detail(&graph.compiled));
    let ending = super::task_updates::run_end(outcome, step.as_ref());
    // A run that died without writing its end has no span to show.
    let text = match graph.run.ended_at {
        Some(ended) => format!(
            "{prefix} · {ending} · {}",
            took(graph.run.started_at, ended)
        ),
        None => format!("{prefix} · {ending}"),
    };
    lines.push(StepLine {
        key: format!("{run}/ended"),
        text,
    });
    Ok(RunLines {
        lines,
        ended_at: graph.run.ended_at,
    })
}

fn took(started: i64, ended: i64) -> String {
    crate::desktop_exits::duration(chrono::TimeDelta::seconds((ended - started).max(0)))
}

#[cfg(test)]
mod tests {
    use loopflow_model::durable::TaskId;
    use loopflow_storage::graph_process::RunOwner;

    #[test]
    fn a_run_reads_as_each_step_starting_then_ending() {
        let home = tempfile::tempdir().unwrap();
        let store = crate::store::opening::open_ephemeral(&home.path().join("db")).unwrap();
        let task = TaskId::new();
        store
            .create_task(&loopflow_storage::work::task::NewTask {
                parent_task_id: None,
                repository_id: crate::repository::location::ensure_repository(&store, "/steps")
                    .unwrap(),
                id: task.clone(),
                project_id: None,
                title: "Steps".into(),
                description: String::new(),
                due_date: None,
            })
            .unwrap();
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO workspaces(work_id,path,repo_id) VALUES(?1,'/steps',(SELECT repository_id FROM tasks WHERE id=?1))",
                [task.as_str()],
            )
            .unwrap();
        let run = store.test_graph(
            "build",
            "/steps",
            &[("implement", Some("succeeded")), ("gate", None)],
            None,
        );
        let lines = super::task_runs(&store, &task).unwrap().remove(0).lines;
        let texts = lines
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>();
        let identifier = store.task(&task).unwrap().unwrap().identifier;
        let prefix = format!("{identifier} · build ({run})");
        assert_eq!(
            texts,
            [
                format!("{prefix} · implement started"),
                format!("{prefix} · implement succeeded · 0s"),
                format!("{prefix} · gate started"),
            ]
        );
        assert!(lines[0].key.starts_with(&format!("{run}/")));
        assert!(lines[1].key.ends_with("/ended"));

        // The run's end follows its steps, naming where it stopped.
        store
            .finish_run(RunOwner::GraphRun, &run, 20, Some(1), Some("lint failed"))
            .unwrap();
        let ended = super::task_runs(&store, &task).unwrap().remove(0);
        let end = ended.lines.last().unwrap();
        assert_eq!(end.key, format!("{run}/ended"));
        assert_eq!(end.text, format!("{prefix} · failed at gate · 0s"));
        assert_eq!(ended.ended_at, Some(20));

        assert!(ended.visible_to(20));
        assert!(!ended.visible_to(21));
    }

    #[test]
    fn an_observed_death_picks_up_exits_written_since_the_snapshot() {
        let home = tempfile::tempdir().unwrap();
        let store = crate::store::opening::open_ephemeral(&home.path().join("db")).unwrap();
        let run = store.test_graph_started("build", "/steps", &[("gate", None)], None, 10);
        let mut graph = store
            .graphs_at(std::path::Path::new("/steps"))
            .unwrap()
            .remove(0);
        for process in [&mut graph.run, &mut graph.steps[0].run] {
            process.pid = Some(std::process::id());
            process.os_started_at = Some(1);
        }
        store
            .finish_run(
                RunOwner::GraphStep,
                &graph.steps[0].run.id,
                12,
                Some(0),
                None,
            )
            .unwrap();
        store
            .finish_run(RunOwner::GraphRun, &run, 13, Some(130), None)
            .unwrap();

        let ended = super::run_lines(&store, "TASK", &graph).unwrap();
        assert_eq!(ended.ended_at, Some(13));
        assert!(ended.lines[1].text.ends_with("gate succeeded · 2s"));
        assert!(ended.lines[2].text.ends_with("interrupted at gate · 3s"));

        // A stale step alone also needs the re-read.
        graph.run.ended_at = Some(13);
        graph.run.exit_code = Some(130);
        assert_eq!(super::run_lines(&store, "TASK", &graph).unwrap(), ended);
    }

    #[test]
    fn a_dead_step_waits_for_its_graph_to_record_the_exit() {
        let home = tempfile::tempdir().unwrap();
        let store = crate::store::opening::open_ephemeral(&home.path().join("db")).unwrap();
        store.test_graph("build", "/steps", &[("gate", None)], None);
        let mut graph = store
            .graphs_at(std::path::Path::new("/steps"))
            .unwrap()
            .remove(0);
        graph.run.pid = Some(std::process::id());
        graph.run.os_started_at =
            super::os_process::process_started_at(std::process::id()).unwrap();
        graph.steps[0].run.pid = Some(std::process::id());
        graph.steps[0].run.os_started_at = Some(1);
        assert_eq!(
            super::run_lines(&store, "TASK", &graph)
                .unwrap()
                .lines
                .len(),
            1
        );
        graph.run.os_started_at = Some(1);
        let lines = super::run_lines(&store, "TASK", &graph).unwrap().lines;
        assert_eq!(lines.len(), 3);
        assert!(lines[1].text.ends_with("gate unknown"));
        assert!(lines[2].text.ends_with("unknown at gate"));
    }
}
