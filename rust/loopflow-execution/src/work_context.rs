//! The Work context shared by settings, prompts, and context inspection.

use std::path::{Path, PathBuf};

use loopflow_storage::sqlite::{
    work_context::StoredWorkContext, work_memories::MemoryEntry, SqliteStore, WorkSettings,
};

#[derive(Debug)]
pub struct WorkContextRequest<'a> {
    pub checkout: Option<&'a Path>,
    pub repository: Option<&'a Path>,
    pub selectors: &'a [&'a str],
    pub home: &'a Path,
    /// Inspection without an explicit address prefers the checkout's Work.
    pub inspect_checkout: bool,
}

#[derive(Debug, Default)]
pub struct WorkContextWalk {
    pub stored: StoredWorkContext,
    pub checkout_root: Option<PathBuf>,
    pub repository_path: Option<PathBuf>,
}

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum WorkContextError {
    #[error(transparent)]
    DatabasePath(#[from] std::io::Error),
    #[error(transparent)]
    Repository(#[from] crate::repository::CanonicalRepoError),
    #[error(transparent)]
    Store(#[from] loopflow_storage::StoreError),
}

impl WorkContextWalk {
    pub fn load(request: &WorkContextRequest<'_>) -> Result<Self, WorkContextError> {
        let checkout_root = request.checkout.map(Path::to_path_buf);
        let database = request.home.join("loopflow.db");
        if !crate::observe::database_exists(&database)? {
            return Ok(Self {
                checkout_root,
                ..Self::default()
            });
        }
        let repository = request
            .repository
            .or(request.checkout)
            .map(crate::repository::discover)
            .transpose()?;
        let address = repository.as_ref().map(ToString::to_string);
        let store =
            SqliteStore::open_read_only(&database, crate::store::token_key::encryption_key)?;
        let stored = store.work_context_walk(
            address.as_deref(),
            request.selectors,
            request.checkout.filter(|_| request.inspect_checkout),
        )?;
        Ok(Self {
            stored,
            checkout_root,
            repository_path: repository.map(|repo| repo.as_path().to_path_buf()),
        })
    }

    pub fn personal(home: &Path) -> Result<Self, WorkContextError> {
        Self::load(&WorkContextRequest {
            checkout: None,
            repository: None,
            selectors: &[],
            home,
            inspect_checkout: false,
        })
    }

    pub fn settings_lineage(
        &self,
    ) -> impl DoubleEndedIterator<Item = &WorkSettings> + ExactSizeIterator {
        self.stored.nodes.iter().map(|node| &node.settings)
    }

    pub fn matched_work(&self) -> Option<&WorkSettings> {
        self.stored.matched_selector?;
        self.settings_lineage().next_back()
    }

    pub fn repository_work(&self) -> Option<&WorkSettings> {
        self.settings_lineage().find(|work| work.id.is_repository())
    }

    pub fn memories(&self) -> impl Iterator<Item = &MemoryEntry> {
        self.stored.nodes.iter().flat_map(|node| &node.memories)
    }

    /// Inspection can follow the stored placement. A launch uses its checkout.
    pub fn workspace_root(&self) -> Option<&Path> {
        self.stored.workspace_root.as_deref()
    }

    pub fn repo_relative_wave_path(&self) -> Option<&str> {
        self.stored
            .nodes
            .iter()
            .rev()
            .find_map(|node| node.repo_relative_path.as_deref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_store_leaves_the_checkout_and_creates_no_database() {
        let home = tempfile::tempdir().unwrap();
        let checkout = home.path().join("checkout");
        let walk = WorkContextWalk::load(&WorkContextRequest {
            checkout: Some(&checkout),
            repository: None,
            selectors: &["LOO-14"],
            home: home.path(),
            inspect_checkout: false,
        })
        .unwrap();
        assert_eq!(walk.checkout_root.as_deref(), Some(checkout.as_path()));
        assert!(walk.settings_lineage().next().is_none());
        assert!(walk.matched_work().is_none());
        assert!(walk.workspace_root().is_none());
        assert!(!home.path().join("loopflow.db").exists());
    }

    #[test]
    fn a_personal_walk_reads_the_requested_home_without_a_checkout() {
        let home = tempfile::tempdir().unwrap();
        let database = home.path().join("loopflow.db");
        drop(crate::store::opening::open_ephemeral(&database).unwrap());

        let walk = WorkContextWalk::personal(home.path()).unwrap();
        let id = &walk.settings_lineage().next().unwrap().id;
        assert_eq!(*id, loopflow_model::id::WorkId::personal_root());
        assert!(walk.repository_path.is_none());
    }
}
