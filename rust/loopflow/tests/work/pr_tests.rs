use crate::test_linear_input::SeedLinear;
use crate::test_support as support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

use loopflow_execution::durable::{TaskState, WorkStatus};
use loopflow_execution::engine::{Error, ErrorCode};
use loopflow_execution::ops::task::{
    reconcile_checkout_pr, reconcile_task_pr, task_complete, task_snapshot, task_status,
    TaskCompletion,
};
use loopflow_execution::ops::{
    commit_workflow, current_pr, CommitOptions, CommitPush, NullProgress, OpsError, PrOptions,
};
use loopflow_execution::work::task::{
    GithubObservation, GithubObservationResult, GithubPr, Observation, PrMergeMode, PrMergeRequest,
    PrPhase, PrPresentation, PrPublication, TaskEventKind,
};
use loopflow_test_support::TestRepo;
use support::{
    codex_app_server_script, counting_open_script, presentation_attempts, register_task_with_pr,
    EnvGuard,
};

// These acquisition fixtures run inside the library. Pin its test-only process
// ledger to the same disposable Machine as Session captures and Work.
fn create_or_update_pr(
    repo: &std::path::Path,
    options: &PrOptions,
    progress: &impl loopflow_execution::ops::Progress,
) -> Result<loopflow_execution::ops::Published, OpsError> {
    let home = std::env::var_os("LF_HOME").expect("fixture selects a disposable Machine");
    loopflow_execution::journal::with_test_ledger(
        std::path::PathBuf::from(home).join("loopflow.db"),
        || loopflow_execution::ops::create_or_update_pr(repo, options, progress),
    )
}

fn write_gh_script(pr_list: &str, pr_diff: Option<&str>) -> String {
    let diff = pr_diff.unwrap_or("");
    format!(
        "#!/bin/sh\ncase \"$1 $2\" in\n  'pr list')\n    cat <<'JSON'\n{pr_list}\nJSON\n    exit 0;;\n  'pr diff') echo '{diff}'; exit 0;;\n  'pr create') echo 'https://example.com/pr/1'; exit 0;;\n  'pr edit') exit 0;;\n  'pr ready') exit 0;;\n  'pr view') echo 'OPEN'; exit 0;;\nesac\nexit 0\n"
    )
}

fn draft_pr_script(state: &std::path::Path) -> String {
    r#"#!/bin/sh
state='@STATE@'
case "$1 $2" in
  'pr list')
    if [ ! -f "$state" ]; then echo '[]'; exit 0; fi
    draft=false
    if [ "$(cat "$state")" = draft ]; then draft=true; fi
    printf '[{"url":"https://example.com/pr/1","number":1,"state":"OPEN","isDraft":%s,"headRefOid":"%s"}]\n' "$draft" "$(git rev-parse HEAD)"
    ;;
  'pr create')
    while [ "$#" -gt 0 ]; do
      case "$1" in
        --body) shift; printf '%s' "$1" > "$state.body" ;;
      esac
      shift
    done
    printf open > "$state"
    echo 'https://example.com/pr/1'
    ;;
  'pr edit')
    while [ "$#" -gt 0 ]; do
      if [ "$1" = --body ]; then shift; printf '%s' "$1" > "$state.body"; fi
      shift
    done
    ;;
  'pr ready')
    if [ "$3" = --undo ]; then printf draft > "$state"; exit 0; fi
    if [ -f "$state.fail-ready" ]; then echo 'promotion failed' >&2; exit 1; fi
    printf open > "$state"
    ;;
esac
exit 0
"#
    .replace("@STATE@", state.to_str().unwrap())
}

#[test]
fn task_delivery_works_on_an_ordinary_branch_without_registration() {
    let home = tempfile::tempdir().unwrap();
    let state = home.path().join("pr-state");
    let gh = draft_pr_script(&state);
    let marker = home.path().join("present.log");
    let open = counting_open_script(&marker);
    let _env = EnvGuard::with_lf_home(
        &[("gh", &gh), ("open", &open), ("xdg-open", &open)],
        home.path(),
    );
    let repo = TestRepo::new();
    repo.create_branch("ordinary");
    repo.create_file("feature.txt", "local work");
    let before = repo.head_sha();
    let run = |args: &[&str]| {
        let output = Command::new(loopflow_test_support::lf_binary())
            .env_clear()
            .env("HOME", home.path())
            .env("LF_HOME", home.path())
            .env("PATH", std::env::var_os("PATH").unwrap())
            .args(args)
            .current_dir(repo.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    };
    run(&["commit", "--no-push", "-m", "Record local work"]);
    let committed = repo.head_sha();
    assert_ne!(before, committed);
    assert!(!state.exists(), "commit published a PR");
    let remote = Command::new("git")
        .args(["ls-remote", "origin", "refs/heads/ordinary"])
        .current_dir(repo.path())
        .output()
        .unwrap();
    assert!(remote.status.success());
    assert!(remote.stdout.is_empty(), "commit pushed the branch");
    run(&["sync", "--plan"]);
    assert_eq!(repo.head_sha(), committed);
    let worktrees: serde_json::Value =
        serde_json::from_slice(&run(&["wt", "ls", "--json"])).unwrap();
    assert_eq!(worktrees["workspaces"], serde_json::json!([]));
    let receipt = String::from_utf8(run(&[
        "publish",
        "--title",
        "Ordinary branch",
        "--body",
        "No Task required.",
    ]))
    .unwrap();
    assert_eq!(fs::read_to_string(&state).unwrap(), "open");
    assert_eq!(
        receipt.lines().last(),
        Some("created #1 open https://example.com/pr/1")
    );
    assert_eq!(presentation_attempts(&marker), 0);
    let updated: serde_json::Value = serde_json::from_slice(&run(&[
        "publish",
        "--json",
        "--title",
        "Ordinary branch",
        "--body",
        "No Task required.",
    ]))
    .expect("publish --json prints only JSON on stdout");
    assert_eq!(updated["created"], false);
    let remote = Command::new("git")
        .args(["ls-remote", "origin", "refs/heads/ordinary"])
        .current_dir(repo.path())
        .output()
        .unwrap();
    assert!(remote.status.success());
    assert!(String::from_utf8_lossy(&remote.stdout).starts_with(&repo.head_sha()));
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let store = loopflow_execution::store::open_ephemeral_store(
            &loopflow_execution::store::StorageConfig::sqlite(home.path().join("loopflow.db")),
        )
        .await
        .unwrap();
        assert!(store.list_tasks(None).await.unwrap().is_empty());
    });
}

#[test]
fn failed_draft_promotion_stays_draft_and_can_retry() {
    let home = tempfile::TempDir::new().unwrap();
    let state = home.path().join("pr-state");
    let failure = state.with_extension("fail-ready");
    let gh = draft_pr_script(&state);
    let _env = EnvGuard::with_lf_home(&[("gh", &gh)], home.path());
    let repo = TestRepo::new();
    let base = repo.head_sha();
    create_changed_branch(&repo, "feature");
    let task = register_task_with_pr(home.path(), repo.path(), "feature", &base);
    let options = PrOptions {
        title: Some("Ready work".to_string()),
        body: Some("Current work.".to_string()),
        agent: None,
    };
    create_or_update_pr(repo.path(), &options, &NullProgress).unwrap();
    let published_body = fs::read_to_string(state.with_extension("body")).unwrap();
    let draft = Command::new("gh")
        .args(["pr", "ready", "--undo"])
        .current_dir(repo.path())
        .status()
        .unwrap();
    assert!(draft.success());
    assert_eq!(current_pr(repo.path()).unwrap().unwrap().state, "draft");
    fs::write(&failure, "fail").unwrap();
    assert!(create_or_update_pr(repo.path(), &options, &NullProgress).is_err());
    assert_eq!(current_pr(repo.path()).unwrap().unwrap().state, "draft");
    assert_eq!(
        fs::read_to_string(state.with_extension("body")).unwrap(),
        published_body
    );
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let retained = runtime
        .block_on(task.store.active_task_pr(&task.task.id))
        .unwrap()
        .unwrap();
    assert_eq!(
        retained.publication.unwrap().presentation.unwrap().body,
        published_body
    );

    fs::remove_file(failure).unwrap();
    create_or_update_pr(repo.path(), &options, &NullProgress).unwrap();
    assert_eq!(current_pr(repo.path()).unwrap().unwrap().state, "open");
    let ready_body = fs::read_to_string(state.with_extension("body")).unwrap();
    assert!(ready_body.contains("published for review"));
    let pr = runtime
        .block_on(task.store.active_task_pr(&task.task.id))
        .unwrap()
        .unwrap();
    assert_eq!(
        pr.publication.unwrap().presentation.unwrap().body,
        ready_body
    );
}

fn noop_script() -> &'static str {
    "#!/bin/sh\nexit 0\n"
}

#[test]
fn existing_draft_without_local_publication_retains_identity_when_promotion_fails() {
    let home = tempfile::TempDir::new().unwrap();
    let state = home.path().join("pr-state");
    let failure = state.with_extension("fail-ready");
    let gh = draft_pr_script(&state);
    let _env = EnvGuard::with_lf_home(&[("gh", &gh)], home.path());
    let repo = TestRepo::new();
    let base = repo.head_sha();
    create_changed_branch(&repo, "feature");
    let task = register_task_with_pr(home.path(), repo.path(), "feature", &base);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let options = PrOptions {
        title: Some("Adopt existing work".into()),
        body: Some("Current work.".into()),
        agent: None,
    };
    fs::write(&state, "draft").unwrap();
    fs::write(&failure, "fail").unwrap();

    let error = create_or_update_pr(repo.path(), &options, &NullProgress).unwrap_err();
    assert!(error.to_string().contains("promotion failed"), "{error}");
    let retained = runtime
        .block_on(task.store.active_task_pr(&task.task.id))
        .unwrap()
        .unwrap()
        .publication
        .unwrap();
    assert_eq!(retained.github.unwrap().number, 1);
    assert!(retained.presentation.is_none());
    assert!(retained.merge.is_none());
    assert_eq!(current_pr(repo.path()).unwrap().unwrap().state, "draft");

    fs::remove_file(failure).unwrap();
    create_or_update_pr(repo.path(), &options, &NullProgress).unwrap();
    assert_eq!(current_pr(repo.path()).unwrap().unwrap().state, "open");
    let published = runtime
        .block_on(task.store.active_task_pr(&task.task.id))
        .unwrap()
        .unwrap()
        .publication
        .unwrap();
    assert_eq!(published.github.unwrap().number, 1);
    assert!(published
        .presentation
        .unwrap()
        .body
        .contains("published for review"));
    assert!(published.merge.is_none());
}

fn reviewer_copy(head_sha: &str) -> PrPresentation {
    PrPresentation {
        title: "Ship it".to_string(),
        body: "Reviewer context".to_string(),
        head_sha: head_sha.to_string(),
    }
}

fn agent_script() -> String {
    codex_app_server_script(r#"{"title":"generated title","body":"generated body"}"#, "")
}

fn mutating_agent_script() -> String {
    codex_app_server_script(
        r#"{"title":"generated title","body":"generated body"}"#,
        "printf 'provider mutation\\n' > provider.txt\ngit add provider.txt\ngit commit -m 'provider mutation' >/dev/null",
    )
}

fn codex_script(output: &str) -> String {
    codex_app_server_script(output, "")
}

fn write_gh_script_reject_base(expected_reject: &str) -> String {
    format!(
        "#!/bin/sh\ncase \"$1 $2\" in\n  'pr list')\n    echo '[]'; exit 0;;\n  'pr diff') exit 1;;\n  'pr create')\n    base=\"\"\n    while [ \"$#\" -gt 0 ]; do\n      if [ \"$1\" = \"--base\" ]; then\n        shift\n        base=\"$1\"\n      fi\n      shift\n    done\n    if [ \"$base\" = \"{expected_reject}\" ]; then\n      echo \"base branch matches head\" >&2\n      exit 1\n    fi\n    echo 'https://example.com/pr/1'\n    exit 0;;\n  'pr edit') exit 0;;\n  'pr ready') exit 0;;\n  'pr view') echo 'OPEN'; exit 0;;\nesac\nexit 0\n"
    )
}

fn gh_create_failure_script() -> &'static str {
    r#"#!/bin/sh
if [ "$1" = "--version" ]; then
  exit 0
fi
if [ "$1 $2" = "pr list" ]; then
  echo '[]'
  exit 0
fi
if [ "$1 $2" = "pr create" ]; then
  echo 'GitHub is unavailable' >&2
  exit 1
fi
exit 0
"#
}

fn gh_merged_pr_script() -> &'static str {
    r#"#!/bin/sh
if [ "$1" = "--version" ]; then
  exit 0
fi
if [ "$1" = "api" ]; then
  head=$(git rev-parse HEAD)
  printf '{"merged":true,"state":"closed","draft":false,"merge_commit_sha":"merge-912","merged_at":"2026-07-21T19:00:00Z","number":912,"html_url":"https://example.com/pr/912","head":{"sha":"%s"}}\n' "$head"
  exit 0
fi
exit 0
"#
}

fn gh_merged_pr_without_time_script(log_path: &str) -> String {
    r#"#!/bin/sh
if [ "$1" = "--version" ]; then
  exit 0
fi
echo "$@" >> "__LOG_PATH__"
if [ "$1" = "api" ]; then
  head=$(git rev-parse HEAD)
  printf '{"merged":true,"state":"closed","draft":false,"merge_commit_sha":"merge-912","number":912,"html_url":"https://example.com/pr/912","head":{"sha":"%s"}}\n' "$head"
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
exit 0
"#
    .replace("__LOG_PATH__", log_path)
}

fn gh_changed_head_script(log_path: &str) -> String {
    let armed = support::github_merge_response(912, "fixture-head", "OPEN", "CLEAN", Some("auto"));
    format!(
        r#"#!/bin/sh
echo "$@" >> "{log_path}"
if [ "$1" = "--version" ]; then
  exit 0
fi
if [ "$1 $2" = "api graphql" ]; then
  echo '{armed}'
  exit 0
fi
if [ "$1" = "api" ]; then
  echo '{{"merged":false,"state":"open","draft":false,"merge_commit_sha":null,"number":912,"html_url":"https://example.com/pr/912","head":{{"sha":"new-head"}}}}'
  exit 0
fi
if [ "$1 $2 $3 $4" = "pr merge 912 --disable-auto" ]; then
  exit 0
fi
exit 0
"#
    )
}

fn gh_open_auto_script(log_path: &str) -> String {
    let armed = support::github_merge_response(912, "fixture-head", "OPEN", "CLEAN", Some("auto"));
    format!(
        r#"#!/bin/sh
echo "$@" >> "{log_path}"
if [ "$1" = "--version" ]; then
  exit 0
fi
if [ "$1 $2" = "api graphql" ]; then
  echo '{armed}'
  exit 0
fi
if [ "$1" = "api" ]; then
  head="$(git rev-parse HEAD)"
  printf '{{"merged":false,"state":"open","draft":false,"merge_commit_sha":null,"number":912,"html_url":"https://example.com/pr/912","head":{{"sha":"%s"}}}}\n' "$head"
  exit 0
fi
if [ "$1 $2 $3 $4" = "pr merge 912 --disable-auto" ]; then
  exit 0
fi
exit 0
"#
    )
}

fn push_branch(repo: &TestRepo, name: &str) {
    let _ = Command::new("git")
        .args(["push", "-u", "origin", name])
        .current_dir(repo.path())
        .status();
}

fn create_changed_branch(repo: &TestRepo, name: &str) {
    repo.create_branch(name);
    repo.create_file("feature.txt", name);
    repo.stage_all();
    repo.commit("feature work");
}

fn point_origin_at_github(repo: &TestRepo) {
    let status = Command::new("git")
        .current_dir(repo.path())
        .args([
            "remote",
            "set-url",
            "origin",
            "https://github.com/loopflowstudio/loopflow.git",
        ])
        .status()
        .expect("set GitHub origin");
    assert!(status.success());
}

#[test]
fn task_snapshot_reads_its_current_parent_project() {
    let home = tempfile::TempDir::new().expect("temp home");
    let _env = EnvGuard::with_lf_home(&[], home.path());
    let repo = TestRepo::new();
    let base = repo.head_sha();
    let branch = "jack/task-pr-proof";
    repo.create_branch(branch);
    let task = register_task_with_pr(home.path(), repo.path(), branch, &base);
    let runtime = tokio::runtime::Runtime::new().expect("task runtime");
    let scope = repo.path().canonicalize().unwrap().display().to_string();
    let mut observation: crate::test_linear_input::IssueFixture =
        loopflow_test_support::retained_task_input(&task.database, &scope, &task.task.identifier);
    let project = observation.project.as_mut().unwrap();
    project.slug = "current-project".into();
    project.revision = Some("2026-10-05T12:00:00Z".into());
    let project_id = project.id.clone();
    runtime
        .block_on(task.store.seed_issue(&scope, "linear", observation, None))
        .unwrap();

    let snapshot =
        task_snapshot(&task.task, crate::lf::navigation::command_merges).expect("snapshot Task");

    assert_eq!(snapshot.project.as_deref(), Some("current-project"));
    assert_eq!(snapshot.external_project_id, Some(project_id));
    assert_eq!(snapshot.tracker_synced_at, task.task.tracker_synced_at);
}

#[test]
fn pr_create_calls_gh() {
    let gh_script = write_gh_script("[]", None);
    let home = tempfile::TempDir::new().expect("temp home");
    let _env = EnvGuard::with_home(
        &[
            ("gh", gh_script.as_str()),
            ("open", noop_script()),
            ("codex", &agent_script()),
        ],
        Some(home.path()),
    );
    let repo = TestRepo::new();
    create_changed_branch(&repo, "feature");
    push_branch(&repo, "feature");

    let result = create_or_update_pr(
        repo.path(),
        &PrOptions {
            title: Some("test title".to_string()),
            body: Some("test body".to_string()),
            agent: None,
        },
        &NullProgress,
    )
    .expect("pr");

    assert!(result.created);
    assert_eq!(result.url, "https://example.com/pr/1");
}

#[test]
fn publish_makes_no_presentation_attempt() {
    let gh_script = write_gh_script("[]", None);
    let marker_dir = tempfile::TempDir::new().expect("marker dir");
    let marker = marker_dir.path().join("present.log");
    let open_script = counting_open_script(&marker);
    let home = tempfile::TempDir::new().expect("temp home");
    let _env = EnvGuard::with_home(
        &[
            ("gh", gh_script.as_str()),
            ("open", open_script.as_str()),
            ("xdg-open", open_script.as_str()),
            ("codex", &agent_script()),
        ],
        Some(home.path()),
    );
    let repo = TestRepo::new();
    create_changed_branch(&repo, "feature");
    push_branch(&repo, "feature");

    let result = create_or_update_pr(
        repo.path(),
        &PrOptions {
            title: Some("test title".to_string()),
            body: Some("test body".to_string()),
            agent: None,
        },
        &NullProgress,
    )
    .expect("pr");

    assert!(result.created);
    assert_eq!(
        presentation_attempts(&marker),
        0,
        "publication must not open any review surface"
    );
}

#[test]
fn publication_refuses_if_copy_generation_changes_the_pushed_head() {
    let gh_script = write_gh_script("[]", None);
    let _env = EnvGuard::new(&[
        ("gh", gh_script.as_str()),
        ("codex", &mutating_agent_script()),
    ]);
    let repo = TestRepo::new();
    repo.create_branch("feature");
    repo.create_file("feature.txt", "feature");
    repo.stage_all();
    repo.commit("feature work");
    push_branch(&repo, "feature");
    let pushed_head = repo.head_sha();

    let result = create_or_update_pr(
        repo.path(),
        &PrOptions {
            title: None,
            body: None,
            agent: None,
        },
        &NullProgress,
    );

    assert!(
        matches!(result, Err(OpsError::Message(ref message)) if message.contains("changed the published branch/HEAD")),
        "a generated message cannot invalidate the pushed head: {result:?}"
    );
    let remote_head = Command::new("git")
        .arg("--git-dir")
        .arg(repo.bare_path())
        .args(["rev-parse", "refs/heads/feature"])
        .output()
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
        .expect("read remote feature");
    assert_eq!(remote_head, pushed_head);
}

#[test]
fn github_failure_leaves_publication_intent_observable() {
    let home = tempfile::TempDir::new().expect("temp home");
    let _env = EnvGuard::with_lf_home(
        &[("gh", gh_create_failure_script()), ("open", noop_script())],
        home.path(),
    );
    let repo = TestRepo::new();
    let base = repo.head_sha();
    let branch = "jack/task-pr-proof";
    repo.create_branch(branch);
    repo.create_file("proof.txt", "publication intent\n");
    repo.stage_all();
    repo.commit("add publication proof");
    repo.push_new_branch(branch);
    let task = register_task_with_pr(home.path(), repo.path(), branch, &base);

    let result = create_or_update_pr(
        repo.path(),
        &PrOptions {
            title: Some("Persist publication first".to_string()),
            body: Some("The GitHub call will fail.".to_string()),
            agent: None,
        },
        &NullProgress,
    );
    assert!(result.is_err());

    let runtime = tokio::runtime::Runtime::new().expect("read task runtime");
    let pr = runtime
        .block_on(task.store.active_task_pr(&task.task.id))
        .expect("read active PR")
        .expect("active PR");
    assert_eq!(pr.phase(), PrPhase::Publishing);
    let publication = pr.publication.expect("durable publication request");
    assert!(
        publication.presentation.is_none(),
        "failed publication cannot confirm reviewer copy"
    );
    assert!(publication.github.is_none());
    assert!(publication.merge.is_none());
}

#[test]
fn configured_feature_generation_adds_task_intent_and_lifecycle_to_pr_copy() {
    let home = tempfile::TempDir::new().expect("temp home");
    let gh = write_gh_script("[]", None);
    let agent = codex_script(
        r###"{"title":"Understand what merging this PR will do","body":"Reviewers can see what work remains without reconstructing Task state.\n\n## What changes\n\nPublication adds durable Task context.\n\n## Evaluate\n\nSuggested check: inspect the Task link and merge consequence."}"###,
    );
    let _env = EnvGuard::with_lf_home(
        &[("gh", gh.as_str()), ("codex", agent.as_str())],
        home.path(),
    );
    let repo = TestRepo::new();
    let base = repo.head_sha();
    let branch = "jack/task-copy-proof";
    repo.create_branch(branch);
    repo.create_file("proof.txt", "configured generation\n");
    repo.stage_all();
    repo.commit("add configured generation proof");
    repo.push_new_branch(branch);
    let task = register_task_with_pr(home.path(), repo.path(), branch, &base);

    create_or_update_pr(
        repo.path(),
        &PrOptions {
            title: None,
            body: None,
            agent: Some("codex".to_string()),
        },
        &NullProgress,
    )
    .expect("generate and publish Task PR copy");

    let runtime = tokio::runtime::Runtime::new().expect("read task runtime");
    let pr = runtime
        .block_on(task.store.active_task_pr(&task.task.id))
        .expect("read active PR")
        .expect("active PR");
    let presentation = pr
        .publication
        .as_ref()
        .and_then(|publication| publication.presentation.as_ref())
        .expect("generated Task PR copy");
    assert_eq!(
        presentation.title,
        "Understand what merging this PR will do"
    );
    assert_eq!(
        presentation.body,
        "Reviewers can see what work remains without reconstructing Task state.\n\n\
<!-- loopflow:task-pr-context:start -->\n\
> [!NOTE]\n\
> **Task:** [Prove Task PR transitions · INF-123](https://linear.app/loopflow/issue/INF-123/prove-task-pr-transitions)\n\
> **PR lifecycle:** The pull request is published for review; no Task settlement is requested.\n\
<!-- loopflow:task-pr-context:end -->\n\n\
## What changes\n\n\
Publication adds durable Task context.\n\n\
## Evaluate\n\n\
Suggested check: inspect the Task link and merge consequence."
    );
}

#[test]
fn task_pr_generation_does_not_require_a_controller() {
    let home = tempfile::TempDir::new().expect("temp home");
    let gh = write_gh_script("[]", None);
    let agent = codex_script(
        r###"{"title":"generated title","body":"## Evaluate\n\nRun the configured fix proof."}"###,
    );
    let _env = EnvGuard::with_lf_home(
        &[("gh", gh.as_str()), ("codex", agent.as_str())],
        home.path(),
    );
    let repo = TestRepo::new();
    let base = repo.head_sha();
    let branch = "jack/task-fix-copy-proof";
    repo.create_branch(branch);
    repo.create_file("proof.txt", "configured fix generation\n");
    repo.stage_all();
    repo.commit("add configured fix generation proof");
    repo.push_new_branch(branch);
    let registered = register_task_with_pr(home.path(), repo.path(), branch, &base);
    let runtime = tokio::runtime::Runtime::new().expect("update Task runtime");

    create_or_update_pr(
        repo.path(),
        &PrOptions {
            title: None,
            body: None,
            agent: Some("codex".to_string()),
        },
        &NullProgress,
    )
    .expect("generate and publish fix Task PR copy");

    let pr = runtime
        .block_on(registered.store.active_task_pr(&registered.task.id))
        .expect("read active PR")
        .expect("active PR");
    let presentation = pr
        .publication
        .as_ref()
        .and_then(|publication| publication.presentation.as_ref())
        .expect("generated fix Task PR copy");
    assert_eq!(presentation.title, "generated title");
    assert!(!presentation.body.contains("Task cycle:"));
    assert!(presentation.body.contains(
        "> **PR lifecycle:** The pull request is published for review; no Task settlement is requested."
    ));
}

#[test]
fn task_pr_missing_cached_linear_url_refuses_before_remote_mutation() {
    let markers = tempfile::TempDir::new().expect("markers");
    let github_marker = markers.path().join("github");
    let gh = format!(
        "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then exit 0; fi\nprintf called > '{}'\nexit 1\n",
        github_marker.display()
    );
    let home = tempfile::TempDir::new().expect("temp home");
    let _env = EnvGuard::with_lf_home(&[("gh", gh.as_str())], home.path());
    let repo = TestRepo::new();
    let base = repo.head_sha();
    let branch = "jack/task-pr-proof";
    repo.create_branch(branch);
    repo.create_file("proof.txt", "identity preflight\n");
    repo.stage_all();
    repo.commit("add identity proof");
    let remote_head_before = repo.head_sha();
    push_branch(&repo, branch);
    let task = register_task_with_pr(home.path(), repo.path(), branch, &base);
    let runtime = tokio::runtime::Runtime::new().expect("task runtime");
    let scope = repo.path().canonicalize().unwrap().display().to_string();
    let mut observation: crate::test_linear_input::IssueFixture =
        loopflow_test_support::retained_task_input(&task.database, &scope, &task.task.identifier);
    observation.item.url = None;
    observation.item.revision = Some("2026-09-30T00:00:00Z".into());
    runtime
        .block_on(task.store.seed_issue(&scope, "linear", observation, None))
        .unwrap();

    let result = create_or_update_pr(
        repo.path(),
        &PrOptions {
            title: Some("Reviewer context".to_string()),
            body: Some("Proof".to_string()),
            agent: None,
        },
        &NullProgress,
    );

    assert!(
        matches!(result, Err(OpsError::Message(ref message)) if message.contains("no valid provider URL") && message.contains("lf work link sync")),
        "missing provider identity should be actionable: {result:?}"
    );
    assert!(!github_marker.exists(), "GitHub must not mutate");
    let remote_branch = Command::new("git")
        .arg("--git-dir")
        .arg(repo.bare_path())
        .args(["rev-parse", "--verify", &format!("refs/heads/{branch}")])
        .output()
        .expect("inspect remote branch");
    assert!(
        remote_branch.status.success(),
        "Task branch must remain remote"
    );
    assert_eq!(
        String::from_utf8_lossy(&remote_branch.stdout).trim(),
        remote_head_before,
        "identity refusal must not mutate the remote Task branch"
    );
}

#[test]
fn manual_merge_observation_preserves_the_task_and_sole_pr() {
    let home = tempfile::TempDir::new().expect("temp home");
    let gh_log = home.path().join("gh.log");
    let gh = gh_merged_pr_without_time_script(gh_log.to_string_lossy().as_ref());
    let _env = EnvGuard::with_lf_home(&[("gh", gh.as_str())], home.path());
    let repo = TestRepo::new();
    let base = repo.head_sha();
    let branch = "jack/task-pr-proof";
    repo.create_branch(branch);
    push_branch(&repo, branch);
    point_origin_at_github(&repo);
    let task = register_task_with_pr(home.path(), repo.path(), branch, &base);
    let mut pr = task.pr.clone();
    pr.publication = Some(PrPublication {
        requested_at: time::OffsetDateTime::now_utc(),
        presentation: None,
        github: Some(GithubPr {
            number: 912,
            url: "https://example.com/pr/912".to_string(),
            head_sha: None,
        }),
        merge: None,
    });
    let runtime = tokio::runtime::Runtime::new().expect("task runtime");
    runtime
        .block_on(task.store.update_task_pr(&pr))
        .expect("mark PR as published");

    reconcile_checkout_pr(repo.path())
        .expect("read PR from GitHub")
        .expect("registered checkout PR");
    let persisted_task = task_status(
        repo.path(),
        Some("INF-123"),
        crate::lf::navigation::command_merges,
    )
    .expect("reconcile Task PR")
    .execution
    .expect("execution");
    assert!(!persisted_task.status.is_terminal());
    assert!(
        matches!(persisted_task.observation, Observation::NotRequired),
        "status must not repeat merge reconciliation: {persisted_task:?}"
    );
    let cached_task = task_status(
        repo.path(),
        Some("INF-123"),
        crate::lf::navigation::command_merges,
    )
    .expect("reuse partial merge-time observation")
    .execution
    .expect("execution");
    assert!(
        matches!(cached_task.observation, Observation::NotRequired),
        "partial timing evidence must not degrade Task correctness: {cached_task:?}"
    );

    let prs = runtime
        .block_on(task.store.task_prs(&task.task.id))
        .expect("read Task PRs");
    assert_eq!(prs.len(), 1);
    assert_eq!(prs[0].phase(), PrPhase::Merged);
    let publication = prs[0].publication.as_ref().expect("adopted publication");
    assert_eq!(publication.github.as_ref().map(|pr| pr.number), Some(912));
    let work = runtime
        .block_on(
            task.store
                .work_for_child(&loopflow_execution::child::ChildRef::Task(
                    task.task.id.clone(),
                )),
        )
        .expect("resolve reconciled Task Work");
    assert!(!matches!(
        runtime.block_on(task.store.work_status(&work)).unwrap(),
        WorkStatus::Done
    ));
}

#[test]
fn changed_head_revokes_auto_merge_and_clears_the_stale_request() {
    let home = tempfile::TempDir::new().expect("temp home");
    let log_path = home.path().join("gh.log");
    let script = gh_changed_head_script(log_path.to_string_lossy().as_ref());
    let _env = EnvGuard::with_lf_home(&[("gh", script.as_str())], home.path());
    let repo = TestRepo::new();
    let base = repo.head_sha();
    let branch = "jack/task-pr-proof";
    repo.create_branch(branch);
    point_origin_at_github(&repo);
    let task = register_task_with_pr(home.path(), repo.path(), branch, &base);
    let now = time::OffsetDateTime::now_utc();
    let mut pr = task.pr.clone();
    pr.publication = Some(PrPublication {
        requested_at: now,
        presentation: Some(reviewer_copy("old-head")),
        github: Some(GithubPr {
            number: 912,
            url: "https://example.com/pr/912".to_string(),
            head_sha: Some("old-head".to_string()),
        }),
        merge: Some(PrMergeRequest {
            mode: PrMergeMode::Auto,
            requested_at: now,
            head_sha: "old-head".to_string(),
        }),
    });
    let runtime = tokio::runtime::Runtime::new().expect("task runtime");
    runtime
        .block_on(task.store.update_task_pr(&pr))
        .expect("store auto-merge request");

    reconcile_checkout_pr(repo.path())
        .expect("read PR from GitHub")
        .expect("registered checkout PR");
    task_status(
        repo.path(),
        Some("INF-123"),
        crate::lf::navigation::command_merges,
    )
    .expect("reconcile changed head")
    .execution
    .expect("execution");

    let persisted = runtime
        .block_on(task.store.active_task_pr(&task.task.id))
        .expect("read active PR")
        .expect("active PR");
    assert_eq!(persisted.head_sha(), Some("new-head"));
    assert!(persisted.merge_request().is_none());
    let log = std::fs::read_to_string(log_path).expect("read gh log");
    assert!(log.contains("pr merge 912 --disable-auto"));
}

#[test]
fn pushed_task_commit_revokes_auto_before_exposing_the_new_head() {
    let home = tempfile::TempDir::new().expect("temp home");
    let log_path = home.path().join("push.log");
    let script = gh_open_auto_script(log_path.to_string_lossy().as_ref());
    let _env = EnvGuard::with_lf_home(&[("gh", script.as_str())], home.path());
    let repo = TestRepo::new();
    let base = repo.head_sha();
    let branch = "jack/task-commit-push";
    repo.create_branch(branch);
    repo.create_file("feature.txt", "first head");
    repo.stage_all();
    repo.commit("first head");
    push_branch(&repo, branch);
    let task = register_task_with_pr(home.path(), repo.path(), branch, &base);
    let now = time::OffsetDateTime::now_utc();
    let mut pr = task.pr.clone();
    pr.publication = Some(PrPublication {
        requested_at: now,
        presentation: Some(reviewer_copy(&repo.head_sha())),
        github: Some(GithubPr {
            number: 912,
            url: "https://example.com/pr/912".to_string(),
            head_sha: Some(repo.head_sha()),
        }),
        merge: Some(PrMergeRequest {
            mode: PrMergeMode::Auto,
            requested_at: now,
            head_sha: repo.head_sha(),
        }),
    });
    let runtime = tokio::runtime::Runtime::new().expect("task runtime");
    runtime
        .block_on(task.store.update_task_pr(&pr))
        .expect("store Auto request");

    let hook = repo.bare_path().join("hooks/pre-receive");
    fs::write(
        &hook,
        format!(
            "#!/bin/sh\necho git-push >> '{}'\ncat >/dev/null\n",
            log_path.display()
        ),
    )
    .expect("write push hook");
    let mut permissions = fs::metadata(&hook).expect("hook metadata").permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&hook, permissions).expect("make hook executable");

    repo.create_file("follow-up.txt", "new head");
    commit_workflow(
        repo.path(),
        &CommitOptions {
            add: true,
            push: CommitPush::Always,
            message: Some("new Task head"),
            ..CommitOptions::for_task("commit")
        },
        &NullProgress,
    )
    .expect("commit and push new head");

    let persisted = runtime
        .block_on(task.store.active_task_pr(&task.task.id))
        .expect("read active PR")
        .expect("active PR");
    assert!(persisted.merge_request().is_none());
    let log = fs::read_to_string(log_path).expect("read operation log");
    let disable = log
        .find("pr merge 912 --disable-auto")
        .expect("Auto is revoked");
    let push = log.find("git-push").expect("new head is pushed");
    assert!(disable < push, "Auto must be revoked before push:\n{log}");
}

fn warm_open_pr(home: &std::path::Path, repo: &TestRepo) -> support::RegisteredTask {
    let base = repo.head_sha();
    let branch = "jack/task-pr-proof";
    repo.create_branch(branch);
    point_origin_at_github(repo);
    let mut task = register_task_with_pr(home, repo.path(), branch, &base);
    let head = repo.head_sha();
    let now = time::OffsetDateTime::now_utc();
    let pr = &mut task.pr;
    pr.publication = Some(PrPublication {
        requested_at: now,
        presentation: Some(reviewer_copy(&head)),
        github: Some(GithubPr {
            number: 912,
            url: "https://example.com/pr/912".to_string(),
            head_sha: Some(head.clone()),
        }),
        merge: Some(PrMergeRequest {
            mode: PrMergeMode::User,
            requested_at: now,
            head_sha: head,
        }),
    });
    pr.github_observation = Some(GithubObservation {
        checked_at: now,
        result: GithubObservationResult::Fresh,
    });
    task.store.sqlite.update_task_pr(pr).unwrap();
    task
}

#[test]
fn task_complete_reports_the_open_pr_before_asking_about_children() {
    let home = tempfile::tempdir().unwrap();
    let gh = gh_open_auto_script(home.path().join("gh.log").to_str().unwrap());
    let _env = EnvGuard::with_lf_home(&[("gh", &gh)], home.path());
    let repo = TestRepo::new();
    let task = warm_open_pr(home.path(), &repo);
    task.store.sqlite.seed_open_child(&task.task, "INF-124");

    let output = Command::new(loopflow_test_support::lf_binary())
        .current_dir(repo.path())
        .args(["work", "complete", "INF-123"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert_eq!(
        stderr.trim(),
        "Error: PR #912 has not merged; merge it or abandon the Task"
    );
    assert!(task
        .store
        .sqlite
        .task_completion_pending(&task.task.id)
        .unwrap()
        .is_none());
}

#[test]
fn task_complete_keeps_parent_and_children_open_when_github_is_unavailable() {
    let home = tempfile::tempdir().unwrap();
    let gh = r#"#!/bin/sh
if [ "$1" = "--version" ]; then exit 0; fi
echo 'GitHub is unavailable' >&2
exit 1
"#;
    let _env = EnvGuard::with_lf_home(&[("gh", gh)], home.path());
    let repo = TestRepo::new();
    let task = warm_open_pr(home.path(), &repo);
    task.store.sqlite.seed_open_child(&task.task, "INF-124");

    let refusal = task_complete(repo.path(), "INF-123", None, None).unwrap_err();
    let error = Error::written(&refusal.into());
    assert_eq!(error.code, ErrorCode::Conflict);
    assert_eq!(error.data, None);
    assert!(
        error.to_string().contains("GitHub is unavailable"),
        "{error}"
    );
    let store = &task.store.sqlite;
    assert!(!store.task_state(&task.task.id).unwrap().is_terminal());
    assert_eq!(store.open_task_child_count(&task.task.id).unwrap(), 1);
    assert!(store
        .task_completion_pending(&task.task.id)
        .unwrap()
        .is_none());
}

#[test]
fn task_complete_refreshes_a_parent_pr_before_asking_about_children() {
    let home = tempfile::tempdir().unwrap();
    let _env = EnvGuard::with_lf_home(&[("gh", gh_merged_pr_script())], home.path());
    let repo = TestRepo::new();
    let task = warm_open_pr(home.path(), &repo);
    let store = &task.store.sqlite;
    let child = store.seed_open_child(&task.task, "INF-124");
    let preview = || {
        store
            .completion_preview(
                std::slice::from_ref(&task.task.id),
                loopflow_model::contract::WorkEnding::Complete,
            )
            .unwrap()
    };
    assert!(preview().parents.is_empty());

    let refusal = task_complete(repo.path(), "INF-123", None, None).unwrap_err();
    let error = Error::written(&refusal.into());
    assert_eq!(error.code, ErrorCode::Conflict);
    assert_eq!(
        error.data,
        Some(serde_json::json!({"reason": "open_children"}))
    );
    assert_eq!(
        store
            .active_task_pr(&task.task.id)
            .unwrap()
            .unwrap()
            .phase(),
        PrPhase::Merged
    );
    let refreshed = preview();
    assert_eq!(refreshed.parents[0].work.id, task.task.id);
    assert_eq!(refreshed.descendants, [child]);
}

#[test]
fn task_complete_observes_a_manual_merge_despite_a_warm_open_pr_cache() {
    let home = tempfile::TempDir::new().expect("temp home");
    let _env = EnvGuard::with_lf_home(&[("gh", gh_merged_pr_script())], home.path());
    let repo = TestRepo::new();
    let task = warm_open_pr(home.path(), &repo);
    let store = &task.store.sqlite;
    let before = task_status(
        repo.path(),
        Some("INF-123"),
        crate::lf::navigation::command_merges,
    )
    .expect("read cached Task status")
    .execution
    .expect("execution");
    assert!(!before.status.is_terminal());
    assert_eq!(
        store
            .active_task_pr(&task.task.id)
            .unwrap()
            .unwrap()
            .phase(),
        PrPhase::Open
    );

    let output = Command::new(loopflow_test_support::lf_binary())
        .current_dir(repo.path())
        .args(["work", "complete", "INF-123", "--json"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let receipt: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(receipt.get("pending"), Some(&serde_json::Value::Null));
    assert_eq!(store.task_state(&task.task.id).unwrap(), TaskState::Done);
    let prs = store.task_prs(&task.task.id).expect("read completing PR");
    assert_eq!(prs.len(), 1);
    assert_eq!(prs[0].phase(), PrPhase::Merged);
}

fn queued_open_pr(home: &std::path::Path, repo: &TestRepo) -> support::RegisteredTask {
    let task = warm_open_pr(home, repo);
    task.store
        .sqlite
        .request_task_completion(&task.task.id, None)
        .unwrap()
        .unwrap();
    task
}

fn close_pr(task: &mut support::RegisteredTask) {
    task.pr.abandoned_at = Some(time::OffsetDateTime::now_utc() - time::Duration::minutes(5));
    task.store.sqlite.settle_task_pr(&task.pr).unwrap();
}

#[test]
fn task_complete_completes_a_closed_pr_that_reopened_and_merged() {
    let home = tempfile::tempdir().unwrap();
    let _env = EnvGuard::with_lf_home(&[("gh", gh_merged_pr_script())], home.path());
    let repo = TestRepo::new();
    let mut task = warm_open_pr(home.path(), &repo);
    close_pr(&mut task);
    repo.create_file("revision", "after reopening");
    repo.stage_all();
    repo.commit("Revise the reopened PR");

    let output = Command::new(loopflow_test_support::lf_binary())
        .current_dir(repo.path())
        .args(["work", "complete", "INF-123", "--json"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let store = &task.store.sqlite;
    let id = &task.task.id;
    assert_eq!(store.task_state(id).unwrap(), TaskState::Done);
    let pr = store.active_task_pr(id).unwrap().unwrap();
    assert_eq!(pr.id, task.pr.id);
    assert_eq!(pr.phase(), PrPhase::Merged);
    assert_eq!(pr.abandoned_at, None);
    assert_eq!(pr.github().unwrap().head_sha, Some(repo.head_sha()));
    assert_eq!(pr.merge_commit.as_deref(), Some("merge-912"));
    let (number, _, detail) = store.landed_pr(None, None, id.as_str()).unwrap().unwrap();
    assert_eq!(number, 912);
    assert!(detail.merged_at.is_some());
    let events = store.task_events_after(id, 0).unwrap();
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

#[test]
fn task_complete_refreshes_a_still_closed_pr_without_changing_the_closure_time() {
    let home = tempfile::tempdir().unwrap();
    let closed = r#"#!/bin/sh
if [ "$1" = "api" ]; then
  echo '{"merged":false,"state":"closed","number":912,"html_url":"https://github.com/pr/912","head":{"sha":"revised"}}'
fi
"#;
    let _env = EnvGuard::with_lf_home(&[("gh", closed)], home.path());
    let repo = TestRepo::new();
    let mut task = warm_open_pr(home.path(), &repo);
    close_pr(&mut task);
    let store = &task.store.sqlite;
    let id = &task.task.id;
    let before = store.active_task_pr(id).unwrap().unwrap();
    let error = task_complete(repo.path(), "INF-123", None, None).unwrap_err();
    assert!(
        error.to_string().contains("closed without merging"),
        "{error}"
    );
    let after = store.active_task_pr(id).unwrap().unwrap();
    assert_eq!(after.abandoned_at, before.abandoned_at);
    assert_eq!(after.github().unwrap().url, "https://github.com/pr/912");
    assert_eq!(after.github().unwrap().head_sha.as_deref(), Some("revised"));
}

#[test]
fn checkout_observes_a_manual_merge_and_settles_queued_completion() {
    let home = tempfile::tempdir().unwrap();
    let _env = EnvGuard::with_lf_home(&[("gh", gh_merged_pr_script())], home.path());
    let repo = TestRepo::new();
    let task = queued_open_pr(home.path(), &repo);
    let store = &task.store.sqlite;
    let id = &task.task.id;

    let (observed, pr, state) = reconcile_checkout_pr(repo.path()).unwrap().unwrap();
    assert!(matches!(observed.observation, Observation::Fresh { .. }));
    assert_eq!(pr.phase(), PrPhase::Merged);
    assert_eq!(state, TaskState::Done);
    assert_eq!(store.task_completion_pending(id).unwrap(), None);
    assert!(store.task_retirement(id).unwrap().is_some());

    let output = Command::new(loopflow_test_support::lf_binary())
        .current_dir(repo.path())
        .arg("land")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let message = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        message.contains("Pull request already merged. Task INF-123 is complete."),
        "{message}"
    );
}

#[test]
fn task_complete_settles_a_queued_manual_merge_once() {
    let home = tempfile::tempdir().unwrap();
    let _env = EnvGuard::with_lf_home(&[("gh", gh_merged_pr_script())], home.path());
    let repo = TestRepo::new();
    let task = queued_open_pr(home.path(), &repo);
    assert_queued_completion_once(&repo, &task);
}

#[test]
fn task_complete_settles_a_queued_reopened_merge_once() {
    let home = tempfile::tempdir().unwrap();
    let _env = EnvGuard::with_lf_home(&[("gh", gh_merged_pr_script())], home.path());
    let repo = TestRepo::new();
    let mut task = queued_open_pr(home.path(), &repo);
    close_pr(&mut task);
    assert_queued_completion_once(&repo, &task);
}

fn assert_queued_completion_once(repo: &TestRepo, task: &support::RegisteredTask) {
    let store = &task.store.sqlite;
    let id = &task.task.id;

    let receipt = task_complete(repo.path(), "INF-123", None, None).unwrap();
    assert!(matches!(receipt, TaskCompletion::Done { .. }));
    let events = store.task_events_after(id, 0).unwrap();
    let completed = events
        .iter()
        .filter(|event| matches!(event.kind, TaskEventKind::Completed { .. }));
    assert_eq!(completed.count(), 1);
    assert_eq!(store.task_completion_pending(id).unwrap(), None);
}

#[test]
fn stacked_parent_observation_retries_a_failed_completion_on_the_saved_merge() {
    let home = tempfile::tempdir().unwrap();
    let _env = EnvGuard::with_lf_home(&[("gh", gh_merged_pr_script())], home.path());
    let repo = TestRepo::new();
    let mut task = queued_open_pr(home.path(), &repo);
    let shared = std::sync::Arc::new(task.store);
    let store = &shared.sqlite;
    task.pr.github_observation = None;
    store.update_task_pr(&task.pr).unwrap();
    let id = task.task.id.clone();
    let db = rusqlite::Connection::open(home.path().join("loopflow.db")).unwrap();
    db.execute_batch("CREATE TRIGGER reject_completion BEFORE UPDATE OF planning_state ON tasks
        WHEN NEW.planning_state='completed' BEGIN SELECT RAISE(ABORT, 'completion unavailable'); END;").unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut observe = || {
        runtime
            .block_on(reconcile_task_pr(&shared, &mut task.task))
            .unwrap()
            .unwrap()
    };
    assert_eq!(observe().phase(), PrPhase::Merged);
    let saved = store.active_task_pr(&id).unwrap().unwrap();
    assert_eq!(saved.phase(), PrPhase::Merged);
    let (_, error) = store.task_completion_pending(&id).unwrap().unwrap();
    assert!(error.unwrap().contains("completion unavailable"));

    db.execute_batch("DROP TRIGGER reject_completion").unwrap();
    assert_eq!(observe(), saved);
    assert_eq!(store.task_completion_pending(&id).unwrap(), None);
    assert_eq!(store.task_state(&id).unwrap(), TaskState::Done);
}

#[test]
fn observed_auto_merge_waits_for_an_explicit_completion_request() {
    let home = tempfile::TempDir::new().expect("temp home");
    let _env = EnvGuard::with_lf_home(&[("gh", gh_merged_pr_script())], home.path());
    let repo = TestRepo::new();
    let base = repo.head_sha();
    let branch = "jack/task-pr-proof";
    repo.create_branch(branch);
    point_origin_at_github(&repo);
    let task = register_task_with_pr(home.path(), repo.path(), branch, &base);
    let head = repo.head_sha();
    let now = time::OffsetDateTime::now_utc();
    let mut pr = task.pr.clone();
    pr.publication = Some(PrPublication {
        requested_at: now,
        presentation: Some(reviewer_copy(&head)),
        github: Some(GithubPr {
            number: 912,
            url: "https://example.com/pr/912".to_string(),
            head_sha: Some(head.clone()),
        }),
        merge: Some(PrMergeRequest {
            mode: PrMergeMode::Auto,
            requested_at: now,
            head_sha: head,
        }),
    });
    let runtime = tokio::runtime::Runtime::new().expect("task runtime");
    runtime
        .block_on(task.store.update_task_pr(&pr))
        .expect("mark PR as completing");

    reconcile_checkout_pr(repo.path())
        .expect("read PR from GitHub")
        .expect("registered checkout PR");
    let persisted_task = task_status(
        repo.path(),
        Some("INF-123"),
        crate::lf::navigation::command_merges,
    )
    .expect("reconcile watched PR merge")
    .execution
    .expect("execution");
    assert!(!persisted_task.status.is_terminal());
    let prs = runtime
        .block_on(task.store.task_prs(&task.task.id))
        .expect("read completing PR");
    assert_eq!(prs[0].phase(), PrPhase::Merged);
}

#[test]
fn repeated_status_of_merged_task_never_completes_work() {
    let home = tempfile::TempDir::new().expect("temp home");
    let _env = EnvGuard::with_lf_home(&[("gh", gh_merged_pr_script())], home.path());
    let repo = TestRepo::new();
    let base = repo.head_sha();
    let branch = "jack/task-pr-proof";
    repo.create_branch(branch);
    point_origin_at_github(&repo);
    let task = register_task_with_pr(home.path(), repo.path(), branch, &base);
    let head = repo.head_sha();
    let now = time::OffsetDateTime::now_utc();
    let mut pr = task.pr.clone();
    pr.publication = Some(PrPublication {
        requested_at: now,
        presentation: Some(reviewer_copy(&head)),
        github: Some(GithubPr {
            number: 912,
            url: "https://example.com/pr/912".to_string(),
            head_sha: Some(head.clone()),
        }),
        merge: Some(PrMergeRequest {
            mode: PrMergeMode::User,
            requested_at: now,
            head_sha: head,
        }),
    });
    let runtime = tokio::runtime::Runtime::new().expect("task runtime");
    runtime
        .block_on(task.store.update_task_pr(&pr))
        .expect("mark PR as completing");

    let first = task_status(
        repo.path(),
        Some("INF-123"),
        crate::lf::navigation::command_merges,
    )
    .expect("first merged-PR status")
    .execution
    .expect("execution");
    assert!(!first.status.is_terminal());
    let first_events = runtime
        .block_on(task.store.task_events_after(&task.task.id, 0))
        .expect("read first Task events");
    let conn =
        rusqlite::Connection::open(home.path().join("loopflow.db")).expect("open test registry");
    let moves = || -> Option<String> {
        conn.query_row(
            "SELECT json_object('step',step,'run',lf_process_id,'at',updated_at) FROM primary_runs WHERE task_id=?1",
            [task.task.id.as_str()],
            |row| row.get(0),
        )
        .ok()
    };
    let first_moves = moves();
    let second = task_status(
        repo.path(),
        Some("INF-123"),
        crate::lf::navigation::command_merges,
    )
    .expect("repeated merged-PR status")
    .execution
    .expect("execution");
    let second_moves = moves();
    let second_events = runtime
        .block_on(task.store.task_events_after(&task.task.id, 0))
        .expect("reread Task events");

    assert!(!second.status.is_terminal());
    assert_eq!(
        second_moves, first_moves,
        "status must not move the Task on its graph"
    );
    assert_eq!(
        second_events, first_events,
        "completion must be recorded once"
    );
    let completion_count = second_events
        .iter()
        .filter(|event| matches!(event.kind, TaskEventKind::Completed { .. }))
        .count();
    assert_eq!(completion_count, 0);
}

#[test]
fn task_complete_queues_an_open_leaf_and_reports_it_on_show() {
    let home = tempfile::TempDir::new().expect("temp home");
    let gh_script = r#"#!/bin/sh
if [ "$1" = "api" ]; then
    printf '{"merged":false,"state":"open","draft":false,"merge_commit_sha":null,"number":912,"html_url":"https://example.com/pr/912","head":{"sha":"%s"}}\n' "$(git rev-parse HEAD)"
fi
"#;
    let _env = EnvGuard::with_lf_home(&[("gh", gh_script)], home.path());
    let repo = TestRepo::new();
    let base = repo.head_sha();
    let branch = "jack/task-pr-proof";
    repo.create_branch(branch);
    repo.create_file("notes.md", "unpublished\n");
    repo.stage_all();
    repo.commit("Unpublished work");
    point_origin_at_github(&repo);
    let task = register_task_with_pr(home.path(), repo.path(), branch, &base);

    let runtime = tokio::runtime::Runtime::new().expect("read runtime");
    let mut pr = task.pr.clone();
    pr.publication = Some(PrPublication {
        requested_at: time::OffsetDateTime::now_utc(),
        presentation: None,
        github: Some(GithubPr {
            number: 912,
            url: "https://example.com/pr/912".into(),
            head_sha: Some(repo.head_sha()),
        }),
        merge: None,
    });
    runtime.block_on(task.store.update_task_pr(&pr)).unwrap();

    let work = |args: &[&str]| {
        let output = Command::new(loopflow_test_support::lf_binary())
            .current_dir(repo.path())
            .arg("work")
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let sentence = "Completes when PR #912 merges";
    let reply = format!("INF-123: {sentence}");
    assert_eq!(work(&["complete", "INF-123"]).trim(), reply);
    let store = &task.store.sqlite;
    let pending = store
        .task_completion_pending(&task.task.id)
        .unwrap()
        .unwrap();
    assert_eq!(pending.1, None);

    let json = work(&["complete", "INF-123", "--json"]);
    let receipt: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(receipt["pending"], reply);
    assert_eq!(receipt["children"], serde_json::json!([]));
    assert!(receipt["completed_at"].is_null());
    assert_eq!(
        store.task_completion_pending(&task.task.id).unwrap(),
        Some(pending)
    );
    let completion = format!("  completion: {sentence}");
    for (command, field) in [("show", "execution"), ("status", "runtime")] {
        let json = work(&[command, "INF-123", "--json"]);
        let detail: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(
            detail[field]["completion"],
            serde_json::json!({
                "status": "waiting",
                "word": "Completes on merge",
                "sentence": sentence,
            })
        );
        let status = work(&[command, "INF-123"]);
        assert!(status.lines().any(|line| line == completion), "{status}");
        assert_eq!(status.matches(sentence).count(), 1, "{status}");
        assert!(!status.contains("  error:"), "{status}");
    }

    // Queueing preserves the checkout and published PR while refreshing observations.
    assert_eq!(
        std::fs::read_to_string(repo.path().join("notes.md")).unwrap(),
        "unpublished\n"
    );
    let work = runtime
        .block_on(
            task.store
                .work_for_child(&loopflow_execution::child::ChildRef::Task(
                    task.task.id.clone(),
                )),
        )
        .expect("resolve Task Work");
    assert!(!matches!(
        runtime.block_on(task.store.work_status(&work)).unwrap(),
        WorkStatus::Done
    ));
    let prs = runtime
        .block_on(task.store.task_prs(&task.task.id))
        .expect("read PRs");
    assert_eq!(prs.len(), 1);
    assert_eq!(prs[0].id, pr.id);
    assert_eq!(prs[0].github(), pr.github());
    assert!(!prs[0].is_settled());
}

#[test]
fn default_branch_refuses_pr_before_committing_or_pushing() {
    let home = tempfile::tempdir().unwrap();
    let _env = EnvGuard::with_lf_home(&[], home.path());
    let repo = TestRepo::new();
    let head = repo.head_sha();
    repo.create_file("notes.md", "unpublished\n");

    let result = create_or_update_pr(
        repo.path(),
        &PrOptions {
            title: Some("must not ship".to_string()),
            body: None,
            agent: None,
        },
        &NullProgress,
    );

    assert!(matches!(
        result,
        Err(OpsError::Message(message))
            if message.contains("default branch")
                && message.contains("lf worktree create")
    ));
    assert_eq!(repo.head_sha(), head);
    assert_eq!(
        std::fs::read_to_string(repo.path().join("notes.md")).unwrap(),
        "unpublished\n"
    );
}

#[test]
fn empty_non_task_range_refuses_before_copy_or_github_mutation() {
    let markers = tempfile::TempDir::new().expect("markers");
    let agent_marker = markers.path().join("agent");
    let github_marker = markers.path().join("github");
    let codex = format!(
        "#!/bin/sh\nprintf called > '{}'\nexit 1\n",
        agent_marker.display()
    );
    let gh = format!(
        "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then exit 0; fi\ncase \"$1 $2\" in\n  'pr create'|'pr edit'|'pr ready') printf called > '{}';;\nesac\nif [ \"$1 $2\" = \"pr list\" ]; then echo '[]'; fi\nexit 0\n",
        github_marker.display()
    );
    let _env = EnvGuard::new(&[("gh", gh.as_str()), ("codex", codex.as_str())]);
    let repo = TestRepo::new();
    repo.create_branch("already-landed");
    push_branch(&repo, "already-landed");

    let result = create_or_update_pr(
        repo.path(),
        &PrOptions {
            title: None,
            body: None,
            agent: Some("codex".to_string()),
        },
        &NullProgress,
    );

    assert!(matches!(
        result,
        Err(OpsError::Message(message))
            if message.contains("no changes")
                && message.contains("before PR copy generation or GitHub mutation")
    ));
    assert!(!agent_marker.exists(), "PR-copy agent must not launch");
    assert!(!github_marker.exists(), "GitHub must not mutate");
}

#[test]
fn pr_update_refreshes_body() {
    let gh_script = write_gh_script(
        r#"[{"url":"https://example.com/pr/1","state":"OPEN","isDraft":false,"number":1}]"#,
        Some("diff"),
    );
    let home = tempfile::TempDir::new().expect("temp home");
    let _env = EnvGuard::with_home(
        &[
            ("gh", gh_script.as_str()),
            ("open", noop_script()),
            ("codex", &agent_script()),
        ],
        Some(home.path()),
    );
    let repo = TestRepo::new();
    create_changed_branch(&repo, "feature");
    push_branch(&repo, "feature");

    let result = create_or_update_pr(
        repo.path(),
        &PrOptions {
            title: Some("updated title".to_string()),
            body: Some("updated body".to_string()),
            agent: None,
        },
        &NullProgress,
    )
    .expect("pr");

    assert!(!result.created);
}

#[test]
fn pr_create_uses_default_base_when_upstream_matches_head() {
    let gh_script = write_gh_script_reject_base("feature");
    let home = tempfile::TempDir::new().expect("temp home");
    let _env = EnvGuard::with_home(
        &[
            ("gh", gh_script.as_str()),
            ("open", noop_script()),
            ("codex", &agent_script()),
        ],
        Some(home.path()),
    );
    let repo = TestRepo::new();
    create_changed_branch(&repo, "feature");
    push_branch(&repo, "feature");

    let result = create_or_update_pr(
        repo.path(),
        &PrOptions {
            title: Some("test title".to_string()),
            body: Some("test body".to_string()),
            agent: None,
        },
        &NullProgress,
    )
    .expect("pr");

    assert!(result.created);
    assert_eq!(result.url, "https://example.com/pr/1");
}

#[test]
fn current_pr_surfaces_gh_list_errors() {
    let _env = EnvGuard::new(&[(
        "gh",
        "#!/bin/sh\nif [ \"$1\" = \"pr\" ] && [ \"$2\" = \"list\" ]; then\n  echo \"gh pr list failed\" >&2\n  exit 1\nfi\nexit 0\n",
    )]);
    let repo = TestRepo::new();

    let result = current_pr(repo.path());
    assert!(matches!(
        result,
        Err(OpsError::CommandFailed { stderr, .. }) if stderr.contains("gh pr list failed")
    ));
}

#[test]
fn pr_auto_generates_title_when_missing() {
    let gh_script = write_gh_script("[]", None);
    let home = tempfile::TempDir::new().expect("temp home");
    let _env = EnvGuard::with_home(
        &[
            ("gh", gh_script.as_str()),
            ("open", noop_script()),
            ("codex", &agent_script()),
        ],
        Some(home.path()),
    );
    let repo = TestRepo::new();
    create_changed_branch(&repo, "feature");
    push_branch(&repo, "feature");

    let result = create_or_update_pr(
        repo.path(),
        &PrOptions {
            title: None,
            body: Some("some body".to_string()),
            agent: None,
        },
        &NullProgress,
    );

    let Ok(result) = result else {
        panic!("expected auto-generated title to succeed");
    };
    assert!(result.created);
}

#[test]
fn pr_auto_generates_title_from_labeled_codex_output() {
    let gh_script = write_gh_script("[]", None);
    let codex_output = r#"Title: generated title
Body:
## Usage

- generated body"#;
    let codex = codex_script(codex_output);
    let home = tempfile::TempDir::new().expect("temp home");
    std::fs::create_dir_all(home.path().join(".lf")).expect("config dir");
    std::fs::write(home.path().join(".lf/config.yaml"), "agent: codex\n").expect("config");
    let _env = EnvGuard::with_home(
        &[
            ("gh", gh_script.as_str()),
            ("open", noop_script()),
            ("codex", codex.as_str()),
        ],
        Some(home.path()),
    );
    let repo = TestRepo::new();
    create_changed_branch(&repo, "feature");
    push_branch(&repo, "feature");

    let result = create_or_update_pr(
        repo.path(),
        &PrOptions {
            title: None,
            body: None,
            agent: None,
        },
        &NullProgress,
    );

    let Ok(result) = result else {
        panic!("expected labeled codex output to succeed");
    };
    assert!(result.created);
}

/// A `gh` that keeps the arguments of `pr create` in `created`.
fn recording_gh_script(created: &std::path::Path) -> String {
    format!(
        "#!/bin/sh\ncase \"$1 $2\" in\n  'pr list') echo '[]'; exit 0;;\n  'pr create') printf '%s\\n' \"$@\" > '{}'; echo 'https://example.com/pr/1'; exit 0;;\n  'pr view') echo 'OPEN'; exit 0;;\nesac\nexit 0\n",
        created.display()
    )
}

#[test]
fn pr_copy_moves_to_the_next_agent_when_codex_is_out_of_quota() {
    let home = tempfile::TempDir::new().expect("temp home");
    std::fs::create_dir_all(home.path().join(".lf")).expect("config dir");
    std::fs::write(
        home.path().join(".lf/config.yaml"),
        "agents: [codex, claude]\n",
    )
    .expect("config");
    let created = home.path().join("created");
    let received = home.path().join("received");
    let _env = EnvGuard::with_home(
        &[
            ("gh", recording_gh_script(&created).as_str()),
            ("open", noop_script()),
            ("codex", support::refused_codex_script().as_str()),
            (
                "claude",
                support::answering_claude_script(
                    r#"{"title":"written by claude","body":"after codex refused"}"#,
                    &received,
                )
                .as_str(),
            ),
        ],
        Some(home.path()),
    );
    let repo = TestRepo::new();
    repo.create_branch("feature");
    // A diff longer than the excerpt a continued conversation would quote.
    repo.create_file("feature.txt", &"a changed line\n".repeat(1_200));
    repo.create_file("last.txt", "the end of the diff\n");
    repo.stage_all();
    repo.commit("feature work");
    push_branch(&repo, "feature");

    let result = create_or_update_pr(
        repo.path(),
        &PrOptions {
            title: None,
            body: None,
            agent: None,
        },
        &NullProgress,
    )
    .expect("PR copy written by the next agent");

    assert!(result.created);
    assert!(fs::read_to_string(created)
        .unwrap()
        .contains("written by claude"));
    // Claude starts on the same prompt Codex was refused, the whole diff in it.
    let prompt = fs::read_to_string(received).unwrap();
    assert!(
        prompt.contains("## Change\nChanged since origin/main, 2 files."),
        "{prompt}"
    );
    assert!(!prompt.contains("Original task:"));
    assert!(prompt.contains("the end of the diff"));
    assert!(prompt.ends_with("No markdown fences. No explanation."));
    assert_eq!(prompt.matches("a changed line").count(), 1_200);
}

#[test]
fn pr_copy_starts_on_the_pr_message_skills_own_agent() {
    let home = tempfile::TempDir::new().expect("temp home");
    std::fs::create_dir_all(home.path().join(".lf")).expect("config dir");
    std::fs::write(
        home.path().join(".lf/config.yaml"),
        "agents: [codex, claude]\nskill:\n  pr-message:\n    default_agent: claude\n",
    )
    .expect("config");
    let created = home.path().join("created");
    let launched = home.path().join("codex-launched");
    let codex = format!("#!/bin/sh\ntouch '{}'\nexit 1\n", launched.display());
    let _env = EnvGuard::with_home(
        &[
            ("gh", recording_gh_script(&created).as_str()),
            ("open", noop_script()),
            ("codex", codex.as_str()),
            (
                "claude",
                support::answering_claude_script(
                    r#"{"title":"written by the skill's agent","body":"body"}"#,
                    &home.path().join("received"),
                )
                .as_str(),
            ),
        ],
        Some(home.path()),
    );
    let repo = TestRepo::new();
    create_changed_branch(&repo, "feature");
    push_branch(&repo, "feature");

    create_or_update_pr(
        repo.path(),
        &PrOptions {
            title: None,
            body: None,
            agent: None,
        },
        &NullProgress,
    )
    .expect("PR copy written by the skill's agent");

    assert!(fs::read_to_string(created)
        .unwrap()
        .contains("written by the skill's agent"));
    assert!(!launched.exists(), "Codex was launched for PR copy");
}

#[test]
fn persistent_publication_pushes_committed_docs_and_preserves_local_files() {
    let home = tempfile::tempdir().unwrap();
    let state = home.path().join("pr-state");
    let gh = draft_pr_script(&state);
    let _env = EnvGuard::with_lf_home(&[("gh", &gh)], home.path());
    let repo = TestRepo::new();
    let persistent = repo.create_persistent_worktree("repo");
    fs::create_dir_all(persistent.join(".lf/scratch")).unwrap();
    fs::write(persistent.join(".lf/scratch/design.md"), "private\n").unwrap();
    fs::write(persistent.join("memory.md"), "accepted\n").unwrap();
    loopflow_execution::ops::commit_selected(
        &persistent,
        &["memory.md".into()],
        Some("Save memory"),
    )
    .unwrap();
    fs::write(persistent.join("memory.md"), "next decision\n").unwrap();
    fs::write(persistent.join("unrelated.md"), "unpublished\n").unwrap();
    let options = PrOptions {
        title: Some("Document accepted decisions".into()),
        body: Some("Durable repository memory.".into()),
        agent: None,
    };
    let first = create_or_update_pr(&persistent, &options, &NullProgress).unwrap();
    let second = create_or_update_pr(&persistent, &options, &NullProgress).unwrap();
    assert_eq!(first.url, second.url);
    let published = Command::new("git")
        .current_dir(&persistent)
        .args(["show", "origin/repo:memory.md"])
        .output()
        .unwrap();
    assert!(published.status.success());
    assert_eq!(published.stdout, b"accepted\n");
    let scratch = Command::new("git")
        .current_dir(&persistent)
        .args([
            "ls-tree",
            "-r",
            "--name-only",
            "origin/repo",
            "--",
            ".lf/scratch",
            "unrelated.md",
        ])
        .output()
        .unwrap();
    assert!(scratch.stdout.is_empty());
    assert_eq!(
        fs::read_to_string(persistent.join("memory.md")).unwrap(),
        "next decision\n"
    );
    assert!(persistent.join(".lf/scratch/design.md").exists());
    assert!(persistent.join("unrelated.md").exists());
}
