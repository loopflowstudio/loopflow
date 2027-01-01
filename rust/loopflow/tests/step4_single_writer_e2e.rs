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
    CheckpointParty, CheckpointReplyRequest, CheckpointReplyResult, FlowSelector, FlowSource,
    MachineState, Run, RunAdmitRequest, RunAdmitResult, RunState, RunStepState, Stop,
    WorkAttendance, WorkExecution, WorkExecutionStatus, WorkspaceList,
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

/// `lf run pause RUN_ID` holds the Work whose current Run it names, through the
/// real binary (the rewrite from Run to Work happens in `main`, not in a unit).
#[test]
fn run_pause_names_the_run_and_holds_its_work() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let home = home.path().canonicalize().unwrap();
    std::env::set_var("LF_HOME", &home);
    support::seed_store(&home);
    let repo = TestRepo::new();
    repo.create_file(
        ".lf/graphs/proof.yaml",
        "- cmd: flow show proof\n- breakpoint: review\n",
    );
    repo.stage_all();
    repo.commit("A Graph which runs one command then waits");
    repo.push();
    let path = repo.path();
    let created = json_cli(path, &home, &["work", "create", "Pause proof", "--json"]);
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
    let run_id: String = wait_for(|| {
        db.query_row(
            "SELECT run_id FROM primary_runs WHERE task_id=?1",
            [work.as_str()],
            |r| r.get(0),
        )
        .ok()
    });
    let paused = read(path, &home, &["run", "pause", &run_id], None);
    assert!(paused.contains("paused"), "{paused}");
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
        "- cmd: flow show proof\n- breakpoint: review\n- breakpoint: second\n",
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
                "SELECT s.id,s.stop_generation FROM run_steps s JOIN primary_runs r USING(run_id)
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
            "SELECT run_id FROM primary_runs WHERE task_id=?1",
            [work.as_str()],
            |r| r.get(0),
        )
        .unwrap();
    // The Workspace's primary Run holds its slot while it waits.
    let second_admission = Connection::open()
        .unwrap()
        .request(Operation::Write(Write::RunAdmit(RunAdmitRequest {
            creation_id: "req-2".into(),
            work_id: loopflow_model::id::WorkId::parse(&work).unwrap(),
            machine: None,
            flow: Some(FlowSelector::Named {
                name: "proof".into(),
            }),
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
        second_admission.to_string().contains(&run_id),
        "the refusal names the active Run: {second_admission:?}"
    );
    let reply_by = |generation, value: &str, session: Option<LfSessionId>| {
        Operation::Write(Write::RunAnswer {
            work_id: None,
            machine: None,
            reply: CheckpointReplyRequest {
                run_step_id: stop.clone(),
                generation,
                reason: None,
                value: value.into(),
            },
            session_id: session,
        })
    };
    let reply = |generation, value: &str| reply_by(generation, value, None);

    let mut first = Connection::open().unwrap();
    // The Work has no open parent, so its checkpoint waits for the person.
    let ready = |connection: &mut Connection| -> Vec<(String, RunStepId, CheckpointParty)> {
        let state: MachineState =
            serde_json::from_value(connection.query(ready_state()).unwrap().result).unwrap();
        state
            .works
            .into_iter()
            .flat_map(|work| {
                work.checkpoints.into_iter().map(move |checkpoint| {
                    (
                        work.work_id.to_string(),
                        checkpoint.run_step_id,
                        checkpoint.addressee,
                    )
                })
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
    assert_eq!(
        refused("continue", Some(generation + 1)),
        ErrorCode::Conflict
    );
    // `review` closes no loop, so only the step's own proposal answers it.
    assert_eq!(refused("advance", Some(generation)), ErrorCode::Invalid);

    // Continuing the paused Run must release its hold before starting the next step.
    let paused = read(path, &home, &["run", "pause", &run_id], None);
    assert!(paused.contains("paused"), "{paused}");
    let barrier = std::sync::Barrier::new(2);
    // A reply that names no generation races one that does.
    let race = |connection: &mut Connection, generation| -> CheckpointReplyResult {
        barrier.wait();
        serde_json::from_value(
            connection
                .request(reply(generation, "continue"))
                .unwrap()
                .result,
        )
        .unwrap()
    };
    let mut second = Connection::open().unwrap();
    let (left, right) = std::thread::scope(|scope| {
        let other = scope.spawn(|| race(&mut second, None));
        (race(&mut first, Some(generation)), other.join().unwrap())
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
            "SELECT run_id FROM primary_runs WHERE task_id=?1",
            [work.as_str()],
            |r| r.get::<_, String>(0),
        )
        .unwrap(),
        run_id,
        "answering advances the same Run"
    );
    let run: Run = serde_json::from_value(
        first
            .request(Operation::Read(Read::RunShow {
                run_id: RunId::from_raw(run_id.as_str()),
                work_id: None,
                machine: None,
            }))
            .unwrap()
            .result,
    )
    .unwrap();
    assert_eq!(run.status.state, RunState::Waiting);
    assert_eq!(run.status.current_step_id.as_ref(), Some(&next));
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
            let Stop::Checkpoint(stop) = step.stop.as_ref()? else {
                return None;
            };
            Some((
                step.name.as_str(),
                step.state,
                stop.answer
                    .as_ref()
                    .map(|answer| answer.answered_value.as_str()),
            ))
        })
        .collect();
    assert_eq!(
        stops,
        [
            ("review", RunStepState::Succeeded, Some("continue")),
            ("second", RunStepState::Waiting, None),
        ],
        "run.show shows the answered stop and the one the Run waits at"
    );
    let missing = first
        .request(Operation::Read(Read::RunShow {
            run_id: RunId::from_raw("run_ffffffffffffffffffffffffffffffff"),
            work_id: None,
            machine: None,
        }))
        .unwrap_err();
    assert_eq!(
        missing.downcast_ref::<Error>().expect("typed refusal").code,
        ErrorCode::NotFound
    );
    let late: CheckpointReplyResult = serde_json::from_value(
        first
            .request(reply(Some(generation), "iterate"))
            .unwrap()
            .result,
    )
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

    let attend = |attended: bool| {
        Operation::Write(Write::WorkAttend {
            work_id: WorkId::parse(&work).unwrap(),
            attended,
            machine: None,
        })
    };
    let mut open = |attended: bool| -> WorkExecution {
        let answer = first.request(attend(attended)).unwrap().result;
        serde_json::from_value::<WorkAttendance>(answer)
            .unwrap()
            .execution
    };
    let state = || -> WorkExecution {
        let state: MachineState = serde_json::from_value(
            Connection::open()
                .unwrap()
                .request(Operation::Read(machine_state()))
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
    assert!(!closed.attended);
    let opened = open(true);
    assert!(opened.attended);
    assert_eq!(opened.status, WorkExecutionStatus::Waiting);
    assert_eq!(open(true), opened);
    let shown = state();
    assert!(shown.attended, "machine.state shows the Work open");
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
    assert!(!open(false).attended);
    assert!(!state().attended, "closing is the same one fact");
    // The server dies after the attend commits and before it remembers the
    // answer, another client closes, and the first client retries.
    first.request_with_key(attend(true), "attend-1").unwrap();
    first.request_with_key(attend(false), "close-1").unwrap();
    let forgotten = db
        .execute(
            "DELETE FROM command_answers WHERE request_id='attend-1'",
            [],
        )
        .unwrap();
    assert_eq!(forgotten, 1);
    let retried = first.request_with_key(attend(true), "attend-1").unwrap();
    assert_eq!(retried.result["execution"]["attended"], false);
    assert!(!state().attended);
    // The retry advanced nothing, and still names what a reading must have seen.
    let read: MachineState = serde_json::from_value(
        first
            .request(Operation::Read(machine_state()))
            .unwrap()
            .result,
    )
    .unwrap();
    let fence = retried.revisions.expect("a write answers with revisions");
    assert_eq!(fence.0.get("planning"), read.read_at.0.get("planning"));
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
        let ready: MachineState = serde_json::from_value(
            json_cli(path, &home, &["ready", "--json"])["machines"][0]["reading"]["value"].take(),
        )
        .unwrap();
        assert!(ready
            .works
            .iter()
            .all(|work| work.status == WorkExecutionStatus::Waiting && !work.failed));
        ready
            .works
            .into_iter()
            .find(|work| work.work_id == admitted.work_id)?
            .checkpoints
            .into_iter()
            .find(|stop| stop.addressee == CheckpointParty::Person)
    });
    let cli_workspaces: WorkspaceList =
        serde_json::from_value(json_cli(path, &home, &["wt", "ls", "--json"])).unwrap();
    let served_workspaces: WorkspaceList = serde_json::from_value(
        Connection::open()
            .unwrap()
            .request(Operation::Read(Read::WorkspaceList {
                work_id: None,
                machine: None,
            }))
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
    let detail = json_cli(checkout, &home, &["work", "show", work, "--json"]);
    assert_eq!(
        detail["execution"]["primary_run"]["id"],
        admitted.run_id.as_str()
    );
    assert_eq!(
        detail["execution"]["workspaces"][0]["id"],
        workspace.id.as_str()
    );
    let plain = read(checkout, &home, &["work", "show", work], None);
    assert!(plain.contains(admitted.run_id.as_str()), "{plain}");
    assert!(plain.contains(&workspace.path), "{plain}");
    let run_id = admitted.run_id.as_str();
    let status = || -> Run {
        serde_json::from_value(json_cli(path, &home, &["run", "show", run_id, "--json"])).unwrap()
    };
    let check_listing = |run: &Run| {
        assert_eq!(run.status.id, admitted.run_id);
        let expected = serde_json::json!([{
            "run_id": run_id,
            "state": run.status.state,
            "sentence": run.sentence,
        }]);
        for args in [
            &["run", "ls", "--json"][..],
            &["run", "ls", "--work", work, "--json"],
        ] {
            let page = json_cli(path, &home, args);
            assert_eq!(page, serde_json::json!({"entries": expected, "next": null}));
        }
        let list = read(path, &home, &["run", "ls", "--work", work], None);
        assert_eq!(list.trim_end(), format!("{run_id}  {}", run.sentence));
    };
    let waiting = status();
    assert_eq!(waiting.status.state, RunState::Waiting);
    assert_eq!(
        json_cli(path, &home, &["run", "show", run_id, "--json"]),
        serde_json::to_value(&waiting).unwrap()
    );
    assert_eq!(waiting.steps[0].exit_code, Some(0));
    assert_eq!(waiting.steps.last().unwrap().exit_code, None);
    check_listing(&waiting);

    let inventory = json_cli(path, &home, &["work", "ls", "--state", "waiting", "--json"]);
    let state = json_cli(path, &home, &["machine", "state", "--json"]);
    let id = admitted.work_id.as_str();
    let row = inventory
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["task"]["id"] == id)
        .expect("a checkpoint for a person is waiting in the Work inventory");
    assert_eq!(row["lifecycle"], "waiting");
    let execution = state["machines"][0]["reading"]["value"]["works"]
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
    assert!(read(path, &home, &["ready"], None).contains(&format!("--generation {generation}")));
    let answer = || -> CheckpointReplyResult {
        serde_json::from_value(json_cli(
            path,
            &home,
            &["run", step, "--generation", &generation, "--json"],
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
        (run.status.state == RunState::Ended).then_some(run)
    });
    check_listing(&ended);
    // The command `lf ready` printed, pasted again, reads the same answer.
    assert_eq!(
        json_cli(
            path,
            &home,
            &["run", work, "--generation", &generation, "--json"]
        )["kind"],
        "already_answered"
    );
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

    // A launch can fail before it has an exit status. An exited tool can
    // have a code without an explanation. Neither should erase the other.
    let db = rusqlite::Connection::open(home.join("loopflow.db")).unwrap();
    let first = &ended.steps[0].id;
    let last = &ended.steps.last().unwrap().id;
    let session = LfSessionId::from("session_00000000000040008000000000000042");
    db.execute(
        "UPDATE run_steps SET session_id=?1,exit_code=NULL,error='provider did not start' WHERE id=?2",
        rusqlite::params![session.as_str(), first.as_str()],
    ).unwrap();
    db.execute(
        "UPDATE run_steps SET exit_code=42,error=NULL WHERE id=?1",
        [last.as_str()],
    )
    .unwrap();
    let failed = status();
    for step in [&failed.steps[0], failed.steps.last().unwrap()] {
        assert_eq!(step.state, RunStepState::Failed);
    }
    assert_eq!(failed.steps[0].session_id.as_ref(), Some(&session));
    assert_eq!(failed.steps[0].exit_code, None);
    assert_eq!(
        failed.steps[0].error.as_deref(),
        Some("provider did not start")
    );
    assert_eq!(failed.steps.last().unwrap().exit_code, Some(42));
    assert_eq!(failed.steps.last().unwrap().error, None);
    let plain = read(path, &home, &["run", "show", run_id], None);
    assert!(plain.contains(session.as_str()), "{plain}");
    assert!(plain.contains("provider did not start"), "{plain}");
    assert!(plain.contains("exit 42"), "{plain}");
}

fn waiting_step(repo: &Path, home: &Path, run: &str, generation: u64) -> String {
    wait_for(|| {
        let detail: Run =
            serde_json::from_value(json_cli(repo, home, &["run", "show", run, "--json"])).unwrap();
        detail.steps.into_iter().find_map(|step| match step.stop {
            Some(Stop::Checkpoint(stop)) if step.state == RunStepState::Waiting => {
                assert_eq!(stop.generation, generation);
                assert!(stop.answer.is_none());
                Some(step.id.to_string())
            }
            _ => None,
        })
    })
}

fn rejected(output: std::process::Output) -> String {
    assert!(!output.status.success(), "{output:?}");
    String::from_utf8(output.stderr).unwrap()
}

#[test]
fn checkpoint_addresses_after_reopening_work() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let home = home.path().canonicalize().unwrap();
    std::env::set_var("LF_HOME", &home);
    support::seed_store(&home);
    let repo = TestRepo::new();
    let path = repo.path();
    let _server = Server::start(path, &home);
    let cli = |args: &[&str]| json_cli(path, &home, args);
    let created = cli(&["work", "create", "Reopen review", "--json"]);
    let work = created["task"]["id"].as_str().unwrap();
    let flow = "- cmd: help work\n- checkpoint: review\n- checkpoint: verify\n";
    let admitted = cli(&["run", work, "--flow", flow, "--json"]);
    let run = admitted["run_id"].as_str().unwrap();
    let first = waiting_step(path, &home, run, 1);
    let receipt = cli(&["run", &format!("{run}@1"), "--json"]);
    assert_eq!(receipt["kind"], "accepted");
    let second = waiting_step(path, &home, run, 2);
    read(path, &home, &["work", "abandon", work], None);
    read(path, &home, &["work", "reopen", work], None);
    let restored = waiting_step(path, &home, run, 3);
    assert_ne!(restored, second);

    for replay in [
        cli(&["run", &format!("{run}@1"), "--json"]),
        cli(&["run", work, "--generation", "1", "--json"]),
        cli(&["run", &first, "--generation", "1", "--json"]),
    ] {
        assert_eq!(replay["kind"], "already_answered");
        assert_eq!(replay["answer"], receipt["answer"]);
    }
    for args in [
        &["run", &format!("{run}@2")][..],
        &["run", work, "--generation", "2"],
        &["run", &second, "--generation", "2"],
    ] {
        let stale = rejected(isolated_lf(path, &home, args).wait_with_output().unwrap());
        assert!(
            stale.contains(&format!("Checkpoint {second} no longer waits")),
            "{stale}"
        );
    }
    assert_eq!(waiting_step(path, &home, run, 3), restored);
    let show = read(path, &home, &["run", "show", run], None);
    for text in [
        format!("{first} · generation 1 · answered continue"),
        format!("{second} · generation 2"),
        format!("{restored} · generation 3"),
    ] {
        assert!(show.contains(&text), "{show}");
    }
    let answer = cli(&["run", &format!("{run}@3"), "--json"]);
    assert_eq!(answer["kind"], "accepted");
    assert_eq!(answer["answer"]["run_step_id"], restored);
    let replay = cli(&["run", &restored, "--generation", "3", "--json"]);
    assert_eq!(replay["kind"], "already_answered");
    assert_eq!(replay["answer"], answer["answer"]);
    assert_eq!(
        cli(&["run", "show", run, "--json"])["status"]["state"],
        "ended"
    );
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
            let ready: MachineState = serde_json::from_value(
                json_cli(path, home, &["ready", "--json"])["machines"][0]["reading"]["value"]
                    .take(),
            )
            .unwrap();
            ready
                .works
                .into_iter()
                .find(|entry| entry.work_id.as_str() == work)?
                .checkpoints
                .into_iter()
                .find(|stop| stop.addressee == CheckpointParty::Person)
        });
        let kind = if title == "Named" {
            read(path, home, &["run", work], None);
            "already_answered"
        } else {
            "accepted"
        };
        let reply = json_cli(
            path,
            home,
            &[
                "run",
                ready.run_step_id.as_str(),
                "--generation",
                &ready.generation.to_string(),
                "--json",
            ],
        );
        assert_eq!(reply["kind"], kind);
        assert_eq!(reply["answer"]["answered_value"], "continue");
        let run_id = admitted["run_id"].as_str().unwrap();
        let run = json_cli(path, home, &["run", "show", run_id, "--json"]);
        assert_eq!(run["status"]["state"], "ended");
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
    repo.create_file(".lf/graphs/proof.yaml", "- cmd: flow show proof\n");
    repo.stage_all();
    repo.commit("A Graph an ephemeral Flow's command can show");
    repo.push();
    let path = repo.path();
    let created = json_cli(path, &home, &["work", "create", "Flow proof", "--json"]);
    let work = created["task"]["id"].as_str().unwrap().to_owned();
    let _server = Server::start(path, &home);
    let mut connection = Connection::open().unwrap();
    let admit = |yaml: &str| {
        Operation::Write(Write::RunAdmit(RunAdmitRequest {
            creation_id: "flow-1".into(),
            work_id: loopflow_model::id::WorkId::parse(&work).unwrap(),
            machine: None,
            flow: Some(FlowSelector::Inline { yaml: yaml.into() }),
            from: None,
            agent: None,
            approve: false,
        }))
    };
    let admitted: loopflow_model::contract::RunAdmitResult = serde_json::from_value(
        connection
            .request(admit("- cmd: flow show proof\n"))
            .unwrap()
            .result,
    )
    .unwrap();
    let run = wait_for(|| {
        let run: Run = serde_json::from_value(
            connection
                .request(Operation::Read(Read::RunShow {
                    run_id: admitted.run_id.clone(),
                    work_id: None,
                    machine: None,
                }))
                .unwrap()
                .result,
        )
        .unwrap();
        (run.status.state == RunState::Ended).then_some(run)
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
/// Session's to answer and stays off the Ready filter; once the person opens the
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
        "- cmd: flow show proof\n- breakpoint: review\n- breakpoint: second\n",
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
    let mut open = |work: &str, attended: bool| {
        connection
            .request(Operation::Write(Write::WorkAttend {
                work_id: WorkId::parse(work).unwrap(),
                attended,
                machine: None,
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
                "SELECT s.id,s.stop_generation FROM run_steps s JOIN primary_runs r USING(run_id)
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
        request(Operation::Write(Write::RunAnswer {
            work_id: None,
            machine: None,
            reply: CheckpointReplyRequest {
                run_step_id: stop.clone(),
                generation: Some(*generation),
                reason: None,
                value: "continue".into(),
            },
            session_id: session.cloned(),
        }))
    };
    let ready = || -> Vec<RunStepId> {
        let state: MachineState =
            serde_json::from_value(request(Operation::Read(ready_state())).unwrap()).unwrap();
        state
            .works
            .into_iter()
            .flat_map(|work| work.checkpoints)
            .filter(|stop| stop.addressee == CheckpointParty::Person)
            .map(|stop| stop.run_step_id)
            .collect()
    };
    let child_state = || -> WorkExecution {
        let state: MachineState =
            serde_json::from_value(request(Operation::Read(machine_state())).unwrap()).unwrap();
        state
            .works
            .into_iter()
            .find(|state| state.work_id.as_str() == child)
            .expect("a Work with a live Run is on its Machine")
    };

    let review = waiting("review");
    let state = child_state();
    assert!(!state.attended);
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
    let show = read(path, &home, &["work", "show", &child], None);
    assert!(show.contains("Waiting checkpoint · review"), "{show}");
    let command = show
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("lf run ") && line.ends_with("--generation 1"))
        .unwrap_or_else(|| panic!("missing command in {show}"));
    let store = loopflow_execution::store::open_sqlite(&home.join("loopflow.db")).unwrap();
    store.save_checkpoint_notices(&session).unwrap();
    for source in [
        format!("breakpoint:{child}"),
        format!("checkpoint:{}", review.0),
    ] {
        let text: String = db
            .query_row(
                "SELECT text FROM steers WHERE source=?1",
                [&source],
                |row| row.get(0),
            )
            .unwrap();
        assert!(text.contains(command), "missing {command} in {text}");
    }
    assert!(!show.contains("    page: "), "{show}");
    let working = json_cli(path, &home, &["work", "ls", "--state", "working", "--json"]);
    let row = working
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["task"]["id"] == child)
        .expect("a Run waiting on a Session is still working");
    assert_eq!(row["lifecycle"], "working");
    assert_eq!(row["execution"]["primary_run"]["state"], "waiting");
    let waiting_rows = json_cli(path, &home, &["work", "ls", "--state", "waiting", "--json"]);
    assert!(waiting_rows
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["task"]["id"] != child));
    let answered: CheckpointReplyResult =
        serde_json::from_value(reply(&review, Some(&session)).unwrap()).unwrap();
    let CheckpointReplyResult::Accepted { answer } = answered else {
        panic!("the addressed Session answers: {answered:?}");
    };
    assert_eq!(answer.answered_by, parent_session);

    let second = waiting("second");
    // Subscribers learn of the opening without asking again.
    let mut watcher = Connection::open().unwrap();
    let ready_feed = watcher.subscribe(ready_state()).unwrap();
    let state_feed = watcher.subscribe(machine_state()).unwrap();
    let mut next =
        |feed: &str| watcher.reading(feed).unwrap().expect("a live feed")["body"].clone();
    assert_eq!(next(&ready_feed)["works"], serde_json::json!([]));
    next(&state_feed);
    open(&child, true);
    let opened: MachineState = serde_json::from_value(next(&ready_feed)).unwrap();
    assert!(
        matches!(&opened.works[..], [work] if work.attended && work.status == WorkExecutionStatus::Waiting
            && work.checkpoints.iter().any(|checkpoint| checkpoint.run_step_id == second.0)),
        "the filtered feed delivers the watched child's checkpoint: {opened:?}"
    );
    let state: MachineState = serde_json::from_value(next(&state_feed)).unwrap();
    assert!(
        state
            .works
            .iter()
            .any(|work| work.work_id.as_str() == child && work.attended),
        "machine.state --subscribe delivers the opening"
    );
    assert!(child_state().attended);
    assert_eq!(
        ready().as_slice(),
        std::slice::from_ref(&second.0),
        "the opened child's checkpoint is the person's"
    );
    // The address routes the checkpoint; it does not lock out another answerer.
    let answered: CheckpointReplyResult =
        serde_json::from_value(reply(&second, Some(&session)).unwrap()).unwrap();
    let CheckpointReplyResult::Accepted { answer } = answered else {
        panic!("a reply from the parent's Session lands after the child is opened: {answered:?}");
    };
    assert_eq!(answer.answered_by, parent_session);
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

fn cli_output(repo: &Path, home: &Path, path: &str, args: &[&str]) -> std::process::Output {
    std::process::Command::new(env!("CARGO_BIN_EXE_lf"))
        .env_clear()
        .env("HOME", home)
        .env("LF_HOME", home)
        .env("PATH", path)
        .current_dir(repo)
        .args(args)
        .output()
        .unwrap()
}

// Reproduce the old reopen trigger by appending a new step for the same
// arrival at generation 1. The original row and all receipts are immutable.
fn restore_legacy_checkpoint(home: &Path, previous: &str) -> String {
    let mut db = rusqlite::Connection::open(home.join("loopflow.db")).unwrap();
    let tx = db.transaction().unwrap();
    let closed = tx
        .execute(
            "UPDATE run_steps SET ended_at=unixepoch() WHERE id=?1 AND ended_at IS NULL",
            [previous],
        )
        .unwrap();
    assert_eq!(closed, 1);
    let step = tx
        .query_row(
            "INSERT INTO run_steps(run_id,started_at,stop_kind,stop_generation,stop_payload)
         SELECT run_id,unixepoch(),stop_kind,1,stop_payload FROM run_steps WHERE id=?1
         RETURNING id",
            [previous],
            |row| row.get(0),
        )
        .unwrap();
    tx.commit().unwrap();
    step
}

fn peer_environment(laptop: &Path, mini: &Path) -> support::EnvGuard {
    use loopflow_execution::machine::ssh::sh_quote;
    support::seed_store(laptop);
    support::seed_store(mini);
    // Run the actual SSH command, including the inspection hint, in mini's home.
    let lf = env!("CARGO_BIN_EXE_lf");
    std::fs::create_dir_all(mini.join(".local/bin")).unwrap();
    std::os::unix::fs::symlink(lf, mini.join(".local/bin/lf")).unwrap();
    let ssh = format!(
        r#"#!/bin/sh
for arg in "$@"; do command="$arg"; done
cd {home} || exit 1
[ ! -e offline ] || exit 255
exec env -i HOME={home} LF_HOME={home} PATH=/usr/bin:/bin bash -c "$command"
"#,
        home = sh_quote(mini.to_str().unwrap()),
    );
    let env = support::EnvGuard::with_home(&[("ssh", &ssh)], Some(laptop));
    std::env::set_var("LF_HOME", laptop);
    env
}

#[test]
fn pinned_attend_reaches_peer_repository_rows() {
    use loopflow_execution::store::{machines, open_sqlite};
    let homes = tempfile::tempdir_in("/tmp").unwrap();
    let laptop = homes.path().join("laptop");
    let mini = homes.path().join("mini");
    let _env = peer_environment(&laptop, &mini);
    let local = open_sqlite(&laptop.join("loopflow.db")).unwrap();
    let owner = open_sqlite(&mini.join("loopflow.db")).unwrap();
    let mini_id = machines::local_machine(&owner).unwrap().id;
    machines::add_machine(&local, &mini_id, "mini", "Studio Mini").unwrap();
    let lf = env!("CARGO_BIN_EXE_lf");
    let _mini = MachineServer::start(lf, &mini);
    let repo = TestRepo::new();
    let path = repo.path().canonicalize().unwrap();
    let created = json_cli(&path, &mini, &["work", "create", "Peer only", "--json"]);
    let repository = owner
        .repository_id(path.to_str().unwrap())
        .unwrap()
        .unwrap();
    let task = WorkId::parse(created["task"]["id"].as_str().unwrap()).unwrap();
    assert!(local.task(&task).unwrap().is_none());
    assert!(local.task(&WorkId::from(&repository)).unwrap().is_none());
    let _gateway = MachineServer::start_with_path(lf, &laptop, &std::env::var("PATH").unwrap());
    let mut client = Connection::open().unwrap();

    for work in [WorkId::from(repository), WorkId::personal_root(), task] {
        let toggle = |attended| Write::WorkAttend {
            work_id: work.clone(),
            attended,
            machine: Some(mini_id.clone()),
        };
        let check = |client: &mut Connection, attended: bool| {
            let state = client.query(machines_state()).unwrap().result;
            let machines = &state["machines"];
            assert_eq!(machines[1]["machine"], mini_id.as_str(), "{state}");
            for (index, expected) in [(0, false), (1, attended)] {
                let reading = &machines[index]["reading"];
                assert_eq!(reading["kind"], "live", "{reading}");
                let works = reading["value"]["works"].as_array().unwrap();
                assert_eq!(
                    works
                        .iter()
                        .any(|row| row["work_id"] == work.as_str() && row["attended"] == true),
                    expected,
                    "{reading}"
                );
            }
        };
        client.request(toggle(true)).unwrap();
        check(&mut client, true);
        let key = format!("close-{work}");
        let closed = client.request_with_key(toggle(false), &key).unwrap();
        assert_eq!(closed.result["machine_id"], mini_id.as_str());
        assert_eq!(closed.result["execution"]["attended"], false);
        assert_eq!(
            closed.revisions.unwrap().0["planning"],
            owner.planning_revision().unwrap()
        );
        check(&mut client, false);

        // Lose both cached answers so only the peer's atomic receipt survives.
        for home in [&laptop, &mini] {
            rusqlite::Connection::open(home.join("loopflow.db"))
                .unwrap()
                .execute("DELETE FROM command_answers WHERE request_id=?1", [&key])
                .unwrap();
        }
        owner.set_work_attended(&work, true, None).unwrap();
        let replay = client.request_with_key(toggle(false), &key).unwrap();
        assert_eq!(replay.result["execution"]["attended"], true);
        check(&mut client, true);
    }
    let missing = Write::WorkAttend {
        work_id: WorkId::new(),
        machine: Some(mini_id),
        attended: false,
    };
    let error = client.request(missing).unwrap_err();
    assert_eq!(
        error.downcast_ref::<Error>().unwrap().code,
        ErrorCode::NotFound
    );
}

#[test]
fn checkpoint_addresses_with_duplicate_history_here_and_on_a_peer() {
    use loopflow_execution::store::{machines, open_sqlite};
    use loopflow_storage::test_fixture::exchange;

    let homes = tempfile::tempdir_in("/tmp").unwrap();
    let laptop = homes.path().join("laptop");
    let mini = homes.path().join("mini");
    let lf = env!("CARGO_BIN_EXE_lf");
    let _env = peer_environment(&laptop, &mini);
    let path = std::env::var("PATH").unwrap();
    let local = open_sqlite(&laptop.join("loopflow.db")).unwrap();
    let owner = open_sqlite(&mini.join("loopflow.db")).unwrap();
    let mini_id = machines::local_machine(&owner).unwrap().id;
    machines::add_machine(&local, &mini_id, "mini", "Studio Mini").unwrap();
    let _mini = MachineServer::start(lf, &mini);
    let repo = TestRepo::new();
    let repo = &repo.path().canonicalize().unwrap();
    let here = |args: &[&str]| json_cli(repo, &mini, args);
    let created = here(&["work", "create", "Remote review", "--json"]);
    let work = created["task"]["id"].as_str().unwrap();
    read(repo, &mini, &["work", "claim", work], None);
    let dir = repo.to_str().unwrap();
    let identity = owner.repository_id(dir).unwrap().unwrap();
    read(repo, &laptop, &["repo", "--bind", identity.as_str()], None);
    exchange(&local, dir, &owner, dir);
    let remote = |args: &[&str]| {
        let output = cli_output(repo, &laptop, &path, args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let reply = |args: &[&str]| serde_json::from_str::<Value>(&remote(args)).unwrap();
    let refused_here =
        |args: &[&str]| rejected(isolated_lf(repo, &mini, args).wait_with_output().unwrap());
    let duplicate = |run: &str, previous: &str, within_run: bool| {
        let step = restore_legacy_checkpoint(&mini, previous);
        let exact = format!("lf run {step} --generation 1");
        let ready = read(repo, &mini, &["ready"], None);
        assert!(ready.contains(&exact), "{ready}");
        let ready = remote(&["ready"]);
        assert!(ready.contains(&format!("lf run {run}@1")), "{ready}");
        let check_here = |args: &[&str]| {
            let error = refused_here(args);
            assert!(error.contains(&format!("`lf run show {run}`")), "{error}");
            assert!(error.contains(&format!("`{exact}`")), "{error}");
        };
        let check_peer = |args: &[&str]| {
            let error = rejected(cli_output(repo, &laptop, &path, args));
            assert!(
                error.contains(&format!("`lf --machine {mini_id} run show {run}`")),
                "{error}"
            );
            assert!(
                error.contains(&format!("`{exact} --work {work}`")),
                "{error}"
            );
        };
        check_here(&["run", work, "--generation", "1"]);
        check_here(&["run", &format!("{work}@1")]);
        check_peer(&["run", work, "--generation", "1"]);
        if within_run {
            check_here(&["run", run, "--generation", "1"]);
            check_here(&["run", &format!("{run}@1")]);
            check_peer(&["run", &format!("{run}@1")]);
        }
        let show = remote(&["--machine", mini_id.as_str(), "run", "show", run]);
        assert!(
            show.contains(&format!("(Waiting) · {step} · generation 1")),
            "{show}"
        );
        step
    };

    let flow = "- cmd: help work\n- checkpoint: review\n";
    let admitted = here(&["run", work, "--flow", flow, "--json"]);
    let old = admitted["run_id"].as_str().unwrap();
    let first = waiting_step(repo, &mini, old, 1);
    let winner = here(&["run", &format!("{first}@1"), "--json"]);
    assert_eq!(winner["kind"], "accepted");

    // A different Flow starts at 2 even though this is its first checkpoint.
    let flow = "- cmd: help ws\n- checkpoint: publish\n- checkpoint: verify\n- checkpoint: ship\n";
    let admitted = here(&["run", work, "--flow", flow, "--json"]);
    let run = admitted["run_id"].as_str().unwrap();
    assert_ne!(run, old);
    let publish = waiting_step(repo, &mini, run, 2);
    let replay = reply(&["run", work, "--generation", "1", "--json"]);
    assert_eq!(replay["kind"], "already_answered");
    assert_eq!(replay["answer"], winner["answer"]);
    let publish = duplicate(run, &publish, false);
    read(repo, &mini, &["run", work], None);
    let verify = waiting_step(repo, &mini, run, 3);
    let receipt = reply(&["run", &format!("{run}@1"), "--json"]);
    assert_eq!(receipt["kind"], "already_answered");
    assert_eq!(here(&["run", &format!("{run}@1"), "--json"]), receipt);
    assert_eq!(receipt["answer"]["run_step_id"], publish);
    assert!(receipt["answer"]["answered_at"].is_number());
    assert_eq!(
        here(&["run", &format!("{first}@1"), "--json"])["answer"],
        winner["answer"]
    );

    // Now even the Run-scoped address collides. Only the exact step can answer.
    let verify = duplicate(run, &verify, true);
    assert_eq!(
        here(&["run", &publish, "--generation", "1", "--json"]),
        receipt
    );
    let exact = |step: &str| reply(&["run", step, "--generation", "1", "--work", work, "--json"]);
    assert_eq!(exact(&publish), receipt);
    let accepted = exact(&verify);
    assert_eq!(accepted["kind"], "accepted");
    assert_eq!(accepted["answer"]["run_step_id"], verify);
    assert_eq!(
        accepted["answer"]["answered_from"],
        machines::local_machine(&local).unwrap().id.as_str()
    );
    let ship = waiting_step(repo, &mini, run, 4);
    let again = exact(&verify);
    assert_eq!(again["kind"], "already_answered");
    assert_eq!(again["answer"], accepted["answer"]);
    assert_eq!(
        here(&["run", &verify, "--generation", "1", "--json"]),
        again
    );

    // Both matches are closed. Don't suggest answering the later ship step.
    let error = refused_here(&["run", &format!("{run}@1")]);
    assert!(error.contains(&format!("lf run show {run}")), "{error}");
    assert!(!error.contains("--generation"), "{error}");

    // A failed history read must leave the next step for an explicit reply.
    std::fs::write(mini.join("offline"), "").unwrap();
    let error = rejected(cli_output(
        repo,
        &laptop,
        &path,
        &["run", work, "--generation", "4"],
    ));
    assert!(
        error.contains("Cannot verify checkpoint history"),
        "{error}"
    );
    read(repo, &mini, &["run", run], None);
    assert_eq!(
        here(&["run", "show", run, "--json"])["status"]["state"],
        "ended"
    );
    assert_eq!(
        here(&["run", &format!("{ship}@4"), "--json"])["kind"],
        "already_answered"
    );
    assert_eq!(here(&["run", &format!("{publish}@1"), "--json"]), receipt);
}

#[test]
fn multi_machine_reads_and_forwarded_replies() {
    use loopflow_execution::machine::ssh::sh_quote;
    use loopflow_execution::machine::wire::{Secrets, Selection, Sender};
    use loopflow_execution::store::{machines, open_ephemeral_store, StorageConfig};
    use loopflow_model::durable::MachineId;
    use loopflow_model::plan::{PlanApplyRequest, SyncScope};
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
    let mini_store = store_at(&mini);
    let mini_id = machines::local_machine(&mini_store.sqlite).unwrap().id;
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
    let repo = &repo.path().canonicalize().unwrap();
    let laptop_server = MachineServer::start_with_path(lf, &laptop, &path);
    let mini_server = MachineServer::start(lf, &mini);
    let parent = json_cli(repo, &laptop, &["work", "create", "Parent Work", "--json"]);
    let parent = parent["task"]["id"].as_str().unwrap();
    let repo_path = repo.to_str().unwrap();
    let identity = store.sqlite.repository_id(repo_path).unwrap().unwrap();
    let scope = SyncScope::repository(identity.clone());
    read(repo, &mini, &["repo", "--bind", identity.as_str()], None);
    let share_plan = |from: &loopflow_storage::sqlite::SqliteStore,
                      to: &loopflow_storage::sqlite::SqliteStore,
                      sender: &MachineId| {
        let page = from
            .plan_records_since(repo_path, &scope, 0, 1_000_000)
            .unwrap();
        assert!(!page.more);
        let skipped = to
            .receive_plan_upload(
                repo_path,
                &PlanApplyRequest {
                    protocol_version: page.protocol_version,
                    scope: scope.clone(),
                    sender_machine: sender.clone(),
                    sender_seq: 1,
                    records: page.records,
                },
                &Default::default(),
                None,
            )
            .unwrap();
        assert!(skipped.is_empty(), "{skipped:?}");
    };
    share_plan(&store.sqlite, &mini_store.sqlite, &laptop_id);
    let created = json_cli(
        repo,
        &mini,
        &[
            "work",
            "create",
            "Remote review",
            "--parent",
            parent,
            "--json",
        ],
    );
    let work = created["task"]["id"].as_str().unwrap();
    read(repo, &mini, &["work", "claim", work], None);
    json_cli(
        repo,
        &mini,
        &[
            "run",
            work,
            "--flow",
            "- cmd: help work\n- checkpoint: review\n- checkpoint: verify\n",
            "--json",
        ],
    );
    let one = |connection: &mut Connection, read| connection.query(read).unwrap().result;
    let has_waiting = |body: &Value| body["works"][0]["work_id"] == work;
    let mut direct = Connection::open_peer(&peer, None).unwrap();
    let ready = wait_for(|| {
        let ready = one(&mut direct, ready_state());
        has_waiting(&ready).then_some(ready)
    });
    share_plan(&mini_store.sqlite, &store.sqlite, &mini_id);
    let checkpoint = &ready["works"][0]["checkpoints"][0];
    let reply = CheckpointReplyRequest {
        run_step_id: serde_json::from_value(checkpoint["run_step_id"].clone()).unwrap(),
        generation: Some(checkpoint["generation"].as_u64().unwrap()),
        reason: None,
        value: "continue".into(),
    };
    let work_id = WorkId::parse(work).unwrap();
    let change = |work, session| Write::RunAnswer {
        work_id: work,
        machine: None,
        reply: reply.clone(),
        session_id: session,
    };
    let reply_here = || change(Some(work_id.clone()), None);
    let readback = Read::CheckpointGet {
        run_step_id: reply.run_step_id.clone(),
        generation: reply.generation.unwrap(),
        work_id: Some(work_id.clone()),
        machine: Some(mini_id.clone()),
    };
    let preview = || loopflow_execution::machine::wire::ServerOperation::SteerPreview {
        target: loopflow_model::contract::SteerTarget::Work {
            work_id: work_id.clone(),
        },
        machine: None,
    };
    let sender = Sender {
        selection: Selection::capture(repo, None).unwrap(),
        repository: identity,
        secrets: Secrets::default(),
    };
    let refusal = |error: anyhow::Error, code| {
        let error = error.downcast::<Error>().unwrap();
        assert_eq!(error.code, code, "{error:?}");
        error.to_string()
    };
    assert_eq!(
        direct.welcome().machine.as_ref().unwrap()["id"],
        mini_id.as_str()
    );
    assert!(one(&mut direct, machine_state()).get("machine").is_none());
    // A forwarded preview must resolve its Work inside the named repository.
    refusal(
        direct
            .query_in(
                Some(loopflow_model::durable::RepositoryId::new()),
                preview(),
                None,
            )
            .unwrap_err(),
        ErrorCode::NotFound,
    );
    for read in [machines_ready(), machines_state()] {
        for failure in [
            direct.query(&read).unwrap_err(),
            direct.subscribe(&read).unwrap_err(),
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
    let initial = one(&mut viewer, machines_ready())["machines"].take();
    assert_eq!(viewer.query(&readback).unwrap().result["kind"], "waiting");
    assert_eq!(initial.as_array().unwrap().len(), 2, "{initial}");
    assert_eq!(initial[0]["machine"], laptop_id.as_str());
    assert_eq!(initial[1]["label"], "Studio Mini");
    assert!(has_waiting(&initial[1]["reading"]["value"]));
    assert_eq!(
        viewer.query(preview()).unwrap().result,
        Connection::open_on(&peer, sender.clone(), None)
            .unwrap()
            .query(preview())
            .unwrap()
            .result
    );
    assert!(refusal(
        viewer.request(change(None, None)).unwrap_err(),
        ErrorCode::NotFound,
    )
    .contains("--work"));
    let text = read(repo, &laptop, &["ready"], None);
    assert!(text.contains("Studio Mini\n"), "{text}");
    assert!(
        text.contains("review is waiting for your answer."),
        "{text}"
    );
    assert!(
        text.contains("lf run run_") && text.contains("@1"),
        "{text}"
    );
    let cli = json_cli(
        repo,
        &laptop,
        &["machine", "state", "--json", "--subscribe"],
    );
    assert_eq!(cli["body"]["machines"][0]["reading"]["kind"], "live");
    let waiting = |entry: &Value| {
        entry["reading"]["value"]["works"][0]["checkpoints"][0]["question"] == "review"
    };

    let ready_feed = viewer.subscribe(machines_ready()).unwrap();
    let state_feed = viewer.subscribe(machines_state()).unwrap();
    let next = |connection: &mut Connection, feed: &str, kind: &str| loop {
        let frame = connection.reading(feed).unwrap().unwrap();
        if frame["body"]["machines"][1]["reading"]["kind"] == kind {
            break frame["body"]["machines"][1].clone();
        }
    };
    let ready = next(&mut viewer, &ready_feed, "live");
    let state = next(&mut viewer, &state_feed, "live");
    assert!(has_waiting(&ready["reading"]["value"]) && waiting(&state));

    fs::write(homes.join("down"), "").unwrap();
    drop(mini_server);
    let cached = next(&mut viewer, &ready_feed, "cached");
    assert_eq!(cached["reading"]["value"], ready["reading"]["value"]);
    assert_eq!(
        cached["reading"]["at"],
        ready["reading"]["value"]["observed_at"]
    );
    assert_eq!(
        next(&mut viewer, &state_feed, "cached")["reading"]["value"],
        state["reading"]["value"]
    );
    assert_eq!(one(&mut viewer, machines_ready())["machines"][1], cached);
    let unavailable = refusal(
        viewer.request(reply_here()).unwrap_err(),
        ErrorCode::Unavailable,
    );
    assert!(unavailable.contains(&peer.route), "{unavailable}");
    let unavailable = refusal(viewer.query(preview()).unwrap_err(), ErrorCode::Unavailable);
    assert!(unavailable.contains(&peer.route), "{unavailable}");
    drop(viewer);

    assert_eq!(
        one(&mut Connection::open().unwrap(), machines_ready())["machines"][1],
        cached
    );
    drop(laptop_server);
    let laptop_server = MachineServer::start_with_path(lf, &laptop, &path);
    let mut fresh = Connection::open().unwrap();
    assert_eq!(one(&mut fresh, machines_ready())["machines"][1], cached);
    fresh
        .set_read_timeout(Some(Duration::from_secs(12)))
        .unwrap();
    let feed = fresh.subscribe(machines_ready()).unwrap();
    assert_eq!(next(&mut fresh, &feed, "cached"), cached);
    let _mini_server = MachineServer::start(lf, &mini);
    fs::remove_file(homes.join("down")).unwrap();
    assert!(has_waiting(
        &next(&mut fresh, &feed, "live")["reading"]["value"]
    ));

    // A silent SSH pipe and a pipe whose stdout closes before the process
    // exits both consume the same deadline, in parallel.
    for route in ["early", "silent"] {
        machines::add_machine(&store.sqlite, &MachineId::new(), route, route).unwrap();
    }
    loop {
        let frame = fresh.reading(&feed).unwrap().unwrap();
        if frame["body"]["machines"]
            .as_array()
            .is_some_and(|readings| readings.len() == 4)
        {
            break;
        }
    }
    let began = Instant::now();
    let state_feed = fresh.subscribe(machines_state()).unwrap();
    let first = fresh.reading(&state_feed).unwrap().unwrap();
    assert!(began.elapsed() < Duration::from_secs(2), "{first}");
    assert_eq!(first["body"]["machines"][0]["reading"]["kind"], "live");
    assert!(first["body"]["machines"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["reading"]["reason"] == "Connecting…"));

    let began = Instant::now();
    let fleet = one(&mut fresh, machines_ready());
    assert_eq!(fleet["set_aside"]["state"], "unknown");
    let all = &fleet["machines"];
    assert!(began.elapsed() < Duration::from_secs(4), "{all}");
    assert_eq!(all[0]["reading"]["kind"], "live");
    let all_readings = all.as_array().unwrap();
    assert_eq!(all_readings.len(), 4);
    let peers: Vec<_> = all_readings[1..]
        .iter()
        .map(|entry| entry["machine"].as_str().unwrap())
        .collect();
    assert!(peers.windows(2).all(|ids| ids[0] < ids[1]), "{all}");
    assert_eq!(
        all_readings
            .iter()
            .filter(|entry| entry["reading"]["kind"] == "unreachable"
                && entry["reading"]["last_seen_at"].is_i64())
            .count(),
        2,
        "{all}"
    );
    drop(fresh);
    drop(laptop_server);

    // With the resident server stopped, the CLI reads its own store and goes
    // straight to registered peers.
    let laptop_cli = |args: &[&str]| {
        let output = cli_output(repo, &laptop, &path, args);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        output
    };
    let output = laptop_cli(&["ready", "--json"]);
    let offline: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(offline["machines"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| has_waiting(&entry["reading"]["value"])));

    let _laptop_server = MachineServer::start_with_path(lf, &laptop, &path);
    let mut viewer = Connection::open().unwrap();
    let mut peer_connection = Connection::open_on(&peer, sender.clone(), None).unwrap();
    let open = Write::WorkAttend {
        work_id: work_id.clone(),
        attended: true,
        machine: None,
    };
    let answer = viewer.request(&open).unwrap();
    let opened = answer.result;
    assert_eq!(opened["execution"]["attended"], true);
    assert_eq!(opened["execution"]["status"], "waiting");
    assert_eq!(viewer.request(&open).unwrap().result, opened);
    let seen = one(&mut peer_connection, machine_state());
    assert_eq!(seen["works"][0]["attended"], true);
    // A forwarded write answers with the owner's revisions, not the gateway's.
    assert_eq!(
        answer.revisions.unwrap().0.get("planning").copied(),
        seen["read_at"]["planning"].as_i64()
    );
    laptop_cli(&["work", "unattend", work]);
    assert_eq!(
        one(&mut peer_connection, machine_state())["works"][0]["attended"],
        false
    );

    let mut wrong_origin = sender;
    wrong_origin.selection.profile.origin = "invalid".into();
    let mut wrong_peer = Connection::open_on(&peer, wrong_origin, None).unwrap();
    assert!(refusal(
        wrong_peer.request(reply_here()).unwrap_err(),
        ErrorCode::Invalid
    )
    .contains("invalid Machine ID"));
    let same_machine = json_cli(repo, &mini, &["work", "create", "Another Work", "--json"]);
    let wrong_work = WorkId::parse(same_machine["task"]["id"].as_str().unwrap()).unwrap();
    refusal(
        peer_connection
            .request(change(Some(wrong_work), None))
            .unwrap_err(),
        ErrorCode::NotFound,
    );
    let answered: CheckpointReplyResult = serde_json::from_value(
        viewer
            .request(Write::RunAnswer {
                work_id: Some(work_id.clone()),
                machine: Some(mini_id.clone()),
                reply: reply.clone(),
                session_id: None,
            })
            .unwrap()
            .result,
    )
    .unwrap();
    let CheckpointReplyResult::Accepted { answer } = answered else {
        panic!("{answered:?}");
    };
    assert_eq!(answer.answered_from, laptop_id);
    assert_eq!(
        viewer.query(readback).unwrap().result,
        serde_json::json!({"kind": "answered", "answer": answer})
    );
    assert_eq!(
        serde_json::from_value::<CheckpointReplyResult>(
            viewer.request(reply_here()).unwrap().result
        )
        .unwrap(),
        CheckpointReplyResult::AlreadyAnswered { answer }
    );
    let next = wait_for(|| {
        let ready = one(&mut peer_connection, ready_state());
        let checkpoint = &ready["works"][0]["checkpoints"][0];
        (checkpoint["question"] == "verify").then(|| checkpoint.clone())
    });
    let local = std::process::Command::new(lf)
        .env_clear()
        .env("HOME", &mini)
        .env("LF_HOME", &mini)
        .env("PATH", "/usr/bin:/bin")
        .env("LF_ANSWERED_FROM", laptop_id.as_str())
        .current_dir(repo)
        .args([
            "run",
            next["run_step_id"].as_str().unwrap(),
            "--generation",
            &next["generation"].to_string(),
            "--work",
            work,
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        local.status.success(),
        "{}",
        String::from_utf8_lossy(&local.stderr)
    );
    let local: Value = serde_json::from_slice(&local.stdout).unwrap();
    assert_eq!(local["answer"]["answered_from"], mini_id.as_str());
}

#[test]
fn a_provider_wait_expires_on_the_shared_machine_feed_without_a_write() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let home = home.path().canonicalize().unwrap();
    std::env::set_var("LF_HOME", &home);
    support::seed_store(&home);
    let repo = TestRepo::new();
    let path = repo.path();
    let db = rusqlite::Connection::open(home.join("loopflow.db")).unwrap();
    // The deadline changes the feed on its own. Seed a settled step so there
    // is no Run process left to write its exit while we watch the feed.
    db.execute_batch(
        "INSERT INTO runs(run_id,is_primary,graph,step,updated_at)
         VALUES('run_wait',0,'{}','end',unixepoch());
         INSERT INTO run_attempts(lf_process_id,run_id,graph,compiled,started_at,ended_at)
         VALUES('wait_attempt','run_wait','fixture','{}',unixepoch(),unixepoch());
         INSERT INTO run_steps(run_id,graph_lf_process_id,lf_process_id,node,iterations,started_at,ended_at)
         VALUES('run_wait','wait_attempt','wait_step',0,'[]',unixepoch(),unixepoch());",
    )
    .unwrap();
    let _server = Server::start(path, &home);

    let mut viewer = Connection::open().unwrap();
    viewer
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let ready = viewer.subscribe(machines_ready()).unwrap();
    let state = viewer.subscribe(machines_state()).unwrap();
    let limit =
        |frame: &Value| frame["body"]["machines"][0]["reading"]["value"]["provider_limits"].clone();
    for feed in [&ready, &state] {
        let initial = viewer.reading(feed).unwrap().unwrap();
        assert_eq!(limit(&initial), serde_json::json!([]));
    }

    db.execute(
        "INSERT INTO agent_limit_recoveries(lf_process_id,provider,reason,retry_at,updated_at)
         VALUES('wait_step','claude','test provider wait',unixepoch()+4,unixepoch())",
        [],
    )
    .unwrap();
    for feed in [&ready, &state] {
        let before = viewer.reading(feed).unwrap().unwrap();
        assert_eq!(limit(&before)[0]["reason"], "test provider wait");
        let after = viewer.reading(feed).unwrap().unwrap();
        assert_eq!(limit(&after), serde_json::json!([]));
        assert_eq!(before["read_at"], after["read_at"]);
    }
}

fn machine_state() -> Read {
    Read::MachineStateGet { status: None }
}

fn ready_state() -> Read {
    Read::MachineStateGet {
        status: Some(vec![WorkExecutionStatus::Waiting]),
    }
}

fn machines_ready() -> Read {
    Read::MachinesState {
        status: Some(vec![WorkExecutionStatus::Waiting]),
    }
}

fn machines_state() -> Read {
    Read::MachinesState { status: None }
}

#[test]
fn review_page_retains_generation_reply_after_pruning() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let home = home.path().canonicalize().unwrap();
    std::env::set_var("LF_HOME", &home);
    support::seed_store(&home);
    let repo = TestRepo::new();
    let path = repo.path();
    let page = ".lf/scratch/review.html";
    let source = ".lf/scratch/review.page.html";
    repo.create_file(source, r#"<h1>Review</h1>
        <div data-choice="f1"><button>Fix here</button><button data-value="File  Task">File Task</button></div>
        <div data-multiselect="areas"><button>UI</button><button>Store</button><button>CLI</button></div>
        <div data-question="why"></div>"#);
    repo.stage_all();
    repo.commit("Review page");
    repo.push();
    let created = json_cli(path, &home, &["work", "create", "Review page", "--json"]);
    let work = created["task"]["id"].as_str().unwrap();
    let _server = Server::start(path, &home);
    let flow = format!(
        "- cmd: page build {source}\n- cmd: page show {page} --print\n- checkpoint: review\n"
    );
    let admitted: RunAdmitResult = serde_json::from_value(json_cli(
        path,
        &home,
        &["run", work, "--flow", &flow, "--json"],
    ))
    .unwrap();
    let run = admitted.run_id.as_str();
    let detail = wait_for(|| {
        let detail: Run =
            serde_json::from_value(json_cli(path, &home, &["run", "show", run, "--json"])).unwrap();
        assert_ne!(detail.status.state, RunState::Failed, "{detail:?}");
        (detail.status.state == RunState::Waiting).then_some(detail)
    });
    assert_eq!(detail.workspace_id.as_ref(), Some(&admitted.workspace.id));
    let Some(Stop::Checkpoint(stop)) = &detail.steps.last().unwrap().stop else {
        panic!("expected a review checkpoint");
    };
    assert_eq!(stop.page_path.as_deref(), Some(page));

    let state: MachineState = serde_json::from_value(
        json_cli(path, &home, &["machine", "state", "--json"])["machines"][0]["reading"]["value"]
            .take(),
    )
    .unwrap();
    let execution = state
        .works
        .iter()
        .find(|e| e.work_id == admitted.work_id)
        .unwrap();
    let checkpoint = &execution.checkpoints[0];
    assert_eq!(checkpoint.run_id, admitted.run_id);
    assert_eq!(checkpoint.page_path.as_deref(), Some(page));
    let hosts: Vec<_> = execution
        .workspaces
        .iter()
        .filter(|ws| ws.primary_run_id.as_ref() == Some(&checkpoint.run_id))
        .map(|ws| &ws.id)
        .collect();
    assert_eq!(hosts, [&admitted.workspace.id]);

    let ready = read(path, &home, &["ready"], None);
    assert!(ready.contains(&format!("    page: {page}")), "{ready}");
    assert!(!ready.contains("Open review controls"));
    let label = ready
        .lines()
        .find_map(|line| line.trim().strip_prefix("inspect: lf work show "))
        .unwrap();
    let show = || read(path, &home, &["work", "show", label], None);
    let before = show();
    let handoff: String = rusqlite::Connection::open(home.join("loopflow.db"))
        .unwrap()
        .query_row(
            "SELECT text FROM steers WHERE source=?1",
            [format!("breakpoint:{work}")],
            |row| row.get(0),
        )
        .unwrap();
    let prefix = format!("lf run {label} --generation 1");
    assert!(
        handoff.contains(&format!("{prefix} --reason - <<'EOF'")),
        "{handoff}"
    );
    assert!(ready.contains(&prefix), "{ready}");
    let click = format!("`{page}` § f1: File Task");
    assert!(handoff.contains(&click), "{handoff}");
    assert!(before.contains(&click), "{before}");
    assert!(before.contains(&format!("`{page}` § f1: Fix here")));

    // A direct page reply uses steer.send. The stand-in should only see what remains.
    Connection::open()
        .unwrap()
        .request(Operation::Write(Write::SteerSend {
            target: loopflow_model::contract::SteerTarget::Work {
                work_id: admitted.work_id.clone(),
            },
            body: click,
            delivery: loopflow_storage::steer::SteerDeliveryMode::Immediate,
            sender_session_id: None,
            work_id: None,
            machine: None,
        }))
        .unwrap();
    let open = show();
    let areas = format!("`{page}` § areas: UI, Store");
    let why = format!("`{page}` § why: ");
    for expected in [
        "Waiting checkpoint · review",
        &format!("page: {page}"),
        "`--reason - <<'EOF'` on `lf run`",
        &format!("{areas}, CLI"),
        &format!("{why}<answer on this line>"),
        &format!("lf run {label} --generation 1"),
    ] {
        assert!(open.contains(expected), "missing {expected} in {open}");
    }
    assert!(!open.contains("lf steer"), "{open}");
    assert!(!open.contains("§ f1:"), "{open}");
    let command = &["run", label, "--generation", "1", "--reason", "-", "--json"];
    let empty = rejected(
        isolated_lf(path, &home, command)
            .wait_with_output()
            .unwrap(),
    );
    assert!(empty.contains("cannot be empty"), "{empty}");
    assert!(show().contains("--generation 1"));
    let answers =
        format!("{areas}\n{why}Keep retained answers complete.\nRationale on its own line.\n");
    let reply = read(path, &home, command, Some(&answers));
    assert_eq!(
        serde_json::from_str::<Value>(&reply).unwrap()["kind"],
        "accepted"
    );
    let db = rusqlite::Connection::open(home.join("loopflow.db")).unwrap();
    let steers: i64 = db
        .query_row(
            "SELECT count(*) FROM steers WHERE instr(text,?1)>0",
            [answers.trim()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(steers, 0);

    read(path, &home, &["work", "complete", work], None);
    let pruned =
        loopflow_execution::ops::workspace::prune(path, path, &Default::default(), true, false)
            .unwrap();
    assert_eq!(pruned.removed.len(), 1, "{pruned:?}");
    let retained = read(path, &home, &["work", "review", work, "--page", page], None);
    let (_, tail) = retained.rsplit_once(r#"id="lf-page">"#).unwrap();
    let stamp: Value = serde_json::from_str(tail.split_once("</script>").unwrap().0).unwrap();
    assert_eq!(
        stamp["retained"]["answers"],
        serde_json::json!([
            {"kind":"choice","id":"f1","values":["File  Task"]},
            {"kind":"multiselect","id":"areas","values":["UI","Store"]},
            {"kind":"question","id":"why","values":["Keep retained answers complete."]}
        ])
    );
}
