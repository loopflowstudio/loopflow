use super::{planning_write, SqliteStore};
use crate::work::ancestry::WorkAncestry;
use crate::work::edit::{MemoryText, TaskIssueLink, WorkEdit, WorkValue};
use crate::{StoreError, StoreResult};
use loopflow_model::durable::{MemoryId, MemoryOwner, TaskId};
use loopflow_model::id::WaveId;
use rusqlite::{params, Connection, TransactionBehavior};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct MemoryEntry {
    pub id: MemoryId,
    pub owner: MemoryOwner,
    pub relation: MemoryRelation,
    pub title: Option<String>,
    pub body: String,
    pub source: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub retired_at: Option<i64>,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryRelation {
    Local,
    Inherited,
}

#[derive(Debug, Serialize)]
pub struct MemoryList {
    pub entries: Vec<MemoryEntry>,
    pub unresolved: usize,
    pub waiting_for: Vec<String>,
}

impl MemoryList {
    pub fn empty() -> Self {
        Self {
            entries: Vec::new(),
            unresolved: 0,
            waiting_for: Vec::new(),
        }
    }
}

pub(super) fn owner_columns(owner: &MemoryOwner) -> (&'static str, Option<&str>) {
    match owner {
        MemoryOwner::Repository => ("repository", None),
        MemoryOwner::Wave(id) => ("wave", Some(id.as_str())),
        MemoryOwner::Task(id) => ("task", Some(id.as_str())),
    }
}

pub(super) fn decode_owner(kind: String, id: Option<String>) -> StoreResult<MemoryOwner> {
    match (kind.as_str(), id) {
        ("repository", None) => Ok(MemoryOwner::Repository),
        ("wave", Some(id)) => WaveId::parse(&id)
            .map(MemoryOwner::Wave)
            .map_err(|error| StoreError::InvalidData(error.to_string())),
        ("task", Some(id)) => Ok(MemoryOwner::Task(TaskId::from_raw(id))),
        _ => Err(StoreError::InvalidData("invalid memory owner".into())),
    }
}

pub(super) fn link_task_issue(
    conn: &Connection,
    repo: &str,
    task: &str,
    tracker: &str,
    issue_id: &str,
) -> StoreResult<()> {
    planning_write::create(
        conn,
        repo,
        &WorkEdit::for_target(
            task,
            &[WorkValue::TaskIssueLink(TaskIssueLink {
                tracker: tracker.into(),
                issue_id: issue_id.into(),
            })],
        ),
        planning_write::WriteOrigin::Tracker,
    )
}

impl SqliteStore {
    pub fn add_memory(
        &self,
        repo: &str,
        owner: &MemoryOwner,
        text: MemoryText,
        source: &str,
    ) -> StoreResult<MemoryId> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if WorkAncestry::new(&tx, repo).resolve(owner)?.is_none() {
            return Err(StoreError::InvalidData("memory owner is unresolved".into()));
        }
        let id = MemoryId::new();
        planning_write::create(
            &tx,
            repo,
            &WorkEdit::for_target(
                id.as_str(),
                &[
                    WorkValue::MemoryOwner(owner.clone()),
                    WorkValue::MemoryText(text),
                    WorkValue::MemorySource(source.into()),
                    WorkValue::MemoryCreatedAt(crate::rows::now_unix()),
                ],
            ),
            planning_write::WriteOrigin::Local,
        )?;
        tx.commit()?;
        Ok(id)
    }

    pub fn list_memory(
        &self,
        repo: &str,
        selected: &MemoryOwner,
        local: bool,
        retired: bool,
    ) -> StoreResult<MemoryList> {
        self.read_memory(repo, selected, local, retired, true)
    }

    pub fn context_memory(&self, repo: &str, selected: &MemoryOwner) -> StoreResult<MemoryList> {
        self.read_memory(repo, selected, false, false, false)
    }

    fn read_memory(
        &self,
        repo: &str,
        selected: &MemoryOwner,
        local: bool,
        retired: bool,
        count_unresolved: bool,
    ) -> StoreResult<MemoryList> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        let ancestry = WorkAncestry::new(&snapshot, repo);
        if ancestry.resolve(selected)?.is_none() {
            return Err(StoreError::InvalidData(
                "memory owner is unresolved in this repository".into(),
            ));
        }
        let chain = ancestry.ancestors(selected)?;
        let mut reading = MemoryList::empty();
        let mut query = snapshot.prepare_cached(
            "SELECT id,title,body,source,created_at,updated_at,retired_at FROM work_memories
             WHERE repo=?1 AND owner_kind=?2 AND owner_id IS ?3 AND (?4 OR retired_at IS NULL)",
        )?;
        for (depth, owner) in chain.into_iter().enumerate() {
            let relation = if depth == 0 {
                MemoryRelation::Local
            } else if local {
                break;
            } else {
                MemoryRelation::Inherited
            };
            for stored in ancestry.source_owners(&owner)? {
                let (kind, id) = owner_columns(&stored);
                let rows = query.query_map(params![repo, kind, id, retired], |row| {
                    Ok(MemoryEntry {
                        id: MemoryId::from_raw(row.get::<_, String>(0)?),
                        owner: owner.clone(),
                        relation,
                        title: row.get(1)?,
                        body: row.get(2)?,
                        source: row.get(3)?,
                        created_at: row.get(4)?,
                        updated_at: row.get(5)?,
                        retired_at: row.get(6)?,
                    })
                })?;
                for entry in rows {
                    reading.entries.push(entry?);
                }
            }
        }
        if count_unresolved {
            let mut query = snapshot.prepare_cached(
                "SELECT owner_kind,owner_id,COUNT(*) FROM work_memories WHERE repo=?1
                 AND (?2 OR retired_at IS NULL) GROUP BY owner_kind,owner_id",
            )?;
            let mut owners = query.query(params![repo, retired])?;
            while let Some(row) = owners.next()? {
                let owner = decode_owner(row.get(0)?, row.get(1)?)?;
                if ancestry.resolve(&owner)?.is_none() {
                    reading.unresolved += row.get::<_, i64>(2)? as usize;
                    reading
                        .waiting_for
                        .push(WorkAncestry::unresolved_reason(&owner));
                }
            }
        }
        reading.entries.sort_by(|left, right| {
            let order = |entry: &MemoryEntry| {
                (
                    matches!(entry.relation, MemoryRelation::Inherited),
                    std::cmp::Reverse(entry.updated_at),
                )
            };
            order(left)
                .cmp(&order(right))
                .then_with(|| left.id.as_str().cmp(right.id.as_str()))
        });
        Ok(reading)
    }
}

#[cfg(test)]
mod tests {
    use super::SqliteStore;
    use crate::planning::TrackerItem;
    use crate::planning_sync::TrackerKind;
    use crate::sqlite::plan_carriers::CarrierScope;
    use crate::sqlite::tracker_actions::{ActionKind, ActionOwner, Resolution};
    use crate::work::edit::MemoryText;
    use crate::work::task::NewTask;
    use loopflow_model::durable::{MemoryOwner, TaskId};

    fn create_task(store: &SqliteStore, repo: &str, id: &TaskId) {
        store
            .create_task(&NewTask {
                id: id.clone(),
                repository_id: crate::test_fixture::repository(store, repo),
                project_id: None,
                parent_task_id: None,
                due_date: None,
                title: "Tracker linkage".into(),
                description: String::new(),
            })
            .unwrap();
    }

    #[test]
    fn notes_written_before_tracker_linkage_find_the_followers_task() {
        for tracker in [TrackerKind::Linear, TrackerKind::Asana] {
            let dir = tempfile::tempdir().unwrap();
            let primary = crate::test_fixture::open(&dir.path().join("primary.db")).unwrap();
            let follower = crate::test_fixture::open(&dir.path().join("follower.db")).unwrap();
            let issue = match tracker {
                TrackerKind::Linear => "3ae7fa1d-0e69-40e1-ba06-6a43f4a683fb",
                TrackerKind::Asana => "1207348654321456",
            };
            let original = if tracker == TrackerKind::Linear {
                TaskId::from_issue(issue)
            } else {
                TaskId::new()
            };
            let imported = TaskId::new();
            create_task(&primary, "/primary", &original);
            create_task(&follower, "/follower", &imported);
            let owner = MemoryOwner::Task(original.clone());
            let id = primary
                .add_memory(
                    "/primary",
                    &owner,
                    MemoryText {
                        title: None,
                        body: "This remains attached to the original Task.".into(),
                    },
                    "session:fixture",
                )
                .unwrap();

            let transfer = |since| {
                let page = primary
                    .scoped_plan_records_since(
                        "/primary",
                        since,
                        usize::MAX,
                        CarrierScope::LoopflowOnly,
                    )
                    .unwrap();
                let skipped = follower
                    .apply_scoped_plan_records(
                        "/follower",
                        &page.records,
                        None,
                        &Default::default(),
                        CarrierScope::LoopflowOnly,
                    )
                    .unwrap();
                assert!(skipped.is_empty(), "{skipped:?}");
                page.seq
            };
            let since = transfer(0);
            let selected = MemoryOwner::Task(imported.clone());
            let read = || {
                follower
                    .list_memory("/follower", &selected, false, false)
                    .unwrap()
            };
            assert_eq!(read().unresolved, 1);
            assert!(read().entries.is_empty());

            primary
                .enqueue_tracker_creations("/primary", tracker)
                .unwrap();
            let action = primary
                .tracker_actions_for(&ActionOwner::Task(original))
                .unwrap()
                .into_iter()
                .find(|action| action.kind == ActionKind::Create)
                .unwrap();
            primary
                .resolve_tracker_action(
                    &action.id,
                    &Resolution::Confirmed {
                        revision: None,
                        remote_id: Some(issue.into()),
                    },
                )
                .unwrap();
            transfer(since);
            assert_eq!(read().unresolved, 1);

            // The follower already has a local identity for this issue.
            follower
                .conn
                .lock()
                .unwrap()
                .execute(
                    "UPDATE tasks SET external_issue_id=?2 WHERE id=?1",
                    rusqlite::params![imported.as_str(), issue],
                )
                .unwrap();
            crate::sqlite::linear_events::accept_linear_issue_in(
                &follower,
                "/follower",
                &TrackerItem {
                    id: issue.into(),
                    identifier: "FIXTURE-1".into(),
                    revision: None,
                    branch_name: None,
                    url: None,
                    name: "Observed issue".into(),
                    description: String::new(),
                    rank: 0,
                    completed: false,
                    completed_at: None,
                    due_date: None,
                    state: None,
                    project_id: None,
                    team_id: None,
                    assignee: None,
                    parent_id: None,
                    parent_observed: false,
                },
                None,
                1,
                tracker,
            )
            .unwrap();
            let reading = read();
            assert_eq!(reading.unresolved, 0);
            assert_eq!(reading.entries[0].id, id);
            assert_eq!(reading.entries[0].owner, selected);
            assert_eq!(reading.entries[0].source, "session:fixture");
        }
    }
}
