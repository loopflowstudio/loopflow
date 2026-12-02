//! Step lines: each step the Task's current Graph run started or ended, and
//! the run's own end, as one plain line its open work sessions show without a
//! model turn. A line's key names its run, step and phase, so a receiver drops
//! the lines it holds and nobody stores what was sent.
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::store::StoreResult;
use loopflow_model::durable::TaskId;
use loopflow_storage::sqlite::SqliteStore;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepLine {
    /// `<run>/<step process>/<started|ended>`.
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

/// The Task's latest Graph run as its open work sessions show it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunLines {
    /// Each step's start, then its end once it ended, then the run's end,
    /// worded as the settle update words it; oldest first.
    pub lines: Vec<StepLine>,
    /// When the run ended, once it did. A run whose process died without
    /// writing its end ended no later than its latest step's last moment.
    pub ended_at: Option<i64>,
}

/// The lines of the Task's latest Graph run.
pub fn current_run(store: &SqliteStore, task: &TaskId) -> StoreResult<RunLines> {
    let Some(row) = store.task(task)? else {
        return Ok(RunLines::default());
    };
    let Some(graph) = store.latest_task_graph(task)? else {
        return Ok(RunLines::default());
    };
    let run = graph.id();
    let prefix = format!("{} · {} ({run})", row.identifier, graph.name);
    let mut lines = Vec::new();
    for step in &graph.steps {
        let detail = graph.step_detail(step);
        let position = detail.position();
        let id = &detail.lf_process_id;
        lines.push(StepLine {
            key: format!("{run}/{id}/started"),
            text: format!("{prefix} · {position} started"),
        });
        let (Some(ended), Some(outcome)) = (detail.completed_at, detail.outcome.as_deref()) else {
            continue;
        };
        lines.push(StepLine {
            key: format!("{run}/{id}/ended"),
            text: format!(
                "{prefix} · {position} {outcome} · {}",
                took(detail.started_at, ended)
            ),
        });
    }
    let result = crate::process::os_process::observed_result(&graph.run);
    let Some(outcome) = result.outcome() else {
        return Ok(RunLines {
            lines,
            ended_at: None,
        });
    };
    let step = graph.latest().map(|step| graph.step_detail(step));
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
    let ended_at = graph.run.ended_at.unwrap_or_else(|| {
        step.as_ref().map_or(graph.run.started_at, |step| {
            step.completed_at.unwrap_or(step.started_at)
        })
    });
    Ok(RunLines {
        lines,
        ended_at: Some(ended_at),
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
                "INSERT INTO task_checkouts(task_id,worktree) VALUES(?1,'/steps')",
                [task.as_str()],
            )
            .unwrap();
        let run = store.test_graph(
            "build",
            "/steps",
            &[("implement", Some("succeeded")), ("gate", None)],
            None,
        );
        let lines = super::current_run(&store, &task).unwrap().lines;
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
        let ended = super::current_run(&store, &task).unwrap();
        let end = ended.lines.last().unwrap();
        assert_eq!(end.key, format!("{run}/ended"));
        assert_eq!(end.text, format!("{prefix} · failed at gate · 0s"));
        assert_eq!(ended.ended_at, Some(20));

        // A later run replaces the earlier run's lines.
        let next = store.test_graph("build", "/steps", &[("implement", None)], None);
        let lines = super::current_run(&store, &task).unwrap().lines;
        assert_eq!(lines.len(), 1);
        assert!(lines[0]
            .text
            .contains(&format!("({next}) · implement started")));
    }
}
