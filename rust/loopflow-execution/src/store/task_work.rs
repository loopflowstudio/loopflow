//! Task membership and saved Graph positions, with observed execution state.
use crate::graph::runner::ExecutionCursor;
use crate::store::{sqlite::SqliteStore, StoreResult};
use crate::task_graph::{CapturedGraph, TaskGraph, TaskGraphPosition, TaskGraphRun};
use crate::task_work::{TaskOverview, TaskWork};
use loopflow_model::durable::TaskId;
use loopflow_model::id::LfProcessId;
#[cfg(test)]
use loopflow_storage::graph_process::ExecutionStart;
use loopflow_storage::graph_process::TaskCarrier;
use loopflow_storage::sqlite::task_work::SavedTaskGraphRow;

/// A carrier whose OS process cannot be read stays potentially running.
pub(crate) fn carrier_may_run(carrier: &TaskCarrier) -> bool {
    crate::process::os_process::carrier_evidence(carrier)
        != crate::store::ProcessIdentityEvidence::Dead
}

fn read_saved_graph(
    row: Option<SavedTaskGraphRow>,
    merges: fn(&[String]) -> bool,
) -> StoreResult<Option<TaskGraph>> {
    row.map(|row| decode_row(row).map(|row| read_task_graph(row, merges)))
        .transpose()
}

pub fn task_graph(store: &SqliteStore, task: &TaskId) -> StoreResult<Option<TaskGraph>> {
    read_saved_graph(store.task_graph_row(task)?, |_| false)
}

pub fn task_work(
    store: &SqliteStore,
    task: &TaskId,
    merges: fn(&[String]) -> bool,
) -> StoreResult<TaskWork> {
    let records = store.task_work_records(task, crate::process::os_process::observed_result)?;
    Ok(TaskWork {
        sessions: records.sessions,
        graph_processes: records.graph_processes,
        graph: read_saved_graph(records.graph, merges)?,
    })
}

pub fn task_overview(
    store: &SqliteStore,
    task: &TaskId,
    merges: fn(&[String]) -> bool,
) -> StoreResult<(TaskOverview, Vec<crate::durable::GraphProcessDetail>)> {
    let (records, details) =
        store.task_overview_records(task, crate::process::os_process::observed_result)?;
    Ok((
        TaskOverview {
            sessions: records.sessions,
            graph_processes: records.graph_processes,
            graph: read_saved_graph(records.graph, merges)?,
        },
        details,
    ))
}

/// Task conversations keep their last settled position while a run advances.
/// A run arrives at its last step before it records its outcome, so the
/// position waits for every run to settle.
pub(crate) fn settled_task_position(
    row: Option<SavedTaskGraphRow>,
    previous: Option<&TaskGraphPosition>,
    run_in_progress: bool,
) -> StoreResult<Option<TaskGraphPosition>> {
    let Some(row) = row else {
        return Ok(None);
    };
    if run_in_progress {
        return Ok(previous.cloned());
    }
    Ok(match row.run {
        None => Some(match row.breakpoint {
            Some(record) => {
                let arrival = serde_json::from_str::<BreakpointArrival>(&record)?;
                TaskGraphPosition::Breakpoint {
                    step: row.step,
                    blocker: arrival.blocked_reason().map(str::to_owned),
                    arrival: arrival.id,
                }
            }
            None => TaskGraphPosition::At { step: row.step },
        }),
        Some((_, carrier)) if carrier_may_run(&carrier) => previous.cloned(),
        Some((cursor, carrier)) => {
            let graph: CapturedGraph = serde_json::from_str(&row.graph)?;
            let cursor = serde_json::from_str(&cursor)?;
            Some(TaskGraphPosition::Run {
                at: graph
                    .step_name_of(&cursor)
                    .unwrap_or_else(|| row.step.clone()),
                step: row.step,
                lf_process_id: carrier.id.to_string(),
                running: false,
            })
        }
    })
}

fn read_task_graph(row: TaskGraphRow, merges: impl FnMut(&[String]) -> bool) -> TaskGraph {
    let run = row.run.as_ref().map(|(cursor, process)| TaskGraphRun {
        cursor,
        lf_process_id: process.id.to_string(),
        running: carrier_may_run(process),
    });
    TaskGraph::read(
        &row.graph,
        row.step,
        row.breakpoint.as_ref(),
        run,
        row.auto.as_ref(),
        row.pause,
        merges,
    )
}

/// The Task's Graph row: the graph it took up, the step it stands at or its
/// run left, and that run with the cursor its next attempt sets out from: where
/// it began, then the step after the last one it finished.
#[derive(Debug)]
pub struct TaskGraphRow {
    #[cfg(test)]
    stored_graph: String,
    pub(crate) converted: bool,
    /// LOO-1100: where a released interactive wait resumes, as its worker.
    pub released_wait: Option<ExecutionCursor>,
    pub breakpoint: Option<BreakpointArrival>,
    pub graph: CapturedGraph,
    pub step: String,
    pub run: Option<(ExecutionCursor, TaskCarrier)>,
    pub auto: Option<loopflow_storage::sqlite::Auto>,
    pub pause: Option<loopflow_storage::sqlite::task_work::PauseStage>,
}

impl TaskGraphRow {
    /// LOO-1100: resolve a released wait in its original coordinates, then
    /// expand the capture and every saved cursor together. Every reader sees
    /// the worker and its breakpoint; only a run's claim writes the result.
    fn expand_released(&mut self) {
        let mut pending = if self.run.is_none() && self.breakpoint.is_none() {
            self.graph
                .interactive_step(&self.step)
                .map(|place| place.cursor())
        } else {
            None
        };
        self.converted |= self.graph.expand_interactive(
            self.run
                .iter_mut()
                .map(|(cursor, _)| cursor)
                .chain(
                    self.breakpoint
                        .iter_mut()
                        .map(|arrival| &mut arrival.cursor),
                )
                .chain(pending.iter_mut()),
        );
        self.released_wait = pending;
    }
}

/// One visit to a breakpoint. A carrier can park only once. Its globally
/// unique ID also identifies the arrival after a Graph replacement or move.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BreakpointArrival {
    pub id: LfProcessId,
    pub cursor: ExecutionCursor,
    pub graph_process: Option<LfProcessId>,
    pub position: Option<loopflow_storage::graph::GraphPosition>,
}

impl BreakpointArrival {
    /// The blocker's summary when the worker's pending verdict at this breakpoint is `blocked`.
    pub fn blocked_reason(&self) -> Option<&str> {
        let verdict = self.cursor.leaf().progress.verdict.as_ref()?;
        (verdict.decision == crate::graph::transitions::GraphDecision::Blocked)
            .then_some(verdict.summary.as_str())
    }
}

/// A Task's Graph as another Machine takes it up: the graph it took up, the
/// step it stands at and the cursor its run sets out from again, if it is on
/// one. The run's Process stays behind.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TaskGraphRecord {
    pub breakpoint: Option<BreakpointArrival>,
    pub graph: CapturedGraph,
    pub step: String,
    pub run_start: Option<ExecutionCursor>,
}

pub(crate) fn decode_row(row: SavedTaskGraphRow) -> StoreResult<TaskGraphRow> {
    let mut row = TaskGraphRow {
        breakpoint: row
            .breakpoint
            .as_deref()
            .map(serde_json::from_str)
            .transpose()?,
        graph: serde_json::from_str(&row.graph)?,
        #[cfg(test)]
        stored_graph: row.graph,
        converted: false,
        released_wait: None,
        step: row.step,
        run: row
            .run
            .map(|(cursor, process)| serde_json::from_str(&cursor).map(|cursor| (cursor, process)))
            .transpose()
            .map_err(crate::store::StoreError::from)?,
        auto: row.auto,
        pause: row.pause,
    };
    row.expand_released();
    Ok(row)
}
pub fn task_graph_row(store: &SqliteStore, task: &TaskId) -> StoreResult<Option<TaskGraphRow>> {
    store.task_graph_row(task)?.map(decode_row).transpose()
}
pub(crate) fn task_graph_record(
    store: &SqliteStore,
    task: &TaskId,
) -> StoreResult<Option<TaskGraphRecord>> {
    store
        .task_graph_record(task)?
        .map(|row| {
            Ok(TaskGraphRecord {
                breakpoint: row
                    .breakpoint
                    .as_deref()
                    .map(serde_json::from_str)
                    .transpose()?,
                graph: serde_json::from_str(&row.graph)?,
                step: row.step,
                run_start: row
                    .run_start
                    .as_deref()
                    .map(serde_json::from_str)
                    .transpose()?,
            })
        })
        .transpose()
}
pub(crate) fn saved_graph_record(
    record: &TaskGraphRecord,
) -> StoreResult<super::sqlite::task_work::SavedTaskGraphRecord> {
    Ok(super::sqlite::task_work::SavedTaskGraphRecord {
        breakpoint: record
            .breakpoint
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?,
        graph: serde_json::to_string(&record.graph)?,
        step: record.step.clone(),
        run_start: record
            .run_start
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?,
    })
}

#[cfg(test)]
pub(crate) fn place_moved_task_graph(
    store: &SqliteStore,
    task: &TaskId,
    record: &TaskGraphRecord,
    by: Option<&LfProcessId>,
) -> StoreResult<()> {
    store.place_moved_task_graph(task, &saved_graph_record(record)?, by)
}
#[cfg(any(test, feature = "test-support"))]
pub fn take_up_task_graph(
    store: &SqliteStore,
    task: &TaskId,
    graph: &CapturedGraph,
) -> StoreResult<()> {
    store.take_up_task_graph(task, &serde_json::to_string(graph)?)
}
#[cfg(test)]
pub fn start_task_graph_run(
    store: &SqliteStore,
    task: &TaskId,
    row: &TaskGraphRow,
    cursor: &ExecutionCursor,
    carrier: (&LfProcessId, &ExecutionStart),
) -> StoreResult<bool> {
    store.start_task_graph_run(
        task,
        loopflow_storage::sqlite::task_work::TaskGraphClaim {
            graph: &row.stored_graph,
            step: &row.step,
            stopped: row.run.as_ref().map(|(_, carrier)| &carrier.id),
            arrival: row.breakpoint.as_ref().map(|stop| &stop.id),
        },
        (
            &serde_json::to_string(cursor)?,
            row.converted
                .then(|| serde_json::to_string(&row.graph))
                .transpose()?
                .as_deref(),
        ),
        carrier,
    )
}
pub fn advance_task_graph_run(
    store: &SqliteStore,
    task: &TaskId,
    carrier: &LfProcessId,
    cursor: &ExecutionCursor,
) -> StoreResult<()> {
    store.advance_task_graph_run(task, carrier, &serde_json::to_string(cursor)?)
}

#[cfg(test)]
mod tests {
    use super::read_task_graph;
    use super::TaskGraphRow;
    use crate::task_graph::{CapturedGraph, TaskGraphPosition};

    #[test]
    fn a_run_reads_running_while_its_carrier_lives() {
        let row = |pid: Option<u32>| TaskGraphRow {
            stored_graph: String::new(),
            converted: false,
            released_wait: None,
            breakpoint: None,
            graph: CapturedGraph {
                name: "proof".into(),
                steps: Vec::new(),
                ephemeral: false,
                leaves_work_open: false,
            },
            step: "implement".into(),
            run: Some((
                Default::default(),
                loopflow_storage::graph_process::TaskCarrier {
                    id: loopflow_model::id::LfProcessId::new(),
                    pid,
                    os_started_at: pid.map(|pid| {
                        crate::process::os_process::process_started_at(pid)
                            .unwrap()
                            .unwrap()
                    }),
                    died_at: None,
                },
            )),
            auto: None,
            pause: None,
        };
        let running = |row| match read_task_graph(row, |_| false).position {
            TaskGraphPosition::Run { running, .. } => running,
            TaskGraphPosition::Breakpoint { .. } | TaskGraphPosition::At { .. } => {
                panic!("the Task is on a run")
            }
        };
        assert!(running(row(Some(std::process::id()))));

        let mut child = std::process::Command::new("sleep")
            .arg("5")
            .spawn()
            .unwrap();
        let dead = row(Some(child.id()));
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(!running(dead));
        // Its end cleared the carrier's OS process: the run stopped.
        assert!(!running(row(None)));
    }
    #[test]
    fn a_released_wait_reads_as_the_worker_its_next_run_starts() {
        let skill = |name, human| {
            serde_json::json!({"Skill":{"skill":{"name":name}, "id":null, "human":human,
                "returns":null, "sources":["legacy"]}})
        };
        let graph =
            serde_json::json!({"name":"legacy","steps":[skill("note",true), skill("echo",false)]});
        let row = super::decode_row(loopflow_storage::sqlite::task_work::SavedTaskGraphRow {
            run_id: loopflow_model::id::RunId::new(),
            breakpoint: None,
            graph: graph.to_string(),
            step: "note".into(),
            run: None,
            auto: None,
            pause: None,
        })
        .unwrap();
        assert_eq!(
            row.released_wait.as_ref().map(|cursor| cursor.index),
            Some(0)
        );
        let read = read_task_graph(row, |_| false);
        assert_eq!(read.sentence, "Waiting at note.");
        assert_eq!(read.control.label, "Run: note");
        let track: Vec<_> = read.steps.iter().map(|step| step.name.as_str()).collect();
        assert_eq!(track, ["note", "after-note", "echo"]);
    }

    #[test]
    fn moved_task_graph_json_keeps_nested_values_and_stored_bytes() {
        let home = tempfile::tempdir().unwrap();
        let store = crate::store::opening::open_ephemeral(&home.path().join("store.db")).unwrap();
        let task = loopflow_model::durable::TaskId::new();
        let carrier = loopflow_model::id::LfProcessId::new();
        {
            let conn = store.conn.lock().unwrap();
            conn.execute("INSERT INTO repository_plans(id,repo,selected) VALUES('repo_11111111111111111111111111111111','/repo',1)", []).unwrap();
            conn.execute("INSERT INTO tasks(id,repository_id,issue_identifier,created_at) VALUES(?1,'repo_11111111111111111111111111111111','GRAPH-1',1)", [task.as_str()]).unwrap();
        }
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO processes(id,trace_id,started_at) VALUES(?1,?2,1)",
                rusqlite::params![carrier, loopflow_model::id::TraceId::new()],
            )
            .unwrap();
        let record = super::TaskGraphRecord {
            breakpoint: None,
            graph: CapturedGraph {
                name: "proof".into(),
                steps: Vec::new(),
                ephemeral: false,
                leaves_work_open: false,
            },
            step: "review".into(),
            run_start: Some(Default::default()),
        };
        let json = serde_json::to_value(&record).unwrap();
        assert_eq!(
            json["graph"],
            serde_json::json!({"name":"proof", "steps":[]})
        );
        super::place_moved_task_graph(&store, &task, &record, Some(&carrier)).unwrap();
        assert_eq!(
            json["run_start"],
            serde_json::to_value(record.run_start.as_ref().unwrap()).unwrap()
        );
        let saved = store.task_graph_record(&task).unwrap().unwrap();
        assert_eq!(saved.graph, serde_json::to_string(&record.graph).unwrap());
        assert_eq!(
            saved.run_start,
            Some(serde_json::to_string(record.run_start.as_ref().unwrap()).unwrap())
        );
        assert_eq!(
            super::task_graph_record(&store, &task).unwrap(),
            Some(record)
        );
        store.take_up_task_graph(&task, "{}").unwrap();
        // SQL stores valid JSON; application reads retain typed decoding failures.
        assert!(matches!(
            super::task_graph_row(&store, &task),
            Err(crate::store::StoreError::Serde(_))
        ));
        assert!(matches!(
            super::task_graph_record(&store, &task),
            Err(crate::store::StoreError::Serde(_))
        ));
    }
}
