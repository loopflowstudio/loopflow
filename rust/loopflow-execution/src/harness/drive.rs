//! One headless provider turn from an already admitted launch.
use super::Launch;
use crate::agent::{AgentFailure, AgentProcessResult, ProcessConfig};
use crate::error::CoreError;
use crate::git::turn_snapshots::{self, Boundary};
use loopflow_model::{
    chat::types::{ConversationEvent, Lifecycle, UNANSWERED_QUESTION},
    id::AgentSessionId,
};
use std::io::Write;
use std::time::Duration;

pub fn run(launch: &Launch<'_>, process: &ProcessConfig) -> Result<AgentProcessResult, CoreError> {
    let runtime = process.runtime.as_ref();
    let provider = launch.harness.kind().as_str();
    let mut config = launch.config.clone();
    let prompt = std::mem::take(&mut config.task_prompt);
    let launch_worktree = config.cwd.clone().or_else(|| std::env::current_dir().ok());
    if let Some(cwd) = launch_worktree.as_deref() {
        super::common::prepare_scratch(cwd);
        crate::ops::git_operation::prepare_agent_process(cwd)
            .map_err(|error| CoreError::ExecutionFailed(error.to_string()))?;
    }
    crate::runtime::block_on(async {
        let (event_tx, mut event_rx) = tokio::sync::mpsc::unbounded_channel();
        let launch = Launch {
            config: &config,
            ..*launch
        };
        let mut harness = launch.harness.driver(&launch, event_tx);
        harness.set_runtime(process.runtime.clone());
        if let Err(error) = harness.start().await {
            harness.stop().await.map_err(|cleanup| {
                CoreError::ExecutionFailed(format!("{error}; cleanup failed: {cleanup}"))
            })?;
            return launch_failure(error, harness.agent_session());
        }
        let agent_session = harness.agent_session();
        if let Some(runtime) = runtime {
            runtime.observe_provider(agent_session.clone());
        }

        let capture = |boundary, turn_id: Option<&str>| {
            if let Some(cwd) = &launch_worktree {
                let session = launch.recording.session.as_str().into();
                super::dispatch::off_reactor(|| {
                    turn_snapshots::record(&launch.recording.store, cwd, session, boundary, turn_id)
                });
            }
        };
        capture(Boundary::Start, None);
        let mut completed_turn = None;
        let drive = async {
            if let Err(error) = harness.send_input(&prompt).await {
                return launch_failure(error, harness.agent_session());
            }
            let mut stdout = String::new();
            let mut stderr = String::new();
            let mut failure = None;
            let mut unanswered_question = false;
            let mut input_tick = tokio::time::interval(Duration::from_millis(250));
            input_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut activity_tick =
                tokio::time::interval(crate::session_record::activity::SAMPLE_INTERVAL);
            activity_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let exit_code = loop {
                tokio::select! {
                    _ = input_tick.tick(), if process.task_input.is_some() => {
                        process.task_input.as_ref().expect("Task input is enabled")
                            .poll(harness.as_mut()).await
                            .map_err(|error| CoreError::ExecutionFailed(error.to_string()))?;
                    }
                    _ = activity_tick.tick(), if runtime.is_some() => {
                        if let Some(runtime) = runtime { runtime.observe_activity(harness.pid()).await; }
                    }
                    event = event_rx.recv() => {
                        let Some(event) = event else {
                            report(
                                "provider_transport",
                                &format!("{provider} event stream closed"),
                                Some(AgentFailure::Transport),
                                &mut stderr,
                                &mut failure,
                            );
                            break 1;
                        };
                        if let Some(runtime) = runtime {
                            runtime.observe_provider(harness.agent_session());
                            runtime.record_conversation(event.clone());
                        }
                        match event {
                            ConversationEvent::TextDelta { content, .. } => {
                                stdout.push_str(&content);
                                if process.stream {
                                    print!("{content}");
                                    let _ = std::io::stdout().flush();
                                }
                            }
                            ConversationEvent::Error { code, message, .. } => {
                                if code == UNANSWERED_QUESTION && !unanswered_question {
                                    unanswered_question = true;
                                    // Codex waits for a reply or an interrupt before settling the turn.
                                    if launch.harness.kind() == loopflow_harness::HarnessKind::Codex {
                                        let _ = harness.interrupt().await;
                                    }
                                }
                                report(
                                    &code,
                                    &message,
                                    launch.harness.classify_failure(&code, &message),
                                    &mut stderr,
                                    &mut failure,
                                );
                                if launch.harness.terminal_error(&code) {
                                    break 1;
                                }
                            }
                            ConversationEvent::TurnCompleted { status, turn_id } => {
                                // Only these drivers emit the transcript's own turn ID.
                                if matches!(launch.harness.kind(), loopflow_harness::HarnessKind::Codex | loopflow_harness::HarnessKind::OpenCode) {
                                    completed_turn = Some(turn_id);
                                }
                                break match status {
                                    Lifecycle::Completed => 0,
                                    Lifecycle::Interrupted => 130,
                                    _ => 1,
                                };
                            }
                            _ => {}
                        }
                    }
                }
            };
            // Keep the trailing events in history, but don't let an app-server
            // closing after a completed turn change how that turn is retried.
            if let Some(runtime) = runtime {
                while let Ok(event) = event_rx.try_recv() {
                    runtime.record_conversation(event);
                }
            }
            if process.stream && !stdout.ends_with('\n') {
                println!();
            }
            Ok(AgentProcessResult {
                exit_code,
                stdout,
                stderr,
                agent_session: harness.agent_session(),
                // A turn the provider finished was served, whatever an error
                // said along the way.
                failure: failure.filter(|_| exit_code != 0 && !unanswered_question),
            })
        };
        let result = match process.timeout {
            Some(timeout) => match tokio::time::timeout(timeout, drive).await {
                Ok(result) => result,
                Err(_) => Err(CoreError::ExecutionFailed(format!(
                    "agent timed out after {}ms",
                    timeout.as_millis()
                ))),
            },
            None => drive.await,
        };
        let stopped = harness.stop().await;
        capture(Boundary::End, completed_turn.as_deref());
        stopped.map_err(|error| CoreError::ExecutionFailed(error.to_string()))?;
        result
    })
}

fn launch_failure(
    error: anyhow::Error,
    agent_session: Option<AgentSessionId>,
) -> Result<AgentProcessResult, CoreError> {
    match error.downcast_ref::<AgentFailure>().copied() {
        Some(failure) => Ok(AgentProcessResult {
            exit_code: 1,
            stderr: format!("{error}\n"),
            agent_session,
            failure: Some(failure),
            ..Default::default()
        }),
        None => Err(CoreError::ExecutionFailed(error.to_string())),
    }
}

/// Keep an error the provider reported: its text is what a person reads as
/// the reason, and the gravest failure of the turn decides what happens next.
fn report(
    code: &str,
    message: &str,
    cause: Option<AgentFailure>,
    stderr: &mut String,
    failure: &mut Option<AgentFailure>,
) {
    stderr.push_str(&format!("{code}: {message}\n"));
    if let Some(cause) = cause {
        *failure = Some(failure.map_or(cause, |prior| prior.graver(cause)));
    }
}
