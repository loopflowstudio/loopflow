//! `lf server`: the resident server, its readiness and protocol, and the
//! entry another Machine reaches it through.
use crate::lf::ServerCommand;

use anyhow::Result;
use loopflow_execution::machine::client::{service_is_stopped, Connection};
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

/// Print one JSON line per reading. Closing stdin ends the CLI after its first frame.
pub(super) fn print_subscription(
    mut connection: Connection,
    read: super::read::Read,
    select: Option<Vec<String>>,
    project: impl Fn(&mut serde_json::Value),
) -> Result<()> {
    let id = connection.subscribe(read, select)?;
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
    match command {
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
