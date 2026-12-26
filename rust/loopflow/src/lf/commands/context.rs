//! Inspect Wave memory size targets without restricting launch input.

pub use loopflow_execution::ops::session::{
    SessionResumeAction, SessionResumeExplanation, SessionResumeIntent,
};

use std::io::Read;
use std::os::fd::AsRawFd;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use serde::Serialize;

use loopflow_execution::prompt::context_budget::{
    measure_context, ContextBudgetReport, ContextBudgets,
};
use loopflow_execution::prompt::{gather_documents_with_walk, GatherSpec};
use loopflow_execution::store::RecordingGap;
use loopflow_execution::work_context::WorkContextWalk;

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ContextReport {
    checkout: std::path::PathBuf,
    wave: Option<String>,
    task: Option<String>,
    context: ContextBudgetReport,
    memory: Vec<MemoryContext>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct MemoryContext {
    id: String,
    text: String,
}

pub fn run(json: bool, work: Option<&str>) -> Result<()> {
    let report = report(&std::env::current_dir()?, work)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!(
            "Checkout: {}\nWave: {}\nTask: {}\n{}",
            report.checkout.display(),
            report.wave.as_deref().unwrap_or("none"),
            report.task.as_deref().unwrap_or("none"),
            report.context.render()
        );
    }
    Ok(())
}

/// `memory.budget`: the size targets and use of the Work selected in `directory`.
pub fn report(directory: &std::path::Path, work: Option<&str>) -> Result<ContextReport> {
    let invoking = loopflow_execution::repo::require_repo_root(directory, "lf memory budget")?;
    let home = loopflow_execution::store::lf_home_dir();
    let walk = if let Some(work) = work {
        let walk = WorkContextWalk::load(Some(&invoking), &[work], &home)?;
        anyhow::ensure!(
            walk.matched_work().is_some(),
            "unknown Work {work:?} in this repository"
        );
        walk
    } else {
        let declared = if loopflow_execution::journal::request::active() {
            None
        } else {
            std::env::var(loopflow_execution::ops::WORK_DECLARATION_ENV).ok()
        };
        let declared = declared
            .as_deref()
            .map(loopflow_execution::ops::WorkSelection::parse)
            .transpose()?;
        let ambient = loopflow_execution::work::wave::context::ambient_wave_id();
        let selector = declared
            .and_then(|selection| selection.task.or(selection.wave))
            .or_else(|| ambient.as_ref().map(|id| id.as_str()));
        WorkContextWalk::for_checkout(&invoking, selector.as_slice(), &home)?
    };
    let repo = walk.workspace_root().unwrap_or(&invoking).to_path_buf();
    let wave = walk.repo_relative_wave_path().map(str::to_owned);
    let task = walk
        .settings_lineage()
        .next_back()
        .filter(|work| {
            !work.is_repository()
                && work.short_name.is_none()
                && work.id != loopflow_model::id::WorkId::personal_root()
        })
        .map(|work| work.id.to_string());
    let budgets = ContextBudgets::load(&repo, &walk, &home)?;
    // Size targets concern authored memory, not a prospective launch.
    let docs = gather_documents_with_walk(
        &GatherSpec {
            repo_root: repo.clone(),
            ..Default::default()
        },
        &walk,
    )?;
    let report = ContextReport {
        checkout: repo,
        wave,
        task,
        context: measure_context(&docs, budgets),
        memory: docs
            .into_iter()
            .filter(|doc| doc.source == loopflow_execution::prompt::DocumentSource::WorkMemory)
            .map(|doc| MemoryContext {
                id: doc.path,
                text: doc.content,
            })
            .collect(),
    };
    Ok(report)
}

/// Explain stored identity without creating a repository plan or preparing Work.
pub fn explain(
    wave: Option<&str>,
    task: Option<&str>,
    session: Option<&str>,
) -> Result<loopflow_execution::ops::context::ContextExplanation> {
    explain_in(&std::env::current_dir()?, wave, task, session)
}

/// [`explain`] as if run in `cwd`.
pub fn explain_in(
    cwd: &std::path::Path,
    wave: Option<&str>,
    task: Option<&str>,
    session: Option<&str>,
) -> Result<loopflow_execution::ops::context::ContextExplanation> {
    anyhow::ensure!(
        !((wave.is_some() || task.is_some()) && session.is_some()),
        "select Work or a Session, not both"
    );
    Ok(loopflow_execution::runtime::block_on(async {
        use loopflow_execution::ops::context::ContextExplanation;
        match read_registry() {
            Ok(store) => {
                loopflow_execution::ops::context::explain_context(
                    &store,
                    cwd,
                    loopflow_execution::ops::WorkSelection { task, wave },
                    session,
                )
                .await
            }
            Err(error) => ContextExplanation::unavailable(error),
        }
    }))
}

/// Read invocation effects and missing evidence using the same read-only registry.
pub fn explain_task_run(
    task: Option<&str>,
    options: &loopflow_execution::ops::task::TaskProcessOptions,
    mode: loopflow_execution::ops::task::TaskRunMode,
) -> Result<loopflow_execution::ops::task::TaskRunExplanation> {
    let cwd = std::env::current_dir()?;
    Ok(loopflow_execution::runtime::block_on(async {
        match read_registry() {
            Ok(store) => {
                loopflow_execution::ops::task::explain_task_run(
                    &store,
                    &cwd,
                    loopflow_execution::ops::WorkSelection {
                        task,
                        wave: options.wave.as_deref(),
                    },
                    options,
                    mode,
                    crate::lf::navigation::command_merges,
                )
                .await
            }
            Err(error) => loopflow_execution::ops::task::TaskRunExplanation {
                resolution: loopflow_execution::ops::context::ContextExplanation::unavailable(
                    &error,
                ),
                action: None,
                impediments: Vec::new(),
                unavailable: vec![error.to_string()],
            },
        }
    }))
}

fn read_registry() -> Result<loopflow_execution::store::SharedStore> {
    loopflow_execution::store::read_existing_registry()
        .map_err(|error| anyhow!("Local registry unavailable: {error}"))?
        .map(std::sync::Arc::new)
        .ok_or_else(|| anyhow!("Local registry is absent"))
}

/// Explain resume without admitting a provider conversation or acquiring its client.
pub fn explain_session_resume(
    target: loopflow_execution::ops::session::SessionTarget<'_>,
    fork: bool,
    prepare_only: bool,
) -> Result<SessionResumeExplanation> {
    let cwd = std::env::current_dir()?;
    Ok(loopflow_execution::runtime::block_on(async {
        match read_registry() {
            Ok(store) => {
                loopflow_execution::ops::session::explain_resume(
                    &store,
                    &cwd,
                    target,
                    fork,
                    prepare_only,
                )
                .await
            }
            Err(error) => SessionResumeExplanation::unavailable(error),
        }
    }))
}

/// Read planning intent without importing, saving, or synchronizing a record.
pub fn explain_task_planning(
    task: Option<&str>,
    wave: Option<&str>,
    request: &loopflow_execution::ops::task::TaskPlanningRequest<'_>,
) -> Result<loopflow_execution::ops::task::TaskPlanningExplanation> {
    let cwd = std::env::current_dir()?;
    Ok(loopflow_execution::runtime::block_on(async {
        match read_registry() {
            Ok(store) => {
                loopflow_execution::ops::task::explain_task_planning(
                    &store,
                    &cwd,
                    loopflow_execution::ops::WorkSelection { task, wave },
                    request,
                )
                .await
            }
            Err(error) => {
                loopflow_execution::ops::task::TaskPlanningExplanation::unavailable(error)
            }
        }
    }))
}

/// Inspect checkout preparation without acquiring a lease or fetching refs.
pub fn explain_task_checkout(
    task: Option<&str>,
    options: &loopflow_execution::ops::task::TaskProcessOptions,
) -> Result<loopflow_execution::ops::task::TaskCheckoutExplanation> {
    let cwd = std::env::current_dir()?;
    Ok(loopflow_execution::runtime::block_on(async {
        match read_registry() {
            Ok(store) => {
                loopflow_execution::ops::task::explain_task_checkout(
                    &store,
                    &cwd,
                    loopflow_execution::ops::WorkSelection {
                        task,
                        wave: options.wave.as_deref(),
                    },
                    options,
                )
                .await
            }
            Err(error) => {
                loopflow_execution::ops::task::TaskCheckoutExplanation::unavailable(error)
            }
        }
    }))
}

/// Provider callbacks use launch-owned authority rather than the current client.
/// Chats and work launches report turn boundaries to the Machine server.
/// Every launch reads its own news from the
/// store, in this process: the Session's unread steers and what changed on its
/// Tasks. The context block comes from checkout files and work memory.
/// `harness` names the provider whose hook this is; it reads the callback and
/// shapes the reply. A hook that names none sends Claude's shape.
pub fn emit_block(
    delivery: Option<&std::path::Path>,
    moment: loopflow_execution::context_block::ContextMoment,
    harness: Option<loopflow_harness::HarnessKind>,
) -> Result<()> {
    use crate::server::wire::BoundaryMoment;
    use loopflow_execution::context_block::{reported_thread_path, ContextMoment};
    use loopflow_execution::harness::HookCallback;
    let kind = harness.unwrap_or(loopflow_harness::HarnessKind::Claude);
    let harness = loopflow_execution::harness::launcher(kind);
    let raw = read_callback()?;
    let thread_file = delivery_path(delivery, &raw)
        .ok()
        .map(|path| reported_thread_path(&path));
    let callback = harness.hook_callback(raw, moment, thread_file.as_deref());
    let Some(HookCallback {
        moment,
        payload: mut input,
        prompt,
    }) = callback
    else {
        return Ok(());
    };
    let (path, delivery) = load_delivery(delivery, &input)?;
    let boundary = match moment {
        ContextMoment::Start => Some(BoundaryMoment::Start),
        ContextMoment::Compact => Some(BoundaryMoment::Compact),
        ContextMoment::Tool => Some(BoundaryMoment::Tool),
        ContextMoment::Stop => Some(BoundaryMoment::Stop),
        ContextMoment::Steer => None,
    };
    let read_adapter = |name: &str| -> Result<Option<loopflow_execution::steer::SteerAdapter>> {
        Ok(std::env::var(name)
            .ok()
            .map(|value| serde_json::from_str(&value))
            .transpose()?)
    };
    // The capability of a reporting launch, or one that only reads from the store.
    let reporting = read_adapter(loopflow_execution::steer::PROVIDER_CONTEXT_ENV)?;
    let adapter = match reporting.clone() {
        Some(reporting) => Some(reporting),
        None => read_adapter(loopflow_execution::steer::BARE_STEER_ENV)?,
    };
    let seen = std::env::var_os(loopflow_execution::steer::STEER_SEEN_ENV)
        .map(std::path::PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty());
    let missing_marker = seen
        .as_ref()
        .map(|path| path.with_added_extension("checkout-missing"));
    let seen = seen.filter(|_| {
        adapter.is_some() && matches!(moment, ContextMoment::Tool | ContextMoment::Steer)
    });
    // A conversation lf did not start (a Codex app-server thread) has no
    // provider context; only its turn end reports, to refresh planning.
    if prompt {
        input["opening_prompt"] = true.into();
    }
    let answered = match boundary {
        Some(boundary) if reporting.is_some() || boundary == BoundaryMoment::Stop => {
            ask_server(&path, &delivery.home, boundary, reporting.as_ref(), &input)
        }
        _ => false,
    };
    if moment == ContextMoment::Stop {
        return Ok(());
    }
    // An answering server may have followed a moved checkout.
    let delivery = match answered {
        true => loopflow_execution::context_block::ContextDelivery::load(&path)?,
        false => delivery,
    };
    // Keep trusted hook declarations independent of the launch directory.
    // Mark the check before reading news so a concurrent steer is newer.
    if let Some(seen) = &seen {
        if let Some(parent) = seen.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(seen, format!("{}\n", delivery.repo.display()))?;
    }
    let news = match (&adapter, input["session_id"].as_str()) {
        (Some(adapter), Some(thread)) => {
            read_news(&delivery, adapter, thread, &input, !answered, prompt)
        }
        _ => Ok(News::default()),
    }
    .unwrap_or_else(|error| {
        tracing::warn!(error = %format!("{error:#}"), "steers unread at this boundary; the next one asks again");
        News { again: true, ..News::default() }
    });
    // More may wait behind the steers just claimed, and a store that did not
    // answer delivered none: the next tool boundary asks again.
    if let Some(seen) = seen.filter(|_| news.again) {
        let _ = std::fs::remove_file(seen);
    }
    let steers = news.steers.as_ref().map(|(_, steers)| steers);
    let prefix = steers.map_or("", |steers| steers.text.as_str());
    let event = input["hook_event_name"].as_str().unwrap_or("SessionStart");
    let notice = delivery.missing_checkout_notice();
    if let (None, Some(marker)) = (&notice, &missing_marker) {
        let _ = std::fs::remove_file(marker);
    }
    let channel = harness.steer_channel();
    let block = match moment {
        ContextMoment::Start | ContextMoment::Compact => Some(delivery.block_with_prefix(
            moment,
            if channel == loopflow_execution::trace::ContextChannel::System {
                prefix
            } else {
                ""
            },
        )?),
        _ => None,
    };
    // Start and compact already carry the notice in the rendered block.
    let repeat = moment == ContextMoment::Tool || event == "UserPromptSubmit";
    let additional = notice
        .as_ref()
        .filter(|_| {
            block.is_none()
                && (repeat || !missing_marker.as_ref().is_some_and(|path| path.exists()))
        })
        .map(|notice| format!("{notice}{prefix}"));
    let prefix = additional.as_deref().unwrap_or(prefix);
    if block.is_none() && prefix.is_empty() {
        return Ok(());
    }
    let output = harness.hook_reply(
        event,
        block.as_ref().map(|block| block.text.as_str()),
        prefix,
    );
    write_output(format!("{output}\n").as_bytes())?;
    if let (Some(_), Some(marker)) = (notice, missing_marker) {
        let _ = loopflow_storage::steer_markers::touch(&marker);
    }
    if let (ContextMoment::Start, Some(block)) = (moment, block) {
        if let Err(error) = loopflow_execution::session_record::record_start_hook(&delivery, || {
            block.submitted(steers, channel)
        }) {
            tracing::warn!(%error, "start hook context was not recorded");
        }
    }
    // Printed first: a hook that dies between the two leaves a claim that
    // lapses, and a steer that arrives twice beats one that never arrives.
    if let (Some(adapter), Some((store, steers))) = (&adapter, &news.steers) {
        loopflow_execution::steer::delivered(store, &adapter.session, steers);
    }
    Ok(())
}

/// What a boundary brings its conversation from the store.
#[derive(Default)]
struct News {
    steers: Option<(
        loopflow_storage::sqlite::SqliteStore,
        loopflow_execution::steer::ClaimedSteers,
    )>,
    /// Whether the next tool boundary should read again.
    again: bool,
}

/// Claim the Session's unread steers for the conversation `thread`, after
/// writing what changed on its Tasks as steers. `unrecorded`: no server
/// recorded this boundary, so a provider start selects its conversation here.
fn read_news(
    delivery: &loopflow_execution::context_block::ContextDelivery,
    adapter: &loopflow_execution::steer::SteerAdapter,
    thread: &str,
    input: &serde_json::Value,
    unrecorded: bool,
    prompt: bool,
) -> Result<News> {
    use loopflow_execution::steer::NativeBoundary;
    let path = loopflow_execution::store::default_db_path();
    anyhow::ensure!(path.exists(), "Machine registry is absent");
    let store = loopflow_execution::store::open_sqlite(&path)?;
    let event = input["hook_event_name"].as_str().unwrap_or("SessionStart");
    let boundary = match event {
        "SessionStart" => NativeBoundary::Select {
            source: input["source"].as_str().unwrap_or("startup"),
        },
        // Fires for subagents too, so it only fills a missing selection.
        _ => NativeBoundary::Activate { source: event },
    };
    if unrecorded && matches!(boundary, NativeBoundary::Select { .. }) {
        store.with_provider_context(adapter, thread, boundary, || Ok(()))?;
    }
    // The prompt hook or the extension's first in-turn read confirms the
    // provider took its launch input. A SessionStart alone cannot do so.
    let opening = (prompt
        || matches!(
            event,
            "UserPromptSubmit" | "PiSteer" | "OpenCodeMessagesTransform"
        ))
    .then(|| std::env::var(loopflow_execution::steer::LAUNCH_STEERS_ENV).ok())
    .flatten();
    let started =
        opening.is_none() && matches!(boundary, NativeBoundary::Select { source: "startup" });
    let task_start = started
        && matches!(
            store.primary_scope(&adapter.session)?,
            Some(loopflow_storage::session::PrimaryScope::Task(_))
        );
    if let Err(error) = loopflow_execution::harness::task_updates::write(&store, &adapter.session)
        .and_then(|()| match started && !task_start {
            true => store.baseline_task_updates(&adapter.session),
            false => Ok(()),
        })
    {
        tracing::warn!(session = adapter.session, %error, "Task updates unwritten at this boundary");
    }
    // A Task opening with a fresh prompt can take its saved steers here.
    // A resume without an opening prompt leaves them to the idle wake, or
    // to the next boundary if the server cannot reach it.
    if !unrecorded
        && !prompt
        && !task_start
        && matches!(boundary, NativeBoundary::Select { .. })
        && loopflow_execution::steer::is_idle_reachable(&store, adapter)?
    {
        return Ok(News::default());
    }
    if let Some(ids) = opening {
        let ids: Vec<loopflow_model::id::SteerId> = serde_json::from_str(&ids)?;
        store.with_provider_context(adapter, thread, boundary, || {
            store.deliver_session_steers(&adapter.session, &ids)?;
            if prompt {
                store.record_woken(adapter)?;
            }
            Ok(())
        })?;
    }
    let steers =
        loopflow_execution::steer::claim(&store, &delivery.repo, adapter, thread, boundary)?;
    Ok(News {
        again: steers.is_some(),
        steers: steers.map(|steers| (store, steers)),
    })
}

/// One `session.boundary` request; false when the server did not answer,
/// which is a recording gap and never a failed turn.
fn ask_server(
    delivery: &std::path::Path,
    home: &std::path::Path,
    moment: crate::server::wire::BoundaryMoment,
    adapter: Option<&loopflow_execution::steer::SteerAdapter>,
    input: &serde_json::Value,
) -> bool {
    use crate::server::wire::{BoundaryGap, SessionBoundary};
    // Only a Session lf recorded has history to hold a gap; the server refuses
    // an adapter's callback that names no conversation.
    let mut gap = match (adapter, input["session_id"].as_str()) {
        (Some(_), Some(thread)) => recording_gap(home, thread),
        _ => RecordingGap::default(),
    };
    let boundary = SessionBoundary {
        moment,
        delivery: delivery.to_owned(),
        adapter: adapter.cloned(),
        callback: input.clone(),
        gap: gap.span().map(|span| BoundaryGap {
            first: span.first_miss,
            last: span.last_miss,
        }),
        printed: Vec::new(),
        inbox: adapter
            .and_then(|_| claude_inbox())
            .map(loopflow_execution::steer::Inbox::Claude),
    };
    match loopflow_execution::machine::client::report_boundary(boundary) {
        Ok(()) => {
            gap.recovered();
            true
        }
        Err(error) => {
            gap.note("session boundary", &format!("{error:#}"));
            false
        }
    }
}

/// The key the Claude conversation running this hook publishes for peers of
/// its cross-session inbox, `sessions/<pid>.<sha256 of socket>.key` in its
/// configuration directory, for the socket Claude names in its children's
/// environment.
fn claude_inbox() -> Option<std::path::PathBuf> {
    use sha2::{Digest, Sha256};
    let socket = std::path::PathBuf::from(std::env::var_os("CLAUDE_CODE_MESSAGING_SOCKET")?);
    let config = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| std::path::Path::new(&home).join(".claude"))
        })?;
    let suffix = format!(
        ".{}.key",
        hex::encode(Sha256::digest(socket.as_os_str().as_encoded_bytes()))
    );
    std::fs::read_dir(config.join("sessions"))
        .ok()?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .find(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(&suffix))
        })
}

/// Every hook is a fresh process, so the native conversation keeps its open gap
/// beside its delivery file.
fn recording_gap(home: &std::path::Path, thread: &str) -> RecordingGap {
    RecordingGap::marked(
        loopflow_execution::context_block::native_delivery_path(home, thread)
            .with_extension("store-gap"),
    )
}

fn read_callback() -> Result<serde_json::Value> {
    let mut input = String::new();
    std::io::stdin()
        .take(1_048_577)
        .read_to_string(&mut input)?;
    anyhow::ensure!(
        input.len() <= 1_048_576,
        "Context callback exceeds input limit"
    );
    Ok(if input.trim().is_empty() {
        serde_json::json!({})
    } else {
        serde_json::from_str(&input)?
    })
}

/// The delivery file a callback names, and what it holds.
fn load_delivery(
    path: Option<&std::path::Path>,
    input: &serde_json::Value,
) -> Result<(
    std::path::PathBuf,
    loopflow_execution::context_block::ContextDelivery,
)> {
    let path = delivery_path(path, input)?;
    let delivery = loopflow_execution::context_block::ContextDelivery::load(&path)?;
    Ok((path, delivery))
}

/// The delivery file a callback names.
fn delivery_path(
    path: Option<&std::path::Path>,
    input: &serde_json::Value,
) -> Result<std::path::PathBuf> {
    // A Codex conversation's own binding wins over its app-server's launch
    // file, which a conversation started there later falls back to.
    path.map(std::path::Path::to_path_buf)
        .or_else(|| {
            input["session_id"]
                .as_str()
                .map(|session| {
                    loopflow_execution::context_block::native_delivery_path(
                        &loopflow_execution::store::lf_home_dir(),
                        session,
                    )
                })
                .filter(|path| path.exists())
        })
        .or_else(|| {
            std::env::var_os(loopflow_execution::context_block::CONTEXT_DELIVERY_ENV)
                .map(Into::into)
        })
        .ok_or_else(|| {
            anyhow::anyhow!("Provider callback has no launch context or native session binding")
        })
}

/// A stalled provider cannot retain the takeover fence through an unread pipe.
fn write_output(mut bytes: &[u8]) -> std::io::Result<()> {
    let stdout = std::io::stdout().lock();
    let fd = stdout.as_raw_fd();
    // SAFETY: stdout owns this live descriptor for the whole call.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: preserve all original flags; only enable nonblocking writes.
    if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let result = (|| {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !bytes.is_empty() {
            // SAFETY: bytes is readable for its full length and stdout keeps fd live.
            let written = unsafe { libc::write(fd, bytes.as_ptr().cast(), bytes.len()) };
            let written = if written < 0 {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(written as usize)
            };
            match written {
                Ok(0) => return Err(std::io::ErrorKind::WriteZero.into()),
                Ok(written) => bytes = &bytes[written..],
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::TimedOut,
                            "Provider context output timed out; emission is uncertain",
                        ));
                    }
                    let mut poll = libc::pollfd {
                        fd,
                        events: libc::POLLOUT,
                        revents: 0,
                    };
                    // SAFETY: one initialized pollfd; the timeout is at most two seconds.
                    if unsafe { libc::poll(&mut poll, 1, remaining.as_millis() as i32) } < 0 {
                        let error = std::io::Error::last_os_error();
                        if error.kind() != std::io::ErrorKind::Interrupted {
                            return Err(error);
                        }
                    }
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    })();
    // SAFETY: stdout remains locked and the original descriptor is still live.
    let restored = unsafe { libc::fcntl(fd, libc::F_SETFL, flags) };
    if restored < 0 {
        return Err(std::io::Error::last_os_error());
    }
    result
}

#[cfg(test)]
mod tests {
    use super::{load_delivery, read_news};
    use loopflow_execution::context_block::{ContextDelivery, ContextMoment};

    #[test]
    fn missing_and_invalid_delivery_name_the_source_without_printing_contents() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("delivery.json");
        let error = load_delivery(Some(&path), &serde_json::json!({}))
            .unwrap_err()
            .to_string();
        assert!(error.contains(&path.display().to_string()));
        assert!(error.contains("Read provider context delivery"));
        assert!(error.contains("reconnect"));
        std::fs::write(&path, "PRIVATE_MALFORMED_CONTENT").unwrap();
        let error = load_delivery(Some(&path), &serde_json::json!({}))
            .unwrap_err()
            .to_string();
        assert!(error.contains(&path.display().to_string()));
        assert!(error.contains("Decode provider context delivery"));
        assert!(!error.contains("PRIVATE_MALFORMED_CONTENT"));
    }

    #[test]
    fn callbacks_select_exact_session_after_other_tasks_and_resume() {
        let _lock = loopflow_execution::journal::test_env_lock();
        let _env = crate::test_ambient::EnvGuard::clear(&["LF_CONTEXT_DELIVERY", "LF_HOME"]);
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("LF_HOME", home.path());
        let repos = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        let mut contexts = Vec::new();
        for (index, repo) in repos.iter().enumerate() {
            let skill = repo.path().join("skill.md");
            std::fs::write(&skill, format!("SESSION_{index}_SKILL")).unwrap();
            let context = ContextDelivery {
                capture_key: None,
                identity: None,
                repository: None,
                repo: repo.path().to_owned(),
                home: home.path().to_owned(),
                wave: None,
                skill_file: Some(skill),
                submitted_docs: None,
                references: Vec::new(),
            };
            context
                .bind_codex_session(&format!("thread-{index}"))
                .unwrap();
            contexts.push(context);
        }
        // Native launches retain independent files even when another Task has
        // launched since. Resume restores that Session's environment from capture.
        let paths: Vec<_> = contexts
            .iter()
            .map(|context| context.save_for_launch().unwrap())
            .collect();
        for index in [0, 1, 0] {
            std::env::set_var("LF_CONTEXT_DELIVERY", &paths[index]);
            let restored = load_delivery(None, &serde_json::json!({})).unwrap().1;
            assert_eq!(restored, contexts[index]);
            let compact = restored.block(ContextMoment::Compact).unwrap().text;
            assert!(compact.contains(&format!("SESSION_{index}_SKILL")));
            assert!(!compact.contains(&format!("SESSION_{}_SKILL", 1 - index)));
        }
        std::env::remove_var("LF_CONTEXT_DELIVERY");
        for index in [0, 1, 0] {
            let input = serde_json::json!({"session_id":format!("thread-{index}")});
            let restored = load_delivery(None, &input).unwrap().1;
            assert_eq!(restored, contexts[index]);
            let compact = restored.block(ContextMoment::Compact).unwrap().text;
            assert!(compact.contains(&format!("SESSION_{index}_SKILL")));
            assert!(!compact.contains(&format!("SESSION_{}_SKILL", 1 - index)));
        }
        assert!(load_delivery(None, &serde_json::json!({"session_id":"unbound"})).is_err());
        assert!(load_delivery(None, &serde_json::json!({})).is_err());
        // Resume refreshes only the chosen native conversation's binding.
        contexts[0].wave = Some("resumed".into());
        contexts[0].bind_codex_session("thread-0").unwrap();
        for index in [0, 1] {
            let restored = load_delivery(
                None,
                &serde_json::json!({"session_id":format!("thread-{index}")}),
            )
            .unwrap()
            .1;
            assert_eq!(restored, contexts[index]);
        }
    }

    /// A reopened work session's start leaves its waiting steer to the wake,
    /// which runs it as a turn; a start no server recorded, a chat's, reads it.
    #[test]
    fn a_wakeable_start_leaves_waiting_steers_to_the_wake() {
        use loopflow_execution::process::attachment;
        let _lock = loopflow_execution::journal::test_env_lock();
        let _env = crate::test_ambient::EnvGuard::clear(&["LF_HOME"]);
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("LF_HOME", home.path());
        let store = loopflow_execution::store::opening::open_ephemeral(
            &loopflow_execution::store::default_db_path(),
        )
        .unwrap();
        store.test_session(
            "session",
            &loopflow_execution::session_record::new_artifact_key(),
        );
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE agent_sessions SET provider='opencode' WHERE id='session'",
                [],
            )
            .unwrap();
        let process = store.test_lf_process();
        let claim =
            attachment::claim_session_attachment(&store, "session", None, &process).unwrap();
        store
            .record_agent_process_identity("session", &claim, std::process::id(), 1)
            .unwrap();
        let adapter = store.reserve_steer_adapter("session", &claim).unwrap();
        store
            .with_provider_context(
                &adapter,
                "native",
                loopflow_execution::steer::NativeBoundary::Activate { source: "startup" },
                || Ok(()),
            )
            .unwrap();
        store
            .record_agent_inbox(
                &adapter,
                &loopflow_execution::steer::Inbox::Socket("/tmp/lf-wake-fixture/s".into()),
            )
            .unwrap();
        assert!(store.record_first_boundary(&adapter).unwrap());
        store
            .save_session_steer(
                "session",
                "Fixture author",
                "WAITING",
                loopflow_storage::steer::SteerDeliveryMode::Immediate,
            )
            .unwrap();
        let delivery = ContextDelivery {
            capture_key: None,
            identity: None,
            repository: None,
            repo: home.path().to_owned(),
            home: home.path().to_owned(),
            wave: None,
            skill_file: None,
            submitted_docs: None,
            references: Vec::new(),
        };
        let start = serde_json::json!({"session_id":"native","hook_event_name":"SessionStart","source":"resume"});
        let recorded = read_news(&delivery, &adapter, "native", &start, false, false).unwrap();
        assert!(recorded.steers.is_none());
        let opening_prompt = read_news(&delivery, &adapter, "native", &start, false, true).unwrap();
        assert!(opening_prompt.steers.unwrap().1.text.contains("WAITING"));
        store
            .save_session_steer(
                "session",
                "Fixture author",
                "FOR_CHAT",
                loopflow_storage::steer::SteerDeliveryMode::Immediate,
            )
            .unwrap();
        let chat = read_news(&delivery, &adapter, "native", &start, true, false).unwrap();
        assert!(chat.steers.unwrap().1.text.contains("FOR_CHAT"));
    }

    #[test]
    fn an_opening_steer_is_confirmed_even_after_its_claim_was_removed() {
        use loopflow_execution::process::attachment;
        use loopflow_execution::steer::LAUNCH_STEERS_ENV;

        let _lock = loopflow_execution::journal::test_env_lock();
        let _env = crate::test_ambient::EnvGuard::clear(&["LF_HOME", LAUNCH_STEERS_ENV]);
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("LF_HOME", home.path());
        let store = loopflow_execution::store::opening::open_ephemeral(
            &loopflow_execution::store::default_db_path(),
        )
        .unwrap();
        let session = "session";
        store.test_session(
            session,
            &loopflow_execution::session_record::new_artifact_key(),
        );
        let process = store.test_lf_process();
        let claim = attachment::claim_session_attachment(&store, session, None, &process).unwrap();
        store
            .record_agent_process_identity(session, &claim, std::process::id(), 1)
            .unwrap();
        let adapter = store.reserve_steer_adapter(session, &claim).unwrap();
        let steer = store
            .save_session_steer(
                session,
                "Fixture",
                "Open with this",
                loopflow_storage::steer::SteerDeliveryMode::Immediate,
            )
            .unwrap();
        let (_, _, claimed_at) = store.claim_launch_steers(&adapter, false).unwrap();
        let ids = [steer.id];
        store
            .release_launch_steers(session, &ids, claimed_at)
            .unwrap();
        assert!(store.has_undelivered_steers(session).unwrap());
        store
            .record_wake_failure(&adapter, "an earlier start failed")
            .unwrap();
        std::env::set_var(LAUNCH_STEERS_ENV, serde_json::to_string(&ids).unwrap());

        let delivery = ContextDelivery {
            capture_key: None,
            identity: None,
            repository: None,
            repo: home.path().to_owned(),
            home: home.path().to_owned(),
            wave: None,
            skill_file: None,
            submitted_docs: None,
            references: Vec::new(),
        };
        let start = serde_json::json!({"session_id":"native","hook_event_name":"SessionStart"});
        let news = read_news(&delivery, &adapter, "native", &start, true, true).unwrap();

        assert!(
            news.steers.is_none(),
            "the opening prompt already carries this steer"
        );
        let reader = store.session_steer_waiter(session).unwrap();
        assert_eq!(reader.start_failure, None);
        let page = store.session_steers(session, 0, 1).unwrap();
        assert_eq!(page.pending, 0);
        assert!(page.items[0].delivered_at.is_some());
    }
}
