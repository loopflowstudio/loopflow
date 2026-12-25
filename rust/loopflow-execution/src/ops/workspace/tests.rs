use super::*;
use crate::git::{git_stdout, worktrees::list_porcelain};
use crate::test_support::{register_task_without_pr, session::SessionHome};
use loopflow_test_support::TestRepo;
use std::fs;

fn agent_home() -> SessionHome {
    let home = SessionHome::new();
    crate::test_support::seed_store(home.path());
    home
}

fn launch(repo: &TestRepo) -> Worktree {
    move_default_agent_to_worktree(repo.path())
        .unwrap()
        .unwrap()
}

fn assert_fresh(tree: &Worktree, agent: &Worktree) {
    assert_ne!(tree.path, agent.path);
    assert_ne!(tree.branch, agent.branch);
}

#[test]
fn missing_checkout_still_reserves_its_path_and_branch() {
    let _lock = crate::journal::test_env_lock();
    for elsewhere in [false, true] {
        let home = agent_home();
        let repo = TestRepo::new();
        let agent = launch(&repo);
        let path = if elsewhere {
            let other = agent.path.with_file_name("elsewhere");
            git_stdout(
                repo.path(),
                &[
                    "worktree",
                    "move",
                    agent.path.to_str().unwrap(),
                    other.to_str().unwrap(),
                ],
            )
            .unwrap();
            other
        } else {
            agent.path.clone()
        };
        let owner = register_task_without_pr(home.path(), &path, &agent.branch, &repo.head_sha());
        git_stdout(repo.path(), &["worktree", "remove", path.to_str().unwrap()]).unwrap();
        git_stdout(repo.path(), &["branch", "-d", &agent.branch]).unwrap();

        assert_fresh(&launch(&repo), &agent);
        assert!(!agent.path.exists());
        let saved = owner.store.sqlite.workspace_at(&path).unwrap().unwrap();
        assert_eq!(saved.work_id, Some(owner.task.id));
        assert_eq!(saved.branch, agent.branch);
    }
}

#[test]
fn local_edits_need_a_new_branch_even_when_agent_is_unowned() {
    let _lock = crate::journal::test_env_lock();
    let _home = agent_home();
    let repo = TestRepo::new();
    let agent = launch(&repo);
    repo.create_file("local", "carry");
    let fresh = launch(&repo);
    assert_fresh(&fresh, &agent);
    assert_eq!(fs::read(fresh.path.join("local")).unwrap(), b"carry");
    assert!(!agent.path.join("local").exists());
}

#[test]
fn vanished_agent_checkout_is_skipped_without_pruning_git_registration() {
    let _lock = crate::journal::test_env_lock();
    let _home = agent_home();
    let repo = TestRepo::new();
    let agent = launch(&repo);
    fs::remove_dir_all(&agent.path).unwrap();
    assert_fresh(&launch(&repo), &agent);
    assert!(list_porcelain(repo.path())
        .unwrap()
        .contains(&(agent.path, Some(agent.branch))));
}

#[test]
fn managed_agent_symlink_still_fails_launch() {
    let _lock = crate::journal::test_env_lock();
    let home = agent_home();
    let repo = TestRepo::new();
    let main = repo.path().canonicalize().unwrap();
    let id = register_placement(&placement_store().unwrap(), &main).unwrap();
    let dir = workspace_dir(home.path(), &main, Some(&id)).unwrap();
    fs::create_dir_all(&dir).unwrap();
    std::os::unix::fs::symlink(&main, dir.join("agent")).unwrap();
    let error = move_default_agent_to_worktree(&main).unwrap_err();
    assert!(error.to_string().contains("is a symlink"), "{error}");
}

#[test]
fn checkout_ownership_releases_only_confirmed_dead_agents() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("loopflow.db");
    let store = crate::store::opening::open_ephemeral(&path).unwrap();
    let pid = std::process::id();
    let started = crate::process::os_process::process_started_at(pid)
        .unwrap()
        .unwrap();
    for (id, os_start) in [
        ("live", Some(started)),
        ("unknown", None),
        ("reused", Some(started - 60)),
    ] {
        store.test_session(id, &crate::session_record::new_artifact_key());
        let conn = store.conn.lock().unwrap();
        conn.execute(
            "UPDATE agent_sessions SET agent_process_id='agent-'||id WHERE id=?1",
            [id],
        )
        .unwrap();
        conn.execute(
            "UPDATE agent_sessions SET cwd='/'||id, agent_pid=?2,
             agent_started_at=?3, agent_os_started_at=?4 WHERE id=?1",
            rusqlite::params![id, pid, started, os_start],
        )
        .unwrap();
    }
    let mut ownership = WorktreeOwnership::default();
    add_session_checkouts(&mut ownership, &path).unwrap();
    assert_eq!(
        ownership.running_session_checkouts,
        std::collections::HashMap::from([
            (PathBuf::from("/live"), "live".into()),
            (PathBuf::from("/unknown"), "unknown".into()),
        ])
    );
}

#[test]
fn temporary_checkout_keeps_default_agent_on_main() {
    let Some(home) = loopflow_storage::test_fixture::persistent_home() else {
        return;
    };
    let _guard = crate::test_support::EnvGuard::with_lf_home(&[], home.path());
    crate::test_support::seed_store(home.path());
    let repo = TestRepo::new();
    assert!(move_default_agent_to_worktree(repo.path())
        .unwrap()
        .is_none());
    assert!(placement_store()
        .unwrap()
        .repository_paths()
        .unwrap()
        .is_empty());
}
