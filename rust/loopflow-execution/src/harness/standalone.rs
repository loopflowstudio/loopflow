//! Native CLI launches that own a child process and temporary input, but no
//! Loopflow Process, Session, or Machine connection.

use anyhow::Result;
use loopflow_harness::HarnessKind;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Command, Stdio};

use super::{LaunchKind, Mode};
use crate::agent::{self, AgentConfig};
use crate::os_process::{foreground, ProcessGroupGuard};
use crate::process::CommandExit;

pub fn run(config: &AgentConfig, mode: Mode) -> Result<()> {
    let harness = config.agent.harness;
    anyhow::ensure!(
        super::launcher(harness).installed(),
        agent::missing_agent_message(harness)
    );
    let temp = tempfile::Builder::new().prefix("lf-chat-").tempdir()?;
    let cleanup = temp.path().to_owned();
    agent::register_interrupt_cleanup(move || {
        let _ = std::fs::remove_dir_all(&cleanup);
    });
    let context = temp.path().join("LOOPFLOW_OUTSIDE_GIT.md");
    let system = agent::system_prompt_with_structured_replies(config);
    std::fs::write(&context, &system)?;
    let prompt = &config.task_prompt;
    let model = config.agent.model.as_deref();
    let batch = mode == Mode::Headless;
    let mut command = Command::new(harness.as_str());
    agent::remove_caller_session_env(&mut command);
    command
        .env_remove("LOOPFLOW_DIRECTIVE_FILE")
        .env_remove(crate::ops::WORK_DECLARATION_ENV)
        .env_remove(crate::work::wave::context::WAVE_ID_ENV)
        .env_remove(crate::transport::STREAM_ENV);
    if let Some(cwd) = &config.cwd {
        command.current_dir(cwd).env("PWD", cwd);
    }
    super::configure_vendor_std_env(&mut command)?;
    if batch {
        command.stdin(Stdio::null());
        crate::terminal_host::remove_host_context(&mut command);
    }

    match harness {
        HarnessKind::Claude => {
            if batch {
                command.arg("-p");
            }
            command.args(agent::claude_options(config, model, Some(&context), mode));
            if !prompt.is_empty() {
                command.args(["--", prompt]);
            }
        }
        HarnessKind::Codex => {
            if batch {
                command.args(["exec", "--skip-git-repo-check"]);
            }
            command.args([
                "-c",
                &format!("developer_instructions={}", serde_json::to_string(&system)?),
            ]);
            if let Some(tier) = config.codex_service_tier {
                command.args(["-c", &format!("service_tier={:?}", tier.as_str())]);
            }
            if let Some(model) = model {
                command.args(["--model", model]);
            }
            if config.skips_permissions(mode) {
                command.arg("--dangerously-bypass-approvals-and-sandbox");
            }
            if !prompt.is_empty() {
                command.args(["--", prompt]);
            }
        }
        HarnessKind::OpenCode => {
            let kind = if batch {
                LaunchKind::Batch
            } else {
                LaunchKind::Chat
            };
            command.env(
                "OPENCODE_CONFIG_CONTENT",
                super::opencode::settings(
                    config,
                    config.cwd.as_deref(),
                    Some(&context),
                    kind,
                    None,
                )?,
            );
            if batch {
                command.args(["run", "--auto", "--standalone"]);
                if !prompt.is_empty() {
                    command.args(["--", prompt]);
                }
            } else {
                command.arg("--standalone");
                if !prompt.is_empty() {
                    command.args(["--prompt", prompt]);
                }
            }
        }
        HarnessKind::Pi => {
            command.args(super::pi::options(config, Some(&context)));
            if batch {
                command.arg("--print");
            }
            if !prompt.is_empty() {
                command.args(["--", prompt]);
            }
        }
        HarnessKind::Antigravity => {
            let agents = temp.path().join(".agents");
            std::fs::create_dir(&agents)?;
            std::fs::rename(&context, agents.join("AGENTS.md"))?;
            command.arg("--add-dir").arg(temp.path());
            if let Some(model) = model {
                command.args(["--model", model]);
            }
            if config.skips_permissions(mode) {
                command.arg("--dangerously-skip-permissions");
            }
            if batch || !prompt.is_empty() {
                command.args([if batch { "-p" } else { "-i" }, prompt]);
            }
        }
    }
    let terminal = if batch {
        None
    } else {
        foreground::hand_to(&mut command)
    };
    if terminal.is_none() {
        command.process_group(0);
    }
    let mut child = command.spawn()?;
    let group = ProcessGroupGuard::new(child.id());
    if let Some(terminal) = &terminal {
        terminal.lead(child.id());
    }
    let pid = child.id();
    let (status, _) = crate::os_process::wait_for_exit(&mut child, None, || {
        if let Some(terminal) = &terminal {
            terminal.follow_stop(pid, || {});
        }
    })?;
    group.disarm();
    if status.success() {
        Ok(())
    } else {
        let code = if foreground::interrupted(&status, None) {
            130
        } else {
            status
                .code()
                .or_else(|| status.signal().map(|signal| 128 + signal))
                .and_then(|code| u8::try_from(code).ok())
                .unwrap_or(1)
        };
        Err(CommandExit(code).into())
    }
}
