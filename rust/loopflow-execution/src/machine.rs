//! Machine endpoint, protocol values and blocking client. No request dispatch.
pub mod client;
pub mod connection;
pub mod mobile;
pub mod schema;
pub mod ssh;
pub mod wire;

use std::path::PathBuf;

pub fn socket_path() -> anyhow::Result<PathBuf> {
    socket_path_at(&crate::store::lf_home_dir())
}

pub fn socket_path_at(home: &std::path::Path) -> anyhow::Result<PathBuf> {
    // Keep the installed endpoint stable across upgrades.
    Ok(crate::transport::private_directory_at(home)?.join("machine.sock"))
}

pub mod credentials;
pub mod files;
pub mod forward;
pub mod login;

pub mod task;
