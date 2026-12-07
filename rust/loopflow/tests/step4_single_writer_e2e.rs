//! Step 4's acceptance demo, carried across real CLI and server processes on
//! a private Machine: one writer answers each checkpoint, once.

mod isolated_lf;
mod support;

use std::path::Path;
use std::time::{Duration, Instant};

use isolated_lf::{isolated_lf, isolated_read as read, Server};
use loopflow::lf::commands::read::Read;
use loopflow::lf::commands::write::Write;
use loopflow::server::wire::Operation;
use loopflow_execution::engine::{Error, ErrorCode};
use loopflow_execution::machine::client::Connection;
use loopflow_model::contract::{
    CheckpointParty, CheckpointReplyRequest, CheckpointReplyResult, FlowSource, MachineState,
    ReadyItemKind, ReadyList, Run, RunAdmitRequest, RunAdmitResult, RunState, RunStepState,
    WorkState, WorkspaceList,
};
use loopflow_model::id::{LfSessionId, RunId, RunStepId, WorkId};
use loopflow_test_support::{MachineServer, TestRepo};
use serde_json::Value;

fn json_cli(repo: &Path, home: &Path, args: &[&str]) -> Value {
    serde_json::from_str(&read(repo, home, args, None)).unwrap()
}

fn wait_for<T>(mut read: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(value) = read() {
            return value;
        }
        assert!(Instant::now() < deadline, "the Machine did not settle");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Demo step 2: of two devices replying to one waiting checkpoint, exactly
/// one advances the Run; the other reads the winner's answer, and a stale
/// generation is a conflict. Opening the Work writes one Machine-local fact.
#[test]
fn two_replies_to_one_checkpoint_advance_the_run_once() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let home = home.path().canonicalize().unwrap();
    std::env::set_var("LF_HOME", &home);
    support::seed_store(&home);
    let repo = TestRepo::new();
    repo.create_file(
        ".lf/graphs/proof.yaml",
        "- cmd: graph show proof\n- breakpoint: review\n- breakpoint: second\n",
    );
    repo.stage_all();
    repo.commit("A Graph which runs one command then waits twice");
    repo.push();
    let path = repo.path();
    let created = json_cli(path, &home, &["work", "create", "Reply proof", "--json"]);
    let work = created["task"]["id"].as_str().unwrap().to_owned();
    let _server = Server::start(path, &home);
    json_cli(
        path,
        &home,
        &[
            "work",
            "admit",
            &work,
            "proof",
            "--request-id",
            "req-1",
            "--json",
        ],
    );
    let db = rusqlite::Connection::open(home.join("loopflow.db")).unwrap();
    let waiting = |step: &str| -> (RunStepId, u64) {
        wait_for(|| {
            db.query_row(
                "SELECT s.id,s.stop_generation FROM run_steps s JOIN standing_runs r USING(run_id)
                 WHERE r.task_id=?1 AND r.step=?2 AND s.stop_kind='checkpoint'
                   AND s.ended_at IS NULL",
                [work.as_str(), step],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
            )
            .ok()
            .map(|(id, generation)| (RunStepId::parse(&id).unwrap(), generation as u64))
        })
    };
    let (stop, generation) = waiting("review");
    let run_id: String = db
        .query_row(
            "SELECT run_id FROM standing_runs WHERE task_id=?1",
            [work.as_str()],
            |r| r.get(0),
        )
        .unwrap();
    // The Workspace's primary Run holds its slot while it waits.
    let second_admission = Connection::open()
        .unwrap()
        .request(Operation::Write(Write::RunAdmit(RunAdmitRequest {
            directory: path.to_owned(),
            request_id: "req-2".into(),
            work: work.clone(),
            graph: Some("proof".into()),
            flow: None,
            from: None,
            agent: None,
            approve: false,
        })))
        .unwrap_err();
    let second_admission = second_admission
        .downcast_ref::<Error>()
        .expect("typed refusal");
    assert_eq!(
        second_admission.code,
        ErrorCode::Conflict,
        "{second_admission:?}"
    );
    assert!(
        second_admission.message.contains(&run_id),
        "the refusal names the active Run: {second_admission:?}"
    );
    let reply_by = |generation, value: &str, session: Option<LfSessionId>| {
        Operation::Write(Write::CheckpointReply {
            directory: path.to_owned(),
            reply: CheckpointReplyRequest {
                run_step_id: stop.clone(),
                generation,
                value: value.into(),
            },
            session,
        })
    };
    let reply = |generation, value: &str| reply_by(generation, value, None);

    let mut first = Connection::open().unwrap();
    // The Work has no open parent, so its checkpoint waits for the person.
    let ready = |connection: &mut Connection| -> Vec<(String, RunStepId, CheckpointParty)> {
        let list: ReadyList = serde_json::from_value(
            connection
                .request(Operation::Read(Read::ReadyList))
                .unwrap()
                .result,
        )
        .unwrap();
        list.items
            .into_iter()
            .filter_map(|item| match item.kind {
                ReadyItemKind::Checkpoint { checkpoint } => Some((
                    item.work_id?.as_str().to_owned(),
                    checkpoint.run_step_id,
                    checkpoint.addressee,
                )),
                _ => None,
            })
            .collect()
    };
    assert_eq!(
        ready(&mut first),
        [(work.clone(), stop.clone(), CheckpointParty::Person)]
    );
    let refused = |value: &str, generation| {
        let error = Connection::open()
            .unwrap()
            .request(reply(generation, value))
            .unwrap_err();
        error.downcast_ref::<Error>().expect("typed refusal").code
    };
    assert_eq!(refused("continue", generation + 1), ErrorCode::Conflict);
    // The person may always answer; a Session only what is addressed to it.
    let error = Connection::open()
        .unwrap()
        .request(reply_by(
            generation,
            "continue",
            Some(LfSessionId::from("session-not-addressed".to_owned())),
        ))
        .unwrap_err();
    let error = error.downcast_ref::<Error>().expect("typed refusal");
    assert_eq!(error.code, ErrorCode::Conflict);
    assert!(
        error.message.contains("addressed to the person"),
        "{error:?}"
    );
    // `review` closes no loop, so only the step's own proposal answers it.
    assert_eq!(refused("advance", generation), ErrorCode::Invalid);

    let barrier = std::sync::Barrier::new(2);
    let race = |connection: &mut Connection, value: &str| -> CheckpointReplyResult {
        barrier.wait();
        serde_json::from_value(connection.request(reply(generation, value)).unwrap().result)
            .unwrap()
    };
    let mut second = Connection::open().unwrap();
    let (left, right) = std::thread::scope(|scope| {
        let other = scope.spawn(|| race(&mut second, "continue"));
        (race(&mut first, "continue"), other.join().unwrap())
    });
    let (winner, loser) = match (left, right) {
        (
            CheckpointReplyResult::Accepted { answer },
            CheckpointReplyResult::AlreadyAnswered { answer: seen },
        )
        | (
            CheckpointReplyResult::AlreadyAnswered { answer: seen },
            CheckpointReplyResult::Accepted { answer },
        ) => (answer, seen),
        results => panic!("exactly one reply must advance the Run: {results:?}"),
    };
    assert_eq!(winner, loser, "the loser reads the winning answer");
    assert_eq!(winner.answered_by, CheckpointParty::Person);
    let (next, _) = waiting("second");
    assert_eq!(
        ready(&mut first),
        [(work.clone(), next.clone(), CheckpointParty::Person)],
        "only the checkpoint the Run now waits at is ready"
    );
    assert_eq!(
        db.query_row(
            "SELECT run_id FROM standing_runs WHERE task_id=?1",
            [work.as_str()],
            |r| r.get::<_, String>(0),
        )
        .unwrap(),
        run_id,
        "answering advances the same Run"
    );
    let run: Run = serde_json::from_value(
        first
            .request(Operation::Read(Read::RunGet {
                run_id: RunId::from_raw(run_id.as_str()),
            }))
            .unwrap()
            .result,
    )
    .unwrap();
    assert_eq!(run.position.state, RunState::Waiting);
    assert_eq!(run.position.current_step_id.as_ref(), Some(&next));
    assert_eq!(
        run.flow,
        FlowSource::Named {
            name: "proof".into()
        }
    );
    let stops: Vec<_> = run
        .steps
        .iter()
        .filter_map(|step| {
            let stop = step.stop.as_ref()?;
            Some((
                step.name.as_str(),
                step.state,
                stop.answered_value.as_deref(),
            ))
        })
        .collect();
    assert_eq!(
        stops,
        [
            ("review", RunStepState::Succeeded, Some("continue")),
            ("second", RunStepState::Waiting, None),
        ],
        "run.get shows the answered stop and the one the Run waits at"
    );
    let missing = first
        .request(Operation::Read(Read::RunGet {
            run_id: RunId::from_raw("run_ffffffffffffffffffffffffffffffff"),
        }))
        .unwrap_err();
    assert_eq!(
        missing.downcast_ref::<Error>().expect("typed refusal").code,
        ErrorCode::NotFound
    );
    let late: CheckpointReplyResult =
        serde_json::from_value(first.request(reply(generation, "iterate")).unwrap().result)
            .unwrap();
    assert_eq!(
        late,
        CheckpointReplyResult::AlreadyAnswered { answer: winner }
    );
    let attempts: i64 = db
        .query_row(
            "SELECT count(*) FROM run_attempts a JOIN runs r USING(run_id) WHERE r.task_id=?1",
            [work.as_str()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        attempts, 2,
        "one admitted attempt and one advanced by the winner"
    );

    let mut open = |open: bool| -> Option<i64> {
        serde_json::from_value(
            first
                .request(Operation::Write(Write::WorkOpen {
                    directory: path.to_owned(),
                    work: WorkId::parse(&work).unwrap(),
                    open,
                }))
                .unwrap()
                .result,
        )
        .unwrap()
    };
    let state = || -> WorkState {
        let state: MachineState = serde_json::from_value(
            Connection::open()
                .unwrap()
                .request(Operation::Read(Read::MachineStateGet))
                .unwrap()
                .result,
        )
        .unwrap();
        state
            .works
            .into_iter()
            .find(|state| state.work_id.as_str() == work)
            .expect("a Work with a live Run is on its Machine")
    };
    let closed = state();
    assert!(!closed.open);
    let opened = open(true).expect("open Work answers when it opened");
    assert_eq!(
        open(true),
        Some(opened),
        "opening again keeps the first time"
    );
    let shown = state();
    assert!(shown.open, "machine.state shows the Work open");
    let primary = shown.primary_run.expect("the Work's primary Run");
    assert_eq!(
        (
            primary.id.as_str(),
            primary.state,
            primary.current_step_id.as_ref()
        ),
        (run_id.as_str(), RunState::Waiting, Some(&next))
    );
    assert_eq!(
        shown
            .checkpoints
            .iter()
            .map(|checkpoint| (&checkpoint.run_step_id, &checkpoint.addressee))
            .collect::<Vec<_>>(),
        [(&next, &CheckpointParty::Person)]
    );
    let [workspace] = shown.workspaces.as_slice() else {
        panic!("one live Workspace: {:?}", shown.workspaces);
    };
    assert_eq!(
        workspace.primary_run_id.as_ref().map(RunId::as_str),
        Some(run_id.as_str())
    );
    assert_eq!(open(false), None);
    assert!(!state().open, "closing is the same one fact");
}

#[test]
fn run_cli_freezes_a_local_flow_file_and_answers_its_checkpoint_once() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let home = home.path().canonicalize().unwrap();
    std::env::set_var("LF_HOME", &home);
    support::seed_store(&home);
    let repo = TestRepo::new();
    let path = repo.path();
    let created = json_cli(path, &home, &["work", "create", "Run CLI proof", "--json"]);
    let work = created["task"]["id"].as_str().unwrap();
    let work_detail = |directory: &Path| {
        let detail = json_cli(directory, &home, &["work", "show", work, "--json"]);
        assert_eq!(detail["work"]["id"], work);
        assert_eq!(
            json_cli(directory, &home, &["work", "spend", work, "--json"]),
            detail["spend"]
        );
    };
    work_detail(path); // An unplaced Work is readable from the repository.
    let _server = Server::start(path, &home);
    let draft = ".lf/scratch/demo-flow.yaml";
    let yaml = "- cmd: help work\n- checkpoint: approve\n- cmd: help ws\n";
    repo.create_file(draft, yaml);
    let caller = path.join("subdir");
    std::fs::create_dir(&caller).unwrap();
    let admit = |flow: &str| -> RunAdmitResult {
        serde_json::from_value(json_cli(
            &caller,
            &home,
            &[
                "run",
                work,
                "--flow",
                flow,
                "--request-id",
                "cli-flow",
                "--json",
            ],
        ))
        .unwrap()
    };
    let admitted = admit("../.lf/scratch/demo-flow.yaml");
    std::fs::remove_file(path.join(draft)).unwrap();
    assert_eq!(admit(yaml).run_id, admitted.run_id);

    let checkpoint = wait_for(|| {
        let ready: ReadyList = serde_json::from_value(
            json_cli(path, &home, &["machine", "ready", "--json"])[0]["value"].take(),
        )
        .unwrap();
        ready.items.into_iter().find_map(|item| match item.kind {
            ReadyItemKind::Checkpoint { checkpoint }
                if item.work_id.as_ref() == Some(&admitted.work_id) =>
            {
                Some(checkpoint)
            }
            _ => None,
        })
    });
    let cli_workspaces: WorkspaceList =
        serde_json::from_value(json_cli(path, &home, &["ws", "ls", "--json"])).unwrap();
    let served_workspaces: WorkspaceList = serde_json::from_value(
        Connection::open()
            .unwrap()
            .request(Operation::Read(Read::WorkspaceList))
            .unwrap()
            .result,
    )
    .unwrap();
    assert_eq!(cli_workspaces, served_workspaces);
    let [workspace] = cli_workspaces.workspaces.as_slice() else {
        panic!("expected one Run Workspace: {cli_workspaces:?}");
    };
    assert_eq!(workspace.work_id.as_ref(), Some(&admitted.work_id));
    assert_eq!(workspace.primary_run_id.as_ref(), Some(&admitted.run_id));

    let checkout = Path::new(&workspace.path);
    work_detail(checkout);
    let run_id = admitted.run_id.as_str();
    let status = || -> Run {
        serde_json::from_value(json_cli(path, &home, &["run", "status", run_id, "--json"])).unwrap()
    };
    let check_listing = |run: &Run| {
        assert_eq!(run.position.id, admitted.run_id);
        let expected = serde_json::json!([{
            "run_id": run_id,
            "state": run.position.state,
            "sentence": run.sentence,
        }]);
        for args in [&["run", "ls", "--json"][..], &["run", "ls", work, "--json"]] {
            let page = json_cli(path, &home, args);
            assert_eq!(page, serde_json::json!({"entries": expected, "next": null}));
        }
        let list = read(path, &home, &["run", "ls", work], None);
        assert_eq!(list.trim_end(), format!("{run_id}  {}", run.sentence));
    };
    let waiting = status();
    assert_eq!(waiting.position.state, RunState::Waiting);
    check_listing(&waiting);

    let inventory = json_cli(path, &home, &["work", "ls", "--state", "active", "--json"]);
    let state = json_cli(path, &home, &["machine", "state", "--json"]);
    let id = admitted.work_id.as_str();
    let row = inventory
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["task"]["id"] == id)
        .expect("the waiting Run is active in its Work inventory");
    let execution = state[0]["value"]["works"]
        .as_array()
        .unwrap()
        .iter()
        .find(|state| state["work_id"] == id)
        .expect("machine.state sees the same Work");
    assert_eq!(&row["execution"], execution);
    assert_eq!(
        row["execution"]["checkpoints"][0]["run_step_id"],
        checkpoint.run_step_id.as_str()
    );

    let step = checkpoint.run_step_id.as_str();
    let generation = checkpoint.generation.to_string();
    assert!(
        read(path, &home, &["machine", "ready"], None).contains(&format!(
            "lf run answer {step} --generation {generation} continue"
        ))
    );
    let answer = || -> CheckpointReplyResult {
        serde_json::from_value(json_cli(
            path,
            &home,
            &[
                "run",
                "answer",
                step,
                "--generation",
                &generation,
                "continue",
                "--json",
            ],
        ))
        .unwrap()
    };
    let CheckpointReplyResult::Accepted { answer: winner } = answer() else {
        panic!("first answer must advance the Run");
    };
    assert_eq!(
        answer(),
        CheckpointReplyResult::AlreadyAnswered { answer: winner }
    );
    let ended = wait_for(|| {
        let run = status();
        (run.position.state == RunState::Ended).then_some(run)
    });
    check_listing(&ended);
    work_detail(checkout);
    let open_work = json_cli(path, &home, &["work", "ls", "--json"]);
    assert!(open_work
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["task"]["id"] == work));
    assert!(matches!(ended.flow, FlowSource::Ephemeral { .. }));
    assert_eq!(ended.steps.len(), 3, "the tail runs once after the answer");
    assert!(ended
        .steps
        .iter()
        .all(|step| step.state == RunStepState::Succeeded));
}

#[test]
fn a_final_checkpoint_only_completes_work_for_a_named_flow() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let home = home.path();
    std::env::set_var("LF_HOME", home);
    support::seed_store(home);
    let repo = TestRepo::new();
    let path = repo.path();
    let flow = "- cmd: help work\n- checkpoint: approve\n";
    repo.create_file(".lf/flows/proof.yaml", flow);
    repo.stage_all();
    repo.commit("A Flow ending in a checkpoint");
    repo.push();
    let _server = Server::start(path, home);
    for (title, source) in [
        ("Scratch", ["--flow", flow]),
        ("Named", ["proof", "--json"]),
    ] {
        let created = json_cli(path, home, &["work", "create", title, "--json"]);
        let work = created["task"]["id"].as_str().unwrap();
        let mut args = vec!["run", work, "--request-id", title];
        args.extend(source);
        if title == "Scratch" {
            args.push("--json");
        }
        let admitted = json_cli(path, home, &args);
        let ready = wait_for(|| {
            let ready: ReadyList = serde_json::from_value(
                json_cli(path, home, &["machine", "ready", "--json"])[0]["value"].take(),
            )
            .unwrap();
            ready.items.into_iter().find_map(|item| match item.kind {
                ReadyItemKind::Checkpoint { checkpoint }
                    if item.work_id.as_ref().is_some_and(|id| id.as_str() == work) =>
                {
                    Some(checkpoint)
                }
                _ => None,
            })
        });
        let reply = json_cli(
            path,
            home,
            &[
                "run",
                "answer",
                ready.run_step_id.as_str(),
                "--generation",
                &ready.generation.to_string(),
                "continue",
                "--json",
            ],
        );
        assert_eq!(reply["kind"], "accepted");
        let run_id = admitted["run_id"].as_str().unwrap();
        let run = json_cli(path, home, &["run", "status", run_id, "--json"]);
        assert_eq!(run["position"]["state"], "ended");
        // A named Flow's completion request is durable even if its tracker
        // has not settled it yet. Ending the draft must not file that request.
        let db = rusqlite::Connection::open(home.join("loopflow.db")).unwrap();
        let requested: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM task_events WHERE task_id=?1
               AND json_extract(kind_json,'$.kind')='completion_requested')",
                [work],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(requested, title == "Named");
    }
}

/// Demo step 1's hands-off half: an ephemeral Flow with no checkpoint, admitted
/// through `run.admit`, freezes into its Run and runs straight to `ended`.
#[test]
fn a_checkpoint_free_ephemeral_flow_runs_to_ended() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let home = home.path().canonicalize().unwrap();
    std::env::set_var("LF_HOME", &home);
    support::seed_store(&home);
    let repo = TestRepo::new();
    repo.create_file(".lf/graphs/proof.yaml", "- cmd: graph show proof\n");
    repo.stage_all();
    repo.commit("A Graph an ephemeral Flow's command can show");
    repo.push();
    let path = repo.path();
    let created = json_cli(path, &home, &["work", "create", "Flow proof", "--json"]);
    let work = created["task"]["id"].as_str().unwrap().to_owned();
    let _server = Server::start(path, &home);
    let mut connection = Connection::open().unwrap();
    let admit = |graph: Option<&str>, flow: &str| {
        Operation::Write(Write::RunAdmit(RunAdmitRequest {
            directory: path.to_owned(),
            request_id: "flow-1".into(),
            work: work.clone(),
            graph: graph.map(str::to_owned),
            flow: Some(flow.into()),
            from: None,
            agent: None,
            approve: false,
        }))
    };
    let both = connection
        .request(admit(Some("proof"), "- cmd: graph show proof\n"))
        .unwrap_err();
    assert_eq!(
        both.downcast_ref::<Error>().expect("typed refusal").code,
        ErrorCode::Invalid
    );
    let admitted: loopflow_model::contract::RunAdmitResult = serde_json::from_value(
        connection
            .request(admit(None, "- cmd: graph show proof\n"))
            .unwrap()
            .result,
    )
    .unwrap();
    let run = wait_for(|| {
        let run: Run = serde_json::from_value(
            connection
                .request(Operation::Read(Read::RunGet {
                    run_id: admitted.run_id.clone(),
                }))
                .unwrap()
                .result,
        )
        .unwrap();
        (run.position.state == RunState::Ended).then_some(run)
    });
    let FlowSource::Ephemeral { compiled } = &run.flow else {
        panic!("the Run shows its frozen ephemeral Flow: {:?}", run.flow);
    };
    assert_eq!(compiled["name"], "ephemeral");
    assert_eq!(
        run.steps
            .iter()
            .map(|step| (step.state, step.stop.is_some()))
            .collect::<Vec<_>>(),
        [(RunStepState::Succeeded, false)],
        "one command step and no checkpoint: {:?}",
        run.steps
    );
}

/// Demo step 2's routing: a closed child's checkpoint is its open parent's
/// Session's to answer and stays off `ready.list`; once the person opens the
/// child, the next checkpoint is theirs and the parent's reply is refused.
#[test]
fn a_closed_childs_checkpoint_is_its_open_parent_sessions_until_opened() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let home = home.path().canonicalize().unwrap();
    std::env::set_var("LF_HOME", &home);
    support::seed_store(&home);
    let repo = TestRepo::new();
    repo.create_file(
        ".lf/graphs/proof.yaml",
        "- cmd: graph show proof\n- breakpoint: review\n- breakpoint: second\n",
    );
    repo.stage_all();
    repo.commit("A Graph which runs one command then waits twice");
    repo.push();
    let path = repo.path();
    let created = |args: &[&str]| -> String {
        json_cli(path, &home, args)["task"]["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let parent = created(&["work", "create", "Parent", "--json"]);
    let child = created(&["work", "create", "Child", "--parent", &parent, "--json"]);
    let (session, _, _) = support::prepare_conversation(&home, path, "claude", "Parent");
    let db = rusqlite::Connection::open(home.join("loopflow.db")).unwrap();
    db.execute(
        "UPDATE agent_sessions SET task_id=?1 WHERE id=?2",
        [&parent, &session],
    )
    .unwrap();
    db.execute(
        "INSERT OR REPLACE INTO task_primary_sessions(task_id,session_id) VALUES(?1,?2)",
        [&parent, &session],
    )
    .unwrap();
    let session = LfSessionId::from(session);
    let parent_session = CheckpointParty::Session {
        session_id: session.clone(),
    };

    let _server = Server::start(path, &home);
    let mut connection = Connection::open().unwrap();
    let mut open = |work: &str, open: bool| {
        connection
            .request(Operation::Write(Write::WorkOpen {
                directory: path.to_owned(),
                work: WorkId::parse(work).unwrap(),
                open,
            }))
            .unwrap();
    };
    open(&parent, true);
    json_cli(
        path,
        &home,
        &[
            "work",
            "admit",
            &child,
            "proof",
            "--request-id",
            "req-child",
            "--json",
        ],
    );
    let waiting = |step: &str| -> (RunStepId, u64) {
        wait_for(|| {
            db.query_row(
                "SELECT s.id,s.stop_generation FROM run_steps s JOIN standing_runs r USING(run_id)
                 WHERE r.task_id=?1 AND r.step=?2 AND s.stop_kind='checkpoint'
                   AND s.ended_at IS NULL",
                [child.as_str(), step],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
            )
            .ok()
            .map(|(id, generation)| (RunStepId::parse(&id).unwrap(), generation as u64))
        })
    };
    let request =
        |operation| -> anyhow::Result<Value> { Ok(Connection::open()?.request(operation)?.result) };
    let reply = |(stop, generation): &(RunStepId, u64), session: Option<&LfSessionId>| {
        request(Operation::Write(Write::CheckpointReply {
            directory: path.to_owned(),
            reply: CheckpointReplyRequest {
                run_step_id: stop.clone(),
                generation: *generation,
                value: "continue".into(),
            },
            session: session.cloned(),
        }))
    };
    let ready = || -> Vec<RunStepId> {
        let list: ReadyList =
            serde_json::from_value(request(Operation::Read(Read::ReadyList)).unwrap()).unwrap();
        list.items
            .into_iter()
            .filter_map(|item| match item.kind {
                ReadyItemKind::Checkpoint { checkpoint } => Some(checkpoint.run_step_id),
                _ => None,
            })
            .collect()
    };
    let child_state = || -> WorkState {
        let state: MachineState =
            serde_json::from_value(request(Operation::Read(Read::MachineStateGet)).unwrap())
                .unwrap();
        state
            .works
            .into_iter()
            .find(|state| state.work_id.as_str() == child)
            .expect("a Work with a live Run is on its Machine")
    };

    let review = waiting("review");
    let state = child_state();
    assert!(!state.open);
    assert_eq!(
        state
            .checkpoints
            .iter()
            .map(|checkpoint| (&checkpoint.run_step_id, &checkpoint.addressee))
            .collect::<Vec<_>>(),
        [(&review.0, &parent_session)],
        "the closed child's checkpoint is the open parent's Session's"
    );
    assert!(
        ready().is_empty(),
        "a checkpoint for a Session is not the person's"
    );
    let answered: CheckpointReplyResult =
        serde_json::from_value(reply(&review, Some(&session)).unwrap()).unwrap();
    let CheckpointReplyResult::Accepted { answer } = answered else {
        panic!("the addressed Session answers: {answered:?}");
    };
    assert_eq!(answer.answered_by, parent_session);

    let second = waiting("second");
    // Subscribers learn of the opening without asking again.
    let mut watcher = Connection::open().unwrap();
    let ready_feed = watcher.subscribe(Read::ReadyList, None).unwrap();
    let state_feed = watcher.subscribe(Read::MachineStateGet, None).unwrap();
    let mut next =
        |feed: &str| watcher.reading(feed).unwrap().expect("a live feed")["body"].clone();
    assert_eq!(next(&ready_feed)["items"], serde_json::json!([]));
    next(&state_feed);
    open(&child, true);
    let opened: ReadyList = serde_json::from_value(next(&ready_feed)).unwrap();
    assert!(
        matches!(&opened.items[..], [item] if matches!(&item.kind,
            ReadyItemKind::Checkpoint { checkpoint } if checkpoint.run_step_id == second.0)),
        "ready.list --subscribe delivers the opened child's checkpoint: {opened:?}"
    );
    let state: MachineState = serde_json::from_value(next(&state_feed)).unwrap();
    assert!(
        state
            .works
            .iter()
            .any(|work| work.work_id.as_str() == child && work.open),
        "machine.state --subscribe delivers the opening"
    );
    assert!(child_state().open);
    assert_eq!(
        ready().as_slice(),
        std::slice::from_ref(&second.0),
        "the opened child's checkpoint is the person's"
    );
    let late = reply(&second, Some(&session)).unwrap_err();
    let late = late.downcast_ref::<Error>().expect("typed refusal");
    assert_eq!(late.code, ErrorCode::Conflict);
    assert!(late.message.contains("addressed to the person"), "{late:?}");
    let answered: CheckpointReplyResult =
        serde_json::from_value(reply(&second, None).unwrap()).unwrap();
    let CheckpointReplyResult::Accepted { answer } = answered else {
        panic!("the person answers: {answered:?}");
    };
    assert_eq!(answer.answered_by, CheckpointParty::Person);
}

/// Demo step 3: a Session's resumable input, its one Work, and its provider
/// threads live in `loopflow.db`. With `history.db` deleted, the Session binds
/// once, resumes its captured thread, and owns every thread it switches to;
/// no other Session can claim one.
#[test]
fn a_session_binds_once_resumes_and_owns_its_threads_without_history() {
    let home = tempfile::Builder::new()
        .prefix("lf-step4-")
        .tempdir_in("/tmp")
        .unwrap();
    let home = home.path().canonicalize().unwrap();
    let repo = TestRepo::new();
    let path = repo.path();
    let created = |title: &str| -> String {
        json_cli(path, &home, &["work", "create", title, "--json"])["task"]["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let work = created("Session proof");
    let other = created("Other proof");
    let (session, thread) = support::stopped_claude_conversation(&home, path);
    let db = rusqlite::Connection::open(home.join("loopflow.db")).unwrap();
    let captured: i64 = db
        .query_row(
            "SELECT count(*) FROM session_inputs WHERE session_id=?1 AND provider_thread=?2",
            [&session, &thread],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(captured, 1, "the unbound Session's input is in loopflow.db");
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(home.join(format!("history.db{suffix}")));
    }

    let bind = |task: &str| {
        isolated_lf(
            path,
            &home,
            &["session", "bind", &session, "--task", task, "--json"],
        )
        .wait_with_output()
        .unwrap()
    };
    let bound = bind(&work);
    assert!(bound.status.success(), "{bound:?}");
    let bound: Value = serde_json::from_slice(&bound.stdout).unwrap();
    assert_eq!(bound["work"], work.as_str(), "{bound}");
    let rebound = bind(&other);
    let rebound = String::from_utf8_lossy(&rebound.stderr);
    assert!(rebound.contains("already belongs to"), "{rebound}");
    let refused = db
        .execute(
            "UPDATE agent_sessions SET task_id=?1 WHERE id=?2",
            [&other, &session],
        )
        .unwrap_err();
    assert!(
        refused.to_string().contains("binding is permanent"),
        "{refused}"
    );

    let lf_path = format!("{}:/usr/bin:/bin", home.join("bin").display());
    let server = MachineServer::start_with_path(env!("CARGO_BIN_EXE_lf"), &home, &lf_path);
    let steered = isolated_lf(path, &home, &["steer", &session, "RESUME_WITHOUT_HISTORY"])
        .wait_with_output()
        .unwrap();
    assert!(steered.status.success(), "{steered:?}");
    let given = support::first_inputs(&home, 1);
    assert!(given.contains("RESUME_WITHOUT_HISTORY"), "{given}");
    assert_eq!(
        std::fs::read_to_string(home.join("resumed-thread"))
            .unwrap()
            .trim(),
        thread,
        "the captured input resumes its thread with history.db gone"
    );
    drop(server);

    let next = uuid::Uuid::new_v4().to_string();
    db.execute(
        "UPDATE agent_sessions SET provider_thread=?2 WHERE id=?1",
        [&session, &next],
    )
    .unwrap();
    let threads: Vec<String> = db
        .prepare(
            "SELECT provider_thread FROM session_threads WHERE session_id=?1
             ORDER BY provider_thread",
        )
        .unwrap()
        .query_map([&session], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let mut expected = vec![thread.clone(), next.clone()];
    expected.sort();
    assert_eq!(threads, expected, "one Session, two sequential threads");

    let (stranger, _, _) = support::prepare_conversation(&home, path, "claude", "Stranger");
    for claimed in [&thread, &next] {
        let stolen = db
            .execute(
                "UPDATE agent_sessions SET provider_thread=?2 WHERE id=?1",
                [&stranger, claimed],
            )
            .unwrap_err();
        assert!(
            stolen.to_string().contains("belongs to another Session"),
            "{stolen}"
        );
    }
}

#[test]
fn multi_machine_reads_preserve_a_disconnected_checkpoint() {
    use loopflow_execution::machine::ssh::sh_quote;
    use loopflow_execution::store::{machines, open_ephemeral_store, StorageConfig};
    use loopflow_model::durable::MachineId;
    use std::fs;

    let homes = tempfile::tempdir().unwrap();
    let homes = homes.path().canonicalize().unwrap();
    let laptop = homes.join("laptop");
    let mini = homes.join("mini");
    support::seed_store(&laptop);
    support::seed_store(&mini);
    let lf = env!("CARGO_BIN_EXE_lf");
    let ssh = format!(
        r#"#!/bin/sh
while [ "$1" != -- ]; do shift; done
case "$2" in
    early) exec 1>&- ;;
    silent) ;;
    mini) ;;
    *) exit 99 ;;
esac
if [ "$2" != mini ]; then
    while IFS= read -r line; do :; done
    exit
fi
[ ! -e {down} ] || exit 255
export HOME={home} LF_HOME={home}
exec {lf} server connect
"#,
        home = sh_quote(mini.to_str().unwrap()),
        down = sh_quote(homes.join("down").to_str().unwrap()),
        lf = sh_quote(lf),
    );
    let _env = support::EnvGuard::with_home(&[("ssh", &ssh)], Some(&laptop));
    std::env::set_var("LF_HOME", &laptop);
    let path = std::env::var("PATH").unwrap();

    let store_at = |home: &Path| {
        loopflow_execution::runtime::block_on(open_ephemeral_store(&StorageConfig::Sqlite {
            path: home.join("loopflow.db"),
        }))
        .unwrap()
    };
    let store = store_at(&laptop);
    let laptop_id = machines::local_machine(&store.sqlite).unwrap().id;
    let mini_id = machines::local_machine(&store_at(&mini).sqlite).unwrap().id;
    let peer = machines::add_machine(&store.sqlite, &mini_id, "mini", "Studio Mini").unwrap();
    let ended = MachineId::new();
    machines::add_machine(&store.sqlite, &ended, "ended", "Returned rental").unwrap();
    rusqlite::Connection::open(laptop.join("loopflow.db"))
        .unwrap()
        .execute(
            r#"INSERT INTO rentals(id,ondemand,provider,provider_name,by_hand,hardware,
                usd_per_hour,cap_usd,deadline,state,created_at,machine_id)
               VALUES('rent_ended','fixture','modal','fixture',0,
                '{"vcpus":2,"memory_gb":4,"disk_gb":8,"spot":false}',
                '1','10',100,'ended',1,?1)"#,
            [ended.as_str()],
        )
        .unwrap();

    let repo = TestRepo::new();
    let repo = repo.path();
    let laptop_server = MachineServer::start_with_path(lf, &laptop, &path);
    let mini_server = MachineServer::start(lf, &mini);
    let created = json_cli(repo, &mini, &["work", "create", "Remote review", "--json"]);
    let work = created["task"]["id"].as_str().unwrap();
    json_cli(
        repo,
        &mini,
        &[
            "run",
            work,
            "--flow",
            "- cmd: help work\n- checkpoint: review\n",
            "--json",
        ],
    );
    let one = |connection: &mut Connection, read| connection.query(read).unwrap().result;
    let has_waiting = |body: &Value| body["items"][0]["work_id"] == work;
    let mut direct = Connection::open_peer(&peer, None).unwrap();
    wait_for(|| {
        let ready = one(&mut direct, Read::ReadyList);
        has_waiting(&ready).then_some(())
    });
    assert_eq!(
        one(&mut direct, Read::MachineStateGet)["machine"]["id"],
        mini_id.as_str()
    );
    for read in [Read::MachinesReady, Read::MachinesState] {
        for failure in [
            direct.query(&read).unwrap_err(),
            direct.subscribe(&read, None).unwrap_err(),
        ] {
            assert_eq!(
                failure.downcast_ref::<Error>().unwrap().code,
                ErrorCode::Invalid
            );
        }
    }
    drop(direct);

    let mut viewer = Connection::open().unwrap();
    viewer
        .set_read_timeout(Some(Duration::from_secs(12)))
        .unwrap();
    let initial = one(&mut viewer, Read::MachinesReady);
    assert_eq!(initial.as_array().unwrap().len(), 2, "{initial}");
    assert_eq!(initial[0]["value"]["machine"]["id"], laptop_id.as_str());
    assert_eq!(initial[1]["value"]["machine"]["label"], "Studio Mini");
    assert!(has_waiting(&initial[1]["value"]));
    let text = read(repo, &laptop, &["machine", "ready"], None);
    assert!(text.contains("Studio Mini\n"), "{text}");
    assert!(
        text.contains("review is waiting for your answer."),
        "{text}"
    );
    assert!(
        text.contains(&format!("lf --machine {mini_id} run answer")),
        "{text}"
    );
    let cli = json_cli(
        repo,
        &laptop,
        &["machine", "state", "--json", "--subscribe"],
    );
    assert_eq!(cli["body"][0]["kind"], "live");
    let waiting =
        |entry: &Value| entry["value"]["works"][0]["checkpoints"][0]["question"] == "review";

    let ready_feed = viewer.subscribe(Read::MachinesReady, None).unwrap();
    let state_feed = viewer.subscribe(Read::MachinesState, None).unwrap();
    let mut selected = Connection::open().unwrap();
    let selection = selected
        .subscribe(Read::MachinesReady, Some(vec!["kind".into()]))
        .unwrap();
    assert_eq!(
        selected.reading(&selection).unwrap().unwrap()["body"][0],
        serde_json::json!({"kind":"live"})
    );
    let next = |connection: &mut Connection, feed: &str, kind: &str| loop {
        let frame = connection.reading(feed).unwrap().unwrap();
        if frame["body"][1]["kind"] == kind {
            break frame["body"][1].clone();
        }
    };
    let ready = next(&mut viewer, &ready_feed, "live");
    let state = next(&mut viewer, &state_feed, "live");
    assert!(has_waiting(&ready["value"]) && waiting(&state));

    fs::write(homes.join("down"), "").unwrap();
    drop(mini_server);
    let cached = next(&mut viewer, &ready_feed, "cached");
    assert_eq!(cached["value"], ready["value"]);
    assert_eq!(cached["at"], ready["value"]["observed_at"]);
    assert_eq!(
        next(&mut viewer, &state_feed, "cached")["value"],
        state["value"]
    );
    assert_eq!(one(&mut viewer, Read::MachinesReady)[1], cached);
    drop(viewer);
    drop(selected);

    let mut fresh = Connection::open().unwrap();
    let gone = wait_for(|| {
        let view = one(&mut fresh, Read::MachinesReady);
        (view[1]["kind"] == "unreachable").then(|| view[1].clone())
    });
    assert_eq!(gone["machine"]["id"], mini_id.as_str());
    assert!(gone["last_seen_at"].is_i64());
    fresh
        .set_read_timeout(Some(Duration::from_secs(12)))
        .unwrap();
    let feed = fresh.subscribe(Read::MachinesReady, None).unwrap();
    next(&mut fresh, &feed, "unreachable");
    let _mini_server = MachineServer::start(lf, &mini);
    fs::remove_file(homes.join("down")).unwrap();
    assert!(has_waiting(&next(&mut fresh, &feed, "live")["value"]));

    // A silent SSH pipe and a pipe whose stdout closes before the process
    // exits both consume the same deadline, in parallel.
    for route in ["early", "silent"] {
        machines::add_machine(&store.sqlite, &MachineId::new(), route, route).unwrap();
    }
    loop {
        let frame = fresh.reading(&feed).unwrap().unwrap();
        if frame["body"]
            .as_array()
            .is_some_and(|readings| readings.len() == 4)
        {
            break;
        }
    }
    let began = Instant::now();
    let state_feed = fresh.subscribe(Read::MachinesState, None).unwrap();
    let first = fresh.reading(&state_feed).unwrap().unwrap();
    assert!(began.elapsed() < Duration::from_secs(2), "{first}");
    assert_eq!(first["body"][0]["kind"], "live");
    assert!(first["body"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["reason"] == "Connecting…"));

    let began = Instant::now();
    let all = one(&mut fresh, Read::MachinesReady);
    assert!(began.elapsed() < Duration::from_secs(4), "{all}");
    assert_eq!(all[0]["kind"], "live");
    let all_readings = all.as_array().unwrap();
    assert_eq!(all_readings.len(), 4);
    let peers: Vec<_> = all_readings[1..]
        .iter()
        .map(|entry| {
            entry["machine"]["id"]
                .as_str()
                .or_else(|| entry["value"]["machine"]["id"].as_str())
                .unwrap()
        })
        .collect();
    assert!(peers.windows(2).all(|ids| ids[0] < ids[1]), "{all}");
    assert_eq!(
        all.as_array()
            .unwrap()
            .iter()
            .filter(|entry| entry["kind"] == "unreachable")
            .count(),
        2,
        "{all}"
    );
    drop(fresh);
    drop(laptop_server);

    // With the resident server stopped, the CLI reads its own store and goes
    // straight to registered peers.
    let output = std::process::Command::new(lf)
        .env_clear()
        .env("HOME", &laptop)
        .env("LF_HOME", &laptop)
        .env("PATH", path)
        .current_dir(repo)
        .args(["machine", "ready", "--json"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let offline: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(offline
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| has_waiting(&entry["value"])));
}
