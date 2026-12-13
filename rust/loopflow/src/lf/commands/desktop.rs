//! `lf desktop`: Open a Work's shell from the terminal.
use anyhow::{Context, Result};
use loopflow_model::contract::WorkspaceList;

use super::read::Read;

/// View, start or close a Task shell through this Machine's server: a shell of
/// the Task's Workspace on the Machine that runs it. Close names the Machine
/// that started it.
pub fn shell(args: &crate::lf::desktop_inputs::ShellArgs) -> Result<()> {
    use loopflow_execution::engine::{Error, ErrorCode};
    use loopflow_execution::machine::{client, task::remote_task, wire::ServerOperation};

    let socket = loopflow_execution::machine::socket_path()?;
    let mut server = client::Connection::open_at(&socket)?;
    let (workspace_id, machine) = if let Some(workspace) = &args.workspace {
        (workspace.clone(), args.machine.clone())
    } else {
        let issue = args
            .issue
            .as_deref()
            .context("Expected Work or --workspace")?;
        let work_id = super::work_route::addressed_work(issue)?;
        let machine = match &args.started_on {
            Some(machine) => Some(machine.clone()),
            None => remote_task(work_id.as_str(), None)?.map(|route| route.machine_id),
        };
        let listed = server.query(Read::WorkspaceList {
            work_id: Some(work_id.clone()),
            machine: machine.clone(),
        })?;
        let list: WorkspaceList = serde_json::from_value(listed.result)
            .context("Loopflow server answered workspace.ls without Workspaces")?;
        let Some(workspace) = list.workspaces.into_iter().next() else {
            return Err(
                Error::new(ErrorCode::NotFound, format!("Work {issue} is not started"))
                    .with(serde_json::json!({ "reason": "not_started", "task_id": work_id }))
                    .into(),
            );
        };
        (workspace.id, machine)
    };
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
                .filter(|e| e.code == ErrorCode::NotFound);
            if let Some(ended) = ended {
                loopflow_execution::transport::report_shell_ended();
                if let Some(terminal) = ended
                    .data
                    .as_ref()
                    .and_then(|data| serde_json::from_value(data["terminal_id"].clone()).ok())
                {
                    loopflow_execution::transport::shell_history(&terminal)?;
                }
            }

            return Err(error);
        }
    };
    loopflow_execution::transport::relay_socket(client::redeem_terminal(&socket, issued)?, None)
}
