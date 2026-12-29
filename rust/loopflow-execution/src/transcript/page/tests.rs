use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use loopflow_model::chat::types::Lifecycle;
use rusqlite::params;
use serde_json::json;

use super::*;

const SESSION: &str = "session_chat";
const NATIVE: &str = "0199a213-81c0-7800-8aa1-bbab2a035a53";

fn store(path: &Path) -> SqliteStore {
    let store = crate::store::opening::open_ephemeral(&path.join("loopflow.db")).unwrap();
    store.test_session(SESSION, &crate::session_record::new_artifact_key());
    store
}

fn active(store: &SqliteStore, provider: &str, thread: &str) {
    store
        .conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE agent_sessions SET provider=?1, provider_thread=?2 WHERE id=?3",
            params![provider, thread, SESSION],
        )
        .unwrap();
}

fn append(path: &Path, rows: impl IntoIterator<Item = serde_json::Value>) {
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    for row in rows {
        writeln!(file, "{row}").unwrap();
    }
}

fn pi_turn(path: &Path, text: &str) {
    append(
        path,
        [
            json!({"type":"message","id":"u","parentId":null,"message":{"role":"user","content":text}}),
            json!({"type":"message","id":"a","parentId":"u","message":{"role":"assistant","stopReason":"stop","content":[{"type":"text","text":"done"}]}}),
        ],
    );
}

fn page(store: &SqliteStore, before: Option<&str>) -> TranscriptConversation {
    let page = session_transcript_page(store, SESSION, before).unwrap();
    assert!(serde_json::to_vec(&page).unwrap().len() <= PAGE_BYTES);
    page.conversation.unwrap()
}

fn turns(conversation: &TranscriptConversation) -> &[loopflow_model::contract::TranscriptTurn] {
    let TranscriptContent::Read { turns } = &conversation.content else {
        panic!("expected provider turns");
    };
    turns
}

#[test]
fn provenance_marks_the_first_turn_of_a_failed_step_retry() {
    use loopflow_model::id::{LfProcessId, RunId, RunStepId};

    let home = tempfile::tempdir().unwrap();
    let store = store(home.path());
    let file = home.path().join("pi.jsonl");
    pi_turn(&file, "Try again");
    append(
        &file,
        [
            json!({"type":"message","id":"u2","parentId":"a","message":{"role":"user","content":"Follow-up"}}),
            json!({"type":"message","id":"a2","parentId":"u2","message":{"role":"assistant","stopReason":"stop","content":[{"type":"text","text":"done"}]}}),
        ],
    );
    active(&store, "pi", file.to_str().unwrap());
    let run = RunId::new();
    let failed = RunStepId::new();
    let current = RunStepId::new();
    let attempt = LfProcessId::new();
    {
        let conn = store.conn.lock().unwrap();
        let repo = loopflow_model::durable::RepositoryId::new();
        let work = loopflow_model::durable::TaskId::new();
        conn.execute(
            "INSERT INTO repository_plans(id,repo,selected) VALUES(?1,'/fixture',1)",
            [repo.as_str()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tasks(repository_id,id,issue_identifier,created_at) VALUES(?1,?2,?2,1)",
            params![repo.as_str(), work.as_str()],
        )
        .unwrap();
        conn.execute(
            "UPDATE agent_sessions SET interactive=0,skill='implement' WHERE id=?1",
            [SESSION],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO runs(run_id,task_id,is_primary,graph,step,updated_at,replaced_at) VALUES(?1,?2,1,'{}','end',2,2)",
            params![run.as_str(), work.as_str()],
        ).unwrap();
        conn.execute(
            "INSERT INTO run_attempts(lf_process_id,run_id,graph,compiled,started_at,ended_at)
             VALUES(?1,?2,'test','{}',1,3)",
            params![attempt.as_str(), run.as_str()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO run_steps(id,run_id,graph_lf_process_id,lf_process_id,node,iterations,started_at,ended_at,exit_code,error)
             VALUES(?1,?2,?3,?4,3,'[]',1,2,1,'Test failed')",
            params![failed.as_str(), run.as_str(), attempt.as_str(), LfProcessId::new().as_str()],
        ).unwrap();
        conn.execute(
            "INSERT INTO run_steps(id,run_id,graph_lf_process_id,lf_process_id,node,iterations,session_id,started_at,ended_at)
             VALUES(?1,?2,?3,?4,3,'[]',?5,2,3)",
            params![current.as_str(), run.as_str(), attempt.as_str(), LfProcessId::new().as_str(), SESSION],
        )
        .unwrap();
    }
    let conversation = page(&store, None);
    assert_eq!(
        turns(&conversation)[0].provenance,
        Some(TranscriptTurnProvenance::Retried {
            step: "implement".into(),
            reason: "Test failed".into(),
        })
    );
    assert_eq!(turns(&conversation)[1].provenance, None);

    store
        .conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE run_steps SET exit_code=0 WHERE id=?1",
            [failed.as_str()],
        )
        .unwrap();
    let conversation = page(&store, None);
    assert_eq!(turns(&conversation)[0].provenance, None);
}

#[test]
fn token_usage_agrees_across_session_transcript_work_and_report() {
    use loopflow_model::contract::TokenUsage;
    use loopflow_model::id::WorkId;

    let ledger = crate::journal::TestLedgerGuard::new();
    let home = ledger.home();
    let store = store(home);
    let file = home.join("pi.jsonl");
    let thread = file.to_str().unwrap();
    active(&store, "pi", thread);
    append(
        &file,
        [
            json!({"type":"message","id":"u","parentId":null,"message":{"role":"user","content":"Hello"}}),
            json!({"type":"message","id":"a","parentId":"u","message":{"role":"assistant","stopReason":"stop",
                "usage":{"input":10,"cacheRead":20,"cacheWrite":5,"output":4},
                "content":[{"type":"text","text":"Hello"}]}}),
            json!({"type":"message","id":"u2","parentId":"a","message":{"role":"user","content":"Continue"}}),
            json!({"type":"message","id":"a2","parentId":"u2","message":{"role":"assistant",
                "content":[{"type":"text","text":"No usage recorded"}]}}),
        ],
    );
    let work = WorkId::personal_root();
    store
        .execute_history(
            "INSERT INTO turns(session_id,provider_thread,provider_turn,task_id,started_at,
                               skill,input_tokens,cached_input_tokens,cache_write_tokens,output_tokens)
             VALUES(?1,?2,'u',?3,1796428800,'implement',10,20,5,4),
                   (?1,?2,'u2',?3,1796428800,'unmetered',NULL,NULL,NULL,NULL)",
            params![SESSION, thread, work],
        )
        .unwrap();
    store.refresh_local_usage_rollups().unwrap();

    let expected = TokenUsage {
        input_tokens: Some(35),
        cached_input_tokens: Some(20),
        output_tokens: Some(4),
        cost_usd: None,
    };
    let session = crate::ops::session::session_get(&store, SESSION, None)
        .unwrap()
        .unwrap();
    assert_eq!(session.usage, expected);
    let conversation = page(&store, None);
    assert_eq!(turns(&conversation)[0].usage, Some(expected));
    assert_eq!(turns(&conversation)[1].usage, None);
    let detail = crate::ops::work::detail(None, None, work.as_str())
        .unwrap()
        .unwrap();
    assert_eq!(detail.spend.machines[0].usage, expected);
    let from = time::Date::from_calendar_date(2026, time::Month::December, 5).unwrap();
    let report =
        crate::ops::work::usage_report(Some(&work), from, from.next_day().unwrap()).unwrap();
    assert_eq!(report.skills[0].usage, expected);
    assert_eq!(report.skills[1].usage, TokenUsage::UNREPORTED);
}

#[test]
fn missing_session_no_conversation_and_unreadable_provider_are_distinct() {
    let home = tempfile::tempdir().unwrap();
    let store = store(home.path());
    let missing = session_transcript_page(&store, "missing", None).unwrap_err();
    let named = missing.downcast_ref::<Error>().unwrap();
    assert_eq!(named.code, ErrorCode::NotFound);
    assert_eq!(named.data, Some(json!({"id":"missing"})));
    let empty = session_transcript_page(&store, SESSION, None).unwrap();
    assert_eq!(
        serde_json::to_value(empty).unwrap(),
        json!({
            "session_id": SESSION,
            "session": {"interactive": true, "title": "Retained", "skill": null, "ended_at": null,
                        "agent": null, "model_switch": null},
            "conversation": null
        })
    );

    let path = home.path().join("bad.jsonl");
    let thread = path.to_str().unwrap();
    active(&store, "pi", thread);
    store.record_turn_start(SESSION, &thread.into(), "kept-turn", 10);
    let missing = page(&store, None);
    assert!(
        matches!(missing.content, TranscriptContent::FactsOnly { facts, .. } if facts[0].turn == "kept-turn")
    );

    fs::write(path, "not JSON\n").unwrap();
    let bad = page(&store, None);
    assert!(
        matches!(bad.content, TranscriptContent::Unreadable { facts, .. } if facts[0].started_at == Some(UnixSeconds(10)))
    );
}

#[test]
fn every_headless_harness_has_bounded_session_metadata_before_its_first_turn() {
    let home = tempfile::tempdir().unwrap();
    let store = store(home.path());
    let title = "x".to_owned() + &"🦊".repeat(1024);
    store
        .conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE agent_sessions SET interactive=0, title=?2, skill=?2, model=?2 WHERE id=?1",
            params![SESSION, title],
        )
        .unwrap();
    for harness in HarnessKind::ALL {
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE agent_sessions SET provider=?2 WHERE id=?1",
                params![SESSION, harness.as_str()],
            )
            .unwrap();
        let page = session_transcript_page(&store, SESSION, None).unwrap();
        assert!(!page.session.interactive);
        assert_eq!(page.session.title, title[..1021]);
        assert_eq!(page.session.skill.as_deref(), Some(&title[..1021]));
        assert_eq!(page.session.ended_at, None);
        let agent = page.session.agent.unwrap();
        assert_eq!(agent.harness, harness.as_str());
        assert_eq!(agent.model.as_deref(), Some(&title[..1021]));
        assert_eq!(page.session.model_switch, None);
        assert!(page.conversation.is_none());
    }
}

#[test]
fn a_recorded_thread_without_a_provider_keeps_its_identity_and_turn_facts() {
    let home = tempfile::tempdir().unwrap();
    let store = store(home.path());
    store.record_turn_start(SESSION, &NATIVE.into(), "kept-turn", 10);

    let conversation = page(&store, None);
    assert_eq!(conversation.harness, None);
    assert_eq!(conversation.agent_session_id.as_str(), NATIVE);
    assert!(!conversation.window.source_gen.is_empty());
    let TranscriptContent::Unreadable { reason, facts } = conversation.content else {
        panic!("a thread with no provider cannot be read");
    };
    assert_eq!(reason, "provider not recorded");
    assert_eq!(facts.len(), 1);
    assert_eq!(facts[0].turn, "kept-turn");
    assert_eq!(facts[0].started_at, Some(UnixSeconds(10)));
}

#[test]
fn bounded_facts_continue_without_losing_older_turns() {
    let home = tempfile::tempdir().unwrap();
    let store = store(home.path());
    let path = home.path().join("missing.jsonl");
    let thread = path.to_str().unwrap();
    active(&store, "pi", thread);
    let label = "\u{0001}".repeat(900);
    let count = PAGE_ITEMS * 2 + 1;
    for i in 0..count {
        store.record_turn_start(SESSION, &thread.into(), &format!("{i}:{label}"), i as i64);
    }
    let mut gathered = Vec::new();
    let mut before = None;
    loop {
        let page = page(&store, before.as_deref());
        let TranscriptContent::FactsOnly { facts, .. } = page.content else {
            panic!("a missing file must keep its recorded facts");
        };
        assert!(
            facts.len() < PAGE_ITEMS,
            "escaped labels exhaust the byte budget first"
        );
        gathered.extend(
            facts
                .iter()
                .rev()
                .map(|fact| fact.started_at.unwrap().0 as usize),
        );
        before = page.window.older;
        if before.is_none() {
            break;
        }
    }
    assert_eq!(gathered, (0..count).rev().collect::<Vec<_>>());
}

#[test]
fn recorded_turn_end_waits_for_the_final_jsonl_record() {
    let ledger = crate::journal::TestLedgerGuard::new();
    let home = ledger.home();
    let codex = home.join("codex");
    let _env = crate::config::environment::EnvVarGuard::set("CODEX_HOME", codex.to_str().unwrap());
    let file = codex.join(format!(
        "sessions/2026/12/05/rollout-2026-12-05T12-00-00-{NATIVE}.jsonl"
    ));
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    append(
        &file,
        [
            json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"codex-turn"}}),
            json!({"type":"response_item","payload":{"type":"message","role":"user","content":"Finish this"}}),
        ],
    );
    let store = store(home);
    active(&store, "codex", NATIVE);
    let capture = store.session(SESSION).unwrap().unwrap().captured.unwrap();
    let ended_at = 1_794_328_071;
    store
        .record_answered_turn_end(
            capture,
            &NATIVE.into(),
            "codex-turn",
            ended_at,
            &json!({"status":"completed"}),
        )
        .unwrap();

    let mut writer = OpenOptions::new().append(true).open(&file).unwrap();
    let reply = json!({"type":"response_item","payload":{"type":"message","role":"assistant","content":"Final answer."}}).to_string();
    let (partial_row, rest) = reply.split_at(reply.len() / 2);
    writer.write_all(partial_row.as_bytes()).unwrap();
    let cache = Arc::new(observe::Cache::default());
    let (partial, held) = cache.capture(|| page(&store, None));
    assert!(partial.window.trailing_partial);
    let running = &turns(&partial)[0];
    assert_eq!(running.state, TranscriptTurnState::Running);
    assert_eq!(running.ended_at, None);
    assert_eq!(running.items.len(), 1);

    writeln!(writer, "{rest}").unwrap();
    cache.refresh_all();
    assert!(held.changed());
    let (complete, _held) = cache.capture(|| page(&store, None));
    assert!(!complete.window.trailing_partial);
    let ended = &turns(&complete)[0];
    assert_eq!(ended.state, TranscriptTurnState::Ended);
    assert_eq!(ended.ended_at, rfc3339(ended_at).map(ProviderTimestamp));
    assert_eq!(ended.items[0].key, running.items[0].key);
    assert_eq!(ended.items.len(), 2);
    assert!(matches!(
        &ended.items[1].content,
        TranscriptItemContent::Message { body, .. } if body.text == "Final answer."
    ));
}

#[test]
fn a_moved_session_keeps_old_pages_and_chunks_reachable() {
    let ledger = crate::journal::TestLedgerGuard::new();
    let home = ledger.home();
    let codex = home.join("codex");
    let _env = crate::config::environment::EnvVarGuard::set("CODEX_HOME", codex.to_str().unwrap());
    let file = codex.join(format!(
        "sessions/2026/12/05/rollout-2026-12-05T12-00-00-{NATIVE}.jsonl"
    ));
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    let body = "€🦊".repeat(20_000);
    let request = |text| json!({"type":"response_item","payload":{"type":"message","role":"user","content":text}});
    append(
        &file,
        [
            json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"codex-turn"}}),
            request(&body),
        ],
    );
    let store = store(home);
    // Keep the old turn's actual provider in the captured evidence.
    let mut session = store.session(SESSION).unwrap().unwrap();
    let expected = session.captured;
    session.artifact_key = Some(crate::session_record::new_artifact_key());
    session.provider = Some("codex".into());
    let capture = store
        .replace_session_input_prepared(expected, session, None, None)
        .unwrap()
        .captured
        .unwrap();
    store
        .execute_history(
            "INSERT INTO turns(session_id,provider_thread,provider_turn,started_at,captured_event)
         VALUES(?1,?2,'codex-turn',1,?3)",
            params![SESSION, NATIVE, capture],
        )
        .unwrap();
    active(&store, "codex", NATIVE);
    let cache = Arc::new(observe::Cache::default());
    let (codex_tail, _held) = cache.capture(|| page(&store, None));
    assert_eq!(codex_tail.harness.as_deref(), Some("codex"));
    assert_eq!(turns(&codex_tail)[0].state, TranscriptTurnState::Running);
    store
        .record_answered_turn_end(
            capture,
            &NATIVE.into(),
            "codex-turn",
            1_794_328_071,
            &json!({"status":"interrupted"}),
        )
        .unwrap();
    assert_eq!(
        turns(&cache.capture(|| page(&store, None)).0)[0].state,
        TranscriptTurnState::Interrupted
    );

    let pi = home.join("pi.jsonl");
    pi_turn(&pi, "continue on Pi");
    active(&store, "pi", pi.to_str().unwrap());
    let (tail, _held) = cache.capture(|| page(&store, None));
    assert_eq!(tail.harness.as_deref(), Some("pi"));
    assert_eq!(tail.agent_session_id.as_str(), pi.to_str().unwrap());
    assert_ne!(tail.window.source_gen, codex_tail.window.source_gen);
    let previous = page(&store, tail.window.older.as_deref());
    assert_eq!(previous.harness.as_deref(), Some("codex"));
    assert_eq!(previous.agent_session_id.as_str(), NATIVE);
    assert!(previous.window.older.is_none());
    assert_eq!(
        turns(&previous)[0].items[0].key,
        turns(&codex_tail)[0].items[0].key
    );

    let TranscriptItemContent::Request { body: preview, .. } =
        &turns(&previous)[0].items[0].content
    else {
        panic!("expected the first request");
    };
    let mut recovered = preview.text.clone();
    let mut more = preview.more.clone();
    while let Some(token) = more {
        let chunk = session_transcript_chunk(&store, SESSION, &token).unwrap();
        assert_eq!(chunk.offset as usize, recovered.len());
        recovered.push_str(&chunk.text);
        more = chunk.more;
    }
    assert_eq!(recovered, body);

    store.test_session("session_other", &crate::session_record::new_artifact_key());
    let error = session_transcript_chunk(&store, "session_other", preview.more.as_deref().unwrap())
        .unwrap_err();
    assert!(error.is::<CursorExpired>());
}

#[test]
fn live_large_tools_fit_the_full_page_and_shortening_retires_the_generation() {
    let home = tempfile::tempdir().unwrap();
    let store = store(home.path());
    let path = home.path().join("chat.jsonl");
    let thread = path.to_str().unwrap();
    pi_turn(&path, "first");
    let first = fs::metadata(&path).unwrap().len();
    let outputs = "\u{0001}🦊".repeat(9_000);
    // Keep enough recent escaped fields to fill the actual JSON budget,
    // not just the raw UTF-8 preview budget.
    let rows = (0..70).flat_map(|i| {
        let parent = if i == 0 { "a".to_owned() } else { format!("r{}", i - 1) };
        [
            json!({"type":"message","id":format!("t{i}"),"parentId":parent,"message":{"role":"assistant","stopReason":"toolUse","content":[{"type":"toolCall","id":format!("call{i}"),"name":"shell","arguments":{"payload":outputs}}]}}),
            json!({"type":"message","id":format!("r{i}"),"parentId":format!("t{i}"),"message":{"role":"toolResult","toolCallId":format!("call{i}"),"content":outputs}}),
        ]
    });
    append(&path, rows);
    active(&store, "pi", thread);
    let cache = Arc::new(observe::Cache::default());
    let (tail, held) = cache.capture(|| page(&store, None));
    let token = tail.window.older.as_deref().unwrap();
    let older = cache.read_once(|| page(&store, Some(token)));
    assert_eq!(older.window.source_gen, tail.window.source_gen);
    assert!(turns(&older)
        .iter()
        .flat_map(|t| &t.items)
        .any(|item| matches!(
            item.content,
            TranscriptItemContent::Tool {
                status: Lifecycle::Completed,
                ..
            }
        )));
    OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(first)
        .unwrap();
    cache.refresh_all();
    assert!(held.changed());
    let (shortened, _held) = cache.capture(|| page(&store, None));
    assert_ne!(shortened.window.source_gen, tail.window.source_gen);
    assert_eq!(turns(&shortened)[0].items.len(), 2);
    assert!(cache
        .read_once(|| session_transcript_page(&store, SESSION, Some(token)))
        .unwrap_err()
        .is::<CursorExpired>());
}

#[test]
fn a_bare_pi_thread_recovers_when_its_first_file_appears_without_a_hint() {
    let ledger = crate::journal::TestLedgerGuard::new();
    let root = ledger.home();
    let _env =
        crate::config::environment::EnvVarGuard::set("PI_CODING_AGENT_DIR", root.to_str().unwrap());
    let store = store(root);
    active(&store, "pi", "early");
    let cache = Arc::new(observe::Cache::default());
    let (missing, held) = cache.capture(|| page(&store, None));
    assert!(matches!(
        missing.content,
        TranscriptContent::FactsOnly { .. }
    ));

    let path = root.join("sessions/--fixture--/2026-12-05_early.jsonl");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    pi_turn(&path, "first write");
    cache.refresh_all();
    assert!(held.changed());
    let (written, _held) = cache.capture(|| page(&store, None));
    assert_eq!(turns(&written)[0].items.len(), 2);
}

#[test]
fn copied_pages_follow_threads_and_expire_on_recollection() {
    use crate::machine_records::{Record, RecordKind};
    use loopflow_model::durable::MachineId;
    let home = tempfile::tempdir().unwrap();
    let store = crate::store::opening::open_ephemeral(&home.path().join("loopflow.db")).unwrap();
    let origin = MachineId::new();
    store.register_machine(&origin).unwrap();
    let import = |kind, key: &str, row| {
        store
            .import_records(
                &origin,
                &[Record {
                    kind,
                    key: key.into(),
                    row,
                }],
            )
            .unwrap()
    };
    import(
        RecordKind::Session,
        SESSION,
        json!({"id":SESSION,"interactive":0,"title":"Collected","skill":"implement","provider":"pi","model":"test","completed_at":55}),
    );
    let empty = session_transcript_page(&store, SESSION, None).unwrap();
    assert!(empty.conversation.is_none());
    assert_eq!(empty.session.skill.as_deref(), Some("implement"));
    assert_eq!(empty.session.ended_at, Some(UnixSeconds(55)));
    assert_eq!(empty.session.agent.unwrap().label, "Pi · test");
    for id in 0..=PAGE_ITEMS {
        import(
            RecordKind::Turn,
            &id.to_string(),
            json!({"session_id":SESSION,"id":id,"thread":"old","turn":id.to_string(),"provider":"pi","ended_at":12}),
        );
    }
    let facts = page(&store, None);
    assert!(
        matches!(facts.content,TranscriptContent::FactsOnly{facts,..} if facts.len()==PAGE_ITEMS)
    );
    let first = page(&store, facts.window.older.as_deref());
    assert!(
        matches!(first.content,TranscriptContent::FactsOnly{facts,..} if facts.len()==1 && facts[0].settled_at==Some(UnixSeconds(12)))
    );
    let path = home.path().join("pi.jsonl");
    pi_turn(&path, &"x".repeat(5000));
    let turn = loopflow_harness::transcript::read(HarnessKind::Pi, &Source::File(path))
        .unwrap()
        .remove(0);
    for i in 0..=PAGE_ITEMS / 2 + 1 {
        import(
            RecordKind::Transcript,
            &i.to_string(),
            json!({"session_id":SESSION,"thread":if i==0{"old"}else{"new"},"thread_position":usize::from(i!=0),"position":i,"harness":"pi","turn":turn}),
        );
    }
    let tail = page(&store, None);
    assert_eq!(tail.agent_session_id.as_str(), "new");
    let TranscriptItemContent::Request { body, .. } = &turns(&tail)[0].items[0].content else {
        panic!("expected request")
    };
    let more = body.more.as_deref().unwrap();
    let chunk = session_transcript_chunk(&store, SESSION, more).unwrap();
    assert_eq!(body.text.len() + chunk.text.len(), 5000);
    let middle = page(&store, Some(tail.window.older.as_deref().unwrap()));
    assert_eq!(middle.agent_session_id.as_str(), "new");
    assert_eq!(turns(&middle).len(), 1);
    let old = page(&store, Some(middle.window.older.as_deref().unwrap()));
    assert_eq!(old.agent_session_id.as_str(), "old");
    assert!(old.window.older.is_none());
    store
        .conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE machine_records SET observed_at=observed_at+1 WHERE kind='session'",
            [],
        )
        .unwrap();
    for before in [&tail.window.older, &middle.window.older] {
        assert!(session_transcript_page(&store, SESSION, before.as_deref())
            .unwrap_err()
            .is::<CursorExpired>());
    }
    assert!(session_transcript_chunk(&store, SESSION, more)
        .unwrap_err()
        .is::<CursorExpired>());
    store.test_session(SESSION, &crate::session_record::new_artifact_key());
    assert!(session_transcript_page(&store, SESSION, None)
        .unwrap()
        .conversation
        .is_none());
}
