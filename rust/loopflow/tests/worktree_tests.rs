use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

use loopflow_execution::git::worktrees::{
    list_worktrees, main_repo_root, plan_placement, prune_worktrees, push_branch_with_upstream,
    schedule_upstream_sync, sibling_worktree_name_with_main, PlacementStrategy, Worktree,
    WorktreeKeepReason, WorktreeOwnership, WorktreePruneReason, WorktreePruneReport,
    WorktreePruneTarget, WorktreeSegment,
};
use loopflow_execution::git::{
    is_clean, origin_branch, worktree_add, worktree_remove, WorktreeBranch,
};
use loopflow_test_support::TestRepo;

fn new_worktree(repo: &Path, name: &str, base: Option<&str>) -> Worktree {
    let plan = plan_placement(repo, WorktreeSegment::parse(name).unwrap()).unwrap();
    worktree_add(
        repo,
        &plan.worktree_path,
        &plan.branch,
        WorktreeBranch::New {
            start_point: base.unwrap_or(&plan.base_ref),
        },
    )
    .unwrap();
    Worktree {
        path: plan.worktree_path,
        branch: plan.branch,
    }
}

#[test]
fn placement_keeps_the_current_repo_prefix_after_renames() {
    let source = TestRepo::new();
    let directory = tempfile::tempdir().unwrap();
    let directory = directory.path().canonicalize().unwrap();
    let mut repo = directory.join("etude");
    git_stdout(
        source.path(),
        &[
            "clone",
            source.path().to_str().unwrap(),
            repo.to_str().unwrap(),
        ],
    );
    git_stdout(&repo, &["config", "user.name", "Tester"]);
    git_stdout(&repo, &["config", "user.email", "tester@example.com"]);
    for name in ["first", "second"] {
        worktree_add(
            &repo,
            &directory.join(format!("etude.{name}")),
            &format!("teammate/{name}"),
            WorktreeBranch::New {
                start_point: "HEAD",
            },
        )
        .unwrap();
    }
    let existing = directory.join("etude.first");
    fs::write(existing.join("unfinished.txt"), "keep this work").unwrap();

    for name in ["fantasia", "manabot"] {
        let renamed = directory.join(name);
        fs::rename(&repo, &renamed).unwrap();
        repo = renamed;
        git_stdout(&repo, &["worktree", "repair"]);
        let segment = format!("next-{name}");
        let expected = directory.join(format!("{name}.{segment}"));
        for caller in [&repo, &existing] {
            let plan = plan_placement(caller, WorktreeSegment::parse(&segment).unwrap()).unwrap();
            assert_eq!(plan.worktree_path, expected);
        }
        // Include bare siblings left by the bug as well as old and new prefixes.
        let bare = directory.join(format!("research-{name}"));
        let plan = plan_placement(
            &repo,
            WorktreeSegment::parse(&format!("research-{name}")).unwrap(),
        )
        .unwrap();
        worktree_add(
            &repo,
            &bare,
            &plan.branch,
            WorktreeBranch::New {
                start_point: "HEAD",
            },
        )
        .unwrap();
        let reused = plan_placement(
            &repo,
            WorktreeSegment::parse(&format!("research-{name}")).unwrap(),
        )
        .unwrap();
        assert_eq!(reused.strategy, PlacementStrategy::UseExistingWorktree);
        assert_eq!(reused.worktree_path, bare);
    }
    assert_eq!(
        fs::read_to_string(existing.join("unfinished.txt")).unwrap(),
        "keep this work"
    );
}

#[test]
fn cli_creates_managed_worktrees_despite_an_existing_layout() {
    for (prefix, nested) in [("", true), ("project-", false)] {
        let repo = TestRepo::new();
        let directory = tempfile::tempdir().unwrap();
        let directory = if nested {
            repo.path().canonicalize().unwrap().join(".worktrees")
        } else {
            directory.path().canonicalize().unwrap()
        };
        for name in ["first", "second"] {
            worktree_add(
                repo.path(),
                &directory.join(format!("{prefix}{name}")),
                &format!("teammate/{name}"),
                WorktreeBranch::New {
                    start_point: "HEAD",
                },
            )
            .unwrap();
        }

        // Detached and missing checkouts elsewhere are not layout examples.
        let other = tempfile::tempdir().unwrap();
        git_stdout(
            repo.path(),
            &[
                "worktree",
                "add",
                "--detach",
                other.path().join("detached").to_str().unwrap(),
            ],
        );
        let missing = other.path().join("missing");
        worktree_add(
            repo.path(),
            &missing,
            "missing",
            WorktreeBranch::New {
                start_point: "HEAD",
            },
        )
        .unwrap();
        fs::remove_dir_all(&missing).unwrap();

        let home = tempfile::tempdir().unwrap();
        let output = lf_command(home.path())
            .current_dir(repo.path())
            .args(["wt", "create", "next", "--json"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let created = PathBuf::from(result["path"].as_str().unwrap());
        assert!(created.starts_with(home.path().canonicalize().unwrap().join("workspaces")));
        assert!(created.ends_with("next"));
        assert!(created.join(".git").is_file());
        let reused = plan_placement(&created, WorktreeSegment::parse("next").unwrap()).unwrap();
        assert_eq!(reused.strategy, PlacementStrategy::UseExistingWorktree);
        assert_eq!(reused.worktree_path, created);
        let output = lf_command(home.path())
            .current_dir(repo.path())
            .args(["wt", "switch", "next"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains(created.to_str().unwrap()));
        assert!(list_worktrees(repo.path())
            .unwrap()
            .iter()
            .any(|wt| wt.path == created));
    }
}

#[test]
fn placement_uses_host_directory_independently_of_branch_names() {
    // Official host path conventions; these prove filesystem compatibility,
    // not registration or setup in the host application.
    for examples in [
        [("warsaw", "alice/fix-login"), ("tokyo", "bob/add-search")],
        [
            ("feature-login", "feature/login"),
            ("fix-search", "fix/search"),
        ],
        [("login", "worktree-login"), ("search", "worktree-search")],
    ] {
        let repo = TestRepo::new();
        let directory = tempfile::tempdir().unwrap();
        let directory = directory.path().canonicalize().unwrap();
        for (folder, branch) in examples {
            worktree_add(
                repo.path(),
                &directory.join(folder),
                branch,
                WorktreeBranch::New {
                    start_point: "HEAD",
                },
            )
            .unwrap();
        }
        let plan = plan_placement(repo.path(), WorktreeSegment::parse("next").unwrap()).unwrap();
        assert_eq!(plan.worktree_path, directory.join("next"));
    }
}

#[test]
fn failed_checkout_hook_reports_failure_and_preserves_the_checkout() {
    use std::os::unix::fs::PermissionsExt;
    let repo = TestRepo::new();
    let hook = repo.path().join(".git/hooks/post-checkout");
    fs::write(
        &hook,
        "#!/bin/sh\necho 'dependency setup failed' >&2\nexit 1\n",
    )
    .unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let checkout = directory.path().join("kept");
    let error = worktree_add(
        repo.path(),
        &checkout,
        "kept",
        WorktreeBranch::New {
            start_point: "HEAD",
        },
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("dependency setup failed"), "{error}");
    assert!(error.contains("Checkout retained"), "{error}");
    assert!(checkout.join(".git").is_file());
    assert_eq!(git_stdout(&checkout, &["branch", "--show-current"]), "kept");
}

#[test]
fn placement_defaults_for_isolated_or_conflicting_examples_and_reuses_existing_work() {
    let repo = TestRepo::new();
    let segment = || WorktreeSegment::parse("next").unwrap();
    let default = plan_placement(repo.path(), segment())
        .unwrap()
        .worktree_path;
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    for (directory, name) in [(first.path(), "one"), (second.path(), "two")] {
        worktree_add(
            repo.path(),
            &directory.join(name),
            &format!("teammate/{name}"),
            WorktreeBranch::New {
                start_point: "HEAD",
            },
        )
        .unwrap();
        assert_eq!(
            plan_placement(repo.path(), segment())
                .unwrap()
                .worktree_path,
            default
        );
    }
    let plan = plan_placement(repo.path(), segment()).unwrap();
    let existing = first
        .path()
        .canonicalize()
        .unwrap()
        .join("arbitrary-location");
    worktree_add(
        repo.path(),
        &existing,
        &plan.branch,
        WorktreeBranch::New {
            start_point: "HEAD",
        },
    )
    .unwrap();
    fs::write(existing.join("unfinished.txt"), "keep this work").unwrap();
    let reused = plan_placement(repo.path(), segment()).unwrap();
    assert_eq!(reused.strategy, PlacementStrategy::UseExistingWorktree);
    assert_eq!(reused.worktree_path, existing);
    assert_eq!(
        fs::read_to_string(existing.join("unfinished.txt")).unwrap(),
        "keep this work"
    );
}

fn lf_command(home: &std::path::Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_lf"));
    command
        .env_clear()
        .env("HOME", home)
        .env("LF_HOME", home)
        .env("LF_BIN", env!("CARGO_BIN_EXE_lf"))
        .env("PATH", std::env::var_os("PATH").unwrap());
    command
}

fn lf_stdout(home: &Path, checkout: &Path, args: &[&str]) -> String {
    let output = lf_command(home)
        .current_dir(checkout)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "lf {args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn lf_error(home: &Path, checkout: &Path, args: &[&str]) -> String {
    let output = lf_command(home)
        .current_dir(checkout)
        .args(args)
        .output()
        .unwrap();
    assert!(!output.status.success(), "lf {args:?}: {output:?}");
    String::from_utf8(output.stderr).unwrap()
}

#[test]
fn workspace_guardrails_refuse_detached_and_bare_callers_without_placing() {
    let repo = TestRepo::new();
    let home = tempfile::tempdir().unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let working = scratch.path().join("working");
    // The bare repo has a working checkout. It still must not pick that
    // checkout on behalf of a caller standing in Git's metadata directory.
    worktree_add(repo.bare_path(), &working, "main", WorktreeBranch::Existing).unwrap();
    git_stdout(repo.path(), &["switch", "--detach"]);
    for (path, hint) in [
        (repo.path(), "git switch -c <branch>"),
        (repo.bare_path(), "clone a working checkout"),
    ] {
        let before = git_stdout(path, &["worktree", "list", "--porcelain"]);
        for args in [
            ["wt", "create", "spike"].as_slice(),
            &["wt", "create", "spike", "--stack"],
            &["wt", "publish", "--title", "Spiked"],
            &["wt", "land", "--no-wait"],
        ] {
            let error = lf_error(home.path(), path, args);
            assert!(error.contains(hint), "{error}");
        }
        assert_eq!(
            git_stdout(path, &["worktree", "list", "--porcelain"]),
            before
        );
    }
    assert!(!home.path().join("workspaces").exists());
    assert!(!home.path().join("loopflow.db").exists());
}

#[test]
fn workspace_guardrails_refuse_second_clone_without_registering_or_moving_it() {
    let repo = TestRepo::new();
    let home = tempfile::tempdir().unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let duplicate = scratch.path().join("another-name");
    let remote = reqwest::Url::from_file_path(repo.bare_path()).unwrap();
    git_stdout(
        repo.path(),
        &["clone", remote.as_str(), duplicate.to_str().unwrap()],
    );
    let first = lf_stdout(home.path(), repo.path(), &["wt", "create", "first"]);
    assert!(first.contains("Created worktree:"));
    let selected = repo.path().canonicalize().unwrap();
    let before = repo_state(&duplicate);
    for args in [
        ["wt", "create", "spike"].as_slice(),
        &["wt", "create", "spike", "--plan"],
        &["wt", "publish", "--title", "Spiked"],
    ] {
        let error = lf_error(home.path(), &duplicate, args);
        for hint in [
            "second clone",
            selected.to_str().unwrap(),
            "lf repo path",
            "lf wt create <name>",
        ] {
            assert!(error.contains(hint), "{error}");
        }
    }
    assert_eq!(repo_state(&duplicate), before);
    assert!(!duplicate.join(".git/loopflow").exists());
    let db = rusqlite::Connection::open(home.path().join("loopflow.db")).unwrap();
    let selected_count: i64 = db
        .query_row("SELECT count(*) FROM repo_paths", [], |row| row.get(0))
        .unwrap();
    assert_eq!(selected_count, 1);
    git_stdout(
        &duplicate,
        &["remote", "set-url", "origin", selected.to_str().unwrap()],
    );
    assert!(lf_error(home.path(), &duplicate, &["wt", "create", "spike"]).contains("second clone"));
    assert!(
        lf_stdout(home.path(), &selected, &["wt", "create", "spike"]).contains("Created worktree:")
    );
}

fn git_stdout(repo: &std::path::Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(repo)
        .output()
        .expect("git command should run");
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn commit_worktree_at_age(path: &std::path::Path, age: Duration) {
    fs::write(path.join("work.txt"), "work").expect("write work");
    git_stdout(path, &["add", "work.txt"]);
    let seconds = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .expect("clock after epoch")
        .as_secs()
        .saturating_sub(age.as_secs());
    let date = format!("@{seconds} +0000");
    let output = Command::new("git")
        .args(["commit", "-m", "dated work"])
        .env("GIT_AUTHOR_DATE", &date)
        .env("GIT_COMMITTER_DATE", &date)
        .current_dir(path)
        .output()
        .expect("commit dated work");
    assert!(
        output.status.success(),
        "dated commit failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn worktree_add_creates_directory() {
    let repo = TestRepo::new();
    let result = new_worktree(repo.path(), "feature", None);
    assert!(result.path.exists());
    assert!(
        result.branch.contains("feature"),
        "branch name should include short name: {}",
        result.branch
    );
}

#[test]
fn worktree_add_is_on_correct_branch() {
    let repo = TestRepo::new();
    let result = new_worktree(repo.path(), "feature", None);

    let output = Command::new("git")
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .current_dir(&result.path)
        .output()
        .expect("git rev-parse");
    let branch = String::from_utf8_lossy(&output.stdout).trim().to_string();
    assert_eq!(branch, result.branch);
}

#[test]
fn new_branches_never_track_their_main_or_stack_base() {
    let repo = TestRepo::new();
    git_stdout(repo.path(), &["branch", "parent"]);
    git_stdout(repo.path(), &["push", "origin", "parent"]);
    // Even an explicit user preference for inherited tracking cannot turn a
    // Task's base into its upstream.
    git_stdout(repo.path(), &["config", "branch.autoSetupMerge", "always"]);
    let trees = tempfile::tempdir().unwrap();
    for base in ["main", "parent"] {
        let branch = format!("child-of-{base}");
        let path = trees.path().join(&branch);
        worktree_add(
            repo.path(),
            &path,
            &branch,
            WorktreeBranch::New {
                start_point: &format!("origin/{base}"),
            },
        )
        .unwrap();
        assert_eq!(origin_branch(&path).unwrap(), None);
        push_branch_with_upstream(&path, &branch).unwrap();
        assert_eq!(
            origin_branch(&path).unwrap().as_deref(),
            Some(branch.as_str())
        );
        assert_eq!(
            git_stdout(&path, &["rev-parse", "HEAD"]),
            git_stdout(repo.path(), &["rev-parse", &format!("origin/{base}")])
        );
    }
}

#[test]
fn upstream_sync_replaces_base_tracking_with_the_own_remote_branch() {
    let repo = TestRepo::new();
    repo.create_branch("child");
    git_stdout(repo.path(), &["branch", "--set-upstream-to", "origin/main"]);
    schedule_upstream_sync(repo.path().to_path_buf(), "child".to_string());
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while origin_branch(repo.path()).unwrap().as_deref() != Some("child") {
        assert!(
            std::time::Instant::now() < deadline,
            "own upstream was not published"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        git_stdout(repo.path(), &["rev-parse", "origin/child"]),
        repo.head_sha()
    );
}

#[test]
fn worktree_remove_deletes_directory() {
    let repo = TestRepo::new();
    let result = new_worktree(repo.path(), "feature", None);
    worktree_remove(repo.path(), &result.path, false).expect("remove");
    assert!(!result.path.exists());
}

#[test]
fn worktree_list_includes_created() {
    let repo = TestRepo::new();
    let result = new_worktree(repo.path(), "feature", None);
    let worktrees = list_worktrees(repo.path()).expect("list");
    assert!(worktrees
        .iter()
        .any(|wt| wt.branch.as_deref() == Some(result.branch.as_str())));
}

#[test]
fn worktree_state_detects_dirty() {
    let repo = TestRepo::new();
    let result = new_worktree(repo.path(), "feature", None);
    std::fs::write(result.path.join("dirty.txt"), "dirty").expect("write");
    assert!(!is_clean(&result.path).expect("is_clean"));
}

const EIGHT_DAYS: Duration = Duration::from_secs(8 * 24 * 60 * 60);

fn prune(repo: &TestRepo, ownership: &WorktreeOwnership, all: bool) -> WorktreePruneReport {
    prune_worktrees(repo.path(), repo.path(), ownership, all, false).expect("prune")
}

fn same_path(left: &std::path::Path, right: &std::path::Path) -> bool {
    left.canonicalize().expect("canonical") == right.canonicalize().expect("canonical")
}

fn kept(report: &WorktreePruneReport, path: &std::path::Path) -> WorktreeKeepReason {
    report
        .retained
        .iter()
        .find(|retained| same_path(&retained.path, path))
        .map(|retained| retained.reason.clone())
        .expect("checkout retained")
}

fn removed(report: &WorktreePruneReport, path: &std::path::Path) -> WorktreePruneTarget {
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert!(!path.exists());
    report
        .removed
        .iter()
        .find(|target| report_parent(&target.path) == report_parent(path))
        .cloned()
        .expect("checkout removed")
}

// A removed checkout cannot be canonicalized; compare through its parent.
fn report_parent(path: &std::path::Path) -> PathBuf {
    path.parent()
        .expect("parent")
        .canonicalize()
        .expect("canonical parent")
        .join(path.file_name().expect("name"))
}

#[test]
fn prune_removes_old_checkout_whose_only_changes_are_notes() {
    let repo = TestRepo::new();
    let path = repo.create_named_worktree("prune-notes");
    commit_worktree_at_age(&path, EIGHT_DAYS);
    git_stdout(&path, &["push", "-u", "origin", "prune-notes"]);
    loopflow_execution::git::scratch::ensure(&path).unwrap();
    for dir in [".lf/scratch", ".lf"] {
        let note = path.join(dir).join("notes.md");
        fs::write(&note, "unsaved").expect("write notes");
        fs::File::open(note)
            .expect("open note")
            .set_modified(SystemTime::now() - EIGHT_DAYS)
            .expect("age note");
    }

    let report = prune(&repo, &WorktreeOwnership::default(), false);

    let target = removed(&report, &path);
    assert_eq!(target.reason, WorktreePruneReason::Stale { days: 8 });
    assert_eq!(target.saved_ref, None);
}

#[test]
fn prune_keeps_an_old_checkout_with_a_recent_note() {
    let repo = TestRepo::new();
    let path = repo.create_named_worktree("prune-recent-note");
    commit_worktree_at_age(&path, EIGHT_DAYS);
    loopflow_execution::git::scratch::ensure(&path).unwrap();
    fs::write(path.join(".lf/scratch/plan.md"), "new plan").unwrap();
    assert!(is_clean(&path).unwrap());

    let report = prune(&repo, &WorktreeOwnership::default(), false);

    assert_eq!(kept(&report, &path), WorktreeKeepReason::Recent { days: 0 });
    assert_eq!(
        fs::read_to_string(path.join(".lf/scratch/plan.md")).unwrap(),
        "new plan"
    );
}

#[test]
fn prune_keeps_source_changes_and_says_how_many() {
    let repo = TestRepo::new();
    let path = repo.create_named_worktree("prune-dirty-old");
    commit_worktree_at_age(&path, EIGHT_DAYS);
    fs::write(path.join("work.txt"), "unsaved").expect("edit source");
    fs::write(path.join("new.rs"), "unsaved").expect("write source");

    let report = prune(&repo, &WorktreeOwnership::default(), false);

    assert_eq!(kept(&report, &path), WorktreeKeepReason::Dirty { files: 2 });
    assert_eq!(fs::read_to_string(path.join("new.rs")).unwrap(), "unsaved");
}

#[test]
fn prune_retains_recent_branch_without_a_task_or_pr() {
    let repo = TestRepo::new();
    let path = repo.create_named_worktree("prune-recent");
    commit_worktree_at_age(&path, Duration::ZERO);

    let report = prune(&repo, &WorktreeOwnership::default(), false);

    assert_eq!(kept(&report, &path), WorktreeKeepReason::Recent { days: 0 });
}

#[test]
fn prune_saves_unpushed_commits_of_a_stale_checkout() {
    let repo = TestRepo::new();
    let path = repo.create_named_worktree("prune-unpushed");
    commit_worktree_at_age(&path, EIGHT_DAYS);
    let head = git_stdout(&path, &["rev-parse", "HEAD"]);

    let report = prune(&repo, &WorktreeOwnership::default(), false);

    let saved = removed(&report, &path).saved_ref.expect("saved ref");
    assert_eq!(git_stdout(repo.path(), &["rev-parse", &saved]), head);
}

#[test]
fn prune_follows_task_state() {
    let repo = TestRepo::new();
    let unfinished = repo.create_named_worktree("prune-unfinished");
    let finished = repo.create_named_worktree("prune-finished");
    let in_use = repo.create_named_worktree("prune-in-use");
    for path in [&unfinished, &finished, &in_use] {
        commit_worktree_at_age(path, Duration::ZERO);
    }
    let ownership = WorktreeOwnership {
        unfinished_checkouts: HashMap::from([(unfinished.clone(), Some("LOO-1".to_string()))]),
        finished_checkouts: HashMap::from([(finished.clone(), "LOO-2".to_string())]),
        process_paths: HashSet::from([in_use.clone()]),
        ..WorktreeOwnership::default()
    };

    let report = prune(&repo, &ownership, true);

    assert_eq!(
        kept(&report, &unfinished),
        WorktreeKeepReason::UnfinishedTask {
            task: Some("LOO-1".to_string())
        }
    );
    assert_eq!(kept(&report, &in_use), WorktreeKeepReason::InUse);
    assert_eq!(
        removed(&report, &finished).reason,
        WorktreePruneReason::FinishedTask {
            task: Some("LOO-2".to_string())
        }
    );
}

#[test]
fn prune_all_saves_source_changes_before_removing() {
    let repo = TestRepo::new();
    let path = repo.create_named_worktree("prune-all");
    commit_worktree_at_age(&path, Duration::ZERO);
    fs::create_dir_all(path.join("scratch")).unwrap();
    fs::write(path.join("scratch/catalog.md"), "half done").expect("write source");

    let dry = prune_worktrees(
        repo.path(),
        repo.path(),
        &WorktreeOwnership::default(),
        true,
        true,
    )
    .expect("dry run");
    assert_eq!(dry.candidates[0].reason, WorktreePruneReason::Unowned);
    assert!(path.exists());

    let report = prune(&repo, &WorktreeOwnership::default(), true);

    let saved = removed(&report, &path).saved_ref.expect("saved ref");
    assert_eq!(
        git_stdout(
            repo.path(),
            &["show", &format!("{saved}:scratch/catalog.md")]
        ),
        "half done"
    );
}

#[test]
fn worktree_add_preserves_caller_and_uses_selected_source() {
    let repo = TestRepo::new();
    let clone_dir = tempfile::TempDir::new().expect("temp clone dir");
    git_stdout(
        repo.path(),
        &[
            "clone",
            repo.bare_path().to_str().expect("remote path"),
            clone_dir.path().to_str().expect("clone path"),
        ],
    );
    git_stdout(clone_dir.path(), &["config", "user.email", "test@test.com"]);
    git_stdout(clone_dir.path(), &["config", "user.name", "test"]);
    fs::write(clone_dir.path().join("remote.txt"), "remote update").unwrap();
    git_stdout(clone_dir.path(), &["add", "."]);
    git_stdout(clone_dir.path(), &["commit", "-m", "remote update"]);
    git_stdout(clone_dir.path(), &["push", "origin", "main"]);
    git_stdout(repo.path(), &["fetch", "origin"]);
    let source = git_stdout(repo.path(), &["rev-parse", "origin/main"]);

    fs::write(repo.path().join("local.txt"), "unpublished work").unwrap();
    git_stdout(repo.path(), &["add", "local.txt"]);
    git_stdout(repo.path(), &["commit", "-m", "local work"]);
    let caller_head = git_stdout(repo.path(), &["rev-parse", "HEAD"]);
    let caller_branch = git_stdout(repo.path(), &["branch", "--show-current"]);
    fs::write(repo.path().join("local.txt"), "staged work").unwrap();
    git_stdout(repo.path(), &["add", "local.txt"]);
    fs::write(repo.path().join("local.txt"), "unstaged work").unwrap();
    fs::write(repo.path().join("untracked.txt"), "untracked work").unwrap();
    let index = fs::read(repo.path().join(".git/index")).unwrap();

    let selected = new_worktree(repo.path(), "selected", Some(&source));
    let local = new_worktree(repo.path(), "local", None);
    assert_eq!(git_stdout(&selected.path, &["rev-parse", "HEAD"]), source);
    assert_eq!(git_stdout(&local.path, &["rev-parse", "HEAD"]), caller_head);
    assert_eq!(git_stdout(repo.path(), &["rev-parse", "HEAD"]), caller_head);
    assert_eq!(
        git_stdout(repo.path(), &["branch", "--show-current"]),
        caller_branch
    );
    assert_eq!(fs::read(repo.path().join(".git/index")).unwrap(), index);
    assert_eq!(
        fs::read_to_string(repo.path().join("local.txt")).unwrap(),
        "unstaged work"
    );
    assert_eq!(
        fs::read_to_string(repo.path().join("untracked.txt")).unwrap(),
        "untracked work"
    );
}

#[test]
fn wt_switch_finds_worktree_by_sibling_name() {
    let repo = TestRepo::new();
    let result = new_worktree(repo.path(), "docs", None);

    let worktrees = list_worktrees(repo.path()).expect("list");
    let name = sibling_worktree_name_with_main(&result.path, repo.path()).expect("sibling name");

    let matches: Vec<_> = worktrees
        .iter()
        .filter(|wt| {
            sibling_worktree_name_with_main(&wt.path, repo.path()).as_deref() == Some(name.as_str())
        })
        .collect();
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].path, result.path);
}

#[test]
fn wt_switch_prefers_exact_branch_match_over_sibling_name() {
    let repo = TestRepo::new();
    let exact_branch = "jack/feature";
    let other_branch = "jack/other";
    let exact_path = repo.path().parent().expect("repo parent").join(format!(
        "{}.feature-exact",
        repo.path().file_name().expect("repo dir").to_string_lossy()
    ));
    let sibling_path = repo.path().parent().expect("repo parent").join(format!(
        "{}.feature",
        repo.path().file_name().expect("repo dir").to_string_lossy()
    ));

    add_worktree(repo.path(), &exact_path, exact_branch);
    add_worktree(repo.path(), &sibling_path, other_branch);

    let directive_path = repo.path().join("directive.txt");
    let home = tempfile::tempdir().unwrap();
    let status = lf_command(home.path())
        .args(["wt", "switch", exact_branch])
        .current_dir(repo.path())
        .env("LOOPFLOW_DIRECTIVE_FILE", &directive_path)
        .status()
        .expect("run lf wt switch");
    assert!(status.success(), "lf wt switch should succeed");

    let directive = fs::read_to_string(&directive_path).expect("read directive");
    let target = PathBuf::from(
        directive
            .trim()
            .strip_prefix("cd ")
            .expect("directive should start with cd "),
    );
    assert_eq!(
        fs::canonicalize(target).expect("canonicalize directive target"),
        fs::canonicalize(exact_path).expect("canonicalize exact path")
    );
}

#[test]
fn wt_switch_finds_exact_branch_match() {
    let repo = TestRepo::new();

    let feature_path = repo.path().parent().expect("repo parent").join(format!(
        "{}.feature",
        repo.path().file_name().expect("repo dir").to_string_lossy()
    ));
    add_worktree(repo.path(), &feature_path, "jack/feature");

    let directive_path = repo.path().join("directive.txt");
    let home = tempfile::tempdir().unwrap();
    let status = lf_command(home.path())
        .args(["wt", "switch", "jack/feature"])
        .current_dir(repo.path())
        .env("LOOPFLOW_DIRECTIVE_FILE", &directive_path)
        .status()
        .expect("run lf wt switch");
    assert!(status.success(), "lf wt switch should succeed");

    let directive = fs::read_to_string(&directive_path).expect("read directive");
    let target = PathBuf::from(
        directive
            .trim()
            .strip_prefix("cd ")
            .expect("directive should start with cd "),
    );
    assert_eq!(
        fs::canonicalize(target).expect("canonicalize directive target"),
        fs::canonicalize(feature_path).expect("canonicalize feature path")
    );
}

#[test]
fn wt_switch_does_not_map_branch_name_to_unrelated_worktree_path() {
    let repo = TestRepo::new();

    let feature_path = repo.path().parent().expect("repo parent").join(format!(
        "{}.feature",
        repo.path().file_name().expect("repo dir").to_string_lossy()
    ));
    add_worktree(repo.path(), &feature_path, "feature-live");

    let status = Command::new("git")
        .args(["branch", "jack/feature"])
        .current_dir(repo.path())
        .status()
        .expect("git branch");
    assert!(status.success(), "git branch should succeed");

    let home = tempfile::tempdir().unwrap();
    let output = lf_command(home.path())
        .args(["wt", "switch", "jack/feature"])
        .current_dir(repo.path())
        .output()
        .expect("run lf wt switch");
    assert!(
        !output.status.success(),
        "lf wt switch should fail for unrelated branch/worktree reuse"
    );

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("no worktree found for 'jack/feature'"),
        "unexpected stderr: {stderr}"
    );
}

fn add_worktree(repo: &std::path::Path, path: &std::path::Path, branch: &str) {
    let status = Command::new("git")
        .args(["worktree", "add", "-b", branch])
        .arg(path)
        .arg("main")
        .current_dir(repo)
        .status()
        .expect("git worktree add");
    assert!(
        status.success(),
        "git worktree add should succeed for {}",
        branch
    );
}

#[test]
fn nested_worktree_not_recognized_as_wave() {
    // Worktrees under the main repo (e.g., .claude/worktrees/repo.feature)
    // should NOT be recognized — only siblings count.
    let dir = tempfile::TempDir::new().unwrap();
    let main_repo = dir.path().join("repo");
    let nested = main_repo
        .join(".claude")
        .join("worktrees")
        .join("repo.feature");
    std::fs::create_dir_all(&nested).unwrap();

    let result = sibling_worktree_name_with_main(&nested, &main_repo);
    assert_eq!(
        result, None,
        "nested worktree should not produce a sibling name"
    );
}

#[test]
fn branch_at_main_not_detected_as_squash_merged() {
    let repo = TestRepo::new();
    // Create a worktree whose branch points to the same commit as main.
    let result = new_worktree(repo.path(), "fresh", None);
    // Make the worktree dirty (simulates lf ingest writing to scratch/).
    std::fs::write(result.path.join("scratch.txt"), "notes").expect("write");

    let states = list_worktrees(repo.path()).expect("list");
    let wt = states
        .iter()
        .find(|wt| wt.branch.as_deref() == Some(&result.branch))
        .expect("should find worktree");

    assert!(
        !wt.squash_merged,
        "branch at same commit as main should not be squash-merged"
    );
    assert!(
        wt.fresh,
        "worktree with no commits beyond main should be fresh"
    );
}

#[test]
fn fresh_worktree_is_identified() {
    let repo = TestRepo::new();
    let result = new_worktree(repo.path(), "newwave", None);

    let states = list_worktrees(repo.path()).expect("list");
    let wt = states
        .iter()
        .find(|wt| wt.branch.as_deref() == Some(&result.branch))
        .expect("should find worktree");

    assert!(wt.fresh, "worktree with no commits should be fresh");
    assert!(!wt.dirty, "clean worktree should not be dirty");
}

#[test]
fn fresh_dirty_worktree_is_identified() {
    let repo = TestRepo::new();
    let result = new_worktree(repo.path(), "wip", None);
    std::fs::write(result.path.join("work.txt"), "in progress").expect("write");

    let states = list_worktrees(repo.path()).expect("list");
    let wt = states
        .iter()
        .find(|wt| wt.branch.as_deref() == Some(&result.branch))
        .expect("should find worktree");

    assert!(wt.fresh, "no commits beyond main means fresh");
    assert!(wt.dirty, "uncommitted changes means dirty");
}

#[test]
fn worktree_with_commits_is_active_not_fresh() {
    let repo = TestRepo::new();
    let result = new_worktree(repo.path(), "active", None);
    std::fs::write(result.path.join("feature.txt"), "work").expect("write");
    git_stdout(&result.path, &["add", "."]);
    git_stdout(&result.path, &["commit", "-m", "feature work"]);

    let states = list_worktrees(repo.path()).expect("list");
    let wt = states
        .iter()
        .find(|wt| wt.branch.as_deref() == Some(&result.branch))
        .expect("should find worktree");

    assert!(!wt.fresh, "worktree with commits beyond main is not fresh");
    assert!(!wt.merged, "active worktree is not merged");
}

#[test]
fn branch_from_squash_merged_parent_stays_fresh() {
    let repo = TestRepo::new();

    let landed = new_worktree(repo.path(), "rules-old", None);
    std::fs::write(landed.path.join("rules.txt"), "rule").expect("write");
    git_stdout(&landed.path, &["add", "."]);
    git_stdout(&landed.path, &["commit", "-m", "add rule"]);

    // Simulate a squash merge into main.
    git_stdout(repo.path(), &["merge", "--squash", landed.branch.as_str()]);
    git_stdout(repo.path(), &["commit", "-m", "land rules"]);
    git_stdout(repo.path(), &["push", "origin", "main"]);

    // Create the next branch from the landed branch tip (land rotation behavior).
    let fresh = new_worktree(repo.path(), "rules-new", Some(landed.branch.as_str()));

    let states = list_worktrees(repo.path()).expect("list");
    let wt = states
        .iter()
        .find(|wt| wt.branch.as_deref() == Some(&fresh.branch))
        .expect("should find fresh worktree");

    assert!(
        wt.squash_merged,
        "branch should be tree-equal to main after squash merge"
    );
    assert!(wt.fresh, "rotated branch should still be treated as fresh");
}

// --- Inspection surface is side-effect free (W2-169, R5) ---------------------
//
// `lf wt list` used to call `sync_main`, which fetches origin and hard-resets
// (auto-stashing) whichever worktree has main checked out. An inspection command
// must never rewrite the canonical checkout the Wave/Project control-plane turns
// depend on being clean. These pin the boundary: reads leave main untouched, and
// the fast-forward moves only under the explicit `--sync` opt-in.

/// Read-only snapshot of the mutable git state `wt list` must never touch:
/// HEAD, working tree/index, the stash, and every ref.
fn repo_state(path: &std::path::Path) -> Vec<String> {
    vec![
        git_stdout(path, &["rev-parse", "HEAD"]),
        git_stdout(path, &["status", "--porcelain"]),
        git_stdout(path, &["stash", "list"]),
        git_stdout(path, &["show-ref"]),
    ]
}

fn run_wt_list(repo: &TestRepo, extra: &[&str]) -> std::process::Output {
    let mut args = vec!["wt", "list"];
    args.extend_from_slice(extra);
    let home = tempfile::tempdir().unwrap();
    lf_command(home.path())
        .args(&args)
        .current_dir(repo.path())
        .env("LOOPFLOW_DIRECTIVE_FILE", repo.path().join("directive.txt"))
        .output()
        .expect("run lf wt list")
}

/// Put origin/main one commit ahead of local main, so a stray `sync_main` would
/// visibly fast-forward HEAD. Returns the upstream sha now only on origin.
fn advance_origin_ahead_of_local(repo: &TestRepo) -> String {
    repo.create_file("upstream.txt", "upstream change");
    repo.stage_all();
    repo.commit("upstream commit");
    let upstream = repo.head_sha();
    repo.push();
    git_stdout(repo.path(), &["reset", "--hard", "HEAD~1"]);
    upstream
}

#[test]
fn wt_list_leaves_canonical_main_byte_for_byte_unchanged() {
    let repo = TestRepo::new();
    // Something to enumerate.
    let _sibling = repo.create_named_worktree("feature");

    // The two states sync_main would rewrite: origin/main ahead of local (reset
    // --hard would fast-forward) plus a named uncommitted edit (auto-stash).
    let upstream = advance_origin_ahead_of_local(&repo);
    repo.create_file("local-edit.txt", "uncommitted work");

    let before = repo_state(repo.path());
    let out = run_wt_list(&repo, &[]);
    assert!(
        out.status.success(),
        "lf wt list should succeed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let after = repo_state(repo.path());

    assert_eq!(
        before, after,
        "lf wt list must not fetch, reset, or stash canonical main"
    );
    assert_ne!(
        repo.head_sha(),
        upstream,
        "lf wt list must not advance main to origin/main"
    );
}

#[test]
fn wt_list_sync_flag_owns_the_fast_forward() {
    let repo = TestRepo::new();
    let _sibling = repo.create_named_worktree("feature");
    let upstream = advance_origin_ahead_of_local(&repo);
    assert_ne!(
        repo.head_sha(),
        upstream,
        "precondition: local main is behind origin"
    );

    let out = run_wt_list(&repo, &["--sync"]);
    assert!(
        out.status.success(),
        "lf wt list --sync should succeed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    assert_eq!(
        repo.head_sha(),
        upstream,
        "--sync explicitly fetches and fast-forwards main to origin/main"
    );
}

#[test]
fn placement_resolves_separate_git_directory_and_linked_subdirectory() {
    let repo = TestRepo::new();
    let metadata = tempfile::tempdir().unwrap();
    let git_dir = metadata.path().join("repository.git");
    git_stdout(
        repo.path(),
        &["init", "--separate-git-dir", git_dir.to_str().unwrap()],
    );
    let root = repo.path().canonicalize().unwrap();
    assert_eq!(main_repo_root(repo.path()).unwrap(), root);
    let checkout_root = tempfile::tempdir().unwrap();
    let checkout = checkout_root.path().join("linked");
    worktree_add(
        repo.path(),
        &checkout,
        "linked",
        WorktreeBranch::New {
            start_point: "HEAD",
        },
    )
    .unwrap();
    fs::create_dir(checkout.join("nested")).unwrap();
    // Git does not retain a backlink to a separate primary checkout. Use the
    // registered working checkout, never the metadata directory's parent.
    let linked_root = checkout.canonicalize().unwrap();
    assert_eq!(
        main_repo_root(&checkout.join("nested")).unwrap(),
        linked_root
    );
    let alias = checkout_root.path().join("alias");
    std::os::unix::fs::symlink(&checkout, &alias).unwrap();
    assert_eq!(main_repo_root(&alias).unwrap(), linked_root);
    assert!(plan_placement(&alias, WorktreeSegment::parse("next").unwrap()).is_ok());
}

#[test]
fn linked_worktree_finds_its_main_checkout() {
    let repo = TestRepo::new();
    let directory = tempfile::tempdir().unwrap();
    let checkout = directory.path().join("linked");
    worktree_add(
        repo.path(),
        &checkout,
        "linked",
        WorktreeBranch::New {
            start_point: "HEAD",
        },
    )
    .unwrap();
    assert_eq!(
        main_repo_root(&checkout).unwrap(),
        repo.path().canonicalize().unwrap()
    );
}

#[test]
fn bare_repository_placement_uses_a_working_checkout_not_metadata_parent() {
    let repo = TestRepo::new();
    let directory = tempfile::tempdir().unwrap();
    let main = directory.path().join("main");
    worktree_add(repo.bare_path(), &main, "main", WorktreeBranch::Existing).unwrap();
    assert_eq!(main_repo_root(&main).unwrap(), main.canonicalize().unwrap());
    let created = new_worktree(&main, "next", None);
    assert!(created.path.join(".git").is_file());
    assert_ne!(created.path.parent(), repo.bare_path().parent());
}

#[test]
fn cli_restores_published_scratch_when_replacing_a_worktree() {
    let repo = TestRepo::new();
    let planned = plan_placement(repo.path(), WorktreeSegment::parse("notes").unwrap()).unwrap();
    let branch = &planned.branch;
    let checkout = &planned.worktree_path;
    worktree_add(
        repo.path(),
        checkout,
        branch,
        WorktreeBranch::New {
            start_point: "main",
        },
    )
    .unwrap();
    let home = tempfile::tempdir().unwrap();
    lf_stdout(home.path(), checkout, &["set", "scratch.backup", "true"]);
    let settings = lf_stdout(home.path(), checkout, &["config", "settings"]);

    assert!(
        settings.lines().any(|line| line.contains("scratch.backup")
            && line.contains("true")
            && line.contains("Synced Work")),
        "{settings}"
    );
    // Notes can contain mixed line endings even when Git normalizes source files.
    let notes = b"working notes\r\nsecond line\n";
    let attributes = repo.path().join(".git/info/attributes");
    fs::write(&attributes, "plan.md text eol=lf\n").unwrap();
    fs::write(checkout.join(".lf/scratch/plan.md"), notes).unwrap();
    fs::write(checkout.join("work.txt"), "feature work").unwrap();
    lf_stdout(home.path(), checkout, &["commit", "-m", "Feature work"]);
    let reference = format!("refs/lf/scratch/{branch}");
    assert_eq!(
        git_stdout(repo.bare_path(), &["show", &format!("{reference}:plan.md")]),
        "working notes\r\nsecond line"
    );
    assert_eq!(git_stdout(checkout, &["status", "--porcelain"]), "");

    worktree_remove(repo.path(), checkout, true).unwrap();
    git_stdout(repo.path(), &["branch", "-D", branch]);
    // Require the new checkout to read origin rather than a previously cached tip.
    git_stdout(repo.path(), &["update-ref", "-d", &reference]);
    lf_stdout(home.path(), repo.path(), &["unset", "scratch.backup"]);
    fs::write(&attributes, "plan.md text eol=crlf\n").unwrap();
    let placed: serde_json::Value = serde_json::from_str(&lf_stdout(
        home.path(),
        repo.path(),
        &["wt", "create", "notes", "--json"],
    ))
    .unwrap();
    let checkout = Path::new(placed["path"].as_str().unwrap());
    assert_eq!(
        fs::read(checkout.join(".lf/scratch/plan.md")).unwrap(),
        notes
    );
    assert_eq!(
        git_stdout(checkout, &["diff", "--name-only", "main...HEAD"]),
        "work.txt"
    );
    assert_eq!(git_stdout(checkout, &["status", "--porcelain"]), "");
    assert_eq!(
        git_stdout(repo.path(), &["config", "--get-all", "remote.origin.fetch"]),
        "+refs/heads/*:refs/remotes/origin/*"
    );
    assert!(!git_stdout(repo.path(), &["branch", "-r"]).contains("scratch"));

    lf_stdout(
        home.path(),
        checkout,
        &["set", "--global", "scratch.backup", "true"],
    );
    let head = git_stdout(checkout, &["rev-parse", "HEAD"]);
    fs::write(checkout.join(".lf/scratch/plan.md"), "notes after sync").unwrap();
    lf_stdout(home.path(), checkout, &["wt", "sync"]);
    assert_eq!(git_stdout(checkout, &["rev-parse", "HEAD"]), head);
    assert_eq!(
        git_stdout(repo.bare_path(), &["show", &format!("{reference}:plan.md")]),
        "notes after sync"
    );

    git_stdout(
        repo.bare_path(),
        &["update-ref", "-d", &format!("refs/heads/{branch}")],
    );
    lf_stdout(home.path(), repo.path(), &["wt", "delete", branch]);
    assert!(!checkout.exists());
    assert_eq!(
        git_stdout(repo.bare_path(), &["for-each-ref", &reference]),
        ""
    );
    assert_eq!(git_stdout(repo.path(), &["for-each-ref", &reference]), "");
}

#[test]
fn task_placement_restores_scratch_from_the_branch_fetch() {
    let repo = TestRepo::new();
    let home = tempfile::tempdir().unwrap();
    let created = lf_stdout(
        home.path(),
        repo.path(),
        &["task", "create", "--title", "Recover notes", "--json"],
    );
    let created: serde_json::Value = serde_json::from_str(&created).unwrap();
    let label = created["task"]["identifier"].as_str().unwrap();
    let branch = format!("jack/{}-notes", label.to_ascii_lowercase());
    let reference = format!("refs/lf/scratch/{branch}");
    repo.create_branch("saved-notes");
    repo.create_file("plan.md", "survived checkout removal\n");
    repo.stage_all();
    repo.commit("Snapshot notes");
    git_stdout(
        repo.path(),
        &["push", "origin", &format!("HEAD:{reference}")],
    );
    repo.checkout("main");

    let trace = home.path().join("git.jsonl");
    let placed = lf_command(home.path())
        .current_dir(repo.path())
        .args(["task", "checkout", label, "--name", "notes", "--json"])
        .env("GIT_TRACE2_EVENT", &trace)
        .output()
        .unwrap();
    assert!(placed.status.success(), "{placed:?}");
    let placed: serde_json::Value = serde_json::from_slice(&placed.stdout).unwrap();
    let checkout = std::path::Path::new(placed["worktree"].as_str().unwrap());
    assert_eq!(
        fs::read_to_string(checkout.join(".lf/scratch/plan.md")).unwrap(),
        "survived checkout removal\n"
    );

    let trace = fs::read_to_string(trace).unwrap();
    let scratch_fetches = trace
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|event| event["event"] == "start")
        .filter(|event| {
            event["argv"].as_array().is_some_and(|argv| {
                argv.iter().any(|arg| arg == "fetch")
                    && argv.iter().any(|arg| {
                        arg.as_str()
                            .is_some_and(|arg| arg.starts_with("+refs/lf/scratch/"))
                    })
            })
        })
        .count();
    assert_eq!(scratch_fetches, 1);
}

#[test]
fn cli_scratch_push_rejection_is_logged_without_failing_the_branch_push() {
    use std::os::unix::fs::PermissionsExt;

    let repo = TestRepo::new();
    let branch = "rejected-notes";
    repo.create_branch(branch);
    repo.push_new_branch(branch);
    let old_head = repo.head_sha();
    let home = tempfile::tempdir().unwrap();
    lf_stdout(home.path(), repo.path(), &["set", "scratch.backup", "true"]);
    let hook = repo.bare_path().join("hooks/pre-receive");
    fs::write(
        &hook,
        "#!/bin/sh\nwhile read old new ref; do\n  case \"$ref\" in refs/lf/scratch/*) exit 1;; esac\ndone\n",
    )
    .unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    fs::create_dir_all(repo.path().join(".lf/scratch")).unwrap();
    repo.create_file(".lf/scratch/plan.md", "working notes");
    repo.create_file("work.txt", "feature work");

    lf_stdout(
        home.path(),
        repo.path(),
        &["wt", "commit", "-m", "Feature work"],
    );
    let head = git_stdout(repo.bare_path(), &["rev-parse", branch]);
    assert_ne!(head, old_head);
    assert_eq!(head, repo.head_sha());
    assert_eq!(
        git_stdout(repo.bare_path(), &["for-each-ref", "refs/lf/scratch"]),
        ""
    );
    let log = fs::read_to_string(home.path().join("logs/lf.log")).unwrap();
    assert_eq!(log.matches("scratch backup failed").count(), 1, "{log}");
}

#[test]
fn cli_creates_from_local_master_without_a_remote_or_lf_config() {
    let repo = TestRepo::new();
    git_stdout(repo.path(), &["remote", "remove", "origin"]);
    git_stdout(repo.path(), &["branch", "-m", "master"]);
    let home = tempfile::tempdir().unwrap();
    let plan = lf_command(home.path())
        .current_dir(repo.path())
        .args(["wt", "create", "local", "--plan"])
        .output()
        .unwrap();
    assert!(
        plan.status.success(),
        "{}",
        String::from_utf8_lossy(&plan.stderr)
    );
    let plan = String::from_utf8(plan.stdout).unwrap();
    assert!(plan.contains("base: master"), "{plan}");
    assert!(!home.path().join("loopflow.db").exists());
    let created = lf_command(home.path())
        .current_dir(repo.path())
        .args(["wt", "create", "local", "--json"])
        .output()
        .unwrap();
    assert!(
        created.status.success(),
        "{}",
        String::from_utf8_lossy(&created.stderr)
    );
    let checkout: serde_json::Value = serde_json::from_slice(&created.stdout).unwrap();
    let path = Path::new(checkout["path"].as_str().unwrap());
    assert_eq!(git_stdout(path, &["rev-parse", "HEAD"]), repo.head_sha());
    assert!(!repo.path().join(".lf/config.yaml").exists());
}

#[test]
fn cli_reuses_dirty_worktree_when_origin_is_unavailable() {
    let repo = TestRepo::new();
    let created = new_worktree(repo.path(), "existing", None);
    fs::write(created.path.join("unfinished.txt"), "keep my work").unwrap();
    git_stdout(
        repo.path(),
        &[
            "remote",
            "set-url",
            "origin",
            "/nonexistent/lf-demo-remote.git",
        ],
    );
    let home = tempfile::tempdir().unwrap();
    let result = lf_command(home.path())
        .current_dir(repo.path())
        .args(["wt", "create", "existing"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(String::from_utf8_lossy(&result.stdout).contains("Using existing worktree:"));
    assert_eq!(
        fs::read_to_string(created.path.join("unfinished.txt")).unwrap(),
        "keep my work"
    );
    assert_eq!(list_worktrees(repo.path()).unwrap().len(), 2);
}

#[test]
fn cli_creation_follows_named_remote_default_and_its_tracking_branch() {
    let repo = TestRepo::new();
    git_stdout(repo.path(), &["remote", "rename", "origin", "team"]);
    git_stdout(repo.path(), &["branch", "-m", "trunk"]);
    git_stdout(repo.path(), &["push", "-u", "team", "trunk"]);
    git_stdout(repo.path(), &["remote", "set-head", "team", "trunk"]);
    let remote_writer = tempfile::tempdir().unwrap();
    git_stdout(
        repo.path(),
        &[
            "clone",
            "--branch",
            "trunk",
            repo.bare_path().to_str().unwrap(),
            remote_writer.path().to_str().unwrap(),
        ],
    );
    git_stdout(remote_writer.path(), &["config", "user.name", "Fixture"]);
    git_stdout(
        remote_writer.path(),
        &["config", "user.email", "fixture@example.invalid"],
    );
    fs::write(remote_writer.path().join("remote.txt"), "new upstream work").unwrap();
    git_stdout(remote_writer.path(), &["add", "remote.txt"]);
    git_stdout(remote_writer.path(), &["commit", "-m", "remote work"]);
    git_stdout(remote_writer.path(), &["push", "origin", "trunk"]);
    let expected = git_stdout(remote_writer.path(), &["rev-parse", "HEAD"]);
    let home = tempfile::tempdir().unwrap();
    let result = lf_command(home.path())
        .current_dir(repo.path())
        .args(["wt", "create", "next"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(repo.head_sha(), expected, "refresh must follow team/trunk");
    let states = list_worktrees(repo.path()).unwrap();
    let next = states
        .iter()
        .find(|wt| {
            wt.branch
                .as_deref()
                .is_some_and(|branch| branch.ends_with("/next"))
        })
        .unwrap();
    assert_eq!(git_stdout(&next.path, &["rev-parse", "HEAD"]), expected);
}
