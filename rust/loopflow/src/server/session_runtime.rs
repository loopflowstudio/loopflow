//! Start a Session in its Machine's holder. The launch lock covers workspace
//! admission, attachment claim and transfer to the provider.

use std::sync::Arc;

use anyhow::{Context, Result};
use loopflow_execution::engine::steer::SteerDeliveryContext;
use loopflow_execution::engine::Error;
use loopflow_execution::harness::native_session;
use loopflow_execution::harness::provider_launch::LaunchContext;
use loopflow_execution::harness::LaunchKind;
use loopflow_execution::ops::session::{self, switch, SessionInput};
use loopflow_execution::steer::{self, ClaimedSteers, IdleConversation, Reach};
use loopflow_execution::store::SharedStore;
use loopflow_execution::transport::registry::{CycleReadiness, KeptTerminal, Registry};
use loopflow_model::contract::{SessionLiveTail, SessionSwitchResult};
use loopflow_model::id::{AgentProcessId, LfSessionId, TerminalId};
use loopflow_storage::sqlite::SqliteStore;

/// In-memory Session state shared by requests and subscriptions on this Machine.
#[derive(Debug, Default)]
pub(crate) struct HostedSessions {
    pub(super) terminals: Option<Arc<Registry>>,
    pub(super) stale: tokio::sync::Notify,
    pub(crate) continuity: super::continuity::SessionContinuityStore,
    pub(super) live_tail: Arc<super::live_tail::LiveTailStore>,
}

impl HostedSessions {
    pub(super) fn stop_if_stale(&self, error: &anyhow::Error) -> bool {
        if !super::reader_floor_unmet(error) {
            return false;
        }
        self.stale.notify_one();
        true
    }

    pub(crate) fn terminals(&self) -> Option<&Registry> {
        self.terminals.as_deref()
    }

    pub(crate) fn steering(&self) -> SteerDeliveryContext<'_> {
        SteerDeliveryContext::Server(self.terminals.as_deref())
    }

    pub(crate) fn read_live_tail(&self, id: &LfSessionId) -> Result<SessionLiveTail, Error> {
        self.live_tail.read(id, self.terminals.as_deref())
    }
}

#[derive(Debug)]
pub(super) struct Start {
    pub session: LfSessionId,
    pub request: String,
    pub rows: u16,
    pub cols: u16,
    pub settings: Option<String>,
    pub placement: Option<String>,
}

impl Start {
    pub fn new(session: LfSessionId, request: String) -> Self {
        Self {
            session,
            request,
            rows: 0,
            cols: 0,
            settings: None,
            placement: None,
        }
    }
}

pub(super) fn start(
    terminals: &Registry,
    start: Start,
    progress: &(dyn Fn(String) + Sync),
) -> Result<TerminalId> {
    let _launch = session::lock_session_process(&start.session)?;
    let store = open_launch_store()?;
    start_locked(&store, terminals, start, progress, None, None)
}

pub(crate) fn switch_agent(
    store: &SharedStore,
    terminals: Option<&Registry>,
    id: &LfSessionId,
    target: &loopflow_execution::config::Agent,
    confirm_restart: bool,
) -> Result<SessionSwitchResult> {
    switch::switch_agent(store, id, target, confirm_restart, |id, agent| {
        restart(store, terminals, id, agent)
    })
}

pub(super) fn apply_pending_move(
    store: &SharedStore,
    terminals: Option<&Registry>,
    id: &LfSessionId,
    ended: &AgentProcessId,
) -> Result<()> {
    switch::apply_pending_move(store, id, ended, |id, agent| {
        restart(store, terminals, id, agent)
    })
}

fn restart(
    store: &SharedStore,
    terminals: Option<&Registry>,
    id: &LfSessionId,
    agent: &str,
) -> Result<()> {
    let terminals = terminals.context("The Machine's terminal holder is unavailable")?;
    store.sqlite.check_reader_floor()?;
    let remember = || Ok(store.sqlite.record_session_move(id, agent)?);
    let kept = match store.sqlite.session_terminal(id)? {
        Some(terminal) => Some(terminals.end_for_switch(&terminal, remember)?),
        None => {
            remember()?;
            switch::stop_for_switch(&store.sqlite, id)?;
            None
        }
    };
    let mut start = Start::new(id.clone(), format!("switch:{}", uuid::Uuid::new_v4()));
    start.settings = Some(serde_yaml_ng::to_string(
        &std::collections::BTreeMap::from([("agent", agent)]),
    )?);
    start_locked(store, terminals, start, &|_| {}, kept, None)?;
    Ok(())
}

struct Wake {
    steers: ClaimedSteers,
    continuation: Option<String>,
}

/// Try a held replacement under the caller's Session launch lock. A client
/// that cannot be cycled can still take the wake through its usual endpoint.
pub(super) fn wake(
    store: &SqliteStore,
    conversation: &IdleConversation,
    terminals: &Registry,
    terminal: &TerminalId,
) -> Result<bool> {
    let IdleConversation {
        adapter,
        cwd,
        pid,
        reach,
        ..
    } = conversation;
    let session = LfSessionId::from(adapter.session.as_str());
    let Some(snapshot) = store.session(&session)? else {
        return Ok(false);
    };
    let cold = session::rollover::due(store, &snapshot, loopflow_storage::rows::now_unix())
        .inspect_err(|error| tracing::warn!(%error, %session, "could not check the held thread's age and size"))
        .unwrap_or_default();
    let restarts_to_wake = matches!(reach, Reach::Terminal(_));
    if (!restarts_to_wake && cold.is_none())
        || terminals.cycle_readiness(terminal, *pid)? != CycleReadiness::Ready
    {
        return Ok(false);
    }
    // Validate both the watcher and the launch connection before claiming
    // input or asking the holder to end its live child.
    store.check_reader_floor()?;
    let launch_store = open_launch_store()?;
    let continuation = cold.and_then(|cold| cold.prepare(store, &snapshot));
    if continuation.is_none() && !restarts_to_wake {
        return Ok(false);
    }
    let Some((steers, claimed_at)) = steer::claim_launch(store, cwd, adapter, true)? else {
        return Ok(false);
    };
    let ids = steers.ids();
    let result = (|| {
        let Some(kept) = terminals.end_for_wake(terminal, *pid)? else {
            return Ok(false);
        };
        let request = format!(
            "{}wake:{}",
            loopflow_execution::ops::recovery::RECOVER_REQUEST,
            uuid::Uuid::new_v4()
        );
        start_locked(
            &launch_store,
            terminals,
            Start::new(session, request),
            &|_| {},
            Some(kept),
            Some(Wake {
                steers,
                continuation,
            }),
        )?;
        Ok::<_, anyhow::Error>(true)
    })();
    match result {
        Ok(true) => store.record_start_failure(&adapter.session.as_str().into(), None)?,
        Ok(false) => {
            store.release_launch_steers(&adapter.session, &ids, claimed_at)?;
            return Ok(false);
        }
        Err(error) => {
            if !Error::is_outcome_unknown(&error) {
                store.release_launch_steers(&adapter.session, &ids, claimed_at)?;
            }
            if !super::reader_floor_unmet(&error) {
                store.record_wake_failure(adapter, &format!("{error:#}"))?;
            }
            return Err(error);
        }
    }
    Ok(true)
}

fn open_launch_store() -> Result<SharedStore> {
    Ok(Arc::new(
        loopflow_execution::runtime::block_on(loopflow_execution::store::open_existing_store())?
            .context("Machine registry is unavailable")?,
    ))
}

fn start_locked(
    store: &SharedStore,
    terminals: &Registry,
    start: Start,
    progress: &(dyn Fn(String) + Sync),
    kept: Option<KeptTerminal>,
    wake: Option<Wake>,
) -> Result<TerminalId> {
    if let Some(terminal) = terminals.started_session(&start.session, &start.request) {
        return Ok(terminal);
    }
    if let Some(terminal) = terminals.pending_terminal(&start.session, None) {
        return Err(loopflow_execution::transport::registry::waiting(&terminal).into());
    }
    let snapshot = store.sqlite.session(&start.session)?.ok_or_else(|| {
        loopflow_execution::engine::Error::new(
            loopflow_execution::engine::ErrorCode::NotFound,
            "Session is unavailable",
        )
    })?;
    let settings = start
        .settings
        .as_deref()
        .map(|yaml| {
            serde_yaml_ng::from_str::<serde_yaml_ng::Value>(yaml)
                .ok()
                .filter(serde_yaml_ng::Value::is_mapping)
                .ok_or_else(|| {
                    Error::new(
                        loopflow_execution::engine::ErrorCode::Invalid,
                        "session.open settings must be a YAML mapping",
                    )
                })
        })
        .transpose()?
        .unwrap_or_default();
    let agent = settings
        .get("agent")
        .and_then(serde_yaml_ng::Value::as_str)
        .map(str::to_owned);
    let _settings = loopflow_execution::config::settings::select_invocation(settings);
    if kept.is_none() && session::handoff_agent(&snapshot).is_none() {
        if let Some(terminal) = store.sqlite.session_terminal(&start.session)? {
            if terminals.session_terminal_for(&start.session, Some(&terminal))
                == Some(terminal.clone())
            {
                return Ok(terminal);
            }
        }
    }
    let machine = loopflow_execution::os_process::execution_context()?;
    let env = terminals.machine_environment(&machine);
    let (steers, continuation) = match wake {
        Some(wake) => (Some(wake.steers), wake.continuation),
        None if session::handoff_agent(&snapshot).is_none() => {
            let cold = session::rollover::due(&store.sqlite, &snapshot, loopflow_storage::rows::now_unix())
                .inspect_err(|error| tracing::warn!(%error, session = %snapshot.id, "could not check the thread's age and size"))
                .unwrap_or_default();
            (
                None,
                cold.and_then(|cold| cold.prepare(&store.sqlite, &snapshot)),
            )
        }
        None => (None, None),
    };
    let rolls_over = continuation.is_some();
    let input = loopflow_execution::runtime::block_on(session::prepare_held_input(
        store,
        snapshot,
        &start.request,
        agent.as_deref(),
        &env,
        continuation,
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
                let (session, config, thread, capture) = match input {
                    SessionInput::Fresh(session) => {
                        let opening = match &steers {
                            Some(steers) if rolls_over => {
                                Some(with_opening_steers(&session, &steers.text))
                            }
                            Some(steers) => Some(steers.text.clone()),
                            None if rolls_over => {
                                // Waiting direction belongs in the rolled-over
                                // opening turn, regardless of what ended the last one.
                                let queued = store.sqlite.take_steers_to_start(&session.id)?;
                                (!queued.is_empty()).then(|| {
                                    with_opening_steers(
                                        &session,
                                        &steer::render_complete(&queued, 0),
                                    )
                                })
                            }
                            None => None,
                        };
                        let (config, capture) = crate::lf::commands::run::prepare_held_first_turn(
                            store,
                            &session,
                            opening.as_deref(),
                        )?;
                        (session, config, None, Some(capture))
                    }
                    SessionInput::Resume(session, thread) => {
                        let mut config = native_session::resume_config(
                            &store.sqlite,
                            &session,
                            thread.as_ref(),
                            LaunchKind::WorkSession,
                        )?;
                        if let Some(steers) = &steers {
                            config.task_prompt.clone_from(&steers.text);
                            config.skill_invocation = None;
                        }
                        (session, config, thread, None)
                    }
                };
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
        if super::reader_floor_unmet(error) {
            return started;
        }
        if let Err(record) = store
            .sqlite
            .record_start_failure(&start.session, Some(&format!("{error:#}")))
        {
            tracing::warn!(%record, session = %start.session, "could not record Session start failure");
        }
    }
    if started.is_ok() {
        switch::finish_pending_move(&store.sqlite, &start.session);
    }
    started
}

fn with_opening_steers(session: &loopflow_execution::session::LfSession, steers: &str) -> String {
    format!(
        "{}\n\n{steers}",
        session::first_turn(session.request.as_deref())
    )
}
