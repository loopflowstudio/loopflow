//! `lf server`: the resident server, its readiness and protocol, and the
//! entry another Machine reaches it through.
use crate::lf::ServerCommand;

use anyhow::Result;
use loopflow_execution::engine::select::select;
use loopflow_execution::machine::client::{service_is_stopped, Connection};
use loopflow_execution::read_stream::ReadingClock;
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub(super) fn connect_or_start() -> Result<Connection> {
    match Connection::open() {
        Err(error) if service_is_stopped(&error) => {
            loopflow_execution::installation::server::ensure()?;
            Connection::open()
        }
        connection => connection,
    }
}

/// `--select` on a subscription: the server sends whole readings, and one
/// prints only when its selected output changed or it answers a request.
struct Selected {
    paths: Vec<String>,
    clock: ReadingClock,
    printed: Option<[u8; 32]>,
}

impl Selected {
    fn new(read: &super::read::Read, paths: Vec<String>) -> Self {
        Self {
            paths,
            clock: read.reading_clock(),
            printed: None,
        }
    }

    /// Keep the selected paths of `frame`'s body; false when nothing to print.
    fn narrow(&mut self, frame: &mut serde_json::Value) -> Result<bool> {
        if let Some(body) = frame.get_mut("body").filter(|body| !body.is_null()) {
            *body = select(body, &self.paths);
        }
        let identity = self
            .clock
            .identity(frame["unavailable"].as_str(), frame.get("body"))?;
        let repeated = self.printed.replace(identity) == Some(identity);
        Ok(!repeated || !frame["answers"].is_null())
    }
}

/// Print one JSON line per reading. Closing stdin ends the CLI after its first frame.
pub(super) fn print_subscription(
    mut connection: Connection,
    read: super::read::Read,
    select: Option<Vec<String>>,
    project: impl Fn(&mut serde_json::Value),
) -> Result<()> {
    let mut selected = select.map(|paths| Selected::new(&read, paths));
    let id = connection.subscribe(read)?;
    let printed = Arc::new(AtomicBool::new(false));
    let closed = Arc::new(AtomicBool::new(false));
    {
        let (printed, closed) = (printed.clone(), closed.clone());
        std::thread::spawn(move || {
            let _ = io::copy(&mut io::stdin().lock(), &mut io::sink());
            closed.store(true, Ordering::SeqCst);
            if printed.load(Ordering::SeqCst) {
                std::process::exit(0);
            }
        });
    }
    let mut out = io::stdout().lock();
    while let Some(mut frame) = connection.reading(&id)? {
        if let Some(selected) = &mut selected {
            if !selected.narrow(&mut frame)? {
                continue;
            }
        }
        project(&mut frame);
        serde_json::to_writer(&mut out, &frame)?;
        if let Err(error) = writeln!(out).and_then(|()| out.flush()) {
            if error.kind() == io::ErrorKind::BrokenPipe {
                break;
            }
            return Err(error.into());
        }
        printed.store(true, Ordering::SeqCst);
        if closed.load(Ordering::SeqCst) {
            break;
        }
    }
    Ok(())
}

pub fn run(command: &ServerCommand, json: bool) -> anyhow::Result<()> {
    use loopflow_execution::installation::server::{self, StartMode};
    match command {
        ServerCommand::Hold => server::set_start_mode(StartMode::Held),
        ServerCommand::Resume => server::set_start_mode(StartMode::Normal),
        ServerCommand::Receipt {
            request_id,
            task,
            origin_machine,
            ..
        } => {
            let read = super::read::Read::CreationGet {
                creation_id: request_id.clone(),
                work_id: task.clone(),
                machine: origin_machine.clone(),
            };
            println!("{}", serde_json::to_string_pretty(&read.read()?)?);
            Ok(())
        }
        ServerCommand::Shell {
            workspace,
            machine,
            id,
            bootstrap,
        } => shell(workspace, machine, id, bootstrap.as_deref()),
        ServerCommand::Restart => {
            use loopflow_execution::installation::server;
            server::delegate_selected()?;
            println!("{}", serde_json::to_string(&server::restart()?)?);
            Ok(())
        }
        ServerCommand::Run => crate::server::run(),
        ServerCommand::Connect => crate::server::connect::run(),
        ServerCommand::Status { diagnostics: false } => {
            println!(
                "{}",
                serde_json::to_string(&loopflow_execution::machine::client::status()?)?
            );
            Ok(())
        }
        ServerCommand::Status { diagnostics: true } => {
            let mut connection = loopflow_execution::machine::client::Connection::open()?;
            let answer = connection.request(crate::server::wire::Operation::Server(
                crate::server::wire::ServerOperation::ServerDiagnostics {},
            ))?;
            let diagnostics: crate::server::wire::ServerDiagnostics =
                serde_json::from_value(answer.result)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&diagnostics)?);
            } else {
                println!(
                    "threads: {}\nstore_opens: {}\nspawns: {}\nheld_facts: {}",
                    diagnostics.threads,
                    diagnostics.store_opens,
                    diagnostics.spawns,
                    diagnostics.held_facts,
                );
            }
            Ok(())
        }
        ServerCommand::Mobile { off, status } => {
            if *status {
                println!(
                    "{}",
                    serde_json::to_string(&crate::server::mobile::status()?)?
                );
            } else if *off {
                crate::server::mobile::disable()?;
                println!("Mobile access is off");
            } else {
                println!(
                    "{}",
                    serde_json::to_string(&crate::server::mobile::enable()?)?
                );
            }
            Ok(())
        }
        ServerCommand::Describe {} if json => {
            println!(
                "{}",
                serde_json::to_string_pretty(&crate::server::schema::describe())?
            );
            Ok(())
        }
        ServerCommand::Describe {} => {
            println!("{}", crate::server::schema::summary());
            Ok(())
        }
    }
}

/// A missing route says nothing about whether the named terminal is still running.
pub(super) fn missing_resource<'a>(
    error: &'a anyhow::Error,
    key: &str,
    id: &str,
) -> Option<&'a serde_json::Value> {
    use loopflow_execution::engine::{Error, ErrorCode};
    let refusal = error.downcast_ref::<Error>()?;
    let data = refusal.data.as_ref()?;
    (refusal.code == ErrorCode::NotFound && data[key].as_str() == Some(id)).then_some(data)
}

fn shell(
    workspace: &loopflow_model::id::WorkspaceId,
    machine: &loopflow_model::durable::MachineId,
    id: &str,
    bootstrap: Option<&str>,
) -> Result<()> {
    use anyhow::Context;
    use loopflow_execution::machine::{
        client,
        wire::{ServerOperation, SessionAttached},
    };
    use loopflow_execution::transport;

    let socket = loopflow_execution::machine::socket_path()?;
    let mut server = Connection::open_at(&socket)?;
    if let Some(bootstrap) = bootstrap {
        let (rows, cols) = transport::size();
        server.request(ServerOperation::WorkspaceShellStart {
            workspace_id: workspace.clone(),
            machine: Some(machine.clone()),
            shell_id: id.to_owned(),
            rows,
            cols,
            bootstrap: Some(bootstrap.to_owned()),
            command: Vec::new(),
        })?;
    }
    let name = format!("{workspace}.{id}");
    let attach = ServerOperation::WorkspaceShellAttach {
        workspace_id: workspace.clone(),
        machine: Some(machine.clone()),
        shell_id: id.to_owned(),
    };
    let ticket = move |server: &mut Connection| -> Result<SessionAttached> {
        serde_json::from_value(server.query(&attach)?.result)
            .context("Loopflow server answered workspace.shell.attach without a ticket")
    };
    let issued = match ticket(&mut server) {
        Ok(issued) => issued,
        Err(error) => {
            if let Some(data) = missing_resource(&error, "shell_id", &name) {
                transport::report_shell_ended();
                if let Ok(terminal) = serde_json::from_value(data["terminal_id"].clone()) {
                    transport::shell_history(&terminal)?;
                }
            }
            return Err(error);
        }
    };
    let owner = issued.terminal_id.clone();
    transport::relay_socket(
        client::redeem_terminal(&socket, issued)?,
        transport::TicketView::Shell,
        move || {
            let mut server = Connection::open_at(&socket)?;
            server.set_read_timeout(Some(client::HANDSHAKE))?;
            let next = match ticket(&mut server) {
                Err(error) if missing_resource(&error, "shell_id", &name).is_some() => {
                    return Ok(None)
                }
                answer => answer?,
            };
            if next.terminal_id != owner {
                return Ok(None);
            }
            client::redeem_terminal(&socket, next).map(Some)
        },
    )
}

#[cfg(test)]
mod tests {
    use super::Selected;
    use crate::lf::commands::read::Read;
    use serde_json::json;

    #[test]
    fn a_selected_subscription_is_quiet_for_changes_outside_the_selection() {
        let mut selected = Selected::new(&Read::MachineDoctor {}, vec!["task.title".into()]);
        let mut shows = |title: &str, state: &str, answers: serde_json::Value| {
            let mut frame = json!({"answers": answers, "unavailable": null,
                "body": {"task": {"title": title}, "state": state}});
            selected
                .narrow(&mut frame)
                .unwrap()
                .then_some(frame["body"].take())
        };
        let first = json!({"task": {"title": "One"}});
        assert_eq!(shows("One", "waiting", json!(null)), Some(first.clone()));
        assert_eq!(shows("One", "working", json!(null)), None);
        assert_eq!(shows("One", "working", json!(1)), Some(first));
        assert!(shows("Two", "working", json!(null)).is_some());
    }
}
