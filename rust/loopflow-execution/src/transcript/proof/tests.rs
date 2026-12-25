use std::fs;

use loopflow_model::durable::RepositoryId;
use rusqlite::params;
use serde_json::json;

use super::*;
use crate::git::{git_mutation, turn_snapshots::Boundary};

#[test]
fn verification_distinguishes_quoted_arguments_from_shell_pipelines() {
    let argv = json!({"command": ["cargo", "test", "one|two"]});
    let line = command_line(argv).unwrap();
    assert_eq!(shlex::split(&line).unwrap(), ["cargo", "test", "one|two"]);
    assert_eq!(verification(&line), Some(true));
    assert_eq!(verification("cargo test one|tail"), Some(false));
    assert_eq!(verification("echo 'cargo test'"), None);
}

#[test]
fn proof_distinguishes_command_exits_from_tool_completion_and_later_checkout_edits() {
    let home = tempfile::tempdir().unwrap();
    let store = crate::store::opening::open_ephemeral(&home.path().join("store.db")).unwrap();
    let checkout = home.path().join("checkout");
    fs::create_dir(&checkout).unwrap();
    git_mutation(&checkout, &["init", "-q"]).unwrap();
    fs::write(checkout.join("tracked.rs"), "fn existing() {}\n").unwrap();
    git_mutation(&checkout, &["add", "tracked.rs"]).unwrap();
    git_mutation(
        &checkout,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.test",
            "commit",
            "--no-gpg-sign",
            "-m",
            "Initial",
        ],
    )
    .unwrap();

    let work = TaskId::new();
    let repo = RepositoryId::new();
    {
        let conn = store.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO repository_plans(id,repo,selected) VALUES(?1,?2,1)",
            params![repo.as_str(), checkout.to_str().unwrap()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tasks(repository_id,id,issue_identifier,created_at) VALUES(?1,?2,?2,1)",
            params![repo.as_str(), work.as_str()],
        )
        .unwrap();
    }

    let template = store.test_session(
        "session_template",
        &crate::session_record::new_artifact_key(),
    );
    let member = |id: &str| {
        let mut record = template.clone();
        record.id = id.into();
        record.captured = None;
        record.artifact_key = Some(crate::session_record::new_artifact_key());
        record.task_id = Some(work.clone());
        record.cwd = checkout.clone();
        store.create_session_prepared(record, None).unwrap()
    };
    let session = member("session_check");
    let editor = member("session_edit");
    let outside = store.test_session(
        "session_outside",
        &crate::session_record::new_artifact_key(),
    );
    let checked = OffsetDateTime::now_utc() - Duration::seconds(4);
    let finished = checked + Duration::seconds(1);
    let file = home.path().join("verified.jsonl");
    let invoke = |id: &str, parent: &str, command: &str| {
        json!({
            "type":"message", "id":id, "parentId":parent, "timestamp":checked.format(&Rfc3339).unwrap(),
            "message":{"role":"assistant","stopReason":"toolUse",
                       "content":[{"type":"toolCall","id":id,"name":"bash","arguments":{"command":command}}]}
        })
    };
    let result = |id: &str, call: &str, code: Option<i32>| {
        json!({
            "type":"message","id":id,"parentId":call,"timestamp":finished.format(&Rfc3339).unwrap(),
            "message":{"role":"toolResult","toolCallId":call,"isError":code.is_some_and(|code| code != 0),
                       "content":"done","details":{"exitCode":code}}
        })
    };
    let rows = [
        json!({"type":"message","id":"u","parentId":null,"message":{"role":"user","content":"Verify"}}),
        invoke("p", "u", "cargo test -p loopflow --lib proof::"),
        result("pr", "p", Some(0)),
        invoke("f", "pr", "swift test --filter Window"),
        result("fr", "f", Some(1)),
        invoke("m", "fr", "pytest one.py|tail -1"),
        result("mr", "m", Some(0)),
        invoke("n", "mr", "uv run ruff check ."),
        result("nr", "n", None),
        invoke("l", "nr", "pytest pending.py"),
    ];
    fs::write(
        &file,
        rows.iter()
            .map(|row| format!("{row}\n"))
            .collect::<String>(),
    )
    .unwrap();
    let unrelated = home.path().join("unrelated.jsonl");
    fs::copy(&file, &unrelated).unwrap();

    {
        let conn = store.conn.lock().unwrap();
        for (record, source) in [
            (&session, file.clone()),
            (&editor, home.path().join("missing.jsonl")),
            (&outside, unrelated),
        ] {
            conn.execute(
                "UPDATE agent_sessions SET provider='pi',provider_thread=?2 WHERE id=?1",
                params![record.id, source.to_str().unwrap()],
            )
            .unwrap();
        }
    }

    turn_snapshots::record(&store, &checkout, editor.id.clone(), Boundary::Start, None);
    turn_snapshots::record(&store, &checkout, editor.id.clone(), Boundary::End, None);
    let read = || work_proof(&store, &work).unwrap();
    let proof = read();
    assert!(!proof.truncated);
    assert!(
        matches!(proof.availability, ProofAvailability::Unavailable { ref reason } if reason.contains("session_edit"))
    );
    assert_eq!(proof.receipts.len(), 5);
    assert!(proof
        .receipts
        .iter()
        .all(|receipt| receipt.session_id == session.id && !receipt.stale_after_edits));
    let outcome = |command: &str| {
        proof
            .receipts
            .iter()
            .find(|receipt| receipt.command == command)
            .unwrap()
            .outcome
    };
    assert_eq!(
        outcome("cargo test -p loopflow --lib proof::"),
        ProofOutcome::Passed
    );
    assert_eq!(outcome("swift test --filter Window"), ProofOutcome::Failed);
    assert_eq!(outcome("pytest one.py|tail -1"), ProofOutcome::Unknown);
    assert_eq!(outcome("uv run ruff check ."), ProofOutcome::Unknown);
    assert_eq!(outcome("pytest pending.py"), ProofOutcome::Unknown);

    let pid = std::process::id();
    let started = crate::process::os_process::process_started_at(pid)
        .unwrap()
        .unwrap();
    store.conn.lock().unwrap().execute(
        "UPDATE agent_sessions SET agent_process_id=?2,attachment_token=?2,agent_pid=?3,agent_started_at=?4,agent_os_started_at=?4 WHERE id=?1",
        params![session.id, loopflow_model::id::AgentProcessId::new().as_str(), pid, started],
    ).unwrap();
    assert_eq!(
        session_summary(
            &store,
            session.id.as_str(),
            loopflow_storage::rows::now_unix()
        )
        .unwrap()
        .unwrap()
        .agent_process_evidence,
        ProcessIdentityEvidence::Live
    );
    assert_eq!(
        read()
            .receipts
            .iter()
            .find(|receipt| receipt.command == "pytest pending.py")
            .unwrap()
            .outcome,
        ProofOutcome::Running
    );

    turn_snapshots::record(&store, &checkout, editor.id.clone(), Boundary::Start, None);
    fs::write(checkout.join("later.rs"), "fn later() {}\n").unwrap();
    turn_snapshots::record(&store, &checkout, editor.id.clone(), Boundary::End, None);
    let proof = read();
    assert!(
        proof
            .receipts
            .iter()
            .find(|receipt| receipt.outcome == ProofOutcome::Passed)
            .unwrap()
            .stale_after_edits
    );
}
