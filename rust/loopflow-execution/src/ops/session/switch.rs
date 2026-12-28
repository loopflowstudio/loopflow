use std::io::{BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{anyhow, bail, ensure, Context, Result};
use loopflow_harness::{named_model, HarnessKind, ModelSwitchCapability};
use loopflow_model::contract::{SessionSwitchOutcome, SessionSwitchResult};
use loopflow_model::id::{AgentProcessId, LfSessionId};
use loopflow_storage::session::TurnRoute;
use loopflow_storage::sqlite::SqliteStore;

use crate::config::Agent;
use crate::engine::{Error, ErrorCode};
use crate::session::{LfSession, SessionSummary};
use crate::store::SharedStore;

const MODEL_SOCKET_TIMEOUT: Duration = Duration::from_secs(5);

pub fn parse_agent(agent: &str) -> Result<Agent> {
    let target = Agent::parse(agent)?;
    if let Some((_, model)) = agent.split_once(':') {
        ensure!(
            !model.is_empty()
                && model.len() <= 256
                && !model.bytes().any(|byte| byte.is_ascii_control()),
            "A model ID must be 1–256 bytes and contain no control characters"
        );
    }
    if let Some(model) = target.model.as_deref() {
        target.harness.harness().validate_model(model)?;
    }
    Ok(target)
}

/// Change the agent under the same launch fence as open and wake. An idle
/// replacement runs on the Machine that holds the terminal.
pub fn switch_agent(
    store: &SharedStore,
    id: &LfSessionId,
    target: &Agent,
    confirm_restart: bool,
    restart: impl FnOnce(&LfSessionId, &str) -> Result<()>,
) -> Result<SessionSwitchResult> {
    let _launch = super::lock_session_process(id)?;
    switch_locked(store, id, target, confirm_restart, restart)
}

fn switch_locked(
    store: &SharedStore,
    id: &LfSessionId,
    target: &Agent,
    confirm_restart: bool,
    restart: impl FnOnce(&LfSessionId, &str) -> Result<()>,
) -> Result<SessionSwitchResult> {
    use SessionSwitchOutcome::*;
    let session = store
        .sqlite
        .session(id)?
        .ok_or_else(|| super::session_not_found(id))?;
    ensure!(session.interactive, "Session {id} is headless");
    ensure!(
        session.completed_at.is_none(),
        "Session {id} is already complete"
    );
    if let Some(owner) = crate::ops::work_move::packet::other_machine(&store.sqlite, id)? {
        bail!("Session {id} is on {owner}");
    }
    let pending = store.sqlite.pending_session_move(id)?;
    let summary = super::current_summary(store, id)?;
    let outcome = if matches_agent(&session, target) {
        AlreadyActive
    } else if switch_live(&store.sqlite, &summary, target)? {
        SwitchedLive
    } else {
        let state = super::session_state(&summary);
        ensure!(
            state != super::SessionState::Unknown || summary.agent_process_id.is_none(),
            "Session {id} process status is unknown"
        );
        let running = super::is_running(state);
        if running && !confirm_restart {
            return Err(restart_required("Changing this agent requires a restart"));
        }
        let agent = target.to_string();
        if !running {
            store.sqlite.record_session_move(id, &agent)?;
            UpdatedForNextStart
        } else if !summary.available
            || store
                .sqlite
                .idle_conversation_candidates(Some(id))?
                .is_empty()
            || super::listed(store, id)?
                .and_then(|session| session.turn)
                .is_some_and(|turn| !turn.handed_back())
        {
            store.sqlite.record_session_move(id, &agent)?;
            AfterTurn
        } else {
            restart(id, &agent)?;
            Restarted
        }
    };
    if matches!(outcome, AlreadyActive | SwitchedLive) {
        if let Some(pending) = pending {
            store.sqlite.clear_session_move(id, &pending)?;
        }
    }
    let agent = target.harness.named_model(match outcome {
        AlreadyActive => session.model.as_deref(),
        _ => target.model.as_deref(),
    });
    Ok(SessionSwitchResult {
        session_id: id.clone(),
        outcome,
        receipt: Some(outcome.receipt(&agent.label)),
        agent: Some(agent),
    })
}

/// Continue the Session on a fresh provider thread, which starts at its next
/// open. It ends the running provider, so the caller must confirm.
pub async fn fresh_thread(
    store: &SharedStore,
    id: &LfSessionId,
    agent: Option<&str>,
    confirm_restart: bool,
    creation_id: &str,
) -> Result<SessionSwitchResult> {
    if !confirm_restart {
        return Err(restart_required("A fresh thread requires a restart"));
    }
    let (next, _) = super::new_thread(
        store,
        id.as_str(),
        agent,
        false,
        crate::transport::ViewerOptions::default(),
        creation_id,
    )
    .await?;
    let outcome = SessionSwitchOutcome::UpdatedForNextStart;
    let agent = next
        .provider
        .as_deref()
        .and_then(|harness| named_model(harness, next.model.as_deref()));
    Ok(SessionSwitchResult {
        session_id: id.clone(),
        outcome,
        receipt: agent.as_ref().map(|agent| outcome.receipt(&agent.label)),
        agent,
    })
}

fn restart_required(message: &str) -> anyhow::Error {
    Error::new(ErrorCode::Conflict, message)
        .with(serde_json::json!({"reason": "restart_required"}))
        .into()
}

/// A Stop may arrive after another launch already took this Session. Only the
/// agent that yielded can advance its queued switch here.
pub fn apply_pending_move(
    store: &SharedStore,
    id: &LfSessionId,
    ended: &AgentProcessId,
    restart: impl FnOnce(&LfSessionId, &str) -> Result<()>,
) -> Result<()> {
    let _launch = super::lock_session_process(id)?;
    let Some(agent) = store.sqlite.pending_session_move(id)? else {
        return Ok(());
    };
    if store
        .sqlite
        .session_attachment(id)?
        .as_ref()
        .map(|owner| &owner.agent_process_id)
        == Some(ended)
    {
        switch_locked(store, id, &parse_agent(&agent)?, true, restart)?;
    }
    Ok(())
}

fn matches_agent(session: &LfSession, target: &Agent) -> bool {
    session.provider.as_deref() == Some(target.harness.as_str())
        && (target.model.is_none() || session.model == target.model)
}

/// A stopped Session's listing shows the agent its next open will use.
pub(crate) fn project_pending_agent(
    store: &SqliteStore,
    summary: &mut SessionSummary,
) -> Result<()> {
    let stopped = summary.agent_process_id.is_none()
        || summary.agent_process_evidence == crate::store::ProcessIdentityEvidence::Dead;
    if !summary.interactive || !stopped || summary.launching || summary.completed_at.is_some() {
        return Ok(());
    }
    if let Some(target) = queued_agent(store, &summary.id)? {
        let harness = target.harness.as_str();
        if summary.provider.as_deref() != Some(harness) {
            summary.account = None;
        }
        summary.provider = Some(harness.to_owned());
        summary.model = target.model;
    }
    Ok(())
}

pub(crate) fn queued_agent(store: &SqliteStore, id: &LfSessionId) -> Result<Option<Agent>> {
    store
        .pending_session_move(id)?
        .as_deref()
        .map(parse_agent)
        .transpose()
}

/// An explicit choice on open supersedes a different queued switch.
pub(super) fn pending_input_agent(store: &SqliteStore, id: &LfSessionId) -> Result<Option<String>> {
    let Some(pending) = store.pending_session_move(id)? else {
        return Ok(None);
    };
    if crate::config::agent_override().is_some_and(|agent| agent != pending) {
        store.clear_session_move(id, &pending)?;
        return Ok(None);
    }
    Ok(Some(pending))
}

/// Select a queued agent at the next open/wake, under the launch lock. The
/// same harness keeps the capture and the native thread record.
pub(super) async fn prepare_pending_input(
    store: &SharedStore,
    mut session: LfSession,
) -> Result<LfSession> {
    let Some(pending) = pending_input_agent(&store.sqlite, &session.id)? else {
        return Ok(session);
    };
    let target = parse_agent(&pending)?;
    if session.provider.as_deref() == Some(target.harness.as_str()) {
        if target.model.is_some() {
            session.model = target.model;
        }
        return Ok(session);
    }
    let request = uuid::Uuid::new_v4().to_string();
    let identity = crate::engine::creation::identity(
        "session.new",
        &request,
        &serde_json::json!({"id":session.id,"agent":pending}),
        false,
    )?;
    super::create_thread(store, session, Some(&pending), &request, &identity, None).await
}

/// The process was started and its recorded agent confirms the pending choice.
pub fn finish_pending_move(store: &SqliteStore, id: &str) {
    let clear = || -> Result<()> {
        if let Some(pending) = store.pending_session_move(id)? {
            let target = parse_agent(&pending)?;
            if store
                .session(id)?
                .is_some_and(|session| matches_agent(&session, &target))
            {
                store.clear_session_move(id, &pending)?;
            }
        }
        Ok(())
    };
    if let Err(error) = clear() {
        tracing::warn!(session = id, %error, "could not clear the applied Session switch");
    }
}

pub fn stop_for_switch(store: &SqliteStore, id: &LfSessionId) -> Result<()> {
    crate::harness::agent_process::stop_session_agent(
        store,
        id,
        crate::process::Departure::Terminal { to: None },
    )
}

/// An existing process can change models only when its provider serves the
/// control socket. Call under the Session launch lock.
fn switch_live(store: &SqliteStore, summary: &SessionSummary, target: &Agent) -> Result<bool> {
    let id = summary.id.as_str();
    let harness = target.harness.as_str();
    if summary.provider.as_deref() != Some(harness) {
        return Ok(false);
    }
    let Some(model) = target.model.as_deref() else {
        return Ok(false);
    };
    let Some(socket) = live_model_socket(store, summary) else {
        return Ok(false);
    };
    let Some(thread) = store.session_thread(id)? else {
        return Ok(false);
    };
    let attachment = store
        .session_attachment(id)?
        .filter(|attachment| {
            Some(&attachment.agent_process_id) == summary.agent_process_id.as_ref()
        })
        .ok_or_else(|| anyhow!("Session {id} changed process before switching models"))?;
    store.with_session_dispatch(id, &attachment, || {
        if let Err(error) = send_model(&socket, thread.as_str(), model) {
            return Ok(Err(error));
        }
        store.record_session_agent(
            id,
            &attachment,
            harness,
            Some(model),
            &TurnRoute {
                agent: target.to_string(),
                fallback_reason: None,
            },
        )?;
        Ok(Ok(true))
    })?
}

pub(crate) fn model_switch_capability(
    store: &SqliteStore,
    summary: &SessionSummary,
    has_thread: bool,
) -> Option<ModelSwitchCapability> {
    if !summary.interactive
        || summary.completed_at.is_some()
        || !super::is_running(super::session_state(summary))
    {
        return None;
    }
    Some(
        if has_thread && live_model_socket(store, summary).is_some() {
            ModelSwitchCapability::LiveModelSwitch
        } else {
            ModelSwitchCapability::RestartRequired
        },
    )
}

fn live_model_socket(store: &SqliteStore, summary: &SessionSummary) -> Option<PathBuf> {
    let harness = HarnessKind::parse(summary.provider.as_deref()?)?;
    if !super::is_running(super::session_state(summary))
        || harness.harness().model_switch_capability() != ModelSwitchCapability::LiveModelSwitch
    {
        return None;
    }
    let process = summary.agent_process_id.as_ref()?;
    let directory = crate::transport::directory(&store.home_dir().ok()?).ok()?;
    let socket = directory.join(format!("model-{process}.sock"));
    (crate::observe::is_private_directory(&directory) && crate::observe::is_socket(&socket))
        .then_some(socket)
}

fn send_model(path: &Path, thread: &str, model: &str) -> Result<()> {
    let mut socket = UnixStream::connect(path).context("Connect to the Session's model socket")?;
    socket.set_read_timeout(Some(MODEL_SOCKET_TIMEOUT))?;
    socket.set_write_timeout(Some(MODEL_SOCKET_TIMEOUT))?;
    serde_json::to_writer(
        &mut socket,
        &serde_json::json!({"thread": thread, "model": model}),
    )?;
    socket.write_all(b"\n")?;
    socket.shutdown(Shutdown::Write)?;
    let mut reply = String::new();
    BufReader::new(socket.take(4096))
        .read_line(&mut reply)
        .context("Read the Session's model switch receipt")?;
    if reply == "switched\n" {
        return Ok(());
    }
    if let Some(error) = reply.trim_end().strip_prefix("error:") {
        bail!("{}", loopflow_harness::sanitize_error_message(error));
    }
    bail!("The provider did not acknowledge the model switch")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::{attachment, os_process};
    use crate::session::SessionActivity;
    use crate::steer;
    use std::os::unix::net::UnixListener;
    use std::thread;

    #[test]
    fn model_switch_changes_the_record_only_after_the_same_process_acknowledges() {
        let home = tempfile::tempdir().unwrap();
        let store = crate::store::opening::open_ephemeral(&home.path().join("store.db")).unwrap();
        let session =
            store.test_session("model-switch", &crate::session_record::new_artifact_key());
        let id = session.id.as_str();
        let attachment =
            attachment::claim_session_attachment(&store, id, None, &store.test_lf_process())
                .unwrap();
        let pid = std::process::id();
        let started = os_process::process_started_at(pid).unwrap().unwrap();
        store
            .record_agent_process_identity(id, &attachment, pid, started)
            .unwrap();
        store
            .record_session_agent(
                id,
                &attachment,
                "pi",
                Some("openai/old"),
                &TurnRoute {
                    agent: "pi:openai/old".into(),
                    fallback_reason: None,
                },
            )
            .unwrap();
        store
            .record_session_connection(id, &attachment, "unused", &"native".into())
            .unwrap();
        let adapter = store.reserve_steer_adapter(id, &attachment).unwrap();
        let wake = home.path().join("s");
        let legacy_wake = UnixListener::bind(&wake).unwrap();
        legacy_wake.set_nonblocking(true).unwrap();
        store
            .record_agent_inbox(&adapter, &steer::Inbox::Socket(wake))
            .unwrap();
        store
            .record_session_activity(
                id,
                &attachment,
                &SessionActivity {
                    preview: None,
                    observed_at: started,
                    open_tools: 1,
                    pending_input: 0,
                    yielded: false,
                },
            )
            .unwrap();

        let target = parse_agent("pi:openai/new").unwrap();
        let session = store.session(id).unwrap().unwrap();
        let id = session.id.as_str();
        let summary = crate::store::session_projection::session_summary(&store, id, started)
            .unwrap()
            .unwrap();
        assert!(!switch_live(&store, &summary, &target).unwrap());
        assert_eq!(
            legacy_wake.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );

        let directory = crate::transport::private_directory_at(home.path()).unwrap();
        let socket = directory.join(format!("model-{}.sock", attachment.agent_process_id));
        let listener = UnixListener::bind(&socket).unwrap();
        let provider = thread::spawn(move || {
            for reply in ["error:model is unavailable\n", "switched\n"] {
                let (mut client, _) = listener.accept().unwrap();
                let mut wire = String::new();
                client.read_to_string(&mut wire).unwrap();
                assert_eq!(
                    serde_json::from_str::<serde_json::Value>(&wire).unwrap(),
                    serde_json::json!({"thread": "native", "model": "openai/new"})
                );
                client.write_all(reply.as_bytes()).unwrap();
            }
        });
        assert_eq!(
            switch_live(&store, &summary, &target)
                .unwrap_err()
                .to_string(),
            "model is unavailable"
        );
        assert_eq!(
            store.session(id).unwrap().unwrap().model.as_deref(),
            Some("openai/old")
        );
        assert!(switch_live(&store, &summary, &target).unwrap());
        provider.join().unwrap();
        std::fs::remove_file(socket).unwrap();
        let updated = store.session(id).unwrap().unwrap();
        assert_eq!(updated.model.as_deref(), Some("openai/new"));
        assert_eq!(updated.captured, session.captured);
        assert_eq!(
            store.session_thread(id).unwrap().unwrap().as_str(),
            "native"
        );
        assert_eq!(store.session_attachment(id).unwrap(), Some(attachment));
        assert_eq!(
            store.agent_process_identity(id).unwrap(),
            Some((pid, started))
        );
    }
}
