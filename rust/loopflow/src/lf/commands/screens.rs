//! Complete, typed payloads for a board, Task detail and Session card.

use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use super::waves::{
    Evidence, NextMove, PrSnapshot, RoadmapSnapshot, RoadmapTask, TaskConditionState, TaskSummary,
};
use loopflow_execution::durable::{GraphProcessDetail, TaskSection, TaskState};
use loopflow_execution::ops::session::{SessionRecord, SessionState};
use loopflow_model::comment::TaskComments;
use loopflow_storage::work::task::{CiCheck, CiState, Task};

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PlanBoard {
    pub tasks: Evidence<PlanBoardTask>,
    pub generated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PlanBoardTask {
    pub id: String,
    pub identifier: String,
    pub title: String,
    pub section: TaskSection,
    pub state: TaskState,
    #[serde(deserialize_with = "Option::deserialize")]
    pub pr: Option<BoardPr>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub waiting_on: Option<NextMove>,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct BoardPr {
    pub url: String,
}

impl From<RoadmapTask> for PlanBoardTask {
    fn from(row: RoadmapTask) -> Self {
        Self {
            state: row.lifecycle,
            id: row.task.work.id,
            identifier: row.task.work.identifier,
            title: row.task.work.title,
            section: row.section,
            pr: row.reference.pull_request.map(|pr| BoardPr { url: pr.url }),
            waiting_on: matches!(
                row.condition.state,
                TaskConditionState::Waiting | TaskConditionState::Blocked
            )
            .then_some(row.next_move),
        }
    }
}

impl From<RoadmapSnapshot> for PlanBoard {
    fn from(plan: RoadmapSnapshot) -> Self {
        Self {
            generated_at: plan.generated_at,
            tasks: match plan.tasks {
                Evidence::Ok { items, truncated } => Evidence::Ok {
                    items: items.into_iter().map(PlanBoardTask::from).collect(),
                    truncated,
                },
                Evidence::Unavailable { reason } => Evidence::Unavailable { reason },
            },
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TaskDetail {
    pub task: TaskSummary,
    pub section: TaskSection,
    pub state: TaskState,
    #[serde(deserialize_with = "Option::deserialize")]
    pub pr: Option<PrSnapshot>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub checks: Option<TaskChecks>,
    pub graph_processes: Vec<GraphProcessDetail>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub comments: Option<TaskComments>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub current_session: Option<SessionRecord>,
}

/// Recorded required checks, pinned to the observed PR head. Null means unobserved.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TaskChecks {
    pub head_sha: String,
    pub state: CiState,
    pub failing_checks: Vec<CiCheck>,
    pub observed_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SessionCard {
    pub session: SessionRecord,
    pub liveness: SessionLiveness,
    /// The recorded occupied terminal, never an input-control credential.
    #[serde(deserialize_with = "Option::deserialize")]
    pub control_holder: Option<String>,
    /// Last nonempty line of the current provider preview, not terminal scrollback.
    #[serde(deserialize_with = "Option::deserialize")]
    pub last_line: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SessionLiveness {
    Live,
    Dead,
    Unknown,
}

impl From<SessionRecord> for SessionCard {
    fn from(session: SessionRecord) -> Self {
        let liveness = match session.state {
            SessionState::Active | SessionState::Detached => SessionLiveness::Live,
            SessionState::Closed => SessionLiveness::Dead,
            SessionState::Unknown => SessionLiveness::Unknown,
        };
        Self {
            control_holder: session.terminal_ids.first().cloned(),
            last_line: session.preview.as_ref().and_then(|preview| {
                preview
                    .text
                    .lines()
                    .rev()
                    .find(|line| !line.trim().is_empty())
                    .map(str::to_owned)
            }),
            session,
            liveness,
        }
    }
}

pub fn board(
    directory: &Path,
    wave: Option<&str>,
    task: Option<&str>,
    all: bool,
) -> Result<PlanBoard> {
    let mut plan = super::waves::show_snapshot(directory, wave, task, all, false)?;
    if wave.is_some() {
        if let Evidence::Ok { items, .. } = &mut plan.tasks {
            items.retain(|row| {
                plan.waves
                    .iter()
                    .any(|wave| row.task.area_id.as_deref() == Some(wave.wave.id.as_str()))
            });
        }
    }
    Ok(plan.into())
}

/// Whether a Task lookup stays in the selected repository or falls back across
/// all recorded repositories.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TaskScope {
    Repository,
    RepositoryOrAny,
}

/// The store and the Task `issue` names from `repo`. A CLI read that misses
/// asks the plan first, as `lf task status <id>` does; a served read answers
/// from the store.
pub(crate) fn registered_task(
    repo: &Path,
    issue: &str,
    scope: TaskScope,
) -> Result<(loopflow_execution::store::SharedStore, Task)> {
    let store = loopflow_execution::store::read_existing_registry()?.map(Arc::new);
    if let Some(store) = &store {
        if let Some(root) =
            loopflow_execution::ops::task::repository_root_work(&store.sqlite, repo, issue)?
        {
            return Ok((Arc::clone(store), root));
        }
        let id = match loopflow_execution::store::children::resolve_task_id(
            &store.sqlite,
            issue,
            Some(&repo.to_string_lossy()),
        )? {
            Some(id) => Some(id),
            None if scope == TaskScope::RepositoryOrAny => {
                loopflow_execution::store::children::resolve_task_id(&store.sqlite, issue, None)?
            }
            None => None,
        };
        if let Some(task) = id.map(|id| store.sqlite.task(&id)).transpose()?.flatten() {
            return Ok((Arc::clone(store), task));
        }
    }
    if loopflow_execution::journal::request::active() {
        store.context("no Loopflow store exists on this Machine")?;
    } else {
        let main = loopflow_execution::git::worktrees::main_repo_root(repo)
            .unwrap_or_else(|_| repo.to_path_buf());
        let (writable, found) = loopflow_execution::runtime::block_on(async {
            let writable = loopflow_execution::ops::planning_sync::planning_store().await?;
            let found = loopflow_execution::ops::planning_sync::find_task(
                &writable,
                &main.to_string_lossy(),
                issue,
            )?;
            Ok::<_, anyhow::Error>((Arc::new(writable), found))
        })?;
        if let Some(task) = found {
            return Ok((writable, task));
        }
    }
    Err(loopflow_execution::engine::Error::new(
        loopflow_execution::engine::ErrorCode::NotFound,
        format!("Task {issue} is not registered"),
    )
    .with(serde_json::json!({ "issue": issue }))
    .into())
}

pub fn task_detail(directory: &Path, issue: &str) -> Result<TaskDetail> {
    let repo = loopflow_execution::repo::working_directory_in(directory)?;
    let (store, task) = registered_task(&repo, issue, TaskScope::RepositoryOrAny)?;
    let id = task.id.clone();
    let pane = loopflow_execution::runtime::block_on(async {
        let status = loopflow_execution::ops::task::registered_task_status(
            &store,
            task,
            crate::lf::navigation::command_merges,
        )
        .await?;
        super::waves::task_pane(&store, status).await
    })?;
    let row = pane.row.context("registered Task has no planning row")?;
    let current_session = store
        .sqlite
        .task_primary(&id)?
        .map(|session| loopflow_execution::ops::session::listed(&store, session.id.as_str()))
        .transpose()?
        .flatten();
    let checks = pane
        .execution
        .and_then(|execution| execution.pr)
        .and_then(|pr| pr.ci_observation)
        .map(|checks| -> Result<TaskChecks> {
            Ok(TaskChecks {
                head_sha: checks.head_sha,
                state: checks.state,
                failing_checks: checks.failing_checks,
                observed_at: checks
                    .observed_at
                    .format(&time::format_description::well_known::Rfc3339)?,
            })
        })
        .transpose()?;
    Ok(TaskDetail {
        state: row.lifecycle,
        section: row.section,
        task: row.task,
        pr: row.pr,
        checks,
        graph_processes: pane.graph_processes,
        comments: pane.comments,
        current_session,
    })
}

pub fn session_card(id: &str) -> Result<SessionCard> {
    let session = match loopflow_execution::store::read_existing_registry()?.map(Arc::new) {
        Some(store) => {
            let mut session = loopflow_execution::ops::session::listed(&store, id)?;
            if let Some(record) = session.as_mut().filter(|record| !record.raw) {
                loopflow_execution::runtime::block_on(
                    loopflow_execution::ops::session::associate_workspaces(
                        &store,
                        std::slice::from_mut(record),
                    ),
                )?;
            }
            session
        }
        None => None,
    };
    let session = session.ok_or_else(|| {
        loopflow_execution::engine::Error::new(
            loopflow_execution::engine::ErrorCode::NotFound,
            format!(
                "Session {id} is not recorded here. Try `lf --machine <machine> session show {id}` for another Machine or `lf session show {id} --history` for a provider ID."
            ),
        )
        .with(serde_json::json!({ "id": id }))
    })?;
    Ok(session.into())
}

pub fn print(read: super::read::Read) -> Result<()> {
    print_answer(&read.read()?)
}

/// One `--json` reading, narrowed by `--select`.
pub fn print_answer(answer: &impl Serialize) -> Result<()> {
    println!(
        "{}",
        loopflow_execution::read_stream::selected_answer(&serde_json::to_value(answer)?)?
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{PlanBoard, SessionCard, SessionLiveness, TaskDetail};
    use crate::lf::commands::waves::{Evidence, RoadmapSnapshot};
    use loopflow_execution::ops::session::{SessionRecord, SessionState};

    #[test]
    fn board_keeps_sections_and_waiting_without_runtime_payload() {
        let source = include_str!("../../../../../tests/fixtures/dto/roadmap_snapshot.json");
        let plan: RoadmapSnapshot = serde_json::from_str(source).unwrap();
        let board = serde_json::to_value(PlanBoard::from(plan)).unwrap();
        let expected: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../tests/fixtures/dto/plan_board.json"
        ))
        .unwrap();
        assert_eq!(board, expected);
        assert!(serde_json::to_vec(&board).unwrap().len() < source.len() / 4);
        let decoded: PlanBoard = serde_json::from_value(board.clone()).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), board);
    }

    #[test]
    fn board_keeps_unavailable_planning_distinct_from_empty() {
        let board = PlanBoard::from(RoadmapSnapshot {
            tasks: Evidence::Unavailable {
                reason: "offline".into(),
            },
            generated_at: "2026-11-09T20:00:00Z".into(),
            waves: vec![],
        });
        assert!(matches!(board.tasks, Evidence::Unavailable { reason } if reason == "offline"));
    }

    #[test]
    fn screen_dto_fixtures_round_trip_and_require_fields() {
        let detail: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../tests/fixtures/dto/task_screen_detail.json"
        ))
        .unwrap();
        let decoded: TaskDetail = serde_json::from_value(detail.clone()).unwrap();
        assert_eq!(decoded.state, loopflow_execution::durable::TaskState::Idle);
        assert_eq!(
            decoded.section,
            loopflow_execution::durable::TaskSection::Working
        );
        assert_eq!(
            decoded.checks.as_ref().unwrap().failing_checks[0].name,
            "rust-test"
        );
        assert_eq!(serde_json::to_value(decoded).unwrap(), detail);
        for field in detail.as_object().unwrap().keys() {
            let mut missing = detail.clone();
            missing.as_object_mut().unwrap().remove(field);
            assert!(
                serde_json::from_value::<TaskDetail>(missing).is_err(),
                "accepted missing {field}"
            );
        }

        let card: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../tests/fixtures/dto/session_card.json"
        ))
        .unwrap();
        let decoded: SessionCard = serde_json::from_value(card.clone()).unwrap();
        assert_eq!(decoded.liveness, SessionLiveness::Unknown);
        assert_eq!(serde_json::to_value(decoded).unwrap(), card);
        for field in card.as_object().unwrap().keys() {
            let mut missing = card.clone();
            missing.as_object_mut().unwrap().remove(field);
            assert!(
                serde_json::from_value::<SessionCard>(missing).is_err(),
                "accepted missing {field}"
            );
        }
    }

    #[test]
    fn card_reports_live_detached_dead_and_unknown_without_inventing_text() {
        let session: SessionRecord = serde_json::from_str(include_str!(
            "../../../../../tests/fixtures/dto/session_metadata.json"
        ))
        .unwrap();
        for (state, expected) in [
            (SessionState::Active, SessionLiveness::Live),
            (SessionState::Detached, SessionLiveness::Live),
            (SessionState::Closed, SessionLiveness::Dead),
            (SessionState::Unknown, SessionLiveness::Unknown),
        ] {
            let card = SessionCard::from(SessionRecord {
                state,
                ..session.clone()
            });
            assert_eq!(card.liveness, expected);
            assert_eq!(card.last_line, None);
            assert_eq!(card.control_holder, None);
        }
        let mut live = session;
        live.state = SessionState::Active;
        live.terminal_ids = vec!["rex:pane".into()];
        live.preview = Some(loopflow_execution::session::SessionPreview {
            provider_thread: "thread".into(),
            provider_turn: "turn".into(),
            observed_at: 42,
            source: "native".into(),
            text: "first\nlast\n\n".into(),
        });
        let card = SessionCard::from(live);
        assert_eq!(card.control_holder.as_deref(), Some("rex:pane"));
        assert_eq!(card.last_line.as_deref(), Some("last"));
    }
}
