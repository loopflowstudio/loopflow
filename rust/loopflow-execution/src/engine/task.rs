//! The `task` namespace's core loop: run, auto, steer, report, wait and
//! interrupt a Task, and claim or unassign it.
//!
//! A run and an auto on outlive the request that starts them. From a terminal the
//! `lf` process is their carrier; a served request has none, so [`run`] and
//! [`auto_on`] start the same command detached ([`super::launch`]) and return the
//! result it reports, the value its CLI spelling prints with `--json`. Each
//! runs here: the caller sends a Task another Machine runs to that Machine,
//! whose server starts it with the `environment` the sender carried.

use super::steer::{SteerDelivery, SteerReached, SteerReceipt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::{launch, Error, ErrorCode, Result};
use crate::ops::task::{TaskControlResult, TaskSnapshot, TaskWaitUntil};
use crate::ops::task_ownership::OwnershipChange;
use crate::read_stream::{Subscription, Transport};
use loopflow_model::durable::TaskOwnership;
use loopflow_model::id::{LfProcessId, RunId};

/// What `task.run` started.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum TaskRun {
    /// The run's Graph process registered; it goes on without its launcher.
    Running {
        issue: String,
        /// The graph and where the run set out: `code from implement`.
        run: String,
        /// The run can reach a merging step before stopping, and nobody turned
        /// auto off.
        merges: bool,
        run_id: RunId,
        graph_process: LfProcessId,
        /// Where the run's output goes once its launcher lets go; null while a
        /// terminal (`-b`, `-i`) keeps it.
        log: Option<PathBuf>,
    },
    /// Auto is off and the Graph reached its landing step.
    Waiting { issue: String, step: String },
    /// Nothing remained: the Task is at `end`.
    Ended { issue: String },
}

impl TaskRun {
    /// What `lf task run` prints; a run its terminal keeps prints nothing here.
    pub fn render(&self) -> Option<String> {
        match self {
            Self::Running {
                issue,
                run,
                merges,
                run_id,
                log: Some(log),
                ..
            } => Some(format!(
                "{issue} · {run} running as Run {run_id}{}\n  follow: lf run show {run_id}\n  log:    {}",
                if *merges {
                    format!("\n  merges: this run may merge the PR; `lf work update {issue} --auto off` stops it")
                } else {
                    String::new()
                },
                log.display()
            )),
            Self::Running { log: None, .. } => None,
            Self::Waiting { issue, step } => Some(format!("Task {issue} waits at {step}")),
            Self::Ended { issue } => Some(format!("Task {issue} reached the end of its Flow")),
        }
    }
}

/// What `task.auto.off` turned off.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AutoOff {
    pub issue: String,
    /// Auto was on before this.
    pub was_on: bool,
}

impl AutoOff {
    pub fn render(&self) -> String {
        format!("{}: auto off", self.issue)
    }
}

/// One reading of `task.wait`: the Task now, and whether it reached the state waited for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Waited {
    pub reached: bool,
    pub task: TaskSnapshot,
}

/// `task.run`: start the Task's run detached, as `lf [-b] [-a <agent>] task
/// run <issue> [--from <step>]` does, and return once it is known. `approve`
/// runs every step headless to `end`, as `-b` does, and writes no auto;
/// without it the run stops at the next breakpoint. With no
/// `agent`, each step's harness is the repository's configured default.
pub fn run(
    directory: &Path,
    issue: &str,
    request: &TaskRunRequest,
    environment: &[(String, String)],
) -> Result<TaskRun> {
    launch::start_with(directory, &request.argv(issue), environment)
}

/// Start the request's own carrier. Its report is sent after the Graph
/// registers, or after the admission reaches a stop without launching.
pub fn admit(
    directory: &Path,
    request: &loopflow_model::contract::RunAdmitRequest,
    environment: &[(String, String)],
) -> Result<loopflow_model::contract::RunAdmitResult> {
    use loopflow_model::contract::FlowSelector;

    let loopflow_model::contract::RunAdmitRequest {
        creation_id: request_id,
        work_id,
        flow,
        from,
        agent,
        approve,
        ..
    } = request;
    super::creation::validate_id(request_id)?;
    let mut args = Vec::new();
    if *approve {
        args.push("-b".into());
    }
    if let Some(agent) = agent {
        args.extend(["-a".into(), agent.clone()]);
    }
    args.extend([
        "run".into(),
        "--json".into(),
        format!("--request-id={request_id}"),
    ]);
    if let Some(from) = from {
        args.push(format!("--from={from}"));
    }
    if let Some(FlowSelector::Inline { yaml }) = flow {
        args.push(format!("--flow={yaml}"));
    }
    args.extend(["--".into(), work_id.to_string()]);
    match flow {
        Some(FlowSelector::Named { name }) => args.push(name.clone()),
        Some(FlowSelector::Inline { .. }) | None => {}
        Some(_) => return Err(Error::new(ErrorCode::Invalid, "Unsupported Flow selector")),
    }
    launch::start_with(directory, &args, environment)
}

/// `task.auto.on`: turn auto on and start the Task's run detached. A live run
/// carries on and a finished one stays finished; either way this returns what
/// `task.run` returns.
pub fn auto_on(
    directory: &Path,
    issue: &str,
    environment: &[(String, String)],
    merges: fn(&[String]) -> bool,
) -> Result<TaskRun> {
    use crate::ops::task::auto::Settled;
    let settled = crate::ops::task::auto::on_before_run(issue, merges)
        .map_err(written)?
        .ok_or_else(|| missing(issue))?;
    match settled {
        None => {
            let request = TaskRunRequest {
                graph: None,
                from: None,
                agent: None,
                approve: false,
                at_arrival: None,
                decision: None,
                reason: None,
            };
            run(directory, issue, &request, environment)
        }
        Some(Settled::Ended(task)) => Ok(TaskRun::Ended {
            issue: task.identifier,
        }),
        Some(Settled::Running {
            task,
            run,
            merges,
            graph_process,
        }) => {
            let store = crate::runtime::block_on(crate::store::open_existing_store())
                .map_err(written)?
                .ok_or_else(|| missing(issue))?;
            let run_id = store
                .sqlite
                .run_id_for_attempt(&graph_process)
                .map_err(written)?
                .ok_or_else(|| missing(issue))?;
            let log = crate::process::launch_log::graph_log_path(graph_process.as_str());
            Ok(TaskRun::Running {
                issue: task.identifier,
                run,
                merges,
                run_id,
                graph_process,
                log: Some(log),
            })
        }
    }
}

/// `task.auto.off`: turn the Task's auto setting off. Nothing is killed: the run waits at its next breakpoint or
/// merging step until `task.auto.on` turns auto on again.
pub fn auto_off(issue: &str, reason: Option<&str>) -> Result<AutoOff> {
    let (issue, was_on) = crate::ops::task::auto::off(issue, reason)
        .map_err(written)?
        .ok_or_else(|| missing(issue))?;
    Ok(AutoOff { issue, was_on })
}

/// Save a direction once. When the owner could not be reached, wait for the
/// exchange and read the acknowledgement for this comment before answering.
pub async fn steer(
    store: &crate::store::Store,
    task: &crate::work::task::Task,
    message: &str,
    delivery_mode: loopflow_storage::steer::SteerDeliveryMode,
    participant: Option<String>,
    elsewhere: Option<(loopflow_model::durable::MachineRef, String)>,
    read_delivery: impl FnOnce(
        &loopflow_storage::sqlite::SqliteStore,
        &loopflow_model::id::SteerId,
    ) -> anyhow::Result<SteerDelivery>,
) -> anyhow::Result<SteerReceipt> {
    use crate::ops::{
        planning_sync,
        task::{append_task_comment_as, repository_for_task},
    };
    use loopflow_storage::sqlite::tracker_actions::ActionOwner;
    let repo = repository_for_task(store, task)?;
    let repo = repo.to_string_lossy();
    let owner = ActionOwner::Task(task.id.clone());
    // Callers validate before any peer is dialed; the append validates again.
    let comment = append_task_comment_as(store, task, message, Some(delivery_mode), || {
        Ok(participant)
    })?;
    let steer = store
        .sqlite
        .steer_by_source(&format!("comment:{comment}"), "local")?
        .ok_or_else(|| {
            Error::new(
                ErrorCode::OutcomeUnknown,
                format!("comment {comment} derived no steer"),
            )
        })?;
    let id = &steer.id;
    let delivery = match elsewhere {
        None => {
            let delivery = SteerDelivery::saved(id, read_delivery(&store.sqlite, id));
            planning_sync::sync_after_save(store, &repo, Some(&owner)).await;
            delivery
        }
        Some((machine, reason)) => {
            planning_sync::sync_saved(store, &repo, Some(&owner)).await;
            let name = machine.name();
            let carrier = store.sqlite.comment_carrier(&task.id, &comment)?;
            let (reached, sentence) = match carrier {
                Some(carrier) => {
                    let carrier = match carrier.as_str() {
                        "linear" => "Linear",
                        "asana" => "Asana",
                        "hub" => "the hub",
                        other => other,
                    };
                    let next = if store.sqlite.task_state(&task.id)?.is_terminal() {
                        format!("{} is finished", task.identifier)
                    } else {
                        format!("{name} reads it when it next syncs")
                    };
                    (
                        SteerReached::Shared,
                        format!("Queued {id} in {carrier} for {name}; {reason}. {next}"),
                    )
                }
                None => (
                    SteerReached::Here,
                    format!("Saved {id} here for {name}; {reason}. Sync is pending."),
                ),
            };
            SteerDelivery {
                reached,
                runs_on: Some(machine),
                sentence,
                sessions: Vec::new(),
            }
        }
    };
    Ok(SteerReceipt {
        identifier: Some(task.identifier.clone()),
        steer_id: steer.id,
        delivery,
    })
}

/// `task.interrupt`: stop the Task's live Graph or Task run and its scheduled
/// automation, as `lf task interrupt <issue>` does. The receipt says what the
/// interrupt reached, or that nothing ran.
pub fn interrupt(issue: &str) -> Result<TaskControlResult> {
    crate::ops::task::task_interrupt(issue).map_err(written)
}

/// `task.claim` / `task.unassign`, here: the caller sends a Task whose
/// ownership another Machine writes to that Machine.
pub fn ownership(directory: &Path, issue: &str, change: OwnershipChange) -> Result<TaskOwnership> {
    let repo = crate::ops::task::task_repository(directory, Some(issue)).map_err(written)?;
    crate::ops::task_ownership::change(&repo, issue, change).map_err(written)
}

/// One `task.wait` reading: the Task now and whether it reached `until`.
pub fn waited(issue: &str, until: TaskWaitUntil, merges: fn(&[String]) -> bool) -> Result<Waited> {
    match crate::ops::task::task_wait_now(issue, until, merges) {
        Ok(Some((task, reached))) => Ok(Waited { reached, task }),
        Ok(None) => Err(missing(issue)),
        Err(error) => Err(Error::refused(&error.into(), ErrorCode::Unavailable)),
    }
}

/// `lf task wait`: read until the Task reaches `until` or `timeout` passes,
/// and return the last reading.
pub fn wait(
    issue: &str,
    until: TaskWaitUntil,
    timeout: Option<Duration>,
    merges: fn(&[String]) -> bool,
) -> Result<Waited> {
    match crate::ops::task::task_wait(issue, until, timeout, merges) {
        Ok(Some((task, reached))) => Ok(Waited { reached, task }),
        Ok(None) => Err(missing(issue)),
        Err(error) => Err(Error::refused(&error.into(), ErrorCode::Unavailable)),
    }
}

/// `task.wait` as a subscription: a reading whenever the Task changes, the
/// last one `reached`.
pub fn subscribe_wait(
    issue: String,
    until: TaskWaitUntil,
    merges: fn(&[String]) -> bool,
    transport: Transport,
) -> anyhow::Result<Option<Subscription>> {
    crate::read_stream::start(
        crate::read_stream::Watch::State,
        (issue, until),
        move |store, (issue, until): (String, TaskWaitUntil)| async move {
            let store = crate::read_stream::require_store(store)?;
            match crate::ops::task::task_wait_reading(&store, &issue, until, merges).await? {
                Some((task, reached)) => Ok(Waited { reached, task }),
                None => Err(missing(&issue).into()),
            }
        },
        transport,
    )
}

fn written(error: impl Into<anyhow::Error>) -> Error {
    Error::written(&error.into())
}

pub(super) fn missing(issue: &str) -> Error {
    Error::new(ErrorCode::NotFound, format!("no Task exists for {issue:?}"))
        .with(serde_json::json!({ "task": issue }))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TaskRunRequest {
    #[serde(deserialize_with = "Option::deserialize")]
    pub graph: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub from: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub agent: Option<String>,
    pub approve: bool,
    #[serde(deserialize_with = "Option::deserialize")]
    pub at_arrival: Option<LfProcessId>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub decision: Option<crate::graph::transitions::GraphDecision>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub reason: Option<String>,
}

impl TaskRunRequest {
    pub fn argv(&self, issue: &str) -> Vec<String> {
        let mut args = run_flags(self.agent.as_deref(), self.approve);
        args.extend(["task", "run", issue].map(str::to_owned));
        args.extend(self.graph.iter().cloned());
        for (flag, value) in [
            ("--from", self.from.as_deref()),
            (
                "--at-arrival",
                self.at_arrival.as_ref().map(LfProcessId::as_str),
            ),
            ("--decision", self.decision.map(|d| d.as_str())),
            ("--reason", self.reason.as_deref()),
        ] {
            if let Some(value) = value {
                args.extend([flag.into(), value.into()]);
            }
        }
        args.push("--json".into());
        args
    }
}

fn run_flags(agent: Option<&str>, approve: bool) -> Vec<String> {
    let mut args = Vec::new();
    if approve {
        args.push("--batch".into());
    }
    if let Some(agent) = agent {
        args.extend(["--agent".into(), agent.into()]);
    }
    args
}

#[cfg(test)]
mod tests {
    use super::{AutoOff, TaskRun};
    use serde::{de::DeserializeOwned, Serialize};

    /// A response fixture's `result` decodes as `T` and encodes back unchanged.
    fn result<T: DeserializeOwned + Serialize>(raw: &str) -> T {
        let message: serde_json::Value = serde_json::from_str(raw).unwrap();
        let typed: T = serde_json::from_value(message["result"].clone()).unwrap();
        assert_eq!(serde_json::to_value(&typed).unwrap(), message["result"]);
        typed
    }

    #[test]
    fn results_match_the_shared_fixtures_without_defaults() {
        let running: TaskRun = result(include_str!(
            "../../tests/fixtures/dto/server/task_running.json"
        ));
        let text = running.render().unwrap();
        assert!(text.contains("running as Run run_"));
        assert!(text.contains("follow: lf run show run_"));
        assert!(!text.contains("may merge the PR"));
        let TaskRun::Running {
            issue,
            run,
            graph_process,
            run_id,
            log,
            ..
        } = running
        else {
            panic!("the fixture is a running Task")
        };
        let merging = TaskRun::Running {
            issue,
            run,
            merges: true,
            graph_process,
            run_id,
            log,
        };
        assert!(merging
            .render()
            .unwrap()
            .contains("this run may merge the PR; `lf work update LOO-1 --auto off` stops it"));
        let off: AutoOff = result(include_str!(
            "../../tests/fixtures/dto/server/task_auto_off_answer.json"
        ));
        assert_eq!(off.render(), "LOO-1: auto off");
        // A missing field is an error, never a default.
        assert!(serde_json::from_str::<TaskRun>(r#"{"state":"running","issue":"LOO-1"}"#).is_err());
        let ended = TaskRun::Ended {
            issue: "LOO-1".into(),
        };
        assert_eq!(
            serde_json::to_value(&ended).unwrap(),
            serde_json::json!({"state": "ended", "issue": "LOO-1"})
        );
        assert_eq!(
            ended.render().unwrap(),
            "Task LOO-1 reached the end of its Flow"
        );
    }
}
