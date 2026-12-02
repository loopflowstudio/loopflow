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
    let mini = mini_home.path().join("clone");
    let output = Command::new("git")
        .args(["clone", "-q"])
        .arg(primary.bare_path())
        .arg(&mini)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let mini = mini.canonicalize().unwrap();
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
    store
        .select_carrier(repo_key, Carrier::Git, "origin")
        .unwrap();
    store
        .settle_git_check(repo_key, Some("could not read peer ref"), 1)
        .unwrap();
    let connection = rusqlite::Connection::open(&db_path).unwrap();
    connection.execute(
        "INSERT INTO work_memories(id,repo,owner_kind,owner_id,body,source,created_at,updated_at)
         VALUES(?1,?2,'wave',?3,'WAITING_NOTE','peer',1,1)",
        rusqlite::params![loopflow_model::durable::MemoryId::new().as_str(), repo_key, loopflow_model::id::WaveId::new()],
    ).unwrap();
    // Publishing can succeed even when Git could not read a peer's ref.
    store
        .record_carrier_exchange(repo_key, Carrier::Git, None)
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
    store.begin_git_check(repo_key).unwrap();
    let interrupted = hook(&repo_path, home.path(), "compact");
    for notice in [
        "check failed",
        "has yet to finish",
        "Local notes may be incomplete.",
    ] {
        assert!(interrupted.contains(notice), "{interrupted}");
    }

    store.settle_git_check(repo_key, None, 2).unwrap();
    let partial = hook(&repo_path, home.path(), "start");
    assert!(
        partial.contains("Local notes may be incomplete."),
        "{partial}"
    );
    assert!(!partial.contains("Local notes may be stale."), "{partial}");
    assert!(partial.contains("LOCAL_SAVED_MEMORY"), "{partial}");
    store.record_not_taken(repo_key, Carrier::Git, &[]).unwrap();
    store.select_carrier(repo_key, Carrier::Hub, "hub").unwrap();
    store
        .record_carrier_exchange(repo_key, Carrier::Hub, Some("hub send failed"))
        .unwrap();
    let hub_offline = hook(&repo_path, home.path(), "compact");
    assert!(
        hub_offline.contains("Local notes may be stale."),
        "{hub_offline}"
    );
    store
        .record_carrier_exchange(repo_key, Carrier::Hub, None)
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
