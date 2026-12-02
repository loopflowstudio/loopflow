//! Step lines: each step the Task's current Graph run started or ended, as one
//! plain line its open work sessions show without a model turn. A line's key
//! names its run, step and phase, so a receiver drops the lines it holds and
//! nobody stores what was sent.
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

/// The lines of the Task's latest Graph run, oldest first: each step's start,
/// then its end once it ended.
pub fn current_run(store: &SqliteStore, task: &TaskId) -> StoreResult<Vec<StepLine>> {
    let Some(row) = store.task(task)? else {
        return Ok(Vec::new());
    };
    let (_, graphs) = store.task_progress_records(task)?;
    let Some(graph) = graphs.last() else {
        return Ok(Vec::new());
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
        let took = crate::desktop_exits::duration(chrono::TimeDelta::seconds(
            (ended - detail.started_at).max(0),
        ));
        lines.push(StepLine {
            key: format!("{run}/{id}/ended"),
            text: format!("{prefix} · {position} {outcome} · {took}"),
        });
    }
    Ok(lines)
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
        let lines = super::current_run(&store, &task).unwrap();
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

        // A later run replaces the earlier run's lines.
        store
            .finish_run(RunOwner::GraphRun, &run, 20, Some(1), Some("lint failed"))
            .unwrap();
        let next = store.test_graph("build", "/steps", &[("implement", None)], None);
        let lines = super::current_run(&store, &task).unwrap();
        assert_eq!(lines.len(), 1);
        assert!(lines[0]
            .text
            .contains(&format!("({next}) · implement started")));
    }
}
