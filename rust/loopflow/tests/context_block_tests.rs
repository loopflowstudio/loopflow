//! The real hook entry reads current owned sources without launching a provider.
use std::fs;
use std::path::Path;
use std::process::Command;

use loopflow_execution::context_block::{ContextDelivery, SessionIdentity};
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
        repo.path().join(".lf/wave/parent/child/MEMORY.md"),
        "Current checkout memory",
    )
    .unwrap();
    fs::write(
        repo.path().join(".lf/wave/parent/MEMORY.md"),
        "Inherited checkout direction",
    )
    .unwrap();
    fs::create_dir_all(repo.path().join(".lf/scratch")).unwrap();
    fs::write(repo.path().join(".lf/scratch/plan.md"), "CURRENT_SCRATCH").unwrap();
    fs::write(repo.path().join("active.md"), "Saved active skill\n").unwrap();
    let delivery = ContextDelivery {
        capture_key: None,
        identity: Some(SessionIdentity {
            session: "session_bare".into(),
            task: Some(("LOO-828".into(), "Tell agents who they are".into())),
        }),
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
        repo.path().join(".lf/wave/parent/MEMORY.md"),
        "Fresh inherited direction",
    )
    .unwrap();
    fs::write(
        repo.path().join(".lf/wave/parent/child/MEMORY.md"),
        "Fresh child memory",
    )
    .unwrap();
    fs::write(repo.path().join(".lf/scratch/plan.md"), "FRESH_SCRATCH").unwrap();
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
fn deleted_checkout_hooks_report_once_and_never_recreate_the_directory() {
    let home = tempfile::tempdir().unwrap();
    let main = TestRepo::new();
    let repo = home.path().join("gone");
    fs::create_dir(&repo).unwrap();
    let skill = home.path().join("skill");
    fs::write(&skill, "Surviving skill").unwrap();
    let delivery = ContextDelivery {
        capture_key: None,
        identity: None,
        repository: Some((
            loopflow_model::durable::RepositoryId::new(),
            main.path().to_owned(),
        )),
        repo: repo.clone(),
        home: home.path().join("machine"),
        wave: None,
        skill_file: Some(skill),
        submitted_docs: None,
        references: vec![repo.join("lost.md")],
    };
    let path = delivery.save_for_launch().unwrap();
    let run = |moment: &str, delete: bool| {
        let mut command = Command::new("/bin/sh");
        command
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", home.path())
            .env("LF_HOME", &delivery.home)
            .env("LF_STEER_SEEN", home.path().join("seen"))
            .args([
                "-c",
                if delete {
                    "rmdir \"$1\" && shift && exec \"$@\""
                } else {
                    "shift && exec \"$@\""
                },
                "hook",
            ])
            .arg(&repo)
            .arg(env!("CARGO_BIN_EXE_lf"))
            .args(["__context-block", "--delivery"])
            .arg(&path)
            .args(["--moment", moment]);
        if delete {
            command.current_dir(&repo);
        }
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        if output.stdout.is_empty() {
            return String::new();
        }
        let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
        reply["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    for moment in ["steer", "tool", "start", "compact"] {
        let text = run(moment, moment == "steer");
        assert_eq!(
            text.matches("Checkout is missing on disk").count(),
            1,
            "{text}"
        );
        assert!(
            text.contains(repo.to_str().unwrap()) && text.contains(main.path().to_str().unwrap())
        );
        if moment == "compact" {
            assert!(text.contains("Surviving skill"));
        }
        assert!(!repo.exists());
        assert_eq!(run("steer", false), "");
    }
    fs::create_dir(&repo).unwrap();
    assert_eq!(run("steer", false), "");
    assert!(run("steer", true).contains("Checkout is missing"));
}
