use std::collections::{hash_map::Entry, BTreeSet, HashMap};
use std::path::PathBuf;

use super::plan_carriers::{CurrentPlan, IncomingPlan, PlanReading};
use super::{planning_write, SqliteStore};
use crate::work::ancestry::WorkAncestry;
use crate::work::edit::{MemoryText, TaskIssueLink, WorkEdit, WorkValue};
use crate::{StoreError, StoreResult};
use loopflow_model::durable::{MemoryId, MemoryOwner, TaskId};
use loopflow_model::id::WaveId;
use rusqlite::{params, Connection, OptionalExtension, Row, TransactionBehavior};
use serde::{Deserialize, Serialize};

#[derive(Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct MemoryEntry {
    pub id: MemoryId,
    pub owner: MemoryOwner,
    pub relation: MemoryRelation,
    #[serde(deserialize_with = "Option::deserialize")]
    pub title: Option<String>,
    pub body: String,
    pub source: String,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(deserialize_with = "Option::deserialize")]
    pub retired_at: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MemoryRelation {
    Local,
    Inherited,
}

#[derive(Debug, Default)]
struct MemoryFilter<'a> {
    local: bool,
    retired: bool,
    text: Option<&'a str>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct MemoryList {
    pub entries: Vec<MemoryEntry>,
    pub unresolved: usize,
    pub waiting_for: Vec<String>,
}

#[derive(Debug)]
pub struct MemoryReading<T> {
    pub notes: T,
    pub plan: PlanReading,
}

#[derive(Debug)]
pub struct MemoryListReading {
    pub owner: MemoryOwner,
    pub notes: MemoryList,
    pub promotion_destinations: HashMap<MemoryOwner, Option<MemoryOwner>>,
    pub plan: PlanReading,
}

#[derive(Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct MemorySaved {
    pub id: MemoryId,
    pub owner: MemoryOwner,
}

#[derive(Debug)]
pub struct WorkContext {
    pub notes: MemoryList,
    pub owner: MemoryOwner,
    /// Current Wave addresses, from the selected Work out to its ancestors.
    pub waves: Vec<(WaveId, String)>,
    pub work_missing: bool,
    pub incoming: IncomingPlan,
}

fn session_work(conn: &Connection, id: &str) -> StoreResult<Option<(PathBuf, MemoryOwner)>> {
    let id = loopflow_model::id::canonical_session(id);
    Ok(conn
        .prepare_cached("SELECT cwd,task_id,wave_id FROM agent_sessions WHERE id=?1")?
        .query_row([id.as_str()], |row| {
            let cwd = PathBuf::from(row.get::<_, String>(0)?);
            let task = row.get::<_, Option<String>>(1)?.map(TaskId::from_raw);
            Ok((cwd, MemoryOwner::for_work(task, row.get(2)?)))
        })
        .optional()?)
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

fn entry_from_row(
    row: &Row<'_>,
    owner: MemoryOwner,
    relation: MemoryRelation,
) -> rusqlite::Result<MemoryEntry> {
    Ok(MemoryEntry {
        id: MemoryId::from_raw(row.get::<_, String>(0)?),
        owner,
        relation,
        title: row.get(1)?,
        body: row.get(2)?,
        source: row.get(3)?,
        created_at: row.get(4)?,
        updated_at: row.get(5)?,
        retired_at: row.get(6)?,
    })
}

fn stored_entry(row: &Row<'_>) -> StoreResult<MemoryEntry> {
    let owner = decode_owner(row.get(7)?, row.get(8)?)?;
    Ok(entry_from_row(row, owner, MemoryRelation::Local)?)
}

fn find_entry(conn: &Connection, repo: &str, prefix: &str) -> StoreResult<Option<MemoryEntry>> {
    if prefix.is_empty() {
        return Err(StoreError::InvalidData("Supply a memory ID".into()));
    }
    // Memory IDs are ASCII. The range bounds a literal prefix, including its underscore.
    let upper = format!("{prefix}\u{10ffff}");
    let mut query = conn.prepare_cached(
        "SELECT id,title,body,source,created_at,updated_at,retired_at,owner_kind,owner_id
         FROM work_memories WHERE repo=?1 AND id>=?2 AND id<?3 ORDER BY id LIMIT 2",
    )?;
    let mut rows = query.query(params![repo, prefix, upper])?;
    let entry = rows.next()?.map(stored_entry).transpose()?;
    if rows.next()?.is_some() {
        return Err(StoreError::InvalidData(format!(
            "Memory ID {prefix} is ambiguous"
        )));
    }
    Ok(entry)
}

fn sort_entries(entries: &mut [MemoryEntry]) {
    entries.sort_by(|left, right| {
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
}

impl SqliteStore {
    pub fn add_memory(
        &self,
        repo: &str,
        owner: &MemoryOwner,
        text: MemoryText,
        source: &str,
    ) -> StoreResult<MemorySaved> {
        require_body(&text)?;
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let owner = WorkAncestry::new(&tx, repo)
            .resolve(owner)?
            .ok_or_else(|| StoreError::InvalidData("memory owner is unresolved".into()))?;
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
        Ok(MemorySaved { id, owner })
    }

    pub fn list_memory(
        &self,
        repo: &str,
        selected: &MemoryOwner,
        local: bool,
        retired: bool,
        plan: &CurrentPlan<'_>,
    ) -> StoreResult<MemoryListReading> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        let ancestry = WorkAncestry::new(&snapshot, repo);
        let owner = resolve_selected(&ancestry, selected)?;
        let notes = read_memory(
            &snapshot,
            repo,
            &ancestry,
            ancestry.ancestors(&owner)?,
            MemoryFilter {
                local,
                retired,
                text: None,
            },
        )?;
        let mut promotion_destinations = HashMap::new();
        for entry in notes
            .entries
            .iter()
            .filter(|entry| entry.retired_at.is_none())
        {
            if let Entry::Vacant(destination) = promotion_destinations.entry(entry.owner.clone()) {
                destination.insert(ancestry.parent(&entry.owner)?);
            }
        }
        let plan = plan.read(&snapshot, repo)?;
        Ok(MemoryListReading {
            owner,
            notes,
            promotion_destinations,
            plan,
        })
    }

    /// The recorded Session's current Work and working directory.
    pub fn session_work(&self, id: &str) -> StoreResult<Option<(PathBuf, MemoryOwner)>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        session_work(&conn, id)
    }

    /// One local reading for a launch or a managed Session's current Work.
    pub fn work_context(
        &self,
        repo: &str,
        selected: &MemoryOwner,
        session: Option<&str>,
        plan: &CurrentPlan<'_>,
    ) -> StoreResult<WorkContext> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        let owner = session
            .map(|id| session_work(&snapshot, id))
            .transpose()?
            .flatten()
            .map(|(_, owner)| owner);
        let selected = owner.as_ref().unwrap_or(selected);
        let ancestry = WorkAncestry::new(&snapshot, repo);
        let work_missing = ancestry.resolve(selected)?.is_none();
        let chain = ancestry.ancestors(selected)?;
        let mut waves = Vec::new();
        for owner in &chain {
            if let MemoryOwner::Wave(id) = owner {
                if let Some(address) = ancestry.wave_address(id)? {
                    waves.push((id.clone(), address));
                }
            }
        }
        let notes = read_memory(&snapshot, repo, &ancestry, chain, MemoryFilter::default())?;
        let incoming = plan.read(&snapshot, repo)?.incoming;
        Ok(WorkContext {
            notes,
            owner: selected.clone(),
            waves,
            work_missing,
            incoming,
        })
    }

    pub fn show_memory(
        &self,
        repo: &str,
        prefix: &str,
        plan: &CurrentPlan<'_>,
    ) -> StoreResult<MemoryReading<Option<MemoryEntry>>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        let notes = match find_entry(&snapshot, repo, prefix)? {
            Some(mut entry) => {
                if let Some(owner) = WorkAncestry::new(&snapshot, repo).resolve(&entry.owner)? {
                    entry.owner = owner;
                }
                Some(entry)
            }
            None => None,
        };
        let plan = plan.read(&snapshot, repo)?;
        Ok(MemoryReading { notes, plan })
    }

    pub fn search_memory(
        &self,
        repo: &str,
        selected: Option<&MemoryOwner>,
        text: &str,
        retired: bool,
        plan: &CurrentPlan<'_>,
    ) -> StoreResult<MemoryReading<MemoryList>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        let notes = if let Some(selected) = selected {
            read_selected_memory(
                &snapshot,
                repo,
                selected,
                MemoryFilter {
                    local: false,
                    retired,
                    text: Some(text),
                },
            )?
        } else {
            search_repository(&snapshot, repo, text, retired)?
        };
        let plan = plan.read(&snapshot, repo)?;
        Ok(MemoryReading { notes, plan })
    }

    pub fn edit_memory(
        &self,
        repo: &str,
        prefix: &str,
        text: MemoryText,
    ) -> StoreResult<MemorySaved> {
        require_body(&text)?;
        self.change_memory(repo, prefix, |entry, _, _| {
            require_active(entry)?;
            Ok(Some(WorkValue::MemoryText(MemoryText {
                title: text
                    .title
                    .or_else(|| entry.title.clone())
                    .filter(|title| !title.is_empty()),
                body: text.body,
            })))
        })
    }

    pub fn retire_memory(&self, repo: &str, prefix: &str) -> StoreResult<MemorySaved> {
        self.change_memory(repo, prefix, |entry, _, _| {
            Ok(entry
                .retired_at
                .is_none()
                .then(|| WorkValue::MemoryRetiredAt(Some(crate::rows::now_unix()))))
        })
    }

    pub fn promote_memory(
        &self,
        repo: &str,
        prefix: &str,
        destination: &MemoryOwner,
    ) -> StoreResult<MemorySaved> {
        self.change_memory(repo, prefix, |entry, owner, ancestry| {
            require_active(entry)?;
            let owner = owner.ok_or_else(|| {
                StoreError::InvalidData(WorkAncestry::unresolved_reason(&entry.owner))
            })?;
            let destination = resolve_selected(ancestry, destination)?;
            if destination == *owner {
                return Ok(None);
            }
            if ancestry.ancestors(owner)?.contains(&destination) {
                return Ok(Some(WorkValue::MemoryOwner(destination)));
            }
            if ancestry.ancestors(&destination)?.contains(owner) {
                return Ok(None);
            }
            Err(StoreError::InvalidData(
                "Promotion must move memory to an ancestor".into(),
            ))
        })
    }

    fn change_memory(
        &self,
        repo: &str,
        prefix: &str,
        change: impl FnOnce(
            &MemoryEntry,
            Option<&MemoryOwner>,
            &WorkAncestry<'_>,
        ) -> StoreResult<Option<WorkValue>>,
    ) -> StoreResult<MemorySaved> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let entry = find_entry(&tx, repo, prefix)?.ok_or_else(|| {
            StoreError::InvalidData(format!("No memory entry {prefix} in this repository"))
        })?;
        let ancestry = WorkAncestry::new(&tx, repo);
        let mut owner = ancestry.resolve(&entry.owner)?;
        if let Some(value) = change(&entry, owner.as_ref(), &ancestry)? {
            if let WorkValue::MemoryOwner(destination) = &value {
                owner = Some(destination.clone());
            };
            planning_write::local(&tx, &WorkEdit::for_target(entry.id.as_str(), &[value]))?;
        }
        tx.commit()?;
        Ok(MemorySaved {
            id: entry.id,
            owner: owner.unwrap_or(entry.owner),
        })
    }
}

fn read_selected_memory(
    conn: &Connection,
    repo: &str,
    selected: &MemoryOwner,
    filter: MemoryFilter<'_>,
) -> StoreResult<MemoryList> {
    let ancestry = WorkAncestry::new(conn, repo);
    let owner = resolve_selected(&ancestry, selected)?;
    let chain = ancestry.ancestors(&owner)?;
    read_memory(conn, repo, &ancestry, chain, filter)
}

fn resolve_selected(ancestry: &WorkAncestry<'_>, owner: &MemoryOwner) -> StoreResult<MemoryOwner> {
    ancestry.resolve(owner)?.ok_or_else(|| {
        StoreError::InvalidData("memory owner is unresolved in this repository".into())
    })
}

fn read_memory(
    conn: &Connection,
    repo: &str,
    ancestry: &WorkAncestry<'_>,
    chain: Vec<MemoryOwner>,
    filter: MemoryFilter<'_>,
) -> StoreResult<MemoryList> {
    let mut reading = MemoryList::empty();
    let mut query = conn.prepare_cached(
        "SELECT id,title,body,source,created_at,updated_at,retired_at FROM work_memories
             WHERE repo=?1 AND owner_kind=?2 AND owner_id IS ?3 AND (?4 OR retired_at IS NULL)
             AND (?5 IS NULL OR instr(lower(title),lower(?5))>0 OR instr(lower(body),lower(?5))>0)",
    )?;
    for (depth, owner) in chain.into_iter().enumerate() {
        let relation = if depth == 0 {
            MemoryRelation::Local
        } else if filter.local {
            break;
        } else {
            MemoryRelation::Inherited
        };
        for stored in ancestry.source_owners(&owner)? {
            let (kind, id) = owner_columns(&stored);
            let rows = query.query_map(
                params![repo, kind, id, filter.retired, filter.text],
                |row| entry_from_row(row, owner.clone(), relation),
            )?;
            for entry in rows {
                reading.entries.push(entry?);
            }
        }
    }
    // Local owners are resolved by their indexed identity. Check links and
    // retirement chains only for the rest, without loading their note bodies.
    let mut query = conn.prepare_cached(
        "SELECT m.owner_kind,m.owner_id,COUNT(*) FROM work_memories m WHERE m.repo=?1
             AND (?2 OR m.retired_at IS NULL) AND (
                (m.owner_kind='task' AND NOT EXISTS (
                    SELECT 1 FROM tasks t CROSS JOIN repository_plans r ON r.id=t.repository_id
                    WHERE t.id=m.owner_id AND r.repo=m.repo))
                OR (m.owner_kind='wave' AND NOT EXISTS (
                    SELECT 1 FROM waves w
                    WHERE w.id=m.owner_id AND w.repo=m.repo AND w.retired_at IS NULL))
             ) GROUP BY m.owner_kind,m.owner_id",
    )?;
    let mut owners = query.query(params![repo, filter.retired])?;
    while let Some(row) = owners.next()? {
        let owner = decode_owner(row.get(0)?, row.get(1)?)?;
        if ancestry.resolve(&owner)?.is_none() {
            reading.unresolved += row.get::<_, i64>(2)? as usize;
            reading
                .waiting_for
                .push(WorkAncestry::unresolved_reason(&owner));
        }
    }
    sort_entries(&mut reading.entries);
    Ok(reading)
}

fn require_body(text: &MemoryText) -> StoreResult<()> {
    if text.body.trim().is_empty() {
        return Err(StoreError::InvalidData("Memory body is empty".into()));
    }
    Ok(())
}

fn require_active(entry: &MemoryEntry) -> StoreResult<()> {
    if entry.retired_at.is_some() {
        return Err(StoreError::InvalidData(format!(
            "Memory {} is retired",
            entry.id
        )));
    }
    Ok(())
}

fn search_repository(
    conn: &Connection,
    repo: &str,
    text: &str,
    retired: bool,
) -> StoreResult<MemoryList> {
    let ancestry = WorkAncestry::new(conn, repo);
    let mut query = conn.prepare_cached(
        "SELECT id,title,body,source,created_at,updated_at,retired_at,owner_kind,owner_id
         FROM work_memories WHERE repo=?1 AND (?2 OR retired_at IS NULL)
         AND (instr(lower(title),lower(?3))>0 OR instr(lower(body),lower(?3))>0)",
    )?;
    let mut rows = query.query(params![repo, retired, text])?;
    let mut reading = MemoryList::empty();
    let mut owners = HashMap::new();
    let mut waiting = BTreeSet::new();
    while let Some(row) = rows.next()? {
        let mut entry = stored_entry(row)?;
        let resolved = match owners.entry(entry.owner.clone()) {
            Entry::Occupied(held) => held.into_mut(),
            Entry::Vacant(held) => held.insert(ancestry.resolve(&entry.owner)?),
        };
        if let Some(owner) = resolved {
            entry.owner = owner.clone();
        } else {
            reading.unresolved += 1;
            waiting.insert(WorkAncestry::unresolved_reason(&entry.owner));
        }
        reading.entries.push(entry);
    }
    reading.waiting_for.extend(waiting);
    sort_entries(&mut reading.entries);
    Ok(reading)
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
    fn promotion_retries_report_the_current_owner_without_writing_an_edit() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("loopflow.db")).unwrap();
        let repo = "/repository";
        let parent = TaskId::new();
        create_task(&store, repo, &parent);
        let child = store
            .create_task(&NewTask {
                id: TaskId::new(),
                repository_id: crate::test_fixture::repository(&store, repo),
                project_id: None,
                parent_task_id: Some(parent.clone()),
                due_date: None,
                title: "Child".into(),
                description: String::new(),
            })
            .unwrap();
        let child = MemoryOwner::Task(child.id);
        let parent = MemoryOwner::Task(parent);
        let repository = MemoryOwner::Repository;
        let saved = store
            .add_memory(
                repo,
                &child,
                MemoryText {
                    title: None,
                    body: "Keep this".into(),
                },
                "test",
            )
            .unwrap();
        assert_eq!(saved.owner, child);
        let id = saved.id.as_str();
        let promote = |owner| store.promote_memory(repo, id, owner);
        let plan_revision = || store.revisions().unwrap().planning;

        let first = promote(&parent).unwrap();
        assert_eq!(first.owner, parent);
        let revision = plan_revision();
        assert_eq!(promote(&parent).unwrap(), first);
        assert_eq!(plan_revision(), revision);

        let later = promote(&repository).unwrap();
        assert_eq!(later.owner, repository);
        let revision = plan_revision();
        assert_eq!(promote(&parent).unwrap(), later);
        assert_eq!(plan_revision(), revision);

        assert_eq!(store.retire_memory(repo, id).unwrap(), later);
        let revision = plan_revision();
        assert!(promote(&parent)
            .unwrap_err()
            .to_string()
            .contains("is retired"));
        assert!(promote(&repository)
            .unwrap_err()
            .to_string()
            .contains("is retired"));
        assert_eq!(plan_revision(), revision);
    }

    #[test]
    fn managed_context_follows_a_session_bound_after_launch() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("loopflow.db")).unwrap();
        let repo = "/repository";
        let task = TaskId::new();
        create_task(&store, repo, &task);
        let note = store
            .add_memory(
                repo,
                &MemoryOwner::Task(task.clone()),
                MemoryText {
                    title: None,
                    body: "Task instructions".into(),
                },
                "test",
            )
            .unwrap()
            .id;
        let session = "session_00000000000000000000000000000001";
        store.test_session(session, &crate::session_record::new_artifact_key());
        let captured = store.session(session).unwrap().unwrap();
        let launch_owner = MemoryOwner::Repository;
        let read = |session| {
            store
                .work_context(repo, &launch_owner, session, &Default::default())
                .unwrap()
                .notes
        };
        assert!(read(Some(session)).entries.is_empty());

        store
            .bind_session_prepared(
                session,
                captured.captured,
                &task,
                &captured.cwd,
                &crate::sqlite::SessionCaller {
                    agent: None,
                    capture_key: None,
                },
            )
            .unwrap();
        assert_eq!(read(Some(session)).entries[0].id, note);
        assert!(read(None).entries.is_empty());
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
                .unwrap()
                .id;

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
                    .list_memory("/follower", &selected, false, false, &Default::default())
                    .unwrap()
                    .notes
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
