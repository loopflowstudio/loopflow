//! Standalone transport for shared reads and commands; owns no execution.
mod answers;
pub(crate) mod boundary;
pub(crate) mod catalog;
pub mod connect;
mod continuity;
mod idle_shutdown;
mod live_tail;
mod loopback;
pub(crate) mod machines;
mod maintenance;
pub mod mobile;
mod outbox;
pub(crate) mod page_grant;
#[cfg(test)]
mod pauses;
mod peers;
pub(crate) mod plan_sync;
mod pr_resync;
mod recovery;
mod remote;
pub mod schema;
mod service;
pub(crate) mod session_runtime;
mod subscriptions;
mod ticket;
mod wake;
pub mod wire;

pub use loopflow_execution::machine::socket_path;
pub(crate) use session_runtime::HostedSessions;

/// A reader floor retires the server, never the Sessions it hosts.
fn reader_floor_unmet(error: &anyhow::Error) -> bool {
    matches!(
        error.downcast_ref::<loopflow_storage::StoreError>(),
        Some(loopflow_storage::StoreError::ReaderFloorUnmet { .. })
    )
}

fn stop_if_stale(stop: &tokio_util::sync::CancellationToken, error: &anyhow::Error) -> bool {
    if !reader_floor_unmet(error) {
        return false;
    }
    stop.cancel();
    true
}

/// Each terminal bridge holds two descriptors, and a supervisor's default soft
/// limit is low. macOS refuses a soft limit above `OPEN_MAX` even when the hard
/// limit is unlimited.
fn raise_descriptor_limit() {
    const WANTED: libc::rlim_t = 10240;
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: both calls read or write only the rlimit passed by reference.
    unsafe {
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) == 0 && limit.rlim_cur < WANTED {
            limit.rlim_cur = WANTED.min(limit.rlim_max);
            if libc::setrlimit(libc::RLIMIT_NOFILE, &limit) != 0 {
                tracing::warn!("Server could not raise its descriptor limit");
            }
        }
    }
}

pub fn run() -> anyhow::Result<()> {
    raise_descriptor_limit();
    use loopflow_execution::{installation::server, store};
    let home = store::lf_home_dir();
    let custom_home = store::custom_home_selected();
    let home_identity = store::home_identity(&home);
    if custom_home && store::home_removed(&home, home_identity) {
        server::retire_self_if_registered();
        tracing::info!(home = %home.display(), "Custom home is gone; server exiting");
        return Ok(());
    }
    let socket = socket_path()?;
    // Keep admission through the runtime shutdown too. Blocking work can have
    // been handed off by a request whose client is already disconnected.
    let _admission = server::admit(&socket)?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .max_blocking_threads(12)
        .thread_keep_alive(std::time::Duration::from_secs(2))
        .thread_stack_size(8 * 1024 * 1024)
        .thread_name("lf-server")
        .enable_all()
        .build()?;
    let _installed = loopflow_execution::runtime::install(runtime.handle().clone());
    let result = runtime.block_on(service::run(home, socket, custom_home, home_identity));
    let shutdown = match result {
        // A disconnected session may already have handed work to the blocking
        // pool. Give it what's left of the same drain budget.
        Ok(service::ShutdownReason::Terminated { deadline }) => {
            deadline.saturating_duration_since(tokio::time::Instant::now())
        }
        _ => std::time::Duration::from_secs(2),
    };
    runtime.shutdown_timeout(shutdown);
    result.map(|_| ())
}
