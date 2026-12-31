//! Display a Workspace comparison through Git's pager or configured difftool.
use std::io::{IsTerminal, Write};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{Context, Result};

use super::{read::Read, work_route};
use loopflow_execution::engine::{Error, ErrorCode};
use loopflow_execution::ops::workspace::files::{WorkspaceChangesSnapshot, WorkspaceDiffSnapshot};
use loopflow_model::contract::{Workspace, WorkspaceList};
use loopflow_model::durable::MachineId;
use loopflow_model::id::WorkspaceId;

fn resolve(issue: &str) -> Result<(Option<MachineId>, Workspace)> {
    let work = work_route::addressed_work(issue)?;
    let (machine, result) = Read::WorkspaceList {
        work_id: Some(work.clone()),
        machine: None,
    }
    .read_with_source()?;
    let list: WorkspaceList = serde_json::from_value(result)?;
    let workspace = list.workspaces.into_iter().next().ok_or_else(|| {
        Error::new(ErrorCode::NotFound, format!("Task {issue} is not started"))
            .with(serde_json::json!({"reason":"not_started", "task_id":work}))
    })?;
    Ok((machine, workspace))
}

fn changes(
    machine: Option<MachineId>,
    workspace_id: WorkspaceId,
    base: &str,
    head: Option<&str>,
) -> Result<WorkspaceChangesSnapshot> {
    Ok(serde_json::from_value(
        Read::WorkspaceChanges {
            workspace_id,
            machine,
            base: base.to_owned(),
            head: head.map(str::to_owned),
        }
        .read()?,
    )?)
}

pub fn list(issue: &str, base: &str, head: Option<&str>, json: bool) -> Result<()> {
    let (machine, workspace) = resolve(issue)?;
    let snapshot = changes(machine, workspace.id, base, head)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&snapshot)?);
    } else if snapshot.files.is_empty() {
        println!("{} has no changes from its recorded base", issue);
    } else {
        for file in snapshot.files {
            let mut states = Vec::new();
            if file.committed {
                states.push("committed");
            }
            if file.staged {
                states.push("staged");
            }
            if file.unstaged {
                states.push("unstaged");
            }
            if file.untracked {
                states.push("untracked");
            }
            println!("{}\t{}", states.join(","), file.path);
        }
    }
    Ok(())
}

pub fn run(
    issue: &str,
    path: Option<&str>,
    base: &str,
    head: Option<&str>,
    draft: Option<&str>,
    json: bool,
    difftool: bool,
) -> Result<()> {
    let (machine, workspace) = resolve(issue)?;
    if difftool {
        anyhow::ensure!(
            machine.is_none(),
            "--difftool requires a Workspace on this Machine"
        );
        let changes = changes(machine, workspace.id, base, head)?;
        let mut command = Command::new("git");
        command
            .current_dir(&workspace.path)
            .arg("difftool")
            .arg(&changes.base_commit);
        if head.is_some() {
            command.arg(&changes.head_commit);
        }
        command.arg("--").args(path);
        return Err(command.exec()).context("start Git's configured difftool");
    }
    let local = machine.is_none();
    let snapshot: WorkspaceDiffSnapshot = serde_json::from_value(
        Read::WorkspaceDiff {
            workspace_id: workspace.id,
            machine,
            path: path.map(str::to_owned),
            base: base.into(),
            draft: draft.map(str::to_owned),
            head: head.map(str::to_owned),
        }
        .read()?,
    )?;
    if json {
        println!("{}", serde_json::to_string_pretty(&snapshot)?);
    } else {
        if local && std::io::stdout().is_terminal() {
            page(Path::new(&workspace.path), &snapshot.patch)?;
        } else {
            std::io::stdout().write_all(snapshot.patch.as_bytes())?;
        }
        if snapshot.truncated {
            eprintln!("\n[diff truncated at 1 MB]");
        }
    }
    Ok(())
}

fn page(checkout: &Path, patch: &str) -> Result<()> {
    let pager = Command::new("git")
        .current_dir(checkout)
        .args(["var", "GIT_PAGER"])
        .output()?;
    anyhow::ensure!(pager.status.success(), "Git could not select its pager");
    let pager = String::from_utf8(pager.stdout)?;
    let mut command = Command::new("/bin/sh");
    command
        .current_dir(checkout)
        .args(["-c", pager.trim()])
        .stdin(Stdio::piped());
    if std::env::var_os("LESS").is_none() {
        command.env("LESS", "FRX");
    }
    let mut child = command.spawn().context("start Git's selected pager")?;
    let written = child
        .stdin
        .take()
        .context("Pager input is unavailable")?
        .write_all(patch.as_bytes());
    let status = child.wait()?;
    if let Err(error) = written {
        if error.kind() != std::io::ErrorKind::BrokenPipe {
            return Err(error.into());
        }
    }
    anyhow::ensure!(
        status.success(),
        "Git's selected pager exited with {status}"
    );
    Ok(())
}
