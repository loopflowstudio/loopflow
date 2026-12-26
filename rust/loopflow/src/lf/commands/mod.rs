pub mod activity;
pub mod binaries;
pub mod bind_attribution;
pub mod ci;
pub mod config;
pub mod context;
pub mod context_cost;
pub mod docs;
pub mod doctor;
pub mod graph;
pub mod graph_inventory;
pub mod history;
pub mod history_transcript;
pub mod install;
pub mod linear_requests;
pub mod list;
pub mod machine;
mod machine_credentials;
pub mod memory;
pub mod mutation;
pub mod open;
pub mod ops;
pub mod page;
pub mod read;
pub mod rental;
pub mod replay;
pub mod repo_reconcile;
pub mod run;
pub mod run_target;
pub mod screens;
pub mod server;
pub mod session;
pub mod session_history;
mod session_transcript;
pub mod setting;
pub mod ssh;
pub mod target;
pub mod tracker;

pub mod survival;
pub mod task_create;
pub mod task_diff;
pub mod task_row;
pub mod usage;
pub mod waves;
pub mod work;
pub(crate) mod work_catalog;
pub mod work_route;
pub mod write;

/// A Work subtree, or a released read that still supplies its old filters.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct WorkFilter<'a> {
    pub work: Option<&'a str>,
    pub current_repository: bool,
    pub wave: Option<&'a str>,
    pub project: Option<&'a str>,
    pub task: Option<&'a str>,
}
