use std::collections::HashMap;

use super::{plan_carriers, planning_write, SqliteStore};
use crate::work::ancestry::WorkAncestry;
use crate::work::edit::WorkEdit;
use crate::{StoreError, StoreResult};
use loopflow_model::durable::{MemoryId, RepositoryId};
use loopflow_model::id::WorkId;
use loopflow_model::plan::WorkValue;
use rusqlite::{params, Connection, OptionalExtension, Row, TransactionBehavior};
use serde::{Deserialize, Serialize};

/// A checkout can retain Work from a previous repository at the same path.
#[derive(Debug, Clone, Copy)]
pub struct MemoryRepository<'a> {
    pub path: &'a str,
    pub id: &'a RepositoryId,
}

impl MemoryRepository<'_> {
    fn check_selected(self, conn: &Connection) -> StoreResult<()> {
        if super::repositories::repository_id_in(conn, self.path)?.as_ref() != Some(self.id) {
            return Err(StoreError::InvalidAuthority(
                "Repository selection changed".into(),
            ));
        }
        Ok(())
    }

    fn check_owner(self, conn: &Connection, repo: &str, owner: Option<&WorkId>) -> StoreResult<()> {
        // NULL denotes the root of the selection checked in this transaction.
        let owner = owner.map_or(self.id.as_str(), WorkId::as_str);
        if repo != self.path
            || crate::work::ancestry::select_exact(conn, Some(self.id.as_str()), owner)?.is_none()
        {
            return Err(StoreError::InvalidAuthority(
                "Memory owner is outside this repository".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug)]
pub enum MemoryLookup<'a> {
    Id(MemoryId),
    Prefix(MemoryRepository<'a>, &'a str),
}

impl From<&MemoryId> for MemoryLookup<'_> {
    fn from(id: &MemoryId) -> Self {
        Self::Id(id.clone())
    }
}

enum Update<'a> {
    Edit(String),
    Retire,
    Promote(Option<&'a WorkId>),
}

/// One note. Its text is its body; the first line reads as its heading.
#[derive(Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct MemoryEntry {
    pub id: MemoryId,
    pub owner: WorkId,
    /// The owner’s Work address.
    pub owner_name: String,
    pub body: String,
    pub source: String,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(deserialize_with = "Option::deserialize")]
    pub retired_at: Option<i64>,
}

#[derive(Debug, Default)]
pub(super) struct MemoryFilter<'a> {
    local: bool,
    retired: bool,
    text: Option<&'a str>,
}

/// Each owner's display name, read once per owner in a reading.
struct OwnerNames<'a> {
    conn: &'a Connection,
    names: HashMap<WorkId, String>,
}

impl<'a> OwnerNames<'a> {
    fn new(conn: &'a Connection) -> Self {
        Self {
            conn,
            names: HashMap::new(),
        }
    }

    fn name(&mut self, owner: &WorkId) -> StoreResult<String> {
        if let Some(name) = self.names.get(owner) {
            return Ok(name.clone());
        }
        let name = super::work_tree::label(self.conn, owner)?;
        self.names.insert(owner.clone(), name.clone());
        Ok(name)
    }
}

const ENTRY_COLUMNS: &str =
    "SELECT id,body,source,created_at,updated_at,retired_at,owner_id FROM work_memories";
const MEMORY_PREFIX: &str =
    "SELECT id FROM work_memories WHERE repo=?1 AND id>=?2 AND id<?3 ORDER BY id LIMIT 2";
const MEMORY_STATE: &str = "SELECT repo,owner_id,retired_at FROM work_memories WHERE id=?1";

// Each scope sees its own notes and those handed up by retired descendants.
const SCOPED_ENTRIES: &str = "WITH RECURSIVE scopes(position,id) AS (
        SELECT key,value FROM json_each(?2)
    ), sources(position,id) AS (
        SELECT position,id FROM scopes
        UNION
        SELECT s.position,t.id FROM sources s CROSS JOIN tasks t ON t.parent_task_id=s.id
        WHERE t.short_name IS NOT NULL AND t.abandoned_at IS NOT NULL
    )
    SELECT m.id,m.body,m.source,m.created_at,m.updated_at,m.retired_at,s.position
    FROM sources s CROSS JOIN work_memories m
    WHERE m.repo=?1 AND m.owner_id IS CASE
        WHEN s.id=(SELECT id FROM tasks WHERE id=?3 AND id=repository_id) THEN NULL ELSE s.id END
        AND (?4 OR m.retired_at IS NULL) AND (?5 IS NULL OR instr(lower(m.body),lower(?5))>0)
    ORDER BY s.position,m.updated_at DESC,m.id";

fn entry_from_row(
    row: &Row<'_>,
    owner: WorkId,
    owner_name: String,
) -> rusqlite::Result<MemoryEntry> {
    Ok(MemoryEntry {
        id: MemoryId::from_raw(row.get::<_, String>(0)?),
        owner,
        owner_name,
        body: row.get(1)?,
        source: row.get(2)?,
        created_at: row.get(3)?,
        updated_at: row.get(4)?,
        retired_at: row.get(5)?,
    })
}

/// Read scopes in the caller's order, attributing handed-up notes to their
/// receiving scope. The repository's notes use a NULL owner in storage.
pub(super) fn scoped_entries(
    conn: &Connection,
    repo: &str,
    scopes: &[WorkId],
    root: Option<&WorkId>,
    filter: MemoryFilter<'_>,
) -> StoreResult<Vec<MemoryEntry>> {
    if scopes.is_empty() {
        return Ok(Vec::new());
    }
    let mut query = conn.prepare_cached(SCOPED_ENTRIES)?;
    let mut rows = query.query(params![
        repo,
        serde_json::to_string(scopes)?,
        root,
        filter.retired,
        filter.text,
    ])?;
    let mut names = OwnerNames::new(conn);
    let mut entries = Vec::new();
    while let Some(row) = rows.next()? {
        let position = row.get::<_, u32>(6)? as usize;
        let owner = &scopes[position];
        entries.push(entry_from_row(row, owner.clone(), names.name(owner)?)?);
    }
    Ok(entries)
}

fn find_id(conn: &Connection, repo: &str, prefix: &str) -> StoreResult<Option<MemoryId>> {
    if prefix.is_empty() {
        return Err(StoreError::InvalidData("Supply a memory ID".into()));
    }
    // Memory IDs are ASCII. The range bounds a literal prefix, including its underscore.
    let upper = format!("{prefix}\u{10ffff}");
    let mut query = conn.prepare_cached(MEMORY_PREFIX)?;
    let mut rows = query.query(params![repo, prefix, upper])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let id: String = row.get(0)?;
    if rows.next()?.is_some() {
        return Err(StoreError::InvalidData(format!(
            "Memory ID {prefix} is ambiguous"
        )));
    }
    Ok(Some(MemoryId::from_raw(id)))
}

fn require_id(conn: &Connection, repo: &str, prefix: &str) -> StoreResult<MemoryId> {
    find_id(conn, repo, prefix)?.ok_or_else(|| {
        StoreError::InvalidData(format!("No memory entry {prefix} in this repository"))
    })
}

/// Most recently updated notes first within a scope.
fn sort_entries(entries: &mut [MemoryEntry]) {
    entries.sort_by(|left, right| {
        right
            .updated_at
            .cmp(&left.updated_at)
            .then_with(|| left.id.as_str().cmp(right.id.as_str()))
    });
}

/// Released rows store NULL for repository notes; the wire names that root.
pub(super) fn saved_owner(
    conn: &Connection,
    repo: &str,
    owner: Option<WorkId>,
) -> StoreResult<WorkId> {
    match owner {
        Some(owner) => Ok(owner),
        None => super::work_tree::selected(conn, repo, None)?.ok_or(StoreError::NotFound),
    }
}

impl SqliteStore {
    pub fn add_memory(&self, owner: &WorkId, text: &str, source: &str) -> StoreResult<MemoryId> {
        self.add_memory_in(None, owner, text, source)
    }

    pub fn add_memory_in(
        &self,
        repository: Option<MemoryRepository<'_>>,
        owner: &WorkId,
        text: &str,
        source: &str,
    ) -> StoreResult<MemoryId> {
        let text = require_body(text)?;
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(repository) = repository {
            repository.check_selected(&tx)?;
        }
        let unresolved = || StoreError::InvalidData("memory owner is unresolved".into());
        let repo =
            plan_carriers::owner_repo(&tx, "tasks", owner.as_str())?.ok_or_else(unresolved)?;
        let owner = WorkAncestry::new(&tx, &repo)
            .resolve(owner)?
            .ok_or_else(unresolved)?;
        if let Some(repository) = repository {
            repository.check_owner(&tx, &repo, Some(&owner))?;
        }
        let id = MemoryId::new();
        planning_write::create(
            &tx,
            &repo,
            &WorkEdit::for_target(
                id.as_str(),
                &[
                    WorkValue::MemoryOwner(owner),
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

    /// The selected Work as it resolves here, with its notes and its ancestors'.
    pub fn list_memory(
        &self,
        repo: &str,
        selected: &WorkId,
        local: bool,
        retired: bool,
    ) -> StoreResult<(WorkId, Vec<MemoryEntry>)> {
        self.read_memory(
            repo,
            selected,
            MemoryFilter {
                local,
                retired,
                text: None,
            },
        )
    }

    pub fn list_repository_memory(
        &self,
        repository: MemoryRepository<'_>,
        selected: &WorkId,
        local: bool,
        retired: bool,
    ) -> StoreResult<(WorkId, Vec<MemoryEntry>)> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        repository.check_selected(&snapshot)?;
        let (resolved, entries) = read_memory_in(
            &snapshot,
            repository.path,
            selected,
            MemoryFilter {
                local,
                retired,
                text: None,
            },
        )?;
        repository.check_owner(&snapshot, repository.path, Some(&resolved))?;
        Ok((resolved, entries))
    }

    /// Resolve an ID or unique prefix within one planning channel.
    pub fn find_memory(&self, repo: &str, prefix: &str) -> StoreResult<Option<MemoryId>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        find_id(&conn, repo, prefix)
    }

    pub fn show_memory(&self, repo: &str, prefix: &str) -> StoreResult<MemoryEntry> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        let id = require_id(&snapshot, repo, prefix)?;
        let mut query = snapshot.prepare_cached(&format!("{ENTRY_COLUMNS} WHERE id=?1"))?;
        let mut rows = query.query([id.as_str()])?;
        let row = rows.next()?.ok_or(StoreError::NotFound)?;
        let owner = saved_owner(&snapshot, repo, row.get(6)?)?;
        let owner = WorkAncestry::new(&snapshot, repo)
            .resolve(&owner)?
            .unwrap_or(owner);
        let name = super::work_tree::label(&snapshot, &owner)?;
        Ok(entry_from_row(row, owner, name)?)
    }

    pub fn search_memory(
        &self,
        repo: &str,
        selected: Option<&WorkId>,
        text: &str,
        retired: bool,
    ) -> StoreResult<Vec<MemoryEntry>> {
        if let Some(selected) = selected {
            let filter = MemoryFilter {
                local: false,
                retired,
                text: Some(text),
            };
            return Ok(self.read_memory(repo, selected, filter)?.1);
        }
        self.repository_memory(repo, Some(text), retired)
    }

    /// Notes across all Work in a repository, optionally filtered by text.
    pub fn repository_memory(
        &self,
        repo: &str,
        text: Option<&str>,
        retired: bool,
    ) -> StoreResult<Vec<MemoryEntry>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        let ancestry = WorkAncestry::new(&snapshot, repo);
        let mut names = OwnerNames::new(&snapshot);
        let mut query = snapshot.prepare_cached(&format!(
            "{ENTRY_COLUMNS} WHERE repo=?1 AND (?2 OR retired_at IS NULL)
             AND (?3 IS NULL OR instr(lower(body),lower(?3))>0)"
        ))?;
        let mut rows = query.query(params![repo, retired, text])?;
        let mut entries = Vec::new();
        let mut owners = HashMap::new();
        while let Some(row) = rows.next()? {
            let id: Option<WorkId> = row.get(6)?;
            let resolved = match owners.get(&id) {
                Some(resolved) => resolved,
                None => {
                    let stored = saved_owner(&snapshot, repo, id.clone())?;
                    owners.entry(id).or_insert(ancestry.resolve(&stored)?)
                }
            };
            if let Some(owner) = resolved.clone() {
                let name = names.name(&owner)?;
                entries.push(entry_from_row(row, owner, name)?);
            }
        }
        sort_entries(&mut entries);
        Ok(entries)
    }

    pub fn edit_memory<'a>(
        &self,
        note: impl Into<MemoryLookup<'a>>,
        text: &str,
    ) -> StoreResult<MemoryId> {
        self.change_memory(note.into(), Update::Edit(require_body(text)?))
    }

    pub fn retire_memory<'a>(&self, note: impl Into<MemoryLookup<'a>>) -> StoreResult<MemoryId> {
        self.change_memory(note.into(), Update::Retire)
    }

    /// Move a note to `destination`, an ancestor of its owner, or one step up.
    pub fn promote_memory<'a>(
        &self,
        note: impl Into<MemoryLookup<'a>>,
        destination: Option<&WorkId>,
    ) -> StoreResult<MemoryId> {
        self.change_memory(note.into(), Update::Promote(destination))
    }

    fn change_memory(&self, note: MemoryLookup<'_>, update: Update<'_>) -> StoreResult<MemoryId> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (id, repository) = match note {
            MemoryLookup::Id(id) => (id, None),
            MemoryLookup::Prefix(repository, prefix) => {
                repository.check_selected(&tx)?;
                (require_id(&tx, repository.path, prefix)?, Some(repository))
            }
        };
        let (repo, owner, retired_at): (String, Option<WorkId>, Option<i64>) = tx
            .prepare_cached(MEMORY_STATE)?
            .query_row([id.as_str()], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .optional()?
            .ok_or(StoreError::NotFound)?;
        if let Some(repository) = repository {
            repository.check_owner(&tx, &repo, owner.as_ref())?;
        }
        if retired_at.is_some() {
            return match update {
                Update::Retire => Ok(id),
                _ => Err(StoreError::InvalidData(format!("Memory {id} is retired"))),
            };
        }
        let value = match update {
            Update::Retire => WorkValue::MemoryRetiredAt(Some(crate::rows::now_unix())),
            Update::Edit(text) => WorkValue::MemoryText(text),
            Update::Promote(destination) => {
                let owner = saved_owner(&tx, &repo, owner)?;
                let ancestry = WorkAncestry::new(&tx, &repo);
                let destination = promotion_owner(&ancestry, &owner, destination)?;
                if let Some(repository) = repository {
                    repository.check_owner(&tx, &repo, Some(&destination))?;
                }
                WorkValue::MemoryOwner(destination)
            }
        };
        planning_write::local(&tx, &WorkEdit::for_target(id.as_str(), &[value]))?;
        tx.commit()?;
        Ok(id)
    }

    fn read_memory(
        &self,
        repo: &str,
        selected: &WorkId,
        filter: MemoryFilter<'_>,
    ) -> StoreResult<(WorkId, Vec<MemoryEntry>)> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        read_memory_in(&snapshot, repo, selected, filter)
    }
}

fn read_memory_in(
    snapshot: &Connection,
    repo: &str,
    selected: &WorkId,
    filter: MemoryFilter<'_>,
) -> StoreResult<(WorkId, Vec<MemoryEntry>)> {
    let ancestry = WorkAncestry::new(snapshot, repo);
    let mut chain = ancestry.ancestors(selected)?;
    let Some(resolved) = chain.first().cloned() else {
        return Err(StoreError::InvalidData(
            "memory owner is unresolved in this repository".into(),
        ));
    };
    if filter.local {
        chain.truncate(1);
    }
    let entries = scoped_entries(snapshot, repo, &chain, chain.last(), filter)?;
    Ok((resolved, entries))
}

/// Drops the newlines around a body, such as the one piped input ends with.
fn require_body(text: &str) -> StoreResult<String> {
    let body = text.trim_matches(['\n', '\r']);
    if body.trim().is_empty() {
        return Err(StoreError::InvalidData("Memory body is empty".into()));
    }
    Ok(body.to_owned())
}

fn promotion_owner(
    ancestry: &WorkAncestry<'_>,
    owner: &WorkId,
    destination: Option<&WorkId>,
) -> StoreResult<WorkId> {
    let chain = ancestry.ancestors(owner)?;
    let Some((_, ancestors)) = chain.split_first() else {
        return Err(StoreError::InvalidData(
            "memory owner has not reached this Machine".into(),
        ));
    };
    match destination {
        Some(destination) => ancestry
            .resolve(destination)?
            .filter(|owner| ancestors.contains(owner))
            .ok_or_else(|| {
                StoreError::InvalidData("Promotion must move memory to an ancestor".into())
            }),
        None => ancestors.first().cloned().ok_or_else(|| {
            StoreError::InvalidData("Memory already belongs to the repository".into())
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::{MemoryLookup, MemoryRepository};
    use crate::work::task::NewTask;
    use loopflow_model::durable::TaskId;
    use loopflow_model::id::WorkId;

    #[test]
    fn scoped_memory_reads_its_owners_by_index_among_ten_thousand_notes() {
        use rusqlite::params;

        let (_dir, store, task) = crate::test_fixture::store_with_task();
        let owner = WorkId::parse(task.as_str()).unwrap();
        let repo = "/repo";
        store.add_memory(&owner, "Review this", "cli").unwrap();
        store.conn.lock().unwrap().execute_batch(
            "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<10000)
             INSERT INTO tasks(id,repository_id,issue_identifier,created_at)
             SELECT printf('task_%032x',i),r.id,printf('LOAD-%d',i),1
             FROM n CROSS JOIN repository_plans r WHERE r.repo='/repo' AND r.selected=1;
             INSERT INTO work_memories(id,repo,owner_kind,owner_id,body,source,created_at,updated_at)
             SELECT 'mem_' || substr(id,6),'/repo','task',id,'Other','cli',1,1
             FROM tasks WHERE issue_identifier LIKE 'LOAD-%';
             ANALYZE main;",
        ).unwrap();
        let walk = store
            .work_context_walk(Some(repo), &[owner.as_str()], None)
            .unwrap();
        let id = store.repository_id(repo).unwrap().unwrap();
        let (_, listed) = store
            .list_repository_memory(
                MemoryRepository {
                    path: repo,
                    id: &id,
                },
                &owner,
                false,
                false,
            )
            .unwrap();
        assert_eq!(listed, walk.memories);
        let notes = walk.memories;
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].body, "Review this");
        let conn = store.conn.lock().unwrap();
        let plan = conn
            .prepare(&format!("EXPLAIN QUERY PLAN {}", super::SCOPED_ENTRIES))
            .unwrap()
            .query_map(
                params![
                    repo,
                    serde_json::json!([owner.as_str()]).to_string(),
                    None::<&str>,
                    false,
                    None::<&str>
                ],
                |row| row.get::<_, String>(3),
            )
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert!(
            plan.iter()
                .any(|line| line.contains("tasks_retired_names_by_parent")),
            "{plan:?}"
        );
        assert!(
            plan.iter().any(
                |line| line.contains("work_memories_work_owner") && line.contains("owner_id=?")
            ),
            "{plan:?}"
        );
        drop(conn);

        let id = &notes[0].id;
        assert_eq!(
            store.find_memory(repo, id.as_str()).unwrap().as_ref(),
            Some(id)
        );
        let error = store.find_memory(repo, "mem_").unwrap_err();
        assert_eq!(
            error.to_string(),
            "invalid data: Memory ID mem_ is ambiguous"
        );

        let conn = store.conn.lock().unwrap();
        for (sql, bindings, index, lookup) in [
            (
                super::MEMORY_PREFIX,
                vec![repo, "mem_", "mem_\u{10ffff}"],
                "work_memories_repo_id",
                "repo=? AND id>? AND id<?",
            ),
            (
                super::MEMORY_STATE,
                vec![id.as_str()],
                "sqlite_autoindex_work_memories_1",
                "id=?",
            ),
        ] {
            let plan: String = conn
                .query_row(
                    &format!("EXPLAIN QUERY PLAN {sql}"),
                    rusqlite::params_from_iter(bindings),
                    |row| row.get(3),
                )
                .unwrap();
            assert!(plan.contains(index) && plan.contains(lookup), "{plan}");
        }
    }

    #[test]
    fn retained_repository_work_keeps_its_memory_lineage_without_joining_the_selected_plan() {
        use loopflow_model::durable::{RepositoryId, TaskId};
        use loopflow_model::plan::PlanField;

        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("store.db")).unwrap();
        let repo = "/repo";
        let first = crate::test_fixture::repository(&store, repo);
        let root = WorkId::parse(first.as_str()).unwrap();
        let child = WorkId::new();
        store
            .save_work(
                &child,
                &[
                    PlanField::Parent(Some(root.clone())),
                    PlanField::Title(Some("Child Work".into())),
                ],
                None,
            )
            .unwrap();
        let root_note_id = store.add_memory(&root, "Repository note", "cli").unwrap();
        let child_note = store.add_memory(&child, "Child note", "cli").unwrap();
        let stale = MemoryRepository {
            path: repo,
            id: &first,
        };

        let memory = || store.list_memory(repo, &child, false, false).unwrap().1;
        let page = || {
            let scope = store.plan_scope(repo).unwrap().unwrap();
            store
                .plan_records_since(repo, &scope, 0, usize::MAX)
                .unwrap()
                .records
        };
        let before = (memory(), page());
        assert_eq!(before.0.len(), 2);
        assert_eq!(before.0[1].owner, root);
        assert!(before.1.iter().any(|record| record.id == child.as_str()));

        let second = RepositoryId::new();
        assert!(store.locate_repository(repo, &second).unwrap());
        assert_eq!((memory(), page()), before);

        let registration = store.repository_registration(repo).unwrap();
        assert!(store
            .register_repository(repo, &registration, &second, true, None)
            .unwrap());

        assert_eq!(store.repository_id(repo).unwrap(), Some(second.clone()));
        assert_eq!(
            store.resolve_work(repo, &root).unwrap(),
            Some(WorkId::parse(second.as_str()).unwrap())
        );
        assert_eq!(memory(), before.0);
        let update = store
            .update_work(
                &child,
                &[PlanField::Title(Some("Wrong plan".into()))],
                None,
                None,
            )
            .unwrap_err();
        assert!(
            matches!(&update, crate::StoreError::InvalidAuthority(reason) if reason == "Work belongs to another channel"),
            "{update}"
        );
        assert!(matches!(
            store.save_work(&WorkId::new(), &[PlanField::Parent(Some(root.clone()))], None),
            Err(crate::StoreError::InvalidAuthority(reason)) if reason == "parent Work is not known to this Machine"
        ));
        let selected_records = page();
        assert!(!selected_records
            .iter()
            .any(|record| record.id == child.as_str()));
        let root_note = selected_records
            .iter()
            .find(|record| record.id == before.0[1].id.as_str())
            .unwrap();
        assert!(root_note.fields.contains(&PlanField::MemoryOwner(
            WorkId::parse(second.as_str()).unwrap()
        )));
        assert_eq!(
            store
                .work_by_id(&root)
                .unwrap()
                .unwrap()
                .repository_id
                .as_ref(),
            Some(&first)
        );
        assert_eq!(
            store.work_by_id(&child).unwrap().unwrap().repository_id,
            None
        );

        let current = MemoryRepository {
            path: repo,
            id: &second,
        };
        let revision = store.planning_revision().unwrap();
        for (repository, owner) in [(stale, &root), (current, &child)] {
            assert!(matches!(
                store.list_repository_memory(repository, owner, false, false),
                Err(crate::StoreError::InvalidAuthority(_))
            ));
        }
        let retained = MemoryLookup::Prefix(current, child_note.as_str());
        for refused in [
            store.edit_memory(MemoryLookup::Prefix(stale, root_note_id.as_str()), "Stale"),
            store.add_memory_in(Some(stale), &root, "Stale", "server"),
            store.retire_memory(retained),
            store.promote_memory(MemoryLookup::Prefix(current, child_note.as_str()), None),
            store.add_memory_in(Some(current), &child, "Retained", "server"),
        ] {
            assert!(
                matches!(refused, Err(crate::StoreError::InvalidAuthority(_))),
                "{refused:?}"
            );
        }
        assert_eq!(store.planning_revision().unwrap(), revision);
        assert_eq!(memory(), before.0);
        assert_eq!(page(), selected_records);
        let edited = store
            .edit_memory(
                MemoryLookup::Prefix(current, root_note_id.as_str()),
                "Current",
            )
            .unwrap();
        assert_eq!(edited, root_note_id);
        let note = store.show_memory(repo, edited.as_str()).unwrap();
        assert_eq!(note.owner.as_str(), second.as_str());
        assert_eq!(note.body, "Current");

        let child = TaskId::from_raw(child.as_str());
        let settings = store.work_settings_for(&[&child]).unwrap();
        let repositories: Vec<_> = settings[&child]
            .iter()
            .filter_map(|work| work.repository_id.as_ref())
            .collect();
        assert_eq!(repositories, [&first]);
        let tree = store.planning_tree(None, None, false).unwrap();
        let retained = tree.works.iter().find(|work| work.id == root).unwrap();
        assert!(retained.is_repository());
        assert_eq!(retained.repository.as_ref().unwrap().remote_url, None);
    }

    #[test]
    fn repository_memory_requires_the_stored_owner_even_when_the_channel_matches() {
        let (_dir, store, task) = crate::test_fixture::store_with_task();
        let path = "/repo";
        let id = store.repository_id(path).unwrap().unwrap();
        let repository = MemoryRepository { path, id: &id };
        let note = store
            .add_memory(&WorkId::parse(task.as_str()).unwrap(), "Original", "cli")
            .unwrap();
        for owner in [WorkId::new(), WorkId::personal_root()] {
            store
                .conn
                .lock()
                .unwrap()
                .execute(
                    "UPDATE work_memories SET owner_id=?1 WHERE id=?2",
                    rusqlite::params![owner, note.as_str()],
                )
                .unwrap();
            let revision = store.planning_revision().unwrap();
            let lookup = MemoryLookup::Prefix(repository, note.as_str());
            assert!(matches!(
                store.edit_memory(lookup, "Wrong owner"),
                Err(crate::StoreError::InvalidAuthority(_))
            ));
            assert_eq!(store.planning_revision().unwrap(), revision);
        }
    }

    #[test]
    fn nested_wave_memory_keeps_retired_notes_in_ancestry_order() {
        use crate::work::wave::Wave;
        use loopflow_model::id::WaveId;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.db");
        let store = crate::test_fixture::open(&path).unwrap();
        let repo = "/repo";
        let repository =
            WorkId::parse(crate::test_fixture::repository(&store, repo).as_str()).unwrap();
        let root = Wave::new(WaveId::new(), "platform".into(), repo.into());
        let middle =
            Wave::new(WaveId::new(), "sync".into(), repo.into()).with_parent(root.id().clone());
        let leaf =
            Wave::new(WaveId::new(), "retry".into(), repo.into()).with_parent(middle.id().clone());
        for wave in [&root, &middle, &leaf] {
            crate::test_fixture::wave(&store, wave);
        }
        let leaf_work = WorkId::parse(leaf.id().as_str()).unwrap();
        let entries = [
            (leaf_work.clone(), "Leaf"),
            (
                WorkId::parse(middle.id().as_str()).unwrap(),
                "Retired parent",
            ),
            (repository, "Repository"),
        ];
        for (owner, body) in &entries {
            store.add_memory(owner, body, "test").unwrap();
        }
        store
            .retire_waves(&[middle.id().clone()], "removed")
            .unwrap();

        let (_, notes) = store.list_memory(repo, &leaf_work, false, false).unwrap();
        assert_eq!(
            notes
                .iter()
                .map(|note| note.body.as_str())
                .collect::<Vec<_>>(),
            ["Leaf", "Retired parent", "Repository"]
        );
        assert_eq!(notes[1].owner, WorkId::parse(root.id().as_str()).unwrap());
    }

    #[test]
    fn saved_notes_drop_the_blank_lines_piped_input_brings() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("store.db")).unwrap();
        let repository =
            WorkId::parse(crate::test_fixture::repository(&store, "/repo").as_str()).unwrap();
        let id = store
            .add_memory(&repository, "\n    indented first line\nsecond \n\n", "cli")
            .unwrap();
        let read = || store.show_memory("/repo", id.as_str()).unwrap().body;
        assert_eq!(read(), "    indented first line\nsecond ");
        store.edit_memory(&id, "edited\n").unwrap();
        assert_eq!(read(), "edited");
    }

    #[test]
    fn a_task_note_can_be_promoted_to_its_wave_and_inherited_from_there() {
        let (_dir, store, task, _) = crate::test_fixture::task();
        let wave = WorkId::parse(task.wave_id.as_ref().unwrap().as_str()).unwrap();
        let id = task.id.clone();
        store
            .create_task(&NewTask {
                id: id.clone(),
                repository_id: task.repository_id.clone(),
                project_id: task.project_id,
                parent_task_id: None,
                due_date: None,
                title: "Task inside a Project".into(),
                description: String::new(),
            })
            .unwrap();
        let task = WorkId::parse(id.as_str()).unwrap();
        let id = store
            .add_memory(&task, "Use the same wording.", "cli")
            .unwrap();
        store.promote_memory(&id, None).unwrap();

        let shown = store.show_memory("/repo", id.as_str()).unwrap();
        assert_eq!(shown.owner, wave);
        assert_eq!(shown.owner_name, "probe");
        let walk = store
            .work_context_walk(Some("/repo"), &[task.as_str()], None)
            .unwrap();
        assert_eq!(walk.memories, [shown]);
        assert!(store
            .list_memory("/repo", &task, true, false)
            .unwrap()
            .1
            .is_empty());
    }

    #[test]
    fn a_child_in_a_different_project_inherits_memory_from_its_parent_tasks_branch() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("store.db")).unwrap();
        let repo = "/repo";
        let parent_project = crate::test_fixture::project(&store, repo, "platform");
        let child_project = crate::test_fixture::project(&store, repo, "runtime");
        let create = |title: &str, project, parent_task_id| {
            store
                .create_task(&NewTask {
                    id: TaskId::new(),
                    repository_id: crate::test_fixture::repository(&store, repo),
                    project_id: Some(project),
                    parent_task_id,
                    due_date: None,
                    title: title.into(),
                    description: String::new(),
                })
                .unwrap()
                .id
        };
        let parent = create("Parent", parent_project.id.clone(), None);
        let child = create("Child", child_project.id.clone(), Some(parent.clone()));
        let child = WorkId::parse(child.as_str()).unwrap();
        for (owner, body) in [
            (WorkId::parse(parent.as_str()).unwrap(), "Parent task"),
            (
                WorkId::parse(parent_project.wave_id.as_str()).unwrap(),
                "Parent wave",
            ),
            (
                WorkId::parse(child_project.wave_id.as_str()).unwrap(),
                "Child tracker project wave",
            ),
        ] {
            store.add_memory(&owner, body, "test").unwrap();
        }

        let walk = store
            .work_context_walk(Some(repo), &[child.as_str()], None)
            .unwrap();
        assert_eq!(
            walk.memories
                .iter()
                .map(|note| note.body.as_str())
                .collect::<Vec<_>>(),
            ["Parent wave", "Parent task"]
        );
    }

    #[test]
    fn a_repository_locator_resolves_to_the_selected_work() {
        use loopflow_model::durable::RepositoryId;

        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("store.db")).unwrap();
        let selected =
            WorkId::parse(crate::test_fixture::repository(&store, "/repo").as_str()).unwrap();
        let locator = RepositoryId::new();
        assert!(store.locate_repository("/repo", &locator).unwrap());
        let locator = WorkId::parse(locator.as_str()).unwrap();
        assert_eq!(
            store.work_ancestors("/repo", &locator).unwrap(),
            std::slice::from_ref(&selected)
        );
        assert_eq!(
            store.resolve_work("/repo", &locator).unwrap(),
            Some(selected)
        );
        assert_eq!(store.resolve_work("/other", &locator).unwrap(), None);
    }

    #[test]
    fn a_reading_names_each_owner_and_puts_the_selected_works_notes_first() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("store.db")).unwrap();
        let task = TaskId::new();
        let repo = crate::test_fixture::repository(&store, "/repo");
        let repository = WorkId::parse(repo.as_str()).unwrap();
        store
            .create_task(&NewTask {
                id: task.clone(),
                repository_id: repo,
                project_id: None,
                parent_task_id: None,
                due_date: None,
                title: "Named owner".into(),
                description: String::new(),
            })
            .unwrap();
        let owner = WorkId::parse(task.as_str()).unwrap();
        store.add_memory(&repository, "Inherited.", "cli").unwrap();
        let own = store.add_memory(&owner, "Local.", "cli").unwrap();
        let (selected, entries) = store.list_memory("/repo", &owner, false, false).unwrap();
        assert_eq!(selected, owner);
        assert_eq!(entries[0].id, own);
        // A local Task reads by the short identifier commands accept.
        assert_eq!(entries[0].owner_name, task.as_str()[..6]);
        assert_eq!(entries[1].owner, repository);
        assert_eq!(entries[1].owner_name, "repository");
        let shown = store.show_memory("/repo", own.as_str()).unwrap();
        assert_eq!(shown.owner_name, entries[0].owner_name);
    }
}
