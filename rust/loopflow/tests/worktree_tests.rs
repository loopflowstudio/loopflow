use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

use loopflow_execution::git::worktrees::{
    list_porcelain, main_repo_root, prune_worktrees, schedule_upstream_sync,
    sibling_worktree_name_with_main, Worktree, WorktreeKeepReason, WorktreeOwnership,
    WorktreePruneReason, WorktreePruneReport, WorktreePruneTarget,
};
use loopflow_execution::git::{is_clean, origin_branch, worktree_remove};
use loopflow_model::contract::{FleetState, MachineReadingValue, RetirementCause, Workspace};
use loopflow_test_support::TestRepo;

fn new_worktree(repo: &Path, name: &str, base: Option<&str>) -> Worktree {
    let path = repo.with_file_name(format!(
        "{}.{name}",
        repo.file_name().unwrap().to_str().unwrap()
    ));
    let branch = format!(
        "{}/{name}",
        loopflow_execution::naming::git_user(repo).unwrap()
    );
    git_stdout(
        repo,
        &[
            "worktree",
            "add",
            "--no-track",
            "-b",
            &branch,
            path.to_str().unwrap(),
            base.unwrap_or("main"),
        ],
    );
    Worktree {
        path: path.canonicalize().unwrap(),
        branch,
    }
}

#[test]
fn cli_creates_managed_worktrees_despite_an_existing_layout() {
    let repo = TestRepo::new();
    let home = tempfile::tempdir().unwrap();
    let legacy = tempfile::tempdir().unwrap();
    for name in ["first", "second"] {
        add_worktree(repo.path(), &legacy.path().join(name), name);
    }
    let ready = legacy.path().canonicalize().unwrap().join("ready");
    git_stdout(
        repo.path(),
        &["worktree", "add", "--detach", ready.to_str().unwrap()],
    );
    let listing = || -> loopflow_model::contract::WorkspaceList {
        serde_json::from_str(&lf_stdout(
            home.path(),
            repo.path(),
            &["wt", "ls", "--json"],
        ))
        .unwrap()
    };
    assert!(
        listing().workspaces.is_empty(),
        "raw Git worktrees are not managed"
    );
    assert!(!home.path().join("loopflow.db").exists());

    let result: serde_json::Value = serde_json::from_str(&lf_stdout(
        home.path(),
        repo.path(),
        &["wt", "create", "next", "--json"],
    ))
    .unwrap();
    let created = Path::new(result["path"].as_str().unwrap());
    assert!(created.starts_with(home.path().canonicalize().unwrap().join("workspaces")));
    assert!(created.ends_with("next"));
    assert!(created.join(".git").is_file());
    let resolved = lf_stdout(home.path(), repo.path(), &["wt", "path", "next"]);
    assert_eq!(resolved.trim_end(), created.display().to_string());

    let listed = listing();
    let [workspace] = listed.workspaces.as_slice() else {
        panic!("expected the one managed Workspace: {listed:?}");
    };
    assert_eq!(workspace.path, created.display().to_string());
    assert!(workspace.work_id.is_none());
    lf_stdout(home.path(), repo.path(), &["wt", "rm", "next", "--force"]);
    assert!(!created.exists());
    assert!(listing().workspaces.is_empty());
}

#[test]
fn workspace_commands_outside_git_give_the_checkout_and_chat_options() {
    let home = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    for args in [
        &["wt", "ls", "--json"][..],
        &["wt", "create", "--work", "W-123"],
        &["wt", "create", "spike"],
    ] {
        let error = lf_error(home.path(), cwd.path(), args);
        for hint in ["git init", "cd <repo>", "bare `lf`"] {
            assert!(error.contains(hint), "{error}");
        }
    }
    assert!(!home.path().join("loopflow.db").exists());
    assert!(cwd.path().read_dir().unwrap().next().is_none());
}

#[test]
fn workspace_place_takes_up_existing_work_without_a_run() {
    let home = tempfile::tempdir().unwrap();
    let repo = TestRepo::new();
    let path = repo.path();
    let created: serde_json::Value = serde_json::from_str(&lf_stdout(
        home.path(),
        path,
        &["work", "create", "Place only", "--json"],
    ))
    .unwrap();
    let id = created["task"]["id"].as_str().unwrap();
    lf_stdout(home.path(), path, &["wt", "create", "--work", id, "--json"]);
    let reply: loopflow_model::contract::WorkspaceList =
        serde_json::from_str(&lf_stdout(home.path(), path, &["wt", "ls", "--json"])).unwrap();
    let [workspace] = reply.workspaces.as_slice() else {
        panic!("expected one Workspace for {id}: {reply:?}");
    };
    assert_eq!(workspace.work_id.as_ref().unwrap().as_str(), id);
    assert!(Path::new(&workspace.path).join(".git").is_file());
    assert!(workspace.primary_run_id.is_none());
}

#[test]
fn wt_create_takes_a_ready_checkout_but_skips_a_locked_one() {
    use std::os::unix::fs::MetadataExt;
    let repo = TestRepo::new();
    let home = tempfile::tempdir().unwrap();
    let first = create_persistent(home.path(), repo.path(), "first");
    let ready = first.with_file_name(".ready");
    let ready_arg = ready.to_str().unwrap();
    git_stdout(repo.path(), &["worktree", "add", "--detach", ready_arg]);
    let warmed = fs::metadata(&ready).unwrap().ino();
    git_stdout(repo.path(), &["worktree", "lock", ready_arg]);
    let cold = create_persistent(home.path(), repo.path(), "cold");
    assert_ne!(fs::metadata(&cold).unwrap().ino(), warmed);
    assert_eq!(fs::metadata(&ready).unwrap().ino(), warmed);

    git_stdout(repo.path(), &["worktree", "unlock", ready_arg]);
    let warm = create_persistent(home.path(), repo.path(), "warm");
    assert_eq!(fs::metadata(&warm).unwrap().ino(), warmed);
    assert_eq!(git_stdout(&warm, &["rev-parse", "HEAD"]), repo.head_sha());
    assert_eq!(origin_branch(&warm).unwrap(), None);
    assert!(warm.join(".lf/scratch").is_dir());
    let marker = git_stdout(&warm, &["rev-parse", "--git-path", "loopflow-created"]);
    assert!(warm.join(marker).is_file());
}

#[test]
fn failed_checkout_hook_reports_failure_and_preserves_the_checkout() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    for warm in [false, true] {
        let repo = TestRepo::new();
        let home = tempfile::tempdir().unwrap();
        let first = create_persistent(home.path(), repo.path(), "first");
        let checkout = first.with_file_name("kept");
        let warmed = warm.then(|| {
            let ready = first.with_file_name(".ready");
            git_stdout(
                repo.path(),
                &["worktree", "add", "--detach", ready.to_str().unwrap()],
            );
            fs::metadata(ready).unwrap().ino()
        });
        let hook = repo.path().join(".git/hooks/post-checkout");
        fs::write(
            &hook,
            "#!/bin/sh\necho 'keep this' > setup.log\necho 'dependency setup failed' >&2\nexit 1\n",
        )
        .unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        let error = lf_error(
            home.path(),
            repo.path(),
            &["wt", "create", "kept", "--persistent"],
        );
        assert!(error.contains("dependency setup failed"), "{error}");
        assert!(error.contains("Checkout retained"), "{error}");
        assert!(checkout.join(".git").is_file());
        if let Some(inode) = warmed {
            assert_eq!(fs::metadata(&checkout).unwrap().ino(), inode);
        }
        assert!(git_stdout(&checkout, &["branch", "--show-current"]).ends_with("/kept"));
        assert_eq!(
            fs::read_to_string(checkout.join("setup.log")).unwrap(),
            "keep this\n"
        );
    }
}

fn create_persistent(home: &Path, repo: &Path, name: &str) -> PathBuf {
    let result: serde_json::Value = serde_json::from_str(&lf_stdout(
        home,
        repo,
        &["wt", "create", name, "--persistent", "--json"],
    ))
    .unwrap();
    PathBuf::from(result["path"].as_str().unwrap())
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
    git_stdout(
        repo.bare_path(),
        &["worktree", "add", working.to_str().unwrap(), "main"],
    );
    git_stdout(repo.path(), &["switch", "--detach"]);
    for (path, hint) in [
        (repo.path(), "git switch -c <branch>"),
        (repo.bare_path(), "clone a working checkout"),
    ] {
        let before = git_stdout(path, &["worktree", "list", "--porcelain"]);
        for args in [
            ["wt", "create", "spike"].as_slice(),
            &["wt", "create", "spike", "--stack"],
            &["ws", "publish", "--title", "Spiked"],
            &["ws", "land", "--no-wait"],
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
        &["ws", "publish", "--title", "Spiked"],
    ] {
        let error = lf_error(home.path(), &duplicate, args);
        for hint in [
            "second clone",
            selected.to_str().unwrap(),
            "lf repo path",
            "lf worktree create <name>",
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
    let worktrees = list_porcelain(repo.path()).expect("list");
    assert!(worktrees
        .iter()
        .any(|(_, branch)| branch.as_deref() == Some(result.branch.as_str())));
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
    let scratch = loopflow_execution::git::scratch::ensure(&path).unwrap();
    let note = scratch.join("notes.md");
    fs::write(&note, "unsaved").expect("write notes");
    fs::File::open(note)
        .expect("open note")
        .set_modified(SystemTime::now() - EIGHT_DAYS)
        .expect("age note");
    for dir in [".lf/prompts", ".lf/tmp", ".lf/journal"] {
        loopflow_execution::git::exclude(&path, &format!("/{dir}/")).unwrap();
        fs::create_dir_all(path.join(dir)).unwrap();
        fs::write(path.join(dir).join("notes.md"), "local").unwrap();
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
    repo.create_file(".lf/config.yaml", "agent: claude");
    repo.stage_all();
    repo.commit("Track config");
    let path = repo.create_named_worktree("prune-all");
    commit_worktree_at_age(&path, Duration::ZERO);
    let sources = [
        (".lf/config.yaml", "agent: codex"),
        (".lf/skills/new.md", "new"),
        (".lf/skills/other.md", "other"),
    ];
    fs::create_dir_all(path.join(".lf/skills")).unwrap();
    for (file, contents) in sources {
        fs::write(path.join(file), contents).unwrap();
    }
    let scratch = loopflow_execution::git::scratch::ensure(&path).unwrap();
    fs::write(scratch.join("plan.md"), "notes").unwrap();
    let report = prune(&repo, &WorktreeOwnership::default(), false);
    assert_eq!(kept(&report, &path), WorktreeKeepReason::Dirty { files: 3 });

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
    for (file, contents) in sources {
        assert_eq!(
            git_stdout(repo.path(), &["show", &format!("{saved}:{file}")]),
            contents
        );
    }
    assert_eq!(
        git_stdout(
            repo.path(),
            &["ls-tree", "-r", "--name-only", &saved, ".lf/scratch"]
        ),
        ""
    );
    assert_eq!(
        git_stdout(
            repo.path(),
            &["show", &format!("{saved}:scratch/catalog.md")]
        ),
        "half done"
    );
}

#[test]
fn wt_path_finds_worktree_by_sibling_name() {
    let repo = TestRepo::new();
    let result = new_worktree(repo.path(), "docs", None);

    let worktrees = list_porcelain(repo.path()).expect("list");
    let name = sibling_worktree_name_with_main(&result.path, repo.path()).expect("sibling name");

    let matches: Vec<_> = worktrees
        .iter()
        .filter(|(path, _)| {
            sibling_worktree_name_with_main(path, repo.path()).as_deref() == Some(name.as_str())
        })
        .collect();
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].0, result.path);
}

#[test]
fn wt_path_prefers_exact_branch_match_over_sibling_name() {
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

    let home = tempfile::tempdir().unwrap();
    let output = lf_command(home.path())
        .args(["wt", "path", exact_branch])
        .current_dir(repo.path())
        .output()
        .expect("run lf wt path");
    assert!(output.status.success(), "lf wt path should succeed");
    let target = PathBuf::from(String::from_utf8(output.stdout).unwrap().trim());
    assert_eq!(
        fs::canonicalize(target).expect("canonicalize directive target"),
        fs::canonicalize(exact_path).expect("canonicalize exact path")
    );
}

#[test]
fn wt_path_finds_exact_branch_match() {
    let repo = TestRepo::new();

    let feature_path = repo.path().parent().expect("repo parent").join(format!(
        "{}.feature",
        repo.path().file_name().expect("repo dir").to_string_lossy()
    ));
    add_worktree(repo.path(), &feature_path, "jack/feature");

    let home = tempfile::tempdir().unwrap();
    let output = lf_command(home.path())
        .args(["wt", "path", "jack/feature"])
        .current_dir(repo.path())
        .output()
        .expect("run lf wt path");
    assert!(output.status.success(), "lf wt path should succeed");
    let target = PathBuf::from(String::from_utf8(output.stdout).unwrap().trim());
    assert_eq!(
        fs::canonicalize(target).expect("canonicalize directive target"),
        fs::canonicalize(feature_path).expect("canonicalize feature path")
    );
}

#[test]
fn wt_path_does_not_map_branch_name_to_unrelated_worktree_path() {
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
        .args(["wt", "path", "jack/feature"])
        .current_dir(repo.path())
        .output()
        .expect("run lf wt path");
    assert!(
        !output.status.success(),
        "lf wt path should fail for unrelated branch/worktree reuse"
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

// --- Inspection surface is side-effect free (W2-169, R5) ---------------------
//
// `lf worktree ls` used to call `sync_main`, which fetches origin and hard-resets
// (auto-stashing) whichever worktree has main checked out. An inspection command
// must never rewrite the canonical checkout the Wave/Project control-plane turns
// depend on being clean. These pin the boundary: reads leave main untouched, and
// the fast-forward moves only under the explicit `--sync` opt-in.

/// Read-only snapshot of the mutable git state `wt ls` must never touch:
/// HEAD, working tree/index, the stash, and every ref.
fn repo_state(path: &std::path::Path) -> Vec<String> {
    vec![
        git_stdout(path, &["rev-parse", "HEAD"]),
        git_stdout(path, &["status", "--porcelain"]),
        git_stdout(path, &["stash", "list"]),
        git_stdout(path, &["show-ref"]),
    ]
}

fn run_ws_ls(repo: &TestRepo, extra: &[&str]) -> std::process::Output {
    let mut args = vec!["wt", "ls"];
    args.extend_from_slice(extra);
    let home = tempfile::tempdir().unwrap();
    lf_command(home.path())
        .args(&args)
        .current_dir(repo.path())
        .env("LOOPFLOW_DIRECTIVE_FILE", repo.path().join("directive.txt"))
        .output()
        .expect("run lf worktree ls")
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
fn ws_ls_leaves_canonical_main_byte_for_byte_unchanged() {
    let repo = TestRepo::new();
    // Something to enumerate.
    let _sibling = repo.create_named_worktree("feature");

    // The two states sync_main would rewrite: origin/main ahead of local (reset
    // --hard would fast-forward) plus a named uncommitted edit (auto-stash).
    let upstream = advance_origin_ahead_of_local(&repo);
    repo.create_file("local-edit.txt", "uncommitted work");

    let before = repo_state(repo.path());
    let out = run_ws_ls(&repo, &[]);
    assert!(
        out.status.success(),
        "lf worktree ls should succeed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let after = repo_state(repo.path());

    assert_eq!(
        before, after,
        "lf worktree ls must not fetch, reset, or stash canonical main"
    );
    assert_ne!(
        repo.head_sha(),
        upstream,
        "lf worktree ls must not advance main to origin/main"
    );
}

#[test]
fn ws_ls_sync_flag_owns_the_fast_forward() {
    let repo = TestRepo::new();
    let _sibling = repo.create_named_worktree("feature");
    let upstream = advance_origin_ahead_of_local(&repo);
    assert_ne!(
        repo.head_sha(),
        upstream,
        "precondition: local main is behind origin"
    );

    let out = run_ws_ls(&repo, &["--sync"]);
    assert!(
        out.status.success(),
        "lf worktree ls --sync should succeed: {}",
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
    add_worktree(repo.path(), &checkout, "linked");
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
}

#[test]
fn linked_worktree_finds_its_main_checkout() {
    let repo = TestRepo::new();
    let directory = tempfile::tempdir().unwrap();
    let checkout = directory.path().join("linked");
    add_worktree(repo.path(), &checkout, "linked");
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
    git_stdout(
        repo.bare_path(),
        &["worktree", "add", main.to_str().unwrap(), "main"],
    );
    assert_eq!(main_repo_root(&main).unwrap(), main.canonicalize().unwrap());
    let home = tempfile::tempdir().unwrap();
    let created: serde_json::Value = serde_json::from_str(&lf_stdout(
        home.path(),
        &main,
        &["wt", "create", "next", "--persistent", "--json"],
    ))
    .unwrap();
    let checkout = Path::new(created["path"].as_str().unwrap());
    assert!(checkout.join(".git").is_file());
    assert!(checkout.starts_with(home.path().canonicalize().unwrap().join("workspaces")));
}

fn create_notes_checkout(home: &Path, repo: &Path) -> PathBuf {
    let output = lf_stdout(home, repo, &["wt", "create", "notes", "--json"]);
    let placed: serde_json::Value = serde_json::from_str(&output).unwrap();
    PathBuf::from(placed["path"].as_str().unwrap())
}

fn prune_with_notes(home: &Path, repo: &TestRepo, checkout: &Path, pushed: bool) -> String {
    commit_worktree_at_age(checkout, EIGHT_DAYS);
    let branch = git_stdout(checkout, &["branch", "--show-current"]);
    if pushed {
        git_stdout(checkout, &["push", "-u", "origin", &branch]);
    }
    let note = loopflow_execution::git::scratch::ensure(checkout)
        .unwrap()
        .join("plan.md");
    fs::write(&note, b"local notes\r\n").unwrap();
    fs::File::open(note)
        .unwrap()
        .set_modified(SystemTime::now() - EIGHT_DAYS)
        .unwrap();
    let report = lf_stdout(home, repo.path(), &["wt", "prune"]);
    assert!(!checkout.exists(), "{report}");
    assert!(git_stdout(repo.path(), &["branch", "--list", &branch]).is_empty());
    assert_eq!(
        git_stdout(
            repo.path(),
            &["show", &format!("refs/lf/pruned-scratch/{branch}:plan.md")]
        ),
        "local notes"
    );
    assert!(git_stdout(repo.bare_path(), &["for-each-ref", "refs/lf/"]).is_empty());
    branch
}

#[test]
fn cli_restores_pruned_scratch_with_and_without_a_published_branch() {
    for pushed in [false, true] {
        let repo = TestRepo::new();
        let home = tempfile::tempdir().unwrap();
        let create = || create_notes_checkout(home.path(), repo.path());
        // Seed locally so checkout creation cannot push in the background.
        let initial = new_worktree(repo.path(), "notes", None);
        let branch = prune_with_notes(home.path(), &repo, &initial.path, pushed);
        let checkout = create();
        assert_eq!(
            fs::read(checkout.join(".lf/scratch/plan.md")).unwrap(),
            b"local notes\r\n"
        );
        assert!(git_stdout(&checkout, &["status", "--porcelain"]).is_empty());
        if !pushed {
            lf_stdout(home.path(), repo.path(), &["wt", "prune", "--all"]);
            assert!(!checkout.exists());
        }
        lf_stdout(home.path(), repo.path(), &["wt", "delete", &branch]);
        assert!(git_stdout(repo.path(), &["for-each-ref", "refs/lf/pruned-scratch/"]).is_empty());
    }
}

#[test]
fn task_checkout_restores_pruned_scratch_after_fetch() {
    let repo = TestRepo::new();
    let home = tempfile::tempdir().unwrap();
    let created: serde_json::Value = serde_json::from_str(&lf_stdout(
        home.path(),
        repo.path(),
        &["task", "create", "Recover notes", "--json"],
    ))
    .unwrap();
    let label = created["task"]["identifier"].as_str().unwrap();
    // Prune before placement since an unfinished Task protects its live checkout.
    let branch = format!("jack/{}-notes", label.to_ascii_lowercase());
    let checkout = repo.create_named_worktree(&branch);
    prune_with_notes(home.path(), &repo, &checkout, false);
    let placed: serde_json::Value = serde_json::from_str(&lf_stdout(
        home.path(),
        repo.path(),
        &["task", "checkout", label, "--name", "notes", "--json"],
    ))
    .unwrap();
    let checkout = Path::new(placed["worktree"].as_str().unwrap());
    assert_eq!(
        fs::read(checkout.join(".lf/scratch/plan.md")).unwrap(),
        b"local notes\r\n"
    );
}

#[test]
fn cli_restores_published_scratch_when_replacing_a_worktree() {
    let repo = TestRepo::new();
    let legacy = new_worktree(repo.path(), "notes", None);
    let branch = &legacy.branch;
    let checkout = &legacy.path;
    let home = tempfile::tempdir().unwrap();
    lf_stdout(
        home.path(),
        checkout,
        &["set", "--local", "scratch.backup", "true"],
    );
    let settings = lf_stdout(home.path(), checkout, &["config", "settings"]);

    assert!(
        settings.lines().any(|line| line.contains("scratch.backup")
            && line.contains("true")
            && line.contains("Personal project")),
        "{settings}"
    );
    // Notes can contain mixed line endings even when Git normalizes source files.
    let notes = b"working notes\r\nsecond line\n";
    loopflow_execution::git::scratch::ensure(checkout).unwrap();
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
    lf_stdout(
        home.path(),
        repo.path(),
        &["unset", "--local", "scratch.backup"],
    );
    fs::write(&attributes, "plan.md text eol=crlf\n").unwrap();
    let checkout = &create_notes_checkout(home.path(), repo.path());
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
    lf_stdout(home.path(), checkout, &["ws", "sync"]);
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
    lf_stdout(
        home.path(),
        repo.path(),
        &["set", "--local", "scratch.backup", "true"],
    );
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
        &["ws", "commit", "-m", "Feature work"],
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
    assert_eq!(list_porcelain(repo.path()).unwrap().len(), 2);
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
    let states = list_porcelain(repo.path()).unwrap();
    let (next, _) = states
        .iter()
        .find(|(_, branch)| {
            branch
                .as_deref()
                .is_some_and(|branch| branch.ends_with("/next"))
        })
        .unwrap();
    assert_eq!(git_stdout(next, &["rev-parse", "HEAD"]), expected);
}

fn machine_workspace(home: &Path, repo: &Path, id: &str) -> Option<Workspace> {
    let fleet: FleetState =
        serde_json::from_str(&lf_stdout(home, repo, &["machine", "state", "--json"])).unwrap();
    let MachineReadingValue::Live { value } = &fleet.machines[0].reading else {
        panic!("expected a live Machine report");
    };
    let work = value
        .works
        .iter()
        .find(|work| work.work_id.as_str() == id)?;
    work.workspaces.first().cloned()
}

fn completed_checkout(home: &Path, repo: &Path) -> (String, PathBuf, String) {
    let run = |args: &[&str]| lf_stdout(home, repo, args);
    let created: serde_json::Value =
        serde_json::from_str(&run(&["task", "create", "Retire notes", "--json"])).unwrap();
    let id = created["task"]["id"].as_str().unwrap();
    let placed: serde_json::Value =
        serde_json::from_str(&run(&["task", "checkout", id, "--json"])).unwrap();
    let checkout = PathBuf::from(placed["worktree"].as_str().unwrap());
    let branch = placed["branch"].as_str().unwrap();
    let workspace = || machine_workspace(home, repo, id).unwrap();
    assert!(workspace().retirement.is_none());
    run(&["work", "complete", id]);
    let scheduled = workspace().retirement.unwrap();
    assert_eq!(scheduled.cause, None);
    assert!(!scheduled.needs_person);
    assert!(scheduled.sentence.starts_with("Checkout is removed after "));
    rusqlite::Connection::open(home.join("loopflow.db"))
        .unwrap()
        .execute(
            "UPDATE task_retirements SET due_at=0 WHERE task_id=?1",
            [id],
        )
        .unwrap();
    (id.to_owned(), checkout, branch.to_owned())
}

fn run_printed_removal(home: &Path, repo: &Path, id: &str) {
    let error = lf_error(home, repo, &["machine", "cleanup", id]);
    let retirement = machine_workspace(home, repo, id)
        .unwrap()
        .retirement
        .unwrap();
    assert_eq!(retirement.cause, Some(RetirementCause::UnsettledDelivery));
    assert!(retirement.needs_person);
    let sentence = retirement.sentence;
    assert!(error.contains(&sentence), "{error}");
    let (_, command) = sentence.split_once("Remove it: ").unwrap();
    // Machine health can name a checkout in any repository.
    let lf = Path::new(env!("CARGO_BIN_EXE_lf"));
    let path = std::env::var_os("PATH").unwrap();
    let dirs = std::iter::once(lf.parent().unwrap().to_owned()).chain(std::env::split_paths(&path));
    let output = Command::new("sh")
        .current_dir(home)
        .env_clear()
        .env("HOME", home)
        .env("LF_HOME", home)
        .env("LF_BIN", lf)
        .env("PATH", std::env::join_paths(dirs).unwrap())
        .args(["-c", command])
        .output()
        .unwrap();
    assert!(output.status.success(), "{sentence}: {output:?}");
}

#[test]
fn completed_work_without_a_pr_can_be_removed_with_the_printed_command() {
    let repo = TestRepo::new();
    let home = tempfile::Builder::new()
        .prefix("Jack's home ")
        .tempdir()
        .unwrap();
    let (id, checkout, branch) = completed_checkout(home.path(), repo.path());
    run_printed_removal(home.path(), repo.path(), &id);
    assert!(!checkout.exists());
    assert!(git_stdout(repo.path(), &["branch", "--list", &branch]).is_empty());
    assert!(machine_workspace(home.path(), repo.path(), &id).is_none());
}

#[test]
fn detached_checkout_removal_with_the_printed_command_preserves_both_branch_refs() {
    let repo = TestRepo::new();
    let home = tempfile::Builder::new()
        .prefix("Jack's home ")
        .tempdir()
        .unwrap();
    let (id, checkout, branch) = completed_checkout(home.path(), repo.path());
    repo.push_new_branch(&branch);
    let reference = format!("refs/heads/{branch}");
    let head = git_stdout(&checkout, &["rev-parse", "HEAD"]);
    git_stdout(&checkout, &["switch", "--detach"]);
    run_printed_removal(home.path(), repo.path(), &id);
    assert!(!checkout.exists());
    lf_stdout(home.path(), repo.path(), &["machine", "cleanup", &id]);
    assert!(machine_workspace(home.path(), repo.path(), &id).is_none());
    for path in [repo.path(), repo.bare_path()] {
        assert_eq!(git_stdout(path, &["rev-parse", &reference]), head);
    }
}

#[test]
fn repeated_cleanup_failure_names_the_broken_directory_until_removed() {
    let repo = TestRepo::new();
    let home = tempfile::tempdir().unwrap();
    let (id, checkout, _) = completed_checkout(home.path(), repo.path());
    let workspace = || machine_workspace(home.path(), repo.path(), &id);
    fs::remove_file(checkout.join(".git")).unwrap();
    let db = rusqlite::Connection::open(home.path().join("loopflow.db")).unwrap();
    let cleanup = ["machine", "cleanup", &id];
    for attempt in 1..=3 {
        db.execute(
            "UPDATE task_retirements SET retry_at=0 WHERE task_id=?1",
            [&id],
        )
        .unwrap();
        lf_error(home.path(), repo.path(), &cleanup);
        let retirement = workspace().unwrap().retirement.unwrap();
        let sentence = retirement.sentence;
        assert!(checkout.exists());
        assert_eq!(retirement.cause, Some(RetirementCause::Other));
        assert_eq!(retirement.needs_person, attempt == 3);
        if attempt == 3 {
            assert!(sentence.contains(checkout.to_str().unwrap()), "{sentence}");
            assert!(sentence.contains("only if it is safe"), "{sentence}");
        } else {
            assert!(sentence.contains("Retrying after"), "{sentence}");
        }
    }
    fs::remove_dir_all(checkout).unwrap();
    lf_stdout(home.path(), repo.path(), &cleanup);
    assert!(workspace().is_none());
}

#[test]
fn task_abandonment_without_a_pr_retires_checkout_and_backups() {
    use std::os::unix::fs::PermissionsExt;

    let repo = TestRepo::new();
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let bin = home.join("bin");
    fs::create_dir(&bin).unwrap();
    let gh = bin.join("gh");
    fs::write(
        &gh,
        r#"#!/bin/sh
echo "$@" >> "$HOME/gh.log"
[ "$1 $2" = "pr list" ] || exit 1
cat "$HOME/prs"
"#,
    )
    .unwrap();
    fs::set_permissions(&gh, fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let create = |title: &str| {
        let created: serde_json::Value = serde_json::from_str(&lf_stdout(
            home,
            repo.path(),
            &["task", "create", title, "--json"],
        ))
        .unwrap();
        created["task"]["id"].as_str().unwrap().to_owned()
    };
    let abandon = |args: &[&str]| {
        let output = lf_command(home)
            .current_dir(repo.path())
            .env("PATH", &path)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let cancel = |id: &str| {
        let label = &id.trim_start_matches("task_")[..6];
        assert_eq!(
            abandon(&["work", "abandon", id]),
            format!("{label}: canceled\n")
        );
    };
    cancel(&create("Unstarted"));
    assert!(!home.join("gh.log").exists());

    for blocked in [false, true] {
        let id = create("Retire notes");
        let placed: serde_json::Value = serde_json::from_str(&lf_stdout(
            home,
            repo.path(),
            &["task", "checkout", &id, "--json"],
        ))
        .unwrap();
        let checkout = Path::new(placed["worktree"].as_str().unwrap());
        let branch = placed["branch"].as_str().unwrap();
        lf_stdout(
            home,
            checkout,
            &["set", "--local", "scratch.backup", "true"],
        );
        loopflow_execution::git::scratch::ensure(checkout).unwrap();
        fs::write(checkout.join(".lf/scratch/plan.md"), "notes").unwrap();
        fs::write(checkout.join("work.txt"), "work").unwrap();
        lf_stdout(home, checkout, &["commit", "-m", "Add work"]);
        git_stdout(checkout, &["push", "origin", branch]);
        let head = format!("refs/heads/{branch}");
        let scratch = format!("refs/lf/scratch/{branch}");
        let pruned = format!("refs/lf/pruned-scratch/{branch}");
        git_stdout(repo.path(), &["update-ref", &pruned, &scratch]);
        let assert_present = |present: bool| {
            assert_eq!(
                !git_stdout(repo.path(), &["for-each-ref", &pruned]).is_empty(),
                present
            );
            assert_eq!(checkout.exists(), present);
            assert_eq!(
                git_stdout(repo.path(), &["worktree", "list", "--porcelain"]).contains(&head),
                present
            );
            for dir in [repo.path(), repo.bare_path()] {
                for reference in [&head, &scratch] {
                    assert_eq!(
                        !git_stdout(dir, &["for-each-ref", "--format=%(refname)", reference])
                            .is_empty(),
                        present,
                        "{dir:?} {reference}"
                    );
                }
            }
        };
        assert_present(true);
        if blocked {
            let owner = loopflow_execution::repository::RepoId::discover(repo.path()).unwrap();
            let merged = serde_json::json!([{
                "number": 7,
                "state": "MERGED",
                "headRepository": {"nameWithOwner": owner.as_str()}
            }]);
            fs::write(home.join("prs"), merged.to_string()).unwrap();
            let error = abandon(&["work", "abandon", &id]);
            assert!(error.contains("merged outside Loopflow"), "{error}");
            assert!(error.contains("Retrying after"), "{error}");
            assert_present(true);
            fs::write(checkout.join("dirty"), "pending").unwrap();
            let output = abandon(&["work", "abandon", &id]);
            let selector = &id.trim_start_matches("task_")[..6];
            let sentence = format!(
                "Checkout has uncommitted changes. Discard them: lf work abandon {selector} --force"
            );
            assert_eq!(output, format!("{selector} is canceled. {sentence}\n"));
            assert_present(true);
            let retirement = machine_workspace(home, repo.path(), &id)
                .unwrap()
                .retirement
                .unwrap();
            assert_eq!(retirement.cause, Some(RetirementCause::UncommittedChanges));
            assert!(retirement.needs_person);
            assert_eq!(retirement.sentence, sentence);
            for args in [
                &["work", "show", selector][..],
                &["machine", "state"],
                &["worktree", "ls"],
            ] {
                let report = lf_stdout(home, repo.path(), args);
                assert_eq!(report.matches(&sentence).count(), 1, "{args:?}: {report}");
            }
            fs::write(home.join("prs"), "[]").unwrap();
            let (_, command) = output.split_once("Discard them: lf ").unwrap();
            let args = command.split_whitespace().collect::<Vec<_>>();
            assert_eq!(abandon(&args), format!("{selector}: canceled\n"));
            assert!(machine_workspace(home, repo.path(), &id).is_none());
        } else {
            fs::write(home.join("prs"), "[]").unwrap();
            cancel(&id);
        }
        assert_present(false);
        let db = rusqlite::Connection::open(home.join("loopflow.db")).unwrap();
        let retired: bool = db
            .query_row(
                "SELECT r.phase='retired' AND w.ended_at IS NOT NULL
             FROM task_retirements r JOIN workspaces w ON w.work_id=r.task_id
             WHERE r.task_id=?1",
                [&id],
                |row| row.get(0),
            )
            .unwrap();
        assert!(retired);
        // Retry can still find the pinned branch after the Workspace has ended.
        git_stdout(repo.path(), &["push", "origin", &format!("HEAD:{scratch}")]);
        cancel(&id);
        assert_present(false);
    }
}

#[test]
fn prune_session_holds_survive_all_but_dormant_releases_finished_work() {
    let repo = TestRepo::new();
    let running = repo.create_named_worktree("running");
    let idle = repo.create_named_worktree("idle");
    let done = repo.create_named_worktree("done");
    for path in [&running, &idle, &done] {
        commit_worktree_at_age(path, EIGHT_DAYS);
    }
    let ownership = WorktreeOwnership {
        finished_checkouts: HashMap::from([
            (running.clone(), "LOO-1".into()),
            (done.clone(), "LOO-2".into()),
        ]),
        running_session_checkouts: HashMap::from([(running.join("src"), "live".into())]),
        dormant_session_checkouts: HashMap::from([
            (idle.clone(), "idle".into()),
            (done.clone(), "done".into()),
        ]),
        ..WorktreeOwnership::default()
    };
    fs::create_dir_all(running.join("src")).unwrap();
    let preview = prune_worktrees(repo.path(), repo.path(), &ownership, false, true).unwrap();
    let applied = prune(&repo, &ownership, true);
    for report in [&preview, &applied] {
        assert_eq!(
            kept(report, &running),
            WorktreeKeepReason::RunningSession {
                session: "live".into()
            }
        );
        assert_eq!(
            kept(report, &idle),
            WorktreeKeepReason::DormantSession {
                session: "idle".into()
            }
        );
    }
    assert_eq!(
        removed(&applied, &done).reason,
        WorktreePruneReason::FinishedTask {
            task: Some("LOO-2".into())
        }
    );
}

#[test]
fn prune_preview_preserves_stale_registration_and_index() {
    let repo = TestRepo::new();
    let gone = repo.create_named_worktree("gone");
    let path = repo.create_named_worktree("kept");
    commit_worktree_at_age(&path, EIGHT_DAYS);
    let index =
        PathBuf::from(git_stdout(&path, &["rev-parse", "--absolute-git-dir"])).join("index");
    let before = fs::read(&index).unwrap();
    fs::File::open(path.join("work.txt"))
        .unwrap()
        .set_modified(SystemTime::now() - EIGHT_DAYS)
        .unwrap();
    fs::remove_dir_all(gone).unwrap();
    git_stdout(repo.path(), &["config", "gc.worktreePruneExpire", "now"]);
    let registrations = list_porcelain(repo.path()).unwrap();
    prune_worktrees(
        repo.path(),
        repo.path(),
        &WorktreeOwnership::default(),
        false,
        true,
    )
    .unwrap();
    assert_eq!(list_porcelain(repo.path()).unwrap(), registrations);
    assert_eq!(fs::read(index).unwrap(), before);
}
