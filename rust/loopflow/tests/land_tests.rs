use crate::support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Stdio};

use loopflow_execution::git::scratch;
use loopflow_execution::ops::{
    arm as land, create_or_update_pr, submit, LandOptions, NullProgress, OpsError, PrOptions,
};
use loopflow_execution::work::task::PrMergeMode;
use loopflow_test_support::TestRepo;
use support::{
    codex_app_server_script, counting_open_script, presentation_attempts, register_task_with_pr,
    EnvGuard,
};

fn push_branch(repo: &TestRepo, name: &str) {
    let _ = Command::new("git")
        .args(["push", "-u", "origin", name])
        .current_dir(repo.path())
        .status();
}

fn remote_branch_exists(repo: &TestRepo, name: &str) -> bool {
    Command::new("git")
        .arg("--git-dir")
        .arg(repo.bare_path())
        .args(["show-ref", "--verify", &format!("refs/heads/{name}")])
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

fn gh_no_pr_script() -> String {
    let unarmed = support::github_merge_response(1, "fixture-head", "OPEN", "CLEAN", None);
    let armed = support::github_merge_response(1, "fixture-head", "OPEN", "CLEAN", Some("auto"));
    format!(
        r#"#!/bin/sh
auto_state="$(dirname "$0")/auto"
if [ "$1" = "--version" ]; then
  exit 0
fi

if [ "$1 $2" = "pr list" ]; then
  echo '[]'
  exit 0
fi

if [ "$1 $2" = "pr create" ]; then
  echo 'https://example.com/pr/1'
  exit 0
fi

if [ "$1 $2" = "api graphql" ]; then
  if [ -f "$auto_state" ]; then echo '{armed}'; else echo '{unarmed}'; fi
  exit 0
fi

if [ "$1 $2" = "pr view" ]; then
  echo 'https://example.com/pr/1'
  exit 0
fi

if [ "$1 $2" = "pr merge" ]; then
  touch "$auto_state"
  exit 0
fi

exit 0
"#
    )
}

fn noop_open_script() -> &'static str {
    "#!/bin/sh\nexit 0\n"
}

fn gh_land_script(log_path: &str) -> String {
    let unarmed = support::github_merge_response(1, "fixture-head", "OPEN", "CLEAN", None);
    let armed = support::github_merge_response(1, "fixture-head", "OPEN", "CLEAN", Some("auto"));
    format!(
        r#"#!/bin/sh
auto_state="{log_path}.auto"
if [ "$1" = "--version" ]; then
  exit 0
fi
echo "$@" >> "{log_path}"

if [ "$1 $2" = "pr list" ]; then
  echo '[]'
  exit 0
fi

if [ "$1 $2" = "pr create" ]; then
  echo "https://example.com/pr/1"
  exit 0
fi

if [ "$1 $2" = "api graphql" ]; then
  if [ -f "$auto_state" ]; then echo '{armed}'; else echo '{unarmed}'; fi
  exit 0
fi

if [ "$1 $2" = "pr view" ]; then
  echo "https://example.com/pr/1"
  exit 0
fi

if [ "$1 $2" = "pr merge" ]; then
  touch "$auto_state"
  exit 0
fi

exit 0
"#
    )
}

fn gh_finite_land_script(log_path: &str, merge_race: bool) -> String {
    let checks = support::github_checks_page("$head", &[("fixture-check", "FAILURE", true)]);
    let unarmed = support::github_merge_response(1, "$head", "OPEN", "CLEAN", None);
    let armed = support::github_merge_response(1, "$head", "OPEN", "blocked", Some("auto"));
    let merged = support::github_merge_response(1, "$head", "MERGED", "UNKNOWN", None)
        .replace("\"oid\":\"$head\"", "\"oid\":\"merge-head\"");
    format!(
        r#"#!/bin/sh
auto_state="{log_path}.auto"
pr_state="{log_path}.pr"
if [ "$1" = "--version" ]; then
  exit 0
fi
echo "$@" >> "{log_path}"
if [ "$1 $2" = "pr list" ]; then
  if [ -f "$pr_state" ] && ! [ -f "$LF_TEST_REPAIR_PROOF" ]; then
    head="$(git rev-parse '@{{upstream}}')"
    echo "[{{\"url\":\"https://example.com/pr/1\",\"state\":\"OPEN\",\"isDraft\":false,\"number\":1,\"mergeCommit\":null,\"headRefOid\":\"$head\"}}]"
  else
    echo '[]'
  fi
  exit 0
fi
if [ "$1 $2" = "pr create" ]; then
  touch "$pr_state"
  echo 'https://example.com/pr/1'
  exit 0
fi
if [ "$1 $2" = "api graphql" ]; then
  case "$*" in
    *LoopflowPrChecks*)
      head="$(git rev-parse HEAD)"
      cat <<JSON
{checks}
JSON
      exit 0 ;;
  esac
  # A request-only projection discards the server's merged state at this boundary.
  case "$*" in *--jq*) echo false; exit 0 ;; esac
  head="$(git rev-parse HEAD)"
  if [ ! -f "$auto_state" ]; then
    cat <<JSON
{unarmed}
JSON
  elif [ "{merge_race}" = true ] || [ -z "$LF_TEST_REPAIR_PROOF" ] || [ -f "$LF_TEST_REPAIR_PROOF" ]; then
    cat <<JSON
{merged}
JSON
  else
    cat <<JSON
{armed}
JSON
  fi
  exit 0
fi
if [ "$1 $2" = "pr view" ]; then
  echo 'https://example.com/pr/1'
  exit 0
fi
if [ "$1 $2" = "pr merge" ]; then
  if [ "$4" = "--disable-auto" ]; then
    rm -f "$auto_state"
    exit 0
  fi
  touch "$auto_state"
  exit 0
fi
if [ "$1" = "api" ]; then
  head="$(git rev-parse HEAD)"
  if [ "{merge_race}" = true ] || {{ [ -n "$LF_TEST_REPAIR_PROOF" ] && [ ! -f "$LF_TEST_REPAIR_PROOF" ]; }}; then
    echo "{{\"merged\":false,\"state\":\"open\",\"mergeable_state\":\"blocked\",\"draft\":false,\"number\":1,\"html_url\":\"https://example.com/pr/1\",\"head\":{{\"sha\":\"$head\"}}}}"
    exit 0
  fi
  echo "{{\"merged\":true,\"state\":\"closed\",\"draft\":false,\"merge_commit_sha\":\"merge-head\",\"merged_at\":\"2026-08-21T00:00:00Z\",\"number\":1,\"html_url\":\"https://example.com/pr/1\",\"head\":{{\"sha\":\"$head\"}}}}"
  exit 0
fi
exit 0
"#
    )
}

fn initialize_landing_store(path: &std::path::Path) {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    drop(
        runtime
            .block_on(loopflow_execution::store::open_ephemeral_store(
                &loopflow_execution::store::StorageConfig::sqlite(path.to_path_buf()),
            ))
            .unwrap(),
    );
}

fn gh_existing_pr_script(log_path: &str) -> String {
    let unarmed = support::github_merge_response(912, "fixture-head", "OPEN", "CLEAN", None);
    let armed = support::github_merge_response(912, "fixture-head", "OPEN", "CLEAN", Some("auto"));
    let queued = support::github_merge_response(
        912,
        "fixture-head",
        "OPEN",
        "CLEAN",
        Some("queued:PR_fixture"),
    );
    format!(
        r#"#!/bin/sh
auto_state="{log_path}.auto"
queue_state="{log_path}.queued"
if [ "$1" = "--version" ]; then
  exit 0
fi
echo "$@" >> "{log_path}"
if [ "$1 $2" = "pr list" ]; then
  head="$(git rev-parse HEAD)"
  echo "[{{\"url\":\"https://example.com/pr/912\",\"state\":\"OPEN\",\"isDraft\":false,\"number\":912,\"mergeCommit\":null,\"headRefOid\":\"$head\"}}]"
  exit 0
fi
if [ "$1 $2" = "api graphql" ]; then
  case "$*" in
    *dequeuePullRequest*) rm -f "$queue_state"; exit 0 ;;
  esac
  if [ -f "$queue_state" ]; then echo '{queued}';
  elif [ -f "$auto_state" ]; then echo '{armed}'; else echo '{unarmed}'; fi
  exit 0
fi
if [ "$1 $2" = "pr view" ]; then
  echo 'https://example.com/pr/912'
  exit 0
fi
if [ "$1 $2 $3 $4" = "pr merge 912 --disable-auto" ]; then
  rm -f "$auto_state"
  exit 0
fi
if [ "$1 $2" = "pr merge" ]; then
  touch "$auto_state"
  exit 0
fi
exit 0
"#
    )
}

fn gh_auto_failure_script(log_path: &str) -> String {
    let unarmed = support::github_merge_response(912, "fixture-head", "OPEN", "CLEAN", None);
    format!(
        r#"#!/bin/sh
if [ "$1" = "--version" ]; then
  exit 0
fi
echo "$@" >> "{log_path}"
if [ "$1 $2" = "pr list" ]; then
  head="$(git rev-parse HEAD)"
  echo "[{{\"url\":\"https://example.com/pr/912\",\"state\":\"OPEN\",\"isDraft\":false,\"number\":912,\"mergeCommit\":null,\"headRefOid\":\"$head\"}}]"
  exit 0
fi
if [ "$1 $2" = "api graphql" ]; then
  echo '{unarmed}'
  exit 0
fi
if [ "$1 $2" = "pr view" ]; then
  echo 'https://example.com/pr/912'
  exit 0
fi
if [ "$1 $2" = "pr merge" ]; then
  echo 'auto arm failed' >&2
  exit 1
fi
exit 0
"#
    )
}

fn agent_script() -> String {
    codex_app_server_script(r#"{"title":"generated title","body":"generated body"}"#, "")
}

#[test]
fn final_preparation_keeps_published_history_and_merges_main_only_on_conflict() {
    // (manual merge, main advanced, GitHub reports the PR conflicting)
    for (manual_merge, advance_base, conflicting) in [
        (false, false, false),
        (true, false, false),
        (false, true, false),
        (false, true, true),
        (true, true, true),
    ] {
        let home = tempfile::TempDir::new().unwrap();
        let repo = TestRepo::new();
        repo.create_branch("feature");
        repo.create_file("feature.txt", "reviewed change");
        repo.stage_all();
        repo.commit("reviewed change");
        repo.push_new_branch("feature");
        let published_head = repo.head_sha();
        if advance_base {
            repo.checkout("main");
            repo.create_file("upstream.txt", "new upstream work");
            repo.stage_all();
            repo.commit("advance main");
            repo.push();
            repo.checkout("feature");
        }
        let gh_log = home.path().join("gh.log");
        let mut script = gh_existing_pr_script(gh_log.to_str().unwrap())
            .replace("git rev-parse HEAD", "git rev-parse @{upstream}");
        if conflicting {
            script = script.replace(
                r#""mergeStateStatus":"CLEAN""#,
                r#""mergeStateStatus":"DIRTY""#,
            );
        }
        let _env = EnvGuard::with_lf_home(&[("gh", script.as_str())], home.path());
        let options = LandOptions {
            strict: true,
            commit_message: None,
            pr_title: Some("reviewed change".to_string()),
            pr_body: Some("ready".to_string()),
            agent: None,
        };
        if manual_merge {
            submit(repo.path(), &options, &NullProgress).unwrap();
        } else {
            land(repo.path(), &options, &NullProgress).unwrap();
        }
        if conflicting {
            assert_ne!(repo.head_sha(), published_head);
            assert!(
                loopflow_execution::git::is_ancestor(repo.path(), &published_head, "HEAD").unwrap()
            );
            assert_eq!(
                fs::read_to_string(repo.path().join("upstream.txt")).unwrap(),
                "new upstream work"
            );
        } else {
            // A repair or re-arm on a mergeable PR keeps the base its checks ran on.
            assert_eq!(repo.head_sha(), published_head);
            assert!(!repo.path().join("upstream.txt").exists());
        }
        assert_eq!(
            fs::read_to_string(repo.path().join("feature.txt")).unwrap(),
            "reviewed change"
        );
        let remote = Command::new("git")
            .arg("--git-dir")
            .arg(repo.bare_path())
            .args(["rev-parse", "refs/heads/feature"])
            .output()
            .unwrap();
        assert!(remote.status.success());
        assert_eq!(
            String::from_utf8_lossy(&remote.stdout).trim(),
            repo.head_sha()
        );
    }
}

#[test]
fn final_preparation_preserves_published_copy_only_for_the_same_head() {
    for (manual_merge, changed_head, body_override) in [
        (false, false, None),
        (true, false, None),
        (false, false, Some("Updated checks")),
        (false, true, None),
    ] {
        let home = tempfile::TempDir::new().unwrap();
        let repo = TestRepo::new();
        repo.create_branch("feature");
        repo.create_file("feature.txt", "reviewed change");
        repo.stage_all();
        repo.commit("reviewed change");
        repo.push_new_branch("feature");
        let published_head = repo.head_sha();
        if changed_head {
            repo.create_file("feature.txt", "new behavior");
            repo.stage_all();
            repo.commit("change the behavior");
        }
        let log_path = home.path().join("gh.log");
        let title_path = home.path().join("title");
        let body_path = home.path().join("body");
        let edit = format!(
            r#"if [ "$1 $2" = "pr edit" ]; then
  shift 2
  while [ "$#" -gt 0 ]; do
    case "$1" in
      --title) printf '%s' "$2" > '{}'; shift 2 ;;
      --body) printf '%s' "$2" > '{}'; shift 2 ;;
      *) shift ;;
    esac
  done
  exit 0
fi
"#,
            title_path.display(),
            body_path.display()
        );
        let script = gh_existing_pr_script(log_path.to_str().unwrap())
            .replace("git rev-parse HEAD", "git rev-parse @{upstream}")
            .replace(
                r#"\"state\":\"OPEN\""#,
                r#"\"state\":\"OPEN\",\"title\":\"reviewed title\",\"body\":\"Reviewed behavior. 272 tests passed.\""#,
            )
            .replace("if [ \"$1 $2\" = \"pr view\" ]; then", &format!("{edit}if [ \"$1 $2\" = \"pr view\" ]; then"));
        let provider = if changed_head {
            agent_script()
        } else {
            "#!/bin/sh\necho 'published copy needs no provider' >&2\nexit 71\n".to_string()
        };
        let _env = EnvGuard::with_home(
            &[("gh", script.as_str()), ("codex", provider.as_str())],
            Some(home.path()),
        );
        fs::create_dir_all(home.path().join(".lf")).unwrap();
        support::seed_store(&home.path().join(".lf"));
        let options = LandOptions {
            strict: true,
            commit_message: None,
            pr_title: None,
            pr_body: body_override.map(str::to_string),
            agent: Some("codex".to_string()),
        };
        let _directory = support::InDirectory::enter(repo.path());
        if manual_merge {
            submit(repo.path(), &options, &NullProgress).unwrap();
        } else {
            land(repo.path(), &options, &NullProgress).unwrap();
        }
        assert_eq!(
            fs::read_to_string(title_path).unwrap(),
            if changed_head {
                "generated title"
            } else {
                "reviewed title"
            }
        );
        assert_eq!(
            fs::read_to_string(body_path).unwrap(),
            body_override.unwrap_or(if changed_head {
                "generated body"
            } else {
                "Reviewed behavior. 272 tests passed."
            })
        );
        if !changed_head {
            assert_eq!(repo.head_sha(), published_head);
        }
    }
}

#[test]
fn land_preserves_checkpoint_history_and_pushes_the_final_tree_once() {
    let repo = TestRepo::new();
    repo.push();
    repo.create_branch("feature");
    repo.create_file("first.txt", "first");
    repo.stage_all();
    repo.commit("checkpoint: first slice");
    push_branch(&repo, "feature");
    repo.create_file("second.txt", "second");
    repo.stage_all();
    repo.commit("feature behavior");
    scratch::ensure(repo.path()).unwrap();
    repo.create_file(".lf/scratch/working.md", "Working notes");

    let push_log = repo.bare_path().join("push.log");
    let hook = repo.bare_path().join("hooks/update");
    fs::write(
        &hook,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$1\" >> '{}'\n",
            push_log.display()
        ),
    )
    .expect("write update hook");
    let mut permissions = fs::metadata(&hook).expect("hook metadata").permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&hook, permissions).expect("make hook executable");

    let gh_log = repo.bare_path().join("gh.log");
    let script = gh_land_script(gh_log.to_string_lossy().as_ref());
    let _env = EnvGuard::new(&[("gh", script.as_str()), ("open", noop_open_script())]);
    land(
        repo.path(),
        &LandOptions {
            strict: true,
            commit_message: None,
            pr_title: Some("merged change".to_string()),
            pr_body: Some("proof".to_string()),
            agent: None,
        },
        &NullProgress,
    )
    .expect("land preserved history");

    let output = |args: &[&str]| {
        let result = Command::new("git")
            .args(args)
            .current_dir(repo.path())
            .output()
            .expect("run git proof");
        assert!(result.status.success(), "git {:?} failed", args);
        String::from_utf8_lossy(&result.stdout).trim().to_string()
    };
    assert!(
        output(&["log", "--format=%s", "origin/main..HEAD"]).contains("checkpoint: first slice")
    );
    assert_eq!(
        output(&["rev-parse", "HEAD"]),
        Command::new("git")
            .arg("--git-dir")
            .arg(repo.bare_path())
            .args(["rev-parse", "refs/heads/feature"])
            .output()
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
            .expect("read remote head")
    );
    assert!(repo.path().join("first.txt").exists());
    assert!(repo.path().join("second.txt").exists());
    assert!(repo.path().join(".lf/scratch/working.md").exists());
    assert_eq!(output(&["ls-tree", "-r", "HEAD", "--", ".lf/scratch"]), "");
    assert_eq!(
        fs::read_to_string(&push_log)
            .expect("one final push receipt")
            .lines()
            .collect::<Vec<_>>(),
        vec!["refs/heads/feature"],
        "submit/land must push only the verified final head"
    );
    // GitHub owns the squash. Exercise that Git operation with the published tree.
    let final_tree = output(&["rev-parse", "HEAD^{tree}"]);
    let original_main = output(&["rev-parse", "main"]);
    output(&["checkout", "main"]);
    output(&["merge", "--squash", "feature"]);
    output(&["commit", "-m", "Squash PR"]);
    assert_eq!(
        output(&["rev-list", "--count", &format!("{original_main}..HEAD")]),
        "1"
    );
    assert_eq!(output(&["rev-parse", "HEAD^{tree}"]), final_tree);
}

#[test]
fn land_does_not_push_when_target_already_contains_the_authored_patch() {
    let repo = TestRepo::new();
    repo.create_file("shared.txt", "base\n");
    repo.stage_all();
    repo.commit("shared base");
    repo.push();
    repo.create_branch("feature");
    repo.create_file("shared.txt", "same final content\n");
    repo.stage_all();
    repo.commit("feature patch");
    push_branch(&repo, "feature");
    let remote_feature = repo.head_sha();

    repo.checkout("main");
    repo.create_file("shared.txt", "same final content\n");
    repo.stage_all();
    repo.commit("upstream equivalent patch");
    repo.push();
    repo.checkout("feature");

    let gh_log = repo.bare_path().join("gh.log");
    let script = gh_land_script(gh_log.to_string_lossy().as_ref());
    let _env = EnvGuard::new(&[("gh", script.as_str()), ("open", noop_open_script())]);
    let result = land(
        repo.path(),
        &LandOptions {
            strict: true,
            commit_message: None,
            pr_title: Some("already upstream".to_string()),
            pr_body: Some("proof".to_string()),
            agent: None,
        },
        &NullProgress,
    );

    assert!(
        matches!(result, Err(OpsError::Message(ref message)) if message.contains("no authored changes remain") && message.contains("empty")),
        "an empty final integration must fail before push: {result:?}"
    );
    assert_eq!(
        Command::new("git")
            .arg("--git-dir")
            .arg(repo.bare_path())
            .args(["rev-parse", "refs/heads/feature"])
            .output()
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
            .expect("read remote feature"),
        remote_feature,
        "the remote branch must keep its last authored head"
    );
    let gh_calls = fs::read_to_string(gh_log).unwrap_or_default();
    assert!(
        !gh_calls.contains("pr create")
            && !gh_calls.contains("pr edit")
            && !gh_calls.contains("pr ready")
            && !gh_calls.contains("pr merge"),
        "GitHub must not be mutated for an empty integration: {gh_calls}"
    );
}

#[test]
fn land_creates_missing_pr_without_an_extra_flag() {
    let home = tempfile::TempDir::new().expect("temp home");
    let _env = EnvGuard::with_home(
        &[
            ("gh", &gh_no_pr_script()),
            ("codex", &agent_script()),
            ("open", noop_open_script()),
        ],
        Some(home.path()),
    );
    let repo = TestRepo::new();
    repo.create_branch("feature");
    repo.create_file("feature.txt", "feature");
    repo.stage_all();
    repo.commit("feature work");
    push_branch(&repo, "feature");

    let result = land(
        repo.path(),
        &LandOptions {
            strict: true,
            commit_message: None,
            pr_title: Some("cached title".to_string()),
            pr_body: Some("cached body".to_string()),
            agent: None,
        },
        &NullProgress,
    );

    assert_eq!(result.unwrap().pr.number, 1);
}

#[test]
fn submit_and_land_make_no_presentation_attempt() {
    let marker_dir = tempfile::TempDir::new().expect("marker dir");
    let marker = marker_dir.path().join("present.log");
    let open_script = counting_open_script(&marker);

    // submit prepares the PR for the reviewer to merge — and presents nothing.
    let submit_repo = TestRepo::new();
    submit_repo.create_branch("feature");
    submit_repo.create_file("feature.txt", "feature");
    submit_repo.stage_all();
    submit_repo.commit("feature work");
    push_branch(&submit_repo, "feature");
    let submit_log = submit_repo.bare_path().join("gh.log");
    let submit_script = gh_land_script(submit_log.to_string_lossy().as_ref());
    {
        let _env = EnvGuard::new(&[
            ("gh", submit_script.as_str()),
            ("open", open_script.as_str()),
            ("xdg-open", open_script.as_str()),
        ]);
        submit(
            submit_repo.path(),
            &LandOptions {
                strict: true,
                commit_message: None,
                pr_title: Some("test title".to_string()),
                pr_body: Some("test body".to_string()),
                agent: None,
            },
            &NullProgress,
        )
        .expect("submit");
    }
    assert_eq!(
        presentation_attempts(&marker),
        0,
        "submit must open no review surface"
    );

    // land arms auto-merge and walks away — also presenting nothing.
    let land_repo = TestRepo::new();
    land_repo.create_branch("feature");
    land_repo.create_file("feature.txt", "feature");
    land_repo.stage_all();
    land_repo.commit("feature work");
    push_branch(&land_repo, "feature");
    let land_log = land_repo.bare_path().join("gh.log");
    let land_script = gh_land_script(land_log.to_string_lossy().as_ref());
    {
        let _env = EnvGuard::new(&[
            ("gh", land_script.as_str()),
            ("open", open_script.as_str()),
            ("xdg-open", open_script.as_str()),
        ]);
        land(
            land_repo.path(),
            &LandOptions {
                strict: true,
                commit_message: None,
                pr_title: Some("test title".to_string()),
                pr_body: Some("test body".to_string()),
                agent: None,
            },
            &NullProgress,
        )
        .expect("land");
    }
    assert_eq!(
        presentation_attempts(&marker),
        0,
        "land must open no review surface"
    );
}

#[test]
fn submit_readies_a_pr_with_an_ordinary_scratch_catalog() {
    let repo = TestRepo::new();
    repo.create_branch("feature");
    scratch::ensure(repo.path()).unwrap();
    repo.create_file("scratch/catalog.md", "Project catalog");
    repo.create_file(".lf/scratch/plan.md", "Working notes");
    repo.stage_all();
    repo.commit("feature work");
    push_branch(&repo, "feature");

    let log_path = repo.bare_path().join("gh.log");
    let script = gh_land_script(log_path.to_string_lossy().as_ref());
    let _env = EnvGuard::new(&[("gh", script.as_str()), ("open", noop_open_script())]);

    submit(
        repo.path(),
        &LandOptions {
            strict: true,
            commit_message: None,
            pr_title: Some("test title".to_string()),
            pr_body: Some("test body".to_string()),
            agent: None,
        },
        &NullProgress,
    )
    .expect("submit");

    assert_eq!(
        remote_scratch_files_at(repo.bare_path(), "feature", "scratch"),
        ["scratch/catalog.md"],
    );
    assert!(remote_scratch_files_at(repo.bare_path(), "feature", ".lf/scratch").is_empty());
    assert_eq!(
        fs::read_to_string(repo.path().join(".lf/scratch/plan.md")).unwrap(),
        "Working notes"
    );

    // submit prepares but never merges — that click belongs to the reviewer.
    let log = fs::read_to_string(&log_path).expect("read gh log");
    // Preparing a manual merge must not change the team's assignments.
    assert!(!log.contains("--add-assignee"));
    // Marks the PR ready, but does NOT arm auto-merge.
    assert!(log.contains("pr ready"));
    assert!(!log.contains("merge --auto"));
}

#[test]
fn auto_merge_follows_repository_methods_and_queue_policy() {
    for (preference, queue, expected) in [
        (None, false, "--merge"),
        (Some("rebase"), false, "--rebase"),
        (Some("squash"), false, "rejected"),
        (Some("squash"), true, "queue"),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let log = directory.path().join("gh.log");
        let mut script = gh_land_script(log.to_str().unwrap()).replace(
            "\"squashMergeAllowed\":true",
            "\"squashMergeAllowed\":false",
        );
        if queue {
            script = script.replace(
                "\"isMergeQueueEnabled\":false",
                "\"isMergeQueueEnabled\":true",
            );
        }
        // The provider accepts only its configured policy and the observed head.
        let accept = if expected == "queue" {
            r#"case "$*" in *--squash*|*--merge*|*--rebase*) exit 7 ;; esac"#.to_string()
        } else {
            format!(r#"case " $* " in *" {expected} "*) ;; *) exit 7 ;; esac"#)
        };
        script = script.replace("  touch \"$auto_state\"", &format!("  {accept}\n  case \"$*\" in *\"--match-head-commit $(git rev-parse HEAD)\"*) ;; *) exit 7 ;; esac\n  touch \"$auto_state\""));
        let _env = EnvGuard::new(&[("gh", &script)]);
        let repo = TestRepo::new();
        if let Some(preference) = preference {
            repo.create_file(".lf/config.yaml", &format!("merge_method: {preference}\n"));
            repo.stage_all();
            repo.commit("repository merge policy");
            repo.push();
        }
        repo.create_branch("feature");
        repo.create_file("feature.txt", "feature");
        repo.stage_all();
        repo.commit("feature");
        push_branch(&repo, "feature");
        let result = land(
            repo.path(),
            &LandOptions {
                strict: true,
                commit_message: None,
                pr_title: Some("Feature".into()),
                pr_body: Some("Useful work".into()),
                agent: None,
            },
            &NullProgress,
        );
        let armed = directory.path().join("gh.log.auto").exists();
        if expected == "rejected" {
            assert!(result
                .unwrap_err()
                .to_string()
                .contains("disabled on GitHub"));
            assert!(!armed);
        } else {
            result.unwrap();
            assert!(armed, "provider must accept policy {expected}");
        }
    }
}

/// Managed Task delivery is independent of the end-to-end controller. An
/// explicit submit records a user-owned merge request and stops before merge.
#[test]
fn submit_records_user_merge_for_a_managed_task() {
    let home = tempfile::TempDir::new().expect("temp home");
    let repo = TestRepo::new();
    let base = repo.head_sha();
    let branch = "jack/task-managed-submit";
    repo.create_branch(branch);
    repo.create_file("feature.txt", "feature");
    repo.stage_all();
    repo.commit("feature work");
    push_branch(&repo, branch);

    let log_path = repo.bare_path().join("gh.log");
    let script = gh_land_script(log_path.to_string_lossy().as_ref());
    let _env = EnvGuard::with_lf_home(
        &[("gh", script.as_str()), ("open", noop_open_script())],
        home.path(),
    );
    let task = register_task_with_pr(home.path(), repo.path(), branch, &base);

    submit(
        repo.path(),
        &LandOptions {
            strict: true,
            commit_message: None,
            pr_title: Some("test title".to_string()),
            pr_body: Some("test body".to_string()),
            agent: None,
        },
        &NullProgress,
    )
    .expect("managed Task submits for review");
    let runtime = tokio::runtime::Runtime::new().expect("task runtime");
    let pr = runtime
        .block_on(task.store.active_task_pr(&task.task.id))
        .expect("read active PR")
        .expect("active PR");
    let request = pr.merge_request().expect("user merge request");
    assert_eq!(request.mode, PrMergeMode::User);

    let log = fs::read_to_string(&log_path).unwrap_or_default();
    assert!(
        log.contains("pr ready") && !log.contains("--add-assignee"),
        "submit must prepare the Task PR for review: {log}"
    );
    assert!(!log.contains("merge --auto"));
}

#[test]
fn land_clears_the_durable_request_when_auto_arm_fails() {
    let home = tempfile::TempDir::new().expect("temp home");
    let repo = TestRepo::new();
    let base = repo.head_sha();
    let branch = "jack/task-auto-failure";
    repo.create_branch(branch);
    repo.create_file("feature.txt", "feature");
    repo.stage_all();
    repo.commit("feature work");
    push_branch(&repo, branch);

    let log_path = home.path().join("gh.log");
    let script = gh_auto_failure_script(log_path.to_string_lossy().as_ref());
    let _env = EnvGuard::with_lf_home(
        &[("gh", script.as_str()), ("open", noop_open_script())],
        home.path(),
    );
    let task = register_task_with_pr(home.path(), repo.path(), branch, &base);

    let result = land(
        repo.path(),
        &LandOptions {
            strict: true,
            commit_message: None,
            pr_title: Some("test title".to_string()),
            pr_body: Some("test body".to_string()),
            agent: None,
        },
        &NullProgress,
    );

    assert!(matches!(result, Err(OpsError::CommandFailed { .. })));
    let runtime = tokio::runtime::Runtime::new().expect("task runtime");
    let pr = runtime
        .block_on(task.store.active_task_pr(&task.task.id))
        .expect("read active PR")
        .expect("active PR");
    assert!(
        pr.merge_request().is_none(),
        "a failed Auto handoff must not leave GitHub as a false owner"
    );
    let log = fs::read_to_string(log_path).expect("read gh log");
    assert!(log.contains("pr merge 912 --squash --auto --match-head-commit"));
}

#[test]
fn same_head_publication_preserves_the_armed_merge_request() {
    let home = tempfile::TempDir::new().expect("temp home");
    let repo = TestRepo::new();
    let log_path = home.path().join("gh.log");
    let script = gh_existing_pr_script(log_path.to_string_lossy().as_ref());
    let _env = EnvGuard::with_lf_home(
        &[("gh", script.as_str()), ("open", noop_open_script())],
        home.path(),
    );
    let base = repo.head_sha();
    let branch = "jack/task-pr-proof";
    repo.create_branch(branch);
    repo.create_file("feature.txt", "feature");
    repo.stage_all();
    repo.commit("feature work");
    repo.push_new_branch(branch);
    let task = register_task_with_pr(home.path(), repo.path(), branch, &base);
    fs::write(format!("{}.auto", log_path.display()), "armed externally")
        .expect("seed external auto-merge state");

    land(
        repo.path(),
        &LandOptions {
            strict: true,
            commit_message: None,
            pr_title: Some("test title".to_string()),
            pr_body: Some("test body".to_string()),
            agent: None,
        },
        &NullProgress,
    )
    .expect("land as completing PR");
    let head = repo.head_sha();

    create_or_update_pr(
        repo.path(),
        &PrOptions {
            title: Some("refresh published PR".to_string()),
            body: Some("same head".to_string()),
            agent: None,
        },
        &NullProgress,
    )
    .expect("refresh same-head publication");

    let runtime = tokio::runtime::Runtime::new().expect("read task runtime");
    let preserved = runtime
        .block_on(task.store.active_task_pr(&task.task.id))
        .expect("read active PR")
        .expect("active PR");
    let copy = preserved
        .publication
        .as_ref()
        .and_then(|publication| publication.presentation.as_ref())
        .expect("refreshed reviewer copy");
    assert_eq!(copy.title, "refresh published PR");
    assert!(copy.body.starts_with("same head\n\n<!--"));
    assert!(copy.body.contains(
        "Record independent later work as Tasks and comments; complete the delivered outcome."
    ));
    assert!(!copy.body.contains("no Task settlement is requested"));
    let preserved = preserved.merge_request().expect("preserved merge request");
    assert_eq!(preserved.head_sha, head);
}

#[test]
fn repeated_identical_land_preserves_the_armed_task_request() {
    let home = tempfile::TempDir::new().expect("temp home");
    let repo = TestRepo::new();
    let log_path = home.path().join("gh.log");
    let script = gh_existing_pr_script(log_path.to_string_lossy().as_ref());
    let _env = EnvGuard::with_lf_home(
        &[("gh", script.as_str()), ("open", noop_open_script())],
        home.path(),
    );
    let base = repo.head_sha();
    let branch = "jack/replay-safe-land";
    repo.create_branch(branch);
    repo.create_file("feature.txt", "feature");
    repo.stage_all();
    repo.commit("feature work");
    repo.push_new_branch(branch);
    let task = register_task_with_pr(home.path(), repo.path(), branch, &base);
    let options = LandOptions {
        strict: true,
        commit_message: None,
        pr_title: Some("test title".to_string()),
        pr_body: Some("test body".to_string()),
        agent: None,
    };

    land(repo.path(), &options, &NullProgress).expect("first land arms the request");
    let armed_head = repo.head_sha();
    let first_log = fs::read_to_string(&log_path).expect("read first gh log");
    let first_merge_calls = first_log
        .lines()
        .filter(|line| line.starts_with("pr merge"))
        .count();

    land(repo.path(), &options, &NullProgress).expect("identical land is replay-safe");

    assert_eq!(
        repo.head_sha(),
        armed_head,
        "replay must not rewrite the head"
    );
    let pr = tokio::runtime::Runtime::new()
        .expect("task runtime")
        .block_on(task.store.active_task_pr(&task.task.id))
        .expect("read active PR")
        .expect("active PR");
    let request = pr.merge_request().expect("preserved merge request");
    assert_eq!(request.mode, PrMergeMode::Auto);
    assert_eq!(request.head_sha, armed_head);
    let replay_log = fs::read_to_string(&log_path).expect("read replay gh log");
    assert_eq!(
        replay_log
            .lines()
            .filter(|line| line.starts_with("pr merge"))
            .count(),
        first_merge_calls,
        "replay must neither disable nor arm auto-merge again:\n{replay_log}"
    );
    assert!(!replay_log.contains("--disable-auto"));
}

#[test]
fn non_task_land_preserves_the_queued_head_and_requested_copy() {
    let home = tempfile::TempDir::new().unwrap();
    let repo = TestRepo::new();
    let log_path = home.path().join("gh.log");
    let copy = format!(
        r#"if [ "$1 $2" = "pr edit" ]; then
  shift 2
  while [ "$#" -gt 0 ]; do
    case "$1" in
      --title) printf '%s' "$2" > '{}/title'; shift 2 ;;
      --body) printf '%s' "$2" > '{}/body'; shift 2 ;;
      *) shift ;;
    esac
  done
  exit 0
fi
"#,
        home.path().display(),
        home.path().display(),
    );
    let script = gh_existing_pr_script(log_path.to_string_lossy().as_ref())
        .replace("git rev-parse HEAD", "git rev-parse @{upstream}")
        .replacen(
            "if [ \"$1 $2\" = \"pr list\" ]; then",
            &format!("{copy}if [ \"$1 $2\" = \"pr list\" ]; then"),
            1,
        );
    let _env = EnvGuard::with_lf_home(&[("gh", script.as_str())], home.path());
    repo.create_branch("jack/queued-replay");
    repo.create_file("feature.txt", "feature");
    repo.stage_all();
    repo.commit("feature work");
    repo.push_new_branch("jack/queued-replay");
    let head = repo.head_sha();
    let queue = log_path.with_extension("log.queued");
    fs::write(&queue, "queued").unwrap();
    fs::write(home.path().join("title"), "existing title").unwrap();
    fs::write(home.path().join("body"), "existing body").unwrap();
    let hook = repo.bare_path().join("hooks/pre-receive");
    fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();

    let mut options = LandOptions {
        strict: true,
        commit_message: None,
        pr_title: Some("revised title".to_string()),
        pr_body: None,
        agent: None,
    };
    land(repo.path(), &options, &NullProgress).unwrap();
    assert_eq!(
        fs::read_to_string(home.path().join("title")).unwrap(),
        "revised title"
    );
    assert_eq!(
        fs::read_to_string(home.path().join("body")).unwrap(),
        "existing body"
    );

    options.pr_title = None;
    options.pr_body = Some("revised body".to_string());
    land(repo.path(), &options, &NullProgress).unwrap();
    options.pr_body = None;
    land(repo.path(), &options, &NullProgress).unwrap();
    assert_eq!(repo.head_sha(), head);
    assert!(queue.exists(), "replay must preserve queue membership");
    assert_eq!(
        fs::read_to_string(home.path().join("title")).unwrap(),
        "revised title"
    );
    assert_eq!(
        fs::read_to_string(home.path().join("body")).unwrap(),
        "revised body"
    );
}

#[test]
fn non_task_land_leaves_the_merge_queue_before_pushing_a_new_head() {
    assert_non_task_land_publishes_changed_source(true);
}

#[test]
fn non_task_land_publishes_dirty_source_instead_of_resuming_the_old_head() {
    assert_non_task_land_publishes_changed_source(false);
}

fn assert_non_task_land_publishes_changed_source(committed: bool) {
    let home = tempfile::TempDir::new().expect("temp home");
    let repo = TestRepo::new();
    let log_path = home.path().join("gh.log");
    let script = gh_existing_pr_script(log_path.to_string_lossy().as_ref())
        .replace("git rev-parse HEAD", "git rev-parse @{upstream}");
    let _env = EnvGuard::with_lf_home(
        &[("gh", script.as_str()), ("open", noop_open_script())],
        home.path(),
    );
    let branch = "jack/wave-repair";
    repo.create_branch(branch);
    repo.create_file("feature.txt", "feature");
    repo.stage_all();
    repo.commit("feature work");
    repo.push_new_branch(branch);
    repo.create_file("repair.txt", "new source after the queued head");
    if committed {
        repo.stage_all();
        repo.commit("repair the queued head");
    }
    fs::write(format!("{}.queued", log_path.display()), "queued")
        .expect("seed remote auto-merge state");
    let hook = repo.bare_path().join("hooks/pre-receive");
    fs::write(
        &hook,
        format!(
            "#!/bin/sh\nif [ -f '{}.queued' ]; then echo 'branch is queued' >&2; exit 1; fi\necho git-push >> '{}'\ncat >/dev/null\n",
            log_path.display(), log_path.display()
        ),
    )
    .expect("write remote push hook");
    let mut permissions = fs::metadata(&hook)
        .expect("read hook metadata")
        .permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&hook, permissions).expect("make push hook executable");

    land(
        repo.path(),
        &LandOptions {
            strict: committed,
            commit_message: None,
            pr_title: Some("test title".to_string()),
            pr_body: Some("test body".to_string()),
            agent: None,
        },
        &NullProgress,
    )
    .expect("non-Task land");

    assert!(!log_path.with_extension("log.queued").exists());
    let published = Command::new("git")
        .arg("--git-dir")
        .arg(repo.bare_path())
        .args(["rev-parse", &format!("refs/heads/{branch}")])
        .output()
        .unwrap();
    assert!(published.status.success());
    assert_eq!(
        String::from_utf8_lossy(&published.stdout).trim(),
        repo.head_sha()
    );
    assert!(log_path.with_extension("log.auto").exists());
    assert_eq!(
        fs::read_to_string(repo.path().join("repair.txt")).unwrap(),
        "new source after the queued head"
    );
}

#[test]
fn submit_does_not_rotate_worktree() {
    let repo = TestRepo::new();
    let log_path = repo.bare_path().join("gh.log");
    let script = gh_land_script(log_path.to_string_lossy().as_ref());
    let _env = EnvGuard::new(&[("gh", script.as_str()), ("open", noop_open_script())]);

    let worktree = repo.create_named_worktree("sub");
    fs::write(worktree.join("feature.txt"), "feature").expect("write feature file");
    let status = Command::new("git")
        .args(["add", "."])
        .current_dir(&worktree)
        .status()
        .expect("git add");
    assert!(status.success(), "git add should succeed");
    let status = Command::new("git")
        .args(["commit", "-m", "feature work"])
        .current_dir(&worktree)
        .status()
        .expect("git commit");
    assert!(status.success(), "git commit should succeed");
    push_branch(&repo, "sub");

    submit(
        &worktree,
        &LandOptions {
            strict: true,
            commit_message: None,
            pr_title: Some("test title".to_string()),
            pr_body: Some("test body".to_string()),
            agent: None,
        },
        &NullProgress,
    )
    .expect("submit from worktree");

    // The worktree stays put — no preserve, no next-item rotation.
    assert!(worktree.exists());
}

#[test]
fn nonwaiting_land_publishes_and_leaves_worktree_in_place() {
    let repo = TestRepo::new();
    let home = tempfile::tempdir().unwrap();
    let log_path = repo.bare_path().join("gh.log");
    let script = gh_land_script(log_path.to_string_lossy().as_ref());
    let _env = EnvGuard::with_lf_home(
        &[("gh", script.as_str()), ("open", noop_open_script())],
        home.path(),
    );

    let worktree = repo.create_named_worktree("land");
    let branch = "land";

    fs::write(worktree.join("feature.txt"), "feature").expect("write feature file");
    let status = Command::new("git")
        .args(["add", "."])
        .current_dir(&worktree)
        .status()
        .expect("git add");
    assert!(status.success(), "git add should succeed");
    let status = Command::new("git")
        .args(["commit", "-m", "feature work"])
        .current_dir(&worktree)
        .status()
        .expect("git commit");
    assert!(status.success(), "git commit should succeed");
    assert!(
        !remote_branch_exists(&repo, branch),
        "the test must begin before publication"
    );

    let directive_path = repo.path().join("directive.txt");
    let status = Command::new(env!("CARGO_BIN_EXE_lf"))
        .args([
            "ws",
            "land",
            "--no-wait",
            "--strict",
            "--title",
            "test title",
            "--body",
            "test body",
        ])
        .current_dir(&worktree)
        .env_remove("LF_TRACE_ID")
        .env_remove("LF_PROCESS_ID")
        .env("LOOPFLOW_DIRECTIVE_FILE", &directive_path)
        .status()
        .expect("run lf land --no-wait");
    assert!(status.success(), "lf land --no-wait should succeed");
    assert!(
        remote_branch_exists(&repo, branch),
        "lf land --no-wait should push its branch"
    );
    let gh_log = fs::read_to_string(&log_path).expect("read gh log");
    assert!(
        gh_log.lines().any(|line| line.starts_with("pr create ")),
        "lf land --no-wait should create its missing PR, got: {gh_log}"
    );

    let database = rusqlite::Connection::open(home.path().join("loopflow.db")).unwrap();
    let receipt: (String, String, Option<String>) = database.query_row(
        "SELECT w.id, w.path, w.work_id FROM pr_landings l JOIN workspaces w ON w.id=l.workspace_id
         WHERE l.pr_number=1 AND w.branch='land'",
        [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).unwrap();
    assert!(receipt.0.starts_with("ws_"));
    assert_eq!(
        std::path::Path::new(&receipt.1),
        worktree.canonicalize().unwrap()
    );
    assert!(receipt.2.is_none());

    // The wave home is permanent: arm never rotates the worktree or cds away.
    assert!(
        worktree.exists(),
        "worktree should stay in place after land"
    );
    let directive = fs::read_to_string(&directive_path).unwrap_or_default();
    assert!(
        !directive.contains("cd "),
        "land should not emit a cd directive, got: {directive}"
    );
}

#[test]
fn wt_land_after_force_push_keeps_one_pr_and_two_landing_receipts() {
    let repo = TestRepo::new();
    let home = tempfile::tempdir().unwrap();
    let script = gh_existing_pr_script(home.path().join("gh.log").to_str().unwrap());
    let _env = EnvGuard::with_lf_home(&[("gh", &script)], home.path());
    let worktree = repo.create_named_worktree("reland");
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .args(args)
            .current_dir(&worktree)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    let land = || {
        let output = run_lf_isolated(
            &worktree,
            home.path(),
            &[
                "ws",
                "land",
                "--no-wait",
                "--strict",
                "--title",
                "reland",
                "--body",
                "Exact head",
            ],
        );
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("PR #912 armed for auto-merge"));
    };
    fs::write(worktree.join("feature.txt"), "first\n").unwrap();
    git(&["add", "feature.txt"]);
    git(&["commit", "-m", "first head"]);
    git(&["push", "-u", "origin", "reland"]);
    let first_head = git(&["rev-parse", "HEAD"]);
    land();

    fs::write(worktree.join("feature.txt"), "rewritten\n").unwrap();
    git(&["commit", "-am", "rewritten head", "--amend"]);
    git(&["push", "--force-with-lease"]);
    let next_head = git(&["rev-parse", "HEAD"]);
    assert_ne!(first_head, next_head);
    land();
    land(); // Same-head retry still joins the replacement.

    let db = rusqlite::Connection::open(home.path().join("loopflow.db")).unwrap();
    let rows = db
        .prepare(
            "SELECT pr_number, requested_head_sha, generation, superseded_at IS NOT NULL, state
         FROM pr_landings ORDER BY rowid",
        )
        .unwrap()
        .query_map([], |row| {
            Ok((
                row.get::<_, u32>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, bool>(3)?,
                row.get::<_, String>(4)?,
            ))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(
        rows,
        [
            (912, first_head, 2, true, "watching".into()),
            (912, next_head, 1, false, "watching".into()),
        ]
    );
    let count: u32 = db
        .query_row(
            "SELECT count(*) FROM pull_requests WHERE github_number=912",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 1);
}

#[test]
fn wt_publish_reuses_workspace_pr_after_lost_create_reply_and_changed_head() {
    let repo = TestRepo::new();
    let home = tempfile::tempdir().unwrap();
    let state = home.path().display();
    let script = format!(
        r#"#!/bin/sh
if [ "$1" = "--version" ]; then exit 0; fi
case "$1 $2" in
 'pr create')
    echo create >> '{state}/calls'
    touch '{state}/created'
    echo 'fixture lost the create reply' >&2
    exit 1 ;;
 'pr list')
    if [ -f '{state}/created' ]; then
        head=$(git ls-remote origin refs/heads/feature | cut -f1)
        printf '[{{"url":"https://example.com/pr/7","state":"OPEN","number":7,"headRefOid":"%s","baseRefName":"main"}}]\n' "$head"
    else
        echo '[]'
    fi ;;
 'pr edit') echo "$@" >> '{state}/calls' ;;
 *) exit 1 ;;
esac
"#,
    );
    let _env = EnvGuard::with_lf_home(&[("gh", &script)], home.path());
    let worktree = repo.create_named_worktree("feature");
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .args(args)
            .current_dir(&worktree)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    };
    let commit = |name: &str| {
        fs::write(worktree.join(name), name).unwrap();
        git(&["add", name]);
        git(&["commit", "-m", name]);
    };
    let publish = |title: &str| {
        Command::new(env!("CARGO_BIN_EXE_lf"))
            .args([
                "ws",
                "publish",
                "--title",
                title,
                "--body",
                "Reviewer-facing copy",
            ])
            .current_dir(&worktree)
            .output()
            .unwrap()
    };
    commit("first.txt");
    let lost = publish("first title");
    assert!(!lost.status.success(), "{lost:?}");
    assert!(String::from_utf8_lossy(&lost.stderr).contains("fixture lost the create reply"));
    let database = rusqlite::Connection::open(home.path().join("loopflow.db")).unwrap();
    let read = || {
        database
            .query_row(
                "SELECT p.id,p.workspace_id,p.github_number,p.pr_title,p.github_head_sha
         FROM pull_requests p JOIN workspaces w ON w.id=p.workspace_id WHERE w.path=?1",
                [worktree.canonicalize().unwrap().to_string_lossy()],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<u32>>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, Option<String>>(4)?,
                    ))
                },
            )
            .unwrap()
    };
    let (reservation, workspace, number, _, _) = read();
    assert_eq!(number, None, "no provider acknowledgement was received");
    let retry = publish("retry title");
    assert!(retry.status.success(), "{retry:?}");
    assert!(String::from_utf8_lossy(&retry.stdout).contains("https://example.com/pr/7"));
    assert_eq!(read().0, reservation);
    assert_eq!(read().2, Some(7));
    commit("second.txt");
    let second = publish("new title");
    assert!(second.status.success(), "{second:?}");
    let current = read();
    assert_eq!(
        current,
        (
            reservation,
            workspace,
            Some(7),
            Some("new title".into()),
            Some(git(&["rev-parse", "HEAD"]))
        ),
    );
    let rows: u32 = database
        .query_row("SELECT count(*) FROM pull_requests", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, 1);
    let calls = fs::read_to_string(home.path().join("calls")).unwrap();
    assert_eq!(calls.lines().filter(|call| *call == "create").count(), 1);
    assert!(calls
        .lines()
        .any(|call| call.starts_with("pr edit 7 --title new title")));
}

#[test]
fn wt_delivery_refuses_two_open_prs_for_the_head() {
    let repo = TestRepo::new();
    let home = tempfile::tempdir().unwrap();
    let log = home.path().join("gh.log");
    let script = format!(
        r#"#!/bin/sh
if [ "$1" = "--version" ]; then exit 0; fi
echo "$@" >> '{}'
if [ "$1 $2" = "pr list" ]; then
    echo '[{{"url":"https://example.com/pr/17","state":"OPEN","number":17}},{{"url":"https://example.com/pr/29","state":"OPEN","number":29}}]'
    exit 0
fi
exit 1
"#,
        log.display(),
    );
    let _env = EnvGuard::with_lf_home(&[("gh", &script)], home.path());
    let worktree = repo.create_named_worktree("ambiguous");
    fs::write(
        worktree.join("authored.txt"),
        "one branch
",
    )
    .unwrap();
    for args in [&["add", "."][..], &["commit", "-m", "Authored change"][..]] {
        assert!(Command::new("git")
            .args(args)
            .current_dir(&worktree)
            .status()
            .unwrap()
            .success());
    }
    for verb in ["publish", "land"] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_lf"));
        command.args(["ws", verb, "--title", "A change", "--body", "Authored work"]);
        if verb == "land" {
            command.arg("--no-wait");
        }
        let output = command.current_dir(&worktree).output().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{verb} unexpectedly picked a PR");
        for url in ["https://example.com/pr/17", "https://example.com/pr/29"] {
            assert!(stderr.contains(url), "{verb}: {stderr}");
        }
    }
    assert!(fs::read_to_string(log)
        .unwrap()
        .lines()
        .all(|line| line.starts_with("pr list ")));
}

#[test]
fn nonwaiting_land_returns_and_lets_its_graph_finish() {
    for graph in [false, true] {
        let repo = TestRepo::new();
        let github_remote = "https://github.com/loopflowstudio/loopflow.git";
        let local_remote = repo.bare_path().to_string_lossy().to_string();
        let status = Command::new("git")
            .args([
                "config",
                &format!("url.{local_remote}.insteadOf"),
                github_remote,
            ])
            .current_dir(repo.path())
            .status()
            .unwrap();
        assert!(status.success());
        let status = Command::new("git")
            .args(["remote", "set-url", "origin", github_remote])
            .current_dir(repo.path())
            .status()
            .unwrap();
        assert!(status.success());
        let log_path = repo.bare_path().join("watched-gh.log");
        let script = gh_finite_land_script(log_path.to_string_lossy().as_ref(), false);
        let _env = EnvGuard::new(&[("gh", script.as_str()), ("open", noop_open_script())]);
        let worktree = repo.create_named_worktree("watched-land");
        fs::write(worktree.join("feature.txt"), "feature").unwrap();
        fs::create_dir_all(worktree.join(".lf")).unwrap();
        fs::write(worktree.join(".lf/config.yaml"), "agent: codex\n").unwrap();
        // A ci-fix run is an ordinary skill run, which keeps its prompt log ignored.
        fs::write(worktree.join(".gitignore"), ".lf/prompts/\n").unwrap();
        if graph {
            fs::create_dir_all(worktree.join(".lf/graphs")).unwrap();
            fs::write(
                worktree.join(".lf/graphs/repair-proof.yaml"),
                "- cmd: land --no-wait --strict --title watched-landing --body Observe-GitHub-before-returning.\n",
            )
            .unwrap();
        }
        for args in [vec!["add", "."], vec!["commit", "-m", "feature work"]] {
            let status = Command::new("git")
                .args(args)
                .current_dir(&worktree)
                .status()
                .unwrap();
            assert!(status.success());
        }

        let lf_home = repo.path().join("lf-home");
        let database = lf_home.join("loopflow.db");
        initialize_landing_store(&database);
        let command = || {
            let mut command = Command::new(env!("CARGO_BIN_EXE_lf"));
            command
                .current_dir(&worktree)
                .env_remove("LF_TRACE_ID")
                .env_remove("LF_PROCESS_ID")
                .env("LF_HOME", &lf_home);
            command
        };
        let output = if graph {
            command()
                .args(["flow", "run", "repair-proof", "--batch"])
                .output()
                .unwrap()
        } else {
            command()
                .args([
                    "land",
                    "--no-wait",
                    "--strict",
                    "--title",
                    "finite landing",
                    "--body",
                    "Arm the PR and return.",
                ])
                .output()
                .unwrap()
        };
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        if !graph {
            assert!(String::from_utf8_lossy(&output.stdout)
                .contains("No new watcher started. Run `lf land` to watch and repair CI."));
        }
        let conn = rusqlite::Connection::open(&database).unwrap();
        if graph {
            let exit_code: i64 = conn
                .query_row("SELECT exit_code FROM run_attempts", [], |row| row.get(0))
                .unwrap();
            assert_eq!(exit_code, 0);
        }
        let state: String = conn
            .query_row("SELECT state FROM pr_landings", [], |row| row.get(0))
            .unwrap();
        assert_eq!(state, "watching");
        let repairs: i64 = conn
            .query_row("SELECT COUNT(*) FROM ci_incidents", [], |row| row.get(0))
            .unwrap();
        assert_eq!(repairs, 0);
        assert!(worktree.exists());
    }
}

#[test]
fn persistent_submit_keeps_scratch_and_post_commit_edits() {
    let gh = gh_no_pr_script();
    let _env = EnvGuard::new(&[("gh", &gh)]);
    let repo = TestRepo::new();
    let persistent = repo.create_persistent_worktree("repo");
    fs::write(persistent.join("memory.md"), "accepted\n").unwrap();
    loopflow_execution::ops::commit_selected(&persistent, &["memory.md".into()], Some("Memory"))
        .unwrap();
    fs::create_dir_all(persistent.join(".lf/scratch/nested")).unwrap();
    fs::write(persistent.join(".lf/scratch/nested/plan.md"), "private\n").unwrap();
    fs::write(persistent.join("memory.md"), "next decision\n").unwrap();
    submit(
        &persistent,
        &LandOptions {
            strict: false,
            commit_message: None,
            pr_title: Some("Document memory".into()),
            pr_body: Some("Accepted decisions".into()),
            agent: None,
        },
        &NullProgress,
    )
    .unwrap();
    assert!(persistent.is_dir());
    assert_eq!(
        fs::read_to_string(persistent.join(".lf/scratch/nested/plan.md")).unwrap(),
        "private\n"
    );
    assert_eq!(
        fs::read_to_string(persistent.join("memory.md")).unwrap(),
        "next decision\n"
    );
    let committed = Command::new("git")
        .current_dir(&persistent)
        .args(["show", "HEAD:memory.md"])
        .output()
        .unwrap();
    assert_eq!(committed.stdout, b"accepted\n");
}

#[test]
fn landing_returns_repair_to_its_caller() {
    waited_landing(LandingCase::Caller);
}

#[test]
fn landing_hands_repair_to_holding_session_and_defers_behind_a_run() {
    waited_landing(LandingCase::TaskHandoff);
}

#[test]
fn landing_hands_repair_to_unbound_chat_then_recovers_on_exit() {
    waited_landing(LandingCase::ChatExit);
}

#[test]
fn waited_task_landing_completes_at_graph_end_without_another_command() {
    waited_landing(LandingCase::GraphEnd);
}

#[test]
fn waited_task_landing_reports_a_repair_run_that_opened_no_session() {
    waited_landing(LandingCase::FailedStartup);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LandingCase {
    Caller,
    TaskHandoff,
    ChatExit,
    GraphEnd,
    FailedStartup,
}

fn waited_landing(case: LandingCase) {
    use std::time::{Duration, Instant};

    let failed_startup = case == LandingCase::FailedStartup;
    let unbound = case == LandingCase::ChatExit;
    let destination = if case == LandingCase::GraphEnd {
        "end"
    } else {
        "review"
    };
    let repo = TestRepo::new();
    support::bind_task_planning(&repo);
    push_branch(&repo, "main");
    let base = repo.head_sha();
    let remote = "https://github.com/loopflowstudio/loopflow.git";
    for args in [
        vec![
            "config".into(),
            format!("url.{}.insteadOf", repo.bare_path().display()),
            remote.into(),
        ],
        vec![
            "remote".into(),
            "set-url".into(),
            "origin".into(),
            remote.into(),
        ],
    ] {
        assert!(Command::new("git")
            .args(args)
            .current_dir(repo.path())
            .status()
            .unwrap()
            .success());
    }
    let worktree = if unbound {
        repo.create_named_worktree("waited-repair")
            .canonicalize()
            .unwrap()
    } else {
        repo.create_branch("waited-repair");
        repo.path().canonicalize().unwrap()
    };
    // The graph lands, then reaches a breakpoint or its end.
    let mut graph = "- cmd: flow show deliver\n- cmd: land --strict --title waited-repair --body Repair-without-Desktop\n".to_string();
    if destination != "end" {
        graph.push_str("- breakpoint: review\n");
    }
    for (path, contents) in [
        ("feature.txt", "keep the feature"),
        (
            ".lf/config.yaml",
            "agent: codex\nautomation: {retries: 3}\nplanning:\n  provider: linear\n  team: team-task-pr-tests\n",
        ),
        (".gitignore", ".lf/prompts/\n"),
        (".lf/graphs/delivery-proof.yaml", graph.as_str()),
    ] {
        let path = worktree.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }
    for args in [
        vec!["add", "."],
        vec!["commit", "-m", "Feature and delivery fixture"],
    ] {
        assert!(Command::new("git")
            .args(args)
            .current_dir(&worktree)
            .status()
            .unwrap()
            .success());
    }
    let home = tempfile::tempdir().unwrap();
    // The repair agent works on the Task, so it starts only beside a server.
    let _server =
        loopflow_test_support::MachineServer::start(env!("CARGO_BIN_EXE_lf"), home.path());
    let proof = home.path().join("repair-proof");
    let launches = home.path().join("repair-launches");
    let gh = gh_finite_land_script(home.path().join("gh.log").to_str().unwrap(), false)
        .replace("merge-head", "$head")
        .replace("watched-land", "waited-repair");
    let gh = if case == LandingCase::Caller {
        // Publication also reads checks before the watcher resumes.
        gh.replace(
            "*LoopflowPrChecks*)",
            &format!(
                r#"*LoopflowPrChecks*)
      if [ "$(git rev-parse HEAD)" != "{}" ]; then
        head="$(git rev-parse HEAD)"
        cat <<JSON
{}
JSON
        exit 0
      fi"#,
                repo.head_sha(),
                support::github_checks_page("$head", &[("fixture-check", "SUCCESS", true)])
            ),
        )
    } else {
        gh
    };
    let repair = r#"read -r turn_start
export LF_AGENT_CALLER="$(printf '%s' "$thread_start" | python3 -c 'import json,sys; print(json.load(sys.stdin)["params"]["config"]["shell_environment_policy.set"]["LF_AGENT_CALLER"])')"
echo repair >> "$LF_TEST_REPAIR_LAUNCHES"
sleep 12
printf 'repaired feature\n' > feature.txt
git add feature.txt && git commit -m 'Repair CI failure' >/dev/null || exit 1
"$LF_TEST_BIN" land --no-wait --strict --title waited-repair --body Repair-without-Desktop >"$LF_TEST_REPAIR_PROOF.log" 2>&1 || exit 1
git rev-parse HEAD > "$LF_TEST_REPAIR_PROOF"
"#;
    let codex = codex_app_server_script(
        r#"{"status":"published","summary":"Published and armed the repaired head."}"#,
        "",
    )
    .replace("read -r turn_start\n", repair);
    let _env = EnvGuard::with_lf_home(
        &[("gh", &gh), ("codex", &codex), ("open", noop_open_script())],
        home.path(),
    );
    let launcher = home.path().join("lf-failing-repair");
    fs::write(
        &launcher,
        if failed_startup {
            // The repair's `lf` is admitted, then fails before it opens a Session.
            "#!/bin/sh\nfor arg do shift; [ \"$prev $arg\" = 'run ci-fix' ] && arg=absent-ci-fix; set -- \"$@\" \"$arg\"; prev=$arg; done\nexec \"$LF_TEST_BIN\" \"$@\"\n"
        } else {
            "#!/bin/sh\nexec \"$LF_TEST_BIN\" \"$@\"\n"
        },
    )
    .unwrap();
    fs::set_permissions(&launcher, fs::Permissions::from_mode(0o755)).unwrap();
    let fixture = (!unbound).then(|| {
        support::register_task_with_pr_in_repo(
            home.path(),
            repo.path(),
            &worktree,
            "waited-repair",
            &base,
        )
    });
    support::seed_store(home.path());
    let db = rusqlite::Connection::open(home.path().join("loopflow.db")).unwrap();
    let command = || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_lf"));
        for (name, _) in
            std::env::vars_os().filter(|(name, _)| name.to_string_lossy().starts_with("LF_"))
        {
            cmd.env_remove(name);
        }
        cmd.current_dir(&worktree)
            .env("LF_HOME", home.path())
            .env("LF_BIN", &launcher)
            .env("LF_TEST_BIN", env!("CARGO_BIN_EXE_lf"))
            .env("LF_TEST_REPAIR_PROOF", &proof)
            .env("LF_TEST_REPAIR_LAUNCHES", &launches);
        cmd
    };
    // The waiter never gives up on its own, and its run is a detached
    // process. Reap that run's process group (the Graph and its landing
    // step) when the test returns early or an assertion fails; otherwise it
    // polls the fake `gh` forever.
    struct Waiter(std::process::Child, std::path::PathBuf);
    impl Drop for Waiter {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
            let Ok(db) = rusqlite::Connection::open(&self.1) else {
                return;
            };
            let pids: Vec<i64> = db
                .prepare(
                    "SELECT pid FROM run_attempts WHERE ended_at IS NULL AND pid IS NOT NULL
                     UNION SELECT pid FROM run_steps WHERE ended_at IS NULL AND pid IS NOT NULL",
                )
                .and_then(|mut rows| rows.query_map([], |row| row.get(0))?.collect())
                .unwrap_or_default();
            for pid in pids {
                // Only a process still running this build's `lf`, never a reused pid.
                let ours = Command::new("ps")
                    .args(["-o", "args=", "-p", &pid.to_string()])
                    .output()
                    .is_ok_and(|ps| {
                        String::from_utf8_lossy(&ps.stdout).starts_with(env!("CARGO_BIN_EXE_lf"))
                    });
                if !ours {
                    continue;
                }
                let pid = pid as libc::pid_t;
                // SAFETY: kill has no memory preconditions. The pid runs this
                // build's `lf` for this home, and a run's leader heads its own group.
                unsafe {
                    libc::kill(-pid, libc::SIGKILL);
                    libc::kill(pid, libc::SIGKILL);
                }
            }
        }
    }
    let out = home.path().join("run.stdout");
    let err = home.path().join("run.stderr");
    let original_head = repo.head_sha();
    let spawn_land = |caller: Option<&str>| {
        let mut cmd = command();
        if let Some(caller) = caller {
            cmd.env("LF_AGENT_CALLER", caller);
        }
        if !unbound {
            cmd.args(["--work", "INF-123"]);
        }
        Waiter(
            cmd.args([
                "land",
                "--strict",
                "--title",
                "waited-repair",
                "--body",
                "Repair-without-Desktop",
            ])
            .stdout(fs::File::create(&out).unwrap())
            .stderr(fs::File::create(&err).unwrap())
            .spawn()
            .unwrap(),
            home.path().join("loopflow.db"),
        )
    };
    if matches!(
        case,
        LandingCase::TaskHandoff | LandingCase::ChatExit | LandingCase::Caller
    ) {
        let store =
            loopflow_execution::store::open_sqlite(&home.path().join("loopflow.db")).unwrap();
        let session = "session_waited_repair";
        store.test_session(
            session,
            &loopflow_storage::session_record::new_artifact_key(),
        );
        db.execute(
            "UPDATE agent_sessions SET cwd=?1,task_id=?2 WHERE id=?3",
            rusqlite::params![
                worktree.to_str().unwrap(),
                fixture.as_ref().map(|f| f.task.id.as_str()),
                session
            ],
        )
        .unwrap();
        let agent = loopflow_execution::process::OsProcess::read(std::process::id())
            .unwrap()
            .unwrap();
        let attachment = store
            .attach_session(
                session,
                None,
                &store.test_lf_process(),
                None,
                &loopflow_storage::sqlite::SessionCaller {
                    agent: None,
                    capture_key: None,
                },
            )
            .unwrap();
        store
            .record_agent_process_identity(session, &attachment, agent.pid, agent.started_at)
            .unwrap();
        store
            .record_session_activity(
                session,
                &attachment,
                &loopflow_storage::session::SessionActivity {
                    preview: None,
                    observed_at: time::OffsetDateTime::now_utc().unix_timestamp(),
                    open_tools: 1,
                    pending_input: 0,
                    yielded: false,
                },
            )
            .unwrap();
        let start_run = || {
            let run = store.test_graph(
                "code",
                worktree.to_str().unwrap(),
                &[("implement", None)],
                None,
            );
            db.execute(
                "UPDATE run_attempts SET pid=?2,os_started_at=?3 WHERE lf_process_id=?1",
                rusqlite::params![run, agent.pid, agent.started_at],
            )
            .unwrap();
            run
        };
        let first = (case == LandingCase::TaskHandoff).then(start_run);
        let caller = serde_json::to_string(&attachment.caller(session.into(), None)).unwrap();
        let mut land = spawn_land((case == LandingCase::Caller).then_some(&caller));
        let stderr = || fs::read_to_string(&err).unwrap();
        let wait = |condition: &dyn Fn() -> bool| {
            let deadline = Instant::now() + Duration::from_secs(35);
            while !condition() {
                assert!(Instant::now() < deadline, "{}", stderr());
                std::thread::sleep(Duration::from_millis(100));
            }
        };
        let show = |args: &[&str]| {
            let output = command().args(args).output().unwrap();
            assert!(
                output.status.success(),
                "{args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8(output.stdout).unwrap()
        };
        if unbound {
            wait(&|| stderr().contains("handed repair to Session"));
            let status = show(&["machine", "state"]);
            assert!(
                status.contains(session) && status.contains("repair handed"),
                "{status}"
            );
            assert!(!launches.exists());
            db.execute(
                "UPDATE agent_sessions SET agent_ended_at=agent_started_at WHERE id=?1",
                [session],
            )
            .unwrap();
            wait(&|| launches.exists());
            wait(&|| proof.exists());
            wait(&|| {
                db.query_row("SELECT state='merged' FROM pr_landings", [], |r| {
                    r.get::<_, bool>(0)
                })
                .unwrap()
            });
            assert!(land.0.wait().unwrap().success(), "{}", stderr());
            assert_eq!(fs::read_to_string(&launches).unwrap().lines().count(), 1);
            return;
        }
        if case == LandingCase::Caller {
            let deadline = Instant::now() + Duration::from_secs(35);
            while land.0.try_wait().unwrap().is_none() {
                assert!(!launches.exists(), "detached ci-fix started: {}", stderr());
                assert!(Instant::now() < deadline, "{}", stderr());
                std::thread::sleep(Duration::from_millis(100));
            }
            assert!(!land.0.wait().unwrap().success());
            for expected in [
                &original_head[..],
                "fixture-check",
                "Fix",
                "lf commit",
                "lf land",
            ] {
                assert!(stderr().contains(expected), "{}", stderr());
            }
            let id: String = db
                .query_row(
                    "SELECT l.id FROM pr_landings l JOIN ci_incidents i ON i.landing_id=l.id
                 JOIN steers s ON s.revision=i.identity
                 WHERE l.state='watching' AND l.generation=1 AND l.supervisor_process_id IS NULL
                   AND i.repair_session_id=?1 AND s.session_id=?1 AND s.delivery_mode='after_turn'
                   AND s.text LIKE '%`lf land` again%'",
                    [session],
                    |r| r.get(0),
                )
                .unwrap();
            fs::write(worktree.join("feature.txt"), "repaired feature\n").unwrap();
            assert!(Command::new("git")
                .current_dir(&worktree)
                .args(["commit", "-am", "Repair CI failure"])
                .status()
                .unwrap()
                .success());
            let mut resumed = spawn_land(Some(&caller));
            let repaired = repo.head_sha();
            let watching = |state: &str| {
                db.query_row(
                    "SELECT count(*)=1 AND min(id)=?1 AND min(state)=?2 AND min(generation)=1
                       AND min(observed_head_sha)=?3 FROM pr_landings",
                    [&id, state, &repaired],
                    |r| r.get::<_, bool>(0),
                )
                .unwrap()
            };
            wait(&|| watching("watching"));
            fs::write(&proof, &repaired).unwrap();
            wait(&|| watching("merged"));
            assert!(resumed.0.wait().unwrap().success(), "{}", stderr());
            assert!(db
                .query_row(
                    "SELECT retracted_at IS NOT NULL FROM steers WHERE session_id=?1",
                    [session],
                    |r| r.get::<_, bool>(0)
                )
                .unwrap());
            assert!(!launches.exists());
            return;
        }
        let first = first.unwrap();
        let fixture = fixture.as_ref().unwrap();
        let state = || {
            let machines: serde_json::Value =
                serde_json::from_str(&show(&["machine", "state", "--json"])).unwrap();
            machines["machines"][0]["reading"]["value"]["works"]
                .as_array()
                .unwrap_or_else(|| panic!("{machines}"))
                .iter()
                .find(|w| w["work_id"] == fixture.task.id.as_str())
                .unwrap()
                .clone()
        };
        let generation = || {
            db.query_row("SELECT generation FROM pr_landings", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap()
        };
        let since = || {
            db.query_row("SELECT repair_waiting_since FROM pr_landings", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap()
        };
        wait(&|| stderr().contains(first.as_str()));
        let initial = generation();
        let started = since();
        for status in [
            stderr(),
            show(&["work", "show", "INF-123"]),
            state()["sentence"].to_string(),
        ] {
            assert!(
                status.contains("repair waiting ")
                    && status.contains(" on Graph run ")
                    && status.contains(first.as_str()),
                "{status}"
            );
        }
        let end_run = |id: &str| {
            db.execute(
                "UPDATE run_attempts SET ended_at=unixepoch(),exit_code=0 WHERE lf_process_id=?1",
                [id],
            )
            .unwrap();
        };
        let second = start_run();
        end_run(first.as_str());
        wait(&|| stderr().contains(second.as_str()));
        assert_eq!(since(), started);
        assert_eq!(generation(), initial);
        assert_eq!(
            db.query_row("SELECT count(*) FROM steers", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            0
        );
        end_run(second.as_str());
        wait(&|| stderr().contains("handed repair to Session"));
        let ticks = || {
            fs::read_to_string(home.path().join("gh.log"))
                .unwrap()
                .matches("LoopflowPrChecks")
                .count()
        };
        let before = ticks();
        for i in 0..2 {
            if i == 1 {
                wait(&|| {
                    ticks() > before
                        && db
                            .query_row(
                                "SELECT supervisor_process_id IS NULL FROM pr_landings",
                                [],
                                |r| r.get::<_, bool>(0),
                            )
                            .unwrap()
                });
            }
            let work = state();
            assert!(
                work["sentence"].as_str().unwrap().contains(session),
                "{work}"
            );
            assert_eq!(
                work["workspaces"][0]["ci_incident"]["failing_checks"],
                serde_json::json!(["fixture-check"])
            );
            assert_eq!(generation(), initial);
            assert!(!launches.exists());
        }
        let deliveries: i64 = db
            .query_row(
                "SELECT count(*) FROM steers s JOIN ci_incidents i ON s.revision=i.identity
            WHERE s.session_id=?1 AND i.repair_session_id=?1 AND s.delivery_mode='after_turn'",
                [session],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(deliveries, 1);
        fs::write(worktree.join("feature.txt"), "repaired feature\n").unwrap();
        assert!(Command::new("git")
            .current_dir(&worktree)
            .args(["commit", "-am", "Repair CI failure"])
            .status()
            .unwrap()
            .success());
        let join = command()
            .env(
                "LF_AGENT_CALLER",
                serde_json::to_string(&attachment.caller(session.into(), None)).unwrap(),
            )
            .args([
                "land",
                "--no-wait",
                "--strict",
                "--title",
                "waited-repair",
                "--body",
                "Repair-without-Desktop",
            ])
            .output()
            .unwrap();
        assert!(
            join.status.success(),
            "{}",
            String::from_utf8_lossy(&join.stderr)
        );
        fs::write(&proof, repo.head_sha()).unwrap();
        wait(&|| {
            db.query_row(
                "SELECT count(*)=1 AND min(state)='merged' FROM pr_landings",
                [],
                |r| r.get::<_, bool>(0),
            )
            .unwrap()
        });
        assert!(land.0.wait().unwrap().success(), "{}", stderr());
        assert!(!launches.exists());
        return;
    }
    let fixture = fixture.unwrap();
    if failed_startup {
        let mut land = spawn_land(None);
        let deadline = Instant::now() + Duration::from_secs(75);
        while land.0.try_wait().unwrap().is_none() {
            assert!(
                Instant::now() < deadline,
                "{}",
                fs::read_to_string(&err).unwrap()
            );
            std::thread::sleep(Duration::from_millis(100));
        }
        let error = fs::read_to_string(&err).unwrap();
        assert_eq!(
            error.matches("ended without a repair").count(),
            3,
            "{error}"
        );
        assert_eq!(land.0.wait().unwrap().code(), Some(3), "{error}");
        assert!(!launches.exists());
        assert_eq!(repo.head_sha(), original_head);
        let reason: String = db.query_row(
            "SELECT blocked_reason FROM pr_landings WHERE state='blocked' AND merge_commit IS NULL",
            [], |row| row.get(0),
        ).unwrap();
        assert!(reason.contains("3 identical failures: ci-fix exited before opening a Session"));
        assert!(reason.contains("absent-ci-fix"), "{reason}");
        assert!(error.contains(&reason));
        let status = command()
            .args(["work", "show", "INF-123"])
            .output()
            .unwrap();
        let shown = String::from_utf8_lossy(&status.stdout);
        assert!(shown.contains(&reason), "{shown}");
        fs::write(&launcher, "#!/bin/sh\nexec \"$LF_TEST_BIN\" \"$@\"\n").unwrap();
    }
    // A bare run parks at review. Batch crosses the breakpoint and waits for end.
    let mut args = vec!["task", "run", "INF-123", "delivery-proof"];
    if destination == "end" {
        args.insert(0, "-b");
    }
    let mut waiter = Waiter(
        command()
            .args(&args)
            .stdout(fs::File::create(&out).unwrap())
            .stderr(fs::File::create(&err).unwrap())
            .spawn()
            .unwrap(),
        home.path().join("loopflow.db"),
    );
    let printed = |label: &str| {
        let out = fs::read_to_string(&out).unwrap();
        out.split(label)
            .nth(1)
            .and_then(|rest| rest.split_whitespace().next())
            .map(str::to_owned)
    };
    let read = || {
        let mut error = fs::read_to_string(&err).unwrap();
        if let Some(log) = printed("log:    ") {
            error.push_str(&fs::read_to_string(log).unwrap_or_default());
        }
        (fs::read_to_string(&out).unwrap(), error)
    };
    // The Graph run a bare run hands off, once it ends.
    let carrier_exit = || -> Option<i64> {
        let log = printed("log:    ")?;
        let graph = std::path::Path::new(&log)
            .file_stem()?
            .to_str()?
            .strip_prefix("graph-")?;
        db.query_row(
            "SELECT exit_code FROM run_attempts WHERE lf_process_id=?1 AND ended_at IS NOT NULL",
            [graph],
            |row| row.get(0),
        )
        .ok()
        .flatten()
    };
    let deadline = Instant::now() + Duration::from_secs(120);
    let succeeded = loop {
        if let Some(code) = carrier_exit() {
            break code == 0;
        }
        if let Some(status) = waiter.0.try_wait().unwrap() {
            if printed("running as Run ").is_none() {
                break status.success();
            }
        }
        let (output, error) = read();
        assert!(
            Instant::now() < deadline,
            "waited Task did not finish: {output}\n{error}\n{}",
            fs::read_to_string(proof.with_extension("log")).unwrap_or_default()
        );
        std::thread::sleep(Duration::from_millis(25));
    };
    let (output, error) = read();
    assert!(succeeded, "{output}\n{error}");
    assert_eq!(fs::read_to_string(&launches).unwrap().lines().count(), 1);
    let repaired_head = fs::read_to_string(&proof).unwrap();
    assert_ne!(repaired_head.trim(), original_head);
    let published = Command::new("git")
        .args(["rev-parse", "refs/heads/waited-repair"])
        .current_dir(repo.bare_path())
        .output()
        .unwrap();
    assert!(published.status.success());
    assert_eq!(
        String::from_utf8(published.stdout).unwrap().trim(),
        repaired_head.trim()
    );
    let retained: (String, String) = db
        .query_row(
            "SELECT requested_head_sha,observed_head_sha FROM pr_landings",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        retained,
        (repaired_head.trim().into(), repaired_head.trim().into())
    );
    assert!(
        format!("{output}{error}").contains("Pull request merged; Task completion can proceed"),
        "{output}{error}"
    );
    let step: String = db
        .query_row(
            "SELECT step FROM primary_runs WHERE task_id=?1",
            [fixture.task.id.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(step, destination);
    // Short of `end` the Task waits at the review breakpoint.
    let expected_state = if destination == "end" {
        "done"
    } else {
        "active"
    };
    let state = tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(fixture.store.task_state(&fixture.task.id))
        .unwrap();
    assert_eq!(
        state == loopflow_execution::durable::TaskState::Done,
        destination == "end",
        "the Graph must settle completion before returning, without a status command"
    );
    let status = command()
        .args(["work", "pane", "INF-123", "--json"])
        .output()
        .unwrap();
    assert!(
        status.status.success(),
        "{}",
        String::from_utf8_lossy(&status.stderr)
    );
    let status: serde_json::Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(
        status["execution"]["status"], expected_state,
        "only a run reaching end authorizes Task completion"
    );
    assert_eq!(support::recorded_graphs(home.path()).len(), 1);
}

#[test]
fn waited_land_retains_intent_on_interrupt_and_finishes_only_after_merge() {
    use std::time::{Duration, Instant};

    // Reap the waiting CLI even if an assertion fails; never leave an unbounded waiter.
    struct Waiter(std::process::Child);
    impl Drop for Waiter {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let repo = TestRepo::new();
    support::bind_task_planning(&repo);
    push_branch(&repo, "main");
    let base = repo.head_sha();
    let github_remote = "https://github.com/loopflowstudio/loopflow.git";
    let local_remote = repo.bare_path().to_string_lossy().to_string();
    for args in [
        vec![
            "config".to_string(),
            format!("url.{local_remote}.insteadOf"),
            github_remote.into(),
        ],
        vec![
            "remote".into(),
            "set-url".into(),
            "origin".into(),
            github_remote.into(),
        ],
    ] {
        assert!(Command::new("git")
            .args(args)
            .current_dir(repo.path())
            .status()
            .unwrap()
            .success());
    }
    let branch = "waited-land";
    let worktree = repo.create_named_worktree(branch);
    scratch::ensure(&worktree).unwrap();
    fs::write(worktree.join("feature.txt"), "retain until completion\n").unwrap();
    for args in [
        vec!["add", "."],
        vec!["commit", "-m", "Feature ready to land"],
    ] {
        assert!(Command::new("git")
            .args(args)
            .current_dir(&worktree)
            .status()
            .unwrap()
            .success());
    }
    let head = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(&worktree)
        .output()
        .unwrap();
    assert!(head.status.success());
    let head = String::from_utf8(head.stdout).unwrap().trim().to_string();
    let home = tempfile::tempdir().unwrap();
    let log_path = repo.bare_path().join("wait-gh.log");
    let merged_path = repo.bare_path().join("merged");
    let unarmed = support::github_merge_response(1, &head, "OPEN", "CLEAN", None);
    let armed = support::github_merge_response(1, &head, "OPEN", "CLEAN", Some("auto"));
    let merged = support::github_merge_response(1, &head, "MERGED", "UNKNOWN", None);
    let checks = support::github_checks_page(&head, &[("fixture-check", "SUCCESS", true)]);
    let script = format!(
        r#"#!/bin/sh
if [ "$1" = --version ]; then exit 0; fi
echo "$@" >> '{log}'
case "$1 $2" in
  'pr list')
    if [ -f '{log}.auto' ] && [ ! -f '{merged_path}' ]; then
      echo '[{{"url":"https://example.com/pr/1","state":"OPEN","isDraft":false,"number":1,"mergeCommit":null,"headRefOid":"{head}"}}]'
    else echo '[]'; fi ;;
  'pr create'|'pr view') echo 'https://example.com/pr/1' ;;
  'pr merge') touch '{log}.auto' ;;
  'api graphql')
    case "$*" in
      *LoopflowPrChecks*)
        python3 - "$LF_HOME/loopflow.db" '{log}' <<'PYTHON'
import pathlib, sqlite3, sys
with sqlite3.connect(sys.argv[1]) as db:
    for pid, in db.execute("SELECT supervisor_process_id FROM pr_landings WHERE supervisor_process_id IS NOT NULL"):
        pathlib.Path(sys.argv[2]).with_suffix("." + str(pid)).touch()
PYTHON
        echo '{checks}'
        exit 0 ;;
    esac
    if [ -f '{merged_path}' ]; then echo '{merged}';
    elif [ -f '{log}.auto' ]; then echo '{armed}';
    else echo '{unarmed}'; fi ;;
  api*)
    if [ -f '{merged_path}' ]; then
      echo '{{"merged":true,"state":"closed","draft":false,"merge_commit_sha":"{head}","merged_at":"2026-09-29T00:00:00Z","number":1,"html_url":"https://example.com/pr/1","head":{{"sha":"{head}"}}}}'
    else
      echo '{{"merged":false,"state":"open","mergeable_state":"clean","draft":false,"number":1,"html_url":"https://example.com/pr/1","head":{{"sha":"{head}"}}}}'
    fi ;;
esac
"#,
        log = log_path.display(),
        merged_path = merged_path.display(),
    );
    let _env = EnvGuard::with_lf_home(
        &[("gh", &script), ("open", noop_open_script())],
        home.path(),
    );
    let fixture =
        support::register_task_with_pr_in_repo(home.path(), repo.path(), &worktree, branch, &base);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let database = rusqlite::Connection::open(home.path().join("loopflow.db")).unwrap();
    let command = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_lf"));
        for (name, _) in
            std::env::vars_os().filter(|(name, _)| name.to_string_lossy().starts_with("LF_"))
        {
            command.env_remove(name);
        }
        command.current_dir(&worktree).env("LF_HOME", home.path());
        command
    };
    let pending = || {
        let output = command()
            .args(["work", "pane", "INF-123", "--json"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let status: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let status = &status["execution"];
        assert_eq!(status["status"], "idle", "{status}");
        assert_eq!(
            fs::read_to_string(worktree.join("feature.txt")).unwrap(),
            "retain until completion\n"
        );
    };
    let wait_args = [
        "land",
        "--strict",
        "--title",
        "Waited landing",
        "--body",
        "Completion remains separate from merge.",
    ];
    let stdout = home.path().join("wait.stdout");
    let stderr = home.path().join("wait.stderr");
    let spawn = || {
        Waiter(
            command()
                .args(wait_args)
                .stdout(fs::File::create(&stdout).unwrap())
                .stderr(fs::File::create(&stderr).unwrap())
                .spawn()
                .unwrap(),
        )
    };
    // A clean release preserves generation. Observe the fake GitHub checks
    // request for this attempt and wait for the watcher to release its claim.
    let wait_for_open = |waiter: &mut Waiter| {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !log_path.with_extension(waiter.0.id().to_string()).exists()
            || !database.query_row(
                "SELECT EXISTS(SELECT 1 FROM pr_landings WHERE state='watching' AND supervisor_process_id IS NULL)",
                [], |row| row.get::<_, bool>(0),
            ).unwrap()
        {
            assert!(
                waiter.0.try_wait().unwrap().is_none(),
                "wait exited before observing open PR: {}",
                fs::read_to_string(&stderr).unwrap()
            );
            assert!(
                Instant::now() < deadline,
                "no prepared landing observation: {}\n{}",
                fs::read_to_string(&stdout).unwrap(),
                fs::read_to_string(&stderr).unwrap()
            );
            std::thread::sleep(Duration::from_millis(25));
        }
        // Green checks and an auto-merge request are still not a merge.
        assert!(
            waiter.0.try_wait().unwrap().is_none(),
            "wait returned while PR was open: {}",
            fs::read_to_string(&stderr).unwrap()
        );
    };
    let finish = |waiter: &mut Waiter| {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(status) = waiter.0.try_wait().unwrap() {
                break status;
            }
            assert!(
                Instant::now() < deadline,
                "wait did not return: {}",
                fs::read_to_string(&stderr).unwrap()
            );
            std::thread::sleep(Duration::from_millis(25));
        }
    };

    let mut first = spawn();
    wait_for_open(&mut first);
    let request = runtime
        .block_on(fixture.store.active_task_pr(&fixture.task.id))
        .unwrap()
        .unwrap()
        .merge_request()
        .cloned()
        .unwrap();
    assert_eq!(request.mode, PrMergeMode::Auto);
    assert!(Command::new("kill")
        .args(["-INT", &first.0.id().to_string()])
        .status()
        .unwrap()
        .success());
    let interrupted = finish(&mut first);
    let interrupted_stderr = fs::read_to_string(&stderr).unwrap();
    assert_eq!(
        runtime
            .block_on(fixture.store.active_task_pr(&fixture.task.id))
            .unwrap()
            .unwrap()
            .merge_request(),
        Some(&request)
    );
    pending();

    let mut retry = spawn();
    wait_for_open(&mut retry);

    // Advance the real Git remote and then publish the authoritative GitHub fact.
    for args in [
        vec!["merge", "--ff-only", branch],
        vec!["push", "origin", "main"],
    ] {
        assert!(Command::new("git")
            .args(args)
            .current_dir(repo.path())
            .status()
            .unwrap()
            .success());
    }
    fs::write(&merged_path, &head).unwrap();
    assert!(
        finish(&mut retry).success(),
        "{}",
        fs::read_to_string(&stderr).unwrap()
    );
    assert!(fs::read_to_string(&stdout)
        .unwrap()
        .contains("merged; Task completion can proceed"));
    pending();
    let mut failures = Vec::new();
    fs::write(
        worktree.join(".lf/scratch/retained.md"),
        "keep the finishing notes",
    )
    .unwrap();
    for args in [&wait_args[..], &["land"]] {
        let output = command().args(args).output().unwrap();
        if !output.status.success() {
            failures.push(format!(
                "{args:?} exited {:?}: {}",
                output.status.code(),
                String::from_utf8_lossy(&output.stderr)
            ));
        }
        pending();
    }
    assert_eq!(
        fs::read_to_string(worktree.join(".lf/scratch/retained.md")).unwrap(),
        "keep the finishing notes"
    );
    let selected = command()
        .current_dir(repo.path())
        .args(["land", "--worktree", worktree.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        selected.status.success(),
        "{}",
        String::from_utf8_lossy(&selected.stderr)
    );
    assert!(String::from_utf8_lossy(&selected.stdout).contains("already merged"));
    // Completion starts one grace period; dirty notes survive that grace.
    let completed = command()
        .args(["task", "complete", "INF-123"])
        .output()
        .unwrap();
    assert!(
        completed.status.success(),
        "{}",
        String::from_utf8_lossy(&completed.stderr)
    );
    let read_retirement = || {
        database
            .query_row(
                "SELECT phase,due_at,reason FROM task_retirements",
                [],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<i64>>(1)?,
                        r.get::<_, Option<String>>(2)?,
                    ))
                },
            )
            .unwrap()
    };
    let (phase, due_at, _) = read_retirement();
    assert_eq!(phase, "waiting");
    assert!(due_at.unwrap() > time::OffsetDateTime::now_utc().unix_timestamp());
    assert!(worktree.join(".lf/scratch/retained.md").exists());
    assert_eq!(
        runtime
            .block_on(fixture.store.task_state(&fixture.task.id))
            .unwrap(),
        loopflow_execution::durable::TaskState::Done
    );
    for args in [&["land"][..], &["land", "--no-wait"]] {
        let output = command().args(args).output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("Task INF-123 is complete"),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
    }
    let pr = runtime
        .block_on(fixture.store.active_task_pr(&fixture.task.id))
        .unwrap()
        .unwrap();
    assert_eq!(pr.phase(), loopflow_execution::work::task::PrPhase::Merged);
    assert_eq!(
        read_retirement().1,
        due_at,
        "repeated landing must preserve the completion's deadline"
    );
    // No viewer holds the checkout: once its grace elapses a scheduled pass retires it.
    database
        .execute("UPDATE task_retirements SET due_at=unixepoch()-1", [])
        .unwrap();
    let retired = command()
        .current_dir(repo.path())
        .args(["machine", "cleanup", "INF-123"])
        .output()
        .unwrap();
    assert!(
        retired.status.success(),
        "{}",
        String::from_utf8_lossy(&retired.stderr)
    );
    assert!(
        !worktree.exists(),
        "pending retirement: {:?}",
        read_retirement()
    );
    let log = fs::read_to_string(&log_path).unwrap();
    assert_eq!(
        log.lines()
            .filter(|line| line.starts_with("pr merge "))
            .count(),
        1,
        "retry must retain the original merge request:\n{log}"
    );
    assert_eq!(
        log.lines()
            .filter(|line| line.starts_with("pr create "))
            .count(),
        1,
        "retry must retain the same PR:\n{log}"
    );
    // Check the interruption contract after recovery, so a bad exit code does
    // not hide lost intent, a removed checkout, or duplicate remote requests.
    // SIGINT uses the process-wide handler; the Graph process treats 130 as stopped.
    if interrupted.code() != Some(130) {
        failures.push(format!(
            "SIGINT exited {:?}, expected stopped (130): {interrupted_stderr}",
            interrupted.code()
        ));
    }
    if !interrupted_stderr.contains("merge intent retained") {
        failures.push("SIGINT did not report retained merge intent".into());
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn install_push_log_hook(bare: &std::path::Path, push_log: &std::path::Path) {
    let hook = bare.join("hooks/update");
    fs::write(
        &hook,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$1\" >> '{}'\n",
            push_log.display()
        ),
    )
    .expect("write update hook");
    let mut permissions = fs::metadata(&hook).expect("hook metadata").permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&hook, permissions).expect("make hook executable");
}

fn remote_scratch_files_at(bare: &std::path::Path, branch: &str, path: &str) -> Vec<String> {
    let output = Command::new("git")
        .arg("--git-dir")
        .arg(bare)
        .args([
            "ls-tree",
            "-r",
            "--name-only",
            &format!("refs/heads/{branch}"),
            path,
        ])
        .output()
        .expect("list remote scratch files");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::to_string)
        .collect()
}

fn recorded_pushes(push_log: &std::path::Path) -> Vec<String> {
    fs::read_to_string(push_log)
        .expect("read push log")
        .lines()
        .map(str::to_string)
        .collect()
}

fn run_lf_isolated(
    dir: &std::path::Path,
    home: &std::path::Path,
    args: &[&str],
) -> std::process::Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_lf"));
    for (name, _) in
        std::env::vars_os().filter(|(name, _)| name.to_string_lossy().starts_with("LF_"))
    {
        cmd.env_remove(name);
    }
    cmd.args(args)
        .current_dir(dir)
        .env("LF_HOME", home)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

#[test]
fn delivery_keeps_scratch_local_through_conflict_resolution() {
    for mode in ["submit", "land"] {
        let home = tempfile::tempdir().unwrap();
        let repo = TestRepo::new();
        repo.create_file("conflict.txt", "base\n");
        repo.create_file(".lf/config.yaml", "agent: claude\n");
        repo.create_file(".gitignore", ".lf/prompts/\n.lf/tmp/\n");
        repo.stage_all();
        repo.commit("base");
        repo.push();

        repo.create_branch("feature");
        repo.create_file("conflict.txt", "feature line\n");
        repo.stage_all();
        repo.commit("feature work");
        push_branch(&repo, "feature");

        repo.checkout("main");
        repo.create_file("conflict.txt", "main line\n");
        repo.stage_all();
        repo.commit("main work");
        repo.push();
        let target_dir = tempfile::tempdir().unwrap();
        let target = target_dir.path().join("feature");
        assert!(Command::new("git")
            .args(["worktree", "add"])
            .arg(&target)
            .arg("feature")
            .current_dir(repo.path())
            .status()
            .unwrap()
            .success());

        scratch::ensure(&target).unwrap();
        fs::write(
            target.join(".lf/scratch/plan.md"),
            "plan readable during conflict\n",
        )
        .unwrap();
        let push_log = repo.bare_path().join(format!("push-{mode}.log"));
        install_push_log_hook(repo.bare_path(), &push_log);

        let resolver = r#"#!/usr/bin/python3
import json, pathlib, subprocess, sys
if '--version' in sys.argv:
    print('fixture')
    sys.exit(0)
_ = json.loads(sys.stdin.readline())
print(json.dumps({'type': 'system', 'subtype': 'init', 'session_id': 'fixture-thread'}), flush=True)
plan = pathlib.Path('.lf/scratch/plan.md')
assert plan.is_file() and plan.read_text() == 'plan readable during conflict\n', '.lf/scratch/plan.md must remain readable during conflict resolution'
pathlib.Path('conflict.txt').write_text('feature and main\n')
pathlib.Path('.lf/scratch/notes.md').write_text('resolver scratch note\n')
subprocess.run(['git', 'add', 'conflict.txt'], check=True)
subprocess.run(['git', '-c', 'core.editor=true', 'commit', '--no-edit'], check=True, stdout=sys.stderr)
print(json.dumps({'type': 'assistant', 'message': {'content': [{'type': 'text', 'text': 'resolved'}]}}), flush=True)
print(json.dumps({'type': 'result', 'uuid': 'fixture-result', 'session_id': 'fixture-thread', 'subtype': 'success', 'is_error': False, 'result': 'resolved'}), flush=True)
for _ in sys.stdin:
    pass
"#;
        let gh_log = repo.bare_path().join(format!("gh-{mode}.log"));
        let gh = gh_land_script(gh_log.to_string_lossy().as_ref());
        let _env = EnvGuard::with_lf_home(
            &[
                ("gh", gh.as_str()),
                ("claude", resolver),
                ("open", noop_open_script()),
            ],
            home.path(),
        );

        let selector = if mode == "land" {
            "feature"
        } else {
            target.to_str().unwrap()
        };
        let mut args = vec![mode, "--worktree", selector];
        if mode == "land" {
            args.push("--no-wait");
        }
        args.extend([
            "--strict",
            "--title",
            "Resolved conflict",
            "--body",
            "Working notes stay local through conflict resolution",
        ]);
        let output = run_lf_isolated(repo.path(), home.path(), &args);
        assert!(
            output.status.success(),
            "{mode} failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            fs::read_to_string(target.join(".lf/scratch/notes.md")).unwrap(),
            "resolver scratch note\n"
        );
        assert!(
            remote_scratch_files_at(repo.bare_path(), "feature", ".lf/scratch").is_empty(),
            "{mode}: published head must omit the working notes"
        );
        let merged_conflict = Command::new("git")
            .arg("--git-dir")
            .arg(repo.bare_path())
            .args(["show", "refs/heads/feature:conflict.txt"])
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&merged_conflict.stdout),
            "feature and main\n"
        );
        assert_eq!(
            recorded_pushes(&push_log),
            vec!["refs/heads/feature"],
            "{mode}: delivery must push the clean head once"
        );
    }
}

#[test]
fn stacked_child_lands_after_recorded_parent_squash() {
    land_stacked_child_after_parent_squash(true);
}

/// The parent merged and its branch was deleted before anything recorded the
/// merge; land asks GitHub instead of fetching the deleted branch.
#[test]
fn stacked_child_lands_when_parent_merge_is_not_yet_recorded() {
    land_stacked_child_after_parent_squash(false);
}

fn land_stacked_child_after_parent_squash(parent_merge_recorded: bool) {
    let home = tempfile::tempdir().unwrap();
    let repo = TestRepo::new();
    repo.create_file(".lf/config.yaml", "agent: claude\n");
    repo.create_file(".gitignore", ".lf/prompts/\n.lf/tmp/\n");
    repo.stage_all();
    repo.commit("base");
    repo.push();
    // A GitHub-shaped origin, so lf can name the parent's PR on GitHub.
    let github = "https://github.com/fixture/repo.git";
    for args in [
        vec![
            "config".to_string(),
            format!("url.{}.insteadOf", repo.bare_path().display()),
            github.to_string(),
        ],
        vec![
            "remote".into(),
            "set-url".into(),
            "origin".into(),
            github.into(),
        ],
    ] {
        assert!(Command::new("git")
            .args(&args)
            .current_dir(repo.path())
            .status()
            .unwrap()
            .success());
    }

    let git_in = |dir: &std::path::Path, args: &[&str]| -> String {
        let output = Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    };

    let parent_path = repo.create_named_worktree("parent");
    fs::write(parent_path.join("parent.txt"), "parent work\n").unwrap();
    scratch::ensure(&parent_path).unwrap();
    fs::write(parent_path.join(".lf/scratch/plan.md"), "parent plan\n").unwrap();
    git_in(&parent_path, &["add", "."]);
    git_in(&parent_path, &["commit", "-m", "parent work"]);
    git_in(&parent_path, &["push", "-u", "origin", "parent"]);
    let parent_head = git_in(&parent_path, &["rev-parse", "HEAD"]);

    let child_dir = tempfile::tempdir().unwrap();
    let child_path = child_dir.path().join("child");
    git_in(
        repo.path(),
        &[
            "worktree",
            "add",
            "-b",
            "child",
            child_path.to_str().unwrap(),
            &parent_head,
        ],
    );
    scratch::ensure(&child_path).unwrap();
    fs::write(
        child_path.join(".lf/scratch/plan.md"),
        "child edited plan\n",
    )
    .unwrap();
    fs::write(child_path.join(".lf/scratch/child.md"), "child own note\n").unwrap();
    fs::write(child_path.join("child.txt"), "child work\n").unwrap();
    git_in(&child_path, &["add", "."]);
    git_in(&child_path, &["commit", "-m", "child work"]);
    git_in(&child_path, &["push", "-u", "origin", "child"]);

    // Parent squash-lands onto main.
    repo.create_file("parent.txt", "parent work\n");
    repo.stage_all();
    repo.commit("Squash parent");
    let target_sha = repo.head_sha();
    repo.push();
    if !parent_merge_recorded {
        git_in(repo.path(), &["push", "origin", "--delete", "parent"]);
    }

    let agent_canary = repo.bare_path().join("agent-ran");
    let failing_agent = format!(
        "#!/bin/sh\ntouch '{}'\necho 'unexpected sync-conflicts agent launch' >&2\nexit 1\n",
        agent_canary.display()
    );
    let gh_log = repo.bare_path().join("gh-stacked.log");
    let parent_merged = format!(
        r#"if [ "$1" = "api" ] && [ "$2" != "graphql" ]; then
  echo '{{"merged":true,"state":"closed","draft":false,"merge_commit_sha":"{target_sha}","merged_at":"2026-11-25T00:00:00Z","number":41,"html_url":"https://github.com/fixture/repo/pull/41","head":{{"sha":"{parent_head}"}}}}'
  exit 0
fi
"#
    );
    let gh = gh_land_script(gh_log.to_string_lossy().as_ref()).replacen(
        "#!/bin/sh\n",
        &format!("#!/bin/sh\n{parent_merged}"),
        1,
    );
    let _env = EnvGuard::with_lf_home(
        &[
            ("gh", gh.as_str()),
            ("claude", failing_agent.as_str()),
            ("open", noop_open_script()),
        ],
        home.path(),
    );

    let parent = support::register_task_with_pr_in_repo(
        home.path(),
        repo.path(),
        &parent_path,
        "parent",
        &parent_head,
    );
    let child = support::register_sibling_task(&parent, "INF-124", "child", &child_path);
    rusqlite::Connection::open(home.path().join("loopflow.db"))
        .unwrap()
        .execute(
            "UPDATE tasks SET external_issue_id=NULL WHERE id=?1",
            [child.id.as_str()],
        )
        .unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut parent_pr = parent.pr.clone();
    parent_pr.publication = Some(loopflow_execution::work::task::PrPublication {
        requested_at: parent_pr.created_at,
        presentation: None,
        github: Some(loopflow_execution::work::task::GithubPr {
            number: 41,
            url: "https://github.com/fixture/repo/pull/41".into(),
            head_sha: Some(parent_head.clone()),
        }),
        merge: None,
    });
    runtime
        .block_on(parent.store.update_task_pr(&parent_pr))
        .unwrap();
    runtime
        .block_on(
            parent
                .store
                .stack_task_placement(&child, &parent.pr.id, &parent_head),
        )
        .unwrap();
    if parent_merge_recorded {
        parent_pr.merge_commit = Some(target_sha.clone());
        runtime
            .block_on(parent.store.update_task_pr(&parent_pr))
            .unwrap();
    }

    let push_log = repo.bare_path().join("push-stacked.log");
    install_push_log_hook(repo.bare_path(), &push_log);

    let output = run_lf_isolated(
        &child_path,
        home.path(),
        &[
            "land",
            "--no-wait",
            "--strict",
            "--title",
            "Stacked child",
            "--body",
            "Integrates the squashed parent",
        ],
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "stacked land failed:\nstdout: {stdout}\nstderr: {stderr}"
    );
    assert!(
        !agent_canary.exists()
            && !stdout.contains("Launching sync agent")
            && !stderr.contains("Launching sync agent"),
        "stacked delivery must finish without launching an agent"
    );
    assert!(remote_scratch_files_at(repo.bare_path(), "child", ".lf/scratch").is_empty());
    assert_eq!(recorded_pushes(&push_log), vec!["refs/heads/child"]);
    assert_eq!(
        fs::read_to_string(child_path.join(".lf/scratch/plan.md")).unwrap(),
        "child edited plan\n"
    );
    assert_eq!(
        fs::read_to_string(child_path.join(".lf/scratch/child.md")).unwrap(),
        "child own note\n"
    );
    let updated_child = runtime
        .block_on(parent.store.get_task(&child.id))
        .unwrap()
        .unwrap();
    assert_eq!(updated_child.base_commit, target_sha);
    assert_eq!(updated_child.parent_pr_id, None);
}
