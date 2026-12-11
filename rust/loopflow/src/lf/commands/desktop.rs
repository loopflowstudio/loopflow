//! `lf desktop`: this Machine's repository selection and the private Task shell viewer.
use anyhow::{Context, Result};
use loopflow_model::contract::WorkspaceList;
use std::path::Path;

use super::read::Read;

/// View, start or close a Task shell through this Machine's server: a shell of
/// the Task's Workspace on the Machine that runs it. Close names the Machine
/// that started it.
pub fn shell(args: &crate::lf::desktop_inputs::ShellArgs) -> Result<()> {
    use loopflow_execution::engine::{Error, ErrorCode};
    use loopflow_execution::machine::{client, task::remote_task, wire::ServerOperation};

    let work_id = super::work_route::addressed_work(&args.issue)?;
    let machine = match &args.started_on {
        Some(machine) => Some(machine.clone()),
        None => remote_task(work_id.as_str(), None)?.map(|route| route.machine_id),
    };
    let socket = loopflow_execution::machine::socket_path()?;
    let mut server = client::Connection::open_at(&socket)?;
    let listed = server.query(Read::WorkspaceList {
        work_id: Some(work_id.clone()),
        machine: machine.clone(),
    })?;
    let list: WorkspaceList = serde_json::from_value(listed.result)
        .context("Loopflow server answered workspace.ls without Workspaces")?;
    let Some(workspace) = list.workspaces.into_iter().next() else {
        return Err(Error::new(
            ErrorCode::NotFound,
            format!("Task {} is not started", args.issue),
        )
        .with(serde_json::json!({ "reason": "not_started", "task_id": work_id }))
        .into());
    };
    let workspace_id = workspace.id;
    if args.close {
        server.request(ServerOperation::WorkspaceShellClose {
            workspace_id,
            machine,
            shell_id: args.id.clone(),
        })?;
        return Ok(());
    }
    if args.create {
        let (rows, cols) = loopflow_execution::transport::size();
        server.request(ServerOperation::WorkspaceShellStart {
            workspace_id: workspace_id.clone(),
            machine: machine.clone(),
            shell_id: args.id.clone(),
            rows,
            cols,
            bootstrap: args.bootstrap.clone(),
            command: args.command.clone(),
        })?;
    }
    let attached = server.query(ServerOperation::WorkspaceShellAttach {
        workspace_id,
        machine,
        shell_id: args.id.clone(),
    });
    let issued = match attached {
        Ok(answer) => serde_json::from_value(answer.result)
            .context("Loopflow server answered workspace.shell.attach without a ticket")?,
        Err(error) => {
            // An ended shell here still paints its last screen.
            let ended = error
                .downcast_ref::<Error>()
                .filter(|e| e.code == ErrorCode::NotFound)
                .and_then(|e| serde_json::from_value(e.data.as_ref()?["terminal_id"].clone()).ok());
            if let Some(terminal) = ended {
                loopflow_execution::transport::shell_history(&terminal)?;
            }
            return Err(error);
        }
    };
    loopflow_execution::transport::relay_socket(client::redeem_terminal(&socket, issued)?, None)
}

pub(crate) fn write_portfolio(
    command: Option<&crate::lf::PortfolioArgs>,
    json: bool,
    directory: &Path,
    io: &mut loopflow_execution::command::CommandIo<'_>,
) -> Result<()> {
    let portfolio = match command {
        Some(command) => loopflow_execution::portfolio::change(&command.to_action(), directory)?,
        None => loopflow_execution::portfolio::read_in(directory)?,
    };
    if json {
        writeln!(io.output, "{}", serde_json::to_string(&portfolio)?)?;
    } else {
        writeln!(io.output, "{:?}: {}", portfolio.mode, portfolio.root)?;
        if let Some(error) = portfolio.error {
            writeln!(io.error, "{error}")?;
        }
        for repo in portfolio.repos {
            writeln!(
                io.output,
                "{}{}",
                repo.path,
                repo.error
                    .map(|error| format!(" — {error}"))
                    .unwrap_or_default()
            )?;
        }
    }
    Ok(())
}
