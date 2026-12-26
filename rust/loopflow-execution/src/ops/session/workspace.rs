use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::store::SharedStore;
use loopflow_model::durable::MachineId;
use loopflow_storage::work::task::TaskId;

use super::SessionRecord;

const MISSING: &str = "Checkout is missing on disk";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SessionWorkspace {
    pub machine_id: MachineId,
    pub worktree: PathBuf,
    pub task_id: Option<TaskId>,
    pub unavailable: Option<String>,
}

/// Where each listed Session's directory sits: the Git worktree holding it and
/// the Task whose checkout that worktree is, by `task_checkout_owner`'s rule
/// (root equality, lower id on a shared root). A Session records its own Task separately.
#[derive(Debug)]
struct WorkspaceResolver {
    home: MachineId,
    checkouts: Vec<(TaskId, PathBuf)>,
    roots: HashMap<PathBuf, Option<PathBuf>>,
    owners: HashMap<PathBuf, TaskId>,
}

impl WorkspaceResolver {
    fn new(home: MachineId, mut checkouts: Vec<(TaskId, PathBuf)>) -> Self {
        checkouts.sort_by(|(a, _), (b, _)| a.as_str().cmp(b.as_str()));
        let mut owners = HashMap::new();
        for (task, path) in &checkouts {
            // A retained checkout can lose its .git file. Its enclosing worktree
            // still belongs to the Task recorded at that root.
            if let Ok(root) = path.canonicalize() {
                owners.entry(root).or_insert_with(|| task.clone());
            }
        }
        Self {
            home,
            checkouts,
            roots: HashMap::new(),
            owners,
        }
    }

    fn root(&mut self, path: &Path) -> Option<PathBuf> {
        // The filesystem reader resolves aliases. Cache missing checkouts too:
        // retained Sessions can share the same retired path within this page.
        self.roots
            .entry(path.to_path_buf())
            .or_insert_with(|| crate::git::worktree_root(path).ok())
            .clone()
    }

    fn resolve(&mut self, cwd: &Path, task: Option<&TaskId>) -> Option<SessionWorkspace> {
        if let Some(root) = self.root(cwd) {
            return Some(SessionWorkspace {
                machine_id: self.home.clone(),
                task_id: self.owners.get(&root).cloned(),
                worktree: root,
                unavailable: None,
            });
        }
        let (task, path) = self
            .checkouts
            .iter()
            .find(|(id, path)| path == cwd || task == Some(id))?;
        Some(SessionWorkspace {
            machine_id: self.home.clone(),
            worktree: path.clone(),
            task_id: Some(task.clone()),
            unavailable: Some("Task checkout is unavailable".into()),
        })
    }

    fn missing(&self, cwd: &Path, task: Option<&TaskId>) -> SessionWorkspace {
        // A Task may have moved. Never label its replacement checkout missing.
        let owner = self
            .checkouts
            .iter()
            .find(|(id, path)| path == cwd || (task == Some(id) && cwd.starts_with(path)));
        SessionWorkspace {
            machine_id: self.home.clone(),
            worktree: cwd.to_path_buf(),
            task_id: owner.map(|(id, _)| id.clone()),
            unavailable: Some(MISSING.into()),
        }
    }
}

impl SessionRecord {
    pub fn list_status(&self) -> Option<&str> {
        let unavailable = self
            .workspace
            .as_ref()
            .is_some_and(|ws| ws.unavailable.is_some());
        self.status_line
            .as_deref()
            .filter(|_| self.outlook.is_some() || (super::is_running(self.state) && unavailable))
    }
}

/// Places each local registry Session in its workspace. A failed snapshot
/// propagates: callers must retain their last good inventory.
pub(super) async fn associate(store: &SharedStore, sessions: &mut [SessionRecord]) -> Result<()> {
    let checkouts = store.task_checkout_paths().await?;
    let home = store.local_machine().await?.id;
    let mut resolver = WorkspaceResolver::new(home.clone(), checkouts);
    for session in sessions {
        let cwd = Path::new(&session.cwd);
        let persistent = matches!(
            session.primary_scope.as_deref(),
            Some("repository" | "wave")
        );
        let missing = !crate::observe::is_dir(cwd);
        session.workspace = if persistent {
            Some(SessionWorkspace {
                machine_id: home.clone(),
                worktree: resolver.root(cwd).unwrap_or_else(|| cwd.to_path_buf()),
                task_id: None,
                unavailable: missing.then(|| MISSING.into()),
            })
        } else if missing {
            Some(resolver.missing(cwd, session.task_ids.first()))
        } else {
            resolver.resolve(cwd, session.task_ids.first())
        };
        if missing && super::is_running(session.state) {
            // Non-interactive Sessions have no status line until the checkout disappears.
            session
                .status_line
                .get_or_insert_with(|| "running".into())
                .push_str(" · checkout missing");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::WorkspaceResolver;
    use loopflow_model::durable::MachineId;
    use loopflow_storage::work::task::TaskId;

    #[tokio::test]
    async fn unavailable_checkout_snapshot_is_not_an_empty_inventory() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("store.db");
        let store = std::sync::Arc::new(
            crate::store::open_ephemeral_store(&crate::store::StorageConfig::sqlite(path.clone()))
                .await
                .unwrap(),
        );
        rusqlite::Connection::open(path)
            .unwrap()
            .execute_batch("ALTER TABLE workspaces RENAME COLUMN path TO unavailable;")
            .unwrap();
        assert!(super::associate(&store, &mut []).await.is_err());
    }

    #[test]
    fn workspace_resolves_checkout_identity_without_changing_attribution() {
        let repo = loopflow_test_support::TestRepo::new();
        let sibling = loopflow_test_support::TestRepo::new();
        let home = MachineId::new();
        let id = TaskId::new();
        let checkout = (id.clone(), repo.path().to_path_buf());
        let mut resolver = WorkspaceResolver::new(home.clone(), vec![checkout.clone()]);
        std::fs::create_dir(repo.path().join("sub")).unwrap();
        let aliases = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(repo.path(), aliases.path().join("alias")).unwrap();
        let other_work = TaskId::new();
        let retired = (TaskId::new(), repo.path().join("sub"));
        let mut retired_only = WorkspaceResolver::new(home.clone(), vec![retired]);
        assert!(retired_only
            .resolve(repo.path(), None)
            .unwrap()
            .task_id
            .is_none());

        for path in [repo.path().join("sub"), aliases.path().join("alias/sub")] {
            let workspace = resolver.resolve(&path, Some(&other_work)).unwrap();
            assert_eq!(workspace.task_id, Some(id.clone()));
            assert_eq!(workspace.machine_id, home);
            assert_eq!(workspace.worktree, repo.path().canonicalize().unwrap());
        }
        assert!(resolver
            .resolve(sibling.path(), Some(&id))
            .unwrap()
            .task_id
            .is_none());
        assert!(std::process::Command::new("git")
            .current_dir(repo.path().join("sub"))
            .args(["init", "-q"])
            .status()
            .unwrap()
            .success());
        let mut resolver = WorkspaceResolver::new(home.clone(), vec![checkout.clone()]);
        assert!(resolver
            .resolve(&repo.path().join("sub"), None)
            .unwrap()
            .task_id
            .is_none());
        let gone = sibling.path().join("missing");
        let workspace = resolver.missing(&gone, Some(&id));
        assert_eq!(workspace.worktree, gone);
        assert_eq!(workspace.task_id, None);
        let missing = repo.path().join("gone");
        let resolver = WorkspaceResolver::new(home.clone(), vec![(id.clone(), missing.clone())]);
        assert_eq!(resolver.missing(&missing, None).task_id, Some(id.clone()));
        assert!(resolver
            .missing(&missing.join("unbound"), None)
            .task_id
            .is_none());
        assert_eq!(
            resolver.missing(&missing.join("bound"), Some(&id)).task_id,
            Some(id.clone())
        );
        let duplicate = TaskId::new();
        let lower = id.as_str().min(duplicate.as_str()).to_owned();
        let mut resolver =
            WorkspaceResolver::new(home, vec![checkout, (duplicate, repo.path().into())]);
        let shared = resolver.resolve(repo.path(), None).unwrap();
        assert_eq!(shared.task_id.unwrap().as_str(), lower);
        assert!(shared.unavailable.is_none());
    }
}
