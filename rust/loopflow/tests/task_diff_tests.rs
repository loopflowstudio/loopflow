use crate::support;

use std::fs;
use std::os::fd::FromRawFd;
use std::process::{Command, Stdio};

use crate::isolated_lf::isolated_read as read;
use loopflow_execution::ops::workspace::files::{
    workspace_file, workspace_file_save, WorkspaceFilesReading, WorkspaceFilesWatch,
};
use loopflow_test_support::TestRepo;
use serde_json::Value;
use support::{register_task_with_pr, EnvGuard};

#[test]
fn diff_displays_the_task_comparison_through_git_tools_or_a_pipe() {
    let home = tempfile::tempdir().unwrap();
    let _env = EnvGuard::with_lf_home(&[], home.path());
    let repo = TestRepo::new();
    repo.create_file("edit.txt", "before\n");
    repo.stage_all();
    repo.commit("Comparison base");
    let base = repo.head_sha();
    repo.create_branch("diff-viewer");
    register_task_with_pr(home.path(), repo.path(), "diff-viewer", &base);
    repo.create_file("edit.txt", "committed\n");
    repo.stage_all();
    repo.commit("Comparison head");
    let head = repo.head_sha();
    repo.create_file("edit.txt", "working\n");
    for (key, value) in [
        ("diff.tool", "fixture"),
        ("difftool.prompt", "false"),
        ("difftool.fixture.cmd", "pwd -P; cat \"$LOCAL\" \"$REMOTE\""),
        ("core.pager", "exit 99"),
    ] {
        assert!(Command::new("git")
            .current_dir(repo.path())
            .args(["config", key, value])
            .status()
            .unwrap()
            .success());
    }
    let patch = read(repo.path(), home.path(), &["diff", "INF-123"], None);
    assert!(patch.starts_with("diff --git"), "{patch}");
    assert!(patch.contains("-before\n+working"), "{patch}");
    let view = |extra: &[&str]| {
        let mut args = vec!["diff", "INF-123", "edit.txt", "--difftool"];
        args.extend_from_slice(extra);
        read(repo.path(), home.path(), &args, None)
    };
    let cwd = repo.path().canonicalize().unwrap();
    assert_eq!(view(&[]), format!("{}\nbefore\nworking\n", cwd.display()));
    assert_eq!(
        view(&["--head", &head]),
        format!("{}\nbefore\ncommitted\n", cwd.display())
    );

    assert!(Command::new("git")
        .current_dir(repo.path())
        .args(["config", "core.pager", "cat > .git/paged.patch"])
        .status()
        .unwrap()
        .success());
    let mut master = -1;
    let mut slave = -1;
    // SAFETY: valid output pointers; null selects default terminal settings.
    let rc = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    assert_eq!(rc, 0);
    // SAFETY: openpty returned two fresh, independently owned descriptors.
    let (_master, slave) = unsafe { (fs::File::from_raw_fd(master), fs::File::from_raw_fd(slave)) };
    let output = Command::new(env!("CARGO_BIN_EXE_lf"))
        .env_clear()
        .env("HOME", home.path())
        .env("LF_HOME", home.path())
        .env("PATH", "/usr/bin:/bin")
        .current_dir(repo.path())
        .args(["diff", "INF-123"])
        .stdin(Stdio::null())
        .stdout(slave)
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output);
    assert_eq!(
        fs::read_to_string(repo.path().join(".git/paged.patch")).unwrap(),
        patch
    );
}

#[test]
fn diff_files_and_drafts_compare_the_same_checkout_without_work_identity() {
    let home = tempfile::tempdir().unwrap();
    let _env = EnvGuard::with_lf_home(&[], home.path());
    let repo = TestRepo::new();
    repo.create_file("original.txt", "original content\n");
    repo.create_file("edit.txt", "before\n");
    repo.stage_all();
    repo.commit("Comparison base");
    let base = repo.head_sha();
    repo.create_branch("file-inspection");
    let task = register_task_with_pr(home.path(), repo.path(), "file-inspection", &base);
    fs::rename(
        repo.path().join("original.txt"),
        repo.path().join("renamed.txt"),
    )
    .unwrap();
    repo.stage_all();
    repo.commit("Rename file");
    repo.create_file("edit.txt", "staged\n");
    repo.stage_all();
    repo.create_file("edit.txt", "working\n");
    repo.create_file("untracked.txt", "untracked\n");
    let query = |args: &[&str], input| -> Value {
        serde_json::from_str(&read(repo.path(), home.path(), args, input)).unwrap()
    };

    let files = query(&["work", "diff", "INF-123", "--files", "--json"], None);
    assert_eq!(files["base_commit"], base);
    assert_eq!(files["head_commit"], repo.head_sha());
    let paths = files["files"].as_array().unwrap();
    let renamed = paths
        .iter()
        .find(|file| file["path"] == "renamed.txt")
        .unwrap();
    assert_eq!(renamed["old_path"], "original.txt");
    assert_eq!(renamed["committed"], true);
    let edited = paths
        .iter()
        .find(|file| file["path"] == "edit.txt")
        .unwrap();
    assert_eq!(edited["staged"], true);
    assert_eq!(edited["unstaged"], true);
    assert!(paths
        .iter()
        .any(|file| file["path"] == "untracked.txt" && file["untracked"] == true));
    assert_eq!(
        files,
        query(
            &["work", "diff", "INF-123", "--files", "--base", &base, "--json"],
            None
        )
    );
    let head = query(
        &[
            "work", "diff", "INF-123", "--files", "--base", "head", "--json",
        ],
        None,
    );
    assert_eq!(head["base_commit"], repo.head_sha());
    assert!(!head["files"]
        .as_array()
        .unwrap()
        .iter()
        .any(|file| file["path"] == "renamed.txt"));

    let patch = query(
        &["diff", "INF-123", "renamed.txt", "--base", &base, "--json"],
        None,
    );
    for snapshot in [&files, &patch] {
        for key in [
            "work_id",
            "identifier",
            "task_id",
            "issue_identifier",
            "recovery_directory",
        ] {
            assert!(snapshot.get(key).is_none(), "{key}");
        }
    }
    assert_eq!(patch["base_commit"], base);
    assert!(patch["patch"]
        .as_str()
        .unwrap()
        .contains("rename from original.txt"));
    let record = task
        .store
        .sqlite
        .workspace_at(&repo.path().canonicalize().unwrap())
        .unwrap()
        .unwrap();
    let read_file = || workspace_file(&record, "edit.txt", None, None).unwrap();
    let file = read_file();
    let draft = query(
        &["diff", "INF-123", "edit.txt", "--draft", "--json"],
        Some("draft\n"),
    );
    assert_eq!(draft["base_commit"], base);
    assert!(draft["patch"].as_str().unwrap().contains("+draft"));
    assert_eq!(
        fs::read_to_string(repo.path().join("edit.txt")).unwrap(),
        "working\n"
    );
    assert_eq!(file, read_file());
    let saved = workspace_file_save(
        &record.path,
        "edit.txt",
        file.revision.as_deref().unwrap(),
        "draft\n",
    )
    .unwrap();
    assert!(saved.published);
    assert_eq!(saved.file.content.as_deref(), Some("draft\n"));
    assert_ne!(saved.file.revision, file.revision);
}

#[test]
fn workspace_files_keep_the_selected_checkout_through_binding_and_retirement() {
    use loopflow::lf::commands::read::Read;
    use loopflow_execution::engine::{Error, ErrorCode};
    let home = tempfile::tempdir().unwrap();
    let _env = EnvGuard::with_lf_home(&[], home.path());
    let repo = TestRepo::new();
    let task = register_task_with_pr(home.path(), repo.path(), "primary", &repo.head_sha());
    let other = TestRepo::new();
    other.create_file("selected.rs", "fn selected() {}\n");
    other.stage_all();
    other.commit("Selected base");
    let base = other.head_sha();
    other.create_file("selected.rs", "fn selected() { changed() }\n");
    let store = &task.store.sqlite;
    let repo_id = loopflow_execution::repository::location::ensure_repository(
        store,
        other.path().to_str().unwrap(),
    )
    .unwrap();
    let record = store
        .reserve_workspace(&repo_id, other.path(), "other", &base, "other", None)
        .unwrap();
    let id = &record.id;
    let changes = || {
        Read::WorkspaceChanges {
            workspace_id: id.clone(),
            machine: None,
            base: "parent".into(),
            head: None,
        }
        .read()
    };
    let diff = || {
        Read::WorkspaceDiff {
            workspace_id: id.clone(),
            machine: None,
            base: "parent".into(),
            head: None,
            path: Some("selected.rs".into()),
            draft: None,
        }
        .read()
    };
    assert_eq!(changes().unwrap()["base_commit"], base);
    assert!(diff().unwrap()["patch"]
        .as_str()
        .unwrap()
        .contains("+fn selected() { changed() }"));
    let listing = || {
        Read::WorkspaceFiles {
            workspace_id: id.clone(),
            machine: None,
            path: ".".into(),
            cursor: None,
            show_ignored: false,
        }
        .read()
    };
    let read = |at| {
        Read::WorkspaceFile {
            workspace_id: id.clone(),
            machine: None,
            path: "selected.rs".into(),
            at,
            max_bytes: None,
        }
        .read()
    };
    assert!(listing().unwrap()["entries"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["path"] == "selected.rs"));
    let found = Read::WorkspaceFind {
        workspace_id: id.clone(),
        machine: None,
        query: Some("selected".into()),
        limit: Some(1),
    }
    .read()
    .unwrap();
    assert_eq!(found["paths"][0], "selected.rs");
    let file = read(None).unwrap();
    assert_eq!(file["content"], "fn selected() { changed() }\n");
    assert_eq!(
        read(Some("parent".into())).unwrap()["content"],
        "fn selected() {}\n"
    );
    let saved = workspace_file_save(
        &record.path,
        "selected.rs",
        file["revision"].as_str().unwrap(),
        "fn saved() {}\n",
    )
    .unwrap();
    assert!(saved.published);
    assert_eq!(read(None).unwrap()["content"], "fn saved() {}\n");

    let (wake, wakes) = std::sync::mpsc::channel();
    let mut watch = WorkspaceFilesWatch::open(id.clone(), move || {
        let _ = wake.send(());
    })
    .unwrap();
    while matches!(watch.reading().unwrap(), WorkspaceFilesReading::Installing) {
        wakes
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
    }
    let revision = |watch: &mut WorkspaceFilesWatch| {
        let WorkspaceFilesReading::Current(body) = watch.reading().unwrap() else {
            panic!("expected the installed watch")
        };
        assert_eq!(body.checkout.as_deref(), Some(other.path()));
        body.revision.clone().unwrap()
    };
    let initial = revision(&mut watch);
    let db = rusqlite::Connection::open(&task.database).unwrap();
    db.execute(
        "UPDATE workspaces SET work_id=?1 WHERE id=?2",
        [task.task.id.as_str(), id.as_str()],
    )
    .unwrap();
    assert_eq!(read(None).unwrap()["content"], "fn saved() {}\n");
    assert_eq!(changes().unwrap()["base_commit"], base);
    assert!(diff().unwrap()["patch"]
        .as_str()
        .unwrap()
        .contains("+fn saved() {}"));
    assert_eq!(revision(&mut watch), initial);
    other.create_file("selected.rs", "fn edited() {}\n");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while revision(&mut watch) == initial {
        wakes
            .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
            .unwrap();
    }
    db.execute(
        "UPDATE workspaces SET work_id=NULL WHERE id=?1",
        [id.as_str()],
    )
    .unwrap();
    revision(&mut watch);
    db.execute(
        "UPDATE workspaces SET ended_at=unixepoch() WHERE id=?1",
        [id.as_str()],
    )
    .unwrap();
    let WorkspaceFilesReading::Current(ended) = watch.reading().unwrap() else {
        panic!("expected the final watch reading")
    };
    assert!(ended.checkout.is_none() && ended.revision.is_none() && ended.scratch_files.is_empty());
    for error in [
        WorkspaceFilesWatch::open(id.clone(), || {}).unwrap_err(),
        changes().unwrap_err(),
        diff().unwrap_err(),
        listing().unwrap_err(),
        read(None).unwrap_err(),
    ] {
        assert_eq!(error.downcast::<Error>().unwrap().code, ErrorCode::NotFound);
    }
}

#[test]
fn work_diff_reports_an_unstarted_work_when_its_workspace_has_ended() {
    use loopflow_execution::engine::{Error, ErrorCode};
    let home = tempfile::tempdir().unwrap();
    let _env = EnvGuard::with_lf_home(&[], home.path());
    let repo = TestRepo::new();
    let task =
        support::register_task_without_pr(home.path(), repo.path(), "main", &repo.head_sha());
    rusqlite::Connection::open(&task.database)
        .unwrap()
        .execute(
            "UPDATE workspaces SET ended_at=unixepoch() WHERE work_id=?1",
            [task.task.id.as_str()],
        )
        .unwrap();
    let error = loopflow::lf::commands::task_diff::list("INF-123", "parent", None, true)
        .unwrap_err()
        .downcast::<Error>()
        .unwrap();
    assert_eq!(error.code, ErrorCode::NotFound);
    assert_eq!(
        error.data.unwrap(),
        serde_json::json!({"reason":"not_started", "task_id":task.task.id})
    );
}
