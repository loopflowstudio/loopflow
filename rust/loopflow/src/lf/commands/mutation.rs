//! Ordinary mutations shared by CLI dispatch and server requests.
use loopflow_execution::command::CommandIo;
use std::io::Read;
use std::path::Path;

use crate::lf::{Cli, Commands, TaskCommand};
use anyhow::{Context, Result};

pub fn accepts(cli: &Cli) -> bool {
    match &cli.command {
        Some(Commands::Task { cmd }) => matches!(
            cmd,
            TaskCommand::Create(crate::lf::TaskCreateArgs {
                session: Some(_),
                run: false,
                ..
            }) | TaskCommand::Claim { .. }
                | TaskCommand::Unassign { .. }
                | TaskCommand::Reopen { .. }
                | TaskCommand::Complete { .. }
                | TaskCommand::Abandon { .. }
                | TaskCommand::Update { .. }
                | TaskCommand::Attend { .. }
                | TaskCommand::Unattend { .. }
                | TaskCommand::Link {
                    cmd: crate::lf::LinkCommand::Add { .. } | crate::lf::LinkCommand::Rm { .. }
                }
                | TaskCommand::Move { .. }
        ),
        Some(Commands::Session { cmd }) => super::session::is_mutation(cmd),
        Some(Commands::Flow {
            cmd: crate::lf::FlowCommand::Customize { .. },
        }) => true,
        _ => false,
    }
}

/// Routing, selection, defaults, effects and output for one admitted command.
/// The CLI owns its Process; a served request owns no execution lifetime.
pub fn run(cli: &Cli, args: &[String], directory: &Path, io: &mut CommandIo<'_>) -> Result<()> {
    let mut diagnostics = Vec::new();
    let result = loopflow_execution::journal::request::diagnostics(&mut diagnostics, || {
        execute(cli, args, directory, io)
    });
    io.error.write_all(&diagnostics)?;
    result
}

fn execute(cli: &Cli, args: &[String], directory: &Path, io: &mut CommandIo<'_>) -> Result<()> {
    let _settings = loopflow_execution::config::settings::select_invocation(cli.setting_values()?);
    let machine_local = matches!(
        cli.command,
        Some(Commands::Task {
            cmd: TaskCommand::Attend { .. } | TaskCommand::Unattend { .. },
        })
    );
    if !machine_local {
        if let Some(forward) = super::work_route::forward(cli, args, directory)? {
            return forward.run(cli, directory, io);
        }
    }
    // Sessions select their own Work. Other
    // commands retain the CLI's explicit Task placement without changing
    // process cwd.
    let binding = if !machine_local && !matches!(cli.command, Some(Commands::Session { .. })) {
        cli.task
            .as_deref()
            .map(|task| {
                let repo = selected_task_repository(cli, directory, Some(task))?;
                loopflow_execution::runtime::block_on(async {
                    let store = loopflow_execution::store::open_existing_store()
                        .await?
                        .context("planning registry unavailable")?;
                    loopflow_execution::ops::resolve_work_binding(
                        &std::sync::Arc::new(store),
                        &repo,
                        &format!("task:{task}"),
                    )
                    .await
                    .map_err(anyhow::Error::from)
                })
            })
            .transpose()?
    } else {
        None
    };
    let directory = binding
        .as_ref()
        .map(|binding| cli.cwd.as_deref().unwrap_or(&binding.cwd))
        .unwrap_or(directory);
    local(cli, directory, io)
}

fn local(cli: &Cli, directory: &Path, io: &mut CommandIo<'_>) -> Result<()> {
    let json = cli.json;
    match cli.command.as_ref().context("missing mutation")? {
        Commands::Task { cmd } => {
            let repo = selected_task_repository(cli, directory, cmd.selector())?;
            task(&repo, cmd, io, json)
        }
        Commands::Session { cmd } => super::session::mutate(cli, directory, cmd, io),
        Commands::Flow {
            cmd: crate::lf::FlowCommand::Customize { name },
        } => {
            let customized = super::graph::customize(name, directory)?;
            if json {
                writeln!(io.output, "{}", serde_json::to_string(&customized)?)?;
            } else {
                writeln!(io.output, "{}", customized.path.display())?;
            }
            Ok(())
        }
        _ => anyhow::bail!("not a shared mutation"),
    }
}

fn task(repo: &Path, command: &TaskCommand, io: &mut CommandIo<'_>, json: bool) -> Result<()> {
    match command {
        TaskCommand::Create(_) => super::task_create::create(repo, command, io, false, None, json),
        TaskCommand::Claim { issue } | TaskCommand::Unassign { issue } => {
            use super::write::{Write, WriteResult};
            use loopflow_execution::ops::task_ownership::render;
            let work_id = loopflow_execution::ops::task::admission_work(repo, issue)?;
            let write = match command {
                TaskCommand::Claim { .. } => Write::WorkClaim { work_id },
                _ => Write::WorkUnassign { work_id },
            };
            // A Task whose ownership another Machine writes is changed there.
            let (WriteResult::WorkClaim(ownership) | WriteResult::WorkUnassign(ownership)) =
                write.run()?
            else {
                unreachable!("an ownership write answers with ownership")
            };
            if json {
                writeln!(io.output, "{}", serde_json::to_string(&ownership)?)?;
            } else {
                writeln!(io.output, "{}", render(&ownership))?;
            }
            Ok(())
        }
        TaskCommand::Reopen { issue, reason } => {
            let task = loopflow_execution::ops::task::task_reopen(issue, reason.as_deref())?;
            if json {
                writeln!(io.output, "{}", serde_json::to_string_pretty(&task)?)?;
            } else {
                writeln!(
                    io.output,
                    "{}: reopened; its Graph unchanged",
                    super::work::label(&task.id)?
                )?;
            }
            Ok(())
        }
        TaskCommand::Complete {
            issue,
            children,
            reason,
        } => {
            use loopflow_execution::ops::task::TaskCompletion;
            let completion = loopflow_execution::ops::task::task_complete(
                repo,
                issue,
                reason.as_deref(),
                children
                    .map(loopflow_storage::sqlite::children::ChildChoice::any)
                    .as_ref(),
            )?;
            if json {
                let completed = super::waves::task_completed(completion)?;
                writeln!(io.output, "{}", serde_json::to_string_pretty(&completed)?)?;
                return Ok(());
            }
            match completion {
                TaskCompletion::Waiting { label, wait, .. } => {
                    writeln!(io.output, "{label}: {wait}")?
                }
                TaskCompletion::Done { label, settled, .. } => {
                    writeln!(io.output, "{label} done")?;
                    let destination = settled
                        .rehomed_to
                        .as_ref()
                        .map(super::work::label)
                        .transpose()?;
                    write_child_completions(
                        io.output,
                        &settled.children,
                        destination.as_deref(),
                        1,
                    )?;
                }
            }
            Ok(())
        }
        TaskCommand::Abandon {
            issue,
            children,
            reason,
            force,
        } => {
            let work = super::work::lookup(repo, issue)?
                .with_context(|| format!("unknown Work {issue:?}"))?;
            anyhow::ensure!(
                !work.is_repository(),
                "the repository root has no Work lifecycle"
            );
            let outcome = loopflow_execution::ops::task::task_abandon(
                repo,
                issue,
                *force,
                children
                    .map(loopflow_storage::sqlite::children::ChildChoice::any)
                    .as_ref(),
                reason.as_deref(),
            )?;
            if json {
                let work = super::work::lookup(repo, work.id.as_str())?.context("unknown Work")?;
                return super::work::print(&work, true, io);
            }
            match outcome.retained {
                Some(sentence) => writeln!(io.output, "{sentence}")?,
                None => writeln!(io.output, "{}: canceled", outcome.label)?,
            }
            Ok(())
        }
        TaskCommand::Link {
            cmd:
                crate::lf::LinkCommand::Add {
                    issue,
                    target,
                    project,
                },
        } => {
            let work =
                super::work::change_project_link(repo, issue, target, project.as_deref(), false)?;
            super::work::print(&work, json, io)
        }
        TaskCommand::Link {
            cmd: crate::lf::LinkCommand::Rm { issue, target },
        } => {
            let work = super::work::change_project_link(repo, issue, target, None, true)?;
            super::work::print(&work, json, io)
        }
        TaskCommand::Attend { issue } | TaskCommand::Unattend { issue } => {
            let attended = matches!(command, TaskCommand::Attend { .. });
            let execution = super::work::set_attended(repo, issue, attended)?;
            if json {
                writeln!(io.output, "{}", serde_json::to_string(&execution)?)?;
            } else {
                // The route resolves a typed name to its ID; answer with the name.
                let name = super::work::name(repo, issue)?;
                let verb = if execution.attended {
                    "Attending"
                } else {
                    "Unattended"
                };
                writeln!(io.output, "{verb} {name}.")?;
            }
            Ok(())
        }
        TaskCommand::Update {
            issue,
            title,
            name,
            notes,
            edit,
            rank,
            assignee,
            parent,
            auto,
            reason,
        } => {
            use loopflow_model::plan::PlanField;
            let selected = super::work::lookup_for_edit(repo, issue)?;
            let notes = if *edit {
                Some(super::work::edited_description(
                    repo,
                    selected
                        .as_ref()
                        .context("unknown Work")?
                        .description
                        .as_deref(),
                )?)
            } else {
                notes
                    .as_deref()
                    .map(|text| super::work::text_or_stdin(text, io.input))
                    .transpose()?
            };
            let id = match selected {
                Some(work) => work.id,
                _ => {
                    let (_, task) = loopflow_execution::runtime::block_on(
                        loopflow_execution::ops::task::resolve_saved_task(repo, None, issue),
                    )?;
                    task.id
                }
            };
            let mut fields = Vec::new();
            if let Some(name) = name {
                fields.push(PlanField::ShortName((name != "none").then(|| name.clone())));
            }
            if let Some(title) = title {
                anyhow::ensure!(!title.trim().is_empty(), "Work title cannot be empty");
                fields.push(PlanField::Title(Some(title.clone())));
            }
            if let Some(notes) = notes {
                fields.push(PlanField::Description(Some(notes)));
            }
            if let Some(assignee) = assignee {
                fields.push(PlanField::Assignee(Some(assignee.clone())));
            }
            let edits = !fields.is_empty() || parent.is_some() || rank.is_some();
            let said = match auto {
                Some(crate::lf::AutoSwitch::On) => {
                    let task =
                        loopflow_execution::ops::task::auto::on(id.as_str(), reason.as_deref())?
                            .with_context(|| format!("{issue} cannot run on its own"))?;
                    Some(format!("{}: auto on", task.identifier))
                }
                // A Task another Machine runs is set there.
                Some(crate::lf::AutoSwitch::Off) => {
                    let identifier = loopflow_execution::machine::task::read_registry()?
                        .context("Work registry is absent")?
                        .task(&id)?
                        .with_context(|| format!("Work {id} was not found"))?
                        .identifier;
                    let super::write::WriteResult::WorkAuto(change) =
                        super::write::Write::WorkAuto {
                            work_id: id.clone(),
                            auto: false,
                            reason: reason.clone(),
                            machine: None,
                        }
                        .run()?
                    else {
                        unreachable!("work.auto answers with what it changed")
                    };
                    let off = loopflow_execution::engine::task::AutoOff {
                        issue: identifier,
                        was_on: change.was_on,
                    };
                    Some(off.render())
                }
                None => None,
            };
            // Setting only auto answers with what changed; `--json` reads the Work.
            let work = match said {
                Some(said) if !edits && !json => {
                    writeln!(io.output, "{said}")?;
                    return Ok(());
                }
                Some(_) if !edits => {
                    super::work::lookup(repo, id.as_str())?.context("unknown Work")?
                }
                _ => super::work::update(repo, &id, fields, parent.as_deref(), *rank)?,
            };
            super::work::print(&work, json, io)
        }
        TaskCommand::Move { issue, machine, .. } => {
            let work = super::work_route::addressed_work(issue)?;
            let ownership = loopflow_execution::ops::work_move::move_task(
                &work,
                machine,
                None,
                super::write::continue_work,
            )?;
            if json {
                writeln!(io.output, "{}", serde_json::to_string(&ownership)?)?;
            }
            Ok(())
        }
        _ => unreachable!("accepts selects Task mutations"),
    }
}

pub fn task_edit_update(
    title: &Option<String>,
    notes: &Option<String>,
    rank: Option<u32>,
    assignee: &Option<String>,
) -> loopflow_storage::work::task::TaskUpdate {
    loopflow_storage::work::task::TaskUpdate {
        title: title.clone(),
        description: notes.clone(),
        rank,
        assignee: assignee.clone().map(Some),
        parent: None,
    }
}

pub fn selected_task_repository(
    cli: &Cli,
    directory: &Path,
    selector: Option<&str>,
) -> anyhow::Result<std::path::PathBuf> {
    let repo = loopflow_execution::ops::task::task_repository(directory, selector)?;
    if cli.selects_repository() {
        anyhow::ensure!(
            loopflow_execution::repository::discover(directory)?
                == loopflow_execution::repository::discover(&repo)?,
            "Work {} does not belong to selected repository {}",
            selector.unwrap_or("in this checkout"),
            directory.display()
        );
    }
    Ok(repo)
}

pub fn read_task_draft(input: &mut dyn Read) -> Result<String> {
    let limit = loopflow_execution::ops::workspace::files::MAX_FILE_BYTES;
    let mut bytes = Vec::new();
    input.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    anyhow::ensure!(bytes.len() <= limit, "Draft exceeds 1 MB");
    Ok(String::from_utf8(bytes)?)
}

/// One line per child, each child's own children indented under it.
fn write_child_completions(
    output: &mut dyn std::io::Write,
    children: &[loopflow_storage::sqlite::children::ChildCompletion],
    destination: Option<&str>,
    depth: usize,
) -> Result<()> {
    for child in children {
        writeln!(
            output,
            "{}{}",
            "  ".repeat(depth),
            child_completion_line(child, destination)?
        )?;
        write_child_completions(output, &child.children, destination, depth + 1)?;
    }
    Ok(())
}

fn child_completion_line(
    child: &loopflow_storage::sqlite::children::ChildCompletion,
    destination: Option<&str>,
) -> Result<String> {
    use loopflow_storage::sqlite::children::ChildOutcome;

    let id = super::work::label(&child.task.id)?;
    let pr = child.pr.as_ref().and_then(|pr| {
        pr.github()
            .map(|github| format!("#{} {}", github.number, pr.phase().as_str()))
    });
    Ok(match child.outcome {
        ChildOutcome::Done => {
            format!("{id} done: {}", pr.as_deref().unwrap_or("PR merged"))
        }
        ChildOutcome::Rehomed => match destination {
            Some(destination) => format!("{id} moved up to {destination}"),
            None => format!("{id} moved to top level"),
        },
        ChildOutcome::Abandoned => {
            let step = child.step.as_ref().map(|step| format!("at {step}"));
            let reasons: Vec<String> = pr.into_iter().chain(step).collect();
            if reasons.is_empty() {
                format!("{id} abandoned: no merged PR")
            } else {
                format!("{id} abandoned: {}", reasons.join(", "))
            }
        }
    })
}
