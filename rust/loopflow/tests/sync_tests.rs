use crate::support;

use loopflow_execution::ops::task::task_stack;
use loopflow_execution::ops::{
    continue_sync_for_resolution, plan_sync, recover_sync, sync_with_plan, sync_with_recovery,
    NullProgress, OpsError, SyncClass, SyncOptions, SyncRecovery, SyncStrategy,
};
use loopflow_execution::work::task::{GithubPr, PrPublication, Task};
use loopflow_test_support::TestRepo;
use std::process::Command;
use support::EnvGuard;

fn git(repo: &std::path::Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// Run `lf` in `dir` and return its output, failing the test unless it succeeds.
fn lf(dir: &std::path::Path, args: &[&str]) -> std::process::Output {
    let output = Command::new(env!("CARGO_BIN_EXE_lf"))
        .args(args)
        .current_dir(dir)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "lf {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn commit_file(dir: &std::path::Path, file: &str, contents: &str) {
    std::fs::write(dir.join(file), contents).unwrap();
    git(dir, &["add", file]);
    git(dir, &["commit", "-m", file]);
}

/// Publish `parent`'s PR at `head`, stack `child` on it, then record the
/// parent's `merge` commit when given.
fn stack_on_published_parent(
    parent: &support::RegisteredTask,
    child: &Task,
    head: &str,
    merge: Option<&str>,
) {
    let mut parent_pr = parent.pr.clone();
    parent_pr.publication = Some(PrPublication {
        requested_at: parent_pr.created_at,
        presentation: None,
        github: Some(GithubPr {
            number: 41,
            url: "https://github.com/fixture/repo/pull/41".into(),
            head_sha: Some(head.to_string()),
        }),
        merge: None,
    });
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime
        .block_on(parent.store.update_task_pr(&parent_pr))
        .unwrap();
    runtime
        .block_on(
            parent
                .store
                .stack_task_placement(child, &parent.pr.id, &child.base_commit),
        )
        .unwrap();
    if let Some(merge) = merge {
        parent_pr.merge_commit = Some(merge.to_string());
        runtime
            .block_on(parent.store.update_task_pr(&parent_pr))
            .unwrap();
    }
}

fn create_conflicting_repo() -> TestRepo {
    let repo = TestRepo::new();
    repo.create_branch("feature");
    repo.create_file("conflict.txt", "feature line\n");
    repo.stage_all();
    repo.commit("feature work");

    repo.checkout("main");
    repo.create_file("conflict.txt", "main line\n");
    repo.stage_all();
    repo.commit("main work");
    repo.push();
    repo.checkout("feature");
    repo
}

fn start_conflicting_recovery(repo: &TestRepo) -> SyncRecovery {
    let error = sync_with_recovery(
        repo.path(),
        &SyncOptions {
            onto: "origin/main".to_string(),
            push: false,
            fork_base: None,
        },
        &NullProgress,
    )
    .expect_err("fixture must conflict");
    match error {
        OpsError::SyncConflict {
            recovery: Some(recovery),
            ..
        } => *recovery,
        other => panic!("expected owned recovery, got {other:?}"),
    }
}

#[test]
fn checkout_restoration_preserves_resolver_notes_index_and_retry() {
    let _env = EnvGuard::new(&[]);
    let repo = TestRepo::new();
    repo.create_file("edits.txt", "base\n");
    repo.stage_all();
    repo.commit("base");
    repo.create_file("edits.txt", "staged\n");
    repo.stage_all();
    repo.create_file("edits.txt", "unstaged\n");
    repo.create_file("scratch/questions.md", "original\n");
    repo.create_file("scratch/plan.md", "plan\n");
    let staged = git(repo.path(), &["diff", "--cached"]);
    let unstaged = git(repo.path(), &["diff"]);

    for attempt in 1..=2 {
        let result = loopflow_execution::ops::checkout::with_preserved_edits(repo.path(), || {
            repo.create_file("scratch/questions.md", &format!("resolver {attempt}\n"));
            if attempt == 1 {
                Err(OpsError::Message("update failed after resolution".into()))
            } else {
                Ok(())
            }
        });
        assert_eq!(result.is_ok(), attempt == 2);
        assert_eq!(git(repo.path(), &["diff", "--cached"]), staged);
        assert_eq!(git(repo.path(), &["diff"]), unstaged);
        assert_eq!(
            std::fs::read_to_string(repo.path().join("scratch/questions.md")).unwrap(),
            "original\n"
        );
        assert_eq!(
            std::fs::read_to_string(repo.path().join("scratch/plan.md")).unwrap(),
            "plan\n"
        );
        assert!(git(repo.path(), &["stash", "list"]).is_empty());
    }
    for attempt in 1..=2 {
        assert_eq!(
            std::fs::read_to_string(
                repo.path()
                    .join(format!("scratch/questions.md.lf-sync-{attempt}"))
            )
            .unwrap(),
            format!("resolver {attempt}\n")
        );
    }
}

#[test]
fn checkout_restoration_reserves_stashed_sidecar_directories() {
    let _env = EnvGuard::new(&[]);
    let repo = TestRepo::new();
    repo.create_file("scratch/question.md", "original\n");
    repo.create_file("scratch/question.md.lf-sync-1/note.md", "prior note\n");
    loopflow_execution::ops::checkout::with_preserved_edits(repo.path(), || {
        repo.create_file("scratch/question.md", "resolver\n");
        Ok(())
    })
    .unwrap();
    for (path, expected) in [
        ("scratch/question.md", "original\n"),
        ("scratch/question.md.lf-sync-1/note.md", "prior note\n"),
        ("scratch/question.md.lf-sync-2", "resolver\n"),
    ] {
        assert_eq!(
            std::fs::read_to_string(repo.path().join(path)).unwrap(),
            expected
        );
    }
    assert!(git(repo.path(), &["stash", "list"]).is_empty());
}

#[test]
fn resolved_sync_restores_original_scratch_through_checkout_boundary() {
    let _env = EnvGuard::new(&[]);
    let repo = create_conflicting_repo();
    repo.create_file("scratch/questions.md", "original question\n");
    loopflow_execution::ops::checkout::with_preserved_edits(repo.path(), || {
        start_conflicting_recovery(&repo);
        repo.create_file("scratch/questions.md", "resolver finding\n");
        repo.create_file("conflict.txt", "resolved\n");
        git(repo.path(), &["add", "conflict.txt"]);
        continue_sync_for_resolution(repo.path(), false)?;
        Ok(())
    })
    .unwrap();
    assert_eq!(git(repo.path(), &["show", "HEAD:conflict.txt"]), "resolved");
    assert_eq!(
        std::fs::read_to_string(repo.path().join("scratch/questions.md")).unwrap(),
        "original question\n"
    );
    assert_eq!(
        std::fs::read_to_string(repo.path().join("scratch/questions.md.lf-sync-1")).unwrap(),
        "resolver finding\n"
    );
    assert!(git(repo.path(), &["stash", "list"]).is_empty());
}

#[test]
fn sync_onto_main_succeeds() {
    let _env = EnvGuard::new(&[]);
    let repo = TestRepo::new();
    repo.create_branch("feature");
    repo.create_file("feature.txt", "feature");
    repo.stage_all();
    repo.commit("feature work");

    repo.checkout("main");
    repo.create_file("main.txt", "main");
    repo.stage_all();
    repo.commit("main work");
    repo.push();

    repo.checkout("feature");
    sync_with_recovery(
        repo.path(),
        &SyncOptions {
            onto: "origin/main".to_string(),
            push: false,
            fork_base: None,
        },
        &NullProgress,
    )
    .expect("sync");
}

#[test]
fn sync_publishes_new_existing_and_deleted_remote_branches() {
    let _env = EnvGuard::new(&[]);
    for remote_state in ["new", "existing", "deleted"] {
        let repo = TestRepo::new();
        repo.create_branch("feature");
        repo.create_file("feature.txt", "feature\n");
        repo.stage_all();
        repo.commit("feature work");
        let original_head = repo.head_sha();
        if remote_state != "new" {
            repo.push_new_branch("feature");
        }
        if remote_state == "deleted" {
            git(
                repo.bare_path(),
                &["update-ref", "-d", "refs/heads/feature"],
            );
            assert_eq!(
                git(repo.path(), &["rev-parse", "origin/feature"]),
                original_head
            );
        }
        repo.checkout("main");
        repo.create_file("main.txt", "main\n");
        repo.stage_all();
        repo.commit("main work");
        repo.push();
        repo.checkout("feature");

        let result = sync_with_recovery(
            repo.path(),
            &SyncOptions {
                onto: "origin/main".to_string(),
                push: true,
                fork_base: None,
            },
            &NullProgress,
        )
        .unwrap_or_else(|error| panic!("{remote_state}: {error}"));

        assert_ne!(result.head, original_head);
        assert_eq!(
            git(repo.bare_path(), &["rev-parse", "refs/heads/feature"]),
            result.head
        );
        assert_eq!(git(repo.path(), &["rev-parse", "@{upstream}"]), result.head);
        assert_eq!(
            git(repo.bare_path(), &["show", "feature:feature.txt"]),
            "feature"
        );
        assert_eq!(git(repo.bare_path(), &["show", "feature:main.txt"]), "main");
    }
}

#[test]
fn sync_preserves_unseen_remote_work() {
    let _env = EnvGuard::new(&[]);
    let repo = TestRepo::new();
    repo.create_branch("feature");
    repo.create_file("feature.txt", "feature\n");
    repo.stage_all();
    repo.commit("feature work");
    repo.push_new_branch("feature");
    let published_head = repo.head_sha();
    repo.create_file("remote.txt", "concurrent work\n");
    repo.stage_all();
    repo.commit("concurrent work");
    repo.push();
    let remote_head = repo.head_sha();
    git(repo.path(), &["reset", "--hard", &published_head]);
    git(
        repo.path(),
        &["update-ref", "refs/remotes/origin/feature", &published_head],
    );
    repo.create_file("local.txt", "local follow-up\n");
    repo.stage_all();
    repo.commit("local follow-up");

    let result = sync_with_recovery(
        repo.path(),
        &SyncOptions {
            onto: "origin/main".to_string(),
            push: true,
            fork_base: None,
        },
        &NullProgress,
    );

    assert!(result
        .expect_err("reject unseen work")
        .to_string()
        .contains("stale info"));
    assert_eq!(
        git(repo.bare_path(), &["rev-parse", "refs/heads/feature"]),
        remote_head
    );
    assert_eq!(
        git(repo.path(), &["show", "HEAD:local.txt"]),
        "local follow-up"
    );
}

#[cfg(unix)]
#[test]
fn sync_preserves_branch_recreated_during_push() {
    let _env = EnvGuard::new(&[]);
    use std::os::unix::fs::PermissionsExt;

    let repo = TestRepo::new();
    repo.create_branch("feature");
    repo.create_file("feature.txt", "published work\n");
    repo.stage_all();
    repo.commit("published work");
    repo.push_new_branch("feature");
    let published_head = repo.head_sha();
    git(
        repo.bare_path(),
        &["update-ref", "-d", "refs/heads/feature"],
    );
    repo.create_file("local.txt", "local follow-up\n");
    repo.stage_all();
    repo.commit("local follow-up");
    // Restore the remote after the absence observation, before Git sends updates.
    repo.create_file(".git/hooks/pre-push", "#!/bin/sh\ngit --git-dir=\"$(git remote get-url origin)\" update-ref refs/heads/feature \"$(git rev-parse origin/feature)\"\n");
    std::fs::set_permissions(
        repo.path().join(".git/hooks/pre-push"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();

    let result = sync_with_recovery(
        repo.path(),
        &SyncOptions {
            onto: "origin/main".to_string(),
            push: true,
            fork_base: None,
        },
        &NullProgress,
    );

    assert!(result
        .expect_err("reject concurrent recreation")
        .to_string()
        .contains("reference already exists"));
    assert_eq!(
        git(repo.bare_path(), &["rev-parse", "refs/heads/feature"]),
        published_head
    );
    assert_eq!(
        git(repo.path(), &["show", "HEAD:local.txt"]),
        "local follow-up"
    );
}

#[test]
fn sync_conflict_returns_error() {
    let _env = EnvGuard::new(&[]);
    let repo = create_conflicting_repo();
    let result = sync_with_recovery(
        repo.path(),
        &SyncOptions {
            onto: "origin/main".to_string(),
            push: false,
            fork_base: None,
        },
        &NullProgress,
    );

    assert!(
        matches!(result, Err(OpsError::SyncConflict { ref onto, .. }) if onto == "origin/main"),
        "expected sync conflict, got {result:?}"
    );
    assert_eq!(
        loopflow_execution::git::intervention_state(repo.path()).unwrap(),
        Some("merge"),
        "the owned conflict must remain for whoever continues it"
    );
}

#[test]
fn second_identical_conflict_reuses_resolution_without_recovery() {
    let _env = EnvGuard::new(&[]);
    let repo = create_conflicting_repo();
    let original_head = repo.head_sha();
    let recovery = start_conflicting_recovery(&repo);
    recover_sync(recovery, || {
        repo.create_file("conflict.txt", "reviewed resolution\n");
        let result = loopflow_execution::git::continue_merge(repo.path(), None)?;
        assert!(result.success, "the reviewed resolution must complete");
        Ok(())
    })
    .expect("record first reviewed resolution");

    git(repo.path(), &["reset", "--hard", &original_head]);
    sync_with_recovery(
        repo.path(),
        &SyncOptions {
            onto: "origin/main".to_string(),
            push: false,
            fork_base: None,
        },
        &NullProgress,
    )
    .expect("rerere should finish the repeated conflict mechanically");

    assert_eq!(
        std::fs::read_to_string(repo.path().join("conflict.txt")).expect("resolved file"),
        "reviewed resolution\n"
    );
    assert_eq!(
        loopflow_execution::git::intervention_state(repo.path()).unwrap(),
        None
    );
}

#[test]
fn preexisting_sync_is_refused_without_abort_or_head_movement() {
    let _env = EnvGuard::new(&[]);
    let repo = create_conflicting_repo();
    let output = Command::new("git")
        .args(["merge", "origin/main"])
        .current_dir(repo.path())
        .output()
        .unwrap();
    assert!(!output.status.success(), "fixture must stop on a conflict");
    let conflicted_head = git(repo.path(), &["rev-parse", "HEAD"]);

    let result = sync_with_recovery(
        repo.path(),
        &SyncOptions {
            onto: "origin/main".to_string(),
            push: false,
            fork_base: None,
        },
        &NullProgress,
    );

    assert!(
        matches!(result, Err(OpsError::Message(ref message)) if message.contains("already exists")),
        "expected a preflight refusal, got {result:?}"
    );
    assert_eq!(git(repo.path(), &["rev-parse", "HEAD"]), conflicted_head);
    assert_eq!(
        loopflow_execution::git::intervention_state(repo.path()).unwrap(),
        Some("merge")
    );
}

#[test]
fn zero_exit_recovery_is_rejected_while_sequencer_remains() {
    let _env = EnvGuard::new(&[]);
    let repo = create_conflicting_repo();
    let recovery = start_conflicting_recovery(&repo);

    let result = recover_sync(recovery, || Ok(()));

    assert!(
        matches!(result, Err(OpsError::Message(ref message)) if message.contains("still reports an active merge")),
        "expected a postcondition failure, got {result:?}"
    );
    assert_eq!(
        loopflow_execution::git::intervention_state(repo.path()).unwrap(),
        Some("merge")
    );
}

#[test]
fn recovery_abort_cannot_masquerade_as_success() {
    let _env = EnvGuard::new(&[]);
    let repo = create_conflicting_repo();
    let recovery = start_conflicting_recovery(&repo);

    let result = recover_sync(recovery, || {
        git(repo.path(), &["merge", "--abort"]);
        Ok(())
    });

    assert!(
        matches!(result, Err(OpsError::Message(ref message)) if message.contains("pinned target") && message.contains("not an ancestor")),
        "expected target ancestry failure, got {result:?}"
    );
}

#[test]
fn recovery_on_wrong_branch_cannot_masquerade_as_success() {
    let _env = EnvGuard::new(&[]);
    let repo = create_conflicting_repo();
    let recovery = start_conflicting_recovery(&repo);

    let result = recover_sync(recovery, || {
        git(repo.path(), &["merge", "--abort"]);
        git(repo.path(), &["checkout", "main"]);
        Ok(())
    });

    assert!(
        matches!(result, Err(OpsError::Message(ref message)) if message.contains("expected branch feature, found main")),
        "expected branch postcondition failure, got {result:?}"
    );
}

#[test]
fn recovery_with_detached_head_cannot_masquerade_as_success() {
    let _env = EnvGuard::new(&[]);
    let repo = create_conflicting_repo();
    let recovery = start_conflicting_recovery(&repo);

    let result = recover_sync(recovery, || {
        git(repo.path(), &["merge", "--abort"]);
        git(repo.path(), &["checkout", "--detach"]);
        Ok(())
    });

    assert!(
        matches!(result, Err(OpsError::Message(ref message)) if message.contains("HEAD is detached")),
        "expected detached-HEAD postcondition failure, got {result:?}"
    );
}

#[test]
fn an_edit_beside_a_committed_resolution_leaves_the_sync_verified() {
    let _env = EnvGuard::new(&[]);
    let repo = create_conflicting_repo();
    let recovery = start_conflicting_recovery(&repo);

    let result = recover_sync(recovery, || {
        repo.create_file("conflict.txt", "resolved\n");
        git(repo.path(), &["add", "conflict.txt"]);
        git(
            repo.path(),
            &["-c", "core.editor=true", "commit", "--no-edit"],
        );
        repo.create_file("README.md", "another writer's edit\n");
        Ok(())
    });

    result.expect("another writer's edit does not fail the sync");
    assert_eq!(
        std::fs::read_to_string(repo.path().join("README.md")).unwrap(),
        "another writer's edit\n"
    );
}

#[test]
fn continue_completes_beside_existing_tracked_edits() {
    let _env = EnvGuard::new(&[]);
    let repo = create_conflicting_repo();
    repo.create_file("README.md", "edit in progress\n");
    let result = sync_with_recovery(
        repo.path(),
        &SyncOptions {
            onto: "origin/main".to_string(),
            push: false,
            fork_base: None,
        },
        &NullProgress,
    );
    assert!(matches!(result, Err(OpsError::SyncConflict { .. })));
    drop(result);

    repo.create_file("conflict.txt", "main and feature\n");
    continue_sync_for_resolution(repo.path(), false).expect("continue beside existing edits");

    assert_eq!(
        loopflow_execution::git::intervention_state(repo.path()).unwrap(),
        None
    );
    assert_eq!(
        std::fs::read_to_string(repo.path().join("README.md")).unwrap(),
        "edit in progress\n"
    );
}

#[test]
fn stale_owned_sync_can_be_explicitly_continued() {
    let _env = EnvGuard::new(&[]);
    let repo = create_conflicting_repo();
    let result = sync_with_recovery(
        repo.path(),
        &SyncOptions {
            onto: "origin/main".to_string(),
            push: false,
            fork_base: None,
        },
        &NullProgress,
    );
    assert!(matches!(result, Err(OpsError::SyncConflict { .. })));
    drop(result);

    repo.create_file("conflict.txt", "main and feature\n");
    continue_sync_for_resolution(repo.path(), false).expect("adopt and continue stale sync");

    assert_eq!(
        loopflow_execution::git::intervention_state(repo.path()).unwrap(),
        None
    );
    assert_eq!(
        git(repo.path(), &["rev-parse", "--abbrev-ref", "HEAD"]),
        "feature"
    );
}

#[test]
fn linked_worktrees_own_syncs_independently() {
    let _env = EnvGuard::new(&[]);
    let repo = TestRepo::new();
    repo.create_file("conflict.txt", "base\n");
    repo.stage_all();
    repo.commit("shared base");
    repo.push();
    repo.create_branch("feature-one");
    repo.create_file("conflict.txt", "feature one\n");
    repo.stage_all();
    repo.commit("feature one");
    repo.checkout("main");
    let second = repo.create_named_worktree("feature-two");
    std::fs::write(second.join("conflict.txt"), "feature two\n").unwrap();
    git(&second, &["add", "conflict.txt"]);
    git(&second, &["commit", "-m", "feature two"]);
    repo.create_file("conflict.txt", "main advance\n");
    repo.stage_all();
    repo.commit("main advance");
    repo.push();
    repo.checkout("feature-one");

    let first = sync_with_recovery(
        repo.path(),
        &SyncOptions {
            onto: "origin/main".to_string(),
            push: false,
            fork_base: None,
        },
        &NullProgress,
    );
    let second_result = sync_with_recovery(
        &second,
        &SyncOptions {
            onto: "origin/main".to_string(),
            push: false,
            fork_base: None,
        },
        &NullProgress,
    );

    assert!(matches!(first, Err(OpsError::SyncConflict { .. })));
    assert!(matches!(second_result, Err(OpsError::SyncConflict { .. })));
}

#[test]
fn sync_after_squash_merge_leaves_only_unique_diff() {
    let _env = EnvGuard::new(&[]);
    let repo = TestRepo::new();
    repo.create_branch("parent");
    repo.create_file("a1.txt", "a1");
    repo.stage_all();
    repo.commit("a1");
    repo.create_file("a2.txt", "a2");
    repo.stage_all();
    repo.commit("a2");

    repo.create_branch("feature");
    repo.create_file("feature.txt", "feature");
    repo.stage_all();
    repo.commit("feature work");

    repo.checkout("main");
    git(repo.path(), &["merge", "--squash", "parent"]);
    git(repo.path(), &["commit", "-m", "squash parent"]);
    repo.push();

    repo.checkout("feature");
    sync_with_recovery(
        repo.path(),
        &SyncOptions {
            onto: "origin/main".to_string(),
            push: false,
            fork_base: None,
        },
        &NullProgress,
    )
    .expect("sync after squash merge");

    assert!(repo.path().join("feature.txt").exists());
    assert_eq!(
        git(repo.path(), &["diff", "--name-only", "origin/main...HEAD"]),
        "feature.txt"
    );
}

#[test]
fn existing_root_child_syncs_parent_from_its_original_fork() {
    let _env = EnvGuard::new(&[]);
    let repo = TestRepo::new();
    let original_fork = repo.head_sha();
    repo.create_branch("child");
    repo.create_file("child.txt", "authored before stacking");
    repo.stage_all();
    repo.commit("Child work before selecting a parent");
    repo.checkout("main");
    repo.create_branch("parent");
    repo.create_file("parent.txt", "parent work");
    repo.stage_all();
    repo.commit("Parent work");
    repo.push_new_branch("parent");
    let parent_head = repo.head_sha();
    repo.checkout("child");

    let verification = sync_with_recovery(
        repo.path(),
        &SyncOptions {
            onto: "origin/parent".into(),
            push: false,
            fork_base: Some(original_fork),
        },
        &NullProgress,
    )
    .expect("adopt the selected parent without losing child work");
    assert_eq!(verification.target_sha, parent_head);
    assert_eq!(
        git(
            repo.path(),
            &["diff", "--name-only", "origin/parent...HEAD"]
        ),
        "child.txt"
    );
    assert_eq!(
        std::fs::read_to_string(repo.path().join("child.txt")).unwrap(),
        "authored before stacking"
    );
    assert_eq!(
        std::fs::read_to_string(repo.path().join("parent.txt")).unwrap(),
        "parent work"
    );
    assert_eq!(git(repo.path(), &["rev-parse", "parent"]), parent_head);
}

#[test]
fn stacked_child_merges_main_after_parent_squash() {
    let _env = EnvGuard::new(&[]);
    // A child stacked on a parent whose two commits both edit the same file:
    // once squash-merged, `git cherry` cannot match the combined patch, so the
    // durable fork base is the only signal that drops the parent's work cleanly.
    let repo = TestRepo::new();
    repo.create_branch("parent");
    repo.create_file("shared.txt", "one\n");
    repo.stage_all();
    repo.commit("parent one");
    repo.create_file("shared.txt", "one\ntwo\n");
    repo.stage_all();
    repo.commit("parent two");
    let parent_tip = git(repo.path(), &["rev-parse", "HEAD"]);

    repo.create_branch("child");
    repo.create_file("child.txt", "child");
    repo.stage_all();
    repo.commit("child work");

    repo.checkout("main");
    git(repo.path(), &["merge", "--squash", "parent"]);
    git(repo.path(), &["commit", "-m", "squash parent"]);
    repo.push();

    repo.checkout("child");
    sync_with_recovery(
        repo.path(),
        &SyncOptions {
            onto: "origin/main".to_string(),
            push: false,
            fork_base: Some(parent_tip),
        },
        &NullProgress,
    )
    .expect("stacked child merges main");

    assert!(repo.path().join("child.txt").exists());
    assert_eq!(
        git(repo.path(), &["diff", "--name-only", "origin/main...HEAD"]),
        "child.txt",
        "only the child's own file should remain over main"
    );
    assert_eq!(
        std::fs::read_to_string(repo.path().join("shared.txt")).unwrap(),
        "one\ntwo\n",
        "the squashed parent content must not be reintroduced or conflicted"
    );
}

/// How a Task stacked on a PR that closed unmerged is placed again.
#[derive(Clone, Copy, Debug)]
enum Replacement {
    /// `lf checkout --stack-on`, with or without a successor PR row.
    Checkout { successor: bool },
    /// `lf sync` with these arguments follows the parent to its successor #43.
    Sync(&'static [&'static str]),
    /// No successor: bare sync names both commands, `lf sync main` detaches.
    Detach,
}

#[test]
fn stacking_retry_replaces_an_abandoned_parent_and_syncs() {
    for case in [
        Replacement::Checkout { successor: false },
        Replacement::Checkout { successor: true },
        Replacement::Sync(&["sync"]),
        Replacement::Sync(&["sync", "INF-123"]),
        Replacement::Detach,
    ] {
        let home = tempfile::TempDir::new().unwrap();
        let repo = TestRepo::new();
        let _env = EnvGuard::with_lf_home(&[], home.path());
        let parent_path = repo.create_named_worktree("parent");
        commit_file(&parent_path, "parent.txt", "parent work\n");
        let parent_tip = git(&parent_path, &["rev-parse", "HEAD"]);
        let parent =
            support::register_task_with_pr(home.path(), &parent_path, "parent", &repo.head_sha());
        let child_path = repo.create_named_worktree("child");
        let child = support::register_sibling_task(&parent, "INF-124", "child", &child_path);
        stack_on_published_parent(&parent, &child, &parent_tip, None);
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let mut closed = runtime
            .block_on(parent.store.get_task_pr(&parent.pr.id))
            .unwrap()
            .unwrap();
        closed.abandoned_at = Some(closed.created_at);
        runtime
            .block_on(parent.store.update_task_pr(&closed))
            .unwrap();
        let closed = runtime
            .block_on(parent.store.get_task_pr(&closed.id))
            .unwrap()
            .unwrap();
        let successor = |github: Option<GithubPr>| {
            let mut next = closed.clone();
            next.id = loopflow_execution::work::task::TaskPrId::new();
            next.sequence += 1;
            next.publication = github.map(|github| PrPublication {
                requested_at: next.created_at,
                presentation: None,
                github: Some(github),
                merge: None,
            });
            next.abandoned_at = None;
            runtime
                .block_on(parent.store.insert_task_pr(&next))
                .unwrap();
            next.id
        };

        match case {
            Replacement::Checkout { successor: live } => {
                let live = live.then(|| successor(None));
                let output = lf(
                    &child_path,
                    &["checkout", "INF-124", "--stack-on", "INF-123"],
                );
                let stderr = String::from_utf8_lossy(&output.stderr);
                assert!(stderr.contains("pushed INF-123's branch"), "{stderr}");
                assert!(stderr.contains("Stacked INF-124 on INF-123"), "{stderr}");
                let selected = runtime
                    .block_on(parent.store.active_task_pr(&parent.task.id))
                    .unwrap()
                    .unwrap();
                assert_ne!(selected.id, closed.id);
                assert_eq!(selected.sequence, closed.sequence + 1);
                if let Some(live) = live {
                    assert_eq!(selected.id, live);
                }
                let stacked = task_stack(&child_path)
                    .unwrap()
                    .expect("retry restores a live stack");
                assert_eq!(stacked.child.parent_pr_id, Some(selected.id));
                lf(&child_path, &["sync"]);
            }
            Replacement::Sync(args) => {
                git(&parent_path, &["push", "origin", "parent"]);
                let next = successor(Some(GithubPr {
                    number: 43,
                    url: "https://github.com/fixture/repo/pull/43".into(),
                    head_sha: Some(parent_tip.clone()),
                }));
                lf(&child_path, args);
                let child = runtime
                    .block_on(parent.store.get_task(&child.id))
                    .unwrap()
                    .unwrap();
                assert_eq!(child.parent_pr_id, Some(next), "{args:?}");
                let output = lf(&child_path, &["task", "status", "INF-124", "--json"]);
                let status: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
                assert_eq!(status["stack_parent"]["pr_number"], 43, "{status}");
            }
            Replacement::Detach => {
                let output = Command::new(env!("CARGO_BIN_EXE_lf"))
                    .arg("sync")
                    .current_dir(&child_path)
                    .stdin(std::process::Stdio::null())
                    .output()
                    .unwrap();
                assert!(!output.status.success());
                let stderr = String::from_utf8_lossy(&output.stderr);
                assert!(
                    stderr.contains(
                        "stack parent INF-123's PR #41 closed without merging; `lf sync INF-123` restacks this Task on its branch, `lf sync main` detaches it"
                    ),
                    "{stderr}"
                );
                lf(&child_path, &["sync", "main"]);
                assert!(task_stack(&child_path).unwrap().is_none());
                assert!(!child_path.join("parent.txt").exists());
                continue;
            }
        }
        assert_eq!(
            runtime
                .block_on(parent.store.get_task_pr(&closed.id))
                .unwrap(),
            Some(closed),
            "{case:?}"
        );
        assert_eq!(
            std::fs::read_to_string(child_path.join("parent.txt")).unwrap(),
            "parent work\n",
            "{case:?}"
        );
    }
}

#[test]
fn stacking_on_a_different_parent_keeps_inherited_files_on_sync() {
    let home = tempfile::TempDir::new().unwrap();
    let repo = TestRepo::new();
    let _env = EnvGuard::with_lf_home(&[], home.path());
    let main = repo.head_sha();
    let parent_path = repo.create_named_worktree("parent");
    commit_file(&parent_path, "inherited.txt", "old parent work\n");
    commit_file(&parent_path, "edited.txt", "old parent version\n");
    let parent_tip = git(&parent_path, &["rev-parse", "HEAD"]);
    let parent = support::register_task_without_pr(home.path(), &parent_path, "parent", &main);
    let next_path = repo.create_named_worktree("next");
    commit_file(&next_path, "next.txt", "new parent work\n");
    support::register_sibling_task(&parent, "INF-125", "next", &next_path);
    let child_path = repo.create_named_worktree("child");
    git(&child_path, &["merge", "--ff-only", "parent"]);
    let child = support::register_sibling_task(&parent, "INF-124", "child", &child_path);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime
        .block_on(parent.store.sync_task_placement(
            &child.id,
            &parent_tip,
            None,
            time::OffsetDateTime::now_utc(),
        ))
        .unwrap();
    lf(
        &child_path,
        &["checkout", "INF-124", "--stack-on", "INF-123"],
    );
    commit_file(&child_path, "edited.txt", "child version\n");
    commit_file(&child_path, "child.txt", "child work\n");
    let original_head = git(&child_path, &["rev-parse", "HEAD"]);

    // Selecting INF-125 replaces the old parent's fork; repeating it keeps the new one.
    for _ in 0..2 {
        lf(
            &child_path,
            &["checkout", "INF-124", "--stack-on", "INF-125"],
        );
        let stacked = task_stack(&child_path).unwrap().unwrap();
        assert_eq!(stacked.fork_base, main);
        assert_eq!(stacked.live_parent_branch("main").unwrap(), Some("next"));
    }
    assert_eq!(git(&child_path, &["rev-parse", "HEAD"]), original_head);

    lf(&child_path, &["sync"]);
    for (file, contents) in [
        ("inherited.txt", "old parent work\n"),
        ("edited.txt", "child version\n"),
        ("child.txt", "child work\n"),
        ("next.txt", "new parent work\n"),
    ] {
        assert_eq!(
            std::fs::read_to_string(child_path.join(file)).unwrap(),
            contents
        );
    }
    assert!(loopflow_execution::git::is_ancestor(&child_path, &original_head, "HEAD").unwrap());
}

#[test]
fn a_checkout_created_with_stack_builds_on_this_branch_and_sync_follows_it() {
    let home = tempfile::TempDir::new().unwrap();
    let repo = TestRepo::new();
    let _env = EnvGuard::with_lf_home(&[], home.path());
    let parent_path = repo.create_named_worktree("parent");
    commit_file(&parent_path, "parent.txt", "parent work\n");
    let created = |args: &[&str]| -> serde_json::Value {
        let output = lf(&parent_path, args);
        serde_json::from_slice(&output.stdout).unwrap()
    };

    let planned = lf(
        &parent_path,
        &["wt", "create", "child", "--stack", "--plan"],
    );
    let planned = String::from_utf8_lossy(&planned.stdout);
    assert!(planned.contains("base: parent\n"), "{planned}");
    let child = created(&["wt", "create", "child", "--stack", "--json"]);
    assert_eq!(child["base"], "parent");
    let child_path = std::path::PathBuf::from(child["path"].as_str().unwrap());
    assert_eq!(
        git(&child_path, &["rev-parse", "HEAD"]),
        git(&parent_path, &["rev-parse", "HEAD"])
    );

    let plain = created(&["wt", "create", "plain", "--json"]);
    assert!(plain["base"].is_null());
    let plain_path = std::path::PathBuf::from(plain["path"].as_str().unwrap());
    assert_eq!(git(&plain_path, &["rev-parse", "HEAD"]), repo.head_sha());

    commit_file(&parent_path, "later.txt", "later parent work\n");
    let output = lf(&child_path, &["sync", "--plan"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("base: parent\n"), "{stdout}");
    lf(&child_path, &["sync"]);
    assert_eq!(
        std::fs::read_to_string(child_path.join("later.txt")).unwrap(),
        "later parent work\n"
    );

    let database = rusqlite::Connection::open(home.path().join("loopflow.db")).unwrap();
    let saved: (String, String) = database.query_row(
        "SELECT base_commit,stack_parent_branch FROM workspaces WHERE path=?1 AND ended_at IS NULL",
        [child_path.canonicalize().unwrap().to_string_lossy()],
        |row| Ok((row.get(0)?,row.get(1)?)),
    ).unwrap();
    assert_eq!(
        saved,
        (git(&parent_path, &["rev-parse", "HEAD"]), "parent".into())
    );

    let kept = created(&["wt", "create", "kept", "--stack", "--persistent", "--json"]);
    assert_eq!(kept["base"], "parent");
    let kept_path = std::path::PathBuf::from(kept["path"].as_str().unwrap());
    assert_eq!(
        git(&kept_path, &["rev-parse", "HEAD"]),
        git(&parent_path, &["rev-parse", "HEAD"])
    );
    assert_eq!(
        git(
            &kept_path,
            &[
                "config",
                "--get",
                &format!(
                    "branch.{}.loopflow-persistent",
                    kept["branch"].as_str().unwrap()
                ),
            ]
        ),
        "true"
    );
}

const GH_STACKED_CHECKOUT: &str = r#"#!/bin/sh
echo "$*" >> "$LF_HOME/gh.log"
case "$1 $2" in
  'pr list') echo '[]';;
  'pr create') echo 'https://example.com/pr/1';;
  'pr view') cat "$LF_HOME/parent-pr-state" 2>/dev/null || echo OPEN;;
esac
"#;

#[test]
fn a_stacked_checkout_publishes_onto_its_unpushed_base_and_follows_main_once_it_merges() {
    let home = tempfile::TempDir::new().unwrap();
    let repo = TestRepo::new();
    let open = "#!/bin/sh\nexit 0\n";
    let _env = EnvGuard::with_lf_home(
        &[
            ("gh", GH_STACKED_CHECKOUT),
            ("open", open),
            ("xdg-open", open),
        ],
        home.path(),
    );
    let parent_path = repo.create_named_worktree("parent");
    commit_file(&parent_path, "parent.txt", "parent work\n");
    let output = lf(
        &parent_path,
        &["wt", "create", "child", "--stack", "--json"],
    );
    let child: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let child_path = std::path::PathBuf::from(child["path"].as_str().unwrap());
    commit_file(&child_path, "child.txt", "child work\n");

    lf(
        &child_path,
        &["publish", "--title", "Child", "--body", "On parent"],
    );
    assert_eq!(
        git(repo.bare_path(), &["rev-parse", "refs/heads/parent"]),
        git(&parent_path, &["rev-parse", "HEAD"])
    );
    let calls = gh_log(home.path());
    assert!(
        calls.contains("pr create") && calls.contains("--base parent"),
        "{calls}"
    );

    std::fs::write(home.path().join("parent-pr-state"), "MERGED\n").unwrap();
    let output = lf(&child_path, &["sync", "--plan"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!stdout.contains("base: parent\n"), "{stdout}");
}

#[test]
fn syncing_a_stacked_checkout_to_main_detaches_its_sync_and_pr_base() {
    let home = tempfile::tempdir().unwrap();
    let repo = TestRepo::new();
    let open = "#!/bin/sh\nexit 0\n";
    let _env = EnvGuard::with_lf_home(
        &[
            ("gh", GH_STACKED_CHECKOUT),
            ("open", open),
            ("xdg-open", open),
        ],
        home.path(),
    );
    let parent = repo.create_named_worktree("parent");
    let output = lf(
        &parent,
        &["wt", "create", "child", "--stack", "--persistent", "--json"],
    );
    let child: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let child = std::path::Path::new(child["path"].as_str().unwrap());
    commit_file(child, "child.txt", "child work\n");

    lf(child, &["sync", "--plan", "main"]);
    let plan = lf(child, &["sync", "--plan"]);
    assert!(String::from_utf8_lossy(&plan.stdout).contains("base: parent\n"));

    // Main is already integrated. Completing even a no-op sync detaches the branch.
    lf(child, &["sync", "main"]);
    commit_file(repo.path(), "main.txt", "later main work\n");
    repo.push();
    lf(child, &["sync"]);
    assert_eq!(
        std::fs::read_to_string(child.join("main.txt")).unwrap(),
        "later main work\n"
    );
    lf(child, &["publish", "--title", "Child", "--body", "On main"]);
    let calls = gh_log(home.path());
    assert!(
        calls
            .lines()
            .any(|line| line.starts_with("pr create ") && line.contains("--base main")),
        "{calls}"
    );
}

#[test]
fn conflicted_sync_detaches_a_stacked_checkout_only_after_continuing() {
    let _env = EnvGuard::new(&[]);
    let repo = create_conflicting_repo();
    git(repo.path(), &["branch", "parent", "HEAD~1"]);
    loopflow_execution::git::worktrees::record_stacked_base(repo.path(), "feature", "parent")
        .unwrap();
    let base = || loopflow_execution::git::worktrees::stacked_base(repo.path()).unwrap();

    drop(start_conflicting_recovery(&repo));
    loopflow_execution::ops::abort_sync_for_resolution(repo.path(), false).unwrap();
    assert_eq!(base().as_deref(), Some("parent"));
    drop(start_conflicting_recovery(&repo));
    repo.create_file("conflict.txt", "resolved\n");
    continue_sync_for_resolution(repo.path(), false).unwrap();
    assert_eq!(base(), None);
}

#[test]
fn stacking_on_an_unpushed_parent_pushes_its_branch_and_sync_follows_it() {
    let home = tempfile::TempDir::new().unwrap();
    let repo = TestRepo::new();
    let _env = EnvGuard::with_lf_home(&[], home.path());
    let parent_path = repo.create_named_worktree("parent");
    commit_file(&parent_path, "parent.txt", "parent work\n");
    let parent_tip = git(&parent_path, &["rev-parse", "HEAD"]);
    let parent =
        support::register_task_without_pr(home.path(), &parent_path, "parent", &repo.head_sha());
    let child_path = repo.create_named_worktree("child");
    let child = support::register_sibling_task(&parent, "INF-124", "child", &child_path);

    lf(
        &child_path,
        &["checkout", "INF-124", "--stack-on", "INF-123"],
    );

    assert_eq!(
        git(repo.bare_path(), &["rev-parse", "refs/heads/parent"]),
        parent_tip
    );
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let parent_pr = runtime
        .block_on(parent.store.active_task_pr(&parent.task.id))
        .unwrap()
        .expect("stacking records the parent's PR");
    assert!(parent_pr.publication.is_none());
    let child = runtime
        .block_on(parent.store.get_task(&child.id))
        .unwrap()
        .unwrap();
    assert_eq!(child.parent_pr_id, Some(parent_pr.id));
    let stacked = task_stack(&child_path).unwrap().expect("child is stacked");
    assert_eq!(stacked.live_parent_branch("main").unwrap(), Some("parent"));
    let output = lf(&child_path, &["sync", "--plan"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("base: origin/parent\n"), "{stdout}");
    lf(&child_path, &["sync"]);
    assert_eq!(
        std::fs::read_to_string(child_path.join("parent.txt")).unwrap(),
        "parent work\n"
    );
}

#[test]
fn stacked_child_targets_main_after_merged_parent_checkout_is_removed() {
    // A landed parent's removed checkout is ordinary state: the child plans
    // its sync onto the default branch without the parent's git dir.
    let home = tempfile::TempDir::new().unwrap();
    let repo = TestRepo::new();
    let _env = EnvGuard::with_lf_home(&[], home.path());
    let parent_path = repo.create_named_worktree("parent");
    let parent =
        support::register_task_with_pr(home.path(), &parent_path, "parent", &repo.head_sha());
    let child_path = repo.create_named_worktree("child");
    let child = support::register_sibling_task(&parent, "INF-124", "child", &child_path);
    stack_on_published_parent(
        &parent,
        &child,
        &parent.pr.base_commit,
        Some(&repo.head_sha()),
    );
    git(
        repo.path(),
        &[
            "worktree",
            "remove",
            "--force",
            parent_path.to_str().unwrap(),
        ],
    );

    let stacked = task_stack(&child_path)
        .expect("stack resolves without the parent checkout")
        .expect("child is stacked");
    assert_eq!(stacked.live_parent_branch("main").unwrap(), None);
    let output = Command::new(env!("CARGO_BIN_EXE_lf"))
        .args(["sync", "--plan"])
        .current_dir(&child_path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("base: main\n"), "{stdout}");
}

#[test]
fn explicit_main_sync_detaches_only_the_child_and_preserves_its_pr() {
    for (conflict, missing_base) in [(false, false), (true, false), (false, true)] {
        let home = tempfile::tempdir().unwrap();
        let repo = TestRepo::new();
        let _env = EnvGuard::with_lf_home(
            &[(
                "gh",
                r#"#!/bin/sh
case "$1 $2" in
  'pr list') echo '[{"number":42,"url":"https://github.com/fixture/repo/pull/42","state":"OPEN","isDraft":true}]' ;;
  'pr edit')
    test ! -f "$LF_HOME/retarget-fails" || exit 1
    printf '%s' "$3 $5" > "$LF_HOME/pr-base" ;;
  *) exit 1 ;;
esac
"#,
            )],
            home.path(),
        );
        let main = repo.head_sha();
        repo.create_branch("parent");
        repo.create_file("parent.txt", "parent work\n");
        repo.stage_all();
        repo.commit("Parent work");
        repo.push_new_branch("parent");
        let fork = repo.head_sha();
        let parent = support::register_task_with_pr(home.path(), repo.path(), "parent", &fork);
        let child_path = repo.create_named_worktree("child");
        // TestRepo forks main by default; explicitly incorporate the parent.
        git(&child_path, &["merge", "--ff-only", "parent"]);
        let child = support::register_sibling_task(&parent, "INF-124", "child", &child_path);
        stack_on_published_parent(&parent, &child, &fork, None);
        std::fs::write(child_path.join("child.txt"), "child work\n").unwrap();
        if conflict {
            std::fs::write(child_path.join("parent.txt"), "child changes parent\n").unwrap();
        }
        git(&child_path, &["add", "."]);
        git(&child_path, &["commit", "-m", "Child work"]);
        let original = git(&child_path, &["rev-parse", "HEAD"]);
        let runtime = tokio::runtime::Runtime::new().unwrap();
        if missing_base {
            runtime
                .block_on(parent.store.sync_task_placement(
                    &child.id,
                    "0000000000000000000000000000000000000001",
                    Some(&parent.pr.id),
                    time::OffsetDateTime::now_utc(),
                ))
                .unwrap();
            assert_eq!(task_stack(&child_path).unwrap().unwrap().fork_base, fork);
            assert_eq!(
                runtime
                    .block_on(parent.store.get_task(&child.id))
                    .unwrap()
                    .unwrap()
                    .base_commit,
                "0000000000000000000000000000000000000001"
            );
        }
        let mut pr = parent.pr.clone();
        pr.id = loopflow_execution::work::task::TaskPrId::new();
        pr.task_id = child.id.clone();
        pr.branch = child.branch.clone();
        pr.slug = child.workspace_slug.clone();
        let placed = runtime
            .block_on(parent.store.get_task(&child.id))
            .unwrap()
            .unwrap();
        pr.base_commit = placed.base_commit;
        pr.parent_pr_id = placed.parent_pr_id;
        pr.publication = Some(PrPublication {
            requested_at: pr.created_at,
            presentation: None,
            github: Some(GithubPr {
                number: 42,
                url: "https://github.com/fixture/repo/pull/42".into(),
                head_sha: Some(original.clone()),
            }),
            merge: None,
        });
        runtime.block_on(parent.store.insert_task_pr(&pr)).unwrap();
        let run = |args: &[&str]| {
            Command::new(env!("CARGO_BIN_EXE_lf"))
                .current_dir(&child_path)
                .args(args)
                .output()
                .unwrap()
        };
        let plan = run(&["sync", "main", "--plan"]);
        assert!(
            plan.status.success(),
            "{}",
            String::from_utf8_lossy(&plan.stderr)
        );
        assert!(String::from_utf8_lossy(&plan.stdout).contains("strategy: merge_target"));
        assert!(runtime
            .block_on(parent.store.get_task(&child.id))
            .unwrap()
            .unwrap()
            .parent_pr_id
            .is_some());
        if !conflict {
            std::fs::write(home.path().join("retarget-fails"), "offline").unwrap();
            let failed = run(&["sync", "main", "--manual"]);
            assert!(!failed.status.success());
            assert!(runtime
                .block_on(parent.store.get_task(&child.id))
                .unwrap()
                .unwrap()
                .parent_pr_id
                .is_some());
            std::fs::remove_file(home.path().join("retarget-fails")).unwrap();
        }
        let sync = run(&["sync", "main", "--manual"]);
        if conflict {
            assert!(!sync.status.success());
            assert!(runtime
                .block_on(parent.store.get_task(&child.id))
                .unwrap()
                .unwrap()
                .parent_pr_id
                .is_some());
            assert!(!home.path().join("pr-base").exists());
            git(&child_path, &["rm", "parent.txt"]);
            let continued = run(&["sync", "--continue"]);
            assert!(
                continued.status.success(),
                "{}",
                String::from_utf8_lossy(&continued.stderr)
            );
        } else {
            assert!(
                sync.status.success(),
                "{}",
                String::from_utf8_lossy(&sync.stderr)
            );
        }
        let placed = runtime
            .block_on(parent.store.get_task(&child.id))
            .unwrap()
            .unwrap();
        assert_eq!(placed.parent_pr_id, None);
        assert_eq!(placed.base_commit, main);
        assert_eq!(placed.worktree, child.worktree);
        assert_eq!(
            runtime
                .block_on(parent.store.active_task_pr(&child.id))
                .unwrap()
                .unwrap()
                .id,
            pr.id
        );
        assert_eq!(
            std::fs::read_to_string(home.path().join("pr-base")).unwrap(),
            "42 main"
        );
        assert_eq!(
            git(&child_path, &["diff", "--name-only", "origin/main...HEAD"]),
            "child.txt"
        );
        assert!(loopflow_execution::git::is_ancestor(&child_path, &original, "HEAD").unwrap());
        assert_eq!(git(repo.path(), &["rev-parse", "parent"]), fork);
        assert_eq!(
            std::fs::read_to_string(repo.path().join("parent.txt")).unwrap(),
            "parent work\n"
        );
    }
}

#[test]
fn stacked_child_rebased_onto_main_syncs_from_its_parents_merge() {
    // LOO-669: after its parent squash-merged, the child was rebased onto main.
    // Its HEAD holds the parent's merge commit but not the recorded parent tip.
    let home = tempfile::TempDir::new().unwrap();
    let repo = TestRepo::new();
    let _env = EnvGuard::with_lf_home(&[], home.path());
    let commit = |dir: &std::path::Path, file: &str| {
        std::fs::write(dir.join(file), file).unwrap();
        git(dir, &["add", file]);
        git(dir, &["commit", "-m", file]);
    };
    let parent_path = repo.create_named_worktree("parent");
    commit(&parent_path, "parent.txt");
    let parent_tip = git(&parent_path, &["rev-parse", "HEAD"]);
    git(repo.path(), &["merge", "--squash", "parent"]);
    git(repo.path(), &["commit", "-m", "squash parent"]);
    let merge = repo.head_sha();
    repo.push();
    let child_path = repo.create_named_worktree("child");
    commit(&child_path, "child.txt");
    commit(repo.path(), "later.txt");
    repo.push();

    let parent = support::register_task_with_pr(home.path(), &parent_path, "parent", &parent_tip);
    let child = support::register_sibling_task(&parent, "INF-124", "child", &child_path);
    stack_on_published_parent(&parent, &child, &parent_tip, Some(&merge));
    assert_eq!(child.base_commit, parent_tip);

    let stacked = task_stack(&child_path).unwrap().expect("child is stacked");
    assert_eq!(stacked.fork_base, merge);
    sync_with_recovery(
        &child_path,
        &SyncOptions {
            onto: "origin/main".to_string(),
            push: false,
            fork_base: Some(stacked.fork_base),
        },
        &NullProgress,
    )
    .expect("the child holds its parent's work through main");
    for file in ["parent.txt", "child.txt", "later.txt"] {
        assert!(child_path.join(file).exists(), "{file}");
    }
    assert_eq!(
        git(&child_path, &["diff", "--name-only", "origin/main...HEAD"]),
        "child.txt"
    );
}

#[test]
fn stacked_sync_refuses_when_base_is_not_an_ancestor() {
    let _env = EnvGuard::new(&[]);
    // A fork base that is not an ancestor of HEAD means the child's own history
    // was rewritten; that base cannot compare the child and target trees.
    let repo = TestRepo::new();
    repo.create_branch("sibling");
    repo.create_file("sibling.txt", "sibling");
    repo.stage_all();
    repo.commit("sibling work");
    let unrelated = git(repo.path(), &["rev-parse", "HEAD"]);

    repo.checkout("main");
    repo.create_branch("child");
    repo.create_file("child.txt", "child");
    repo.stage_all();
    repo.commit("child work");

    let result = sync_with_recovery(
        repo.path(),
        &SyncOptions {
            onto: "origin/main".to_string(),
            push: false,
            fork_base: Some(unrelated.clone()),
        },
        &NullProgress,
    );

    assert!(
        matches!(result, Err(OpsError::UnsafeSyncBase { ref base, .. }) if *base == unrelated),
        "expected an unsafe-base refusal, got {result:?}"
    );
    let message = result.unwrap_err().to_string();
    assert!(message.lines().count() < 5, "{message}");
    assert!(!message.contains("rebase") && !message.contains("reset"));
    assert!(repo.path().join("child.txt").exists());
}

#[test]
fn dotted_branch_names_do_not_imply_a_parent() {
    let _env = EnvGuard::new(&[]);
    let repo = TestRepo::new();
    repo.create_branch("jack/a.b");
    repo.create_file("feature.txt", "feature");
    repo.stage_all();
    repo.commit("feature work");

    let plan = plan_sync(repo.path(), None, None).expect("plan sync");
    assert_eq!(plan.base_ref, "origin/main");
    assert_eq!(plan.class, SyncClass::CleanAuthored);
    assert_eq!(plan.strategy, SyncStrategy::MergeTarget);
}

#[test]
fn explicit_onto_is_the_only_alternate_base() {
    let _env = EnvGuard::new(&[]);
    let repo = TestRepo::new();
    repo.create_branch("alternate");
    repo.create_file("alternate.txt", "alternate");
    repo.stage_all();
    repo.commit("alternate work");
    repo.create_branch("feature");

    let plan = plan_sync(repo.path(), Some("alternate"), None).expect("plan sync");
    assert_eq!(plan.base_ref, "alternate");
}

#[test]
fn a_commit_after_planning_is_never_reset_away() {
    let _env = EnvGuard::new(&[]);
    let repo = TestRepo::new();
    repo.create_file("main.txt", "main");
    repo.stage_all();
    repo.commit("main work");
    repo.push();
    repo.create_branch("feature");
    git(repo.path(), &["reset", "--hard", "HEAD^"]);
    let plan = plan_sync(repo.path(), Some("origin/main"), None).expect("plan sync");
    assert_eq!(plan.strategy, SyncStrategy::ResetToBase);

    repo.create_file("late.txt", "late");
    repo.stage_all();
    repo.commit("landed while the fetch ran");
    let head = git(repo.path(), &["rev-parse", "HEAD"]);

    let options = SyncOptions {
        onto: "origin/main".to_string(),
        push: false,
        fork_base: None,
    };
    assert!(sync_with_plan(repo.path(), &options, &plan, &NullProgress).is_err());
    assert_eq!(git(repo.path(), &["rev-parse", "HEAD"]), head);
}

#[test]
fn untracked_scratch_is_not_assumed_to_be_disposable() {
    let _env = EnvGuard::new(&[]);
    let repo = TestRepo::new();
    repo.create_branch("feature");
    repo.create_file("scratch/design.md", "notes");

    let plan = plan_sync(repo.path(), None, None).expect("plan sync");
    assert_eq!(plan.class, SyncClass::CleanAuthored);
    assert_eq!(plan.strategy, SyncStrategy::MergeTarget);
    assert_eq!(plan.unique_commits, 0);
}

#[test]
fn modified_scratch_file_keeps_its_leading_path_character() {
    let _env = EnvGuard::new(&[]);
    let repo = TestRepo::new();
    repo.create_file("scratch/notes.md", "original\n");
    repo.stage_all();
    repo.commit("add scratch notes");
    repo.push();
    repo.create_branch("feature");
    repo.create_file("scratch/notes.md", "evolved\n");

    let plan = plan_sync(repo.path(), None, None).expect("plan sync");
    assert_eq!(plan.class, SyncClass::CleanAuthored);
    assert!(plan
        .changed_files
        .iter()
        .all(|path| path.starts_with("scratch")));
}

#[test]
fn wave_changes_are_protected() {
    let _env = EnvGuard::new(&[]);
    let repo = TestRepo::new();
    repo.create_branch("feature");
    repo.create_file(".lf/wave/goals/MEMORY.md", "state");
    repo.stage_all();
    repo.commit("update wave memory");

    let plan = plan_sync(repo.path(), None, None).expect("plan sync");
    assert_eq!(plan.class, SyncClass::Protected);
    assert_eq!(plan.strategy, SyncStrategy::MergeTarget);
}

#[test]
fn long_branch_resolves_one_merge_and_keeps_the_resolution() {
    let _env = EnvGuard::new(&[]);
    let repo = create_conflicting_repo();
    for number in 1..190 {
        repo.create_file("conflict.txt", &format!("feature revision {number}\n"));
        repo.stage_all();
        repo.commit(&format!("revision {number}"));
    }
    let original = repo.head_sha();
    let recovery = start_conflicting_recovery(&repo);
    recover_sync(recovery, || {
        assert_eq!(
            repo.head_sha(),
            original,
            "merge never detaches or replays HEAD"
        );
        repo.create_file("conflict.txt", "reviewed final resolution\n");
        assert!(loopflow_execution::git::continue_merge(repo.path(), None)?.success);
        Ok(())
    })
    .unwrap();
    let resolved = repo.head_sha();
    assert_eq!(git(repo.path(), &["rev-parse", "HEAD^1"]), original);
    assert_eq!(
        git(repo.path(), &["rev-list", "--count", "origin/main..HEAD"]),
        "191"
    );
    sync_with_recovery(
        repo.path(),
        &SyncOptions {
            onto: "origin/main".into(),
            push: false,
            fork_base: None,
        },
        &NullProgress,
    )
    .unwrap();
    assert_eq!(repo.head_sha(), resolved);
    repo.checkout("main");
    repo.create_file("later.txt", "independent upstream update\n");
    repo.stage_all();
    repo.commit("advance main");
    repo.push();
    repo.checkout("feature");
    sync_with_recovery(
        repo.path(),
        &SyncOptions {
            onto: "origin/main".into(),
            push: false,
            fork_base: None,
        },
        &NullProgress,
    )
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(repo.path().join("conflict.txt")).unwrap(),
        "reviewed final resolution\n"
    );
}

#[test]
fn child_edits_survive_live_parent_sync_then_squash_landing() {
    let _env = EnvGuard::new(&[]);
    let repo = TestRepo::new();
    repo.create_branch("parent");
    repo.create_file("shared.txt", "parent first\n");
    repo.stage_all();
    repo.commit("parent first");
    repo.create_file("shared.txt", "parent final\n");
    repo.create_file("scratch/design.md", "parent design\n");
    repo.stage_all();
    repo.commit("parent final");
    let fork = repo.head_sha();
    repo.create_branch("child");
    repo.create_file("shared.txt", "child edits the parent line\n");
    repo.stage_all();
    repo.commit("child edits");
    let child = repo.head_sha();
    repo.checkout("parent");
    repo.create_file("parent-later.txt", "later parent work\n");
    repo.create_file("scratch/design.md", "updated parent design\n");
    repo.stage_all();
    repo.commit("parent advances");
    let parent = repo.head_sha();
    repo.checkout("child");
    sync_with_recovery(
        repo.path(),
        &SyncOptions {
            onto: "parent".into(),
            push: false,
            fork_base: Some(fork),
        },
        &NullProgress,
    )
    .unwrap();
    assert_eq!(git(repo.path(), &["rev-parse", "HEAD^1"]), child);
    repo.checkout("main");
    git(repo.path(), &["merge", "--squash", "parent"]);
    git(repo.path(), &["commit", "-m", "squash parent"]);
    repo.create_file("main-later.txt", "later main work\n");
    repo.stage_all();
    repo.commit("main advances");
    repo.push();
    let main = repo.head_sha();
    repo.checkout("child");
    let before = repo.head_sha();
    sync_with_recovery(
        repo.path(),
        &SyncOptions {
            onto: "origin/main".into(),
            push: false,
            fork_base: Some(parent),
        },
        &NullProgress,
    )
    .unwrap();
    assert_eq!(
        git(repo.path(), &["show", "-s", "--format=%P", "HEAD"]),
        format!("{before} {main}")
    );
    assert_eq!(
        std::fs::read_to_string(repo.path().join("shared.txt")).unwrap(),
        "child edits the parent line\n"
    );
    assert_eq!(
        git(repo.path(), &["diff", "--name-only", "origin/main...HEAD"]),
        "shared.txt"
    );
    assert_eq!(
        std::fs::read_to_string(repo.path().join("scratch/design.md")).unwrap(),
        "updated parent design\n"
    );
}

#[test]
fn squash_parent_conflict_retains_real_target_and_can_abort_or_continue() {
    let _env = EnvGuard::new(&[]);
    for abort in [true, false] {
        let repo = TestRepo::new();
        repo.create_branch("parent");
        repo.create_file("shared.txt", "parent\n");
        repo.stage_all();
        repo.commit("parent");
        let fork = repo.head_sha();
        repo.create_branch("child");
        repo.create_file("shared.txt", "child\n");
        repo.stage_all();
        repo.commit("child");
        let child = repo.head_sha();
        repo.checkout("main");
        git(repo.path(), &["merge", "--squash", "parent"]);
        git(repo.path(), &["commit", "-m", "squash parent"]);
        repo.create_file("shared.txt", "later upstream edit\n");
        repo.stage_all();
        repo.commit("upstream changes parent line");
        repo.push();
        let target = repo.head_sha();
        repo.checkout("child");
        let result = sync_with_recovery(
            repo.path(),
            &SyncOptions {
                onto: "origin/main".into(),
                push: false,
                fork_base: Some(fork),
            },
            &NullProgress,
        );
        assert!(matches!(result, Err(OpsError::SyncConflict { .. })));
        drop(result);
        assert_eq!(git(repo.path(), &["rev-parse", "MERGE_HEAD"]), target);
        if abort {
            loopflow_execution::ops::abort_sync_for_resolution(repo.path(), false).unwrap();
            assert_eq!(repo.head_sha(), child);
            assert_eq!(
                std::fs::read_to_string(repo.path().join("shared.txt")).unwrap(),
                "child\n"
            );
        } else {
            // Simulate owner death before the temporary comparison target was replaced.
            let directory = loopflow_execution::git::absolute_git_dir(repo.path()).unwrap();
            std::fs::write(directory.join("MERGE_HEAD"), format!("{child}\n")).unwrap();
            repo.create_file("shared.txt", "reviewed combined content\n");
            continue_sync_for_resolution(repo.path(), false).unwrap();
            assert_eq!(
                git(repo.path(), &["show", "-s", "--format=%P", "HEAD"]),
                format!("{child} {target}")
            );
        }
    }
}

/// Run an operation step the way a Graph process does: as its own `lf` command.
fn run_graph_command(repo: &std::path::Path, command: &loopflow_execution::graph::Command) {
    let output = Command::new(env!("CARGO_BIN_EXE_lf"))
        .args(&command.argv()[1..])
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn saved_graph_command_migrates_and_merges_through_the_cli_path() {
    let _env = EnvGuard::new(&[]);
    let repo = TestRepo::new();
    repo.create_branch("feature");
    repo.create_file("feature.txt", "saved work\n");
    repo.stage_all();
    repo.commit("saved work");
    let original = repo.head_sha();
    repo.checkout("main");
    repo.create_file("main.txt", "upstream\n");
    repo.stage_all();
    repo.commit("upstream");
    repo.push();
    let target = repo.head_sha();
    repo.checkout("feature");
    let command: loopflow_execution::graph::Command =
        serde_json::from_str(r#"{"command":"rebase","args":["origin/main"]}"#).unwrap();
    run_graph_command(repo.path(), &command);
    assert_eq!(
        git(repo.path(), &["show", "-s", "--format=%P", "HEAD"]),
        format!("{original} {target}")
    );
    assert_eq!(
        git(repo.path(), &["rev-parse", "origin/feature"]),
        repo.head_sha()
    );
    assert_eq!(
        serde_json::to_value(command).unwrap(),
        serde_json::json!({"command":"sync", "args":["origin/main"]})
    );
}

#[test]
fn saved_graph_sync_follows_task_parent_and_skips_an_already_contained_head() {
    let repo = TestRepo::new();
    let home = tempfile::tempdir().unwrap();
    let child_dir = tempfile::tempdir().unwrap();
    let _env = EnvGuard::with_lf_home(
        &[
            (
                "codex",
                "#!/bin/sh\necho 'unexpected conflict agent' >&2\nexit 97\n",
            ),
            (
                "claude",
                "#!/bin/sh\necho 'unexpected conflict agent' >&2\nexit 97\n",
            ),
            (
                "opencode",
                "#!/bin/sh\necho 'unexpected conflict agent' >&2\nexit 97\n",
            ),
        ],
        home.path(),
    );
    repo.create_branch("parent");
    repo.create_file("shared.txt", "parent\n");
    repo.stage_all();
    repo.commit("Parent work");
    repo.push_new_branch("parent");
    let fork = repo.head_sha();
    let parent = support::register_task_with_pr(home.path(), repo.path(), "parent", &fork);
    let child_path = child_dir.path().join("child");
    git(
        repo.path(),
        &[
            "worktree",
            "add",
            "-b",
            "child",
            child_path.to_str().unwrap(),
        ],
    );
    let child = support::register_sibling_task(&parent, "INF-124", "child", &child_path);
    stack_on_published_parent(&parent, &child, &parent.pr.base_commit, None);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    std::fs::write(child_path.join("shared.txt"), "child\n").unwrap();
    git(&child_path, &["commit", "-am", "Child work"]);
    let child_head = git(&child_path, &["rev-parse", "HEAD"]);

    repo.checkout("main");
    repo.create_file("shared.txt", "conflicting main\n");
    repo.stage_all();
    repo.commit("Main moves independently");
    repo.push();
    let main_head = repo.head_sha();
    let command = serde_json::from_str(r#"{"command":"sync","args":[]}"#).unwrap();
    let sync = || run_graph_command(&child_path, &command);
    assert_eq!(
        plan_sync(&child_path, Some("origin/parent"), Some(fork.clone()))
            .unwrap()
            .strategy,
        SyncStrategy::Noop
    );
    sync();
    assert_eq!(git(&child_path, &["rev-parse", "HEAD"]), child_head);
    assert_eq!(
        git(&child_path, &["ls-remote", "--heads", "origin", "child"]),
        ""
    );
    assert_eq!(
        loopflow_execution::git::intervention_state(&child_path).unwrap(),
        None
    );

    repo.checkout("parent");
    repo.create_file("parent-update.txt", "later parent work\n");
    repo.stage_all();
    repo.commit("Parent advances");
    repo.push();
    let parent_head = repo.head_sha();
    sync();
    assert_eq!(
        git(&child_path, &["show", "-s", "--format=%P", "HEAD"]),
        format!("{child_head} {parent_head}")
    );
    assert!(!loopflow_execution::git::is_ancestor(&child_path, &main_head, "HEAD").unwrap());
    assert_eq!(
        std::fs::read_to_string(child_path.join("shared.txt")).unwrap(),
        "child\n"
    );
    let merged_head = git(&child_path, &["rev-parse", "HEAD"]);
    sync();
    assert_eq!(git(&child_path, &["rev-parse", "HEAD"]), merged_head);
    let saved = runtime
        .block_on(parent.store.get_task(&child.id))
        .unwrap()
        .unwrap();
    assert_eq!(saved.base_commit, parent_head);
    assert_eq!(saved.parent_pr_id, Some(parent.pr.id));
    assert!(
        runtime
            .block_on(parent.store.active_task_pr(&child.id))
            .unwrap()
            .is_none(),
        "sync updates placement without inventing a PR"
    );
}

#[test]
fn persistent_refresh_preserves_local_plans_and_followup_after_merge() {
    let _env = EnvGuard::new(&[]);
    let repo = TestRepo::new();
    let persistent = repo.create_persistent_worktree("repo");
    std::fs::write(persistent.join("memory.md"), "accepted\n").unwrap();
    loopflow_execution::ops::commit_selected(&persistent, &["memory.md".into()], Some("Memory"))
        .unwrap();
    git(repo.path(), &["merge", "--squash", "repo"]);
    repo.commit("Merged document PR");
    repo.push();
    std::fs::create_dir_all(persistent.join("scratch")).unwrap();
    std::fs::write(persistent.join("scratch/plan.md"), "private\n").unwrap();
    std::fs::write(persistent.join("memory.md"), "followup\n").unwrap();
    sync_with_recovery(
        &persistent,
        &SyncOptions {
            onto: "origin/main".into(),
            push: false,
            fork_base: None,
        },
        &NullProgress,
    )
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(persistent.join("memory.md")).unwrap(),
        "followup\n"
    );
    assert_eq!(
        std::fs::read_to_string(persistent.join("scratch/plan.md")).unwrap(),
        "private\n"
    );
    // Everything committed had landed, so the branch restarts from main
    // instead of carrying its squash-merged commit into the next PR.
    assert_eq!(
        git(&persistent, &["rev-parse", "HEAD"]),
        git(&persistent, &["rev-parse", "origin/main"])
    );
    loopflow_execution::ops::commit_selected(&persistent, &["memory.md".into()], Some("Followup"))
        .unwrap();
    assert!(git(
        &persistent,
        &["diff", "origin/main...HEAD", "--", "memory.md"]
    )
    .contains("+followup"));
    assert_eq!(
        git(&persistent, &["rev-list", "--count", "origin/main..HEAD"]).trim(),
        "1"
    );
}

#[test]
fn persistent_memory_conflict_keeps_private_scratch_and_recovery() {
    let _env = EnvGuard::new(&[]);
    let repo = TestRepo::new();
    repo.create_file("memory.md", "base\n");
    repo.stage_all();
    repo.commit("base memory");
    repo.push();
    let persistent = repo.create_persistent_worktree("repo");
    std::fs::write(persistent.join("memory.md"), "persistent\n").unwrap();
    loopflow_execution::ops::commit_selected(
        &persistent,
        &["memory.md".into()],
        Some("Local decision"),
    )
    .unwrap();
    std::fs::create_dir_all(persistent.join("scratch")).unwrap();
    std::fs::write(persistent.join("scratch/private.md"), "private\n").unwrap();
    repo.create_file("memory.md", "upstream\n");
    repo.stage_all();
    repo.commit("competing decision");
    repo.push();
    let error = sync_with_recovery(
        &persistent,
        &SyncOptions {
            onto: "origin/main".into(),
            push: false,
            fork_base: None,
        },
        &NullProgress,
    )
    .unwrap_err();
    assert!(matches!(
        error,
        OpsError::SyncConflict {
            recovery: Some(_),
            ..
        }
    ));
    assert!(std::fs::read_to_string(persistent.join("memory.md"))
        .unwrap()
        .contains("<<<<<<<"));
    assert_eq!(
        std::fs::read_to_string(persistent.join("scratch/private.md")).unwrap(),
        "private\n"
    );
}

#[test]
fn refresh_and_sync_follow_the_default_branch_upstream_in_a_fork() {
    let _env = EnvGuard::new(&[]);
    let repo = TestRepo::new();
    let upstream = tempfile::tempdir().unwrap();
    git(
        repo.path(),
        &[
            "clone",
            repo.bare_path().to_str().unwrap(),
            upstream.path().to_str().unwrap(),
        ],
    );
    git(
        upstream.path(),
        &["config", "user.name", "Upstream Fixture"],
    );
    git(
        upstream.path(),
        &["config", "user.email", "fixture@example.invalid"],
    );
    // A non-bare local upstream is sufficient for fetch-only integration.
    git(
        repo.path(),
        &[
            "remote",
            "add",
            "upstream",
            upstream.path().to_str().unwrap(),
        ],
    );
    git(repo.path(), &["fetch", "upstream"]);
    git(
        repo.path(),
        &["branch", "--set-upstream-to=upstream/main", "main"],
    );
    let origin_head = git(repo.path(), &["rev-parse", "origin/main"]);
    std::fs::write(upstream.path().join("upstream.txt"), "upstream work").unwrap();
    git(upstream.path(), &["add", "upstream.txt"]);
    git(upstream.path(), &["commit", "-m", "upstream work"]);
    let upstream_head = git(upstream.path(), &["rev-parse", "HEAD"]);
    repo.create_branch("feature");
    repo.create_file("feature.txt", "local work");
    repo.stage_all();
    repo.commit("feature work");
    loopflow_execution::ops::checkout::refresh_main(repo.path(), &NullProgress).unwrap();
    assert_eq!(git(repo.path(), &["rev-parse", "main"]), upstream_head);
    assert_eq!(git(repo.path(), &["rev-parse", "origin/main"]), origin_head);
    git(repo.path(), &["branch", "parent"]);
    loopflow_execution::git::worktrees::record_stacked_base(repo.path(), "feature", "parent")
        .unwrap();
    let plan = plan_sync(repo.path(), None, None).unwrap();
    assert_eq!(plan.base_ref, "upstream/main");
    sync_with_recovery(
        repo.path(),
        &SyncOptions {
            onto: plan.base_ref,
            push: false,
            fork_base: None,
        },
        &NullProgress,
    )
    .unwrap();
    assert_eq!(
        loopflow_execution::git::worktrees::stacked_base(repo.path()).unwrap(),
        None
    );
    assert_eq!(
        std::fs::read_to_string(repo.path().join("upstream.txt")).unwrap(),
        "upstream work"
    );
    assert_eq!(
        std::fs::read_to_string(repo.path().join("feature.txt")).unwrap(),
        "local work"
    );
}

#[test]
fn cli_sync_to_explicit_local_branch_needs_no_remote_access() {
    let _env = EnvGuard::new(&[]);
    let repo = TestRepo::new();
    repo.create_branch("feature");
    repo.create_file("feature.txt", "local feature");
    repo.stage_all();
    repo.commit("feature work");
    repo.checkout("main");
    repo.create_file("base.txt", "local base");
    repo.stage_all();
    repo.commit("base work");
    repo.checkout("feature");
    git(
        repo.path(),
        &[
            "remote",
            "set-url",
            "origin",
            "/nonexistent/lf-demo-remote.git",
        ],
    );
    let output = Command::new(env!("CARGO_BIN_EXE_lf"))
        .args(["sync", "--manual", "main"])
        .current_dir(repo.path())
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(repo.path().join("base.txt")).unwrap(),
        "local base"
    );
    assert_eq!(
        std::fs::read_to_string(repo.path().join("feature.txt")).unwrap(),
        "local feature"
    );
}

#[test]
fn sync_preserves_work_with_ignored_telemetry() {
    assert_sync_preserves_work_with_telemetry(true);
}

#[test]
fn sync_preserves_work_with_unignored_telemetry() {
    assert_sync_preserves_work_with_telemetry(false);
}

fn create_telemetry_sync_repo(ignored: bool) -> TestRepo {
    let repo = TestRepo::new();
    repo.create_file(
        ".gitignore",
        if ignored {
            "/.lf/tmp/\n/ignored.txt\n"
        } else {
            "/ignored.txt\n"
        },
    );
    for path in ["modified.txt", "deleted.txt", "renamed.txt"] {
        repo.create_file(path, "original\n");
    }
    repo.stage_all();
    repo.commit("base files");
    repo.create_branch("feature");
    repo.create_file("feature.txt", "feature\n");
    repo.stage_all();
    repo.commit("feature work");
    repo.checkout("main");
    repo.create_file("upstream.txt", "upstream\n");
    repo.stage_all();
    repo.commit("upstream work");
    repo.push();
    repo.checkout("feature");
    repo
}

fn run_sync_cli(repo: &TestRepo) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_lf"))
        .args(["sync", "origin/main"])
        .current_dir(repo.path())
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap()
}

fn assert_sync_succeeds(repo: &TestRepo) {
    let output = run_sync_cli(repo);
    assert!(
        output.status.success(),
        "lf sync failed in {}: {}\n{}",
        repo.path().display(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn assert_sync_preserves_work_with_telemetry(ignored: bool) {
    let _env = EnvGuard::new(&[]);
    let repo = create_telemetry_sync_repo(ignored);
    let original_head = repo.head_sha();
    repo.create_file("modified.txt", "staged edit\n");
    repo.create_file("staged.txt", "staged addition\n");
    git(repo.path(), &["mv", "renamed.txt", "renamed file.txt"]);
    git(repo.path(), &["add", "modified.txt", "staged.txt"]);
    repo.create_file("modified.txt", "staged edit\nunstaged edit\n");
    std::fs::remove_file(repo.path().join("deleted.txt")).unwrap();
    let additions = [
        "space name.txt",
        "日本語.txt",
        "line\nbreak.txt",
        "-leading.txt",
        ":(exclude)literal.txt",
        ".lf/tmp-neighbor/user.txt",
        "nested/.lf/tmp/user.txt",
    ];
    for path in additions {
        repo.create_file(path, "new work\n");
    }
    let telemetry = [".lf/tmp/metrics/ops.jsonl", ".lf/tmp/.hidden/nested.jsonl"];
    for path in telemetry {
        repo.create_file(path, "{\"existing\":true}\n");
    }
    repo.create_file("ignored.txt", "ignored bytes\n");

    assert_sync_succeeds(&repo);
    let checkpoint = git(repo.path(), &["rev-parse", "HEAD^1"]);
    assert_eq!(
        git(repo.path(), &["rev-parse", &format!("{checkpoint}^")]),
        original_head
    );
    git(
        repo.path(),
        &["merge-base", "--is-ancestor", "origin/main", "HEAD"],
    );
    for (path, expected) in [
        ("modified.txt", "staged edit\nunstaged edit"),
        ("staged.txt", "staged addition"),
        ("renamed file.txt", "original"),
    ]
    .into_iter()
    .chain(additions.map(|path| (path, "new work")))
    {
        for revision in [&checkpoint, "HEAD"] {
            assert_eq!(
                git(repo.path(), &["show", &format!("{revision}:{path}")]),
                expected
            );
        }
        assert_eq!(
            std::fs::read_to_string(repo.path().join(path)).unwrap(),
            format!("{expected}\n")
        );
    }
    for revision in [&checkpoint, "HEAD"] {
        assert!(git(
            repo.path(),
            &[
                "ls-tree",
                "-r",
                "--name-only",
                revision,
                "--",
                ".lf/tmp",
                "ignored.txt",
                "deleted.txt",
                "renamed.txt",
            ],
        )
        .is_empty());
    }
    assert_eq!(git(repo.path(), &["show", "HEAD:upstream.txt"]), "upstream");
    let synced_head = repo.head_sha();
    assert_sync_succeeds(&repo);
    assert_eq!(repo.head_sha(), synced_head);
    for path in telemetry {
        // Sync appends to ops.jsonl; preserve its existing bytes as well.
        assert!(std::fs::read_to_string(repo.path().join(path))
            .unwrap()
            .starts_with("{\"existing\":true}\n"));
    }
    assert_eq!(
        std::fs::read_to_string(repo.path().join("ignored.txt")).unwrap(),
        "ignored bytes\n"
    );
    assert!(git(repo.path(), &["diff", "HEAD"]).is_empty());
    assert!(git(repo.path(), &["stash", "list"]).is_empty());
}

#[test]
fn sync_preserves_work_with_whitespace_only_filename() {
    let _env = EnvGuard::new(&[]);
    let repo = create_telemetry_sync_repo(true);
    repo.create_file("   ", "ordinary work\n");

    assert_sync_succeeds(&repo);
    for revision in ["HEAD^1", "HEAD"] {
        assert_eq!(
            git(repo.path(), &["show", &format!("{revision}:   ")]),
            "ordinary work"
        );
    }
    assert_eq!(
        std::fs::read_to_string(repo.path().join("   ")).unwrap(),
        "ordinary work\n"
    );
}

#[test]
fn sync_preserves_work_with_prestaged_telemetry() {
    let _env = EnvGuard::new(&[]);
    for ignored in [false, true] {
        for ordinary_edits in [false, true] {
            let repo = create_telemetry_sync_repo(ignored);
            let modified = ".lf/tmp/modified.jsonl";
            let deleted = ".lf/tmp/deleted.jsonl";
            for path in [modified, deleted] {
                repo.create_file(path, "committed telemetry\n");
            }
            git(repo.path(), &["add", "-f", "--", modified, deleted]);
            repo.commit("existing telemetry baseline");
            let original_head = repo.head_sha();
            let telemetry_tree = git(repo.path(), &["rev-parse", "HEAD:.lf/tmp"]);
            let telemetry = ".lf/tmp/.hidden/staged\ntelemetry.jsonl";
            for path in [telemetry, modified] {
                repo.create_file(path, "staged telemetry\n");
            }
            git(repo.path(), &["rm", "--", deleted]);
            git(repo.path(), &["add", "-f", "--", telemetry, modified]);
            let staged_telemetry = git(repo.path(), &["diff", "--cached", "--binary"]);
            for path in [telemetry, modified] {
                repo.create_file(path, "staged telemetry\nworking telemetry\n");
            }
            let working_telemetry = git(repo.path(), &["diff", "--binary"]);
            if ordinary_edits {
                repo.create_file("modified.txt", "staged work\n");
                repo.create_file("ignored.txt", "explicitly staged work\n");
                git(repo.path(), &["add", "-f", "modified.txt", "ignored.txt"]);
                repo.create_file("modified.txt", "staged work\nworking work\n");
                repo.create_file("new.txt", "new work\n");
            }

            assert_sync_succeeds(&repo);
            let parent = git(repo.path(), &["rev-parse", "HEAD^1"]);
            if ordinary_edits {
                assert_eq!(
                    git(repo.path(), &["rev-parse", &format!("{parent}^")]),
                    original_head
                );
                for revision in [&parent, "HEAD"] {
                    for (path, content) in [
                        ("modified.txt", "staged work\nworking work"),
                        ("ignored.txt", "explicitly staged work"),
                        ("new.txt", "new work"),
                    ] {
                        assert_eq!(
                            git(repo.path(), &["show", &format!("{revision}:{path}")]),
                            content
                        );
                    }
                }
            } else {
                assert_eq!(parent, original_head);
            }
            for revision in [&parent, "HEAD"] {
                assert_eq!(
                    git(repo.path(), &["rev-parse", &format!("{revision}:.lf/tmp")]),
                    telemetry_tree
                );
            }
            assert_eq!(git(repo.path(), &["show", "HEAD:upstream.txt"]), "upstream");
            let synced_head = repo.head_sha();
            assert_sync_succeeds(&repo);
            assert_eq!(repo.head_sha(), synced_head);
            assert_eq!(
                git(repo.path(), &["diff", "--cached", "--binary"]),
                staged_telemetry
            );
            assert_eq!(git(repo.path(), &["diff", "--binary"]), working_telemetry);
            assert!(!repo.path().join(deleted).exists());
            assert!(git(repo.path(), &["stash", "list"]).is_empty());
        }
    }
}

#[test]
fn sync_preserves_work_with_missing_or_only_telemetry_without_checkpoint() {
    let _env = EnvGuard::new(&[]);
    for ignored in [false, true] {
        for present in [false, true] {
            let repo = create_telemetry_sync_repo(ignored);
            let original_head = repo.head_sha();
            if present {
                repo.create_file(".lf/tmp/local.jsonl", "local telemetry\n");
            }
            assert_sync_succeeds(&repo);
            assert_eq!(git(repo.path(), &["rev-parse", "HEAD^1"]), original_head);
            assert!(git(repo.path(), &["ls-tree", "-r", "HEAD", "--", ".lf/tmp"]).is_empty());
            assert_eq!(git(repo.path(), &["show", "HEAD:upstream.txt"]), "upstream");
            if present {
                assert_eq!(
                    std::fs::read_to_string(repo.path().join(".lf/tmp/local.jsonl")).unwrap(),
                    "local telemetry\n"
                );
            }
            assert!(git(repo.path(), &["stash", "list"]).is_empty());
        }
    }
}

#[test]
fn sync_preserves_work_with_conflicting_telemetry_in_recovery_stash() {
    let _env = EnvGuard::new(&[]);
    let repo = TestRepo::new();
    let telemetry = ".lf/tmp/local.jsonl";
    repo.create_file(".gitignore", "/.lf/tmp/\n");
    repo.create_file(telemetry, "baseline\n");
    git(repo.path(), &["add", "-f", ".gitignore", telemetry]);
    repo.commit("tracked telemetry baseline");
    repo.create_branch("feature");
    repo.create_file("feature.txt", "feature\n");
    repo.stage_all();
    repo.commit("feature work");
    repo.checkout("main");
    repo.create_file(telemetry, "upstream\n");
    repo.stage_all();
    repo.commit("upstream telemetry");
    repo.push();
    repo.checkout("feature");
    repo.create_file(telemetry, "staged telemetry\n");
    git(repo.path(), &["add", "-f", telemetry]);
    repo.create_file(telemetry, "working telemetry\n");
    repo.create_file("ordinary.txt", "ordinary work\n");

    let output = run_sync_cli(&repo);
    assert!(!output.status.success());
    let stash = git(repo.path(), &["rev-parse", "refs/stash"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(&format!("git stash apply --index {stash}")),
        "{stderr}"
    );
    for (revision, content) in [
        ("HEAD^1", "baseline"),
        ("HEAD", "upstream"),
        ("refs/stash^2", "staged telemetry"),
        ("refs/stash", "working telemetry"),
    ] {
        assert_eq!(
            git(repo.path(), &["show", &format!("{revision}:{telemetry}")]),
            content
        );
    }
    assert_eq!(
        git(repo.path(), &["show", "HEAD:ordinary.txt"]),
        "ordinary work"
    );
    assert!(!repo.path().join(".lf/tmp/metrics/ops.jsonl").exists());
}

#[test]
fn sync_preserves_work_with_locked_index_and_reports_failure() {
    let _env = EnvGuard::new(&[]);
    let repo = create_telemetry_sync_repo(true);
    repo.create_file("modified.txt", "staged\n");
    git(repo.path(), &["add", "modified.txt"]);
    repo.create_file("modified.txt", "staged\nunstaged\n");
    repo.create_file("untracked.txt", "new work\n");
    repo.create_file(".lf/tmp/local.jsonl", "local telemetry\n");
    let head = repo.head_sha();
    let index = std::fs::read(repo.path().join(".git/index")).unwrap();
    let status = git(repo.path(), &["status", "--porcelain"]);
    repo.create_file(".git/index.lock", "lock owner\n");

    let output = run_sync_cli(&repo);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("index.lock"), "{stderr}");
    assert_eq!(repo.head_sha(), head);
    assert_eq!(
        std::fs::read(repo.path().join(".git/index")).unwrap(),
        index
    );
    assert_eq!(git(repo.path(), &["status", "--porcelain"]), status);
    for (path, expected) in [
        ("modified.txt", "staged\nunstaged\n"),
        ("untracked.txt", "new work\n"),
        (".lf/tmp/local.jsonl", "local telemetry\n"),
        (".git/index.lock", "lock owner\n"),
    ] {
        assert_eq!(
            std::fs::read_to_string(repo.path().join(path)).unwrap(),
            expected
        );
    }
    assert!(!repo.path().join(".lf/tmp/metrics/ops.jsonl").exists());
    assert!(git(repo.path(), &["stash", "list"]).is_empty());
}

#[test]
fn ordinary_scratch_changes_are_authored_work() {
    let _env = EnvGuard::new(&[]);
    let repo = TestRepo::new();
    repo.create_file("scratch/research.md", "existing research");
    repo.stage_all();
    repo.commit("Repository research");
    repo.push();
    repo.create_branch("feature");
    repo.create_file("scratch/research.md", "updated research");
    let plan = plan_sync(repo.path(), None, None).unwrap();
    assert_eq!(plan.class, SyncClass::CleanAuthored);
    assert_eq!(plan.strategy, SyncStrategy::MergeTarget);
}

#[test]
fn stacked_sync_merges_ordinary_scratch_from_the_parent() {
    let _env = EnvGuard::new(&[]);
    let repo = TestRepo::new();
    repo.create_branch("parent");
    repo.create_file("scratch/design.md", "parent design");
    repo.stage_all();
    repo.commit("Parent design");
    let fork = repo.head_sha();
    repo.create_branch("child");
    repo.create_file("scratch/child.md", "child design");
    repo.stage_all();
    repo.commit("Child design");
    repo.checkout("parent");
    repo.create_file("scratch/parent.md", "parent addition");
    repo.stage_all();
    repo.commit("Parent addition");
    repo.checkout("child");
    sync_with_recovery(
        repo.path(),
        &SyncOptions {
            onto: "parent".into(),
            push: false,
            fork_base: Some(fork),
        },
        &NullProgress,
    )
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(repo.path().join("scratch/parent.md")).unwrap(),
        "parent addition"
    );
    assert_eq!(
        std::fs::read_to_string(repo.path().join("scratch/child.md")).unwrap(),
        "child design"
    );
}

#[test]
fn independently_added_scratch_is_merged_without_losing_either_version() {
    let _env = EnvGuard::new(&[]);
    let repo = TestRepo::new();
    repo.create_branch("feature");
    repo.create_file("scratch/design.md", "local notes\n");
    repo.stage_all();
    repo.commit("Local notes");
    repo.checkout("main");
    repo.create_file("scratch/design.md", "upstream notes\n");
    repo.stage_all();
    repo.commit("Upstream notes");
    repo.push();
    repo.checkout("feature");
    let plan = plan_sync(repo.path(), None, None).unwrap();
    assert_eq!(plan.strategy, SyncStrategy::MergeTarget);
    let result = sync_with_recovery(
        repo.path(),
        &SyncOptions {
            onto: "origin/main".into(),
            push: false,
            fork_base: None,
        },
        &NullProgress,
    );
    assert!(matches!(result, Err(OpsError::SyncConflict { .. })));
    let notes = std::fs::read_to_string(repo.path().join("scratch/design.md")).unwrap();
    assert!(notes.contains("local notes"));
    assert!(notes.contains("upstream notes"));
}

#[test]
fn graph_sync_keeps_an_unpublished_scratch_commit_and_its_edits() {
    // LOO-578: a kickoff commit adding only scratch notes, then implementation
    // edits, then a Graph's `op: sync`. The branch must keep its commit.
    let _env = EnvGuard::new(&[]);
    let repo = TestRepo::new();
    repo.create_file("lib.txt", "original\n");
    repo.stage_all();
    repo.commit("library");
    repo.push();
    repo.create_branch("feature");
    repo.create_file("scratch/plan.md", "plan\n");
    repo.create_file("scratch/questions.md", "questions\n");
    repo.stage_all();
    repo.commit("kickoff");
    let kickoff = repo.head_sha();
    repo.checkout("main");
    repo.create_file("main.txt", "upstream\n");
    repo.stage_all();
    repo.commit("upstream");
    repo.push();
    repo.checkout("feature");
    repo.create_file("scratch/plan.md", "plan, implemented\n");
    repo.create_file("lib.txt", "implemented\n");
    repo.create_file("src/new.rs", "fn new() {}\n");

    let command: loopflow_execution::graph::Command =
        serde_json::from_str(r#"{"command":"sync","args":["origin/main"]}"#).unwrap();
    run_graph_command(repo.path(), &command);

    git(
        repo.path(),
        &["merge-base", "--is-ancestor", &kickoff, "HEAD"],
    );
    git(
        repo.path(),
        &["merge-base", "--is-ancestor", "origin/main", "HEAD"],
    );
    for (path, content) in [
        ("scratch/plan.md", "plan, implemented\n"),
        ("scratch/questions.md", "questions\n"),
        ("lib.txt", "implemented\n"),
        ("src/new.rs", "fn new() {}\n"),
        ("main.txt", "upstream\n"),
    ] {
        assert_eq!(
            std::fs::read_to_string(repo.path().join(path)).unwrap(),
            content
        );
    }
    assert!(!git(repo.path(), &["stash", "list"]).contains("lf checkout update"));
}

#[test]
fn sync_runs_the_strategy_it_records_for_a_dirty_branch() {
    // LOO-578: `lf sync` classified the branch with its edits, stashed them,
    // then classified again on the cleaned tree and ran that plan instead.
    let _env = EnvGuard::new(&[]);
    let repo = TestRepo::new();
    repo.create_file("lib.txt", "original\n");
    repo.stage_all();
    repo.commit("library");
    repo.push();
    repo.create_branch("feature");
    repo.checkout("main");
    repo.create_file("main.txt", "upstream\n");
    repo.stage_all();
    repo.commit("upstream");
    repo.push();
    repo.checkout("feature");
    repo.create_file("lib.txt", "edited\n");

    let output = Command::new(env!("CARGO_BIN_EXE_lf"))
        .args(["sync", "origin/main"])
        .current_dir(repo.path())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");

    let metrics = std::fs::read_to_string(repo.path().join(".lf/tmp/metrics/ops.jsonl")).unwrap();
    let metric: serde_json::Value = serde_json::from_str(metrics.lines().last().unwrap()).unwrap();
    assert_eq!(metric["class"], "clean_authored");
    assert_eq!(metric["strategy"], "merge_target");
    // A merge commits even here; a reset would leave HEAD at the target.
    assert_ne!(
        repo.head_sha(),
        git(repo.path(), &["rev-parse", "origin/main"])
    );
    assert_eq!(
        std::fs::read_to_string(repo.path().join("lib.txt")).unwrap(),
        "edited\n"
    );
    git(
        repo.path(),
        &["merge-base", "--is-ancestor", "origin/main", "HEAD"],
    );
}

#[test]
fn uncommitted_edits_that_conflict_with_main_reach_the_resolver_not_a_stash() {
    // LOO-659: a Graph's `sync` stashed an implement step's edits, merged main,
    // then failed restoring them, leaving hours of work only in the stash.
    let resolver = r#"#!/usr/bin/python3
import json, subprocess, sys
if '--version' in sys.argv:
    print('fixture')
    sys.exit(0)
message = json.loads(sys.stdin.readline())
print(json.dumps({'type': 'system', 'subtype': 'init', 'session_id': 'fixture-thread'}), flush=True)
open('conflict.txt', 'w').write('feature and main\n')
subprocess.run(['git', 'add', 'conflict.txt'], check=True)
subprocess.run(['git', '-c', 'core.editor=true', 'commit', '--no-edit'], check=True, stdout=sys.stderr)
print(json.dumps({'type': 'assistant', 'message': {'content': [{'type': 'text', 'text': 'resolved'}]}}), flush=True)
print(json.dumps({'type': 'result', 'uuid': 'fixture-result', 'session_id': 'fixture-thread', 'subtype': 'success', 'is_error': False, 'result': 'resolved'}), flush=True)
for line in sys.stdin:
    pass
"#;
    let _env = EnvGuard::new(&[("claude", resolver)]);
    let repo = TestRepo::new();
    repo.create_file("conflict.txt", "original\n");
    repo.create_file(".lf/config.yaml", "agent: claude\n");
    repo.create_file(".gitignore", ".lf/prompts/\n.lf/tmp/\n");
    repo.stage_all();
    repo.commit("original");
    repo.push();
    repo.create_branch("feature");
    repo.checkout("main");
    repo.create_file("conflict.txt", "main line\n");
    repo.stage_all();
    repo.commit("main work");
    repo.push();
    repo.checkout("feature");
    repo.create_file("conflict.txt", "feature line\n");
    repo.create_file("src/new.rs", "fn new() {}\n");

    let output = Command::new(env!("CARGO_BIN_EXE_lf"))
        .args(["sync", "origin/main"])
        .current_dir(repo.path())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");

    assert!(git(repo.path(), &["stash", "list"]).is_empty());
    assert_eq!(git(repo.path(), &["status", "--porcelain"]), "");
    git(
        repo.path(),
        &["merge-base", "--is-ancestor", "origin/main", "HEAD"],
    );
    let checkpoint = git(repo.path(), &["rev-parse", "HEAD^1"]);
    assert_eq!(
        git(
            repo.path(),
            &["show", &format!("{checkpoint}:conflict.txt")]
        ),
        "feature line"
    );
    for (path, content) in [
        ("conflict.txt", "feature and main\n"),
        ("src/new.rs", "fn new() {}\n"),
    ] {
        assert_eq!(
            std::fs::read_to_string(repo.path().join(path)).unwrap(),
            content
        );
    }
}

/// A `gh` whose one open PR, #42, keeps its base in `$LF_HOME/pr-base` and
/// logs every call to `$LF_HOME/gh.log`.
const GH_PR_42: &str = r#"#!/bin/sh
test "$1" = "--version" && exit 0
echo "$@" >> "$LF_HOME/gh.log"
base=$(cat "$LF_HOME/pr-base" 2>/dev/null || echo main)
head=$(git rev-parse HEAD)
case "$1 $2" in
  'pr list')
    case "$*" in *merged*) echo '[]' ;; *)
      printf '[{"number":42,"url":"https://github.com/fixture/repo/pull/42","state":"OPEN","isDraft":false,"headRefOid":"%s","baseRefName":"%s"}]\n' "$head" "$base" ;;
    esac ;;
  'pr edit')
    case "$*" in *--base*) printf '%s' "${5}" > "$LF_HOME/pr-base" ;; esac ;;
  'pr view') echo 'https://github.com/fixture/repo/pull/42' ;;
  *) exit 1 ;;
esac
"#;

/// Parent Task INF-123 on pushed branch `parent`, and unstacked child INF-124 on
/// pushed branch `child` with its own open PR #42.
fn parent_and_published_child(
    repo: &TestRepo,
    home: &std::path::Path,
) -> (
    support::RegisteredTask,
    std::path::PathBuf,
    Task,
    std::path::PathBuf,
) {
    let main = repo.head_sha();
    let parent_path = repo.create_named_worktree("parent");
    commit_file(&parent_path, "parent.txt", "parent work\n");
    git(&parent_path, &["push", "-u", "origin", "parent"]);
    let parent = support::register_task_without_pr(home, &parent_path, "parent", &main);
    let child_path = repo.create_named_worktree("child");
    commit_file(&child_path, "child.txt", "child work\n");
    git(&child_path, &["push", "-u", "origin", "child"]);
    let child = support::register_sibling_task(&parent, "INF-124", "child", &child_path);
    publish_child_pr(&parent, &child, &child_path);
    (parent, parent_path, child, child_path)
}

/// Give `child` its own published PR #42 at its current head.
fn publish_child_pr(parent: &support::RegisteredTask, child: &Task, child_path: &std::path::Path) {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let placed = runtime
        .block_on(parent.store.get_task(&child.id))
        .unwrap()
        .unwrap();
    let mut pr = parent.pr.clone();
    pr.id = loopflow_execution::work::task::TaskPrId::new();
    pr.task_id = child.id.clone();
    pr.branch = child.branch.clone();
    pr.slug = child.workspace_slug.clone();
    pr.base_commit = placed.base_commit;
    pr.parent_pr_id = placed.parent_pr_id;
    pr.publication = Some(PrPublication {
        requested_at: pr.created_at,
        presentation: None,
        github: Some(GithubPr {
            number: 42,
            url: "https://github.com/fixture/repo/pull/42".into(),
            head_sha: Some(git(child_path, &["rev-parse", "HEAD"])),
        }),
        merge: None,
    });
    runtime.block_on(parent.store.insert_task_pr(&pr)).unwrap();
}

fn gh_log(home: &std::path::Path) -> String {
    std::fs::read_to_string(home.join("gh.log")).unwrap_or_default()
}

#[test]
fn sync_plan_resolves_open_task_ids_without_mutating() {
    let home = tempfile::TempDir::new().unwrap();
    let repo = TestRepo::new();
    let _env = EnvGuard::with_lf_home(&[("gh", GH_PR_42)], home.path());
    let (parent, _, child, path) = parent_and_published_child(&repo, home.path());
    let head = git(&path, &["rev-parse", "HEAD"]);
    let main = repo.head_sha();
    let output = lf(&path, &["sync", "INF-123", "--plan"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("base: origin/parent\n"), "{stdout}");
    assert!(stdout.contains(&format!("fork_base: {main}\n")), "{stdout}");
    assert!(stdout.contains("strategy: merge_target\n"), "{stdout}");

    let preview = |target: &str| {
        let output = lf(&path, &["ws", "sync", target, "--plan", "--json"]);
        let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        result["plan"].clone()
    };
    let plan = preview("INF-123");
    assert_eq!(plan["base_ref"], "origin/parent");
    assert_eq!(plan["fork_base"], main);
    assert_eq!(plan["strategy"], "merge_target");
    assert_eq!(git(&path, &["rev-parse", "HEAD"]), head);
    assert_eq!(git(&path, &["status", "--porcelain"]), "");
    assert_eq!(gh_log(home.path()), "");
    assert!(task_stack(&path).unwrap().is_none());

    // The next parent shares the child's first commit, unlike the original parent.
    let next = repo.create_named_worktree("next");
    git(&next, &["merge", "--ff-only", "child"]);
    commit_file(&next, "next.txt", "next work\n");
    support::register_sibling_task(&parent, "INF-125", "next", &next);
    lf(&path, &["sync", "INF-123"]);
    let stacked = task_stack(&path).unwrap().unwrap();
    let stacked_head = git(&path, &["rev-parse", "HEAD"]);
    let log = gh_log(home.path());
    assert_ne!(stacked.fork_base, head);
    assert_eq!(preview("INF-123")["fork_base"], stacked.fork_base);
    let restack = preview("INF-125");
    assert_eq!(restack["base_ref"], "next");
    assert_eq!(restack["fork_base"], head);
    assert_eq!(gh_log(home.path()), log);
    assert_eq!(git(&path, &["rev-parse", "HEAD"]), stacked_head);
    assert_eq!(git(&path, &["status", "--porcelain"]), "");
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let saved = runtime
        .block_on(parent.store.get_task(&child.id))
        .unwrap()
        .unwrap();
    assert_eq!(saved.parent_pr_id, Some(stacked.parent_pr));
    assert_eq!(saved.base_commit, stacked.fork_base);
}

#[test]
fn sync_plan_uses_the_unpublished_parent_tip_without_pushing() {
    let home = tempfile::TempDir::new().unwrap();
    let repo = TestRepo::new();
    let _env = EnvGuard::with_lf_home(&[], home.path());
    let path = repo.create_named_worktree("parent");
    commit_file(&path, "parent.txt", "first\n");
    let parent = support::register_task_without_pr(home.path(), &path, "parent", &repo.head_sha());
    let child = repo.create_named_worktree("child");
    support::register_sibling_task(&parent, "INF-124", "child", &child);
    let preview = || {
        let remote = git(
            repo.bare_path(),
            &["branch", "--list", "parent", "--format=%(objectname)"],
        );
        let output = lf(&child, &["sync", "INF-123", "--plan"]);
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(stdout.contains("base: parent\n"), "{stdout}");
        assert_eq!(
            git(
                repo.bare_path(),
                &["branch", "--list", "parent", "--format=%(objectname)"]
            ),
            remote
        );
    };
    preview();
    git(&path, &["push", "origin", "parent"]);
    commit_file(&path, "parent.txt", "second\n");
    preview();
}

#[test]
fn sync_plan_rejects_an_unplaced_parent() {
    let home = tempfile::TempDir::new().unwrap();
    let repo = TestRepo::new();
    let _env = EnvGuard::with_lf_home(&[], home.path());
    let path = repo.create_named_worktree("child");
    let child = support::register_task_without_pr(home.path(), &path, "child", &repo.head_sha());
    let mut parent = child.task.clone();
    parent.id = loopflow_model::id::WorkId::from_issue("unplaced");
    parent.identifier = "INF-125".into();
    parent.tracker_id = None;
    support::planning::seed_unplaced_task(&child.database, &parent);
    let output = Command::new(env!("CARGO_BIN_EXE_lf"))
        .args(["sync", "INF-125", "--plan"])
        .current_dir(&path)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("stack parent INF-125 has no placed branch"),
        "{stderr}"
    );
}

#[test]
fn sync_onto_an_open_task_stacks_it_moves_its_pr_and_main_detaches_it() {
    let home = tempfile::TempDir::new().unwrap();
    let repo = TestRepo::new();
    let _env = EnvGuard::with_lf_home(&[("gh", GH_PR_42)], home.path());
    let (_parent, parent_path, _child, child_path) = parent_and_published_child(&repo, home.path());

    let output = lf(&child_path, &["sync", "INF-123"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("Stacked INF-124 on INF-123; PR #42 now targets parent"),
        "{stdout}"
    );
    assert_eq!(
        std::fs::read_to_string(child_path.join("parent.txt")).unwrap(),
        "parent work\n"
    );
    let stacked = task_stack(&child_path)
        .unwrap()
        .expect("sync records the stack");
    assert_eq!(stacked.live_parent_branch("main").unwrap(), Some("parent"));
    assert!(gh_log(home.path()).contains("pr edit 42 --base parent"));
    let status = lf(&child_path, &["task", "status", "INF-124"]);
    let status = String::from_utf8_lossy(&status.stdout);
    assert!(status.contains("stacked on INF-123 (parent)"), "{status}");

    // The parent moves on; a bare sync follows the record.
    commit_file(&parent_path, "later.txt", "later parent work\n");
    git(&parent_path, &["push", "origin", "parent"]);
    lf(&child_path, &["sync"]);
    assert!(child_path.join("later.txt").exists());

    lf(&child_path, &["sync", "main"]);
    assert!(task_stack(&child_path).unwrap().is_none());
    assert!(!child_path.join("parent.txt").exists());
    assert_eq!(
        std::fs::read_to_string(home.path().join("pr-base")).unwrap(),
        "main"
    );

    // Restacking after a detach brings back the parent's work, though its
    // commits never left the child's history.
    lf(&child_path, &["sync", "INF-123"]);
    assert!(child_path.join("parent.txt").exists());
    assert!(child_path.join("later.txt").exists());
}

#[test]
fn publish_keeps_the_prs_base_and_names_a_disagreement() {
    let home = tempfile::TempDir::new().unwrap();
    let repo = TestRepo::new();
    let open = "#!/bin/sh\nexit 0\n";
    let _env = EnvGuard::with_lf_home(
        &[("gh", GH_PR_42), ("open", open), ("xdg-open", open)],
        home.path(),
    );
    let (parent, _parent_path, child, child_path) = parent_and_published_child(&repo, home.path());
    rusqlite::Connection::open(&parent.database)
        .unwrap()
        .execute(
            "UPDATE tasks SET planning_url='https://linear.app/fixture/issue/INF-124' WHERE id=?1",
            [child.id.as_str()],
        )
        .unwrap();
    lf(
        &child_path,
        &["checkout", "INF-124", "--stack-on", "INF-123"],
    );
    lf(&child_path, &["sync"]);
    let publish = || {
        Command::new(env!("CARGO_BIN_EXE_lf"))
            .args([
                "publish",
                "--title",
                "Child work",
                "--body",
                "Builds on the parent",
            ])
            .current_dir(&child_path)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap()
    };

    std::fs::remove_file(home.path().join("gh.log")).unwrap();
    let agreed = publish();
    assert!(
        agreed.status.success(),
        "{}",
        String::from_utf8_lossy(&agreed.stderr)
    );
    let log = gh_log(home.path());
    assert!(log.contains("pr edit 42 --title"), "{log}");
    assert!(!log.contains("--base"), "{log}");

    // Someone moves the PR on GitHub; publish leaves it and names both sides.
    std::fs::write(home.path().join("pr-base"), "main").unwrap();
    let moved = publish();
    let stderr = String::from_utf8_lossy(&moved.stderr);
    assert!(moved.status.success(), "{stderr}");
    assert!(
        stderr.contains("PR #42 targets main, but INF-124 is stacked on INF-123 (parent)."),
        "{stderr}"
    );
    assert!(
        stderr.contains("Record it: lf sync main. Follow the record: gh pr edit 42 --base parent"),
        "{stderr}"
    );
    assert_eq!(
        std::fs::read_to_string(home.path().join("pr-base")).unwrap(),
        "main"
    );
}

#[test]
fn policy_conflict_aborts_without_pushing_and_reports_the_choice() {
    let home = tempfile::tempdir().unwrap();
    let resolver = support::answering_claude_script(
        r#"```json
{"status":"needs_judgment","summary":"Keep manual dequeue or re-arm?"}
```"#,
        &home.path().join("prompt"),
    );
    let _env = EnvGuard::with_lf_home(&[("claude", &resolver)], home.path());
    let repo = create_conflicting_repo();
    repo.create_file(".lf/config.yaml", "agent: claude\n");
    repo.create_file(".gitignore", ".lf/prompts/\n.lf/tmp/\n");
    repo.stage_all();
    repo.commit("configure resolver");
    repo.push_new_branch("feature");
    let head = repo.head_sha();
    let output = Command::new(env!("CARGO_BIN_EXE_lf"))
        .args(["sync", "origin/main"])
        .current_dir(repo.path())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(
        stderr.contains("needs judgment: Keep manual dequeue or re-arm?")
            && stderr.contains("lf sync --manual"),
        "{stderr}"
    );
    assert_eq!(repo.head_sha(), head);
    assert_eq!(git(repo.path(), &["status", "--porcelain"]), "");
    assert_eq!(
        loopflow_execution::git::intervention_state(repo.path()).unwrap(),
        None
    );
    assert!(git(repo.path(), &["ls-remote", "origin", "refs/heads/feature"]).starts_with(&head));
}

#[test]
fn policy_conflict_already_aborted_by_resolver_keeps_its_summary() {
    let _env = EnvGuard::new(&[]);
    let repo = create_conflicting_repo();
    let head = repo.head_sha();
    let recovery = start_conflicting_recovery(&repo);
    let result = recover_sync(recovery, || {
        loopflow_execution::ops::abort_sync_for_resolution(repo.path(), false)?;
        Err(OpsError::SyncNeedsJudgment {
            onto: "origin/main".into(),
            summary: "Which policy?".into(),
        })
    });
    assert!(
        matches!(result, Err(OpsError::SyncNeedsJudgment { summary, .. }) if summary == "Which policy?")
    );
    assert_eq!(repo.head_sha(), head);
    assert_eq!(git(repo.path(), &["status", "--porcelain"]), "");
    assert!(!repo.path().join(".git/loopflow/rebase-owner.json").exists());
}

#[test]
fn policy_conflict_does_not_abort_a_replacement_merge() {
    let _env = EnvGuard::new(&[]);
    let repo = create_conflicting_repo();
    let recovery = start_conflicting_recovery(&repo);
    let result = recover_sync(recovery, || {
        loopflow_execution::ops::abort_sync_for_resolution(repo.path(), false)?;
        repo.create_branch("other");
        drop(start_conflicting_recovery(&repo));
        Err(OpsError::SyncNeedsJudgment {
            onto: "origin/main".into(),
            summary: "Which policy?".into(),
        })
    });
    assert!(
        matches!(result, Err(OpsError::Message(message)) if message.contains("different merge"))
    );
    assert_eq!(
        loopflow_execution::git::intervention_state(repo.path()).unwrap(),
        Some("merge")
    );
    repo.create_file("conflict.txt", "combined\n");
    git(repo.path(), &["add", "conflict.txt"]);
    continue_sync_for_resolution(repo.path(), false)
        .expect("replacement retained its own branch receipt");
}

mod dirty_unarmed_task_pr {
    use super::*;
    use loopflow_storage::execution::TaskState;
    use loopflow_storage::work::task::{
        GithubObservationResult, PrMergeMode, PrMergeRequest, PrPhase, TaskEventKind,
    };
    use std::fs;
    use std::path::PathBuf;

    struct Fixture {
        _env: EnvGuard,
        repo: TestRepo,
        home: tempfile::TempDir,
        checkout: PathBuf,
        task: support::RegisteredTask,
        head: String,
    }

    impl Fixture {
        fn new(action: &str) -> Self {
            let home = tempfile::tempdir().unwrap();
            let gh = r#"#!/bin/sh
echo "$@" >> "$LF_HOME/gh.log"
case "$*" in
    --version) exit 0 ;;
    *"query LoopflowPrMerge("*) cat "$LF_HOME/pr.json" ;;
    *"/pulls/42"*) printf '{"merged":false,"state":"open","draft":false,"number":42,"html_url":"https://github.com/fixture/repo/pull/42","head":{"sha":"%s"}}\n' "$(git rev-parse HEAD)" ;;
    *) exit 1 ;;
esac
"#;
            let answer = if action.is_empty() {
                r#"{"status":"needs_judgment","summary":"Keep manual dequeue or re-arm?"}"#
            } else {
                r#"{"status":"resolved","summary":"Merged"}"#
            };
            let resolver = support::answering_claude_script(answer, &home.path().join("prompt"))
                .replace(
                    "message['session_id']",
                    &format!("import subprocess\n{action}\nmessage['session_id']"),
                );
            let env = EnvGuard::with_lf_home(&[("gh", gh), ("claude", &resolver)], home.path());
            let repo = TestRepo::new();
            repo.create_file(".lf/config.yaml", "agent: claude\n");
            repo.create_file(".gitignore", ".lf/prompts/\n.lf/tmp/\n");
            repo.stage_all();
            repo.commit("configure resolver");
            let base = repo.head_sha();
            let checkout = repo.create_named_worktree("fixture");
            commit_file(&checkout, "conflict.txt", "block\n");
            git(&checkout, &["push", "-u", "origin", "fixture"]);
            let head = git(&checkout, &["rev-parse", "HEAD"]);
            let task = support::register_task_without_pr(home.path(), &checkout, "fixture", &base);
            publish_child_pr(&task, &task.task, &checkout);
            let db = loopflow_execution::store::open_sqlite(&task.database).unwrap();
            loopflow_execution::store::ownership::claim_task(&db, &task.task.id).unwrap();
            commit_file(repo.path(), "conflict.txt", "re-arm\n");
            repo.push();
            git(repo.path(), &["reset", "--hard", &base]);
            let fixture = Self {
                _env: env,
                repo,
                home,
                checkout,
                task,
                head,
            };
            fixture.observe("OPEN", "DIRTY", None);
            fixture
        }
        fn request_merge(&self, mode: PrMergeMode) {
            let db = loopflow_execution::store::open_sqlite(&self.task.database).unwrap();
            let task = &self.task.task.id;
            let mut pr = db.active_task_pr(task).unwrap().unwrap();
            pr.publication.as_mut().unwrap().presentation =
                Some(loopflow_storage::work::task::PrPresentation {
                    title: "Test".into(),
                    body: "Ready".into(),
                    head_sha: self.head.clone(),
                });
            pr.publication.as_mut().unwrap().merge = Some(PrMergeRequest {
                mode,
                head_sha: self.head.clone(),
                requested_at: pr.created_at,
            });
            db.update_task_pr(&pr).unwrap();
        }
        fn observe(&self, state: &str, merge: &str, request: Option<&str>) {
            fs::write(
                self.home.path().join("pr.json"),
                support::github_merge_response(42, &self.head, state, merge, request),
            )
            .unwrap();
        }
        fn set_pr_field(&self, field: &str, value: serde_json::Value) {
            let path = self.home.path().join("pr.json");
            let mut response: serde_json::Value =
                serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            response["data"]["repository"]["pullRequest"][field] = value;
            fs::write(path, response.to_string()).unwrap();
        }
        fn run(&self, expected: &str) -> serde_json::Value {
            let output = lf(
                &self.checkout,
                &["machine", "resync", self.task.task.id.as_str(), "--json"],
            );
            let reports: serde_json::Value = serde_json::from_slice(&output.stdout)
                .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stdout)));
            assert_eq!(
                reports[0]["status"],
                expected,
                "{reports} {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(gh_log(self.home.path())
                .lines()
                .all(|line| line.contains("query LoopflowPrMerge(")));
            let conn = rusqlite::Connection::open(&self.task.database).unwrap();
            assert_eq!(
                conn.query_row("SELECT count(*) FROM ci_incidents", [], |r| r
                    .get::<_, i64>(0))
                    .unwrap(),
                0
            );
            reports[0].clone()
        }
        fn remote(&self) -> String {
            git(
                &self.checkout,
                &["ls-remote", "origin", "refs/heads/fixture"],
            )
            .split_whitespace()
            .next()
            .unwrap()
            .into()
        }
    }

    fn resolve() -> String {
        format!(
            r#"open('conflict.txt','w').write('both\n')
subprocess.run(['git','add','conflict.txt'],check=True)
subprocess.run(['{}','sync','--continue'],check=True,stdout=subprocess.DEVNULL)"#,
            env!("CARGO_BIN_EXE_lf")
        )
    }

    #[test]
    fn mechanical_conflict_publishes_verified_merge() {
        let fixture = Fixture::new(&resolve());
        fixture.request_merge(PrMergeMode::User);
        let report = fixture.run("synced");
        let db = loopflow_execution::store::open_sqlite(&fixture.task.database).unwrap();
        assert!(db.live_workspace_facts(None).unwrap()[0].landing.is_none());
        assert_eq!(report["head"], fixture.remote());
        assert_eq!(
            git(&fixture.checkout, &["rev-parse", "HEAD^1"]),
            fixture.head
        );
        assert_eq!(
            git(&fixture.checkout, &["rev-parse", "HEAD^2"]),
            git(&fixture.checkout, &["rev-parse", "origin/main"])
        );
    }

    #[test]
    fn manual_resolution_pushes_after_hand_back() {
        let fixture = Fixture::new("");
        fixture.run("needs_judgment");
        let prompt = fixture.home.path().join("prompt");
        fs::remove_file(&prompt).unwrap();
        let repo = &fixture.checkout;
        let manual = Command::new(env!("CARGO_BIN_EXE_lf"))
            .args(["sync", "--manual"])
            .current_dir(repo)
            .output()
            .unwrap();
        assert!(!manual.status.success());
        assert_eq!(
            loopflow_execution::git::intervention_state(repo).unwrap(),
            Some("merge"),
            "{}",
            String::from_utf8_lossy(&manual.stderr)
        );
        fs::write(repo.join("conflict.txt"), "keep manual dequeue blocked\n").unwrap();
        git(repo, &["add", "conflict.txt"]);
        lf(repo, &["sync", "--continue"]);
        lf(repo, &["commit"]);
        assert!(!prompt.exists());
        assert_eq!(fixture.remote(), git(repo, &["rev-parse", "HEAD"]));
        assert_eq!(git(repo, &["rev-parse", "HEAD^1"]), fixture.head);
        assert_eq!(
            git(repo, &["rev-parse", "HEAD^2"]),
            git(repo, &["rev-parse", "origin/main"])
        );
        assert_eq!(
            git(repo, &["show", "HEAD:conflict.txt"]),
            "keep manual dequeue blocked"
        );
    }

    #[test]
    fn hands_back_each_failed_head_once() {
        for action in ["", "sys.exit(9)", "pass # unfinished"] {
            let fixture = Fixture::new(action);
            let report = fixture.run("needs_judgment");
            if action.is_empty() {
                assert_eq!(report["summary"], "Keep manual dequeue or re-arm?");
            }
            assert_eq!(git(&fixture.checkout, &["status", "--porcelain"]), "");
            assert_eq!(git(&fixture.checkout, &["rev-parse", "HEAD"]), fixture.head);
            assert_eq!(fixture.remote(), fixture.head);
            assert!(
                loopflow_execution::git::intervention_state(&fixture.checkout)
                    .unwrap()
                    .is_none()
            );
            fs::remove_file(fixture.home.path().join("prompt")).unwrap();
            let calls = gh_log(fixture.home.path());
            assert_eq!(fixture.run("skipped")["reason"], "already_handed_back");
            assert_eq!(gh_log(fixture.home.path()), calls);
            assert!(!fixture.home.path().join("prompt").exists());
            let db = loopflow_execution::store::open_sqlite(&fixture.task.database).unwrap();
            let steers = db.task_steers(&fixture.task.task.id).unwrap();
            assert_eq!(steers.len(), 1);
            assert_eq!(steers[0].revision, fixture.head);
            assert!(steers[0].source.starts_with("update:-:resync-conflict:"));
            assert!(steers[0].text.contains(report["summary"].as_str().unwrap()));
            for command in ["lf sync --manual", "lf sync --continue", "lf commit"] {
                assert!(steers[0].text.contains(command));
            }
        }
    }

    #[test]
    fn hand_merge_settles_queued_completion_once() {
        for changed_head in [false, true] {
            let fixture = Fixture::new("");
            let id = &fixture.task.task.id;
            let db = &fixture.task.store.sqlite;
            support::set_fixture_github_origin(&fixture.repo);
            lf(&fixture.checkout, &["work", "complete", id.as_str()]);
            assert!(db.task_completion_pending(id).unwrap().is_some());
            fs::remove_file(fixture.home.path().join("gh.log")).unwrap();

            let head = if changed_head {
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
            } else {
                &fixture.head
            };
            fs::write(
                fixture.home.path().join("pr.json"),
                support::github_merge_response(
                    42,
                    head,
                    "MERGED",
                    "UNKNOWN",
                    changed_head.then_some("auto"),
                ),
            )
            .unwrap();
            assert_eq!(fixture.run("skipped")["reason"], "merged");
            assert_eq!(gh_log(fixture.home.path()).lines().count(), 1);
            let pr = db.task_prs(id).unwrap().pop().unwrap();
            assert_eq!(pr.phase(), PrPhase::Merged);
            assert_eq!(pr.head_sha(), Some(head));
            assert!(matches!(
                pr.github_observation.unwrap().result,
                GithubObservationResult::Fresh
            ));
            assert_eq!(db.task_state(id).unwrap(), TaskState::Done);
            assert!(db.task_completion_pending(id).unwrap().is_none());
            assert!(db.task_retirement(id).unwrap().is_some());
            assert_eq!(fixture.run("skipped")["reason"], "ineligible");
            assert_eq!(gh_log(fixture.home.path()).lines().count(), 1);
            let events = db.task_events_after(id, 0).unwrap();
            assert_eq!(
                events
                    .iter()
                    .filter(|e| matches!(e.kind, TaskEventKind::PrMerged { .. }))
                    .count(),
                1
            );
            assert_eq!(
                events
                    .iter()
                    .filter(|e| matches!(e.kind, TaskEventKind::Completed { .. }))
                    .count(),
                1
            );
        }
    }

    #[test]
    fn merged_or_closed_without_completion_leaves_task_open() {
        for (state, phase, reason) in [
            ("MERGED", PrPhase::Merged, "merged"),
            ("CLOSED", PrPhase::Abandoned, "closed"),
        ] {
            let fixture = Fixture::new("");
            fixture.observe(state, "DIRTY", None);
            assert_eq!(fixture.run("skipped")["reason"], reason);
            assert_eq!(gh_log(fixture.home.path()).lines().count(), 1);
            let id = &fixture.task.task.id;
            let db = &fixture.task.store.sqlite;
            assert_eq!(db.task_prs(id).unwrap()[0].phase(), phase);
            assert_eq!(db.task_state(id).unwrap(), TaskState::Idle);
            assert_eq!(fixture.run("skipped")["reason"], "ineligible");
            assert_eq!(gh_log(fixture.home.path()).lines().count(), 1);
        }
    }

    #[test]
    fn incomplete_merge_is_retried_without_settling_the_pr() {
        let fixture = Fixture::new("");
        fixture.observe("MERGED", "UNKNOWN", None);
        fixture.set_pr_field("mergeCommit", serde_json::Value::Null);
        assert!(fixture.run("failed")["error"]
            .as_str()
            .unwrap()
            .contains("without a merge commit"));
        fixture.observe("MERGED", "UNKNOWN", None);
        assert_eq!(fixture.run("skipped")["reason"], "merged");
    }

    #[test]
    fn concurrent_mutation_blocks_github_read() {
        let fixture = Fixture::new("");
        let _lock =
            loopflow_execution::ops::task::lock_task_pr_mutation(&fixture.checkout).unwrap();
        assert!(fixture.run("failed")["error"]
            .as_str()
            .unwrap()
            .contains("mutation"));
        assert!(gh_log(fixture.home.path()).is_empty());
    }

    #[test]
    fn skips_armed_unknown_and_local_work() {
        let fixture = Fixture::new("");
        for (merge, request) in [
            ("UNKNOWN", None),
            ("DIRTY", Some("auto")),
            ("DIRTY", Some("queued:abc")),
        ] {
            fixture.observe("OPEN", merge, request);
            fixture.run("skipped");
        }
        fixture.observe("OPEN", "DIRTY", None);
        fixture.set_pr_field("isDraft", true.into());
        fixture.run("skipped");
        fixture.observe("OPEN", "BEHIND", None);
        fixture.run("clean");
        fixture.observe("OPEN", "DIRTY", None);
        fs::write(fixture.checkout.join("notes"), "mine").unwrap();
        fixture.run("skipped");
        commit_file(&fixture.checkout, "notes", "mine");
        fixture.run("skipped");
        assert_eq!(fixture.remote(), fixture.head);
        assert!(!fixture.home.path().join("prompt").exists());
    }
    #[test]
    fn waits_for_primary_to_yield_and_other_chat_to_leave() {
        use support::conversation::{live_conversation, Provider};
        let fixture = Fixture::new("");
        let provider = Provider::start();
        let started = time::OffsetDateTime::now_utc().unix_timestamp();
        let cwd = fixture.checkout.canonicalize().unwrap();
        let session = live_conversation(
            fixture.home.path(),
            &provider.0,
            started,
            &cwd,
            "primary",
            0,
            0,
        );
        let conn = rusqlite::Connection::open(&fixture.task.database).unwrap();
        let task = &fixture.task.task.id;
        conn.execute("UPDATE agent_sessions SET task_id=?2,provider_thread='fixture',agent_pid=?3,agent_os_started_at=?4 WHERE id=?1",
            rusqlite::params![session,task.as_str(),provider.0.id(),started]).unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO task_primary_sessions(task_id,session_id) VALUES(?1,?2)",
            rusqlite::params![task.as_str(), session],
        )
        .unwrap();
        conn.execute("INSERT INTO steer_adapters(agent_process_id,capability,created_at) SELECT agent_process_id,'test',1 FROM agent_sessions WHERE id=?1",[&session]).unwrap();
        fixture.run("skipped");
        conn.execute(
            "UPDATE session_activity SET yielded=1 WHERE session_id=?1",
            [&session],
        )
        .unwrap();
        let other = Provider::start();
        let chat = live_conversation(
            fixture.home.path(),
            &other.0,
            time::OffsetDateTime::now_utc().unix_timestamp(),
            fixture.home.path(),
            "other",
            0,
            1,
        );
        let db = loopflow_execution::store::open_sqlite(&fixture.task.database).unwrap();
        assert!(db.session_task(&chat).unwrap().is_none());
        db.relocate_session(&chat, &cwd).unwrap();
        fixture.run("skipped");
        drop(other);
        fixture.run("needs_judgment");
        assert!(!db.has_steers_to_wake(&session, true).unwrap());
        assert!(db.has_undelivered_steers(&session).unwrap());
    }

    #[test]
    fn skips_paused_and_armed_locally() {
        let fixture = Fixture::new("");
        let task = &fixture.task.task.id;
        let db = loopflow_execution::store::open_sqlite(&fixture.task.database).unwrap();
        fixture.request_merge(PrMergeMode::Auto);
        let mut pr = db.active_task_pr(task).unwrap().unwrap();
        fixture.run("skipped");
        pr.publication.as_mut().unwrap().merge = None;
        db.update_task_pr(&pr).unwrap();
        db.begin_task_pause(
            task,
            &loopflow_storage::process::Starter::Person { name: None },
            vec![],
        )
        .unwrap();
        fixture.run("skipped");
        assert!(gh_log(fixture.home.path()).is_empty());
    }

    #[test]
    fn leaves_active_landing_to_its_owner() {
        use loopflow_storage::pr_landing::{NewPrLanding, PrLanding};
        let fixture = Fixture::new("");
        let db = loopflow_execution::store::open_sqlite(&fixture.task.database).unwrap();
        let ws = db.live_workspaces().unwrap().remove(0);
        let landing = PrLanding::new(
            NewPrLanding {
                repo: "fixture/repo".into(),
                pr_number: 42,
                worktree: ws.path,
                branch: ws.branch,
                task_id: ws.work_id,
                workspace_id: Some(ws.id),
                requested_head_sha: fixture.head.clone(),
            },
            time::OffsetDateTime::now_utc(),
        )
        .unwrap();
        db.start_or_join_pr_landing(&landing, None).unwrap();
        fixture.run("skipped");
        assert!(gh_log(fixture.home.path()).is_empty());
    }

    #[test]
    fn does_not_disarm_or_push_if_armed_during_resolution() {
        let fixture = Fixture::new(&format!(
            "{}\nimport os\nos.chdir(os.environ['LF_HOME'])\nos.replace('armed', 'pr.json')",
            resolve()
        ));
        fs::write(
            fixture.home.path().join("armed"),
            support::github_merge_response(42, &fixture.head, "OPEN", "DIRTY", Some("auto")),
        )
        .unwrap();
        assert!(fixture.run("failed")["error"]
            .as_str()
            .unwrap()
            .contains("merge kept local"));
        assert_eq!(fixture.remote(), fixture.head);
        assert_eq!(
            git(&fixture.checkout, &["rev-parse", "HEAD^1"]),
            fixture.head
        );
    }

    #[test]
    fn live_or_unverifiable_graph_blocks_the_checkout() {
        let fixture = Fixture::new("");
        let conn = rusqlite::Connection::open(&fixture.task.database).unwrap();
        let run = loopflow_model::id::LfProcessId::new();
        let pid = std::process::id();
        let started = loopflow_execution::process::os_process::process_started_at(pid)
            .unwrap()
            .unwrap();
        conn.execute(
            r#"INSERT INTO run_attempts(lf_process_id,graph,compiled,task_id,started_at,pid,os_started_at)
            VALUES(?1,'fixture','{"name":"fixture","steps":[]}',?2,unixepoch(),?3,?4)"#,
            rusqlite::params![run,fixture.task.task.id.as_str(),pid,started],
        ).unwrap();
        fixture.run("skipped");
        conn.execute(
            "UPDATE run_attempts SET os_started_at=NULL WHERE lf_process_id=?1",
            [&run],
        )
        .unwrap();
        fixture.run("skipped");
        assert!(gh_log(fixture.home.path()).is_empty());
    }
}
