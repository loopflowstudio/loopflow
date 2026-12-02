//! The real hook entry reads current owned sources without launching a provider.
use std::fs;
use std::path::Path;
use std::process::Command;

use loopflow_execution::context_block::{ContextDelivery, ContextMoment, SessionIdentity};
use loopflow_harness::HarnessKind;
use loopflow_test_support::{env_lock, TestRepo};
use serde_json::Value;

fn lf_in(repo: &Path, home: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_lf"));
    command
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", home)
        .env("LF_HOME", home.join("machine"))
        .env("LF_BIN", env!("CARGO_BIN_EXE_lf"))
        .current_dir(repo);
    command
}

fn hook(repo: &Path, home: &Path, moment: &str) -> String {
    let output = lf_in(repo, home)
        .args(["__context-block", "--delivery"])
        .arg(repo.join("delivery.json"))
        .args(["--moment", moment])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // A boundary with nothing to deliver prints nothing.
    if output.stdout.is_empty() {
        return String::new();
    }
    let output: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        output["hookSpecificOutput"]["hookEventName"],
        "SessionStart"
    );
    let text = output["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(text.len() <= 10_000);
    text.to_owned()
}

#[test]
fn saving_after_a_failed_exchange_catches_the_hook_up() {
    let primary = TestRepo::new();
    let primary_home = tempfile::tempdir().unwrap();
    let mini_home = tempfile::tempdir().unwrap();
    let mini = clone_checkout(&primary, &mini_home.path().join("clone"));
    ContextDelivery {
        identity: None,
        capture_key: None,
        repository: None,
        repo: mini.clone(),
        scope: None,
        skill_file: None,
        references: Vec::new(),
        submitted_docs: None,
        launch_exchange_notice: None,
        home: mini_home.path().join("machine"),
    }
    .save(&mini.join("delivery.json"))
    .unwrap();

    let run = |repo: &Path, home: &Path, args: &[&str]| {
        let output = lf_in(repo, home).args(args).output().unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let main = |args: &[&str]| run(primary.path(), primary_home.path(), args);
    let follower = |args: &[&str]| run(&mini, mini_home.path(), args);
    let refresh = || hook(&mini, mini_home.path(), "compact");
    let stale = "Local notes may be stale.";
    let note = main(&["memory", "add", "ROUNDING_V1"]);
    follower(&["memory", "sync"]);
    let initial = refresh();
    assert!(initial.contains("ROUNDING_V1"), "{initial}");
    assert!(!initial.contains(stale), "{initial}");

    let away = primary.bare_path().with_extension("away");
    fs::rename(primary.bare_path(), &away).unwrap();
    let failed = lf_in(&mini, mini_home.path())
        .args(["memory", "sync"])
        .output()
        .unwrap();
    assert!(!failed.status.success());
    follower(&["memory", "add", "OFFLINE_NOTE"]);
    let offline = refresh();
    assert!(offline.contains("OFFLINE_NOTE"), "{offline}");
    assert!(offline.contains(stale), "{offline}");

    fs::rename(away, primary.bare_path()).unwrap();
    main(&["memory", "edit", note.trim(), "ROUNDING_V2"]);
    let before_save = refresh();
    assert!(before_save.contains("ROUNDING_V1"), "{before_save}");
    assert!(before_save.contains(stale), "{before_save}");

    follower(&["memory", "add", "RECOVERY_NOTE"]);
    let recovered = refresh();
    for text in ["ROUNDING_V2", "OFFLINE_NOTE", "RECOVERY_NOTE"] {
        assert!(recovered.contains(text), "{recovered}");
    }
    assert!(!recovered.contains("ROUNDING_V1"), "{recovered}");
    assert!(!recovered.contains(stale), "{recovered}");
    let listed: Value = serde_json::from_str(&follower(&["memory", "list", "--json"])).unwrap();
    assert_eq!(listed["plan"]["git"]["unsent"], 0);
}

#[test]
fn hook_reports_memory_gaps_and_keeps_repository_context() {
    use loopflow_model::durable::MemoryOwner;
    use loopflow_storage::sqlite::plan_carriers::{Carrier, Skipped};
    use loopflow_storage::work::edit::MemoryText;

    let repo = TestRepo::new();
    let home = tempfile::tempdir().unwrap();
    let machine = home.path().join("machine");
    let db_path = machine.join("loopflow.db");
    let repo_path = repo.path().canonicalize().unwrap();
    let repo_key = repo_path.to_str().unwrap();
    repo.create_file("MEMORY.md", "AUTHORED_REPOSITORY_CONTEXT");
    let delivery = ContextDelivery {
        identity: None,
        capture_key: None,
        repository: None,
        repo: repo_path.clone(),
        scope: None,
        skill_file: None,
        references: Vec::new(),
        submitted_docs: None,
        launch_exchange_notice: None,
        home: machine.clone(),
    };
    delivery.save(&repo_path.join("delivery.json")).unwrap();
    fs::create_dir_all(&machine).unwrap();
    fs::write(&db_path, b"unreadable database").unwrap();
    let unavailable = hook(&repo_path, home.path(), "start");
    assert!(unavailable.contains("Work memory and registered Wave goals are unavailable."));
    assert!(unavailable.contains("AUTHORED_REPOSITORY_CONTEXT"));
    fs::remove_file(&db_path).unwrap();

    let store = loopflow_execution::store::opening::open_ephemeral(&db_path).unwrap();
    loopflow_execution::repository::location::ensure_repository(&store, repo_key).unwrap();
    store
        .add_memory(
            repo_key,
            &MemoryOwner::Repository,
            MemoryText {
                title: None,
                body: "LOCAL_SAVED_MEMORY".into(),
            },
            "test",
        )
        .unwrap();
    loopflow_execution::ops::plan_git::exchange(&store, repo_key, None).unwrap();
    store
        .settle_incoming_check(
            repo_key,
            Carrier::Git,
            Some("could not read peer ref"),
            1,
            0,
        )
        .unwrap();
    let connection = rusqlite::Connection::open(&db_path).unwrap();
    connection.execute(
        "INSERT INTO work_memories(id,repo,owner_kind,owner_id,body,source,created_at,updated_at)
         VALUES(?1,?2,'wave',?3,'WAITING_NOTE','peer',1,1)",
        rusqlite::params![loopflow_model::durable::MemoryId::new().as_str(), repo_key, loopflow_model::id::WaveId::new()],
    ).unwrap();
    // Publishing can succeed even when Git could not read a peer's ref.
    store
        .record_publication(repo_key, Carrier::Git, None, 0)
        .unwrap();
    let local = hook(&repo_path, home.path(), "compact");
    assert!(
        local.contains("Notes waiting for Work across this repository: 1."),
        "{local}"
    );
    assert!(
        local.contains("the last incoming plan check failed. Local notes may be stale."),
        "{local}"
    );
    assert!(local.contains("LOCAL_SAVED_MEMORY"), "{local}");
    assert!(!local.contains("WAITING_NOTE"), "{local}");

    store
        .record_not_taken(
            repo_key,
            Carrier::Git,
            &[Skipped {
                id: "peer-wave".into(),
                reason: "Wave address is already in use".into(),
            }],
        )
        .unwrap();
    store
        .begin_incoming_check(repo_key, Carrier::Git, None)
        .unwrap();
    let interrupted = hook(&repo_path, home.path(), "compact");
    for notice in [
        "check failed",
        "has yet to finish",
        "Local notes may be incomplete.",
    ] {
        assert!(interrupted.contains(notice), "{interrupted}");
    }

    store
        .settle_incoming_check(repo_key, Carrier::Git, None, 2, 0)
        .unwrap();
    let partial = hook(&repo_path, home.path(), "start");
    assert!(
        partial.contains("Local notes may be incomplete."),
        "{partial}"
    );
    assert!(!partial.contains("Local notes may be stale."), "{partial}");
    assert!(partial.contains("LOCAL_SAVED_MEMORY"), "{partial}");
    store.record_not_taken(repo_key, Carrier::Git, &[]).unwrap();
    let hub = loopflow_model::durable::MachineId::new();
    loopflow_execution::store::machines::add_machine(&store, &hub, "hub", "hub").unwrap();
    loopflow_execution::ops::plan_hub::set_hub(&store, Some(&hub)).unwrap();
    store
        .select_carrier(repo_key, Carrier::Hub, hub.as_str())
        .unwrap();
    store
        .settle_incoming_check(repo_key, Carrier::Hub, Some("hub unavailable"), 3, 0)
        .unwrap();
    let hub_offline = hook(&repo_path, home.path(), "compact");
    assert!(
        hub_offline.contains("Local notes may be stale."),
        "{hub_offline}"
    );
    store
        .settle_incoming_check(repo_key, Carrier::Hub, None, 4, 0)
        .unwrap();
    store
        .record_publication(repo_key, Carrier::Hub, Some("hub send failed"), 0)
        .unwrap();
    store
        .record_not_taken(
            repo_key,
            Carrier::Hub,
            &[Skipped {
                id: "hub-wave".into(),
                reason: "Wave address is already in use".into(),
            }],
        )
        .unwrap();
    let hub_partial = hook(&repo_path, home.path(), "compact");
    assert!(
        hub_partial.contains("Local notes may be incomplete."),
        "{hub_partial}"
    );
    assert!(
        !hub_partial.contains("Local notes may be stale."),
        "{hub_partial}"
    );
    store.record_not_taken(repo_key, Carrier::Hub, &[]).unwrap();
    store.plan_read(repo_key, Carrier::Hub).unwrap();
    let complete = hook(&repo_path, home.path(), "compact");
    assert!(!complete.contains("Local notes may be"), "{complete}");
}

#[test]
fn hook_refreshes_checkout_ancestors_and_scratch_without_replaying_the_request() {
    let _lock = env_lock().lock().unwrap();
    let repo = TestRepo::new();
    let home = tempfile::tempdir().unwrap();
    fs::create_dir_all(home.path().join("machine")).unwrap();
    let repo_path = repo.path().canonicalize().unwrap();
    fs::create_dir_all(repo.path().join(".lf/wave/parent/child")).unwrap();
    fs::write(
        repo.path().join(".lf/wave/parent/child/NOTES.md"),
        "Current checkout memory",
    )
    .unwrap();
    fs::write(
        repo.path().join(".lf/wave/parent/NOTES.md"),
        "Inherited checkout direction",
    )
    .unwrap();
    fs::create_dir(repo.path().join("scratch")).unwrap();
    fs::write(repo.path().join("scratch/plan.md"), "CURRENT_SCRATCH").unwrap();
    fs::write(repo.path().join("active.md"), "Saved active skill\n").unwrap();
    let delivery = ContextDelivery {
        identity: Some(SessionIdentity {
            session: "session_bare".into(),
            task: Some(("LOO-828".into(), "Tell agents who they are".into())),
        }),
        capture_key: None,
        repository: None,
        repo: repo_path,
        scope: Some(
            loopflow_execution::context_block::ContextScope::AuthoredWave("parent/child".into()),
        ),
        skill_file: Some(repo.path().join("active.md")),
        submitted_docs: None,
        launch_exchange_notice: None,
        references: Vec::new(),
        home: home.path().join("machine"),
    };
    fs::write(
        repo.path().join("delivery.json"),
        serde_json::to_vec(&delivery).unwrap(),
    )
    .unwrap();
    let start = hook(repo.path(), home.path(), "start");
    let identity =
        "This Session: session_bare\nThis Session's Task: LOO-828 \"Tell agents who they are\"\n";
    assert!(start.starts_with(identity), "{start}");
    assert!(start.contains("Inherited checkout direction"));
    assert!(start.contains("Current checkout memory"));
    assert!(start.contains("CURRENT_SCRATCH"));
    assert!(!start.contains("Saved active skill\n"));

    fs::write(
        repo.path().join(".lf/wave/parent/NOTES.md"),
        "Fresh inherited direction",
    )
    .unwrap();
    fs::write(
        repo.path().join(".lf/wave/parent/child/NOTES.md"),
        "Fresh child memory",
    )
    .unwrap();
    fs::write(repo.path().join("scratch/plan.md"), "FRESH_SCRATCH").unwrap();
    let compact = hook(repo.path(), home.path(), "compact");
    assert!(compact.starts_with(identity), "{compact}");
    assert_eq!(hook(repo.path(), home.path(), "tool"), "");
    assert!(!home.path().join("machine/loopflow.db").exists());
    for fresh in [
        "Fresh inherited direction",
        "Fresh child memory",
        "FRESH_SCRATCH",
        "Saved active skill\n",
    ] {
        assert!(compact.contains(fresh), "missing {fresh}: {compact}");
    }
    for stale in [
        "Inherited checkout direction",
        "CURRENT_SCRATCH",
        "Current checkout memory",
    ] {
        assert!(!compact.contains(stale));
    }
    // Wave listings point to the real checkout files, not generated snapshots.
    let marker = "The complete listing: ";
    let path = compact
        .split_once(marker)
        .unwrap()
        .1
        .lines()
        .next()
        .unwrap()
        .trim_end_matches('.');
    let path: String = serde_json::from_str(path).unwrap();
    let manifest: Value =
        serde_json::from_slice(&fs::read(repo.path().join(path)).unwrap()).unwrap();
    let wave_files: Vec<_> = manifest["files"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|file| file["source"].as_str().unwrap().starts_with(".lf/wave/"))
        .collect();
    assert_eq!(wave_files.len(), 2);
    for file in wave_files {
        let path = Path::new(file["path"].as_str().unwrap());
        assert_eq!(
            path,
            repo.path()
                .canonicalize()
                .unwrap()
                .join(file["source"].as_str().unwrap())
        );
        assert_eq!(
            fs::read(path).unwrap().len() as u64,
            file["bytes"].as_u64().unwrap()
        );
    }
}

#[test]
fn each_harness_reports_the_context_block_it_emits() {
    let _lock = env_lock().lock().unwrap();
    let repo = TestRepo::new();
    repo.create_file("scratch/plan.md", "The selected plan");
    let home = tempfile::tempdir().unwrap();
    let delivery = ContextDelivery {
        identity: None,
        capture_key: None,
        repository: None,
        repo: repo.path().canonicalize().unwrap(),
        scope: None,
        skill_file: None,
        references: Vec::new(),
        submitted_docs: None,
        launch_exchange_notice: None,
        home: home.path().to_path_buf(),
    };
    for kind in HarnessKind::ALL {
        let (reply, block) = loopflow_execution::harness::launcher(kind)
            .hook_reply(
                "SessionStart",
                &delivery,
                ContextMoment::Start,
                "A new steer",
                None,
            )
            .unwrap();
        let emitted = match kind {
            HarnessKind::Antigravity => &reply["injectSteps"][0]["systemMessage"]["systemMessage"],
            _ => &reply["hookSpecificOutput"]["additionalContext"],
        };
        let text = block.unwrap().text;
        assert_eq!(emitted, &text, "{kind:?}");
        assert!(text.contains("The selected plan"), "{kind:?}");
    }
}
fn git(repo: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn plan_refs(bare: &Path) -> String {
    git(bare, &["for-each-ref", "refs/loopflow/plan/"])
}

fn memory_json(repo: &Path, home: &Path, args: &[&str]) -> Value {
    json_output(lf_in(repo, home).arg("memory").args(args))
}

fn json_output(command: &mut Command) -> Value {
    let output = command.arg("--json").output().unwrap();
    assert!(output.status.success(), "{command:?}: {output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

fn clone_checkout(origin: &TestRepo, checkout: &Path) -> std::path::PathBuf {
    let output = Command::new("git")
        .args(["clone", "-q"])
        .arg(origin.bare_path())
        .arg(checkout)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    checkout.canonicalize().unwrap()
}

#[test]
fn context_inspection_reads_an_unplaced_task_during_a_two_clone_outage() {
    let primary = TestRepo::new();
    let primary_home = tempfile::tempdir().unwrap();
    let mini_home = tempfile::tempdir().unwrap();
    let main = |args: &[&str]| json_output(lf_in(primary.path(), primary_home.path()).args(args));
    let wave = main(&["wave", "add", "billing"]);
    let wave_id = wave["id"].as_str().unwrap();
    let goal = ".lf/wave/billing/GOAL.md";
    primary.create_file(goal, "Reconcile invoices.\n");
    primary.stage_all();
    primary.commit("Add billing goal");
    primary.push();
    let created = main(&[
        "task",
        "create",
        "--wave",
        "billing",
        "--title",
        "Round totals",
    ]);
    let task = &created["task"];
    let id = task["id"].as_str().unwrap();
    let identifier = task["identifier"].as_str().unwrap();
    let note = main(&["memory", "add", "--task", id, "ROUNDING_V1"]);
    let inherited_wave = main(&["memory", "add", "--wave", wave_id, "WAVE_NOTE"]);
    let inherited_repo = main(&["memory", "add", "--repository", "REPO_NOTE"]);

    let mini = clone_checkout(&primary, &mini_home.path().join("clone"));
    let follower = |args: &[&str]| lf_in(&mini, mini_home.path()).args(args).output().unwrap();
    let inspect = |selector: &str| {
        json_output(lf_in(&mini, mini_home.path()).args(["context", "--task", selector]))
    };
    let worktrees = git(&mini, &["worktree", "list", "--porcelain"]);
    assert!(follower(&["memory", "sync"]).status.success());
    let initial = inspect(identifier);
    assert_eq!(initial, inspect(id));
    assert_eq!(initial["checkout"], mini.to_str().unwrap());
    assert_eq!(initial["task"], id);
    assert_eq!(initial["memory_scope"]["owner_id"], id);
    let entries = initial["memory"].as_array().unwrap();
    assert_eq!(entries.len(), 3);
    for expected in [&note, &inherited_wave, &inherited_repo] {
        assert!(
            entries.iter().any(|entry| entry["id"] == expected["id"]),
            "{initial}"
        );
    }
    assert_eq!(initial["wave_goals"][0]["path"], goal);
    assert_eq!(initial["wave_goals"][0]["text"], "Reconcile invoices.\n");
    assert_eq!(initial["incoming_notices"], serde_json::json!([]));

    let away = mini_home.path().join("offline-origin.git");
    fs::rename(primary.bare_path(), &away).unwrap();
    let failed = follower(&["memory", "sync"]);
    assert!(!failed.status.success(), "{failed:?}");
    let trace = mini_home.path().join("inspect-git.log");
    let started = std::time::Instant::now();
    let offline = json_output(
        lf_in(&mini, mini_home.path())
            .env("GIT_TRACE", &trace)
            .args(["context", "--task", id]),
    );
    eprintln!("Offline Task context returned in {:?}", started.elapsed());
    let commands = fs::read_to_string(trace).unwrap();
    assert!(commands.contains("git rev-parse"), "{commands}");
    for command in ["git fetch", "git push", "git ls-remote"] {
        assert!(!commands.contains(command), "{commands}");
    }
    assert_eq!(offline["memory"], initial["memory"]);
    assert_eq!(offline["wave_goals"], initial["wave_goals"]);
    assert!(
        offline["incoming_notices"]
            .to_string()
            .contains("Local notes may be stale."),
        "{offline}"
    );

    fs::rename(away, primary.bare_path()).unwrap();
    main(&[
        "memory",
        "edit",
        note["id"].as_str().unwrap(),
        "ROUNDING_V2",
    ]);
    let synced = follower(&["memory", "sync"]);
    assert!(synced.status.success(), "{synced:?}");
    let recovered = inspect(id);
    let updated = recovered["memory"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["id"] == note["id"])
        .unwrap();
    let text = updated["text"].as_str().unwrap();
    assert!(text.contains("ROUNDING_V2"), "{recovered}");
    assert!(!text.contains("ROUNDING_V1"), "{recovered}");
    assert_eq!(recovered["incoming_notices"], serde_json::json!([]));
    assert_eq!(git(&mini, &["worktree", "list", "--porcelain"]), worktrees);
}

#[test]
fn ambient_memory_and_context_follow_a_bound_session_in_its_checkout() {
    let origin = TestRepo::new();
    let home = tempfile::tempdir().unwrap();
    let repo = origin.path().canonicalize().unwrap();
    let run = |args: &[&str]| json_output(lf_in(&repo, home.path()).args(args));
    run(&["wave", "add", "billing"]);
    let goal = ".lf/wave/billing/GOAL.md";
    origin.create_file(goal, "Main checkout billing goal.\n");
    let make_task = |title: &str| {
        run(&["task", "create", "--wave", "billing", "--title", title])["task"]["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let place = |task: &str| {
        Path::new(
            run(&["task", "checkout", task])["worktree"]
                .as_str()
                .unwrap(),
        )
        .canonicalize()
        .unwrap()
    };
    let task = make_task("Round totals");
    let task_checkout = place(&task);
    let task_goal = task_checkout.join(goal);
    fs::create_dir_all(task_goal.parent().unwrap()).unwrap();
    fs::write(&task_goal, "Task checkout billing goal.\n").unwrap();
    let other_task = make_task("Retry settlement");
    let other_checkout = place(&other_task);
    let wave_note = run(&["memory", "add", "--wave", "billing", "SCOPE_WAVE"]);
    let repo_note = run(&["memory", "add", "SCOPE_REPO"]);
    let machine = home.path().join("machine");
    let session_cwd = repo.join("research");
    fs::create_dir(&session_cwd).unwrap();
    let (session, ..) =
        crate::support::prepare_conversation(&machine, &session_cwd, "codex", "Research rounding");
    let caller = serde_json::to_string(&loopflow_execution::process::AgentCaller {
        session_id: session.clone().into(),
        agent_process_id: None,
        origin_lf_process_id: Default::default(),
        trace_id: None,
    })
    .unwrap();
    let from_session = |cwd: &Path, args: &[&str]| {
        json_output(
            lf_in(cwd, home.path())
                .env("LF_AGENT_CALLER", &caller)
                .args(args),
        )
    };

    assert_eq!(from_session(&repo, &["context"])["task"], Value::Null);
    let bound = run(&["session", "bind", &session, "--task", &task]);
    assert_eq!(bound["cwd"], session_cwd.to_str().unwrap());
    let task_note = from_session(&repo, &["memory", "add", "SCOPE_BOUND"]);
    let shown = run(&["memory", "show", task_note["id"].as_str().unwrap()]);
    assert_eq!(shown["owner"]["owner_id"], task);
    assert_eq!(shown["source"], format!("session:{session}"));

    let other_note = from_session(&other_checkout, &["memory", "add", "SCOPE_OTHER"]);
    let expected = [&task_note, &wave_note, &repo_note];
    let check_notes = |report: &Value, field: &str, expected: &[&Value]| {
        let entries = report[field].as_array().unwrap();
        assert_eq!(entries.len(), expected.len(), "{report}");
        for note in expected {
            assert!(
                entries.iter().any(|entry| entry["id"] == note["id"]),
                "{report}"
            );
        }
    };
    check_notes(
        &from_session(&repo, &["memory", "list"]),
        "entries",
        &expected,
    );
    check_notes(
        &from_session(&repo, &["memory", "search", "SCOPE_"]),
        "entries",
        &expected,
    );
    let context = from_session(&repo, &["context"]);
    assert_eq!(context["checkout"], repo.to_str().unwrap());
    assert_eq!(context["task"], task);
    assert_eq!(context["memory_scope"]["owner_id"], task);
    assert_eq!(
        context["wave_goals"][0]["text"],
        "Main checkout billing goal.\n"
    );
    check_notes(&context, "memory", &expected);

    let explicit = from_session(&repo, &["context", "--task", &task]);
    assert_eq!(explicit["checkout"], task_checkout.to_str().unwrap());
    assert_eq!(
        explicit["wave_goals"][0]["text"],
        "Task checkout billing goal.\n"
    );
    assert_eq!(
        from_session(&repo, &["context", "--wave", "billing"])["task"],
        Value::Null
    );
    check_notes(
        &from_session(&repo, &["memory", "list", "--repository"]),
        "entries",
        &[&repo_note],
    );
    check_notes(
        &from_session(&repo, &["memory", "search", "SCOPE_", "--wave", "billing"]),
        "entries",
        &[&wave_note, &repo_note],
    );
    check_notes(
        &from_session(&repo, &["--wave", "billing", "memory", "list"]),
        "entries",
        &[&wave_note, &repo_note],
    );
    check_notes(
        &from_session(&repo, &["--wave", "billing", "context"]),
        "memory",
        &[&wave_note, &repo_note],
    );
    check_notes(&run(&["memory", "list"]), "entries", &[&repo_note]);
    assert_eq!(run(&["context"])["task"], Value::Null);
    check_notes(
        &run(&["memory", "search", "SCOPE_"]),
        "entries",
        &[&task_note, &wave_note, &repo_note, &other_note],
    );
    let other_context = from_session(&other_checkout, &["context"]);
    assert_eq!(other_context["checkout"], other_checkout.to_str().unwrap());
    assert_eq!(other_context["task"], other_task);
    check_notes(
        &other_context,
        "memory",
        &[&other_note, &wave_note, &repo_note],
    );
    check_notes(
        &from_session(&other_checkout, &["memory", "list", "--local"]),
        "entries",
        &[&other_note],
    );

    let mini_home = tempfile::tempdir().unwrap();
    let mini = clone_checkout(&origin, &mini_home.path().join("clone"));
    check_notes(
        &memory_json(&mini, mini_home.path(), &["list", "--task", &task]),
        "entries",
        &expected,
    );
    check_notes(
        &memory_json(&mini, mini_home.path(), &["list", "--repository"]),
        "entries",
        &[&repo_note],
    );
}

#[test]
fn context_inspection_uses_the_task_checkout_for_goals_and_reports_missing_files() {
    let origin = TestRepo::new();
    let home = tempfile::tempdir().unwrap();
    let repo = clone_checkout(&origin, &home.path().join("repo"));
    git(&repo, &["config", "user.email", "fixture@example.test"]);
    let run = |args: &[&str]| json_output(lf_in(&repo, home.path()).args(args));
    run(&["wave", "add", "billing"]);
    let goal = ".lf/wave/billing/GOAL.md";
    fs::write(repo.join(goal), "Main checkout billing goal.\n").unwrap();
    let created = run(&[
        "task",
        "create",
        "--wave",
        "billing",
        "--title",
        "Settle bills",
    ]);
    let id = created["task"]["id"].as_str().unwrap();
    let note = run(&["memory", "add", "--task", id, "BILLING_NOTE"]);
    let placed = run(&["task", "checkout", id]);
    let checkout = Path::new(placed["worktree"].as_str().unwrap())
        .canonicalize()
        .unwrap();
    let task_goal = checkout.join(goal);
    fs::create_dir_all(task_goal.parent().unwrap()).unwrap();
    fs::write(&task_goal, "Task checkout billing goal.\n").unwrap();

    let inspected = run(&["context", "--task", id]);
    assert_eq!(inspected["checkout"], checkout.to_str().unwrap());
    assert_eq!(
        inspected["wave_goals"][0]["text"],
        "Task checkout billing goal.\n"
    );
    let ambient = json_output(lf_in(&checkout, home.path()).arg("context"));
    assert_eq!(ambient, inspected);

    fs::remove_file(task_goal).unwrap();
    let missing = run(&["context", "--task", id]);
    assert_eq!(missing["checkout"], checkout.to_str().unwrap());
    assert_eq!(missing["memory"][0]["id"], note["id"]);
    assert_eq!(missing["wave_goals"], serde_json::json!([]));
    assert_eq!(
        missing["notices"],
        serde_json::json!([format!("Wave goal unavailable in this checkout: {goal}")])
    );

    git(
        &repo,
        &["worktree", "remove", "--force", checkout.to_str().unwrap()],
    );
    let fallback = run(&["context", "--task", id]);
    assert_eq!(fallback["checkout"], repo.to_str().unwrap());
    assert_eq!(fallback["memory"], missing["memory"]);
    assert_eq!(
        fallback["wave_goals"][0]["text"],
        "Main checkout billing goal.\n"
    );
    assert_eq!(fallback["notices"], serde_json::json!([]));
}

#[test]
fn context_inspection_rejects_work_from_another_repository() {
    let repo = TestRepo::new();
    let other = TestRepo::new();
    let home = tempfile::tempdir().unwrap();
    let run =
        |repo: &TestRepo, args: &[&str]| json_output(lf_in(repo.path(), home.path()).args(args));
    run(&repo, &["wave", "add", "billing"]);
    let foreign_wave = run(&other, &["wave", "add", "billing"]);
    let foreign_task = run(
        &other,
        &[
            "task",
            "create",
            "--wave",
            "billing",
            "--title",
            "Elsewhere",
        ],
    );
    run(
        &repo,
        &["memory", "add", "--repository", "WRONG_REPOSITORY_NOTE"],
    );

    for (flag, id, error) in [
        (
            "--wave",
            &foreign_wave["id"],
            "belongs to another repository",
        ),
        (
            "--task",
            &foreign_task["task"]["id"],
            "is not registered in this repository",
        ),
    ] {
        let output = lf_in(repo.path(), home.path())
            .args(["context", flag, id.as_str().unwrap(), "--json"])
            .output()
            .unwrap();
        assert!(!output.status.success(), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(error),
            "{output:?}"
        );
    }
}

#[test]
fn memory_shares_with_the_fetch_endpoint_even_with_a_push_url_and_rewrite() {
    for split in [true, false] {
        let origin = TestRepo::new();
        let mirror = TestRepo::new();
        let home = tempfile::tempdir().unwrap();
        let follower_home = tempfile::tempdir().unwrap();
        let follower = follower_home.path().join("clone");
        let fetch_url = origin.bare_path().to_str().unwrap();
        let mirror_url = mirror.bare_path().to_str().unwrap();
        git(
            origin.path(),
            &["clone", "-q", fetch_url, follower.to_str().unwrap()],
        );
        git(
            origin.path(),
            &[
                "config",
                &format!("url.{fetch_url}.insteadOf"),
                "plan:local",
            ],
        );
        git(
            origin.path(),
            &["remote", "set-url", "origin", "plan:local"],
        );
        if split {
            git(
                origin.path(),
                &["remote", "set-url", "--push", "origin", mirror_url],
            );
        }
        // Passing the resolved fetch URL literally to Git would rewrite it again.
        for rewrite in ["insteadOf", "pushInsteadOf"] {
            git(
                origin.path(),
                &["config", &format!("url.{mirror_url}.{rewrite}"), fetch_url],
            );
        }
        let saved = memory_json(origin.path(), home.path(), &["add", "Shared memory"]);
        let sync = lf_in(origin.path(), home.path())
            .args(["memory", "sync"])
            .output()
            .unwrap();
        assert!(sync.status.success(), "{sync:?}");
        assert_eq!(plan_refs(origin.bare_path()).lines().count(), 1);
        assert!(plan_refs(mirror.bare_path()).is_empty());
        let received = memory_json(
            &follower,
            follower_home.path(),
            &["show", saved["id"].as_str().unwrap()],
        );
        assert_eq!(received["id"], saved["id"], "{received}");
    }
}

#[test]
fn removing_origin_while_a_memory_save_waits_keeps_the_note_local() {
    use loopflow_execution::store::opening::open_read_only_validated;
    use loopflow_storage::sqlite::plan_carriers::Carrier;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let origin = TestRepo::new();
    let mirror = TestRepo::new();
    let home = tempfile::tempdir().unwrap();
    let repo = origin.path().canonicalize().unwrap();
    let repo_key = repo.to_str().unwrap();
    let mirror_url = mirror.bare_path().to_str().unwrap();
    git(&repo, &["remote", "add", "mirror", mirror_url]);
    let first = memory_json(&repo, home.path(), &["add", "Already shared"]);
    let original_refs = plan_refs(origin.bare_path());
    assert_eq!(original_refs.lines().count(), 1);

    let machine = home.path().join("machine");
    let store = open_read_only_validated(&machine.join("loopflow.db")).unwrap();
    let repository = store.repository_id(repo_key).unwrap().unwrap();
    let carrier = || store.plan_carrier(repo_key, Carrier::Git).unwrap().unwrap();
    let before = carrier();
    let lock = fs::File::open(
        machine
            .join("locks/plan-git")
            .join(format!("{repository}.lock")),
    )
    .unwrap();
    fs2::FileExt::lock_exclusive(&lock).unwrap();

    // Signal once Git has resolved the old URL, with the transport lock held.
    let git_bin = home.path().join("git");
    let resolved = home.path().join("origin-resolved");
    fs::write(
        &git_bin,
        r#"#!/bin/sh
if [ "$1 $2" = 'remote get-url' ]; then
    url=$(/usr/bin/git "$@") || exit $?
    touch "$PLAN_TEST_RESOLVED"
    printf '%s\n' "$url"
else
    exec /usr/bin/git "$@"
fi
"#,
    )
    .unwrap();
    fs::set_permissions(&git_bin, fs::Permissions::from_mode(0o755)).unwrap();
    let save = lf_in(&repo, home.path())
        .env("PATH", format!("{}:/usr/bin:/bin", home.path().display()))
        .env("PLAN_TEST_RESOLVED", &resolved)
        .args(["memory", "add", "Waiting to share", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let until = Instant::now() + Duration::from_secs(4);
    while !resolved.is_file() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    git(&repo, &["remote", "remove", "origin"]);
    drop(lock);
    let output = save.wait_with_output().unwrap();
    assert!(
        resolved.is_file(),
        "the save did not resolve origin: {output:?}"
    );
    assert!(
        output.status.success() && output.stderr.is_empty(),
        "{output:?}"
    );
    let second: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(carrier(), before);
    assert_eq!(plan_refs(origin.bare_path()), original_refs);
    assert!(plan_refs(mirror.bare_path()).is_empty());
    let id = second["id"].as_str().unwrap();
    assert_eq!(
        memory_json(&repo, home.path(), &["show", id])["body"],
        "Waiting to share"
    );

    git(&repo, &["remote", "rename", "mirror", "origin"]);
    let sync = lf_in(&repo, home.path())
        .args(["memory", "sync"])
        .output()
        .unwrap();
    assert!(sync.status.success(), "{sync:?}");
    let follower_home = tempfile::tempdir().unwrap();
    let follower = follower_home.path().join("clone");
    git(
        &repo,
        &["clone", "-q", mirror_url, follower.to_str().unwrap()],
    );
    for saved in [first, second] {
        let id = saved["id"].as_str().unwrap();
        assert_eq!(
            memory_json(&follower, follower_home.path(), &["show", id])["id"],
            id
        );
    }
}

#[test]
fn removing_origin_pauses_sharing_and_restoring_it_at_a_new_url_sends_retirements() {
    let original = TestRepo::new();
    let mirror = TestRepo::new();
    let replacement = TestRepo::new();
    let home = tempfile::tempdir().unwrap();
    let follower_home = tempfile::tempdir().unwrap();
    let repo = original.path();
    let read = |args: &[&str]| memory_json(repo, home.path(), args);
    let saved = read(&["add", "Locally saved note"]);
    let id = saved["id"].as_str().unwrap();
    let list = || read(&["list"]);
    assert_eq!(list()["plan"]["git"]["unsent"], 0);
    assert_eq!(plan_refs(original.bare_path()).lines().count(), 1);

    git(
        repo,
        &[
            "remote",
            "add",
            "code-only",
            mirror.bare_path().to_str().unwrap(),
        ],
    );
    git(repo, &["remote", "remove", "origin"]);
    assert!(list()["plan"]["git"].is_null());
    assert_eq!(read(&["show", id])["id"], id);
    read(&["retire", id]);
    assert!(plan_refs(mirror.bare_path()).is_empty());

    // The new URL gets a check within the old URL's minute window.
    let new_url = replacement.bare_path().to_str().unwrap();
    git(repo, &["remote", "add", "origin", new_url]);
    assert!(plan_refs(replacement.bare_path()).is_empty());
    let changed = list();
    assert_eq!(changed["plan"]["git"]["remote"], "origin");
    assert_eq!(changed["plan"]["git"]["unsent"], 0, "{changed}");
    assert_eq!(plan_refs(replacement.bare_path()).lines().count(), 1);
    let follower = follower_home.path().join("clone");
    git(repo, &["clone", "-q", new_url, follower.to_str().unwrap()]);
    let received = memory_json(&follower, follower_home.path(), &["show", id]);
    assert_eq!(received["id"], id, "{received}");
    assert!(!received["retired_at"].is_null(), "{received}");
}

#[test]
fn removing_a_failed_remote_drops_its_notice_from_memory_and_the_hook() {
    let repo = TestRepo::new();
    let home = tempfile::tempdir().unwrap();
    let path = repo.path();
    let run = |args: &[&str]| lf_in(path, home.path()).args(args).output().unwrap();
    let json = |args: &[&str], success: bool| {
        let output = run(args);
        assert_eq!(output.status.success(), success, "{args:?}: {output:?}");
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    ContextDelivery {
        identity: None,
        capture_key: None,
        repository: None,
        repo: path.to_owned(),
        scope: None,
        skill_file: None,
        references: Vec::new(),
        submitted_docs: None,
        launch_exchange_notice: None,
        home: home.path().join("machine"),
    }
    .save(&path.join("delivery.json"))
    .unwrap();
    let note = json(&["memory", "add", "LOCAL_SAVED_NOTE", "--json"], true);
    let id = note["id"].as_str().unwrap();
    let away = repo.bare_path().with_extension("away");
    fs::rename(repo.bare_path(), &away).unwrap();
    let list = || json(&["memory", "list", "--json"], true);
    let stale = "Local notes may be stale.";
    let offline = list();
    let notice = &offline["incoming_notices"];
    assert!(notice.to_string().contains(stale), "{offline}");
    let context = json(&["context", "--json"], true);
    assert_eq!(&context["incoming_notices"], notice);
    assert_eq!(context["memory"][0]["id"], id);
    assert!(context["memory"][0]["text"]
        .as_str()
        .unwrap()
        .contains("LOCAL_SAVED_NOTE"));
    let text = run(&["context"]);
    assert!(text.status.success(), "{text:?}");
    let text = String::from_utf8(text.stdout).unwrap();
    assert!(text.contains(stale) && text.contains(id), "{text}");
    let search = json(&["memory", "search", "no matches", "--json"], true);
    assert_eq!(search["entries"], serde_json::json!([]));
    assert_eq!(&search["incoming_notices"], notice);
    let shown = json(&["memory", "show", id, "--json"], true);
    assert_eq!(shown["body"], "LOCAL_SAVED_NOTE");
    assert_eq!(&shown["incoming_notices"], notice);
    let absent = json(&["memory", "show", "mem_missing", "--json"], false);
    assert_eq!(&absent["incoming_notices"], notice);
    let refresh = || hook(path, home.path(), "compact");
    assert!(refresh().contains(stale));

    let removed = Command::new("git")
        .current_dir(path)
        .args(["remote", "remove", "origin"])
        .output()
        .unwrap();
    assert!(removed.status.success(), "{removed:?}");
    let local = list();
    assert_eq!(local["plan"]["git"], Value::Null);
    assert_eq!(local["incoming_notices"], serde_json::json!([]));
    assert_eq!(local["entries"][0]["id"], id);
    let context = refresh();
    assert!(context.contains("LOCAL_SAVED_NOTE"), "{context}");
    assert!(!context.contains(stale), "{context}");
}

#[test]
fn context_inspection_reads_the_same_wave_by_name_and_id() {
    let repo = TestRepo::new();
    let home = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| lf_in(repo.path(), home.path()).args(args).output().unwrap();
    let json = |args: &[&str]| {
        let output = run(args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    let wave = json(&["wave", "add", "billing", "--json"]);
    let id = wave["id"].as_str().unwrap();
    let goal = ".lf/wave/billing/GOAL.md";
    fs::write(
        repo.path().join(goal),
        "## Objective\n\nReconcile invoices.\n",
    )
    .unwrap();
    let own = json(&["memory", "add", "--wave", id, "WAVE_NOTE", "--json"]);
    let inherited = json(&["memory", "add", "--repository", "REPO_NOTE", "--json"]);
    let by_name = json(&["context", "--wave", "billing", "--json"]);
    let by_id = json(&["context", "--wave", id, "--json"]);
    assert_eq!(by_id, by_name);
    assert_eq!(by_id["wave"], "billing");
    assert_eq!(by_id["memory_scope"]["owner_id"], id);
    assert_eq!(by_id["memory"][0]["id"], own["id"]);
    assert_eq!(by_id["memory"][1]["id"], inherited["id"]);
    assert_eq!(by_id["wave_goals"][0]["path"], goal);
    assert!(by_id["wave_goals"][0]["text"]
        .as_str()
        .unwrap()
        .contains("Reconcile invoices."));
}

#[test]
fn context_inspection_distinguishes_authored_and_unknown_waves() {
    let repo = TestRepo::new();
    let home = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| lf_in(repo.path(), home.path()).args(args).output().unwrap();
    let local = repo.path().join(".lf/wave/checkout-only");
    fs::create_dir_all(&local).unwrap();
    fs::write(local.join("GOAL.md"), "A checkout-only objective.\n").unwrap();
    let note = memory_json(
        repo.path(),
        home.path(),
        &["add", "--repository", "REPO_NOTE"],
    );
    let output = run(&["context", "--wave", "checkout-only", "--json"]);
    assert!(output.status.success(), "{output:?}");
    let authored: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(authored["wave"], "checkout-only");
    assert_eq!(
        authored["wave_goals"][0]["text"],
        "A checkout-only objective.\n"
    );
    assert_eq!(authored["memory_scope"]["owner_kind"], "repository");
    assert_eq!(authored["memory"][0]["id"], note["id"]);
    let output = run(&["context", "--wave", "checkout-only"]);
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("Memory scope: repository"), "{text}");
    assert!(text.contains("A checkout-only objective."), "{text}");
    for args in [
        &["context", "--wave", "absent-wave"][..],
        &["context", "--wave", "absent-wave", "--json"][..],
    ] {
        let unknown = run(args);
        assert!(!unknown.status.success(), "{unknown:?}");
        assert!(unknown.stdout.is_empty(), "{unknown:?}");
        assert!(
            String::from_utf8_lossy(&unknown.stderr).contains("Wave \"absent-wave\" was not found"),
            "{unknown:?}"
        );
    }
}
