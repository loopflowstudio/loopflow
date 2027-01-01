use std::io::{BufRead, BufReader, Write};
use std::sync::mpsc;
use std::time::Duration;

use loopflow_execution::repository::location::ensure_repository;
use loopflow_model::durable::RepositoryId;
use loopflow_model::id::{LfProcessId, WorkId, WorkspaceId};
use loopflow_model::plan::Disposition;
use loopflow_storage::{sqlite::SqliteStore, work::task::NewTask};
use loopflow_test_support::TestRepo;
use serde_json::Value;

use crate::isolated_lf::{isolated_lf, isolated_read};

struct TaskList {
    repo: TestRepo,
    home: tempfile::TempDir,
    store: SqliteStore,
    repository: RepositoryId,
}

impl TaskList {
    fn new() -> Self {
        let repo = TestRepo::new();
        let home = tempfile::tempdir().unwrap();
        crate::support::seed_store(home.path());
        let path = home.path().join("loopflow.db");
        let store = loopflow_execution::store::open_sqlite(&path).unwrap();
        let repository = ensure_repository(
            &store,
            repo.path().canonicalize().unwrap().to_str().unwrap(),
        )
        .unwrap();
        Self {
            repo,
            home,
            store,
            repository,
        }
    }

    fn id(title: &str) -> WorkId {
        let key = uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_OID, title.as_bytes());
        WorkId::from_issue_uuid(key)
    }

    fn insert(&self, title: &str, days_since_closed: Option<i64>) -> String {
        let task = self
            .store
            .create_task(&NewTask {
                parent_task_id: None,
                id: Self::id(title),
                repository_id: self.repository.clone(),
                project_id: None,
                title: title.into(),
                description: String::new(),
                due_date: None,
            })
            .unwrap();
        if let Some(days) = days_since_closed {
            let closed = time::OffsetDateTime::now_utc() - time::Duration::days(days);
            self.store
                .record_task_disposition(
                    &task.id,
                    Disposition {
                        planning_state: Some("completed".into()),
                        planning_completed: 1,
                        planning_completed_at: Some(
                            closed
                                .format(&time::format_description::well_known::Rfc3339)
                                .unwrap(),
                        ),
                    },
                )
                .unwrap();
        }
        task.identifier
    }

    fn seed_inventory(&self) {
        self.insert("Held change", None);
        self.store
            .place_moved_task_pause(
                &Self::id("Held change"),
                Some(&loopflow_storage::sqlite::task_pause::TaskPause {
                    at: 1,
                    by: loopflow_storage::process::Starter::Person { name: None },
                }),
            )
            .unwrap();
        self.insert("New change", None);
        self.insert("Finished change", Some(1));
        self.insert("Failed change", None);
        self.insert("Idle change", None);
        let db = rusqlite::Connection::open(self.home.path().join("loopflow.db")).unwrap();
        let graph = serde_json::json!({
            "name": "code",
            "steps": [{"Skill": {
                "skill": {"name": "gate"}, "id": null, "interactive": false,
                "returns": null, "sources": []
            }}]
        });
        db.execute(
            "INSERT INTO runs(task_id,graph,step,run_start,lf_process_id,updated_at)
             VALUES(?1,?2,'gate',?3,?4,1)",
            rusqlite::params![
                Self::id("Failed change").as_str(),
                graph.to_string(),
                r#"{"index":0}"#,
                LfProcessId::new().as_str()
            ],
        )
        .unwrap();
        db.execute(
            "INSERT INTO run_attempts(lf_process_id,run_id,task_id,graph,compiled,started_at,ended_at,exit_code)
             SELECT lf_process_id,run_id,task_id,'code','{}',1,2,1 FROM runs WHERE task_id=?1",
            [Self::id("Failed change").as_str()],
        )
        .unwrap();
        db.execute(
            "INSERT INTO workspaces(id,work_id,repo_id,path)
             SELECT ?1,id,repository_id,'/work' FROM tasks WHERE id=?2",
            [
                WorkspaceId::new().as_str(),
                Self::id("Idle change").as_str(),
            ],
        )
        .unwrap();
    }

    fn read(&self, args: &[&str]) -> Value {
        serde_json::from_str(&isolated_read(
            self.repo.path(),
            self.home.path(),
            args,
            None,
        ))
        .unwrap()
    }
}

fn names(rows: &Value) -> Vec<&str> {
    rows.as_array()
        .unwrap()
        .iter()
        .map(|row| row["task"]["title"].as_str().unwrap())
        .collect()
}

#[test]
fn open_search_and_done_pages_read_the_same_backlog() {
    let tasks = TaskList::new();
    let issue = tasks.insert("Search Sessions", None);
    tasks.insert("Keyboard shortcuts", None);
    tasks.insert("Search history", Some(2));
    tasks.insert("Older change", Some(12));

    let inventory = tasks.read(&["work", "ls", "--json"]);
    assert_eq!(names(&inventory), ["Search Sessions", "Keyboard shortcuts"]);
    let tree = tasks.read(&["work", "ls", "--all", "--json"]);
    for item in inventory.as_array().unwrap() {
        let saved = tree["works"]
            .as_array()
            .unwrap()
            .iter()
            .find(|work| work["id"] == item["task"]["id"])
            .unwrap();
        for field in ["id", "title", "short_name", "parent_id"] {
            assert_eq!(saved[field], item["task"][field], "{field}");
        }
        assert!(item["execution"].is_null());
        assert_eq!(item["lifecycle"], "unstarted");
    }
    for query in ["SEARCH", issue.as_str()] {
        assert_eq!(
            names(&tasks.read(&["task", "list", query, "--json"])),
            ["Search Sessions"]
        );
    }
    let page = tasks.read(&["task", "list", "--closed", "--limit", "1", "--json"]);
    assert_eq!(names(&page["tasks"]), ["Search history"]);
    let rest = tasks.read(&[
        "task",
        "list",
        "--closed",
        "--after",
        page["next"].as_str().unwrap(),
        "--json",
    ]);
    assert_eq!(names(&rest["tasks"]), ["Older change"]);
    assert!(rest["next"].is_null());
    let week = tasks.read(&["task", "list", "--closed", "--since", "7d", "--json"]);
    assert_eq!(names(&week["tasks"]), ["Search history"]);
}

#[test]
fn work_ls_switches_between_inventory_and_saved_plan_without_git() {
    let tasks = TaskList::new();
    let issue = tasks.insert("Visible in both scopes", None);
    let directory = tasks.repo.path().canonicalize().unwrap();
    let named = loopflow_execution::work::wave::bootstrap::ensure_wave(
        &tasks.store,
        directory.to_str().unwrap(),
        "planning",
    )
    .unwrap();
    let outside = tempfile::tempdir().unwrap();
    let read =
        |dir: &std::path::Path, args: &[&str]| isolated_read(dir, tasks.home.path(), args, None);
    let sync = read(outside.path(), &["work", "sync-status", "--json"]);
    assert!(serde_json::from_str::<Value>(&sync).unwrap()["channels"].is_array());
    let id = tasks.read(&["work", "show", &issue, "--json"])["work"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    // Attending a child keeps this temporary checkout in the saved plan.
    tasks
        .store
        .set_work_attended(&WorkId::parse(&id).unwrap(), true, None)
        .unwrap();
    let plain = read(outside.path(), &["work", "ls"]);
    assert!(plain.starts_with("My Work · saved plan\n"), "{plain}");
    // Human output scans by the first six characters; `--json` keeps the full ID.
    let short: String = id
        .split_once('_')
        .map_or(id.as_str(), |(_, rest)| rest)
        .chars()
        .take(6)
        .collect();
    let entry = format!("    {short} · Visible in both scopes");
    assert!(plain.lines().any(|line| line == entry), "{plain}");
    let area = "    planning · planning".to_owned();
    assert!(plain.lines().any(|line| line == area), "{plain}");
    assert_eq!(plain, read(tasks.repo.path(), &["work", "ls", "--all"]));
    let shown = read(outside.path(), &["work", "show", &id]);
    assert_eq!(
        shown.lines().next().unwrap(),
        format!("{short} · Visible in both scopes")
    );
    let shown = read(outside.path(), &["work", "show", named.as_str()]);
    assert_eq!(shown.lines().next().unwrap(), "planning · planning");
    let outside_json = read(outside.path(), &["work", "ls", "--json"]);
    assert_eq!(
        serde_json::from_str::<Value>(&outside_json).unwrap(),
        tasks.read(&["work", "ls", "--all", "--json"])
    );
    let selected = read(
        outside.path(),
        &["work", "ls", "--work", &issue, "--depth", "0"],
    );
    assert_eq!(selected.trim(), "Visible in both scopes · saved plan");
    let inside = read(tasks.repo.path(), &["work", "ls"]);
    assert!(
        inside.lines().next().unwrap().ends_with(" · open Work"),
        "{inside}"
    );
    assert!(inside.contains("Visible in both scopes"), "{inside}");
    assert_eq!(
        tasks.read(&["work", "ls", "--depth", "0", "--json"]),
        serde_json::json!([])
    );
    let invalid = isolated_lf(
        outside.path(),
        tasks.home.path(),
        &["work", "ls", "--named"],
    )
    .wait_with_output()
    .unwrap();
    assert!(!invalid.status.success());
    assert!(String::from_utf8_lossy(&invalid.stderr)
        .contains("inventory filters require a Git checkout"));
}

#[test]
fn a_remote_claim_does_not_pass_a_local_execution_filter() {
    let tasks = TaskList::new();
    let issue = tasks.insert("Remote Work", None);
    let task = tasks.read(&["work", "ls", &issue, "--json"])[0]["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let peer = loopflow_model::durable::MachineId::new();
    let db = rusqlite::Connection::open(tasks.home.path().join("loopflow.db")).unwrap();
    db.execute(
        "INSERT INTO task_ownership(id,task_id,kind,person,machine_id,machine_label,at,written_here,writer_machine_id)
         VALUES('own_claim_for_list',?1,'claim','Remote Owner',?2,'mini',1,0,?2)",
        [task.as_str(), peer.as_str()],
    )
    .unwrap();
    let rows = tasks.read(&["work", "ls", "--json"]);
    let row = &rows[0];
    assert_eq!(row["task"]["id"], task);
    assert_eq!(row["runs_on"]["machine"]["id"], peer.as_str());
    assert_eq!(row["section"], "working");
    assert!(row["lifecycle"].is_null());
    assert!(row["execution"].is_null());
    let local = tasks.read(&["work", "ls", "--state", "unstarted", "--json"]);
    assert_eq!(local, serde_json::json!([]));
    let detail = tasks.read(&["work", "show", &task, "--json"]);
    assert_eq!(detail.get("execution"), Some(&Value::Null));
    assert_eq!(detail["work"]["owner"]["machine_id"], peer.as_str());
    let report = isolated_read(
        tasks.repo.path(),
        tasks.home.path(),
        &["work", "show", &task],
        None,
    );
    assert!(
        report.contains(&format!("Runs on {peer} (execution unobserved here")),
        "{report}"
    );
}

#[test]
fn subscription_sends_changed_rows_and_answers_a_new_query() {
    let tasks = TaskList::new();
    let issue = tasks.insert("Search Sessions", None);
    let mut reader = isolated_lf(
        tasks.repo.path(),
        tasks.home.path(),
        &["work", "list", "--subscribe", "--json"],
    );
    let stdout = reader.stdout.take().unwrap();
    let (sender, frames) = mpsc::channel::<Value>();
    let output = std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            if sender
                .send(serde_json::from_str(&line.unwrap()).unwrap())
                .is_err()
            {
                break;
            }
        }
    });
    let next = || {
        frames
            .recv_timeout(Duration::from_secs(30))
            .expect("subscription frame")
    };
    let first = next();
    assert!(first["answers"].is_null());
    assert_eq!(names(&first["body"]), ["Search Sessions"]);
    let listed = tasks.read(&["work", "list", "--json"]);
    assert_eq!(first["body"], listed);
    assert_eq!(listed[0]["task"]["title"], "Search Sessions");
    assert!(listed[0]["task"].get("state").is_none());
    assert_eq!(
        frames.recv_timeout(Duration::from_secs(3)),
        Err(mpsc::RecvTimeoutError::Timeout)
    );

    isolated_read(
        tasks.repo.path(),
        tasks.home.path(),
        &["task", "update", &issue, "--title", "Find Sessions"],
        None,
    );
    assert_eq!(names(&next()["body"]), ["Find Sessions"]);
    reader
        .stdin
        .take()
        .unwrap()
        .write_all(b"{\"id\":1,\"args\":{\"query\":\"missing\"}}\n")
        .unwrap();
    let answer = next();
    assert_eq!(answer["answers"], 1);
    assert!(names(&answer["body"]).is_empty());
    assert!(reader.wait().unwrap().success());
    output.join().unwrap();
}

#[test]
fn task_and_session_subscriptions_answer_numbered_requests() {
    let tasks = TaskList::new();
    let issue = tasks.insert("Search Sessions", None);
    for args in [
        ["task", "status", issue.as_str()],
        ["session", "list", "--all"],
    ] {
        let expected = tasks.read(&[args.as_slice(), &["--json"]].concat());
        let stream = isolated_read(
            tasks.repo.path(),
            tasks.home.path(),
            &[args.as_slice(), &["--subscribe"]].concat(),
            Some("{\"id\":7}\n"),
        );
        let answer: Value = serde_json::from_str(stream.lines().last().unwrap()).unwrap();
        assert_eq!(answer["answers"], 7, "{args:?}");
        assert!(answer["unavailable"].is_null(), "{answer}");
        assert_eq!(answer["body"], expected);
    }
}

#[test]
fn named_inventory_keeps_unnamed_and_ended_parent_context_in_text_only() {
    let tasks = TaskList::new();
    let parent = tasks.insert("Q4 cleanup", None);
    let read = |args: &[&str]| isolated_read(tasks.repo.path(), tasks.home.path(), args, None);
    read(&["work", "create", "--name", "sync", "--parent", &parent]);
    let rows = tasks.read(&["work", "ls", "--json"]);
    let parent = rows
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["task"]["title"] == "Q4 cleanup")
        .unwrap();
    let id = parent["task"]["id"].as_str().unwrap();
    let label = parent["task"]["identifier"].as_str().unwrap();
    assert_ne!(label, id);
    for suffix in ["", " (ended)"] {
        if !suffix.is_empty() {
            tasks
                .store
                .record_task_disposition(
                    &WorkId::parse(id).unwrap(),
                    Disposition {
                        planning_state: Some("completed".into()),
                        planning_completed: 1,
                        planning_completed_at: Some("2026-01-01T00:00:00Z".into()),
                    },
                )
                .unwrap();
        }
        let tree = read(&["work", "ls", "--named"]);
        assert!(
            tree.contains(&format!("\n{label} · Q4 cleanup{suffix}\n  ")),
            "{tree}"
        );
        assert_eq!(
            names(&tasks.read(&["work", "ls", "--named", "--json"])),
            ["sync"]
        );
    }
}

#[test]
fn failed_queued_completion_without_a_run_appears_in_ready_and_inventory() {
    let tasks = TaskList::new();
    tasks.insert("Publish notes", None);
    let task = TaskList::id("Publish notes");
    let request = tasks
        .store
        .request_task_completion(&task, None)
        .unwrap()
        .unwrap();
    let ready = || isolated_read(tasks.repo.path(), tasks.home.path(), &["ready"], None);
    let inventory = || tasks.read(&["work", "ls", "--json"]);
    assert!(ready().contains("Nothing waits for you"));
    assert_eq!(inventory()[0]["lifecycle"], "unstarted");

    tasks
        .store
        .set_completion_error(&task, request, Some("tracker offline"))
        .unwrap();
    let fleet = tasks.read(&["ready", "--json"]);
    let waiting = &fleet["machines"][0]["reading"]["value"]["works"][0];
    assert_eq!(waiting["work_id"], task.as_str());
    let sentence = waiting["sentence"].as_str().unwrap();
    let label = tasks.store.work_label(&task).unwrap();
    assert_eq!(
        sentence,
        format!("Could not complete: tracker offline. Retry: lf work complete {label}")
    );
    assert_eq!(waiting["completion"]["sentence"], sentence);
    let expected = format!("  {label}: {sentence}");
    assert!(ready().lines().any(|line| line == expected));
    assert_eq!(inventory()[0]["lifecycle"], "waiting");

    tasks.store.reopen_task(&task, None).unwrap();
    assert!(ready().contains("Nothing waits for you"));
    assert_eq!(inventory()[0]["lifecycle"], "unstarted");
}

#[test]
fn inventory_filters_print_and_serialize_the_same_state() {
    let tasks = TaskList::new();
    tasks.seed_inventory();
    let text = |args: &[&str]| isolated_read(tasks.repo.path(), tasks.home.path(), args, None);
    let all = text(&["work", "ls"]);
    let check = |state: &str, expected: &[&str]| {
        let output = text(&["work", "ls", "--state", state]);
        for line in expected {
            assert!(output.contains(line), "{output}");
            assert!(all.contains(line), "{all}");
        }
        let rows = tasks.read(&["work", "ls", "--state", state, "--json"]);
        let items = rows.as_array().unwrap();
        assert_eq!(items.len(), expected.len());
        for row in items {
            assert_eq!(row["lifecycle"], state);
        }
        rows
    };

    let stopped = check(
        "stopped",
        &[
            " · Stopped · Held · Held change",
            " · Failed · code failed at gate. · Failed change",
        ],
    );
    let failed = stopped
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["task"]["title"] == "Failed change")
        .unwrap();
    assert_eq!(failed["execution"]["status_word"], "Failed");

    let idle = check("idle", &[" · Checked out at /work. · Idle change"]);
    assert!(!all.contains(" · Idle · "), "{all}");
    assert_eq!(idle[0]["execution"].get("status_word"), Some(&Value::Null));
    check("unstarted", &[" · Unstarted · New change"]);

    let closed = text(&["work", "ls", "--closed", "--state", "done"]);
    assert!(closed.contains(" · Done · "), "{closed}");
    let page = tasks.read(&["work", "ls", "--closed", "--state", "done", "--json"]);
    assert_eq!(names(&page["tasks"]), ["Finished change"]);
    assert_eq!(page["tasks"][0]["lifecycle"], "done");

    for retired in ["active", "moving"] {
        let output = isolated_lf(
            tasks.repo.path(),
            tasks.home.path(),
            &["work", "ls", "--state", retired],
        )
        .wait_with_output()
        .unwrap();
        assert!(!output.status.success());
    }
}
