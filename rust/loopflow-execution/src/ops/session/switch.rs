use std::io::{BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::fs::FileTypeExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{anyhow, bail, ensure, Context, Result};
use loopflow_harness::ModelSwitchCapability;
use loopflow_storage::session::TurnRoute;
use loopflow_storage::sqlite::SqliteStore;

use crate::config::Agent;
use crate::steer;

const MODEL_SOCKET_TIMEOUT: Duration = Duration::from_secs(5);

pub(super) fn parse_agent(agent: &str) -> Result<Agent> {
    let target = Agent::parse(agent)?;
    if let Some((_, model)) = agent.split_once(':') {
        ensure!(
            model.len() <= 256 && !model.bytes().any(|byte| byte.is_ascii_control()),
            "A model ID must be at most 256 bytes and contain no control characters"
        );
    }
    if let Some(model) = target.model.as_deref() {
        target.harness.harness().validate_model(model)?;
    }
    Ok(target)
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum LiveSwitch {
    AlreadyActive,
    Switched,
}

/// An existing process can change models only when its provider serves the
/// control socket. Call under the Session launch lock.
pub(super) fn switch_live(
    store: &SqliteStore,
    id: &str,
    target: &Agent,
) -> Result<Option<LiveSwitch>> {
    let session = store
        .session(id)?
        .ok_or_else(|| super::session_not_found(id))?;
    ensure!(session.interactive, "Session {id} is headless");
    let harness = target.harness.as_str();
    if session.provider.as_deref() != Some(harness) {
        return Ok(None);
    }
    if target.model == session.model {
        return Ok(Some(LiveSwitch::AlreadyActive));
    }
    let Some(model) = target.model.as_deref().filter(|_| {
        target.harness.harness().model_switch_capability() == ModelSwitchCapability::LiveModelSwitch
    }) else {
        return Ok(None);
    };
    let Some(candidate) = store
        .open_conversation_candidates()?
        .into_iter()
        .find(|candidate| {
            candidate.adapter.session == id && candidate.provider.as_deref() == Some(harness)
        })
    else {
        return Ok(None);
    };
    let Some((socket, thread)) = candidate
        .endpoints
        .socket
        .as_deref()
        .and_then(model_socket)
        .zip(candidate.thread.as_deref())
        .filter(|_| steer::is_live(candidate.identity))
    else {
        return Ok(None);
    };
    let attachment = store
        .session_attachment(id)?
        .filter(|attachment| attachment.agent_process_id == candidate.adapter.agent_process_id)
        .ok_or_else(|| anyhow!("Session {id} changed process before switching models"))?;
    store.with_session_dispatch(id, &attachment, || {
        if let Err(error) = send_model(&socket, thread, model) {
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
        Ok(Ok(Some(LiveSwitch::Switched)))
    })?
}

fn model_socket(wake: &Path) -> Option<PathBuf> {
    let socket = wake.with_file_name("m");
    socket
        .metadata()
        .ok()?
        .file_type()
        .is_socket()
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
        assert_eq!(switch_live(&store, id, &target).unwrap(), None);
        assert_eq!(
            legacy_wake.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );

        let listener = UnixListener::bind(home.path().join("m")).unwrap();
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
            switch_live(&store, id, &target).unwrap_err().to_string(),
            "model is unavailable"
        );
        assert_eq!(
            store.session(id).unwrap().unwrap().model.as_deref(),
            Some("openai/old")
        );
        assert_eq!(
            switch_live(&store, id, &target).unwrap(),
            Some(LiveSwitch::Switched)
        );
        provider.join().unwrap();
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
