//! The real hook entry reads current owned sources without launching a provider.
use std::fs;
use std::path::Path;
use std::process::Command;

use loopflow_execution::context_block::{ContextDelivery, ContextMoment, SessionIdentity};
use loopflow_harness::HarnessKind;
use loopflow_test_support::{env_lock, TestRepo};
use serde_json::Value;

fn hook(repo: &Path, home: &Path, moment: &str) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_lf"))
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", home)
        .env("LF_HOME", home.join("machine"))
        .env("LF_BIN", env!("CARGO_BIN_EXE_lf"))
        .current_dir(repo)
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
        wave: Some("parent/child".into()),
        skill_file: Some(repo.path().join("active.md")),
        submitted_docs: None,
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
        wave: None,
        skill_file: None,
        references: Vec::new(),
        submitted_docs: None,
        home: home.path().to_path_buf(),
    };
    for kind in HarnessKind::ALL {
        let (reply, block) = loopflow_execution::harness::launcher(kind)
            .hook_reply(
                "SessionStart",
                &delivery,
                ContextMoment::Start,
                "A new steer",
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
