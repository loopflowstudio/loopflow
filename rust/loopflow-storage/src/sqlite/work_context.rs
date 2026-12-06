//! One read snapshot of the Work that supplies context, from root to leaf.

use std::path::{Path, PathBuf};

use loopflow_model::durable::{RepositoryId, TaskId};
use loopflow_model::id::{WorkId, WorkSelector};
use rusqlite::{params, Connection, OptionalExtension};

use super::plan_carriers::PERSONAL_CHANNEL;
use super::repositories::repository_id_in;
use super::work_memories::{scoped_entries, MemoryEntry, MemoryFilter};
use super::work_records::{settings_lineages, settings_schema_present, WorkSettings};
use super::SqliteStore;
use crate::work::ancestry::{select_in, select_personal};
use crate::{StoreError, StoreResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkContextRole {
    PersonalRoot,
    OrgArea,
    Repository,
    Work,
}

#[derive(Debug)]
pub struct WorkContextNode {
    pub settings: WorkSettings,
    pub repo_relative_path: Option<String>,
    pub brief: Option<String>,
    pub memories: Vec<MemoryEntry>,
}

impl WorkContextNode {
    fn role(&self, below_repository: bool) -> WorkContextRole {
        let id = &self.settings.id;
        if id.as_str() == WorkId::PERSONAL_ROOT_ID {
            WorkContextRole::PersonalRoot
        } else if id.is_repository() {
            WorkContextRole::Repository
        } else if below_repository {
            WorkContextRole::Work
        } else {
            WorkContextRole::OrgArea
        }
    }
}

#[derive(Debug, Default)]
pub struct StoredWorkContext {
    pub nodes: Vec<WorkContextNode>,
    pub repository_id: Option<RepositoryId>,
    /// Position in the requested selectors, distinct from the repository fallback.
    pub matched_selector: Option<usize>,
    pub workspace_root: Option<PathBuf>,
}

impl StoredWorkContext {
    pub fn nodes_with_roles(&self) -> impl Iterator<Item = (WorkContextRole, &WorkContextNode)> {
        self.nodes.iter().scan(false, |below_repository, node| {
            let role = node.role(*below_repository);
            *below_repository |= role == WorkContextRole::Repository;
            Some((role, node))
        })
    }
}

impl SqliteStore {
    /// Inspect a checkout's Work first when requested, otherwise try selectors
    /// in specificity order. With no match, read the repository root when
    /// registered, or My Work when there is no repository.
    pub fn work_context_walk(
        &self,
        repo: Option<&str>,
        selectors: &[&str],
        inspect_checkout: Option<&Path>,
    ) -> StoreResult<StoredWorkContext> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        if !settings_schema_present(&snapshot)? {
            return Ok(StoredWorkContext::default());
        }

        let repository_id = repo
            .map(|repo| repository_id_in(&snapshot, repo))
            .transpose()?
            .flatten();
        let has_workspaces = snapshot
            .prepare_cached("SELECT 1 FROM sqlite_schema WHERE name='workspaces' AND type='table'")?
            .exists([])?;
        let checkout_owner = match (&repository_id, inspect_checkout) {
            (Some(repo), Some(path)) if has_workspaces => {
                super::task_work::checkout_owner_in(&snapshot, path, Some(repo))?
                    .map(|id| WorkId::parse(id.as_str()))
                    .transpose()
                    .map_err(|error| StoreError::InvalidData(error.to_string()))?
            }
            _ => None,
        };
        let mut selected = None;
        for (index, selector) in selectors
            .iter()
            .enumerate()
            .take_while(|_| checkout_owner.is_none())
        {
            let selector = WorkSelector::parse(selector);
            let id = match &repository_id {
                Some(id) => select_in(&snapshot, id, &selector)?,
                None if repo.is_none() => select_personal(&snapshot, &selector)?,
                None => break,
            };
            if let Some(id) = id {
                selected = Some((index, id));
                break;
            }
        }
        let matched_selector = selected.as_ref().map(|(index, _)| *index);
        let leaf = match (
            checkout_owner.or_else(|| selected.map(|(_, id)| id)),
            &repository_id,
        ) {
            (Some(id), _) => id,
            (None, Some(id)) => WorkId::parse(id.as_str())
                .map_err(|error| StoreError::InvalidData(error.to_string()))?,
            (None, None) => WorkId::personal_root(),
        };
        let request = TaskId::from_raw(leaf.as_str());
        let lineage = settings_lineages(&snapshot, &[&request])?
            .remove(&request)
            .unwrap_or_default();

        let mut metadata = snapshot.prepare_cached(
            "SELECT NULLIF(issue_description,''),abandoned_at IS NOT NULL FROM tasks WHERE id=?1",
        )?;
        let mut nodes = Vec::with_capacity(lineage.len());
        let mut memory_scopes = Vec::new();
        let mut repo_position = None;
        let mut path = String::new();
        for settings in lineage {
            let (brief, abandoned) = metadata.query_row([&settings.id], |row| {
                Ok((row.get(0)?, row.get::<_, bool>(1)?))
            })?;
            let repo_relative_path = if repo_position.is_some() {
                settings.short_name.as_ref().map(|name| {
                    if !path.is_empty() {
                        path.push('/');
                    }
                    path.push_str(name);
                    path.clone()
                })
            } else {
                if settings.id.is_repository() {
                    repo_position = Some(nodes.len());
                }
                None
            };
            if !abandoned || settings.short_name.is_none() {
                memory_scopes.push(nodes.len());
            }
            nodes.push(WorkContextNode {
                settings,
                repo_relative_path,
                brief,
                memories: Vec::new(),
            });
        }
        let personal_scopes = repo_position
            .map(|pos| memory_scopes.partition_point(|scope| *scope < pos))
            .unwrap_or(memory_scopes.len());
        let (personal, repository) = memory_scopes.split_at(personal_scopes);
        attach_memories(&snapshot, PERSONAL_CHANNEL, &mut nodes, personal, None)?;
        if let Some(repo) = repo {
            attach_memories(&snapshot, repo, &mut nodes, repository, repo_position)?;
        }

        let workspace_root = match (&repository_id, repo_position) {
            (Some(id), Some(pos)) if has_workspaces && pos + 1 < nodes.len() => {
                live_workspace(&snapshot, id, &leaf)?
            }
            _ => None,
        };
        Ok(StoredWorkContext {
            nodes,
            repository_id,
            matched_selector,
            workspace_root,
        })
    }
}

fn attach_memories(
    conn: &Connection,
    repo: &str,
    nodes: &mut [WorkContextNode],
    positions: &[usize],
    repo_position: Option<usize>,
) -> StoreResult<()> {
    if positions.is_empty() {
        return Ok(());
    }
    let scopes = positions
        .iter()
        .map(|&pos| &nodes[pos].settings.id)
        .collect::<Vec<_>>();
    let root = repo_position.map(|pos| &nodes[pos].settings.id);
    for (scope, entry) in scoped_entries(conn, repo, &scopes, root, MemoryFilter::default())? {
        nodes[positions[scope]].memories.push(entry);
    }
    Ok(())
}

fn live_workspace(
    conn: &Connection,
    repository: &RepositoryId,
    work: &WorkId,
) -> StoreResult<Option<PathBuf>> {
    Ok(conn
        .prepare_cached(
            "SELECT path FROM workspaces WHERE work_id=?1 AND repo_id=?2 AND ended_at IS NULL LIMIT 1",
        )?
        .query_row(params![work, repository.as_str()], |row| row.get::<_, String>(0))
        .optional()?
        .map(PathBuf::from))
}

#[cfg(test)]
mod tests {
    use loopflow_model::plan::PlanField;
    use serde_json::json;

    use super::*;
    use crate::test_fixture;

    #[test]
    fn walks_root_to_leaf_with_briefs_settings_notes_and_live_workspace() {
        let home = tempfile::tempdir().unwrap();
        let database = home.path().join("loopflow.db");
        let store = test_fixture::open(&database).unwrap();
        let repo = "/repo";
        let repository_id = test_fixture::repository(&store, repo);
        let root = WorkId::personal_root();
        let org = WorkId::new();
        let repository = WorkId::parse(repository_id.as_str()).unwrap();
        let area = WorkId::new();
        let task = WorkId::new();
        let retired = WorkId::new();
        for (channel, id, parent, name, brief) in [
            (PERSONAL_CHANNEL, &root, None, None, "Personal brief"),
            (
                PERSONAL_CHANNEL,
                &org,
                Some(&root),
                Some("studio"),
                "Org brief",
            ),
            (repo, &repository, Some(&org), None, "Repository brief"),
            (
                repo,
                &area,
                Some(&repository),
                Some("platform"),
                "Area brief",
            ),
            (repo, &task, Some(&area), None, "Task brief"),
            (
                repo,
                &retired,
                Some(&area),
                Some("old"),
                "Retired area brief",
            ),
        ] {
            store
                .save_work(
                    channel,
                    id,
                    &[
                        PlanField::Parent(parent.cloned()),
                        PlanField::ShortName(name.map(str::to_owned)),
                        PlanField::Description(Some(brief.into())),
                    ],
                    None,
                )
                .unwrap();
            store
                .edit_work_settings(channel, id, None, |values| {
                    values.insert("branch_prefix".into(), json!(brief));
                    Ok(())
                })
                .unwrap();
        }
        for (owner, body) in [
            (&repository, "Repository note"),
            (&area, "Area note"),
            (&retired, "Handed up"),
            (&task, "Task note"),
        ] {
            store.add_memory(repo, owner, body, "fixture").unwrap();
        }
        let dismissed = store
            .add_memory(repo, &task, "Dismissed", "fixture")
            .unwrap();
        store.retire_memory(repo, dismissed.as_str()).unwrap();
        store
            .save_work(repo, &retired, &[PlanField::EndedAt(Some(1))], None)
            .unwrap();
        {
            let conn = store.conn.lock().unwrap();
            for (id, owner, body) in [
                ("mem_personal", &root, "Personal note"),
                ("mem_studio", &org, "Org note"),
            ] {
                conn.execute(
                    "INSERT INTO work_memories(id,repo,owner_kind,owner_id,body,source,created_at,updated_at)
                     VALUES(?1,?2,'wave',?3,?4,'fixture',1,1)",
                    params![id, PERSONAL_CHANNEL, owner, body],
                ).unwrap();
            }
            conn.execute(
                "UPDATE work_memories SET updated_at=1 WHERE body='Handed up'",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO workspaces(work_id,repo_id,path,ended_at)
                 VALUES(?1,?2,'/repo.ended',1),(?1,?2,'/repo.live',NULL)",
                params![task, repository_id.as_str()],
            )
            .unwrap();
        }
        drop(store);
        let store = SqliteStore::open_read_only(&database, test_fixture::key).unwrap();

        let walk = store
            .work_context_walk(Some(repo), &[task.as_str(), "platform"], None)
            .unwrap();
        assert_eq!(walk.matched_selector, Some(0));
        assert_eq!(walk.repository_id.as_ref(), Some(&repository_id));
        assert_eq!(
            walk.workspace_root.as_deref(),
            Some(std::path::Path::new("/repo.live"))
        );
        let expected = [
            (WorkContextRole::PersonalRoot, &root, "Personal brief", None),
            (WorkContextRole::OrgArea, &org, "Org brief", None),
            (
                WorkContextRole::Repository,
                &repository,
                "Repository brief",
                None,
            ),
            (WorkContextRole::Work, &area, "Area brief", Some("platform")),
            (WorkContextRole::Work, &task, "Task brief", None),
        ];
        assert_eq!(walk.nodes.len(), expected.len());
        for ((role, node), (expected_role, id, brief, path)) in
            walk.nodes_with_roles().zip(expected)
        {
            assert_eq!(role, expected_role);
            assert_eq!(&node.settings.id, id);
            assert_eq!(node.brief.as_deref(), Some(brief));
            assert_eq!(node.settings.values["branch_prefix"], json!(brief));
            assert_eq!(node.repo_relative_path.as_deref(), path);
        }
        let notes = walk
            .nodes
            .iter()
            .flat_map(|node| {
                node.memories
                    .iter()
                    .map(|note| (&note.owner, note.body.as_str()))
            })
            .collect::<Vec<_>>();
        assert_eq!(
            notes,
            [
                (&root, "Personal note"),
                (&org, "Org note"),
                (&repository, "Repository note"),
                (&area, "Area note"),
                (&area, "Handed up"),
                (&task, "Task note"),
            ],
        );

        let ended = store
            .work_context_walk(Some(repo), &[retired.as_str()], None)
            .unwrap();
        let ended = ended.nodes.last().unwrap();
        assert_eq!(ended.brief.as_deref(), Some("Retired area brief"));
        assert!(ended.memories.is_empty());
        let fallback = store
            .work_context_walk(Some(repo), &["missing", "platform"], None)
            .unwrap();
        assert_eq!(fallback.matched_selector, Some(1));
        assert_eq!(fallback.nodes.last().unwrap().settings.id, area);
        assert!(fallback.workspace_root.is_none());
        let unmatched = store
            .work_context_walk(Some(repo), &["missing"], None)
            .unwrap();
        assert_eq!(unmatched.matched_selector, None);
        assert_eq!(unmatched.nodes.last().unwrap().settings.id, repository);

        let personal = store.work_context_walk(None, &["studio"], None).unwrap();
        assert_eq!(personal.matched_selector, Some(0));
        assert_eq!(personal.nodes.last().unwrap().settings.id, org);
        assert_eq!(personal.nodes.len(), 2);
        let unregistered = store
            .work_context_walk(Some("/other"), &["studio"], None)
            .unwrap();
        assert_eq!(unregistered.matched_selector, None);
        assert_eq!(unregistered.nodes.len(), 1);
        assert_eq!(unregistered.nodes[0].settings.id, root);
    }

    #[test]
    fn a_store_before_work_settings_has_no_stored_context() {
        let home = tempfile::tempdir().unwrap();
        let database = home.path().join("loopflow.db");
        let conn = Connection::open(&database).unwrap();
        conn.execute_batch("CREATE TABLE work_settings(work_id TEXT, key TEXT)")
            .unwrap();
        drop(conn);
        let store = SqliteStore::open_read_only(&database, test_fixture::key).unwrap();
        let walk = store
            .work_context_walk(Some("/repo"), &["platform"], None)
            .unwrap();
        assert!(walk.nodes.is_empty());
        assert!(walk.repository_id.is_none());
        assert_eq!(walk.matched_selector, None);
    }
}
