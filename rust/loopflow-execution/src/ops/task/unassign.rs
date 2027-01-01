//! A claim ends only after its checkout can be recovered from origin.
use std::path::Path;
use std::time::{Duration, Instant};

use loopflow_model::id::WorkId;
use loopflow_storage::sqlite::OpenWork;
use loopflow_storage::work::task::Task;

use super::{pause, task_error, SharedStore};
use crate::harness::agent_process;
use crate::ops::{task_execution, task_ownership, work_move::packet, wt, OpsResult};
use crate::store::ownership;
use crate::{desktop::shells, git};

pub(in crate::ops) async fn release(
    store: &SharedStore,
    id: &WorkId,
    repo: &Path,
) -> OpsResult<()> {
    let db = &store.sqlite;
    let _retirement = super::retirement::lock(id)?;
    let _cleanup = pause::cleanup_lock(id)?;
    let _admission = pause::admission(id)?;
    let _checkouts =
        crate::store::admission::lock_task_checkouts(db, &[], Some(id)).map_err(task_error)?;
    let task = db
        .task(id)
        .map_err(task_error)?
        .ok_or_else(|| task_error("Task disappeared"))?;
    let facts =
        ownership::acquire(db, db.task_scope(id).map_err(task_error)?).map_err(task_error)?;
    db.check_unassign(id, &facts).map_err(task_error)?;
    if let Some(moving) = db.task_move_in_flight(id).map_err(task_error)? {
        return Err(task_error(
            task_ownership::describe_move(db, &task.identifier, &moving).map_err(task_error)?,
        ));
    }
    let work = task_execution::work_to_unassign(db, &task)?;
    let checkout = task.worktree.as_deref();
    let suggested = if checkout.is_some() {
        let branch = db.task_issue_branch(id).map_err(task_error)?;
        branch
            .suggested
            .filter(|name| name != &task.branch && branch.released.is_none())
    } else {
        None
    };
    let present = match checkout {
        Some(root) if root.try_exists()? => Some(root),
        _ => None,
    };
    let _mutation = if let Some(root) = present {
        check_checkout(repo, root, &task.branch)?;
        Some(super::lock_task_pr_mutation(root)?)
    } else {
        None
    };
    super::delivery::clear_task_pr_merge(store, &task, present.unwrap_or(repo), true).await?;
    db.stop_task_landings(id).map_err(task_error)?;
    stop(store, &task, work).await?;
    if let Some(root) = present {
        check_checkout(repo, root, &task.branch)?;
        git::scratch::exclude(root)?;
        packet::push_checkpoint(
            root,
            &task.branch,
            &format!("Save {} before unassigning", task.identifier),
        )
        .map_err(task_error)?;
        git::scratch::save_pruned(root, &task.branch).map_err(task_error)?;
        git::scratch::push_snapshot(root).map_err(task_error)?;
    }
    if let Some(root) = checkout {
        wt::release_checkout(repo, &task.branch, root)?;
    }
    ownership::unassign_task(db, id).map_err(task_error)?;
    if let Some(suggested) = suggested {
        crate::journal::request::diagnostic(format_args!(
            "Saved origin/{}. The tracker suggests {suggested} for the next checkout.",
            task.branch
        ));
    }
    Ok(())
}

fn check_checkout(repo: &Path, root: &Path, branch: &str) -> OpsResult<()> {
    let main = git::worktrees::main_repo_root(repo)?;
    let canonical = root.canonicalize()?;
    if canonical == main
        || git::worktrees::main_repo_root(root)? != main
        || git::worktree_root(root)?.canonicalize()? != canonical
        || git::current_branch(root)?.as_deref() != Some(branch)
        || branch == git::get_default_branch(root)?
    {
        return Err(task_error(format!(
            "Expected a linked checkout of {branch} outside the default branch"
        )));
    }
    if !git::has_origin(root)? {
        return Err(task_error(
            "Cannot unassign without origin to preserve the branch",
        ));
    }
    if let Some(state) = git::intervention_state(root)? {
        return Err(task_error(format!(
            "Finish or abort the {state} before unassigning"
        )));
    }
    // info/exclude cannot protect a forced or already tracked scratch file.
    if !git::git_stdout_bytes(
        root,
        &[
            "diff",
            "--name-only",
            "-z",
            "HEAD",
            "--",
            git::scratch::DIRECTORY,
        ],
    )?
    .is_empty()
    {
        return Err(task_error(
            "Resolve tracked changes in .lf/scratch before unassigning",
        ));
    }
    Ok(())
}

async fn stop(store: &SharedStore, task: &Task, work: Vec<OpenWork>) -> OpsResult<()> {
    let db = &store.sqlite;
    let id = &task.id;
    let workers = agent_process::capture_worker_sessions(db, id).map_err(task_error)?;
    let mut terminals = db.task_session_terminals(id).map_err(task_error)?;
    terminals.extend(
        shells::hosts(db, id)
            .map_err(task_error)?
            .into_iter()
            .map(|(terminal, _)| terminal),
    );
    packet::stop_graphs(store, task).await.map_err(task_error)?;
    for worker in &workers {
        crate::os_process::settle_worker_session(worker).map_err(task_error)?;
    }
    for item in work {
        if let OpenWork::Session { id, .. } = item {
            agent_process::stop_session_agent(
                db,
                id.as_str(),
                crate::process::Departure::Terminal { to: None },
            )
            .map_err(task_error)?;
        }
    }
    for terminal in terminals {
        if db.terminal_running(&terminal).map_err(task_error)? {
            crate::transport::close_notice(
                &terminal,
                crate::transport::wire::CloseCause::TaskUnassigned,
            )
            .map_err(task_error)?;
        }
    }
    db.settle_unstarted_task_shells(id).map_err(task_error)?;
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let blockers = task_execution::task_execution_blockers(db, id)?;
        if blockers.is_empty() && shells::jobs_settled(db, id).map_err(task_error)? {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(task_error(format!(
                "Task execution or shells did not stop. {}",
                blockers.join("; ")
            )));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::files::{private_file, PRIVATE_FILE};
    use crate::test_support;
    use loopflow_test_support::TestRepo;
    use std::fs;

    #[test]
    fn unassign_checks_before_committing_and_leaves_the_remote_branch_and_notes() {
        let home = tempfile::tempdir().unwrap();
        let repo = TestRepo::new();
        test_support::bind_task_planning(&repo);
        let main = repo.path().canonicalize().unwrap();
        let root = repo.create_named_worktree("topic").canonicalize().unwrap();
        let fixture =
            test_support::register_task_with_pr(home.path(), &root, "topic", &repo.head_sha());
        let store = std::sync::Arc::new(fixture.store);
        let task = fixture.task;
        let db = &store.sqlite;
        let unassign = || crate::runtime::block_on(release(&store, &task.id, &main));
        fs::write(root.join("change"), "keep this").unwrap();
        let rebase = git::absolute_git_dir(&root).unwrap().join("rebase-merge");
        fs::create_dir(&rebase).unwrap();
        assert!(unassign().unwrap_err().to_string().contains("rebase"));
        fs::remove_dir(rebase).unwrap();
        git::git_stdout(&main, &["remote", "rename", "origin", "away"]).unwrap();
        assert!(unassign().unwrap_err().to_string().contains("origin"));
        assert!(db.task_owned(&task.id).unwrap());
        assert!(root.join("change").exists());
        git::git_stdout(&main, &["remote", "rename", "away", "origin"]).unwrap();
        git::exclude(&root, &format!("/{PRIVATE_FILE}")).unwrap();
        fs::write(
            private_file(&root).unwrap().path,
            "scratch: {backup: true}\n",
        )
        .unwrap();
        fs::write(git::scratch::ensure(&root).unwrap().join("note"), "notes").unwrap();
        git::git_stdout(
            &main,
            &["remote", "set-url", "--push", "origin", "/missing-origin"],
        )
        .unwrap();
        assert!(unassign().is_err());
        assert!(db.task_owned(&task.id).unwrap());
        assert_eq!(
            fs::read_to_string(root.join("change")).unwrap(),
            "keep this"
        );
        git::git_stdout(&main, &["config", "--unset", "remote.origin.pushurl"]).unwrap();
        unassign().unwrap();
        assert!(!root.exists());
        assert!(git::ref_tip(&main, "refs/heads/topic").unwrap().is_none());
        let show = |path| git::git_stdout(repo.bare_path(), &["show", path]).unwrap();
        assert_eq!(show("topic:change"), "keep this");
        assert_eq!(show("refs/lf/scratch/topic:note"), "notes");
    }
}
