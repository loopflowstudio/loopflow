use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{observe, session::SessionSummaryWorkspace};
use loopflow_model::durable::MachineId;
use loopflow_model::id::{WorkId, WorkspaceId};

use super::SessionRecord;

const MISSING: &str = "Checkout is missing on disk";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SessionWorkspace {
    /// Display roots outside a live Workspace have no address.
    #[serde(deserialize_with = "Option::deserialize")]
    pub id: Option<WorkspaceId>,
    pub machine_id: MachineId,
    pub worktree: PathBuf,
    #[serde(deserialize_with = "Option::deserialize")]
    pub task_id: Option<WorkId>,
    pub unavailable: Option<String>,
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

pub(super) fn observed_worktree_root(cwd: &Path) -> Option<PathBuf> {
    let dir = observe::try_canonicalize(cwd).ok()??;
    loopflow_storage::address::worktree_root_with(&dir, |marker| {
        match observe::try_file_type(marker) {
            Ok(Some(kind)) if kind.is_dir() => observe::is_file(&marker.join("HEAD")),
            Ok(Some(kind)) if kind.is_file() => {
                const PREFIX: &[u8] = b"gitdir:";
                observe::file_bytes(marker, PREFIX.len()).is_ok_and(|(_, bytes)| bytes == PREFIX)
            }
            _ => false,
        }
    })
}

/// Membership comes from the summary snapshot. Git only supplies a display
/// root for checkouts without a live Workspace.
pub(super) fn associate(
    home: &MachineId,
    session: &mut SessionRecord,
    workspace: Option<&SessionSummaryWorkspace>,
    git_root: impl FnOnce(&Path) -> Option<PathBuf>,
) {
    let cwd = Path::new(&session.cwd);
    let persistent = matches!(
        session.primary_scope.as_deref(),
        Some("repository" | "wave")
    );
    let missing = !observe::is_dir(cwd);
    let worktree = if missing {
        cwd.to_path_buf()
    } else if let Some(ws) = workspace {
        ws.path.clone()
    } else {
        match git_root(cwd) {
            Some(root) => root,
            None if persistent => cwd.to_path_buf(),
            None => return,
        }
    };
    session.workspace = Some(SessionWorkspace {
        id: workspace.map(|ws| ws.id.clone()),
        machine_id: home.clone(),
        worktree,
        task_id: workspace
            .filter(|_| !persistent)
            .and_then(|ws| ws.work_id.clone()),
        unavailable: missing.then(|| MISSING.into()),
    });
    if missing && super::is_running(session.state) {
        session
            .status_line
            .get_or_insert_with(|| "running".into())
            .push_str(" · checkout missing");
    }
}

#[cfg(test)]
mod tests {
    use crate::ops::session::{list, listed};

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
        assert!(list(&store, &Default::default()).await.is_err());
        assert!(listed(&store, "absent").is_err());
    }

    #[test]
    fn cards_and_machine_follow_the_same_live_workspace() {
        use crate::ops::session::{surface, tests::ListFilters};
        use crate::session::SessionFilter;
        use std::fs;

        let _lock = crate::journal::test_env_lock();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let fixture = runtime.block_on(ListFilters::new());
        let store = &fixture.store;
        let home = store.sqlite.saved_local_machine().unwrap().id;
        let root = fixture.repo.path().canonicalize().unwrap();
        let outer = store.sqlite.workspace_at(&root).unwrap().unwrap();
        let task = outer.work_id.as_ref().unwrap();
        let nested = root.join("nested");
        fs::create_dir_all(nested.join("sub")).unwrap();
        fs::write(nested.join(".git"), "gitdir: ../elsewhere").unwrap();
        let inner = store
            .sqlite
            .reserve_workspace(&outer.repo_id, &nested, "inner", "base", "inner", None)
            .unwrap();
        let plain = fixture.home.path().canonicalize().unwrap();
        let db = rusqlite::Connection::open(plain.join("loopflow.db")).unwrap();
        let filter = SessionFilter {
            raw: false,
            ..Default::default()
        };
        let check = |id: &str,
                     cwd: &std::path::Path,
                     membership: Option<&loopflow_model::id::WorkspaceId>,
                     display: Option<&std::path::Path>,
                     owner: Option<&super::WorkId>| {
            db.execute(
                "UPDATE agent_sessions SET cwd=?1 WHERE id=?2",
                [cwd.to_str().unwrap(), id],
            )
            .unwrap();
            let machine = crate::ops::machine_state::machine_state(&store.sqlite).unwrap();
            let status = machine
                .unbound_sessions
                .iter()
                .chain(machine.works.iter().flat_map(|w| &w.sessions))
                .find(|s| s.id.as_str() == id)
                .unwrap();
            assert_eq!(status.workspace_id.as_ref(), membership, "{id} {cwd:?}");
            let missing = !cwd.is_dir();
            let expected = display
                .or(missing.then_some(cwd))
                .map(|path| super::SessionWorkspace {
                    id: membership.cloned(),
                    machine_id: home.clone(),
                    worktree: path.to_owned(),
                    task_id: owner.cloned(),
                    unavailable: missing.then(|| super::MISSING.into()),
                });
            let page = runtime.block_on(list(store, &filter)).unwrap();
            let row = page.iter().find(|s| s.id.as_str() == id).unwrap();
            let card = listed(store, id).unwrap().unwrap();
            let session = store.sqlite.session(id).unwrap().unwrap();
            let prepared = runtime.block_on(surface(store, &session)).unwrap();
            for record in [row, &card, &prepared] {
                assert_eq!(record.workspace, expected, "{id} {cwd:?}");
            }
        };
        let outer_id = Some(&outer.id);
        let inner_id = Some(&inner.id);
        let root_path = Some(root.as_path());
        let sub = nested.join("sub");
        let gone = root.join("gone");
        check("bare", &root, outer_id, root_path, Some(task));
        check("outside", &sub, inner_id, Some(&nested), None);
        check("outside", &nested.join("gone"), inner_id, None, None);

        store.sqlite.end_unowned_workspace(&inner.id).unwrap();
        check("repository-in-task", &nested, outer_id, root_path, None);
        check("outside", &sub, outer_id, root_path, Some(task));
        check("outside", &gone, outer_id, None, Some(task));
        check("wave-primary", &root, outer_id, root_path, None);
        check("wave-primary", &plain, None, Some(&plain), None);

        db.execute(
            "UPDATE workspaces SET path=?1 WHERE id=?2",
            rusqlite::params![plain.join("moved").to_str().unwrap(), outer.id.as_str()],
        )
        .unwrap();
        check("repository-primary", &root, None, root_path, None);
        check("bare", &sub, None, Some(&nested), None);
        check("bare", &gone, None, None, None);
        check("outside", &root.join(".git"), None, None, None);
        check("outside", &plain, None, None, None);
    }
}
