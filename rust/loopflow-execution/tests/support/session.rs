//! Shared conversation fixtures for runtime and adapter checks.
use crate::store::{open_ephemeral_store, SharedStore, StorageConfig};
use crate::test_ambient::EnvGuard;

#[derive(Debug)]
pub struct SessionHome {
    pub home: tempfile::TempDir,
    _selection: EnvGuard,
    _ambient: EnvGuard,
}

impl Default for SessionHome {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionHome {
    pub fn new() -> Self {
        let ambient = EnvGuard::new();
        let home = tempfile::tempdir().unwrap();
        let selection = EnvGuard::snapshot(&["LF_HOME"]);
        std::env::set_var("LF_HOME", home.path());
        std::env::set_var("LF_BIN", std::env::current_exe().unwrap());
        Self {
            home,
            _selection: selection,
            _ambient: ambient,
        }
    }

    pub fn path(&self) -> &std::path::Path {
        self.home.path()
    }

    pub async fn store(&self) -> SharedStore {
        std::sync::Arc::new(
            open_ephemeral_store(&StorageConfig::sqlite(self.home.path().join("loopflow.db")))
                .await
                .unwrap(),
        )
    }
}
