//! Start a Session in its Machine's holder. The launch lock covers workspace
//! admission, attachment claim and transfer to the provider.

use std::collections::BTreeMap;
use std::sync::Arc;

use anyhow::{Context, Result};
use loopflow_execution::harness::native_session;
use loopflow_execution::harness::provider_launch::LaunchContext;
use loopflow_execution::harness::LaunchKind;
use loopflow_execution::ops::human_session::{self, HeldInput};
use loopflow_execution::steer::{self, ClaimedSteers, SteerAdapter};
use loopflow_execution::transport::registry::{CycleReadiness, KeptTerminal, Registry};
use loopflow_model::id::{LfSessionId, TerminalId};
use loopflow_storage::sqlite::SqliteStore;
use std::path::Path;

#[derive(Debug)]
pub(super) struct Start {
    pub session: LfSessionId,
    pub request: String,
    pub rows: u16,
    pub cols: u16,
    pub agent: Option<String>,
    pub env: Option<Vec<(String, String)>>,
    pub placement: Option<String>,
}

impl Start {
    pub fn new(session: LfSessionId, request: String) -> Self {
        Self {
            session,
            request,
            rows: 0,
            cols: 0,
            agent: None,
            env: None,
            placement: None,
        }
    }
}

pub(super) fn start(
    terminals: &Registry,
    start: Start,
    progress: &(dyn Fn(String) + Sync),
) -> Result<TerminalId> {
    let _launch = human_session::lock_session_process(&start.session)?;
    start_locked(terminals, start, progress, None)
}

pub(super) fn wake(
    store: &SqliteStore,
    adapter: &SteerAdapter,
    cwd: &Path,
    terminals: &Registry,
    terminal: &TerminalId,
    pid: u32,
) -> Result<()> {
    let session = LfSessionId::from(adapter.session.as_str());
    let _launch = human_session::lock_session_process(&session)?;
    if terminals.cycle_readiness(terminal, pid)? != CycleReadiness::Ready {
        return Ok(());
    }
    let Some((steers, claimed_at)) = steer::claim_launch(store, cwd, adapter, true)? else {
        return Ok(());
    };
    let ids = steers.steers.clone();
    let result = (|| {
        let Some(kept) = terminals.end_for_wake(terminal, pid)? else {
            return Ok(false);
        };
        let request = format!(
            "{}wake:{}",
            loopflow_execution::ops::recovery::RECOVER_REQUEST,
            uuid::Uuid::new_v4()
        );
        start_locked(
            terminals,
            Start::new(session, request),
            &|_| {},
            Some((kept, steers)),
        )?;
        Ok::<_, anyhow::Error>(true)
    })();
    if !matches!(result, Ok(true))
        && result.as_ref().err().is_none_or(|error| {
            error
                .downcast_ref::<loopflow_execution::engine::Error>()
                .is_none_or(|error| {
                    error.code != loopflow_execution::engine::ErrorCode::OutcomeUnknown
                })
        })
    {
        store.release_launch_steers(&adapter.session, &ids, claimed_at)?;
    }
    match result {
        Ok(true) => store.record_start_failure(&adapter.session.as_str().into(), None)?,
        Ok(false) => {}
        Err(error) => {
            store.record_wake_failure(adapter, &format!("{error:#}"))?;
            return Err(error);
        }
    }
    Ok(())
}

fn start_locked(
    terminals: &Registry,
    start: Start,
    progress: &(dyn Fn(String) + Sync),
    wake: Option<(KeptTerminal, ClaimedSteers)>,
) -> Result<TerminalId> {
    if let Some(terminal) = terminals.started_session(&start.session, &start.request) {
        return Ok(terminal);
    }
    if let Some(terminal) = terminals.pending_terminal(&start.session, None) {
        return Err(loopflow_execution::transport::registry::waiting(&terminal).into());
    }
    let (kept, steers) = wake.unzip();
    let store = Arc::new(
        loopflow_execution::runtime::block_on(loopflow_execution::store::open_existing_store())?
            .context("Machine registry is unavailable")?,
    );
    let snapshot = store.sqlite.session(&start.session)?.ok_or_else(|| {
        loopflow_execution::engine::Error::new(
            loopflow_execution::engine::ErrorCode::NotFound,
            "Session is unavailable",
        )
    })?;
    let settings = crate::lf::Cli {
        agent: start.agent.clone(),
        ..Default::default()
    }
    .setting_values()?;
    let _settings = loopflow_execution::config::settings::select_invocation(settings);
    if kept.is_none() && human_session::handoff_agent(&snapshot).is_none() {
        if let Some(terminal) = store.sqlite.session_terminal(&start.session)? {
            if terminals.session_terminal_for(&start.session, Some(&terminal))
                == Some(terminal.clone())
            {
                return Ok(terminal);
            }
        }
    }
    let mut env: BTreeMap<_, _> = match start.env {
        Some(env) => env.into_iter().collect(),
        None => std::env::vars_os()
            .filter_map(|(name, value)| {
                let name = name.into_string().ok()?;
                (!name.starts_with("LF_")).then_some((name, value.into_string().ok()?))
            })
            .collect(),
    };
    let machine = loopflow_execution::os_process::execution_context()?;
    env.insert("LF_HOME".into(), machine.lf_home.display().to_string());
    env.insert("LF_BIN".into(), machine.lf_bin.display().to_string());
    loopflow_execution::transport::registry::held_environment(&mut env);
    let input = loopflow_execution::runtime::block_on(human_session::prepare_held_input(
        &store,
        snapshot,
        &start.request,
        start.agent.as_deref(),
        &env,
        progress,
    ));
    let started = input.and_then(|input| {
        terminals.start_session(
            &start.session,
            kept,
            start.request,
            start.rows,
            start.cols,
            start.placement,
            |terminal, directory| {
                let (session, mut config, thread, capture) = match input {
                    HeldInput::Fresh(session) => {
                        let work = human_session::work_selector(&session).and_then(|selector| {
                            loopflow_execution::runtime::block_on(
                                loopflow_execution::ops::resolve_work_binding(
                                    &store,
                                    &session.cwd,
                                    &selector,
                                ),
                            )
                            .ok()
                        });
                        let config = loopflow_execution::agent::resolve_session_config(
                            &session,
                            serde_yaml_ng::Value::Null,
                            None,
                        )?;
                        let (config, capture) = crate::lf::commands::run::prepare_held_first_turn(
                            &session,
                            work.as_ref(),
                            human_session::first_turn(session.request.as_deref()),
                            config.agent.to_string(),
                        )?;
                        (session, config, None, Some(capture))
                    }
                    HeldInput::Resume(session, thread) => {
                        let config = native_session::resume_config(
                            &store.sqlite,
                            &session,
                            thread.as_ref(),
                            LaunchKind::WorkSession,
                        )?;
                        (
                            session,
                            config,
                            thread.map(|thread| thread.agent_session),
                            None,
                        )
                    }
                };
                if steers.is_some() {
                    config.task_prompt.clear();
                    config.skill_invocation = None;
                }
                progress(format!("Preparing {}", config.agent.harness.as_str()));
                let context = LaunchContext {
                    env,
                    cwd: session.cwd.clone(),
                    home: machine.lf_home,
                    input_directory: Some(directory.to_path_buf()),
                    steers,
                };
                native_session::prepare_held_provider(
                    &store.sqlite,
                    &session,
                    terminal,
                    config,
                    thread.as_ref(),
                    capture.as_deref(),
                    &context,
                )
            },
        )
    });
    if let Err(error) = &started {
        if let Err(record) = store
            .sqlite
            .record_start_failure(&start.session, Some(&format!("{error:#}")))
        {
            tracing::warn!(%record, session = %start.session, "could not record Session start failure");
        }
    }
    started
}
