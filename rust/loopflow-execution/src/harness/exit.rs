//! Provider exit observation and Session settlement. A held provider's receipt
//! keeps enough state for the Machine that next takes up its terminal.

use std::path::PathBuf;
use std::process::ExitStatus;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::harness::Recording;
use crate::process::SessionAttachment;
use crate::store::StoreError;
use loopflow_storage::sqlite::SqliteStore;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExitSettlement {
    pub session: String,
    /// Names the provider and its launcher Process, which completes at exit.
    pub attachment: SessionAttachment,
    pub provider: String,
    /// A client of a provider running beside it, not the provider itself.
    pub client: bool,
    pub cwd: PathBuf,
    /// The fresh input whose terminal receipt belongs to this launch.
    pub capture_key: Option<String>,
}

impl ExitSettlement {
    pub(super) fn remove_launch_environment(&self) {
        if self.provider == "agy" {
            super::antigravity::server::remove_environment(
                &crate::store::lf_home_dir(),
                &self.attachment.agent_process_id,
            );
        }
    }
}

/// How the owner reports a settled provider exit.
#[derive(Debug)]
pub struct Settled {
    pub code: u8,
    /// This attachment yielded to another place or provider.
    pub moved: bool,
    /// What a viewer reads after the provider's own exit text.
    pub line: Option<String>,
}

impl Settled {
    pub(crate) fn new(provider: &str, status: ExitStatus, departure: Option<String>) -> Self {
        let moved = departure.is_some();
        let code = if moved {
            0
        } else {
            crate::transport::provider_exit_code(status)
        };
        Self {
            code,
            moved,
            line: departure.or_else(|| (code != 0).then(|| exit_line(provider, code))),
        }
    }
}

/// What a view prints for a provider that failed, however it learns of the exit.
pub(crate) fn exit_line(provider: &str, code: u8) -> String {
    format!("{provider} exited with {code}.")
}

/// A bare launch can leave a transcript without ever firing a turn hook.
/// Only the exiting attachment can supply missing history for its input.
pub(super) fn record_saved_thread(owner: &Recording, provider: &str, kind: super::LaunchKind) {
    let Recording {
        store,
        session,
        attachment,
    } = owner;
    let record = || -> Result<()> {
        let Some(session) = store.session(session)? else {
            return Ok(());
        };
        let input = session.input_key()?;
        if store.input_provider_session(input)?.is_some() {
            return Ok(());
        }
        let Some(harness) = loopflow_harness::HarnessKind::parse(provider) else {
            return Ok(());
        };
        let launcher = super::launcher(harness);
        let thread = match store.session_thread(&session.id)? {
            Some(selected) => selected,
            None if launcher.capabilities().thread.for_kind(kind)
                == super::ThreadName::Assigned =>
            {
                launcher.thread_name(super::assigned_thread(input)?)
            }
            None => return Ok(()),
        };
        let saved = match launcher.provider() {
            Some(provider) => {
                crate::transcript::native_thread_exists(store, provider, &thread, None)?
            }
            None => matches!(
                launcher.locate_transcript(store, &thread, &session.cwd)?,
                crate::transcript::Located::Found { .. }
            ),
        };
        if saved {
            store.with_session_attachment(&session.id, attachment, || {
                if store.input_provider_session(input)?.is_none() {
                    store.retain_session_observation(
                        &session,
                        &crate::session_record::provider_session_observation(
                            &session, input, &thread, None,
                        ),
                    )?;
                }
                Ok(())
            })?;
        }
        Ok(())
    };
    if let Err(error) = record() {
        tracing::warn!(%error, session, "could not record saved provider thread");
    }
}

/// Record a handed-off provider's exit as its launcher would have. Every record
/// is best-effort: the provider's own exit is what the person gets back, and a
/// store that is locked, refused or missing only loses the records, logged.
pub fn settle_exit(exit: &ExitSettlement, status: ExitStatus) -> Settled {
    exit.remove_launch_environment();
    let owner: Option<Recording> = match open_store() {
        Ok(store) => Some(Recording {
            store,
            session: exit.session.clone(),
            attachment: exit.attachment.clone(),
        }),
        Err(error) => {
            tracing::warn!(%error, session = %exit.session, "store unavailable at exit; the provider's own result stands");
            None
        }
    };
    if let Some(owner) = owner.as_ref().filter(|_| !exit.client) {
        record_saved_thread(owner, &exit.provider, super::LaunchKind::WorkSession);
    }
    let command = observe_exit(owner.as_ref(), exit.client, status, false);
    let outcome = command.capture_outcome();
    if let Some(owner) = &owner {
        finish_attachment(owner, outcome);
    }
    if let Some(key) = &exit.capture_key {
        finish_capture(key, outcome);
    }
    let settled = Settled::new(&exit.provider, status, command.moved);
    if let Some(Recording {
        store, attachment, ..
    }) = &owner
    {
        // The launcher became the provider, so its end is written here: on
        // the Session, whose exit code tells a person's quit from a death,
        // and, as a Graph's step, on its step.
        // A plain interrupt is no error: it reads as interrupted.
        let error = settled
            .line
            .as_deref()
            .filter(|_| !matches!(settled.code, 0 | 130));
        let recorded = (|| {
            // A departure succeeded for the launcher. Its zero does not mean
            // the person quit the provider that moved.
            if !settled.moved {
                store.record_agent_exit_code(
                    &attachment.agent_process_id,
                    i32::from(settled.code),
                )?;
            }
            store.finish_run(
                loopflow_storage::graph_process::RunOwner::GraphStep,
                &attachment.launcher_lf_process_id,
                time::OffsetDateTime::now_utc().unix_timestamp(),
                Some(i32::from(settled.code)),
                error,
            )
        })();
        if let Err(error) = recorded {
            tracing::warn!(%error, session = %exit.session, "cannot record the launcher's exit");
        }
    }
    settled
}

/// The holder confirmed its foreground child exited for idle shutdown. A
/// native client can leave a separate provider behind, which we also stop
/// under the same attachment fence before recording dormancy.
pub(crate) fn settle_idle_exit(
    store: &SqliteStore,
    exit: &ExitSettlement,
    terminal: &loopflow_model::id::TerminalId,
) -> Result<()> {
    exit.remove_launch_environment();
    let Some(current) = store.session_attachment(&exit.session)?.filter(|current| {
        current.agent_process_id == exit.attachment.agent_process_id
            && (current == &exit.attachment || current.lf_process_id.is_none())
    }) else {
        // Another agent has already taken over. Only the old terminal ends.
        return Ok(store.end_terminal(terminal, Some(0))?);
    };
    if !exit.client {
        let owner = Recording {
            store: store.clone(),
            session: exit.session.clone(),
            attachment: current.clone(),
        };
        record_saved_thread(&owner, &exit.provider, super::LaunchKind::WorkSession);
    }
    let transfer = store.begin_session_transfer(&exit.session, Some(&current))?;
    if exit.client {
        if let Some(agent) = store
            .agent_state(&exit.attachment.agent_process_id)?
            .filter(|agent| agent.ended_at.is_none())
        {
            super::agent_process::stop_exact_agent(&agent)?;
        }
    }
    transfer.finish_idle(terminal)?;
    if let Some(key) = &exit.capture_key {
        finish_capture(key, "completed");
    }
    crate::transcript::facts::record_session(
        store,
        &exit.session,
        crate::transcript::facts::Moment::Exit,
    );
    Ok(())
}

/// Judge a waited exit under the attachment before either launch path releases it.
pub(crate) fn observe_exit(
    owner: Option<&Recording>,
    client: bool,
    status: ExitStatus,
    interrupted: bool,
) -> crate::harness::native_session::NativeOutcome {
    if let (Some(owner), false) = (owner, client) {
        if let Err(error) = record_exit(owner) {
            tracing::warn!(%error, session = %owner.session, "cannot record the provider's exit");
        }
    }
    // Recovery may have released a dead child before its exit arrived.
    // Only a recorded departure means this launch yielded to another.
    crate::harness::native_session::NativeOutcome {
        status,
        interrupted,
        moved: owner.and_then(departure),
    }
}

pub(crate) fn finish_attachment(
    Recording {
        store,
        session,
        attachment,
    }: &Recording,
    outcome: &str,
) {
    match crate::process::finish_session_attachment(store, session, attachment, outcome) {
        Ok(()) | Err(StoreError::InvalidAuthority(_)) => {}
        Err(error) => {
            tracing::warn!(%error, %session, "cannot record the Session attachment's end");
        }
    }
    crate::transcript::facts::record_session(
        store,
        session,
        crate::transcript::facts::Moment::Exit,
    );
}

pub(crate) fn finish_capture(key: &str, outcome: &str) {
    if let Err(error) = crate::session_record::SessionRecorder::finish_kept(key, outcome) {
        tracing::warn!(%error, capture = %key, "cannot settle the Session capture");
    }
}

fn open_store() -> Result<SqliteStore> {
    Ok(crate::store::open_sqlite(
        &crate::store::database_path_from_env()?,
    )?)
}

/// Record the provider's exit under its attachment.
pub(crate) fn record_exit(owner: &Recording) -> Result<()> {
    let Recording {
        store,
        session,
        attachment,
    } = owner;
    match store.with_session_attachment(session, attachment, || {
        store.record_agent_process_exit(session, attachment, true)
    }) {
        Ok(()) | Err(StoreError::InvalidAuthority(_)) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// Where this launch's conversation went, when a mover ended its attachment.
pub fn departure(
    Recording {
        store,
        session,
        attachment,
    }: &Recording,
) -> Option<String> {
    let notice = || -> Result<Option<String>> {
        store
            .attachment_departure(session, attachment)?
            .map(|departure| {
                crate::harness::native_session::departure_notice(store, session, departure)
            })
            .transpose()
    };
    notice().unwrap_or_else(|error| {
        tracing::warn!(%error, "cannot read where this conversation moved");
        None
    })
}

#[cfg(test)]
mod tests {
    use crate::process::attachment;

    use std::os::unix::process::ExitStatusExt;
    use std::process::ExitStatus;

    use crate::journal::{self, TestLedgerGuard};
    use crate::process::Departure;
    use crate::session_record::{SessionCaptureSpec, SessionGraphMembership};

    use super::{settle_exit, ExitSettlement};
    use loopflow_model::id::LfProcessId;
    use loopflow_storage::graph_process::ExecutionStart;

    /// Make `launcher` a Graph's step, whose end the provider's exit writes.
    fn launcher_as_step(store: &crate::store::sqlite::SqliteStore, launcher: &LfProcessId) {
        let graph = LfProcessId::new();
        let start = ExecutionStart::reserved(1);
        store
            .record_graph(
                &loopflow_storage::test_fixture::graph_launch(&graph, "fixture"),
                None,
                None,
            )
            .unwrap();
        store
            .record_graph_step(
                &graph,
                launcher,
                &loopflow_storage::graph::GraphPosition {
                    key: 0,
                    iterations: vec![vec![]],
                },
                &start,
            )
            .unwrap();
    }

    /// The step's exit code and outcome as it recorded its end.
    fn step_end(
        store: &crate::store::sqlite::SqliteStore,
        launcher: &LfProcessId,
    ) -> (Option<i32>, Option<&'static str>) {
        let (ended_at, exit_code, error) = store
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT ended_at,exit_code,error FROM run_steps WHERE lf_process_id=?1",
                [launcher],
                |row| {
                    Ok((
                        row.get::<_, Option<i64>>(0)?,
                        row.get::<_, Option<i32>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                    ))
                },
            )
            .unwrap();
        (
            exit_code,
            loopflow_storage::graph_process::ExecutionResult::of(
                ended_at,
                exit_code,
                error.as_deref(),
            )
            .outcome(),
        )
    }

    #[test]
    fn settlement_without_a_store_keeps_the_providers_own_exit() {
        let ledger = TestLedgerGuard::new();
        let home = ledger.home();
        {
            let capture = crate::session_record::SessionRecorder::begin_at(
                home,
                SessionCaptureSpec {
                    harness: "codex".into(),
                    model: None,
                    surface: "tui".into(),
                    cwd: home.into(),
                    repo: None,
                    worktree: None,
                    skill: None,
                    subjects: vec![],
                    graph: SessionGraphMembership::Independent,
                    work: None,
                },
            )
            .unwrap();
            let store = crate::store::open_sqlite(&home.join("loopflow.db")).unwrap();
            let session = store
                .session_for_artifact(&capture.artifact_key())
                .unwrap()
                .unwrap();
            let launcher = store.test_lf_process();
            let attachment =
                attachment::claim_session_attachment(&store, &session.id, None, &launcher).unwrap();
            let exit = ExitSettlement {
                session: session.id.to_string(),
                attachment,
                provider: "codex".into(),
                client: false,
                cwd: home.into(),
                capture_key: Some(capture.artifact_key()),
            };
            // The store this build knows is gone by the time the provider quits.
            store
                .conn
                .lock()
                .unwrap()
                .execute_batch("ALTER TABLE agent_sessions RENAME TO agent_sessions_gone")
                .unwrap();
            let settled = settle_exit(&exit, ExitStatus::from_raw(0));
            assert_eq!(settled.code, 0);
            assert!(settled.line.is_none(), "{settled:?}");
            let terminal: serde_json::Value = serde_json::from_slice(
                &std::fs::read(capture.artifact_dir().join("terminal.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(terminal["outcome"], "completed");
        }
    }

    /// A failed provider's own code reaches the person, the launcher's Graph
    /// step and the capture, whether it exited or a signal ended it.
    #[test]
    fn a_failed_provider_exit_carries_its_own_code_and_says_so() {
        for (status, code, outcome, reaped) in [
            (3 << 8, 3, "failed", None),
            (7 << 8, 7, "failed", None),
            (130 << 8, 130, "interrupted", None),
            (libc::SIGINT, 130, "interrupted", None),
            (libc::SIGKILL, 137, "failed", None),
            (24 << 8, 24, "failed", Some("codex")),
            (24 << 8, 24, "failed", Some("claude")),
        ] {
            let provider = reaped.unwrap_or("claude");
            let ledger = TestLedgerGuard::new();
            let home = ledger.home();
            journal::with_runtime(home, &["lf".into(), "-i".into()], || {
                let capture = crate::session_record::SessionRecorder::begin_at(
                    home,
                    SessionCaptureSpec {
                        harness: provider.into(),
                        model: None,
                        surface: "tui".into(),
                        cwd: home.into(),
                        repo: None,
                        worktree: None,
                        skill: None,
                        subjects: vec![],
                        graph: SessionGraphMembership::Independent,
                        work: None,
                    },
                )
                .unwrap();
                let store = crate::store::open_sqlite(&home.join("loopflow.db")).unwrap();
                let session = store
                    .session_for_artifact(&capture.artifact_key())
                    .unwrap()
                    .unwrap();
                let launcher = journal::current_lf_process_id().unwrap();
                launcher_as_step(&store, &launcher);
                let attachment = attachment::claim_session_attachment(
                    &store,
                    &session.id,
                    None,
                    &launcher,
                )
                .unwrap();
                let exit = ExitSettlement {
                    session: session.id.to_string(),
                    attachment,
                    provider: provider.into(),
                    client: provider == "codex",
                    cwd: home.into(),
                    capture_key: Some(capture.artifact_key()),
                };
                if reaped.is_some() {
                    // A reused PID proves both processes have exited. Force recovery
                    // to release the attachment before the holder gets the status.
                    let pid = std::process::id();
                    let birth = crate::process::os_process::process_started_at(pid).unwrap().unwrap();
                    store.record_attachment_holder(&session.id, &exit.attachment, pid, birth - 3600, true).unwrap();
                    let report = crate::harness::agent_process::reap_in(&store, |_| false).unwrap();
                    assert_eq!(report.settled, 1, "{report:?}");
                    assert!(store.session_attachment(&session.id).unwrap().unwrap().lf_process_id.is_none());
                }
                let settled = settle_exit(&exit, ExitStatus::from_raw(status));
                assert_eq!(store.agent_process(&exit.attachment.agent_process_id).unwrap().unwrap().exit_code, Some(i32::from(code)));
                assert_eq!(settled.code, code, "{status}");
                assert_eq!(settled.line, Some(format!("{provider} exited with {code}.")));
                assert_eq!(
                    step_end(&store, &launcher),
                    (Some(i32::from(code)), Some(outcome)),
                    "{status}"
                );
                let captured: String = store
                    .conn
                    .lock()
                    .unwrap()
                    .query_row(
                        "SELECT json_extract(payload,'$.evidence.outcome') FROM history.session_history
                         WHERE session_id=?1 AND json_extract(payload,'$.source')='terminal.json'",
                        [session.id.as_str()],
                        |r| r.get(0),
                    )
                    .unwrap();
                assert_eq!(captured, "failed", "{status}");
                Ok::<_, anyhow::Error>(())
            })
            .unwrap();
        }
    }

    #[test]
    fn settlement_preserves_takeover_capture_and_new_attachment() {
        let ledger = TestLedgerGuard::new();
        let home = ledger.home();
        journal::with_runtime(home, &["lf".into(), "-i".into()], || {
            let capture = crate::session_record::SessionRecorder::begin_at(
                home,
                SessionCaptureSpec {
                    harness: "claude".into(),
                    model: None,
                    surface: "tui".into(),
                    cwd: home.into(),
                    repo: None,
                    worktree: None,
                    skill: None,
                    subjects: vec![],
                    graph: SessionGraphMembership::Independent,
                    work: None,
                },
            )
            .unwrap();
            let store = crate::store::open_sqlite(&home.join("loopflow.db")).unwrap();
            let session = store
                .session_for_artifact(&capture.artifact_key())
                .unwrap()
                .unwrap();
            let launcher = journal::current_lf_process_id().unwrap();
            launcher_as_step(&store, &launcher);
            let attachment =
                attachment::claim_session_attachment(&store, &session.id, None, &launcher).unwrap();
            let exit = ExitSettlement {
                session: session.id.to_string(),
                attachment: attachment.clone(),
                provider: "claude".into(),
                client: false,
                cwd: home.into(),
                capture_key: Some(capture.artifact_key()),
            };
            attachment::finish_session_attachment(
                &store,
                &session.id,
                &attachment,
                "completed",
                Some(&Departure::Terminal {
                    to: Some("tmux %9".into()),
                }),
                || Ok(true),
            )
            .unwrap();
            let current = store.session_attachment(&session.id).unwrap();
            let next = attachment::claim_session_attachment(
                &store,
                &session.id,
                current.as_ref(),
                &store.test_lf_process(),
            )
            .unwrap();
            let before = store
                .agent_process(&next.agent_process_id)
                .unwrap()
                .unwrap();
            let settled = settle_exit(&exit, ExitStatus::from_raw(7 << 8));
            assert_eq!(settled.code, 0);
            assert!(settled.moved);
            assert!(settled
                .line
                .is_some_and(|line| line.contains("moved to tmux %9")));
            assert_eq!(
                store.session_attachment(&session.id).unwrap(),
                Some(next.clone())
            );
            let after = store
                .agent_process(&next.agent_process_id)
                .unwrap()
                .unwrap();
            assert_eq!(after.completed_at, before.completed_at);
            assert_eq!(step_end(&store, &launcher), (Some(0), Some("succeeded")));
            let terminal: serde_json::Value = serde_json::from_slice(
                &std::fs::read(capture.artifact_dir().join("terminal.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(terminal["outcome"], "completed");
            Ok::<_, anyhow::Error>(())
        })
        .unwrap();
    }
}
